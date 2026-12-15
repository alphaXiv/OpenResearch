use std::path::PathBuf;

use crate::detect::resolve_symlinks;
use system::shell_env::installs;

pub fn agy_candidates() -> Vec<PathBuf> {
    let gemini = system::config::home_dir().map(|home| home.join(".gemini"));
    let own = gemini
        .iter()
        .flat_map(|gemini| {
            [
                gemini.join("bin"),
                gemini.join("antigravity-cli").join("bin"),
            ]
        })
        .chain(system::config::data_local_dir().map(|dir| dir.join("agy").join("bin")))
        .collect::<Vec<_>>();
    installs("agy", own)
        .into_iter()
        .map(resolve_symlinks)
        .collect()
}

pub fn find_agy() -> Option<PathBuf> {
    crate::detect::selected_bin("antigravity", agy_candidates())
}

pub(super) async fn find_agy_working() -> Option<(PathBuf, crate::detect::BinProbe)> {
    crate::detect::select_working("antigravity", agy_candidates(), None).await
}
