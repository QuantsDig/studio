//! The `sealed` module in a browser (`wasm32`): there are no files and no keys there, so
//! nothing is sealed and nothing sealed can be opened. Same names as `sealed.rs`.
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::SchemaRef;

use crate::error::{Error, Result};

pub(crate) const SEALED_RELATIONS: [&str; 0] = [];
pub type Key = [u8; 32];
pub trait KeyStore: Send + Sync {
    fn get(&self, id: &str) -> io::Result<Option<Key>>;
    fn put(&self, id: &str, key: &Key) -> io::Result<()>;
}
pub fn install(_store: Arc<dyn KeyStore>) {}
pub fn random_id() -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}
pub fn wrap_secret(_plain: &[u8]) -> io::Result<Option<Vec<u8>>> {
    Ok(None)
}
#[derive(Debug, PartialEq, Eq)]
pub enum Secret {
    Plain,
    Opened(Vec<u8>),
    Locked,
}
pub fn open_secret(_bytes: &[u8]) -> Secret {
    Secret::Plain
}
pub(crate) fn is_on(_dir: &Path) -> bool {
    false
}
pub(crate) fn plane_key(_dir: &Path) -> Result<Option<Key>> {
    Ok(None)
}
pub(crate) fn plane_key_or_new(_dir: &Path) -> Result<Option<Key>> {
    Ok(None)
}
pub(crate) fn forget(_dir: &Path) -> io::Result<()> {
    Ok(())
}
pub(crate) fn seal(_batch: &RecordBatch, _key: &Key) -> Result<Vec<u8>> {
    Err(Error::KeyMissing)
}
pub(crate) fn is_sealed(_file: &File) -> io::Result<bool> {
    Ok(false)
}
pub fn decrypted_bytes() -> u64 {
    0
}
pub(crate) struct Sealed(RecordBatch);
impl Sealed {
    pub(crate) fn open(_p: &Path, _f: File, _s: &SchemaRef, _k: &Key) -> Result<Sealed> {
        Err(Error::KeyMissing)
    }
    pub(crate) fn num_rows(&self) -> usize {
        self.0.num_rows()
    }
    pub(crate) fn column(&self, c: usize) -> &ArrayRef {
        self.0.column(c)
    }
    pub(crate) fn batch(&self) -> &RecordBatch {
        &self.0
    }
}
