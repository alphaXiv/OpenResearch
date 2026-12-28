use std::time::Instant;

use super::{first_line, tenth, GpuUsage, MachineUsage, Run, Ticks};

pub(crate) fn ticks() -> Option<Ticks> {
    let cores = mach::read_per_core_ticks()?;
    let total = cores
        .iter()
        .fold((0u64, 0u64), |(busy, total), &(core_busy, core_total)| {
            (
                busy.saturating_add(core_busy),
                total.saturating_add(core_total),
            )
        });
    Some(Ticks { total, cores })
}

pub(crate) fn fill(run: &Run, usage: &mut MachineUsage, disk: &mut Option<(Instant, u64, u64)>) {
    match run.run("hostname", &[]) {
        Ok(out) => usage.hostname = first_line(&out),
        Err(failure) => usage.gap("this machine's name", "hostname", &failure),
    }

    match run.run(
        "sysctl",
        &[
            "-n",
            "hw.memsize",
            "machdep.cpu.brand_string",
            "vm.loadavg",
            "vm.swapusage",
        ],
    ) {
        Ok(out) => {
            let lines: Vec<&str> = out.lines().collect();
            let line = |index: usize| lines.get(index).copied().unwrap_or_default();
            usage.mem_total_bytes = line(0).trim().parse().unwrap_or(0);
            usage.cpu_brand = Some(line(1).trim().to_owned()).filter(|brand| !brand.is_empty());
            usage.load_avg = parse_loadavg(line(2));
            if let Some((used, total)) = parse_swapusage(line(3)) {
                usage.swap_used_bytes = Some(used);
                usage.swap_total_bytes = Some(total);
            }
        }
        Err(failure) => usage.gap("memory size and load", "sysctl", &failure),
    }

    match run.run("vm_stat", &[]) {
        Ok(out) => {
            if let Some(vm) = parse_vm_stat(&out, usage.mem_total_bytes) {
                usage.mem_used_bytes = vm.used_bytes;
                usage.mem_available_bytes = Some(vm.available_bytes);
                usage.mem_cached_bytes = Some(vm.cached_bytes);
            }
        }
        Err(failure) => usage.gap("memory use", "vm_stat", &failure),
    }

    match run.run(
        "ioreg",
        &["-rc", "IOBlockStorageDriver", "-k", "Statistics"],
    ) {
        Ok(out) => {
            if let Some((read, written)) = parse_ioreg_disk_bytes(&out) {
                let now = Instant::now();
                if let Some((then, read_before, written_before)) = *disk {
                    let seconds = now.duration_since(then).as_secs_f64();
                    if seconds > 0.1 {
                        usage.disk_read_bytes_per_sec =
                            Some((read.saturating_sub(read_before) as f64 / seconds).round());
                        usage.disk_write_bytes_per_sec =
                            Some((written.saturating_sub(written_before) as f64 / seconds).round());
                    }
                }
                *disk = Some((now, read, written));
            }
        }
        Err(failure) => usage.gap("disk activity", "ioreg", &failure),
    }

    super::fill_unix(run, usage, "-axo");

    match run.run(
        "ioreg",
        &["-r", "-d", "1", "-w", "0", "-c", "IOAccelerator"],
    ) {
        Ok(out) => usage.gpus = parse_accelerators(&out),
        Err(failure) => usage.gap("the GPU", "ioreg", &failure),
    }
    super::nvidia::fill(run, usage);
}

fn parse_accelerators(raw: &str) -> Vec<GpuUsage> {
    let mut gpus = Vec::new();
    for block in raw.split("+-o ").skip(1) {
        let property = |name: &str| {
            block.lines().find_map(|line| {
                line.trim()
                    .strip_prefix(&format!("\"{name}\" = "))
                    .map(str::to_owned)
            })
        };
        let statistics = property("PerformanceStatistics").unwrap_or_default();
        let statistic = |name: &str| {
            let needle = format!("\"{name}\"=");
            let at = statistics.find(&needle)? + needle.len();
            let digits: String = statistics[at..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse::<u64>().ok()
        };
        let name = property("model")
            .map(|model| model.trim_matches('"').to_owned())
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| "Apple GPU".to_owned());
        gpus.push(GpuUsage {
            index: gpus.len() as u32,
            name,
            uuid: None,
            shared_memory: true,
            utilization: statistic("Device Utilization %").map(|value| tenth(value as f64)),
            memory_used_bytes: statistic("In use system memory"),
            memory_total_bytes: None,
            temperature_c: None,
            power_watts: None,
            power_limit_watts: None,
            processes: None,
        });
    }
    gpus
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VmStatSummary {
    used_bytes: u64,
    available_bytes: u64,
    cached_bytes: u64,
}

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
        let slot = match label.trim() {
            "Pages free" => &mut free,
            "Pages active" => &mut active,
            "Pages inactive" => &mut inactive,
            "Pages speculative" => &mut speculative,
            "Pages wired down" => &mut wired,
            "Pages purgeable" => &mut purgeable,
            "File-backed pages" => &mut file_backed,
            "Pages occupied by compressor" => &mut compressor,
            _ => continue,
        };
        *slot = count;
        saw_any = true;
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

fn parse_ioreg_disk_bytes(raw: &str) -> Option<(u64, u64)> {
    let extract = |needle: &str| -> u64 {
        let mut total = 0u64;
        let mut rest = raw;
        while let Some(idx) = rest.find(needle) {
            rest = &rest[idx + needle.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(v) = digits.parse::<u64>() {
                total = total.saturating_add(v);
            }
        }
        total
    };
    (raw.contains("\"Bytes (Read)\"=") || raw.contains("\"Bytes (Write)\"="))
        .then(|| (extract("\"Bytes (Read)\"="), extract("\"Bytes (Write)\"=")))
}

mod mach {
    use libc::{c_int, c_uint};

    pub const PROCESSOR_CPU_LOAD_INFO: c_int = 2;
    pub const CPU_STATE_MAX: usize = 4;
    pub const CPU_STATE_USER: usize = 0;
    pub const CPU_STATE_SYSTEM: usize = 1;
    pub const CPU_STATE_IDLE: usize = 2;
    pub const CPU_STATE_NICE: usize = 3;

    unsafe extern "C" {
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
