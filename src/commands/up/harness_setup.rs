use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::Query;
use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use portable_pty::PtySize;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{bad_request, command, ApiError, AppState};
use crate::local::harness::managed;
use crate::telemetry::harness::{InstallStep, SetupAttempt, MANAGED_INSTALL, MANAGED_LOOKUP};
use system::data_dir::human_bytes;

mod sign_in;
pub(super) use sign_in::SignInPage;

fn login_command(harness: &str) -> Option<(&'static str, Vec<String>)> {
    match harness {
        "claude-code" => Some(("claude auth login", vec!["auth".into(), "login".into()])),
        "codex" => Some(("codex login", vec!["login".into()])),
        "opencode" => Some(("opencode auth login", vec!["auth".into(), "login".into()])),
        "antigravity" => Some(("agy", vec![])),
        "cursor" => Some(("agent login", vec!["login".into()])),
        _ => None,
    }
}

fn update_command(harness: &str) -> Option<(&'static str, Vec<String>)> {
    match harness {
        "claude-code" => Some(("claude update", vec!["update".into()])),
        "codex" => Some(("codex update", vec!["update".into()])),
        "opencode" => Some(("opencode upgrade", vec!["upgrade".into()])),
        "antigravity" => Some(("agy update", vec!["update".into()])),
        "cursor" => Some(("agent update", vec!["update".into()])),
        _ => None,
    }
}

pub(super) struct SetupCommands;

#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetupCommand {
    install: &'static str,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    install_url: Option<String>,
    managed_from: String,
    login: &'static str,
    update: &'static str,
    requires_npm: bool,
}

impl SetupCommand {
    fn managed(managed_from: String, login: &'static str, update: &'static str) -> Self {
        Self {
            install: "",
            install_url: None,
            managed_from,
            login,
            update,
            requires_npm: false,
        }
    }
}

pub(super) struct SetupCommandMap(Vec<(String, SetupCommand)>);

impl serde::Serialize for SetupCommandMap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(id, command)| (id, command)))
    }
}

impl schemars::JsonSchema for SetupCommandMap {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SetupCommandMap".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<std::collections::BTreeMap<String, SetupCommand>>()
    }
}

impl command::Command for SetupCommands {
    const NAME: &'static str = "harnesses.setup.commands";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/setup/commands";
    type Path = ();
    type Input = ();
    type Output = SetupCommandMap;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> Result<SetupCommandMap, ApiError> {
        let mut result: Vec<(String, SetupCommand)> = Vec::new();
        let mut insert = |id: String, command: SetupCommand| match result
            .iter_mut()
            .find(|(known, _)| *known == id)
        {
            Some(slot) => slot.1 = command,
            None => result.push((id, command)),
        };
        for harness in crate::telemetry::harness::IDS {
            let Some(host) = managed::source(harness).filter(|_| managed::supported(harness))
            else {
                continue;
            };
            let login = login_command(harness)
                .map(|(label, _)| label)
                .unwrap_or_default();
            let update = update_command(harness)
                .map(|(label, _)| label)
                .unwrap_or_default();
            insert(
                harness.to_string(),
                SetupCommand::managed(host.to_string(), login, update),
            );
        }
        for preset in crate::local::acp::presets() {
            let id = preset.launch.id;
            if let Some(host) = managed::source(&id).filter(|_| managed::supported(&id)) {
                insert(id, SetupCommand::managed(host.to_string(), "", ""));
            }
        }
        Ok(SetupCommandMap(result))
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    Install,
    Login,
    /// Dashboards that offered OpenCode's move to 2.x sent `upgrade`, which is an update now.
    #[serde(alias = "upgrade")]
    Update,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Login => "login",
            Self::Update => "update",
        }
    }
}

#[derive(Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Trigger {
    #[default]
    Manual,
    Automatic,
}

#[derive(Deserialize)]
pub(super) struct SetupRequest {
    harness: String,
    action: Action,
    #[serde(default)]
    trigger: Trigger,
    #[serde(default)]
    shell: bool,
    provider: Option<String>,
    profile: Option<String>,
}

fn provider_allowed(request: &SetupRequest) -> bool {
    request.provider.as_deref().is_none_or(|provider| {
        request.harness == "opencode"
            && matches!(request.action, Action::Login)
            && crate::local::local_models::is_provider_id(provider)
    })
}

fn profile_allowed(request: &SetupRequest) -> bool {
    request.profile.as_deref().is_none_or(|profile| {
        matches!(request.action, Action::Login)
            && crate::local::agent_profiles::harness_of(profile) == Some(request.harness.as_str())
    })
}

pub(super) async fn connect(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Query(request): Query<SetupRequest>,
) -> Response {
    if let Some(rejected) = super::reject_cross_origin(&headers) {
        return rejected;
    }
    if managed::source(&request.harness).is_none() || !managed::supported(&request.harness) {
        return bad_request("Agent installation is unavailable for this platform").into_response();
    }
    if request.harness.starts_with("acp:")
        && !matches!(request.action, Action::Install | Action::Update)
    {
        return bad_request("ACP agents support installation and updates here").into_response();
    }
    if !provider_allowed(&request) {
        return bad_request("Unknown provider").into_response();
    }
    if !profile_allowed(&request) {
        return bad_request("Unknown agent account").into_response();
    }
    if request.trigger == Trigger::Automatic
        && (request.harness != "opencode" || !matches!(request.action, Action::Install))
    {
        return bad_request("Only OpenCode installation supports automatic setup").into_response();
    }
    ws.on_upgrade(move |mut socket| async move {
        let attempt = SetupAttempt::new(
            &request.harness,
            request.action.label(),
            if request.trigger == Trigger::Automatic {
                "automatic"
            } else {
                "manual"
            },
        );
        let mut size = super::DEFAULT_PTY_SIZE;
        let mut follow_up = None;
        let result = run(
            &state,
            &mut socket,
            &request,
            &attempt,
            &mut size,
            &mut follow_up,
        )
        .await;
        let message = match result {
            Ok(harness) => {
                if request.harness == "claude-code" && request.profile.is_none() {
                    crate::local::harness::claude::host().clear_runtime_rejection();
                }
                super::publish_harness(&state, &harness).await;
                json!({ "type": "complete" })
            }
            Err(error) => {
                *state.harnesses.lock().await = None;
                json!({ "type": "error", "error": error })
            }
        };
        if socket
            .send(Message::Text(message.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
        match follow_up {
            Some(env) if request.shell => {
                super::continue_in_shell(&mut socket, &mut size, env).await
            }
            _ => super::close_socket(&mut socket).await,
        }
    })
}

async fn run(
    state: &AppState,
    socket: &mut WebSocket,
    request: &SetupRequest,
    attempt: &SetupAttempt,
    size: &mut PtySize,
    follow_up: &mut FollowUp,
) -> Result<crate::local::harness::HarnessInfo, String> {
    let mut run_command = true;
    let mut command_failure: Option<CommandFailure> = None;
    let installed_before = match request.action {
        Action::Install => was_installed(&request.harness).await,
        Action::Login | Action::Update => true,
    };
    if request.trigger == Trigger::Automatic {
        let payload = super::harnesses_payload(
            state,
            &super::HarnessQuery {
                refresh: Some(1),
                retry: None,
                harness: None,
            },
        )
        .await;
        let Some(install) = automatic_install_needed(&payload) else {
            attempt.record("interrupted", "detect", Some("not_eligible"), None, None);
            return Err(
                "Couldn't check which coding agents are installed. Re-check your coding agents."
                    .into(),
            );
        };
        run_command = install;
    }
    if run_command
        && managed::source(&request.harness).is_some()
        && !matches!(request.action, Action::Login)
    {
        run_command = false;
        let command = managed_setup(socket, request, attempt, size, follow_up, &state.agent);
        command_failure = attempt.command(command).await?;
    }
    if run_command {
        let (program, mut args) = match request.action {
            Action::Install => return Err("Agent installation requires a managed release".into()),
            Action::Login | Action::Update => {
                let harness = crate::local::harness::detect_harness(&request.harness).await;
                let harness =
                    harness.ok_or_else(|| SetupBlock::NoDetection.record(attempt, "detect"))?;
                if request.harness == "claude-code"
                    && matches!(request.action, Action::Login)
                    && request.profile.is_none()
                    && (!harness.login_eligible
                        || crate::local::harness::claude::host()
                            .auth_snapshot()
                            .runtime_rejected)
                {
                    attempt.record("interrupted", "detect", Some("not_eligible"), None, None);
                    return Err("Claude Code account login is not applicable to the reported provider or auth state. Check its provider configuration and re-check the harness.".into());
                }
                let bin =
                    setup_program(&harness).map_err(|error| error.record(attempt, "detect"))?;
                let (_, mut args) = if matches!(request.action, Action::Login) {
                    login_command(&request.harness)
                } else {
                    update_command(&request.harness)
                }
                .unwrap();
                let browser_elsewhere = state.remote_instance_id.is_some()
                    || std::env::var_os("SSH_CONNECTION").is_some();
                if request.harness == "codex"
                    && matches!(request.action, Action::Login)
                    && browser_elsewhere
                {
                    args.push("--device-auth".into());
                }
                (bin.to_owned(), args)
            }
        };
        let lease = if request.harness == "opencode" && matches!(request.action, Action::Login) {
            let prepared = async {
                let binary = crate::local::opencode::resolve_binary().await?;
                let db = crate::local::native_store::prepare_opencode(
                    crate::local::native_store::NativeStore::Isolated,
                )?;
                crate::local::opencode::prepare_database(&binary, &db)
                    .await
                    .map(Some)
            }
            .await;
            match prepared {
                Ok(lease) => lease,
                Err(error) => {
                    attempt.record(
                        "failed",
                        "detect",
                        Some("spawn_failed"),
                        None,
                        Some(&error.to_string()),
                    );
                    return Err(format!(
                        "{error}\nOpenCode could not be prepared for sign-in. \
                         Re-check the agent to see whether its program file is installed and runnable."
                    ));
                }
            }
        } else {
            None
        };
        if let Some(provider) = &request.provider {
            // OpenCode 2 names the target positionally; 1 takes it as a flag.
            if lease.is_some() {
                args.push(provider.clone());
            } else {
                args.extend(["-p".into(), provider.clone()]);
            }
        }
        let mut env: Vec<_> = lease
            .as_ref()
            .map(|lease| vec![("OPENCODE_DB", lease.path().as_os_str().to_owned())])
            .unwrap_or_default();
        if managed::version_of(std::path::Path::new(&program)).is_some() {
            env.extend(MANAGED_ENV.map(|(key, value)| (key, value.into())));
        }
        if let Some(profile) = &request.profile {
            env.extend(
                crate::local::agent_profiles::login_env(profile)
                    .map_err(|error| SetupBlock::Profile(error).record(attempt, "detect"))?,
            );
        }
        let login = matches!(request.action, Action::Login);
        let mut screen = TerminalScreen {
            completed: (login && request.harness == "antigravity")
                .then_some(antigravity_prompt_ready as fn(&str) -> bool),
            sign_in: login
                .then(|| SignInPage::for_login(&request.harness))
                .flatten(),
        };
        let command = run_in_terminal(
            socket,
            attempt,
            size,
            follow_up,
            (program, args),
            env,
            &mut screen,
        );
        let (status, output) = attempt.command(command).await?;
        command_failure = match screen.sign_in.as_ref().and_then(SignInPage::failure) {
            Some(message) => Some(CommandFailure {
                message: message.to_string(),
                exit_code: status.exit_code(),
                output,
            }),
            None => completed_or_failure(attempt, status, output),
        };
    }
    let mut harness = crate::local::harness::detect_harness(&request.harness).await;
    if request.profile.is_some() {
        if let Some(failure) = command_failure {
            attempt.record(
                "failed",
                "command",
                Some("exit_nonzero"),
                Some(failure.exit_code),
                Some(&failure.output),
            );
            return Err(failure.message);
        }
        let harness = harness.ok_or_else(|| SetupBlock::NoDetection.record(attempt, "verify"))?;
        setup_program(&harness).map_err(|error| error.record(attempt, "verify"))?;
        attempt.record("succeeded", "verify", None, None, None);
        return Ok(harness);
    }
    let verified = setup_verified(request, harness.as_ref());
    if let Some(failure) = command_failure {
        if let Some(harness) = harness
            .take_if(|h| verified && fresh_install(request.action, installed_before, Some(h)))
        {
            attempt.record(
                "succeeded",
                "verify",
                None,
                Some(failure.exit_code),
                Some(&failure.output),
            );
            return Ok(harness);
        }
        attempt.record(
            "failed",
            "command",
            Some("exit_nonzero"),
            Some(failure.exit_code),
            Some(&failure.output),
        );
        return Err(failure.message);
    }
    if let Some(harness) = harness.take_if(|_| verified) {
        attempt.record("succeeded", "verify", None, None, None);
        return Ok(harness);
    }
    let (reason, detail) = verify_reason(request.action, harness.as_ref());
    attempt.record("failed", "verify", Some(reason), None, Some(detail));
    Err(harness
        .and_then(|h| h.agent_note)
        .unwrap_or_else(|| "Could not verify coding agent setup. Re-check and retry.".into()))
}

#[derive(Default)]
pub(super) struct TerminalScreen {
    pub(super) completed: Option<fn(&str) -> bool>,
    pub(super) sign_in: Option<SignInPage>,
}

struct CommandFailure {
    message: String,
    exit_code: u32,
    output: String,
}

type FollowUp = Option<Vec<(&'static str, std::ffi::OsString)>>;

async fn run_in_terminal(
    socket: &mut WebSocket,
    attempt: &SetupAttempt,
    size: &mut PtySize,
    follow_up: &mut FollowUp,
    (program, args): (String, Vec<String>),
    env: Vec<(&'static str, std::ffi::OsString)>,
    screen: &mut TerminalScreen,
) -> Result<(portable_pty::ExitStatus, String), String> {
    let pty_size = *size;
    let shell_env = env.clone();
    let session = match tokio::task::spawn_blocking(move || {
        super::start_pty_with_env(&program, args, &env, pty_size, None)
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|result| result.map_err(|error| error.to_string()))
    {
        Ok(session) => session,
        Err(error) => {
            attempt.record(
                "failed",
                "command",
                Some("spawn_failed"),
                None,
                Some(&spawn_failure_cause(&error)),
            );
            return Err(error);
        }
    };
    *follow_up = Some(shell_env);
    let mut output = String::new();
    match super::relay_pty(socket, session, Some(&mut output), size, Some(screen)).await {
        Some(Ok(status)) => Ok((status, output)),
        Some(Err(error)) => {
            attempt.record(
                "failed",
                "command",
                Some("terminal_error"),
                None,
                Some(&output),
            );
            Err(error)
        }
        None => {
            attempt.record("interrupted", "command", Some("disconnected"), None, None);
            Err("Terminal disconnected".into())
        }
    }
}

fn completed_or_failure(
    attempt: &SetupAttempt,
    status: portable_pty::ExitStatus,
    output: String,
) -> Option<CommandFailure> {
    if status.success() {
        attempt.record(
            "command_completed",
            "command",
            None,
            Some(status.exit_code()),
            None,
        );
        return None;
    }
    Some(CommandFailure {
        message: format!("Command exited with code {}", status.exit_code()),
        exit_code: status.exit_code(),
        output,
    })
}

const MANAGED_ENV: [(&str, &str); 2] = [
    ("DISABLE_AUTOUPDATER", "1"),
    ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
];

async fn managed_setup(
    socket: &mut WebSocket,
    request: &SetupRequest,
    attempt: &SetupAttempt,
    size: &mut PtySize,
    follow_up: &mut FollowUp,
    opencode_host: &crate::local::opencode::AgentHost,
) -> Result<Option<CommandFailure>, String> {
    let _setup = wait_for_installations(socket, attempt).await?;
    let harness = request.harness.as_str();
    let user = managed::user_install(harness).await;
    let copy = managed::installed(harness);
    attempt.set_install_step(InstallStep::ReleaseLookup);
    let release = managed::latest(harness).await;
    if let (Some((_, version)), Ok(release)) = (&user, &release) {
        if *version >= release.version {
            attempt.record("command_completed", "command", None, Some(0), None);
            return Ok(None);
        }
    }
    if let (Action::Update, Some((bin, _))) = (
        request.action,
        user.as_ref()
            .filter(|(_, version)| runs_own_updater(harness, version)),
    ) {
        let (_, args) = update_command(harness).expect("the selected agent has an updater");
        let program = bin.to_string_lossy().into_owned();
        attempt.set_install_step(InstallStep::NativeUpdater);
        let (status, output) = run_in_terminal(
            socket,
            attempt,
            size,
            follow_up,
            (program, args),
            Vec::new(),
            &mut TerminalScreen::default(),
        )
        .await?;
        let Ok(release) = &release else {
            return Ok(completed_or_failure(attempt, status, output));
        };
        let current = managed::user_install(harness)
            .await
            .is_some_and(|(_, version)| version >= release.version);
        if current {
            return Ok(completed_or_failure(attempt, status, output));
        }
    }
    let release = match release {
        Ok(release) => release,
        Err(error) => return Ok(Some(install_failure(MANAGED_LOOKUP, error))),
    };
    if let Some((bin, version)) = &copy {
        if current_copy(version, &release) && managed::verify(harness, bin, version).await.is_ok() {
            attempt.record("command_completed", "command", None, Some(0), None);
            return Ok(None);
        }
    }
    let host = (harness == "opencode").then_some(opencode_host);
    attempt.set_install_step(InstallStep::ManagedCopy);
    match install_with_progress(socket, harness, &release, host).await {
        Some(Ok(_)) => {
            attempt.record("command_completed", "command", None, Some(0), None);
            Ok(None)
        }
        Some(Err(error)) => Ok(Some(install_failure(MANAGED_INSTALL, error))),
        None => {
            attempt.record("interrupted", "command", Some("disconnected"), None, None);
            Err("Terminal disconnected".into())
        }
    }
}

fn install_failure(step: &'static str, error: system::error::Error) -> CommandFailure {
    let message = format!("{error:#}");
    CommandFailure {
        exit_code: 1,
        output: format!("{step}: {message}"),
        message,
    }
}

async fn install_with_progress(
    socket: &mut WebSocket,
    harness: &str,
    release: &managed::Release,
    opencode_host: Option<&crate::local::opencode::AgentHost>,
) -> Option<system::error::Result<std::path::PathBuf>> {
    let name = crate::local::harness::chat_harness(harness)
        .map_or_else(|| harness.to_string(), |h| h.name().to_string());
    let source = managed::source(harness).unwrap_or_default();
    let version = &release.version;
    write_terminal(
        socket,
        &format!("Downloading {name} {version} from {source}…\r\n"),
    )
    .await
    .ok()?;
    write_progress(socket, 0, None).await.ok()?;
    let (sender, mut received) = tokio::sync::watch::channel((0, None));
    let mut progress = move |done: u64, total: Option<u64>| {
        let _ = sender.send((done, total));
    };
    let install = managed::install(harness, release, &mut progress, opencode_host);
    tokio::pin!(install);
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
    loop {
        tokio::select! {
            result = &mut install => {
                let line = match &result {
                    Ok(_) => format!("\r\x1b[2KInstalled {name} {version}.\r\n"),
                    Err(_) => "\r\x1b[2K".to_string(),
                };
                write_terminal(socket, &line).await.ok()?;
                return Some(result);
            }
            _ = tick.tick() => {
                if !received.has_changed().unwrap_or(false) {
                    continue;
                }
                let (done, total) = *received.borrow_and_update();
                let line = match total {
                    Some(total) if done >= total => "Checking and unpacking…".to_string(),
                    Some(total) => format!("{} of {}", human_bytes(done), human_bytes(total)),
                    None => human_bytes(done),
                };
                write_terminal(socket, &format!("\r\x1b[2K{line}")).await.ok()?;
                write_progress(socket, done, total).await.ok()?;
            }
            message = socket.recv() => {
                if matches!(message, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) {
                    return None;
                }
            }
        }
    }
}

async fn wait_for_installations(
    socket: &mut WebSocket,
    attempt: &SetupAttempt,
) -> Result<system::file_lock::FileLock, String> {
    let lock_failed = |error: system::error::Error| {
        let message = format!("{error:#}");
        attempt.record(
            "failed",
            "command",
            Some("spawn_failed"),
            None,
            Some(&message),
        );
        message
    };
    let disconnected = || {
        attempt.record("interrupted", "command", Some("disconnected"), None, None);
        "The install was cancelled.".to_string()
    };
    if let Some(lock) = managed::try_lock_installations().map_err(lock_failed)? {
        return Ok(lock);
    }
    if write_queue(socket, true).await.is_err()
        || write_terminal(
            socket,
            "Waiting for another agent install or update to finish…\r\n",
        )
        .await
        .is_err()
    {
        return Err(disconnected());
    }
    loop {
        tokio::select! {
            _ = tokio::time::sleep(system::config::paced(std::time::Duration::from_millis(250))) => {
                if let Some(lock) = managed::try_lock_installations().map_err(lock_failed)? {
                    if write_queue(socket, false).await.is_err() {
                        return Err(disconnected());
                    }
                    return Ok(lock);
                }
            }
            message = socket.recv() => {
                if matches!(message, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) {
                    return Err(disconnected());
                }
            }
        }
    }
}

async fn write_queue(socket: &mut WebSocket, waiting: bool) -> Result<(), axum::Error> {
    let frame = json!({ "type": "queue", "waiting": waiting });
    socket.send(Message::Text(frame.to_string().into())).await
}

async fn write_progress(
    socket: &mut WebSocket,
    received: u64,
    total: Option<u64>,
) -> Result<(), axum::Error> {
    let frame = json!({ "type": "progress", "received": received, "total": total });
    socket.send(Message::Text(frame.to_string().into())).await
}

async fn write_terminal(socket: &mut WebSocket, text: &str) -> Result<(), axum::Error> {
    socket
        .send(Message::Binary(text.as_bytes().to_vec().into()))
        .await
}

static FAILED_UPDATES: std::sync::Mutex<Vec<(&str, semver::Version)>> =
    std::sync::Mutex::new(Vec::new());
const UPDATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

pub(super) async fn keep_current(
    harness: &'static str,
    opencode_host: &crate::local::opencode::AgentHost,
) -> system::error::Result<bool> {
    let _setup = managed::lock_installations()?;
    if !matches!(harness, "claude-code" | "codex" | "opencode")
        && managed::installed(harness).is_none()
    {
        return Ok(false);
    }
    let user = managed::user_install(harness).await;
    let copy = managed::installed(harness);
    if harness != "opencode"
        && user.is_none()
        && copy.is_none()
        && !managed::user_install_broken(harness).await
    {
        return Ok(false);
    }
    let mut swap = None;
    if harness == "opencode" {
        match managed::OPENCODE_IN_USE.try_write() {
            Ok(guard) => swap = Some(guard),
            Err(_) => return Ok(false),
        }
    }
    let release = managed::latest(harness).await?;
    if let Some((bin, version)) = &user {
        if *version >= release.version {
            managed::remove_all(harness).await;
            return Ok(copy.is_some());
        }
        let attempted = FAILED_UPDATES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&(harness, release.version.clone()));
        if !attempted && runs_own_updater(harness, version) {
            let (_, args) = update_command(harness).expect("the selected agent has an updater");
            let mut command = system::process::tokio_command(bin);
            command
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            crate::local::harness::prepare_env(&mut command);
            // This is the user's own updater, which that variable would switch off.
            command.env_remove("DISABLE_AUTOUPDATER");
            let _ = tokio::time::timeout(UPDATE_TIMEOUT, command.status()).await;
            let updated = managed::user_install(harness)
                .await
                .is_some_and(|(_, version)| version >= release.version);
            if updated {
                managed::remove_all(harness).await;
                return Ok(true);
            }
            FAILED_UPDATES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((harness, release.version.clone()));
        }
    }
    if let Some((bin, version)) = &copy {
        if current_copy(version, &release) && managed::verify(harness, bin, version).await.is_ok() {
            return Ok(false);
        }
    }
    drop(swap);
    managed::install(
        harness,
        &release,
        &mut |_, _| {},
        (harness == "opencode").then_some(opencode_host),
    )
    .await?;
    Ok(true)
}

/// Whether orx runs the user's own updater for this install. Codex before 0.126
/// has no `update` and would start a chat with the word as its prompt.
fn runs_own_updater(harness: &str, version: &semver::Version) -> bool {
    match harness {
        "claude-code" | "opencode" => true,
        "codex" => *version >= semver::Version::new(0, 126, 0),
        _ => false,
    }
}

fn current_copy(copy: &semver::Version, release: &managed::Release) -> bool {
    copy.major == release.version.major && *copy >= release.version
}

fn fresh_install(
    action: Action,
    installed_before: bool,
    harness: Option<&crate::local::harness::HarnessInfo>,
) -> bool {
    matches!(action, Action::Install)
        && !installed_before
        && harness.is_some_and(|h| {
            h.installed && !h.install_broken && h.bin_path.is_some() && h.version.is_some()
        })
}

async fn was_installed(harness: &str) -> bool {
    crate::local::harness::detect_harness(harness)
        .await
        .is_some_and(|h| h.installed && h.bin_path.is_some())
}

#[derive(Debug)]
enum SetupBlock {
    NoDetection,
    NotInstalled,
    NoPath,
    Profile(system::error::Error),
}

impl SetupBlock {
    fn diagnostic(&self) -> (&'static str, &'static str) {
        match self {
            Self::NoDetection => ("not_ready", "agent detection returned no result"),
            Self::NotInstalled => ("not_installed", "agent is not installed"),
            Self::NoPath => ("not_ready", "agent executable path is unavailable"),
            Self::Profile(_) => ("not_ready", "agent account could not be prepared"),
        }
    }

    fn record(self, attempt: &SetupAttempt, stage: &str) -> String {
        let (reason, detail) = self.diagnostic();
        attempt.record("failed", stage, Some(reason), None, Some(detail));
        match self {
            Self::NoDetection => "Could not check the agent. Re-check your coding agents, then retry.".into(),
            Self::NotInstalled => "Agent not found. Install it, then retry.".into(),
            Self::NoPath => "Could not locate the installed agent's executable. Re-check your coding agents, then retry.".into(),
            Self::Profile(error) => error.to_string(),
        }
    }
}

fn setup_program(harness: &crate::local::harness::HarnessInfo) -> Result<&str, SetupBlock> {
    harness.bin_path.as_deref().ok_or(if harness.installed {
        SetupBlock::NoPath
    } else {
        SetupBlock::NotInstalled
    })
}

fn verify_reason(
    action: Action,
    harness: Option<&crate::local::harness::HarnessInfo>,
) -> (&'static str, &'static str) {
    use crate::local::harness::HarnessAuthState;
    let Some(h) = harness else {
        return SetupBlock::NoDetection.diagnostic();
    };
    if !h.installed {
        return SetupBlock::NotInstalled.diagnostic();
    }
    if h.install_broken {
        return ("not_ready", "agent is installed but failed to run");
    }
    if h.needs_config_repair {
        return ("not_ready", "agent configuration needs repair");
    }
    match h.auth_state {
        HarnessAuthState::NeedsLogin => ("not_ready", "agent is not signed in"),
        HarnessAuthState::Unknown => (
            "not_ready",
            h.cursor_status_error
                .map_or("agent sign-in could not be verified", |cause| {
                    cause.excerpt()
                }),
        ),
        HarnessAuthState::Unsupported => ("not_ready", "agent version is unsupported"),
        HarnessAuthState::Ready if matches!(action, Action::Login) && !h.authenticated => {
            ("not_ready", "agent is not signed in")
        }
        HarnessAuthState::Ready if !h.agent_ready => ("not_ready", "agent has no usable model"),
        HarnessAuthState::Ready => ("not_ready", "agent reported no usable state"),
    }
}

fn spawn_failure_cause(error: &str) -> String {
    error
        .rsplit_once("failed:")
        .map_or(error, |(_, cause)| cause)
        .trim()
        .to_string()
}

fn automatic_install_needed(payload: &Value) -> Option<bool> {
    let opencode = payload["harnesses"]
        .as_array()?
        .iter()
        .find(|h| h["id"] == "opencode")?;
    Some(opencode["installed"] != true || opencode["installBroken"] == true)
}

fn setup_verified(
    request: &SetupRequest,
    harness: Option<&crate::local::harness::HarnessInfo>,
) -> bool {
    let Some(h) = harness else { return false };
    if !h.installed || h.install_broken || h.adapter_missing {
        return false;
    }
    if request.trigger == Trigger::Automatic {
        return h.agent_ready;
    }
    match request.action {
        Action::Install => true,
        Action::Login => {
            h.authenticated && h.auth_state == crate::local::harness::HarnessAuthState::Ready
        }
        Action::Update => {
            h.version.is_some()
                && h.auth_state != crate::local::harness::HarnessAuthState::Unsupported
        }
    }
}

fn antigravity_prompt_ready(output: &str) -> bool {
    output.contains("Antigravity CLI") && output.contains("for shortcuts")
}

pub(super) fn append_output(output: &mut String, bytes: &[u8]) {
    output.push_str(&String::from_utf8_lossy(bytes));
    if output.len() > 65536 {
        let cut = output.ceil_char_boundary(output.len() - 65536);
        output.drain(..cut);
    }
}
