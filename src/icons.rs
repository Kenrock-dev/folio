use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON,
    SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

use crate::shell::to_wide_null;

const CACHE_MAGIC: &[u8; 4] = b"DFIC";
const CACHE_VERSION: u32 = 1;

fn icon_cache_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Folio")
            .join("icon_cache.bin"),
    )
}

pub struct IconCache {
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
    raw_cache: HashMap<String, (u32, u32, Vec<u8>)>,
    dirty: bool,
}

impl IconCache {
    pub fn new() -> Self {
        let raw_cache = load_raw_cache_from_disk();
        Self {
            bitmaps: HashMap::new(),
            raw_cache,
            dirty: false,
        }
    }

    pub fn invalidate(&mut self, target_path: &str) {
        let key = target_path.trim().to_ascii_lowercase();
        self.bitmaps.remove(&key);
        if self.raw_cache.remove(&key).is_some() {
            self.dirty = true;
        }
    }

    pub fn clear(&mut self) {
        self.bitmaps.clear();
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

    pub fn get_or_load(
        &mut self,
        rt: &ID2D1RenderTarget,
        target_path: &str,
        size: i32,
    ) -> Option<&ID2D1Bitmap> {
        let key = target_path.trim().to_ascii_lowercase();
        let is_recycle_bin = key == crate::shell::SHELL_RECYCLE_BIN.to_ascii_lowercase();
        if !self.bitmaps.contains_key(&key) {
            let bmp = if !is_recycle_bin {
                if let Some((w, h, bgra)) = self.raw_cache.get(&key) {
                    create_d2d_bitmap(rt, bgra, *w, *h)
                } else if let Some((bgra, w, h)) = extract_icon_pixels(target_path, size) {
                    let bmp = create_d2d_bitmap(rt, &bgra, w, h);
                    self.raw_cache.insert(key.clone(), (w, h, bgra));
                    self.dirty = true;
                    bmp
                } else {
                    None
                }
            } else if let Some((bgra, w, h)) = extract_icon_pixels(target_path, size) {
                create_d2d_bitmap(rt, &bgra, w, h)
            } else {
                None
            };
            self.bitmaps.insert(key.clone(), bmp);
        }
        self.bitmaps.get(&key).and_then(|v| v.as_ref())
    }
}

fn extract_icon_pixels(target_path: &str, size: i32) -> Option<(Vec<u8>, u32, u32)> {
    if let Some(res) = extract_via_shell_factory(target_path, size) {
        return Some(res);
    }
    extract_via_shgetfileinfo(target_path)
}

fn load_raw_cache_from_disk() -> HashMap<String, (u32, u32, Vec<u8>)> {
    let mut map = HashMap::new();
    let Some(path) = icon_cache_path() else {
        return map;
    };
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
    let Some(path) = icon_cache_path() else {
        return;
    };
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

fn create_d2d_bitmap(
    rt: &ID2D1RenderTarget,
    bgra: &[u8],
    w: u32,
    h: u32,
) -> Option<ID2D1Bitmap> {
    if w == 0 || h == 0 || bgra.len() < (w * h * 4) as usize {
        return None;
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
        width: w,
        height: h,
    };
    unsafe {
        rt.CreateBitmap(size, Some(bgra.as_ptr() as *const c_void), w * 4, &props)
            .ok()
    }
}

fn extract_via_shell_factory(target_path: &str, size: i32) -> Option<(Vec<u8>, u32, u32)> {
    let w_path = to_wide_null(target_path);
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(w_path.as_ptr()), None).ok()?;
        let hbmp = factory
            .GetImage(
                SIZE {
                    cx: size,
                    cy: size,
                },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        let result = hbitmap_to_premultiplied_bgra(hbmp);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        result
    }
}

fn extract_via_shgetfileinfo(target_path: &str) -> Option<(Vec<u8>, u32, u32)> {
    let w_path = to_wide_null(target_path);
    let mut sfi = SHFILEINFOW::default();
    unsafe {
        let mut res = SHGetFileInfoW(
            PCWSTR(w_path.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if res == 0 || sfi.hIcon.is_invalid() {
            res = SHGetFileInfoW(
                PCWSTR(w_path.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut sfi),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            );
        }
        if res == 0 || sfi.hIcon.is_invalid() {
            return None;
        }
        let mut ii = ICONINFO::default();
        let ok = GetIconInfo(sfi.hIcon, &mut ii).is_ok();
        let _ = DestroyIcon(sfi.hIcon);
        if !ok {
            return None;
        }
        let out = if !ii.hbmColor.is_invalid() {
            hbitmap_to_premultiplied_bgra(ii.hbmColor)
        } else {
            None
        };
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
        }
        out
    }
}

unsafe fn hbitmap_to_premultiplied_bgra(hbmp: HBITMAP) -> Option<(Vec<u8>, u32, u32)> {
    let mut bm = BITMAP::default();
    if GetObjectW(
        HGDIOBJ(hbmp.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    ) == 0
    {
        return None;
    }
    let w = bm.bmWidth.max(0) as u32;
    let h = bm.bmHeight.max(0) as u32;
    if w == 0 || h == 0 {
        return None;
    }

    let screen_dc = GetDC(HWND::default());
    let mem_dc = CreateCompatibleDC(screen_dc);
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w as i32;
    bmi.bmiHeader.biHeight = -(h as i32); // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut buf = vec![0u8; (w * h * 4) as usize];
    let lines = GetDIBits(
        mem_dc,
        hbmp,
        0,
        h,
        Some(buf.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(HWND::default(), screen_dc);
    if lines == 0 {
        return None;
    }

    let any_alpha = buf.chunks_exact(4).any(|px| px[3] != 0);
    if !any_alpha {
        for px in buf.chunks_exact_mut(4) {
            px[3] = 255;
        }
    } else {
        // Premultiply RGB by alpha for Direct2D D2D1_ALPHA_MODE_PREMULTIPLIED
        for px in buf.chunks_exact_mut(4) {
            let a = px[3] as u32;
            px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
        }
    }

    Some((buf, w, h))
}
