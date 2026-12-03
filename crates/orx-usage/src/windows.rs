use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

use crate::{MachineUsage, Run, Ticks};

pub(crate) fn ticks() -> Option<Ticks> {
    let filetime_u64 =
        |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    let zero = || FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut idle_ft, mut kernel_ft, mut user_ft) = (zero(), zero(), zero());
    // SAFETY: valid mutable pointers to stack-allocated FILETIME structs.
    if unsafe { GetSystemTimes(&mut idle_ft, &mut kernel_ft, &mut user_ft) } == 0 {
        return None;
    }
    let idle = filetime_u64(idle_ft);
    let total = filetime_u64(kernel_ft).saturating_add(filetime_u64(user_ft));
    Some(Ticks {
        total: (total.saturating_sub(idle), total),
        cores: Vec::new(),
    })
}

pub(crate) fn fill(run: &Run, usage: &mut MachineUsage) {
    usage.hostname = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.is_empty());

    // SAFETY: MEMORYSTATUSEX is plain data, so all-zero bytes are a valid value.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: properly sized MEMORYSTATUSEX struct.
    if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
        usage.mem_total_bytes = status.ullTotalPhys;
        usage.mem_used_bytes = status.ullTotalPhys.saturating_sub(status.ullAvailPhys);
        usage.mem_available_bytes = Some(status.ullAvailPhys);
    } else {
        usage.gaps.push(format!(
            "Couldn't read memory use ({}).",
            std::io::Error::last_os_error()
        ));
    }

    crate::nvidia::fill(run, usage);
}
