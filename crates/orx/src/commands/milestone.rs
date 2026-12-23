use chats::commands::{Milestone, MilestoneNoted, MilestoneRequest, SessionPath};
use system::error::{anyhow, Result};

pub async fn run(args: crate::MilestoneArgs) -> Result<()> {
    let chat = system::shell_env::launching_chat_session().ok_or_else(|| {
        anyhow!("`orx milestone` notes a milestone in the status report of the chat it runs in; run it from the agent's shell in an OpenResearch chat.")
    })?;
    println!("{}", record(chat, &args.note, false, "Carry on.").await?);
    Ok(())
}

pub(super) async fn record(chat: String, note: &str, stop: bool, next: &str) -> Result<String> {
    let answer = crate::plane::local_plane::invoke::<Milestone>(
        &SessionPath { id: chat },
        &MilestoneRequest {
            note: note.to_owned(),
            stop,
        },
    )
    .await?;
    Ok(match answer {
        MilestoneNoted::Skipped { noted: true, .. } | MilestoneNoted::Noted { noted: true } => {
            format!("Noted. The status report updates in the background. {next}")
        }
        MilestoneNoted::Skipped { why, .. } => format!("{why} Nothing was noted. {next}"),
        MilestoneNoted::Noted { .. } => {
            format!("This chat keeps no status report. Nothing was noted. {next}")
        }
    })
}
