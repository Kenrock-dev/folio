## Folio v0.2.0 — Native Linux Support + In-Frame Reordering & Sorting

### What's New

- **Native Linux Port (GTK3 + Cairo + Pango):**
  - Ultra-lightweight ~2 MB native Linux binary with zero Electron/WebView overhead and near-zero idle CPU.
  - Transparent desktop-layer overlay with automatic **Wayland `wlr-layer-shell`** bottom-layer support and **XWayland `_NET_WM_WINDOW_TYPE_DESKTOP`** fallback (Cinnamon, GNOME, KDE, XFCE, MATE, Sway, Hyprland).
  - Native `.desktop` application parsing & launching, GIO/IconTheme icon extraction with persistent disk cache (`~/.local/share/folio/icon_cache.bin`), FreeDesktop Trash integration, `gsettings` native desktop icon hide/restore, AppIndicator3 system tray, and XDG autostart (`~/.config/autostart/folio.desktop`).
  - Includes `install-linux.sh` for one-command per-user install (`~/.local/bin/folio`, Start Menu launcher, and Start on Login).
  - Optional `--windowed` flag (`FOLIO_WINDOWED=1`) to run inside a normal movable window.
- **In-Frame Drag-to-Reorder & `Sort By ›` Menu (Linux):**
  - Drag single or multi-selected items inside any frame tab to reposition them with a live insertion indicator bar (saved to SQLite).
  - Right-click any frame or tab → **Sort By ›** to sort in both Grid and Details views (Custom Order, Name A–Z / Z–A, Date Modified, Type, Size).
- **Hide/Show System Icons Toggle (Linux):**
  - Show or hide **Computer** and **Trash** icons anytime from the desktop right-click menu or system tray.

### Downloads

- **Windows (x64):**
  - `Folio-Setup.msi` — Per-user Windows installer (no admin prompt required)
  - `folio.exe` — Standalone portable Windows executable
- **Linux (x64):**
  - `folio-linux-x86_64.tar.gz` — Prebuilt Linux binary + `install-linux.sh` installer script

#### Quick Install on Linux
```bash
tar -xzf folio-linux-x86_64.tar.gz
cd folio-linux-x86_64
./install-linux.sh
```
*(Requires GTK3 runtime libraries: `libgtk-3-0`, `libcairo2`, `libpango-1.0-0`, `libgdk-pixbuf-2.0-0`, and optionally `libayatana-appindicator3-1` for the system tray.)*

### Windows Compatibility
Windows builds remain 100% native Win32 + Direct2D + DirectWrite with zero Linux dependencies and full backwards compatibility with existing `folio.db` databases.
