use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Folder,
    File,
    Shortcut,
    System,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::File => "file",
            Self::Shortcut => "shortcut",
            Self::System => "system",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "folder" => Self::Folder,
            "shortcut" => Self::Shortcut,
            "system" => Self::System,
            _ => Self::File,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabViewMode {
    Grid,
    Details,
}

impl TabViewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Details => "details",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "details" => Self::Details,
            _ => Self::Grid,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FenceItem {
    pub id: String,
    pub tab_id: String,
    pub kind: ItemKind,
    pub label: String,
    pub target_path: String,
    pub position: i32,
}

#[derive(Debug, Clone)]
pub struct FenceTab {
    pub id: String,
    pub frame_id: String,
    pub label: String,
    pub accent_color: u32, // 0xRRGGBB
    pub view_mode: TabViewMode,
    pub position: i32,
    pub portal_path: Option<String>,
    pub items: Vec<FenceItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailSortKey {
    Position,
    Name,
    Modified,
    Type,
    Size,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailSort {
    pub key: DetailSortKey,
    pub asc: bool,
}

impl Default for DetailSort {
    fn default() -> Self {
        Self {
            key: DetailSortKey::Position,
            asc: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FenceFrame {
    pub id: String,
    pub title: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub active_tab_id: String,
    pub rolled_up: bool,
    pub tint_color: u32, // 0xRRGGBB
    pub opacity: f32,
    pub z_order: i32,
    pub tabs: Vec<FenceTab>,
}

#[derive(Debug, Clone)]
pub struct DesktopIcon {
    pub id: String, // normalized lowercase path key
    pub kind: ItemKind,
    pub label: String,
    pub target_path: String,
    pub x: f32,
    pub y: f32,
    pub is_system: bool,
    pub is_recycle_bin: bool,
}

#[derive(Debug, Clone)]
pub struct FileMeta {
    pub modified_str: String,
    pub modified_ts: i64,
    pub type_label: String,
    pub size_str: String,
    pub size_bytes: Option<u64>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub locked: bool,
    pub hidden: bool,
    pub auto_arrange: bool,
    #[serde(default = "default_true")]
    pub show_system_icons: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            locked: false,
            hidden: false,
            auto_arrange: false,
            show_system_icons: true,
        }
    }
}

pub const TAB_ACCENTS: &[u32] = &[
    0x4F8CFF, // Blue
    0x34D399, // Emerald
    0xF59E0B, // Amber
    0xEC4899, // Pink
    0xA78BFA, // Violet
    0x38BDF8, // Sky
    0xF87171, // Coral
    0x2DD4BF, // Teal
];

pub const TAB_ACCENT_PRESETS: &[(&str, u32)] = &[
    ("Blue", 0x4F8CFF),
    ("Emerald", 0x34D399),
    ("Amber", 0xF59E0B),
    ("Pink", 0xEC4899),
    ("Violet", 0xA78BFA),
    ("Sky", 0x38BDF8),
    ("Coral", 0xF87171),
    ("Teal", 0x2DD4BF),
];

pub const FRAME_TINT_PRESETS: &[(&str, u32)] = &[
    ("Midnight Slate", 0x141820),
    ("Deep Navy", 0x0F1C36),
    ("Charcoal", 0x18181B),
    ("Forest Pine", 0x0F241D),
    ("Plum Dusk", 0x22152E),
    ("Ocean Teal", 0x0E2429),
    ("Warm Espresso", 0x241B15),
    ("Deep Crimson", 0x2A1419),
];
