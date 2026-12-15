ALTER TABLE usage_limits RENAME TO account_limits;

CREATE TABLE usage_limits (
    harness  TEXT NOT NULL,
    profile  TEXT NOT NULL DEFAULT '',
    model    TEXT NOT NULL DEFAULT '',
    reset_at BIGINT NOT NULL,
    since    BIGINT NOT NULL,
    PRIMARY KEY (harness, profile, model)
);

INSERT INTO usage_limits (harness, profile, reset_at, since)
SELECT harness, profile, reset_at, since FROM account_limits;
DROP TABLE account_limits;
