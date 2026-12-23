use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{header, StatusCode};
use serde_json::value::RawValue;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::SendError;
use tokio::time::{interval_at, Instant, MissedTickBehavior};

use super::frames::ServerFrame;
use super::sse::Decoder;
use crate::gateway::RemoteSession;
use system::clock::paced;
use system::error::{anyhow, bail, Error, Result};

const RETRY: Duration = Duration::from_secs(3);
const SILENT_TICKS: u32 = 60;

pub async fn relay(
    session: Arc<RemoteSession>,
    id: u64,
    frames: mpsc::Sender<ServerFrame>,
) -> std::result::Result<(), SendError<ServerFrame>> {
    let host = &session.target.dest;
    let mut lost: Option<String> = None;
    loop {
        let cause = match open(&session).await {
            Ok(response) => {
                lost = None;
                frames.send(ServerFrame::Ready { id }).await?;
                forward(response, host, id, &frames).await?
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
        tokio::time::sleep(paced(RETRY)).await;
    }
}

async fn open(session: &RemoteSession) -> Result<reqwest::Response> {
    let request = session.events_request().await?;
    let response = unless_silent(request.send()).await?;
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
    Ok(response)
}

async fn forward(
    mut response: reqwest::Response,
    host: &str,
    id: u64,
    frames: &mpsc::Sender<ServerFrame>,
) -> std::result::Result<Error, SendError<ServerFrame>> {
    let mut decoder = Decoder::default();
    loop {
        let chunk = match unless_silent(response.chunk()).await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => return Ok(anyhow!("it ended")),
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

async fn unless_silent<T>(read: impl Future<Output = reqwest::Result<T>>) -> Result<T> {
    let period = paced(Duration::from_secs(1));
    let mut tick = interval_at(Instant::now() + period, period);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    tokio::pin!(read);
    for _ in 0..SILENT_TICKS {
        tokio::select! {
            biased;
            read = &mut read => return Ok(read?),
            _ = tick.tick() => {}
        }
    }
    bail!("it sent nothing for a minute")
}
