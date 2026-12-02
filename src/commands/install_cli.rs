use std::path::{Path, PathBuf};

use crate::error::{anyhow, Result};
use crate::updates::{self, InstallChannel};

pub struct Installed {
    pub link: PathBuf,
    pub target: PathBuf,
    pub on_path: bool,
    pub already_current: bool,
}

pub fn install(force: bool) -> Result<Installed> {
    let target = bundle_cli_path()?;
    if !target.exists() {
        return Err(anyhow!(
            "{} does not exist, so there is nothing to link.",
            target.display()
        ));
    }
    let dir = local_bin();
    std::fs::create_dir_all(&dir)
        .map_err(|e| anyhow!("Could not create {}: {}", dir.display(), e))?;
    let link = dir.join("orx");

    if std::fs::read_link(&link).is_ok_and(|current| current == target) {
        return Ok(Installed {
            link,
            target,
            on_path: dir_on_path(&dir),
            already_current: true,
        });
    }

    if let Some(existing) = other_orx_on_path(&link) {
        if !force {
            return Err(anyhow!(
                "orx is already on your PATH at {}.\nLinking the app's binary would leave two \
                 copies competing, on possibly different versions.\nRe-run with --force to give \
                 the app's copy precedence anyway.",
                existing.display()
            ));
        }
    }

    match std::fs::symlink_metadata(&link) {
        Ok(meta) if meta.is_symlink() => {
            std::fs::remove_file(&link)
                .map_err(|e| anyhow!("Could not replace {}: {}", link.display(), e))?;
        }
        Ok(meta) => {
            if !force {
                return Err(anyhow!(
                    "{} already exists and is not a symlink.\nRe-run with --force to replace it.",
                    link.display()
                ));
            }
            let removed = if meta.is_dir() {
                std::fs::remove_dir_all(&link)
            } else {
                std::fs::remove_file(&link)
            };
            removed.map_err(|e| anyhow!("Could not replace {}: {}", link.display(), e))?;
        }
        Err(_) => {}
    }

    crate::local::native_store::create_symlink(&target, &link).map_err(|e| {
        anyhow!(
            "Could not link {} -> {}: {}",
            link.display(),
            target.display(),
            e
        )
    })?;

    Ok(Installed {
        on_path: dir_on_path(&dir),
        link,
        target,
        already_current: false,
    })
}

pub async fn run(args: crate::InstallCliArgs) -> Result<()> {
    let installed = install(args.force)?;
    if installed.already_current {
        println!("orx is already linked at {}.", installed.link.display());
    } else {
        println!(
            "✓ Linked {} -> {}",
            installed.link.display(),
            installed.target.display()
        );
    }
    if !installed.on_path {
        let dir = installed.link.parent().unwrap_or(&installed.link);
        println!(
            "\n{} is not on your PATH. Add this to your shell profile:\n\n  export PATH=\"{}:$PATH\"",
            dir.display(),
            dir.display()
        );
    }
    Ok(())
}

fn bundle_cli_path() -> Result<PathBuf> {
    match updates::current_channel()? {
        InstallChannel::AppBundle(root) => Ok(root.join("Contents/MacOS/orx")),
        channel => Err(anyhow!(
            "`orx install-cli` links the macOS app's binary onto your PATH, but this orx is a \
             {} install that is already on it.",
            channel.as_str()
        )),
    }
}

fn local_bin() -> PathBuf {
    crate::config::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("bin")
}

fn dir_on_path(dir: &Path) -> bool {
    let Some(paths) = crate::local::shell_env::search_path() else {
        return false;
    };
    std::env::split_paths(&paths).any(|entry| entry == dir)
}

fn other_orx_on_path(link: &Path) -> Option<PathBuf> {
    let paths = crate::local::shell_env::search_path()?;
    let link_real = crate::paths::canonicalize(link);
    std::env::split_paths(&paths)
        .filter(|dir| !dir.as_os_str().is_empty())
        .filter_map(|dir| crate::local::shell_env::find_in_dir(&dir, "orx"))
        .find(
            |candidate| match (crate::paths::canonicalize(candidate), &link_real) {
                (Ok(candidate), Ok(link)) => &candidate != link,
                _ => candidate != link,
            },
        )
}
