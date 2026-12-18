use serde::Serialize;

pub const SOURCE_IDLE_MINUTES: i64 = 60;

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshHostTest {
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub host: String,
    pub reachable: bool,
    pub tools_found: bool,
    pub missing_tools: Vec<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub error: Option<String>,
    pub tested_at: i64,
}
