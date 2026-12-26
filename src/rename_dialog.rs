use std::cell::RefCell;
use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWCP_ROUND, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, RoundRect, SelectObject, SetBkColor, SetBkMode, SetTextColor, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, RegisterClassW, SendMessageW, ShowWindow,
    TranslateMessage, BS_OWNERDRAW, ES_AUTOHSCROLL, HMENU, MSG, SW_SHOW, WINDOW_STYLE, WM_CLOSE,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_DRAWITEM, WM_KEYDOWN, WM_PAINT, WM_SETFONT, WNDCLASSW,
    WS_CAPTION, WS_CHILD, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::shell::to_wide_null;

const ID_EDIT: usize = 101;
const ID_OK: usize = 102;
const ID_CANCEL: usize = 103;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETMARGINS: u32 = 0x00D3;
const EC_LEFTMARGIN: usize = 0x0001;
const EC_RIGHTMARGIN: usize = 0x0002;

// Windows 11 Dark Fluent palette (COLORREF = 0x00BBGGRR)
const COL_BG: u32 = 0x00202020;
const COL_EDIT_BG: u32 = 0x002D2D2D;
const COL_EDIT_BORDER: u32 = 0x00FF8C4F; // #4F8CFF accent
const COL_TEXT: u32 = 0x00F5F5F5;
const COL_BTN_PRIMARY: u32 = 0x00FF8C4F; // #4F8CFF
const COL_BTN_PRIMARY_PRESSED: u32 = 0x00E07035;
const COL_BTN_SECONDARY: u32 = 0x00333333;
const COL_BTN_SECONDARY_BORDER: u32 = 0x004A4A4A;

#[repr(C)]
struct DrawItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_action: u32,
    item_state: u32,
    hwnd_item: HWND,
    hdc: HDC,
    rc_item: RECT,
    item_data: usize,
}

const ODS_SELECTED: u32 = 0x0001;

struct DialogState {
    edit_hwnd: HWND,
    bg_brush: HBRUSH,
    edit_brush: HBRUSH,
    font_regular: HFONT,
    font_semibold: HFONT,
    result: Option<String>,
    done: bool,
}

thread_local! {
    static DLG: RefCell<Option<DialogState>> = const { RefCell::new(None) };
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe extern "system" fn dlg_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            DLG.with(|c| {
                if let Some(st) = c.borrow().as_ref() {
                    let _ = FillRect(hdc, &ps.rcPaint, st.bg_brush);
                }
            });
            // Draw crisp Windows 11 Fluent dark rounded input frame + accent bottom line
            let br = CreateSolidBrush(COLORREF(COL_EDIT_BG));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(COL_BTN_SECONDARY_BORDER));
            let old_br = SelectObject(hdc, HGDIOBJ(br.0));
            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
            let _ = RoundRect(hdc, 14, 14, 310, 48, 8, 8);
            let _ = SelectObject(hdc, old_br);
            let _ = SelectObject(hdc, old_pen);
            let _ = DeleteObject(HGDIOBJ(br.0));
            let _ = DeleteObject(HGDIOBJ(pen.0));

            let accent_br = CreateSolidBrush(COLORREF(COL_EDIT_BORDER));
            let accent_rc = RECT {
                left: 17,
                top: 46,
                right: 307,
                bottom: 48,
            };
            let _ = FillRect(hdc, &accent_rc, accent_br);
            let _ = DeleteObject(HGDIOBJ(accent_br.0));

            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            SetTextColor(hdc, COLORREF(COL_TEXT));
            SetBkColor(hdc, COLORREF(COL_EDIT_BG));
            let brush = DLG.with(|c| c.borrow().as_ref().map(|s| s.edit_brush));
            if let Some(b) = brush {
                return LRESULT(b.0 as isize);
            }
        }
        WM_DRAWITEM => {
            if lparam.0 != 0 {
                let dis = &*(lparam.0 as *const DrawItemStruct);
                let is_ok = dis.ctl_id == ID_OK as u32;
                let pressed = (dis.item_state & ODS_SELECTED) != 0;

                let (fill_col, border_col, label) = if is_ok {
                    (
                        if pressed {
                            COL_BTN_PRIMARY_PRESSED
                        } else {
                            COL_BTN_PRIMARY
                        },
                        COL_BTN_PRIMARY,
                        "Save",
                    )
                } else {
                    (
                        if pressed { 0x002A2A2A } else { COL_BTN_SECONDARY },
                        COL_BTN_SECONDARY_BORDER,
                        "Cancel",
                    )
                };

                // Paint dialog background behind rounded corners
                DLG.with(|c| {
                    if let Some(st) = c.borrow().as_ref() {
                        let _ = FillRect(dis.hdc, &dis.rc_item, st.bg_brush);
                    }
                });

                let br = CreateSolidBrush(COLORREF(fill_col));
                let pen = CreatePen(PS_SOLID, 1, COLORREF(border_col));
                let old_br = SelectObject(dis.hdc, HGDIOBJ(br.0));
                let old_pen = SelectObject(dis.hdc, HGDIOBJ(pen.0));
                let _ = RoundRect(
                    dis.hdc,
                    dis.rc_item.left,
                    dis.rc_item.top,
                    dis.rc_item.right,
                    dis.rc_item.bottom,
                    10,
                    10,
                );
                let _ = SelectObject(dis.hdc, old_br);
                let _ = SelectObject(dis.hdc, old_pen);
                let _ = DeleteObject(HGDIOBJ(br.0));
                let _ = DeleteObject(HGDIOBJ(pen.0));

                SetBkMode(dis.hdc, TRANSPARENT);
                SetTextColor(dis.hdc, COLORREF(COL_TEXT));
                let old_font = DLG.with(|c| {
                    c.borrow().as_ref().map(|st| {
                        SelectObject(
                            dis.hdc,
                            HGDIOBJ(if is_ok {
                                st.font_semibold.0
                            } else {
                                st.font_regular.0
                            }),
                        )
                    })
                });
                let mut rc = dis.rc_item;
                let mut w_lbl = to_wide_null(label);
                let _ = DrawTextW(
                    dis.hdc,
                    &mut w_lbl[..label.len()],
                    &mut rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                if let Some(of) = old_font {
                    let _ = SelectObject(dis.hdc, of);
                }
                return LRESULT(1);
            }
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            if id == ID_OK {
                DLG.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        let len = GetWindowTextLengthW(st.edit_hwnd);
                        let mut buf = vec![0u16; (len.max(0) as usize) + 1];
                        let n = GetWindowTextW(st.edit_hwnd, &mut buf);
                        let text = String::from_utf16_lossy(&buf[..n as usize])
                            .trim()
                            .to_string();
                        if !text.is_empty() {
                            st.result = Some(text);
                        }
                        st.done = true;
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            } else if id == ID_CANCEL {
                DLG.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.done = true;
                    }
                });
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_CLOSE => {
            DLG.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.done = true;
                }
            });
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Shows a modern Windows 11 Dark Fluent rename dialog near the cursor.
pub fn prompt_rename(parent: HWND, title: &str, initial: &str) -> Option<String> {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("DeskFramesNativeRenameDlgWin11");
        let bg_brush = CreateSolidBrush(COLORREF(COL_BG));
        let edit_brush = CreateSolidBrush(COLORREF(COL_EDIT_BG));

        REGISTERED.with(|r| {
            if !r.get() {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(dlg_proc),
                    hInstance: hinst.into(),
                    lpszClassName: cls,
                    hbrBackground: CreateSolidBrush(COLORREF(COL_BG)),
                    ..Default::default()
                };
                RegisterClassW(&wc);
                r.set(true);
            }
        });

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let w_title = to_wide_null(title);
        let dlg_w = 340;
        let dlg_h = 142;

        let dlg = CreateWindowExW(
            WS_EX_TOPMOST,
            cls,
            PCWSTR(w_title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            (pt.x - dlg_w / 2).max(20),
            (pt.y - 36).max(20),
            dlg_w,
            dlg_h,
            parent,
            None,
            hinst,
            None,
        )
        .ok()?;

        // Windows 11 Dark titlebar & rounded window corners
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            dlg,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let corner = DWMWCP_ROUND.0 as u32;
        let _ = DwmSetWindowAttribute(
            dlg,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );

        let font_regular = CreateFontW(
            -14,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            DEFAULT_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI"),
        );
        let font_semibold = CreateFontW(
            -14,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            DEFAULT_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI"),
        );

        let w_init = to_wide_null(initial);
        let edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR(w_init.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            20,
            21,
            284,
            22,
            dlg,
            HMENU(ID_EDIT as *mut _),
            hinst,
            None,
        )
        .ok()?;

        let ok_btn = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Save"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            146,
            60,
            78,
            30,
            dlg,
            HMENU(ID_OK as *mut _),
            hinst,
            None,
        )
        .ok()?;

        let cancel_btn = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Cancel"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            232,
            60,
            78,
            30,
            dlg,
            HMENU(ID_CANCEL as *mut _),
            hinst,
            None,
        )
        .ok()?;

        let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font_regular.0 as usize), LPARAM(1));
        let _ = SendMessageW(
            edit,
            EM_SETMARGINS,
            WPARAM(EC_LEFTMARGIN | EC_RIGHTMARGIN),
            LPARAM((8 << 16) | 8),
        );
        let _ = SendMessageW(ok_btn, WM_SETFONT, WPARAM(font_semibold.0 as usize), LPARAM(1));
        let _ = SendMessageW(
            cancel_btn,
            WM_SETFONT,
            WPARAM(font_regular.0 as usize),
            LPARAM(1),
        );

        DLG.with(|cell| {
            *cell.borrow_mut() = Some(DialogState {
                edit_hwnd: edit,
                bg_brush,
                edit_brush,
                font_regular,
                font_semibold,
                result: None,
                done: false,
            });
        });

        let _ = EnableWindow(parent, false);
        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = SetFocus(edit);
        let _ = SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));

        let mut msg = MSG::default();
        loop {
            let done = DLG.with(|cell| cell.borrow().as_ref().map(|s| s.done).unwrap_or(true));
            if done {
                break;
            }
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                break;
            }
            if msg.message == WM_KEYDOWN {
                let vk = (msg.wParam.0 & 0xFFFF) as u16;
                if vk == 0x0D {
                    let _ = SendMessageW(dlg, WM_COMMAND, WPARAM(ID_OK), LPARAM(0));
                    continue;
                } else if vk == 0x1B {
                    let _ = SendMessageW(dlg, WM_COMMAND, WPARAM(ID_CANCEL), LPARAM(0));
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = EnableWindow(parent, true);
        let out = DLG.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                let _ = DeleteObject(HGDIOBJ(st.bg_brush.0));
                let _ = DeleteObject(HGDIOBJ(st.edit_brush.0));
                let _ = DeleteObject(HGDIOBJ(st.font_regular.0));
                let _ = DeleteObject(HGDIOBJ(st.font_semibold.0));
                st.result
            } else {
                None
            }
        });
        out
    }
}
