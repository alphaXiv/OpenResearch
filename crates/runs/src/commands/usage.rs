use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use api::{blocking_api, ApiError, Command, Method};
use compute::handle::{handle_of, Handle};
use futures::future::join_all;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use supervisor_shared::messages::{Request, Response};
use supervisor_shared::usage::{GpuProcess, GpuUsage, MachineUsage, Sampler};
use system::error::{anyhow, Result};
use system::now_ms;
use system::usage::Cost;
use tokio::task::AbortHandle;

use super::{Cx, Runs};
use crate::db::RunsDb;
use crate::runtime::LiveHost;

const THIS_COMPUTER_TTL: Duration = Duration::from_secs(2);
const REQUEST_TTL: Duration = Duration::from_secs(3);
const COMMAND_TTL: Duration = Duration::from_secs(8);
const PATIENCE: Duration = Duration::from_millis(2_500);
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const KEEP: Duration = Duration::from_secs(60);
const SLURM_EXEC_MS: u32 = 10_000;
const MIB: f64 = 1024.0 * 1024.0;

const K8S_NODES: &str = r#"jsonpath={range .items[*]}{.metadata.name}{"\t"}{.status.allocatable.nvidia\.com/gpu}{"\t"}{.metadata.labels.nvidia\.com/gpu\.product}{"\t"}{.metadata.labels.nvidia\.com/gpu\.memory}{"\n"}{end}"#;
const K8S_PODS: &str = r#"jsonpath={range .items[*]}{.metadata.namespace}{"\t"}{.metadata.name}{"\t"}{.spec.nodeName}{"\t"}{.spec.containers[*].resources.limits.nvidia\.com/gpu}{"\t"}{.spec.containers[*].resources.requests.nvidia\.com/gpu}{"\t"}{.metadata.labels.or_run}{"\t"}{.spec.containers[*].ports[*].containerPort}{"\n"}{end}"#;
const K8S_RUN_PODS: &str =
    r#"jsonpath={range .items[*]}{.metadata.name}{"\t"}{.spec.nodeName}{"\n"}{end}"#;
const K8S_LIVE: &str = "--field-selector=status.phase!=Succeeded,status.phase!=Failed";
const KUBECTL_TIMEOUT: Duration = Duration::from_secs(12);
const DCGM_PORT: u16 = 9400;

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct UsageQuery {
    pub backend: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct GpusQuery {
    backend: String,
}

#[derive(Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GpuReport {
    sampled_at: i64,
    machines: Vec<GpuMachine>,
    gaps: Vec<String>,
    flavors: BTreeMap<String, String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct GpuMachine {
    name: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    model: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<u64>")]
    memory_bytes: Option<u64>,
    #[schemars(schema_with = "system::schema::nullable::<u32>")]
    total: Option<u32>,
    runs: BTreeMap<String, u32>,
    #[schemars(schema_with = "system::schema::nullable::<u32>")]
    others: Option<u32>,
    gpus: Vec<GpuUse>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct GpuUse {
    index: u32,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    run_id: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<bool>")]
    busy: Option<bool>,
    #[schemars(schema_with = "system::schema::nullable::<f64>")]
    utilization: Option<f64>,
    #[schemars(schema_with = "system::schema::nullable::<u64>")]
    memory_used_bytes: Option<u64>,
    #[schemars(schema_with = "system::schema::nullable::<u64>")]
    memory_total_bytes: Option<u64>,
    #[schemars(schema_with = "system::schema::nullable::<f64>")]
    power_watts: Option<f64>,
    #[schemars(schema_with = "system::schema::nullable::<f64>")]
    temperature_c: Option<f64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ComputeUsage {
    sampled_at: i64,
    targets: Vec<Target>,
    runs: Vec<RunUsage>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UsageTarget")]
struct Target {
    backend: String,
    target: String,
    name: String,
    #[schemars(schema_with = "system::schema::nullable::<i64>")]
    sampled_at: Option<i64>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    gap: Option<String>,
    machines: Vec<Machine>,
}

#[derive(Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UsageMachine")]
struct Machine {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tpu: Option<compute::kaggle::TpuUsage>,
    #[schemars(schema_with = "system::schema::nullable::<MachineUsage>")]
    usage: Option<MachineUsage>,
    #[schemars(schema_with = "system::schema::nullable::<Allocation>")]
    allocation: Option<Allocation>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    gap: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpus: Option<Vec<GpuUsage>>,
}

#[derive(Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Allocation {
    #[schemars(schema_with = "system::schema::nullable::<u32>")]
    gpus: Option<u32>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    model: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<u64>")]
    memory_bytes: Option<u64>,
    runs: BTreeMap<String, u32>,
    #[schemars(schema_with = "system::schema::nullable::<u32>")]
    others: Option<u32>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UsageRun")]
struct RunUsage {
    run_id: String,
    backend: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    requested: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<Cost>")]
    spend: Option<Cost>,
    places: Vec<Place>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    note: Option<String>,
}

#[derive(Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UsagePlace")]
struct Place {
    name: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    target: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<u32>")]
    gpus: Option<u32>,
    #[schemars(schema_with = "system::schema::nullable::<MachineUsage>")]
    usage: Option<MachineUsage>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    gap: Option<String>,
}

#[derive(Clone)]
struct LiveRun {
    id: String,
    backend: String,
    handle: Option<Handle>,
    options: Value,
    target: String,
    namespace: Option<String>,
}

struct Plan {
    kaggle: Option<compute::kaggle::SessionMonitor>,
    backend: String,
    target: String,
    namespace: Option<String>,
    runs: Vec<LiveRun>,
}

impl LiveRun {
    fn job(&self) -> Option<&str> {
        match &self.handle {
            Some(Handle::Api { ids, .. }) => ids.first().map(String::as_str),
            Some(Handle::Legacy { descriptor }) => descriptor.job_id.as_deref(),
            _ => None,
        }
    }
}

impl Target {
    fn new(plan: &Plan) -> Self {
        let name = match plan.target.as_str() {
            "" => label(&plan.backend),
            target => target,
        };
        Self {
            backend: plan.backend.clone(),
            target: plan.target.clone(),
            name: name.to_owned(),
            sampled_at: None,
            gap: None,
            machines: Vec::new(),
        }
    }

    fn failed(mut self, error: anyhow::Error) -> Self {
        self.gap = Some(format!("Couldn't reach {}: {error:#}", self.name));
        self
    }

    fn or_last(self, last: Self) -> Self {
        if self.gap.is_none() || !self.machines.is_empty() {
            return self;
        }
        Self {
            gap: self.gap,
            ..last
        }
    }
}

impl Place {
    fn on(name: &str, target: &str) -> Self {
        Self {
            name: name.to_owned(),
            target: Some(target.to_owned()),
            ..Self::default()
        }
    }

    fn read(name: String, read: Result<MachineUsage>) -> Self {
        match read {
            Ok(usage) => Self {
                name,
                usage: Some(usage),
                ..Self::default()
            },
            Err(error) => Self {
                gap: Some(format!("Couldn't read usage inside {name}: {error:#}")),
                name,
                ..Self::default()
            },
        }
    }
}

type Reading = (Vec<Place>, Option<String>);

fn places_or_last((mut places, note): Reading, (last, _): Reading) -> Reading {
    let failed = |place: &Place| place.gap.is_some() && place.usage.is_none();

    if places.len() == 1 && failed(&places[0]) && !last.is_empty() {
        let gap = places[0].gap.take();
        places = last;
        places[0].gap = gap;
        return (places, note);
    }

    for (place, last) in places.iter_mut().zip(last) {
        if failed(place) && place.name == last.name {
            place.usage = last.usage;
        }
    }
    (places, note)
}

type Readings<K, V> = Mutex<BTreeMap<K, Slot<V>>>;

struct Slot<V> {
    latest: Option<(Instant, V)>,
    refresh: Option<AbortHandle>,
}

static TARGETS: Readings<(String, String), Option<Target>> = Mutex::new(BTreeMap::new());
static RUNS: Readings<String, Reading> = Mutex::new(BTreeMap::new());

async fn latest<K, V>(
    readings: &'static Readings<K, V>,
    key: K,
    backend: &str,
    read: impl Future<Output = V> + Send + 'static,
    or_last: fn(V, V) -> V,
) -> Option<V>
where
    K: Clone + Ord + Send + 'static,
    V: Clone + Send + 'static,
{
    let ttl = match backend {
        "modal" | "vercel" | "k8s" | "slurm" | "kaggle" => COMMAND_TTL,
        _ => REQUEST_TTL,
    };
    let refresh = {
        let mut slots = readings.lock().unwrap_or_else(PoisonError::into_inner);
        slots.retain(|_, slot| {
            slot.latest
                .as_ref()
                .is_none_or(|(at, _)| at.elapsed() < KEEP)
        });
        let slot = slots.entry(key.clone()).or_insert(Slot {
            latest: None,
            refresh: None,
        });

        let fresh = slot
            .latest
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() < ttl);
        let reading = slot
            .refresh
            .as_ref()
            .is_some_and(|task| !task.is_finished());
        let refresh = (!fresh && !reading).then(|| {
            let key = key.clone();
            tokio::spawn(async move {
                let value = read.await;
                let mut slots = readings.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(slot) = slots.get_mut(&key) {
                    let value = match slot.latest.take() {
                        Some((_, last)) => or_last(value, last),
                        None => value,
                    };
                    slot.latest = Some((Instant::now(), value));
                }
            })
        });
        if let Some(task) = &refresh {
            slot.refresh = Some(task.abort_handle());
        }
        if let Some((_, value)) = &slot.latest {
            return Some(value.clone());
        }
        refresh
    };
    if let Some(refresh) = refresh {
        let _ = tokio::time::timeout(PATIENCE, refresh).await;
    }

    let slots = readings.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, value) = slots.get(&key)?.latest.as_ref()?;
    Some(value.clone())
}

struct ThisComputer {
    sampler: Sampler,
    sample: Option<(Instant, MachineUsage)>,
}

static THIS_COMPUTER: Mutex<ThisComputer> = Mutex::new(ThisComputer {
    sampler: Sampler::new(|program| system::process::command(program)),
    sample: None,
});

fn this_computer() -> MachineUsage {
    let mut latest = THIS_COMPUTER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, usage)) = &latest.sample {
        if at.elapsed() < THIS_COMPUTER_TTL {
            return usage.clone();
        }
    }
    let usage = latest.sampler.sample();
    latest.sample = Some((Instant::now(), usage.clone()));
    usage
}

pub struct GetSystemMetrics;

impl Command for GetSystemMetrics {
    const NAME: &'static str = "system.metrics";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/system/metrics";
    type Path = ();
    type Input = ();
    type Output = MachineUsage;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<MachineUsage, ApiError> {
        blocking_api(|| Ok(this_computer())).await
    }
}

pub struct GetComputeUsage;

impl Command for GetComputeUsage {
    const NAME: &'static str = "compute.usage";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/compute/usage";
    type Path = ();
    type Input = UsageQuery;
    type Output = ComputeUsage;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        (): (),
        query: UsageQuery,
    ) -> std::result::Result<ComputeUsage, ApiError> {
        usage(&cx.runs, query.backend.as_deref()).await
    }
}

pub struct GetComputeGpus;

impl Command for GetComputeGpus {
    const NAME: &'static str = "compute.gpus";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/compute/gpus";
    type Path = ();
    type Input = GpusQuery;
    type Output = GpuReport;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), query: GpusQuery) -> std::result::Result<GpuReport, ApiError> {
        let backend = query.backend.strip_suffix("_job").unwrap_or(&query.backend);
        let usage = usage(&cx.runs, Some(backend)).await?;
        let ours: HashSet<&str> = usage.runs.iter().map(|run| run.run_id.as_str()).collect();
        let mut report = GpuReport {
            sampled_at: usage.sampled_at,
            ..GpuReport::default()
        };
        for target in &usage.targets {
            report.gaps.extend(target.gap.clone());
            for machine in &target.machines {
                report.gaps.extend(machine.gap.clone());
                if let Some(usage) = &machine.usage {
                    report.gaps.extend(usage.gaps.iter().cloned());
                }
                let sampled = machine.usage.as_ref().map(|usage| &usage.gpus);
                let gpus = machine.gpus.as_ref().or(sampled);
                report.machines.extend(gpu_machine(
                    &machine.name,
                    gpus.map(Vec::as_slice).unwrap_or_default(),
                    machine.allocation.as_ref(),
                    &ours,
                    None,
                ));
            }
        }
        for run in &usage.runs {
            report.gaps.extend(run.note.clone());
            for place in run.places.iter().filter(|place| place.target.is_none()) {
                report.gaps.extend(place.gap.clone());
                if let Some(usage) = &place.usage {
                    report.machines.extend(gpu_machine(
                        &place.name,
                        &usage.gpus,
                        None,
                        &ours,
                        Some(&run.run_id),
                    ));
                }
            }
            if let Some(requested) = &run.requested {
                report.flavors.insert(run.run_id.clone(), requested.clone());
            }
        }
        Ok(report)
    }
}

fn gpu_machine(
    name: &str,
    usages: &[GpuUsage],
    allocation: Option<&Allocation>,
    ours: &HashSet<&str>,
    holder: Option<&str>,
) -> Option<GpuMachine> {
    let gpus: Vec<GpuUse> = usages
        .iter()
        .map(|gpu| GpuUse {
            index: gpu.index,
            run_id: holder.map(str::to_owned).or_else(|| {
                gpu.processes.iter().flatten().find_map(|process| {
                    process
                        .run_id
                        .clone()
                        .filter(|run| ours.contains(run.as_str()))
                })
            }),
            busy: match holder {
                Some(_) => Some(true),
                None => gpu
                    .processes
                    .as_ref()
                    .map(|processes| !processes.is_empty()),
            },
            utilization: gpu.utilization,
            memory_used_bytes: gpu.memory_used_bytes,
            memory_total_bytes: gpu.memory_total_bytes,
            power_watts: gpu.power_watts,
            temperature_c: gpu.temperature_c,
        })
        .collect();

    if let Some(allocation) = allocation {
        return Some(GpuMachine {
            name: name.to_owned(),
            model: allocation.model.clone(),
            memory_bytes: allocation.memory_bytes,
            total: allocation.gpus,
            runs: allocation.runs.clone(),
            others: allocation.others,
            gpus,
        });
    }
    if gpus.is_empty() {
        return None;
    }

    let first = usages.first();
    let mut runs: BTreeMap<String, u32> = BTreeMap::new();
    for run in gpus.iter().filter_map(|gpu| gpu.run_id.clone()) {
        *runs.entry(run).or_default() += 1;
    }
    let attributed = gpus.iter().all(|gpu| gpu.busy.is_some());
    let others = attributed.then(|| {
        gpus.iter()
            .filter(|gpu| gpu.busy == Some(true) && gpu.run_id.is_none())
            .count() as u32
    });
    Some(GpuMachine {
        name: name.to_owned(),
        model: first.map(|gpu| gpu.name.clone()),
        memory_bytes: first.and_then(|gpu| gpu.memory_total_bytes),
        total: Some(gpus.len() as u32),
        runs,
        others,
        gpus,
    })
}

async fn usage(
    runs: &Arc<Runs>,
    backend: Option<&str>,
) -> std::result::Result<ComputeUsage, ApiError> {
    let planner = runs.clone();
    let (mut plans, mut live, mut spends) = blocking_api(move || {
        let (plans, live) = plan(&planner)?;
        let spends = crate::spend::live_costs(&planner.store(), now_ms())?;
        Ok((plans, live, spends))
    })
    .await?;
    plans.retain(|plan| match backend {
        Some(backend) => backend == plan.backend,
        None => plan.backend != "local",
    });
    live.retain(|run| backend.is_none_or(|backend| backend == run.backend));

    if backend.is_none_or(|name| name == "kaggle") {
        for session in compute::kaggle::monitors().await? {
            let target = session.name();
            if let Some(run) = live
                .iter_mut()
                .find(|run| run.backend == "kaggle" && session.run_id() == Some(&run.id))
            {
                run.target = target.clone();
            }
            plans.push(Plan {
                backend: "kaggle".into(),
                target,
                kaggle: Some(session),
                runs: Vec::new(),
                namespace: None,
            });
        }
    }
    let reads = plans.into_iter().map(|plan| {
        let runs = runs.clone();
        async move {
            let pending = Target::new(&plan);
            let backend = plan.backend.clone();
            let key = (backend.clone(), plan.target.clone());
            let read = async move { read(&runs, plan).await };
            let or_last = |read: Option<Target>, last: Option<Target>| match (read, last) {
                (Some(read), Some(last)) => Some(read.or_last(last)),
                (read, _) => read,
            };
            latest(&TARGETS, key, &backend, read, or_last)
                .await
                .unwrap_or(Some(pending))
        }
    });
    let targets: Vec<Target> = join_all(reads).await.into_iter().flatten().collect();

    let reads = live.into_iter().map(|run| {
        let targets = &targets;
        let spend = spends.remove(&run.id);
        async move {
            let (places, note) = places(runs, &run, targets).await;
            RunUsage {
                requested: requested(&run.options),
                run_id: run.id,
                backend: run.backend,
                spend,
                places,
                note,
            }
        }
    });
    let usages = join_all(reads).await;
    Ok(ComputeUsage {
        sampled_at: now_ms(),
        targets,
        runs: usages,
    })
}

fn label(backend: &str) -> &'static str {
    compute::kinds()
        .into_iter()
        .find(|kind| kind.id == backend)
        .map_or("This backend", |kind| kind.label)
}

fn requested(options: &Value) -> Option<String> {
    if let Some(gpu) = options.get("gpu").and_then(Value::as_str) {
        let (model, count) = match gpu.split_once(':') {
            Some((model, count)) => (model, count.parse::<u32>().ok()),
            None => (gpu, None),
        };
        return Some(match count {
            Some(count) if count > 1 => format!("{count}× {model}"),
            _ => model.to_owned(),
        });
    }
    options
        .get("flavor")
        .and_then(Value::as_str)
        .filter(|flavor| !flavor.is_empty())
        .map(str::to_owned)
}

fn plan(runs: &Runs) -> Result<(Vec<Plan>, Vec<LiveRun>)> {
    let mut plans: BTreeMap<(u8, String, String), Plan> = BTreeMap::new();
    fn entry<'a>(
        plans: &'a mut BTreeMap<(u8, String, String), Plan>,
        backend: &str,
        target: String,
    ) -> &'a mut Plan {
        let rank = match backend {
            "ssh" => 0,
            "slurm" => 1,
            "k8s" => 2,
            _ => 3,
        };
        plans
            .entry((rank, backend.to_owned(), target.clone()))
            .or_insert_with(|| Plan {
                kaggle: None,
                backend: backend.to_owned(),
                target,
                namespace: None,
                runs: Vec::new(),
            })
    }

    entry(&mut plans, "local", String::new());
    let slurm = compute::jobs::slurm::load_settings()?.and_then(|slurm| slurm.host);
    for host in runs.live_hosts() {
        if !ssh::transport::managed(&host) && slurm.as_ref() != Some(&host) {
            entry(&mut plans, "ssh", host);
        }
    }
    if let Some(host) = slurm {
        entry(&mut plans, "slurm", host);
    }

    let store = runs.store();
    let mut live = Vec::new();
    for run in RunsDb(&store).list_active_runs()? {
        let launch = RunsDb(&store)
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch);
        let handle = handle_of(&run);
        let (kind, target, context, options) = match (&launch, &handle) {
            (Some(launch), _) => (
                launch.kind.clone(),
                launch.target.clone(),
                launch.options["context"].as_str().map(str::to_owned),
                launch.options.clone(),
            ),
            (None, Some(Handle::Legacy { descriptor })) => (
                descriptor.kind.clone(),
                descriptor.namespace.clone(),
                descriptor.context.clone(),
                Value::Null,
            ),
            _ => continue,
        };
        let backend = kind.strip_suffix("_job").unwrap_or(&kind).to_owned();
        let (target, namespace) = match backend.as_str() {
            "ssh" | "slurm" | "ray" => (target.unwrap_or_default(), None),
            "k8s" => (context.unwrap_or_default(), target),
            _ => (String::new(), None),
        };
        let run = LiveRun {
            id: run.id,
            backend,
            handle,
            options,
            target,
            namespace,
        };
        if matches!(
            run.backend.as_str(),
            "local" | "ssh" | "slurm" | "k8s" | "ray"
        ) {
            let plan = entry(&mut plans, &run.backend, run.target.clone());
            if let Some(namespace) = &run.namespace {
                plan.namespace.get_or_insert(namespace.clone());
            }
            plan.runs.push(run.clone());
        }
        live.push(run);
    }
    Ok((plans.into_values().collect(), live))
}

async fn read(runs: &Runs, plan: Plan) -> Option<Target> {
    let read = async {
        match plan.backend.as_str() {
            "kaggle" => {
                let monitor = plan.kaggle.as_ref()?;
                let mut target = Target::new(&plan);
                let mut machine = Machine {
                    name: monitor.name(),
                    ..Machine::default()
                };
                match monitor.sample().await {
                    Ok((sample, tpu)) => {
                        machine.usage = Some(sample);
                        machine.tpu = tpu;
                    }
                    Err(error) => machine.gap = Some(error.to_string()),
                }
                target.machines.push(machine);
                Some(target)
            }
            "local" => Some(local(&plan).await),
            "ssh" => host(runs, &plan).await,
            "slurm" => slurm(runs, &plan).await,
            "k8s" => Some(kubernetes(&plan).await),
            "ray" => Some(ray(&plan).await),
            _ => None,
        }
    };
    let target = match tokio::time::timeout(READ_TIMEOUT, read).await {
        Ok(target) => target?,
        Err(_) => Target::new(&plan).failed(anyhow!(
            "no answer within {} seconds",
            READ_TIMEOUT.as_secs()
        )),
    };
    Some(Target {
        sampled_at: Some(now_ms()),
        ..target
    })
}

async fn places(runs: &Arc<Runs>, run: &LiveRun, targets: &[Target]) -> Reading {
    let target = targets
        .iter()
        .find(|target| target.backend == run.backend && target.target == run.target);
    let held = |machine: &Machine| match &machine.allocation {
        Some(allocation) => allocation.runs.get(&run.id).copied(),
        None => gpus_held(machine.usage.as_ref()?, &run.id),
    };

    match (run.backend.as_str(), target) {
        ("local", _) => {
            let usage = tokio::task::spawn_blocking(this_computer).await.ok();
            let name = usage
                .as_ref()
                .and_then(|usage| usage.hostname.clone())
                .unwrap_or_default();
            let place = Place {
                gpus: usage.as_ref().and_then(|usage| gpus_held(usage, &run.id)),
                ..Place::on(&name, "")
            };
            (vec![place], None)
        }
        ("kaggle", target) => {
            let Some(machine) = target.and_then(|t| t.machines.first()) else {
                return (
                    Vec::new(),
                    target
                        .and_then(|t| t.gap.clone())
                        .or_else(|| Some("Waiting for Kaggle session metrics.".into())),
                );
            };
            (
                vec![Place {
                    usage: machine.usage.clone(),
                    gpus: machine
                        .usage
                        .as_ref()
                        .and_then(|usage| u32::try_from(usage.gpus.len()).ok()),
                    gap: machine.gap.clone(),
                    ..Place::on(&machine.name, &run.target)
                }],
                None,
            )
        }
        ("ssh" | "slurm", None) => (
            Vec::new(),
            Some(format!(
                "orx has no open connection to {}, so its usage isn't shown.",
                run.target
            )),
        ),
        ("ssh" | "slurm" | "ray", Some(target)) => {
            let places: Vec<Place> = target
                .machines
                .iter()
                .map(|machine| Place {
                    gpus: held(machine),
                    ..Place::on(&machine.name, &run.target)
                })
                .filter(|place| run.backend != "slurm" || place.gpus.is_some_and(|gpus| gpus > 0))
                .collect();
            let note = match run.backend.as_str() {
                _ if target.gap.is_some() => target.gap.clone(),
                "slurm" if places.is_empty() && target.sampled_at.is_some() => {
                    Some("Slurm lists no GPUs for this run, so there's no usage to show.".into())
                }
                "ray" if places.len() > 1 => {
                    Some("Ray doesn't say which nodes a run uses, so these are all of them.".into())
                }
                _ => None,
            };
            (places, note)
        }
        _ => {
            let probe = {
                let (runs, run) = (runs.clone(), run.clone());
                async move { probe(&runs, &run).await }
            };
            let (mut places, note) =
                latest(&RUNS, run.id.clone(), &run.backend, probe, places_or_last)
                    .await
                    .unwrap_or_default();
            for place in &mut places {
                place.gpus = target
                    .into_iter()
                    .flat_map(|target| &target.machines)
                    .find(|machine| machine.name == place.name)
                    .and_then(held);
            }
            (places, note)
        }
    }
}

async fn probe(runs: &Runs, run: &LiveRun) -> Reading {
    let read = async {
        match run.backend.as_str() {
            "k8s" => (kubernetes_places(run).await, None),
            "openresearch" => rental(runs, run).await,
            "modal" => match run.job() {
                Some(sandbox) => {
                    let usage = compute::jobs::modal::usage(sandbox).await;
                    let name = format!("Modal sandbox {sandbox}");
                    (vec![Place::read(name, usage)], None)
                }
                None => Reading::default(),
            },
            "vercel" => match run.job() {
                Some(sandbox) => {
                    let usage = compute::jobs::vercel::usage(sandbox).await;
                    let name = format!("Vercel sandbox {sandbox}");
                    (vec![Place::read(name, usage)], None)
                }
                None => Reading::default(),
            },
            "hf" => hugging_face(run).await,
            "tinker" => (
                Vec::new(),
                Some("Tinker trains on its own service, so there's no machine to show.".into()),
            ),
            backend => (
                Vec::new(),
                Some(format!("{} doesn't report usage.", label(backend))),
            ),
        }
    };
    let service = label(&run.backend);
    tokio::time::timeout(READ_TIMEOUT, read)
        .await
        .unwrap_or_else(|_| {
            let late = anyhow!("no answer within {} seconds", READ_TIMEOUT.as_secs());
            (vec![Place::read(service.to_owned(), Err(late))], None)
        })
}

async fn rental(runs: &Runs, run: &LiveRun) -> Reading {
    let name = "this rental".to_owned();
    match sample(runs, LiveHost::Rental(run.id.clone())).await {
        Ok(Some(usage)) => {
            let name = usage.hostname.clone().unwrap_or(name);
            (vec![Place::read(name, Ok(usage))], None)
        }
        Ok(None) => (
            Vec::new(),
            Some("orx isn't connected to this rental yet, so its usage isn't shown.".into()),
        ),
        Err(error) => (vec![Place::read(name, Err(error))], None),
    }
}

async fn hugging_face(run: &LiveRun) -> Reading {
    let account = match &run.handle {
        Some(Handle::Api { account, .. }) => account.target.as_deref(),
        Some(Handle::Legacy { descriptor }) => descriptor.namespace.as_deref(),
        _ => None,
    };
    let (Some(job), Some(namespace)) = (run.job(), account) else {
        return Reading::default();
    };
    let name = format!("Hugging Face job {job}");
    let read = async {
        let token = compute::jobs::huggingface::resolve_token()?;
        compute::jobs::huggingface::job_usage(&token, namespace, job).await
    };
    match read.await {
        Ok(Some(usage)) => (vec![Place::read(name, Ok(usage))], None),
        Ok(None) => (
            Vec::new(),
            Some("Hugging Face isn't reporting this job's usage yet.".into()),
        ),
        Err(error) => (vec![Place::read(name, Err(error))], None),
    }
}

fn sampled(response: Response) -> Result<MachineUsage> {
    match response {
        Response::Sample { usage } => Ok(MachineUsage {
            sampled_at: now_ms(),
            ..usage
        }),
        Response::Error { message, .. } => Err(anyhow!("{message}")),
        other => Err(anyhow!("orx-host answered a usage request with {other:?}")),
    }
}

async fn sample(runs: &Runs, host: LiveHost) -> Result<Option<MachineUsage>> {
    runs.request_live(host, Request::Sample {})
        .await?
        .map(sampled)
        .transpose()
}

fn gpus_held(usage: &MachineUsage, run: &str) -> Option<u32> {
    usage.gpus.iter().try_fold(0, |held, gpu| {
        let holds = gpu
            .processes
            .as_ref()?
            .iter()
            .any(|process| process.run_id.as_deref() == Some(run));
        Some(held + u32::from(holds))
    })
}

async fn local(plan: &Plan) -> Target {
    let mut target = Target::new(plan);
    let usage = match tokio::task::spawn_blocking(this_computer).await {
        Ok(usage) => usage,
        Err(error) => return target.failed(anyhow!("the usage reader stopped ({error})")),
    };
    target.machines.push(Machine {
        name: usage.hostname.clone().unwrap_or_default(),
        usage: Some(usage),
        ..Machine::default()
    });
    target
}

async fn host(runs: &Runs, plan: &Plan) -> Option<Target> {
    let target = Target::new(plan);
    let host = LiveHost::Alias {
        alias: plan.target.clone(),
        slurm: false,
    };
    let usage = match sample(runs, host).await {
        Ok(usage) => usage?,
        Err(error) => return Some(target.failed(error)),
    };
    Some(Target {
        machines: vec![Machine {
            name: plan.target.clone(),
            usage: Some(usage),
            ..Machine::default()
        }],
        ..target
    })
}

async fn ray(plan: &Plan) -> Target {
    let target = Target::new(plan);
    match compute::jobs::ray::node_usage(&plan.target).await {
        Ok(nodes) => Target {
            machines: nodes
                .into_iter()
                .map(|usage| Machine {
                    name: usage.hostname.clone().unwrap_or_default(),
                    usage: Some(usage),
                    ..Machine::default()
                })
                .collect(),
            ..target
        },
        Err(error) => target.failed(error),
    }
}

async fn kubernetes_places(run: &LiveRun) -> Vec<Place> {
    let context = Some(run.target.as_str()).filter(|context| !context.is_empty());
    let namespace = run
        .namespace
        .as_deref()
        .filter(|namespace| !namespace.is_empty())
        .unwrap_or("default");
    let selector = format!("or_run={}", run.id);
    let pods = match kubectl(
        context,
        &[
            "get",
            "pods",
            "-n",
            namespace,
            "-l",
            &selector,
            "--field-selector=status.phase=Running",
            "-o",
            K8S_RUN_PODS,
        ],
    )
    .await
    {
        Ok(pods) => pods,
        Err(error) => {
            return vec![Place {
                name: run.target.clone(),
                gap: Some(format!("Couldn't list this run's pods: {error}")),
                ..Place::default()
            }]
        }
    };
    let reads = pods.lines().filter_map(|line| {
        let (pod, node) = line.split_once('\t')?;
        Some(async move {
            let pod_ref = format!("pod/{pod}");
            let probe = kubectl(
                context,
                &[
                    "exec",
                    "-n",
                    namespace,
                    &pod_ref,
                    "--",
                    "sh",
                    "-c",
                    supervisor_shared::usage::PROBE,
                ],
            )
            .await;
            let mut place = Place::on(node, &run.target);
            match probe {
                Ok(out) => place.usage = Some(supervisor_shared::usage::parse_probe(&out)),
                Err(error) => {
                    place.gap = Some(format!("Couldn't read usage inside pod {pod}: {error}"))
                }
            }
            place
        })
    });
    join_all(reads).await
}

async fn slurm(runs: &Runs, plan: &Plan) -> Option<Target> {
    let cluster = plan.target.as_str();
    let mut target = Target::new(plan);
    let mut jobs: HashMap<&str, &str> = HashMap::new();
    for run in &plan.runs {
        if let Some(Handle::Slurm { job: Some(job), .. }) = &run.handle {
            if !job.is_empty() && job.chars().all(|c| c.is_ascii_digit() || c == '_') {
                jobs.insert(job.as_str(), run.id.as_str());
            }
        }
    }
    let ids = jobs.keys().copied().collect::<Vec<_>>().join(",");
    let command = if ids.is_empty() {
        "true".to_owned()
    } else {
        format!(
            "jobs=$(squeue -h -j {ids} -o '%i|%N|%b') || exit; \
             printf '%s\\n' \"$jobs\" | while IFS='|' read -r id nodes gres; do \
               for node in $(scontrol show hostnames \"$nodes\" 2>/dev/null); do echo \"$id|$node|$gres\"; done; \
             done; echo ---; \
             nodes=$(printf '%s\\n' \"$jobs\" | cut -d'|' -f2 | grep . | sort -u | paste -sd, -); \
             [ -z \"$nodes\" ] || scontrol -o show node \"$nodes\""
        )
    };
    let request = Request::Exec {
        command,
        stdin: Vec::new(),
        timeout_ms: SLURM_EXEC_MS,
    };
    let host = LiveHost::Alias {
        alias: cluster.to_owned(),
        slurm: true,
    };
    let result = match runs.request_live(host, request).await {
        Ok(None) => return None,
        Ok(Some(Response::Exec { result })) => result,
        Ok(Some(Response::Error { message, .. })) => {
            return Some(target.failed(anyhow!("{message}")))
        }
        Ok(Some(other)) => {
            return Some(target.failed(anyhow!("orx-host answered a Slurm query with {other:?}")))
        }
        Err(error) => return Some(target.failed(error)),
    };

    let stdout = String::from_utf8_lossy(&result.stdout);
    target.machines = parse_slurm(&stdout, &jobs);

    if result.timed_out {
        target.gap = Some(format!(
            "Slurm didn't answer on {cluster} within {} seconds.",
            SLURM_EXEC_MS / 1000
        ));
    } else if result.code != Some(0) && target.machines.is_empty() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        target.gap = Some(format!(
            "Couldn't read Slurm's nodes on {cluster}: {}",
            first_line(&stderr)
        ));
    }
    Some(target)
}

fn parse_slurm(out: &str, jobs: &HashMap<&str, &str>) -> Vec<Machine> {
    let (placements, nodes) = out.split_once("---").unwrap_or((out, ""));
    let mut held: HashMap<&str, BTreeMap<String, u32>> = HashMap::new();
    for line in placements.lines() {
        let fields: Vec<&str> = line.trim().split('|').collect();
        let [job, node, gres] = fields[..] else {
            continue;
        };
        let (Some(run), Some(gpus)) = (jobs.get(job), gres_gpus(gres)) else {
            continue;
        };
        *held
            .entry(node)
            .or_default()
            .entry((*run).to_owned())
            .or_default() += gpus;
    }

    nodes
        .lines()
        .filter_map(|line| {
            let fields: HashMap<&str, &str> = line
                .split_whitespace()
                .filter_map(|field| field.split_once('='))
                .collect();
            let name = *fields.get("NodeName")?;
            let tres = |key: &str| {
                fields
                    .get(key)?
                    .split(',')
                    .find_map(|entry| entry.strip_prefix("gres/gpu="))?
                    .parse::<u32>()
                    .ok()
            };
            let total = tres("CfgTRES")?;
            let used = tres("AllocTRES").unwrap_or(0);
            let runs = held.remove(name).unwrap_or_default();
            let ours: u32 = runs.values().sum();
            let model = fields.get("Gres").and_then(|gres| {
                let parts: Vec<&str> = gres.split('(').next()?.split(':').collect();
                (parts.len() == 3 && parts[0] == "gpu").then(|| parts[1].to_owned())
            });
            Some(Machine {
                name: name.to_owned(),
                allocation: Some(Allocation {
                    gpus: Some(total),
                    model,
                    memory_bytes: None,
                    others: Some(used.saturating_sub(ours)),
                    runs,
                }),
                ..Machine::default()
            })
        })
        .collect()
}

fn gres_gpus(gres: &str) -> Option<u32> {
    gres.split(',')
        .find(|part| part.contains("gpu"))?
        .split('(')
        .next()?
        .rsplit(':')
        .next()?
        .parse()
        .ok()
}

struct Pod {
    namespace: String,
    name: String,
    node: String,
    gpus: u32,
    run: String,
    ports: Vec<u16>,
}

async fn kubernetes(plan: &Plan) -> Target {
    let mut target = Target::new(plan);
    let context = Some(plan.target.as_str()).filter(|context| !context.is_empty());
    let namespace = plan
        .namespace
        .as_deref()
        .filter(|namespace| !namespace.is_empty())
        .unwrap_or("default");
    let ours: HashSet<&str> = plan.runs.iter().map(|run| run.id.as_str()).collect();
    let mut gaps = Vec::new();

    let (nodes, pods) = tokio::join!(
        kubectl(context, &["get", "nodes", "-o", K8S_NODES]),
        kubectl(
            context,
            &["get", "pods", "--all-namespaces", K8S_LIVE, "-o", K8S_PODS]
        ),
    );
    let (pods, cluster_wide) = match pods {
        Ok(out) => (parse_pods(&out), true),
        Err(error) if forbidden(&error) => {
            match kubectl(
                context,
                &["get", "pods", "-n", namespace, K8S_LIVE, "-o", K8S_PODS],
            )
            .await
            {
                Ok(out) => {
                    gaps.push(format!(
                        "Your kubeconfig can only list pods in {namespace}, so GPUs others hold aren't counted."
                    ));
                    (parse_pods(&out), false)
                }
                Err(error) => {
                    return target.failed(anyhow!("couldn't list pods in {namespace} ({error})"))
                }
            }
        }
        Err(error) => return target.failed(anyhow!("{error}")),
    };

    let mut machines: BTreeMap<String, Machine> = BTreeMap::new();
    match nodes {
        Ok(out) => {
            for line in out.lines() {
                let fields: Vec<&str> = line.split('\t').collect();
                let [name, gpus, product, memory] = fields[..] else {
                    continue;
                };
                let Some(total) = gpus.parse::<u32>().ok().filter(|&n| n > 0) else {
                    continue;
                };
                machines.insert(
                    name.to_owned(),
                    Machine {
                        name: name.to_owned(),
                        allocation: Some(Allocation {
                            gpus: Some(total),
                            model: Some(product.replace('-', " ")).filter(|p| !p.is_empty()),
                            memory_bytes: memory.parse::<f64>().ok().map(|mib| (mib * MIB) as u64),
                            runs: BTreeMap::new(),
                            others: cluster_wide.then_some(0),
                        }),
                        ..Machine::default()
                    },
                );
            }
        }
        Err(error) if forbidden(&error) => gaps.push(
            "Your kubeconfig can't list the cluster's nodes, so free GPUs aren't shown.".into(),
        ),
        Err(error) => gaps.push(format!("Couldn't list the cluster's nodes: {error}")),
    }

    for pod in pods
        .iter()
        .filter(|pod| pod.gpus > 0 && !pod.node.is_empty())
    {
        let machine = machines.entry(pod.node.clone()).or_insert_with(|| Machine {
            name: pod.node.clone(),
            allocation: Some(Allocation {
                others: cluster_wide.then_some(0),
                ..Allocation::default()
            }),
            ..Machine::default()
        });
        let Some(allocation) = machine.allocation.as_mut() else {
            continue;
        };
        if ours.contains(pod.run.as_str()) {
            *allocation.runs.entry(pod.run.clone()).or_default() += pod.gpus;
        } else if let Some(others) = &mut allocation.others {
            *others += pod.gpus;
        }
    }

    let exporters: HashMap<&str, &Pod> = pods
        .iter()
        .filter(|pod| pod.name.contains("dcgm-exporter") && !pod.node.is_empty())
        .map(|pod| (pod.node.as_str(), pod))
        .collect();
    let runs_by_pod: HashMap<(&str, &str), &str> = pods
        .iter()
        .map(|pod| {
            (
                (pod.namespace.as_str(), pod.name.as_str()),
                pod.run.as_str(),
            )
        })
        .collect();
    let reads = machines.values().filter_map(|machine| {
        let exporter = exporters.get(machine.name.as_str())?;
        let port = if exporter.ports.contains(&DCGM_PORT) {
            DCGM_PORT
        } else {
            exporter.ports.first().copied().unwrap_or(DCGM_PORT)
        };
        let path = format!(
            "/api/v1/namespaces/{}/pods/{}:{port}/proxy/metrics",
            exporter.namespace, exporter.name
        );
        Some(async move {
            let raw = format!("--raw={path}");
            (
                machine.name.clone(),
                kubectl(context, &["get", raw.as_str()]).await,
            )
        })
    });
    for (node, metrics) in join_all(reads).await {
        let Some(machine) = machines.get_mut(&node) else {
            continue;
        };
        match metrics {
            Ok(metrics) => {
                let mut gpus = parse_dcgm(&metrics, &runs_by_pod);
                if let Some(allocation) = machine.allocation.as_mut() {
                    if allocation.others == Some(0) && allocation.runs.is_empty() {
                        for gpu in &mut gpus {
                            gpu.processes = Some(Vec::new());
                        }
                    }
                    if let Some(gpu) = gpus.first() {
                        allocation.model = Some(gpu.name.clone());
                    }
                    if allocation.memory_bytes.is_none() {
                        allocation.memory_bytes =
                            gpus.iter().find_map(|gpu| gpu.memory_total_bytes);
                    }
                }
                machine.gpus = Some(gpus);
            }
            Err(error) => {
                machine.gap = Some(format!("Couldn't read GPU activity on {node}: {error}"))
            }
        }
    }

    target.machines = machines.into_values().collect();
    target.gap = (!gaps.is_empty()).then(|| gaps.join(" "));
    target
}

fn parse_pods(out: &str) -> Vec<Pod> {
    let count = |field: &str| {
        field
            .split_whitespace()
            .filter_map(|n| n.parse::<u32>().ok())
            .sum::<u32>()
    };
    out.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let [namespace, name, node, limits, requests, run, ports] = fields[..] else {
                return None;
            };
            Some(Pod {
                namespace: namespace.to_owned(),
                name: name.to_owned(),
                node: node.to_owned(),
                gpus: count(limits).max(count(requests)),
                run: run.to_owned(),
                ports: ports
                    .split_whitespace()
                    .filter_map(|port| port.parse().ok())
                    .collect(),
            })
        })
        .collect()
}

fn parse_dcgm(text: &str, runs_by_pod: &HashMap<(&str, &str), &str>) -> Vec<GpuUsage> {
    let mut gpus: BTreeMap<u32, GpuUsage> = BTreeMap::new();
    let mut free_mib: HashMap<u32, f64> = HashMap::new();
    let mut pods: HashMap<u32, (String, String)> = HashMap::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let Some((name, rest)) = line.split_once('{') else {
            continue;
        };
        let Some((labels, value)) = rest.rsplit_once('}') else {
            continue;
        };
        let Some(value) = value
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<f64>().ok())
        else {
            continue;
        };
        let labels = prometheus_labels(labels);
        let Some(index) = labels.get("gpu").and_then(|gpu| gpu.parse::<u32>().ok()) else {
            continue;
        };
        let gpu = gpus.entry(index).or_insert_with(|| GpuUsage {
            index,
            name: labels
                .get("modelName")
                .cloned()
                .unwrap_or_else(|| "NVIDIA GPU".into()),
            uuid: labels.get("UUID").cloned(),
            shared_memory: false,
            utilization: None,
            memory_used_bytes: None,
            memory_total_bytes: None,
            temperature_c: None,
            power_watts: None,
            power_limit_watts: None,
            processes: None,
        });
        if let (Some(namespace), Some(pod)) = (labels.get("namespace"), labels.get("pod")) {
            if !pod.is_empty() {
                pods.insert(index, (namespace.clone(), pod.clone()));
            }
        }
        match name {
            "DCGM_FI_DEV_GPU_UTIL" => gpu.utilization = Some(value),
            "DCGM_FI_DEV_FB_USED" => gpu.memory_used_bytes = Some((value * MIB) as u64),
            "DCGM_FI_DEV_FB_TOTAL" => gpu.memory_total_bytes = Some((value * MIB) as u64),
            "DCGM_FI_DEV_FB_FREE" => {
                free_mib.insert(index, value);
            }
            "DCGM_FI_DEV_POWER_USAGE" => gpu.power_watts = Some(value),
            "DCGM_FI_DEV_GPU_TEMP" => gpu.temperature_c = Some(value),
            _ => {}
        }
    }
    for gpu in gpus.values_mut() {
        if gpu.memory_total_bytes.is_none() {
            if let (Some(used), Some(free)) = (gpu.memory_used_bytes, free_mib.get(&gpu.index)) {
                gpu.memory_total_bytes = Some(used + (free * MIB) as u64);
            }
        }
    }
    if !pods.is_empty() {
        for gpu in gpus.values_mut() {
            let held = pods.get(&gpu.index).map(|(namespace, pod)| GpuProcess {
                pid: None,
                user: None,
                command: Some(pod.clone()),
                run_id: runs_by_pod
                    .get(&(namespace.as_str(), pod.as_str()))
                    .filter(|run| !run.is_empty())
                    .map(|run| (*run).to_owned()),
                memory_bytes: gpu.memory_used_bytes,
            });
            gpu.processes = Some(held.into_iter().collect());
        }
    }
    gpus.into_values().collect()
}

fn prometheus_labels(raw: &str) -> HashMap<String, String> {
    let mut labels = HashMap::new();
    let mut chars = raw.chars().peekable();
    loop {
        let key: String = chars
            .by_ref()
            .skip_while(|c| *c == ',' || c.is_whitespace())
            .take_while(|c| *c != '=')
            .collect();
        if key.is_empty() || chars.next() != Some('"') {
            return labels;
        }
        let mut value = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => value.push('\n'),
                    Some(other) => value.push(other),
                    None => break,
                },
                other => value.push(other),
            }
        }
        labels.insert(key.trim().to_owned(), value);
    }
}

async fn kubectl(context: Option<&str>, args: &[&str]) -> std::result::Result<String, String> {
    let mut cmd = system::process::tokio_command("kubectl");
    if let Some(context) = context {
        cmd.arg("--context").arg(context);
    }
    cmd.arg("--request-timeout=10s")
        .args(args)
        .kill_on_drop(true);
    let out = tokio::time::timeout(KUBECTL_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            format!(
                "kubectl didn't answer within {} seconds.",
                KUBECTL_TIMEOUT.as_secs()
            )
        })?
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "kubectl isn't installed on this computer.".to_owned()
            } else {
                format!("couldn't run kubectl ({error}).")
            }
        })?;
    if !out.status.success() {
        return Err(first_line(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn forbidden(error: &str) -> bool {
    error.contains("Forbidden") || error.contains("forbidden")
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no error output")
        .to_owned()
}
