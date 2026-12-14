use crate::compute::api::RunSpec;
use crate::compute::ssh_identity;
use crate::jobs::openresearch;
use account::openresearch::list_orgs;
use store::LaunchSpec;
use system::error::{anyhow, Result};

pub async fn launch_spec(spec: &RunSpec) -> Result<LaunchSpec> {
    if spec.host.is_some() {
        return Err(anyhow!(
            "--host doesn't apply to --backend openresearch — the box is provisioned \
             for you (use --backend ssh to run on your own machine)."
        ));
    }
    if spec.manifest.is_some() {
        return Err(anyhow!("--manifest is k8s-only."));
    }
    if spec.image.is_some() {
        return Err(anyhow!(
            "--image doesn't apply to --backend openresearch — provider base images are fixed \
             by OpenResearch; install project dependencies from the project's lockfile in the \
             run command."
        ));
    }
    let flavor = spec.flavor.clone().ok_or_else(|| {
        anyhow!(
            "--backend openresearch requires --flavor: a GPU id like h100_sxm[:count] \
             or a CPU flavor like cpu5c[:vcpus]. See `orx compute` for the catalog."
        )
    })?;
    openresearch::parse_flavor(&flavor, spec.disk.unwrap_or(100), spec.provider.clone())?;
    let timeout_seconds = match &spec.timeout {
        Some(t) => crate::jobs::huggingface::parse_timeout(t)?,
        None => 4 * 3600,
    };

    let creds = account::credentials::load_credentials()
        .await?
        .ok_or_else(|| anyhow!("OpenResearch requires `orx login`."))?;

    let org_id = match &spec.org {
        Some(org) => org.clone(),
        None => {
            let orgs = list_orgs(&creds).await?.orgs;
            match orgs.len() {
                0 => {
                    return Err(anyhow!(
                        "You belong to no organization — create an OpenResearch organization first."
                    ))
                }
                1 => orgs[0].id.clone(),
                _ => {
                    let rows = orgs
                        .iter()
                        .map(|o| format!("  {}  {}", o.id, o.name))
                        .collect::<Vec<_>>()
                        .join("\n");
                    return Err(anyhow!(
                        "You belong to several orgs — pass --org <id>:\n{rows}"
                    ));
                }
            }
        }
    };

    match ssh_identity::check(&creds).await {
        ssh_identity::KeyStatus::Matched { matched } => {
            if let Some(private) = ssh_identity::locked(&matched).await {
                let problem = format!(
                    "{} needs its passphrase, and no SSH agent holds it, so orx can't reach a box with it. {}, then launch again.",
                    ssh_identity::tilde(&private),
                    ssh_identity::unlock_hint(&private)
                );
                if cfg!(target_os = "macos") || !ssh_identity::offered_identities().await.1 {
                    eprintln!("warning: {problem}");
                } else {
                    return Err(anyhow!("{problem}"));
                }
            }
        }
        ssh_identity::KeyStatus::Unknown { reason } => {
            eprintln!("warning: could not check your registered SSH keys: {reason}");
        }
        ssh_identity::KeyStatus::NoneRegistered { local } => {
            return Err(anyhow!(
                "{}\n\n{}",
                ssh_identity::diagnosis(&[]),
                ssh_identity::remediation(&[], &local)
            ));
        }
        ssh_identity::KeyStatus::NoLocalMatch { registered, local } => {
            eprintln!(
                "warning: {}\n\n{}",
                ssh_identity::diagnosis(&registered),
                ssh_identity::remediation(&registered, &local)
            );
        }
    }

    Ok(LaunchSpec {
        kind: "openresearch_job".into(),
        target: Some(org_id),
        options: serde_json::json!({
            "flavor": flavor,
            "disk_gb": spec.disk.unwrap_or(100),
            "provider": spec.provider,
            "timeout_seconds": timeout_seconds,
        }),
    })
}

pub(crate) fn billing_friendly(err: system::error::Error) -> system::error::Error {
    let text = err.to_string();
    if !text.contains("(402 ") {
        return err;
    }
    let url = text
        .split("checkoutUrl\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .map(|u| format!(" Top up at {u}"))
        .unwrap_or_default();
    anyhow!("Your org has no available compute balance, so no box was provisioned.{url}")
}
