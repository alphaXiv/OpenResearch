use serde::Serialize;

use crate::error::{bail, Result};

pub use orx_system::settings::AcpDefinition as Definition;

pub fn definitions() -> Vec<Definition> {
    orx_system::settings::load_settings()
        .map(|settings| settings.acp_harnesses)
        .unwrap_or_default()
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "AcpPreset")]
pub struct Preset {
    #[serde(flatten)]
    pub launch: Definition,
    pub setup_url: &'static str,
    pub needs_connection_adapter: bool,
}

pub struct Builtin {
    id: &'static str,
    name: &'static str,
    executable: &'static str,
    arguments: &'static [&'static str],
    setup_url: &'static str,
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "acp:dee4a440-fd64-4217-a4a7-1d4c148c0dd1",
        name: "DeepSeek Harness",
        executable: "dsh",
        arguments: &["--profile", "acp"],
        setup_url: "https://github.com/deepseek-ai/deepseek-harness",
    },
    Builtin {
        id: "acp:a8b48911-e95c-42cb-bc35-bab3aa83e5e2",
        name: "Kimi Code",
        executable: "kimi",
        arguments: &["acp"],
        setup_url: "https://www.kimi.com/code/docs/en/kimi-code-cli/",
    },
    Builtin {
        id: "acp:1dba9897-707b-4cd8-b595-c8c26115f563",
        name: "MiniMax Code",
        executable: "mcode",
        arguments: &["acp"],
        setup_url: "https://github.com/MiniMax-AI/minimax-code",
    },
    Builtin {
        id: "acp:2f1639e0-3f0f-4594-bb5b-a4078c36d5a4",
        name: "ZCode",
        executable: "zcode-acp-server",
        arguments: &[],
        setup_url: "https://github.com/william0wang/zcode-acp#install",
    },
    Builtin {
        id: "acp:467b1900-c3c3-47c1-8b87-09389e1c44b5",
        name: "Pi",
        executable: "pi-acp",
        arguments: &[],
        setup_url: "https://github.com/svkozak/pi-acp#install",
    },
    Builtin {
        id: "acp:3d392186-692e-4b90-93b4-bb398f40007a",
        name: "oh-my-pi",
        executable: "omp",
        arguments: &["acp"],
        setup_url: "https://github.com/can1357/oh-my-pi#install",
    },
    Builtin {
        id: "acp:565e351e-62c7-488f-a58a-914d30cc5776",
        name: "Devin CLI",
        executable: "devin",
        arguments: &["acp"],
        setup_url: "https://docs.devin.ai/cli",
    },
    Builtin {
        id: "acp:ac7f713b-b520-40d2-9b56-75deca1574c7",
        name: "Grok Build",
        executable: "grok",
        arguments: &["agent", "stdio"],
        setup_url: "https://github.com/xai-org/grok-build",
    },
    Builtin {
        id: "acp:c33b22bc-6d2e-44c6-a5d6-117dd6722f7f",
        name: "fx",
        executable: "fx",
        arguments: &["acp"],
        setup_url: "https://fx.sh/docs/using-fx/acp",
    },
];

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

pub fn catalog_definitions() -> Vec<Definition> {
    let mut saved = definitions();
    let presets: Vec<Definition> = presets()
        .into_iter()
        .map(|preset| preset.launch)
        .filter(|launch| !saved.iter().any(|saved| same_launch(saved, launch)))
        .collect();
    saved.extend(presets);
    saved
}

pub fn same_launch(a: &Definition, b: &Definition) -> bool {
    let executable = |definition: &Definition| {
        executable_path(&definition.executable)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| definition.executable.clone())
    };
    a.arguments == b.arguments && executable(a) == executable(b)
}

pub fn executable_path(executable: &str) -> Option<std::path::PathBuf> {
    let own = user_executable_path(executable);
    if std::path::Path::new(executable).is_absolute() {
        return own;
    }
    crate::harness::managed::preferred(executable, own)
}

pub fn user_executable_path(executable: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(executable);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let own = crate::config::home_dir().into_iter().flat_map(|home| {
        [
            ".grok/bin",
            ".devin/bin",
            ".minimax-code/bin",
            ".zcode/runtime/bin",
        ]
        .map(|directory| home.join(directory))
    });
    crate::shell_env::installs(executable, own)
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
    orx_system::settings::mutate_settings(|settings| {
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
    orx_system::settings::mutate_settings(|settings| {
        settings.acp_harnesses.retain(|saved| saved.id != id)
    })?;
    Ok(())
}
