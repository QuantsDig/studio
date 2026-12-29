//! File operations whose system calls differ between Unix and Windows.
//!
//! On Unix these are the standard library's own (`pread`/`pwrite`, `fsync` of a directory),
//! re-exported or called as before; Windows gets the same names.

use std::fs::File;
use std::io;
use std::path::Path;

/// A file mapped into memory to read.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use memmap2::Mmap;

/// The same name where no file can be mapped (`wasm32`): mapping answers `Unsupported`, so
/// one of these is never made.
#[cfg(target_arch = "wasm32")]
pub(crate) struct Mmap(std::convert::Infallible);

#[cfg(target_arch = "wasm32")]
impl Mmap {
    /// # Safety
    ///
    /// Nothing is mapped; the signature is `memmap2`'s.
    pub(crate) unsafe fn map(_file: &File) -> io::Result<Mmap> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(target_arch = "wasm32")]
impl std::ops::Deref for Mmap {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self.0 {}
    }
}

/// Positional reads and writes (`read_exact_at`, `write_all_at`).
#[cfg(unix)]
pub use std::os::unix::fs::FileExt;

/// Positional reads and writes, with the names of `std::os::unix::fs::FileExt`.
///
/// Windows reads and writes at an offset with `seek_read`/`seek_write`, which also move the
/// file's cursor; QRP reads and writes these files only at offsets.
#[cfg(windows)]
pub trait FileExt {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> io::Result<()>;
    fn write_all_at(&self, buf: &[u8], offset: u64) -> io::Result<()>;
}

#[cfg(windows)]
impl FileExt for File {
    fn read_exact_at(&self, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt as _;
        while !buf.is_empty() {
            match self.seek_read(buf, offset) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "failed to fill whole buffer",
                    ));
                }
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn write_all_at(&self, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt as _;
        while !buf.is_empty() {
            match self.seek_write(buf, offset) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write whole buffer",
                    ));
                }
                Ok(n) => {
                    buf = &buf[n..];
                    offset += n as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// In a browser (`wasm32`) there are no files: the crate builds there so that the expressions
/// and the bars in memory can be used, and every file operation answers `Unsupported`.
#[cfg(target_arch = "wasm32")]
pub trait FileExt {
    fn read_exact_at(&self, buf: &mut [u8], offset: u64) -> io::Result<()>;
    fn write_all_at(&self, buf: &[u8], offset: u64) -> io::Result<()>;
}

#[cfg(target_arch = "wasm32")]
impl FileExt for File {
    fn read_exact_at(&self, _buf: &mut [u8], _offset: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn write_all_at(&self, _buf: &[u8], _offset: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Makes the directory's entries (a rename into it) durable: `fsync` of the directory on Unix.
/// Windows cannot open a directory as a file, and NTFS journals its metadata, so there it does
/// nothing.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Reads a file that is replaced by a rename (written whole beside it, then renamed onto it)
/// while others read it.
///
/// On Unix a reader gets the old file or the new one. Windows refuses to open the name for
/// the instant the rename takes (`ERROR_ACCESS_DENIED`; seen 2026-11-29 on the Windows runner,
/// four writers replacing a file a reader read in a loop), so the read is tried again a few
/// times, for 63 ms at most; a file that really may not be read fails after that. The
/// content is never a part either way.
pub fn read_replaced(path: &Path) -> io::Result<Vec<u8>> {
    let mut wait_ms = 1;
    loop {
        match std::fs::read(path) {
            Err(error)
                if cfg!(windows)
                    && error.kind() == io::ErrorKind::PermissionDenied
                    && wait_ms <= 32 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(wait_ms));
                wait_ms *= 2;
            }
            result => return result,
        }
    }
}

/// [`read_replaced`] as text.
pub fn read_replaced_to_string(path: &Path) -> io::Result<String> {
    String::from_utf8(read_replaced(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The file's identity, the same for every name a hard link gives it: its device and inode on
/// Unix, its volume serial number and file index on Windows.
pub fn file_identity(path: &Path) -> io::Result<(u64, u64)> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(path)?;
        Ok((metadata.dev(), metadata.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let file = File::open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: an open file's handle and a struct the call fills.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            u64::from(info.dwVolumeSerialNumber),
            u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positional_reads_and_writes_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cells");
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all_at(b"world", 6).unwrap();
        file.write_all_at(b"hello ", 0).unwrap();
        let mut read = [0u8; 5];
        file.read_exact_at(&mut read, 6).unwrap();
        assert_eq!(&read, b"world");
        let mut past_end = [0u8; 4];
        let error = file.read_exact_at(&mut past_end, 9).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        sync_dir(dir.path()).unwrap();
    }

    #[test]
    fn a_hard_link_has_its_file_s_identity_and_a_copy_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, b"cells").unwrap();
        std::fs::hard_link(&file, dir.path().join("b")).unwrap();
        std::fs::copy(&file, dir.path().join("c")).unwrap();
        let identity = file_identity(&file).unwrap();
        assert_eq!(file_identity(&dir.path().join("b")).unwrap(), identity);
        assert_ne!(file_identity(&dir.path().join("c")).unwrap(), identity);
    }
}
