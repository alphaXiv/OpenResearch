use super::super::*;

#[derive(Clone)]
pub(in crate::commands::up) struct Server {
    pub(in crate::commands::up) chat: Arc<Chats>,
    pub(in crate::commands::up) turns: Arc<turns::Turns>,
    pub(in crate::commands::up) agent_env: Arc<turns::AgentEnv>,
    pub(in crate::commands::up) harnesses: Arc<Catalog>,
    pub(in crate::commands::up) sign_ins: Arc<agents::setup::SignIns>,
    pub(in crate::commands::up) runs: Arc<api_v2::Api>,
    pub(in crate::commands::up) compute: Arc<compute::commands::Wiring>,
    pub(in crate::commands::up) events: UiEvents,
    pub(in crate::commands::up) lifecycle: Arc<Lifecycle>,
    pub(in crate::commands::up) terminals: Arc<terminals::Terminals>,
    pub(in crate::commands::up) remote_sessions: remote::gateway::RemoteSessionManager,
    pub(in crate::commands::up) trackio: Arc<crate::local::trackio::LocalServer>,
    pub(in crate::commands::up) mode: Mode,
}

#[derive(Clone)]
pub(in crate::commands::up) struct Mode {
    pub(in crate::commands::up) app_window: bool,
    pub(in crate::commands::up) headless: bool,
    pub(in crate::commands::up) remote_instance_id: Option<String>,
}

pub(in crate::commands::up) struct Lifecycle {
    pub(in crate::commands::up) projects: Arc<ProjectLifecycle>,
    pub(in crate::commands::up) project_creation_lock: Arc<tokio::sync::Mutex<()>>,
    pub(in crate::commands::up) publication_locks: projects::routes::Locks,
    pub(in crate::commands::up) operations: publish::Operations,
    pub(in crate::commands::up) data_dir_move_in_progress: Arc<AtomicBool>,
    pub(in crate::commands::up) data_dir_gate: Arc<tokio::sync::Mutex<()>>,
    pub(in crate::commands::up) stopping: Arc<AtomicBool>,
    pub(in crate::commands::up) dashboard_locks: Arc<std::sync::Mutex<Vec<DashboardLock>>>,
    pub(in crate::commands::up) restart: Arc<tokio::sync::Notify>,
    pub(in crate::commands::up) reopen: Arc<AtomicBool>,
    pub(in crate::commands::up) leases: system::lease::Leases,
}

#[derive(Default)]
pub(in crate::commands::up) struct ProjectLifecycle {
    pub(in crate::commands::up) inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
}

#[derive(Default)]
pub(in crate::commands::up) struct ProjectLifecycleState {
    pub(in crate::commands::up) deleting: HashSet<String>,
    pub(in crate::commands::up) admissions: HashMap<String, usize>,
}

pub(in crate::commands::up) struct ProjectAdmissionLease {
    pub(in crate::commands::up) inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
    pub(in crate::commands::up) project_id: String,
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

pub(in crate::commands::up) struct ProjectDeletionLease {
    pub(in crate::commands::up) inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
    pub(in crate::commands::up) project_id: String,
}

impl Drop for ProjectDeletionLease {
    fn drop(&mut self) {
        self.inner.lock().unwrap().deleting.remove(&self.project_id);
    }
}

impl ProjectLifecycle {
    pub(in crate::commands::up) fn admit(
        &self,
        project_id: &str,
    ) -> std::result::Result<ProjectAdmissionLease, ApiError> {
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

    pub(in crate::commands::up) fn begin_delete(
        &self,
        project_id: &str,
    ) -> Option<ProjectDeletionLease> {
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

    pub(in crate::commands::up) fn operation_count(&self) -> usize {
        let state = self.inner.lock().unwrap();
        state.admissions.values().copied().sum::<usize>() + state.deleting.len()
    }
}

pub(in crate::commands::up) fn launch_admission(
    lifecycle: Arc<ProjectLifecycle>,
    moving: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
) -> api_v2::Admit {
    Box::new(move |project| {
        if stopping.load(Ordering::SeqCst) {
            return Err(anyhow!("The persistent OpenResearch host is stopping."));
        }
        let admission = lifecycle.admit(project)?;
        if moving.load(Ordering::SeqCst) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A data-directory move is in progress. Try again once it finishes.".into(),
            )
            .into());
        }
        Ok(Box::new(admission))
    })
}

pub(crate) async fn with_gated_store<T: Send + 'static>(
    moving: &AtomicBool,
    gate: &tokio::sync::Mutex<()>,
    f: impl FnOnce(&Store) -> Result<T> + Send + 'static,
) -> Option<Result<T>> {
    if moving.load(Ordering::SeqCst) {
        return None;
    }
    let _gate = gate.lock().await;
    if moving.load(Ordering::SeqCst) {
        return None;
    }
    Some(
        tokio::task::spawn_blocking(move || f(&Store::open()?))
            .await
            .unwrap_or_else(|error| Err(anyhow!("store task failed: {error}"))),
    )
}

impl Lifecycle {
    pub(in crate::commands::up) fn admit_project(
        &self,
        project_id: &str,
    ) -> std::result::Result<ProjectAdmissionLease, ApiError> {
        let admission = self.projects.admit(project_id)?;
        self.reject_if_moving()?;
        Ok(admission)
    }

    pub(in crate::commands::up) fn reject_if_moving(&self) -> std::result::Result<(), ApiError> {
        if self.data_dir_move_in_progress.load(Ordering::SeqCst) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A data-directory move is in progress. Try again once it finishes.".into(),
            ));
        }
        Ok(())
    }

    pub(in crate::commands::up) fn reject_if_stopping(&self) -> std::result::Result<(), ApiError> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "The persistent OpenResearch host is stopping.".into(),
            ));
        }
        Ok(())
    }
}

impl api::Host for Server {
    fn admit(&self, admit: api::Admit<'_>) -> std::result::Result<Box<dyn Send>, ApiError> {
        let lifecycle = &self.lifecycle;
        Ok(match admit {
            api::Admit::DataDir => Box::new(lifecycle.reject_if_moving()?),
            api::Admit::Server => Box::new(lifecycle.reject_if_stopping()?),
            api::Admit::Project(project_id) => Box::new(lifecycle.admit_project(project_id)?),
            api::Admit::Hold(project_id) => Box::new(lifecycle.projects.admit(project_id)?),
        })
    }

    fn usage_changed(&self) {
        self.events.emit(UiEvent::UsageChanged {});
    }
}
