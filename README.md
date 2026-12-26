# Folio

**Folio** is an ultra-lightweight, pure-Rust desktop fence, folder portal, and tabbed icon organizer for **Windows 10/11** and **Linux** — built directly on Win32 + Direct2D (Windows) and GTK3 + Cairo + Pango (Linux) with SQLite, **no Electron, no WebView, and near-zero idle CPU**.

## Highlights

- **Ultra-Lightweight Native Footprint:** Small native executable using minimal RAM and 0% idle CPU.
- **Tabbed Translucent Frames:** Group desktop icons, apps, files, and folders into resizable, roll-up frames with customizable frame tint colors, opacity, and per-tab accent colors.
- **Folder Portals:** Link any folder (e.g. `~/Projects`, `D:\Games`) as a live frame or tab without moving a single file, marked with a dedicated folder-portal icon.
- **In-Tab Folder Browsing:** Double-click folders inside a frame to drill in with clickable breadcrumb navigation (`Folders › Subfolder › ...`), `Backspace` / Mouse Back support, and one-click open in your default file manager.
- **Grid & Sortable Details List Views:** Switch any tab between icon Grid view and sortable Details List view (Name, Date modified, Type, Size).
- **Virtual Desktop Canvas:** Hides cluttered native desktop icons while running (and restores them cleanly on quit), includes **This PC / Computer** & **Recycle Bin / Trash**, supports Auto Arrange or Freehand placement, marquee drag-select, Ctrl/Shift multi-select, and drag-and-drop into folders or Trash.
- **Native OS Integration:**
  - **Windows:** Dark-themed native popup menus, real Windows Shell `IContextMenu`, `New >` submenu, `%APPDATA%\Folio\folio.db` & `icon_cache.bin`, and system tray.
  - **Linux:** Native GTK3 dark menus, `.desktop` app parsing & launching, FreeDesktop Trash (`gio`), `gsettings` desktop icon hiding/restoring (Cinnamon / GNOME / MATE), AppIndicator3 system tray, XDG autostart (`~/.config/autostart/folio.desktop`), and `~/.local/share/folio/folio.db` & `icon_cache.bin`.

## Download & Install

Grab the latest **`Folio-Setup.msi`** (or standalone **`folio.exe`**) from the [Releases](../../releases) page.

- **Per-user install** to `%LOCALAPPDATA%\Programs\Folio\folio.exe` (no administrator prompt required).
- Includes an optional **Start with Windows** feature during setup and a **Start with Windows** toggle in the system tray menu.

## Building from Source

### Windows
- Windows 10 / 11 (x64)
- Rust toolchain (`rustup` + MSVC build tools)
- WiX Toolset v3.14 (optional, only for building `Folio-Setup.msi`)

```powershell
cargo build --release
```
Output: `target\release\folio.exe`

```powershell
cd wix
candle.exe -arch x64 -ext WixUIExtension.dll -ext WixUtilExtension.dll -out Folio.wixobj Folio.wxs
light.exe -ext WixUIExtension.dll -ext WixUtilExtension.dll -sice:ICE61 -sice:ICE91 -out ..\Folio-Setup.msi Folio.wixobj
```

### Linux
Install GTK3 & Cairo/Pango development libraries (Debian / Ubuntu / Linux Mint):
```bash
sudo apt install libgtk-3-dev libcairo2-dev libpango1.0-dev libgdk-pixbuf-2.0-dev libayatana-appindicator3-1
```

Build and run:
```bash
cargo build --release
./target/release/folio
```

Optional flags:
- `--windowed` (or `FOLIO_WINDOWED=1`): run Folio inside a regular movable window instead of a desktop-layer overlay (useful for testing or Wayland compositors that restrict desktop-layer windows).

## License

MIT
