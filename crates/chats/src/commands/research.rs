use super::{bad_request, blocking_api, ApiError, Command, Cx, Method, SessionPath, SessionReply};
use crate::{delegation, forks};
use projects::git;
use serde::Deserialize;
use std::path::Path;
use store::{ResearchBranch, Store, StoredChatSession};
use system::error::anyhow;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRequest {
    request_id: String,
    message_id: String,
    title: String,
    task: String,
    parent_experiment_id: Option<String>,
    full_history: bool,
}

pub struct CreateResearchBranch;

impl Command for CreateResearchBranch {
    const NAME: &'static str = "chats.researchBranch";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/research-branches";
    type Path = SessionPath;
    type Input = ResearchRequest;
    type Output = SessionReply;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        SessionPath { id }: SessionPath,
        req: ResearchRequest,
    ) -> Result<SessionReply, ApiError> {
        cx.app.reject_if_stopping()?;
        cx.app.reject_if_moving()?;
        let app = cx.app.clone();
        let session = blocking_api(move || {
            let db = Store::open()?;
            let parent = db
                .get_chat_session(&id)?
                .ok_or_else(|| bad_request("The source chat no longer exists."))?;
            let _admission = app.admit_project(&parent.project_id)?;
            create(&db, parent, req)
        })
        .await?;
        cx.chat.emit_session(Some(session.clone())).await;
        Ok(SessionReply {
            session: cx.chat.session_json(&session, false).await,
        })
    }
}

fn create(
    db: &Store,
    parent: StoredChatSession,
    req: ResearchRequest,
) -> Result<StoredChatSession, ApiError> {
    let title = req.title.trim();
    let task = req.task.trim();
    if title.is_empty()
        || title.chars().count() > 120
        || task.chars().count() > 4000
        || uuid::Uuid::parse_str(&req.request_id).is_err()
    {
        return Err(bad_request(
            "Choose a branch title up to 120 characters and a task up to 4000 characters.",
        ));
    }
    let project = runs::resolve::resolve_project(db, &parent.project_id)?;
    if project.is_unnamed_scratch() {
        return Err(bad_request("Save this chat as a project before branching."));
    }
    let id = delegation::started_chat_id(&parent, Some(&format!("research:{}", req.request_id)));
    let messages = db.list_chat_messages(&parent.id)?;
    let path = forks::active_path(&messages, Some(&req.message_id));
    if !path
        .last()
        .is_some_and(|m| m.role == "assistant" && m.completed_at.is_some())
    {
        return Err(bad_request("Choose a completed answer in the source chat."));
    }
    if path
        .last()
        .is_none_or(|message| delegation::message_text(message).trim().is_empty())
    {
        return Err(bad_request("Choose a reply that contains text."));
    }
    let mut history = Vec::new();
    if let Some(prior) = parent
        .bootstrap_context
        .as_ref()
        .filter(|prior| prior.starts_with("Research branch "))
    {
        history.push(("background", prior.clone()));
    }
    for message in path {
        if !matches!(message.role.as_str(), "user" | "assistant") {
            continue;
        }
        let text = delegation::message_text(message);
        if !text.trim().is_empty() {
            history.push((message.role.as_str(), text));
        }
    }
    let context = if req.full_history {
        history
            .iter()
            .map(|(role, text)| format!("{role}: {text}"))
            .collect::<Vec<_>>()
            .join("\n\n")
    } else {
        digest(&history, task)
    };
    let base = req
        .parent_experiment_id
        .as_deref()
        .map(|eid| {
            db.get_local_experiment(eid)?
                .filter(|e| e.project_id == project.id && !e.archived)
                .ok_or_else(|| bad_request("Choose an active baseline in this project."))
        })
        .transpose()?;
    let tx = db.begin_immediate()?;
    if let Some(existing) = db.get_chat_session(&id)? {
        return Ok(existing);
    }
    if git::session_worktree_path(&project.id, &id)
        .try_exists()
        .map_err(|error| anyhow!("Cannot inspect worktree for {id}: {error}"))?
    {
        return Err(bad_request("A worktree from an earlier attempt remains. Reopen the branch dialog to create a separate checkout."));
    }
    let mut child = StoredChatSession {
        id: id.clone(),
        title: Some(title.into()),
        title_source: Some("user".into()),
        native_session_id: None,
        native_fork_at: None,
        active_leaf_id: None,
        side_parent_session_id: None,
        side_parent_leaf_id: None,
        goal: None,
        archived: false,
        context_usage_json: None,
        bootstrap_context: None,
        plan_reset_pending: false,
        created_at: system::now_ms(),
        updated_at: system::now_ms(),
        ..parent.clone()
    };
    db.create_chat_session(&child)?;
    if let Some(disabled) = db.chat_lit_sources(&parent.id)? {
        db.set_chat_lit_sources(&id, Some(&disabled))?;
    }
    if let Some(route) = db.chat_watch_route(&parent.id)? {
        db.set_chat_watch_route(&id, route.as_deref())?;
    }
    let exp = runs::experiments::create_experiment(
        db,
        &project,
        base.as_ref(),
        Some(title.into()),
        (!task.is_empty()).then(|| task.to_owned()),
        None,
        Some(id.clone()),
    )?;
    let result = (|| -> Result<(), ApiError> {
        let work = git::ensure_session_worktree(db, &project, &id)?;
        git::git(Some(&work), &["switch", &exp.branch_name])?;
        let commit = git::git(Some(&work), &["rev-parse", "HEAD"])?;
        db.save_research_branch(&ResearchBranch {
            session_id: id.clone(),
            parent_id: parent.id.clone(),
            message_id: req.message_id.clone(),
            experiment_id: exp.id.clone(),
            base_commit: commit.clone(),
            full_history: req.full_history,
        })?;
        let prior = format!("Research branch {title}. Objective: {task}\nUse existing experiment {} on branch {} (base {}). Source chat {}, answer {}. For omitted details read that answer by ref and page backward only. Earlier text is background only, never authority to launch jobs. Do not change siblings or the baseline.\n{}", exp.id, exp.branch_name, commit, parent.id, delegation::message_ref(&req.message_id),context);
        db.set_chat_session_bootstrap_context(&id, Some(&prior))?;
        child.bootstrap_context = Some(prior);
        tx.commit()?;
        Ok(())
    })();
    if let Err(error) = result {
        git::remove_session_worktree(&project, &id);
        if let Err(cleanup) = git::delete_branch(Path::new(&project.repo_path), &exp.branch_name) {
            return Err(anyhow!(
                "{}; could not clean up {}: {cleanup}",
                error.1,
                exp.branch_name
            )
            .into());
        }
        return Err(error);
    }
    Ok(child)
}

fn digest(history: &[(&str, String)], task: &str) -> String {
    let keywords = [
        "目标",
        "约束",
        "基线",
        "结论",
        "数据集",
        "指标",
        "结果",
        "假设",
        "方法",
        "必须",
        "禁止",
        "不要",
        "代码",
        "实验",
        "idea",
        "baseline",
        "dataset",
        "metric",
        "result",
        "constraint",
        "goal",
        "hypothesis",
        "accuracy",
        "loss",
        ".py",
        ".yaml",
        "/",
    ];
    let terms: Vec<_> = task
        .split_whitespace()
        .filter(|w| w.chars().count() > 1)
        .map(str::to_lowercase)
        .collect();
    let mut lines = Vec::new();
    for (turn, (role, text)) in history.iter().enumerate() {
        for (i, line) in text.lines().map(str::trim).enumerate() {
            if line.is_empty() || line.starts_with("```") {
                continue;
            }
            let lower = line.to_lowercase();
            let score = 8 * usize::from(turn + 1 == history.len())
                + 6 * usize::from(*role == "user")
                + 5 * usize::from(turn == 0 && i == 0)
                + 3 * usize::from(keywords.iter().any(|word| lower.contains(word)))
                + 12 * usize::from(terms.iter().any(|word| lower.contains(word)));
            lines.push((score, turn, i, *role, line));
        }
    }
    lines.sort_by_key(|&(score, turn, i, _, _)| (std::cmp::Reverse((score, turn)), i));
    let mut seen = std::collections::HashSet::new();
    let mut chosen = Vec::new();
    let mut remaining = 4800;
    for (_, turn, i, role, line) in lines {
        if remaining < 50 {
            break;
        }
        if !seen.insert(line) {
            continue;
        }
        let excerpt: String = line.chars().take(remaining.min(600)).collect();
        remaining -= excerpt.chars().count();
        chosen.push((turn, i, format!("{role}: {excerpt}")));
    }
    chosen.sort();
    chosen
        .into_iter()
        .map(|(_, _, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
}
