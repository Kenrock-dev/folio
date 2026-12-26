#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ -x "$SCRIPT_DIR/folio" ]]; then
    BIN_SRC="$SCRIPT_DIR/folio"
elif [[ -x "$SCRIPT_DIR/target/release/folio" ]]; then
    BIN_SRC="$SCRIPT_DIR/target/release/folio"
else
    BIN_SRC="$SCRIPT_DIR/target/release/folio"
    echo "Release binary not found — building from source..."
    cargo build --release --manifest-path "$SCRIPT_DIR/Cargo.toml"
fi

BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
AUTOSTART_DIR="$HOME/.config/autostart"

mkdir -p "$BIN_DIR" "$APP_DIR" "$AUTOSTART_DIR"

# Install binary (replace atomically so a running instance won't cause ETXTBSY)
cp "$BIN_SRC" "$BIN_DIR/folio.new"
chmod +x "$BIN_DIR/folio.new"
mv -f "$BIN_DIR/folio.new" "$BIN_DIR/folio"

# Install application menu entry
cat > "$APP_DIR/folio.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Folio
Comment=Ultra-lightweight desktop organizer with tabbed frames and folder portals
Exec="$BIN_DIR/folio"
Icon=folder
Terminal=false
Categories=Utility;DesktopSettings;
StartupNotify=false
EOF

# Enable autostart on login
cat > "$AUTOSTART_DIR/folio.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Folio
Comment=Folio Desktop Organizer
Exec="$BIN_DIR/folio"
Icon=folder
Terminal=false
X-GNOME-Autostart-enabled=true
EOF

echo "Installed Folio to $BIN_DIR/folio"
echo "Application menu entry: $APP_DIR/folio.desktop"
echo "Autostart entry:        $AUTOSTART_DIR/folio.desktop"
