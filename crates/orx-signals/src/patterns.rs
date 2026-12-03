#![expect(
    clippy::expect_used,
    reason = "ORX-872: not yet cleaned; remove when this file is migrated"
)]
#![deny(
    clippy::unwrap_used,
    reason = "ORX-872: keeps the parent module's #![expect] off this clean file"
)]

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;

const MAX_PATTERNS: usize = 16;
const MAX_REGEX: usize = 4096;
const MAX_GROUPS: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pattern {
    pub regex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default)]
    pub patterns: Vec<Pattern>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Config {
    pub fn hash(&self) -> String {
        use sha2::{Digest, Sha256};
        if self.patterns.is_empty() {
            return crate::DEFAULT_CONFIG_HASH.into();
        }
        let text = serde_json::to_string(&self.patterns).expect("patterns serialize");
        format!("sha256:{:x}", Sha256::digest(text.as_bytes()))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PatternError {
    pub index: usize,
    pub column: Option<usize>,
    pub reason: String,
}

struct Compiled {
    regex: regex::Regex,
    pattern: Pattern,
}

pub struct Patterns {
    hash: String,
    list: Vec<Compiled>,
}

impl std::fmt::Debug for Patterns {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Patterns({})", self.hash)
    }
}

impl PartialEq for Patterns {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
    }
}

fn identifier_field(index: usize, field: &str, value: &Option<String>) -> Result<(), PatternError> {
    match value {
        Some(value) if value.is_empty() || value.len() > 128 => Err(PatternError {
            index,
            column: None,
            reason: format!("{field} must be 1 to 128 characters"),
        }),
        Some(value) if field == "row" && !crate::identifier(value) => Err(PatternError {
            index,
            column: None,
            reason: format!("row \"{value}\" is not a name: use letters, digits and _"),
        }),
        _ => Ok(()),
    }
}

impl Patterns {
    pub fn compile(config: &Config) -> Result<Self, PatternError> {
        if config.patterns.len() > MAX_PATTERNS {
            return Err(PatternError {
                index: MAX_PATTERNS,
                column: None,
                reason: format!("at most {MAX_PATTERNS} patterns"),
            });
        }
        let mut list = Vec::new();
        for (index, pattern) in config.patterns.iter().enumerate() {
            let fail = |column, reason: String| PatternError {
                index,
                column,
                reason,
            };
            if pattern.regex.len() > MAX_REGEX {
                return Err(fail(None, format!("a regex is at most {MAX_REGEX} bytes")));
            }
            let regex = regex::RegexBuilder::new(&pattern.regex)
                .size_limit(256 * 1024)
                .dfa_size_limit(256 * 1024)
                .build()
                .map_err(|error| {
                    let text = error.to_string();
                    let lines: Vec<&str> = text.lines().collect();
                    let column = lines
                        .iter()
                        .find(|line| {
                            let marks = line.trim();
                            !marks.is_empty() && marks.chars().all(|c| c == '^' || c == '-')
                        })
                        .and_then(|line| line.find('^'))
                        .map(|at| at.saturating_sub(4) + 1);
                    let reason = lines
                        .iter()
                        .find_map(|line| line.strip_prefix("error: "))
                        .unwrap_or(&text);
                    fail(column, reason.to_owned())
                })?;
            if regex.captures_len() > MAX_GROUPS + 1 {
                return Err(fail(
                    None,
                    format!("a regex has at most {MAX_GROUPS} groups"),
                ));
            }
            let names: Vec<&str> = regex.capture_names().flatten().collect();
            if let Some(name) = names.iter().find(|name| !crate::identifier(name)) {
                return Err(fail(
                    None,
                    format!("group \"{name}\" is not a name: use letters, digits and _"),
                ));
            }
            if names.contains(&"name") != names.contains(&"value") {
                return Err(fail(
                    None,
                    "groups name and value go together: the log names the signal and gives its value".into(),
                ));
            }
            identifier_field(index, "phase", &pattern.phase)?;
            identifier_field(index, "unit", &pattern.unit)?;
            identifier_field(index, "row", &pattern.row)?;
            list.push(Compiled {
                regex,
                pattern: pattern.clone(),
            });
        }
        Ok(Self {
            hash: config.hash(),
            list,
        })
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn regexes(&self) -> Vec<&str> {
        self.list.iter().map(|c| c.pattern.regex.as_str()).collect()
    }

    pub fn named_outputs(&self) -> impl Iterator<Item = (Option<&str>, Vec<&str>)> {
        self.list.iter().filter_map(|compiled| {
            let row = compiled.pattern.row.as_deref();
            if row.is_none()
                && compiled
                    .regex
                    .capture_names()
                    .flatten()
                    .any(|name| name == "row")
            {
                return None;
            }
            let measures = compiled.regex.capture_names().flatten().filter(|name| {
                !matches!(
                    *name,
                    "phase" | "unit" | "row" | "step" | "of" | "t" | "spend" | "name" | "value"
                )
            });
            Some((row, measures.collect()))
        })
    }

    pub fn reads_row(&self, line: &str) -> bool {
        !line.contains("::orx::")
            && self.record(line).is_some_and(|(_, record)| {
                record
                    .get("row")
                    .and_then(Value::as_str)
                    .is_some_and(crate::identifier)
            })
    }

    pub(crate) fn record(&self, line: &str) -> Option<(usize, Map<String, Value>)> {
        self.list.iter().enumerate().find_map(|(index, compiled)| {
            let captures = compiled.regex.captures(line)?;
            let mut record = Map::new();
            let fixed = &compiled.pattern;
            for (key, value) in [
                ("phase", &fixed.phase),
                ("unit", &fixed.unit),
                ("row", &fixed.row),
            ] {
                if let Some(value) = value {
                    record.insert(key.into(), Value::from(value.as_str()));
                }
            }
            let mut measures = Map::new();
            for name in compiled.regex.capture_names().flatten() {
                let Some(text) = captures.name(name).map(|m| m.as_str()) else {
                    continue;
                };
                match name {
                    "phase" | "unit" | "row" => {
                        record.insert(name.into(), Value::from(text.trim()));
                    }
                    "step" | "of" | "t" | "spend" => {
                        record.insert(name.into(), lexeme(text));
                    }
                    "value" => {}
                    "name" => {
                        if let Some(value) = captures.name("value") {
                            measures.insert(text.trim().into(), lexeme(value.as_str()));
                        }
                    }
                    _ => {
                        measures.insert(name.into(), lexeme(text));
                    }
                }
            }
            if !measures.is_empty() {
                record.insert("m".into(), Value::Object(measures));
            }
            Some((index, record))
        })
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

fn lexeme(text: &str) -> Value {
    let text = text.trim();
    match text.to_ascii_lowercase().as_str() {
        "nan" | "+nan" | "-nan" => return Value::from("NaN"),
        "inf" | "+inf" | "infinity" | "+infinity" => return Value::from("Infinity"),
        "-inf" | "-infinity" => return Value::from("-Infinity"),
        _ => {}
    }
    text.parse::<f64>()
        .ok()
        .and_then(Number::from_f64)
        .map_or_else(|| Value::from(text), Value::Number)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tally {
    pub entries: u64,
    pub hits: Vec<Hit>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hit {
    pub matched: u64,
    pub first: Option<(u64, String)>,
}
