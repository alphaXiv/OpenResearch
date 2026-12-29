use super::*;

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShareProjectReq {
    #[serde(default)]
    chats: Vec<String>,
    #[serde(default = "default_true")]
    logs: bool,
    #[serde(default = "default_true")]
    artifacts: bool,
    #[serde(default)]
    all_chats: bool,
    #[serde(default)]
    save: bool,
    out: Option<String>,
}

fn share_counts(manifest: &local::share::Manifest) -> Value {
    json!({
        "experiments": manifest.experiments.len(),
        "runs": manifest.runs.len(),
        "chats": manifest.chats.len(),
    })
}

pub(super) async fn share_project(
    State(state): State<Server>,
    caller: caller::Caller,
    Path(id): Path<String>,
    Json(mut req): Json<ShareProjectReq>,
) -> std::result::Result<axum::response::Response, ApiError> {
    let project = ::runs::resolve::resolve_project(&Store::open()?, &id)?;
    let admission = state.lifecycle.admit_project(&project.id)?;
    if req.save {
        let out = req
            .out
            .take()
            .unwrap_or_else(|| local::share::file_name(&project));
        let out = caller.path(&out).map_err(bad_request)?;
        return blocking_api(move || {
            let _admission = admission;
            let manifest = export_shared_project(&project, req, &out)
                .with_context(|| format!("Could not save the project to {}", out.display()))
                .map_err(refused)?;
            Ok(Json(json!({
                "project": project_json(&project),
                "path": out,
                "counts": share_counts(&manifest),
                "skipped": manifest.skipped,
            }))
            .into_response())
        })
        .await;
    }
    let (name, scratch, out, skipped) = blocking_api(move || {
        let _admission = admission;
        let scratch = system::paths::TemporaryDirectory::new("orx-share")?;
        let out = scratch.path().join("project.orx");
        let manifest = export_shared_project(&project, req, &out).map_err(refused)?;
        Ok((
            local::share::file_name(&project),
            scratch,
            out,
            manifest.skipped,
        ))
    })
    .await?;
    let file = tokio::fs::File::open(out)
        .await
        .map_err(|error| ApiError::from(anyhow!("Could not read the shared project: {error}")))?;
    let body = futures::StreamExt::map(tokio_util::io::ReaderStream::new(file), move |chunk| {
        let _keep = &scratch;
        chunk
    });
    axum::response::Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", urlencoding::encode(&name)),
        )
        .header(
            "x-orx-share",
            urlencoding::encode(&json!({ "skipped": skipped }).to_string()).into_owned(),
        )
        .body(axum::body::Body::from_stream(body))
        .map_err(|error| ApiError::from(anyhow!("share response failed: {error}")))
}

fn export_shared_project(
    project: &store::LocalProject,
    req: ShareProjectReq,
    out: &std::path::Path,
) -> Result<local::share::Manifest> {
    use local::share::{ChatSelection, ShareOptions};
    let options = ShareOptions {
        chats: if req.all_chats {
            ChatSelection::All
        } else if req.chats.is_empty() {
            ChatSelection::None
        } else {
            ChatSelection::Only(req.chats)
        },
        logs: req.logs,
        artifacts: req.artifacts,
    };
    local::share::export(&Store::open()?, project, &options, out)
}

async fn openresearch_credentials(
) -> std::result::Result<account::credentials::Credentials, ApiError> {
    account::credentials::load_credentials()
        .await?
        .ok_or_else(|| {
            ApiError(
                StatusCode::UNAUTHORIZED,
                "Sign in to OpenResearch to publish a link.".into(),
            )
        })
}

pub(super) async fn publish_project_link(
    State(state): State<Server>,
    Path(id): Path<String>,
    Query(query): Query<BackgroundQuery>,
    Json(req): Json<ShareProjectReq>,
) -> std::result::Result<Response, ApiError> {
    let creds = openresearch_credentials().await?;
    let project = ::runs::resolve::resolve_project(&Store::open()?, &id)?;
    let id = project.id.clone();
    let admission = state.lifecycle.admit_project(&id)?;
    run_operation(
        &state.lifecycle.operations,
        query.background,
        PendingSession::in_project(SessionKind::Share, &id),
        "preparing",
        move |progress| async move {
            let shared = project_json(&project);
            let (_scratch, out, manifest) = tokio::task::spawn_blocking(move || -> Result<_> {
                let _admission = admission;
                let scratch = system::paths::TemporaryDirectory::new("orx-share")?;
                let out = scratch.path().join("project.orx");
                let manifest = export_shared_project(&project, req, &out)?;
                Ok((scratch, out, manifest))
            })
            .await
            .map_err(|error| anyhow!("Preparing the project stopped unexpectedly: {error}"))??;
            progress.phase("uploading");
            let reporter = progress.clone();
            let link = account::openresearch::OpenResearch::new(&creds)
                .publish_project(&id, &manifest, &out, move |sent, total| {
                    reporter.bytes(sent, Some(total))
                })
                .await?;
            Ok(json!({
                "sharedProject": link,
                "skipped": manifest.skipped,
                "project": shared,
                "counts": share_counts(&manifest),
            }))
        },
    )
    .await
}

pub(super) struct GetProjectLink;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectLink {
    signed_in: bool,
    shared_project: Option<account::openresearch::PublishedProject>,
}

impl command::Command for GetProjectLink {
    const NAME: &'static str = "projects.link";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/publish";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectLink;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectLink, ApiError> {
        let signed_out = ProjectLink {
            signed_in: false,
            shared_project: None,
        };
        let Some(creds) = account::credentials::load_credentials().await? else {
            return Ok(signed_out);
        };
        match account::openresearch::OpenResearch::new(&creds)
            .find_published_project(&id)
            .await
        {
            Err(error)
                if error
                    .downcast_ref::<account::openresearch::Unauthorized>()
                    .is_some() =>
            {
                Ok(signed_out)
            }
            link => Ok(ProjectLink {
                signed_in: true,
                shared_project: link.unwrap_or(None),
            }),
        }
    }
}

pub(super) struct GetPublishedProject;

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct SlugPath {
    slug: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct PublishedProjectOutput {
    shared_project: account::openresearch::PublicProject,
}

impl command::Command for GetPublishedProject {
    const NAME: &'static str = "sharedProjects.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/shared-projects/{slug}";
    type Path = SlugPath;
    type Input = ();
    type Output = PublishedProjectOutput;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        SlugPath { slug }: SlugPath,
        (): (),
    ) -> std::result::Result<PublishedProjectOutput, ApiError> {
        let slug = account::openresearch::published_project_slug(&slug)
            .ok_or_else(|| not_found("project link"))?;
        let shared_project = account::openresearch::get_public_project(
            &account::credentials::openresearch_api_url().await?,
            slug,
        )
        .await
        .map_err(bad_request)?;
        Ok(PublishedProjectOutput { shared_project })
    }
}

const SHARED_PROJECT_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct ImportSharedProjectQuery {
    path: String,
    file: Option<String>,
    shared: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct BackgroundQuery {
    #[serde(default)]
    background: bool,
}

fn operation_result(generator: &mut schemars::SchemaGenerator) -> [schemars::Schema; 2] {
    let strings = generator.subschema_for::<Vec<String>>();
    let published = generator.subschema_for::<account::openresearch::PublishedProject>();
    let project = generator.subschema_for::<ProjectView>();
    [
        schemars::json_schema!({
            "type": "object",
            "properties": { "sharedProject": published, "skipped": strings },
            "required": ["sharedProject", "skipped"],
        }),
        schemars::json_schema!({
            "type": "object",
            "properties": { "project": project, "missingBranches": strings },
            "required": ["project", "missingBranches"],
        }),
    ]
}

fn nullable_operation_result(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let [published, imported] = operation_result(generator);
    schemars::json_schema!({ "anyOf": [published, imported, { "type": "null" }] })
}

pub(super) fn operation_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let [published, imported] = operation_result(generator);
    schemars::json_schema!({
        "anyOf": [
            published,
            imported,
            {
                "type": "object",
                "properties": { "operationId": { "type": "string" } },
                "required": ["operationId"],
            },
        ],
    })
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Operation {
    #[schemars(extend("enum" = ["downloading", "unpacking", "opening", "preparing", "uploading"]))]
    phase: &'static str,
    bytes: u64,
    total_bytes: Option<u64>,
    #[schemars(default, schema_with = "nullable_operation_result")]
    result: Option<Value>,
    error: Option<String>,
    #[serde(skip)]
    finished: Option<std::time::Instant>,
}

const FINISHED_OPERATION_KEPT: Duration = Duration::from_secs(5 * 60);

pub(super) type Operations = Arc<std::sync::Mutex<HashMap<String, Operation>>>;

#[derive(Clone)]
pub(super) struct Progress(Option<(Operations, String)>);

impl Progress {
    fn phase(&self, phase: &'static str) {
        self.update(|operation| {
            operation.phase = phase;
            operation.bytes = 0;
            operation.total_bytes = None;
        });
    }

    fn bytes(&self, bytes: u64, total: Option<u64>) {
        self.update(|operation| {
            operation.bytes = bytes;
            operation.total_bytes = total;
        });
    }

    fn update(&self, change: impl FnOnce(&mut Operation)) {
        if let Some((operations, id)) = &self.0 {
            if let Some(operation) = operations.lock().unwrap().get_mut(id) {
                change(operation);
            }
        }
    }
}

async fn run_operation<F>(
    operations: &Operations,
    background: bool,
    session: PendingSession,
    phase: &'static str,
    work: impl FnOnce(Progress) -> F,
) -> std::result::Result<Response, ApiError>
where
    F: std::future::Future<Output = Result<Value>> + Send + 'static,
{
    let id = uuid::Uuid::new_v4().to_string();
    let progress = Progress(background.then(|| {
        let mut running = operations.lock().unwrap();
        running.retain(|_, operation| {
            operation
                .finished
                .is_none_or(|finished| finished.elapsed() < FINISHED_OPERATION_KEPT)
        });
        let operation = Operation {
            phase,
            bytes: 0,
            total_bytes: None,
            result: None,
            error: None,
            finished: None,
        };
        running.insert(id.clone(), operation);
        (operations.clone(), id.clone())
    }));
    let work = tokio::spawn(work(progress.clone()));
    let held = Hold::session(session);
    let task = tokio::spawn(async move {
        let _held = held;
        let result = work
            .await
            .map_err(|error| anyhow!("The work stopped unexpectedly: {error}"))
            .and_then(|result| result);
        progress.update(|operation| {
            match &result {
                Ok(value) => operation.result = Some(value.clone()),
                Err(error) => operation.error = Some(format!("{error:#}")),
            }
            operation.finished = Some(std::time::Instant::now());
        });
        result
    });
    if background {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "operationId": id }))).into_response());
    }
    let result = task
        .await
        .map_err(|error| ApiError::from(anyhow!("The work stopped unexpectedly: {error}")))?
        .map_err(bad_request)?;
    Ok(Json(result).into_response())
}

pub(super) struct GetOperation;

impl command::Command for GetOperation {
    const NAME: &'static str = "operations.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/operations/{id}";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = Operation;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<Operation, ApiError> {
        let operation = cx
            .state
            .lifecycle
            .operations
            .lock()
            .unwrap()
            .get(&id)
            .cloned();
        operation.ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                "This is no longer running; OpenResearch may have restarted. Try again.".into(),
            )
        })
    }
}

pub(super) async fn import_shared_project(
    State(state): State<Server>,
    Query(query): Query<ImportSharedProjectQuery>,
    Query(BackgroundQuery { background }): Query<BackgroundQuery>,
    body: axum::body::Body,
) -> std::result::Result<Response, ApiError> {
    use futures::StreamExt;
    let admission = state.lifecycle.admit_project("__project_create__")?;
    let (file, slug, staged) = match (query.file, query.shared) {
        (Some(file), _) => (
            system::paths::expand_path(&file).map_err(bad_request)?,
            None,
            None,
        ),
        (None, Some(shared)) => {
            let slug = account::openresearch::published_project_slug(&shared)
                .ok_or_else(|| bad_request("That is not an OpenResearch project link."))?
                .to_owned();
            let download = system::paths::TemporaryDirectory::new("orx-import")?;
            (
                download.path().join("download.orx"),
                Some(slug),
                Some(download),
            )
        }
        (None, None) => {
            let upload = system::paths::TemporaryDirectory::new("orx-import")?;
            let path = upload.path().join("upload.orx");
            let mut out = tokio::fs::File::create(&path)
                .await
                .map_err(|error| ApiError::from(anyhow!("Could not stage the upload: {error}")))?;
            let mut stream = body.into_data_stream();
            let mut received: u64 = 0;
            while let Some(chunk) = stream.next().await {
                let chunk =
                    chunk.map_err(|error| bad_request(format!("Upload failed: {error}")))?;
                received += chunk.len() as u64;
                if received > SHARED_PROJECT_UPLOAD_BYTES {
                    return Err(bad_request("This project file is too large to open."));
                }
                tokio::io::AsyncWriteExt::write_all(&mut out, &chunk)
                    .await
                    .map_err(|error| {
                        ApiError::from(anyhow!("Could not stage the upload: {error}"))
                    })?;
            }
            // tokio writes in the background; the import must read the whole file.
            tokio::io::AsyncWriteExt::flush(&mut out)
                .await
                .map_err(|error| ApiError::from(anyhow!("Could not stage the upload: {error}")))?;
            drop(out);
            (path, None, Some(upload))
        }
    };
    let creation_lock = state.lifecycle.project_creation_lock.clone();
    let leases = state.lifecycle.leases.clone();
    let target = query.path;
    let phase = if slug.is_some() {
        "downloading"
    } else {
        "unpacking"
    };
    run_operation(
        &state.lifecycle.operations,
        background,
        PendingSession::new(SessionKind::Import, None),
        phase,
        move |progress| async move {
            if let Some(slug) = &slug {
                account::openresearch::download_public_project(
                    &account::credentials::openresearch_api_url().await?,
                    slug,
                    &file,
                    |received, total| progress.bytes(received, total),
                )
                .await?;
                progress.phase("unpacking");
            }
            let creation_guard = creation_lock.lock_owned().await;
            tokio::task::spawn_blocking(move || -> Result<Value> {
                let (_creation_guard, _admission, _staged) = (creation_guard, admission, staged);
                let target = system::paths::expand_path(&target)?;
                let mut on_progress = |step| match step {
                    local::share::ImportProgress::Unpacking { done, total } => {
                        progress.bytes(done, Some(total))
                    }
                    local::share::ImportProgress::Opening => progress.phase("opening"),
                };
                let imported = local::share::import(
                    &Store::open()?,
                    &leases,
                    &file,
                    &target,
                    &mut on_progress,
                )?;
                Ok(json!({
                    "project": project_json(&imported.project),
                    "missingBranches": imported.missing_branches,
                    "counts": share_counts(&imported.manifest),
                }))
            })
            .await
            .map_err(|error| anyhow!("Opening the project stopped unexpectedly: {error}"))?
        },
    )
    .await
}
