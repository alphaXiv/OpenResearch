ALTER TABLE chat_sessions ADD COLUMN research_from BIGINT;
ALTER TABLE chat_sessions ADD COLUMN research_reviewed_at BIGINT;
ALTER TABLE chat_sessions ADD COLUMN research_woke_at BIGINT;
ALTER TABLE chat_sessions ADD COLUMN research_quiet_wakes BIGINT NOT NULL DEFAULT 0;
ALTER TABLE chat_sessions ADD COLUMN research_reviews BIGINT NOT NULL DEFAULT 0;
ALTER TABLE chat_sessions ADD COLUMN research_stopped_at BIGINT;
ALTER TABLE ui_state ADD COLUMN keep_researching BOOLEAN NOT NULL DEFAULT 1;
