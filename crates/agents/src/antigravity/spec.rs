use std::borrow::Cow;
use std::path::{Path, PathBuf};

use crate::accounts::installs::ManagedCopy;
use crate::acp::spec::{Definition, SESSION_SKILLS_DIR};
use crate::contract::{AgentCaps, AgentSpec};
use crate::options::{HarnessOptions, OptionChoice, PlanActivation};
use crate::shared::detect::resolve_symlinks;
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
        native_permissions: true,
        spells_variants: true,
        context_suffix: false,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: true,
        skills_ignore_config_dir: false,
        flagship: None,
    },
    options,
    session_skills_dir: SESSION_SKILLS_DIR,
    skill_shim: Some(crate::shared::CLAUDE_SKILL),
    login: Some(("agy", &[])),
    update: Some(("agy update", &["update"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: Some("google"),
    aliases: &["agy"],
    sign_in_hosts: &[],
    wait_limit_secs: Some(170),
    failure_kind_prefix: None,
    failure_kinds: &[],
};

pub fn agy_candidates() -> Vec<PathBuf> {
    let gemini = system::paths::home_dir().map(|home| home.join(".gemini"));
    let own = gemini
        .iter()
        .flat_map(|gemini| {
            [
                gemini.join("bin"),
                gemini.join("antigravity-cli").join("bin"),
            ]
        })
        .chain(system::paths::data_local_dir().map(|dir| dir.join("agy").join("bin")))
        .collect::<Vec<_>>();
    installs("agy", own)
        .into_iter()
        .map(resolve_symlinks)
        .collect()
}

pub fn find_agy() -> Option<PathBuf> {
    crate::shared::detect::selected_bin("antigravity", Some(&COPY), agy_candidates())
}

pub fn log_path(session_id: &str) -> PathBuf {
    system::paths::data_dir().join(format!("agent-antigravity-{session_id}.log"))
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

pub fn stop_error_path(session_id: &str) -> PathBuf {
    system::paths::data_dir().join(format!("agent-antigravity-{session_id}.error.json"))
}

pub fn approvals_path(session_id: &str) -> PathBuf {
    system::paths::data_dir().join(format!("agent-antigravity-{session_id}.approvals"))
}

pub(super) fn config_home() -> Option<PathBuf> {
    Some(
        system::paths::home_dir()?
            .join(".gemini")
            .join("antigravity-cli"),
    )
}

pub(super) fn native_skill_roots() -> Vec<PathBuf> {
    config_home()
        .map(|home| vec![home.join("skills")])
        .unwrap_or_default()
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

pub(super) fn copies(key: &str) -> Option<&'static ManagedCopy> {
    (key == COPY.key).then_some(&COPY)
}
