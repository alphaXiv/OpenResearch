use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{anyhow, Result};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceState {
    pub version: u32,
    pub last_task_id: Option<String>,
    pub last_location: Option<String>,
    pub tasks: BTreeMap<String, TaskWorkspace>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GlobalWorkspaceState {
    pub last_location: Option<String>,
    pub rail_open: bool,
    pub panel_width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail_width: Option<f64>,
    pub experiments_view: ExperimentsView,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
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
    /// The page's id for the task's project terminal, so a reload finds the same shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct TreeViewport {
    x: f64,
    y: f64,
    zoom: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct ScrollPosition {
    top: f64,
    left: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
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

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum HomeView {
    Experiments,
    Files,
    Artifacts,
    Terminal,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentView {
    Overview,
    Terminal,
    Trackio,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum FileSource {
    Repo,
    Artifacts,
    Abs,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum FilesView {
    Files,
    Changes,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    Agent,
    Project,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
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

/// A terminal id the page chose: a UUID or anything of its alphabet.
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

    pub fn from_stored(json: &str) -> Option<Self> {
        let state: Self = serde_json::from_str(json).ok()?;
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

    pub fn from_stored(json: &str) -> Option<Self> {
        let state: Self = serde_json::from_str(json).ok()?;
        state.validate().ok()?;
        Some(state)
    }
}

/// Percent-decodes `part`, rejecting a malformed escape as the UI's decoder does.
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
                        "settings"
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The UI's `safeLocation` tests read the same file. Legacy locations are
    /// ones shipped UIs saved: the server keeps accepting them, the UI no longer
    /// resumes there.
    #[test]
    fn locations_match_the_shared_vectors() {
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("../tests/contracts/locations.json")).unwrap();
        for (group, accepted) in [("valid", true), ("legacy", true), ("invalid", false)] {
            for location in vectors[group].as_array().unwrap() {
                let location = location.as_str().unwrap();
                assert_eq!(valid_location(location), accepted, "{group}: {location:?}");
            }
        }
    }

    #[test]
    fn side_chat_drafts_and_saved_chats_have_valid_workspace_locations() {
        for session_id in [json!(null), json!("chat_saved")] {
            let value = json!({"kind":"side","sessionId":session_id});
            let pane: Pane = serde_json::from_value(value.clone()).unwrap();
            assert!(pane.valid());
            assert_eq!(serde_json::to_value(pane).unwrap(), value);
            assert!(valid_location(&format!(
                "/projects/demo/tasks/parent?pane={}",
                urlencoding::encode(&value.to_string())
            )));
        }
        assert!(!Pane::Side {
            session_id: Some(String::new()),
        }
        .valid());
    }

    #[test]
    fn tree_viewport_is_optional_and_validated() {
        let mut value = json!({"version":1,"tasks":{"new":{
            "tabs":[],"active":null,"previewKey":null,"history":[],"expanded":{},
            "scroll":{},"sourceModes":{},"filesView":"files","scope":"project","panelMax":false
        }}});
        assert!(WorkspaceState::from_stored(&value.to_string()).is_some());
        for viewport in [json!(null), json!({"x":-24.0,"y":18.0,"zoom":1.4})] {
            value["tasks"]["new"]["treeViewport"] = viewport;
            let state = WorkspaceState::from_stored(&value.to_string()).unwrap();
            assert_eq!(
                WorkspaceState::from_stored(&serde_json::to_string(&state).unwrap()),
                Some(state)
            );
        }
        for viewport in [
            json!({"x":0,"y":0,"zoom":0}),
            json!({"x":0,"y":0,"zoom":-1}),
            json!({"x":null,"y":0,"zoom":1}),
        ] {
            value["tasks"]["new"]["treeViewport"] = viewport;
            assert!(WorkspaceState::from_stored(&value.to_string()).is_none());
        }
        value["tasks"]["new"]["treeViewport"] = json!({"x":0,"y":0,"zoom":1});
        let mut state: WorkspaceState = serde_json::from_value(value).unwrap();
        state
            .tasks
            .get_mut("new")
            .unwrap()
            .tree_viewport
            .as_mut()
            .unwrap()
            .x = f64::INFINITY;
        assert!(state.validate().is_err());
    }

    #[test]
    fn terminal_id_is_optional_and_validated() {
        let mut value = json!({"version":1,"tasks":{"new":{
            "tabs":[],"active":null,"previewKey":null,"history":[],"expanded":{},
            "scroll":{},"sourceModes":{},"filesView":"files","scope":"project","panelMax":false
        }}});
        let without = WorkspaceState::from_stored(&value.to_string()).unwrap();
        assert!(serde_json::to_value(&without).unwrap()["tasks"]["new"]
            .get("terminalId")
            .is_none());
        value["tasks"]["new"]["terminalId"] = json!("0b6c3c5e-7f3d-4a8e-9a39-2f1e6c1d8b47");
        let state = WorkspaceState::from_stored(&value.to_string()).unwrap();
        assert_eq!(
            serde_json::to_value(&state).unwrap()["tasks"]["new"]["terminalId"],
            value["tasks"]["new"]["terminalId"]
        );
        for id in ["", "../other", "a b", &"a".repeat(65)] {
            value["tasks"]["new"]["terminalId"] = json!(id);
            assert!(WorkspaceState::from_stored(&value.to_string()).is_none());
        }
    }

    #[test]
    fn workspace_schema_and_resume_locations_are_validated() {
        let state = json!({"version":1,"lastLocation":"/projects/demo/tasks/new","tasks":{}});
        assert!(WorkspaceState::from_stored(&state.to_string()).is_some());
        for invalid in [
            json!({"version":2,"lastLocation":null,"tasks":{}}),
            json!({"version":1,"lastLocation":"https://example.com","tasks":{}}),
            json!({"version":1,"lastLocation":null,"tasks":{"new":{"tabs":[]}}}),
            json!({"version":1,"lastLocation":null,"tasks":{},"content":"not metadata"}),
        ] {
            assert!(WorkspaceState::from_stored(&invalid.to_string()).is_none());
        }
        let invalid_line =
            json!({"kind":"file","path":"paper.tex","line":9_007_199_254_740_992_u64});
        assert!(!serde_json::from_value::<Pane>(invalid_line)
            .unwrap()
            .valid());
        assert!(!Pane::File {
            path: "paper.tex".into(),
            source: None,
            session_id: None,
            r#ref: None,
            line: Some(0),
            branch_label: None,
        }
        .valid());
    }
}
