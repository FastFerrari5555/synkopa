//! `wave-plugin-windows` -- native top-level windows for plugin editors.
//!
//! A plugin editor (VST3, LV2) paints with its own toolkit into a native window handle
//! (`HWND` on Windows, an X11 window on Linux, an `NSView` on macOS). That cannot be composited into the Tauri
//! webview, so every editor gets its **own floating native window**: Synkopa's header on top
//! (the name, a gear that opens Synkopa's own settings for the plugin, a close button -- FL
//! Studio's wrapper; [`header`]) and the plugin's interface embedded below it. The header
//! is the title bar: the OS frame is off.
//!
//! # Who pumps the windows
//!
//! **Windows.** A Win32 message queue belongs to a *thread*, not to a library. Tauri's
//! event loop (tao) runs `GetMessageW(hwnd = NULL)` + `DispatchMessageW` on the main
//! thread, which dispatches to **every** window created on that thread. So the windows
//! made here, and the child window the plugin creates inside them, are pumped by Tauri's
//! own loop with no integration at all -- *provided they are created on that thread*.
//!
//! **Linux.** X11 has no per-thread queue: Synkopa opens its own connection to the X server
//! (pure Rust, `x11rb`; the plugin opens another) and reads it from the UI thread's event
//! loop, which the application installs ([`event_loop::install`]; in Synkopa, GTK's glib
//! loop). The same loop runs the timers and file descriptors plugins register.
//!
//! **macOS.** As on Windows, nothing extra: tao runs `NSApplication`'s loop on the main thread
//! and it delivers every window's events. AppKit windows exist only on that thread, so the
//! service must be created there; each window's tick is an `NSTimer` in the common run-loop
//! modes (it keeps firing during drags, resizes and open menus).
//!
//! Every call that touches a window checks the calling thread and returns
//! [`WindowError::WrongThread`] otherwise. Each window has a *tick* at
//! [`PUMP_INTERVAL_MS`] ([`Window::set_tick_handler`]): resize requests from the plugin,
//! user drags, DPI changes and the close button are serviced there, on the UI thread,
//! never from inside a nested event dispatch.
//!
//! # How the app uses it
//!
//! ```text
//! main thread (Tauri setup)        wave_plugin_windows::event_loop::install(glib_loop);  // Linux
//!                                  let windows = wave_plugin_windows::Service::new();
//!                                  windows.set_settings_handler(...);  // the header's gear
//!                                  app.manage(windows);            // Service is Send + Sync
//! any thread (a Tauri command)     app.run_on_main_thread(move || {
//!                                      let windows = app.state::<Service>();
//!                                      handle.open_editor(&windows, &label)   // wave-vst3, wave-lv2
//!                                  });
//! main thread (RunEvent::Exit)     windows.close_all();   // before audio stops and plugins drop
//! ```
//!
//! [`Service::close_all`] first *asks* every window's owner to close (so an editor is
//! detached from its window before the window dies) and destroys whatever is left.
//!
//! # Platforms
//!
//! Windows, macOS (AppKit) and Linux (X11, or XWayland under Wayland) have backends. Elsewhere
//! the crate compiles and every window call returns [`WindowError::Unsupported`].
//!
//! # What this crate deliberately does not do
//! - It knows nothing about VST3 or LV2. It hands out a native handle and reports resize,
//!   close and DPI changes; the hosts do the negotiation.
//! - It does not touch process-wide DPI awareness (Tauri sets per-monitor-v2 on Windows).

pub mod event_loop;
pub mod header;
pub mod keys;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod unsupported;
#[cfg(windows)]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

mod service;

pub use keys::{keys_to_plugin, set_keys_to_plugin, set_scale_layout, set_typing_keyboard, KeyEvent, Mods};

pub use header::{Ctl, InsertView, KnobView, Strip};
pub use service::{
    Button, ChanEvent, ChanHandler, Flip, Label, Phase, Service, Window, WindowError, WindowEvent, WindowId, WindowOptions, WindowSize,
    MAX_WINDOW_SIZE, MIN_WINDOW_SIZE, PUMP_INTERVAL_MS,
};

/// Whether this build has a native window backend. `false` means every
/// [`Service::open_window`] returns [`WindowError::Unsupported`].
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "linux", target_os = "macos"));

/// Whether plugin windows can be opened in this session; the error says why not (no
/// backend; on Linux no X11 display -- a Wayland session without XWayland).
pub fn available() -> Result<(), WindowError> {
    #[cfg(windows)]
    return Ok(());
    #[cfg(target_os = "linux")]
    return x11::available();
    #[cfg(target_os = "macos")]
    return macos::available();
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    return Err(WindowError::Unsupported);
}

/// Drive AppKit where no Tauri loop does: integration tests and the editor probe, which run
/// without an app around them. macOS only; the app itself never calls these.
#[cfg(target_os = "macos")]
pub mod probe {
    use std::path::Path;
    use std::time::Duration;

    /// A synthesised mouse event ([`mouse`]).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Mouse {
        Down,
        Drag,
        Up,
        Move,
    }

    /// Make this process a foreground app with an `NSApplication`, as tao does. Main thread.
    pub fn prepare() -> Result<(), crate::WindowError> {
        crate::macos::probe::prepare()
    }

    /// Run the main thread's event loop for `duration`: events, timers, drawing.
    pub fn pump(duration: Duration) {
        crate::macos::probe::pump(duration);
    }

    /// The window server's number of the plugin window tagged `tag`.
    pub fn window_number(tag: u64) -> Option<isize> {
        crate::macos::probe::window_number(tag)
    }

    /// Whether the window tagged `tag` is on screen.
    pub fn is_visible(tag: u64) -> bool {
        crate::macos::probe::is_visible(tag)
    }

    /// Whether the window tagged `tag` hides while another app is active (not pinned).
    pub fn hides_with_app(tag: u64) -> Option<bool> {
        crate::macos::probe::hides_with_app(tag)
    }

    /// Send the window tagged `tag` a left-button mouse event at (`x`, `y`): content points
    /// from its top-left corner (the header is on top, [`header_height`] tall). Delivered
    /// through the window's `sendEvent:` exactly as AppKit delivers a real one.
    pub fn mouse(tag: u64, kind: Mouse, x: f64, y: f64) -> bool {
        crate::macos::probe::mouse(tag, kind, x, y)
    }

    /// Send the window tagged `tag` a key press (`down`) or release: `key_code` is the macOS
    /// virtual key code (`kVK_*`), `chars` what it types.
    pub fn key(tag: u64, key_code: u16, chars: &str, down: bool) -> bool {
        crate::macos::probe::key(tag, key_code, chars, down)
    }

    /// The header's height in points.
    pub fn header_height() -> f64 {
        crate::macos::probe::header_height()
    }

    /// Pixels per point of the window tagged `tag` (2 on Retina screens).
    pub fn backing_scale(tag: u64) -> Option<f64> {
        crate::macos::probe::backing_scale(tag)
    }

    /// The plugin's view tree in the window tagged `tag`, one view per line (class, frame).
    pub fn views(tag: u64) -> String {
        crate::macos::probe::views(tag)
    }

    /// Capture the window tagged `tag` (without its shadow) to a PNG at `path`.
    pub fn screenshot(tag: u64, path: &Path) -> Result<(), String> {
        let number = window_number(tag).ok_or("no such window")?;
        let status = std::process::Command::new("screencapture")
            .args(["-x", "-o", &format!("-l{number}")])
            .arg(path)
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() && path.is_file() {
            Ok(())
        } else {
            Err(format!("screencapture failed ({status})"))
        }
    }
}
