use std::collections::HashMap;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::error::{anyhow, Result};
use crate::plane::local_plane::ApiClient;
use crate::store::is_terminal_status;
use serde::Deserialize as _;

pub async fn run(args: crate::ServeArgs) -> Result<()> {
    let port = args.port.unwrap_or(4790);
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| anyhow!("Could not bind 127.0.0.1:{port}: {e}"))?;
    eprintln!("orx serve: listening on http://127.0.0.1:{port}");

    loop {
        let (stream, _) = match listener.accept().await {
            Ok(x) => x,
            Err(err) => {
                eprintln!("orx serve: accept failed: {err}");
                continue;
            }
        };
        tokio::spawn(async move {
            if let Err(err) = handle(stream).await {
                eprintln!("orx serve: request failed: {err}");
            }
        });
    }
}

async fn handle(mut stream: TcpStream) -> Result<()> {
    let mut buf = vec![0u8; 8192];
    let mut len = 0;
    loop {
        let n = stream.read(&mut buf[len..]).await?;
        if n == 0 {
            return Ok(());
        }
        len += n;
        if buf[..len].windows(4).any(|w| w == b"\r\n\r\n") || len == buf.len() {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..len]);
    let request_line = head.lines().next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    if method != "GET" {
        return respond(
            &mut stream,
            405,
            "application/json",
            b"{\"error\":\"method\"}",
        )
        .await;
    }
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };
    let query: HashMap<String, String> = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

    match path {
        // Version-stamped so the api can detect a stale daemon: a serve
        // process outlives binary updates, and an old process speaking an old
        // event format would otherwise pass a bare liveness probe forever.
        "/health" => {
            let body = format!(
                "{{\"ok\":true,\"version\":\"{}\"}}",
                env!("CARGO_PKG_VERSION")
            );
            respond(&mut stream, 200, "application/json", body.as_bytes()).await
        }
        "/runs" => {
            let runs = match listed(None).await {
                Ok(runs) => runs,
                Err(error) => return unavailable(&mut stream, &error).await,
            };
            let body = serde_json::to_vec(&serde_json::json!({ "runs": runs }))?;
            respond(&mut stream, 200, "application/json", &body).await
        }
        "/event" => serve_events(&mut stream).await,
        _ => {
            if let Some(rest) = path.strip_prefix("/runs/") {
                match rest.split_once('/') {
                    None => {
                        let runs = match listed(Some(rest)).await {
                            Ok(runs) => runs,
                            Err(error) => return unavailable(&mut stream, &error).await,
                        };
                        let Some(run) = runs.into_iter().next() else {
                            return respond(
                                &mut stream,
                                404,
                                "application/json",
                                b"{\"error\":\"not_found\"}",
                            )
                            .await;
                        };
                        let body = serde_json::to_vec(&serde_json::json!({ "run": run }))?;
                        respond(&mut stream, 200, "application/json", &body).await
                    }
                    Some((id, "logs")) => {
                        let offset: u64 = query
                            .get("offset")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        let snapshot = crate::jobs::ssh::service::logs::read(
                            id,
                            offset,
                            4_000_000,
                            query.get("generation").map(String::as_str),
                        )?;
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nX-Log-Generation: {}\r\nX-Log-Offset: {}\r\nConnection: close\r\n\r\n", snapshot.bytes.len(), snapshot.generation, snapshot.offset);
                        stream.write_all(head.as_bytes()).await?;
                        stream.write_all(&snapshot.bytes).await?;
                        stream.flush().await?;
                        Ok(())
                    }
                    _ => {
                        respond(
                            &mut stream,
                            404,
                            "application/json",
                            b"{\"error\":\"not_found\"}",
                        )
                        .await
                    }
                }
            } else {
                respond(
                    &mut stream,
                    404,
                    "application/json",
                    b"{\"error\":\"not_found\"}",
                )
                .await
            }
        }
    }
}

async fn respond(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

async fn unavailable(stream: &mut TcpStream, error: &crate::error::Error) -> Result<()> {
    let body = serde_json::to_vec(&crate::commands::up::cmd::ErrorBody::Message(
        crate::commands::up::cmd::Message {
            error: format!("{error:#}"),
        },
    ))?;
    respond(stream, 503, "application/json", &body).await
}

async fn listed(id: Option<&str>) -> Result<Vec<serde_json::Value>> {
    runs(&ApiClient::discover().await?, id).await
}

async fn serve_events(stream: &mut TcpStream) -> Result<()> {
    let first = async {
        let client = ApiClient::discover().await?;
        let runs = runs(&client, None).await?;
        Ok::<_, crate::error::Error>((client, runs))
    };
    let (client, initial) = match first.await {
        Ok(first) => first,
        Err(error) => return unavailable(stream, &error).await,
    };
    let mut client = Some(client);
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
        )
        .await?;

    let mut known: HashMap<String, (String, i64)> = HashMap::new();
    let mut log_offsets: HashMap<String, (u64, String)> = HashMap::new();
    {
        for run in &initial {
            let Listed {
                id,
                status,
                updated_at,
            } = Listed::deserialize(run)?;
            known.insert(id.clone(), (status.clone(), updated_at));
            let snapshot = crate::jobs::ssh::service::logs::read(&id, 0, 0, None)?;
            let start = if is_terminal_status(&status) {
                snapshot.size
            } else {
                0
            };
            log_offsets.insert(id, (start, snapshot.generation));
            write_event(stream, "run.updated", &serde_json::json!({ "run": run })).await?;
        }
    }

    let mut ticks: u32 = 0;
    let mut last_error: Option<String> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        ticks += 1;
        if ticks.is_multiple_of(30) {
            stream.write_all(b": keep-alive\n\n").await?;
        }

        let listing = match &client {
            Some(client) => runs(client, None).await,
            None => match ApiClient::discover().await {
                Ok(found) => runs(client.insert(found), None).await,
                Err(error) => Err(error),
            },
        };
        let runs = match listing {
            Ok(runs) => {
                last_error = None;
                runs
            }
            Err(error) => {
                client = None;
                let message = format!("{error:#}");
                if last_error.as_ref() != Some(&message) {
                    eprintln!("orx serve: could not list runs: {message}");
                    last_error = Some(message);
                }
                continue;
            }
        };
        for run in &runs {
            let Listed {
                id,
                status,
                updated_at,
            } = Listed::deserialize(run)?;
            let changed = match known.get(&id) {
                None => true,
                Some((known_status, known_updated)) => {
                    *known_status != status || *known_updated != updated_at
                }
            };
            if changed {
                known.insert(id.clone(), (status, updated_at));
                write_event(stream, "run.updated", &serde_json::json!({ "run": run })).await?;
            }
            emit_log_delta(stream, &id, &mut log_offsets).await?;
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    id: String,
    status: String,
    updated_at: i64,
}

#[derive(serde::Deserialize)]
struct Listing {
    runs: Vec<serde_json::Value>,
}

async fn runs(client: &ApiClient, id: Option<&str>) -> Result<Vec<serde_json::Value>> {
    let path = match id {
        Some(id) => format!("runs?run={}", urlencoding::encode(id)),
        None => "runs".to_owned(),
    };
    let listing: Listing = client.call(reqwest::Method::GET, &path, None).await?;
    Ok(listing.runs)
}

async fn emit_log_delta(
    stream: &mut TcpStream,
    id: &str,
    offsets: &mut HashMap<String, (u64, String)>,
) -> Result<()> {
    let (offset, generation) = offsets.get(id).cloned().unwrap_or_default();
    let snapshot = crate::jobs::ssh::service::logs::read(id, offset, 4_000_000, Some(&generation))?;
    if snapshot.bytes.is_empty() && snapshot.generation == generation && snapshot.offset == offset {
        return Ok(());
    }
    offsets.insert(
        id.to_owned(),
        (
            snapshot.offset + snapshot.bytes.len() as u64,
            snapshot.generation.clone(),
        ),
    );
    use base64::Engine as _;
    write_event(
        stream,
        "run.log",
        &serde_json::json!({
            "runId": id,
            "generation": snapshot.generation,
            "offset": snapshot.offset,
            "chunkB64": base64::engine::general_purpose::STANDARD.encode(&snapshot.bytes),
        }),
    )
    .await
}

async fn write_event(stream: &mut TcpStream, event: &str, data: &serde_json::Value) -> Result<()> {
    let frame = format!("event: {event}\ndata: {data}\n\n");
    stream.write_all(frame.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}
