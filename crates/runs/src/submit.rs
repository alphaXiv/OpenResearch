use super::reconcile::{is_tombstone, Change, ABANDONED};
use super::{
    handle_of, phase_of, process, Backend, Engine, Handle, LaunchError, Phase, Recovery, RunIntent,
    StoreFence,
};
use crate::db::RunsDb;
use crate::db::SubmittingRun;
use compute::backend::ExpRunArgs;
use compute::SourceSnapshot;
use compute::{Contact, EngineRunState, LaunchSpec, SubmissionFence};
use store::{LocalExperiment, Store};
use system::clock::backoff;
use system::error::{anyhow, Result};

fn end_attempt(
    attempt: u32,
    phase: Phase,
    state: &EngineRunState,
    rejected: Option<String>,
) -> Change {
    if state.submission_attempt != attempt {
        return Change::default();
    }
    if is_tombstone(phase, &state.contact) {
        return Change::contact(Contact::Live);
    }
    if phase != Phase::Submitting {
        return Change::default();
    }
    match (state.cancel_accepted_at, rejected) {
        (Some(_), _) => Change::terminal(Phase::Cancelled, None),
        (None, Some(reason)) => Change::terminal(Phase::Failed, Some(reason)),
        (None, None) => Change::default(),
    }
}

impl Engine {
    pub fn insert(&self, run: SubmittingRun<'_>) -> Result<()> {
        RunsDb(&self.store()).insert_submitting_run(run)?;
        Ok(())
    }

    pub async fn launch_inserted(&self, backend: &dyn Backend, run_id: &str) -> Result<()> {
        let run_id = run_id.to_string();
        super::locks::hold(&run_id);
        let _gate = self.gate(&run_id).lock_owned().await;
        if let Some(error) = self.launch(backend, &run_id, 1).await? {
            self.recover_gated(backend, &run_id, Some(error)).await?;
        }
        Ok(())
    }

    async fn launch(
        &self,
        backend: &dyn Backend,
        run_id: &str,
        attempt: u32,
    ) -> Result<Option<String>> {
        let taken_at = self.clock.wall_ms();
        let fence = SubmissionFence {
            taken_at,
            submitter: None,
        };
        if !RunsDb(&self.store()).set_submission_fence(run_id, attempt, &fence)? {
            self.commit(run_id, |phase, state| {
                if state.submission_fence.is_some() {
                    return Change::default();
                }
                end_attempt(attempt, phase, state, None)
            })?;
            return Ok(None);
        }
        let (run, state) = self.load(run_id)?;
        let intent = RunIntent::new(run, &state, crate::env::RUN_ENV)?;
        let fence = StoreFence {
            store: &self.store,
            run_id,
            attempt,
            taken_at,
        };
        match backend.launch(&intent, &fence).await {
            Ok(handle) => {
                self.found(backend, run_id, attempt, handle).await?;
            }
            Err(LaunchError::Rejected { reason }) => {
                self.commit(run_id, |phase, state| {
                    end_attempt(attempt, phase, state, Some(reason.clone()))
                })?;
            }
            Err(LaunchError::Blocked { contact }) => {
                let cleared = RunsDb(&self.store()).clear_submission_fence(run_id, attempt)?;
                self.commit(run_id, |phase, state| {
                    if cleared
                        && phase == Phase::Submitting
                        && state.submission_attempt == attempt
                        && state.cancel_accepted_at.is_none()
                    {
                        Change::contact(contact.clone())
                    } else {
                        end_attempt(attempt, phase, state, None)
                    }
                })?;
            }
            Err(LaunchError::Interrupted { detail }) => return Ok(Some(detail)),
        }
        Ok(None)
    }

    async fn found(
        &self,
        backend: &dyn Backend,
        run_id: &str,
        attempt: u32,
        handle: Handle,
    ) -> Result<()> {
        self.commit(run_id, |phase, state| Change {
            handle: Some((attempt, handle.clone())),
            contact: (!is_tombstone(phase, &state.contact)).then_some(Contact::Live),
            ..Change::default()
        })?;
        self.deliver_cancel(backend, run_id).await
    }

    pub async fn recover(&self, backend: &dyn Backend, run_id: &str) -> Result<()> {
        let Some(_gate) = self.try_gate(run_id) else {
            return Ok(());
        };
        self.recover_gated(backend, run_id, None).await
    }

    async fn recover_gated(
        &self,
        backend: &dyn Backend,
        run_id: &str,
        mut launch_error: Option<String>,
    ) -> Result<()> {
        super::locks::hold(run_id);
        loop {
            let now = self.clock.monotonic();
            let backing_off = self
                .memory()
                .retries
                .get(run_id)
                .is_some_and(|(_, due)| *due > now);
            if backing_off {
                return Ok(());
            }
            let (run, state) = self.load(run_id)?;
            let phase = phase_of(&run)?;
            let tombstone = is_tombstone(phase, &state.contact) && handle_of(&run).is_none();
            if phase != Phase::Submitting && !tombstone {
                return Ok(());
            }
            let attempt = state.submission_attempt;

            let Some(fence) = &state.submission_fence else {
                if tombstone {
                    return self.commit(run_id, |_, _| Change::contact(Contact::Live));
                }
                launch_error = self.launch(backend, run_id, attempt).await?;
                if launch_error.is_none() {
                    return Ok(());
                }
                continue;
            };
            if let Some(submitter) = &fence.submitter {
                if !process::ensure_gone(submitter).await {
                    return self.unknown(run_id, "The previous submitter could not be stopped.");
                }
            }
            let intent = RunIntent::new(run, &state, crate::env::RUN_ENV)?;
            let recovery_fence = StoreFence {
                store: &self.store,
                run_id,
                attempt,
                taken_at: fence.taken_at,
            };
            match backend.recover(&intent, &recovery_fence).await {
                Recovery::Found(handle) => {
                    return self.found(backend, run_id, attempt, handle).await
                }
                Recovery::Absent if tombstone => {
                    return self.commit(run_id, |_, _| Change::contact(Contact::Live))
                }
                Recovery::Absent => {
                    if !RunsDb(&self.store()).advance_submission_attempt(run_id, attempt)? {
                        return self.commit(run_id, |phase, state| {
                            end_attempt(attempt, phase, state, None)
                        });
                    }
                    return match self.launch(backend, run_id, attempt + 1).await? {
                        Some(error) => self.unknown(run_id, format!("The launch failed: {error}")),
                        None => Ok(()),
                    };
                }
                Recovery::Blocked { contact } => {
                    return self.commit(run_id, |phase, state| {
                        if is_tombstone(phase, &state.contact) {
                            Change::default()
                        } else {
                            Change::contact(contact.clone())
                        }
                    })
                }
                Recovery::Unknown { detail } => {
                    let detail = match launch_error {
                        Some(error) if error != detail => {
                            format!("{detail}; the launch failed: {error}")
                        }
                        _ => detail,
                    };
                    return self.unknown(run_id, detail);
                }
            }
        }
    }

    fn unknown(&self, run_id: &str, detail: impl Into<String>) -> Result<()> {
        {
            let mut memory = self.memory();
            let failures = memory.retries.get(run_id).map_or(0, |(n, _)| *n) + 1;
            let due = self.clock.monotonic() + backoff(failures);
            memory.retries.insert(run_id.into(), (failures, due));
        }
        let now = self.clock.wall_ms();
        let detail = detail.into();
        self.commit(run_id, |phase, state| {
            if is_tombstone(phase, &state.contact) {
                return Change::default();
            }
            Change::contact(Contact::Unreconciled {
                since: now,
                detail: detail.clone(),
            })
        })
    }

    pub async fn cancel(&self, backend: &dyn Backend, run_id: &str, reason: &str) -> Result<bool> {
        self.stop(backend, run_id, reason, None).await
    }

    pub async fn stop(
        &self,
        backend: &dyn Backend,
        run_id: &str,
        reason: &str,
        stop: Option<&crate::db::StopContext>,
    ) -> Result<bool> {
        if !self.accept_stop(run_id, |store| {
            RunsDb(store).accept_run_stop(run_id, Some(reason), stop)
        })? {
            return Ok(false);
        }
        self.deliver_cancel(backend, run_id).await?;
        Ok(true)
    }

    pub fn accept_stop(
        &self,
        run_id: &str,
        accept: impl FnOnce(&store::Store) -> Result<Option<i64>>,
    ) -> Result<bool> {
        if accept(&self.store())?.is_none() {
            return Ok(false);
        }
        super::locks::hold(run_id);
        self.memory().retries.remove(run_id);
        if let Some(_gate) = self.try_gate(run_id) {
            self.commit(run_id, |phase, state| {
                if phase == Phase::Submitting && state.submission_fence.is_none() {
                    Change::terminal(Phase::Cancelled, None)
                } else {
                    Change::default()
                }
            })?;
        }
        let (run, state) = self.load(run_id)?;
        let phase = phase_of(&run)?;
        if !phase.is_terminal() {
            self.bus.publish(super::bus::RunEvent::Changed {
                run_id: run_id.into(),
                phase,
                contact: state.contact,
                cancelling: true,
            });
        }
        Ok(true)
    }

    pub fn abandon(&self, run_id: &str) -> Result<bool> {
        if RunsDb(&self.store())
            .accept_run_stop(run_id, Some("Abandoned."), None)?
            .is_none()
        {
            return Ok(false);
        }
        super::locks::hold(run_id);
        self.memory().retries.remove(run_id);
        let now = self.clock.wall_ms();
        self.commit(run_id, |_, _| Change {
            contact: Some(Contact::Unreconciled {
                since: now,
                detail: ABANDONED.into(),
            }),
            ..Change::terminal(Phase::Lost, Some(ABANDONED.into()))
        })?;
        Ok(true)
    }
}

fn codex_running_turn_identity(thread: &str) -> Option<turns::db::InvocationIdentity> {
    let (harness, key, model) = agents::running_turn_attribution(thread)?;
    let rerouted =
        turns::db::native_invocation_identity(&store::Store::open().ok()?, &harness, &key)
            .ok()
            .flatten()
            .map(|identity| identity.model);
    Some(turns::db::InvocationIdentity {
        harness,
        model: rerouted.or(model)?,
        provider: None,
    })
}

fn invocation_identity(
    args: &ExpRunArgs,
) -> system::error::Result<Option<turns::db::InvocationIdentity>> {
    let identity: Option<turns::db::InvocationIdentity> = match &args.invocation_context {
        Some(json) => Some(serde_json::from_str(json)?),
        None => args
            .codex_thread_id
            .as_deref()
            .and_then(codex_running_turn_identity),
    };
    if let Some(identity) = &identity {
        identity.validate()?;
    }
    Ok(identity)
}

pub struct Submission {
    pub run_id: String,
    pub experiment: LocalExperiment,
    pub source: SourceSnapshot,
    pub command: String,
    pub launch: LaunchSpec,
    pub monitor_config: Option<serde_json::Value>,
    pub telemetry_report: Option<serde_json::Value>,
}

pub async fn submit<F, Fut>(owners: store::Owners, args: &ExpRunArgs, insert: F) -> Result<String>
where
    F: FnOnce(Submission) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let mut spec = args.run_spec();
    compute::validate_run_args(&spec)?;
    let backend_id = spec.backend.as_deref().unwrap_or("local");
    let store = Store::open()?;
    let own = super::experiments::experiment_project_settings(&args.exp_id)?;
    spec.project.k8s_namespace = own.k8s_namespace;
    spec.project.slurm = own.slurm;
    let preflight = compute::check(&spec).await?;
    if !preflight.ready {
        return Err(anyhow!(
            "{}",
            preflight
                .detail
                .filter(|detail| !detail.trim().is_empty())
                .unwrap_or_else(|| "Compute backend is not ready.".to_string())
        ));
    }
    let artifacts_lock = RunsDb(&store).run_artifacts_lock()?;
    let deadline = std::time::Instant::now() + crate::db::RUN_ARTIFACTS_WAIT;
    let _artifacts_guard = loop {
        match artifacts_lock.try_read() {
            Ok(guard) => break guard,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(crate::db::RUN_ARTIFACTS_POLL).await;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Err(anyhow!("Run artifacts are busy; retry the run submission."))
            }
            Err(error) => return Err(error.into()),
        }
    };
    let experiment = RunsDb(&store)
        .get_local_experiment(&args.exp_id)?
        .ok_or_else(|| anyhow!("Local experiment {} not found.", args.exp_id))?;
    let project = ::projects::get_local_project(&store, &experiment.project_id)?
        .ok_or_else(|| anyhow!("Local project {} not found.", experiment.project_id))?;
    spec.project.id = project.id.clone();
    spec.project.repo_path = project.repo_path.clone();
    let command =
        crate::experiments::effective_run_command(&experiment, project.run_command.as_deref())
            .ok_or_else(|| anyhow!("{}", system::shell_env::no_run_command(&project.id)))?
            .to_string();
    let run_id = uuid::Uuid::new_v4().to_string();
    let (source, launch) = compute::plan(&spec, &project, &experiment, &run_id, &command).await?;

    let chat_session = args.chat_session_id.clone();
    let chat_harness = match &chat_session {
        Some(session) => owners
            .chats
            .get_chat_session(&store, session)?
            .map(|chat| chat.harness),
        None => None,
    };
    let identity = invocation_identity(args)?;
    let report = (backend_id != "openresearch")
        .then(|| {
            let (harness, properties) = run_attribution(
                identity.as_ref(),
                chat_harness,
                args.agent_origin.as_deref(),
            );
            account::telemetry::staged(account::telemetry::Event::ExperimentFinished {
                harness: harness.as_ref().map(agents::telemetry_harness),
                properties,
            })
        })
        .flatten()
        .map(|(_, payload)| payload);

    let dir = system::paths::data_dir().join("submission-locks");
    std::fs::create_dir_all(&dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join(&experiment.id))?;
    let mut lock = fd_lock::RwLock::new(file);
    let _guard = lock.write()?;
    if !args.force {
        if let Some(run) = RunsDb(&store)
            .list_runs_by_experiment(&experiment.id)?
            .into_iter()
            .find(|run| !crate::db::is_terminal_status(&run.status))
        {
            return Err(anyhow!(
                "Run {} is already in flight for this experiment ({}). Wait for it with \
                 `orx exp wait {exp}`; cancel it with `orx exp cancel {exp}` only if it \
                 should stop, or pass --force to launch anyway.",
                run.id,
                run.status,
                exp = experiment.id
            ));
        }
    }
    let settings = RunsDb(&store).experiment_monitor_settings(&experiment.id)?;
    let has_time_limit = launch.options["timeout_seconds"]
        .as_i64()
        .is_some_and(|seconds| seconds > 0);
    let monitor_config = super::rules::freeze(&experiment.id, settings.as_ref(), has_time_limit)?;
    let branch = experiment.branch_name.clone();
    insert(Submission {
        run_id: run_id.clone(),
        experiment,
        source,
        command,
        launch,
        monitor_config,
        telemetry_report: report,
    })
    .await?;
    if project.github_enabled() {
        if let Err(error) = projects::git::Repo::open(&project.repo_path).publish(
            &branch,
            &project.github_owner,
            &project.github_repo,
        ) {
            eprintln!(
                "GitHub sync could not start; compute is already running from the source snapshot: {error}"
            );
        }
    }
    Ok(run_id)
}

fn run_attribution(
    identity: Option<&turns::db::InvocationIdentity>,
    chat_harness: Option<agents::Harness>,
    agent_origin: Option<&str>,
) -> (Option<agents::Harness>, serde_json::Value) {
    let identity = identity.filter(|identity| {
        chat_harness
            .as_ref()
            .is_none_or(|harness| *harness == identity.harness)
    });
    let (harness, model, provider, attribution, reason) = match (identity, chat_harness) {
        (Some(identity), _) => (
            Some(identity.harness.clone()),
            Some(identity.model.clone()),
            identity.provider.clone(),
            "exact",
            None,
        ),
        (None, Some(harness)) => (
            Some(harness),
            None,
            None,
            "unresolved",
            Some("invoker_not_linked"),
        ),
        // The origin can arrive over HTTP: only the known marker labels reach telemetry.
        (None, None) => match agent_origin.filter(|origin| agents::known_origin(origin)) {
            Some(origin) => (
                origin.parse().ok(),
                None,
                None,
                "unresolved",
                Some("external_agent"),
            ),
            None => (None, None, None, "manual", None),
        },
    };
    let properties = serde_json::json!({
        "harness": null,
        "model": model,
        "provider": provider,
        "attribution": attribution,
        "attributionReason": reason,
        "status": "failed",
    });
    (harness, properties)
}
