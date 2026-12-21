use std::ffi::c_void;
use std::io::{Error, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
const MOUNT_POINT: u32 = 0xA000_0003;
const REDIRECTION_TRUST: i32 = 16;

#[link(name = "kernel32")]
extern "system" {
    fn DeviceIoControl(
        handle: *mut c_void,
        code: u32,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn SetProcessMitigationPolicy(policy: i32, buffer: *const c_void, length: usize) -> i32;
}

fn make(link: &Path, target: &Path, folder: bool) -> std::io::Result<()> {
    if folder {
        std::fs::create_dir(link)?;
    } else {
        std::fs::write(link, "")?;
    }
    let print: Vec<u16> = target.as_os_str().encode_wide().collect();
    let substitute: Vec<u16> = "\\??\\".encode_utf16().chain(print.iter().copied()).collect();
    let (sub, shown) = (substitute.len() as u16 * 2, print.len() as u16 * 2);
    let mut data = Vec::new();
    data.extend(MOUNT_POINT.to_le_bytes());
    for value in [8 + sub + 2 + shown + 2, 0, 0, sub, sub + 2, shown] {
        data.extend(value.to_le_bytes());
    }
    for unit in substitute.iter().chain(&[0]).chain(&print).chain(&[0]) {
        data.extend(unit.to_le_bytes());
    }
    let handle = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(link)?;
    let mut returned = 0;
    let done = unsafe {
        DeviceIoControl(
            handle.as_raw_handle().cast(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            data.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if done == 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

fn contents(options: &mut std::fs::OpenOptions, path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    options.open(path)?.read_to_string(&mut text)?;
    Ok(text)
}

fn say<T: std::fmt::Debug>(what: &str, result: std::io::Result<T>) {
    match result {
        Ok(value) => println!("LINK | {what} | ok | {value:?}"),
        Err(error) => println!("LINK | {what} | error | {error}"),
    }
}

fn inspect(link: &Path) {
    let open = std::fs::OpenOptions::new;
    say("symlink_metadata (is_symlink, is_dir, attributes)", link.symlink_metadata().map(|m| (m.file_type().is_symlink(), m.is_dir(), m.file_attributes())));
    say("read_link", std::fs::read_link(link));
    say("metadata (is_file, len)", link.metadata().map(|m| (m.is_file(), m.len())));
    say("canonicalize", std::fs::canonicalize(link));
    say("plain open and read", contents(open().read(true), link));
    say("plain open for write", open().write(true).open(link).map(drop));
    say("open with FILE_FLAG_BACKUP_SEMANTICS and read", contents(open().read(true).custom_flags(BACKUP_SEMANTICS), link));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let link = Path::new(&args[2]);
    match args[1].as_str() {
        kind @ ("junction-dir" | "junction-file") => {
            if let Err(error) = make(link, Path::new(&args[3]), kind == "junction-dir") {
                println!("{kind}: {error}");
                std::process::exit(1);
            }
        }
        "inspect" => inspect(link),
        "guarded" => {
            let enforce: u32 = 1;
            let set = unsafe { SetProcessMitigationPolicy(REDIRECTION_TRUST, (&enforce as *const u32).cast(), 4) };
            println!("LINK | redirection guard on | {} | {}", set != 0, Error::last_os_error());
            inspect(link);
        }
        other => panic!("unknown command {other}"),
    }
}
