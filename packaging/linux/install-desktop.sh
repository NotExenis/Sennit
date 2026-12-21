#!/bin/sh
# Installs the desktop entry and icons for the current user so the taskbar, window switcher
# and application menu show the app's icon. The window system finds the icon by matching the
# window's app id ("claude-ide") to claude-ide.desktop, so this is needed for a build you run
# directly (an AppImage or a package does it for you).
#
#   packaging/linux/install-desktop.sh [path-to-binary]     # default: target/release/ui
#   packaging/linux/install-desktop.sh --uninstall
set -eu
here="$(cd "$(dirname "$0")/../.." && pwd)"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$apps/claude-ide.desktop"
  for s in 16 24 32 48 64 128 256 512; do rm -f "$icons/${s}x${s}/apps/claude-ide.png"; done
  echo "removed"; exit 0
fi

bin="${1:-$here/target/release/ui}"
[ -x "$bin" ] || { echo "no executable at $bin (build it first, or pass its path)" >&2; exit 1; }
bin="$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")"

mkdir -p "$apps"
sed "s|^Exec=.*|Exec=\"$bin\" %F|" "$here/packaging/linux/claude-ide.desktop" > "$apps/claude-ide.desktop"
for s in 16 24 32 48 64 128 256 512; do
  install -Dm644 "$here/packaging/icons/icon-$s.png" "$icons/${s}x${s}/apps/claude-ide.png"
done
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$icons" 2>/dev/null || true
command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 >/dev/null 2>&1 || true
echo "installed for $bin; restart the app to see the icon"
