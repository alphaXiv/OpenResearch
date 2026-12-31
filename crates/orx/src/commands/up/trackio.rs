use super::*;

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
        if cx.state.mode.remote_instance_id.is_some()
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
