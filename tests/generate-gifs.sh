#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Generate reference GIFs in tests/gifs/ so the rendered output can be
# inspected visually without OLED hardware.
#
# This script covers the offline part: every built-in font renders a
# sample text, plus font-size scaling of one font.  The broker-dependent
# page GIFs (kuksa/system/custom page, page rotation) are produced by
# tests/integrationtest.sh while the Databroker and the mock provider
# run.
#
# Usage:
#   ./tests/generate-gifs.sh

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT/tests/gifs"
BIN="$ROOT/target/debug/kuksa-oled-display"

[ -x "$BIN" ] || cargo build --manifest-path "$ROOT/Cargo.toml" --bin kuksa-oled-display
mkdir -p "$OUT"

TEXT='KuKsa OLED\nSpeed 42.0 km/h\nBattery 87 %'

echo "generating font samples"
for font in dejavu-sans tom-thumb tom-thumb-monospace spleen-5x8; do
    "$BIN" once --text "$TEXT" --font-name "$font" --font-size 8 \
        --renderer gif --outfile "$OUT/font-$font.gif"
done

echo "generating font-size samples (spleen-5x8)"
for size in 6 7 8 10 12 16; do
    "$BIN" once --text "$TEXT" --font-name spleen-5x8 --font-size "$size" \
        --renderer gif --outfile "$OUT/size-spleen-$size.gif"
done

# Every artifact must be a real GIF.
for gif in "$OUT"/*.gif; do
    [ -s "$gif" ] || { echo "FAIL: $gif is empty" >&2; exit 1; }
    head -c 6 "$gif" | grep -q "GIF89a" || { echo "FAIL: $gif is not a GIF" >&2; exit 1; }
done

echo "OK: GIFs written to $OUT"
