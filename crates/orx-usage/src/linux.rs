use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::os::unix::fs::MetadataExt;

use crate::{first_line, GpuProcess, MachineUsage, Run, Ticks};

const COMMAND_CHARS: usize = 160;

pub(crate) fn ticks() -> Option<Ticks> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
    let mut total = None;
    let mut cores = Vec::new();
    for line in stat.lines() {
        let mut parts = line.split_whitespace();
        let Some(label) = parts.next() else {
            continue;
        };
        let Some(index) = label.strip_prefix("cpu") else {
            continue;
        };
        let values: Vec<u64> = parts.filter_map(|v| v.parse::<u64>().ok()).collect();
        if values.len() < 4 {
            continue;
        }
        let idle = values[3].saturating_add(values.get(4).copied().unwrap_or(0));
        let all: u64 = values.iter().copied().sum();
        let ticks = (all.saturating_sub(idle), all);
        if index.is_empty() {
            total = Some(ticks);
        } else if index.chars().all(|c| c.is_ascii_digit()) {
            cores.push(ticks);
        }
    }
    Some(Ticks {
        total: total?,
        cores,
    })
}

pub(crate) fn fill(run: &Run, usage: &mut MachineUsage) {
    usage.hostname = fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .and_then(|name| first_line(&name));

    usage.cpu_brand = fs::read_to_string("/proc/cpuinfo").ok().and_then(|s| {
        s.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            (k.trim() == "model name").then(|| v.trim().to_string())
        })
    });

    match fs::read_to_string("/proc/meminfo") {
        Ok(meminfo) => {
            let mut available = None;
            let mut swap_free = None;
            for line in meminfo.lines() {
                let Some((key, rest)) = line.split_once(':') else {
                    continue;
                };
                let Some(bytes) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .map(|kb| kb.saturating_mul(1024))
                else {
                    continue;
                };
                match key.trim() {
                    "MemTotal" => usage.mem_total_bytes = bytes,
                    "MemAvailable" => available = Some(bytes),
                    "Cached" => usage.mem_cached_bytes = Some(bytes),
                    "SwapTotal" => usage.swap_total_bytes = Some(bytes),
                    "SwapFree" => swap_free = Some(bytes),
                    _ => {}
                }
            }
            usage.mem_available_bytes = available;
            usage.mem_used_bytes = usage.mem_total_bytes.saturating_sub(available.unwrap_or(0));
            usage.swap_used_bytes = usage
                .swap_total_bytes
                .zip(swap_free)
                .map(|(total, free)| total.saturating_sub(free));
        }
        Err(error) => usage.gaps.push(format!(
            "Couldn't read memory use from /proc/meminfo ({error})."
        )),
    }

    usage.load_avg = fs::read_to_string("/proc/loadavg").ok().and_then(|s| {
        let nums: Vec<f64> = s
            .split_whitespace()
            .take(3)
            .filter_map(|v| v.parse::<f64>().ok())
            .collect();
        (nums.len() == 3).then(|| [nums[0], nums[1], nums[2]])
    });

    crate::fill_unix(run, usage, "-eo");
    crate::nvidia::fill(run, usage);
}

pub(crate) fn describe(run: &Run, mut processes: Vec<GpuProcess>) -> Vec<GpuProcess> {
    let mut uids = HashMap::new();
    for process in &mut processes {
        let Some(pid) = process.pid else {
            continue;
        };
        let dir = format!("/proc/{pid}");
        if let Ok(meta) = fs::metadata(&dir) {
            uids.insert(pid, meta.uid());
        }
        if let Ok(cmdline) = fs::read(format!("{dir}/cmdline")) {
            let line = String::from_utf8_lossy(&cmdline);
            let mut args = line.split('\0').filter(|arg| !arg.is_empty());
            if let Some(program) = args.next() {
                let program = crate::process_basename(program);
                let command = std::iter::once(program.as_str())
                    .chain(args)
                    .collect::<Vec<_>>()
                    .join(" ");
                process.command = Some(truncate(&command));
            }
        }
        if let Ok(environ) = fs::read(format!("{dir}/environ")) {
            process.run_id = environ
                .split(|&byte| byte == 0)
                .find_map(|entry| entry.strip_prefix(b"ORX_RUN_ID="))
                .map(|id| String::from_utf8_lossy(id).into_owned())
                .filter(|id| !id.is_empty());
        }
    }

    let distinct: BTreeSet<String> = uids.values().map(u32::to_string).collect();
    if distinct.is_empty() {
        return processes;
    }
    let keys: Vec<&str> = std::iter::once("passwd")
        .chain(distinct.iter().map(String::as_str))
        .collect();
    let names: HashMap<u32, String> = match run.output("getent", &keys) {
        Ok((_, out, _)) => out
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split(':').collect();
                Some((fields.get(2)?.parse().ok()?, (*fields.first()?).to_owned()))
            })
            .collect(),
        Err(_) => HashMap::new(),
    };
    for process in &mut processes {
        process.user = process
            .pid
            .and_then(|pid| uids.get(&pid))
            .and_then(|uid| names.get(uid))
            .cloned();
    }
    processes
}

fn truncate(command: &str) -> String {
    match command.char_indices().nth(COMMAND_CHARS) {
        Some((at, _)) => format!("{}…", &command[..at]),
        None => command.to_owned(),
    }
}
