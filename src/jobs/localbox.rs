use std::path::{Path, PathBuf};

use crate::error::{anyhow, Result};

#[derive(Debug, Clone)]
pub struct JobState {
    pub stage: String,
    pub message: Option<String>,
    pub exit_code: Option<i32>,
}

#[cfg(windows)]
pub(crate) mod python;
#[cfg(windows)]
pub(crate) mod windows;

pub fn run_dir(run_id: &str) -> PathBuf {
    let safe: String = run_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    crate::store::data_dir().join("local-runs").join(safe)
}

#[cfg(not(windows))]
fn run_alive(dir: &Path, pid: &str) -> bool {
    run_alive_via("ps", dir, pid)
}

#[cfg(not(windows))]
fn run_alive_via(ps: &str, dir: &Path, pid: &str) -> bool {
    let Ok(output) = crate::process::command(ps)
        .args(["-ww", "-o", "stat=,command=", "-p", pid])
        .stderr(std::process::Stdio::null())
        .output()
    else {
        // Agent sandboxes (Codex's seatbelt) refuse to exec setuid `ps`; this probe cannot rule out PID reuse.
        return pid_alive(pid);
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let Some((stat, command)) = text.trim().split_once(char::is_whitespace) else {
        return false;
    };
    if stat.starts_with('Z') {
        return false;
    }
    match std::fs::read_to_string(dir.join("pid_script")) {
        Ok(script) => command
            .strip_suffix(&script)
            .is_some_and(|prefix| prefix.ends_with(' ')),
        // Runs launched before pid_script existed still use their original PID contract.
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

#[cfg(not(windows))]
fn pid_alive(pid: &str) -> bool {
    let Ok(pid) = pid.parse::<libc::pid_t>() else {
        return false;
    };
    pid > 0 && signal_target_exists(pid)
}

#[cfg(not(windows))]
fn signal_target_exists(target: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks existence; callers exclude broadcast targets.
    (unsafe { libc::kill(target, 0) }) == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn run_alive(_dir: &Path, pid: &str) -> bool {
    pid_alive(pid)
}

#[cfg(windows)]
fn pid_alive(pid: &str) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    let Ok(pid) = pid.trim().parse::<u32>() else {
        return false;
    };
    // SAFETY: plain syscalls; the handle is closed on every path out.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return false;
        }
        let waited = WaitForSingleObject(process, 0);
        CloseHandle(process);
        waited == WAIT_TIMEOUT
    }
}

/// The terminal state recorded in exit_code, if any. An empty file is run.sh
/// mid-write (`>` truncates before the code lands) — not terminal yet.
pub(crate) fn exit_code_state(dir: &Path) -> Option<JobState> {
    let raw = std::fs::read_to_string(dir.join("exit_code")).ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let code: i32 = raw.parse().unwrap_or(-1);
    Some(if code == 0 {
        JobState {
            stage: "COMPLETED".into(),
            message: None,
            exit_code: Some(code),
        }
    } else {
        JobState {
            stage: "ERROR".into(),
            message: Some(format!("exited with code {code}")),
            exit_code: Some(code),
        }
    })
}

pub fn inspect_job(dir: &Path) -> JobState {
    if let Some(state) = exit_code_state(dir) {
        return state;
    }
    match std::fs::read_to_string(dir.join("pid")) {
        Ok(pid) if run_alive(dir, pid.trim()) => JobState {
            stage: "RUNNING".into(),
            message: None,
            exit_code: None,
        },
        Ok(_) => {
            for _ in 0..3 {
                if let Some(state) = exit_code_state(dir) {
                    return state;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if std::fs::metadata(dir.join("pid"))
                .and_then(|metadata| metadata.modified())
                .and_then(|modified| modified.elapsed().map_err(std::io::Error::other))
                .is_ok_and(|age| age < std::time::Duration::from_secs(1))
            {
                return JobState {
                    stage: "RUNNING".into(),
                    message: None,
                    exit_code: None,
                };
            }
            JobState {
                stage: "ERROR".into(),
                message: Some("process died without an exit code (killed?)".into()),
                exit_code: None,
            }
        }
        Err(_) => JobState {
            stage: "RUNNING".into(),
            message: None,
            exit_code: None,
        },
    }
}

const LINGERING_GROUP_WINDOW: std::time::Duration = std::time::Duration::from_secs(60 * 60);

pub fn orphaned_job_is_running(dir: &Path) -> Result<bool> {
    #[cfg(unix)]
    if dir.join("launch.json").try_exists()? || dir.join("wrapper.json").try_exists()? {
        return Ok(orx_host::wrapper::has_live_processes(dir)?);
    }
    #[cfg(windows)]
    if dir.join("windows_job").try_exists()? {
        return Ok(windows::job_is_running(dir)?);
    }
    if exit_code_state(dir).is_some() {
        let age = std::fs::metadata(dir.join("exit_code"))?
            .modified()?
            .elapsed()
            .unwrap_or_default();
        return Ok(age < LINGERING_GROUP_WINDOW && process_group_alive(dir));
    }
    match std::fs::read_to_string(dir.join("pid")) {
        Ok(_) => return Ok(inspect_job(dir).stage == "RUNNING"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    #[cfg(not(windows))]
    {
        let script = match dir.join("run.sh").canonicalize() {
            Ok(script) => script,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let output = crate::process::command("ps")
            .args(["-A", "-ww", "-o", "stat=,command="])
            .output()?;
        if !output.status.success() {
            return Err(anyhow!("Could not inspect orphaned local processes"));
        }
        Ok(String::from_utf8_lossy(&output.stdout).lines().any(|line| {
            line.trim()
                .split_once(char::is_whitespace)
                .is_some_and(|(stat, command)| {
                    !stat.starts_with('Z')
                        && command
                            .strip_suffix(script.to_string_lossy().as_ref())
                            .is_some_and(|prefix| prefix.ends_with(' '))
                })
        }))
    }
    #[cfg(windows)]
    Ok(false)
}

#[cfg(not(windows))]
pub(crate) fn process_group_alive(dir: &Path) -> bool {
    let Ok(pid) = std::fs::read_to_string(dir.join("pid")) else {
        return false;
    };
    let Ok(group) = pid.trim().parse::<libc::pid_t>() else {
        return false;
    };
    group > 1 && signal_target_exists(-group)
}

#[cfg(windows)]
pub(crate) fn process_group_alive(dir: &Path) -> bool {
    if dir.join("windows_job").exists() {
        windows::job_is_running(dir).unwrap_or(true)
    } else {
        false
    }
}

pub fn cancel_job(dir: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        windows::cancel(dir)
    }
    #[cfg(not(windows))]
    {
        let pid = std::fs::read_to_string(dir.join("pid"))
            .map_err(|e| anyhow!("Could not read the run's pid: {e}"))?;
        let pid = pid.trim().to_string();
        if !run_alive(dir, &pid) {
            return Ok(());
        }
        terminate_group(&pid)
    }
}

#[cfg(windows)]
fn terminate_tree(pid: &str) -> Result<()> {
    // `/T` fails if any descendant already exited, so success is read from the leader's liveness.
    use std::os::windows::process::CommandExt;
    let _ = crate::process::command("taskkill")
        .args(["/PID", pid, "/T", "/F"])
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    for _ in 0..50 {
        if !pid_alive(pid) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Err(anyhow!("Could not terminate local process tree {pid}"))
}

#[cfg(not(windows))]
fn terminate_group(pid: &str) -> Result<()> {
    let group = crate::process::command("kill")
        .args(["-TERM", "--", &format!("-{pid}")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !group {
        let process = crate::process::command("kill")
            .args(["-TERM", pid])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if !process {
            return Err(anyhow!("Could not terminate local process group {pid}"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHardware {
    pub hostname: String,
    pub os: &'static str,
    pub arch: &'static str,
    pub chip: Option<String>,
    pub os_name: Option<String>,
    pub model: Option<String>,
    pub laptop: bool,
    pub cpu_count: usize,
    pub mem_bytes: Option<u64>,
    pub gpus: Vec<Gpu>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub name: String,
    pub mem_mib: Option<u64>,
}

pub fn hardware_info() -> LocalHardware {
    let cmd = |name: &str, args: &[&str]| -> Option<String> {
        let out = crate::process::command(name).args(args).output().ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let mem_bytes = if cfg!(target_os = "macos") {
        cmd("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.parse().ok())
    } else {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|raw| {
                raw.lines()
                    .find(|l| l.starts_with("MemTotal:"))?
                    .split_whitespace()
                    .nth(1)?
                    .parse::<u64>()
                    .ok()
                    .map(|kb| kb * 1024)
            })
    };
    let model = model(&cmd);
    LocalHardware {
        hostname: cmd("hostname", &[]).unwrap_or_else(|| "unknown".to_string()),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        chip: chip(&cmd),
        os_name: os_name(&cmd),
        laptop: laptop(&cmd, model.as_deref()),
        model,
        cpu_count: std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
        mem_bytes,
        gpus: cmd(
            "nvidia-smi",
            &[
                "--query-gpu=name,memory.total",
                "--format=csv,noheader,nounits",
            ],
        )
        .map(|out| parse_nvidia_smi_csv(&out))
        .unwrap_or_default(),
    }
}

#[cfg(target_os = "macos")]
fn chip(cmd: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    cmd("sysctl", &["-n", "machdep.cpu.brand_string"])
}

#[cfg(target_os = "macos")]
fn os_name(cmd: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    cmd("sw_vers", &["-productVersion"]).map(|version| format!("macOS {version}"))
}

#[cfg(target_os = "macos")]
fn model(cmd: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    let out = cmd(
        "ioreg",
        &["-rd1", "-c", "IOPlatformDevice", "-k", "product-name"],
    )?;
    let name = out
        .lines()
        .find_map(|line| line.trim().strip_prefix("\"product-name\" = <\""))?
        .trim_end_matches("\">");
    let name = name.split_once(" (").map_or(name, |(name, _)| name);
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(target_os = "macos")]
fn laptop(_: &dyn Fn(&str, &[&str]) -> Option<String>, model: Option<&str>) -> bool {
    model.is_some_and(|model| model.starts_with("MacBook"))
}

#[cfg(any(target_os = "linux", windows))]
const LAPTOP_CHASSIS: [u32; 8] = [8, 9, 10, 11, 14, 30, 31, 32];

#[cfg(target_os = "linux")]
fn laptop(_: &dyn Fn(&str, &[&str]) -> Option<String>, _: Option<&str>) -> bool {
    std::fs::read_to_string("/sys/class/dmi/id/chassis_type")
        .ok()
        .and_then(|kind| kind.trim().parse::<u32>().ok())
        .is_some_and(|kind| LAPTOP_CHASSIS.contains(&kind))
}

#[cfg(windows)]
fn laptop(cmd: &dyn Fn(&str, &[&str]) -> Option<String>, _: Option<&str>) -> bool {
    cmd(
        "powershell",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_SystemEnclosure).ChassisTypes",
        ],
    )
    .is_some_and(|out| {
        out.lines()
            .filter_map(|line| line.trim().parse::<u32>().ok())
            .any(|kind| LAPTOP_CHASSIS.contains(&kind))
    })
}

#[cfg(target_os = "linux")]
fn chip(_: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    cpuinfo
        .lines()
        .find_map(|line| line.strip_prefix("model name")?.split_once(':'))
        .map(|(_, name)| name.trim().to_string())
}

#[cfg(target_os = "linux")]
fn os_name(_: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map(|name| name.trim_matches('"').to_string())
}

#[cfg(target_os = "linux")]
fn model(_: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    std::fs::read_to_string("/sys/devices/virtual/dmi/id/product_name")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

#[cfg(windows)]
fn chip(_: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    windows_machine_string(
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "ProcessorNameString",
    )
}

/// Windows 11 still names itself "Windows 10" in ProductName; its builds start at 22000.
#[cfg(windows)]
fn os_name(_: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let product = windows_machine_string(KEY, "ProductName")?;
    let build: u32 = windows_machine_string(KEY, "CurrentBuild")
        .and_then(|build| build.parse().ok())
        .unwrap_or(0);
    let product = if build >= 22000 {
        product.replacen("Windows 10", "Windows 11", 1)
    } else {
        product
    };
    Some(match windows_machine_string(KEY, "DisplayVersion") {
        Some(version) => format!("{product} {version}"),
        None => product,
    })
}

#[cfg(windows)]
fn model(_: &dyn Fn(&str, &[&str]) -> Option<String>) -> Option<String> {
    windows_machine_string(r"HARDWARE\DESCRIPTION\System\BIOS", "SystemProductName")
}

#[cfg(windows)]
fn windows_machine_string(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;

    crate::local::shell_env::registry_string(HKEY_LOCAL_MACHINE, key, value)
        .map(|value| value.to_string_lossy().trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_nvidia_smi_csv(out: &str) -> Vec<Gpu> {
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| match line.rsplit_once(',') {
            Some((name, mem)) => Gpu {
                name: name.trim().to_string(),
                mem_mib: mem.trim().parse().ok(),
            },
            None => Gpu {
                name: line.trim().to_string(),
                mem_mib: None,
            },
        })
        .collect()
}
