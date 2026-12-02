use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/skills", get(list_skills))
        .route("/api/skills/{name}", get(get_skill))
        .route(
            "/api/user-skills",
            get(list_user_skills)
                .post(upload_user_skill)
                .delete(delete_user_skill),
        )
        .route(
            "/api/user-skills/{name}",
            get(get_user_skill).put(update_user_skill),
        )
        .route(
            "/api/settings/instructions",
            get(get_instructions).put(save_instructions),
        )
        .route(
            "/api/latex-templates",
            get(list_latex_templates)
                .post(upload_latex_template)
                .delete(delete_latex_template),
        )
}

#[derive(Deserialize)]
struct SkillsQ {
    harness: Option<String>,
    project: Option<String>,
}

async fn list_skills(Query(q): Query<SkillsQ>) -> ApiResult {
    tokio::task::spawn_blocking(move || {
        let project = q.project.as_deref().and_then(|id| {
            Store::open().ok()?.get_local_project(id).ok().flatten()
        });
        let project_skills = project
            .as_ref()
            .map(|project| {
                crate::local::user_skills::list_project_skills(
                    std::path::Path::new(&project.repo_path),
                    q.harness.as_deref(),
                )
            })
            .unwrap_or_default();
        let project_names: HashSet<_> = project_skills.iter().map(|skill| &skill.name).collect();
        let mut skills: Vec<Value> = crate::local::skills::CATALOG
            .iter()
            .map(|s| {
                json!({
                    "name": s.name,
                    "description": s.description,
                    "source": "builtin",
                })
            })
            .collect();
        for s in crate::local::agent_skills::skills(crate::local::agent_skills::SkillSet::Local) {
            skills.push(json!({
                "name": s.name,
                "description": s.description(),
                "source": "builtin",
            }));
        }
        for s in crate::local::user_skills::list_for_harness(q.harness.as_deref()) {
            skills.push(json!({
                "name": if project_names.contains(&s.name) { format!("{}@u", s.name) } else { s.name },
                "description": s.description,
                "source": "user",
                "plugin": s.plugin,
                "harness": q.harness,
            }));
        }
        for s in project_skills {
            skills.push(json!({
                "name": format!("{}@p", s.name),
                "description": s.description,
                "source": "project",
                "harness": q.harness,
            }));
        }
        Json(json!({ "skills": skills }))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))
}

async fn get_skill(Path(name): Path<String>, Query(q): Query<SkillsQ>) -> ApiResult {
    if crate::local::user_skills::parse_selection(&name).is_none() {
        return Err(bad_request("invalid skill name"));
    }
    let github_enabled = if let Some(project_id) = q.project.as_deref() {
        Store::open()
            .ok()
            .and_then(|store| store.get_local_project(project_id).ok().flatten())
            .is_some_and(|project| project.github_enabled())
    } else {
        false
    };
    if let Some(content) = crate::local::skills::instructions(&name, false, github_enabled) {
        return Ok(Json(json!({ "name": name, "content": content })));
    }
    let bundled = crate::local::agent_skills::skills(crate::local::agent_skills::SkillSet::Local)
        .into_iter()
        .find(|skill| skill.name == name);
    if let Some(content) =
        bundled.and_then(|skill| crate::local::user_skills::strip_frontmatter(skill.content))
    {
        return Ok(Json(json!({ "name": name, "content": content })));
    }
    let skill_name = name.clone();
    let project_repo = q
        .project
        .as_deref()
        .and_then(|id| Store::open().ok()?.get_local_project(id).ok().flatten())
        .map(|project| project.repo_path);
    let content = tokio::task::spawn_blocking(move || {
        crate::local::user_skills::content(
            &skill_name,
            q.harness.as_deref(),
            project_repo.as_deref().map(std::path::Path::new),
        )
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))?
    .ok_or_else(|| not_found("skill"))?;
    Ok(Json(json!({ "name": name, "content": content })))
}

fn user_skill_json(s: &crate::local::user_skills::UserSkill) -> Value {
    json!({
        "name": s.name,
        "origin": s.origin,
        "bytes": s.bytes,
        "updatedAt": s.updated_at,
    })
}

async fn list_user_skills() -> ApiResult {
    tokio::task::spawn_blocking(|| {
        let (skills, discovery) = crate::local::user_skills::list();
        let skills: Vec<Value> = skills.iter().map(user_skill_json).collect();
        Json(json!({ "skills": skills, "discovery": discovery }))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadSkillReq {
    filename: String,
    content_base64: String,
}

async fn upload_user_skill(Json(req): Json<UploadSkillReq>) -> ApiResult {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(req.content_base64.trim())
        .map_err(|e| bad_request(format!("invalid file data: {e}")))?;

    let saved =
        crate::local::user_skills::save_upload(&req.filename, &bytes).map_err(bad_request)?;

    Ok(Json(json!({ "skill": user_skill_json(&saved) })))
}

#[derive(Deserialize)]
struct DeleteByNameQ {
    name: String,
}

async fn delete_user_skill(Query(q): Query<DeleteByNameQ>) -> ApiResult {
    tokio::task::spawn_blocking(move || crate::local::user_skills::delete(&q.name))
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(bad_request)?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_user_skill(Path(name): Path<String>) -> ApiResult {
    let lookup = name.clone();
    let content =
        tokio::task::spawn_blocking(move || crate::local::user_skills::read_markdown(&lookup))
            .await
            .map_err(|e| ApiError::from(anyhow!(e)))?
            .map_err(bad_request)?
            .ok_or_else(|| not_found("skill"))?;
    Ok(Json(json!({ "name": name, "content": content })))
}

#[derive(Deserialize)]
struct UpdateSkillReq {
    content: String,
}

async fn update_user_skill(Path(name): Path<String>, Json(req): Json<UpdateSkillReq>) -> ApiResult {
    let saved = tokio::task::spawn_blocking(move || {
        crate::local::user_skills::update_markdown(&name, &req.content)
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))?
    .map_err(bad_request)?;
    Ok(Json(json!({ "skill": user_skill_json(&saved) })))
}

fn instructions_json(
    path: &std::path::Path,
    snapshot: &crate::local::chat::instructions::Snapshot,
) -> Value {
    json!({ "content": snapshot.content, "version": snapshot.version, "path": path })
}

async fn get_instructions() -> ApiResult {
    use crate::local::chat::instructions;
    let path = instructions::path();
    let snapshot = tokio::task::spawn_blocking({
        let path = path.clone();
        move || instructions::read(&path)
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))?
    .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    Ok(Json(instructions_json(&path, &snapshot)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveInstructionsReq {
    content: String,
    base_version: String,
}

async fn save_instructions(
    Json(req): Json<SaveInstructionsReq>,
) -> std::result::Result<Response, ApiError> {
    use crate::local::chat::instructions;
    let path = instructions::path();
    let written = tokio::task::spawn_blocking({
        let path = path.clone();
        move || instructions::write(&path, &req.content, &req.base_version)
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))?
    .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
    Ok(match written {
        Ok(saved) => Json(instructions_json(&path, &saved)).into_response(),
        Err(current) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "Your OpenResearch instructions changed since you opened them. Your edits are kept; review the saved version before saving again.",
                "code": "fileChanged",
                "currentVersion": current.version,
                "exists": current.exists,
            })),
        )
            .into_response(),
    })
}

fn latex_template_json(t: &crate::local::latex_templates::LatexTemplate) -> Value {
    json!({
        "name": t.name,
        "entry": t.entry,
        "supportFiles": t.support_files,
        "bytes": t.bytes,
        "updatedAt": t.updated_at,
    })
}

async fn list_latex_templates() -> ApiResult {
    let templates: Vec<Value> = crate::local::latex_templates::list()
        .iter()
        .map(latex_template_json)
        .collect();
    Ok(Json(json!({ "templates": templates })))
}

async fn upload_latex_template(Json(req): Json<UploadSkillReq>) -> ApiResult {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(req.content_base64.trim())
        .map_err(|e| bad_request(format!("invalid file data: {e}")))?;
    let saved =
        crate::local::latex_templates::save_upload(&req.filename, &bytes).map_err(bad_request)?;
    Ok(Json(json!({ "template": latex_template_json(&saved) })))
}

async fn delete_latex_template(Query(q): Query<DeleteByNameQ>) -> ApiResult {
    crate::local::latex_templates::delete(&q.name).map_err(bad_request)?;
    Ok(Json(json!({ "ok": true })))
}
