use super::*;

fn name(run: &str) -> String {
    format!("orx{:.12}", format!("{:x}", Sha256::digest(run.as_bytes())))
}

fn job_id(dir: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(dir.join("pbs.job")) {
        Ok(s) if valid_id(s.trim()) => Ok(Some(s.trim().into())),
        Ok(_) => invalid("Invalid PBS job ID in pbs.job"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn valid_id(id: &str) -> bool {
    let number = id.split('.').next().unwrap_or("");
    !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Host {
    pub(super) fn stage_pbs(
        &self,
        config: &PbsConfig,
        dir: &Path,
        intent: &LaunchIntent,
    ) -> io::Result<()> {
        let root = dir
            .to_str()
            .ok_or_else(|| io::Error::other("Non UTF-8 PBS path"))?;
        config
            .validate(root, &intent.run_sh)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if !self.binary.starts_with(&config.data_dir) && !self.binary.starts_with(&config.code_dir)
        {
            return invalid("The PBS container must mount the directory containing orx-host");
        }
        let script = dir.join("container.sh");
        publish_bytes(
            &script,
            format!(
                "#!/bin/bash\nset -eu\ndate -u '+%FT%TZ container' >> '{root}/pbs.timeline'\nexec {} wrap {}\n",
                quote(&self.binary),
                quote(dir)
            )
            .as_bytes(),
        )?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
        let PbsConfig {
            resource,
            walltime,
            image,
            code_dir,
            data_dir,
            shm_gb,
        } = config;
        let job = format!(
            r#"#!/bin/bash
#PBS -N {}
#PBS -o {root}/pbs.out
#PBS -e {root}/pbs.err
#PBS -l nodes=1:gpus={resource}
#PBS -l walltime={walltime}
#PBS -r n
umask 077
date -u '+%FT%TZ batch' > '{root}/pbs.timeline'
cd "$PBS_O_WORKDIR" || exit 1
date
pwd
cat "$PBS_NODEFILE" "$PBS_GPUFILE"
echo "Allocated devices: $CUDA_VISIBLE_DEVICES"
date -u '+%FT%TZ startdocker' >> '{root}/pbs.timeline'
startdocker -D '{data_dir}' -P '{code_dir}' -u '--ipc=host --shm-size {shm_gb}G' -s '{root}/container.sh' '{image}'
status=$?
date -u "+%FT%TZ startdocker exit $status" >> '{root}/pbs.timeline'
exit "$status"

"#,
            name(&intent.run)
        );
        publish_bytes(&dir.join("job.pbs"), job.as_bytes())
    }

    pub(super) fn submit_pbs(
        &self,
        intent: LaunchIntent,
        config: PbsConfig,
    ) -> io::Result<Response> {
        let dir = run_dir(&self.root, &intent.run)?;
        let staged = self.launch(&intent, Some(""), Some(&config))?;
        if let Some(job) = job_id(&dir)? {
            return Ok(Response::PbsSubmit { job });
        }
        if !staged {
            return Err(io::Error::other(
                "PBS submission outcome unknown. Inspect qstat before retrying.",
            ));
        }
        let result = self.exec(
            Command::new("qsub").current_dir(&dir).arg("job.pbs"),
            &[],
            Duration::from_secs(30),
        )?;
        let out = String::from_utf8_lossy(&result.stdout);
        let id = out.trim();
        if !valid_id(id) {
            let error = String::from_utf8_lossy(&result.stderr);
            if result.code.is_some_and(|c| c != 0) && !result.timed_out && id.is_empty() {
                return invalid(&format!("qsub rejected job.pbs: {error}"));
            }
            return Err(io::Error::other(format!(
                "qsub returned no confirmed job ID: {error}"
            )));
        }
        publish_bytes(&dir.join("pbs.job"), id.as_bytes())?;
        Ok(Response::PbsSubmit { job: id.into() })
    }

    fn pbs_status(
        &self,
        run: &str,
        id: Option<&str>,
    ) -> io::Result<Option<(String, String, String)>> {
        let mut args = vec!["-f".into()];
        if let Some(id) = id {
            args.push(id.into())
        }
        let result = self.scheduler("qstat", &args, &[], Duration::from_secs(15))?;
        let err = String::from_utf8_lossy(&result.stderr);
        if result.timed_out || result.stdout_truncated {
            return Err(io::Error::other(
                "qstat response timed out or was truncated",
            ));
        }
        if result.code != Some(0) {
            if id.is_some() && err.contains("Unknown Job Id") {
                return Ok(None);
            }
            return Err(io::Error::other(format!("qstat failed: {err}")));
        }
        let text = String::from_utf8_lossy(&result.stdout);
        let mut found = None;
        for record in text.split("Job Id:").skip(1) {
            let mut lines = record.lines();
            let Some(job) = lines.next().map(str::trim) else {
                continue;
            };
            let attrs = lines
                .filter_map(|s| s.trim().split_once(" = "))
                .collect::<HashMap<_, _>>();
            if id.is_some_and(|x| x != job) || attrs.get("Job_Name") != Some(&name(run).as_str()) {
                continue;
            }
            let owner = std::env::var("USER").map_err(io::Error::other)?;
            if !valid_id(job)
                || attrs.get("Job_Owner").and_then(|s| s.split('@').next()) != Some(owner.as_str())
                || found.is_some()
            {
                return Err(io::Error::other(
                    "Cannot uniquely verify PBS owner and job ID",
                ));
            }
            let state = attrs
                .get("job_state")
                .ok_or_else(|| io::Error::other("qstat did not report job_state"))?;
            let mut comment = String::new();
            for line in record.lines().skip(1) {
                if let Some(value) = line.trim().strip_prefix("comment = ") {
                    comment.push_str(value)
                } else if !comment.is_empty() && line.starts_with('\t') && !line.contains(" = ") {
                    comment.push_str(line.trim())
                } else if !comment.is_empty() {
                    break;
                }
            }
            found = Some((job.to_owned(), state.to_string(), comment));
        }
        Ok(found)
    }

    pub(super) fn pbs_queue(&self, names: Vec<String>) -> io::Result<Response> {
        let mut jobs = Vec::new();
        for run in names {
            let dir = run_dir(&self.root, &run)?;
            let mut job = job_id(&dir)?.unwrap_or_default();
            let mut state = "UNKNOWN".to_owned();
            let mut summary = batch_summary(
                &dir,
                RunState::Unreconciled {
                    detail: format!(
                        "PBS job {job} has no confirmed state or exit receipt. Check qstat and {}",
                        dir.display()
                    ),
                },
            );
            if matches!(summary.state, RunState::Exited { .. }) {
                state = "EXITED".into()
            } else if let Some((id, status, comment)) =
                self.pbs_status(&run, (!job.is_empty()).then_some(&job))?
            {
                if job.is_empty() {
                    publish_bytes(&dir.join("pbs.job"), id.as_bytes())?;
                    job = id
                }
                state = status;
                summary.state = match state.as_str() {
                    "Q" | "W" | "T" => RunState::Starting {
                        reason: Some(format!("PBS {job} queued. {comment}")),
                    },
                    "H" => RunState::Starting {
                        reason: Some(format!("PBS {job} held. {comment}")),
                    },
                    "R" | "E" if !dir.join("started").try_exists()? => RunState::Starting {
                        reason: Some(format!("PBS {job} allocated resources. Waiting for startdocker.")),
                    },
                    "R" | "E" => RunState::Running,
                    "C" if dir.join("cancel.req").try_exists()? => RunState::Cancelled {
                        reason: format!("PBS {job} cancelled"),
                    },
                    "C" if !dir.join("started").try_exists()? => RunState::Failed {
                        reason:format!("PBS {job} ended before the container started the experiment. Check {}/pbs.err and pbs.out.",dir.display()),
                    },
                    _ => RunState::Unreconciled {
                        detail: format!(
                            "PBS {job} is {state} without an exit receipt. Check {}/pbs.err",
                            dir.display()
                        ),
                    },
                };
            }
            jobs.push(SlurmJob {
                run,
                job,
                state,
                summary,
            });
        }
        Ok(Response::PbsQueue { jobs })
    }

    pub(super) fn cancel_pbs(&self, dir: &Path, run: &str) -> io::Result<Response> {
        if wrapper::receipt(dir)?.is_some() {
            return Ok(Response::Cancel {
                outcome: CancelAck::Accepted,
            });
        }
        let id = job_id(dir)?
            .ok_or_else(|| io::Error::other("PBS job ID not confirmed. Check qstat."))?;
        let Some((_, state, _)) = self.pbs_status(run, Some(&id))? else {
            return Err(io::Error::other(format!(
                "Cannot confirm PBS job {id} ownership and name"
            )));
        };
        if !matches!(state.as_str(), "Q" | "H" | "W" | "R") {
            return Err(io::Error::other(format!(
                "PBS job {id} is {state}. Check qstat."
            )));
        }
        wrapper::request(dir, "cancel.req")?;
        if !dir.join("started").try_exists()? {
            let result = self.exec(
                Command::new("/bin/bash").args(["-c", r#"qdel "$1""#, "orx-pbs", &id]),
                &[],
                Duration::from_secs(12),
            )?;
            if result.code != Some(0) || result.timed_out {
                return Err(io::Error::other(format!(
                    "qdel {id} failed: {}",
                    String::from_utf8_lossy(&result.stderr)
                )));
            }
            if let Some((_, status, _)) = self.pbs_status(run, Some(&id))? {
                if status != "C" {
                    return Err(io::Error::other(format!(
                        "qdel accepted {id}, but qstat still reports {status}. Check qstat {id}."
                    )));
                }
            }
            return Ok(Response::Cancel {
                outcome: wrapper::cancel(dir)?,
            });
        }
        Ok(Response::Cancel {
            outcome: CancelAck::Accepted,
        })
    }
}
