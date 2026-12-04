use diesel::prelude::*;
use serde_json::Value;

use super::schema::{
    chat_messages, chat_sessions, chat_turns, local_experiments, local_projects, runs,
};
use super::{StoredChatMessage, StoredChatSession, StoredChatTurn, StoredRun};
use crate::error::{Context, Result};
use crate::local::model::{LocalExperiment, LocalProject};

pub(crate) fn jsonb(text: &str) -> Result<Value> {
    serde_json::from_str(text).context("internal: the store was handed malformed JSON")
}

pub(crate) fn jsonb_opt(text: Option<&str>) -> Result<Option<Value>> {
    text.map(jsonb).transpose()
}

pub(crate) fn json_text(value: Option<Value>) -> Option<String> {
    value.map(|value| value.to_string())
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = runs, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct RunRow {
    id: String,
    experiment_id: String,
    project_id: String,
    status: String,
    backend_json: Value,
    command: String,
    created_at: i64,
    updated_at: i64,
    ended_at: Option<i64>,
    exit_code: Option<i64>,
    commit_sha: Option<String>,
    result_markdown: Option<String>,
    cancel_requested: bool,
    chat_session_id: Option<String>,
    cancel_reason: Option<String>,
}

impl From<RunRow> for StoredRun {
    fn from(row: RunRow) -> Self {
        Self {
            id: row.id,
            experiment_id: row.experiment_id,
            project_id: row.project_id,
            status: row.status,
            backend_json: row.backend_json.to_string(),
            command: row.command,
            created_at: row.created_at,
            updated_at: row.updated_at,
            ended_at: row.ended_at,
            exit_code: row.exit_code,
            commit_sha: row.commit_sha,
            result_markdown: row.result_markdown,
            cancel_requested: row.cancel_requested,
            cancel_reason: row.cancel_reason,
            chat_session_id: row.chat_session_id,
        }
    }
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = local_projects, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct ProjectRow {
    id: String,
    name: String,
    slug: String,
    github_owner: String,
    github_repo: String,
    github_sync_enabled: bool,
    baseline_branch: String,
    repo_path: String,
    run_command: Option<String>,
    paper_id: Option<String>,
    icon_json: Option<Value>,
    proposal_id: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl From<ProjectRow> for LocalProject {
    fn from(row: ProjectRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            slug: row.slug,
            github_owner: row.github_owner,
            github_repo: row.github_repo,
            github_sync_enabled: row.github_sync_enabled,
            baseline_branch: row.baseline_branch,
            repo_path: row.repo_path,
            run_command: row.run_command,
            paper_id: row.paper_id,
            icon: row.icon_json,
            proposal: row.proposal_id,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Insertable)]
#[diesel(table_name = local_projects)]
pub(crate) struct NewProject<'a> {
    id: &'a str,
    name: &'a str,
    slug: &'a str,
    github_owner: &'a str,
    github_repo: &'a str,
    github_sync_enabled: bool,
    baseline_branch: &'a str,
    repo_path: &'a str,
    run_command: Option<&'a str>,
    paper_id: Option<&'a str>,
    icon_json: Option<&'a Value>,
    proposal_id: Option<&'a str>,
    created_at: i64,
    updated_at: i64,
}

impl<'a> From<&'a LocalProject> for NewProject<'a> {
    fn from(project: &'a LocalProject) -> Self {
        Self {
            id: &project.id,
            name: &project.name,
            slug: &project.slug,
            github_owner: &project.github_owner,
            github_repo: &project.github_repo,
            github_sync_enabled: project.github_sync_enabled,
            baseline_branch: &project.baseline_branch,
            repo_path: &project.repo_path,
            run_command: project.run_command.as_deref(),
            paper_id: project.paper_id.as_deref(),
            icon_json: project.icon.as_ref(),
            proposal_id: project.proposal.as_deref(),
            created_at: project.created_at,
            updated_at: project.updated_at,
        }
    }
}

#[derive(Queryable, QueryableByName, Selectable, Insertable)]
#[diesel(table_name = local_experiments, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct ExperimentRow {
    id: String,
    project_id: String,
    parent_experiment_id: Option<String>,
    slug: String,
    branch_name: String,
    title: Option<String>,
    description: Option<String>,
    run_command: String,
    agent_status: String,
    created_at: i64,
    updated_at: i64,
    chat_session_id: Option<String>,
    archived: bool,
}

impl From<ExperimentRow> for LocalExperiment {
    fn from(row: ExperimentRow) -> Self {
        Self {
            id: row.id,
            project_id: row.project_id,
            parent_experiment_id: row.parent_experiment_id,
            slug: row.slug,
            branch_name: row.branch_name,
            title: row.title,
            description: row.description,
            run_command: row.run_command,
            agent_status: row.agent_status,
            created_at: row.created_at,
            updated_at: row.updated_at,
            chat_session_id: row.chat_session_id,
            archived: row.archived,
        }
    }
}

impl From<&LocalExperiment> for ExperimentRow {
    fn from(experiment: &LocalExperiment) -> Self {
        Self {
            id: experiment.id.clone(),
            project_id: experiment.project_id.clone(),
            parent_experiment_id: experiment.parent_experiment_id.clone(),
            slug: experiment.slug.clone(),
            branch_name: experiment.branch_name.clone(),
            title: experiment.title.clone(),
            description: experiment.description.clone(),
            run_command: experiment.run_command.clone(),
            agent_status: experiment.agent_status.clone(),
            created_at: experiment.created_at,
            updated_at: experiment.updated_at,
            chat_session_id: experiment.chat_session_id.clone(),
            archived: experiment.archived,
        }
    }
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = chat_sessions, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct ChatSessionRow {
    id: String,
    project_id: String,
    harness: String,
    native_session_id: Option<String>,
    native_fork_at: Option<String>,
    title: Option<String>,
    title_source: Option<String>,
    model: Option<String>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    plan_mode: bool,
    plan_reset_pending: bool,
    reasoning_level: Option<String>,
    profile_id: Option<String>,
    archived: bool,
    context_usage_json: Option<Value>,
    bootstrap_context: Option<String>,
    goal: Option<String>,
    active_leaf_id: Option<String>,
    side_parent_session_id: Option<String>,
    side_parent_leaf_id: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl From<ChatSessionRow> for StoredChatSession {
    fn from(row: ChatSessionRow) -> Self {
        Self {
            profile_id: row.profile_id,
            id: row.id,
            project_id: row.project_id,
            harness: row.harness,
            native_session_id: row.native_session_id,
            native_fork_at: row.native_fork_at,
            title: row.title,
            title_source: row.title_source,
            model: row.model,
            service_tier: row.service_tier,
            permission_mode: row.permission_mode,
            plan_mode: row.plan_mode,
            plan_reset_pending: row.plan_reset_pending,
            reasoning_level: row.reasoning_level,
            archived: row.archived,
            context_usage_json: json_text(row.context_usage_json),
            bootstrap_context: row.bootstrap_context,
            goal: row.goal,
            active_leaf_id: row.active_leaf_id,
            side_parent_session_id: row.side_parent_session_id,
            side_parent_leaf_id: row.side_parent_leaf_id,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = chat_turns, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct ChatTurnRow {
    id: String,
    session_id: String,
    user_message_id: Option<String>,
    assistant_message_id: String,
    client_turn_id: String,
    request_hash: String,
    prepared_input: String,
    flag_input: Option<String>,
    settings_json: Value,
    state: String,
    delivery_state: String,
    attempt_count: i64,
    next_retry_at: Option<i64>,
    error_kind: Option<String>,
    error_message: Option<String>,
    recovery_action: Option<String>,
    recovered_by_turn_id: Option<String>,
    created_at: i64,
    updated_at: i64,
}

impl From<ChatTurnRow> for StoredChatTurn {
    fn from(row: ChatTurnRow) -> Self {
        Self {
            id: row.id,
            session_id: row.session_id,
            user_message_id: row.user_message_id,
            assistant_message_id: row.assistant_message_id,
            client_turn_id: row.client_turn_id,
            request_hash: row.request_hash,
            prepared_input: row.prepared_input,
            flag_input: row.flag_input,
            settings_json: row.settings_json.to_string(),
            state: row.state,
            delivery_state: row.delivery_state,
            attempt_count: row.attempt_count,
            next_retry_at: row.next_retry_at,
            error_kind: row.error_kind,
            error_message: row.error_message,
            recovery_action: row.recovery_action,
            recovered_by_turn_id: row.recovered_by_turn_id,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = chat_messages, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct ChatMessageRow {
    id: String,
    session_id: String,
    role: String,
    parts_json: Value,
    created_at: i64,
    completed_at: Option<i64>,
    parent_id: Option<String>,
    base_native_session_id: Option<String>,
    result_native_session_id: Option<String>,
    result_native_message_id: Option<String>,
    native_harness: Option<String>,
}

impl From<ChatMessageRow> for StoredChatMessage {
    fn from(row: ChatMessageRow) -> Self {
        Self {
            id: row.id,
            session_id: row.session_id,
            role: row.role,
            parts_json: row.parts_json.to_string(),
            created_at: row.created_at,
            completed_at: row.completed_at,
            parent_id: row.parent_id,
            base_native_session_id: row.base_native_session_id,
            result_native_session_id: row.result_native_session_id,
            result_native_message_id: row.result_native_message_id,
            native_harness: row.native_harness,
        }
    }
}
