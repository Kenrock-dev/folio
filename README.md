# Folio

**Folio** is an ultra-lightweight, pure-Rust desktop fence, folder portal, and tabbed icon organizer for Windows 10/11 — built directly on Win32, Direct2D, DirectWrite, and SQLite with **no Electron, no WebView2, and near-zero idle CPU**.

## Highlights

- **Ultra-Lightweight Native Footprint:** Single ~1.8 MB executable using ~30–35 MB RAM and 0% idle CPU.
- **Tabbed Translucent Frames:** Group desktop icons, apps, files, and folders into resizable, roll-up frames with customizable frame tint colors, opacity, and per-tab accent colors.
- **Folder Portals:** Link any folder (e.g. `D:\Projects`, `D:\Games`) as a live frame or tab without moving a single file, marked with a dedicated folder-portal icon.
- **In-Tab Folder Browsing:** Double-click folders inside a frame to drill in with clickable Windows-style breadcrumb navigation (`Folders › Subfolder › ...`), `Backspace` / Mouse Back support, and one-click open in your default file explorer.
- **Grid & Sortable Details List Views:** Switch any tab between icon Grid view and sortable Details List view (Name, Date modified, Type, Size).
- **Virtual Desktop Canvas:** Hides cluttered native Windows desktop icons while running (and restores them cleanly on quit), includes **This PC** & **Recycle Bin**, supports Auto Arrange or Freehand placement, marquee drag-select, Ctrl/Shift multi-select, and drag-and-drop into folders or Recycle Bin.
- **Native Windows 11 Integration:**
  - Dark-themed native popup menus and real Windows Shell `IContextMenu` on files & icons.
  - Instant `New >` submenu with native Windows file-type icons (Folder, Shortcut, TXT, Word, Excel, PowerPoint, RTF, BMP, ZIP, Custom File) on both the desktop and inside frames.
  - Respects your registered default file explorer (e.g. Rusty Files, Files, or Windows Explorer).
  - Persistent disk icon cache (`%APPDATA%\Folio\icon_cache.bin`) for instant cold starts.
  - Local SQLite persistence (`%APPDATA%\Folio\folio.db`).

## Download & Install

Grab the latest **`Folio-Setup.msi`** (or standalone **`folio.exe`**) from the [Releases](../../releases) page.

- **Per-user install** to `%LOCALAPPDATA%\Programs\Folio\folio.exe` (no administrator prompt required).
- Includes an optional **Start with Windows** feature during setup and a **Start with Windows** toggle in the system tray menu.

## Building from Source

### Prerequisites
- Windows 10 / 11 (x64)
- Rust toolchain (`rustup` + MSVC build tools)
- WiX Toolset v3.14 (optional, only for building `Folio-Setup.msi`)

### Build `folio.exe`
```powershell
cargo build --release
```
Output: `target\release\folio.exe`

### Build `Folio-Setup.msi`
```powershell
cd wix
candle.exe -arch x64 -ext WixUIExtension.dll -ext WixUtilExtension.dll -out Folio.wixobj Folio.wxs
light.exe -ext WixUIExtension.dll -ext WixUtilExtension.dll -sice:ICE61 -sice:ICE91 -out ..\Folio-Setup.msi Folio.wixobj
```

## License

MIT
