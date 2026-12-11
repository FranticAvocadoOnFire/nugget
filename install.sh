#!/bin/sh
# Install Nugget Software (user-local): binary, green-gem icon, and
# .desktop entry, so it shows up in launchers/docks as
# "Nugget Software" with the gem icon.
#
# Usage: ./install.sh [--no-build]
set -eu
cd "$(dirname "$0")"

if [ "${1:-}" != "--no-build" ]; then
    cargo build --release
fi
test -x target/release/nugget || { echo "target/release/nugget missing — run cargo build --release first" >&2; exit 1; }

install -Dm755 target/release/nugget "$HOME/.local/bin/nugget"
install -Dm644 assets/org.greennugget.Software.svg \
    "$HOME/.local/share/icons/hicolor/scalable/apps/org.greennugget.Software.svg"
install -Dm644 assets/org.greennugget.Software.desktop \
    "$HOME/.local/share/applications/org.greennugget.Software.desktop"

# Refresh caches so launchers pick the icon/entry up immediately.
command -v gtk-update-icon-cache >/dev/null 2>&1 && \
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
command -v update-desktop-database >/dev/null 2>&1 && \
    update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true

echo "Installed: ~/.local/bin/nugget + icon + desktop entry"
echo "Launch it from your app launcher as 'Nugget Software', or run: nugget"
