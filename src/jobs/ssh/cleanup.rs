use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use super::{
    remote_run_dir, remote_source_dir, sh_quote, shell_path, ssh_run, validate_remote_root,
    SshTarget, HOST_PROCESS_HELPERS,
};
use crate::engine::handle::Handle;
use crate::error::{anyhow, Result};
use crate::jobs::BackendDescriptor;

pub(crate) const SOURCE_IDLE_MINUTES: i64 = 60;
const HOST_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) type SourceCache = (Option<String>, bool);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRun {
    pub(crate) run_id: String,
    pub(crate) host: String,
    pub(crate) slurm: bool,
    root: Option<String>,
    engine: bool,
    slurm_job: Option<String>,
    dir: String,
    container: Option<(String, String)>,
    deleted: bool,
}

impl RemoteRun {
    pub fn from_backend(run_id: &str, backend_json: &str, deleted: bool) -> Result<Option<Self>> {
        let descriptor = BackendDescriptor::parse(backend_json)?;
        if uuid::Uuid::parse_str(run_id).is_err() {
            return Err(anyhow!("Unexpected run id {run_id}"));
        }
        let mut slurm_job = None;
        let (host, slurm, root, dir, engine) = if descriptor.kind == "engine" {
            let value: serde_json::Value = serde_json::from_str(backend_json)?;
            let handle = value
                .get("handle")
                .map(|handle| serde_json::from_value(handle.clone()))
                .transpose()?;
            let (host, root, slurm) = match handle {
                Some(Handle::Ssh { host, root }) => (host, root, false),
                Some(Handle::Slurm { host, root, job }) => {
                    if let Some(job) = &job {
                        if job.is_empty() || !job.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
                            return Err(anyhow!("Run {run_id} has an unexpected Slurm job {job}"));
                        }
                    }
                    slurm_job = job;
                    (host, root, true)
                }
                _ => return Ok(None),
            };
            let root = match root.strip_prefix("~/") {
                Some(relative) => relative.to_owned(),
                None => {
                    validate_remote_root(&root)?;
                    root
                }
            };
            let dir = format!("{root}/runs/{run_id}");
            (host, slurm, Some(root), dir, true)
        } else {
            let Some(host) = descriptor.namespace.clone().filter(|host| !host.is_empty()) else {
                return Ok(None);
            };
            if !matches!(descriptor.kind.as_str(), "ssh_job" | "slurm_job") {
                return Ok(None);
            }
            let root = descriptor.remote_root.clone();
            if let Some(root) = &root {
                validate_remote_root(root)?;
            }
            let dir = remote_run_dir(root.as_deref(), run_id);
            if descriptor.kind == "ssh_job"
                && descriptor.job_id.as_deref().is_some_and(|d| d != dir)
            {
                return Err(anyhow!("Run {run_id} has an unexpected remote dir"));
            }
            (host, descriptor.kind == "slurm_job", root, dir, false)
        };
        let container = match &descriptor.ssh_container {
            Some(container)
                if container.run_dir.starts_with('/')
                    && container.run_dir.ends_with(&format!("/.orx/runs/{run_id}")) =>
            {
                Some((container.id.clone(), container.run_dir.clone()))
            }
            Some(_) => return Err(anyhow!("Run {run_id} has an unexpected container dir")),
            None => None,
        };
        Ok(Some(Self {
            run_id: run_id.into(),
            host,
            slurm,
            root,
            engine,
            slurm_job,
            dir,
            container,
            deleted,
        }))
    }

    pub(crate) fn cache(&self) -> SourceCache {
        (self.root.clone(), self.engine)
    }

    pub(crate) fn deleted(&self) -> bool {
        self.deleted
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Removed,
    Busy,
    Failed(String),
}

fn host_script(
    runs: &[RemoteRun],
    roots: &BTreeSet<SourceCache>,
    keep_digests: &BTreeSet<String>,
) -> String {
    let mut script = format!("{HOST_PROCESS_HELPERS}\n");
    for run in runs {
        let container_failed = run.container.as_ref().map_or_else(
            || "false".to_string(),
            |(id, dir)| {
                format!(
                    "{{ if docker container inspect -- {id} </dev/null >/dev/null 2>&1; then \
                     ! cerr=$(docker exec {id} rm -rf -- {dir} </dev/null 2>&1); \
                     elif ! command -v docker >/dev/null 2>&1 || docker info </dev/null >/dev/null 2>&1; then false; \
                     else cerr='Docker is unavailable'; fi; }}",
                    id = sh_quote(id),
                    dir = sh_quote(dir)
                )
            },
        );
        let remove = if !run.deleted {
            "if [ -d \"$d/tensorboard\" ]; then find \"$d\" -mindepth 1 -maxdepth 1 ! -name tensorboard -exec rm -rf -- {} +; else rm -rf -- \"$d\"; fi"
        } else {
            "rm -rf -- \"$d\""
        };
        let remove = if run.engine {
            format!("{{ {remove}; }} && {{ r=${{d%/runs/*}}/run-signals; for f in \"$r/{id}.json\" \"$r/{id}.config.json\" \"$r/{id}.lock\" \"$r/{id}.corrupt-\"*.json \"$r/{id}.tmp-\"* \"$r/{id}.config.tmp-\"*; do [ ! -e \"$f\" ] && [ ! -L \"$f\" ] || rm -f -- \"$f\" || exit 1; done; }}",id=run.run_id)
        } else {
            remove.into()
        };
        let liveness = if run.engine {
            match &run.slurm_job {
                Some(job) => format!(
                    "p=; v=; q=$(squeue -h -j {job} -o %T 2>&1); s=$?; \
                     if [ $s -eq 0 ] && [ -n \"$q\" ]; then v=busy; \
                     elif [ $s -ne 0 ] && ! printf '%s' \"$q\" | grep -q 'Invalid job id'; then \
                     v=\"cannot confirm Slurm job {job} ended: $(printf '%s' \"$q\" | head -n 1)\"; fi"
                ),
                None => "p=; v=; if [ -z \"$ORX_HOST_BINARY\" ]; then v='host binary unavailable'; \
                         elif ! v=$(\"$ORX_HOST_BINARY\" check-run \"$d\" 2>&1); then v=${v:-'host liveness check failed'}; \
                         elif [ \"$v\" = idle ]; then v=; \
                         elif [ \"$v\" != busy ]; then v='invalid host liveness response'; fi".into(),
            }
        } else {
            "v=; p=$(cat \"$d/pid\" 2>/dev/null)".into()
        };
        script.push_str(&format!(
            "d={dir}; {liveness}; case \"$p\" in ''|*[!0-9]*) p=;; esac; \
             if [ \"$v\" = busy ] || {{ [ -n \"$p\" ] && host_group_alive \"$p\"; }}; then echo 'BUSY {id}'; \
             elif [ -n \"$v\" ]; then printf 'FAILED {id} %s\\n' \"$v\"; \
             else cf=; if {container_failed}; then cf=1; fi; \
             if ! err=$({{ {remove}; }} 2>&1); then printf 'FAILED {id} %s\\n' \"$(printf '%s' \"$err\" | head -n 1)\"; \
             elif [ -n \"$cf\" ]; then printf 'FAILED {id} container: %s\\n' \"$(printf '%s' \"$cerr\" | head -n 1)\"; \
             else echo 'REMOVED {id}'; fi; fi\n",
            dir = shell_path(&run.dir),
            id = run.run_id,
        ));
    }
    let keep = keep_digests
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    for (root, engine) in roots {
        if *engine {
            let sources = format!("{}/sources", root.as_deref().unwrap_or_default());
            script.push_str(&format!(
                "s={sources}; if [ -d \"$s\" ]; then \
                 find \"$s\" -maxdepth 1 -type f -links 1 -mmin +{SOURCE_IDLE_MINUTES} | while IFS= read -r f; do \
                 n=${{f##*/}}; case \"$n\" in *[!0-9a-f]*) continue;; esac; [ ${{#n}} -eq 64 ] || continue; \
                 case ' {keep} ' in *\" $n \"*) continue;; esac; rm -f -- \"$f\"; done; fi\n",
                sources = shell_path(&sources),
            ));
            continue;
        }
        // Only names orx writes (`<sha256>.tar` and its upload temps): a root may hold the user's own tars.
        script.push_str(&format!(
            "s={source}; if [ -d \"$s\" ]; then \
             find \"$s\" -maxdepth 1 -type f -mmin +{SOURCE_IDLE_MINUTES} | while IFS= read -r f; do \
             case \"$f\" in \"$s\"/*) ;; *) continue;; esac; n=${{f##*/}}; b=${{n%%.tar*}}; \
             case \"$b\" in ''|*[!0-9a-f]*) continue;; esac; [ ${{#b}} -eq 64 ] || continue; \
             case \"$n\" in \"$b.tar\"|\"$b.tar.tmp.\"*) ;; *) continue;; esac; \
             case ' {keep} ' in *\" $b \"*) continue;; esac; \
             [ -n \"$(find \"$f\" -mmin +{SOURCE_IDLE_MINUTES})\" ] && rm -f -- \"$f\"; done; fi\n",
            source = shell_path(&remote_source_dir(root.as_deref())),
        ));
    }
    script.push_str("exit 0\n");
    script
}

fn parse_outcomes(runs: &[RemoteRun], output: &str) -> Vec<Outcome> {
    let mut reported = BTreeMap::new();
    for line in output.lines() {
        let mut words = line.splitn(3, ' ');
        let (Some(tag), Some(id)) = (words.next(), words.next()) else {
            continue;
        };
        let outcome = match tag {
            "REMOVED" => Outcome::Removed,
            "BUSY" => Outcome::Busy,
            "FAILED" => Outcome::Failed(words.next().unwrap_or_default().into()),
            _ => continue,
        };
        reported.insert(id.to_string(), outcome);
    }
    runs.iter()
        .map(|run| {
            reported
                .remove(&run.run_id)
                .unwrap_or_else(|| Outcome::Failed("no result from the host".into()))
        })
        .collect()
}

pub async fn clean_host(
    target: &SshTarget,
    runs: &[RemoteRun],
    roots: &BTreeSet<SourceCache>,
    keep_digests: &BTreeSet<String>,
) -> Result<Vec<Outcome>> {
    let script = host_script(runs, roots, keep_digests);
    let host = &target.dest;
    let output = tokio::time::timeout(HOST_TIMEOUT, ssh_run(target, "bash -s", Some(&script)))
        .await
        .map_err(|_| anyhow!("Timed out cleaning up runs on {host}"))??;
    Ok(parse_outcomes(runs, &output))
}
