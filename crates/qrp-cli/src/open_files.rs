//! The most files this process may hold open at once.
//!
//! A view of a sealed Data Plane keeps every sealed file open (its columns are read and
//! decrypted when first used, `qrp_data` sealed.rs), so a process holds about as many files
//! as the view has sealed segments: a few thousand with ten years of daily data. A process
//! started by `launchd` on macOS may open 256 (the soft limit there), and one started from a
//! shell usually 256 to 1024, while the hard limit is far above. Every process of this binary
//! therefore raises its own soft limit to the hard one when it starts. Nothing is changed for
//! the machine or for other programs, and the limit is not above what the system already
//! allowed this process to ask for. The processes it starts (providers) inherit the limit.
//!
//! Windows has no such limit on the handles `std::fs::File` holds, so nothing is done there.

/// Raises the soft limit of open files to the hard limit (on macOS, to no more than the
/// system's limit per process, which a soft limit may not exceed). A failure changes nothing:
/// the process goes on with the limit it had, and what then cannot be opened is reported
/// where it is opened.
#[cfg(unix)]
pub fn raise() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes a full `rlimit` into the pointer on success.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
        return;
    }
    let wanted = limit.rlim_max.min(per_process());
    if wanted <= limit.rlim_cur {
        return;
    }
    limit.rlim_cur = wanted;
    // SAFETY: setrlimit reads a full `rlimit` from the pointer.
    let _ = unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) };
}

#[cfg(not(unix))]
pub fn raise() {}

/// The most a soft limit may be on this system whatever the hard limit says.
#[cfg(target_os = "macos")]
fn per_process() -> libc::rlim_t {
    // `kern.maxfilesperproc`: setrlimit refuses a soft limit above it (and the hard limit is
    // often "unlimited" there).
    let mut value: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name is a NUL-terminated string, and the system writes at most `size` bytes
    // of an `int` into `value`.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&raw mut value).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    match libc::rlim_t::try_from(value) {
        Ok(value) if status == 0 && value > 0 => value,
        // What every macOS allows (`OPEN_MAX`).
        _ => 10_240,
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn per_process() -> libc::rlim_t {
    libc::rlim_t::MAX
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn soft() -> Option<libc::rlim_t> {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: getrlimit writes a full `rlimit` into the pointer on success.
        (unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } == 0)
            .then_some(limit.rlim_cur)
    }

    /// As under `launchd`: a soft limit of 256 below a higher hard limit is raised, and a
    /// view of more sealed files than 256 can then be held. The limit is the whole process's,
    /// so the test runs in a process of its own ([`crate::alone`], 旧Issue 1902).
    #[test]
    fn a_low_soft_limit_is_raised_to_what_the_process_may_ask_for() {
        crate::alone::run(
            module_path!(),
            "a_low_soft_limit_is_raised_to_what_the_process_may_ask_for",
            a_low_soft_limit_is_raised,
        );
    }

    fn a_low_soft_limit_is_raised() {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: getrlimit writes a full `rlimit` into the pointer on success.
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) },
            0
        );
        let hard = limit.rlim_max;
        if hard <= 256 {
            // Nothing to raise to on such a machine.
            return;
        }
        limit.rlim_cur = 256;
        // SAFETY: setrlimit reads a full `rlimit` from the pointer.
        assert_eq!(
            unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) },
            0
        );
        assert_eq!(soft(), Some(256));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one");
        std::fs::write(&path, b"x").unwrap();
        let open = |count: usize| -> std::io::Result<Vec<std::fs::File>> {
            (0..count).map(|_| std::fs::File::open(&path)).collect()
        };
        assert!(open(300).is_err());

        raise();
        let raised = soft().unwrap();
        assert!(raised > 256, "{raised}");
        assert_eq!(raised, hard.min(per_process()));
        assert_eq!(open(300).unwrap().len(), 300);
        // A second call changes nothing.
        raise();
        assert_eq!(soft(), Some(raised));
    }
}
