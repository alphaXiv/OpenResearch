DROP TRIGGER chat_history_delete;
DROP TRIGGER chat_history_update;
DROP TRIGGER chat_history_insert;
DROP TRIGGER chat_history_session_insert;
ALTER TABLE chat_sessions DROP COLUMN history_revision;
