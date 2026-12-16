use api::{bad_request, not_found, Agent, Command, Method, OkReply, UnlistedCode, OK};
use serde::{Deserialize, Serialize};

use super::{Cx, EntryPath, OpenCodeError};

pub struct ListLocalModels;

impl Command for ListLocalModels {
    const NAME: &'static str = "localModels.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/local-models";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = Vec<crate::opencode::local_models::ConnectionView>;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Vec<crate::opencode::local_models::ConnectionView>, OpenCodeError>
    {
        Ok(crate::opencode::local_models::list()?)
    }
}

pub struct DiscoverLocalModels;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModels {
    models: Vec<String>,
    owned_by: Option<String>,
}

impl Command for DiscoverLocalModels {
    const NAME: &'static str = "localModels.discover";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/local-models/discover";
    type Path = ();
    type Input = crate::opencode::local_models::Probe;
    type Output = DiscoveredModels;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        req: crate::opencode::local_models::Probe,
    ) -> std::result::Result<DiscoveredModels, OpenCodeError> {
        let listing = crate::opencode::local_models::listing(&req)
            .await
            .map_err(
                |e| match e.downcast_ref::<crate::opencode::local_models::Unlisted>() {
                    Some(unlisted) => OpenCodeError::Unlisted(
                        match unlisted {
                            crate::opencode::local_models::Unlisted::Unreachable { .. } => {
                                UnlistedCode::Unreachable
                            }
                            crate::opencode::local_models::Unlisted::NeedsKey => {
                                UnlistedCode::NeedsKey
                            }
                            crate::opencode::local_models::Unlisted::NoModels => {
                                UnlistedCode::NoModels
                            }
                        },
                        unlisted.to_string(),
                    ),
                    None => bad_request(e.to_string()).into(),
                },
            )?;
        Ok(DiscoveredModels {
            models: listing.models,
            owned_by: listing.owned_by,
        })
    }
}

pub struct CheckLocalModel;

#[derive(Serialize, schemars::JsonSchema)]
pub struct CheckedModels {
    models: Vec<String>,
}

impl Command for CheckLocalModel {
    const NAME: &'static str = "localModels.check";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/local-models/{id}/check";
    type Path = EntryPath;
    type Input = ();
    type Output = CheckedModels;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<CheckedModels, OpenCodeError> {
        let connection = crate::opencode::local_models::read()?
            .remove(&id)
            .ok_or_else(|| not_found("model connection"))?;
        let models =
            crate::opencode::local_models::discover(&crate::opencode::local_models::Probe {
                base_url: connection.base_url,
                api_key: connection.api_key,
            })
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        Ok(CheckedModels { models })
    }
}

pub struct ConnectLocalModel;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct ConnectedModel {
    pub model: String,
    created: bool,
}

impl Command for ConnectLocalModel {
    const NAME: &'static str = "localModels.connect";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/local-models";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = crate::opencode::local_models::Connect;
    type Output = ConnectedModel;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        req: crate::opencode::local_models::Connect,
    ) -> std::result::Result<ConnectedModel, OpenCodeError> {
        let (model, created) = crate::opencode::local_models::connect(req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        cx.app.recheck_opencode().await;
        Ok(ConnectedModel { model, created })
    }
}

pub struct RemoveLocalModel;

#[derive(Deserialize, schemars::JsonSchema)]
pub struct RemoveLocalModelQuery {
    model: Option<String>,
}

impl Command for RemoveLocalModel {
    const NAME: &'static str = "localModels.remove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/local-models/{id}";
    type Path = EntryPath;
    type Input = RemoveLocalModelQuery;
    type Output = OkReply;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        query: RemoveLocalModelQuery,
    ) -> std::result::Result<OkReply, OpenCodeError> {
        crate::opencode::local_models::remove(&id, query.model.as_deref())?;
        cx.app
            .prune_opencode_provider(&id, query.model.as_deref())
            .await;
        Ok(OK)
    }
}
