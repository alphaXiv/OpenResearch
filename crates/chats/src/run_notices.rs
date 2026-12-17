use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use crate::{
    is_client_turn_conflict, turn_request_hash, AnnotatedText, Chats, RecoveryOverrides,
    SendTurnRequest, TranscriptDisplay, TurnAdmission, TurnAttachments, TurnSubmission,
};
use store::Store;
use system::error::{anyhow, Result};
use system::now_ms;
use turns::db::TurnsDb;
use turns::TurnEvent;
use turns::TurnOverrides;
use turns::{Reservation, Reserve};

#[derive(Debug)]
pub struct PermanentRunNoticeError(String);

impl std::fmt::Display for PermanentRunNoticeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PermanentRunNoticeError {}

pub async fn send_run_notice_batch(
    chat: &Arc<Chats>,
    session_id: &str,
    notices: &[runs::RunNotice],
    guard: Reservation,
) -> Result<TurnSubmission> {
    let store = Store::open()?;
    let existing =
        TurnsDb(&store).get_chat_turn_by_client_id(session_id, &notices[0].client_turn_id)?;
    if let Some(turn) = existing.as_ref().filter(|turn| {
        turn.state == "failed" && matches!(turn.delivery_state.as_str(), "not_sent" | "rejected")
    }) {
        runs::Runs::record_run_notice_failure(
            &store,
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
                match TurnsDb(&store).acp_session_state(session_id)? {
                    Some(state) => Some(state),
                    None if session.native_session_id.is_some()
                        || !agents::custom_agent_definitions()
                            .iter()
                            .any(|definition| definition.id == session.harness) =>
                    {
                        None
                    }
                    None => TurnsDb(&store).ensure_acp_session_state(session_id)?,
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
        let info = match launch {
            Some(launch) => agents::detect_launched(launch, agents::Depth::Snapshot).await,
            None => {
                if agents::agent(&session.harness).is_none() {
                    return Err(PermanentRunNoticeError(
                        "Chat harness is no longer configured".into(),
                    )
                    .into());
                }
                agents::detect(&session.harness, agents::Depth::Snapshot).await
            }
        }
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

pub fn run_notice_request(
    store: &Store,
    notices: &[runs::RunNotice],
    guard: Reservation,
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
        images: TurnAttachments::Attached(Vec::new()),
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
                    other.run_id == notice.run_id && other.dedupe == runs::INCOMPLETE_SIGNAL_NOTICE
                })
            {
                let availability = runs::monitor::terminal_signal_note(store, &notice.run_id)
                    .unwrap_or_else(|error| {
                        Some(format!(
                            "Could not check final signal collection: {error:#}"
                        ))
                    });
                if let Some(reason) = availability {
                    let body = body.to_mut();
                    body.push_str(runs::SIGNAL_AVAILABILITY_PREFIX);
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

pub async fn deliver_run_notice_batch(
    chat: &Arc<Chats>,
    session_id: &str,
    notices: &[runs::RunNotice],
    guard: Reservation,
) -> Result<bool> {
    let flagged = notices[0].is_flag_wake();
    let result = send_run_notice_batch(chat, session_id, notices, guard).await;
    let store = Store::open()?;
    match result {
        Ok(submission @ (TurnSubmission::Started(_) | TurnSubmission::Existing(_))) => {
            if let Err(error) = crate::report::after_turn(&store, session_id) {
                eprintln!("orx up: report: marking chat {session_id}'s results: {error:#}");
            }
            if let Some(turn) = TurnsDb(&store)
                .get_chat_turn_by_client_id(session_id, &notices[0].client_turn_id)?
            {
                if !flagged && turn.delivery_state == "accepted" {
                    runs::Runs::mark_run_notice_batch_delivered(
                        &store,
                        session_id,
                        &notices[0].client_turn_id,
                        now_ms(),
                    )?;
                } else if (flagged && turn.delivery_state == "accepted")
                    || turn.state == "interrupted"
                    || (turn.state == "failed" && turn.delivery_state == "unknown")
                {
                    let reason = if flagged && turn.delivery_state == "accepted" {
                        runs::FLAG_DELIVERY_UNCONFIRMED
                    } else if turn.state == "interrupted" {
                        "Notice delivery was interrupted before confirmation"
                    } else {
                        turn.error_message
                            .as_deref()
                            .unwrap_or("Notice delivery could not be confirmed")
                    };
                    runs::Runs::record_run_notice_failure(
                        &store,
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
            if let Some(failures) = runs::Runs::record_run_notice_failure(
                &store,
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

pub async fn process_run_notices(
    chat: &Arc<Chats>,
    store: Store,
    data_dir_move_in_progress: &Arc<std::sync::atomic::AtomicBool>,
) -> Result<Vec<String>> {
    let mut held = Vec::new();
    if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(held);
    }
    runs::Runs::expire_run_notice_batches(&store, now_ms())?;
    runs::Runs::retire_unadmitted_flag_wakes(&store, now_ms())?;
    for run in runs::Runs::retire_unconfirmed_flag_wakes(&store, None, now_ms())? {
        chat.runs.flag_changed(run);
    }
    if let Err(error) =
        runs::flags::follow_up_flags(&store, now_ms(), |run| chat.runs.flag_changed(run))
    {
        eprintln!("orx up: run notices: following up flags: {error:#}");
    }
    for session_id in runs::Runs::pending_run_notice_sessions(&store)? {
        if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(held);
        }
        let Some(mut guard) = chat
            .turns
            .reserve(
                &session_id,
                Reserve::Idle {
                    allow_queued: false,
                },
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
        let notices = runs::Runs::run_notice_batch(&store, &session_id)?;
        if notices.is_empty() {
            held.push(session_id);
            guard.release().await;
            continue;
        }
        let flagged = notices[0].is_flag_wake();
        if TurnsDb(&store)
            .get_chat_turn_by_client_id(&session_id, &notices[0].client_turn_id)?
            .is_none()
        {
            if let Some(plan) = guard.plan_compaction(&store, flagged) {
                let session = session_id.clone();
                let moving = data_dir_move_in_progress.clone();
                let owner = chat.clone();
                match guard
                    .compact_then(plan, move |guard| async move {
                        let chat = owner;
                        if moving.load(std::sync::atomic::Ordering::SeqCst) {
                            guard.release().await;
                            return;
                        }
                        let notices = match Store::open()
                            .and_then(|store| runs::Runs::run_notice_batch(&store, &session))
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
    chat: Arc<Chats>,
    mut runs: broadcast::Receiver<runs::RunEvent>,
    data_dir_move_in_progress: Arc<std::sync::atomic::AtomicBool>,
    data_dir_gate: Arc<tokio::sync::Mutex<()>>,
) {
    let mut chats = chat.turns.subscribe();
    let mut busy: HashSet<String> = chat.turns.busy().await.into_iter().collect();
    let mut sweep = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            event = runs.recv() => match event {
                Ok(runs::RunEvent::Notices { .. })
                | Err(broadcast::error::RecvError::Lagged(_)) => {},
                Err(broadcast::error::RecvError::Closed) => return,
                _ => continue,
            },
            event = chats.recv() => match event {
                Ok(TurnEvent::ChatBusy { session_id, busy: true }) => {
                    busy.insert(session_id);
                    continue;
                },
                Ok(TurnEvent::ChatBusy { session_id, busy: false }) => {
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
