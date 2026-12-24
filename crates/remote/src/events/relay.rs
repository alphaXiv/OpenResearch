use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{header, StatusCode};
use serde_json::value::RawValue;
use tokio::sync::mpsc::error::SendError;
use tokio::sync::{mpsc, watch};
use tokio::time::{interval_at, Instant, MissedTickBehavior};

use super::frames::ServerFrame;
use super::sse::Decoder;
use crate::gateway::{RemoteSession, Upstream};
use system::clock::paced;
use system::error::{anyhow, bail, Context as _, Error, Result};

const RETRY: Duration = Duration::from_secs(3);
const SILENT_TICKS: u32 = 60;
const REPLACED_TICKS: u32 = 4;

pub async fn relay(
    session: Arc<RemoteSession>,
    id: u64,
    frames: mpsc::Sender<ServerFrame>,
) -> std::result::Result<(), SendError<ServerFrame>> {
    let host = &session.target.dest;
    let mut changes = session.upstream.subscribe();
    let mut lost: Option<String> = None;
    loop {
        let cause = match open(&session, &mut changes).await {
            Ok((upstream, response)) => {
                lost = None;
                frames.send(ServerFrame::Ready { id }).await?;
                forward(&session, &upstream, response, id, &frames).await?
            }
            Err(error) => error,
        };
        if lost.is_none() {
            frames.send(ServerFrame::Down { id }).await?;
        }
        let cause = format!("{cause:#}");
        if lost.as_ref() != Some(&cause) {
            eprintln!("orx: lost the event stream from {host}: {cause}");
        }
        lost = Some(cause);
        tokio::select! {
            () = tokio::time::sleep(paced(RETRY)) => {}
            _ = changes.changed() => {}
        }
    }
}

async fn open(
    session: &RemoteSession,
    changes: &mut watch::Receiver<Upstream>,
) -> Result<(Upstream, reqwest::Response)> {
    let upstream = changes.borrow_and_update().clone();
    let route = upstream.route.as_ref().context("it is not connected")?;
    let request = session.events_request(route);
    let mut connected = session.upstream.subscribe();
    let response = unless_silent(session, &upstream, Some(SILENT_TICKS), async {
        let response = request.send().await;
        let _ = connected.wait_for(|current| current.route.is_some()).await;
        response
    })
    .await??;

    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let media_type = content_type.split(';').next().unwrap_or_default().trim();
    if response.status() != StatusCode::OK || !media_type.eq_ignore_ascii_case("text/event-stream")
    {
        bail!("it answered {} ({content_type})", response.status());
    }
    Ok((upstream, response))
}

async fn forward(
    session: &RemoteSession,
    upstream: &Upstream,
    mut response: reqwest::Response,
    id: u64,
    frames: &mpsc::Sender<ServerFrame>,
) -> std::result::Result<Error, SendError<ServerFrame>> {
    let host = &session.target.dest;
    let mut decoder = Decoder::default();
    loop {
        let read = unless_silent(session, upstream, Some(SILENT_TICKS), response.chunk()).await;
        let chunk = match read {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => return Ok(anyhow!("it ended")),
            Ok(Err(error)) => return Ok(error.into()),
            Err(error) => return Ok(error),
        };
        for (event, data) in decoder.push(&chunk) {
            match RawValue::from_string(data) {
                Ok(data) => frames.send(ServerFrame::Event { id, event, data }).await?,
                Err(error) => {
                    eprintln!("orx: ignored an unreadable {event} event from {host}: {error}")
                }
            }
        }
    }
}

pub(crate) async fn unless_silent<T, E>(
    session: &RemoteSession,
    upstream: &Upstream,
    limit: Option<u32>,
    read: impl Future<Output = std::result::Result<T, E>>,
) -> Result<std::result::Result<T, E>> {
    let second = paced(Duration::from_secs(1));
    let mut tick = interval_at(Instant::now() + second, second);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tokio::pin!(read);
    let mut silent = 0;
    let mut replaced = 0;
    while limit != Some(silent) {
        let read = tokio::select! {
            biased;
            read = &mut read => Some(read),
            _ = tick.tick() => None,
        };

        let current = session.upstream.borrow();
        if current.instance != upstream.instance {
            bail!("a different OpenResearch host took over");
        }
        replaced += u32::from(current.route.is_some() && current.stalls != upstream.stalls);

        if let Some(read) = read {
            if let (Ok(_), Some(route)) = (&read, &upstream.route) {
                route.silent.store(false, Ordering::Relaxed);
            }
            return Ok(read);
        }
        if replaced == REPLACED_TICKS {
            bail!("its SSH connection was replaced");
        }
        silent += 1;
    }
    bail!("it sent nothing for {silent} seconds")
}
