use serde::Serialize;

use crate::error::Result;
use crate::FeedbackKind;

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
    if let Some(reason) = crate::telemetry::effective_disabled_reason() {
        println!(
            "Feedback not sent: analytics are off ({}).",
            reason.as_str()
        );
        return Ok(());
    }
    let chat_session_id = crate::local::chat::launching_chat_session();
    let model = match &chat_session_id {
        Some(_) => crate::commands::up::cli::ask(crate::commands::up::cli::Command::ChatModel)
            .await
            .map(|model| model.as_str().map(str::to_owned))
            .unwrap_or_else(|error| {
                eprintln!("orx feedback: sending without the chat's model, which could not be read: {error}");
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
            harness: crate::local::chat::launching_chat_harness(),
            chat_session_id,
            model,
            cli_version: env!("CARGO_PKG_VERSION"),
            backend_version: std::env::var(crate::local::chat::UP_VERSION_ENV)
                .ok()
                .filter(|version| !version.is_empty()),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            build_channel: crate::telemetry::build_channel(),
            install_id: crate::telemetry::install_id(),
        },
    };
    let creds = crate::config::load_credentials().await.ok().flatten();
    crate::client::submit_feedback(creds.as_ref(), &feedback).await?;
    println!("Feedback submitted.");
    Ok(())
}

pub(crate) fn chat_model(
    store: &crate::store::Store,
    caller: &crate::commands::up::cli::Caller,
    reply: &mut crate::commands::up::cli::Reply,
) -> Result<()> {
    if let Some(chat) = &caller.chat_session_id {
        reply.data = serde_json::json!(store
            .last_reported_chat_model(chat)?
            .map(|model| crate::local::model_routes::canonical(&model)));
    }
    Ok(())
}
