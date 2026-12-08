#!/usr/bin/env bash
# Cross-compiles kuksa-oled-display for aarch64 Linux (static musl).
#
# The binary is fully static (musl), so it runs on any JetPack/Ubuntu version
# regardless of the glibc on the host that built it.
#
# Why Docker? The host may lack an aarch64 toolchain; this script uses the
# official rust image plus gcc-aarch64-linux-gnu as the linker driver.
#
# Usage:
#   ./build-aarch64.sh            # build release binary into dist/
set -euo pipefail

cd "$(dirname "$0")"

IMAGE=rust:1-bookworm
TARGET=aarch64-unknown-linux-musl
OUT=dist

mkdir -p "$OUT"

EXTRA_ENV=()
if [ -n "${HTTPS_PROXY:-}" ]; then
    EXTRA_ENV+=(-e HTTPS_PROXY="$HTTPS_PROXY" -e HTTP_PROXY="$HTTP_PROXY")
fi

UID_gid=$(id -u):$(id -g)

docker run --rm \
    "${EXTRA_ENV[@]}" \
    -v "$PWD":/src:ro \
    -v "$PWD/$OUT":/dist \
    -w /src \
    "$IMAGE" bash -c '
        set -euo pipefail
        export CARGO_TARGET_DIR=/tmp/t
        rustup target add '"$TARGET"' >/dev/null 2>&1
        if ! command -v aarch64-linux-gnu-gcc >/dev/null 2>&1; then
            apt-get update -qq >/dev/null 2>&1
            apt-get install -y -qq gcc-aarch64-linux-gnu protobuf-compiler >/dev/null 2>&1
        fi
        CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=aarch64-linux-gnu-gcc \
            cargo build --release --target '"$TARGET"'
        cp "/tmp/t/'"$TARGET"'/release/kuksa-oled-display" /dist/kuksa-oled-display-aarch64
        chown -R '"$UID_gid"' /dist
    '

echo "built: $OUT/kuksa-oled-display-aarch64"
file "$OUT/kuksa-oled-display-aarch64" 2>/dev/null || true
