use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::RequestExt as _;
use axum::{Json, Router};
use futures::stream::{try_unfold, TryStreamExt as _};
use serde::Serialize;

use super::connect::{
    disconnect_session, reconnect_session, reconnect_session_inner, HEALTH_TIMEOUT,
};
use super::discover::{discover, RemoteInstallPaths, RemoteOrx};
use super::host_control::{parse_control_response, remote_host_cmd, remote_host_control_status};
use super::proxy::{
    in_rounds, proxy_request, serves_file, unless_stuck, FILE_SILENT_TICKS, LATE_FILES,
    LATE_FILES_AT_ONCE,
};
use super::session::{Record, Session};
use super::update::{install_and_connect, update_session};
use super::version::set_keeps_matched;
use super::{
    update_session_if_current, Contact, OverSocket, RemoteInstallPathsInfo, RemoteSession,
    RemoteSessionInfo, RemoteSessionStatus, Upload,
};
use crate::host::{ControlResponse, HostDescriptor, RestartReq};
use system::error::{anyhow, Error, Result};
use system::process::sh_quote;

pub(super) fn workspace_router(session: Arc<RemoteSession>) -> Router {
    Router::new()
        .route("/_orx/runtime", get(gateway_runtime))
        .route("/_orx/install", post(gateway_install))
        .route("/_orx/update", post(gateway_update))
        .route("/_orx/reconnect", post(gateway_reconnect))
        .route("/_orx/start-host", post(gateway_start_new_host))
        .route("/_orx/disconnect", post(gateway_disconnect))
        .route(
            "/_orx/stop-host",
            get(gateway_stop_host_preview).post(gateway_stop_host),
        )
        .fallback(gateway_fallback)
        .with_state(session.clone())
        .merge(session.laptop.clone().workspace_routes(session))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RuntimeInfo {
    Local {
        version: &'static str,
        #[schemars(extend("enum" = ["production", "development"]))]
        build_channel: &'static str,
    },
    Ssh {
        version: &'static str,
        #[schemars(extend("enum" = ["production", "development"]))]
        build_channel: &'static str,
        session: Box<RemoteSessionInfo>,
    },
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StopHostPreview {
    instance_id: String,
    #[serde(flatten)]
    preview: crate::host::StopPreview,
}

async fn gateway_runtime(State(session): State<Arc<RemoteSession>>) -> Json<RuntimeInfo> {
    Json(RuntimeInfo::Ssh {
        version: env!("CARGO_PKG_VERSION"),
        build_channel: session.laptop.build_channel(),
        session: Box::new(session.info.read().await.clone()),
    })
}

async fn gateway_install(
    State(session): State<Arc<RemoteSession>>,
    Json(paths): Json<RemoteInstallPathsInfo>,
) -> Response {
    match install_and_connect(session, Some(paths), RestartReq::default()).await {
        Ok(info) => Json(serde_json::json!(info)).into_response(),
        Err(error) => gateway_error(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

async fn gateway_update(
    State(session): State<Arc<RemoteSession>>,
    stops: Option<Json<Option<RestartReq>>>,
) -> Response {
    let host = session.info.read().await.host.clone();
    if let Err(error) = set_keeps_matched(&host, true) {
        return gateway_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    }
    let stops = stops.and_then(|Json(stops)| stops).unwrap_or_default();
    match update_session(session, stops).await {
        Ok(info) => Json(serde_json::json!(info)).into_response(),
        Err(error) => gateway_error(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

async fn gateway_reconnect(State(session): State<Arc<RemoteSession>>) -> Response {
    Json(serde_json::json!(reconnect_session(session).await)).into_response()
}

async fn gateway_start_new_host(State(session): State<Arc<RemoteSession>>) -> Response {
    {
        let mut info = session.info.write().await;
        info.can_start_new_host = false;
    }
    Json(serde_json::json!(
        reconnect_session_inner(session, true).await
    ))
    .into_response()
}

async fn gateway_disconnect(State(session): State<Arc<RemoteSession>>) -> Response {
    match disconnect_session(&session).await {
        Ok(_) => Json(serde_json::json!(session.info.read().await.clone())).into_response(),
        Err(error) => gateway_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

async fn gateway_stop_host_preview(State(session): State<Arc<RemoteSession>>) -> Response {
    match tokio::time::timeout(system::clock::paced(HEALTH_TIMEOUT), async {
        let (mut ssh, descriptor, preview, _, _) = remote_stop_context(&session).await?;
        ssh.quit().await?;
        Ok::<_, system::error::Error>((descriptor, preview))
    })
    .await
    .unwrap_or_else(|_| {
        Err(anyhow!(
            "ssh {0} failed (exit 255): Timed out checking the OpenResearch host on '{0}'.",
            session.target.dest
        ))
    }) {
        Ok((descriptor, preview)) => Json(StopHostPreview {
            instance_id: descriptor.instance_id,
            preview,
        })
        .into_response(),
        Err(error) => gateway_error(StatusCode::CONFLICT, error.to_string()),
    }
}

async fn gateway_stop_host(
    State(session): State<Arc<RemoteSession>>,
    Json(request): Json<crate::host::StopRequest>,
) -> Response {
    let result = async {
        let (mut ssh, _, _, remote_orx, paths) = remote_stop_context(&session).await?;
        let body = sh_quote(&serde_json::to_string(&request)?);
        let cmd = remote_host_cmd(&remote_orx.path, &paths, "stop")?;
        let output = ssh
            .run(
                Record::Stop,
                &format!("printf '%s\\n' {body} | {{ {cmd}; }}"),
            )
            .await?;
        ssh.quit().await?;
        parse_control_response(&output.stdout)
            .ok_or_else(|| anyhow!("The remote OpenResearch host returned an invalid response."))
    }
    .await;
    match result {
        Ok(ControlResponse::Accepted) => {
            let generation = match disconnect_session(&session).await {
                Ok(generation) => generation,
                Err(error) => {
                    return gateway_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
                }
            };
            update_session_if_current(&session, generation, |info| {
                info.can_start_new_host = true;
            })
            .await;
            (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({ "accepted": true })),
            )
                .into_response()
        }
        Ok(ControlResponse::Conflict {
            error,
            descriptor,
            preview,
        }) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": error,
                "instanceId": descriptor.instance_id,
                "activeTurnCount": preview.active_turn_count,
                "queuedMessageCount": preview.queued_message_count,
                "pendingPermissionCount": preview.pending_permission_count,
                "activeRunCount": preview.active_run_count,
                "attachmentCount": preview.attachment_count,
            })),
        )
            .into_response(),
        Ok(ControlResponse::Error { error }) => gateway_error(StatusCode::CONFLICT, error),
        Ok(_) => gateway_error(
            StatusCode::BAD_GATEWAY,
            "Unexpected remote OpenResearch stop response.".into(),
        ),
        Err(error) => gateway_error(StatusCode::BAD_GATEWAY, error.to_string()),
    }
}

async fn remote_stop_context(
    session: &RemoteSession,
) -> Result<(
    Session,
    HostDescriptor,
    crate::host::StopPreview,
    RemoteOrx,
    RemoteInstallPaths,
)> {
    let info = session.info.read().await.clone();
    if info.status == RemoteSessionStatus::Disconnected && info.needs_user.is_some() {
        return Err(anyhow!("{}", info.error.unwrap_or_default()));
    }
    let host = info.host;
    let mut ssh = Session::open(&session.target, &host, None, HEALTH_TIMEOUT).await?;
    let (paths, remote_orx) = discover(&mut ssh, true).await?;
    let remote_orx =
        remote_orx.ok_or_else(|| anyhow!("OpenResearch is no longer installed on '{host}'."))?;
    let (descriptor, preview) = remote_host_control_status(&mut ssh, &remote_orx.path, &paths)
        .await?
        .ok_or_else(|| anyhow!("The persistent OpenResearch host is not running."))?;
    Ok((ssh, descriptor, preview, remote_orx, paths))
}

pub fn gateway_error(status: StatusCode, error: String) -> Response {
    (status, Json(serde_json::json!({ "error": error }))).into_response()
}

async fn gateway_fallback(State(session): State<Arc<RemoteSession>>, request: Request) -> Response {
    let path = request.uri().path();
    if path != "/api" && !path.starts_with("/api/") {
        let Some(origin) = &session.dev_origin else {
            return session.laptop.spa(request.uri().clone()).await;
        };
        let build_id = session.laptop.build_id();
        return proxy_request(&session.client, build_id, request, origin, None)
            .await
            .unwrap_or_else(|error| gateway_error(StatusCode::BAD_GATEWAY, error.to_string()));
    }

    let unavailable = || {
        gateway_error(
            StatusCode::BAD_GATEWAY,
            "The remote OpenResearch connection is unavailable.".into(),
        )
    };
    let upload = request.extensions().get::<Upload>().cloned();
    let streams_up = matches!(path, "/api/projects/import" | "/api/chat/attachments");
    let over_socket = request.extensions().get::<OverSocket>().is_some();
    let file = request.method() == Method::GET && !over_socket && serves_file(path);
    let read = matches!(*request.method(), Method::GET | Method::HEAD)
        && !request.headers().contains_key(header::UPGRADE);
    let request = if streams_up {
        request
    } else {
        request.with_limited_body()
    };
    let (parts, mut body) = request.into_parts();
    loop {
        let upstream = session.upstream.borrow().clone();
        let Some(route) = &upstream.route else {
            return unavailable();
        };
        let origin = format!("http://127.0.0.1:{}", route.port);
        let body = match &upload {
            Some(upload) => upload.body(),
            None => std::mem::take(&mut body),
        };
        let body = if streams_up {
            in_rounds(session.clone(), upstream.clone(), body)
        } else {
            body
        };
        let sent = proxy_request(
            &session.client,
            session.laptop.build_id(),
            Request::from_parts(parts.clone(), body),
            &origin,
            Some(&route.token),
        );
        let answer = if streams_up {
            Ok(sent.await.inspect(|_| route.heard()))
        } else if file && *route.contact.borrow() == Contact::Silent {
            drop(sent);
            Err(anyhow!("it still answers nothing"))
        } else {
            let crowded = LATE_FILES.available_permits() == 0
                && session.late_files.available_permits() < LATE_FILES_AT_ONCE;
            let patience = if crowded { 0 } else { FILE_SILENT_TICKS };
            unless_stuck(&session, &upstream, file.then_some(patience), sent).await
        };

        if upload.is_some() && matches!(answer, Ok(Err(_))) && !session.is_current(route) {
            use RemoteSessionStatus::{Connected, Connecting, Reconnecting};
            let deadline = Instant::now() + HEALTH_TIMEOUT;
            while Instant::now() < deadline
                && session.upstream.borrow().route.is_none()
                && matches!(
                    session.info.read().await.status,
                    Connected | Connecting | Reconnecting
                )
            {
                tokio::time::sleep(system::clock::paced(Duration::from_millis(250))).await;
            }
        }

        let (status, error) = match answer {
            Ok(Ok(response)) => {
                if response.status() == StatusCode::UNAUTHORIZED
                    && (response.headers().contains_key(header::WWW_AUTHENTICATE)
                        || !session.is_current(route))
                {
                    return unavailable();
                }
                if streams_up || response.status() == StatusCode::SWITCHING_PROTOCOLS {
                    return response;
                }
                let cut = file || !read && !over_socket;
                let patience = cut.then_some(FILE_SILENT_TICKS);
                let (head, body) = response.into_parts();
                let source = (session, upstream, body.into_data_stream());
                let body = try_unfold(source, move |(session, upstream, mut data)| async move {
                    let next =
                        unless_stuck(&session, &upstream, patience, data.try_next()).await??;
                    Ok::<_, Error>(next.map(|chunk| (chunk, (session, upstream, data))))
                });
                return Response::from_parts(head, Body::from_stream(body));
            }
            Ok(Err(_))
                if (upload.is_some() || read && !file)
                    && session
                        .upstream
                        .borrow()
                        .route
                        .as_ref()
                        .is_some_and(|current| current.token != route.token) =>
            {
                continue
            }
            Ok(Err(error)) => (StatusCode::BAD_GATEWAY, error.into()),
            Err(_) if read && !file => continue,
            Err(error) => (StatusCode::GATEWAY_TIMEOUT, error),
        };
        let host = &session.info.read().await.host;
        eprintln!("orx: a request to {host} failed: {error:#}");
        let text = if file && status == StatusCode::GATEWAY_TIMEOUT {
            if *route.contact.borrow() == Contact::Silent {
                format!("{host} isn't answering. Try again in a moment.")
            } else {
                format!("This file is taking too long to load from {host}. Try again in a moment.")
            }
        } else if read || upload.is_some() {
            format!("The connection to {host} dropped. Try again.")
        } else {
            format!("The connection to {host} dropped before it answered. Check there before you try again.")
        };
        return gateway_error(status, text);
    }
}
