use api::{bad_request, not_found, Agent, ApiError, Command, Method, OkReply, StatusCode, OK};
use serde::Deserialize;
use system::error::anyhow;

use super::{CreatedId, Cx, EntryPath, OpenCodeError};
pub use agents_opencode::local_models::AddProvider;

pub async fn require_opencode(
) -> std::result::Result<agents_opencode::ResolvedBinary, OpenCodeError> {
    Ok(agents_opencode::resolve_binary().await?)
}

pub struct ListOpenCodeProviders;

impl Command for ListOpenCodeProviders {
    const NAME: &'static str = "opencode.providers.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/opencode/providers";
    const AGENT: Agent = Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = Vec<agents_opencode::local_models::ProviderView>;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Vec<agents_opencode::local_models::ProviderView>, OpenCodeError> {
        Ok(agents_opencode::local_models::provider_list()?)
    }
}

pub struct AddOpenCodeProvider;

impl Command for AddOpenCodeProvider {
    const NAME: &'static str = "opencode.providers.add";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/opencode/providers";
    type Path = ();
    type Input = agents_opencode::local_models::AddProvider;
    type Output = CreatedId;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        req: agents_opencode::local_models::AddProvider,
    ) -> std::result::Result<CreatedId, OpenCodeError> {
        let binary = agents_opencode::resolve_binary().await.ok();
        let id = agents_opencode::signin::add_provider(binary.as_ref(), req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        cx.catalog.recheck_local_models().await;
        Ok(CreatedId { id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveOpenCodeKeyReq {
    api_key: String,
}

pub struct ReplaceOpenCodeKey;

impl Command for ReplaceOpenCodeKey {
    const NAME: &'static str = "opencode.providers.replaceKey";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/opencode/providers/{id}/key";
    type Path = EntryPath;
    type Input = SaveOpenCodeKeyReq;
    type Output = OkReply;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        req: SaveOpenCodeKeyReq,
    ) -> std::result::Result<OkReply, OpenCodeError> {
        if !agents_opencode::local_models::providers()?.contains_key(&id) {
            return Err(not_found("provider").into());
        }
        agents_opencode::local_models::replace_key(&id, &req.api_key)
            .map_err(|e| bad_request(e.to_string()))?;
        cx.catalog.recheck_local_models().await;
        Ok(OK)
    }
}

pub struct RemoveFoundProvider;

impl Command for RemoveFoundProvider {
    const NAME: &'static str = "opencode.foundProviders.remove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/opencode/found-providers/{id}";
    type Path = EntryPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx;
        state.host.admit(api::Admit::DataDir)?;
        if !agents_opencode::local_models::is_found_provider_id(&id) {
            return Err(bad_request("Choose a provider your OpenCode has."));
        }
        if agents_opencode::local_models::providers()?.contains_key(&id)
            || agents_opencode::local_models::read()?.contains_key(&id)
        {
            return Err(bad_request(
                "OpenResearch added this provider. Remove it from its own row in Settings → Agents.",
            ));
        }

        let provider = id.clone();
        let key = format!("opencode:{id}");
        tokio::task::spawn_blocking(move || {
            agents_opencode::delete_found_provider(&id)?;
            agents_shared::accounts::profiles::forget(&key)
        })
        .await
        .map_err(|e| anyhow!("Provider removal failed: {e}"))?
        .map_err(|error| {
            let status = if error
                .downcast_ref::<agents_opencode::FoundProviderGone>()
                .is_some()
            {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            ApiError(status, error.to_string())
        })?;
        state.catalog.prune_provider(&provider, None).await;
        Ok(OK)
    }
}

pub struct RemoveOpenCodeProvider;

impl Command for RemoveOpenCodeProvider {
    const NAME: &'static str = "opencode.providers.remove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/opencode/providers/{id}";
    type Path = EntryPath;
    type Input = ();
    type Output = OkReply;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<OkReply, OpenCodeError> {
        cx.sign_ins.cancel_integration(&id).await;
        if let Some(record) = agents_opencode::local_models::providers()?.get(&id) {
            if matches!(
                record.credential,
                agents_opencode::local_models::ProviderCredential::Oauth
            ) {
                agents_opencode::signin::sign_out(&require_opencode().await?, &id).await?;
            }
        }
        agents_opencode::local_models::remove_provider(&id)?;
        cx.catalog.prune_provider(&id, None).await;
        Ok(OK)
    }
}

pub struct ListOpenCodeIntegrations;

impl Command for ListOpenCodeIntegrations {
    const NAME: &'static str = "opencode.integrations";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/opencode/integrations";
    type Path = ();
    type Input = ();
    type Output = Vec<agents_opencode::signin::Integration>;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Vec<agents_opencode::signin::Integration>, OpenCodeError> {
        let binary = require_opencode().await?;
        Ok(agents_opencode::signin::integrations(&binary).await?)
    }
}

pub struct StartOpenCodeSignIn;

impl Command for StartOpenCodeSignIn {
    const NAME: &'static str = "opencode.signIn.start";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/opencode/sign-in";
    type Path = ();
    type Input = agents_opencode::signin::SignIn;
    type Output = agents_opencode::signin::SignInStarted;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        req: agents_opencode::signin::SignIn,
    ) -> std::result::Result<agents_opencode::signin::SignInStarted, OpenCodeError> {
        let binary = require_opencode().await?;
        Ok(cx
            .sign_ins
            .start(&binary, req)
            .await
            .map_err(|e| bad_request(e.to_string()))?)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SignInPath {
    attempt: String,
}

pub struct OpenCodeSignInStatus;

impl Command for OpenCodeSignInStatus {
    const NAME: &'static str = "opencode.signIn.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}";
    type Path = SignInPath;
    type Input = ();
    type Output = agents_opencode::signin::SignInStatus;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SignInPath { attempt }: SignInPath,
        (): (),
    ) -> std::result::Result<agents_opencode::signin::SignInStatus, OpenCodeError> {
        let status = cx
            .sign_ins
            .status(&attempt)
            .ok_or_else(|| not_found("sign-in"))?;
        if matches!(status, agents_opencode::signin::SignInStatus::Complete) {
            cx.catalog.recheck_local_models().await;
        }
        Ok(status)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct OpenCodeSignInCode {
    code: String,
}

pub struct SendOpenCodeSignInCode;

impl Command for SendOpenCodeSignInCode {
    const NAME: &'static str = "opencode.signIn.code";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}/code";
    type Path = SignInPath;
    type Input = OpenCodeSignInCode;
    type Output = OkReply;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SignInPath { attempt }: SignInPath,
        req: OpenCodeSignInCode,
    ) -> std::result::Result<OkReply, OpenCodeError> {
        if cx.sign_ins.status(&attempt).is_none() {
            return Err(not_found("sign-in").into());
        }
        cx.sign_ins
            .code(&attempt, req.code)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        Ok(OK)
    }
}

pub struct CancelOpenCodeSignIn;

impl Command for CancelOpenCodeSignIn {
    const NAME: &'static str = "opencode.signIn.cancel";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}";
    type Path = SignInPath;
    type Input = ();
    type Output = OkReply;
    type Error = OpenCodeError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SignInPath { attempt }: SignInPath,
        (): (),
    ) -> std::result::Result<OkReply, OpenCodeError> {
        cx.sign_ins.cancel(&attempt).await;
        Ok(OK)
    }
}
