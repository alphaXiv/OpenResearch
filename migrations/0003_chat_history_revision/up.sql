ALTER TABLE chat_sessions ADD COLUMN history_revision TEXT NOT NULL DEFAULT '';

CREATE TRIGGER chat_history_session_insert AFTER INSERT ON chat_sessions BEGIN
    UPDATE chat_sessions SET history_revision = lower(hex(randomblob(16))) WHERE id = new.id;
END;

CREATE TRIGGER chat_history_insert AFTER INSERT ON chat_messages BEGIN
    UPDATE chat_sessions SET history_revision = lower(hex(randomblob(16))) WHERE id = new.session_id;
END;

CREATE TRIGGER chat_history_update AFTER UPDATE ON chat_messages
WHEN (old.rowid, old.id, old.session_id, old.role, old.created_at, old.completed_at, old.parent_id, old.parts_json)
     IS NOT (new.rowid, new.id, new.session_id, new.role, new.created_at, new.completed_at, new.parent_id, new.parts_json)
BEGIN
    UPDATE chat_sessions SET history_revision = lower(hex(randomblob(16))) WHERE id IN (old.session_id, new.session_id);
END;

CREATE TRIGGER chat_history_delete AFTER DELETE ON chat_messages BEGIN
    UPDATE chat_sessions SET history_revision = lower(hex(randomblob(16))) WHERE id = old.session_id;
END;
