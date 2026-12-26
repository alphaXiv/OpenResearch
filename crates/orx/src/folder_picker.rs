use std::path::PathBuf;

use system::error::{anyhow, Result};

#[cfg(target_os = "macos")]
pub fn pick_folder() -> Result<Option<PathBuf>> {
    let output = system::process::command("osascript")
        .args([
            "-e",
            "POSIX path of (choose folder with prompt \"Choose a project folder\")",
        ])
        .output()
        .map_err(|error| anyhow!("Could not open the folder picker: {error}"))?;
    if output.status.success() {
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok((!path.is_empty()).then(|| PathBuf::from(path)));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("user canceled") {
        return Ok(None);
    }
    Err(anyhow!("The folder picker failed: {}", stderr.trim()))
}

#[cfg(target_os = "windows")]
pub fn pick_folder() -> Result<Option<PathBuf>> {
    use raw_window_handle::{
        DisplayHandle, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle,
        WindowHandle,
    };
    use std::num::NonZeroIsize;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetForegroundWindow, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_POPUP, WS_VISIBLE,
    };

    struct Owner(NonZeroIsize);
    impl HasWindowHandle for Owner {
        fn window_handle(
            &self,
        ) -> std::result::Result<WindowHandle<'_>, raw_window_handle::HandleError> {
            // SAFETY: the owner remains alive for the duration of the borrowed handle.
            Ok(unsafe {
                WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(self.0)))
            })
        }
    }
    impl HasDisplayHandle for Owner {
        fn display_handle(
            &self,
        ) -> std::result::Result<DisplayHandle<'_>, raw_window_handle::HandleError> {
            Ok(DisplayHandle::windows())
        }
    }
    impl Drop for Owner {
        fn drop(&mut self) {
            // SAFETY: this window was created on this thread and is no longer borrowed.
            unsafe {
                DestroyWindow(self.0.get() as _);
            }
        }
    }

    // A visible topmost owner keeps the modal dialog in front of the dashboard.
    // SAFETY: the class and window names are static NUL-terminated literals; every other
    // pointer is null, which CreateWindowExW accepts for no parent, menu, instance or param.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            windows_sys::core::w!("STATIC"),
            windows_sys::core::w!(""),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    let owner = Owner(NonZeroIsize::new(hwnd as isize).ok_or_else(|| {
        anyhow!(
            "Could not open the folder picker: {}",
            std::io::Error::last_os_error()
        )
    })?);
    // SAFETY: `hwnd` is the live window `owner` created on this thread and destroys on drop.
    unsafe {
        SetForegroundWindow(hwnd);
    }
    Ok(rfd::FileDialog::new()
        .set_title("Choose a project folder")
        .set_parent(&owner)
        .pick_folder())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn pick_folder() -> Result<Option<PathBuf>> {
    if ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .all(|name| std::env::var_os(name).is_none_or(|value| value.is_empty()))
    {
        return Err(anyhow!(
            "This machine has no display to show a folder picker on. Type the folder's path instead."
        ));
    }
    for (program, args) in [
        (
            "zenity",
            &[
                "--file-selection",
                "--directory",
                "--title=Choose a project folder",
            ][..],
        ),
        (
            "kdialog",
            &[
                "--getexistingdirectory",
                ".",
                "--title",
                "Choose a project folder",
            ][..],
        ),
    ] {
        let mut picker = system::process::command(program);
        picker.args(args);
        system::shell_env::restore_host_gui_env(&mut picker);
        // `.` is kdialog's start folder; the app's own is inside the read-only image.
        if let Ok(base) = system::paths::relative_base() {
            picker.current_dir(base);
        }
        let output = match picker.output() {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(anyhow!("Could not open the folder picker: {error}")),
        };
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return Ok((!path.is_empty()).then(|| PathBuf::from(path)));
        }
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        return Err(anyhow!(
            "The folder picker failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Err(anyhow!(
        "No native folder picker is available. Type the folder's path, or install zenity or kdialog."
    ))
}
