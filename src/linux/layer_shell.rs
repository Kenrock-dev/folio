use std::ffi::{c_char, c_int, c_void};
use std::sync::OnceLock;

use gtk::glib::translate::ToGlibPtr;

type IsSupportedFn = unsafe extern "C" fn() -> c_int;
type InitForWindowFn = unsafe extern "C" fn(*mut c_void);
type SetLayerFn = unsafe extern "C" fn(*mut c_void, c_int);
type SetAnchorFn = unsafe extern "C" fn(*mut c_void, c_int, c_int);
type SetExclusiveZoneFn = unsafe extern "C" fn(*mut c_void, c_int);
type SetKeyboardModeFn = unsafe extern "C" fn(*mut c_void, c_int);
type SetNamespaceFn = unsafe extern "C" fn(*mut c_void, *const c_char);

const LAYER_BOTTOM: c_int = 1;
const EDGE_LEFT: c_int = 0;
const EDGE_RIGHT: c_int = 1;
const EDGE_TOP: c_int = 2;
const EDGE_BOTTOM: c_int = 3;
const KEYBOARD_MODE_ON_DEMAND: c_int = 2;

struct LayerShellApi {
    is_supported: IsSupportedFn,
    init_for_window: InitForWindowFn,
    set_layer: SetLayerFn,
    set_anchor: SetAnchorFn,
    set_exclusive_zone: SetExclusiveZoneFn,
    set_keyboard_mode: Option<SetKeyboardModeFn>,
    set_namespace: Option<SetNamespaceFn>,
}

// Safety: function pointers from dlopen'd shared library are immutable and thread-safe
unsafe impl Send for LayerShellApi {}
unsafe impl Sync for LayerShellApi {}

static API: OnceLock<Option<LayerShellApi>> = OnceLock::new();

fn api() -> Option<&'static LayerShellApi> {
    API.get_or_init(|| unsafe {
        let lib = libc::dlopen(c"libgtk-layer-shell.so.0".as_ptr(), libc::RTLD_LAZY);
        let lib = if lib.is_null() {
            libc::dlopen(c"libgtk-layer-shell.so".as_ptr(), libc::RTLD_LAZY)
        } else {
            lib
        };
        if lib.is_null() {
            return None;
        }

        let sym_sup = libc::dlsym(lib, c"gtk_layer_is_supported".as_ptr());
        let sym_init = libc::dlsym(lib, c"gtk_layer_init_for_window".as_ptr());
        let sym_layer = libc::dlsym(lib, c"gtk_layer_set_layer".as_ptr());
        let sym_anchor = libc::dlsym(lib, c"gtk_layer_set_anchor".as_ptr());
        let sym_zone = libc::dlsym(lib, c"gtk_layer_set_exclusive_zone".as_ptr());
        if sym_sup.is_null()
            || sym_init.is_null()
            || sym_layer.is_null()
            || sym_anchor.is_null()
            || sym_zone.is_null()
        {
            libc::dlclose(lib);
            return None;
        }

        let sym_kb = libc::dlsym(lib, c"gtk_layer_set_keyboard_mode".as_ptr());
        let sym_ns = libc::dlsym(lib, c"gtk_layer_set_namespace".as_ptr());

        Some(LayerShellApi {
            is_supported: std::mem::transmute(sym_sup),
            init_for_window: std::mem::transmute(sym_init),
            set_layer: std::mem::transmute(sym_layer),
            set_anchor: std::mem::transmute(sym_anchor),
            set_exclusive_zone: std::mem::transmute(sym_zone),
            set_keyboard_mode: if sym_kb.is_null() {
                None
            } else {
                Some(std::mem::transmute(sym_kb))
            },
            set_namespace: if sym_ns.is_null() {
                None
            } else {
                Some(std::mem::transmute(sym_ns))
            },
        })
    })
    .as_ref()
}

pub fn is_supported() -> bool {
    let Some(a) = api() else {
        return false;
    };
    unsafe { (a.is_supported)() != 0 }
}

pub fn attach_bottom_layer(window: &gtk::Window) -> bool {
    let Some(a) = api() else {
        return false;
    };
    unsafe {
        if (a.is_supported)() == 0 {
            return false;
        }
        let win_ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
        let ptr = win_ptr as *mut c_void;
        (a.init_for_window)(ptr);
        (a.set_layer)(ptr, LAYER_BOTTOM);
        if let Some(set_ns) = a.set_namespace {
            set_ns(ptr, c"folio".as_ptr());
        }
        (a.set_anchor)(ptr, EDGE_LEFT, 1);
        (a.set_anchor)(ptr, EDGE_RIGHT, 1);
        (a.set_anchor)(ptr, EDGE_TOP, 1);
        (a.set_anchor)(ptr, EDGE_BOTTOM, 1);
        (a.set_exclusive_zone)(ptr, 0);
        if let Some(set_kb) = a.set_keyboard_mode {
            set_kb(ptr, KEYBOARD_MODE_ON_DEMAND);
        }
        true
    }
}
