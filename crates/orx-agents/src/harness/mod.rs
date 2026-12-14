pub mod acp;
pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod cursor;
pub mod detect;
pub mod managed;
pub mod opencode;
pub mod options;
pub mod selection;
pub mod title;

pub use crate::api;
use std::path::PathBuf;

use crate::error::{anyhow, Result};

use api::Agent;
pub use api::{
    one_line, one_shot_exit_error, one_shot_request_error, orx_retry_delay, should_synthesize_plan,
    synthesize_resume, OneShotAuthError, SetupFailure, Waited, ORX_MAX_ATTEMPTS, ORX_RETRY_BUDGET,
    SKIPPED_QUESTION_MESSAGE, TURN_WATCHDOG,
};
pub use api::{
    Adoption, CompactOutcome, OneShot, OneShotQuality, OneShotReply, OneShotUsage, ResumeAction,
    TurnFailure, TurnOutcome, TurnResult,
};
pub use claude::question_prompt;
pub use codex::codex_luna;
pub use detect::{detect_spawn_output_timed, spawn_retrying_busy, unique as unique_bins};
pub use detect::{HarnessAuthState, HarnessInfo, ModelInfo};
pub use options::{HarnessOptions, PermissionMode, REASONING_DEFAULT_ID};
pub use selection::{
    catalog_default, catalog_entry, concrete_model, resolve_entry, resolve_model, resolve_models,
    selected_model, ModelSelectionError,
};

pub struct ChatAgent {
    pub name: String,
    pub caps: api::Caps,
}

#[derive(Debug, Clone, Copy)]
pub enum Builtin {
    Claude,
    Codex,
    OpenCode,
    Cursor,
    Antigravity,
}

impl Builtin {
    pub const ALL: [Builtin; 5] = [
        Builtin::Claude,
        Builtin::Codex,
        Builtin::OpenCode,
        Builtin::Cursor,
        Builtin::Antigravity,
    ];

    pub fn spec(self) -> &'static api::AgentSpec {
        match self {
            Builtin::Claude => claude::ClaudeCode.spec(),
            Builtin::Codex => codex::Codex.spec(),
            Builtin::OpenCode => opencode::OpenCode.spec(),
            Builtin::Cursor => cursor::Cursor.spec(),
            Builtin::Antigravity => antigravity::Antigravity.spec(),
        }
    }
}

pub fn caps(id: &str) -> api::Caps {
    Builtin::ALL
        .into_iter()
        .map(Builtin::spec)
        .find(|spec| spec.id == id)
        .map(|spec| spec.caps)
        .unwrap_or(if id.starts_with("acp:") {
            acp::CAPS
        } else {
            api::Caps::default()
        })
}

pub fn chat_agent(id: &str) -> Option<ChatAgent> {
    let builtin = Builtin::ALL
        .into_iter()
        .map(Builtin::spec)
        .map(|spec| (spec.id.to_owned(), spec.name.to_owned(), spec.caps));
    let registered = crate::acp::registered_definitions()
        .into_iter()
        .map(|definition| (definition.id, definition.name, acp::CAPS));
    builtin
        .chain(registered)
        .find(|(agent, _, caps)| agent == id && caps.chat)
        .map(|(_, name, caps)| ChatAgent { name, caps })
}

#[derive(Debug)]
pub struct SignedOut(pub String);

impl std::fmt::Display for SignedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignedOut {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FailureCause {
    SignIn,
    UsageLimit,
    Credits,
    ModelUnavailable,
    ContextFull,
    Overloaded,
    Network,
}

pub fn failure_cause(kind: &str, message: &str) -> Option<FailureCause> {
    match kind {
        "claude_signed_out" => return Some(FailureCause::SignIn),
        "claude_usage_limit" => return Some(FailureCause::UsageLimit),
        "server_overloaded" => return Some(FailureCause::Overloaded),
        _ => {}
    }
    let text = message.to_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    let api_key = says(&[
        "invalid api key",
        "incorrect api key",
        "invalid_api_key",
        "x-api-key",
    ]);
    let signs_in = ["claude_", "codex_", "cursor_"]
        .iter()
        .any(|agent| kind.starts_with(agent));
    if signs_in
        && !api_key
        && says(&[
            "please run /login",
            "oauth token has expired",
            "authentication_error",
            "\"httpstatuscode\":401",
            "401 unauthorized",
            "\"unauthorized\"",
            "sign in again",
            "signing in again",
            "log in again",
            "not logged in",
            "authentication required",
        ])
    {
        Some(FailureCause::SignIn)
    } else if says(&[
        "credit balance is too low",
        "insufficient_quota",
        "insufficient credits",
        "insufficient balance",
    ]) {
        Some(FailureCause::Credits)
    } else if says(&[
        "usagelimitexceeded",
        "hit your usage limit",
        "hit your session limit",
        "usage limit reached",
    ]) {
        Some(FailureCause::UsageLimit)
    } else if says(&[
        "named models unavailable",
        "zcode turn failed: 1113",
        "issue with the selected model",
        "model_not_found",
        "model is not supported",
        "does not have access to model",
    ]) {
        Some(FailureCause::ModelUnavailable)
    } else if says(&[
        "prompt is too long",
        "context_length_exceeded",
        "contextwindowexceeded",
        "maximum context length",
    ]) {
        Some(FailureCause::ContextFull)
    } else if says(&[
        "overloaded_error",
        "serveroverloaded",
        "server is overloaded",
        "currently overloaded",
        "ratelimitexceeded",
        "rate_limit_error",
        "too many requests",
    ]) {
        Some(FailureCause::Overloaded)
    } else if says(&[
        "connection to the api was lost",
        "responsestreamdisconnected",
        "httpconnectionfailed",
        "econnreset",
        "etimedout",
        "enotfound",
        "eai_again",
        "socket hang up",
        "typeerror: fetch failed",
    ]) {
        Some(FailureCause::Network)
    } else {
        None
    }
}

pub fn agent(id: &str) -> Option<&'static dyn Agent> {
    match id {
        "codex" => Some(&codex::Codex),
        _ => None,
    }
}

pub fn service_tier_for<'a>(harness_id: &str, id: &'a str) -> Option<&'a str> {
    (harness_id == "codex" && matches!(id, "default" | "priority")).then_some(id)
}

pub fn sign_in_revision(harness: &str, profile: Option<&str>) -> Result<String> {
    use crate::native_store::{claude_config_file, claude_home, codex_home, NativeStore};

    use sha2::{Digest, Sha256};

    let mut vars: Vec<&str> = match harness {
        "claude-code" => claude::CLAUDE_CREDENTIAL_VARS.into(),
        "codex" => vec!["OPENAI_API_KEY", "CODEX_API_KEY"],
        _ => Vec::new(),
    };
    let custom_key;
    let files = match (harness, profile) {
        ("claude-code", None) => vec![
            claude_home(NativeStore::Legacy).join(".credentials.json"),
            claude_config_file(),
        ],
        ("claude-code", Some(id)) => {
            let home = crate::agent_profiles::home(id, harness)?;
            vec![home.join(".credentials.json"), home.join(".claude.json")]
        }
        ("codex", profile) => {
            let home = profile
                .map(|id| crate::agent_profiles::home(id, harness))
                .transpose()?
                .unwrap_or_else(|| codex_home(NativeStore::Legacy));
            let config = home.join("config.toml");
            custom_key = codex::provider_env_key(&config);
            vars.extend(custom_key.as_deref());
            vec![home.join("auth.json"), config]
        }
        _ => Vec::new(),
    };
    let mut times = Vec::new();
    for file in files {
        match std::fs::metadata(&file).and_then(|metadata| metadata.modified()) {
            Ok(time) => times.push(Some(time)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => times.push(None),
            Err(error) => return Err(anyhow!("Couldn't inspect {}: {error}", file.display())),
        }
    }
    let configured: Vec<_> = vars.into_iter().map(detect::api_key).collect();
    let revision = serde_json::to_vec(&(times, configured))?;
    Ok(format!("{:x}", Sha256::digest(revision)))
}

pub fn runs_on_acp_host(id: &str) -> bool {
    id.starts_with("acp:") || id == "antigravity"
}

pub fn xdg_config_home() -> PathBuf {
    // Ignore an unset *or* empty value — a set-but-empty XDG_CONFIG_HOME would
    // otherwise resolve to a relative `opencode/` path under the cwd.
    crate::config::test_contained(
        crate::shell_env::var("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                crate::config::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".config")
            }),
    )
}

pub const CLAUDE_SKILL: &str = r#"---
name: orx
description: Drive ML research with OpenResearch's `orx` CLI. Use whenever the user works on or asks about an OpenResearch project, runs experiments or auto-research, or mentions orx or OpenResearch.
---

# OpenResearch (`orx`)

You drive OpenResearch through the `orx` command-line tool. The authoritative
operating manual is bundled inside the CLI, so **load it at the start of every
session** instead of relying on this file or prior memory.

## 1. Load the bundled guide

```bash
orx skill
```

This prints the current manual followed by a **bundled index of modules**, each
with when to load it. Read it before taking any action, then run
`orx skill <name>` for the module that matches the task (e.g.
`orx skill experiment-tree`, `orx skill compute`).

## 2. Carry out the user's research goal

Follow the auto-research loop from the guide: create the baseline experiment
first when the project is empty, branch variants off it, fill the user's available
GPU capacity with useful parallel runs, wait on completions, and analyze each result before deciding
to repair, refill, promote, or stop.

Local research commands do not require an OpenResearch login. If a managed
compute or account command reports `Not logged in`, ask the user to run
`orx login`.
"#;

pub const CODEX_PROMPT: &str = r#"Drive automated ML research on OpenResearch using the `orx` CLI.

Start by running `orx skill` to load the current operating manual and its
bundled index of modules. Always read it
at the start of a session rather than relying on memory. Pull up a
module's detail with `orx skill <name>` (e.g. `orx skill experiment-tree`,
`orx skill compute`).

Then carry out the user's research goal, following the auto-research loop from that
guide: create the baseline experiment first when the project is empty, branch
variants off it, fill the available GPU capacity with useful parallel runs, wait on completions, and
analyze each result before deciding to repair, refill, promote, or stop.

Local research commands do not require an OpenResearch login. If a managed
compute or account command reports `Not logged in`, ask the user to run
`orx login`.

Research goal:
$ARGUMENTS
"#;
