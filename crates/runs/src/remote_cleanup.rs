use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use compute::jobs::ssh::cleanup::{self, Outcome, RemoteRun, SourceCache};
use compute::jobs::BackendDescriptor;
use store::Store;
use system::error::{anyhow, Result};

use crate::db::RunsDb;
use crate::Runs;

const BATCH: usize = 50;
const REMOTE_CLEANUP_INTERVAL: Duration = Duration::from_secs(60);

type Failures = Vec<(String, String)>;

struct HostBatch {
    host: String,
    runs: Vec<RemoteRun>,
    roots: BTreeSet<SourceCache>,
}

struct HostResult {
    host: String,
    roots: BTreeSet<SourceCache>,
    runs: Vec<(String, bool, Outcome)>,
}

fn plan(store: &Store) -> Result<(Vec<HostBatch>, Failures)> {
    let ssh = system::settings::read()?.ssh()?;
    let slurm_keeps = compute::jobs::slurm::load_settings()?
        .unwrap_or_default()
        .keep_remote_runs;
    let mut hosts: BTreeMap<String, (Vec<RemoteRun>, BTreeSet<SourceCache>)> = BTreeMap::new();
    let mut rejected = Vec::new();
    for entry in RunsDb(store).due_remote_cleanups(BATCH)? {
        let parsed = RemoteRun::from_backend(&entry.run_id, &entry.backend_json, entry.deleted);
        let keeps = |run: &RemoteRun| match run.slurm {
            true => slurm_keeps,
            false => ssh
                .hosts
                .get(&run.host)
                .is_some_and(|saved| saved.keep_remote_runs),
        };
        match parsed {
            Ok(Some(run)) if entry.deleted || !keeps(&run) => {
                let (runs, roots) = hosts.entry(run.host.clone()).or_default();
                roots.insert(run.cache());
                runs.push(run);
            }
            Ok(_) => RunsDb(store).finish_remote_cleanup(&entry.run_id, entry.deleted)?,
            Err(error) => {
                RunsDb(store).finish_remote_cleanup(&entry.run_id, entry.deleted)?;
                rejected.push((entry.run_id, error.to_string()));
            }
        }
    }
    for (host, root) in remote::transport::due_source_sweeps(store)? {
        let (_, roots) = hosts.entry(host).or_default();
        if root
            .as_deref()
            .is_some_and(|root| root.ends_with("/engine"))
        {
            roots.insert((root.clone(), true));
        }
        roots.insert((root, false));
    }
    let batches = hosts
        .into_iter()
        .map(|(host, (runs, roots))| HostBatch { host, runs, roots })
        .collect();
    Ok((batches, rejected))
}

fn active_source_digests(store: &Store, host: &str) -> Result<BTreeSet<String>> {
    let mut digests = BTreeSet::new();
    for run in RunsDb(store).list_engine_runs()? {
        let Ok(descriptor) = BackendDescriptor::from_value(&run.backend_json) else {
            continue;
        };
        let target = match compute::handle::is_engine_row(&run) {
            true => RunsDb(store)
                .engine_run_state(&run.id)?
                .and_then(|state| state.launch)
                .filter(|launch| matches!(launch.kind.as_str(), "ssh_job" | "slurm_job"))
                .and_then(|launch| launch.target),
            false => descriptor
                .namespace
                .clone()
                .filter(|_| matches!(descriptor.kind.as_str(), "ssh_job" | "slurm_job")),
        };
        if target.as_deref() == Some(host) {
            digests.extend(descriptor.source_digest.filter(|digest| {
                digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit())
            }));
        }
    }
    Ok(digests)
}

async fn clean(
    engine: &Runs,
    batches: Vec<HostBatch>,
    moving: &AtomicBool,
    gate: &tokio::sync::Mutex<()>,
) -> Vec<HostResult> {
    let mut results = Vec::new();
    for mut batch in batches {
        let had_runs = !batch.runs.is_empty();
        let candidates = std::mem::take(&mut batch.runs);
        let host = batch.host.clone();
        let eligible = with_gated_store(moving, gate, move |store| {
            let mut runs = Vec::new();
            for run in candidates {
                if RunsDb(store).remote_cleanup_eligible(&run.run_id, run.deleted())? {
                    runs.push(run);
                }
            }
            Ok((runs, active_source_digests(store, &host)?))
        })
        .await;
        let (runs, keep_digests) = match eligible {
            Some(Ok(eligible)) => eligible,
            None => break,
            Some(Err(error)) => {
                eprintln!("orx up: remote cleanup eligibility: {error:#}");
                continue;
            }
        };
        if had_runs && runs.is_empty() {
            continue;
        }
        batch.runs = runs;
        let slurm = batch.runs.iter().any(|run| run.slurm);
        let (outcomes, roots) = match engine.host_target(&batch.host, slurm) {
            Ok(target) => (
                cleanup::clean_host(&target, &batch.runs, &batch.roots, &keep_digests).await,
                batch.roots,
            ),
            Err(error) => (Err(error), BTreeSet::new()),
        };
        let outcomes = match outcomes {
            Ok(outcomes) => outcomes,
            Err(error) => vec![Outcome::Failed(format!("{error:#}")); batch.runs.len()],
        };
        let runs = batch
            .runs
            .iter()
            .zip(outcomes)
            .map(|(run, outcome)| (run.run_id.clone(), run.deleted(), outcome))
            .collect();
        results.push(HostResult {
            host: batch.host,
            roots,
            runs,
        });
    }
    results
}

fn record(store: &Store, results: Vec<HostResult>) -> Result<Failures> {
    let mut failures = Vec::new();
    for result in results {
        for (root, _) in &result.roots {
            remote::transport::settle_source_sweep(
                store,
                &result.host,
                root.as_deref(),
                result.runs.is_empty(),
            )?;
        }
        for (run_id, deleted, outcome) in result.runs {
            match outcome {
                Outcome::Removed => RunsDb(store).finish_remote_cleanup(&run_id, deleted)?,
                Outcome::Busy => RunsDb(store).defer_remote_cleanup(
                    &run_id,
                    deleted,
                    "its process group is still running",
                )?,
                Outcome::Failed(error) => {
                    RunsDb(store).defer_remote_cleanup(&run_id, deleted, &error)?;
                    failures.push((run_id, error));
                }
            }
        }
    }
    Ok(failures)
}

async fn with_gated_store<T: Send + 'static>(
    moving: &AtomicBool,
    gate: &tokio::sync::Mutex<()>,
    f: impl FnOnce(&Store) -> Result<T> + Send + 'static,
) -> Option<Result<T>> {
    if moving.load(Ordering::SeqCst) {
        return None;
    }
    let _gate = gate.lock().await;
    if moving.load(Ordering::SeqCst) {
        return None;
    }
    Some(
        tokio::task::spawn_blocking(move || f(&Store::open()?))
            .await
            .unwrap_or_else(|error| Err(anyhow!("store task failed: {error}"))),
    )
}

impl Runs {
    pub async fn sweep_remote_cleanups(
        self: Arc<Self>,
        moving: Arc<AtomicBool>,
        gate: Arc<tokio::sync::Mutex<()>>,
    ) {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let mut reported = HashSet::new();
        let mut plan_error = None;
        let mut report = |failures: Vec<(String, String)>| {
            for (run_id, error) in failures {
                if reported.insert(run_id.clone()) {
                    eprintln!("orx up: remote cleanup for run {run_id}: {error}");
                }
            }
        };
        loop {
            match with_gated_store(&moving, &gate, plan).await {
                Some(Ok((batches, rejected))) => {
                    plan_error = None;
                    report(rejected);
                    if !batches.is_empty() {
                        let results = clean(&self, batches, &moving, &gate).await;
                        match with_gated_store(&moving, &gate, move |store| record(store, results))
                            .await
                        {
                            Some(Ok(failures)) => report(failures),
                            Some(Err(error)) => {
                                eprintln!("orx up: could not record remote cleanup: {error}")
                            }
                            None => {}
                        }
                    }
                }
                Some(Err(error)) => {
                    let error = error.to_string();
                    if plan_error.as_ref() != Some(&error) {
                        eprintln!("orx up: could not plan remote cleanup: {error}");
                        plan_error = Some(error);
                    }
                }
                None => {}
            }
            tokio::time::sleep(REMOTE_CLEANUP_INTERVAL).await;
        }
    }
}
