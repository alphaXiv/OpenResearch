ALTER TABLE chat_sessions ADD COLUMN locked BOOLEAN NOT NULL DEFAULT 0;

CREATE TRIGGER protect_locked_chat BEFORE DELETE ON chat_sessions
WHEN OLD.locked = 1
BEGIN
    SELECT RAISE(ABORT, 'This chat is locked. Unlock it before deleting it.');
END;
