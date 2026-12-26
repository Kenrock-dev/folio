use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cairo::{Format, ImageSurface};
use gdk_pixbuf::Pixbuf;
use gio::prelude::*;
use gtk::prelude::*;

use crate::db::app_data_dir;
use crate::linux::shell::{
    is_trash_empty, parse_desktop_entry, SHELL_RECYCLE_BIN, SHELL_THIS_PC,
};

const CACHE_MAGIC: &[u8; 4] = b"FLIC";
const CACHE_VERSION: u32 = 1;

fn icon_cache_path() -> PathBuf {
    app_data_dir().join("icon_cache.bin")
}

pub struct IconCache {
    surfaces: HashMap<String, Option<ImageSurface>>,
    raw_cache: HashMap<String, (u32, u32, Vec<u8>)>,
    dirty: bool,
}

impl IconCache {
    pub fn new() -> Self {
        let raw_cache = load_raw_cache_from_disk();
        Self {
            surfaces: HashMap::new(),
            raw_cache,
            dirty: false,
        }
    }

    pub fn invalidate(&mut self, target_path: &str) {
        let key = target_path.trim().to_string();
        self.surfaces.remove(&key);
        if self.raw_cache.remove(&key).is_some() {
            self.dirty = true;
        }
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.surfaces.clear();
        self.raw_cache.clear();
        self.dirty = true;
    }

    pub fn flush_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        save_raw_cache_to_disk(&self.raw_cache);
    }

    pub fn get_or_load(&mut self, target_path: &str, size: i32) -> Option<&ImageSurface> {
        let key = target_path.trim().to_string();
        if !self.surfaces.contains_key(&key) {
            let surf = if let Some((w, h, bgra)) = self.raw_cache.get(&key) {
                create_cairo_surface(bgra, *w, *h)
            } else if let Some((bgra, w, h)) = extract_icon_pixels(target_path, size) {
                let surf = create_cairo_surface(&bgra, w, h);
                self.raw_cache.insert(key.clone(), (w, h, bgra));
                self.dirty = true;
                surf
            } else {
                None
            };
            self.surfaces.insert(key.clone(), surf);
        }
        self.surfaces.get(&key).and_then(|v| v.as_ref())
    }
}

fn create_cairo_surface(bgra: &[u8], w: u32, h: u32) -> Option<ImageSurface> {
    if w == 0 || h == 0 || bgra.len() < (w * h * 4) as usize {
        return None;
    }
    let stride = Format::ARgb32.stride_for_width(w).ok()?;
    let data = bgra.to_vec();
    ImageSurface::create_for_data(data, Format::ARgb32, w as i32, h as i32, stride).ok()
}

fn pixbuf_to_premultiplied_argb32(pixbuf: &Pixbuf) -> Option<(Vec<u8>, u32, u32)> {
    let w = pixbuf.width().max(0) as u32;
    let h = pixbuf.height().max(0) as u32;
    if w == 0 || h == 0 {
        return None;
    }
    let n_channels = pixbuf.n_channels() as usize;
    let rowstride = pixbuf.rowstride() as usize;
    let has_alpha = pixbuf.has_alpha();
    // Safe read of pixel buffer bytes
    let pixels = unsafe { pixbuf.pixels() };

    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h as usize {
        let src_row = &pixels[y * rowstride..];
        let dst_row = &mut out[y * (w as usize) * 4..(y + 1) * (w as usize) * 4];
        for x in 0..w as usize {
            let si = x * n_channels;
            let di = x * 4;
            let r = src_row[si] as u32;
            let g = src_row[si + 1] as u32;
            let b = src_row[si + 2] as u32;
            let a = if has_alpha && n_channels >= 4 {
                src_row[si + 3] as u32
            } else {
                255
            };
            // Cairo ARgb32 on little-endian is [B, G, R, A] premultiplied
            dst_row[di] = ((b * a + 127) / 255) as u8;
            dst_row[di + 1] = ((g * a + 127) / 255) as u8;
            dst_row[di + 2] = ((r * a + 127) / 255) as u8;
            dst_row[di + 3] = a as u8;
        }
    }
    Some((out, w, h))
}

fn load_named_icon(theme: &gtk::IconTheme, name: &str, size: i32) -> Option<Pixbuf> {
    if name.is_empty() {
        return None;
    }
    if Path::new(name).is_absolute() && Path::new(name).is_file() {
        return Pixbuf::from_file_at_scale(name, size, size, true).ok();
    }
    let clean = name
        .strip_suffix(".png")
        .or_else(|| name.strip_suffix(".svg"))
        .or_else(|| name.strip_suffix(".xpm"))
        .unwrap_or(name);
    theme
        .load_icon(clean, size, gtk::IconLookupFlags::FORCE_SIZE)
        .ok()
        .flatten()
        .or_else(|| {
            theme
                .load_icon(name, size, gtk::IconLookupFlags::FORCE_SIZE)
                .ok()
                .flatten()
        })
}

fn extract_icon_pixels(target_path: &str, size: i32) -> Option<(Vec<u8>, u32, u32)> {
    let theme = gtk::IconTheme::default()?;
    let target = target_path.trim();

    if target == SHELL_THIS_PC {
        let pb = load_named_icon(&theme, "computer", size)
            .or_else(|| load_named_icon(&theme, "user-home", size))?;
        return pixbuf_to_premultiplied_argb32(&pb);
    }

    if target == SHELL_RECYCLE_BIN {
        let icon_name = if is_trash_empty() {
            "user-trash"
        } else {
            "user-trash-full"
        };
        let pb = load_named_icon(&theme, icon_name, size)
            .or_else(|| load_named_icon(&theme, "user-trash", size))?;
        return pixbuf_to_premultiplied_argb32(&pb);
    }

    let path = Path::new(target);

    // 1. .desktop files: resolve Icon= key
    if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("desktop"))
        .unwrap_or(false)
    {
        let entry = parse_desktop_entry(path);
        if let Some(ref icon_name) = entry.icon {
            if let Some(pb) = load_named_icon(&theme, icon_name, size) {
                return pixbuf_to_premultiplied_argb32(&pb);
            }
        }
        if let Some(pb) = load_named_icon(&theme, "application-x-executable", size) {
            return pixbuf_to_premultiplied_argb32(&pb);
        }
    }

    // 2. Direct image thumbnails for small image files
    if path.is_file() {
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "bmp" | "ico" | "svg"
            ) {
                if let Ok(meta) = std::fs::metadata(path) {
                    if meta.len() < 8 * 1024 * 1024 {
                        if let Ok(pb) = Pixbuf::from_file_at_scale(path, size, size, true) {
                            return pixbuf_to_premultiplied_argb32(&pb);
                        }
                    }
                }
            }
        }
    }

    // 3. GIO standard::icon lookup (covers folders, symlinks, all MIME types)
    let gfile = gio::File::for_path(path);
    if let Ok(info) = gfile.query_info(
        "standard::icon",
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    ) {
        if let Some(gicon) = info.icon() {
            if let Some(icon_info) =
                theme.lookup_by_gicon(&gicon, size, gtk::IconLookupFlags::FORCE_SIZE)
            {
                if let Ok(pb) = icon_info.load_icon() {
                    return pixbuf_to_premultiplied_argb32(&pb);
                }
            }
        }
    }

    // 4. Fallbacks
    let fallback = if path.is_dir() {
        "folder"
    } else {
        "text-x-generic"
    };
    let pb = load_named_icon(&theme, fallback, size)?;
    pixbuf_to_premultiplied_argb32(&pb)
}

fn load_raw_cache_from_disk() -> HashMap<String, (u32, u32, Vec<u8>)> {
    let mut map = HashMap::new();
    let path = icon_cache_path();
    let Ok(data) = std::fs::read(&path) else {
        return map;
    };
    if data.len() < 8 || &data[0..4] != CACHE_MAGIC {
        return map;
    }
    let ver = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    if ver != CACHE_VERSION {
        return map;
    }
    let mut pos = 8usize;
    let read_u32 = |buf: &[u8], p: &mut usize| -> Option<u32> {
        if *p + 4 > buf.len() {
            return None;
        }
        let v = u32::from_le_bytes([buf[*p], buf[*p + 1], buf[*p + 2], buf[*p + 3]]);
        *p += 4;
        Some(v)
    };
    while pos < data.len() {
        let Some(key_len) = read_u32(&data, &mut pos) else {
            break;
        };
        let key_len = key_len as usize;
        if pos + key_len > data.len() {
            break;
        }
        let Ok(key) = std::str::from_utf8(&data[pos..pos + key_len]) else {
            break;
        };
        let key = key.to_string();
        pos += key_len;
        let Some(w) = read_u32(&data, &mut pos) else {
            break;
        };
        let Some(h) = read_u32(&data, &mut pos) else {
            break;
        };
        let Some(bgra_len) = read_u32(&data, &mut pos) else {
            break;
        };
        let bgra_len = bgra_len as usize;
        if pos + bgra_len > data.len() {
            break;
        }
        let bgra = data[pos..pos + bgra_len].to_vec();
        pos += bgra_len;
        map.insert(key, (w, h, bgra));
    }
    map
}

fn save_raw_cache_to_disk(map: &HashMap<String, (u32, u32, Vec<u8>)>) {
    let path = icon_cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut buf = Vec::with_capacity(map.len() * 10_000 + 16);
    buf.extend_from_slice(CACHE_MAGIC);
    buf.extend_from_slice(&CACHE_VERSION.to_le_bytes());
    for (key, (w, h, bgra)) in map {
        let kb = key.as_bytes();
        buf.extend_from_slice(&(kb.len() as u32).to_le_bytes());
        buf.extend_from_slice(kb);
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(&(bgra.len() as u32).to_le_bytes());
        buf.extend_from_slice(bgra);
    }
    let tmp = path.with_extension("bin.tmp");
    if std::fs::write(&tmp, &buf).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}
