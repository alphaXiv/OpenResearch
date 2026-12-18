use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use api::{blocking_api, ApiError, Command, Method};
use compute::handle::{handle_of, Handle};
use futures::future::join_all;
use orx_host_proto::{Request, Response};
use orx_usage::{GpuProcess, GpuUsage, MachineUsage, Sampler};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use system::error::{anyhow, Result};
use system::now_ms;

use super::{Cx, Runs};
use crate::db::RunsDb;
use crate::runtime::LiveHost;

const CACHE_TTL: Duration = Duration::from_secs(3);
const THIS_COMPUTER_TTL: Duration = Duration::from_secs(2);
const TARGET_TIMEOUT: Duration = Duration::from_secs(15);
const RENTAL_TIMEOUT: Duration = Duration::from_secs(10);
const SLURM_EXEC_MS: u32 = 10_000;
const MIB: f64 = 1024.0 * 1024.0;

const K8S_NODES: &str = r#"jsonpath={range .items[*]}{.metadata.name}{"\t"}{.status.allocatable.nvidia\.com/gpu}{"\t"}{.metadata.labels.nvidia\.com/gpu\.product}{"\t"}{.metadata.labels.nvidia\.com/gpu\.memory}{"\n"}{end}"#;
const K8S_PODS: &str = r#"jsonpath={range .items[*]}{.metadata.namespace}{"\t"}{.metadata.name}{"\t"}{.spec.nodeName}{"\t"}{.spec.containers[*].resources.limits.nvidia\.com/gpu}{"\t"}{.spec.containers[*].resources.requests.nvidia\.com/gpu}{"\t"}{.metadata.labels.or_run}{"\t"}{.spec.containers[*].ports[*].containerPort}{"\n"}{end}"#;
const K8S_LIVE: &str = "--field-selector=status.phase!=Succeeded,status.phase!=Failed";
const KUBECTL_TIMEOUT: Duration = Duration::from_secs(12);
const DCGM_PORT: u16 = 9400;

#[derive(Deserialize, JsonSchema)]
pub struct UsageQuery {
    backend: Option<String>,
    target: Option<String>,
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
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UsageTarget")]
struct Target {
    backend: String,
    target: String,
    name: String,
    state: State,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    gap: Option<String>,
    machines: Vec<Machine>,
    runs: Vec<RunRow>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UsageState")]
enum State {
    Live,
    Unreachable,
    NoUsage,
}

#[derive(Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "UsageMachine")]
struct Machine {
    name: String,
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
struct RunRow {
    run_id: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    machine: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<u32>")]
    gpus: Option<u32>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    flavor: Option<String>,
}

struct LiveRun {
    id: String,
    handle: Option<Handle>,
    flavor: Option<String>,
}

struct Plan {
    backend: String,
    target: String,
    namespace: Option<String>,
    runs: Vec<LiveRun>,
}

impl Target {
    fn new(plan: &Plan, name: String) -> Self {
        Self {
            backend: plan.backend.clone(),
            target: plan.target.clone(),
            name,
            state: State::Live,
            gap: None,
            machines: Vec::new(),
            runs: plan
                .runs
                .iter()
                .map(|run| RunRow {
                    run_id: run.id.clone(),
                    machine: None,
                    gpus: None,
                    flavor: run.flavor.clone(),
                })
                .collect(),
        }
    }

    fn failed(mut self, error: anyhow::Error) -> Self {
        self.state = State::Unreachable;
        self.gap = Some(format!("Couldn't reach {}: {error:#}", self.name));
        self
    }
}

static CACHE: Mutex<BTreeMap<(String, String), (Instant, Target)>> = Mutex::new(BTreeMap::new());

struct Latest {
    sampler: Sampler,
    sample: Option<(Instant, MachineUsage)>,
}

static THIS_COMPUTER: Mutex<Latest> = Mutex::new(Latest {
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
        let backend = query.backend.as_deref();
        let targets = targets(&cx.runs, backend, query.target.as_deref()).await?;
        Ok(ComputeUsage {
            sampled_at: now_ms(),
            targets,
        })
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
        let mut report = GpuReport {
            sampled_at: now_ms(),
            ..GpuReport::default()
        };
        for target in targets(&cx.runs, Some(backend), None).await? {
            let ours: HashSet<&str> = target.runs.iter().map(|row| row.run_id.as_str()).collect();
            report.gaps.extend(target.gap.clone());
            for machine in &target.machines {
                report.gaps.extend(machine.gap.clone());
                if let Some(usage) = &machine.usage {
                    report.gaps.extend(usage.gaps.iter().cloned());
                }
                report.machines.extend(gpu_machine(machine, &ours));
            }
            report.flavors.extend(
                target
                    .runs
                    .iter()
                    .filter_map(|row| Some((row.run_id.clone(), row.flavor.clone()?))),
            );
        }
        Ok(report)
    }
}

fn gpu_machine(machine: &Machine, ours: &HashSet<&str>) -> Option<GpuMachine> {
    let sampled = machine.usage.as_ref().map(|usage| &usage.gpus);
    let usages = machine.gpus.as_ref().or(sampled);
    let gpus: Vec<GpuUse> = usages
        .into_iter()
        .flatten()
        .map(|gpu| GpuUse {
            index: gpu.index,
            run_id: gpu.processes.iter().flatten().find_map(|process| {
                process
                    .run_id
                    .clone()
                    .filter(|run| ours.contains(run.as_str()))
            }),
            busy: gpu
                .processes
                .as_ref()
                .map(|processes| !processes.is_empty()),
            utilization: gpu.utilization,
            memory_used_bytes: gpu.memory_used_bytes,
            memory_total_bytes: gpu.memory_total_bytes,
            power_watts: gpu.power_watts,
            temperature_c: gpu.temperature_c,
        })
        .collect();

    if let Some(allocation) = &machine.allocation {
        return Some(GpuMachine {
            name: machine.name.clone(),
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

    let first = usages.into_iter().flatten().next();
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
        name: machine.name.clone(),
        model: first.map(|gpu| gpu.name.clone()),
        memory_bytes: first.and_then(|gpu| gpu.memory_total_bytes),
        total: Some(gpus.len() as u32),
        runs,
        others,
        gpus,
    })
}

async fn targets(
    runs: &Arc<Runs>,
    backend: Option<&str>,
    target: Option<&str>,
) -> std::result::Result<Vec<Target>, ApiError> {
    let planner = runs.clone();
    let mut plans = blocking_api(move || Ok(plan(&planner)?)).await?;
    plans.retain(|plan| {
        let asked = match backend {
            Some(backend) => backend == plan.backend,
            None => plan.backend != "local",
        };
        asked && target.is_none_or(|target| target == plan.target)
    });

    let cached: HashMap<(String, String), Target> = {
        let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
        cache
            .iter()
            .map(|(key, (_, target))| (key.clone(), target.clone()))
            .collect()
    };
    let reads = plans.into_iter().map(|plan| {
        let key = (plan.backend.clone(), plan.target.clone());
        let hit = cached.get(&key).cloned();
        async move {
            if hit.is_some() {
                return hit;
            }
            let target = read(runs, plan).await?;
            CACHE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key, (Instant::now(), target.clone()));
            Some(target)
        }
    });
    Ok(join_all(reads).await.into_iter().flatten().collect())
}

fn plan(runs: &Runs) -> Result<Vec<Plan>> {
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
            "openresearch" => 3,
            _ => 4,
        };
        plans
            .entry((rank, backend.to_owned(), target.clone()))
            .or_insert_with(|| Plan {
                backend: backend.to_owned(),
                target,
                namespace: None,
                runs: Vec::new(),
            })
    }

    entry(&mut plans, "local", String::new());
    let slurm = compute::jobs::slurm::load_settings()?.and_then(|slurm| slurm.host);
    for host in runs.live_hosts() {
        if !remote::transport::managed(&host) && slurm.as_ref() != Some(&host) {
            entry(&mut plans, "ssh", host);
        }
    }
    if let Some(host) = slurm {
        entry(&mut plans, "slurm", host);
    }

    let store = runs.store();
    for run in RunsDb(&store).list_active_runs()? {
        let launch = RunsDb(&store)
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch);
        let handle = handle_of(&run);
        let (kind, target, context) = match (&launch, &handle) {
            (Some(launch), _) => (
                launch.kind.clone(),
                launch.target.clone(),
                launch.options["context"].as_str().map(str::to_owned),
            ),
            (None, Some(Handle::Legacy { descriptor })) => (
                descriptor.kind.clone(),
                descriptor.namespace.clone(),
                descriptor.context.clone(),
            ),
            _ => continue,
        };
        let backend = kind.strip_suffix("_job").unwrap_or(&kind);
        let flavor = launch
            .as_ref()
            .and_then(|launch| launch.options.get("flavor")?.as_str())
            .map(str::to_owned);
        let (target, namespace) = match backend {
            "ssh" | "slurm" => (target.unwrap_or_default(), None),
            "k8s" => (context.unwrap_or_default(), target),
            _ => (String::new(), None),
        };
        let plan = entry(&mut plans, backend, target);
        if let Some(namespace) = namespace {
            plan.namespace.get_or_insert(namespace);
        }
        plan.runs.push(LiveRun {
            id: run.id,
            handle,
            flavor,
        });
    }
    Ok(plans.into_values().collect())
}

async fn read(runs: &Runs, plan: Plan) -> Option<Target> {
    let name = match plan.backend.as_str() {
        "ssh" | "slurm" => plan.target.clone(),
        "k8s" if !plan.target.is_empty() => plan.target.clone(),
        backend => service(backend).to_owned(),
    };
    let read = async {
        match plan.backend.as_str() {
            "local" => Some(local(&plan, name.clone()).await),
            "ssh" => host(runs, &plan, name.clone()).await,
            "slurm" => slurm(runs, &plan, name.clone()).await,
            "k8s" => Some(kubernetes(&plan, name.clone()).await),
            "openresearch" => rentals(runs, &plan, name.clone()).await,
            _ => {
                let mut target = Target::new(&plan, name.clone());
                target.state = State::NoUsage;
                target.gap = Some(format!(
                    "{name} doesn't report how busy its machines are, so only what each run asked for is shown."
                ));
                Some(target)
            }
        }
    };
    match tokio::time::timeout(TARGET_TIMEOUT, read).await {
        Ok(target) => target,
        Err(_) => {
            let mut target = Target::new(&plan, name.clone());
            target.state = State::Unreachable;
            target.gap = Some(format!(
                "{name} didn't answer within {} seconds.",
                TARGET_TIMEOUT.as_secs()
            ));
            Some(target)
        }
    }
}

fn service(backend: &str) -> &str {
    match backend {
        "local" => "This computer",
        "k8s" => "Kubernetes",
        "openresearch" => "OpenResearch",
        "modal" => "Modal",
        "hf" => "Hugging Face Jobs",
        "vercel" => "Vercel",
        "ray" => "Ray",
        "tinker" => "Tinker",
        other => other,
    }
}

async fn sample(runs: &Runs, host: LiveHost) -> Result<Option<MachineUsage>> {
    match runs.request_live(host, Request::Sample {}).await? {
        None => Ok(None),
        Some(Response::Sample { usage }) => Ok(Some(MachineUsage {
            sampled_at: now_ms(),
            ..usage
        })),
        Some(Response::Error { message, .. }) => Err(anyhow!("{message}")),
        Some(other) => Err(anyhow!("orx-host answered a usage request with {other:?}")),
    }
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

async fn local(plan: &Plan, name: String) -> Target {
    let mut target = Target::new(plan, name);
    let usage = match tokio::task::spawn_blocking(this_computer).await {
        Ok(usage) => usage,
        Err(error) => return target.failed(anyhow!("the usage reader stopped ({error})")),
    };
    let machine = usage.hostname.clone().unwrap_or_default();
    for row in &mut target.runs {
        row.machine = Some(machine.clone());
        row.gpus = gpus_held(&usage, &row.run_id);
    }
    target.machines.push(Machine {
        name: machine,
        usage: Some(usage),
        ..Machine::default()
    });
    target
}

async fn host(runs: &Runs, plan: &Plan, name: String) -> Option<Target> {
    let mut target = Target::new(plan, name);
    for row in &mut target.runs {
        row.machine = Some(plan.target.clone());
    }
    let host = LiveHost::Alias {
        alias: plan.target.clone(),
        slurm: false,
    };
    let usage = match sample(runs, host).await {
        Ok(usage) => usage?,
        Err(error) => return Some(target.failed(error)),
    };
    for row in &mut target.runs {
        row.gpus = gpus_held(&usage, &row.run_id);
    }
    target.machines.push(Machine {
        name: plan.target.clone(),
        usage: Some(usage),
        ..Machine::default()
    });
    Some(target)
}

async fn rentals(runs: &Runs, plan: &Plan, name: String) -> Option<Target> {
    let mut target = Target::new(plan, name);
    let reads = plan.runs.iter().map(|run| async move {
        let read = tokio::time::timeout(
            RENTAL_TIMEOUT,
            sample(runs, LiveHost::Rental(run.id.clone())),
        );
        (run.id.clone(), read.await)
    });
    for (run, read) in join_all(reads).await {
        let mut machine = Machine {
            name: run.clone(),
            ..Machine::default()
        };
        match read {
            Ok(Ok(None)) => continue,
            Ok(Ok(Some(usage))) => {
                if let Some(row) = target.runs.iter_mut().find(|row| row.run_id == run) {
                    row.gpus = gpus_held(&usage, &run);
                }
                machine.usage = Some(usage);
            }
            Ok(Err(error)) => machine.gap = Some(format!("Couldn't reach this rental: {error:#}")),
            Err(_) => {
                machine.gap = Some(format!(
                    "This rental didn't answer within {} seconds.",
                    RENTAL_TIMEOUT.as_secs()
                ))
            }
        }
        if let Some(row) = target.runs.iter_mut().find(|row| row.run_id == run) {
            row.machine = Some(run);
        }
        target.machines.push(machine);
    }
    if target.machines.is_empty() {
        return None;
    }
    if target
        .machines
        .iter()
        .all(|machine| machine.usage.is_none())
    {
        target.state = State::Unreachable;
    }
    Some(target)
}

async fn slurm(runs: &Runs, plan: &Plan, name: String) -> Option<Target> {
    let cluster = plan.target.as_str();
    let mut target = Target::new(plan, name);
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
            "squeue -h -j {ids} -o '%i|%N|%b' | while IFS='|' read -r id nodes gres; do \
               for node in $(scontrol show hostnames \"$nodes\" 2>/dev/null); do echo \"$id|$node|$gres\"; done; \
             done; echo ---; \
             nodes=$(squeue -h -j {ids} -o %N | grep . | sort -u | paste -sd, -); \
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
    for row in &mut target.runs {
        let held: Vec<(&str, u32)> = target
            .machines
            .iter()
            .filter_map(|machine| {
                let gpus = *machine.allocation.as_ref()?.runs.get(&row.run_id)?;
                Some((machine.name.as_str(), gpus))
            })
            .collect();
        if let [(node, _)] = held[..] {
            row.machine = Some(node.to_owned());
        }
        if !held.is_empty() {
            row.gpus = Some(held.iter().map(|(_, gpus)| gpus).sum());
        }
    }

    let failure = if result.timed_out {
        Some(format!(
            "Slurm didn't answer on {cluster} within {} seconds.",
            SLURM_EXEC_MS / 1000
        ))
    } else if result.code != Some(0) && target.machines.is_empty() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        Some(format!(
            "Couldn't read Slurm's nodes on {cluster}: {}",
            first_line(&stderr)
        ))
    } else {
        None
    };
    target.gap = Some(match failure {
        Some(failure) => failure,
        None if jobs.is_empty() => format!(
            "None of your runs are on {cluster} right now. orx shows the Slurm nodes your runs hold, not how busy they are."
        ),
        None => format!(
            "Slurm shows which GPUs your runs hold on {cluster}, not how busy they are."
        ),
    });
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

async fn kubernetes(plan: &Plan, name: String) -> Target {
    let mut target = Target::new(plan, name);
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
                        "Your kubeconfig can only list pods in {namespace}, so GPUs others hold aren't counted and GPU activity isn't shown."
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
    if cluster_wide && exporters.is_empty() && !machines.is_empty() {
        gaps.push("No DCGM exporter runs in the cluster, so GPU activity isn't shown.".into());
    }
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
                let gpus = parse_dcgm(&metrics, &runs_by_pod);
                if let Some(allocation) = machine.allocation.as_mut() {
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

    for row in &mut target.runs {
        let held: Vec<(&str, u32)> = machines
            .values()
            .filter_map(|machine| {
                let gpus = *machine.allocation.as_ref()?.runs.get(&row.run_id)?;
                Some((machine.name.as_str(), gpus))
            })
            .collect();
        if let [(node, _)] = held[..] {
            row.machine = Some(node.to_owned());
        }
        if !held.is_empty() {
            row.gpus = Some(held.iter().map(|(_, gpus)| gpus).sum());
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
            pods.insert(index, (namespace.clone(), pod.clone()));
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
        .stdin(Stdio::null())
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
