#[cfg(all(desktop_app, target_os = "linux"))]
pub mod media;

#[cfg(target_os = "macos")]
pub(crate) fn is_bundle_exe_launch(exe: &std::path::Path, argv0: Option<&std::ffi::OsStr>) -> bool {
    let in_bundle = exe
        .parent()
        .is_some_and(|dir| dir.ends_with("Contents/MacOS"));
    let invoked_as_bundle_exe = argv0
        .map(std::path::Path::new)
        .and_then(std::path::Path::file_name)
        == exe.file_name();
    in_bundle && invoked_as_bundle_exe
}

/// Whether to enter GUI app mode. macOS `current_exe` reports the path the
/// process was *launched as*, symlink and all, so it is canonicalized first.
#[cfg(target_os = "macos")]
pub fn launched_as_app_bundle() -> bool {
    let Ok(exe) = std::env::current_exe().and_then(system::paths::canonicalize) else {
        return false;
    };
    is_bundle_exe_launch(&exe, std::env::args_os().next().as_deref())
}

#[cfg(all(desktop_app, not(target_os = "macos")))]
pub const APP_ARG: &str = "app";

#[cfg(all(desktop_app, not(target_os = "macos")))]
const LINK_SCHEME: &str = "openresearch:";

#[cfg(all(desktop_app, not(target_os = "macos")))]
pub const APP_NO_TELEMETRY_ENV: &str = "ORX_APP_NO_TELEMETRY";

#[cfg(all(desktop_app, not(target_os = "macos")))]
pub fn launched_with_app_arg() -> bool {
    app_launch(std::env::args_os().skip(1)).is_some()
}

#[cfg(all(desktop_app, not(target_os = "macos")))]
fn launch_link() -> Option<String> {
    app_launch(std::env::args_os().skip(1)).flatten()
}

#[cfg(all(desktop_app, not(target_os = "macos")))]
fn app_launch(mut args: impl Iterator<Item = std::ffi::OsString>) -> Option<Option<String>> {
    if args.next()? != APP_ARG {
        return None;
    }
    let link = match args.next() {
        None => None,
        Some(arg) => match arg.to_str().and_then(app_link) {
            Some(link) => Some(link),
            None if arg.to_string_lossy().to_ascii_lowercase().ends_with(".orx") => None,
            None => return None,
        },
    };
    args.next().is_none().then_some(link)
}

#[cfg(all(desktop_app, not(target_os = "macos")))]
fn app_link(arg: &str) -> Option<String> {
    let starts_with = |prefix: &str| {
        arg.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    };
    if starts_with(LINK_SCHEME) {
        return Some(arg.to_string());
    }
    let url = if starts_with("file:") {
        url::Url::parse(arg).ok()?
    } else {
        url::Url::from_file_path(arg).ok()?
    };
    link_path(url.as_str()).map(|_| url.into())
}

#[cfg(all(desktop_app, target_os = "linux"))]
fn install_desktop_entry() {
    let (Some(appimage), Some(data)) = (
        crate::updates::running_appimage(),
        system::paths::data_local_dir(),
    ) else {
        return;
    };
    let icon = data.join("icons/hicolor/256x256/apps/openresearch.png");
    let (Some(appimage), Some(icon_path)) = (appimage.to_str(), icon.to_str()) else {
        return;
    };
    let entry = desktop_entry(appimage, icon_path);
    let mime = data.join("mime");
    let registration_changed = || -> std::io::Result<bool> {
        write_if_changed(
            &icon,
            include_bytes!("../../../../packaging/linux/OpenResearch.png"),
        )?;
        let file_type = write_if_changed(
            &mime.join("packages/openresearch.xml"),
            include_bytes!("../../../../packaging/linux/openresearch-mime.xml"),
        )?;
        let listed = write_if_changed(
            &data.join("applications/openresearch.desktop"),
            entry.as_bytes(),
        )?;
        Ok(file_type || listed)
    };
    match registration_changed() {
        Ok(true) => {
            let mut update_mime = system::process::command("update-mime-database");
            update_mime.arg(&mime);
            let mut handler = system::process::command("xdg-mime");
            handler.args([
                "default",
                "openresearch.desktop",
                "x-scheme-handler/openresearch",
                "application/x-openresearch-project",
            ]);
            for command in [&mut update_mime, &mut handler] {
                system::shell_env::restore_host_gui_env(command);
            }
            std::thread::spawn(move || {
                for mut command in [update_mime, handler] {
                    match command.output() {
                        Ok(out) if out.status.success() => {}
                        Ok(out) => eprintln!(
                            "openresearch app: could not register OpenResearch links and files: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ),
                        Err(err) => eprintln!(
                            "openresearch app: could not register OpenResearch links and files: {err}"
                        ),
                    }
                }
            });
        }
        Ok(false) => {}
        Err(err) => {
            eprintln!("openresearch app: could not add OpenResearch to your applications: {err}")
        }
    }
}

#[cfg(all(desktop_app, target_os = "linux"))]
fn write_if_changed(path: &std::path::Path, contents: &[u8]) -> std::io::Result<bool> {
    if std::fs::read(path).is_ok_and(|current| current == contents) {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, contents)?;
    Ok(true)
}

#[cfg(all(desktop_app, target_os = "linux"))]
fn desktop_entry(appimage: &str, icon: &str) -> String {
    let string = |value: &str| value.replace('\\', "\\\\");
    let mut arg = String::new();
    for c in appimage.chars() {
        match c {
            '"' | '`' | '$' | '\\' => arg.extend(['\\', c]),
            '%' => arg.push_str("%%"),
            c => arg.push(c),
        }
    }
    include_str!("../../../../packaging/linux/OpenResearch.desktop")
        .lines()
        .map(|line| match line.split_once('=') {
            Some(("Exec", _)) => {
                format!(
                    "Exec=\"{}\" %u\nTryExec={}\n",
                    string(&arg),
                    string(appimage)
                )
            }
            Some(("Icon", _)) => format!("Icon={}\n", string(icon)),
            _ => format!("{line}\n"),
        })
        .collect()
}

#[cfg(desktop_app)]
#[derive(Clone, Copy)]
enum CloseAnswer {
    Background,
    Quit,
    Cancel,
}

#[cfg(desktop_app)]
fn close_alert_description(work: &runs::PendingWork) -> String {
    use runs::AfterQuit;
    use system::holds::SessionKind;

    let mut lines = Vec::new();
    let runs = |fate| work.runs.iter().filter(move |run| run.after_quit == fate);
    if runs(AfterQuit::NeedsApp).next().is_some() {
        lines.push("Force Quit stops the experiments that need OpenResearch open.".to_string());
    }
    if work
        .sessions
        .iter()
        .any(|session| session.kind == SessionKind::DataDirectoryMove)
    {
        lines.push("Force Quit interrupts the data folder move.".to_string());
    }
    let mut section = |heading: &str, items: Vec<String>| {
        if !items.is_empty() {
            lines.push(format!("\n{heading}"));
            lines.extend(items.into_iter().map(|item| format!("• {item}")));
        }
    };

    let agents = work.agents.iter().map(|agent| {
        let title = agent.title.as_deref().unwrap_or("Untitled");
        match &agent.project {
            Some(project) => format!("{title} ({project})"),
            None => title.to_string(),
        }
    });
    section("Agents stop when you quit:", agents.collect());
    let sessions = work.sessions.iter().map(|session| {
        let detail = session.detail.as_deref().unwrap_or_default();
        let name = match session.kind {
            SessionKind::Terminal => "Terminal".to_string(),
            SessionKind::Command => format!("Running {detail}"),
            SessionKind::SignIn => format!("Signing in to {detail}"),
            SessionKind::AgentSetup => format!("Setting up {detail}"),
            SessionKind::Ssh => format!("SSH session to {detail}"),
            SessionKind::Share => "Publishing a project link".to_string(),
            SessionKind::Import => "Importing a project".to_string(),
            SessionKind::DataDirectoryMove => "Moving the data folder".to_string(),
        };
        match &session.project {
            Some(project) => format!("{name} ({project})"),
            None => name,
        }
    });
    section("Tasks that stop when you quit:", sessions.collect());
    let needs_app = runs(AfterQuit::NeedsApp).map(|run| {
        let reason = match run.backend.as_deref() {
            Some("local_job") => "runs on this computer",
            Some("tinker_job") => "runs on this computer and trains on Tinker",
            Some("vercel_job") => {
                "without OpenResearch, the sandbox bills until its time limit and the log is lost"
            }
            Some("openresearch_job") => {
                "without OpenResearch, the result is lost when the box shuts down"
            }
            _ => return run.name.clone(),
        };
        format!("{}: {reason}", run.name)
    });
    section(
        "Experiments that need OpenResearch open until they finish:",
        needs_app.collect(),
    );
    section(
        "Experiments that keep running and report when OpenResearch next opens:",
        runs(AfterQuit::Continues)
            .map(|run| run.name.clone())
            .collect(),
    );
    lines.join("\n").trim_start().to_string()
}

#[cfg(desktop_app)]
static WINDOWLESS: std::sync::LazyLock<tokio::sync::watch::Sender<bool>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(false).0);

#[cfg(desktop_app)]
fn windowless() -> bool {
    *WINDOWLESS.borrow()
}

#[cfg(target_os = "macos")]
fn native_quit_goes_through_window(system_reason: Option<u32>) -> bool {
    system_reason.is_none()
}

#[cfg(desktop_app)]
const APP_PORT: u16 = 4792;

#[cfg(desktop_app)]
fn can_self_update_app() -> bool {
    !crate::updates::opted_out()
        && crate::updates::current_channel().is_ok_and(crate::updates::InstallChannel::self_updates)
}

#[cfg(desktop_app)]
fn needs_newer_orx(reason: &str) -> bool {
    reason.contains("was written by a newer orx")
        || reason.contains("A newer OpenResearch remote host")
}

#[cfg(desktop_app)]
pub async fn run() {
    #[cfg(not(target_os = "macos"))]
    let (focus_requests, link) = {
        crate::updates::await_replaced_parent();
        let link = launch_link();
        match instance::claim(link.as_deref()) {
            Some(requests) => (requests, link),
            None => return,
        }
    };
    #[cfg(windows)]
    if wry::webview_version().is_err() {
        let answer = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("OpenResearch can't open its window")
            .set_description("Microsoft Edge WebView2, which shows the window, is missing or damaged. Repairing it takes about a minute and may need an administrator. OpenResearch opens when it's done.")
            .set_buttons(rfd::MessageButtons::OkCancelCustom("Repair".into(), "Quit".into()))
            .show();
        if answer != rfd::MessageDialogResult::Custom("Repair".into()) {
            return;
        }
        if let Err(error) = crate::updates::windows::repair_webview2().await {
            crate::show_error_dialog(&format!("Could not repair WebView2.\n\n{error}"));
            return;
        }
    }
    crate::updates::note_startup_image();
    #[cfg(target_os = "linux")]
    hydrate_shell_env().await;
    #[cfg(target_os = "linux")]
    install_desktop_entry();
    let _telemetry = account::telemetry::TelemetrySession::start_app(crate::OWNERS);
    #[cfg(target_os = "linux")]
    let media_available = media::available().await;
    #[cfg(target_os = "macos")]
    tokio::spawn(load_keychain_ssh_keys());
    let discovered = match crate::commands::remote_host::canonical_data_dir() {
        Ok(data_dir) => crate::commands::remote_host::ServerDescriptor::live(&data_dir).await,
        Err(error) => Err(error),
    };
    #[cfg(unix)]
    let mut remote_host_port: Option<u16> = None;
    #[cfg(not(unix))]
    let remote_host_port: Option<u16> = None;
    let mut initial_stop: Option<imp::ServerStop> = None;
    match discovered {
        Ok(Some(server)) => {
            let remote_auth_server = if server.remote_host {
                Ok(true)
            } else {
                crate::commands::remote_host::is_remote_auth_server(server.port).await
            };
            match remote_auth_server {
                Ok(true) => {
                    #[cfg(unix)]
                    {
                        remote_host_port = Some(server.port);
                    }
                    #[cfg(not(unix))]
                    {
                        initial_stop = Some(imp::ServerStop::message(format!(
                            "An OpenResearch remote host is already running on port {}.",
                            server.port
                        )));
                    }
                }
                Ok(false) => {
                    #[cfg(target_os = "macos")]
                    imp::run_event_loop(server.port, imp::ServerLaunch::External);
                    #[cfg(not(target_os = "macos"))]
                    imp::run_event_loop(
                        server.port,
                        imp::ServerLaunch::External,
                        #[cfg(target_os = "linux")]
                        media_available,
                        focus_requests,
                        link.as_deref().and_then(link_path),
                    );
                    return;
                }
                Err(error) => {
                    initial_stop = Some(imp::ServerStop::message(format!("{error:#}")));
                }
            }
        }
        Ok(None) => {}
        Err(error) => {
            crate::show_error_dialog(&format!("{error:#}"));
            return;
        }
    }
    // After the relaunch of an app from before the window outlived its server, keep its port,
    // as after a crash the port the agents it left running call. Otherwise a fixed port, since
    // the window's localStorage is keyed by origin, falling back to an ephemeral one when a
    // terminal `orx up` or another app holds it.
    let port_is_free = |port: &u16| {
        remote_host_port != Some(*port) && std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok()
    };
    let port = std::env::var(crate::updates::APP_RELAUNCH_PORT_ENV)
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
        .filter(port_is_free)
        .or_else(|| crate::commands::up::kept_agents_port().filter(port_is_free))
        .or_else(|| Some(APP_PORT).filter(port_is_free))
        .unwrap_or_else(|| {
            std::net::TcpListener::bind(("127.0.0.1", 0))
                .and_then(|l| l.local_addr())
                .map(|a| a.port())
                .unwrap_or(4791)
        });
    let launch = match initial_stop {
        Some(stop) => imp::ServerLaunch::Stopped(stop),
        None => imp::ServerLaunch::Managed(start_server(port)),
    };
    #[cfg(target_os = "macos")]
    imp::run_event_loop(port, launch);
    #[cfg(not(target_os = "macos"))]
    imp::run_event_loop(
        port,
        launch,
        #[cfg(target_os = "linux")]
        media_available,
        focus_requests,
        link.as_deref().and_then(link_path),
    );
}

#[cfg(target_os = "macos")]
async fn load_keychain_ssh_keys() {
    let loaded = system::process::tokio_command("/usr/bin/ssh-add")
        .arg("--apple-load-keychain")
        .stdin(std::process::Stdio::null())
        .output()
        .await;
    match loaded {
        Ok(output) if output.status.success() => {}
        Ok(output) => eprintln!(
            "openresearch app: could not load the SSH keys saved in Keychain: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => eprintln!("openresearch app: could not run ssh-add: {error}"),
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
pub fn run_dev(port: u16) {
    imp::run_event_loop(port, imp::ServerLaunch::External);
}

#[cfg(desktop_app)]
fn start_server(port: u16) -> std::io::Result<std::process::Child> {
    #[cfg(target_os = "linux")]
    let mut server = match crate::updates::running_appimage() {
        Some(appimage) => {
            let mut server = system::process::command(appimage);
            system::shell_env::restore_host_gui_env(&mut server);
            server.arg("server");
            server
        }
        None => system::process::command(system::paths::spawnable_exe()?),
    };
    #[cfg(not(target_os = "linux"))]
    let mut server = system::process::command(system::paths::spawnable_exe()?);
    #[cfg(not(target_os = "macos"))]
    if std::env::var_os(APP_NO_TELEMETRY_ENV).is_some() {
        server.arg("--no-telemetry");
    }
    server
        .args(["up", "--app-window", "--port", &port.to_string()])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
}

#[cfg(desktop_app)]
async fn ask_server<C: crate::commands::up::command::Command>(
    port: u16,
) -> anyhow::Result<reqwest::Response> {
    let method = C::METHOD.ok_or_else(|| anyhow::anyhow!("{} has no route", C::NAME))?;
    let response = system::net::loopback_client()
        .build()?
        .request(method, format!("http://127.0.0.1:{port}{}", C::PATH))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await?;
    Ok(response.error_for_status()?)
}

#[cfg(desktop_app)]
async fn server_busy(port: u16) -> bool {
    let busy = async {
        let state: serde_json::Value =
            ask_server::<crate::commands::up::app_window::AppWindowState>(port)
                .await?
                .json()
                .await?;
        anyhow::Ok(state["busy"].as_bool())
    };
    busy.await.ok().flatten().unwrap_or(true)
}

#[cfg(all(desktop_app, unix))]
pub(crate) async fn hydrate_shell_env() {
    // Nonce, so rc-file chatter can't forge the fence around the values. The
    // leading `_` is load-bearing: `printf` reads `\0` plus up to three octal
    // digits, so a marker starting with a digit would be eaten by the escape.
    let marker = format!("__ORX_ENV_{}__", uuid::Uuid::new_v4().simple());
    let fallback = if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else {
        "/bin/sh"
    };
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| fallback.into());
    let reads = system::shell_env::IMPORTED
        .map(|key| format!(r#""${key}""#))
        .join(" ");
    let template = "%s\\0".repeat(system::shell_env::IMPORTED.len());
    let script = format!(r#"/bin/sh -c 'printf "{marker}{template}{marker}" {reads}'"#);
    let mut probe = system::process::tokio_command(&shell);
    probe
        .args(["-ilc".to_string(), script])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    system::shell_env::restore_host_gui_env(probe.as_std_mut());
    let mut answer = tokio::spawn(tokio::time::timeout(
        std::time::Duration::from_secs(60),
        probe.output(),
    ));
    match tokio::time::timeout(std::time::Duration::from_secs(5), &mut answer).await {
        Ok(out) => adopt_probe(out, &shell, &marker, false),
        Err(_) => {
            eprintln!(
                "openresearch app: {shell:?} did not answer within 5s; using the inherited \
                 environment (a later answer supplies PATH)"
            );
            tokio::spawn(async move { adopt_probe(answer.await, &shell, &marker, true) });
        }
    }
}

#[cfg(all(desktop_app, unix))]
fn adopt_probe(
    out: Result<
        Result<std::io::Result<std::process::Output>, tokio::time::error::Elapsed>,
        tokio::task::JoinError,
    >,
    shell: &std::ffi::OsStr,
    marker: &str,
    late: bool,
) {
    let out = match out {
        Ok(Ok(Ok(out))) => out,
        Ok(Ok(Err(err))) => {
            eprintln!(
                "openresearch app: could not run {shell:?}: {err}; using the inherited environment"
            );
            return;
        }
        Ok(Err(_)) => {
            eprintln!(
                "openresearch app: {shell:?} did not answer within 60s; using the inherited \
                 environment"
            );
            return;
        }
        Err(err) => {
            eprintln!(
                "openresearch app: probing {shell:?} failed: {err}; using the inherited \
                 environment"
            );
            return;
        }
    };
    // The markers are the success signal, not the exit status — an interactive
    // rc file routinely ends on a failing command.
    match system::shell_env::parse_probe(&String::from_utf8_lossy(&out.stdout), marker) {
        Some(mut vars) => {
            if late {
                vars.retain(|key, _| *key == "PATH");
            }
            let adopted: Vec<String> = system::shell_env::IMPORTED
                .iter()
                .filter_map(|key| Some(format!("{key}={:?}", vars.get(key)?)))
                .collect();
            eprintln!(
                "openresearch app: adopted the shell environment{}: {}",
                if late { " late (PATH only)" } else { "" },
                adopted.join(" ")
            );
            system::shell_env::set(vars);
        }
        None => eprintln!(
            "openresearch app: the environment probe returned nothing usable; using the inherited \
             environment. shell stderr: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

#[cfg(desktop_app)]
fn is_dashboard_url(url: &str, origin: &str) -> bool {
    url.strip_prefix(origin)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(desktop_app)]
fn opens_in_browser(url: &str) -> bool {
    [
        "http:",
        "https:",
        "mailto:",
        "linear://alphaxiv/team/ORX/new?",
    ]
    .iter()
    .any(|scheme| url.starts_with(scheme))
}

#[cfg(desktop_app)]
fn deep_link_path(url: &url::Url) -> Option<String> {
    if url.scheme() == "file" {
        let file = url.to_file_path().ok()?;
        let shared = file.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case(crate::local::share::EXTENSION)
        });
        return shared.then(|| {
            format!(
                "/open?file={}",
                urlencoding::encode(&file.to_string_lossy())
            )
        });
    }
    let path = url.path();
    if url.scheme() == "openresearch" && url.host_str() == Some("p") {
        let slug = account::openresearch::published_project_slug(path.trim_start_matches('/'))?;
        return Some(format!("/open?shared={slug}"));
    }
    if url.scheme() != "openresearch" || url.host_str() != Some("reproduce") || path.len() < 2 {
        return None;
    }
    Some(format!("/reproduce{path}"))
}

#[cfg(desktop_app)]
fn link_path(link: &str) -> Option<String> {
    deep_link_path(&url::Url::parse(link).ok()?)
}

#[cfg(windows)]
mod link_file {
    use std::path::Path;

    const NAME: &str = "app-link";

    pub(super) fn leave(dir: &Path, link: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let staged = dir.join(format!("{NAME}.{}", std::process::id()));
        std::fs::write(&staged, link)?;
        std::fs::rename(staged, dir.join(NAME))
    }

    pub(super) fn take(dir: &Path) -> Option<String> {
        let taken = dir.join(format!("{NAME}.taken"));
        std::fs::rename(dir.join(NAME), &taken).ok()?;
        let link = std::fs::read_to_string(&taken).ok();
        let _ = std::fs::remove_file(&taken);
        link.and_then(|link| super::app_link(&link))
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
mod instance {
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    const MUTEX: &str = r"Local\OpenResearchApp";
    const FOCUS_EVENT: &str = r"Local\OpenResearchAppFocus";

    pub(super) struct FocusRequests {
        event: HANDLE,
        link_dir: Option<PathBuf>,
    }

    // SAFETY: an event handle may be waited on from any thread.
    unsafe impl Send for FocusRequests {}

    pub(super) fn claim(link: Option<&str>) -> Option<FocusRequests> {
        let link_dir = system::paths::data_local_dir().map(|dir| dir.join("OpenResearch"));
        // Bound before the calls, so no drop runs between CreateMutexW and GetLastError.
        let (event_name, mutex_name) = (super::wide(FOCUS_EVENT), super::wide(MUTEX));
        // SAFETY: both names are NUL-terminated and outlive the calls; null security
        // attributes are allowed. The handles stay open on purpose: the claim lasts until exit.
        let (event, running) = unsafe {
            let event = CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr());
            CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
            (event, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if running {
            if let (Some(link), Some(dir)) = (link, &link_dir) {
                if let Err(error) = super::link_file::leave(dir, link) {
                    eprintln!("openresearch app: could not pass the link on: {error}");
                }
            }
            // SAFETY: plain syscalls on the event opened above.
            unsafe {
                // Windows lets the running app take the foreground only with our leave.
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(event);
                CloseHandle(event);
            }
            return None;
        }
        if let Some(dir) = &link_dir {
            let _ = super::link_file::take(dir);
        }
        Some(FocusRequests { event, link_dir })
    }

    impl FocusRequests {
        pub(super) fn listen(self, on_request: impl Fn(Option<String>) + Send + 'static) {
            std::thread::spawn(move || {
                while self.wait() {
                    on_request(self.link_dir.as_deref().and_then(super::link_file::take));
                }
            });
        }

        fn wait(&self) -> bool {
            // SAFETY: waits on the event this process created and never closes.
            unsafe { WaitForSingleObject(self.event, INFINITE) == WAIT_OBJECT_0 }
        }
    }
}

#[cfg(all(desktop_app, target_os = "linux"))]
mod instance {
    use std::fs::{File, OpenOptions, TryLockError};
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    pub(super) struct FocusRequests(Option<UnixListener>);

    fn claim_paths() -> Option<(PathBuf, String)> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute() && is_private(dir));
        if let Some(dir) = runtime {
            return Some((dir, "openresearch-app".to_string()));
        }
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
        let dir = system::paths::cache_dir()?.join("openresearch");
        Some((dir, format!("openresearch-app-{}", host.trim())))
    }

    fn is_private(dir: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid has no failure mode.
        let uid = unsafe { libc::getuid() };
        std::fs::metadata(dir).is_ok_and(|meta| meta.uid() == uid && meta.mode() & 0o022 == 0)
    }

    pub(super) fn claim(link: Option<&str>) -> Option<FocusRequests> {
        let Some((dir, name)) = claim_paths() else {
            eprintln!(
                "openresearch app: found no private directory for the app lock; a second \
                 launch will open another window"
            );
            return Some(FocusRequests(None));
        };
        claim_at(&dir, &name, Duration::from_secs(5), link)
    }

    fn claim_at(
        dir: &Path,
        name: &str,
        wait: Duration,
        link: Option<&str>,
    ) -> Option<FocusRequests> {
        let socket = dir.join(format!("{name}.sock"));
        let lock_path = dir.join(format!("{name}.lock"));
        let lock = std::fs::create_dir_all(dir)
            .and_then(|()| {
                OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(&lock_path)
            })
            .and_then(|file| take_lock(file, &socket, wait, link));
        let lock = match lock {
            Ok(Some(file)) => Some(file),
            Ok(None) => return None,
            Err(error) => {
                eprintln!(
                    "openresearch app: could not lock {}: {error}; two launches at once may \
                     both open a window",
                    lock_path.display()
                );
                if hand_over(&socket, link) {
                    return None;
                }
                None
            }
        };
        let _ = std::fs::remove_file(&socket);
        match UnixListener::bind(&socket) {
            Ok(listener) => {
                std::mem::forget(lock);
                Some(FocusRequests(Some(listener)))
            }
            Err(error) => {
                eprintln!(
                    "openresearch app: could not bind {}: {error}; a second launch will open \
                     another window",
                    socket.display()
                );
                Some(FocusRequests(None))
            }
        }
    }

    fn take_lock(
        file: File,
        socket: &Path,
        wait: Duration,
        link: Option<&str>,
    ) -> std::io::Result<Option<system::lock::FileLock>> {
        let deadline = Instant::now() + wait;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(system::lock::FileLock::new(file))),
                Err(TryLockError::Error(error)) => return Err(error),
                Err(TryLockError::WouldBlock) => {}
            }
            if hand_over(socket, link) {
                return Ok(None);
            }
            if Instant::now() >= deadline {
                eprintln!(
                    "openresearch app: OpenResearch is already running but did not answer at {}",
                    socket.display()
                );
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn hand_over(socket: &Path, link: Option<&str>) -> bool {
        let Ok(mut stream) = UnixStream::connect(socket) else {
            return false;
        };
        if let Some(link) = link {
            let _ = stream.write_all(link.as_bytes());
        }
        true
    }

    fn read_link(stream: UnixStream) -> Option<String> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        let mut link = String::new();
        stream.take(8192).read_to_string(&mut link).ok()?;
        super::app_link(&link)
    }

    impl FocusRequests {
        pub(super) fn listen(self, on_request: impl Fn(Option<String>) + Send + 'static) {
            let Some(listener) = self.0 else {
                return;
            };
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    on_request(read_link(stream));
                }
            });
        }
    }
}

#[cfg(desktop_app)]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use tao::dpi::LogicalSize;
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    #[cfg(not(target_os = "linux"))]
    use tao::window::Theme;
    use tao::window::{Window, WindowBuilder};
    use wry::{NewWindowResponse, PageLoadEvent, WebView, WebViewBuilder};

    #[cfg(target_os = "macos")]
    use muda::{
        accelerator::Accelerator, AboutMetadata, CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem,
        MenuItemKind, PredefinedMenuItem, Submenu,
    };
    #[cfg(target_os = "macos")]
    use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol, Sel};
    #[cfg(target_os = "macos")]
    use objc2::MainThreadMarker;
    #[cfg(target_os = "macos")]
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSWritingToolsBehavior};
    #[cfg(target_os = "macos")]
    use objc2_foundation::NSString;
    #[cfg(target_os = "macos")]
    use objc2_web_kit::WKWebViewConfiguration;
    #[cfg(target_os = "macos")]
    use wry::{WebViewBuilderExtMacos, WebViewExtMacOS};

    pub(super) enum ServerLaunch {
        External,
        Managed(std::io::Result<std::process::Child>),
        Stopped(ServerStop),
    }

    #[derive(Clone, Copy)]
    enum StopAction {
        Restart,
        Update,
        Quit,
    }

    #[derive(Clone, Copy)]
    enum StartCard {
        Slow,
        Migrating,
    }

    enum UserEvent {
        SlowStart(Option<f64>),
        ServerReady,
        EngineBusy(bool),
        LoadTimedOut,
        SyncZoom,
        Zoom(ZoomAction),
        #[cfg(target_os = "macos")]
        Menu(MenuId),
        #[cfg(target_os = "macos")]
        MenuSpec(Vec<PageMenu>),
        #[cfg(target_os = "macos")]
        MenuState(HashMap<String, PageMenuState>),
        Focus(Option<String>),
        PageReady,
        Close,
        CloseAsked,
        CloseAnswer(super::CloseAnswer),
        ServerExited(ServerStop),
        AskAfterStop(ServerStop),
        StopAnswer(StopAction),
        StartServer,
        StartUpdate,
        UpdateFinished(Result<crate::commands::update::AppUpdateOutcome, String>),
        StoppedAsked,
        #[cfg(any(windows, target_os = "macos"))]
        SyncWindowState,
        #[cfg(target_os = "macos")]
        CopyScreenshot,
        #[cfg(target_os = "macos")]
        ScreenshotCopied(Result<(), String>),
    }

    #[derive(Clone, Copy)]
    enum ZoomAction {
        In,
        Out,
        Reset,
    }

    impl ZoomAction {
        fn next(self, percent: i32) -> i32 {
            match self {
                Self::In => (percent + 10).min(200),
                Self::Out => (percent - 10).max(50),
                Self::Reset => 100,
            }
        }
    }

    enum Quit {
        No,
        Flushing,
        ShuttingDown,
    }

    const SERVER_QUIT_WAIT: Duration = Duration::from_secs(16);

    static SERVER_PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

    enum Ask {
        No,
        Sent(Instant),
        Page,
        Alert,
        #[cfg(target_os = "macos")]
        OnLoad(Instant),
    }

    pub(super) fn run_event_loop(
        port: u16,
        launch: ServerLaunch,
        #[cfg(target_os = "linux")] media_available: bool,
        #[cfg(not(target_os = "macos"))] focus_requests: super::instance::FocusRequests,
        #[cfg(not(target_os = "macos"))] launch_path: Option<String>,
    ) {
        let external_server = matches!(launch, ServerLaunch::External);
        let starting_server = !matches!(launch, ServerLaunch::Stopped(_));
        let origin = format!(
            "http://{}:{port}",
            if external_server {
                "localhost"
            } else {
                "127.0.0.1"
            }
        );
        // Before GTK starts: the window class the dock matches to the desktop
        // entry's StartupWMClass.
        #[cfg(target_os = "linux")]
        gtk::glib::set_prgname(Some("OpenResearch"));
        let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
        EVENT_PROXY.with(|slot| *slot.borrow_mut() = Some(event_loop.create_proxy()));
        #[cfg(target_os = "macos")]
        if !external_server {
            intercept_native_quit();
        }

        if !external_server {
            let _ = SERVER_PORT.set(port);
        }
        match launch {
            ServerLaunch::External => {}
            ServerLaunch::Managed(Ok(server)) => watch_server(server, event_loop.create_proxy()),
            ServerLaunch::Managed(Err(error)) => {
                let _ = event_loop
                    .create_proxy()
                    .send_event(UserEvent::ServerExited(ServerStop::not_started(&error)));
            }
            ServerLaunch::Stopped(stop) => {
                let _ = event_loop
                    .create_proxy()
                    .send_event(UserEvent::ServerExited(stop));
            }
        }

        if !external_server {
            let lifecycle = event_loop.create_proxy();
            let mut visibility = super::WINDOWLESS.subscribe();
            tokio::spawn(async move {
                loop {
                    while !*visibility.borrow_and_update() {
                        if visibility.changed().await.is_err() {
                            return;
                        }
                        let _ = lifecycle.send_event(UserEvent::EngineBusy(true));
                    }
                    let busy = super::server_busy(port).await;
                    if lifecycle.send_event(UserEvent::EngineBusy(busy)).is_err() {
                        return;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                        result = visibility.changed() => {
                            if result.is_err() { return; }
                            let _ = lifecycle.send_event(UserEvent::EngineBusy(true));
                        }
                    }
                }
            });
        }

        let mut start =
            starting_server.then(|| await_start(external_server, port, event_loop.create_proxy()));

        #[cfg(not(target_os = "macos"))]
        {
            let focus = event_loop.create_proxy();
            focus_requests.listen(move |link| {
                let _ = focus.send_event(UserEvent::Focus(link));
            });
        }
        #[cfg(windows)]
        set_taskbar_identity();

        #[cfg(target_os = "macos")]
        let mut menu = Menu::new();
        #[cfg(target_os = "macos")]
        {
            let proxy = event_loop.create_proxy();
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                let action = match event.id.as_ref() {
                    "zoom-in" => Some(ZoomAction::In),
                    "zoom-out" => Some(ZoomAction::Out),
                    "zoom-reset" => Some(ZoomAction::Reset),
                    _ => None,
                };
                let event = match action {
                    _ if matches!(event.id.as_ref(), "app.quit" | "window.close") => {
                        UserEvent::Close
                    }
                    Some(action) => UserEvent::Zoom(action),
                    None => UserEvent::Menu(event.id),
                };
                let _ = proxy.send_event(event);
            }));
        }

        let window = WindowBuilder::new()
            .with_title("OpenResearch")
            .with_inner_size(LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0))
            .with_visible(false);
        #[cfg(target_os = "macos")]
        let window = {
            use tao::platform::macos::WindowBuilderExtMacOS;
            window
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_fullsize_content_view(true)
                .with_traffic_light_inset(tao::dpi::LogicalPosition::new(
                    TRAFFIC_LIGHTS_X,
                    2.0 + TRAFFIC_LIGHTS_CENTER_Y,
                ))
        };
        #[cfg(windows)]
        let window = {
            use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows};
            window
                .with_decorations(false)
                .with_undecorated_shadow(true)
                .with_window_icon(tao::window::Icon::from_resource(1, None).ok())
        };
        #[cfg(target_os = "linux")]
        let window = window.with_window_icon(linux_window_icon());
        let window = match window.build(&event_loop) {
            Ok(window) => Rc::new(window),
            Err(err) => {
                crate::show_error_dialog(&format!("Could not open the window: {err}"));
                return;
            }
        };

        #[cfg(target_os = "macos")]
        let material = true;
        #[cfg(windows)]
        let material = add_window_material(&window);
        #[cfg(target_os = "linux")]
        let material = false;

        let shown = Rc::new(Cell::new(false));
        let page_ready = Rc::new(Cell::new(false));
        let replaced = Rc::new(RefCell::new(HashMap::new()));
        let update_ipc_message = format!("server:update:{}", uuid::Uuid::new_v4());
        let update_ipc_script = format!(
            "(() => {{\
             const expectedOrigin = {};\
             const signed = {};\
             if (window.self !== window.top) return;\
             Object.defineProperty(window, '__orxRequestServerUpdate', {{\
               value: () => {{\
                 if (window.self === window.top && window.location.origin === expectedOrigin) {{\
                   window.ipc?.postMessage(signed);\
                 }}\
               }},\
               configurable: false,\
               writable: false,\
             }});\
             }})();",
            serde_json::to_string(&origin).unwrap_or_else(|_| "\"\"".into()),
            serde_json::to_string(&update_ipc_message).unwrap_or_else(|_| "\"\"".into()),
        );
        let builder = WebViewBuilder::new()
            .with_accept_first_mouse(true)
            .with_transparent(material)
            .with_initialization_script("window.__ORX_DESKTOP__ = true;")
            .with_initialization_script_for_main_only(update_ipc_script, true)
            .with_initialization_script_for_main_only(
                include_str!("desktop_zoom.js")
                    .replace("__ORX_ZOOM_PLATFORM__", std::env::consts::OS),
                false,
            )
            .with_new_window_req_handler({
                let window = window.clone();
                move |url, _features| {
                    open_outside(&window, &url);
                    NewWindowResponse::Deny
                }
            })
            .with_download_started_handler({
                let window = window.clone();
                let replaced = replaced.clone();
                move |url, path| choose_download_path(&window, url, path, &replaced)
            })
            .with_download_completed_handler(move |url, _path, success| {
                finish_replacing(&url, success, &replaced)
            })
            .with_document_title_changed_handler({
                let window = window.clone();
                move |title| window.set_title(&title)
            })
            .with_on_page_load_handler({
                let window = window.clone();
                let origin = origin.clone();
                let shown = shown.clone();
                let page_ready = page_ready.clone();
                let proxy = event_loop.create_proxy();
                move |event, url| {
                    if matches!(event, PageLoadEvent::Started) {
                        page_ready.set(false);
                    }
                    if !matches!(event, PageLoadEvent::Finished) {
                        return;
                    }
                    if super::is_dashboard_url(&url, &origin) {
                        let _ = proxy.send_event(UserEvent::SyncZoom);
                        page_ready.set(true);
                        let _ = proxy.send_event(UserEvent::PageReady);
                    }
                    #[cfg(any(windows, target_os = "macos"))]
                    let _ = proxy.send_event(UserEvent::SyncWindowState);
                    if super::is_dashboard_url(&url, &origin)
                        && !super::windowless()
                        && !shown.replace(true)
                    {
                        window.set_visible(true);
                        window.set_focus();
                    }
                }
            });
        #[cfg(windows)]
        let builder = {
            use wry::WebViewBuilderExtWindows;
            builder.with_browser_accelerator_keys(false)
        };
        let builder = builder.with_ipc_handler({
            #[cfg(not(target_os = "linux"))]
            let window = window.clone();
            let origin = origin.clone();
            let proxy = event_loop.create_proxy();
            move |request| {
                let message = request.body().as_str();
                let from_dashboard = super::is_dashboard_url(&request.uri().to_string(), &origin);
                match message {
                    "page-zoom:sync" => {
                        let _ = proxy.send_event(UserEvent::SyncZoom);
                    }
                    "page-zoom:in" => {
                        let _ = proxy.send_event(UserEvent::Zoom(ZoomAction::In));
                    }
                    "page-zoom:out" => {
                        let _ = proxy.send_event(UserEvent::Zoom(ZoomAction::Out));
                    }
                    "page-zoom:reset" => {
                        let _ = proxy.send_event(UserEvent::Zoom(ZoomAction::Reset));
                    }
                    "window:focus" => {
                        let _ = proxy.send_event(UserEvent::Focus(None));
                    }
                    "close:asking" => {
                        let _ = proxy.send_event(UserEvent::CloseAsked);
                    }
                    "server:start" if from_dashboard => {
                        let _ = proxy.send_event(UserEvent::StartServer);
                    }
                    message if from_dashboard && message == update_ipc_message => {
                        let _ = proxy.send_event(UserEvent::StartUpdate);
                    }
                    "server:asking" if from_dashboard => {
                        let _ = proxy.send_event(UserEvent::StoppedAsked);
                    }
                    "app:quit" => {
                        let _ = proxy.send_event(UserEvent::Close);
                    }
                    #[cfg(target_os = "macos")]
                    "report:screenshot" if from_dashboard => {
                        let _ = proxy.send_event(UserEvent::CopyScreenshot);
                    }
                    // A pop-up the page opens after an await, when WebKit no longer counts the click.
                    #[cfg(target_os = "macos")]
                    message if from_dashboard && message.starts_with("open:") => {
                        open_outside(&window, &message["open:".len()..]);
                    }
                    "close:background" => {
                        let _ = proxy
                            .send_event(UserEvent::CloseAnswer(super::CloseAnswer::Background));
                    }
                    "close:quit" => {
                        let _ = proxy.send_event(UserEvent::CloseAnswer(super::CloseAnswer::Quit));
                    }
                    "close:cancel" => {
                        let _ =
                            proxy.send_event(UserEvent::CloseAnswer(super::CloseAnswer::Cancel));
                    }
                    #[cfg(not(target_os = "linux"))]
                    "titlebar:drag" => {
                        let _ = window.drag_window();
                    }
                    #[cfg(not(target_os = "linux"))]
                    "titlebar:zoom" => window.set_maximized(!window.is_maximized()),
                    #[cfg(not(target_os = "linux"))]
                    "appearance:system" => window.set_theme(None),
                    #[cfg(not(target_os = "linux"))]
                    "appearance:light" => window.set_theme(Some(Theme::Light)),
                    #[cfg(not(target_os = "linux"))]
                    "appearance:dark" => window.set_theme(Some(Theme::Dark)),
                    #[cfg(windows)]
                    "titlebar:minimize" => window.set_minimized(true),
                    #[cfg(windows)]
                    "titlebar:close" => {
                        let _ = proxy.send_event(UserEvent::Close);
                    }
                    #[cfg(windows)]
                    _ => {
                        if let Some(direction) = message
                            .strip_prefix("titlebar:resize:")
                            .and_then(top_resize_direction)
                        {
                            let _ = window.drag_resize_window(direction);
                        }
                    }
                    #[cfg(target_os = "linux")]
                    _ => {}
                    #[cfg(target_os = "macos")]
                    _ => {
                        if let Some(spec) = message.strip_prefix("menu:spec:") {
                            match serde_json::from_str(spec) {
                                Ok(spec) => {
                                    let _ = proxy.send_event(UserEvent::MenuSpec(spec));
                                }
                                Err(error) => {
                                    eprintln!("openresearch app: invalid menu spec: {error}")
                                }
                            }
                        } else if let Some(state) = message.strip_prefix("menu:state:") {
                            match serde_json::from_str(state) {
                                Ok(state) => {
                                    let _ = proxy.send_event(UserEvent::MenuState(state));
                                }
                                Err(error) => {
                                    eprintln!("openresearch app: invalid menu state: {error}")
                                }
                            }
                        }
                    }
                }
            }
        });
        #[cfg(target_os = "macos")]
        let builder = builder
            .with_initialization_script("window.__ORX_MAC_TITLEBAR__ = true;")
            .with_initialization_script_for_main_only(include_str!("macos_escape.js"), false);
        #[cfg(target_os = "macos")]
        let builder = {
            let mtm = MainThreadMarker::new().expect("desktop app runs on the main thread");
            // SAFETY: a plain `+new` with no arguments, on the main thread `mtm` proves.
            let configuration = unsafe { WKWebViewConfiguration::new(mtm) };
            if configuration.respondsToSelector(objc2::sel!(setWritingToolsBehavior:)) {
                // SAFETY: the selector exists (checked above) and takes one NSInteger-sized
                // NSWritingToolsBehavior, returning void.
                unsafe {
                    let _: () = objc2::msg_send![&*configuration, setWritingToolsBehavior: NSWritingToolsBehavior::None];
                }
            }
            builder.with_webview_configuration(configuration)
        };
        #[cfg(windows)]
        let builder = builder.with_initialization_script("window.__ORX_WIN_TITLEBAR__ = true;");
        let builder = if material {
            builder.with_initialization_script("window.__ORX_WINDOW_MATERIAL__ = true;")
        } else {
            builder
        };
        #[cfg(target_os = "linux")]
        let builder = if media_available {
            builder
        } else {
            builder.with_initialization_script("window.__ORX_MEDIA_DISABLED__ = true;")
        };
        #[cfg(not(target_os = "linux"))]
        let webview = builder.build(&*window);
        // `build` supports only X11 on Linux.
        #[cfg(target_os = "linux")]
        let webview = {
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            let vbox = window
                .default_vbox()
                .expect("tao gives every window a default vbox");
            builder.build_gtk(vbox)
        };
        let webview = match webview {
            Ok(webview) => webview,
            Err(err) => {
                crate::show_error_dialog(&format!("Could not open the dashboard view: {err}"));
                return;
            }
        };
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::{SettingsExt, WebViewExt};
            use wry::WebViewExtUnix;

            if let Some(settings) = webview.webview().settings() {
                if !media_available {
                    settings.set_enable_media(false);
                    settings.set_enable_webaudio(false);
                    settings.set_enable_mediasource(false);
                }
                settings.set_javascript_can_open_windows_automatically(true);
            }
        }
        #[cfg(target_os = "macos")]
        add_window_material(&webview);

        let mut zoom_percent = match system::settings::read() {
            Ok(settings) => settings
                .desktop_zoom_percent
                .filter(|percent| (50..=200).contains(percent))
                .unwrap_or(100),
            Err(error) => {
                eprintln!("openresearch app: could not read the saved page zoom: {error:#}");
                100
            }
        };
        if let Err(error) = sync_page_zoom(&webview, zoom_percent, false) {
            eprintln!("openresearch app: could not restore page zoom: {error}");
        }
        #[cfg(target_os = "macos")]
        align_traffic_lights(&window, zoom_percent);
        let mut quit = Quit::No;
        let mut starting = None;
        let mut ask = Ask::No;
        let mut idle = crate::commands::up::api_v2::Idle::default();
        let started = Instant::now();
        let mut server_running = !external_server && starting_server;
        let mut updating = false;
        let mut last_stop: Option<ServerStop> = None;
        let mut stopped_asked: Option<(Instant, ServerStop)> = None;
        let proxy = event_loop.create_proxy();
        let mut links = DeepLinks {
            server_ready: false,
            page_ready,
            #[cfg(target_os = "macos")]
            pending: None,
            #[cfg(not(target_os = "macos"))]
            pending: launch_path,
        };
        #[cfg(windows)]
        let mut page_maximized = false;
        #[cfg(target_os = "macos")]
        let mut page_fullscreen = false;
        event_loop.run(move |event, _, control_flow| match event {
            Event::NewEvents(StartCause::Init) => {
                *control_flow = ControlFlow::Wait;
                #[cfg(target_os = "macos")]
                menu.init_for_nsapp();
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => match quit {
                Quit::No => {
                    let deadline = match ask {
                        Ask::Sent(deadline) => Some(deadline),
                        #[cfg(target_os = "macos")]
                        Ask::OnLoad(deadline) => Some(deadline),
                        _ => None,
                    };
                    if deadline.is_some_and(|deadline| deadline <= Instant::now()) {
                        ask = Ask::No;
                        *control_flow = ControlFlow::Wait;
                        close_window(external_server, false, &mut quit, &mut ask, &window, &webview, control_flow);
                    }
                    if stopped_asked.as_ref().is_some_and(|(deadline, _)| *deadline <= Instant::now()) {
                        if let Some((_, stop)) = stopped_asked.take() {
                            let _ = proxy.send_event(UserEvent::AskAfterStop(stop));
                        }
                    }
                }
                Quit::Flushing => {
                    if external_server || !server_running {
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                    tokio::spawn(async move {
                        if let Err(error) = super::ask_server::<crate::commands::up::app_window::QuitAppWindow>(port).await {
                            eprintln!("openresearch app: could not ask the server to quit: {error:#}");
                        }
                    });
                    quit = Quit::ShuttingDown;
                    *control_flow = ControlFlow::WaitUntil(Instant::now() + SERVER_QUIT_WAIT);
                }
                Quit::ShuttingDown => *control_flow = ControlFlow::Exit,
            },
            Event::UserEvent(UserEvent::EngineBusy(value)) if matches!(quit, Quit::No) => {
                if idle.should_exit(started.elapsed(), !super::windowless() || value) {
                    begin_quit(&mut quit, &window, &webview, control_flow);
                }
            }
            Event::UserEvent(UserEvent::SlowStart(migrated))
                if matches!(quit, Quit::No) && server_running && !links.server_ready && !super::windowless() =>
            {
                match (starting, migrated) {
                    (Some(StartCard::Migrating), Some(migrated)) => {
                        let _ = webview.evaluate_script(&format!(
                            "for (const bar of document.querySelectorAll('progress')) bar.value = Math.max(bar.value, {migrated})"
                        ));
                    }
                    (_, Some(migrated)) => {
                        starting = Some(StartCard::Migrating);
                        let _ = webview.load_html(&progress_html(
                            "Updating your chats",
                            "OpenResearch is changing how it stores your chats, so they load faster. This is a one-time migration.",
                            &BAR_HTML.replace("{value}", &migrated.to_string()),
                        ));
                    }
                    (None, None) => {
                        starting = Some(StartCard::Slow);
                        let _ = webview.load_html(&progress_html(
                            "Starting OpenResearch",
                            "This is taking longer than usual.",
                            SPINNER_HTML,
                        ));
                    }
                    (Some(_), None) => {}
                }
                if !shown.replace(true) {
                    window.set_visible(true);
                    window.set_focus();
                }
            }
            Event::UserEvent(UserEvent::ServerReady) if matches!(quit, Quit::No) && !links.server_ready => {
                if super::windowless() {
                    links.server_ready = true;
                    return;
                }
                let _ = webview.load_url(&format!("{origin}{}", links.on_server_ready()));
            }
            Event::UserEvent(UserEvent::LoadTimedOut)
                if matches!(quit, Quit::No) && !super::windowless() && !shown.replace(true) =>
            {
                eprintln!("openresearch app: the dashboard has not finished loading; showing the window anyway");
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(UserEvent::Close)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if matches!(quit, Quit::No) && server_running && !links.server_ready {
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                let page_ready = links.page_ready.get();
                close_window(external_server, page_ready, &mut quit, &mut ask, &window, &webview, control_flow);
            }
            Event::UserEvent(UserEvent::CloseAsked)
                if matches!(quit, Quit::No) && matches!(ask, Ask::Sent(_)) =>
            {
                ask = Ask::Page;
                *control_flow = ControlFlow::Wait;
            }
            Event::UserEvent(UserEvent::CloseAnswer(answer))
                if matches!(quit, Quit::No) && !matches!(ask, Ask::No) =>
            {
                ask = Ask::No;
                *control_flow = ControlFlow::Wait;
                answer_close(answer, &mut quit, &window, &webview, control_flow);
            }
            Event::UserEvent(UserEvent::ServerExited(stop)) => {
                server_running = false;
                if let Some(start) = start.take() {
                    start.abort();
                }
                last_stop = Some(stop.clone());
                if !matches!(quit, Quit::No) {
                    *control_flow = ControlFlow::Exit;
                } else if links.page_ready.get() && !super::windowless() {
                    let detail = serde_json::to_string(&stop).unwrap_or_else(|_| "null".into());
                    let _ = webview.evaluate_script(&format!(
                        "window.dispatchEvent(new CustomEvent('orx:server-stopped', {{ detail: {detail} }}));"
                    ));
                    let deadline = Instant::now() + Duration::from_secs(1);
                    stopped_asked = Some((deadline, stop));
                    *control_flow = ControlFlow::WaitUntil(deadline);
                } else {
                    let _ = webview.load_url("about:blank");
                    let _ = proxy.send_event(UserEvent::AskAfterStop(stop));
                }
            }
            Event::UserEvent(UserEvent::StoppedAsked) => stopped_asked = None,
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::CopyScreenshot) => copy_screenshot(&webview, proxy.clone()),
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::ScreenshotCopied(copied)) => {
                if let Err(error) = &copied {
                    eprintln!("openresearch app: could not copy a screenshot: {error}");
                }
                let detail = serde_json::json!({ "error": copied.err() });
                let _ = webview.evaluate_script(&format!(
                    "window.dispatchEvent(new CustomEvent('orx:screenshot', {{ detail: {detail} }}));"
                ));
            }
            Event::UserEvent(UserEvent::AskAfterStop(stop)) if !server_running && !updating && matches!(quit, Quit::No) => {
                #[cfg(target_os = "macos")]
                {
                    super::WINDOWLESS.send_replace(false);
                    shown.set(true);
                    window.set_visible(true);
                }
                ask_after_stop(&window, &stop);
            }
            Event::UserEvent(UserEvent::StopAnswer(action)) if !server_running && !updating && matches!(quit, Quit::No) => {
                match action {
                    StopAction::Quit => {
                        *control_flow = ControlFlow::Exit;
                    }
                    StopAction::Restart => {
                        let current = links.page_ready.get().then(|| webview.url().ok()).flatten();
                        links.pending = current
                            .as_deref()
                            .and_then(|url| url.strip_prefix(origin.as_str()))
                            .filter(|path| path.starts_with('/'))
                            .map(str::to_owned)
                            .or(links.pending.take());
                        links.server_ready = false;
                        let _ = proxy.send_event(UserEvent::StartServer);
                    }
                    StopAction::Update => {
                        let _ = proxy.send_event(UserEvent::StartUpdate);
                    }
                }
            }
            Event::UserEvent(UserEvent::StartUpdate)
                if !server_running
                    && !updating
                    && matches!(quit, Quit::No)
                    && last_stop.as_ref().is_some_and(|stop| stop.can_update) =>
            {
                updating = true;
                if !links.page_ready.get() && !super::windowless() {
                    let _ = webview.load_html(&progress_html(
                        "Updating OpenResearch",
                        "Downloading and installing…",
                        SPINNER_HTML,
                    ));
                }
                let done = proxy.clone();
                tokio::spawn(async move {
                    let result = crate::commands::update::run_for_app()
                        .await
                        .map_err(|error| format!("{error:#}"));
                    let _ = done.send_event(UserEvent::UpdateFinished(result));
                });
            }
            Event::UserEvent(UserEvent::UpdateFinished(result)) if updating => {
                updating = false;
                if !matches!(quit, Quit::No) {
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                match result {
                    Ok(crate::commands::update::AppUpdateOutcome::Updated) => {
                        links.server_ready = false;
                        let _ = proxy.send_event(UserEvent::StartServer);
                    }
                    Ok(crate::commands::update::AppUpdateOutcome::UpToDate(message))
                    | Err(message) => {
                        if links.page_ready.get() && !super::windowless() {
                            let detail = serde_json::json!({ "error": message });
                            let _ = webview.evaluate_script(&format!(
                                "window.dispatchEvent(new CustomEvent('orx:server-update-failed', {{ detail: {detail} }}));"
                            ));
                        } else {
                            let _ = webview.load_url("about:blank");
                            let stop = ServerStop::update_notice(message, last_stop.as_ref());
                            let _ = proxy.send_event(UserEvent::AskAfterStop(stop));
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::StartServer) if !server_running && !updating && matches!(quit, Quit::No) => {
                match super::start_server(port) {
                    Ok(server) => {
                        server_running = true;
                        last_stop = None;
                        starting = None;
                        watch_server(server, proxy.clone());
                        start = Some(await_start(false, port, proxy.clone()));
                    }
                    Err(error) => {
                        let _ = proxy.send_event(UserEvent::ServerExited(ServerStop::not_started(&error)));
                    }
                }
            }
            #[cfg(windows)]
            Event::UserEvent(UserEvent::SyncWindowState) => {
                page_maximized = window.is_maximized();
                sync_root_flag(&webview, "data-maximized", page_maximized);
            }
            #[cfg(windows)]
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } if window.is_maximized() != page_maximized => {
                page_maximized = !page_maximized;
                sync_root_flag(&webview, "data-maximized", page_maximized);
            }
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::SyncWindowState) => {
                page_fullscreen = window.fullscreen().is_some();
                sync_root_flag(&webview, "data-fullscreen", page_fullscreen);
            }
            #[cfg(target_os = "macos")]
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } => {
                if super::windowless() && !in_native_fullscreen(&window) {
                    window.set_visible(false);
                }
                align_traffic_lights(&window, zoom_percent);
                if window.fullscreen().is_some() != page_fullscreen {
                    page_fullscreen = !page_fullscreen;
                    sync_root_flag(&webview, "data-fullscreen", page_fullscreen);
                }
            }
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::MenuSpec(spec)) => match build_menu(&spec) {
                Ok(next) => {
                    next.init_for_nsapp();
                    menu = next;
                }
                Err(error) => eprintln!("openresearch app: could not build menu: {error}"),
            },
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::MenuState(states)) => {
                for submenu in menu.items().iter().filter_map(MenuItemKind::as_submenu) {
                    for item in submenu.items() {
                        let Some(state) = states.get(item.id().as_ref()) else { continue; };
                        match item {
                            MenuItemKind::MenuItem(item) => {
                                if let Some(enabled) = state.enabled { item.set_enabled(enabled); }
                            }
                            MenuItemKind::Check(item) => {
                                if let Some(enabled) = state.enabled { item.set_enabled(enabled); }
                                if let Some(checked) = state.checked { item.set_checked(checked); }
                            }
                            _ => {}
                        }
                    }
                }
            }
            #[cfg(target_os = "macos")]
            Event::UserEvent(UserEvent::Menu(id)) => {
                let _ = webview.evaluate_script(&format!(
                    "window.dispatchEvent(new CustomEvent('orx:command', {{ detail: {} }}));",
                    serde_json::Value::from(id.as_ref())
                ));
            }
            Event::UserEvent(UserEvent::Zoom(action)) if matches!(quit, Quit::No) => {
                let next = action.next(zoom_percent);
                match sync_page_zoom(&webview, next, true) {
                    Ok(()) => {
                        if next != zoom_percent {
                            zoom_percent = next;
                            #[cfg(target_os = "macos")]
                            align_traffic_lights(&window, zoom_percent);
                            if let Err(error) = system::settings::update(|settings| {
                                settings.desktop_zoom_percent = Some(next)
                            }) {
                                eprintln!("openresearch app: could not save page zoom: {error}");
                            }
                        }
                    }
                    Err(error) => eprintln!("openresearch app: could not apply page zoom: {error}"),
                }
            }
            Event::UserEvent(UserEvent::SyncZoom) if matches!(quit, Quit::No) => {
                let _ = sync_page_zoom(&webview, zoom_percent, false);
                #[cfg(target_os = "macos")]
                align_traffic_lights(&window, zoom_percent);
            }
            Event::UserEvent(UserEvent::Focus(link)) if matches!(quit, Quit::No) => {
                if super::WINDOWLESS.send_replace(false) {
                    shown.set(false);
                    links.reopen(&webview, &origin, link.as_deref().and_then(super::link_path));
                    return;
                }
                if let Some(path) = link.as_deref().and_then(super::link_path) {
                    links.open(path, &webview, &origin);
                }
                shown.set(true);
                window.set_minimized(false);
                window.set_visible(true);
                window.set_focus();
            }
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } if matches!(quit, Quit::No) => {
                if super::WINDOWLESS.send_replace(false) {
                    shown.set(false);
                    links.reopen(&webview, &origin, None);
                    return;
                }
                shown.set(true);
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(UserEvent::PageReady) if matches!(quit, Quit::No) && !super::windowless() => {
                links.on_page_ready(&webview);
                #[cfg(target_os = "macos")]
                if matches!(ask, Ask::OnLoad(_)) {
                    ask = Ask::No;
                    close_window(external_server, true, &mut quit, &mut ask, &window, &webview, control_flow);
                }
            }
            #[cfg(target_os = "macos")]
            Event::Opened { urls } if matches!(quit, Quit::No) => {
                if shown.get() {
                    window.set_minimized(false);
                    window.set_visible(true);
                    window.set_focus();
                }
                let Some(path) = urls.iter().find_map(super::deep_link_path) else {
                    return;
                };
                if super::WINDOWLESS.send_replace(false) {
                    shown.set(false);
                    links.reopen(&webview, &origin, Some(path));
                } else {
                    links.open(path, &webview, &origin);
                }
            }
            _ => {}
        })
    }

    struct DeepLinks {
        server_ready: bool,
        page_ready: Rc<Cell<bool>>,
        pending: Option<String>,
    }

    impl DeepLinks {
        fn on_server_ready(&mut self) -> String {
            self.server_ready = true;
            self.pending.take().unwrap_or_else(|| "/".to_string())
        }

        fn on_page_ready(&mut self, webview: &WebView) {
            if let Some(path) = self.pending.take() {
                open_in_page(webview, &path);
            }
        }

        fn reopen(&mut self, webview: &WebView, origin: &str, path: Option<String>) {
            self.page_ready.set(false);
            if let Some(path) = path {
                self.pending = Some(path);
            }
            if self.server_ready {
                let path = self.pending.take().unwrap_or_else(|| "/".to_string());
                let _ = webview.load_url(&format!("{origin}{path}"));
            }
        }

        fn open(&mut self, path: String, webview: &WebView, origin: &str) {
            if self.page_ready.get() {
                open_in_page(webview, &path);
            } else if self.server_ready
                && !webview
                    .url()
                    .is_ok_and(|url| super::is_dashboard_url(&url, origin))
            {
                let _ = webview.load_url(&format!("{origin}{path}"));
            } else {
                self.pending = Some(path);
            }
        }
    }

    fn open_in_page(webview: &WebView, path: &str) {
        let _ = webview.evaluate_script(&format!(
            "window.dispatchEvent(new CustomEvent('orx:open-path', {{ detail: {} }}));",
            serde_json::Value::from(path)
        ));
    }

    thread_local! {
        static EVENT_PROXY: RefCell<Option<tao::event_loop::EventLoopProxy<UserEvent>>> = const { RefCell::new(None) };
    }

    fn send_later(event: UserEvent) -> bool {
        EVENT_PROXY
            .with(|slot| slot.borrow().clone())
            .is_some_and(|proxy| proxy.send_event(event).is_ok())
    }

    #[derive(Debug, Clone, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct ServerStop {
        reason: Option<String>,
        log: String,
        can_update: bool,
        prefer_update: bool,
    }

    impl ServerStop {
        fn build(reason: Option<String>, log: String) -> Self {
            let can_update = super::can_self_update_app();
            let prefer_update = can_update && reason.as_deref().is_some_and(super::needs_newer_orx);
            Self {
                reason,
                log,
                can_update,
                prefer_update,
            }
        }

        pub(super) fn message(reason: String) -> Self {
            Self::build(Some(reason), String::new())
        }

        fn update_notice(message: String, previous: Option<&Self>) -> Self {
            let mut log = String::new();
            if let Some(prev) = previous {
                if let Some(reason) = &prev.reason {
                    log.push_str(reason);
                }
                if !prev.log.is_empty() {
                    if !log.is_empty() {
                        log.push('\n');
                    }
                    log.push_str(&prev.log);
                }
            }
            Self::build(Some(message), log)
        }

        fn read(mut lines: Vec<String>, exit: Option<(Option<i32>, String)>) -> Self {
            let mut reason = None;
            if exit.as_ref().is_some_and(|(code, _)| *code == Some(1)) {
                if let Some(last) = lines.iter().rposition(|line| !line.trim().is_empty()) {
                    reason = Some(lines.remove(last));
                }
            }
            lines.extend(exit.map(|(_, exit)| exit));
            Self::build(reason, lines.join("\n"))
        }

        fn not_started(error: &std::io::Error) -> Self {
            let reason = format!("Could not start OpenResearch's server: {error}");
            eprintln!("openresearch app: {reason}");
            Self::build(Some(reason), String::new())
        }
    }

    const PROGRESS_HTML: &str = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
  :root { color-scheme: light dark; }
  html, body {
    margin: 0; height: 100%; display: flex; align-items: center; justify-content: center;
    background: Canvas; color: CanvasText;
    font: 14px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif;
  }
  .card {
    width: 420px; max-width: calc(100vw - 40px); padding: 24px;
    border-radius: 12px; border: 1px solid color-mix(in srgb, currentColor 15%, transparent);
  }
  h2 { margin: 0; font-size: 18px; font-weight: 500; }
  p { margin: 8px 0 0; display: flex; align-items: center; gap: 8px; opacity: 0.6; }
  progress {
    appearance: none; display: block; width: 100%; height: 4px; margin-top: 20px;
    border: 0; border-radius: 2px; overflow: hidden;
  }
  progress::-webkit-progress-bar { background: color-mix(in srgb, CanvasText 15%, transparent); }
  progress::-webkit-progress-value { background: CanvasText; transition: width 0.5s linear; }
  .spin {
    width: 14px; height: 14px; border-radius: 50%; flex-shrink: 0;
    border: 2px solid color-mix(in srgb, currentColor 30%, transparent); border-top-color: currentColor;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
  .caption { position: fixed; inset: 0 0 auto; height: 32px; display: flex; justify-content: flex-end; }
  .caption button {
    width: 46px; border: 0; background: none; color: inherit;
    font: 12px "Segoe Fluent Icons", "Segoe MDL2 Assets";
  }
  .caption button:hover { background: ButtonFace; }
</style>
</head>
<body>
  {caption}
  <div class="card" role="alertdialog" aria-busy="true">
    <h2>{title}</h2>
    {body}
  </div>
</body>
</html>"#;

    const WINDOWS_CAPTION_HTML: &str = r#"<div class="caption" onmousedown="if (event.target === this) ipc.postMessage('titlebar:drag')">
    <button title="Minimize" aria-label="Minimize" onclick="ipc.postMessage('titlebar:minimize')">&#xE921;</button>
    <button title="Close" aria-label="Close" onclick="ipc.postMessage('titlebar:close')">&#xE8BB;</button>
  </div>"#;

    const SPINNER_HTML: &str =
        r#"<p><span class="spin" aria-hidden="true"></span><span>{body}</span></p>"#;

    const BAR_HTML: &str = r#"<p>{body}</p>
    <progress value="{value}" aria-label="{title}"></progress>"#;

    fn progress_html(title: &str, body: &str, progress: &str) -> String {
        let caption = if cfg!(windows) {
            WINDOWS_CAPTION_HTML
        } else {
            ""
        };
        PROGRESS_HTML
            .replace("{caption}", caption)
            .replace("{body}", &progress.replace("{body}", body))
            .replace("{title}", title)
    }

    fn await_start(
        external_server: bool,
        port: u16,
        proxy: tao::event_loop::EventLoopProxy<UserEvent>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let ready = serving(external_server, port);
            tokio::pin!(ready);
            let data = system::paths::data_dir();
            let mut wait = Duration::from_secs(2);
            while tokio::time::timeout(wait, &mut ready).await.is_err() {
                let _ =
                    proxy.send_event(UserEvent::SlowStart(crate::store_import::progress(&data)));
                wait = Duration::from_millis(500);
            }
            let _ = proxy.send_event(UserEvent::ServerReady);
            tokio::time::sleep(Duration::from_secs(15)).await;
            let _ = proxy.send_event(UserEvent::LoadTimedOut);
        })
    }

    async fn serving(external_server: bool, port: u16) {
        let host = if external_server {
            "localhost"
        } else {
            "127.0.0.1"
        };
        let Ok(client) = system::net::loopback_client().build() else {
            return;
        };
        let url = format!("http://{host}:{port}/api/health");
        while client
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    const STOP_LOG_LINES: usize = 40;

    #[derive(Default)]
    struct StderrTail {
        lines: std::collections::VecDeque<String>,
        closed: bool,
    }

    fn read_stderr(
        stderr: std::process::ChildStderr,
    ) -> std::sync::Arc<(std::sync::Mutex<StderrTail>, std::sync::Condvar)> {
        use std::io::{BufRead as _, Write as _};

        let tail = std::sync::Arc::new((
            std::sync::Mutex::new(StderrTail::default()),
            std::sync::Condvar::new(),
        ));
        let shared = tail.clone();
        std::thread::spawn(move || {
            let (kept, eof) = &*shared;
            let mut reader = std::io::BufReader::new(stderr);
            let mut line = Vec::new();
            while reader
                .read_until(b'\n', &mut line)
                .is_ok_and(|read| read > 0)
            {
                let _ = std::io::stderr().write_all(&line);
                let mut tail = kept
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if tail.lines.len() == STOP_LOG_LINES {
                    tail.lines.pop_front();
                }
                tail.lines
                    .push_back(String::from_utf8_lossy(&line).trim_end().to_owned());
                line.clear();
            }
            kept.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .closed = true;
            eof.notify_all();
        });
        tail
    }

    fn watch_server(
        mut server: std::process::Child,
        proxy: tao::event_loop::EventLoopProxy<UserEvent>,
    ) {
        let lease = server.stdin.take();
        let stderr = server.stderr.take().map(read_stderr);
        #[cfg(windows)]
        let runtime = tokio::runtime::Handle::current();
        std::thread::spawn(move || {
            let _lease = lease;
            #[cfg(windows)]
            let status = follow_server(&server, &runtime);
            #[cfg(not(windows))]
            let status = match server.wait() {
                Ok(status) => {
                    eprintln!("openresearch app: the server exited: {status}");
                    Some((status.code(), status.to_string()))
                }
                Err(error) => {
                    eprintln!("openresearch app: could not wait for the server: {error}");
                    None
                }
            };

            let mut lines = Vec::new();
            if let Some(shared) = stderr {
                let (kept, eof) = &*shared;
                let tail = kept
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let (tail, _) = eof
                    .wait_timeout_while(tail, Duration::from_secs(1), |tail| !tail.closed)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                lines.extend(tail.lines.iter().cloned());
            }
            let _ = proxy.send_event(UserEvent::ServerExited(ServerStop::read(lines, status)));
        });
    }

    #[cfg(windows)]
    fn follow_server(
        server: &std::process::Child,
        runtime: &tokio::runtime::Handle,
    ) -> Option<(Option<i32>, String)> {
        use crate::commands::remote_host::{canonical_data_dir, runtime_path, ServerDescriptor};
        use std::os::windows::{ffi::OsStrExt as _, io::AsRawHandle as _};
        use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
        use windows_sys::Win32::Storage::FileSystem::{
            FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        };
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, WaitForMultipleObjects, INFINITE,
        };

        let data_dir = canonical_data_dir()
            .map_err(|error| {
                eprintln!("openresearch app: could not look for a restarted server: {error:#}")
            })
            .ok();
        let relaunch = data_dir
            .as_deref()
            .and_then(|data_dir| runtime_path(data_dir, "relaunch.json").ok());
        let runtime_dir = relaunch.as_deref().and_then(|path| {
            Some(
                path.parent()?
                    .as_os_str()
                    .encode_wide()
                    .chain(Some(0))
                    .collect::<Vec<_>>(),
            )
        });
        let changes = runtime_dir
            // SAFETY: `dir` is NUL-terminated and outlives the call; the handle is closed below.
            .map(|dir| unsafe {
                FindFirstChangeNotificationW(
                    dir.as_ptr(),
                    0,
                    FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE,
                )
            })
            .filter(|changes| *changes != INVALID_HANDLE_VALUE);
        let announced = |followed: &[u32]| {
            ServerDescriptor::announced_successor(data_dir.as_deref()?)
                .filter(|successor| !followed.contains(successor))
        };

        let mut pid = server.id();
        let mut process = match open_process(pid) {
            Ok(process) => process,
            Err(error) => {
                eprintln!("openresearch app: could not wait for the server: {error}");
                return None;
            }
        };
        let mut followed = vec![pid];
        let mut named = None;
        let status = loop {
            let mut handles: Vec<_> = changes.into_iter().collect();
            handles.push(process.as_raw_handle());
            // SAFETY: every handle stays open across the wait.
            let woke = unsafe {
                WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE)
            };
            if let Some(changes) = changes.filter(|_| woke == WAIT_OBJECT_0) {
                // SAFETY: the notification handle opened above.
                unsafe { FindNextChangeNotification(changes) };
                if named.is_none() {
                    named = announced(&followed).and_then(|successor| {
                        open_successor(successor)?
                            .map_err(|error| {
                                eprintln!("openresearch app: could not follow the restarted server {successor}: {error}")
                            })
                            .ok()
                    });
                }
                continue;
            }
            let mut code = 0;
            let exited = woke == WAIT_OBJECT_0 + handles.len() as u32 - 1;
            // SAFETY: `process` is an open handle with query access, and `code` a valid out pointer.
            if !exited || unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
                eprintln!(
                    "openresearch app: could not wait for the server {pid}: {}",
                    std::io::Error::last_os_error()
                );
                break None;
            }
            let status = {
                use std::os::windows::process::ExitStatusExt as _;
                std::process::ExitStatus::from_raw(code)
            };
            eprintln!("openresearch app: the server {pid} exited: {status}");
            let exit = Some((Some(code as i32), status.to_string()));
            if code != 0 {
                break exit;
            }
            let successor = match named.take() {
                Some(successor) => Ok(successor),
                None => match announced(&followed).and_then(open_successor).or_else(|| {
                    open_successor(live_successor(runtime, data_dir.as_deref()?, &followed)?)
                }) {
                    Some(successor) => successor,
                    None => break exit,
                },
            };
            match successor {
                Ok(successor) => {
                    (pid, process) = successor;
                    followed.push(pid);
                }
                Err(error) => {
                    eprintln!("openresearch app: could not follow the restarted server: {error}");
                    break None;
                }
            }
        };
        if let Some(changes) = changes {
            // SAFETY: the notification handle opened above, closed once.
            unsafe { FindCloseChangeNotification(changes) };
        }
        status
    }

    #[cfg(windows)]
    fn live_successor(
        runtime: &tokio::runtime::Handle,
        data_dir: &std::path::Path,
        followed: &[u32],
    ) -> Option<u32> {
        match runtime.block_on(crate::commands::remote_host::ServerDescriptor::live(
            data_dir,
        )) {
            Ok(server) => server
                .map(|server| server.pid)
                .filter(|pid| !followed.contains(pid)),
            Err(error) => {
                eprintln!("openresearch app: could not look for a restarted server: {error:#}");
                None
            }
        }
    }

    #[cfg(windows)]
    fn open_successor(
        pid: u32,
    ) -> Option<std::io::Result<(u32, std::os::windows::io::OwnedHandle)>> {
        match open_process(pid) {
            Ok(process) => Some(Ok((pid, process))),
            Err(error) if error.raw_os_error() == Some(87) => None,
            Err(error) => Some(Err(error)),
        }
    }

    #[cfg(windows)]
    fn open_process(pid: u32) -> std::io::Result<std::os::windows::io::OwnedHandle> {
        use std::os::windows::io::FromRawHandle as _;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        };

        // SAFETY: a plain syscall; the handle it returns is owned from here on.
        let process = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        if process.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a valid handle no one else owns.
        Ok(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(process) })
    }

    #[cfg(target_os = "macos")]
    fn intercept_native_quit() {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        // SAFETY: on the main thread; `delegate`/`setDelegate:` take and return an object, and
        // the added IMP matches the `Q@:@` signature of `applicationShouldTerminate:`.
        unsafe {
            let delegate: *mut AnyObject = objc2::msg_send![&*app, delegate];
            let Some(delegate) = delegate.as_ref() else {
                return;
            };
            let class: *const AnyClass = delegate.class();
            type ShouldTerminate =
                unsafe extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    &AnyObject,
                )
                    -> objc2_app_kit::NSApplicationTerminateReply;
            let handler: ShouldTerminate = native_quit_requested;
            objc2::ffi::class_addMethod(
                class.cast_mut(),
                objc2::sel!(applicationShouldTerminate:),
                std::mem::transmute::<ShouldTerminate, objc2::runtime::Imp>(handler),
                c"Q@:@".as_ptr(),
            );
            // AppKit caches optional methods when the delegate is assigned.
            let _: () = objc2::msg_send![&*app, setDelegate: delegate];
        }
    }

    #[cfg(target_os = "macos")]
    unsafe extern "C-unwind" fn native_quit_requested(
        _delegate: &AnyObject,
        _selector: Sel,
        _app: &AnyObject,
    ) -> objc2_app_kit::NSApplicationTerminateReply {
        use objc2_app_kit::NSApplicationTerminateReply;
        use objc2_foundation::NSAppleEventManager;

        let reason = NSAppleEventManager::sharedAppleEventManager()
            .currentAppleEvent()
            .and_then(|event| {
                // SAFETY: `paramDescriptorForKeyword:` takes an AEKeyword and returns a
                // nullable, autoreleased NSAppleEventDescriptor.
                let reason: Option<objc2::rc::Retained<objc2_foundation::NSAppleEventDescriptor>> = unsafe {
                    objc2::msg_send![&*event, paramDescriptorForKeyword: u32::from_be_bytes(*b"why?")]
                };
                reason
            })
            .map(|reason| reason.enumCodeValue());
        if !super::native_quit_goes_through_window(reason) {
            return NSApplicationTerminateReply::TerminateNow;
        }
        if send_later(UserEvent::Close) {
            NSApplicationTerminateReply::TerminateCancel
        } else {
            NSApplicationTerminateReply::TerminateNow
        }
    }

    fn pending_work() -> Option<serde_json::Value> {
        let port = *SERVER_PORT.get()?;
        let read = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let work: serde_json::Value =
                    super::ask_server::<crate::commands::up::api_v2::PendingWork>(port)
                        .await?
                        .json()
                        .await?;
                anyhow::Ok(work)
            })
        });
        match read {
            Ok(work) => {
                let empty = |list: &str| work[list].as_array().is_some_and(Vec::is_empty);
                let sessions = work["sessions"].is_null() || empty("sessions");
                (!(empty("agents") && empty("runs") && sessions)).then_some(work)
            }
            Err(error) => {
                eprintln!("openresearch app: could not check for pending work: {error:#}");
                None
            }
        }
    }

    fn close_window(
        external_server: bool,
        page_ready: bool,
        quit: &mut Quit,
        ask: &mut Ask,
        window: &Window,
        webview: &WebView,
        control_flow: &mut ControlFlow,
    ) {
        if !matches!(quit, Quit::No) || matches!(ask, Ask::Alert) {
            return;
        }
        if external_server {
            begin_quit(quit, window, webview, control_flow);
            return;
        }

        let Some(pending) = pending_work() else {
            begin_quit(quit, window, webview, control_flow);
            return;
        };

        #[cfg(target_os = "macos")]
        if super::windowless() && send_later(UserEvent::Focus(None)) {
            let deadline = Instant::now() + Duration::from_secs(10);
            *ask = Ask::OnLoad(deadline);
            *control_flow = ControlFlow::WaitUntil(deadline);
            return;
        }
        if !page_ready {
            *ask = Ask::Alert;
            ask_natively(window, &pending);
            return;
        }
        let detail =
            serde_json::json!({ "work": pending, "minimizes": !cfg!(target_os = "macos") });
        window.set_minimized(false);
        window.set_focus();
        let _ = webview.evaluate_script(&format!(
            "window.dispatchEvent(new CustomEvent('orx:close-request', {{ detail: {detail} }}));"
        ));
        let deadline = Instant::now() + Duration::from_secs(1);
        *ask = Ask::Sent(deadline);
        *control_flow = ControlFlow::WaitUntil(deadline);
    }

    fn answer_close(
        answer: super::CloseAnswer,
        quit: &mut Quit,
        window: &Window,
        webview: &WebView,
        control_flow: &mut ControlFlow,
    ) {
        match answer {
            super::CloseAnswer::Cancel => {}
            super::CloseAnswer::Quit => begin_quit(quit, window, webview, control_flow),
            #[cfg(not(target_os = "macos"))]
            super::CloseAnswer::Background => {
                let _ = webview;
                window.set_minimized(true);
            }
            #[cfg(target_os = "macos")]
            super::CloseAnswer::Background => {
                super::WINDOWLESS.send_replace(true);
                let _ = webview.load_url("about:blank");
                // Ordering out a fullscreen window strands its Space; the resize that ends the exit hides it.
                if in_native_fullscreen(window) {
                    window.set_fullscreen(None);
                    return;
                }
                window.set_visible(false);
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn in_native_fullscreen(window: &Window) -> bool {
        use objc2_app_kit::{NSWindow, NSWindowStyleMask};
        use tao::platform::macos::WindowExtMacOS;

        // SAFETY: `ns_window()` is the live NSWindow tao owns for `window`, which outlives
        // this borrow; we're on the main thread.
        let native_window = unsafe { &*window.ns_window().cast::<NSWindow>() };
        native_window
            .styleMask()
            .contains(NSWindowStyleMask::FullScreen)
    }

    fn ask_natively(window: &Window, pending: &serde_json::Value) {
        let title = "Work is still running";
        let pending = serde_json::from_value::<runs::PendingWork>(pending.clone());
        let description = pending.as_ref().map_or_else(
            |_| "Agents or experiments are still running.".to_string(),
            super::close_alert_description,
        );
        let pending = pending.unwrap_or_default();
        let background = if cfg!(target_os = "macos") {
            "Run in background"
        } else {
            "Minimize instead"
        };
        let background = (!super::windowless()).then_some(background);
        let quit = if pending.blocks_quit() {
            "Force Quit"
        } else {
            "Quit"
        };
        let answer = move |label: &str| match label {
            label if label == quit => super::CloseAnswer::Quit,
            label if Some(label) == background => super::CloseAnswer::Background,
            _ => super::CloseAnswer::Cancel,
        };

        #[cfg(target_os = "macos")]
        {
            let buttons: Vec<&str> = background.into_iter().chain([quit, "Cancel"]).collect();
            ask_in_sheet(
                window,
                title,
                &description,
                &buttons.clone(),
                false,
                move |chosen| {
                    let label = buttons.get(chosen).copied().unwrap_or("Cancel");
                    send_later(UserEvent::CloseAnswer(answer(label)));
                },
            );
        }
        #[cfg(windows)]
        let chosen = {
            let cancel = "Cancel".to_string();
            let buttons = match background {
                Some(background) => {
                    rfd::MessageButtons::YesNoCancelCustom(background.into(), quit.into(), cancel)
                }
                None => rfd::MessageButtons::OkCancelCustom(quit.into(), cancel),
            };
            let dialog = rfd::MessageDialog::new()
                .set_title(title)
                .set_description(description)
                .set_buttons(buttons)
                .set_parent(window);
            match dialog.show() {
                rfd::MessageDialogResult::Custom(label) => label,
                _ => "Cancel".into(),
            }
        };
        #[cfg(target_os = "linux")]
        let chosen = {
            use gtk::prelude::*;
            use tao::platform::unix::WindowExtUnix;

            let dialog = gtk::MessageDialog::builder()
                .transient_for(window.gtk_window())
                .modal(true)
                .text(title)
                .secondary_text(description)
                .build();
            dialog.add_button("Cancel", gtk::ResponseType::Cancel);
            dialog.add_button(quit, gtk::ResponseType::Accept);
            if let Some(background) = background {
                dialog.add_button(background, gtk::ResponseType::Other(0));
            }
            dialog.set_default_response(gtk::ResponseType::Cancel);
            let response = dialog.run();
            dialog.close();
            match response {
                gtk::ResponseType::Accept => quit,
                gtk::ResponseType::Other(0) => background.unwrap_or("Cancel"),
                _ => "Cancel",
            }
            .to_string()
        };

        #[cfg(not(target_os = "macos"))]
        send_later(UserEvent::CloseAnswer(answer(&chosen)));
    }

    fn ask_after_stop(window: &Window, stop: &ServerStop) {
        const LINES: usize = 12;
        const LINE_CHARS: usize = 300;

        let title = "OpenResearch stopped";
        let reason = stop
            .reason
            .as_deref()
            .unwrap_or("Restart it to keep working.");
        let lines: Vec<&str> = stop.log.lines().collect();
        let shown = &lines[lines.len().saturating_sub(LINES)..];
        let mut description = reason.to_string();
        if !shown.is_empty() {
            description.push_str("\n\n");
            if shown.len() < lines.len() {
                description.push_str("…\n");
            }
            for line in shown {
                match line.char_indices().nth(LINE_CHARS) {
                    Some((end, _)) => description.push_str(&format!("{}…\n", &line[..end])),
                    None => description.push_str(&format!("{line}\n")),
                }
            }
        }
        let description = description.trim_end();

        #[cfg(target_os = "macos")]
        {
            let buttons: Vec<(&str, StopAction)> = if stop.can_update && stop.prefer_update {
                vec![
                    ("Update", StopAction::Update),
                    ("Restart", StopAction::Restart),
                    ("Quit", StopAction::Quit),
                ]
            } else if stop.can_update {
                vec![
                    ("Restart", StopAction::Restart),
                    ("Update", StopAction::Update),
                    ("Quit", StopAction::Quit),
                ]
            } else {
                vec![("Restart", StopAction::Restart), ("Quit", StopAction::Quit)]
            };
            let labels: Vec<&str> = buttons.iter().map(|(label, _)| *label).collect();
            ask_in_sheet(window, title, description, &labels, true, move |chosen| {
                let action = buttons
                    .get(chosen)
                    .map(|(_, action)| *action)
                    .unwrap_or(StopAction::Quit);
                send_later(UserEvent::StopAnswer(action));
            });
        }
        #[cfg(windows)]
        let action = {
            let buttons = if stop.can_update && stop.prefer_update {
                rfd::MessageButtons::YesNoCancelCustom(
                    "Update".into(),
                    "Restart".into(),
                    "Quit".into(),
                )
            } else if stop.can_update {
                rfd::MessageButtons::YesNoCancelCustom(
                    "Restart".into(),
                    "Update".into(),
                    "Quit".into(),
                )
            } else {
                rfd::MessageButtons::OkCancelCustom("Restart".into(), "Quit".into())
            };
            let dialog = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title(title)
                .set_description(description)
                .set_buttons(buttons);
            let dialog = if window.is_visible() {
                dialog.set_parent(window)
            } else {
                dialog
            };
            match dialog.show() {
                rfd::MessageDialogResult::Custom(label) if label == "Update" => StopAction::Update,
                rfd::MessageDialogResult::Custom(label) if label == "Restart" => {
                    StopAction::Restart
                }
                _ => StopAction::Quit,
            }
        };
        #[cfg(target_os = "linux")]
        let action = {
            use gtk::prelude::*;
            use tao::platform::unix::WindowExtUnix;

            let dialog = gtk::MessageDialog::builder()
                .transient_for(window.gtk_window())
                .modal(true)
                .message_type(gtk::MessageType::Error)
                .text(title)
                .secondary_text(description)
                .build();
            dialog.add_button("Quit", gtk::ResponseType::Reject);
            if stop.can_update {
                dialog.add_button("Update", gtk::ResponseType::Other(0));
            }
            dialog.add_button("Restart", gtk::ResponseType::Accept);
            dialog.set_default_response(if stop.can_update && stop.prefer_update {
                gtk::ResponseType::Other(0)
            } else {
                gtk::ResponseType::Accept
            });
            let response = dialog.run();
            dialog.close();
            match response {
                gtk::ResponseType::Other(0) if stop.can_update => StopAction::Update,
                gtk::ResponseType::Accept => StopAction::Restart,
                _ => StopAction::Quit,
            }
        };
        #[cfg(not(target_os = "macos"))]
        send_later(UserEvent::StopAnswer(action));
    }

    /// An alert drawn in this process as a sheet on the window, calling `answered` with the index
    /// of the button chosen; the first is the default, and `critical` marks it as a failure. It opens once tao's event handler returns:
    /// the sheet's animation redraws the window, which needs that handler, and would deadlock.
    #[cfg(target_os = "macos")]
    fn ask_in_sheet(
        window: &Window,
        title: &str,
        description: &str,
        buttons: &[&str],
        critical: bool,
        answered: impl Fn(usize) + 'static,
    ) {
        use objc2::rc::Retained;
        use objc2_app_kit::{NSAlertStyle, NSModalResponse, NSWindow};
        use objc2_foundation::NSRunLoop;
        use tao::platform::macos::WindowExtMacOS;

        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let alert = NSAlert::new(mtm);
        if critical {
            alert.setAlertStyle(NSAlertStyle::Critical);
        }
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(description));
        for button in buttons {
            alert.addButtonWithTitle(&NSString::from_str(button));
        }
        window.set_visible(true);
        // SAFETY: tao's window is an NSWindow, retained here for as long as the sheet needs it.
        let Some(parent) = (unsafe { Retained::retain(window.ns_window().cast::<NSWindow>()) })
        else {
            return;
        };
        let kept = alert.clone();
        let handler = block2::RcBlock::new(move |response: NSModalResponse| {
            let _ = &kept;
            answered(usize::try_from(response - NSAlertFirstButtonReturn).unwrap_or(usize::MAX));
        });
        let open = block2::RcBlock::new(move || {
            alert.beginSheetModalForWindow_completionHandler(&parent, Some(&handler));
        });
        // SAFETY: the block runs once, on the main thread, and owns everything it uses.
        unsafe { NSRunLoop::mainRunLoop().performBlock(&open) };
    }

    fn begin_quit(
        quit: &mut Quit,
        window: &Window,
        webview: &WebView,
        control_flow: &mut ControlFlow,
    ) {
        if !matches!(quit, Quit::No) {
            return;
        }
        window.set_visible(false);
        // Unloading fires the page's `pagehide` flush of workspace state,
        // which has to reach the in-process server before it exits.
        let _ = webview.load_url("about:blank");
        *quit = Quit::Flushing;
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(300));
    }

    #[cfg(target_os = "linux")]
    fn linux_window_icon() -> Option<tao::window::Icon> {
        let png = include_bytes!("../../../../packaging/linux/OpenResearch.png");
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .ok()?;
        let mut rgba = vec![0; reader.output_buffer_size()?];
        let frame = reader.next_frame(&mut rgba).ok()?;
        rgba.truncate(frame.buffer_size());
        tao::window::Icon::from_rgba(rgba, frame.width, frame.height).ok()
    }

    #[cfg(windows)]
    fn set_taskbar_identity() {
        use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

        let id = super::wide("alphaXiv.OpenResearch");
        // SAFETY: the string is NUL-terminated and outlives the call.
        unsafe { SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) };
    }

    #[cfg(windows)]
    fn top_resize_direction(edge: &str) -> Option<tao::window::ResizeDirection> {
        use tao::window::ResizeDirection;
        match edge {
            "n" => Some(ResizeDirection::North),
            "ne" => Some(ResizeDirection::NorthEast),
            "nw" => Some(ResizeDirection::NorthWest),
            _ => None,
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn sync_root_flag(webview: &WebView, attribute: &str, on: bool) {
        let script = format!("document.documentElement.toggleAttribute('{attribute}', {on});");
        let _ = webview.evaluate_script(&script);
    }

    fn sync_page_zoom(webview: &WebView, percent: i32, show_controls: bool) -> wry::Result<()> {
        let factor = f64::from(percent) / 100.0;
        webview.zoom(factor)?;
        webview.evaluate_script(&format!(
            "document.documentElement.style.setProperty('--desktop-page-zoom', '{factor}');
             if ({show_controls}) window.dispatchEvent(new CustomEvent('orx:page-zoom', {{ detail: {percent} }}));"
        ))
    }

    #[cfg(target_os = "macos")]
    const TRAFFIC_LIGHTS_X: f64 = 18.0;
    #[cfg(target_os = "macos")]
    const TRAFFIC_LIGHTS_CENTER_Y: f64 = 22.0;

    #[cfg(target_os = "macos")]
    fn align_traffic_lights(window: &Window, percent: i32) {
        use objc2_app_kit::{NSWindow, NSWindowButton};
        use objc2_foundation::NSPoint;
        use tao::dpi::LogicalPosition;
        use tao::platform::macos::WindowExtMacOS;

        let zoom = (f64::from(percent) / 100.0).max(1.0);
        // SAFETY: `ns_window()` is the live NSWindow tao owns for `window`, which outlives
        // this borrow; we're on the main thread.
        let native_window = unsafe { &*window.ns_window().cast::<NSWindow>() };
        let inset = native_window
            .standardWindowButton(NSWindowButton::CloseButton)
            .and_then(|button| {
                // SAFETY: main-thread reads of the button's view hierarchy, each returned retained.
                let container = unsafe { button.superview()?.superview()? };
                let bounds = button.bounds();
                let center = button.convertPoint_toView(
                    NSPoint::new(
                        bounds.origin.x + bounds.size.width / 2.0,
                        bounds.origin.y + bounds.size.height / 2.0,
                    ),
                    None,
                );
                let current = native_window.frame().size.height - center.y;
                Some(
                    container.frame().size.height - button.frame().size.height
                        + TRAFFIC_LIGHTS_CENTER_Y * zoom
                        - current,
                )
            })
            .unwrap_or(2.0 + TRAFFIC_LIGHTS_CENTER_Y * zoom);
        window.set_traffic_light_inset(LogicalPosition::new(TRAFFIC_LIGHTS_X, inset));
        // Tao reapplies the inset on a title change, not on request_redraw.
        window.set_title(&window.title());
    }

    #[cfg(target_os = "macos")]
    #[derive(serde::Deserialize)]
    struct PageMenu {
        id: String,
        label: String,
        items: Vec<serde_json::Value>,
    }

    #[cfg(target_os = "macos")]
    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "lowercase")]
    enum PageMenuEntry {
        Command {
            id: String,
            label: String,
            hotkey: Option<serde_json::Value>,
            checked: Option<bool>,
        },
        Native {
            name: String,
        },
        Separator,
    }

    #[cfg(target_os = "macos")]
    #[derive(serde::Deserialize)]
    struct PageMenuState {
        enabled: Option<bool>,
        checked: Option<bool>,
    }

    #[cfg(target_os = "macos")]
    fn menu_entries(items: &[serde_json::Value]) -> Vec<PageMenuEntry> {
        items
            .iter()
            .filter_map(|item| match serde_json::from_value(item.clone()) {
                Ok(entry) => Some(entry),
                Err(error) => {
                    eprintln!("openresearch app: leaving out menu item {item}: {error}");
                    None
                }
            })
            .collect()
    }

    #[cfg(target_os = "macos")]
    fn shortcut(id: &str, hotkey: &str) -> Option<Accelerator> {
        match hotkey.replace("Mod", "CmdOrCtrl").parse() {
            Ok(accelerator) => Some(accelerator),
            Err(error) => {
                eprintln!("openresearch app: showing {id} without its shortcut {hotkey}: {error}");
                None
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn build_menu(spec: &[PageMenu]) -> anyhow::Result<Menu> {
        let menu = Menu::new();
        for section in spec {
            let submenu = Submenu::with_id(&section.id, &section.label, true);
            for entry in &menu_entries(&section.items) {
                match entry {
                    PageMenuEntry::Command {
                        id,
                        label,
                        hotkey,
                        checked,
                    } => {
                        let accelerator = hotkey
                            .as_ref()
                            .and_then(serde_json::Value::as_str)
                            .and_then(|hotkey| shortcut(id, hotkey));
                        if let Some(checked) = checked {
                            submenu.append(&CheckMenuItem::with_id(
                                id,
                                label,
                                true,
                                *checked,
                                accelerator,
                            ))?;
                        } else {
                            submenu.append(&MenuItem::with_id(id, label, true, accelerator))?;
                        }
                    }
                    PageMenuEntry::Separator => submenu.append(&PredefinedMenuItem::separator())?,
                    PageMenuEntry::Native { name } => {
                        let item = match name.as_str() {
                            "about" => PredefinedMenuItem::about(
                                None,
                                Some(AboutMetadata {
                                    name: Some("OpenResearch".into()),
                                    version: Some(env!("CARGO_PKG_VERSION").into()),
                                    ..Default::default()
                                }),
                            ),
                            "services" => PredefinedMenuItem::services(None),
                            "hide" => PredefinedMenuItem::hide(None),
                            "hide_others" => PredefinedMenuItem::hide_others(None),
                            "show_all" => PredefinedMenuItem::show_all(None),
                            "undo" => PredefinedMenuItem::undo(None),
                            "redo" => PredefinedMenuItem::redo(None),
                            "cut" => PredefinedMenuItem::cut(None),
                            "copy" => PredefinedMenuItem::copy(None),
                            "paste" => PredefinedMenuItem::paste(None),
                            "select_all" => PredefinedMenuItem::select_all(None),
                            "fullscreen" => PredefinedMenuItem::fullscreen(None),
                            "minimize" => PredefinedMenuItem::minimize(None),
                            "maximize" => PredefinedMenuItem::maximize(None),
                            _ => {
                                eprintln!("openresearch app: leaving out native menu item {name}");
                                continue;
                            }
                        };
                        submenu.append(&item)?;
                    }
                }
            }
            if section.id == "window" {
                submenu.set_as_windows_menu_for_nsapp();
            }
            menu.append(&submenu)?;
        }
        Ok(menu)
    }

    /// Without a handler WKWebView drops downloads and WebView2 saves them
    /// silently into Downloads; ask where, as a browser would.
    fn choose_download_path(
        window: &Window,
        url: String,
        path: &mut PathBuf,
        replaced: &RefCell<HashMap<String, PathBuf>>,
    ) -> bool {
        let Some(chosen) = ask_save_path(window, path) else {
            return false;
        };
        if chosen.exists() {
            if std::fs::rename(&chosen, set_aside_path(&chosen)).is_err() {
                return false;
            }
            replaced.borrow_mut().insert(url, chosen.clone());
        }
        *path = chosen;
        true
    }

    #[cfg(not(target_os = "linux"))]
    fn ask_save_path(window: &Window, suggested: &std::path::Path) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();
        #[cfg(windows)]
        {
            dialog = dialog.set_parent(window);
        }
        #[cfg(not(windows))]
        let _ = window;
        if let Some(dir) = suggested.parent() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(name) = suggested.file_name() {
            dialog = dialog.set_file_name(name.to_string_lossy());
        }
        dialog.save_file()
    }

    #[cfg(target_os = "linux")]
    fn ask_save_path(window: &Window, suggested: &std::path::Path) -> Option<PathBuf> {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;

        let dialog = gtk::FileChooserDialog::with_buttons(
            None,
            Some(window.gtk_window()),
            gtk::FileChooserAction::Save,
            &[
                ("_Cancel", gtk::ResponseType::Cancel),
                ("_Save", gtk::ResponseType::Accept),
            ],
        );
        dialog.set_do_overwrite_confirmation(true);
        if let Some(dir) = suggested.parent() {
            dialog.set_current_folder(dir);
        }
        if let Some(name) = suggested.file_name() {
            dialog.set_current_name(&name.to_string_lossy());
        }
        let chosen = (dialog.run() == gtk::ResponseType::Accept)
            .then(|| dialog.filename())
            .flatten();
        dialog.close();
        chosen
    }

    /// Keyed by URL: wry reports no path on a finished macOS download, nor on
    /// a failed Linux one.
    fn finish_replacing(url: &str, success: bool, replaced: &RefCell<HashMap<String, PathBuf>>) {
        let Some(path) = replaced.borrow_mut().remove(url) else {
            return;
        };
        let original = set_aside_path(&path);
        let _ = if success {
            std::fs::remove_file(original)
        } else {
            std::fs::rename(original, path)
        };
    }

    fn set_aside_path(path: &Path) -> PathBuf {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".orx-replaced");
        path.with_file_name(name)
    }

    #[cfg(target_os = "macos")]
    fn add_window_material(webview: &WebView) {
        use objc2_app_kit::{
            NSAutoresizingMaskOptions, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
            NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
        };

        let mtm = MainThreadMarker::new().expect("desktop app runs on the main thread");
        let wk = webview.webview();
        // SAFETY: a main-thread read of the live WKWebView's superview, returned retained.
        let Some(parent) = (unsafe { wk.superview() }) else {
            return;
        };
        let material = NSVisualEffectView::new(mtm);
        material.setFrame(parent.bounds());
        material.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        material.setMaterial(NSVisualEffectMaterial::Sidebar);
        material.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        material.setState(NSVisualEffectState::FollowsWindowActiveState);
        parent.addSubview_positioned_relativeTo(&material, NSWindowOrderingMode::Below, Some(&wk));
    }

    #[cfg(windows)]
    fn add_window_material(window: &Window) -> bool {
        use tao::platform::windows::WindowExtWindows;
        use windows_sys::Win32::Graphics::Dwm::{
            DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_MAINWINDOW,
            DWMWA_SYSTEMBACKDROP_TYPE,
        };
        use windows_sys::Win32::UI::Controls::MARGINS;

        let hwnd = window.hwnd() as _;
        let backdrop = DWMSBT_MAINWINDOW;
        // SAFETY: the window is alive and the attribute points at a value of its size.
        let set = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE as u32,
                (&raw const backdrop).cast(),
                size_of_val(&backdrop) as u32,
            )
        };
        if set < 0 {
            return false;
        }

        let whole = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        // SAFETY: the window is alive and `whole` outlives the call.
        if unsafe { DwmExtendFrameIntoClientArea(hwnd, &whole) } < 0 {
            return false;
        }
        // Over an extended frame DWM shows the backdrop through black, not the default white.
        window.set_background_color(Some((0, 0, 0, 0)));
        true
    }

    fn open_outside(window: &Window, url: &str) {
        if !super::opens_in_browser(url) {
            return;
        }

        #[cfg(target_os = "linux")]
        let activation_token = {
            use gtk::{gio, prelude::*};
            use tao::platform::unix::WindowExtUnix;

            let context = window.gtk_window().display().app_launch_context();
            context.and_then(|context| {
                // Wayland needs the click's activation token to focus an existing browser.
                context.set_timestamp(gtk::current_event_time());
                gio::AppInfo::create_from_commandline(
                    "xdg-open",
                    None,
                    gio::AppInfoCreateFlags::NONE,
                )
                .ok()
                .and_then(|app| context.startup_notify_id(&app, &[]))
            })
        };
        #[cfg(not(target_os = "linux"))]
        let activation_token: Option<String> = {
            let _ = window;
            None
        };

        crate::browser::open_browser(url, activation_token.as_deref());
    }

    #[cfg(target_os = "macos")]
    fn copy_screenshot(webview: &WebView, proxy: tao::event_loop::EventLoopProxy<UserEvent>) {
        use objc2_app_kit::{
            NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSPasteboard, NSPasteboardTypePNG,
        };
        use objc2_foundation::{NSDictionary, NSError};

        let done = block2::RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            // SAFETY: WebKit passes a valid or null NSImage that lives through the callback.
            let copied = match unsafe { image.as_ref() } {
                // SAFETY: likewise a valid or null NSError.
                None => Err(unsafe { error.as_ref() }.map_or_else(
                    || "WebKit returned no image".into(),
                    |e| e.localizedDescription().to_string(),
                )),
                Some(image) => image
                    .TIFFRepresentation()
                    .and_then(|tiff| NSBitmapImageRep::imageRepWithData(&tiff))
                    // SAFETY: an empty properties dictionary is valid for every file type.
                    .and_then(|bitmap| unsafe {
                        bitmap.representationUsingType_properties(
                            NSBitmapImageFileType::PNG,
                            &NSDictionary::new(),
                        )
                    })
                    .ok_or_else(|| "the snapshot could not be encoded as PNG".to_string())
                    .and_then(|png| {
                        let pasteboard = NSPasteboard::generalPasteboard();
                        pasteboard.clearContents();
                        pasteboard
                            // SAFETY: AppKit's constant, set before any code runs and never written.
                            .setData_forType(Some(&png), unsafe { NSPasteboardTypePNG })
                            .then_some(())
                            .ok_or_else(|| "the clipboard refused the image".to_string())
                    }),
            };
            let _ = proxy.send_event(UserEvent::ScreenshotCopied(copied));
        });
        let wk = webview.webview();
        // SAFETY: on the main thread with a live WKWebView; a null configuration is allowed and
        // `done` has the handler's `(NSImage *, NSError *)` signature, which WebKit copies.
        unsafe {
            let _: () = objc2::msg_send![
                &*wk,
                takeSnapshotWithConfiguration: std::ptr::null::<AnyObject>(),
                completionHandler: &*done
            ];
        }
    }
}
