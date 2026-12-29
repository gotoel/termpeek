#!/usr/bin/env bash
# Builds Termpeek and installs it for the current user on Linux with Nix:
# app menu entry, desktop icon, and a copy of the binary under ~/.local/opt/termpeek
# (so later builds in this folder do not touch the installed one).
# Termpeek is offered for ssh:// links; which app opens them stays your choice.
# Run it again to update. Settings and sessions are not touched.
#   scripts/install-desktop.sh            build and install
#   scripts/install-desktop.sh --remove   remove what this script installed
set -euo pipefail
cd "$(dirname "$0")/.."

dest="$HOME/.local/opt/termpeek"
menu="${XDG_DATA_HOME:-$HOME/.local/share}/applications/termpeek.desktop"
desktop="$(xdg-user-dir DESKTOP 2>/dev/null || echo "$HOME/Desktop")/termpeek.desktop"

if [[ "${1:-}" == "--remove" ]]; then
  rm -f "$menu" "$desktop" "$dest"/{termpeek-app,termpeek,icon.png,nix-deps}
  rmdir "$dest" 2>/dev/null || true
  echo "Removed. Your sessions and settings are kept."
  exit 0
fi

nix-shell --run "cargo tauri build --no-bundle"
mkdir -p "$dest" "$(dirname "$menu")"
# A GC root for the libraries the binary links to: nix-collect-garbage would delete them otherwise.
nix-build shell.nix -A inputDerivation -o "$dest/nix-deps" >/dev/null
schemas="$(nix-shell --run 'printf %s "$GSETTINGS_SCHEMAS_PATH"')"

# Install by rename, so a running copy is not disturbed.
install -m755 target/release/termpeek "$dest/termpeek-app.new"
mv -f "$dest/termpeek-app.new" "$dest/termpeek-app"
install -m644 src-tauri/icons/icon.png "$dest/icon.png"

cat > "$dest/termpeek" <<WRAP
#!/bin/sh
# GTK file dialogs need these schemas; same WebKit setting as shell.nix.
export XDG_DATA_DIRS="$schemas:\${XDG_DATA_DIRS:-/run/current-system/sw/share}"
export WEBKIT_DISABLE_DMABUF_RENDERER=1
exec "$dest/termpeek-app" "\$@"
WRAP
chmod 755 "$dest/termpeek"

cat > "$menu" <<ENTRY
[Desktop Entry]
Type=Application
Name=Termpeek
Comment=SSH client
Exec="$dest/termpeek" %u
MimeType=x-scheme-handler/ssh;
Icon=$dest/icon.png
Terminal=false
Categories=Network;RemoteAccess;
StartupWMClass=termpeek-app
ENTRY
[[ -d "$(dirname "$desktop")" ]] && install -m755 "$menu" "$desktop"
echo "Installed. Termpeek is in the app menu and on the desktop."
