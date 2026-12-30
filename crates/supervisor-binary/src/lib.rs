use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub const MAX_BOOTSTRAP_BINARY_LEN: u64 = 8 * 1024 * 1024;

#[cfg(unix)]
const CACHE_DIR: &str = "host-bin";

const EMBEDDED_HOSTS: &[(&str, &str, &str, &[u8])] =
    include!(concat!(env!("OUT_DIR"), "/host_binaries.rs"));

pub struct Binary {
    pub sha: String,
    pub bytes: Vec<u8>,
}

#[cfg(unix)]
fn this_machines_binary() -> Result<Binary> {
    let os = if cfg!(target_os = "macos") {
        "Darwin"
    } else {
        "Linux"
    };
    let host_os = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let embedded = EMBEDDED_HOSTS
        .iter()
        .any(|(embedded_os, embedded_arch, _, _)| {
            *embedded_os == host_os && *embedded_arch == std::env::consts::ARCH
        });
    let mut native = None;
    if (cfg!(debug_assertions) || !embedded) && std::env::var_os("ORX_HOST_BIN_DIR").is_none() {
        let executable = std::env::current_exe()?;
        if let Some(parent) = executable.parent() {
            let candidate = parent.join("orx-host");
            if candidate.is_file() {
                let bytes = std::fs::read(candidate)?;
                native = Some(Binary {
                    sha: format!("{:x}", Sha256::digest(&bytes)),
                    bytes,
                });
            }
        }
    }
    match native {
        Some(binary) => Ok(binary),
        None => binary(None, os, std::env::consts::ARCH),
    }
}

#[cfg(unix)]
pub fn local_binary(root: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let binary = this_machines_binary()?;
    let cache = root
        .parent()
        .ok_or_else(|| anyhow!("Local run root has no parent"))?
        .join(CACHE_DIR);
    std::fs::create_dir_all(&cache)?;
    std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700))?;
    let path = cache.join(format!("orx-host-{}", binary.sha));
    if path.try_exists()? {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        return Ok(path);
    }
    let temporary = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let installed = (|| -> Result<()> {
        system::process::write_executable(&temporary, 0o700, |file| file.write_all(&binary.bytes))?;
        std::fs::File::open(&temporary)?.sync_all()?;
        std::fs::rename(&temporary, &path)?;
        std::fs::File::open(&cache)?.sync_all()?;
        Ok(())
    })();
    if installed.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    installed.with_context(|| format!("Could not install {}", path.display()))?;
    Ok(path)
}

#[cfg(unix)]
pub fn old_local_binaries(data_dir: &Path) -> Result<Vec<PathBuf>> {
    let cache = data_dir.join(CACHE_DIR);
    let entries = match std::fs::read_dir(&cache) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("Could not list {}", cache.display()))
        }
    };
    let current = this_machines_binary()?.sha;
    let mut old = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(sha) = name.strip_prefix("orx-host-") else {
            continue;
        };
        let is_sha = sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit());
        if is_sha && sha != current {
            old.push(entry.path());
        }
    }
    Ok(old)
}

pub fn binary(directory: Option<&Path>, os: &str, arch: &str) -> Result<Binary> {
    let os = match os {
        "Linux" => "linux",
        "Darwin" => "darwin",
        _ => {
            return Err(anyhow!(Unsupported(format!(
                "orx-host runs on Linux and macOS, and this host runs {os}. Choose another host."
            ))))
        }
    };
    let arch = match arch {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        _ => {
            return Err(anyhow!(Unsupported(format!(
                "orx-host runs on x86_64 and arm64, and this host is {arch}. Choose another host."
            ))))
        }
    };
    let Some(directory) = directory
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("ORX_HOST_BIN_DIR").map(PathBuf::from))
    else {
        let (_, _, sha, bytes) = EMBEDDED_HOSTS
            .iter()
            .find(|(host_os, host_arch, _, _)| *host_os == os && *host_arch == arch)
            .ok_or_else(|| {
                anyhow!(Unsupported(format!(
                    "No orx-host for {os}-{arch}. Release builds embed hosts; for local development, keep orx-host beside orx. For SSH or other machines, run node scripts/build-host.mjs and set ORX_HOST_BIN_DIR to its output directory"
                )))
            })?;
        return Ok(Binary {
            sha: (*sha).into(),
            bytes: bytes.to_vec(),
        });
    };
    let universal = directory.join("orx-host-darwin-universal");
    let path = if os == "darwin" && universal.exists() {
        universal
    } else {
        directory.join(format!("orx-host-{os}-{arch}"))
    };
    let metadata = std::fs::metadata(&path).with_context(|| {
        format!(
            "Missing {}; run node scripts/build-host.mjs --out-dir {}",
            path.display(),
            directory.display()
        )
    })?;
    if metadata.len() == 0 || metadata.len() > MAX_BOOTSTRAP_BINARY_LEN {
        bail!(
            "orx-host binary must be between 1 byte and {MAX_BOOTSTRAP_BINARY_LEN} bytes: {}",
            path.display()
        );
    }
    let bytes = std::fs::read(&path)?;
    if bytes.len() as u64 != metadata.len() {
        bail!("orx-host binary changed while reading {}", path.display());
    }
    Ok(Binary {
        sha: format!("{:x}", Sha256::digest(&bytes)),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hosts_keep_their_digest_and_allow_directory_overrides() {
        for (_, _, sha, bytes) in EMBEDDED_HOSTS {
            assert_eq!(*sha, format!("{:x}", Sha256::digest(bytes)));
        }
        let directory =
            std::env::temp_dir().join(format!("orx-host-override-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        assert!(binary(Some(&directory), "Linux", "x86_64").is_err());
        std::fs::write(directory.join("orx-host-linux-x86_64"), b"explicit host").unwrap();
        let binary = binary(Some(&directory), "Linux", "x86_64").unwrap();
        assert_eq!(binary.bytes, b"explicit host");
        assert_eq!(
            binary.sha,
            format!("{:x}", Sha256::digest(b"explicit host"))
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
