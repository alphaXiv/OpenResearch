CREATE TABLE research_branches (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    parent_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    experiment_id TEXT NOT NULL,
    base_commit TEXT NOT NULL,
    full_history BOOLEAN NOT NULL
);
CREATE INDEX research_parent ON research_branches(parent_id);
