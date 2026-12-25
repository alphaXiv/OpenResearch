use super::*;

pub(super) fn spawn_agent_updates(state: Server) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            agents::setup::keep_agents_current(&state.harnesses).await;
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
}

pub(super) fn spawn_agent_preflight(state: Server) {
    tokio::spawn(async move {
        let payload = state.harnesses.payload(&HarnessQuery::default()).await;
        let line: Vec<String> = payload["harnesses"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                let name = h["name"].as_str().unwrap_or("agent");
                if h["agentReady"].as_bool() == Some(true) {
                    match h["account"].as_str() {
                        Some(acct) => format!("{name} ✓ ({acct})"),
                        None => format!("{name} ✓"),
                    }
                } else if h["installBroken"].as_bool() == Some(true) {
                    format!("{name} — installed but failed to run")
                } else if h["catalogPending"].as_bool() == Some(true) {
                    format!("{name} — checking…")
                } else if h["installed"].as_bool() == Some(true) {
                    format!(
                        "{name} — {}",
                        h["agentNote"].as_str().unwrap_or("not ready")
                    )
                } else {
                    format!("{name} — not installed")
                }
            })
            .collect();
        eprintln!("orx up: agents: {}", line.join(" · "));
        let mut settled = payload;
        for _ in 0..45 {
            if !payload_is_provisional(&settled) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            settled = state.harnesses.payload(&HarnessQuery::default()).await;
        }
        let any_ready = settled["harnesses"]
            .as_array()
            .is_some_and(|all| all.iter().any(|h| h["agentReady"].as_bool() == Some(true)));
        if !payload_is_provisional(&settled) && !any_ready {
            eprintln!("orx up: warning: no coding agent ready — install Claude Code, Codex, OpenCode, Cursor or Antigravity, then connect a local model or sign in.");
        }
    });
}

pub(super) async fn remove_harness_install(
    state: Server,
    id: String,
) -> std::result::Result<(), ApiError> {
    static REMOVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let id: agents::Harness = id.parse().map_err(bad_request)?;
    agents::managed::removable_key(&id.to_string()).map_err(bad_request)?;
    let _data = state.lifecycle.data_dir_gate.read().await;
    let _removing = REMOVING.lock().await;
    state.lifecycle.reject_if_moving()?;
    let _setup = agents::managed::lock_installations()
        .map_err(|e| ApiError(StatusCode::CONFLICT, e.to_string()))?;
    if !state
        .chat
        .remove_harness_install(Store::open()?, &id, async {
            let result = agents::managed::uninstall(&id.to_string()).await;
            state.harnesses.refresh(&id, true).await;
            result
        })
        .await?
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Wait for this agent’s running chats to finish or stop them, then remove it again."
                .into(),
        ));
    }
    Ok(())
}
