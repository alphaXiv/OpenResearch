pub use crate::db::adopt_legacy_notices;
use crate::db::NoticeTarget;
use std::time::Duration;

use super::bus::RunEvent;
use super::{handle_of, phase_of, Backend, ByteRange, Engine, LogFile, LogPage, WatchedRun};
use crate::db::RunsDb;
use crate::db::{StopBy, NOTIFY};
use compute::{NotifyCursor, StoredRun};
use store::Store;
use system::error::{anyhow, Result};
use system::now_ms;

const NOTIFY_INTERVAL: Duration = Duration::from_secs(10 * 60);
const NOTIFY_BYTES: u64 = 4 * 1024;

const TERMINAL_LOG_BYTES: u64 = 4 * 1024;

const TERMINAL_LOG_SCAN: u64 = 64 * 1024;

const TERMINAL_LOG_LINES: usize = 40;

impl Engine {
    fn notify_window_open(&self, run_id: &str) -> Result<bool> {
        let interval = i64::try_from(NOTIFY_INTERVAL.as_millis())?;
        let last = RunsDb(&self.store()).last_notice_at(run_id, NOTIFY)?;
        Ok(last.is_none_or(|last| self.clock.wall_ms() - last >= interval))
    }

    pub fn notify_due(&self) -> Result<Vec<String>> {
        let pending: Vec<String> = self.memory().notify.keys().cloned().collect();
        let mut due = Vec::new();
        for run_id in pending {
            if self.notify_window_open(&run_id)? {
                due.push(run_id);
            }
        }
        Ok(due)
    }

    pub async fn deliver_notify(&self, backend: &dyn Backend, run_id: &str) -> Result<bool> {
        self.read_notify(backend, run_id, false).await
    }

    pub(super) async fn read_notify(
        &self,
        backend: &dyn Backend,
        run_id: &str,
        exit_observed: bool,
    ) -> Result<bool> {
        let owners = self.owners;
        let Some(_gate) = self.try_gate(run_id) else {
            return Ok(false);
        };
        let (run, state) = self.load(run_id)?;
        let terminal = exit_observed || phase_of(&run)?.is_terminal();
        if !terminal {
            if !self.notify_window_open(run_id)? {
                return Ok(false);
            }
            super::locks::hold(run_id);
        }
        let Some(handle) = handle_of(&run) else {
            return Ok(true);
        };
        let reported = self.memory().notify.get(run_id).copied();
        if !terminal && reported.is_none() {
            return Ok(false);
        }
        let watched = WatchedRun {
            id: run.id.clone(),
            handle,
        };
        let mut len = if terminal {
            match backend
                .read_log(
                    &watched,
                    LogFile::Notify,
                    ByteRange {
                        start: u64::MAX - 1,
                        end: u64::MAX,
                    },
                    None,
                )
                .await
            {
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::Unsupported) =>
                {
                    return Ok(true)
                }
                Err(error) => return Err(error),
                Ok(LogPage::Reset { info: Some(info) }) => info.len,
                Ok(LogPage::Reset { info: None }) => {
                    self.memory().notify.remove(run_id);
                    return Ok(true);
                }
                Ok(LogPage::Data { .. }) => {
                    return Err(anyhow!("The host answered a notify length probe with data"))
                }
            }
        } else {
            reported.unwrap()
        };
        let tail = |from: u64, end: u64| ByteRange {
            start: from.max(end.saturating_sub(NOTIFY_BYTES)),
            end,
        };

        let old = state.notify_cursor;
        let continued = old.as_ref().filter(|cursor| cursor.offset <= len);
        let mut offset = continued.map_or(0, |cursor| cursor.offset);
        let mut same_file = continued.is_some();
        let ident = continued.map(|cursor| &cursor.ident);
        let mut page = backend
            .read_log(&watched, LogFile::Notify, tail(offset, len), ident)
            .await?;
        if let LogPage::Reset { info } = page {
            let Some(info) = info else {
                self.memory().notify.remove(run_id);
                return Ok(true);
            };
            (offset, same_file) = (0, false);
            len = info.len;
            page = backend
                .read_log(
                    &watched,
                    LogFile::Notify,
                    tail(0, info.len),
                    Some(&info.ident),
                )
                .await?;
        }
        let LogPage::Data {
            ident,
            start,
            bytes,
            eof,
            ..
        } = page
        else {
            return Err(anyhow!("The notify file changed during collection"));
        };
        let end = start + bytes.len() as u64;
        let generation = match &old {
            Some(old) if same_file => old.generation,
            Some(old) => old.generation + 1,
            None => 0,
        };
        let cursor = NotifyCursor {
            ident,
            offset: end,
            generation,
        };

        let mut chats = Vec::new();
        if old.as_ref() != Some(&cursor) {
            let omitted = start.saturating_sub(offset);
            let text = String::from_utf8_lossy(&bytes);
            let mut body = format!("[orx] Run `{run_id}` wrote to its notify file:\n{text}");
            if omitted > 0 {
                body.push_str(&format!(
                    "\n({omitted} earlier bytes omitted; see the file.)"
                ));
            }
            let now = self.clock.wall_ms();
            let dedupe = format!("{NOTIFY}:{generation}:{end}");
            let store = self.store();
            let tx = store.begin_immediate()?;
            RunsDb(&store).set_notify_cursor(run_id, &cursor)?;
            for chat in RunsDb(&store).run_followers(run_id)? {
                if !bytes.is_empty()
                    && RunsDb(&store).insert_run_notice(
                        owners,
                        NoticeTarget {
                            run: run_id,
                            chat: &chat,
                        },
                        NOTIFY,
                        &dedupe,
                        &body,
                        now,
                    )?
                {
                    chats.push(chat);
                }
            }
            tx.commit()?;
        }
        {
            let mut memory = self.memory();
            if memory
                .notify
                .get(run_id)
                .is_some_and(|pending| *pending == reported.unwrap_or(len) || *pending <= end)
            {
                memory.notify.remove(run_id);
            }
        }
        if !chats.is_empty() {
            self.bus.publish(RunEvent::Notices { chats });
        }
        Ok(end >= len && (!terminal || eof))
    }
}

pub(crate) struct TerminalEvidence {
    tail: String,
    last_error: Option<String>,
    signals: String,
}

pub fn terminal_notice_body(
    owners: store::Owners,
    store: &Store,
    run: &StoredRun,
) -> Result<String> {
    render_terminal_notice(store, run, terminal_evidence(owners, store, run)?)
}

pub(crate) fn terminal_evidence(
    owners: store::Owners,
    store: &Store,
    run: &StoredRun,
) -> Result<TerminalEvidence> {
    let log = recent_log(store.data_dir(), &run.id, TERMINAL_LOG_SCAN)?;
    let records = log
        .lines()
        .filter(|line| line.trim_start().starts_with("::orx::"))
        .count();
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| !line.trim_start().starts_with("::orx::"))
        .collect();
    let lines = &lines[lines.len().saturating_sub(TERMINAL_LOG_LINES)..];
    let mut tail = lines.join("\n");
    let mut start = tail
        .len()
        .saturating_sub(usize::try_from(TERMINAL_LOG_BYTES)?);
    while !tail.is_char_boundary(start) {
        start += 1;
    }
    tail.drain(..start);
    if records > 0 {
        tail.push_str(&format!(
            "\n({records} `::orx::` records left out. `orx logs {}` shows the log path and a tail preview.)",
            run.id
        ));
    }
    let mut signals = String::new();
    match crate::monitor::offline(owners, store, run, now_ms(), None) {
        Ok(monitor) => {
            let view = &monitor["view"];
            let names: std::collections::BTreeSet<_> = view["headline"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(
                    view["blocks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|block| {
                            block["chart"].as_array().into_iter().flatten().chain(
                                block["series"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|series| series.get("y")),
                            )
                        }),
                )
                .filter_map(serde_json::Value::as_str)
                .collect();
            if !names.is_empty() {
                signals.push_str("Last headline/chart values:\n");
            }
            for name in names {
                let latest = monitor["latest"].get(name);
                let point = monitor["series"][name]
                    .as_array()
                    .and_then(|points| points.last())
                    .and_then(|point| {
                        let value = if point[1].is_null() {
                            latest?
                                .as_str()
                                .filter(|value| matches!(*value, "NaN" | "Infinity" | "-Infinity"))?
                                .to_owned()
                        } else {
                            point[1].to_string()
                        };
                        Some((&point[0], value))
                    });
                if let Some((at, value)) = point {
                    let axis = monitor["x"]["name"].as_str().unwrap_or("step");
                    signals.push_str(&format!("{name} = {value} at {axis} {at}\n"));
                } else if let Some(value) = latest {
                    signals.push_str(&format!("{name} = {value} (step unavailable)\n"));
                } else if let Some(value) = monitor["rows"]
                    .as_object()
                    .into_iter()
                    .flat_map(|tables| tables.values())
                    .find_map(|rows| rows.as_array()?.iter().rev().find_map(|row| row.get(name)))
                {
                    signals.push_str(&format!("{name} = {value} (step unavailable)\n"));
                } else {
                    signals.push_str(&format!("{name}: no value reported\n"));
                }
            }
        }
        Err(error) => signals.push_str(&format!(
            "Headline/chart values could not be read: {error:#}\n"
        )),
    }
    Ok(TerminalEvidence {
        tail,
        last_error: crate::run::last_error(&log).map(str::to_owned),
        signals,
    })
}

pub(crate) fn render_terminal_notice(
    store: &Store,
    run: &StoredRun,
    evidence: TerminalEvidence,
) -> Result<String> {
    let code = run
        .exit_code
        .map(|code| code.to_string())
        .unwrap_or_else(|| "unavailable".into());
    let view = crate::run::Run::new(store, run, None)?;
    let duration = match (view.never_started(), run.ended_at) {
        (true, _) => "none, the run never started".into(),
        (false, Some(_)) => {
            format!("{} ms", crate::run::run_duration_ms(run, view.started_at))
        }
        (false, None) => "unavailable".into(),
    };
    let cancel_reason = run
        .cancel_reason
        .as_deref()
        .filter(|text| run.status == "cancelled" && !text.trim().is_empty());
    let result = run
        .result_markdown
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .map(|text| {
            if run.status == "failed" {
                crate::run::reason_words(text)
            } else {
                text.to_owned()
            }
        });
    let reason = match (cancel_reason, result) {
        (Some(cancel), Some(result)) => Some(format!("{cancel} {result}")),
        (None, None) if run.status == "failed" => evidence
            .last_error
            .map(|line| format!("Last error in the log: `{line}`")),
        (cancel, result) => cancel.map(str::to_owned).or(result),
    }
    .map_or_else(String::new, |reason| format!("Reason: {reason}\n"));
    let mut facts = String::new();
    if run.status == "cancelled" {
        let actor = match RunsDb(store).run_stop(&run.id) {
            Ok(Some(stop)) => match stop.by {
                StopBy::User => "the user".into(),
                StopBy::Agent => "the agent".into(),
                StopBy::Rule => format!(
                    "rule {}",
                    stop.rule
                        .as_ref()
                        .and_then(|rule| rule["name"].as_str())
                        .unwrap_or("(unnamed)")
                ),
            },
            Ok(None) => "unknown (no stop attribution was recorded)".into(),
            Err(error) => format!("unknown ({error:#})"),
        };
        facts.push_str(&format!("Stopped by: {actor}.\n"));
    }
    facts.push_str(&evidence.signals);
    let status = view.display_status();
    Ok(format!(
        "[orx] Run `{}` finished with status **{}**.\nExit code: {code}\nDuration: {duration}\n{reason}{facts}\nRecent log:\n{tail}",
        run.id, status,
        tail = evidence.tail,
    ))
}

pub(crate) fn recent_log(data_dir: &std::path::Path, run_id: &str, bytes: u64) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut read = Vec::new();
    let ranges = super::logs::kept_ranges(data_dir, run_id)?;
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
        remote::ssh::service::logs::open_current(logs.join(format!("{run_id}.log")))
    };
    match current {
        Ok((mut file, _, size)) => {
            let start = size.saturating_sub(bytes);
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
