use std::io;

pub fn kernel() -> io::Result<String> {
    // SAFETY: `utsname` is a struct of byte arrays, for which all-zero bytes are valid.
    let mut info = unsafe { std::mem::zeroed::<libc::utsname>() };
    // SAFETY: `info` is owned by this frame and outlives the call; `uname` only writes into it.
    if unsafe { libc::uname(&mut info) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful `uname` leaves `release` NUL-terminated within its array, and `info`
    // outlives the borrowed `CStr`.
    Ok(unsafe { std::ffi::CStr::from_ptr(info.release.as_ptr()) }
        .to_string_lossy()
        .into_owned())
}

pub fn supported_kernel(release: &str) -> bool {
    let mut parts = release
        .split('.')
        .filter_map(|part| part.parse::<u32>().ok());
    matches!((parts.next(), parts.next()), (Some(major), Some(minor)) if major > 3 || (major == 3 && minor >= 2))
}

#[cfg(target_os = "linux")]
pub fn subreaper() -> io::Result<bool> {
    // SAFETY: PR_SET_CHILD_SUBREAPER takes an integer flag and no pointers.
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EINVAL) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(target_os = "macos")]
pub fn subreaper() -> io::Result<bool> {
    Ok(false)
}
