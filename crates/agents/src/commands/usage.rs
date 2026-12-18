use api::{bad_request, blocking_api, ApiError, Command, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Cx;
use crate::usage::PLANS;
use agents_codex::{AccountError, ResetOutcome};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResetRequest {
    profile: Option<String>,
    credit_id: Option<String>,
    attempt: String,
}

pub struct ResetUsage;

#[derive(Serialize, schemars::JsonSchema)]
pub struct UsageReset {
    outcome: ResetOutcome,
}

impl Command for ResetUsage {
    const NAME: &'static str = "usage.reset";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/usage/reset";
    type Path = ();
    type Input = ResetRequest;
    type Output = UsageReset;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        request: ResetRequest,
    ) -> std::result::Result<UsageReset, ApiError> {
        if request.attempt.trim().is_empty() {
            return Err(bad_request("A reset needs an attempt key."));
        }
        let profile = request.profile.as_deref();
        let Some(reader) = PLANS.reader(&agents_contract::Harness::Codex, profile) else {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "This Codex account isn't signed in on this machine anymore.".into(),
            ));
        };
        let home = crate::usage::home(&reader)?;
        let consumed = agents_codex::consume_reset(
            agents_codex::host(),
            profile,
            &reader.bin,
            home.as_deref(),
            request.credit_id.as_deref(),
            &request.attempt,
        )
        .await;

        let claimed = PLANS.claim(
            Some((&agents_contract::Harness::Codex, profile)),
            std::time::Instant::now(),
            true,
        );
        PLANS.read(claimed).await;
        cx.host.usage_changed();

        let outcome = consumed.map_err(|error| match error {
            AccountError::Unsupported => ApiError(
                StatusCode::CONFLICT,
                match &reader.version {
                    Some(version) => {
                        format!("Codex {version} can't use resets. Update Codex, then try again.")
                    }
                    None => "This version of Codex can't use resets. Update Codex, then try again."
                        .into(),
                },
            ),
            AccountError::Rejected(message) => ApiError(
                StatusCode::BAD_GATEWAY,
                format!("Codex couldn't use the reset: {message}"),
            ),
            AccountError::Unanswered(message) => ApiError(
                StatusCode::BAD_GATEWAY,
                format!("{message} Try again; it won't use a second reset."),
            ),
        })?;
        if matches!(
            outcome,
            ResetOutcome::Reset | ResetOutcome::NothingToReset | ResetOutcome::AlreadyRedeemed
        ) {
            (cx.wiring.lift_usage_limit)(&agents_contract::Harness::Codex, profile);
        }
        Ok(UsageReset { outcome })
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityInvocation {
    pub payload: Value,
    pub execution_id: Option<String>,
}

pub struct RecordAntigravityInvocation;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub struct InvocationRecorded {}

impl Command for RecordAntigravityInvocation {
    const NAME: &'static str = "usage.antigravityInvocation";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/usage/antigravity-invocations";
    type Path = ();
    type Input = AntigravityInvocation;
    type Output = InvocationRecorded;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        invocation: AntigravityInvocation,
    ) -> std::result::Result<InvocationRecorded, ApiError> {
        blocking_api(move || {
            (cx.wiring.record_antigravity_invocation)(
                &invocation.payload,
                invocation.execution_id.as_deref(),
            )?;
            Ok(InvocationRecorded {})
        })
        .await
    }
}
