use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures::future::join_all;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Cx;
use crate::handle::Handle;
use api::{ApiError, Command, Method};
use remote::ssh::{ssh_run, SshTarget};
use system::error::{anyhow, Result};
use system::now_ms;

const CACHE_TTL: Duration = Duration::from_secs(4);
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const MIB: f64 = 1024.0 * 1024.0;

const NVIDIA_SCRIPT: &str = r#"hostname
command -v nvidia-smi >/dev/null 2>&1 || exit 0
nvidia-smi --query-gpu=index,uuid,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw --format=csv,noheader,nounits || exit 1
echo ---
nvidia-smi --query-compute-apps=gpu_uuid,pid --format=csv,noheader,nounits 2>/dev/null | while IFS=', ' read -r uuid pid; do
  printf '%s,%s\n' "$uuid" "$(tr '\0' '\n' < "/proc/$pid/environ" 2>/dev/null | sed -n 's/^ORX_RUN_ID=//p' | head -n 1)"
done
"#;

const K8S_NODES: &str = r#"jsonpath={range .items[*]}{.metadata.name}{"\t"}{.status.allocatable.nvidia\.com/gpu}{"\t"}{.metadata.labels.nvidia\.com/gpu\.product}{"\t"}{.metadata.labels.nvidia\.com/gpu\.memory}{"\n"}{end}"#;
const K8S_PODS: &str = r#"jsonpath={range .items[*]}{.metadata.namespace}{"\t"}{.metadata.name}{"\t"}{.spec.nodeName}{"\t"}{.spec.containers[*].resources.limits.nvidia\.com/gpu}{"\t"}{.spec.containers[*].resources.requests.nvidia\.com/gpu}{"\t"}{.metadata.labels.or_run}{"\t"}{.spec.containers[*].ports[*].containerPort}{"\n"}{end}"#;
const K8S_LIVE: &str = "--field-selector=status.phase!=Succeeded,status.phase!=Failed";
const DCGM_PORT: u16 = 9400;

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct GpusQuery {
    pub backend: String,
}

#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GpuReport {
    sampled_at: i64,
    machines: Vec<Machine>,
    gaps: Vec<String>,
    flavors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "GpuMachine")]
struct Machine {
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
    gpus: Vec<Gpu>,
}

#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "GpuUse")]
struct Gpu {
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

pub struct LiveRun {
    pub id: String,
    pub handle: Option<Handle>,
    pub flavor: Option<String>,
}

pub struct ComputeGpus;

impl Command for ComputeGpus {
    const NAME: &'static str = "compute.gpus";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/compute/gpus";
    type Path = ();
    type Input = GpusQuery;
    type Output = GpuReport;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(cx: Cx, (): (), query: GpusQuery) -> std::result::Result<GpuReport, ApiError> {
        if query.backend == "pbs_job" {
            return Ok(pbs().await?);
        }
        static CACHE: OnceLock<tokio::sync::Mutex<HashMap<String, (Instant, GpuReport)>>> =
            OnceLock::new();
        let mut cache = CACHE.get_or_init(Default::default).lock().await;
        if let Some((at, report)) = cache.get(&query.backend) {
            if at.elapsed() < CACHE_TTL {
                return Ok(report.clone());
            }
        }

        let backend = query.backend.clone();
        let app = cx.app;
        let runs = tokio::task::spawn_blocking(move || app.live_runs(&backend))
            .await
            .map_err(|e| ApiError::from(anyhow!("GPU read task failed: {e}")))??;
        let report = read(&query.backend, runs).await?;
        cache.insert(query.backend, (Instant::now(), report.clone()));
        Ok(report)
    }
}

async fn read(backend: &str, runs: Vec<LiveRun>) -> Result<GpuReport> {
    let mut report = GpuReport {
        sampled_at: now_ms(),
        ..GpuReport::default()
    };
    match backend {
        "k8s_job" => kubernetes(&runs, &mut report).await?,
        "ssh_job" => hosts(&runs, &mut report).await,
        "slurm_job" => slurm(&runs, &mut report).await,
        "local_job" => this_computer(&runs, &mut report).await,
        _ => {}
    }
    report.flavors = runs
        .into_iter()
        .filter_map(|run| Some((run.id, run.flavor?)))
        .collect();
    Ok(report)
}

struct Pod {
    namespace: String,
    name: String,
    node: String,
    gpus: u32,
    run: String,
    ports: Vec<u16>,
}

async fn kubernetes(runs: &[LiveRun], report: &mut GpuReport) -> Result<()> {
    let Some(settings) = crate::jobs::kubernetes::load_settings()? else {
        report
            .gaps
            .push("Kubernetes isn't set up. Set it up in Settings, Compute.".into());
        return Ok(());
    };
    let context = settings.context.as_deref();
    let namespace = settings.namespace.as_str();
    let ours: HashSet<&str> = runs.iter().map(|run| run.id.as_str()).collect();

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
            let out = match kubectl(
                context,
                &["get", "pods", "-n", namespace, K8S_LIVE, "-o", K8S_PODS],
            )
            .await
            {
                Ok(out) => out,
                Err(error) => {
                    report
                        .gaps
                        .push(format!("Couldn't list pods in {namespace}: {error}"));
                    return Ok(());
                }
            };
            report.gaps.push(format!(
                "Your kubeconfig can only list pods in {namespace}, so GPUs others hold aren't counted and GPU activity isn't shown."
            ));
            (parse_pods(&out), false)
        }
        Err(error) => {
            report
                .gaps
                .push(format!("Couldn't reach the cluster: {error}"));
            return Ok(());
        }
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
                        model: Some(product.replace('-', " ")).filter(|p| !p.is_empty()),
                        memory_bytes: memory.parse::<f64>().ok().map(|mib| (mib * MIB) as u64),
                        total: Some(total),
                        others: cluster_wide.then_some(0),
                        ..Machine::default()
                    },
                );
            }
        }
        Err(error) if forbidden(&error) => report.gaps.push(
            "Your kubeconfig can't list the cluster's nodes, so free GPUs aren't shown.".into(),
        ),
        Err(error) => report
            .gaps
            .push(format!("Couldn't list the cluster's nodes: {error}")),
    }

    let mut run_of_pod: HashMap<(&str, &str), &str> = HashMap::new();
    for pod in pods
        .iter()
        .filter(|pod| pod.gpus > 0 && !pod.node.is_empty())
    {
        let machine = machines.entry(pod.node.clone()).or_insert_with(|| Machine {
            name: pod.node.clone(),
            others: cluster_wide.then_some(0),
            ..Machine::default()
        });
        if ours.contains(pod.run.as_str()) {
            *machine.runs.entry(pod.run.clone()).or_default() += pod.gpus;
            run_of_pod.insert((&pod.namespace, &pod.name), &pod.run);
        } else if let Some(others) = &mut machine.others {
            *others += pod.gpus;
        }
    }

    let exporters: HashMap<&str, &Pod> = pods
        .iter()
        .filter(|pod| pod.name.contains("dcgm-exporter") && !pod.node.is_empty())
        .map(|pod| (pod.node.as_str(), pod))
        .collect();
    if cluster_wide && exporters.is_empty() && !machines.is_empty() {
        report
            .gaps
            .push("No DCGM exporter runs in the cluster, so GPU activity isn't shown.".into());
    }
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
        let metrics = match metrics {
            Ok(metrics) => metrics,
            Err(error) => {
                report
                    .gaps
                    .push(format!("Couldn't read GPU activity on {node}: {error}"));
                continue;
            }
        };
        let Some(machine) = machines.get_mut(&node) else {
            continue;
        };
        let (gpus, model) = parse_dcgm(&metrics, &run_of_pod);
        let attributes = gpus.iter().any(|gpu| gpu.busy == Some(true))
            || (machine.runs.is_empty() && machine.others == Some(0));
        machine.gpus = gpus
            .into_iter()
            .map(|gpu| Gpu {
                busy: gpu.busy.filter(|_| attributes),
                ..gpu
            })
            .collect();
        if model.is_some() {
            machine.model = model;
        }
        if machine.memory_bytes.is_none() {
            machine.memory_bytes = machine.gpus.iter().find_map(|gpu| gpu.memory_total_bytes);
        }
    }

    report.machines = machines.into_values().collect();
    Ok(())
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

fn parse_dcgm(text: &str, run_of_pod: &HashMap<(&str, &str), &str>) -> (Vec<Gpu>, Option<String>) {
    let mut gpus: BTreeMap<u32, Gpu> = BTreeMap::new();
    let mut free_mib: HashMap<u32, f64> = HashMap::new();
    let mut model = None;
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
        let gpu = gpus.entry(index).or_insert_with(|| Gpu {
            index,
            busy: Some(false),
            ..Gpu::default()
        });
        if let (Some(namespace), Some(pod)) = (labels.get("namespace"), labels.get("pod")) {
            if !pod.is_empty() {
                gpu.busy = Some(true);
                if let Some(run) = run_of_pod.get(&(namespace.as_str(), pod.as_str())) {
                    gpu.run_id = Some((*run).to_owned());
                }
            }
        }
        if model.is_none() {
            model = labels.get("modelName").cloned();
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
    (gpus.into_values().collect(), model)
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
    cmd.arg("--request-timeout=15s")
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(PROBE_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "kubectl didn't answer within 20 seconds.".to_owned())?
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

async fn hosts(runs: &[LiveRun], report: &mut GpuReport) {
    let mut hosts: Vec<&str> = runs
        .iter()
        .filter_map(|run| match &run.handle {
            Some(Handle::Ssh { host, .. }) => Some(host.as_str()),
            _ => None,
        })
        .collect();
    hosts.sort_unstable();
    hosts.dedup();
    let ours: HashSet<&str> = runs.iter().map(|run| run.id.as_str()).collect();

    let reads = hosts.into_iter().map(|host| async move {
        let out = tokio::time::timeout(
            PROBE_TIMEOUT,
            ssh_run(&SshTarget::alias(host), NVIDIA_SCRIPT, None),
        )
        .await;
        (host, out)
    });
    for (host, out) in join_all(reads).await {
        match out {
            Ok(Ok(out)) => {
                let (_, gpus) = out.split_once('\n').unwrap_or_default();
                report.machines.push(parse_nvidia(host, gpus, &ours));
            }
            Ok(Err(error)) => report
                .gaps
                .push(format!("Couldn't read the GPUs on {host}: {error}")),
            Err(_) => report.gaps.push(format!(
                "{host} didn't answer within 20 seconds, so its GPUs aren't shown."
            )),
        }
    }
}

async fn this_computer(runs: &[LiveRun], report: &mut GpuReport) {
    let ours: HashSet<&str> = runs.iter().map(|run| run.id.as_str()).collect();
    let mut cmd = if cfg!(windows) {
        let mut cmd = system::process::tokio_command("nvidia-smi");
        cmd.args([
            "--query-gpu=index,uuid,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw",
            "--format=csv,noheader,nounits",
        ]);
        cmd
    } else {
        let mut cmd = system::process::tokio_command("sh");
        cmd.arg("-c").arg(NVIDIA_SCRIPT);
        cmd
    };
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(PROBE_TIMEOUT, cmd.output()).await {
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(Err(error)) => report
            .gaps
            .push(format!("Couldn't read this computer's GPUs: {error}")),
        Ok(Ok(out)) if !out.status.success() => report.gaps.push(format!(
            "Couldn't read this computer's GPUs: {}",
            first_line(&String::from_utf8_lossy(&out.stderr))
        )),
        Ok(Ok(out)) => {
            let out = String::from_utf8_lossy(&out.stdout);
            let (name, gpus) = if cfg!(windows) {
                let name = system::shell_env::var("COMPUTERNAME")
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (name, out.as_ref())
            } else {
                let (name, gpus) = out.split_once('\n').unwrap_or_default();
                (name.trim().to_owned(), gpus)
            };
            let machine = parse_nvidia(&name, gpus, &ours);
            if machine.total.is_some_and(|total| total > 0) {
                report.machines.push(machine);
            }
        }
        Err(_) => report
            .gaps
            .push("nvidia-smi didn't answer within 20 seconds.".into()),
    }
}

fn parse_nvidia(name: &str, out: &str, ours: &HashSet<&str>) -> Machine {
    let rest: Vec<&str> = out.lines().collect();
    let split = rest.iter().position(|line| line.trim() == "---");
    let (gpu_lines, app_lines) = match split {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => (&rest[..], &[][..]),
    };

    let number = |field: &str| field.trim().parse::<f64>().ok();
    let mut model = None;
    let mut by_uuid: HashMap<&str, usize> = HashMap::new();
    let mut gpus: Vec<Gpu> = Vec::new();
    for line in gpu_lines {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let [index, uuid, gpu_model, utilization, used, total, temperature, power] = fields[..]
        else {
            continue;
        };
        let Ok(index) = index.parse::<u32>() else {
            continue;
        };
        model.get_or_insert_with(|| gpu_model.to_owned());
        by_uuid.insert(uuid, gpus.len());
        gpus.push(Gpu {
            index,
            busy: split.map(|_| false),
            utilization: number(utilization),
            memory_used_bytes: number(used).map(|mib| (mib * MIB) as u64),
            memory_total_bytes: number(total).map(|mib| (mib * MIB) as u64),
            temperature_c: number(temperature),
            power_watts: number(power),
            run_id: None,
        });
    }
    for line in app_lines {
        let Some((uuid, run)) = line.trim().split_once(',') else {
            continue;
        };
        let Some(&at) = by_uuid.get(uuid) else {
            continue;
        };
        let gpu = &mut gpus[at];
        gpu.busy = Some(true);
        if ours.contains(run) {
            gpu.run_id = Some(run.to_owned());
        }
    }

    let mut runs: BTreeMap<String, u32> = BTreeMap::new();
    for run in gpus.iter().filter_map(|gpu| gpu.run_id.clone()) {
        *runs.entry(run).or_default() += 1;
    }
    let others = split.map(|_| {
        gpus.iter()
            .filter(|gpu| gpu.busy == Some(true) && gpu.run_id.is_none())
            .count() as u32
    });
    Machine {
        name: name.to_owned(),
        model,
        memory_bytes: gpus.iter().find_map(|gpu| gpu.memory_total_bytes),
        total: Some(gpus.len() as u32),
        runs,
        others,
        gpus,
    }
}

async fn slurm(runs: &[LiveRun], report: &mut GpuReport) {
    let mut jobs: BTreeMap<&str, HashMap<&str, &str>> = BTreeMap::new();
    for run in runs {
        if let Some(Handle::Slurm {
            host,
            job: Some(job),
            ..
        }) = &run.handle
        {
            if !job.is_empty() && job.chars().all(|c| c.is_ascii_digit() || c == '_') {
                jobs.entry(host.as_str())
                    .or_default()
                    .insert(job.as_str(), run.id.as_str());
            }
        }
    }

    let reads = jobs.into_iter().map(|(host, jobs)| async move {
        let ids = jobs.keys().copied().collect::<Vec<_>>().join(",");
        let script = format!(
            "squeue -h -j {ids} -o '%i|%N|%b' | while IFS='|' read -r id nodes gres; do \
               for node in $(scontrol show hostnames \"$nodes\" 2>/dev/null); do echo \"$id|$node|$gres\"; done; \
             done; echo ---; \
             nodes=$(squeue -h -j {ids} -o %N | grep . | sort -u | paste -sd, -); \
             [ -z \"$nodes\" ] || scontrol -o show node \"$nodes\""
        );
        let out = tokio::time::timeout(
            PROBE_TIMEOUT,
            ssh_run(&SshTarget::alias(host), &script, None),
        )
        .await;
        (host, jobs, out)
    });
    for (host, jobs, out) in join_all(reads).await {
        match out {
            Ok(Ok(out)) => report.machines.extend(parse_slurm(&out, &jobs)),
            Ok(Err(error)) => report
                .gaps
                .push(format!("Couldn't read Slurm's nodes from {host}: {error}")),
            Err(_) => report.gaps.push(format!(
                "{host} didn't answer within 20 seconds, so its Slurm nodes aren't shown."
            )),
        }
    }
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
                model,
                total: Some(total),
                others: Some(used.saturating_sub(ours)),
                runs,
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

async fn pbs() -> Result<GpuReport> {
    static CACHE: OnceLock<tokio::sync::Mutex<Option<(String, Instant, GpuReport)>>> =
        OnceLock::new();
    let host = crate::prepare::pbs::settings()?.host;
    let mut cache = CACHE.get_or_init(Default::default).lock().await;
    if let Some((alias, at, report)) = cache.as_ref() {
        if alias == &host && at.elapsed() < Duration::from_secs(180) {
            return Ok(report.clone());
        }
    }
    let mut report = GpuReport::default();
    let target = SshTarget::alias(&host);
    let response = tokio::time::timeout(
        Duration::from_secs(420),
        remote::ssh::direct_run(&target, "chk_gpu", None),
    )
    .await;
    match response {
        Err(_) => report.gaps.push(format!(
            "chk_gpu on {host} timed out. Check the login node before refreshing."
        )),
        Ok(Err(e)) => report
            .gaps
            .push(format!("Cannot read chk_gpu on {host}: {e}")),
        Ok(Ok(out)) => {
            let mut model = None;
            for line in out.lines().map(str::trim) {
                if let Some((header, _)) = line.split_once("Valid type:") {
                    model = Some(
                        header
                            .trim_matches(|ch: char| ch == '-' || ch.is_whitespace())
                            .to_string(),
                    );
                    continue;
                }
                let Some((label, slots)) = line.split_once("):") else {
                    continue;
                };
                let Some((node, kind)) = label.split_once('(') else {
                    continue;
                };
                if node.parse::<u32>().is_err() || matches!(kind, "T" | "P") || node == "101" {
                    continue;
                }
                let Some(model) = &model else { continue };
                let mut gpus = Vec::new();
                for slot in slots.split('[').skip(1) {
                    let busy = match slot.trim_end() {
                        "x]" => Some(true),
                        " ]" => Some(false),
                        _ => None,
                    };
                    gpus.push(Gpu {
                        index: gpus.len() as u32,
                        busy,
                        ..Gpu::default()
                    });
                }
                if gpus.is_empty() || gpus.iter().any(|g| g.busy.is_none()) {
                    report.gaps.push(format!(
                        "Check G{node} in chk_gpu. Its slot status is unknown."
                    ));
                    continue;
                }
                report.machines.push(Machine {
                    name: format!("G{node} ({kind})"),
                    model: Some(model.clone()),
                    total: Some(gpus.len() as u32),
                    others: Some(gpus.iter().filter(|g| g.busy == Some(true)).count() as u32),
                    gpus,
                    ..Machine::default()
                });
            }
            if report.machines.is_empty() {
                report.gaps.push(format!("No GPU rows returned by chk_gpu on {host}. Wait a few minutes before refreshing."));
            }
        }
    }
    report.sampled_at = now_ms();
    *cache = Some((host, Instant::now(), report.clone()));
    Ok(report)
}
