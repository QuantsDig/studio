//! For tests: what each decision read of a held position, bit for bit.
//!
//! The paths of one Strategy (the engine's, the direct path of `instruments`, the exit_return
//! follow) hand their Exit the same [`PositionContext`], and must hand it the same bits: a
//! comparison that two numbers are the same number is decided by the last bit. A test turns
//! the probe on ([`start`]), runs a path, and takes what the decisions of every thread of the
//! process read ([`finish`]): the engine decides on scoped threads, so the log is the
//! process's. So no other test of the binary may run while it is on: a test that uses it holds a
//! lock that every test of its binary holds (`ONE_AT_A_TIME` in `qrp-qql/tests/position_values.rs`,
//! which a test of that file checks), or is the only test of its binary.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use qrp_engine::PositionContext;

/// What a decision read of one held position: the bits of every value.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Seen {
    pub bars_held: u64,
    /// `entry_price`, `first_entry_price`, `high_since_entry`, `low_since_entry`,
    /// `close_high_since_entry`.
    pub prices: [u64; 5],
    pub lots: u64,
    pub entered_lots: u64,
    pub stage: u8,
    /// The snapshot cells: the bits of the value, and the code of why it is unknown.
    pub snapshot: Vec<(u64, u8)>,
}

static ON: AtomicBool = AtomicBool::new(false);
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

/// Starts recording the decisions (what was recorded before is dropped).
pub fn start() {
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).clear();
    ON.store(true, Ordering::SeqCst);
}

/// Stops recording, and gives what the decisions read (every one).
pub fn finish() -> Vec<Seen> {
    ON.store(false, Ordering::SeqCst);
    std::mem::take(&mut *SEEN.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A decision reads `position`.
#[inline]
pub(crate) fn see(position: &PositionContext<'_>) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    let seen = Seen {
        bars_held: position.bars_held,
        prices: [
            position.entry_price.to_bits(),
            position.first_entry_price.to_bits(),
            position.high_since_entry.to_bits(),
            position.low_since_entry.to_bits(),
            position.close_high_since_entry.to_bits(),
        ],
        lots: position.lots,
        entered_lots: position.entered_lots,
        stage: position.stage,
        snapshot: position
            .snapshot
            .iter()
            .map(|c| (c.value.to_bits(), c.unknown))
            .collect(),
    };
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).push(seen);
}
