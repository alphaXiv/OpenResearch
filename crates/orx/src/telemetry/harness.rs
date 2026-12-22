use account::telemetry::*;
use serde_json::{json, Value};
use system::settings::Settings;

pub(crate) use agents::setup::InstallStep;
use agents::setup::{MANAGED_INSTALL, MANAGED_LOOKUP};

use agents::Harness;

fn state(harness: &Harness, id: &str, h: &Value) -> Value {
    let installed = h["installed"].as_bool();
    let broken = h["installBroken"] == true;
    let checked = installed == Some(true) && !broken;
    let auth = h["authState"].as_str();
    // ACP detection never sets `authenticated`; a ready agent's failed check still reads `ready`.
    let acp = harness.is_acp();
    let signed_in = h["authenticated"] == true
        || (*harness == Harness::ClaudeCode && auth == Some("unsupported"))
        || (acp && auth == Some("ready"));
    let auth_state = if !checked {
        "not_checked"
    } else if auth == Some("unknown") || (acp && h["authCheckFailed"] == true) {
        "unverifiable"
    } else if auth == Some("needsLogin") {
        "signed_out"
    } else if signed_in {
        "signed_in"
    } else {
        "signed_out"
    };
    json!({
        "harness": id,
        "installation": if broken { "broken" } else { match installed { Some(true) => "installed", Some(false) => "not_installed", None => "unknown" } },
        "auth": auth_state,
        "authEvidence": if !checked || auth_state == "unverifiable" { "none" }
            else if matches!(harness, Harness::ClaudeCode | Harness::Cursor | Harness::Antigravity) && h["authMethod"] != "apiKey" { "cli_status" } else { "configuration" },
        "compatibility": if auth == Some("unsupported") { "update_required" } else if checked && h["version"].is_string() { "no_known_requirement" } else { "unknown" },
        "usability": if h["agentReady"] == true { "usable" } else if auth_state == "unverifiable" || installed.is_none() { "unknown" } else { "unavailable" },
        "localConfigured": h["authMethod"] == "local",
    })
}

pub(crate) fn capture_initial(harnesses: &Value) {
    if !is_enabled(flag()) {
        return;
    }
    if system::settings::read().is_ok_and(|settings| {
        [settings.harness_snapshot, settings.acp_harness_snapshot]
            .into_iter()
            .all(|snapshot| snapshot.is_some_and(|snapshot| snapshot.queued))
    }) {
        return;
    }
    if !store::Store::open()
        .and_then(|store| account::ui_state(&store))
        .is_ok_and(|ui| !ui.onboarding_completed)
    {
        return;
    }
    let Some(install) = install_id() else { return };
    if system::settings::update(|settings| ensure_initial(settings, &install, harnesses)).is_err() {
        return;
    }
    send_initial_state_snapshots();
}

fn ensure_initial(settings: &mut Settings, install: &str, harnesses: &Value) {
    let items = harnesses["harnesses"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if settings.harness_snapshot.is_none() {
        settings.harness_snapshot = Some(initial_state_snapshot(
            install,
            Harness::BUILTIN.iter().map(|harness| {
                let id = harness.to_string();
                let info = items
                    .iter()
                    .find(|h| h["id"] == id.as_str())
                    .unwrap_or(&Value::Null);
                state(harness, &id, info)
            }),
        ));
    }
    if settings.acp_harness_snapshot.is_none() {
        let mut acp = std::collections::BTreeMap::new();
        let readiness = |info: &Value| (info["agentReady"] == true, info["installed"] == true);
        for info in items {
            let Some(harness) = info["id"]
                .as_str()
                .and_then(|id| id.parse::<Harness>().ok())
                .filter(Harness::is_acp)
            else {
                continue;
            };
            let id = agents::telemetry_harness(&harness).id().to_string();
            let (_, previous) = acp.entry(id).or_insert((harness, info));
            if readiness(info) > readiness(previous) {
                *previous = info;
            }
        }
        if !acp.is_empty() {
            settings.acp_harness_snapshot = Some(initial_state_snapshot(
                install,
                acp.iter()
                    .map(|(id, (harness, info))| state(harness, id, info)),
            ));
        }
    }
}

pub(crate) fn capture_detect(
    fill_id: uuid::Uuid,
    pass: &'static str,
    duration_ms: u64,
    first_ready_ms: Option<u64>,
    installed: usize,
    ready: usize,
) {
    if !is_enabled(flag()) {
        return;
    }
    debug_assert!(contract::DETECT_PASSES.contains(&pass), "{pass}");
    capture(Event::HarnessDetect {
        fill_id,
        pass,
        duration_ms,
        first_ready_ms,
        installed,
        ready,
    });
}

fn step_label(step: InstallStep) -> &'static str {
    match step {
        InstallStep::ReleaseLookup => "managed release lookup",
        InstallStep::NativeUpdater => "native agent updater",
        InstallStep::ManagedCopy => "managed agent copy",
    }
}

pub(crate) struct SetupAttempt {
    id: uuid::Uuid,
    install_step: std::sync::Mutex<Option<InstallStep>>,
    harness: Harness,
    action: &'static str,
    trigger: &'static str,
    started: std::time::Instant,
}

impl SetupAttempt {
    pub(crate) fn new(harness: &Harness, action: &'static str, trigger: &'static str) -> Self {
        let attempt = Self {
            id: uuid::Uuid::new_v4(),
            install_step: Default::default(),
            harness: harness.clone(),
            action,
            trigger,
            started: std::time::Instant::now(),
        };
        attempt.record("started", "detect", None, None, None);
        attempt
    }

    pub(crate) fn record(
        &self,
        outcome: &str,
        stage: &str,
        reason: Option<&str>,
        exit_code: Option<u32>,
        output: Option<&str>,
    ) {
        debug_assert!(contract::OUTCOMES.contains(&outcome), "{outcome}");
        debug_assert!(contract::STAGES.contains(&stage), "{stage}");
        debug_assert!(
            reason.is_none_or(|reason| contract::REASONS.contains(&reason)),
            "{reason:?}"
        );
        capture(Event::HarnessSetup(HarnessSetup {
            attempt_id: self.id,
            harness: agents::telemetry_harness(&self.harness),
            action: self.action,
            trigger: self.trigger,
            outcome,
            stage,
            reason,
            exit_code,
            duration_ms: self
                .started
                .elapsed()
                .as_millis()
                .min(9_007_199_254_740_991) as u64,
            error_excerpt: self.error_excerpt(outcome, stage, exit_code, output),
        }));
    }

    pub(crate) fn set_install_step(&self, step: InstallStep) {
        if let Ok(mut current) = self.install_step.lock() {
            *current = Some(step);
        }
    }

    fn error_excerpt(
        &self,
        outcome: &str,
        stage: &str,
        exit_code: Option<u32>,
        output: Option<&str>,
    ) -> Option<String> {
        let failed_command = (outcome == "failed" && stage == "command")
            || (outcome == "succeeded" && exit_code.is_some_and(|code| code != 0));
        let step = if failed_command {
            self.install_step.lock().ok().and_then(|step| *step)
        } else {
            None
        };
        safe_error_excerpt_with_step(output.unwrap_or_default(), step)
    }
}

impl agents::setup::SetupLog for SetupAttempt {
    fn record(
        &self,
        outcome: &str,
        stage: &str,
        reason: Option<&str>,
        exit_code: Option<u32>,
        output: Option<&str>,
    ) {
        SetupAttempt::record(self, outcome, stage, reason, exit_code, output);
    }

    fn install_step(&self, step: InstallStep) {
        self.set_install_step(step);
    }
}

pub(crate) mod contract {
    pub(crate) const OUTCOMES: &[&str] = &[
        "started",
        "command_started",
        "command_completed",
        "succeeded",
        "failed",
        "interrupted",
    ];
    pub(crate) const STAGES: &[&str] = &["detect", "command", "verify"];
    pub(crate) const DETECT_PASSES: &[&str] = &["snapshot", "full"];
    pub(crate) const REASONS: &[&str] = &[
        "not_eligible",
        "not_installed",
        "spawn_failed",
        "exit_nonzero",
        "terminal_error",
        "disconnected",
        "not_ready",
    ];
    pub(crate) const MAX_ERROR_EXCERPT: usize = 1024;
}

// Fail closed: only fixed diagnostic phrases from output can leave the machine, never arbitrary tokens.
const PHRASES: &[&str] = &[
    MANAGED_LOOKUP,
    MANAGED_INSTALL,
    "Could not resolve host",
    "Could not resolve proxy",
    "Failed to connect",
    "Connection refused",
    "Connection timed out",
    "Operation timed out",
    "SSL certificate problem",
    "certificate verify failed",
    "Permission denied",
    "Access is denied",
    "No space left on device",
    "Read-only file system",
    "No such file or directory",
    "command not found",
    "is not recognized as the name of a cmdlet",
    "running scripts is disabled on this system",
    "Unsupported platform",
    "Unsupported architecture",
    "Could not download",
    "Could not reach",
    "does not match its published SHA-256",
    "Could not unpack the download",
    "The download is not zstd",
    "Could not run the downloaded",
    "did not answer `--version`",
    "failed `--version`",
    "Could not look up the latest Claude Code release",
    "Could not read the latest Claude Code release",
    "returned something other than a version",
    "The download was interrupted",
    "Could not move the release into",
    "OpenCode is in use",
    "Couldn't create",
    "Couldn't open",
    "Couldn't lock",
    "dns error",
    "failed to lookup address information",
    "No such host is known",
    "tcp connect error",
    "actively refused it",
    "did not properly respond after a period of time",
    "forcibly closed by the remote host",
    "connection closed before message completed",
    "invalid peer certificate",
    "UnknownIssuer",
    "certificate not valid for name",
    "certificate expired",
    "error decoding response body",
    "HTTP status client error (403",
    "HTTP status client error (404",
    "HTTP status client error (407",
    "HTTP status client error (429",
    "HTTP status server error",
    "The remote name could not be resolved",
    "The operation has timed out",
    "The underlying connection was closed",
    "Could not create SSL/TLS secure channel",
    "Could not establish trust relationship",
    "Proxy Authentication Required",
    "The revocation function was unable to check revocation",
    "stdin is not a terminal",
    "Recv failure",
    "Send failure",
    "Connection reset by peer",
    "Connection was aborted",
    "SSL connection timeout",
    "OpenSSL SSL_connect",
    "Empty reply from server",
    "Unable to connect to the remote server",
    "The system cannot find the file specified",
    "The system cannot find the path specified",
    "Cannot create a file when that file already exists",
    "The process cannot access the file",
    "being used by another process",
    "Failed to fetch version information",
    "Failed to install native update",
    "file is not a database",
    "database disk image is malformed",
    "Login failed or timed out",
    "Request failed with status code 400",
    "ECONNREFUSED",
    "ETIMEDOUT",
    "ENOENT",
    "The requested URL returned error: 403",
    "The requested URL returned error: 404",
    "The requested URL returned error: 429",
    "The requested URL returned error: 500",
    "The requested URL returned error: 502",
    "The requested URL returned error: 503",
    "Authentication failed",
    "Invalid API key",
    "Unauthorized",
    "EACCES",
    "ENOSPC",
    "ECONNRESET",
    "agent detection returned no result",
    "agent account could not be prepared",
    "agent executable path is unavailable",
    "agent is not installed",
    "agent is installed but failed to run",
    "setup command task ended before a result",
    "agent is not signed in",
    "agent sign-in could not be verified",
    "agent version is unsupported",
    "agent configuration needs repair",
    "agent has no usable model",
    "agent reported no usable state",
];

fn safe_error_excerpt_with_step(output: &str, step: Option<InstallStep>) -> Option<String> {
    let output = output
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    // Ingestion caps `errorExcerpt` and rejects the whole event over it, so
    // stop joining before the limit rather than lose the attempt.
    const MAX: usize = contract::MAX_ERROR_EXCERPT;
    let mut excerpt = step.map_or_else(String::new, |step| step_label(step).to_owned());
    for phrase in PHRASES
        .iter()
        .copied()
        .chain(agents::auth_unknown_causes())
        .filter(|phrase| output.contains(&phrase.to_ascii_lowercase()))
    {
        let separator = if excerpt.is_empty() { "" } else { "; " };
        if excerpt.len() + separator.len() + phrase.len() > MAX {
            break;
        }
        excerpt.push_str(separator);
        excerpt.push_str(phrase);
    }
    (!excerpt.is_empty()).then_some(excerpt)
}

#[cfg(test)]
pub(super) async fn assert_production_contract() {
    let mut settings = Settings::default();
    let preset = &agents::custom_agent_presets()[0].launch;
    ensure_initial(
        &mut settings,
        "cli-release-contract-test",
        &json!({"harnesses": [{"id": preset.id}]}),
    );
    for snapshot in [
        settings.harness_snapshot.unwrap(),
        settings.acp_harness_snapshot.unwrap(),
    ] {
        assert_eq!(
            post_payload(&snapshot.payload).await,
            DeliveryOutcome::Acknowledged
        );
    }
    for harness in Harness::BUILTIN
        .iter()
        .map(ToString::to_string)
        .chain(["acp:custom".to_string()])
    {
        let payload = build_payload(
            "harness_setup",
            "cli-release-contract-test",
            json!({"attemptId":uuid::Uuid::new_v4().to_string(),"harness":harness,"action":"install","trigger":"manual","outcome":"failed","stage":"verify","reason":"not_ready","exitCode":null,"durationMs":100,"errorExcerpt":null}),
        );
        assert_eq!(
            post_payload(&payload).await,
            DeliveryOutcome::Acknowledged,
            "{harness}"
        );
    }
    let payload = build_payload(
        "harness_detect",
        "cli-release-contract-test",
        json!({"fillId":uuid::Uuid::new_v4().to_string(),"pass":"full","durationMs":8200,"firstReadyMs":3200,"installed":4,"ready":1}),
    );
    assert_eq!(post_payload(&payload).await, DeliveryOutcome::Acknowledged);
}
