use super::schema;
use compute::StoredRun;
use diesel::prelude::*;
use store::LocalExperiment;

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = schema::runs, check_for_backend(diesel::sqlite::Sqlite))]
pub(super) struct RunRow {
    id: String,
    experiment_id: String,
    project_id: String,
    status: String,
    backend_json: serde_json::Value,
    command: String,
    created_at: i64,
    updated_at: i64,
    ended_at: Option<i64>,
    exit_code: Option<i64>,
    commit_sha: Option<String>,
    result_markdown: Option<String>,
    cancel_requested: bool,
    cancel_reason: Option<String>,
    chat_session_id: Option<String>,
}

impl From<RunRow> for StoredRun {
    fn from(row: RunRow) -> Self {
        let RunRow {
            id,
            experiment_id,
            project_id,
            status,
            backend_json,
            command,
            created_at,
            updated_at,
            ended_at,
            exit_code,
            commit_sha,
            result_markdown,
            cancel_requested,
            cancel_reason,
            chat_session_id,
        } = row;
        Self {
            id,
            experiment_id,
            project_id,
            status,
            backend_json,
            command,
            created_at,
            updated_at,
            ended_at,
            exit_code,
            commit_sha,
            result_markdown,
            cancel_requested,
            cancel_reason,
            chat_session_id,
        }
    }
}

impl From<&StoredRun> for RunRow {
    fn from(stored: &StoredRun) -> Self {
        let StoredRun {
            id,
            experiment_id,
            project_id,
            status,
            backend_json,
            command,
            created_at,
            updated_at,
            ended_at,
            exit_code,
            commit_sha,
            result_markdown,
            cancel_requested,
            cancel_reason,
            chat_session_id,
        } = stored.clone();
        Self {
            id,
            experiment_id,
            project_id,
            status,
            backend_json,
            command,
            created_at,
            updated_at,
            ended_at,
            exit_code,
            commit_sha,
            result_markdown,
            cancel_requested,
            cancel_reason,
            chat_session_id,
        }
    }
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = schema::local_experiments, check_for_backend(diesel::sqlite::Sqlite))]
pub(super) struct ExperimentRow {
    id: String,
    project_id: String,
    parent_experiment_id: Option<String>,
    slug: String,
    branch_name: String,
    title: Option<String>,
    description: Option<String>,
    run_command: String,
    #[diesel(
        select_expression = diesel::IntoSql::into_sql::<diesel::sql_types::Text>("idle"),
        select_expression_type = diesel::dsl::AsExprOf<&'static str, diesel::sql_types::Text>,
        skip_insertion,
        sql_type = diesel::sql_types::Text
    )]
    agent_status: String,
    created_at: i64,
    updated_at: i64,
    chat_session_id: Option<String>,
    archived: bool,
}

impl From<ExperimentRow> for LocalExperiment {
    fn from(row: ExperimentRow) -> Self {
        let ExperimentRow {
            id,
            project_id,
            parent_experiment_id,
            slug,
            branch_name,
            title,
            description,
            run_command,
            agent_status,
            created_at,
            updated_at,
            chat_session_id,
            archived,
        } = row;
        Self {
            id,
            project_id,
            parent_experiment_id,
            slug,
            branch_name,
            title,
            description,
            run_command,
            agent_status,
            created_at,
            updated_at,
            chat_session_id,
            archived,
        }
    }
}

impl From<&LocalExperiment> for ExperimentRow {
    fn from(stored: &LocalExperiment) -> Self {
        let LocalExperiment {
            id,
            project_id,
            parent_experiment_id,
            slug,
            branch_name,
            title,
            description,
            run_command,
            agent_status,
            created_at,
            updated_at,
            chat_session_id,
            archived,
        } = stored.clone();
        Self {
            id,
            project_id,
            parent_experiment_id,
            slug,
            branch_name,
            title,
            description,
            run_command,
            agent_status,
            created_at,
            updated_at,
            chat_session_id,
            archived,
        }
    }
}
