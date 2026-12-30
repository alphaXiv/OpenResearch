use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use futures::stream::{try_unfold, TryStreamExt as _};
use tokio::sync::Semaphore;

use super::connect::{HEALTH_TIMEOUT, QUESTION_LEAD};
use super::routes::gateway_error;
use super::{
    Contact, RemoteSession, UploadRound, Upstream, BUILD_HEADER, DASHBOARD_PROTOCOL,
    PROTOCOL_HEADER,
};
use crate::events::relay::unless_silent;
use system::error::{bail, Context, Error, Result};

pub(super) const FILE_SILENT_TICKS: u32 = 10;

const QUICK_ANSWER: Duration = Duration::from_secs(2);

pub(super) const PICTURES_AT_ONCE: usize = 6;

pub(super) const LATE_FILES_AT_ONCE: usize = 2;

pub(super) static LATE_FILES: Semaphore = Semaphore::const_new(LATE_FILES_AT_ONCE);

pub(super) const UPLOAD_PIECE: usize = 64 * 1024;

const FIRST_ROUND: f64 = 256.0 * 1024.0;

const ROUND_KEPT: Duration = Duration::from_secs(10);

pub(super) fn in_rounds(session: Arc<RemoteSession>, upstream: Upstream, body: Body) -> Body {
    let start = (session, upstream, body.into_data_stream(), Bytes::new());
    let pieces = try_unfold(
        start,
        |(session, upstream, mut data, mut rest)| async move {
            while rest.is_empty() {
                let Some(next) = data.try_next().await? else {
                    return Ok(None);
                };
                rest = next;
            }
            let piece = rest.split_to(rest.len().min(UPLOAD_PIECE));

            join_round(&session, &upstream, piece.len() as f64).await?;
            Ok::<_, Error>(Some((piece, (session, upstream, data, rest))))
        },
    );
    Body::from_stream(pieces)
}

async fn join_round(session: &Arc<RemoteSession>, upstream: &Upstream, piece: f64) -> Result<()> {
    let route = upstream.route.as_ref().context("it is not connected")?;
    let mut round = route.round.lock().await;
    if !session.is_current(route) {
        bail!("its SSH connection was replaced");
    }

    let mut size = FIRST_ROUND;
    let recent = round.as_mut().filter(|it| it.used.elapsed() < ROUND_KEPT);
    if let Some(recent) = recent {
        if recent.sent < recent.size {
            recent.sent += piece;
            recent.used = Instant::now();
            return Ok(());
        }

        size = 0.0;
        tokio::task::yield_now().await;
        if let Ok(last) = ask_health(session, upstream).await {
            if let Ok(Ok(first)) = (&mut recent.first_answer).await {
                let per_second = recent.sent / (last - first).as_secs_f64();
                size = per_second.min(2.0 * recent.sent);
            }
        }
    }

    let (asking, upstream) = (session.clone(), upstream.clone());
    *round = Some(UploadRound {
        size,
        sent: piece,
        used: Instant::now(),
        first_answer: tokio::spawn(async move { ask_health(&asking, &upstream).await }),
    });
    tokio::time::sleep(QUESTION_LEAD).await;
    if !session.is_current(route) {
        bail!("its SSH connection was replaced");
    }
    Ok(())
}

pub(super) async fn unless_stuck<T, E>(
    session: &Arc<RemoteSession>,
    upstream: &Upstream,
    patience: Option<u32>,
    read: impl Future<Output = std::result::Result<T, E>>,
) -> Result<std::result::Result<T, E>> {
    let stuck = async {
        let take_place = || {
            let shared = LATE_FILES.try_acquire().ok()?;
            Some((shared, session.late_files.try_acquire().ok()?))
        };
        let mut patience = patience;
        let mut place = None;
        let mut waited = false;
        loop {
            still_answers(session, upstream, patience).await?;
            patience = Some(FILE_SILENT_TICKS);
            place = place.or_else(take_place);
            if place.is_some() {
                continue;
            }

            let quick = system::clock::paced(QUICK_ANSWER);
            tokio::time::sleep(quick).await;
            let asked = tokio::time::Instant::now();
            let answer = ask_health(session, upstream).await;
            if answer.is_err() {
                patience = Some(0);
            }
            let is_line_quick = answer.is_ok() && asked.elapsed() < quick;
            place = take_place();
            if place.is_none() && (is_line_quick || waited) {
                bail!("two late files are already waiting");
            }
            waited = true;
        }
    };
    tokio::select! {
        biased;
        read = unless_silent(session, upstream, None, read) => read,
        stuck = stuck, if patience.is_some() => stuck,
    }
}

async fn still_answers(
    session: &Arc<RemoteSession>,
    upstream: &Upstream,
    patience: Option<u32>,
) -> Result<()> {
    let silence = std::future::pending::<Result<()>>();
    let _ = unless_silent(session, upstream, patience, silence).await;

    let route = upstream.route.as_ref().context("it is not connected")?;
    if !session.is_current(route) {
        bail!("its connection ended");
    }
    let asks = route.contact.send_if_modified(|contact| {
        let asks = *contact == Contact::Heard;
        if asks {
            *contact = Contact::Asked;
        }
        asks
    });
    let mut contact = route.contact.subscribe();
    if asks {
        let (session, upstream) = (session.clone(), upstream.clone());
        let (route, mut heard) = (route.clone(), contact.clone());
        tokio::spawn(async move {
            let answer = tokio::select! {
                biased;
                _ = heard.changed() => return,
                answer = ask_health(&session, &upstream) => answer,
            };
            if answer.is_err() {
                route.contact.send_if_modified(|contact| {
                    let silent =
                        *contact == Contact::Asked && matches!(heard.has_changed(), Ok(false));
                    if silent {
                        *contact = Contact::Silent;
                    }
                    silent
                });
            }
        });
    }
    let contact = contact.wait_for(|contact| *contact != Contact::Asked);
    if *contact.await? == Contact::Silent {
        bail!("it stopped answering");
    }
    Ok(())
}

async fn ask_health(session: &RemoteSession, upstream: &Upstream) -> Result<Instant> {
    let route = upstream
        .route
        .as_ref()
        .filter(|route| session.is_current(route))
        .context("it is not connected")?;
    let answer = async {
        let request = session
            .client
            .get(format!("http://127.0.0.1:{}/api/health", route.port))
            .bearer_auth(&route.token)
            .timeout(HEALTH_TIMEOUT);
        let sent = tokio::spawn(request.send()).await;
        if !matches!(sent, Ok(Ok(answer)) if answer.status().is_success()) {
            std::future::pending::<()>().await;
        }
        Ok::<_, Error>(Instant::now())
    };
    unless_silent(session, upstream, Some(FILE_SILENT_TICKS), answer).await?
}

pub(super) fn serves_file(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    matches!(
        parts[..],
        ["projects", _, "file", "raw"]
            | ["projects", _, "files", "file"]
            | ["projects", _, "file", "overleaf", "upload"]
            | ["projects", _, "view", ..]
            | ["files", "abs", "raw"]
            | ["files", "abs", "view", ..]
            | ["chat", "attachments", _, ..]
            | ["runs", _, "media"]
    )
}

pub(super) async fn proxy_request(
    client: &reqwest::Client,
    build_id: &'static str,
    mut request: Request,
    origin: &str,
    bearer: Option<&str>,
) -> reqwest::Result<Response> {
    let browser_origin = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(|host| format!("http://{host}"))
        .unwrap_or_default();
    let websocket = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let downstream_upgrade = websocket.then(|| hyper::upgrade::on(&mut request));
    let path = request
        .uri()
        .path_and_query()
        .map(axum::http::uri::PathAndQuery::as_str)
        .unwrap_or("/");
    let url = format!("{origin}{path}");
    let method = request.method().clone();
    let (parts, body) = request.into_parts();
    let mut headers = sanitized_request_headers(parts.headers, origin, bearer, build_id);
    if websocket {
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    let mut upstream = client.request(method, &url).headers(headers);
    if !websocket {
        upstream = upstream.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let response = upstream.send().await?;
    Ok(if websocket {
        proxy_websocket(
            response,
            downstream_upgrade.expect("upgrade present"),
            &browser_origin,
            origin,
        )
        .await
    } else {
        proxy_http_response(response, &browser_origin, origin)
    })
}

fn connection_header_names(headers: &HeaderMap) -> Vec<HeaderName> {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|value| HeaderName::from_bytes(value.trim().as_bytes()).ok())
        .collect()
}

fn hop_by_hop(name: &HeaderName, nominated: &[HeaderName]) -> bool {
    nominated.iter().any(|candidate| candidate == name)
        || matches!(
            name.as_str(),
            "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
        )
}

pub(super) fn sanitized_request_headers(
    source: HeaderMap,
    origin: &str,
    bearer: Option<&str>,
    build_id: &'static str,
) -> HeaderMap {
    let had_referer = source.contains_key(header::REFERER);
    let nominated = connection_header_names(&source);
    let mut headers = HeaderMap::new();
    for (name, value) in &source {
        if hop_by_hop(name, &nominated)
            || matches!(
                name.as_str(),
                "host"
                    | "authorization"
                    | "cookie"
                    | "forwarded"
                    | "x-forwarded-for"
                    | "x-forwarded-host"
                    | "x-forwarded-proto"
                    | "origin"
                    | "referer"
                    | BUILD_HEADER
                    | PROTOCOL_HEADER
            )
        {
            continue;
        }
        headers.append(name, value.clone());
    }
    if let Ok(value) = HeaderValue::from_str(origin) {
        headers.insert(header::ORIGIN, value);
    }
    if let Ok(url) = reqwest::Url::parse(origin) {
        if let Some(authority) = url.host_str().map(|host| match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }) {
            if let Ok(value) = HeaderValue::from_str(&authority) {
                headers.insert(header::HOST, value);
            }
        }
    }
    if had_referer {
        if let Ok(value) = HeaderValue::from_str(&format!("{origin}/")) {
            headers.insert(header::REFERER, value);
        }
    }
    if let Some(token) = bearer {
        if let Ok(value) = HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert(header::AUTHORIZATION, value);
        }
        headers.insert(BUILD_HEADER, HeaderValue::from_static(build_id));
        headers.insert(PROTOCOL_HEADER, HeaderValue::from(DASHBOARD_PROTOCOL));
    }
    headers
}

fn proxy_http_response(
    response: reqwest::Response,
    browser_origin: &str,
    upstream_origin: &str,
) -> Response {
    let status = response.status();
    let nominated = connection_header_names(response.headers());
    let mut builder = Response::builder().status(status);
    for (name, value) in response.headers() {
        if hop_by_hop(name, &nominated)
            || name == header::SET_COOKIE
            || name.as_str().starts_with("access-control-")
        {
            continue;
        }
        if name == header::LOCATION {
            if let Ok(location) = value.to_str() {
                if let Some(rewritten) =
                    rewrite_loopback_location(location, browser_origin, upstream_origin)
                {
                    builder = builder.header(name, rewritten);
                    continue;
                }
            }
        }
        builder = builder.header(name, value);
    }
    let stream = response.bytes_stream().map_err(std::io::Error::other);
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|error| gateway_error(StatusCode::BAD_GATEWAY, error.to_string()))
}

fn rewrite_loopback_location(
    location: &str,
    browser_origin: &str,
    upstream_origin: &str,
) -> Option<String> {
    let url = reqwest::Url::parse(location).ok()?;
    let upstream = reqwest::Url::parse(upstream_origin).ok()?;
    if url.port_or_known_default() != upstream.port_or_known_default()
        || !url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    {
        return None;
    }
    let mut rewritten = format!("{}{}", browser_origin, url.path());
    if let Some(query) = url.query() {
        rewritten.push('?');
        rewritten.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        rewritten.push('#');
        rewritten.push_str(fragment);
    }
    Some(rewritten)
}

async fn proxy_websocket(
    response: reqwest::Response,
    downstream_upgrade: hyper::upgrade::OnUpgrade,
    browser_origin: &str,
    upstream_origin: &str,
) -> Response {
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        return proxy_http_response(response, browser_origin, upstream_origin);
    }
    let headers = response.headers().clone();
    let upstream_upgrade = response.upgrade();
    tokio::spawn(async move {
        let (Ok(downstream), Ok(upstream)) = (downstream_upgrade.await, upstream_upgrade.await)
        else {
            return;
        };
        let mut downstream = hyper_util::rt::TokioIo::new(downstream);
        let mut upstream = upstream;
        let _ = tokio::io::copy_bidirectional(&mut downstream, &mut upstream).await;
    });
    let mut builder = Response::builder().status(StatusCode::SWITCHING_PROTOCOLS);
    for name in [
        header::CONNECTION,
        header::UPGRADE,
        header::SEC_WEBSOCKET_ACCEPT,
        header::SEC_WEBSOCKET_EXTENSIONS,
        header::SEC_WEBSOCKET_PROTOCOL,
    ] {
        if let Some(value) = headers.get(&name) {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|error| gateway_error(StatusCode::BAD_GATEWAY, error.to_string()))
}
