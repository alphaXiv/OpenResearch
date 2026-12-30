use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::managed_env::ManagedEnv;
use crate::backend::{Per, Quote};
use system::error::{anyhow, Result};

const LAUNCHER: &str = r#"
import sys, json

def _modal():
    try:
        import modal
        return modal
    except Exception:
        sys.stderr.write("modal-not-installed")
        sys.exit(3)

def _refuse(message):
    sys.stderr.write(json.dumps({"status": None, "message": message}))
    sys.exit(6)

def _sandbox(modal, spec):
    app = modal.App.lookup(spec.get("app", "openresearch"), create_if_missing=True)
    # Registry images rarely ship uv; append it to PATH so an image's own uv still wins.
    # The run command replaces an image ENTRYPOINT (vllm-openai's is `vllm serve`), as on k8s.
    image = modal.Image.from_registry(spec["image"]).dockerfile_commands(
        "COPY --from=ghcr.io/astral-sh/uv:0.12.23 /uv /uvx /opt/orx-uv/",
        "ENV PATH=$PATH:/opt/orx-uv",
        "ENTRYPOINT []",
    )
    kwargs = {
        "app": app,
        "image": image,
        "timeout": int(spec.get("timeoutSeconds", 3600)),
    }
    if spec.get("gpu"):
        kwargs["gpu"] = spec["gpu"]
    if spec.get("cpu"):
        kwargs["cpu"] = float(spec["cpu"])
    if spec.get("memory"):
        kwargs["memory"] = int(spec["memory"])
    env = spec.get("env") or {}
    if env:
        # Tokens ride an ephemeral Secret, never the plain `env` arg (which
        # shows up in the Modal dashboard).
        kwargs["secrets"] = [modal.Secret.from_dict(env)]
    tags = spec.get("tags") or {}
    if tags:
        kwargs["tags"] = tags
    # Only stdout reaches the run log, so even a failure to start bash lands there.
    return modal.Sandbox.create(
        "sh", "-c", 'exec 2>&1; exec bash -c "$1"', "orx", spec["script"], **kwargs
    )

def _deliver(sb, spec):
    unpack = sb.exec("sh", "-c", spec["receive"])
    sent = 0
    try:
        for chunk in _source(spec):
            unpack.stdin.write(chunk)
            unpack.stdin.drain()
            sent += len(chunk)
        unpack.stdin.write_eof()
        unpack.stdin.drain()
    except Exception:
        if not unpack.poll():
            raise
    received = unpack.stdout.read()
    if unpack.wait() != 0 or int(received) != sent:
        raise RuntimeError(unpack.stderr.read().strip() or "it did not arrive whole")
    if sb.exec("touch", spec["ready"]).wait() != 0:
        raise RuntimeError("could not mark it ready")

def submit():
    modal = _modal()
    spec = json.load(sys.stdin)
    try:
        sb = _sandbox(modal, spec)
    except Exception as error:
        from modal.exception import AuthError, InvalidError
        if not isinstance(error, (AuthError, InvalidError)):
            raise
        _refuse("Modal refused the sandbox: %s" % (str(error) or type(error).__name__))
    try:
        _deliver(sb, spec)
    except Exception as error:
        code = sb.poll()
        sb.terminate()
        if code is None:
            message = "Could not copy the run's source into the Modal sandbox: %s" % (
                str(error) or type(error).__name__)
        else:
            try:
                output = "".join(sb.stdout.read().splitlines(True)[-20:])
            except Exception:
                output = ""
            message = "The Modal sandbox exited with code %d before its source arrived.\n%s" % (
                code, output)
        _refuse(message)
    print(json.dumps({"sandboxId": sb.object_id}))

def _missing(error):
    from modal.exception import NotFoundError
    return isinstance(error, NotFoundError)

def status(sid):
    modal = _modal()
    try:
        code = modal.Sandbox.from_id(sid).poll()  # None while running, exit code once finished
    except Exception as error:
        if not _missing(error):
            raise
        print(json.dumps({"missing": True}))
        return
    if code is None:
        out = {"stage": "RUNNING"}
    elif code == 0:
        out = {"stage": "COMPLETED"}
    else:
        out = {"stage": "ERROR", "message": "exited with code %d" % code}
    out["exitCode"] = code
    print(json.dumps(out))

async def _positioned(reader, start):
    # Each chunk comes with the point a reconnect passes to replay from that chunk's first byte.
    from modal import io_streams
    impl = getattr(reader, "_impl", None)
    server = getattr(io_streams, "_StreamReaderThroughServer", ())
    router = getattr(io_streams, "_stdio_stream_from_command_router", None)
    if isinstance(impl, server) and hasattr(impl, "_last_entry_id"):
        # An entry id names a batch; reading from it resumes after the whole batch.
        impl._last_entry_id = group = point = start
        async for data in impl._get_logs():
            if impl._last_entry_id != group:
                point, group = group, impl._last_entry_id
            yield point, data
    elif router is not None and hasattr(impl, "_params"):
        async for data, end in router(impl._params, int(start or 0)):
            yield str(end - len(data)), data
    else:
        async for text in reader:
            yield "", text.encode()

def logs(sid, start):
    modal = _modal()
    from modal._utils.async_utils import synchronizer
    reader = modal.Sandbox.from_id(sid).stdout
    out = sys.stdout.buffer
    for point, data in synchronizer.create_blocking(_positioned)(reader, start):
        out.write(json.dumps([point, len(data)]).encode() + b"\n" + data)
        out.flush()

def cancel(sid):
    modal = _modal()
    try:
        modal.Sandbox.from_id(sid).terminate()
    except Exception as error:
        if not _missing(error):
            raise
        print(json.dumps({"missing": True}))
        return
    print(json.dumps({"missing": False}))

def auth():
    modal = _modal()
    from modal.exception import AuthError
    try:
        modal.Client.from_env().hello()
    except AuthError as error:
        sys.stderr.write(str(error))
        sys.exit(4)
    except Exception as error:
        sys.stderr.write(str(error) or type(error).__name__)
        sys.exit(5)

def rates():
    modal = _modal()
    rates = modal.Workspace.from_context().billing.rates()
    print(json.dumps({key: str(rates.get(key)) for key in rates}))

def billed(since):
    modal = _modal()
    from datetime import datetime, timezone
    start = datetime.fromtimestamp(int(since), timezone.utc)
    totals = {}
    for row in modal.Workspace.from_context().billing.report(start=start, resolution="h"):
        totals[row.description] = totals.get(row.description, 0) + row.cost
    print(json.dumps({app: str(cost) for app, cost in totals.items()}))

def probe(sid):
    modal = _modal()
    script = sys.stdin.read()
    proc = modal.Sandbox.from_id(sid).exec("sh", "-c", script, timeout=15)
    out = proc.stdout.read()
    proc.wait()
    sys.stdout.write(out)

cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "submit":
    submit()
elif cmd == "status":
    status(sys.argv[2])
elif cmd == "logs":
    logs(sys.argv[2], sys.argv[3])
elif cmd == "cancel":
    cancel(sys.argv[2])
elif cmd == "auth":
    auth()
elif cmd == "rates":
    rates()
elif cmd == "billed":
    billed(sys.argv[2])
elif cmd == "probe":
    probe(sys.argv[2])
else:
    sys.stderr.write("unknown launcher subcommand: %r" % cmd)
    sys.exit(2)
"#;

pub(crate) const MODAL_ENV: ManagedEnv = ManagedEnv {
    name: "modal",
    label: "Modal",
    min_python: (3, 10),
    requirement: "modal>=1.6.0",
    ready_check: "import inspect, modal; assert 'tags' in inspect.signature(modal.Sandbox.create).parameters; b = modal.Workspace.from_context().billing; assert hasattr(b, 'rates') and hasattr(b, 'report')",
    override_var: Some("ORX_MODAL_PYTHON"),
};

pub const KIND: &str = "modal_job";

pub async fn ensure_env() -> Result<()> {
    if MODAL_ENV.override_python().is_some() {
        return Ok(());
    }
    MODAL_ENV.ensure().await.map_err(|e| {
        anyhow!(
            "{}. Or set ORX_MODAL_PYTHON to an interpreter with {}.",
            e.to_string().trim_end_matches('.'),
            MODAL_ENV.requirement
        )
    })?;
    Ok(())
}

fn modal_auth_env() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for key in ["MODAL_TOKEN_ID", "MODAL_TOKEN_SECRET"] {
        if std::env::var_os(key).is_some() {
            continue;
        }
        if let Some(v) = system::shell_env::synced_env_var(key) {
            out.push((key.to_string(), v));
        }
    }
    out
}

fn missing_python_hint(e: &std::io::Error) -> system::error::Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        anyhow!(
            "{} not found on PATH — Modal is driven through its Python SDK. Install Python 3 \
             and `pip install modal`, then `modal token new` (or set MODAL_TOKEN_ID / \
             MODAL_TOKEN_SECRET). Point orx at a specific interpreter with ORX_MODAL_PYTHON.",
            MODAL_ENV.interpreter()
        )
    } else {
        anyhow!("Could not run {}: {}", MODAL_ENV.interpreter(), e)
    }
}

fn launcher_error(what: &str, code: Option<i32>, stderr: &str) -> system::error::Error {
    let stderr = stderr.trim();
    if code == Some(3) || stderr == "modal-not-installed" {
        return anyhow!(
            "The `modal` Python package isn't importable by {}. Run `pip install modal` \
             (and `modal token new`), or set ORX_MODAL_PYTHON to an interpreter that has it.",
            MODAL_ENV.interpreter()
        );
    }
    if code == Some(4) {
        let source = match token_source() {
            Some("env") => "orx up's environment",
            Some("syncedEnv") => "Settings → Environment",
            _ => "~/.modal.toml",
        };
        return anyhow!(
            "Modal didn't accept the token in {source} ({stderr}). Run `modal token new`, or \
             replace MODAL_TOKEN_ID and MODAL_TOKEN_SECRET in {source}, then run \
             `orx compute test modal`."
        );
    }
    if let Some(refused) = super::launcher_refusal(code, stderr) {
        return refused.into();
    }
    if code == Some(5) {
        return anyhow!(
            "Could not reach Modal to check the token ({stderr}). Check your connection and run \
             `orx compute test modal` again."
        );
    }
    anyhow!(
        "modal {} failed{}: {}",
        what,
        code.map(|c| format!(" (exit {c})")).unwrap_or_default(),
        if stderr.is_empty() {
            "no stderr"
        } else {
            stderr
        }
    )
}

async fn launcher_capture(
    args: &[&str],
    stdin: Option<&str>,
    limit: Option<Duration>,
    fence: Option<&dyn crate::backend::Fence>,
) -> Result<Vec<u8>> {
    let mut cmd = system::process::tokio_command(MODAL_ENV.interpreter());
    cmd.arg("-c")
        .arg(format!("{}{LAUNCHER}", super::SOURCE_PY))
        .args(args)
        .env(super::PYTHONUNBUFFERED, "1")
        .envs(modal_auth_env())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(limit.is_some());
    let mut child = cmd.spawn().map_err(|e| missing_python_hint(&e))?;
    if let Some(fence) = fence {
        fence.record_child(&mut child).await?;
    }
    if let Some(input) = stdin {
        use tokio::io::AsyncWriteExt as _;
        if let Some(mut pipe) = child.stdin.take() {
            let _ = pipe.write_all(input.as_bytes()).await;
            drop(pipe);
        }
    }
    let output = child.wait_with_output();
    let out = match limit {
        Some(limit) => tokio::time::timeout(limit, output).await.map_err(|_| {
            launcher_error(
                args.first().copied().unwrap_or("?"),
                Some(5),
                &format!("no answer within {} seconds", limit.as_secs()),
            )
        })?,
        None => output.await,
    }
    .map_err(|e| anyhow!("Could not run {}: {}", MODAL_ENV.interpreter(), e))?;
    if !out.status.success() {
        return Err(launcher_error(
            args.first().copied().unwrap_or("?"),
            out.status.code(),
            &String::from_utf8_lossy(&out.stderr),
        ));
    }
    Ok(out.stdout)
}

pub struct ModalResources {
    pub gpu: Option<String>,
    pub cpu: Option<f64>,
    pub memory: Option<u64>,
}

pub fn resolve_flavor(name: &str) -> ModalResources {
    let n = name.trim();
    if n.is_empty() || n.eq_ignore_ascii_case("cpu") {
        return ModalResources {
            gpu: None,
            cpu: None,
            memory: None,
        };
    }
    if let Some(rest) = n.strip_prefix("cpu-").or_else(|| n.strip_prefix("cpu_")) {
        let (cpu, memory) = match rest.to_ascii_lowercase().as_str() {
            "large" => (Some(8.0), Some(32768)),
            "xlarge" => (Some(16.0), Some(65536)),
            _ => (None, None),
        };
        return ModalResources {
            gpu: None,
            cpu,
            memory,
        };
    }
    ModalResources {
        gpu: Some(n.to_ascii_uppercase()),
        cpu: None,
        memory: None,
    }
}

pub fn default_image(gpu: bool) -> String {
    if gpu {
        "pytorch/pytorch:2.6.0-cuda12.4-cudnn9-runtime".to_string()
    } else {
        "python:3.12".to_string()
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct ModalJobSpec {
    pub image: String,
    pub gpu: Option<String>,
    pub cpu: Option<f64>,
    pub memory: Option<u64>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    pub timeout_seconds: u64,
    pub app: String,
    pub tags: HashMap<String, String>,
}

pub async fn run_job(
    spec: &ModalJobSpec,
    command: &str,
    source: &crate::CommitSource,
    fence: Option<&dyn crate::backend::Fence>,
) -> Result<String> {
    let env = super::default_python_env(&spec.env);
    let body = json!({
        "app": spec.app,
        "image": spec.image,
        "script": crate::gated_script(command),
        "gpu": spec.gpu,
        "cpu": spec.cpu,
        "memory": spec.memory,
        "env": env,
        "timeoutSeconds": spec.timeout_seconds,
        "tags": spec.tags,
        "source": source.command("tar"),
        "receive": crate::RECEIVE_SOURCE,
        "ready": crate::SOURCE_READY,
    });
    let out = launcher_capture(&["submit"], Some(&body.to_string()), None, fence).await?;
    let v: Value = serde_json::from_slice(&out).map_err(|e| {
        anyhow!(
            "Unreadable modal submit output: {} ({:?})",
            e,
            String::from_utf8_lossy(&out)
        )
    })?;
    v.get("sandboxId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("modal submit returned no sandboxId"))
}

#[derive(Debug, Clone)]
pub struct JobState {
    pub stage: String,
    pub message: Option<String>,
    pub exit_code: Option<i32>,
}

/// `None` when Modal raises `NotFoundError`, which it does both for a deleted sandbox and for one
/// launched under another workspace or environment.
pub async fn inspect_job(sandbox_id: &str) -> Result<Option<JobState>> {
    let out = launcher_capture(&["status", sandbox_id], None, None, None).await?;
    let v: Value =
        serde_json::from_slice(&out).map_err(|e| anyhow!("Unreadable modal status output: {e}"))?;
    if v["missing"] == true {
        return Ok(None);
    }
    Ok(Some(JobState {
        stage: v
            .get("stage")
            .and_then(Value::as_str)
            .unwrap_or("RUNNING")
            .to_string(),
        message: v.get("message").and_then(Value::as_str).map(str::to_string),
        exit_code: v
            .get("exitCode")
            .and_then(Value::as_i64)
            .and_then(|code| code.try_into().ok()),
    }))
}

pub async fn hourly_price(resources: &ModalResources) -> Result<Quote> {
    let out = launcher_capture(&["rates"], None, Some(Duration::from_secs(60)), None).await?;
    let rates: HashMap<String, String> =
        serde_json::from_slice(&out).map_err(|e| anyhow!("Unreadable modal rates output: {e}"))?;
    Ok(Quote {
        amount_micros: sandbox_hourly_micros(&rates, resources)?,
        per: Per::Hour,
        currency: "USD".into(),
        source: "modal.com".into(),
        quoted_at: system::now_ms(),
    })
}

pub async fn usage(sandbox_id: &str) -> Result<supervisor_shared::usage::MachineUsage> {
    let out = launcher_capture(
        &["probe", sandbox_id],
        Some(supervisor_shared::usage::PROBE),
        Some(Duration::from_secs(15)),
        None,
    )
    .await?;
    Ok(supervisor_shared::usage::parse_probe(
        &String::from_utf8_lossy(&out),
    ))
}

pub fn run_app(run_id: &str) -> String {
    format!("orx-{run_id}")
}

pub async fn billed_by_app(since: i64) -> Result<HashMap<String, u64>> {
    let since = (since / 1000).to_string();
    let out = launcher_capture(
        &["billed", &since],
        None,
        Some(Duration::from_secs(120)),
        None,
    )
    .await?;
    let billed: HashMap<String, String> = serde_json::from_slice(&out)
        .map_err(|e| anyhow!("Unreadable modal billing output: {e}"))?;
    billed
        .into_iter()
        .map(|(app, cost)| {
            let dollars = cost
                .parse::<f64>()
                .ok()
                .filter(|dollars| dollars.is_finite() && *dollars >= 0.0)
                .ok_or_else(|| anyhow!("Modal billed app {app} an unreadable {cost}"))?;
            Ok((app, (dollars * 1e6).round() as u64))
        })
        .collect()
}

const DEFAULT_CPU: f64 = 0.125;
const DEFAULT_MEMORY_MIB: u64 = 128;

fn sandbox_hourly_micros(
    rates: &HashMap<String, String>,
    resources: &ModalResources,
) -> Result<u64> {
    let rate = |names: &[&str]| -> Result<f64> {
        names
            .iter()
            .find_map(|name| rates.get(*name))
            .and_then(|rate| rate.parse::<f64>().ok())
            .filter(|rate| rate.is_finite() && *rate >= 0.0)
            .ok_or_else(|| anyhow!("Modal's rates have no {}", names[0]))
    };
    let mut dollars = resources.cpu.unwrap_or(DEFAULT_CPU)
        * rate(&["cpu_hour_cost_sandbox", "cpu_hour_cost"])?
        + resources.memory.unwrap_or(DEFAULT_MEMORY_MIB) as f64 / 1024.0
            * rate(&["mem_gib_hour_cost_sandbox", "mem_gib_hour_cost"])?;
    if let Some(gpu) = &resources.gpu {
        let (name, count) = gpu.split_once(':').unwrap_or((gpu, "1"));
        let count: f64 = count
            .trim()
            .parse()
            .map_err(|_| anyhow!("Modal GPU {gpu} has an unreadable count"))?;
        let name = name
            .trim()
            .trim_end_matches('!')
            .to_ascii_lowercase()
            .replace('-', "_");
        let fallback = match name.as_str() {
            "a100" => Some("gpu_hour_cost_a100_40gb"),
            "a10" => Some("gpu_hour_cost_a10g"),
            "rtx_pro_6000" | "rtx_6000" => Some("gpu_hour_cost_rtx6000"),
            _ => None,
        };
        let primary = format!("gpu_hour_cost_{name}");
        let mut names = vec![primary.as_str()];
        if let Some(fallback) = fallback {
            names.push(fallback);
        }
        dollars += count * rate(&names)?;
    }
    Ok((dollars * 1e6).round() as u64)
}

pub async fn cancel_job(sandbox_id: &str) -> Result<bool> {
    let out = launcher_capture(&["cancel", sandbox_id], None, None, None).await?;
    let v: Value =
        serde_json::from_slice(&out).map_err(|e| anyhow!("Unreadable modal cancel output: {e}"))?;
    Ok(v["missing"] != true)
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogResume {
    from: String,
    kept: u64,
}

impl LogResume {
    pub fn from_start(kept: u64) -> Self {
        Self {
            from: String::new(),
            kept,
        }
    }
}

pub async fn stream_logs(
    sandbox_id: &str,
    resume: &mut LogResume,
    idle: Duration,
    sink: &mut (dyn FnMut(&[u8]) + Send),
) -> Result<bool> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};

    let mut child = system::process::tokio_command(MODAL_ENV.interpreter())
        .arg("-c")
        .arg(LAUNCHER)
        .args(["logs", sandbox_id, &resume.from])
        .envs(modal_auth_env())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| missing_python_hint(&e))?;
    let mut stderr = child.stderr.take().expect("piped stderr");
    let stderr = tokio::spawn(async move {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text).await;
        text
    });

    let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut replayed = resume.kept;
    let (mut point, mut past) = (resume.from.clone(), 0u64);
    loop {
        let mut header = Vec::new();
        let frame = async {
            if stdout.read_until(b'\n', &mut header).await? == 0 {
                return Ok(None);
            }
            let (from, len): (String, usize) = serde_json::from_slice(&header)?;
            let mut data = vec![0; len];
            stdout.read_exact(&mut data).await?;
            Ok::<_, system::error::Error>(Some((from, data)))
        };
        let (from, data) = match tokio::time::timeout(idle, frame).await {
            Err(_) => return Ok(false),
            Ok(Err(e)) => return Err(anyhow!("Could not read the Modal log launcher output: {e}")),
            Ok(Ok(Some(frame))) => frame,
            Ok(Ok(None)) => {
                let status = child.wait().await?;
                if !status.success() {
                    let stderr = stderr.await.unwrap_or_default();
                    return Err(launcher_error(
                        "logs",
                        status.code(),
                        &String::from_utf8_lossy(&stderr),
                    ));
                }
                return Ok(true);
            }
        };
        if from != point {
            point = from;
            past = 0;
        }
        past += data.len() as u64;
        let seen = replayed.min(data.len() as u64);
        replayed -= seen;
        let fresh = &data[seen as usize..];
        if !fresh.is_empty() {
            sink(fresh);
            resume.from.clone_from(&point);
            resume.kept = past;
        }
    }
}

const TOKEN_CHECK_LIMIT: Duration = Duration::from_secs(60);

pub struct ModalStatus {
    pub modal_importable: bool,
    pub token_configured: bool,
    pub error: Option<String>,
}

pub async fn preflight(
    caller_overrides: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    MODAL_ENV.require_caller_override(caller_overrides)?;
    ensure_env().await?;
    let s = detect().await;
    if !s.modal_importable {
        return Err(anyhow!(
            "The `modal` SDK isn't importable by {} ({}). Remove {} to force a rebuild, or set \
             ORX_MODAL_PYTHON to an interpreter that has it.",
            MODAL_ENV.interpreter(),
            s.error.as_deref().unwrap_or("import modal failed"),
            MODAL_ENV.dir().display()
        ));
    }
    if !s.token_configured {
        return Err(anyhow!(
            "No Modal token configured. Run `modal token new`, or set MODAL_TOKEN_ID and \
             MODAL_TOKEN_SECRET in the process environment or Settings → Environment."
        ));
    }
    launcher_capture(
        &["auth"],
        None,
        Some(system::clock::paced(TOKEN_CHECK_LIMIT)),
        None,
    )
    .await?;
    Ok(())
}

pub fn token_source() -> Option<&'static str> {
    resolve_token().ok().flatten().map(|token| token.source)
}

pub struct ModalToken {
    pub id: String,
    pub secret: String,
    pub source: &'static str,
}

fn token_profile(config: &toml::Table, requested: Option<&str>) -> Result<toml::Table> {
    let active: Vec<_> = config
        .iter()
        .filter(|(_, value)| value.get("active").and_then(toml::Value::as_bool) == Some(true))
        .map(|(name, _)| name.as_str())
        .collect();
    let profile = requested
        .or_else(|| active.first().copied())
        .unwrap_or("default");
    if active.len() > 1 || (config.len() > 1 && active.is_empty() && profile == "default") {
        return Err(anyhow!(
            "Select an active Modal profile with `modal profile activate`."
        ));
    }
    if config.values().any(|value| !value.is_table()) {
        return Err(anyhow!(
            "Modal configuration must contain a table for each profile."
        ));
    }
    Ok(config
        .get(profile)
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default())
}

pub fn resolve_token() -> Result<Option<ModalToken>> {
    let path = std::env::var("MODAL_CONFIG_PATH")
        .ok()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| system::paths::home_dir().map(|home| home.join(".modal.toml")))
        .ok_or_else(|| anyhow!("Could not locate the Modal configuration."))?;
    let config = match std::fs::read_to_string(path) {
        Ok(body) => body.parse::<toml::Table>().map_err(|_| {
            anyhow!("Could not read Modal configuration. Check it with `modal profile list`.")
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(_) => {
            return Err(anyhow!(
                "Could not read Modal configuration. Check file permissions."
            ))
        }
    };
    let requested = std::env::var("MODAL_PROFILE")
        .ok()
        .filter(|p| !p.is_empty());
    let profile = token_profile(&config, requested.as_deref())?;
    let mut source = "modalToml";
    let mut resolve = |key: &str, field: &str| {
        if let Ok(value) = std::env::var(key) {
            source = "env";
            Some(value)
        } else if let Some(value) = system::shell_env::synced_env_var(key) {
            if source != "env" {
                source = "syncedEnv";
            }
            Some(value)
        } else {
            profile
                .get(field)
                .and_then(toml::Value::as_str)
                .map(str::to_string)
        }
    };
    let id = resolve("MODAL_TOKEN_ID", "token_id");
    let secret = resolve("MODAL_TOKEN_SECRET", "token_secret");
    match (id, secret) {
        (Some(id), Some(secret)) if !id.trim().is_empty() && !secret.trim().is_empty() => {
            Ok(Some(ModalToken { id, secret, source }))
        }
        _ => Ok(None),
    }
}

pub async fn detect() -> ModalStatus {
    let token_source = token_source();
    let token_configured = token_source.is_some();
    let mk = |modal_importable, error| ModalStatus {
        modal_importable,
        token_configured,
        error,
    };
    let probe = system::process::tokio_command(MODAL_ENV.interpreter())
        .arg("-c")
        .arg("import modal")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await;
    match probe {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => mk(
            false,
            Some(format!("{} not found on PATH", MODAL_ENV.interpreter())),
        ),
        Err(e) => mk(false, Some(e.to_string())),
        Ok(out) if out.status.success() => mk(true, None),
        Ok(out) => mk(
            false,
            Some(
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .last()
                    .unwrap_or("`import modal` failed")
                    .to_string(),
            ),
        ),
    }
}
