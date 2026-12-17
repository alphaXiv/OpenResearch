use api::{bad_request, ApiError, Command, Method, OkReply, OK};

use super::{Cx, EntryPath};

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpHarnessInput {
    name: String,
    executable: String,
    #[serde(default)]
    arguments: Vec<String>,
}

impl AcpHarnessInput {
    fn definition(self, id: String) -> crate::acp::runtime::Definition {
        crate::acp::runtime::Definition {
            id,
            name: self.name,
            executable: self.executable,
            arguments: self.arguments,
            unknown: Default::default(),
        }
    }
}

pub struct ListAcpHarnesses;

impl Command for ListAcpHarnesses {
    const NAME: &'static str = "harnesses.acp.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/acp";
    type Path = ();
    type Input = ();
    type Output = Vec<crate::acp::runtime::Definition>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Vec<crate::acp::runtime::Definition>, ApiError> {
        Ok(crate::acp::runtime::definitions())
    }
}

pub struct ListAcpPresets;

impl Command for ListAcpPresets {
    const NAME: &'static str = "harnesses.acp.presets";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/acp/presets";
    type Path = ();
    type Input = ();
    type Output = Vec<crate::acp::runtime::Preset>;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Vec<crate::acp::runtime::Preset>, ApiError> {
        Ok(crate::acp::runtime::presets())
    }
}

pub struct CreateAcpHarness;

impl Command for CreateAcpHarness {
    const NAME: &'static str = "harnesses.acp.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/harnesses/acp";
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = crate::acp::runtime::Definition;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> std::result::Result<crate::acp::runtime::Definition, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        crate::acp::runtime::save(definition.clone(), true).map_err(bad_request)?;
        cx.app.refresh_harness(&definition.id, true).await;
        Ok(definition)
    }
}

pub struct UpdateAcpHarness;

impl Command for UpdateAcpHarness {
    const NAME: &'static str = "harnesses.acp.update";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/harnesses/acp/{id}";
    type Path = EntryPath;
    type Input = AcpHarnessInput;
    type Output = crate::acp::runtime::Definition;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        input: AcpHarnessInput,
    ) -> std::result::Result<crate::acp::runtime::Definition, ApiError> {
        let definition = input.definition(id);
        crate::acp::runtime::save(definition.clone(), false).map_err(bad_request)?;
        cx.app.refresh_harness(&definition.id, true).await;
        Ok(definition)
    }
}

pub struct DeleteAcpHarness;

impl Command for DeleteAcpHarness {
    const NAME: &'static str = "harnesses.acp.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/harnesses/acp/{id}";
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
        crate::acp::runtime::remove(&id).map_err(bad_request)?;
        cx.app.refresh_harness(&id, true).await;
        Ok(OK)
    }
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveAcpKeyReq {
    api_key: String,
}

pub struct SaveAcpKey;

impl Command for SaveAcpKey {
    const NAME: &'static str = "harnesses.acp.saveKey";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/harnesses/acp/{id}/key";
    type Path = EntryPath;
    type Input = SaveAcpKeyReq;
    type Output = OkReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        EntryPath { id }: EntryPath,
        input: SaveAcpKeyReq,
    ) -> std::result::Result<OkReply, ApiError> {
        crate::acp::auth::save_key(&id, &input.api_key).map_err(bad_request)?;
        cx.app.refresh_harness(&id, false).await;
        Ok(OK)
    }
}

pub struct TestAcpHarness;

impl Command for TestAcpHarness {
    const NAME: &'static str = "harnesses.acp.test";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/harnesses/acp/test";
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = crate::acp::runtime::TestResult;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> std::result::Result<crate::acp::runtime::TestResult, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        let mut result = crate::acp::runtime::test_connection(&definition)
            .await
            .map_err(bad_request)?;
        result.harness_id = crate::acp::runtime::registered_definitions()
            .into_iter()
            .find(|registered| crate::acp::runtime::same_launch(registered, &definition))
            .map(|registered| registered.id);
        Ok(result)
    }
}
