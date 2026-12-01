//! OpenResearch backend — an ephemeral platform box per run.
//!
//! Unlike the other backends, the compute itself comes from the OpenResearch
//! API: submit provisions an org-billed GPU/CPU sandbox (`POST /sandboxes`),
//! the supervisor polls `GET /sandboxes/{id}` until the box is online, runs
//! the clone-and-run payload on it over ssh (the ssh backend's transport and
//! run-dir layout, via `BackendDescriptor::openresearch_ssh_target`), and
//! deletes the box (`DELETE /sandboxes/{id}`) once the run is terminal.
//! Auth is the `orx login` credentials, not a backend-specific token.

use std::time::Duration;

use crate::client::{current_user, delete_sandbox, list_orgs, SandboxTarget};
use crate::config::Credentials;
use crate::error::{anyhow, Result};

/// The remote run dir for a run, relative to `$HOME` (shared convention with
/// the ssh backend; derived, not stored in the descriptor).
pub fn run_dir(run_id: &str) -> String {
    format!(".orx/runs/{run_id}")
}

/// Parse `--flavor` into a `POST /sandboxes` target: `<gpu_id>[:count]`
/// (e.g. `h100_sxm:2`) or a CPU flavor `cpu…[:vcpus]` (e.g. `cpu5c:8`).
/// Case-insensitive: the API's GPU ids are uppercase and its CPU flavors lowercase.
/// See `orx compute` for the provider catalog.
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

/// Wrap the clone-and-run payload in a wall-clock guard so a hung run can't
/// bill the box forever. TERM first (checkpoint-friendly), KILL 30s later.
/// GNU coreutils `timeout` is on the box image.
pub fn wrap_with_timeout(script: &str, timeout_secs: u64) -> String {
    format!(
        "timeout --signal=TERM --kill-after=30s {timeout_secs} bash -c {q}\n\
         rc=$?\n\
         if [ \"$rc\" = 124 ]; then echo \"orx: run timed out after {timeout_secs}s\" >&2; fi\n\
         exit $rc",
        q = super::ssh::sh_quote(script),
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

/// After a 404 for box `sandbox_id` of organization `org`: Ok when the signed-in account
/// belongs to `org`, so the box is gone; `OtherAccount` when it doesn't.
pub(crate) async fn confirm_gone(creds: &Credentials, org: &str, sandbox_id: &str) -> Result<()> {
    if list_orgs(creds)
        .await?
        .orgs
        .iter()
        .any(|member| member.id == org)
    {
        return Ok(());
    }
    let account = current_user(creds)
        .await
        .map_or_else(|_| "signed in now".into(), |me| me.user.email);
    Err(OtherAccount(format!(
        "OpenResearch can't show box {sandbox_id} to the account {account}, which isn't in organization {org} that launched it, so orx can't tell whether it still runs. Sign in with an account in that organization (`orx login`)."
    ))
    .into())
}

/// Delete the box, retrying transient failures. A 404 is success — the box is
/// already gone (dashboard delete, billing sweeper) — which makes teardown
/// idempotent across supervisor restarts, once the signed-in account can see
/// `org`'s boxes.
pub async fn teardown(creds: &Credentials, org: &str, sandbox_id: &str) -> Result<()> {
    let mut last = None;
    for backoff_secs in [0u64, 2, 5, 10] {
        if backoff_secs > 0 {
            tokio::time::sleep(crate::config::paced(Duration::from_secs(backoff_secs))).await;
        }
        match delete_sandbox(creds, sandbox_id).await {
            Ok(()) => return Ok(()),
            Err(err) if is_not_found_error(&err.to_string()) => {
                return confirm_gone(creds, org, sandbox_id).await
            }
            Err(err) => last = Some(err),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("teardown failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flavor_parses_to_the_sandbox_wire_target() {
        let wire = |flavor: &str, provider: Option<&str>| {
            let target = parse_flavor(flavor, 100, provider.map(Into::into)).unwrap();
            serde_json::to_value(target).unwrap()
        };

        assert_eq!(
            wire("h100_sxm", None),
            serde_json::json!({"type": "new", "gpu": "H100_SXM", "gpuCount": 1, "diskGb": 100})
        );
        assert_eq!(wire("h100_sxm:2", Some("runpod"))["provider"], "runpod");
        assert_eq!(wire("h100_sxm:2", None)["gpuCount"], 2);
        assert_eq!(
            wire("CPU5c", None),
            serde_json::json!({"type": "new-cpu", "cpuFlavor": "cpu5c", "vcpuCount": 8})
        );
        assert_eq!(wire("cpu5m:32", None)["vcpuCount"], 32);

        for bad in ["h100_sxm:x", "h100_sxm:0", "", ":2"] {
            assert!(parse_flavor(bad, 100, None).is_err(), "{bad:?}");
        }
    }
}
