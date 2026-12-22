use serde::Serialize;

use crate::FeedbackKind;
use system::error::Result;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Feedback {
    kind: FeedbackKind,
    summary: String,
    details: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    quote: Option<String>,
    context: Context,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Context {
    #[serde(skip_serializing_if = "Option::is_none")]
    harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    cli_version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    backend_version: Option<String>,
    os: &'static str,
    arch: &'static str,
    build_channel: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    install_id: Option<String>,
}

pub async fn run(args: crate::FeedbackArgs) -> Result<()> {
    if let Some(reason) = account::telemetry::effective_disabled_reason() {
        println!(
            "Feedback not sent: analytics are off ({}).",
            reason.as_str()
        );
        return Ok(());
    }
    let chat_session_id = system::shell_env::launching_chat_session();
    let model = match &chat_session_id {
        Some(chat) => reported_model(chat).await.unwrap_or_else(|error| {
            eprintln!(
                "orx feedback: sending without the chat's model, which could not be read: {error}"
            );
            None
        }),
        None => None,
    };

    let feedback = Feedback {
        kind: args.kind,
        summary: args.summary,
        details: args.details,
        quote: args.quote,
        context: Context {
            harness: system::shell_env::launching_chat_harness(),
            chat_session_id,
            model,
            cli_version: env!("CARGO_PKG_VERSION"),
            backend_version: std::env::var(system::shell_env::UP_VERSION_ENV)
                .ok()
                .filter(|version| !version.is_empty()),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            build_channel: account::telemetry::build_channel(),
            install_id: account::telemetry::install_id(),
        },
    };
    let creds = match account::credentials::load_credentials().await {
        Ok(creds) => creds,
        Err(error) => {
            eprintln!("Sending feedback without your account: {error:#}");
            None
        }
    };
    account::openresearch::submit_feedback(creds.as_ref(), &feedback).await?;
    println!("Feedback submitted.");
    Ok(())
}

async fn reported_model(chat: &str) -> Result<Option<String>> {
    let chat = crate::plane::local_plane::invoke::<chats::commands::GetChatSession>(
        &chats::commands::SessionPath {
            id: chat.to_owned(),
        },
        &(),
    )
    .await?;
    Ok(chat.reported_model)
}
