#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# End-to-end integration test against a real Kuksa Databroker (Docker)
# using the kuksa-rc-cars-provider VSS catalog and its deterministic
# mock backend.  Runs kuksa-oled-display headless (console renderer,
# PNG dump and GIF renderer), so no OLED hardware is needed.
#
# The GIF artifacts it produces (live pages plus a recorded rotation)
# are copied into tests/gifs/ for visual inspection.
#
# Prerequisites:
#   * Docker (or Podman with a docker-compatible CLI)
#   * a checkout of https://github.com/mikehaller/kuksa-rc-cars-provider
#     (default: ../kuksa-rc-cars-provider; override with PROVIDER_DIR)
#
# Usage:
#   ./tests/integrationtest.sh

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROVIDER_DIR="${PROVIDER_DIR:-$ROOT/../kuksa-rc-cars-provider}"
IMAGE="${IMAGE:-ghcr.io/eclipse-kuksa/kuksa-databroker:0.7.2}"
CONTAINER="kuksa-oled-itest-$$"
BROKER="http://127.0.0.1:55555"
WORK="$(mktemp -d)"

cleanup() {
    rm -rf "$WORK"
    [ -n "${PROVIDER_PID:-}" ] && kill "$PROVIDER_PID" 2>/dev/null || true
    docker rm -f "$CONTAINER" >/dev/null 2>&1 || true
}
trap cleanup EXIT

fail() {
    echo "FAIL: $1" >&2
    exit 1
}

# --- prerequisites -------------------------------------------------------
command -v docker >/dev/null || fail "docker not found"
[ -d "$PROVIDER_DIR" ] || fail "provider checkout not found: $PROVIDER_DIR"
[ -f "$PROVIDER_DIR/vss/generated/vss.json" ] ||
    fail "run scripts/vspec2json.py in $PROVIDER_DIR first"

# --- build the client under test -----------------------------------------
echo "building kuksa-oled-display"
cargo build --manifest-path "$ROOT/Cargo.toml" --bin kuksa-oled-display
BIN="$ROOT/target/debug/kuksa-oled-display"

# --- build the provider if necessary -------------------------------------
PROVIDER_BIN="$PROVIDER_DIR/target/debug/kuksa-rc-cars-provider"
if [ ! -x "$PROVIDER_BIN" ]; then
    echo "building kuksa-rc-cars-provider (mock-capable debug binary)"
    cargo build --manifest-path "$PROVIDER_DIR/Cargo.toml" \
        --bin kuksa-rc-cars-provider
fi

# --- start the databroker with the provider's VSS catalog ----------------
echo "starting databroker ($IMAGE)"
docker run -d --rm --name "$CONTAINER" --network host \
    -v "$PROVIDER_DIR/vss/generated:/vss:ro" \
    "$IMAGE" --insecure --address 0.0.0.0 --port 55555 --vss /vss/vss.json \
    >/dev/null

port=55555
for _ in $(seq 1 30); do
    if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
        break
    fi
    sleep 1
done
(exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null ||
    fail "databroker did not open port $port"

# --- start the provider with the deterministic mock backend --------------
echo "starting provider (mock backend)"
(
    cd "$PROVIDER_DIR"
    "$PROVIDER_BIN" --profile profiles/generic-rc-car.yaml --mock
) &
PROVIDER_PID=$!

# `once --renderer console` prints the ASCII art on stdout; the source
# text lines are debug logs on stderr, so --log debug exposes them for
# the checks below.
page_text() {
    "$BIN" --broker "$BROKER" --log debug once --page "$1" --renderer console 2>&1 >/dev/null
}

# Wait until the provider publishes values (mock voltage is 12.2 V).
ready=""
for _ in $(seq 1 30); do
    if page_text system | grep -qE "BAT +[0-9]"; then
        ready=yes
        break
    fi
    sleep 1
done
[ -n "$ready" ] || fail "provider did not publish battery values"

# --- checks ---------------------------------------------------------------
echo "check: signals command lists the provider catalog"
"$BIN" --broker "$BROKER" signals | grep -q "Vehicle.LowVoltageBattery.CurrentVoltage" ||
    fail "signals output is missing Vehicle.LowVoltageBattery.CurrentVoltage"
"$BIN" --broker "$BROKER" signals | grep -q "Vehicle.RCCars" ||
    fail "signals output is missing Vehicle.RCCars paths"

echo "check: built-in system page renders live values"
OUT="$(page_text system)"
echo "$OUT" | grep -qE "BAT +[0-9]" || fail "system page has no voltage"
echo "$OUT" | grep -qE "CUR +[0-9.-]+" || fail "system page has no current"
# The mock backend's values pass through the mapping's sign transform,
# so current and power may render negative.
echo "$OUT" | grep -qE "PWR +[0-9.-]+" || fail "system page has no power"

echo "check: dump writes a PNG"
"$BIN" --broker "$BROKER" dump --outfile "$WORK/frame.png" --page system
head -c 4 "$WORK/frame.png" | grep -q $'\x89PNG' || fail "output is not a PNG"

echo "check: custom pages.yaml template renders live values"
mkdir -p "$WORK/pages"
cat >"$WORK/pages/pages.yaml" <<'EOF'
parameter:
  unit: V

pages:
  itest: |
    VBAT ${Vehicle.LowVoltageBattery.CurrentVoltage:.1f}${unit}
    UPD  ${rate}/s
EOF
OUT="$(cd "$WORK/pages" && "$BIN" --broker "$BROKER" --log debug once --page itest --renderer console 2>&1 >/dev/null)"
echo "$OUT" | grep -qE "VBAT [0-9]" || fail "custom page has no formatted voltage"
echo "$OUT" | grep -qE "UPD +[0-9]+/s" || fail "custom page has no update rate"

echo "check: unknown page name is rejected"
if (cd "$WORK/pages" && "$BIN" --broker "$BROKER" once --page bogus --renderer console 2>/dev/null); then
    fail "unknown page name was accepted"
fi

# --- GIF artifacts ---------------------------------------------------------
# The gif renderer needs --outfile and writes one frame per `once` call
# or an animation for `serve`; the artifacts land in tests/gifs/.
gif_check() {
    [ -s "$1" ] || fail "$1 is empty"
    head -c 6 "$1" | grep -q "GIF89a" || fail "$1 is not a GIF"
}

echo "check: gif renderer writes page GIFs"
"$BIN" --broker "$BROKER" once --page kuksa --renderer gif --outfile "$WORK/page-kuksa.gif"
"$BIN" --broker "$BROKER" once --page system --renderer gif --outfile "$WORK/page-system.gif"
(cd "$WORK/pages" && "$BIN" --broker "$BROKER" once --page itest --renderer gif --outfile "$WORK/page-itest.gif")
for g in "$WORK/page-kuksa.gif" "$WORK/page-system.gif" "$WORK/page-itest.gif"; do
    gif_check "$g"
done

echo "check: serve --renderer gif records an animated rotation"
"$BIN" --broker "$BROKER" serve --renderer gif --outfile "$WORK/rotation.gif" \
    --interval 0.5 --page-secs 2 >/dev/null 2>&1 &
SERVE_PID=$!
sleep 5
kill -INT "$SERVE_PID"
wait "$SERVE_PID" 2>/dev/null || true
gif_check "$WORK/rotation.gif"

echo "check: --renderer gif requires --outfile"
if "$BIN" --broker "$BROKER" once --page system --renderer gif 2>/dev/null; then
    fail "gif renderer accepted a missing --outfile"
fi

mkdir -p "$ROOT/tests/gifs"
cp "$WORK/page-kuksa.gif" "$WORK/page-system.gif" "$WORK/page-itest.gif" \
    "$WORK/rotation.gif" "$ROOT/tests/gifs/"

echo
echo "OK: all integration checks passed"
