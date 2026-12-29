//! The memory a process may use, and the part of it that work run at once reserves
//! (docs/spec/verification.md §3.1).
//!
//! A heavy job alone stays within [`JOB_BYTES`] (the gates measure it). The limit of the
//! process is larger: what is left of it once every heavy job that may run has its
//! [`JOB_BYTES`] is a pool, from which a job reserves the memory of each piece of work it
//! runs beside its first ([`reserve`]). The limit never changes a result, only how much runs
//! at once.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::peak_rss::PEAK_RSS_LIMIT_BYTES;
use crate::schedule::HEAVY_RUNNING;

/// What one heavy job may hold alone (the limit of the resource gates).
pub const JOB_BYTES: u64 = PEAK_RSS_LIMIT_BYTES;

/// The limit of a process when none is set and the host has the memory for it.
pub const DEFAULT_LIMIT_BYTES: u64 = 2_000_000_000;

/// The least limit: every heavy job that may run, alone (nothing runs beside).
pub const LEAST_LIMIT_BYTES: u64 = HEAVY_RUNNING as u64 * JOB_BYTES;

/// The limit that was set (0: none, the default of the host).
static LIMIT: AtomicU64 = AtomicU64::new(0);

/// The bytes reserved from the pool.
static RESERVED: AtomicU64 = AtomicU64::new(0);

/// Sets the limit of this process in bytes (the Service, from its home's setting); at least
/// [`LEAST_LIMIT_BYTES`].
pub fn set_limit_bytes(bytes: u64) {
    LIMIT.store(bytes.max(LEAST_LIMIT_BYTES), Ordering::Relaxed);
}

/// The limit of this process in bytes: the one set, else the host's default
/// ([`default_limit`] of its physical memory).
pub fn limit_bytes() -> u64 {
    match LIMIT.load(Ordering::Relaxed) {
        0 => default_limit(physical_bytes()),
        set => set,
    }
}

/// The default limit of a host with `physical` bytes of memory: [`DEFAULT_LIMIT_BYTES`], but
/// no more than a quarter of the memory, and at least [`LEAST_LIMIT_BYTES`]; the least when the
/// memory is not known.
pub fn default_limit(physical: Option<u64>) -> u64 {
    physical
        .map_or(LEAST_LIMIT_BYTES, |bytes| {
            DEFAULT_LIMIT_BYTES.min(bytes / 4)
        })
        .max(LEAST_LIMIT_BYTES)
}

/// The physical memory of this host in bytes, where it is known (Linux, macOS and Windows).
pub fn physical_bytes() -> Option<u64> {
    physical()
}

#[cfg(target_os = "linux")]
fn physical() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|rest| rest.trim().strip_suffix("kB"))
        .and_then(|kb| kb.trim().parse::<u64>().ok())
        .map(|kb| kb * 1024)
}

#[cfg(target_os = "macos")]
fn physical() -> Option<u64> {
    let mut bytes: u64 = 0;
    let mut size = size_of::<u64>();
    // SAFETY: `hw.memsize` is a 64-bit integer, written into `bytes` with its size in `size`.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && bytes > 0).then_some(bytes)
}

#[cfg(windows)]
fn physical() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: the structure is plain numbers; the call reads its length and fills the rest.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is a `MEMORYSTATUSEX` with its length set.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn physical() -> Option<u64> {
    None
}

/// Memory reserved from the pool for one piece of work run beside another; dropping it gives
/// the memory back.
#[derive(Debug)]
pub struct Reservation(u64);

impl Reservation {
    /// The bytes this holds.
    pub fn bytes(&self) -> u64 {
        self.0
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        RESERVED.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// Reserves `bytes` for each of up to `most` pieces of work run beside a job's first: as
/// many as the pool (the limit less [`JOB_BYTES`] for each heavy job that may run, less what
/// is reserved) still holds.
pub fn reserve(bytes: u64, most: usize) -> Vec<Reservation> {
    let pool = limit_bytes().saturating_sub(LEAST_LIMIT_BYTES);
    let mut reserved = Vec::new();
    while reserved.len() < most {
        let taken = RESERVED.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |now| {
            now.checked_add(bytes).filter(|total| *total <= pool)
        });
        if taken.is_err() {
            break;
        }
        reserved.push(Reservation(bytes));
    }
    reserved
}

/// Reserves what the pool still holds, up to `bytes` (`None` when it holds nothing): for
/// memory that work beside a job's first can use in any amount, such as its windows.
pub fn reserve_up_to(bytes: u64) -> Option<Reservation> {
    let pool = limit_bytes().saturating_sub(LEAST_LIMIT_BYTES);
    let mut taken = 0;
    RESERVED
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |now| {
            taken = bytes.min(pool.saturating_sub(now));
            now.checked_add(taken)
        })
        .ok()
        .filter(|_| taken > 0)
        .map(|_| Reservation(taken))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_follows_the_hosts_memory_between_the_least_and_two_gigabytes() {
        const GB: u64 = 1_000_000_000;
        assert_eq!(default_limit(Some(16 * GB)), DEFAULT_LIMIT_BYTES);
        assert_eq!(default_limit(Some(8 * GB)), DEFAULT_LIMIT_BYTES);
        // A quarter of the memory.
        assert_eq!(default_limit(Some(7 * GB)), 1_750_000_000);
        // Never below what the heavy jobs hold alone.
        assert_eq!(default_limit(Some(4 * GB)), LEAST_LIMIT_BYTES);
        assert_eq!(default_limit(None), LEAST_LIMIT_BYTES);
    }

    /// The hosts QRP runs on say their memory (a Windows host too: without it, the default
    /// would be the least whatever the machine has).
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn the_hosts_physical_memory_is_known() {
        assert!(physical_bytes().is_some_and(|bytes| bytes >= 256 * 1024 * 1024));
    }

    /// One test (the limit and the pool are the process's): the pool is what the limit leaves
    /// over the heavy jobs, reservations stop at it and come back when dropped.
    #[test]
    fn work_beside_reserves_from_what_the_limit_leaves_over_the_heavy_jobs() {
        set_limit_bytes(1);
        assert_eq!(limit_bytes(), LEAST_LIMIT_BYTES);
        assert!(reserve(1, 3).is_empty());
        set_limit_bytes(LEAST_LIMIT_BYTES + 500);
        let first = reserve(200, 5);
        assert_eq!(first.len(), 2);
        assert!(reserve(200, 1).is_empty());
        assert_eq!(reserve(100, 9).len(), 1);
        drop(first);
        assert_eq!(reserve(250, 9).len(), 2);
        assert_eq!(reserve(0, 4).len(), 4);
        // What is left, in any amount: all of it when less than asked for, nothing when none.
        let held = reserve(200, 1);
        let rest = reserve_up_to(1_000).unwrap();
        assert_eq!(rest.bytes(), 300);
        assert!(reserve_up_to(1).is_none());
        drop(rest);
        assert_eq!(reserve_up_to(120).unwrap().bytes(), 120);
        drop(held);
    }
}
