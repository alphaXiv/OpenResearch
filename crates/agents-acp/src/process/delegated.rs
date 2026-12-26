use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::v1::{
    CreateTerminalRequest, ReadTextFileRequest, TerminalExitStatus, TerminalOutputResponse,
    WriteTextFileRequest,
};
use serde_json::{json, Value};
use tokio::sync::watch;

use agents_contract::{SessionHost, SessionNote};
use system::error::{anyhow, bail, Result};

const MAX_OUTPUT: usize = 1024 * 1024;

struct Output {
    bytes: Vec<u8>,
    limit: usize,
    truncated: bool,
}

impl Output {
    fn append(&mut self, bytes: &[u8]) {
        let excess = (self.bytes.len() + bytes.len()).saturating_sub(self.limit);
        if excess > 0 {
            self.truncated = true;
            let discard = excess.min(self.bytes.len());
            self.bytes.drain(..discard);
            self.bytes.extend_from_slice(&bytes[excess - discard..]);
        } else {
            self.bytes.extend_from_slice(bytes);
        }
    }

    fn text(&self) -> String {
        let start = self
            .bytes
            .iter()
            .position(|byte| byte & 0xc0 != 0x80)
            .unwrap_or(self.bytes.len());
        let mut text = String::from_utf8_lossy(&self.bytes[start..]).into_owned();
        let mut start = text.len().saturating_sub(self.limit);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text.drain(..start);
        text
    }
}

struct Terminal {
    output: Arc<Mutex<Output>>,
    keeper: keep::KeptHandle,
    exit: watch::Receiver<Option<TerminalExitStatus>>,
    description: String,
    started: i64,
}

impl Terminal {
    async fn wait(&self) -> Result<Value> {
        let mut exit = self.exit.clone();
        exit.wait_for(Option::is_some)
            .await
            .map_err(|_| anyhow!("Terminal ended without an exit status"))?;
        let status = exit
            .borrow()
            .clone()
            .ok_or_else(|| anyhow!("Terminal has no exit status"))?;
        Ok(serde_json::to_value(status)?)
    }

    async fn kill(&self) -> Result<()> {
        self.keeper.stop(std::time::Duration::from_secs(5)).await;
        self.wait().await?;
        Ok(())
    }
    async fn release(&self) -> Result<()> {
        let retired = self.keeper.set_owner(&keep::Owner::Unknown.to_value());
        self.kill().await?;
        retired
    }
}

pub struct Delegated {
    cwd: PathBuf,
    terminals: Mutex<HashMap<String, Arc<Terminal>>>,
    shell_commands: AtomicBool,
    report_tasks: bool,
    session: Option<(String, String, Arc<dyn SessionHost>)>,
}

impl Delegated {
    pub fn new(cwd: &Path) -> Self {
        Self {
            cwd: cwd.to_owned(),
            terminals: Mutex::new(HashMap::new()),
            shell_commands: AtomicBool::new(false),
            report_tasks: false,
            session: None,
        }
    }

    pub fn running_a_terminal(&self) -> bool {
        self.terminals
            .lock()
            .unwrap()
            .values()
            .any(|terminal| terminal.exit.borrow().is_none())
    }

    pub fn background_tasks(&self) -> Vec<(String, String, i64)> {
        let mut tasks: Vec<_> = self
            .terminals
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, terminal)| terminal.exit.borrow().is_none())
            .map(|(id, terminal)| (id.clone(), terminal.description.clone(), terminal.started))
            .collect();
        tasks.sort_by_key(|(_, _, started)| *started);
        tasks
    }

    pub fn task_output(&self, id: &str) -> Option<String> {
        self.terminals.lock().unwrap().get(id).map(|terminal| {
            let output = terminal.output.lock().unwrap().text();
            let start = output.ceil_char_boundary(output.len().saturating_sub(8192));
            output[start..].to_owned()
        })
    }

    pub fn task_status(&self, id: &str) -> Option<bool> {
        self.terminals
            .lock()
            .unwrap()
            .get(id)
            .map(|terminal| terminal.exit.borrow().is_none())
    }

    pub async fn stop_task(&self, id: &str) -> Result<bool> {
        let terminal = self.terminals.lock().unwrap().get(id).cloned();
        let Some(terminal) = terminal.filter(|terminal| terminal.exit.borrow().is_none()) else {
            return Ok(false);
        };
        terminal.kill().await?;
        Ok(true)
    }

    pub async fn interrupt_background(&self) -> bool {
        let terminals: Vec<_> = self
            .terminals
            .lock()
            .unwrap()
            .values()
            .filter(|terminal| terminal.exit.borrow().is_none())
            .cloned()
            .collect();
        let mut stopped = false;
        for terminal in terminals {
            match terminal.kill().await {
                Ok(()) => stopped = true,
                Err(error) => eprintln!("orx up: could not stop ACP terminal: {error:#}"),
            }
        }
        stopped
    }

    pub fn set_agent(&self, name: &str) {
        if matches!(name, "affogato" | "grok" | "kiro-cli") {
            self.shell_commands.store(true, Ordering::Relaxed);
        }
    }

    pub fn set_session(
        &mut self,
        session_id: &str,
        definition: &super::native::Definition,
        events: Arc<dyn SessionHost>,
    ) {
        self.report_tasks = super::native::supports_background(definition);
        self.session = Some((session_id.to_owned(), definition.id.clone(), events));
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        match method {
            "fs/read_text_file" => {
                let request: ReadTextFileRequest = serde_json::from_value(params)?;
                absolute(&request.path)?;
                if request.line == Some(0) {
                    bail!("File line numbers start at 1");
                }
                let content = tokio::fs::read_to_string(&request.path).await?;
                let content = if request.line.is_none() && request.limit.is_none() {
                    content
                } else {
                    content
                        .split_inclusive('\n')
                        .skip(request.line.unwrap_or(1).saturating_sub(1) as usize)
                        .take(
                            request
                                .limit
                                .map(|limit| limit as usize)
                                .unwrap_or(usize::MAX),
                        )
                        .collect()
                };
                Ok(json!({"content": content}))
            }
            "fs/write_text_file" => {
                let request: WriteTextFileRequest = serde_json::from_value(params)?;
                absolute(&request.path)?;
                tokio::fs::write(&request.path, request.content).await?;
                Ok(json!({}))
            }
            "terminal/create" => {
                let request: CreateTerminalRequest = serde_json::from_value(params)?;
                self.create(request).await
            }
            "terminal/output" | "terminal/wait_for_exit" | "terminal/kill" | "terminal/release" => {
                let id = params["terminalId"]
                    .as_str()
                    .ok_or_else(|| anyhow!("Missing terminal ID"))?;
                let terminal = self
                    .terminals
                    .lock()
                    .unwrap()
                    .get(id)
                    .cloned()
                    .ok_or_else(|| anyhow!("Unknown terminal in this ACP session"))?;
                match method {
                    "terminal/output" => {
                        let output = terminal.output.lock().unwrap();
                        Ok(serde_json::to_value(
                            TerminalOutputResponse::new(output.text(), output.truncated)
                                .exit_status(terminal.exit.borrow().clone()),
                        )?)
                    }
                    "terminal/wait_for_exit" => terminal.wait().await,
                    "terminal/kill" => {
                        terminal.kill().await?;
                        Ok(json!({}))
                    }
                    _ => {
                        terminal.release().await?;
                        self.terminals.lock().unwrap().remove(id);
                        Ok(json!({}))
                    }
                }
            }
            _ => bail!("Unsupported ACP client method"),
        }
    }

    async fn create(&self, request: CreateTerminalRequest) -> Result<Value> {
        let id = request
            .meta
            .as_ref()
            .and_then(|meta| meta.get(super::session::REQUEST_META)?.as_str())
            .ok_or_else(|| anyhow!("Terminal request has no identity"))?
            .to_owned();
        if self.terminals.lock().unwrap().contains_key(&id) {
            return Ok(json!({"terminalId": id}));
        }
        let cwd = request.cwd.as_deref().unwrap_or(&self.cwd);
        absolute(cwd)?;
        if request.command.is_empty() {
            bail!("Terminal command must not be empty");
        }
        let mut command = if self.shell_commands.load(Ordering::Relaxed) && request.args.is_empty()
        {
            #[cfg(unix)]
            let mut command = system::process::tokio_command("/bin/sh");
            #[cfg(unix)]
            command.args(["-c", &request.command]);
            #[cfg(windows)]
            let mut command = system::process::tokio_command("cmd.exe");
            #[cfg(windows)]
            command.args(["/D", "/S", "/C", &request.command]);
            command
        } else {
            let bare = !request.command.contains(['/', '\\']);
            let is_path =
                |name: &str| name == "PATH" || cfg!(windows) && name.eq_ignore_ascii_case("PATH");
            let program = request
                .env
                .iter()
                .rfind(|variable| bare && is_path(&variable.name))
                .and_then(|path| {
                    let dirs = std::env::split_paths(&path.value).map(|dir| cwd.join(dir));
                    let paths = std::env::join_paths(dirs).ok()?;
                    system::shell_env::search_in(&paths, &request.command)
                })
                .unwrap_or_else(|| PathBuf::from(&request.command));
            system::process::tokio_command(program)
        };
        command.args(&request.args).current_dir(cwd);
        agents_shared::prepare_env(&mut command);
        for variable in request.env {
            command.env(variable.name, variable.value);
        }
        if let Some((_, _, events)) = &self.session {
            events.prepare_command(&mut command).await?;
        }
        let limit = request
            .output_byte_limit
            .unwrap_or(MAX_OUTPUT as u64)
            .min(MAX_OUTPUT as u64) as usize;
        let state = json!({ "limit": limit });
        let description = std::iter::once(request.command.as_str())
            .chain(request.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let (session_id, harness) = self
            .session
            .as_ref()
            .map(|(session, harness, _)| (session.clone(), harness.clone()))
            .unwrap_or_else(|| ("one-shot".into(), "acp".into()));
        let kept = keep::spawn(keep::Keep {
            command: command.as_std(),
            io: keep::Io::Merged,
            retain: keep::Retain::Tail {
                bytes: limit.max(1) as u64,
            },
            owner: keep::Owner::AgentCommand {
                harness,
                session_id,
                command_id: id.clone(),
                state,
            }
            .to_value(),
        })
        .await?;
        self.register(id.clone(), kept, limit, description);
        Ok(json!({"terminalId": id}))
    }

    pub async fn adopt(&self, keep_id: &str, id: String, state: Value) -> Result<()> {
        let limit: usize = serde_json::from_value(state["limit"].clone())?;
        let kept = keep::attach(keep_id).await?;
        self.register(id, kept, limit, String::new());
        Ok(())
    }

    fn register(&self, id: String, mut kept: keep::Kept, limit: usize, description: String) {
        let keeper = kept.handle();
        keeper.close_stdin();
        let output = Arc::new(Mutex::new(Output {
            bytes: Vec::new(),
            limit,
            truncated: keeper.start() > 0,
        }));
        let mut pipe = kept.take_stdout().expect("keeper stdout");
        let (exit_sender, exit) = watch::channel(None);
        self.terminals.lock().unwrap().insert(
            id,
            Arc::new(Terminal {
                output: output.clone(),
                keeper: keeper.clone(),
                exit,
                description,
                started: system::now_ms(),
            }),
        );
        let events = self
            .session
            .as_ref()
            .filter(|_| self.report_tasks)
            .map(|(_, _, events)| events.clone());
        if let Some(events) = &events {
            events.notify(SessionNote::BackgroundChanged);
        }
        tokio::spawn(async move {
            let mut position = pipe.position();
            while let Some((offset, bytes)) = pipe.chunk().await {
                let mut output = output.lock().unwrap();
                output.truncated |= offset > position;
                output.append(&bytes);
                position = offset + bytes.len() as u64;
            }
            let status = keeper.wait().await;
            output.lock().unwrap().truncated |= status.unfinished_output;
            let status = TerminalExitStatus::new()
                .exit_code(status.code.map(|code| code as u32))
                .signal(
                    status
                        .signal
                        .map(|signal| signal.to_string())
                        .or(status.reason),
                );
            let _ = exit_sender.send(Some(status));
            if let Some(events) = events {
                events.notify(SessionNote::BackgroundChanged);
            }
        });
    }

    pub async fn shutdown(&self) {
        if keep::handing_off() {
            return;
        }
        let terminals = std::mem::take(&mut *self.terminals.lock().unwrap());
        for terminal in terminals.into_values() {
            if let Err(error) = terminal.release().await {
                eprintln!(
                    "orx up: could not release ACP terminal {}: {error}",
                    terminal.keeper.id()
                );
            }
        }
    }
}

fn absolute(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        bail!("ACP file and working-directory paths must be absolute");
    }
    Ok(())
}
