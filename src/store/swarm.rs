use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmAgentConfig {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_level: Option<String>,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmConfig {
    #[serde(default)]
    pub agents: Vec<SwarmAgentConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_spend_limit_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit_ms: Option<i64>,
    #[serde(default = "default_true")]
    pub auto_post_runs: bool,
    #[serde(default = "default_true")]
    pub assign_reviewers: bool,
    #[serde(default)]
    pub allow_model_swap: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kickoff_notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkin_interval_ms: Option<i64>,
}

fn default_true() -> bool {
    true
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            agents: Vec::new(),
            compute_backend: None,
            max_concurrent_runs: None,
            spend_limit_usd: None,
            compute_spend_limit_usd: None,
            time_limit_ms: None,
            auto_post_runs: true,
            assign_reviewers: true,
            allow_model_swap: false,
            kickoff_notes: None,
            checkin_interval_ms: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarm {
    pub id: String,
    pub project_id: String,
    pub session_id: String,
    pub title: String,
    pub goal: String,
    pub status: String,
    pub config: SwarmConfig,
    pub user_last_read_post_id: i64,
    pub started_at: i64,
    pub ends_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub stop_reason: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion_session_id: Option<String>,
    #[serde(default)]
    pub companion_last_read_post_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkin_interval_ms: Option<i64>,
    #[serde(default)]
    pub checkin_paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_checkin_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checkin_at: Option<i64>,
    #[serde(default)]
    pub open_operator_questions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarmMember {
    pub id: String,
    pub swarm_id: String,
    pub session_id: String,
    pub name: String,
    pub shape: String,
    pub tone: String,
    pub harness: String,
    pub profile_id: Option<String>,
    pub model: String,
    pub reasoning_level: Option<String>,
    pub status_line: String,
    pub last_read_post_id: i64,
    pub last_woken_post_id: i64,
    pub review_count: i64,
    pub last_reviewed_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmPostMeta {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_name: Option<String>,
    #[serde(default)]
    pub cross_lab: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub frontier: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<SwarmProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmQuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarmQuestion {
    pub id: String,
    pub swarm_id: String,
    pub asker_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker_member_id: Option<String>,
    pub audience: String,
    pub status: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SwarmQuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub director_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_post_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscriber_member_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answer_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_delivered_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct SwarmProvider {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarmPost {
    pub id: i64,
    pub swarm_id: String,
    pub author_kind: String,
    pub author_member_id: Option<String>,
    pub reply_to_post_id: Option<i64>,
    pub body: String,
    pub meta: Option<SwarmPostMeta>,
    pub mentions: Vec<String>,
    pub created_at: i64,
}

pub(super) const SWARM_SCHEMA_SQL: &str = "
    CREATE TABLE IF NOT EXISTS swarms (
        id                     TEXT PRIMARY KEY,
        project_id             TEXT NOT NULL,
        session_id             TEXT NOT NULL UNIQUE,
        title                  TEXT NOT NULL,
        goal                   TEXT NOT NULL,
        status                 TEXT NOT NULL DEFAULT 'running',
        config_json            TEXT NOT NULL,
        user_last_read_post_id INTEGER NOT NULL DEFAULT 0,
        started_at             INTEGER NOT NULL,
        ends_at                INTEGER,
        ended_at               INTEGER,
        stop_reason                 TEXT,
        created_at                  INTEGER NOT NULL,
        updated_at                  INTEGER NOT NULL,
        companion_session_id        TEXT,
        companion_last_read_post_id INTEGER NOT NULL DEFAULT 0,
        checkin_interval_ms         INTEGER,
        checkin_paused              INTEGER NOT NULL DEFAULT 0,
        next_checkin_at             INTEGER,
        last_checkin_at             INTEGER
    );
    CREATE INDEX IF NOT EXISTS idx_swarms_project
        ON swarms(project_id, updated_at DESC);
    CREATE TABLE IF NOT EXISTS swarm_members (
        id                 TEXT PRIMARY KEY,
        swarm_id           TEXT NOT NULL,
        session_id         TEXT NOT NULL UNIQUE,
        name               TEXT NOT NULL,
        shape              TEXT NOT NULL,
        tone               TEXT NOT NULL,
        harness            TEXT NOT NULL,
        profile_id         TEXT,
        model              TEXT NOT NULL,
        reasoning_level    TEXT,
        status_line        TEXT NOT NULL DEFAULT '',
        last_read_post_id  INTEGER NOT NULL DEFAULT 0,
        last_woken_post_id INTEGER NOT NULL DEFAULT 0,
        review_count       INTEGER NOT NULL DEFAULT 0,
        last_reviewed_at   INTEGER,
        created_at         INTEGER NOT NULL,
        UNIQUE(swarm_id, name)
    );
    CREATE INDEX IF NOT EXISTS idx_swarm_members_swarm
        ON swarm_members(swarm_id, created_at ASC);
    CREATE TABLE IF NOT EXISTS swarm_posts (
        id               INTEGER PRIMARY KEY AUTOINCREMENT,
        swarm_id         TEXT NOT NULL,
        author_kind      TEXT NOT NULL,
        author_member_id TEXT,
        reply_to_post_id INTEGER,
        body             TEXT NOT NULL,
        meta_json        TEXT,
        created_at       INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_swarm_posts_swarm
        ON swarm_posts(swarm_id, id ASC);
    CREATE TABLE IF NOT EXISTS swarm_mentions (
        post_id  INTEGER NOT NULL,
        swarm_id TEXT NOT NULL,
        target   TEXT NOT NULL,
        PRIMARY KEY (post_id, target)
    );
    CREATE INDEX IF NOT EXISTS idx_swarm_mentions_target
        ON swarm_mentions(swarm_id, target, post_id ASC);
    CREATE TABLE IF NOT EXISTS swarm_run_posts (
        swarm_id TEXT NOT NULL,
        run_id   TEXT NOT NULL,
        phase    TEXT NOT NULL,
        post_id  INTEGER NOT NULL,
        PRIMARY KEY (swarm_id, run_id, phase)
    );
    CREATE TRIGGER IF NOT EXISTS delete_swarm_on_session_delete
    AFTER DELETE ON chat_sessions
    BEGIN
        DELETE FROM swarm_mentions WHERE swarm_id IN (SELECT id FROM swarms WHERE session_id = OLD.id);
        DELETE FROM swarm_posts WHERE swarm_id IN (SELECT id FROM swarms WHERE session_id = OLD.id);
        DELETE FROM swarm_run_posts WHERE swarm_id IN (SELECT id FROM swarms WHERE session_id = OLD.id);
        DELETE FROM swarm_members WHERE swarm_id IN (SELECT id FROM swarms WHERE session_id = OLD.id);
        DELETE FROM swarms WHERE session_id = OLD.id;
    END;
    CREATE TABLE IF NOT EXISTS swarm_questions (
        id                  TEXT PRIMARY KEY,
        swarm_id            TEXT NOT NULL,
        asker_kind          TEXT NOT NULL,
        asker_member_id     TEXT,
        audience            TEXT NOT NULL,
        status              TEXT NOT NULL DEFAULT 'open',
        title               TEXT NOT NULL,
        body                TEXT NOT NULL,
        options_json        TEXT,
        multi_select        INTEGER NOT NULL DEFAULT 0,
        fallback_action     TEXT,
        director_note       TEXT,
        board_post_id       INTEGER,
        merged_into_id      TEXT,
        answer_options_json TEXT,
        answer_text         TEXT,
        answered_by         TEXT,
        answered_at         INTEGER,
        answer_delivered_at INTEGER,
        created_at          INTEGER NOT NULL,
        updated_at          INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_swarm_questions_swarm
        ON swarm_questions(swarm_id, status, audience, created_at ASC);
    CREATE TABLE IF NOT EXISTS swarm_question_subscribers (
        question_id  TEXT NOT NULL,
        swarm_id     TEXT NOT NULL,
        member_id    TEXT NOT NULL,
        delivered_at INTEGER,
        created_at   INTEGER NOT NULL,
        PRIMARY KEY (question_id, member_id)
    );
    CREATE INDEX IF NOT EXISTS idx_swarm_question_subscribers_pending
        ON swarm_question_subscribers(swarm_id, delivered_at);
    CREATE TRIGGER IF NOT EXISTS delete_swarm_questions_on_session_delete
    AFTER DELETE ON chat_sessions
    BEGIN
        DELETE FROM swarm_question_subscribers WHERE swarm_id IN (SELECT id FROM swarms WHERE session_id = OLD.id);
        DELETE FROM swarm_questions WHERE swarm_id IN (SELECT id FROM swarms WHERE session_id = OLD.id);
    END;
";

pub fn parse_mentions(body: &str, member_names: &[String]) -> Vec<String> {
    let known: std::collections::HashSet<String> = member_names
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let boundary = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'-');
            if boundary {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'_'
                        || bytes[end] == b'-')
                {
                    end += 1;
                }
                if end > start {
                    let token = body[start..end].to_ascii_lowercase();
                    if (token == "all" || token == "operator" || known.contains(&token))
                        && seen.insert(token.clone())
                    {
                        found.push(token);
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    found
}

fn row_to_swarm(row: &rusqlite::Row<'_>) -> std::result::Result<StoredSwarm, rusqlite::Error> {
    let config_json: String = row.get(6)?;
    let config = serde_json::from_str(&config_json).unwrap_or_default();
    Ok(StoredSwarm {
        id: row.get(0)?,
        project_id: row.get(1)?,
        session_id: row.get(2)?,
        title: row.get(3)?,
        goal: row.get(4)?,
        status: row.get(5)?,
        config,
        user_last_read_post_id: row.get(7)?,
        started_at: row.get(8)?,
        ends_at: row.get(9)?,
        ended_at: row.get(10)?,
        stop_reason: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        companion_session_id: row.get(14)?,
        companion_last_read_post_id: row.get::<_, Option<i64>>(15)?.unwrap_or(0),
        checkin_interval_ms: row.get(16)?,
        checkin_paused: row.get::<_, Option<i64>>(17)?.unwrap_or(0) != 0,
        next_checkin_at: row.get(18)?,
        last_checkin_at: row.get(19)?,
        open_operator_questions: row.get::<_, i64>(20).unwrap_or(0).max(0) as usize,
    })
}

fn row_to_member(
    row: &rusqlite::Row<'_>,
) -> std::result::Result<StoredSwarmMember, rusqlite::Error> {
    Ok(StoredSwarmMember {
        id: row.get(0)?,
        swarm_id: row.get(1)?,
        session_id: row.get(2)?,
        name: row.get(3)?,
        shape: row.get(4)?,
        tone: row.get(5)?,
        harness: row.get(6)?,
        profile_id: row.get(7)?,
        model: row.get(8)?,
        reasoning_level: row.get(9)?,
        status_line: row.get(10)?,
        last_read_post_id: row.get(11)?,
        last_woken_post_id: row.get(12)?,
        review_count: row.get(13)?,
        last_reviewed_at: row.get(14)?,
        created_at: row.get(15)?,
    })
}

const SWARM_COLS: &str = "id, project_id, session_id, title, goal, status, config_json, \
    user_last_read_post_id, started_at, ends_at, ended_at, stop_reason, created_at, updated_at, \
    companion_session_id, companion_last_read_post_id, checkin_interval_ms, checkin_paused, \
    next_checkin_at, last_checkin_at, \
    (SELECT COUNT(*) FROM swarm_questions q WHERE q.swarm_id = swarms.id AND q.status = 'open' AND q.audience = 'operator')";

const SWARM_MEMBER_COLS: &str = "m.id, m.swarm_id, m.session_id, m.name, m.shape, m.tone, \
    COALESCE(s.harness, m.harness), \
    CASE WHEN s.id IS NULL THEN m.profile_id ELSE s.profile_id END, \
    COALESCE(s.model, m.model), \
    CASE WHEN s.id IS NULL THEN m.reasoning_level ELSE s.reasoning_level END, \
    m.status_line, m.last_read_post_id, m.last_woken_post_id, m.review_count, \
    m.last_reviewed_at, m.created_at";

const SWARM_MEMBER_FROM: &str = "swarm_members m LEFT JOIN chat_sessions s ON s.id = m.session_id";

impl Store {
    pub fn create_swarm(&self, swarm: &StoredSwarm, members: &[StoredSwarmMember]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let config_json = serde_json::to_string(&swarm.config)?;
        tx.execute(
            "INSERT INTO swarms (
                id, project_id, session_id, title, goal, status, config_json,
                user_last_read_post_id, started_at, ends_at, ended_at, stop_reason,
                created_at, updated_at, companion_session_id, companion_last_read_post_id,
                checkin_interval_ms, checkin_paused, next_checkin_at, last_checkin_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            params![
                swarm.id,
                swarm.project_id,
                swarm.session_id,
                swarm.title,
                swarm.goal,
                swarm.status,
                config_json,
                swarm.user_last_read_post_id,
                swarm.started_at,
                swarm.ends_at,
                swarm.ended_at,
                swarm.stop_reason,
                swarm.created_at,
                swarm.updated_at,
                swarm.companion_session_id,
                swarm.companion_last_read_post_id,
                swarm.checkin_interval_ms,
                if swarm.checkin_paused { 1i64 } else { 0i64 },
                swarm.next_checkin_at,
                swarm.last_checkin_at,
            ],
        )?;
        for member in members {
            tx.execute(
                "INSERT INTO swarm_members (
                    id, swarm_id, session_id, name, shape, tone, harness, profile_id,
                    model, reasoning_level, status_line, last_read_post_id, last_woken_post_id,
                    review_count, last_reviewed_at, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    member.id,
                    member.swarm_id,
                    member.session_id,
                    member.name,
                    member.shape,
                    member.tone,
                    member.harness,
                    member.profile_id,
                    member.model,
                    member.reasoning_level,
                    member.status_line,
                    member.last_read_post_id,
                    member.last_woken_post_id,
                    member.review_count,
                    member.last_reviewed_at,
                    member.created_at,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn get_swarm(&self, swarm_id: &str) -> Result<Option<StoredSwarm>> {
        self.conn
            .query_row(
                &format!("SELECT {SWARM_COLS} FROM swarms WHERE id = ?1"),
                [swarm_id],
                row_to_swarm,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_swarm_by_session(&self, session_id: &str) -> Result<Option<StoredSwarm>> {
        self.conn
            .query_row(
                &format!("SELECT {SWARM_COLS} FROM swarms WHERE session_id = ?1"),
                [session_id],
                row_to_swarm,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_swarm_by_companion_session(&self, session_id: &str) -> Result<Option<StoredSwarm>> {
        self.conn
            .query_row(
                &format!("SELECT {SWARM_COLS} FROM swarms WHERE companion_session_id = ?1"),
                [session_id],
                row_to_swarm,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn set_swarm_companion_session(&self, swarm_id: &str, session_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE swarms SET companion_session_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![session_id, now_ms(), swarm_id],
        )?;
        Ok(())
    }

    pub fn mark_swarm_companion_read(&self, swarm_id: &str, post_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE swarms SET companion_last_read_post_id = MAX(companion_last_read_post_id, ?1) WHERE id = ?2",
            params![post_id, swarm_id],
        )?;
        Ok(())
    }

    pub fn update_swarm_checkin(
        &self,
        swarm_id: &str,
        interval_ms: Option<i64>,
        paused: bool,
        next_checkin_at: Option<i64>,
        last_checkin_at: Option<i64>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE swarms
             SET checkin_interval_ms = ?1,
                 checkin_paused = ?2,
                 next_checkin_at = ?3,
                 last_checkin_at = COALESCE(?4, last_checkin_at),
                 updated_at = ?5
             WHERE id = ?6",
            params![
                interval_ms,
                if paused { 1i64 } else { 0i64 },
                next_checkin_at,
                last_checkin_at,
                now_ms(),
                swarm_id,
            ],
        )?;
        Ok(())
    }

    pub fn pull_swarm_checkin_earlier(
        &self,
        swarm_id: &str,
        interval_ms: i64,
        desired_at: i64,
    ) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE swarms
             SET checkin_interval_ms = COALESCE(checkin_interval_ms, ?1),
                 next_checkin_at = ?2,
                 updated_at = ?3
             WHERE id = ?4
               AND status = 'running'
               AND checkin_paused = 0
               AND (next_checkin_at IS NULL OR ?2 < next_checkin_at)",
            params![interval_ms, desired_at, now_ms(), swarm_id],
        )?;
        Ok(changed > 0)
    }

    pub fn list_project_swarms(&self, project_id: &str) -> Result<Vec<StoredSwarm>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_COLS} FROM swarms WHERE project_id = ?1 ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map([project_id], row_to_swarm)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_active_swarms(&self) -> Result<Vec<StoredSwarm>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_COLS} FROM swarms WHERE status = 'running' ORDER BY created_at ASC"
        ))?;
        let rows = stmt.query_map([], row_to_swarm)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_ended_swarms_since(&self, since_ms: i64) -> Result<Vec<StoredSwarm>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_COLS} FROM swarms
             WHERE status != 'running' AND COALESCE(ended_at, updated_at) >= ?1
             ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map([since_ms], row_to_swarm)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_ended_swarms_with_undelivered_director_answers(&self) -> Result<Vec<StoredSwarm>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_COLS} FROM swarms
             WHERE status != 'running'
               AND EXISTS (
                   SELECT 1 FROM swarm_questions q
                   WHERE q.swarm_id = swarms.id
                     AND q.status = 'answered'
                     AND (
                         (q.asker_kind = 'director' AND q.answer_delivered_at IS NULL)
                         OR EXISTS (
                             SELECT 1 FROM swarm_question_subscribers s
                             WHERE s.question_id = q.id
                               AND s.member_id = ?1
                               AND s.delivered_at IS NULL
                         )
                     )
               )
             ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map([DIRECTOR_SUBSCRIBER_ID], row_to_swarm)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn list_swarm_members(&self, swarm_id: &str) -> Result<Vec<StoredSwarmMember>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_MEMBER_COLS} FROM {SWARM_MEMBER_FROM} WHERE m.swarm_id = ?1 ORDER BY m.created_at ASC, m.name ASC"
        ))?;
        let rows = stmt.query_map([swarm_id], row_to_member)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn get_swarm_member_by_session(
        &self,
        session_id: &str,
    ) -> Result<Option<StoredSwarmMember>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {SWARM_MEMBER_COLS} FROM {SWARM_MEMBER_FROM} WHERE m.session_id = ?1"
                ),
                [session_id],
                row_to_member,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn swarm_id_of_session(&self, session_id: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT swarm_id FROM swarm_members WHERE session_id = ?1
                 UNION ALL SELECT id FROM swarms WHERE companion_session_id = ?1
                 LIMIT 1",
                [session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn update_swarm_status(
        &self,
        swarm_id: &str,
        status: &str,
        stop_reason: Option<&str>,
    ) -> Result<bool> {
        let now = now_ms();
        let changed = if status == "running" {
            self.conn.execute(
                "UPDATE swarms
                 SET status = 'running',
                     ended_at = NULL,
                     stop_reason = NULL,
                     updated_at = ?2
                 WHERE id = ?1",
                params![swarm_id, now],
            )?
        } else {
            let ended_at = matches!(status, "stopped" | "completed").then_some(now);
            self.conn.execute(
                "UPDATE swarms
                 SET status = ?2,
                     ended_at = COALESCE(?3, ended_at),
                     stop_reason = COALESCE(?4, stop_reason),
                     updated_at = ?5
                 WHERE id = ?1",
                params![swarm_id, status, ended_at, stop_reason, now],
            )?
        };
        Ok(changed > 0)
    }

    pub fn update_swarm_ends_at(&self, swarm_id: &str, ends_at: Option<i64>) -> Result<bool> {
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE swarms
             SET ends_at = ?2,
                 updated_at = ?3
             WHERE id = ?1",
            params![swarm_id, ends_at, now],
        )?;
        Ok(changed > 0)
    }

    pub fn update_swarm_config(&self, swarm_id: &str, config: &SwarmConfig) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE swarms
             SET config_json = ?2,
                 updated_at = ?3
             WHERE id = ?1",
            params![swarm_id, serde_json::to_string(config)?, now_ms()],
        )?;
        Ok(changed > 0)
    }

    pub fn mark_swarm_user_read(&self, swarm_id: &str, post_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE swarms SET user_last_read_post_id = MAX(user_last_read_post_id, ?2) WHERE id = ?1",
            params![swarm_id, post_id],
        )?;
        Ok(())
    }

    pub fn create_swarm_post(
        &self,
        swarm_id: &str,
        author_kind: &str,
        author_member_id: Option<&str>,
        reply_to_post_id: Option<i64>,
        body: &str,
        meta: Option<&SwarmPostMeta>,
    ) -> Result<StoredSwarmPost> {
        let member_names: Vec<String> = self
            .list_swarm_members(swarm_id)?
            .into_iter()
            .map(|member| member.name)
            .collect();
        let mentions = parse_mentions(body, &member_names);
        let now = now_ms();
        let meta_json = meta.map(serde_json::to_string).transpose()?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO swarm_posts (
                swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                swarm_id,
                author_kind,
                author_member_id,
                reply_to_post_id,
                body,
                meta_json,
                now,
            ],
        )?;
        let post_id = tx.last_insert_rowid();
        for target in &mentions {
            tx.execute(
                "INSERT OR IGNORE INTO swarm_mentions (post_id, swarm_id, target) VALUES (?1, ?2, ?3)",
                params![post_id, swarm_id, target],
            )?;
        }
        if let Some(member_id) = author_member_id {
            tx.execute(
                "UPDATE swarm_members SET last_read_post_id = ?2
                 WHERE id = ?1 AND last_read_post_id >= (
                     SELECT COALESCE(MAX(id), 0) FROM swarm_posts WHERE swarm_id = ?3 AND id < ?2
                 )",
                params![member_id, post_id, swarm_id],
            )?;
        } else if author_kind == "user" {
            tx.execute(
                "UPDATE swarms SET user_last_read_post_id = MAX(user_last_read_post_id, ?2) WHERE id = ?1",
                params![swarm_id, post_id],
            )?;
        }
        tx.execute(
            "UPDATE swarms SET updated_at = ?2 WHERE id = ?1",
            params![swarm_id, now],
        )?;
        tx.commit()?;
        Ok(StoredSwarmPost {
            id: post_id,
            swarm_id: swarm_id.to_string(),
            author_kind: author_kind.to_string(),
            author_member_id: author_member_id.map(str::to_string),
            reply_to_post_id,
            body: body.to_string(),
            meta: meta.cloned(),
            mentions,
            created_at: now,
        })
    }

    pub fn list_swarm_posts(
        &self,
        swarm_id: &str,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<StoredSwarmPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
             FROM swarm_posts
             WHERE swarm_id = ?1 AND id > ?2
             ORDER BY id ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![swarm_id, after_id, limit as i64], |row| {
            let meta_json: Option<String> = row.get(6)?;
            let meta = meta_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<SwarmPostMeta>(raw).ok());
            Ok(StoredSwarmPost {
                id: row.get(0)?,
                swarm_id: row.get(1)?,
                author_kind: row.get(2)?,
                author_member_id: row.get(3)?,
                reply_to_post_id: row.get(4)?,
                body: row.get(5)?,
                meta,
                mentions: Vec::new(),
                created_at: row.get(7)?,
            })
        })?;
        let mut posts = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        self.attach_swarm_mentions(swarm_id, &mut posts)?;
        Ok(posts)
    }

    pub fn list_recent_swarm_posts(
        &self,
        swarm_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredSwarmPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
             FROM swarm_posts
             WHERE swarm_id = ?1
             ORDER BY id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![swarm_id, limit as i64], |row| {
            let meta_json: Option<String> = row.get(6)?;
            let meta = meta_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<SwarmPostMeta>(raw).ok());
            Ok(StoredSwarmPost {
                id: row.get(0)?,
                swarm_id: row.get(1)?,
                author_kind: row.get(2)?,
                author_member_id: row.get(3)?,
                reply_to_post_id: row.get(4)?,
                body: row.get(5)?,
                meta,
                mentions: Vec::new(),
                created_at: row.get(7)?,
            })
        })?;
        let mut posts = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        posts.reverse();
        self.attach_swarm_mentions(swarm_id, &mut posts)?;
        Ok(posts)
    }

    fn attach_swarm_mentions(&self, swarm_id: &str, posts: &mut [StoredSwarmPost]) -> Result<()> {
        if posts.is_empty() {
            return Ok(());
        }
        let mut mention_stmt = self.conn.prepare(
            "SELECT post_id, target FROM swarm_mentions
             WHERE swarm_id = ?1 AND post_id >= ?2 AND post_id <= ?3
             ORDER BY post_id ASC, target ASC",
        )?;
        let min_id = posts.first().unwrap().id;
        let max_id = posts.last().unwrap().id;
        let mut by_post: std::collections::HashMap<i64, Vec<String>> =
            std::collections::HashMap::new();
        let mention_rows = mention_stmt.query_map(params![swarm_id, min_id, max_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in mention_rows {
            let (post_id, target) = row?;
            by_post.entry(post_id).or_default().push(target);
        }
        for post in posts {
            if let Some(targets) = by_post.remove(&post.id) {
                post.mentions = targets;
            }
        }
        Ok(())
    }

    pub fn get_swarm_post(&self, swarm_id: &str, post_id: i64) -> Result<Option<StoredSwarmPost>> {
        let post = self
            .conn
            .query_row(
                "SELECT id, swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
                 FROM swarm_posts
                 WHERE swarm_id = ?1 AND id = ?2",
                params![swarm_id, post_id],
                |row| {
                    let meta_json: Option<String> = row.get(6)?;
                    let meta = meta_json
                        .as_deref()
                        .and_then(|raw| serde_json::from_str::<SwarmPostMeta>(raw).ok());
                    Ok(StoredSwarmPost {
                        id: row.get(0)?,
                        swarm_id: row.get(1)?,
                        author_kind: row.get(2)?,
                        author_member_id: row.get(3)?,
                        reply_to_post_id: row.get(4)?,
                        body: row.get(5)?,
                        meta,
                        mentions: Vec::new(),
                        created_at: row.get(7)?,
                    })
                },
            )
            .optional()?;
        if let Some(mut post) = post {
            let mut stmt = self.conn.prepare(
                "SELECT target FROM swarm_mentions WHERE post_id = ?1 ORDER BY target ASC",
            )?;
            let rows = stmt.query_map([post.id], |row| row.get::<_, String>(0))?;
            post.mentions = rows.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(Some(post))
        } else {
            Ok(None)
        }
    }

    pub fn mark_member_read(&self, member_id: &str, post_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE swarm_members SET last_read_post_id = MAX(last_read_post_id, ?2) WHERE id = ?1",
            params![member_id, post_id],
        )?;
        Ok(())
    }

    pub fn mark_member_woken(&self, member_id: &str, post_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE swarm_members SET last_woken_post_id = MAX(last_woken_post_id, ?2) WHERE id = ?1",
            params![member_id, post_id],
        )?;
        Ok(())
    }

    pub fn list_swarm_notices(
        &self,
        swarm_id: &str,
        kind: &str,
        member_id: Option<&str>,
    ) -> Result<Vec<StoredSwarmPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
             FROM swarm_posts
             WHERE swarm_id = ?1 AND author_kind = 'system'
               AND json_extract(meta_json, '$.kind') = ?2
               AND (?3 IS NULL OR json_extract(meta_json, '$.ownerMemberId') = ?3)
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![swarm_id, kind, member_id], |row| {
            let meta_json: Option<String> = row.get(6)?;
            Ok(StoredSwarmPost {
                id: row.get(0)?,
                swarm_id: row.get(1)?,
                author_kind: row.get(2)?,
                author_member_id: row.get(3)?,
                reply_to_post_id: row.get(4)?,
                body: row.get(5)?,
                meta: meta_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<SwarmPostMeta>(raw).ok()),
                mentions: Vec::new(),
                created_at: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn provider_served_turn_since(&self, provider: &SwarmProvider, since: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM chat_turns t JOIN chat_sessions s ON s.id = t.session_id
                 WHERE s.harness = ?1 AND s.profile_id IS ?2 AND t.state = 'completed' AND t.updated_at > ?3
             )",
            params![provider.harness, provider.profile, since],
            |row| row.get(0),
        )?)
    }

    pub fn update_member_status(&self, member_id: &str, status_line: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE swarm_members SET status_line = ?2 WHERE id = ?1",
            params![member_id, status_line],
        )?;
        Ok(())
    }

    pub fn record_member_review_assignment(&self, member_id: &str) -> Result<()> {
        let now = now_ms();
        self.conn.execute(
            "UPDATE swarm_members SET review_count = review_count + 1, last_reviewed_at = ?2 WHERE id = ?1",
            params![member_id, now],
        )?;
        Ok(())
    }

    pub fn pending_member_mentions(
        &self,
        swarm_id: &str,
        member: &StoredSwarmMember,
    ) -> Result<Vec<StoredSwarmPost>> {
        let watermark = member.last_read_post_id.max(member.last_woken_post_id);
        let name_lower = member.name.to_ascii_lowercase();
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT p.id, p.swarm_id, p.author_kind, p.author_member_id,
                    p.reply_to_post_id, p.body, p.meta_json, p.created_at
             FROM swarm_posts p
             JOIN swarm_mentions m ON m.post_id = p.id
             WHERE p.swarm_id = ?1
               AND p.id > ?2
               AND m.target IN (?3, 'all')
               AND (p.author_member_id IS NULL OR p.author_member_id != ?4)
             ORDER BY p.id ASC",
        )?;
        let rows = stmt.query_map(params![swarm_id, watermark, name_lower, member.id], |row| {
            let meta_json: Option<String> = row.get(6)?;
            let meta = meta_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<SwarmPostMeta>(raw).ok());
            Ok(StoredSwarmPost {
                id: row.get(0)?,
                swarm_id: row.get(1)?,
                author_kind: row.get(2)?,
                author_member_id: row.get(3)?,
                reply_to_post_id: row.get(4)?,
                body: row.get(5)?,
                meta,
                mentions: Vec::new(),
                created_at: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn has_swarm_run_post(&self, swarm_id: &str, run_id: &str, phase: &str) -> Result<bool> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM swarm_run_posts WHERE swarm_id = ?1 AND run_id = ?2 AND phase = ?3)",
            params![swarm_id, run_id, phase],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    pub fn record_swarm_run_post(
        &self,
        swarm_id: &str,
        run_id: &str,
        phase: &str,
        post_id: i64,
    ) -> Result<bool> {
        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO swarm_run_posts (swarm_id, run_id, phase, post_id) VALUES (?1, ?2, ?3, ?4)",
            params![swarm_id, run_id, phase, post_id],
        )?;
        Ok(inserted > 0)
    }

    pub fn swarm_chat_costs(
        &self,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<(SwarmProvider, Cost)>> {
        let mut statement = self.conn.prepare(
            "SELECT s.harness, CASE WHEN c.harness = s.harness THEN c.profile_id END,
                    s.cost_currency, SUM(s.cost_micros)
             FROM (
                 SELECT s.harness, s.cost_currency, s.cost_micros FROM chat_turns t
                 JOIN chat_usage_executions u ON u.turn_id = t.id
                 JOIN chat_usage_samples s ON s.execution_id = u.execution_id
                 WHERE t.session_id = ?1 AND t.created_at >= ?2
                 UNION ALL
                 SELECT s.harness, s.cost_currency, s.cost_micros FROM chat_usage_executions u
                 JOIN chat_usage_samples s ON s.execution_id = u.execution_id
                 WHERE u.turn_id >= ?3 AND u.turn_id < ?4 AND s.recorded_at >= ?2
             ) s
             JOIN chat_sessions c ON c.id = ?1
             WHERE s.cost_micros IS NOT NULL
             GROUP BY 1, 2, 3",
        )?;
        let late = format!("codex-late:{session_id}:");
        let after_late = format!("codex-late:{session_id};");
        let rows = statement.query_map(params![session_id, since, late, after_late], |row| {
            Ok((
                SwarmProvider {
                    harness: row.get(0)?,
                    profile: row.get(1)?,
                },
                Cost {
                    currency: row.get(2)?,
                    micros: row.get::<_, i64>(3)? as u64,
                },
            ))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn create_swarm_question(
        &self,
        question: &StoredSwarmQuestion,
        board_post_asker_name: Option<String>,
    ) -> Result<(String, Option<i64>, Vec<StoredSwarmQuestion>)> {
        let options_json = if question.options.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&question.options)?)
        };
        let answer_options_json = if question.answer_options.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&question.answer_options)?)
        };
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let swarm_status: Option<String> = tx
            .query_row(
                "SELECT status FROM swarms WHERE id = ?1",
                [&question.swarm_id],
                |row| row.get(0),
            )
            .optional()?;
        match swarm_status.as_deref() {
            Some("running") => {}
            Some(other) => {
                crate::error::bail!("Cannot queue a swarm question while this swarm is {other}.");
            }
            None => {
                crate::error::bail!("Swarm was not found.");
            }
        }
        let existing_open: Vec<StoredSwarmQuestion> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions
                 WHERE swarm_id = ?1 AND status = 'open'
                 ORDER BY created_at ASC, id ASC"
            ))?;
            let rows = stmt.query_map([&question.swarm_id], row_to_question)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        let id = if question.id.trim().is_empty() {
            let next_num: i64 = tx.query_row(
                "SELECT COALESCE(MAX(CAST(SUBSTR(id, 2) AS INTEGER)), 0) + 1
                 FROM swarm_questions
                 WHERE id GLOB 'q[0-9]*'",
                [],
                |row| row.get(0),
            )?;
            format!("q{next_num}")
        } else {
            question.id.clone()
        };
        let mut board_post_id = question.board_post_id;
        if question.audience == "operator" && board_post_id.is_none() {
            let meta = SwarmPostMeta {
                kind: "question".into(),
                summary: Some(question.title.clone()),
                owner_member_id: question.asker_member_id.clone(),
                owner_name: board_post_asker_name,
                question_id: Some(id.clone()),
                ..Default::default()
            };
            let meta_json = serde_json::to_string(&meta)?;
            let post_body = format!("[QUESTION] {}", question.title);
            tx.execute(
                "INSERT INTO swarm_posts (
                    swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
                ) VALUES (?1, 'system', NULL, NULL, ?2, ?3, ?4)",
                params![question.swarm_id, post_body, meta_json, question.created_at],
            )?;
            board_post_id = Some(tx.last_insert_rowid());
        }
        tx.execute(
            "INSERT INTO swarm_questions (
                id, swarm_id, asker_kind, asker_member_id, audience, status, title, body,
                options_json, multi_select, fallback_action, director_note, board_post_id,
                merged_into_id, answer_options_json, answer_text, answered_by, answered_at,
                answer_delivered_at, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17, ?18,
                ?19, ?20, ?21
            )",
            params![
                id,
                question.swarm_id,
                question.asker_kind,
                question.asker_member_id,
                question.audience,
                question.status,
                question.title,
                question.body,
                options_json,
                if question.multi_select { 1i64 } else { 0i64 },
                question.fallback_action,
                question.director_note,
                board_post_id,
                question.merged_into_id,
                answer_options_json,
                question.answer_text,
                question.answered_by,
                question.answered_at,
                question.answer_delivered_at,
                question.created_at,
                question.updated_at,
            ],
        )?;
        tx.execute(
            "UPDATE swarms SET updated_at = ?2 WHERE id = ?1",
            params![question.swarm_id, question.updated_at],
        )?;
        tx.commit()?;
        Ok((id, board_post_id, existing_open))
    }

    pub fn get_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
    ) -> Result<Option<StoredSwarmQuestion>> {
        let mut question = self
            .conn
            .query_row(
                &format!(
                    "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions WHERE swarm_id = ?1 AND id = ?2"
                ),
                params![swarm_id, question_id],
                row_to_question,
            )
            .optional()?;
        if let Some(ref mut item) = question {
            self.attach_swarm_question_subscribers(swarm_id, std::slice::from_mut(item))?;
        }
        Ok(question)
    }

    pub fn list_swarm_questions(&self, swarm_id: &str) -> Result<Vec<StoredSwarmQuestion>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions
             WHERE swarm_id = ?1
             ORDER BY created_at ASC, id ASC"
        ))?;
        let rows = stmt.query_map([swarm_id], row_to_question)?;
        let mut questions = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn list_open_swarm_questions(
        &self,
        swarm_id: &str,
        audience: Option<&str>,
    ) -> Result<Vec<StoredSwarmQuestion>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions
             WHERE swarm_id = ?1 AND status = 'open' AND (?2 IS NULL OR audience = ?2)
             ORDER BY created_at ASC, id ASC"
        ))?;
        let rows = stmt.query_map(params![swarm_id, audience], row_to_question)?;
        let mut questions = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn answer_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
        expected_audience: &str,
        answer_options: &[String],
        answer_text: Option<&str>,
        answered_by: &str,
    ) -> Result<bool> {
        let now = now_ms();
        let options_json = if answer_options.is_empty() {
            None
        } else {
            Some(serde_json::to_string(answer_options)?)
        };
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM swarms WHERE id = ?1",
                [swarm_id],
                |row| row.get(0),
            )
            .optional()?;
        if status.as_deref() != Some("running") {
            tx.commit()?;
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE swarm_questions
             SET status = 'answered',
                 answer_options_json = ?3,
                 answer_text = ?4,
                 answered_by = ?5,
                 answered_at = ?6,
                 updated_at = ?6
             WHERE swarm_id = ?1 AND id = ?2 AND status = 'open' AND audience = ?7",
            params![
                swarm_id,
                question_id,
                options_json,
                answer_text,
                answered_by,
                now,
                expected_audience
            ],
        )?;
        if changed > 0 {
            tx.execute(
                "UPDATE swarms SET updated_at = ?2 WHERE id = ?1",
                params![swarm_id, now],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn dismiss_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
        note: Option<&str>,
        dismissed_by: &str,
    ) -> Result<bool> {
        let now = now_ms();
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let changed = tx.execute(
            "UPDATE swarm_questions
             SET status = 'dismissed',
                 answer_text = COALESCE(?3, answer_text),
                 answered_by = ?4,
                 answered_at = ?5,
                 answer_delivered_at = ?5,
                 updated_at = ?5
             WHERE swarm_id = ?1 AND id = ?2 AND status = 'open'",
            params![swarm_id, question_id, note, dismissed_by, now],
        )?;
        if changed > 0 {
            tx.execute(
                "UPDATE swarms SET updated_at = ?2 WHERE id = ?1",
                params![swarm_id, now],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn end_swarm_and_dismiss_questions(
        &self,
        swarm_id: &str,
        next_status: &str,
        reason: &str,
    ) -> Result<bool> {
        let now = now_ms();
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let changed = tx.execute(
            "UPDATE swarms
             SET status = ?2,
                 ended_at = COALESCE(?3, ended_at),
                 stop_reason = COALESCE(?4, stop_reason),
                 updated_at = ?3
             WHERE id = ?1 AND status IN ('running', 'paused')",
            params![swarm_id, next_status, now, reason],
        )?;
        if changed == 0 {
            tx.commit()?;
            return Ok(false);
        }
        tx.execute(
            "UPDATE swarm_questions
             SET status = 'dismissed',
                 answer_text = COALESCE(answer_text, ?2),
                 answered_by = 'system',
                 answered_at = ?3,
                 answer_delivered_at = ?3,
                 updated_at = ?3
             WHERE swarm_id = ?1 AND status = 'open'",
            params![swarm_id, reason, now],
        )?;
        let meta = SwarmPostMeta {
            kind: "lifecycle".into(),
            status: Some(next_status.into()),
            summary: Some(reason.into()),
            ..Default::default()
        };
        let meta_json = serde_json::to_string(&meta)?;
        tx.execute(
            "INSERT INTO swarm_posts (
                swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
            ) VALUES (?1, 'system', NULL, NULL, ?2, ?3, ?4)",
            params![swarm_id, reason, meta_json, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn escalate_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
        director_note: Option<&str>,
        options: Option<&[SwarmQuestionOption]>,
        multi_select: Option<bool>,
        asker_name: Option<String>,
    ) -> Result<bool> {
        let now = now_ms();
        let options_json = options
            .map(|items| {
                if items.is_empty() {
                    Ok(None)
                } else {
                    serde_json::to_string(items).map(Some)
                }
            })
            .transpose()?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let existing = tx
            .query_row(
                &format!(
                    "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions
                     WHERE swarm_id = ?1 AND id = ?2 AND status = 'open' AND audience = 'director'"
                ),
                params![swarm_id, question_id],
                row_to_question,
            )
            .optional()?;
        let Some(existing) = existing else {
            tx.commit()?;
            return Ok(false);
        };
        let mut board_post_id = existing.board_post_id;
        if board_post_id.is_none() {
            let meta = SwarmPostMeta {
                kind: "question".into(),
                summary: Some(existing.title.clone()),
                owner_member_id: existing.asker_member_id.clone(),
                owner_name: asker_name,
                question_id: Some(existing.id.clone()),
                ..Default::default()
            };
            let meta_json = serde_json::to_string(&meta)?;
            let post_body = format!("[QUESTION] {}", existing.title);
            tx.execute(
                "INSERT INTO swarm_posts (
                    swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
                ) VALUES (?1, 'system', NULL, NULL, ?2, ?3, ?4)",
                params![swarm_id, post_body, meta_json, now],
            )?;
            board_post_id = Some(tx.last_insert_rowid());
        }
        let changed = match (options_json, multi_select) {
            (Some(opts), Some(ms)) => tx.execute(
                "UPDATE swarm_questions
                 SET audience = 'operator',
                     director_note = COALESCE(?3, director_note),
                     options_json = ?4,
                     multi_select = ?5,
                     board_post_id = COALESCE(board_post_id, ?6),
                     updated_at = ?7
                 WHERE swarm_id = ?1 AND id = ?2 AND status = 'open' AND audience = 'director'",
                params![
                    swarm_id,
                    question_id,
                    director_note,
                    opts,
                    if ms { 1i64 } else { 0i64 },
                    board_post_id,
                    now
                ],
            )?,
            (Some(opts), None) => tx.execute(
                "UPDATE swarm_questions
                 SET audience = 'operator',
                     director_note = COALESCE(?3, director_note),
                     options_json = ?4,
                     board_post_id = COALESCE(board_post_id, ?5),
                     updated_at = ?6
                 WHERE swarm_id = ?1 AND id = ?2 AND status = 'open' AND audience = 'director'",
                params![
                    swarm_id,
                    question_id,
                    director_note,
                    opts,
                    board_post_id,
                    now
                ],
            )?,
            (None, Some(ms)) => tx.execute(
                "UPDATE swarm_questions
                 SET audience = 'operator',
                     director_note = COALESCE(?3, director_note),
                     multi_select = ?4,
                     board_post_id = COALESCE(board_post_id, ?5),
                     updated_at = ?6
                 WHERE swarm_id = ?1 AND id = ?2 AND status = 'open' AND audience = 'director'",
                params![
                    swarm_id,
                    question_id,
                    director_note,
                    if ms { 1i64 } else { 0i64 },
                    board_post_id,
                    now
                ],
            )?,
            (None, None) => tx.execute(
                "UPDATE swarm_questions
                 SET audience = 'operator',
                     director_note = COALESCE(?3, director_note),
                     board_post_id = COALESCE(board_post_id, ?4),
                     updated_at = ?5
                 WHERE swarm_id = ?1 AND id = ?2 AND status = 'open' AND audience = 'director'",
                params![swarm_id, question_id, director_note, board_post_id, now],
            )?,
        };
        if changed > 0 {
            tx.execute(
                "UPDATE swarms SET updated_at = ?2 WHERE id = ?1",
                params![swarm_id, now],
            )?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn dedupe_swarm_question(
        &self,
        swarm_id: &str,
        duplicate_id: &str,
        existing_id: &str,
        caller_member_id: Option<&str>,
    ) -> Result<StoredSwarmQuestion> {
        let now = now_ms();
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let dup = tx
            .query_row(
                &format!(
                    "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions WHERE swarm_id = ?1 AND id = ?2"
                ),
                params![swarm_id, duplicate_id],
                row_to_question,
            )
            .optional()?
            .ok_or_else(|| {
                crate::error::anyhow!("Question `{duplicate_id}` was not found in this swarm.")
            })?;
        if dup.status != "open" {
            crate::error::bail!("Question `{duplicate_id}` is already {}.", dup.status);
        }
        if let Some(member_id) = caller_member_id {
            if dup.asker_member_id.as_deref() != Some(member_id) {
                crate::error::bail!(
                    "Only the member who asked `{duplicate_id}` or the Director can dedupe it."
                );
            }
        }
        let mut canonical = tx
            .query_row(
                &format!(
                    "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions WHERE swarm_id = ?1 AND id = ?2"
                ),
                params![swarm_id, existing_id],
                row_to_question,
            )
            .optional()?
            .ok_or_else(|| {
                crate::error::anyhow!("Question `{existing_id}` was not found in this swarm.")
            })?;
        for _ in 0..8 {
            let Some(next_id) = canonical.merged_into_id.clone() else {
                break;
            };
            if let Some(next) = tx
                .query_row(
                    &format!(
                        "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions WHERE swarm_id = ?1 AND id = ?2"
                    ),
                    params![swarm_id, next_id],
                    row_to_question,
                )
                .optional()?
            {
                canonical = next;
            } else {
                break;
            }
        }
        if canonical.id == dup.id {
            crate::error::bail!("Cannot merge a question into itself.");
        }
        if canonical.status == "dismissed" {
            crate::error::bail!("Existing question `{}` was dismissed.", canonical.id);
        }

        let dup_subs: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT member_id FROM swarm_question_subscribers
                 WHERE question_id = ?1
                 ORDER BY created_at ASC, member_id ASC",
            )?;
            let rows = stmt.query_map([&dup.id], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        tx.execute(
            "UPDATE swarm_questions
             SET status = 'dismissed',
                 merged_into_id = ?3,
                 answer_delivered_at = ?4,
                 updated_at = ?4
             WHERE swarm_id = ?1 AND id = ?2 AND status = 'open'",
            params![swarm_id, dup.id, canonical.id, now],
        )?;
        tx.execute(
            "DELETE FROM swarm_question_subscribers WHERE question_id = ?1",
            [&dup.id],
        )?;

        let mut to_subscribe = dup_subs;
        if dup.asker_kind == "director" {
            to_subscribe.push(DIRECTOR_SUBSCRIBER_ID.to_string());
        } else if let Some(asker_id) = dup.asker_member_id {
            to_subscribe.push(asker_id);
        }
        if let Some(sub_id) = caller_member_id {
            to_subscribe.push(sub_id.to_string());
        }
        let delivered_at: Option<i64> = None;
        for recipient_id in to_subscribe {
            if recipient_id == DIRECTOR_SUBSCRIBER_ID && canonical.asker_kind == "director" {
                continue;
            }
            if canonical.asker_member_id.as_deref() == Some(recipient_id.as_str()) {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO swarm_question_subscribers (
                    question_id, swarm_id, member_id, delivered_at, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![canonical.id, swarm_id, recipient_id, delivered_at, now],
            )?;
        }
        tx.execute(
            "UPDATE swarms SET updated_at = ?2 WHERE id = ?1",
            params![swarm_id, now],
        )?;
        tx.commit()?;
        Ok(canonical)
    }

    pub fn list_undelivered_answered_questions(
        &self,
        swarm_id: &str,
    ) -> Result<Vec<StoredSwarmQuestion>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SWARM_QUESTION_COLS} FROM swarm_questions q
             WHERE q.swarm_id = ?1
               AND q.status = 'answered'
               AND (
                   q.answer_delivered_at IS NULL
                   OR EXISTS (
                       SELECT 1 FROM swarm_question_subscribers s
                       WHERE s.question_id = q.id AND s.delivered_at IS NULL
                   )
               )
             ORDER BY q.answered_at ASC, q.id ASC"
        ))?;
        let rows = stmt.query_map([swarm_id], row_to_question)?;
        let mut questions = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn list_undelivered_question_subscribers(
        &self,
        swarm_id: &str,
        question_id: &str,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT member_id FROM swarm_question_subscribers
             WHERE swarm_id = ?1 AND question_id = ?2 AND delivered_at IS NULL
             ORDER BY created_at ASC, member_id ASC",
        )?;
        let rows = stmt.query_map(params![swarm_id, question_id], |row| {
            row.get::<_, String>(0)
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn mark_question_answer_delivered(&self, swarm_id: &str, question_id: &str) -> Result<()> {
        let now = now_ms();
        self.conn.execute(
            "UPDATE swarm_questions
             SET answer_delivered_at = COALESCE(answer_delivered_at, ?3)
             WHERE swarm_id = ?1 AND id = ?2 AND status = 'answered'",
            params![swarm_id, question_id, now],
        )?;
        Ok(())
    }

    pub fn mark_question_subscriber_delivered(
        &self,
        swarm_id: &str,
        question_id: &str,
        member_id: &str,
    ) -> Result<()> {
        let now = now_ms();
        self.conn.execute(
            "UPDATE swarm_question_subscribers SET delivered_at = COALESCE(delivered_at, ?4)
             WHERE swarm_id = ?1 AND question_id = ?2 AND member_id = ?3",
            params![swarm_id, question_id, member_id, now],
        )?;
        Ok(())
    }

    fn attach_swarm_question_subscribers(
        &self,
        swarm_id: &str,
        questions: &mut [StoredSwarmQuestion],
    ) -> Result<()> {
        if questions.is_empty() {
            return Ok(());
        }
        let mut stmt = self.conn.prepare(
            "SELECT question_id, member_id FROM swarm_question_subscribers
             WHERE swarm_id = ?1 AND member_id != ?2
             ORDER BY created_at ASC, member_id ASC",
        )?;
        let mut by_q: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        let rows = stmt.query_map(params![swarm_id, DIRECTOR_SUBSCRIBER_ID], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (qid, mid) = row?;
            by_q.entry(qid).or_default().push(mid);
        }
        for q in questions {
            if let Some(subs) = by_q.remove(&q.id) {
                q.subscriber_member_ids = subs;
            }
        }
        Ok(())
    }
}

pub const DIRECTOR_SUBSCRIBER_ID: &str = "__director__";

const SWARM_QUESTION_COLS: &str = "id, swarm_id, asker_kind, asker_member_id, audience, status, \
    title, body, options_json, multi_select, fallback_action, director_note, board_post_id, \
    merged_into_id, answer_options_json, answer_text, answered_by, answered_at, \
    answer_delivered_at, created_at, updated_at";

fn row_to_question(
    row: &rusqlite::Row<'_>,
) -> std::result::Result<StoredSwarmQuestion, rusqlite::Error> {
    let id: String = row.get(0)?;
    let options_json: Option<String> = row.get(8)?;
    let options = match options_json.as_deref() {
        Some(raw) => serde_json::from_str::<Vec<SwarmQuestionOption>>(raw).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                8,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid options_json for swarm question `{id}`: {err}"),
                )),
            )
        })?,
        None => Vec::new(),
    };
    let answer_options_json: Option<String> = row.get(14)?;
    let answer_options = match answer_options_json.as_deref() {
        Some(raw) => serde_json::from_str::<Vec<String>>(raw).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                14,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid answer_options_json for swarm question `{id}`: {err}"),
                )),
            )
        })?,
        None => Vec::new(),
    };
    Ok(StoredSwarmQuestion {
        id,
        swarm_id: row.get(1)?,
        asker_kind: row.get(2)?,
        asker_member_id: row.get(3)?,
        audience: row.get(4)?,
        status: row.get(5)?,
        title: row.get(6)?,
        body: row.get(7)?,
        options,
        multi_select: row.get::<_, i64>(9)? != 0,
        fallback_action: row.get(10)?,
        director_note: row.get(11)?,
        board_post_id: row.get(12)?,
        merged_into_id: row.get(13)?,
        subscriber_member_ids: Vec::new(),
        answer_options,
        answer_text: row.get(15)?,
        answered_by: row.get(16)?,
        answered_at: row.get(17)?,
        answer_delivered_at: row.get(18)?,
        created_at: row.get(19)?,
        updated_at: row.get(20)?,
    })
}
