use std::collections::BTreeSet;

use crate::db::*;
use crate::Runs;
use serde::de::DeserializeOwned;
use store::{EngineRunState, LocalExperiment, Store, StoredRun};
use system::error::Result;

impl Runs {
    pub fn billed_runs<Q: DeserializeOwned + 'static>(
        store: &Store,
        backends: &[&str],
        since: i64,
        chat: Option<&str>,
    ) -> Result<Vec<BilledRun<Q>>> {
        RunsDb(store).billed_runs::<Q>(backends, since, chat)
    }

    pub fn chat_active_runs(store: &Store) -> Result<Vec<(String, StoredRun)>> {
        RunsDb(store).chat_active_runs()
    }

    pub fn chat_shown_runs(store: &Store) -> Result<Vec<StoredChatShownRun>> {
        RunsDb(store).chat_shown_runs()
    }

    pub fn cleanup_deleted_run_artifacts(
        store: &Store,
        runs: &[StoredRun],
        noun: &str,
    ) -> Result<()> {
        RunsDb(store).cleanup_deleted_run_artifacts(runs, noun)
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

    pub fn defer_remote_cleanup(
        store: &Store,
        run_id: &str,
        deleted: bool,
        error: &str,
    ) -> Result<()> {
        RunsDb(store).defer_remote_cleanup(run_id, deleted, error)
    }

    pub fn delete_project_runs(store: &Store, project_id: &str) -> Result<()> {
        RunsDb(store).delete_project_runs(project_id)
    }

    pub fn dismiss_chat_run(store: &Store, session_id: &str, run_id: &str) -> Result<RunDismissal> {
        RunsDb(store).dismiss_chat_run(session_id, run_id)
    }

    pub fn dismiss_run_notices(store: &Store, run_id: &str, chat: &str, now: i64) -> Result<()> {
        RunsDb(store).dismiss_run_notices(run_id, chat, now)
    }

    pub fn due_remote_cleanups(store: &Store, limit: usize) -> Result<Vec<RemoteCleanup>> {
        RunsDb(store).due_remote_cleanups(limit)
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

    pub fn expire_run_notice_batches(store: &Store, now: i64) -> Result<()> {
        RunsDb(store).expire_run_notice_batches(now)
    }

    pub fn finish_remote_cleanup(store: &Store, run_id: &str, deleted: bool) -> Result<()> {
        RunsDb(store).finish_remote_cleanup(run_id, deleted)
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

    pub fn insert_local_experiment(store: &Store, e: &LocalExperiment) -> Result<()> {
        RunsDb(store).insert_local_experiment(e)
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

    pub fn list_engine_runs(store: &Store) -> Result<Vec<StoredRun>> {
        RunsDb(store).list_engine_runs()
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

    pub fn local_day(store: &Store, now: i64, offset: i64) -> Result<(String, i64)> {
        RunsDb(store).local_day(now, offset)
    }

    pub fn mark_run_notice_batch_delivered(
        store: &Store,
        chat_session_id: &str,
        client_turn_id: &str,
        delivered_at: i64,
    ) -> Result<()> {
        RunsDb(store).mark_run_notice_batch_delivered(chat_session_id, client_turn_id, delivered_at)
    }

    pub fn pending_run_notice_sessions(store: &Store) -> Result<Vec<String>> {
        RunsDb(store).pending_run_notice_sessions()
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

    pub fn remote_cleanup_eligible(store: &Store, run_id: &str, deleted: bool) -> Result<bool> {
        RunsDb(store).remote_cleanup_eligible(run_id, deleted)
    }

    pub fn retire_unadmitted_flag_wakes(store: &Store, now: i64) -> Result<()> {
        RunsDb(store).retire_unadmitted_flag_wakes(now)
    }

    pub fn retire_unconfirmed_flag_wakes(
        store: &Store,
        chat: Option<&str>,
        now: i64,
    ) -> Result<BTreeSet<String>> {
        RunsDb(store).retire_unconfirmed_flag_wakes(chat, now)
    }

    pub fn run_followers(store: &Store, run_id: &str) -> Result<Vec<String>> {
        RunsDb(store).run_followers(run_id)
    }

    pub fn run_notice_batch(store: &Store, chat_session_id: &str) -> Result<Vec<RunNotice>> {
        RunsDb(store).run_notice_batch(chat_session_id)
    }

    pub fn spent_samples(store: &Store, from: i64, to: i64) -> Result<Vec<SpentSample>> {
        RunsDb(store).spent_samples(from, to)
    }

    pub fn while_deleting(
        store: &Store,
        leases: &system::lease::Leases,
        noun: &str,
        delete: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        RunsDb(store).while_deleting(leases, noun, delete)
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

    pub fn flag_wake_runs_for_turn(store: &Store, turn_id: &str) -> Result<Vec<String>> {
        RunsDb(store).flag_wake_runs_for_turn(turn_id)
    }
}
