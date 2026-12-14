use super::*;
use schemars::JsonSchema;

#[derive(Serialize, JsonSchema)]
pub(crate) struct RemoteHosts {
    hosts: Vec<SshHost>,
}

pub(super) async fn remote_hosts() -> Result<RemoteHosts, ApiError> {
    blocking_api(|| {
        Ok(RemoteHosts {
            hosts: list_remote_hosts(),
        })
    })
    .await
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddRemoteHostReq {
    command: String,
    keep_matched: bool,
}

pub(super) async fn add_remote_host(req: AddRemoteHostReq) -> Result<AddedHost, ApiError> {
    blocking_api(move || {
        let added = add_saved_host(crate::jobs::ssh::hosts::List::Remotes, &req.command)?;
        orx_remote::session::set_keeps_matched(&added.host, req.keep_matched)?;
        Ok(added)
    })
    .await
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct UpdatedHost {
    host: String,
    changed: bool,
}

pub(super) async fn update_remote_host(
    state: &AppState,
    host: String,
    req: AddSshHostReq,
) -> Result<UpdatedHost, ApiError> {
    let existing = host.clone();
    let command = req.command;
    let (next_host, changed) =
        tokio::task::spawn_blocking(move || -> Result<(String, bool), ApiError> {
            let block = crate::jobs::ssh::hosts::parse(&command).map_err(bad_request)?;
            match crate::jobs::ssh::hosts::update(
                crate::jobs::ssh::hosts::List::Remotes,
                &existing,
                &block,
            )? {
                crate::jobs::ssh::hosts::UpdateOutcome::Updated { changed } => {
                    if changed && block.host != existing {
                        let keep = orx_system::settings::load_settings()
                            .is_some_and(|settings| settings.matched_remotes.contains(&existing));
                        orx_remote::session::set_keeps_matched(&existing, false)?;
                        orx_remote::session::set_keeps_matched(&block.host, keep)?;
                        let known = list_ssh_hosts()
                            .into_iter()
                            .chain(list_remote_hosts())
                            .any(|entry| entry.host == existing);
                        if !known {
                            if let Err(error) =
                                orx_system::keychain::save(&existing, &Default::default())
                            {
                                eprintln!("orx up: {error:#}");
                            }
                        }
                    }
                    Ok((block.host, changed))
                }
                crate::jobs::ssh::hosts::UpdateOutcome::NotFound => Err(not_found(&existing)),
                crate::jobs::ssh::hosts::UpdateOutcome::Conflict(message) => {
                    Err(ApiError(StatusCode::CONFLICT, message))
                }
            }
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("ssh host update task failed: {error}")))??;
    if changed {
        state.remote_sessions.forget(&host).await?;
    }
    Ok(UpdatedHost {
        host: next_host,
        changed,
    })
}

pub(super) async fn remove_remote_host(
    state: &AppState,
    host: String,
) -> Result<OkReply, ApiError> {
    let saved = host.clone();
    let removed = blocking_api(move || {
        let removed = remove_saved_host(crate::jobs::ssh::hosts::List::Remotes, &saved)?;
        orx_remote::session::set_keeps_matched(&saved, false)?;
        Ok(removed)
    })
    .await?;
    state.remote_sessions.forget(&host).await?;
    Ok(removed)
}
