use std::ffi::OsString;
use std::os::unix::process::CommandExt as _;
use std::path::Path;

const STAND_IN: &str = r#"
shell=$ORX_SSH_SHELL
case $2 in "exec "*) exec 2>>"$ORX_SSH_PROXY_LOG" ;; esac
case $2 in
  *" -F $0/"*) ;;
  *) SHELL=$shell; unset ORX_SSH_SHELL ORX_SSH_PROXY_LOG ;;
esac
exec "$shell" "$@"
"#;

pub(crate) fn environment(proxy_log: &Path) -> std::io::Result<[(&'static str, OsString); 3]> {
    let shell = system::shell_env::var("SHELL")
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    Ok([
        ("SHELL", system::paths::spawnable_exe()?.into()),
        ("ORX_SSH_SHELL", shell),
        ("ORX_SSH_PROXY_LOG", proxy_log.into()),
    ])
}

pub fn stand_in() -> Option<std::io::Error> {
    std::env::var_os("ORX_SSH_SHELL")?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 || args[0] != "-c" {
        return None;
    }

    let error = system::process::command("/bin/sh")
        .args(["-c", STAND_IN])
        .arg(super::control_dir())
        .args(args)
        .stdin(std::process::Stdio::inherit())
        .exec();
    Some(error)
}
