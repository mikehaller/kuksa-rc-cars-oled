#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# System test for CPU/memory efficiency of the 'serve' loop.
#
# The display client is meant to run as a low-priority helper on
# embedded systems (Jetson Nano and friends): it must idle cheaply
# between display updates and keep its memory footprint small.  This
# test measures the real process while it runs headless:
#
#   * average CPU usage of the serve loop (render + broker reconnect
#     attempts against an unreachable endpoint — the worst idle case),
#   * peak resident set size (RSS) over the measurement window,
#   * that the process really runs at the lowered nice priority.
#
# The measurement runs on the host, so it works for x86_64 CI as well
# as on the aarch64 target (run the same script on the device for the
# production numbers; see docs/perftest.md).
#
# Usage:
#   ./tests/perftest.sh                 # 20 s measurement
#   PERFTST_SECS=60 ./tests/perftest.sh # longer window
#
# Tunables (environment):
#   PERFTST_SECS      measurement window in seconds (default 20)
#   PERFTST_CPU_MAX   allowed average CPU percent, one core = 100
#                     (default 2)
#   PERFTST_RSS_MAX   allowed peak RSS in KiB (default 32768 = 32 MiB)
#   PERFTST_NICE      expected minimum nice value (default 10)

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SECS="${PERFTST_SECS:-20}"
CPU_MAX="${PERFTST_CPU_MAX:-2}"
RSS_MAX_KB="${PERFTST_RSS_MAX:-32768}"
NICE_MIN="${PERFTST_NICE:-10}"
BIN="$ROOT/target/release/kuksa-oled-display"

fail() {
    echo "FAIL: $1" >&2
    exit 1
}

[ "$(uname -s)" = "Linux" ] || fail "this test needs Linux /proc"
command -v getconf >/dev/null || fail "getconf not found"
command -v awk >/dev/null || fail "awk not found"

echo "building release binary"
cargo build --release --manifest-path "$ROOT/Cargo.toml" --bin kuksa-oled-display
[ -x "$BIN" ] || fail "release binary missing: $BIN"

# Port 1 is reserved and never answered: the broker client keeps
# retrying, which is exactly the idle load we want to measure.  The
# console renderer prints the frames to /dev/null, so no hardware and
# no terminal is needed.
"$BIN" serve --renderer console --broker 127.0.0.1:1 >/dev/null 2>&1 &
PID=$!
cleanup() {
    kill "$PID" 2>/dev/null || true
    wait "$PID" 2>/dev/null || true
}
trap cleanup EXIT

# Let the process settle (startup, first render, first reconnect).
sleep 2

HZ="$(getconf CLK_TCK)"

# utime + stime of /proc/<pid>/stat.  The command name (field 2) may
# contain spaces and parentheses, so cut everything up to the last ')'
# first; the remaining fields then start at 'state' (field 3).
read_ticks() {
    local rest
    rest="$(cat "/proc/$PID/stat" 2>/dev/null)" || return 1
    rest="${rest##*) }"
    # shellcheck disable=SC2086
    set -- $rest
    echo $((${12} + ${13})) # utime (field 14) + stime (field 15)
}

# nice value of /proc/<pid>/stat (field 19).
read_nice() {
    local rest
    rest="$(cat "/proc/$PID/stat" 2>/dev/null)" || return 1
    rest="${rest##*) }"
    # shellcheck disable=SC2086
    set -- $rest
    echo "${17}"
}

# Peak RSS over the window, sampled once per second.
rss_peak_kb=0
ticks_start="$(read_ticks)" || fail "cannot read /proc/$PID/stat"
for ((i = 0; i < SECS; i++)); do
    sleep 1
    rss="$(awk '/^VmRSS:/ {print $2}' "/proc/$PID/status" 2>/dev/null || echo 0)"
    [ "$rss" -gt "$rss_peak_kb" ] && rss_peak_kb="$rss"
done
ticks_end="$(read_ticks)" || fail "process died during the measurement"

cpu_pct="$(awk -v t0="$ticks_start" -v t1="$ticks_end" -v hz="$HZ" -v n="$SECS" \
    'BEGIN { printf "%.3f", (t1 - t0) * 100 / (hz * n) }')"
nice="$(read_nice)"

echo "measurement window: ${SECS}s"
echo "average CPU usage:  ${cpu_pct}% (of one core, limit ${CPU_MAX}%)"
echo "peak RSS:           ${rss_peak_kb} KiB (limit ${RSS_MAX_KB} KiB)"
echo "nice value:         ${nice} (expected >= ${NICE_MIN})"

awk -v v="$cpu_pct" -v m="$CPU_MAX" 'BEGIN { exit !(v <= m) }' ||
    fail "average CPU usage ${cpu_pct}% exceeds the limit ${CPU_MAX}%"
[ "$rss_peak_kb" -le "$RSS_MAX_KB" ] ||
    fail "peak RSS ${rss_peak_kb} KiB exceeds the limit ${RSS_MAX_KB} KiB"
[ "$nice" -ge "$NICE_MIN" ] ||
    fail "nice value ${nice} below the expected ${NICE_MIN} (low priority not applied?)"

echo "OK: serve loop is CPU- and memory-efficient"