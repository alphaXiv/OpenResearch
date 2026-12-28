use std::collections::BTreeMap;

use axum::body::Bytes;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientFrame {
    Hello,
    Subscribe {
        id: u64,
        machine: String,
        #[serde(default)]
        prefixes: bool,
    },
    Request {
        id: u64,
        method: String,
        path: String,
        headers: BTreeMap<String, String>,
        body: Option<String>,
        #[serde(default)]
        keep: bool,
        upload: Option<String>,
    },
    Unsubscribe {
        id: u64,
    },
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerFrame {
    Hello {
        #[serde(default)]
        requests: bool,
    },
    Ready {
        id: u64,
    },
    Down {
        id: u64,
    },
    Event {
        id: u64,
        event: String,
        #[schemars(with = "serde_json::Value")]
        data: Box<RawValue>,
    },
    Progress {
        id: u64,
        loaded: u64,
    },
    Response {
        id: u64,
        status: u16,
        headers: BTreeMap<String, String>,
    },
    #[serde(skip)]
    Content {
        id: u64,
        content: Vec<Bytes>,
    },
}
