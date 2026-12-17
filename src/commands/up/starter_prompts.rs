use super::*;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct PrewarmStarterPromptsReq {
    name: String,
    paper_id: Option<String>,
    path: Option<String>,
    locale: Option<String>,
    starter_agent: Option<agents::StarterAgent>,
}

pub(super) struct PrewarmStarterPrompts;

impl command::Command for PrewarmStarterPrompts {
    const NAME: &'static str = "projects.prewarmStarterPrompts";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/starter-prompts/prewarm";
    type Path = ();
    type Input = PrewarmStarterPromptsReq;
    type Output = Done;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: PrewarmStarterPromptsReq,
    ) -> std::result::Result<Done, ApiError> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(bad_request("name is required"));
        }
        let paper_id = req
            .paper_id
            .as_deref()
            .map(account::papers::parse_paper_id)
            .filter(|id| !id.is_empty());
        let path = req
            .path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        chats::text::prewarm_starter(
            name,
            paper_id,
            path,
            req.locale.unwrap_or_else(|| "en".to_string()),
            req.starter_agent,
        );
        Ok(Done { ok: true })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct StarterPromptsQuery {
    profile: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    locale: Option<String>,
}

pub(super) struct ProjectStarterPrompts;

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct StarterPrompts {
    prompts: Option<Vec<chats::text::StarterPrompt>>,
    blank: bool,
}

impl command::Command for ProjectStarterPrompts {
    const NAME: &'static str = "projects.starterPrompts";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/starter-prompts";
    type Path = ProjectIdPath;
    type Input = StarterPromptsQuery;
    type Output = StarterPrompts;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: StarterPromptsQuery,
    ) -> std::result::Result<StarterPrompts, ApiError> {
        let state = cx.state;
        let (project, experiment_count) = tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let project = ::runs::resolve::resolve_project(&store, &id)?;
            let experiment_count = store.list_experiments_by_project(&project.id)?.len();
            Ok::<_, ApiError>((project, experiment_count))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("starter task failed: {e}")))??;
        let harness = q
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|h| agents::agent(h).is_some());
        let Some(harness) = harness.filter(|_| experiment_count == 0) else {
            return Ok(StarterPrompts {
                prompts: Some(Vec::new()),
                blank: false,
            });
        };
        let locale = q.locale.as_deref().unwrap_or("en");
        let model = selected_chat_model(&state, harness, q.profile.as_deref(), q.model.as_deref())
            .await
            .map_err(bad_request)?;
        let agent = agents::StarterAgent {
            profile: q.profile,
            harness: harness.to_string(),
            model,
        };
        let (prompts, blank) = match chats::text::starter_prompts(&project, &agent, locale).await {
            chats::text::Starter::Blank => (Some(Vec::new()), true),
            chats::text::Starter::Generated(prompts) => (prompts, false),
        };
        Ok(StarterPrompts { prompts, blank })
    }
}
