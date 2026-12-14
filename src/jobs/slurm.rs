use serde::{Deserialize, Serialize};

use super::ssh::{sh_quote, ssh_run, SshTarget};
use crate::error::{anyhow, Result};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlurmSettings {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub partition: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<String>,
    #[serde(default)]
    pub time_limit: Option<String>,
    #[serde(default)]
    pub cpus_per_task: Option<u32>,
    #[serde(default)]
    pub mem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_root: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_remote_runs: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sbatch_args: Vec<String>,
    /// `Some(false)` leaves out `#SBATCH --ntasks=1`, which some clusters' submit filters refuse;
    /// absent writes it, as some other clusters refuse a job without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_one_task: Option<bool>,
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

fn settings_path() -> std::path::PathBuf {
    crate::config::config_dir().join("slurm.json")
}

pub fn load_settings() -> Result<Option<SlurmSettings>> {
    let raw = match std::fs::read_to_string(settings_path()) {
        Ok(raw) => raw,
        Err(_) => return Ok(None),
    };
    match serde_json::from_str::<SlurmSettings>(&raw) {
        Ok(s) => Ok(Some(s)),
        Err(e) => Err(anyhow!(
            "Unreadable {} ({}). Fix or delete it and reconfigure.",
            settings_path().display(),
            e
        )),
    }
}

pub fn save_settings(settings: &SlurmSettings) -> Result<()> {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = format!("{}\n", serde_json::to_string_pretty(settings)?);
    std::fs::write(&path, body)?;
    Ok(())
}

/// Validate a Slurm memory request: a positive integer with an optional
/// `K`/`M`/`G`/`T` suffix ("64G", "65536", "4000M"). Bare numbers are
/// megabytes, as Slurm itself documents. Strict on purpose — the value is
/// interpolated straight into a `#SBATCH` directive, so anything that is not
/// this shape (a newline, a shell metacharacter, a second directive) is
/// rejected here rather than reaching the cluster.
pub fn parse_mem(mem: &str) -> Result<String> {
    let m = mem.trim();
    let (digits, suffix) = match m.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((i, _)) => m.split_at(i),
        None => (m, ""),
    };
    let ok_suffix = matches!(suffix, "" | "K" | "M" | "G" | "T");
    if digits.is_empty() || digits.trim_start_matches('0').is_empty() || !ok_suffix {
        return Err(anyhow!(
            "Unreadable memory request {mem:?}. Use a positive size in Slurm's own syntax: \
             64G, 4000M, or a bare number for megabytes."
        ));
    }
    Ok(format!("{digits}{suffix}"))
}

pub fn parse_value(name: &str, value: &str) -> Result<String> {
    if value.is_empty() || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(anyhow!(
            "{name} takes one Slurm value without spaces, such as {}.",
            match name {
                "--qos" | "QoS" => "acc_ehpc",
                "--nodelist" | "--exclude" => "node[01-04],gpu7",
                _ => "a100&ib",
            }
        ));
    }
    Ok(value.to_string())
}

pub fn sbatch_option(arg: &str) -> &str {
    if let Some(long) = arg.strip_prefix("--") {
        return long.split(['=', ' ', '\t']).next().unwrap_or_default();
    }
    match arg.strip_prefix('-').and_then(|short| short.chars().next()) {
        Some('o') => "output",
        Some('e') => "error",
        Some('J') => "job-name",
        Some('a') => "array",
        Some('W') => "wait",
        Some('p') => "partition",
        Some('A') => "account",
        Some('q') => "qos",
        Some('t') => "time",
        Some('c') => "cpus-per-task",
        Some('n') => "ntasks",
        Some('w') => "nodelist",
        Some('C') => "constraint",
        Some('x') => "exclude",
        _ => "",
    }
}

const HOST_OWNED: [&str; 8] = [
    "output",
    "error",
    "job-name",
    "requeue",
    "no-requeue",
    "array",
    "wait",
    "wrap",
];

pub fn parse_sbatch_arg(arg: &str) -> Result<String> {
    let arg = arg.trim();
    let arg = arg
        .strip_prefix("#SBATCH")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(arg, str::trim_start);
    if arg.chars().any(char::is_control) {
        return Err(anyhow!(
            "{} spans more than one line. Give each sbatch option separately.",
            arg.lines().next().unwrap_or_default()
        ));
    }
    // sbatch unquotes and unescapes a line and ends it at `#` before parsing it, so an
    // escaped, quoted or cut-off name could hide an option from the checks below.
    let option = arg.split(['=', ' ', '\t']).next().unwrap_or_default();
    if arg.contains(['\\', '#']) || option.contains(['"', '\'']) {
        return Err(anyhow!(
            "{arg} has a backslash, a # or a quoted option name. Write the option plainly, \
             such as --rsc p=1:g=1."
        ));
    }
    let name = sbatch_option(arg);
    if !arg.starts_with('-') || (name.is_empty() && (arg == "-" || arg.starts_with("--"))) {
        return Err(anyhow!(
            "{arg} isn't an sbatch option. Write it as you would after #SBATCH, such as \
             --rsc p=1:g=1."
        ));
    }
    if !single_option(arg) {
        return Err(anyhow!(
            "{arg} holds more than one sbatch option. Put each on its own line."
        ));
    }
    let owned = HOST_OWNED
        .iter()
        .find(|owned| !name.is_empty() && owned.starts_with(name));
    if let Some(owned) = owned {
        return Err(anyhow!(
            "{arg} sets --{owned}, which OpenResearch sets itself to log and track the job. \
             Remove that line."
        ));
    }
    Ok(arg.to_string())
}

fn single_option(arg: &str) -> bool {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for c in arg.chars() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, c) if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            (_, c) => word.push(c),
        }
    }
    words.push(word);

    const FLAGS: &str = "hHIOQsuvVW";
    let option = &words[0];
    let attached_value = match option
        .strip_prefix('-')
        .filter(|_| !option.starts_with("--"))
    {
        Some(short) if short.starts_with(|c| FLAGS.contains(c)) => {
            return short.len() == 1 && words.len() == 1
        }
        Some(short) => short.len() > 1,
        None => option.contains('='),
    };
    match &words[1..] {
        [] => true,
        [value] => !attached_value && !value.starts_with('-'),
        _ => false,
    }
}

pub fn repeated_line<'a>(arg: &str, written: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let name = sbatch_option(arg);
    written
        .into_iter()
        .find(|line| !name.is_empty() && line.starts_with(name))
}

pub fn resolve_time_limit(explicit: Option<&str>, saved: Option<&str>) -> Result<Option<u64>> {
    explicit
        .or(saved)
        .map(super::huggingface::parse_timeout)
        .transpose()
}

pub fn resolve_gres(flavor: &str) -> Option<String> {
    let f = flavor.trim();
    if f.is_empty() || f.eq_ignore_ascii_case("cpu") {
        return None;
    }
    if f == "gpu" {
        return Some("gpu:1".to_string());
    }
    if f.starts_with("gpu:") {
        return Some(f.to_string());
    }
    Some(format!("gpu:{f}"))
}

pub(crate) fn slurm_time(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    if days > 0 {
        format!("{days}-{h:02}:{m:02}:{s:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    }
}

pub fn run_dir(root: Option<&str>, run_id: &str) -> String {
    super::ssh::remote_run_dir(root, run_id)
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlurmPreflight {
    pub reachable: bool,
    pub slurm_found: bool,
    pub tools_found: bool,
    pub partitions: Vec<String>,
    pub error: Option<String>,
}

pub async fn preflight(target: &SshTarget) -> SlurmPreflight {
    let cmd = "if command -v sbatch >/dev/null 2>&1 && command -v squeue >/dev/null 2>&1 \
               && command -v scancel >/dev/null 2>&1; then echo SLURM_OK; fi; \
               if command -v bash >/dev/null 2>&1 && command -v tar >/dev/null 2>&1; \
               then echo TOOLS_OK; fi; \
               sinfo -h -o %P 2>/dev/null || true";
    match ssh_run(target, cmd, None).await {
        Ok(out) => {
            let mut slurm_found = false;
            let mut tools_found = false;
            let mut partitions = Vec::new();
            for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
                match line {
                    "SLURM_OK" => slurm_found = true,
                    "TOOLS_OK" => tools_found = true,
                    p => {
                        let p = p.trim_end_matches('*').to_string();
                        if !p.is_empty() && !partitions.contains(&p) {
                            partitions.push(p);
                        }
                    }
                }
            }
            SlurmPreflight {
                reachable: true,
                slurm_found,
                tools_found,
                partitions,
                error: None,
            }
        }
        Err(e) => SlurmPreflight {
            reachable: false,
            slurm_found: false,
            tools_found: false,
            partitions: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}

pub async fn diagnostics(host: &str, job_id: &str) -> Result<serde_json::Value> {
    let cmd = format!(
        "sacct -nPX -j {} -o State,Timelimit,Elapsed,Reason,ExitCode",
        sh_quote(job_id)
    );
    let output = ssh_run(&SshTarget::alias(host), &cmd, None).await?;
    let Some(line) = output.lines().find(|line| !line.trim().is_empty()) else {
        return Ok(serde_json::json!({"available": false}));
    };
    let fields: Vec<_> = line.split('|').map(str::trim).collect();
    if fields.len() != 5 {
        return Err(anyhow!("Unrecognized Slurm accounting response."));
    }
    Ok(
        serde_json::json!({"available": true, "state": fields[0], "timeLimit": fields[1], "elapsed": fields[2], "schedulingReason": fields[3], "exitCode": fields[4]}),
    )
}
