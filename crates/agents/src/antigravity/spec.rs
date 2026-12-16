use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};

use crate::acp::spec::{Definition, SESSION_SKILLS_DIR};
use crate::api::{AgentCaps, AgentSpec};
use crate::detect::resolve_symlinks;
use crate::kit::copies::ManagedCopy;
use crate::options::{HarnessOptions, OptionChoice, PlanActivation};
use system::error::{anyhow, Result};
use system::shell_env::installs;

pub static COPY: ManagedCopy = ManagedCopy {
    key: "antigravity",
    source: "antigravity-cli-auto-updater-974169037036.us-central1.run.app",
    package: None,
    executable: Some(|release| release.join(format!("agy{}", std::env::consts::EXE_SUFFIX))),
    major: None,
};

pub(super) static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("antigravity"),
    name: Cow::Borrowed("Google Antigravity"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: false,
        one_shot_honours_model: true,
        requires_model: false,
        forks_at_message: false,
        fresh_branches: false,
        service_tiers: false,
        plan_reset: false,
        spells_variants: true,
        context_suffix: false,
        flagship: None,
    },
    options,
    session_skills_dir: SESSION_SKILLS_DIR,
    skill_shim: Some(crate::kit::CLAUDE_SKILL),
    login: Some(("agy", &[])),
    update: Some(("agy update", &["update"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: Some("google"),
    aliases: &["agy"],
    sign_in_hosts: &[],
    wait_limit_secs: Some(170),
};

pub fn agy_candidates() -> Vec<PathBuf> {
    let gemini = system::config::home_dir().map(|home| home.join(".gemini"));
    let own = gemini
        .iter()
        .flat_map(|gemini| {
            [
                gemini.join("bin"),
                gemini.join("antigravity-cli").join("bin"),
            ]
        })
        .chain(system::config::data_local_dir().map(|dir| dir.join("agy").join("bin")))
        .collect::<Vec<_>>();
    installs("agy", own)
        .into_iter()
        .map(resolve_symlinks)
        .collect()
}

pub fn find_agy() -> Option<PathBuf> {
    crate::detect::selected_bin(
        "antigravity",
        Some(&crate::antigravity::spec::COPY),
        agy_candidates(),
    )
}

pub fn log_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.log"))
}

pub(super) fn launch(bin: &Path, session_id: &str, skip_permissions: bool) -> Definition {
    let mut arguments = vec![
        "acp".to_string(),
        "--log-file".to_string(),
        log_path(session_id).to_string_lossy().into_owned(),
    ];
    if skip_permissions {
        arguments.push("--dangerously-skip-permissions".into());
    }
    Definition {
        id: "antigravity".into(),
        name: SPEC.name.to_string(),
        executable: bin.to_string_lossy().into_owned(),
        arguments,
        unknown: Default::default(),
    }
}

const STOP_HOOK_TIMEOUT_SECS: u64 = 3600;

pub fn stop_error_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.error.json"))
}

pub fn approvals_path(session_id: &str) -> PathBuf {
    system::data_dir::data_dir().join(format!("agent-antigravity-{session_id}.approvals"))
}

pub(super) fn read_stop_error(session_id: &str, conversation: &str) -> Option<String> {
    let path = stop_error_path(session_id);
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (saved["conversationId"] == conversation)
        .then(|| saved["error"].as_str().map(str::to_owned))
        .flatten()
}

pub(super) fn write_hooks(repo: &Path) -> Result<()> {
    std::fs::create_dir_all(repo)?;
    let tracked = system::git::command()
        .args(["ls-files", "--error-unmatch", ".agents/hooks.json"])
        .current_dir(repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if tracked.success() {
        return Err(anyhow!("This project tracks .agents/hooks.json. Antigravity needs OpenResearch's hooks in an untracked hook file and will not modify the tracked file."));
    }
    let path = repo.join(".agents/hooks.json");
    let mut hooks = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Value>(&text)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(error.into()),
    };
    let object = hooks
        .as_object_mut()
        .ok_or_else(|| anyhow!("Antigravity hooks must be an object"))?;
    let exe = system::paths::spawnable_exe()?;
    #[cfg(not(windows))]
    let command = format!(
        "{} antigravity-gate",
        remote::ssh::sh_quote(&exe.to_string_lossy())
    );
    #[cfg(windows)]
    let command = {
        anyhow::ensure!(
            exe.file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("orx.exe")),
            "Antigravity's OpenResearch hooks require the executable name orx.exe"
        );
        "orx antigravity-gate".to_string()
    };
    object.remove("openresearch-approval");
    object.insert(
        "openresearch-invocation".into(),
        json!({
            // The stamp is a POSIX shell export.
            "enabled": !cfg!(windows),
            "PreToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command": command, "timeout": 60}]}]
        }),
    );
    object.insert(
        "openresearch-subagents".into(),
        json!({
            "enabled": true,
            "PreToolUse": [{"matcher": "invoke_subagent", "hooks": [{"type": "command", "command": command, "timeout": 60}]}]
        }),
    );
    object.insert(
        "openresearch-accounting".into(),
        json!({"enabled": true, "PostInvocation": [{"type": "command", "command": command}]}),
    );
    object.insert(
        "openresearch-background".into(),
        json!({
            "enabled": true,
            "Stop": [{"type": "command", "command": command, "timeout": STOP_HOOK_TIMEOUT_SECS}]
        }),
    );
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, serde_json::to_vec_pretty(&hooks)?)?;
    Ok(())
}

fn options() -> HarnessOptions {
    HarnessOptions::none().with_permission_choices(
        vec![
            OptionChoice::described(
                "default",
                "Ask for approval",
                "Ask before changes; allow read-only planning",
            ),
            OptionChoice::described(
                "bypass",
                "Bypass permissions",
                "Allow commands and skip tool confirmation prompts",
            ),
        ],
        "bypass",
        PlanActivation::Command,
    )
}
