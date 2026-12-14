use crate::store::StoreExt;
use axum::http::StatusCode;
use serde_json::{json, Value};

use super::{Agent, Command, Cx, ErrorBody, IntoErrorBody, Message, Method, Role};
use crate::commands::up::agent_tools::{
    self, chat, chat_ids, longest_wait, optional_text, text, WAIT_DEFAULT_SECONDS,
};
use crate::commands::up::AppState;
use crate::error::{anyhow, bail, Result};
use crate::local::chat::{
    delegation, env_request, news, OrxDisplay, OrxKind, OrxSource, PromptAnswer, TurnOverrides,
    ORX_MESSAGE_PREFIX,
};
use crate::local::model_routes;
use crate::store::{Store, StoredChatSession};

pub(crate) struct ToolError(crate::error::Error);

impl From<crate::error::Error> for ToolError {
    fn from(error: crate::error::Error) -> Self {
        Self(error)
    }
}

impl IntoErrorBody for ToolError {
    fn into_error_body(self) -> (StatusCode, ErrorBody) {
        (
            StatusCode::BAD_REQUEST,
            ErrorBody::Message(Message {
                error: self.0.to_string(),
            }),
        )
    }
}

macro_rules! tools {
    ($($command:ident: $name:literal $(| $alias:literal)* for [$($role:ident),*] => $run:path $(, $describe:ident)?;)*) => {
        $(
            pub(crate) struct $command;

            impl Command for $command {
                const NAME: &'static str = concat!("tools.", $name);
                const METHOD: Method = Method::Post;
                const PATH: &'static str = concat!("/api/chat/sessions/{id}/tools/", $name);
                const AGENT: Agent = Agent::Tool {
                    name: $name,
                    roles: &[$(Role::$role),*],
                    aliases: &[$($alias),*],
                };
                type Cx = Cx;
                type Path = String;
                type Input = Value;
                type Output = String;
                type Error = ToolError;

                async fn handle(cx: Cx, id: String, args: Value) -> Result<String, ToolError> {
                    let caller = chat(&Store::open()?, &id)?;
                    Ok($run(cx.app(), &caller, &args).await?)
                }

                $(fn tool(harness: &str, role: Role) -> Value {
                    $describe(harness, role)
                })?
            }
        )*

        commands!($($command),*);
    };
}

tools! {
    Models: "models" for [Chat, Observer, Companion, Member] => models, describe_models;
    Delegate: "delegate" for [Chat, Observer, Companion] => agent_tools::delegate, describe_delegate;
    Subscribe: "subscribe" for [Chat, Observer, Companion, Member] => subscribe, describe_subscribe;
    Unsubscribe: "unsubscribe" for [Chat, Observer, Companion, Member] => unsubscribe, describe_unsubscribe;
    Wait: "wait" for [Chat, Observer, Companion, Member] => agent_tools::wait, describe_wait;
    Status: "status" for [Chat, Observer, Companion, Member] => status, describe_status;
    Read: "read" for [Chat, Observer, Companion, Member] => read, describe_read;
    Chats: "chats" for [Chat, Observer, Companion, Member] => agent_tools::chats, describe_chats;
    Send: "send" for [Chat, Observer, Companion, Member] => send, describe_send;
    Answer: "answer" for [Chat, Observer, Companion, Member] => answer, describe_answer;
    RequestEnv: "request_env" for [Chat, Observer, Companion, Member] => request_env, describe_request_env;
    Cancel: "cancel" for [Chat, Observer, Companion, Member] => cancel, describe_cancel;
    SwarmRead: "swarm_read" for [Observer, Companion, Member] => swarm_read, describe_swarm_read;
    SwarmPost: "swarm_post" for [Member] => swarm_post, describe_swarm_post;
    SwarmReply: "swarm_reply" for [Member] => swarm_reply, describe_swarm_reply;
    SwarmStatus: "swarm_status" for [Member] => swarm_status, describe_swarm_status;
    SwarmWho: "swarm_who" for [Observer, Companion, Member] => swarm_who, describe_swarm_who;
    SwarmSteer: "swarm_steer" for [Companion] => swarm_steer, describe_swarm_steer;
    SwarmSwapModel: "swarm_swap_model" for [Companion] => agent_tools::swarm_swap_model, describe_swarm_swap_model;
    SwarmAsk: "swarm_ask" for [Companion, Member] => swarm_ask, describe_swarm_ask;
    SwarmQuestionDismiss: "swarm_question_dismiss" for [Companion, Member] => swarm_question_dismiss, describe_swarm_question_dismiss;
    SwarmQuestions: "swarm_questions" for [Observer, Companion, Member] => swarm_questions, describe_swarm_questions;
    SwarmTriageQuestion: "swarm_triage_question" for [Companion] => swarm_triage_question, describe_swarm_triage_question;
    SwarmQuestionDedupe: "swarm_question_dedupe" for [Companion, Member] => swarm_question_dedupe, describe_swarm_question_dedupe;
    ProposeSwarm: "propose_swarm" | "swarm_setup" for [Chat, Observer, Companion] => agent_tools::propose_swarm, describe_propose_swarm;
    ProposeInstructions: "propose_instructions" for [] => propose_instructions;
}

fn chat_id_schema() -> Value {
    json!({ "type": "string", "description": "A chat's id, such as `chat_…`." })
}

fn chat_ids_schema() -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": "Chat ids, such as `chat_…`." })
}

fn request_id_schema() -> Value {
    json!({ "type": "string", "description": "Optional key you keep across retries of this call: a retry with the same key returns what the first call did instead of doing it again." })
}

fn describe_models(_: &str, _: Role) -> Value {
    json!({
        "description": "List the versioned models you can delegate to. Each line is a model, the routes that can run it in the order orx prefers, and the effort levels its first route takes.",
        "inputSchema": { "type": "object", "properties": {} },
    })
}

fn describe_delegate(_: &str, _: Role) -> Value {
    let request_id = request_id_schema();
    json!({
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
    })
}

fn describe_subscribe(_: &str, _: Role) -> Value {
    let chat_ids = chat_ids_schema();
    json!({
        "description": "Hear from chats, not only the ones you delegated to: each time one finishes a turn, or a delegate asks a question, it arrives in this chat as a new message, or through `wait`. Returns each chat's state now; news starts from there.",
        "inputSchema": { "type": "object", "properties": { "chatIds": chat_ids }, "required": ["chatIds"] },
    })
}

fn describe_unsubscribe(_: &str, _: Role) -> Value {
    let chat_ids = chat_ids_schema();
    json!({
        "description": "Stop hearing from chats.",
        "inputSchema": { "type": "object", "properties": { "chatIds": chat_ids }, "required": ["chatIds"] },
    })
}

fn describe_wait(harness: &str, _: Role) -> Value {
    let longest = longest_wait(harness);
    let wait_timeout = format!(
        "Default {}, at most {longest}. Chats still working when it expires keep working.",
        WAIT_DEFAULT_SECONDS.min(longest)
    );
    let chat_ids = chat_ids_schema();
    json!({
        "description": "Block until chats you subscribe to have news, and return it: a finished turn's answer, or a question to `answer`. Without `chatIds`, waits on every subscribed chat still working; naming a chat subscribes you to it. News that `wait` returns does not arrive again as a message. When you have nothing else to do, ending your turn works as well: the news arrives as a new message.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "chatIds": chat_ids,
                "until": { "type": "string", "enum": ["any", "all"], "description": "`any` (the default) returns at the first news; `all` waits for an answer from every chat. A question returns at once either way." },
                "timeoutSeconds": { "type": "integer", "description": wait_timeout },
            },
        },
    })
}

fn describe_status(_: &str, _: Role) -> Value {
    let chat_id = chat_id_schema();
    json!({
        "description": "Read whether a chat is working, waiting on a question or an approval, and the answer its latest turn ended with.",
        "inputSchema": { "type": "object", "properties": { "chatId": chat_id }, "required": ["chatId"] },
    })
}

fn describe_read(_: &str, _: Role) -> Value {
    let chat_id = chat_id_schema();
    json!({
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
    })
}

fn describe_chats(_: &str, _: Role) -> Value {
    json!({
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
    })
}

fn describe_send(_: &str, _: Role) -> Value {
    let chat_id = chat_id_schema();
    let request_id = request_id_schema();
    json!({
        "description": "Send a message to any chat, such as one you delegated to, the chat that delegated to you, or a side chat's parent. It runs as that chat's next turn, or joins its running turn when its agent accepts steering. Refs such as `msg_3fa9c1d2` in the message expand to the messages they cite.",
        "inputSchema": {
            "type": "object",
            "properties": { "chatId": chat_id, "message": { "type": "string" }, "clientRequestId": request_id },
            "required": ["chatId", "message"],
        },
    })
}

fn describe_answer(_: &str, _: Role) -> Value {
    let chat_id = chat_id_schema();
    json!({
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
    })
}

fn describe_request_env(harness: &str, _: Role) -> Value {
    let longest = longest_wait(harness);
    json!({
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
    })
}

fn describe_cancel(_: &str, _: Role) -> Value {
    let chat_id = chat_id_schema();
    json!({
        "description": "Stop a chat you delegated to, and every chat it delegated to in turn. Their queued messages stay queued.",
        "inputSchema": { "type": "object", "properties": { "chatId": chat_id }, "required": ["chatId"] },
    })
}

fn describe_propose_swarm(_: &str, _: Role) -> Value {
    json!({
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

fn describe_swarm_read(_: &str, role: Role) -> Value {
    match role {
        Role::Member => json!({
            "description": "Read messages from this swarm's shared board. Omit `after` to read everything since your last `swarm_read`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "after": { "type": "integer", "description": "Read posts with id strictly greater than this. Defaults to your last read post." },
                    "limit": { "type": "integer", "description": "Maximum number of posts to return (1-200, default 40)." }
                }
            }
        }),
        Role::Companion => json!({
            "description": "Read messages from this Research Swarm's shared board. Omit `after` to read everything since your last `swarm_read`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "after": { "type": "integer", "description": "Read posts with id strictly greater than this. Defaults to your last read post." },
                    "limit": { "type": "integer", "description": "Maximum number of posts to return (1-200, default 80)." }
                }
            }
        }),
        _ => json!({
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
    }
}

fn describe_swarm_post(_: &str, _: Role) -> Value {
    json!({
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
    })
}

fn describe_swarm_reply(_: &str, _: Role) -> Value {
    json!({
        "description": "Reply to a specific post on the swarm board by its numeric post id.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "replyTo": { "type": "integer", "description": "The numeric id of the post you are replying to (e.g. 12)." },
                "body": { "type": "string", "description": "Reply body. Include `@handle` if you want to wake a peer." }
            },
            "required": ["replyTo", "body"]
        }
    })
}

fn describe_swarm_status(_: &str, _: Role) -> Value {
    json!({
        "description": "Set your short one-line status on the swarm roster (e.g. 'Running room-tone p0.3 ablation').",
        "inputSchema": {
            "type": "object",
            "properties": {
                "status": { "type": "string", "description": "Short status line (at most 140 characters)." }
            },
            "required": ["status"]
        }
    })
}

fn describe_swarm_who(_: &str, role: Role) -> Value {
    match role {
        Role::Member => json!({
            "description": "List every member in this swarm, whether each is working or idle, their active run count, and their current status line.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        Role::Companion => json!({
            "description": "Show live GPU/run queue counts (running/cap, queued, completed) plus every member's model, busy/idle state, active runs, and status line.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        _ => json!({
            "description": "List every member in this project's Research Swarm, their model, working/idle state, active run count, and current status line.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "swarmId": { "type": "string", "description": "Optional swarm id; defaults to this chat's parent swarm or the project's latest swarm." }
                }
            }
        }),
    }
}

fn describe_swarm_ask(_: &str, role: Role) -> Value {
    match role {
        Role::Member => json!({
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
        _ => json!({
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
    }
}

fn describe_swarm_question_dedupe(_: &str, role: Role) -> Value {
    match role {
        Role::Member => json!({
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
        _ => json!({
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
    }
}

fn describe_swarm_question_dismiss(_: &str, _: Role) -> Value {
    json!({
        "description": "Dismiss an open question you asked (e.g. if it is no longer needed or you resolved it another way).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "questionId": { "type": "string", "description": "Short question id (e.g. `q1`)." },
                "note": { "type": "string", "description": "Optional brief reason for dismissing." }
            },
            "required": ["questionId"]
        }
    })
}

fn describe_swarm_questions(_: &str, role: Role) -> Value {
    match role {
        Role::Member => json!({
            "description": "List open (or all) non-blocking questions in this swarm.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["open", "answered", "dismissed", "all"], "description": "Filter by status (default `open`)." },
                    "audience": { "type": "string", "enum": ["director", "operator"], "description": "Optional audience filter." }
                }
            }
        }),
        Role::Companion => json!({
            "description": "List open (or all) swarm questions, including member questions waiting for Director triage and questions queued for the operator.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["open", "answered", "dismissed", "all"], "description": "Filter by status (default `open`)." },
                    "audience": { "type": "string", "enum": ["director", "operator"], "description": "Optional audience filter." }
                }
            }
        }),
        _ => json!({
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
    }
}

fn describe_swarm_steer(_: &str, _: Role) -> Value {
    json!({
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
    })
}

fn describe_swarm_swap_model(_: &str, _: Role) -> Value {
    json!({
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
    })
}

fn describe_swarm_triage_question(_: &str, _: Role) -> Value {
    json!({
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
    })
}

async fn models(state: &AppState, _caller: &StoredChatSession, _args: &Value) -> Result<String> {
    let models = agent_tools::models(state, None).await?;
    if models.is_empty() {
        bail!("No agent is ready to run a delegate. The user can sign in to one in OpenResearch.");
    }
    Ok(model_routes::listing(&models))
}

async fn subscribe(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn unsubscribe(_state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    let store = Store::open()?;
    let ids = chat_ids(args)?;
    for id in &ids {
        store.unsubscribe_chat(&caller.id, id)?;
    }
    Ok(format!("Unsubscribed from {}.", ids.join(", ")))
}

async fn status(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    let store = Store::open()?;
    let target = chat(&store, text(args, "chatId")?)?;
    let working = state.chat.is_busy(&target.id).await;
    delegation::status(&store, &target, working, &caller.id)
}

async fn read(_state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn send(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn answer(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn request_env(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    let variables = env_request::parse_variables(args)?;
    if let Some(error) = variables
        .iter()
        .find_map(|var| crate::commands::up::env_key_error(&var.name))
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

async fn propose_instructions(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`content` is required."))?;
    state
        .chat
        .propose_instructions(&caller.id, content.to_string())
        .await
}

async fn cancel(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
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

async fn swarm_read(_state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_read(&caller.id, args)
}

async fn swarm_post(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_post(
        &state.chat,
        &state.swarm_coordinator,
        &caller.id,
        args,
    )
}

async fn swarm_reply(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_reply(
        &state.chat,
        &state.swarm_coordinator,
        &caller.id,
        args,
    )
}

async fn swarm_status(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_status(&state.chat, &caller.id, args)
}

async fn swarm_who(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_who(&state.chat, &caller.id, args).await
}

async fn swarm_steer(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_steer(
        &state.chat,
        &state.swarm_coordinator,
        &caller.id,
        args,
    )
}

async fn swarm_ask(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_ask(
        &state.chat,
        &state.swarm_coordinator,
        &caller.id,
        args,
    )
}

async fn swarm_question_dedupe(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_question_dedupe(
        &state.chat,
        &state.swarm_coordinator,
        &caller.id,
        args,
    )
}

async fn swarm_question_dismiss(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_question_dismiss(&state.chat, &caller.id, args)
}

async fn swarm_questions(_state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_questions(&caller.id, args)
}

async fn swarm_triage_question(state: &AppState, caller: &StoredChatSession, args: &Value) -> Result<String> {
    crate::local::swarm::mcp_swarm_triage_question(
        &state.chat,
        &state.swarm_coordinator,
        &caller.id,
        args,
    )
}

