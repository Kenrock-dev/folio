use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local};
use gio::prelude::*;
use gtk::prelude::*;

use crate::model::{DesktopIcon, FenceItem, FileMeta, ItemKind};

pub const SHELL_THIS_PC: &str = "folio://computer";
pub const SHELL_RECYCLE_BIN: &str = "folio://trash";

static HID_NATIVE_ICONS: AtomicBool = AtomicBool::new(false);

pub fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed == "/" {
        return "/".to_string();
    }
    trimmed.trim_end_matches('/').to_string()
}

pub fn is_virtual_shell_target(target: &str) -> bool {
    let t = target.trim();
    t == SHELL_THIS_PC || t == SHELL_RECYCLE_BIN
}

#[derive(Debug, Default, Clone)]
pub struct DesktopEntryInfo {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub hidden: bool,
    pub no_display: bool,
}

pub fn parse_desktop_entry(path: &Path) -> DesktopEntryInfo {
    let mut info = DesktopEntryInfo::default();
    let Ok(content) = std::fs::read_to_string(path) else {
        return info;
    };
    let mut in_main = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_main = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "Name" if info.name.is_none() => info.name = Some(val.to_string()),
                "Icon" if info.icon.is_none() => info.icon = Some(val.to_string()),
                "Hidden" => info.hidden = val.eq_ignore_ascii_case("true"),
                "NoDisplay" => info.no_display = val.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }
    info
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn primary_desktop_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_DESKTOP_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    let home = home_dir()?;
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let user_dirs = config_home.join("user-dirs.dirs");
    if let Ok(content) = std::fs::read_to_string(&user_dirs) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("XDG_DESKTOP_DIR=") {
                let unquoted = rest.trim().trim_matches('"');
                let expanded = if let Some(sub) = unquoted.strip_prefix("$HOME/") {
                    home.join(sub)
                } else if unquoted == "$HOME" {
                    home.clone()
                } else {
                    PathBuf::from(unquoted)
                };
                if expanded.is_dir() {
                    return Some(expanded);
                }
            }
        }
    }
    let fallback = home.join("Desktop");
    if fallback.is_dir() {
        Some(fallback)
    } else {
        let _ = std::fs::create_dir_all(&fallback);
        Some(fallback)
    }
}

pub fn desktop_directories() -> Vec<PathBuf> {
    primary_desktop_dir().into_iter().collect()
}

pub fn classify_path(path: &Path) -> (ItemKind, String) {
    let raw = path.to_string_lossy();
    if raw == SHELL_THIS_PC {
        return (ItemKind::System, "Computer".into());
    }
    if raw == SHELL_RECYCLE_BIN {
        return (ItemKind::System, "Trash".into());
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
    if ext.as_deref() == Some("desktop") {
        let entry = parse_desktop_entry(path);
        let label = entry.name.unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Application")
                .to_string()
        });
        return (ItemKind::Shortcut, label);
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
    if name.starts_with('.') || name.ends_with('~') {
        return true;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("desktop"))
        .unwrap_or(false)
    {
        let info = parse_desktop_entry(path);
        if info.hidden || info.no_display {
            return true;
        }
    }
    false
}

pub fn scan_desktop_icons(
    fenced_keys: &HashSet<String>,
    saved_positions: &HashMap<String, (f32, f32)>,
    auto_arrange: bool,
    show_system_icons: bool,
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

    if show_system_icons {
        for (target, label, is_rb) in [
            (SHELL_THIS_PC, "Computer", false),
            (SHELL_RECYCLE_BIN, "Trash", true),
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

pub fn launch_target(target_path: &str) {
    let trimmed = target_path.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let spawn_detached = |bin: &str, args: &[&str]| -> bool {
            Command::new(bin)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
        };

        if trimmed == SHELL_THIS_PC {
            // Use local root path so every file manager (including ones without GVfs URI support) opens cleanly.
            if !spawn_detached("xdg-open", &["/"]) {
                let _ = spawn_detached("gio", &["open", "/"]);
            }
            return;
        }
        if trimmed == SHELL_RECYCLE_BIN {
            if let Some(files_dir) = trash_files_dir() {
                let _ = std::fs::create_dir_all(&files_dir);
                let dir_str = files_dir.to_string_lossy().to_string();
                if !spawn_detached("xdg-open", &[&dir_str]) {
                    let _ = spawn_detached("gio", &["open", &dir_str]);
                }
            }
            return;
        }

        let path = Path::new(&trimmed);
        if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("desktop"))
            .unwrap_or(false)
        {
            if Command::new("gio")
                .args(["launch", &trimmed])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                return;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if Command::new("gtk-launch")
                    .arg(stem)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
                {
                    return;
                }
            }
        }

        if !spawn_detached("xdg-open", &[&trimmed]) {
            let _ = spawn_detached("gio", &["open", &trimmed]);
        }
    });
}

pub fn open_file_location(target_path: &str) {
    let trimmed = target_path.trim().to_string();
    if trimmed.is_empty() || is_virtual_shell_target(&trimmed) {
        return;
    }
    std::thread::spawn(move || {
        let uri = gio::File::for_path(&trimmed).uri().to_string();
        let arg = format!("['{}']", uri.replace('\'', "\\'"));
        let shown = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.FileManager1",
                "--object-path",
                "/org/freedesktop/FileManager1",
                "--method",
                "org.freedesktop.FileManager1.ShowItems",
                &arg,
                "",
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !shown {
            if let Some(parent) = Path::new(&trimmed).parent() {
                let _ = Command::new("xdg-open").arg(parent).spawn();
            }
        }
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
    gio::File::for_path(path)
        .trash(gio::Cancellable::NONE)
        .is_ok()
}

fn trash_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("Trash"));
    }
    Some(home_dir()?.join(".local").join("share").join("Trash"))
}

fn trash_files_dir() -> Option<PathBuf> {
    Some(trash_dir()?.join("files"))
}

pub fn is_trash_empty() -> bool {
    let Some(files) = trash_files_dir() else {
        return true;
    };
    let Ok(mut rd) = std::fs::read_dir(&files) else {
        return true;
    };
    rd.next().is_none()
}

pub fn empty_recycle_bin() {
    if Command::new("gio")
        .args(["trash", "--empty"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return;
    }
    if let Some(trash) = trash_dir() {
        for sub in ["files", "info"] {
            let dir = trash.join(sub);
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_dir() && !p.is_symlink() {
                        let _ = std::fs::remove_dir_all(&p);
                    } else {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }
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
    let src_key = normalize_path_key(src_p);
    let dst_key = normalize_path_key(dst_p);
    if src_key == dst_key || dst_key.starts_with(&format!("{src_key}/")) {
        return false;
    }
    if let Some(parent) = src_p.parent() {
        if normalize_path_key(parent) == dst_key {
            return false;
        }
    }

    let Some(file_name) = src_p.file_name() else {
        return false;
    };
    let mut target = dst_p.join(file_name);
    if target.exists() {
        let stem = src_p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("item");
        let ext = src_p.extension().and_then(|s| s.to_str());
        let mut n = 2u32;
        while target.exists() && n < 500 {
            let next = match ext {
                Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
                _ => format!("{stem} ({n})"),
            };
            target = dst_p.join(next);
            n += 1;
        }
    }

    if std::fs::rename(src_p, &target).is_ok() {
        return true;
    }

    // Cross-device move fallback via GIO
    let g_src = gio::File::for_path(src_p);
    let g_dst = gio::File::for_path(&target);
    g_src
        .move_(
            &g_dst,
            gio::FileCopyFlags::NONE,
            gio::Cancellable::NONE,
            None,
        )
        .is_ok()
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

pub fn create_new_file_in(dir: &Path, base_name: &str, ext: &str) -> Option<PathBuf> {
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

    std::fs::write(&candidate, b"").ok()?;
    Some(candidate)
}

pub fn create_new_file_exact_in(dir: &Path, file_name: &str) -> Option<PathBuf> {
    let trimmed = file_name.trim();
    if trimmed.is_empty() || trimmed.contains(['/', '\0']) || trimmed == "." || trimmed == ".." {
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

pub fn pick_folder_dialog(parent: Option<&gtk::Window>, title: &str) -> Option<PathBuf> {
    let dialog = gtk::FileChooserDialog::with_buttons(
        Some(title),
        parent,
        gtk::FileChooserAction::SelectFolder,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Select", gtk::ResponseType::Accept),
        ],
    );
    dialog.set_keep_above(true);
    let result = if dialog.run() == gtk::ResponseType::Accept {
        dialog.filename()
    } else {
        None
    };
    dialog.close();
    result
}

fn autostart_desktop_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(home_dir()?.join(".config")))?;
    Some(config.join("autostart").join("folio.desktop"))
}

pub fn is_run_on_startup_enabled() -> bool {
    autostart_desktop_path()
        .map(|p| p.exists())
        .unwrap_or(false)
}

pub fn set_run_on_startup(enabled: bool) -> bool {
    let Some(path) = autostart_desktop_path() else {
        return false;
    };
    if !enabled {
        let _ = std::fs::remove_file(&path);
        return true;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let contents = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Folio\n\
         Comment=Folio Desktop Organizer\n\
         Exec=\"{}\"\n\
         Icon=folder\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n",
        exe.to_string_lossy()
    );
    std::fs::write(&path, contents).is_ok()
}

fn detect_desktop_icons_gsettings() -> Option<(&'static str, &'static str)> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let candidates: &[(&str, &str)] = if desktop.contains("cinnamon") {
        &[
            ("org.nemo.desktop", "show-desktop-icons"),
            ("org.gnome.desktop.background", "show-desktop-icons"),
        ]
    } else if desktop.contains("mate") {
        &[("org.mate.background", "show-desktop-icons")]
    } else {
        &[
            ("org.nemo.desktop", "show-desktop-icons"),
            ("org.gnome.desktop.background", "show-desktop-icons"),
            ("org.mate.background", "show-desktop-icons"),
        ]
    };

    for &(schema, key) in candidates {
        if let Ok(out) = Command::new("gsettings").args(["get", schema, key]).output() {
            if out.status.success() {
                return Some((schema, key));
            }
        }
    }
    None
}

pub fn are_native_desktop_icons_visible() -> Option<bool> {
    let (schema, key) = detect_desktop_icons_gsettings()?;
    let out = Command::new("gsettings")
        .args(["get", schema, key])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    match text.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub fn set_native_desktop_icons_visible(visible: bool) {
    let Some((schema, key)) = detect_desktop_icons_gsettings() else {
        return;
    };
    let Some(curr) = are_native_desktop_icons_visible() else {
        return;
    };
    if curr == visible {
        return;
    }
    let val = if visible { "true" } else { "false" };
    if Command::new("gsettings")
        .args(["set", schema, key, val])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        HID_NATIVE_ICONS.store(!visible, Ordering::SeqCst);
    }
}

pub fn restore_native_desktop_icons_if_hidden() {
    if HID_NATIVE_ICONS.swap(false, Ordering::SeqCst) {
        set_native_desktop_icons_visible(true);
    }
}

pub fn open_system_settings(section: &str) {
    let section = section.to_string();
    std::thread::spawn(move || {
        let de = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let candidates: Vec<(&str, Vec<&str>)> = if de.contains("cinnamon") {
            match section.as_str() {
                "display" => vec![("cinnamon-settings", vec!["display"])],
                _ => vec![("cinnamon-settings", vec!["backgrounds"])],
            }
        } else if de.contains("gnome") {
            match section.as_str() {
                "display" => vec![("gnome-control-center", vec!["display"])],
                _ => vec![("gnome-control-center", vec!["background"])],
            }
        } else if de.contains("kde") {
            match section.as_str() {
                "display" => vec![("systemsettings", vec!["kcm_kscreen"])],
                _ => vec![("systemsettings", vec!["kcm_wallpaper"])],
            }
        } else {
            match section.as_str() {
                "display" => vec![
                    ("cinnamon-settings", vec!["display"]),
                    ("gnome-control-center", vec!["display"]),
                    ("xfce4-display-settings", vec![]),
                    ("systemsettings", vec![]),
                ],
                _ => vec![
                    ("cinnamon-settings", vec!["backgrounds"]),
                    ("gnome-control-center", vec!["background"]),
                    ("xfdesktop-settings", vec![]),
                    ("systemsettings", vec![]),
                ],
            }
        };

        for (bin, args) in candidates {
            if Command::new(bin).args(&args).spawn().is_ok() {
                return;
            }
        }
    });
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
        "Folder".into()
    } else {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
        {
            Some("desktop") => "Application".into(),
            Some("appimage") => "AppImage".into(),
            Some("sh") | Some("bash") => "Shell Script".into(),
            Some("deb") | Some("rpm") => "Package".into(),
            Some("pdf") => "PDF Document".into(),
            Some("txt") | Some("md") => "Text Document".into(),
            Some("png") => "PNG Image".into(),
            Some("jpg") | Some("jpeg") => "JPEG Image".into(),
            Some("svg") => "SVG Image".into(),
            Some("zip") | Some("tar") | Some("gz") | Some("xz") | Some("7z") | Some("rar") => {
                "Archive".into()
            }
            Some(ext) if !ext.is_empty() => format!("{} File", ext.to_ascii_uppercase()),
            _ => "File".into(),
        }
    };

    let (size_bytes, size_str) = if is_dir {
        (None, String::new())
    } else {
        let len = meta.len();
        (Some(len), format_size(len))
    };

    FileMeta {
        modified_str,
        modified_ts,
        type_label,
        size_str,
        size_bytes,
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", (b / KB).ceil())
    } else {
        format!("{bytes} B")
    }
}
