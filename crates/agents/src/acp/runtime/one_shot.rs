use super::{host, Definition, Directory};
use system::error::{bail, Result};

type RunningOneShot = (
    std::sync::Weak<host::Client>,
    tokio::sync::oneshot::Receiver<()>,
);

static RUNNING_ONE_SHOTS: std::sync::Mutex<Vec<RunningOneShot>> = std::sync::Mutex::new(Vec::new());

fn running_one_shots<R>(update: impl FnOnce(&mut Vec<RunningOneShot>) -> R) -> R {
    {
        update(&mut RUNNING_ONE_SHOTS.lock().unwrap())
    }
}

pub async fn stop_one_shots() {
    for (client, finished) in running_one_shots(std::mem::take) {
        if let Some(client) = client.upgrade() {
            client.shutdown().await;
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), finished).await;
    }
}

pub async fn one_shot(definition: &Definition, request: crate::OneShot<'_>) -> Result<String> {
    let (answer, _cleanup) = spawn_one_shot(definition, request);
    answer.await.unwrap_or_else(|_| {
        Err(system::error::anyhow!(
            "{} stopped before answering",
            definition.name
        ))
    })
}

fn spawn_one_shot(
    definition: &Definition,
    request: crate::OneShot<'_>,
) -> (
    tokio::sync::oneshot::Receiver<Result<String>>,
    tokio::task::JoinHandle<()>,
) {
    use system::error::anyhow;
    let definition = definition.clone();
    let text = format!("{}\n\n{}", request.system, request.prompt);
    let model = request.model.map(str::to_owned);
    let timeout = request.timeout;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let cleanup = tokio::spawn(async move {
        let (_cleaning, finished) = tokio::sync::oneshot::channel::<()>();
        let name = &definition.name;
        let timed_out = || anyhow!("{name} did not answer within {}s", timeout.as_secs());
        let deadline = tokio::time::Instant::now() + timeout;
        let id = format!("acp-oneshot-{}", uuid::Uuid::new_v4());
        let directory = match Directory::create(&id) {
            Ok(directory) => directory,
            Err(error) => {
                let _ = sender.send(Err(error));
                return;
            }
        };
        let mut reply = Some(sender);
        let spawned = {
            let spawn = super::launch::spawn_here(&definition, &directory.0, &id);
            tokio::pin!(spawn);
            tokio::select! {
                spawned = &mut spawn => spawned,
                _ = tokio::time::sleep_until(deadline) => {
                    if let Some(sender) = reply.take() {
                        let _ = sender.send(Err(timed_out()));
                    }
                    spawn.await
                }
            }
        };
        match spawned {
            Err(error) => {
                if let Some(sender) = reply.take() {
                    let _ = sender.send(Err(anyhow!("{name} could not start: {error}")));
                }
            }
            Ok(client) => {
                running_one_shots(|running| {
                    running.retain(|(client, _)| client.strong_count() > 0);
                    running.push((std::sync::Arc::downgrade(&client), finished));
                });
                if let Some(mut sender) = reply.take() {
                    client.mark_one_shot();
                    let answer = tokio::select! {
                        answer = tokio::time::timeout_at(
                            deadline,
                            prompt_once(&client, &directory.0, name, text, model.as_deref()),
                        ) => answer.ok(),
                        _ = sender.closed() => None,
                    };
                    if answer.is_none() {
                        client.cancel();
                    }
                    let _ = sender.send(answer.unwrap_or_else(|| Err(timed_out())));
                }
                if let Some(session_id) = client.native_id().filter(|_| {
                    client.initialized["agentCapabilities"]["sessionCapabilities"]["delete"]
                        .is_object()
                }) {
                    if let Err(error) = client
                        .request(
                            "session/delete",
                            serde_json::json!({"sessionId": session_id}),
                        )
                        .await
                    {
                        eprintln!("orx up: {name} kept one-shot session {session_id}; session/delete failed: {error}");
                    }
                }
                client.shutdown().await;
            }
        }
        directory.remove().await;
    });
    (receiver, cleanup)
}

async fn prompt_once(
    client: &host::Client,
    cwd: &std::path::Path,
    name: &str,
    text: String,
    model: Option<&str>,
) -> Result<String> {
    use agent_client_protocol::schema::v1::{
        ContentBlock, NewSessionRequest, PromptRequest, TextContent,
    };
    use system::error::anyhow;
    let session = client
        .request("session/new", NewSessionRequest::new(cwd))
        .await
        .map_err(|error| anyhow!("{name} could not start a session: {error}"))?;
    let native_id = session["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("{name} did not return a session ID"))?;
    client.set_native_id(native_id)?;
    let has_model_selection = session["models"].is_object()
        || session["configOptions"]
            .as_array()
            .is_some_and(|options| options.iter().any(|option| option["category"] == "model"));
    let model = model
        .filter(|model| crate::concrete_model(model))
        .map(str::to_owned)
        .or_else(|| {
            crate::resolve_models(
                "",
                &mut crate::acp::advertised_models(&session),
                crate::acp::current_model(&session),
            )
        });
    if has_model_selection {
        let model = model
            .ok_or_else(|| anyhow!("{name} advertised model selection without a usable model"))?;
        select_model(client, &session, native_id, name, &model).await?;
    }
    let mut startup = session["_meta"]["piAcp"]["startupInfo"].as_str();
    let mut events = client.begin_turn();
    let response = client.request(
        "session/prompt",
        PromptRequest::new(
            native_id.to_owned(),
            vec![ContentBlock::Text(TextContent::new(text))],
        ),
    );
    tokio::pin!(response);
    let mut answer = String::new();
    let result = loop {
        tokio::select! {
            biased;
            result = &mut response => break result.map_err(|error| {
                let exited = error
                    .downcast_ref::<agent_client_protocol::Error>()
                    .is_some_and(agent_client_protocol::is_incoming_transport_closed);
                if exited {
                    error
                } else {
                    anyhow!("{name} could not answer: {error}")
                }
            })?,
            event = events.recv() => {
                let Some(event) = event else {
                    return Err(client.connection_error().await);
                };
                one_shot_event(client, event, &mut startup, &mut answer);
            }
        }
    };
    while let Ok(event) = events.try_recv() {
        one_shot_event(client, event, &mut startup, &mut answer);
    }
    match result["stopReason"].as_str() {
        Some("end_turn") => {}
        reason => bail!(
            "{name} stopped without answering ({})",
            reason.unwrap_or("no stop reason")
        ),
    }
    if answer.trim().is_empty() {
        bail!("{name} returned no reply");
    }
    Ok(answer)
}

async fn select_model(
    client: &host::Client,
    session: &serde_json::Value,
    native_id: &str,
    name: &str,
    model: &str,
) -> Result<()> {
    use serde_json::json;
    let (method, params) = if let Some(options) = session["configOptions"].as_array() {
        let Some(option) = options.iter().find(|option| {
            option["category"] == "model" && super::client::select_has_value(option, model)
        }) else {
            bail!("{name} does not offer model {model}. Re-check it in Settings → Agents.");
        };
        if option["currentValue"].as_str() == Some(model) {
            return Ok(());
        }
        (
            "session/set_config_option",
            json!({"sessionId": native_id, "configId": option["id"], "value": model}),
        )
    } else {
        let models = &session["models"];
        let advertised = models["availableModels"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|option| option["modelId"].as_str() == Some(model));
        if models["currentModelId"].as_str() == Some(model) {
            return Ok(());
        }
        if !advertised {
            bail!("{name} does not offer model {model}. Re-check it in Settings → Agents.");
        }
        (
            "session/set_model",
            json!({"sessionId": native_id, "modelId": model}),
        )
    };
    client.request(method, params).await.map_err(|error| {
        system::error::anyhow!("{name} could not select model {model}: {error}")
    })?;
    Ok(())
}

fn one_shot_event(
    client: &host::Client,
    event: host::Event,
    startup: &mut Option<&str>,
    answer: &mut String,
) {
    match event {
        host::Event::Update(update) => {
            if update["sessionUpdate"] == "agent_message_chunk"
                && update["content"]["type"] == "text"
            {
                if let Some(text) = update["content"]["text"].as_str() {
                    if startup.take() != Some(text) {
                        answer.push_str(text);
                    }
                }
            }
        }
        host::Event::Permission { id, request } => {
            let reject = request["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|option| {
                    option["kind"]
                        .as_str()
                        .is_some_and(|kind| kind.starts_with("reject"))
                })
                .and_then(|option| option["optionId"].as_str());
            if reject.is_none_or(|option| client.answer(&id, option).is_err()) {
                client.cancel_permissions();
            }
        }
        host::Event::TerminalOutput { .. } | host::Event::Checkpoint => {}
    }
}
