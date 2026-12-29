use std::collections::{BTreeSet, HashMap, HashSet};

use api::{not_found, ApiError, StatusCode};
use compute::StoredRun;
use serde::Serialize;
use store::{LocalExperiment, Store};
use system::error::Result;
use system::now_ms;

use crate::db::{RunDismissal, RunNotice, RunsDb, StopContext};
use crate::run::ApiRun;
use crate::watch::ChatWatchSummary;
use crate::Runs;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatActiveRun {
    session_id: String,
    run: ApiRun,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    experiment_name: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatShownRun {
    pub session_id: String,
    #[serde(skip)]
    #[schemars(skip)]
    pub owner: Option<String>,
    pub run: ApiRun,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub experiment_name: Option<String>,
    pub experiment_slug: String,
    pub run_no: i64,
    pub run_count: i64,
    #[schemars(schema_with = "system::schema::nullable::<ChatWatchSummary>")]
    watch: Option<ChatWatchSummary>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatShownRunList {
    pub runs: Vec<ChatShownRun>,
    failed_sessions: BTreeSet<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionExperimentRow {
    experiment: LocalExperiment,
    project_name: String,
    #[schemars(schema_with = "system::schema::nullable::<SessionCurrentRun>")]
    current_run: Option<SessionCurrentRun>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionCurrentRun {
    #[serde(flatten)]
    run: ApiRun,
    cancel_requested: bool,
    #[serde(skip_serializing_if = "Option::is_some")]
    #[schemars(skip)]
    ended_at: Option<i64>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SessionExperiments {
    experiments: Vec<SessionExperimentRow>,
}

pub enum NoticeOutcome<'a> {
    Delivered,
    Failed { reason: &'a str, permanent: bool },
}

impl Runs {
    pub fn chat_active_runs(&self, store: &Store) -> Result<Vec<ChatActiveRun>> {
        let mut rows = Vec::new();
        for (session_id, run) in RunsDb(store).chat_active_runs()? {
            let experiment_name = RunsDb(store)
                .get_local_experiment(&run.experiment_id)?
                .map(|experiment| experiment.display_name().to_string());
            rows.push(ChatActiveRun {
                session_id,
                run: self.api_run(store, &run)?,
                experiment_name,
            });
        }
        Ok(rows)
    }

    pub fn chats_with_active_runs(store: &Store) -> Result<HashSet<String>> {
        Ok(RunsDb(store)
            .chat_active_runs()?
            .into_iter()
            .map(|(chat, _)| chat)
            .collect())
    }

    pub fn chats_with_pending_notices(store: &Store) -> Result<HashSet<String>> {
        Ok(RunsDb(store)
            .pending_run_notice_sessions()?
            .into_iter()
            .collect())
    }

    pub fn shown_runs(&self, store: &Store) -> Result<ChatShownRunList> {
        let owners = self.owners;
        let mut failed_sessions = BTreeSet::new();
        let mut watched = HashMap::new();
        let mut runs = Vec::new();
        for item in RunsDb(store).chat_shown_runs(owners)? {
            let run = match self.api_run(store, &item.run) {
                Ok(run) => run,
                Err(error) => {
                    eprintln!(
                        "orx up: could not show run {} above the composer: {error:#}",
                        item.run.id
                    );
                    failed_sessions.insert(item.session_id);
                    continue;
                }
            };
            runs.push(ChatShownRun {
                session_id: item.session_id,
                owner: item.run.chat_session_id,
                run,
                experiment_name: item.experiment_name,
                experiment_slug: item.experiment_slug,
                run_no: item.run_no,
                run_count: item.run_count,
                watch: None,
            });
        }
        for row in &mut runs {
            let watch = watched.entry(row.session_id.clone()).or_insert_with(|| {
                crate::watch::chat_summary(store, &row.session_id).unwrap_or_else(|error| {
                    eprintln!(
                        "orx up: could not read chat {}'s watcher summary: {error:#}",
                        row.session_id
                    );
                    None
                })
            });
            row.watch = watch.clone();
        }
        Ok(ChatShownRunList {
            runs,
            failed_sessions,
        })
    }

    pub fn dismiss_shown(
        owners: store::Owners,
        store: &Store,
        session_id: &str,
        run_id: &str,
        confirm_unconfirmed: bool,
    ) -> std::result::Result<(), ApiError> {
        if owners.chats.get_chat_session(store, session_id)?.is_none() {
            return Err(not_found("chat"));
        }
        crate::resolve::resolve_run(store, run_id)?;
        match RunsDb(store).dismiss_chat_run(owners, session_id, run_id, confirm_unconfirmed)? {
            RunDismissal::Dismissed => Ok(()),
            RunDismissal::NotAssociated => Err(not_found("run in this chat")),
            RunDismissal::Refused(reason) => Err(ApiError(StatusCode::CONFLICT, reason.into())),
        }
    }

    pub fn session_experiments(
        &self,
        store: &Store,
        session_id: &str,
    ) -> std::result::Result<SessionExperiments, ApiError> {
        let owners = self.owners;
        owners
            .chats
            .get_chat_session(store, session_id)?
            .ok_or_else(|| not_found("chat session"))?;
        let experiments = RunsDb(store)
            .list_experiments_by_chat_session(session_id)?
            .into_iter()
            .map(|row| {
                let current_run = row
                    .current_run
                    .map(|run| {
                        Ok::<_, system::error::Error>(SessionCurrentRun {
                            run: self.api_run(store, &run)?,
                            cancel_requested: run.cancel_requested,
                            ended_at: run.ended_at,
                        })
                    })
                    .transpose()?;

                Ok(SessionExperimentRow {
                    experiment: row.experiment,
                    project_name: row.project_name,
                    current_run,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        Ok(SessionExperiments { experiments })
    }

    pub async fn cancel_all(
        &self,
        runs: Vec<(Option<String>, StoredRun)>,
        reason: &str,
        stop: Option<&StopContext>,
    ) -> Result<Vec<String>> {
        let owners = self.owners;
        let mut cancelled = Vec::new();
        let mut failures = Vec::new();
        for (chat, run) in runs {
            match self.cancel(&run, reason, stop).await {
                Ok(()) => cancelled.extend(chat.map(|chat| (chat, run.id))),
                Err(error) => failures.push(format!("{}: {error:#}", run.id)),
            }
        }
        if !cancelled.is_empty() {
            let store = Store::open()?;
            for (chat, run_id) in &cancelled {
                RunsDb(&store).dismiss_run_notices(owners, run_id, chat, now_ms())?;
            }
        }
        Ok(failures)
    }

    pub fn notice_batch(
        owners: store::Owners,
        store: &Store,
        chat: &str,
    ) -> Result<Option<Vec<RunNotice>>> {
        let notices = RunsDb(store).run_notice_batch(owners, chat)?;
        Ok((!notices.is_empty()).then_some(notices))
    }

    pub fn settle_notices(
        store: &Store,
        chat: &str,
        client_turn_id: &str,
        outcome: NoticeOutcome,
        now: i64,
    ) -> Result<Option<i64>> {
        match outcome {
            NoticeOutcome::Delivered => {
                RunsDb(store).mark_run_notice_batch_delivered(chat, client_turn_id, now)?;
                Ok(None)
            }
            NoticeOutcome::Failed { reason, permanent } => RunsDb(store).record_run_notice_failure(
                chat,
                client_turn_id,
                reason,
                permanent,
                now,
            ),
        }
    }

    pub fn notice_chats(&self, store: &Store, now: i64) -> Result<Vec<String>> {
        let owners = self.owners;
        RunsDb(store).expire_run_notice_batches(now)?;
        RunsDb(store).retire_unadmitted_flag_wakes(owners, now)?;
        for run in RunsDb(store).retire_unconfirmed_flag_wakes(None, now)? {
            self.flag_changed(run);
        }
        if let Err(error) =
            crate::flags::follow_up_flags(owners, store, now, |run| self.flag_changed(run))
        {
            eprintln!("orx up: run notices: following up flags: {error:#}");
        }
        RunsDb(store).pending_run_notice_sessions()
    }

    pub fn flag_wake_accepted(&self, turn_id: &str) {
        match Store::open().and_then(|store| RunsDb(&store).flag_wake_runs_for_turn(turn_id)) {
            Ok(runs) => runs
                .into_iter()
                .for_each(|run_id| self.flag_changed(run_id)),
            Err(error) => {
                eprintln!("orx up: could not refresh flags for turn {turn_id}: {error:#}")
            }
        }
    }
}
