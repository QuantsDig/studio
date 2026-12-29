//! Peak memory of the current process, for the resource-limit gates: the peak resident set
//! size, and on macOS the peak physical footprint (docs/spec/verification.md §3.1).

use std::io;

/// The per-process peak RSS limit (500 MB, counted as 500 × 10^6 bytes).
pub const PEAK_RSS_LIMIT_BYTES: u64 = 500_000_000;

/// Peak RSS of this process in bytes (`VmHWM` on Linux, the peak physical footprint on macOS,
/// `getrusage` on the other Unix systems, the peak working set on Windows).
#[cfg(target_os = "linux")]
pub fn peak_rss_bytes() -> io::Result<u64> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|rest| rest.trim().strip_suffix("kB"))
        .and_then(|kb| kb.trim().parse::<u64>().ok())
        .map(|kb| kb * 1024)
        .ok_or_else(|| io::Error::other("VmHWM not found in /proc/self/status"))
}

/// Peak physical footprint of this process in bytes on macOS (`ri_lifetime_max_phys_footprint` of
/// `proc_pid_rusage`), the number the limit is judged by there. The resident set size of a
/// macOS process also counts the clean pages of mapped files and the pages `malloc` freed and
/// told the system it may reuse, so its peak (`getrusage`) is not the memory the process holds.
#[cfg(target_os = "macos")]
pub fn peak_rss_bytes() -> io::Result<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::uninit();
    // SAFETY: proc_pid_rusage writes a full `rusage_info_v4` of this process into the buffer on
    // success.
    let status = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: initialized by the successful call above.
    Ok(unsafe { info.assume_init() }.ri_lifetime_max_phys_footprint)
}

/// Peak RSS of this process in bytes (`getrusage` on the Unix systems other than Linux and
/// macOS).
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn peak_rss_bytes() -> io::Result<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage writes a full `rusage` into the pointer on success.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: initialized by the successful call above.
    let max_rss = unsafe { usage.assume_init() }.ru_maxrss as u64;
    // `ru_maxrss` is in kilobytes here.
    Ok(max_rss * 1024)
}

/// Peak working set of this process in bytes (`PeakWorkingSetSize`): on Windows, the most
/// physical memory the process held at once, Windows' counterpart of the peak RSS.
#[cfg(windows)]
pub fn peak_rss_bytes() -> io::Result<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: this process's pseudo handle and a counters struct of the size given in `cb`.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(counters.PeakWorkingSetSize as u64)
}

#[cfg(target_arch = "wasm32")]
pub fn peak_rss_bytes() -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_rss_grows_with_touched_memory() {
        let before = peak_rss_bytes().unwrap();
        assert!(before > 0);
        let block = vec![1u8; 64 * 1024 * 1024];
        assert_eq!(
            block.iter().map(|&b| u64::from(b)).sum::<u64>(),
            block.len() as u64
        );
        assert!(peak_rss_bytes().unwrap() >= before.max(64 * 1024 * 1024));
    }

    /// The clean pages of a mapped file are in the resident set but not in the footprint
    /// (macOS), so reading a 128 MB file through a map raises `ru_maxrss` by about its size and
    /// the peak footprint by far less.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_peak_footprint_does_not_count_the_clean_pages_of_a_mapped_file() {
        use std::io::Write;
        const SIZE: usize = 128 * 1024 * 1024;
        let mut file = tempfile::tempfile().unwrap();
        let chunk = vec![7u8; 1024 * 1024];
        for _ in 0..SIZE / chunk.len() {
            file.write_all(&chunk).unwrap();
        }
        file.sync_all().unwrap();
        let max_rss = || {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
            // SAFETY: getrusage writes a full `rusage` into the pointer on success.
            assert_eq!(
                unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
                0
            );
            // SAFETY: initialized by the successful call above.
            unsafe { usage.assume_init() }.ru_maxrss as u64
        };
        let (footprint_before, rss_before) = (peak_rss_bytes().unwrap(), max_rss());
        // SAFETY: the file is private to this test and not changed while mapped.
        let map = unsafe { memmap2::Mmap::map(&file) }.unwrap();
        let sum: u64 = map.iter().step_by(4096).map(|&b| u64::from(b)).sum();
        assert_eq!(sum, 7 * (SIZE / 4096) as u64);
        let (footprint_grew, rss_grew) = (
            peak_rss_bytes().unwrap() - footprint_before,
            max_rss() - rss_before,
        );
        assert!(rss_grew >= SIZE as u64 / 2, "max RSS grew {rss_grew}");
        assert!(
            footprint_grew < SIZE as u64 / 4,
            "peak footprint grew {footprint_grew}"
        );
    }
}
