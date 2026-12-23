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
    Hello,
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
}
