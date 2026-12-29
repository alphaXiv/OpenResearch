use super::hosted::{self, Account};
use crate::backend::*;
use system::error::{anyhow, Result};
use crate::jobs::vercel;
use async_trait::async_trait;

pub struct VercelAccount;

fn ids(run: &WatchedRun) -> Result<(&str, &str)> {
    match &run.handle {
        Handle::Api { provider, ids, .. } if provider == "vercel_job" => {
            match ids.as_slice() {
                [sandbox, process] if !sandbox.is_empty() && !process.is_empty() => {
                    Ok((sandbox, process))
                }
                _ => Err(anyhow!("Vercel handle is missing its sandbox or process ID")),
            }
        }
        Handle::Legacy { descriptor } => descriptor.vercel_ref(),
        _ => Err(anyhow!("Run does not belong to Vercel Sandbox")),
    }
}

fn unseen(sandbox: &str) -> String {
    format!(
        "Vercel can't find sandbox {sandbox} with the token, team and project orx uses now. orx \
         doesn't record which team and project created it, so this doesn't prove the sandbox was \
         destroyed. Check it in the Vercel dashboard."
    )
}

#[async_trait]
impl Account for VercelAccount {
    type Cursor = u64;

    async fn launch(&self, intent: &RunIntent, fence: &dyn Fence) -> Result<Handle, LaunchError> {
        let mut spec: vercel::VercelJobSpec =
            serde_json::from_value(intent.launch.options.clone()).map_err(hosted::rejected)?;
        spec.name = vercel::sandbox_name(&intent.run.id);
        spec.tags.insert("or_run".into(), intent.run.id.clone());
        spec.env.extend(crate::launch_env(intent).map_err(hosted::rejected)?);
        vercel::strip_credentials(&mut spec.env);
        let source = (intent.env.source)(&intent.run).map_err(hosted::rejected)?;
        vercel::ensure_env().await.map_err(hosted::rejected)?;
        let submitted = vercel::run_job(&spec, &intent.run.command, &source, Some(fence)).await.map_err(hosted::launch_error)?;
        Ok(hosted::handle(intent, vec![submitted.sandbox_name, submitted.process_id]))
    }

    async fn recover(&self, intent: &RunIntent) -> Recovery {
        hosted::unknown(format!(
            "Vercel did not return a process ID. Inspect sandbox {} in Vercel before abandoning this run.",
            vercel::sandbox_name(&intent.run.id)
        ))
    }

    async fn inspect(&self, run: &WatchedRun) -> Result<Observation> {
        let (sandbox, process) = ids(run)?;
        let Some(state) = vercel::inspect_job(sandbox, process).await? else {
            return Ok(Observation::Unreconciled {
                detail: unseen(sandbox),
            });
        };
        Ok(hosted::stage(&state.stage, state.message, state.exit_code, None, None))
    }

    async fn cancel(&self, run: &WatchedRun) -> Result<()> {
        let sandbox = ids(run)?.0;
        if vercel::cancel_job(sandbox).await? {
            Ok(())
        } else {
            Err(anyhow!(unseen(sandbox)))
        }
    }

    async fn finish(&self, run: &WatchedRun) -> Result<()> {
        vercel::finish_job(ids(run)?.0).await
    }

    async fn logs(
        &self,
        run: &WatchedRun,
        cursor: &mut u64,
        window: std::time::Duration,
        sink: &mut (dyn for<'b, 'c> FnMut(&'b [u8], Option<&'c u64>) + Send),
    ) -> Result<bool> {
        let mut received = 0;
        let outcome = {
            let mut lines = hosted::lines(sink, &mut received);
            let pass = vercel::stream_logs(ids(run)?.0, *cursor, window.saturating_mul(2), &mut lines);
            tokio::time::timeout(window, pass).await
        };
        let closed = hosted::closed(outcome, received)?;
        *cursor += received;
        Ok(closed.is_some())
    }
}
