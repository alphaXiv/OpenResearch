use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};

pub const PROTOCOL_VERSION: u32 = 5;
pub const MAX_FRAME_LEN: usize = 8 * 1024 * 1024;
pub const MAX_PAGE_LEN: u64 = 1024 * 1024;
pub const MAX_WAIT_MS: u32 = 30_000;
pub type RunId = String;
pub type Sha = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message<T> {
    pub id: u64,
    pub body: T,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Hello {
        proto: u32,
    },
    Launch(LaunchIntent),
    Inspect {
        run: RunId,
    },
    Changes {
        watch: Vec<(RunId, Summary)>,
        follow_logs: Vec<RunId>,
        wait_ms: u32,
    },
    ReadSignals {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        terminal: bool,
        run: RunId,
        generation: String,
        revision: u64,
        offset: u64,
        length: u64,
    },
    ConfigureSignals {
        run: RunId,
        config: String,
    },
    ReadLog {
        target: LogTarget,
        file: LogFile,
        ident: Option<FileIdent>,
        range: ByteRange,
        #[serde(
            serialize_with = "bytes::serialize_optional",
            deserialize_with = "bytes::deserialize_optional"
        )]
        anchor: Option<[u8; 64]>,
    },
    Cancel {
        run: RunId,
    },
    Cleanup {
        run: RunId,
    },
    Exec {
        command: String,
        #[serde(with = "bytes")]
        stdin: Vec<u8>,
        timeout_ms: u32,
    },
    HasBlob {
        sha: Sha,
        len: u64,
    },
    PinSource {
        run: RunId,
        sha: Sha,
    },
    PutBlob {
        sha: Sha,
        offset: u64,
        #[serde(with = "bytes")]
        bytes: Vec<u8>,
    },
    PbsSubmit {
        intent: LaunchIntent,
        config: PbsConfig,
    },
    PbsQueue {
        names: Vec<RunId>,
    },
    SlurmSubmit {
        intent: LaunchIntent,
        directives: String,
    },
    SlurmQueue {
        names: Vec<RunId>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Response {
    Hello {
        proto: u32,
        binary_sha: Sha,
        boot_id: String,
        os: String,
        arch: String,
        kernel: String,
    },
    Launch {
        summary: Summary,
    },
    Inspect {
        summary: Summary,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered_at: Option<i64>,
    },
    Changes {
        runs: Vec<(RunId, Summary)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered_at: Option<i64>,
    },
    ReadSignals {
        page: SignalsPage,
    },
    ConfigureSignals,
    ReadLog {
        page: LogPage,
    },
    Cancel {
        outcome: CancelAck,
    },
    Cleanup {
        outcome: CleanupAck,
    },
    Exec {
        result: ExecResult,
    },
    HasBlob {
        present: bool,
    },
    PinSource {
        pinned: bool,
    },
    PutBlob {
        len: u64,
    },
    PbsSubmit {
        job: String,
    },
    PbsQueue {
        jobs: Vec<SlurmJob>,
    },
    SlurmSubmit {
        job: String,
    },
    SlurmQueue {
        jobs: Vec<SlurmJob>,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    Conflict,
    NotFound,
    Unsupported,
    Busy,
    Io,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogFile {
    Log,
    Notify,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LogTarget {
    Run(RunId),
    Dir(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct FileIdent {
    pub dev: u64,
    pub ino: u64,
}

impl From<FileIdent> for String {
    fn from(ident: FileIdent) -> Self {
        format!("{}-{}", ident.dev, ident.ino)
    }
}

impl TryFrom<String> for FileIdent {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        let (dev, ino) = text.split_once('-').ok_or("invalid log identity")?;
        Ok(Self {
            dev: dev.parse().map_err(|_| "invalid log identity")?,
            ino: ino.parse().map_err(|_| "invalid log identity")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogInfo {
    pub ident: FileIdent,
    pub len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LogPage {
    Data {
        len: Option<u64>,
        ident: FileIdent,
        start: u64,
        #[serde(rename = "data", with = "bytes")]
        bytes: Vec<u8>,
        eof: bool,
    },
    Reset {
        info: Option<LogInfo>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub node: String,
    pub boot_id: String,
    pub pid: u32,
    pub starttime: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Survivor {
    pub pid: u32,
    pub starttime: u64,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CancelOutcome {
    Verified,
    Survivors,
    Unverifiable { unreadable: Vec<u32> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    Exited,
    Cancelled,
    SpawnFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelAck {
    Accepted,
    NotRunning,
    WrapperGone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupAck {
    Accepted,
    NothingLingering,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResult {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    #[serde(with = "bytes")]
    pub stdout: Vec<u8>,
    #[serde(with = "bytes")]
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitReceipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub reason: ExitReason,
    pub processes: Vec<Survivor>,
    pub outcome: CancelOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessOutcome {
    pub processes: Vec<Survivor>,
    pub outcome: CancelOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum RunState {
    Missing,
    Staging,
    Starting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Running,
    Exited {
        receipt: ExitReceipt,
    },
    Failed {
        reason: String,
    },
    Lost {
        reason: String,
    },
    Cancelled {
        reason: String,
    },
    Unreconciled {
        detail: String,
    },
    InvalidData {
        detail: String,
    },
    Unreachable {
        cause: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signals: Option<SignalsSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    pub state: RunState,
    pub log_len: Option<u64>,
    pub notify_len: u64,
    pub cleanup: Option<ProcessOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalsSummary {
    pub generation: String,
    pub revision: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignalsPage {
    Reset {
        summary: SignalsSummary,
        answered_at: i64,
    },
    Data {
        generation: String,
        revision: u64,
        offset: u64,
        total: u64,
        #[serde(with = "bytes")]
        bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchIntent {
    pub run: RunId,
    pub digest: Sha,
    pub run_sh: String,
    pub env: BTreeMap<String, String>,
    pub source: Option<Sha>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_sh: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PbsConfig {
    pub resource: String,
    pub walltime: String,
    pub image: String,
    pub data_dir: String,
    pub code_dir: String,
    pub shm_gb: u32,
}

impl PbsConfig {
    pub fn validate(&self, root: &str, command: &str) -> Result<(), String> {
        if !matches!(
            self.resource.as_str(),
            "1:S"
                | "2:D"
                | "4:Q"
                | "8:E"
                | "1:s"
                | "2:d"
                | "4:q"
                | "8:e"
                | "8:V"
                | "1:G"
                | "8:H"
                | "1:A"
                | "2:B"
                | "4:C"
                | "8:F"
                | "1:a"
                | "2:b"
                | "4:c"
                | "8:f"
                | "1:J"
                | "8:K"
        ) {
            return Err(format!("Unsupported PBS resource {}", self.resource));
        }
        let parts = self.walltime.split(':').collect::<Vec<_>>();
        if parts.len() != 3
            || parts
                .iter()
                .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
            || parts[0].parse::<u32>().is_err()
            || parts[1..].iter().any(|s| s.len() != 2 || *s > "59")
            || parts.iter().all(|s| s.bytes().all(|b| b == b'0'))
        {
            return Err(format!("Invalid PBS walltime {}", self.walltime));
        }
        for path in [self.data_dir.as_str(), self.code_dir.as_str(), root] {
            if !path.starts_with('/')
                || path.split('/').skip(1).any(|s| {
                    s.is_empty()
                        || s == "."
                        || s == ".."
                        || !s
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                })
                || path.matches('/').count() < 2
                || path.starts_with("/gpub/temp")
            {
                return Err(format!(
                    "Use a private absolute PBS directory instead of {path}"
                ));
            }
        }
        if !std::path::Path::new(root).starts_with(&self.data_dir) {
            return Err(format!(
                "PBS run directory {root} must be under {}",
                self.data_dir
            ));
        }
        if self.image.is_empty()
            || self.image.starts_with('-')
            || !self
                .image
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./:-".contains(&b))
        {
            return Err("Invalid PBS container image".into());
        }
        if self.shm_gb == 0 || self.shm_gb > 252 {
            return Err("Invalid shared memory size for PBS".into());
        }
        if command.contains("CUDA_VISIBLE_DEVICES") || command.contains("/gpub/temp") {
            return Err(
                "Remove CUDA_VISIBLE_DEVICES overrides and /gpub/temp paths from the PBS command"
                    .into(),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlurmJob {
    pub run: RunId,
    pub job: String,
    pub state: String,
    pub summary: Summary,
}

pub fn read_frame<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<Option<T>> {
    let mut header = [0; 4];
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    reader.read_exact(&mut header[1..])?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid frame length",
        ));
    }
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub fn write_frame<T: Serialize>(writer: &mut impl Write, value: &T) -> io::Result<()> {
    let payload = serde_json::to_vec(value).map_err(io::Error::other)?;
    if payload.len() > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame too large",
        ));
    }
    writer.write_all(&(payload.len() as u32).to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

mod bytes {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, T: AsRef<[u8]>>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        STANDARD.encode(value).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: TryFrom<Vec<u8>>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        let value = String::deserialize(deserializer)?;
        let bytes = STANDARD.decode(value).map_err(serde::de::Error::custom)?;
        T::try_from(bytes).map_err(|_| serde::de::Error::custom("invalid byte field length"))
    }

    pub fn serialize_optional<S: Serializer>(
        value: &Option<[u8; 64]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value
            .as_ref()
            .map(|bytes| STANDARD.encode(bytes))
            .serialize(serializer)
    }

    pub fn deserialize_optional<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<[u8; 64]>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|value| {
                let bytes = STANDARD.decode(value).map_err(serde::de::Error::custom)?;
                bytes
                    .try_into()
                    .map_err(|_| serde::de::Error::custom("anchor must contain 64 bytes"))
            })
            .transpose()
    }
}
