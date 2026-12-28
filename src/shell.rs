use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local};
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, FOLDERID_Desktop, FOLDERID_PublicDesktop, IFileOpenDialog, IShellLinkW,
    SHEmptyRecycleBinW, SHFileOperationW, SHGetKnownFolderPath, SHQueryRecycleBinW, ShellExecuteW,
    ShellLink, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FOF_SILENT,
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FO_DELETE, FO_MOVE, KF_FLAG_DEFAULT,
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHFILEOPSTRUCTW, SHQUERYRBINFO,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetShellWindow, IsWindowVisible, SendMessageW, SW_SHOWNORMAL, WM_COMMAND,
};

use crate::model::{DesktopIcon, FenceItem, FileMeta, ItemKind};

pub const SHELL_THIS_PC: &str = "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
pub const SHELL_RECYCLE_BIN: &str = "shell:::{645FF040-5081-101B-9F08-00AA002F954E}";

const CMD_TOGGLE_DESKTOP_ICONS: usize = 0x7402;
static HID_NATIVE_ICONS: AtomicBool = AtomicBool::new(false);

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim().trim_start_matches(r"\\?\");
    trimmed.replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase()
}

pub fn is_virtual_shell_target(target: &str) -> bool {
    let t = target.trim();
    t.eq_ignore_ascii_case(SHELL_THIS_PC) || t.eq_ignore_ascii_case(SHELL_RECYCLE_BIN)
}

fn find_shelldll_defview() -> Option<HWND> {
    unsafe {
        let progman = GetShellWindow();
        if !progman.is_invalid() && !progman.0.is_null() {
            if let Ok(dv) = FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), None) {
                if !dv.is_invalid() && !dv.0.is_null() {
                    return Some(dv);
                }
            }
        }
        let mut worker =
            FindWindowExW(HWND::default(), HWND::default(), w!("WorkerW"), None).unwrap_or_default();
        let mut steps = 0;
        while !worker.is_invalid() && !worker.0.is_null() && steps < 128 {
            if let Ok(dv) = FindWindowExW(worker, HWND::default(), w!("SHELLDLL_DefView"), None) {
                if !dv.is_invalid() && !dv.0.is_null() {
                    return Some(dv);
                }
            }
            worker =
                FindWindowExW(HWND::default(), worker, w!("WorkerW"), None).unwrap_or_default();
            steps += 1;
        }
    }
    None
}

pub fn are_native_desktop_icons_visible() -> Option<bool> {
    let dv = find_shelldll_defview()?;
    unsafe {
        let lv = FindWindowExW(dv, HWND::default(), w!("SysListView32"), None).ok()?;
        if lv.is_invalid() || lv.0.is_null() {
            return None;
        }
        Some(IsWindowVisible(lv).as_bool())
    }
}

pub fn set_native_desktop_icons_visible(visible: bool) {
    let Some(dv) = find_shelldll_defview() else {
        return;
    };
    let Some(curr) = are_native_desktop_icons_visible() else {
        return;
    };
    if curr == visible {
        return;
    }
    unsafe {
        let _ = SendMessageW(dv, WM_COMMAND, WPARAM(CMD_TOGGLE_DESKTOP_ICONS), LPARAM(0));
    }
    HID_NATIVE_ICONS.store(!visible, Ordering::SeqCst);
}

pub fn restore_native_desktop_icons_if_hidden() {
    if HID_NATIVE_ICONS.swap(false, Ordering::SeqCst) {
        set_native_desktop_icons_visible(true);
    }
}

fn resolve_known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const c_void));
        s.map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

pub fn desktop_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(u) = resolve_known_folder(&FOLDERID_Desktop) {
        dirs.push(u);
    }
    if let Some(p) = resolve_known_folder(&FOLDERID_PublicDesktop) {
        if !dirs
            .iter()
            .any(|d| normalize_path_key(d) == normalize_path_key(&p))
        {
            dirs.push(p);
        }
    }
    dirs
}

pub fn classify_path(path: &Path) -> (ItemKind, String) {
    let raw = path.to_string_lossy();
    if raw.eq_ignore_ascii_case(SHELL_THIS_PC) {
        return (ItemKind::System, "This PC".into());
    }
    if raw.eq_ignore_ascii_case(SHELL_RECYCLE_BIN) {
        return (ItemKind::System, "Recycle Bin".into());
    }
    if path.is_dir() {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Folder")
            .to_string();
        return (ItemKind::Folder, name);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if matches!(ext.as_deref(), Some("lnk") | Some("url")) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Shortcut")
            .to_string();
        return (ItemKind::Shortcut, stem);
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("File")
        .to_string();
    (ItemKind::File, name)
}

fn is_ignored_entry(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    if lower == "desktop.ini" || lower == "thumbs.db" || lower.starts_with("~$") {
        return true;
    }
    let wide = to_wide_null(&path.to_string_lossy());
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0
}

pub fn scan_desktop_icons(
    fenced_keys: &HashSet<String>,
    saved_positions: &HashMap<String, (f32, f32)>,
    auto_arrange: bool,
    work_x: f32,
    work_y: f32,
    work_h: f32,
) -> Vec<DesktopIcon> {
    struct Raw {
        id: String,
        kind: ItemKind,
        label: String,
        target_path: String,
        is_system: bool,
        is_recycle_bin: bool,
    }

    let mut entries = Vec::new();
    let mut seen = HashSet::new();

    for (target, label, is_rb) in [
        (SHELL_THIS_PC, "This PC", false),
        (SHELL_RECYCLE_BIN, "Recycle Bin", true),
    ] {
        let id = normalize_path_key(Path::new(target));
        if !fenced_keys.contains(&id) && seen.insert(id.clone()) {
            entries.push(Raw {
                id,
                kind: ItemKind::System,
                label: label.into(),
                target_path: target.into(),
                is_system: true,
                is_recycle_bin: is_rb,
            });
        }
    }

    let mut fs_entries = Vec::new();
    for dir in desktop_directories() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if is_ignored_entry(&path) {
                continue;
            }
            let id = normalize_path_key(&path);
            if fenced_keys.contains(&id) || !seen.insert(id.clone()) {
                continue;
            }
            let (kind, label) = classify_path(&path);
            fs_entries.push(Raw {
                id,
                kind,
                label,
                target_path: path.to_string_lossy().to_string(),
                is_system: false,
                is_recycle_bin: false,
            });
        }
    }

    fs_entries.sort_by(|a, b| {
        let ad = a.kind == ItemKind::Folder;
        let bd = b.kind == ItemKind::Folder;
        bd.cmp(&ad)
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
    });
    entries.extend(fs_entries);

    let cell_w = 88.0f32;
    let cell_h = 96.0f32;
    let margin = 16.0f32;
    let max_rows = (((work_h - margin * 2.0) / cell_h).floor() as i32).max(1);

    let mut occupied: HashSet<(i32, i32)> = HashSet::new();
    if !auto_arrange {
        for e in &entries {
            if let Some(&(sx, sy)) = saved_positions.get(&e.id) {
                let col = ((sx - (work_x + margin)) / cell_w).round() as i32;
                let row = ((sy - (work_y + margin)) / cell_h).round() as i32;
                occupied.insert((col, row));
            }
        }
    }

    let mut next_col = 0i32;
    let mut next_row = 0i32;
    let mut alloc = || -> (f32, f32) {
        while occupied.contains(&(next_col, next_row)) {
            next_row += 1;
            if next_row >= max_rows {
                next_row = 0;
                next_col += 1;
            }
        }
        occupied.insert((next_col, next_row));
        let x = work_x + margin + (next_col as f32) * cell_w;
        let y = work_y + margin + (next_row as f32) * cell_h;
        next_row += 1;
        if next_row >= max_rows {
            next_row = 0;
            next_col += 1;
        }
        (x, y)
    };

    entries
        .into_iter()
        .map(|e| {
            let (x, y) = if auto_arrange {
                alloc()
            } else {
                saved_positions.get(&e.id).copied().unwrap_or_else(&mut alloc)
            };
            DesktopIcon {
                id: e.id,
                kind: e.kind,
                label: e.label,
                target_path: e.target_path,
                x,
                y,
                is_system: e.is_system,
                is_recycle_bin: e.is_recycle_bin,
            }
        })
        .collect()
}

pub fn launch_target(target_path: &str) {
    let trimmed = target_path.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    // Run ShellExecuteW on a worker thread so it never pumps messages re-entrantly into wnd_proc.
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let w_target = to_wide_null(&trimmed);
        if is_virtual_shell_target(&trimmed) {
            // Invoke the shell namespace target directly so Windows uses the user's registered
            // default file manager (e.g. Rusty Files, Files, Directory Opus) instead of forcing explorer.exe.
            let res = ShellExecuteW(
                HWND::default(),
                w!("open"),
                PCWSTR(w_target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            // Fallback to explorer.exe only if ShellExecuteW failed (<= 32)
            if (res.0 as isize) <= 32 {
                let _ = ShellExecuteW(
                    HWND::default(),
                    w!("open"),
                    w!("explorer.exe"),
                    PCWSTR(w_target.as_ptr()),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
            }
        } else {
            let dir = Path::new(&trimmed)
                .parent()
                .and_then(|p| p.to_str())
                .map(to_wide_null);
            let dir_ptr = dir
                .as_ref()
                .map(|v| PCWSTR(v.as_ptr()))
                .unwrap_or_else(PCWSTR::null);
            let _ = ShellExecuteW(
                HWND::default(),
                w!("open"),
                PCWSTR(w_target.as_ptr()),
                PCWSTR::null(),
                dir_ptr,
                SW_SHOWNORMAL,
            );
        }
        windows::Win32::System::Com::CoUninitialize();
    });
}

pub fn open_file_location(target_path: &str) {
    let trimmed = target_path.trim().to_string();
    if trimmed.is_empty() || is_virtual_shell_target(&trimmed) {
        return;
    }
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        if let Some(parent) = Path::new(&trimmed).parent().and_then(|p| p.to_str()) {
            // Open the parent folder via ShellExecuteW so Windows launches the user's default file explorer.
            let w_parent = to_wide_null(parent);
            let res = ShellExecuteW(
                HWND::default(),
                w!("open"),
                PCWSTR(w_parent.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if (res.0 as isize) <= 32 {
                let args = format!("/select,\"{trimmed}\"");
                let w_args = to_wide_null(&args);
                let _ = ShellExecuteW(
                    HWND::default(),
                    w!("open"),
                    w!("explorer.exe"),
                    PCWSTR(w_args.as_ptr()),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
            }
        }
        windows::Win32::System::Com::CoUninitialize();
    });
}

pub fn delete_to_recycle_bin(target_path: &str) -> bool {
    let trimmed = target_path.trim();
    if trimmed.is_empty() || is_virtual_shell_target(trimmed) {
        return false;
    }
    let path = Path::new(trimmed);
    if !path.exists() || path.parent().is_none() {
        return false;
    }
    let mut double_null: Vec<u16> = trimmed.encode_utf16().collect();
    double_null.push(0);
    double_null.push(0);
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(double_null.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: flags.0 as u16,
        fAnyOperationsAborted: false.into(),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

pub fn move_path_into_folder(src_path: &str, dest_folder: &str) -> bool {
    let src = src_path.trim();
    let dst = dest_folder.trim();
    if src.is_empty()
        || dst.is_empty()
        || is_virtual_shell_target(src)
        || is_virtual_shell_target(dst)
    {
        return false;
    }
    let src_p = Path::new(src);
    let dst_p = Path::new(dst);
    if !src_p.exists() || !dst_p.is_dir() {
        return false;
    }
    // Prevent moving a folder into itself or one of its descendants
    let src_key = normalize_path_key(src_p);
    let dst_key = normalize_path_key(dst_p);
    if src_key == dst_key || dst_key.starts_with(&format!("{src_key}\\")) {
        return false;
    }
    // If already in dest_folder, nothing to do
    if let Some(parent) = src_p.parent() {
        if normalize_path_key(parent) == dst_key {
            return false;
        }
    }

    let mut from_buf: Vec<u16> = src.encode_utf16().collect();
    from_buf.push(0);
    from_buf.push(0);

    let mut to_buf: Vec<u16> = dst.encode_utf16().collect();
    to_buf.push(0);
    to_buf.push(0);

    let flags =
        FOF_ALLOWUNDO | FOF_RENAMEONCOLLISION | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_MOVE,
        pFrom: PCWSTR(from_buf.as_ptr()),
        pTo: PCWSTR(to_buf.as_ptr()),
        fFlags: flags.0 as u16,
        fAnyOperationsAborted: false.into(),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

pub fn empty_recycle_bin() {
    unsafe {
        let _ = SHEmptyRecycleBinW(
            HWND::default(),
            PCWSTR::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        );
    }
}

pub fn is_recycle_bin_empty() -> bool {
    unsafe {
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        if SHQueryRecycleBinW(PCWSTR::null(), &mut info).is_ok() {
            info.i64NumItems == 0
        } else {
            true
        }
    }
}

pub fn create_new_folder_in(dir: &Path) -> Option<PathBuf> {
    let mut candidate = dir.join("New Folder");
    let mut n = 2u32;
    while candidate.exists() && n < 500 {
        candidate = dir.join(format!("New Folder ({n})"));
        n += 1;
    }
    std::fs::create_dir(&candidate).ok()?;
    Some(candidate)
}

pub fn create_new_file_in(
    dir: &Path,
    base_name: &str,
    ext: &str,
    template_name: Option<&str>,
) -> Option<PathBuf> {
    let clean_ext = ext.trim_start_matches('.');
    let mut candidate = dir.join(format!("{base_name}.{clean_ext}"));
    let mut n = 2u32;
    while candidate.exists() && n < 500 {
        candidate = dir.join(format!("{base_name} ({n}).{clean_ext}"));
        n += 1;
    }

    if clean_ext.eq_ignore_ascii_case("zip") {
        let empty_zip: [u8; 22] = [
            0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        std::fs::write(&candidate, empty_zip).ok()?;
        return Some(candidate);
    }

    if let Some(tpl) = template_name {
        let search_dirs = [
            r"C:\Program Files\Microsoft Office\root\vfs\Windows\ShellNew",
            r"C:\Program Files (x86)\Microsoft Office\root\vfs\Windows\ShellNew",
            r"C:\Windows\ShellNew",
        ];
        for sd in search_dirs {
            let tpl_path = Path::new(sd).join(tpl);
            if tpl_path.is_file() && std::fs::copy(&tpl_path, &candidate).is_ok() {
                return Some(candidate);
            }
        }
    }

    std::fs::write(&candidate, b"").ok()?;
    Some(candidate)
}

pub fn create_new_file_exact_in(dir: &Path, file_name: &str) -> Option<PathBuf> {
    let trimmed = file_name.trim();
    if trimmed.is_empty()
        || trimmed.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
    {
        return None;
    }
    let mut candidate = dir.join(trimmed);
    if candidate.exists() {
        let stem = candidate
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(trimmed)
            .to_string();
        let ext = candidate
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());
        let mut n = 2u32;
        while candidate.exists() && n < 500 {
            let next = match ext.as_deref() {
                Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
                _ => format!("{stem} ({n})"),
            };
            candidate = dir.join(next);
            n += 1;
        }
    }
    std::fs::write(&candidate, b"").ok()?;
    Some(candidate)
}

pub fn launch_new_shortcut_wizard_in(dir: &Path) {
    let dir_str = dir.to_string_lossy().to_string();
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let args = format!("appwiz.cpl,NewLinkHere {dir_str}");
        let w_args = to_wide_null(&args);
        let _ = ShellExecuteW(
            HWND::default(),
            w!("open"),
            w!("rundll32.exe"),
            PCWSTR(w_args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        windows::Win32::System::Com::CoUninitialize();
    });
}

pub fn primary_desktop_dir() -> Option<PathBuf> {
    resolve_known_folder(&FOLDERID_Desktop)
}

pub fn open_windows_settings(uri: &str) {
    let owned = uri.trim().to_string();
    std::thread::spawn(move || unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let w_uri = to_wide_null(&owned);
        let _ = ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(w_uri.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        windows::Win32::System::Com::CoUninitialize();
    });
}

/// Scans a directory on disk into live `FenceItem` entries (folders first, then files alphabetically).
pub fn scan_folder_entries(tab_id: &str, dir: &Path) -> Vec<FenceItem> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<FenceItem> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if is_ignored_entry(&path) {
            continue;
        }
        let (kind, label) = classify_path(&path);
        let target_path = path.to_string_lossy().to_string();
        let id = format!("browse::{}", normalize_path_key(&path));
        entries.push(FenceItem {
            id,
            tab_id: tab_id.to_string(),
            kind,
            label,
            target_path,
            position: 0,
        });
    }
    entries.sort_by(|a, b| {
        let ad = a.kind == ItemKind::Folder;
        let bd = b.kind == ItemKind::Folder;
        bd.cmp(&ad)
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
    });
    for (idx, item) in entries.iter_mut().enumerate() {
        item.position = idx as i32;
    }
    entries
}

/// Opens the modern Windows 11 folder picker dialog and returns the selected directory path.
/// Opened unowned (`HWND::default()`) so closing the modal dialog never raises or activates
/// the full-screen desktop overlay above the Windows taskbar.
pub fn pick_folder_dialog(_owner: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        let w_title = to_wide_null(title);
        let _ = dialog.SetTitle(PCWSTR(w_title.as_ptr()));
        if dialog.Show(HWND::default()).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const c_void));
        s.map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

fn startup_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup")
            .join("Folio.lnk"),
    )
}

pub fn is_run_on_startup_enabled() -> bool {
    let has_task = Path::new(r"C:\Windows\System32\Tasks\Folio").exists();
    let has_lnk = startup_shortcut_path()
        .map(|p| p.exists())
        .unwrap_or(false);
    has_task || has_lnk
}

pub fn set_run_on_startup(enabled: bool) -> bool {
    let Some(lnk_path) = startup_shortcut_path() else {
        return false;
    };
    if !enabled {
        let _ = std::fs::remove_file(&lnk_path);
        return true;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let work_dir = exe
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let w_exe = to_wide_null(&exe.to_string_lossy());
    let w_dir = to_wide_null(&work_dir.to_string_lossy());
    let w_desc = to_wide_null("Folio Desktop Organizer");
    let w_lnk = to_wide_null(&lnk_path.to_string_lossy());

    unsafe {
        let Ok(link): Result<IShellLinkW, _> =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return false;
        };
        let _ = link.SetPath(PCWSTR(w_exe.as_ptr()));
        let _ = link.SetWorkingDirectory(PCWSTR(w_dir.as_ptr()));
        let _ = link.SetDescription(PCWSTR(w_desc.as_ptr()));
        let Ok(pf): Result<IPersistFile, _> = link.cast() else {
            return false;
        };
        pf.Save(PCWSTR(w_lnk.as_ptr()), true).is_ok()
    }
}

pub fn stat_file_meta(target_path: &str) -> FileMeta {
    if is_virtual_shell_target(target_path) {
        return FileMeta {
            modified_str: String::new(),
            modified_ts: 0,
            type_label: "System Folder".into(),
            size_str: String::new(),
            size_bytes: None,
        };
    }
    let path = Path::new(target_path);
    let Ok(meta) = std::fs::metadata(path) else {
        return FileMeta {
            modified_str: String::new(),
            modified_ts: 0,
            type_label: "File".into(),
            size_str: String::new(),
            size_bytes: None,
        };
    };
    let is_dir = meta.is_dir();
    let modified_ts = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let modified_str = if modified_ts > 0 {
        DateTime::from_timestamp(modified_ts, 0)
            .map(|dt| {
                let local: DateTime<Local> = dt.into();
                local.format("%-m/%-d/%Y %-I:%M %p").to_string()
            })
            .unwrap_or_default()
    } else {
        String::new()
    };

    let type_label = if is_dir {
        "File folder".into()
    } else {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
        {
            Some("exe") | Some("msi") => "Application".into(),
            Some("lnk") => "Shortcut".into(),
            Some("url") => "Internet Shortcut".into(),
            Some("pdf") => "PDF Document".into(),
            Some("txt") | Some("md") => "Text Document".into(),
            Some("png") => "PNG Image".into(),
            Some("jpg") | Some("jpeg") => "JPEG Image".into(),
            Some("zip") | Some("7z") | Some("rar") => "Archive".into(),
            Some(ext) if !ext.is_empty() => format!("{} File", ext.to_ascii_uppercase()),
            _ => "File".into(),
        }
    };

    let size_bytes = if is_dir { None } else { Some(meta.len()) };
    let size_str = if is_dir {
        String::new()
    } else {
        let b = meta.len() as f64;
        if b < 1024.0 {
            format!("{} B", meta.len())
        } else if b < 1024.0 * 1024.0 {
            let kb = b / 1024.0;
            if kb >= 100.0 {
                format!("{:.0} KB", kb)
            } else {
                format!("{:.1} KB", kb)
            }
        } else if b < 1024.0 * 1024.0 * 1024.0 {
            let mb = b / (1024.0 * 1024.0);
            if mb >= 100.0 {
                format!("{:.0} MB", mb)
            } else {
                format!("{:.1} MB", mb)
            }
        } else {
            let gb = b / (1024.0 * 1024.0 * 1024.0);
            format!("{:.1} GB", gb)
        }
    };

    FileMeta {
        modified_str,
        modified_ts,
        type_label,
        size_str,
        size_bytes,
    }
}
