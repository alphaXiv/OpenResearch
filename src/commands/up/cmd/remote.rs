use schemars::JsonSchema;
use serde::Serialize;

use super::{Command, Cx, Method};
use crate::commands::up::compute_settings::{AddSshHostReq, AddedHost, OkReply};
use crate::commands::up::remote_hosts::{
    self as settings, AddRemoteHostReq, RemoteHosts, UpdatedHost,
};
use crate::commands::up::{bad_request, not_found, ApiError};
use crate::commands::up_remote::RemoteSessionInfo;
use crate::error::Result;

commands!(
    Hosts,
    AddHost,
    UpdateHost,
    RemoveHost,
    Sessions,
    Session,
    Reconnect,
    UpdateSession,
    Disconnect,
);

pub(crate) struct Hosts;

impl Command for Hosts {
    const NAME: &'static str = "remote.hosts";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/remote/hosts";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = RemoteHosts;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<RemoteHosts, ApiError> {
        settings::remote_hosts().await
    }
}

pub(crate) struct AddHost;

impl Command for AddHost {
    const NAME: &'static str = "remote.addHost";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/remote/hosts";
    type Cx = Cx;
    type Path = ();
    type Input = AddRemoteHostReq;
    type Output = AddedHost;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: AddRemoteHostReq) -> Result<AddedHost, ApiError> {
        settings::add_remote_host(req).await
    }
}

pub(crate) struct UpdateHost;

impl Command for UpdateHost {
    const NAME: &'static str = "remote.updateHost";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/remote/hosts/{host}";
    type Cx = Cx;
    type Path = String;
    type Input = AddSshHostReq;
    type Output = UpdatedHost;
    type Error = ApiError;

    async fn handle(cx: Cx, host: String, req: AddSshHostReq) -> Result<UpdatedHost, ApiError> {
        settings::update_remote_host(cx.app(), host, req).await
    }
}

pub(crate) struct RemoveHost;

impl Command for RemoveHost {
    const NAME: &'static str = "remote.removeHost";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/remote/hosts/{host}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(cx: Cx, host: String, (): ()) -> Result<OkReply, ApiError> {
        settings::remove_remote_host(cx.app(), host).await
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct RemoteSessions {
    sessions: Vec<RemoteSessionInfo>,
}

pub(crate) struct Sessions;

impl Command for Sessions {
    const NAME: &'static str = "remote.sessions";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/remote/sessions";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = RemoteSessions;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), (): ()) -> Result<RemoteSessions, ApiError> {
        Ok(RemoteSessions {
            sessions: cx.app().remote_sessions.list().await,
        })
    }
}

pub(crate) struct Session;

impl Command for Session {
    const NAME: &'static str = "remote.session";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/remote/sessions/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = RemoteSessionInfo;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<RemoteSessionInfo, ApiError> {
        cx.app()
            .remote_sessions
            .get(&id)
            .await
            .ok_or_else(|| not_found("remote session"))
    }
}

pub(crate) struct Reconnect;

impl Command for Reconnect {
    const NAME: &'static str = "remote.reconnect";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/remote/sessions/{id}/reconnect";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = RemoteSessionInfo;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<RemoteSessionInfo, ApiError> {
        Ok(cx.app().remote_sessions.reconnect(&id).await?)
    }
}

pub(crate) struct UpdateSession;

impl Command for UpdateSession {
    const NAME: &'static str = "remote.update";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/remote/sessions/{id}/update";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = RemoteSessionInfo;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<RemoteSessionInfo, ApiError> {
        cx.app()
            .remote_sessions
            .update(&id)
            .await
            .map_err(bad_request)
    }
}

pub(crate) struct Disconnect;

impl Command for Disconnect {
    const NAME: &'static str = "remote.disconnect";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/remote/sessions/{id}/disconnect";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = RemoteSessionInfo;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<RemoteSessionInfo, ApiError> {
        Ok(cx.app().remote_sessions.disconnect(&id).await?)
    }
}
