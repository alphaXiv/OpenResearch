ALTER TABLE ui_state ADD COLUMN execution_route TEXT;
ALTER TABLE ui_state ADD COLUMN watcher_route TEXT;
ALTER TABLE chat_sessions ADD COLUMN experiment_executor BOOLEAN NOT NULL DEFAULT 0;
