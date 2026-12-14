use crate::store::StoreExt;
use std::collections::{HashMap, HashSet};

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::cmd::{self, Role};
use super::{harnesses_payload, reject_if_moving, ApiError, AppState, HarnessQuery};
use crate::error::{anyhow, bail, Result};
use crate::local::chat::{delegation, news, OrxDisplay, OrxKind, OrxSource, TurnOverrides};
use crate::local::model_routes;
use crate::store::search::SearchRequest;
use crate::store::{Store, StoredChatSession};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentToolRequest {
    session_id: String,
    token: String,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(super) enum AgentToolReply {
    Tools {
        tools: Vec<Value>,
    },
    #[serde(rename_all = "camelCase")]
    Called {
        content: Vec<ToolText>,
        is_error: bool,
    },
}

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct ToolText {
    #[serde(rename = "type")]
    kind: &'static str,
    text: String,
}

pub(super) async fn agent_tools(
    State(state): State<AppState>,
    Json(request): Json<AgentToolRequest>,
) -> std::result::Result<Json<AgentToolReply>, super::RawError> {
    if delegation::agent_token(&request.session_id) != request.token {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "unknown agent token".into()).into());
    }
    let caller = Store::open()?
        .get_chat_session(&request.session_id)?
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "unknown agent token".into()))?;
    match request.method.as_str() {
        "tools/list" => {
            let store = Store::open()?;
            let role = if store.get_swarm_member_by_session(&caller.id)?.is_some() {
                Role::Member
            } else if store.get_swarm_by_companion_session(&caller.id)?.is_some() {
                Role::Companion
            } else if caller
                .side_parent_session_id
                .as_deref()
                .and_then(|parent| store.get_swarm_by_session(parent).ok().flatten())
                .is_some()
                || !store.list_project_swarms(&caller.project_id)?.is_empty()
            {
                Role::Observer
            } else {
                Role::Chat
            };
            Ok(Json(AgentToolReply::Tools {
                tools: cmd::tools(&caller.harness, role),
            }))
        }
        "tools/call" => {
            let name = request
                .params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = request
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            reject_if_moving(&state)?;
            let (text, is_error) = match cmd::call(&state, &caller.id, name, args).await {
                Some(Ok(text)) => (text, false),
                Some(Err(error)) => (error, true),
                None => (format!("Unknown tool `{name}`."), true),
            };
            Ok(Json(AgentToolReply::Called {
                content: vec![ToolText { kind: "text", text }],
                is_error,
            }))
        }
        other => Err(ApiError(StatusCode::BAD_REQUEST, format!("unknown method {other}")).into()),
    }
}

pub(super) const WAIT_DEFAULT_SECONDS: u64 = 600;

/// The longest `wait` under `harness`. Antigravity ends every MCP call after three minutes and
/// takes no longer timeout.
pub(super) fn longest_wait(harness: &str) -> u64 {
    if harness == "antigravity" {
        170
    } else {
        delegation::WAIT_MAX_SECONDS
    }
}

fn normalize_swarm_compute_backend(raw: &str) -> Result<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let base = trimmed.strip_suffix("_job").unwrap_or(&trimmed);
    let canonical = match base {
        "local" => "local_job",
        "k8s" | "kubernetes" => "k8s_job",
        "ssh" => "ssh_job",
        "modal" => "modal_job",
        "slurm" => "slurm_job",
        "hf" | "huggingface" => "hf_job",
        "openresearch" | "cloud" => "openresearch_job",
        other => bail!(
            "Unknown `computeBackend` `{other}`. Use one of: local, k8s, ssh, modal, slurm, hf, openresearch."
        ),
    };
    Ok(canonical.to_string())
}

fn resolve_swarm_agent_route(
    available: &[model_routes::Model],
    model_id: &str,
    route_name: Option<&str>,
) -> Result<model_routes::Route> {
    match model_routes::resolve(available, model_id, route_name) {
        Ok(route) => Ok(route),
        Err(primary_err) => {
            let query = model_id.trim();
            for model in available {
                for route in &model.routes {
                    if route_name.is_some_and(|want| route.name != want) {
                        continue;
                    }
                    if route.model.eq_ignore_ascii_case(query) {
                        return Ok(route.clone());
                    }
                }
            }
            Err(anyhow!(primary_err))
        }
    }
}

fn swarm_route_effort(
    route: &model_routes::Route,
    requested: Option<&str>,
) -> Result<Option<String>> {
    match requested {
        Some(effort) => {
            if !route.efforts.is_empty() && !route.efforts.iter().any(|e| e == effort) {
                bail!(
                    "`{effort}` is not an effort `{}` takes on {}: {}.",
                    route.model,
                    route.name,
                    route.efforts.join(", ")
                );
            }
            Ok(Some(effort.to_string()))
        }
        None => Ok(
            crate::local::swarm::default_swarm_effort(&route.model).filter(|default| {
                route.efforts.is_empty() || route.efforts.iter().any(|e| e == default)
            }),
        ),
    }
}

pub(super) async fn swarm_swap_model(
    state: &AppState,
    caller: &StoredChatSession,
    args: &Value,
) -> Result<String> {
    let member_name = optional_text(args, "member")
        .ok_or_else(|| anyhow!("`member` is required: the @handle of the agent to move."))?;
    let model_id = optional_text(args, "model")
        .ok_or_else(|| anyhow!("`model` is required. Call `models` for the ids."))?;
    let reason = optional_text(args, "reason")
        .ok_or_else(|| anyhow!("`reason` is required: one line the board shows with the move."))?;

    let available = models(state, None).await?;
    let route = resolve_swarm_agent_route(&available, model_id, optional_text(args, "route"))?;
    let target = crate::store::SwarmProvider {
        harness: route.harness.clone(),
        profile: route.profile.clone(),
    };
    let (swarm, member) =
        crate::local::swarm::check_director_swap(&caller.id, member_name, &target)?;
    let agent = crate::store::StoredAgentSelection {
        profile: route.profile.clone(),
        harness: route.harness.clone(),
        model: Some(route.model.clone()),
        service_tier: None,
        permission_mode: None,
        reasoning_level: swarm_route_effort(&route, optional_text(args, "effort"))?,
    };

    let waits = crate::local::swarm::switch_member_agent(
        &state.chat,
        &state.swarm_coordinator,
        &swarm.id,
        &member.id,
        agent,
        crate::local::swarm::SwapBy::Director { reason },
    )
    .await?;
    Ok(if waits {
        format!(
            "@{} is in a turn, so it moves to `{}` on {} when that turn ends. Another move before then replaces this one.",
            member.name, route.model, route.name
        )
    } else {
        format!(
            "Moved @{} to `{}` on {}.",
            member.name, route.model, route.name
        )
    })
}

pub(super) async fn propose_swarm(
    state: &AppState,
    caller: &StoredChatSession,
    args: &Value,
) -> Result<String> {
    let existing = crate::local::swarm::open_swarm_proposal(&state.chat, &caller.id)?;
    let obj = args.as_object();

    let goal = match optional_text(args, "goal") {
        Some(g) => g.to_string(),
        None => existing
            .as_ref()
            .map(|p| p.goal.clone())
            .filter(|g| !g.trim().is_empty())
            .ok_or_else(|| anyhow!("`goal` is required when creating a new Swarm proposal."))?,
    };
    let title = match optional_text(args, "title") {
        Some(t) => t.to_string(),
        None => existing
            .as_ref()
            .map(|p| p.title.clone())
            .unwrap_or_default(),
    };
    let kickoff_notes = if obj.is_some_and(|m| m.contains_key("kickoffNotes")) {
        optional_text(args, "kickoffNotes").map(str::to_string)
    } else {
        existing.as_ref().and_then(|p| p.kickoff_notes.clone())
    };
    let auto_post_runs = args
        .get("autoPostRuns")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| existing.as_ref().is_none_or(|p| p.auto_post_runs));
    let assign_reviewers = args
        .get("assignReviewers")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| existing.as_ref().is_none_or(|p| p.assign_reviewers));

    let compute_backend = if let Some(val) = obj.and_then(|m| m.get("computeBackend")) {
        match val {
            Value::Null => None,
            Value::String(s) if s.trim().is_empty() => None,
            Value::String(s) => Some(normalize_swarm_compute_backend(s)?),
            _ => bail!("`computeBackend` must be a string or null."),
        }
    } else if let Some(prev) = existing.as_ref() {
        prev.compute_backend.clone()
    } else {
        let store = Store::open()?;
        crate::local::compute_default(&store, &caller.project_id)?
            .and_then(|target| normalize_swarm_compute_backend(&target.value.0).ok())
    };

    let max_concurrent_runs = if let Some(val) = obj.and_then(|m| m.get("maxConcurrentRuns")) {
        match val {
            Value::Null => None,
            Value::Number(n) => {
                let slots = n
                    .as_u64()
                    .filter(|&v| v > 0)
                    .ok_or_else(|| anyhow!("`maxConcurrentRuns` must be a positive integer."))?;
                Some(slots.clamp(1, 64) as u32)
            }
            _ => bail!("`maxConcurrentRuns` must be an integer or null."),
        }
    } else {
        existing.as_ref().and_then(|p| p.max_concurrent_runs)
    };

    let usd_limit = |key: &str, current: Option<f64>| -> Result<Option<f64>> {
        match obj.and_then(|m| m.get(key)) {
            None => Ok(current),
            Some(Value::Null) => Ok(Some(0.0)),
            Some(Value::Number(n)) => n
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(Some)
                .ok_or_else(|| anyhow!("`{key}` must be 0 or more dollars, or null.")),
            Some(_) => Err(anyhow!("`{key}` must be a number or null.")),
        }
    };
    let spend_limit_usd = usd_limit(
        "spendLimitUsd",
        existing.as_ref().and_then(|p| p.spend_limit_usd),
    )?;
    let compute_spend_limit_usd = usd_limit(
        "computeSpendLimitUsd",
        existing.as_ref().and_then(|p| p.compute_spend_limit_usd),
    )?;

    let time_limit_ms = if let Some(val) = obj.and_then(|m| m.get("timeLimitMinutes")) {
        match val {
            Value::Null => Some(0),
            Value::Number(n) => {
                let mins = n.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    anyhow!("`timeLimitMinutes` must be a finite number or null.")
                })?;
                Some((mins.max(0.0) * 60_000.0).round() as i64)
            }
            _ => bail!("`timeLimitMinutes` must be a number or null."),
        }
    } else if let Some(val) = obj.and_then(|m| m.get("timeLimitMs")) {
        match val {
            Value::Null => Some(0),
            Value::Number(n) => {
                let ms = n
                    .as_i64()
                    .ok_or_else(|| anyhow!("`timeLimitMs` must be an integer or null."))?;
                Some(ms.max(0))
            }
            _ => bail!("`timeLimitMs` must be an integer or null."),
        }
    } else {
        existing.as_ref().and_then(|p| p.time_limit_ms)
    };

    let agents = if let Some(raw_agents) = obj.and_then(|m| m.get("agents")) {
        let items = raw_agents
            .as_array()
            .ok_or_else(|| anyhow!("`agents` must be an array."))?;
        if items.is_empty() {
            bail!("`agents` cannot be empty; include at least one model.");
        }
        let available = models(state, None).await?;
        if available.is_empty() {
            bail!(
                "No agent is ready on this machine. The user can sign in to one in OpenResearch."
            );
        }
        let mut resolved = Vec::with_capacity(items.len());
        let mut total_count: u32 = 0;
        for item in items {
            let model_name = optional_text(item, "model")
                .ok_or_else(|| anyhow!("Each entry in `agents` requires a `model` id."))?;
            let route_name = optional_text(item, "route");
            let route = resolve_swarm_agent_route(&available, model_name, route_name)?;
            let count = match item.get("count") {
                None | Some(Value::Null) => 1u32,
                Some(Value::Number(n)) => {
                    let c = n.as_u64().ok_or_else(|| {
                        anyhow!("`count` for `{model_name}` must be an integer from 1 to 12.")
                    })?;
                    if !(1..=12).contains(&c) {
                        bail!("`count` for `{model_name}` must be between 1 and 12.");
                    }
                    c as u32
                }
                _ => bail!("`count` for `{model_name}` must be an integer from 1 to 12."),
            };
            total_count = total_count.saturating_add(count);
            let effort = swarm_route_effort(&route, optional_text(item, "effort"))?;
            let role = optional_text(item, "role").map(str::to_string);
            resolved.push(crate::local::swarm::SwarmProposedAgent {
                harness: route.harness,
                profile_id: route.profile,
                model: route.model,
                reasoning_level: effort,
                count,
                role,
            });
        }
        if total_count > 48 {
            bail!("A swarm can have at most 48 agents (requested {total_count}).");
        }
        resolved
    } else {
        existing.map(|p| p.agents).unwrap_or_default()
    };

    crate::local::swarm::propose_swarm_setup(
        &state.chat,
        &caller.id,
        crate::local::swarm::SwarmSetupProposal {
            title,
            goal,
            kickoff_notes,
            agents,
            compute_backend,
            max_concurrent_runs,
            spend_limit_usd,
            compute_spend_limit_usd,
            time_limit_ms,
            auto_post_runs,
            assign_reviewers,
            revision: 0,
        },
    )
    .await
}

pub(super) async fn delegate(
    state: &AppState,
    caller: &StoredChatSession,
    args: &Value,
) -> Result<String> {
    let store = Store::open()?;
    let delegation = store.delegation(&caller.id)?;
    if !delegation.may_delegate {
        bail!("This chat cannot start delegates: the chat that delegated to it did not allow nesting. Do the work yourself, or `send` the chat that delegated to you.");
    }
    let request = optional_text(args, "clientRequestId");
    let id = delegation::started_chat_id(caller, request);
    if request.is_some() && store.latest_chat_turn(&id)?.is_some() {
        return Ok(format!(
            "Already started chat `{id}` for this clientRequestId."
        ));
    }
    let notify = args.get("notify").and_then(Value::as_bool).unwrap_or(true);
    let may_delegate = match args.get("canDelegate").and_then(Value::as_bool) {
        Some(allowed) => allowed,
        None => store.ui_state()?.nested_delegation,
    };
    let own_worktree = match optional_text(args, "worktree") {
        None | Some("shared") => false,
        Some("own") => true,
        Some(other) => bail!("`worktree` is `shared` or `own`, not `{other}`."),
    };
    let written = text(args, "task")?;
    let task = delegation::delegate_task(
        &delegation::expand_refs(&store, written)?,
        &caller.id,
        notify.then_some((delegation.depth + 1, may_delegate)),
    );
    let models = models(state, optional_text(args, "route")).await?;
    let route = model_routes::resolve(&models, text(args, "model")?, optional_text(args, "route"))
        .map_err(|e| anyhow!(e))?;
    let effort = optional_text(args, "effort");
    if let Some(effort) = effort.filter(|effort| !route.efforts.iter().any(|e| e == effort)) {
        bail!(if route.efforts.is_empty() {
            format!(
                "`{}` on {} takes no effort level; omit `effort`.",
                route.model, route.name
            )
        } else {
            format!(
                "`{effort}` is not an effort `{}` takes on {}: {}.",
                route.model,
                route.name,
                route.efforts.join(", ")
            )
        });
    }
    let _admission = state
        .admit_project(&caller.project_id)
        .map_err(|error| anyhow!(error.1))?;
    let permission = delegation::delegate_permission(caller, &route.harness)?;
    let title = optional_text(args, "title").map(str::to_string);
    let child = delegation::delegate_session(
        id,
        caller,
        &route,
        permission,
        effort.map(str::to_string),
        title,
        own_worktree,
    );
    let created = match store.create_chat_session(&child) {
        Ok(()) => true,
        Err(_) if request.is_some() && store.get_chat_session(&child.id)?.is_some() => false,
        Err(error) => return Err(error),
    };
    if notify {
        if let Err(error) = store
            .record_chat_delegate(&child.id, &caller.id, may_delegate)
            .and_then(|()| store.subscribe_chat(&caller.id, &child.id, None))
        {
            if created {
                store.delete_chat_session(&child.id)?;
            }
            return Err(error);
        }
    }
    state.chat.emit_session(Some(child.clone())).await;
    let sent = state
        .chat
        .send_message(
            &child.id,
            task,
            TurnOverrides::default(),
            Vec::new(),
            Vec::new(),
            request.map(|_| format!("ct_{}", child.id)),
            Some(OrxDisplay {
                text: written.to_string(),
                source: OrxSource {
                    kind: OrxKind::Task,
                    from: Some(caller.id.clone()),
                    status: None,
                    post_ids: Vec::new(),
                },
            }),
        )
        .await;
    if let Err(error) = sent {
        if created {
            let _ = state.chat.delete_session(&child.id).await;
        }
        return Err(error);
    }
    let effort = effort
        .map(|effort| format!(" at {effort} effort"))
        .unwrap_or_default();
    Ok(if notify {
        format!(
            "Delegated to chat `{}` running `{}` on {}{effort}. Its answer arrives here as a new message when it finishes, or sooner through `wait`.",
            child.id, route.model, route.name
        )
    } else {
        format!(
            "Started chat `{}` running `{}` on {}{effort}. It is not your delegate and you are not subscribed to it; `subscribe` to hear from it.",
            child.id, route.model, route.name
        )
    })
}

pub(super) async fn wait(
    state: &AppState,
    caller: &StoredChatSession,
    args: &Value,
) -> Result<String> {
    let all = match optional_text(args, "until") {
        None | Some("any") => false,
        Some("all") => true,
        Some(other) => bail!("`until` is `any` or `all`, not `{other}`."),
    };
    let timeout = args
        .get("timeoutSeconds")
        .and_then(Value::as_u64)
        .unwrap_or(WAIT_DEFAULT_SECONDS)
        .clamp(1, longest_wait(&caller.harness));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let started = crate::store::now_ms();
    let named = args
        .get("chatIds")
        .is_some()
        .then(|| chat_ids(args))
        .transpose()?;
    let mut waiting: Vec<String> = {
        let store = Store::open()?;
        if let Some(ids) = &named {
            for id in ids {
                chat(&store, id)?;
                if id == &caller.id {
                    bail!("A chat cannot wait on itself.");
                }
                store.subscribe_chat(&caller.id, id, None)?;
            }
        }
        store
            .list_chat_subscriptions(Some(&caller.id))?
            .into_iter()
            .filter(|sub| sub.outstanding && !sub.paused)
            .map(|sub| sub.target_session_id)
            .filter(|id| named.as_ref().is_none_or(|ids| ids.contains(id)))
            .collect()
    };
    if waiting.is_empty() {
        return Ok("Nothing to wait for: every chat you subscribe to has told you its latest answer, or the user turned off its notifications.".into());
    }
    let mut collected = Vec::new();
    let mut paused: Vec<String> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    loop {
        let store = Store::open()?;
        if !state.chat.is_busy(&caller.id).await {
            return Ok("This turn ended before any news arrived.".into());
        }
        let mut asked = false;
        for item in news::chat_news(&store, Some(&caller.id))? {
            if !waiting.iter().any(|id| id == item.target())
                || (matches!(item, news::News::Answer(_))
                    && state.chat.is_busy(item.target()).await)
            {
                continue;
            }
            asked |= matches!(item, news::News::Question { .. });
            if matches!(item, news::News::Answer(_)) {
                waiting.retain(|id| id != item.target());
            }
            collected.push(item);
        }
        let subscriptions = store.list_chat_subscriptions(Some(&caller.id))?;
        waiting.retain(|id| {
            let Some(sub) = subscriptions
                .iter()
                .find(|sub| &sub.target_session_id == id)
            else {
                gone.push(id.clone());
                return false;
            };
            if sub.paused {
                paused.push(id.clone());
            }
            sub.outstanding && !sub.paused
        });
        let done = if all {
            waiting.is_empty()
        } else {
            !collected.is_empty()
        };
        let steered = state.chat.steered_since(&caller.id, started);
        if asked || done || steered || waiting.is_empty() || std::time::Instant::now() >= deadline {
            let mut told = Vec::new();
            for item in collected {
                if let Some(token) = item.claim(&store)? {
                    item.settle(&store, &token, true)?;
                    told.push(item);
                }
            }
            let mut text = if told.is_empty() && steered {
                "A message for this chat arrived; it follows this result.".to_string()
            } else if told.is_empty() {
                format!("No news after {timeout} seconds.")
            } else {
                news::messages(&store, &told)?
                    .into_iter()
                    .map(|(text, _)| text)
                    .collect::<Vec<_>>()
                    .join("\n\n---\n\n")
            };
            let list = |ids: &[String]| {
                ids.iter()
                    .map(|id| format!("`{id}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if !paused.is_empty() {
                text.push_str(&format!(
                    "\n\nThe user turned off notifications from {}; read it with `status` when you need it.",
                    list(&paused)
                ));
            }
            if !gone.is_empty() {
                text.push_str(&format!(
                    "\n\nYou no longer subscribe to {}: it was deleted or unsubscribed.",
                    list(&gone)
                ));
            }
            if !waiting.is_empty() {
                text.push_str(&format!(
                    "\n\nStill working: {}. Wait again, or end your turn: their news arrives as new messages.",
                    list(&waiting)
                ));
            }
            return Ok(text);
        }
        drop(store);
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

pub(super) async fn chats(
    state: &AppState,
    caller: &StoredChatSession,
    args: &Value,
) -> Result<String> {
    let view = optional_text(args, "view");
    let query = optional_text(args, "query");
    let relation = optional_text(args, "relation");
    if [view, query, relation].iter().flatten().count() != 1 {
        bail!("Give one of `view`, `query` or `relation`.");
    }
    if relation.is_none() && optional_text(args, "of").is_some() {
        bail!("`of` goes with `relation`.");
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 50) as usize;

    let activity = Activity::read(state).await?;
    let store = Store::open()?;
    let listing = Listing {
        activity,
        projects: store
            .list_local_projects()?
            .into_iter()
            .map(|project| (project.id, project.name))
            .collect(),
        caller: &caller.id,
        store: &store,
    };

    let mut lines = Vec::new();
    let heading = match (view, query, relation.unwrap_or_default()) {
        (Some("inbox"), _, _) => {
            let mut before: Option<(i64, String)> = None;
            'pages: loop {
                let page = store.list_sidebar_chat_sessions(
                    Some(false),
                    before.as_ref().map(|(at, id)| (*at, id.as_str())),
                )?;
                let more = page.len() > 50;
                for session in page.into_iter().take(50) {
                    before = Some((session.updated_at, session.id.clone()));
                    let (line, working) = listing.line(&session, None)?;
                    if !working {
                        lines.push(line);
                    }
                    if lines.len() > limit {
                        break 'pages;
                    }
                }
                if !more {
                    break;
                }
            }
            "The inbox, newest first:".to_string()
        }
        (Some("working"), _, _) => {
            let live: Vec<&str> = listing.activity.live().collect();
            let mut sessions = store.sidebar_chat_sessions_at_work(Some(false), &live)?;
            sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
            for session in &sessions {
                let (line, working) = listing.line(session, None)?;
                if working {
                    lines.push(line);
                }
            }
            "At work, newest first:".to_string()
        }
        (Some(other), _, _) => bail!("`view` is `inbox` or `working`, not `{other}`."),
        (_, Some(query), _) => {
            let mut seen = HashSet::new();
            let mut cursor = None;
            while lines.len() <= limit {
                let request: SearchRequest = serde_json::from_value(
                    json!({ "q": query, "scope": "all", "limit": 100, "cursor": cursor }),
                )?;
                let page = store.search_chat_messages(&request.prepare()?)?;
                if page.requires_longer_query {
                    bail!("Search with at least one word of 3 or more characters.");
                }
                for hit in page.hits {
                    if !seen.insert(hit.session_id.clone()) {
                        continue;
                    }
                    let Some(session) = store.get_chat_session(&hit.session_id)? else {
                        continue;
                    };
                    let snippet = hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ");
                    let (line, _) = listing.line(&session, None)?;
                    lines.push(format!("{line}\n  > {snippet}"));
                }
                cursor = page.cursor;
                if cursor.is_none() {
                    break;
                }
            }
            "Chats matching, newest first:".to_string()
        }
        (None, None, relation) => {
            let of = chat(&store, optional_text(args, "of").unwrap_or(&caller.id))?;
            match relation {
                "parent" => match parent(&store, &of.id)? {
                    Some((id, kind)) => {
                        let (line, _) = listing.line(&chat(&store, &id)?, None)?;
                        lines.push(line);
                        format!("Chat `{}` is a {kind} of:", of.id)
                    }
                    None => format!(
                        "Chat `{}` was started by the user; it has no parent.",
                        of.id
                    ),
                },
                "children" => {
                    for (id, kind) in children(&store, &of.id)? {
                        if let Some(child) = store.get_chat_session(&id)? {
                            lines.push(listing.line(&child, Some(kind))?.0);
                        }
                    }
                    format!("Chats `{}` started:", of.id)
                }
                "siblings" => {
                    let Some((parent, _)) = parent(&store, &of.id)? else {
                        return Ok(format!(
                            "Chat `{}` was started by the user; it has no siblings.",
                            of.id
                        ));
                    };
                    for (id, kind) in children(&store, &parent)? {
                        if id == of.id {
                            continue;
                        }
                        if let Some(sibling) = store.get_chat_session(&id)? {
                            lines.push(listing.line(&sibling, Some(kind))?.0);
                        }
                    }
                    format!("Other chats `{parent}` started:")
                }
                "tree" => {
                    let mut root = of.id.clone();
                    let mut seen = HashSet::from([root.clone()]);
                    while let Some((id, _)) = parent(&store, &root)? {
                        if !seen.insert(id.clone()) {
                            break;
                        }
                        root = id;
                    }
                    let mut stack = vec![(root, 0, None)];
                    let mut seen = HashSet::new();
                    while let Some((id, depth, kind)) = stack.pop() {
                        if !seen.insert(id.clone()) {
                            continue;
                        }
                        let Some(session) = store.get_chat_session(&id)? else {
                            continue;
                        };
                        let (line, _) = listing.line(&session, kind)?;
                        lines.push(format!("{}{line}", "  ".repeat(depth)));
                        let below = children(&store, &id)?;
                        stack.extend(
                            below
                                .into_iter()
                                .rev()
                                .map(|(child, kind)| (child, depth + 1, Some(kind))),
                        );
                    }
                    format!("The tree of chats `{}` belongs to:", of.id)
                }
                other => bail!(
                    "`relation` is `parent`, `children`, `siblings` or `tree`, not `{other}`."
                ),
            }
        }
    };

    if lines.is_empty() {
        return Ok(format!("{heading}\n\nNone."));
    }
    let more = lines.len() > limit;
    lines.truncate(limit);
    let mut text = format!("{heading}\n\n{}", lines.join("\n"));
    if more {
        text.push_str("\n\nMore chats follow; raise `limit` to see them.");
    }
    Ok(text)
}

struct Activity {
    busy: HashSet<String>,
    background: HashSet<String>,
    runs: HashSet<String>,
}

impl Activity {
    async fn read(state: &AppState) -> Result<Self> {
        Ok(Self {
            busy: state.chat.busy_sessions().await.into_iter().collect(),
            background: state.chat.waiting_on().await?.into_keys().collect(),
            runs: Store::open()?
                .chat_active_runs()?
                .into_iter()
                .map(|(chat, _)| chat)
                .collect(),
        })
    }

    fn live(&self) -> impl Iterator<Item = &str> {
        self.busy.union(&self.background).map(String::as_str)
    }

    fn state(&self, store: &Store, session: &StoredChatSession) -> Result<(String, bool)> {
        let busy = self.busy.contains(&session.id);
        if store.chat_session_awaiting_input(&session.id, busy)? {
            let text = match delegation::pending_prompt(store, &session.id)? {
                Some(pending) if pending.kind() == "question" => {
                    format!("asks a question, prompt `{}`", pending.id)
                }
                Some(pending) => format!("waits for the user to {}", pending.awaits()),
                None => "waits for the user".to_string(),
            };
            return Ok((text, false));
        }
        let at_work = if self.runs.contains(&session.id) {
            Some("running an experiment")
        } else if busy {
            Some("working")
        } else if self.background.contains(&session.id) {
            Some("waiting on background work or its delegates")
        } else {
            None
        };
        if let Some(text) = at_work {
            return Ok((text.to_string(), true));
        }
        let text = match store.latest_chat_turn(&session.id)? {
            _ if session.archived => "done",
            Some(turn) if turn.state == "failed" => "failed",
            Some(_) => "idle",
            None => "not started",
        };
        Ok((text.to_string(), false))
    }
}

struct Listing<'a> {
    activity: Activity,
    projects: HashMap<String, String>,
    caller: &'a str,
    store: &'a Store,
}

impl Listing<'_> {
    fn line(&self, session: &StoredChatSession, kind: Option<&str>) -> Result<(String, bool)> {
        let (state, working) = self.activity.state(self.store, session)?;
        let title = session
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map_or_else(|| "untitled".to_string(), |title| format!("\"{title}\""));
        let kind = kind.map(|kind| format!(" ({kind})")).unwrap_or_default();
        let project = self
            .projects
            .get(&session.project_id)
            .map_or(session.project_id.as_str(), String::as_str);
        let model = session.model.as_deref().unwrap_or(&session.harness);
        let you = if session.id == self.caller {
            " (you)"
        } else {
            ""
        };
        Ok((
            format!(
                "- `{}` {title}{kind} in {project}, {model}: {state}{you}",
                session.id
            ),
            working,
        ))
    }
}

fn parent(store: &Store, id: &str) -> Result<Option<(String, &'static str)>> {
    if let Some(parent) = store.delegation(id)?.parent {
        return Ok(Some((parent, "delegate")));
    }
    Ok(store
        .get_chat_session(id)?
        .and_then(|session| session.side_parent_session_id)
        .map(|parent| (parent, "side chat")))
}

fn children(store: &Store, id: &str) -> Result<Vec<(String, &'static str)>> {
    let delegates = store.chat_delegates_of(id)?;
    let sides = store
        .side_chats_of(id)?
        .into_iter()
        .filter(|side| !delegates.contains(side))
        .map(|id| (id, "side chat"));
    Ok(delegates
        .iter()
        .map(|id| (id.clone(), "delegate"))
        .chain(sides)
        .collect())
}

pub(super) async fn models(
    state: &AppState,
    requested: Option<&str>,
) -> Result<Vec<model_routes::Model>> {
    let preferences = Store::open()?.ui_state()?;
    let query = HarnessQuery {
        refresh: None,
        retry: None,
        harness: None,
    };
    let mut catalog = harnesses_payload(&state.catalog, &query).await;
    model_routes::filter_agents(&mut catalog, &preferences.hidden_agents, requested)
        .map_err(|error| anyhow!(error))?;
    Ok(model_routes::models(&catalog, &preferences.hidden_models))
}

pub(super) fn optional_text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub(super) fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    optional_text(args, key).ok_or_else(|| anyhow!("`{key}` is required."))
}

pub(super) fn chat_ids(args: &Value) -> Result<Vec<String>> {
    let ids: Vec<String> = args
        .get("chatIds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    if ids.is_empty() {
        bail!("`chatIds` needs at least one chat id.");
    }
    Ok(ids)
}

pub(super) fn chat(store: &Store, id: &str) -> Result<StoredChatSession> {
    store
        .get_chat_session(id)?
        .ok_or_else(|| anyhow!("No chat `{id}` exists."))
}
