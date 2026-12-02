use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/operations/{id}", get(get_operation))
}

#[derive(Deserialize)]
pub(super) struct BackgroundQuery {
    #[serde(default)]
    pub(super) background: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Operation {
    phase: &'static str,
    bytes: u64,
    total_bytes: Option<u64>,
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
    pub(super) fn phase(&self, phase: &'static str) {
        self.update(|operation| {
            operation.phase = phase;
            operation.bytes = 0;
            operation.total_bytes = None;
        });
    }

    pub(super) fn bytes(&self, bytes: u64, total: Option<u64>) {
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

pub(super) async fn run_operation<F>(
    operations: &Operations,
    background: bool,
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
    let active = Active::new();
    let task = tokio::spawn(async move {
        let _active = active;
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

async fn get_operation(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let operation = state.operations.lock().unwrap().get(&id).cloned();
    let operation = operation.ok_or_else(|| {
        ApiError(
            StatusCode::NOT_FOUND,
            "This is no longer running; OpenResearch may have restarted. Try again.".into(),
        )
    })?;
    Ok(Json(json!(operation)))
}
