use crate::process::native::{
    apply_key, executable_path, managed_version, presets, user_executable_path, Definition, COPIES,
};
use crate::process::{
    advertised_models, conclusive_launch_failure, current_model, discover_models, test_connection,
};
use agents_contract::{Harness, HarnessAuthState, HarnessInfo};
use agents_shared::accounts::installs::Copies;
use agents_shared::detect::{detect_spawn_output_timed, select_working};
use serde_json::Value;
use std::time::Duration;

mod config_auth;
use config_auth::{Context, Status};

static DISCOVERY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn detection(id: &Harness, launch: &Definition, copies: Copies) -> HarnessInfo {
    let mut info = HarnessInfo::new(id.clone(), &launch.name);
    info.bin_path =
        executable_path(&launch.executable, copies).map(|path| path.to_string_lossy().into_owned());
    info.installed = info.bin_path.is_some();
    info.managed = info
        .bin_path
        .as_deref()
        .is_some_and(|bin| managed_version(std::path::Path::new(bin), copies).is_some());
    if let Some(preset) = presets().into_iter().find(|preset| {
        preset.launch.id == launch.id
            || (std::path::Path::new(&launch.executable)
                .file_name()
                .is_some_and(|name| name == preset.launch.executable.as_str())
                && launch.arguments == preset.launch.arguments)
    }) {
        info.setup_url = Some(preset.setup_url);
        info.needs_connection_adapter = preset.needs_connection_adapter;
        info.logo = Some(preset.launch.executable.clone());
        let native_installed = match preset.launch.executable.as_str() {
            "pi-acp" => executable_path("pi", copies).is_some(),
            "zcode-acp-server" => {
                executable_path("zcode", copies).is_some()
                    || system::paths::home_dir()
                        .is_some_and(|home| home.join("Applications/ZCode.app").is_dir())
                    || std::path::Path::new("/Applications/ZCode.app").is_dir()
                    || system::paths::data_local_dir()
                        .is_some_and(|home| home.join("Programs/ZCode/ZCode.exe").is_file())
            }
            _ => false,
        };
        info.adapter_missing = !info.installed && native_installed;
        info.installed |= native_installed;
    }
    info
}

pub(super) async fn detect(
    id: &Harness,
    launch: &Definition,
    snapshot: bool,
    copies: Copies,
) -> Option<HarnessInfo> {
    if snapshot {
        return Some(detection(id, launch, copies));
    }
    let key = presets()
        .into_iter()
        .find(|preset| preset.launch.id == launch.id)
        .map_or_else(|| launch.id.clone(), |preset| preset.launch.executable);
    if let Some(copy) = COPIES.iter().find(|copy| copy.key == key) {
        let candidates = user_executable_path(copy.key).into_iter().collect();
        select_working(copy, candidates, None).await;
    }
    let mut info = detection(id, launch, copies);
    if info.adapter_missing {
        detect_auth(launch, &mut info, copies).await;
        return Some(info);
    }
    if !info.installed && info.setup_url.is_some() {
        return Some(info);
    }
    let _discovery = DISCOVERY_SLOTS.acquire().await.ok()?;
    match test_connection(launch, copies).await {
        Ok(connection) => {
            info.installed = true;
            info.agent_ready = true;
            info.version = info
                .bin_path
                .as_deref()
                .and_then(|bin| managed_version(std::path::Path::new(bin), copies))
                .map(|version| version.to_string())
                .or_else(|| connection.agent_info["version"].as_str().map(str::to_owned));
            let session_checks_auth = matches!(info.logo.as_deref(), Some("kiro-cli" | "grok"));
            if !session_checks_auth {
                detect_auth(launch, &mut info, copies).await;
            }
            match discover_models(launch, copies).await {
                Ok(configuration) => {
                    info.configured_model = current_model(&configuration).map(str::to_owned);
                    let models = advertised_models(&configuration);
                    if !models.is_empty() {
                        info.models = models;
                    }
                }
                Err(error) if is_acp_auth_required(&error) => {
                    info.agent_ready = false;
                    info.auth_state = HarnessAuthState::NeedsLogin;
                    info.agent_note = Some(match info.logo.as_deref() {
                        Some("grok") => "Run `grok login`, then re-check.".into(),
                        _ => error.to_string(),
                    });
                }
                Err(error) if session_checks_auth => {
                    info.agent_ready = false;
                    info.auth_check_failed = true;
                    info.agent_note = Some(error.to_string());
                }
                Err(error) => {
                    info.models_failed = true;
                    if info.agent_ready {
                        info.agent_note = Some(format!("Could not load agent models: {error}"));
                    }
                }
            }
        }
        Err(error) => {
            if is_acp_auth_required(&error) {
                info.auth_state = HarnessAuthState::NeedsLogin;
            } else if conclusive_launch_failure(&error) {
                info.install_broken = true;
            }
            info.agent_note = Some(error.to_string());
        }
    }
    Some(info)
}

async fn detect_auth(definition: &Definition, info: &mut HarnessInfo, copies: Copies) {
    let logo = info.logo.clone().unwrap_or_default();
    let context = Context::current();
    let custom_arguments = logo != "dsh"
        && presets()
            .iter()
            .find(|preset| preset.launch.executable == logo)
            .is_some_and(|preset| preset.launch.arguments != definition.arguments);
    let status = if custom_arguments {
        Status::Unknown
    } else {
        match logo.as_str() {
            "dsh" => deepseek(definition, copies).await,
            "devin" => native_output(&definition.executable, &["auth", "status"], copies)
                .await
                .map(|output| devin_status(&output.stdout))
                .unwrap_or(Status::Unknown),
            "kimi" => {
                let status = config_auth::kimi(&context);
                if status == Status::Keyring {
                    kimi_keyring(definition, &context, copies).await
                } else {
                    status
                }
            }
            "mcode" => {
                match native_output(
                    &definition.executable,
                    &["provider", "list", "--json"],
                    copies,
                )
                .await
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes.stdout).ok())
                {
                    Some(snapshot) => minimax_status(&snapshot, &context),
                    None => Status::Unknown,
                }
            }
            "pi-acp" => native_output("pi", &["--list-models"], copies)
                .await
                .map(|output| {
                    pi_status(if output.stdout.is_empty() {
                        &output.stderr
                    } else {
                        &output.stdout
                    })
                })
                .unwrap_or(Status::Unknown),
            "zcode-acp-server" => {
                if executable_path(&definition.executable, copies).is_some() {
                    zcode(definition, copies).await
                } else {
                    config_auth::zcode(&context)
                }
            }
            "omp" => native_output(&definition.executable, &["auth", "export"], copies)
                .await
                .map(|output| omp_status(&output.stdout))
                .unwrap_or(Status::Unknown),
            _ => Status::Unknown,
        }
    };
    if logo == "dsh" && matches!(status, Status::Configured | Status::Missing) {
        info.auth_env_key = Some("DEEPSEEK_API_KEY");
    }
    let setup = match logo.as_str() {
        "dsh" => "Configure the selected provider in DeepSeek Harness's Models settings. The default ACP provider needs DEEPSEEK_API_KEY.",
        "devin" => "Run `devin auth login`, then re-check.",
        "kimi" => "Run `kimi login`, or configure the selected provider's API key, then re-check.",
        "mcode" => "Run `mcode login --region global`, or configure a provider with `mcode provider`, then re-check.",
        "pi-acp" => "Run `pi` and use `/login`, or configure a provider API key or local model, then re-check.",
        "zcode-acp-server" => "Connect an account or model provider in ZCode's model settings, then re-check.",
        "omp" => "Run `omp login`, then re-check.",
        _ => "Use the agent's own setup instructions, then re-check.",
    };
    match status {
        Status::Configured => {
            info.auth_state = HarnessAuthState::Ready;
            info.agent_note = None;
        }
        Status::Missing | Status::Expired | Status::Blocked => {
            info.agent_ready = false;
            info.auth_state = HarnessAuthState::NeedsLogin;
            let reason = match status {
                Status::Expired => "Saved login has expired.",
                Status::Blocked => "The configured provider reports unavailable model access.",
                _ => "Authentication or model setup needed.",
            };
            info.agent_note = Some(format!("{reason} {setup}"));
        }
        Status::Unknown | Status::Keyring => {
            info.auth_check_failed = true;
            info.auth_state = HarnessAuthState::Unknown;
            info.agent_note = Some(format!("Authentication could not be verified. {setup}"));
        }
    }
}

async fn native_output(
    executable: &str,
    args: &[&str],
    copies: Copies,
) -> Option<std::process::Output> {
    let mut command =
        crate::process::native::command(&executable_path(executable, copies)?, copies);
    command.args(args);
    command.env("NO_COLOR", "1");
    let output = detect_spawn_output_timed(command, Duration::from_secs(20))
        .await?
        .ok()?;
    output.status.success().then_some(output)
}

async fn deepseek(definition: &Definition, copies: Copies) -> Status {
    let Some(node) =
        agents_shared::accounts::installs::node().or_else(|| executable_path("node", copies))
    else {
        return Status::Unknown;
    };
    let Some(executable) = executable_path(&definition.executable, copies) else {
        return Status::Unknown;
    };
    let mut command = system::process::tokio_command(node);
    command.args(["-e", include_str!("account/deepseek-auth.cjs")]);
    command
        .arg(&executable)
        .arg(serde_json::to_string(&definition.arguments).unwrap_or_default());
    agents_shared::prepare_env(&mut command);
    crate::process::native::environment(&mut command, &executable, copies);
    if apply_key(&mut command, definition).is_err() {
        return Status::Unknown;
    }
    match detect_spawn_output_timed(command, Duration::from_secs(15)).await {
        Some(Ok(output)) if output.status.success() => match output.stdout.as_slice() {
            b"configured" => Status::Configured,
            b"missing" => Status::Missing,
            _ => Status::Unknown,
        },
        _ => Status::Unknown,
    }
}

async fn zcode(definition: &Definition, copies: Copies) -> Status {
    let Some(node) =
        agents_shared::accounts::installs::node().or_else(|| executable_path("node", copies))
    else {
        return Status::Unknown;
    };
    let Some(executable) = executable_path(&definition.executable, copies) else {
        return Status::Unknown;
    };
    let mut command = system::process::tokio_command(node);
    let script = format!(
        "{{ {} }}\n{}",
        include_str!("process/zcode-runtime.cjs"),
        include_str!("account/zcode-auth.cjs")
    );
    command.args(["-e", &script]).arg(&executable);
    agents_shared::prepare_env(&mut command);
    crate::process::native::environment(&mut command, &executable, copies);
    match detect_spawn_output_timed(command, Duration::from_secs(10)).await {
        Some(Ok(output)) if output.status.success() => match output.stdout.as_slice() {
            b"configured" => Status::Configured,
            b"missing" => Status::Missing,
            b"blocked" => Status::Blocked,
            b"expired" => Status::Expired,
            _ => Status::Unknown,
        },
        _ => Status::Unknown,
    }
}

async fn kimi_keyring(definition: &Definition, context: &Context, copies: Copies) -> Status {
    let Some(key) = config_auth::kimi_keyring_key(context) else {
        return Status::Unknown;
    };
    let interpreter = executable_path(&definition.executable, copies)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|script| {
            script
                .lines()
                .next()
                .and_then(|line| line.strip_prefix("#!"))
                .map(str::to_owned)
        })
        .filter(|path| !path.contains(' ') && path.contains("python"))
        .map(std::path::PathBuf::from)
        .or_else(|| executable_path("python3", copies));
    let Some(interpreter) = interpreter else {
        return Status::Unknown;
    };
    let mut command = system::process::tokio_command(interpreter);
    command.args(["-c", "import json,keyring,sys; from kimi_cli.auth.oauth import KEYRING_SERVICE; raw=keyring.get_password(KEYRING_SERVICE,sys.argv[1]); print(json.dumps(json.loads(raw) if raw else {}))"]);
    command.arg(key);
    agents_shared::prepare_env(&mut command);
    match detect_spawn_output_timed(command, Duration::from_secs(10)).await {
        Some(Ok(output)) if output.status.success() => serde_json::from_slice(&output.stdout)
            .map(|token| config_auth::oauth_status(&token))
            .unwrap_or(Status::Unknown),
        _ => Status::Unknown,
    }
}

fn devin_status(output: &[u8]) -> Status {
    let output = String::from_utf8_lossy(output);
    if output.lines().any(|line| line.trim() == "Not logged in.") {
        Status::Missing
    } else if output.lines().any(|line| {
        line.trim() == "Logged in."
            || line.trim() == "Logged in (via Devin)."
            || line.trim().starts_with("Logged in as ")
    }) {
        Status::Configured
    } else {
        Status::Unknown
    }
}

fn pi_status(output: &[u8]) -> Status {
    let output = String::from_utf8_lossy(output);
    if output
        .lines()
        .any(|line| line.starts_with("No models available."))
    {
        return Status::Missing;
    }
    let mut lines = output.lines();
    if lines.any(|line| {
        line.split_whitespace().collect::<Vec<_>>()
            == [
                "provider", "model", "context", "max-out", "thinking", "images",
            ]
    }) && lines.any(|line| line.split_whitespace().count() == 6)
    {
        Status::Configured
    } else {
        Status::Unknown
    }
}

fn omp_status(export: &[u8]) -> Status {
    #[derive(serde::Deserialize)]
    struct Export {
        credentials: Vec<serde::de::IgnoredAny>,
    }
    match serde_json::from_slice::<Export>(export) {
        Ok(export) if !export.credentials.is_empty() => Status::Configured,
        Ok(_) => Status::Missing,
        Err(_) => Status::Unknown,
    }
}

fn minimax_status(snapshot: &Value, context: &Context) -> Status {
    let Some(providers) = snapshot["providers"].as_array() else {
        return Status::Unknown;
    };
    let Some(provider) = providers
        .iter()
        .find(|p| {
            p["active"] == true && matches!(p["kind"].as_str(), Some("custom" | "codex-oauth"))
        })
        .or_else(|| providers.iter().find(|p| p["active"] == true))
    else {
        return Status::Missing;
    };
    if provider["enabled"] == false {
        return Status::Blocked;
    }
    if matches!(
        provider["status"]["lastErrorCode"].as_str(),
        Some("unauthorized" | "invalid_api_key" | "insufficient_quota")
    ) {
        return Status::Blocked;
    }
    match provider["kind"].as_str() {
        Some("minimax-oauth") => config_auth::minimax_login(context),
        Some("codex-oauth") => match provider["status"]["state"].as_str() {
            Some("connected") => Status::Configured,
            Some("disconnected" | "failed") => Status::Missing,
            _ => Status::Unknown,
        },
        Some("custom" | "minimax-api-key") => match provider["hasApiKey"].as_bool() {
            Some(true) => Status::Configured,
            Some(false) => Status::Missing,
            None => Status::Unknown,
        },
        _ => Status::Unknown,
    }
}

fn is_acp_auth_required(error: &system::error::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<agent_client_protocol::Error>()
            .is_some_and(|error| error.code == agent_client_protocol::ErrorCode::AuthRequired)
    })
}
