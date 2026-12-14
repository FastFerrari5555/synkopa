//! Backend for platforms with no plugin-window implementation (not Windows, Linux or macOS).
//! Everything above this file compiles and is tested anywhere; only these calls are missing.

use std::rc::Rc;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use crate::service::{WindowError, WindowEvent, WindowId, WindowOptions, WindowSize};

pub(crate) fn create_window(
    _options: &WindowOptions,
    _size: WindowSize,
    _events: Sender<WindowEvent>,
    _ticks: Arc<AtomicU64>,
    _owner: isize,
) -> Result<isize, WindowError> {
    Err(WindowError::Unsupported)
}

pub(crate) fn destroy_window(_hwnd: isize) {}

pub(crate) fn embed_handle(_hwnd: isize) -> isize {
    0
}

pub(crate) fn show_window(_hwnd: isize) {}

pub(crate) fn hide_window(_hwnd: isize) {}

pub(crate) fn move_window(_hwnd: isize, _x: i32, _y: i32) {}

pub(crate) fn outer_rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    None
}

pub(crate) fn tag_of(_hwnd: isize) -> Option<u64> {
    None
}

pub(crate) fn refresh_header(_hwnd: isize, _f: &dyn Fn(&crate::service::WindowState)) {}

pub(crate) fn set_always_on_top(_hwnd: isize, _pinned: bool) {}

pub(crate) fn request_close(_hwnd: isize) {}

pub(crate) fn set_tick_handler(_hwnd: isize, _handler: Option<Rc<dyn Fn()>>) {}

pub(crate) fn dpi(_hwnd: isize) -> u32 {
    96
}

/// "Cannot tell" rather than "no".
pub(crate) fn has_child_window(_hwnd: isize) -> Result<bool, WindowError> {
    Err(WindowError::Unsupported)
}

pub(crate) fn embedded_size(_hwnd: isize) -> Result<Option<WindowSize>, WindowError> {
    Err(WindowError::Unsupported)
}

pub(crate) fn client_size(_id: WindowId, _hwnd: isize) -> Result<WindowSize, WindowError> {
    Err(WindowError::Unsupported)
}

pub(crate) fn set_client_size(_id: WindowId, _hwnd: isize, _size: WindowSize) -> Result<(), WindowError> {
    Err(WindowError::Unsupported)
}

/// A floating window cannot dock the app's settings panel: the header's view tab
/// stays decorative and the app flips its own window instead.
pub(crate) fn set_flipped(_handle: isize, _on: bool, _host: u32) -> Option<crate::service::Flip> {
    None
}

/// Docking needs a window to reparent into: nothing to dock without a backend.
pub(crate) fn set_docked(_handle: isize, _docked: bool) -> Option<bool> {
    None
}
