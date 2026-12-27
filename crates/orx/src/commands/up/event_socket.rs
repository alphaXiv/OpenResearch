use std::collections::hash_map::Entry;
use std::future::Future;

use axum::body::Body;
use futures::{SinkExt as _, StreamExt as _, TryStreamExt as _};
use remote::events::frames::{ClientFrame, ServerFrame};
use remote::events::relay::relay;
use remote::gateway::RemoteSession;
use system::clock::paced;
use tokio::sync::mpsc::error::SendError;
use tokio::task::JoinHandle;
use tokio::time::{interval_at, Instant, MissedTickBehavior};
use tower::ServiceExt as _;

use super::api_v2::{EventClient, EventClients};
use super::event_stream::{self, TaggedEvent};
use super::*;

const LOCAL: &str = "local";
const CLIENT_FRAME_LIMIT: usize = 64 * 1024 * 1024;

type Frames = mpsc::Sender<ServerFrame>;
type Relayed = std::result::Result<(), SendError<ServerFrame>>;

struct Task(JoinHandle<Relayed>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) async fn events(State(state): State<Server>, ws: WebSocketUpgrade) -> Response {
    let workspaces = server::routes::workspaces()
        .layer(middleware::from_fn_with_state(
            state.clone(),
            pictures::keep,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), uploads::hold))
        .layer(middleware::from_fn(track_active))
        .with_state(state.clone());
    upgrade(
        state.runs.event_client(),
        ws,
        std::future::pending(),
        Some(workspaces),
        move |id, machine, prefixes, frames| {
            let state = state.clone();
            tokio::spawn(async move {
                if machine == LOCAL {
                    return local(state, id, prefixes, frames).await;
                }
                match state.remote_sessions.session(&machine).await {
                    Ok(session) => tokio::select! {
                        biased;
                        () = session.closed() => frames.send(ServerFrame::Down { id }).await,
                        relayed = relay(session.clone(), id, frames.clone()) => relayed,
                    },
                    Err(error) => {
                        eprintln!("orx up: no events from machine {machine}: {error}");
                        frames.send(ServerFrame::Down { id }).await
                    }
                }
            })
        },
    )
}

pub(crate) fn gateway_events(
    clients: &EventClients,
    session: Arc<RemoteSession>,
    ws: WebSocketUpgrade,
) -> Response {
    let open = session.clone();
    let closed = async move { open.closed().await };
    upgrade(
        clients.admit(),
        ws,
        closed,
        None,
        move |id, machine, _, frames| {
            let session = session.clone();
            tokio::spawn(async move {
                if machine == LOCAL {
                    relay(session, id, frames).await
                } else {
                    frames.send(ServerFrame::Down { id }).await
                }
            })
        },
    )
}

fn upgrade(
    client: Result<EventClient>,
    ws: WebSocketUpgrade,
    closed: impl Future<Output = ()> + Send + 'static,
    workspaces: Option<Router>,
    subscribe: impl Fn(u64, String, bool, Frames) -> JoinHandle<Relayed> + Send + Sync + 'static,
) -> Response {
    let Ok(client) = client else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(CLIENT_FRAME_LIMIT)
        .max_frame_size(CLIENT_FRAME_LIMIT)
        .on_upgrade(move |socket| async move {
            let _client = client;
            tokio::select! {
                biased;
                () = closed => {}
                () = serve(socket, workspaces, subscribe) => {}
            }
        })
}

async fn serve(
    socket: WebSocket,
    workspaces: Option<Router>,
    subscribe: impl Fn(u64, String, bool, Frames) -> JoinHandle<Relayed>,
) {
    let (mut sink, mut messages) = socket.split();
    let (frames, mut queue) = mpsc::channel::<ServerFrame>(64);

    let write = async {
        let period = paced(event_stream::KEEP_ALIVE);
        let mut ping = interval_at(Instant::now() + period, period);
        ping.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            let message = tokio::select! {
                Some(frame) = queue.recv() => match frame {
                    ServerFrame::Content { id, content } => {
                        let mut message = id.to_be_bytes().to_vec();
                        for part in content {
                            message.extend_from_slice(&part);
                        }
                        Message::Binary(message.into())
                    }
                    frame => match serde_json::to_string(&frame) {
                        Ok(frame) => Message::Text(frame.into()),
                        Err(error) => {
                            eprintln!("orx up: could not encode an event frame: {error}");
                            continue;
                        }
                    },
                },
                _ = ping.tick() => Message::Ping(axum::body::Bytes::new()),
            };
            if sink.send(message).await.is_err() {
                return;
            }
        }
    };

    let read = async {
        let mut tasks = HashMap::<u64, Task>::new();
        while let Some(Ok(message)) = messages.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str(&text) {
                Ok(ClientFrame::Hello) => {
                    let requests = workspaces.is_some();
                    if frames.send(ServerFrame::Hello { requests }).await.is_err() {
                        return;
                    }
                }
                Ok(ClientFrame::Subscribe {
                    id,
                    machine,
                    prefixes,
                }) => match tasks.entry(id) {
                    Entry::Vacant(entry) => {
                        entry.insert(Task(subscribe(id, machine, prefixes, frames.clone())));
                    }
                    Entry::Occupied(_) => {
                        eprintln!("orx up: ignored a second event subscription {id} on one socket")
                    }
                },
                Ok(ClientFrame::Request {
                    id,
                    method,
                    path,
                    headers,
                    body,
                    keep,
                    upload,
                }) => {
                    let Some(workspaces) = &workspaces else {
                        continue;
                    };
                    let mut request = axum::http::Request::builder()
                        .method(method.as_str())
                        .uri(path)
                        .extension(remote::gateway::OverSocket);
                    for (name, value) in headers {
                        request = request.header(name, value);
                    }
                    if keep {
                        request = request.extension(pictures::Keep);
                    }
                    if let Some(token) = upload {
                        let frames = frames.clone();
                        request = request.extension(uploads::Announced { token, id, frames });
                    }
                    let request = request.body(Body::from(body.unwrap_or_default()));

                    tasks.retain(|_, task| !task.0.is_finished());
                    let answered = answer(workspaces.clone(), id, request, frames.clone());
                    tasks.insert(id, Task(tokio::spawn(answered)));
                }
                Ok(ClientFrame::Unsubscribe { id }) => {
                    if let Some(mut task) = tasks.remove(&id) {
                        task.0.abort();
                        let _ = (&mut task.0).await;
                    }
                }
                Ok(ClientFrame::Unknown) => {}
                Err(error) => eprintln!("orx up: ignored an unreadable event frame: {error}"),
            }
        }
    };

    tokio::select! {
        () = write => {}
        () = read => {}
    }
}

async fn answer(
    workspaces: Router,
    id: u64,
    request: axum::http::Result<axum::extract::Request>,
    frames: Frames,
) -> Relayed {
    let safe_to_repeat = request.as_ref().is_ok_and(|request| {
        matches!(*request.method(), Method::GET | Method::HEAD)
            || request.extensions().get::<uploads::Announced>().is_some()
    });
    let response = match request {
        Ok(request) => workspaces.oneshot(request).await.into_response(),
        Err(error) => bad_request(error.to_string()).into_response(),
    };
    let (head, body) = response.into_parts();
    let mut body = body.into_data_stream();
    let (status, headers, content) = match (&mut body).try_collect().await {
        Ok(content) => {
            let headers = head
                .headers
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_owned()))
                })
                .collect();
            (head.status, headers, content)
        }
        Err(error) => {
            eprintln!("orx up: an answer over the socket broke off: {error}");
            if safe_to_repeat {
                return frames.send(ServerFrame::Down { id }).await;
            }
            let lost = json!({
                "error": "The connection dropped before the whole answer arrived. Check whether it worked before you try again.",
            });
            let json = ("content-type".to_owned(), "application/json".to_owned());
            (
                StatusCode::BAD_GATEWAY,
                BTreeMap::from([json]),
                vec![lost.to_string().into()],
            )
        }
    };

    frames
        .send(ServerFrame::Response {
            id,
            status: status.as_u16(),
            headers,
        })
        .await?;
    frames.send(ServerFrame::Content { id, content }).await
}

struct Prefix {
    session: String,
    message: String,
    part: String,
    text: String,
}

fn incremental(event: &UiEvent, recent: &mut Vec<Prefix>) -> Option<TaggedEvent> {
    let UiEvent::ChatMessage {
        session_id,
        message,
    } = event
    else {
        if matches!(event, UiEvent::ResyncRequired {}) {
            recent.clear();
        }
        return event_stream::tagged(event);
    };
    let prior = recent
        .iter()
        .position(|p| p.session == *session_id)
        .map(|index| recent.remove(index));
    let [part] = message.parts.as_slice() else {
        return event_stream::tagged(event);
    };
    let Some(text) = part
        .text
        .as_deref()
        .filter(|_| message.role == "assistant" && part.kind == "text")
    else {
        return event_stream::tagged(event);
    };
    const BUDGET: usize = 1024 * 1024;
    if text.len() > BUDGET {
        return event_stream::tagged(event);
    }
    let (tagged, full) = match prior
        .filter(|p| p.message == message.id && p.part == part.id && text.starts_with(&p.text))
    {
        Some(p) => {
            let mut delta = message.clone();
            let full = delta.parts[0]
                .text
                .replace(text[p.text.len()..].to_owned())?;
            let mut tagged = event_stream::tagged(&UiEvent::ChatMessage {
                session_id: session_id.clone(),
                message: delta,
            })?;
            tagged.event = "chat.message.append".into();
            (tagged, full)
        }
        None => (event_stream::tagged(event)?, text.to_owned()),
    };
    if message.completed_at.is_none() {
        while recent.len() >= 8
            || recent.iter().map(|p| p.text.len()).sum::<usize>() + full.len() > BUDGET
        {
            recent.remove(0);
        }
        recent.push(Prefix {
            session: session_id.clone(),
            message: message.id.clone(),
            part: part.id.clone(),
            text: full,
        });
    }
    Some(tagged)
}

async fn local(state: Server, id: u64, prefixes: bool, frames: Frames) -> Relayed {
    let mut recent = Vec::new();
    let mut events = event_stream::subscribe(&state);
    frames.send(ServerFrame::Ready { id }).await?;
    while let Some(event) = events.recv().await {
        let tagged = if prefixes {
            incremental(&event, &mut recent)
        } else {
            event_stream::tagged(&event)
        };
        if let Some(TaggedEvent { event, data }) = tagged {
            frames.send(ServerFrame::Event { id, event, data }).await?;
        }
    }
    Ok(())
}
