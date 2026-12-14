use crate::commands::up::api_v2::{Milestone, MilestoneNoted, MilestoneRequest};
use crate::commands::up::SessionPath;
use system::error::{anyhow, Result};

pub async fn run(args: crate::MilestoneArgs) -> Result<()> {
    println!("{}", noted(&args.note).await?);
    Ok(())
}

pub(crate) async fn noted(note: &str) -> Result<String> {
    let chat = system::session::launching_chat_session().ok_or_else(|| {
        anyhow!("`orx milestone` notes a milestone in the status report of the chat it runs in; run it from the agent's shell in an OpenResearch chat.")
    })?;
    let answer = crate::plane::local_plane::invoke::<Milestone>(
        &SessionPath { id: chat },
        &MilestoneRequest {
            note: note.to_owned(),
        },
    )
    .await?;
    Ok(match answer {
        MilestoneNoted::Skipped { noted: true, .. } | MilestoneNoted::Noted { noted: true } => {
            "Noted. The status report updates in the background; carry on.".into()
        }
        MilestoneNoted::Skipped { why, .. } => format!("{why} Nothing was noted; carry on."),
        MilestoneNoted::Noted { .. } => {
            "This chat keeps no status report. Nothing was noted; carry on.".into()
        }
    })
}
