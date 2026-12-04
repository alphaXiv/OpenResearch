use std::path::{Path, PathBuf};
use std::time::Duration;

use diesel::prelude::*;
use diesel::sql_types::{Bool, Nullable, Text};

use super::{is_terminal_status, open_lifecycle_lock_at, schema, Store, StoredRun};
use crate::error::{anyhow, Context, Result};

pub(crate) const RUN_ARTIFACTS_WAIT: Duration = Duration::from_secs(60);

pub(crate) const RUN_ARTIFACTS_POLL: Duration = Duration::from_millis(250);

pub(super) const ORPHAN_PASS_BUDGET: Duration = Duration::from_secs(5);

const FULL_RUNS_PER_PROJECT: i64 = 3;

const SIGNAL_TEMP_SETTLE: Duration = Duration::from_secs(60 * 60);

const SLIMMED_RUN_PATHS: [&[&str]; 2] = [&["repo", ".venv"], &["repo", ".cache", "uv"]];

const SUBMISSION_HANDLE: (&str, &str) = ("submission-handles", ".json");

const SUPERVISOR_LOCK: (&str, &str) = ("run-logs", ".supervisor.lock");

pub(super) const CANCEL_LOCK: (&str, &str) = ("run-logs", ".cancel.lock");

const SHARED_SSH_LOCK: (&str, &str) = ("run-logs", ".supervisor.shared-ssh.lock");

const TAIL_LOG: (&str, &str) = ("run-logs", ".tail.log");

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
    pub more: bool,
    pub kept: Vec<(String, crate::error::Error)>,
}

pub(super) enum OrphanFate {
    Reclaim,
    Keep { snapshot: Option<String> },
    KeepWithAllSnapshots,
}

const LOCAL_RUNS: &str = "(json_extract(backend_json, '$.kind') IN ('local_job', 'tinker_job')
    OR json_extract(backend_json, '$.handle.type') IN ('Local', 'Tinker'))";

pub(super) const REMOTE_RUNS: &str =
    "(json_extract(backend_json, '$.kind') IN ('ssh_job', 'slurm_job')
    OR json_extract(backend_json, '$.handle.type') IN ('Ssh', 'Slurm'))";

impl Store {
    pub(crate) fn run_artifacts_lock(&self) -> Result<fd_lock::RwLock<std::fs::File>> {
        open_lifecycle_lock_at(&self.data_dir.join("run-artifacts.lock"))
    }

    fn run_artifact_path(&self, (root, suffix): (&str, &str), run_id: &str) -> PathBuf {
        self.data_dir.join(root).join(format!("{run_id}{suffix}"))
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

    pub fn recent_log(&self, run_id: &str, bytes: u64) -> Result<String> {
        use std::io::{Read, Seek, SeekFrom};

        let mut read = Vec::new();
        let ranges = crate::commands::up::api_v2::kept_ranges(&self.data_dir, run_id)?;
        let tail = self.run_artifact_path(TAIL_LOG, run_id);
        let current = if let Some(range) = ranges.iter().max_by_key(|range| range.offset) {
            let file = std::fs::File::open(&range.file)?;
            Ok((file, range.file.clone(), range.len))
        } else if tail.exists() {
            let file = std::fs::File::open(&tail)?;
            let size = file.metadata()?.len();
            Ok((file, tail, size))
        } else {
            crate::jobs::ssh::service::logs::open_current(
                self.run_artifact_path(("run-logs", ".log"), run_id),
            )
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

    pub(crate) fn cleanup_orphaned_run_artifacts(&self) -> Result<OrphanPass> {
        let mut lock = self.run_artifacts_lock()?;
        let _guard = match lock.try_write() {
            Ok(guard) => guard,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Ok(OrphanPass::default())
            }
            Err(error) => return Err(error.into()),
        };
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
        let runs =
            diesel::dsl::sql::<(Text, Text)>(&runs_past_newest(LOCAL_RUNS))
                .load::<(String, String)>(&mut *self.conn())?;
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
            || crate::engine::locks::held(id)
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
        let stored = schema::runs::table
            .select((schema::runs::id, schema::runs::backend_json))
            .load::<(String, serde_json::Value)>(&mut *self.conn())?;
        for (id, json) in stored {
            if deleting_runs.is_some_and(|ids| ids.contains(&id)) {
                deleted_runs.insert(id);
                continue;
            }
            retained_runs.insert(id);
            match crate::jobs::BackendDescriptor::from_value(&json) {
                Ok(descriptor) => retained_snapshots.extend(descriptor.source_digest),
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
                Err(error) => {
                    pass.kept.push((id.clone(), error));
                    OrphanFate::KeepWithAllSnapshots
                }
            };
            match fate {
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
                    remove_run_artifact(&entry.path())?;
                }
            }
        }
        Ok(pass)
    }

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
        let forgetting_kill = deleting
            && diesel::select(diesel::dsl::exists(
                schema::runs::table
                    .find(id)
                    .filter(schema::runs::contact.is_not_null())
                    .filter(diesel::dsl::sql::<Nullable<Bool>>(REMOTE_RUNS)),
            ))
            .get_result(&mut *self.conn())?;
        if !forgetting_kill && crate::engine::locks::held(id) {
            return live("still has a supervisor");
        }
        Ok(fate)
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
        if self.data_dir_move_claimed()? {
            return Err(anyhow!(
                "The data directory is being moved; retry {noun} deletion afterwards."
            ));
        }
        delete()
    }
}

pub fn log_path(data_dir: &Path, run_id: &str) -> PathBuf {
    let safe: String = run_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    data_dir.join("run-logs").join(format!("{safe}.log"))
}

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
