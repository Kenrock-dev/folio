## Folio v0.2.2 — Windows & Linux Feature Parity + Quality-of-Life Fixes

### What's New

- **Stacked Frame Roll-Up Auto-Reflow (Windows & Linux):**
  - Rolling up or expanding a frame now automatically shifts any frames stacked underneath it in the same column up or down by the exact height difference, preserving your spacing with zero overlap.
- **In-Frame Drag-to-Reorder & `Sort By ›` Menu (Windows & Linux):**
  - Full Windows parity with Linux: drag single or multi-selected items inside any frame tab (Grid or Details view) to reposition them (saved to SQLite), or right-click any frame/tab → **Sort By ›** (Custom Order, Name A–Z / Z–A, Date Modified, Type, Size).
- **Automatic Pruning of Deleted Frame Items (Windows & Linux):**
  - Files or folders deleted externally (via File Explorer, Rusty Files, or native Shell context menu) now vanish from frames automatically without leaving stale entries, while keeping items on unplugged external drives safe.
- **Live Recycle Bin Icon Sync (Windows):**
  - The Recycle Bin icon is no longer stuck on a stale disk-cached bitmap and now automatically updates between empty and full via a lightweight `SHQueryRecycleBinW` check (0% idle CPU).
- **Magic Sort (Windows & Linux):**
  - One-click **Magic Sort** for organizing desktop icons into default **Files and Folders** / **Workspace** frames.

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
