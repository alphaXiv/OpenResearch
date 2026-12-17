use crate::db::*;
use crate::Runs;
use store::{EngineRunState, LocalExperiment, Store, StoredRun};
use system::error::Result;

impl Runs {
    pub fn metered_runs(store: &Store, chat: &str, since: i64) -> Result<Vec<StoredRun>> {
        let mut active = Vec::new();
        for run in RunsDb(store).billed_runs::<compute::backend::Quote>(
            &compute::handle::BILLED,
            since,
            Some(chat),
        )? {
            if run.finished || run.created_at < since {
                continue;
            }
            if let Some(run) = RunsDb(store).get_run(&run.id)? {
                active.push(run);
            }
        }
        Ok(active)
    }

    pub fn chat_active_runs(store: &Store) -> Result<Vec<(String, StoredRun)>> {
        RunsDb(store).chat_active_runs()
    }

    pub fn chat_shown_runs(store: &Store) -> Result<Vec<StoredChatShownRun>> {
        RunsDb(store).chat_shown_runs()
    }

    pub fn cleanup_orphaned_run_artifacts(
        store: &Store,
        leases: &system::lease::Leases,
    ) -> Result<OrphanPass> {
        RunsDb(store).cleanup_orphaned_run_artifacts(leases)
    }

    pub fn create_local_experiment(store: &Store, e: &LocalExperiment) -> Result<()> {
        RunsDb(store).create_local_experiment(e)
    }

    pub fn dismiss_chat_run(store: &Store, session_id: &str, run_id: &str) -> Result<RunDismissal> {
        RunsDb(store).dismiss_chat_run(session_id, run_id)
    }

    pub fn dismiss_run_notices(store: &Store, run_id: &str, chat: &str, now: i64) -> Result<()> {
        RunsDb(store).dismiss_run_notices(run_id, chat, now)
    }

    pub fn engine_run_state(store: &Store, run_id: &str) -> Result<Option<EngineRunState>> {
        RunsDb(store).engine_run_state(run_id)
    }

    pub fn experiment_monitor_settings(
        store: &Store,
        experiment: &str,
    ) -> Result<Option<serde_json::Value>> {
        RunsDb(store).experiment_monitor_settings(experiment)
    }

    pub fn get_local_experiment(store: &Store, id: &str) -> Result<Option<LocalExperiment>> {
        RunsDb(store).get_local_experiment(id)
    }

    pub fn get_run(store: &Store, run_id: &str) -> Result<Option<StoredRun>> {
        RunsDb(store).get_run(run_id)
    }

    pub fn has_unsent_run_notices(store: &Store) -> Result<bool> {
        RunsDb(store).has_unsent_run_notices()
    }

    pub fn insert_run(store: &Store, run: &StoredRun) -> Result<()> {
        RunsDb(store).insert_run(run)
    }

    pub fn insert_run_notice(
        store: &Store,
        run_id: &str,
        chat_session_id: &str,
        kind: &str,
        dedupe: &str,
        body: &str,
        created_at: i64,
    ) -> Result<bool> {
        RunsDb(store).insert_run_notice(run_id, chat_session_id, kind, dedupe, body, created_at)
    }

    pub fn list_active_runs(store: &Store) -> Result<Vec<StoredRun>> {
        RunsDb(store).list_active_runs()
    }

    pub fn list_experiments_by_chat_session(
        store: &Store,
        session_id: &str,
    ) -> Result<Vec<SessionExperiment>> {
        RunsDb(store).list_experiments_by_chat_session(session_id)
    }

    pub fn list_runs(store: &Store, limit: usize) -> Result<Vec<StoredRun>> {
        RunsDb(store).list_runs(limit)
    }

    pub fn list_runs_by_experiment(store: &Store, experiment_id: &str) -> Result<Vec<StoredRun>> {
        RunsDb(store).list_runs_by_experiment(experiment_id)
    }

    pub fn list_runs_by_project(store: &Store, project_id: &str) -> Result<Vec<StoredRun>> {
        RunsDb(store).list_runs_by_project(project_id)
    }

    pub fn mark_run_notice_batch_delivered(
        store: &Store,
        chat_session_id: &str,
        client_turn_id: &str,
        delivered_at: i64,
    ) -> Result<()> {
        RunsDb(store).mark_run_notice_batch_delivered(chat_session_id, client_turn_id, delivered_at)
    }

    pub fn pending_work(
        store: &Store,
        working: &[String],
        sessions: Vec<system::holds::PendingSession>,
    ) -> Result<PendingWork> {
        RunsDb(store).pending_work(working, sessions)
    }

    pub fn record_run_notice_failure(
        store: &Store,
        chat: &str,
        client_turn_id: &str,
        reason: &str,
        permanent: bool,
        now: i64,
    ) -> Result<Option<i64>> {
        RunsDb(store).record_run_notice_failure(chat, client_turn_id, reason, permanent, now)
    }

    pub fn record_watch_auth_refusal(
        store: &Store,
        harness: &str,
        profile: Option<&str>,
        revision: &str,
    ) -> Result<()> {
        RunsDb(store).record_watch_auth_refusal(harness, profile, revision)
    }

    pub fn run_followers(store: &Store, run_id: &str) -> Result<Vec<String>> {
        RunsDb(store).run_followers(run_id)
    }

    pub fn run_notice_batch(store: &Store, chat_session_id: &str) -> Result<Vec<RunNotice>> {
        RunsDb(store).run_notice_batch(chat_session_id)
    }

    pub fn with_run_artifacts_shared<T>(store: &Store, f: impl FnOnce() -> Result<T>) -> Result<T> {
        RunsDb(store).with_run_artifacts_shared(f)
    }

    pub fn admit_flag_wakes(
        store: &Store,
        chat: &str,
        turn: &str,
        now: i64,
    ) -> Result<Vec<String>> {
        RunsDb(store).admit_flag_wakes(chat, turn, now)
    }

    pub fn reattach_flag_wakes(
        store: &Store,
        chat: &str,
        previous: &str,
        recovery: &str,
    ) -> Result<()> {
        RunsDb(store).reattach_flag_wakes(chat, previous, recovery)
    }

    pub fn notice_chats(&self, store: &Store, now: i64) -> Result<Vec<String>> {
        RunsDb(store).expire_run_notice_batches(now)?;
        RunsDb(store).retire_unadmitted_flag_wakes(now)?;
        for run in RunsDb(store).retire_unconfirmed_flag_wakes(None, now)? {
            self.flag_changed(run);
        }
        if let Err(error) = crate::flags::follow_up_flags(store, now, |run| self.flag_changed(run))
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

    pub fn delete_project<T>(
        store: &Store,
        leases: &system::lease::Leases,
        id: &str,
        purge: impl FnOnce() -> Result<()>,
        rows: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        RunsDb(store).while_deleting(leases, "project", || {
            RunsDb(store).cleanup_deleted_run_artifacts(
                &RunsDb(store).list_runs_by_project(id)?,
                "project",
            )?;
            purge()?;
            // A deferred read-to-write upgrade can skip SQLite's busy timeout.
            let tx = store.begin_immediate()?;
            let deleted = rows()?;
            RunsDb(store).delete_project_runs(id)?;
            projects::delete_row(store, id)?;
            tx.commit()?;
            Ok(deleted)
        })
    }

    pub fn copy_project(
        store: &Store,
        experiments: &[LocalExperiment],
        run: &StoredRun,
    ) -> Result<()> {
        for experiment in experiments {
            RunsDb(store).insert_local_experiment(experiment)?;
        }
        RunsDb(store).insert_run(run)
    }
}
