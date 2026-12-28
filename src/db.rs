use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use rusqlite::{params, Connection};
use uuid::Uuid;

use crate::model::{
    AppSettings, DesktopIcon, FenceFrame, FenceItem, FenceTab, ItemKind, TabViewMode, TAB_ACCENTS,
};

pub struct Database {
    conn: Connection,
}

pub fn app_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("Folio")
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("folio");
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("folio");
        }
        std::env::temp_dir().join("folio")
    }
}

impl Database {
    pub fn open_default() -> Result<Self, String> {
        let dir = app_data_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create DB dir: {e}"))?;
        let path = dir.join("folio.db");

        // One-time seamless migration from DeskFramesNative -> Folio on Windows
        #[cfg(target_os = "windows")]
        if !path.exists() {
            let base = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            let legacy_dir = base.join("DeskFramesNative");
            let legacy_db = legacy_dir.join("deskframes_native.db");
            if legacy_db.exists() {
                let _ = fs::copy(&legacy_db, &path);
                let legacy_wal = legacy_dir.join("deskframes_native.db-wal");
                if legacy_wal.exists() {
                    let _ = fs::copy(&legacy_wal, dir.join("folio.db-wal"));
                }
                let legacy_shm = legacy_dir.join("deskframes_native.db-shm");
                if legacy_shm.exists() {
                    let _ = fs::copy(&legacy_shm, dir.join("folio.db-shm"));
                }
            }
            let legacy_icons = legacy_dir.join("icon_cache.bin");
            let new_icons = dir.join("icon_cache.bin");
            if legacy_icons.exists() && !new_icons.exists() {
                let _ = fs::copy(&legacy_icons, &new_icons);
            }
        }

        let conn = Connection::open(&path).map_err(|e| format!("Failed to open SQLite: {e}"))?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS frames (
                 id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 x REAL NOT NULL,
                 y REAL NOT NULL,
                 width REAL NOT NULL,
                 height REAL NOT NULL,
                 active_tab_id TEXT NOT NULL,
                 rolled_up INTEGER NOT NULL DEFAULT 0,
                 opacity REAL NOT NULL DEFAULT 0.72,
                 z_order INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS tabs (
                 id TEXT PRIMARY KEY,
                 frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                 label TEXT NOT NULL,
                 accent_color INTEGER NOT NULL DEFAULT 5213439,
                 view_mode TEXT NOT NULL DEFAULT 'grid',
                 position INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS items (
                 id TEXT PRIMARY KEY,
                 tab_id TEXT NOT NULL REFERENCES tabs(id) ON DELETE CASCADE,
                 kind TEXT NOT NULL,
                 label TEXT NOT NULL,
                 target_path TEXT NOT NULL,
                 position INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS desktop_icon_positions (
                 path_key TEXT PRIMARY KEY,
                 x REAL NOT NULL,
                 y REAL NOT NULL
             );
             CREATE TABLE IF NOT EXISTS settings (
                 key TEXT PRIMARY KEY,
                 value_json TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("Failed to init schema: {e}"))?;

        // Idempotent column migrations for existing DBs
        let _ = conn.execute(
            "ALTER TABLE frames ADD COLUMN tint_color INTEGER NOT NULL DEFAULT 1316896",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tabs ADD COLUMN portal_path TEXT DEFAULT NULL",
            [],
        );

        let db = Self { conn };
        db.seed_if_empty()?;
        Ok(db)
    }

    fn seed_if_empty(&self) -> Result<(), String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM frames", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if count > 0 {
            return Ok(());
        }

        let _ = self.create_frame_with_tabs(
            "Files and Folders",
            460.0,
            64.0,
            440.0,
            320.0,
            &[("Files", TAB_ACCENTS[0]), ("Folders", TAB_ACCENTS[1])],
        )?;
        let _ = self.create_frame_with_tabs(
            "Workspace",
            460.0,
            404.0,
            440.0,
            320.0,
            &[("Favourites", TAB_ACCENTS[2])],
        )?;
        Ok(())
    }

    pub fn load_settings(&self) -> AppSettings {
        self.conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = 'app'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) {
        if let Ok(json) = serde_json::to_string(settings) {
            let _ = self.conn.execute(
                "INSERT INTO settings (key, value_json) VALUES ('app', ?1)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
                params![json],
            );
        }
    }

    pub fn load_frames(&self) -> Result<Vec<FenceFrame>, String> {
        let mut items_by_tab: HashMap<String, Vec<FenceItem>> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT id, tab_id, kind, label, target_path, position FROM items ORDER BY position ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(FenceItem {
                        id: r.get(0)?,
                        tab_id: r.get(1)?,
                        kind: ItemKind::from_str(&r.get::<_, String>(2)?),
                        label: r.get(3)?,
                        target_path: r.get(4)?,
                        position: r.get(5)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            for row in rows.flatten() {
                items_by_tab.entry(row.tab_id.clone()).or_default().push(row);
            }
        }

        let mut tabs_by_frame: HashMap<String, Vec<FenceTab>> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT id, frame_id, label, accent_color, view_mode, position, portal_path FROM tabs ORDER BY position ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    let id: String = r.get(0)?;
                    let frame_id: String = r.get(1)?;
                    let label: String = r.get(2)?;
                    let accent: i64 = r.get(3)?;
                    let view_mode = TabViewMode::from_str(&r.get::<_, String>(4)?);
                    let position: i32 = r.get(5)?;
                    let portal_path: Option<String> = r.get(6).ok().flatten();
                    Ok((id, frame_id, label, accent as u32, view_mode, position, portal_path))
                })
                .map_err(|e| e.to_string())?;
            for (id, frame_id, label, accent_color, view_mode, position, portal_path) in rows.flatten() {
                let items = items_by_tab.remove(&id).unwrap_or_default();
                tabs_by_frame.entry(frame_id.clone()).or_default().push(FenceTab {
                    id,
                    frame_id,
                    label,
                    accent_color,
                    view_mode,
                    position,
                    portal_path,
                    items,
                });
            }
        }

        let mut frames = Vec::new();
        let mut stmt = self
            .conn
            .prepare("SELECT id, title, x, y, width, height, active_tab_id, rolled_up, opacity, z_order, tint_color FROM frames ORDER BY z_order ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let id: String = r.get(0)?;
                Ok(FenceFrame {
                    id,
                    title: r.get(1)?,
                    x: r.get::<_, f64>(2)? as f32,
                    y: r.get::<_, f64>(3)? as f32,
                    width: r.get::<_, f64>(4)? as f32,
                    height: r.get::<_, f64>(5)? as f32,
                    active_tab_id: r.get(6)?,
                    rolled_up: r.get::<_, i64>(7)? != 0,
                    opacity: r.get::<_, f64>(8)? as f32,
                    z_order: r.get(9)?,
                    tint_color: r.get::<_, i64>(10).unwrap_or(0x141820) as u32,
                    tabs: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?;

        for mut frame in rows.flatten() {
            frame.tabs = tabs_by_frame.remove(&frame.id).unwrap_or_default();
            if !frame.tabs.iter().any(|t| t.id == frame.active_tab_id) {
                if let Some(first) = frame.tabs.first() {
                    frame.active_tab_id = first.id.clone();
                }
            }
            frames.push(frame);
        }

        Ok(frames)
    }

    pub fn create_frame_with_tabs(
        &self,
        title: &str,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        tabs: &[(&str, u32)],
    ) -> Result<(String, Vec<String>), String> {
        let frame_id = Uuid::new_v4().to_string();
        let tab_specs: Vec<(&str, u32)> = if tabs.is_empty() {
            vec![("General", TAB_ACCENTS[0])]
        } else {
            tabs.to_vec()
        };
        let tab_ids: Vec<String> = (0..tab_specs.len())
            .map(|_| Uuid::new_v4().to_string())
            .collect();
        let max_z: i32 = self
            .conn
            .query_row("SELECT COALESCE(MAX(z_order) + 1, 0) FROM frames", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);

        self.conn
            .execute(
                "INSERT INTO frames (id, title, x, y, width, height, active_tab_id, rolled_up, opacity, z_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0.72, ?8)",
                params![frame_id, title, x as f64, y as f64, width as f64, height as f64, tab_ids[0], max_z],
            )
            .map_err(|e| e.to_string())?;

        for (idx, ((label, accent), tab_id)) in tab_specs.iter().zip(tab_ids.iter()).enumerate() {
            self.conn
                .execute(
                    "INSERT INTO tabs (id, frame_id, label, accent_color, view_mode, position)
                     VALUES (?1, ?2, ?3, ?4, 'grid', ?5)",
                    params![tab_id, frame_id, label, *accent as i64, idx as i32],
                )
                .map_err(|e| e.to_string())?;
        }

        Ok((frame_id, tab_ids))
    }

    pub fn create_frame(
        &self,
        title: &str,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    ) -> Result<String, String> {
        let (frame_id, _) = self.create_frame_with_tabs(
            title,
            x,
            y,
            width,
            height,
            &[("General", TAB_ACCENTS[0])],
        )?;
        Ok(frame_id)
    }

    pub fn update_frame(&self, frame: &FenceFrame) {
        let _ = self.conn.execute(
            "UPDATE frames SET title = ?1, x = ?2, y = ?3, width = ?4, height = ?5,
             active_tab_id = ?6, rolled_up = ?7, opacity = ?8, z_order = ?9, tint_color = ?10 WHERE id = ?11",
            params![
                frame.title,
                frame.x as f64,
                frame.y as f64,
                frame.width as f64,
                frame.height as f64,
                frame.active_tab_id,
                if frame.rolled_up { 1 } else { 0 },
                frame.opacity as f64,
                frame.z_order,
                frame.tint_color as i64,
                frame.id,
            ],
        );
    }

    pub fn delete_frame(&self, frame_id: &str) {
        let _ = self
            .conn
            .execute("DELETE FROM frames WHERE id = ?1", params![frame_id]);
    }

    pub fn create_tab(&self, frame_id: &str, label: &str, accent_color: u32) -> Result<String, String> {
        let tab_id = Uuid::new_v4().to_string();
        let pos: i32 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM tabs WHERE frame_id = ?1",
                params![frame_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        self.conn
            .execute(
                "INSERT INTO tabs (id, frame_id, label, accent_color, view_mode, position)
                 VALUES (?1, ?2, ?3, ?4, 'grid', ?5)",
                params![tab_id, frame_id, label, accent_color as i64, pos],
            )
            .map_err(|e| e.to_string())?;
        Ok(tab_id)
    }

    pub fn create_portal_frame(
        &self,
        title: &str,
        portal_path: &str,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    ) -> Result<String, String> {
        let frame_id = Uuid::new_v4().to_string();
        let tab_id = Uuid::new_v4().to_string();
        let max_z: i32 = self
            .conn
            .query_row("SELECT COALESCE(MAX(z_order) + 1, 0) FROM frames", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);

        self.conn
            .execute(
                "INSERT INTO frames (id, title, x, y, width, height, active_tab_id, rolled_up, opacity, z_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0.72, ?8)",
                params![frame_id, title, x as f64, y as f64, width as f64, height as f64, tab_id, max_z],
            )
            .map_err(|e| e.to_string())?;

        self.conn
            .execute(
                "INSERT INTO tabs (id, frame_id, label, accent_color, view_mode, position, portal_path)
                 VALUES (?1, ?2, ?3, ?4, 'grid', 0, ?5)",
                params![tab_id, frame_id, title, TAB_ACCENTS[1] as i64, portal_path],
            )
            .map_err(|e| e.to_string())?;

        Ok(frame_id)
    }

    pub fn create_portal_tab(
        &self,
        frame_id: &str,
        label: &str,
        portal_path: &str,
        accent_color: u32,
    ) -> Result<String, String> {
        let tab_id = Uuid::new_v4().to_string();
        let pos: i32 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM tabs WHERE frame_id = ?1",
                params![frame_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        self.conn
            .execute(
                "INSERT INTO tabs (id, frame_id, label, accent_color, view_mode, position, portal_path)
                 VALUES (?1, ?2, ?3, ?4, 'grid', ?5, ?6)",
                params![tab_id, frame_id, label, accent_color as i64, pos, portal_path],
            )
            .map_err(|e| e.to_string())?;
        Ok(tab_id)
    }

    pub fn update_tab(&self, tab: &FenceTab) {
        let _ = self.conn.execute(
            "UPDATE tabs SET label = ?1, accent_color = ?2, view_mode = ?3, position = ?4, portal_path = ?5 WHERE id = ?6",
            params![
                tab.label,
                tab.accent_color as i64,
                tab.view_mode.as_str(),
                tab.position,
                tab.portal_path,
                tab.id,
            ],
        );
    }

    pub fn delete_tab(&self, tab_id: &str) {
        let _ = self
            .conn
            .execute("DELETE FROM tabs WHERE id = ?1", params![tab_id]);
    }

    pub fn move_tab_to_frame(&self, tab_id: &str, target_frame_id: &str) {
        let pos: i32 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM tabs WHERE frame_id = ?1",
                params![target_frame_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let _ = self.conn.execute(
            "UPDATE tabs SET frame_id = ?1, position = ?2 WHERE id = ?3",
            params![target_frame_id, pos, tab_id],
        );
        let _ = self.conn.execute(
            "UPDATE frames SET active_tab_id = ?1 WHERE id = ?2",
            params![tab_id, target_frame_id],
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn detach_tab_to_new_frame(
        &self,
        tab_id: &str,
        title: &str,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        tint_color: u32,
        opacity: f32,
    ) -> Result<String, String> {
        let frame_id = Uuid::new_v4().to_string();
        let max_z: i32 = self
            .conn
            .query_row("SELECT COALESCE(MAX(z_order) + 1, 0) FROM frames", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);

        self.conn
            .execute(
                "INSERT INTO frames (id, title, x, y, width, height, active_tab_id, rolled_up, opacity, z_order, tint_color)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10)",
                params![
                    frame_id,
                    title,
                    x as f64,
                    y as f64,
                    width as f64,
                    height as f64,
                    tab_id,
                    opacity as f64,
                    max_z,
                    tint_color as i64
                ],
            )
            .map_err(|e| e.to_string())?;

        self.conn
            .execute(
                "UPDATE tabs SET frame_id = ?1, position = 0 WHERE id = ?2",
                params![frame_id, tab_id],
            )
            .map_err(|e| e.to_string())?;

        Ok(frame_id)
    }

    pub fn reorder_tabs(&self, ordered_tab_ids: &[String]) {
        for (idx, tid) in ordered_tab_ids.iter().enumerate() {
            let _ = self.conn.execute(
                "UPDATE tabs SET position = ?1 WHERE id = ?2",
                params![idx as i32, tid],
            );
        }
    }

    #[allow(dead_code)]
    pub fn reorder_items(&self, ordered_item_ids: &[String]) {
        for (idx, iid) in ordered_item_ids.iter().enumerate() {
            let _ = self.conn.execute(
                "UPDATE items SET position = ?1 WHERE id = ?2",
                params![idx as i32, iid],
            );
        }
    }

    pub fn add_items_to_tab(&self, tab_id: &str, entries: &[(ItemKind, String, String)]) {
        let mut pos: i32 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM items WHERE tab_id = ?1",
                params![tab_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        for (kind, label, target_path) in entries {
            let id = Uuid::new_v4().to_string();
            let _ = self.conn.execute(
                "INSERT INTO items (id, tab_id, kind, label, target_path, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, tab_id, kind.as_str(), label, target_path, pos],
            );
            pos += 1;
        }
    }

    pub fn magic_sort_icons(&self, icons: &[DesktopIcon]) -> usize {
        let mut file_entries = Vec::new();
        let mut folder_entries = Vec::new();
        let mut shortcut_entries = Vec::new();

        for icon in icons {
            if icon.is_system || icon.kind == ItemKind::System {
                continue;
            }
            let entry = (icon.kind, icon.label.clone(), icon.target_path.clone());
            match icon.kind {
                ItemKind::File => file_entries.push(entry),
                ItemKind::Folder => folder_entries.push(entry),
                ItemKind::Shortcut => shortcut_entries.push(entry),
                ItemKind::System => {}
            }
        }

        let total = file_entries.len() + folder_entries.len() + shortcut_entries.len();
        if total == 0 {
            return 0;
        }

        let frames = self.load_frames().unwrap_or_default();

        let (files_tab_id, folders_tab_id) = if let Some(ff) = frames
            .iter()
            .find(|f| f.title.trim().eq_ignore_ascii_case("files and folders"))
        {
            let files_id = ff
                .tabs
                .iter()
                .find(|t| {
                    t.portal_path.is_none()
                        && matches!(t.label.trim().to_ascii_lowercase().as_str(), "files" | "file")
                })
                .map(|t| t.id.clone())
                .or_else(|| self.create_tab(&ff.id, "Files", TAB_ACCENTS[0]).ok());

            let folders_id = ff
                .tabs
                .iter()
                .find(|t| {
                    t.portal_path.is_none()
                        && matches!(
                            t.label.trim().to_ascii_lowercase().as_str(),
                            "folders" | "folder"
                        )
                })
                .map(|t| t.id.clone())
                .or_else(|| self.create_tab(&ff.id, "Folders", TAB_ACCENTS[1]).ok());

            (files_id, folders_id)
        } else if let Ok((_, tab_ids)) = self.create_frame_with_tabs(
            "Files and Folders",
            460.0,
            64.0,
            440.0,
            320.0,
            &[("Files", TAB_ACCENTS[0]), ("Folders", TAB_ACCENTS[1])],
        ) {
            (tab_ids.first().cloned(), tab_ids.get(1).cloned())
        } else {
            (None, None)
        };

        let fav_tab_id = if let Some(ws) = frames.iter().find(|f| {
            matches!(
                f.title.trim().to_ascii_lowercase().as_str(),
                "workspace" | "workplace"
            )
        }) {
            ws.tabs
                .iter()
                .find(|t| {
                    t.portal_path.is_none()
                        && matches!(
                            t.label.trim().to_ascii_lowercase().as_str(),
                            "favourites" | "favourite" | "favorites" | "favorite"
                        )
                })
                .map(|t| t.id.clone())
                .or_else(|| self.create_tab(&ws.id, "Favourites", TAB_ACCENTS[2]).ok())
        } else if let Ok((_, tab_ids)) = self.create_frame_with_tabs(
            "Workspace",
            460.0,
            404.0,
            440.0,
            320.0,
            &[("Favourites", TAB_ACCENTS[2])],
        ) {
            tab_ids.into_iter().next()
        } else {
            None
        };

        if !file_entries.is_empty() {
            if let Some(tid) = &files_tab_id {
                self.add_items_to_tab(tid, &file_entries);
            }
        }
        if !folder_entries.is_empty() {
            if let Some(tid) = &folders_tab_id {
                self.add_items_to_tab(tid, &folder_entries);
            }
        }
        if !shortcut_entries.is_empty() {
            if let Some(tid) = &fav_tab_id {
                self.add_items_to_tab(tid, &shortcut_entries);
            }
        }

        total
    }

    pub fn move_item_to_tab(&self, item_id: &str, target_tab_id: &str) {
        let pos: i32 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM items WHERE tab_id = ?1",
                params![target_tab_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let _ = self.conn.execute(
            "UPDATE items SET tab_id = ?1, position = ?2 WHERE id = ?3",
            params![target_tab_id, pos, item_id],
        );
    }

    pub fn delete_item(&self, item_id: &str) {
        let _ = self
            .conn
            .execute("DELETE FROM items WHERE id = ?1", params![item_id]);
    }

    pub fn delete_items_by_path(&self, target_path: &str) {
        let _ = self.conn.execute(
            "DELETE FROM items WHERE LOWER(target_path) = LOWER(?1)",
            params![target_path],
        );
    }

    pub fn list_desktop_positions(&self) -> HashMap<String, (f32, f32)> {
        let mut map = HashMap::new();
        if let Ok(mut stmt) = self
            .conn
            .prepare("SELECT path_key, x, y FROM desktop_icon_positions")
        {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)? as f32,
                    r.get::<_, f64>(2)? as f32,
                ))
            }) {
                for (k, x, y) in rows.flatten() {
                    map.insert(k, (x, y));
                }
            }
        }
        map
    }

    pub fn save_desktop_positions(&self, moves: &[(String, f32, f32)]) {
        for (key, x, y) in moves {
            let _ = self.conn.execute(
                "INSERT INTO desktop_icon_positions (path_key, x, y) VALUES (?1, ?2, ?3)
                 ON CONFLICT(path_key) DO UPDATE SET x = excluded.x, y = excluded.y",
                params![key, *x as f64, *y as f64],
            );
        }
    }

    pub fn delete_desktop_position(&self, key: &str) {
        let _ = self.conn.execute(
            "DELETE FROM desktop_icon_positions WHERE path_key = ?1",
            params![key],
        );
    }
}
