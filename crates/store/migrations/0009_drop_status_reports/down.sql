ALTER TABLE ui_state ADD COLUMN status_for_new_chats BOOLEAN NOT NULL DEFAULT 1;

CREATE TABLE chat_reports (
    chat_session_id TEXT PRIMARY KEY NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    enabled         BOOLEAN,
    confirmed_at    BIGINT,
    error           TEXT,
    error_at        BIGINT,
    due_at          BIGINT,
    turn_due_at     BIGINT,
    read_version    BIGINT
);

CREATE TABLE chat_report_versions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    written_at      BIGINT NOT NULL,
    body            TEXT NOT NULL
);
CREATE INDEX idx_chat_report_versions_chat ON chat_report_versions(chat_session_id, id);

CREATE TABLE chat_report_notes (
    id              INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    note            TEXT NOT NULL
);
CREATE INDEX idx_chat_report_notes_chat ON chat_report_notes(chat_session_id, id);
