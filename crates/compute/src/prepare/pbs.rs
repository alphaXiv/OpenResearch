use crate::api::{LaunchSpec, RunSpec};
use orx_host_proto::PbsConfig;
use serde::Deserialize;
use system::error::{anyhow, bail, Context, Result};

#[derive(Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PbsSettings {
    pub host: String,
    pub image: String,
    pub resource: String,
    pub data_dir: String,
    pub code_dir: String,
    pub remote_root: String,
    pub walltime: String,
    pub docker_args: String,
    #[serde(default)]
    pub lock_resource: bool,
}

pub fn settings() -> Result<PbsSettings> {
    let path = system::config::config_dir().join("pbs.json");
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("Cannot read PBS configuration at {}", path.display()))?;
    let settings: PbsSettings = serde_json::from_str(&raw)
        .with_context(|| format!("Invalid PBS configuration at {}", path.display()))?;
    settings.validate()?;
    Ok(settings)
}
impl PbsSettings {
    fn validate(&self) -> Result<()> {
        let settings = self;
        let path = system::config::config_dir().join("pbs.json");
        if settings.host.is_empty()
            || settings.host.starts_with('-')
            || !settings
                .host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            bail!(
                "Set host to a PBS login node SSH alias in {}",
                path.display()
            )
        }
        system::settings::validate_remote_root(&self.remote_root)?;
        self.container()?
            .validate(&self.remote_root, "")
            .map_err(|e| anyhow!(e))
    }
    fn container(&self) -> Result<PbsConfig> {
        let shm_gb = self
            .docker_args
            .strip_prefix("--ipc=host --shm-size ")
            .and_then(|v| v.strip_suffix('G'))
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| {
                anyhow!("PBS dockerArgs must use --ipc=host --shm-size NG with a numeric size N")
            })?;
        Ok(PbsConfig {
            resource: self.resource.trim_start_matches("nodes=1:gpus=").into(),
            walltime: self.walltime.clone(),
            image: self.image.clone(),
            data_dir: self.data_dir.clone(),
            code_dir: self.code_dir.clone(),
            shm_gb,
        })
    }
}
pub fn save(settings: PbsSettings) -> Result<PbsSettings> {
    settings.validate()?;
    let path = system::config::config_dir().join("pbs.json");
    let mut data = match std::fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(e) => return Err(e.into()),
    };
    data.extend(
        serde_json::to_value(&settings)?
            .as_object()
            .ok_or_else(|| anyhow!("Invalid PBS settings"))?
            .clone(),
    );
    system::atomic_write_with_mode(&path, &serde_json::to_vec_pretty(&data)?, Some(0o600))
        .with_context(|| format!("Could not save {}", path.display()))?;
    Ok(settings)
}

pub async fn launch_spec(
    spec: &RunSpec,
    source: &crate::SourceSnapshot,
    command: &str,
) -> Result<LaunchSpec> {
    let s = settings()?;
    if spec.host.as_ref().is_some_and(|h| h != &s.host) {
        bail!("Use the configured PBS login node {}", s.host)
    }
    let resource = spec
        .flavor
        .as_ref()
        .unwrap_or(&s.resource)
        .trim_start_matches("nodes=1:gpus=");
    if s.lock_resource && resource != s.resource.trim_start_matches("nodes=1:gpus=") {
        bail!("PBS resource is locked to {}", s.resource)
    }
    let mut config = s.container()?;
    let walltime = if let Some(timeout) = &spec.timeout {
        let t = crate::jobs::huggingface::parse_timeout(timeout)?;
        format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        s.walltime
    };
    config.walltime = walltime;
    config.resource = resource.to_owned();
    if let Some(image) = &spec.image {
        config.image = image.clone();
    }
    config
        .validate(&s.remote_root, command)
        .map_err(|e| anyhow!(e))?;
    let repo = spec.project.repo_path.clone();
    let revision = source.revision.clone();
    let check=tokio::task::spawn_blocking(move ||system::git::command()
        .current_dir(repo)
        .args(["grep","-IlE",r#"^[[:space:]]*[^#]*(CUDA_VISIBLE_DEVICES["']?[[:space:]]*\]?[[:space:]]*=|unset[[:space:]]+CUDA_VISIBLE_DEVICES|putenv\(["']CUDA_VISIBLE_DEVICES)"#,
        &revision,"--","*.sh","*.bash","*.py","*.pbs"])
        .output()).await?.context("Cannot check this commit for GPU overrides")?;
    match check.status.code() {
        Some(1) => {}
        Some(0) => bail!(
            "Remove CUDA_VISIBLE_DEVICES assignments before submitting to PBS. Check {}",
            String::from_utf8_lossy(&check.stdout).trim()
        ),
        _ => bail!(
            "Could not check PBS source files: {}",
            system::git::failure_detail(&check)
        ),
    }
    let launch = crate::adapters::ssh::LaunchOptions {
        run_sh: Some(format!(
            "{} {}",
            crate::TENSORBOARD_LOGDIR_EXPORT,
            crate::staged_script(command)
        )),
        root: Some(crate::adapters::ssh::engine_root(Some(&s.remote_root))),
        ..Default::default()
    };
    let mut options = serde_json::to_value(launch)?;
    options["pbs"] = serde_json::to_value(config)?;
    Ok(LaunchSpec {
        kind: "pbs_job".into(),
        target: Some(s.host),
        options,
    })
}
