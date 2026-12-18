use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use agents_contract::options::{HarnessOptions, OptionChoice};
use agents_contract::{AgentCaps, AgentSpec, Harness};
use agents_shared::accounts::installs::{
    installed, key_of, node, preferred, root, version_of, Copies, ManagedCopy, NODE,
};
use agents_shared::accounts::releases::Install;

use system::error::{anyhow, bail, Result};
pub use system::settings::AcpDefinition as Definition;

pub fn definitions() -> Vec<Definition> {
    match system::settings::read() {
        Ok(settings) => settings.acp_harnesses,
        Err(error) => {
            eprintln!("orx: could not load the saved ACP agents: {error:#}");
            Vec::new()
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    #[serde(flatten)]
    pub launch: Definition,
    pub setup_url: &'static str,
    pub needs_connection_adapter: bool,
}

struct Builtin {
    id: &'static str,
    /// The label telemetry sends in place of `id`; analytics rows group by it, so it never changes.
    telemetry: &'static str,
    name: &'static str,
    executable: &'static str,
    arguments: &'static [&'static str],
    setup_url: &'static str,
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "acp:dee4a440-fd64-4217-a4a7-1d4c148c0dd1",
        telemetry: "acp:deepseek-harness",
        name: "DeepSeek Harness",
        executable: "dsh",
        arguments: &["--profile", "acp"],
        setup_url: "https://github.com/deepseek-ai/deepseek-harness",
    },
    Builtin {
        id: "acp:a8b48911-e95c-42cb-bc35-bab3aa83e5e2",
        telemetry: "acp:kimi",
        name: "Kimi Code",
        executable: "kimi",
        arguments: &["acp"],
        setup_url: "https://www.kimi.com/code/docs/en/kimi-code-cli/",
    },
    Builtin {
        id: "acp:1dba9897-707b-4cd8-b595-c8c26115f563",
        telemetry: "acp:minimax",
        name: "MiniMax Code",
        executable: "mcode",
        arguments: &["acp"],
        setup_url: "https://github.com/MiniMax-AI/minimax-code",
    },
    Builtin {
        id: "acp:2f1639e0-3f0f-4594-bb5b-a4078c36d5a4",
        telemetry: "acp:zcode",
        name: "ZCode",
        executable: "zcode-acp-server",
        arguments: &[],
        setup_url: "https://github.com/william0wang/zcode-acp#install",
    },
    Builtin {
        id: "acp:467b1900-c3c3-47c1-8b87-09389e1c44b5",
        telemetry: "acp:pi",
        name: "Pi",
        executable: "pi-acp",
        arguments: &[],
        setup_url: "https://github.com/svkozak/pi-acp#install",
    },
    Builtin {
        id: "acp:3d392186-692e-4b90-93b4-bb398f40007a",
        telemetry: "acp:oh-my-pi",
        name: "oh-my-pi",
        executable: "omp",
        arguments: &["acp"],
        setup_url: "https://github.com/can1357/oh-my-pi#install",
    },
    Builtin {
        id: "acp:565e351e-62c7-488f-a58a-914d30cc5776",
        telemetry: "acp:devin",
        name: "Devin CLI",
        executable: "devin",
        arguments: &["acp"],
        setup_url: "https://docs.devin.ai/cli",
    },
    Builtin {
        id: "acp:ac7f713b-b520-40d2-9b56-75deca1574c7",
        telemetry: "acp:grok",
        name: "Grok Build",
        executable: "grok",
        arguments: &["agent", "stdio"],
        setup_url: "https://github.com/xai-org/grok-build",
    },
    Builtin {
        id: "acp:c33b22bc-6d2e-44c6-a5d6-117dd6722f7f",
        telemetry: "acp:fx",
        name: "fx",
        executable: "fx",
        arguments: &["acp"],
        setup_url: "https://fx.sh/docs/using-fx/acp",
    },
    Builtin {
        id: "acp:f3d8b1ee-ef37-4604-88cf-b27ecd936dc8",
        telemetry: "acp:kiro",
        name: "Kiro CLI",
        executable: "kiro-cli",
        arguments: &["acp"],
        setup_url: "https://kiro.dev/docs/cli/acp/",
    },
];

pub fn telemetry_id(harness: &Harness) -> Option<&'static str> {
    let id = harness.to_string();
    BUILTINS
        .iter()
        .find(|builtin| id == builtin.id || id == builtin.telemetry)
        .map(|builtin| builtin.telemetry)
}

pub fn presets() -> Vec<Preset> {
    BUILTINS
        .iter()
        .filter(|builtin| !(cfg!(windows) && builtin.executable == "fx"))
        .map(|builtin| Preset {
            needs_connection_adapter: matches!(builtin.executable, "pi-acp" | "zcode-acp-server"),
            launch: Definition {
                id: builtin.id.into(),
                name: builtin.name.into(),
                executable: builtin.executable.into(),
                arguments: builtin
                    .arguments
                    .iter()
                    .map(|argument| (*argument).into())
                    .collect(),
                unknown: Default::default(),
            },
            setup_url: builtin.setup_url,
        })
        .collect()
}

pub fn registered_definitions() -> Vec<Definition> {
    let mut saved = definitions();
    saved.extend(presets().into_iter().map(|preset| preset.launch));
    saved
}

pub fn catalog_definitions(copies: Copies) -> Vec<Definition> {
    let mut saved = definitions();
    let presets: Vec<Definition> = presets()
        .into_iter()
        .map(|preset| preset.launch)
        .filter(|launch| !saved.iter().any(|saved| same_launch(saved, launch, copies)))
        .collect();
    saved.extend(presets);
    saved
}

pub fn same_launch(a: &Definition, b: &Definition, copies: Copies) -> bool {
    let executable = |definition: &Definition| {
        executable_path(&definition.executable, copies)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| definition.executable.clone())
    };
    a.arguments == b.arguments && executable(a) == executable(b)
}

pub fn executable_path(executable: &str, copies: Copies) -> Option<std::path::PathBuf> {
    let own = user_executable_path(executable);
    if std::path::Path::new(executable).is_absolute() {
        return own;
    }
    preferred(executable, copy_of(executable, copies), own)
}

pub static COPIES: [ManagedCopy; 10] = [
    npm("dsh", "@deepseek-ai/dsh"),
    npm("mcode", "@minimax-ai/code"),
    ManagedCopy {
        runtime: Some("pi"),
        ..npm("pi-acp", "pi-acp")
    },
    npm("pi", "@earendil-works/pi-coding-agent"),
    npm("zcode-acp-server", "zcode-acp-server"),
    binary("kimi", "code.kimi.com", None, &crate::install::Kimi),
    binary(
        "grok",
        "storage.googleapis.com",
        None,
        &crate::install::Grok,
    ),
    binary(
        "devin",
        "static.devin.ai",
        Some(|release| {
            release
                .join("bin")
                .join(format!("devin{}", std::env::consts::EXE_SUFFIX))
        }),
        &crate::install::Devin,
    ),
    binary("omp", "build.stencil.so", None, &crate::install::Omp),
    binary("fx", "releases.fx.sh", None, &crate::install::Fx),
];

const fn npm(key: &'static str, package: &'static str) -> ManagedCopy {
    ManagedCopy {
        key,
        source: "registry.npmjs.org",
        package: Some(package),
        executable: None,
        major: None,
        runtime: None,
        install: None,
    }
}

const fn binary(
    key: &'static str,
    source: &'static str,
    executable: Option<fn(&Path) -> PathBuf>,
    install: &'static dyn Install,
) -> ManagedCopy {
    ManagedCopy {
        key,
        source,
        package: None,
        executable,
        major: None,
        runtime: None,
        install: Some(install),
    }
}

pub(crate) fn copy_of(key: &str, copies: Copies) -> Option<&'static ManagedCopy> {
    COPIES
        .iter()
        .chain([&NODE])
        .find(|copy| copy.key == key)
        .or_else(|| copies(key))
}

pub(crate) fn managed_version(bin: &Path, copies: Copies) -> Option<semver::Version> {
    version_of(copy_of(&key_of(bin)?, copies)?, bin)
}

pub fn user_executable_path(executable: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(executable);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let own = system::paths::home_dir().into_iter().flat_map(|home| {
        [
            ".grok/bin",
            ".devin/bin",
            ".minimax-code/bin",
            ".zcode/runtime/bin",
        ]
        .map(|directory| home.join(directory))
    });
    system::shell_env::installs(executable, own)
        .into_iter()
        .next()
}

pub fn save(definition: Definition, create: bool) -> Result<()> {
    definition.validate()?;
    if presets()
        .iter()
        .any(|preset| preset.launch.id == definition.id)
    {
        bail!("Built-in coding agents cannot be edited; add a custom configuration instead");
    }
    let mut found = false;
    system::settings::update(|settings| {
        if let Some(saved) = settings
            .acp_harnesses
            .iter_mut()
            .find(|saved| saved.id == definition.id)
        {
            found = true;
            if !create {
                let unknown = std::mem::take(&mut saved.unknown);
                *saved = Definition {
                    unknown,
                    ..definition.clone()
                };
            }
        } else if create {
            settings.acp_harnesses.push(definition);
        }
    })?;
    if create && found {
        bail!("An ACP agent with this ID already exists");
    }
    if !create && !found {
        bail!("This ACP agent no longer exists");
    }
    Ok(())
}

pub fn remove(id: &str) -> Result<()> {
    system::settings::update(|settings| settings.acp_harnesses.retain(|saved| saved.id != id))?;
    remove_key(id)?;
    Ok(())
}

static KEY_LOCK: Mutex<()> = Mutex::new(());

fn keys_path() -> PathBuf {
    system::paths::config_dir().join("acp-keys.json")
}

fn read_keys() -> Result<BTreeMap<String, String>> {
    let path = keys_path();
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
            anyhow!(
                "{} is not valid ACP key settings ({error}). Fix or remove this file, then re-check the agent.",
                path.display()
            )
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(anyhow!("Cannot read {}: {error}", path.display())),
    }
}

fn write_keys(keys: &BTreeMap<String, String>) -> Result<()> {
    let path = keys_path();
    std::fs::create_dir_all(
        path.parent()
            .ok_or_else(|| anyhow!("ACP key settings have no directory"))?,
    )?;
    system::paths::atomic_write_with_mode(&path, &serde_json::to_vec_pretty(keys)?, Some(0o600))
}

pub fn env_key_for(definition: &Definition) -> Option<&'static str> {
    let stem = Path::new(&definition.executable)
        .file_stem()
        .and_then(|name| name.to_str());
    match stem {
        Some("dsh") => Some("DEEPSEEK_API_KEY"),
        _ => None,
    }
}

pub fn save_key(id: &str, api_key: &str) -> Result<()> {
    let definition = registered_definitions()
        .into_iter()
        .find(|definition| definition.id == id)
        .ok_or_else(|| anyhow!("This agent no longer exists."))?;
    if env_key_for(&definition).is_none() {
        return Err(anyhow!(
            "{} does not take an API key here.",
            definition.name
        ));
    }
    let key = api_key.trim();
    agents_shared::accounts::profiles::validate_key(key)?;
    let _lock = KEY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut keys = read_keys()?;
    keys.insert(id.to_owned(), key.to_owned());
    write_keys(&keys)
}

pub fn remove_key(id: &str) -> Result<()> {
    let _lock = KEY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut keys = read_keys()?;
    if keys.remove(id).is_some() {
        write_keys(&keys)?;
    }
    Ok(())
}

pub fn apply_key(command: &mut tokio::process::Command, definition: &Definition) -> Result<()> {
    let Some(env_key) = env_key_for(definition) else {
        return Ok(());
    };
    match read_keys()?.get(&definition.id) {
        Some(key) => {
            command.env(env_key, key);
        }
        None if system::shell_env::var(env_key).is_none() => {
            command.env_remove(env_key);
        }
        None => {}
    }
    Ok(())
}

pub fn harness(definition: &Definition) -> Result<Harness> {
    match definition.id.parse() {
        Ok(harness @ Harness::Acp(_)) => Ok(harness),
        _ => Err(anyhow!(
            "The ACP agent {} has the ID `{}`, which does not start with acp:. Remove it in \
             Settings → Agents and add it again.",
            definition.name,
            definition.id
        )),
    }
}

const ACP_SKILLS_DIR: &str = ".agents/skills";

pub static SPEC: AgentSpec = AgentSpec {
    id: Harness::Acp(String::new()),
    name: Cow::Borrowed("ACP"),
    caps: AgentCaps {
        steering: false,
        resume: true,
        compaction: false,
        one_shot_without_tools: false,
        one_shot_honours_model: true,
        requires_model: false,
        forks_at_message: false,
        fresh_branches: true,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: false,
        context_suffix: false,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        reports_own_cost: true,
        flagship: None,
    },
    options: acp_options,
    session_skills_dir: ACP_SKILLS_DIR,
    skill_shim: None,
    login: None,
    update: None,
    plan_provider: None,
    profile_prefix: None,
    model_maker: None,
    aliases: &[],
    sign_in_hosts: &[],
    wait_limit_secs: None,
    origin_env: None,
    placeholder_model: None,
    routing_model: None,
    first_party: None,
    own_watcher: None,
    sign_in_env: &[],
    failure_kind_prefix: None,
    failure_kinds: &[],
};

fn acp_options() -> HarnessOptions {
    HarnessOptions {
        permission_modes: vec![
            OptionChoice::described("ask", "Ask", "Ask before actions that need approval"),
            OptionChoice::described(
                "auto-approve",
                "Full access",
                "Approve each request without asking, except ones that can only be allowed permanently",
            ),
        ],
        default_permission_mode: Some("ask".into()),
        ..HarnessOptions::none()
    }
}

pub(crate) fn agent_spec(launch: &Definition) -> Result<AgentSpec> {
    Ok(AgentSpec {
        id: harness(launch)?,
        name: Cow::Owned(launch.name.clone()),
        ..SPEC
    })
}

pub fn command(bin: &Path, copies: Copies) -> tokio::process::Command {
    let mut command = if managed_version(bin, copies).is_some()
        && bin.components().any(|c| c.as_os_str() == "node_modules")
    {
        let mut cmd =
            system::process::tokio_command(node().unwrap_or_else(|| root().join("missing-node")));
        cmd.arg(bin);
        cmd
    } else {
        system::process::tokio_command(bin)
    };
    agents_shared::prepare_env(&mut command);
    environment(&mut command, bin, copies);
    command
}

pub fn environment(command: &mut tokio::process::Command, bin: &Path, copies: Copies) {
    if managed_version(bin, copies).is_none() {
        return;
    }
    let mut paths = Vec::new();
    if let Some(node) = node() {
        paths.extend(node.parent().map(Path::to_path_buf));
    }
    if let Some(root) = bin
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "node_modules"))
    {
        paths.push(root.join(".bin"));
    } else {
        paths.extend(bin.parent().map(Path::to_path_buf));
    }
    if let Some((pi, _)) = copy_of("pi", copies).and_then(installed) {
        if let Some(modules) = pi
            .ancestors()
            .find(|path| path.file_name().is_some_and(|name| name == "node_modules"))
        {
            paths.push(modules.join(".bin"));
        }
    }
    let prepared = command
        .as_std()
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .and_then(|(_, value)| value.map(ToOwned::to_owned))
        .or_else(|| system::shell_env::var("PATH"));
    if let Some(path) = prepared {
        paths.extend(std::env::split_paths(&path));
    }
    if let Ok(path) = std::env::join_paths(paths) {
        command.env("PATH", path);
    }
    command.env_remove("NODE_OPTIONS").env_remove("NODE_PATH");
}
