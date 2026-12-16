use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::AgentSpec;
use crate::detect::{HarnessAuthState, HarnessInfo};
use crate::native_store;
use system::error::{anyhow, bail, Context, Result};

pub(crate) static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Profile {
    pub(crate) harness: String,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) icon: Option<Value>,
    pub(crate) created_at: i64,
}

static OWNERS: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();

pub(crate) fn install_owners(specs: impl IntoIterator<Item = &'static AgentSpec>) {
    OWNERS.get_or_init(|| {
        specs
            .into_iter()
            .filter_map(|spec| Some((spec.profile_prefix?, &*spec.id)))
            .collect()
    });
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
    OWNERS
        .get()
        .expect("orx installs the agent profile prefixes before it starts")
        .iter()
        .find_map(|(owned, harness)| (*owned == prefix).then_some(*harness))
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

pub fn validate_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 512 || key.chars().any(char::is_whitespace) {
        return Err(anyhow!("Paste the API key on its own, without spaces."));
    }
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

pub(crate) fn read() -> Result<BTreeMap<String, Profile>> {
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

pub(crate) fn save(profiles: &BTreeMap<String, Profile>) -> Result<()> {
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

pub(crate) fn label(id: &str, edit: &Edit) -> Result<()> {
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

#[derive(Debug)]
struct InvalidProfileHome(String);

impl std::fmt::Display for InvalidProfileHome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidProfileHome {}

pub(crate) fn removed(name: &str) -> system::error::Error {
    system::error::Error::new(InvalidProfileHome(format!(
        "This chat's {name} account was removed. Choose another agent."
    )))
}

pub fn home(id: &str, spec: &AgentSpec) -> Result<PathBuf> {
    let harness = &*spec.id;
    if harness_of(id) != Some(harness) {
        return Err(removed(&spec.name));
    }
    if read()?
        .get(id)
        .is_none_or(|profile| profile.harness != harness)
    {
        return Err(removed(&spec.name));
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
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(removed(&spec.name))
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Could not read agent account home {}", root.display()))
        }
    }
    Ok(root)
}

pub(crate) fn private_file(path: &Path) -> Result<()> {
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

pub(crate) fn secure_home(root: &Path) -> Result<()> {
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
    Ok(())
}

pub(crate) fn link_trees(root: &Path, isolated: &Path, trees: &[&str]) -> Result<()> {
    let sources = trees
        .iter()
        .map(|tree| isolated.join(tree))
        .collect::<Vec<_>>();
    for path in &sources {
        std::fs::create_dir_all(path)?;
    }
    native_store::prepare_links(root, isolated, &sources)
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

pub fn profile_base(base: &HarnessInfo, identity: ProfileIdentity) -> HarnessInfo {
    let mut info = HarnessInfo::new(&base.id, &base.name);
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

pub(crate) fn await_catalog(info: &mut HarnessInfo, pending: bool) {
    info.catalog_pending = pending;
    info.auth_state = if pending {
        HarnessAuthState::Unknown
    } else {
        HarnessAuthState::NeedsLogin
    };
}

pub(crate) fn invalid_home(error: &system::error::Error) -> bool {
    error.downcast_ref::<InvalidProfileHome>().is_some()
}
