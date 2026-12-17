use std::future::Future;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

pub const REAPER_INTERVAL: Duration = Duration::from_secs(30);

const LOW_MEMORY_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const MIN_IDLE_BEFORE_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdlePolicy {
    pub idle_timeout: Duration,
    pub max_idle: Option<usize>,
}

impl IdlePolicy {
    pub const DEFAULT: Self = Self {
        idle_timeout: Duration::from_secs(15 * 60),
        max_idle: None,
    };
    pub const LOW_MEMORY: Self = Self {
        idle_timeout: Duration::from_secs(2 * 60),
        max_idle: Some(1),
    };

    pub fn current() -> Self {
        static POLICY: LazyLock<IdlePolicy> =
            LazyLock::new(|| IdlePolicy::for_total_memory(total_memory_bytes()));
        *POLICY
    }

    fn for_total_memory(bytes: Option<u64>) -> Self {
        match bytes {
            Some(bytes) if bytes <= LOW_MEMORY_BYTES => Self::LOW_MEMORY,
            _ => Self::DEFAULT,
        }
    }

    pub fn over_limit(&self, idle: &[Duration]) -> Vec<usize> {
        let Some(max_idle) = self.max_idle else {
            return Vec::new();
        };
        let mut order = (0..idle.len()).collect::<Vec<_>>();
        order.sort_by_key(|&index| idle[index]);
        order
            .into_iter()
            .skip(max_idle)
            .filter(|&index| idle[index] >= MIN_IDLE_BEFORE_LIMIT)
            .collect()
    }
}

pub fn pick_idle(policy: IdlePolicy, idle_for: &[Duration]) -> Vec<(usize, &'static str)> {
    pick_idle_by(
        policy,
        idle_for,
        |index| (idle_for[index] >= policy.idle_timeout).then_some("idle-expired"),
        "idle-limit",
    )
}

pub fn pick_idle_by<R: Copy>(
    policy: IdlePolicy,
    idle_for: &[Duration],
    expired: impl Fn(usize) -> Option<R>,
    over_limit: R,
) -> Vec<(usize, R)> {
    let mut picked = Vec::new();
    let mut warm = Vec::new();
    for index in 0..idle_for.len() {
        match expired(index) {
            Some(reason) => picked.push((index, reason)),
            None => warm.push(index),
        }
    }
    let warm_idle_for = warm
        .iter()
        .map(|&index| idle_for[index])
        .collect::<Vec<_>>();
    picked.extend(
        policy
            .over_limit(&warm_idle_for)
            .into_iter()
            .map(|index| (warm[index], over_limit)),
    );
    picked
}

pub fn spawn_reaper<T, F>(
    host: &Arc<T>,
    wake: Option<Arc<Notify>>,
    reap: impl Fn(Arc<T>, Instant, IdlePolicy) -> F + Send + 'static,
) where
    T: Send + Sync + 'static,
    F: Future<Output = ()> + Send,
{
    let host = Arc::downgrade(host);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + REAPER_INTERVAL,
            REAPER_INTERVAL,
        );
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            match &wake {
                Some(wake) => tokio::select! {
                    _ = interval.tick() => {}
                    _ = wake.notified() => {}
                },
                None => {
                    interval.tick().await;
                }
            }
            let Some(host) = host.upgrade() else {
                break;
            };
            reap(host, Instant::now(), IdlePolicy::current()).await;
        }
    });
}

#[cfg(unix)]
fn total_memory_bytes() -> Option<u64> {
    // SAFETY: sysconf only reads system configuration values.
    let (pages, page_size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    let pages = u64::try_from(pages).ok()?;
    let page_size = u64::try_from(page_size).ok()?;
    pages.checked_mul(page_size)
}

#[cfg(windows)]
fn total_memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: MEMORYSTATUSEX is plain data; dwLength is set as the API requires.
    unsafe {
        let mut status: MEMORYSTATUSEX = std::mem::zeroed();
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut status) != 0).then_some(status.ullTotalPhys)
    }
}
