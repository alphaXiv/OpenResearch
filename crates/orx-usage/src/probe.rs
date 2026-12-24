use std::collections::HashMap;

use crate::{
    first_line, nvidia, parse_df_root, parse_ps_output, percent, tenth, MachineUsage, TOP_PROCESSES,
};

pub const PROBE: &str = r#"f() { [ -r "$2" ] && { echo "@@$1"; cat "$2"; }; }
t() {
  f "$1.uptime" /proc/uptime
  f "$1.cpu.stat" /sys/fs/cgroup/cpu.stat
  f "$1.cpuacct" /sys/fs/cgroup/cpuacct/cpuacct.usage || f "$1.cpuacct" /sys/fs/cgroup/cpu,cpuacct/cpuacct.usage
  f "$1.stat" /proc/stat
}
t a
sleep 1
t b
f cpu.max /sys/fs/cgroup/cpu.max
f cfs.quota /sys/fs/cgroup/cpu/cpu.cfs_quota_us || f cfs.quota /sys/fs/cgroup/cpu,cpuacct/cpu.cfs_quota_us
f cfs.period /sys/fs/cgroup/cpu/cpu.cfs_period_us || f cfs.period /sys/fs/cgroup/cpu,cpuacct/cpu.cfs_period_us
f memory.current /sys/fs/cgroup/memory.current
f memory.max /sys/fs/cgroup/memory.max
f memory.stat /sys/fs/cgroup/memory.stat || f memory.stat /sys/fs/cgroup/memory/memory.stat
f memory.usage /sys/fs/cgroup/memory/memory.usage_in_bytes
f memory.limit /sys/fs/cgroup/memory/memory.limit_in_bytes
f meminfo /proc/meminfo
echo @@nproc; nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null
echo @@df; df -k / 2>/dev/null
echo @@ps; ps -N -p $$ --ppid $$ -o pid=,pcpu=,rss=,comm= 2>/dev/null
g=$(nvidia-smi --query-gpu=index,uuid,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,power.limit --format=csv,noheader,nounits 2>&1)
c=$?
echo @@gpus; echo "$g"
echo @@gpus.exit; echo "$c"
"#;

const MISSING: &str = "127";

pub fn parse(out: &str) -> MachineUsage {
    let sections = sections(out);
    let get = |tag: &str| sections.get(tag).map(String::as_str);
    let number = |tag: &str| get(tag).and_then(|text| text.trim().parse::<f64>().ok());
    let mut usage = MachineUsage {
        sampled_at: crate::now_ms(),
        ..MachineUsage::default()
    };

    usage.cpu_limit = cpu_share(&get);
    let cores = usage.cpu_limit.or_else(|| number("nproc"));
    usage.cpu_cores = cores.map_or(1, |cores| cores.ceil().max(1.0) as usize);
    match busy(&get, cores) {
        Some(busy) => usage.cpu_percent = busy,
        None => usage
            .gaps
            .push("Couldn't read this sandbox's CPU use.".into()),
    }

    let meminfo = get("meminfo").map(keyed).unwrap_or_default();
    let host_total = meminfo.get("MemTotal").copied();
    let inactive = get("memory.stat").map(keyed).unwrap_or_default();
    let inactive = inactive
        .get("inactive_file")
        .or_else(|| inactive.get("total_inactive_file"))
        .copied()
        .unwrap_or(0);
    let limit = |tag: &str| {
        number(tag)
            .map(|bytes| bytes as u64)
            .filter(|bytes| host_total.is_none_or(|total| *bytes < total))
    };
    let cgroup = number("memory.current")
        .map(|used| (used as u64, limit("memory.max")))
        .or_else(|| number("memory.usage").map(|used| (used as u64, limit("memory.limit"))));
    match (cgroup, host_total) {
        (Some((used, limit)), _) if limit.or(host_total).is_some() => {
            usage.mem_used_bytes = used.saturating_sub(inactive);
            usage.mem_total_bytes = limit.or(host_total).unwrap_or(0);
        }
        (_, Some(total)) => {
            usage.mem_total_bytes = total;
            usage.mem_used_bytes =
                total.saturating_sub(meminfo.get("MemAvailable").copied().unwrap_or(total));
        }
        _ => usage
            .gaps
            .push("Couldn't read this sandbox's memory use.".into()),
    }
    usage.mem_used_bytes = usage.mem_used_bytes.min(usage.mem_total_bytes);
    usage.mem_percent = percent(usage.mem_used_bytes, usage.mem_total_bytes);

    if let Some((used, total)) = get("df").and_then(parse_df_root) {
        usage.disk_used_bytes = Some(used);
        usage.disk_total_bytes = Some(total);
    }
    usage.processes = get("ps").map_or_else(Vec::new, |ps| parse_ps_output(ps, TOP_PROCESSES));

    let gpus = get("gpus").unwrap_or_default();
    match get("gpus.exit").map(str::trim) {
        Some("0") => usage.gpus = nvidia::parse_gpus(gpus),
        Some(MISSING) | None => {}
        Some(_) => usage.gaps.push(format!(
            "Couldn't read the NVIDIA GPUs: nvidia-smi failed ({}).",
            first_line(gpus).unwrap_or_else(|| "without saying why".into())
        )),
    }
    usage
}

fn sections(out: &str) -> HashMap<String, String> {
    let mut sections: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    for line in out.lines() {
        if let Some(tag) = line.strip_prefix("@@") {
            current = Some(tag.trim().to_owned());
            sections.entry(tag.trim().to_owned()).or_default();
        } else if let Some(tag) = &current {
            let text = sections.entry(tag.clone()).or_default();
            text.push_str(line);
            text.push('\n');
        }
    }
    sections
}

fn keyed(text: &str) -> HashMap<String, u64> {
    text.lines()
        .filter_map(|line| {
            let (key, rest) = line.split_once(':').or_else(|| line.split_once(' '))?;
            let mut parts = rest.split_whitespace();
            let value = parts.next()?.parse::<u64>().ok()?;
            let bytes = match parts.next() {
                Some("kB") => value.saturating_mul(1024),
                _ => value,
            };
            Some((key.trim().to_owned(), bytes))
        })
        .collect()
}

fn cpu_share<'a>(get: &impl Fn(&str) -> Option<&'a str>) -> Option<f64> {
    let ratio = |quota: f64, period: f64| (quota > 0.0 && period > 0.0).then(|| quota / period);
    if let Some(max) = get("cpu.max") {
        let mut parts = max.split_whitespace();
        let quota = parts.next()?.parse::<f64>().ok();
        let period = parts.next().and_then(|p| p.parse::<f64>().ok());
        return quota
            .zip(period)
            .and_then(|(quota, period)| ratio(quota, period));
    }
    let quota = get("cfs.quota")?.trim().parse::<f64>().ok()?;
    let period = get("cfs.period")?.trim().parse::<f64>().ok()?;
    ratio(quota, period)
}

fn busy<'a>(get: &impl Fn(&str) -> Option<&'a str>, cores: Option<f64>) -> Option<f64> {
    let uptime = |round: &str| {
        get(&format!("{round}.uptime"))?
            .split_whitespace()
            .next()?
            .parse::<f64>()
            .ok()
    };
    let cgroup_seconds = |round: &str| {
        let usec = get(&format!("{round}.cpu.stat")).and_then(|stat| {
            stat.lines()
                .find_map(|line| line.strip_prefix("usage_usec ")?.trim().parse::<f64>().ok())
        });
        usec.map(|usec| usec / 1e6).or_else(|| {
            let nanos = get(&format!("{round}.cpuacct"))?
                .trim()
                .parse::<f64>()
                .ok()?;
            Some(nanos / 1e9)
        })
    };

    if let (Some(before), Some(after), Some(start), Some(end), Some(cores)) = (
        cgroup_seconds("a"),
        cgroup_seconds("b"),
        uptime("a"),
        uptime("b"),
        cores,
    ) {
        let wall = end - start;
        if wall > 0.0 && cores > 0.0 {
            return Some(tenth(
                ((after - before) / wall / cores * 100.0).clamp(0.0, 100.0),
            ));
        }
    }

    let ticks = |round: &str| {
        let line = get(&format!("{round}.stat"))?.lines().next()?.to_owned();
        let values: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|v| v.parse().ok())
            .collect();
        let idle = values.get(3)? + values.get(4).copied().unwrap_or(0);
        let all: u64 = values.iter().sum();
        Some((all.saturating_sub(idle), all))
    };
    let (busy_before, all_before) = ticks("a")?;
    let (busy_after, all_after) = ticks("b")?;
    Some(percent(
        busy_after.saturating_sub(busy_before),
        all_after.saturating_sub(all_before),
    ))
}
