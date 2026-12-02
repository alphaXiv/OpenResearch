//! Model-first routing for delegated chats.
//!
//! An agent names a versioned model (`claude-opus-5.5`); orx finds every way
//! the user can run it — a route is one harness plus that harness's own model
//! id — and picks one by a default order unless the caller names a route.
//! The same model is spelled differently per route (`opus[1m]`,
//! `openrouter/anthropic/claude-opus-5.5`, `opencode/claude-opus-5-5`), so
//! routes are joined on a canonical id derived from each native id.

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub profile: Option<String>,
    /// What the agent names: the OpenCode provider, else the harness id.
    pub name: String,
    pub harness: String,
    /// The harness's own model id, stored as the chat's model.
    pub model: String,
    pub free: bool,
    /// The effort levels this route takes, as the chat's reasoning level.
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    /// Default order first.
    pub routes: Vec<Route>,
}

/// Aggregators resell other providers' models and come last by default.
const AGGREGATORS: &[&str] = &["openrouter"];

/// The prefix openresearch.sh gives every endpoint its model feed hosts, which OpenCode runs as a provider.
pub const HOSTED_PROVIDER_PREFIX: &str = "openresearch-";

/// Whether a native model id is served by an endpoint the model feed hosts.
pub fn hosted(id: &str) -> bool {
    id.split_once('/')
        .is_some_and(|(provider, _)| provider.starts_with(HOSTED_PROVIDER_PREFIX))
}

/// Whether a native model id names a free tier (`opencode/…-free`, OpenRouter's `…:free`) or a model the feed
/// hosts, which are free whatever the endpoint calls them.
pub fn free(id: &str) -> bool {
    id.ends_with("-free") || id.ends_with(":free") || hosted(id)
}

/// The provider-neutral id of a native model id: vendor prefixes, dated
/// snapshots, free-tier and context suffixes are route properties, and version
/// digits join with `.` whichever separator the route used.
pub fn canonical(id: &str) -> String {
    let id = id.rsplit('/').next().unwrap_or(id);
    let id = id
        .split('[')
        .next()
        .unwrap_or(id)
        .trim()
        .to_ascii_lowercase();
    let id = id.strip_suffix(":free").unwrap_or(&id);
    let mut parts: Vec<&str> = id.split('-').collect();
    if parts.len() > 1 && parts.last() == Some(&"free") {
        parts.pop();
    }
    let snapshot = |part: &&str| part.len() >= 4 && part.bytes().all(|b| b.is_ascii_digit());
    if parts.len() > 1 && parts.last().is_some_and(snapshot) {
        parts.pop();
    }
    let mut joined: Vec<String> = Vec::new();
    for part in parts {
        let numeric = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        match joined.last_mut() {
            Some(version)
                if numeric
                    && version.starts_with(|c: char| c.is_ascii_digit())
                    && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') =>
            {
                version.push('.');
                version.push_str(part);
            }
            _ => joined.push(part.to_string()),
        }
    }
    joined.join("-")
}

/// Effort words in rising order, as Cursor and Antigravity spell them into model ids.
const EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];
/// Claude's tiers: a name that spells one is Claude's.
const CLAUDE_TIERS: &[&str] = &["mythos", "fable", "opus", "sonnet", "haiku"];
/// Words a lab reuses across versions, so a newer version of any of them makes an older one old.
const TIER_WORDS: &[&str] = &[
    "flash",
    "pro",
    "max",
    "plus",
    "mini",
    "nano",
    "lite",
    "air",
    "turbo",
    "ultra",
    "fast",
    "instant",
    "preview",
    "exp",
    "chat",
    "instruct",
    "thinking",
    "reasoning",
    "reasoner",
];

/// Speed tiers catalogs list as models of their own, slowest first.
const SPEEDS: &[&str] = &["flex", "fast", "ultrafast"];

/// What an offer adds to its model: Cursor's and Antigravity's effort, any catalog's speed and thinking tiers, Claude
/// Code's long context.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variant {
    pub effort: Option<String>,
    /// One of [`SPEEDS`]; none for the standard tier.
    pub speed: Option<String>,
    pub thinking: bool,
    pub context: Option<String>,
}

impl Serialize for Variant {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut variant = serializer.serialize_struct("Variant", 5)?;
        variant.serialize_field("effort", &self.effort)?;
        variant.serialize_field("speed", &self.speed)?;
        // What dashboards from before `speed` read.
        variant.serialize_field("fast", &(self.speed.as_deref() == Some("fast")))?;
        variant.serialize_field("thinking", &self.thinking)?;
        variant.serialize_field("context", &self.context)?;
        variant.end()
    }
}

/// One catalog entry read as a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelName {
    /// The same for one model in every agent's catalog, `:free` added for its free tier: what the picker groups and
    /// Settings hides by.
    pub key: String,
    /// `key` without its version or free tier: what a favorite stars.
    pub family: String,
    /// `family` without tier words a lab reuses across versions.
    pub series: String,
    pub version: Option<Vec<u64>>,
    /// The catalog's name without variant words, dates or asides.
    pub label: String,
    pub variant: Variant,
    /// How far the catalog's name is from its model's plain variant; the lowest runs by default.
    pub variant_rank: usize,
    /// A moving alias (`mistral-large-latest`) whose catalog also lists the versions it moves between, so pickers
    /// leave it out.
    pub superseded: bool,
}

/// Cursor and Antigravity list each effort, speed and thinking mode as a model of its own.
fn spells_variants(harness: &str) -> bool {
    matches!(harness, "cursor" | "antigravity")
}

fn is_version(word: &str) -> bool {
    word.split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

fn is_date(word: &str) -> bool {
    matches!(word.len(), 4 | 8) && word.bytes().all(|b| b.is_ascii_digit())
}

/// `1m`, `200k`: a context window.
fn is_context(word: &str) -> bool {
    word.len() > 1
        && matches!(word.as_bytes()[word.len() - 1], b'm' | b'k')
        && word[..word.len() - 1].bytes().all(|b| b.is_ascii_digit())
}

/// `35b`, `a3b`: a parameter count.
fn is_size(word: &str) -> bool {
    let digits = word
        .strip_suffix('b')
        .map(|rest| rest.strip_prefix(['a', 'e']).unwrap_or(rest));
    digits.is_some_and(|digits| {
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
        [whole, fraction]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// A lowercase token's words: a version split from the word it's glued to (`qwen3.8`, `k3`), a size kept whole (`a3b`).
fn token_words(token: &str) -> Vec<String> {
    let bytes = token.as_bytes();
    let mut words = vec![String::new()];
    for (index, ch) in token.char_indices() {
        let byte = bytes[index];
        let glued = index > 0 && byte.is_ascii_digit() && bytes[index - 1].is_ascii_lowercase();
        if glued {
            let digits = |from: usize| {
                from + bytes[from..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count()
            };
            let mut end = digits(index);
            if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
                end = digits(end + 1);
            }
            let size = bytes.get(end) == Some(&b'b')
                && !bytes
                    .get(end + 1)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
            if !size {
                words.push(String::new());
            }
        }
        words.last_mut().unwrap().push(ch);
    }
    words
}

/// A name read word by word: the words a label keeps and the words a key is made of.
#[derive(Default)]
struct Reading {
    kept: Vec<String>,
    keys: Vec<String>,
    variant_words: usize,
}

fn read(name: &str, spells: bool, variant: &mut Variant) -> Reading {
    let mut reading = Reading::default();
    let mut seen_version = false;
    for word in name.split_whitespace() {
        let lower = word.to_lowercase();
        if spells
            && (EFFORTS.contains(&lower.as_str())
                || SPEEDS.contains(&lower.as_str())
                || matches!(lower.as_str(), "extra" | "thinking" | "no")
                || is_context(&lower))
        {
            if is_context(&lower) {
                variant.context = Some(lower);
            } else if SPEEDS.contains(&lower.as_str()) {
                variant.speed.get_or_insert(lower);
            } else if lower == "thinking" {
                variant.thinking = true;
            }
            reading.variant_words += 1;
            continue;
        }
        if seen_version && is_date(&lower) {
            continue;
        }
        reading.kept.push(word.to_string());
        // `5-5` spells `5.5`.
        let mut joins = false;
        for token in lower.split(['-', '_']).filter(|token| !token.is_empty()) {
            if seen_version && is_date(token) {
                continue;
            }
            if joins && token.bytes().all(|b| b.is_ascii_digit()) {
                let version = reading.keys.last_mut().unwrap();
                version.push('.');
                version.push_str(token);
                continue;
            }
            let words = token_words(token);
            seen_version |= words.iter().any(|word| is_version(word));
            joins = is_version(token);
            reading.keys.extend(words);
        }
    }
    reading
}

/// `id` without the effort, speed and thinking words Cursor and Antigravity spell into it, so usage names the model
/// the way other agents report it.
pub fn without_variant<'a>(harness: &str, id: &'a str) -> &'a str {
    match id_variant(harness, id).1 {
        0 => id,
        kept => id
            .match_indices('-')
            .nth(kept - 1)
            .map_or(id, |(at, _)| &id[..at]),
    }
}

/// The variant `id` spells and how many of its `-` parts name the model.
fn id_variant(harness: &str, id: &str) -> (Variant, usize) {
    let mut variant = Variant::default();
    let all = id.split('-').count();
    if harness == "claude-code" {
        variant.context = id
            .strip_suffix(']')
            .and_then(|rest| rest.rsplit_once('['))
            .map(|(_, context)| context.to_ascii_lowercase())
            .filter(|context| is_context(context));
        return (variant, all);
    }
    if !spells_variants(harness) {
        return (variant, all);
    }
    let lower = id.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('-').collect();
    while parts.len() > 1 {
        match *parts.last().unwrap() {
            speed if SPEEDS.contains(&speed) && variant.speed.is_none() => {
                variant.speed = Some(speed.to_string())
            }
            "thinking" => variant.thinking = true,
            effort if EFFORTS.contains(&effort) && variant.effort.is_none() => {
                let extra = effort == "high" && parts[parts.len() - 2] == "extra";
                if extra {
                    parts.pop();
                }
                variant.effort = Some(if extra { "xhigh" } else { effort }.to_string());
            }
            _ => break,
        }
        parts.pop();
    }
    (variant, parts.len())
}

/// `name` less the account a second key names after ` · `, `[1m]`, `(asides)`, `with 1M context`, zero-width
/// spaces, and the word `free` when the model is a free tier.
fn plain_name(name: &str, free: bool) -> String {
    let model = name.split(" · ").next().unwrap_or(name);
    let mut name: String = model
        .chars()
        .filter(|c| !matches!(c, '\u{200B}'..='\u{200D}' | '\u{FEFF}'))
        .collect();
    while let Some((start, end)) = name
        .find('(')
        .and_then(|start| Some((start, start + name[start..].find(')')? + 1)))
    {
        name.replace_range(start..end, " ");
    }
    if let Some(start) = name.to_ascii_lowercase().find("with ") {
        let rest = name[start + 5..].to_ascii_lowercase();
        let (size, tail) = rest.split_once(' ').unwrap_or((&rest, ""));
        if is_context(size)
            && tail.starts_with("context")
            && !tail[7..].starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            name.replace_range(start..start + 5 + size.len() + 1 + "context".len(), " ");
        }
    }
    if name.ends_with(']') {
        if let Some(start) = name.rfind('[') {
            if is_context(&name[start + 1..name.len() - 1].to_ascii_lowercase()) {
                name.truncate(start);
            }
        }
    }
    if free {
        let lower = name.trim_end().to_ascii_lowercase();
        if let Some(rest) = lower.strip_suffix("free") {
            let kept = rest.trim_end_matches([' ', ':', '_', '-']);
            if kept.len() < rest.len() {
                name.truncate(kept.len());
            }
        }
    }
    name
}

/// `name` less the trailing speed and `thinking` words that make a tier of one model, each recorded on `variant`.
/// Only words after a version count, so `Grok Code Fast 1` keeps its word.
fn peel_switches(name: &str, variant: &mut Variant) -> String {
    let mut name = name.trim_end();
    // A hyphen separates words only in a slug, so `Flash 1017 Ultra-fast` stays one word.
    let slug = !name.contains(' ');
    let separator = |c: char| c == ' ' || slug && matches!(c, '-' | '_' | ':');
    loop {
        let start = name.rfind(separator).map_or(0, |index| index + 1);
        let rest = name[..start].trim_end_matches(separator);
        if !rest.contains(|c: char| c.is_ascii_digit()) {
            break;
        }
        let word = name[start..].to_ascii_lowercase().replace('-', "");
        if SPEEDS.contains(&word.as_str()) {
            variant.speed = Some(word);
        } else if word == "thinking" {
            variant.thinking = true;
        } else {
            break;
        }
        name = rest;
    }
    name.to_string()
}

/// One catalog entry read as a model: its key across catalogs, its version, and its variant. An alias is keyed
/// by `resolved`, the versioned model it runs.
pub fn parse(
    harness: &str,
    id: &str,
    display_name: Option<&str>,
    resolved: Option<&str>,
) -> ModelName {
    let free = free(id);
    let spells = spells_variants(harness);
    let mut variant = id_variant(harness, id).0;
    if display_name.is_some_and(|name| name.to_ascii_lowercase().contains("(thinking)")) {
        variant.thinking = true;
    }
    let tail = |id: &str| id.rsplit('/').next().unwrap_or(id).to_string();
    let name = display_name
        .filter(|name| !name.is_empty())
        .map_or_else(|| tail(id), str::to_string);
    let mut name = plain_name(&name, free);
    if !spells {
        peel_switches(&plain_name(&tail(id), free), &mut variant);
        name = peel_switches(&name, &mut variant);
    }
    let reading = read(&name, spells, &mut variant);
    let resolved_reading = resolved.map(|resolved| {
        read(
            &plain_name(&tail(resolved), false),
            false,
            &mut Variant::default(),
        )
    });
    let keyed = resolved_reading.as_ref().unwrap_or(&reading);

    let version_index = keyed.keys.iter().position(|key| is_version(key));
    let version = version_index.map(|index| {
        keyed.keys[index]
            .split('.')
            .map(|part| part.parse().unwrap_or(u64::MAX))
            .collect::<Vec<u64>>()
    });
    let mut family_words: Vec<&str> = keyed
        .keys
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != version_index)
        .map(|(_, word)| word.as_str())
        .collect();
    if family_words.iter().any(|word| CLAUDE_TIERS.contains(word))
        && !family_words.contains(&"claude")
    {
        family_words.push("claude");
    }
    let joined = |words: &[&str]| {
        let mut words = words.to_vec();
        words.sort_unstable();
        words.dedup();
        words.join(" ")
    };
    let family = joined(&family_words);
    let series_words: Vec<&str> = family_words
        .iter()
        .copied()
        .filter(|word| !TIER_WORDS.contains(word) && !is_size(word))
        .collect();
    let series = Some(joined(&series_words))
        .filter(|series| !series.is_empty())
        .unwrap_or_else(|| family.clone());

    let versioned_key = match &version {
        Some(version) => {
            let version: Vec<String> = version.iter().map(u64::to_string).collect();
            format!("{family}@{}", version.join("."))
        }
        None => family.clone(),
    };
    let variant_words = if spells {
        reading.variant_words
    } else {
        [
            variant.speed.is_some(),
            variant.thinking,
            variant.context.is_some(),
        ]
        .into_iter()
        .filter(|&flag| flag)
        .count()
    };
    ModelName {
        key: if free {
            format!("{versioned_key}:free")
        } else {
            versioned_key
        },
        family,
        series,
        version,
        label: reading.kept.join(" "),
        variant_rank: variant_words * 2 + usize::from(variant.effort.as_deref() != Some("medium")),
        variant,
        superseded: false,
    }
}

/// Adds each wire model's [`ModelName`] as `parsed`, which the picker groups by and Settings hides by.
pub fn name_models(harness: &str, models: &mut Value) {
    let Some(models) = models.as_array_mut() else {
        return;
    };
    let text = |model: &Value, field: &str| model[field].as_str().map(str::to_owned);
    let entries: Vec<(String, Option<String>, ModelName)> = models
        .iter()
        .map(|model| {
            let id = text(model, "id").unwrap_or_default();
            let display = text(model, "displayName");
            let parsed = parse(
                harness,
                &id,
                display.as_deref(),
                model["resolvedModel"].as_str(),
            );
            (id, display, parsed)
        })
        .collect();

    // OpenCode's ids lead with their provider; each provider is a catalog of its own.
    let catalog = |id: &str| {
        id.split_once('/')
            .map_or("", |(catalog, _)| catalog)
            .to_owned()
    };
    let unaliased = |family: &str| {
        let words: Vec<&str> = family.split(' ').filter(|word| *word != "latest").collect();
        words.join(" ")
    };
    let versioned: std::collections::HashSet<(String, String)> = entries
        .iter()
        .filter(|(_, _, name)| name.version.is_some())
        .map(|(id, _, name)| (catalog(id), unaliased(&name.family)))
        .collect();
    let says_latest = |text: &str| {
        text.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "latest")
    };

    for (model, (id, display, mut name)) in models.iter_mut().zip(entries) {
        let alias = name.version.is_none()
            && (says_latest(id.rsplit('/').next().unwrap_or(&id))
                || display.as_deref().is_some_and(says_latest));
        name.superseded = alias && versioned.contains(&(catalog(&id), unaliased(&name.family)));
        model["parsed"] = serde_json::json!(name);
    }
}

/// Lower is preferred: the vendor's own harness, then flat-rate OpenCode
/// plans, direct APIs, other harnesses, and aggregators last.
fn rank(model: &str, route: &Route) -> u8 {
    let first_party = match route.harness.as_str() {
        "claude-code" => model.starts_with("claude-"),
        "codex" => model.starts_with("gpt-"),
        _ => false,
    };
    if first_party {
        return 0;
    }
    if route.harness != "opencode" {
        return 4;
    }
    match route.name.as_str() {
        "opencode-go" => 1,
        "opencode" => 2,
        name if AGGREGATORS.contains(&name) => 5,
        _ => 3,
    }
}

/// The route name an agent passes back for a harness. ACP agents are known by
/// a slug of their name, since their ids are opaque; a slug another harness
/// already took keeps the id.
fn harness_route_name(harness: &Value, id: &str, taken: &[String]) -> String {
    if !id.starts_with("acp:") {
        return harness
            .pointer("/profile/id")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string();
    }
    let name = harness.get("name").and_then(Value::as_str).unwrap_or(id);
    let slug = name
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() || taken.contains(&slug) {
        id.to_string()
    } else {
        slug
    }
}

/// Whether the user turned `harness`, an entry of `/api/harnesses`, off in Settings → Agents: an
/// account by its profile id, any other agent by its own. OpenCode's providers have switches of
/// their own ([`off_providers`]); its entry's answer is for clients that predate them.
pub fn turned_off(harness: &Value, hidden: &[String]) -> bool {
    let key = harness
        .pointer("/profile/id")
        .or_else(|| harness.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    hidden.iter().any(|hidden| hidden == key)
}

/// The providers whose OpenCode models the user turned off: each `opencode:<id>` switched off,
/// and every provider found in the user's own OpenCode while OpenCode itself is.
pub fn off_providers(harness: &Value, hidden: &[String]) -> Vec<String> {
    let mut off: Vec<String> = hidden
        .iter()
        .filter_map(|key| key.strip_prefix("opencode:"))
        .filter(|id| *id != "opencode")
        .map(str::to_string)
        .collect();
    if hidden.iter().any(|key| key == "opencode") {
        let found = harness["foundProviders"].as_array().into_iter().flatten();
        off.extend(found.filter_map(|found| found["id"].as_str().map(str::to_string)));
    }
    off.sort();
    off.dedup();
    off
}

/// Remove routes the user turned off, before model deduplication; naming one refuses delegation.
pub fn filter_agents(
    catalog: &mut Value,
    hidden: &[String],
    requested: Option<&str>,
) -> Result<(), String> {
    let refusal = |route: &str| {
        format!("Agent `{route}` is turned off in Settings → Agents. Choose another route or ask the user to turn it on.")
    };
    let mut names = Vec::new();
    for harness in catalog["harnesses"].as_array_mut().into_iter().flatten() {
        let Some(id) = harness["id"].as_str().map(str::to_string) else {
            continue;
        };
        let name = harness_route_name(harness, &id, &names);
        if harness["agentReady"] == true {
            names.push(name.clone());
        }
        if id == "opencode" && harness["profile"].is_null() {
            let off = off_providers(harness, hidden);
            if let Some(route) = requested.filter(|route| off.iter().any(|id| id == route)) {
                return Err(refusal(route));
            }
            if let Some(entries) = harness["models"].as_array_mut() {
                entries.retain(|entry| {
                    let native = entry["id"].as_str().unwrap_or_default();
                    let provider = native.split('/').next().unwrap_or(native);
                    !off.iter().any(|id| id == provider)
                });
            }
            continue;
        }
        if !turned_off(harness, hidden) {
            continue;
        }
        let profile = !harness["profile"].is_null();
        if let Some(route) = requested.filter(|route| *route == name || (!profile && *route == id))
        {
            return Err(refusal(route));
        }
        if let Some(entries) = harness["models"].as_array_mut() {
            entries.clear();
        }
    }
    Ok(())
}

/// Every model the ready harnesses in a `/api/harnesses` payload can run,
/// less the entries `hidden` turns off by [`ModelName::key`].
pub fn models(catalog: &Value, hidden: &[String]) -> Vec<Model> {
    let mut models: Vec<Model> = Vec::new();
    let mut harness_names: Vec<String> = Vec::new();
    let harnesses = catalog.get("harnesses").and_then(Value::as_array);
    for harness in harnesses.into_iter().flatten() {
        if harness.get("agentReady").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(harness_id) = harness.get("id").and_then(Value::as_str) else {
            continue;
        };
        let harness_name = harness_route_name(harness, harness_id, &harness_names);
        harness_names.push(harness_name.clone());
        let entries = harness.get("models").and_then(Value::as_array);
        for entry in entries.into_iter().flatten() {
            let Some(native) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if !crate::local::harness::concrete_model(native) {
                continue;
            }
            let display_name = entry.get("displayName").and_then(Value::as_str);
            let resolved = entry.get("resolvedModel").and_then(Value::as_str);
            if hidden.contains(&parse(harness_id, native, display_name, resolved).key) {
                continue;
            }
            let id = canonical(resolved.unwrap_or(native));
            let name = match harness_id {
                "opencode" => native.split('/').next().unwrap_or(native),
                _ => harness_name.as_str(),
            };
            let efforts = entry
                .get("reasoningLevels")
                .or_else(|| harness.pointer("/options/reasoningLevels"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|level| level.get("id").and_then(Value::as_str))
                .filter(|id| *id != crate::local::harness::REASONING_DEFAULT_ID)
                .map(str::to_string)
                .collect();
            let route = Route {
                profile: harness
                    .pointer("/profile/id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                name: name.to_string(),
                harness: harness_id.to_string(),
                model: native.to_string(),
                free: free(native),
                efforts,
            };
            let index = match models.iter().position(|model| model.id == id) {
                Some(index) => index,
                None => {
                    models.push(Model {
                        id,
                        routes: Vec::new(),
                    });
                    models.len() - 1
                }
            };
            let routes = &mut models[index].routes;
            match routes
                .iter_mut()
                .find(|existing| existing.name == route.name)
            {
                // A paid listing beats the same provider's free tier.
                Some(existing) if existing.free && !route.free => *existing = route,
                Some(_) => {}
                None => routes.push(route),
            }
        }
    }
    for model in &mut models {
        let id = model.id.clone();
        model.routes.sort_by_key(|route| rank(&id, route));
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models
}

/// The route a delegate runs on. Errors are written for the calling agent.
pub fn resolve(models: &[Model], id: &str, route: Option<&str>) -> Result<Route, String> {
    let wanted = canonical(id);
    let Some(model) = models.iter().find(|model| model.id == wanted) else {
        let query = id.trim().to_ascii_lowercase();
        let similar: Vec<&str> = models
            .iter()
            .map(|model| model.id.as_str())
            .filter(|candidate| candidate.contains(&query) || query.contains(*candidate))
            .collect();
        return Err(if similar.is_empty() {
            format!("No route can run `{id}`. Call `models` for the versioned models available.")
        } else {
            format!("Name a versioned model: {}.", similar.join(", "))
        });
    };
    match route {
        None => Ok(model.routes[0].clone()),
        Some(name) => model
            .routes
            .iter()
            .find(|candidate| candidate.name == name)
            .cloned()
            .ok_or_else(|| {
                let names: Vec<&str> = model.routes.iter().map(|r| r.name.as_str()).collect();
                format!("`{}` runs only on: {}.", model.id, names.join(", "))
            }),
    }
}

/// One line per model, routes in default order, for the agent to read.
pub fn listing(models: &[Model]) -> String {
    models
        .iter()
        .map(|model| {
            let routes: Vec<String> = model
                .routes
                .iter()
                .map(|route| {
                    if route.free {
                        format!("{} (free)", route.name)
                    } else {
                        route.name.clone()
                    }
                })
                .collect();
            let efforts = &model.routes[0].efforts;
            if efforts.is_empty() {
                format!("{}  {}", model.id, routes.join(" · "))
            } else {
                format!(
                    "{}  {}  effort: {}",
                    model.id,
                    routes.join(" · "),
                    efforts.join(" ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
