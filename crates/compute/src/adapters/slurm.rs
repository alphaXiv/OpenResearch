use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use orx_host_proto::*;
use serde::Deserialize;
use tokio::sync::Mutex;

use super::api::interrupted;
use super::ssh::{observations, LaunchOptions, Ssh, CANCELLED, UNEXPECTED};
use crate::api::{
    Backend, CancelOutcome, Fence, Handle, LaunchError, Observation, Recovery, RunIntent,
    WatchedRun,
};
use system::clock::Clock;
use system::error::{bail, Result};

#[derive(Deserialize)]
struct Options {
    #[serde(default)]
    directives: BTreeMap<String, String>,
    #[serde(default)]
    sbatch_args: Vec<String>,
}

#[derive(Default)]
struct Queue {
    next: Duration,
    jobs: HashMap<String, SlurmJob>,
}

pub struct Batch {
    ssh: Arc<Ssh>,
    clock: Arc<dyn Clock>,
    queue: Mutex<Queue>,
    pbs: bool,
}

impl Batch {
    pub fn slurm(ssh: Arc<Ssh>, clock: Arc<dyn Clock>) -> Self {
        Self {
            ssh,
            clock,
            queue: Mutex::default(),
            pbs: false,
        }
    }

    pub fn pbs(ssh: Arc<Ssh>, clock: Arc<dyn Clock>) -> Self {
        Self {
            pbs: true,
            ..Self::slurm(ssh, clock)
        }
    }

    fn handle(&self, job: Option<String>) -> Handle {
        if self.pbs {
            return Handle::Pbs {
                host: self.ssh.host.clone(),
                root: self.ssh.root.clone(),
                job,
            };
        }
        Handle::Slurm {
            host: self.ssh.host.clone(),
            root: self.ssh.root.clone(),
            job,
        }
    }

    async fn submit(&self, intent: &RunIntent, fence: &dyn Fence) -> Result<Handle, LaunchError> {
        let payload_options: LaunchOptions = serde_json::from_value(intent.launch.options.clone())
            .map_err(|error| LaunchError::Rejected {
                reason: error.to_string(),
            })?;
        let metadata = crate::jobs::BackendDescriptor::from_value(&intent.run.backend_json)
            .map_err(|error| LaunchError::Rejected {
                reason: error.to_string(),
            })?;
        if payload_options.cancel_sh.is_some()
            || payload_options.container.is_some()
            || metadata.ssh_container.is_some()
        {
            return Err(LaunchError::Rejected {
                reason: "A scheduled job cannot attach to a running SSH container.".into(),
            });
        }
        let payload = self.ssh.payload(intent, &|| fence.cancelled()).await?;
        if fence.cancelled() {
            return Err(interrupted(CANCELLED));
        }
        if self.pbs {
            let config =
                serde_json::from_value(intent.launch.options["pbs"].clone()).map_err(|e| {
                    LaunchError::Rejected {
                        reason: e.to_string(),
                    }
                })?;
            return match self
                .ssh
                .launch_request(Request::PbsSubmit {
                    intent: payload,
                    config,
                })
                .await?
            {
                Response::PbsSubmit { job } => Ok(self.handle(Some(job))),
                _ => Err(interrupted(UNEXPECTED)),
            };
        }
        let options: Options =
            serde_json::from_value(intent.launch.options.clone()).map_err(|error| {
                LaunchError::Rejected {
                    reason: error.to_string(),
                }
            })?;
        let mut directives = String::new();
        for (name, value) in options.directives {
            if !matches!(
                name.as_str(),
                "partition"
                    | "ntasks"
                    | "account"
                    | "qos"
                    | "gres"
                    | "cpus-per-task"
                    | "mem"
                    | "time"
                    | "nodes"
                    | "nodelist"
                    | "constraint"
                    | "exclude"
            ) || value.is_empty()
                || value.contains(['\r', '\n', '\0'])
            {
                return Err(LaunchError::Rejected {
                    reason: format!("Invalid Slurm directive {name}"),
                });
            }
            directives.push_str(&format!("#SBATCH --{name}={value}\n"));
        }
        for arg in options.sbatch_args {
            if !arg.starts_with('-') || arg.contains(['\r', '\n', '\0']) {
                return Err(LaunchError::Rejected {
                    reason: format!("Invalid Slurm argument {arg:?}"),
                });
            }
            directives.push_str(&format!("#SBATCH {arg}\n"));
        }
        match self
            .ssh
            .launch_request(Request::SlurmSubmit {
                intent: payload,
                directives,
            })
            .await?
        {
            Response::SlurmSubmit { job } => Ok(self.handle(Some(job))),
            _ => Err(interrupted(UNEXPECTED)),
        }
    }

    async fn query(&self, names: Vec<String>) -> Result<Vec<SlurmJob>> {
        match self
            .ssh
            .request(if self.pbs {
                Request::PbsQueue { names }
            } else {
                Request::SlurmQueue { names }
            })
            .await?
        {
            Response::PbsQueue { jobs } => Ok(jobs),
            Response::SlurmQueue { jobs, .. } => Ok(jobs),
            response => bail!("Unexpected scheduler queue reply: {response:?}"),
        }
    }
}

#[async_trait]
impl Backend for Batch {
    async fn launch(&self, intent: &RunIntent, fence: &dyn Fence) -> Result<Handle, LaunchError> {
        self.submit(intent, fence).await
    }

    async fn recover(&self, intent: &RunIntent) -> Recovery {
        self.recover_with_cancel(intent, &|| intent.run.cancel_requested)
            .await
    }

    async fn recover_with_cancel(
        &self,
        intent: &RunIntent,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Recovery {
        match self
            .ssh
            .request(Request::Inspect {
                run: intent.run.id.clone(),
            })
            .await
        {
            Ok(Response::Inspect { summary, .. })
                if matches!(summary.state, RunState::Missing | RunState::Staging) =>
            {
                return Recovery::Absent
            }
            Ok(Response::Inspect { .. }) => {}
            Ok(response) => {
                return Recovery::Unknown {
                    detail: format!("Unexpected inspection reply: {response:?}"),
                }
            }
            Err(error) => return self.ssh.unanswered(error),
        }
        match self.query(vec![intent.run.id.clone()]).await {
            Ok(jobs) => match jobs.into_iter().find(|job| {
                job.run == intent.run.id && (job.state != "UNKNOWN" || !job.job.is_empty())
            }) {
                Some(job) => {
                    let id = (!job.job.is_empty()).then_some(job.job);
                    Recovery::Found(self.handle(id))
                }
                None if cancelled() => match self
                    .ssh
                    .request(Request::Cancel {
                        run: intent.run.id.clone(),
                    })
                    .await
                {
                    Ok(Response::Cancel { .. }) => Recovery::Found(self.handle(None)),
                    Ok(response) => Recovery::Unknown {
                        detail: format!("Unexpected cancel reply: {response:?}"),
                    },
                    Err(error) => self.ssh.unanswered(error),
                },
                None => Recovery::Unknown {
                    detail:
                        "The scheduler has no record of this run's submission and no receipt; it \
                             stays unconfirmed until the scheduler or a receipt answers. If the \
                             job is gone for good, abandon the run."
                            .into(),
                },
            },
            Err(error) => self.ssh.unanswered(error),
        }
    }

    async fn observe(&self, runs: &[WatchedRun], budget: Duration) -> Vec<(String, Observation)> {
        let mut result = Vec::new();
        let mut names = Vec::new();
        for run in runs {
            match self.ssh.validate(run) {
                Ok(()) => names.push(run.id.clone()),
                Err(error) => result.push((
                    run.id.clone(),
                    Observation::Unreconciled {
                        detail: error.to_string(),
                    },
                )),
            }
        }
        if names.is_empty() {
            return result;
        }
        let mut queue = self.queue.lock().await;
        let now = self.clock.monotonic();
        let due = now >= queue.next || names.iter().any(|name| !queue.jobs.contains_key(name));
        if due {
            match self.query(names.clone()).await {
                Ok(jobs) => {
                    queue.jobs = jobs.into_iter().map(|job| (job.run.clone(), job)).collect();
                    queue.next = now + Duration::from_secs(30);
                }
                Err(error) => {
                    result.extend(
                        names
                            .into_iter()
                            .map(|name| (name, self.ssh.disconnected(error.to_string()))),
                    );
                    return result;
                }
            }
        }
        let wait = if due {
            Duration::ZERO
        } else {
            budget.min(queue.next.saturating_sub(now))
        };
        match self.ssh.changes(&names, wait).await {
            Ok(changed) => {
                for (name, mut summary) in changed {
                    let receipt = matches!(
                        &summary.state,
                        RunState::Exited { .. }
                            | RunState::InvalidData { .. }
                            | RunState::Unreachable { .. }
                    );
                    if !receipt {
                        if let Some(job) = queue.jobs.get(&name) {
                            summary.state = job.summary.state.clone();
                        } else {
                            summary.state = RunState::Unreconciled {
                                detail: "Scheduler returned no job".into(),
                            };
                        }
                    }
                    if !receipt && matches!(summary.state, RunState::Failed { .. }) {
                        result.push((name.clone(), Observation::Lingering { pids: Vec::new() }));
                    }
                    let mut observed = observations(name.clone(), &summary);
                    if matches!(&summary.state, RunState::Exited { receipt }
                        if receipt.reason != orx_host_proto::ExitReason::Cancelled)
                    {
                        observed.retain(|(_, observation)| {
                            !matches!(observation, Observation::Lingering { .. })
                        });
                        observed.push((name, Observation::Lingering { pids: Vec::new() }));
                    }
                    result.extend(observed);
                }
            }
            Err(error) => result.extend(
                names
                    .into_iter()
                    .map(|name| (name, self.ssh.disconnected(error.to_string()))),
            ),
        }
        result
    }

    async fn cancel(&self, run: &WatchedRun) -> CancelOutcome {
        if let Err(error) = self.ssh.validate(run) {
            return CancelOutcome::Undelivered {
                detail: error.to_string(),
            };
        }
        let request = Request::Cancel {
            run: run.id.clone(),
        };
        if let Err(error) = self.ssh.request(request).await {
            return CancelOutcome::Undelivered {
                detail: error.to_string(),
            };
        }

        self.queue.lock().await.next = Duration::ZERO;
        CancelOutcome::Pending
    }

    async fn cleanup(&self, run: &WatchedRun) -> CancelOutcome {
        Backend::cleanup(self.ssh.as_ref(), run).await
    }

    async fn unwatch(&self, run: &WatchedRun) {
        self.queue.lock().await.jobs.remove(&run.id);
        self.ssh.unwatch(run).await;
    }

    async fn configure_signals(
        &self,
        run: &WatchedRun,
        config: &orx_signals::Config,
    ) -> Result<()> {
        self.ssh.configure_signals(run, config).await
    }

    async fn signals(
        &self,
        run: &WatchedRun,
        terminal: bool,
        previous: Option<&orx_signals::Snapshot>,
    ) -> Result<Option<(orx_signals::Snapshot, Option<(i64, i64)>)>> {
        self.ssh.signals(run, terminal, previous).await
    }

    async fn read_log(
        &self,
        run: &WatchedRun,
        file: LogFile,
        range: ByteRange,
        ident: Option<&FileIdent>,
    ) -> Result<LogPage> {
        self.ssh.read_log(run, file, range, ident).await
    }
}
