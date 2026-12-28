use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetSystemMetrics, LoadIconW,
    LoadImageW, SetForegroundWindow, TrackPopupMenu, HICON, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, WM_APP,
};

use crate::model::AppSettings;
use crate::shell::to_wide_null;

pub const WM_TRAYICON: u32 = WM_APP + 1;
pub const WM_DESKTOP_CHANGED: u32 = WM_APP + 2;

pub const CMD_TRAY_NEW_FRAME: u32 = 1001;
pub const CMD_TRAY_LOCK: u32 = 1002;
pub const CMD_TRAY_HIDE: u32 = 1003;
pub const CMD_TRAY_AUTO_ARRANGE: u32 = 1004;
pub const CMD_TRAY_STARTUP: u32 = 1007;
pub const CMD_TRAY_TOGGLE_WIN_ICONS: u32 = 1005;
pub const CMD_TRAY_QUIT: u32 = 1006;
pub const CMD_TRAY_MAGIC_SORT: u32 = 1009;

fn load_tray_icon() -> HICON {
    unsafe {
        if let Ok(hmod) = GetModuleHandleW(None) {
            let hinst: HINSTANCE = hmod.into();
            let cx = GetSystemMetrics(SM_CXSMICON).max(16);
            let cy = GetSystemMetrics(SM_CYSMICON).max(16);
            // `winresource::set_icon` embeds the application icon as resource ID 1.
            if let Ok(handle) = LoadImageW(
                hinst,
                PCWSTR(1usize as *const u16),
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            ) {
                if !handle.is_invalid() {
                    return HICON(handle.0);
                }
            }
            if let Ok(icon) = LoadIconW(hinst, PCWSTR(1usize as *const u16)) {
                if !icon.is_invalid() {
                    return icon;
                }
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

pub fn add_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = load_tray_icon();
        let tip = to_wide_null("Folio");
        let n = tip.len().min(nid.szTip.len());
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

pub fn remove_tray_icon(hwnd: HWND) {
    unsafe {
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

pub fn show_tray_menu(hwnd: HWND, settings: &AppSettings) -> Option<u32> {
    unsafe {
        let hmenu = CreatePopupMenu().ok()?;
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_TRAY_NEW_FRAME as usize, w!("New Frame"));
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            CMD_TRAY_MAGIC_SORT as usize,
            w!("Magic Sort Desktop Icons"),
        );
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | if settings.locked { MF_CHECKED } else { Default::default() },
            CMD_TRAY_LOCK as usize,
            w!("Lock Layout"),
        );
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | if settings.hidden { MF_CHECKED } else { Default::default() },
            CMD_TRAY_HIDE as usize,
            w!("Hide All Frames & Icons"),
        );
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | if settings.auto_arrange { MF_CHECKED } else { Default::default() },
            CMD_TRAY_AUTO_ARRANGE as usize,
            w!("Auto Arrange Desktop Icons"),
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let startup_on = crate::shell::is_run_on_startup_enabled();
        let _ = AppendMenuW(
            hmenu,
            MF_STRING | if startup_on { MF_CHECKED } else { Default::default() },
            CMD_TRAY_STARTUP as usize,
            w!("Start with Windows"),
        );
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            CMD_TRAY_TOGGLE_WIN_ICONS as usize,
            w!("Toggle Windows Desktop Icons"),
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_TRAY_QUIT as usize, w!("Quit Folio"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            hmenu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(hmenu);
        if cmd.as_bool() {
            Some(cmd.0 as u32)
        } else {
            None
        }
    }
}
