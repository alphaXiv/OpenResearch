// @generated automatically by Diesel CLI.

diesel::table! {
    env_var_descriptions (key) {
        key -> Text,
        description -> Text,
    }
}

diesel::table! {
    local_projects (id) {
        id -> Text,
        name -> Text,
        slug -> Text,
        github_owner -> Text,
        github_repo -> Text,
        github_sync_enabled -> Bool,
        baseline_branch -> Text,
        repo_path -> Text,
        run_command -> Nullable<Text>,
        paper_id -> Nullable<Text>,
        workspace_state_json -> Nullable<Jsonb>,
        icon_json -> Nullable<Jsonb>,
        settings_json -> Nullable<Jsonb>,
        proposal_id -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    overleaf_links (project_id, tex_path) {
        project_id -> Text,
        tex_path -> Text,
        overleaf_project_id -> Text,
        host -> Text,
        head -> Text,
        baseline -> Jsonb,
        root -> Text,
    }
}

diesel::table! {
    project_artifact_moves (id) {
        id -> Integer,
        project_id -> Text,
        old_slug -> Text,
        new_slug -> Text,
        state -> Text,
    }
}

diesel::table! {
    project_env_vars (project_id, key) {
        project_id -> Text,
        key -> Text,
        value -> Text,
        description -> Nullable<Text>,
        created_at -> BigInt,
    }
}

diesel::table! {
    project_moves (project_id) {
        project_id -> Text,
        state -> Jsonb,
    }
}

diesel::joinable!(overleaf_links -> local_projects (project_id));
diesel::joinable!(project_artifact_moves -> local_projects (project_id));
diesel::joinable!(project_env_vars -> local_projects (project_id));

diesel::allow_tables_to_appear_in_same_query!(
    env_var_descriptions,
    local_projects,
    overleaf_links,
    project_artifact_moves,
    project_env_vars,
    project_moves,
);
