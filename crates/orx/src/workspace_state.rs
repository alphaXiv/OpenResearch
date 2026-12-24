use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use system::error::{anyhow, Result};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceState {
    pub version: u32,
    pub last_task_id: Option<String>,
    pub last_location: Option<String>,
    pub tasks: BTreeMap<String, TaskWorkspace>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GlobalWorkspaceState {
    pub last_location: Option<String>,
    pub rail_open: bool,
    pub panel_width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail_width: Option<f64>,
    pub experiments_view: ExperimentsView,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskWorkspace {
    tabs: Vec<Pane>,
    active: Option<Pane>,
    preview_key: Option<String>,
    history: Vec<String>,
    expanded: BTreeMap<String, Vec<String>>,
    scroll: BTreeMap<String, ScrollPosition>,
    source_modes: BTreeMap<String, bool>,
    files_view: FilesView,
    scope: Scope,
    panel_max: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tree_viewport: Option<TreeViewport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    split_tree: Option<SplitTree>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    splits: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(untagged)]
enum SplitTree {
    Split(String),
    Group {
        direction: SplitDirection,
        children: Vec<SplitChild>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
enum SplitDirection {
    Row,
    Column,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct SplitChild {
    size: f64,
    tree: SplitTree,
}

impl SplitTree {
    fn valid(&self) -> bool {
        match self {
            Self::Split(id) => !id.is_empty(),
            Self::Group { children, .. } => {
                children.len() > 1
                    && children.iter().all(|child| {
                        child.size.is_finite() && child.size > 0.0 && child.tree.valid()
                    })
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct TreeViewport {
    x: f64,
    y: f64,
    zoom: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScrollPosition {
    top: f64,
    left: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Pane {
    Home {
        view: HomeView,
    },
    Experiment {
        experiment_id: String,
        view: ExperimentView,
        #[serde(skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    File {
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        source: Option<FileSource>,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        r#ref: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        branch_label: Option<String>,
    },
    Code {
        experiment_id: String,
        branch: String,
        view: FilesView,
    },
    Plan {
        session_id: String,
        prompt_id: String,
    },
    Subagent {
        session_id: String,
        spawn_part_id: String,
    },
    Side {
        session_id: Option<String>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HomeView {
    Experiments,
    Files,
    Artifacts,
    Terminal,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentView {
    Overview,
    Terminal,
    Trackio,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FileSource {
    Repo,
    Artifacts,
    Abs,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FilesView {
    Files,
    Changes,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    Agent,
    Project,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentsView {
    Tree,
    #[serde(alias = "history")]
    Table,
}

impl Pane {
    fn valid(&self) -> bool {
        let nonempty = |value: &String| !value.is_empty();
        match self {
            Self::Home { .. } => true,
            Self::Experiment {
                experiment_id,
                run_id,
                ..
            } => nonempty(experiment_id) && run_id.as_ref().is_none_or(nonempty),
            Self::File {
                path,
                session_id,
                r#ref,
                line,
                branch_label,
                ..
            } => {
                nonempty(path)
                    && session_id.as_ref().is_none_or(nonempty)
                    && r#ref.as_ref().is_none_or(nonempty)
                    && branch_label.as_ref().is_none_or(|label| !label.is_empty())
                    && line.is_none_or(|line| line > 0 && line <= 9_007_199_254_740_991)
            }
            Self::Code {
                experiment_id,
                branch,
                ..
            } => nonempty(experiment_id) && nonempty(branch),
            Self::Plan {
                session_id,
                prompt_id,
            } => nonempty(session_id) && nonempty(prompt_id),
            Self::Subagent {
                session_id,
                spawn_part_id,
            } => nonempty(session_id) && nonempty(spawn_part_id),
            Self::Side { session_id } => session_id.as_ref().is_none_or(nonempty),
        }
    }
}

pub fn valid_terminal_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

impl WorkspaceState {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || self
                .last_task_id
                .as_ref()
                .is_some_and(std::string::String::is_empty)
            || !self.last_location.as_deref().is_none_or(valid_location)
            || self.tasks.iter().any(|(id, task)| {
                id.is_empty()
                    || !task.tabs.iter().all(Pane::valid)
                    || !task.active.as_ref().is_none_or(Pane::valid)
                    || !task.terminal_id.as_deref().is_none_or(valid_terminal_id)
                    || !task.split_tree.as_ref().is_none_or(SplitTree::valid)
                    || task.tree_viewport.as_ref().is_some_and(|viewport| {
                        !viewport.x.is_finite()
                            || !viewport.y.is_finite()
                            || !viewport.zoom.is_finite()
                            || viewport.zoom <= 0.0
                    })
                    || task.scroll.values().any(|position| {
                        !position.top.is_finite()
                            || !position.left.is_finite()
                            || position.top < 0.0
                            || position.left < 0.0
                    })
            })
        {
            return Err(anyhow!("invalid workspace state"));
        }
        Ok(())
    }

    pub fn from_stored(json: serde_json::Value) -> Option<Self> {
        let state: Self = serde_json::from_value(json).ok()?;
        state.validate().ok()?;
        Some(state)
    }
}

impl GlobalWorkspaceState {
    pub fn validate(&self) -> Result<()> {
        if !self.last_location.as_deref().is_none_or(valid_location)
            || !self.panel_width.is_finite()
            || self.panel_width <= 0.0
            || self
                .rail_width
                .is_some_and(|width| !width.is_finite() || width <= 0.0)
        {
            return Err(anyhow!("invalid global workspace state"));
        }
        Ok(())
    }

    pub fn from_stored(json: serde_json::Value) -> Option<Self> {
        let state: Self = serde_json::from_value(json).ok()?;
        state.validate().ok()?;
        Some(state)
    }
}

pub trait ProjectWorkspace {
    fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>>;
    fn set_project_workspace_state(&self, id: &str, workspace: &WorkspaceState) -> Result<bool>;
}

impl ProjectWorkspace for store::Store {
    fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>> {
        Ok(projects::workspace(self, id)?.and_then(WorkspaceState::from_stored))
    }

    fn set_project_workspace_state(&self, id: &str, workspace: &WorkspaceState) -> Result<bool> {
        workspace.validate()?;
        projects::set_workspace(self, id, workspace)
    }
}

fn decode(part: &str) -> Option<std::borrow::Cow<'_, str>> {
    let well_formed = part.split('%').skip(1).all(|escape| {
        escape
            .get(..2)
            .is_some_and(|hex| hex.chars().all(|c| c.is_ascii_hexdigit()))
    });
    well_formed
        .then(|| urlencoding::decode(part).ok())
        .flatten()
}

fn valid_location(location: &str) -> bool {
    if !location.starts_with('/')
        || location.starts_with("//")
        || location.contains(['\\', '#'])
        || location.chars().any(char::is_control)
    {
        return false;
    }
    let (path, query) = location.split_once('?').unwrap_or((location, ""));
    let parts: Vec<_> = path.split('/').collect();
    let valid_id = |id: &str| {
        decode(id).is_some_and(|id| {
            !id.is_empty()
                && id != "."
                && id != ".."
                && !id.contains(['/', '\\', '?', '#'])
                && !id.chars().any(char::is_control)
        })
    };
    let valid_path = match parts.as_slice() {
        ["", "projects"] => true,
        ["", "projects", project, "skills"] => valid_id(project),
        ["", "projects", project, "tasks", task] => valid_id(project) && valid_id(task),
        ["", "projects", project, "settings", tab] => {
            valid_id(project)
                && decode(tab).is_some_and(|tab| {
                    matches!(
                        tab.as_ref(),
                        "general"
                            | "appearance"
                            | "settings"
                            | "agents"
                            | "integrations"
                            | "harnesses"
                            | "projects"
                            | "compute"
                            | "openresearch"
                            | "instances"
                            | "environment"
                            | "git"
                            | "project"
                            | "storage"
                    )
                })
        }
        _ => false,
    };
    if !valid_path || query.is_empty() {
        return valid_path;
    }
    let Ok(url) = reqwest::Url::parse(&format!("http://localhost/?{query}")) else {
        return false;
    };
    let mut pairs = url.query_pairs();
    let Some((key, json)) = pairs.next() else {
        return true;
    };
    key == "pane"
        && pairs.next().is_none()
        && serde_json::from_str::<Pane>(&json)
            .ok()
            .is_some_and(|pane| pane.valid())
}

#[derive(Serialize)]
#[serde(transparent)]
pub struct UiState(account::StoredUiState);

impl UiState {
    pub fn new(mut stored: account::StoredUiState) -> Result<Self> {
        stored.workspace = stored
            .workspace
            .and_then(GlobalWorkspaceState::from_stored)
            .map(serde_json::to_value)
            .transpose()?;
        Ok(Self(stored))
    }
}

impl schemars::JsonSchema for UiState {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "UiState".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let mut schema = <account::StoredUiState as schemars::JsonSchema>::json_schema(generator);
        let workspace = system::schema::nullable::<GlobalWorkspaceState>(generator);
        let icon = system::schema::nullable::<agents::profiles::Icon>(generator);
        if let Some(properties) = schema
            .get_mut("properties")
            .and_then(serde_json::Value::as_object_mut)
        {
            properties.insert("workspace".into(), workspace.into());
            properties.insert("machineIcon".into(), icon.into());
        }
        schema
    }
}
