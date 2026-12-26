use std::collections::{HashMap, HashSet};
use std::f64::consts::FRAC_PI_2;
use std::path::PathBuf;

use cairo::Context;
use pango::{Alignment, EllipsizeMode, FontDescription, Weight, WrapMode};

use crate::linux::icons::IconCache;
use crate::model::{
    DesktopIcon, DetailSort, DetailSortKey, FenceFrame, FenceItem, FenceTab, FileMeta, TabViewMode,
};

pub const HEADER_H: f32 = 38.0;
pub const TABBAR_H: f32 = 32.0;
pub const BREADCRUMB_H: f32 = 26.0;
pub const FRAME_RADIUS: f32 = 12.0;
pub const DESKTOP_TILE_W: f32 = 80.0;
pub const DESKTOP_TILE_H: f32 = 88.0;
pub const GRID_TILE_W: f32 = 82.0;
pub const GRID_TILE_H: f32 = 82.0;
pub const DETAIL_HEADER_H: f32 = 26.0;
pub const DETAIL_ROW_H: f32 = 26.0;

pub struct RenderState<'a> {
    pub frames: &'a [FenceFrame],
    pub desktop_icons: &'a [DesktopIcon],
    pub selected_desktop_ids: &'a HashSet<String>,
    pub selected_fence_item_ids: &'a HashSet<String>,
    pub marquee: Option<(f32, f32, f32, f32)>,
    pub drag_ghost: Option<(&'a str, f32, f32)>,
    pub hovered_frame_id: Option<&'a str>,
    pub hovered_tab_id: Option<&'a str>,
    pub hovered_desktop_drop_id: Option<&'a str>,
    pub reorder_indicator: Option<(String, usize)>, // (tab_id, insert_index)
    pub file_meta: &'a HashMap<String, FileMeta>,
    pub tab_sorts: &'a HashMap<String, DetailSort>,
    pub tab_scrolls: &'a HashMap<String, f32>,
    pub tab_browse: &'a HashMap<String, Vec<PathBuf>>,
    pub browse_items: &'a HashMap<String, Vec<FenceItem>>,
    pub hidden: bool,
}

pub fn empty_portal_btn_rect(frame: &FenceFrame, body_top: f32) -> (f32, f32, f32, f32) {
    let cx = frame.x + frame.width * 0.5;
    let cy = (body_top + frame.y + frame.height) * 0.5 + 16.0;
    let bw = 178.0f32.min((frame.width - 28.0).max(110.0));
    let bh = 28.0f32;
    (cx - bw * 0.5, cy - bh * 0.5, cx + bw * 0.5, cy + bh * 0.5)
}

pub fn tab_pill_width(tab: &FenceTab) -> f32 {
    if tab.portal_path.is_some() {
        (tab.label.chars().count() as f32 * 7.2 + 42.0).clamp(74.0, 146.0)
    } else {
        (tab.label.chars().count() as f32 * 7.2 + 26.0).clamp(58.0, 128.0)
    }
}

pub fn sorted_items_slice<'a>(
    items_slice: &'a [FenceItem],
    _view_mode: TabViewMode,
    sort: DetailSort,
    meta_map: &HashMap<String, FileMeta>,
) -> Vec<&'a FenceItem> {
    let mut items: Vec<&FenceItem> = items_slice.iter().collect();
    if sort.key == DetailSortKey::Position {
        return items;
    }
    items.sort_by(|a, b| {
        let ma = meta_map.get(&a.target_path);
        let mb = meta_map.get(&b.target_path);
        let ord = match sort.key {
            DetailSortKey::Name => a
                .label
                .to_ascii_lowercase()
                .cmp(&b.label.to_ascii_lowercase()),
            DetailSortKey::Modified => {
                let ta = ma.map(|m| m.modified_ts).unwrap_or(0);
                let tb = mb.map(|m| m.modified_ts).unwrap_or(0);
                ta.cmp(&tb)
            }
            DetailSortKey::Type => {
                let ta = ma.map(|m| m.type_label.as_str()).unwrap_or("");
                let tb = mb.map(|m| m.type_label.as_str()).unwrap_or("");
                ta.to_ascii_lowercase().cmp(&tb.to_ascii_lowercase())
            }
            DetailSortKey::Size => {
                let sa = ma.and_then(|m| m.size_bytes).map(|v| v as i64).unwrap_or(-1);
                let sb = mb.and_then(|m| m.size_bytes).map(|v| v as i64).unwrap_or(-1);
                sa.cmp(&sb)
            }
            DetailSortKey::Position => a.position.cmp(&b.position),
        };
        if sort.asc {
            ord
        } else {
            ord.reverse()
        }
    });
    items
}

fn hex_rgba(hex: u32, a: f64) -> (f64, f64, f64, f64) {
    let r = ((hex >> 16) & 0xFF) as f64 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f64 / 255.0;
    let b = (hex & 0xFF) as f64 / 255.0;
    (r, g, b, a)
}

fn rounded_rect_path(cr: &Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn fill_rounded_rect(
    cr: &Context,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    rgba: (f64, f64, f64, f64),
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    rounded_rect_path(cr, x as f64, y as f64, w as f64, h as f64, radius as f64);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    let _ = cr.fill();
}

fn stroke_rounded_rect(
    cr: &Context,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    line_width: f64,
    rgba: (f64, f64, f64, f64),
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    rounded_rect_path(cr, x as f64, y as f64, w as f64, h as f64, radius as f64);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(line_width);
    let _ = cr.stroke();
}

fn draw_line(cr: &Context, x1: f32, y1: f32, x2: f32, y2: f32, rgba: (f64, f64, f64, f64)) {
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.0);
    cr.move_to(x1 as f64, y1 as f64);
    cr.line_to(x2 as f64, y2 as f64);
    let _ = cr.stroke();
}

fn draw_surface_scaled(
    cr: &Context,
    surf: &cairo::ImageSurface,
    x: f32,
    y: f32,
    dst_w: f32,
    dst_h: f32,
) {
    let sw = surf.width() as f64;
    let sh = surf.height() as f64;
    if sw <= 0.0 || sh <= 0.0 {
        return;
    }
    let _ = cr.save();
    cr.translate(x as f64, y as f64);
    cr.scale(dst_w as f64 / sw, dst_h as f64 / sh);
    let _ = cr.set_source_surface(surf, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

#[derive(Clone, Copy)]
enum VAlign {
    Top,
    Center,
}

#[allow(clippy::too_many_arguments)]
fn draw_text_in_rect(
    cr: &Context,
    font: &FontDescription,
    text: &str,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    align: Alignment,
    valign: VAlign,
    wrap: bool,
    rgba: (f64, f64, f64, f64),
) {
    let w = (right - left).max(1.0);
    let h = (bottom - top).max(1.0);
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(text);
    layout.set_alignment(align);
    layout.set_width((w * pango::SCALE as f32) as i32);

    if wrap {
        layout.set_wrap(WrapMode::WordChar);
        layout.set_height((h * pango::SCALE as f32) as i32);
        layout.set_ellipsize(EllipsizeMode::End);
    } else {
        layout.set_single_paragraph_mode(true);
        layout.set_ellipsize(EllipsizeMode::End);
    }

    let (_, text_h) = layout.pixel_size();
    let draw_y = match valign {
        VAlign::Top => top as f64,
        VAlign::Center => top as f64 + ((h as f64 - text_h as f64) * 0.5).max(0.0),
    };

    let _ = cr.save();
    cr.rectangle(left as f64, top as f64, w as f64, h as f64);
    cr.clip();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(left as f64, draw_y);
    pangocairo::functions::show_layout(cr, &layout);
    let _ = cr.restore();
}

pub struct CairoRenderer {
    font_title: FontDescription,
    font_tab: FontDescription,
    font_icon_label: FontDescription,
    font_detail: FontDescription,
    font_header_col: FontDescription,
}

impl CairoRenderer {
    pub fn new() -> Self {
        let make_font = |size_px: f64, weight: Weight| -> FontDescription {
            let mut fd = FontDescription::new();
            fd.set_family("Sans");
            fd.set_absolute_size(size_px * pango::SCALE as f64);
            fd.set_weight(weight);
            fd
        };

        Self {
            font_title: make_font(13.0, Weight::Semibold),
            font_tab: make_font(11.5, Weight::Semibold),
            font_icon_label: make_font(11.5, Weight::Normal),
            font_detail: make_font(12.0, Weight::Normal),
            font_header_col: make_font(11.5, Weight::Semibold),
        }
    }

    pub fn measure_text_width(&self, text: &str) -> f32 {
        if let Ok(surf) = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1) {
            if let Ok(cr) = Context::new(&surf) {
                let layout = pangocairo::functions::create_layout(&cr);
                layout.set_font_description(Some(&self.font_detail));
                layout.set_text(text);
                let (w, _) = layout.pixel_size();
                return (w as f32).max(16.0);
            }
        }
        (text.chars().count() as f32 * 6.8).max(16.0)
    }

    pub fn breadcrumb_segments(
        &self,
        frame: &FenceFrame,
        tab_label: &str,
        browse_stack: &[PathBuf],
    ) -> Vec<(String, f32, f32, usize)> {
        let mut out = Vec::with_capacity(browse_stack.len() + 1);
        let max_right = frame.x + frame.width - 36.0;
        let sep_w = 16.0f32;
        let mut cur_x = frame.x + 36.0;

        let mut labels: Vec<(String, usize)> = Vec::with_capacity(browse_stack.len() + 1);
        labels.push((tab_label.to_string(), 0));
        for (i, p) in browse_stack.iter().enumerate() {
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Folder")
                .to_string();
            labels.push((name, i + 1));
        }

        for (idx, (label, depth)) in labels.into_iter().enumerate() {
            if idx > 0 {
                cur_x += sep_w;
            }
            if cur_x >= max_right {
                break;
            }
            let text_w = self.measure_text_width(&label) + 6.0;
            let right = (cur_x + text_w).min(max_right);
            out.push((label, cur_x, right, depth));
            cur_x = right;
        }
        out
    }

    pub fn draw(&self, cr: &Context, icons: &mut IconCache, st: &RenderState<'_>) {
        // Clear to fully transparent
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.set_operator(cairo::Operator::Over);

        if st.hidden {
            return;
        }

        self.draw_desktop_icons(cr, icons, st);
        for frame in st.frames {
            self.draw_frame(cr, icons, frame, st);
        }
        if let Some((x, y, w, h)) = st.marquee {
            self.draw_marquee(cr, x, y, w, h);
        }
        if let Some((label, gx, gy)) = st.drag_ghost {
            self.draw_drag_ghost(cr, label, gx, gy);
        }
    }

    fn draw_desktop_icons(&self, cr: &Context, icons: &mut IconCache, st: &RenderState<'_>) {
        let text_col = (0.97, 0.98, 0.99, 1.0);
        let shadow_col = (0.0, 0.0, 0.0, 0.85);
        let sel_fill = (0.38, 0.65, 0.98, 0.28);
        let sel_border = (0.58, 0.77, 0.99, 0.75);

        for icon in st.desktop_icons {
            let is_drop_hover = st.hovered_desktop_drop_id == Some(icon.id.as_str());
            if is_drop_hover || st.selected_desktop_ids.contains(&icon.id) {
                fill_rounded_rect(
                    cr,
                    icon.x,
                    icon.y,
                    DESKTOP_TILE_W,
                    DESKTOP_TILE_H,
                    8.0,
                    sel_fill,
                );
                stroke_rounded_rect(
                    cr,
                    icon.x,
                    icon.y,
                    DESKTOP_TILE_W,
                    DESKTOP_TILE_H,
                    8.0,
                    if is_drop_hover { 2.0 } else { 1.0 },
                    sel_border,
                );
            }

            let icon_left = icon.x + (DESKTOP_TILE_W - 42.0) * 0.5;
            let icon_top = icon.y + 6.0;
            if let Some(surf) = icons.get_or_load(&icon.target_path, 48) {
                draw_surface_scaled(cr, surf, icon_left, icon_top, 42.0, 42.0);
            }

            draw_text_in_rect(
                cr,
                &self.font_icon_label,
                &icon.label,
                icon.x + 3.0,
                icon.y + 52.0,
                icon.x + DESKTOP_TILE_W - 1.0,
                icon.y + DESKTOP_TILE_H - 1.0,
                Alignment::Center,
                VAlign::Top,
                true,
                shadow_col,
            );
            draw_text_in_rect(
                cr,
                &self.font_icon_label,
                &icon.label,
                icon.x + 2.0,
                icon.y + 51.0,
                icon.x + DESKTOP_TILE_W - 2.0,
                icon.y + DESKTOP_TILE_H - 2.0,
                Alignment::Center,
                VAlign::Top,
                true,
                text_col,
            );
        }
    }

    fn draw_marquee(&self, cr: &Context, x: f32, y: f32, w: f32, h: f32) {
        fill_rounded_rect(cr, x, y, w, h, 4.0, (0.23, 0.51, 0.96, 0.22));
        stroke_rounded_rect(cr, x, y, w, h, 4.0, 1.0, (0.38, 0.65, 0.98, 0.85));
    }

    fn draw_frame(
        &self,
        cr: &Context,
        icons: &mut IconCache,
        frame: &FenceFrame,
        st: &RenderState<'_>,
    ) {
        let disp_h = if frame.rolled_up {
            HEADER_H
        } else {
            frame.height
        };
        let is_hovered_drop = st.hovered_frame_id == Some(frame.id.as_str());
        let bg = hex_rgba(frame.tint_color, frame.opacity.clamp(0.25, 0.96) as f64);
        let border = if is_hovered_drop {
            (0.38, 0.65, 0.98, 0.9)
        } else {
            (1.0, 1.0, 1.0, 0.18)
        };
        let divider = (1.0, 1.0, 1.0, 0.10);
        let text_white = (0.95, 0.97, 0.99, 0.96);
        let text_muted = (0.78, 0.83, 0.90, 0.84);

        fill_rounded_rect(cr, frame.x, frame.y, frame.width, disp_h, FRAME_RADIUS, bg);
        stroke_rounded_rect(
            cr,
            frame.x,
            frame.y,
            frame.width,
            disp_h,
            FRAME_RADIUS,
            if is_hovered_drop { 2.0 } else { 1.0 },
            border,
        );

        let _ = cr.save();
        rounded_rect_path(
            cr,
            frame.x as f64,
            frame.y as f64,
            frame.width as f64,
            disp_h as f64,
            FRAME_RADIUS as f64,
        );
        cr.clip();

        // Header title
        draw_text_in_rect(
            cr,
            &self.font_title,
            &frame.title,
            frame.x + 14.0,
            frame.y,
            frame.x + frame.width - 88.0,
            frame.y + HEADER_H,
            Alignment::Left,
            VAlign::Center,
            false,
            text_white,
        );

        let active_tab = frame
            .tabs
            .iter()
            .find(|t| t.id == frame.active_tab_id)
            .or_else(|| frame.tabs.first());

        // Header View toggle button
        let view_label = match active_tab.map(|t| t.view_mode) {
            Some(TabViewMode::Details) => "List",
            _ => "Grid",
        };
        let vb_l = frame.x + frame.width - 76.0;
        let vb_t = frame.y + 8.0;
        let vb_r = frame.x + frame.width - 36.0;
        let vb_b = frame.y + HEADER_H - 8.0;
        fill_rounded_rect(cr, vb_l, vb_t, vb_r - vb_l, vb_b - vb_t, 5.0, (1.0, 1.0, 1.0, 0.10));
        draw_text_in_rect(
            cr,
            &self.font_tab,
            view_label,
            vb_l,
            vb_t,
            vb_r,
            vb_b,
            Alignment::Center,
            VAlign::Center,
            false,
            text_muted,
        );

        // Roll-up glyph
        let rollup_glyph = if frame.rolled_up { "v" } else { "^" };
        draw_text_in_rect(
            cr,
            &self.font_tab,
            rollup_glyph,
            frame.x + frame.width - 32.0,
            frame.y + 8.0,
            frame.x + frame.width - 10.0,
            frame.y + HEADER_H - 8.0,
            Alignment::Center,
            VAlign::Center,
            false,
            text_muted,
        );

        if !frame.rolled_up {
            draw_line(
                cr,
                frame.x,
                frame.y + HEADER_H,
                frame.x + frame.width,
                frame.y + HEADER_H,
                divider,
            );

            // Tab bar
            let tab_y = frame.y + HEADER_H;
            let mut tx = frame.x + 8.0;
            for tab in &frame.tabs {
                let is_active = active_tab.map(|a| a.id.as_str()) == Some(tab.id.as_str());
                let is_drop = st.hovered_tab_id == Some(tab.id.as_str());
                let is_portal = tab.portal_path.is_some();
                let tab_w = tab_pill_width(tab);
                let pl = tx;
                let pt = tab_y + 4.0;
                let pr = (tx + tab_w).min(frame.x + frame.width - 36.0);
                let pb = tab_y + TABBAR_H - 4.0;

                if pr > pl + 20.0 {
                    if is_active || is_drop {
                        fill_rounded_rect(
                            cr,
                            pl,
                            pt,
                            pr - pl,
                            pb - pt,
                            10.0,
                            hex_rgba(tab.accent_color, 0.30),
                        );
                        stroke_rounded_rect(
                            cr,
                            pl,
                            pt,
                            pr - pl,
                            pb - pt,
                            10.0,
                            1.2,
                            hex_rgba(tab.accent_color, 0.92),
                        );
                    } else {
                        fill_rounded_rect(cr, pl, pt, pr - pl, pb - pt, 10.0, (1.0, 1.0, 1.0, 0.06));
                    }

                    let (tl, tr) = if is_portal && pr - pl > 34.0 {
                        let ix = pl + 9.0;
                        let iy = (pt + pb) * 0.5 - 5.0;
                        let icon_alpha = if is_active { 0.96 } else { 0.72 };
                        let fc = hex_rgba(tab.accent_color, icon_alpha);
                        fill_rounded_rect(cr, ix, iy, 5.5, 3.2, 1.0, fc);
                        fill_rounded_rect(cr, ix, iy + 2.2, 11.5, 8.0, 1.6, fc);
                        fill_rounded_rect(cr, ix + 7.5, iy + 6.5, 3.0, 3.0, 1.5, text_white);
                        (pl + 21.0, pr - 6.0)
                    } else {
                        (pl, pr)
                    };

                    draw_text_in_rect(
                        cr,
                        &self.font_tab,
                        &tab.label,
                        tl,
                        pt,
                        tr,
                        pb,
                        Alignment::Center,
                        VAlign::Center,
                        false,
                        if is_active { text_white } else { text_muted },
                    );
                }
                tx += tab_w + 5.0;
            }

            // "+" Add Tab button
            draw_text_in_rect(
                cr,
                &self.font_title,
                "+",
                frame.x + frame.width - 30.0,
                tab_y + 5.0,
                frame.x + frame.width - 8.0,
                tab_y + TABBAR_H - 5.0,
                Alignment::Center,
                VAlign::Center,
                false,
                text_muted,
            );

            draw_line(
                cr,
                frame.x,
                tab_y + TABBAR_H,
                frame.x + frame.width,
                tab_y + TABBAR_H,
                divider,
            );

            if let Some(tab) = active_tab {
                let browse_stack = st
                    .tab_browse
                    .get(&tab.id)
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                let is_browsing = !browse_stack.is_empty();
                let mut body_top = tab_y + TABBAR_H;

                if is_browsing {
                    cr.set_source_rgba(0.04, 0.05, 0.08, 0.42);
                    cr.rectangle(
                        frame.x as f64,
                        body_top as f64,
                        frame.width as f64,
                        BREADCRUMB_H as f64,
                    );
                    let _ = cr.fill();

                    // Back button
                    let bl = frame.x + 6.0;
                    let bt = body_top + 2.0;
                    let br = frame.x + 30.0;
                    let bb = body_top + BREADCRUMB_H - 2.0;
                    fill_rounded_rect(cr, bl, bt, br - bl, bb - bt, 5.0, (1.0, 1.0, 1.0, 0.08));
                    draw_text_in_rect(
                        cr,
                        &self.font_tab,
                        "←",
                        bl,
                        bt,
                        br,
                        bb,
                        Alignment::Center,
                        VAlign::Center,
                        false,
                        text_white,
                    );

                    // Breadcrumb segments
                    let segments = self.breadcrumb_segments(frame, &tab.label, browse_stack);
                    let ancestor_col = (0.82, 0.87, 0.94, 0.88);
                    let current_depth = browse_stack.len();
                    for (idx, (label, left, right, depth)) in segments.iter().enumerate() {
                        if idx > 0 {
                            draw_text_in_rect(
                                cr,
                                &self.font_tab,
                                "›",
                                *left - 16.0,
                                body_top,
                                *left,
                                body_top + BREADCRUMB_H,
                                Alignment::Center,
                                VAlign::Center,
                                false,
                                text_muted,
                            );
                        }
                        draw_text_in_rect(
                            cr,
                            &self.font_detail,
                            label,
                            *left,
                            body_top,
                            *right,
                            body_top + BREADCRUMB_H,
                            Alignment::Left,
                            VAlign::Center,
                            false,
                            if *depth == current_depth {
                                text_white
                            } else {
                                ancestor_col
                            },
                        );
                    }

                    // Open in File Manager button
                    let el = frame.x + frame.width - 30.0;
                    let et = body_top + 2.0;
                    let er = frame.x + frame.width - 6.0;
                    let eb = body_top + BREADCRUMB_H - 2.0;
                    fill_rounded_rect(cr, el, et, er - el, eb - et, 5.0, (1.0, 1.0, 1.0, 0.08));
                    draw_text_in_rect(
                        cr,
                        &self.font_tab,
                        "↗",
                        el,
                        et,
                        er,
                        eb,
                        Alignment::Center,
                        VAlign::Center,
                        false,
                        text_muted,
                    );

                    draw_line(
                        cr,
                        frame.x,
                        body_top + BREADCRUMB_H,
                        frame.x + frame.width,
                        body_top + BREADCRUMB_H,
                        divider,
                    );
                    body_top += BREADCRUMB_H;
                }

                let active_items: &[FenceItem] = if is_browsing {
                    st.browse_items
                        .get(&tab.id)
                        .map(|v| v.as_slice())
                        .unwrap_or(&[])
                } else {
                    &tab.items
                };

                let body_l = frame.x;
                let body_r = frame.x + frame.width;
                let body_b = frame.y + frame.height;
                let scroll = st.tab_scrolls.get(&tab.id).copied().unwrap_or(0.0);
                let sort = st.tab_sorts.get(&tab.id).copied().unwrap_or_default();

                let _ = cr.save();
                cr.rectangle(
                    body_l as f64,
                    body_top as f64,
                    (body_r - body_l).max(0.0) as f64,
                    (body_b - body_top).max(0.0) as f64,
                );
                cr.clip();

                if active_items.is_empty() && !is_browsing && tab.portal_path.is_none() {
                    let cy = (body_top + body_b) * 0.5;
                    draw_text_in_rect(
                        cr,
                        &self.font_tab,
                        "Drag desktop icons here",
                        body_l + 8.0,
                        cy - 28.0,
                        body_r - 8.0,
                        cy - 4.0,
                        Alignment::Center,
                        VAlign::Center,
                        false,
                        text_muted,
                    );

                    let (bl, bt, br, bb) = empty_portal_btn_rect(frame, body_top);
                    fill_rounded_rect(
                        cr,
                        bl,
                        bt,
                        br - bl,
                        bb - bt,
                        8.0,
                        hex_rgba(tab.accent_color, 0.22),
                    );
                    stroke_rounded_rect(
                        cr,
                        bl,
                        bt,
                        br - bl,
                        bb - bt,
                        8.0,
                        1.1,
                        hex_rgba(tab.accent_color, 0.72),
                    );
                    draw_text_in_rect(
                        cr,
                        &self.font_tab,
                        "+ Link Folder Portal...",
                        bl,
                        bt,
                        br,
                        bb,
                        Alignment::Center,
                        VAlign::Center,
                        false,
                        text_white,
                    );
                } else {
                    match tab.view_mode {
                        TabViewMode::Grid => self.draw_tab_grid(
                            cr,
                            icons,
                            active_items,
                            is_browsing || tab.portal_path.is_some(),
                            (body_l, body_top, body_r, body_b),
                            scroll,
                            sort,
                            st.file_meta,
                            st.selected_fence_item_ids,
                            st.reorder_indicator
                                .as_ref()
                                .and_then(|(tid, idx)| if tid == &tab.id { Some(*idx) } else { None }),
                            text_white,
                            text_muted,
                        ),
                        TabViewMode::Details => self.draw_tab_details(
                            cr,
                            icons,
                            active_items,
                            tab.view_mode,
                            (body_l, body_top, body_r, body_b),
                            scroll,
                            sort,
                            st.selected_fence_item_ids,
                            st.reorder_indicator
                                .as_ref()
                                .and_then(|(tid, idx)| if tid == &tab.id { Some(*idx) } else { None }),
                            st.file_meta,
                            text_white,
                            text_muted,
                            divider,
                        ),
                    }
                }

                let _ = cr.restore();
            }
        }

        let _ = cr.restore();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tab_grid(
        &self,
        cr: &Context,
        icons: &mut IconCache,
        items: &[FenceItem],
        is_browsing: bool,
        body: (f32, f32, f32, f32),
        scroll: f32,
        sort: DetailSort,
        meta_map: &HashMap<String, FileMeta>,
        selected_ids: &HashSet<String>,
        reorder_insert_idx: Option<usize>,
        text_white: (f64, f64, f64, f64),
        text_muted: (f64, f64, f64, f64),
    ) {
        let (bl, bt, br, bb) = body;
        if items.is_empty() {
            let empty_msg = if is_browsing {
                "This folder is empty"
            } else {
                "Drag desktop icons here"
            };
            draw_text_in_rect(
                cr,
                &self.font_tab,
                empty_msg,
                bl,
                bt,
                br,
                bb,
                Alignment::Center,
                VAlign::Center,
                false,
                text_muted,
            );
            return;
        }

        let sel_fill = (0.38, 0.65, 0.98, 0.28);
        let sel_border = (0.58, 0.77, 0.99, 0.80);

        let pad = 8.0f32;
        let inner_w = (br - bl - pad * 2.0).max(GRID_TILE_W);
        let cols = ((inner_w / GRID_TILE_W).floor() as usize).max(1);
        let cell_w = inner_w / (cols as f32);

        let ordered = sorted_items_slice(items, TabViewMode::Grid, sort, meta_map);
        for (idx, item) in ordered.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let ix = bl + pad + (col as f32) * cell_w;
            let iy = bt + pad + (row as f32) * GRID_TILE_H - scroll;
            if iy + GRID_TILE_H < bt {
                continue;
            }
            if iy > bb {
                break;
            }

            if selected_ids.contains(&item.id) {
                fill_rounded_rect(
                    cr,
                    ix + 2.0,
                    iy + 1.0,
                    cell_w - 4.0,
                    GRID_TILE_H - 2.0,
                    7.0,
                    sel_fill,
                );
                stroke_rounded_rect(
                    cr,
                    ix + 2.0,
                    iy + 1.0,
                    cell_w - 4.0,
                    GRID_TILE_H - 2.0,
                    7.0,
                    1.0,
                    sel_border,
                );
            }

            let icon_left = ix + (cell_w - 34.0) * 0.5;
            if let Some(surf) = icons.get_or_load(&item.target_path, 48) {
                draw_surface_scaled(cr, surf, icon_left, iy + 4.0, 34.0, 34.0);
            }

            draw_text_in_rect(
                cr,
                &self.font_icon_label,
                &item.label,
                ix + 2.0,
                iy + 42.0,
                ix + cell_w - 2.0,
                iy + GRID_TILE_H - 2.0,
                Alignment::Center,
                VAlign::Top,
                true,
                text_white,
            );
        }

        if let Some(ins_idx) = reorder_insert_idx {
            let clamped = ins_idx.min(ordered.len());
            let (bar_x, bar_y) = if clamped == ordered.len() && clamped > 0 {
                let prev = clamped - 1;
                let col = prev % cols;
                let row = prev / cols;
                (
                    bl + pad + ((col + 1) as f32) * cell_w - 1.5,
                    bt + pad + (row as f32) * GRID_TILE_H - scroll + 6.0,
                )
            } else {
                let col = clamped % cols;
                let row = clamped / cols;
                (
                    bl + pad + (col as f32) * cell_w - 1.5,
                    bt + pad + (row as f32) * GRID_TILE_H - scroll + 6.0,
                )
            };
            fill_rounded_rect(cr, bar_x, bar_y, 3.0, GRID_TILE_H - 12.0, 1.5, (0.38, 0.65, 0.98, 0.95));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tab_details(
        &self,
        cr: &Context,
        icons: &mut IconCache,
        items: &[FenceItem],
        view_mode: TabViewMode,
        body: (f32, f32, f32, f32),
        scroll: f32,
        sort: DetailSort,
        selected_ids: &HashSet<String>,
        reorder_insert_idx: Option<usize>,
        meta_map: &HashMap<String, FileMeta>,
        text_white: (f64, f64, f64, f64),
        text_muted: (f64, f64, f64, f64),
        divider: (f64, f64, f64, f64),
    ) {
        let (bl, bt, br, bb) = body;
        let total_w = (br - bl).max(200.0);
        let c0 = bl + 8.0;
        let c1 = bl + total_w * 0.44;
        let c2 = bl + total_w * 0.68;
        let c3 = bl + total_w * 0.85;
        let c4 = br - 8.0;

        // Header background
        cr.set_source_rgba(0.05, 0.06, 0.09, 0.45);
        cr.rectangle(bl as f64, bt as f64, (br - bl) as f64, DETAIL_HEADER_H as f64);
        let _ = cr.fill();

        let draw_col_hdr =
            |label: &str, key: DetailSortKey, left: f32, right: f32, right_align: bool| {
                let display = if sort.key == key {
                    format!("{label} {}", if sort.asc { "▲" } else { "▼" })
                } else {
                    label.to_string()
                };
                draw_text_in_rect(
                    cr,
                    &self.font_header_col,
                    &display,
                    left + 4.0,
                    bt,
                    right - 4.0,
                    bt + DETAIL_HEADER_H,
                    if right_align {
                        Alignment::Right
                    } else {
                        Alignment::Left
                    },
                    VAlign::Center,
                    false,
                    if sort.key == key {
                        text_white
                    } else {
                        text_muted
                    },
                );
            };

        draw_col_hdr("Name", DetailSortKey::Name, c0, c1, false);
        draw_col_hdr("Date modified", DetailSortKey::Modified, c1, c2, false);
        draw_col_hdr("Type", DetailSortKey::Type, c2, c3, false);
        draw_col_hdr("Size", DetailSortKey::Size, c3, c4, true);

        draw_line(cr, bl, bt + DETAIL_HEADER_H, br, bt + DETAIL_HEADER_H, divider);
        for cx in [c1, c2, c3] {
            draw_line(cr, cx, bt, cx, bb, divider);
        }

        let _ = cr.save();
        cr.rectangle(
            bl as f64,
            (bt + DETAIL_HEADER_H) as f64,
            (br - bl).max(0.0) as f64,
            (bb - (bt + DETAIL_HEADER_H)).max(0.0) as f64,
        );
        cr.clip();

        let ordered = sorted_items_slice(items, view_mode, sort, meta_map);
        for (idx, item) in ordered.iter().enumerate() {
            let ry = bt + DETAIL_HEADER_H + (idx as f32) * DETAIL_ROW_H - scroll;
            if ry + DETAIL_ROW_H < bt + DETAIL_HEADER_H {
                continue;
            }
            if ry > bb {
                break;
            }
            if selected_ids.contains(&item.id) {
                cr.set_source_rgba(0.38, 0.65, 0.98, 0.28);
                cr.rectangle(
                    (bl + 2.0) as f64,
                    ry as f64,
                    (br - bl - 4.0).max(0.0) as f64,
                    DETAIL_ROW_H as f64,
                );
                let _ = cr.fill();
            }

            if let Some(surf) = icons.get_or_load(&item.target_path, 32) {
                draw_surface_scaled(cr, surf, c0 + 2.0, ry + 5.0, 16.0, 16.0);
            }

            draw_text_in_rect(
                cr,
                &self.font_detail,
                &item.label,
                c0 + 24.0,
                ry,
                c1 - 6.0,
                ry + DETAIL_ROW_H,
                Alignment::Left,
                VAlign::Center,
                false,
                text_white,
            );

            if let Some(m) = meta_map.get(&item.target_path) {
                draw_text_in_rect(
                    cr,
                    &self.font_detail,
                    &m.modified_str,
                    c1 + 6.0,
                    ry,
                    c2 - 6.0,
                    ry + DETAIL_ROW_H,
                    Alignment::Left,
                    VAlign::Center,
                    false,
                    text_muted,
                );
                draw_text_in_rect(
                    cr,
                    &self.font_detail,
                    &m.type_label,
                    c2 + 6.0,
                    ry,
                    c3 - 6.0,
                    ry + DETAIL_ROW_H,
                    Alignment::Left,
                    VAlign::Center,
                    false,
                    text_muted,
                );
                draw_text_in_rect(
                    cr,
                    &self.font_detail,
                    &m.size_str,
                    c3 + 4.0,
                    ry,
                    c4 - 2.0,
                    ry + DETAIL_ROW_H,
                    Alignment::Right,
                    VAlign::Center,
                    false,
                    text_muted,
                );
            }
        }

        if let Some(ins_idx) = reorder_insert_idx {
            let clamped = ins_idx.min(ordered.len());
            let bar_y = bt + DETAIL_HEADER_H + (clamped as f32) * DETAIL_ROW_H - scroll - 1.0;
            fill_rounded_rect(cr, bl + 6.0, bar_y, (br - bl - 12.0).max(0.0), 2.5, 1.2, (0.38, 0.65, 0.98, 0.95));
        }

        let _ = cr.restore();
    }

    fn draw_drag_ghost(&self, cr: &Context, label: &str, gx: f32, gy: f32) {
        let w = (label.chars().count() as f32 * 7.2 + 24.0).clamp(80.0, 220.0);
        let l = gx + 12.0;
        let t = gy + 12.0;
        let h = 26.0;
        fill_rounded_rect(cr, l, t, w, h, 8.0, (0.12, 0.16, 0.24, 0.92));
        stroke_rounded_rect(cr, l, t, w, h, 8.0, 1.2, (0.38, 0.65, 0.98, 0.90));
        draw_text_in_rect(
            cr,
            &self.font_tab,
            label,
            l,
            t,
            l + w,
            t + h,
            Alignment::Center,
            VAlign::Center,
            false,
            (0.98, 0.99, 1.0, 1.0),
        );
    }
}
