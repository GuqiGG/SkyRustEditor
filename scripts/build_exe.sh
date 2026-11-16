#!/usr/bin/env bash
# Build the wasm editor and the desktop exe → dist/SkyEditor.exe
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
bash scripts/build.sh
cargo build --release -p sky-desktop
mkdir -p dist
cp target/release/sky-desktop.exe dist/SkyEditor.exe
ls -la dist/SkyEditor.exe
