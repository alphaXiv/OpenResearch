use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use crate::local::chat::{
    is_client_turn_conflict, turn_request_hash, AnnotatedText, ChatHost, RecoveryOverrides,
    SendTurnRequest, TranscriptDisplay, TurnAdmission, TurnAttachments, TurnSubmission,
};
use crate::local::turns::ctx::TurnOverrides;
use crate::local::turns::slot::{TurnGuard, TurnState};
use crate::ui_event::UiEvent;
use store::Store;
use system::error::{anyhow, Result};
use system::now_ms;

#[derive(Debug)]
pub(crate) struct PermanentRunNoticeError(String);

impl std::fmt::Display for PermanentRunNoticeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PermanentRunNoticeError {}

pub(crate) async fn send_run_notice_batch(
    chat: &Arc<ChatHost>,
    session_id: &str,
    notices: &[store::RunNotice],
    mut guard: TurnGuard,
) -> Result<TurnSubmission> {
    let store = Store::open()?;
    let existing = store.get_chat_turn_by_client_id(session_id, &notices[0].client_turn_id)?;
    if let Some(turn) = existing.as_ref().filter(|turn| {
        turn.state == "failed" && matches!(turn.delivery_state.as_str(), "not_sent" | "rejected")
    }) {
        store.record_run_notice_failure(
            session_id,
            &notices[0].client_turn_id,
            turn.error_message
                .as_deref()
                .unwrap_or("Notice was not accepted"),
            false,
            now_ms(),
        )?;
        guard.release().await;
        let result = chat
            .recover_turn(session_id, &turn.id, "retry", RecoveryOverrides::default())
            .await?;
        return Ok(TurnSubmission::Existing(result.turn_id));
    }
    if existing.is_none() {
        let session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| PermanentRunNoticeError("Chat was deleted".into()))?;
        let launch = if session.harness.starts_with("acp:") {
            Some(
                match store.acp_session_state(session_id)? {
                    Some(state) => Some(state),
                    None if session.native_session_id.is_some()
                        || !crate::local::acp::registered_definitions()
                            .iter()
                            .any(|definition| definition.id == session.harness) =>
                    {
                        None
                    }
                    None => store.ensure_acp_session_state(session_id)?,
                }
                .filter(|state| state.launch.id == session.harness)
                .ok_or_else(|| {
                    PermanentRunNoticeError("Chat harness is no longer configured".into())
                })?
                .launch,
            )
        } else {
            None
        };
        let harness =
            crate::local::harness::resolve(&session.harness, launch).ok_or_else(|| {
                PermanentRunNoticeError("Chat harness is no longer configured".into())
            })?;
        let info = crate::local::harness::detect_one(harness.as_ref(), true)
            .await
            .ok_or_else(|| anyhow!("Could not determine chat harness availability"))?;
        if !info.installed {
            return Err(
                PermanentRunNoticeError("Chat harness is no longer installed".into()).into(),
            );
        }
    }
    let result = chat
        .send_message_showing(session_id, run_notice_request(&store, notices, guard)?)
        .await;
    if result.is_err() && store.get_chat_session(session_id)?.is_none() {
        return Err(PermanentRunNoticeError("Chat was deleted".into()).into());
    }
    result
}

pub(crate) fn run_notice_request(
    store: &Store,
    notices: &[store::RunNotice],
    guard: TurnGuard,
) -> Result<SendTurnRequest> {
    let flag_wake = notices[0].is_flag_wake();
    let text = if flag_wake {
        String::new()
    } else {
        notices
            .iter()
            .map(|notice| notice.body.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let mut request = SendTurnRequest {
        messages: vec![AnnotatedText {
            text,
            annotations: Vec::new(),
        }],
        prepared_input: None,
        replace_settings: false,
        transcript: TranscriptDisplay {
            text: Some(String::new()),
            annotations: None,
            orx: Vec::new(),
            record_user_message: false,
        },
        overrides: TurnOverrides::default(),
        images: TurnAttachments::Uploaded(Vec::new()),
        admission: if flag_wake {
            TurnAdmission::FlagWake(guard)
        } else {
            TurnAdmission::Preclaimed(guard)
        },
        client_turn_id: Some(notices[0].client_turn_id.clone()),
        request_hash: None,
        continuation: false,
    };
    if flag_wake {
        return Ok(request);
    }
    let bodies: Vec<_> = notices
        .iter()
        .map(|notice| {
            let mut body = std::borrow::Cow::Borrowed(notice.body.as_str());
            if notice.kind == store::TERMINAL
                && !notices.iter().any(|other| {
                    other.run_id == notice.run_id && other.dedupe == store::INCOMPLETE_SIGNAL_NOTICE
                })
            {
                let availability =
                    crate::engine::monitor::terminal_signal_note(store, &notice.run_id)
                        .unwrap_or_else(|error| {
                            Some(format!(
                                "Could not check final signal collection: {error:#}"
                            ))
                        });
                if let Some(reason) = availability {
                    let body = body.to_mut();
                    body.push_str(store::SIGNAL_AVAILABILITY_PREFIX);
                    body.push_str(&reason);
                }
            }
            body
        })
        .collect();
    if bodies
        .iter()
        .any(|body| matches!(body, std::borrow::Cow::Owned(_)))
    {
        request.request_hash = Some(turn_request_hash(
            &request.messages,
            &request.transcript,
            &request.overrides,
            &request.images,
        )?);
        request.messages[0].text = bodies
            .iter()
            .map(std::convert::AsRef::as_ref)
            .collect::<Vec<_>>()
            .join("\n\n");
    }
    Ok(request)
}

pub(crate) async fn deliver_run_notice_batch(
    chat: &Arc<ChatHost>,
    session_id: &str,
    notices: &[store::RunNotice],
    guard: TurnGuard,
) -> Result<bool> {
    let flagged = notices[0].is_flag_wake();
    let result = send_run_notice_batch(chat, session_id, notices, guard).await;
    let store = Store::open()?;
    match result {
        Ok(submission @ (TurnSubmission::Started(_) | TurnSubmission::Existing(_))) => {
            if let Err(error) = crate::engine::watch::report::after_turn(&store, session_id) {
                eprintln!("orx up: report: marking chat {session_id}'s results: {error:#}");
            }
            if let Some(turn) =
                store.get_chat_turn_by_client_id(session_id, &notices[0].client_turn_id)?
            {
                if !flagged && turn.delivery_state == "accepted" {
                    store.mark_run_notice_batch_delivered(
                        session_id,
                        &notices[0].client_turn_id,
                        now_ms(),
                    )?;
                } else if (flagged && turn.delivery_state == "accepted")
                    || turn.state == "interrupted"
                    || (turn.state == "failed" && turn.delivery_state == "unknown")
                {
                    let reason = if flagged && turn.delivery_state == "accepted" {
                        store::FLAG_DELIVERY_UNCONFIRMED
                    } else if turn.state == "interrupted" {
                        "Notice delivery was interrupted before confirmation"
                    } else {
                        turn.error_message
                            .as_deref()
                            .unwrap_or("Notice delivery could not be confirmed")
                    };
                    store.record_run_notice_failure(
                        session_id,
                        &notices[0].client_turn_id,
                        reason,
                        true,
                        now_ms(),
                    )?;
                } else {
                    return Ok(false);
                }
                if matches!(submission, TurnSubmission::Existing(_)) {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Ok(TurnSubmission::NotStarted) if flagged => Ok(true),
        Ok(_) => Ok(false),
        Err(err) => {
            let permanent = is_client_turn_conflict(&err)
                || err.downcast_ref::<PermanentRunNoticeError>().is_some();
            if let Some(failures) = store.record_run_notice_failure(
                session_id,
                &notices[0].client_turn_id,
                &err.to_string(),
                permanent,
                now_ms(),
            )? {
                if failures == 1 {
                    eprintln!(
                        "orx up: run notices: batch {}: {err}",
                        notices[0].client_turn_id
                    );
                }
                return Ok(true);
            }
            Ok(false)
        }
    }
}

pub(crate) async fn process_run_notices(
    chat: &Arc<ChatHost>,
    store: Store,
    data_dir_move_in_progress: &Arc<std::sync::atomic::AtomicBool>,
) -> Result<Vec<String>> {
    let mut held = Vec::new();
    if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(held);
    }
    store.expire_run_notice_batches(now_ms())?;
    store.retire_unadmitted_flag_wakes(now_ms())?;
    for run in store.retire_unconfirmed_flag_wakes(None, now_ms())? {
        crate::commands::up::api_v2::flag_changed(run);
    }
    if let Err(error) = crate::engine::flags::follow_up_flags(&store, now_ms()) {
        eprintln!("orx up: run notices: following up flags: {error:#}");
    }
    for session_id in store.pending_run_notice_sessions()? {
        if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(held);
        }
        let Some(mut guard) = TurnGuard::claim_idle(
            &chat.turns,
            &session_id,
            TurnState::Reserved { turn_id: None },
        )
        .await
        else {
            held.push(session_id);
            continue;
        };
        if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
            guard.release().await;
            return Ok(held);
        }
        let notices = store.run_notice_batch(&session_id)?;
        if notices.is_empty() {
            held.push(session_id);
            guard.release().await;
            continue;
        }
        let flagged = notices[0].is_flag_wake();
        if store
            .get_chat_turn_by_client_id(&session_id, &notices[0].client_turn_id)?
            .is_none()
        {
            if let Some(plan) = chat
                .turns
                .plan_resume_compaction(&store, &session_id, flagged)
            {
                let session = session_id.clone();
                let moving = data_dir_move_in_progress.clone();
                let owner = chat.clone();
                match chat
                    .turns
                    .spawn_resume_compaction(plan, guard, move |mut guard| async move {
                        let chat = owner;
                        if moving.load(std::sync::atomic::Ordering::SeqCst) {
                            guard.release().await;
                            return;
                        }
                        let notices = match Store::open()
                            .and_then(|store| store.run_notice_batch(&session))
                        {
                            Ok(notices) if !notices.is_empty() => notices,
                            Ok(_) => {
                                guard.release().await;
                                return;
                            }
                            Err(err) => {
                                eprintln!("orx up: run notices: {err}");
                                guard.release().await;
                                return;
                            }
                        };
                        if let Err(err) =
                            deliver_run_notice_batch(&chat, &session, &notices, guard).await
                        {
                            eprintln!("orx up: run notices: {err}");
                        }
                    })
                    .await
                {
                    Ok(()) => {
                        held.push(session_id);
                        continue;
                    }
                    Err(returned_guard) => guard = returned_guard,
                }
            }
        }
        if deliver_run_notice_batch(chat, &session_id, &notices, guard).await? {
            held.push(session_id);
        }
    }
    Ok(held)
}

pub async fn watch_run_notices(
    chat: Arc<ChatHost>,
    mut runs: broadcast::Receiver<crate::engine::bus::RunEvent>,
    data_dir_move_in_progress: Arc<std::sync::atomic::AtomicBool>,
    data_dir_gate: Arc<tokio::sync::Mutex<()>>,
) {
    let mut chats = chat.subscribe();
    let mut busy: HashSet<String> = chat.turns.busy_sessions().await.into_iter().collect();
    let mut sweep = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            event = runs.recv() => match event {
                Ok(crate::engine::bus::RunEvent::Notices { .. })
                | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
                _ => continue,
            },
            event = chats.recv() => match event {
                Ok(UiEvent::ChatBusy { session_id, busy: true }) => {
                    busy.insert(session_id);
                    continue;
                },
                Ok(UiEvent::ChatBusy { session_id, busy: false }) => {
                    if !busy.remove(&session_id) {
                        continue;
                    }
                },
                Err(broadcast::error::RecvError::Lagged(_)) => {},
                _ => continue,
            },
            _ = sweep.tick() => {},
        }
        if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        let _data_dir_guard = data_dir_gate.lock().await;
        let Ok(store) = Store::open() else { continue };
        match process_run_notices(&chat, store, &data_dir_move_in_progress).await {
            Ok(held) => busy.extend(held),
            Err(err) => eprintln!("orx up: run notices: {err}"),
        }
    }
}
