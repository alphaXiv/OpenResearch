//! How to spell "run orx" in a hint the reader can actually paste.
//!
//! Plain `orx` for anyone who installed the CLI, and for agents the app spawns
//! (`chat::prepare_env` puts the bundle's `orx` first on their PATH). For a
//! human driving the macOS bundle directly there is no `orx` anywhere on PATH,
//! and a hint saying `orx exp wait …` is a command that cannot be run.

use std::sync::OnceLock;

static ORX: OnceLock<String> = OnceLock::new();

/// The command to print in hints: `orx` when that resolves, else this binary's
/// own path, shell-quoted if it needs it.
pub fn orx() -> &'static str {
    ORX.get_or_init(|| {
        if resolves_on_path("orx") {
            return "orx".to_string();
        }
        match crate::paths::spawnable_exe() {
            // Not canonicalized: invoked through the bundle's `orx` alias, that
            // alias is the friendlier thing to echo back.
            Ok(exe) => quote_for_shell(&exe.to_string_lossy()),
            Err(_) => "orx".to_string(),
        }
    })
}

/// The "what to run next" line every backend prints after launching a run.
/// What to do after a launch: an agent in a chat ends its turn, since the result comes to it.
pub fn follow_up(experiment_id: &str, run_id: &str, in_chat: bool) -> String {
    let orx = orx();
    if in_chat {
        format!(
            "  Check reporting once with `{orx} exp view check {run_id}`, then end your turn. \
             The result arrives in this chat. Follow `orx-experiment-runs` for the next steps."
        )
    } else {
        format!("  Follow it with `{orx} exp wait {experiment_id}` or `{orx} logs {run_id}`.")
    }
}

/// The error every backend raises when neither the experiment nor its project
/// has a run command.
pub fn no_run_command(project_id: &str) -> String {
    let orx = orx();
    format!(
        "No run command set for this experiment or its project. Set the project default with \
         `{orx} project edit {project_id} --run-command '<cmd>'`, or pass `--run-command '<cmd>'` \
         to `{orx} create-experiment` — then relaunch."
    )
}

fn resolves_on_path(bin: &str) -> bool {
    crate::local::shell_env::find_on_path(bin).is_some()
}

fn quote_for_shell(path: &str) -> String {
    if path.is_empty() || path.contains(|c: char| c.is_whitespace() || c == '\'') {
        format!("'{}'", path.replace('\'', r"'\''"))
    } else {
        path.to_string()
    }
}
