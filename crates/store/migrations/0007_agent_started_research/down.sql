ALTER TABLE chat_sessions DROP COLUMN research_goal;
ALTER TABLE chat_sessions ADD COLUMN research_reviews BIGINT NOT NULL DEFAULT 0;
ALTER TABLE chat_sessions ADD COLUMN research_reviewed_at BIGINT;
