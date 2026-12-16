use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::super::spec::SPEC;
use crate::kit::profiles::{link_trees, private_file, secure_home};
use crate::native_store::{self, NativeStore};
use system::error::Result;

pub(crate) fn profile_home(id: &str) -> Result<PathBuf> {
    crate::kit::profiles::home(id, &SPEC)
}

pub(crate) fn prepare_profile(id: &str) -> Result<PathBuf> {
    let root = profile_home(id)?;
    prepare_profile_home(&root)?;
    Ok(root)
}

pub(crate) fn profile_login_env(id: &str) -> Result<Vec<(&'static str, OsString)>> {
    Ok(vec![("CODEX_HOME", prepare_profile(id)?.into_os_string())])
}

pub(crate) fn prepare_profile_home(root: &Path) -> Result<()> {
    secure_home(root)?;
    private_file(&root.join("auth.json"))?;
    native_store::prepare_codex_links(root, &native_store::codex_home(NativeStore::Legacy), false)?;
    link_trees(
        root,
        &native_store::codex_home(NativeStore::Isolated),
        &["sessions", "archived_sessions"],
    )
}
