use super::hosted::{self, Account};
use crate::backend::*;
use crate::kaggle;
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use system::error::{anyhow, Result};

pub struct KaggleAccount(pub String);

impl KaggleAccount {
    async fn request(&self, run: &WatchedRun, action: &str, cursor: u64) -> Result<Value> {
        if let Handle::Api {
            provider,
            account,
            ids,
        } = &run.handle
        {
            if let [kind, id] = ids.as_slice() {
                if provider == "kaggle_job" && account.target()? == self.0 {
                    return kaggle::job(&self.0, kind, id, &run.id, action, cursor).await;
                }
            }
        }
        Err(anyhow!(
            "This run does not belong to the requested Kaggle profile."
        ))
    }
}

#[async_trait]
impl Account for KaggleAccount {
    type Cursor = u64;
    async fn launch(&self, intent: &RunIntent, fence: &dyn Fence) -> Result<Handle, LaunchError> {
        let kind = intent.launch.options["kind"]
            .as_str()
            .ok_or_else(|| hosted::rejected("Missing Kaggle hardware."))?;
        let source = (intent.env.source)(&intent.run).map_err(hosted::rejected)?;
        let mut git = source
            .start_git_archive("tar.gz")
            .map_err(hosted::rejected)?;
        let mut data = Vec::new();
        loop {
            let part = git.next_chunk().await.map_err(hosted::rejected)?;
            if part.is_empty() {
                break;
            }
            if data.len() + part.len() > 16 * 1024 * 1024 {
                return Err(hosted::rejected(
                    "The compressed snapshot exceeds 16 MiB. Move large data out of git.",
                ));
            }
            data.extend_from_slice(&part);
        }
        let request = json!({"source":STANDARD.encode(data),"command":intent.run.command,"timeout":intent.launch.options["timeout"]});
        let id = kaggle::launch(&self.0, kind, &intent.run.id, request, fence)
            .await
            .map_err(hosted::rejected)?;
        Ok(hosted::handle(intent, vec![kind.to_owned(), id]))
    }
    async fn recover(&self, intent: &RunIntent) -> Recovery {
        match kaggle::recover(&self.0, &intent.run).await {
            Ok(Some((kind, id))) => Recovery::Found(hosted::handle(intent, vec![kind, id])),
            Ok(None) => Recovery::Absent,
            Err(e) => hosted::unknown(e),
        }
    }
    async fn inspect(&self, run: &WatchedRun) -> Result<Observation> {
        let value = self.request(run, "inspect", 0).await?;
        let stage = value["stage"]
            .as_str()
            .ok_or_else(|| anyhow!("Missing Kaggle run status."))?;
        Ok(hosted::stage(
            stage,
            None,
            value["code"].as_i64().and_then(|v| i32::try_from(v).ok()),
            None,
            None,
        ))
    }
    async fn cancel(&self, run: &WatchedRun) -> Result<()> {
        self.request(run, "cancel", 0).await?;
        Ok(())
    }
    async fn finish(&self, run: &WatchedRun) -> Result<()> {
        self.request(run, "finish", 0).await?;
        Ok(())
    }
    async fn logs(
        &self,
        run: &WatchedRun,
        cursor: &mut u64,
        window: std::time::Duration,
        sink: &mut (dyn for<'b, 'c> FnMut(&'b [u8], Option<&'c u64>) + Send),
    ) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + window;
        loop {
            let result = tokio::time::timeout_at(deadline, self.request(run, "logs", *cursor))
                .await
                .map_err(|_| anyhow!("Timed out reading Kaggle logs."))??;
            let bytes = STANDARD.decode(result["data"].as_str().unwrap_or_default())?;
            if !bytes.is_empty() {
                *cursor += bytes.len() as u64;
                sink(&bytes, Some(cursor));
            }
            if result["closed"] == true {
                return Ok(true);
            }
            if bytes.is_empty() {
                return Err(anyhow!("Kaggle returned an empty log page before the end."));
            }
        }
    }
}
