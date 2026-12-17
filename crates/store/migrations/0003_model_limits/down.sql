ALTER TABLE usage_limits RENAME TO model_limits;

CREATE TABLE usage_limits (
    harness  TEXT NOT NULL,
    profile  TEXT NOT NULL DEFAULT '',
    reset_at BIGINT NOT NULL,
    since    BIGINT NOT NULL,
    PRIMARY KEY (harness, profile)
);

INSERT INTO usage_limits
SELECT harness, profile, max(reset_at), min(since)
FROM model_limits GROUP BY harness, profile;
DROP TABLE model_limits;
