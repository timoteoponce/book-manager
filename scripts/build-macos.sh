#!/usr/bin/env bash
# Build build/Bookshelf.app.
#
#   scripts/build-macos.sh              native architecture, release
#   UNIVERSAL=1 scripts/build-macos.sh  arm64 + x86_64 (needs both Rust targets:
#                                       rustup target add x86_64-apple-darwin)
#   DEBUG=1 scripts/build-macos.sh      debug build of both Rust and Swift
#
# Everything is written under build/ (remove it with scripts/clean.sh). The generated
# UniFFI bindings are written into apps/macos/Sources and are git-ignored.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/build/cargo}"
app="$root/build/Bookshelf.app"
package="$root/apps/macos"
profile=release; cargo_flag=--release; swift_config=release
if [[ "${DEBUG:-}" == 1 ]]; then profile=debug; cargo_flag=; swift_config=debug; fi

host_arch="$(uname -m)"; [[ "$host_arch" == arm64 ]] && host_target=aarch64-apple-darwin || host_target=x86_64-apple-darwin
if [[ "${UNIVERSAL:-}" == 1 ]]; then targets=(aarch64-apple-darwin x86_64-apple-darwin); else targets=("$host_target"); fi
export MACOSX_DEPLOYMENT_TARGET=14.0

echo "==> Rust core (${targets[*]}, $profile)"
libs=()
for target in "${targets[@]}"; do
  cargo build $cargo_flag -p book-manager-ffi --target "$target"
  libs+=("$CARGO_TARGET_DIR/$target/$profile/libbook_manager_ffi.a")
done
mkdir -p "$root/build/lib"
lipo -create "${libs[@]}" -output "$root/build/lib/libbook_manager_ffi.a"

echo "==> Swift bindings"
bindings="$root/build/bindings"
rm -rf "$bindings"
cargo run -q -p uniffi-bindgen -- generate \
  --library "$CARGO_TARGET_DIR/$host_target/$profile/libbook_manager_ffi.dylib" \
  --language swift --out-dir "$bindings"
cp "$bindings/book_manager_ffiFFI.h" "$package/Sources/BookManagerFFI/"
# SwiftPM wants module.modulemap; also tell the linker which library backs it.
perl -pe 's/^    export \*$/    link "book_manager_ffi"\n    export */' "$bindings/book_manager_ffiFFI.modulemap" \
  > "$package/Sources/BookManagerFFI/module.modulemap"
mkdir -p "$package/Sources/Bookshelf/Generated"
cp "$bindings/book_manager_ffi.swift" "$package/Sources/Bookshelf/Generated/"

echo "==> Swift app ($swift_config)"
# One build per architecture, merged with lipo. (`swift build --arch a --arch b`
# needs a full Xcode; per-triple builds work with only the Command Line Tools.)
binaries=()
for target in "${targets[@]}"; do
  arch="${target%%-*}"; [[ "$arch" == aarch64 ]] && arch=arm64
  triple="$arch-apple-macosx$MACOSX_DEPLOYMENT_TARGET"
  swift build --package-path "$package" --scratch-path "$root/build/swift" -c "$swift_config" --triple "$triple"
  binaries+=("$(swift build --package-path "$package" --scratch-path "$root/build/swift" -c "$swift_config" --triple "$triple" --show-bin-path)/Bookshelf")
done
binary="$root/build/Bookshelf"
lipo -create "${binaries[@]}" -output "$binary"

echo "==> Bundle"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/Bookshelf"
cp "$package/Resources/Info.plist" "$app/Contents/Info.plist"
if [[ -f "$package/Resources/AppIcon.icns" ]]; then cp "$package/Resources/AppIcon.icns" "$app/Contents/Resources/"; fi
# Ad-hoc signature: enough to run locally. A downloaded copy needs right-click > Open
# once (or `xattr -dr com.apple.quarantine Bookshelf.app`) without a Developer ID.
codesign --force --sign - --timestamp=none "$app"
echo "built $app"
