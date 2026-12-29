//! An append-only record file of one JSON value per line (the Paper journal, the practice's
//! decisions): appended and synced line by line, never rewritten. A last line without its
//! newline was cut off while being written (it was never recorded): reading leaves it out
//! and the next append drops it.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Why a file could not be read.
pub(crate) enum ReadError {
    Io(io::Error),
    /// A complete line is not a value of the type.
    Corrupt,
}

/// The recorded lines, oldest first; none when the file does not exist.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>, ReadError> {
    let text = match fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(ReadError::Io(error)),
    };
    let complete = text
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |at| at + 1);
    text[..complete]
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).map_err(|_| ReadError::Corrupt))
        .collect()
}

/// Appends `entry` as one line and syncs it.
pub(crate) fn append<T: Serialize>(path: &Path, entry: &T) -> io::Result<()> {
    append_all(path, std::slice::from_ref(entry))
}

/// Appends `entries`, one line each, by one write and one sync: a stop in between leaves the
/// first lines of them at most (and a cut-off line, which reading leaves out), never a later
/// line without the ones before it.
pub(crate) fn append_all<T: Serialize>(path: &Path, entries: &[T]) -> io::Result<()> {
    let mut lines = Vec::new();
    for entry in entries {
        serde_json::to_writer(&mut lines, entry).map_err(io::Error::other)?;
        lines.push(b'\n');
    }
    // A line cut off by an earlier crash is dropped before appending. By a handle of its own,
    // opened to write: Windows refuses to shorten a file through a handle opened to append
    // (it may only add at the end), with "access denied".
    let text = match fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    if text.last().is_some_and(|&b| b != b'\n') {
        let complete = text
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |at| at + 1);
        let whole = OpenOptions::new().write(true).open(path)?;
        whole.set_len(complete as u64)?;
        whole.sync_all()?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(&lines).and_then(|()| file.sync_all())
}
