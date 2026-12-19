#!/usr/bin/env bash
# Builds CFP for Linux (next to the resource folders) and CFP.exe for Windows.
# Needs Rust 1.80+ (https://rustup.rs). No system libraries required.
set -euo pipefail
cd "$(dirname "$0")"

echo "==> Linux build"
cargo build --release
cp -f target/release/cfp ./CFP
echo "    -> ./CFP"

echo "==> Windows build (x86_64-pc-windows-gnu)"
if ! rustup target list --installed | grep -q x86_64-pc-windows-gnu; then
  rustup target add x86_64-pc-windows-gnu
fi
cargo build --release --target x86_64-pc-windows-gnu
cp -f target/x86_64-pc-windows-gnu/release/cfp.exe ./CFP.exe
echo "    -> ./CFP.exe"
echo "Done. Keep CFP.exe next to UI, Bots, Icons, Pieces, Sounds, Data, engines."
