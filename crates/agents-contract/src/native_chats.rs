use std::path::PathBuf;

use serde_json::Value;

use system::error::Result;

pub struct NativeChat {
    pub harness: crate::Harness,
    pub native_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at: i64,
}

pub struct NativeMessage {
    pub role: &'static str,
    pub text: String,
    pub created_at: i64,
}

pub struct NativeSource {
    pub updated_at: i64,
    pub native_id: String,
    pub describe: Box<dyn FnOnce() -> Option<NativeChat>>,
}

pub trait NativeChats: Sync {
    fn sources(&self) -> Vec<NativeSource>;

    fn session(&self, native_id: &str) -> Result<Option<PathBuf>>;

    fn message(&self, record: &Value) -> Option<NativeMessage>;

    fn model(
        &self,
        catalog: &Value,
        profile: Option<&str>,
        native_id: &str,
    ) -> Result<Option<String>>;
}
