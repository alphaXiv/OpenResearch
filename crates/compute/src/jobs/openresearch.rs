use std::time::Duration;

use account::credentials::Credentials;
use account::openresearch::{OpenResearch, SandboxTarget};
use system::error::{anyhow, Result};

pub fn run_dir(run_id: &str) -> String {
    format!(".orx/runs/{run_id}")
}

pub fn parse_flavor(flavor: &str, disk_gb: i64, provider: Option<String>) -> Result<SandboxTarget> {
    let flavor = flavor.trim();
    let (base, count) = match flavor.split_once(':') {
        Some((base, count)) => {
            let count: i64 = count.parse().ok().filter(|c| *c >= 1).ok_or_else(|| {
                anyhow!(
                    "Bad --flavor '{flavor}': the ':{count}' suffix must be a positive \
                     count (GPUs) or vCPU tier. See `orx compute` for available shapes."
                )
            })?;
            (base, Some(count))
        }
        None => (flavor, None),
    };
    if base.is_empty() {
        return Err(anyhow!(
            "--flavor is empty. Pass a GPU id like h100_sxm[:count] or a CPU flavor \
             like cpu5c[:vcpus] — see `orx compute`."
        ));
    }
    if base.to_ascii_lowercase().starts_with("cpu") {
        Ok(SandboxTarget::NewCpu {
            cpu_flavor: base.to_ascii_lowercase(),
            vcpu_count: count.unwrap_or(8),
        })
    } else {
        Ok(SandboxTarget::New {
            gpu: base.to_ascii_uppercase(),
            gpu_count: count.unwrap_or(1),
            disk_gb,
            provider,
        })
    }
}

pub fn wrap_with_timeout(script: &str, timeout_secs: u64) -> String {
    format!(
        "timeout --signal=TERM --kill-after=30s {timeout_secs} bash -c {q}\n\
         rc=$?\n\
         if [ \"$rc\" = 124 ]; then echo \"orx: run timed out after {timeout_secs}s\" >&2; fi\n\
         exit $rc",
        q = system::process::sh_quote(script),
    )
}

pub(crate) fn is_not_found_error(message: &str) -> bool {
    message.contains("(404 ")
}

/// OpenResearch hides a box from an account outside its organization, so a 404 for it says
/// nothing about whether it still bills.
#[derive(Debug)]
pub struct OtherAccount(pub String);

impl std::fmt::Display for OtherAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OtherAccount {}

pub(crate) async fn confirm_gone(creds: &Credentials, org: &str, sandbox_id: &str) -> Result<()> {
    if OpenResearch::new(creds)
        .orgs()
        .await?
        .orgs
        .iter()
        .any(|member| member.id == org)
    {
        return Ok(());
    }
    let account = OpenResearch::new(creds)
        .current_user()
        .await
        .map_or_else(|_| "signed in now".into(), |me| me.user.email);
    Err(OtherAccount(format!(
        "OpenResearch can't show box {sandbox_id} to the account {account}, which isn't in organization {org} that launched it, so orx can't tell whether it still runs. Sign in with an account in that organization (`orx login`)."
    ))
    .into())
}

pub async fn teardown(creds: &Credentials, org: &str, sandbox_id: &str) -> Result<()> {
    let mut last = None;
    for backoff_secs in [0u64, 2, 5, 10] {
        if backoff_secs > 0 {
            tokio::time::sleep(system::config::paced(Duration::from_secs(backoff_secs))).await;
        }
        match OpenResearch::new(creds).delete_sandbox(sandbox_id).await {
            Ok(()) => return Ok(()),
            Err(err) if is_not_found_error(&err.to_string()) => {
                return confirm_gone(creds, org, sandbox_id).await
            }
            Err(err) => last = Some(err),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("teardown failed")))
}
