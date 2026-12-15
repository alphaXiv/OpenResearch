use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use axum::http::Method;
use schemars::JsonSchema;
use serde::Serialize;

use super::command::{Command, Cx};
use super::{blocking_api, ApiError};
use system::error::Result;
use system::now_ms;

const CACHE_TTL: Duration = Duration::from_secs(2);
#[cfg(any(target_os = "macos", target_os = "linux"))]
const TOP_PROCESSES: usize = 12;

#[cfg(any(target_os = "macos", target_os = "linux"))]
type CoreTicks = Vec<(u64, u64)>;

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProcessSample {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f64,
    pub mem_bytes: u64,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct SystemMetrics {
    pub cpu_percent: f64,
    pub cpu_cores: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_brand: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_core_cpu: Option<Vec<f64>>,
    pub load_avg: Option<[f64; 3]>,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub mem_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_cached_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_available_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_used_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_used_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_read_bytes_per_sec: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_write_bytes_per_sec: Option<f64>,
    pub processes: Vec<ProcessSample>,
    pub sampled_at: i64,
}

fn cache() -> &'static Mutex<Option<(Instant, SystemMetrics)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, SystemMetrics)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub(super) struct GetSystemMetrics;

impl Command for GetSystemMetrics {
    const NAME: &'static str = "system.metrics";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/system/metrics";
    type Path = ();
    type Input = ();
    type Output = SystemMetrics;
    type Error = ApiError;
    type Cx = super::command::Cx;

    async fn handle(_: Cx, (): (), (): ()) -> std::result::Result<SystemMetrics, ApiError> {
        blocking_api(|| {
            let now = Instant::now();
            {
                let guard = cache().lock().unwrap_or_else(PoisonError::into_inner);
                if let Some((at, metrics)) = guard.as_ref() {
                    if now.duration_since(*at) < CACHE_TTL {
                        return Ok(metrics.clone());
                    }
                }
            }
            let metrics = sample_system_metrics()?;
            {
                let mut guard = cache().lock().unwrap_or_else(PoisonError::into_inner);
                *guard = Some((Instant::now(), metrics.clone()));
            }
            Ok(metrics)
        })
        .await
    }
}

pub(super) fn sample_system_metrics() -> Result<SystemMetrics> {
    #[cfg(target_os = "macos")]
    {
        sample_macos()
    }
    #[cfg(target_os = "linux")]
    {
        sample_linux()
    }
    #[cfg(target_os = "windows")]
    {
        sample_windows()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Ok(SystemMetrics {
            cpu_percent: 0.0,
            cpu_cores: std::thread::available_parallelism()
                .map(std::num::NonZero::get)
                .unwrap_or(1),
            cpu_brand: None,
            per_core_cpu: None,
            load_avg: None,
            mem_used_bytes: 0,
            mem_total_bytes: 0,
            mem_percent: 0.0,
            mem_cached_bytes: None,
            mem_available_bytes: None,
            swap_used_bytes: None,
            swap_total_bytes: None,
            disk_used_bytes: None,
            disk_total_bytes: None,
            disk_read_bytes_per_sec: None,
            disk_write_bytes_per_sec: None,
            processes: Vec::new(),
            sampled_at: now_ms(),
        })
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn process_basename(raw: &str) -> String {
    let trimmed = raw.trim();
    let tail = trimmed.rsplit('/').next().unwrap_or(trimmed).trim();
    if tail.is_empty() {
        trimmed.to_string()
    } else {
        tail.to_string()
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn parse_ps_output(output: &str, top_n: usize) -> (f64, Vec<ProcessSample>) {
    let mut total_cpu = 0.0f64;
    let mut procs = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(pid_s), Some(cpu_s), Some(rss_s)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(pid) = pid_s.parse::<u32>() else {
            continue;
        };
        let cpu = cpu_s.parse::<f64>().unwrap_or(0.0).max(0.0);
        let rss_kb = rss_s.parse::<u64>().unwrap_or(0);
        let rest: String = parts.collect::<Vec<_>>().join(" ");
        let name = process_basename(&rest);
        if name.is_empty() {
            continue;
        }
        total_cpu += cpu;
        procs.push(ProcessSample {
            pid,
            name,
            cpu_percent: (cpu * 10.0).round() / 10.0,
            mem_bytes: rss_kb.saturating_mul(1024),
        });
    }
    procs.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then_with(|| b.mem_bytes.cmp(&a.mem_bytes))
    });
    procs.truncate(top_n);
    (total_cpu, procs)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn parse_df_root(output: &str) -> Option<(u64, u64)> {
    let line = output.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    let total_kb = cols[1].parse::<u64>().ok()?;
    let avail_kb = cols[3].parse::<u64>().ok()?;
    let total_bytes = total_kb.saturating_mul(1024);
    let avail_bytes = avail_kb.saturating_mul(1024);
    let used_bytes = total_bytes.saturating_sub(avail_bytes);
    Some((used_bytes, total_bytes))
}

#[cfg(target_os = "macos")]
fn parse_loadavg(raw: &str) -> Option<[f64; 3]> {
    let cleaned = raw.trim().trim_matches(|c| c == '{' || c == '}');
    let nums: Vec<f64> = cleaned
        .split_whitespace()
        .filter_map(|part| part.parse::<f64>().ok())
        .take(3)
        .collect();
    if nums.len() == 3 {
        Some([nums[0], nums[1], nums[2]])
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VmStatSummary {
    used_bytes: u64,
    available_bytes: u64,
    cached_bytes: u64,
}

#[cfg(target_os = "macos")]
fn parse_vm_stat(raw: &str, total_bytes: u64) -> Option<VmStatSummary> {
    let mut page_size: u64 = 16_384;
    let mut free: u64 = 0;
    let mut active: u64 = 0;
    let mut inactive: u64 = 0;
    let mut speculative: u64 = 0;
    let mut wired: u64 = 0;
    let mut purgeable: u64 = 0;
    let mut file_backed: u64 = 0;
    let mut compressor: u64 = 0;
    let mut saw_any = false;
    for line in raw.lines() {
        if let Some(rest) = line.split("page size of ").nth(1) {
            if let Some(num) = rest.split_whitespace().next() {
                if let Ok(parsed) = num.parse::<u64>() {
                    page_size = parsed;
                }
            }
            continue;
        }
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let count = value
            .trim()
            .trim_end_matches('.')
            .parse::<u64>()
            .unwrap_or(0);
        match label.trim() {
            "Pages free" => {
                free = count;
                saw_any = true;
            }
            "Pages active" => {
                active = count;
                saw_any = true;
            }
            "Pages inactive" => {
                inactive = count;
                saw_any = true;
            }
            "Pages speculative" => {
                speculative = count;
                saw_any = true;
            }
            "Pages wired down" => {
                wired = count;
                saw_any = true;
            }
            "Pages purgeable" => {
                purgeable = count;
                saw_any = true;
            }
            "File-backed pages" => {
                file_backed = count;
                saw_any = true;
            }
            "Pages occupied by compressor" => {
                compressor = count;
                saw_any = true;
            }
            _ => {}
        }
    }
    if !saw_any {
        return None;
    }
    let available_bytes = free
        .saturating_add(inactive)
        .saturating_add(speculative)
        .saturating_add(purgeable)
        .saturating_mul(page_size)
        .min(total_bytes);
    let cached_bytes = file_backed.saturating_mul(page_size).min(total_bytes);
    let used_bytes = if total_bytes > 0 && available_bytes > 0 {
        total_bytes.saturating_sub(available_bytes)
    } else {
        active
            .saturating_add(wired)
            .saturating_add(compressor)
            .saturating_mul(page_size)
            .min(total_bytes.max(1))
    };
    Some(VmStatSummary {
        used_bytes,
        available_bytes,
        cached_bytes,
    })
}

#[cfg(target_os = "macos")]
fn parse_swapusage(raw: &str) -> Option<(u64, u64)> {
    let parse_size = |token: &str| -> Option<u64> {
        let t = token.trim();
        let (num_str, mult) = if let Some(s) = t.strip_suffix('G') {
            (s, 1024.0 * 1024.0 * 1024.0)
        } else if let Some(s) = t.strip_suffix('M') {
            (s, 1024.0 * 1024.0)
        } else if let Some(s) = t.strip_suffix('K') {
            (s, 1024.0)
        } else {
            (t, 1.0)
        };
        let v = num_str.parse::<f64>().ok()?;
        Some((v * mult).round() as u64)
    };
    let mut total = None;
    let mut used = None;
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    for win in tokens.windows(3) {
        if win[1] == "=" {
            match win[0] {
                "total" => total = parse_size(win[2]),
                "used" => used = parse_size(win[2]),
                _ => {}
            }
        }
    }
    Some((used?, total?))
}

#[cfg(target_os = "macos")]
fn parse_ioreg_disk_bytes(raw: &str) -> Option<(u64, u64)> {
    let mut read_sum = 0u64;
    let mut write_sum = 0u64;
    let mut found = false;
    let extract = |s: &str, needle: &str| -> u64 {
        let mut total = 0u64;
        let mut rest = s;
        while let Some(idx) = rest.find(needle) {
            rest = &rest[idx + needle.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(v) = digits.parse::<u64>() {
                total = total.saturating_add(v);
            }
        }
        total
    };
    if raw.contains("\"Bytes (Read)\"=") || raw.contains("\"Bytes (Write)\"=") {
        found = true;
        read_sum = extract(raw, "\"Bytes (Read)\"=");
        write_sum = extract(raw, "\"Bytes (Write)\"=");
    }
    found.then_some((read_sum, write_sum))
}

#[cfg(target_os = "macos")]
mod macos_mach {
    use libc::{c_int, c_uint};

    pub const PROCESSOR_CPU_LOAD_INFO: c_int = 2;
    pub const CPU_STATE_MAX: usize = 4;
    pub const CPU_STATE_USER: usize = 0;
    pub const CPU_STATE_SYSTEM: usize = 1;
    pub const CPU_STATE_IDLE: usize = 2;
    pub const CPU_STATE_NICE: usize = 3;

    extern "C" {
        static mach_task_self_: c_uint;
        fn mach_host_self() -> c_uint;
        fn host_processor_info(
            host: c_uint,
            flavor: c_int,
            out_processor_count: *mut c_uint,
            out_processor_info: *mut *mut c_int,
            out_processor_info_cnt: *mut c_uint,
        ) -> c_int;
        fn vm_deallocate(target_task: c_uint, address: usize, size: usize) -> c_int;
    }

    pub fn read_per_core_ticks() -> Option<Vec<(u64, u64)>> {
        static HOST_PORT: std::sync::OnceLock<c_uint> = std::sync::OnceLock::new();
        // SAFETY: mach_host_self takes no arguments and has no preconditions.
        let host = *HOST_PORT.get_or_init(|| unsafe { mach_host_self() });
        let mut num_cpus: c_uint = 0;
        let mut info_ptr: *mut c_int = std::ptr::null_mut();
        let mut info_cnt: c_uint = 0;
        // SAFETY: Mach allocates `info_ptr` of `info_cnt` c_ints; we free it with `vm_deallocate`.
        let kr = unsafe {
            host_processor_info(
                host,
                PROCESSOR_CPU_LOAD_INFO,
                &mut num_cpus,
                &mut info_ptr,
                &mut info_cnt,
            )
        };
        if kr != 0 || info_ptr.is_null() || num_cpus == 0 {
            return None;
        }
        let count = num_cpus as usize;
        let mut out = Vec::with_capacity(count);
        // SAFETY: Mach guarantees `info_cnt >= num_cpus * CPU_STATE_MAX`.
        unsafe {
            let slice = std::slice::from_raw_parts(info_ptr, info_cnt as usize);
            for cpu in 0..count {
                let base = cpu * CPU_STATE_MAX;
                if base + CPU_STATE_MAX > slice.len() {
                    break;
                }
                let user = slice[base + CPU_STATE_USER] as u32 as u64;
                let sys = slice[base + CPU_STATE_SYSTEM] as u32 as u64;
                let idle = slice[base + CPU_STATE_IDLE] as u32 as u64;
                let nice = slice[base + CPU_STATE_NICE] as u32 as u64;
                let busy = user.saturating_add(sys).saturating_add(nice);
                let total = busy.saturating_add(idle);
                out.push((busy, total));
            }
            let byte_len = (info_cnt as usize).saturating_mul(std::mem::size_of::<c_int>());
            let _ = vm_deallocate(mach_task_self_, info_ptr as usize, byte_len);
        }
        Some(out)
    }
}

#[cfg(target_os = "macos")]
fn sample_macos() -> Result<SystemMetrics> {
    static STATIC_HW: OnceLock<(usize, u64, Option<String>)> = OnceLock::new();
    static PREV_CORES: OnceLock<Mutex<Option<CoreTicks>>> = OnceLock::new();
    static PREV_DISK: OnceLock<Mutex<Option<(Instant, u64, u64)>>> = OnceLock::new();

    let (cpu_cores, mem_total_bytes, cpu_brand) = STATIC_HW
        .get_or_init(|| {
            let cores = system::process::command("sysctl")
                .args(["-n", "hw.ncpu"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| s.trim().parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or_else(|| {
                    std::thread::available_parallelism()
                        .map(std::num::NonZero::get)
                        .unwrap_or(1)
                });
            let total = system::process::command("sysctl")
                .args(["-n", "hw.memsize"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(0);
            let brand = system::process::command("sysctl")
                .args(["-n", "machdep.cpu.brand_string"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            (cores, total, brand)
        })
        .clone();

    let per_core_cpu = macos_mach::read_per_core_ticks().and_then(|cur| {
        let mut prev_guard = PREV_CORES
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let pcts = prev_guard.as_ref().and_then(|prev| {
            if prev.len() != cur.len() {
                return None;
            }
            let vals: Vec<f64> = cur
                .iter()
                .zip(prev.iter())
                .map(|(&(cb, ct), &(pb, pt))| {
                    let dt = ct.saturating_sub(pt);
                    let db = cb.saturating_sub(pb);
                    if dt > 0 {
                        (((db as f64 / dt as f64) * 100.0).clamp(0.0, 100.0) * 10.0).round() / 10.0
                    } else {
                        0.0
                    }
                })
                .collect();
            Some(vals)
        });
        *prev_guard = Some(cur);
        pcts
    });

    let load_avg = system::process::command("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_loadavg(&s));

    let vm = system::process::command("vm_stat")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_vm_stat(&s, mem_total_bytes));

    let mem_used_bytes = vm.map(|v| v.used_bytes).unwrap_or(0).min(mem_total_bytes);
    let mem_available_bytes = vm.map(|v| v.available_bytes);
    let mem_cached_bytes = vm.map(|v| v.cached_bytes);

    let swap = system::process::command("sysctl")
        .args(["-n", "vm.swapusage"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_swapusage(&s));
    let (swap_used_bytes, swap_total_bytes) = match swap {
        Some((u, t)) => (Some(u), Some(t)),
        None => (None, None),
    };

    let disk = system::process::command("df")
        .args(["-k", "/"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_df_root(&s));
    let (disk_used_bytes, disk_total_bytes) = match disk {
        Some((u, t)) => (Some(u), Some(t)),
        None => (None, None),
    };

    let (disk_read_bytes_per_sec, disk_write_bytes_per_sec) = system::process::command("ioreg")
        .args(["-rc", "IOBlockStorageDriver", "-k", "Statistics"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_ioreg_disk_bytes(&s))
        .map(|(r, w)| {
            let now = Instant::now();
            let mut guard = PREV_DISK
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let rates = guard.as_ref().and_then(|&(pt, pr, pw)| {
                let dt = now.duration_since(pt).as_secs_f64();
                if dt > 0.1 {
                    let dr = r.saturating_sub(pr) as f64 / dt;
                    let dw = w.saturating_sub(pw) as f64 / dt;
                    Some((Some(dr.round()), Some(dw.round())))
                } else {
                    None
                }
            });
            *guard = Some((now, r, w));
            rates.unwrap_or((Some(0.0), Some(0.0)))
        })
        .unwrap_or((None, None));

    let (total_cpu_sum, processes) = system::process::command("ps")
        .args(["-axo", "pid=,pcpu=,rss=,comm="])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| parse_ps_output(&s, TOP_PROCESSES))
        .unwrap_or_default();

    let cpu_percent = if let Some(cores) = per_core_cpu.as_ref().filter(|c| !c.is_empty()) {
        let avg = cores.iter().copied().sum::<f64>() / cores.len() as f64;
        (avg.clamp(0.0, 100.0) * 10.0).round() / 10.0
    } else {
        ((total_cpu_sum / cpu_cores.max(1) as f64).clamp(0.0, 100.0) * 10.0).round() / 10.0
    };
    let mem_percent = if mem_total_bytes > 0 {
        (((mem_used_bytes as f64 / mem_total_bytes as f64) * 100.0).clamp(0.0, 100.0) * 10.0)
            .round()
            / 10.0
    } else {
        0.0
    };

    Ok(SystemMetrics {
        cpu_percent,
        cpu_cores,
        cpu_brand,
        per_core_cpu,
        load_avg,
        mem_used_bytes,
        mem_total_bytes,
        mem_percent,
        mem_cached_bytes,
        mem_available_bytes,
        swap_used_bytes,
        swap_total_bytes,
        disk_used_bytes,
        disk_total_bytes,
        disk_read_bytes_per_sec,
        disk_write_bytes_per_sec,
        processes,
        sampled_at: now_ms(),
    })
}

#[cfg(target_os = "linux")]
fn sample_linux() -> Result<SystemMetrics> {
    use std::fs;

    static PREV_CPU: OnceLock<Mutex<Option<(u64, u64)>>> = OnceLock::new();
    static PREV_CORES: OnceLock<Mutex<Option<CoreTicks>>> = OnceLock::new();

    let cpu_cores = std::thread::available_parallelism()
        .map(std::num::NonZero::get)
        .unwrap_or(1);

    let cpu_brand = fs::read_to_string("/proc/cpuinfo").ok().and_then(|s| {
        s.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            (k.trim() == "model name").then(|| v.trim().to_string())
        })
    });

    let mut cpu_percent = 0.0f64;
    let mut per_core_cpu = None;
    if let Ok(stat) = fs::read_to_string("/proc/stat") {
        let mut core_ticks = Vec::new();
        for line in stat.lines() {
            let mut parts = line.split_whitespace();
            let Some(label) = parts.next() else {
                continue;
            };
            let vals: Vec<u64> = parts.filter_map(|v| v.parse::<u64>().ok()).collect();
            if vals.len() < 4 {
                continue;
            }
            let idle = vals[3].saturating_add(*vals.get(4).unwrap_or(&0));
            let total: u64 = vals.iter().copied().sum();
            let busy = total.saturating_sub(idle);
            if label == "cpu" {
                let mut prev = PREV_CPU
                    .get_or_init(|| Mutex::new(None))
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some((prev_busy, prev_total)) = *prev {
                    let dt = total.saturating_sub(prev_total);
                    let db = busy.saturating_sub(prev_busy);
                    if dt > 0 {
                        cpu_percent = (((db as f64 / dt as f64) * 100.0).clamp(0.0, 100.0) * 10.0)
                            .round()
                            / 10.0;
                    }
                }
                *prev = Some((busy, total));
            } else if label.starts_with("cpu") && label[3..].chars().all(|c| c.is_ascii_digit()) {
                core_ticks.push((busy, total));
            }
        }
        if !core_ticks.is_empty() {
            let mut prev = PREV_CORES
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(prev_cores) = prev.as_ref().filter(|p| p.len() == core_ticks.len()) {
                per_core_cpu = Some(
                    core_ticks
                        .iter()
                        .zip(prev_cores.iter())
                        .map(|(&(cb, ct), &(pb, pt))| {
                            let dt = ct.saturating_sub(pt);
                            let db = cb.saturating_sub(pb);
                            if dt > 0 {
                                (((db as f64 / dt as f64) * 100.0).clamp(0.0, 100.0) * 10.0).round()
                                    / 10.0
                            } else {
                                0.0
                            }
                        })
                        .collect(),
                );
            }
            *prev = Some(core_ticks);
        }
    }

    let mut mem_total_bytes = 0u64;
    let mut mem_avail_bytes = 0u64;
    let mut mem_cached_bytes = None;
    let mut swap_total_bytes = None;
    let mut swap_free_bytes = None;
    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            let Some((key, rest)) = line.split_once(':') else {
                continue;
            };
            let kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            match key.trim() {
                "MemTotal" => mem_total_bytes = kb.saturating_mul(1024),
                "MemAvailable" => mem_avail_bytes = kb.saturating_mul(1024),
                "Cached" => mem_cached_bytes = Some(kb.saturating_mul(1024)),
                "SwapTotal" => swap_total_bytes = Some(kb.saturating_mul(1024)),
                "SwapFree" => swap_free_bytes = Some(kb.saturating_mul(1024)),
                _ => {}
            }
        }
    }
    let mem_used_bytes = mem_total_bytes.saturating_sub(mem_avail_bytes);
    let swap_used_bytes = match (swap_total_bytes, swap_free_bytes) {
        (Some(t), Some(f)) => Some(t.saturating_sub(f)),
        _ => None,
    };
    let mem_percent = if mem_total_bytes > 0 {
        (((mem_used_bytes as f64 / mem_total_bytes as f64) * 100.0).clamp(0.0, 100.0) * 10.0)
            .round()
            / 10.0
    } else {
        0.0
    };

    let load_avg = fs::read_to_string("/proc/loadavg").ok().and_then(|s| {
        let nums: Vec<f64> = s
            .split_whitespace()
            .take(3)
            .filter_map(|v| v.parse::<f64>().ok())
            .collect();
        (nums.len() == 3).then(|| [nums[0], nums[1], nums[2]])
    });

    let disk = system::process::command("df")
        .args(["-k", "/"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_df_root(&s));
    let (disk_used_bytes, disk_total_bytes) = match disk {
        Some((u, t)) => (Some(u), Some(t)),
        None => (None, None),
    };

    let (total_cpu_sum, processes) = system::process::command("ps")
        .args(["-eo", "pid=,pcpu=,rss=,comm="])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| parse_ps_output(&s, TOP_PROCESSES))
        .unwrap_or_default();
    if cpu_percent == 0.0 && total_cpu_sum > 0.0 {
        cpu_percent =
            ((total_cpu_sum / cpu_cores.max(1) as f64).clamp(0.0, 100.0) * 10.0).round() / 10.0;
    }

    Ok(SystemMetrics {
        cpu_percent,
        cpu_cores,
        cpu_brand,
        per_core_cpu,
        load_avg,
        mem_used_bytes,
        mem_total_bytes,
        mem_percent,
        mem_cached_bytes,
        mem_available_bytes: Some(mem_avail_bytes),
        swap_used_bytes,
        swap_total_bytes,
        disk_used_bytes,
        disk_total_bytes,
        disk_read_bytes_per_sec: None,
        disk_write_bytes_per_sec: None,
        processes,
        sampled_at: now_ms(),
    })
}

#[cfg(target_os = "windows")]
fn sample_windows() -> Result<SystemMetrics> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    static PREV_TIMES: OnceLock<Mutex<Option<(u64, u64)>>> = OnceLock::new();

    let cpu_cores = std::thread::available_parallelism()
        .map(std::num::NonZero::get)
        .unwrap_or(1);

    let filetime_u64 =
        |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);

    let mut cpu_percent = 0.0f64;
    let (mut idle_ft, mut kernel_ft, mut user_ft) = (
        FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        },
        FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        },
        FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        },
    );
    // SAFETY: valid mutable pointers to stack-allocated FILETIME structs.
    if unsafe { GetSystemTimes(&mut idle_ft, &mut kernel_ft, &mut user_ft) } != 0 {
        let idle = filetime_u64(idle_ft);
        let total = filetime_u64(kernel_ft).saturating_add(filetime_u64(user_ft));
        let busy = total.saturating_sub(idle);
        let mut prev = PREV_TIMES
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((prev_busy, prev_total)) = *prev {
            let dt = total.saturating_sub(prev_total);
            let db = busy.saturating_sub(prev_busy);
            if dt > 0 {
                cpu_percent =
                    (((db as f64 / dt as f64) * 100.0).clamp(0.0, 100.0) * 10.0).round() / 10.0;
            }
        }
        *prev = Some((busy, total));
    }

    let mut mem_total_bytes = 0u64;
    let mut mem_used_bytes = 0u64;
    let mut mem_avail_bytes = None;
    // SAFETY: MEMORYSTATUSEX is plain data, so all-zero bytes are a valid value.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: properly sized MEMORYSTATUSEX struct.
    if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
        mem_total_bytes = status.ullTotalPhys;
        mem_used_bytes = status.ullTotalPhys.saturating_sub(status.ullAvailPhys);
        mem_avail_bytes = Some(status.ullAvailPhys);
    }
    let mem_percent = if mem_total_bytes > 0 {
        (((mem_used_bytes as f64 / mem_total_bytes as f64) * 100.0).clamp(0.0, 100.0) * 10.0)
            .round()
            / 10.0
    } else {
        0.0
    };

    Ok(SystemMetrics {
        cpu_percent,
        cpu_cores,
        cpu_brand: None,
        per_core_cpu: None,
        load_avg: None,
        mem_used_bytes,
        mem_total_bytes,
        mem_percent,
        mem_cached_bytes: None,
        mem_available_bytes: mem_avail_bytes,
        swap_used_bytes: None,
        swap_total_bytes: None,
        disk_used_bytes: None,
        disk_total_bytes: None,
        disk_read_bytes_per_sec: None,
        disk_write_bytes_per_sec: None,
        processes: Vec::new(),
        sampled_at: now_ms(),
    })
}
