//! The engine as `orx up` runs it: one adapter per host or account, a loop observing each,
//! a 5 s supervision tick (0.2.x adoption, submission recovery, outage and notify notices),
//! final log collection, and the commands behind API v2.

use std::collections::HashMap;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use async_trait::async_trait;
use once_cell::sync::OnceCell;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{watch, Notify};

use super::adapters::openresearch::LegacyTransport;
use super::adapters::signals::{Host as SignalHost, Next as SignalNext};
use super::adapters::{api, local::Local, openresearch, slurm::Slurm, ssh::Ssh};
use super::clock::Clock;
use super::handle::ApiAccount;
use super::transport::{Auth, Config, HostConn, Prompt, Status};
use super::{
    handle_of, is_engine_row, Backend, ByteRange, Engine, FileIdent, Handle, LogFile, LogPage,
    Observation, Phase, WatchedRun,
};
use crate::commands::up::api_v2::{Commands, KeptRange};
use crate::error::{anyhow, bail, Result};
use crate::jobs::ssh::SshTarget;
use crate::store::{
    LaunchSpec, RunNotice, Store, StoredRun, SubmittingRun, INCOMPLETE_SIGNAL_NOTICE,
};
use orx_host_proto::LogInfo;

const DEFAULT_ROOT: &str = "~/.orx/engine";
/// Logs up to this size are kept whole; larger ones keep the head and the tail.
const KEEP_WHOLE: u64 = 1 << 30;
const KEEP_HEAD: u64 = 64 << 20;
const KEEP_TAIL: u64 = 256 << 20;
const COLLECTION_BUDGET: Duration = Duration::from_secs(120);
/// How long finishing runs' logs may hold up an adapter's observations so their notices can
/// quote them.
const EARLY_COLLECTION_BUDGET: Duration = Duration::from_secs(3);
pub(super) const PREPARATION_BUDGET: Duration = Duration::from_secs(10 * 60);

/// Engine run directories live beside, never inside, the 0.2.x `<root>/runs`.
pub fn engine_root(remote_root: Option<&str>) -> String {
    remote_root.map_or_else(|| DEFAULT_ROOT.into(), |root| format!("{root}/engine"))
}

fn box_alias(target: &SshTarget) -> Result<String> {
    let identity =
        serde_json::to_vec(&(&target.dest, &target.extra_opts, &target.managed_generation))?;
    Ok(format!("orx-box-{}", &hex(&Sha256::digest(identity))[..16]))
}

/// The alias an OpenResearch run's box is reached through, once the box has an endpoint.
fn box_of(run: &StoredRun) -> Option<String> {
    match handle_of(run)? {
        Handle::OpenResearch { descriptor } | Handle::Legacy { descriptor }
            if descriptor.kind == "openresearch_job" =>
        {
            box_alias(&descriptor.openresearch_ssh_target()?).ok()
        }
        _ => None,
    }
}

/// What one adapter instance serves.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Ssh {
        host: String,
        root: String,
    },
    Slurm {
        host: String,
        root: String,
    },
    Local,
    Api {
        provider: String,
        account: ApiAccount,
    },
    OpenResearch {
        rental: Option<String>,
    },
}

impl Key {
    /// The adapter serving runs of `kind` on `target`: their host, namespace or address.
    fn of_kind(
        kind: &str,
        target: Option<String>,
        root: String,
        context: Option<String>,
    ) -> Result<Self> {
        let required_target = || {
            target
                .clone()
                .ok_or_else(|| anyhow!("The {kind} run has no target"))
        };
        Ok(match kind {
            "ssh_job" => Self::Ssh {
                host: required_target()?,
                root,
            },
            "slurm_job" => Self::Slurm {
                host: required_target()?,
                root,
            },
            "local_job" | "tinker_job" => Self::Local,
            "openresearch_job" => Self::OpenResearch { rental: None },
            kind => {
                api::provider(kind)?;
                Self::Api {
                    provider: kind.into(),
                    account: ApiAccount { target, context },
                }
            }
        })
    }

    fn of_launch(launch: &LaunchSpec) -> Result<Self> {
        let root = launch.options["root"].as_str().unwrap_or(DEFAULT_ROOT);
        let context = launch.options["context"].as_str().map(str::to_owned);
        Self::of_kind(&launch.kind, launch.target.clone(), root.into(), context)
    }

    pub(super) fn of_handle(handle: &Handle) -> Result<Self> {
        Ok(match handle {
            Handle::OpenResearch { descriptor } => Self::OpenResearch {
                rental: descriptor.job_id.clone(),
            },
            Handle::Ssh { host, root } => Self::Ssh {
                host: host.clone(),
                root: root.clone(),
            },
            Handle::Slurm { host, root, .. } => Self::Slurm {
                host: host.clone(),
                root: root.clone(),
            },
            Handle::Local { .. } | Handle::Tinker { .. } => Self::Local,
            Handle::Api {
                provider, account, ..
            } => Self::Api {
                provider: provider.clone(),
                account: account.clone(),
            },
            Handle::Legacy { descriptor } if descriptor.kind == "openresearch_job" => {
                Self::OpenResearch {
                    rental: descriptor.job_id.clone(),
                }
            }
            Handle::Legacy { descriptor } => Self::of_kind(
                &descriptor.kind,
                descriptor.namespace.clone(),
                engine_root(descriptor.remote_root.as_deref()),
                descriptor.context.clone(),
            )?,
        })
    }

    /// How long one `observe` may wait: host feeds long-poll, API accounts pace themselves.
    fn budget(&self) -> Duration {
        match self {
            Self::Ssh { .. } | Self::Slurm { .. } => Duration::from_secs(25),
            Self::Local => crate::config::paced(Duration::from_secs(1)),
            _ => Duration::from_secs(10),
        }
    }
}

/// A file the laptop kept is gone: reading again cannot bring it back.
fn missing_file(error: &crate::error::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

type HostCell = Arc<OnceCell<HostConn>>;

pub struct Runtime {
    engine: Arc<Engine>,
    clock: Arc<dyn Clock>,
    data_dir: PathBuf,
    store: OnceCell<Mutex<Store>>,
    /// `ssh -F` for every configured host; tests point it at a hermetic sshd.
    ssh_config: Option<PathBuf>,
    me: Weak<Runtime>,
    conns: Mutex<HashMap<(String, String), HostCell>>,
    auth: Mutex<HashMap<String, Arc<Auth>>>,
    hosts: Mutex<HashMap<Key, Arc<Ssh>>>,
    backends: Mutex<HashMap<Key, Arc<dyn Backend>>>,
    boxes: Mutex<HashMap<String, Arc<LegacyTransport>>>,
    watched: Mutex<HashMap<Key, watch::Sender<Vec<WatchedRun>>>>,
    /// Runs whose price this process has started reading.
    quoting: Mutex<std::collections::HashSet<String>>,
    changed: Notify,
    collect_now: Notify,
    /// Held while a local run is unfinished; a failure is kept so it is logged once.
    #[cfg(windows)]
    awake: Mutex<Option<std::io::Result<std::os::windows::io::OwnedHandle>>>,
}

impl Runtime {
    pub fn new(
        engine: Arc<Engine>,
        clock: Arc<dyn Clock>,
        data_dir: PathBuf,
        ssh_config: Option<PathBuf>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            engine,
            clock,
            data_dir,
            store: OnceCell::new(),
            ssh_config,
            me: me.clone(),
            conns: Mutex::default(),
            auth: Mutex::default(),
            hosts: Mutex::default(),
            backends: Mutex::default(),
            boxes: Mutex::default(),
            watched: Mutex::default(),
            quoting: Mutex::default(),
            changed: Notify::new(),
            collect_now: Notify::new(),
            #[cfg(windows)]
            awake: Mutex::default(),
        })
    }

    pub fn start(self: &Arc<Self>) {
        tokio::spawn(self.clone().supervise());
        tokio::spawn(self.clone().collect_pending());
        tokio::spawn(self.clone().backfill_prices());
        {
            tokio::spawn(crate::local::prices::keep_fresh());
            tokio::spawn(crate::local::spend::keep_modal_bills(self.data_dir.clone()));
        }
    }

    fn store(&self) -> Result<MutexGuard<'_, Store>> {
        let store = self
            .store
            .get_or_try_init(|| Store::open_at(self.data_dir.clone()).map(Mutex::new))?;
        Ok(lock(store))
    }

    fn conn(&self, alias: &str, root: &str, ssh_config: Option<PathBuf>) -> Result<HostConn> {
        let key = (alias.to_owned(), root.to_owned());
        let cell = lock(&self.conns).entry(key).or_default().clone();
        cell.get_or_try_init(|| {
            let auth = {
                let mut aliases = lock(&self.auth);
                match aliases.entry(alias.into()) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.get().clone(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(Auth::new(&*self.store()?, alias)?).clone()
                    }
                }
            };
            let conn = HostConn::start_shared(
                Config {
                    alias: alias.into(),
                    root: root.into(),
                    ssh_config,
                    #[cfg(unix)]
                    control_dir: control_dir(&self.data_dir),
                    binary_dir: None,
                    #[cfg(unix)]
                    sharing_home: crate::config::home_dir(),
                    askpass_executable: crate::paths::spawnable_exe()?,
                },
                Store::open_at(self.data_dir.clone())?,
                self.clock.clone(),
                auth,
            )?;
            let mut state = conn.state();
            let engine = self.engine.clone();
            let me = self.me.clone();
            let alias = alias.to_owned();
            let root = root.to_owned();
            tokio::spawn(async move {
                let mut live = false;
                loop {
                    let snapshot = state.borrow_and_update().clone();
                    let now = snapshot.status == Status::Live;
                    if now && !live {
                        if let Some(Err(error)) =
                            me.upgrade().map(|me| me.host_returned(&alias, &root))
                        {
                            eprintln!("orx up: {alias}: log collection: {error:#}");
                        }
                    }
                    live = now;
                    engine.bus.publish(super::bus::RunEvent::Host {
                        alias: alias.clone(),
                        root: root.clone(),
                        state: snapshot,
                    });
                    if state.changed().await.is_err() {
                        break;
                    }
                }
            });
            Ok::<_, crate::error::Error>(conn)
        })
        .cloned()
    }

    /// Ssh and Slurm keep separate feeds over the one connection to a host.
    fn ssh(&self, key: &Key) -> Result<Arc<Ssh>> {
        let (Key::Ssh { host, root } | Key::Slurm { host, root }) = key else {
            bail!("{key:?} is not an SSH host");
        };
        if let Some(ssh) = lock(&self.hosts).get(key) {
            return Ok(ssh.clone());
        }
        let conn = self.conn(host, root, self.ssh_config.clone())?;
        let ssh = Arc::new(Ssh::new(host.clone(), root.clone(), conn));
        Ok(lock(&self.hosts).entry(key.clone()).or_insert(ssh).clone())
    }

    fn backend_for(&self, key: &Key) -> Result<Arc<dyn Backend>> {
        if let Some(backend) = lock(&self.backends).get(key) {
            return Ok(backend.clone());
        }
        let clock = self.clock.clone();
        let spools = self.data_dir.join("run-logs");
        let backend: Arc<dyn Backend> = match key {
            Key::Ssh { .. } => self.ssh(key)?,
            Key::Slurm { .. } => Arc::new(Slurm::new(self.ssh(key)?, clock)),
            Key::Local => Arc::new(Local::new(self.data_dir.join("local-runs"))),
            Key::Api { provider, account } => {
                (api::provider(provider)?.build)(account, clock, spools)?
            }
            Key::OpenResearch { .. } => {
                let me = self.me.clone();
                Arc::new(openresearch::OpenResearch::new(
                    self.engine.clone(),
                    Arc::new(move |target: &SshTarget| {
                        me.upgrade()
                            .ok_or_else(|| anyhow!("The run engine stopped"))?
                            .box_transport(target)
                    }),
                ))
            }
        };
        Ok(lock(&self.backends)
            .entry(key.clone())
            .or_insert(backend)
            .clone())
    }

    fn key(&self, run: &StoredRun) -> Result<Key> {
        if let Some(handle) = handle_of(run) {
            return Key::of_handle(&handle);
        }
        let launch = self
            .store()?
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch)
            .ok_or_else(|| anyhow!("Run {} has neither a handle nor a launch intent", run.id))?;
        Key::of_launch(&launch)
    }

    /// An OpenResearch box is reached through a generated `ssh -F` file that layers its
    /// endpoint over the user's own configuration.
    fn box_transport(&self, target: &SshTarget) -> Result<Arc<LegacyTransport>> {
        let alias = box_alias(target)?;
        if let Some(transport) = lock(&self.boxes).get(&alias) {
            return Ok(transport.clone());
        }
        let (user, hostname) = target
            .dest
            .split_once('@')
            .ok_or_else(|| anyhow!("Box endpoint {} has no user", target.dest))?;
        let mut config = format!("Host {alias}\n  HostName {hostname}\n  User {user}\n");
        let mut options = target.extra_opts.iter();
        while let Some(flag) = options.next() {
            let value = options
                .next()
                .ok_or_else(|| anyhow!("Box SSH option {flag} has no value"))?;
            match flag.as_str() {
                "-p" => config.push_str(&format!("  Port {value}\n")),
                "-o" => {
                    let (name, value) = value
                        .split_once('=')
                        .ok_or_else(|| anyhow!("Unexpected box SSH option {value}"))?;
                    config.push_str(&format!("  {name} {value}\n"));
                }
                _ => bail!("Unexpected box SSH option {flag}"),
            }
        }
        if crate::config::home_dir().is_some_and(|home| home.join(".ssh/config").is_file()) {
            config.push_str("Host *\n  Include ~/.ssh/config\n");
        }
        let directory = self.data_dir.join("engine-ssh");
        std::fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{alias}.config"));
        crate::local::git::atomic_write_with_mode(&path, config.as_bytes(), Some(0o600))?;
        let conn = self.conn(&alias, DEFAULT_ROOT, Some(path))?;
        let ssh = Arc::new(Ssh::new(alias.clone(), DEFAULT_ROOT.into(), conn));
        let transport = Arc::new(LegacyTransport::new(ssh, self.data_dir.join("run-logs")));
        Ok(lock(&self.boxes).entry(alias).or_insert(transport).clone())
    }

    async fn supervise(self: Arc<Self>) {
        let home = crate::config::home_dir();
        let mut retired = home.is_none();
        let mut retire_after = tokio::time::Instant::now();
        loop {
            if !retired && tokio::time::Instant::now() >= retire_after {
                match self
                    .engine
                    .retire_ssh_config(home.as_deref().unwrap_or(Path::new("/")))
                {
                    Ok(done) => retired = done,
                    Err(error) => {
                        retire_after = tokio::time::Instant::now() + Duration::from_secs(300);
                        eprintln!(
                            "orx up: could not retire the 0.2.x SSH configuration: {error:#}"
                        );
                    }
                }
            }
            if let Err(error) = self.tick() {
                eprintln!("orx up: run engine: {error:#}");
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = self.changed.notified() => {}
            }
        }
    }

    fn tick(self: &Arc<Self>) -> Result<()> {
        self.engine.scan_legacy()?;
        self.engine.check_outages()?;
        let store = self.store()?;
        // Deleted from the dashboard or the CLI alike.
        let deleted = |run: &str| store.get_run(run).is_ok_and(|row| row.is_none());
        let backends: Vec<_> = lock(&self.backends).values().cloned().collect();
        for backend in backends {
            backend.forget_logs(&deleted);
        }
        let runs = store.list_engine_runs()?;
        drop(store);
        // A run no longer watched has ended; its price read, if any, goes on without it.
        lock(&self.quoting).retain(|id| runs.iter().any(|run| run.id == *id));
        let mut watch: HashMap<Key, Vec<WatchedRun>> = HashMap::new();
        #[cfg(windows)]
        let mut local_unfinished = false;
        for run in runs {
            // 0.2.x rows are touched only once adoption holds their locks.
            if !is_engine_row(&run) && !self.engine.holds(&run.id) {
                continue;
            }
            let key = match self.key(&run) {
                Ok(key) => key,
                Err(error) => {
                    self.engine.unreconciled(&run.id, &error)?;
                    continue;
                }
            };
            #[cfg(windows)]
            {
                local_unfinished |= key == Key::Local && !crate::local::is_terminal(&run.status);
            }
            match handle_of(&run) {
                Some(handle) => watch
                    .entry(key)
                    .or_default()
                    .push(WatchedRun { id: run.id, handle }),
                None => {
                    let me = self.clone();
                    tokio::spawn(async move {
                        let result = match me.backend_for(&key) {
                            Ok(backend) => me.engine.recover(backend.as_ref(), &run.id).await,
                            Err(error) => me.engine.unreconciled(&run.id, &error),
                        };
                        if let Err(error) = result {
                            eprintln!("orx up: run {}: recovery: {error:#}", run.id);
                        }
                    });
                }
            }
        }
        #[cfg(windows)]
        {
            let mut awake = lock(&self.awake);
            if !local_unfinished {
                *awake = None;
            } else {
                // Renewed every tick: Windows ends power requests on lid close or Start → Sleep.
                let held = super::adapters::local::keep_awake();
                if let Err(error) = &held {
                    if !matches!(*awake, Some(Err(_))) {
                        eprintln!(
                            "orx up: could not keep this machine awake for local runs: {error}"
                        );
                    }
                }
                *awake = Some(held);
            }
        }
        for run_id in self.engine.notify_due()? {
            let row = self.store()?.get_run(&run_id)?;
            let Some(key) = row.and_then(|run| self.key(&run).ok()) else {
                continue;
            };
            let me = self.clone();
            tokio::spawn(async move {
                let result = match me.backend_for(&key) {
                    Ok(backend) => me
                        .engine
                        .deliver_notify(backend.as_ref(), &run_id)
                        .await
                        .map(|_| ()),
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    eprintln!("orx up: run {run_id}: notify: {error:#}");
                }
            });
        }

        let mut senders = lock(&self.watched);
        senders.retain(|key, sender| {
            if watch.contains_key(key) {
                return true;
            }
            sender.send_if_modified(|runs| !std::mem::take(runs).is_empty());
            !matches!(key, Key::OpenResearch { rental: Some(_) })
        });
        lock(&self.backends).retain(|key, _| {
            !matches!(key, Key::OpenResearch { rental: Some(_) }) || watch.contains_key(key)
        });
        for (key, runs) in watch {
            let ids =
                |runs: &[WatchedRun]| runs.iter().map(|run| run.id.clone()).collect::<Vec<_>>();
            match senders.get(&key) {
                Some(sender) => {
                    sender.send_if_modified(|current| {
                        let modified = ids(current) != ids(&runs);
                        *current = runs;
                        modified
                    });
                }
                None => {
                    let (sender, receiver) = watch::channel(runs);
                    tokio::spawn(self.clone().observe(key.clone(), receiver));
                    senders.insert(key, sender);
                }
            }
        }

        drop(senders);
        self.retire_boxes()?;
        self.engine.store().migrate_run_wakeups()
    }

    /// Stops dialing a box no unfinished run or pending log collection needs, and forgets its
    /// connection state.
    fn retire_boxes(&self) -> Result<()> {
        // Taken before reading runs: a box connection exists only once its run's endpoint is stored.
        let mut retired: std::collections::HashSet<String> = lock(&self.conns)
            .keys()
            .map(|(alias, _)| alias.clone())
            .collect();
        let store = self.store()?;
        let mut needed = std::collections::HashSet::new();
        for run in store.list_engine_runs()? {
            needed.extend(box_of(&run));
        }
        for run_id in store.pending_log_collections()? {
            needed.extend(store.get_run(&run_id)?.as_ref().and_then(box_of));
        }
        retired.extend(store.engine_hosts()?.into_iter().map(|(alias, ..)| alias));
        retired.retain(|alias| super::transport::managed(alias) && !needed.contains(alias));
        drop(store);
        if retired.is_empty() {
            return Ok(());
        }
        lock(&self.boxes).retain(|alias, _| !retired.contains(alias));
        lock(&self.conns).retain(|(alias, _), _| !retired.contains(alias));
        lock(&self.auth).retain(|alias, _| !retired.contains(alias));
        // A closing connection may save once more; the next tick forgets it again.
        let store = self.store()?;
        for alias in &retired {
            store.forget_engine_host(alias)?;
        }
        Ok(())
    }

    /// One loop per adapter. A changed watch set interrupts a pending long poll.
    async fn observe(self: Arc<Self>, key: Key, mut runs: watch::Receiver<Vec<WatchedRun>>) {
        let mut first_signal = 0;
        let mut overrunning = false;
        loop {
            let watched = runs.borrow_and_update().clone();
            if watched.is_empty() {
                if runs.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let backend = match self.backend_for(&key) {
                Ok(backend) => backend,
                Err(error) => {
                    for run in &watched {
                        if let Err(error) = self.engine.unreconciled(&run.id, &error) {
                            eprintln!("orx up: run {}: {error:#}", run.id);
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
            };
            self.quote(&backend, &watched);
            let started = tokio::time::Instant::now();
            let observations = tokio::select! {
                observations = backend.observe(&watched, key.budget()) => observations,
                changed = runs.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    continue;
                }
            };
            let finished = observations
                .iter()
                .any(|(_, observation)| observation.ends_run());
            if finished {
                let collecting = self.collect_logs(backend.as_ref(), &watched, &observations);
                // Other runs' phases wait on this; what is left resumes in `collect_pending`.
                let _ = tokio::time::timeout(EARLY_COLLECTION_BUDGET, collecting).await;
            }
            self.engine
                .apply_observations(backend.as_ref(), &watched, observations)
                .await;
            let budget = EARLY_COLLECTION_BUDGET;
            let overran = self
                .collect_signals(backend.as_ref(), &watched, budget, &mut first_signal)
                .await;
            if overran && !overrunning {
                eprintln!(
                    "orx up: {key:?}: live signal collection needs more than {budget:?} a tick; runs it does not reach wait for the next"
                );
            }
            overrunning = overran;
            if finished {
                self.changed.notify_one();
            }
            // Adapters that are not yet due answer at once; never spin on them.
            tokio::time::sleep_until(started + crate::config::paced(Duration::from_secs(1))).await;
        }
    }

    /// Reads the price of each run that has none, once per run while it is watched, with a few
    /// retries. A run whose price can't be read stays unpriced; its launch never waits on it.
    fn quote(&self, backend: &Arc<dyn Backend>, watched: &[WatchedRun]) {
        for run in watched {
            if !lock(&self.quoting).insert(run.id.clone()) {
                continue;
            }
            let launch = match self
                .store()
                .and_then(|store| store.unpriced_launch(&run.id))
            {
                Ok(Some(launch)) => launch,
                Ok(None) => continue,
                Err(error) => {
                    eprintln!(
                        "orx up: run {}: could not read its launch: {error:#}",
                        run.id
                    );
                    lock(&self.quoting).remove(&run.id);
                    continue;
                }
            };
            let (backend, run, me) = (backend.clone(), run.clone(), self.me.clone());
            tokio::spawn(async move {
                let mut wait = Duration::from_secs(30);
                for attempt in 1..=3 {
                    let read = tokio::time::timeout(
                        Duration::from_secs(120),
                        backend.quote(&run, &launch),
                    )
                    .await
                    .unwrap_or_else(|_| Err(anyhow!("no answer within 2 minutes")));
                    let error = match read {
                        Ok(None) => return,
                        Ok(Some(quote)) => match me.upgrade() {
                            Some(me) => match me
                                .store()
                                .and_then(|store| store.record_run_price(&run.id, &quote))
                            {
                                Ok(_) => return,
                                Err(error) => error,
                            },
                            None => return,
                        },
                        Err(error) => error,
                    };
                    eprintln!(
                        "orx up: run {}: could not read its price (attempt {attempt} of 3): {error:#}",
                        run.id
                    );
                    if attempt < 3 {
                        tokio::time::sleep(crate::config::paced(wait)).await;
                        wait *= 4;
                    }
                }
            });
        }
    }

    /// Prices, one at a time and at today's list price, the runs that finished before orx read
    /// prices; one that fails is tried again when `orx up` next starts.
    async fn backfill_prices(self: Arc<Self>) {
        let runs = match self
            .store()
            .and_then(|store| store.unpriced_finished(&crate::local::spend::LIST_PRICED))
        {
            Ok(runs) => runs,
            Err(error) => {
                eprintln!("orx up: could not list the finished runs that have no price: {error:#}");
                return;
            }
        };
        for run_id in runs {
            let priced = async {
                let (run, launch) = {
                    let store = self.store()?;
                    (store.get_run(&run_id)?, store.unpriced_launch(&run_id)?)
                };
                let (Some(run), Some(launch)) = (run, launch) else {
                    return Ok(());
                };
                let Some(handle) = handle_of(&run) else {
                    return Ok(());
                };
                let backend = self.backend(&run)?;
                let watched = WatchedRun { id: run.id, handle };
                let quote = tokio::time::timeout(
                    Duration::from_secs(120),
                    backend.quote(&watched, &launch),
                )
                .await
                .unwrap_or_else(|_| Err(anyhow!("no answer within 2 minutes")))?;
                if let Some(quote) = quote {
                    self.store()?.record_run_price(&run_id, &quote)?;
                }
                Ok::<_, crate::error::Error>(())
            };
            if let Err(error) = priced.await {
                eprintln!("orx up: run {run_id}: could not price it after it finished: {error:#}");
            }
        }
    }

    /// One turn of live collection, from `next` round the batch until `budget` runs out. A run
    /// the budget did not finish keeps its availability and is first on the next tick; the
    /// result says whether that happened.
    async fn collect_signals(
        &self,
        backend: &dyn Backend,
        watched: &[WatchedRun],
        budget: Duration,
        next: &mut usize,
    ) -> bool {
        let deadline = tokio::time::Instant::now() + budget;
        let first = *next % watched.len();
        for (turn, run) in watched
            .iter()
            .cycle()
            .skip(first)
            .take(watched.len())
            .enumerate()
        {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let collect = super::adapters::signals::collect(
                &self.data_dir,
                backend,
                run,
                false,
                self.engine.clock.wall_ms(),
                || self.store()?.run_patterns(&run.id),
            );
            let collected = if remaining.is_zero() {
                None
            } else {
                tokio::time::timeout(remaining, collect).await.ok()
            };
            let Some(collected) = collected else {
                // Past the first turn, so a run slower than the whole budget cannot hold the rest.
                *next = first + turn.max(1);
                return true;
            };
            if let Err(error) = collected {
                if let Err(error) = super::adapters::signals::availability(
                    &self.data_dir,
                    &run.id,
                    "stale",
                    Some(&format!("{error:#}")),
                ) {
                    eprintln!("orx up: run {} signal availability: {error:#}", run.id);
                }
            }
        }
        *next = first + 1;
        false
    }

    /// Starts keeping the log of every run about to become terminal, so later reads need no
    /// host. What the early budget leaves is finished by [`Self::collect_pending`].
    async fn collect_logs(
        &self,
        backend: &dyn Backend,
        watched: &[WatchedRun],
        observations: &[(String, Observation)],
    ) {
        for run in watched {
            let Some((_, exit)) = observations
                .iter()
                .find(|(id, observation)| *id == run.id && observation.ends_run())
            else {
                continue;
            };
            let terminal = self
                .store()
                .and_then(|store| store.get_run(&run.id))
                .ok()
                .flatten()
                .and_then(|row| Phase::parse(&row.status))
                .is_none_or(Phase::is_terminal);
            if terminal {
                continue;
            }
            let local_exit = matches!(Key::of_handle(&run.handle), Ok(Key::Local))
                && matches!(
                    exit,
                    Observation::Exited { .. }
                        | Observation::Cancelled { .. }
                        | Observation::CancelReceipt { remaining: 0, .. }
                        | Observation::Failed {
                            finished_at: Some(_),
                            ..
                        }
                );
            let collected = async {
                if self.collect(backend, run, COLLECTION_BUDGET).await?
                    && local_exit
                    && self.engine.read_notify(backend, &run.id, true).await?
                {
                    self.store()?.finish_log_collection(&run.id)?;
                }
                Ok::<_, crate::error::Error>(())
            };
            if let Err(error) = collected.await {
                eprintln!("orx up: run {}: log collection: {error:#}", run.id);
            }
        }
    }

    /// Retries finished runs' collection debts across restarts.
    /// A starting engine retries them all at once.
    async fn collect_pending(self: Arc<Self>) {
        if let Err(error) = self
            .store()
            .and_then(|store| store.retry_log_collections_now(None))
        {
            eprintln!("orx up: log collection: {error:#}");
        }
        if let Err(error) = self
            .store()
            .and_then(|store| store.retry_signal_collections_now(None))
        {
            eprintln!("orx up: signal collection: {error:#}");
        }
        let mut events = self.engine.bus.subscribe();
        loop {
            let due = self.store().and_then(|store| {
                let mut due = store.due_log_collections(10)?;
                due.extend(store.pending_signal_collections(true, 10)?);
                due.sort();
                due.dedup();
                Ok(due)
            });
            match due {
                Ok(due) => {
                    let full = due.len() == 10;
                    let runtime = self.as_ref();
                    futures::future::join_all(due.iter().map(|run_id| async move {
                        if let Err(error) = runtime.collect_finished(run_id).await {
                            eprintln!("orx up: run {run_id}: final collection: {error:#}");
                        }
                    }))
                    .await;
                    if full
                        && self
                            .store()
                            .and_then(|store| store.due_log_collections(10))
                            .is_ok_and(|next| due.iter().any(|id| !next.contains(id)))
                    {
                        continue;
                    }
                }
                Err(error) => eprintln!("orx up: final collection: {error:#}"),
            }
            let tick = tokio::time::sleep(Duration::from_secs(30));
            tokio::pin!(tick);
            loop {
                tokio::select! {
                    _ = &mut tick => break,
                    _ = self.collect_now.notified() => break,
                    event = events.recv() => match event {
                        // A run that just ended owes its final collection now, not at the next tick.
                        Ok(super::bus::RunEvent::Changed { phase, .. }) if phase.is_terminal() => break,
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            (&mut tick).await;
                            break;
                        }
                    },
                }
            }
        }
    }

    async fn collect_finished(&self, run_id: &str) -> Result<()> {
        let Some(run) = self.store()?.get_run(run_id)? else {
            return Ok(());
        };
        let refold = self.store()?.signal_refold_ready(run_id)?;
        let collected = async {
            let Some(handle) = handle_of(&run) else {
                let store = self.store()?;
                store.finish_signal_collection(run_id)?;
                store.finish_log_collection(run_id)?;
                if store.signal_refold_ready(run_id)? {
                    store.finish_signal_refold(run_id, &store.run_patterns(run_id)?)?;
                }
                return Ok(());
            };
            let data_as_of = run.ended_at.unwrap_or(self.engine.clock.wall_ms());
            if refold {
                return self.refold_signals(&run, handle).await;
            }
            let run = WatchedRun { id: run.id, handle };
            let backend = self.backend_for(&Key::of_handle(&run.handle)?)?;
            if !self.store()?.log_output_collected(run_id)? {
                if !self
                    .collect(backend.as_ref(), &run, COLLECTION_BUDGET)
                    .await?
                {
                    return Ok(());
                }
                let (_, state) = self.engine.load(run_id)?;
                if state.contact != crate::store::Contact::Live {
                    return Ok(());
                }
                if !self.engine.deliver_notify(backend.as_ref(), run_id).await? {
                    bail!("Final notify collection is still pending");
                }
                self.store()?.checkpoint_log_collection(run_id)?;
            }
            let signals_pending = self.store()?.signal_collection_pending(run_id)?;
            if self.store()?.log_collection_pending(run_id)? {
                if signals_pending {
                    let deadline = tokio::time::Instant::now() + crate::config::paced(EARLY_COLLECTION_BUDGET);
                    let attempt = self.drive_signals(backend.as_ref(), &run, false, &SignalHost::Has, data_as_of, deadline);
                    let recorded = match tokio::time::timeout(EARLY_COLLECTION_BUDGET, attempt).await {
                        Ok(Ok(_)) => Ok(()),
                        Ok(Err(error)) => match error.downcast_ref::<super::adapters::signals::HostGone>() {
                            Some(gone) => super::adapters::signals::host_gone(&self.data_dir, run_id, &gone.0),
                            None => super::adapters::signals::delayed(&self.data_dir, run_id, &format!("{error:#}")),
                        },
                        Err(_) => super::adapters::signals::delayed(&self.data_dir, run_id, "Final signal collection did not reach the end of the log within its time bound"),
                    };
                    if let Err(error) = recorded {
                        eprintln!("orx up: run {run_id} signals: {error:#}");
                    }
                }
                backend.finish(&run).await?;
                {
                    let store = self.store()?;
                    let tx = store.begin_immediate()?;
                    store.finish_log_collection(run_id)?;
                    store.queue_finished_remote_cleanup(run_id)?;
                    tx.commit()?;
                }
                backend.unwatch(&run).await;
            }
            if signals_pending {
                if let Err(error) = self.settle_signals(backend.as_ref(), &run, data_as_of).await {
                    if let Err(error) = self.defer_signals(&run, &format!("{error:#}")) {
                        eprintln!("orx up: run {run_id} signals: {error:#}");
                    }
                }
            }
            Ok(())
        }
        .await;
        if let Err(error) = &collected {
            let error = format!("{error:#}");
            if !refold
                && self.store()?.log_collection_pending(run_id)?
                && self.store()?.defer_log_collection(run_id, &error)?
            {
                let body = format!(
                    "[orx] Run `{run_id}`'s output collection could not finish ({error}). orx keeps retrying hourly, and at once when its host reconnects."
                );
                self.engine.attention(run_id, "log-collection", &body)?;
            }
        }
        if !refold && self.store()?.signal_refold_ready(run_id)? {
            self.store()?.retry_signal_collections_now(Some(run_id))?;
            self.collect_now.notify_one();
        }
        self.engine
            .bus
            .publish(super::bus::RunEvent::LogCollection {
                run_id: run_id.into(),
            });
        collected
    }

    async fn refold_signals(&self, row: &StoredRun, handle: Handle) -> Result<()> {
        use super::adapters::signals::{availability, collect_kept, REFOLD_FAILED};

        let as_of = row.ended_at.unwrap_or(row.updated_at);
        let started = self
            .store()?
            .engine_run_state(&row.id)?
            .and_then(|state| state.started_at)
            .unwrap_or(row.created_at);
        let duration = u64::try_from(as_of.saturating_sub(started))
            .ok()
            .map(Duration::from_millis);
        let run = WatchedRun {
            id: row.id.clone(),
            handle,
        };
        let desired = || self.store()?.run_patterns(&run.id);
        let config = desired()?;
        let pass = async {
            if crate::commands::up::api_v2::kept_log(&self.data_dir, &run.id)?
                .iter()
                .all(|range| range.len == 0)
            {
                return Ok(None);
            }
            collect_kept(
                &self.data_dir,
                &run,
                self.engine.clock.wall_ms(),
                as_of,
                tokio::time::Instant::now() + crate::config::paced(Duration::from_secs(2)),
                duration,
                desired,
            )
            .await
            .map(Some)
        };
        let reason = match pass.await {
            Ok(Some(true)) => None,
            Ok(Some(false)) => {
                self.store()?.retry_signal_collections_now(Some(&run.id))?;
                self.collect_now.notify_one();
                return Ok(());
            }
            Ok(None) => Some("This run has no saved log to read again with the new patterns.".into()),
            Err(error) if missing_file(&error) => Some(format!(
                "This run's saved log is missing and couldn't be read again with the new patterns. {error:#}"
            )),
            Err(error) => {
                let notify = {
                    let store = self.store()?;
                    let tx = store.begin_immediate()?;
                    if store.run_patterns(&run.id)? != config {
                        return Ok(());
                    }
                    let notify = store.defer_signal_collection(&run.id)?;
                    tx.commit()?;
                    notify
                };
                let reason = format!(
                    "Couldn't read the saved log again with the new patterns. {error:#}"
                );
                availability(&self.data_dir, &run.id, REFOLD_FAILED, Some(&reason))?;
                if notify {
                    self.engine.attention(
                        &run.id,
                        "signal-refold",
                        &format!("[orx] Run `{}`. {reason} OpenResearch is retrying hourly.", run.id),
                    )?;
                }
                return Ok(());
            }
        };
        if let Some(reason) = reason {
            availability(&self.data_dir, &run.id, REFOLD_FAILED, Some(&reason))?;
        }
        self.store()?.finish_signal_refold(&run.id, &config)?;
        self.collect_now.notify_one();
        Ok(())
    }

    /// Runs the end-of-run decision for a run's signals until it asks for something other than
    /// reading: the release, a retry or a settlement. Every read must advance the checkpoint.
    /// A kept fold reads until `deadline`, then answers `FoldKept` to be continued.
    async fn drive_signals(
        &self,
        backend: &dyn Backend,
        run: &WatchedRun,
        released: bool,
        host: &SignalHost,
        data_as_of: i64,
        deadline: tokio::time::Instant,
    ) -> Result<SignalNext> {
        let mut contended = 0;
        loop {
            let held = self.held_signals(&run.id);
            let kept = crate::commands::up::api_v2::kept_log(&self.data_dir, &run.id)?;
            let now = self.engine.clock.wall_ms();
            let next = super::adapters::signals::decide(
                released,
                host,
                held.as_ref().map(Option::as_ref).map_err(String::as_str),
                &kept,
            );
            let before = self.signal_progress(&run.id);
            let desired = || self.store()?.run_patterns(&run.id);
            let read = match next {
                SignalNext::AskHost => {
                    super::adapters::signals::collect(
                        &self.data_dir,
                        backend,
                        run,
                        true,
                        now,
                        desired,
                    )
                    .await
                }
                SignalNext::FoldKept => {
                    let pass = super::adapters::signals::collect_kept(
                        &self.data_dir,
                        run,
                        now,
                        data_as_of,
                        deadline,
                        None,
                        desired,
                    );
                    match pass.await {
                        Ok(false) => return Ok(SignalNext::FoldKept),
                        Err(error) if missing_file(&error) => {
                            let cause =
                                format!("Part of the run's saved log is missing: {error:#}");
                            return Ok(SignalNext::Settle(Some(cause)));
                        }
                        read => read,
                    }
                }
                next => return Ok(next),
            };
            if let Err(error) = read {
                let busy = error.chain().any(|cause| {
                    cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::WouldBlock)
                });
                if !busy {
                    return Err(error);
                }
                // Live collection may hold the checkpoint for a moment; a holder that stays is another process.
                contended += 1;
                if contended == 5 {
                    bail!(
                        "Another orx process is reading run {}'s signal checkpoint",
                        run.id
                    );
                }
                tokio::time::sleep(crate::config::paced(Duration::from_millis(200))).await;
                continue;
            }
            if self.signal_progress(&run.id) == before {
                bail!("Reading run {}'s signals made no progress", run.id);
            }
        }
    }

    /// After the release: settles the run's signal debt, or leaves it open to retry.
    async fn settle_signals(
        &self,
        backend: &dyn Backend,
        run: &WatchedRun,
        data_as_of: i64,
    ) -> Result<()> {
        let before = self.signal_progress(&run.id);
        let host = if matches!(
            Key::of_handle(&run.handle),
            Ok(Key::OpenResearch { .. } | Key::Api { .. })
        ) {
            SignalHost::Gone(format!("The machine that ran {} was released", run.id))
        } else {
            match tokio::time::timeout(EARLY_COLLECTION_BUDGET, Self::log_info(backend, run)).await
            {
                Ok(Ok(Some(_))) => SignalHost::Has,
                Ok(Ok(None)) => {
                    SignalHost::Gone(format!("The host no longer has run {}'s log", run.id))
                }
                Ok(Err(error)) => SignalHost::Unreachable(format!("{error:#}")),
                Err(_) => SignalHost::Unreachable("The host did not answer in time".into()),
            }
        };
        // A kept fold yields at its paced deadline; the bound that calls a pass stuck is real I/O.
        let deadline =
            tokio::time::Instant::now() + crate::config::paced(EARLY_COLLECTION_BUDGET) / 2;
        let driven = self.drive_signals(backend, run, true, &host, data_as_of, deadline);
        let next = match tokio::time::timeout(EARLY_COLLECTION_BUDGET, driven).await {
            Ok(next) => next?,
            Err(_) if self.signal_progress(&run.id) != before => SignalNext::AskHost,
            Err(_) => bail!("Reading run {}'s signals made no progress in time", run.id),
        };
        let cause = match next {
            // A pass that made progress is due again at once, after the other runs' turns.
            SignalNext::AskHost | SignalNext::FoldKept => {
                self.store()?.retry_signal_collections_now(Some(&run.id))?;
                self.collect_now.notify_one();
                return Ok(());
            }
            SignalNext::Settle(cause) => cause,
            SignalNext::Retry(cause) => bail!("{cause}"),
            SignalNext::Release => {
                unreachable!("the release precedes settling")
            }
        };
        if let Some(cause) = cause {
            let cause = cause.trim_end_matches(['.', ' ']);
            super::adapters::signals::settle_incomplete(&self.data_dir, &run.id, cause)?;
            let status = super::adapters::signals::read_availability(&self.data_dir, &run.id)?;
            let cause = status
                .as_ref()
                .filter(|value| value["state"] == "incomplete")
                .and_then(|value| value["reason"].as_str())
                .unwrap_or(cause);
            let kept = self.held_signals(&run.id).is_ok_and(|s| s.is_some());
            self.engine.attention(
                &run.id,
                INCOMPLETE_SIGNAL_NOTICE,
                &RunNotice::signal_collection_failed(&run.id, cause, kept),
            )?;
        } else {
            super::adapters::signals::availability(&self.data_dir, &run.id, "cached", None)?;
        }
        let store = self.store()?;
        let tx = store.begin_immediate()?;
        store.finish_signal_collection(&run.id)?;
        store.queue_finished_remote_cleanup(&run.id)?;
        tx.commit()?;
        Ok(())
    }

    /// Retries the deduplicated notice so a crash after the seventh attempt cannot skip it.
    fn defer_signals(&self, run: &WatchedRun, cause: &str) -> Result<()> {
        if self.store()?.defer_signal_collection(&run.id)? {
            let host = match Key::of_handle(&run.handle) {
                Ok(Key::Ssh { host, .. } | Key::Slurm { host, .. }) => host,
                Ok(Key::Local) => "this computer".into(),
                Ok(Key::Api { provider, .. }) => provider,
                Ok(Key::OpenResearch { .. }) => "its OpenResearch box".into(),
                Err(_) => "its host".into(),
            };
            self.engine.attention(
                &run.id,
                "signal-collection",
                &format!(
                    "[orx] Run `{}`'s signals could not be read from {host} ({cause}). orx keeps retrying hourly, and at once when its host reconnects.",
                    run.id
                ),
            )?;
        }
        super::adapters::signals::availability(&self.data_dir, &run.id, "stale", Some(cause))
    }

    fn signals_path(&self, run: &str) -> PathBuf {
        self.data_dir
            .join("run-signals")
            .join(format!("{run}.json"))
    }

    /// The run's signal checkpoint, or why it cannot be read: one set aside as corrupt counts.
    fn held_signals(&self, run: &str) -> Result<Option<orx_signals::Snapshot>, String> {
        let path = self.signals_path(run);
        let held = super::adapters::local::signals::load(&path)
            .map_err(|error| format!("Run {run}'s signal checkpoint cannot be read: {error}"))?;
        if held.is_some() {
            return Ok(held);
        }
        let prefix = format!("{run}.corrupt-");
        let retained = std::fs::read_dir(path.parent().unwrap())
            .into_iter()
            .flatten()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with(&prefix));
        match retained {
            Some(entry) => Err(format!(
                "Run {run}'s signal checkpoint could not be read; it is kept at {}",
                entry.path().display()
            )),
            None => Ok(None),
        }
    }

    fn signal_progress(&self, run: &str) -> [Option<(String, u64)>; 2] {
        let path = self.signals_path(run);
        [path.with_extension("replay"), path].map(|path| {
            super::adapters::local::signals::load(&path)
                .ok()
                .flatten()
                .map(|s| (s.generation, s.rev))
        })
    }

    fn host_returned(&self, alias: &str, root: &str) -> Result<()> {
        let store = self.store()?;
        let mut pending = store.pending_log_collections()?;
        pending.extend(store.pending_signal_collections(false, usize::MAX / 2)?);
        pending.sort();
        pending.dedup();
        for run_id in pending {
            let on_host = store
                .get_run(&run_id)?
                .is_some_and(|run| match box_of(&run) {
                    Some(host) => host == alias && root == DEFAULT_ROOT,
                    None => handle_of(&run)
                        .and_then(|handle| Key::of_handle(&handle).ok())
                        .is_some_and(|key| {
                            matches!(&key, Key::Ssh { host, root: r } | Key::Slurm { host, root: r }
                            if host == alias && r == root)
                        }),
                });
            if on_host {
                store.retry_log_collections_now(Some(&run_id))?;
                store.retry_signal_collections_now(Some(&run_id))?;
                self.collect_now.notify_one();
            }
        }
        Ok(())
    }

    async fn collect(
        &self,
        backend: &dyn Backend,
        run: &WatchedRun,
        budget: Duration,
    ) -> Result<bool> {
        let mut progressed = false;
        let collected = async {
            backend.drain_log(run).await?;
            Self::collect_log(&self.data_dir, backend, run, &mut progressed).await
        };
        match tokio::time::timeout(budget, collected).await {
            Ok(result) => result?,
            Err(_) if progressed => return Ok(false),
            Err(_) => bail!("timed out without keeping more log bytes"),
        }
        Ok(true)
    }

    /// Keeps the log by the keep policy, up to the length the host reported when collection
    /// started. A partial range resumes from the length its marker records as synced, when it
    /// was started for this generation at this offset; every page checks the generation.
    pub(crate) async fn collect_log(
        data_dir: &Path,
        backend: &dyn Backend,
        run: &WatchedRun,
        progressed: &mut bool,
    ) -> Result<()> {
        let Some(info) = Self::log_info(backend, run).await? else {
            return Ok(());
        };
        let ident = info.ident;
        let directory = data_dir.join("run-logs");
        for suffix in ["log", "tail.log"] {
            let part = directory.join(format!("{}.{suffix}.part", run.id));
            let marker = directory.join(format!("{}.{suffix}.part.json", run.id));
            let obsolete = std::fs::read(&marker)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<(FileIdent, u64, u64)>(&bytes).ok())
                .is_some_and(|(generation, _, _)| generation != ident);
            if obsolete {
                for path in [part, marker] {
                    match std::fs::remove_file(path) {
                        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                            return Err(error.into());
                        }
                        _ => {}
                    }
                }
            }
        }
        let kept = crate::commands::up::api_v2::kept_ranges(data_dir, &run.id)?;
        if kept.last().is_some_and(|last| {
            last.eof && last.ident == ident && last.offset + last.len == info.len
        }) {
            return Ok(());
        }
        let ranges = if info.len > KEEP_WHOLE {
            vec![
                (0, KEEP_HEAD, "log"),
                (info.len - KEEP_TAIL, info.len, "tail.log"),
            ]
        } else {
            vec![(0, info.len, "log")]
        };
        let last = ranges.len() - 1;
        std::fs::create_dir_all(&directory)?;
        for (index, (start, end, suffix)) in ranges.into_iter().enumerate() {
            let path = directory.join(format!("{}.{suffix}", run.id));
            let part = directory.join(format!("{}.{suffix}.part", run.id));
            let marker = directory.join(format!("{}.{suffix}.part.json", run.id));
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&part)?;
            let recorded = std::fs::read(&marker)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<(FileIdent, u64, u64)>(&bytes).ok())
                .filter(|(kept, at, synced)| {
                    *kept == ident && *at == start && *synced <= end - start
                });
            let synced = recorded.map_or(0, |(_, _, synced)| synced);
            let synced = synced.min(file.metadata()?.len());
            file.set_len(synced)?;
            file.seek(SeekFrom::Start(synced))?;
            let mut cursor = start + synced;
            let mut eof;
            loop {
                let range = ByteRange {
                    start: cursor,
                    end: end.min(cursor + orx_host_proto::MAX_PAGE_LEN),
                };
                match backend
                    .read_log(run, LogFile::Log, range, Some(&ident))
                    .await?
                {
                    LogPage::Data {
                        start: at,
                        bytes,
                        eof: at_end,
                        ..
                    } if at == cursor => {
                        if !bytes.is_empty() {
                            std::io::Write::write_all(&mut file, &bytes)?;
                            file.sync_data()?;
                            cursor += bytes.len() as u64;
                            let progress = serde_json::to_vec(&(&ident, start, cursor - start))?;
                            crate::local::git::atomic_write_with_mode(
                                &marker,
                                &progress,
                                Some(0o600),
                            )?;
                            *progressed = true;
                        }
                        eof = at_end;
                    }
                    page => bail!("The log changed during collection: {page:?}"),
                }
                if cursor >= end || eof {
                    break;
                }
            }
            if cursor < end {
                bail!("The log ended at byte {cursor} of {end}");
            }
            drop(file);
            std::fs::rename(&part, &path)?;
            let mut kept = crate::commands::up::api_v2::kept_ranges(data_dir, &run.id)?;
            kept.retain(|range| {
                range.ident == ident
                    && range.file != path
                    && (index != last || range.offset < start)
            });
            for range in &mut kept {
                range.eof = false;
            }
            kept.push(KeptRange {
                offset: start,
                len: cursor - start,
                file: path,
                ident: ident.clone(),
                eof: index == last && eof,
            });
            kept.sort_by_key(|range| range.offset);
            crate::commands::up::api_v2::keep_ranges(data_dir, &run.id, kept)?;
            match std::fs::remove_file(&marker) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into())
                }
                _ => {}
            }
        }
        Ok(())
    }

    async fn log_info(backend: &dyn Backend, run: &WatchedRun) -> Result<Option<LogInfo>> {
        let probe = ByteRange {
            start: u64::MAX - 1,
            end: u64::MAX,
        };
        match backend.read_log(run, LogFile::Log, probe, None).await? {
            LogPage::Reset { info } => Ok(info),
            LogPage::Data { .. } => bail!("The host answered a length probe with data"),
        }
    }

    /// The connection a host's runs use: SSH and Slurm keep their own engine roots.
    fn host_key(host: &str, slurm: bool) -> Result<Key> {
        Ok(if slurm {
            let settings = crate::jobs::slurm::load_settings()?.unwrap_or_default();
            Key::Slurm {
                host: host.into(),
                root: engine_root(settings.remote_root.as_deref()),
            }
        } else {
            let saved = crate::config::ssh_settings()?.hosts.remove(host);
            Key::Ssh {
                host: host.into(),
                root: engine_root(saved.and_then(|saved| saved.remote_root).as_deref()),
            }
        })
    }

    fn target(&self, key: &Key) -> Result<SshTarget> {
        let ssh = self.ssh(key)?;
        let mut target = SshTarget::alias(&ssh.host);
        target.transport = Some(Arc::new(LegacyTransport::new(
            ssh,
            self.data_dir.join("run-logs"),
        )));
        Ok(target)
    }
}

#[async_trait]
impl Commands for Runtime {
    async fn run(&self, args: crate::ExpRunArgs, admission: Box<dyn Send>) -> Result<String> {
        let chat_session = args.launching_chat_session();
        let (durable, inserted) = tokio::sync::oneshot::channel::<()>();
        let submitted = crate::compute::submit(&args, |mut submission| async move {
            // A saved container is resolved over the engine's own connection, so first
            // contact follows the engine's authentication rules.
            if submission.launch.kind == "ssh_job" {
                let mut options: super::adapters::ssh::LaunchOptions =
                    serde_json::from_value(submission.launch.options.clone())?;
                if let Some(reference) = options.container_reference.take() {
                    let target = self.target(&Key::of_launch(&submission.launch)?)?;
                    let container =
                        crate::jobs::ssh::resolve_container(&target, &reference).await?;
                    options.container = Some(container.for_run(&submission.run_id));
                    submission.launch.options = serde_json::to_value(options)?;
                }
            }
            let backend = self.backend_for(&Key::of_launch(&submission.launch)?)?;
            let mut metadata = crate::jobs::BackendDescriptor::parse(r#"{"kind":"engine"}"#)?;
            submission.source.apply_to_descriptor(&mut metadata);
            let digest = hex(&Sha256::digest(
                serde_json::to_vec(&json!([
                    submission.launch,
                    submission.command,
                    submission.source.digest,
                ]))?
                .as_slice(),
            ));
            self.engine.insert(SubmittingRun {
                id: &submission.run_id,
                experiment_id: &submission.experiment.id,
                project_id: &submission.experiment.project_id,
                metadata: &metadata,
                command: &submission.command,
                created_at: crate::store::now_ms(),
                commit_sha: Some(&submission.source.revision),
                chat_session_id: chat_session.as_deref(),
                spec_digest: &digest,
                monitor_config: submission.monitor_config.as_deref(),
                launch: &submission.launch,
            })?;
            drop(admission);
            let _ = durable.send(());
            self.engine
                .launch_inserted(backend.as_ref(), &submission.run_id)
                .await
        });
        // Only preparation is bounded; once the run is durable, recovery owns its launch.
        let unprepared = async {
            if tokio::time::timeout(PREPARATION_BUDGET, inserted)
                .await
                .is_ok()
            {
                std::future::pending::<()>().await;
            }
        };
        let run_id = tokio::select! {
            run_id = submitted => run_id?,
            () = unprepared => bail!(
                "Preparing the run took over {} minutes; check the compute backend and retry.",
                PREPARATION_BUDGET.as_secs() / 60
            ),
        };
        self.changed.notify_one();
        Ok(run_id)
    }

    fn backend(&self, run: &StoredRun) -> Result<Arc<dyn Backend>> {
        self.backend_for(&self.key(run)?)
    }

    /// Accepts a cancel for a run the engine owns, or records it for the 0.2.x supervisor
    /// that does.
    async fn cancel(
        &self,
        run: &StoredRun,
        reason: &str,
        stop: Option<&crate::store::StopContext>,
    ) -> Result<()> {
        if !is_engine_row(run)
            && !self.engine.holds(&run.id)
            && !crate::local::is_terminal(&run.status)
        {
            return crate::commands::exp::request_legacy_run_cancel(
                &*self.store()?,
                &run.id,
                reason,
            );
        }
        match self.key(run).and_then(|key| self.backend_for(&key)) {
            Ok(backend) => {
                self.engine
                    .stop(backend.as_ref(), &run.id, reason, stop)
                    .await?;
            }
            // The tick shows the run unreconciled with this error; delivery waits for an adapter.
            Err(_) => {
                self.engine.accept_stop(&run.id, |store| {
                    store.accept_run_stop(&run.id, Some(reason), stop)
                })?;
            }
        }
        self.changed.notify_one();
        Ok(())
    }

    async fn cleanup(&self, run: &WatchedRun) -> Result<Value> {
        if matches!(run.handle, Handle::Local { .. } | Handle::Tinker { .. }) {
            return Ok(serde_json::to_value(
                Local::new(self.data_dir.join("local-runs")).cleanup(run)?,
            )?);
        }
        if matches!(&run.handle, Handle::OpenResearch { .. }) {
            let backend = self.backend_for(&Key::of_handle(&run.handle)?)?;
            return match backend.cleanup(run).await {
                super::CancelOutcome::Verified => Ok(serde_json::to_value(
                    orx_host_proto::CleanupAck::NothingLingering,
                )?),
                super::CancelOutcome::Undelivered { detail } => bail!("{detail}"),
                _ => Ok(serde_json::to_value(orx_host_proto::CleanupAck::Accepted)?),
            };
        }
        let key = Key::of_handle(&run.handle)?;
        let ssh = self.ssh(&key)?;
        Ok(serde_json::to_value(ssh.cleanup(run).await?)?)
    }

    async fn compute(&self, action: &str, args: Value, prompt: Option<Prompt>) -> Result<Value> {
        let backend = args["backend"].as_str().unwrap_or_default();
        let host = args["host"].as_str().map(str::to_owned);
        if action == "connect" && matches!(backend, "ssh" | "slurm") {
            let slurm = backend == "slurm";
            let host = match &host {
                Some(host) => host.clone(),
                None if slurm => crate::jobs::slurm::load_settings()?
                    .unwrap_or_default()
                    .host
                    .ok_or_else(|| anyhow!("Pass --host or configure a default host."))?,
                None => crate::config::ssh_settings()?
                    .default_host
                    .ok_or_else(|| anyhow!("Pass --host or configure a default host."))?,
            };
            let supervised = || -> Result<bool> {
                Ok(crate::compute::supervised_ssh_needed(
                    &self.store()?.list_active_runs()?,
                    &host,
                    |id| self.engine.holds(id),
                ))
            };
            let keep_master = supervised()?;
            let target = SshTarget::alias(&host);
            #[cfg(unix)]
            if keep_master && prompt.is_some() {
                drop(crate::jobs::ssh::prepare_interactive_connection(&target, None, None).await?);
            }
            self.ssh(&Self::host_key(&host, slurm)?)?;
            let connections: Vec<_> = lock(&self.conns)
                .iter()
                .filter(|((alias, _), _)| alias == &host)
                .filter_map(|(_, cell)| cell.get().cloned())
                .collect();
            let mut worst: Option<(u8, anyhow::Error)> = None;
            for conn in connections {
                let result = match &prompt {
                    Some(prompt) => conn.connect_interactive(prompt.clone(), keep_master).await,
                    None => conn.retry().await,
                };
                if let Err(error) = result {
                    let severity = conn.state().borrow().status.severity();
                    if worst.as_ref().is_none_or(|(worst, _)| severity > *worst) {
                        worst = Some((severity, error));
                    }
                }
            }
            if let Err(error) = crate::jobs::ssh::service::reset_existing_backoff(&target).await {
                eprintln!("Host {host}: could not reset supervisor SSH backoff: {error:#}");
            }
            let connected = worst.map_or(Ok(()), |(_, error)| Err(error));
            // The engine may have adopted the host's last 0.2.x run while the user authenticated.
            #[cfg(windows)]
            let connected = if supervised()? {
                let saved = super::transport::askpass::Saved::new(&host);
                let prompt = prompt.clone().map(|user| saved.wrap(Some(user)));
                let result = connect_supervised(connected, prompt.as_ref(), |operation| {
                    crate::jobs::ssh::service::request(&target, operation)
                })
                .await;
                saved.finish(result.is_ok()).await;
                result
            } else {
                connected
            };
            connected?;
        }
        crate::commands::up::compute_settings::check(
            backend,
            host,
            args["container"].as_str().map(str::to_owned),
            args["noContainer"] == true,
            args["address"].as_str().map(str::to_owned),
            &serde_json::from_value::<Option<_>>(args["callerPythonOverrides"].clone())?
                .unwrap_or_default(),
        )
        .await
    }

    fn host_states(&self, alias: &str) -> Vec<(String, super::transport::HostState)> {
        let mut states: Vec<_> = lock(&self.conns)
            .iter()
            .filter(|((host, _), _)| host == alias)
            .filter_map(|((_, root), cell)| {
                cell.get()
                    .map(|conn| (root.clone(), conn.state().borrow().clone()))
            })
            .collect();
        states.sort_by(|a, b| a.0.cmp(&b.0));
        states
    }

    async fn retry_host(&self, alias: &str) {
        let connections: Vec<_> = lock(&self.conns)
            .iter()
            .filter(|((host, _), _)| host == alias)
            .filter_map(|(_, cell)| cell.get().cloned())
            .collect();
        futures::future::join_all(
            connections
                .iter()
                .map(super::transport::HostConn::retry_key),
        )
        .await;
    }

    fn host_target(&self, host: &str, slurm: bool) -> Result<SshTarget> {
        self.target(&Self::host_key(host, slurm)?)
    }

    fn follow_log(&self, run: &str) -> Result<Box<dyn Send>> {
        let row = self
            .store()?
            .get_run(run)?
            .ok_or_else(|| anyhow!("Run {run} not found"))?;
        let key = self.key(&row)?;
        Ok(match key {
            Key::Ssh { .. } | Key::Slurm { .. } => Box::new(self.ssh(&key)?.follow_logs(run)),
            _ => Box::new(()),
        })
    }

    fn collect_signals_now(&self) {
        self.collect_now.notify_one();
    }
}

#[cfg(windows)]
async fn connect_supervised<F, Fut>(
    connected: Result<()>,
    prompt: Option<&Prompt>,
    mut request: F,
) -> Result<()>
where
    F: FnMut(Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    let login = async {
        if request(json!({"op": "status"})).await?["connected"] == true {
            return Ok(());
        }
        let prompt = prompt.ok_or_else(|| {
            anyhow!("SSH disconnected. Use Connect to authenticate; background login is disabled.")
        })?;
        let start = request(json!({"op": "connect_start"})).await?;
        let attempt = start["attempt"].as_str().ok_or_else(|| {
            anyhow!("SSH Connect returned no authentication attempt. Retry Connect.")
        })?;
        let result = async {
            loop {
                let status = request(json!({"op": "connect_status", "attempt": attempt})).await?;
                if status["done"] == true {
                    if let Some(error) = status["error"].as_str() {
                        bail!("{error}");
                    }
                    return Ok(());
                }
                if let Some(question) = status["prompt"].as_str() {
                    let answer = prompt(question.to_owned())
                        .await?
                        .ok_or_else(|| anyhow!("SSH authentication cancelled."))?;
                    request(json!({"op": "connect_answer", "attempt": attempt, "answer": answer}))
                        .await?;
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
        .await;
        let _ = request(json!({"op": "connect_cancel", "attempt": attempt})).await;
        result
    }
    .await;
    connected.and(login)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Master sockets need a short path; `/tmp` keeps them under the Unix socket limit.
#[cfg(unix)]
fn control_dir(data_dir: &Path) -> PathBuf {
    // SAFETY: geteuid takes no arguments, cannot fail and touches no memory.
    let uid = unsafe { libc::geteuid() };
    let digest = hex(&Sha256::digest(data_dir.as_os_str().as_encoded_bytes()));
    PathBuf::from("/tmp").join(format!("orx-cm-{uid}-{}", &digest[..8]))
}
