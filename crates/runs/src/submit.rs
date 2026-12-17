use std::path::Path;

use super::reconcile::{is_tombstone, Change, ABANDONED};
use super::{
    handle_of, phase_of, process, Backend, Engine, Fence, Handle, LaunchError, Phase, Recovery,
    RunIntent, StoreFence,
};
use compute::SourceSnapshot;
use store::{
    Contact, EngineRunState, LaunchSpec, LocalExperiment, Store, SubmissionFence, SubmittingRun,
};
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
        self.store().insert_submitting_run(run)?;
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
        if !self.store().set_submission_fence(run_id, attempt, &fence)? {
            self.commit(run_id, |phase, state| {
                if state.submission_fence.is_some() {
                    return Change::default();
                }
                end_attempt(attempt, phase, state, None)
            })?;
            return Ok(None);
        }
        let (run, state) = self.load(run_id)?;
        let intent = RunIntent::new(run, &state)?;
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
                let cleared = self.store().clear_submission_fence(run_id, attempt)?;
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
            let intent = RunIntent::new(run, &state)?;
            let recovery_fence = StoreFence {
                store: &self.store,
                run_id,
                attempt,
                taken_at: fence.taken_at,
            };
            match backend
                .recover_with_cancel(&intent, &|| recovery_fence.cancelled())
                .await
            {
                Recovery::Found(handle) => {
                    return self.found(backend, run_id, attempt, handle).await
                }
                Recovery::Absent if tombstone => {
                    return self.commit(run_id, |_, _| Change::contact(Contact::Live))
                }
                Recovery::Absent => {
                    if !self.store().advance_submission_attempt(run_id, attempt)? {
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
        stop: Option<&store::StopContext>,
    ) -> Result<bool> {
        if !self.accept_stop(run_id, |store| {
            store.accept_run_stop(run_id, Some(reason), stop)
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
        if self
            .store()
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

#[derive(clap::Args, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExpRunArgs {
    #[serde(rename = "experimentId")]
    pub exp_id: String,
    /// Estimate stage and total duration from the parent, and their cost on the chosen compute,
    /// without launching a run.
    #[arg(long)]
    #[serde(skip)]
    pub estimate: bool,
    /// Disk in GB for a `--backend openresearch` instance (default 100).
    #[arg(long)]
    pub disk: Option<i64>,
    /// Provider for a `--backend openresearch` GPU flavor. When omitted, the
    /// cheapest qualified offer is selected.
    #[arg(long)]
    pub provider: Option<String>,
    /// orx-supervised executor: `hf` (Hugging Face Jobs,
    /// billed to your HF account), `modal` (a Modal Sandbox on your own Modal
    /// account, billed per second), `k8s` (a Job on your own Kubernetes
    /// cluster), `ssh` (a detached process on one of your own boxes), `slurm`
    /// (a batch job on your Slurm cluster, submitted via its login node),
    /// `ray` (a job on your Ray cluster, via the Ray Jobs API), `vercel` (a
    /// CPU-only Vercel Sandbox microVM on your own Vercel project), `boxd` (a
    /// CPU-only boxd machine, deleted when the run ends), `openresearch`
    /// (an ephemeral OpenResearch GPU/CPU box billed to your org; needs
    /// `orx login`), `tinker` (a local controller using remote Tinker model
    /// compute), or `local` (a detached process on this machine). k8s,
    /// ssh, slurm, ray, openresearch, tinker, and local are local
    /// experiments only. The run engine in the OpenResearch server submits
    /// the job and records its status and logs locally. Omitted on a local experiment: launches on
    /// the configured default compute target, if set.
    #[arg(long)]
    pub backend: Option<String>,
    /// Hardware flavor. With `--backend hf`: t4-small, a10g-small, a100-large,
    /// h200, … With `--backend modal`: a Modal GPU (t4, l4, a10g, a100,
    /// a100-80gb, l40s, h100, h200, or e.g. h100:2) or cpu/cpu-large. With
    /// `--backend slurm`: a GPU request as a GRES spec (h100:2 → --gres=gpu:h100:2;
    /// plain `gpu` → one GPU; `cpu` → none; omitted uses the default flavor, if
    /// the default backend is slurm, else none). With `--backend ray`: optional
    /// entrypoint resources (`cpu:2`, `gpu:1`, `gpu:1,mem:8GiB`; omit to reserve
    /// nothing). With `--backend vercel`: optional vCPUs (cpu = 2, cpu-<n> or
    /// <n>: 1 or an even number up to 32; 2 GB memory each; plans cap this at
    /// 4 on Hobby, 8 on Pro, and 32 on Enterprise). With `--backend boxd`: cpu (the org's
    /// default size), or 1, 2, 4 or 8 vCPUs with 4 GiB each. With `--backend openresearch`: a GPU id from `orx compute`
    /// (h100_sxm, or h100_sxm:2 for two) or a CPU flavor (cpu5c/cpu5g/cpu5m, or
    /// cpu5c:32 for the vCPU tier). Not used by k8s (see --manifest) or ssh
    /// (see --host).
    #[arg(long)]
    pub flavor: Option<String>,
    /// The org to bill the box to (with `--backend openresearch`). Omit when
    /// you belong to exactly one org.
    #[arg(long)]
    pub org: Option<String>,
    /// The ~/.ssh/config host alias (SSH defaults to its saved default host), or the
    /// cluster login node (with `--backend slurm`; defaults to the slurm
    /// settings' host).
    #[arg(long)]
    pub host: Option<String>,
    /// Existing running Docker container on the SSH host (name or ID).
    #[arg(long, conflicts_with = "no_container")]
    pub container: Option<String>,
    /// Run directly on the SSH host, overriding its saved container.
    #[arg(long)]
    #[serde(default)]
    pub no_container: bool,
    /// Repo-relative path to the k8s manifest on the experiment branch (with
    /// `--backend k8s`; default .orx/k8s.yaml). The manifest declares the run's
    /// resources — image, GPUs, topology — and orx injects the run script, env
    /// Secret, labels, and a default timeout. See `orx skill` for the contract.
    #[arg(long)]
    pub manifest: Option<String>,
    /// Docker image for the job (with `--backend hf/modal`). Defaults to
    /// python:3.12 on CPU flavors, a CUDA pytorch image otherwise. With
    /// `--backend vercel`, a Vercel Container Registry image (default
    /// vercel/sandbox/python:3.14). Refused by `--backend boxd`. With
    /// `--backend k8s`, set the image in the manifest instead.
    #[arg(long)]
    pub image: Option<String>,
    /// Job timeout (with `--backend hf/modal/vercel/boxd/k8s/slurm/openresearch`): 90s,
    /// 30m, 4h, 1d. Default 4h (HF's own default is only 30 minutes; Vercel
    /// defaults to 40m on Hobby so a 45-minute session still includes 5 minutes
    /// to read logs and the exit status, and caps a session at 24h otherwise). With
    /// `--backend k8s` it counts from the run's start, excluding the wait for a
    /// node or image, unless the manifest sets activeDeadlineSeconds. With `--backend slurm` it becomes `#SBATCH --time=` and
    /// has no 4h default — unset falls back to the slurm settings, then the
    /// cluster's own limit. With `--backend openresearch` it bounds the run's
    /// wall clock on the box (the box itself is deleted when the run ends).
    /// Not supported with `--backend ray` (Ray Jobs have no time limit).
    #[arg(long)]
    pub timeout: Option<String>,
    /// Cores for the job (with `--backend slurm`): `#SBATCH --cpus-per-task=`.
    /// Omitted falls back to the slurm settings, then the partition default —
    /// which on many clusters is a single core, whatever the GPU request.
    #[arg(long)]
    pub cpus: Option<u32>,
    /// Host memory for the job (with `--backend slurm`): `#SBATCH --mem=`, in
    /// Slurm's own syntax (64G, 4000M, or a bare number for megabytes).
    /// Omitted falls back to the slurm settings, then the partition default,
    /// which is usually `DefMemPerCPU` × the core count — so raising `--cpus`
    /// raises memory with it.
    #[arg(long)]
    pub mem: Option<String>,
    /// Slurm partition for this run; overrides the saved default. Accepts comma-separated names.
    #[arg(long)]
    pub partition: Option<String>,
    /// Slurm quality of service for this run (`#SBATCH --qos=`); overrides the saved default.
    #[arg(long)]
    pub qos: Option<String>,
    /// Slurm nodes to run on (`#SBATCH --nodelist=`), e.g. node[01-04].
    #[arg(long)]
    pub nodelist: Option<String>,
    /// Slurm node features to require (`#SBATCH --constraint=`), e.g. a100&ib.
    #[arg(long)]
    pub constraint: Option<String>,
    /// Slurm nodes to avoid (`#SBATCH --exclude=`), e.g. node07.
    #[arg(long)]
    pub exclude: Option<String>,
    /// An extra `#SBATCH` line for this run, such as --sbatch-arg='--rsc g=1'; repeatable,
    /// written after the saved ones. Options orx writes itself are refused.
    #[arg(long = "sbatch-arg", value_name = "ARG", allow_hyphen_values = true)]
    #[serde(default)]
    pub sbatch_args: Vec<String>,
    /// Launch even when another run is already in flight for this experiment.
    #[arg(long)]
    #[serde(default)]
    pub force: bool,
    /// The chat that ran `orx exp run`, which `orx up` takes from the request's caller.
    #[arg(skip)]
    #[serde(skip)]
    pub chat_session_id: Option<String>,
    #[arg(long, hide = true)]
    pub invocation_context: Option<String>,
    /// The native agent CLI whose shell ran `orx exp run`, read once in that process.
    #[arg(skip)]
    pub agent_origin: Option<String>,
    /// The Codex thread whose turn ran `orx exp run`, read once in that process.
    #[arg(skip)]
    #[serde(default)]
    pub codex_thread_id: Option<String>,
    /// The caller's compute settings, which must be the server's.
    #[arg(skip)]
    #[serde(default)]
    pub caller_config_dir: Option<std::path::PathBuf>,
    /// The caller's interpreter overrides (`ORX_MODAL_PYTHON`, …), which must be the server's.
    #[arg(skip)]
    #[serde(default)]
    pub caller_python_overrides: std::collections::BTreeMap<String, String>,
    /// What the caller's config dir sets for this backend; absent from an orx that sends only
    /// the dir.
    #[arg(skip)]
    #[serde(default)]
    pub caller_compute_settings: Option<std::collections::BTreeMap<String, Option<String>>>,
}

fn codex_running_turn_identity(thread: &str) -> Option<store::InvocationIdentity> {
    let (turn, model) = agents::codex::running_turn_model(thread)?;
    let key = agents::codex::reroute_key(thread, &turn);
    let rerouted = store::Store::open()
        .ok()?
        .native_invocation_identity("codex", &key)
        .ok()
        .flatten()
        .map(|identity| identity.model);
    Some(store::InvocationIdentity {
        harness: "codex".into(),
        model: rerouted.or(model)?,
        provider: None,
    })
}

impl ExpRunArgs {
    pub fn run_spec(&self) -> compute::api::RunSpec {
        compute::api::RunSpec {
            exp_id: self.exp_id.clone(),
            backend: self.backend.clone(),
            flavor: self.flavor.clone(),
            image: self.image.clone(),
            timeout: self.timeout.clone(),
            host: self.host.clone(),
            container: self.container.clone(),
            no_container: self.no_container,
            manifest: self.manifest.clone(),
            org: self.org.clone(),
            disk: self.disk,
            provider: self.provider.clone(),
            cpus: self.cpus,
            mem: self.mem.clone(),
            partition: self.partition.clone(),
            qos: self.qos.clone(),
            nodelist: self.nodelist.clone(),
            constraint: self.constraint.clone(),
            exclude: self.exclude.clone(),
            sbatch_args: self.sbatch_args.clone(),
            caller_python_overrides: self.caller_python_overrides.clone(),
            project: Default::default(),
        }
    }

    pub fn invocation_identity(&self) -> system::error::Result<Option<store::InvocationIdentity>> {
        let identity: Option<store::InvocationIdentity> = match &self.invocation_context {
            Some(json) => Some(serde_json::from_str(json)?),
            None => self
                .codex_thread_id
                .as_deref()
                .and_then(codex_running_turn_identity),
        };
        if let Some(identity) = &identity {
            identity.validate()?;
        }
        Ok(identity)
    }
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

pub async fn submit<F, Fut>(args: &ExpRunArgs, insert: F) -> Result<String>
where
    F: FnOnce(Submission) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let mut spec = args.run_spec();
    compute::validate_run_args(&spec)?;
    let backend_id = spec.backend.as_deref().unwrap_or("local");
    let backend = compute::backend(backend_id)?;
    let store = Store::open()?;
    let own = super::experiments::experiment_project_settings(&args.exp_id)?;
    spec.project.k8s_namespace = own.k8s_namespace;
    spec.project.slurm = own.slurm;
    let preflight = backend.preflight(&spec).await?;
    if !preflight.ready {
        return Err(anyhow!(
            "{}",
            preflight
                .detail
                .filter(|detail| !detail.trim().is_empty())
                .unwrap_or_else(|| "Compute backend is not ready.".to_string())
        ));
    }
    let artifacts_lock = store.run_artifacts_lock()?;
    let deadline = std::time::Instant::now() + store::RUN_ARTIFACTS_WAIT;
    let _artifacts_guard = loop {
        match artifacts_lock.try_read() {
            Ok(guard) => break guard,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(store::RUN_ARTIFACTS_POLL).await;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Err(anyhow!("Run artifacts are busy; retry the run submission."))
            }
            Err(error) => return Err(error.into()),
        }
    };
    let experiment = store
        .get_local_experiment(&args.exp_id)?
        .ok_or_else(|| anyhow!("Local experiment {} not found.", args.exp_id))?;
    let project = store
        .get_local_project(&experiment.project_id)?
        .ok_or_else(|| anyhow!("Local project {} not found.", experiment.project_id))?;
    spec.project.id = project.id.clone();
    spec.project.repo_path = project.repo_path.clone();
    let command =
        crate::experiments::effective_run_command(&experiment, project.run_command.as_deref())
            .ok_or_else(|| anyhow!("{}", system::invocation::no_run_command(&project.id)))?
            .to_string();
    let source = backend.stage_source(&project, &experiment).await?.0;
    let run_id = uuid::Uuid::new_v4().to_string();
    let launch = backend.prepare(&spec, &source, &run_id, &command).await?;

    let chat_session = args.chat_session_id.clone();
    let chat_harness = match &chat_session {
        Some(session) => store.get_chat_session(session)?.map(|chat| chat.harness),
        None => None,
    };
    let identity = args.invocation_identity()?;
    let report = (backend_id != "openresearch")
        .then(|| {
            account::telemetry::pending_event_payload(
                "experiment_finished",
                run_attribution(
                    identity.as_ref(),
                    chat_harness,
                    args.agent_origin.as_deref(),
                ),
            )
        })
        .flatten()
        .map(|(_, payload)| payload);

    let dir = system::data_dir::data_dir().join("submission-locks");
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
        if let Some(run) = store
            .list_runs_by_experiment(&experiment.id)?
            .into_iter()
            .find(|run| !store::is_terminal_status(&run.status))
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
    let settings = store.experiment_monitor_settings(&experiment.id)?;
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
        if let Err(error) = projects::git::spawn_branch_publication(
            Path::new(&project.repo_path),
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
    identity: Option<&store::InvocationIdentity>,
    chat_harness: Option<String>,
    agent_origin: Option<&str>,
) -> serde_json::Value {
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
        (None, None) => match agent_origin.filter(|origin| {
            ["claude-code", "codex", "opencode", "cursor", "unknown"].contains(origin)
        }) {
            Some(origin) => (
                Some(origin.to_string()).filter(|origin| origin != "unknown"),
                None,
                None,
                "unresolved",
                Some("external_agent"),
            ),
            None => (None, None, None, "manual", None),
        },
    };
    serde_json::json!({
        "harness": harness,
        "model": model,
        "provider": provider,
        "attribution": attribution,
        "attributionReason": reason,
        "status": "failed",
    })
}
