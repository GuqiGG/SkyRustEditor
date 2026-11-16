#!/usr/bin/env bash
# Build the wasm editor into web/pkg.  Usage: scripts/build.sh [--dev]
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
PROFILE=release; FLAG=--release
if [[ "${1:-}" == "--dev" ]]; then PROFILE=debug; FLAG=; fi
cargo build -p sky-editor --target wasm32-unknown-unknown $FLAG
wasm-bindgen --target web --no-typescript --out-dir web/pkg "target/wasm32-unknown-unknown/$PROFILE/sky_editor.wasm"
ls -la web/pkg
