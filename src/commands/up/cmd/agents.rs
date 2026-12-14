use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::{Acknowledged, Command, Cx, Method, Source};
use crate::commands::up::{blocking_api, harness_setup, usage, ApiError};
use crate::error::Result;
use crate::store::{Store, StoreExt};
pub(crate) use orx_turns::commands::agents::*;

commands!(
    Harnesses,
    HarnessSnapshot,
    AllowClaudeRootFullAccess,
    RemoveHarnessInstall,
    SetupCommands,
    AcpHarnesses,
    CreateAcpHarness,
    TestAcpHarness,
    AcpPresets,
    UpdateAcpHarness,
    DeleteAcpHarness,
    EditAgent,
    CreateAgentProfile,
    DeleteAgentProfile,
    AgentStatus,
    LocalModels,
    ConnectLocalModel,
    DiscoverLocalModels,
    CheckLocalModel,
    RemoveLocalModel,
    OpenCodeProviders,
    AddOpenCodeProvider,
    RemoveOpenCodeProvider,
    RemoveFoundProvider,
    ReplaceOpenCodeKey,
    OpenCodeIntegrations,
    StartOpenCodeSignIn,
    OpenCodeSignInStatus,
    CancelOpenCodeSignIn,
    OpenCodeSignInCode,
    Usage,
    RefreshUsage,
    ResetUsage,
    ClearUsageLimit,
    RecordAntigravityInvocation,
    Skills,
    Skill,
    UserSkills,
    UploadUserSkill,
    DeleteUserSkill,
    UserSkill,
    UpdateUserSkill,
    Instructions,
    SaveInstructions,
    LatexTemplates,
    UploadLatexTemplate,
    DeleteLatexTemplate,
);

pub(crate) struct SetupCommands;

impl Command for SetupCommands {
    const NAME: &'static str = "harnesses.setupCommands";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/harnesses/setup/commands";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = harness_setup::SetupCommandsByAgent;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<harness_setup::SetupCommandsByAgent, ApiError> {
        Ok(harness_setup::commands())
    }
}

pub(crate) struct Usage;

impl Command for Usage {
    const NAME: &'static str = "usage.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/usage";
    type Cx = Cx;
    type Path = ();
    type Input = usage::UsageQuery;
    type Output = crate::local::usage::UsageReport;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        query: usage::UsageQuery,
    ) -> Result<crate::local::usage::UsageReport, ApiError> {
        usage::report(cx.app(), query, false).await
    }
}

pub(crate) struct RefreshUsage;

impl Command for RefreshUsage {
    const NAME: &'static str = "usage.refresh";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/refresh";
    const SOURCE: Option<Source> = Some(Source::Query);
    type Cx = Cx;
    type Path = ();
    type Input = usage::UsageQuery;
    type Output = crate::local::usage::UsageReport;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        query: usage::UsageQuery,
    ) -> Result<crate::local::usage::UsageReport, ApiError> {
        usage::report(cx.app(), query, true).await
    }
}

pub(crate) struct ResetUsage;

impl Command for ResetUsage {
    const NAME: &'static str = "usage.reset";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/reset";
    type Cx = Cx;
    type Path = ();
    type Input = usage::ResetRequest;
    type Output = usage::Reset;
    type Error = ApiError;

    async fn handle(cx: Cx, (): (), request: usage::ResetRequest) -> Result<usage::Reset, ApiError> {
        usage::reset(cx.app(), request).await
    }
}

pub(crate) struct ClearUsageLimit;

impl Command for ClearUsageLimit {
    const NAME: &'static str = "usage.clearLimit";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/limit/clear";
    type Cx = Cx;
    type Path = ();
    type Input = usage::ClearLimitRequest;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (): (),
        request: usage::ClearLimitRequest,
    ) -> Result<Acknowledged, ApiError> {
        usage::clear_limit(cx.app(), request)?;
        Ok(OK)
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AntigravityInvocation {
    pub(crate) payload: Value,
    pub(crate) execution_id: Option<String>,
}

pub(crate) struct RecordAntigravityInvocation;

impl Command for RecordAntigravityInvocation {
    const NAME: &'static str = "usage.recordAntigravityInvocation";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/usage/antigravity-invocations";
    type Cx = Cx;
    type Path = ();
    type Input = AntigravityInvocation;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        invocation: AntigravityInvocation,
    ) -> Result<Done, ApiError> {
        blocking_api(move || {
            crate::commands::mcp::record_post_invocation(
                &Store::open()?,
                &invocation.payload,
                invocation.execution_id.as_deref(),
            )?;
            Ok(Done {})
        })
        .await
    }
}
