use super::is_terminal_status;
use super::RunsDb;
use diesel::prelude::*;

use super::schema;
use compute::StoredRun;
use std::path::{Path, PathBuf};
use std::time::Duration;
use system::error::{anyhow, Context, Result};
use system::lock::open_lifecycle_lock_at;

pub const RUN_ARTIFACTS_WAIT: Duration = Duration::from_secs(60);

pub const RUN_ARTIFACTS_POLL: Duration = Duration::from_millis(250);

pub const ORPHAN_PASS_BUDGET: Duration = Duration::from_secs(5);

const FULL_RUNS_PER_PROJECT: i64 = 3;

const SIGNAL_TEMP_SETTLE: Duration = Duration::from_secs(60 * 60);

const SLIMMED_RUN_PATHS: [&[&str]; 2] = [&["repo", ".venv"], &["repo", ".cache", "uv"]];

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
    ("run-logs", ".tail.log"),
    ("run-logs", ".tail.log.part"),
    ("run-logs", ".tail.log.part.json"),
    ("run-logs", ".ranges.json"),
    ("run-logs", ".cursor.json"),
    ("run-logs", ".pending.json"),
    ("run-logs", ".cursor.lock"),
    ("run-logs", ".supervisor.shared-ssh.lock"),
    ("run-logs", ".supervisor.log"),
    ("run-logs", ".supervisor.log.1"),
    ("run-logs", ".cancel.lock"),
    ("submission-handles", ".json"),
    ("run-logs", ".supervisor.lock"),
];

#[derive(Default)]
pub struct OrphanPass {
    pub more: bool,
    pub kept: Vec<(String, system::error::Error)>,
}

pub(super) enum OrphanFate {
    Reclaim,
    KeepWithAllSnapshots,
}

pub type RunFilter = Box<
    dyn BoxableExpression<
        schema::runs::table,
        diesel::sqlite::Sqlite,
        SqlType = diesel::sql_types::Nullable<diesel::sql_types::Bool>,
    >,
>;

fn backend_kind_in(kinds: [&'static str; 2], handles: [&'static str; 2]) -> RunFilter {
    use diesel::sqlite::expression::dsl::json_extract_string;
    Box::new(
        json_extract_string(schema::runs::backend_json, "$.kind")
            .eq_any(kinds)
            .or(json_extract_string(schema::runs::backend_json, "$.handle.type").eq_any(handles)),
    )
}

fn local_runs() -> RunFilter {
    backend_kind_in(["local_job", "tinker_job"], ["Local", "Tinker"])
}

pub fn remote_runs() -> RunFilter {
    backend_kind_in(["ssh_job", "slurm_job"], ["Ssh", "Slurm"])
}

impl RunsDb<'_> {
    pub fn run_artifacts_lock(self) -> Result<fd_lock::RwLock<std::fs::File>> {
        open_lifecycle_lock_at(&self.data_dir().join("run-artifacts.lock"))
    }

    fn run_artifact_path(self, (root, suffix): (&str, &str), run_id: &str) -> PathBuf {
        self.data_dir().join(root).join(format!("{run_id}{suffix}"))
    }

    pub(super) fn validate_run_artifact_roots(self) -> Result<()> {
        for name in RUN_ARTIFACTS
            .iter()
            .map(|(root, _)| *root)
            .chain(["source-snapshots"])
        {
            let path = self.data_dir().join(name);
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

    fn remove_run_artifacts(self, run_id: &str) -> Result<()> {
        for entry in artifact_entries(&self.data_dir().join("run-logs"))? {
            if entry.file_name().to_str().and_then(log_generation_run_id) == Some(run_id) {
                remove_run_artifact(&entry.path())?;
            }
        }
        for entry in artifact_entries(&self.data_dir().join("run-signals"))? {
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

    fn slim_finished_runs_locked(
        self,
        started: std::time::Instant,
        pass: &mut OrphanPass,
    ) -> Result<()> {
        let runs = runs_past_newest(&mut self.conn(), local_runs())?;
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

    fn slim_run(self, id: &str) -> Result<bool> {
        let root = self.data_dir().join("local-runs");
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
        if compute::jobs::localbox::orphaned_job_is_running(&root.join(id))?
            || crate::locks::held(id)
        {
            return Ok(false);
        }
        for target in &targets {
            remove_run_artifact(target)?;
        }
        Ok(true)
    }

    fn cleanup_run_artifacts_locked(
        self,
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
            match compute::jobs::BackendDescriptor::from_value(&json) {
                Ok(backend) => retained_snapshots.extend(backend.source_digest),
                Err(_) => retain_all_snapshots = true,
            }
        }
        let mut candidates = deleted_runs.clone();
        for (root, suffix) in RUN_ARTIFACTS {
            for entry in artifact_entries(&self.data_dir().join(root))? {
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
            for entry in artifact_entries(&self.data_dir().join("source-snapshots"))? {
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

    pub(super) fn orphan_fate(self, id: &str, deleting: bool) -> Result<OrphanFate> {
        let live = |reason: &str| {
            if deleting {
                Err(anyhow!(
                    "Run {id} {reason}; retry the deletion once it stops."
                ))
            } else {
                Ok(OrphanFate::KeepWithAllSnapshots)
            }
        };
        let dir = self.data_dir().join("local-runs").join(id);
        if dir.exists() && compute::jobs::localbox::orphaned_job_is_running(&dir)? {
            return live("still has running processes");
        }
        let forgetting_kill = deleting
            && diesel::select(diesel::dsl::exists(
                schema::runs::table
                    .find(id)
                    .filter(schema::runs::contact.is_not_null())
                    .filter(remote_runs()),
            ))
            .get_result(&mut *self.conn())?;
        if !forgetting_kill && crate::locks::held(id) {
            return live("is still held by the orx server");
        }
        Ok(OrphanFate::Reclaim)
    }

    pub fn cleanup_deleted_run_artifacts(self, runs: &[StoredRun], noun: &str) -> Result<()> {
        if runs.is_empty() {
            return Ok(());
        }
        if runs.iter().any(|run| !is_terminal_status(&run.status)) {
            return Err(anyhow!(
                "Cannot delete this {noun} while its runs are still in flight."
            ));
        }
        validate_deleted_runs(runs)?;
        let ids = runs.iter().map(|run| run.id.clone()).collect();
        self.cleanup_run_artifacts_locked(Some(&ids))?;
        Ok(())
    }

    pub fn with_run_artifacts_shared<T>(self, f: impl FnOnce() -> Result<T>) -> Result<T> {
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

    pub fn while_deleting<T>(
        self,
        leases: &system::lease::Leases,
        noun: &str,
        delete: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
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
        if leases.at(self.data_dir()).data_dir_move_claimed()? {
            return Err(anyhow!(
                "The data directory is being moved; retry {noun} deletion afterwards."
            ));
        }
        delete()
    }
}

pub fn runs_past_newest(
    conn: &mut SqliteConnection,
    filter: RunFilter,
) -> QueryResult<Vec<(String, String)>> {
    use schema::runs;
    let found = runs::table
        .filter(filter)
        .order((runs::project_id, runs::created_at.desc(), runs::id.desc()))
        .select((runs::id, runs::status, runs::project_id))
        .load::<(String, String, String)>(conn)?;
    let mut project = None;
    let mut position = 0;
    Ok(found
        .into_iter()
        .filter_map(|(id, status, project_id)| {
            if project.as_ref() != Some(&project_id) {
                project = Some(project_id);
                position = 0;
            }
            position += 1;
            (position > FULL_RUNS_PER_PROJECT).then_some((id, status))
        })
        .collect())
}

pub fn validate_deleted_runs(runs: &[StoredRun]) -> Result<()> {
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

pub fn cleanup_orphaned_run_artifacts(
    store: &store::Store,
    leases: &system::lease::Leases,
) -> Result<OrphanPass> {
    let db = RunsDb(store);
    let mut lock = db.run_artifacts_lock()?;
    let _guard = match lock.try_write() {
        Ok(guard) => guard,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
            return Ok(OrphanPass::default())
        }
        Err(error) => return Err(error.into()),
    };
    if leases.at(db.data_dir()).data_dir_move_claimed()? {
        return Ok(OrphanPass::default());
    }
    let started = std::time::Instant::now();
    let mut pass = db.cleanup_run_artifacts_locked(None)?;
    if !pass.more {
        db.slim_finished_runs_locked(started, &mut pass)?;
    }
    Ok(pass)
}
