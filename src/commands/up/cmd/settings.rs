use crate::store::StoreExt;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Command, Cx, Method};
use crate::commands::remote_host::DashboardLock;
use crate::commands::up::network::{self, PublicNetwork};
use crate::commands::up::{
    active_run_count, bad_request, double_option, ensure_not_env_forced, env_key_error, git_out,
    mask_token, normalize_research_profile, recheck_opencode, reject_if_moving,
    selected_chat_model, stored_agent_selection, valid_env_key, ApiError, AppState,
    StoredAgentSelectionReq,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::store::{DataDirSource, Store, StoredUiState, UiStateChanges};
use crate::ui_event::UiEvent;
use crate::workspace_state::GlobalWorkspaceState;
use axum::http::StatusCode;

commands!(
    RunEngine,
    SetRunEngine,
    Env,
    SetEnv,
    DeleteEnv,
    DataDir,
    SetDataDir,
    ValidateDataDir,
    MoveDataDir,
    Git,
    SetGit,
    Projects,
    SetProjects,
    Telemetry,
    SetTelemetry,
    BugReports,
    SetBugReports,
    Profile,
    SetProfile,
    UiState,
    SetUiState,
    Network,
    LitSources,
    SetLitSources,
);

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunEngineSettings {
    enabled: bool,
    forced_by: Option<String>,
}

pub(crate) struct RunEngine;

impl Command for RunEngine {
    const NAME: &'static str = "settings.runEngine";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/run-engine";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = RunEngineSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<RunEngineSettings, ApiError> {
        Ok(RunEngineSettings {
            enabled: true,
            forced_by: None,
        })
    }
}

pub(crate) struct SetRunEngine;

impl Command for SetRunEngine {
    const NAME: &'static str = "settings.setRunEngine";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/run-engine";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = RunEngineSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<RunEngineSettings, ApiError> {
        Err(bad_request(
            "Every build now uses the new experiment engine; update this app to remove the switch.",
        ))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnvQuery {
    project_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnvVar {
    key: String,
    masked_value: String,
    value: Option<String>,
    description: Option<String>,
    in_process_env: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnvSettings {
    vars: Vec<EnvVar>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_vars: Option<Vec<EnvVar>>,
}

fn env_settings(project_id: Option<&str>) -> Result<EnvSettings> {
    let store = Store::open()?;
    let descriptions = store.env_descriptions()?;
    let row = |key: &str, value: &str, description: Option<&String>| {
        let plain = crate::local::trackio::plain_value(key, value);
        EnvVar {
            key: key.to_owned(),
            masked_value: mask_token(plain.as_deref().unwrap_or(value)),
            value: plain,
            description: description.cloned(),
            in_process_env: std::env::var_os(key).is_some(),
        }
    };
    let vars = crate::config::list_synced_env()
        .iter()
        .map(|(key, value)| row(key, value, descriptions.get(key)))
        .collect();
    let project_vars = match project_id {
        Some(project_id) => Some(
            store
                .project_env(project_id)?
                .iter()
                .map(|var| row(&var.key, &var.value, var.description.as_ref()))
                .collect(),
        ),
        None => None,
    };
    Ok(EnvSettings { vars, project_vars })
}

pub(crate) struct Env;

impl Command for Env {
    const NAME: &'static str = "settings.env";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/env";
    type Cx = Cx;
    type Path = ();
    type Input = EnvQuery;
    type Output = EnvSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), scope: EnvQuery) -> Result<EnvSettings, ApiError> {
        tokio::task::spawn_blocking(move || Ok(env_settings(scope.project_id.as_deref())?))
            .await
            .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))?
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetEnvVarReq {
    key: String,
    value: Option<String>,
    description: Option<String>,
    project_id: Option<String>,
}

pub(crate) struct SetEnv;

impl Command for SetEnv {
    const NAME: &'static str = "settings.setEnv";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/env";
    type Cx = Cx;
    type Path = ();
    type Input = SetEnvVarReq;
    type Output = EnvSettings;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), req: SetEnvVarReq) -> Result<EnvSettings, ApiError> {
        let key = req.key.trim().to_string();
        if let Some(error) = env_key_error(&key) {
            return Err(bad_request(error));
        }
        let value = req.value.map(|value| value.trim().to_string());
        if value.as_deref() == Some("") {
            return Err(bad_request("value is required"));
        }
        if value.is_none() && req.description.is_none() {
            return Err(bad_request("give a value, a description, or both"));
        }

        let rechecks = req.project_id.is_none() && value.is_some();
        let response = tokio::task::spawn_blocking(move || -> Result<EnvSettings, ApiError> {
            let store = Store::open()?;
            let project = req.project_id.as_deref();
            if let Some(project) = project {
                local::resolve::resolve_project(&store, project)?;
            }
            let saved = match project {
                Some(project) => store.project_env(project)?.iter().any(|var| var.key == key),
                None => crate::config::synced_env_var(&key).is_some(),
            };
            if value.is_none() && !saved {
                return Err(bad_request(format!("{key} has no value to describe yet")));
            }
            if let Some(value) = &value {
                match project {
                    Some(project) => store.set_project_env(project, &key, value)?,
                    None => crate::config::write_synced_env_var(&key, value)?,
                }
            }
            if let Some(description) = &req.description {
                store.describe_env(project, &key, description, false)?;
            }
            Ok(env_settings(project)?)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
        if rechecks {
            recheck_opencode(&cx.app().catalog).await;
        }
        Ok(response)
    }
}

pub(crate) struct DeleteEnv;

impl Command for DeleteEnv {
    const NAME: &'static str = "settings.deleteEnv";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/settings/env/{key}";
    type Cx = Cx;
    type Path = String;
    type Input = EnvQuery;
    type Output = EnvSettings;
    type Error = ApiError;

    async fn handle(cx: Cx, key: String, scope: EnvQuery) -> Result<EnvSettings, ApiError> {
        if !valid_env_key(&key) {
            return Err(bad_request("invalid key"));
        }

        let rechecks = scope.project_id.is_none();
        let response = tokio::task::spawn_blocking(move || -> Result<EnvSettings, ApiError> {
            let store = Store::open()?;
            let project = scope.project_id.as_deref();
            match project {
                Some(project) => store.delete_project_env(project, &key)?,
                None => {
                    crate::config::remove_synced_env_var(&key)?;
                    store.describe_env(None, &key, "", false)?;
                }
            }
            Ok(env_settings(project)?)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
        if rechecks {
            recheck_opencode(&cx.app().catalog).await;
        }
        Ok(response)
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DataDirSettings {
    current: String,
    default_path: String,
    is_default: bool,
    source: DataDirSource,
}

fn data_dir_settings() -> DataDirSettings {
    let current = crate::store::data_dir();
    let default = crate::store::default_data_dir();
    let source = crate::store::data_dir_source();
    DataDirSettings {
        current: current.to_string_lossy().into_owned(),
        default_path: default.to_string_lossy().into_owned(),
        is_default: matches!(source, DataDirSource::Xdg | DataDirSource::Default),
        source,
    }
}

pub(crate) struct DataDir;

impl Command for DataDir {
    const NAME: &'static str = "settings.dataDir";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/data-dir";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = DataDirSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<DataDirSettings, ApiError> {
        tokio::task::spawn_blocking(data_dir_settings)
            .await
            .map_err(|e| ApiError::from(anyhow!("data-dir task failed: {e}")))
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct DataDirReq {
    path: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DataDirValidation {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tree_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-nullable" = true))]
    free_bytes: Option<Option<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    same_filesystem: Option<bool>,
}

pub(crate) struct ValidateDataDir;

impl Command for ValidateDataDir {
    const NAME: &'static str = "settings.validateDataDir";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/data-dir/validate";
    type Cx = Cx;
    type Path = ();
    type Input = DataDirReq;
    type Output = DataDirValidation;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: DataDirReq) -> Result<DataDirValidation, ApiError> {
        use crate::local::datadir::TargetIntent;
        let path = req.path.trim().to_string();
        if path.is_empty() {
            return Err(bad_request("path is required"));
        }
        tokio::task::spawn_blocking(move || {
            match crate::local::datadir::validate_target(
                std::path::Path::new(&path),
                TargetIntent::Move,
            ) {
                Ok(report) => DataDirValidation {
                    ok: true,
                    error: None,
                    tree_bytes: Some(report.tree_bytes),
                    free_bytes: Some(report.free_bytes),
                    same_filesystem: Some(report.same_filesystem),
                },
                Err(e) => DataDirValidation {
                    ok: false,
                    error: Some(e.to_string()),
                    tree_bytes: None,
                    free_bytes: None,
                    same_filesystem: None,
                },
            }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("validate task failed: {e}")))
    }
}

pub(crate) struct SetDataDir;

impl Command for SetDataDir {
    const NAME: &'static str = "settings.setDataDir";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/data-dir";
    type Cx = Cx;
    type Path = ();
    type Input = DataDirReq;
    type Output = DataDirSettings;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), req: DataDirReq) -> Result<DataDirSettings, ApiError> {
        use crate::local::datadir::TargetIntent;
        let state = cx.app();
        reject_if_moving(state)?;
        ensure_not_env_forced()?;
        let path = req.path.trim().to_string();
        if path.is_empty() {
            return Err(bad_request("path is required"));
        }
        let validate_path = path.clone();
        tokio::task::spawn_blocking(move || {
            crate::local::datadir::validate_target(
                std::path::Path::new(&validate_path),
                TargetIntent::Set,
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("validate task failed: {e}")))?
        .map_err(bad_request)?;

        let lock_path = std::path::PathBuf::from(&path);
        let next_lock = tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_path))
            .await
            .map_err(|e| ApiError::from(anyhow!("dashboard lock task failed: {e}")))?
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;

        state.chat.shutdown_harnesses().await;
        tokio::task::spawn_blocking(move || crate::config::set_settings_data_dir(Some(path)))
            .await
            .map_err(|e| ApiError::from(anyhow!("settings task failed: {e}")))??;
        state.dashboard_locks.lock().unwrap().push(next_lock);
        state.chat.shutdown_harnesses().await;
        state.reopen.store(true, Ordering::SeqCst);
        state.restart.notify_one();
        Ok(data_dir_settings())
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Started {
    started: bool,
}

pub(crate) struct MoveDataDir;

impl Command for MoveDataDir {
    const NAME: &'static str = "settings.moveDataDir";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/data-dir/move";
    const STATUS: StatusCode = StatusCode::ACCEPTED;
    type Cx = Cx;
    type Path = ();
    type Input = DataDirReq;
    type Output = Started;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), req: DataDirReq) -> Result<Started, ApiError> {
        use crate::local::datadir::TargetIntent;
        use std::sync::atomic::Ordering;

        let state = cx.app().clone();
        ensure_not_env_forced()?;
        let path = req.path.trim().to_string();
        if path.is_empty() {
            return Err(bad_request("path is required"));
        }

        if state
            .data_dir_move_in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A data-directory move is already in progress.".into(),
            )
            );
        }

        let release = |state: &AppState| {
            state
                .data_dir_move_in_progress
                .store(false, Ordering::SeqCst);
        };

        let data_dir_guard = state.data_dir_gate.clone().lock_owned().await;
        let source_data_dir = crate::store::data_dir();
        let move_token = uuid::Uuid::new_v4().to_string();
        if let Err(error) = crate::jobs::ssh::service::shutdown_idle().await {
            release(&state);
            return Err(ApiError(StatusCode::CONFLICT, error.to_string()));
        }
        let (move_store, move_lock) = match Store::open().and_then(|store| {
            let lock = crate::store::acquire_data_dir_move_lock()?;
            Ok((store, lock))
        }) {
            Ok(claim) => claim,
            Err(_) => {
                release(&state);
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "Another dashboard is moving or cleaning up the data directory; retry shortly."
                        .into(),
                )
                );
            }
        };
        let move_claimed = move_store
            .claim_data_dir_move(&move_token, &state.chat.held_turn_leases())
            .unwrap_or(false);
        if !move_claimed {
            release(&state);
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Can't move while another dashboard has an active chat turn or storage move.".into(),
            )
            );
        }

        let release_move_claim = |token: &str| {
            if let Ok(store) = Store::open() {
                let _ = store.release_data_dir_move(token);
            }
        };

        let busy = state.chat.busy_sessions().await;
        let active_runs = tokio::task::spawn_blocking(active_run_count)
            .await
            .unwrap_or(0);
        let active_operations = state.project_lifecycle.operation_count();
        if !busy.is_empty() || active_runs > 0 || active_operations > 0 {
            release_move_claim(&move_token);
            release(&state);
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Can't move while work is in progress ({} active chat turn(s), \
                     {active_runs} active run(s), {active_operations} project operation(s)). \
                     Finish or stop them, then retry.",
                    busy.len()
                ),
            )
            );
        }

        let entries = match crate::keep::entries() {
            Ok(entries) => entries,
            Err(error) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError::from(error));
            }
        };
        let terminals = entries
            .into_iter()
            .filter(|entry| {
                use crate::keep::{Liveness, Owner, Record};
                entry.liveness != Liveness::Dead
                    && matches!(
                        entry.owner,
                        Record::Known(Owner::Terminal { .. }) | Record::Unreadable
                    )
            })
            .count();
        if terminals > 0 {
            release_move_claim(&move_token);
            release(&state);
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Can't move while project terminals are open ({terminals} open). \
                     Close them, then retry."
                ),
            )
            );
        }

        let vpath = path.clone();
        let validated = tokio::task::spawn_blocking(move || {
            crate::local::datadir::validate_target(std::path::Path::new(&vpath), TargetIntent::Move)
        })
        .await;
        match validated {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(bad_request(e));
            }
            Err(e) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError::from(anyhow!("validate task failed: {e}")));
            }
        }

        let lock_target = std::path::PathBuf::from(&path);
        let next_lock = match tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_target))
            .await
        {
            Ok(Ok(lock)) => lock,
            Ok(Err(error)) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError(StatusCode::CONFLICT, error.to_string()));
            }
            Err(error) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError::from(anyhow!("dashboard lock task failed: {error}")));
            }
        };

        let chat = state.chat.clone();
        chat.shutdown_harnesses().await;
        local::chat::stop_kept(
            |owner| !matches!(owner, Some(crate::keep::Owner::Terminal { .. })),
            "the data directory moved",
        )
        .await;

        let flag = state.data_dir_move_in_progress.clone();
        let dashboard_locks = state.dashboard_locks.clone();
        let (restart, reopen) = (state.restart.clone(), state.reopen.clone());
        let target = std::path::PathBuf::from(path);
        tokio::spawn(async move {
            let _data_dir_guard = data_dir_guard;
            let _move_lock = move_lock;
            use crate::local::datadir::MoveProgress;
            let chat_for_progress = chat.clone();
            let last = std::sync::Mutex::new(0i64);
            let on_progress = move |p: MoveProgress| {
                let now = crate::store::now_ms();
                let mut guard = last.lock().unwrap();
                let is_edge = p.copied_bytes == 0 || p.copied_bytes >= p.total_bytes;
                if is_edge || now - *guard >= 120 {
                    *guard = now;
                    chat_for_progress.emit_event(UiEvent::DataDirMoveProgress(p));
                }
            };
            let target_for_move = target.clone();
            let result = tokio::task::spawn_blocking(move || {
                crate::local::datadir::move_data_dir(target_for_move, on_progress)
            })
            .await;

            match result {
                Ok(Ok(outcome)) => {
                    dashboard_locks.lock().unwrap().push(next_lock);
                    chat.shutdown_harnesses().await;
                    chat.emit_event(UiEvent::DataDirMoveDone(outcome));
                    reopen.store(true, Ordering::SeqCst);
                }
                Ok(Err(e)) => chat.emit_event(UiEvent::DataDirMoveError {
                    error: e.to_string(),
                }),
                Err(e) => chat.emit_event(UiEvent::DataDirMoveError {
                    error: format!("move task panicked: {e}"),
                }),
            }
            if source_data_dir.exists() {
                if let Ok(store) = Store::open_at(source_data_dir) {
                    let _ = store.release_data_dir_move(&move_token);
                }
            }
            if let Ok(store) = Store::open() {
                let _ = store.release_data_dir_move(&move_token);
            }
            flag.store(false, Ordering::SeqCst);
            if reopen.load(Ordering::SeqCst) {
                restart.notify_one();
            }
        });

        Ok(Started { started: true })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitSettings {
    git_version: Option<String>,
    user_name: Option<String>,
    user_email: Option<String>,
    gh_installed: bool,
    github_authenticated: bool,
}

fn git_settings(github_status: local::github::Status) -> GitSettings {
    GitSettings {
        git_version: git_out(&["--version"]),
        user_name: git_out(&["config", "--global", "user.name"]),
        user_email: git_out(&["config", "--global", "user.email"]),
        gh_installed: github_status.installed,
        github_authenticated: github_status.authenticated,
    }
}

pub(crate) struct Git;

impl Command for Git {
    const NAME: &'static str = "settings.git";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/git";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = GitSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<GitSettings, ApiError> {
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || git_settings(github_status))
            .await
            .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetGitSettingsReq {
    user_name: Option<String>,
    user_email: Option<String>,
}

pub(crate) struct SetGit;

impl Command for SetGit {
    const NAME: &'static str = "settings.setGit";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/git";
    type Cx = Cx;
    type Path = ();
    type Input = SetGitSettingsReq;
    type Output = GitSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetGitSettingsReq) -> Result<GitSettings, ApiError> {
        let name = req.user_name.map(|s| s.trim().to_string());
        let email = req.user_email.map(|s| s.trim().to_string());
        if name.as_deref().is_none_or(str::is_empty) && email.as_deref().is_none_or(str::is_empty)
        {
            return Err(bad_request(
                "nothing to update: pass userName and/or userEmail",
            ));
        }
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || {
            for (key, value) in [("user.name", name), ("user.email", email)] {
                if let Some(v) = value.filter(|v| !v.is_empty()) {
                    let ok = local::git::git_command()
                        .args(["config", "--global", key, &v])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if !ok {
                        return Err(bad_request(format!("git config --global {key} failed")));
                    }
                }
            }
            Ok(git_settings(github_status))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))?
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectDefaultsSettings {
    github_for_new_projects: bool,
    github_default_prompt_seen: bool,
    gh_installed: bool,
    github_authenticated: bool,
}

fn project_defaults(github_status: local::github::Status) -> ProjectDefaultsSettings {
    ProjectDefaultsSettings {
        github_for_new_projects: crate::config::github_for_new_projects(),
        github_default_prompt_seen: crate::config::github_default_prompt_seen(),
        gh_installed: github_status.installed,
        github_authenticated: github_status.authenticated,
    }
}

pub(crate) struct Projects;

impl Command for Projects {
    const NAME: &'static str = "settings.projects";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/projects";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ProjectDefaultsSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<ProjectDefaultsSettings, ApiError> {
        Ok(project_defaults(local::github::status().await))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetProjectDefaultsReq {
    github_for_new_projects: bool,
    #[serde(default)]
    github_default_prompt_seen: Option<bool>,
}

pub(crate) struct SetProjects;

impl Command for SetProjects {
    const NAME: &'static str = "settings.setProjects";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/projects";
    type Cx = Cx;
    type Path = ();
    type Input = SetProjectDefaultsReq;
    type Output = ProjectDefaultsSettings;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        req: SetProjectDefaultsReq,
    ) -> Result<ProjectDefaultsSettings, ApiError> {
        let github_status = local::github::status().await;
        if req.github_for_new_projects && !github_status.authenticated {
            return Err(bad_request(
                "Connect GitHub before enabling it by default for new projects.",
            ));
        }
        crate::config::set_github_for_new_projects(req.github_for_new_projects)?;
        if let Some(seen) = req.github_default_prompt_seen {
            crate::config::set_github_default_prompt_seen(seen)?;
        }
        Ok(project_defaults(github_status))
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TelemetrySettings {
    enabled: bool,
    preference_enabled: bool,
    locked: bool,
    reason: Option<&'static str>,
}

fn telemetry_settings() -> TelemetrySettings {
    let preference_enabled = crate::telemetry::preference_enabled();
    match crate::telemetry::effective_disabled_reason() {
        None => TelemetrySettings {
            enabled: true,
            preference_enabled,
            locked: false,
            reason: None,
        },
        Some(r) => TelemetrySettings {
            enabled: false,
            preference_enabled,
            locked: !matches!(r, crate::telemetry::DisabledReason::Persisted),
            reason: Some(r.as_str()),
        },
    }
}

pub(crate) struct Telemetry;

impl Command for Telemetry {
    const NAME: &'static str = "settings.telemetry";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/telemetry";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = TelemetrySettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<TelemetrySettings, ApiError> {
        tokio::task::spawn_blocking(telemetry_settings)
            .await
            .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SetTelemetryReq {
    enabled: bool,
}

pub(crate) struct SetTelemetry;

impl Command for SetTelemetry {
    const NAME: &'static str = "settings.setTelemetry";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/telemetry";
    type Cx = Cx;
    type Path = ();
    type Input = SetTelemetryReq;
    type Output = TelemetrySettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetTelemetryReq) -> Result<TelemetrySettings, ApiError> {
        let enabled = req.enabled;
        crate::telemetry::record_consent(enabled).await;
        tokio::task::spawn_blocking(move || {
            crate::telemetry::set_persisted_disabled(!enabled)
                .map_err(|e| ApiError::from(anyhow!("could not save telemetry setting: {e}")))?;
            Ok(telemetry_settings())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))?
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct BugReportSettings {
    linear: bool,
}

pub(crate) struct BugReports;

impl Command for BugReports {
    const NAME: &'static str = "settings.bugReports";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/bug-reports";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = BugReportSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<BugReportSettings, ApiError> {
        tokio::task::spawn_blocking(|| {
            let linear = crate::config::linear_bug_reports().map_err(ApiError::from)?;
            Ok(BugReportSettings { linear })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
    }
}

pub(crate) struct SetBugReports;

impl Command for SetBugReports {
    const NAME: &'static str = "settings.setBugReports";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/bug-reports";
    type Cx = Cx;
    type Path = ();
    type Input = BugReportSettings;
    type Output = BugReportSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: BugReportSettings) -> Result<BugReportSettings, ApiError> {
        tokio::task::spawn_blocking(move || {
            crate::config::set_linear_bug_reports(req.linear).map_err(ApiError::from)?;
            Ok(BugReportSettings { linear: req.linear })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
    }
}

pub(crate) struct Profile;

impl Command for Profile {
    const NAME: &'static str = "settings.profile";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/profile";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = crate::telemetry::ResearchProfile;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<crate::telemetry::ResearchProfile, ApiError> {
        tokio::task::spawn_blocking(crate::telemetry::load_profile)
            .await
            .map_err(|e| ApiError::from(anyhow!("profile task failed: {e}")))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetProfileReq {
    #[serde(default)]
    research_areas: Vec<String>,
    #[serde(default)]
    other_area: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    papers: Vec<crate::telemetry::ProfilePaper>,
}

fn profile_settings_update(
    req: SetProfileReq,
    current: crate::telemetry::ResearchProfile,
) -> std::result::Result<crate::telemetry::ResearchProfile, ApiError> {
    if req.research_areas.is_empty() {
        Ok(crate::telemetry::ResearchProfile {
            research_areas: current.research_areas,
            other_area: current.other_area,
            background: req.background.filter(|value| !value.trim().is_empty()),
            papers: req.papers,
        })
    } else {
        normalize_research_profile(
            req.research_areas,
            req.other_area,
            req.background,
            req.papers,
        )
    }
}

pub(crate) struct SetProfile;

impl Command for SetProfile {
    const NAME: &'static str = "settings.setProfile";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/profile";
    type Cx = Cx;
    type Path = ();
    type Input = SetProfileReq;
    type Output = crate::telemetry::ResearchProfile;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        req: SetProfileReq,
    ) -> Result<crate::telemetry::ResearchProfile, ApiError> {
        let profile = profile_settings_update(req, crate::telemetry::load_profile())?;
        tokio::task::spawn_blocking(move || {
            crate::telemetry::set_profile(profile)
                .map_err(|e| ApiError::from(anyhow!("could not save profile: {e}")))?;
            Ok(crate::telemetry::load_profile())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("profile task failed: {e}")))?
    }
}

pub(crate) struct UiState;

impl Command for UiState {
    const NAME: &'static str = "settings.uiState";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/ui-state";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = StoredUiState<GlobalWorkspaceState>;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), (): ()) -> Result<StoredUiState<GlobalWorkspaceState>, ApiError> {
        let mut preferences = Store::open()?.ui_state()?;
        if let Some(selection) = preferences.preferred_agent.as_mut() {
            if selection
                .model
                .as_deref()
                .is_none_or(|model| !local::harness::concrete_model(model))
            {
                if let Some((_, catalog)) = cx.app().harnesses.lock().await.as_ref() {
                    selection.model = local::harness::catalog_default(
                        catalog,
                        &selection.harness,
                        selection.profile.as_deref(),
                    );
                }
            }
        }
        Ok(preferences)
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetUiStateReq {
    #[serde(default)]
    tour_completed: Option<bool>,
    #[serde(default)]
    preferred_agent: Option<StoredAgentSelectionReq>,
    workspace: Option<GlobalWorkspaceState>,
    nested_delegation: Option<bool>,
    opencode_free_models: Option<bool>,
    opencode_review_model: Option<String>,
    favorite_models: Option<Vec<String>>,
    hidden_models: Option<Vec<String>>,
    hidden_agents: Option<Vec<String>>,
    model_section_order: Option<Vec<String>>,
    collapsed_model_sections: Option<Vec<String>>,
    model_sightings: Option<Value>,
    #[schemars(with = "Option<crate::store::RunBannerLevel>")]
    run_banner: Option<String>,
    run_watching: Option<bool>,
    status_for_new_chats: Option<bool>,
    seen_nudges: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(schema_with = "local::agent_profiles::nullable_agent_icon_schema")]
    machine_icon: Option<Option<Value>>,
    machine_names: Option<BTreeMap<String, String>>,
}

pub(crate) struct SetUiState;

impl Command for SetUiState {
    const NAME: &'static str = "settings.setUiState";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/ui-state";
    type Cx = Cx;
    type Path = ();
    type Input = SetUiStateReq;
    type Output = StoredUiState<GlobalWorkspaceState>;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), mut req: SetUiStateReq) -> Result<StoredUiState<GlobalWorkspaceState>, ApiError> {
        let state = cx.app();
        let run_banner = req
            .run_banner
            .as_deref()
            .map(|level| {
                crate::store::RunBannerLevel::parse(level)
                    .ok_or_else(|| bad_request("Choose line or strip for the run banner."))
            })
            .transpose()?;
        if let Some(selection) = req.preferred_agent.as_mut() {
            selection.model = selected_chat_model(
                state,
                &selection.harness,
                selection.profile.as_deref(),
                selection.model.as_deref(),
            )
            .await
            .map_err(bad_request)?;
        }
        if let Some(workspace) = &req.workspace {
            workspace.validate().map_err(bad_request)?;
        }
        if let Some(Some(icon)) = &req.machine_icon {
            local::agent_profiles::validate_icon(icon).map_err(bad_request)?;
        }
        if req.machine_names.as_ref().is_some_and(|names| {
            names.len() > 500
                || names.iter().any(|(machine, name)| {
                    machine.trim().is_empty()
                        || machine.len() > 300
                        || name.trim().is_empty()
                        || name.trim() != name
                        || name.chars().count() > 80
                })
        }) {
            return Err(bad_request(
                "Machine names must be up to 80 characters, without spaces at either end",
            ));
        }
        let review_model = req
            .opencode_review_model
            .take()
            .map(|model| model.trim().to_owned());
        if review_model.as_deref().is_some_and(|model| {
            !model.is_empty()
                && (model.len() > 200
                    || model
                        .split_once('/')
                        .is_none_or(|(provider, id)| provider.is_empty() || id.is_empty()))
        }) {
            return Err(bad_request(
                "The Auto reviewer must be a model in provider/model form",
            ));
        }
        let switched = req.hidden_agents.is_some();
        for (list, entries, chars, name) in [
            (&req.favorite_models, 500, 200, "Favorite models"),
            (&req.hidden_models, 2000, 200, "Hidden models"),
            (&req.hidden_agents, 2000, 200, "Hidden agents"),
            (&req.model_section_order, 200, 80, "Model sections"),
            (&req.collapsed_model_sections, 200, 80, "Collapsed sections"),
            (&req.seen_nudges, 200, 64, "Seen nudges"),
        ] {
            if list.as_ref().is_some_and(|list| {
                list.len() > entries
                    || list
                        .iter()
                        .any(|item| item.trim().is_empty() || item.len() > chars)
            }) {
                return Err(bad_request(format!(
                    "{name} must be up to {entries} names of up to {chars} characters"
                )));
            }
        }
        if req
            .model_sightings
            .as_ref()
            .is_some_and(|sightings| !sightings.is_object() || sightings.to_string().len() > 512 * 1024)
        {
            return Err(bad_request(
                "Model sightings must be a JSON object of up to 512 KiB",
            ));
        }
        let saved = tokio::task::spawn_blocking(move || -> Result<StoredUiState<GlobalWorkspaceState>> {
            let store = Store::open()?;
            let selection = req
                .preferred_agent
                .map(stored_agent_selection)
                .transpose()?;
            let list = |list: Option<Vec<String>>| list.map(serde_json::to_value).transpose();
            store.update_ui_state(&UiStateChanges {
                onboarding_completed: None,
                tour_completed: req.tour_completed,
                preferred_agent: selection.map(serde_json::to_value).transpose()?,
                workspace: req.workspace.map(serde_json::to_value).transpose()?,
                nested_delegation: req.nested_delegation,
                opencode_free_models: req.opencode_free_models,
                opencode_review_model: review_model
                    .map(|model| Some(model).filter(|model| !model.is_empty())),
                favorite_models: list(req.favorite_models)?,
                hidden_models: list(req.hidden_models)?,
                hidden_agents: list(req.hidden_agents)?,
                model_section_order: list(req.model_section_order)?,
                collapsed_model_sections: list(req.collapsed_model_sections)?,
                model_sightings: req.model_sightings,
                run_banner: run_banner.map(crate::store::RunBannerLevel::as_str),
                run_watching: req.run_watching,
                seen_nudges: list(req.seen_nudges)?,
                status_for_new_chats: req.status_for_new_chats,
                machine_icon: req.machine_icon,
                machine_names: req.machine_names.map(serde_json::to_value).transpose()?,
            })?;
            store.ui_state()
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("UI state task failed: {error}")))?
        .map_err(bad_request)?;
        if switched {
            state.chat.emit_event(UiEvent::HarnessCatalog {});
        }
        Ok(saved)
    }
}

pub(crate) struct Network;

impl Command for Network {
    const NAME: &'static str = "settings.network";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/network";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = PublicNetwork;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<PublicNetwork, ApiError> {
        network::public_network().await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct LitSourcesSettings {
    alphaxiv: bool,
    openalex: bool,
    biorxiv: bool,
    pubmed: bool,
}

fn lit_sources() -> LitSourcesSettings {
    let disabled = crate::config::disabled_lit_sources();
    let enabled = |name: &str| !disabled.iter().any(|d| d == name);
    LitSourcesSettings {
        alphaxiv: enabled(crate::LitSource::Alphaxiv.as_str()),
        openalex: enabled(crate::LitSource::Openalex.as_str()),
        biorxiv: enabled(crate::LitSource::Biorxiv.as_str()),
        pubmed: enabled(crate::LitSource::Pubmed.as_str()),
    }
}

pub(crate) struct LitSources;

impl Command for LitSources {
    const NAME: &'static str = "settings.litSources";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/lit-sources";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = LitSourcesSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<LitSourcesSettings, ApiError> {
        tokio::task::spawn_blocking(lit_sources)
            .await
            .map_err(|e| ApiError::from(anyhow!("lit-sources task failed: {e}")))
    }
}

pub(crate) struct SetLitSources;

impl Command for SetLitSources {
    const NAME: &'static str = "settings.setLitSources";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/lit-sources";
    type Cx = Cx;
    type Path = ();
    type Input = LitSourcesSettings;
    type Output = LitSourcesSettings;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        req: LitSourcesSettings,
    ) -> Result<LitSourcesSettings, ApiError> {
        tokio::task::spawn_blocking(move || {
            let mut disabled = Vec::new();
            for (enabled, source) in [
                (req.alphaxiv, crate::LitSource::Alphaxiv),
                (req.openalex, crate::LitSource::Openalex),
                (req.biorxiv, crate::LitSource::Biorxiv),
                (req.pubmed, crate::LitSource::Pubmed),
            ] {
                if !enabled {
                    disabled.push(source.as_str().to_string());
                }
            }
            crate::telemetry::set_disabled_lit_sources(disabled)
                .map_err(|e| ApiError::from(anyhow!("could not save literature sources: {e}")))?;
            Ok(lit_sources())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("lit-sources task failed: {e}")))?
    }
}
