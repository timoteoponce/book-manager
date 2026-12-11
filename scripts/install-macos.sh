#!/usr/bin/env bash
# Build PJ-books.app and install it into ~/Applications (or $INSTALL_DIR).
# Replaces any previous copy; quits the app first if it is running.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
dest="${INSTALL_DIR:-$HOME/Applications}"

"$root/scripts/build-macos.sh"

if pgrep -x PJ-books >/dev/null; then
  echo "==> Quitting the running PJ-books"
  osascript -e 'quit app "PJ-books"' || true
  for _ in $(seq 1 20); do pgrep -x PJ-books >/dev/null || break; sleep 0.25; done
fi

echo "==> Installing to $dest"
mkdir -p "$dest"
rm -rf "$dest/PJ-books.app"
ditto "$root/build/PJ-books.app" "$dest/PJ-books.app"
# Let Launch Services pick up the new bundle (Spotlight, Open With).
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$dest/PJ-books.app" || true
echo "installed $dest/PJ-books.app"
