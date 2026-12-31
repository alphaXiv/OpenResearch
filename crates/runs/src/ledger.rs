use std::path::{Path, PathBuf};

use async_trait::async_trait;
use tokio::sync::OwnedMutexGuard;

use super::runtime::Runtime;
use super::{locks, signals, view, Engine};
use crate::db::RunsDb;
use compute::backend::Quote;
use compute::backend::{Backend, ByteRange, FileIdent, Ledger, LogPage, Observation, WatchedRun};
use compute::{EngineRunState, LaunchSpec, StoredRun};
use system::error::{anyhow, Result};

#[async_trait]
impl Ledger for Engine {
    fn load(&self, run_id: &str) -> Result<(StoredRun, EngineRunState)> {
        Engine::load(self, run_id)
    }

    fn try_gate(&self, run_id: &str) -> Option<OwnedMutexGuard<()>> {
        Engine::try_gate(self, run_id)
    }

    fn wall_ms(&self) -> i64 {
        self.clock.wall_ms()
    }

    fn hold(&self, run_id: &str) {
        locks::hold(run_id);
    }

    fn set_backend_json(&self, run_id: &str, backend_json: &serde_json::Value) -> Result<()> {
        RunsDb(&self.store()).set_backend_json(run_id, backend_json)
    }

    fn record_run_price(&self, run_id: &str, quote: &Quote) -> Result<bool> {
        let recorded = RunsDb(&self.store()).record_run_price(run_id, quote)?;
        if recorded {
            self.bus.publish(super::bus::RunEvent::Spend);
        }
        Ok(recorded)
    }

    fn launch_spec(&self, run_id: &str) -> Result<Option<LaunchSpec>> {
        Ok(RunsDb(&self.store())
            .engine_run_state(run_id)?
            .and_then(|state| state.launch))
    }

    fn source(&self, run_id: &str) -> Result<compute::CommitSource> {
        crate::env::run_source(&Engine::load(self, run_id)?.0)
    }

    fn observe(&self, run_id: &str, observation: Observation) -> Result<()> {
        Engine::observe(self, run_id, observation)
    }

    async fn cancel(&self, backend: &dyn Backend, run_id: &str, reason: &str) -> Result<bool> {
        Engine::cancel(self, backend, run_id, reason).await
    }

    async fn collect_signals(
        &self,
        data: &Path,
        backend: &dyn Backend,
        run: &WatchedRun,
        terminal: bool,
        now: i64,
    ) -> Result<bool> {
        signals::collect(data, backend, run, terminal, now, || {
            view::run_patterns(&self.store(), &run.id)
        })
        .await
    }

    fn signals_delayed(&self, data: &Path, run_id: &str, cause: &str) -> Result<()> {
        signals::delayed(data, run_id, cause)
    }

    fn host_gone(&self, data: &Path, run_id: &str, cause: &str) -> Result<()> {
        signals::host_gone(data, run_id, cause)
    }

    async fn collect_log(
        &self,
        data: &Path,
        backend: &dyn Backend,
        run: &WatchedRun,
        progressed: &mut bool,
    ) -> Result<()> {
        Runtime::collect_log(data, backend, run, progressed).await
    }

    fn kept_page(
        &self,
        directory: &Path,
        run_id: &str,
        range: ByteRange,
        expected: Option<&FileIdent>,
    ) -> Result<LogPage> {
        kept_page(directory, run_id, range, expected)
    }

    fn seal_kept_log(&self, data_dir: &Path, run_id: &str) -> Result<()> {
        let mut ranges = super::logs::kept_ranges(data_dir, run_id)?;
        if let Some(last) = ranges.last_mut() {
            last.eof = true;
            super::logs::keep_ranges(data_dir, run_id, ranges)?;
        }
        Ok(())
    }
}

fn kept_page(
    directory: &Path,
    run: &str,
    range: ByteRange,
    expected: Option<&FileIdent>,
) -> Result<LogPage> {
    let data_dir = directory
        .parent()
        .ok_or_else(|| anyhow!("Missing log parent"))?;
    let mut kept = super::logs::kept_log(data_dir, run)?;
    for range in &mut kept {
        let Some(name) = range.file.to_str().and_then(|f| f.strip_suffix(".part")) else {
            continue;
        };
        let whole = PathBuf::from(name);
        let file = std::fs::OpenOptions::new().write(true).open(&range.file)?;
        file.set_len(range.len)?;
        file.sync_all()?;
        std::fs::rename(&range.file, &whole)?;
        std::fs::remove_file(format!("{name}.part.json"))?;
        range.file = whole;
    }
    if kept.is_empty() {
        std::fs::create_dir_all(directory)?;
        let path = directory.join(format!("{run}.log"));
        system::paths::atomic_write_with_mode(&path, &[], Some(0o600))?;
        kept.push(super::logs::KeptRange {
            offset: 0,
            len: 0,
            file: path,
            ident: FileIdent { dev: 0, ino: 0 },
            eof: true,
        });
    }
    let last = kept.last_mut().unwrap();
    last.eof = true;
    let len = last.offset + last.len;
    let ident = last.ident.clone();
    super::logs::keep_ranges(data_dir, run, kept)?;
    let kept = super::logs::kept_ranges(data_dir, run)?;
    if range.start > len {
        return Ok(LogPage::Reset {
            info: Some(supervisor_shared::messages::LogInfo { ident, len }),
        });
    }
    match super::logs::kept_page(&kept, &range, expected)? {
        Some(page) => Ok(page),
        None => Err(anyhow!("Page not on this computer")),
    }
}
