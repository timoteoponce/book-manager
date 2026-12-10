#!/usr/bin/env bash
# Build Bookshelf.app and install it into ~/Applications (or $INSTALL_DIR).
# Replaces any previous copy; quits the app first if it is running.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
dest="${INSTALL_DIR:-$HOME/Applications}"

"$root/scripts/build-macos.sh"

if pgrep -x Bookshelf >/dev/null; then
  echo "==> Quitting the running Bookshelf"
  osascript -e 'quit app "Bookshelf"' || true
  for _ in $(seq 1 20); do pgrep -x Bookshelf >/dev/null || break; sleep 0.25; done
fi

echo "==> Installing to $dest"
mkdir -p "$dest"
rm -rf "$dest/Bookshelf.app"
ditto "$root/build/Bookshelf.app" "$dest/Bookshelf.app"
# Let Launch Services pick up the new bundle (Spotlight, Open With).
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$dest/Bookshelf.app" || true
echo "installed $dest/Bookshelf.app"
