use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const CONTROL_PROTOCOL: u32 = 2;
pub const HOST_MARKER: &str = "ORX_REMOTE_HOST=";
pub const ATTACHED_MARKER: &str = "ORX_REMOTE_ATTACHED=1";
pub const HOST_NOT_RESPONDING: &str = "The persistent OpenResearch host is not responding.";
pub const RESTART_REFUSED: &str = "OpenResearch can't restart yet:";

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct RestartReq {
    pub stop_agents: bool,
    pub stop_sessions: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDescriptor {
    pub instance_id: String,
    #[serde(default)]
    pub restarting_until: Option<u64>,
    pub hostname: String,
    pub port: u16,
    pub version: String,
    #[serde(default)]
    pub build_id: Option<String>,
    #[serde(default)]
    pub dashboard_protocol: u32,
    #[serde(default)]
    pub control_protocol: u32,
    #[serde(default)]
    pub applies_staged_updates: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StopPreview {
    pub active_turn_count: usize,
    pub queued_message_count: usize,
    pub pending_permission_count: usize,
    pub active_run_count: usize,
    pub attachment_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StopRequest {
    pub expected_instance_id: String,
    pub expected_preview: StopPreview,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ControlRequest {
    Status,
    Restart {
        expected_instance_id: String,
        binary: PathBuf,
        #[serde(default)]
        required_dashboard_protocol: Option<u32>,
        #[serde(default)]
        update_channel: Option<String>,
        #[serde(default)]
        requester_version: Option<String>,
        #[serde(default)]
        requester_build_id: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        legacy_fallback: bool,
        #[serde(default)]
        stops: RestartReq,
    },
    Attach {
        expected_instance_id: String,
        token: String,
    },
    Stop {
        expected_instance_id: String,
        expected_preview: StopPreview,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        legacy_fallback: bool,
    },
    HandOff {
        expected_instance_id: String,
        version: String,
        #[serde(default)]
        build_id: Option<String>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ControlResponse {
    Status {
        descriptor: HostDescriptor,
        preview: StopPreview,
    },
    Stopping {
        descriptor: HostDescriptor,
    },
    HandingOff {
        descriptor: HostDescriptor,
    },
    Attached {
        descriptor: HostDescriptor,
    },
    Conflict {
        error: String,
        descriptor: HostDescriptor,
        preview: StopPreview,
    },
    Accepted,
    Error {
        error: String,
    },
}
