use super::*;

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SkillsQ {
    #[schemars(with = "Option<String>")]
    harness: Option<agents::Harness>,
    project: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SkillSource {
    Builtin,
    User,
    Project,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SkillEntry {
    name: String,
    description: String,
    source: SkillSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Option<String>>")]
    harness: Option<Option<agents::Harness>>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SkillList {
    skills: Vec<SkillEntry>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SkillContent {
    name: String,
    content: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SkillNamePath {
    name: String,
}

pub struct ListSkills;
pub struct GetSkill;
pub struct ListUserSkills;
pub struct UploadUserSkill;
pub struct DeleteUserSkill;
pub struct GetUserSkill;
pub struct UpdateUserSkill;

impl Command for ListSkills {
    const NAME: &'static str = "skills.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/skills";
    type Path = ();
    type Input = SkillsQ;
    type Output = SkillList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), q: SkillsQ) -> std::result::Result<SkillList, ApiError> {
        tokio::task::spawn_blocking(move || {
            let project = q.project.as_deref().and_then(|id| {
                crate::get_local_project(&Store::open().ok()?, id)
                    .ok()
                    .flatten()
            });
            let project_skills = project
                .as_ref()
                .map(|project| {
                    crate::skills::uploaded::list_project_skills(
                        std::path::Path::new(&project.repo_path),
                        q.harness.as_ref(),
                    )
                })
                .unwrap_or_default();
            let project_names: HashSet<_> =
                project_skills.iter().map(|skill| &skill.name).collect();
            let builtin = |name: &str, description: String| SkillEntry {
                name: name.to_string(),
                description,
                source: SkillSource::Builtin,
                plugin: None,
                harness: None,
            };
            let mut skills: Vec<SkillEntry> = crate::skills::catalog::CATALOG
                .iter()
                .map(|s| builtin(s.name, s.description.to_string()))
                .collect();
            for s in crate::skills::bundled::skills(crate::skills::bundled::SkillSet::Local) {
                skills.push(builtin(s.name, s.description()));
            }
            for s in crate::skills::uploaded::list_for_harness(q.harness.as_ref()) {
                skills.push(SkillEntry {
                    name: if project_names.contains(&s.name) {
                        format!("{}@u", s.name)
                    } else {
                        s.name
                    },
                    description: s.description,
                    source: SkillSource::User,
                    plugin: Some(s.plugin),
                    harness: Some(q.harness.clone()),
                });
            }
            for s in project_skills {
                skills.push(SkillEntry {
                    name: format!("{}@p", s.name),
                    description: s.description,
                    source: SkillSource::Project,
                    plugin: None,
                    harness: Some(q.harness.clone()),
                });
            }
            SkillList { skills }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))
    }
}

impl Command for GetSkill {
    const NAME: &'static str = "skills.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/skills/{name}";
    type Path = SkillNamePath;
    type Input = SkillsQ;
    type Output = SkillContent;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        SkillNamePath { name }: SkillNamePath,
        q: SkillsQ,
    ) -> std::result::Result<SkillContent, ApiError> {
        if crate::skills::uploaded::parse_selection(&name).is_none() {
            return Err(bad_request("invalid skill name"));
        }
        let github_enabled = if let Some(project_id) = q.project.as_deref() {
            Store::open()
                .ok()
                .and_then(|store| crate::get_local_project(&store, project_id).ok().flatten())
                .is_some_and(|project| project.github_enabled())
        } else {
            false
        };
        if let Some(content) = crate::skills::catalog::instructions(&name, false, github_enabled) {
            return Ok(SkillContent { name, content });
        }
        let bundled = crate::skills::bundled::skills(crate::skills::bundled::SkillSet::Local)
            .into_iter()
            .find(|skill| skill.name == name);
        if let Some(content) =
            bundled.and_then(|skill| crate::skills::uploaded::strip_frontmatter(skill.content))
        {
            return Ok(SkillContent {
                name,
                content: content.to_string(),
            });
        }
        let skill_name = name.clone();
        let project_repo = q
            .project
            .as_deref()
            .and_then(|id| {
                crate::get_local_project(&Store::open().ok()?, id)
                    .ok()
                    .flatten()
            })
            .map(|project| project.repo_path);
        let content = tokio::task::spawn_blocking(move || {
            crate::skills::uploaded::content(
                &skill_name,
                q.harness.as_ref(),
                project_repo.as_deref().map(std::path::Path::new),
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .ok_or_else(|| not_found("skill"))?;
        Ok(SkillContent { name, content })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserSkillView {
    name: String,
    origin: Option<String>,
    bytes: u64,
    updated_at: i64,
}

impl UserSkillView {
    fn of(s: crate::skills::uploaded::UserSkill) -> Self {
        Self {
            name: s.name,
            origin: s.origin,
            bytes: s.bytes,
            updated_at: s.updated_at,
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct UserSkillList {
    skills: Vec<UserSkillView>,
    discovery: Vec<crate::skills::uploaded::SkillDiscovery>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SavedUserSkill {
    skill: UserSkillView,
}

impl Command for ListUserSkills {
    const NAME: &'static str = "userSkills.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/user-skills";
    type Path = ();
    type Input = ();
    type Output = UserSkillList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<UserSkillList, ApiError> {
        tokio::task::spawn_blocking(|| {
            let (skills, discovery) = crate::skills::uploaded::list();
            UserSkillList {
                skills: skills.into_iter().map(UserSkillView::of).collect(),
                discovery,
            }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UploadSkillReq {
    filename: String,
    content_base64: String,
}

impl Command for UploadUserSkill {
    const NAME: &'static str = "userSkills.upload";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/user-skills";
    type Path = ();
    type Input = UploadSkillReq;
    type Output = SavedUserSkill;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        req: UploadSkillReq,
    ) -> std::result::Result<SavedUserSkill, ApiError> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(req.content_base64.trim())
            .map_err(|e| bad_request(format!("invalid file data: {e}")))?;

        let saved =
            crate::skills::uploaded::save_upload(&req.filename, &bytes).map_err(bad_request)?;

        Ok(SavedUserSkill {
            skill: UserSkillView::of(saved),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct DeleteByNameQ {
    name: String,
}

impl Command for DeleteUserSkill {
    const NAME: &'static str = "userSkills.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/user-skills";
    type Path = ();
    type Input = DeleteByNameQ;
    type Output = Done;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), q: DeleteByNameQ) -> std::result::Result<Done, ApiError> {
        tokio::task::spawn_blocking(move || crate::skills::uploaded::delete(&q.name))
            .await
            .map_err(|e| ApiError::from(anyhow!(e)))?
            .map_err(bad_request)?;
        Ok(Done { ok: true })
    }
}

impl Command for GetUserSkill {
    const NAME: &'static str = "userSkills.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/user-skills/{name}";
    type Path = SkillNamePath;
    type Input = ();
    type Output = SkillContent;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        SkillNamePath { name }: SkillNamePath,
        (): (),
    ) -> std::result::Result<SkillContent, ApiError> {
        let lookup = name.clone();
        let content =
            tokio::task::spawn_blocking(move || crate::skills::uploaded::read_markdown(&lookup))
                .await
                .map_err(|e| ApiError::from(anyhow!(e)))?
                .map_err(bad_request)?
                .ok_or_else(|| not_found("skill"))?;
        Ok(SkillContent { name, content })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct UpdateSkillReq {
    content: String,
}

impl Command for UpdateUserSkill {
    const NAME: &'static str = "userSkills.update";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/user-skills/{name}";
    type Path = SkillNamePath;
    type Input = UpdateSkillReq;
    type Output = SavedUserSkill;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        SkillNamePath { name }: SkillNamePath,
        req: UpdateSkillReq,
    ) -> std::result::Result<SavedUserSkill, ApiError> {
        let saved = tokio::task::spawn_blocking(move || {
            crate::skills::uploaded::update_markdown(&name, &req.content)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(bad_request)?;
        Ok(SavedUserSkill {
            skill: UserSkillView::of(saved),
        })
    }
}

pub struct ListLatexTemplates;
pub struct UploadLatexTemplate;
pub struct DeleteLatexTemplate;

#[derive(Serialize, schemars::JsonSchema)]
pub struct LatexTemplateList {
    templates: Vec<crate::skills::templates::LatexTemplate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SavedLatexTemplate {
    template: crate::skills::templates::LatexTemplate,
}

impl Command for ListLatexTemplates {
    const NAME: &'static str = "latexTemplates.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/latex-templates";
    type Path = ();
    type Input = ();
    type Output = LatexTemplateList;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<LatexTemplateList, ApiError> {
        Ok(LatexTemplateList {
            templates: crate::skills::templates::list(),
        })
    }
}

impl Command for UploadLatexTemplate {
    const NAME: &'static str = "latexTemplates.upload";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/latex-templates";
    type Path = ();
    type Input = UploadSkillReq;
    type Output = SavedLatexTemplate;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        req: UploadSkillReq,
    ) -> std::result::Result<SavedLatexTemplate, ApiError> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(req.content_base64.trim())
            .map_err(|e| bad_request(format!("invalid file data: {e}")))?;
        let template =
            crate::skills::templates::save_upload(&req.filename, &bytes).map_err(bad_request)?;
        Ok(SavedLatexTemplate { template })
    }
}

impl Command for DeleteLatexTemplate {
    const NAME: &'static str = "latexTemplates.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/latex-templates";
    type Path = ();
    type Input = DeleteByNameQ;
    type Output = Done;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), q: DeleteByNameQ) -> std::result::Result<Done, ApiError> {
        crate::skills::templates::delete(&q.name).map_err(bad_request)?;
        Ok(Done { ok: true })
    }
}
