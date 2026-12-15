use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::native_store::{self, NativeStore};
use system::error::{anyhow, bail, Context, Result};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    harness: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<Value>,
    created_at: i64,
}

pub fn harness_of(id: &str) -> Option<&'static str> {
    let (prefix, suffix) = id.split_once('-')?;
    if suffix.len() != 10
        || !suffix
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return None;
    }
    match prefix {
        "claude" => Some("claude-code"),
        "codex" => Some("codex"),
        _ => None,
    }
}

pub fn validate_icon(icon: &Value) -> Result<()> {
    let object = icon.as_object().ok_or_else(|| anyhow!("Choose an icon"))?;
    let color = object.get("color");
    let known = color.is_none_or(|color| {
        color.as_str().is_some_and(|color| {
            [
                "gray", "red", "orange", "amber", "green", "teal", "blue", "indigo", "purple",
                "pink",
            ]
            .contains(&color)
        })
    });
    if !known || object.len() != 1 + usize::from(color.is_some()) {
        bail!("Choose an icon and color");
    }
    let valid = if let Some(brand) = object.get("brand") {
        brand == true
    } else if let Some(glyph) = object.get("glyph") {
        glyph.as_str().is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 40
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
    } else if let Some(emoji) = object.get("emoji") {
        emoji
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 16)
    } else if let Some(image) = object.get("image") {
        image.as_object().is_some_and(|o| o.len() == 2)
            && matches!(image["type"].as_str(), Some("image/webp" | "image/png"))
            && image["data"].as_str().is_some_and(|data| {
                data.len() <= 4 * (65536_usize.div_ceil(3))
                    && base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .is_ok_and(|bytes| !bytes.is_empty() && bytes.len() <= 65536)
            })
    } else {
        false
    };
    if !valid {
        bail!("Choose an icon, emoji, or PNG or WebP image up to 64 KiB");
    }
    Ok(())
}

pub fn validate_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        bail!("Enter an agent name");
    }
    if name.chars().count() > 80 {
        bail!("Agent names must be at most 80 characters");
    }
    Ok(name)
}

pub enum Icon {}

impl schemars::JsonSchema for Icon {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AgentIcon".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": { "color": generator.subschema_for::<IconColor>() },
            "anyOf": [
                {
                    "type": "object",
                    "properties": { "brand": { "const": true } },
                    "required": ["brand"],
                },
                {
                    "type": "object",
                    "properties": { "glyph": { "type": "string" } },
                    "required": ["glyph"],
                },
                {
                    "type": "object",
                    "properties": { "emoji": { "type": "string" } },
                    "required": ["emoji"],
                },
                {
                    "type": "object",
                    "properties": { "image": generator.subschema_for::<IconImage>() },
                    "required": ["image"],
                },
            ],
        })
    }
}

pub enum ProfileView {}

impl schemars::JsonSchema for ProfileView {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AgentProfile".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "icon": generator.subschema_for::<Icon>(),
                "logo": { "type": "string" },
            },
            "required": ["id", "name"],
        })
    }
}

pub enum LabelView {}

impl schemars::JsonSchema for LabelView {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AgentLabel".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "icon": generator.subschema_for::<Icon>(),
                "logo": { "type": "string" },
            },
        })
    }
}

pub enum IconColor {}

impl schemars::JsonSchema for IconColor {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AgentIconColor".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "enum": ["gray", "red", "orange", "amber", "green", "teal", "blue", "indigo", "purple", "pink"],
        })
    }
}

pub enum IconImage {}

impl schemars::JsonSchema for IconImage {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "IconImage".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "type": { "enum": ["image/webp", "image/png"] },
                "data": { "type": "string" },
            },
            "required": ["type", "data"],
        })
    }
}

pub fn validate_identity(name: &str, icon: Option<&Value>) -> Result<()> {
    validate_name(name)?;
    icon.map(validate_icon).transpose()?;
    Ok(())
}

#[derive(Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edit {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub name: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub logo: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<Value>")]
    pub icon: Option<Option<Value>>,
}

pub fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

impl Edit {
    pub fn apply(&self, name: &mut String, icon: &mut Option<Value>) -> Result<bool> {
        if let Some(new) = &self.name {
            let new = new.as_deref().ok_or_else(|| {
                anyhow!("Only agents and providers found on this computer go back to a name of their own. Give this one a name instead.")
            })?;
            *name = validate_name(new)?.to_owned();
        }
        if let Some(new) = &self.icon {
            new.as_ref().map(validate_icon).transpose()?;
            icon.clone_from(new);
        }
        Ok(self.name.is_some())
    }
}

fn validate_logo(logo: &str) -> Result<()> {
    let valid = logo.len() <= 40
        && logo.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && logo
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
    if !valid {
        bail!("Choose a logo");
    }
    Ok(())
}

pub fn edit(key: &str, edit: &Edit) -> Result<bool> {
    if let Some(Some(logo)) = &edit.logo {
        validate_logo(logo)?;
    }
    let identity = edit.name.is_some() || edit.icon.is_some();
    let (recorded, relabels) = if let Some(id) = key.strip_prefix("opencode:") {
        if !crate::opencode::is_found_provider_id(id) {
            bail!("Choose an existing agent");
        }
        let recorded = crate::local_models::providers()?.contains_key(id)
            || crate::local_models::read()?.contains_key(id);
        let relabels = recorded && identity && crate::local_models::edit(id, edit)?;
        (recorded, relabels)
    } else if harness_of(key).is_some() {
        let _guard = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut profiles = read()?;
        let profile = profiles
            .get_mut(key)
            .ok_or_else(|| anyhow!("Agent account was removed"))?;
        if identity {
            edit.apply(&mut profile.name, &mut profile.icon)?;
            save(&profiles)?;
        }
        (true, false)
    } else if matches!(
        key,
        "claude-code" | "codex" | "opencode" | "cursor" | "antigravity"
    ) || crate::acp::runtime::registered_definitions()
        .iter()
        .any(|definition| definition.id == key)
    {
        (false, false)
    } else {
        bail!("Choose an existing agent");
    };
    label(
        key,
        &Edit {
            name: edit.name.clone().filter(|_| !recorded),
            icon: edit.icon.clone().filter(|_| !recorded),
            logo: edit.logo.clone(),
        },
    )?;
    Ok(relabels)
}

fn read() -> Result<BTreeMap<String, Profile>> {
    let path = system::data_dir::data_dir().join("agent-profiles.json");
    let profiles: BTreeMap<String, Profile> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("Could not parse agent accounts in {}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("Could not read agent accounts in {}", path.display()))
        }
    };
    for (id, profile) in &profiles {
        if harness_of(id) != Some(profile.harness.as_str()) {
            bail!("Agent profile has an incorrect id: {id}");
        }
        validate_identity(&profile.name, profile.icon.as_ref())?;
    }
    Ok(profiles)
}

fn save(profiles: &BTreeMap<String, Profile>) -> Result<()> {
    system::atomic_write_with_mode(
        &system::data_dir::data_dir().join("agent-profiles.json"),
        &serde_json::to_vec_pretty(profiles)?,
        Some(0o600),
    )
}

pub fn labels() -> Result<BTreeMap<String, Value>> {
    let path = system::data_dir::data_dir().join("agent-labels.json");
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("Could not parse agent names in {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => {
            Err(e).with_context(|| format!("Could not read agent names in {}", path.display()))
        }
    }
}

pub fn logo(labels: &BTreeMap<String, Value>, key: &str) -> Option<Value> {
    labels.get(key)?.get("logo").cloned()
}

fn label(id: &str, edit: &Edit) -> Result<()> {
    if edit.name.is_none() && edit.icon.is_none() && edit.logo.is_none() {
        return Ok(());
    }
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut labels = labels()?;
    let entry = labels
        .entry(id.to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .unwrap();
    if let Some(name) = &edit.name {
        match name {
            Some(name) => entry.insert("name".into(), json!(validate_name(name)?)),
            None => entry.remove("name"),
        };
    }
    if let Some(icon) = &edit.icon {
        match icon {
            Some(icon) => {
                validate_icon(icon)?;
                entry.insert("icon".into(), icon.clone())
            }
            None => entry.remove("icon"),
        };
    }
    if let Some(logo) = &edit.logo {
        match logo {
            Some(logo) => entry.insert("logo".into(), json!(logo)),
            None => entry.remove("logo"),
        };
    }
    if entry.is_empty() {
        labels.remove(id);
    }
    save_labels(&labels)
}

fn save_labels(labels: &BTreeMap<String, Value>) -> Result<()> {
    std::fs::create_dir_all(system::data_dir::data_dir())?;
    system::atomic_write_with_mode(
        &system::data_dir::data_dir().join("agent-labels.json"),
        &serde_json::to_vec_pretty(labels)?,
        Some(0o600),
    )
}

pub fn forget(key: &str) -> Result<()> {
    {
        let _guard = WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut labels = labels()?;
        if labels.remove(key).is_some() {
            save_labels(&labels)?;
        }
    }
    crate::hooks::hooks().agent_forgotten(key)
}

pub fn create(harness: &str, name: &str, icon: Option<Value>) -> Result<String> {
    let prefix = match harness {
        "claude-code" => "claude",
        "codex" => "codex",
        _ => bail!("Choose Claude Code or Codex for this account"),
    };
    let name = validate_name(name)?;
    icon.as_ref().map(validate_icon).transpose()?;
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut profiles = read()?;
    let id = format!(
        "{prefix}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    );
    let root = system::data_dir::data_dir()
        .join("agents/profiles")
        .join(&id);
    if root.symlink_metadata().is_ok() {
        bail!("Agent account already exists. Try adding it again.");
    }
    if let Err(error) = prepare_home(&root, harness) {
        let _ = std::fs::remove_dir_all(&root);
        return Err(error);
    }
    profiles.insert(
        id.clone(),
        Profile {
            harness: harness.to_string(),
            name: name.to_string(),
            icon,
            created_at: system::now_ms(),
        },
    );
    if let Err(error) = save(&profiles) {
        let _ = std::fs::remove_dir_all(&root);
        return Err(error);
    }
    Ok(id)
}

#[derive(Debug)]
struct InvalidProfileHome(String);

impl std::fmt::Display for InvalidProfileHome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidProfileHome {}

fn removed(harness: &str) -> system::error::Error {
    let name = if harness == "claude-code" {
        "Claude Code"
    } else {
        "OpenAI Codex"
    };
    system::error::Error::new(InvalidProfileHome(format!(
        "This chat's {name} account was removed. Choose another agent."
    )))
}

pub fn home(id: &str, harness: &str) -> Result<PathBuf> {
    if harness_of(id) != Some(harness) {
        return Err(removed(harness));
    }
    if read()?
        .get(id)
        .is_none_or(|profile| profile.harness != harness)
    {
        return Err(removed(harness));
    }
    let root = system::data_dir::data_dir()
        .join("agents/profiles")
        .join(id);
    match root.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(system::error::Error::new(InvalidProfileHome(format!(
                "Agent account home {} must be a directory",
                root.display()
            ))));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(removed(harness)),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Could not read agent account home {}", root.display()))
        }
    }
    Ok(root)
}

pub fn prepare(id: &str, harness: &str) -> Result<PathBuf> {
    let root = home(id, harness)?;
    prepare_home(&root, harness)?;
    Ok(root)
}

pub fn login_env(id: &str) -> Result<Vec<(&'static str, OsString)>> {
    let harness = harness_of(id).ok_or_else(|| anyhow!("Choose an existing agent account"))?;
    let home = prepare(id, harness)?;
    Ok(if harness == "claude-code" {
        vec![
            ("CLAUDE_CONFIG_DIR", home.clone().into_os_string()),
            ("CLAUDE_SECURESTORAGE_CONFIG_DIR", home.into_os_string()),
        ]
    } else {
        vec![("CODEX_HOME", home.into_os_string())]
    })
}

fn private_file(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            if !m.is_file() || m.file_type().is_symlink() {
                bail!("Agent account file must be private: {}", path.display());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() != 1 {
                    bail!("Agent account file must not be linked: {}", path.display());
                }
            }
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawHandle;
                use windows_sys::Win32::Storage::FileSystem::{
                    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
                };
                let file = std::fs::File::open(path)?;
                let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
                // SAFETY: the file handle is live and the record has room for the complete Win32 result.
                if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) }
                    == 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
                // SAFETY: a successful call initialized the complete record.
                if unsafe { info.assume_init() }.nNumberOfLinks != 1 {
                    bail!("Agent account file must not be linked: {}", path.display());
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn prepare_home(root: &Path, harness: &str) -> Result<()> {
    let legacy = if harness == "claude-code" {
        native_store::claude_home(NativeStore::Legacy)
    } else {
        native_store::codex_home(NativeStore::Legacy)
    };
    let isolated = if harness == "claude-code" {
        native_store::claude_home(NativeStore::Isolated)
    } else {
        native_store::codex_home(NativeStore::Isolated)
    };
    prepare_home_in(
        root,
        harness,
        &legacy,
        &isolated,
        &native_store::claude_config_file(),
    )
}

fn prepare_home_in(
    root: &Path,
    harness: &str,
    legacy: &Path,
    isolated: &Path,
    config: &Path,
) -> Result<()> {
    for directory in [root.parent().unwrap(), root] {
        if let Ok(m) = directory.symlink_metadata() {
            if !m.is_dir() || m.file_type().is_symlink() {
                bail!("Agent account home must be a directory");
            }
        }
        std::fs::create_dir_all(directory)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
    }
    let trees: &[&str] = if harness == "claude-code" {
        private_file(&root.join(".claude.json"))?;
        private_file(&root.join(".credentials.json"))?;
        native_store::prepare_claude_links(root, legacy, None)?;
        let path = root.join(".claude.json");
        let mut settings: Value = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                json!({"hasCompletedOnboarding": true})
            }
            Err(e) => return Err(e.into()),
        };
        let main: Value = match std::fs::read(config) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(e.into()),
        };
        let object = settings
            .as_object_mut()
            .ok_or_else(|| anyhow!("Claude Code account settings must be an object"))?;
        // Claude rewrites this file while it runs, so it is only written when the servers changed.
        if object.get("mcpServers") != main.get("mcpServers") || !path.exists() {
            match main.get("mcpServers") {
                Some(servers) => object.insert("mcpServers".to_string(), servers.clone()),
                None => object.remove("mcpServers"),
            };
            system::atomic_write_with_mode(
                &path,
                &serde_json::to_vec_pretty(&settings)?,
                Some(0o600),
            )?;
        }
        &[
            "projects",
            "todos",
            "file-history",
            "plans",
            "shell-snapshots",
            "session-env",
        ]
    } else {
        private_file(&root.join("auth.json"))?;
        native_store::prepare_codex_links(root, legacy, false)?;
        &["sessions", "archived_sessions"]
    };
    let sources = trees
        .iter()
        .map(|tree| isolated.join(tree))
        .collect::<Vec<_>>();
    for path in &sources {
        std::fs::create_dir_all(path)?;
    }
    native_store::prepare_links(root, isolated, &sources)
}

pub fn remove(id: &str) -> Result<()> {
    let harness = harness_of(id).ok_or_else(|| anyhow!("Choose an existing agent account"))?;
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut profiles = read()?;
    if !profiles.contains_key(id) {
        return Err(removed(harness));
    }
    let root = system::data_dir::data_dir()
        .join("agents/profiles")
        .join(id);
    if root
        .parent()
        .unwrap()
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        bail!("Agent account homes must be a directory");
    }

    match root.symlink_metadata() {
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&root)?,
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(&root)?,
        Ok(_) => bail!("Agent account home must be a directory"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let one_shot = system::data_dir::data_dir()
        .join("agents/one-shot")
        .join(id);
    match std::fs::remove_dir_all(&one_shot) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(e).with_context(|| format!("Could not remove {}", one_shot.display()));
        }
        _ => {}
    }
    profiles.remove(id);
    save(&profiles)?;
    drop(_guard);
    forget(id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileIdentity {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
}

pub struct StoredProfile {
    pub harness: String,
    pub identity: ProfileIdentity,
}

pub fn list() -> Result<Vec<StoredProfile>> {
    let profiles = read()?;
    let labels = labels()?;
    Ok(profiles
        .into_iter()
        .map(|(id, profile)| StoredProfile {
            harness: profile.harness,
            identity: ProfileIdentity {
                logo: labels
                    .get(&id)
                    .and_then(|entry| entry.get("logo"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                id,
                name: profile.name,
                icon: profile.icon,
            },
        })
        .collect())
}

pub fn profile_base(base: &crate::HarnessInfo, identity: ProfileIdentity) -> crate::HarnessInfo {
    let mut info = crate::HarnessInfo::new(&base.id, &base.name);
    info.profile = Some(identity);
    info.installed = base.installed;
    info.install_broken = base.install_broken;
    info.bin_path = base.bin_path.clone();
    info.managed = base.managed;
    info.version = base.version.clone();
    info.login_eligible = true;
    info.supports_compaction = base.supports_compaction;
    info.options = base.options.clone();
    info
}

pub fn snapshot_entry(
    base: &crate::HarnessInfo,
    profile: &StoredProfile,
    startup: bool,
) -> crate::HarnessInfo {
    let mut info = profile_base(base, profile.identity.clone());
    if !base.installed || base.install_broken {
        return info;
    }
    if profile.harness == "codex" {
        match home(&profile.identity.id, "codex") {
            Ok(home) => {
                crate::codex::read_profile_auth(&home, &mut info);
                info.catalog_pending = info.auth_state != crate::HarnessAuthState::NeedsLogin;
                return info;
            }
            Err(error) if error.downcast_ref::<InvalidProfileHome>().is_some() => {
                info.needs_config_repair = true;
                info.agent_note = Some(error.to_string());
                return info;
            }
            Err(_) => {}
        }
    }
    info.catalog_pending = startup || base.catalog_pending;
    info.auth_state = if info.catalog_pending {
        crate::HarnessAuthState::Unknown
    } else {
        crate::HarnessAuthState::NeedsLogin
    };
    if profile.harness == "claude-code" && info.auth_state == crate::HarnessAuthState::Unknown {
        match home(&profile.identity.id, "claude-code") {
            Ok(home) => {
                crate::claude::apply_local_identity(
                    &mut info,
                    home.join(".claude.json"),
                    Some(&home),
                );
            }
            Err(error) if error.downcast_ref::<InvalidProfileHome>().is_some() => {
                info.catalog_pending = false;
                info.needs_config_repair = true;
                info.agent_note = Some(error.to_string());
            }
            Err(_) => {}
        }
    }
    info
}

pub async fn detect_entry(
    base: &crate::HarnessInfo,
    profile: &StoredProfile,
) -> crate::HarnessInfo {
    match home(&profile.identity.id, &profile.harness) {
        Ok(home) if profile.harness == "claude-code" => {
            crate::claude::detect_profile(base, &home, profile.identity.clone()).await
        }
        Ok(home) => crate::codex::detect_profile(base, &home, profile.identity.clone()).await,
        Err(error) => {
            let mut info = profile_base(base, profile.identity.clone());
            if error.downcast_ref::<InvalidProfileHome>().is_some() {
                info.needs_config_repair = true;
                info.agent_note = Some(error.to_string());
            } else {
                info.auth_state = crate::HarnessAuthState::Unknown;
                info.auth_check_failed = true;
                info.agent_note = Some(format!(
                    "Could not read agent account {}: {error:#}",
                    system::data_dir::data_dir()
                        .join("agents/profiles")
                        .join(&profile.identity.id)
                        .display()
                ));
            }
            info
        }
    }
}

pub fn attach_labels(payload: &mut Value) -> Result<()> {
    let labels = labels()?;
    let Some(harnesses) = payload["harnesses"].as_array_mut() else {
        return Ok(());
    };
    for entry in harnesses.iter_mut() {
        entry.as_object_mut().unwrap().remove("label");
        if entry.get("profile").is_some() {
            continue;
        }
        if let Some(label) = entry["id"].as_str().and_then(|id| labels.get(id)) {
            entry["label"] = label.clone();
        }
        for found in entry["foundProviders"].as_array_mut().into_iter().flatten() {
            found.as_object_mut().unwrap().remove("label");
            let key = format!("opencode:{}", found["id"].as_str().unwrap_or_default());
            if let Some(label) = labels.get(&key) {
                found["label"] = label.clone();
            }
        }
    }
    Ok(())
}
