use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use orx_store::api_error::ApiError;
use orx_system::command::StatusCode;

#[derive(Default)]
pub struct ProjectLifecycle {
    inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
}

#[derive(Default)]
pub struct ProjectLifecycleState {
    deleting: HashSet<String>,
    admissions: HashMap<String, usize>,
}

pub struct ProjectAdmissionLease {
    inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
    project_id: String,
}

impl Drop for ProjectAdmissionLease {
    fn drop(&mut self) {
        let mut state = self.inner.lock().unwrap();
        if let Some(count) = state.admissions.get_mut(&self.project_id) {
            *count -= 1;
            if *count == 0 {
                state.admissions.remove(&self.project_id);
            }
        }
    }
}

pub struct ProjectDeletionLease {
    inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
    project_id: String,
}

impl Drop for ProjectDeletionLease {
    fn drop(&mut self) {
        self.inner.lock().unwrap().deleting.remove(&self.project_id);
    }
}

impl ProjectLifecycle {
    pub fn admit(&self, project_id: &str) -> std::result::Result<ProjectAdmissionLease, ApiError> {
        let mut state = self.inner.lock().unwrap();
        if project_id == "__project_create__" && !state.deleting.is_empty() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A project is being deleted. Try again once it is gone.".into(),
            ));
        }
        if state.deleting.contains(project_id) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "This project is being deleted, so it can't start anything new.".into(),
            ));
        }
        *state.admissions.entry(project_id.to_string()).or_default() += 1;
        Ok(ProjectAdmissionLease {
            inner: self.inner.clone(),
            project_id: project_id.to_string(),
        })
    }

    pub fn begin_delete(&self, project_id: &str) -> Option<ProjectDeletionLease> {
        let mut state = self.inner.lock().unwrap();
        if state.deleting.contains(project_id)
            || state
                .admissions
                .get("__project_create__")
                .copied()
                .unwrap_or_default()
                > 0
            || state
                .admissions
                .get(project_id)
                .copied()
                .unwrap_or_default()
                > 0
        {
            return None;
        }
        state.deleting.insert(project_id.to_string());
        Some(ProjectDeletionLease {
            inner: self.inner.clone(),
            project_id: project_id.to_string(),
        })
    }

    pub fn operation_count(&self) -> usize {
        let state = self.inner.lock().unwrap();
        state.admissions.values().copied().sum::<usize>() + state.deleting.len()
    }
}

#[derive(Clone)]
pub struct Gates {
    pub lifecycle: Arc<ProjectLifecycle>,
    pub moving: Arc<AtomicBool>,
    pub stopping: Arc<AtomicBool>,
    pub data_dir: Arc<tokio::sync::Mutex<()>>,
}

impl Gates {
    pub fn admit_project(&self, project_id: &str) -> Result<ProjectAdmissionLease, ApiError> {
        let admission = self.lifecycle.admit(project_id)?;
        self.reject_if_moving()?;
        Ok(admission)
    }

    pub fn reject_if_moving(&self) -> Result<(), ApiError> {
        if self.moving.load(Ordering::SeqCst) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A data-directory move is in progress. Try again once it finishes.".into(),
            ));
        }
        Ok(())
    }

    pub fn reject_if_stopping(&self) -> Result<(), ApiError> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "The persistent OpenResearch host is stopping.".into(),
            ));
        }
        Ok(())
    }
}
