CREATE TABLE turn_sessions (
    session_id         TEXT PRIMARY KEY NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    native_session_id  TEXT,
    native_fork_at     TEXT,
    plan_reset_pending BOOLEAN NOT NULL DEFAULT 0,
    context_usage_json JSONB BLOB,
    bootstrap_context  TEXT,
    active_leaf_id     TEXT,
    acp_launch         JSONB BLOB,
    acp_configuration  JSONB BLOB,
    updated_at         BIGINT NOT NULL
);

INSERT INTO turn_sessions (session_id, native_session_id, native_fork_at, plan_reset_pending,
    context_usage_json, bootstrap_context, active_leaf_id, acp_launch, acp_configuration,
    updated_at)
SELECT id, native_session_id, native_fork_at, plan_reset_pending, context_usage_json,
    bootstrap_context, active_leaf_id, acp_launch, acp_configuration, updated_at
FROM chat_sessions;

ALTER TABLE chat_sessions DROP COLUMN native_session_id;
ALTER TABLE chat_sessions DROP COLUMN native_fork_at;
ALTER TABLE chat_sessions DROP COLUMN plan_reset_pending;
ALTER TABLE chat_sessions DROP COLUMN context_usage_json;
ALTER TABLE chat_sessions DROP COLUMN bootstrap_context;
ALTER TABLE chat_sessions DROP COLUMN active_leaf_id;
ALTER TABLE chat_sessions DROP COLUMN acp_launch;
ALTER TABLE chat_sessions DROP COLUMN acp_configuration;
