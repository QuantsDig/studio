//! Per-phase timing for the batch performance bench (docs/spec/verification.md §3.5).
//! Off unless the environment variable `QRP_PROFILE` is set; then every finished phase is
//! written to stderr as one structured line:
//! `QRP_PROFILE phase=<name> ms=<milliseconds> calls=<count>`.

use std::fmt::Display;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Whether `QRP_PROFILE` is set (read once per process).
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("QRP_PROFILE").is_some())
}

/// The start of a phase, or `None` when profiling is off.
pub fn start() -> Option<Instant> {
    enabled().then(Instant::now)
}

/// Writes the phase begun at `started` (nothing when profiling is off). `name` is only
/// formatted when written, so `format_args!` costs nothing when profiling is off.
pub fn phase(name: impl Display, started: Option<Instant>) {
    if let Some(started) = started {
        emit(name, started.elapsed(), 1);
    }
}

/// The bytes [`copy_rate`] copies each time.
const COPY_BYTES: usize = 64 << 20;

/// What this machine copies from memory to memory on one thread, in bytes per second: the
/// best of three copies of [`COPY_BYTES`] (larger than the caches), measured once per
/// process and, when profiling is on, written as `mem.copy` (`ms` of the best copy, `calls` = the bytes). The two
/// buffers are freed before it returns. It is the yardstick of [`floor`]: no evaluation
/// that reads its input once and writes as much is faster than this.
pub fn copy_rate() -> f64 {
    static RATE: OnceLock<f64> = OnceLock::new();
    *RATE.get_or_init(|| {
        let from = vec![1u8; COPY_BYTES];
        let mut to = vec![0u8; COPY_BYTES];
        let best = (0..3)
            .map(|_| {
                let started = Instant::now();
                to.copy_from_slice(&from);
                std::hint::black_box(&mut to);
                started.elapsed()
            })
            .min()
            .unwrap_or(Duration::MAX);
        if enabled() {
            emit("mem.copy", best, COPY_BYTES as u64);
        }
        COPY_BYTES as f64 / best.as_secs_f64().max(1e-9)
    })
}

/// Writes the floor of a phase that needs `bytes` of input (nothing when profiling is
/// off): `ms` = the time [`copy_rate`] takes for as many bytes, `calls` = the bytes. The
/// phase's measured time over this `ms` is how many times the memory's speed it took.
pub fn floor(name: impl Display, bytes: u64) {
    if enabled() {
        emit(
            name,
            Duration::from_secs_f64(bytes as f64 / copy_rate()),
            bytes,
        );
    }
}

/// Writes a phase measured by the caller: `elapsed` in total over `calls` calls.
pub fn emit(name: impl Display, elapsed: Duration, calls: u64) {
    eprintln!(
        "QRP_PROFILE phase={name} ms={:.3} calls={calls}",
        elapsed.as_secs_f64() * 1e3
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_rate_is_measured_once() {
        let rate = copy_rate();
        assert!(rate > 0.0 && rate.is_finite());
        assert_eq!(copy_rate().to_bits(), rate.to_bits());
    }
}
