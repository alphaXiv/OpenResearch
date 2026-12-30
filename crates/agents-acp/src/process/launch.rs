use agents_contract::SessionNote;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use agent_client_protocol::schema::{v1::RequestPermissionRequest, ProtocolVersion};
use agent_client_protocol::{Agent, ByteStreams, ConnectionTo, UntypedMessage};
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use super::client::{closed_reason, Client, Stop};
use super::session::{Event, Permission, SessionIo, MAX_OUTPUT_TAIL_BYTES};
use crate::process::native::{apply_key, executable_path, Definition};
use agents_contract::SessionHost;
use agents_shared::accounts::installs::Copies;
use system::error::{anyhow, bail, Result};

pub(super) const INITIALIZATION_BOUND: std::time::Duration = std::time::Duration::from_secs(60);

fn initialization() -> agent_client_protocol::schema::v1::InitializeRequest {
    use agent_client_protocol::schema::{
        v1::{ClientCapabilities, FileSystemCapabilities, InitializeRequest},
        ProtocolVersion,
    };
    InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
        ClientCapabilities::new()
            .fs(FileSystemCapabilities::new()
                .read_text_file(true)
                .write_text_file(true))
            .terminal(true),
    )
}

pub(super) async fn spawn(
    definition: &Definition,
    cwd: &Path,
    session_id: &str,
    events: Arc<dyn SessionHost>,
    skills: Option<u64>,
    log: Option<&Path>,
    copies: Copies,
) -> Result<Arc<Client>> {
    let (mut command, executable) = command(definition, cwd, copies)?;
    events.prepare_command(&mut command).await?;
    apply_key(&mut command, definition)?;
    let owner = owner(definition, cwd, session_id, skills);
    let stderr = StderrLog::at(stderr_path(session_id, log), false);
    let kept = keeper_client::spawn(keeper_client::Keep {
        command: command.as_std(),
        io: keeper_client::Io::Pipes {
            stderr: Some(stderr.path.clone()),
        },
        retain: keeper_client::LOSSLESS,
        owner: owner.clone(),
    })
    .await
    .map_err(|error| start_error(definition, &executable, error))?;
    connect(
        definition,
        cwd,
        session_id,
        Some(events),
        Attached {
            kept,
            owner,
            resume_at: None,
            stderr,
        },
        copies,
    )
    .await
}

pub(super) async fn spawn_here(
    definition: &Definition,
    cwd: &Path,
    session_id: &str,
    copies: Copies,
) -> Result<Arc<Client>> {
    let (mut command, executable) = command(definition, cwd, copies)?;
    let directory = system::paths::data_dir();
    std::fs::create_dir_all(&directory)
        .map_err(|error| anyhow!("Could not create {}: {error}", directory.display()))?;
    let path = directory.join(format!(
        "agent-acp-here-{}.log",
        uuid::Uuid::new_v4().simple()
    ));
    let stderr = StderrLog::at(path, true);
    let kept = keeper_client::spawn_here(&mut command, Some(&stderr.path))
        .map_err(|error| start_error(definition, &executable, error))?;
    let owner = owner(definition, cwd, session_id, None);
    connect(
        definition,
        cwd,
        session_id,
        None,
        Attached {
            kept,
            owner,
            resume_at: None,
            stderr,
        },
        copies,
    )
    .await
}

#[derive(Debug)]
pub struct LaunchError {
    message: String,
    source: system::error::Error,
}

impl LaunchError {
    pub fn source_error(&self) -> &system::error::Error {
        &self.source
    }
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.message, self.source)
    }
}

impl std::error::Error for LaunchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

pub(crate) fn conclusive_launch_failure(error: &system::error::Error) -> bool {
    let Some(launch) = error.downcast_ref::<LaunchError>() else {
        return false;
    };
    launch.source_error().chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(agents_shared::detect::is_broken_spawn_io)
    })
}

fn start_error(
    definition: &Definition,
    executable: &Path,
    error: system::error::Error,
) -> system::error::Error {
    system::error::Error::new(LaunchError {
        message: format!(
            "Could not start {} ({})",
            definition.name,
            executable.display()
        ),
        source: error,
    })
}

pub(super) fn stderr_path(session_id: &str, log: Option<&Path>) -> std::path::PathBuf {
    match log {
        Some(log) => log.to_path_buf(),
        None => system::paths::data_dir().join(format!("agent-acp-{session_id}.log")),
    }
}

pub(super) struct StderrLog {
    path: std::path::PathBuf,
    start: u64,
    temporary: bool,
}

impl StderrLog {
    pub(super) fn at(path: std::path::PathBuf, temporary: bool) -> Self {
        let start = std::fs::metadata(&path).map_or(0, |metadata| metadata.len());
        Self {
            path,
            start,
            temporary,
        }
    }

    fn tail(&self) -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Seek};
        let mut file = std::fs::File::open(&self.path)?;
        let length = file.metadata()?.len();
        let from = self
            .start
            .max(length.saturating_sub(MAX_OUTPUT_TAIL_BYTES as u64))
            .min(length);
        file.seek(std::io::SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

impl Drop for StderrLog {
    fn drop(&mut self) {
        if self.temporary {
            if let Err(error) = std::fs::remove_file(&self.path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("orx up: could not remove {}: {error}", self.path.display());
                }
            }
        }
    }
}

fn owner(definition: &Definition, cwd: &Path, session_id: &str, skills: Option<u64>) -> Value {
    keeper_client::Owner::Agent {
        harness: definition.id.clone(),
        session_id: session_id.to_owned(),
        state: json!({"definition": definition, "cwd": cwd, "alphaxiv_signed_in": account::alphaxiv::signed_in(), "skills": skills, "id_base": 0}),
    }
    .to_value()
}

fn command(
    definition: &Definition,
    cwd: &Path,
    copies: Copies,
) -> Result<(tokio::process::Command, std::path::PathBuf)> {
    definition.validate_launch()?;
    let executable = executable_path(&definition.executable, copies).ok_or_else(|| {
        anyhow!(
            "Executable not found: {}. Install {} or check its launch command.",
            definition.executable,
            definition.name
        )
    })?;
    let zcode = Path::new(&definition.executable)
        .file_stem()
        .is_some_and(|name| name == "zcode-acp-server")
        && definition.arguments.is_empty();
    let mut command = if zcode {
        let node = agents_shared::accounts::installs::node()
            .or_else(|| executable_path("node", copies))
            .ok_or_else(|| anyhow!("ZCode ACP requires Node.js on PATH"))?;
        let mut command = system::process::tokio_command(node);
        command
            .args(["-e", include_str!("zcode-runtime.cjs")])
            .arg(&executable)
            .arg("--orx-launch");
        agents_shared::prepare_env(&mut command);
        crate::process::native::environment(&mut command, &executable, copies);
        command
    } else {
        crate::process::native::command(&executable, copies)
    };
    command.args(&definition.arguments).current_dir(cwd);
    apply_key(&mut command, definition)?;
    Ok((command, executable))
}

pub(super) struct Attached {
    pub(super) kept: keeper_client::Kept,
    pub(super) owner: Value,
    pub(super) resume_at: Option<u64>,
    pub(super) stderr: StderrLog,
}

pub(super) async fn connect(
    definition: &Definition,
    cwd: &Path,
    session_id: &str,
    events: Option<Arc<dyn SessionHost>>,
    attached: Attached,
    copies: Copies,
) -> Result<Arc<Client>> {
    let Attached {
        kept,
        owner,
        resume_at,
        stderr,
    } = attached;
    let alphaxiv_signed_in: bool =
        serde_json::from_value(owner["state"]["alphaxiv_signed_in"].clone())?;
    let skills = owner["state"]["skills"].as_u64();
    let saved_initialized = owner["state"].get("initialized").cloned();
    let saved_native_id = owner["state"]["native_id"].as_str().map(str::to_owned);
    let io = Arc::new(SessionIo::default());
    if resume_at.is_some() {
        *io.replay.lock().unwrap() = Some(Vec::new());
    }
    *io.native_id.lock().unwrap() = saved_native_id;
    let (wire, transport) = super::wire::connect(kept, owner, io.clone(), resume_at)?;
    let (reader, writer) = tokio::io::split(transport);
    let transport = ByteStreams::new(writer.compat_write(), reader.compat());
    let mut delegated = super::delegated::Delegated::new(cwd);
    if let Some(events) = &events {
        delegated.set_session(session_id, &definition.id, events.clone());
    }
    let delegated = Arc::new(delegated);
    match Path::new(&definition.executable)
        .file_stem()
        .and_then(|name| name.to_str())
    {
        Some("grok") if definition.arguments == ["agent", "stdio"] => delegated.set_agent("grok"),
        Some("kiro-cli") if definition.arguments == ["acp"] => delegated.set_agent("kiro-cli"),
        _ => {}
    }
    let request_tools = delegated.clone();
    let notifications = io.clone();
    let requests = io.clone();
    let (ready_sender, ready_receiver) = oneshot::channel();
    let ready_sender = Arc::new(Mutex::new(Some(ready_sender)));
    let initialized_sender = ready_sender.clone();
    let (stop_sender, mut stop_receiver) = oneshot::channel();
    let (closed_sender, closed_receiver) = tokio::sync::watch::channel(None);
    let task_io = io.clone();
    let initialized_tools = delegated.clone();
    let client_tools = delegated.clone();
    let task_wire = wire.clone();
    let notification_wire = wire.clone();
    let request_wire = wire.clone();
    let launch = definition.clone();
    tokio::spawn(async move {
        let run = agent_client_protocol::Client
            .builder()
            .on_receive_notification(
                async move |notification: UntypedMessage, _connection| {
                    let handled = async {
                        if notification.method == "session/update"
                            && notifications.owns(&notification.params)
                        {
                            let update = &notification.params["update"];
                            let one_shot = notifications
                                .one_shot
                                .load(std::sync::atomic::Ordering::Relaxed);
                            if !one_shot
                                && matches!(
                                    update["sessionUpdate"].as_str(),
                                    Some("config_option_update" | "current_mode_update")
                                )
                            {
                                let events = events.as_ref().ok_or_else(|| {
                                    agent_client_protocol::Error::internal_error()
                                        .data("ACP session no longer exists")
                                })?;
                                let busy = notifications.events.lock().unwrap().is_some();
                                crate::state::apply_update(events.as_ref(), update).map_err(
                                    |error| {
                                        agent_client_protocol::Error::internal_error()
                                            .data(error.to_string())
                                    },
                                )?;
                                events.notify(SessionNote::SessionChanged { busy });
                            }
                            let delivered = notifications.emit(Event::Update(update.clone()));
                            if !delivered && update["sessionUpdate"] == "session_info_update" {
                                if let (Some(title), Some(events)) =
                                    (update["title"].as_str(), &events)
                                {
                                    events.notify(SessionNote::Title { title, busy: false });
                                }
                            }
                        }
                        Ok(())
                    }
                    .await;
                    notification_wire.processed();
                    handled
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: UntypedMessage, responder, connection| {
                    if request.method == "_kiro/terminal/shell_type" {
                        return responder
                            .respond_with_error(agent_client_protocol::Error::method_not_found());
                    }
                    if !requests.owns(&request.params) {
                        if matches!(
                            request.method.as_str(),
                            "session/request_permission" | "terminal/wait_for_exit"
                        ) {
                            request_wire.processed();
                        }
                        return responder.respond_with_error(
                            agent_client_protocol::Error::invalid_params()
                                .data("Unknown ACP session"),
                        );
                    }
                    if request.method != "session/request_permission" {
                        if requests.one_shot.load(std::sync::atomic::Ordering::Relaxed) {
                            if request.method == "terminal/wait_for_exit" {
                                request_wire.processed();
                            }
                            return responder.respond_with_error(
                                agent_client_protocol::Error::invalid_params()
                                    .data("Tools are disabled for one-shot requests"),
                            );
                        }
                        if request.method == "terminal/wait_for_exit" {
                            request_wire.processed();
                        }
                        let delegated = request_tools.clone();
                        let terminal_io = requests.clone();
                        connection.spawn(async move {
                            let terminal_id =
                                request.params["terminalId"].as_str().map(str::to_owned);
                            let final_output = if request.method == "terminal/release" {
                                delegated
                                    .request("terminal/output", request.params.clone())
                                    .await
                                    .ok()
                            } else {
                                None
                            };
                            match delegated.request(&request.method, request.params).await {
                                Ok(response) => {
                                    let output = final_output.as_ref().or_else(|| {
                                        (request.method == "terminal/output").then_some(&response)
                                    });
                                    if let (Some(id), Some(output)) = (
                                        terminal_id,
                                        output.and_then(|value| value["output"].as_str()),
                                    ) {
                                        terminal_io.emit(Event::TerminalOutput {
                                            id,
                                            output: output.to_owned(),
                                        });
                                    }
                                    let _ = responder.respond(response);
                                }
                                Err(error) => {
                                    let _ = responder.respond_with_error(
                                        agent_client_protocol::Error::invalid_params()
                                            .data(error.to_string()),
                                    );
                                }
                            }
                            Ok(())
                        })?;
                        return Ok(());
                    }
                    let permission: RequestPermissionRequest =
                        match serde_json::from_value::<RequestPermissionRequest>(
                            request.params.clone(),
                        ) {
                            Ok(permission) if !permission.options.is_empty() => permission,
                            _ => {
                                request_wire.processed();
                                return responder.respond_with_error(
                                    agent_client_protocol::Error::invalid_params()
                                        .data("Invalid native permission options"),
                                );
                            }
                        };
                    let auto_option = (request.params["toolCall"]["kind"] != "switch_mode")
                        .then(|| {
                            request.params["options"]
                                .as_array()?
                                .iter()
                                .find(|option| option["kind"] == "allow_once")?["optionId"]
                                .as_str()
                                .map(str::to_owned)
                        })
                        .flatten();
                    let options = permission
                        .options
                        .iter()
                        .map(|option| option.option_id.to_string())
                        .collect();
                    let id = request_wire
                        .state
                        .lock()
                        .unwrap()
                        .inbound
                        .iter()
                        .find(|(_, value)| {
                            value["method"] == request.method && value["params"] == request.params
                        })
                        .map(|(_, request)| {
                            format!("{}:{}", request_wire.keeper.id(), request["_orxOffset"])
                        })
                        .expect("keeper recorded the permission request");
                    requests.permissions.lock().unwrap().insert(
                        id.clone(),
                        Permission {
                            responder,
                            options,
                            auto_option,
                        },
                    );
                    if !requests.emit(Event::Permission {
                        id: id.clone(),
                        request: request.params,
                    }) && !keeper_client::handing_off()
                    {
                        if let Some(pending) = requests.permissions.lock().unwrap().remove(&id) {
                            let _ = pending
                                .responder
                                .respond(json!({"outcome": {"outcome": "cancelled"}}));
                        }
                    }
                    request_wire.processed();
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(transport, |connection: ConnectionTo<Agent>| async move {
                let initialized = if let Some(initialized) = saved_initialized {
                    initialized
                } else {
                    let initialized = connection
                        .send_request(initialization())
                        .block_task()
                        .await?;
                    if initialized.protocol_version != ProtocolVersion::V1 {
                        return Err(agent_client_protocol::Error::invalid_params()
                            .data("Incompatible ACP protocol: stable v1 is required"));
                    }
                    serde_json::to_value(initialized).expect("ACP response is serializable")
                };
                if let Some(agent) = initialized["agentInfo"]["name"].as_str() {
                    initialized_tools.set_agent(agent);
                }
                if let Some(sender) = initialized_sender.lock().unwrap().take() {
                    let _ = sender.send(Ok((connection.clone(), initialized)));
                }
                connection.incoming_closed().await;
                Ok(())
            });
        tokio::pin!(run);
        let run = std::future::poll_fn(|cx| {
            let mut result = std::task::Poll::Pending;
            closed_sender.send_if_modified(|reason| {
                result = std::future::Future::poll(run.as_mut(), cx);
                if result.is_ready() {
                    *reason = Some(format!("{} closed its connection.", launch.name));
                    true
                } else {
                    false
                }
            });
            result
        });
        tokio::pin!(run);
        let (spare_detached, failure) = tokio::select! {
            stopped = &mut stop_receiver => {
                match stopped.unwrap_or(Stop::Shutdown(false)) {
                    Stop::Shutdown(spare) => {
                        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), &mut run).await;
                        (spare, None)
                    }
                    Stop::Failure(message) => (false, Some(anyhow!(message))),
                }
            }
            result = &mut run => {
                let error = match result {
                    Ok(()) => anyhow!("closed its connection"),
                    Err(error) if agent_client_protocol::is_incoming_transport_closed(&error) => {
                        anyhow!(error).context("closed its connection")
                    }
                    Err(error) => {
                        let mut data = error.data.as_ref();
                        while let Some(Value::Object(fields)) = data {
                            data = fields.get("data").or_else(|| fields.get("error"));
                        }
                        let cause = data.and_then(Value::as_str).unwrap_or(&error.message);
                        let message = format!("connection failed: {cause}");
                        anyhow!(error).context(message)
                    }
                };
                (false, Some(error))
            }
        };
        drop(stop_receiver);
        let failure = if task_wire.keeper.sent_oversized_message() {
            task_wire.report_output_limit_hit(&launch.id);
            Some(anyhow!(keeper_client::OversizedMessage))
        } else {
            failure
        };
        closed_sender.send_replace(Some(match &failure {
            Some(error) => format!("{} {error}.", launch.name),
            None => format!("{} was stopped.", launch.name),
        }));
        if keeper_client::handing_off() {
            task_wire.keeper.detach();
            task_wire.gate.close();
            task_io.events.lock().unwrap().take();
            return;
        }
        task_io.cancel_permissions();
        task_io.events.lock().unwrap().take();
        if spare_detached && cfg!(unix) {
            task_wire.keeper.signal(keeper_client::Signal::Kill);
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(5), task_wire.keeper.wait())
                    .await;
        }
        let exit = match task_wire
            .keeper
            .stop(std::time::Duration::from_secs(5))
            .await
        {
            Some(exit) => keeper_client::describe_exit(&exit),
            None => "still running 5 seconds after it was stopped".to_owned(),
        };
        task_wire.gate.close();
        delegated.shutdown().await;
        let (message, startup_error) = if let Some(error) = failure {
            let (mut stderr, stderr_read) = match stderr.tail() {
                Ok(bytes) => (String::from_utf8_lossy(&bytes).trim().to_owned(), None),
                Err(error) => (
                    String::new(),
                    Some(format!("could not read {}: {error}", stderr.path.display())),
                ),
            };
            let mut start = stderr.len().saturating_sub(MAX_OUTPUT_TAIL_BYTES);
            while !stderr.is_char_boundary(start) {
                start += 1;
            }
            stderr.drain(..start);
            let excerpt = stderr
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("");
            let mut start = excerpt.len().saturating_sub(320);
            while !excerpt.is_char_boundary(start) {
                start += 1;
            }
            let excerpt = &excerpt[start..];
            let detail = if excerpt.is_empty() {
                String::new()
            } else {
                format!(" Agent output: {excerpt}.")
            };
            let record = json!({
                "agent": launch.name,
                "executable": executable_path(&launch.executable, copies)
                    .unwrap_or_else(|| launch.executable.clone().into())
                    .to_string_lossy(),
                "arguments": launch.arguments,
                "pid": task_wire.keeper.pid(),
                "error": format!("{error:#}"),
                "exit": exit,
                "stderr": stderr,
                "stderrReadError": stderr_read,
                "discardedStdout": task_wire.discarded.lock().unwrap().trim_end(),
            });
            let message = match harness_log("acp").and_then(|mut file| {
                file.write_all(format!("{record}\n").as_bytes())
                    .map_err(Into::into)
            }) {
                Ok(()) => format!(
                    "{} {error}.{detail} See {} for details, then try again.",
                    launch.name,
                    harness_log_path("acp").display()
                ),
                Err(log_error) => {
                    eprintln!("orx up: ACP failure diagnostics: {record}");
                    format!(
                        "{} {error}.{detail} Could not save the diagnostics: {log_error}.",
                        launch.name
                    )
                }
            };
            (message.clone(), error.context(message))
        } else {
            let message = format!("{} was stopped.", launch.name);
            (message.clone(), anyhow!(message))
        };
        drop(stderr);
        let _ = closed_sender.send(Some(message));
        if let Some(sender) = ready_sender.lock().unwrap().take() {
            let _ = sender.send(Err(startup_error));
        }
    });
    let initialized =
        tokio::time::timeout(system::clock::paced(INITIALIZATION_BOUND), ready_receiver).await;
    match initialized {
        Ok(Ok(Ok((connection, initialized)))) => {
            wire.owner.lock().unwrap()["state"]["initialized"] = initialized.clone();
            wire.persist()?;
            return Ok(Arc::new(Client {
                alphaxiv_signed_in,
                skills,
                launch: definition.clone(),
                configuration_lock: tokio::sync::Mutex::new(()),
                connection,
                initialized,
                io,
                stop: Mutex::new(Some(stop_sender)),
                closed: closed_receiver,
                idle_since: Mutex::new(Some(Instant::now())),
                delegated: client_tools,
                wire,
            }));
        }
        Ok(Ok(Err(error))) => return Err(error),
        Err(_) => {
            let _ = stop_sender.send(Stop::Failure(format!(
                "did not initialize within {} seconds",
                INITIALIZATION_BOUND.as_secs()
            )));
        }
        Ok(Err(_)) => drop(stop_sender),
    }
    bail!("{}", closed_reason(closed_receiver).await?)
}

fn harness_log(name: &str) -> Result<std::fs::File> {
    let path = harness_log_path(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("Could not create {}: {}", parent.display(), e))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&path)
        .map_err(|e| anyhow!("Could not open {}: {}", path.display(), e))
}

fn harness_log_path(name: &str) -> std::path::PathBuf {
    system::paths::data_dir().join(format!("agent-{name}.log"))
}
