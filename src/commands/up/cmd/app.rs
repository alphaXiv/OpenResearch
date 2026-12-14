use crate::store::StoreExt;
use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::projects::Project;
use super::{Command, Cx, Method};
use crate::commands::up::announcement::{self, AnnouncementReply, DismissReq};
use crate::commands::up::compute_settings::{
    self as settings, OkReply, OpenResearchAccount, OpenResearchSettings,
};
use crate::commands::up::model_feed::{self, ModelFeed};
use crate::commands::up::{
    alphaxiv_error, alphaxiv_folders, RawError, alphaxiv_papers, bad_request, normalize_research_profile,
    preferred_permission_mode, reject_if_moving, selected_chat_model, AlphaXivPapersQuery,
    ApiError,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::local::demo::DemoSelection;
use crate::store::search::{SearchPage, SearchRequest};
use crate::store::{Store, StoredAgentSelection, UiStateChanges};
use crate::updates::{self, BuildNotes, UpdateStatus};
use axum::extract::Query;
use axum::http::StatusCode;
use axum::Json;

commands!(
    Search,
    FileManager,
    CompleteOnboarding,
    TelemetryEvent,
    TelemetryLocale,
    Update,
    UpdateNotes,
    ApplyUpdate,
    AutoUpdate,
    UpdateChannel,
    InstallCli,
    Announcement,
    DismissAnnouncement,
    ModelFeedCmd,
    Account,
    AccountSettings,
    Logout,
    AddSshKey,
    AlphaXivMe,
    AlphaXivFolders,
    AlphaXivPapers,
);

pub(crate) struct Search;

impl Command for Search {
    const NAME: &'static str = "app.search";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/search";
    type Cx = Cx;
    type Path = ();
    type Input = SearchRequest;
    type Output = SearchPage;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), request: SearchRequest) -> Result<SearchPage, ApiError> {
        let query = request.prepare().map_err(bad_request)?;
        tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            Ok(store.search_chat_messages(&query)?)
        })
        .await
        .map_err(|err| ApiError::from(anyhow!("Search task stopped: {err}")))?
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct FileManagerInfo {
    os: &'static str,
    name: Option<String>,
}

pub(crate) struct FileManager;

impl Command for FileManager {
    const NAME: &'static str = "app.fileManager";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/file-manager";
    type Cx = Cx;
    type Path = ();
    type Input = HashMap<String, String>;
    type Output = FileManagerInfo;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), query: HashMap<String, String>) -> Result<FileManagerInfo, ApiError> {
        let locale = query.get("locale").cloned().unwrap_or_default();
        let name = tokio::task::spawn_blocking(move || crate::editors::file_manager_name(&locale))
            .await
            .ok()
            .flatten();
        Ok(FileManagerInfo {
            os: std::env::consts::OS,
            name,
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompleteOnboardingReq {
    profile: Option<String>,
    #[schemars(with = "crate::local::harness::HarnessId")]
    harness: String,
    model: Option<String>,
    permission_mode: Option<String>,
    reasoning_level: Option<String>,
    #[serde(default)]
    research_areas: Vec<String>,
    #[serde(default)]
    other_area: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    papers: Vec<crate::telemetry::ProfilePaper>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct OnboardingCompleted {
    project: Project,
    selection: DemoSelection,
}

pub(crate) struct CompleteOnboarding;

impl Command for CompleteOnboarding {
    const NAME: &'static str = "app.completeOnboarding";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/onboarding/complete";
    type Cx = Cx;
    type Path = ();
    type Input = CompleteOnboardingReq;
    type Output = OnboardingCompleted;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), req: CompleteOnboardingReq) -> Result<OnboardingCompleted, ApiError> {
        let state = cx.app();
        reject_if_moving(state)?;
        if !local::harness::is_chat_harness(&req.harness) {
            return Err(bad_request(format!("unknown agent: {}", req.harness)));
        }
        let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
        let permission_mode = nonempty(req.permission_mode);
        if permission_mode
            .as_deref()
            .is_some_and(|mode| local::harness::permission_mode_for(&req.harness, mode).is_none())
        {
            return Err(bad_request(
                "invalid permission mode for the selected agent",
            ));
        }
        if let Some(profile) = &req.profile {
            local::agent_profiles::home(profile, &req.harness).map_err(bad_request)?;
        }
        let model = selected_chat_model(
            state,
            &req.harness,
            req.profile.as_deref(),
            req.model.as_deref(),
        )
        .await
        .map_err(bad_request)?;
        let selection = local::demo::DemoSelection {
            profile: req.profile,
            harness: req.harness,
            model,
            permission_mode,
            reasoning_level: nonempty(req.reasoning_level),
        };
        let profile = (!req.research_areas.is_empty())
            .then(|| {
                normalize_research_profile(
                    req.research_areas,
                    req.other_area,
                    req.background,
                    req.papers,
                )
            })
            .transpose()?;
        let profile_for_event = profile.clone();
        let completion = tokio::task::spawn_blocking(move || -> Result<_> {
            if let Some(profile) = profile {
                let _ = crate::telemetry::set_profile(profile);
            }
            let completion = local::demo::complete_onboarding(selection)?;
            let store = Store::open()?;
            store.update_ui_state(&UiStateChanges {
                preferred_agent: Some(serde_json::to_value(StoredAgentSelection {
                    profile: completion.selection.profile.clone(),
                    harness: completion.selection.harness.clone(),
                    model: completion.selection.model.clone(),
                    service_tier: None,
                    permission_mode: preferred_permission_mode(
                        &completion.selection.harness,
                        completion.selection.permission_mode.clone(),
                    ),
                    reasoning_level: completion.selection.reasoning_level.clone(),
                })?),
                onboarding_completed: Some(true),
                ..Default::default()
            })?;
            Ok(completion)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("demo seed task failed: {e}")))??;
        if completion.newly_created {
            crate::telemetry::capture_onboarding_completed();
            if let Some(profile) = &profile_for_event {
                crate::telemetry::capture_onboarding_research_profile(profile);
            }
        }
        Ok(OnboardingCompleted {
            project: Project::of(&completion.project),
            selection: completion.selection,
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UiEventReq {
    name: String,
    #[serde(default)]
    choice: Option<String>,
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    experiment: Option<String>,
    #[serde(default)]
    slot: Option<u8>,
    #[serde(default)]
    surface: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    harness: Option<String>,
    #[serde(default)]
    section: Option<String>,
    #[serde(default)]
    new: Option<bool>,
    #[serde(default)]
    free: Option<bool>,
    #[serde(default)]
    pane: Option<String>,
    #[serde(default)]
    announcement: Option<String>,
}

pub(crate) struct TelemetryEvent;

impl Command for TelemetryEvent {
    const NAME: &'static str = "app.telemetryEvent";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/telemetry/event";
    type Cx = Cx;
    type Path = ();
    type Input = UiEventReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: UiEventReq) -> Result<OkReply, ApiError> {
        match req.name.as_str() {
            "demo_welcome_choice" => {
                if let Some(choice) = req.choice.as_deref() {
                    crate::telemetry::capture_demo_welcome_choice(choice);
                }
            }
            "onboarding_step_viewed" => {
                if let Some(step) = req.step.as_deref() {
                    crate::telemetry::capture_onboarding_step_viewed(step);
                }
            }
            "demo_experiment_started" => {
                if let (Some(kind), Some(experiment)) = (req.kind.as_deref(), req.experiment.as_deref())
                {
                    crate::telemetry::capture_demo_experiment_started(kind, experiment);
                }
            }
            "project_starter_clicked" => {
                if let Some(slot) = req.slot {
                    crate::telemetry::capture_project_starter_clicked(slot);
                }
            }
            "first_action" => {
                if let (Some(surface), Some(action)) = (req.surface.as_deref(), req.action.as_deref()) {
                    crate::telemetry::capture_first_action(surface, action);
                }
            }
            "model_callout" => {
                if let (Some(kind), Some(action), Some(model), Some(harness)) =
                    (&req.kind, &req.action, &req.model, &req.harness)
                {
                    crate::telemetry::capture_model_callout(kind, action, model, harness);
                }
            }
            "model_picked" => {
                if let (Some(section), Some(model), Some(harness), Some(new), Some(free)) =
                    (&req.section, &req.model, &req.harness, req.new, req.free)
                {
                    crate::telemetry::capture_model_picked(section, model, harness, new, free);
                }
            }
            "announcement" => {
                if let (Some(id), Some(action)) = (&req.announcement, &req.action) {
                    crate::telemetry::capture_announcement(id, action);
                }
            }
            "pane_opened" => {
                if let Some(pane) = req.pane.as_deref() {
                    crate::telemetry::capture_pane_opened(pane);
                }
            }
            _ => return Ok(OkReply { ok: false }),
        }
        Ok(OkReply { ok: true })
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SetLocaleReq {
    locale: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct LocaleReply {
    locale: String,
}

pub(crate) struct TelemetryLocale;

impl Command for TelemetryLocale {
    const NAME: &'static str = "app.telemetryLocale";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/telemetry/locale";
    type Cx = Cx;
    type Path = ();
    type Input = SetLocaleReq;
    type Output = LocaleReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), SetLocaleReq { locale }: SetLocaleReq) -> Result<LocaleReply, ApiError> {
        // Attached to every later batch, so a value the server rejects would drop them all.
        let valid = (2..=16).contains(&locale.len())
            && locale
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid {
            return Err(bad_request(format!("invalid locale: {locale:?}")));
        }
        tokio::task::spawn_blocking(move || {
            crate::telemetry::set_dashboard_locale(&locale)
                .map_err(|e| ApiError::from(anyhow!("could not save the dashboard locale: {e}")))?;
            crate::telemetry::capture("dashboard_locale", json!({}));
            Ok(LocaleReply { locale })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("locale task failed: {e}")))?
    }
}

pub(crate) struct Update;

impl Command for Update {
    const NAME: &'static str = "app.update";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/update";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = UpdateStatus;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<UpdateStatus, ApiError> {
        tokio::task::spawn_blocking(updates::status)
            .await
            .map_err(|e| ApiError::from(anyhow!("update status task failed: {e}")))
    }
}

pub(crate) struct UpdateNotes;

impl Command for UpdateNotes {
    const NAME: &'static str = "app.updateNotes";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/update/notes";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Option<BuildNotes>;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Option<BuildNotes>, ApiError> {
        Ok(updates::fetch_build_notes().await?)
    }
}

pub(crate) struct ApplyUpdate;

impl Command for ApplyUpdate {
    const NAME: &'static str = "app.applyUpdate";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/update/apply";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = UpdateStatus;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<UpdateStatus, ApiError> {
        updates::apply_now(true).await?;
        Ok(updates::status())
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SetAutoUpdateReq {
    enabled: bool,
}

pub(crate) struct AutoUpdate;

impl Command for AutoUpdate {
    const NAME: &'static str = "app.autoUpdate";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/update/auto";
    type Cx = Cx;
    type Path = ();
    type Input = SetAutoUpdateReq;
    type Output = UpdateStatus;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetAutoUpdateReq) -> Result<UpdateStatus, ApiError> {
        let enabled = req.enabled;
        tokio::task::spawn_blocking(move || {
            crate::config::set_auto_update_enabled(enabled).map_err(|e| {
                ApiError::from(anyhow!("could not save the auto-update setting: {e}"))
            })?;
            Ok(updates::status())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("auto-update task failed: {e}")))?
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct SetUpdateChannelReq {
    channel: updates::ReleaseChannel,
}

pub(crate) struct UpdateChannel;

impl Command for UpdateChannel {
    const NAME: &'static str = "app.updateChannel";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/update/channel";
    type Cx = Cx;
    type Path = ();
    type Input = SetUpdateChannelReq;
    type Output = UpdateStatus;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: SetUpdateChannelReq) -> Result<UpdateStatus, ApiError> {
        if !updates::current_channel()
            .is_ok_and(crate::updates::InstallChannel::has_release_channels)
        {
            return Err(bad_request(
                "Update channels are available for desktop apps.",
            ));
        }
        tokio::task::spawn_blocking(move || {
            let path = updates::updater_lock_path();
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| ApiError::from(anyhow!(e)))?;
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path)
                .map_err(|e| ApiError::from(anyhow!(e)))?;
            let mut lock = fd_lock::RwLock::new(file);
            let _guard = lock.try_write().map_err(|_| {
                ApiError(
                    StatusCode::CONFLICT,
                    "An update is in progress. Try again when it finishes.".into(),
                )
            })?;
            if req.channel != crate::telemetry::update_channel() {
                if updates::channel_change_blocked_by_installed() {
                    return Err(ApiError(
                        StatusCode::CONFLICT,
                        "An update is already installed. Restart OpenResearch before changing channels."
                            .into(),
                    ));
                }
                updates::clear_deferred_update();
            }
            crate::telemetry::set_update_channel(req.channel)
                .map_err(|e| ApiError::from(anyhow!("could not save update channel: {e}")))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("update channel task failed: {e}")))??;
        updates::periodic_update_pass().await;
        Ok(updates::status())
    }
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct InstallCliReq {
    #[serde(default)]
    force: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstalledCli {
    link: String,
    dir: String,
    target: String,
    on_path: bool,
    already_current: bool,
}

pub(crate) struct InstallCli;

impl Command for InstallCli {
    const NAME: &'static str = "app.installCli";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/update/install-cli";
    type Cx = Cx;
    type Path = ();
    type Input = InstallCliReq;
    type Output = InstalledCli;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: InstallCliReq) -> Result<InstalledCli, ApiError> {
        let installed =
            tokio::task::spawn_blocking(move || crate::commands::install_cli::install(req.force))
                .await
                .map_err(|e| ApiError::from(anyhow!("install-cli task failed: {e}")))??;
        Ok(InstalledCli {
            link: installed.link.to_string_lossy().into_owned(),
            dir: installed
                .link
                .parent()
                .unwrap_or(&installed.link)
                .to_string_lossy()
                .into_owned(),
            target: installed.target.to_string_lossy().into_owned(),
            on_path: installed.on_path,
            already_current: installed.already_current,
        })
    }
}

pub(crate) struct Announcement;

impl Command for Announcement {
    const NAME: &'static str = "app.announcement";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/announcement";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = AnnouncementReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<AnnouncementReply, ApiError> {
        announcement::announcement().await
    }
}

pub(crate) struct DismissAnnouncement;

impl Command for DismissAnnouncement {
    const NAME: &'static str = "app.dismissAnnouncement";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/announcement/dismiss";
    type Cx = Cx;
    type Path = ();
    type Input = DismissReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: DismissReq) -> Result<OkReply, ApiError> {
        announcement::dismiss_announcement(req).await
    }
}

pub(crate) struct ModelFeedCmd;

impl Command for ModelFeedCmd {
    const NAME: &'static str = "app.modelFeed";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/model-feed";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ModelFeed;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<ModelFeed, ApiError> {
        model_feed::model_feed().await
    }
}

pub(crate) struct Account;

impl Command for Account {
    const NAME: &'static str = "account.openresearch";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/account/openresearch";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = OpenResearchAccount;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<OpenResearchAccount, ApiError> {
        settings::openresearch_account().await
    }
}

pub(crate) struct AccountSettings;

impl Command for AccountSettings {
    const NAME: &'static str = "account.settings";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/settings/openresearch";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = OpenResearchSettings;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<OpenResearchSettings, ApiError> {
        settings::openresearch_settings().await
    }
}

pub(crate) struct Logout;

impl Command for Logout {
    const NAME: &'static str = "account.logout";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/openresearch/logout";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<OkReply, ApiError> {
        settings::openresearch_logout().await
    }
}

pub(crate) struct AddSshKey;

impl Command for AddSshKey {
    const NAME: &'static str = "account.addSshKey";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/settings/openresearch/ssh-key";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<OkReply, ApiError> {
        settings::add_openresearch_ssh_key().await
    }
}

pub(crate) struct AlphaXivMe;

impl Command for AlphaXivMe {
    const NAME: &'static str = "alphaxiv.me";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/alphaxiv/me";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Value, ApiError> {
        crate::alphaxiv::me().await.map_err(alphaxiv_error)
    }
}

pub(crate) struct AlphaXivFolders;

impl Command for AlphaXivFolders {
    const NAME: &'static str = "alphaxiv.folders";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/alphaxiv/folders";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<Value, ApiError> {
        alphaxiv_folders()
            .await
            .map(|Json(folders)| folders)
            .map_err(|RawError(error)| error)
    }
}

pub(crate) struct AlphaXivPapers;

impl Command for AlphaXivPapers {
    const NAME: &'static str = "alphaxiv.papers";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/alphaxiv/papers";
    type Cx = Cx;
    type Path = ();
    type Input = AlphaXivPapersQuery;
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), query: AlphaXivPapersQuery) -> Result<Value, ApiError> {
        alphaxiv_papers(Query(query))
            .await
            .map(|Json(papers)| papers)
            .map_err(|RawError(error)| error)
    }
}
