#!/usr/bin/env bash
# Build the NitroLeaps Orbit Store plugin as a sandboxed WebAssembly module (wasm32-unknown-unknown).
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

TARGET="wasm32-unknown-unknown"

# A Homebrew `rust` formula on PATH shadows rustup and ships no wasm targets;
# prefer the rustup-managed toolchain when Homebrew's rustup is installed.
if [ -d /opt/homebrew/opt/rustup/bin ]; then
    export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: cargo not found. Install Rust with rustup." >&2
    exit 1
fi
if command -v rustup >/dev/null 2>&1; then
    rustup target add "$TARGET" >/dev/null
fi

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
DIST_DIR="$TARGET_DIR/dist"
mkdir -p "$DIST_DIR"

cargo build --release --target "$TARGET" --lib
cp "$TARGET_DIR/$TARGET/release/nlps_orbit_store_plugin.wasm" "$DIST_DIR/orbit-store.wasm"
echo "Built: $DIST_DIR/orbit-store.wasm"
