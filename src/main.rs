#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod db;
mod model;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(target_os = "windows")]
mod icons;
#[cfg(target_os = "windows")]
mod rename_dialog;
#[cfg(target_os = "windows")]
mod renderer;
#[cfg(target_os = "windows")]
mod shell;
#[cfg(target_os = "windows")]
mod shell_menu;
#[cfg(target_os = "windows")]
mod tray;

#[cfg(target_os = "windows")]
mod win_app {
use crate::{rename_dialog, renderer, shell, shell_menu, tray};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use notify_debouncer_full::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, RecommendedCache};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_RETURN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowExW, GetCursorPos, GetMessageW, GetShellWindow, GetSystemMetrics,
    GetWindow, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage,
    CS_DBLCLKS, GW_HWNDPREV, HWND_BOTTOM, IDC_ARROW, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE,
    IDC_SIZEWE, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, SET_WINDOW_POS_FLAGS,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WINDOWPOS, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WM_WINDOWPOSCHANGED,
    WM_WINDOWPOSCHANGING, WM_XBUTTONUP, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::db::Database;
use crate::icons::IconCache;
use crate::model::{
    AppSettings, DesktopIcon, DetailSort, DetailSortKey, FenceFrame, FenceItem, FileMeta,
    TabViewMode, FRAME_TINT_PRESETS, TAB_ACCENTS, TAB_ACCENT_PRESETS,
};
use crate::renderer::{
    sorted_items_slice, D2DRenderer, RenderState, BREADCRUMB_H, DESKTOP_TILE_H, DESKTOP_TILE_W,
    DETAIL_HEADER_H, DETAIL_ROW_H, GRID_TILE_H, GRID_TILE_W, HEADER_H, TABBAR_H,
};
use crate::tray::{
    CMD_TRAY_AUTO_ARRANGE, CMD_TRAY_HIDE, CMD_TRAY_LOCK, CMD_TRAY_MAGIC_SORT, CMD_TRAY_NEW_FRAME,
    CMD_TRAY_QUIT, CMD_TRAY_STARTUP, CMD_TRAY_TOGGLE_WIN_ICONS, WM_DESKTOP_CHANGED, WM_TRAYICON,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeEdge {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

fn cursor_for_edge(edge: ResizeEdge) -> PCWSTR {
    match edge {
        ResizeEdge::N | ResizeEdge::S => IDC_SIZENS,
        ResizeEdge::E | ResizeEdge::W => IDC_SIZEWE,
        ResizeEdge::NW | ResizeEdge::SE => IDC_SIZENWSE,
        ResizeEdge::NE | ResizeEdge::SW => IDC_SIZENESW,
    }
}

#[derive(Debug, Clone)]
enum DragOp {
    Marquee {
        start_x: f32,
        start_y: f32,
        curr_x: f32,
        curr_y: f32,
        base_selection: HashSet<String>,
    },
    FrameMarquee {
        frame_id: String,
        tab_id: String,
        start_x: f32,
        start_y: f32,
        curr_x: f32,
        curr_y: f32,
        base_selection: HashSet<String>,
    },
    DesktopIcons {
        ids: Vec<String>,
        orig_positions: HashMap<String, (f32, f32)>,
        start_x: f32,
        start_y: f32,
        curr_x: f32,
        curr_y: f32,
        moved: bool,
        clicked_id: String,
        was_multi_selected: bool,
    },
    FrameMove {
        frame_id: String,
        orig_x: f32,
        orig_y: f32,
        start_x: f32,
        start_y: f32,
    },
    FrameResize {
        frame_id: String,
        edge: ResizeEdge,
        orig_x: f32,
        orig_y: f32,
        orig_w: f32,
        orig_h: f32,
        start_x: f32,
        start_y: f32,
    },
    FenceItems {
        item_ids: Vec<String>,
        source_tab_id: String,
        label: String,
        start_x: f32,
        start_y: f32,
        curr_x: f32,
        curr_y: f32,
        moved: bool,
        clicked_id: String,
        was_multi_selected: bool,
    },
    Tab {
        tab_id: String,
        source_frame_id: String,
        label: String,
        start_x: f32,
        start_y: f32,
        curr_x: f32,
        curr_y: f32,
        moved: bool,
        was_active_browsing: bool,
    },
}

struct App {
    hwnd: HWND,
    menu_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    work_rects: Vec<(f32, f32, f32, f32)>,
    db: Database,
    settings: AppSettings,
    frames: Vec<FenceFrame>,
    desktop_icons: Vec<DesktopIcon>,
    selected_desktop_ids: HashSet<String>,
    selected_fence_item_ids: HashSet<String>,
    last_selected_fence_item_id: Option<String>,
    file_meta: HashMap<String, FileMeta>,
    tab_sorts: HashMap<String, DetailSort>,
    tab_scrolls: HashMap<String, f32>,
    tab_browse: HashMap<String, Vec<PathBuf>>,
    browse_items: HashMap<String, Vec<FenceItem>>,
    renderer: D2DRenderer,
    icons: IconCache,
    drag: Option<DragOp>,
    hovered_frame_id: Option<String>,
    hovered_tab_id: Option<String>,
    hovered_desktop_drop_id: Option<String>,
    recycle_bin_empty: bool,
    _watcher: Option<Debouncer<RecommendedWatcher, RecommendedCache>>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static IN_ZORDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn get_virtual_rect() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(800),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(600),
        )
    }
}

fn get_monitor_work_rects(win_x: i32, win_y: i32) -> Vec<(f32, f32, f32, f32)> {
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let state = &mut *(data.0 as *mut (i32, i32, Vec<(f32, f32, f32, f32)>));
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let r = mi.rcWork;
            state.2.push((
                (r.left - state.0) as f32,
                (r.top - state.1) as f32,
                (r.right - state.0) as f32,
                (r.bottom - state.1) as f32,
            ));
        }
        BOOL(1)
    }

    let mut state = (win_x, win_y, Vec::<(f32, f32, f32, f32)>::new());
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_proc),
            LPARAM(&mut state as *mut _ as isize),
        );
    }
    state.2
}

fn loword_i16(lparam: LPARAM) -> f32 {
    ((lparam.0 & 0xFFFF) as i16) as f32
}

fn hiword_i16(lparam: LPARAM) -> f32 {
    (((lparam.0 >> 16) & 0xFFFF) as i16) as f32
}

fn is_key_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn folder_display_name(path: &Path) -> String {
    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
        if !name.trim().is_empty() {
            return name.to_string();
        }
    }
    let raw = path.to_string_lossy();
    raw.trim_end_matches(['\\', '/']).to_string()
}

impl App {
    fn reload_all(&mut self) {
        if let Ok(mut frames) = self.db.load_frames() {
            for f in &mut frames {
                for t in &mut f.tabs {
                    if let Some(ref dir_str) = t.portal_path {
                        t.items = shell::scan_folder_entries(&t.id, Path::new(dir_str));
                    } else {
                        // Prune items whose file/folder was deleted on disk while its parent still exists
                        let mut missing_ids: Vec<String> = Vec::new();
                        t.items.retain(|item| {
                            if shell::is_virtual_shell_target(&item.target_path) {
                                return true;
                            }
                            let p = Path::new(&item.target_path);
                            if !p.exists() && p.parent().map(|par| par.exists()).unwrap_or(false) {
                                missing_ids.push(item.id.clone());
                                false
                            } else {
                                true
                            }
                        });
                        for id in missing_ids {
                            self.db.delete_item(&id);
                        }
                    }
                }
            }
            self.frames = frames;
        }
        self.reload_desktop_icons();
        self.refresh_details_metadata();
    }

    fn reload_desktop_icons(&mut self) {
        let mut fenced = HashSet::new();
        for f in &self.frames {
            for t in &f.tabs {
                if t.portal_path.is_some() {
                    continue;
                }
                for item in &t.items {
                    fenced.insert(shell::normalize_path_key(Path::new(&item.target_path)));
                }
            }
        }
        let saved = self.db.list_desktop_positions();
        let primary_h = unsafe { GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN) }
            .max(600) as f32
            - 48.0;
        let offset_x = (-self.win_x).max(0) as f32;
        let offset_y = (-self.win_y).max(0) as f32;
        self.desktop_icons = shell::scan_desktop_icons(
            &fenced,
            &saved,
            self.settings.auto_arrange,
            offset_x,
            offset_y,
            primary_h,
        );
        let valid: HashSet<String> = self.desktop_icons.iter().map(|i| i.id.clone()).collect();
        self.selected_desktop_ids.retain(|id| valid.contains(id));
        let mut valid_fence_items: HashSet<String> = self
            .frames
            .iter()
            .flat_map(|f| f.tabs.iter())
            .flat_map(|t| t.items.iter())
            .map(|i| i.id.clone())
            .collect();
        for list in self.browse_items.values() {
            for i in list {
                valid_fence_items.insert(i.id.clone());
            }
        }
        self.selected_fence_item_ids
            .retain(|id| valid_fence_items.contains(id));
    }

    fn is_tab_browsing(&self, tab_id: &str) -> bool {
        self.tab_browse
            .get(tab_id)
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    }

    fn current_browse_dir(&self, tab_id: &str) -> Option<&PathBuf> {
        self.tab_browse.get(tab_id).and_then(|s| s.last())
    }

    fn effective_tab_items<'a>(&'a self, tab: &'a crate::model::FenceTab) -> &'a [FenceItem] {
        if self.is_tab_browsing(&tab.id) {
            self.browse_items
                .get(&tab.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
        } else {
            &tab.items
        }
    }

    fn frame_body_top(&self, frame: &FenceFrame) -> f32 {
        let base = frame.y + HEADER_H + TABBAR_H;
        if self.is_tab_browsing(&frame.active_tab_id) {
            base + BREADCRUMB_H
        } else {
            base
        }
    }

    fn enter_folder_in_tab(&mut self, tab_id: &str, dir: PathBuf) {
        if !dir.is_dir() {
            return;
        }
        let entries = shell::scan_folder_entries(tab_id, &dir);
        self.tab_browse
            .entry(tab_id.to_string())
            .or_default()
            .push(dir);
        self.browse_items.insert(tab_id.to_string(), entries);
        self.tab_scrolls.insert(tab_id.to_string(), 0.0);
        self.selected_fence_item_ids.clear();
        self.refresh_details_metadata();
        self.repaint();
    }

    fn pop_folder_in_tab(&mut self, tab_id: &str) -> bool {
        let popped = if let Some(stack) = self.tab_browse.get_mut(tab_id) {
            stack.pop().is_some()
        } else {
            false
        };
        if !popped {
            return false;
        }
        let next_dir = self.tab_browse.get(tab_id).and_then(|s| s.last()).cloned();
        if let Some(dir) = next_dir {
            let entries = shell::scan_folder_entries(tab_id, &dir);
            self.browse_items.insert(tab_id.to_string(), entries);
        } else {
            self.tab_browse.remove(tab_id);
            self.browse_items.remove(tab_id);
        }
        self.tab_scrolls.insert(tab_id.to_string(), 0.0);
        self.selected_fence_item_ids.clear();
        self.refresh_details_metadata();
        self.repaint();
        true
    }

    fn reset_folder_in_tab(&mut self, tab_id: &str) {
        if self.tab_browse.remove(tab_id).is_some() {
            self.browse_items.remove(tab_id);
            self.tab_scrolls.insert(tab_id.to_string(), 0.0);
            self.selected_fence_item_ids.clear();
            self.repaint();
        }
    }

    fn navigate_to_browse_depth(&mut self, tab_id: &str, depth: usize) {
        if depth == 0 {
            self.reset_folder_in_tab(tab_id);
            return;
        }
        let target_dir = {
            let Some(stack) = self.tab_browse.get_mut(tab_id) else {
                return;
            };
            if depth >= stack.len() {
                return;
            }
            stack.truncate(depth);
            stack.last().cloned()
        };
        if let Some(dir) = target_dir {
            let entries = shell::scan_folder_entries(tab_id, &dir);
            self.browse_items.insert(tab_id.to_string(), entries);
            self.tab_scrolls.insert(tab_id.to_string(), 0.0);
            self.selected_fence_item_ids.clear();
            self.refresh_details_metadata();
            self.repaint();
        }
    }

    fn refresh_active_browse_folders(&mut self) {
        let active_dirs: Vec<(String, PathBuf)> = self
            .tab_browse
            .iter()
            .filter_map(|(tid, stack)| stack.last().map(|p| (tid.clone(), p.clone())))
            .collect();
        for (tid, dir) in active_dirs {
            if dir.is_dir() {
                let entries = shell::scan_folder_entries(&tid, &dir);
                self.browse_items.insert(tid, entries);
            } else {
                self.tab_browse.remove(&tid);
                self.browse_items.remove(&tid);
            }
        }
    }

    fn refresh_details_metadata(&mut self) {
        for f in &self.frames {
            for t in &f.tabs {
                let needs_meta = t.view_mode == TabViewMode::Details
                    || self
                        .tab_sorts
                        .get(&t.id)
                        .map(|s| {
                            matches!(
                                s.key,
                                DetailSortKey::Modified | DetailSortKey::Type | DetailSortKey::Size
                            )
                        })
                        .unwrap_or(false);
                if needs_meta {
                    for item in &t.items {
                        let key = item.target_path.to_ascii_lowercase();
                        self.file_meta
                            .entry(key)
                            .or_insert_with(|| shell::stat_file_meta(&item.target_path));
                    }
                    if let Some(b_items) = self.browse_items.get(&t.id) {
                        for item in b_items {
                            let key = item.target_path.to_ascii_lowercase();
                            self.file_meta
                                .entry(key)
                                .or_insert_with(|| shell::stat_file_meta(&item.target_path));
                        }
                    }
                }
            }
        }
    }

    fn repaint(&mut self) {
        let marquee = match &self.drag {
            Some(DragOp::Marquee {
                start_x,
                start_y,
                curr_x,
                curr_y,
                ..
            })
            | Some(DragOp::FrameMarquee {
                start_x,
                start_y,
                curr_x,
                curr_y,
                ..
            }) => {
                let l = start_x.min(*curr_x);
                let t = start_y.min(*curr_y);
                let w = (curr_x - start_x).abs();
                let h = (curr_y - start_y).abs();
                if w > 3.0 || h > 3.0 {
                    Some((l, t, w, h))
                } else {
                    None
                }
            }
            _ => None,
        };

        let ghost_owned: Option<(String, f32, f32)> = match &self.drag {
            Some(DragOp::DesktopIcons {
                ids,
                curr_x,
                curr_y,
                moved: true,
                ..
            }) if self.hovered_frame_id.is_some()
                || self.hovered_tab_id.is_some()
                || self.hovered_desktop_drop_id.is_some() =>
            {
                let lbl = if let Some(drop_id) = self.hovered_desktop_drop_id.as_deref() {
                    if let Some(target_icon) = self.desktop_icons.iter().find(|i| i.id == drop_id) {
                        if target_icon.is_recycle_bin {
                            format!("Move {} to Recycle Bin", if ids.len() > 1 { format!("{} items", ids.len()) } else { "to".into() }).replace("Move to to", "Move to")
                        } else {
                            format!("Move to {}", target_icon.label)
                        }
                    } else {
                        "Move".into()
                    }
                } else if ids.len() > 1 {
                    format!("{} items", ids.len())
                } else {
                    self.desktop_icons
                        .iter()
                        .find(|i| i.id == ids[0])
                        .map(|i| i.label.clone())
                        .unwrap_or_else(|| "Item".into())
                };
                Some((lbl, *curr_x, *curr_y))
            }
            Some(DragOp::FenceItems {
                label,
                curr_x,
                curr_y,
                moved: true,
                ..
            }) => {
                let lbl = if let Some(drop_id) = self.hovered_desktop_drop_id.as_deref() {
                    if let Some(target_icon) = self.desktop_icons.iter().find(|i| i.id == drop_id) {
                        if target_icon.is_recycle_bin {
                            "Move to Recycle Bin".into()
                        } else {
                            format!("Move to {}", target_icon.label)
                        }
                    } else {
                        label.clone()
                    }
                } else {
                    label.clone()
                };
                Some((lbl, *curr_x, *curr_y))
            }
            Some(DragOp::Tab {
                source_frame_id,
                label,
                curr_x,
                curr_y,
                moved: true,
                ..
            }) => {
                let lbl = if let Some(hf_id) = self.hovered_frame_id.as_deref() {
                    if hf_id == source_frame_id {
                        format!("Reorder \"{label}\"")
                    } else if let Some(tf) = self.frames.iter().find(|f| f.id == hf_id) {
                        format!("Move \"{label}\" to {}", tf.title)
                    } else {
                        format!("Move \"{label}\"")
                    }
                } else {
                    let src_tabs = self
                        .frames
                        .iter()
                        .find(|f| f.id == *source_frame_id)
                        .map(|f| f.tabs.len())
                        .unwrap_or(1);
                    if src_tabs > 1 {
                        format!("Detach \"{label}\" to New Frame")
                    } else {
                        format!("Move \"{label}\"")
                    }
                };
                Some((lbl, *curr_x, *curr_y))
            }
            _ => None,
        };

        let st = RenderState {
            frames: &self.frames,
            desktop_icons: &self.desktop_icons,
            selected_desktop_ids: &self.selected_desktop_ids,
            selected_fence_item_ids: &self.selected_fence_item_ids,
            marquee,
            drag_ghost: ghost_owned
                .as_ref()
                .map(|(l, x, y)| (l.as_str(), *x, *y)),
            hovered_frame_id: self.hovered_frame_id.as_deref(),
            hovered_tab_id: self.hovered_tab_id.as_deref(),
            hovered_desktop_drop_id: self.hovered_desktop_drop_id.as_deref(),
            file_meta: &self.file_meta,
            tab_sorts: &self.tab_sorts,
            tab_scrolls: &self.tab_scrolls,
            tab_browse: &self.tab_browse,
            browse_items: &self.browse_items,
            work_rects: &self.work_rects,
            hidden: self.settings.hidden,
        };
        self.renderer
            .render_and_present(self.hwnd, self.win_x, self.win_y, &mut self.icons, &st);
        self.icons.flush_if_dirty();
    }

    fn hit_test_frame(&self, x: f32, y: f32) -> Option<usize> {
        for (idx, f) in self.frames.iter().enumerate().rev() {
            let h = if f.rolled_up { HEADER_H } else { f.height };
            if x >= f.x && x <= f.x + f.width && y >= f.y && y <= f.y + h {
                return Some(idx);
            }
        }
        None
    }

    fn hit_test_resize_edge(&self, frame: &FenceFrame, x: f32, y: f32) -> Option<ResizeEdge> {
        if frame.rolled_up || self.settings.locked {
            return None;
        }
        let edge_px = 7.0f32;
        let corner_px = 14.0f32;
        let left = x - frame.x;
        let right = (frame.x + frame.width) - x;
        let top = y - frame.y;
        let bottom = (frame.y + frame.height) - y;

        if left < 0.0 || right < 0.0 || top < 0.0 || bottom < 0.0 {
            return None;
        }

        let near_l = left <= edge_px;
        let near_r = right <= edge_px;
        let near_t = top <= edge_px;
        let near_b = bottom <= edge_px;

        let c_l = left <= corner_px;
        let c_r = right <= corner_px;
        let c_t = top <= corner_px;
        let c_b = bottom <= corner_px;

        if c_l && c_t {
            Some(ResizeEdge::NW)
        } else if c_r && c_t {
            Some(ResizeEdge::NE)
        } else if c_l && c_b {
            Some(ResizeEdge::SW)
        } else if c_r && c_b {
            Some(ResizeEdge::SE)
        } else if near_t {
            Some(ResizeEdge::N)
        } else if near_b {
            Some(ResizeEdge::S)
        } else if near_l {
            Some(ResizeEdge::W)
        } else if near_r {
            Some(ResizeEdge::E)
        } else {
            None
        }
    }

    fn cursor_for_point(&self, x: f32, y: f32) -> windows::core::PCWSTR {
        if let Some(DragOp::FrameResize { edge, .. }) = self.drag {
            return cursor_for_edge(edge);
        }
        if let Some(fi) = self.hit_test_frame(x, y) {
            if let Some(edge) = self.hit_test_resize_edge(&self.frames[fi], x, y) {
                return cursor_for_edge(edge);
            }
        }
        IDC_ARROW
    }

    fn hit_test_tab_pill(&self, frame: &FenceFrame, x: f32, y: f32) -> Option<String> {
        if frame.rolled_up {
            return None;
        }
        let tab_y = frame.y + HEADER_H;
        if y < tab_y || y > tab_y + TABBAR_H {
            return None;
        }
        let mut tx = frame.x + 8.0;
        for tab in &frame.tabs {
            let tab_w = renderer::tab_pill_width(tab);
            let right = (tx + tab_w).min(frame.x + frame.width - 36.0);
            if x >= tx && x <= right {
                return Some(tab.id.clone());
            }
            tx += tab_w + 5.0;
        }
        None
    }

    fn hit_test_details_header(&self, frame: &FenceFrame, x: f32, y: f32) -> Option<(String, DetailSortKey)> {
        if frame.rolled_up {
            return None;
        }
        let body_top = self.frame_body_top(frame);
        if y < body_top || y > body_top + DETAIL_HEADER_H {
            return None;
        }
        let tab = frame
            .tabs
            .iter()
            .find(|t| t.id == frame.active_tab_id)
            .or_else(|| frame.tabs.first())?;
        if tab.view_mode != TabViewMode::Details {
            return None;
        }
        let total_w = frame.width.max(200.0);
        let c1 = frame.x + total_w * 0.44;
        let c2 = frame.x + total_w * 0.68;
        let c3 = frame.x + total_w * 0.85;
        let key = if x < c1 {
            DetailSortKey::Name
        } else if x < c2 {
            DetailSortKey::Modified
        } else if x < c3 {
            DetailSortKey::Type
        } else {
            DetailSortKey::Size
        };
        Some((tab.id.clone(), key))
    }

    fn hit_test_fence_item(&self, frame: &FenceFrame, x: f32, y: f32) -> Option<(String, String, String, String)> {
        if frame.rolled_up {
            return None;
        }
        let body_top = self.frame_body_top(frame);
        if y < body_top || y > frame.y + frame.height {
            return None;
        }
        let tab = frame
            .tabs
            .iter()
            .find(|t| t.id == frame.active_tab_id)
            .or_else(|| frame.tabs.first())?;
        let scroll = self.tab_scrolls.get(&tab.id).copied().unwrap_or(0.0);
        let active_items = self.effective_tab_items(tab);

        match tab.view_mode {
            TabViewMode::Grid => {
                let pad = 8.0f32;
                let inner_w = (frame.width - pad * 2.0).max(GRID_TILE_W);
                let cols = ((inner_w / GRID_TILE_W).floor() as usize).max(1);
                let cell_w = inner_w / (cols as f32);
                let col = ((x - (frame.x + pad)) / cell_w).floor() as isize;
                let row = ((y + scroll - (body_top + pad)) / GRID_TILE_H).floor() as isize;
                if col < 0 || col >= cols as isize || row < 0 {
                    return None;
                }
                let idx = (row as usize) * cols + (col as usize);
                let sort = self.tab_sorts.get(&tab.id).copied().unwrap_or_default();
                let ordered = sorted_items_slice(active_items, tab.view_mode, sort, &self.file_meta);
                ordered
                    .get(idx)
                    .map(|i| (i.id.clone(), tab.id.clone(), i.label.clone(), i.target_path.clone()))
            }
            TabViewMode::Details => {
                let rel_y = y + scroll - (body_top + DETAIL_HEADER_H);
                if rel_y < 0.0 || y < body_top + DETAIL_HEADER_H {
                    return None;
                }
                let idx = (rel_y / DETAIL_ROW_H).floor() as usize;
                let sort = self.tab_sorts.get(&tab.id).copied().unwrap_or_default();
                let ordered = sorted_items_slice(active_items, tab.view_mode, sort, &self.file_meta);
                ordered
                    .get(idx)
                    .map(|i| (i.id.clone(), tab.id.clone(), i.label.clone(), i.target_path.clone()))
            }
        }
    }

    fn hit_test_fence_insert_index(&self, frame: &FenceFrame, x: f32, y: f32) -> Option<(String, usize)> {
        if frame.rolled_up {
            return None;
        }
        let body_top = self.frame_body_top(frame);
        if y < body_top || y > frame.y + frame.height {
            return None;
        }
        let tab = frame
            .tabs
            .iter()
            .find(|t| t.id == frame.active_tab_id)
            .or_else(|| frame.tabs.first())?;
        if tab.portal_path.is_some() || self.is_tab_browsing(&tab.id) {
            return None;
        }
        let scroll = self.tab_scrolls.get(&tab.id).copied().unwrap_or(0.0);
        let count = tab.items.len();

        let idx = match tab.view_mode {
            TabViewMode::Grid => {
                let pad = 8.0f32;
                let inner_w = (frame.width - pad * 2.0).max(GRID_TILE_W);
                let cols = ((inner_w / GRID_TILE_W).floor() as usize).max(1);
                let cell_w = inner_w / (cols as f32);
                let rel_x = (x - (frame.x + pad)).max(0.0);
                let rel_y = (y + scroll - (body_top + pad)).max(0.0);
                let col_f = rel_x / cell_w;
                let col = (col_f.floor() as usize).min(cols.saturating_sub(1));
                let row = (rel_y / GRID_TILE_H).floor() as usize;
                let right_half = (col_f - (col as f32)) >= 0.5;
                let slot = row * cols + col + if right_half { 1 } else { 0 };
                slot.min(count)
            }
            TabViewMode::Details => {
                let rel_y = (y + scroll - (body_top + DETAIL_HEADER_H)).max(0.0);
                let slot = (rel_y / DETAIL_ROW_H).round() as usize;
                slot.min(count)
            }
        };
        Some((tab.id.clone(), idx))
    }

    fn hit_test_desktop_icon(&self, x: f32, y: f32) -> Option<usize> {
        for (idx, icon) in self.desktop_icons.iter().enumerate().rev() {
            if x >= icon.x
                && x <= icon.x + DESKTOP_TILE_W
                && y >= icon.y
                && y <= icon.y + DESKTOP_TILE_H
            {
                return Some(idx);
            }
        }
        None
    }

    fn hit_test_desktop_drop_target(
        &self,
        x: f32,
        y: f32,
        exclude_ids: &[String],
    ) -> Option<DesktopIcon> {
        for icon in self.desktop_icons.iter().rev() {
            if exclude_ids.contains(&icon.id) {
                continue;
            }
            if !(icon.is_recycle_bin || icon.kind == crate::model::ItemKind::Folder) {
                continue;
            }
            if x >= icon.x
                && x <= icon.x + DESKTOP_TILE_W
                && y >= icon.y
                && y <= icon.y + DESKTOP_TILE_H
            {
                return Some(icon.clone());
            }
        }
        None
    }

    fn toggle_frame_rollup(&mut self, fi: usize) {
        let Some(frame) = self.frames.get(fi).cloned() else {
            return;
        };
        let was_rolled = frame.rolled_up;
        let now_rolled = !was_rolled;
        let old_h = if was_rolled { HEADER_H } else { frame.height };
        let new_h = if now_rolled { HEADER_H } else { frame.height };
        let delta_y = new_h - old_h;

        self.frames[fi].rolled_up = now_rolled;
        let updated_self = self.frames[fi].clone();
        self.db.update_frame(&updated_self);

        if delta_y.abs() > 0.5 {
            let ax1 = frame.x;
            let ax2 = frame.x + frame.width;
            let old_bottom = frame.y + old_h;
            for (idx, other) in self.frames.iter_mut().enumerate() {
                if idx == fi {
                    continue;
                }
                let horiz_overlap =
                    other.x < ax2 - 16.0 && (other.x + other.width) > ax1 + 16.0;
                if horiz_overlap && other.y >= old_bottom - 8.0 {
                    other.y = (other.y + delta_y).max(0.0);
                    let clone = other.clone();
                    self.db.update_frame(&clone);
                }
            }
        }
        self.repaint();
    }

    fn on_lbutton_down(&mut self, x: f32, y: f32) {
        if let Some(fi) = self.hit_test_frame(x, y) {
            self.selected_desktop_ids.clear();
            let frame = self.frames[fi].clone();

            // 0. Check all 8 resize edges & corners first
            if let Some(edge) = self.hit_test_resize_edge(&frame, x, y) {
                unsafe { SetCapture(self.hwnd) };
                self.drag = Some(DragOp::FrameResize {
                    frame_id: frame.id,
                    edge,
                    orig_x: frame.x,
                    orig_y: frame.y,
                    orig_w: frame.width,
                    orig_h: frame.height,
                    start_x: x,
                    start_y: y,
                });
                return;
            }

            // 1. Header buttons & drag
            if y <= frame.y + HEADER_H {
                // Roll-up button
                if x >= frame.x + frame.width - 34.0 {
                    self.toggle_frame_rollup(fi);
                    return;
                }
                // View mode toggle button (Grid / List)
                if x >= frame.x + frame.width - 78.0 {
                    if let Some(tab) = self.frames[fi]
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == frame.active_tab_id)
                    {
                        tab.view_mode = match tab.view_mode {
                            TabViewMode::Grid => TabViewMode::Details,
                            TabViewMode::Details => TabViewMode::Grid,
                        };
                        let updated = tab.clone();
                        self.db.update_tab(&updated);
                        self.refresh_details_metadata();
                        self.repaint();
                    }
                    return;
                }
                if !self.settings.locked {
                    unsafe { SetCapture(self.hwnd) };
                    self.drag = Some(DragOp::FrameMove {
                        frame_id: frame.id,
                        orig_x: frame.x,
                        orig_y: frame.y,
                        start_x: x,
                        start_y: y,
                    });
                }
                return;
            }

            // 3. Tab bar: "+" add tab or switch tab
            if !frame.rolled_up && y <= frame.y + HEADER_H + TABBAR_H {
                if x >= frame.x + frame.width - 32.0 {
                    let n = frame.tabs.len() + 1;
                    let accent = TAB_ACCENTS[frame.tabs.len() % TAB_ACCENTS.len()];
                    if let Ok(new_tab_id) =
                        self.db.create_tab(&frame.id, &format!("Tab {n}"), accent)
                    {
                        self.frames[fi].active_tab_id = new_tab_id;
                        let f = self.frames[fi].clone();
                        self.db.update_frame(&f);
                        self.reload_all();
                        self.repaint();
                    }
                    return;
                }
                if let Some(tab_id) = self.hit_test_tab_pill(&frame, x, y) {
                    let was_active_browsing =
                        self.frames[fi].active_tab_id == tab_id && self.is_tab_browsing(&tab_id);
                    if self.frames[fi].active_tab_id != tab_id {
                        self.frames[fi].active_tab_id = tab_id.clone();
                        let f = self.frames[fi].clone();
                        self.db.update_frame(&f);
                        self.refresh_details_metadata();
                        self.repaint();
                    }
                    if !self.settings.locked {
                        let tab_label = frame
                            .tabs
                            .iter()
                            .find(|t| t.id == tab_id)
                            .map(|t| t.label.clone())
                            .unwrap_or_else(|| "Tab".into());
                        unsafe { SetCapture(self.hwnd) };
                        self.drag = Some(DragOp::Tab {
                            tab_id,
                            source_frame_id: frame.id,
                            label: tab_label,
                            start_x: x,
                            start_y: y,
                            curr_x: x,
                            curr_y: y,
                            moved: false,
                            was_active_browsing,
                        });
                    } else if was_active_browsing {
                        self.reset_folder_in_tab(&tab_id);
                    }
                }
                return;
            }

            // 3a. Breadcrumb bar clicks (Back, individual segment navigation, Open in Explorer)
            if !frame.rolled_up && self.is_tab_browsing(&frame.active_tab_id) {
                let bc_top = frame.y + HEADER_H + TABBAR_H;
                if y >= bc_top && y <= bc_top + BREADCRUMB_H {
                    let active_tid = frame.active_tab_id.clone();
                    if x <= frame.x + 34.0 {
                        self.pop_folder_in_tab(&active_tid);
                    } else if x >= frame.x + frame.width - 34.0 {
                        if let Some(dir) = self.current_browse_dir(&active_tid) {
                            let dir_str = dir.to_string_lossy().to_string();
                            shell::launch_target(&dir_str);
                        }
                    } else if let Some(tab) = frame.tabs.iter().find(|t| t.id == active_tid) {
                        let stack = self
                            .tab_browse
                            .get(&active_tid)
                            .map(|v| v.as_slice())
                            .unwrap_or(&[]);
                        let segments =
                            self.renderer.breadcrumb_segments(&frame, &tab.label, stack);
                        if let Some(&(_, _, _, depth)) =
                            segments.iter().find(|(_, left, right, _)| x >= *left && x <= *right)
                        {
                            self.navigate_to_browse_depth(&active_tid, depth);
                        }
                    }
                    return;
                }
            }

            // 3b. Details view column header click -> sort by Name / Date modified / Type / Size
            if let Some((tab_id, key)) = self.hit_test_details_header(&frame, x, y) {
                let next = match self.tab_sorts.get(&tab_id).copied() {
                    Some(prev) if prev.key == key => DetailSort {
                        key,
                        asc: !prev.asc,
                    },
                    _ => DetailSort { key, asc: true },
                };
                self.tab_sorts.insert(tab_id, next);
                self.refresh_details_metadata();
                self.repaint();
                return;
            }

            // 3c. Empty non-portal tab "+ Link Folder Portal..." button click
            if !frame.rolled_up && !self.is_tab_browsing(&frame.active_tab_id) {
                let active_tid = frame.active_tab_id.clone();
                let is_empty_regular = frame
                    .tabs
                    .iter()
                    .find(|t| t.id == active_tid)
                    .map(|t| t.portal_path.is_none() && t.items.is_empty())
                    .unwrap_or(false);
                if is_empty_regular {
                    let body_top = self.frame_body_top(&frame);
                    let (bl, bt, br, bb) = renderer::empty_portal_btn_rect(&frame, body_top);
                    if x >= bl && x <= br && y >= bt && y <= bb {
                        let picked =
                            shell::pick_folder_dialog(self.hwnd, "Select Folder for Portal Tab");
                        pin_overlay_to_bottom(self.hwnd);
                        if let Some(dir) = picked {
                            let dir_str = dir.to_string_lossy().to_string();
                            let name = folder_display_name(&dir);
                            if let Some(t) =
                                self.frames[fi].tabs.iter_mut().find(|t| t.id == active_tid)
                            {
                                t.portal_path = Some(dir_str);
                                if t.label == "General" || t.label.starts_with("Tab ") {
                                    t.label = name;
                                }
                                let clone = t.clone();
                                self.db.update_tab(&clone);
                            }
                            self.reload_all();
                            self.repaint();
                        }
                        return;
                    }
                }
            }

            // 4. Fence item click / multi-select (Ctrl/Shift) / batch drag
            if let Some((item_id, tab_id, label, _)) = self.hit_test_fence_item(&frame, x, y) {
                let ctrl = is_key_down(VK_CONTROL.0);
                let shift = is_key_down(VK_SHIFT.0);
                let already = self.selected_fence_item_ids.contains(&item_id);

                if ctrl {
                    if already {
                        self.selected_fence_item_ids.remove(&item_id);
                    } else {
                        self.selected_fence_item_ids.insert(item_id.clone());
                        self.last_selected_fence_item_id = Some(item_id.clone());
                    }
                    self.repaint();
                    return;
                } else if shift {
                    // Contiguous range selection within the active tab (root or drilled-in folder)
                    if let Some(tab) = frame.tabs.iter().find(|t| t.id == tab_id) {
                        let sort = self.tab_sorts.get(&tab_id).copied().unwrap_or_default();
                        let active_items = self.effective_tab_items(tab);
                        let ordered =
                            sorted_items_slice(active_items, tab.view_mode, sort, &self.file_meta);
                        let anchor_idx = self
                            .last_selected_fence_item_id
                            .as_deref()
                            .and_then(|aid| ordered.iter().position(|i| i.id == aid));
                        let target_idx = ordered.iter().position(|i| i.id == item_id);
                        if let (Some(a), Some(b)) = (anchor_idx, target_idx) {
                            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                            let range_ids: Vec<String> =
                                ordered[lo..=hi].iter().map(|it| it.id.clone()).collect();
                            for rid in range_ids {
                                self.selected_fence_item_ids.insert(rid);
                            }
                        } else {
                            self.selected_fence_item_ids.insert(item_id.clone());
                        }
                    }
                    self.last_selected_fence_item_id = Some(item_id.clone());
                } else if !already {
                    self.selected_fence_item_ids.clear();
                    self.selected_fence_item_ids.insert(item_id.clone());
                    self.last_selected_fence_item_id = Some(item_id.clone());
                }

                let was_multi = already && self.selected_fence_item_ids.len() > 1 && !shift;
                if !self.settings.locked {
                    let active_ids: Vec<String> = frame
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| {
                            self.effective_tab_items(t)
                                .iter()
                                .filter(|i| self.selected_fence_item_ids.contains(&i.id))
                                .map(|i| i.id.clone())
                                .collect()
                        })
                        .unwrap_or_else(|| vec![item_id.clone()]);
                    let ghost_label = if active_ids.len() > 1 {
                        format!("{} items", active_ids.len())
                    } else {
                        label
                    };
                    unsafe { SetCapture(self.hwnd) };
                    self.drag = Some(DragOp::FenceItems {
                        item_ids: active_ids,
                        source_tab_id: tab_id,
                        label: ghost_label,
                        start_x: x,
                        start_y: y,
                        curr_x: x,
                        curr_y: y,
                        moved: false,
                        clicked_id: item_id,
                        was_multi_selected: was_multi,
                    });
                }
                self.repaint();
                return;
            }

            // Clicked empty space inside frame body -> start in-frame marquee selection
            let additive = is_key_down(VK_CONTROL.0) || is_key_down(VK_SHIFT.0);
            let base_selection = if additive {
                self.selected_fence_item_ids.clone()
            } else {
                self.selected_fence_item_ids.clear();
                HashSet::new()
            };
            unsafe { SetCapture(self.hwnd) };
            self.drag = Some(DragOp::FrameMarquee {
                frame_id: frame.id.clone(),
                tab_id: frame.active_tab_id.clone(),
                start_x: x,
                start_y: y,
                curr_x: x,
                curr_y: y,
                base_selection,
            });
            self.repaint();
            return;
        }

        // Clicked outside frames -> clear fence item selection
        self.selected_fence_item_ids.clear();

        // 5. Desktop icon click / multi-select / drag
        if let Some(di) = self.hit_test_desktop_icon(x, y) {
            let icon = self.desktop_icons[di].clone();
            let ctrl = is_key_down(VK_CONTROL.0);
            let shift = is_key_down(VK_SHIFT.0);
            let already = self.selected_desktop_ids.contains(&icon.id);

            if ctrl {
                if already {
                    self.selected_desktop_ids.remove(&icon.id);
                } else {
                    self.selected_desktop_ids.insert(icon.id.clone());
                }
                self.repaint();
                return;
            } else if shift {
                self.selected_desktop_ids.insert(icon.id.clone());
            } else if !already {
                self.selected_desktop_ids.clear();
                self.selected_desktop_ids.insert(icon.id.clone());
            }

            let was_multi = already && self.selected_desktop_ids.len() > 1 && !shift;
            if !self.settings.locked {
                let ids: Vec<String> = self
                    .desktop_icons
                    .iter()
                    .filter(|i| self.selected_desktop_ids.contains(&i.id))
                    .map(|i| i.id.clone())
                    .collect();
                let orig_positions: HashMap<String, (f32, f32)> = self
                    .desktop_icons
                    .iter()
                    .filter(|i| self.selected_desktop_ids.contains(&i.id))
                    .map(|i| (i.id.clone(), (i.x, i.y)))
                    .collect();
                unsafe { SetCapture(self.hwnd) };
                self.drag = Some(DragOp::DesktopIcons {
                    ids,
                    orig_positions,
                    start_x: x,
                    start_y: y,
                    curr_x: x,
                    curr_y: y,
                    moved: false,
                    clicked_id: icon.id,
                    was_multi_selected: was_multi,
                });
            }
            self.repaint();
            return;
        }

        // 6. Empty desktop space -> start marquee selection
        let additive = is_key_down(VK_CONTROL.0) || is_key_down(VK_SHIFT.0);
        let base_selection = if additive {
            self.selected_desktop_ids.clone()
        } else {
            self.selected_desktop_ids.clear();
            HashSet::new()
        };
        unsafe { SetCapture(self.hwnd) };
        self.drag = Some(DragOp::Marquee {
            start_x: x,
            start_y: y,
            curr_x: x,
            curr_y: y,
            base_selection,
        });
        self.repaint();
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };

        match &mut drag {
            DragOp::Marquee {
                start_x,
                start_y,
                curr_x,
                curr_y,
                base_selection,
            } => {
                *curr_x = x;
                *curr_y = y;
                let left = start_x.min(x);
                let top = start_y.min(y);
                let right = start_x.max(x);
                let bottom = start_y.max(y);
                let mut next = base_selection.clone();
                for icon in &self.desktop_icons {
                    if icon.x < right
                        && icon.x + DESKTOP_TILE_W > left
                        && icon.y < bottom
                        && icon.y + DESKTOP_TILE_H > top
                    {
                        next.insert(icon.id.clone());
                    }
                }
                self.selected_desktop_ids = next;
            }
            DragOp::FrameMarquee {
                frame_id,
                tab_id,
                start_x,
                start_y,
                curr_x,
                curr_y,
                base_selection,
            } => {
                *curr_x = x;
                *curr_y = y;
                let left = start_x.min(x);
                let top = start_y.min(y);
                let right = start_x.max(x);
                let bottom = start_y.max(y);
                let mut next = base_selection.clone();
                if let Some(frame) = self.frames.iter().find(|f| f.id == *frame_id) {
                    if let Some(tab) = frame.tabs.iter().find(|t| t.id == *tab_id) {
                        let body_top = self.frame_body_top(frame);
                        let scroll = self.tab_scrolls.get(&tab.id).copied().unwrap_or(0.0);
                        let active_items = self.effective_tab_items(tab);
                        match tab.view_mode {
                            TabViewMode::Grid => {
                                let pad = 8.0f32;
                                let inner_w = (frame.width - pad * 2.0).max(GRID_TILE_W);
                                let cols = ((inner_w / GRID_TILE_W).floor() as usize).max(1);
                                let cell_w = inner_w / (cols as f32);
                                for (idx, item) in active_items.iter().enumerate() {
                                    let col = idx % cols;
                                    let row = idx / cols;
                                    let ix = frame.x + pad + (col as f32) * cell_w;
                                    let iy = body_top + pad + (row as f32) * GRID_TILE_H - scroll;
                                    if ix < right
                                        && ix + cell_w > left
                                        && iy < bottom
                                        && iy + GRID_TILE_H > top
                                    {
                                        next.insert(item.id.clone());
                                    }
                                }
                            }
                            TabViewMode::Details => {
                                let sort = self.tab_sorts.get(&tab.id).copied().unwrap_or_default();
                                let ordered = sorted_items_slice(
                                    active_items,
                                    tab.view_mode,
                                    sort,
                                    &self.file_meta,
                                );
                                for (idx, item) in ordered.iter().enumerate() {
                                    let ry = body_top + DETAIL_HEADER_H + (idx as f32) * DETAIL_ROW_H
                                        - scroll;
                                    if frame.x < right
                                        && frame.x + frame.width > left
                                        && ry < bottom
                                        && ry + DETAIL_ROW_H > top
                                    {
                                        next.insert(item.id.clone());
                                    }
                                }
                            }
                        }
                    }
                }
                self.selected_fence_item_ids = next;
            }
            DragOp::FrameMove {
                frame_id,
                orig_x,
                orig_y,
                start_x,
                start_y,
            } => {
                let dx = x - *start_x;
                let dy = y - *start_y;
                if let Some(f) = self.frames.iter_mut().find(|f| f.id == *frame_id) {
                    f.x = (((*orig_x + dx) / 16.0).round() * 16.0)
                        .clamp(0.0, (self.win_w as f32 - f.width).max(0.0));
                    f.y = (((*orig_y + dy) / 16.0).round() * 16.0)
                        .clamp(0.0, (self.win_h as f32 - HEADER_H).max(0.0));
                }
            }
            DragOp::FrameResize {
                frame_id,
                edge,
                orig_x,
                orig_y,
                orig_w,
                orig_h,
                start_x,
                start_y,
            } => {
                let dx = x - *start_x;
                let dy = y - *start_y;
                let min_w = 240.0f32;
                let min_h = 140.0f32;
                let max_x = self.win_w as f32;
                let max_y = self.win_h as f32;
                if let Some(f) = self.frames.iter_mut().find(|f| f.id == *frame_id) {
                    match *edge {
                        ResizeEdge::E | ResizeEdge::NE | ResizeEdge::SE => {
                            f.width = (*orig_w + dx).clamp(min_w, (max_x - *orig_x).max(min_w));
                        }
                        ResizeEdge::W | ResizeEdge::NW | ResizeEdge::SW => {
                            let right = *orig_x + *orig_w;
                            let new_w = (*orig_w - dx).clamp(min_w, right.max(min_w));
                            f.x = (right - new_w).max(0.0);
                            f.width = right - f.x;
                        }
                        ResizeEdge::N | ResizeEdge::S => {}
                    }
                    match *edge {
                        ResizeEdge::S | ResizeEdge::SE | ResizeEdge::SW => {
                            f.height = (*orig_h + dy).clamp(min_h, (max_y - *orig_y).max(min_h));
                        }
                        ResizeEdge::N | ResizeEdge::NE | ResizeEdge::NW => {
                            let bottom = *orig_y + *orig_h;
                            let new_h = (*orig_h - dy).clamp(min_h, bottom.max(min_h));
                            f.y = (bottom - new_h).max(0.0);
                            f.height = bottom - f.y;
                        }
                        ResizeEdge::E | ResizeEdge::W => {}
                    }
                }
            }
            DragOp::DesktopIcons {
                ids,
                orig_positions,
                start_x,
                start_y,
                curr_x,
                curr_y,
                moved,
                ..
            } => {
                *curr_x = x;
                *curr_y = y;
                let dx = x - *start_x;
                let dy = y - *start_y;
                if !*moved && dx.hypot(dy) >= 5.0 {
                    *moved = true;
                }
                if *moved {
                    self.hovered_frame_id = None;
                    self.hovered_tab_id = None;
                    self.hovered_desktop_drop_id = None;
                    if let Some(fi) = self.hit_test_frame(x, y) {
                        let f = &self.frames[fi];
                        self.hovered_frame_id = Some(f.id.clone());
                        self.hovered_tab_id = self.hit_test_tab_pill(f, x, y);
                    } else if let Some(drop_target) = self.hit_test_desktop_drop_target(x, y, ids) {
                        // Hovering Recycle Bin or a Folder on the desktop -> keep dragged icons at orig pos & show ghost
                        self.hovered_desktop_drop_id = Some(drop_target.id);
                        for icon in &mut self.desktop_icons {
                            if ids.contains(&icon.id) {
                                if let Some(&(ox, oy)) = orig_positions.get(&icon.id) {
                                    icon.x = ox;
                                    icon.y = oy;
                                }
                            }
                        }
                    } else {
                        for icon in &mut self.desktop_icons {
                            if ids.contains(&icon.id) {
                                if let Some(&(ox, oy)) = orig_positions.get(&icon.id) {
                                    icon.x = (ox + dx)
                                        .clamp(0.0, (self.win_w as f32 - DESKTOP_TILE_W).max(0.0));
                                    icon.y = (oy + dy)
                                        .clamp(0.0, (self.win_h as f32 - DESKTOP_TILE_H).max(0.0));
                                }
                            }
                        }
                    }
                }
            }
            DragOp::FenceItems {
                start_x,
                start_y,
                curr_x,
                curr_y,
                moved,
                ..
            } => {
                *curr_x = x;
                *curr_y = y;
                if !*moved && (x - *start_x).hypot(y - *start_y) >= 5.0 {
                    *moved = true;
                }
                if *moved {
                    self.hovered_frame_id = None;
                    self.hovered_tab_id = None;
                    self.hovered_desktop_drop_id = None;
                    if let Some(fi) = self.hit_test_frame(x, y) {
                        let f = &self.frames[fi];
                        self.hovered_frame_id = Some(f.id.clone());
                        self.hovered_tab_id = self.hit_test_tab_pill(f, x, y);
                    } else if let Some(drop_target) = self.hit_test_desktop_drop_target(x, y, &[]) {
                        self.hovered_desktop_drop_id = Some(drop_target.id);
                    }
                }
            }
            DragOp::Tab {
                start_x,
                start_y,
                curr_x,
                curr_y,
                moved,
                ..
            } => {
                *curr_x = x;
                *curr_y = y;
                if !*moved && (x - *start_x).hypot(y - *start_y) >= 8.0 {
                    *moved = true;
                }
                if *moved {
                    self.hovered_frame_id = self.hit_test_frame(x, y).map(|fi| self.frames[fi].id.clone());
                    self.hovered_tab_id = None;
                    self.hovered_desktop_drop_id = None;
                }
            }
        }

        self.drag = Some(drag);
        self.repaint();
    }

    fn on_lbutton_up(&mut self, x: f32, y: f32) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        unsafe {
            let _ = ReleaseCapture();
        }
        self.hovered_frame_id = None;
        self.hovered_tab_id = None;
        self.hovered_desktop_drop_id = None;

        match drag {
            DragOp::Marquee { .. } | DragOp::FrameMarquee { .. } => {}
            DragOp::FrameMove { frame_id, .. } | DragOp::FrameResize { frame_id, .. } => {
                if let Some(f) = self.frames.iter().find(|f| f.id == frame_id).cloned() {
                    self.db.update_frame(&f);
                }
            }
            DragOp::DesktopIcons {
                ids,
                moved,
                clicked_id,
                was_multi_selected,
                ..
            } => {
                if !moved {
                    if was_multi_selected {
                        self.selected_desktop_ids.clear();
                        self.selected_desktop_ids.insert(clicked_id);
                    }
                } else if let Some(fi) = self.hit_test_frame(x, y) {
                    let frame = self.frames[fi].clone();
                    // Check if dropped directly onto a folder or Recycle Bin item inside the frame!
                    if let Some((_, _, _, target_path)) = self.hit_test_fence_item(&frame, x, y) {
                        if target_path.eq_ignore_ascii_case(shell::SHELL_RECYCLE_BIN) {
                            let to_delete: Vec<(String, String)> = self
                                .desktop_icons
                                .iter()
                                .filter(|i| ids.contains(&i.id) && !i.is_system)
                                .map(|i| (i.id.clone(), i.target_path.clone()))
                                .collect();
                            for (id, p) in to_delete {
                                if shell::delete_to_recycle_bin(&p) {
                                    self.db.delete_desktop_position(&id);
                                    self.db.delete_items_by_path(&p);
                                }
                            }
                            self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                            self.selected_desktop_ids.clear();
                            self.reload_all();
                            self.repaint();
                            return;
                        } else if Path::new(&target_path).is_dir() {
                            let to_move: Vec<(String, String)> = self
                                .desktop_icons
                                .iter()
                                .filter(|i| ids.contains(&i.id) && !i.is_system)
                                .map(|i| (i.id.clone(), i.target_path.clone()))
                                .collect();
                            for (id, p) in to_move {
                                if shell::move_path_into_folder(&p, &target_path) {
                                    self.db.delete_desktop_position(&id);
                                    self.db.delete_items_by_path(&p);
                                }
                            }
                            self.selected_desktop_ids.clear();
                            self.reload_all();
                            self.repaint();
                            return;
                        }
                    }

                    let target_tab_id = self
                        .hit_test_tab_pill(&frame, x, y)
                        .unwrap_or_else(|| frame.active_tab_id.clone());
                    // If target tab is currently drilled into a folder, move the dropped files into that folder on disk!
                    if let Some(dest_dir) = self.current_browse_dir(&target_tab_id).cloned() {
                        let dest_str = dest_dir.to_string_lossy().to_string();
                        let to_move: Vec<(String, String)> = self
                            .desktop_icons
                            .iter()
                            .filter(|i| ids.contains(&i.id) && !i.is_system)
                            .map(|i| (i.id.clone(), i.target_path.clone()))
                            .collect();
                        for (id, p) in to_move {
                            if shell::move_path_into_folder(&p, &dest_str) {
                                self.db.delete_desktop_position(&id);
                                self.db.delete_items_by_path(&p);
                            }
                        }
                        self.selected_desktop_ids.clear();
                        self.refresh_active_browse_folders();
                        self.reload_all();
                        self.repaint();
                        return;
                    }
                    let entries: Vec<_> = self
                        .desktop_icons
                        .iter()
                        .filter(|i| ids.contains(&i.id))
                        .map(|i| (i.kind, i.label.clone(), i.target_path.clone()))
                        .collect();
                    self.db.add_items_to_tab(&target_tab_id, &entries);
                    self.selected_desktop_ids.clear();
                    self.reload_all();
                } else if let Some(drop_target) = self.hit_test_desktop_drop_target(x, y, &ids) {
                    let dragged_items: Vec<(String, String)> = self
                        .desktop_icons
                        .iter()
                        .filter(|i| ids.contains(&i.id) && !i.is_system)
                        .map(|i| (i.id.clone(), i.target_path.clone()))
                        .collect();
                    if drop_target.is_recycle_bin {
                        for (id, p) in dragged_items {
                            if shell::delete_to_recycle_bin(&p) {
                                self.db.delete_desktop_position(&id);
                                self.db.delete_items_by_path(&p);
                            }
                        }
                        self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                    } else {
                        for (id, p) in dragged_items {
                            if shell::move_path_into_folder(&p, &drop_target.target_path) {
                                self.db.delete_desktop_position(&id);
                                self.db.delete_items_by_path(&p);
                            }
                        }
                    }
                    self.selected_desktop_ids.clear();
                    self.reload_all();
                } else if self.settings.auto_arrange {
                    self.reload_desktop_icons();
                } else {
                    let moves: Vec<(String, f32, f32)> = self
                        .desktop_icons
                        .iter()
                        .filter(|i| ids.contains(&i.id))
                        .map(|i| (i.id.clone(), i.x.round(), i.y.round()))
                        .collect();
                    self.db.save_desktop_positions(&moves);
                }
            }
            DragOp::FenceItems {
                item_ids,
                source_tab_id,
                moved,
                clicked_id,
                was_multi_selected,
                ..
            } => {
                if !moved {
                    if was_multi_selected {
                        self.selected_fence_item_ids.clear();
                        self.selected_fence_item_ids.insert(clicked_id.clone());
                        self.last_selected_fence_item_id = Some(clicked_id);
                    }
                } else if let Some(fi) = self.hit_test_frame(x, y) {
                    let frame = self.frames[fi].clone();
                    // Check if dropped onto a folder or Recycle Bin inside the frame
                    if let Some((hit_item_id, _, _, hit_target)) =
                        self.hit_test_fence_item(&frame, x, y)
                    {
                        if !item_ids.contains(&hit_item_id) {
                            let src_paths: Vec<String> = self
                                .frames
                                .iter()
                                .flat_map(|f| f.tabs.iter())
                                .flat_map(|t| t.items.iter())
                                .filter(|i| {
                                    item_ids.contains(&i.id)
                                        && !shell::is_virtual_shell_target(&i.target_path)
                                })
                                .map(|i| i.target_path.clone())
                                .collect();
                            if hit_target.eq_ignore_ascii_case(shell::SHELL_RECYCLE_BIN) {
                                for p in src_paths {
                                    if shell::delete_to_recycle_bin(&p) {
                                        let key = shell::normalize_path_key(Path::new(&p));
                                        self.db.delete_desktop_position(&key);
                                        self.db.delete_items_by_path(&p);
                                    }
                                }
                                self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                                self.selected_fence_item_ids.clear();
                                self.reload_all();
                                self.repaint();
                                return;
                            } else if Path::new(&hit_target).is_dir() {
                                for p in src_paths {
                                    if shell::move_path_into_folder(&p, &hit_target) {
                                        let key = shell::normalize_path_key(Path::new(&p));
                                        self.db.delete_desktop_position(&key);
                                        self.db.delete_items_by_path(&p);
                                    }
                                }
                                self.selected_fence_item_ids.clear();
                                self.reload_all();
                                self.repaint();
                                return;
                            }
                        }
                    }

                    let target_tab_id = self
                        .hit_test_tab_pill(&frame, x, y)
                        .unwrap_or_else(|| frame.active_tab_id.clone());
                    if target_tab_id != source_tab_id {
                        for id in &item_ids {
                            self.db.move_item_to_tab(id, &target_tab_id);
                        }
                        self.selected_fence_item_ids.clear();
                        self.reload_all();
                    } else if let Some((_, insert_idx)) =
                        self.hit_test_fence_insert_index(&frame, x, y)
                    {
                        if let Some(tab) = frame.tabs.iter().find(|t| t.id == source_tab_id) {
                            let sort = self.tab_sorts.get(&tab.id).copied().unwrap_or_default();
                            let ordered: Vec<String> = sorted_items_slice(
                                &tab.items,
                                tab.view_mode,
                                sort,
                                &self.file_meta,
                            )
                            .iter()
                            .map(|i| i.id.clone())
                            .collect();

                            let dragged_in_order: Vec<String> = ordered
                                .iter()
                                .filter(|id| item_ids.contains(id))
                                .cloned()
                                .collect();
                            let mut remaining: Vec<String> = Vec::with_capacity(ordered.len());
                            let mut adjusted_insert = insert_idx.min(ordered.len());
                            for (idx, id) in ordered.iter().enumerate() {
                                if item_ids.contains(id) {
                                    if idx < insert_idx {
                                        adjusted_insert = adjusted_insert.saturating_sub(1);
                                    }
                                } else {
                                    remaining.push(id.clone());
                                }
                            }
                            let pos = adjusted_insert.min(remaining.len());
                            let mut new_order = Vec::with_capacity(ordered.len());
                            new_order.extend_from_slice(&remaining[..pos]);
                            new_order.extend(dragged_in_order);
                            new_order.extend_from_slice(&remaining[pos..]);

                            self.tab_sorts.remove(&source_tab_id);
                            self.db.reorder_items(&new_order);
                            self.reload_all();
                        }
                    }
                } else if let Some(drop_target) = self.hit_test_desktop_drop_target(x, y, &[]) {
                    // Dragged from fence directly onto Recycle Bin or a Desktop Folder!
                    let src_paths: Vec<String> = self
                        .frames
                        .iter()
                        .flat_map(|f| f.tabs.iter())
                        .flat_map(|t| t.items.iter())
                        .filter(|i| {
                            item_ids.contains(&i.id)
                                && !shell::is_virtual_shell_target(&i.target_path)
                        })
                        .map(|i| i.target_path.clone())
                        .collect();
                    if drop_target.is_recycle_bin {
                        for p in src_paths {
                            if shell::delete_to_recycle_bin(&p) {
                                let key = shell::normalize_path_key(Path::new(&p));
                                self.db.delete_desktop_position(&key);
                                self.db.delete_items_by_path(&p);
                            }
                        }
                        self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                    } else {
                        for p in src_paths {
                            if shell::move_path_into_folder(&p, &drop_target.target_path) {
                                let key = shell::normalize_path_key(Path::new(&p));
                                self.db.delete_desktop_position(&key);
                                self.db.delete_items_by_path(&p);
                            }
                        }
                    }
                    self.selected_fence_item_ids.clear();
                    self.reload_all();
                } else {
                    // Dragged out of fence onto open desktop!
                    let mut dropped_keys = Vec::new();
                    for id in &item_ids {
                        for f in &self.frames {
                            for t in &f.tabs {
                                if let Some(it) = t.items.iter().find(|i| &i.id == id) {
                                    dropped_keys.push(shell::normalize_path_key(Path::new(
                                        &it.target_path,
                                    )));
                                }
                            }
                        }
                        self.db.delete_item(id);
                    }
                    let moves: Vec<(String, f32, f32)> = dropped_keys
                        .into_iter()
                        .enumerate()
                        .map(|(idx, key)| {
                            (
                                key,
                                (x - DESKTOP_TILE_W * 0.5 + (idx as f32) * 16.0)
                                    .max(0.0)
                                    .round(),
                                (y - DESKTOP_TILE_H * 0.5 + (idx as f32) * 16.0)
                                    .max(0.0)
                                    .round(),
                            )
                        })
                        .collect();
                    self.db.save_desktop_positions(&moves);
                    self.selected_fence_item_ids.clear();
                    self.reload_all();
                }
            }
            DragOp::Tab {
                tab_id,
                source_frame_id,
                label,
                moved,
                was_active_browsing,
                ..
            } => {
                if !moved {
                    if was_active_browsing {
                        self.reset_folder_in_tab(&tab_id);
                    }
                } else if let Some(fi) = self.hit_test_frame(x, y) {
                    let target_frame = self.frames[fi].clone();
                    if target_frame.id != source_frame_id {
                        // Move tab to a different frame
                        let src_tab_count = self
                            .frames
                            .iter()
                            .find(|f| f.id == source_frame_id)
                            .map(|f| f.tabs.len())
                            .unwrap_or(0);
                        self.db.move_tab_to_frame(&tab_id, &target_frame.id);
                        if src_tab_count <= 1 {
                            self.db.delete_frame(&source_frame_id);
                        }
                        self.reload_all();
                    } else if target_frame.tabs.len() > 1 {
                        // Reorder tab within the same frame based on drop X position
                        let mut others: Vec<(String, f32)> = Vec::new();
                        let mut tx = target_frame.x + 8.0;
                        for t in &target_frame.tabs {
                            let tw = renderer::tab_pill_width(t);
                            let mid = tx + tw * 0.5;
                            if t.id != tab_id {
                                others.push((t.id.clone(), mid));
                            }
                            tx += tw + 5.0;
                        }
                        let mut new_order: Vec<String> = Vec::with_capacity(target_frame.tabs.len());
                        let mut inserted = false;
                        for (oid, mid) in others {
                            if !inserted && x < mid {
                                new_order.push(tab_id.clone());
                                inserted = true;
                            }
                            new_order.push(oid);
                        }
                        if !inserted {
                            new_order.push(tab_id.clone());
                        }
                        self.db.reorder_tabs(&new_order);
                        self.reload_all();
                    }
                } else {
                    // Dropped outside all frames -> detach tab into a brand-new frame (or move single-tab frame)
                    if let Some(src_frame) =
                        self.frames.iter().find(|f| f.id == source_frame_id).cloned()
                    {
                        let new_w = src_frame.width.clamp(300.0, 560.0);
                        let new_h = src_frame.height.clamp(220.0, 420.0);
                        let nx = (x - 100.0).clamp(0.0, (self.win_w as f32 - new_w).max(0.0));
                        let ny = (y - 40.0).clamp(0.0, (self.win_h as f32 - new_h).max(0.0));
                        if src_frame.tabs.len() > 1 {
                            let _ = self.db.detach_tab_to_new_frame(
                                &tab_id,
                                &label,
                                nx,
                                ny,
                                new_w,
                                new_h,
                                src_frame.tint_color,
                                src_frame.opacity,
                            );
                            self.reload_all();
                        } else if let Some(f) =
                            self.frames.iter_mut().find(|f| f.id == source_frame_id)
                        {
                            f.x = nx;
                            f.y = ny;
                            let clone = f.clone();
                            self.db.update_frame(&clone);
                        }
                    }
                }
            }
        }
        self.repaint();
    }

    fn on_lbutton_dblclk(&mut self, x: f32, y: f32) {
        if let Some(fi) = self.hit_test_frame(x, y) {
            let frame = self.frames[fi].clone();
            if y <= frame.y + HEADER_H {
                self.toggle_frame_rollup(fi);
                return;
            }
            if let Some(tab_id) = self.hit_test_tab_pill(&frame, x, y) {
                if let Some(tab) = frame.tabs.iter().find(|t| t.id == tab_id) {
                    if let Some(new_name) =
                        rename_dialog::prompt_rename(self.hwnd, "Rename Tab", &tab.label)
                    {
                        if let Some(t) = self.frames[fi].tabs.iter_mut().find(|t| t.id == tab_id) {
                            t.label = new_name;
                            let clone = t.clone();
                            self.db.update_tab(&clone);
                            self.repaint();
                        }
                    }
                }
                return;
            }
            if let Some((_, tab_id, _, target)) = self.hit_test_fence_item(&frame, x, y) {
                if !shell::is_virtual_shell_target(&target) && Path::new(&target).is_dir() {
                    // Drill directly into the folder inside this tab!
                    self.enter_folder_in_tab(&tab_id, PathBuf::from(&target));
                } else {
                    shell::launch_target(&target);
                }
            }
            return;
        }
        if let Some(di) = self.hit_test_desktop_icon(x, y) {
            let target = self.desktop_icons[di].target_path.clone();
            shell::launch_target(&target);
        }
    }

    fn on_mouse_wheel(&mut self, delta: i16) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let x = (pt.x - self.win_x) as f32;
        let y = (pt.y - self.win_y) as f32;
        let Some(fi) = self.hit_test_frame(x, y) else {
            return;
        };
        let frame = &self.frames[fi];
        if frame.rolled_up {
            return;
        }
        let Some(tab) = frame
            .tabs
            .iter()
            .find(|t| t.id == frame.active_tab_id)
            .or_else(|| frame.tabs.first())
        else {
            return;
        };
        let body_h = (frame.y + frame.height - self.frame_body_top(frame)).max(40.0);
        let item_count = self.effective_tab_items(tab).len();
        let content_h = match tab.view_mode {
            TabViewMode::Grid => {
                let inner_w = (frame.width - 16.0).max(GRID_TILE_W);
                let cols = ((inner_w / GRID_TILE_W).floor() as usize).max(1);
                let rows = (item_count + cols - 1) / cols;
                (rows as f32) * GRID_TILE_H + 16.0
            }
            TabViewMode::Details => DETAIL_HEADER_H + (item_count as f32) * DETAIL_ROW_H + 8.0,
        };
        let max_scroll = (content_h - body_h).max(0.0);
        let curr = self.tab_scrolls.get(&tab.id).copied().unwrap_or(0.0);
        let step = if delta > 0 { -48.0 } else { 48.0 };
        let next = (curr + step).clamp(0.0, max_scroll);
        if (next - curr).abs() > 0.5 {
            self.tab_scrolls.insert(tab.id.clone(), next);
            self.repaint();
        }
    }

    fn on_rbutton_up(&mut self, x: f32, y: f32) {
        if let Some(fi) = self.hit_test_frame(x, y) {
            let frame = self.frames[fi].clone();
            // Right-click on a fence item
            if let Some((item_id, _, _, target_path)) = self.hit_test_fence_item(&frame, x, y) {
                if !self.selected_fence_item_ids.contains(&item_id) {
                    self.selected_fence_item_ids.clear();
                    self.selected_fence_item_ids.insert(item_id.clone());
                    self.last_selected_fence_item_id = Some(item_id.clone());
                    self.repaint();
                }
                self.show_fence_item_menu(&item_id, &target_path);
                return;
            }
            // Right-click on a tab pill
            if let Some(tab_id) = self.hit_test_tab_pill(&frame, x, y) {
                self.show_tab_menu(fi, &tab_id);
                return;
            }
            // Right-click on frame header/body
            self.show_frame_menu(fi);
            return;
        }

        if let Some(di) = self.hit_test_desktop_icon(x, y) {
            let icon = self.desktop_icons[di].clone();
            if !self.selected_desktop_ids.contains(&icon.id) {
                self.selected_desktop_ids.clear();
                self.selected_desktop_ids.insert(icon.id.clone());
                self.repaint();
            }
            self.show_desktop_icon_menu(&icon);
            return;
        }

        if !self.selected_desktop_ids.is_empty() || !self.selected_fence_item_ids.is_empty() {
            self.selected_desktop_ids.clear();
            self.selected_fence_item_ids.clear();
            self.repaint();
        }
        self.show_empty_desktop_menu(x, y);
    }

    fn on_key_down(&mut self, vk: u16) {
        if vk == VK_BACK.0 {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            let x = (pt.x - self.win_x) as f32;
            let y = (pt.y - self.win_y) as f32;
            if let Some(fi) = self.hit_test_frame(x, y) {
                let tid = self.frames[fi].active_tab_id.clone();
                if self.pop_folder_in_tab(&tid) {
                    return;
                }
            }
            // Fallback: pop any currently browsing tab
            if let Some(tid) = self.tab_browse.keys().next().cloned() {
                self.pop_folder_in_tab(&tid);
            }
            return;
        }
        if vk == VK_DELETE.0 && !self.selected_fence_item_ids.is_empty() {
            let targets: Vec<String> = self
                .frames
                .iter()
                .flat_map(|f| f.tabs.iter())
                .flat_map(|t| t.items.iter())
                .filter(|i| {
                    self.selected_fence_item_ids.contains(&i.id)
                        && !shell::is_virtual_shell_target(&i.target_path)
                })
                .map(|i| i.target_path.clone())
                .collect();
            for path in targets {
                if shell::delete_to_recycle_bin(&path) {
                    let key = shell::normalize_path_key(Path::new(&path));
                    self.db.delete_desktop_position(&key);
                    self.db.delete_items_by_path(&path);
                }
            }
            self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
            self.selected_fence_item_ids.clear();
            self.reload_all();
            self.repaint();
            return;
        }
        if vk == VK_RETURN.0 && self.selected_fence_item_ids.len() == 1 {
            let target = self
                .frames
                .iter()
                .flat_map(|f| f.tabs.iter())
                .flat_map(|t| t.items.iter())
                .find(|i| self.selected_fence_item_ids.contains(&i.id))
                .map(|i| i.target_path.clone());
            if let Some(p) = target {
                shell::launch_target(&p);
            }
            return;
        }
        if vk == VK_DELETE.0 && !self.selected_desktop_ids.is_empty() {
            let targets: Vec<(String, String)> = self
                .desktop_icons
                .iter()
                .filter(|i| self.selected_desktop_ids.contains(&i.id) && !i.is_system)
                .map(|i| (i.id.clone(), i.target_path.clone()))
                .collect();
            for (id, path) in targets {
                if shell::delete_to_recycle_bin(&path) {
                    self.db.delete_desktop_position(&id);
                    self.db.delete_items_by_path(&path);
                }
            }
            self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
            self.selected_desktop_ids.clear();
            self.reload_all();
            self.repaint();
        } else if vk == VK_RETURN.0 && self.selected_desktop_ids.len() == 1 {
            if let Some(icon) = self
                .desktop_icons
                .iter()
                .find(|i| self.selected_desktop_ids.contains(&i.id))
            {
                shell::launch_target(&icon.target_path);
            }
        } else if vk == b'A' as u16 && is_key_down(VK_CONTROL.0) {
            self.selected_desktop_ids = self.desktop_icons.iter().map(|i| i.id.clone()).collect();
            self.repaint();
        }
    }

    fn run_popup_menu(&self, items: &[(u32, &str, bool)]) -> Option<u32> {
        unsafe {
            let hmenu = CreatePopupMenu().ok()?;
            for &(id, text, checked) in items {
                if id == 0 {
                    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                } else {
                    let w_txt = shell::to_wide_null(text);
                    let flags = MF_STRING | if checked { MF_CHECKED } else { Default::default() };
                    let _ = AppendMenuW(hmenu, flags, id as usize, PCWSTR(w_txt.as_ptr()));
                }
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.menu_hwnd);
            let cmd = TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.menu_hwnd,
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

    fn show_empty_desktop_menu(&mut self, x: f32, y: f32) {
        let cmd = unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(hmenu, MF_STRING, 1, w!("New Frame Here"));
            let _ = AppendMenuW(hmenu, MF_STRING, 8, w!("New Folder Portal..."));
            shell_menu::set_menu_item_icon(hmenu, 8, "folder", true);
            let _ = AppendMenuW(hmenu, MF_STRING, 9, w!("Magic Sort Icons"));
            shell_menu::append_new_submenu(hmenu);

            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                hmenu,
                MF_STRING
                    | if self.settings.auto_arrange {
                        MF_CHECKED
                    } else {
                        Default::default()
                    },
                3,
                w!("Auto Arrange Icons"),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING
                    | if !self.settings.auto_arrange {
                        MF_CHECKED
                    } else {
                        Default::default()
                    },
                4,
                w!("Freehand Placement"),
            );
            let _ = AppendMenuW(hmenu, MF_STRING, 5, w!("Refresh Desktop"));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(hmenu, MF_STRING, 6, w!("Display Settings"));
            let _ = AppendMenuW(hmenu, MF_STRING, 7, w!("Personalize"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.menu_hwnd);
            let c = TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.menu_hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);
            if c.as_bool() {
                Some(c.0 as u32)
            } else {
                None
            }
        };

        match cmd {
            Some(1) => {
                let _ = self.db.create_frame("New Frame", x, y, 420.0, 300.0);
                self.reload_all();
                self.repaint();
            }
            Some(8) => {
                let picked =
                    shell::pick_folder_dialog(self.hwnd, "Select Folder for Portal Frame");
                pin_overlay_to_bottom(self.hwnd);
                if let Some(dir) = picked {
                    let name = folder_display_name(&dir);
                    let dir_str = dir.to_string_lossy().to_string();
                    let _ = self
                        .db
                        .create_portal_frame(&name, &dir_str, x, y, 440.0, 320.0);
                    self.reload_all();
                    self.repaint();
                }
            }
            Some(9) => {
                let icons = self.desktop_icons.clone();
                if self.db.magic_sort_icons(&icons) > 0 {
                    self.reload_all();
                    self.repaint();
                }
            }
            Some(c) if (shell_menu::CMD_NEW_FOLDER..=shell_menu::CMD_NEW_CUSTOM).contains(&c) => {
                if let Some(desktop) = shell::primary_desktop_dir() {
                    if let Some(p) = shell_menu::execute_new_cmd(self.hwnd, c, &desktop) {
                        let key = shell::normalize_path_key(&p);
                        self.db.save_desktop_positions(&[(key, x.round(), y.round())]);
                        self.reload_desktop_icons();
                        self.repaint();
                    }
                }
            }
            Some(3) => {
                self.settings.auto_arrange = true;
                self.db.save_settings(&self.settings);
                self.reload_desktop_icons();
                self.repaint();
            }
            Some(4) => {
                self.settings.auto_arrange = false;
                self.db.save_settings(&self.settings);
                self.reload_desktop_icons();
                self.repaint();
            }
            Some(5) => {
                self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                self.recycle_bin_empty = shell::is_recycle_bin_empty();
                self.reload_all();
                self.repaint();
            }
            Some(6) => shell::open_windows_settings("ms-settings:display"),
            Some(7) => shell::open_windows_settings("ms-settings:personalization"),
            _ => {}
        }
    }

    fn show_desktop_icon_menu(&mut self, icon: &DesktopIcon) {
        let count = self.selected_desktop_ids.len();
        // For a single desktop icon, show the real native Windows 11 Shell IContextMenu!
        if count <= 1 {
            match shell_menu::show_native_shell_context_menu(self.menu_hwnd, &icon.target_path, &[]) {
                shell_menu::ShellMenuResult::ShellExecuted => {
                    self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                    self.reload_all();
                    self.repaint();
                    return;
                }
                shell_menu::ShellMenuResult::Cancelled => return,
                shell_menu::ShellMenuResult::Custom(_)
                | shell_menu::ShellMenuResult::Unavailable => {}
            }
        }

        let mut items: Vec<(u32, String, bool)> = Vec::new();
        if count <= 1 {
            items.push((1, "Open".into(), false));
        }
        if count <= 1 && icon.is_recycle_bin {
            items.push((2, "Empty Recycle Bin".into(), false));
        }
        if count <= 1 && !icon.is_system {
            items.push((3, "Open File Location".into(), false));
        }
        let deletable_count = self
            .desktop_icons
            .iter()
            .filter(|i| self.selected_desktop_ids.contains(&i.id) && !i.is_system)
            .count();
        if deletable_count > 0 {
            items.push((0, String::new(), false));
            items.push((
                5,
                if deletable_count > 1 {
                    format!("Magic Sort {deletable_count} Selected Icons")
                } else {
                    "Magic Sort to Frame".into()
                },
                false,
            ));
            items.push((0, String::new(), false));
            items.push((
                4,
                if deletable_count > 1 {
                    format!("Move {deletable_count} Items to Recycle Bin")
                } else {
                    "Move to Recycle Bin".into()
                },
                false,
            ));
        }
        let refs: Vec<(u32, &str, bool)> = items.iter().map(|(i, s, c)| (*i, s.as_str(), *c)).collect();
        match self.run_popup_menu(&refs) {
            Some(1) => shell::launch_target(&icon.target_path),
            Some(2) => {
                shell::empty_recycle_bin();
                self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                self.repaint();
            }
            Some(3) => shell::open_file_location(&icon.target_path),
            Some(5) => {
                let selected: Vec<DesktopIcon> = self
                    .desktop_icons
                    .iter()
                    .filter(|i| self.selected_desktop_ids.contains(&i.id) && !i.is_system)
                    .cloned()
                    .collect();
                if self.db.magic_sort_icons(&selected) > 0 {
                    self.selected_desktop_ids.clear();
                    self.reload_all();
                    self.repaint();
                }
            }
            Some(4) => {
                let targets: Vec<(String, String)> = self
                    .desktop_icons
                    .iter()
                    .filter(|i| self.selected_desktop_ids.contains(&i.id) && !i.is_system)
                    .map(|i| (i.id.clone(), i.target_path.clone()))
                    .collect();
                for (id, path) in targets {
                    if shell::delete_to_recycle_bin(&path) {
                        self.db.delete_desktop_position(&id);
                        self.db.delete_items_by_path(&path);
                    }
                }
                self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                self.selected_desktop_ids.clear();
                self.reload_all();
                self.repaint();
            }
            _ => {}
        }
    }

    fn show_fence_item_menu(&mut self, item_id: &str, target_path: &str) {
        let sel_count = self.selected_fence_item_ids.len();
        let is_browse_item = item_id.starts_with("browse::");
        if sel_count <= 1 {
            let custom_items: &[(u32, &str)] = if is_browse_item {
                &[]
            } else {
                &[(1, "Remove from Fence (Return to Desktop)")]
            };
            match shell_menu::show_native_shell_context_menu(self.menu_hwnd, target_path, custom_items) {
                shell_menu::ShellMenuResult::Custom(1) => {
                    self.db.delete_item(item_id);
                    self.selected_fence_item_ids.clear();
                    self.reload_all();
                    self.repaint();
                    return;
                }
                shell_menu::ShellMenuResult::ShellExecuted => {
                    self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                    self.refresh_active_browse_folders();
                    self.reload_all();
                    self.repaint();
                    return;
                }
                shell_menu::ShellMenuResult::Cancelled => return,
                shell_menu::ShellMenuResult::Custom(_)
                | shell_menu::ShellMenuResult::Unavailable => {}
            }
        }

        // Multi-select menu (or fallback if item missing on disk)
        let remove_lbl = if sel_count > 1 {
            format!("Remove {sel_count} Items from Fence (Return to Desktop)")
        } else {
            "Remove from Fence (Return to Desktop)".into()
        };
        let del_lbl = if sel_count > 1 {
            format!("Move {sel_count} Items to Recycle Bin")
        } else {
            "Move to Recycle Bin".into()
        };
        let mut items: Vec<(u32, String, bool)> = Vec::new();
        if sel_count <= 1 {
            items.push((1, "Open".into(), false));
        }
        items.push((3, remove_lbl, false));
        items.push((4, del_lbl, false));
        let refs: Vec<(u32, &str, bool)> = items.iter().map(|(i, s, c)| (*i, s.as_str(), *c)).collect();
        match self.run_popup_menu(&refs) {
            Some(1) => shell::launch_target(target_path),
            Some(3) => {
                let ids: Vec<String> = self.selected_fence_item_ids.iter().cloned().collect();
                for id in ids {
                    self.db.delete_item(&id);
                }
                self.selected_fence_item_ids.clear();
                self.reload_all();
                self.repaint();
            }
            Some(4) => {
                let paths: Vec<String> = self
                    .frames
                    .iter()
                    .flat_map(|f| f.tabs.iter())
                    .flat_map(|t| t.items.iter())
                    .filter(|i| {
                        self.selected_fence_item_ids.contains(&i.id)
                            && !shell::is_virtual_shell_target(&i.target_path)
                    })
                    .map(|i| i.target_path.clone())
                    .collect();
                for p in paths {
                    if shell::delete_to_recycle_bin(&p) {
                        let key = shell::normalize_path_key(Path::new(&p));
                        self.db.delete_desktop_position(&key);
                        self.db.delete_items_by_path(&p);
                    }
                }
                self.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                self.selected_fence_item_ids.clear();
                self.reload_all();
                self.repaint();
            }
            _ => {}
        }
    }

    fn show_tab_menu(&mut self, fi: usize, tab_id: &str) {
        let Some(tab) = self.frames[fi].tabs.iter().find(|t| t.id == tab_id).cloned() else {
            return;
        };
        let can_delete = self.frames[fi].tabs.len() > 1;
        let cmd = unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(hmenu, MF_STRING, 10, w!("Rename Tab..."));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                hmenu,
                MF_STRING | if tab.view_mode == TabViewMode::Grid { MF_CHECKED } else { Default::default() },
                1,
                w!("View as Icons"),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING | if tab.view_mode == TabViewMode::Details { MF_CHECKED } else { Default::default() },
                2,
                w!("View as Details List"),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

            let sort_choices: &[(&str, DetailSort)] = &[
                ("Custom (Drag to Reorder)", DetailSort { key: DetailSortKey::Position, asc: true }),
                ("Name (A → Z)", DetailSort { key: DetailSortKey::Name, asc: true }),
                ("Name (Z → A)", DetailSort { key: DetailSortKey::Name, asc: false }),
                ("Date Modified (Newest First)", DetailSort { key: DetailSortKey::Modified, asc: false }),
                ("Date Modified (Oldest First)", DetailSort { key: DetailSortKey::Modified, asc: true }),
                ("Type (A → Z)", DetailSort { key: DetailSortKey::Type, asc: true }),
                ("Size (Largest First)", DetailSort { key: DetailSortKey::Size, asc: false }),
            ];
            let cur_sort = self.tab_sorts.get(tab_id).copied().unwrap_or_default();
            if let Ok(sort_sub) = CreatePopupMenu() {
                for (idx, &(label, val)) in sort_choices.iter().enumerate() {
                    let w_lbl = shell::to_wide_null(label);
                    let flags = MF_STRING | if cur_sort == val { MF_CHECKED } else { Default::default() };
                    let _ = AppendMenuW(sort_sub, flags, 400 + idx, PCWSTR(w_lbl.as_ptr()));
                }
                let _ = AppendMenuW(hmenu, MF_POPUP, sort_sub.0 as usize, w!("Sort By"));
            }

            if let Ok(color_sub) = CreatePopupMenu() {
                for (idx, &(name, hex)) in TAB_ACCENT_PRESETS.iter().enumerate() {
                    let w_name = shell::to_wide_null(name);
                    let flags = MF_STRING | if tab.accent_color == hex { MF_CHECKED } else { Default::default() };
                    let _ = AppendMenuW(color_sub, flags, 100 + idx, PCWSTR(w_name.as_ptr()));
                }
                let _ = AppendMenuW(hmenu, MF_POPUP, color_sub.0 as usize, w!("Tab Accent Color"));
            }

            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            if tab.portal_path.is_some() {
                let _ = AppendMenuW(hmenu, MF_STRING, 20, w!("Open Portal Folder in Explorer"));
                let _ = AppendMenuW(hmenu, MF_STRING, 21, w!("Change Portal Folder..."));
                let _ = AppendMenuW(hmenu, MF_STRING, 22, w!("Unlink Folder Portal"));
            } else {
                let _ = AppendMenuW(hmenu, MF_STRING, 21, w!("Link Tab to Folder (Portal)..."));
            }

            if can_delete {
                let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                let del_text = if tab.portal_path.is_some() {
                    w!("Delete Portal Tab (Folder Untouched)")
                } else {
                    w!("Delete Tab (Items Return to Desktop)")
                };
                let _ = AppendMenuW(hmenu, MF_STRING, 4, del_text);
            }

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.menu_hwnd);
            let c = TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.menu_hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);
            if c.as_bool() { Some(c.0 as u32) } else { None }
        };

        match cmd {
            Some(10) => {
                if let Some(new_name) =
                    rename_dialog::prompt_rename(self.hwnd, "Rename Tab", &tab.label)
                {
                    if let Some(t) = self.frames[fi].tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.label = new_name;
                        let clone = t.clone();
                        self.db.update_tab(&clone);
                        self.repaint();
                    }
                }
            }
            Some(1) => {
                if let Some(t) = self.frames[fi].tabs.iter_mut().find(|t| t.id == tab_id) {
                    t.view_mode = TabViewMode::Grid;
                    let clone = t.clone();
                    self.db.update_tab(&clone);
                    self.repaint();
                }
            }
            Some(2) => {
                if let Some(t) = self.frames[fi].tabs.iter_mut().find(|t| t.id == tab_id) {
                    t.view_mode = TabViewMode::Details;
                    let clone = t.clone();
                    self.db.update_tab(&clone);
                    self.refresh_details_metadata();
                    self.repaint();
                }
            }
            Some(c) if (400..407).contains(&c) => {
                let choices = [
                    DetailSort { key: DetailSortKey::Position, asc: true },
                    DetailSort { key: DetailSortKey::Name, asc: true },
                    DetailSort { key: DetailSortKey::Name, asc: false },
                    DetailSort { key: DetailSortKey::Modified, asc: false },
                    DetailSort { key: DetailSortKey::Modified, asc: true },
                    DetailSort { key: DetailSortKey::Type, asc: true },
                    DetailSort { key: DetailSortKey::Size, asc: false },
                ];
                let val = choices[(c - 400) as usize];
                if val.key == DetailSortKey::Position {
                    self.tab_sorts.remove(tab_id);
                } else {
                    self.tab_sorts.insert(tab_id.to_string(), val);
                }
                self.refresh_details_metadata();
                self.repaint();
            }
            Some(c) if (100..100 + TAB_ACCENT_PRESETS.len() as u32).contains(&c) => {
                let hex = TAB_ACCENT_PRESETS[(c - 100) as usize].1;
                if let Some(t) = self.frames[fi].tabs.iter_mut().find(|t| t.id == tab_id) {
                    t.accent_color = hex;
                    let clone = t.clone();
                    self.db.update_tab(&clone);
                    self.repaint();
                }
            }
            Some(20) => {
                if let Some(ref dir) = tab.portal_path {
                    shell::launch_target(dir);
                }
            }
            Some(21) => {
                let picked =
                    shell::pick_folder_dialog(self.hwnd, "Select Folder for Portal Tab");
                pin_overlay_to_bottom(self.hwnd);
                if let Some(dir) = picked {
                    let dir_str = dir.to_string_lossy().to_string();
                    let name = folder_display_name(&dir);
                    if let Some(t) = self.frames[fi].tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.portal_path = Some(dir_str);
                        if t.label == "General" || t.label.starts_with("Tab ") {
                            t.label = name;
                        }
                        let clone = t.clone();
                        self.db.update_tab(&clone);
                    }
                    self.tab_browse.remove(tab_id);
                    self.browse_items.remove(tab_id);
                    self.reload_all();
                    self.repaint();
                }
            }
            Some(22) => {
                if let Some(t) = self.frames[fi].tabs.iter_mut().find(|t| t.id == tab_id) {
                    t.portal_path = None;
                    let clone = t.clone();
                    self.db.update_tab(&clone);
                }
                self.tab_browse.remove(tab_id);
                self.browse_items.remove(tab_id);
                self.reload_all();
                self.repaint();
            }
            Some(4) if can_delete => {
                self.db.delete_tab(tab_id);
                self.reload_all();
                self.repaint();
            }
            _ => {}
        }
    }

    fn show_frame_menu(&mut self, fi: usize) {
        let frame = self.frames[fi].clone();
        let opacities: &[(&str, f32)] = &[
            ("40% (Very Translucent)", 0.40),
            ("55% (Light)", 0.55),
            ("72% (Balanced)", 0.72),
            ("85% (Dark)", 0.85),
            ("95% (Nearly Solid)", 0.95),
        ];

        let cmd = unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(hmenu, MF_STRING, 1, w!("Rename Frame..."));
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                2,
                if frame.rolled_up {
                    w!("Expand Frame")
                } else {
                    w!("Roll Up Frame")
                },
            );
            let _ = AppendMenuW(hmenu, MF_STRING, 4, w!("Add Folder Portal Tab..."));
            shell_menu::set_menu_item_icon(hmenu, 4, "folder", true);
            shell_menu::append_new_submenu(hmenu);
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

            if let Ok(color_sub) = CreatePopupMenu() {
                for (idx, &(name, hex)) in FRAME_TINT_PRESETS.iter().enumerate() {
                    let w_name = shell::to_wide_null(name);
                    let flags = MF_STRING | if frame.tint_color == hex { MF_CHECKED } else { Default::default() };
                    let _ = AppendMenuW(color_sub, flags, 200 + idx, PCWSTR(w_name.as_ptr()));
                }
                let _ = AppendMenuW(hmenu, MF_POPUP, color_sub.0 as usize, w!("Frame Color"));
            }

            let active_tid_for_sort = frame.active_tab_id.clone();
            let cur_sort = self.tab_sorts.get(&active_tid_for_sort).copied().unwrap_or_default();
            let sort_choices: &[(&str, DetailSort)] = &[
                ("Custom (Drag to Reorder)", DetailSort { key: DetailSortKey::Position, asc: true }),
                ("Name (A → Z)", DetailSort { key: DetailSortKey::Name, asc: true }),
                ("Name (Z → A)", DetailSort { key: DetailSortKey::Name, asc: false }),
                ("Date Modified (Newest First)", DetailSort { key: DetailSortKey::Modified, asc: false }),
                ("Date Modified (Oldest First)", DetailSort { key: DetailSortKey::Modified, asc: true }),
                ("Type (A → Z)", DetailSort { key: DetailSortKey::Type, asc: true }),
                ("Size (Largest First)", DetailSort { key: DetailSortKey::Size, asc: false }),
            ];
            if let Ok(sort_sub) = CreatePopupMenu() {
                for (idx, &(label, val)) in sort_choices.iter().enumerate() {
                    let w_lbl = shell::to_wide_null(label);
                    let flags = MF_STRING | if cur_sort == val { MF_CHECKED } else { Default::default() };
                    let _ = AppendMenuW(sort_sub, flags, 400 + idx, PCWSTR(w_lbl.as_ptr()));
                }
                let _ = AppendMenuW(hmenu, MF_POPUP, sort_sub.0 as usize, w!("Sort By"));
            }

            if let Ok(op_sub) = CreatePopupMenu() {
                for (idx, &(name, val)) in opacities.iter().enumerate() {
                    let w_name = shell::to_wide_null(name);
                    let checked = (frame.opacity - val).abs() < 0.06;
                    let flags = MF_STRING | if checked { MF_CHECKED } else { Default::default() };
                    let _ = AppendMenuW(op_sub, flags, 300 + idx, PCWSTR(w_name.as_ptr()));
                }
                let _ = AppendMenuW(hmenu, MF_POPUP, op_sub.0 as usize, w!("Frame Opacity"));
            }

            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(hmenu, MF_STRING, 3, w!("Delete Frame (Items Return to Desktop)"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.menu_hwnd);
            let c = TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.menu_hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);
            if c.as_bool() { Some(c.0 as u32) } else { None }
        };

        match cmd {
            Some(1) => {
                if let Some(new_title) =
                    rename_dialog::prompt_rename(self.hwnd, "Rename Frame", &frame.title)
                {
                    self.frames[fi].title = new_title;
                    let f = self.frames[fi].clone();
                    self.db.update_frame(&f);
                    self.repaint();
                }
            }
            Some(2) => {
                self.toggle_frame_rollup(fi);
            }
            Some(4) => {
                let picked =
                    shell::pick_folder_dialog(self.hwnd, "Select Folder for Portal Tab");
                pin_overlay_to_bottom(self.hwnd);
                if let Some(dir) = picked {
                    let name = folder_display_name(&dir);
                    let dir_str = dir.to_string_lossy().to_string();
                    let accent = TAB_ACCENTS[frame.tabs.len() % TAB_ACCENTS.len()];
                    if let Ok(new_tab_id) =
                        self.db.create_portal_tab(&frame.id, &name, &dir_str, accent)
                    {
                        self.frames[fi].active_tab_id = new_tab_id;
                        let f = self.frames[fi].clone();
                        self.db.update_frame(&f);
                        self.reload_all();
                        self.repaint();
                    }
                }
            }
            Some(c) if (shell_menu::CMD_NEW_FOLDER..=shell_menu::CMD_NEW_CUSTOM).contains(&c) => {
                let active_tid = frame.active_tab_id.clone();
                if let Some(dir) = self.current_browse_dir(&active_tid).cloned() {
                    // Drilled inside a subfolder -> create directly inside that folder
                    if shell_menu::execute_new_cmd(self.hwnd, c, &dir).is_some() {
                        self.refresh_active_browse_folders();
                        self.refresh_details_metadata();
                        self.repaint();
                    }
                } else if let Some(portal_dir) = frame
                    .tabs
                    .iter()
                    .find(|t| t.id == active_tid)
                    .and_then(|t| t.portal_path.clone())
                {
                    // Active tab is a Folder Portal -> create directly inside the portal directory
                    if shell_menu::execute_new_cmd(self.hwnd, c, Path::new(&portal_dir)).is_some() {
                        self.reload_all();
                        self.repaint();
                    }
                } else if let Some(desktop) = shell::primary_desktop_dir() {
                    // Regular tab -> create on Desktop and add immediately into this tab
                    if let Some(p) = shell_menu::execute_new_cmd(self.hwnd, c, &desktop) {
                        let (kind, label) = shell::classify_path(&p);
                        let path_str = p.to_string_lossy().to_string();
                        self.db.add_items_to_tab(&active_tid, &[(kind, label, path_str)]);
                        self.reload_all();
                        self.repaint();
                    }
                }
            }
            Some(c) if (200..200 + FRAME_TINT_PRESETS.len() as u32).contains(&c) => {
                self.frames[fi].tint_color = FRAME_TINT_PRESETS[(c - 200) as usize].1;
                let f = self.frames[fi].clone();
                self.db.update_frame(&f);
                self.repaint();
            }
            Some(c) if (400..407).contains(&c) => {
                let choices = [
                    DetailSort { key: DetailSortKey::Position, asc: true },
                    DetailSort { key: DetailSortKey::Name, asc: true },
                    DetailSort { key: DetailSortKey::Name, asc: false },
                    DetailSort { key: DetailSortKey::Modified, asc: false },
                    DetailSort { key: DetailSortKey::Modified, asc: true },
                    DetailSort { key: DetailSortKey::Type, asc: true },
                    DetailSort { key: DetailSortKey::Size, asc: false },
                ];
                let val = choices[(c - 400) as usize];
                let active_tid = frame.active_tab_id.clone();
                if val.key == DetailSortKey::Position {
                    self.tab_sorts.remove(&active_tid);
                } else {
                    self.tab_sorts.insert(active_tid, val);
                }
                self.refresh_details_metadata();
                self.repaint();
            }
            Some(c) if (300..300 + opacities.len() as u32).contains(&c) => {
                self.frames[fi].opacity = opacities[(c - 300) as usize].1;
                let f = self.frames[fi].clone();
                self.db.update_frame(&f);
                self.repaint();
            }
            Some(3) => {
                self.db.delete_frame(&frame.id);
                self.reload_all();
                self.repaint();
            }
            _ => {}
        }
    }

    fn on_tray_command(&mut self, cmd: u32) {
        match cmd {
            CMD_TRAY_NEW_FRAME => {
                let offset = (self.frames.len() as f32) * 28.0;
                let _ = self.db.create_frame(
                    "New Frame",
                    460.0 + (offset % 200.0),
                    80.0 + (offset % 160.0),
                    420.0,
                    300.0,
                );
                self.settings.hidden = false;
                self.db.save_settings(&self.settings);
                self.reload_all();
                self.repaint();
            }
            CMD_TRAY_MAGIC_SORT => {
                let icons = self.desktop_icons.clone();
                if self.db.magic_sort_icons(&icons) > 0 {
                    self.settings.hidden = false;
                    self.db.save_settings(&self.settings);
                    self.reload_all();
                    self.repaint();
                }
            }
            CMD_TRAY_LOCK => {
                self.settings.locked = !self.settings.locked;
                self.db.save_settings(&self.settings);
            }
            CMD_TRAY_HIDE => {
                self.settings.hidden = !self.settings.hidden;
                self.db.save_settings(&self.settings);
                unsafe {
                    let _ = ShowWindow(
                        self.hwnd,
                        if self.settings.hidden {
                            SW_HIDE
                        } else {
                            SW_SHOWNOACTIVATE
                        },
                    );
                }
                if !self.settings.hidden {
                    self.repaint();
                }
            }
            CMD_TRAY_AUTO_ARRANGE => {
                self.settings.auto_arrange = !self.settings.auto_arrange;
                self.db.save_settings(&self.settings);
                self.reload_desktop_icons();
                self.repaint();
            }
            CMD_TRAY_STARTUP => {
                let curr = shell::is_run_on_startup_enabled();
                let _ = shell::set_run_on_startup(!curr);
            }
            CMD_TRAY_TOGGLE_WIN_ICONS => {
                let vis = shell::are_native_desktop_icons_visible().unwrap_or(false);
                shell::set_native_desktop_icons_visible(!vis);
            }
            CMD_TRAY_QUIT => {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            _ => {}
        }
    }
}

fn pin_overlay_to_bottom(overlay_hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            overlay_hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    ensure_overlay_above_shell(overlay_hwnd);
}

fn ensure_overlay_above_shell(overlay_hwnd: HWND) {
    IN_ZORDER.with(|g| {
        if g.get() {
            return;
        }
        g.set(true);
        unsafe {
            let progman = GetShellWindow();
            let mut worker = FindWindowExW(HWND::default(), HWND::default(), w!("WorkerW"), None)
                .unwrap_or_default();
            let mut shell_worker = None;
            let mut steps = 0;
            while !worker.is_invalid() && !worker.0.is_null() && steps < 128 {
                if let Ok(dv) = FindWindowExW(worker, HWND::default(), w!("SHELLDLL_DefView"), None)
                {
                    if !dv.is_invalid() && !dv.0.is_null() {
                        shell_worker = Some(worker);
                        break;
                    }
                }
                worker =
                    FindWindowExW(HWND::default(), worker, w!("WorkerW"), None).unwrap_or_default();
                steps += 1;
            }

            let mut cur = GetWindow(overlay_hwnd, GW_HWNDPREV).ok();
            let mut s = 0;
            while let Some(h) = cur {
                if h.is_invalid() || h.0.is_null() || s >= 512 {
                    break;
                }
                if !progman.is_invalid() && h == progman {
                    let _ = SetWindowPos(
                        progman,
                        overlay_hwnd,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                if let Some(w) = shell_worker {
                    if h == w {
                        let _ = SetWindowPos(
                            w,
                            overlay_hwnd,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
                cur = GetWindow(h, GW_HWNDPREV).ok();
                s += 1;
            }
        }
        g.set(false);
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0 {
                let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                let vis = (wp.flags & (SWP_HIDEWINDOW | SWP_SHOWWINDOW)) != SET_WINDOW_POS_FLAGS(0);
                if !vis {
                    wp.flags &= !SWP_NOZORDER;
                    wp.hwndInsertAfter = HWND_BOTTOM;
                }
            }
            let res = DefWindowProcW(hwnd, msg, wparam, lparam);
            ensure_overlay_above_shell(hwnd);
            res
        }
        WM_WINDOWPOSCHANGED => {
            let res = DefWindowProcW(hwnd, msg, wparam, lparam);
            ensure_overlay_above_shell(hwnd);
            res
        }
        WM_DISPLAYCHANGE => {
            let (vx, vy, vw, vh) = get_virtual_rect();
            let _ = SetWindowPos(hwnd, HWND_BOTTOM, vx, vy, vw, vh, SWP_NOACTIVATE);
            ensure_overlay_above_shell(hwnd);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.win_x = vx;
                        app.win_y = vy;
                        app.win_w = vw;
                        app.win_h = vh;
                        app.work_rects = get_monitor_work_rects(vx, vy);
                        app.renderer.resize(vw, vh);
                        app.reload_desktop_icons();
                        app.repaint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = loword_i16(lparam);
            let y = hiword_i16(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.on_lbutton_down(x, y);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) == 1 {
                // HTCLIENT
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let cursor_id = APP.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|g| {
                            g.as_ref().map(|app| {
                                let x = (pt.x - app.win_x) as f32;
                                let y = (pt.y - app.win_y) as f32;
                                app.cursor_for_point(x, y)
                            })
                        })
                        .unwrap_or(IDC_ARROW)
                });
                if let Ok(hcur) = LoadCursorW(None, cursor_id) {
                    let _ = SetCursor(hcur);
                }
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x = loword_i16(lparam);
            let y = hiword_i16(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.on_mouse_move(x, y);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = loword_i16(lparam);
            let y = hiword_i16(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.on_lbutton_up(x, y);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let x = loword_i16(lparam);
            let y = hiword_i16(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.on_lbutton_dblclk(x, y);
                    }
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = loword_i16(lparam);
            let y = hiword_i16(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.on_rbutton_up(x, y);
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = (wparam.0 & 0xFFFF) as u16;
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.on_key_down(vk);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.on_mouse_wheel(delta);
                    }
                }
            });
            LRESULT(0)
        }
        WM_XBUTTONUP => {
            let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
            if xbtn == 1 {
                // Mouse Back button -> go up one folder level
                let x = loword_i16(lparam);
                let y = hiword_i16(lparam);
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(app) = guard.as_mut() {
                            if let Some(fi) = app.hit_test_frame(x, y) {
                                let tid = app.frames[fi].active_tab_id.clone();
                                app.pop_folder_in_tab(&tid);
                            }
                        }
                    }
                });
            }
            LRESULT(1)
        }
        WM_DESKTOP_CHANGED => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.refresh_active_browse_folders();
                        app.reload_all();
                        app.repaint();
                    }
                }
            });
            LRESULT(0)
        }
        WM_TRAYICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                let cmd = APP.with(|cell| {
                    cell.try_borrow().ok().and_then(|g| {
                        g.as_ref()
                            .and_then(|app| tray::show_tray_menu(app.menu_hwnd, &app.settings))
                    })
                });
                if let Some(c) = cmd {
                    APP.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            if let Some(app) = guard.as_mut() {
                                app.on_tray_command(c);
                            }
                        }
                    });
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == 1 {
                let now_empty = shell::is_recycle_bin_empty();
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(app) = guard.as_mut() {
                            if app.recycle_bin_empty != now_empty {
                                app.recycle_bin_empty = now_empty;
                                app.icons.invalidate(shell::SHELL_RECYCLE_BIN);
                                app.repaint();
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, 1);
            tray::remove_tray_icon(hwnd);
            shell::restore_native_desktop_icons_if_hidden();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run() {
    // Single-instance guard so Windows startup + manual launch never spawn duplicates
    let _single_instance_mutex = unsafe {
        let m = CreateMutexW(None, false, w!("Local\\Folio_SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        m
    };

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    shell_menu::enable_native_menu_theme();

    let db = Database::open_default().expect("Failed to open SQLite database");
    let settings = db.load_settings();
    let (vx, vy, vw, vh) = get_virtual_rect();

    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let class_name = w!("FolioOverlay");
    let wc = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            class_name,
            w!(""),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            hinstance,
            None,
        )
        .expect("Failed to create overlay window")
    };

    unsafe extern "system" fn menu_host_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    let menu_class = w!("FolioMenuHost");
    let mwc = WNDCLASSW {
        lpfnWndProc: Some(menu_host_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: menu_class,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&mwc);
    }
    let menu_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            menu_class,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinstance,
            None,
        )
        .expect("Failed to create menu helper window")
    };

    let renderer = D2DRenderer::new(vw, vh).expect("Failed to initialize Direct2D renderer");

    // Start single debounced watcher for Desktop + Public Desktop
    let hwnd_raw = hwnd.0 as isize;
    let watcher = new_debouncer(
        Duration::from_millis(350),
        None,
        move |res: DebounceEventResult| {
            if let Ok(events) = res {
                if !events.is_empty() {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut std::ffi::c_void),
                            WM_DESKTOP_CHANGED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        },
    )
    .ok()
    .map(|mut d| {
        for dir in shell::desktop_directories() {
            if dir.is_dir() {
                let _ = d.watch(&dir, RecursiveMode::NonRecursive);
            }
        }
        d
    });

    tray::add_tray_icon(hwnd);
    shell::set_native_desktop_icons_visible(false);

    let work_rects = get_monitor_work_rects(vx, vy);
    let mut app = App {
        hwnd,
        menu_hwnd,
        win_x: vx,
        win_y: vy,
        win_w: vw,
        win_h: vh,
        work_rects,
        db,
        settings,
        frames: Vec::new(),
        desktop_icons: Vec::new(),
        selected_desktop_ids: HashSet::new(),
        selected_fence_item_ids: HashSet::new(),
        last_selected_fence_item_id: None,
        file_meta: HashMap::new(),
        tab_sorts: HashMap::new(),
        tab_scrolls: HashMap::new(),
        tab_browse: HashMap::new(),
        browse_items: HashMap::new(),
        renderer,
        icons: IconCache::new(),
        drag: None,
        hovered_frame_id: None,
        hovered_tab_id: None,
        hovered_desktop_drop_id: None,
        recycle_bin_empty: shell::is_recycle_bin_empty(),
        _watcher: watcher,
    };
    app.reload_all();

    unsafe {
        let _ = SetTimer(hwnd, 1, 2000, None);
        let _ = SetWindowPos(hwnd, HWND_BOTTOM, vx, vy, vw, vh, SWP_NOACTIVATE);
        ensure_overlay_above_shell(hwnd);
        if !app.settings.hidden {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            ensure_overlay_above_shell(hwnd);
        }
    }
    app.repaint();

    APP.with(|cell| {
        *cell.borrow_mut() = Some(app);
    });

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        CoUninitialize();
    }
}
}

#[cfg(target_os = "windows")]
fn main() {
    win_app::run();
}
