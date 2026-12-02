use orx_host_proto::{CancelOutcome, ProcessIdentity, Survivor};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::{Duration, Instant};

/// How long a process may stay unreadable while it forks, execs or exits on a busy machine.
const UNREADABLE_SETTLE: Duration = Duration::from_millis(1000);
const BRIEF_SETTLE: Duration = Duration::from_millis(15);

#[derive(Debug, Clone)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub starttime: u64,
    pub state: String,
}

impl Process {
    pub fn survivor(&self) -> Survivor {
        Survivor {
            pid: self.pid,
            starttime: self.starttime,
            state: self.state.clone(),
        }
    }

    pub fn live(&self) -> bool {
        !matches!(self.state.as_str(), "Z" | "X")
    }
}

#[cfg(not(target_os = "macos"))]
pub fn node() -> io::Result<String> {
    let mut bytes = [0u8; 256];
    // SAFETY: `bytes` is a live buffer of exactly `bytes.len()` bytes; `gethostname` writes at
    // most that many, and a missing NUL is handled below.
    if unsafe { libc::gethostname(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

#[cfg(target_os = "macos")]
pub fn node() -> io::Result<String> {
    let mut uuid = [0u8; 16];
    let timeout = libc::timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    // SAFETY: `uuid` is the 16-byte `uuid_t` buffer `gethostuuid` fills, and `timeout` is a live
    // `timespec`; both outlive the call.
    if unsafe { libc::gethostuuid(uuid.as_mut_ptr(), &timeout) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uuid.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn identity(pid: u32) -> io::Result<ProcessIdentity> {
    Ok(ProcessIdentity {
        node: node()?,
        boot_id: boot_id()?,
        pid,
        starttime: process(pid)?.starttime,
    })
}

pub fn alive(identity: &ProcessIdentity) -> io::Result<bool> {
    if identity.node != node()? {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "wrapper belongs to another node",
        ));
    }
    if identity.boot_id != boot_id()? {
        return Ok(false);
    }
    match process(identity.pid) {
        Ok(process) => Ok(process.starttime == identity.starttime && process.live()),
        Err(error) if vanished(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

fn vanished(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || matches!(error.raw_os_error(), Some(libc::ESRCH))
}

#[derive(Debug)]
pub struct Scan {
    pub processes: Vec<Process>,
    pub unreadable: Vec<u32>,
    pub complete: bool,
}

impl Scan {
    /// A previously seen process remains owned even after it scrubs its run tag.
    pub(crate) fn include(&mut self, known: &[Survivor]) -> io::Result<()> {
        for survivor in known {
            match process(survivor.pid) {
                Ok(process) if process.starttime == survivor.starttime && process.live() => {
                    if !self
                        .processes
                        .iter()
                        .any(|seen| seen.pid == process.pid && seen.starttime == process.starttime)
                    {
                        self.processes.push(process);
                    }
                }
                Ok(_) => {}
                Err(error) if vanished(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub fn outcome(&self, children_reaped: bool) -> CancelOutcome {
        if !self.processes.is_empty() {
            return CancelOutcome::Survivors;
        }
        if self.complete && children_reaped {
            CancelOutcome::Verified
        } else {
            CancelOutcome::Unverifiable {
                unreadable: self.unreadable.clone(),
            }
        }
    }
}

#[cfg_attr(test, derive(Default))]
pub(crate) struct ProcessTable {
    pub(crate) processes: BTreeMap<u32, Process>,
    pub(crate) tags: BTreeMap<String, BTreeSet<u32>>,
    unreadable: Vec<u32>,
}

impl ProcessTable {
    /// Unreadable processes started before `born_after` are left out: they cannot carry a tag
    /// minted after them.
    pub(crate) fn read(born_after: Option<u64>, settle: Duration) -> io::Result<Self> {
        Ok(Self::from_pids(
            pids()?,
            born_after,
            settle,
            process,
            process_uid,
            environment,
        ))
    }

    fn from_pids(
        pids: Vec<u32>,
        born_after: Option<u64>,
        settle: Duration,
        process: impl Fn(u32) -> io::Result<Process>,
        process_uid: impl Fn(u32) -> io::Result<u32>,
        environment: impl Fn(u32) -> io::Result<Vec<u8>>,
    ) -> Self {
        let mut table = Self {
            processes: BTreeMap::new(),
            tags: BTreeMap::new(),
            unreadable: vec![],
        };
        let mut unreadable: Vec<_> = pids
            .into_iter()
            .filter(|&pid| !table.inspect(pid, &process, &process_uid, &environment))
            .collect();
        let deadline = Instant::now() + settle;
        let mut delay = Duration::from_millis(5);
        loop {
            unreadable.retain(|pid| {
                born_after.is_none_or(|floor| {
                    table
                        .processes
                        .get(pid)
                        .is_none_or(|process| process.starttime >= floor)
                })
            });
            if unreadable.is_empty() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(delay.min(deadline.saturating_duration_since(Instant::now())));
            delay *= 2;
            unreadable.retain(|&pid| {
                let first = table.processes.remove(&pid);
                if !table.inspect(pid, &process, &process_uid, &environment) {
                    return true;
                }
                if let Some(mut exited) = first.filter(|_| !table.processes.contains_key(&pid)) {
                    exited.state = "X".into();
                    table.processes.insert(pid, exited);
                }
                false
            });
        }
        table.unreadable = unreadable;
        table
    }

    /// Records `pid` unless it is gone; false when it could not be read.
    fn inspect(
        &mut self,
        pid: u32,
        process: &impl Fn(u32) -> io::Result<Process>,
        process_uid: &impl Fn(u32) -> io::Result<u32>,
        environment: &impl Fn(u32) -> io::Result<Vec<u8>>,
    ) -> bool {
        // SAFETY: `getuid` takes no arguments and always succeeds.
        let uid = unsafe { libc::getuid() };
        let mut process = match process(pid) {
            Ok(process) => process,
            Err(error) if vanished(&error) => return true,
            Err(_) => {
                return match process_uid(pid) {
                    Ok(owner) if owner != uid => true,
                    Err(error) if vanished(&error) => true,
                    _ => false,
                };
            }
        };
        let mut readable = true;
        if process.uid == uid && process.live() {
            match environment(pid) {
                Ok(env) => {
                    for entry in env.split(|&byte| byte == 0) {
                        if let Some(tag) = entry
                            .strip_prefix(b"ORX_RUN_TAG=")
                            .and_then(|bytes| std::str::from_utf8(bytes).ok())
                        {
                            self.tags.entry(tag.to_owned()).or_default().insert(pid);
                        }
                    }
                }
                // Kept as an ancestor, so a child it leaves behind stays a descendant.
                Err(error) if vanished(&error) => process.state = "X".into(),
                Err(_) if openssh_session(pid) => {}
                Err(_) => readable = false,
            }
        }
        self.processes.insert(pid, process);
        readable
    }

    fn select(&self, wrapper: Option<&ProcessIdentity>, tag: &str, subreaper: bool) -> Scan {
        let live_wrapper = wrapper.filter(|identity| alive(identity).unwrap_or(false));
        let mut descendants: BTreeSet<_> = live_wrapper
            .map(|identity| identity.pid)
            .into_iter()
            .collect();
        loop {
            let before = descendants.len();
            for process in self.processes.values() {
                if descendants.contains(&process.ppid) {
                    descendants.insert(process.pid);
                }
            }
            if descendants.len() == before {
                break;
            }
        }
        if let Some(pids) = self.tags.get(tag) {
            descendants.extend(pids);
        }
        let processes = descendants
            .into_iter()
            .filter(|&pid| wrapper.is_none_or(|wrapper| pid != wrapper.pid))
            .filter_map(|pid| self.processes.get(&pid))
            .filter(|process| process.live())
            .cloned()
            .collect();
        Scan {
            processes,
            complete: (subreaper || cfg!(target_os = "macos"))
                && self.unreadable.is_empty()
                && live_wrapper.is_some()
                && wrapper.is_some_and(|wrapper| alive(wrapper).unwrap_or(false)),
            unreadable: self.unreadable.clone(),
        }
    }
}

pub fn scan(wrapper: Option<&ProcessIdentity>, tag: &str, subreaper: bool) -> io::Result<Scan> {
    scan_within(wrapper, tag, subreaper, UNREADABLE_SETTLE)
}

pub(crate) fn scan_brief(
    wrapper: Option<&ProcessIdentity>,
    tag: &str,
    subreaper: bool,
) -> io::Result<Scan> {
    scan_within(wrapper, tag, subreaper, BRIEF_SETTLE)
}

/// `settle` bounds the wait for processes unreadable mid-fork, exec or exit.
pub(crate) fn scan_within(
    wrapper: Option<&ProcessIdentity>,
    tag: &str,
    subreaper: bool,
    settle: Duration,
) -> io::Result<Scan> {
    if let Some(wrapper) = wrapper {
        if wrapper.node != node()? || wrapper.boot_id != boot_id()? {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "wrapper belongs to another node or boot",
            ));
        }
    }
    let born_after = wrapper.map(|wrapper| wrapper.starttime);
    Ok(ProcessTable::read(born_after, settle)?.select(wrapper, tag, subreaper))
}

pub fn signal(process: &Process, signal: i32) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: pidfd_open takes a pid and flags, no pointers; it returns a new fd or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, process.pid, 0) } as i32;
        if fd >= 0 {
            use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
            // SAFETY: `fd` is non-negative, fresh from pidfd_open, and owned by nothing else.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            if self::process(process.pid)?.starttime != process.starttime {
                return Ok(());
            }
            // SAFETY: `fd` is an open pidfd held by the `OwnedFd`; a null `siginfo_t` pointer and
            // zero flags are the documented defaults.
            if unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    signal,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            } == 0
            {
                return Ok(());
            }
            return Err(io::Error::last_os_error());
        }
        let error = io::Error::last_os_error();
        // Container seccomp profiles that predate pidfd answer EPERM, which pidfd_open never does.
        if !matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EPERM)
        ) {
            return Err(error);
        }
    }
    if self::process(process.pid)?.starttime != process.starttime {
        return Ok(());
    }
    // SAFETY: `kill` takes no pointers; pid reuse is the risk the starttime check above narrows.
    if unsafe { libc::kill(process.pid as i32, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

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

#[cfg(target_os = "linux")]
pub fn boot_id() -> io::Result<String> {
    Ok(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned())
}

#[cfg(target_os = "linux")]
pub fn pids() -> io::Result<Vec<u32>> {
    std::fs::read_dir("/proc")?
        .filter_map(|entry| match entry {
            Ok(entry) => entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok())
                .map(Ok),
            Err(error) => Some(Err(error)),
        })
        .collect()
}

pub fn parse_stat(pid: u32, uid: u32, stat: &str) -> io::Result<Process> {
    let (_, fields) = stat
        .rsplit_once(") ")
        .ok_or_else(|| io::Error::other("invalid proc stat"))?;
    let fields: Vec<_> = fields.split_whitespace().collect();
    let number = |index: usize| -> io::Result<u64> {
        fields
            .get(index)
            .ok_or_else(|| io::Error::other("short proc stat"))?
            .parse()
            .map_err(io::Error::other)
    };
    Ok(Process {
        pid,
        uid,
        ppid: number(1)?.try_into().map_err(io::Error::other)?,
        state: fields
            .first()
            .ok_or_else(|| io::Error::other("missing state"))?
            .to_string(),
        starttime: number(19)?,
    })
}

#[cfg(target_os = "linux")]
pub fn process(pid: u32) -> io::Result<Process> {
    let path = format!("/proc/{pid}");
    parse_stat(
        pid,
        process_uid(pid)?,
        &std::fs::read_to_string(format!("{path}/stat"))?,
    )
}

#[cfg(target_os = "linux")]
fn parse_uid(status: &str) -> io::Result<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|line| line.split_whitespace().next())
        .ok_or_else(|| io::Error::other("missing process Uid"))?
        .parse()
        .map_err(io::Error::other)
}

#[cfg(target_os = "linux")]
fn process_uid(pid: u32) -> io::Result<u32> {
    parse_uid(&std::fs::read_to_string(format!("/proc/{pid}/status"))?)
}

#[cfg(target_os = "macos")]
fn process_uid(pid: u32) -> io::Result<u32> {
    unsafe extern "C" {
        fn orx_process_uid(pid: libc::pid_t, uid: *mut libc::uid_t) -> libc::c_int;
    }

    let mut uid = 0;
    // SAFETY: `uid` is a live `uid_t` owned by this frame; `orx_process_uid` in process_uid.c
    // writes it only on success and keeps no pointer.
    if unsafe { orx_process_uid(pid as libc::pid_t, &mut uid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

#[cfg(target_os = "linux")]
fn environment(pid: u32) -> io::Result<Vec<u8>> {
    std::fs::read(format!("/proc/{pid}/environ"))
}

/// OpenSSH makes its processes non-dumpable, so their environment is unreadable even to the
/// owner; they never descend from a run.
#[cfg(target_os = "linux")]
fn openssh_session(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .is_ok_and(|comm| comm.trim_end() == "sshd" || comm.starts_with("sshd-"))
}

#[cfg(target_os = "macos")]
fn openssh_session(_: u32) -> bool {
    false
}

#[cfg(target_os = "macos")]
pub fn subreaper() -> io::Result<bool> {
    Ok(false)
}

#[cfg(target_os = "macos")]
pub fn boot_id() -> io::Result<String> {
    let mut bytes = [0u8; 128];
    let mut size = bytes.len();
    // SAFETY: the name is a NUL-terminated C literal, `size` holds the capacity of the live
    // `bytes` buffer, and no new value is set.
    if unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let uuid = std::ffi::CStr::from_bytes_until_nul(&bytes[..size]).map_err(io::Error::other)?;
    Ok(uuid.to_string_lossy().into_owned())
}

#[cfg(target_os = "macos")]
pub fn pids() -> io::Result<Vec<u32>> {
    // SAFETY: a null buffer of size 0 asks only for the required size; nothing is written.
    let count = unsafe { libc::proc_listpids(1, 0, std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    let mut pids = vec![0u32; count as usize / 4 + 1024];
    // SAFETY: `pids` is a live buffer of `pids.len() * 4` bytes, the size passed, and
    // `proc_listpids` writes no more than that.
    let bytes =
        unsafe { libc::proc_listpids(1, 0, pids.as_mut_ptr().cast(), (pids.len() * 4) as i32) };
    if bytes <= 0 || bytes as usize >= pids.len() * 4 {
        return Err(io::Error::other("incomplete process list"));
    }
    pids.truncate(bytes as usize / 4);
    pids.retain(|&pid| pid > 0);
    Ok(pids)
}

#[cfg(target_os = "macos")]
pub fn process(pid: u32) -> io::Result<Process> {
    // SAFETY: `proc_bsdinfo` is a plain C struct for which all-zero bytes are valid.
    let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
    let size = std::mem::size_of_val(&info) as i32;
    // SAFETY: `info` is owned by this frame, `size` is its exact size, and PROC_PIDTBSDINFO
    // writes at most one `proc_bsdinfo` into it.
    let result = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if result != size {
        return Err(io::Error::last_os_error());
    }
    Ok(Process {
        pid,
        ppid: info.pbi_ppid,
        uid: info.pbi_uid,
        starttime: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        state: if info.pbi_status == 5 { "Z" } else { "R" }.into(),
    })
}

#[cfg(target_os = "macos")]
fn environment(pid: u32) -> io::Result<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as i32];
    let mut bytes = vec![0; 1024 * 1024];
    let mut size = bytes.len();
    // SAFETY: `mib` holds the 3 names passed, `size` holds the capacity of the live `bytes`
    // buffer, and no new value is set.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    bytes.truncate(size);
    // KERN_PROCARGS2 starts with argc, then the executable path, argv and env strings.
    let argc = i32::from_ne_bytes(
        bytes
            .get(..4)
            .ok_or_else(|| io::Error::other("short procargs"))?
            .try_into()
            .map_err(io::Error::other)?,
    );
    if argc < 0 {
        return Err(io::Error::other("invalid argc"));
    }
    let mut rest = &bytes[4..];
    let end = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| io::Error::other("missing executable"))?;
    rest = &rest[end..];
    while rest.first() == Some(&0) {
        rest = &rest[1..];
    }
    for _ in 0..argc {
        let end = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| io::Error::other("missing argument"))?;
        rest = &rest[end + 1..];
    }
    Ok(rest.to_vec())
}
