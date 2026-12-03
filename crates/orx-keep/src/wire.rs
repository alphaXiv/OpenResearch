#![expect(
    clippy::expect_used,
    reason = "ORX-872: not yet cleaned; remove when this file is migrated"
)]

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const PROTOCOL: u32 = 1;
pub const MAX_FRAME: usize = 16 << 20;
pub const MAX_OUTPUT: usize = 64 << 10;

pub const LOCK_FILE: &str = "keeper.lock";
pub const ENDPOINT_FILE: &str = "endpoint.json";
pub const EXIT_FILE: &str = "exit.json";
pub const OWNER_FILE: &str = "owner.json";
pub const LOG_FILE: &str = "keeper.log";

pub mod kind {
    pub const HELLO: u8 = 0x01;
    pub const INPUT: u8 = 0x02;
    pub const ACK: u8 = 0x03;
    pub const CONTROL: u8 = 0x04;
    pub const WELCOME: u8 = 0x81;
    pub const OUTPUT: u8 = 0x82;
    pub const EXIT: u8 = 0x83;
    pub const REFUSED: u8 = 0x84;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spec {
    pub protocol: u32,
    pub token: String,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, Option<String>)>,
    #[serde(default)]
    pub env_clear: bool,
    pub cwd: Option<String>,
    pub stdio: Stdio,
    pub retain: Retain,
    pub orphan_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Stdio {
    Pipes { stderr: Option<String> },
    Pty { cols: u16, rows: u16 },
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Retain {
    Unacked { limit: u64 },
    Tail { bytes: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub protocol: u32,
    pub port: u16,
    pub token: String,
    pub keeper_pid: u32,
    pub child_pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub finished_at: u64,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unfinished_output: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub protocol: u32,
    pub token: String,
    pub from: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Welcome {
    pub protocol: u32,
    pub child_pid: u32,
    pub start: u64,
    pub next: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refused {
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Control {
    Resize {
        cols: u16,
        rows: u16,
    },
    Signal {
        signal: Signal,
    },
    CloseStdin,
    Stop,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Signal {
    Interrupt,
    Terminate,
    Kill,
    #[serde(other)]
    Unknown,
}

pub fn write_frame(writer: &mut impl Write, kind: u8, body: &[u8]) -> io::Result<()> {
    let len = u32::try_from(body.len() + 1)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    let mut frame = Vec::with_capacity(body.len() + 5);
    frame.extend_from_slice(&len.to_le_bytes());
    frame.push(kind);
    frame.extend_from_slice(body);
    writer.write_all(&frame)
}

pub fn read_frame(reader: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut len = [0; 4];
    reader.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame length {len} out of range"),
        ));
    }
    let mut frame = vec![0; len];
    reader.read_exact(&mut frame)?;
    let kind = frame.remove(0);
    Ok((kind, frame))
}

pub fn output_body(offset: u64, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 8);
    body.extend_from_slice(&offset.to_le_bytes());
    body.extend_from_slice(bytes);
    body
}

pub fn split_offset(body: &[u8]) -> io::Result<(u64, &[u8])> {
    let (offset, rest) = body
        .split_first_chunk::<8>()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame lacks its offset"))?;
    Ok((u64::from_le_bytes(*offset), rest))
}

pub fn json<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).expect("keeper wire types serialize")
}

pub fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> io::Result<T> {
    serde_json::from_slice(body).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
