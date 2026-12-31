use super::*;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub(super) struct LitSourcesSettings {
    alphaxiv: bool,
    openalex: bool,
    biorxiv: bool,
    pubmed: bool,
}

fn lit_sources_json() -> Result<LitSourcesSettings> {
    let disabled = system::settings::read()?.disabled_lit_sources;
    let enabled = |name: &str| !disabled.iter().any(|d| d == name);
    Ok(LitSourcesSettings {
        alphaxiv: enabled(crate::LitSource::Alphaxiv.as_str()),
        openalex: enabled(crate::LitSource::Openalex.as_str()),
        biorxiv: enabled(crate::LitSource::Biorxiv.as_str()),
        pubmed: enabled(crate::LitSource::Pubmed.as_str()),
    })
}

pub(super) struct GetLitSources;

impl command::Command for GetLitSources {
    const NAME: &'static str = "settings.litSources.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/lit-sources";
    type Path = ();
    type Input = ();
    type Output = LitSourcesSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<LitSourcesSettings, ApiError> {
        Ok(tokio::task::spawn_blocking(lit_sources_json)
            .await
            .context("lit-sources task failed")
            .map_err(ApiError::from)??)
    }
}

pub(crate) struct EffectiveLitSources;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisabledLitSources {
    pub(crate) disabled_lit_sources: Vec<String>,
}

impl command::Command for EffectiveLitSources {
    const NAME: &'static str = "settings.litSources.effective";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/lit-sources/effective";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = DisabledLitSources;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<DisabledLitSources, ApiError> {
        let caller = cx.caller()?;
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::current_project(&store, &caller)?;
            let disabled_lit_sources = chats::disabled_lit_sources(
                &store,
                caller.chat_session_id.as_deref(),
                project.as_ref().map(|project| project.id.as_str()),
            )?;
            Ok(DisabledLitSources {
                disabled_lit_sources,
            })
        })
        .await
    }
}

pub(super) struct SetLitSources;

impl command::Command for SetLitSources {
    const NAME: &'static str = "settings.litSources.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/lit-sources";
    type Path = ();
    type Input = LitSourcesSettings;
    type Output = LitSourcesSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: LitSourcesSettings,
    ) -> std::result::Result<LitSourcesSettings, ApiError> {
        tokio::task::spawn_blocking(move || {
            let mut disabled = Vec::new();
            for (enabled, source) in [
                (req.alphaxiv, crate::LitSource::Alphaxiv),
                (req.openalex, crate::LitSource::Openalex),
                (req.biorxiv, crate::LitSource::Biorxiv),
                (req.pubmed, crate::LitSource::Pubmed),
            ] {
                if !enabled {
                    disabled.push(source.as_str().to_string());
                }
            }
            system::settings::update(|settings| settings.disabled_lit_sources = disabled)
                .context("could not save literature sources")
                .map_err(ApiError::from)?;
            Ok(lit_sources_json()?)
        })
        .await
        .context("lit-sources task failed")
        .map_err(ApiError::from)?
    }
}
