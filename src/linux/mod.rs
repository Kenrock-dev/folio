pub mod icons;
pub mod layer_shell;
pub mod rename_dialog;
pub mod renderer;
pub mod shell;
pub mod tray;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gdk::ModifierType;
use gtk::prelude::*;
use notify_debouncer_full::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, RecommendedCache};

use crate::db::Database;
use crate::linux::icons::IconCache;
use crate::linux::renderer::{
    sorted_items_slice, CairoRenderer, RenderState, BREADCRUMB_H, DESKTOP_TILE_H, DESKTOP_TILE_W,
    DETAIL_HEADER_H, DETAIL_ROW_H, GRID_TILE_H, GRID_TILE_W, HEADER_H, TABBAR_H,
};
use crate::linux::tray::{
    TrayIcon, CMD_TRAY_AUTO_ARRANGE, CMD_TRAY_HIDE, CMD_TRAY_LOCK, CMD_TRAY_MAGIC_SORT,
    CMD_TRAY_NEW_FRAME, CMD_TRAY_QUIT, CMD_TRAY_SHOW_SYSTEM_ICONS, CMD_TRAY_STARTUP,
    CMD_TRAY_TOGGLE_NATIVE_ICONS,
};
use crate::model::{
    AppSettings, DesktopIcon, DetailSort, DetailSortKey, FenceFrame, FenceItem, FileMeta,
    TabViewMode, FRAME_TINT_PRESETS, TAB_ACCENTS, TAB_ACCENT_PRESETS,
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

fn cursor_name_for_edge(edge: ResizeEdge) -> &'static str {
    match edge {
        ResizeEdge::N | ResizeEdge::S => "ns-resize",
        ResizeEdge::E | ResizeEdge::W => "ew-resize",
        ResizeEdge::NW | ResizeEdge::SE => "nwse-resize",
        ResizeEdge::NE | ResizeEdge::SW => "nesw-resize",
    }
}

#[derive(Debug, Clone)]
enum DeferredDialog {
    None,
    LinkPortalTab {
        frame_idx: usize,
        tab_id: String,
    },
    RenameTab {
        frame_idx: usize,
        tab_id: String,
        current_label: String,
    },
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
    window: gtk::Window,
    area: gtk::DrawingArea,
    win_w: i32,
    win_h: i32,
    primary_work_x: f32,
    primary_work_y: f32,
    primary_work_h: f32,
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
    renderer: CairoRenderer,
    icons: IconCache,
    drag: Option<DragOp>,
    hovered_frame_id: Option<String>,
    hovered_tab_id: Option<String>,
    hovered_desktop_drop_id: Option<String>,
    reorder_indicator: Option<(String, usize)>,
    last_pointer: (f32, f32),
    active_menu: Option<gtk::Menu>,
    tray: Option<TrayIcon>,
    _watcher: Option<Debouncer<RecommendedWatcher, RecommendedCache>>,
}

fn folder_display_name(path: &Path) -> String {
    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
        if !name.trim().is_empty() {
            return name.to_string();
        }
    }
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn acquire_single_instance_lock() -> Option<std::fs::File> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let lock_path = dir.join("folio-desktop-organizer.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(lock_path)
        .ok()?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Some(file)
    } else {
        None
    }
}

struct MonitorLayout {
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
    primary_work_x: f32,
    primary_work_y: f32,
    primary_work_h: f32,
    work_rects: Vec<cairo::RectangleInt>,
}

fn query_monitor_layout() -> MonitorLayout {
    let Some(display) = gdk::Display::default() else {
        return MonitorLayout {
            vx: 0,
            vy: 0,
            vw: 1280,
            vh: 800,
            primary_work_x: 0.0,
            primary_work_y: 0.0,
            primary_work_h: 760.0,
            work_rects: Vec::new(),
        };
    };

    let n = display.n_monitors();
    if n <= 0 {
        return MonitorLayout {
            vx: 0,
            vy: 0,
            vw: 1280,
            vh: 800,
            primary_work_x: 0.0,
            primary_work_y: 0.0,
            primary_work_h: 760.0,
            work_rects: Vec::new(),
        };
    }

    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut raw_works = Vec::new();
    let mut primary_work: Option<gdk::Rectangle> = None;

    for i in 0..n {
        if let Some(mon) = display.monitor(i) {
            let g = mon.geometry();
            let w = mon.workarea();
            min_x = min_x.min(g.x());
            min_y = min_y.min(g.y());
            max_x = max_x.max(g.x() + g.width());
            max_y = max_y.max(g.y() + g.height());
            raw_works.push(w);
            if mon.is_primary() || primary_work.is_none() {
                primary_work = Some(w);
            }
        }
    }

    let vx = if min_x == i32::MAX { 0 } else { min_x };
    let vy = if min_y == i32::MAX { 0 } else { min_y };
    let vw = (max_x - vx).max(800);
    let vh = (max_y - vy).max(600);

    let work_rects = raw_works
        .iter()
        .map(|w| cairo::RectangleInt::new(w.x() - vx, w.y() - vy, w.width(), w.height()))
        .collect();

    let (pwx, pwy, pwh) = primary_work
        .map(|w| ((w.x() - vx) as f32, (w.y() - vy) as f32, w.height() as f32))
        .unwrap_or((0.0, 0.0, vh as f32 - 48.0));

    MonitorLayout {
        vx,
        vy,
        vw,
        vh,
        primary_work_x: pwx,
        primary_work_y: pwy,
        primary_work_h: pwh.max(400.0),
        work_rects,
    }
}

impl App {
    fn queue_draw(&self) {
        self.area.queue_draw();
    }

    fn reload_all(&mut self) {
        if let Ok(mut frames) = self.db.load_frames() {
            for f in &mut frames {
                for t in &mut f.tabs {
                    if let Some(ref dir_str) = t.portal_path {
                        t.items = shell::scan_folder_entries(&t.id, Path::new(dir_str));
                    } else {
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
        self.desktop_icons = shell::scan_desktop_icons(
            &fenced,
            &saved,
            self.settings.auto_arrange,
            self.settings.show_system_icons,
            self.primary_work_x,
            self.primary_work_y,
            self.primary_work_h,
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
        self.queue_draw();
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
        self.queue_draw();
        true
    }

    fn reset_folder_in_tab(&mut self, tab_id: &str) {
        if self.tab_browse.remove(tab_id).is_some() {
            self.browse_items.remove(tab_id);
            self.tab_scrolls.insert(tab_id.to_string(), 0.0);
            self.selected_fence_item_ids.clear();
            self.queue_draw();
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
            self.queue_draw();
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
                        self.file_meta
                            .entry(item.target_path.clone())
                            .or_insert_with(|| shell::stat_file_meta(&item.target_path));
                    }
                    if let Some(b_items) = self.browse_items.get(&t.id) {
                        for item in b_items {
                            self.file_meta
                                .entry(item.target_path.clone())
                                .or_insert_with(|| shell::stat_file_meta(&item.target_path));
                        }
                    }
                }
            }
        }
    }

    fn draw_on(&mut self, cr: &cairo::Context) {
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
                            if ids.len() > 1 {
                                format!("Move {} items to Trash", ids.len())
                            } else {
                                "Move to Trash".into()
                            }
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
                            "Move to Trash".into()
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
            reorder_indicator: self.reorder_indicator.clone(),
            file_meta: &self.file_meta,
            tab_sorts: &self.tab_sorts,
            tab_scrolls: &self.tab_scrolls,
            tab_browse: &self.tab_browse,
            browse_items: &self.browse_items,
            hidden: self.settings.hidden,
        };
        self.renderer.draw(cr, &mut self.icons, &st);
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

    fn update_cursor(&self, x: f32, y: f32) {
        let name = if let Some(DragOp::FrameResize { edge, .. }) = self.drag {
            cursor_name_for_edge(edge)
        } else if let Some(fi) = self.hit_test_frame(x, y) {
            self.hit_test_resize_edge(&self.frames[fi], x, y)
                .map(cursor_name_for_edge)
                .unwrap_or("default")
        } else {
            "default"
        };
        if let Some(gdk_win) = self.area.window() {
            let display = gdk_win.display();
            let cursor = gdk::Cursor::from_name(&display, name);
            gdk_win.set_cursor(cursor.as_ref());
        }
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

    fn hit_test_details_header(
        &self,
        frame: &FenceFrame,
        x: f32,
        y: f32,
    ) -> Option<(String, DetailSortKey)> {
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

    fn hit_test_fence_item(
        &self,
        frame: &FenceFrame,
        x: f32,
        y: f32,
    ) -> Option<(String, String, String, String)> {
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
                let ordered =
                    sorted_items_slice(active_items, tab.view_mode, sort, &self.file_meta);
                ordered.get(idx).map(|i| {
                    (
                        i.id.clone(),
                        tab.id.clone(),
                        i.label.clone(),
                        i.target_path.clone(),
                    )
                })
            }
            TabViewMode::Details => {
                let rel_y = y + scroll - (body_top + DETAIL_HEADER_H);
                if rel_y < 0.0 || y < body_top + DETAIL_HEADER_H {
                    return None;
                }
                let idx = (rel_y / DETAIL_ROW_H).floor() as usize;
                let sort = self.tab_sorts.get(&tab.id).copied().unwrap_or_default();
                let ordered =
                    sorted_items_slice(active_items, tab.view_mode, sort, &self.file_meta);
                ordered.get(idx).map(|i| {
                    (
                        i.id.clone(),
                        tab.id.clone(),
                        i.label.clone(),
                        i.target_path.clone(),
                    )
                })
            }
        }
    }

    fn hit_test_fence_insert_index(
        &self,
        frame: &FenceFrame,
        x: f32,
        y: f32,
    ) -> Option<(String, usize)> {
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
        self.queue_draw();
    }

    fn on_lbutton_down(&mut self, x: f32, y: f32, mods: ModifierType) -> DeferredDialog {
        let ctrl = mods.contains(ModifierType::CONTROL_MASK);
        let shift = mods.contains(ModifierType::SHIFT_MASK);

        if let Some(fi) = self.hit_test_frame(x, y) {
            self.selected_desktop_ids.clear();
            let frame = self.frames[fi].clone();

            if let Some(edge) = self.hit_test_resize_edge(&frame, x, y) {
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
                return DeferredDialog::None;
            }

            if y <= frame.y + HEADER_H {
                if x >= frame.x + frame.width - 34.0 {
                    self.toggle_frame_rollup(fi);
                    return DeferredDialog::None;
                }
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
                        self.queue_draw();
                    }
                    return DeferredDialog::None;
                }
                if !self.settings.locked {
                    self.drag = Some(DragOp::FrameMove {
                        frame_id: frame.id,
                        orig_x: frame.x,
                        orig_y: frame.y,
                        start_x: x,
                        start_y: y,
                    });
                }
                return DeferredDialog::None;
            }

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
                        self.queue_draw();
                    }
                    return DeferredDialog::None;
                }
                if let Some(tab_id) = self.hit_test_tab_pill(&frame, x, y) {
                    let was_active_browsing =
                        self.frames[fi].active_tab_id == tab_id && self.is_tab_browsing(&tab_id);
                    if self.frames[fi].active_tab_id != tab_id {
                        self.frames[fi].active_tab_id = tab_id.clone();
                        let f = self.frames[fi].clone();
                        self.db.update_frame(&f);
                        self.refresh_details_metadata();
                        self.queue_draw();
                    }
                    if !self.settings.locked {
                        let tab_label = frame
                            .tabs
                            .iter()
                            .find(|t| t.id == tab_id)
                            .map(|t| t.label.clone())
                            .unwrap_or_else(|| "Tab".into());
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
                return DeferredDialog::None;
            }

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
                        if let Some(&(_, _, _, depth)) = segments
                            .iter()
                            .find(|(_, left, right, _)| x >= *left && x <= *right)
                        {
                            self.navigate_to_browse_depth(&active_tid, depth);
                        }
                    }
                    return DeferredDialog::None;
                }
            }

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
                self.queue_draw();
                return DeferredDialog::None;
            }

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
                        return DeferredDialog::LinkPortalTab {
                            frame_idx: fi,
                            tab_id: active_tid,
                        };
                    }
                }
            }

            if let Some((item_id, tab_id, label, _)) = self.hit_test_fence_item(&frame, x, y) {
                let already = self.selected_fence_item_ids.contains(&item_id);

                if ctrl {
                    if already {
                        self.selected_fence_item_ids.remove(&item_id);
                    } else {
                        self.selected_fence_item_ids.insert(item_id.clone());
                        self.last_selected_fence_item_id = Some(item_id.clone());
                    }
                    self.queue_draw();
                    return DeferredDialog::None;
                } else if shift {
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
                self.queue_draw();
                return DeferredDialog::None;
            }

            let additive = ctrl || shift;
            let base_selection = if additive {
                self.selected_fence_item_ids.clone()
            } else {
                self.selected_fence_item_ids.clear();
                HashSet::new()
            };
            self.drag = Some(DragOp::FrameMarquee {
                frame_id: frame.id.clone(),
                tab_id: frame.active_tab_id.clone(),
                start_x: x,
                start_y: y,
                curr_x: x,
                curr_y: y,
                base_selection,
            });
            self.queue_draw();
            return DeferredDialog::None;
        }

        self.selected_fence_item_ids.clear();

        if let Some(di) = self.hit_test_desktop_icon(x, y) {
            let icon = self.desktop_icons[di].clone();
            let already = self.selected_desktop_ids.contains(&icon.id);

            if ctrl {
                if already {
                    self.selected_desktop_ids.remove(&icon.id);
                } else {
                    self.selected_desktop_ids.insert(icon.id.clone());
                }
                self.queue_draw();
                return DeferredDialog::None;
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
            self.queue_draw();
            return DeferredDialog::None;
        }

        let additive = ctrl || shift;
        let base_selection = if additive {
            self.selected_desktop_ids.clone()
        } else {
            self.selected_desktop_ids.clear();
            HashSet::new()
        };
        self.drag = Some(DragOp::Marquee {
            start_x: x,
            start_y: y,
            curr_x: x,
            curr_y: y,
            base_selection,
        });
        self.queue_draw();
        DeferredDialog::None
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) {
        self.last_pointer = (x, y);
        self.update_cursor(x, y);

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
                                let sort = self.tab_sorts.get(&tab.id).copied().unwrap_or_default();
                                let ordered = sorted_items_slice(
                                    active_items,
                                    tab.view_mode,
                                    sort,
                                    &self.file_meta,
                                );
                                for (idx, item) in ordered.iter().enumerate() {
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
                                    let ry = body_top
                                        + DETAIL_HEADER_H
                                        + (idx as f32) * DETAIL_ROW_H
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
                source_tab_id,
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
                    self.reorder_indicator = None;
                    if let Some(fi) = self.hit_test_frame(x, y) {
                        let f = &self.frames[fi];
                        self.hovered_frame_id = Some(f.id.clone());
                        self.hovered_tab_id = self.hit_test_tab_pill(f, x, y);
                        if self.hovered_tab_id.is_none() && f.active_tab_id == *source_tab_id {
                            self.reorder_indicator = self.hit_test_fence_insert_index(f, x, y);
                        }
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
                    self.hovered_frame_id =
                        self.hit_test_frame(x, y).map(|fi| self.frames[fi].id.clone());
                    self.hovered_tab_id = None;
                    self.hovered_desktop_drop_id = None;
                }
            }
        }

        self.drag = Some(drag);
        self.queue_draw();
    }

    fn on_lbutton_up(&mut self, x: f32, y: f32) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.hovered_frame_id = None;
        self.hovered_tab_id = None;
        self.hovered_desktop_drop_id = None;
        self.reorder_indicator = None;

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
                    if let Some((_, _, _, target_path)) = self.hit_test_fence_item(&frame, x, y) {
                        if target_path == shell::SHELL_RECYCLE_BIN {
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
                            self.queue_draw();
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
                            self.queue_draw();
                            return;
                        }
                    }

                    let target_tab_id = self
                        .hit_test_tab_pill(&frame, x, y)
                        .unwrap_or_else(|| frame.active_tab_id.clone());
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
                        self.queue_draw();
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
                            if hit_target == shell::SHELL_RECYCLE_BIN {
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
                                self.queue_draw();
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
                                self.queue_draw();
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
                } else if let Some(src_frame) =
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
        self.queue_draw();
    }

    fn on_lbutton_dblclk(&mut self, x: f32, y: f32) -> DeferredDialog {
        self.drag = None;
        if let Some(fi) = self.hit_test_frame(x, y) {
            let frame = self.frames[fi].clone();
            if y <= frame.y + HEADER_H {
                self.toggle_frame_rollup(fi);
                return DeferredDialog::None;
            }
            if let Some(tab_id) = self.hit_test_tab_pill(&frame, x, y) {
                if let Some(tab) = frame.tabs.iter().find(|t| t.id == tab_id) {
                    return DeferredDialog::RenameTab {
                        frame_idx: fi,
                        tab_id,
                        current_label: tab.label.clone(),
                    };
                }
                return DeferredDialog::None;
            }
            if let Some((_, tab_id, _, target)) = self.hit_test_fence_item(&frame, x, y) {
                if !shell::is_virtual_shell_target(&target) && Path::new(&target).is_dir() {
                    self.enter_folder_in_tab(&tab_id, PathBuf::from(&target));
                } else {
                    shell::launch_target(&target);
                }
            }
            return DeferredDialog::None;
        }
        if let Some(di) = self.hit_test_desktop_icon(x, y) {
            let target = self.desktop_icons[di].target_path.clone();
            shell::launch_target(&target);
        }
        DeferredDialog::None
    }

    fn on_scroll(&mut self, x: f32, y: f32, dy: f32) {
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
                let rows = item_count.div_ceil(cols);
                (rows as f32) * GRID_TILE_H + 16.0
            }
            TabViewMode::Details => DETAIL_HEADER_H + (item_count as f32) * DETAIL_ROW_H + 8.0,
        };
        let max_scroll = (content_h - body_h).max(0.0);
        let curr = self.tab_scrolls.get(&tab.id).copied().unwrap_or(0.0);
        let next = (curr + dy * 48.0).clamp(0.0, max_scroll);
        if (next - curr).abs() > 0.5 {
            self.tab_scrolls.insert(tab.id.clone(), next);
            self.queue_draw();
        }
    }

    fn on_key_press(&mut self, keyval: gdk::keys::Key, mods: ModifierType) {
        if keyval == gdk::keys::constants::BackSpace {
            let (x, y) = self.last_pointer;
            if let Some(fi) = self.hit_test_frame(x, y) {
                let tid = self.frames[fi].active_tab_id.clone();
                if self.pop_folder_in_tab(&tid) {
                    return;
                }
            }
            if let Some(tid) = self.tab_browse.keys().next().cloned() {
                self.pop_folder_in_tab(&tid);
            }
            return;
        }
        if keyval == gdk::keys::constants::Escape {
            self.selected_desktop_ids.clear();
            self.selected_fence_item_ids.clear();
            self.queue_draw();
            return;
        }
        if keyval == gdk::keys::constants::Delete && !self.selected_fence_item_ids.is_empty() {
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
            self.queue_draw();
            return;
        }
        if (keyval == gdk::keys::constants::Return || keyval == gdk::keys::constants::KP_Enter)
            && self.selected_fence_item_ids.len() == 1
        {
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
        if keyval == gdk::keys::constants::Delete && !self.selected_desktop_ids.is_empty() {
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
            self.queue_draw();
        } else if (keyval == gdk::keys::constants::Return
            || keyval == gdk::keys::constants::KP_Enter)
            && self.selected_desktop_ids.len() == 1
        {
            if let Some(icon) = self
                .desktop_icons
                .iter()
                .find(|i| self.selected_desktop_ids.contains(&i.id))
            {
                shell::launch_target(&icon.target_path);
            }
        } else if mods.contains(ModifierType::CONTROL_MASK)
            && (keyval == gdk::keys::constants::a || keyval == gdk::keys::constants::A)
        {
            self.selected_desktop_ids = self.desktop_icons.iter().map(|i| i.id.clone()).collect();
            self.queue_draw();
        }
    }
}

fn execute_new_file_action(kind: &str, target_dir: &Path) -> Option<PathBuf> {
    match kind {
        "folder" => shell::create_new_folder_in(target_dir),
        "txt" => shell::create_new_file_in(target_dir, "New Text Document", "txt"),
        "md" => shell::create_new_file_in(target_dir, "New Markdown", "md"),
        "sh" => shell::create_new_file_in(target_dir, "script", "sh"),
        "zip" => shell::create_new_file_in(target_dir, "Archive", "zip"),
        "custom" => {
            let name = rename_dialog::prompt_rename(None, "New File", "untitled.txt")?;
            shell::create_new_file_exact_in(target_dir, &name)
        }
        _ => None,
    }
}

fn run_deferred_dialog(app_rc: &Rc<RefCell<App>>, action: DeferredDialog) {
    match action {
        DeferredDialog::None => {}
        DeferredDialog::LinkPortalTab { frame_idx, tab_id } => {
            if let Some(dir) = shell::pick_folder_dialog(None, "Select Folder for Portal Tab") {
                let mut a = app_rc.borrow_mut();
                let dir_str = dir.to_string_lossy().to_string();
                let name = folder_display_name(&dir);
                if let Some(f) = a.frames.get_mut(frame_idx) {
                    if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.portal_path = Some(dir_str);
                        if t.label == "General" || t.label.starts_with("Tab ") {
                            t.label = name;
                        }
                        let clone = t.clone();
                        a.db.update_tab(&clone);
                    }
                }
                a.reload_all();
                a.queue_draw();
            }
        }
        DeferredDialog::RenameTab {
            frame_idx,
            tab_id,
            current_label,
        } => {
            if let Some(new_name) =
                rename_dialog::prompt_rename(None, "Rename Tab", &current_label)
            {
                let mut a = app_rc.borrow_mut();
                if let Some(f) = a.frames.get_mut(frame_idx) {
                    if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.label = new_name;
                        let clone = t.clone();
                        a.db.update_tab(&clone);
                        a.queue_draw();
                    }
                }
            }
        }
    }
}

fn add_sort_submenu(
    parent_menu: &gtk::Menu,
    app_rc: &Rc<RefCell<App>>,
    app: &App,
    tab_id: &str,
) {
    let cur = app.tab_sorts.get(tab_id).copied().unwrap_or_default();
    let sort_item = gtk::MenuItem::with_label("Sort By");
    let sub = gtk::Menu::new();
    let choices: &[(&str, DetailSort)] = &[
        (
            "Custom Order (Manual)",
            DetailSort {
                key: DetailSortKey::Position,
                asc: true,
            },
        ),
        (
            "Name (A → Z)",
            DetailSort {
                key: DetailSortKey::Name,
                asc: true,
            },
        ),
        (
            "Name (Z → A)",
            DetailSort {
                key: DetailSortKey::Name,
                asc: false,
            },
        ),
        (
            "Date Modified (Newest First)",
            DetailSort {
                key: DetailSortKey::Modified,
                asc: false,
            },
        ),
        (
            "Date Modified (Oldest First)",
            DetailSort {
                key: DetailSortKey::Modified,
                asc: true,
            },
        ),
        (
            "Type (A → Z)",
            DetailSort {
                key: DetailSortKey::Type,
                asc: true,
            },
        ),
        (
            "Size (Largest First)",
            DetailSort {
                key: DetailSortKey::Size,
                asc: false,
            },
        ),
    ];

    for &(label, sort_val) in choices {
        let mi = gtk::CheckMenuItem::with_label(label);
        mi.set_active(cur == sort_val);
        let rc = Rc::clone(app_rc);
        let tid = tab_id.to_string();
        mi.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            if sort_val.key == DetailSortKey::Position {
                a.tab_sorts.remove(&tid);
            } else {
                a.tab_sorts.insert(tid.clone(), sort_val);
            }
            a.refresh_details_metadata();
            a.queue_draw();
        });
        sub.append(&mi);
    }

    sort_item.set_submenu(Some(&sub));
    parent_menu.append(&sort_item);
}

fn add_new_submenu<F>(parent_menu: &gtk::Menu, on_pick: F)
where
    F: Fn(&'static str) + Clone + 'static,
{
    let new_item = gtk::MenuItem::with_label("New");
    let sub = gtk::Menu::new();
    let entries: &[(&str, &'static str)] = &[
        ("Folder", "folder"),
        ("---", ""),
        ("Text Document (.txt)", "txt"),
        ("Markdown Document (.md)", "md"),
        ("Shell Script (.sh)", "sh"),
        ("Compressed Archive (.zip)", "zip"),
        ("---", ""),
        ("Custom File...", "custom"),
    ];
    for &(label, kind) in entries {
        if label == "---" {
            sub.append(&gtk::SeparatorMenuItem::new());
        } else {
            let mi = gtk::MenuItem::with_label(label);
            let cb = on_pick.clone();
            mi.connect_activate(move |_| cb(kind));
            sub.append(&mi);
        }
    }
    new_item.set_submenu(Some(&sub));
    parent_menu.append(&new_item);
}

fn show_context_menu(app_rc: &Rc<RefCell<App>>, x: f32, y: f32, ev: &gdk::EventButton) {
    let menu = {
        let mut app = app_rc.borrow_mut();
        if let Some(fi) = app.hit_test_frame(x, y) {
            let frame = app.frames[fi].clone();
            if let Some((item_id, _, _, target_path)) = app.hit_test_fence_item(&frame, x, y) {
                if !app.selected_fence_item_ids.contains(&item_id) {
                    app.selected_fence_item_ids.clear();
                    app.selected_fence_item_ids.insert(item_id.clone());
                    app.last_selected_fence_item_id = Some(item_id.clone());
                    app.queue_draw();
                }
                build_fence_item_menu(app_rc, &app, &item_id, &target_path)
            } else if let Some(tab_id) = app.hit_test_tab_pill(&frame, x, y) {
                build_tab_menu(app_rc, &app, fi, &tab_id)
            } else {
                build_frame_menu(app_rc, &app, fi)
            }
        } else if let Some(di) = app.hit_test_desktop_icon(x, y) {
            let icon = app.desktop_icons[di].clone();
            if !app.selected_desktop_ids.contains(&icon.id) {
                app.selected_desktop_ids.clear();
                app.selected_desktop_ids.insert(icon.id.clone());
                app.queue_draw();
            }
            build_desktop_icon_menu(app_rc, &app, &icon)
        } else {
            if !app.selected_desktop_ids.is_empty() || !app.selected_fence_item_ids.is_empty() {
                app.selected_desktop_ids.clear();
                app.selected_fence_item_ids.clear();
                app.queue_draw();
            }
            build_empty_desktop_menu(app_rc, &app, x, y)
        }
    };

    menu.show_all();
    menu.popup_at_pointer(Some(ev));
    app_rc.borrow_mut().active_menu = Some(menu);
}

fn build_empty_desktop_menu(app_rc: &Rc<RefCell<App>>, app: &App, x: f32, y: f32) -> gtk::Menu {
    let menu = gtk::Menu::new();

    let mi_frame = gtk::MenuItem::with_label("New Frame Here");
    {
        let rc = Rc::clone(app_rc);
        mi_frame.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            let _ = a.db.create_frame("New Frame", x, y, 420.0, 300.0);
            a.reload_all();
            a.queue_draw();
        });
    }
    menu.append(&mi_frame);

    let mi_portal = gtk::MenuItem::with_label("New Folder Portal...");
    {
        let rc = Rc::clone(app_rc);
        mi_portal.connect_activate(move |_| {
            if let Some(dir) = shell::pick_folder_dialog(None, "Select Folder for Portal Frame") {
                let mut a = rc.borrow_mut();
                let name = folder_display_name(&dir);
                let dir_str = dir.to_string_lossy().to_string();
                let _ = a.db.create_portal_frame(&name, &dir_str, x, y, 440.0, 320.0);
                a.reload_all();
                a.queue_draw();
            }
        });
    }
    menu.append(&mi_portal);

    let mi_magic = gtk::MenuItem::with_label("Magic Sort Icons");
    {
        let rc = Rc::clone(app_rc);
        mi_magic.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            let icons = a.desktop_icons.clone();
            if a.db.magic_sort_icons(&icons) > 0 {
                a.reload_all();
                a.queue_draw();
            }
        });
    }
    menu.append(&mi_magic);

    {
        let rc = Rc::clone(app_rc);
        add_new_submenu(&menu, move |kind| {
            if let Some(desktop) = shell::primary_desktop_dir() {
                if let Some(p) = execute_new_file_action(kind, &desktop) {
                    let mut a = rc.borrow_mut();
                    let key = shell::normalize_path_key(&p);
                    a.db.save_desktop_positions(&[(key, x.round(), y.round())]);
                    a.reload_desktop_icons();
                    a.queue_draw();
                }
            }
        });
    }

    menu.append(&gtk::SeparatorMenuItem::new());

    let mi_auto = gtk::CheckMenuItem::with_label("Auto Arrange Icons");
    mi_auto.set_active(app.settings.auto_arrange);
    {
        let rc = Rc::clone(app_rc);
        mi_auto.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.settings.auto_arrange = true;
            a.db.save_settings(&a.settings);
            a.reload_desktop_icons();
            a.queue_draw();
        });
    }
    menu.append(&mi_auto);

    let mi_free = gtk::CheckMenuItem::with_label("Freehand Placement");
    mi_free.set_active(!app.settings.auto_arrange);
    {
        let rc = Rc::clone(app_rc);
        mi_free.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.settings.auto_arrange = false;
            a.db.save_settings(&a.settings);
            a.reload_desktop_icons();
            a.queue_draw();
        });
    }
    menu.append(&mi_free);

    let mi_sys = gtk::CheckMenuItem::with_label("Show Computer & Trash Icons");
    mi_sys.set_active(app.settings.show_system_icons);
    {
        let rc = Rc::clone(app_rc);
        mi_sys.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.settings.show_system_icons = !a.settings.show_system_icons;
            a.db.save_settings(&a.settings);
            a.reload_desktop_icons();
            a.queue_draw();
        });
    }
    menu.append(&mi_sys);

    let mi_refresh = gtk::MenuItem::with_label("Refresh Desktop");
    {
        let rc = Rc::clone(app_rc);
        mi_refresh.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.reload_all();
            a.queue_draw();
        });
    }
    menu.append(&mi_refresh);

    menu.append(&gtk::SeparatorMenuItem::new());

    let mi_disp = gtk::MenuItem::with_label("Display Settings");
    mi_disp.connect_activate(|_| shell::open_system_settings("display"));
    menu.append(&mi_disp);

    let mi_bg = gtk::MenuItem::with_label("Background & Appearance");
    mi_bg.connect_activate(|_| shell::open_system_settings("background"));
    menu.append(&mi_bg);

    menu.append(&gtk::SeparatorMenuItem::new());

    let mi_quit = gtk::MenuItem::with_label("Quit Folio");
    mi_quit.connect_activate(|_| {
        shell::restore_native_desktop_icons_if_hidden();
        gtk::main_quit();
    });
    menu.append(&mi_quit);

    menu
}

fn build_desktop_icon_menu(
    app_rc: &Rc<RefCell<App>>,
    app: &App,
    icon: &DesktopIcon,
) -> gtk::Menu {
    let menu = gtk::Menu::new();
    let count = app.selected_desktop_ids.len();

    if count <= 1 {
        let mi_open = gtk::MenuItem::with_label("Open");
        let target = icon.target_path.clone();
        mi_open.connect_activate(move |_| shell::launch_target(&target));
        menu.append(&mi_open);
    }

    if count <= 1 && icon.is_recycle_bin {
        let mi_empty = gtk::MenuItem::with_label("Empty Trash");
        let rc = Rc::clone(app_rc);
        mi_empty.connect_activate(move |_| {
            shell::empty_recycle_bin();
            let mut a = rc.borrow_mut();
            a.icons.invalidate(shell::SHELL_RECYCLE_BIN);
            a.queue_draw();
        });
        menu.append(&mi_empty);
    }

    if count <= 1 && icon.is_system {
        menu.append(&gtk::SeparatorMenuItem::new());
        let mi_hide = gtk::MenuItem::with_label("Hide Computer & Trash Icons");
        let rc = Rc::clone(app_rc);
        mi_hide.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.settings.show_system_icons = false;
            a.db.save_settings(&a.settings);
            a.reload_desktop_icons();
            a.queue_draw();
        });
        menu.append(&mi_hide);
    }

    if count <= 1 && !icon.is_system {
        let mi_loc = gtk::MenuItem::with_label("Open File Location");
        let target = icon.target_path.clone();
        mi_loc.connect_activate(move |_| shell::open_file_location(&target));
        menu.append(&mi_loc);
    }

    let deletable_count = app
        .desktop_icons
        .iter()
        .filter(|i| app.selected_desktop_ids.contains(&i.id) && !i.is_system)
        .count();

    if deletable_count > 0 {
        menu.append(&gtk::SeparatorMenuItem::new());
        let sort_label = if deletable_count > 1 {
            format!("Magic Sort {deletable_count} Selected Icons")
        } else {
            "Magic Sort to Frame".into()
        };
        let mi_sort = gtk::MenuItem::with_label(&sort_label);
        let rc = Rc::clone(app_rc);
        mi_sort.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            let selected: Vec<DesktopIcon> = a
                .desktop_icons
                .iter()
                .filter(|i| a.selected_desktop_ids.contains(&i.id) && !i.is_system)
                .cloned()
                .collect();
            if a.db.magic_sort_icons(&selected) > 0 {
                a.selected_desktop_ids.clear();
                a.reload_all();
                a.queue_draw();
            }
        });
        menu.append(&mi_sort);

        menu.append(&gtk::SeparatorMenuItem::new());
        let label = if deletable_count > 1 {
            format!("Move {deletable_count} Items to Trash")
        } else {
            "Move to Trash".into()
        };
        let mi_del = gtk::MenuItem::with_label(&label);
        let rc = Rc::clone(app_rc);
        mi_del.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            let targets: Vec<(String, String)> = a
                .desktop_icons
                .iter()
                .filter(|i| a.selected_desktop_ids.contains(&i.id) && !i.is_system)
                .map(|i| (i.id.clone(), i.target_path.clone()))
                .collect();
            for (id, path) in targets {
                if shell::delete_to_recycle_bin(&path) {
                    a.db.delete_desktop_position(&id);
                    a.db.delete_items_by_path(&path);
                }
            }
            a.icons.invalidate(shell::SHELL_RECYCLE_BIN);
            a.selected_desktop_ids.clear();
            a.reload_all();
            a.queue_draw();
        });
        menu.append(&mi_del);
    }

    menu
}

fn build_fence_item_menu(
    app_rc: &Rc<RefCell<App>>,
    app: &App,
    item_id: &str,
    target_path: &str,
) -> gtk::Menu {
    let menu = gtk::Menu::new();
    let sel_count = app.selected_fence_item_ids.len();
    let is_browse_item = item_id.starts_with("browse::");

    if sel_count <= 1 {
        let mi_open = gtk::MenuItem::with_label("Open");
        let target = target_path.to_string();
        mi_open.connect_activate(move |_| shell::launch_target(&target));
        menu.append(&mi_open);

        if !shell::is_virtual_shell_target(target_path) {
            let mi_loc = gtk::MenuItem::with_label("Open File Location");
            let target = target_path.to_string();
            mi_loc.connect_activate(move |_| shell::open_file_location(&target));
            menu.append(&mi_loc);
        }
    }

    if !is_browse_item {
        let remove_lbl = if sel_count > 1 {
            format!("Remove {sel_count} Items from Fence (Return to Desktop)")
        } else {
            "Remove from Fence (Return to Desktop)".into()
        };
        let mi_rem = gtk::MenuItem::with_label(&remove_lbl);
        let rc = Rc::clone(app_rc);
        mi_rem.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            let ids: Vec<String> = a.selected_fence_item_ids.iter().cloned().collect();
            for id in ids {
                a.db.delete_item(&id);
            }
            a.selected_fence_item_ids.clear();
            a.reload_all();
            a.queue_draw();
        });
        menu.append(&mi_rem);
    }

    if !shell::is_virtual_shell_target(target_path) {
        menu.append(&gtk::SeparatorMenuItem::new());
        let del_lbl = if sel_count > 1 {
            format!("Move {sel_count} Items to Trash")
        } else {
            "Move to Trash".into()
        };
        let mi_del = gtk::MenuItem::with_label(&del_lbl);
        let rc = Rc::clone(app_rc);
        let single_target = target_path.to_string();
        mi_del.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            let mut paths: Vec<String> = a
                .frames
                .iter()
                .flat_map(|f| f.tabs.iter())
                .flat_map(|t| t.items.iter())
                .filter(|i| {
                    a.selected_fence_item_ids.contains(&i.id)
                        && !shell::is_virtual_shell_target(&i.target_path)
                })
                .map(|i| i.target_path.clone())
                .collect();
            if paths.is_empty() && !shell::is_virtual_shell_target(&single_target) {
                paths.push(single_target.clone());
            }
            for p in paths {
                if shell::delete_to_recycle_bin(&p) {
                    let key = shell::normalize_path_key(Path::new(&p));
                    a.db.delete_desktop_position(&key);
                    a.db.delete_items_by_path(&p);
                }
            }
            a.icons.invalidate(shell::SHELL_RECYCLE_BIN);
            a.selected_fence_item_ids.clear();
            a.refresh_active_browse_folders();
            a.reload_all();
            a.queue_draw();
        });
        menu.append(&mi_del);
    }

    menu
}

fn build_tab_menu(
    app_rc: &Rc<RefCell<App>>,
    app: &App,
    fi: usize,
    tab_id: &str,
) -> gtk::Menu {
    let menu = gtk::Menu::new();
    let Some(tab) = app.frames[fi].tabs.iter().find(|t| t.id == tab_id).cloned() else {
        return menu;
    };
    let can_delete = app.frames[fi].tabs.len() > 1;
    let tid = tab_id.to_string();

    let mi_ren = gtk::MenuItem::with_label("Rename Tab...");
    {
        let rc = Rc::clone(app_rc);
        let tid = tid.clone();
        let cur_label = tab.label.clone();
        mi_ren.connect_activate(move |_| {
            if let Some(new_name) =
                rename_dialog::prompt_rename(None, "Rename Tab", &cur_label)
            {
                let mut a = rc.borrow_mut();
                if let Some(f) = a.frames.get_mut(fi) {
                    if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tid) {
                        t.label = new_name;
                        let clone = t.clone();
                        a.db.update_tab(&clone);
                        a.queue_draw();
                    }
                }
            }
        });
    }
    menu.append(&mi_ren);
    menu.append(&gtk::SeparatorMenuItem::new());

    let mi_grid = gtk::CheckMenuItem::with_label("View as Icons");
    mi_grid.set_active(tab.view_mode == TabViewMode::Grid);
    {
        let rc = Rc::clone(app_rc);
        let tid = tid.clone();
        mi_grid.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            if let Some(f) = a.frames.get_mut(fi) {
                if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tid) {
                    t.view_mode = TabViewMode::Grid;
                    let clone = t.clone();
                    a.db.update_tab(&clone);
                    a.queue_draw();
                }
            }
        });
    }
    menu.append(&mi_grid);

    let mi_det = gtk::CheckMenuItem::with_label("View as Details List");
    mi_det.set_active(tab.view_mode == TabViewMode::Details);
    {
        let rc = Rc::clone(app_rc);
        let tid = tid.clone();
        mi_det.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            if let Some(f) = a.frames.get_mut(fi) {
                if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tid) {
                    t.view_mode = TabViewMode::Details;
                    let clone = t.clone();
                    a.db.update_tab(&clone);
                    a.refresh_details_metadata();
                    a.queue_draw();
                }
            }
        });
    }
    menu.append(&mi_det);
    add_sort_submenu(&menu, app_rc, app, tab_id);
    menu.append(&gtk::SeparatorMenuItem::new());

    let color_item = gtk::MenuItem::with_label("Tab Accent Color");
    let color_sub = gtk::Menu::new();
    for &(name, hex) in TAB_ACCENT_PRESETS {
        let ci = gtk::CheckMenuItem::with_label(name);
        ci.set_active(tab.accent_color == hex);
        let rc = Rc::clone(app_rc);
        let tid = tid.clone();
        ci.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            if let Some(f) = a.frames.get_mut(fi) {
                if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tid) {
                    t.accent_color = hex;
                    let clone = t.clone();
                    a.db.update_tab(&clone);
                    a.queue_draw();
                }
            }
        });
        color_sub.append(&ci);
    }
    color_item.set_submenu(Some(&color_sub));
    menu.append(&color_item);
    menu.append(&gtk::SeparatorMenuItem::new());

    if let Some(ref portal_dir) = tab.portal_path {
        let mi_open = gtk::MenuItem::with_label("Open Portal Folder");
        let dir = portal_dir.clone();
        mi_open.connect_activate(move |_| shell::launch_target(&dir));
        menu.append(&mi_open);

        let mi_chg = gtk::MenuItem::with_label("Change Portal Folder...");
        {
            let rc = Rc::clone(app_rc);
            let tid = tid.clone();
            mi_chg.connect_activate(move |_| {
                if let Some(dir) =
                    shell::pick_folder_dialog(None, "Select Folder for Portal Tab")
                {
                    let mut a = rc.borrow_mut();
                    let dir_str = dir.to_string_lossy().to_string();
                    let name = folder_display_name(&dir);
                    if let Some(f) = a.frames.get_mut(fi) {
                        if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tid) {
                            t.portal_path = Some(dir_str);
                            if t.label == "General" || t.label.starts_with("Tab ") {
                                t.label = name;
                            }
                            let clone = t.clone();
                            a.db.update_tab(&clone);
                        }
                    }
                    a.tab_browse.remove(&tid);
                    a.browse_items.remove(&tid);
                    a.reload_all();
                    a.queue_draw();
                }
            });
        }
        menu.append(&mi_chg);

        let mi_unlink = gtk::MenuItem::with_label("Unlink Folder Portal");
        {
            let rc = Rc::clone(app_rc);
            let tid = tid.clone();
            mi_unlink.connect_activate(move |_| {
                let mut a = rc.borrow_mut();
                if let Some(f) = a.frames.get_mut(fi) {
                    if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tid) {
                        t.portal_path = None;
                        let clone = t.clone();
                        a.db.update_tab(&clone);
                    }
                }
                a.tab_browse.remove(&tid);
                a.browse_items.remove(&tid);
                a.reload_all();
                a.queue_draw();
            });
        }
        menu.append(&mi_unlink);
    } else {
        let mi_link = gtk::MenuItem::with_label("Link Tab to Folder (Portal)...");
        {
            let rc = Rc::clone(app_rc);
            let tid = tid.clone();
            mi_link.connect_activate(move |_| {
                if let Some(dir) =
                    shell::pick_folder_dialog(None, "Select Folder for Portal Tab")
                {
                    let mut a = rc.borrow_mut();
                    let dir_str = dir.to_string_lossy().to_string();
                    let name = folder_display_name(&dir);
                    if let Some(f) = a.frames.get_mut(fi) {
                        if let Some(t) = f.tabs.iter_mut().find(|t| t.id == tid) {
                            t.portal_path = Some(dir_str);
                            if t.label == "General" || t.label.starts_with("Tab ") {
                                t.label = name;
                            }
                            let clone = t.clone();
                            a.db.update_tab(&clone);
                        }
                    }
                    a.tab_browse.remove(&tid);
                    a.browse_items.remove(&tid);
                    a.reload_all();
                    a.queue_draw();
                }
            });
        }
        menu.append(&mi_link);
    }

    if can_delete {
        menu.append(&gtk::SeparatorMenuItem::new());
        let del_text = if tab.portal_path.is_some() {
            "Delete Portal Tab (Folder Untouched)"
        } else {
            "Delete Tab (Items Return to Desktop)"
        };
        let mi_del = gtk::MenuItem::with_label(del_text);
        let rc = Rc::clone(app_rc);
        let tid = tid.clone();
        mi_del.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.db.delete_tab(&tid);
            a.reload_all();
            a.queue_draw();
        });
        menu.append(&mi_del);
    }

    menu
}

fn build_frame_menu(app_rc: &Rc<RefCell<App>>, app: &App, fi: usize) -> gtk::Menu {
    let menu = gtk::Menu::new();
    let frame = app.frames[fi].clone();
    let opacities: &[(&str, f32)] = &[
        ("40% (Very Translucent)", 0.40),
        ("55% (Light)", 0.55),
        ("72% (Balanced)", 0.72),
        ("85% (Dark)", 0.85),
        ("95% (Nearly Solid)", 0.95),
    ];

    let mi_ren = gtk::MenuItem::with_label("Rename Frame...");
    {
        let rc = Rc::clone(app_rc);
        let title = frame.title.clone();
        mi_ren.connect_activate(move |_| {
            if let Some(new_title) =
                rename_dialog::prompt_rename(None, "Rename Frame", &title)
            {
                let mut a = rc.borrow_mut();
                if let Some(f) = a.frames.get_mut(fi) {
                    f.title = new_title;
                    let clone = f.clone();
                    a.db.update_frame(&clone);
                    a.queue_draw();
                }
            }
        });
    }
    menu.append(&mi_ren);

    let mi_roll = gtk::MenuItem::with_label(if frame.rolled_up {
        "Expand Frame"
    } else {
        "Roll Up Frame"
    });
    {
        let rc = Rc::clone(app_rc);
        mi_roll.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.toggle_frame_rollup(fi);
        });
    }
    menu.append(&mi_roll);

    let mi_portal = gtk::MenuItem::with_label("Add Folder Portal Tab...");
    {
        let rc = Rc::clone(app_rc);
        let frame_id = frame.id.clone();
        let tab_count = frame.tabs.len();
        mi_portal.connect_activate(move |_| {
            if let Some(dir) =
                shell::pick_folder_dialog(None, "Select Folder for Portal Tab")
            {
                let mut a = rc.borrow_mut();
                let name = folder_display_name(&dir);
                let dir_str = dir.to_string_lossy().to_string();
                let accent = TAB_ACCENTS[tab_count % TAB_ACCENTS.len()];
                if let Ok(new_tab_id) = a.db.create_portal_tab(&frame_id, &name, &dir_str, accent) {
                    if let Some(f) = a.frames.get_mut(fi) {
                        f.active_tab_id = new_tab_id;
                        let clone = f.clone();
                        a.db.update_frame(&clone);
                    }
                    a.reload_all();
                    a.queue_draw();
                }
            }
        });
    }
    menu.append(&mi_portal);

    let mi_magic = gtk::MenuItem::with_label("Magic Sort Icons");
    {
        let rc = Rc::clone(app_rc);
        mi_magic.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            let icons = a.desktop_icons.clone();
            if a.db.magic_sort_icons(&icons) > 0 {
                a.reload_all();
                a.queue_draw();
            }
        });
    }
    menu.append(&mi_magic);

    {
        let rc = Rc::clone(app_rc);
        let active_tid = frame.active_tab_id.clone();
        let portal_dir = frame
            .tabs
            .iter()
            .find(|t| t.id == active_tid)
            .and_then(|t| t.portal_path.clone());
        add_new_submenu(&menu, move |kind| {
            let browse_dir = rc.borrow().current_browse_dir(&active_tid).cloned();
            if let Some(dir) = browse_dir {
                if execute_new_file_action(kind, &dir).is_some() {
                    let mut a = rc.borrow_mut();
                    a.refresh_active_browse_folders();
                    a.refresh_details_metadata();
                    a.queue_draw();
                }
            } else if let Some(ref pdir) = portal_dir {
                if execute_new_file_action(kind, Path::new(pdir)).is_some() {
                    let mut a = rc.borrow_mut();
                    a.reload_all();
                    a.queue_draw();
                }
            } else if let Some(desktop) = shell::primary_desktop_dir() {
                if let Some(p) = execute_new_file_action(kind, &desktop) {
                    let mut a = rc.borrow_mut();
                    let (item_kind, label) = shell::classify_path(&p);
                    let path_str = p.to_string_lossy().to_string();
                    a.db.add_items_to_tab(&active_tid, &[(item_kind, label, path_str)]);
                    a.reload_all();
                    a.queue_draw();
                }
            }
        });
    }

    menu.append(&gtk::SeparatorMenuItem::new());

    add_sort_submenu(&menu, app_rc, app, &frame.active_tab_id);

    let color_item = gtk::MenuItem::with_label("Frame Color");
    let color_sub = gtk::Menu::new();
    for &(name, hex) in FRAME_TINT_PRESETS {
        let ci = gtk::CheckMenuItem::with_label(name);
        ci.set_active(frame.tint_color == hex);
        let rc = Rc::clone(app_rc);
        ci.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            if let Some(f) = a.frames.get_mut(fi) {
                f.tint_color = hex;
                let clone = f.clone();
                a.db.update_frame(&clone);
                a.queue_draw();
            }
        });
        color_sub.append(&ci);
    }
    color_item.set_submenu(Some(&color_sub));
    menu.append(&color_item);

    let op_item = gtk::MenuItem::with_label("Frame Opacity");
    let op_sub = gtk::Menu::new();
    for &(name, val) in opacities {
        let oi = gtk::CheckMenuItem::with_label(name);
        oi.set_active((frame.opacity - val).abs() < 0.06);
        let rc = Rc::clone(app_rc);
        oi.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            if let Some(f) = a.frames.get_mut(fi) {
                f.opacity = val;
                let clone = f.clone();
                a.db.update_frame(&clone);
                a.queue_draw();
            }
        });
        op_sub.append(&oi);
    }
    op_item.set_submenu(Some(&op_sub));
    menu.append(&op_item);

    menu.append(&gtk::SeparatorMenuItem::new());

    let mi_del = gtk::MenuItem::with_label("Delete Frame (Items Return to Desktop)");
    {
        let rc = Rc::clone(app_rc);
        let frame_id = frame.id.clone();
        mi_del.connect_activate(move |_| {
            let mut a = rc.borrow_mut();
            a.db.delete_frame(&frame_id);
            a.reload_all();
            a.queue_draw();
        });
    }
    menu.append(&mi_del);

    menu
}

fn handle_tray_command(app_rc: &Rc<RefCell<App>>, cmd: u32) {
    let mut a = app_rc.borrow_mut();
    match cmd {
        CMD_TRAY_NEW_FRAME => {
            let offset = (a.frames.len() as f32) * 28.0;
            let _ = a.db.create_frame(
                "New Frame",
                a.primary_work_x + 460.0 + (offset % 200.0),
                a.primary_work_y + 80.0 + (offset % 160.0),
                420.0,
                300.0,
            );
            a.settings.hidden = false;
            a.db.save_settings(&a.settings);
            a.window.show_all();
            a.reload_all();
            a.queue_draw();
        }
        CMD_TRAY_MAGIC_SORT => {
            let icons = a.desktop_icons.clone();
            if a.db.magic_sort_icons(&icons) > 0 {
                a.settings.hidden = false;
                a.db.save_settings(&a.settings);
                a.window.show_all();
                a.reload_all();
                a.queue_draw();
            }
        }
        CMD_TRAY_LOCK => {
            a.settings.locked = !a.settings.locked;
            a.db.save_settings(&a.settings);
        }
        CMD_TRAY_HIDE => {
            a.settings.hidden = !a.settings.hidden;
            a.db.save_settings(&a.settings);
            if a.settings.hidden {
                a.window.hide();
            } else {
                a.window.show_all();
                a.queue_draw();
            }
        }
        CMD_TRAY_AUTO_ARRANGE => {
            a.settings.auto_arrange = !a.settings.auto_arrange;
            a.db.save_settings(&a.settings);
            a.reload_desktop_icons();
            a.queue_draw();
        }
        CMD_TRAY_SHOW_SYSTEM_ICONS => {
            a.settings.show_system_icons = !a.settings.show_system_icons;
            a.db.save_settings(&a.settings);
            a.reload_desktop_icons();
            a.queue_draw();
        }
        CMD_TRAY_STARTUP => {
            let curr = shell::is_run_on_startup_enabled();
            let _ = shell::set_run_on_startup(!curr);
        }
        CMD_TRAY_TOGGLE_NATIVE_ICONS => {
            let vis = shell::are_native_desktop_icons_visible().unwrap_or(false);
            shell::set_native_desktop_icons_visible(!vis);
        }
        CMD_TRAY_QUIT => {
            shell::restore_native_desktop_icons_if_hidden();
            gtk::main_quit();
            return;
        }
        _ => {}
    }

    let settings = a.settings.clone();
    let rc = Rc::clone(app_rc);
    if let Some(ref mut tray) = a.tray {
        tray.refresh_menu(&settings, move |c| handle_tray_command(&rc, c));
    }
}

pub fn run() {
    let _lock = match acquire_single_instance_lock() {
        Some(f) => f,
        None => {
            eprintln!("Folio is already running.");
            return;
        }
    };

    if let Err(e) = gtk::init() {
        eprintln!("Failed to initialize GTK: {e}");
        return;
    }

    let windowed = std::env::args().any(|a| a == "--windowed")
        || std::env::var("FOLIO_WINDOWED")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

    let is_wayland = gdk::Display::default()
        .map(|d| d.backend().is_wayland())
        .unwrap_or(false);
    let use_layer_shell = !windowed && is_wayland && layer_shell::is_supported();

    // On Wayland compositors that do not implement wlr-layer-shell (e.g. Cinnamon/Muffin, GNOME/Mutter),
    // a Wayland toplevel cannot be pinned below normal windows and would cover other apps.
    // Re-exec automatically under XWayland (GDK_BACKEND=x11) where _NET_WM_WINDOW_TYPE_DESKTOP
    // keeps Folio strictly at the desktop layer below all normal windows.
    if !windowed
        && is_wayland
        && !use_layer_shell
        && std::env::var_os("DISPLAY").is_some()
        && std::env::var_os("GDK_BACKEND").is_none()
        && std::env::var_os("FOLIO_X11_FALLBACK").is_none()
    {
        drop(_lock);
        if let Ok(exe) = std::env::current_exe() {
            use std::os::unix::process::CommandExt;
            let args: Vec<String> = std::env::args().skip(1).collect();
            let _ = std::process::Command::new(exe)
                .args(&args)
                .env("GDK_BACKEND", "x11")
                .env("FOLIO_X11_FALLBACK", "1")
                .exec();
        }
        return;
    }

    if let Some(gtk_settings) = gtk::Settings::default() {
        gtk_settings.set_gtk_application_prefer_dark_theme(true);
    }

    let db = Database::open_default().expect("Failed to open SQLite database");
    let settings = db.load_settings();
    let layout = query_monitor_layout();

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Folio");
    window.set_app_paintable(true);

    if let Some(screen) = gtk::prelude::WidgetExt::screen(&window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }

    if windowed {
        window.set_default_size(1280, 800);
        window.set_position(gtk::WindowPosition::Center);
    } else if use_layer_shell {
        window.set_decorated(false);
        layer_shell::attach_bottom_layer(&window);
    } else {
        window.set_decorated(false);
        window.set_type_hint(gdk::WindowTypeHint::Desktop);
        window.set_keep_below(true);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.stick();
        window.set_default_size(layout.vw, layout.vh);
        window.move_(layout.vx, layout.vy);
        window.resize(layout.vw, layout.vh);

        let work_rects = layout.work_rects.clone();
        window.connect_realize(move |w| {
            if let Some(gdk_win) = w.window() {
                if !work_rects.is_empty() {
                    let region = cairo::Region::create();
                    for rect in &work_rects {
                        let _ = region.union_rectangle(rect);
                    }
                    gdk_win.input_shape_combine_region(&region, 0, 0);
                }
                gdk_win.lower();
            }
        });
        window.connect_map_event(|w, _| {
            if let Some(gdk_win) = w.window() {
                gdk_win.lower();
            }
            glib::Propagation::Proceed
        });
        window.connect_focus_in_event(|w, _| {
            if let Some(gdk_win) = w.window() {
                gdk_win.lower();
            }
            glib::Propagation::Proceed
        });
    }

    let area = gtk::DrawingArea::new();
    area.set_can_focus(true);
    area.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::SMOOTH_SCROLL_MASK
            | gdk::EventMask::KEY_PRESS_MASK,
    );
    window.add(&area);

    let app_rc = Rc::new(RefCell::new(App {
        window: window.clone(),
        area: area.clone(),
        win_w: if windowed { 1280 } else { layout.vw },
        win_h: if windowed { 800 } else { layout.vh },
        primary_work_x: if windowed { 0.0 } else { layout.primary_work_x },
        primary_work_y: if windowed { 0.0 } else { layout.primary_work_y },
        primary_work_h: if windowed { 760.0 } else { layout.primary_work_h },
        db,
        settings: settings.clone(),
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
        renderer: CairoRenderer::new(),
        icons: IconCache::new(),
        drag: None,
        hovered_frame_id: None,
        hovered_tab_id: None,
        hovered_desktop_drop_id: None,
        reorder_indicator: None,
        last_pointer: (0.0, 0.0),
        active_menu: None,
        tray: None,
        _watcher: None,
    }));

    // Initialize tray icon
    {
        let rc = Rc::clone(&app_rc);
        let tray = TrayIcon::new(&settings, move |cmd| handle_tray_command(&rc, cmd));
        app_rc.borrow_mut().tray = Some(tray);
    }

    // Start debounced file watcher for Desktop directory
    {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let watcher = new_debouncer(
            Duration::from_millis(350),
            None,
            move |res: DebounceEventResult| {
                if let Ok(events) = res {
                    if !events.is_empty() {
                        let _ = tx.send(());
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
        app_rc.borrow_mut()._watcher = watcher;

        let rc = Rc::clone(&app_rc);
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let mut changed = false;
            while rx.try_recv().is_ok() {
                changed = true;
            }
            if changed {
                if let Ok(mut a) = rc.try_borrow_mut() {
                    a.refresh_active_browse_folders();
                    a.reload_all();
                    a.queue_draw();
                }
            }
            glib::ControlFlow::Continue
        });
    }

    // Hide native desktop icons only in desktop overlay mode
    if !windowed {
        shell::set_native_desktop_icons_visible(false);
    }

    app_rc.borrow_mut().reload_all();

    // Drawing handler
    {
        let rc = Rc::clone(&app_rc);
        area.connect_draw(move |_area, cr| {
            if let Ok(mut a) = rc.try_borrow_mut() {
                a.draw_on(cr);
            }
            glib::Propagation::Proceed
        });
    }

    // Resize handler
    {
        let rc = Rc::clone(&app_rc);
        area.connect_size_allocate(move |_area, alloc| {
            if let Ok(mut a) = rc.try_borrow_mut() {
                let nw = alloc.width().max(1);
                let nh = alloc.height().max(1);
                if nw != a.win_w || nh != a.win_h {
                    a.win_w = nw;
                    a.win_h = nh;
                    a.queue_draw();
                }
            }
        });
    }

    // Mouse press
    {
        let rc = Rc::clone(&app_rc);
        area.connect_button_press_event(move |area, ev| {
            area.grab_focus();
            let (px, py) = ev.position();
            let (x, y) = (px as f32, py as f32);
            let btn = ev.button();
            match ev.event_type() {
                gdk::EventType::DoubleButtonPress if btn == 1 => {
                    let deferred = rc
                        .try_borrow_mut()
                        .map(|mut a| a.on_lbutton_dblclk(x, y))
                        .unwrap_or(DeferredDialog::None);
                    run_deferred_dialog(&rc, deferred);
                }
                gdk::EventType::ButtonPress if btn == 1 => {
                    let deferred = rc
                        .try_borrow_mut()
                        .map(|mut a| a.on_lbutton_down(x, y, ev.state()))
                        .unwrap_or(DeferredDialog::None);
                    run_deferred_dialog(&rc, deferred);
                }
                gdk::EventType::ButtonPress if btn == 3 => {
                    show_context_menu(&rc, x, y, ev);
                }
                gdk::EventType::ButtonPress if btn == 8 => {
                    if let Ok(mut a) = rc.try_borrow_mut() {
                        if let Some(fi) = a.hit_test_frame(x, y) {
                            let tid = a.frames[fi].active_tab_id.clone();
                            a.pop_folder_in_tab(&tid);
                        }
                    }
                }
                _ => {}
            }
            glib::Propagation::Stop
        });
    }

    // Mouse motion
    {
        let rc = Rc::clone(&app_rc);
        area.connect_motion_notify_event(move |_area, ev| {
            let (px, py) = ev.position();
            if let Ok(mut a) = rc.try_borrow_mut() {
                a.on_mouse_move(px as f32, py as f32);
            }
            glib::Propagation::Stop
        });
    }

    // Mouse release
    {
        let rc = Rc::clone(&app_rc);
        area.connect_button_release_event(move |_area, ev| {
            if ev.button() == 1 {
                let (px, py) = ev.position();
                if let Ok(mut a) = rc.try_borrow_mut() {
                    a.on_lbutton_up(px as f32, py as f32);
                }
            }
            glib::Propagation::Stop
        });
    }

    // Mouse scroll
    {
        let rc = Rc::clone(&app_rc);
        area.connect_scroll_event(move |_area, ev| {
            let (px, py) = ev.position();
            let dy = match ev.direction() {
                gdk::ScrollDirection::Up => -1.0,
                gdk::ScrollDirection::Down => 1.0,
                gdk::ScrollDirection::Smooth => ev.delta().1 as f32,
                _ => 0.0,
            };
            if dy.abs() > 0.01 {
                if let Ok(mut a) = rc.try_borrow_mut() {
                    a.on_scroll(px as f32, py as f32, dy);
                }
            }
            glib::Propagation::Stop
        });
    }

    // Keyboard press
    {
        let rc = Rc::clone(&app_rc);
        window.connect_key_press_event(move |_win, ev| {
            if let Ok(mut a) = rc.try_borrow_mut() {
                a.on_key_press(ev.keyval(), ev.state());
            }
            glib::Propagation::Proceed
        });
    }

    window.connect_delete_event(|_, _| {
        shell::restore_native_desktop_icons_if_hidden();
        gtk::main_quit();
        glib::Propagation::Proceed
    });

    if !settings.hidden || windowed {
        window.show_all();
    }

    gtk::main();
    shell::restore_native_desktop_icons_if_hidden();
}
