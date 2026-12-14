use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::files::validated_project_file_path;
use super::Cx;
use crate::error::Result;
use crate::model::LocalProject;
use crate::store::{ProjectStoreExt, Store};
use orx_store::api_error::{bad_request, ApiError};
use orx_system::command::{double_option, Command, Method};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    #[serde(flatten)]
    pub project: LocalProject,
    pub artifacts_dir: String,
    pub files_dir: String,
    pub path: String,
    pub github_enabled: bool,
    pub scratch: bool,
    pub unnamed: bool,
    pub github_url: Option<String>,
}

impl Project {
    pub fn of(project: &LocalProject) -> Self {
        let dir = crate::files::files_dir_display(project);
        Self {
            artifacts_dir: dir.clone(),
            files_dir: dir,
            path: project.repo_path.clone(),
            github_enabled: project.github_enabled(),
            scratch: project.is_scratch(),
            unnamed: project.is_unnamed_scratch(),
            github_url: project.github_url(),
            project: project.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ProjectReply {
    pub project: Project,
}

impl ProjectReply {
    pub fn of(project: &LocalProject) -> Self {
        Self {
            project: Project::of(project),
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ProjectList {
    pub projects: Vec<Project>,
}

pub struct List;

impl Command for List {
    const NAME: &'static str = "projects.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = ProjectList;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<ProjectList, ApiError> {
        let projects = Store::open()?.list_local_projects()?;
        Ok(ProjectList {
            projects: projects.iter().map(Project::of).collect(),
        })
    }
}

pub struct Get;

impl Command for Get {
    const NAME: &'static str = "projects.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ProjectReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ProjectReply, ApiError> {
        let project = crate::resolve::resolve_project(&Store::open()?, &id)?;
        Ok(ProjectReply::of(&project))
    }
}

#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub run_command: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "orx_system::icon_schema::nullable_project_icon_schema")]
    pub icon: Option<Option<Value>>,
}

pub struct Update;

impl Command for Update {
    const NAME: &'static str = "projects.update";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/projects/{id}";
    type Cx = Cx;
    type Path = String;
    type Input = ProjectEdit;
    type Output = ProjectReply;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ProjectEdit) -> Result<ProjectReply, ApiError> {
        let store = Store::open()?;
        let id = crate::resolve::resolve_project(&store, &id)?.id;
        let _admission = cx.gates.admit_project(&id)?;
        if req.name.is_none() && req.run_command.is_none() && req.icon.is_none() {
            return Err(bad_request(
                "nothing to update: pass name, runCommand or icon",
            ));
        }
        if let Some(Some(icon)) = &req.icon {
            validate_project_icon(icon)?;
        }
        let name = req.name.as_deref().map(str::trim);
        if name.is_some_and(str::is_empty) {
            return Err(bad_request("name cannot be empty"));
        }
        let run_command = req
            .run_command
            .as_ref()
            .map(|cmd| cmd.as_deref().filter(|c| !c.trim().is_empty()));
        store.edit_local_project(
            &id,
            name,
            run_command,
            req.icon.as_ref().map(Option::as_ref),
        )?;
        let project = crate::resolve::resolve_project(&store, &id)?;
        Ok(ProjectReply::of(&project))
    }
}

pub struct Open;

impl Command for Open {
    const NAME: &'static str = "projects.open";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/open";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ProjectReply;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<ProjectReply, ApiError> {
        let store = Store::open()?;
        store.touch_local_project(&id)?;
        let project = crate::resolve::resolve_project(&store, &id)?;
        Ok(ProjectReply::of(&project))
    }
}

pub fn validate_project_icon(icon: &Value) -> std::result::Result<(), ApiError> {
    let Some(file) = icon.get("file") else {
        return orx_system::icon_schema::validate_icon(icon).map_err(bad_request);
    };
    let path = file
        .as_str()
        .ok_or_else(|| bad_request("Choose an image in the project"))?;
    let (_, rel_path) = validated_project_file_path(path)?;
    let image = rel_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "gif", "webp", "svg", "ico"]
                .contains(&ext.to_ascii_lowercase().as_str())
        });
    let fields = icon.as_object().map_or(0, serde_json::Map::len);
    if !image || fields != 1 + usize::from(icon.get("color").is_some()) {
        return Err(bad_request(
            "Choose a PNG, JPEG, GIF, WebP, SVG or ICO image in the project",
        ));
    }
    Ok(())
}
