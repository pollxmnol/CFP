#!/usr/bin/env bash
# Packages the release zips used for distribution.
set -euo pipefail
cd "$(dirname "$0")"
VER=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
OUT=dist
RES="WebView2Loader.dll UI Bots Icons Pieces Sounds Data engines README-AR.txt README-EN.txt README-ZH.txt"

rm -rf "$OUT"; mkdir -p "$OUT"

# ---- Windows ----
cargo build --release --target x86_64-pc-windows-gnu
rm -rf "$OUT/win"; mkdir -p "$OUT/win/CFP"
cp target/x86_64-pc-windows-gnu/release/cfp.exe "$OUT/win/CFP/CFP.exe"
for d in $RES; do cp -r "$d" "$OUT/win/CFP/"; done
# pre-compressed copies of the text assets: CFP serves them when the browser
# says it accepts gzip (the plain files stay as the fallback)
find "$OUT/win/CFP/UI" -type f \( -name '*.js' -o -name '*.css' -o -name '*.html' -o -name '*.svg' -o -name '*.json' \) -size +2k -exec gzip -9 -k -f {} \;
# the engine binaries are not shipped: the user drops their own into engines/
find "$OUT/win/CFP/engines" -type f ! -name 'README.txt' -delete
(cd "$OUT/win" && zip -q -r "../CFP-v$VER-win64.zip" CFP)
echo "-> $OUT/CFP-v$VER-win64.zip"

# ---- Linux ----
cargo build --release
rm -rf "$OUT/linux"; mkdir -p "$OUT/linux/CFP"
cp target/release/cfp "$OUT/linux/CFP/CFP"
for d in $RES; do cp -r "$d" "$OUT/linux/CFP/"; done
find "$OUT/linux/CFP/UI" -type f \( -name '*.js' -o -name '*.css' -o -name '*.html' -o -name '*.svg' -o -name '*.json' \) -size +2k -exec gzip -9 -k -f {} \;
find "$OUT/linux/CFP/engines" -type f ! -name 'README.txt' -delete
(cd "$OUT/linux" && tar czf "../CFP-v$VER-linux-x64.tar.gz" CFP)
echo "-> $OUT/CFP-v$VER-linux-x64.tar.gz"

# ---- source ----
rm -rf "$OUT/src"; mkdir -p "$OUT/src/CFP-src"
for d in src Cargo.toml Cargo.lock $RES build.sh build.bat make-release.sh; do cp -r "$d" "$OUT/src/CFP-src/"; done
find "$OUT/src/CFP-src/engines" -type f ! -name 'README.txt' -delete
(cd "$OUT/src" && zip -q -r "../CFP-v$VER-src.zip" CFP-src)
echo "-> $OUT/CFP-v$VER-src.zip"
