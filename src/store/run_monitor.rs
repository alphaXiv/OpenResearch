use super::*;

impl Store {
    /// The rules the run was launched with, as frozen then.
    pub(crate) fn run_monitor_config(&self, run_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT monitor_config_json FROM runs WHERE id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// The experiment's run monitor settings as stored, `None` when none were set.
    pub(crate) fn run_monitor_json(&self, experiment: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT run_monitor_json FROM local_experiments WHERE id = ?1",
                [experiment],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    pub(crate) fn run_patterns(&self, run: &str) -> Result<orx_signals::Config> {
        let settings: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT r.experiment_id, e.run_monitor_json FROM runs r
                 LEFT JOIN local_experiments e ON e.id = r.experiment_id WHERE r.id = ?1",
                [run],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match settings {
            Some((experiment, raw)) => {
                crate::engine::view::stored_patterns(&experiment, raw.as_deref())
            }
            None => Ok(orx_signals::Config::default()),
        }
    }

    /// Rewrites the experiment's run monitor settings with `patch` under the write lock, unless
    /// they changed since the writer read them as `expected`. Returns what is stored now, or
    /// `None` on such a change.
    pub(crate) fn patch_run_monitor_json(
        &self,
        experiment: &str,
        expected: &str,
        patch: impl FnOnce(Option<&str>) -> Result<String>,
    ) -> Result<Option<String>> {
        let tx = self.begin_immediate()?;
        let current = self.run_monitor_json(experiment)?;
        if crate::engine::view::etag(current.as_deref()) != expected {
            return Ok(None);
        }
        let next = patch(current.as_deref())?;
        tx.execute(
            "UPDATE local_experiments SET run_monitor_json = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1",
            params![experiment, next, now_ms()],
        )?;
        let desired = crate::engine::view::stored_patterns(experiment, Some(&next))?;
        if !crate::engine::view::stored_patterns(experiment, current.as_deref())
            .is_ok_and(|old| old == desired)
        {
            tx.execute(
                "INSERT INTO signal_collections (run_id, done, refold)
                 SELECT id, 1, 1 FROM runs WHERE experiment_id = ?1
                   AND status IN ('done', 'failed', 'cancelled', 'lost')
                   AND json_type(CASE WHEN json_valid(backend_json) THEN backend_json END, '$.jobId') = 'text'
                 ON CONFLICT(run_id) DO UPDATE SET refold = 1, attempts = 0, next_attempt_at = 0",
                [experiment],
            )?;
        }
        tx.commit()?;
        Ok(Some(next))
    }

    /// The run's monitor state as stored: `None` when nothing was published yet.
    pub(crate) fn run_monitor_state(&self, run_id: &str) -> Result<Option<serde_json::Value>> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT state_json FROM run_monitor_state WHERE run_id = ?1",
                [run_id],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|text| {
            serde_json::from_str(&text)
                .map_err(|e| anyhow!("Run {run_id}'s monitor state is unreadable: {e}"))
        })
        .transpose()
    }

    /// Advances the published pointer by one revision, preserving the other monitor state.
    pub(crate) fn set_run_monitor_published(
        &self,
        run_id: &str,
        published: &serde_json::Value,
    ) -> Result<bool> {
        let tx = self.begin_immediate()?;
        let mut state = match self.run_monitor_state(run_id)? {
            Some(serde_json::Value::Object(state)) => state,
            _ => serde_json::Map::new(),
        };
        let rev = state
            .get("published")
            .and_then(|pointer| pointer["summary"]["rev"].as_u64())
            .unwrap_or_default();
        let predecessor = published["summary"]["rev"]
            .as_u64()
            .and_then(|rev| rev.checked_sub(1));
        if predecessor != Some(rev) {
            return Ok(false);
        }

        state.insert("published".into(), published.clone());
        tx.execute(
            "INSERT INTO run_monitor_state (run_id, state_json) VALUES (?1, ?2)
             ON CONFLICT(run_id) DO UPDATE SET state_json = excluded.state_json",
            params![run_id, serde_json::Value::Object(state).to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Records the rule counts with any Ask flags or the winning Stop under the run's
    /// cancel lock. Returns when the rule's cancel was accepted.
    pub(crate) fn record_rules(
        &self,
        run: &StoredRun,
        counts: &serde_json::Value,
        flags: &[NewFlag],
        stop: Option<(&str, &StopContext)>,
        fresh: impl FnOnce(Option<&str>) -> Result<bool>,
    ) -> Result<Option<i64>> {
        let settings = self.run_monitor_json(&run.experiment_id)?;
        if !fresh(settings.as_deref())? {
            return Ok(None);
        }

        let run_id = &run.id;
        let mut lock = stop
            .map(|_| open_lifecycle_lock_at(&self.run_lock_path(CANCEL_LOCK, run_id)?))
            .transpose()?;
        let _guard = lock.as_mut().map(|lock| lock.write()).transpose()?;
        let tx = self.begin_immediate()?;
        let contact = tx
            .query_row(
                "SELECT contact FROM runs WHERE id = ?1 AND status = 'running'
             AND cancel_requested = 0 AND cancel_accepted_at IS NULL",
                [run_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        let Some(contact) = contact else {
            return Ok(None);
        };
        if contact
            .as_deref()
            .map(serde_json::from_str::<Contact>)
            .transpose()?
            .is_some_and(|contact| contact != Contact::Live)
            || self.run_monitor_json(&run.experiment_id)? != settings
        {
            return Ok(None);
        }
        let now = now_ms();
        let accepted = match stop {
            Some((reason, stop)) => {
                self.accept_run_stop_locked(run_id, Some(reason), Some(stop))?
            }
            None => None,
        };
        let mut state = match self.run_monitor_state(run_id)? {
            Some(serde_json::Value::Object(state)) => state,
            _ => serde_json::Map::new(),
        };
        state.insert("ruleState".into(), counts.clone());
        tx.execute(
            "INSERT INTO run_monitor_state (run_id, state_json) VALUES (?1, ?2)
             ON CONFLICT(run_id) DO UPDATE SET state_json = excluded.state_json",
            params![run_id, serde_json::Value::Object(state).to_string()],
        )?;
        self.append_flags(flags, now)?;
        tx.commit()?;
        Ok(accepted)
    }

    /// Records the agent turn repairing the run's experiment after the run stopped.
    pub(crate) fn record_revision(&self, run_id: &str, turn: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        let now = now_ms();
        let body = serde_json::json!({"turnId": turn});
        tx.execute(
            "INSERT INTO run_monitor_events (run_id, seq, kind, created_at, body_json)
             VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM run_monitor_events WHERE run_id = ?1),
                     'revision', ?2, ?3)",
            params![run_id, now, body.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Whether the agent is repairing the run's experiment after it stopped: its latest
    /// revision's turn is still going and no run of the experiment started since.
    pub(crate) fn run_revising(&self, run: &StoredRun) -> Result<bool> {
        if run.status != "cancelled" {
            return Ok(false);
        }
        let revision: Option<String> = self
            .conn
            .query_row(
                "SELECT body_json FROM run_monitor_events WHERE run_id = ?1 AND kind = 'revision'
                 ORDER BY seq DESC LIMIT 1",
                [&run.id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(revision) = revision else {
            return Ok(false);
        };
        let revision: serde_json::Value = serde_json::from_str(&revision)
            .map_err(|e| anyhow!("Run {}'s revision is unreadable: {e}", run.id))?;
        let turn = revision["turnId"].as_str().unwrap_or_default();
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_turns WHERE id = ?1
                             AND state IN ('preparing', 'retrying', 'running'))
                    AND NOT EXISTS(SELECT 1 FROM runs WHERE experiment_id = ?2 AND id != ?3
                                     AND created_at >= ?4)",
            params![turn, run.experiment_id, run.id, run.created_at],
            |row| row.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    /// A stopped run is revising while the turn that said so goes on and no run of its
    /// experiment starts after it, and at no other time.
    #[test]
    fn a_revision_lasts_its_turn_and_ends_at_the_next_run() {
        let dir = std::env::temp_dir().join(format!("orx-revising-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        let mut run = run_fixture("stopped", "cancelled", None);
        run.created_at = 10;
        store.upsert_run(&run).unwrap();
        assert!(!store.run_revising(&run).unwrap());
        store.put_chat_turn("chat_1", "turn_1", "running", 20);
        assert_eq!(
            store.active_chat_turn("chat_1").unwrap().as_deref(),
            Some("turn_1")
        );
        assert_eq!(store.active_chat_turn("chat_2").unwrap(), None);
        store.record_revision("stopped", "turn_1").unwrap();
        assert!(store.run_revising(&run).unwrap());

        let mut live = run.clone();
        live.status = "running".into();
        assert!(
            !store.run_revising(&live).unwrap(),
            "only a stopped run is revised"
        );

        store
            .conn
            .execute(
                "UPDATE chat_turns SET state = 'completed' WHERE id = 'turn_1'",
                [],
            )
            .unwrap();
        assert!(
            !store.run_revising(&run).unwrap(),
            "the turn ended without a run"
        );

        store.put_chat_turn("chat_1", "turn_2", "running", 30);
        store.record_revision("stopped", "turn_2").unwrap();
        assert!(store.run_revising(&run).unwrap());
        let mut next = run_fixture("next", "starting", None);
        next.created_at = 40;
        store.upsert_run(&next).unwrap();
        assert!(!store.run_revising(&run).unwrap(), "the next run started");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_monitor_publication_cannot_replace_a_newer_pointer() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-monitor-predecessor").unwrap();
        let first = Store::open_at(dir.path().to_path_buf()).unwrap();
        let second = Store::open_at(dir.path().to_path_buf()).unwrap();
        let initial = serde_json::json!({"summary": {"rev": 1}});
        let old = serde_json::json!({"summary": {"rev": 2}, "hash": "old"});
        let new = serde_json::json!({"summary": {"rev": 2}, "hash": "new"});
        assert!(first.set_run_monitor_published("run", &initial).unwrap());
        assert!(second.set_run_monitor_published("run", &new).unwrap());

        assert!(!first.set_run_monitor_published("run", &old).unwrap());
        assert_eq!(
            first.run_monitor_state("run").unwrap().unwrap()["published"],
            new
        );
    }

    #[test]
    fn run_monitor_state_goes_with_its_run() {
        let dir = std::env::temp_dir().join(format!("orx-store-monitor-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .set_run_monitor_published("gone", &serde_json::json!({"summary": {"rev": 1}}))
            .unwrap();
        // An old orx's delete knows nothing of monitors.
        store
            .conn
            .execute("DELETE FROM runs WHERE id = 'gone'", [])
            .unwrap();
        store
            .conn
            .execute("INSERT INTO runs (id, experiment_id, project_id, status, backend_json, created_at, updated_at) VALUES ('gone', 'e', 'p', 'done', '{}', 1, 1)", [])
            .unwrap();
        store
            .conn
            .execute("DELETE FROM runs WHERE id = 'gone'", [])
            .unwrap();
        assert!(store.run_monitor_state("gone").unwrap().is_none());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
