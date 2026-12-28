#[cfg(feature = "test-hooks")]
use std::path::PathBuf;

pub use user_dirs::*;

mod user_dirs {
    use std::path::PathBuf;

    #[cfg(feature = "test-hooks")]
    fn test_home() -> Option<PathBuf> {
        Some(super::test_home())
    }

    #[cfg(not(feature = "test-hooks"))]
    fn test_home() -> Option<PathBuf> {
        None
    }

    pub fn home_dir() -> Option<PathBuf> {
        test_home().or_else(dirs::home_dir)
    }

    pub fn cache_dir() -> Option<PathBuf> {
        test_home()
            .map(|home| home.join(".cache"))
            .or_else(dirs::cache_dir)
    }

    pub fn data_local_dir() -> Option<PathBuf> {
        test_home()
            .map(|home| home.join(".local/share"))
            .or_else(dirs::data_local_dir)
    }

    #[cfg(windows)]
    pub fn roaming_config_dir() -> Option<PathBuf> {
        test_home()
            .map(|home| home.join("AppData/Roaming"))
            .or_else(dirs::config_dir)
    }
}

/// Stands in for `$HOME` and the XDG dirs under test: one fresh, existing
/// directory per process, so no test reads or writes the user's config or data.
/// Its name stays short: fixtures nest git objects under it, within Windows' 260-character paths.
#[cfg(feature = "test-hooks")]
pub static TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(feature = "test-hooks")]
pub fn test_home() -> PathBuf {
    TEST_HOME
        .get_or_init(|| {
            let home = std::env::temp_dir().join(format!(
                "orx-test-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            ));
            std::fs::create_dir_all(&home).unwrap();
            home
        })
        .clone()
}
