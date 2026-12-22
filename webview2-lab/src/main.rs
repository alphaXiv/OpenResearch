#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    lab::main()
}

#[cfg(windows)]
mod lab {
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{
        take_pwstr, CoreWebView2EnvironmentOptions,
        CreateCoreWebView2ControllerCompletedHandler,
        CreateCoreWebView2EnvironmentCompletedHandler, ExecuteScriptCompletedHandler,
        NavigationCompletedEventHandler, NewBrowserVersionAvailableEventHandler,
        ProcessFailedEventHandler,
    };
    use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, PeekMessageW, RegisterClassW,
        TranslateMessage, CW_USEDEFAULT, MSG, PM_REMOVE, WINDOW_EX_STYLE, WNDCLASSW,
        WS_OVERLAPPEDWINDOW,
    };

    type Failure = (String, String);

    fn failed(stage: &str, error: windows::core::Error) -> Failure {
        (stage.into(), format!("0x{:08X} {}", error.code().0, error.message()))
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mode = args.first().map(String::as_str).unwrap_or("controller");
        let flag = |name: &str| {
            args.iter()
                .position(|arg| arg == name)
                .and_then(|at| args.get(at + 1))
                .cloned()
        };
        let udf = flag("--udf").map(PathBuf::from);
        let browser_args = flag("--browser-args");
        let timeout = Duration::from_secs(
            flag("--timeout").and_then(|text| text.parse().ok()).unwrap_or(60),
        );
        let hold = flag("--hold").and_then(|text| text.parse().ok()).unwrap_or(0u64);
        if args.iter().any(|arg| arg == "--no-boxes") {
            use windows::Win32::System::Diagnostics::Debug::{
                SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX,
            };
            unsafe {
                SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX)
            };
        }
        let started = Instant::now();
        let result = match mode {
            "version" => version(),
            "env" => start(udf, browser_args, timeout, false, hold),
            "controller" => start(udf, browser_args, timeout, true, hold),
            "wry" => wry_like_the_app(timeout),
            "watch" => watch(udf, hold),
            "retry" => retry(udf, hold),
            "rebuild" => rebuild(),
            "inloop" => in_loop(timeout),
            other => Err(("args".into(), other.into())),
        };
        let took = started.elapsed().as_millis();
        match result {
            Ok(detail) => println!("PROBE {mode} OK {detail} ({took} ms)"),
            Err((stage, error)) => {
                println!("PROBE {mode} FAIL at={stage} {error} ({took} ms)");
                std::process::exit(1);
            }
        }
        std::process::exit(0);
    }

    fn version() -> Result<String, Failure> {
        let mut found = PWSTR::null();
        unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut found) }
            .map_err(|error| failed("GetAvailable", error))?;
        if found.is_null() {
            return Ok("null".into());
        }
        let text = unsafe { found.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(found.0.cast())) };
        Ok(text)
    }

    fn pump_until<T>(rx: &mpsc::Receiver<T>, stage: &str, limit: Duration) -> Result<T, Failure> {
        let deadline = Instant::now() + limit;
        let mut msg = MSG::default();
        loop {
            if let Ok(value) = rx.try_recv() {
                return Ok(value);
            }
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if Instant::now() > deadline {
                return Err((stage.into(), "TIMEOUT".into()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn hidden_window() -> Result<HWND, Failure> {
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|error| failed("module", error))?;
            let class = windows::core::w!("WebView2Lab");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            });
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                class,
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                400,
                300,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .map_err(|error| failed("window", error))
        }
    }

    struct Started {
        environment: ICoreWebView2Environment,
        controller: Option<ICoreWebView2Controller>,
    }

    fn open(
        udf: Option<PathBuf>,
        browser_args: Option<String>,
        limit: Duration,
        controller: bool,
    ) -> Result<Started, Failure> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let options = CoreWebView2EnvironmentOptions::default();
            options.set_additional_browser_arguments(browser_args.unwrap_or_else(|| {
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".into()
            }));
            let folder = udf
                .map(|dir| HSTRING::from(dir.as_os_str()))
                .unwrap_or_default();
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &folder,
                &ICoreWebView2EnvironmentOptions::from(options),
                &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                    move |code, environment| {
                        let _ = tx.send(code.and_then(|()| {
                            environment.ok_or_else(|| windows::core::Error::from(E_POINTER))
                        }));
                        Ok(())
                    },
                )),
            )
            .map_err(|error| failed("CreateEnvironment", error))?;
            let environment = pump_until(&rx, "EnvironmentCompleted", limit)?
                .map_err(|error| failed("EnvironmentCompleted", error))?;
            if !controller {
                return Ok(Started { environment, controller: None });
            }
            let window = hidden_window()?;
            let (tx, rx) = mpsc::channel();
            environment
                .CreateCoreWebView2Controller(
                    window,
                    &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |code, controller| {
                            let _ = tx.send(code.and_then(|()| {
                                controller.ok_or_else(|| windows::core::Error::from(E_POINTER))
                            }));
                            Ok(())
                        },
                    )),
                )
                .map_err(|error| failed("CreateController", error))?;
            let controller = pump_until(&rx, "ControllerCompleted", limit)?
                .map_err(|error| failed("ControllerCompleted", error))?;
            let _ = controller.SetBounds(RECT { left: 0, top: 0, right: 400, bottom: 300 });
            Ok(Started { environment, controller: Some(controller) })
        }
    }

    fn describe(environment: &ICoreWebView2Environment) -> String {
        unsafe {
            let mut version = PWSTR::null();
            let _ = environment.BrowserVersionString(&mut version);
            let mut folder = PWSTR::null();
            if let Ok(env7) = environment.cast::<ICoreWebView2Environment7>() {
                let _ = env7.UserDataFolder(&mut folder);
            }
            format!(
                "version={} udf={}",
                take_pwstr(version),
                take_pwstr(folder)
            )
        }
    }

    fn render(webview: &ICoreWebView2, limit: Duration) -> Result<String, Failure> {
        unsafe {
            let (tx, rx) = mpsc::channel();
            let mut token = 0i64;
            webview
                .add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut ok = windows::core::BOOL::default();
                            args.IsSuccess(&mut ok)?;
                            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                            args.WebErrorStatus(&mut status)?;
                            let _ = tx.send((ok.as_bool(), status.0));
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .map_err(|error| failed("handler", error))?;
            webview
                .NavigateToString(&HSTRING::from("<title>lab</title><style>p{color:red}</style><p>hello</p>"))
                .map_err(|error| failed("Navigate", error))?;
            let (ok, status) = pump_until(&rx, "NavigationCompleted", limit)?;
            if !ok {
                return Err(("NavigationCompleted".into(), format!("web status {status}")));
            }
            let (tx, rx) = mpsc::channel();
            webview
                .ExecuteScript(
                    &HSTRING::from("6*7 + ' style=' + getComputedStyle(document.querySelector('style')).display"),
                    &ExecuteScriptCompletedHandler::create(Box::new(move |code, value| {
                        let _ = tx.send(code.map(|()| value));
                        Ok(())
                    })),
                )
                .map_err(|error| failed("ExecuteScript", error))?;
            pump_until(&rx, "ScriptCompleted", limit)?
                .map_err(|error| failed("ScriptCompleted", error))
        }
    }

    fn start(
        udf: Option<PathBuf>,
        browser_args: Option<String>,
        limit: Duration,
        controller: bool,
        hold: u64,
    ) -> Result<String, Failure> {
        let begun = Instant::now();
        let started = open(udf, browser_args, limit, controller)?;
        let mut detail = describe(&started.environment);
        detail.push_str(&format!(" created_ms={}", begun.elapsed().as_millis()));
        if let Some(controller) = &started.controller {
            let webview = unsafe { controller.CoreWebView2() }
                .map_err(|error| failed("CoreWebView2", error))?;
            let script = render(&webview, limit)?;
            detail.push_str(&format!(" script={script}"));
        }
        if hold > 0 {
            println!("HOLDING {detail}");
            std::thread::sleep(Duration::from_secs(hold));
        }
        if let Some(controller) = &started.controller {
            let _ = unsafe { controller.Close() };
        }
        Ok(detail)
    }

    fn retry(udf: Option<PathBuf>, seconds: u64) -> Result<String, Failure> {
        let begun = Instant::now();
        let mut last = String::new();
        loop {
            let attempt = open(udf.clone(), None, Duration::from_secs(30), true).and_then(|started| {
                let controller = started.controller.as_ref().expect("asked for one");
                let webview = unsafe { controller.CoreWebView2() }
                    .map_err(|error| failed("CoreWebView2", error))?;
                let script = render(&webview, Duration::from_secs(30))?;
                Ok(format!("{} script={script}", describe(&started.environment)))
            });
            match attempt {
                Ok(detail) => return Ok(format!("same process, after {} s: {detail}", begun.elapsed().as_secs())),
                Err((stage, error)) => {
                    let line = format!("{stage} {error}");
                    if line != last {
                        println!("RETRY at {} s: {line}", begun.elapsed().as_secs());
                        last = line.clone();
                    }
                    if begun.elapsed().as_secs() > seconds {
                        return Err((stage, error));
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    fn watch(udf: Option<PathBuf>, seconds: u64) -> Result<String, Failure> {
        let started = open(udf, None, Duration::from_secs(60), true)?;
        let controller = started.controller.as_ref().expect("asked for one");
        let webview = unsafe { controller.CoreWebView2() }
            .map_err(|error| failed("CoreWebView2", error))?;
        render(&webview, Duration::from_secs(60))?;
        let mut pid = 0u32;
        let _ = unsafe { webview.BrowserProcessId(&mut pid) };
        println!("WATCHING browser_pid={pid} {}", describe(&started.environment));
        let begun = Instant::now();
        let mut token = 0i64;
        unsafe {
            webview
                .add_ProcessFailed(
                    &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                            args.ProcessFailedKind(&mut kind)?;
                            let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                            if let Ok(args) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                                let _ = args.Reason(&mut reason);
                            }
                            println!(
                                "EVENT ProcessFailed kind={} reason={} at={} ms",
                                kind.0,
                                reason.0,
                                begun.elapsed().as_millis()
                            );
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .map_err(|error| failed("handler", error))?;
            started
                .environment
                .add_NewBrowserVersionAvailable(
                    &NewBrowserVersionAvailableEventHandler::create(Box::new(move |_, _| {
                        println!(
                            "EVENT NewBrowserVersionAvailable at={} ms",
                            begun.elapsed().as_millis()
                        );
                        Ok(())
                    })),
                    &mut token,
                )
                .map_err(|error| failed("handler", error))?;
        }
        let (_keep, never) = mpsc::channel::<()>();
        let _ = pump_until(&never, "watch", Duration::from_secs(seconds));
        let mut url = PWSTR::null();
        let source = unsafe { webview.Source(&mut url) };
        let after = match source {
            Ok(()) => format!("Source ok {}", take_pwstr(url)),
            Err(error) => format!("Source 0x{:08X}", error.code().0),
        };
        let again = unsafe { webview.NavigateToString(&HSTRING::from("<p>again</p>")) };
        let after = match again {
            Ok(()) => format!("{after}; Navigate ok"),
            Err(error) => format!("{after}; Navigate 0x{:08X}", error.code().0),
        };
        Ok(after)
    }

    fn guarded(window: &tao::window::Window, limit: Duration) -> Result<wry::WebView, String> {
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

        let main_thread = unsafe { GetCurrentThreadId() };
        let finished = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let shared = finished.clone();
        let watchdog = std::thread::spawn(move || {
            let (done, wake) = &*shared;
            let guard = done.lock().unwrap();
            let (guard, _) = wake.wait_timeout_while(guard, limit, |done| !*done).unwrap();
            if !*guard {
                let _ = unsafe { PostThreadMessageW(main_thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
        });
        let built = wry::WebViewBuilder::new().with_transparent(true).build(window);
        *finished.0.lock().unwrap() = true;
        finished.1.notify_all();
        let _ = watchdog.join();
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, WM_QUIT, WM_QUIT, PM_REMOVE) }.as_bool() {}
        built.map_err(|error| error.to_string())
    }

    fn in_loop(limit: Duration) -> Result<String, Failure> {
        use tao::event::{Event, StartCause};
        use tao::event_loop::{ControlFlow, EventLoopBuilder};
        use tao::window::WindowBuilder;

        let event_loop = EventLoopBuilder::<u32>::with_user_event().build();
        let proxy = event_loop.create_proxy();
        let window = WindowBuilder::new()
            .with_title("lab")
            .build(&event_loop)
            .map_err(|error| ("tao".to_string(), error.to_string()))?;
        let mut webview = None;
        let begun = Instant::now();
        event_loop.run(move |event, _, flow| {
            *flow = ControlFlow::Wait;
            let turn = match event {
                Event::NewEvents(StartCause::Init) => 0,
                Event::UserEvent(turn) => turn,
                _ => return,
            };
            println!("INLOOP turn {turn} starts at {} ms", begun.elapsed().as_millis());
            drop(webview.take());
            match guarded(&window, limit) {
                Ok(built) => {
                    println!("INLOOP turn {turn} built at {} ms", begun.elapsed().as_millis());
                    webview = Some(built);
                    if turn >= 100 {
                        std::process::exit(0);
                    }
                    let proxy = proxy.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(1));
                        let _ = proxy.send_event(100);
                    });
                }
                Err(error) => {
                    println!("INLOOP turn {turn} failed at {} ms: {error}", begun.elapsed().as_millis());
                    if turn > 30 {
                        std::process::exit(1);
                    }
                    let proxy = proxy.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(3));
                        let _ = proxy.send_event(turn + 1);
                    });
                }
            }
        })
    }

    fn rebuild() -> Result<String, Failure> {
        use tao::dpi::LogicalSize;
        use tao::event_loop::EventLoopBuilder;
        use tao::window::WindowBuilder;
        use windows::Win32::System::Threading::{
            OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
            PROCESS_TERMINATE,
        };
        use wry::WebViewExtWindows;

        let event_loop = EventLoopBuilder::<()>::with_user_event().build();
        let window = WindowBuilder::new()
            .with_title("lab")
            .with_inner_size(LogicalSize::new(600.0, 400.0))
            .build(&event_loop)
            .map_err(|error| ("tao".to_string(), error.to_string()))?;
        let build = || {
            wry::WebViewBuilder::new()
                .with_transparent(true)
                .build(&window)
                .map_err(|error| ("wry".to_string(), error.to_string()))
        };
        let mut webview = Some(build()?);
        for turn in 1..=4 {
            let mut pid = 0u32;
            if let Some(webview) = &webview {
                let _ = unsafe { webview.webview().BrowserProcessId(&mut pid) };
            }
            let begun = Instant::now();
            if turn < 4 {
                unsafe {
                    let process = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid)
                        .map_err(|error| failed("OpenProcess", error))?;
                    let _ = TerminateProcess(process, 1);
                    WaitForSingleObject(process, 5000);
                }
            }
            drop(webview.take());
            webview = Some(build()?);
            let size = 400.0 + 50.0 * f64::from(turn);
            window.set_inner_size(LogicalSize::new(size, 300.0));
            let (_keep, never) = mpsc::channel::<()>();
            let _ = pump_until(&never, "settle", Duration::from_millis(700));
            let mut bounds = RECT::default();
            let live = webview.as_ref().expect("just built");
            let _ = unsafe { live.controller().Bounds(&mut bounds) };
            let mut next = 0u32;
            let _ = unsafe { live.webview().BrowserProcessId(&mut next) };
            println!(
                "REBUILD {turn} killed={} {pid}->{next} in {} ms; window {:?} view {}x{}",
                turn < 4,
                begun.elapsed().as_millis(),
                window.inner_size(),
                bounds.right - bounds.left,
                bounds.bottom - bounds.top
            );
        }
        Ok("four rebuilds in one process".into())
    }

    fn wry_like_the_app(limit: Duration) -> Result<String, Failure> {
        use tao::event_loop::EventLoopBuilder;
        use tao::window::WindowBuilder;

        let event_loop = EventLoopBuilder::<()>::with_user_event().build();
        let window = WindowBuilder::new()
            .with_title("lab")
            .with_visible(false)
            .build(&event_loop)
            .map_err(|error| ("tao".to_string(), error.to_string()))?;
        let builder = wry::WebViewBuilder::new()
            .with_transparent(true)
            .with_initialization_script("window.lab = true;");
        let main_thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let (finished, wait) = mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            let expired = wait.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout);
            if expired {
                let _ = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        main_thread,
                        windows::Win32::UI::WindowsAndMessaging::WM_QUIT,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
            expired
        });
        let built = builder.build(&window);
        drop(finished);
        if watchdog.join().unwrap_or(false) {
            println!("WATCHDOG ended the wait after {} s", limit.as_secs());
        }
        match built {
            Ok(webview) => {
                let detail = format!("url={:?}", webview.url());
                drop(webview);
                Ok(detail)
            }
            Err(error) => Err((
                "wry".into(),
                format!("dialog text: \"Could not open the dashboard view: {error}\""),
            )),
        }
    }
}
