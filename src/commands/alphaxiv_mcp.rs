#![expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]

use std::sync::OnceLock;
use std::time::Duration;

use futures::TryStreamExt;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::error::{anyhow, Result};

pub const RESEARCH_TOOLS: &[&str] = &[
    "answer_pdf_queries",
    "get_paper_content",
    "read_files_from_github_repository",
    "discover_papers",
    "find_researchers",
    "get_researcher",
    "get_researcher_papers",
    "resolve_researchers",
    "get_hot_feed",
];
pub const LIBRARY_READ_TOOLS: &[&str] =
    &["list_library", "list_annotated_papers", "get_paper_notes"];
/// Change the user's library, so agents ask first where they take a per-tool rule. Antigravity and
/// ACP agents take none and `codex exec` cannot prompt, so there the agent's own policy decides.
pub const WRITE_TOOLS: &[&str] = &["save_papers_to_folder", "create_folder"];
const SIGNED_OUT: &str = "alphaXiv is signed out on the computer running this chat, so library tools are unavailable. Research tools still work.";
const FORWARDED_LAPSED: &str = "The alphaXiv sign-in the user's laptop shared with the computer running this chat has expired, so library tools are unavailable until the user reconnects to this computer from OpenResearch on their laptop. Research tools still work.";
pub(crate) const INSTRUCTIONS: &str = "alphaXiv tools research papers and researchers. Library tools read the user's saved folders, notes and highlights and need alphaXiv sign-in on the computer running this chat, or on the laptop connected to it. Save papers or create folders only when requested. Want to read, Reading and Completed are folders, not exclusive states. Link papers as https://www.alphaxiv.org/abs/<arXiv id>.";

/// Under the agents' 300 s tool-call timeouts, so this error reaches the agent first.
const CALL_TIMEOUT: Duration = Duration::from_secs(240);
/// Under Codex's 10 s default MCP startup timeout.
const LIST_TIMEOUT: Duration = Duration::from_secs(8);

pub async fn run() -> Result<()> {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(message) = receiver.recv().await {
            let line = format!("{message}\n");
            stdout.write_all(line.as_bytes()).await?;
            stdout.flush().await?;
        }
        Ok::<_, std::io::Error>(())
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message.get("id").is_none() {
            continue;
        }
        let sender = sender.clone();
        tokio::spawn(async move {
            let reply = handle(message.clone()).await;
            let list_stale = message["method"] == "tools/list" && !listing_is_complete(&reply);
            let _ = sender.send(reply);
            if !list_stale {
                return;
            }
            // Agents keep their first tool list; ask them to list again once alphaXiv
            // answers, or a lapsed sign-in is renewed.
            let sender = sender.downgrade();
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if listing_is_complete(&handle(message.clone()).await) {
                    if let Some(sender) = sender.upgrade() {
                        let _ = sender.send(
                            json!({"jsonrpc":"2.0", "method":"notifications/tools/list_changed"}),
                        );
                    }
                    return;
                }
            }
        });
    }
    drop(sender);
    writer.await??;
    Ok(())
}

/// A listing that matches this computer's sign-in: errors and the research-only
/// fallback for a lapsed grant are not.
fn listing_is_complete(reply: &Value) -> bool {
    let Some(tools) = reply.pointer("/result/tools").and_then(Value::as_array) else {
        return false;
    };
    !crate::alphaxiv::signed_in()
        || tools
            .iter()
            .any(|tool| LIBRARY_READ_TOOLS.contains(&tool["name"].as_str().unwrap_or("")))
}

fn allowed(name: &str, signed_in: bool) -> bool {
    RESEARCH_TOOLS.contains(&name)
        || signed_in && (LIBRARY_READ_TOOLS.contains(&name) || WRITE_TOOLS.contains(&name))
}

async fn handle(message: Value) -> Value {
    let id = message["id"].clone();
    let result = match message["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "alphaxiv", "version": env!("CARGO_PKG_VERSION")},
            "instructions": INSTRUCTIONS,
        }),
        Some("ping") => json!({}),
        Some(method @ ("tools/list" | "tools/call")) => {
            let signed_in = crate::alphaxiv::signed_in();
            let listing = method == "tools/list";
            let name = message["params"]["name"].as_str().unwrap_or("");
            if !listing && !allowed(name, signed_in) {
                let error = if allowed(name, true) {
                    SIGNED_OUT
                } else {
                    "Not available in OpenResearch."
                };
                return tool_error(id, error);
            }
            let anonymous_ok = listing || RESEARCH_TOOLS.contains(&name);
            // An expired grant signs this computer out; research still works anonymously.
            let attempt = async {
                match forward(&message, signed_in).await {
                    Err(error)
                        if signed_in
                            && anonymous_ok
                            && error.is::<crate::alphaxiv::NotConnected>() =>
                    {
                        (false, forward(&message, false).await)
                    }
                    reply => (signed_in, reply),
                }
            };
            let timeout = if listing { LIST_TIMEOUT } else { CALL_TIMEOUT };
            let (signed_in, reply) = tokio::time::timeout(timeout, attempt)
                .await
                .unwrap_or_else(|_| (signed_in, Err(anyhow!("The request timed out. Try again."))));
            match reply {
                Ok(mut reply) => {
                    if let Some(tools) = reply
                        .pointer_mut("/result/tools")
                        .and_then(Value::as_array_mut)
                    {
                        tools
                            .retain(|tool| allowed(tool["name"].as_str().unwrap_or(""), signed_in));
                    }
                    return reply;
                }
                Err(error) => {
                    let error = match error.downcast_ref::<crate::alphaxiv::NotConnected>() {
                        Some(crate::alphaxiv::NotConnected::SignedOut) => SIGNED_OUT.to_owned(),
                        Some(crate::alphaxiv::NotConnected::ForwardedLapsed) => {
                            FORWARDED_LAPSED.to_owned()
                        }
                        None => format!("alphaXiv tools are unavailable: {error}"),
                    };
                    eprintln!("{error}");
                    if listing {
                        return json!({"jsonrpc":"2.0", "id":id, "error":{"code":-32603,"message":error}});
                    }
                    return tool_error(id, &error);
                }
            }
        }
        _ => {
            return json!({"jsonrpc":"2.0", "id":id, "error":{"code":-32601,"message":"method not found"}})
        }
    };
    json!({"jsonrpc":"2.0", "id":id, "result":result})
}

/// `orx alphaxiv tools [name]`: the tools the MCP server would list, for agents without it.
pub async fn print_tools(name: Option<String>) -> Result<()> {
    let reply = handle(json!({"jsonrpc":"2.0", "id":1, "method":"tools/list"})).await;
    if let Some(error) = reply.pointer("/error/message").and_then(Value::as_str) {
        return Err(anyhow!("{error}"));
    }
    let tools = reply
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let Some(name) = name else {
        for tool in &tools {
            let description = tool["description"].as_str().unwrap_or("");
            let summary = description
                .split_once(". ")
                .map_or(description, |(first, _)| first);
            let required: Vec<&str> = tool
                .pointer("/inputSchema/required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let signature = format!(
                "{}({})",
                tool["name"].as_str().unwrap_or(""),
                required.join(", ")
            );
            println!("{signature}: {}", summary.trim_end_matches('.'));
        }
        println!("\nRequired arguments are in parentheses. `orx alphaxiv tools <name>` shows all of a tool's arguments; `orx alphaxiv call <name> '<json>'` runs it.");
        return Ok(());
    };

    let tool = tools
        .iter()
        .find(|tool| tool["name"] == name.as_str())
        .ok_or_else(|| {
            if !allowed(&name, true) {
                unknown_tool(&name)
            } else if crate::alphaxiv::signed_in() {
                anyhow!("{FORWARDED_LAPSED}")
            } else {
                anyhow!("{SIGNED_OUT}")
            }
        })?;
    println!("{}\n", tool["description"].as_str().unwrap_or("").trim());
    println!("Arguments (JSON Schema):");
    println!("{}", serde_json::to_string_pretty(&tool["inputSchema"])?);
    Ok(())
}

/// `orx alphaxiv call <name> [json]`, through the same allowlist and sign-in as the MCP server.
pub async fn call(name: &str, arguments: Option<String>) -> Result<()> {
    if !allowed(name, true) {
        return Err(unknown_tool(name));
    }
    let text = match arguments.as_deref() {
        Some("-") => std::io::read_to_string(std::io::stdin())?,
        Some(text) => text.to_owned(),
        None => "{}".to_owned(),
    };
    let arguments: Value = serde_json::from_str(&text).map_err(|error| {
        anyhow!("The arguments for {name} are not valid JSON ({error}); `orx alphaxiv tools {name}` lists its fields.")
    })?;
    if !arguments.is_object() {
        return Err(anyhow!("The arguments for {name} must be a JSON object, such as '{{\"query\": \"…\"}}'; `orx alphaxiv tools {name}` lists its fields."));
    }

    let request = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{"name":name, "arguments":arguments}});
    let reply = handle(request).await;
    if let Some(error) = reply.pointer("/error/message").and_then(Value::as_str) {
        return Err(anyhow!("{error}"));
    }
    let text = reply
        .pointer("/result/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if reply.pointer("/result/isError") == Some(&json!(true)) {
        let hint = if text.contains("Invalid arguments") {
            format!("\n`orx alphaxiv tools {name}` lists its arguments.")
        } else {
            String::new()
        };
        return Err(anyhow!("{text}{hint}"));
    }
    println!("{text}");
    Ok(())
}

fn unknown_tool(name: &str) -> anyhow::Error {
    anyhow!("alphaXiv has no tool `{name}` in OpenResearch; `orx alphaxiv tools` lists them.")
}

fn tool_error(id: Value, text: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "result":{"isError":true,"content":[{"type":"text","text":text}]}})
}

async fn forward(message: &Value, signed_in: bool) -> Result<Value> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        crate::net::remote_client()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("http client")
    });
    let request = |api: &str, path: &str| {
        client
            .post(format!("{api}{path}"))
            .header("Accept", "application/json, text/event-stream")
            .json(message)
    };
    let response = if signed_in {
        crate::alphaxiv::send(|api| request(api, "/mcp/v1")).await?
    } else {
        request(&crate::config::alphaxiv_api_url(), "/mcp/v1/anonymous")
            .send()
            .await?
            .error_for_status()?
    };
    if !response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"))
    {
        return Ok(response.json().await?);
    }
    let stream = response.bytes_stream().map_err(std::io::Error::other);
    let mut lines = BufReader::new(tokio_util::io::StreamReader::new(stream)).lines();
    let mut data = String::new();
    while let Some(line) = lines.next_line().await? {
        if line.is_empty() {
            if !data.is_empty() {
                let reply: Value = serde_json::from_str(&data)?;
                if reply.get("id") == message.get("id") {
                    return Ok(reply);
                }
                data.clear();
            }
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
            data.push('\n');
        }
    }
    Err(anyhow!("alphaXiv closed the stream before replying."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::HeaderMap, response::IntoResponse, routing::post, Json, Router};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn proxy_enforces_tools_and_switches_authentication() {
        if !crate::config::in_test_child(&["ALPHAXIV_API_URL", "ALPHAXIV_WEB_URL"]) {
            return;
        }
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let app = Router::new().route("/{*path}", post(move |headers: HeaderMap, uri: axum::http::Uri, body: axum::body::Bytes| {
            let seen = seen.clone();
            async move {
                assert!(!headers.contains_key("origin"));
                if uri.path() == "/auth/oauth2/token" {
                    return (axum::http::StatusCode::BAD_REQUEST, Json(json!({"error":"invalid_grant"}))).into_response();
                }
                let message: Value = serde_json::from_slice(&body).unwrap();
                seen.lock().unwrap().push((uri.path().to_owned(), headers.get("authorization").cloned()));
                let result = if message["method"] == "tools/list" {
                    json!({"tools":[{"name":"discover_papers"},{"name":"list_library"},{"name":"create_folder"},{"name":"delete_folder"}]})
                } else {
                    json!({"isError":true, "content":[{"type":"text","text":"IP rate limit"}]})
                };
                let reply = json!({"jsonrpc":"2.0", "id":message["id"], "result":result});
                if uri.path().ends_with("anonymous") {
                    Json(reply).into_response()
                } else {
                    ([("content-type","text/event-stream")], format!(": heartbeat\r\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\r\n\r\nevent: message\r\ndata: {reply}\r\n\r\n")).into_response()
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        std::env::set_var("ALPHAXIV_API_URL", &api);
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let list = json!({"jsonrpc":"2.0", "id":"tools", "method":"tools/list"});
        let reply = handle(list.clone()).await;
        assert_eq!(
            reply["result"]["tools"],
            json!([{"name":"discover_papers"}])
        );
        let call =
            |name| json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name}});
        let signed_out = handle(call("list_library")).await;
        assert_eq!(signed_out["result"]["content"][0]["text"], SIGNED_OUT);
        assert_eq!(
            handle(call("delete_folder")).await["result"]["isError"],
            true
        );
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(
            handle(call("discover_papers")).await["result"]["content"][0]["text"],
            "IP rate limit"
        );
        // A library tool the listing hides while signed out says why, not that it doesn't exist.
        let described = print_tools(Some("list_library".into())).await.unwrap_err();
        assert_eq!(described.to_string(), SIGNED_OUT);
        let unknown = print_tools(Some("delete_folder".into())).await.unwrap_err();
        assert!(unknown
            .to_string()
            .contains("`orx alphaxiv tools` lists them"));
        let config = crate::config::config_dir();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("alphaxiv.json"), json!({"apiUrl":api,"accessToken":"test-access","refreshToken":"test-refresh","expiresAtMs":crate::store::now_ms()+3_600_000}).to_string()).unwrap();
        let reply = handle(list.clone()).await;
        assert_eq!(reply["id"], "tools");
        assert_eq!(reply["result"]["tools"].as_array().unwrap().len(), 3);
        assert_eq!(
            handle(call("create_folder")).await["result"]["isError"],
            true
        );
        std::fs::write(
            config.join("alphaxiv.json"),
            json!({"apiUrl":api,"accessToken":"expired","refreshToken":"revoked","expiresAtMs":0})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            handle(call("discover_papers")).await["result"]["content"][0]["text"],
            "IP rate limit"
        );
        assert!(!crate::alphaxiv::signed_in());

        // A lapsed token from the user's laptop says how to renew it, and research still works.
        std::fs::write(
            config.join("alphaxiv-forwarded.json"),
            json!({"apiUrl":api,"accessToken":"forwarded","expiresAtMs":0}).to_string(),
        )
        .unwrap();
        assert_eq!(
            handle(call("list_library")).await["result"]["content"][0]["text"],
            FORWARDED_LAPSED
        );
        let described = print_tools(Some("list_library".into())).await.unwrap_err();
        assert_eq!(described.to_string(), FORWARDED_LAPSED);
        assert_eq!(
            handle(call("discover_papers")).await["result"]["content"][0]["text"],
            "IP rate limit"
        );

        // Agents that listed during the lapse are told to list again once it is renewed.
        assert!(!listing_is_complete(&handle(list.clone()).await));
        std::fs::write(
            config.join("alphaxiv-forwarded.json"),
            json!({"apiUrl":api,"accessToken":"forwarded","expiresAtMs":crate::store::now_ms()+3_600_000}).to_string(),
        )
        .unwrap();
        assert!(listing_is_complete(&handle(list).await));

        let calls = calls.lock().unwrap();
        assert_eq!(calls[6], ("/mcp/v1/anonymous".to_owned(), None));
        assert!(calls[..4]
            .iter()
            .all(|(path, auth)| path == "/mcp/v1/anonymous" && auth.is_none()));
        assert!(calls[4..6].iter().all(
            |(path, auth)| path == "/mcp/v1" && auth.as_ref().unwrap() == "Bearer test-access"
        ));
        server.abort();
    }
}
