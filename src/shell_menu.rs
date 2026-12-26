use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, IContextMenu, IShellItem, SHCreateItemFromParsingName, SHGetFileInfoW,
    CMF_EXPLORE, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFOEX, SHFILEINFOW, SHGFI_ICON,
    SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, DrawIconEx, GetCursorPos,
    GetSystemMetrics, SetForegroundWindow, SetMenuItemInfoW, TrackPopupMenu, DI_NORMAL, HICON,
    HMENU, MENUITEMINFOW, MF_POPUP, MF_SEPARATOR, MF_STRING, MIIM_BITMAP, SM_CXSMICON,
    SM_CYSMICON, SW_SHOWNORMAL, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN,
};

use crate::shell::to_wide_null;

/// Enables Windows 10/11 native Dark/Light theme support for all Win32 popup menus
/// (both custom menus and `IContextMenu` shell menus) via `uxtheme.dll` ordinals 135 & 136.
pub fn enable_native_menu_theme() {
    type SetPreferredAppModeFn = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemesFn = unsafe extern "system" fn();
    const ALLOW_DARK: i32 = 1;

    unsafe {
        let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        if let Some(proc_135) = GetProcAddress(uxtheme, PCSTR(135usize as *const u8)) {
            let set_mode: SetPreferredAppModeFn = std::mem::transmute(proc_135);
            let _ = set_mode(ALLOW_DARK);
        }
        if let Some(proc_136) = GetProcAddress(uxtheme, PCSTR(136usize as *const u8)) {
            let flush: FlushMenuThemesFn = std::mem::transmute(proc_136);
            flush();
        }
    }
}

const SHELL_CMD_BASE: u32 = 100;
const SHELL_CMD_MAX: u32 = 0x7FFF;

pub enum ShellMenuResult {
    Custom(u32),
    ShellExecuted,
    Cancelled,
    Unavailable,
}

/// Displays the real native Windows Shell `IContextMenu` for `target_path` (including all
/// installed Windows 11 shell extensions: Open, Run as admin, Open with, Properties, Cut, Copy,
/// Delete, 7-Zip, etc.), optionally prepending custom DeskFrames menu items (IDs 1..99) at the top.
pub fn show_native_shell_context_menu(
    hwnd: HWND,
    target_path: &str,
    custom_top_items: &[(u32, &str)],
) -> ShellMenuResult {
    let trimmed = target_path.trim();
    if trimmed.is_empty() {
        return ShellMenuResult::Unavailable;
    }

    // Ensure local paths exist (virtual shell:::{...} parsing names are always valid)
    if !crate::shell::is_virtual_shell_target(trimmed) && !Path::new(trimmed).exists() {
        return ShellMenuResult::Unavailable;
    }

    let w_path = to_wide_null(trimmed);
    unsafe {
        let Ok(shell_item): Result<IShellItem, _> =
            SHCreateItemFromParsingName(PCWSTR(w_path.as_ptr()), None)
        else {
            return ShellMenuResult::Unavailable;
        };

        let Ok(ctx_menu): Result<IContextMenu, _> =
            shell_item.BindToHandler(None, &BHID_SFUIObject)
        else {
            return ShellMenuResult::Unavailable;
        };

        let Ok(hmenu) = CreatePopupMenu() else {
            return ShellMenuResult::Unavailable;
        };

        // Populate Windows' native shell menu items first starting at SHELL_CMD_BASE
        if ctx_menu
            .QueryContextMenu(
                hmenu,
                0,
                SHELL_CMD_BASE,
                SHELL_CMD_MAX,
                CMF_NORMAL | CMF_EXPLORE,
            )
            .is_err()
        {
            let _ = DestroyMenu(hmenu);
            return ShellMenuResult::Unavailable;
        }

        // Append DeskFrames custom actions at the bottom (cleanly separated) if any
        if !custom_top_items.is_empty() {
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            for &(id, label) in custom_top_items {
                let w_lbl = to_wide_null(label);
                let _ = AppendMenuW(hmenu, MF_STRING, id as usize, PCWSTR(w_lbl.as_ptr()));
            }
        }

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            hmenu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );

        let selected = if cmd.as_bool() { cmd.0 as u32 } else { 0 };
        let result = if selected == 0 {
            ShellMenuResult::Cancelled
        } else if selected < SHELL_CMD_BASE {
            ShellMenuResult::Custom(selected)
        } else {
            let verb_id = (selected - SHELL_CMD_BASE) as usize;
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_PTINVOKE,
                hwnd,
                lpVerb: PCSTR(verb_id as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: pt,
                ..Default::default()
            };
            let _ = ctx_menu.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const _);
            ShellMenuResult::ShellExecuted
        };

        let _ = DestroyMenu(hmenu);
        result
    }
}

thread_local! {
    static MENU_ICON_CACHE: RefCell<HashMap<String, isize>> = RefCell::new(HashMap::new());
}

/// Extracts a 32-bit premultiplied ARGB `HBITMAP` for a file extension or folder (cached)
/// so native Windows 11 dark menus display crisp icons next to menu items.
fn cached_shell_menu_bitmap(dummy_name: &str, is_dir: bool) -> Option<HBITMAP> {
    let key = format!("{}:{dummy_name}", if is_dir { "d" } else { "f" });
    if let Some(raw) = MENU_ICON_CACHE.with(|c| c.borrow().get(&key).copied()) {
        return if raw == 0 {
            None
        } else {
            Some(HBITMAP(raw as *mut c_void))
        };
    }

    let bmp = unsafe { create_shell_menu_bitmap(dummy_name, is_dir) };
    let raw = bmp.map(|b| b.0 as isize).unwrap_or(0);
    MENU_ICON_CACHE.with(|c| {
        c.borrow_mut().insert(key, raw);
    });
    bmp
}

unsafe fn create_shell_menu_bitmap(dummy_name: &str, is_dir: bool) -> Option<HBITMAP> {
    let w_name = to_wide_null(dummy_name);
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let mut sfi = SHFILEINFOW::default();
    let res = SHGetFileInfoW(
        PCWSTR(w_name.as_ptr()),
        attrs,
        Some(&mut sfi),
        std::mem::size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
    );
    if res == 0 || sfi.hIcon.is_invalid() {
        return None;
    }
    let hbmp = hicon_to_argb_bitmap(sfi.hIcon);
    let _ = DestroyIcon(sfi.hIcon);
    hbmp
}

unsafe fn hicon_to_argb_bitmap(hicon: HICON) -> Option<HBITMAP> {
    let cx = GetSystemMetrics(SM_CXSMICON).max(16);
    let cy = GetSystemMetrics(SM_CYSMICON).max(16);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: cx,
            biHeight: -cy, // top-down 32-bit BGRA
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let screen_dc = GetDC(HWND::default());
    let mem_dc = CreateCompatibleDC(screen_dc);
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok();
    ReleaseDC(HWND::default(), screen_dc);

    let Some(hbmp) = hbmp else {
        let _ = DeleteDC(mem_dc);
        return None;
    };
    if bits.is_null() {
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(mem_dc);
        return None;
    }

    let len = (cx * cy * 4) as usize;
    std::ptr::write_bytes(bits as *mut u8, 0, len);

    let old = SelectObject(mem_dc, HGDIOBJ(hbmp.0));
    let _ = DrawIconEx(mem_dc, 0, 0, hicon, cx, cy, 0, None, DI_NORMAL);
    SelectObject(mem_dc, old);
    let _ = DeleteDC(mem_dc);

    // Ensure premultiplied alpha for Windows 11 dark-mode menu compositing
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, len);
    let has_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
    if !has_alpha {
        for px in pixels.chunks_exact_mut(4) {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                px[3] = 255;
            }
        }
    }
    Some(hbmp)
}

pub unsafe fn set_menu_item_icon(hmenu: HMENU, cmd_id: u32, dummy_name: &str, is_dir: bool) {
    if let Some(hbmp) = cached_shell_menu_bitmap(dummy_name, is_dir) {
        let mii = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            hbmpItem: hbmp,
            ..Default::default()
        };
        let _ = SetMenuItemInfoW(hmenu, cmd_id, false, &mii);
    }
}

pub const CMD_NEW_FOLDER: u32 = 20;
pub const CMD_NEW_SHORTCUT: u32 = 21;
pub const CMD_NEW_TXT: u32 = 22;
pub const CMD_NEW_DOCX: u32 = 23;
pub const CMD_NEW_XLSX: u32 = 24;
pub const CMD_NEW_PPTX: u32 = 25;
pub const CMD_NEW_RTF: u32 = 26;
pub const CMD_NEW_BMP: u32 = 27;
pub const CMD_NEW_ZIP: u32 = 28;
pub const CMD_NEW_CUSTOM: u32 = 29;

/// Appends a Windows 11-style `New >` submenu with native shell file-type icons.
pub unsafe fn append_new_submenu(parent: HMENU) {
    let Ok(new_sub) = CreatePopupMenu() else {
        return;
    };
    let entries: &[(u32, &str, &str, bool)] = &[
        (CMD_NEW_FOLDER, "Folder", "folder", true),
        (CMD_NEW_SHORTCUT, "Shortcut...", "x.lnk", false),
        (0, "", "", false),
        (CMD_NEW_TXT, "Text Document (.txt)", "x.txt", false),
        (CMD_NEW_DOCX, "Microsoft Word Document (.docx)", "x.docx", false),
        (CMD_NEW_XLSX, "Microsoft Excel Worksheet (.xlsx)", "x.xlsx", false),
        (CMD_NEW_PPTX, "Microsoft PowerPoint Presentation (.pptx)", "x.pptx", false),
        (CMD_NEW_RTF, "Rich Text Document (.rtf)", "x.rtf", false),
        (CMD_NEW_BMP, "Bitmap Image (.bmp)", "x.bmp", false),
        (CMD_NEW_ZIP, "Compressed (zipped) Folder (.zip)", "x.zip", false),
        (0, "", "", false),
        (CMD_NEW_CUSTOM, "Custom File...", "x.file", false),
    ];

    for &(id, label, dummy, is_dir) in entries {
        if id == 0 {
            let _ = AppendMenuW(new_sub, MF_SEPARATOR, 0, PCWSTR::null());
        } else {
            let w_lbl = to_wide_null(label);
            let _ = AppendMenuW(new_sub, MF_STRING, id as usize, PCWSTR(w_lbl.as_ptr()));
            set_menu_item_icon(new_sub, id, dummy, is_dir);
        }
    }
    let _ = AppendMenuW(parent, MF_POPUP, new_sub.0 as usize, w!("New"));
}

/// Executes a `CMD_NEW_*` selection inside `target_dir` and returns the newly created path (if any).
pub fn execute_new_cmd(owner: HWND, cmd: u32, target_dir: &Path) -> Option<PathBuf> {
    match cmd {
        CMD_NEW_FOLDER => crate::shell::create_new_folder_in(target_dir),
        CMD_NEW_SHORTCUT => {
            crate::shell::launch_new_shortcut_wizard_in(target_dir);
            None
        }
        CMD_NEW_TXT => crate::shell::create_new_file_in(target_dir, "New Text Document", "txt", None),
        CMD_NEW_DOCX => crate::shell::create_new_file_in(
            target_dir,
            "New Microsoft Word Document",
            "docx",
            Some("WORD.DOCX"),
        ),
        CMD_NEW_XLSX => crate::shell::create_new_file_in(
            target_dir,
            "New Microsoft Excel Worksheet",
            "xlsx",
            Some("EXCEL12.XLSX"),
        ),
        CMD_NEW_PPTX => crate::shell::create_new_file_in(
            target_dir,
            "New Microsoft PowerPoint Presentation",
            "pptx",
            Some("POWERPOINT.PPTX"),
        ),
        CMD_NEW_RTF => {
            crate::shell::create_new_file_in(target_dir, "New Rich Text Document", "rtf", None)
        }
        CMD_NEW_BMP => crate::shell::create_new_file_in(target_dir, "New Bitmap Image", "bmp", None),
        CMD_NEW_ZIP => crate::shell::create_new_file_in(
            target_dir,
            "New Compressed (zipped) Folder",
            "zip",
            None,
        ),
        CMD_NEW_CUSTOM => {
            let name = crate::rename_dialog::prompt_rename(owner, "New File", "untitled.txt")?;
            crate::shell::create_new_file_exact_in(target_dir, &name)
        }
        _ => None,
    }
}
