UPDATE chat_sessions SET
    research_from = NULL,
    research_woke_at = NULL,
    research_quiet_wakes = 0,
    research_stopped_at = NULL;
ALTER TABLE chat_sessions DROP COLUMN research_reviewed_at;
ALTER TABLE chat_sessions DROP COLUMN research_reviews;
ALTER TABLE chat_sessions ADD COLUMN research_goal TEXT;
