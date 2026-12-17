#!/usr/bin/env bash
# Build the embedded desktop app without local source paths in compiler diagnostics.
set -euo pipefail
cd "$(dirname "$0")/../src-tauri"
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${HOME}=/build"$'\x1f'"--remap-path-prefix=${PWD}=/source"
cargo build --locked --release
