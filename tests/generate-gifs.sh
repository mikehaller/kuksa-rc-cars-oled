#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Generate reference GIFs in tests/gifs/ so the rendered output can be
# inspected visually without OLED hardware.
#
# This script covers the offline part: every built-in font renders a
# sample text at its native size (bitmap fonts only render crisply
# there).  The broker-dependent page GIFs (kuksa/system/custom page,
# page rotation) are produced by tests/integrationtest.sh while the
# Databroker and the mock provider run.
#
# Usage:
#   ./tests/generate-gifs.sh

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT/tests/gifs"
BIN="$ROOT/target/debug/kuksa-oled-display"

# Always build: the GIFs must reflect the current renderer, not a
# stale binary left over from an earlier run.
cargo build --manifest-path "$ROOT/Cargo.toml" --bin kuksa-oled-display
mkdir -p "$OUT"

TEXT='KuKsa OLED\nSpeed 42.0 km/h\nBattery 87 %'

echo "generating font samples (native sizes)"
for font in tom-thumb tom-thumb-monospace spleen-5x8 x11-5x7; do
    "$BIN" once --text "$TEXT" --font-name "$font" \
        --renderer gif --outfile "$OUT/font-$font.gif"
done

# DejaVu Sans is scalable: show it at a size that stays readable on a
# taller panel.
"$BIN" once --text "$TEXT" --font-name dejavu-sans --font-size 12 \
    --oled-height 64 --renderer gif --outfile "$OUT/font-dejavu-sans.gif"

# Every artifact must be a real GIF.
for gif in "$OUT"/*.gif; do
    [ -s "$gif" ] || { echo "FAIL: $gif is empty" >&2; exit 1; }
    head -c 6 "$gif" | grep -q "GIF89a" || { echo "FAIL: $gif is not a GIF" >&2; exit 1; }
done

echo "OK: GIFs written to $OUT"
