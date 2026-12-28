use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;

use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget,
    ID2D1SolidColorBrush, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::icons::IconCache;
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
    pub file_meta: &'a HashMap<String, FileMeta>,
    pub tab_sorts: &'a HashMap<String, DetailSort>,
    pub tab_scrolls: &'a HashMap<String, f32>,
    pub tab_browse: &'a HashMap<String, Vec<PathBuf>>,
    pub browse_items: &'a HashMap<String, Vec<FenceItem>>,
    pub work_rects: &'a [(f32, f32, f32, f32)],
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
        (tab.label.len() as f32 * 7.2 + 42.0).clamp(74.0, 146.0)
    } else {
        (tab.label.len() as f32 * 7.2 + 26.0).clamp(58.0, 128.0)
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
        let ma = meta_map.get(&a.target_path.to_ascii_lowercase());
        let mb = meta_map.get(&b.target_path.to_ascii_lowercase());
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

pub fn sorted_tab_items<'a>(
    tab: &'a FenceTab,
    sort: DetailSort,
    meta_map: &HashMap<String, FileMeta>,
) -> Vec<&'a FenceItem> {
    sorted_items_slice(&tab.items, tab.view_mode, sort, meta_map)
}

pub struct D2DRenderer {
    _d2d_factory: ID2D1Factory,
    _dwrite_factory: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    fmt_title: IDWriteTextFormat,
    fmt_tab: IDWriteTextFormat,
    fmt_icon_label: IDWriteTextFormat,
    fmt_detail: IDWriteTextFormat,
    fmt_detail_right: IDWriteTextFormat,
    fmt_header_col: IDWriteTextFormat,
    mem_dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    pub width: i32,
    pub height: i32,
}

impl D2DRenderer {
    pub fn new(width: i32, height: i32) -> Result<Self, String> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;
            let dwrite_factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                    .map_err(|e| format!("DWriteCreateFactory failed: {e}"))?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };

            let rt = d2d_factory
                .CreateDCRenderTarget(&props)
                .map_err(|e| format!("CreateDCRenderTarget failed: {e}"))?;

            let make_fmt = |size: f32,
                            weight,
                            align,
                            valign,
                            wrap|
             -> Result<IDWriteTextFormat, String> {
                let fmt = dwrite_factory
                    .CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("en-us"),
                    )
                    .map_err(|e| format!("CreateTextFormat failed: {e}"))?;
                let _ = fmt.SetTextAlignment(align);
                let _ = fmt.SetParagraphAlignment(valign);
                let _ = fmt.SetWordWrapping(wrap);
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(ellipsis) = dwrite_factory.CreateEllipsisTrimmingSign(&fmt) {
                    let _ = fmt.SetTrimming(&trim, &ellipsis);
                }
                Ok(fmt)
            };

            let fmt_title = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_tab = make_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_icon_label = make_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                DWRITE_WORD_WRAPPING_WRAP,
            )?;
            let fmt_detail = make_fmt(
                12.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_detail_right = make_fmt(
                12.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;
            let fmt_header_col = make_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            )?;

            let (mem_dc, dib, old_bmp) = create_surface_dib(width.max(1), height.max(1))?;

            Ok(Self {
                _d2d_factory: d2d_factory,
                _dwrite_factory: dwrite_factory,
                rt,
                fmt_title,
                fmt_tab,
                fmt_icon_label,
                fmt_detail,
                fmt_detail_right,
                fmt_header_col,
                mem_dc,
                dib,
                old_bmp,
                width: width.max(1),
                height: height.max(1),
            })
        }
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return;
        }
        unsafe {
            let _ = SelectObject(self.mem_dc, self.old_bmp);
            let _ = DeleteObject(HGDIOBJ(self.dib.0));
            let _ = DeleteDC(self.mem_dc);
            if let Ok((dc, dib, old)) = create_surface_dib(w, h) {
                self.mem_dc = dc;
                self.dib = dib;
                self.old_bmp = old;
                self.width = w;
                self.height = h;
            }
        }
    }

    pub fn render_and_present(
        &self,
        hwnd: HWND,
        win_x: i32,
        win_y: i32,
        icons: &mut IconCache,
        st: &RenderState<'_>,
    ) {
        unsafe {
            let rc = RECT {
                left: 0,
                top: 0,
                right: self.width,
                bottom: self.height,
            };
            if self.rt.BindDC(self.mem_dc, &rc).is_err() {
                return;
            }

            let rt_base: ID2D1RenderTarget = self.rt.clone().into();
            self.rt.BeginDraw();
            // Clear entire virtual screen to alpha = 0 so Windows taskbars on all monitors
            // remain 100% click-through, then fill only each monitor's work area with alpha = 1/255
            // so empty-desktop marquee drag-select and instant right-click still work everywhere.
            self.rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            if !st.hidden {
                if let Some(hit_brush) = self.brush(0.0, 0.0, 0.0, 1.0 / 255.0) {
                    for &(l, t, r, b) in st.work_rects {
                        self.rt.FillRectangle(
                            &D2D_RECT_F {
                                left: l,
                                top: t,
                                right: r,
                                bottom: b,
                            },
                            &hit_brush,
                        );
                    }
                }
                self.draw_desktop_icons(&rt_base, icons, st);
                for frame in st.frames {
                    self.draw_frame(&rt_base, icons, frame, st);
                }
                if let Some((x, y, w, h)) = st.marquee {
                    self.draw_marquee(&rt_base, x, y, w, h);
                }
                if let Some((label, gx, gy)) = st.drag_ghost {
                    self.draw_drag_ghost(&rt_base, label, gx, gy);
                }
            }

            let _ = self.rt.EndDraw(None, None);

            let pt_dst = POINT { x: win_x, y: win_y };
            let pt_src = POINT { x: 0, y: 0 };
            let sz = SIZE {
                cx: self.width,
                cy: self.height,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                HDC::default(),
                Some(&pt_dst),
                Some(&sz),
                self.mem_dc,
                Some(&pt_src),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    pub fn measure_text_width(&self, text: &str, fmt: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            if let Ok(layout) = self._dwrite_factory.CreateTextLayout(&wide, fmt, 4096.0, 32.0) {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace.ceil();
                }
            }
        }
        (text.chars().count() as f32 * 6.8).max(16.0)
    }

    /// Returns clickable breadcrumb segments `(label, left_x, right_x, depth)` where
    /// `depth == 0` is the tab root and `depth == 1..=browse_stack.len()` are nested folders.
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
            let text_w = self.measure_text_width(&label, &self.fmt_detail) + 6.0;
            let right = (cur_x + text_w).min(max_right);
            out.push((label, cur_x, right, depth));
            cur_x = right;
        }
        out
    }

    unsafe fn brush(&self, r: f32, g: f32, b: f32, a: f32) -> Option<ID2D1SolidColorBrush> {
        let rt: ID2D1RenderTarget = self.rt.clone().into();
        rt.CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a }, None)
            .ok()
    }

    unsafe fn brush_hex(&self, hex: u32, a: f32) -> Option<ID2D1SolidColorBrush> {
        let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
        let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
        let b = (hex & 0xFF) as f32 / 255.0;
        self.brush(r, g, b, a)
    }

    unsafe fn draw_desktop_icons(
        &self,
        rt: &ID2D1RenderTarget,
        icons: &mut IconCache,
        st: &RenderState<'_>,
    ) {
        let Some(text_brush) = self.brush(0.97, 0.98, 0.99, 1.0) else {
            return;
        };
        let Some(shadow_brush) = self.brush(0.0, 0.0, 0.0, 0.82) else {
            return;
        };
        let Some(sel_fill) = self.brush(0.38, 0.65, 0.98, 0.28) else {
            return;
        };
        let Some(sel_border) = self.brush(0.58, 0.77, 0.99, 0.75) else {
            return;
        };

        for icon in st.desktop_icons {
            let tile_rect = D2D_RECT_F {
                left: icon.x,
                top: icon.y,
                right: icon.x + DESKTOP_TILE_W,
                bottom: icon.y + DESKTOP_TILE_H,
            };
            let is_drop_hover = st.hovered_desktop_drop_id == Some(icon.id.as_str());
            if is_drop_hover || st.selected_desktop_ids.contains(&icon.id) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: tile_rect,
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                self.rt.FillRoundedRectangle(&rr, &sel_fill);
                self.rt.DrawRoundedRectangle(
                    &rr,
                    &sel_border,
                    if is_drop_hover { 2.0 } else { 1.0 },
                    None,
                );
            }

            let icon_left = icon.x + (DESKTOP_TILE_W - 42.0) * 0.5;
            let icon_top = icon.y + 6.0;
            let icon_rc = D2D_RECT_F {
                left: icon_left,
                top: icon_top,
                right: icon_left + 42.0,
                bottom: icon_top + 42.0,
            };
            if let Some(bmp) = icons.get_or_load(rt, &icon.target_path, 48) {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&icon_rc),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }

            let w_label: Vec<u16> = icon.label.encode_utf16().collect();
            let shadow_rc = D2D_RECT_F {
                left: icon.x + 3.0,
                top: icon.y + 52.0,
                right: icon.x + DESKTOP_TILE_W - 1.0,
                bottom: icon.y + DESKTOP_TILE_H - 1.0,
            };
            let label_rc = D2D_RECT_F {
                left: icon.x + 2.0,
                top: icon.y + 51.0,
                right: icon.x + DESKTOP_TILE_W - 2.0,
                bottom: icon.y + DESKTOP_TILE_H - 2.0,
            };
            self.rt.DrawText(
                &w_label,
                &self.fmt_icon_label,
                &shadow_rc,
                &shadow_brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
            self.rt.DrawText(
                &w_label,
                &self.fmt_icon_label,
                &label_rc,
                &text_brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    unsafe fn draw_marquee(&self, _rt: &ID2D1RenderTarget, x: f32, y: f32, w: f32, h: f32) {
        let Some(fill) = self.brush(0.23, 0.51, 0.96, 0.22) else {
            return;
        };
        let Some(stroke) = self.brush(0.38, 0.65, 0.98, 0.85) else {
            return;
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: 4.0,
            radiusY: 4.0,
        };
        self.rt.FillRoundedRectangle(&rr, &fill);
        self.rt.DrawRoundedRectangle(&rr, &stroke, 1.0, None);
    }

    unsafe fn draw_frame(
        &self,
        rt: &ID2D1RenderTarget,
        icons: &mut IconCache,
        frame: &FenceFrame,
        st: &RenderState<'_>,
    ) {
        let disp_h = if frame.rolled_up {
            HEADER_H
        } else {
            frame.height
        };
        let frame_rc = D2D_RECT_F {
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + disp_h,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: frame_rc,
            radiusX: FRAME_RADIUS,
            radiusY: FRAME_RADIUS,
        };

        let is_hovered_drop = st.hovered_frame_id == Some(frame.id.as_str());
        let Some(bg) = self.brush_hex(frame.tint_color, frame.opacity.clamp(0.25, 0.96)) else {
            return;
        };
        let Some(border) = (if is_hovered_drop {
            self.brush(0.38, 0.65, 0.98, 0.9)
        } else {
            self.brush(1.0, 1.0, 1.0, 0.18)
        }) else {
            return;
        };
        let Some(divider) = self.brush(1.0, 1.0, 1.0, 0.1) else {
            return;
        };
        let Some(text_white) = self.brush(0.95, 0.97, 0.99, 0.96) else {
            return;
        };
        let Some(text_muted) = self.brush(0.78, 0.83, 0.9, 0.84) else {
            return;
        };

        self.rt.FillRoundedRectangle(&rr, &bg);
        self.rt
            .DrawRoundedRectangle(&rr, &border, if is_hovered_drop { 2.0 } else { 1.0 }, None);

        // Clip interior to frame rect
        self.rt.PushAxisAlignedClip(&frame_rc, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        // Header title
        let title_rc = D2D_RECT_F {
            left: frame.x + 14.0,
            top: frame.y,
            right: frame.x + frame.width - 88.0,
            bottom: frame.y + HEADER_H,
        };
        let w_title: Vec<u16> = frame.title.encode_utf16().collect();
        self.rt.DrawText(
            &w_title,
            &self.fmt_title,
            &title_rc,
            &text_white,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        // Header buttons: [View toggle] [Roll up]
        let active_tab = frame
            .tabs
            .iter()
            .find(|t| t.id == frame.active_tab_id)
            .or_else(|| frame.tabs.first());

        let view_label = match active_tab.map(|t| t.view_mode) {
            Some(TabViewMode::Details) => "List",
            _ => "Grid",
        };
        let view_btn_rc = D2D_RECT_F {
            left: frame.x + frame.width - 76.0,
            top: frame.y + 8.0,
            right: frame.x + frame.width - 36.0,
            bottom: frame.y + HEADER_H - 8.0,
        };
        if let Some(btn_bg) = self.brush(1.0, 1.0, 1.0, 0.1) {
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: view_btn_rc,
                    radiusX: 5.0,
                    radiusY: 5.0,
                },
                &btn_bg,
            );
        }
        let w_view: Vec<u16> = view_label.encode_utf16().collect();
        self.rt.DrawText(
            &w_view,
            &self.fmt_tab,
            &view_btn_rc,
            &text_muted,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        let rollup_glyph = if frame.rolled_up { "v" } else { "^" };
        let rollup_rc = D2D_RECT_F {
            left: frame.x + frame.width - 32.0,
            top: frame.y + 8.0,
            right: frame.x + frame.width - 10.0,
            bottom: frame.y + HEADER_H - 8.0,
        };
        let w_ru: Vec<u16> = rollup_glyph.encode_utf16().collect();
        self.rt.DrawText(
            &w_ru,
            &self.fmt_tab,
            &rollup_rc,
            &text_muted,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );

        if !frame.rolled_up {
            // Header divider
            self.rt.DrawLine(
                D2D_POINT_2F {
                    x: frame.x,
                    y: frame.y + HEADER_H,
                },
                D2D_POINT_2F {
                    x: frame.x + frame.width,
                    y: frame.y + HEADER_H,
                },
                &divider,
                1.0,
                None,
            );

            // Tab bar
            let tab_y = frame.y + HEADER_H;
            let mut tx = frame.x + 8.0;
            for tab in &frame.tabs {
                let is_active = active_tab.map(|a| a.id.as_str()) == Some(tab.id.as_str());
                let is_drop = st.hovered_tab_id == Some(tab.id.as_str());
                let is_portal = tab.portal_path.is_some();
                let tab_w = tab_pill_width(tab);
                let pill_rc = D2D_RECT_F {
                    left: tx,
                    top: tab_y + 4.0,
                    right: (tx + tab_w).min(frame.x + frame.width - 36.0),
                    bottom: tab_y + TABBAR_H - 4.0,
                };
                if pill_rc.right > pill_rc.left + 20.0 {
                    let prr = D2D1_ROUNDED_RECT {
                        rect: pill_rc,
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    if is_active || is_drop {
                        if let Some(fill) = self.brush_hex(tab.accent_color, 0.30) {
                            self.rt.FillRoundedRectangle(&prr, &fill);
                        }
                        if let Some(stroke) = self.brush_hex(tab.accent_color, 0.92) {
                            self.rt.DrawRoundedRectangle(&prr, &stroke, 1.2, None);
                        }
                    } else if let Some(fill) = self.brush(1.0, 1.0, 1.0, 0.06) {
                        self.rt.FillRoundedRectangle(&prr, &fill);
                    }

                    let text_rc = if is_portal && pill_rc.right - pill_rc.left > 34.0 {
                        // Draw crisp mini vector Folder Portal icon on the left side of the pill
                        let ix = pill_rc.left + 9.0;
                        let iy = (pill_rc.top + pill_rc.bottom) * 0.5 - 5.0;
                        let icon_alpha = if is_active { 0.96 } else { 0.72 };
                        if let Some(folder_brush) = self.brush_hex(tab.accent_color, icon_alpha) {
                            // Top folder ear
                            let ear = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: ix,
                                    top: iy,
                                    right: ix + 5.5,
                                    bottom: iy + 3.2,
                                },
                                radiusX: 1.0,
                                radiusY: 1.0,
                            };
                            self.rt.FillRoundedRectangle(&ear, &folder_brush);
                            // Folder body
                            let body = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: ix,
                                    top: iy + 2.2,
                                    right: ix + 11.5,
                                    bottom: iy + 10.2,
                                },
                                radiusX: 1.6,
                                radiusY: 1.6,
                            };
                            self.rt.FillRoundedRectangle(&body, &folder_brush);
                        }
                        // Tiny white live-link indicator dot in bottom-right corner of the folder
                        let dot = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: ix + 7.5,
                                top: iy + 6.5,
                                right: ix + 10.5,
                                bottom: iy + 9.5,
                            },
                            radiusX: 1.5,
                            radiusY: 1.5,
                        };
                        self.rt.FillRoundedRectangle(&dot, &text_white);

                        D2D_RECT_F {
                            left: pill_rc.left + 21.0,
                            top: pill_rc.top,
                            right: pill_rc.right - 6.0,
                            bottom: pill_rc.bottom,
                        }
                    } else {
                        pill_rc
                    };

                    let w_lbl: Vec<u16> = tab.label.encode_utf16().collect();
                    self.rt.DrawText(
                        &w_lbl,
                        &self.fmt_tab,
                        &text_rc,
                        if is_active { &text_white } else { &text_muted },
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                tx += tab_w + 5.0;
            }

            // "+" Add Tab button
            let add_rc = D2D_RECT_F {
                left: frame.x + frame.width - 30.0,
                top: tab_y + 5.0,
                right: frame.x + frame.width - 8.0,
                bottom: tab_y + TABBAR_H - 5.0,
            };
            let w_plus: Vec<u16> = "+".encode_utf16().collect();
            self.rt.DrawText(
                &w_plus,
                &self.fmt_title,
                &D2D_RECT_F {
                    left: add_rc.left + 5.0,
                    top: add_rc.top,
                    right: add_rc.right,
                    bottom: add_rc.bottom,
                },
                &text_muted,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );

            // Tab bar divider
            self.rt.DrawLine(
                D2D_POINT_2F {
                    x: frame.x,
                    y: tab_y + TABBAR_H,
                },
                D2D_POINT_2F {
                    x: frame.x + frame.width,
                    y: tab_y + TABBAR_H,
                },
                &divider,
                1.0,
                None,
            );

            // Body content (with optional Breadcrumb Bar when drilled into a folder)
            if let Some(tab) = active_tab {
                let browse_stack = st
                    .tab_browse
                    .get(&tab.id)
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                let is_browsing = !browse_stack.is_empty();
                let mut body_top = tab_y + TABBAR_H;

                if is_browsing {
                    let bc_rc = D2D_RECT_F {
                        left: frame.x,
                        top: body_top,
                        right: frame.x + frame.width,
                        bottom: body_top + BREADCRUMB_H,
                    };
                    if let Some(bc_bg) = self.brush(0.04, 0.05, 0.08, 0.42) {
                        self.rt.FillRectangle(&bc_rc, &bc_bg);
                    }

                    // Back button ("←")
                    let back_rc = D2D_RECT_F {
                        left: frame.x + 6.0,
                        top: body_top + 2.0,
                        right: frame.x + 30.0,
                        bottom: body_top + BREADCRUMB_H - 2.0,
                    };
                    if let Some(btn_bg) = self.brush(1.0, 1.0, 1.0, 0.08) {
                        self.rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: back_rc,
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            &btn_bg,
                        );
                    }
                    let w_back: Vec<u16> = "←".encode_utf16().collect();
                    self.rt.DrawText(
                        &w_back,
                        &self.fmt_tab,
                        &back_rc,
                        &text_white,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );

                    // Breadcrumb trail: clickable segments ("Folders › HueForge › Logs › TD-1")
                    let segments = self.breadcrumb_segments(frame, &tab.label, browse_stack);
                    let w_sep: Vec<u16> = "›".encode_utf16().collect();
                    let ancestor_brush = self
                        .brush(0.82, 0.87, 0.94, 0.88)
                        .unwrap_or_else(|| text_muted.clone());
                    let current_depth = browse_stack.len();
                    for (idx, (label, left, right, depth)) in segments.iter().enumerate() {
                        if idx > 0 {
                            let sep_rc = D2D_RECT_F {
                                left: *left - 16.0,
                                top: body_top,
                                right: *left,
                                bottom: body_top + BREADCRUMB_H,
                            };
                            self.rt.DrawText(
                                &w_sep,
                                &self.fmt_tab,
                                &sep_rc,
                                &text_muted,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                        let seg_rc = D2D_RECT_F {
                            left: *left,
                            top: body_top,
                            right: *right,
                            bottom: body_top + BREADCRUMB_H,
                        };
                        let w_seg: Vec<u16> = label.encode_utf16().collect();
                        let seg_brush = if *depth == current_depth {
                            &text_white
                        } else {
                            &ancestor_brush
                        };
                        self.rt.DrawText(
                            &w_seg,
                            &self.fmt_detail,
                            &seg_rc,
                            seg_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }

                    // Open in File Explorer button ("↗")
                    let exp_rc = D2D_RECT_F {
                        left: frame.x + frame.width - 30.0,
                        top: body_top + 2.0,
                        right: frame.x + frame.width - 6.0,
                        bottom: body_top + BREADCRUMB_H - 2.0,
                    };
                    if let Some(btn_bg) = self.brush(1.0, 1.0, 1.0, 0.08) {
                        self.rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: exp_rc,
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            &btn_bg,
                        );
                    }
                    let w_exp: Vec<u16> = "↗".encode_utf16().collect();
                    self.rt.DrawText(
                        &w_exp,
                        &self.fmt_tab,
                        &exp_rc,
                        &text_muted,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );

                    self.rt.DrawLine(
                        D2D_POINT_2F {
                            x: frame.x,
                            y: body_top + BREADCRUMB_H,
                        },
                        D2D_POINT_2F {
                            x: frame.x + frame.width,
                            y: body_top + BREADCRUMB_H,
                        },
                        &divider,
                        1.0,
                        None,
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

                let body_rc = D2D_RECT_F {
                    left: frame.x,
                    top: body_top,
                    right: frame.x + frame.width,
                    bottom: frame.y + frame.height,
                };
                let scroll = st.tab_scrolls.get(&tab.id).copied().unwrap_or(0.0);
                let sort = st.tab_sorts.get(&tab.id).copied().unwrap_or_default();
                self.rt.PushAxisAlignedClip(
                    &body_rc,
                    windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
                if active_items.is_empty() && !is_browsing && tab.portal_path.is_none() {
                    let cy = (body_rc.top + body_rc.bottom) * 0.5;
                    let msg_rc = D2D_RECT_F {
                        left: body_rc.left + 8.0,
                        top: cy - 28.0,
                        right: body_rc.right - 8.0,
                        bottom: cy - 4.0,
                    };
                    let w_empty: Vec<u16> = "Drag desktop icons here".encode_utf16().collect();
                    self.rt.DrawText(
                        &w_empty,
                        &self.fmt_tab,
                        &msg_rc,
                        &text_muted,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );

                    let (bl, bt, br, bb) = empty_portal_btn_rect(frame, body_top);
                    let btn_rc = D2D_RECT_F {
                        left: bl,
                        top: bt,
                        right: br,
                        bottom: bb,
                    };
                    let brr = D2D1_ROUNDED_RECT {
                        rect: btn_rc,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    if let Some(fill) = self.brush_hex(tab.accent_color, 0.22) {
                        self.rt.FillRoundedRectangle(&brr, &fill);
                    }
                    if let Some(stroke) = self.brush_hex(tab.accent_color, 0.72) {
                        self.rt.DrawRoundedRectangle(&brr, &stroke, 1.1, None);
                    }
                    let w_btn: Vec<u16> = "+ Link Folder Portal...".encode_utf16().collect();
                    self.rt.DrawText(
                        &w_btn,
                        &self.fmt_tab,
                        &btn_rc,
                        &text_white,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                } else {
                    match tab.view_mode {
                        TabViewMode::Grid => self.draw_tab_grid(
                            rt,
                            icons,
                            active_items,
                            is_browsing || tab.portal_path.is_some(),
                            body_rc,
                            scroll,
                            sort,
                            st.selected_fence_item_ids,
                            st.file_meta,
                            &text_white,
                            &text_muted,
                        ),
                        TabViewMode::Details => self.draw_tab_details(
                            rt,
                            icons,
                            active_items,
                            tab.view_mode,
                            body_rc,
                            scroll,
                            sort,
                            st.selected_fence_item_ids,
                            st.file_meta,
                            &text_white,
                            &text_muted,
                            &divider,
                        ),
                    }
                }
                self.rt.PopAxisAlignedClip();
            }
        }

        self.rt.PopAxisAlignedClip();
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tab_grid(
        &self,
        rt: &ID2D1RenderTarget,
        icons: &mut IconCache,
        items: &[FenceItem],
        is_browsing: bool,
        body: D2D_RECT_F,
        scroll: f32,
        sort: DetailSort,
        selected_ids: &HashSet<String>,
        meta_map: &HashMap<String, FileMeta>,
        text_white: &ID2D1SolidColorBrush,
        text_muted: &ID2D1SolidColorBrush,
    ) {
        if items.is_empty() {
            let empty_msg = if is_browsing {
                "This folder is empty"
            } else {
                "Drag desktop icons here"
            };
            let w_empty: Vec<u16> = empty_msg.encode_utf16().collect();
            self.rt.DrawText(
                &w_empty,
                &self.fmt_tab,
                &body,
                text_muted,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
            return;
        }

        let sel_fill = self.brush(0.38, 0.65, 0.98, 0.28);
        let sel_border = self.brush(0.58, 0.77, 0.99, 0.8);

        let pad = 8.0f32;
        let inner_w = (body.right - body.left - pad * 2.0).max(GRID_TILE_W);
        let cols = ((inner_w / GRID_TILE_W).floor() as usize).max(1);
        let cell_w = inner_w / (cols as f32);

        let ordered = sorted_items_slice(items, TabViewMode::Grid, sort, meta_map);
        for (idx, item) in ordered.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let ix = body.left + pad + (col as f32) * cell_w;
            let iy = body.top + pad + (row as f32) * GRID_TILE_H - scroll;
            if iy + GRID_TILE_H < body.top {
                continue;
            }
            if iy > body.bottom {
                break;
            }

            if selected_ids.contains(&item.id) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ix + 2.0,
                        top: iy + 1.0,
                        right: ix + cell_w - 2.0,
                        bottom: iy + GRID_TILE_H - 1.0,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                if let Some(ref f) = sel_fill {
                    self.rt.FillRoundedRectangle(&rr, f);
                }
                if let Some(ref s) = sel_border {
                    self.rt.DrawRoundedRectangle(&rr, s, 1.0, None);
                }
            }

            let icon_left = ix + (cell_w - 34.0) * 0.5;
            let icon_rc = D2D_RECT_F {
                left: icon_left,
                top: iy + 4.0,
                right: icon_left + 34.0,
                bottom: iy + 38.0,
            };
            if let Some(bmp) = icons.get_or_load(rt, &item.target_path, 48) {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&icon_rc),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }

            let label_rc = D2D_RECT_F {
                left: ix + 2.0,
                top: iy + 42.0,
                right: ix + cell_w - 2.0,
                bottom: iy + GRID_TILE_H - 2.0,
            };
            let w_lbl: Vec<u16> = item.label.encode_utf16().collect();
            self.rt.DrawText(
                &w_lbl,
                &self.fmt_icon_label,
                &label_rc,
                text_white,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tab_details(
        &self,
        rt: &ID2D1RenderTarget,
        icons: &mut IconCache,
        items: &[FenceItem],
        view_mode: TabViewMode,
        body: D2D_RECT_F,
        scroll: f32,
        sort: DetailSort,
        selected_ids: &HashSet<String>,
        meta_map: &HashMap<String, FileMeta>,
        text_white: &ID2D1SolidColorBrush,
        text_muted: &ID2D1SolidColorBrush,
        divider: &ID2D1SolidColorBrush,
    ) {
        let total_w = (body.right - body.left).max(200.0);
        let c0 = body.left + 8.0;
        let c1 = body.left + total_w * 0.44;
        let c2 = body.left + total_w * 0.68;
        let c3 = body.left + total_w * 0.85;
        let c4 = body.right - 8.0;

        // Column header background
        let hdr_rc = D2D_RECT_F {
            left: body.left,
            top: body.top,
            right: body.right,
            bottom: body.top + DETAIL_HEADER_H,
        };
        if let Some(hbg) = self.brush(0.05, 0.06, 0.09, 0.45) {
            self.rt.FillRectangle(&hdr_rc, &hbg);
        }

        let draw_col_hdr = |label: &str, key: DetailSortKey, left: f32, right: f32, right_align: bool| {
            let display = if sort.key == key {
                format!("{label} {}", if sort.asc { "▲" } else { "▼" })
            } else {
                label.to_string()
            };
            let w_lbl: Vec<u16> = display.encode_utf16().collect();
            let rc = D2D_RECT_F {
                left: left + 4.0,
                top: body.top,
                right: right - 4.0,
                bottom: body.top + DETAIL_HEADER_H,
            };
            self.rt.DrawText(
                &w_lbl,
                if right_align {
                    &self.fmt_detail_right
                } else {
                    &self.fmt_header_col
                },
                &rc,
                if sort.key == key { text_white } else { text_muted },
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        };

        draw_col_hdr("Name", DetailSortKey::Name, c0, c1, false);
        draw_col_hdr("Date modified", DetailSortKey::Modified, c1, c2, false);
        draw_col_hdr("Type", DetailSortKey::Type, c2, c3, false);
        draw_col_hdr("Size", DetailSortKey::Size, c3, c4, true);

        // Horizontal header divider + subtle vertical column dividers
        self.rt.DrawLine(
            D2D_POINT_2F {
                x: body.left,
                y: body.top + DETAIL_HEADER_H,
            },
            D2D_POINT_2F {
                x: body.right,
                y: body.top + DETAIL_HEADER_H,
            },
            divider,
            1.0,
            None,
        );
        for cx in [c1, c2, c3] {
            self.rt.DrawLine(
                D2D_POINT_2F { x: cx, y: body.top },
                D2D_POINT_2F {
                    x: cx,
                    y: body.bottom,
                },
                divider,
                1.0,
                None,
            );
        }

        let rows_clip = D2D_RECT_F {
            left: body.left,
            top: body.top + DETAIL_HEADER_H,
            right: body.right,
            bottom: body.bottom,
        };
        self.rt.PushAxisAlignedClip(
            &rows_clip,
            windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );

        let sel_fill = self.brush(0.38, 0.65, 0.98, 0.28);
        let ordered = sorted_items_slice(items, view_mode, sort, meta_map);
        for (idx, item) in ordered.iter().enumerate() {
            let ry = body.top + DETAIL_HEADER_H + (idx as f32) * DETAIL_ROW_H - scroll;
            if ry + DETAIL_ROW_H < rows_clip.top {
                continue;
            }
            if ry > body.bottom {
                break;
            }
            if selected_ids.contains(&item.id) {
                if let Some(ref f) = sel_fill {
                    self.rt.FillRectangle(
                        &D2D_RECT_F {
                            left: body.left + 2.0,
                            top: ry,
                            right: body.right - 2.0,
                            bottom: ry + DETAIL_ROW_H,
                        },
                        f,
                    );
                }
            }
            let icon_rc = D2D_RECT_F {
                left: c0 + 2.0,
                top: ry + 5.0,
                right: c0 + 18.0,
                bottom: ry + 21.0,
            };
            if let Some(bmp) = icons.get_or_load(rt, &item.target_path, 32) {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&icon_rc),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }

            let w_name: Vec<u16> = item.label.encode_utf16().collect();
            self.rt.DrawText(
                &w_name,
                &self.fmt_detail,
                &D2D_RECT_F {
                    left: c0 + 24.0,
                    top: ry,
                    right: c1 - 6.0,
                    bottom: ry + DETAIL_ROW_H,
                },
                text_white,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );

            if let Some(m) = meta_map.get(&item.target_path.to_ascii_lowercase()) {
                let w_date: Vec<u16> = m.modified_str.encode_utf16().collect();
                self.rt.DrawText(
                    &w_date,
                    &self.fmt_detail,
                    &D2D_RECT_F {
                        left: c1 + 6.0,
                        top: ry,
                        right: c2 - 6.0,
                        bottom: ry + DETAIL_ROW_H,
                    },
                    text_muted,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );

                let w_type: Vec<u16> = m.type_label.encode_utf16().collect();
                self.rt.DrawText(
                    &w_type,
                    &self.fmt_detail,
                    &D2D_RECT_F {
                        left: c2 + 6.0,
                        top: ry,
                        right: c3 - 6.0,
                        bottom: ry + DETAIL_ROW_H,
                    },
                    text_muted,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );

                let w_size: Vec<u16> = m.size_str.encode_utf16().collect();
                self.rt.DrawText(
                    &w_size,
                    &self.fmt_detail_right,
                    &D2D_RECT_F {
                        left: c3 + 4.0,
                        top: ry,
                        right: c4 - 2.0,
                        bottom: ry + DETAIL_ROW_H,
                    },
                    text_muted,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        self.rt.PopAxisAlignedClip();
    }

    unsafe fn draw_drag_ghost(&self, _rt: &ID2D1RenderTarget, label: &str, gx: f32, gy: f32) {
        let w = (label.len() as f32 * 7.2 + 24.0).clamp(80.0, 220.0);
        let rc = D2D_RECT_F {
            left: gx + 12.0,
            top: gy + 12.0,
            right: gx + 12.0 + w,
            bottom: gy + 38.0,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: rc,
            radiusX: 8.0,
            radiusY: 8.0,
        };
        if let Some(bg) = self.brush(0.12, 0.16, 0.24, 0.92) {
            self.rt.FillRoundedRectangle(&rr, &bg);
        }
        if let Some(st) = self.brush(0.38, 0.65, 0.98, 0.9) {
            self.rt.DrawRoundedRectangle(&rr, &st, 1.2, None);
        }
        if let Some(txt) = self.brush(0.98, 0.99, 1.0, 1.0) {
            let w_lbl: Vec<u16> = label.encode_utf16().collect();
            self.rt.DrawText(
                &w_lbl,
                &self.fmt_tab,
                &rc,
                &txt,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

impl Drop for D2DRenderer {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.mem_dc, self.old_bmp);
            let _ = DeleteObject(HGDIOBJ(self.dib.0));
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

unsafe fn create_surface_dib(width: i32, height: i32) -> Result<(HDC, HBITMAP, HGDIOBJ), String> {
    let screen_dc = GetDC(HWND::default());
    let mem_dc = CreateCompatibleDC(screen_dc);
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = width;
    bmi.bmiHeader.biHeight = -height; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut bits: *mut c_void = std::ptr::null_mut();
    let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        .map_err(|e| format!("CreateDIBSection failed: {e}"))?;
    let old = SelectObject(mem_dc, HGDIOBJ(dib.0));
    let _ = ReleaseDC(HWND::default(), screen_dc);
    Ok((mem_dc, dib, old))
}
