#![expect(
    clippy::let_underscore_must_use,
    clippy::map_err_ignore,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]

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

use crate::error::{anyhow, bail, Result};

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
    keeper: crate::keep::KeptHandle,
    exit: watch::Receiver<Option<TerminalExitStatus>>,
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
        let retired = self
            .keeper
            .set_owner(&crate::keep::Owner::Unknown.to_value());
        self.kill().await?;
        retired
    }
}

pub struct Delegated {
    cwd: PathBuf,
    terminals: Mutex<HashMap<String, Arc<Terminal>>>,
    shell_commands: AtomicBool,
    session: Option<(String, String, Option<u16>)>,
}

impl Delegated {
    pub fn new(cwd: &Path) -> Self {
        Self {
            cwd: cwd.to_owned(),
            terminals: Mutex::new(HashMap::new()),
            shell_commands: AtomicBool::new(false),
            session: None,
        }
    }

    /// Whether a command the agent runs in one of orx's terminals has not exited.
    pub fn running_a_terminal(&self) -> bool {
        self.terminals
            .lock()
            .unwrap()
            .values()
            .any(|terminal| terminal.exit.borrow().is_none())
    }

    pub fn set_agent(&self, name: &str) {
        self.shell_commands
            .store(matches!(name, "affogato" | "grok"), Ordering::Relaxed);
    }

    pub fn set_session(&mut self, session_id: &str, harness: &str, port: Option<u16>) {
        self.session = Some((session_id.to_owned(), harness.to_owned(), port));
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
        // A request replayed after a restart finds the command its predecessor started.
        let id = request
            .meta
            .as_ref()
            .and_then(|meta| meta.get(super::wire::REQUEST_META)?.as_str())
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
        // Devin and Grok send shell programs in command rather than executable/args.
        let mut command = if self.shell_commands.load(Ordering::Relaxed) && request.args.is_empty()
        {
            #[cfg(unix)]
            let mut command = crate::process::tokio_command("/bin/sh");
            #[cfg(unix)]
            command.args(["-c", &request.command]);
            #[cfg(windows)]
            let mut command = crate::process::tokio_command("cmd.exe");
            #[cfg(windows)]
            command.args(["/D", "/S", "/C", &request.command]);
            command
        } else {
            // A PATH the agent sends picks its program, relative entries from the cwd.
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
                    crate::local::shell_env::search_in(&paths, &request.command)
                })
                .unwrap_or_else(|| PathBuf::from(&request.command));
            crate::process::tokio_command(program)
        };
        command.args(request.args).current_dir(cwd);
        crate::local::chat::prepare_env(&mut command);
        for variable in request.env {
            command.env(variable.name, variable.value);
        }
        if let Some((session_id, harness, port)) = &self.session {
            crate::local::chat::set_chat_session_env(&mut command, session_id, harness, *port)?;
        }
        let limit = request
            .output_byte_limit
            .unwrap_or(MAX_OUTPUT as u64)
            .min(MAX_OUTPUT as u64) as usize;
        let state = json!({ "limit": limit });
        let (session_id, harness) = self
            .session
            .as_ref()
            .map(|(session, harness, _)| (session.clone(), harness.clone()))
            .unwrap_or_else(|| ("one-shot".into(), "acp".into()));
        let kept = crate::keep::spawn(crate::keep::Keep {
            command: command.as_std(),
            io: crate::keep::Io::Merged,
            retain: crate::keep::Retain::Tail {
                bytes: limit.max(1) as u64,
            },
            owner: crate::keep::Owner::AgentCommand {
                harness,
                session_id,
                command_id: id.clone(),
                state,
            }
            .to_value(),
        })
        .await?;
        self.register(id.clone(), kept, limit);
        Ok(json!({"terminalId": id}))
    }

    pub async fn adopt(&self, keep_id: &str, id: String, state: Value) -> Result<()> {
        let limit: usize = serde_json::from_value(state["limit"].clone())?;
        let kept = crate::keep::attach(keep_id).await?;
        self.register(id, kept, limit);
        Ok(())
    }

    fn register(&self, id: String, mut kept: crate::keep::Kept, limit: usize) {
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
            }),
        );
        tokio::spawn(async move {
            let mut position = pipe.position();
            while let Some((offset, bytes)) = pipe.chunk().await {
                let mut output = output.lock().unwrap();
                output.truncated |= offset > position;
                output.append(&bytes);
                position = offset + bytes.len() as u64;
            }
            let status = keeper.wait().await;
            // Something the command started still held its output when it exited.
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
        });
    }

    pub async fn shutdown(&self) {
        if crate::keep::handing_off() {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What the wire adds to a `terminal/create`; each call is a new request.
    fn stamped(mut params: Value) -> Value {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let request = NEXT.fetch_add(1, Ordering::Relaxed);
        params["_meta"] = json!({ super::super::wire::REQUEST_META: format!("test:{request}") });
        params
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn known_shell_commands_are_scoped_to_their_agents() {
        let delegated = Delegated::new(&std::env::temp_dir());
        let request =
            json!({"sessionId":"s", "command":"printf 'DEVIN_SHELL_OK'; printf ' SECOND'"});
        assert!(delegated
            .request("terminal/create", stamped(request.clone()))
            .await
            .is_err());
        for agent in ["affogato", "grok"] {
            delegated.set_agent(agent);
            let created = delegated
                .request("terminal/create", stamped(request.clone()))
                .await
                .unwrap();
            let params = json!({"terminalId":created["terminalId"]});
            let exit = delegated
                .request("terminal/wait_for_exit", params.clone())
                .await
                .unwrap();
            assert_eq!(exit["exitCode"], 0);
            let output = delegated
                .request("terminal/output", params.clone())
                .await
                .unwrap();
            assert_eq!(output["output"], "DEVIN_SHELL_OK SECOND");
            delegated.request("terminal/release", params).await.unwrap();
        }
    }

    #[tokio::test]
    async fn terminal_arguments_environment_and_cancellation_are_preserved() {
        let mut delegated = Delegated::new(&std::env::temp_dir());
        delegated.set_session("terminal-chat", "acp:test", Some(4901));
        delegated.set_agent("grok");
        let python = if cfg!(windows) { "python" } else { "python3" };
        let created = delegated.request("terminal/create", stamped(json!({"sessionId":"s", "command":python, "args":["-c", "import os,sys;assert os.environ['ORX_CHAT_SESSION_ID']=='terminal-chat';assert os.environ['ORX_CHAT_HARNESS']=='acp:test';assert os.environ['ORX_LOCAL_SESSION']=='1';assert os.environ['ORX_UP_PORT']=='4901';print(sys.argv[1]);print(os.environ['ACP_TEST_VALUE']);sys.stdout.flush();import time;time.sleep(60)", "two words \"quoted\" $(untouched)"], "env":[{"name":"ACP_TEST_VALUE", "value":"native value"}, {"name":"ORX_CHAT_SESSION_ID", "value":"wrong-chat"}]}))).await.unwrap();
        let params = json!({"terminalId":created["terminalId"]});
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let output = delegated
                    .request("terminal/output", params.clone())
                    .await
                    .unwrap();
                if output["output"].as_str().unwrap().contains("native value") {
                    assert!(output.get("exitStatus").is_none());
                    assert!(output["output"]
                        .as_str()
                        .unwrap()
                        .contains("two words \"quoted\" $(untouched)"));
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let wait = delegated.request("terminal/wait_for_exit", params.clone());
        let kill = delegated.request("terminal/kill", params.clone());
        let (exit, killed) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(wait, kill)
        })
        .await
        .unwrap();
        assert_ne!(exit.unwrap()["exitCode"], 0);
        killed.unwrap();
        delegated
            .request("terminal/release", params.clone())
            .await
            .unwrap();
        assert!(delegated.request("terminal/output", params).await.is_err());
    }

    /// The stand-in shadows a real tool, so a lookup on orx's own PATH would run that instead.
    #[tokio::test]
    async fn an_agent_path_picks_the_terminal_program() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-acp-path").unwrap();
        #[cfg(unix)]
        let (command, file, body) = ("sh", "sh", "#!/bin/sh\necho AGENT_PATH_OK\n");
        #[cfg(windows)]
        let (command, file, body) = ("whoami", "whoami.cmd", "@echo AGENT_PATH_OK\r\n");
        let tool = dir.path().join("bin").join(file);
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        #[cfg(unix)]
        orx_test_support::write_executable(&tool, body, 0o755).unwrap();
        #[cfg(windows)]
        std::fs::write(&tool, body).unwrap();

        let delegated = Delegated::new(dir.path());
        let created = delegated
            .request(
                "terminal/create",
                stamped(json!({"sessionId":"s", "command":command, "env":[{"name":"PATH", "value":"bin"}]})),
            )
            .await
            .unwrap();
        let params = json!({"terminalId":created["terminalId"]});
        let exit = delegated
            .request("terminal/wait_for_exit", params.clone())
            .await
            .unwrap();
        assert_eq!(exit["exitCode"], 0);
        let output = delegated.request("terminal/output", params).await.unwrap();
        assert_eq!(output["output"].as_str().unwrap().trim(), "AGENT_PATH_OK");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_release_reaps_descendants() {
        let delegated = Delegated::new(&std::env::temp_dir());
        let created = delegated.request("terminal/create", stamped(json!({"sessionId":"s", "command":"python3", "args":["-c", "import subprocess,sys,time; p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']);print(p.pid,flush=True);time.sleep(60)"]}))).await.unwrap();
        let params = json!({"terminalId":created["terminalId"]});
        let pid: i32 = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let output = delegated
                    .request("terminal/output", params.clone())
                    .await
                    .unwrap();
                if let Ok(pid) = output["output"].as_str().unwrap().trim().parse() {
                    break pid;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        delegated.request("terminal/release", params).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn detached_pipe_does_not_block_exit_or_release() {
        let delegated = Delegated::new(&std::env::temp_dir());
        let created = delegated.request("terminal/create", stamped(json!({"sessionId":"s", "command":"python3", "args":["-c", "import subprocess,sys; p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(5)'], start_new_session=True);print(p.pid,flush=True)"]}))).await.unwrap();
        let params = json!({"terminalId": created["terminalId"]});
        let exit = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            delegated.request("terminal/wait_for_exit", params.clone()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(exit["exitCode"], 0);
        let output = delegated
            .request("terminal/output", params.clone())
            .await
            .unwrap();
        assert_eq!(output["truncated"], true);
        let pid: u32 = output["output"].as_str().unwrap().trim().parse().unwrap();
        crate::local::chat::kill_shell_group(Some(pid));
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            delegated.request("terminal/release", params),
        )
        .await
        .unwrap()
        .unwrap();
        delegated.shutdown().await;
    }

    #[tokio::test]
    async fn terminal_tail_does_not_restore_old_stderr_after_new_stdout() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let script = format!("import sys,socket;sys.stderr.write('old!'*3);sys.stderr.flush();s=socket.create_connection(('127.0.0.1',{}));s.recv(1);sys.stdout.write('new!'*3);sys.stdout.flush()", listener.local_addr().unwrap().port());
        let delegated = Delegated::new(&std::env::temp_dir());
        let created = delegated.request("terminal/create", stamped(json!({"sessionId":"s", "command":super::super::fake_agent_interpreter("python3"), "args":["-c",script], "outputByteLimit":8}))).await.unwrap();
        let params = json!({"terminalId":created["terminalId"]});
        let (mut release, _) = listener.accept().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let output = delegated
                    .request("terminal/output", params.clone())
                    .await
                    .unwrap();
                if output["output"] == "old!old!" {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        release.write_all(b"x").await.unwrap();
        delegated
            .request("terminal/wait_for_exit", params.clone())
            .await
            .unwrap();
        let output = delegated
            .request("terminal/output", params.clone())
            .await
            .unwrap();
        delegated.request("terminal/release", params).await.unwrap();
        assert_eq!(output["output"], "new!new!");
        assert_eq!(output["truncated"], true);
    }

    #[tokio::test]
    async fn commands_are_adopted_with_their_output_and_exit() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for finished in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let script = format!("import socket;s=socket.create_connection(('127.0.0.1',{}));s.recv(1);print('COMMAND_ADOPTED',end='',flush=True)", listener.local_addr().unwrap().port());
            let mut original = Delegated::new(&std::env::temp_dir());
            original.set_session("s", "acp:command-adopt", None);
            let python = super::super::fake_agent_interpreter("python3");
            let created = original
                .request(
                    "terminal/create",
                    stamped(json!({"sessionId":"s", "command":python, "args":["-c", script]})),
                )
                .await
                .unwrap();
            let id = created["terminalId"].as_str().unwrap().to_owned();
            let params = json!({"terminalId":id});
            let (mut release, _) = listener.accept().await.unwrap();
            let keeper = original.terminals.lock().unwrap()[&id].keeper.clone();
            keeper.detach();
            if finished {
                release.write_all(b"x").await.unwrap();
                tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    release.read_to_end(&mut Vec::new()),
                )
                .await
                .unwrap()
                .unwrap();
            }
            let owner: Value = serde_json::from_slice(
                &std::fs::read(crate::keep::root().join(keeper.id()).join("owner.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(owner["harness"], "acp:command-adopt");
            assert_eq!(owner["sessionId"], "s");
            let successor = Delegated::new(&std::env::temp_dir());
            successor
                .adopt(keeper.id(), id, owner["state"].clone())
                .await
                .unwrap();
            if !finished {
                assert!(successor.running_a_terminal());
                release.write_all(b"x").await.unwrap();
            }
            let exit = successor
                .request("terminal/wait_for_exit", params.clone())
                .await
                .unwrap();
            assert_eq!(exit["exitCode"], 0);
            let output = successor
                .request("terminal/output", params.clone())
                .await
                .unwrap();
            assert_eq!(output["output"], "COMMAND_ADOPTED");
            successor.request("terminal/release", params).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_replayed_create_finds_the_command_its_predecessor_started() {
        let mut original = Delegated::new(&std::env::temp_dir());
        original.set_session("s", "acp:create-replay", None);
        let request = stamped(
            json!({"sessionId":"s", "command":super::super::fake_agent_interpreter("python3"), "args":["-c", "import time;time.sleep(60)"]}),
        );
        let created = original
            .request("terminal/create", request.clone())
            .await
            .unwrap();
        let id = created["terminalId"].as_str().unwrap().to_owned();
        let keeper = original.terminals.lock().unwrap()[&id].keeper.clone();
        keeper.detach();
        let owner: Value = serde_json::from_slice(
            &std::fs::read(crate::keep::root().join(keeper.id()).join("owner.json")).unwrap(),
        )
        .unwrap();

        let mut successor = Delegated::new(&std::env::temp_dir());
        successor.set_session("s", "acp:create-replay", None);
        successor
            .adopt(
                keeper.id(),
                owner["commandId"].as_str().unwrap().to_owned(),
                owner["state"].clone(),
            )
            .await
            .unwrap();
        let replayed = successor.request("terminal/create", request).await.unwrap();

        let started = std::fs::read_dir(crate::keep::root())
            .unwrap()
            .filter_map(|entry| std::fs::read(entry.ok()?.path().join("owner.json")).ok())
            .filter(|owner| String::from_utf8_lossy(owner).contains("acp:create-replay"))
            .count();
        assert_eq!(replayed["terminalId"], created["terminalId"]);
        assert_eq!(started, 1);
        successor
            .request("terminal/release", json!({"terminalId": id}))
            .await
            .unwrap();
    }

    #[test]
    fn output_keeps_a_bounded_utf8_tail() {
        let mut output = Output {
            bytes: Vec::new(),
            limit: 5,
            truncated: false,
        };
        output.append("hello café".as_bytes());
        assert!(output.truncated);
        assert_eq!(output.text(), "café");
        output.append("世界".as_bytes());
        assert_eq!(output.text(), "界");
        output.limit = 0;
        output.append(b"anything");
        assert_eq!(output.text(), "");
    }
}
