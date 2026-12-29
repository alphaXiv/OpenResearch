use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod nvidia;
mod probe;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

const SAMPLE_BUDGET: Duration = Duration::from_secs(8);
const COMMAND_LIMIT: Duration = Duration::from_secs(4);
const PRIMING: Duration = Duration::from_millis(250);

static STUCK: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
const TOP_PROCESSES: usize = 12;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineUsage {
    pub sampled_at: i64,
    pub hostname: Option<String>,
    pub cpu_percent: f64,
    pub cpu_cores: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_brand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_core_cpu: Option<Vec<f64>>,
    pub load_avg: Option<[f64; 3]>,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub mem_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_cached_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_available_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_used_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_used_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_read_bytes_per_sec: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_write_bytes_per_sec: Option<f64>,
    pub processes: Vec<ProcessUsage>,
    #[serde(default)]
    pub gpus: Vec<GpuUsage>,
    #[serde(default)]
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProcessUsage {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f64,
    pub mem_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GpuUsage {
    pub index: u32,
    pub name: String,
    #[schemars(schema_with = "nullable::<String>")]
    pub uuid: Option<String>,
    pub shared_memory: bool,
    #[schemars(schema_with = "nullable::<f64>")]
    pub utilization: Option<f64>,
    #[schemars(schema_with = "nullable::<u64>")]
    pub memory_used_bytes: Option<u64>,
    #[schemars(schema_with = "nullable::<u64>")]
    pub memory_total_bytes: Option<u64>,
    #[schemars(schema_with = "nullable::<f64>")]
    pub temperature_c: Option<f64>,
    #[schemars(schema_with = "nullable::<f64>")]
    pub power_watts: Option<f64>,
    #[schemars(schema_with = "nullable::<f64>")]
    pub power_limit_watts: Option<f64>,
    #[schemars(schema_with = "nullable::<Vec<GpuProcess>>")]
    pub processes: Option<Vec<GpuProcess>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GpuProcess {
    #[schemars(schema_with = "nullable::<u32>")]
    pub pid: Option<u32>,
    #[schemars(schema_with = "nullable::<String>")]
    pub user: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub command: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub run_id: Option<String>,
    #[schemars(schema_with = "nullable::<u64>")]
    pub memory_bytes: Option<u64>,
}

fn nullable<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<Option<T>>()
}

impl MachineUsage {
    fn gap(&mut self, what: &str, program: &str, failure: &Failure) {
        let sentence = format!("Couldn't read {what}: {}.", failure.describe(program));
        if !self.gaps.contains(&sentence) {
            self.gaps.push(sentence);
        }
    }
}

#[derive(Clone)]
struct Ticks {
    total: (u64, u64),
    cores: Vec<(u64, u64)>,
}

pub struct Sampler {
    command: fn(&str) -> Command,
    ticks: Option<Ticks>,
    #[cfg(target_os = "macos")]
    disk: Option<(Instant, u64, u64)>,
}

impl Sampler {
    pub const fn new(command: fn(&str) -> Command) -> Self {
        Self {
            command,
            ticks: None,
            #[cfg(target_os = "macos")]
            disk: None,
        }
    }

    pub fn sample(&mut self) -> MachineUsage {
        let run = Run {
            command: self.command,
            until: Instant::now() + SAMPLE_BUDGET,
        };
        let mut usage = MachineUsage {
            cpu_cores: std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
            ..MachineUsage::default()
        };

        if self.ticks.is_none() {
            self.ticks = platform::ticks();
            std::thread::sleep(PRIMING);
        }
        let current = platform::ticks();
        match (self.ticks.take(), &current) {
            (Some(before), Some(now)) => {
                usage.cpu_percent = busy_percent(before.total, now.total);
                usage.per_core_cpu =
                    (!now.cores.is_empty() && now.cores.len() == before.cores.len()).then(|| {
                        now.cores
                            .iter()
                            .zip(&before.cores)
                            .map(|(&now, &before)| busy_percent(before, now))
                            .collect()
                    });
            }
            (_, None) => usage
                .gaps
                .push("Couldn't read this machine's CPU use.".into()),
            (None, Some(_)) => {}
        }
        self.ticks = current;

        #[cfg(target_os = "macos")]
        platform::fill(&run, &mut usage, &mut self.disk);
        #[cfg(not(target_os = "macos"))]
        platform::fill(&run, &mut usage);

        usage.mem_used_bytes = usage.mem_used_bytes.min(usage.mem_total_bytes);
        usage.mem_percent = percent(usage.mem_used_bytes, usage.mem_total_bytes);
        usage.sampled_at = now_ms();
        usage
    }
}

pub use probe::{parse as parse_probe, PROBE};

pub fn nvidia_gpus(command: fn(&str) -> Command) -> Result<Vec<GpuUsage>, String> {
    let run = Run {
        command,
        until: Instant::now() + COMMAND_LIMIT,
    };
    match nvidia::gpus(&run) {
        Ok(gpus) => Ok(gpus),
        Err(Failure::Missing) => Ok(Vec::new()),
        Err(failure) => Err(failure.describe(nvidia::PROGRAM)),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        return 0.0;
    }
    tenth((part as f64 / whole as f64 * 100.0).clamp(0.0, 100.0))
}

fn busy_percent((busy_before, total_before): (u64, u64), (busy, total): (u64, u64)) -> f64 {
    percent(
        busy.saturating_sub(busy_before),
        total.saturating_sub(total_before),
    )
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

enum Failure {
    Missing,
    OutOfTime,
    TimedOut(Duration),
    Stuck,
    Failed(Option<String>),
    Io(std::io::Error),
}

impl Failure {
    fn describe(&self, program: &str) -> String {
        match self {
            Failure::Missing => format!("{program} isn't installed"),
            Failure::OutOfTime => format!("the sample ran out of time before {program} could run"),
            Failure::TimedOut(limit) => {
                format!(
                    "{program} didn't answer within {} seconds",
                    limit.as_secs().max(1)
                )
            }
            Failure::Stuck => format!("{program} from an earlier sample is still stuck"),
            Failure::Failed(Some(line)) => {
                format!("{program} failed ({})", line.trim_end_matches('.'))
            }
            Failure::Failed(None) => format!("{program} failed without saying why"),
            Failure::Io(error) => format!("couldn't run {program} ({error})"),
        }
    }
}

struct Run {
    command: fn(&str) -> Command,
    until: Instant,
}

impl Run {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, Failure> {
        let (success, stdout, stderr) = self.output(program, args)?;
        if success {
            Ok(stdout)
        } else {
            Err(Failure::Failed(
                first_line(&stderr).or_else(|| first_line(&stdout)),
            ))
        }
    }

    fn output(&self, program: &str, args: &[&str]) -> Result<(bool, String, String), Failure> {
        let limit = self
            .until
            .saturating_duration_since(Instant::now())
            .min(COMMAND_LIMIT);
        if limit.is_zero() {
            return Err(Failure::OutOfTime);
        }

        let stuck = STUCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(program);
        if stuck {
            return Err(Failure::Stuck);
        }

        let mut command = (self.command)(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(::windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Failure::Missing,
            _ => Failure::Io(error),
        })?;

        let (sender, received) = mpsc::channel();
        for (stream, pipe) in [
            (
                0,
                child
                    .stdout
                    .take()
                    .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
            ),
            (
                1,
                child
                    .stderr
                    .take()
                    .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
            ),
        ] {
            let sender = sender.clone();
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut pipe) = pipe {
                    if let Err(error) = pipe.read_to_end(&mut bytes) {
                        bytes = error.to_string().into_bytes();
                    }
                }
                let _ = sender.send((stream, bytes));
            });
        }
        drop(sender);

        let deadline = Instant::now() + limit;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let program = program.to_owned();
                    STUCK
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(program.clone());
                    std::thread::spawn(move || {
                        let _ = child.wait();
                        STUCK
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&program);
                    });
                    return Err(Failure::TimedOut(limit));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => return Err(Failure::Io(error)),
            }
        };

        let mut output = [Vec::new(), Vec::new()];
        for _ in 0..2 {
            let left = deadline.saturating_duration_since(Instant::now());
            match received.recv_timeout(left.max(Duration::from_millis(100))) {
                Ok((stream, bytes)) => output[stream] = bytes,
                Err(_) => return Err(Failure::TimedOut(limit)),
            }
        }
        let [stdout, stderr] = output.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        Ok((status.success(), stdout, stderr))
    }
}

fn process_basename(raw: &str) -> String {
    let trimmed = raw.trim();
    let tail = trimmed.rsplit('/').next().unwrap_or(trimmed).trim();
    if tail.is_empty() {
        trimmed.to_string()
    } else {
        tail.to_string()
    }
}

fn parse_ps_output(output: &str, top_n: usize) -> Vec<ProcessUsage> {
    let mut procs = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(cpu), Some(rss)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let cpu = cpu.parse::<f64>().unwrap_or(0.0).max(0.0);
        let rss_kb = rss.parse::<u64>().unwrap_or(0);
        let name = process_basename(&parts.collect::<Vec<_>>().join(" "));
        if name.is_empty() {
            continue;
        }
        procs.push(ProcessUsage {
            pid,
            name,
            cpu_percent: tenth(cpu),
            mem_bytes: rss_kb.saturating_mul(1024),
        });
    }
    procs.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then_with(|| b.mem_bytes.cmp(&a.mem_bytes))
    });
    procs.truncate(top_n);
    procs
}

fn parse_df_root(output: &str) -> Option<(u64, u64)> {
    let line = output.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    let total_bytes = cols[1].parse::<u64>().ok()?.saturating_mul(1024);
    let avail_bytes = cols[3].parse::<u64>().ok()?.saturating_mul(1024);
    Some((total_bytes.saturating_sub(avail_bytes), total_bytes))
}

#[cfg(unix)]
fn fill_unix(run: &Run, usage: &mut MachineUsage, ps_args: &str) {
    match run.run("df", &["-k", "/"]) {
        Ok(out) => {
            if let Some((used, total)) = parse_df_root(&out) {
                usage.disk_used_bytes = Some(used);
                usage.disk_total_bytes = Some(total);
            }
        }
        Err(failure) => usage.gap("disk space", "df", &failure),
    }
    match run.run("ps", &[ps_args, "pid=,pcpu=,rss=,comm="]) {
        Ok(out) => usage.processes = parse_ps_output(&out, TOP_PROCESSES),
        Err(failure) => usage.gap("the busiest processes", "ps", &failure),
    }
}
