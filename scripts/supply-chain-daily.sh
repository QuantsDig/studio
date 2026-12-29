#!/bin/sh
# The nightly collation of the dependencies with the public lists of known problems (旧Issue 1867). What a machine's
# daily job runs (~21:00 JST); it is registered by hand, after the review, and not by this repository.
#
#   scripts/supply-chain-daily.sh
#
# It waits up to 15 minutes while the machine is busy (the 1-minute load average above its CPU count: the evening
# intake and the check runs of a review share it), then runs `supply-chain.mjs daily --fetch`. Its output goes to the
# log in ~/.qrp-supply-chain/. The exit code is the script's: 0 all passed, 1 a finding, 2 a check that could not run
# or a list that is old (none of them a pass). The note for the person who decides is ~/.qrp-supply-chain/summary.md,
# written only on a night with news; the last line of the log says `notify: yes` or `notify: no`.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
home="$HOME/.qrp-supply-chain"
mkdir -p "$home"
log="$home/last-run.log"
cpus=$(sysctl -n hw.ncpu 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1)
waited=0
while [ "$waited" -lt 900 ]; do
    load=$(sysctl -n vm.loadavg 2>/dev/null | awk '{print int($2)}')
    [ -z "$load" ] && break
    [ "$load" -le "$cpus" ] && break
    sleep 60
    waited=$((waited + 60))
done
{
    echo "started $(date -u +%FT%TZ), waited ${waited}s, node $(node --version 2>&1)"
    node "$root/scripts/supply-chain.mjs" daily --fetch
    echo "exit $?"
} >"$log" 2>&1
code=$(tail -n 1 "$log" | awk '{print $2}')
exit "${code:-70}"
