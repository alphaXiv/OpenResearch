use std::process::{Child, Command, Stdio};

pub fn open_browser(url: &str, activation_token: Option<&str>) {
    launch(url, activation_token);
}

pub fn open_dashboard(
    url: &str,
    mode: account::telemetry::UpLaunchMode,
) -> Option<tokio::task::JoinHandle<()>> {
    let Some(mut child) = launch(url, None) else {
        account::telemetry::capture(account::telemetry::Event::BrowserOpenFailed(mode));
        return None;
    };
    Some(tokio::spawn(async move {
        for _ in 0..50 {
            match child.try_wait() {
                Ok(Some(status)) if !status.success() => {
                    return account::telemetry::capture(
                        account::telemetry::Event::BrowserOpenFailed(mode),
                    )
                }
                Ok(None) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                _ => return,
            }
        }
    }))
}

fn launch(url: &str, activation_token: Option<&str>) -> Option<Child> {
    openers(url).into_iter().find_map(|mut cmd| {
        if let Some(token) = activation_token {
            cmd.env("XDG_ACTIVATION_TOKEN", token)
                .env("DESKTOP_STARTUP_ID", token);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    })
}

fn openers(url: &str) -> Vec<Command> {
    #[cfg(target_os = "macos")]
    {
        let mut c = system::process::command("open");
        c.arg(url);
        vec![c]
    }
    #[cfg(target_os = "windows")]
    {
        vec![rundll("rundll32.exe", url)]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let mut xdg = system::process::command("xdg-open");
        xdg.arg(url);
        system::shell_env::restore_host_gui_env(&mut xdg);
        if is_wsl() {
            // rundll32 first: it takes the URL as argv, while some wslview
            // builds re-parse it through `cmd /c start` and truncate at '&'
            // (login URLs carry one). The absolute path covers WSL configs
            // with appendWindowsPath=false — interop still executes it.
            let mut wslview = system::process::command("wslview");
            wslview.arg(url);
            return vec![
                rundll("rundll32.exe", url),
                rundll("/mnt/c/Windows/System32/rundll32.exe", url),
                wslview,
                xdg,
            ];
        }
        vec![xdg]
    }
}

#[cfg(not(target_os = "macos"))]
fn rundll(program: &str, url: &str) -> Command {
    let mut c = system::process::command(program);
    c.args(["url.dll,FileProtocolHandler", url]);
    c
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn is_wsl() -> bool {
    std::env::var_os("WSL_INTEROP").is_some()
        || std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"))
}
