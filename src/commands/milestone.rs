use crate::commands::up::cmd::chats::{Milestone, MilestoneAnswer, MilestoneNote};
use crate::error::{anyhow, Result};

pub async fn run(args: crate::MilestoneArgs) -> Result<()> {
    println!("{}", noted(&args.note).await?);
    Ok(())
}

pub(crate) async fn noted(note: &str) -> Result<String> {
    let chat = crate::local::chat::launching_chat_session().ok_or_else(|| {
        anyhow!("`orx milestone` notes a milestone in the status report of the chat it runs in; run it from the agent's shell in an OpenResearch chat.")
    })?;
    let answer = crate::plane::local_plane::invoke::<Milestone>(
        &[&chat],
        &MilestoneNote {
            note: note.to_string(),
        },
    )
    .await?;
    Ok(match answer {
        MilestoneAnswer { noted: true, .. } => {
            "Noted. The status report updates in the background; carry on.".into()
        }
        MilestoneAnswer { why, .. } => format!(
            "{} Nothing was noted; carry on.",
            why.unwrap_or_else(|| "This chat keeps no status report.".into())
        ),
    })
}
