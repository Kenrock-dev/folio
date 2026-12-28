use std::ffi::{c_char, c_int, c_void, CString};

use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;

use crate::model::AppSettings;

pub const CMD_TRAY_NEW_FRAME: u32 = 1001;
pub const CMD_TRAY_LOCK: u32 = 1002;
pub const CMD_TRAY_HIDE: u32 = 1003;
pub const CMD_TRAY_AUTO_ARRANGE: u32 = 1004;
pub const CMD_TRAY_TOGGLE_NATIVE_ICONS: u32 = 1005;
pub const CMD_TRAY_QUIT: u32 = 1006;
pub const CMD_TRAY_STARTUP: u32 = 1007;
pub const CMD_TRAY_SHOW_SYSTEM_ICONS: u32 = 1008;
pub const CMD_TRAY_MAGIC_SORT: u32 = 1009;

type AppIndicatorNewFn =
    unsafe extern "C" fn(*const c_char, *const c_char, c_int) -> *mut c_void;
type AppIndicatorSetStatusFn = unsafe extern "C" fn(*mut c_void, c_int);
type AppIndicatorSetTitleFn = unsafe extern "C" fn(*mut c_void, *const c_char);
type AppIndicatorSetMenuFn = unsafe extern "C" fn(*mut c_void, *mut c_void);

const APP_INDICATOR_CATEGORY_APPLICATION_STATUS: c_int = 0;
const APP_INDICATOR_STATUS_ACTIVE: c_int = 1;

struct AppIndicatorHandle {
    _lib: *mut c_void,
    indicator: *mut c_void,
    set_menu: AppIndicatorSetMenuFn,
    _menu: Option<gtk::Menu>,
}

pub struct TrayIcon {
    app_indicator: Option<AppIndicatorHandle>,
}

impl TrayIcon {
    pub fn new<F>(settings: &AppSettings, on_cmd: F) -> Self
    where
        F: Fn(u32) + Clone + 'static,
    {
        if let Some(mut handle) = try_create_app_indicator() {
            let menu = build_tray_menu(settings, on_cmd);
            menu.show_all();
            let menu_ptr: *mut gtk::ffi::GtkMenu = menu.to_glib_none().0;
            unsafe {
                (handle.set_menu)(handle.indicator, menu_ptr as *mut c_void);
            }
            handle._menu = Some(menu);
            return Self {
                app_indicator: Some(handle),
            };
        }

        Self {
            app_indicator: None,
        }
    }

    pub fn refresh_menu<F>(&mut self, settings: &AppSettings, on_cmd: F)
    where
        F: Fn(u32) + Clone + 'static,
    {
        if let Some(ref mut handle) = self.app_indicator {
            let menu = build_tray_menu(settings, on_cmd);
            menu.show_all();
            let menu_ptr: *mut gtk::ffi::GtkMenu = menu.to_glib_none().0;
            unsafe {
                (handle.set_menu)(handle.indicator, menu_ptr as *mut c_void);
            }
            handle._menu = Some(menu);
        }
    }
}

fn try_create_app_indicator() -> Option<AppIndicatorHandle> {
    let candidates = [
        "libayatana-appindicator3.so.1",
        "libappindicator3.so.1",
        "libayatana-appindicator3.so",
        "libappindicator3.so",
    ];
    unsafe {
        let mut lib: *mut c_void = std::ptr::null_mut();
        for name in candidates {
            let c_name = CString::new(name).ok()?;
            lib = libc::dlopen(c_name.as_ptr(), libc::RTLD_LAZY);
            if !lib.is_null() {
                break;
            }
        }
        if lib.is_null() {
            return None;
        }

        let sym_new = libc::dlsym(lib, c"app_indicator_new".as_ptr());
        let sym_status = libc::dlsym(lib, c"app_indicator_set_status".as_ptr());
        let sym_title = libc::dlsym(lib, c"app_indicator_set_title".as_ptr());
        let sym_menu = libc::dlsym(lib, c"app_indicator_set_menu".as_ptr());
        if sym_new.is_null() || sym_status.is_null() || sym_menu.is_null() {
            libc::dlclose(lib);
            return None;
        }

        let new_fn: AppIndicatorNewFn = std::mem::transmute(sym_new);
        let set_status_fn: AppIndicatorSetStatusFn = std::mem::transmute(sym_status);
        let set_menu_fn: AppIndicatorSetMenuFn = std::mem::transmute(sym_menu);

        let indicator = new_fn(
            c"folio-desktop-organizer".as_ptr(),
            c"folder".as_ptr(),
            APP_INDICATOR_CATEGORY_APPLICATION_STATUS,
        );
        if indicator.is_null() {
            libc::dlclose(lib);
            return None;
        }

        if !sym_title.is_null() {
            let set_title_fn: AppIndicatorSetTitleFn = std::mem::transmute(sym_title);
            set_title_fn(indicator, c"Folio".as_ptr());
        }
        set_status_fn(indicator, APP_INDICATOR_STATUS_ACTIVE);

        Some(AppIndicatorHandle {
            _lib: lib,
            indicator,
            set_menu: set_menu_fn,
            _menu: None,
        })
    }
}

fn build_tray_menu<F>(settings: &AppSettings, on_cmd: F) -> gtk::Menu
where
    F: Fn(u32) + Clone + 'static,
{
    let menu = gtk::Menu::new();

    let add_item = |label: &str, cmd: u32| {
        let item = gtk::MenuItem::with_label(label);
        let cb = on_cmd.clone();
        item.connect_activate(move |_| cb(cmd));
        menu.append(&item);
    };

    let add_check = |label: &str, active: bool, cmd: u32| {
        let item = gtk::CheckMenuItem::with_label(label);
        item.set_active(active);
        let cb = on_cmd.clone();
        item.connect_toggled(move |_| cb(cmd));
        menu.append(&item);
    };

    add_item("New Frame", CMD_TRAY_NEW_FRAME);
    add_item("Magic Sort Desktop Icons", CMD_TRAY_MAGIC_SORT);
    add_check("Lock Layout", settings.locked, CMD_TRAY_LOCK);
    add_check("Hide All Frames & Icons", settings.hidden, CMD_TRAY_HIDE);
    add_check(
        "Auto Arrange Desktop Icons",
        settings.auto_arrange,
        CMD_TRAY_AUTO_ARRANGE,
    );
    add_check(
        "Show Computer & Trash Icons",
        settings.show_system_icons,
        CMD_TRAY_SHOW_SYSTEM_ICONS,
    );

    menu.append(&gtk::SeparatorMenuItem::new());

    let startup_on = crate::linux::shell::is_run_on_startup_enabled();
    add_check("Start on Login", startup_on, CMD_TRAY_STARTUP);
    add_item("Toggle Native Desktop Icons", CMD_TRAY_TOGGLE_NATIVE_ICONS);

    menu.append(&gtk::SeparatorMenuItem::new());
    add_item("Quit Folio", CMD_TRAY_QUIT);

    menu
}
