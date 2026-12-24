use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use remote::gateway::{
    gateway_error, laptop_outdated, updates_itself, RemoteSession, RemoteSessionManager,
    RemoteSessionStatus, RemoteUiPreferences,
};
use remote::BoxFuture;

use crate::commands::up::api_v2::EventClients;
use crate::commands::up::event_socket;
use crate::{browser, UpArgs};
use system::error::{anyhow, Result};

#[derive(Default)]
pub(crate) struct Orx {
    pub(crate) runs: Option<Arc<::runs::Runs>>,
    pub(crate) event_clients: EventClients,
}

impl remote::gateway::Laptop for Orx {
    fn build_id(&self) -> &'static str {
        account::updates::current_build_id()
    }

    fn canary_tag(&self) -> Option<&'static str> {
        option_env!("ORX_DESKTOP_CANARY_TAG")
    }

    fn build_channel(&self) -> &'static str {
        account::telemetry::build_channel()
    }

    fn build_is_newer(&self, theirs: (&semver::Version, &str)) -> bool {
        let ours = account::updates::current_build_id();
        account::updates::build_is_newer(theirs, env!("CARGO_PKG_VERSION"), Some(ours))
    }

    fn repo_url(&self) -> &'static str {
        account::updates::REPO_URL
    }

    fn latest_canary_tag(&self, timeout: Duration) -> BoxFuture<'static, Result<String>> {
        Box::pin(account::updates::latest_canary_tag(timeout))
    }

    fn canary_cli_url(&self, tag: &str, target: &str) -> String {
        account::updates::canary_cli_url(tag, target)
    }

    fn published_sha256<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(account::updates::published_sha256(url))
    }

    fn handing_off(&self) -> bool {
        keep::handing_off()
    }

    fn alphaxiv_access(&self) -> BoxFuture<'static, Result<Option<serde_json::Value>>> {
        Box::pin(async {
            match account::alphaxiv::forwardable().await? {
                Some(access) => Ok(Some(serde_json::to_value(access)?)),
                None => Ok(None),
            }
        })
    }

    fn spa(&self, uri: Uri) -> BoxFuture<'static, Response> {
        Box::pin(crate::commands::up::spa(uri))
    }

    fn workspace_routes(&self, session: Arc<RemoteSession>) -> Router {
        let runs = self.runs.clone();
        let ssh_connect = get(move |session, headers, ws, query| {
            gateway_ssh_connect(runs.clone(), session, headers, ws, query)
        });
        Router::new()
            .route(
                "/api/account/openresearch",
                get(|| async {
                    account::commands::openresearch_account()
                        .await
                        .map(Json)
                }),
            )
            .route(
                "/api/settings/openresearch/logout",
                post(|| async {
                    account::commands::openresearch_logout()
                        .await
                        .map(Json)
                }),
            )
            .route(
                "/api/settings/openresearch/login",
                get(crate::commands::up::sign_in::openresearch_login),
            )
            .route(
                "/api/settings/alphaxiv/login",
                get(crate::commands::up::sign_in::alphaxiv_login),
            )
            .route(
                "/api/alphaxiv/folders",
                get(|| async { account::commands::alphaxiv::alphaxiv_folders().await.map(Json) }),
            )
            .route(
                "/api/alphaxiv/papers",
                get(
                    |Query(query): Query<account::commands::alphaxiv::AlphaXivPapersQuery>| async move {
                        account::commands::alphaxiv::alphaxiv_papers(query).await.map(Json)
                    },
                ),
            )
            .route("/_orx/ssh/connect", ssh_connect)
            .route("/_orx/ssh/repair", get(gateway_ssh_repair))
            .with_state(session)
    }

    fn gateway_router(&self, workspace: Router, session: Arc<RemoteSession>) -> Router {
        let clients = self.event_clients.clone();
        workspace
            .route(
                "/api/events/ws",
                get(|ws| async move { event_socket::gateway_events(&clients, session, ws) }),
            )
            .layer(middleware::from_fn(crate::commands::up::track_active))
            .layer(middleware::from_fn(gateway_loopback_guard))
    }
}

async fn gateway_ssh_connect(
    runs: Option<Arc<::runs::Runs>>,
    State(session): State<Arc<RemoteSession>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Query(req): Query<crate::commands::up::pty::SshConnectReq>,
) -> Response {
    let expected_host = session.info.read().await.host.clone();
    if req.host.trim() != expected_host {
        return gateway_error(
            StatusCode::BAD_REQUEST,
            "SSH host does not match this session.".into(),
        );
    }
    crate::commands::up::pty::ssh_connect_to_target(runs, headers, ws, req, session.target.clone())
        .await
}

async fn gateway_ssh_repair(
    State(session): State<Arc<RemoteSession>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let (host, command) = {
        let info = session.info.read().await;
        (info.host.clone(), info.repair_command.clone())
    };
    let Some(command) = command else {
        return gateway_error(
            StatusCode::BAD_REQUEST,
            "No repair is pending for this session.".into(),
        );
    };
    crate::commands::up::pty::ssh_run_to_target(headers, ws, host, session.target.clone(), command)
        .await
}

#[derive(Clone, Copy)]
pub(crate) enum Reach {
    Loopback,
    Lan,
}

pub(crate) async fn dashboard_guard(
    State(reach): State<Reach>,
    request: Request,
    next: Next,
) -> Response {
    loopback_guard_inner(request, next, true, reach).await
}

async fn gateway_loopback_guard(request: Request, next: Next) -> Response {
    loopback_guard_inner(request, next, false, Reach::Loopback).await
}

async fn loopback_guard_inner(
    request: Request,
    next: Next,
    allow_dev_origin: bool,
    reach: Reach,
) -> Response {
    if let Reach::Lan = reach {
        let peer = request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|info| info.0.ip());
        if !peer.is_some_and(private_address) {
            return secure_response(remote::gateway::gateway_error(
                StatusCode::FORBIDDEN,
                "This dashboard only serves its private network.".into(),
            ));
        }
    }
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    let Some(host) = host.filter(|value| host_allowed(value, reach)) else {
        return secure_response(remote::gateway::gateway_error(
            StatusCode::BAD_REQUEST,
            "Invalid Host header.".into(),
        ));
    };
    let websocket = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let unsafe_method = !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    if (unsafe_method || websocket)
        && request
            .headers()
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("cross-site"))
    {
        return secure_response(remote::gateway::gateway_error(
            StatusCode::FORBIDDEN,
            "Cross-site requests are not allowed.".into(),
        ));
    }
    if unsafe_method || websocket {
        let origin = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok());
        let expected = format!("http://{host}");
        let allowed_dev = allow_dev_origin
            .then(remote::gateway::validated_dev_origin)
            .flatten();
        let valid = origin.is_none() && !websocket
            || origin
                .is_some_and(|value| value == expected || allowed_dev.as_deref() == Some(value));
        if !valid {
            return secure_response(remote::gateway::gateway_error(
                StatusCode::FORBIDDEN,
                "Invalid Origin header.".into(),
            ));
        }
    }
    secure_response(next.run(request).await)
}

fn secure_response(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    let html = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    if html && !headers.contains_key(header::CONTENT_SECURITY_POLICY) {
        headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
        headers.insert(
            "content-security-policy",
            HeaderValue::from_static("frame-ancestors 'none'"),
        );
    }
    response
}

/// A literal address or `localhost`, never another name, which defeats DNS rebinding.
pub(crate) fn host_allowed(value: &str, reach: Reach) -> bool {
    let host = if value.starts_with('[') {
        value
            .split_once(']')
            .map(|(host, _)| host.trim_start_matches('['))
            .unwrap_or(value)
    } else {
        value.split_once(':').map(|(host, _)| host).unwrap_or(value)
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| match reach {
                Reach::Loopback => address.is_loopback(),
                Reach::Lan => private_address(address),
            })
}

fn private_address(address: std::net::IpAddr) -> bool {
    let std::net::IpAddr::V4(v4) = address else {
        return false;
    };
    let [first, second, ..] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || (first == 100 && second & 0xc0 == 64)
}

pub async fn run(host: &str, args: UpArgs) -> Result<()> {
    let manager = RemoteSessionManager::new(Arc::new(Orx::default()));
    eprintln!("orx up --remote: preparing {host}…");
    let (_, session) = manager
        .create(
            host.to_string(),
            RemoteUiPreferences::default(),
            Some(args.port),
        )
        .await?;
    let session = loop {
        let current = manager
            .get(&session.id)
            .await
            .ok_or_else(|| anyhow!("Remote session ended before it started."))?;
        match current.status {
            RemoteSessionStatus::Connected => break current,
            RemoteSessionStatus::NeedsInstall => {
                return Err(anyhow!(
                    "OpenResearch is not installed for {} on {host}. Open the local dashboard to install it with configurable paths.",
                    current.user.as_deref().unwrap_or("the selected user")
                ));
            }
            RemoteSessionStatus::NeedsUpdate if current.error.is_none() => {
                let updating = current
                    .install_paths
                    .as_ref()
                    .is_some_and(|paths| updates_itself(host, &paths.binary));
                if updating {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }

                return Err(anyhow!(
                    "'{host}' runs OpenResearch {}, older than this computer's {}. Open the local dashboard (`orx up`), reconnect it and choose Update; its running work is kept.",
                    current
                        .build_id
                        .as_deref()
                        .or(current.version.as_deref())
                        .unwrap_or("unknown"),
                    account::updates::current_build_id()
                ));
            }
            RemoteSessionStatus::NeedsLocalUpdate => {
                return Err(anyhow!(laptop_outdated(
                    &Orx::default(),
                    host,
                    current.build_id.as_deref(),
                    current.version.as_deref().unwrap_or("unknown"),
                )));
            }
            RemoteSessionStatus::NeedsUpdate | RemoteSessionStatus::Disconnected => {
                return Err(anyhow!(
                    "Could not open {host}: {}",
                    current
                        .error
                        .as_deref()
                        .unwrap_or("remote connection failed")
                ));
            }
            _ => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    };
    eprintln!("orx up --remote: dashboard on {}", session.gateway_url);
    if !args.no_browser {
        browser::open_dashboard(
            &session.gateway_url,
            account::telemetry::UpLaunchMode::Remote,
        );
    }
    eprintln!("orx up --remote: press Ctrl-C to stop.");
    let _ = tokio::signal::ctrl_c().await;
    manager.shutdown().await;
    Ok(())
}
