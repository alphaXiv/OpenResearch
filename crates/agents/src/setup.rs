use std::ffi::OsString;
use std::sync::Arc;

use serde_json::Value;

use crate::catalog::Catalog;
use crate::commands::setup::{login_command, update_command};
use crate::commands::HarnessQuery;
use crate::managed;
use agents_contract::{Harness, HarnessInfo};
use system::error::{anyhow, Result};

pub use agents_opencode::signin::SignIns;
pub use flow::{
    run, Action, InstallStep, Ran, Setup, SetupLog, SetupRequest, SetupTerminal, TerminalScreen,
    Trigger, MANAGED_INSTALL, MANAGED_LOOKUP,
};
pub use sign_in::{SignInPage, SignInUpdate};

mod flow;
mod sign_in;

const SETTINGS_COMMANDS: &[(&str, &[&str])] = &[
    ("gh auth login", &["gh", "auth", "login"]),
    ("hf auth login", &["hf", "auth", "login"]),
    ("claude auth status", &["claude", "auth", "status"]),
    ("kimi login", &["kimi", "login"]),
    (
        "mcode login --region global",
        &["mcode", "login", "--region", "global"],
    ),
    ("devin auth login", &["devin", "auth", "login"]),
    ("grok login", &["grok", "login"]),
    ("kiro-cli login", &["kiro-cli", "login"]),
    ("fx login", &["fx", "login"]),
    ("pi-acp --terminal-login", &["pi-acp", "--terminal-login"]),
    ("zcode login zai", &["zcode", "login", "zai"]),
    ("zcode login bigmodel", &["zcode", "login", "bigmodel"]),
];

pub type SettingsCommand = (String, Vec<String>, Vec<(&'static str, OsString)>);

pub fn settings_command(command: &str) -> Option<Result<SettingsCommand>> {
    let argv = SETTINGS_COMMANDS
        .iter()
        .find(|(text, _)| *text == command)
        .map(|(_, argv)| *argv)?;
    let mut args: Vec<String> = argv[1..]
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    let mut env = Vec::new();
    let program = if argv[0] == "zcode"
        && agents_acp::executable_path("zcode", crate::managed::product).is_none()
    {
        let mut candidates = Vec::new();
        if let Some(home) = system::paths::home_dir() {
            candidates.push(home.join("Applications/ZCode.app/Contents/Resources/glm/zcode.cjs"));
        }
        candidates.push(std::path::PathBuf::from(
            "/Applications/ZCode.app/Contents/Resources/glm/zcode.cjs",
        ));
        if let Some(data) = system::paths::data_local_dir() {
            candidates.push(data.join("Programs/ZCode/resources/glm/zcode.cjs"));
        }
        match (
            agents_acp::executable_path("node", crate::managed::product),
            candidates.into_iter().find(|path| path.is_file()),
        ) {
            (Some(node), Some(cli)) => {
                let home = system::shell_env::var("ZCODE_HOME")
                    .or_else(|| {
                        system::shell_env::synced_env_var("ZCODE_HOME")
                            .map(std::ffi::OsString::from)
                    })
                    .filter(|home| !home.is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| {
                        system::paths::home_dir().unwrap_or_default().join(".zcode")
                    });
                env = zcode_provider_env(&cli, &home);
                env.push(("ZCODE_HOME", home.into_os_string()));
                args.insert(0, cli.to_string_lossy().into_owned());
                Ok(node.to_string_lossy().into_owned())
            }
            _ => Err(anyhow!(
                "ZCode CLI not found. Install ZCode and Node.js, then retry."
            )),
        }
    } else {
        agents_acp::executable_path(argv[0], crate::managed::product)
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| anyhow!("{} is not installed", argv[0]))
    };
    Some(program.map(|program| (program, args, env)))
}

fn zcode_provider_env(
    cli: &std::path::Path,
    home: &std::path::Path,
) -> Vec<(&'static str, std::ffi::OsString)> {
    let Some(directory) = cli.parent() else {
        return Vec::new();
    };
    let provider = [
        directory.join("provider/zcode-builtin.json"),
        directory.join("../config/provider/zcode-builtin.json"),
    ]
    .into_iter()
    .find(|path| path.is_file());
    let Some(provider) = provider else {
        return Vec::new();
    };
    vec![
        (
            "ZCODE_BUILTIN_PROVIDER_CONFIG_FILE",
            provider.into_os_string(),
        ),
        (
            "ZCODE_PERSONAL_PROVIDER_CONFIG_FILE",
            home.join("v2/provider_config.json").into_os_string(),
        ),
    ]
}

pub fn accepts_provider(harness: &Harness, provider: &str) -> bool {
    *harness == Harness::OpenCode && agents_opencode::local_models::is_provider_id(provider)
}

pub fn installs_only(harness: &Harness) -> bool {
    harness.is_acp()
}

pub fn installs_automatically(harness: &Harness) -> bool {
    *harness == Harness::OpenCode
}

pub fn finished(harness: &Harness, profile: Option<&str>) {
    if *harness == Harness::ClaudeCode && profile.is_none() {
        agents_claude::host().clear_runtime_rejection();
    }
}

pub fn login_refused(harness: &Harness, profile: Option<&str>, info: &HarnessInfo) -> bool {
    *harness == Harness::ClaudeCode
        && profile.is_none()
        && (!info.login_eligible || agents_claude::host().auth_snapshot().runtime_rejected)
}

pub fn login_args(harness: &Harness, browser_elsewhere: bool) -> Option<Vec<String>> {
    let (_, mut args) = login_command(harness)?;
    if *harness == Harness::Codex && browser_elsewhere {
        args.push("--device-auth".into());
    }
    Some(args)
}

pub fn update_args(harness: &Harness) -> Option<Vec<String>> {
    update_command(harness).map(|(_, args)| args)
}

pub fn profile_login_args(harness: &Harness) -> Vec<String> {
    if *harness == Harness::ClaudeCode {
        agents_claude::profile_args().into()
    } else {
        Vec::new()
    }
}

pub fn login_completed(harness: &Harness) -> Option<fn(&str) -> bool> {
    (*harness == Harness::Antigravity).then_some(antigravity_prompt_ready as fn(&str) -> bool)
}

fn antigravity_prompt_ready(output: &str) -> bool {
    output.contains("Antigravity CLI") && output.contains("for shortcuts")
}

pub struct SignInDatabase(agents_opencode::DatabaseLease);

impl SignInDatabase {
    pub fn env(&self) -> (&'static str, OsString) {
        ("OPENCODE_DB", self.0.path().as_os_str().to_owned())
    }
}

pub async fn sign_in_database(harness: &Harness) -> Result<Option<SignInDatabase>> {
    if *harness != Harness::OpenCode {
        return Ok(None);
    }
    let binary = agents_opencode::resolve_binary().await?;
    let db = agents_opencode::prepare_opencode(agents_shared::native_store::NativeStore::Isolated)?;
    agents_opencode::prepare_database(&binary, &db)
        .await
        .map(|lease| Some(SignInDatabase(lease)))
}

pub fn automatic_install_needed(payload: &Value) -> Option<bool> {
    let opencode = payload["harnesses"].as_array()?.iter().find(|h| {
        matches!(
            h["id"].as_str().map(str::parse),
            Some(Ok(Harness::OpenCode))
        )
    })?;
    Some(opencode["installed"] != true || opencode["installBroken"] == true)
}

pub async fn keep_agents_current(catalog: &Arc<Catalog>) {
    let payload = catalog
        .detected(&HarnessQuery {
            refresh: (!catalog.fresh()).then_some(1),
            ..Default::default()
        })
        .await;
    let entries = payload["harnesses"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for harness in managed::harnesses() {
        let auth_states: Vec<&Value> = entries
            .iter()
            .filter(|e| {
                e["id"].as_str().is_some_and(|id| {
                    let agent = managed::key(id);
                    agent == harness || managed::runtime(&agent) == Some(harness)
                })
            })
            .map(|e| &e["authState"])
            .collect();
        if harness != "opencode"
            && !auth_states.is_empty()
            && auth_states.iter().all(|s| *s == "needsLogin")
        {
            continue;
        }
        match keep_current(harness).await {
            Ok(false) => {}
            Ok(true) => match harness.parse::<Harness>() {
                Ok(id) => catalog.redetect(&id).await,
                Err(_) => catalog.changed(),
            },
            Err(error) => eprintln!("orx up: could not update {harness}: {error:#}"),
        }
    }
}

static FAILED_UPDATES: std::sync::Mutex<Vec<(&str, semver::Version)>> =
    std::sync::Mutex::new(Vec::new());
const UPDATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

pub async fn keep_current(harness: &'static str) -> Result<bool> {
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
        match agents_opencode::IN_USE.try_write() {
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
            let (_, args) = harness
                .parse()
                .ok()
                .and_then(|harness| update_command(&harness))
                .expect("the selected agent has an updater");
            let mut command = system::process::tokio_command(bin);
            command
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            agents_shared::prepare_env(&mut command);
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
    managed::install(harness, &release, &mut |_, _| {}).await?;
    Ok(true)
}

/// Whether orx runs the user's own updater for this install. Codex before 0.126
/// has no `update` and would start a chat with the word as its prompt.
pub fn runs_own_updater(harness: &str, version: &semver::Version) -> bool {
    match harness {
        "claude-code" | "opencode" => true,
        "codex" => *version >= semver::Version::new(0, 126, 0),
        _ => false,
    }
}

pub fn current_copy(copy: &semver::Version, release: &managed::Release) -> bool {
    copy.major == release.version.major && *copy >= release.version
}
