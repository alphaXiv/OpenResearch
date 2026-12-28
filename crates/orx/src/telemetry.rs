pub(crate) mod harness;

use account::telemetry::UpLaunchMode;

pub(crate) fn launch_mode(args: &crate::UpArgs) -> UpLaunchMode {
    if args.remote_host {
        UpLaunchMode::RemoteHost
    } else if args.remote.is_some() {
        UpLaunchMode::Remote
    } else if args.no_browser {
        UpLaunchMode::NoBrowser
    } else if system::shell_env::detect_ssh_session().is_some() {
        UpLaunchMode::Ssh
    } else {
        UpLaunchMode::Browser
    }
}

#[cfg(test)]
mod tests {
    use account::telemetry::*;
    use serde_json::json;

    use super::harness;

    const TELEMETRY_ENV: &[&str] = &["ORX_TELEMETRY_ENV", "ORX_TELEMETRY_HOST"];

    #[tokio::test]
    #[ignore = "run by the official-build telemetry gate; destination is loopback"]
    async fn install_failure_steps_reach_the_collector() {
        use axum::{http::StatusCode, routing::post, Json, Router};
        use harness::{InstallStep, SetupAttempt};

        if !system::paths::in_test_child(TELEMETRY_ENV) {
            return;
        }
        assert_eq!(build_channel(), "production");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        // SAFETY: `in_test_child` gave this test its own process, its runtime has one thread, and
        // libtest's own thread is only waiting for it.
        unsafe { std::env::set_var("ORX_TELEMETRY_HOST", &host) };
        assert_eq!(telemetry_host(), host);
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new().route(
            ANALYTICS_PATH,
            post(move |Json(payload): Json<serde_json::Value>| {
                let sent = sent.clone();
                async move {
                    for event in payload["events"].as_array().unwrap() {
                        assert_eq!(event["name"], "cli_harness_setup");
                        let p = &event["properties"];
                        if p["outcome"] == "failed" {
                            sent.send(p["errorExcerpt"].clone()).unwrap();
                        }
                    }
                    StatusCode::ACCEPTED
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (step, expected) in [
            (None, serde_json::Value::Null),
            (
                Some(InstallStep::ReleaseLookup),
                json!("managed release lookup"),
            ),
            (
                Some(InstallStep::NativeUpdater),
                json!("native agent updater"),
            ),
            (Some(InstallStep::ManagedCopy), json!("managed agent copy")),
        ] {
            let attempt = SetupAttempt::new(&agents::Harness::OpenCode, "update", "manual");
            if let Some(step) = step {
                attempt.set_install_step(step);
            }
            attempt.record(
                "failed",
                "command",
                Some("exit_nonzero"),
                Some(1),
                Some("private.test/?token=secret"),
            );
            let observed = tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
                .await
                .unwrap();
            assert_eq!(observed, Some(expected));
        }
        flush_pending().await;
        server.abort();
    }

    #[tokio::test]
    #[ignore = "release workflow production contract gate"]
    async fn production_contract_is_accepted() {
        assert_eq!(build_channel(), "production");
        harness::assert_production_contract().await;
        let payloads = [
            build_payload(
                "chat_model_usage",
                "cli-release-contract-test",
                json!({
                    "reportId": uuid::Uuid::new_v4().to_string(), "harness": "acp:custom",
                    "chatRef": uuid::Uuid::new_v4().to_string(),
                    "model": null, "provider": null, "inputTokens": 10, "outputTokens": 5,
                    "cacheReadTokens": null, "cacheWriteTokens": null, "reasoningTokens": null,
                    "totalTokens": 15, "outcome": "done", "coverage": "complete",
                    "attribution": "unresolved", "attributionReason": "identity_not_reported",
                }),
            ),
            build_payload(
                "experiment_finished",
                "cli-release-contract-test",
                json!({
                    "harness": "acp:deepseek-harness", "model": null, "provider": null,
                    "status": "done", "attribution": "unresolved", "attributionReason": "invoker_not_linked",
                }),
            ),
            build_payload(
                "harness_setup",
                "cli-release-contract-test",
                json!({"attemptId":uuid::Uuid::new_v4().to_string(),"harness":"opencode","action":"install","trigger":"automatic","outcome":"failed","stage":"verify","reason":"not_ready","exitCode":null,"durationMs":100,"errorExcerpt":null}),
            ),
            build_payload(
                "command",
                "cli-release-contract-test",
                json!({ "command": "up" }),
            ),
            build_payload(
                "agent_output_limit_hit",
                "cli-release-contract-test",
                json!({ "harness": "codex", "request": "thread/resume" }),
            ),
            build_payload(
                "agent_output_limit_hit",
                "cli-release-contract-test",
                json!({ "harness": "claude-code", "request": null }),
            ),
            build_payload("app_started", "cli-release-contract-test", json!({})),
            build_payload(
                "telemetry_consent",
                "cli-release-contract-test",
                json!({ "agreed": true }),
            ),
            build_payload(
                "onboarding_completed",
                "cli-release-contract-test",
                json!({}),
            ),
            build_payload(
                "onboarding_research_profile_submitted",
                "cli-release-contract-test",
                json!({ "researchAreas": ["AI/ML"], "paperCount": 1 }),
            ),
            build_payload(
                "project_created",
                "cli-release-contract-test",
                json!({ "local": true }),
            ),
            build_payload(
                "project_created",
                "cli-release-contract-test",
                json!({ "local": true, "creationMode": "blank" }),
            ),
            build_payload(
                "demo_welcome_choice",
                "cli-release-contract-test",
                json!({ "choice": "explore_demo" }),
            ),
            build_payload(
                "chat_session_started",
                "cli-release-contract-test",
                json!({ "harness": "codex" }),
            ),
            build_payload(
                "chat_message_sent",
                "cli-release-contract-test",
                json!({ "harness": "codex" }),
            ),
            build_payload(
                "chat_retry_started",
                "cli-release-contract-test",
                json!({ "harness": "codex", "owner": "orx", "reason": "provider_transient", "attempt": 1 }),
            ),
            build_payload(
                "chat_retry_exhausted",
                "cli-release-contract-test",
                json!({ "harness": "codex", "owner": "orx", "reason": "provider_transient", "attempt": 3 }),
            ),
            build_payload(
                "chat_recovery_action",
                "cli-release-contract-test",
                json!({ "harness": "codex", "owner": "orx", "reason": "terminal_turn", "attempt": 2, "action": "continue" }),
            ),
            build_payload(
                "skill_invoked",
                "cli-release-contract-test",
                json!({ "skill": "reproduce-paper", "source": "slash", "harness": "codex" }),
            ),
            build_payload(
                "experiment_started",
                "cli-release-contract-test",
                json!({ "kind": "run", "local": true, "computeTarget": "local" }),
            ),
        ];
        let launch_modes = [
            UpLaunchMode::Browser,
            UpLaunchMode::NoBrowser,
            UpLaunchMode::Ssh,
            UpLaunchMode::Remote,
            UpLaunchMode::RemoteHost,
        ];
        let launch_payloads = launch_modes.into_iter().flat_map(|mode| {
            [
                build_payload(
                    "command",
                    "cli-release-contract-test",
                    json!({ "command": "up", "mode": mode }),
                ),
                build_payload(
                    "browser_open_failed",
                    "cli-release-contract-test",
                    json!({ "mode": mode }),
                ),
            ]
        });
        let localized = ["app_started", "dashboard_locale"].map(|event| {
            let mut payload = build_payload(event, "cli-release-contract-test", json!({}));
            payload["context"]["locale"] = json!("zh-CN");
            payload
        });
        let signed_in = ["alphaxiv", "openresearch", "none"].map(|state| {
            let mut payload = build_payload("app_started", "cli-release-contract-test", json!({}));
            payload["context"]["signIn"] = json!(state);
            payload
        });
        let panes = WORKSPACE_PANES.map(|pane| {
            build_payload(
                "pane_opened",
                "cli-release-contract-test",
                json!({ "pane": pane }),
            )
        });
        let swarms = ["swarm_proposed", "swarm_started"]
            .map(|event| {
                build_payload(
                    event,
                    "cli-release-contract-test",
                    swarm_roster(3, ["codex", "claude-code", "codex"], Some("ssh_job")),
                )
            })
            .into_iter()
            .chain(SWARM_CONTROL_ACTIONS.map(|action| {
                build_payload(
                    "swarm_control",
                    "cli-release-contract-test",
                    json!({ "action": action }),
                )
            }))
            .chain(SWARM_END_REASONS.map(|reason| {
                build_payload(
                    "swarm_ended",
                    "cli-release-contract-test",
                    json!({ "reason": reason, "durationMinutes": 42, "members": 3 }),
                )
            }));
        let chat = uuid::Uuid::new_v4().to_string();
        let research = RESEARCH_TRIGGERS
            .map(|trigger| {
                build_payload(
                    "research_started",
                    "cli-release-contract-test",
                    json!({ "chatRef": chat, "trigger": trigger, "harness": "codex" }),
                )
            })
            .into_iter()
            .chain([
                build_payload(
                    "research_review_requested",
                    "cli-release-contract-test",
                    json!({ "chatRef": chat }),
                ),
                build_payload(
                    "research_reviewer_started",
                    "cli-release-contract-test",
                    json!({ "chatRef": chat, "harness": "codex" }),
                ),
            ])
            .chain(RESEARCH_END_REASONS.map(|reason| {
                build_payload(
                    "research_ended",
                    "cli-release-contract-test",
                    json!({ "chatRef": chat, "reason": reason }),
                )
            }));
        for payload in payloads
            .into_iter()
            .chain(launch_payloads)
            .chain(localized)
            .chain(signed_in)
            .chain(panes)
            .chain(swarms)
            .chain(research)
        {
            assert_eq!(post_payload(&payload).await, DeliveryOutcome::Acknowledged);
        }
    }
}
