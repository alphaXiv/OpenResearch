use chats::commands::{SessionPath, StartResearch, StartResearchRequest};
use system::error::{anyhow, Result};

pub async fn run(args: crate::ResearchArgs) -> Result<()> {
    let chat = system::shell_env::launching_chat_session().ok_or_else(|| {
        anyhow!("`orx research` keeps the chat it runs in researching; run it from the agent's shell in an OpenResearch chat.")
    })?;
    let told = match args.command {
        crate::ResearchCommand::Start { goal } => {
            crate::plane::local_plane::invoke::<StartResearch>(
                &SessionPath { id: chat },
                &StartResearchRequest { goal },
            )
            .await?;
            "Continuous research is on. After each of your turns, orx asks you to have a fresh reviewer check your progress and decide the next step. Run `orx research stop \"<why>\"` when the work is done.".to_owned()
        }
        crate::ResearchCommand::Stop { why } => {
            super::milestone::record(
                chat,
                &why,
                true,
                "Continuous research is off. End this turn with what you found and, if something blocks the work, what would unblock it.",
            )
            .await?
        }
    };
    println!("{told}");
    Ok(())
}
