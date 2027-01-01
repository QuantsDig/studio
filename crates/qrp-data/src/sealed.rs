//! Sealed segment files (docs/spec/data.md §4.14): the segments of the relations fetched from a
//! paid source are written encrypted, with a key that is kept outside the data root, so that
//! the files of a copied data root cannot be read without the key of the machine they were
//! written on. A process without a key store ([`install`]) writes plain files, and cannot
//! read sealed ones.
//!
//! A sealed file holds each column of the segment as an Arrow IPC file of its own, encrypted
//! by itself, so that a reader decrypts only the columns it reads:
//!
//! ```text
//! "QRPSEAL1" | salt (16) | columns u32 | rows u64 | columns × (offset u64, length u64) | tag (16)
//! per column, at its offset: ciphertext (length bytes) | one 16-byte tag per 64KB of it
//! ```
//!
//! AES-256-GCM. The key of a file is HKDF-SHA256 of the data root's key with the file's salt;
//! the nonce of a part is its column and its number in the column; the part's place, the
//! column's length and the segment's shape are authenticated with it. The header's tag
//! authenticates the header, so that a file is known to open with the key before any column
//! is read.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use arrow_array::{Array, ArrayRef, RecordBatch};
use arrow_buffer::Buffer;
use arrow_ipc::writer::FileWriter;
use arrow_schema::{Schema, SchemaRef};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, Tag, UnboundKey};
use ring::hkdf::{HKDF_SHA256, Salt};
use ring::rand::{SecureRandom, SystemRandom};

use crate::error::{Error, Result};

const MAGIC: &[u8; 8] = b"QRPSEAL1";
const PART: usize = 65_536;
const TAG: usize = 16;
const SALT: usize = 16;
const INFO: &[u8] = b"qrp sealed segment 1";

/// The relations whose segments are sealed: the ones fetched from J-Quants with a paid plan's
/// data in them (user decision 2026-11-28: "J-Quants分だけ作る").
pub(crate) const SEALED_RELATIONS: [&str; 10] = [
    "daily_market",
    "daily_adjustment",
    "classification",
    "daily_valuation",
    "fins",
    "margin_interest",
    "short_ratio",
    "short_positions",
    "margin_alert",
    "index_bars",
];

/// A data root's key.
pub type Key = [u8; 32];

/// Where the keys of data roots are kept, outside the data roots.
pub trait KeyStore: Send + Sync {
    /// The key named `id`; `None` when the store holds none of that name.
    fn get(&self, id: &str) -> io::Result<Option<Key>>;
    /// Keeps `key` under `id`.
    fn put(&self, id: &str, key: &Key) -> io::Result<()>;
}

static STORE: RwLock<Option<Arc<dyn KeyStore>>> = RwLock::new(None);

/// Sets the key store of this process. Without one, segments are written plain and sealed
/// ones are refused with [`Error::KeyMissing`]. A key read from `store` is kept in this
/// process ([`Kept`]).
pub fn install(store: Arc<dyn KeyStore>) {
    let kept: Arc<dyn KeyStore> = Arc::new(Kept {
        store,
        keys: Mutex::new(BTreeMap::new()),
    });
    *STORE.write().expect("key store lock") = Some(kept);
}

/// One test at a time may have a key store of its own: the store is the process's, and a test
/// of another key store, or of none, that runs beside it (`cargo test` runs the tests of a
/// binary in threads) sees the first one's.
static SCOPE: Mutex<()> = Mutex::new(());

/// For tests (not a product call): holds the process's key store to one test, with the store
/// given (`None`: none, as a process that was set up without one), and gives back what was
/// there before, and no kept secret key, when it is dropped.
#[doc(hidden)]
pub fn scoped(store: Option<Arc<dyn KeyStore>>) -> Scope {
    let lock = SCOPE.lock().unwrap_or_else(|e| e.into_inner());
    let before = STORE.write().expect("key store lock").take();
    let scope = Scope {
        _lock: lock,
        before,
    };
    if let Some(store) = store {
        scope.install(store);
    }
    scope
}

/// What [`scoped`] holds.
#[doc(hidden)]
pub struct Scope {
    _lock: std::sync::MutexGuard<'static, ()>,
    before: Option<Arc<dyn KeyStore>>,
}

impl Scope {
    /// Sets the key store (as [`install`]) and drops the kept key of the secrets, which belongs
    /// to the store before.
    pub fn install(&self, store: Arc<dyn KeyStore>) {
        install(store);
        *SECRETS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        *STORE.write().expect("key store lock") = self.before.take();
        *SECRETS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// How many keys a process keeps once read (a Data Plane's and the secrets' of each data
/// root it works on: a few). Past it, all are read again.
const KEPT_KEYS: usize = 64;

/// A read of the key store that takes this long is written to the log.
const SLOW_READ: std::time::Duration = std::time::Duration::from_secs(1);

/// The keys this process has read from its key store, by name (docs/spec/data.md §4.14).
/// Every opened segment asks for its Data Plane's key, and a read of the system's store is
/// a child process on macOS (seconds, from a Service) and a system call on Windows. A key
/// of a name never changes (`put` does not replace one), so the first read is kept. A name
/// the store does not hold is asked for again each time: its key may be put later.
struct Kept {
    store: Arc<dyn KeyStore>,
    keys: Mutex<BTreeMap<String, Key>>,
}

impl KeyStore for Kept {
    fn get(&self, id: &str) -> io::Result<Option<Key>> {
        // Held over the read, so that readers of one key at once make one read of the store.
        let mut keys = self.keys.lock().expect("kept keys lock");
        if let Some(key) = keys.get(id) {
            return Ok(Some(*key));
        }
        let started = std::time::Instant::now();
        let key = self.store.get(id)?;
        if started.elapsed() >= SLOW_READ {
            eprintln!(
                "qrp: reading a key from the key store took {} ms",
                started.elapsed().as_millis()
            );
        }
        if let Some(key) = key {
            if keys.len() >= KEPT_KEYS {
                keys.clear();
            }
            keys.insert(id.to_owned(), key);
        }
        Ok(key)
    }

    fn put(&self, id: &str, key: &Key) -> io::Result<()> {
        self.store.put(id, key)?;
        let mut keys = self.keys.lock().expect("kept keys lock");
        if keys.len() >= KEPT_KEYS {
            keys.clear();
        }
        keys.insert(id.to_owned(), *key);
        Ok(())
    }
}

fn store() -> Option<Arc<dyn KeyStore>> {
    STORE.read().expect("key store lock").clone()
}

/// A key store of files, one per key, readable by the owner only: for the systems without a
/// key store of their own, and for tests.
pub struct FileKeys {
    dir: PathBuf,
}

impl FileKeys {
    pub fn new(dir: &Path) -> Self {
        FileKeys {
            dir: dir.to_owned(),
        }
    }
}

impl KeyStore for FileKeys {
    fn get(&self, id: &str) -> io::Result<Option<Key>> {
        match std::fs::read(self.dir.join(id)) {
            Ok(bytes) => Key::try_from(&bytes[..])
                .map(Some)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "key length")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn put(&self, id: &str, key: &Key) -> io::Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(&self.dir)?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(self.dir.join(id))?;
        file.write_all(key)?;
        file.sync_all()
    }
}

/// 16 random bytes as 32 hex letters: an id that says nothing of the machine it is made on.
pub fn random_id() -> io::Result<String> {
    let mut bytes = [0; 16];
    random(&mut bytes)?;
    Ok(hex(&bytes))
}

fn random(bytes: &mut [u8]) -> io::Result<()> {
    SystemRandom::new()
        .fill(bytes)
        .map_err(|_| io::Error::other("no random bytes"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const SECRET_MAGIC: &[u8; 8] = b"QDSECRT1";
const SECRET_INFO: &[u8] = b"qrp secret file 1";
/// The name, in the key store, of the key the secret files of this user on this machine are
/// wrapped with.
const SECRETS_KEY: &str = "secrets";

/// The secrets key once read from the key store: a store may cost a process per read.
static SECRETS: Mutex<Option<Key>> = Mutex::new(None);

/// The key the secret files are wrapped with; made when `make` and the store holds none.
/// `None` without a key store, and without `make` when the store holds none.
fn secrets_key(make: bool) -> io::Result<Option<Key>> {
    let Some(store) = store() else {
        return Ok(None);
    };
    let mut kept = SECRETS.lock().unwrap_or_else(|e| e.into_inner());
    if kept.is_none() {
        *kept = store.get(SECRETS_KEY)?;
    }
    if kept.is_none() && make {
        let mut key = [0u8; 32];
        random(&mut key)?;
        // Another process may have kept one in between: then that one is the key.
        *kept = match store.put(SECRETS_KEY, &key) {
            Ok(()) => Some(key),
            Err(error) => Some(store.get(SECRETS_KEY)?.ok_or(error)?),
        };
    }
    Ok(*kept)
}

fn secret_key(key: &Key, salt: &[u8]) -> LessSafeKey {
    let extracted = Salt::new(HKDF_SHA256, salt).extract(key);
    let info = [SECRET_INFO];
    let okm = extracted.expand(&info, &AES_256_GCM).expect("key length");
    LessSafeKey::new(UnboundKey::from(okm))
}

/// `plain` (a small secret: an API key, a token) wrapped with this machine's secrets key,
/// which the key store keeps outside the data root: `"QDSECRT1" | salt (16) | ciphertext |
/// tag (16)`, AES-256-GCM with a key of its own per file (HKDF-SHA256 of the secrets key
/// with the salt). `None` without a key store ([`install`]): the caller keeps it plain.
pub fn wrap_secret(plain: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let Some(key) = secrets_key(true)? else {
        return Ok(None);
    };
    let mut salt = [0u8; SALT];
    random(&mut salt)?;
    let mut sealed = plain.to_vec();
    secret_key(&key, &salt)
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key([0u8; 12]),
            Aad::from(SECRET_MAGIC),
            &mut sealed,
        )
        .map_err(|_| io::Error::other("secret not wrapped"))?;
    let mut bytes = Vec::with_capacity(MAGIC.len() + SALT + sealed.len());
    bytes.extend_from_slice(SECRET_MAGIC);
    bytes.extend_from_slice(&salt);
    bytes.extend_from_slice(&sealed);
    Ok(Some(bytes))
}

/// What the bytes of a secret file are.
#[derive(Debug, PartialEq, Eq)]
pub enum Secret {
    /// Not wrapped: the bytes are the secret (a file written before secrets were wrapped,
    /// or without a key store).
    Plain,
    /// Wrapped, and opened with this machine's key: the secret.
    Opened(Vec<u8>),
    /// Wrapped, and this user on this machine holds no key that opens it (a data root
    /// copied from another machine or user, or a key store that cannot be read).
    Locked,
}

/// Reads the bytes of a secret file ([`wrap_secret`]).
pub fn open_secret(bytes: &[u8]) -> Secret {
    let Some(rest) = bytes.strip_prefix(SECRET_MAGIC) else {
        return Secret::Plain;
    };
    let Some((salt, sealed)) = rest.split_at_checked(SALT) else {
        return Secret::Locked;
    };
    let Ok(Some(key)) = secrets_key(false) else {
        return Secret::Locked;
    };
    let mut sealed = sealed.to_vec();
    match secret_key(&key, salt).open_in_place(
        Nonce::assume_unique_for_key([0u8; 12]),
        Aad::from(SECRET_MAGIC),
        &mut sealed,
    ) {
        Ok(plain) => Secret::Opened(plain.to_vec()),
        Err(_) => Secret::Locked,
    }
}

/// Whether the Data Plane in `dir` writes its paid relations sealed: it names a key.
pub(crate) fn is_on(dir: &Path) -> bool {
    dir.join("key-id").exists()
}

/// The key of the Data Plane in `dir` (its `key-id` names it in the key store). `None` for a
/// plain Data Plane (one without a `key-id`: nothing is sealed until it is asked for,
/// [`crate::DataPlane::seal`]), and without a key store.
pub(crate) fn plane_key(dir: &Path) -> Result<Option<Key>> {
    let Some(store) = store() else {
        return Ok(None);
    };
    let id = match std::fs::read_to_string(dir.join("key-id")) {
        Ok(id) => id.trim().to_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Corrupt("key-id".to_owned()));
    }
    Ok(Some(store.get(&id)?.ok_or(Error::KeyMissing)?))
}

/// The key of the Data Plane in `dir`, made (and named in a new `key-id`) when it has none.
/// `None` without a key store.
pub(crate) fn plane_key_or_new(dir: &Path) -> Result<Option<Key>> {
    let Some(store) = store() else {
        return Ok(None);
    };
    if is_on(dir) {
        return plane_key(dir);
    }
    let mut name = [0u8; 16];
    random(&mut name)?;
    let id = hex(&name);
    let mut key = [0u8; 32];
    random(&mut key)?;
    store.put(&id, &key)?;
    std::fs::create_dir_all(dir)?;
    crate::store::write_atomically(&dir.join("key-id"), id.as_bytes())?;
    Ok(Some(key))
}

/// Makes the Data Plane in `dir` a plain one: it no longer names a key.
pub(crate) fn forget(dir: &Path) -> io::Result<()> {
    match std::fs::remove_file(dir.join("key-id")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn file_key(key: &Key, salt: &[u8]) -> LessSafeKey {
    let extracted = Salt::new(HKDF_SHA256, salt).extract(key);
    let info = [INFO];
    let okm = extracted.expand(&info, &AES_256_GCM).expect("key length");
    LessSafeKey::new(UnboundKey::from(okm))
}

fn nonce(column: u32, part: u64) -> Nonce {
    let mut bytes = [0u8; 12];
    bytes[..4].copy_from_slice(&column.to_le_bytes());
    bytes[4..].copy_from_slice(&part.to_le_bytes());
    Nonce::assume_unique_for_key(bytes)
}

fn aad(columns: u32, rows: u64, column: u32, length: u64, part: u64) -> Aad<[u8; 32]> {
    let mut bytes = [0u8; 32];
    bytes[..4].copy_from_slice(&columns.to_le_bytes());
    bytes[4..12].copy_from_slice(&rows.to_le_bytes());
    bytes[12..16].copy_from_slice(&column.to_le_bytes());
    bytes[16..24].copy_from_slice(&length.to_le_bytes());
    bytes[24..].copy_from_slice(&part.to_le_bytes());
    Aad::from(bytes)
}

/// The header without its tag: the magic, the salt, the shape and the columns' places.
fn header_len(columns: usize) -> usize {
    MAGIC.len() + SALT + 4 + 8 + columns * 16
}

/// The nonce of the header's tag: no column has this number.
fn header_nonce() -> Nonce {
    nonce(u32::MAX, 0)
}

/// The bytes of the sealed file of `batch`.
pub(crate) fn seal(batch: &RecordBatch, key: &Key) -> Result<Vec<u8>> {
    let schema = batch.schema();
    let (columns, rows) = (batch.num_columns() as u32, batch.num_rows() as u64);
    let mut salt = [0u8; SALT];
    random(&mut salt)?;
    let sealing = file_key(key, &salt);
    let mut out = Vec::with_capacity(header_len(batch.num_columns()));
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&columns.to_le_bytes());
    out.extend_from_slice(&rows.to_le_bytes());
    out.resize(header_len(batch.num_columns()) + TAG, 0);
    for (c, column) in batch.columns().iter().enumerate() {
        let one = Arc::new(Schema::new(vec![schema.field(c).clone()]));
        let mut writer = FileWriter::try_new(Vec::new(), &one)?;
        writer.write(&RecordBatch::try_new(one.clone(), vec![column.clone()])?)?;
        writer.finish()?;
        let mut plain = writer.into_inner()?;
        let (offset, length) = (out.len() as u64, plain.len() as u64);
        let entry = MAGIC.len() + SALT + 12 + c * 16;
        out[entry..entry + 8].copy_from_slice(&offset.to_le_bytes());
        out[entry + 8..entry + 16].copy_from_slice(&length.to_le_bytes());
        let mut tags = Vec::with_capacity(plain.len().div_ceil(PART) * TAG);
        for (p, part) in plain.chunks_mut(PART).enumerate() {
            let tag = sealing
                .seal_in_place_separate_tag(
                    nonce(c as u32, p as u64),
                    aad(columns, rows, c as u32, length, p as u64),
                    part,
                )
                .map_err(|_| Error::Corrupt("seal".to_owned()))?;
            tags.extend_from_slice(tag.as_ref());
        }
        out.extend_from_slice(&plain);
        out.extend_from_slice(&tags);
    }
    let (header, tag) = out.split_at_mut(header_len(batch.num_columns()));
    let sealed = sealing
        .seal_in_place_separate_tag(header_nonce(), Aad::from(&*header), &mut [])
        .map_err(|_| Error::Corrupt("seal".to_owned()))?;
    tag[..TAG].copy_from_slice(sealed.as_ref());
    Ok(out)
}

/// Whether the file begins as a sealed one.
pub(crate) fn is_sealed(file: &File) -> io::Result<bool> {
    let mut magic = [0u8; 8];
    Ok(read_exact_at(file, &mut magic, 0).is_ok() && &magic == MAGIC)
}

/// How often a file that cannot be opened for want of open files (the process's or the system's) is tried, and the wait between.
const OPEN_TRIES: u32 = 6;
const OPEN_WAIT: Duration = Duration::from_millis(20);

/// Whether the error is the process (or the system) being out of open files: other reads close theirs in a moment.
fn out_of_files(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(error.raw_os_error(), Some(23 | 24))
    }
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(4))
    }
}

/// Opens with a few tries (about 100 ms at most) while the error is "out of open files". Any other error, and the last one, is
/// returned: a column is never read from a file that was not opened.
fn open_again<T>(
    mut attempt: impl FnMut() -> io::Result<T>,
    sleep: &dyn Fn(Duration),
) -> io::Result<T> {
    let mut tried = 1;
    loop {
        match attempt() {
            Err(error) if out_of_files(&error) && tried < OPEN_TRIES => {
                tried += 1;
                sleep(OPEN_WAIT);
            }
            other => return other,
        }
    }
}

fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_exact_at(buffer, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buffer.len() {
            match file.seek_read(&mut buffer[done..], offset + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

// How many times this thread opened a sealed file for a read (tests count them).
#[cfg(test)]
thread_local! {
    static OPENED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

static DECRYPTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The bytes this process has decrypted from sealed files so far.
pub fn decrypted_bytes() -> u64 {
    DECRYPTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// How many bytes of the columns decrypted last a process keeps after their readers are done
/// (docs/spec/data.md §4.14): a Preview reads the same months several times over, and the next
/// request of a Service mostly reads the columns of the one before.
///
/// With [`REPEATED_BYTES`] and [`SPARE_BYTES`] it is what a sealed Data Plane adds to the peak
/// of a job over a plain one, 208MiB in all, so that a job whose plain peak is under 290MB
/// stays under the limit of 500MB (measured 2026-12-09 on 4,400 instruments x 1,250 sessions:
/// 96 + 192 + 32 took a grid of portfolios from 170MB to 466-484MB, 48 + 128 + 32 to 368MB for
/// about 7% of its time).
const RECENT_BYTES: usize = 48 << 20;

/// How many bytes of the columns a process decrypts again and again it keeps besides the
/// latest ones (docs/spec/data.md §4.14). A run over many variants reads the same relations
/// once per variant, hundreds of megabytes apart, so the latest columns never hold what the
/// next variant reads. The first columns found to be read a third time stay, and nothing
/// pushes them out: of readers that go round the same columns, that keeps the share that
/// fits, where dropping the oldest keeps none.
const REPEATED_BYTES: usize = 128 << 20;

/// A column is kept as a repeated one from this decryption of it on.
const REPEATED_FROM: u8 = 3;

/// The repeated columns are let go when none of them was read for this long.
const REPEATED_IDLE: Duration = Duration::from_secs(60);

/// How many columns' decryptions are counted before the counts start again.
const COUNTED_MOST: usize = 65_536;

type Name = (PathBuf, usize);

/// A column's being decrypted; the mark is taken off when it is dropped.
struct Flight(Name);

impl Drop for Flight {
    fn drop(&mut self) {
        SHARED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .inflight
            .remove(&self.0);
        FLIGHT.notify_all();
    }
}

/// The decrypted columns of this process: the ones some reader holds, by file and column,
/// the latest ones, kept up to [`RECENT_BYTES`], and the ones read again and again, kept
/// up to [`REPEATED_BYTES`] while they are being read.
struct Shared {
    held: BTreeMap<Name, Weak<dyn Array>>,
    recent: VecDeque<(ArrayRef, usize)>,
    recent_bytes: usize,
    /// How many times each column was decrypted since the counts last started.
    counted: BTreeMap<Name, u8>,
    repeated: BTreeMap<Name, ArrayRef>,
    repeated_bytes: usize,
    /// When a repeated column was last kept or read.
    repeated_at: Option<Instant>,
    /// Whether the thread that lets idle repeated columns go is running.
    watched: bool,
    /// The columns a thread is decrypting now: another that wants one waits for it ([`FLIGHT`]).
    inflight: BTreeSet<Name>,
}

/// Woken when a column has been decrypted (or its decryption failed).
static FLIGHT: Condvar = Condvar::new();

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    held: BTreeMap::new(),
    recent: VecDeque::new(),
    recent_bytes: 0,
    counted: BTreeMap::new(),
    repeated: BTreeMap::new(),
    repeated_bytes: 0,
    repeated_at: None,
    watched: false,
    inflight: BTreeSet::new(),
});

impl Shared {
    /// Lets the repeated columns go, and the counts with them.
    fn forget_repeated(&mut self) {
        self.repeated.clear();
        self.repeated_bytes = 0;
        self.repeated_at = None;
        self.counted.clear();
    }
}

/// Lets the repeated columns go once none was read for [`REPEATED_IDLE`], and ends: a
/// process that stops reading does not hold them until its next read.
fn watch_repeated() {
    loop {
        std::thread::sleep(REPEATED_IDLE / 4);
        let Ok(mut shared) = SHARED.lock() else {
            return;
        };
        if shared
            .repeated_at
            .is_none_or(|at| at.elapsed() >= REPEATED_IDLE)
        {
            shared.forget_repeated();
            shared.watched = false;
            return;
        }
    }
}

/// How many bytes of mappings whose columns are gone a process keeps for the next columns
/// it decrypts (docs/spec/data.md §4.14). A new mapping costs a page fault for every page
/// the ciphertext is read into, several times the decryption itself, and a pass over a
/// relation drops a column for every column it reads.
const SPARE_BYTES: usize = 32 << 20;

/// Mappings are made in multiples of this, so that columns of about one size share them.
const SPARE_STEP: usize = 64 << 10;

struct Spare {
    /// By length, shortest first.
    maps: Vec<memmap2::MmapMut>,
    bytes: usize,
}

static SPARE: Mutex<Spare> = Mutex::new(Spare {
    maps: Vec::new(),
    bytes: 0,
});

/// The memory one decrypted column lives in: a mapping of its own (not the heap), which goes
/// back to [`SPARE`] or to the system when the column is dropped.
struct Plain(Option<memmap2::MmapMut>);

impl Plain {
    /// At least `length` bytes: the shortest spare mapping that holds them, unless it is more
    /// than twice as long, or a new one. Whatever an earlier column left behind `length` is
    /// never read: the column's buffer ends there.
    fn of(length: usize) -> std::io::Result<Plain> {
        let wanted = length.max(1).next_multiple_of(SPARE_STEP);
        let spare = {
            let mut spare = SPARE.lock().expect("spare mappings lock");
            let at = spare.maps.partition_point(|map| map.len() < wanted);
            match spare.maps.get(at) {
                Some(map) if map.len() <= wanted * 2 => {
                    let map = spare.maps.remove(at);
                    spare.bytes -= map.len();
                    Some(map)
                }
                _ => None,
            }
        };
        match spare {
            Some(map) => Ok(Plain(Some(map))),
            None => memmap2::MmapMut::map_anon(wanted).map(|map| Plain(Some(map))),
        }
    }
}

impl std::ops::Deref for Plain {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.0.as_deref().expect("mapping")
    }
}

impl std::ops::DerefMut for Plain {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.0.as_deref_mut().expect("mapping")
    }
}

impl Drop for Plain {
    fn drop(&mut self) {
        let Some(map) = self.0.take() else { return };
        // A poisoned lock only means the mapping goes back to the system.
        let Ok(mut spare) = SPARE.lock() else { return };
        if spare.bytes + map.len() <= SPARE_BYTES {
            let at = spare.maps.partition_point(|kept| kept.len() < map.len());
            spare.bytes += map.len();
            spare.maps.insert(at, map);
        }
    }
}

/// An open sealed file: its columns are decrypted one by one, each when first read.
///
/// The file is not held open: it is opened for the read of a column and closed after it, so that a view of thousands of
/// sealed segments holds no file for them (a process may open a few hundred to a few thousand files at once, and a view held one
/// for every segment). What was opened first is remembered (its length and the tag of its header), and a file opened later that is
/// not the same is an error, never a column read from it. The view's `readers/<n>.lock` keeps the file on disk while the view is
/// open (garbage collection leaves the files of an open view), as it does for a [`crate::store::Window`], which maps them again later.
pub(crate) struct Sealed {
    path: PathBuf,
    /// The length of the file and the tag of its header when the view opened it.
    len: u64,
    header_tag: [u8; TAG],
    key: LessSafeKey,
    rows: usize,
    schema: SchemaRef,
    /// Offset and length of each column's ciphertext.
    places: Vec<(u64, u64)>,
    columns: Vec<OnceLock<ArrayRef>>,
    whole: OnceLock<RecordBatch>,
}

impl Sealed {
    pub(crate) fn open(path: &Path, file: File, schema: &SchemaRef, key: &Key) -> Result<Sealed> {
        let corrupt = |what: &str| Error::Corrupt(format!("{}: {what}", path.display()));
        let count = schema.fields().len();
        let mut header = vec![0u8; header_len(count) + TAG];
        read_exact_at(&file, &mut header, 0).map_err(|_| corrupt("sealed header"))?;
        let tag_bytes = header[header_len(count)..].to_vec();
        let tag = Tag::try_from(&tag_bytes[..]).expect("tag length");
        header.truncate(header_len(count));
        let u32_at = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("4"));
        let u64_at = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().expect("8"));
        let fixed = MAGIC.len() + SALT;
        if &header[..MAGIC.len()] != MAGIC || u32_at(fixed) as usize != count {
            return Err(corrupt("schema mismatch"));
        }
        let rows = u64_at(fixed + 4) as usize;
        let places = (0..count)
            .map(|c| (u64_at(fixed + 12 + c * 16), u64_at(fixed + 20 + c * 16)))
            .collect();
        let key = file_key(key, &header[MAGIC.len()..fixed]);
        let header_tag: [u8; TAG] = <[u8; TAG]>::try_from(tag_bytes).expect("tag length");
        key.open_in_place_separate_tag(header_nonce(), Aad::from(&header[..]), tag, &mut [], 0..)
            .map_err(|_| Error::KeyMismatch)?;
        let len = file.metadata()?.len();
        Ok(Sealed {
            path: path.to_owned(),
            key,
            len,
            header_tag,
            rows,
            schema: schema.clone(),
            places,
            columns: (0..count).map(|_| OnceLock::new()).collect(),
            whole: OnceLock::new(),
        })
    }

    pub(crate) fn num_rows(&self) -> usize {
        self.rows
    }

    /// Column `c`, decrypted when first read. A file that does not open with the key (another
    /// machine's, or changed) is a corrupt Data Plane: the view was opened with it, so this
    /// panics as a mapped file's lost pages would.
    pub(crate) fn column(&self, c: usize) -> &ArrayRef {
        self.column_via(c, &mut None)
    }

    /// The columns `cs` read together: the file is opened once for those not read yet (and closed when they are). Each is the same
    /// as [`Sealed::column`] would return.
    pub(crate) fn together(&self, cs: &[usize]) {
        let mut file = None;
        for &c in cs {
            self.column_via(c, &mut file);
        }
    }

    /// As [`Sealed::column`], with the file opened for it kept in `file` for the next column of the same read (the file is opened
    /// once for the columns a read takes together, and closed when the read is over).
    fn column_via(&self, c: usize, file: &mut Option<File>) -> &ArrayRef {
        self.columns[c].get_or_init(|| {
            // A column this process still holds is shared, not decrypted again (published
            // files are never rewritten, so the path names the bytes). The lock is not held
            // while a column is decrypted, but the column is marked as being decrypted: a
            // thread that wants it meanwhile (the sets of a sweep that run at once read the
            // same block together) waits for it and shares it, where two decryptions of it
            // would be the same bytes twice.
            let name = (self.path.clone(), c);
            {
                let mut shared = SHARED.lock().expect("shared columns lock");
                loop {
                    if shared.repeated.contains_key(&name) {
                        shared.repeated_at = Some(Instant::now());
                    }
                    if let Some(column) = shared.held.get(&name).and_then(Weak::upgrade) {
                        return column;
                    }
                    if !shared.inflight.contains(&name) {
                        shared.inflight.insert(name.clone());
                        break;
                    }
                    shared = FLIGHT
                        .wait(shared)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
            // The mark is taken off, and the waiting threads woken, when this ends (also by a panic).
            let _flight = Flight(name.clone());
            let column = self
                .read_via(c, file)
                .unwrap_or_else(|error| panic!("{}: column {c}: {error}", self.path.display()));
            let bytes = self.places[c].1 as usize;
            let mut shared = SHARED.lock().expect("shared columns lock");
            if shared.held.len() >= 4_096 {
                shared.held.retain(|_, held| held.strong_count() > 0);
            }
            shared.held.insert(name.clone(), Arc::downgrade(&column));
            if shared.counted.len() >= COUNTED_MOST && !shared.counted.contains_key(&name) {
                shared.counted.clear();
            }
            let times = shared.counted.entry(name.clone()).or_insert(0);
            *times = times.saturating_add(1);
            if *times >= REPEATED_FROM && shared.repeated_bytes + bytes <= REPEATED_BYTES {
                // A column read again and again stays while such columns are being read.
                shared.repeated.insert(name, column.clone());
                shared.repeated_bytes += bytes;
                shared.repeated_at = Some(Instant::now());
                if !shared.watched {
                    // Without the thread the columns stay until the process ends.
                    shared.watched = std::thread::Builder::new()
                        .name("sealed-repeated".to_owned())
                        .spawn(watch_repeated)
                        .is_ok();
                }
                return column;
            }
            // The latest columns stay decrypted for the next reader of them.
            shared.recent.push_back((column.clone(), bytes));
            shared.recent_bytes += bytes;
            while shared.recent_bytes > RECENT_BYTES {
                let Some((_, dropped)) = shared.recent.pop_front() else {
                    break;
                };
                shared.recent_bytes -= dropped;
            }
            column
        })
    }

    /// Every column, as a record batch.
    pub(crate) fn batch(&self) -> &RecordBatch {
        self.whole.get_or_init(|| {
            // One opening of the file for all the columns.
            let mut file = None;
            let columns = (0..self.places.len())
                .map(|c| self.column_via(c, &mut file).clone())
                .collect();
            RecordBatch::try_new(self.schema.clone(), columns).expect("columns of the schema")
        })
    }

    /// The file, opened for a read: the one the view opened (the same length and the same header tag), or an error (it could not be
    /// opened, or it is another file). A process out of open files is waited for a moment ([`open_again`]).
    fn opened(&self) -> Result<File> {
        #[cfg(test)]
        OPENED.with(|n| n.set(n.get() + 1));
        let corrupt = |what: String| Error::Corrupt(format!("{}: {what}", self.path.display()));
        let file = open_again(|| File::open(&self.path), &std::thread::sleep)
            .map_err(|error| corrupt(format!("sealed file cannot be opened again: {error}")))?;
        let length = file
            .metadata()
            .map_err(|error| corrupt(format!("sealed file cannot be looked at: {error}")))?
            .len();
        let mut tag = [0u8; TAG];
        let at = header_len(self.places.len()) as u64;
        read_exact_at(&file, &mut tag, at)
            .map_err(|error| corrupt(format!("sealed header cannot be read again: {error}")))?;
        if length != self.len || tag != self.header_tag {
            return Err(corrupt(
                "the sealed file is not the one the view opened".to_owned(),
            ));
        }
        Ok(file)
    }

    #[cfg(test)]
    fn read(&self, c: usize) -> Result<ArrayRef> {
        self.read_via(c, &mut None)
    }

    fn read_via(&self, c: usize, file: &mut Option<File>) -> Result<ArrayRef> {
        let corrupt = |what: &str| Error::Corrupt(format!("{}: {what}", self.path.display()));
        let (offset, length) = self.places[c];
        let parts = (length as usize).div_ceil(PART);
        // The column's bytes go to a mapping of their own (not the heap), and the column's
        // arrays point into it, as a plain file's point into the file's mapping.
        let mut plain = Plain::of(length as usize)?;
        let mut tags = vec![0u8; parts * TAG];
        if file.is_none() {
            *file = Some(self.opened()?);
        }
        let file = file.as_ref().expect("opened above");
        read_exact_at(file, &mut plain[..length as usize], offset)
            .and_then(|()| read_exact_at(file, &mut tags, offset + length))
            .map_err(|_| corrupt("sealed column"))?;
        let (columns, rows) = (self.places.len() as u32, self.rows as u64);
        for (p, part) in plain[..length as usize].chunks_mut(PART).enumerate() {
            let tag = Tag::try_from(&tags[p * TAG..(p + 1) * TAG]).expect("tag length");
            self.key
                .open_in_place_separate_tag(
                    nonce(c as u32, p as u64),
                    aad(columns, rows, c as u32, length, p as u64),
                    tag,
                    part,
                    0..,
                )
                .map_err(|_| Error::KeyMismatch)?;
        }
        DECRYPTED.fetch_add(length, std::sync::atomic::Ordering::Relaxed);
        let plain = Arc::new(plain);
        let ptr = NonNull::new(plain.as_ptr().cast_mut()).ok_or_else(|| corrupt("null mapping"))?;
        // SAFETY: `ptr` points to `length` readable bytes owned by `plain`, which the buffer
        // keeps alive and nothing writes to again.
        let buffer = unsafe { Buffer::from_custom_allocation(ptr, length as usize, plain) };
        let one = Arc::new(Schema::new(vec![self.schema.field(c).clone()]));
        let batch = crate::store::decode(&self.path, None, &buffer, &one)?;
        if batch.num_rows() != self.rows {
            return Err(corrupt("row count"));
        }
        Ok(batch.column(0).clone())
    }
}

#[cfg(test)]
mod tests {
    use arrow_array::cast::AsArray;
    use arrow_array::types::Float64Type;
    use arrow_array::{Float64Array, UInt32Array};
    use arrow_schema::{DataType, Field};

    use super::*;

    fn batch(rows: usize) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("instrument", DataType::UInt32, false),
            Field::new("close", DataType::Float64, true),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(UInt32Array::from_iter_values(0..rows as u32)),
                Arc::new(Float64Array::from_iter(
                    (0..rows).map(|i| (i % 7 != 0).then_some(i as f64 * 0.5)),
                )),
            ],
        )
        .unwrap()
    }

    #[test]
    fn a_secret_is_wrapped_with_the_stores_key_and_opens_with_it_only() {
        let scope = scoped(None);
        // Without a key store a secret is not wrapped, and plain bytes are read as plain.
        assert_eq!(wrap_secret(b"sk-plain").unwrap(), None);
        assert_eq!(open_secret(b"sk-plain\n"), Secret::Plain);
        let dir = tempfile::tempdir().unwrap();
        scope.install(Arc::new(FileKeys::new(&dir.path().join("keys"))));
        let wrapped = wrap_secret(b"sk-secret\n").unwrap().unwrap();
        assert!(wrapped.starts_with(b"QDSECRT1"));
        assert!(!wrapped.windows(9).any(|w| w == b"sk-secret"));
        assert_eq!(
            open_secret(&wrapped),
            Secret::Opened(b"sk-secret\n".to_vec())
        );
        // Each wrapping has a salt of its own.
        assert_ne!(wrap_secret(b"sk-secret\n").unwrap().unwrap(), wrapped);
        // A changed byte, a cut file, and another machine's key do not open it.
        let mut changed = wrapped.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(open_secret(&changed), Secret::Locked);
        assert_eq!(open_secret(&wrapped[..12]), Secret::Locked);
        scope.install(Arc::new(FileKeys::new(&dir.path().join("other"))));
        assert_eq!(open_secret(&wrapped), Secret::Locked);
        // Opening makes no key: the other store still holds none.
        assert!(!dir.path().join("other").join(SECRETS_KEY).exists());
    }

    #[test]
    fn a_sealed_file_gives_its_columns_back_with_the_key_only() {
        let dir = tempfile::tempdir().unwrap();
        // More than one 64KB part per column.
        let batch = batch(40_000);
        let key = [3u8; 32];
        let bytes = seal(&batch, &key).unwrap();
        let path = dir.path().join("a.arrow");
        std::fs::write(&path, &bytes).unwrap();
        assert!(is_sealed(&File::open(&path).unwrap()).unwrap());
        // No value of the batch is readable in the file.
        let close = batch.column(1).as_primitive::<Float64Type>().values();
        let needle = close[12_345].to_le_bytes();
        assert!(!bytes.windows(8).any(|w| w == needle));

        let sealed =
            Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key).unwrap();
        assert_eq!(sealed.num_rows(), 40_000);
        assert_eq!(sealed.column(1), batch.column(1));
        assert_eq!(sealed.batch(), &batch);

        // Another key, and a changed byte: refused.
        assert!(matches!(
            Sealed::open(
                &path,
                File::open(&path).unwrap(),
                &batch.schema(),
                &[4u8; 32]
            ),
            Err(Error::KeyMismatch)
        ));
        let mut changed = bytes.clone();
        let last = changed.len() - 20;
        changed[last] ^= 1;
        std::fs::write(&path, &changed).unwrap();
        let sealed =
            Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key).unwrap();
        assert!(sealed.read(0).is_ok(), "the first column is unchanged");
        assert!(matches!(sealed.read(1), Err(Error::KeyMismatch)));
        // A changed header (a column's place): refused when opened.
        let mut changed = bytes.clone();
        changed[MAGIC.len() + SALT + 12] ^= 1;
        std::fs::write(&path, &changed).unwrap();
        assert!(matches!(
            Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key),
            Err(Error::KeyMismatch)
        ));
    }

    /// How many of this process's open files are this file (other tests open files of their own meanwhile).
    #[cfg(target_os = "linux")]
    fn open_files_of(path: &std::path::Path) -> usize {
        let path = path.canonicalize().unwrap();
        std::fs::read_dir("/proc/self/fd").map_or(0, |entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| std::fs::read_link(entry.path()).is_ok_and(|to| to == path))
                .count()
        })
    }

    /// A sealed file holds no file open: opened, it adds none; a column read opens it and closes it again.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sealed_file_holds_no_file_open() {
        let dir = tempfile::tempdir().unwrap();
        let batch = batch(2_000);
        let key = [5u8; 32];
        let path = dir.path().join("held.arrow");
        std::fs::write(&path, seal(&batch, &key).unwrap()).unwrap();
        let sealed =
            Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key).unwrap();
        assert_eq!(open_files_of(&path), 0, "nothing is held after the open");
        assert_eq!(sealed.column(1), batch.column(1));
        assert_eq!(
            open_files_of(&path),
            0,
            "nothing is held after a column is read"
        );
        assert_eq!(sealed.batch(), &batch);
        assert_eq!(open_files_of(&path), 0, "nor after the whole batch");
    }

    /// The columns a read takes together share one opening of the file: `batch` opens it once for all of them, a column read by
    /// itself opens it once, and a column already read opens nothing.
    #[test]
    fn the_columns_of_one_batch_are_read_through_one_opening() {
        let dir = tempfile::tempdir().unwrap();
        let batch = batch(2_500);
        let key = [8u8; 32];
        let make = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, seal(&batch, &key).unwrap()).unwrap();
            Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key).unwrap()
        };
        let opened = || OPENED.with(std::cell::Cell::get);
        let whole = make("whole.arrow");
        let before = opened();
        assert_eq!(whole.batch(), &batch);
        assert_eq!(opened() - before, 1, "two columns, one opening");
        assert_eq!(whole.batch(), &batch);
        assert_eq!(whole.column(0), batch.column(0));
        assert_eq!(opened() - before, 1, "what is read is not opened again");
        let alone = make("alone.arrow");
        let before = opened();
        assert_eq!(alone.column(1), batch.column(1));
        assert_eq!(opened() - before, 1);
        let together = make("together.arrow");
        let before = opened();
        together.together(&[0, 1]);
        assert_eq!(
            opened() - before,
            1,
            "two columns read together, one opening"
        );
        assert_eq!(together.column(0), batch.column(0));
        assert_eq!(together.column(1), batch.column(1));
        together.together(&[0, 1]);
        assert_eq!(opened() - before, 1, "what is read is not opened again");
        // The column read by itself first: the rest of the batch opens it once more.
        assert_eq!(alone.batch(), &batch);
        assert_eq!(opened() - before, 2);
    }

    /// What cannot be opened again is an error, never a column made of nothing: the file is gone, or it is not the one that was
    /// opened (another file in its place, the same file cut short).
    #[test]
    fn a_file_that_cannot_be_opened_again_or_is_another_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let batch = batch(3_000);
        let key = [6u8; 32];
        let bytes = seal(&batch, &key).unwrap();
        let open = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, &bytes).unwrap();
            let sealed =
                Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key).unwrap();
            (path, sealed)
        };
        // Gone.
        let (path, sealed) = open("gone.arrow");
        std::fs::remove_file(&path).unwrap();
        let error = sealed.read(1).expect_err("an error");
        assert!(
            matches!(&error, Error::Corrupt(why) if why.contains("cannot be opened again")),
            "{error}"
        );
        let panicked =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sealed.column(1).len()));
        assert!(panicked.is_err(), "no column of nothing is returned");
        // Another sealed file of the same shape (another salt) in its place: noticed by the header's tag, the length being the same.
        let (path, sealed) = open("replaced.arrow");
        let other = seal(&batch, &key).unwrap();
        assert_eq!(other.len(), bytes.len());
        assert_ne!(other, bytes);
        std::fs::write(&path, &other).unwrap();
        let error = sealed.read(1).expect_err("an error");
        assert!(
            matches!(&error, Error::Corrupt(why) if why.contains("not the one the view opened")),
            "{error}"
        );
        // Cut short.
        let (path, sealed) = open("cut.arrow");
        std::fs::write(&path, &bytes[..bytes.len() - 40]).unwrap();
        assert!(matches!(sealed.read(1), Err(Error::Corrupt(_))));
        // Unchanged: read as before.
        let (_, sealed) = open("same.arrow");
        assert_eq!(&sealed.read(1).unwrap(), batch.column(1));
    }

    /// A process out of open files is waited for a little, and nothing else is tried again.
    #[test]
    fn running_out_of_open_files_is_waited_for_and_nothing_else_is() {
        let slept = std::cell::Cell::new(0u32);
        let sleep = |_: Duration| slept.set(slept.get() + 1);
        let out = || io::Error::from_raw_os_error(if cfg!(windows) { 4 } else { 24 });
        let mut left = 2;
        let done = open_again(
            || {
                if left > 0 {
                    left -= 1;
                    Err(out())
                } else {
                    Ok(1)
                }
            },
            &sleep,
        );
        assert_eq!(done.unwrap(), 1);
        assert_eq!(slept.get(), 2);
        slept.set(0);
        let tries = std::cell::Cell::new(0u32);
        let failed: io::Result<()> = open_again(
            || {
                tries.set(tries.get() + 1);
                Err(out())
            },
            &sleep,
        );
        assert!(failed.is_err());
        assert_eq!(tries.get(), OPEN_TRIES);
        assert!(OPEN_WAIT * (OPEN_TRIES - 1) <= Duration::from_millis(150));
        slept.set(0);
        let other: io::Result<()> =
            open_again(|| Err(io::Error::from(io::ErrorKind::NotFound)), &sleep);
        assert!(other.is_err());
        assert_eq!(slept.get(), 0);
    }

    /// Drops the latest columns, as reading many other columns does.
    fn the_latest_columns_are_pushed_out() {
        let mut shared = SHARED.lock().unwrap();
        shared.recent.clear();
        shared.recent_bytes = 0;
    }

    #[test]
    fn a_column_read_again_and_again_stays_until_it_is_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let batch = batch(40_000);
        let key = [5u8; 32];
        let path = dir.path().join("again.arrow");
        std::fs::write(&path, seal(&batch, &key).unwrap()).unwrap();
        let open =
            || Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key).unwrap();
        let name = (path.clone(), 1);
        let kept = || SHARED.lock().unwrap().repeated.get(&name).cloned();

        // The first two decryptions are not kept past the latest columns.
        for _ in 1..REPEATED_FROM {
            assert_eq!(open().column(1), batch.column(1));
            the_latest_columns_are_pushed_out();
            assert!(kept().is_none());
            assert!(SHARED.lock().unwrap().held[&name].upgrade().is_none());
        }
        // The third is, and the next reader gets that column, not one decrypted anew.
        assert_eq!(open().column(1), batch.column(1));
        the_latest_columns_are_pushed_out();
        let column = kept().expect("kept as a repeated column");
        assert!(Arc::ptr_eq(open().column(1), &column));
        assert!(SHARED.lock().unwrap().repeated_bytes <= REPEATED_BYTES);

        // Let go, it is decrypted again when read.
        drop(column);
        SHARED.lock().unwrap().forget_repeated();
        assert!(SHARED.lock().unwrap().held[&name].upgrade().is_none());
        assert_eq!(open().column(1), batch.column(1));
    }

    /// Threads that want one column at the same moment (the sets of a sweep that run at once) decrypt it once
    /// and share it, each having opened the file for itself.
    #[test]
    fn threads_that_read_one_column_at_once_decrypt_it_once() {
        let dir = tempfile::tempdir().unwrap();
        let batch = batch(400_000);
        let key = [8u8; 32];
        let path = dir.path().join("together.arrow");
        std::fs::write(&path, seal(&batch, &key).unwrap()).unwrap();
        let name = (path.clone(), 1);
        let ready = std::sync::Barrier::new(8);
        let columns: Vec<ArrayRef> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        let sealed =
                            Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key)
                                .unwrap();
                        ready.wait();
                        sealed.column(1).clone()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(columns.iter().all(|c| Arc::ptr_eq(c, &columns[0])));
        assert_eq!(columns[0].as_ref(), batch.column(1).as_ref());
        assert_eq!(SHARED.lock().unwrap().counted[&name], 1, "decrypted once");
        assert!(!SHARED.lock().unwrap().inflight.contains(&name));
    }

    /// A decryption that fails (the file changed after it was opened) lets the threads that wait for it go on:
    /// each tries for itself and fails for itself, and none waits for ever.
    #[test]
    fn threads_that_wait_for_a_failed_decryption_are_not_left_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let batch = batch(400_000);
        let key = [9u8; 32];
        let path = dir.path().join("failing.arrow");
        std::fs::write(&path, seal(&batch, &key).unwrap()).unwrap();
        let name = (path.clone(), 1);
        let opened: Vec<Sealed> = (0..6)
            .map(|_| {
                Sealed::open(&path, File::open(&path).unwrap(), &batch.schema(), &key).unwrap()
            })
            .collect();
        let at = opened[0].places[1].0 as usize + 100;
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[at] ^= 0xff;
        std::fs::write(&path, &bytes).unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        let ready = std::sync::Arc::new(std::sync::Barrier::new(opened.len()));
        for sealed in opened {
            let (done, ready) = (done.clone(), ready.clone());
            std::thread::spawn(move || {
                ready.wait();
                let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    sealed.column(1);
                }))
                .is_err();
                done.send(failed).unwrap();
            });
        }
        for _ in 0..6 {
            let failed = finished
                .recv_timeout(Duration::from_secs(30))
                .expect("a thread was left waiting");
            assert!(failed);
        }
        assert!(!SHARED.lock().unwrap().inflight.contains(&name));
    }

    #[test]
    fn a_column_decrypted_into_a_spare_mapping_has_its_own_values() {
        let dir = tempfile::tempdir().unwrap();
        let key = [6u8; 32];
        let first = batch(40_000);
        let schema = first.schema();
        // The same sizes as `first`, other values, and a shorter one.
        let other = |rows: usize| {
            RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(UInt32Array::from_iter_values((0..rows as u32).rev())),
                    Arc::new(Float64Array::from_iter(
                        (0..rows).map(|i| (i % 5 != 0).then_some(i as f64 * -1.5)),
                    )),
                ],
            )
            .unwrap()
        };
        for (file, batch) in [
            ("first.arrow", first.clone()),
            ("second.arrow", other(40_000)),
            ("short.arrow", other(30_000)),
        ] {
            let path = dir.path().join(file);
            std::fs::write(&path, seal(&batch, &key).unwrap()).unwrap();
            let sealed = Sealed::open(&path, File::open(&path).unwrap(), &schema, &key).unwrap();
            assert_eq!(sealed.batch(), &batch);
            drop(sealed);
            // Its mappings go back to the spare ones, within the bound.
            the_latest_columns_are_pushed_out();
            let spare = SPARE.lock().unwrap();
            assert!(spare.bytes > 0 && spare.bytes <= SPARE_BYTES);
            assert_eq!(
                spare.bytes,
                spare.maps.iter().map(|map| map.len()).sum::<usize>()
            );
        }
    }

    #[test]
    fn a_key_is_read_from_the_store_once_and_a_missing_one_each_time() {
        struct Counting(FileKeys, std::sync::atomic::AtomicUsize);
        impl KeyStore for Counting {
            fn get(&self, id: &str) -> io::Result<Option<Key>> {
                self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.0.get(id)
            }
            fn put(&self, id: &str, key: &Key) -> io::Result<()> {
                self.0.put(id, key)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let counting = Arc::new(Counting(
            FileKeys::new(dir.path()),
            std::sync::atomic::AtomicUsize::new(0),
        ));
        let reads = || counting.1.load(std::sync::atomic::Ordering::Relaxed);
        let kept = Kept {
            store: counting.clone(),
            keys: Mutex::new(BTreeMap::new()),
        };
        // A name the store does not hold is asked for each time, and found once it is put
        // (by another process: straight into the store).
        assert_eq!(kept.get("aa").unwrap(), None);
        assert_eq!(kept.get("aa").unwrap(), None);
        assert_eq!(reads(), 2);
        counting.0.put("aa", &[1; 32]).unwrap();
        assert_eq!(kept.get("aa").unwrap(), Some([1; 32]));
        assert_eq!(kept.get("aa").unwrap(), Some([1; 32]));
        assert_eq!(reads(), 3);
        // A key put through this process is not read back from the store.
        kept.put("bb", &[2; 32]).unwrap();
        assert_eq!(kept.get("bb").unwrap(), Some([2; 32]));
        assert_eq!(reads(), 3);
        assert_eq!(counting.0.get("bb").unwrap(), Some([2; 32]));
        // No more than the bound is kept.
        for n in 0..KEPT_KEYS {
            kept.put(&format!("c{n}"), &[3; 32]).unwrap();
        }
        assert!(kept.keys.lock().unwrap().len() <= KEPT_KEYS);
    }

    #[test]
    fn two_seals_of_one_batch_differ() {
        let batch = batch(100);
        let key = [9u8; 32];
        assert_ne!(seal(&batch, &key).unwrap(), seal(&batch, &key).unwrap());
    }

    #[test]
    fn the_file_key_store_keeps_a_key_for_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let keys = FileKeys::new(&dir.path().join("keys"));
        assert_eq!(keys.get("ab").unwrap(), None);
        keys.put("ab", &[5u8; 32]).unwrap();
        assert_eq!(keys.get("ab").unwrap(), Some([5u8; 32]));
        // A key is never replaced.
        assert!(keys.put("ab", &[6u8; 32]).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("keys/ab"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
