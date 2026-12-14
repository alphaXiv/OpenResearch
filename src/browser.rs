pub use orx_system::browser::open_browser;

pub fn open_dashboard(
    url: &str,
    mode: crate::telemetry::UpLaunchMode,
) -> Option<tokio::task::JoinHandle<()>> {
    orx_system::browser::open_dashboard(url, move || {
        crate::telemetry::capture_browser_open_failed(mode)
    })
}
