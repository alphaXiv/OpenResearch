use serde_json::{json, Value};

use crate::SwarmCommand;
use system::error::{anyhow, bail, Result};

pub async fn run(args: crate::SwarmArgs) -> Result<()> {
    let (tool, params) = match args.command {
        SwarmCommand::Read { after, limit } => (
            "swarm_read",
            json!({
                "after": after,
                "limit": limit,
            }),
        ),
        SwarmCommand::Post { signal, body } => (
            "swarm_post",
            json!({
                "body": body.join(" "),
                "signal": signal,
            }),
        ),
        SwarmCommand::Reply { post_id, body } => (
            "swarm_reply",
            json!({
                "replyTo": post_id,
                "body": body.join(" "),
            }),
        ),
        SwarmCommand::Status { status } => ("swarm_status", json!({ "status": status.join(" ") })),
        SwarmCommand::Who => ("swarm_who", json!({})),
        SwarmCommand::Ask {
            title,
            options,
            multi_select,
            fallback,
            question,
        } => (
            "swarm_ask",
            json!({
                "title": title,
                "question": question.join(" "),
                "options": options,
                "multiSelect": multi_select,
                "fallback": fallback,
            }),
        ),
        SwarmCommand::Dedupe {
            duplicate_id,
            existing_id,
        } => (
            "swarm_question_dedupe",
            json!({
                "duplicateId": duplicate_id,
                "existingId": existing_id,
            }),
        ),
        SwarmCommand::Dismiss { question_id, note } => (
            "swarm_question_dismiss",
            json!({
                "questionId": question_id,
                "note": note,
            }),
        ),
        SwarmCommand::Questions { status, audience } => (
            "swarm_questions",
            json!({
                "status": status,
                "audience": audience,
            }),
        ),
        SwarmCommand::Triage {
            question_id,
            action,
            answers,
            note,
            director_note,
            options,
            multi_select,
        } => {
            let mut body = json!({
                "questionId": question_id,
                "action": action,
                "answers": answers,
                "note": note,
                "directorNote": director_note,
            });
            if !options.is_empty() {
                body["options"] = json!(options);
            }
            if let Some(ms) = multi_select {
                body["multiSelect"] = json!(ms);
            }
            ("swarm_triage_question", body)
        }
    };
    let output = call_mcp(tool, params, |name| std::env::var(name).ok()).await?;
    println!("{output}");
    Ok(())
}

async fn call_mcp(
    tool: &str,
    arguments: Value,
    var: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    let (Some(port), Some(session), Some(token)) = (
        var("ORX_UP_PORT").filter(|v| !v.is_empty()),
        var("ORX_SESSION_ID").filter(|v| !v.is_empty()),
        var("ORX_AGENT_TOKEN").filter(|v| !v.is_empty()),
    ) else {
        bail!(
            "`orx swarm` runs inside an OpenResearch swarm agent chat, where `ORX_UP_PORT`, \
             `ORX_SESSION_ID`, and `ORX_AGENT_TOKEN` are set."
        );
    };
    let url = format!("http://127.0.0.1:{port}/api/internal/mcp");
    let response = system::net::loopback_client()
        .connect_timeout(std::time::Duration::from_secs(3))
        .build()?
        .post(&url)
        .json(&json!({
            "sessionId": session,
            "token": token,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        }))
        .send()
        .await
        .map_err(|error| {
            anyhow!(
                "Couldn't reach the OpenResearch app running this swarm ({error}). Make sure OpenResearch is open, then run this again."
            )
        })?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let text = body
        .pointer("/content/0/text")
        .or_else(|| body.get("error"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("OpenResearch answered with HTTP {status}."));
    if !status.is_success() || body["isError"] == true {
        bail!("{text}");
    }
    Ok(text)
}
