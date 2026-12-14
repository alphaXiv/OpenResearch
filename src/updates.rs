pub use orx_account::updates::*;

#[cfg(unix)]
pub fn relaunch() -> std::io::Error {
    let args = relaunch_args(std::env::args_os().skip(1));
    #[cfg(all(desktop_app, target_os = "linux"))]
    if let Some(appimage) = running_appimage() {
        let mut server = crate::process::command(appimage);
        // Or the new AppRun would save this image's GTK settings as the session's.
        crate::local::shell_env::restore_host_gui_env(&mut server);
        return crate::commands::up::exec(server.arg("server").args(args));
    }
    // Not the canonical helper: the launch path is what the installer swapped
    // under, and canonicalizing a replaced binary would pin the old inode.
    let Ok(exe) = crate::paths::spawnable_exe() else {
        return std::io::Error::other("could not resolve the running executable");
    };
    crate::commands::up::exec(crate::process::command(exe).args(args))
}

#[cfg(windows)]
pub fn relaunch() -> std::io::Error {
    windows_relaunch(relaunch_args(std::env::args_os().skip(1)))
}

fn relaunch_args(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = args.collect();
    if !args.iter().any(|arg| arg == "--no-browser") {
        args.push("--no-browser".into());
    }
    args
}

#[cfg(windows)]
fn windows_relaunch(args: Vec<std::ffi::OsString>) -> std::io::Error {
    let Ok(exe) = std::env::current_exe() else {
        return std::io::Error::other("could not resolve the running executable");
    };
    let spawned = crate::process::command(exe)
        .args(args)
        .env(
            windows::RELAUNCH_WAIT_PID_ENV,
            std::process::id().to_string(),
        )
        .stderr(crate::commands::up::successor_stderr())
        .spawn();
    match spawned {
        Ok(child) => {
            let named = crate::commands::remote_host::canonical_data_dir().and_then(|data_dir| {
                crate::commands::remote_host::ServerDescriptor::announce_relaunch(
                    &data_dir,
                    Some(child.id()),
                )
            });
            if let Err(error) = named {
                eprintln!("orx up: could not name the restarted server: {error:#}");
            }
            eprintln!(
                "orx up: continuing as process {} in this console",
                child.id()
            );
            crate::commands::up::flush_stderr();
            std::process::exit(0)
        }
        Err(err) => err,
    }
}

pub(crate) fn stale_up_warning() -> Option<String> {
    let served = crate::commands::remote_host::canonical_data_dir()
        .ok()
        .and_then(|data_dir| crate::commands::remote_host::served_version(&data_dir));
    let up_version = served
        .or_else(|| std::env::var(crate::local::chat::UP_VERSION_ENV).ok())
        .and_then(|version| semver::Version::parse(&version).ok());
    (matches!(crate::local::chat::trusted_up_port(), Ok(Some(_)))
        && up_version.is_none_or(|version| is_outdated(&version, &current_version())))
    .then(|| {
        format!(
            "{WARNING_LABEL} this session's `orx up` is older than orx {} and still runs its \
             old code, so runs it launches and sandboxes it builds miss this version's fixes. \
             Ask the user to restart `orx up` (or click Restart in the dashboard's update \
             banner) once no chats are running.",
            current_version()
        )
    })
}
