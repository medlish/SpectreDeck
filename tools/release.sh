#!/bin/sh
# Builds the Windows program on Linux and packs the zip into dist/.
# Needs: Rust with the x86_64-pc-windows-gnu target, mingw-w64 (gcc and g++), pandoc, zip.
# SPECTREDECK_LIBRARY_KEY may hold the key that opens rekordbox libraries. Without
# it the program asks for it once. Never commit it and never print it.
set -e
cd "$(dirname "$0")/.."
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ -n "$SPECTREDECK_LIBRARY_KEY" ] || echo "Note: no library key, the program will ask for it."
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++
cargo build --release --target x86_64-pc-windows-gnu
p=dist/SpectreDeck
rm -rf "$p"; mkdir -p "$p"
cp "${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-gnu/release/spectredeck.exe" "$p/SpectreDeck.exe"
cp README.md "$p/"
cp "assets/OFL.txt" "$p/Font license.txt"
cp LICENSE "$p/"
pandoc GUIDE.md -s --embed-resources --metadata title="SpectreDeck guide" -V maxwidth=46em -H tools/guide-head.html -o "$p/Guide.html"
sed -i '/<h1 class="title">/d' "$p/Guide.html"
(cd dist && rm -f "SpectreDeck-$v-windows.zip" && zip -q -r "SpectreDeck-$v-windows.zip" SpectreDeck)
echo "dist/SpectreDeck-$v-windows.zip"
