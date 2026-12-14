use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::Result;
pub use orx_compute::transport::HostStore;
pub use orx_store::*;

pub trait RunStoreExt: Sized {
    fn open() -> Result<Self>;
    fn open_at(dir: PathBuf) -> Result<Self>;
    fn engine_run_state(&self, run_id: &str) -> Result<Option<EngineRunState>>;
}

impl RunStoreExt for Store {
    fn open() -> Result<Self> {
        Store::open_with(require_imported)
    }

    fn open_at(dir: PathBuf) -> Result<Self> {
        Store::open_at_with(dir, require_imported)
    }

    fn engine_run_state(&self, run_id: &str) -> Result<Option<EngineRunState>> {
        self.engine_run_state_with(run_id, |launch| {
            serde_json::from_value::<orx_compute::api::LaunchSpec>(launch.clone())?;
            Ok(())
        })
    }
}

pub struct LocalRunFiles;

impl RunFiles for LocalRunFiles {
    fn job_is_running(&self, dir: &Path) -> Result<bool> {
        crate::jobs::localbox::orphaned_job_is_running(dir)
    }

    fn source_digest(&self, backend_json: &Value) -> Result<Option<String>> {
        crate::jobs::BackendDescriptor::from_value(backend_json)
            .map(|descriptor| descriptor.source_digest)
    }
}
