use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use diesel::deserialize::{self, FromSql, FromSqlRow};
use diesel::expression::AsExpression;
use diesel::serialize::{self, IsNull, Output, ToSql};
use diesel::sql_types::Text;
use diesel::sqlite::{Sqlite, SqliteValue};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

const ACP_PREFIX: &str = "acp:";

#[derive(Debug, Clone, PartialEq, Eq, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = Text)]
pub enum Harness {
    ClaudeCode,
    Codex,
    OpenCode,
    Cursor,
    Antigravity,
    Acp(String),
    Unknown(String),
}

#[derive(Debug, Clone, Copy, Serialize, schemars::JsonSchema)]
enum BuiltinHarness {
    #[serde(rename = "claude-code")]
    ClaudeCode,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(rename = "cursor")]
    Cursor,
    #[serde(rename = "antigravity")]
    Antigravity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownHarness(String);

impl fmt::Display for UnknownHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unknown agent `{}`: use claude-code, codex, opencode, cursor, antigravity, or an ACP \
             agent's acp: id",
            self.0
        )
    }
}

impl std::error::Error for UnknownHarness {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewerHarness(String);

impl fmt::Display for NewerHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "This version of OpenResearch doesn't know the agent `{}`, which a newer version \
             saved. Update OpenResearch to use it.",
            self.0
        )
    }
}

impl std::error::Error for NewerHarness {}

impl Harness {
    pub const BUILTIN: [Harness; 5] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::OpenCode,
        Harness::Cursor,
        Harness::Antigravity,
    ];

    pub fn acp(id: impl Into<String>) -> Self {
        Self::Acp(id.into())
    }

    pub fn is_acp(&self) -> bool {
        matches!(self, Self::Acp(_))
    }

    pub fn stored(id: &str) -> Self {
        id.parse()
            .unwrap_or_else(|UnknownHarness(id)| Self::Unknown(id))
    }

    pub fn known(&self) -> Result<&Self, NewerHarness> {
        match self {
            Self::Unknown(id) => Err(NewerHarness(id.clone())),
            known => Ok(known),
        }
    }

    pub fn requested(&self) -> Result<&Self, UnknownHarness> {
        match self {
            Self::Unknown(id) => Err(UnknownHarness(id.clone())),
            known => Ok(known),
        }
    }

    fn builtin(&self) -> Option<BuiltinHarness> {
        Some(match self {
            Self::ClaudeCode => BuiltinHarness::ClaudeCode,
            Self::Codex => BuiltinHarness::Codex,
            Self::OpenCode => BuiltinHarness::OpenCode,
            Self::Cursor => BuiltinHarness::Cursor,
            Self::Antigravity => BuiltinHarness::Antigravity,
            Self::Acp(_) | Self::Unknown(_) => return None,
        })
    }

    fn id(&self) -> Cow<'_, str> {
        Cow::Borrowed(match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
            Self::Acp(id) => return Cow::Owned(format!("{ACP_PREFIX}{id}")),
            Self::Unknown(id) => id,
        })
    }
}

impl FromStr for Harness {
    type Err = UnknownHarness;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        if let Some(acp) = id.strip_prefix(ACP_PREFIX).filter(|acp| !acp.is_empty()) {
            return Ok(Self::Acp(acp.to_owned()));
        }
        Self::BUILTIN
            .into_iter()
            .find(|harness| harness.id() == id)
            .ok_or_else(|| UnknownHarness(id.to_owned()))
    }
}

impl fmt::Display for Harness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id())
    }
}

impl PartialOrd for Harness {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Harness {
    fn cmp(&self, other: &Self) -> Ordering {
        self.id().cmp(&other.id())
    }
}

impl Serialize for Harness {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.builtin() {
            Some(builtin) => builtin.serialize(serializer),
            None => serializer.serialize_str(&self.id()),
        }
    }
}

impl<'de> Deserialize<'de> for Harness {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::stored(&Cow::<'de, str>::deserialize(deserializer)?))
    }
}

impl schemars::JsonSchema for Harness {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("HarnessId")
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let builtin = generator.subschema_for::<BuiltinHarness>();
        schemars::json_schema!({
            "anyOf": [
                builtin,
                { "type": "string", "pattern": "^acp:" },
                { "type": "string", "description": "An agent saved by a newer version of OpenResearch" }
            ]
        })
    }
}

impl ToSql<Text, Sqlite> for Harness {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Sqlite>) -> serialize::Result {
        out.set_value(self.to_string());
        Ok(IsNull::No)
    }
}

impl FromSql<Text, Sqlite> for Harness {
    fn from_sql(value: SqliteValue<'_, '_, '_>) -> deserialize::Result<Self> {
        Ok(Self::stored(&<String as FromSql<Text, Sqlite>>::from_sql(
            value,
        )?))
    }
}
