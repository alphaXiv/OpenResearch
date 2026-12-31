use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{mpsc, watch};

use super::{apply_resize, close_socket, send_terminal_error, Server, DEFAULT_PTY_SIZE};
use keeper_client::{
    self, Exit, Io, Keep, Kept, KeptHandle, KeptStdin, KeptStdout, Liveness, Owner, Record, Retain,
};
use store::Store;
use system::error::{anyhow, Result};
use system::holds::{Hold, PendingSession, SessionKind};

const SCROLLBACK: usize = 2 << 20;
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Terminals {
    live: Mutex<HashMap<String, Arc<Terminal>>>,
    ended: Mutex<HashMap<String, Value>>,
    opening: tokio::sync::Mutex<()>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalState {
    project_id: String,
    session_id: Option<String>,
    cols: u16,
    rows: u16,
    cwd: String,
}

struct Terminal {
    project_id: String,
    session_id: Option<String>,
    handle: KeptHandle,
    input: tokio::sync::Mutex<KeptStdin>,
    view: Mutex<View>,
    answered_until: u64,
}

#[derive(Default)]
struct View {
    scrollback: VecDeque<u8>,
    viewer: Option<Viewer>,
    viewers: u64,
    cursor_query: bool,
    held: Vec<u8>,
    exit: Option<Exit>,
}

struct Viewer {
    generation: u64,
    frames: mpsc::Sender<Frame>,
    replaced: watch::Sender<()>,
}

enum Frame {
    Output(Vec<u8>),
    Exit(Exit),
}

enum Opened {
    Live(Arc<Terminal>, Subscription),
    Ended(Value),
}

struct Subscription {
    generation: u64,
    replay: Vec<u8>,
    exit: Option<Exit>,
    frames: mpsc::Receiver<Frame>,
}

impl Terminals {
    pub(super) async fn serve(
        &self,
        state: &Server,
        mut socket: WebSocket,
        project_id: String,
        session_id: Option<String>,
        id: String,
        shell: (String, Vec<String>),
    ) {
        match self
            .open_unless_moving(state, &project_id, session_id, &id, shell)
            .await
        {
            Ok(Opened::Live(terminal, subscription)) => terminal.view(socket, subscription).await,
            Ok(Opened::Ended(message)) => {
                let _ = socket.send(Message::Text(message.to_string().into())).await;
                close_socket(&mut socket).await;
            }
            Err(error) => send_terminal_error(&mut socket, error).await,
        }
    }

    async fn open_unless_moving(
        &self,
        state: &Server,
        project_id: &str,
        session_id: Option<String>,
        id: &str,
        shell: (String, Vec<String>),
    ) -> Result<Opened> {
        let moving = |state: &Server| {
            state
                .lifecycle
                .reject_if_moving()
                .map_err(|error| anyhow!(error.1))
        };
        moving(state)?;
        let _data = state.lifecycle.data_dir_gate.lock().await;
        moving(state)?;
        let admit = || {
            let admission = state
                .lifecycle
                .admit_project(project_id)
                .map_err(|error| anyhow!(error.1))?;
            if session_id
                .as_deref()
                .is_some_and(|id| state.chat.is_deleting(id))
            {
                return Err(anyhow!("This chat is being deleted."));
            }
            Ok(admission)
        };
        self.open(project_id, session_id.clone(), id, shell, admit)
            .await
    }

    async fn open<A>(
        &self,
        project_id: &str,
        session_id: Option<String>,
        id: &str,
        shell: (String, Vec<String>),
        admit: impl FnOnce() -> Result<A>,
    ) -> Result<Opened> {
        let _opening = self.opening.lock().await;
        let _admitted = admit()?;
        if let Some(message) = self.ended.lock().unwrap().get(id) {
            return Ok(Opened::Ended(message.clone()));
        }
        let existing = self.live.lock().unwrap().get(id).cloned();
        if let Some(terminal) = existing {
            if terminal.project_id != project_id {
                return Err(anyhow!("This terminal belongs to another project."));
            }
            if terminal.session_id == session_id {
                let subscription = terminal.subscribe();
                return Ok(Opened::Live(terminal, subscription));
            }
            self.live.lock().unwrap().remove(id);
            terminal.handle.stop(STOP_TIMEOUT).await;
        }

        let root = {
            let project_id = project_id.to_string();
            let session_id = session_id.clone();
            tokio::task::spawn_blocking(move || {
                super::project_terminal_root(&project_id, session_id.as_deref())
            })
            .await
            .map_err(|error| anyhow!("Could not find the terminal's folder: {error}"))??
        };
        let (terminal, output) = spawn(id, project_id, session_id, root, shell).await?;
        // Subscribed before any output, so the page that started the shell answers its first
        // cursor query.
        let subscription = terminal.subscribe();
        tokio::spawn(pump(Arc::downgrade(&terminal), output));
        self.live
            .lock()
            .unwrap()
            .insert(id.to_string(), terminal.clone());
        Ok(Opened::Live(terminal, subscription))
    }

    pub(super) async fn close(&self, project_id: &str, id: &str) -> bool {
        let opening = self.opening.lock().await;
        let terminal = {
            let mut live = self.live.lock().unwrap();
            match live.get(id) {
                Some(terminal) if terminal.project_id != project_id => return false,
                Some(_) => live.remove(id),
                None => None,
            }
        };
        self.ended.lock().unwrap().remove(id);
        drop(opening);
        if let Some(terminal) = terminal {
            terminal.handle.stop(STOP_TIMEOUT).await;
        }
        true
    }

    pub(super) async fn close_where(&self, matches: impl Fn(&str, Option<&str>) -> bool) {
        let opening = self.opening.lock().await;
        let closing: Vec<_> = {
            let mut live = self.live.lock().unwrap();
            let ids: Vec<_> = live
                .iter()
                .filter(|(_, terminal)| {
                    matches(&terminal.project_id, terminal.session_id.as_deref())
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| live.remove(id)).collect()
        };
        drop(opening);
        futures::future::join_all(
            closing
                .iter()
                .map(|terminal| terminal.handle.stop(STOP_TIMEOUT)),
        )
        .await;
    }

    pub(super) async fn adopt(&self, entries: Vec<keeper_client::Entry>) {
        for entry in entries {
            let Record::Known(Owner::Terminal { terminal_id, state }) = entry.owner else {
                continue;
            };
            if entry.liveness == Liveness::Unknown {
                continue;
            }
            if entry.liveness == Liveness::Dead {
                if entry.exit.as_ref().and_then(|exit| exit.reason.as_deref()) != Some("stopped") {
                    let message = entry
                        .exit
                        .as_ref()
                        .map_or_else(|| json!({ "type": "gone" }), exit_message);
                    self.ended.lock().unwrap().insert(terminal_id, message);
                }
                if let Err(error) = keeper_client::remove(&entry.id) {
                    eprintln!("orx up: {error:#}");
                }
                continue;
            }
            let kept = match keeper_client::attach(&entry.id).await {
                Ok(kept) => kept,
                Err(error) => {
                    eprintln!("orx up: could not reattach terminal {terminal_id}: {error:#}");
                    let gone = json!({ "type": "gone" });
                    self.ended.lock().unwrap().insert(terminal_id, gone);
                    continue;
                }
            };
            let state = match serde_json::from_value::<TerminalState>(state) {
                Ok(state) => state,
                Err(error) => {
                    eprintln!("orx up: stopping terminal {terminal_id} with an unreadable record: {error}");
                    kept.handle().stop(STOP_TIMEOUT).await;
                    continue;
                }
            };
            let (project_id, session_id) = (state.project_id.clone(), state.session_id.clone());
            let owned = tokio::task::spawn_blocking(move || owner_exists(&project_id, session_id))
                .await
                .map_err(|error| anyhow!("{error}"))
                .and_then(|result| result);
            match owned {
                Ok(false) => {
                    kept.handle().stop(STOP_TIMEOUT).await;
                    continue;
                }
                Err(error) => {
                    eprintln!("orx up: keeping terminal {terminal_id}; could not check its project: {error:#}")
                }
                Ok(true) => {}
            }
            let answered_until = kept.handle().next();
            let (terminal, output) =
                Terminal::new(kept, state.project_id, state.session_id, answered_until);
            tokio::spawn(pump(Arc::downgrade(&terminal), output));
            self.live.lock().unwrap().insert(terminal_id, terminal);
        }
    }

    pub(super) async fn shutdown(&self) {
        if keeper_client::handing_off() {
            self.release();
            return;
        }
        self.close_where(|_, _| true).await;
    }

    fn release(&self) {
        for (_, terminal) in self.live.lock().unwrap().drain() {
            terminal.handle.detach();
        }
    }
}

fn owner_exists(project_id: &str, session_id: Option<String>) -> Result<bool> {
    let store = Store::open()?;
    if ::projects::get_local_project(&store, project_id)?.is_none() {
        return Ok(false);
    }
    Ok(match session_id {
        Some(id) => crate::OWNERS
            .chats
            .get_chat_session(&store, &id)?
            .is_some_and(|session| session.project_id == project_id),
        None => true,
    })
}

async fn spawn(
    id: &str,
    project_id: &str,
    session_id: Option<String>,
    root: PathBuf,
    (shell, args): (String, Vec<String>),
) -> Result<(Arc<Terminal>, KeptStdout)> {
    let mut command = system::process::command(&shell);
    command.args(args).current_dir(&root);
    for (key, value) in super::terminal_env() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    system::shell_env::offer_desktop_ssh_agent(&mut command).await;
    let (cols, rows) = (DEFAULT_PTY_SIZE.cols, DEFAULT_PTY_SIZE.rows);
    let state = TerminalState {
        project_id: project_id.to_string(),
        session_id: session_id.clone(),
        cols,
        rows,
        cwd: root.to_string_lossy().into_owned(),
    };
    let owner = Owner::Terminal {
        terminal_id: id.to_string(),
        state: serde_json::to_value(state)?,
    };
    let kept = keeper_client::spawn(Keep {
        command: &command,
        io: Io::Pty { cols, rows },
        retain: Retain::Tail {
            bytes: SCROLLBACK as u64,
        },
        owner: owner.to_value(),
    })
    .await
    .map_err(|error| anyhow!("Could not start {shell} in {}: {error}", root.display()))?;
    let answered_until = if cfg!(windows) {
        kept.handle().next()
    } else {
        0
    };
    Ok(Terminal::new(
        kept,
        project_id.to_string(),
        session_id,
        answered_until,
    ))
}

impl Terminal {
    fn new(
        mut kept: Kept,
        project_id: String,
        session_id: Option<String>,
        answered_until: u64,
    ) -> (Arc<Self>, KeptStdout) {
        let input = kept.take_stdin().expect("a new attachment has its stdin");
        let output = kept.take_stdout().expect("a new attachment has its stdout");
        let terminal = Arc::new(Self {
            project_id,
            session_id,
            answered_until,
            handle: kept.handle(),
            input: tokio::sync::Mutex::new(input),
            view: Mutex::default(),
        });
        (terminal, output)
    }

    async fn write(&self, bytes: &[u8]) {
        let mut input = self.input.lock().await;
        self.view.lock().unwrap().cursor_query = false;
        let _ = input.write_all(bytes).await;
    }

    async fn output(&self, offset: u64, bytes: Vec<u8>) {
        let (viewer, answer) = {
            let mut view = self.view.lock().unwrap();
            let scan = scan_queries(&mut view.held, offset, &bytes, self.answered_until);
            view.cursor_query |= scan.asked;
            view.scrollback.extend(&scan.shown);
            let excess = view.scrollback.len().saturating_sub(SCROLLBACK);
            view.scrollback.drain(..excess);
            match &view.viewer {
                Some(viewer) => {
                    let _ = viewer.frames.try_send(Frame::Output(scan.live));
                    let replaced = viewer.replaced.subscribe();
                    (Some((viewer.frames.clone(), replaced)), false)
                }
                None => (None, std::mem::take(&mut view.cursor_query)),
            }
        };
        if let Some((frames, mut replaced)) = viewer {
            tokio::select! {
                _ = frames.reserve() => {}
                _ = replaced.changed() => {}
            }
        }
        if answer {
            self.write(b"\x1b[1;1R").await;
        }
    }

    async fn exited(&self, exit: Exit) {
        {
            let mut view = self.view.lock().unwrap();
            view.exit = Some(exit.clone());
            if let Some(viewer) = &view.viewer {
                let _ = viewer.frames.try_send(Frame::Exit(exit));
            }
        }
        self.handle.stop(STOP_TIMEOUT).await;
    }

    fn subscribe(&self) -> Subscription {
        let (sender, frames) = mpsc::channel(64);
        let mut view = self.view.lock().unwrap();
        view.viewers += 1;
        let generation = view.viewers;
        view.viewer = Some(Viewer {
            generation,
            frames: sender,
            replaced: watch::Sender::new(()),
        });
        let mut replay: Vec<u8> = view.scrollback.iter().copied().collect();
        if view.cursor_query {
            replay.extend_from_slice(CURSOR_QUERY);
        }
        Subscription {
            generation,
            replay,
            exit: view.exit.clone(),
            frames,
        }
    }

    async fn view(&self, mut socket: WebSocket, subscription: Subscription) {
        let Subscription {
            generation,
            replay,
            exit,
            mut frames,
        } = subscription;
        if replay.is_empty() || socket.send(Message::Binary(replay.into())).await.is_ok() {
            match exit {
                Some(exit) => send_exit(&mut socket, &exit).await,
                None => self.relay(&mut socket, &mut frames).await,
            }
        }
        self.unsubscribe(generation).await;
    }

    async fn relay(&self, socket: &mut WebSocket, frames: &mut mpsc::Receiver<Frame>) {
        loop {
            tokio::select! {
                frame = frames.recv() => match frame {
                    Some(Frame::Output(bytes)) => {
                        if socket.send(Message::Binary(bytes.into())).await.is_err() {
                            return;
                        }
                    }
                    Some(Frame::Exit(exit)) => return send_exit(socket, &exit).await,
                    None => {
                        let elsewhere = json!({ "type": "elsewhere" }).to_string();
                        let _ = socket.send(Message::Text(elsewhere.into())).await;
                        return close_socket(socket).await;
                    }
                },
                message = socket.recv() => match message {
                    Some(Ok(Message::Binary(bytes))) => self.write(&bytes).await,
                    Some(Ok(Message::Text(text))) => {
                        let mut size = DEFAULT_PTY_SIZE;
                        if apply_resize(&mut size, &text) {
                            self.handle.resize(size.cols, size.rows);
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                    Some(Ok(_)) => {}
                },
            }
        }
    }

    async fn unsubscribe(&self, generation: u64) {
        let answer = {
            let mut view = self.view.lock().unwrap();
            if view
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.generation == generation)
            {
                view.viewer = None;
                std::mem::take(&mut view.cursor_query)
            } else {
                false
            }
        };
        if answer {
            self.write(b"\x1b[1;1R").await;
        }
    }
}

fn cursor_query(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(CURSOR_QUERY.len())
        .position(|window| window == CURSOR_QUERY)
}

struct Scan {
    shown: Vec<u8>,
    live: Vec<u8>,
    asked: bool,
}

fn scan_queries(held: &mut Vec<u8>, offset: u64, bytes: &[u8], answered_until: u64) -> Scan {
    let mut at_offset = offset - held.len() as u64;
    let joined = [std::mem::take(held).as_slice(), bytes].concat();
    let mut scan = Scan {
        shown: Vec::with_capacity(joined.len()),
        live: Vec::with_capacity(joined.len()),
        asked: false,
    };
    let mut rest = &joined[..];
    while let Some(at) = cursor_query(rest) {
        scan.shown.extend_from_slice(&rest[..at]);
        scan.live.extend_from_slice(&rest[..at]);
        // A query answered twice reaches the shell as input, which ConPTY reads as F3.
        if at_offset + at as u64 >= answered_until {
            scan.asked = true;
            scan.live.extend_from_slice(CURSOR_QUERY);
        }
        at_offset += (at + CURSOR_QUERY.len()) as u64;
        rest = &rest[at + CURSOR_QUERY.len()..];
    }
    let partial = (1..CURSOR_QUERY.len())
        .rev()
        .find(|&len| rest.ends_with(&CURSOR_QUERY[..len]))
        .unwrap_or(0);
    let (whole, start) = rest.split_at(rest.len() - partial);
    scan.shown.extend_from_slice(whole);
    scan.live.extend_from_slice(whole);
    *held = start.to_vec();
    scan
}

async fn pump(terminal: Weak<Terminal>, mut output: KeptStdout) {
    let _held = terminal.upgrade().map(|terminal| {
        Hold::session(PendingSession::in_project(
            SessionKind::Terminal,
            &terminal.project_id,
        ))
    });
    let exit = loop {
        let Some(handle) = terminal.upgrade().map(|terminal| terminal.handle.clone()) else {
            return;
        };
        tokio::select! {
            biased;
            chunk = output.chunk() => match chunk {
                Some((offset, bytes)) => match terminal.upgrade() {
                    Some(terminal) => terminal.output(offset, bytes).await,
                    None => return,
                },
                None => break handle.wait().await,
            },
            exit = handle.wait() => break exit,
        }
    };
    if let Some(terminal) = terminal.upgrade() {
        terminal.exited(exit).await;
    }
}

fn exit_message(exit: &Exit) -> Value {
    let code = exit
        .code
        .or(exit.signal.map(|signal| 128 + signal))
        .filter(|_| exit.reason.is_none());
    match code {
        Some(code) => json!({ "type": "exit", "code": code }),
        None => json!({ "type": "gone" }),
    }
}

async fn send_exit(socket: &mut WebSocket, exit: &Exit) {
    let message = exit_message(exit).to_string();
    let _ = socket.send(Message::Text(message.into())).await;
    close_socket(socket).await;
}
