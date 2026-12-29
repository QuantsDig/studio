#!/bin/sh
# The memory checks (docs/spec/verification.md §1.1): the tests run again on the nightly
# toolchain with the checks a release build leaves out. Not part of scripts/check.sh and not
# a merge gate: they need nightly, build the standard library and take minutes, so they run
# at night or by hand.
#
#   scripts/check-memory.sh            # careful, then asan, then miri
#   scripts/check-memory.sh careful    # cargo-careful: the standard library's debug assertions and the
#                                      # extra checks of unsafe preconditions, every test
#   scripts/check-memory.sh asan       # AddressSanitizer, the tests of the crates that hold unsafe code
#   scripts/check-memory.sh miri       # Miri, the tests named `miri_…` (the unsafe code it can run:
#                                      # no file mapping and no OS call) and the engine's tests
#
# Once: rustup toolchain install nightly --component miri --component rust-src
#       cargo +nightly install cargo-careful
# They build into target/memory (CARGO_TARGET_DIR is not read), apart from the usual build.
# QRP_MEMORY_JOBS=<n> runs at most n tests at a time (default: nextest's, one per CPU). On a
# machine that runs this at a low priority beside other work, a test that starts a process
# and waits seconds for it can time out for the load alone: give a smaller number there.
set -eu

what=${1:-all}
case $what in
    all | careful | asan | miri) ;;
    *)
        echo "usage: scripts/check-memory.sh [careful|asan|miri]" >&2
        exit 2
        ;;
esac
root=$(git rev-parse --show-toplevel)
cd "$root"
export CARGO_TARGET_DIR="${QRP_MEMORY_TARGET_DIR:-$root/target/memory}"
export CARGO_INCREMENTAL=0
# The tests that check the derived store's free-disk floor set it themselves (check.sh).
export QRP_DERIVED_MIN_FREE_GB=0
# The crates that hold unsafe code (the others forbid it).
unsafe_crates="-p qrp-data -p qrp-strategy -p qrp-provider -p qrp-cli"

jobs=${QRP_MEMORY_JOBS:+-j $QRP_MEMORY_JOBS}

step() {
    echo "check-memory: $*" >&2
    "$@"
}

if [ "$what" = all ] || [ "$what" = careful ]; then
    # shellcheck disable=SC2086
    step cargo +nightly careful nextest run --workspace --no-fail-fast $jobs
fi
if [ "$what" = all ] || [ "$what" = asan ]; then
    # Leaks are not reported: a test process that ends with a thread still running leaves
    # memory the sanitizer counts, which says nothing about the code.
    # shellcheck disable=SC2086
    # The Preview's peak-RSS gate (verification.md §3.4) is left out here only: the
    # sanitizer's own memory is several times the program's, so the limit says nothing.
    # On macOS the sanitizer's runtime is a dynamic library of the nightly toolchain, and the
    # sysroot cargo-careful builds does not hold it: the linker is told where the toolchain's is.
    if [ "$(uname -s)" = Darwin ]; then
        host=$(rustc +nightly -vV | sed -n 's/^host: //p')
        RUSTFLAGS="${RUSTFLAGS:-} -L native=$(rustc +nightly --print sysroot)/lib/rustlib/$host/lib"
        export RUSTFLAGS
    fi
    ASAN_OPTIONS=detect_leaks=0 step cargo +nightly careful nextest run $unsafe_crates \
        --no-fail-fast $jobs -E 'not binary(preview_peak_rss)' -Zcareful-sanitizer=address
    if [ "$(uname -s)" = Darwin ]; then
        unset RUSTFLAGS
    fi
fi
if [ "$what" = all ] || [ "$what" = miri ]; then
    step cargo +nightly miri nextest run -p qrp-strategy miri_
    # The engine's own tests, whole: it has no unsafe code, and Miri still checks what it
    # calls. Without the flag Miri perturbs the last bits of `ln` and the like, and the tests
    # that compare results bit by bit fail for that alone.
    MIRIFLAGS="-Zmiri-no-extra-rounding-error" step cargo +nightly miri nextest run -p qrp-engine
fi
