use clap::Args;
use sha2::{Digest, Sha256};

use crate::error::{anyhow, Result};
use crate::store::{RunStoreExt as _, Store};

#[derive(Args, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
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
    /// CPU-only Vercel Sandbox microVM on your own Vercel project), `openresearch`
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
    /// 4 on Hobby, 8 on Pro, and 32 on Enterprise). With `--backend openresearch`: a GPU id from `orx compute`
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
    /// vercel/sandbox/python:3.14). With
    /// `--backend k8s`, set the image in the manifest instead.
    #[arg(long)]
    pub image: Option<String>,
    /// Job timeout (with `--backend hf/modal/vercel/k8s/slurm/openresearch`): 90s,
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
    pub caller_compute_settings: Option<LaunchSettings>,
}

impl ExpRunArgs {
    pub fn invocation_identity(&self) -> Result<Option<orx_store::InvocationIdentity>> {
        let identity: Option<orx_store::InvocationIdentity> = match &self.invocation_context {
            Some(json) => Some(serde_json::from_str(json)?),
            None => self.codex_thread_id.as_deref().and_then(|thread| {
                orx_agents::harness::codex::running_turn_identity(thread, |key| {
                    Store::open()
                        .ok()?
                        .native_invocation_identity("codex", key)
                        .ok()?
                })
            }),
        };
        if let Some(identity) = &identity {
            identity.validate()?;
        }
        Ok(identity)
    }
}

pub fn absolute_config_dir() -> std::path::PathBuf {
    let dir = orx_system::config::config_dir();
    std::path::absolute(&dir).unwrap_or(dir)
}

pub type LaunchSettings = std::collections::BTreeMap<String, Option<String>>;

pub async fn launch_settings(args: &ExpRunArgs) -> Result<Option<(LaunchSettings, bool)>> {
    use orx_compute::jobs::{kubernetes, ray, slurm};

    Ok(Some(match args.backend.as_deref().unwrap_or("local") {
        "k8s" => {
            let file = kubernetes::load_settings()?;
            let set = file.is_some();
            let file = file.unwrap_or_default();
            let settings = LaunchSettings::from([
                ("context".into(), file.context),
                ("namespace".into(), Some(file.namespace)),
            ]);
            (settings, set)
        }
        "slurm" => {
            let file = slurm::load_settings()?;
            let set = file.is_some();
            let file = file.unwrap_or_default();
            let sbatch_args: Vec<_> = file.sbatch_args.iter().chain(&args.sbatch_args).collect();
            let sbatch_args = serde_json::to_string(&sbatch_args)?;
            let settings = LaunchSettings::from([
                ("host".into(), args.host.clone().or(file.host)),
                (
                    "partition".into(),
                    args.partition.clone().or(file.partition),
                ),
                ("account".into(), file.account),
                ("remoteRoot".into(), file.remote_root),
                ("timeLimit".into(), args.timeout.clone().or(file.time_limit)),
                (
                    "cpusPerTask".into(),
                    args.cpus.or(file.cpus_per_task).map(|n| n.to_string()),
                ),
                ("mem".into(), args.mem.clone().or(file.mem)),
                ("qos".into(), args.qos.clone().or(file.qos)),
                ("sbatchArgs".into(), Some(sbatch_args)),
                (
                    "requestOneTask".into(),
                    Some((file.request_one_task != Some(false)).to_string()),
                ),
            ]);
            (settings, set)
        }
        "ray" => {
            let set = ray::load_settings()?
                .and_then(|file| file.address)
                .is_some_and(|address| !address.trim().is_empty());
            let address = Some(ray::resolve_address(None));
            (LaunchSettings::from([("address".into(), address)]), set)
        }
        "openresearch" => {
            let credentials = orx_account::config::load_credentials().await?;
            let set = credentials.is_some();
            let (url, token) = credentials
                .map(|credentials| {
                    let digest = format!("{:x}", Sha256::digest(credentials.token.as_bytes()));
                    (credentials.api_url, format!("sha256:{}", &digest[..12]))
                })
                .unzip();
            let settings = LaunchSettings::from([("apiUrl".into(), url), ("token".into(), token)]);
            (settings, set)
        }
        _ => return Ok(None),
    }))
}

pub async fn require_caller_settings(args: &ExpRunArgs, own_dir: &std::path::Path) -> Result<()> {
    let Some(caller_dir) = args.caller_config_dir.as_deref() else {
        return Ok(());
    };
    let same_dir = caller_dir == own_dir
        || crate::paths::canonicalize(caller_dir)
            .ok()
            .zip(crate::paths::canonicalize(own_dir).ok())
            .is_some_and(|(a, b)| a == b);
    if same_dir {
        return Ok(());
    }
    let Some((own, _)) = launch_settings(args).await? else {
        return Ok(());
    };

    let base = own_dir.parent().unwrap_or(own_dir);
    let fix = format!(
        "Set XDG_CONFIG_HOME to {} and re-run, or restart orx up from this environment.",
        base.display()
    );
    let Some(caller) = &args.caller_compute_settings else {
        return Err(anyhow!(
            "This command uses the compute settings in {}, but orx up launches runs with \
             the settings in {}. {fix}",
            caller_dir.display(),
            own_dir.display(),
        ));
    };
    let shown = |value: &Option<String>| value.as_deref().unwrap_or("unset").to_string();
    let differences: Vec<String> = caller
        .iter()
        .filter_map(|(name, value)| {
            let theirs = own.get(name).filter(|theirs| *theirs != value)?;
            Some(format!("{name} {} vs {}", shown(value), shown(theirs)))
        })
        .collect();
    if differences.is_empty() {
        return Ok(());
    }
    Err(anyhow!(
        "This command's {} settings in {} differ from those orx up launches runs with, in {}: \
         {}. {fix}",
        args.backend.as_deref().unwrap_or("local"),
        caller_dir.display(),
        own_dir.display(),
        differences.join("; "),
    ))
}
