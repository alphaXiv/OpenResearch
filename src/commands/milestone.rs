use crate::error::{anyhow, Result};

pub async fn run(args: crate::MilestoneArgs) -> Result<()> {
    println!("{}", noted(&args.note).await?);
    Ok(())
}

#[derive(serde::Deserialize)]
struct Answer {
    noted: bool,
    why: Option<String>,
}

pub(crate) async fn noted(note: &str) -> Result<String> {
    let chat = crate::local::chat::launching_chat_session().ok_or_else(|| {
        anyhow!("`orx milestone` notes a milestone in the status report of the chat it runs in; run it from the agent's shell in an OpenResearch chat.")
    })?;
    let path = format!("v2/chats/{}/milestone", urlencoding::encode(&chat));
    let answer = crate::plane::local_plane::ApiClient::discover()
        .await?
        .call(
            reqwest::Method::POST,
            &path,
            Some(&serde_json::json!({ "note": note })),
        )
        .await?;
    let answer: Answer = serde_json::from_value(answer.clone()).map_err(|_| {
        anyhow!("This chat's `orx up` answered `{answer}`, which this orx can't read, so the milestone may not have been noted.")
    })?;
    Ok(match answer {
        Answer { noted: true, .. } => {
            "Noted. The status report updates in the background; carry on.".into()
        }
        Answer { why, .. } => format!(
            "{} Nothing was noted; carry on.",
            why.unwrap_or_else(|| "This chat keeps no status report.".into())
        ),
    })
}
