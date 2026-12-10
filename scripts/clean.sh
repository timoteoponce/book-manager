#!/usr/bin/env bash
# Remove every build product: cargo target dir, Swift build state, app bundles,
# generated bindings and the legacy Go binary. Source files are never touched.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
du -sh "$root/build" "$root/target" "$root/apps/macos/.build" 2>/dev/null || true
rm -rf "$root/build" "$root/target" "$root/apps/macos/.build" "$root/apps/macos/.swiftpm" \
  "$root/apps/macos/Sources/BookManagerKit/Generated" "$root/legacy/book-manager"
find "$root/apps/macos/Sources/BookManagerFFI" -maxdepth 1 \( -name '*.h' -o -name 'module.modulemap' \) -delete 2>/dev/null || true
echo "clean."
