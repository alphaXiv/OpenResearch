use crate::error::Result;
use crate::store::{Store, StoredRun};

pub(crate) static LABELS: std::sync::LazyLock<std::collections::HashMap<String, String>> =
    std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../ui/messages/en.json"))
            .expect("English message catalog")
    });

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub experiment_id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_markdown: Option<String>,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    pub contact: Option<crate::store::Contact>,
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
    pub(crate) fn new(store: &Store, run: &StoredRun) -> Result<Self> {
        let state = store
            .engine_run_state(&run.id)?
            .filter(|_| crate::engine::is_engine_row(run));
        let started_at = state.as_ref().and_then(|state| state.started_at);
        let accepted = state
            .as_ref()
            .is_some_and(|state| state.cancel_accepted_at.is_some());
        let (contact, cancel_unconfirmed, waiting_reason) = match state {
            Some(state) => (
                Some(state.contact).filter(|contact| *contact != crate::store::Contact::Live),
                state.cancel_unconfirmed,
                state.waiting_reason,
            ),
            None => (None, None, None),
        };
        Ok(Self {
            id: run.id.clone(),
            experiment_id: run.experiment_id.clone(),
            status: run.status.clone(),
            commit_sha: run.commit_sha.clone(),
            result_markdown: match run.result_markdown.as_deref() {
                Some(text) if run.status == "failed" => Some(reason_words(text)),
                text => text.map(str::to_owned),
            },
            updated_at: run.updated_at,
            started_at,
            exit_code: run.exit_code,
            contact,
            cancelling: !crate::store::is_terminal_status(&run.status)
                && (run.cancel_requested || accepted),
            cancel_error: crate::commands::up::api_v2::cancel_error(&run.id),
            cancel_unconfirmed,
            waiting_reason,
            host: crate::commands::up::run_host(store, run)?,
            cancel_reason: run.cancel_reason.clone(),
            created_at: run.created_at,
            ended_at: run.ended_at,
            log_error: None,
        })
    }

    pub(crate) fn from_store(store: &Store, stored: &StoredRun) -> Result<Self> {
        let mut run = Self::new(store, stored)?;
        let silent = run
            .result_markdown
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
        if run.status == "failed" && silent {
            run.log_error = recent_log(store.data_dir(), &stored.id)
                .ok()
                .and_then(|log| {
                    last_error(&log)
                        .filter(|line| crate::local::share::find_secret(line).is_none())
                        .map(str::to_owned)
                });
        }
        Ok(run)
    }

    pub fn contact_detail(&self) -> Option<String> {
        use crate::store::Contact;
        let (contact, since, cause) = match self.contact.as_ref()? {
            Contact::Live | Contact::Stopping { .. } => return None,
            Contact::Unreachable { since, cause } => ("unreachable", since, cause),
            Contact::NeedsAuth { since, cause } => ("needs_auth", since, cause),
            Contact::Unreconciled { since, detail } => ("unreconciled", since, detail),
        };
        Some(format!(
            "contact: {contact}, since {}: {cause}",
            crate::telemetry::iso8601_utc(*since)
        ))
    }

    pub fn duration_secs(&self) -> i64 {
        crate::local::elapsed_ms(
            &self.status,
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
            if let Some(crate::store::Contact::Stopping { count, .. }) = self.contact {
                let host = self.host.as_deref().unwrap_or("localhost");
                let key = if count == 1 {
                    "status_stopping_one"
                } else {
                    "status_stopping_other"
                };
                return LABELS[key]
                    .replace("{count}", &count.to_string())
                    .replace("{host}", host)
                    .into();
            }
            if self.cancel_unconfirmed.is_some() {
                return LABELS["status_cancelled_unconfirmed"].as_str().into();
            }
            return LABELS["status_cancelled"].as_str().into();
        }
        if self.cancelling {
            let pending = self.status == "submitting"
                || self.cancel_error.is_some()
                || matches!(
                    self.contact,
                    Some(
                        crate::store::Contact::Unreachable { .. }
                            | crate::store::Contact::NeedsAuth { .. }
                            | crate::store::Contact::Unreconciled { .. }
                    )
                );
            let key = if pending {
                "status_cancellation_pending"
            } else {
                "status_cancelling"
            };
            return LABELS[key].as_str().into();
        }
        self.status.as_str().into()
    }

    pub fn next_step(&self) -> Option<String> {
        use crate::store::Contact;
        if crate::store::is_terminal_status(&self.status) {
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

const TERMINAL_LOG_SCAN: u64 = 64 * 1024;

pub(crate) fn recent_log(data_dir: &std::path::Path, run_id: &str) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut read = Vec::new();
    let ranges = crate::commands::up::api_v2::kept_ranges(data_dir, run_id)?;
    let logs = data_dir.join("run-logs");
    let tail = logs.join(format!("{run_id}.tail.log"));
    let current = if let Some(range) = ranges.iter().max_by_key(|range| range.offset) {
        let file = std::fs::File::open(&range.file)?;
        Ok((file, range.file.clone(), range.len))
    } else if tail.exists() {
        let file = std::fs::File::open(&tail)?;
        let size = file.metadata()?.len();
        Ok((file, tail, size))
    } else {
        crate::jobs::ssh::service::logs::open_current(logs.join(format!("{run_id}.log")))
    };
    match current {
        Ok((mut file, _, size)) => {
            let start = size.saturating_sub(TERMINAL_LOG_SCAN);
            file.seek(SeekFrom::Start(start))?;
            read.resize(usize::try_from(size - start)?, 0);
            file.read_exact(&mut read)?;
        }
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
        Err(error) => return Err(error),
    }
    let first_character = read
        .iter()
        .position(|byte| byte & 0xc0 != 0x80)
        .unwrap_or(read.len());
    Ok(String::from_utf8_lossy(&read[first_character..]).into_owned())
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

pub(crate) mod checkout_hint;
pub(crate) mod local_plane;
