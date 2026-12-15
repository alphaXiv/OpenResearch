use api::{ApiError, Command, Method};

use super::Cx;
use crate::managed;

pub fn login_command(harness: &str) -> Option<(&'static str, Vec<String>)> {
    match harness {
        "claude-code" => Some(("claude auth login", vec!["auth".into(), "login".into()])),
        "codex" => Some(("codex login", vec!["login".into()])),
        "opencode" => Some(("opencode auth login", vec!["auth".into(), "login".into()])),
        "antigravity" => Some(("agy", vec![])),
        "cursor" => Some(("agent login", vec!["login".into()])),
        _ => None,
    }
}

pub fn update_command(harness: &str) -> Option<(&'static str, Vec<String>)> {
    match harness {
        "claude-code" => Some(("claude update", vec!["update".into()])),
        "codex" => Some(("codex update", vec!["update".into()])),
        "opencode" => Some(("opencode upgrade", vec!["upgrade".into()])),
        "antigravity" => Some(("agy update", vec!["update".into()])),
        "cursor" => Some(("agent update", vec!["update".into()])),
        _ => None,
    }
}

pub struct SetupCommands;

#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetupCommand {
    install: &'static str,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    install_url: Option<String>,
    managed_from: String,
    login: &'static str,
    update: &'static str,
    requires_npm: bool,
}

impl SetupCommand {
    fn managed(managed_from: String, login: &'static str, update: &'static str) -> Self {
        Self {
            install: "",
            install_url: None,
            managed_from,
            login,
            update,
            requires_npm: false,
        }
    }
}

pub struct SetupCommandMap(Vec<(String, SetupCommand)>);

impl serde::Serialize for SetupCommandMap {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(id, command)| (id, command)))
    }
}

impl schemars::JsonSchema for SetupCommandMap {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SetupCommandMap".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<std::collections::BTreeMap<String, SetupCommand>>()
    }
}

impl Command for SetupCommands {
    const NAME: &'static str = "harnesses.setup.commands";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/setup/commands";
    type Path = ();
    type Input = ();
    type Output = SetupCommandMap;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<SetupCommandMap, ApiError> {
        let mut result: Vec<(String, SetupCommand)> = Vec::new();
        let mut insert = |id: String, command: SetupCommand| match result
            .iter_mut()
            .find(|(known, _)| *known == id)
        {
            Some(slot) => slot.1 = command,
            None => result.push((id, command)),
        };
        for harness in crate::BUILTIN_HARNESSES {
            let Some(host) = managed::source(harness).filter(|_| managed::supported(harness))
            else {
                continue;
            };
            let login = login_command(harness)
                .map(|(label, _)| label)
                .unwrap_or_default();
            let update = update_command(harness)
                .map(|(label, _)| label)
                .unwrap_or_default();
            insert(
                harness.to_string(),
                SetupCommand::managed(host.to_string(), login, update),
            );
        }
        for preset in crate::acp::runtime::presets() {
            let id = preset.launch.id;
            if let Some(host) = managed::source(&id).filter(|_| managed::supported(&id)) {
                insert(id, SetupCommand::managed(host.to_string(), "", ""));
            }
        }
        Ok(SetupCommandMap(result))
    }
}
