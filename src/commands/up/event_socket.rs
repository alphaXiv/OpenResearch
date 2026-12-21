use std::collections::hash_map::Entry;
use std::future::Future;

use futures::{SinkExt as _, StreamExt as _};
use remote::events::frames::{ClientFrame, ServerFrame};
use remote::events::relay::relay;
use remote::gateway::RemoteSession;
use system::clock::paced;
use tokio::sync::mpsc::error::SendError;
use tokio::task::JoinHandle;
use tokio::time::{interval_at, Instant, MissedTickBehavior};

use super::api_v2::{EventClient, EventClients};
use super::event_stream::{self, TaggedEvent};
use super::*;

const LOCAL: &str = "local";
const CLIENT_FRAME_LIMIT: usize = 64 * 1024;
const REBUILD_AFTER: Duration = Duration::from_secs(3);

type Frames = mpsc::Sender<ServerFrame>;
type Relayed = std::result::Result<(), SendError<ServerFrame>>;

struct Subscription(JoinHandle<Relayed>);

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) async fn events(State(state): State<Server>, ws: WebSocketUpgrade) -> Response {
    upgrade(
        state.runs.event_client(),
        ws,
        std::future::pending(),
        move |id, machine, frames| {
            let state = state.clone();
            tokio::spawn(async move {
                if machine == LOCAL {
                    return local(state, id, frames).await;
                }
                match state.remote_sessions.session(&machine).await {
                    Ok(session) => relay(session, id, frames).await,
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
    upgrade(clients.admit(), ws, closed, move |id, machine, frames| {
        let session = session.clone();
        tokio::spawn(async move {
            if machine == LOCAL {
                relay(session, id, frames).await
            } else {
                frames.send(ServerFrame::Down { id }).await
            }
        })
    })
}

fn upgrade(
    client: Result<EventClient>,
    ws: WebSocketUpgrade,
    closed: impl Future<Output = ()> + Send + 'static,
    subscribe: impl Fn(u64, String, Frames) -> JoinHandle<Relayed> + Send + Sync + 'static,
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
                () = serve(socket, subscribe) => {}
            }
        })
}

async fn serve(socket: WebSocket, subscribe: impl Fn(u64, String, Frames) -> JoinHandle<Relayed>) {
    let (mut sink, mut messages) = socket.split();
    let (frames, mut queue) = mpsc::channel::<ServerFrame>(64);

    let write = async {
        let period = paced(event_stream::KEEP_ALIVE);
        let mut ping = interval_at(Instant::now() + period, period);
        ping.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            let message = tokio::select! {
                Some(frame) = queue.recv() => match serde_json::to_string(&frame) {
                    Ok(frame) => Message::Text(frame.into()),
                    Err(error) => {
                        eprintln!("orx up: could not encode an event frame: {error}");
                        continue;
                    }
                },
                _ = ping.tick() => Message::Ping(axum::body::Bytes::new()),
            };
            if sink.send(message).await.is_err() {
                return;
            }
        }
    };

    let read = async {
        let mut subscriptions = HashMap::<u64, Subscription>::new();
        while let Some(Ok(message)) = messages.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str(&text) {
                Ok(ClientFrame::Hello) => {
                    if frames.send(ServerFrame::Hello).await.is_err() {
                        return;
                    }
                }
                Ok(ClientFrame::Subscribe { id, machine }) => match subscriptions.entry(id) {
                    Entry::Vacant(entry) => {
                        entry.insert(Subscription(subscribe(id, machine, frames.clone())));
                    }
                    Entry::Occupied(_) => {
                        eprintln!("orx up: ignored a second event subscription {id} on one socket")
                    }
                },
                Ok(ClientFrame::Unsubscribe { id }) => {
                    if let Some(mut subscription) = subscriptions.remove(&id) {
                        subscription.0.abort();
                        let _ = (&mut subscription.0).await;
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

async fn local(state: Server, id: u64, frames: Frames) -> Relayed {
    loop {
        let mut events = event_stream::subscribe(&state);
        frames.send(ServerFrame::Ready { id }).await?;
        while let Some(event) = events.recv().await {
            if let Some(TaggedEvent { event, data }) = event_stream::tagged(&event) {
                frames.send(ServerFrame::Event { id, event, data }).await?;
            }
        }
        eprintln!("orx up: this computer's event stream ended; starting another");
        frames.send(ServerFrame::Down { id }).await?;
        tokio::time::sleep(paced(REBUILD_AFTER)).await;
    }
}
