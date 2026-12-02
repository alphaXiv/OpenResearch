use super::files::session_checkout_root;
use super::harnesses::{harnesses_payload, HarnessQuery};
use super::projects::{delete_project_inner, project_json, DeleteProjectQuery};
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/search", get(search::search))
        .route(
            "/api/chat/sessions",
            get(list_chat_sessions).post(create_chat_session),
        )
        .route(
            "/api/chat/sessions/{id}/lit-sources",
            get(project_settings::chat_lit_sources).put(project_settings::set_chat_lit_sources),
        )
        .route(
            "/api/chat/sessions/{id}",
            get(get_chat_session)
                .delete(delete_chat_session)
                .patch(update_chat_session),
        )
        .route("/api/chat/sessions/{id}/messages", get(chat_messages))
        .route("/api/chat/messages/{cited}", get(cited_chat_message))
        .route(
            "/api/chat/sessions/{id}/submissions/{client_id}",
            get(chat_submission),
        )
        .route(
            "/api/chat/sessions/{id}/experiments",
            get(chat_session_experiments),
        )
        .route("/api/chat/sessions/{id}/subagent", get(chat_subagent))
        .route(
            "/api/chat/sessions/{id}/configuration",
            post(set_chat_configuration),
        )
        .route("/api/chat/sessions/{id}/message", post(send_chat_message))
        .route("/api/chat/sessions/{id}/takeover", post(take_over_chat))
        .route("/api/chat/sessions/{id}/shell", post(run_shell_command))
        .route(
            "/api/chat/sessions/{id}/project",
            post(move_chat_to_project).delete(cancel_chat_project_move),
        )
        .route(
            "/api/chat/sessions/{id}/compact",
            post(compact_chat_session),
        )
        .route("/api/chat/sessions/{id}/report", get(chat_report))
        .route(
            "/api/chat/sessions/{id}/report/refresh",
            post(refresh_chat_report),
        )
        .route(
            "/api/chat/sessions/{id}/report/read",
            post(mark_chat_report_read),
        )
        .route(
            "/api/chat/sessions/{id}/report/enabled",
            post(set_chat_report_enabled),
        )
        .route(
            "/api/chat/sessions/{id}/report/models",
            get(chat_report_models),
        )
        .route(
            "/api/chat/sessions/{id}/report/model",
            post(set_chat_report_model),
        )
        .route("/api/chat/active-runs", get(chat_active_runs))
        .route("/api/chat/shown-runs", get(chat_shown_runs))
        .route(
            "/api/chat/sessions/{id}/shown-runs/{run_id}/dismiss",
            post(dismiss_shown_run),
        )
        .route("/api/chat/native-sessions", get(list_native_chats))
        .route("/api/chat/native-sessions/import", post(import_native_chat))
        .route(
            "/api/chat/sessions/{id}/turns/{turnId}/recover",
            post(recover_chat_turn),
        )
        .route("/api/chat/sessions/{id}/side", post(open_side_chat))
        .route("/api/chat/sessions/{id}/fork", post(fork_chat_turn))
        .route("/api/chat/sessions/{id}/branch", post(select_chat_branch))
        .route("/api/chat/sessions/{id}/interrupt", post(interrupt_chat))
        .route(
            "/api/chat/sessions/{id}/limit-timer",
            post(set_chat_limit_timer),
        )
        .route(
            "/api/chat/sessions/{id}/stop-and-archive",
            post(stop_and_archive_chat),
        )
        .route(
            "/api/chat/sessions/{id}/background/{task}/stop",
            post(stop_background_task),
        )
        .route(
            "/api/chat/sessions/{id}/queue/{itemId}",
            axum::routing::delete(cancel_queued_chat).post(retry_queued_chat),
        )
        .route(
            "/api/chat/sessions/{id}/queue/{itemId}/steer",
            post(steer_queued_chat),
        )
        .route("/api/chat/sessions/{id}/respond", post(respond_chat))
        .route("/api/internal/permissions", post(bridge_permission))
        .route("/api/internal/mcp", post(agent_tools::agent_tools))
        .route("/api/chat/attachments/{*name}", get(chat_attachment))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionsQuery {
    project_id: Option<String>,
    scope: Option<String>,
    archived: Option<bool>,
    before_updated_at: Option<i64>,
    before_id: Option<String>,
}

fn sidebar_session_json(
    store: &Store,
    session: &StoredChatSession,
    busy: bool,
    background: Option<&Value>,
    catalog: &Value,
) -> Result<Value> {
    let mut value = local::chat::session_json_with(Some(store), session, busy);
    value["background"] = background.cloned().unwrap_or(Value::Null);
    local::chat::project_model(&mut value, session, catalog);
    value["awaitingInput"] = json!(store.chat_session_awaiting_input(&session.id, busy)?);
    value["lastTurn"] = json!(store.latest_chat_turn(&session.id)?.map(|turn| json!({
        "state": turn.state,
        "startedAt": turn.created_at,
        "errorKind": turn.error_kind,
        "error": turn.error_message,
    })));
    Ok(value)
}

fn sidebar_row_json(
    store: &Store,
    session: &StoredChatSession,
    busy: bool,
    background: Option<&Value>,
    catalog: &Value,
) -> Result<Value> {
    let mut value = sidebar_session_json(store, session, busy, background, catalog)?;
    value["lastRun"] = last_run_json(store, &session.id)?;
    Ok(value)
}

fn sidebar_totals(store: &Store) -> Result<Value> {
    Ok(json!({
        "active": store.count_sidebar_chat_sessions(Some(false))?,
        "archived": store.count_sidebar_chat_sessions(Some(true))?,
    }))
}

fn sidebar_change(name: &str, data: &Value) -> Option<String> {
    let id = match name {
        "chat.session" => &data["session"]["id"],
        "chat.session.deleted" | "chat.busy" | "chat.background" | "chat.branch" => {
            &data["sessionId"]
        }
        "chat.message"
            if data["message"]["parts"]
                .as_array()
                .is_some_and(|parts| parts.iter().any(|part| part["type"] == "prompt")) =>
        {
            &data["sessionId"]
        }
        _ => return None,
    };
    id.as_str().map(str::to_owned)
}

#[derive(Default)]
struct SidebarChanges {
    chats: HashSet<String>,
    runs: HashSet<String>,
    lagged: bool,
}

impl SidebarChanges {
    fn is_empty(&self) -> bool {
        self.chats.is_empty() && self.runs.is_empty() && !self.lagged
    }

    fn chat_event(
        &mut self,
        event: std::result::Result<(&'static str, Value), broadcast::error::RecvError>,
    ) -> bool {
        match event {
            Ok((name, data)) => self.chats.extend(sidebar_change(name, &data)),
            Err(broadcast::error::RecvError::Lagged(_)) => self.lagged = true,
            Err(broadcast::error::RecvError::Closed) => return false,
        }
        true
    }

    fn run_event(
        &mut self,
        event: std::result::Result<crate::engine::bus::RunEvent, broadcast::error::RecvError>,
    ) {
        match event {
            Ok(crate::engine::bus::RunEvent::Changed { run_id, .. }) => {
                self.runs.insert(run_id);
            }
            Err(broadcast::error::RecvError::Lagged(_)) => self.lagged = true,
            _ => {}
        }
    }
}

pub(super) async fn publish_sidebar_rows(
    state: AppState,
    mut events: broadcast::Receiver<(&'static str, Value)>,
    mut runs: broadcast::Receiver<crate::engine::bus::RunEvent>,
) {
    loop {
        let mut changes = SidebarChanges::default();
        while changes.is_empty() {
            tokio::select! {
                event = events.recv() => if !changes.chat_event(event) { return },
                event = runs.recv() => changes.run_event(event),
            }
        }
        let window = tokio::time::sleep(crate::config::paced(Duration::from_millis(50)));
        tokio::pin!(window);
        loop {
            tokio::select! {
                _ = &mut window => break,
                event = events.recv() => if !changes.chat_event(event) { return },
                event = runs.recv() => changes.run_event(event),
            }
        }
        let _data_dir_guard = state.data_dir_gate.lock().await;
        if changes.lagged {
            state.chat.emit_event("resync.required", json!({}));
            continue;
        }
        let busy = state.chat.busy_sessions().await;
        let background = match state.chat.waiting_on().await {
            Ok(background) => background,
            Err(error) => {
                eprintln!(
                    "orx up: could not read chats' background work for the sidebar: {error:#}"
                );
                state.chat.emit_event("resync.required", json!({}));
                continue;
            }
        };
        let catalog = state
            .harnesses
            .lock()
            .await
            .as_ref()
            .map(|(_, catalog)| catalog.clone())
            .unwrap_or(Value::Null);
        let batch = tokio::task::spawn_blocking(move || -> Result<Value> {
            let store = Store::open()?;
            let mut chats = changes.chats;
            for run_id in &changes.runs {
                chats.extend(store.run_subscribers(run_id)?);
            }
            let mut climbing: Vec<String> = chats.iter().cloned().collect();
            while let Some(id) = climbing.pop() {
                if let Some(parent) = store.delegation(&id)?.parent {
                    if chats.insert(parent.clone()) {
                        climbing.push(parent);
                    }
                }
            }
            let totals = sidebar_totals(&store)?;
            let live: Vec<&str> = busy
                .iter()
                .chain(background.keys())
                .map(String::as_str)
                .collect();
            let at_work: HashSet<String> = store
                .sidebar_chat_sessions_at_work(None, &live)?
                .into_iter()
                .map(|session| session.id)
                .collect();
            let cards = chats
                .into_iter()
                .map(|id| {
                    let row = store
                        .get_sidebar_chat_session(&id)?
                        .map(|session| {
                            sidebar_row_json(
                                &store,
                                &session,
                                busy.contains(&session.id),
                                background.get(&session.id),
                                &catalog,
                            )
                        })
                        .transpose()?;
                    Ok(json!({
                        "sessionId": id,
                        "session": row,
                        "atWork": at_work.contains(&id),
                    }))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(json!({ "cards": cards, "totals": totals }))
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|batch| batch);
        match batch {
            Ok(batch) => state.chat.emit_event("chat.sidebar", batch),
            Err(error) => {
                eprintln!("orx up: could not read changed sidebar rows: {error:#}");
                state.chat.emit_event("resync.required", json!({}));
            }
        }
    }
}

fn last_run_json(store: &Store, session_id: &str) -> Result<Value> {
    let Some(run) = store.latest_chat_run(session_id)? else {
        return Ok(Value::Null);
    };
    Ok(match ApiRun::new(store, &run) {
        Ok(run) => json!(run),
        Err(error) => {
            eprintln!(
                "orx up: could not show run {} on chat {session_id}'s card: {error:#}",
                run.id
            );
            Value::Null
        }
    })
}

fn chat_active_runs_json(store: &Store) -> Result<Value> {
    let mut rows = Vec::new();
    for (session_id, run) in store.chat_active_runs()? {
        let experiment_name = store
            .get_local_experiment(&run.experiment_id)?
            .map(|experiment| experiment.display_name().to_string());
        rows.push(json!({
            "sessionId": session_id,
            "run": ApiRun::new(store, &run)?,
            "experimentName": experiment_name,
        }));
    }
    Ok(json!(rows))
}

async fn chat_active_runs() -> ApiResult {
    Ok(Json(chat_active_runs_json(&Store::open()?)?))
}

pub(super) fn chat_shown_runs_json(store: &Store) -> Result<Value> {
    let mut failed_sessions = std::collections::BTreeSet::new();
    let rows = store
        .chat_shown_runs()?
        .into_iter()
        .filter_map(|item| {
            let run = match ApiRun::new(store, &item.run) {
                Ok(run) => run,
                Err(error) => {
                    eprintln!(
                        "orx up: could not show run {} above the composer: {error:#}",
                        item.run.id
                    );
                    failed_sessions.insert(item.session_id);
                    return None;
                }
            };
            Some(json!({
                "sessionId": item.session_id,
                "run": run,
                "experimentName": item.experiment_name,
                "experimentSlug": item.experiment_slug,
                "runNo": item.run_no,
                "runCount": item.run_count,
            }))
        })
        .collect::<Vec<_>>();
    let mut watched = std::collections::HashMap::new();
    let mut rows = rows;
    for row in &mut rows {
        let Some(chat) = row["sessionId"].as_str().map(str::to_owned) else {
            continue;
        };
        if !watched.contains_key(&chat) {
            let watch = crate::engine::watch::chat_summary(store, &chat).unwrap_or_else(|error| {
                eprintln!("orx up: could not read chat {chat}'s watcher summary: {error:#}");
                Value::Null
            });
            watched.insert(chat.clone(), watch);
        }
        row["watch"] = watched[&chat].clone();
    }
    Ok(json!({ "runs": rows, "failedSessions": failed_sessions }))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatShownRunsQuery {
    #[serde(default)]
    include_failures: bool,
}

async fn chat_shown_runs(Query(query): Query<ChatShownRunsQuery>) -> ApiResult {
    blocking_api(move || {
        let mut projection = chat_shown_runs_json(&Store::open()?)?;
        Ok(Json(if query.include_failures {
            projection
        } else {
            projection["runs"].take()
        }))
    })
    .await
}

async fn dismiss_shown_run(Path((session_id, run_id)): Path<(String, String)>) -> ApiResult {
    blocking_api(move || {
        let mut store = Store::open()?;
        if store.get_chat_session(&session_id)?.is_none() {
            return Err(not_found("chat"));
        }
        if store.get_run(&run_id)?.is_none() {
            return Err(not_found("run"));
        }
        match store.dismiss_chat_run(&session_id, &run_id)? {
            crate::store::RunDismissal::Dismissed => Ok(Json(json!({ "dismissed": true }))),
            crate::store::RunDismissal::NotAssociated => Err(not_found("run in this chat")),
            crate::store::RunDismissal::Refused(reason) => {
                Err(ApiError(StatusCode::CONFLICT, reason.into()))
            }
        }
    })
    .await
}

async fn list_chat_sessions(
    State(state): State<AppState>,
    Query(q): Query<SessionsQuery>,
) -> ApiResult {
    let catalog = state
        .harnesses
        .lock()
        .await
        .as_ref()
        .map(|(_, catalog)| catalog.clone())
        .unwrap_or(Value::Null);
    let store = Store::open()?;
    if q.scope.as_deref() == Some("sidebar") {
        let before = match (q.before_updated_at, q.before_id.as_deref()) {
            (Some(at), Some(id)) => Some((at, id)),
            (None, None) => None,
            _ => return Err(bad_request("both cursor fields are required")),
        };
        let mut sessions = store.list_sidebar_chat_sessions(q.archived, before)?;
        let has_more = sessions.len() > 50;
        sessions.truncate(50);
        let next = sessions
            .last()
            .filter(|_| has_more)
            .map(|session| json!({ "updatedAt": session.updated_at, "id": session.id }));
        let busy = state.chat.busy_sessions().await;
        let background = state.chat.waiting_on().await?;
        if before.is_none() {
            let live: Vec<&str> = busy
                .iter()
                .chain(background.keys())
                .map(String::as_str)
                .collect();
            for session in store.sidebar_chat_sessions_at_work(q.archived, &live)? {
                if !sessions.iter().any(|listed| listed.id == session.id) {
                    sessions.push(session);
                }
            }
        }
        let sessions: Vec<Value> = sessions
            .iter()
            .map(|session| {
                sidebar_row_json(
                    &store,
                    session,
                    busy.contains(&session.id),
                    background.get(&session.id),
                    &catalog,
                )
            })
            .collect::<Result<_>>()?;
        return Ok(Json(json!({
            "sessions": sessions,
            "next": next,
            "total": store.count_sidebar_chat_sessions(q.archived)?,
            "totals": sidebar_totals(&store)?,
        })));
    }
    let sessions = match (q.project_id.as_deref(), q.scope.as_deref()) {
        (Some(project_id), _) => store.list_chat_sessions_by_project(project_id)?,
        (None, Some("all")) => store.list_all_chat_sessions()?,
        (None, _) => return Err(bad_request("projectId or scope=all is required")),
    };
    let busy = state.chat.busy_sessions().await;
    let background = state.chat.waiting_on().await?;
    let sessions: Vec<Value> = sessions
        .iter()
        .map(|s| {
            sidebar_session_json(
                &store,
                s,
                busy.contains(&s.id),
                background.get(&s.id),
                &catalog,
            )
        })
        .collect::<Result<_>>()?;
    Ok(Json(json!({ "sessions": sessions })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateChatSessionReq {
    profile: Option<String>,
    project_id: String,
    harness: Option<String>,
    model: Option<String>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    #[serde(default)]
    plan_mode: bool,
    reasoning_level: Option<String>,
    #[serde(default)]
    disabled_lit_sources: Option<Vec<String>>,
}

fn new_chat_settings(
    project_id: String,
    preferences: crate::store::StoredUiState,
    catalog: &Value,
) -> Result<CreateChatSessionReq> {
    let harnesses = catalog
        .get("harnesses")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("OpenResearch could not load New Chat settings."))?;
    let saved = preferences.preferred_agent;
    let selected = match saved.as_ref() {
        Some(saved) => harnesses.iter().find(|h| {
            h.get("id").and_then(Value::as_str) == Some(&saved.harness)
                && h.get("profile")
                    .and_then(|p| p.get("id"))
                    .and_then(Value::as_str)
                    == saved.profile.as_deref()
        }),
        None => harnesses.iter().find(|h| {
            h.get("agentReady").and_then(Value::as_bool) == Some(true)
                && h["defaultModel"].is_string()
        }),
    }
    .ok_or_else(|| {
        anyhow!("Your New Chat agent is unavailable. Select an available agent in New Chat.")
    })?;
    if selected.get("agentReady").and_then(Value::as_bool) != Some(true) {
        return Err(anyhow!("Your New Chat agent is unavailable. Check its installation and sign-in in OpenResearch."));
    }
    let string = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_string);
    let harness = string(selected.get("id"));
    let models = selected.get("models").and_then(Value::as_array);
    let model = saved
        .as_ref()
        .and_then(|s| s.model.clone())
        .filter(|model| local::harness::concrete_model(model))
        .or_else(|| string(selected.get("defaultModel")));
    let metadata = models.and_then(|models| {
        models
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == model.as_deref())
    });
    let options = selected.get("options");
    let choices = metadata
        .and_then(|m| m.get("reasoningLevels"))
        .or_else(|| options.and_then(|o| o.get("reasoningLevels")))
        .and_then(Value::as_array);
    let has = |choices: Option<&Vec<Value>>, id: &str| {
        choices.is_some_and(|choices| {
            choices
                .iter()
                .any(|c| c.get("id").and_then(Value::as_str) == Some(id))
        })
    };
    let model_default = string(metadata.and_then(|m| m.get("defaultReasoningLevel")));
    let default_reasoning = model_default
        .filter(|id| has(choices, id))
        .or_else(|| has(choices, "default").then(|| "default".to_string()))
        .or_else(|| string(options.and_then(|o| o.get("defaultReasoningLevel"))))
        .or_else(|| string(choices.and_then(|c| c.first()).and_then(|c| c.get("id"))));
    let reasoning_level = if choices.is_none_or(Vec::is_empty) {
        Some("default".to_string())
    } else {
        saved
            .as_ref()
            .and_then(|s| s.reasoning_level.clone())
            .filter(|id| has(choices, id))
            .or(default_reasoning)
    };
    let tiers = metadata
        .and_then(|m| m.get("serviceTiers"))
        .and_then(Value::as_array);
    let service_tier = if harness.as_deref() == Some("codex") && tiers.is_some() {
        Some(
            saved
                .as_ref()
                .and_then(|s| s.service_tier.clone())
                .filter(|id| id == "default" || has(tiers, id))
                .unwrap_or_else(|| "default".to_string()),
        )
    } else {
        None
    };
    let permission_mode = match saved.as_ref() {
        Some(saved) => saved.permission_mode.clone(),
        None => string(options.and_then(|o| o.get("defaultPermissionMode"))),
    };
    Ok(CreateChatSessionReq {
        profile: string(selected.get("profile").and_then(|p| p.get("id"))),
        project_id,
        harness,
        model,
        service_tier,
        permission_mode,
        plan_mode: false,
        reasoning_level,
        disabled_lit_sources: None,
    })
}

async fn get_chat_session(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let session = Store::open()?
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let busy = state.chat.is_busy(&id).await;
    Ok(Json(
        json!({ "session": state.chat.session_json(&session, busy).await }),
    ))
}

async fn chat_report(Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        Ok(Json(crate::engine::watch::report::report_json(
            &store, &id,
        )?))
    })
    .await
}

async fn refresh_chat_report(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let chat = store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        crate::engine::watch::report::retry(&state.chat, &store, &chat)?
            .map(Json)
            .map_err(|why| ApiError(StatusCode::CONFLICT, why))
    })
    .await
}

#[derive(Deserialize)]
struct ReportReadReq {
    version: i64,
}

async fn mark_chat_report_read(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ReportReadReq>,
) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        crate::engine::watch::report::mark_read(&state.chat, &store, &id, req.version)?
            .map(Json)
            .map_err(|why| ApiError(StatusCode::CONFLICT, why))
    })
    .await
}

#[derive(Deserialize)]
struct ReportEnabledReq {
    enabled: bool,
}

async fn set_chat_report_enabled(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ReportEnabledReq>,
) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let chat = store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        crate::engine::watch::report::set_enabled(&state.chat, &store, &chat, req.enabled)?
            .map(Json)
            .map_err(|why| ApiError(StatusCode::CONFLICT, why))
    })
    .await
}

async fn chat_report_models(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
    blocking_api(move || {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let models: Vec<Value> = report_routes(&store, &catalog)?
            .iter()
            .map(|route| json!({"harness": route.harness, "profile": route.profile, "model": route.model}))
            .collect();
        Ok(Json(json!({ "models": models })))
    })
    .await
}

fn report_routes(
    store: &Store,
    catalog: &Value,
) -> std::result::Result<Vec<crate::engine::watch::WatchRoute>, ApiError> {
    crate::engine::watch::watch_routes(catalog, &store.ui_state()?)?.ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "orx is still reading which models your agents offer. Try again in a moment.".into(),
        )
    })
}

#[derive(Deserialize)]
struct ReportModelReq {
    #[serde(default)]
    same: bool,
    harness: Option<String>,
    profile: Option<String>,
    model: Option<String>,
}

async fn set_chat_report_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ReportModelReq>,
) -> ApiResult {
    let pick = match (req.same, req.harness, req.model) {
        (true, None, None) => None,
        (false, Some(harness), Some(model)) => Some(crate::engine::watch::route_id(
            &harness,
            req.profile.as_deref(),
            &model,
        )),
        _ => {
            return Err(bad_request(
                "Send either `same: true` or a `harness` and `model`.",
            ))
        }
    };
    let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
    blocking_api(move || {
        let store = Store::open()?;
        let chat = store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let routes = report_routes(&store, &catalog)?;
        crate::engine::watch::check_pick(&chat, pick.as_deref(), &routes).map_err(bad_request)?;
        store.set_chat_watch_route(&chat.id, pick.as_deref())?;
        crate::engine::watch::remember_routes(&catalog);
        Ok(Json(crate::engine::watch::report::picked_model(
            &state.chat,
            &store,
            &chat.id,
        )?))
    })
    .await
}

async fn chat_session_experiments(Path(id): Path<String>) -> ApiResult {
    let store = Store::open()?;
    store
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let experiments = store
        .list_experiments_by_chat_session(&id)?
        .into_iter()
        .map(|row| {
            let current_run = row
                .current_run
                .map(|run| {
                    let mut value = serde_json::to_value(ApiRun::new(&store, &run)?)?;
                    value["cancelRequested"] = json!(run.cancel_requested);
                    value["endedAt"] = json!(run.ended_at);
                    Ok::<_, crate::error::Error>(value)
                })
                .transpose()?;

            Ok(json!({
                "experiment": row.experiment,
                "projectName": row.project_name,
                "currentRun": current_run,
            }))
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(Json(json!({ "experiments": experiments })))
}

async fn create_chat_session(
    State(state): State<AppState>,
    Json(mut req): Json<CreateChatSessionReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let _admission = state
        .project_lifecycle
        .admit(&req.project_id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    let store = Store::open()?;
    let project = store
        .get_local_project(&req.project_id)?
        .ok_or_else(|| not_found("project"))?;
    let _scratch_guard = if project.is_unnamed_scratch() {
        let guard = state.project_creation_lock.clone().lock_owned().await;
        if !store.list_chat_sessions_by_project(&project.id)?.is_empty() {
            req.project_id = local::projects::scratch_project(&store)?.id;
        }
        Some(guard)
    } else {
        None
    };
    let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
    if req.harness.is_none() {
        if let Some(profile) = req.profile.as_deref() {
            req.harness = Some(
                local::agent_profiles::harness_of(profile)
                    .ok_or_else(|| bad_request("Choose an existing agent account"))?
                    .to_string(),
            );
        }
    }
    if req.harness.is_none() {
        let mut preferences = store.ui_state()?;
        let project = store.project_settings(&req.project_id)?;
        let pinned = project.agent;
        let from_project = pinned.is_some();
        if pinned.is_some() {
            preferences.preferred_agent = pinned;
        }
        let disabled_lit_sources = req.disabled_lit_sources.take();
        req = new_chat_settings(req.project_id, preferences, &catalog).map_err(|error| {
            if from_project {
                bad_request("This project's agent for new chats is unavailable. Check its installation and sign-in, or choose another agent in Project settings.")
            } else {
                bad_request(error)
            }
        })?;
        req.disabled_lit_sources = disabled_lit_sources;
    }
    let harness = req
        .harness
        .ok_or_else(|| bad_request("no agent selected"))?;
    if !local::harness::is_chat_harness(&harness) {
        return Err(bad_request(format!("unknown harness: {harness}")));
    }
    let nonempty = |s: Option<String>| s.filter(|v| !v.trim().is_empty());
    let permission_mode = nonempty(req.permission_mode);
    let service_tier = nonempty(req.service_tier);
    if permission_mode
        .as_deref()
        .is_some_and(|mode| local::harness::permission_mode_for(&harness, mode).is_none())
    {
        return Err(bad_request(
            "invalid permission mode for the selected agent",
        ));
    }
    if service_tier
        .as_deref()
        .is_some_and(|tier| local::harness::service_tier_for(&harness, tier).is_none())
    {
        return Err(bad_request("invalid speed for the selected agent"));
    }
    if req.plan_mode && !local::harness::supports_command_plan(&harness) {
        return Err(bad_request("this agent activates Plan through permissions"));
    }
    if let Some(id) = &req.profile {
        local::agent_profiles::home(id, &harness).map_err(bad_request)?;
    }
    let model = local::harness::selected_model(
        &catalog,
        &harness,
        req.profile.as_deref(),
        req.model.as_deref(),
    )
    .map_err(bad_request)?;
    let disabled_lit_sources = req
        .disabled_lit_sources
        .map(project_settings::lit_sources)
        .transpose()
        .map_err(bad_request)?;
    let session = StoredChatSession {
        profile_id: req.profile,
        id: format!("chat_{}", uuid::Uuid::new_v4()),
        project_id: req.project_id,
        harness,
        native_session_id: None,
        native_fork_at: None,
        title: None,
        title_source: None,
        model,
        service_tier,
        permission_mode,
        plan_mode: req.plan_mode,
        plan_reset_pending: false,
        reasoning_level: nonempty(req.reasoning_level),
        archived: false,
        context_usage_json: None,
        bootstrap_context: None,
        goal: None,
        active_leaf_id: None,
        side_parent_session_id: None,
        side_parent_leaf_id: None,
        created_at: now_ms(),
        updated_at: now_ms(),
    };
    store.create_chat_session(&session)?;
    if let Some(disabled) = &disabled_lit_sources {
        store.set_chat_lit_sources(&session.id, Some(disabled))?;
    }
    state.chat.emit_session(Some(session.clone())).await;
    Ok(Json(
        json!({ "session": state.chat.session_json(&session, false).await }),
    ))
}

async fn list_native_chats() -> ApiResult {
    let chats = tokio::task::spawn_blocking(|| {
        let owned = Store::open()?.native_ids_outside(&[])?;
        Ok::<_, crate::error::Error>(local::native_chats::list(
            &owned,
            local::native_chats::LISTING_LIMIT,
        ))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("native chat scan failed: {e}")))??;
    let chats: Vec<Value> = chats
        .iter()
        .map(|chat| {
            json!({
                "harness": chat.harness,
                "nativeId": chat.native_id,
                "title": chat.title,
                "cwd": chat.cwd,
                "updatedAt": chat.updated_at,
            })
        })
        .collect();
    Ok(Json(json!({ "chats": chats })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportNativeChatReq {
    project_id: String,
    harness: String,
    native_id: String,
    title: Option<String>,
}

async fn import_native_chat(
    State(state): State<AppState>,
    Json(req): Json<ImportNativeChatReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    if !local::native_chats::is_importable(&req.harness) {
        return Err(bad_request("that agent's chats cannot be adopted"));
    }
    let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
    let native_model =
        local::native_chats::selection_model(&catalog, &req.harness, None, &req.native_id)?;
    let model =
        local::harness::selected_model(&catalog, &req.harness, None, native_model.as_deref())
            .map_err(bad_request)?;
    let _admission = state
        .project_lifecycle
        .admit(&req.project_id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    let session = tokio::task::spawn_blocking(move || {
        local::chat::import_native_chat(
            &Store::open()?,
            &req.project_id,
            &req.harness,
            &req.native_id,
            req.title,
            model,
        )
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("import failed: {e}")))??;
    let session = state
        .chat
        .emit_session(Some(session))
        .await
        .ok_or_else(|| not_found("chat session"))?;
    Ok(Json(
        json!({ "session": state.chat.session_json(&session, false).await }),
    ))
}

#[derive(Deserialize)]
struct OpenSideChatReq {
    agent: Option<crate::store::StoredAgentSelection>,
}

async fn open_side_chat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<OpenSideChatReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    if let Some(agent) = &req.agent {
        check_agent(agent)?;
    }
    let parent = Store::open()?
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    if parent.side_parent_session_id.is_some() {
        return Err(bad_request("a side chat cannot open its own side chat"));
    }
    let _admission = state
        .project_lifecycle
        .admit(&parent.project_id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    harnesses_payload(&state, &HarnessQuery::default()).await;
    let session = state
        .chat
        .open_side_chat(&parent, req.agent)
        .await
        .map_err(|error| {
            if error.is::<local::harness::ModelSelectionError>() {
                bad_request(error)
            } else {
                ApiError::from(error)
            }
        })?;
    Ok(Json(
        json!({ "session": state.chat.session_json(&session, false).await }),
    ))
}

async fn delete_chat_session(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    reject_if_moving(&state)?;
    let chat = state.chat.clone();
    let store = Store::open()?;
    let scratch = store
        .get_chat_session(&id)?
        .map(|session| store.get_local_project(&session.project_id))
        .transpose()?
        .flatten()
        .filter(|project| project.is_unnamed_scratch());
    drop(store);
    tokio::spawn(async move {
        chat.delete_session(&id).await?;
        let Some(project) = scratch else {
            return Ok(());
        };
        let query = DeleteProjectQuery {
            delete_artifacts: true,
            only_unused_scratch: true,
        };
        match delete_project_inner(state, project.id.clone(), query).await {
            Ok(Json(deleted)) if deleted["ok"] == false => {}
            Ok(Json(deleted)) => {
                if let Some(error) = deleted["artifactsError"].as_str() {
                    eprintln!("orx up: {error}");
                }
                if let Err(error) = std::fs::remove_dir_all(&project.repo_path) {
                    eprintln!("orx up: could not remove {}: {error}", project.repo_path);
                }
            }
            Err(error) => eprintln!(
                "orx up: kept the scratch project {} after its last chat: {}",
                project.id, error.1
            ),
        }
        Ok::<_, crate::error::Error>(())
    })
    .await
    .map_err(|error| anyhow!("chat deletion task failed: {error}"))??;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateChatSessionReq {
    agent: Option<crate::store::StoredAgentSelection>,
    harness: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    profile: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    reasoning_level: Option<String>,
    archived: Option<bool>,
    title: Option<String>,
    plan_mode: Option<bool>,
    permission_mode: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    goal: Option<Option<String>>,
    autonomy: Option<serde::de::IgnoredAny>,
    notify_parent: Option<bool>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeConfigurationInput {
    option_id: String,
    value: String,
}

async fn set_chat_configuration(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<NativeConfigurationInput>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let session = store
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let saved = store
        .acp_session_state(&id)?
        .ok_or_else(|| bad_request("This chat is not an ACP session"))?;
    let _reservation;
    let client = match state.chat.acp.connected(&id).await {
        Ok(client) => {
            _reservation = None;
            client
        }
        Err(_) => {
            _reservation = Some(
                local::chat::TurnGuard::claim(&state.chat, &id, None)
                    .await
                    .ok_or_else(|| {
                        bad_request(
                            "Chat is busy; try changing the option again after the turn finishes",
                        )
                    })?,
            );
            let native_id = session.native_session_id.as_deref().ok_or_else(|| {
                bad_request("Start the conversation before changing agent options")
            })?;
            let project = store
                .get_local_project(&session.project_id)?
                .ok_or_else(|| not_found("project"))?;
            let session_id = id.clone();
            let (cwd, _) = tokio::task::spawn_blocking(move || {
                local::opencode::ensure_playbook(
                    &project,
                    &session_id,
                    Some(local::harness::acp::SESSION_SKILLS_DIR),
                )
            })
            .await
            .map_err(bad_request)?
            .map_err(bad_request)?;
            let client = state
                .chat
                .acp
                .get(&id, &saved.launch, &cwd)
                .await
                .map_err(bad_request)?;
            let mcp_servers = local::harness::acp::orx_mcp_servers(&id, state.chat.up_port())
                .map_err(bad_request)?;
            match client.restore(native_id, &cwd, mcp_servers).await {
                Ok(configuration) => store.set_acp_configuration(&id, &configuration)?,
                Err(error) => {
                    state.chat.acp.stop(&id).await;
                    return Err(bad_request(error));
                }
            }
            client.end_turn();
            client
        }
    };
    client
        .configure(&id, &input.option_id, &input.value)
        .await
        .map_err(bad_request)?;
    let session = Store::open()?.get_chat_session(&id)?;
    let session = state
        .chat
        .emit_session(session)
        .await
        .ok_or_else(|| bad_request("Chat session no longer exists"))?;
    Ok(Json(
        state
            .chat
            .session_json(&session, state.chat.is_busy(&id).await)
            .await,
    ))
}

fn check_agent(agent: &crate::store::StoredAgentSelection) -> Result<(), ApiError> {
    if !local::harness::is_chat_harness(&agent.harness) {
        return Err(bad_request("Choose an available agent"));
    }
    if let Some(profile) = &agent.profile {
        local::agent_profiles::home(profile, &agent.harness).map_err(bad_request)?;
    }
    if agent
        .permission_mode
        .as_deref()
        .is_some_and(|mode| local::harness::permission_mode_for(&agent.harness, mode).is_none())
    {
        return Err(bad_request(
            "invalid permission mode for the selected agent",
        ));
    }
    if agent
        .service_tier
        .as_deref()
        .is_some_and(|tier| local::harness::service_tier_for(&agent.harness, tier).is_none())
    {
        return Err(bad_request("invalid speed for the selected agent"));
    }
    Ok(())
}

async fn update_chat_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateChatSessionReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let session = if req.agent.is_some() || req.harness.is_some() || req.profile.is_some() {
        let current = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let mut selection = if let Some(agent) = req.agent {
            agent
        } else {
            let harness = req.harness.unwrap_or_else(|| current.harness.clone());
            let same_harness = harness == current.harness;
            let profile = req.profile.unwrap_or_else(|| {
                if same_harness {
                    current.profile_id.clone()
                } else {
                    None
                }
            });
            let same_agent = same_harness && profile == current.profile_id;
            StoredAgentSelection {
                profile,
                harness: harness.clone(),
                model: req.model.unwrap_or_else(|| {
                    if same_agent {
                        current.model.clone()
                    } else {
                        None
                    }
                }),
                service_tier: req.service_tier.or_else(|| {
                    if same_harness {
                        current.service_tier.clone()
                    } else {
                        None
                    }
                }),
                permission_mode: req.permission_mode.or_else(|| {
                    if same_harness {
                        current.permission_mode.clone()
                    } else {
                        None
                    }
                }),
                reasoning_level: req.reasoning_level.or_else(|| {
                    if same_harness {
                        current.reasoning_level.clone()
                    } else {
                        None
                    }
                }),
            }
        };
        check_agent(&selection)?;
        let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
        selection.model = local::harness::selected_model(
            &catalog,
            &selection.harness,
            selection.profile.as_deref(),
            selection.model.as_deref(),
        )
        .map_err(bad_request)?;
        state
            .chat
            .set_agent(&id, selection)
            .await
            .map_err(bad_request)?
    } else if let Some(title) = req.title {
        let title = title.trim();
        if title.is_empty() {
            return Err(bad_request("title cannot be empty"));
        }
        state
            .chat
            .set_title(&id, title)
            .await?
            .ok_or_else(|| not_found("chat session"))?
    } else if let Some(archived) = req.archived {
        let store = Store::open()?;
        store.set_chat_session_archived(&id, archived)?;
        state
            .chat
            .emit_session(store.get_chat_session(&id)?)
            .await
            .ok_or_else(|| not_found("chat session"))?
    } else if let Some(plan_mode) = req.plan_mode {
        state
            .chat
            .set_plan_mode(&id, plan_mode)
            .await?
            .ok_or_else(|| not_found("chat session"))?
    } else if let Some(goal) = req.goal {
        let goal = goal
            .map(|goal| goal.trim().to_string())
            .filter(|goal| !goal.is_empty());
        state
            .chat
            .set_goal(&id, goal.as_deref())
            .await?
            .ok_or_else(|| not_found("chat session"))?
    } else if let Some(permission_mode) = req.permission_mode {
        let harness = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?
            .harness;
        if harness == "claude-code" {
            local::harness::claude::check_full_access(local::harness::permission_mode_for(
                &harness,
                &permission_mode,
            ))
            .map_err(bad_request)?;
        }
        state
            .chat
            .set_permission_mode(&id, &permission_mode)
            .await?
            .ok_or_else(|| not_found("chat session"))?
    } else if req.autonomy.is_some() {
        Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?
    } else if req.notify_parent == Some(false) {
        let store = Store::open()?;
        let parent = store.delegation(&id)?.parent;
        let session = local::chat::delegation::release_delegate(&store, &id)?
            .ok_or_else(|| not_found("chat session"))?;
        state.chat.emit_session(Some(session.clone())).await;
        if let Some(parent) = parent {
            state
                .chat
                .emit_event("chat.background", json!({ "sessionId": parent }));
        }
        session
    } else {
        return Err(bad_request("nothing to update"));
    };
    let busy = state.chat.is_busy(&id).await;
    Ok(Json(
        json!({ "session": state.chat.session_json(&session, busy).await }),
    ))
}

#[derive(Deserialize)]
struct ChatProjectReq {
    name: String,
    path: String,
    project: Option<String>,
    scratch: Option<bool>,
    proposal: Option<String>,
}

async fn move_chat_to_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ChatProjectReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let moved = state
        .chat
        .move_to_new_project(
            &id,
            &req.name,
            &req.path,
            req.project.as_deref().zip(req.scratch),
            req.proposal.as_deref(),
        )
        .await
        .map_err(bad_request)?;
    Ok(Json(match moved {
        Some(project) => json!({ "project": project_json(&project), "pending": false }),
        None => json!({ "pending": true }),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelChatProjectMoveQ {
    requested_at: Option<i64>,
}

async fn cancel_chat_project_move(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<CancelChatProjectMoveQ>,
) -> ApiResult {
    if !state.chat.cancel_project_move(&id, q.requested_at).await? {
        return Err(bad_request(
            "No move is waiting for this chat; it may have started or been replaced.",
        ));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentQuery {
    part_id: String,
}

async fn chat_subagent(Path(id): Path<String>, Query(query): Query<SubagentQuery>) -> ApiResult {
    let session = Store::open()?
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let mut messages = local::chat::list_messages(&id)?;
    let spawn = messages
        .iter_mut()
        .find_map(|message| local::chat::find_part_mut(&mut message.parts, &query.part_id))
        .ok_or_else(|| not_found("subagent"))?;
    Ok(Json(json!(local::chat::subagent::snapshot(
        &session, spawn
    )?)))
}

async fn cited_chat_message(Path(cited): Path<String>) -> ApiResult {
    let store = Store::open()?;
    let message = local::chat::delegation::cited_message(&store, &cited)?
        .ok_or_else(|| not_found("message"))?;
    let source = local::chat::stored_to_wire(&message)
        .parts
        .into_iter()
        .find_map(|part| part.orx);
    let agent_chat = match &source {
        Some(source) => source.from.clone().filter(|from| from.starts_with("chat_")),
        None => (message.role == "assistant").then(|| message.session_id.clone()),
    };
    let harness = message
        .native_harness
        .clone()
        .filter(|_| message.role == "assistant")
        .or(agent_chat
            .map(|id| store.get_chat_session(&id))
            .transpose()?
            .flatten()
            .map(|session| session.harness));
    let preview =
        local::chat::delegation::preview(&local::chat::delegation::message_text(&message));
    let project_id = store
        .get_chat_session(&message.session_id)?
        .map(|session| session.project_id);
    Ok(Json(json!({
        "projectId": project_id,
        "sessionId": message.session_id,
        "messageId": message.id,
        "harness": harness,
        "preview": preview,
    })))
}

async fn chat_messages(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    // Messages first: these are two connections, so a turn writing between them
    // can only leave the leaf *ahead* of the list, which the client falls back on
    // safely — the other order hides a reply that is already in the list.
    let messages = local::chat::list_messages(&id)?;
    let session = Store::open()?
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let queued = state.chat.queued_items(&id);
    Ok(Json(json!({
        "messages": messages,
        "queued": queued,
        "activeLeafId": session.active_leaf_id,
    })))
}

async fn chat_submission(Path((id, client_id)): Path<(String, String)>) -> ApiResult {
    let store = Store::open()?;
    if store.get_chat_session(&id)?.is_none() {
        return Err(not_found("chat session"));
    }
    Ok(Json(
        json!({ "accepted": store.has_chat_submission(&id, &client_id)? }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendChatReq {
    text: String,
    client_turn_id: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    plan_mode: Option<bool>,
    reasoning_level: Option<String>,
    #[serde(default)]
    images: Vec<local::chat::ImageAttachment>,
    #[serde(default)]
    annotations: Vec<local::chat::TextAnnotation>,
    mode: Option<SendMode>,
}

#[derive(Deserialize)]
struct TakeOverChatReq {
    agent: crate::store::StoredAgentSelection,
    #[serde(flatten)]
    message: SendChatReq,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum SendMode {
    Steer,
}

#[derive(Deserialize)]
struct ShellCommandReq {
    command: String,
}

async fn run_shell_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ShellCommandReq>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    let command = req.command.trim().to_string();
    if command.is_empty() {
        return Err(bad_request("command is required"));
    }
    if state.chat.is_busy(&id).await {
        return Err(ApiError(StatusCode::CONFLICT, "session is busy".into()));
    }
    let session_id = id.clone();
    let root = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let session = store
            .get_chat_session(&session_id)?
            .ok_or_else(|| not_found("chat session"))?;
        let project = store
            .get_local_project(&session.project_id)?
            .ok_or_else(|| not_found("project"))?;
        session_checkout_root(&store, &project, &session.id)
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("shell task failed: {e}")))??;
    let message = state
        .chat
        .run_shell_command(&id, command, root)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "message": message })))
}

async fn compact_chat_session(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    if state.chat.is_busy(&id).await {
        return Err(ApiError(StatusCode::CONFLICT, "session is busy".into()));
    }
    let probe = id.clone();
    tokio::task::spawn_blocking(move || {
        Store::open()?
            .get_chat_session(&probe)?
            .ok_or_else(|| not_found("chat session"))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("compact task failed: {e}")))??;
    let message = state
        .chat
        .compact_session(&id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "message": message })))
}

async fn send_chat_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SendChatReq>,
) -> ApiResult {
    submit_chat_message(state, id, req, None).await
}

async fn take_over_chat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<TakeOverChatReq>,
) -> ApiResult {
    submit_chat_message(state, id, req.message, Some(req.agent)).await
}

async fn submit_chat_message(
    state: AppState,
    id: String,
    req: SendChatReq,
    agent: Option<crate::store::StoredAgentSelection>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let session = store
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let project = store
        .get_local_project(&session.project_id)?
        .ok_or_else(|| not_found("project"))?;
    let takeover = agent
        .filter(|agent| agent.harness != session.harness || agent.profile != session.profile_id);
    let harness = takeover
        .as_ref()
        .map_or(session.harness, |agent| agent.harness.clone());
    let slash_skills = local::chat::builtin_slash_skill_names(&project, &req.text);
    let text = req.text.trim().to_string();
    let annotations = req
        .annotations
        .into_iter()
        .filter(|annotation| !annotation.text.trim().is_empty())
        .collect::<Vec<_>>();
    if text.is_empty() && req.images.is_empty() && annotations.is_empty() {
        return Err(bad_request("text is required"));
    }
    let overrides = local::chat::TurnOverrides {
        clear_model: req.model == Some(None),
        model: req.model.flatten(),
        service_tier: req.service_tier,
        permission_mode: req.permission_mode,
        permission_revision: None,
        plan_mode: req.plan_mode,
        plan_revision: None,
        reasoning_level: req.reasoning_level,
    };
    let conflict_or = |error: anyhow::Error| {
        if local::chat::is_client_turn_conflict(&error) {
            ApiError(StatusCode::CONFLICT, error.to_string())
        } else {
            ApiError::from(error)
        }
    };
    let (response, capture_message) = if let Some(mut agent) = takeover {
        check_agent(&agent)?;
        local::chat::refuse_acp_switch(&store, &id, &agent.harness).map_err(bad_request)?;
        let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
        agent.model = local::harness::selected_model(
            &catalog,
            &agent.harness,
            agent.profile.as_deref(),
            agent.model.as_deref(),
        )
        .map_err(bad_request)?;
        let result = state
            .chat
            .take_over(
                &id,
                agent,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
            )
            .await
            .map_err(conflict_or)?;
        let capture = !result.existing;
        (json!({ "ok": true, "turn": result }), capture)
    } else if matches!(req.mode, Some(SendMode::Steer)) {
        let result = state
            .chat
            .steer_message(
                &id,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
            )
            .await
            .map_err(conflict_or)?;
        match result {
            Some(turn) => {
                let capture = !turn.existing;
                (json!({ "ok": true, "turn": turn }), capture)
            }
            None => (json!({ "ok": true, "steered": true }), true),
        }
    } else {
        let result = state
            .chat
            .send_message(
                &id,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
            )
            .await
            .map_err(conflict_or)?;
        let capture = !result.existing;
        (json!({ "ok": true, "turn": result }), capture)
    };
    if capture_message {
        crate::telemetry::capture_chat_message_sent(&harness);
        for skill in slash_skills {
            crate::telemetry::capture_skill_invoked(skill, "slash", Some(&harness));
        }
    }
    Ok(Json(response))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecoverChatReq {
    action: String,
    #[serde(default, deserialize_with = "present_nullable_string")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    service_tier: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    permission_mode: Option<Option<String>>,
    plan_mode: Option<bool>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    reasoning_level: Option<Option<String>>,
}

fn present_nullable_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

async fn recover_chat_turn(
    State(state): State<AppState>,
    Path((id, turn_id)): Path<(String, String)>,
    Json(req): Json<RecoverChatReq>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    let latest = Store::open()
        .and_then(|store| store.latest_chat_turn(&id))
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if latest.is_some_and(|turn| turn.id != turn_id) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "A later message replaced this turn.".into(),
        ));
    }
    let result = state
        .chat
        .recover_turn(
            &id,
            &turn_id,
            &req.action,
            local::chat::RecoveryOverrides {
                model: req.model,
                service_tier: req.service_tier,
                permission_mode: req.permission_mode,
                plan_mode: req.plan_mode,
                reasoning_level: req.reasoning_level,
            },
        )
        .await
        .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
    Ok(Json(json!({ "ok": true, "turn": result })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForkChatReq {
    message_id: String,
    text: Option<String>,
}

async fn fork_chat_turn(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ForkChatReq>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    let edit_text = match req.text {
        Some(text) if !text.trim().is_empty() => Some(text),
        Some(_) => return Err(bad_request("text is required")),
        None => None,
    };
    let invocation = if let Some(text) = edit_text.as_deref() {
        let store = Store::open()?;
        let session = store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let project = store
            .get_local_project(&session.project_id)?
            .ok_or_else(|| not_found("project"))?;
        let skills = local::chat::builtin_slash_skill_names(&project, text);
        Some((session.harness, skills))
    } else {
        None
    };
    let kind = edit_text
        .map(local::chat::ForkKind::Edit)
        .unwrap_or(local::chat::ForkKind::Retry);
    let started = state
        .chat
        .fork_turn(&id, &req.message_id, kind)
        .await
        .map_err(bad_request)?;
    if started {
        if let Some((harness, skills)) = invocation {
            crate::telemetry::capture_chat_message_sent(&harness);
            for skill in skills {
                crate::telemetry::capture_skill_invoked(skill, "slash", Some(&harness));
            }
        }
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectBranchReq {
    leaf_id: String,
}

async fn select_chat_branch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SelectBranchReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    state
        .chat
        .select_branch(&id, &req.leaf_id)
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "ok": true })))
}

async fn chat_attachment(
    Path(name): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    if !local::chat::stays_in_attachments_dir(&name) {
        return Err(bad_request("invalid attachment name"));
    }
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let path = local::chat::attachment_path(&local::chat::attachments_dir()?, &name);
        let file = std::fs::File::open(&path).map_err(|_| not_found("attachment"))?;
        let metadata = file.metadata().map_err(|_| not_found("attachment"))?;
        if !metadata.is_file() {
            return Err(not_found("attachment"));
        }
        let resolved = crate::paths::canonicalize(&path).map_err(|_| not_found("attachment"))?;
        Ok((resolved.to_string_lossy().into_owned(), file))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("attachment task failed: {e}")))??;
    crate::commands::file_serve::disk_response(
        &type_path,
        file,
        local::files::presentation_for_path(&type_path),
        &method,
        &headers,
        "max-age=31536000, immutable",
    )
    .await
    .map_err(ApiError::from)
}

async fn interrupt_chat(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    state.chat.interrupt_by_user(&id).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct LimitTimerReq {
    stopped: bool,
}

async fn set_chat_limit_timer(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<LimitTimerReq>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    Store::open()?
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    state.chat.set_limit_timer(&id, req.stopped).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn stop_and_archive_chat(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    reject_if_moving(&state)?;
    let chat = state.chat;
    tokio::spawn(async move {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        if !chat.queued_items(&id).is_empty() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "This chat has queued messages. Remove them, then mark it done.".into(),
            ));
        }
        chat.interrupt(&id).await?;
        let mut guard = local::chat::TurnGuard::claim(&chat, &id, None)
            .await
            .ok_or_else(|| {
                ApiError(
                    StatusCode::CONFLICT,
                    "The chat took on another turn. Try marking it done again.".into(),
                )
            })?;
        chat.claude.interrupt_session(&id).await;
        chat.stop_delegates(&id).await?;

        let reason = format!("Cancel requested by marking chat {id} done in the dashboard.");
        for (session, run) in store.chat_active_runs()? {
            if session == id && run.chat_session_id.as_deref() == Some(id.as_str()) {
                api_v2::cancel_run(
                    &run,
                    &reason,
                    Some(&crate::store::StopContext::by(crate::store::StopBy::User)),
                )
                .await
                .map_err(|error| anyhow!("Could not stop experiment run {}: {error}", run.id))?;
                store.dismiss_run_notices(&run.id, &id, now_ms())?;
            }
        }
        store.set_chat_session_archived(&id, true)?;
        guard.release().await;
        let session = chat
            .emit_session(store.get_chat_session(&id)?)
            .await
            .ok_or_else(|| not_found("chat session"))?;
        Ok(Json(
            chat.session_json(&session, chat.is_busy(&id).await).await,
        ))
    })
    .await
    .map_err(|error| anyhow!("Could not finish marking the chat done: {error}"))?
}

async fn stop_background_task(
    State(state): State<AppState>,
    Path((id, task)): Path<(String, String)>,
) -> ApiResult {
    reject_if_moving(&state)?;
    if !state.chat.stop_background(&id, &task).await? {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "That background task has already finished.".into(),
        ));
    }
    Ok(Json(json!({ "ok": true })))
}

async fn cancel_queued_chat(
    State(state): State<AppState>,
    Path((id, item_id)): Path<(String, String)>,
) -> ApiResult {
    let removed = state.chat.cancel_queued(&id, &item_id)?;
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

async fn retry_queued_chat(
    State(state): State<AppState>,
    Path((id, item_id)): Path<(String, String)>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    let retried = state.chat.retry_queued(&id, &item_id)?;
    if !retried {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "queued message is no longer available for retry".into(),
        ));
    }
    Ok(Json(json!({ "ok": true, "retried": retried })))
}

async fn steer_queued_chat(
    State(state): State<AppState>,
    Path((id, item_id)): Path<(String, String)>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    match state.chat.steer_queued(&id, &item_id).await? {
        local::chat::SteerQueuedOutcome::Steered => {
            Ok(Json(json!({ "ok": true, "steered": true })))
        }
        local::chat::SteerQueuedOutcome::Conflict(reason) => {
            Err(ApiError(StatusCode::CONFLICT, reason.into()))
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RespondReq {
    prompt_id: String,
    #[serde(default = "default_true")]
    approve: bool,
    #[serde(default)]
    resume_mode: Option<String>,
    #[serde(default)]
    answers: Vec<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    annotations: Vec<local::chat::TextAnnotation>,
    #[serde(default)]
    env: Vec<local::chat::env_request::EnvAnswer>,
}

async fn respond_chat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<RespondReq>,
) -> ApiResult {
    reject_if_stopping(&state)?;
    state
        .chat
        .respond(local::chat::PromptAnswer {
            session_id: id,
            prompt_id: req.prompt_id,
            approve: req.approve,
            resume_mode: req.resume_mode,
            answers: req.answers,
            note: req.note,
            annotations: req
                .annotations
                .into_iter()
                .filter(|annotation| !annotation.text.trim().is_empty())
                .collect(),
            from: None,
            env: req.env,
        })
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "ok": true })))
}

async fn bridge_permission(
    State(state): State<AppState>,
    Json(req): Json<BridgePermissionReq>,
) -> ApiResult {
    let decision = state
        .chat
        .request_permission(
            &req.session_id,
            &req.token,
            &req.tool_name,
            req.tool_input,
            req.tool_use_id.as_deref(),
        )
        .await
        .map_err(bad_request)?;
    Ok(Json(serde_json::to_value(decision).map_err(bad_request)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BridgePermissionReq {
    session_id: String,
    token: String,
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
    #[serde(default)]
    tool_use_id: Option<String>,
}
