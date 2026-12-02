use super::files::{
    api_rel_path, resolve_checkout_root, touches_git_dir, validated_project_file_path,
};
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/file/latex", post(compile_project_latex))
        .route("/api/latex/engine", get(latex_engine))
        .route(
            "/api/projects/{id}/file/overleaf",
            get(overleaf_link)
                .post(link_overleaf)
                .delete(unlink_overleaf),
        )
        .route("/api/projects/{id}/file/overleaf/sync", post(sync_overleaf))
        .route(
            "/api/projects/{id}/file/overleaf/status",
            get(overleaf_status),
        )
        .route(
            "/api/projects/{id}/file/overleaf/upload",
            get(overleaf_upload),
        )
        .route("/api/overleaf/settings", get(overleaf_settings))
        .route(
            "/api/overleaf/token",
            post(set_overleaf_token).delete(delete_overleaf_token),
        )
        .route(
            "/api/overleaf/session",
            post(set_overleaf_session).delete(delete_overleaf_session),
        )
        .route(
            "/api/overleaf/session/import",
            post(import_overleaf_session),
        )
        .route(
            "/api/projects/{id}/file/overleaf/live",
            post(start_overleaf_live).delete(stop_overleaf_live),
        )
}

async fn latex_engine() -> ApiResult {
    blocking_api(move || {
        let engine = local::latex::find_engine();
        Ok(Json(json!({
            "engine": engine,
            "hint": engine.is_none().then(local::latex::install_hint),
            "installCommand": engine.is_none().then(local::latex::install_command).flatten(),
        })))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverleafFileQ {
    path: String,
    session_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverleafFileReq {
    path: String,
    session_id: Option<String>,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    resolve: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    retry: bool,
}

fn overleaf_link_json(link: Option<&crate::store::OverleafLink>) -> Value {
    let Some(link) = link else {
        return Value::Null;
    };
    let project = link.project();
    json!({
        "projectId": project.id,
        "host": project.live_host(),
        "url": project.web_url(),
    })
}

fn overleaf_state_json(link: Option<&crate::store::OverleafLink>) -> Value {
    json!({
        "hasToken": local::overleaf::token().is_some(),
        "hasSession": local::overleaf_live::session().is_some(),
        "link": overleaf_link_json(link),
    })
}

async fn overleaf_settings() -> ApiResult {
    blocking_api(move || {
        Ok(Json(json!({
            "hasToken": local::overleaf::token().is_some(),
            "hasSession": local::overleaf_live::session().is_some(),
        })))
    })
    .await
}

#[derive(Deserialize)]
struct SetOverleafTokenReq {
    token: String,
}

async fn set_overleaf_token(Json(req): Json<SetOverleafTokenReq>) -> ApiResult {
    blocking_api(move || {
        let token = req.token.trim().to_string();
        if token.is_empty() {
            return Err(bad_request("token is required"));
        }
        // A newline would add a second field to the credential line the helper
        // feeds git.
        if token
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii())
        {
            return Err(bad_request(
                "That does not look like an Overleaf token — it has spaces, line breaks, or characters a token does not contain. Copy it again from Overleaf's Account Settings.",
            ));
        }
        local::overleaf::set_token(&token)?;
        Ok(Json(json!({ "hasToken": true })))
    })
    .await
}

async fn delete_overleaf_token() -> ApiResult {
    blocking_api(move || {
        local::overleaf::clear_token()?;
        Ok(Json(json!({ "hasToken": false })))
    })
    .await
}

#[derive(Deserialize)]
struct SetOverleafSessionReq {
    session: String,
    #[serde(default)]
    host: Option<String>,
}

async fn set_overleaf_session(Json(req): Json<SetOverleafSessionReq>) -> ApiResult {
    blocking_api(move || {
        let host = req.host.as_deref().unwrap_or(local::overleaf::CLOUD_HOST);
        local::overleaf_live::set_session(host, &req.session).map_err(bad_request)?;
        Ok(Json(json!({ "hasSession": true })))
    })
    .await
}

async fn delete_overleaf_session() -> ApiResult {
    blocking_api(move || {
        local::overleaf_live::clear_session()?;
        Ok(Json(json!({ "hasSession": false })))
    })
    .await
}

#[derive(Deserialize)]
struct ImportOverleafSessionReq {
    #[serde(default)]
    host: Option<String>,
}

async fn import_overleaf_session(Json(req): Json<ImportOverleafSessionReq>) -> ApiResult {
    blocking_api(move || {
        let host = req
            .host
            .as_deref()
            .unwrap_or(local::overleaf::CLOUD_HOST)
            .to_string();
        if !local::browser_cookies::SUPPORTED {
            return Err(bad_request(
                "Importing from a browser works on macOS only. Paste the cookie instead.",
            ));
        }
        let imported = local::browser_cookies::import_session(&host)
            .map_err(bad_request)?
            .ok_or_else(|| {
                bad_request(
                    "No Overleaf session was found in a browser on this machine. Sign in to Overleaf in your browser, or paste the cookie.",
                )
            })?;
        local::overleaf_live::set_session(&host, &imported.cookie).map_err(bad_request)?;
        Ok(Json(json!({ "hasSession": true, "source": imported.source })))
    })
    .await
}

fn overleaf_live_json(key: &str, status: Option<local::overleaf_live::Status>) -> Value {
    json!({
        "key": key,
        "status": status.map(|status| status.json()),
    })
}

struct LiveTarget {
    project: local::overleaf::Project,
    dir: std::path::PathBuf,
    scope: local::overleaf_live::Scope,
}

impl LiveTarget {
    fn key(&self) -> String {
        local::overleaf_live::key_for(&self.project, &self.dir, &self.scope)
    }
}

fn paper_dir(full: &std::path::Path) -> std::result::Result<&std::path::Path, ApiError> {
    full.parent()
        .ok_or_else(|| ApiError::from(anyhow!("{} has no parent directory", full.display())))
}

fn overleaf_live_target(
    id: &str,
    path: &str,
    session_id: Option<&str>,
) -> std::result::Result<LiveTarget, ApiError> {
    let (rel, _, full) = resolve_project_tex(id, path, session_id)?;
    let link = Store::open()?
        .overleaf_link(id, &rel)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    let dir = paper_dir(&full)?.to_path_buf();
    Ok(LiveTarget {
        project: link.project(),
        dir,
        scope: local::overleaf_live::Scope {
            project_id: id.to_string(),
            session_id: session_id.map(str::to_string),
            folder: local::overleaf::folder_of(&rel),
        },
    })
}

async fn start_overleaf_live(
    Path(id): Path<String>,
    Json(req): Json<OverleafFileReq>,
) -> ApiResult {
    blocking_api(move || {
        let target = overleaf_live_target(&id, &req.path, req.session_id.as_deref())?;
        let (host, cookie) = local::overleaf_live::session()
            .ok_or_else(|| bad_request("Add an Overleaf session cookie in Settings first."))?;
        if host != target.project.live_host() {
            return Err(bad_request(format!(
                "The saved session cookie is for {host}, but this paper is linked to a project on {}. Add one for that site.",
                target.project.live_host()
            )));
        }
        let config = local::overleaf_live::Config {
            project: target.project,
            dir: target.dir,
            cookie,
            scope: target.scope,
        };
        let (key, status) = local::overleaf_live::start(config, req.retry);
        Ok(Json(overleaf_live_json(&key, Some(status))))
    })
    .await
}

async fn stop_overleaf_live(Path(id): Path<String>, Query(q): Query<OverleafFileQ>) -> ApiResult {
    blocking_api(move || {
        let key = overleaf_live_target(&id, &q.path, q.session_id.as_deref())?.key();
        local::overleaf_live::stop(&key);
        Ok(Json(overleaf_live_json(&key, None)))
    })
    .await
}

async fn overleaf_link(Path(id): Path<String>, Query(q): Query<OverleafFileQ>) -> ApiResult {
    blocking_api(move || {
        let (rel, ..) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())?;
        let store = Store::open()?;
        let link = store.overleaf_link(&id, &rel)?;
        Ok(Json(overleaf_state_json(link.as_ref())))
    })
    .await
}

async fn link_overleaf(Path(id): Path<String>, Json(req): Json<OverleafFileReq>) -> ApiResult {
    blocking_api(move || {
        let (rel, _, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
        let token = local::overleaf::token()
            .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
        let raw = req.project.unwrap_or_default();
        let project = local::overleaf::parse_project(&raw).map_err(bad_request)?;
        local::overleaf::probe(&project, &token).map_err(|e| bad_request(e.to_string()))?;
        let store = Store::open()?;
        let link = crate::store::OverleafLink {
            overleaf_project_id: project.id,
            host: project.host,
            head: String::new(),
            baseline: Default::default(),
            root: String::new(),
        };
        store.set_overleaf_link(&id, &rel, &link)?;
        local::overleaf_live::stop_dir(paper_dir(&full)?);
        Ok(Json(overleaf_state_json(Some(&link))))
    })
    .await
}

async fn unlink_overleaf(Path(id): Path<String>, Query(q): Query<OverleafFileQ>) -> ApiResult {
    blocking_api(move || {
        let (rel, _) = validated_project_file_path(&q.path)?;
        if let Ok(target) = overleaf_live_target(&id, &rel, q.session_id.as_deref()) {
            local::overleaf_live::stop_dir(&target.dir);
        }
        let store = Store::open()?;
        store.clear_overleaf_link(&id, &rel)?;
        Ok(Json(overleaf_state_json(None)))
    })
    .await
}

async fn sync_overleaf(Path(id): Path<String>, Json(req): Json<OverleafFileReq>) -> ApiResult {
    blocking_api(move || {
        let (rel, root, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
        let (token, link) = linked(&id, &rel)?;
        let root = root.to_string_lossy().to_string();
        let baseline = if link.root == root {
            link.baseline.clone()
        } else {
            Default::default()
        };
        let project = link.project();
        let folder = local::overleaf::folder_of(&rel);
        let mut resolutions = std::collections::BTreeMap::new();
        for (path, how) in &req.resolve {
            let how = match how.as_str() {
                "take-overleaf" => local::overleaf::Resolution::TakeOverleaf,
                "keep-local" => local::overleaf::Resolution::KeepLocal,
                other => return Err(bad_request(format!("unknown resolution {other:?}"))),
            };
            if let Some(path) = local::overleaf::from_checkout(folder.as_deref(), path) {
                resolutions.insert(path, how);
            }
        }
        let paused = local::overleaf_live::pause(paper_dir(&full)?);
        let outcome = local::overleaf::collect(&full).and_then(|payload| {
            local::overleaf::sync(&payload, &project, &token, &baseline, &resolutions)
        });
        if let Ok(outcome) = &outcome {
            paused.synced(&outcome.baseline);
        }
        drop(paused);
        let outcome = outcome.map_err(|e| bad_request(e.to_string()))?;
        let store = Store::open()?;
        store.set_overleaf_link(
            &id,
            &rel,
            &crate::store::OverleafLink {
                head: outcome.head.clone(),
                baseline: outcome.baseline.clone(),
                root,
                ..link
            },
        )?;
        Ok(Json(json!({
            "ok": true,
            "pulled": local::overleaf::to_checkout(folder.as_deref(), &outcome.pulled),
            "pushed": local::overleaf::to_checkout(folder.as_deref(), &outcome.pushed),
            "conflicts": local::overleaf::to_checkout(folder.as_deref(), &outcome.conflicts),
            "note": outcome.note,
        })))
    })
    .await
}

async fn overleaf_status(Path(id): Path<String>, Query(q): Query<OverleafFileQ>) -> ApiResult {
    blocking_api(move || {
        let (rel, ..) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())?;
        let (token, link) = linked(&id, &rel)?;
        let head = local::overleaf::remote_head(&link.project(), &token)
            .map_err(|e| bad_request(e.to_string()))?;
        Ok(Json(json!({ "remoteChanged": head != link.head })))
    })
    .await
}

fn linked(
    id: &str,
    path: &str,
) -> std::result::Result<(String, crate::store::OverleafLink), ApiError> {
    let token = local::overleaf::token()
        .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
    let link = Store::open()?
        .overleaf_link(id, path)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    Ok((token, link))
}

async fn overleaf_upload(Path(id): Path<String>, Query(q): Query<OverleafFileQ>) -> Response {
    let built = tokio::task::spawn_blocking(move || {
        let (_, _, full) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())
            .map_err(|e| anyhow!("{}", e.1))?;
        let payload = local::overleaf::collect(&full)?;
        local::overleaf::upload_form_html(&payload)
    })
    .await;
    match built {
        Ok(Ok(html)) => Html(html).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Html(format!(
                "<!doctype html><meta charset=\"utf-8\"><p>{}</p>",
                local::overleaf::escape(&e.to_string())
            )),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html(format!("<!doctype html><meta charset=\"utf-8\"><p>{e}</p>")),
        )
            .into_response(),
    }
}

fn resolve_project_tex(
    id: &str,
    path: &str,
    session_id: Option<&str>,
) -> std::result::Result<(String, std::path::PathBuf, std::path::PathBuf), ApiError> {
    let (rel, rel_path) = validated_project_file_path(path)?;
    if touches_git_dir(&rel_path) {
        return Err(bad_request("cannot read files under .git"));
    }
    if !rel.to_ascii_lowercase().ends_with(".tex") {
        return Err(bad_request("not a .tex file"));
    }
    let store = Store::open()?;
    let project = store
        .get_local_project(id)?
        .ok_or_else(|| not_found("project"))?;
    let (root, root_kind) = resolve_checkout_root(&store, &project, session_id)?;
    if session_id.is_some() && root_kind == "clone" {
        return Err(bad_request(
            "this session's worktree is no longer available — reload the file",
        ));
    }
    let full = match crate::paths::canonicalize(root.join(&rel_path)) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found("file")),
        Err(e) => return Err(ApiError::from(anyhow!("could not read the file: {e}"))),
    };
    if !full.starts_with(&root) {
        return Err(bad_request("path escapes repository"));
    }
    if full.is_dir() {
        return Err(bad_request("path is a directory"));
    }
    Ok((rel, root, full))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompileLatexReq {
    path: String,
    session_id: Option<String>,
}

async fn compile_project_latex(
    Path(id): Path<String>,
    Json(req): Json<CompileLatexReq>,
) -> ApiResult {
    blocking_api(move || {
        let (_, root, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
        if let Some(hint) = local::latex::missing_toolchain(&full) {
            return Err(bad_request(hint));
        }
        let result = local::latex::compile(&full)?;
        let pdf_path = match result.pdf.as_deref() {
            Some(pdf) => {
                Some(api_rel_path(pdf.strip_prefix(&root).map_err(|_| {
                    anyhow!("compiled PDF landed outside the checkout")
                })?))
            }
            None => None,
        };
        Ok(Json(json!({
            "ok": pdf_path.is_some(),
            "pdfPath": pdf_path,
            "engine": result.engine,
            "note": result.note,
            "hadErrors": result.had_errors,
            "log": result.log,
        })))
    })
    .await
}
