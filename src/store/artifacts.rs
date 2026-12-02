use super::*;

pub fn log_path(data_dir: &Path, run_id: &str) -> PathBuf {
    // Sanitize the id so malformed local data cannot escape the log directory.
    let safe: String = run_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    data_dir.join("run-logs").join(format!("{safe}.log"))
}

/// How long submission and project deletion wait out each other or an orphan scan before failing as busy.
pub(crate) const RUN_ARTIFACTS_WAIT: Duration = Duration::from_secs(60);

pub(crate) const RUN_ARTIFACTS_POLL: Duration = Duration::from_millis(250);

/// Bounds removal time per orphan pass; classification is unbudgeted but cheap for finished runs.
const ORPHAN_PASS_BUDGET: Duration = Duration::from_secs(5);

/// Finished runs older than each project's newest few lose their rebuildable environments
/// (local runs) or their remote dirs (SSH and Slurm runs).
const FULL_RUNS_PER_PROJECT: i64 = 3;

/// Uploads are written before the message naming them, so the sweep spares recent files.
const CHAT_ATTACHMENT_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

/// A harness writes its session before orx records the id, so the sweep spares recent ones.
const NATIVE_SESSION_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

/// Spare fresh atomic writes, which may still be between creation and rename.
const SIGNAL_TEMP_SETTLE: Duration = Duration::from_secs(60 * 60);

const SLIMMED_RUN_PATHS: [&[&str]; 2] = [&["repo", ".venv"], &["repo", ".cache", "uv"]];

pub(super) const SUBMISSION_HANDLE: (&str, &str) = ("submission-handles", ".json");

const SUPERVISOR_LOCK: (&str, &str) = ("run-logs", ".supervisor.lock");

pub(super) const CANCEL_LOCK: (&str, &str) = ("run-logs", ".cancel.lock");

const SHARED_SSH_LOCK: (&str, &str) = ("run-logs", ".supervisor.shared-ssh.lock");

/// The kept end of an engine run's log too large to keep whole.
pub(super) const TAIL_LOG: (&str, &str) = ("run-logs", ".tail.log");

/// Per-run files as (data-dir root, name suffix); the supervisor lock goes last so it excludes until the end.
const RUN_ARTIFACTS: [(&str, &str); 25] = [
    ("local-runs", ""),
    ("run-signals", ".json"),
    ("run-signals", ".config.json"),
    ("run-signals", ".status.json"),
    ("run-signals", ".lock"),
    ("run-signals", ".replay"),
    ("run-logs", ".log"),
    ("run-logs", ".spool.log"),
    ("run-logs", ".spool.json"),
    ("run-logs", ".spool.json.part"),
    ("run-logs", ".log.part"),
    ("run-logs", ".log.part.json"),
    TAIL_LOG,
    ("run-logs", ".tail.log.part"),
    ("run-logs", ".tail.log.part.json"),
    ("run-logs", ".ranges.json"),
    ("run-logs", ".cursor.json"),
    ("run-logs", ".pending.json"),
    ("run-logs", ".cursor.lock"),
    SHARED_SSH_LOCK,
    ("run-logs", ".supervisor.log"),
    ("run-logs", ".supervisor.log.1"),
    CANCEL_LOCK,
    SUBMISSION_HANDLE,
    SUPERVISOR_LOCK,
];

#[derive(Default)]
pub(crate) struct OrphanPass {
    /// The pass stopped at [`ORPHAN_PASS_BUDGET`] with artifacts left to reclaim.
    pub more: bool,
    /// Runs whose artifacts were kept because they could not be classified or removed.
    pub kept: Vec<(String, crate::error::Error)>,
}

pub(super) enum OrphanFate {
    Reclaim,
    Keep { snapshot: Option<String> },
    KeepWithAllSnapshots,
}

/// Runs whose job ran in `<data dir>/local-runs/<id>`, from 0.2.x or the engine.
const LOCAL_RUNS: &str = "CASE WHEN json_valid(backend_json) THEN
    json_extract(backend_json, '$.kind') IN ('local_job', 'tinker_job')
    OR json_extract(backend_json, '$.handle.type') IN ('Local', 'Tinker') END";

/// Runs that left a run dir on an SSH or Slurm host, from 0.2.x or the engine.
pub(super) const REMOTE_RUNS: &str = "CASE WHEN json_valid(backend_json) THEN
    json_extract(backend_json, '$.kind') IN ('ssh_job', 'slurm_job')
    OR json_extract(backend_json, '$.handle.type') IN ('Ssh', 'Slurm') END";

/// Removes an attachment file, and its folder once empty. Best effort: the sweep retries what is left.
fn remove_attachment(dir: &std::path::Path, file_name: &str) {
    let _ = std::fs::remove_file(crate::local::chat::attachment_path(dir, file_name));
    if let Some((folder, _)) = file_name.split_once('/') {
        let _ = std::fs::remove_dir(dir.join(folder));
    }
}

/// The attachment files a directory entry of the attachments dir holds, named
/// as messages cite them: a file itself, or each file in a folder.
fn attachment_files(entry: std::fs::DirEntry) -> Vec<(String, std::path::PathBuf)> {
    let Ok(name) = entry.file_name().into_string() else {
        return Vec::new();
    };
    if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
        return vec![(name, entry.path())];
    }
    std::fs::read_dir(entry.path())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let file_name = file.file_name().into_string().ok()?;
            Some((format!("{name}/{file_name}"), file.path()))
        })
        .collect()
}

/// `(id, status)` of runs matching `runs` past each project's newest [`FULL_RUNS_PER_PROJECT`].
pub(super) fn runs_past_newest(runs: &'static str) -> String {
    format!(
        "SELECT id, status FROM (
           SELECT id, status, ROW_NUMBER() OVER
             (PARTITION BY project_id ORDER BY created_at DESC, id DESC) AS position
           FROM runs
           WHERE {runs})
         WHERE position > {FULL_RUNS_PER_PROJECT}"
    )
}

pub(super) fn validate_deleted_runs(runs: &[StoredRun]) -> Result<()> {
    for run in runs {
        if run.id.is_empty()
            || !run
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(anyhow!("Invalid run id for artifact cleanup: {}", run.id));
        }
    }
    Ok(())
}

fn signal_generation_run_id(name: &str) -> Option<&str> {
    let (run, suffix) = name.split_once('.')?;
    let generation = suffix
        .strip_prefix("tmp-")
        .or_else(|| suffix.strip_prefix("config.tmp-"))
        .or_else(|| suffix.strip_prefix("corrupt-")?.strip_suffix(".json"))?;
    uuid::Uuid::parse_str(generation).ok()?;
    Some(run)
}

fn log_generation_run_id(name: &str) -> Option<&str> {
    let (run, generation) = name.strip_suffix(".log")?.split_once('.')?;
    uuid::Uuid::parse_str(generation).ok()?;
    Some(run)
}

fn artifact_entries(path: &Path) -> Result<Vec<std::fs::DirEntry>> {
    match std::fs::read_dir(path) {
        Ok(entries) => Ok(entries.collect::<std::io::Result<Vec<_>>>()?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

fn remove_run_artifact(path: &Path) -> Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(anyhow!(
            "Could not remove run artifact {}: {error}",
            path.display()
        )),
    }
}

/// Resolves `parts` under `root` through real directories only, so symlinks cannot redirect removal.
fn real_path_under<'a>(
    root: &Path,
    parts: impl IntoIterator<Item = &'a str>,
) -> Result<Option<PathBuf>> {
    let mut path = root.to_path_buf();
    for part in parts {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(path))
}

impl Store {
    pub(crate) fn run_artifacts_lock(&self) -> Result<fd_lock::RwLock<std::fs::File>> {
        open_lifecycle_lock_at(&self.data_dir.join("run-artifacts.lock"))
    }

    pub(super) fn run_artifact_path(&self, (root, suffix): (&str, &str), run_id: &str) -> PathBuf {
        self.data_dir.join(root).join(format!("{run_id}{suffix}"))
    }

    pub(super) fn validate_run_artifact_roots(&self) -> Result<()> {
        for name in RUN_ARTIFACTS
            .iter()
            .map(|(root, _)| *root)
            .chain(["source-snapshots"])
        {
            let path = self.data_dir.join(name);
            match std::fs::metadata(&path) {
                Ok(metadata) if !metadata.file_type().is_dir() => {
                    return Err(anyhow!(
                        "Refusing artifact cleanup through {}",
                        path.display()
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn remove_run_artifacts(&self, run_id: &str) -> Result<()> {
        for entry in artifact_entries(&self.data_dir.join("run-logs"))? {
            if entry.file_name().to_str().and_then(log_generation_run_id) == Some(run_id) {
                remove_run_artifact(&entry.path())?;
            }
        }
        for entry in artifact_entries(&self.data_dir.join("run-signals"))? {
            if entry
                .file_name()
                .to_str()
                .and_then(signal_generation_run_id)
                == Some(run_id)
            {
                remove_run_artifact(&entry.path())?;
            }
        }
        for artifact in RUN_ARTIFACTS {
            remove_run_artifact(&self.run_artifact_path(artifact, run_id))?;
        }
        Ok(())
    }

    /// Reclaim artifacts of deleted runs, then slim finished runs past each project's newest few.
    pub(crate) fn cleanup_orphaned_run_artifacts(&self) -> Result<OrphanPass> {
        let mut lock = self.run_artifacts_lock()?;
        let _guard = match lock.try_write() {
            Ok(guard) => guard,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Ok(OrphanPass::default())
            }
            Err(error) => return Err(error.into()),
        };
        // Another dashboard may be copying this data directory.
        if self.data_dir_move_claimed()? {
            return Ok(OrphanPass::default());
        }
        let started = std::time::Instant::now();
        let mut pass = self.cleanup_run_artifacts_locked(None)?;
        if !pass.more {
            self.slim_finished_runs_locked(started, &mut pass)?;
        }
        Ok(pass)
    }

    fn slim_finished_runs_locked(
        &self,
        started: std::time::Instant,
        pass: &mut OrphanPass,
    ) -> Result<()> {
        let mut statement = self.conn.prepare(&runs_past_newest(LOCAL_RUNS))?;
        let runs = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut remaining = runs.len();
        for (id, status) in runs {
            remaining -= 1;
            if !is_terminal_status(&status) || uuid::Uuid::parse_str(&id).is_err() {
                continue;
            }
            match self.slim_run(&id) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => pass.kept.push((id, error)),
            }
            if remaining > 0 && started.elapsed() >= ORPHAN_PASS_BUDGET {
                pass.more = true;
                return Ok(());
            }
        }
        Ok(())
    }

    /// Returns whether anything was removed.
    fn slim_run(&self, id: &str) -> Result<bool> {
        let root = self.data_dir.join("local-runs");
        let mut targets = Vec::new();
        for parts in SLIMMED_RUN_PATHS {
            targets.extend(real_path_under(
                &root,
                std::iter::once(id).chain(parts.iter().copied()),
            )?);
        }
        if targets.is_empty() {
            return Ok(false);
        }
        if crate::jobs::localbox::orphaned_job_is_running(&root.join(id))?
            || self.supervisor_is_held(id)?
        {
            return Ok(false);
        }
        for target in &targets {
            remove_run_artifact(target)?;
        }
        Ok(true)
    }

    fn cleanup_run_artifacts_locked(
        &self,
        deleting_runs: Option<&std::collections::HashSet<String>>,
    ) -> Result<OrphanPass> {
        let started = std::time::Instant::now();
        let mut pass = OrphanPass::default();
        self.validate_run_artifact_roots()?;
        let mut retained_runs = std::collections::HashSet::new();
        let mut retained_snapshots = std::collections::HashSet::new();
        let mut deleted_runs = std::collections::HashSet::new();
        let mut retain_all_snapshots = false;
        let mut statement = self.conn.prepare("SELECT id, backend_json FROM runs")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, json) = row?;
            if deleting_runs.is_some_and(|ids| ids.contains(&id)) {
                deleted_runs.insert(id);
                continue;
            }
            retained_runs.insert(id);
            match crate::jobs::BackendDescriptor::parse(&json) {
                Ok(descriptor) => retained_snapshots.extend(descriptor.source_digest),
                // An unparseable row could reference any snapshot.
                Err(_) => retain_all_snapshots = true,
            }
        }
        let mut candidates = deleted_runs.clone();
        for (root, suffix) in RUN_ARTIFACTS {
            for entry in artifact_entries(&self.data_dir.join(root))? {
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                let id = match root {
                    "run-logs" if suffix == ".log" => {
                        log_generation_run_id(name).or_else(|| name.strip_suffix(suffix))
                    }
                    "run-signals" => {
                        let generation = signal_generation_run_id(name);
                        if suffix == ".json" && deleting_runs.is_none() {
                            let status_temporary = name
                                .strip_prefix(".openresearch-")
                                .and_then(|name| name.strip_suffix(".tmp"))
                                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
                            let run_temporary = name.contains(".tmp-")
                                && generation.is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
                            if status_temporary || run_temporary {
                                let path = entry.path();
                                let metadata = match entry.metadata() {
                                    Ok(metadata) => metadata,
                                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                        continue
                                    }
                                    Err(error) => {
                                        return Err(error).with_context(|| {
                                            format!(
                                                "Inspect temporary signal file {}",
                                                path.display()
                                            )
                                        })
                                    }
                                };
                                if metadata.is_file()
                                    && metadata
                                        .modified()?
                                        .elapsed()
                                        .is_ok_and(|age| age >= SIGNAL_TEMP_SETTLE)
                                {
                                    remove_run_artifact(&path)?;
                                }
                            }
                        }
                        generation.or_else(|| name.strip_suffix(suffix))
                    }
                    _ => name.strip_suffix(suffix),
                };
                let Some(id) = id else {
                    continue;
                };
                if uuid::Uuid::parse_str(id).is_ok() && !retained_runs.contains(id) {
                    candidates.insert(id.to_string());
                }
            }
        }
        let mut reclaimable = Vec::new();
        for id in &candidates {
            let deleting = deleted_runs.contains(id);
            let fate = match self.orphan_fate(id, deleting) {
                Ok(fate) => fate,
                Err(error) if deleting => return Err(error),
                // One unreadable orphan must not stall reclaiming the rest.
                Err(error) => {
                    pass.kept.push((id.clone(), error));
                    OrphanFate::KeepWithAllSnapshots
                }
            };
            match fate {
                // Deletion leaves unrelated orphans to the periodic scan.
                OrphanFate::Reclaim if deleting || deleting_runs.is_none() => reclaimable.push(id),
                OrphanFate::Reclaim => {}
                OrphanFate::Keep { snapshot } => retained_snapshots.extend(snapshot),
                OrphanFate::KeepWithAllSnapshots => retain_all_snapshots = true,
            }
        }
        let mut remaining = reclaimable.len();
        for id in reclaimable {
            match self.remove_run_artifacts(id) {
                Ok(()) => {}
                Err(error) if deleted_runs.contains(id) => return Err(error),
                Err(error) => pass.kept.push((id.clone(), error)),
            }
            remaining -= 1;
            // Checked after a removal so every pass makes progress.
            if deleting_runs.is_none() && remaining > 0 && started.elapsed() >= ORPHAN_PASS_BUDGET {
                pass.more = true;
                return Ok(pass);
            }
        }
        if !retain_all_snapshots {
            for entry in artifact_entries(&self.data_dir.join("source-snapshots"))? {
                let name = entry.file_name();
                let Some((digest, extension)) =
                    name.to_str().and_then(|name| name.rsplit_once('.'))
                else {
                    continue;
                };
                if digest.len() == 64
                    && digest.bytes().all(|c| c.is_ascii_hexdigit())
                    && matches!(extension, "tar" | "hf" | "zip")
                    && !retained_snapshots.contains(digest)
                {
                    // ZIPs are upload-only; submit holds the shared lock until the upload finishes.
                    remove_run_artifact(&entry.path())?;
                }
            }
        }
        Ok(pass)
    }

    /// Only a run being deleted turns a live job into an error; other errors are the caller's to absorb.
    pub(super) fn orphan_fate(&self, id: &str, deleting: bool) -> Result<OrphanFate> {
        let live = |reason: &str| {
            if deleting {
                Err(anyhow!(
                    "Run {id} {reason}; retry the deletion once it stops."
                ))
            } else {
                Ok(OrphanFate::KeepWithAllSnapshots)
            }
        };
        let mut fate = OrphanFate::Reclaim;
        if !deleting {
            match std::fs::read_to_string(self.run_artifact_path(SUBMISSION_HANDLE, id)) {
                Ok(json) => {
                    let descriptor = crate::jobs::BackendDescriptor::parse(&json)?;
                    // Rowless remote handles may be the only way to cancel a still-live provider job.
                    if !matches!(descriptor.kind.as_str(), "local_job" | "tinker_job") {
                        fate = OrphanFate::Keep {
                            snapshot: descriptor.source_digest,
                        };
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let dir = self.data_dir.join("local-runs").join(id);
        if dir.exists() && crate::jobs::localbox::orphaned_job_is_running(&dir)? {
            return live("still has running processes");
        }
        let forgetting_kill = deleting && self.conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM runs WHERE id = ?1 AND contact IS NOT NULL AND {REMOTE_RUNS})"),
            [id],
            |row| row.get::<_, bool>(0),
        )?;
        if !forgetting_kill && self.supervisor_is_held(id)? {
            return live("still has a supervisor");
        }
        Ok(fate)
    }

    fn supervisor_is_held(&self, id: &str) -> Result<bool> {
        let path = self.run_artifact_path(SUPERVISOR_LOCK, id);
        match std::fs::symlink_metadata(&path) {
            // Probing must not create lock files for runs that never had a supervisor.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        let mut supervisor = open_lifecycle_lock_at(&path)?;
        let probe = supervisor.try_write().map(drop);
        match probe {
            Ok(()) => Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(true),
            Err(error) => Err(error.into()),
        }
    }

    pub fn supervisor_lock_paths(&self, run_id: &str) -> Result<[PathBuf; 2]> {
        Ok([
            self.run_lock_path(SUPERVISOR_LOCK, run_id)?,
            self.run_lock_path(SHARED_SSH_LOCK, run_id)?,
        ])
    }

    pub(super) fn run_lock_path(&self, artifact: (&str, &str), run_id: &str) -> Result<PathBuf> {
        if run_id.is_empty()
            || !run_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(anyhow!("Invalid run id: {run_id}"));
        }
        Ok(self.run_artifact_path(artifact, run_id))
    }

    pub(super) fn cleanup_deleted_run_artifacts(
        &self,
        runs: &[StoredRun],
        noun: &str,
    ) -> Result<()> {
        if runs.is_empty() {
            return Ok(());
        }
        if runs
            .iter()
            .any(|run| !crate::local::is_terminal(&run.status))
        {
            return Err(anyhow!(
                "Cannot delete this {noun} while its runs are still in flight."
            ));
        }
        validate_deleted_runs(runs)?;
        let ids = runs.iter().map(|run| run.id.clone()).collect();
        self.cleanup_run_artifacts_locked(Some(&ids))?;
        Ok(())
    }

    /// Runs `f` holding run artifacts shared, excluding deletes and orphan scans; waits up to
    /// [`RUN_ARTIFACTS_WAIT`].
    pub(crate) fn with_run_artifacts_shared<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let lock = self.run_artifacts_lock()?;
        let deadline = std::time::Instant::now() + RUN_ARTIFACTS_WAIT;
        let _guard = loop {
            match lock.try_read() {
                Ok(guard) => break guard,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(RUN_ARTIFACTS_POLL);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    return Err(anyhow!(
                        "A deletion or artifact cleanup is in progress; retry shortly."
                    ))
                }
                Err(error) => return Err(error.into()),
            }
        };
        f()
    }

    /// Runs `delete` with exclusive use of run artifacts, waiting up to [`RUN_ARTIFACTS_WAIT`].
    pub(super) fn while_deleting(
        &self,
        noun: &str,
        delete: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let mut lock = self.run_artifacts_lock()?;
        let deadline = std::time::Instant::now() + RUN_ARTIFACTS_WAIT;
        let _guard = loop {
            match lock.try_write() {
                Ok(guard) => break guard,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(RUN_ARTIFACTS_POLL);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    return Err(anyhow!("Run artifacts are busy; retry {noun} deletion."))
                }
                Err(error) => return Err(error.into()),
            }
        };
        // A move can start while this waits; its copy must not race the removals below.
        if self.data_dir_move_claimed()? {
            return Err(anyhow!(
                "The data directory is being moved; retry {noun} deletion afterwards."
            ));
        }
        delete()
    }

    /// Attachment file names that image parts of matching messages show; only user messages carry them.
    pub(super) fn chat_attachment_names_where(
        &self,
        filter: &'static str,
        params: impl rusqlite::Params,
    ) -> Result<std::collections::HashSet<String>> {
        let mut query = self.conn.prepare(&format!(
            "SELECT DISTINCT json_extract(p.value, '$.text')
             FROM chat_messages m, json_each(m.parts_json) p
             WHERE m.role = 'user' AND json_extract(p.value, '$.type') = 'image'
               AND json_extract(p.value, '$.text') IS NOT NULL AND {filter}"
        ))?;
        let names = query
            .query_map(params, |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(names)
    }

    /// Best effort once the rows are gone; the periodic sweep retries what is left.
    pub(super) fn remove_unreferenced_chat_attachments(
        &self,
        names: std::collections::HashSet<String>,
    ) {
        if names.is_empty() {
            return;
        }
        let Ok(Some(_move_hold)) = self.hold_off_data_dir_move() else {
            return;
        };
        let Ok(referenced) = self.chat_attachment_names_where("1", []) else {
            return;
        };
        let dir = self.data_dir.join(crate::local::chat::ATTACHMENTS_DIR);
        for name in names.difference(&referenced) {
            if crate::local::chat::is_attachment_name(name) {
                remove_attachment(&dir, name);
            }
        }
    }

    /// Remove attachment files no message shows; returns whether the budget ran out first.
    pub(crate) fn cleanup_orphaned_chat_attachments(&self) -> Result<bool> {
        self.cleanup_orphaned_chat_attachments_within(ORPHAN_PASS_BUDGET)
    }

    /// The budget starts at the first removal, so every pass makes progress; removed files leave the listing.
    fn cleanup_orphaned_chat_attachments_within(&self, budget: Duration) -> Result<bool> {
        let Some(_move_hold) = self.hold_off_data_dir_move()? else {
            return Ok(false);
        };
        let dir = self.data_dir.join(crate::local::chat::ATTACHMENTS_DIR);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let mut started = None;
        let mut referenced = None;
        for (name, path) in entries.flatten().flat_map(attachment_files) {
            let settled = std::fs::symlink_metadata(&path).ok().filter(|metadata| {
                metadata.is_file()
                    && metadata
                        .modified()
                        .is_ok_and(|at| at.elapsed().unwrap_or_default() >= CHAT_ATTACHMENT_SETTLE)
            });
            if !crate::local::chat::is_attachment_name(&name) || settled.is_none() {
                continue;
            }
            let referenced = match &mut referenced {
                Some(referenced) => referenced,
                None => referenced.insert(self.chat_attachment_names_where("1", [])?),
            };
            if referenced.contains(&name) {
                continue;
            }
            let started = *started.get_or_insert_with(std::time::Instant::now);
            // A file that cannot be removed is retried next pass without stalling the rest.
            remove_attachment(&dir, &name);
            if started.elapsed() >= budget {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Hold through ownership lookup, native purge and local row deletion, across dashboard processes.
    pub fn lock_native_deletion(&self) -> Result<crate::file_lock::FileLock> {
        let path = self
            .conn
            .path()
            .ok_or_else(|| anyhow!("Store has no database path"))?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(Path::new(path).with_extension("native-deletion.lock"))?;
        lock.try_lock().map_err(|error| {
            anyhow!(
                "Could not lock native chat deletion; retry when other deletions finish: {error}"
            )
        })?;
        Ok(crate::file_lock::FileLock::new(lock))
    }

    pub fn native_sessions_for_deletion(
        &self,
        chat_ids: &[String],
        harnesses: &[&str],
    ) -> Result<(
        std::collections::BTreeSet<String>,
        std::collections::BTreeSet<String>,
    )> {
        let mut query = self.conn.prepare(
            "WITH refs AS (
                SELECT id AS chat_id, native_session_id AS native_id FROM chat_sessions
                WHERE harness IN (SELECT value FROM json_each(?2))
                UNION
                SELECT s.id, m.base_native_session_id FROM chat_sessions s JOIN chat_messages m
                ON m.session_id = s.id WHERE COALESCE(m.native_harness, s.harness) IN (SELECT value FROM json_each(?2))
                UNION
                SELECT s.id, m.result_native_session_id FROM chat_sessions s JOIN chat_messages m
                ON m.session_id = s.id WHERE COALESCE(m.native_harness, s.harness) IN (SELECT value FROM json_each(?2))
             )
             SELECT native_id, MAX(chat_id IN (SELECT value FROM json_each(?1))),
                 MAX(chat_id NOT IN (SELECT value FROM json_each(?1))) FROM refs
             WHERE native_id IS NOT NULL GROUP BY native_id",
        )?;
        let mut deleting = std::collections::BTreeSet::new();
        let mut retained = std::collections::BTreeSet::new();
        for row in query.query_map(
            [
                serde_json::to_string(chat_ids)?,
                serde_json::to_string(harnesses)?,
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )? {
            let (native_id, belongs_to_chat, shared) = row?;
            if shared {
                retained.insert(native_id);
            } else if belongs_to_chat {
                deleting.insert(native_id);
            }
        }
        Ok((deleting, retained))
    }

    /// Reclaim orx-launched agent history no chat records; returns whether the budget ran out first.
    pub(crate) fn cleanup_orphaned_native_sessions(&self) -> Result<bool> {
        let Some(_move_hold) = self.hold_off_data_dir_move()? else {
            return Ok(false);
        };
        crate::local::native_store::sweep_isolated_sessions(
            &self.data_dir.join("agents"),
            self.native_ids_outside(&[])?,
            NATIVE_SESSION_SETTLE,
            ORPHAN_PASS_BUDGET,
        )
    }

    /// Every native id recorded by chats other than `chat_ids`.
    pub fn native_ids_outside(
        &self,
        chat_ids: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        let mut query = self.conn.prepare(
            "SELECT native_session_id FROM chat_sessions
             WHERE native_session_id IS NOT NULL AND id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT base_native_session_id FROM chat_messages
             WHERE base_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))
             UNION SELECT result_native_session_id FROM chat_messages
             WHERE result_native_session_id IS NOT NULL
               AND session_id NOT IN (SELECT value FROM json_each(?1))",
        )?;
        let ids = query
            .query_map([serde_json::to_string(chat_ids)?], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(ids)
    }
}
