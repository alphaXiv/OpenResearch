//! Self-update on Windows. Where the shell installer updates other platforms,
//! orx unpacks the release archive itself, then does the two things Windows
//! makes the binary do for itself.
//!
//! Windows refuses to overwrite a mapped executable but allows renaming it. So
//! the release is unpacked into a staging directory, and only then is the
//! installed `orx.exe` renamed aside and the new one renamed into its place —
//! two renames, with no window in which `orx.exe` is half-written. The retired
//! copy is deleted by a later start, once every process that mapped it has
//! exited.
//!
//! While the desktop app's backend runs, only the unpacking and a first run of the
//! result happen; the restart then does just the two renames, from the staged
//! directory. A CLI install is swapped in one go.
//!
//! There is no `exec`, so a restarting `orx up` spawns the new binary and exits; the
//! child waits on the parent's process handle before binding the port.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use account::updates::LatestRelease;
use system::error::{anyhow, Result};

pub(crate) async fn fetch_manifest(
    timeout: std::time::Duration,
) -> Result<Option<account::updates::SingleAssetManifest>> {
    Ok(account::updates::fetch_canary_manifest(timeout)
        .await?
        .and_then(|mut manifest| {
            manifest
                .assets
                .remove("windows")
                .map(|asset| account::updates::SingleAssetManifest {
                    version: manifest.version,
                    tag: manifest.tag,
                    asset: asset.asset,
                    sha256: asset.sha256,
                    ancestors: manifest.ancestors,
                })
        }))
}

const RELAUNCH_WAIT_PID_ENV: &str = "ORX_RELAUNCH_WAIT_PID";

pub(super) fn relaunch(args: Vec<std::ffi::OsString>) -> std::io::Error {
    let Ok(exe) = std::env::current_exe() else {
        return std::io::Error::other("could not resolve the running executable");
    };
    let spawned = system::process::command(exe)
        .args(args)
        .env(RELAUNCH_WAIT_PID_ENV, std::process::id().to_string())
        .stdin(std::process::Stdio::inherit())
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

pub(super) fn await_replaced_parent() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    let Some(pid) = std::env::var(RELAUNCH_WAIT_PID_ENV)
        .ok()
        .and_then(|pid| pid.parse::<u32>().ok())
    else {
        return false;
    };
    // SAFETY: changing the environment is always safe on Windows.
    unsafe { std::env::remove_var(RELAUNCH_WAIT_PID_ENV) };
    // SAFETY: plain syscalls; the handle is closed on every path out.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return true;
        }
        WaitForSingleObject(process, 15_000);
        CloseHandle(process);
    }
    true
}

const STAGE_PREFIX: &str = ".orx-update-";

const STAGED_DIR: &str = ".orx-staged";

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn install(installed: &Path, archive: &[u8]) -> Result<()> {
    let scratch = new_scratch(installed)?;
    let swapped =
        unpack(&scratch, archive).and_then(|()| swap_staged(installed, &scratch.join("orx.exe")));
    let _ = std::fs::remove_dir_all(&scratch);
    swapped
}

pub(crate) fn staged_dir(installed: &Path) -> PathBuf {
    installed.with_file_name(STAGED_DIR)
}

pub(crate) fn stage_archive(
    installed: &Path,
    release: &LatestRelease,
    archive: &[u8],
) -> Result<PathBuf> {
    stage(installed, release, |scratch| unpack(scratch, archive))
}

pub(crate) fn stage_binary(
    installed: &Path,
    release: &LatestRelease,
    bytes: &[u8],
) -> Result<PathBuf> {
    if account::telemetry::build_channel() != "production" {
        return Err(anyhow!("This OpenResearch app is not an official build."));
    }
    stage(installed, release, |scratch| {
        let staged = scratch.join("orx.exe");
        std::fs::write(&staged, bytes)?;
        if signer(&staged).as_deref() != Some("alphaXiv Inc.") {
            return Err(anyhow!(
                "The downloaded app is not signed by the expected publisher."
            ));
        }
        Ok(())
    })
}

fn stage(
    installed: &Path,
    release: &LatestRelease,
    produce: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let scratch = new_scratch(installed)?;
    let built = (|| {
        produce(&scratch)?;
        launch_check(&scratch.join("orx.exe"))?;
        super::write_staged_release(&scratch, &release.version, &release.tag)
    })();
    if let Err(e) = built {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    Ok(scratch)
}

fn new_scratch(installed: &Path) -> Result<PathBuf> {
    // Beside the target, not in %TEMP%: a rename cannot cross volumes, and
    // preflight already proved this directory writable.
    let dir = installed
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", installed.display()))?;
    super::sweep_stale(dir, |name| name.starts_with(STAGE_PREFIX));
    let scratch = dir.join(format!("{STAGE_PREFIX}{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&scratch)?;
    Ok(scratch)
}

fn launch_check(exe: &Path) -> Result<()> {
    let mut child = system::process::command(exe)
        .args(["--no-telemetry", "version", "--build-id"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| anyhow!("The downloaded app could not be started: {e}"))?;
    let deadline = Instant::now() + LAUNCH_TIMEOUT;
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                return Err(anyhow!(
                    "The downloaded app failed to start ({status}). Nothing was installed."
                ))
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!(
                    "The downloaded app did not start within {} seconds. Nothing was installed.",
                    LAUNCH_TIMEOUT.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn unpack(scratch: &Path, archive: &[u8]) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(archive))
        .map_err(|e| anyhow!("The downloaded orx archive could not be read: {e}"))?;
    let mut exe = archive
        .by_name("orx.exe")
        .map_err(|e| anyhow!("The downloaded orx archive has no orx.exe: {e}"))?;
    let staged = scratch.join("orx.exe");
    std::fs::File::create(&staged)
        .and_then(|mut file| std::io::copy(&mut exe, &mut file))
        .map_err(|e| anyhow!("Could not unpack the new orx to {}: {e}", staged.display()))?;
    Ok(())
}

pub(crate) fn swap_staged(installed: &Path, staged: &Path) -> Result<()> {
    let retired = super::retired_path(installed);
    let moved_aside = match std::fs::rename(installed, &retired) {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            return Err(anyhow!(
                "Could not move {} aside: {}",
                installed.display(),
                err
            ))
        }
    };
    if let Err(err) = std::fs::rename(staged, installed) {
        if moved_aside {
            let _ = std::fs::rename(&retired, installed);
        }
        return Err(anyhow!(
            "Could not place the new orx at {}: {}",
            installed.display(),
            err
        ));
    }
    Ok(())
}

pub(crate) async fn repair_webview2() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    const SETUP: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
    const RUN: &str = "try { foreach ($verb in 'open', 'runas') { $p = Start-Process $env:SETUP '/silent /install' -Verb $verb -PassThru; if (!$p.WaitForExit(600000)) { throw 'The installer did not finish within 10 minutes.' }; if (!$p.ExitCode) { exit } }; throw \"Microsoft's installer ended with code $($p.ExitCode).\" } catch { [Console]::Error.Write($_.Exception.Message) }";

    let client = system::net::remote_client().timeout(LAUNCH_TIMEOUT);
    let download = client.build()?.get(SETUP);
    let setup = async { download.send().await?.error_for_status()?.bytes().await }
        .await
        .map_err(|e| anyhow!("Could not download the repair from Microsoft. Check your internet connection, then open OpenResearch again.\n\n{e}"))?;
    let file = new_scratch(&std::env::temp_dir().join("orx.exe"))?.join("WebView2Setup.exe");
    std::fs::write(&file, setup).map_err(|e| anyhow!("{}: {e}", file.display()))?;
    let mut options = std::fs::File::options();
    let _unchanged = options.read(true).share_mode(1).open(&file)?;
    if signer(&file).as_deref() != Some("Microsoft Corporation") {
        return Err(anyhow!(
            "The downloaded repair is not signed by Microsoft, so it was not run."
        ));
    }
    let run = system::process::command("powershell")
        .args(["-NoProfile", "-Command", RUN])
        .env("SETUP", &file)
        .output()
        .map_err(|e| anyhow!("Could not start PowerShell to run the repair: {e}"))?;
    if wry::webview_version().is_err() {
        let reason = String::from_utf8_lossy(&run.stderr);
        return Err(anyhow!("Open OpenResearch again and approve the administrator prompt, or ask whoever manages this PC.\n\n{reason}"));
    }
    Ok(())
}

fn signer(file: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Security::Cryptography::{
        CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE,
    };
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
        WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
        WTD_UI_NONE,
    };

    let path: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut verify = |data: &mut WINTRUST_DATA| {
        // SAFETY: `data` and the file info it points to outlive the call.
        unsafe {
            WinVerifyTrust(
                INVALID_HANDLE_VALUE.cast(),
                &mut action,
                (data as *mut WINTRUST_DATA).cast(),
            )
        }
    };

    let trusted = verify(&mut data) == 0;
    // SAFETY: the verify left its state open until the close below, and a
    // signer with a chain points at that many certificates.
    let name = trusted.then(|| unsafe {
        let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        let timestamper = WTHelperGetProvSignerFromChain(provider, 0, 1, 0);
        if signer.is_null() || (*signer).csCertChain == 0 {
            return None;
        }
        if timestamper.is_null() || (*timestamper).csCertChain == 0 {
            return None;
        }
        let mut name = [0u16; 256];
        let length = CertGetNameStringW(
            (*(*signer).pasCertChain).pCert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            name.as_mut_ptr(),
            name.len() as u32,
        );
        // The length counts the terminator.
        Some(String::from_utf16_lossy(
            &name[..length.saturating_sub(1) as usize],
        ))
    });
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    verify(&mut data);
    name.flatten()
}
