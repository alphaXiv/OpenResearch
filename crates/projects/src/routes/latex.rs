use super::*;
use crate::db::ProjectsDb;

pub struct LatexEngine;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LatexEngineOutput {
    engine: Option<&'static str>,
    hint: Option<String>,
    install_command: Option<&'static str>,
}

impl Command for LatexEngine {
    const NAME: &'static str = "latex.engine";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/latex/engine";
    type Path = ();
    type Input = ();
    type Output = LatexEngineOutput;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<LatexEngineOutput, ApiError> {
        blocking_api(move || {
            let engine = crate::paper::latex::find_engine();
            Ok(LatexEngineOutput {
                engine,
                hint: engine.is_none().then(crate::paper::latex::install_hint),
                install_command: engine
                    .is_none()
                    .then(crate::paper::latex::install_command)
                    .flatten(),
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafFileQ {
    pub path: String,
    pub session_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafFileReq {
    path: String,
    session_id: Option<String>,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    resolve: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    retry: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafLinkView {
    project_id: String,
    host: String,
    url: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafState {
    has_token: bool,
    has_session: bool,
    link: Option<OverleafLinkView>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafSettings {
    has_token: bool,
    has_session: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafToken {
    has_token: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafSession {
    has_session: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportedOverleafSession {
    has_session: bool,
    source: String,
}

pub fn overleaf_state(link: Option<&crate::db::OverleafLink>) -> OverleafState {
    OverleafState {
        has_token: crate::paper::credentials::token().is_some(),
        has_session: crate::paper::credentials::session().is_some(),
        link: link.map(|link| {
            let project = link.project();
            OverleafLinkView {
                host: project.live_host(),
                url: project.web_url(),
                project_id: project.id,
            }
        }),
    }
}

pub struct GetOverleafSettings;
pub struct SetOverleafToken;
pub struct DeleteOverleafToken;
pub struct SetOverleafSession;
pub struct DeleteOverleafSession;
pub struct ImportOverleafSession;
pub struct StartOverleafLive;
pub struct StopOverleafLive;
pub struct GetOverleafLink;
pub struct LinkOverleaf;
pub struct UnlinkOverleaf;
pub struct SyncOverleaf;

#[derive(Serialize, schemars::JsonSchema)]
pub struct OverleafSynced {
    ok: bool,
    pulled: Vec<String>,
    pushed: Vec<String>,
    conflicts: Vec<String>,
    note: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafRemote {
    remote_changed: bool,
}
pub struct OverleafRemoteStatus;

impl Command for GetOverleafSettings {
    const NAME: &'static str = "overleaf.settings";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/overleaf/settings";
    type Path = ();
    type Input = ();
    type Output = OverleafSettings;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<OverleafSettings, ApiError> {
        blocking_api(move || {
            Ok(OverleafSettings {
                has_token: crate::paper::credentials::token().is_some(),
                has_session: crate::paper::credentials::session().is_some(),
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SetOverleafTokenReq {
    token: String,
}

impl Command for SetOverleafToken {
    const NAME: &'static str = "overleaf.setToken";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/overleaf/token";
    type Path = ();
    type Input = SetOverleafTokenReq;
    type Output = OverleafToken;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        req: SetOverleafTokenReq,
    ) -> std::result::Result<OverleafToken, ApiError> {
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
        crate::paper::credentials::set_token(&token)?;
        Ok(OverleafToken { has_token: true })
    })
    .await
    }
}

impl Command for DeleteOverleafToken {
    const NAME: &'static str = "overleaf.deleteToken";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/overleaf/token";
    type Path = ();
    type Input = ();
    type Output = OverleafToken;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<OverleafToken, ApiError> {
        blocking_api(move || {
            crate::paper::credentials::clear_token()?;
            Ok(OverleafToken { has_token: false })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SetOverleafSessionReq {
    session: String,
    #[serde(default)]
    host: Option<String>,
}

impl Command for SetOverleafSession {
    const NAME: &'static str = "overleaf.setSession";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/overleaf/session";
    type Path = ();
    type Input = SetOverleafSessionReq;
    type Output = OverleafSession;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        req: SetOverleafSessionReq,
    ) -> std::result::Result<OverleafSession, ApiError> {
        blocking_api(move || {
            let host = req
                .host
                .as_deref()
                .unwrap_or(crate::paper::overleaf::CLOUD_HOST);
            crate::paper::live::set_session(host, &req.session).map_err(bad_request)?;
            Ok(OverleafSession { has_session: true })
        })
        .await
    }
}

impl Command for DeleteOverleafSession {
    const NAME: &'static str = "overleaf.deleteSession";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/overleaf/session";
    type Path = ();
    type Input = ();
    type Output = OverleafSession;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<OverleafSession, ApiError> {
        blocking_api(move || {
            crate::paper::live::clear_session()?;
            Ok(OverleafSession { has_session: false })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ImportOverleafSessionReq {
    #[serde(default)]
    host: Option<String>,
}

impl Command for ImportOverleafSession {
    const NAME: &'static str = "overleaf.importSession";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/overleaf/session/import";
    type Path = ();
    type Input = ImportOverleafSessionReq;
    type Output = ImportedOverleafSession;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        req: ImportOverleafSessionReq,
    ) -> std::result::Result<ImportedOverleafSession, ApiError> {
        blocking_api(move || {
        let host = req
            .host
            .as_deref()
            .unwrap_or(crate::paper::overleaf::CLOUD_HOST)
            .to_string();
        if !crate::paper::browser_cookies::SUPPORTED {
            return Err(bad_request(
                "Importing from a browser works on macOS only. Paste the cookie instead.",
            ));
        }
        let imported = crate::paper::browser_cookies::import_session(&host)
            .map_err(bad_request)?
            .ok_or_else(|| {
                bad_request(
                    "No Overleaf session was found in a browser on this machine. Sign in to Overleaf in your browser, or paste the cookie.",
                )
            })?;
        crate::paper::live::set_session(&host, &imported.cookie).map_err(bad_request)?;
        Ok(ImportedOverleafSession {
            has_session: true,
            source: imported.source,
        })
    })
    .await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct OverleafLive {
    key: String,
    status: Option<crate::paper::live::Status>,
}

pub struct LiveTarget {
    project: crate::paper::overleaf::Project,
    dir: std::path::PathBuf,
    scope: crate::paper::live::Scope,
}

impl LiveTarget {
    fn key(&self) -> String {
        crate::paper::live::key_for(&self.project, &self.dir, &self.scope)
    }
}

pub fn paper_dir(full: &std::path::Path) -> std::result::Result<&std::path::Path, ApiError> {
    full.parent()
        .ok_or_else(|| ApiError::from(anyhow!("{} has no parent directory", full.display())))
}

pub fn overleaf_live_target(
    owners: store::Owners,
    id: &str,
    path: &str,
    session_id: Option<&str>,
) -> std::result::Result<LiveTarget, ApiError> {
    let (rel, _, full) = resolve_project_tex(owners, id, path, session_id)?;
    let link = ProjectsDb(&Store::open()?)
        .overleaf_link(id, &rel)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    let dir = paper_dir(&full)?.to_path_buf();
    Ok(LiveTarget {
        project: link.project(),
        dir,
        scope: crate::paper::live::Scope {
            project_id: id.to_string(),
            session_id: session_id.map(str::to_string),
            folder: crate::paper::overleaf::folder_of(&rel),
        },
    })
}

impl Command for StartOverleafLive {
    const NAME: &'static str = "overleaf.startLive";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/live";
    type Path = ProjectIdPath;
    type Input = OverleafFileReq;
    type Output = OverleafLive;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OverleafFileReq,
    ) -> std::result::Result<OverleafLive, ApiError> {
        let owners = cx.wiring.owners;
        let events = cx.wiring.live_events.clone();
        blocking_api(move || {
        let target = overleaf_live_target(owners, &id, &req.path, req.session_id.as_deref())?;
        let (host, cookie) = crate::paper::credentials::session()
            .ok_or_else(|| bad_request("Add an Overleaf session cookie in Settings first."))?;
        if host != target.project.live_host() {
            return Err(bad_request(format!(
                "The saved session cookie is for {host}, but this paper is linked to a project on {}. Add one for that site.",
                target.project.live_host()
            )));
        }
        let config = crate::paper::live::Config {
            project: target.project,
            dir: target.dir,
            cookie,
            scope: target.scope,
            events,
        };
        let (key, status) = crate::paper::live::start(config, req.retry);
        Ok(OverleafLive {
            key,
            status: Some(status),
        })
    })
    .await
    }
}

impl Command for StopOverleafLive {
    const NAME: &'static str = "overleaf.stopLive";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/live";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafLive;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafLive, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let key = overleaf_live_target(owners, &id, &q.path, q.session_id.as_deref())?.key();
            crate::paper::live::stop(&key);
            Ok(OverleafLive { key, status: None })
        })
        .await
    }
}

impl Command for GetOverleafLink {
    const NAME: &'static str = "overleaf.link";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafState;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafState, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let (rel, ..) = resolve_project_tex(owners, &id, &q.path, q.session_id.as_deref())?;
            let store = Store::open()?;
            let link = ProjectsDb(&store).overleaf_link(&id, &rel)?;
            Ok(overleaf_state(link.as_ref()))
        })
        .await
    }
}

impl Command for LinkOverleaf {
    const NAME: &'static str = "overleaf.linkProject";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Path = ProjectIdPath;
    type Input = OverleafFileReq;
    type Output = OverleafState;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OverleafFileReq,
    ) -> std::result::Result<OverleafState, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let (rel, _, full) =
                resolve_project_tex(owners, &id, &req.path, req.session_id.as_deref())?;
            let token = crate::paper::credentials::token()
                .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
            let raw = req.project.unwrap_or_default();
            let project = crate::paper::overleaf::parse_project(&raw).map_err(bad_request)?;
            crate::paper::overleaf::probe(&project, &token)
                .map_err(|e| bad_request(e.to_string()))?;
            let store = Store::open()?;
            let link = crate::db::OverleafLink {
                overleaf_project_id: project.id,
                host: project.host,
                head: String::new(),
                baseline: Default::default(),
                root: String::new(),
            };
            ProjectsDb(&store).set_overleaf_link(&id, &rel, &link)?;
            crate::paper::live::stop_dir(paper_dir(&full)?);
            Ok(overleaf_state(Some(&link)))
        })
        .await
    }
}

impl Command for UnlinkOverleaf {
    const NAME: &'static str = "overleaf.unlink";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafState;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafState, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let (rel, _) = validated_project_file_path(&q.path)?;
            if let Ok(target) = overleaf_live_target(owners, &id, &rel, q.session_id.as_deref()) {
                crate::paper::live::stop_dir(&target.dir);
            }
            let store = Store::open()?;
            ProjectsDb(&store).clear_overleaf_link(&id, &rel)?;
            Ok(overleaf_state(None))
        })
        .await
    }
}

impl Command for SyncOverleaf {
    const NAME: &'static str = "overleaf.sync";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/sync";
    type Path = ProjectIdPath;
    type Input = OverleafFileReq;
    type Output = OverleafSynced;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OverleafFileReq,
    ) -> std::result::Result<OverleafSynced, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let (rel, root, full) =
                resolve_project_tex(owners, &id, &req.path, req.session_id.as_deref())?;
            let (token, link) = linked(&id, &rel)?;
            let root = root.to_string_lossy().to_string();
            let baseline = if link.root == root {
                link.baseline.clone()
            } else {
                Default::default()
            };
            let project = link.project();
            let folder = crate::paper::overleaf::folder_of(&rel);
            let mut resolutions = std::collections::BTreeMap::new();
            for (path, how) in &req.resolve {
                let how = match how.as_str() {
                    "take-overleaf" => crate::paper::overleaf::Resolution::TakeOverleaf,
                    "keep-local" => crate::paper::overleaf::Resolution::KeepLocal,
                    other => return Err(bad_request(format!("unknown resolution {other:?}"))),
                };
                if let Some(path) = crate::paper::overleaf::from_checkout(folder.as_deref(), path) {
                    resolutions.insert(path, how);
                }
            }
            let paused = crate::paper::live::pause(paper_dir(&full)?);
            let outcome = crate::paper::overleaf::collect(&full).and_then(|payload| {
                crate::paper::overleaf::sync(&payload, &project, &token, &baseline, &resolutions)
            });
            if let Ok(outcome) = &outcome {
                paused.synced(&outcome.baseline);
            }
            drop(paused);
            let outcome = outcome.map_err(|e| bad_request(e.to_string()))?;
            let store = Store::open()?;
            ProjectsDb(&store).set_overleaf_link(
                &id,
                &rel,
                &crate::db::OverleafLink {
                    head: outcome.head.clone(),
                    baseline: outcome.baseline.clone(),
                    root,
                    ..link
                },
            )?;
            Ok(OverleafSynced {
                ok: true,
                pulled: crate::paper::overleaf::to_checkout(folder.as_deref(), &outcome.pulled),
                pushed: crate::paper::overleaf::to_checkout(folder.as_deref(), &outcome.pushed),
                conflicts: crate::paper::overleaf::to_checkout(
                    folder.as_deref(),
                    &outcome.conflicts,
                ),
                note: outcome.note,
            })
        })
        .await
    }
}

impl Command for OverleafRemoteStatus {
    const NAME: &'static str = "overleaf.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/status";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafRemote;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafRemote, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let (rel, ..) = resolve_project_tex(owners, &id, &q.path, q.session_id.as_deref())?;
            let (token, link) = linked(&id, &rel)?;
            let head = crate::paper::overleaf::remote_head(&link.project(), &token)
                .map_err(|e| bad_request(e.to_string()))?;
            Ok(OverleafRemote {
                remote_changed: head != link.head,
            })
        })
        .await
    }
}

pub fn linked(
    id: &str,
    path: &str,
) -> std::result::Result<(String, crate::db::OverleafLink), ApiError> {
    let token = crate::paper::credentials::token()
        .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
    let link = ProjectsDb(&Store::open()?)
        .overleaf_link(id, path)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    Ok((token, link))
}

fn resolve_project_tex(
    owners: store::Owners,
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
    let project = crate::get(&store, id)?;
    let crate::Checkout { root, kind } =
        crate::checkout(&store, owners, &project, session_id, crate::Create::No)?;
    if session_id.is_some() && kind == crate::CheckoutKind::Clone {
        return Err(bad_request(
            "this session's worktree is no longer available — reload the file",
        ));
    }
    let full = match system::paths::canonicalize(root.join(&rel_path)) {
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

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompileLatexReq {
    path: String,
    session_id: Option<String>,
}

pub struct CompileProjectLatex;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LatexCompiled {
    ok: bool,
    pdf_path: Option<String>,
    engine: String,
    note: Option<String>,
    had_errors: bool,
    log: String,
}

impl Command for CompileProjectLatex {
    const NAME: &'static str = "latex.compile";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/latex";
    type Path = ProjectIdPath;
    type Input = CompileLatexReq;
    type Output = LatexCompiled;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: CompileLatexReq,
    ) -> std::result::Result<LatexCompiled, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let (_, root, full) =
                resolve_project_tex(owners, &id, &req.path, req.session_id.as_deref())?;
            if let Some(hint) = crate::paper::latex::missing_toolchain(&full) {
                return Err(bad_request(hint));
            }
            let result = crate::paper::latex::compile(&full)?;
            let pdf_path = match result.pdf.as_deref() {
                Some(pdf) => {
                    Some(api_rel_path(pdf.strip_prefix(&root).map_err(|_| {
                        anyhow!("compiled PDF landed outside the checkout")
                    })?))
                }
                None => None,
            };
            Ok(LatexCompiled {
                ok: pdf_path.is_some(),
                pdf_path,
                engine: result.engine,
                note: result.note,
                had_errors: result.had_errors,
                log: result.log,
            })
        })
        .await
    }
}

pub fn overleaf_upload_page(
    owners: store::Owners,
    q: &OverleafFileQ,
    id: &str,
) -> std::result::Result<String, String> {
    let built = (|| -> Result<String> {
        let (_, _, full) = resolve_project_tex(owners, id, &q.path, q.session_id.as_deref())
            .map_err(|e| anyhow!("{}", e.1))?;
        let payload = crate::paper::overleaf::collect(&full)?;
        crate::paper::overleaf::upload_form_html(&payload)
    })();
    built.map_err(|e| {
        format!(
            "<!doctype html><meta charset=\"utf-8\"><p>{}</p>",
            crate::paper::overleaf::escape(&e.to_string())
        )
    })
}
