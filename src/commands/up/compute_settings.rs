use super::command::{Agent, Command, Cx};
use super::*;
pub(super) use compute::commands::mask_token;
use compute::commands::{ProjectCompute, ProjectRef};
use schemars::JsonSchema;

type Answer<T> = std::result::Result<T, ApiError>;

macro_rules! command {
    ($name:ident, $key:literal, $method:ident, $path:literal, $agent:expr, $params:ty, $input:ty, $output:ty, |$cx:pat_param, $p:pat_param, $i:pat_param| $body:expr) => {
        pub(crate) struct $name;

        impl Command for $name {
            const NAME: &'static str = $key;
            const METHOD: Option<Method> = Some(Method::$method);
            const PATH: &'static str = $path;
            const AGENT: Agent = $agent;
            type Path = $params;
            type Input = $input;
            type Output = $output;
            type Error = ApiError;
            type Cx = super::command::Cx;

            async fn handle($cx: Cx, $p: $params, $i: $input) -> Answer<$output> {
                $body
            }
        }
    };
}

pub(super) async fn record_ssh_host_test(test: &SshHostTest) {
    let record = test.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || Store::open()?.save_host_test(&record))
        .await
        .map_err(|e| anyhow!("ssh task failed: {e}"))
        .and_then(|r| r)
    {
        eprintln!("orx up: could not record ssh test for {}: {e}", test.host);
    }
}

pub(crate) struct TrackioProjectRuns;
pub(crate) struct TrackioRunMetrics;
pub(crate) struct TrackioMetrics;
pub(crate) struct TrackioPreflight;

impl command::Command for TrackioProjectRuns {
    const NAME: &'static str = "trackio.projectRuns";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/trackio/projects/{id}/runs";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = crate::local::trackio::ProjectRuns;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<crate::local::trackio::ProjectRuns, ApiError> {
        let project = {
            let store = Store::open()?;
            let project = ::runs::resolve::resolve_project(&store, &id)?;
            crate::local::trackio::project_for(&store, project)?
        };
        let mut runs = crate::local::trackio::project_runs(&cx.state.trackio, project)
            .await
            .map_err(|error| ApiError(StatusCode::BAD_GATEWAY, error))?;
        if cx.state.remote_instance_id.is_some()
            && runs
                .dashboard_url
                .as_deref()
                .is_some_and(crate::local::trackio::is_local_only)
        {
            runs.dashboard_url = None;
        }
        Ok(runs)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct TrackioRunPath {
    id: String,
    run: String,
}

impl command::Command for TrackioRunMetrics {
    const NAME: &'static str = "trackio.runMetrics";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/trackio/projects/{id}/runs/{run}/metrics";
    type Path = TrackioRunPath;
    type Input = ();
    type Output = crate::local::trackio::RunMetrics;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        TrackioRunPath { id, run }: TrackioRunPath,
        (): (),
    ) -> std::result::Result<crate::local::trackio::RunMetrics, ApiError> {
        let project = {
            let store = Store::open()?;
            let project = ::runs::resolve::resolve_project(&store, &id)?;
            crate::local::trackio::project_for(&store, project)?
        };
        Ok(crate::local::trackio::run_metrics(&cx.state.trackio, &project, run, &[], 48).await)
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct MetricsRequest {
    pub(crate) runs: Vec<String>,
    pub(crate) metrics: Vec<String>,
    pub(crate) points: usize,
}

impl command::Command for TrackioMetrics {
    const NAME: &'static str = "trackio.metrics";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/trackio/metrics";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = MetricsRequest;
    type Output = crate::commands::metrics::Answer;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        request: MetricsRequest,
    ) -> std::result::Result<crate::commands::metrics::Answer, ApiError> {
        let state = cx.state;
        let MetricsRequest {
            runs: ids,
            metrics,
            points,
        } = request;
        let trackers = blocking_api(move || {
            let store = Store::open()?;
            let mut trackers = Vec::new();
            for id in &ids {
                let run = ::runs::resolve::resolve_run(&store, id)?;
                let project = ::runs::resolve::resolve_project(&store, &run.project_id)?;
                trackers.push((run.id, crate::local::trackio::project_for(&store, project)?));
            }
            Ok(trackers)
        })
        .await?;
        let mut runs = Vec::new();
        for (run, tracker) in trackers {
            let report =
                crate::local::trackio::run_metrics(&state.trackio, &tracker, run, &metrics, points)
                    .await;
            runs.push(crate::commands::metrics::RunReport {
                report,
                target: tracker.target,
            });
        }
        Ok(crate::commands::metrics::Answer { runs })
    }
}

impl command::Command for TrackioPreflight {
    const NAME: &'static str = "trackio.preflight";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/trackio/preflight";
    type Path = ();
    type Input = ();
    type Output = crate::local::trackio::Preflight;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<crate::local::trackio::Preflight, ApiError> {
        crate::local::trackio::check().await.map_err(bad_request)
    }
}

fn requested_project(
    caller: &caller::Caller,
    id: Option<&str>,
) -> std::result::Result<Option<(Store, store::LocalProject)>, ApiError> {
    let Some(id) = id else {
        return Ok(None);
    };
    let store = Store::open()?;
    let project = if id == crate::local::resolve::CURRENT_PROJECT {
        crate::local::resolve::current_project(&store, caller)?
    } else {
        Some(::runs::resolve::resolve_project(&store, id)?)
    };
    Ok(project.map(|project| (store, project)))
}

fn project_compute(store: &Store, project: &store::LocalProject) -> Result<ProjectCompute> {
    let own = store.project_settings(&project.id)?;
    Ok(ProjectCompute {
        project_default: own.compute,
        project_slurm: own.slurm,
        project_k8s_namespace: own.k8s_namespace,
        project: ProjectRef {
            id: project.id.clone(),
            name: project.name.clone(),
        },
    })
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum OpenResearchSettings {
    SignedOut(SignedOut),
    SignedIn(SignedIn),
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedOut {
    #[schemars(schema_with = "system::schema::always_false")]
    logged_in: bool,
    api_url: Option<String>,
    orgs: Vec<String>,
    organizations: Option<Vec<account::openresearch::Org>>,
    ssh_key_status: &'static str,
    error: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedIn {
    #[schemars(schema_with = "system::schema::always_true")]
    logged_in: bool,
    api_url: String,
    orgs: Vec<String>,
    organizations: Option<Vec<account::openresearch::Org>>,
    ssh_key_status: &'static str,
    ssh_key_path: Option<String>,
    ssh_key_to_add: Option<KeyToAdd>,
    error: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct KeyToAdd {
    path: &'static str,
    fingerprint: Option<String>,
}

command!(
    GetOpenResearchSettings,
    "settings.openresearch",
    GET,
    "/api/settings/openresearch",
    Agent::CLI,
    (),
    (),
    OpenResearchSettings,
    |_, (), ()| openresearch_settings().await
);

command!(
    AddOpenResearchSshKey,
    "settings.addOpenresearchSshKey",
    POST,
    "/api/settings/openresearch/ssh-key",
    Agent::NO,
    (),
    (),
    OkReply,
    |_, (), ()| {
        let creds = account::credentials::load_credentials()
            .await?
            .ok_or_else(|| bad_request("Sign in to OpenResearch first."))?;
        crate::commands::ssh_key::ensure_default_registered(&creds).await?;
        Ok(OK)
    }
);

async fn openresearch_settings() -> Answer<OpenResearchSettings> {
    let Some(creds) = account::credentials::load_credentials().await? else {
        return Ok(OpenResearchSettings::SignedOut(SignedOut {
            logged_in: false,
            api_url: None,
            orgs: Vec::new(),
            organizations: None,
            ssh_key_status: "unknown",
            error: None,
        }));
    };
    let mut error: Option<String> = None;
    let orgs = match account::openresearch::list_orgs(&creds).await {
        Ok(o) => Some(o.orgs),
        Err(e) => {
            error = Some(e.to_string());
            None
        }
    };
    use compute::ssh_identity::{preferred_local, tilde, KeyStatus};
    let mut ssh_key_path: Option<String> = None;
    let mut note_key = |local: &[compute::ssh_identity::LocalKey]| {
        ssh_key_path = preferred_local(local)
            .and_then(|k| k.path.as_deref())
            .map(tilde);
    };
    let ssh_key_status = match compute::ssh_identity::check(&creds).await {
        KeyStatus::Matched { .. } => "matched",
        KeyStatus::NoLocalMatch { local, .. } => {
            note_key(&local);
            "no_local_match"
        }
        KeyStatus::NoneRegistered { local } => {
            note_key(&local);
            "none_registered"
        }
        KeyStatus::Unknown { reason } => {
            error.get_or_insert(reason);
            "unknown"
        }
    };
    let ssh_key_to_add = match ssh_key_status {
        "no_local_match" | "none_registered" => Some(KeyToAdd {
            path: crate::commands::ssh_key::DEFAULT_KEY,
            fingerprint: crate::commands::ssh_key::default_key_fingerprint().await,
        }),
        _ => None,
    };
    let org_names = orgs
        .as_ref()
        .map(|orgs| orgs.iter().map(|org| org.name.clone()).collect::<Vec<_>>())
        .unwrap_or_default();
    Ok(OpenResearchSettings::SignedIn(SignedIn {
        logged_in: true,
        api_url: creds.api_url,
        orgs: org_names,
        organizations: orgs,
        ssh_key_status,
        ssh_key_path,
        ssh_key_to_add,
        error,
    }))
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(crate) enum OpenResearchAccount {
    #[serde(rename_all = "camelCase")]
    Session {
        logged_in: bool,
        #[schemars(schema_with = "system::schema::nullable::<String>")]
        api_url: Option<String>,
        #[schemars(schema_with = "system::schema::nullable::<account::openresearch::CurrentUser>")]
        user: Option<account::openresearch::CurrentUser>,
    },
    Failure {
        failure: AccountFailure,
    },
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountFailure {
    kind: AccountFailureKind,
    api_url: String,
    status: Option<u16>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AccountFailureKind {
    Offline,
    Server,
}

pub(crate) async fn openresearch_account() -> std::result::Result<OpenResearchAccount, ApiError> {
    let signed_out = OpenResearchAccount::Session {
        logged_in: false,
        api_url: None,
        user: None,
    };
    let Some(creds) = account::credentials::load_credentials().await? else {
        return Ok(signed_out);
    };
    match account::openresearch::current_user(&creds).await {
        Ok(response) => Ok(OpenResearchAccount::Session {
            logged_in: true,
            api_url: Some(creds.api_url),
            user: Some(response.user),
        }),
        Err(error) if error.is::<account::openresearch::Unauthorized>() => Ok(signed_out),
        Err(error) => {
            let kind = if error.is::<account::openresearch::ApiTransportError>() {
                AccountFailureKind::Offline
            } else {
                AccountFailureKind::Server
            };
            let status = error
                .downcast_ref::<account::openresearch::ApiResponseError>()
                .map(|e| e.0);
            Ok(OpenResearchAccount::Failure {
                failure: AccountFailure {
                    kind,
                    api_url: creds.api_url,
                    status,
                },
            })
        }
    }
}

pub(crate) struct GetOpenResearchAccount;

impl command::Command for GetOpenResearchAccount {
    const NAME: &'static str = "account.openresearch";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/account/openresearch";
    type Path = ();
    type Input = ();
    type Output = OpenResearchAccount;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<OpenResearchAccount, ApiError> {
        openresearch_account().await
    }
}

pub(crate) async fn openresearch_logout() -> std::result::Result<Acknowledged, ApiError> {
    account::credentials::clear_credentials().await?;
    account::alphaxiv::sign_out().await?;
    Ok(Acknowledged { ok: true })
}

pub(crate) struct LogoutOpenResearch;

impl command::Command for LogoutOpenResearch {
    const NAME: &'static str = "account.openresearch.logout";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/openresearch/logout";
    type Path = ();
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Acknowledged, ApiError> {
        openresearch_logout().await
    }
}

pub(super) fn requested_project_compute(
    caller: &caller::Caller,
    id: Option<&str>,
) -> std::result::Result<Option<ProjectCompute>, ApiError> {
    let Some((store, project)) = requested_project(caller, id)? else {
        return Ok(None);
    };
    Ok(Some(project_compute(&store, &project)?))
}

pub(super) fn set_project_compute(
    caller: &caller::Caller,
    id: Option<&str>,
    target: Option<store::ComputeDefault>,
) -> std::result::Result<Option<ProjectCompute>, ApiError> {
    let Some((store, project)) = requested_project(caller, id)? else {
        return Ok(None);
    };
    store.update_project_settings(&project.id, |settings| settings.compute = target)?;
    Ok(Some(project_compute(&store, &project)?))
}

pub(super) async fn openresearch_settings_value() -> Answer<Value> {
    openresearch_settings()
        .await
        .and_then(|output| serde_json::to_value(output).map_err(|e| ApiError::from(anyhow!(e))))
}

pub(super) fn live_runs(backend: &str) -> Result<Vec<compute::commands::gpus::LiveRun>> {
    let store = Store::open()?;
    let mut runs = Vec::new();
    for run in store.list_active_runs()? {
        let launch = store
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch)
            .filter(|launch| launch.kind == backend);
        let Some(launch) = launch else {
            continue;
        };
        runs.push(compute::commands::gpus::LiveRun {
            handle: compute::handle::handle_of(&run),
            id: run.id,
            flavor: launch.options["flavor"].as_str().map(str::to_owned),
        });
    }
    Ok(runs)
}
