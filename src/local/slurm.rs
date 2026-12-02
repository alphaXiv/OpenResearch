//! Slurm launch intents: a batch job on a Slurm cluster reached via its login node.
//! `--host` names an `~/.ssh/config` alias (defaultable in the slurm settings); `--flavor`
//! asks for GPUs as a GRES spec, `--cpus`/`--mem` for cores and host memory.

use crate::error::{anyhow, Result};
use crate::jobs::{slurm, BackendDescriptor};
use crate::store::LaunchSpec;
use std::collections::BTreeMap;

/// The launch-summary line for a Slurm job that asked for cores or memory.
pub fn requested_resources(backend: &BackendDescriptor) -> Option<String> {
    if backend.cpus_per_task.is_none() && backend.mem.is_none() {
        return None;
    }
    Some(format!(
        "cpus {}  mem {}",
        backend
            .cpus_per_task
            .map_or_else(|| "partition default".into(), |c| c.to_string()),
        backend.mem.as_deref().unwrap_or("partition default")
    ))
}

/// The `exp status` line. Runs launched before cpus/mem were recorded may have
/// requested them, so an empty descriptor is unknown rather than the default.
pub fn status_resources(backend: &BackendDescriptor) -> String {
    match requested_resources(backend) {
        Some(resources) => format!("requested {resources}"),
        None => "requested cpus/mem: unknown (older run or partition default)".into(),
    }
}

pub fn launch_spec(args: &crate::ExpRunArgs, command: &str) -> Result<LaunchSpec> {
    if args.image.is_some() {
        return Err(anyhow!(
            "--image doesn't apply to --backend slurm — the job runs in your cluster \
             environment (modules/conda), not a container."
        ));
    }
    if args.manifest.is_some() {
        return Err(anyhow!("--manifest only applies with --backend k8s."));
    }
    // HF and Modal CPU shapes would become the nonsense GRES `gpu:cpu-basic` and die
    // with an opaque sbatch error.
    if let Some(flavor) = &args.flavor {
        let flavor = flavor.trim();
        if flavor.to_ascii_lowercase().starts_with("cpu") && !flavor.eq_ignore_ascii_case("cpu") {
            return Err(anyhow!(
                "--flavor {flavor} isn't a Slurm GPU request. For a CPU-only run pass \
                 --flavor cpu and ask for cores with --cpus (e.g. --cpus 8); for GPUs name \
                 them, e.g. --flavor h100:2."
            ));
        }
    }

    let mut settings = slurm::load_settings()?.unwrap_or_default();
    let own = crate::local::experiment_project_settings(&args.exp_id)?.slurm;
    settings.account = own.account.or(settings.account);
    settings.partition = own.partition.or(settings.partition);
    settings.qos = own.qos.or(settings.qos);
    if let Some(root) = &settings.remote_root {
        crate::jobs::ssh::validate_remote_root(root)?;
    }
    let host = args
        .host
        .clone()
        .or_else(|| settings.host.clone())
        .ok_or_else(|| {
            anyhow!(
                "--backend slurm needs a login node: pass --host <alias> (an ~/.ssh/config \
                 alias) or use a configured default Slurm host."
            )
        })?;

    let launch = crate::engine::adapters::ssh::LaunchOptions {
        run_sh: Some(format!(
            "{} {}",
            crate::compute::TENSORBOARD_LOGDIR_EXPORT,
            crate::compute::staged_script(command)
        )),
        root: Some(crate::engine::runtime::engine_root(
            settings.remote_root.as_deref(),
        )),
        ..Default::default()
    };
    let mut options = serde_json::to_value(launch)?;
    options["timeout_seconds"] = serde_json::to_value(slurm::resolve_time_limit(
        args.timeout.as_deref(),
        settings.time_limit.as_deref(),
    )?)?;
    let (directives, sbatch_args) = directives(args, settings)?;
    options["directives"] = serde_json::to_value(directives)?;
    options["sbatch_args"] = serde_json::to_value(sbatch_args)?;
    Ok(LaunchSpec {
        kind: "slurm_job".into(),
        target: Some(host),
        options,
    })
}

/// `#SBATCH` lines: the ones orx writes, where flags beat the saved defaults and neither
/// leaves the cluster's own, then the user's own arguments, saved before per-run.
fn directives(
    args: &crate::ExpRunArgs,
    settings: slurm::SlurmSettings,
) -> Result<(BTreeMap<String, String>, Vec<String>)> {
    let time_limit_secs =
        slurm::resolve_time_limit(args.timeout.as_deref(), settings.time_limit.as_deref())?;
    // Worth asking for explicitly on a GPU run: a partition that hands out one core and
    // `DefMemPerCPU` with it will starve a dataloader feeding an H100.
    let cpus_per_task = args.cpus.or(settings.cpus_per_task).filter(|c| *c > 0);
    let mem = match args.mem.as_deref().or(settings.mem.as_deref()) {
        Some(m) => Some(slurm::parse_mem(m)?),
        None => None,
    };
    // Some clusters' job-submit plugins refuse a job that names no task count; others refuse
    // `--ntasks` itself and turn this off.
    let mut directives = BTreeMap::new();
    if settings.request_one_task != Some(false) {
        directives.insert("ntasks".to_string(), "1".to_string());
    }
    let optional = [
        ("time", time_limit_secs.map(slurm::slurm_time)),
        ("partition", args.partition.clone().or(settings.partition)),
        ("account", settings.account),
        ("qos", args.qos.clone().or(settings.qos)),
        ("gres", args.flavor.as_deref().and_then(slurm::resolve_gres)),
        ("cpus-per-task", cpus_per_task.map(|c| c.to_string())),
        ("mem", mem),
        ("nodelist", args.nodelist.clone()),
        ("constraint", args.constraint.clone()),
        ("exclude", args.exclude.clone()),
    ];
    for (name, value) in optional {
        if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
            directives.insert(name.to_string(), value);
        }
    }

    let sbatch_args = settings
        .sbatch_args
        .iter()
        .chain(&args.sbatch_args)
        .map(|arg| slurm::parse_sbatch_arg(arg))
        .collect::<Result<Vec<_>>>()?;
    for (index, arg) in sbatch_args.iter().enumerate() {
        let Some(written) = slurm::repeated_line(arg, directives.keys().map(String::as_str)) else {
            continue;
        };
        if index < settings.sbatch_args.len() {
            return Err(anyhow!(
                "The saved sbatch option '{arg}' sets #SBATCH --{written}, which this run also \
                 sets. Leave that out of the run, or change the saved options with orx compute \
                 configure slurm --sbatch-arg."
            ));
        }
        let instead = match written {
            "ntasks" => {
                "To set your own, first: orx compute configure slurm --request-one-task false"
            }
            "time" => "Use --timeout instead",
            "partition" => "Use --partition instead",
            "account" => "Use orx compute configure slurm --account instead",
            "qos" => "Use --qos instead",
            "gres" => "Use --flavor instead",
            "cpus-per-task" => "Use --cpus instead",
            "mem" => "Use --mem instead",
            "nodelist" => "Use --nodelist instead",
            "constraint" => "Use --constraint instead",
            _ => "Use --exclude instead",
        };
        return Err(anyhow!(
            "--sbatch-arg '{arg}' sets #SBATCH --{written}, which orx already writes for this \
             run. {instead}."
        ));
    }
    Ok((directives, sbatch_args))
}
