use std::collections::{HashMap, HashSet};

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{harnesses_payload, reject_if_moving, ApiError, ApiResult, AppState, HarnessQuery};
use crate::error::{anyhow, bail, Result};
use crate::local::chat::{
    delegation, env_request, news, OrxDisplay, OrxKind, OrxSource, PromptAnswer, TurnOverrides,
    ORX_MESSAGE_PREFIX,
};
use crate::local::model_routes;
use crate::store::search::SearchRequest;
use crate::store::{Store, StoredChatSession};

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
    State(state): State<AppState>,
    Json(request): Json<AgentToolRequest>,
) -> ApiResult {
    if delegation::agent_token(&request.session_id) != request.token {
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "unknown agent token".into(),
        ));
    }
    let caller = Store::open()?
        .get_chat_session(&request.session_id)?
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "unknown agent token".into()))?;
    match request.method.as_str() {
        "tools/list" => {
            let store = Store::open()?;
            let access = if store.get_swarm_member_by_session(&caller.id)?.is_some() {
                SwarmToolAccess::Member
            } else if store.get_swarm_by_companion_session(&caller.id)?.is_some() {
                SwarmToolAccess::Companion
            } else if caller
                .side_parent_session_id
                .as_deref()
                .and_then(|parent| store.get_swarm_by_session(parent).ok().flatten())
                .is_some()
                || !store.list_project_swarms(&caller.project_id)?.is_empty()
            {
                SwarmToolAccess::Observer
            } else {
                SwarmToolAccess::None
            };
            Ok(Json(
                json!({ "tools": tools_for_session(&caller.harness, access) }),
            ))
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
            let (text, is_error) = match call(&state, &caller, name, &args).await {
                Ok(text) => (text, false),
                Err(error) => (error.to_string(), true),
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

pub(crate) fn tools(harness: &str) -> Value {
    let longest = longest_wait(harness);
    let wait_timeout = format!(
        "Default {}, at most {longest}. Chats still working when it expires keep working.",
        WAIT_DEFAULT_SECONDS.min(longest)
    );
    let chat_id = json!({ "type": "string", "description": "A chat's id, such as `chat_…`." });
    let chat_ids = json!({ "type": "array", "items": { "type": "string" }, "description": "Chat ids, such as `chat_…`." });
    let request_id = json!({ "type": "string", "description": "Optional key you keep across retries of this call: a retry with the same key returns what the first call did instead of doing it again." });
    let mut tools = json!([
        {
            "name": "models",
            "description": "List the versioned models you can delegate to. Each line is a model, the routes that can run it in the order orx prefers, and the effort levels its first route takes.",
            "inputSchema": { "type": "object", "properties": {} },
        },
        {
            "name": "delegate",
            "description": "Start a new chat on another model to do a task. Prefer it to doing an independent piece of your work or a long read of code, logs or runs yourself, and start independent delegates before you `wait` on any. Name a versioned model from `models`; orx picks the route unless you name one. The delegate sees only `task`, so include everything it needs; a message's ref, such as `msg_3fa9c1d2`, in `task` passes that message on word for word, with its attachments. This returns at once and subscribes you to the delegate: its answer arrives in this chat as a new message when it finishes, or sooner through `wait`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "model": { "type": "string", "description": "A versioned model id from `models`, such as `deepseek-v4.1-flash`." },
                    "task": { "type": "string", "description": "The complete, standalone instructions for the delegate." },
                    "route": { "type": "string", "description": "Optional route from `models`, such as `openrouter`. Omit to use orx's order." },
                    "effort": { "type": "string", "description": "Optional effort level from `models`. Omit for the route's default." },
                    "title": { "type": "string", "description": "Optional short name for the delegate's chat." },
                    "worktree": { "type": "string", "enum": ["shared", "own"], "description": "`shared` (the default) works in this chat's worktree. `own` gets a fresh worktree from the project's baseline and stays your delegate; commit first and name the commit in `task` if it should start from your work." },
                    "notify": { "type": "boolean", "description": "Default true. False starts a chat that is not your delegate, which you do not hear from unless you `subscribe`: a side chat of yours, or with `worktree: own` a top-level chat in the user's sidebar. Start a top-level chat only when the user asks for one." },
                    "canDelegate": { "type": "boolean", "description": "Whether the delegate may start delegates of its own. Omit to use the user's setting, which is off unless they turned it on; set it only when the task needs nested delegates." },
                    "clientRequestId": request_id,
                },
                "required": ["model", "task"],
            },
        },
        {
            "name": "subscribe",
            "description": "Hear from chats, not only the ones you delegated to: each time one finishes a turn, or a delegate asks a question, it arrives in this chat as a new message, or through `wait`. Returns each chat's state now; news starts from there.",
            "inputSchema": { "type": "object", "properties": { "chatIds": chat_ids }, "required": ["chatIds"] },
        },
        {
            "name": "unsubscribe",
            "description": "Stop hearing from chats.",
            "inputSchema": { "type": "object", "properties": { "chatIds": chat_ids }, "required": ["chatIds"] },
        },
        {
            "name": "wait",
            "description": "Block until chats you subscribe to have news, and return it: a finished turn's answer, or a question to `answer`. Without `chatIds`, waits on every subscribed chat still working; naming a chat subscribes you to it. News that `wait` returns does not arrive again as a message. When you have nothing else to do, ending your turn works as well: the news arrives as a new message.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chatIds": chat_ids,
                    "until": { "type": "string", "enum": ["any", "all"], "description": "`any` (the default) returns at the first news; `all` waits for an answer from every chat. A question returns at once either way." },
                    "timeoutSeconds": { "type": "integer", "description": wait_timeout },
                },
            },
        },
        {
            "name": "status",
            "description": "Read whether a chat is working, waiting on a question or an approval, and the answer its latest turn ended with.",
            "inputSchema": { "type": "object", "properties": { "chatId": chat_id }, "required": ["chatId"] },
        },
        {
            "name": "read",
            "description": "Read recent conversation messages with their authors, page backward with `before`, or read one message and its tool calls with `ref`. Message refs identify the chat, so chatId is optional with ref or before.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chatId": chat_id,
                    "ref": { "type": "string", "description": "A message ref, such as msg_3fa9c1d2. Returns its visible message parts, tools and attachment paths." },
                    "before": { "type": "string", "description": "Read messages older than this ref on its active branch." },
                    "limit": { "type": "integer", "description": "How many messages, newest last. Default 10, at most 50." }
                },
            },
        },
        {
            "name": "chats",
            "description": "Find chats around this one, one line each: id, title, project, model and what it is doing. Give one of: `view` for the top of the user's sidebar, `query` to search every chat's messages, Done ones included, or `relation` for the chats linked to `of` in the tree of chats that started one another. Walk the tree by passing a listed chat as `of`. `status` and `read` tell more about one chat.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["inbox", "working"], "description": "`inbox`: chats not at work, such as those waiting on the user or finished, newest first. `working`: chats whose agent, delegates or experiments are at work." },
                    "query": { "type": "string", "description": "Words to find in chats' messages, at least one of 3 or more characters." },
                    "relation": { "type": "string", "enum": ["parent", "children", "siblings", "tree"], "description": "`parent`: the chat that started `of`. `children`: the chats `of` started. `siblings`: the other chats its parent started. `tree`: every chat descended from the chat the user started, indented." },
                    "of": { "type": "string", "description": "The chat `relation` starts from, such as `chat_…`. Default this chat." },
                    "limit": { "type": "integer", "description": "How many chats. Default 20, at most 50." },
                },
            },
        },
        {
            "name": "send",
            "description": "Send a message to any chat, such as one you delegated to, the chat that delegated to you, or a side chat's parent. It runs as that chat's next turn, or joins its running turn when its agent accepts steering. Refs such as `msg_3fa9c1d2` in the message expand to the messages they cite.",
            "inputSchema": {
                "type": "object",
                "properties": { "chatId": chat_id, "message": { "type": "string" }, "clientRequestId": request_id },
                "required": ["chatId", "message"],
            },
        },
        {
            "name": "answer",
            "description": "Answer a question a delegate chat asked: choose among its option labels, write an answer, or both.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chatId": chat_id,
                    "promptId": { "type": "string", "description": "The question's prompt id, from its news or `status`." },
                    "choices": { "type": "array", "items": { "type": "string" }, "description": "Option labels, exactly as given." },
                    "text": { "type": "string", "description": "A written answer, or a note beside the choices." },
                },
                "required": ["chatId", "promptId"],
            },
        },
        {
            "name": "request_env",
            "description": format!("Ask the user to set environment variables, such as an API key or a setting your code reads. The user types the values on a card in this chat and chooses where to save them for your shell, your runs and later chats. The tool result omits secret values. Waits until the user answers, at most {} minutes. Use this instead of asking for a key in chat or reading one from a file.", longest / 60),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reason": { "type": "string", "description": "Why you need them, in a sentence the user reads on the card." },
                    "variables": {
                        "type": "array",
                        "maxItems": env_request::MAX_VARIABLES,
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string", "description": "The variable's name, such as `WANDB_API_KEY`." },
                                "description": { "type": "string", "description": "What it is and where the user finds it, such as \"From wandb.ai/authorize\". Saved with the variable." },
                                "secret": { "type": "boolean", "description": "Default true. False for a setting that is not sensitive, such as a project name: the user sees it as typed and you are told its value." },
                                "pattern": { "type": "string", "description": "Optional regex the value should match, such as `^[0-9a-f]{40}$`. A value that does not match only gets a warning." },
                                "example": { "type": "string", "description": "Optional placeholder showing the value's form, never a real value." },
                            },
                            "required": ["name"],
                        },
                    },
                },
                "required": ["variables"],
            },
        },
        {
            "name": "cancel",
            "description": "Stop a chat you delegated to, and every chat it delegated to in turn. Their queued messages stay queued.",
            "inputSchema": { "type": "object", "properties": { "chatId": chat_id }, "required": ["chatId"] },
        },
    ]);
    tools
        .as_array_mut()
        .unwrap()
        .extend(crate::gigalean::TOOLS.iter().cloned());
    tools
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SwarmToolAccess {
    None,
    Observer,
    Companion,
    Member,
}

fn propose_swarm_tool() -> Value {
    json!({
        "name": "propose_swarm",
        "description": "Create or edit the Research Swarm proposal card docked above the composer. Calling `propose_swarm` while a proposal card is already open in this chat EDITS AND REPLACES THAT SAME CARD IN PLACE — it never creates a second card. You can set or edit EVERY field on the card: `title`, `goal`, `kickoffNotes`, `agents` (full roster with versioned model, count, effort, optional route, and short role), `computeBackend`, `maxConcurrentRuns`, `timeLimitMinutes` (null for no limit), `spendLimitUsd` and `computeSpendLimitUsd` (null for no limit), `autoPostRuns`, and `assignReviewers`. When editing an open card, any omitted field keeps its current value; pass the complete `agents` array whenever changing the roster. Call `models` first to inspect ready models, and omit `route` unless needed so native subscriptions win over aggregators like OpenRouter.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "Short title for the swarm (e.g. 'WER Robustness Swarm')." },
                "goal": { "type": "string", "description": "Clear research goal, primary metric, baseline, and guardrails for every swarm member. Required on the first call; optional when editing an open card." },
                "kickoffNotes": { "type": ["string", "null"], "description": "Extra coordinator instructions for every member (baseline commit, evaluation protocol, disjoint starting lanes, known dead ends). Pass null to clear." },
                "agents": {
                    "type": "array",
                    "description": "Full agent roster for the swarm. Call `models` first and pick only ready models; mix multiple labs when available.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "model": { "type": "string", "description": "A versioned model id from `models` (e.g. `claude-opus-5.5`, `gpt-6.2-sol`, `claude-haiku-5.5`)." },
                            "count": { "type": "integer", "minimum": 1, "maximum": 12, "description": "How many agents to run on this model (1-12, default 1)." },
                            "effort": { "type": "string", "description": "Optional reasoning/effort level from `models` (e.g. `high`, `max`). Omit for swarm default (`max` for Haiku/Luna, `high` otherwise)." },
                            "route": { "type": "string", "description": "Optional route from `models`. Omit to let OpenResearch prefer native subscriptions over OpenRouter/aggregators." },
                            "role": { "type": "string", "description": "Short rationale shown beside this model on the card, e.g. 'Tends to be good at deep execution & ablations'." }
                        },
                        "required": ["model"]
                    }
                },
                "computeBackend": {
                    "type": ["string", "null"],
                    "description": "Compute backend id: `local`, `k8s`, `ssh`, `modal`, `slurm`, `hf`, or `openresearch` (or `*_job`). Omit to use the project default on a new card or keep the current backend when editing."
                },
                "maxConcurrentRuns": { "type": ["integer", "null"], "minimum": 1, "maximum": 64, "description": "Max concurrent experiment runs across the swarm (e.g. GPU slot count like 4 or 8). Pass null to clear." },
                "timeLimitMinutes": { "type": ["number", "null"], "description": "Time limit in minutes (e.g. 120 for 2 hours). Pass null or 0 for no time limit." },
                "spendLimitUsd": { "type": ["number", "null"], "description": "Agent spend limit in USD (e.g. 25), counting what agents spend on tokens; agents signed in with a subscription cost nothing here. Pass null or 0 for no limit." },
                "computeSpendLimitUsd": { "type": ["number", "null"], "description": "Compute spend limit in USD (e.g. 25) for metered backends (`modal`, `hf`, `openresearch`); runs on `local`, `k8s`, `ssh` and `slurm` cost nothing here. Pass null or 0 for no limit." },
                "autoPostRuns": { "type": "boolean", "description": "Default true. Automatically post experiment launch and completion cards to the board." },
                "assignReviewers": { "type": "boolean", "description": "Default true. Automatically assign a peer (preferring cross-lab) to review each finished run." }
            }
        }
    })
}

fn tools_for_session(harness: &str, access: SwarmToolAccess) -> Value {
    let mut list = tools(harness).as_array().cloned().unwrap_or_default();
    match access {
        SwarmToolAccess::Member => {
            list.retain(|tool| tool.get("name").and_then(Value::as_str) != Some("delegate"));
            list.extend([
                json!({
                    "name": "swarm_read",
                    "description": "Read messages from this swarm's shared board. Omit `after` to read everything since your last `swarm_read`.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "after": { "type": "integer", "description": "Read posts with id strictly greater than this. Defaults to your last read post." },
                            "limit": { "type": "integer", "description": "Maximum number of posts to return (1-200, default 40)." }
                        }
                    }
                }),
                json!({
                    "name": "swarm_post",
                    "description": "Post a concise update to the swarm board. Use `@handle` (or `@all`) to mention and wake peers, and `@operator` to ping the human running the swarm. Optionally set `signal` on top-level breakthroughs or infra blockers to notify the Director.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "body": { "type": "string", "description": "Message body (keep updates concise, 2-5 lines, citing exact experiment/run IDs and metrics)." },
                            "signal": {
                                "type": "string",
                                "enum": ["breakthrough", "blocker", "director"],
                                "description": "Optional escalation tag: `breakthrough` for a verified major discovery or new best result (wakes Director after 1m so peer reactions land first), `blocker` for an infra outage or user decision blocking progress (wakes Director right away), `director` for a non-urgent note queued for the next check-in."
                            }
                        },
                        "required": ["body"]
                    }
                }),
                json!({
                    "name": "swarm_reply",
                    "description": "Reply to a specific post on the swarm board by its numeric post id.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "replyTo": { "type": "integer", "description": "The numeric id of the post you are replying to (e.g. 12)." },
                            "body": { "type": "string", "description": "Reply body. Include `@handle` if you want to wake a peer." }
                        },
                        "required": ["replyTo", "body"]
                    }
                }),
                json!({
                    "name": "swarm_status",
                    "description": "Set your short one-line status on the swarm roster (e.g. 'Running room-tone p0.3 ablation').",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "status": { "type": "string", "description": "Short status line (at most 140 characters)." }
                        },
                        "required": ["status"]
                    }
                }),
                json!({
                    "name": "swarm_who",
                    "description": "List every member in this swarm, whether each is working or idle, their active run count, and their current status line.",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "swarm_ask",
                    "description": "Ask a NON-BLOCKING question routed to the Swarm Director for triage (the Director will answer it directly or escalate it to the operator's queue above the composer). Returns immediately so you keep working at full capacity. If a similar open question already exists, the response names it so you can call `swarm_question_dedupe` to subscribe instead of duplicating.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string", "description": "Short 1-line summary of the question (e.g. 'OK to run local 8-bit MLX eval?')." },
                            "question": { "type": "string", "description": "Full question with concise context, metrics, or commit/run refs." },
                            "options": {
                                "type": "array",
                                "description": "Optional multiple-choice options the responder can pick from.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": { "type": "string", "description": "Short option label." },
                                        "description": { "type": "string", "description": "Optional brief explanation of this choice." }
                                    },
                                    "required": ["label"]
                                }
                            },
                            "multiSelect": { "type": "boolean", "description": "Allow picking more than one option (default false)." },
                            "fallback": { "type": "string", "description": "What productive work you will continue doing right now while waiting for an answer." }
                        },
                        "required": ["question"]
                    }
                }),
                json!({
                    "name": "swarm_question_dedupe",
                    "description": "Close your newly posted duplicate question and subscribe to an existing open question so you are automatically woken when it is answered.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "duplicateId": { "type": "string", "description": "The question id you just created that duplicates an existing one." },
                            "existingId": { "type": "string", "description": "The existing question id to merge into and subscribe to." }
                        },
                        "required": ["duplicateId", "existingId"]
                    }
                }),
                json!({
                    "name": "swarm_question_dismiss",
                    "description": "Dismiss an open question you asked (e.g. if it is no longer needed or you resolved it another way).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "questionId": { "type": "string", "description": "Short question id (e.g. `q1`)." },
                            "note": { "type": "string", "description": "Optional brief reason for dismissing." }
                        },
                        "required": ["questionId"]
                    }
                }),
                json!({
                    "name": "swarm_questions",
                    "description": "List open (or all) non-blocking questions in this swarm.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "status": { "type": "string", "enum": ["open", "answered", "dismissed", "all"], "description": "Filter by status (default `open`)." },
                            "audience": { "type": "string", "enum": ["director", "operator"], "description": "Optional audience filter." }
                        }
                    }
                }),
            ]);
        }
        SwarmToolAccess::Companion => {
            list.extend([
                json!({
                    "name": "swarm_read",
                    "description": "Read messages from this Research Swarm's shared board. Omit `after` to read everything since your last `swarm_read`.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "after": { "type": "integer", "description": "Read posts with id strictly greater than this. Defaults to your last read post." },
                            "limit": { "type": "integer", "description": "Maximum number of posts to return (1-200, default 80)." }
                        }
                    }
                }),
                json!({
                    "name": "swarm_who",
                    "description": "Show live GPU/run queue counts (running/cap, queued, completed) plus every member's model, busy/idle state, active runs, and status line.",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "swarm_steer",
                    "description": "Post a highlighted [STEER] directive onto the swarm board. You have standing authority to execute tactical steers immediately without asking the user first: use `notifyAll: false` with specific `@handles` to unbench idle agents, pair strike teams, or fix a lane without interrupting busy peers, and `notifyAll: true` for whole-swarm phase pivots, promoting a new verified base commit, closing exhausted lanes, or fixing shared gates/thresholds. Automatically schedules a 10m follow-up check-in.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "body": { "type": "string", "description": "Concise, actionable steering directive citing exact commits, run IDs, thresholds, and `@handle` assignments." },
                            "reason": { "type": "string", "description": "Optional short 1-line summary shown on the steer card header (e.g. 'Unbenching @blip+@whir on >30s clips; lowering soup gate to <=124')." },
                            "notifyAll": { "type": "boolean", "description": "Default true for whole-swarm phase pivots/base-commit updates; set false to wake only the `@handles` named in `body` without interrupting busy peers." }
                        },
                        "required": ["body"]
                    }
                }),
                json!({
                    "name": "swarm_swap_model",
                    "description": format!("Move an agent whose provider stopped working to a model on another of this swarm's providers, or move it back once orx posts that its provider works again. Only works when the user allowed model swaps at swarm start. {}", crate::local::swarm::SWAP_RULES),
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "member": { "type": "string", "description": "The agent's @handle." },
                            "model": { "type": "string", "description": "A model id from `models`, on one of this swarm's providers." },
                            "route": { "type": "string", "description": "Optional route name from `models`, when the model has several." },
                            "effort": { "type": "string", "description": "Optional effort level the route takes; defaults to the swarm's default for the model." },
                            "reason": { "type": "string", "description": "One line the board shows with the move." }
                        },
                        "required": ["member", "model", "reason"]
                    }
                }),
                json!({
                    "name": "swarm_ask",
                    "description": "Queue a non-blocking question directly for the operator in the Questions chip above the composer (instead of burying questions in chat prose). Returns immediately.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string", "description": "Short 1-line header for the question." },
                            "question": { "type": "string", "description": "Clear, concise question for the operator." },
                            "options": {
                                "type": "array",
                                "description": "Recommended structured options for quick operator selection.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": { "type": "string", "description": "Short option label." },
                                        "description": { "type": "string", "description": "Optional brief explanation." }
                                    },
                                    "required": ["label"]
                                }
                            },
                            "multiSelect": { "type": "boolean", "description": "Allow picking multiple options (default false)." },
                            "fallback": { "type": "string", "description": "What the swarm will continue doing while awaiting the operator's answer." }
                        },
                        "required": ["question"]
                    }
                }),
                json!({
                    "name": "swarm_question_dismiss",
                    "description": "Dismiss an open question you asked (e.g. if it is no longer needed or you resolved it another way).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "questionId": { "type": "string", "description": "Short question id (e.g. `q1`)." },
                            "note": { "type": "string", "description": "Optional brief reason for dismissing." }
                        },
                        "required": ["questionId"]
                    }
                }),
                json!({
                    "name": "swarm_questions",
                    "description": "List open (or all) swarm questions, including member questions waiting for Director triage and questions queued for the operator.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "status": { "type": "string", "enum": ["open", "answered", "dismissed", "all"], "description": "Filter by status (default `open`)." },
                            "audience": { "type": "string", "enum": ["director", "operator"], "description": "Optional audience filter." }
                        }
                    }
                }),
                json!({
                    "name": "swarm_triage_question",
                    "description": "Triage a member question routed to the Director: `answer` it directly (waking the asker and any subscribers), `escalate` it to the operator's question queue above the composer (with an optional `directorNote` and refined `options`), or `dismiss` it if obsolete.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "questionId": { "type": "string", "description": "Short question id (e.g. `q1`)." },
                            "action": { "type": "string", "enum": ["answer", "escalate", "dismiss"], "description": "Triage decision." },
                            "answers": { "type": "array", "items": { "type": "string" }, "description": "For `answer`: selected option label(s)." },
                            "note": { "type": "string", "description": "For `answer` or `dismiss`: your answer text or dismissal reason." },
                            "directorNote": { "type": "string", "description": "For `escalate`: brief recommendation or why this needs the operator." },
                            "options": {
                                "type": "array",
                                "description": "For `escalate`: optional refined multiple-choice options to show the operator.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": { "type": "string" },
                                        "description": { "type": "string" }
                                    },
                                    "required": ["label"]
                                }
                            },
                            "multiSelect": { "type": "boolean", "description": "For `escalate`: whether the operator may select multiple options." }
                        },
                        "required": ["questionId", "action"]
                    }
                }),
                json!({
                    "name": "swarm_question_dedupe",
                    "description": "Merge a duplicate open question into an existing question and subscribe the duplicate's asker to the existing question's answer.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "duplicateId": { "type": "string" },
                            "existingId": { "type": "string" }
                        },
                        "required": ["duplicateId", "existingId"]
                    }
                }),
                propose_swarm_tool(),
            ]);
        }
        SwarmToolAccess::Observer => {
            list.extend([
                json!({
                    "name": "swarm_read",
                    "description": "Read the shared board of this project's Research Swarm (claims, run results, peer reviews, frontier metrics). Call this first when asked how the swarm is going instead of inspecting individual runs one by one.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "swarmId": { "type": "string", "description": "Optional swarm id; defaults to this chat's parent swarm or the project's latest swarm." },
                            "after": { "type": "integer", "description": "Read posts with id strictly greater than this. Omit to read the most recent posts." },
                            "limit": { "type": "integer", "description": "Maximum number of posts to return (1-200, default 60)." }
                        }
                    }
                }),
                json!({
                    "name": "swarm_who",
                    "description": "List every member in this project's Research Swarm, their model, working/idle state, active run count, and current status line.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "swarmId": { "type": "string", "description": "Optional swarm id; defaults to this chat's parent swarm or the project's latest swarm." }
                        }
                    }
                }),
                json!({
                    "name": "swarm_questions",
                    "description": "List open (or all) questions in this project's Research Swarm.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "swarmId": { "type": "string" },
                            "status": { "type": "string", "enum": ["open", "answered", "dismissed", "all"] },
                            "audience": { "type": "string", "enum": ["director", "operator"] }
                        }
                    }
                }),
                propose_swarm_tool(),
            ]);
        }
        SwarmToolAccess::None => {
            list.push(propose_swarm_tool());
        }
    }
    Value::Array(list)
}

const WAIT_DEFAULT_SECONDS: u64 = 600;

/// The longest `wait` under `harness`. Antigravity ends every MCP call after three minutes and
/// takes no longer timeout.
fn longest_wait(harness: &str) -> u64 {
    if harness == "antigravity" {
        170
    } else {
        delegation::WAIT_MAX_SECONDS
    }
}

async fn call(
    state: &AppState,
    caller: &StoredChatSession,
    name: &str,
    args: &Value,
) -> Result<String> {
    match name {
        name if name.starts_with("gigalean_") => {
            let disabled = crate::local::disabled_lit_sources(
                &Store::open()?,
                Some(&caller.id),
                Some(&caller.project_id),
            )?;
            crate::commands::paper::ensure_source_enabled(crate::LitSource::Gigalean, &disabled)?;
            crate::gigalean::call(name, args).await
        }
        "models" => {
            let models = models(state, None).await?;
            if models.is_empty() {
                bail!("No agent is ready to run a delegate. The user can sign in to one in OpenResearch.");
            }
            Ok(model_routes::listing(&models))
        }
        "delegate" => delegate(state, caller, args).await,
        "subscribe" => {
            let mut lines = Vec::new();
            for id in chat_ids(args)? {
                let store = Store::open()?;
                let target = chat(&store, &id)?;
                if target.id == caller.id {
                    bail!("A chat cannot subscribe to itself.");
                }
                let told = store
                    .latest_chat_turn(&target.id)?
                    .filter(|turn| {
                        matches!(turn.state.as_str(), "completed" | "failed" | "interrupted")
                    })
                    .map(|turn| turn.id);
                store.subscribe_chat(&caller.id, &target.id, told.as_deref())?;
                let working = state.chat.is_busy(&target.id).await;
                lines.push(delegation::status(&store, &target, working, &caller.id)?);
            }
            Ok(format!("Subscribed.\n\n{}", lines.join("\n\n---\n\n")))
        }
        "unsubscribe" => {
            let store = Store::open()?;
            let ids = chat_ids(args)?;
            for id in &ids {
                store.unsubscribe_chat(&caller.id, id)?;
            }
            Ok(format!("Unsubscribed from {}.", ids.join(", ")))
        }
        "wait" => wait(state, caller, args).await,
        "chats" => chats(state, caller, args).await,
        "status" => {
            let store = Store::open()?;
            let target = chat(&store, text(args, "chatId")?)?;
            let working = state.chat.is_busy(&target.id).await;
            delegation::status(&store, &target, working, &caller.id)
        }
        "read" => {
            let store = Store::open()?;
            let reference = optional_text(args, "ref");
            let before = optional_text(args, "before");
            if reference.is_some() && before.is_some() {
                bail!("Use either `ref` or `before`.");
            }
            let cited = reference
                .or(before)
                .map(|cited| {
                    delegation::cited_message(&store, cited)?
                        .ok_or_else(|| anyhow!("Message ref `{cited}` is missing or ambiguous."))
                })
                .transpose()?;
            if let Some(message) = &cited {
                if optional_text(args, "chatId").is_some_and(|id| id != message.session_id) {
                    bail!("The message belongs to a different chat.");
                }
                if reference.is_some() {
                    return delegation::read_message(message);
                }
            }
            let id = cited
                .as_ref()
                .map(|message| message.session_id.as_str())
                .or(optional_text(args, "chatId"))
                .unwrap_or(&caller.id);
            let target = chat(&store, id)?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .clamp(1, 50);
            delegation::transcript(
                &store,
                &target.id,
                limit as usize,
                cited.as_ref().map(|message| message.id.as_str()),
            )
        }
        "send" => {
            let store = Store::open()?;
            let target = chat(&store, text(args, "chatId")?)?;
            let written = text(args, "message")?;
            let message = format!(
                "{ORX_MESSAGE_PREFIX}Message from chat `{}`:\n\n{}",
                caller.id,
                delegation::expand_refs(&store, written)?
            );
            let shown = OrxDisplay {
                text: written.to_string(),
                source: OrxSource {
                    kind: OrxKind::Message,
                    from: Some(caller.id.clone()),
                    status: None,
                    post_ids: Vec::new(),
                },
            };
            let client_turn_id = optional_text(args, "clientRequestId")
                .map(|key| format!("ct_send_{}", delegation::request_key(&caller.id, key)));
            let sent = state
                .chat
                .steer_message(
                    &target.id,
                    message,
                    TurnOverrides::default(),
                    Vec::new(),
                    Vec::new(),
                    client_turn_id,
                    Some(shown),
                )
                .await?;
            Ok(match sent {
                None => format!("Sent into chat `{}`'s running turn.", target.id),
                Some(result)
                    if result.queued
                        && !crate::local::harness::supports_steering(&target.harness) =>
                {
                    format!(
                        "Queued for chat `{}`'s next turn: its agent takes no messages mid-turn.",
                        target.id
                    )
                }
                Some(result) if result.queued => {
                    format!("Queued for chat `{}`'s next turn.", target.id)
                }
                Some(_) => format!("Chat `{}` started a turn with your message.", target.id),
            })
        }
        "answer" => {
            let store = Store::open()?;
            let target = chat(&store, text(args, "chatId")?)?;
            let prompt_id = text(args, "promptId")?;
            let pending = delegation::pending_prompt(&store, &target.id)?
                .filter(|pending| pending.id == prompt_id)
                .ok_or_else(|| anyhow!("Chat `{}` has no open question `{prompt_id}`; call `status` for its current one.", target.id))?;
            match pending.kind() {
                "question" if delegation::asks_agents(&store, &target.id, &pending)? => {}
                "question" => bail!(
                    "Chat `{}` is not a delegate, so only the user answers its questions.",
                    target.id
                ),
                "env" => bail!(
                    "Only the user can set the variables chat `{}` asks for.",
                    target.id
                ),
                _ => bail!("Only the user can approve a step; `answer` answers questions."),
            }
            let choices: Vec<String> = args
                .get("choices")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            if let Some(unknown) = choices.iter().find(|choice| {
                !pending
                    .prompt
                    .options
                    .iter()
                    .any(|option| &option.label == *choice)
            }) {
                bail!("`{unknown}` is not one of the question's options.");
            }
            let note = optional_text(args, "text").map(str::to_string);
            if choices.is_empty() && note.is_none() {
                bail!("Give `choices`, `text`, or both.");
            }
            state
                .chat
                .respond(PromptAnswer {
                    session_id: target.id.clone(),
                    prompt_id: prompt_id.to_string(),
                    approve: true,
                    resume_mode: None,
                    answers: choices,
                    note,
                    annotations: Vec::new(),
                    from: Some(caller.id.clone()),
                    env: Vec::new(),
                })
                .await?;
            Ok(format!("Answered chat `{}`; it continues.", target.id))
        }
        "request_env" => {
            let variables = env_request::parse_variables(args)?;
            if let Some(error) = variables
                .iter()
                .find_map(|var| super::env_key_error(&var.name))
            {
                bail!("{error}");
            }
            state
                .chat
                .request_env(
                    &caller.id,
                    optional_text(args, "reason").map(str::to_string),
                    variables,
                    std::time::Duration::from_secs(longest_wait(&caller.harness)),
                )
                .await
        }
        "propose_instructions" => {
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("`content` is required."))?;
            state
                .chat
                .propose_instructions(&caller.id, content.to_string())
                .await
        }
        "cancel" => {
            let store = Store::open()?;
            let target = chat(&store, text(args, "chatId")?)?;
            if store.delegation(&target.id)?.parent.as_deref() != Some(caller.id.as_str()) {
                bail!(
                    "Only the chat that delegated to `{}` can stop it.",
                    target.id
                );
            }
            let mut stopped = Vec::new();
            if state.chat.interrupt_and_hold(&target.id).await? {
                stopped.push(target.id.clone());
                news::mark_told(&store, &caller.id, &target.id)?;
            }
            stopped.extend(state.chat.stop_delegates(&target.id).await?);
            Ok(if stopped.is_empty() {
                format!("Chat `{}` and its delegates were not running.", target.id)
            } else {
                format!(
                    "Stopped {}.",
                    stopped
                        .iter()
                        .map(|id| format!("`{id}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
        }
        "swarm_read" => crate::local::swarm::mcp_swarm_read(&caller.id, args),
        "swarm_post" => crate::local::swarm::mcp_swarm_post(
            &state.chat,
            &state.swarm_coordinator,
            &caller.id,
            args,
        ),
        "swarm_reply" => crate::local::swarm::mcp_swarm_reply(
            &state.chat,
            &state.swarm_coordinator,
            &caller.id,
            args,
        ),
        "swarm_status" => crate::local::swarm::mcp_swarm_status(&state.chat, &caller.id, args),
        "swarm_who" => crate::local::swarm::mcp_swarm_who(&state.chat, &caller.id, args).await,
        "swarm_steer" => crate::local::swarm::mcp_swarm_steer(
            &state.chat,
            &state.swarm_coordinator,
            &caller.id,
            args,
        ),
        "swarm_swap_model" => swarm_swap_model(state, caller, args).await,
        "swarm_ask" => crate::local::swarm::mcp_swarm_ask(
            &state.chat,
            &state.swarm_coordinator,
            &caller.id,
            args,
        ),
        "swarm_question_dedupe" => crate::local::swarm::mcp_swarm_question_dedupe(
            &state.chat,
            &state.swarm_coordinator,
            &caller.id,
            args,
        ),
        "swarm_question_dismiss" => {
            crate::local::swarm::mcp_swarm_question_dismiss(&state.chat, &caller.id, args)
        }
        "swarm_questions" => crate::local::swarm::mcp_swarm_questions(&caller.id, args),
        "swarm_triage_question" => crate::local::swarm::mcp_swarm_triage_question(
            &state.chat,
            &state.swarm_coordinator,
            &caller.id,
            args,
        ),
        "propose_swarm" | "swarm_setup" => propose_swarm(state, caller, args).await,
        other => bail!("Unknown tool `{other}`."),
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

async fn swarm_swap_model(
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

async fn propose_swarm(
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

async fn delegate(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn wait(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn chats(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn models(state: &AppState, requested: Option<&str>) -> Result<Vec<model_routes::Model>> {
    let preferences = Store::open()?.ui_state()?;
    let query = HarnessQuery {
        refresh: None,
        retry: None,
        harness: None,
    };
    let mut catalog = harnesses_payload(state, &query).await;
    model_routes::filter_agents(&mut catalog, &preferences.hidden_agents, requested)
        .map_err(|error| anyhow!(error))?;
    Ok(model_routes::models(&catalog, &preferences.hidden_models))
}

fn optional_text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    optional_text(args, key).ok_or_else(|| anyhow!("`{key}` is required."))
}

fn chat_ids(args: &Value) -> Result<Vec<String>> {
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

fn chat(store: &Store, id: &str) -> Result<StoredChatSession> {
    store
        .get_chat_session(id)?
        .ok_or_else(|| anyhow!("No chat `{id}` exists."))
}
