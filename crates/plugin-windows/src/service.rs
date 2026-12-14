//! [`Service`] and [`Window`] -- the portable half of the window manager.
//!
//! Identity, sizing rules, the event channel, thread-affinity enforcement and
//! the bookkeeping of which windows are open. The calls that make a window
//! exist live in the platform backend behind a handful of free functions, so
//! this file can be read (and mostly tested) without a display.

use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::thread::ThreadId;

use parking_lot::Mutex;

#[cfg(windows)]
use crate::win32 as backend;

#[cfg(target_os = "linux")]
use crate::x11 as backend;

#[cfg(target_os = "macos")]
use crate::macos as backend;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use crate::unsupported as backend;

use crate::header::{Ctl, Header, Part, Strip};

/// Smallest client area a plugin window may be given. A 1x1 window is a way to
/// lose the close button, not a window.
pub const MIN_WINDOW_SIZE: WindowSize = WindowSize { width: 120, height: 80 };

/// Largest client area. Bigger than any real editor, small enough that a
/// plugin returning garbage cannot ask the compositor for a gigabyte surface.
pub const MAX_WINDOW_SIZE: WindowSize = WindowSize { width: 8192, height: 8192 };

/// Period of the wake-up timer each plugin window carries, in milliseconds.
///
/// It makes the UI thread's `GetMessage` return while the user is idle, and it
/// is when the window's tick handler runs. ~60 Hz.
pub const PUMP_INTERVAL_MS: u32 = 16;

/// Size of a window's **client area**, in physical pixels (VST3's `HWND`
/// editors work in device pixels and are told the scale separately).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

impl WindowSize {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// This size pulled inside [`MIN_WINDOW_SIZE`]..=[`MAX_WINDOW_SIZE`]. Both
    /// bounds are reachable from plugin-controlled data.
    #[must_use]
    pub const fn clamped(self) -> Self {
        Self {
            width: clamp_u32(self.width, MIN_WINDOW_SIZE.width, MAX_WINDOW_SIZE.width),
            height: clamp_u32(self.height, MIN_WINDOW_SIZE.height, MAX_WINDOW_SIZE.height),
        }
    }

    /// Whether this size is already within the limits.
    pub const fn is_within_limits(self) -> bool {
        self.width >= MIN_WINDOW_SIZE.width
            && self.height >= MIN_WINDOW_SIZE.height
            && self.width <= MAX_WINDOW_SIZE.width
            && self.height <= MAX_WINDOW_SIZE.height
    }
}

const fn clamp_u32(value: u32, low: u32, high: u32) -> u32 {
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}

/// Identity of an open window. Never reused within a process run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(u64);

impl WindowId {
    /// The id of no window (errors raised before one exists).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) const fn none() -> Self {
        Self(0)
    }

    /// The raw counter value, for logs and tests.
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl std::fmt::Display for WindowId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "window#{}", self.0)
    }
}

/// What a plugin window tells its owner.
///
/// Queued by the window procedure (which runs inside the UI loop's
/// `DispatchMessage`) and drained by the owner from its tick, so no owner code
/// runs inside a nested window-procedure call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEvent {
    /// The user clicked the close button -- or [`Service::close_all`] is
    /// shutting down. The window is still alive: closing is the owner's job,
    /// because a plugin's editor must be detached before its parent dies.
    Closed,
    /// The client area changed size (user drag, DPI change, programmatic).
    Resized(WindowSize),
    /// The window moved to a monitor with a different DPI. It has already been
    /// moved to the rectangle Windows suggested; the resulting client size
    /// arrives as a separate [`Resized`](Self::Resized).
    DpiChanged { dpi: u32 },
}

/// Everything that can go wrong opening or driving a plugin window.
#[derive(Debug, thiserror::Error)]
pub enum WindowError {
    /// A window call was made from a thread other than the one that created the
    /// [`Service`]. Win32 pins a window to its creating thread.
    #[error("plugin windows are owned by thread {owner:?}; this call came from {caller:?}")]
    WrongThread { owner: ThreadId, caller: ThreadId },

    /// This platform has no plugin-window backend.
    #[error("native plugin windows are not implemented on this platform")]
    Unsupported,

    /// macOS: AppKit windows exist only on the process's main thread, and the service was
    /// created elsewhere.
    #[error("plugin windows on macOS are opened on the main thread only")]
    NotMainThread,

    /// The platform refused in a way it does not number (macOS).
    #[error("could not create the plugin window: {what}")]
    Platform { what: String },

    /// Linux: no X server to open plugin windows on. Plugin editors embed into X11 windows
    /// only; under Wayland that is XWayland.
    #[error("plugin windows need an X11 display (XWayland on Wayland): {0}")]
    NoDisplay(String),

    /// Linux: the UI thread has no event loop installed (see [`crate::event_loop`]), so
    /// nothing would ever read the window's events.
    #[error("plugin windows need the UI thread's event loop, and none is installed")]
    NoEventLoop,

    /// An X11 request on a live window failed.
    #[error("{what} failed on {id}: {message}")]
    X11 { id: WindowId, what: &'static str, message: String },

    /// `RegisterClassW` failed. Reports `GetLastError`.
    #[error("could not register the plugin window class (win32 error {0})")]
    ClassRegistration(u32),

    /// `CreateWindowExW` failed. Reports `GetLastError`.
    #[error("could not create the plugin window (win32 error {0})")]
    Creation(u32),

    /// The window has already been closed (by its owner or by
    /// [`Service::close_all`]).
    #[error("{0} is not open")]
    Closed(WindowId),

    /// A Win32 call on a live window failed.
    #[error("{api} failed on {id} (win32 error {code})")]
    Win32 { id: WindowId, api: &'static str, code: u32 },
}

/// What a plugin window's header says, and whose it is: what the app hands a plugin host
/// opening an editor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Label {
    /// The channel or effect name.
    pub title: String,
    /// Dimmer, after the title: the format and kind ("VST3 instrument").
    pub subtitle: String,
    /// Handed to the settings handler when the header's gear is clicked.
    pub tag: u64,
}

/// Where a flipped window's settings view goes: the rect it covers and whether the
/// plugin window is docked in the app's (its panel then is a DOM element inside the
/// app's window) or floats (its panel is a bare OS window under the header).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flip {
    /// The rect the plugin's area covered (x, y, width, height, screen device pixels).
    pub rect: (i32, i32, i32, i32),
    /// The frame's own rect before the flip — a floating window's settings view
    /// is a window of exactly this size, the header's stand-in on its top band.
    pub frame: (i32, i32, i32, i32),
    /// Whether the window is docked in the app's.
    pub docked: bool,
    /// The header's height (screen device pixels) — the band the header's
    /// stand-in covers inside the settings window; the view keeps clear of it.
    pub hh: i32,
}

/// How a window should be created.
#[derive(Debug, Clone)]
pub struct WindowOptions {
    /// The header's (and the task bar's) name: the channel or effect the plugin plays as.
    pub title: String,
    /// Dimmer text after the title (the format and kind: "VST3 instrument").
    pub subtitle: String,
    /// Requested size of the **plugin's area** (below Synkopa's header). Clamped to the
    /// service's limits.
    pub size: WindowSize,
    /// Whether the user may drag the frame. `false` gives a fixed-size window
    /// (no thick frame, no maximise box), which a plugin that cannot resize
    /// requires: otherwise the user drags a frame the editor will not follow.
    pub resizable: bool,
    /// The owner's id for this window, handed to the settings handler when the header's
    /// gear is clicked ([`Service::set_settings_handler`]): in Synkopa the effect or channel id.
    pub tag: u64,
}

impl WindowOptions {
    pub fn new(title: impl Into<String>, size: WindowSize) -> Self {
        Self { title: title.into(), subtitle: String::new(), size, resizable: false, tag: 0 }
    }

    #[must_use]
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    #[must_use]
    pub fn tag(mut self, tag: u64) -> Self {
        self.tag = tag;
        self
    }

    /// Options for a window showing `label`.
    pub fn labelled(label: &Label, size: WindowSize) -> Self {
        Self::new(label.title.clone(), size).subtitle(label.subtitle.clone()).tag(label.tag)
    }

    pub(crate) fn header(&self) -> Header {
        Header {
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            hover: None,
            pressed: None,
            pinned: false,
            flipped: false,
            // the backend raises `dockable` where it can reparent the window
            dockable: false,
            docked: true,
            tag: self.tag,
            keys_button: crate::header::KEYS_BUTTON,
            // what the app last said for this tag (a reopened window shows it at once)
            strip: STRIPS.with(|s| s.borrow().get(&self.tag).cloned()),
        }
    }
}

/// What the header's gear calls, with the window's tag.
type SettingsHandler = Rc<dyn Fn(u64)>;
/// What the header's strip calls, with the window's tag.
pub type ChanHandler = Rc<dyn Fn(u64, &ChanEvent)>;
/// What a flipped window's moves call: the tag and the header's screen rect (x, y, w, h,
/// device pixels) — the settings panel docks under it.
pub type MovedHandler = Rc<dyn Fn(u64, i32, i32, i32, i32)>;

thread_local! {
    static SETTINGS: std::cell::RefCell<Option<SettingsHandler>> = const { std::cell::RefCell::new(None) };
    static PLUGIN_VIEW: std::cell::RefCell<Option<SettingsHandler>> = const { std::cell::RefCell::new(None) };
    static PINNED: std::cell::RefCell<Option<PinnedHandler>> = const { std::cell::RefCell::new(None) };
    static DOCKED: std::cell::RefCell<Option<PinnedHandler>> = const { std::cell::RefCell::new(None) };
    static CHAN: std::cell::RefCell<Option<ChanHandler>> = const { std::cell::RefCell::new(None) };
    static MOVED: std::cell::RefCell<Option<MovedHandler>> = const { std::cell::RefCell::new(None) };
    /// The strip the app last gave each tag ([`Service::set_strip`]).
    static STRIPS: std::cell::RefCell<std::collections::HashMap<u64, Strip>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// What a press on the header's strip asks the app for. The app owns the values (and undo):
/// the header only reports, and shows what the app pushes back ([`Service::set_strip`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChanEvent {
    /// A knob: `Start` / `Move` / `End` of a drag (`value`: the new normalised position),
    /// `Wheel` (one step, `value`: the new position) or `Reset` (to its default).
    Knob { ctl: Ctl, phase: Phase, value: f64 },
    /// The LED clicked: mute / unmute.
    Mute,
    /// The LED right-clicked (or Ctrl+clicked): solo.
    Solo,
    /// The mixer box dragged (`Start`, `Move` with `steps` from where it was pressed: up =
    /// higher numbers, `End`) or wheeled (`Wheel`, `steps` = +1 up / -1 down).
    InsertStep { phase: Phase, steps: i32 },
    /// The mixer box clicked: the list of inserts. `at`: the box on screen (x0, y0, x1, y1,
    /// device pixels), to put the list beside the window.
    InsertMenu { at: [i32; 4] },
    /// The mixer box double-clicked: show that insert in the mixer.
    InsertShow,
}

/// The stage of a gesture in a [`ChanEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Start,
    Move,
    End,
    Wheel,
    Reset,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Start => "start",
            Phase::Move => "move",
            Phase::End => "end",
            Phase::Wheel => "wheel",
            Phase::Reset => "reset",
        }
    }
}

/// A pointer button pressed on the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// What the backend does with a press on the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PressAction {
    /// Hand it to the window manager: it moves the window.
    Move,
    /// Keep the pointer (capture / implicit grab) until the release.
    Capture,
    /// Nothing more.
    None,
}

/// Knob travel from one end to the other, pixels at 100 % (ui/src/ui/drag.ts `KNOB_TRAVEL`).
pub const KNOB_TRAVEL: f32 = 150.0;
/// Vertical travel per insert while dragging the mixer box, at 100 % (`INSERT_DRAG_STEP`).
pub const INSERT_STEP: f32 = 10.0;
/// A knob's wheel step (`Knob`'s ±0.02, fine ±0.004).
pub const WHEEL_STEP: f32 = 0.02;
/// Two clicks on the mixer box this close are a double-click.
pub const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(450);

/// A press held on the strip.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Press {
    part: crate::header::Part,
    /// Where it went down and where it was last seen (device pixels).
    y0: i32,
    y_last: i32,
    /// The knob's position now (knobs), as the drag moves it.
    pos: f32,
    /// The mixer box: a drag started (past a few pixels), so the release is no click.
    dragging: bool,
    steps: i32,
}

/// The app's handler for the strip's events. UI thread (called by backends).
fn chan_event(tag: u64, event: &ChanEvent) {
    let handler = CHAN.with(|h| h.borrow().clone());
    match handler {
        Some(handler) => handler(tag, event),
        None => log::debug!("plugin window {tag:#x}: {event:?}, but nobody listens"),
    }
}

/// The header's gear was clicked on the window tagged `tag`. UI thread (called by backends).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn settings_requested(tag: u64) {
    let handler = SETTINGS.with(|h| h.borrow().clone());
    match handler {
        Some(handler) => handler(tag),
        None => log::debug!("plugin window {tag:#x}: settings asked for, but nobody listens"),
    }
}

/// What the header's pin calls, with the window's tag and the new state.
type PinnedHandler = Rc<dyn Fn(u64, bool)>;

/// The header's dock button was clicked on the window tagged `tag`, now `docked`
/// (inside the app's window, or on its own). UI thread (called by backends).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn dock_requested(tag: u64, docked: bool) {
    let handler = DOCKED.with(|h| h.borrow().clone());
    match handler {
        Some(handler) => handler(tag, docked),
        None => log::debug!("plugin window {tag:#x}: dock set to {docked}, but nobody listens"),
    }
}

/// The header's plugin-view icon was clicked on the window tagged `tag` (back to the
/// plugin from the settings view). UI thread (called by backends).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn plugin_view_requested(tag: u64) {
    let handler = PLUGIN_VIEW.with(|h| h.borrow().clone());
    match handler {
        Some(handler) => handler(tag),
        None => log::debug!("plugin window {tag:#x}: plugin view asked for, but nobody listens"),
    }
}

/// The window tagged `tag` moved while flipped: `rect` is where the app's settings
/// panel docks (x, y, w, h, screen device pixels). UI thread (called by backends).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn moved(tag: u64, rect: (i32, i32, i32, i32)) {
    let handler = MOVED.with(|h| h.borrow().clone());
    if let Some(handler) = handler {
        handler(tag, rect.0, rect.1, rect.2, rect.3);
    }
}

/// The header's pin was clicked on the window tagged `tag`, now `pinned`. UI thread (called by backends).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn pinned_requested(tag: u64, pinned: bool) {
    let handler = PINNED.with(|h| h.borrow().clone());
    match handler {
        Some(handler) => handler(tag, pinned),
        None => log::debug!("plugin window {tag:#x}: pin set to {pinned}, but nobody listens"),
    }
}

/// The windows a [`Service`] still owns: `(id, native handle)`.
type Registry = Mutex<Vec<(WindowId, isize)>>;

/// Native windows for external plugin editors. Create it **on the UI thread**.
///
/// `Send + Sync` so the app can keep it in shared state, but every call that
/// touches a window must come from the thread that created it (in Tauri: run it
/// through `AppHandle::run_on_main_thread`). See the crate docs.
pub struct Service {
    owner: ThreadId,
    next_id: AtomicU64,
    registry: Arc<Registry>,
    /// The application window plugin windows belong to (0 = none): they stay above it,
    /// minimise with it and come up in front of it however the click reached the app.
    owner_window: std::sync::atomic::AtomicIsize,
    /// The window plugin windows embed into as children (0 = they float): the FL
    /// model — the plugin window lives inside the app. X11 only for now.
    embed_parent: std::sync::atomic::AtomicIsize,
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

impl Service {
    /// A service owned by the calling thread, which must be the thread running
    /// the application's event loop.
    pub fn new() -> Self {
        Self {
            owner: std::thread::current().id(),
            next_id: AtomicU64::new(1),
            registry: Arc::new(Mutex::new(Vec::new())),
            owner_window: std::sync::atomic::AtomicIsize::new(0),
            embed_parent: std::sync::atomic::AtomicIsize::new(0),
        }
    }

    /// Make plugin windows opened from now on *owned* by the application window `handle`
    /// (an `HWND` on Windows): an unowned window may open behind the app when the click
    /// came through another process (a webview), and it would hide behind the app later.
    pub fn set_owner_window(&self, handle: isize) {
        self.owner_window.store(handle, Ordering::Relaxed);
    }

    /// Plugin windows opened from now on are embedded into the window `handle` (an X11
    /// `XID`; other platforms ignore it): children of the app's window that move and
    /// minimise with it, dragged by their header's title area and resized by their
    /// borders as before. `0` leaves them floating. Linux only.
    pub fn set_embed_parent(&self, handle: isize) {
        self.embed_parent.store(handle, Ordering::Relaxed);
    }

    /// The window plugin windows embed into ([`set_embed_parent`](Self::set_embed_parent)); 0 = none.
    pub fn embed_parent(&self) -> isize {
        self.embed_parent.load(Ordering::Relaxed)
    }

    /// What a click on a header's gear does: called on the UI thread with the window's
    /// [`WindowOptions::tag`]. Call on the UI thread.
    pub fn set_settings_handler(&self, handler: Rc<dyn Fn(u64)>) {
        SETTINGS.with(|h| *h.borrow_mut() = Some(handler));
    }

    /// What a click on a header's pin does: called on the UI thread with the window's
    /// [`WindowOptions::tag`] and the new pinned state (the window has already applied it).
    /// Call on the UI thread.
    pub fn set_pinned_handler(&self, handler: Rc<dyn Fn(u64, bool)>) {
        PINNED.with(|h| *h.borrow_mut() = Some(handler));
    }

    /// What a click on a header's dock button does: called on the UI thread with the
    /// window's [`WindowOptions::tag`] and the new docked state (the window has already
    /// applied it). Call on the UI thread.
    pub fn set_dock_handler(&self, handler: Rc<dyn Fn(u64, bool)>) {
        DOCKED.with(|h| *h.borrow_mut() = Some(handler));
    }

    /// What a click on a header's plugin-view icon does (the settings view's way back to
    /// the plugin): called on the UI thread with the window's [`WindowOptions::tag`].
    /// Call on the UI thread.
    pub fn set_plugin_view_handler(&self, handler: Rc<dyn Fn(u64)>) {
        PLUGIN_VIEW.with(|h| *h.borrow_mut() = Some(handler));
    }

    /// What a flipped window's moves do, with the window's [`WindowOptions::tag`] and the
    /// rect its settings panel should cover (x, y, w, h, screen device pixels): the app's
    /// DOM panel follows the header. Call on the UI thread.
    pub fn set_moved_handler(&self, handler: MovedHandler) {
        MOVED.with(|h| *h.borrow_mut() = Some(handler));
    }

    /// What a key Synkopa takes from a focused plugin window does (the typing keyboard, Space,
    /// global shortcuts; [`crate::keys`]): called on the UI thread, from inside the message
    /// loop, so it must only hand the key on. Call on the UI thread.
    pub fn set_key_handler(&self, handler: Rc<dyn Fn(&crate::KeyEvent)>) {
        crate::keys::set_key_handler(handler);
    }

    /// What a click on a header's keyboard button does: called on the UI thread with the
    /// window's [`WindowOptions::tag`] and whether every key now goes to the plugin.
    /// Call on the UI thread.
    pub fn set_keys_to_plugin_handler(&self, handler: Rc<dyn Fn(u64, bool)>) {
        crate::keys::set_to_plugin_handler(handler);
    }

    /// What the header's strip does (its knobs, LED and mixer box): called on the UI thread with
    /// the window's [`WindowOptions::tag`] and what the user did. Call on the UI thread.
    pub fn set_channel_handler(&self, handler: ChanHandler) {
        CHAN.with(|h| *h.borrow_mut() = Some(handler));
    }

    /// The live windows tagged `tag` (native handles).
    fn windows_tagged(&self, tag: u64) -> Vec<isize> {
        let open: Vec<isize> = self.registry.lock().iter().map(|(_, h)| *h).collect();
        open.into_iter().filter(|h| backend::tag_of(*h) == Some(tag)).collect()
    }

    /// The strip the header of the window tagged `tag` shows (`None`: none), now and in any
    /// window opened for that tag later: the app pushes it whenever the channel or effect
    /// changes, so automation, undo and edits elsewhere show live. UI thread.
    pub fn set_strip(&self, tag: u64, strip: Option<Strip>) -> Result<(), WindowError> {
        self.check_thread()?;
        STRIPS.with(|s| match &strip {
            Some(strip) => {
                s.borrow_mut().insert(tag, strip.clone());
            }
            None => {
                s.borrow_mut().remove(&tag);
            }
        });
        for hwnd in self.windows_tagged(tag) {
            backend::refresh_header(hwnd, &|state| state.apply_strip(strip.clone()));
        }
        Ok(())
    }

    /// The window tagged `tag` on screen: `(x, y, width, height)`, device pixels (the whole
    /// window, header included). `None` when no such window is open. UI thread.
    pub fn window_rect(&self, tag: u64) -> Option<(i32, i32, i32, i32)> {
        self.check_thread().ok()?;
        self.windows_tagged(tag).into_iter().find_map(backend::outer_rect)
    }

    /// Hide the window tagged `tag` (`false`) or show it again in front (`true`); it stays
    /// open either way. `at`: move its top-left corner there first (screen, device pixels).
    /// Returns whether such a window is open. UI thread.
    pub fn set_visible(&self, tag: u64, visible: bool, at: Option<(i32, i32)>) -> Result<bool, WindowError> {
        self.check_thread()?;
        let found = self.windows_tagged(tag);
        for &hwnd in &found {
            if let Some((x, y)) = at {
                backend::move_window(hwnd, x, y);
            }
            if visible {
                backend::show_window(hwnd);
            } else {
                backend::hide_window(hwnd);
            }
        }
        Ok(!found.is_empty())
    }

    /// Flip the window tagged `tag` to its settings view (`true`) or back (`false`):
    /// the frame collapses to its header and the app's settings panel docks at the
    /// returned rect — where the plugin's area was (x, y, w, h, screen device
    /// pixels) — with whether the window is docked (a floating window's panel is a
    /// window of its own; a docked one's is in the app's window). `Ok(None)`: no
    /// flippable window for `tag` (not embedded or not open — the app flips its own
    /// window instead). `host` is the settings window the frame slips into while
    /// an undocked window is flipped (0: none — it stays a floating header).
    /// UI thread.
    pub fn set_flipped(&self, tag: u64, flipped: bool, host: u32) -> Result<Option<Flip>, WindowError> {
        self.check_thread()?;
        let rect = self.windows_tagged(tag).into_iter().find_map(|h| backend::set_flipped(h, flipped, host));
        Ok(rect)
    }

    /// Dock the window tagged `tag` inside the app's (`true`) or float it as its own
    /// undecorated OS-level window, Synkopa's header still its title bar (`false`).
    /// `Ok(None)`: the window cannot dock (not embedded or not open — the header then
    /// shows no dock button). UI thread.
    pub fn set_docked(&self, tag: u64, docked: bool) -> Result<Option<bool>, WindowError> {
        self.check_thread()?;
        Ok(self.windows_tagged(tag).into_iter().find_map(|h| backend::set_docked(h, docked)))
    }

    /// The thread this service (and every window it opens) belongs to.
    pub fn owner_thread(&self) -> ThreadId {
        self.owner
    }

    /// Whether the caller is on the owning thread.
    pub fn on_owner_thread(&self) -> bool {
        std::thread::current().id() == self.owner
    }

    fn check_thread(&self) -> Result<(), WindowError> {
        check_thread(self.owner)
    }

    /// Open a **hidden** top-level window. Show it with [`Window::show`] once
    /// the plugin has been embedded, so the user never sees an empty frame.
    ///
    /// # Errors
    /// [`WindowError::WrongThread`] off the owning thread,
    /// [`WindowError::Unsupported`] without a backend, and
    /// [`WindowError::ClassRegistration`] / [`WindowError::Creation`] when the
    /// OS refuses.
    pub fn open_window(&self, options: &WindowOptions) -> Result<Window, WindowError> {
        self.check_thread()?;
        let size = options.size.clamped();
        let (sender, receiver) = channel();
        let ticks = Arc::new(AtomicU64::new(0));
        let hwnd = backend::create_window(
            options,
            size,
            sender,
            Arc::clone(&ticks),
            self.owner_window.load(Ordering::Relaxed),
            self.embed_parent.load(Ordering::Relaxed),
        )?;

        let id = WindowId(self.next_id.fetch_add(1, Ordering::Relaxed));
        self.registry.lock().push((id, hwnd));
        log::debug!("opened plugin {id} '{}' ({}x{}) handle {hwnd:#x}", options.title, size.width, size.height);
        Ok(Window {
            id,
            hwnd,
            owner: self.owner,
            events: receiver,
            ticks,
            registry: Arc::downgrade(&self.registry),
            _thread_bound: std::marker::PhantomData,
        })
    }

    /// Whether a window with that id is still open.
    pub fn is_open(&self, id: WindowId) -> bool {
        self.registry.lock().iter().any(|(known, _)| *known == id)
    }

    /// How many windows are open.
    pub fn open_count(&self) -> usize {
        self.registry.lock().len()
    }

    /// Close every open window; returns how many were open. Call it on the UI
    /// thread at shutdown, **before** audio stops and plugins are dropped.
    ///
    /// Each window's owner is asked first: a [`WindowEvent::Closed`] is queued
    /// and its tick handler runs once, which is when an editor detaches itself
    /// and closes its own window. Only what is still open after that is
    /// destroyed outright. Off the owning thread this closes nothing and logs.
    pub fn close_all(&self) -> usize {
        if !self.on_owner_thread() {
            if self.open_count() > 0 {
                log::warn!("plugin-windows close_all called off the UI thread; {} window(s) left open", self.open_count());
            }
            return 0;
        }
        // Snapshot: the owners' handlers lock the registry to unregister.
        let open: Vec<(WindowId, isize)> = self.registry.lock().clone();
        for (id, hwnd) in &open {
            if self.is_open(*id) {
                backend::request_close(*hwnd);
            }
        }
        let leftover: Vec<(WindowId, isize)> = std::mem::take(&mut *self.registry.lock());
        for (id, hwnd) in &leftover {
            log::debug!("destroying plugin {id}: its owner did not close it");
            backend::destroy_window(*hwnd);
        }
        open.len()
    }
}

impl std::fmt::Debug for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service").field("owner", &self.owner).field("open", &self.open_count()).finish()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let open = self.close_all();
        if open > 0 {
            log::debug!("plugin-windows Service dropped with {open} window(s) still open");
        }
    }
}

fn check_thread(owner: ThreadId) -> Result<(), WindowError> {
    let caller = std::thread::current().id();
    if caller == owner {
        Ok(())
    } else {
        Err(WindowError::WrongThread { owner, caller })
    }
}

/// One open window, owned by whoever opened it.
///
/// **Not `Send`**: the native handle is only meaningful on the UI thread, and
/// every method re-checks the thread anyway. Dropping a `Window` closes it
/// (when still open and on the right thread); detach the plugin's editor first.
pub struct Window {
    id: WindowId,
    hwnd: isize,
    owner: ThreadId,
    events: Receiver<WindowEvent>,
    ticks: Arc<AtomicU64>,
    registry: Weak<Registry>,
    _thread_bound: std::marker::PhantomData<*const ()>,
}

impl Window {
    pub const fn id(&self) -> WindowId {
        self.id
    }

    /// The native handle plugins embed into (an `HWND`; an X11 window id on Linux) as an
    /// integer, for `IPlugView::attached` / LV2's `ui:parent`: the area below Synkopa's header.
    /// Valid only while the window is open, and only on the UI thread (0 otherwise).
    pub fn native_handle(&self) -> isize {
        if self.live().is_err() {
            return 0;
        }
        backend::embed_handle(self.hwnd)
    }

    /// Whether the window still exists ([`Service::close_all`] may have
    /// destroyed it behind its owner's back).
    pub fn is_open(&self) -> bool {
        self.registry.upgrade().is_some_and(|registry| registry.lock().iter().any(|(id, _)| *id == self.id))
    }

    fn live(&self) -> Result<isize, WindowError> {
        check_thread(self.owner)?;
        if self.is_open() {
            Ok(self.hwnd)
        } else {
            Err(WindowError::Closed(self.id))
        }
    }

    /// Make the window visible and bring it to the front.
    pub fn show(&self) -> Result<(), WindowError> {
        backend::show_window(self.live()?);
        Ok(())
    }

    /// Pin the window on top of the app's (`true`), or let it stack normally again. The
    /// header's pin follows. Call on the UI thread.
    pub fn set_pinned(&self, pinned: bool) -> Result<(), WindowError> {
        let hwnd = self.live()?;
        backend::set_always_on_top(hwnd, pinned);
        Ok(())
    }

    /// Resize the **client area** (clamped), keeping the top-left corner.
    pub fn set_client_size(&self, size: WindowSize) -> Result<(), WindowError> {
        let hwnd = self.live()?;
        backend::set_client_size(self.id, hwnd, size.clamped())
    }

    /// Current client-area size.
    pub fn client_size(&self) -> Result<WindowSize, WindowError> {
        let hwnd = self.live()?;
        backend::client_size(self.id, hwnd)
    }

    /// The window's current DPI (96 = 100%).
    pub fn dpi(&self) -> Result<u32, WindowError> {
        Ok(backend::dpi(self.live()?))
    }

    /// Whether anything has embedded a child window. Lets a host notice an
    /// editor that reported a successful attach but embedded nothing.
    /// [`WindowError::Unsupported`] means "cannot tell", not "no".
    pub fn has_child_window(&self) -> Result<bool, WindowError> {
        backend::has_child_window(self.live()?)
    }

    /// The size of the window a plugin embedded (`None` before it did): for UIs that
    /// create their window at their own size and never say it.
    pub fn embedded_size(&self) -> Result<Option<WindowSize>, WindowError> {
        backend::embedded_size(self.live()?)
    }

    /// Every event queued since the last drain. Non-blocking.
    pub fn drain_events(&self) -> Vec<WindowEvent> {
        self.events.try_iter().collect()
    }

    /// Wake-up ticks delivered so far: proof that the UI loop is pumping this
    /// window.
    pub fn pump_ticks(&self) -> u64 {
        self.ticks.load(Ordering::Relaxed)
    }

    /// Run `handler` on the UI thread at every wake-up tick, and once from
    /// [`Service::close_all`]. `None` removes it.
    ///
    /// The handler may close this very window: the tick keeps its own
    /// reference to the handler for the duration of the call. It must tolerate
    /// re-entrancy (a plugin running a modal loop inside a call made from the
    /// handler can deliver another tick).
    pub fn set_tick_handler(&self, handler: Option<Rc<dyn Fn()>>) -> Result<(), WindowError> {
        backend::set_tick_handler(self.live()?, handler);
        Ok(())
    }

    /// Destroy the window. Idempotent.
    ///
    /// # Errors
    /// [`WindowError::WrongThread`] off the UI thread (the window is left open
    /// rather than destroyed from a thread that does not own it).
    pub fn close(&self) -> Result<(), WindowError> {
        check_thread(self.owner)?;
        let Some(registry) = self.registry.upgrade() else {
            return Ok(());
        };
        let removed = {
            let mut open = registry.lock();
            open.iter().position(|(id, _)| *id == self.id).map(|index| open.remove(index))
        };
        if removed.is_some() {
            backend::destroy_window(self.hwnd);
            log::debug!("closed plugin {}", self.id);
        }
        Ok(())
    }
}

impl std::fmt::Debug for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Window")
            .field("id", &self.id)
            .field("handle", &format_args!("{:#x}", self.hwnd))
            .field("pump_ticks", &self.pump_ticks())
            .finish()
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if let Err(err) = self.close() {
            log::error!("plugin {} dropped off the UI thread and leaked: {err}", self.id);
        }
    }
}

/// State every window procedure needs. Boxed and owned by the native window,
/// freed when it is destroyed.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) struct WindowState {
    pub(crate) events: Sender<WindowEvent>,
    pub(crate) ticks: Arc<AtomicU64>,
    pub(crate) min_size: WindowSize,
    pub(crate) tick: std::cell::RefCell<Option<Rc<dyn Fn()>>>,
    /// Synkopa's header above the plugin, with the button under the pointer.
    pub(crate) header: std::cell::RefCell<Header>,
    pub(crate) tag: u64,
    pub(crate) resizable: bool,
    /// The native child the plugin embeds into (below the header); 0 until created.
    pub(crate) embed: std::cell::Cell<isize>,
    /// A press held on the header's strip.
    press: std::cell::Cell<Option<Press>>,
    /// When the mixer box was last clicked (a second click soon after is a double-click).
    last_insert_click: std::cell::Cell<Option<std::time::Instant>>,
}

#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
impl WindowState {
    pub(crate) fn new(options: &WindowOptions, events: Sender<WindowEvent>, ticks: Arc<AtomicU64>) -> Self {
        Self {
            events,
            ticks,
            // The service's floor, not the editor's initial size: a resizable editor
            // may be dragged smaller than it opened.
            min_size: MIN_WINDOW_SIZE,
            tick: std::cell::RefCell::new(None),
            header: std::cell::RefCell::new(options.header()),
            tag: options.tag,
            resizable: options.resizable,
            embed: std::cell::Cell::new(0),
            press: std::cell::Cell::new(None),
            last_insert_click: std::cell::Cell::new(None),
        }
    }

    /// A click released on a header button (`part`, the one it was pressed on).
    pub(crate) fn header_click(&self, part: Part) {
        match part {
            Part::Plugin => plugin_view_requested(self.tag),
            Part::Settings => settings_requested(self.tag),
            Part::Close => self.post(WindowEvent::Closed),
            Part::Pin => {
                let pinned = {
                    let mut h = self.header.borrow_mut();
                    h.pinned = !h.pinned;
                    h.pinned
                };
                pinned_requested(self.tag, pinned);
            }
            Part::Dock => {
                let docked = {
                    let mut h = self.header.borrow_mut();
                    h.docked = !h.docked;
                    h.docked
                };
                dock_requested(self.tag, docked);
            }
            Part::Keys => {
                crate::keys::toggle_to_plugin(self.tag);
            }
            // the strip acts on press, drag and wheel (`pointer_down` and on)
            Part::Drag | Part::Led | Part::Knob(_) | Part::Insert => {}
        }
    }

    /// The app pushed a new strip (`None`: none). A knob being dragged keeps the position the
    /// drag gave it: the app's answer to an earlier move may arrive after a later one.
    pub(crate) fn apply_strip(&self, strip: Option<Strip>) {
        let mut strip = strip;
        if let (Some(Press { part: Part::Knob(ctl), pos, .. }), Some(st)) = (self.press.get(), strip.as_mut()) {
            if let Some(k) = st.knobs.iter_mut().find(|k| k.ctl == ctl) {
                k.pos = pos;
            }
        }
        self.header.borrow_mut().strip = strip;
    }

    fn part_at(&self, width: u32, x: i32, y: i32, scale: f32) -> Option<Part> {
        self.header.borrow().hit(width, x, y, scale)
    }

    /// A pointer button went down at (`x`, `y`) on the header (client device pixels) of a
    /// `width`-pixel window at `scale`. The strip's LED acts at once (the app's LED does), a
    /// knob or the mixer box starts a gesture, the window's buttons wait for the release.
    pub(crate) fn pointer_down(&self, width: u32, x: i32, y: i32, scale: f32, button: Button, mods: crate::Mods) -> PressAction {
        let Some(part) = self.part_at(width, x, y, scale) else { return PressAction::None };
        match (part, button) {
            (Part::Drag, Button::Left) => PressAction::Move,
            (Part::Led, Button::Left) if mods.ctrl || mods.meta => {
                chan_event(self.tag, &ChanEvent::Solo);
                PressAction::None
            }
            (Part::Led, Button::Left) => {
                chan_event(self.tag, &ChanEvent::Mute);
                PressAction::None
            }
            (Part::Led, Button::Right) => {
                chan_event(self.tag, &ChanEvent::Solo);
                PressAction::None
            }
            // Alt+click or a middle click: the default (the app's knobs)
            (Part::Knob(ctl), Button::Middle) | (Part::Knob(ctl), Button::Left) if button == Button::Middle || mods.alt => {
                chan_event(self.tag, &ChanEvent::Knob { ctl, phase: Phase::Reset, value: 0.0 });
                PressAction::None
            }
            (Part::Knob(ctl), Button::Left) => {
                let Some(pos) = self.header.borrow().knob(ctl).map(|k| k.pos) else { return PressAction::None };
                self.press.set(Some(Press { part, y0: y, y_last: y, pos, dragging: true, steps: 0 }));
                self.set_header_state(Some(part), Some(part));
                chan_event(self.tag, &ChanEvent::Knob { ctl, phase: Phase::Start, value: f64::from(pos) });
                PressAction::Capture
            }
            (Part::Insert, Button::Left) => {
                self.press.set(Some(Press { part, y0: y, y_last: y, pos: 0.0, dragging: false, steps: 0 }));
                self.set_header_state(Some(part), Some(part));
                PressAction::Capture
            }
            (Part::Plugin | Part::Settings | Part::Dock | Part::Pin | Part::Keys | Part::Close, Button::Left) => {
                self.set_header_state(Some(part), Some(part));
                PressAction::Capture
            }
            _ => PressAction::None,
        }
    }

    /// The pointer moved to (`x`, `y`) (client device pixels; outside the header too while a
    /// press is held). Returns whether the header needs repainting.
    pub(crate) fn pointer_move(&self, width: u32, x: i32, y: i32, scale: f32, mods: crate::Mods) -> bool {
        let s = scale.max(0.5);
        if let Some(mut p) = self.press.get() {
            match p.part {
                Part::Knob(ctl) => {
                    // relative to the last move, so Shift can come and go mid-drag (FL)
                    let fine = if mods.shift || mods.ctrl { 0.2 } else { 1.0 };
                    let next = (p.pos + (p.y_last - y) as f32 / (KNOB_TRAVEL * s) * fine).clamp(0.0, 1.0);
                    p.y_last = y;
                    let moved = next != p.pos;
                    p.pos = next;
                    self.press.set(Some(p));
                    if moved {
                        self.header.borrow_mut().set_knob_pos(ctl, next);
                        chan_event(self.tag, &ChanEvent::Knob { ctl, phase: Phase::Move, value: f64::from(next) });
                    }
                    return moved;
                }
                Part::Insert => {
                    if !p.dragging && ((p.y0 - y) as f32).abs() < 4.0 * s {
                        return false;
                    }
                    if !p.dragging {
                        p.dragging = true;
                        chan_event(self.tag, &ChanEvent::InsertStep { phase: Phase::Start, steps: 0 });
                    }
                    let steps = ((p.y0 - y) as f32 / (INSERT_STEP * s)).trunc() as i32;
                    let changed = steps != p.steps;
                    p.steps = steps;
                    self.press.set(Some(p));
                    if changed {
                        chan_event(self.tag, &ChanEvent::InsertStep { phase: Phase::Move, steps });
                    }
                    return false;
                }
                _ => {}
            }
        }
        let pressed = self.header.borrow().pressed;
        self.set_header_state(self.part_at(width, x, y, scale), pressed)
    }

    /// The left button went up at (`x`, `y`). `origin`: where the client area's top-left corner
    /// is on screen (device pixels), for the insert list's place. Returns the window button
    /// clicked (already acted on; the backend applies a pin).
    pub(crate) fn pointer_up(&self, width: u32, x: i32, y: i32, scale: f32, origin: (i32, i32)) -> Option<Part> {
        let now = self.part_at(width, x, y, scale);
        if let Some(p) = self.press.take() {
            self.set_header_state(now, None);
            match p.part {
                Part::Knob(ctl) => chan_event(self.tag, &ChanEvent::Knob { ctl, phase: Phase::End, value: f64::from(p.pos) }),
                Part::Insert if p.dragging => chan_event(self.tag, &ChanEvent::InsertStep { phase: Phase::End, steps: p.steps }),
                Part::Insert if now == Some(Part::Insert) => {
                    let at = std::time::Instant::now();
                    if self.last_insert_click.get().is_some_and(|t| at.duration_since(t) <= DOUBLE_CLICK) {
                        self.last_insert_click.set(None);
                        chan_event(self.tag, &ChanEvent::InsertShow);
                    } else {
                        self.last_insert_click.set(Some(at));
                        let (x0, x1) = self.header.borrow().layout(width, scale).span(Part::Insert).unwrap_or((x, x));
                        let (top, bh) = crate::header::box_rows(crate::header::height(scale) as i32, scale);
                        let at = [origin.0 + x0, origin.1 + top, origin.0 + x1, origin.1 + top + bh];
                        chan_event(self.tag, &ChanEvent::InsertMenu { at });
                    }
                }
                _ => {}
            }
            return None;
        }
        let pressed = self.header.borrow().pressed;
        self.set_header_state(now, None);
        let part = pressed.filter(|p| Some(*p) == now)?;
        // may run the app's handlers
        self.header_click(part);
        Some(part)
    }

    /// The pointer left the window or the press was lost (capture taken away): end a gesture
    /// in progress, so the app's undo step closes (Windows: `WM_CAPTURECHANGED`; X11 keeps an
    /// implicit grab until the release).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn pointer_lost(&self) {
        if let Some(p) = self.press.take() {
            match p.part {
                Part::Knob(ctl) => chan_event(self.tag, &ChanEvent::Knob { ctl, phase: Phase::End, value: f64::from(p.pos) }),
                Part::Insert if p.dragging => chan_event(self.tag, &ChanEvent::InsertStep { phase: Phase::End, steps: p.steps }),
                _ => {}
            }
        }
        self.set_header_state(None, None);
    }

    /// The wheel turned over (`x`, `y`): `up` away from the user, `fine` with Shift. A knob
    /// steps (the app's ±0.02, fine ±0.004), the mixer box steps through the inserts.
    /// Returns whether the header needs repainting.
    pub(crate) fn wheel(&self, width: u32, x: i32, y: i32, scale: f32, up: bool, fine: bool) -> bool {
        match self.part_at(width, x, y, scale) {
            Some(Part::Knob(ctl)) => {
                let Some(pos) = self.header.borrow().knob(ctl).map(|k| k.pos) else { return false };
                let step = WHEEL_STEP * if fine { 0.2 } else { 1.0 };
                let next = (pos + if up { step } else { -step }).clamp(0.0, 1.0);
                self.header.borrow_mut().set_knob_pos(ctl, next);
                chan_event(self.tag, &ChanEvent::Knob { ctl, phase: Phase::Wheel, value: f64::from(next) });
                true
            }
            Some(Part::Insert) => {
                chan_event(self.tag, &ChanEvent::InsertStep { phase: Phase::Wheel, steps: if up { 1 } else { -1 } });
                false
            }
            _ => false,
        }
    }

    /// Whether a press on the strip is held (the backend keeps the pointer).
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(crate) fn pressing(&self) -> bool {
        self.press.get().is_some()
    }

    /// The docked state the header shows right now.
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(crate) fn docked(&self) -> bool {
        self.header.borrow().docked
    }

    /// The pinned state the header shows right now.
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(crate) fn pinned(&self) -> bool {
        self.header.borrow().pinned
    }

    /// Pin or unpin the window on top of the app's (the header's pin follows). UI thread.
    pub(crate) fn set_pinned_state(&self, pinned: bool) {
        self.header.borrow_mut().pinned = pinned;
    }

    /// Dock or undock the window (the header's dock icon follows). UI thread.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn set_docked_state(&self, docked: bool) {
        self.header.borrow_mut().docked = docked;
    }

    /// Set the hovered / pressed button; `true` when that changed the picture.
    pub(crate) fn set_header_state(&self, hover: Option<crate::header::Part>, pressed: Option<crate::header::Part>) -> bool {
        let keep = |p: Option<crate::header::Part>| p.filter(|p| *p != crate::header::Part::Drag);
        let mut h = self.header.borrow_mut();
        let (hover, pressed) = (keep(hover), keep(pressed));
        let changed = h.hover != hover || h.pressed != pressed;
        h.hover = hover;
        h.pressed = pressed;
        changed
    }

    /// Queue an event for the owner. A dropped receiver is not an error: the
    /// owner may have let go while the window is being torn down.
    pub(crate) fn post(&self, event: WindowEvent) {
        let _ = self.events.send(event);
    }

    /// Run the owner's tick handler, if any. The `Rc` clone keeps the handler
    /// alive even if it destroys this window (and with it this state).
    pub(crate) fn run_tick(&self) {
        let handler = self.tick.borrow().clone();
        if let Some(handler) = handler {
            handler();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_clamped_into_the_supported_range() {
        assert_eq!(WindowSize::new(400, 250).clamped(), WindowSize::new(400, 250));
        assert_eq!(WindowSize::new(0, 0).clamped(), MIN_WINDOW_SIZE);
        assert_eq!(WindowSize::new(u32::MAX, u32::MAX).clamped(), MAX_WINDOW_SIZE);
        assert_eq!(WindowSize::new(1, 100_000).clamped(), WindowSize::new(MIN_WINDOW_SIZE.width, MAX_WINDOW_SIZE.height));
        assert!(WindowSize::new(400, 250).is_within_limits());
        assert!(!WindowSize::new(400, 1).is_within_limits());
    }

    #[test]
    fn a_service_starts_empty_and_knows_its_thread() {
        let service = Service::new();
        assert_eq!(service.open_count(), 0);
        assert!(service.on_owner_thread());
        assert_eq!(service.owner_thread(), std::thread::current().id());
        assert!(!service.is_open(WindowId(1)));
        assert_eq!(service.close_all(), 0);
        assert_eq!(WindowId(3).to_string(), "window#3");
    }

    #[test]
    fn opening_a_window_from_another_thread_is_refused() {
        let service = Arc::new(Service::new());
        let elsewhere = Arc::clone(&service);
        let (refused, on_owner) = std::thread::spawn(move || {
            let opened = elsewhere.open_window(&WindowOptions::new("x", WindowSize::new(200, 100)));
            (opened.err(), elsewhere.on_owner_thread())
        })
        .join()
        .expect("the probe thread must not panic");
        assert!(matches!(refused, Some(WindowError::WrongThread { .. })), "got {refused:?}");
        assert!(!on_owner);
        assert_eq!(service.close_all(), 0);
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    #[test]
    fn without_a_backend_opening_is_unsupported_and_says_so() {
        let service = Service::new();
        let err = service.open_window(&WindowOptions::new("Editor", WindowSize::new(400, 250))).unwrap_err();
        assert!(matches!(err, WindowError::Unsupported), "got {err:?}");
        const { assert!(!crate::SUPPORTED) };
    }

    /// A window bookkept by a service but with no native backing, so the
    /// portable rules can be tested anywhere. Its handle is 0, which every
    /// backend treats as a no-op.
    fn fake_window(service: &Service) -> Window {
        let id = WindowId(service.next_id.fetch_add(1, Ordering::Relaxed));
        service.registry.lock().push((id, 0));
        let (_sender, receiver) = channel();
        Window {
            id,
            hwnd: 0,
            owner: service.owner,
            events: receiver,
            ticks: Arc::new(AtomicU64::new(0)),
            registry: Arc::downgrade(&service.registry),
            _thread_bound: std::marker::PhantomData,
        }
    }

    #[test]
    fn closing_is_idempotent_and_unregisters() {
        let service = Service::new();
        let window = fake_window(&service);
        assert!(window.is_open());
        assert_eq!(service.open_count(), 1);
        window.close().unwrap();
        assert!(!window.is_open());
        assert_eq!(service.open_count(), 0);
        window.close().unwrap();
        assert!(matches!(window.show(), Err(WindowError::Closed(_))));
    }

    #[test]
    fn dropping_a_window_closes_it_and_close_all_reaps_the_rest() {
        let service = Service::new();
        let first = fake_window(&service);
        let second = fake_window(&service);
        drop(first);
        assert_eq!(service.open_count(), 1);
        assert_eq!(service.close_all(), 1);
        assert!(!second.is_open(), "close_all destroys what its owner left open");
        drop(second);
        assert_eq!(service.open_count(), 0);
    }

    #[test]
    fn a_window_outliving_its_service_is_simply_closed() {
        let service = Service::new();
        let window = fake_window(&service);
        drop(service);
        assert!(!window.is_open());
        window.close().unwrap();
    }

    #[test]
    fn tick_handlers_survive_the_window_they_close() {
        // The window procedure's half of the contract, without a window.
        let (sender, receiver) = channel();
        let state = WindowState::new(&WindowOptions::new("x", WindowSize::new(200, 100)), sender, Arc::new(AtomicU64::new(0)));
        let fired = Rc::new(std::cell::Cell::new(0));
        let seen = Rc::clone(&fired);
        state.run_tick();
        *state.tick.borrow_mut() = Some(Rc::new(move || seen.set(seen.get() + 1)));
        state.run_tick();
        state.post(WindowEvent::Closed);
        state.post(WindowEvent::Resized(WindowSize::new(640, 480)));
        assert_eq!(fired.get(), 1);
        assert_eq!(receiver.try_iter().collect::<Vec<_>>(), vec![WindowEvent::Closed, WindowEvent::Resized(WindowSize::new(640, 480))]);
        drop(receiver);
        state.post(WindowEvent::Closed);
    }

    #[test]
    fn options_default_to_fixed_size() {
        let options = WindowOptions::new("Editor", WindowSize::new(400, 250));
        assert!(!options.resizable);
        assert!(options.clone().resizable(true).resizable);
        assert_eq!(options.title, "Editor");
        let o = options.subtitle("VST3 instrument").tag(42);
        assert_eq!((o.subtitle.as_str(), o.tag), ("VST3 instrument", 42));
    }

    #[test]
    fn header_buttons_report_settings_with_the_tag_and_close_as_an_event() {
        use crate::header::Part;
        let (sender, receiver) = channel();
        let state =
            WindowState::new(&WindowOptions::new("Vitalium", WindowSize::new(400, 300)).tag(77), sender, Arc::new(AtomicU64::new(0)));
        let asked = Rc::new(std::cell::Cell::new(0_u64));
        let a = Rc::clone(&asked);
        Service::new().set_settings_handler(Rc::new(move |tag| a.set(tag)));
        state.header_click(Part::Settings);
        assert_eq!(asked.get(), 77);
        state.header_click(Part::Drag);
        state.header_click(Part::Close);
        assert_eq!(receiver.try_iter().collect::<Vec<_>>(), vec![WindowEvent::Closed]);
        assert!(state.set_header_state(Some(Part::Settings), None));
        assert!(!state.set_header_state(Some(Part::Settings), None), "no change, no repaint");
        assert!(state.set_header_state(Some(Part::Drag), None), "the drag area is not a hover state");
        assert_eq!(state.header.borrow().hover, None);
    }

    #[test]
    fn the_pin_toggles_and_reports_to_the_handler() {
        use crate::header::Part;
        let (sender, receiver) = channel();
        let state =
            WindowState::new(&WindowOptions::new("Vitalium", WindowSize::new(400, 300)).tag(9), sender, Arc::new(AtomicU64::new(0)));
        let seen = Rc::new(std::cell::Cell::new((0_u64, false)));
        let s = Rc::clone(&seen);
        Service::new().set_pinned_handler(Rc::new(move |tag, pinned| s.set((tag, pinned))));
        assert!(!state.pinned(), "a window starts unpinned");
        state.header_click(Part::Pin);
        assert!(state.pinned());
        assert_eq!(seen.get(), (9, true), "the handler hears the new state and the window's tag");
        state.header_click(Part::Pin);
        assert!(!state.pinned());
        assert_eq!(seen.get(), (9, false));
        assert!(receiver.try_iter().collect::<Vec<_>>().is_empty(), "the pin is not a window event: the handler is the report");
    }

    /// A window state whose header shows an instrument channel's strip, and what its strip reports.
    type Seen = Rc<std::cell::RefCell<Vec<(u64, ChanEvent)>>>;

    fn strip_window(tag: u64) -> (WindowState, Seen, crate::header::Layout) {
        let (sender, _receiver) = channel();
        let state =
            WindowState::new(&WindowOptions::new("Vitalium", WindowSize::new(600, 300)).tag(tag), sender, Arc::new(AtomicU64::new(0)));
        state.header.borrow_mut().keys_button = false;
        state.apply_strip(Some(crate::header::tests::channel_strip()));
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let s = Rc::clone(&seen);
        Service::new().set_channel_handler(Rc::new(move |tag, e: &ChanEvent| s.borrow_mut().push((tag, *e))));
        let layout = state.header.borrow().layout(600, 1.0);
        (state, seen, layout)
    }

    const NO_MODS: crate::Mods = crate::Mods { shift: false, ctrl: false, alt: false, meta: false };

    #[test]
    fn dragging_a_knob_reports_one_gesture_and_shows_the_value_at_once() {
        let (state, seen, l) = strip_window(5);
        let (x0, _) = l.span(Part::Knob(Ctl::Vol)).unwrap();
        let x = x0 + 8;
        assert_eq!(state.pointer_down(600, x, 15, 1.0, Button::Left, NO_MODS), PressAction::Capture);
        assert!(state.pressing());
        // 15 px up = a tenth of the travel; then 15 px with Shift = a fiftieth
        assert!(state.pointer_move(600, x, 0, 1.0, NO_MODS));
        assert!(state.pointer_move(600, x, -15, 1.0, crate::Mods { shift: true, ..NO_MODS }));
        // the app's answer to the first move arrives late: the drag keeps its own position
        let mut late = crate::header::tests::channel_strip();
        late.knobs[1].pos = 0.5;
        late.knobs[1].text = "-6 dB".into();
        state.apply_strip(Some(late));
        let shown = state.header.borrow().knob(Ctl::Vol).cloned().unwrap();
        assert!((shown.pos - (0.7937 + 0.1 + 0.02)).abs() < 1e-4, "{}", shown.pos);
        assert_eq!(shown.text, "-6 dB", "the value text is the app's");
        assert_eq!(state.pointer_up(600, x, -15, 1.0, (100, 200)), None);
        assert!(!state.pressing());
        let events: Vec<ChanEvent> = seen
            .borrow()
            .iter()
            .map(|(tag, e)| {
                assert_eq!(*tag, 5);
                *e
            })
            .collect();
        let phases: Vec<Phase> = events
            .iter()
            .map(|e| match e {
                ChanEvent::Knob { ctl: Ctl::Vol, phase, .. } => *phase,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(phases, vec![Phase::Start, Phase::Move, Phase::Move, Phase::End]);
        let ChanEvent::Knob { value, .. } = events[3] else { unreachable!() };
        assert!((value - (0.7937 + 0.12)).abs() < 1e-4, "the end carries the final value: {value}");
        // a knob does not go past its ends
        state.pointer_down(600, x, 15, 1.0, Button::Left, NO_MODS);
        state.pointer_move(600, x, -1000, 1.0, NO_MODS);
        assert_eq!(state.header.borrow().knob(Ctl::Vol).unwrap().pos, 1.0);
        state.pointer_lost();
        assert!(
            matches!(seen.borrow().last(), Some((_, ChanEvent::Knob { phase: Phase::End, .. }))),
            "a lost press still ends the gesture"
        );
    }

    #[test]
    fn alt_click_or_middle_click_resets_and_the_wheel_steps() {
        let (state, seen, l) = strip_window(6);
        let (x0, _) = l.span(Part::Knob(Ctl::Pan)).unwrap();
        assert_eq!(state.pointer_down(600, x0 + 5, 15, 1.0, Button::Left, crate::Mods { alt: true, ..NO_MODS }), PressAction::None);
        assert_eq!(state.pointer_down(600, x0 + 5, 15, 1.0, Button::Middle, NO_MODS), PressAction::None);
        assert!(!state.pressing());
        assert!(state.wheel(600, x0 + 5, 15, 1.0, true, false));
        assert!(state.wheel(600, x0 + 5, 15, 1.0, false, true));
        let e = seen.borrow().iter().map(|p| p.1).collect::<Vec<_>>();
        assert_eq!(e[0], ChanEvent::Knob { ctl: Ctl::Pan, phase: Phase::Reset, value: 0.0 });
        assert_eq!(e[1], e[0]);
        let wheel = |e: ChanEvent| match e {
            ChanEvent::Knob { ctl: Ctl::Pan, phase: Phase::Wheel, value } => value,
            other => panic!("{other:?}"),
        };
        assert!((wheel(e[2]) - 0.52).abs() < 1e-6, "up a step");
        assert!((wheel(e[3]) - 0.516).abs() < 1e-6, "then a fine step down");
        // the right button on a knob does nothing (its menu lives in the app)
        assert_eq!(state.pointer_down(600, x0 + 5, 15, 1.0, Button::Right, NO_MODS), PressAction::None);
        assert_eq!(seen.borrow().len(), 4);
    }

    #[test]
    fn the_led_mutes_on_a_click_and_solos_on_a_right_or_ctrl_click() {
        let (state, seen, l) = strip_window(7);
        let (x0, _) = l.span(Part::Led).unwrap();
        state.pointer_down(600, x0 + 4, 15, 1.0, Button::Left, NO_MODS);
        state.pointer_down(600, x0 + 4, 15, 1.0, Button::Right, NO_MODS);
        state.pointer_down(600, x0 + 4, 15, 1.0, Button::Left, crate::Mods { ctrl: true, ..NO_MODS });
        assert_eq!(seen.borrow().iter().map(|p| p.1).collect::<Vec<_>>(), vec![ChanEvent::Mute, ChanEvent::Solo, ChanEvent::Solo]);
        assert!(!state.pressing(), "the LED acts on the press");
    }

    #[test]
    fn the_mixer_box_steps_when_dragged_and_asks_for_its_list_or_the_mixer_when_clicked() {
        let (state, seen, l) = strip_window(8);
        let (x0, x1) = l.span(Part::Insert).unwrap();
        let x = x0 + 4;
        // a drag: up 25 px = two inserts up, back down past the start = one below
        assert_eq!(state.pointer_down(600, x, 15, 1.0, Button::Left, NO_MODS), PressAction::Capture);
        state.pointer_move(600, x, 13, 1.0, NO_MODS);
        assert!(seen.borrow().is_empty(), "a few pixels are still a click");
        state.pointer_move(600, x, -10, 1.0, NO_MODS);
        state.pointer_move(600, x, -11, 1.0, NO_MODS);
        state.pointer_move(600, x, 30, 1.0, NO_MODS);
        state.pointer_up(600, x, 30, 1.0, (0, 0));
        let steps = |p: Phase| {
            seen.borrow()
                .iter()
                .filter_map(|(_, e)| match e {
                    ChanEvent::InsertStep { phase, steps } if *phase == p => Some(*steps),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(steps(Phase::Start), vec![0]);
        assert_eq!(steps(Phase::Move), vec![2, -1], "only changes are reported");
        assert_eq!(steps(Phase::End), vec![-1]);
        seen.borrow_mut().clear();
        // a click: the list, placed at the box on screen
        state.pointer_down(600, x, 15, 1.0, Button::Left, NO_MODS);
        state.pointer_up(600, x, 15, 1.0, (100, 200));
        let (top, bh) = crate::header::box_rows(crate::header::height(1.0) as i32, 1.0);
        assert_eq!(seen.borrow()[0].1, ChanEvent::InsertMenu { at: [100 + x0, 200 + top, 100 + x1, 200 + top + bh] });
        // a second click right after: show the insert in the mixer
        state.pointer_down(600, x, 15, 1.0, Button::Left, NO_MODS);
        state.pointer_up(600, x, 15, 1.0, (100, 200));
        assert_eq!(seen.borrow()[1].1, ChanEvent::InsertShow);
        // released elsewhere: nothing
        state.pointer_down(600, x, 15, 1.0, Button::Left, NO_MODS);
        state.pointer_up(600, 10, 15, 1.0, (100, 200));
        assert_eq!(seen.borrow().len(), 2);
        // the wheel steps one at a time
        state.wheel(600, x, 15, 1.0, true, false);
        state.wheel(600, x, 15, 1.0, false, false);
        assert_eq!(
            seen.borrow()[2..].iter().map(|p| p.1).collect::<Vec<_>>(),
            vec![ChanEvent::InsertStep { phase: Phase::Wheel, steps: 1 }, ChanEvent::InsertStep { phase: Phase::Wheel, steps: -1 },]
        );
    }

    #[test]
    fn the_window_buttons_still_click_and_the_title_still_moves_the_window() {
        let (state, seen, l) = strip_window(9);
        let (p0, _) = l.span(Part::Pin).unwrap();
        assert_eq!(state.pointer_down(600, 20, 15, 1.0, Button::Left, NO_MODS), PressAction::Move);
        assert_eq!(state.pointer_down(600, p0 + 3, 15, 1.0, Button::Left, NO_MODS), PressAction::Capture);
        assert_eq!(state.pointer_up(600, p0 + 3, 15, 1.0, (0, 0)), Some(Part::Pin));
        assert!(state.pinned());
        assert!(seen.borrow().is_empty(), "the buttons are not the strip");
    }

    #[test]
    fn a_strip_is_remembered_for_the_next_window_of_its_tag() {
        let service = Service::new();
        let strip = crate::header::tests::channel_strip();
        service.set_strip(4242, Some(strip.clone())).unwrap();
        let options = WindowOptions::new("Vitalium", WindowSize::new(600, 300)).tag(4242);
        assert_eq!(options.header().strip, Some(strip));
        service.set_strip(4242, None).unwrap();
        assert_eq!(options.header().strip, None);
        assert_eq!(service.window_rect(4242), None, "no window open");
        assert!(!service.set_visible(4242, false, None).unwrap());
    }
}
