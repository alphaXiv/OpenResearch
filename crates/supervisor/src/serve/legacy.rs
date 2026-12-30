use std::io;
use std::path::{Path, PathBuf};

pub fn directory(value: &str) -> io::Result<PathBuf> {
    let relative = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("$HOME/"));
    let components = relative.or_else(|| value.strip_prefix('/'));
    let valid = components.is_some_and(|value| {
        !value.is_empty()
            && value.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "._-+@".contains(c))
            })
    });
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "directory must be absolute or HOME-relative without shell metacharacters",
        ));
    }
    if let Some(relative) = relative {
        let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("HOME is unset"))?;
        if !Path::new(&home).is_absolute() {
            return Err(io::Error::other("HOME must be absolute"));
        }
        return Ok(PathBuf::from(home).join(relative));
    }
    Ok(PathBuf::from(value))
}
