ALTER TABLE chat_sessions ADD COLUMN native_session_id TEXT;
ALTER TABLE chat_sessions ADD COLUMN native_fork_at TEXT;
ALTER TABLE chat_sessions ADD COLUMN plan_reset_pending BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE chat_sessions ADD COLUMN context_usage_json JSONB BLOB;
ALTER TABLE chat_sessions ADD COLUMN bootstrap_context TEXT;
ALTER TABLE chat_sessions ADD COLUMN active_leaf_id TEXT;
ALTER TABLE chat_sessions ADD COLUMN acp_launch JSONB BLOB;
ALTER TABLE chat_sessions ADD COLUMN acp_configuration JSONB BLOB;

UPDATE chat_sessions SET
    native_session_id = t.native_session_id,
    native_fork_at = t.native_fork_at,
    plan_reset_pending = t.plan_reset_pending,
    context_usage_json = t.context_usage_json,
    bootstrap_context = t.bootstrap_context,
    active_leaf_id = t.active_leaf_id,
    acp_launch = jsonb_extract(t.native_state, '$.launch'),
    acp_configuration = jsonb_extract(t.native_state, '$.configuration')
FROM turn_sessions AS t
WHERE t.session_id = chat_sessions.id;

DROP TABLE turn_sessions;
