use std::sync::OnceLock;

static ORX: OnceLock<String> = OnceLock::new();

pub fn orx() -> &'static str {
    ORX.get_or_init(|| {
        if resolves_on_path("orx") {
            return "orx".to_string();
        }
        match crate::paths::spawnable_exe() {
            Ok(exe) => quote_for_shell(&exe.to_string_lossy()),
            Err(_) => "orx".to_string(),
        }
    })
}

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

pub fn no_run_command(project_id: &str) -> String {
    let orx = orx();
    format!(
        "No run command set for this experiment or its project. Set the project default with \
         `{orx} project edit {project_id} --run-command '<cmd>'`, or pass `--run-command '<cmd>'` \
         to `{orx} create-experiment` — then relaunch."
    )
}

fn resolves_on_path(bin: &str) -> bool {
    crate::shell_env::find_on_path(bin).is_some()
}

fn quote_for_shell(path: &str) -> String {
    if path.is_empty() || path.contains(|c: char| c.is_whitespace() || c == '\'') {
        format!("'{}'", path.replace('\'', r"'\''"))
    } else {
        path.to_string()
    }
}

pub const LOCAL_SESSION_ENV: &str = "ORX_LOCAL_SESSION";

pub fn in_local_session() -> bool {
    std::env::var(LOCAL_SESSION_ENV).is_ok_and(|v| !v.is_empty())
}
