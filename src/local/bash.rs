pub fn local_run_command(command: &str) -> std::borrow::Cow<'_, str> {
    #[cfg(windows)]
    {
        let head = command.trim_start();
        let executable = match head.chars().next() {
            Some(quote @ ('\'' | '"')) => match head[1..].split_once(quote) {
                Some((executable, rest))
                    if rest.is_empty()
                        || rest.starts_with(char::is_whitespace)
                        || rest.starts_with([';', '&', '|', '<', '>']) =>
                {
                    executable
                }
                _ => "",
            },
            _ => head.split_whitespace().next().unwrap_or_default(),
        };
        if !head.starts_with(['\'', '"'])
            && executable.contains(['=', ';', '&', '|', '<', '>', '(', ')', '`'])
        {
            return command.into();
        }
        let executable = executable.rsplit(['/', '\\']).next().unwrap_or_default();
        if executable.eq_ignore_ascii_case("cmd")
            || executable.eq_ignore_ascii_case("cmd.exe")
            || matches!(executable, "$COMSPEC" | "${COMSPEC}")
        {
            let leading = &command[..command.len() - head.len()];
            return format!("{leading}MSYS2_ARG_CONV_EXCL='*' {head}").into();
        }
    }
    command.into()
}

#[cfg(windows)]
use std::path::{Path, PathBuf};

#[cfg(not(windows))]
pub fn program() -> std::ffi::OsString {
    "bash".into()
}

/// Falls back to Git's default path, not bare `bash`, which Windows resolves to the WSL launcher.
#[cfg(windows)]
pub fn program() -> std::ffi::OsString {
    usable_bash()
        .map(std::ffi::OsString::from)
        .unwrap_or_else(|| r"C:\Program Files\Git\bin\bash.exe".into())
}

#[cfg(windows)]
fn usable_bash() -> Option<PathBuf> {
    git_bash()
        .or_else(|| crate::local::shell_env::find("bash").filter(|bash| !is_wsl_launcher(bash)))
}

#[cfg(windows)]
pub fn missing_toolchain() -> Option<&'static str> {
    usable_bash().is_none().then_some(
        "Git for Windows not found — orx needs the bash it ships to run experiments. \
         Install it from the dashboard or from https://git-scm.com/download/win.",
    )
}

#[cfg(not(windows))]
pub fn missing_toolchain() -> Option<&'static str> {
    None
}

#[cfg(windows)]
fn git_root() -> Option<PathBuf> {
    install_root(&crate::local::shell_env::find("git")?)
}

#[cfg(windows)]
fn install_root(git: &Path) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    let root = git.parent()?.parent()?;
    if root.join("usr").is_dir() {
        return Some(root.to_path_buf());
    }
    let out = crate::process::command(git)
        .arg("--exec-path")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let exec_path = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    Some(exec_path.ancestors().nth(3)?.to_path_buf())
}

#[cfg(windows)]
fn git_bash() -> Option<PathBuf> {
    let root = git_root()?;
    [root.join(r"bin\bash.exe"), root.join(r"usr\bin\bash.exe")]
        .into_iter()
        .find(|candidate| candidate.is_file())
}

#[cfg(windows)]
pub fn path_with_toolchain(base: Option<std::ffi::OsString>) -> Option<std::ffi::OsString> {
    let root = git_root()?;
    let mut path = std::ffi::OsString::new();
    for dir in [r"usr\bin", r"mingw64\bin", "bin"] {
        let dir = root.join(dir);
        if dir.is_dir() {
            path.push(dir);
            path.push(crate::local::shell_env::PATH_LIST_SEPARATOR);
        }
    }
    if path.is_empty() {
        return None;
    }
    if let Some(base) = base.filter(|base| !base.is_empty()) {
        path.push(base);
    }
    Some(path)
}

#[cfg(not(windows))]
pub fn path_with_toolchain(_base: Option<std::ffi::OsString>) -> Option<std::ffi::OsString> {
    None
}

/// `/c/…`, not `C:/…`: GNU tar reads a drive colon as `host:path`.
#[cfg(windows)]
pub fn bash_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut head = text.chars();
    match (head.next(), head.next(), head.next()) {
        (Some(drive), Some(':'), Some('/')) if drive.is_ascii_alphabetic() => {
            format!("/{}/{}", drive.to_ascii_lowercase(), &text[3..])
        }
        _ => text,
    }
}

#[cfg(not(windows))]
pub fn bash_path(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(windows)]
fn is_wsl_launcher(bash: &Path) -> bool {
    bash.parent().is_some_and(|dir| {
        dir.as_os_str()
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(r"\system32")
    })
}
