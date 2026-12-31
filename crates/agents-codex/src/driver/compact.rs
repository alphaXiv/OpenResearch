use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::events::error_message;
use super::{
    add_orx_servers, codex_native_session, codex_playbook, codex_thread_setup, codex_turn_config,
    config_supports_auto_review, resume_for_compaction,
};
use crate::account::has_chatgpt_oauth;
use crate::process::host::{app_server_supported, host, TurnEvent};
use crate::process::{event_turn_id, record_unowned};
use agents_contract::options::PermissionMode;
use agents_contract::CompactOutcome;
use agents_contract::{CompactInput, SessionHost};
use system::error::{anyhow, Result};

pub(crate) async fn run(
    input: CompactInput,
    events: Arc<dyn SessionHost>,
) -> Result<CompactOutcome> {
    let Some(thread_id) = input.native_session_id.as_deref() else {
        return Ok(CompactOutcome::Fallback);
    };
    let deadline = tokio::time::Instant::now() + input.timeout;
    let client = match tokio::time::timeout_at(deadline, async {
        if !app_server_supported().await {
            return Ok(None);
        }
        if let Some(profile) = &input.profile {
            crate::process::home::prepare_profile(profile)?;
        }
        let live = host().client_for(&input.session_id).await;
        let client = match live {
            Some(client)
                if client.resumed_thread().as_deref() == Some(thread_id)
                    && client.profile == input.profile =>
            {
                Some(client)
            }
            _ => {
                let Some(session) =
                    codex_native_session(thread_id, input.profile.is_some()).await?
                else {
                    if input.profile.is_some() {
                        return Ok(None);
                    }
                    return Err(anyhow!(
                        "Codex's saved thread is missing — cannot compact this chat"
                    ));
                };
                let (repo, playbook_md) = codex_playbook(events.as_ref()).await?;
                let client = host()
                    .ensure(
                        &input.session_id,
                        session.agent_home,
                        input.profile.as_deref(),
                        events.clone(),
                        input.skills_fingerprint,
                    )
                    .await?;
                let config = match codex_turn_config(&client, &repo).await {
                    Err(_) if input.permission_mode == Some(PermissionMode::Bypass) => Value::Null,
                    config => config?,
                };
                let auto_review_supported = config_supports_auto_review(&config)
                    && agents_shared::detect::api_key("OPENAI_BASE_URL").is_none();
                let chatgpt_auth = auto_review_supported
                    && has_chatgpt_oauth(client.agent_home(), input.profile.as_deref());
                let mut setup = codex_thread_setup(
                    &repo,
                    &playbook_md,
                    input.permission_mode,
                    auto_review_supported,
                    input.model.as_deref(),
                    input.service_tier.as_deref(),
                )?;
                add_orx_servers(&mut setup, &config, &input.tools, chatgpt_auth)?;
                resume_for_compaction(&client, thread_id, &session.path, setup).await?;
                Some(client)
            }
        };
        Ok(client)
    })
    .await
    {
        Ok(result) => result?,
        Err(_) => {
            host().kill_session(&input.session_id).await;
            return Err(anyhow!(
                "codex did not finish compacting within {}s",
                input.timeout.as_secs()
            ));
        }
    };
    let Some(client) = client else {
        return Ok(CompactOutcome::Fallback);
    };
    // `thread/compact/start` only starts a turn: codex compacts in the
    // background and reports through the same stream a prompt would, so the
    // request returning is not the compaction being done.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _route = client.register_turn(tx);
    let mut compaction_turn: Option<String> = None;
    let settle = async {
        client
            .request(
                "thread/compact/start",
                serde_json::json!({ "threadId": thread_id }),
            )
            .await?;
        loop {
            let Some(event) = rx.recv().await else {
                return Err(anyhow!("codex stopped reporting during compaction"));
            };
            let event = match event {
                TurnEvent::At { event, .. } => *event,
                event => event,
            };
            let (method, params) = match event {
                TurnEvent::At { .. } => unreachable!("nested Codex event offset"),
                TurnEvent::StartResult(_) => continue,
                TurnEvent::Notification { method, params } => (method, params),
                TurnEvent::Request { id, .. } => {
                    let _ = client.respond_decline(&id).await;
                    continue;
                }
                TurnEvent::Closed => {
                    return Err(client.closed_error("codex closed during compaction"))
                }
            };
            if params.get("threadId").and_then(Value::as_str) != Some(thread_id) {
                record_unowned(events.as_ref(), client.turn_models(), &method, &params);
                continue;
            }
            let event_turn = event_turn_id(&params);
            match method.as_str() {
                "turn/started" if compaction_turn.is_none() => {
                    compaction_turn = event_turn.map(str::to_string);
                }
                "turn/completed"
                    if compaction_turn.is_some() && event_turn == compaction_turn.as_deref() =>
                {
                    let turn = params.get("turn").cloned().unwrap_or(Value::Null);
                    match turn.get("status").and_then(Value::as_str).unwrap_or("") {
                        "completed" => return Ok(()),
                        "inProgress" => {}
                        "failed" => {
                            return Err(anyhow!(
                                "codex compaction failed: {}",
                                error_message(turn.get("error"))
                            ))
                        }
                        other => {
                            return Err(anyhow!("codex compaction ended as `{other}`"));
                        }
                    }
                }
                _ => {}
            }
        }
    };
    match tokio::time::timeout_at(deadline, settle).await {
        Ok(result) => result?,
        Err(_) => {
            if let Some(turn_id) = compaction_turn {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    client.request(
                        "turn/interrupt",
                        serde_json::json!({ "threadId": thread_id, "turnId": turn_id }),
                    ),
                )
                .await;
            }
            host().kill_session(&input.session_id).await;
            return Err(anyhow!(
                "codex did not finish compacting within {}s",
                input.timeout.as_secs()
            ));
        }
    }
    Ok(CompactOutcome::Native)
}
