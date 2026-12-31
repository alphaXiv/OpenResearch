use crate::db::RunsDb;
use compute::StoredRun;
use store::Store;
use system::error::Result;

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub experiment_id: String,
    pub status: RunStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_markdown: Option<String>,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    pub contact: Option<compute::Contact>,
    pub cancelling: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_error: Option<String>,
    pub cancel_unconfirmed: Option<Vec<u32>>,
    pub waiting_reason: Option<String>,
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_error: Option<String>,
}

impl Run {
    pub(crate) fn new(
        store: &Store,
        run: &StoredRun,
        cancel_error: Option<String>,
    ) -> Result<Self> {
        let state = RunsDb(store)
            .engine_run_state(&run.id)?
            .filter(|_| compute::handle::is_engine_row(run));
        let started_at = state.as_ref().and_then(|state| state.started_at);
        let accepted = state
            .as_ref()
            .is_some_and(|state| state.cancel_accepted_at.is_some());
        let (contact, cancel_unconfirmed, waiting_reason) = match state {
            Some(state) => (
                Some(state.contact).filter(|contact| *contact != compute::Contact::Live),
                state.cancel_unconfirmed,
                state.waiting_reason,
            ),
            None => (None, None, None),
        };
        Ok(Self {
            id: run.id.clone(),
            experiment_id: run.experiment_id.clone(),
            status: run.status.as_str().into(),
            commit_sha: run.commit_sha.clone(),
            result_markdown: match run.result_markdown.as_deref() {
                Some(text) if run.status == "failed" => Some(reason_words(text)),
                text => text.map(str::to_owned),
            },
            updated_at: run.updated_at,
            started_at,
            exit_code: run.exit_code,
            contact,
            cancelling: !crate::db::is_terminal_status(&run.status)
                && (run.cancel_requested || accepted),
            cancel_error,
            cancel_unconfirmed,
            waiting_reason,
            host: run_host(store, run)?,
            cancel_reason: run.cancel_reason.clone(),
            created_at: run.created_at,
            ended_at: run.ended_at,
            log_error: None,
        })
    }

    pub fn from_store(
        store: &Store,
        stored: &StoredRun,
        cancel_error: Option<String>,
    ) -> Result<Self> {
        let mut run = Self::new(store, stored, cancel_error)?;
        let silent = run
            .result_markdown
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
        if run.status == "failed" && silent {
            run.log_error = super::notify::recent_log(store.data_dir(), &stored.id, 64 * 1024)
                .ok()
                .and_then(|log| {
                    last_error(&log)
                        .filter(|line| system::secrets::find_secret(line).is_none())
                        .map(str::to_owned)
                });
        }
        Ok(run)
    }

    pub fn contact_detail(&self) -> Option<String> {
        use compute::Contact;
        let (contact, since, cause) = match self.contact.as_ref()? {
            Contact::Live | Contact::Stopping { .. } => return None,
            Contact::Unreachable { since, cause } => ("unreachable", since, cause),
            Contact::NeedsAuth { since, cause } => ("needs_auth", since, cause),
            Contact::Unreconciled { since, detail } => ("unreconciled", since, detail),
        };
        Some(format!(
            "contact: {contact}, since {}: {cause}",
            system::iso8601_utc(*since)
        ))
    }

    pub fn duration_secs(&self) -> i64 {
        elapsed_ms(
            self.status.as_str(),
            self.started_at.unwrap_or(self.created_at),
            self.updated_at,
            self.ended_at,
        ) / 1000
    }

    pub fn never_started(&self) -> bool {
        self.status == "failed" && self.started_at.is_none() && self.exit_code.is_none()
    }

    pub fn waiting_detail(&self) -> Option<String> {
        let reason = self.waiting_reason.as_deref()?;
        Some(format!("waiting: {reason}"))
    }

    pub fn display_status(&self) -> std::borrow::Cow<'_, str> {
        if self.status == "cancelled" {
            if let Some(compute::Contact::Stopping { count, .. }) = self.contact {
                let host = self.host.as_deref().unwrap_or("localhost");
                let key = if count == 1 {
                    "status_stopping_one"
                } else {
                    "status_stopping_other"
                };
                return compute::label(key)
                    .replace("{count}", &count.to_string())
                    .replace("{host}", host)
                    .into();
            }
            if self.cancel_unconfirmed.is_some() {
                return compute::label("status_cancelled_unconfirmed").into();
            }
            return compute::label("status_cancelled").into();
        }
        if self.cancelling {
            let pending = self.status == "submitting"
                || self.cancel_error.is_some()
                || matches!(
                    self.contact,
                    Some(
                        compute::Contact::Unreachable { .. }
                            | compute::Contact::NeedsAuth { .. }
                            | compute::Contact::Unreconciled { .. }
                    )
                );
            let key = if pending {
                "status_cancellation_pending"
            } else {
                "status_cancelling"
            };
            return compute::label(key).into();
        }
        self.status.as_str().into()
    }

    pub fn next_step(&self) -> Option<String> {
        use compute::Contact;
        if crate::db::is_terminal_status(self.status.as_str()) {
            return None;
        }
        let abandon = format!("if the job is gone for good, `orx exp abandon {}`", self.id);
        match (&self.contact, self.host.as_deref()) {
            (Some(Contact::NeedsAuth { .. }), Some(host)) => Some(format!(
                "next: `orx compute connect ssh --host {host}` to sign in again; {abandon}."
            )),
            (
                Some(
                    Contact::Unreachable { .. }
                    | Contact::NeedsAuth { .. }
                    | Contact::Unreconciled { .. },
                ),
                _,
            ) => Some(format!("next: {abandon}.")),
            _ if self.cancel_error.is_some() => Some(format!(
                "next: the cancel keeps failing ({}); {abandon}.",
                self.cancel_error.as_deref().unwrap_or_default()
            )),
            _ if self.cancelling => Some(format!(
                "next: `orx exp wait {}` returns when it ends.",
                self.experiment_id
            )),
            _ => None,
        }
    }

    pub fn failure_detail(&self) -> Option<String> {
        if self.status == "cancelled" {
            let reason = self
                .cancel_reason
                .iter()
                .chain(self.result_markdown.iter())
                .filter(|text| !text.trim().is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            return (!reason.is_empty()).then(|| format!("reason: {reason}"));
        }
        if self.status != "failed" {
            return None;
        }
        match self.result_markdown.as_deref().map(str::trim) {
            Some(reason) if !reason.is_empty() => Some(format!("reason: {reason}")),
            _ => Some(match &self.log_error {
                Some(line) => format!(
                    "reason: last error in the log: `{line}` (see `orx logs {}` for the log path and a tail preview)",
                    self.id
                ),
                None => format!(
                    "reason: — (no message recorded — see `orx logs {}`)",
                    self.id
                ),
            }),
        }
    }
}

pub(crate) fn reason_words(text: &str) -> String {
    static WRAPPED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?s)^Request to \S+ failed \(\d{3}[^)]*\): (.+)$").unwrap()
    });
    static NO_OFFER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^No offer available for (.+?) × (\d+)\b").unwrap()
    });
    let text = text.trim();
    let message = match WRAPPED.captures(text) {
        Some(wrapped) => {
            let body = &wrapped[1];
            let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
            let said = parsed.as_ref().and_then(|body| {
                let error = &body["error"];
                error["message"]
                    .as_str()
                    .or(error.as_str())
                    .or(body["message"].as_str())
            });
            said.unwrap_or(body).trim().to_owned()
        }
        None => text.to_owned(),
    };
    if let Some(offer) = NO_OFFER.captures(&message) {
        let gpu = &offer[1];
        let gpus = if &offer[2] == "1" {
            gpu.to_owned()
        } else {
            format!("{} × {gpu}", &offer[2])
        };
        return format!("There was no {gpus} free to rent. Try another GPU, or launch again.");
    }
    if let Some((code, said)) = message
        .strip_prefix("Provisioning failed: ")
        .and_then(|message| message.split_once(':'))
        .filter(|(code, _)| {
            !code.is_empty() && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
    {
        let said = said.trim();
        if code == "provider_error"
            && matches!(
                said,
                "" | "The provider could not provision this box."
                    | "The provider could not provision this instance. Please try again."
            )
        {
            return "The provider couldn't start the box. Launch again.".into();
        }
        return if said.is_empty() { code } else { said }.to_owned();
    }
    message
}

pub(crate) fn last_error(log: &str) -> Option<&str> {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim_start().starts_with("::orx::"))
        .collect();
    let traceback = lines
        .iter()
        .rposition(|line| line.starts_with("Traceback (most recent call last)"));
    if let Some(at) = traceback {
        let exception = lines[at + 1..]
            .iter()
            .find(|line| !line.is_empty() && !line.starts_with(char::is_whitespace));
        if exception.is_some() {
            return exception.copied();
        }
    }
    const NAMES: [&str; 6] = [
        "error",
        "exception",
        "fatal",
        "panicked",
        "killed",
        "segmentation fault",
    ];
    lines.iter().rev().copied().find(|line| {
        let lower = line.to_lowercase();
        NAMES.iter().any(|name| lower.contains(name))
    })
}

pub fn run_host(store: &Store, run: &StoredRun) -> Result<Option<String>> {
    compute::handle::run_host(run, || {
        Ok(RunsDb(store)
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch))
    })
}

pub fn run_duration_ms(run: &StoredRun, started_at: Option<i64>) -> i64 {
    elapsed_ms(
        &run.status,
        started_at.unwrap_or(run.created_at),
        run.updated_at,
        run.ended_at,
    )
}

pub fn elapsed_ms(status: &str, start: i64, updated_at: i64, ended_at: Option<i64>) -> i64 {
    let end = ended_at.unwrap_or_else(|| {
        if crate::db::is_terminal_status(status) {
            updated_at
        } else {
            system::now_ms()
        }
    });
    end.saturating_sub(start).max(0)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiRun {
    #[serde(flatten)]
    pub run: Run,
    project_id: String,
    #[schemars(with = "Option<serde_json::Map<String, serde_json::Value>>")]
    pub backend: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    lost_reason: Option<String>,
    notice_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_collection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_collection_error: Option<String>,
    monitor: Option<serde_json::Value>,
    outcome: Option<RunOutcome>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct RunOutcome {
    by: crate::db::StopBy,
    at: i64,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(default, with = "crate::rules::Rule")]
    rule: Option<serde_json::Value>,
}

impl ApiRun {
    pub(crate) fn new(engine: &crate::Engine, store: &Store, run: &StoredRun) -> Result<Self> {
        let cancel_error = engine.cancel_error(&run.id);
        let launch = RunsDb(store)
            .engine_run_state(&run.id)?
            .filter(|_| compute::handle::is_engine_row(run))
            .and_then(|state| state.launch);
        let collection = RunsDb(store).log_collection(&run.id)?;
        Ok(Self {
            run: Run::new(store, run, cancel_error)?,
            project_id: run.project_id.clone(),
            backend: compute::public_backend(&run.backend_json, launch.as_ref()),
            command: Some(run.command.clone()).filter(|c| !c.is_empty()),
            lost_reason: run
                .result_markdown
                .as_ref()
                .filter(|_| run.status == "lost")
                .map(|reason| {
                    if reason == crate::reconcile::ABANDONED {
                        "abandoned".into()
                    } else {
                        reason.clone()
                    }
                }),
            notice_error: RunsDb(store).run_notice_error(&run.id)?,
            chat_session_id: run.chat_session_id.clone(),
            log_collection: collection
                .as_ref()
                .map(|(failed, _)| if *failed { "failed" } else { "pending" }.to_owned()),
            log_collection_error: collection.and_then(|(_, error)| error),
            monitor: run_monitor_summary(engine, store, run),
            outcome: run_outcome(store, run),
        })
    }
}

fn run_outcome(store: &Store, run: &StoredRun) -> Option<RunOutcome> {
    if run.status != "cancelled" {
        return None;
    }
    let stop = match RunsDb(store).run_stop(&run.id) {
        Ok(stop) => stop?,
        Err(error) => {
            eprintln!("orx up: run {}: {error:#}", run.id);
            return None;
        }
    };
    Some(RunOutcome {
        by: stop.by,
        at: stop.at,
        reason: stop.reason,
        rule: stop.rule.map(|rule| match crate::rules::parse_rule(&rule) {
            Ok(rule) => rule.shown(),
            Err(_) => rule,
        }),
    })
}

fn run_monitor_summary(
    engine: &crate::Engine,
    store: &Store,
    run: &StoredRun,
) -> Option<serde_json::Value> {
    match crate::monitor::current(engine, store, run) {
        Ok(projection) => projection.map(|projection| projection.summary().clone()),
        Err(error) => {
            eprintln!("orx up: run {} monitor: {error:#}", run.id);
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum RunStatus {
    Phase(compute::Phase),
    Other(String),
}

impl RunStatus {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Phase(phase) => phase.as_str(),
            Self::Other(status) => status,
        }
    }
}

impl From<&str> for RunStatus {
    fn from(status: &str) -> Self {
        compute::Phase::parse(status).map_or_else(|| Self::Other(status.to_owned()), Self::Phase)
    }
}

impl PartialEq<&str> for RunStatus {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl std::fmt::Display for RunStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl schemars::JsonSchema for RunStatus {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RunStatusOrOther".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<compute::Phase>()
    }
}
