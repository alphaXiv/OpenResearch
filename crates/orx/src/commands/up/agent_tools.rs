use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::command::{self, Cx, SwarmToolAccess};
use super::{ApiError, ApiResult, Server};
use chats::commands::tools::{access, longest_wait, WAIT_DEFAULT_SECONDS};
use store::Store;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentToolRequest {
    session_id: String,
    token: String,
    method: String,
    #[serde(default)]
    params: Value,
}

pub(super) async fn agent_tools(
    State(state): State<Server>,
    Json(request): Json<AgentToolRequest>,
) -> ApiResult {
    if state.agent_env.agent_token(&request.session_id) != request.token {
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "unknown agent token".into(),
        ));
    }
    let caller = crate::OWNERS
        .chats
        .get_chat_session(&Store::open()?, &request.session_id)?
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "unknown agent token".into()))?;
    match request.method.as_str() {
        "tools/list" => {
            let access = access(&caller)?;
            Ok(Json(json!({ "tools": tools_for(&caller.harness, access) })))
        }
        "tools/call" => {
            let name = request
                .params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let args = match request.params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(args) => args.clone(),
            };
            state.lifecycle.reject_if_moving()?;
            let answer = if name.starts_with("gigalean_") {
                let disabled = chats::disabled_lit_sources(
                    &Store::open()?,
                    Some(&caller.id),
                    Some(&caller.project_id),
                )?;
                match crate::commands::paper::ensure_source_enabled(
                    crate::LitSource::Gigalean,
                    &disabled,
                ) {
                    Ok(()) => crate::gigalean::call(&name, &args)
                        .await
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                }
            } else {
                let access = access(&caller)?;
                let cx = Cx::for_agent(state, caller);
                command::call_tool(cx, &name, access, args)
                    .await
                    .unwrap_or_else(|| Err(format!("Unknown tool `{name}`.")))
            };
            let (text, is_error) = match answer {
                Ok(text) => (text, false),
                Err(error) => (error, true),
            };
            Ok(Json(json!({
                "content": [{ "type": "text", "text": text }],
                "isError": is_error,
            })))
        }
        other => Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("unknown method {other}"),
        )),
    }
}

pub(crate) fn tools(harness: &agents::Harness) -> Value {
    tools_for(harness, SwarmToolAccess::None)
}

fn tools_for(harness: &agents::Harness, access: SwarmToolAccess) -> Value {
    let longest = longest_wait(harness);
    let mut list = command::tools(access);
    for tool in &mut list {
        match tool["name"].as_str() {
            Some("wait") => {
                tool["inputSchema"]["properties"]["timeoutSeconds"]["description"] = format!(
                    "Default {}, at most {longest}. Chats still working when it expires keep working.",
                    WAIT_DEFAULT_SECONDS.min(longest)
                )
                .into();
            }
            Some("request_env") => {
                tool["description"] = format!("Ask the user to set environment variables, such as an API key or a setting your code reads. The user types the values on a card in this chat and chooses where to save them for your shell, your runs and later chats. The tool result omits secret values. Waits until the user answers, at most {} minutes. Use this instead of asking for a key in chat or reading one from a file.", longest / 60).into();
            }
            _ => {}
        }
    }
    list.extend(crate::gigalean::TOOLS.iter().cloned());
    Value::Array(list)
}
