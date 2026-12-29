//! Files only their owner can read (the API keys): Unix permission bits, Windows ACLs.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::path::Path;

/// Whether no one but the file's owner can read it: on Unix, no permission bit for group or
/// others.
#[cfg(unix)]
pub fn is_private(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(path)?.permissions().mode() & 0o077 == 0)
}

/// Whether no one but the file's owner can read it: on Windows, its DACL allows nothing to
/// anyone but the current user (as [`restrict`] writes it). An inherited DACL, which also
/// allows SYSTEM and Administrators, is not private.
#[cfg(windows)]
pub fn is_private(path: &Path) -> io::Result<bool> {
    acl::user_only(&File::open(path)?)
}

/// Gives the files `options` creates `mode` (less the umask) on Unix. On Windows a private
/// mode (no bit for group or others) opens the file so that [`restrict`] can set its DACL.
pub fn set_mode(options: &mut OpenOptions, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    #[cfg(windows)]
    if mode & 0o077 == 0 {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_WRITE, WRITE_DAC};
        options.access_mode(FILE_GENERIC_WRITE | WRITE_DAC);
    }
}

/// Makes a file opened with [`set_mode`]'s private `mode` readable by its owner only, before
/// anything is written to it. On Unix `set_mode` did it already; on Windows its DACL is
/// replaced by one that allows the current user alone and inherits nothing.
pub fn restrict(file: &File, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = (file, mode);
        Ok(())
    }
    #[cfg(windows)]
    {
        if mode & 0o077 == 0 {
            acl::restrict(file)
        } else {
            Ok(())
        }
    }
}

/// Creates `dir` and its parents, `dir` with mode 0700 (less the umask) on Unix.
pub fn create_dir_private(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// The DACL of a file on Windows: set to the current user alone, and checked to be so.
#[cfg(windows)]
mod acl {
    use std::fs::File;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo,
    };
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, AddAccessAllowedAceEx,
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetLengthSid, GetTokenInformation,
        INHERITED_ACE, InitializeAcl, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    use windows_sys::Win32::System::SystemServices::{
        ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// The current user, as the process token's `TOKEN_USER` (which holds the SID).
    struct User {
        /// 8-byte aligned, as `TOKEN_USER` needs.
        buffer: Vec<u64>,
    }

    impl User {
        fn current() -> io::Result<User> {
            let mut token: HANDLE = ptr::null_mut();
            // SAFETY: the pseudo handle of this process and a place for the token handle.
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut len = 0u32;
            // SAFETY: asks only for the size (no buffer); the call fails with that size set.
            unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut len) };
            let mut buffer = vec![0u64; (len as usize).div_ceil(8).max(1)];
            // SAFETY: the buffer holds `len` bytes.
            let ok = unsafe {
                GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), len, &mut len)
            };
            let error = io::Error::last_os_error();
            // SAFETY: the token handle opened above, closed once.
            unsafe { CloseHandle(token) };
            if ok == 0 {
                return Err(error);
            }
            Ok(User { buffer })
        }

        /// The user's SID, valid while `self` lives.
        fn sid(&self) -> PSID {
            // SAFETY: GetTokenInformation filled the buffer with a TOKEN_USER.
            unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
    }

    /// Replaces the file's DACL by one allowing everything to the current user and nothing to
    /// anyone else, protected from inheriting the directory's.
    pub fn restrict(file: &File) -> io::Result<()> {
        let user = User::current()?;
        let sid = user.sid();
        // SAFETY: a valid SID from the token.
        let sid_len = unsafe { GetLengthSid(sid) } as usize;
        let size = size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() - size_of::<u32>() + sid_len;
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let acl = buffer.as_mut_ptr().cast::<ACL>();
        // SAFETY: the ACL buffer holds `size` bytes, enough for the one ACE.
        if unsafe { InitializeAcl(acl, size as u32, ACL_REVISION) } == 0
            || unsafe { AddAccessAllowedAceEx(acl, ACL_REVISION, 0, FILE_ALL_ACCESS, sid) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the file's handle (opened with WRITE_DAC by set_mode) and the ACL above.
        let status = unsafe {
            SetSecurityInfo(
                file.as_raw_handle() as HANDLE,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                acl,
                ptr::null(),
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(())
    }

    /// Whether the file's DACL allows nothing to anyone but the current user: every ACE is
    /// the user's allow or a deny, and none is inherited (data.md: an inherited DACL is not
    /// private, even one that allows only the user, since the directory's can change). No
    /// DACL (everyone may do anything) and any other kind of ACE are not.
    pub fn user_only(file: &File) -> io::Result<bool> {
        let user = User::current()?;
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the file's handle (opened for reading, which includes READ_CONTROL) and
        // places for the DACL and the descriptor that holds it.
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle() as HANDLE,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let only = (|| {
            if dacl.is_null() {
                return Ok(false);
            }
            // SAFETY: the DACL inside the descriptor GetSecurityInfo returned.
            let count = unsafe { (*dacl).AceCount };
            for index in 0..u32::from(count) {
                let mut ace = ptr::null_mut();
                // SAFETY: an index below the DACL's ACE count.
                if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: every ACE starts with an ACE_HEADER.
                let header = unsafe { &*ace.cast::<ACE_HEADER>() };
                if u32::from(header.AceFlags) & INHERITED_ACE != 0 {
                    return Ok(false);
                }
                let kind = u32::from(header.AceType);
                if kind == ACCESS_DENIED_ACE_TYPE {
                    continue;
                }
                if kind != ACCESS_ALLOWED_ACE_TYPE {
                    return Ok(false);
                }
                // SAFETY: an ACCESS_ALLOWED_ACE, whose SID starts at SidStart.
                let sid =
                    unsafe { ptr::addr_of_mut!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart) };
                // SAFETY: two valid SIDs.
                if unsafe { EqualSid(sid.cast(), user.sid()) } == 0 {
                    return Ok(false);
                }
            }
            Ok(true)
        })();
        // SAFETY: the descriptor GetSecurityInfo allocated, freed once.
        unsafe { LocalFree(descriptor) };
        only
    }
}

/// Writes a file readable by others, for tests of what refuses one: on Unix mode 0644 set
/// after the write (a umask such as 077 would narrow the create mode), on Windows the DACL
/// inherited from the directory.
#[cfg(test)]
pub(crate) fn write_plain(path: &Path, bytes: &[u8]) {
    crate::home::replace_file(path, bytes, 0o644).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file written private is private; one created plainly in the same directory is not
    /// (on Windows it inherits the directory's DACL, which allows SYSTEM and Administrators).
    #[test]
    fn a_private_file_is_private_and_a_plain_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("key");
        crate::home::replace_file(&private, b"k\n", 0o600).unwrap();
        assert!(is_private(&private).unwrap());
        assert_eq!(std::fs::read(&private).unwrap(), b"k\n");
        let plain = dir.path().join("plain");
        write_plain(&plain, b"p\n");
        assert!(!is_private(&plain).unwrap());
        // Replacing a private file keeps it private.
        crate::home::replace_file(&private, b"k2\n", 0o600).unwrap();
        assert!(is_private(&private).unwrap());
    }
}
