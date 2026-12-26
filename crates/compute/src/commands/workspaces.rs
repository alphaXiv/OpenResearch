use api::{
    bad_request, blocking_api, not_found, Agent, ApiError, Command, Method, OkReply, StatusCode,
};
use remote::gateway::RemoteSessionManager;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use system::error::anyhow;

use super::{
    add_saved_host, list_remote_hosts, list_ssh_hosts, remove_saved_host, require_saved_remote,
    AddSshHostReq, Cx, HostAdded, HostPath, SshHost,
};

type Answer<T> = std::result::Result<T, ApiError>;

#[derive(Deserialize, JsonSchema)]
pub struct RemoteSessionPath {
    id: String,
}

#[derive(Serialize, JsonSchema)]
pub struct RemoteHosts {
    #[schemars(with = "Vec<SshHost>")]
    hosts: Vec<Value>,
}

command!(
    ListRemoteHosts,
    "remote.hosts",
    GET,
    "/api/remote/hosts",
    Agent::NO,
    (),
    (),
    RemoteHosts,
    |_, (), ()| {
        blocking_api(|| {
            Ok(RemoteHosts {
                hosts: list_remote_hosts(),
            })
        })
        .await
    }
);

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddRemoteHostReq {
    command: String,
    keep_matched: bool,
}

command!(
    AddRemoteHost,
    "remote.addHost",
    POST,
    "/api/remote/hosts",
    Agent::NO,
    (),
    AddRemoteHostReq,
    HostAdded,
    |_, (), req| {
        blocking_api(move || {
            let added = add_saved_host(remote::ssh::hosts::List::Remotes, &req.command)?;
            remote::gateway::set_keeps_matched(&added.host, req.keep_matched)?;
            Ok(added)
        })
        .await
    }
);

#[derive(Serialize, JsonSchema)]
pub struct RemoteHostUpdated {
    host: String,
    changed: bool,
}

command!(
    UpdateRemoteHost,
    "remote.updateHost",
    PUT,
    "/api/remote/hosts/{host}",
    Agent::NO,
    HostPath,
    AddSshHostReq,
    RemoteHostUpdated,
    |cx, HostPath { host }, req| update_remote_host(&cx.remote_sessions, host, req).await
);

command!(
    RemoveRemoteHost,
    "remote.removeHost",
    DELETE,
    "/api/remote/hosts/{host}",
    Agent::NO,
    HostPath,
    (),
    OkReply,
    |cx, HostPath { host }, ()| remove_remote_host(&cx.remote_sessions, host).await
);

#[derive(Serialize, JsonSchema)]
pub struct RemoteSessions {
    sessions: Vec<remote::gateway::RemoteSessionInfo>,
}

command!(
    ListRemoteSessions,
    "remote.sessions",
    GET,
    "/api/remote/sessions",
    Agent::NO,
    (),
    (),
    RemoteSessions,
    |cx, (), ()| {
        Ok(RemoteSessions {
            sessions: cx.remote_sessions.list().await,
        })
    }
);

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateRemoteSessionReq {
    host: String,
    #[serde(default)]
    ui_preferences: remote::gateway::RemoteUiPreferences,
}

#[derive(Serialize, JsonSchema)]
pub struct OpenedSession {
    #[serde(flatten)]
    session: remote::gateway::RemoteSessionInfo,
    #[serde(skip)]
    created: bool,
}

pub struct CreateRemoteSession;

impl Command for CreateRemoteSession {
    const NAME: &'static str = "remote.createSession";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/remote/sessions";
    type Path = ();
    type Input = CreateRemoteSessionReq;
    type Output = OpenedSession;
    type Error = ApiError;
    type Cx = Cx;

    fn status(output: &OpenedSession) -> StatusCode {
        if output.created {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        }
    }

    async fn handle(cx: Cx, (): (), req: CreateRemoteSessionReq) -> Answer<OpenedSession> {
        let host = req.host.trim().to_string();
        if host.is_empty() {
            return Err(bad_request("host is required"));
        }
        require_saved_remote(&host).await?;
        let (created, session) = cx
            .remote_sessions
            .create(host, req.ui_preferences, None)
            .await?;
        Ok(OpenedSession { session, created })
    }
}

command!(
    GetRemoteSession,
    "remote.session",
    GET,
    "/api/remote/sessions/{id}",
    Agent::NO,
    RemoteSessionPath,
    (),
    remote::gateway::RemoteSessionInfo,
    |cx, RemoteSessionPath { id }, ()| {
        cx.remote_sessions
            .get(&id)
            .await
            .ok_or_else(|| not_found("remote session"))
    }
);

command!(
    ReconnectRemoteSession,
    "remote.reconnect",
    POST,
    "/api/remote/sessions/{id}/reconnect",
    Agent::NO,
    RemoteSessionPath,
    (),
    remote::gateway::RemoteSessionInfo,
    |cx, RemoteSessionPath { id }, ()| Ok(cx.remote_sessions.reconnect(&id).await?)
);

command!(
    DisconnectRemoteSession,
    "remote.disconnect",
    POST,
    "/api/remote/sessions/{id}/disconnect",
    Agent::NO,
    RemoteSessionPath,
    (),
    remote::gateway::RemoteSessionInfo,
    |cx, RemoteSessionPath { id }, ()| Ok(cx.remote_sessions.disconnect(&id).await?)
);

#[derive(Deserialize, JsonSchema)]
pub struct SetUpSshKeyReq {
    account: String,
}

command!(
    SetUpRemoteSshKey,
    "remote.setUpSshKey",
    POST,
    "/api/remote/sessions/{id}/ssh-key",
    Agent::NO,
    RemoteSessionPath,
    SetUpSshKeyReq,
    remote::gateway::SshKeySetUp,
    |cx, RemoteSessionPath { id }, SetUpSshKeyReq { account }| {
        let session = cx.remote_sessions.session(&id).await?;
        let host = session.info.read().await.host.clone();
        remote::gateway::set_up_ssh_key(session, host.clone(), account)
            .await?
            .ok_or_else(|| no_such_account(&host))
    }
);

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StopSshKeyQuery {
    account: String,
    only_if_not_in_use: bool,
}

command!(
    StopRemoteSshKey,
    "remote.stopSshKey",
    DELETE,
    "/api/remote/sessions/{id}/ssh-key",
    Agent::NO,
    RemoteSessionPath,
    StopSshKeyQuery,
    remote::gateway::SshKeyStopped,
    |cx, RemoteSessionPath { id }, query| {
        let session = cx.remote_sessions.session(&id).await?;
        let host = session.info.read().await.host.clone();
        remote::gateway::stop_ssh_key(&session, &host, &query.account, query.only_if_not_in_use)
            .await?
            .ok_or_else(|| no_such_account(&host))
    }
);

fn no_such_account(host: &str) -> ApiError {
    if cfg!(windows) {
        return bad_request("OpenResearch can't set up an SSH key on Windows yet.");
    }
    ApiError(
        StatusCode::CONFLICT,
        format!("The address of '{host}' changed. Reconnect and try again."),
    )
}

async fn update_remote_host(
    remote_sessions: &RemoteSessionManager,
    host: String,
    req: AddSshHostReq,
) -> Answer<RemoteHostUpdated> {
    let existing = host.clone();
    let command = req.command;
    let (next_host, changed) =
        tokio::task::spawn_blocking(move || -> Result<(String, bool), ApiError> {
            let block = remote::ssh::hosts::parse(&command).map_err(bad_request)?;
            match remote::ssh::hosts::update(remote::ssh::hosts::List::Remotes, &existing, &block)?
            {
                remote::ssh::hosts::UpdateOutcome::Updated { changed } => {
                    if changed && block.host != existing {
                        let keep = system::settings::read()?
                            .matched_remotes
                            .contains(&existing);
                        remote::gateway::set_keeps_matched(&existing, false)?;
                        remote::gateway::set_keeps_matched(&block.host, keep)?;
                        let known =
                            list_ssh_hosts()
                                .into_iter()
                                .chain(list_remote_hosts())
                                .any(|entry| {
                                    entry.get("host").and_then(Value::as_str) == Some(&existing)
                                });
                        if !known {
                            if let Err(error) =
                                system::secrets::save(&existing, &Default::default())
                            {
                                eprintln!("orx up: {error:#}");
                            }
                        }
                    }
                    Ok((block.host, changed))
                }
                remote::ssh::hosts::UpdateOutcome::NotFound => Err(not_found(&existing)),
                remote::ssh::hosts::UpdateOutcome::Conflict(message) => {
                    Err(ApiError(StatusCode::CONFLICT, message))
                }
            }
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("ssh host update task failed: {error}")))??;
    if changed {
        remote_sessions.forget(&host).await?;
    }
    Ok(RemoteHostUpdated {
        host: next_host,
        changed,
    })
}

async fn remove_remote_host(
    remote_sessions: &RemoteSessionManager,
    host: String,
) -> Answer<OkReply> {
    let saved = host.clone();
    let removed = blocking_api(move || {
        let removed = remove_saved_host(remote::ssh::hosts::List::Remotes, &saved)?;
        remote::gateway::set_keeps_matched(&saved, false)?;
        Ok(removed)
    })
    .await?;
    remote_sessions.forget(&host).await?;
    Ok(removed)
}
