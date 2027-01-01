#!/bin/sh
# The toolchain gate (docs/spec/verification.md §1), run locally before a merge: cargo fmt,
# clippy and nextest, the dependencies (cargo deny), and the screen's lint, test and build with
# the handbook and the node checks of scripts/. Stops at the first failure; a failure blocks the
# merge. GitHub runs only the Windows checks (.github/workflows/).
#
#   scripts/check.sh            # all of them
#   scripts/check.sh rust       # cargo only
#   scripts/check.sh frontend   # everything of node: the screen, the handbook, the checks of scripts/ (no cargo)
#   scripts/check.sh deps       # the dependencies: known vulnerabilities and licences (cargo deny, deny.toml)
#   scripts/check.sh handbook   # the handbook (docs/handbook/) and the release notes (docs/release/): their checks and tests
#
# Exit 1 is a check that failed, 2 a wrong argument, 3 a disk too short to start (nothing was run).
set -eu

what=${1:-all}
case $what in
    all | rust | frontend | handbook | deps) ;;
    *)
        echo "usage: scripts/check.sh [rust|frontend|handbook|deps]" >&2
        exit 2
        ;;
esac
root=$(git rev-parse --show-toplevel)

# The free disk, before anything is built. A short disk shows up as a failing test ("No space left on device": the
# tests copy the dist into a temporary directory; 旧Issue 1568, and twice on 2026-12-26), which sends the reader after a
# bug that is not there. So the free space of the volume that holds cargo's target dir is looked at first, and the
# run stops, with nothing started, when it is under what the run needs (exit 3).
# The sizes were measured on 2026-12-26 on a Mac (APFS), `scripts/check.sh rust` in an empty target dir: the target
# grew to 15.4 GB and the free space of the volume dipped by 16.1 GB at the lowest (the temporary
# directory of the tests is in it); the worst warm run (the lowest crate changed, the whole workspace built and the
# tests run again) added 1.8 GB (the free space dipped by 2.1 GB). The limits below are those with room to spare. The node checks hold
# a screen's node_modules (0.1 GB) and its build.
free_gb() {
    dir=$1
    while [ ! -d "$dir" ]; do dir=$(dirname "$dir"); done
    df -Pk "$dir" | awk 'NR == 2 { printf "%d", $4 / 1048576 }'
}
need_free() { # need_free <path> <GB needed> <what the run is>
    have=$(free_gb "$1")
    if [ "$have" -lt "$2" ]; then
        printf 'check: the free disk is short: %s GB free where %s lives, and %s needs %s GB. Nothing was run.\n' "$have" "$1" "$3" "$2" >&2
        printf 'check: free some room (`cargo clean` in a checkout you no longer use, or `rm -rf %s/debug/incremental`), then run it again.\n' "${CARGO_TARGET_DIR:-$root/target}" >&2
        exit 3
    fi
}
case $what in
    all | rust)
        target=${CARGO_TARGET_DIR:-$root/target}
        if [ -d "$target/debug" ]; then
            need_free "$target" 8 "a run on a target dir that is built already"
        else
            need_free "$target" 20 "a first run (a target dir that is empty)"
        fi
        ;;
    *) need_free "$root" 2 "the node checks (npm ci, the screen's build)" ;;
esac
# Two paths that differ only in case are one file on macOS and Windows (their file systems
# ignore case): git checks one out over the other. So are two modules whose names differ only
# in case, whatever their extensions (an import names no extension): tsc fails there (TS1149;
# InstrumentsSearch.tsx beside instrumentsSearch.ts, 旧番号 1064). Stop on either.
files=$(git -C "$root" ls-files)
same=$(
    {
        printf '%s\n' "$files" | LC_ALL=C sort -f | LC_ALL=C uniq -di
        printf '%s\n' "$files" | grep -E '\.(ts|tsx|js|jsx|mjs|cjs)$' | sed -E 's/\.(ts|tsx|js|jsx|mjs|cjs)$//' |
            LC_ALL=C sort -u | LC_ALL=C sort -f | LC_ALL=C uniq -di
    } || true
)
if [ -n "$same" ]; then
    printf 'check: names that differ only in case (one file on macOS and Windows), one of each pair:\n%s\n' "$same" >&2
    exit 1
fi

step() {
    echo "check: $*" >&2
    "$@"
}

if [ "$what" = all ] || [ "$what" = rust ]; then
    cd "$root"
    step cargo fmt --check
    step cargo clippy --all-targets --all-features -- -D warnings
    # The command as a dist for other people carries it: without the direct read (`direct-read`).
    step cargo clippy -p qrp-cli --all-targets -- -D warnings
    # The expressions also build for a browser (wasm32, the chart's lines: dsl.md §10). Checked
    # where the rustc that runs holds it (rust-toolchain.toml names it, so rustup installs it for
    # its own toolchain; a rustc that is not rustup's, as Homebrew's, may not hold it even where
    # rustup has the target for another); told where not.
    if [ -d "$(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown" ]; then
        step cargo clippy -p qrp-dsl --lib --target wasm32-unknown-unknown -- -D warnings
    else
        echo "check: the wasm32 target is not installed, so the browser build of qrp-dsl was not checked" >&2
    fi
    # The free disk may be under the derived store's 10 GB floor (data.md §4.8); the tests that
    # check the floor set it themselves.
    # cargo-nextest runs each test in its own process, the binaries side by side; the
    # workspace has no doctests, which nextest does not run (verification.md §1).
    QRP_DERIVED_MIN_FREE_GB=0 step cargo nextest run
    # The tests of the direct read, which the default build leaves out.
    step cargo nextest run -p qrp-cli --features direct-read -E 'test(accounts::direct::)'
    # The tests that read the feature `handed-out` (the build handed out to other people shuts the
    # features of docs/release/shut.json: `cfg!(feature = "handed-out")`, `shut::HANDED_OUT`), in
    # that build: only the tests this filter names, in the targets named here (the binary's own tests
    # and the two files of tests/), so that the tests of the package are not built and run
    # twice. A test that reads the feature and is outside this filter or these targets is caught by
    # crates/qrp-cli/tests/handed_out_tests.rs, which reads this line.
    step cargo nextest run -p qrp-cli --features handed-out --bin quantsdig --test setup_api --test strategy_api -E 'test(shut) | test(handed_out) | test(a_run_that_reads_a_declared_series) | test(data_series) | test(chain_test) | test(a_correction_of_the_latest_period)'
    # target/debug grows with every build and is never cleaned by cargo itself: say so past 8 GB
    # (this only tells; nothing is deleted).
    if [ -d "$root/target/debug" ]; then
        used_kb=$(du -sk "$root/target/debug" | cut -f1)
        if [ "$used_kb" -gt 8388608 ]; then
            echo "check: warning: target/debug is $((used_kb / 1048576)) GB (over 8 GB). To clean it: rm -rf '$root/target/debug/incremental' (or 'cargo clean' for everything)" >&2
        fi
    fi
fi
if [ "$what" = all ] || [ "$what" = deps ]; then
    # The dependency gate (verification.md §1): an advisory of the RustSec database, a licence
    # outside deny.toml's list, or a source other than crates.io stops the check. It reads the
    # advisory database over the network.
    if ! command -v cargo-deny >/dev/null 2>&1; then
        echo "check: cargo-deny is not installed. Install it once: cargo install --locked cargo-deny" >&2
        exit 1
    fi
    cd "$root"
    step cargo deny check
    step cargo deny --manifest-path desktop/src-tauri/Cargo.toml check
    # The providers and probes of examples/ (each its own lockfile, outside the workspace; gmo-fx
    # and gmo-coin ship in the dist and the others run on the owner's machines): the advisories only (a known
    # vulnerability, a withdrawn version), with the same deny.toml. Their licences are not checked
    # here: only gmo-fx and gmo-coin ship, and the dist's notices list their licences (third-party-notices.mjs).
    for lock in "$root"/examples/*/Cargo.lock; do
        step cargo deny --manifest-path "$(dirname "$lock")/Cargo.toml" --config "$root/deny.toml" check advisories
    done
    # What cargo deny does not look at (旧Issue 1867): the npm locks' licences, sources and install scripts, the
    # locks against the merge base with origin/main (a new name, a new source), secrets in the tracked files,
    # tracked material (images, tables, pages) that the index of third-party material does not name, and the
    # register of exceptions (reason, owner, expiry). Offline. Exit 1 is a finding, 2 is a check that could not run
    # (for the base: `git fetch origin main`); neither is a pass. The collation with the public lists of known
    # problems is `supply-chain.mjs daily`, run by hand or by the machine's daily job.
    step node "$root/scripts/supply-chain.mjs" check
fi
if [ "$what" != rust ] && [ "$what" != deps ]; then
    cd "$root/frontend"
    if [ ! -d node_modules ]; then
        step npm ci
    fi
    if [ "$what" != handbook ]; then
        step npm run lint
        step npm test
        # The build also builds the handbook (and stops on its problems).
        step npm run build
    fi
    step npm run handbook
    # The release notes (docs/release/README.md): the notes' form, CHANGELOG.md, and the script's tests.
    step node "$root/scripts/release-notes.mjs" check
    step node --test "$root/scripts/release-notes.test.mjs"
    step node --test "$root/scripts/third-party-notices.test.mjs"
    step node --test "$root/scripts/supply-chain.test.mjs"
    step node --test "$root/scripts/check-disk.test.mjs"
    step node --test "$root/scripts/make-dist.test.mjs"
    step node --test "$root/scripts/dist-check.test.mjs"
    # scripts/make-installer.ps1 in a made-up checkout (it needs PowerShell and a unix shell; without them the test says so and passes).
    step node --test "$root/scripts/make-installer.test.mjs"
    # docs/release/README.md and the scripts that build a release take the same flags.
    step node --test "$root/scripts/release-docs.test.mjs"
    step node --test "$root/scripts/installer-name.test.mjs"
    step node --test "$root/scripts/place-check.test.mjs"
    step node "$root/scripts/provider-kit.mjs" check
    step node --test "$root/scripts/provider-kit.test.mjs" "$root/scripts/provider-kit-links.test.mjs"
    # The English editions of the docs are as new as their Japanese originals (docs/provider-guide/*.en.md and the like).
    step node "$root/scripts/i18n-sync.mjs" check
    step node --test "$root/scripts/i18n-sync.test.mjs"
    # The terms of use and the data-handling documents a dist carries (docs/legal/).
    step node --test "$root/scripts/legal-docs.test.mjs"
    # The hosts the bundled providers talk to are in the table of destinations (failure-signals 2026-12-23 privacy-destination-gap).
    step node "$root/scripts/provider-hosts.mjs" check
    step node --test "$root/scripts/provider-hosts.test.mjs"
    # The public part of the GMO providers has no account part, no key and no signature in it (12-28).
    step node "$root/scripts/gmo-public-check.mjs" check
    step node --test "$root/scripts/gmo-public-check.test.mjs"
    # The words the AI beside the screen is given in 「」 are the screen's words (failure-signals 2026-12-13 ai-wording-gap).
    step node "$root/scripts/ai-words.mjs" check
    step node --test "$root/scripts/ai-words.test.mjs"
    step node --test "$root/scripts/perf-synth.test.mjs"
    # The Web demo's front (deploy/web-demo/front.test.mjs). The file can be absent (a tree without
    # the demo's operating files): say so on one line and go on, never skip silently.
    if [ -f "$root/deploy/web-demo/front.test.mjs" ]; then
        step node --test "$root/deploy/web-demo/front.test.mjs"
    else
        echo "check: deploy/web-demo/front.test.mjs: no target (the file is not in this tree)" >&2
    fi
    # What the Web demo's check and build take as the build id (check.mjs --expect-build-id, build.sh QDS_BUILD_ID).
    for t in check build-id; do
        if [ -f "$root/deploy/web-demo/$t.test.mjs" ]; then
            step node --test "$root/deploy/web-demo/$t.test.mjs"
        else
            echo "check: deploy/web-demo/$t.test.mjs: no target (the file is not in this tree)" >&2
        fi
    done

    # The fields the readers of J-Quants answers ask for, against the fields the official data-spec lists (data.md §2.2).
    # The public side is the tests of qrp-data (the readers against the synthetic answers: they run in every tree). The
    # official list and its check are the not-public side (private-checks/jquants-official/): a tree that does not carry
    # them says so, and says plainly that this comparison was NOT run, which is not the same as passing. A tree that has
    # them in git, or whose base (origin/main) has them, must not lose them without a word: then this stops.
    jq_official=private-checks/jquants-official
    if [ -f "$root/$jq_official/check.mjs" ] && [ -f "$root/$jq_official/jquants-fields.tsv" ]; then
        step node "$root/$jq_official/check.mjs"
        step node --test "$root/$jq_official/check.test.mjs"
    elif printf '%s\n' "$files" | grep -q "^$jq_official/" ||
        git -C "$root" cat-file -e "origin/main:$jq_official/check.mjs" 2>/dev/null; then
        echo "check: $jq_official: missing, though git (or origin/main) has it: put it back, or, if it is taken out on purpose, take this step out with it" >&2
        exit 1
    else
        echo "check: $jq_official: NOT RUN (no target: the official list is not in this tree): the read fields are compared with the synthetic answers only, not with the official list" >&2
    fi
fi
echo "check: ok ($what)" >&2
