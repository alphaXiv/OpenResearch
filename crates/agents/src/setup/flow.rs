use std::ffi::OsString;
use std::sync::Arc;

use serde::Deserialize;
use system::output::human_bytes;

use super::SignInPage;
use crate::catalog::Catalog;
use crate::commands::HarnessQuery;
use crate::managed;
use agents_contract::{Harness, HarnessAuthState, HarnessInfo};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Login,
    /// Dashboards that offered OpenCode's move to 2.x sent `upgrade`, which is an update now.
    #[serde(alias = "upgrade")]
    Update,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Login => "login",
            Self::Update => "update",
        }
    }
}

#[derive(Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    #[default]
    Manual,
    Automatic,
}

impl Trigger {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "automatic",
        }
    }
}

#[derive(Deserialize)]
pub struct SetupRequest {
    pub harness: Harness,
    pub action: Action,
    #[serde(default)]
    pub trigger: Trigger,
    #[serde(default)]
    pub shell: bool,
    pub provider: Option<String>,
    pub profile: Option<String>,
}

impl SetupRequest {
    pub fn refusal(&self) -> Option<&'static str> {
        let key = self.harness.to_string();
        if managed::source(&key).is_none() || !managed::supported(&key) {
            return Some("Agent installation is unavailable for this platform");
        }
        if self.harness.is_acp() && !matches!(self.action, Action::Install | Action::Update) {
            return Some("ACP agents support installation and updates here");
        }
        if !self.provider_allowed() {
            return Some("Unknown provider");
        }
        if !self.profile_allowed() {
            return Some("Unknown agent account");
        }
        if self.trigger == Trigger::Automatic
            && (!super::installs_automatically(&self.harness)
                || !matches!(self.action, Action::Install))
        {
            return Some("Only OpenCode installation supports automatic setup");
        }
        None
    }

    fn provider_allowed(&self) -> bool {
        self.provider.as_deref().is_none_or(|provider| {
            matches!(self.action, Action::Login)
                && crate::registry::agent(&self.harness)
                    .is_some_and(|agent| agent.accepts_provider(provider))
        })
    }

    fn profile_allowed(&self) -> bool {
        self.profile.as_deref().is_none_or(|profile| {
            matches!(self.action, Action::Login)
                && crate::profiles::harness_of(profile).as_ref() == Some(&self.harness)
        })
    }
}

#[derive(Clone, Copy)]
pub enum InstallStep {
    ReleaseLookup,
    NativeUpdater,
    ManagedCopy,
}

pub const MANAGED_LOOKUP: &str = "Managed release lookup failed";
pub const MANAGED_INSTALL: &str = "Managed release installation failed";

pub trait SetupLog: Sync {
    fn record(
        &self,
        outcome: &str,
        stage: &str,
        reason: Option<&str>,
        exit_code: Option<u32>,
        output: Option<&str>,
    );

    fn install_step(&self, step: InstallStep);
}

#[derive(Default)]
pub struct TerminalScreen {
    pub completed: Option<fn(&str) -> bool>,
    pub sign_in: Option<SignInPage>,
}

pub enum Ran {
    NotStarted(String),
    Exited {
        success: bool,
        exit_code: u32,
        output: String,
    },
    Broke {
        error: String,
        output: String,
    },
    Disconnected,
}

#[async_trait::async_trait]
pub trait SetupTerminal: Send {
    async fn write(&mut self, text: &str) -> bool;

    async fn queue(&mut self, waiting: bool) -> bool;

    async fn progress(&mut self, received: u64, total: Option<u64>) -> bool;

    async fn closed(&mut self);

    async fn run(
        &mut self,
        program: String,
        args: Vec<String>,
        env: Vec<(&'static str, OsString)>,
        screen: &mut TerminalScreen,
    ) -> Ran;
}

pub struct Setup<'a> {
    pub catalog: &'a Arc<Catalog>,
    pub browser_elsewhere: bool,
    pub log: &'a dyn SetupLog,
}

pub async fn run(
    request: &SetupRequest,
    setup: Setup<'_>,
    terminal: &mut dyn SetupTerminal,
) -> Result<HarnessInfo, String> {
    let result = attempt(request, &setup, terminal).await;
    match &result {
        Ok(harness) => {
            if let Some(agent) = crate::registry::agent(&request.harness) {
                agent.sign_in_finished(request.profile.as_deref()).await;
            }
            setup.catalog.publish(harness).await;
            if matches!(request.action, Action::Login) {
                crate::usage::PLANS.accounts_changed();
            }
        }
        Err(_) => setup.catalog.refresh(&request.harness, false).await,
    }
    result
}

async fn attempt(
    request: &SetupRequest,
    setup: &Setup<'_>,
    terminal: &mut dyn SetupTerminal,
) -> Result<HarnessInfo, String> {
    let log = setup.log;
    let mut run_command = true;
    let mut command_failure: Option<CommandFailure> = None;
    let installed_before = match request.action {
        Action::Install => was_installed(&request.harness).await,
        Action::Login | Action::Update => true,
    };
    if request.trigger == Trigger::Automatic {
        let payload = setup
            .catalog
            .payload(&HarnessQuery {
                refresh: Some(1),
                retry: None,
                harness: None,
            })
            .await;
        let Some(install) = super::automatic_install_needed(&payload) else {
            log.record("interrupted", "detect", Some("not_eligible"), None, None);
            return Err(
                "Couldn't check which coding agents are installed. Re-check your coding agents."
                    .into(),
            );
        };
        run_command = install;
    }
    if run_command
        && managed::source(&request.harness.to_string()).is_some()
        && !matches!(request.action, Action::Login)
    {
        run_command = false;
        let command = managed_setup(terminal, request, log);
        command_failure = observe_command(log, command).await?;
    }
    if run_command {
        let agent = match request.action {
            Action::Login => crate::registry::agent(&request.harness),
            Action::Install | Action::Update => None,
        };
        let (program, mut args, name) = match request.action {
            Action::Install => return Err("Agent installation requires a managed release".into()),
            Action::Login | Action::Update => {
                let harness =
                    crate::registry::detect(&request.harness, crate::registry::Depth::Full).await;
                let harness =
                    harness.ok_or_else(|| SetupBlock::NoDetection.record(log, "detect"))?;
                if matches!(request.action, Action::Login)
                    && agent.as_ref().is_some_and(|agent| {
                        agent.login_refused(request.profile.as_deref(), &harness)
                    })
                {
                    log.record("interrupted", "detect", Some("not_eligible"), None, None);
                    return Err(format!("{} account login is not applicable to the reported provider or auth state. Check its provider configuration and re-check the harness.", harness.name));
                }
                let bin = setup_program(&harness).map_err(|error| error.record(log, "detect"))?;
                let args = if matches!(request.action, Action::Login) {
                    super::login_command(&request.harness).map(|(_, mut args)| {
                        if let Some(agent) = &agent {
                            args.extend(agent.login_args(setup.browser_elsewhere));
                        }
                        args
                    })
                } else {
                    super::update_args(&request.harness)
                }
                .unwrap();
                (bin.to_owned(), args, harness.name)
            }
        };
        let lease = if matches!(request.action, Action::Login) {
            let lease = match &agent {
                Some(agent) => agent.sign_in_lease().await,
                None => Ok(None),
            };
            match lease {
                Ok(lease) => lease,
                Err(error) => {
                    log.record(
                        "failed",
                        "detect",
                        Some("spawn_failed"),
                        None,
                        Some(&error.to_string()),
                    );
                    return Err(format!(
                        "{error}\n{name} could not be prepared for sign-in. \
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
            .map(|lease| vec![lease.env()])
            .unwrap_or_default();
        if managed::version_of(std::path::Path::new(&program)).is_some() {
            env.extend(MANAGED_ENV.map(|(key, value)| (key, value.into())));
        }
        if let Some(profile) = &request.profile {
            if matches!(request.action, Action::Login) {
                args.splice(
                    ..0,
                    agent
                        .as_ref()
                        .map(|agent| agent.profile_login_args())
                        .unwrap_or_default(),
                );
            }
            env.extend(
                crate::profiles::login_env(profile)
                    .map_err(|error| SetupBlock::Profile(error).record(log, "detect"))?,
            );
        } else if let Some(agent) = &agent {
            env.extend(
                agent
                    .login_env(None)
                    .map_err(|error| SetupBlock::Profile(error).record(log, "detect"))?,
            );
        }
        let login = matches!(request.action, Action::Login);
        let mut screen = TerminalScreen {
            completed: login.then(|| agent.as_ref()?.login_completed()).flatten(),
            sign_in: login
                .then(|| SignInPage::for_login(&request.harness))
                .flatten(),
        };
        let command = run_in_terminal(terminal, log, (program, args), env, &mut screen);
        let (status, output) = observe_command(log, command).await?;
        command_failure = match screen.sign_in.as_ref().and_then(SignInPage::failure) {
            Some(message) => Some(CommandFailure {
                message: message.to_string(),
                exit_code: status.exit_code,
                output,
            }),
            None => completed_or_failure(log, status, output),
        };
    }
    let mut harness = crate::registry::detect(&request.harness, crate::registry::Depth::Full).await;
    if let Some(profile_id) = request.profile.as_deref() {
        if let Some(failure) = command_failure {
            log.record(
                "failed",
                "command",
                Some("exit_nonzero"),
                Some(failure.exit_code),
                Some(&failure.output),
            );
            return Err(failure.message);
        }
        let base = harness.ok_or_else(|| SetupBlock::NoDetection.record(log, "verify"))?;
        setup_program(&base).map_err(|error| error.record(log, "verify"))?;
        let stored = crate::profiles::list()
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|p| p.harness == request.harness && p.identity.id == profile_id)
            })
            .ok_or_else(|| SetupBlock::NoDetection.record(log, "verify"))?;
        let entry = crate::profiles::detect_entry(&base, &stored).await;
        if !setup_verified(request, Some(&entry)) {
            let (reason, detail) = verify_reason(request.action, Some(&entry));
            log.record("failed", "verify", Some(reason), None, Some(detail));
            return Err(entry.agent_note.unwrap_or_else(|| {
                "Could not verify coding agent setup. Re-check and retry.".into()
            }));
        }
        log.record("succeeded", "verify", None, None, None);
        return Ok(entry);
    }
    let verified = setup_verified(request, harness.as_ref());
    if let Some(failure) = command_failure {
        if let Some(harness) = harness
            .take_if(|h| verified && fresh_install(request.action, installed_before, Some(h)))
        {
            log.record(
                "succeeded",
                "verify",
                None,
                Some(failure.exit_code),
                Some(&failure.output),
            );
            return Ok(harness);
        }
        log.record(
            "failed",
            "command",
            Some("exit_nonzero"),
            Some(failure.exit_code),
            Some(&failure.output),
        );
        return Err(failure.message);
    }
    if let Some(harness) = harness.take_if(|_| verified) {
        log.record("succeeded", "verify", None, None, None);
        return Ok(harness);
    }
    let (reason, detail) = verify_reason(request.action, harness.as_ref());
    log.record("failed", "verify", Some(reason), None, Some(detail));
    Err(harness
        .and_then(|h| h.agent_note)
        .unwrap_or_else(|| "Could not verify coding agent setup. Re-check and retry.".into()))
}

async fn observe_command<T>(log: &dyn SetupLog, work: impl std::future::Future<Output = T>) -> T {
    struct Pending<'a>(Option<&'a dyn SetupLog>);
    impl Drop for Pending<'_> {
        fn drop(&mut self) {
            if let Some(log) = self.0.take() {
                log.record(
                    "interrupted",
                    "command",
                    None,
                    None,
                    Some("setup command task ended before a result"),
                );
            }
        }
    }

    log.record("command_started", "command", None, None, None);
    let mut pending = Pending(Some(log));
    let result = work.await;
    pending.0.take();
    result
}

struct CommandFailure {
    message: String,
    exit_code: u32,
    output: String,
}

struct Exit {
    success: bool,
    exit_code: u32,
}

async fn run_in_terminal(
    terminal: &mut dyn SetupTerminal,
    log: &dyn SetupLog,
    (program, args): (String, Vec<String>),
    env: Vec<(&'static str, OsString)>,
    screen: &mut TerminalScreen,
) -> Result<(Exit, String), String> {
    match terminal.run(program, args, env, screen).await {
        Ran::NotStarted(error) => {
            log.record(
                "failed",
                "command",
                Some("spawn_failed"),
                None,
                Some(&spawn_failure_cause(&error)),
            );
            Err(error)
        }
        Ran::Exited {
            success,
            exit_code,
            output,
        } => Ok((Exit { success, exit_code }, output)),
        Ran::Broke { error, output } => {
            log.record(
                "failed",
                "command",
                Some("terminal_error"),
                None,
                Some(&output),
            );
            Err(error)
        }
        Ran::Disconnected => {
            log.record("interrupted", "command", Some("disconnected"), None, None);
            Err("Terminal disconnected".into())
        }
    }
}

fn completed_or_failure(
    log: &dyn SetupLog,
    status: Exit,
    output: String,
) -> Option<CommandFailure> {
    if status.success {
        log.record(
            "command_completed",
            "command",
            None,
            Some(status.exit_code),
            None,
        );
        return None;
    }
    Some(CommandFailure {
        message: format!("Command exited with code {}", status.exit_code),
        exit_code: status.exit_code,
        output,
    })
}

const MANAGED_ENV: [(&str, &str); 2] = [
    ("DISABLE_AUTOUPDATER", "1"),
    ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
];

async fn managed_setup(
    terminal: &mut dyn SetupTerminal,
    request: &SetupRequest,
    log: &dyn SetupLog,
) -> Result<Option<CommandFailure>, String> {
    let _setup = wait_for_installations(terminal, log).await?;
    let id = &request.harness;
    let key = id.to_string();
    let harness = key.as_str();
    let user = managed::user_install(harness).await;
    let copy = managed::installed(harness);
    log.install_step(InstallStep::ReleaseLookup);
    let release = managed::latest(harness).await;
    if let (Some((_, version)), Ok(release)) = (&user, &release) {
        if *version >= release.version {
            log.record("command_completed", "command", None, Some(0), None);
            return Ok(None);
        }
    }
    if let (Action::Update, Some((bin, _))) = (
        request.action,
        user.as_ref()
            .filter(|(_, version)| super::runs_own_updater(harness, version)),
    ) {
        let args = super::update_args(id).expect("the selected agent has an updater");
        let program = bin.to_string_lossy().into_owned();
        log.install_step(InstallStep::NativeUpdater);
        let (status, output) = run_in_terminal(
            terminal,
            log,
            (program, args),
            Vec::new(),
            &mut TerminalScreen::default(),
        )
        .await?;
        let Ok(release) = &release else {
            return Ok(completed_or_failure(log, status, output));
        };
        let current = managed::user_install(harness)
            .await
            .is_some_and(|(_, version)| version >= release.version);
        if current {
            return Ok(completed_or_failure(log, status, output));
        }
    }
    let release = match release {
        Ok(release) => release,
        Err(error) => return Ok(Some(install_failure(MANAGED_LOOKUP, error))),
    };
    if let Some((bin, version)) = &copy {
        if super::current_copy(version, &release)
            && managed::verify(harness, bin, version).await.is_ok()
        {
            log.record("command_completed", "command", None, Some(0), None);
            return Ok(None);
        }
    }
    log.install_step(InstallStep::ManagedCopy);
    match install_with_progress(terminal, id, &release).await {
        Some(Ok(_)) => {
            log.record("command_completed", "command", None, Some(0), None);
            Ok(None)
        }
        Some(Err(error)) => Ok(Some(install_failure(MANAGED_INSTALL, error))),
        None => {
            log.record("interrupted", "command", Some("disconnected"), None, None);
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
    terminal: &mut dyn SetupTerminal,
    id: &Harness,
    release: &managed::Release,
) -> Option<system::error::Result<std::path::PathBuf>> {
    let harness = id.to_string();
    let name = crate::registry::agent(id)
        .map_or_else(|| harness.clone(), |agent| agent.spec().name.to_string());
    let source = managed::source(&harness).unwrap_or_default();
    let version = &release.version;
    if !terminal
        .write(&format!("Downloading {name} {version} from {source}…\r\n"))
        .await
        || !terminal.progress(0, None).await
    {
        return None;
    }
    let (sender, mut received) = tokio::sync::watch::channel((0, None));
    let mut progress = move |done: u64, total: Option<u64>| {
        let _ = sender.send((done, total));
    };
    let install = managed::install(&harness, release, &mut progress);
    tokio::pin!(install);
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
    loop {
        tokio::select! {
            result = &mut install => {
                let line = match &result {
                    Ok(_) => format!("\r\x1b[2KInstalled {name} {version}.\r\n"),
                    Err(_) => "\r\x1b[2K".to_string(),
                };
                if !terminal.write(&line).await {
                    return None;
                }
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
                if !terminal.write(&format!("\r\x1b[2K{line}")).await
                    || !terminal.progress(done, total).await
                {
                    return None;
                }
            }
            () = terminal.closed() => return None,
        }
    }
}

async fn wait_for_installations(
    terminal: &mut dyn SetupTerminal,
    log: &dyn SetupLog,
) -> Result<system::lock::FileLock, String> {
    let lock_failed = |error: system::error::Error| {
        let message = format!("{error:#}");
        log.record(
            "failed",
            "command",
            Some("spawn_failed"),
            None,
            Some(&message),
        );
        message
    };
    let disconnected = || {
        log.record("interrupted", "command", Some("disconnected"), None, None);
        "The install was cancelled.".to_string()
    };
    if let Some(lock) = managed::try_lock_installations().map_err(lock_failed)? {
        return Ok(lock);
    }
    if !terminal.queue(true).await
        || !terminal
            .write("Waiting for another agent install or update to finish…\r\n")
            .await
    {
        return Err(disconnected());
    }
    loop {
        tokio::select! {
            _ = tokio::time::sleep(system::clock::paced(std::time::Duration::from_millis(250))) => {
                if let Some(lock) = managed::try_lock_installations().map_err(lock_failed)? {
                    if !terminal.queue(false).await {
                        return Err(disconnected());
                    }
                    return Ok(lock);
                }
            }
            () = terminal.closed() => return Err(disconnected()),
        }
    }
}

fn fresh_install(action: Action, installed_before: bool, harness: Option<&HarnessInfo>) -> bool {
    matches!(action, Action::Install)
        && !installed_before
        && harness.is_some_and(|h| {
            h.installed && !h.install_broken && h.bin_path.is_some() && h.version.is_some()
        })
}

async fn was_installed(harness: &Harness) -> bool {
    crate::registry::detect(harness, crate::registry::Depth::Full)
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

    fn record(self, log: &dyn SetupLog, stage: &str) -> String {
        let (reason, detail) = self.diagnostic();
        log.record("failed", stage, Some(reason), None, Some(detail));
        match self {
            Self::NoDetection => "Could not check the agent. Re-check your coding agents, then retry.".into(),
            Self::NotInstalled => "Agent not found. Install it, then retry.".into(),
            Self::NoPath => "Could not locate the installed agent's executable. Re-check your coding agents, then retry.".into(),
            Self::Profile(error) => error.to_string(),
        }
    }
}

fn setup_program(harness: &HarnessInfo) -> Result<&str, SetupBlock> {
    harness.bin_path.as_deref().ok_or(if harness.installed {
        SetupBlock::NoPath
    } else {
        SetupBlock::NotInstalled
    })
}

fn verify_reason(action: Action, harness: Option<&HarnessInfo>) -> (&'static str, &'static str) {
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
            h.auth_unknown_cause
                .unwrap_or("agent sign-in could not be verified"),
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

fn setup_verified(request: &SetupRequest, harness: Option<&HarnessInfo>) -> bool {
    let Some(h) = harness else { return false };
    if !h.installed || h.install_broken || h.adapter_missing {
        return false;
    }
    if request.trigger == Trigger::Automatic {
        return h.agent_ready;
    }
    match request.action {
        Action::Install => true,
        Action::Login => h.authenticated && h.auth_state == HarnessAuthState::Ready,
        Action::Update => h.version.is_some() && h.auth_state != HarnessAuthState::Unsupported,
    }
}
