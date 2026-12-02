use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/experiments", get(list_experiments))
        .route("/api/projects/{id}/runs", get(list_project_runs))
        .route("/api/compute/backends", get(compute_backends))
        .route("/api/runs", post(create_run))
        .route("/api/runs/{id}", get(get_run))
        .route("/api/instances", get(list_instances))
        .route("/api/runs/{id}/cancel", post(cancel_run))
        .route("/api/runs/{id}/logs", get(run_logs))
        .route(
            "/api/experiments/{id}",
            axum::routing::delete(delete_experiment),
        )
        .route(
            "/api/experiments/{id}/archive",
            axum::routing::patch(set_experiment_archive),
        )
}

async fn list_experiments(Path(id): Path<String>) -> ApiResult {
    let store = Store::open()?;
    store
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    let experiments = store.list_experiments_by_project(&id)?;
    Ok(Json(json!({ "experiments": experiments })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveExperimentRequest {
    direction: String,
    archived: bool,
}

async fn set_experiment_archive(
    Path(id): Path<String>,
    Json(request): Json<ArchiveExperimentRequest>,
) -> ApiResult {
    let direction = match request.direction.as_str() {
        "ancestors" => local::experiments::ArchiveDirection::Ancestors,
        "descendants" => local::experiments::ArchiveDirection::Descendants,
        "only" => local::experiments::ArchiveDirection::Only,
        "region" => local::experiments::ArchiveDirection::Region,
        "taskRegion" => local::experiments::ArchiveDirection::TaskRegion,
        _ => {
            return Err(bad_request(
                "direction must be ancestors, descendants, only, region, or taskRegion",
            ))
        }
    };
    let mut store = Store::open()?;
    if store.get_local_experiment(&id)?.is_none() {
        return Err(not_found("experiment"));
    }
    let ids = local::experiments::set_archived(&mut store, &id, direction, request.archived)?;
    Ok(Json(json!({ "ids": ids })))
}

async fn delete_experiment(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    reject_if_moving(&state)?;
    let chat = state.chat.clone();
    let (response, chats) =
        tokio::task::spawn_blocking(move || -> std::result::Result<_, ApiError> {
            let store = Store::open()?;
            let experiment = store
                .get_local_experiment(&id)?
                .ok_or_else(|| not_found("experiment"))?;
            let _admission = state
                .project_lifecycle
                .admit(&experiment.project_id)
                .ok_or_else(|| bad_request("project deletion is in progress"))?;
            let mut chats = HashSet::new();
            for run in store.list_runs_by_experiment(&id)? {
                chats.extend(store.run_subscribers(&run.id)?);
            }
            let deleted =
                local::experiments::delete_experiment(&store, &id).map_err(bad_request)?;
            Ok((
                Json(json!({ "ok": true, "branchCommit": deleted.branch_commit })),
                chats,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("Request worker failed: {e}")))??;
    for id in chats {
        match Store::open().and_then(|store| store.get_chat_session(&id)) {
            Ok(session) => {
                chat.emit_session(session).await;
            }
            Err(error) => eprintln!(
                "orx up: could not refresh chat {id}'s sidebar card after deleting its runs: {error:#}"
            ),
        }
    }
    Ok(response)
}

async fn list_project_runs(Path(id): Path<String>) -> ApiResult {
    let store = Store::open()?;
    store
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    let runs = store
        .list_runs_by_project(&id)?
        .iter()
        .map(|run| ApiRun::new(&store, run))
        .collect::<Result<Vec<_>>>()?;
    Ok(Json(json!({ "runs": runs })))
}

async fn compute_backends() -> Json<Value> {
    Json(json!({ "backends": crate::compute::capabilities() }))
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateRunReq {
    invocation_context: Option<String>,
    #[serde(default)]
    telemetry_suppressed: bool,
    experiment_id: String,
    backend: Option<String>,
    cpus: Option<u32>,
    mem: Option<String>,
    partition: Option<String>,
    qos: Option<String>,
    nodelist: Option<String>,
    constraint: Option<String>,
    exclude: Option<String>,
    #[serde(default)]
    sbatch_args: Vec<String>,
    flavor: Option<String>,
    host: Option<String>,
    container: Option<String>,
    #[serde(default)]
    no_container: bool,
    manifest: Option<String>,
    image: Option<String>,
    timeout: Option<String>,
    org: Option<String>,
    provider: Option<String>,
    disk: Option<i64>,
    #[serde(default)]
    force: bool,
    chat_session_id: Option<String>,
    agent_origin: Option<String>,
    caller_config_dir: Option<std::path::PathBuf>,
}

impl CreateRunReq {
    fn into_run_args(self) -> crate::ExpRunArgs {
        crate::ExpRunArgs {
            estimate: false,
            invocation_context: self.invocation_context,
            telemetry_suppressed: self.telemetry_suppressed,
            exp_id: self.experiment_id,
            disk: self.disk,
            provider: self.provider,
            backend: self.backend,
            flavor: self.flavor,
            org: self.org,
            host: self.host,
            container: self.container,
            no_container: self.no_container,
            manifest: self.manifest,
            image: self.image,
            timeout: self.timeout,
            cpus: self.cpus,
            mem: self.mem,
            partition: self.partition,
            qos: self.qos,
            nodelist: self.nodelist,
            constraint: self.constraint,
            exclude: self.exclude,
            sbatch_args: self.sbatch_args,
            force: self.force,
            chat_session_id: self.chat_session_id,
            agent_origin: self.agent_origin,
            forwarded: true,
            caller_config_dir: self.caller_config_dir,
            caller_python_overrides: Default::default(),
            caller_compute_settings: None,
        }
    }
}

pub(crate) fn absolute_config_dir() -> std::path::PathBuf {
    let dir = crate::config::config_dir();
    std::path::absolute(&dir).unwrap_or(dir)
}

pub(crate) type LaunchSettings = std::collections::BTreeMap<String, Option<String>>;

pub(crate) async fn launch_settings(
    args: &crate::ExpRunArgs,
) -> Result<Option<(LaunchSettings, bool)>> {
    use crate::jobs::{kubernetes, ray, slurm};

    Ok(Some(match args.backend.as_deref().unwrap_or("local") {
        "k8s" => {
            let file = kubernetes::load_settings()?;
            let set = file.is_some();
            let file = file.unwrap_or_default();
            let settings = LaunchSettings::from([
                ("context".into(), file.context),
                ("namespace".into(), Some(file.namespace)),
            ]);
            (settings, set)
        }
        "slurm" => {
            let file = slurm::load_settings()?;
            let set = file.is_some();
            let file = file.unwrap_or_default();
            let sbatch_args: Vec<_> = file.sbatch_args.iter().chain(&args.sbatch_args).collect();
            let sbatch_args = serde_json::to_string(&sbatch_args)?;
            let settings = LaunchSettings::from([
                ("host".into(), args.host.clone().or(file.host)),
                (
                    "partition".into(),
                    args.partition.clone().or(file.partition),
                ),
                ("account".into(), file.account),
                ("remoteRoot".into(), file.remote_root),
                ("timeLimit".into(), args.timeout.clone().or(file.time_limit)),
                (
                    "cpusPerTask".into(),
                    args.cpus.or(file.cpus_per_task).map(|n| n.to_string()),
                ),
                ("mem".into(), args.mem.clone().or(file.mem)),
                ("qos".into(), args.qos.clone().or(file.qos)),
                ("sbatchArgs".into(), Some(sbatch_args)),
                (
                    "requestOneTask".into(),
                    Some((file.request_one_task != Some(false)).to_string()),
                ),
            ]);
            (settings, set)
        }
        "ray" => {
            let set = ray::load_settings()?
                .and_then(|file| file.address)
                .is_some_and(|address| !address.trim().is_empty());
            let address = Some(ray::resolve_address(None));
            (LaunchSettings::from([("address".into(), address)]), set)
        }
        "openresearch" => {
            let credentials = crate::config::load_credentials().await?;
            let set = credentials.is_some();
            let (url, token) = credentials
                .map(|credentials| {
                    let digest = format!("{:x}", Sha256::digest(credentials.token.as_bytes()));
                    (credentials.api_url, format!("sha256:{}", &digest[..12]))
                })
                .unzip();
            let settings = LaunchSettings::from([("apiUrl".into(), url), ("token".into(), token)]);
            (settings, set)
        }
        _ => return Ok(None),
    }))
}

pub(crate) async fn require_caller_settings(
    args: &crate::ExpRunArgs,
    own_dir: &std::path::Path,
) -> Result<()> {
    let Some(caller_dir) = args.caller_config_dir.as_deref() else {
        return Ok(());
    };
    let same_dir = caller_dir == own_dir
        || crate::paths::canonicalize(caller_dir)
            .ok()
            .zip(crate::paths::canonicalize(own_dir).ok())
            .is_some_and(|(a, b)| a == b);
    if same_dir {
        return Ok(());
    }
    let Some((own, _)) = launch_settings(args).await? else {
        return Ok(());
    };

    let base = own_dir.parent().unwrap_or(own_dir);
    let fix = format!(
        "Set XDG_CONFIG_HOME to {} and re-run, or restart orx up from this environment.",
        base.display()
    );
    let Some(caller) = &args.caller_compute_settings else {
        return Err(anyhow!(
            "This command uses the compute settings in {}, but orx up launches runs with \
             the settings in {}. {fix}",
            caller_dir.display(),
            own_dir.display(),
        ));
    };
    let shown = |value: &Option<String>| value.as_deref().unwrap_or("unset").to_string();
    let differences: Vec<String> = caller
        .iter()
        .filter_map(|(name, value)| {
            let theirs = own.get(name).filter(|theirs| *theirs != value)?;
            Some(format!("{name} {} vs {}", shown(value), shown(theirs)))
        })
        .collect();
    if differences.is_empty() {
        return Ok(());
    }
    Err(anyhow!(
        "This command's {} settings in {} differ from those orx up launches runs with, in {}: \
         {}. {fix}",
        args.backend.as_deref().unwrap_or("local"),
        caller_dir.display(),
        own_dir.display(),
        differences.join("; "),
    ))
}

async fn create_run(Json(req): Json<CreateRunReq>) -> ApiResult {
    let store = Store::open()?;
    store
        .get_local_experiment(&req.experiment_id)?
        .ok_or_else(|| not_found("experiment"))?;
    let run = api_v2::launch(req.into_run_args())
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "run": ApiRun::new(&store, &run)? })))
}

async fn get_run(Path(id): Path<String>) -> ApiResult {
    let store = Store::open()?;
    let run = store.get_run(&id)?.ok_or_else(|| not_found("run"))?;
    if is_terminal(&run.status) {
        crate::compute::remove_hf_staging(&run).map_err(bad_request)?;
    }
    Ok(Json(json!({ "run": ApiRun::new(&store, &run)? })))
}

const INSTANCES_LIMIT: usize = 500;

async fn list_instances() -> ApiResult {
    let store = Store::open()?;
    let names: HashMap<String, String> = store
        .list_local_projects()?
        .into_iter()
        .map(|p| (p.id, p.name))
        .collect();
    let mut instances: Vec<Value> = Vec::new();
    for run in store.list_runs(INSTANCES_LIMIT)? {
        let mut value = serde_json::to_value(ApiRun::new(&store, &run)?)
            .map_err(|e| anyhow!("serialize run {}: {e}", run.id))?;
        if let (Some(obj), Some(name)) = (value.as_object_mut(), names.get(&run.project_id)) {
            obj.insert("projectName".into(), json!(name));
        }
        instances.push(value);
    }
    Ok(Json(json!({ "instances": instances })))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelRunReq {
    chat_session_id: Option<String>,
    reason: Option<String>,
}

async fn cancel_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Option<Json<CancelRunReq>>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let run = local::local_run(&store, &id)?.ok_or_else(|| not_found("run"))?;
    if is_terminal(&run.status) {
        return Ok(Json(json!({ "ok": true, "alreadyTerminal": true })));
    }
    let (reason, stop) = match req {
        Some(Json(req)) => crate::commands::exp::exp_cancel_stop(
            req.chat_session_id.as_deref(),
            req.reason.as_deref(),
        )
        .map_err(bad_request)?,
        None => (
            "Cancel requested through orx up (dashboard or an older orx CLI).".into(),
            crate::store::StopContext::by(crate::store::StopBy::User),
        ),
    };
    api_v2::cancel_run(&run, &reason, Some(&stop)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct LogsQuery {
    cursor: Option<u64>,
    generation: Option<String>,
}

async fn run_logs(Path(id): Path<String>, Query(q): Query<LogsQuery>) -> ApiResult {
    let store = Store::open()?;
    let run = store.get_run(&id)?.ok_or_else(|| not_found("run"))?;
    let complete = is_terminal(&run.status) && !store.log_collection_pending(&id)?;
    let snapshot = crate::jobs::ssh::service::logs::read(
        &run.id,
        q.cursor.unwrap_or(0),
        256 * 1024,
        q.generation.as_deref(),
    )?;
    let next = snapshot.offset + snapshot.bytes.len() as u64;
    Ok(Json(json!({
        "generation": snapshot.generation,
        "offset": snapshot.offset,
        "dataBase64": base64::engine::general_purpose::STANDARD.encode(&snapshot.bytes),
        "nextCursor": next,
        "eof": complete && next >= snapshot.size,
    })))
}
