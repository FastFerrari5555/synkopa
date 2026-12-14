//! The X11 backend (Linux; XWayland under Wayland).
//!
//! Synkopa opens its **own** connection to the X server (`x11rb`, pure Rust: no libX11 at
//! build or run time, and no process-wide Xlib error handler to fight the plugins over),
//! creates the windows there, and reads the connection from the UI thread's installed event
//! loop ([`crate::event_loop`]): a watch on its socket plus a 16 ms tick, which also runs the
//! owners' tick handlers like `WM_TIMER` does on Windows. The plugin draws through its own
//! connection; all it gets from us is a window id to embed into.
//!
//! # Layout
//! A top-level *frame* without WM decorations (`_MOTIF_WM_HINTS`), holding:
//! - a *header* child (Synkopa's title bar). Pressing on its free part hands the move to the
//!   window manager (`_NET_WM_MOVERESIZE`, so snapping and multi-monitor moves behave
//!   natively);
//! - an *embed* child below it, the plugin's parent (VST3 `X11EmbedWindowID`, LV2
//!   `ui:parent`);
//! - for a resizable plugin, thin input-only *border* strips round the plugin that resize it
//!   the same way.
//!
//! Only the header and the borders ask for pointer events; the frame and the embed child
//! never do. A pointer press is delivered to the deepest window that asked for it, and a
//! press taken by an ancestor starts that client's implicit pointer grab: a frame that
//! listened for presses would steal every drag from a plugin whose window does not select
//! core button events (toolkits that read XInput2).
//!
//! # XEmbed
//! VST3 says the parent "supports XEmbed". What plugins rely on in practice, and what this
//! does: tell an embedded client it is embedded (`XEMBED_EMBEDDED_NOTIFY`), map it when its
//! `_XEMBED_INFO` asks to be mapped, tell it when the window is (de)activated, and give it
//! the keyboard focus when the window gets it, so text fields in plugin UIs can be typed in.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use x11rb::connection::{Connection, RequestConnection};
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, ImageFormat, ImageOrder,
    InputFocus, KeyButMask, MapState, PropMode, StackMode, Window as XWindow, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::CURRENT_TIME;

use crate::event_loop::{self, SourceKey};
use crate::header::{self, Canvas, Part};
use crate::service::{Button, PressAction, WindowError, WindowEvent, WindowId, WindowOptions, WindowSize, WindowState, PUMP_INTERVAL_MS};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        WM_TRANSIENT_FOR,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_MOVERESIZE,
        _NET_ACTIVE_WINDOW,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_NORMAL,
        _MOTIF_WM_HINTS,
        _XEMBED,
        _XEMBED_INFO,
        RESOURCE_MANAGER,
        UTF8_STRING,
    }
}

/// Header background, also the frame's (its resize border).
const FRAME_BG: u32 = 0x171b21;
/// Border round a resizable plugin, at 100 %.
const BORDER: f32 = 4.0;
/// Pixels at the top of a resizable window's header that resize instead of move.
const TOP_RESIZE: i32 = 4;

// _NET_WM_MOVERESIZE directions
const SIZE_TOPLEFT: u32 = 0;
const SIZE_TOP: u32 = 1;
const SIZE_TOPRIGHT: u32 = 2;
const SIZE_RIGHT: u32 = 3;
const SIZE_BOTTOMRIGHT: u32 = 4;
const SIZE_BOTTOM: u32 = 5;
const SIZE_BOTTOMLEFT: u32 = 6;
const SIZE_LEFT: u32 = 7;
const MOVE: u32 = 8;

/// Where a docked flipped window's plugin area waits: far off the screen, still
/// mapped (see `flip`).
const AWAY: i32 = -0x4000;

// XEmbed messages
const XEMBED_EMBEDDED_NOTIFY: u32 = 0;
const XEMBED_WINDOW_ACTIVATE: u32 = 1;
const XEMBED_WINDOW_DEACTIVATE: u32 = 2;
const XEMBED_FOCUS_IN: u32 = 4;
const XEMBED_FOCUS_OUT: u32 = 5;
const XEMBED_MAPPED: u32 = 1;

struct Win {
    frame: XWindow,
    header: XWindow,
    embed: XWindow,
    /// Left, right, bottom resize strips (resizable plugins only).
    borders: Vec<XWindow>,
    state: WindowState,
    /// Frame size, device pixels.
    size: Cell<(u32, u32)>,
    border: Cell<u32>,
    /// The plugin's own window inside `embed`, once it appeared.
    client: Cell<XWindow>,
    /// `parent` the frame docks into: the app's window when the plugin is
    /// embedded (`embedded`), else the root window — then it floats either way.
    parent: XWindow,
    embedded: bool,
    /// Whether the frame currently lives inside the app's window: an embedded
    /// window can undock (reparent to the root as an undecorated top level) and
    /// dock back; a floating window never docks.
    docked: Cell<bool>,
    /// Flipped to Synkopa's settings view: the frame is collapsed to its header,
    /// `embed` and the borders are unmapped, and `saved` holds the full size.
    flipped: Cell<bool>,
    saved: Cell<(u32, u32)>,
    /// The settings view's window while an undocked window is flipped — the
    /// toplevel the header's stand-in lives in (the frame waits unmapped).
    /// 0: none.
    host: Cell<XWindow>,
    /// The header's disposable copy inside `host` while an undocked window is
    /// flipped: clicks on it drive this window's state like the real header's —
    /// which never leaves the frame, so a settings window that dies takes only
    /// the copy. 0: none.
    header2: Cell<XWindow>,
    /// Where the frame stood on the screen when it hid behind `host` (unmapped) —
    /// `None` while it shows.
    parked: Cell<Option<(i32, i32)>>,
}

/// A move/resize the window manager cannot do — an embedded (child) window's
/// header and border drags run it themselves: `dir` as in `resize_edge`, the
/// pointer and geometry at the press (root coords; a child's deltas equal the
/// screen's).
#[derive(Clone, Copy)]
struct Drag {
    frame: XWindow,
    dir: u32,
    root0: (i32, i32),
    geo0: (i32, i32, i32, i32),
}

struct Conn {
    conn: RustConnection,
    root: XWindow,
    depth: u8,
    atoms: Atoms,
    dpi: Cell<u32>,
    /// `PutImage` of 32-bit little-endian pixels is right for this server.
    image_ok: bool,
    gc: u32,
    windows: RefCell<HashMap<XWindow, Rc<Win>>>,
    sources: RefCell<Vec<SourceKey>>,
    /// The embedded window's own move/resize in flight (one at a time).
    drag: RefCell<Option<Drag>>,
}

thread_local! {
    static CONN: RefCell<Option<Rc<Conn>>> = const { RefCell::new(None) };
}

fn err(what: &'static str, e: impl std::fmt::Display) -> WindowError {
    WindowError::X11 { id: WindowId::none(), what, message: e.to_string() }
}

/// A connection to the X server named by `DISPLAY`. A refused or reset handshake is retried
/// a few times: a server that is starting (or a socket the system is handing over) answers a
/// moment later, and one failure must not cost the session its plugin windows.
fn connect() -> Result<(RustConnection, usize), String> {
    if std::env::var_os("DISPLAY").is_none() {
        return Err("DISPLAY is not set (a Wayland session without XWayland?)".to_owned());
    }
    let mut last = String::new();
    for attempt in 0..4 {
        match x11rb::connect(None) {
            Ok(c) => return Ok(c),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(25 << attempt));
    }
    Err(last)
}

/// Whether an X server can be reached. A success is remembered for the process; a failure
/// is asked again next time (the server may come up, XWayland may start on demand).
pub(crate) fn available() -> Result<(), WindowError> {
    static OK: OnceLock<()> = OnceLock::new();
    if OK.get().is_some() {
        return Ok(());
    }
    connect()
        .map(|_| {
            let _ = OK.set(());
        })
        .map_err(WindowError::NoDisplay)
}

/// `Xft.dpi` from the root window's resource database (what GTK, Qt and most plugins read
/// for their scale), else 96.
fn read_dpi(conn: &RustConnection, root: XWindow, atoms: &Atoms) -> u32 {
    let value = conn
        .get_property(false, root, atoms.RESOURCE_MANAGER, AtomEnum::STRING, 0, 1 << 16)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.value)
        .unwrap_or_default();
    parse_xft_dpi(&String::from_utf8_lossy(&value)).unwrap_or(96)
}

fn parse_xft_dpi(resources: &str) -> Option<u32> {
    resources
        .lines()
        .find_map(|l| l.strip_prefix("Xft.dpi:"))
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|d| (48.0..=480.0).contains(d))
        .map(|d| d.round() as u32)
}

fn scale_of(dpi: u32) -> f32 {
    dpi.max(1) as f32 / 96.0
}

fn connection() -> Result<Rc<Conn>, WindowError> {
    if let Some(c) = CONN.with(|c| c.borrow().clone()) {
        return Ok(c);
    }
    let lp = event_loop::current().ok_or(WindowError::NoEventLoop)?;
    let (conn, screen) = connect().map_err(WindowError::NoDisplay)?;
    let setup = conn.setup();
    let s = &setup.roots[screen];
    let (root, depth) = (s.root, s.root_depth);
    // our header is 32-bit 0x00RRGGBB pixels, least significant byte first
    let image_ok = setup.image_byte_order == ImageOrder::LSB_FIRST
        && depth >= 24
        && setup.pixmap_formats.iter().any(|f| f.depth == depth && f.bits_per_pixel == 32);
    let atoms = Atoms::new(&conn).map_err(|e| err("InternAtom", e))?.reply().map_err(|e| err("InternAtom", e))?;
    let gc = conn.generate_id().map_err(|e| err("generate_id", e))?;
    conn.create_gc(gc, root, &CreateGCAux::new()).map_err(|e| err("CreateGC", e))?;
    // follow the desktop's scale while windows are open
    let _ = conn
        .change_window_attributes(root, &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE));
    let dpi = read_dpi(&conn, root, &atoms);
    let c = Rc::new(Conn {
        conn,
        root,
        depth,
        atoms,
        dpi: Cell::new(dpi),
        image_ok,
        gc,
        windows: RefCell::new(HashMap::new()),
        sources: RefCell::new(Vec::new()),
        drag: RefCell::new(None),
    });
    let fd = c.conn.stream().as_raw_fd();
    let weak = Rc::downgrade(&c);
    let on_fd = lp.watch_fd(
        fd,
        Box::new(move || {
            if let Some(c) = weak.upgrade() {
                pump(&c);
            }
        }),
    );
    let weak = Rc::downgrade(&c);
    let on_tick = lp.add_timer(
        Duration::from_millis(u64::from(PUMP_INTERVAL_MS)),
        Box::new(move || {
            if let Some(c) = weak.upgrade() {
                pump(&c);
                tick(&c);
            }
        }),
    );
    c.sources.borrow_mut().extend(on_fd.into_iter().chain([on_tick]));
    log::info!("plugin windows: X11 display open (Xft.dpi {dpi}, depth {depth})");
    CONN.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&c)));
    Ok(c)
}

/// Drop the connection once its last window is gone (and stop its loop sources).
fn release_if_idle(c: &Rc<Conn>) {
    if !c.windows.borrow().is_empty() {
        return;
    }
    if let Some(lp) = event_loop::current() {
        for key in c.sources.borrow_mut().drain(..) {
            lp.remove(key);
        }
    }
    let _ = c.conn.flush();
    CONN.with(|slot| *slot.borrow_mut() = None);
}

fn win(c: &Conn, frame: isize) -> Option<Rc<Win>> {
    c.windows.borrow().get(&(frame as XWindow)).cloned()
}

fn with_win<R>(frame: isize, f: impl FnOnce(&Rc<Conn>, &Rc<Win>) -> R) -> Option<R> {
    let c = CONN.with(|c| c.borrow().clone())?;
    let w = win(&c, frame)?;
    Some(f(&c, &w))
}

fn header_height(c: &Conn) -> u32 {
    header::height(scale_of(c.dpi.get()))
}

fn border_for(c: &Conn, resizable: bool) -> u32 {
    if resizable {
        (BORDER * scale_of(c.dpi.get())).round() as u32
    } else {
        0
    }
}

/// Frame size for a plugin area of `size`.
fn frame_size(c: &Conn, size: WindowSize, border: u32) -> (u32, u32) {
    (size.width + 2 * border, size.height + header_height(c) + border)
}

fn set_size_hints(c: &Conn, w: &Win, plugin: Option<WindowSize>) {
    let border = w.border.get();
    let (min_w, min_h) = frame_size(c, w.state.min_size, border);
    let mut hints = WmSizeHints::new();
    match plugin.filter(|_| !w.state.resizable) {
        Some(size) => {
            let fixed = frame_size(c, size, border);
            let fixed = (fixed.0 as i32, fixed.1 as i32);
            hints.min_size = Some(fixed);
            hints.max_size = Some(fixed);
        }
        None => hints.min_size = Some((min_w as i32, min_h as i32)),
    }
    let _ = hints.set_normal_hints(&c.conn, w.frame);
}

/// Map a floating frame where it is (`at`: where it was just sent, screen
/// coordinates): a window manager places a window it maps anew by its own policy
/// (KWin centres it) unless the size hints name a position — so they name this one.
fn map_in_place(c: &Conn, w: &Win, at: Option<(i32, i32)>) {
    let x = &c.conn;
    if !w.docked.get() {
        let at = at.or_else(|| {
            x.translate_coordinates(w.frame, c.root, 0, 0)
                .ok()
                .and_then(|t| t.reply().ok())
                .map(|t| (i32::from(t.dst_x), i32::from(t.dst_y)))
        });
        let hints = WmSizeHints::get_normal_hints(x, w.frame).ok().and_then(|r| r.reply().ok()).flatten();
        if let (Some((ax, ay)), Some(mut hints)) = (at, hints) {
            hints.position = Some((WmSizeHintsSpecification::UserSpecified, ax, ay));
            let _ = hints.set_normal_hints(x, w.frame);
        }
    }
    let _ = x.map_window(w.frame);
}

pub(crate) fn create_window(
    options: &WindowOptions,
    size: WindowSize,
    events: Sender<WindowEvent>,
    ticks: Arc<AtomicU64>,
    owner: isize,
    embed_parent: isize,
) -> Result<isize, WindowError> {
    let c = connection()?;
    let made = make_window(&c, options, size, events, ticks, owner, embed_parent);
    if made.is_err() {
        release_if_idle(&c);
    }
    made
}

fn make_window(
    c: &Rc<Conn>,
    options: &WindowOptions,
    size: WindowSize,
    events: Sender<WindowEvent>,
    ticks: Arc<AtomicU64>,
    owner: isize,
    embed_parent: isize,
) -> Result<isize, WindowError> {
    let x = &c.conn;
    let a = &c.atoms;
    let border = border_for(c, options.resizable);
    let (fw, fh) = frame_size(c, size, border);
    let id = || x.generate_id().map_err(|e| err("generate_id", e));
    let (frame, header, embed) = (id()?, id()?, id()?);
    let hh = header_height(c);
    // embedded: a child of the app's own window — it moves and minimises with
    // the app and no window manager is involved (FL's plugin windows).
    let (parent, embedded) = if embed_parent > 0 { (embed_parent as XWindow, true) } else { (c.root, false) };
    x.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        frame,
        parent,
        0,
        0,
        fw as u16,
        fh as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        // no pointer events here: see the module docs
        &CreateWindowAux::new().background_pixel(FRAME_BG).event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::FOCUS_CHANGE),
    )
    .map_err(|e| err("CreateWindow", e))?;
    x.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        header,
        frame,
        0,
        0,
        fw as u16,
        hh as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new().background_pixel(FRAME_BG).event_mask(
            EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION | EventMask::LEAVE_WINDOW,
        ),
    )
    .map_err(|e| err("CreateWindow", e))?;
    x.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        embed,
        frame,
        border as i16,
        hh as i16,
        size.width as u16,
        size.height as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        // a plugin's window appearing, reparented in, mapping itself
        &CreateWindowAux::new().background_pixel(0).event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
    )
    .map_err(|e| err("CreateWindow", e))?;
    let mut borders = Vec::new();
    if border > 0 {
        for _ in 0..3 {
            let strip = id()?;
            x.create_window(
                0,
                strip,
                frame,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new().event_mask(EventMask::BUTTON_PRESS),
            )
            .map_err(|e| err("CreateWindow", e))?;
            borders.push(strip);
        }
    }
    let title = options.title.as_bytes();
    let _ = x.change_property8(PropMode::REPLACE, frame, AtomEnum::WM_NAME, AtomEnum::STRING, title);
    let _ = x.change_property8(PropMode::REPLACE, frame, AtomEnum::WM_CLASS, AtomEnum::STRING, b"wave-plugin\0WAVE\0");
    if !embedded {
        let _ = x.change_property8(PropMode::REPLACE, frame, a._NET_WM_NAME, a.UTF8_STRING, title);
        let _ = x.change_property32(PropMode::REPLACE, frame, a.WM_PROTOCOLS, AtomEnum::ATOM, &[a.WM_DELETE_WINDOW]);
        let _ = x.change_property32(PropMode::REPLACE, frame, a._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()]);
        let _ = x.change_property32(PropMode::REPLACE, frame, a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[a._NET_WM_WINDOW_TYPE_NORMAL]);
        // no WM decorations: Synkopa's header is the title bar (flags = decorations, decorations = none)
        let _ = x.change_property32(PropMode::REPLACE, frame, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, &[2, 0, 0, 0, 0]);
        if owner > 0 {
            // above the app window and minimised with it (an X11 session's GTK window only)
            let _ = x.change_property32(PropMode::REPLACE, frame, a.WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[owner as u32]);
        }
    }
    x.map_subwindows(frame).map_err(|e| err("MapWindow", e))?;
    let w = Rc::new(Win {
        frame,
        header,
        embed,
        borders,
        state: WindowState::new(options, events, ticks),
        size: Cell::new((fw, fh)),
        border: Cell::new(border),
        client: Cell::new(x11rb::NONE),
        parent,
        embedded,
        docked: Cell::new(embedded),
        flipped: Cell::new(false),
        saved: Cell::new((fw, fh)),
        host: Cell::new(0),
        header2: Cell::new(0),
        parked: Cell::new(None),
    });
    w.state.embed.set(embed as isize);
    // the dock button exists where the window can leave the app's (embedded only)
    if embedded {
        w.state.header.borrow_mut().dockable = true;
    }
    set_size_hints(c, &w, Some(size));
    layout(c, &w);
    c.windows.borrow_mut().insert(frame, w);
    x.flush().map_err(|e| err("flush", e))?;
    Ok(frame as isize)
}

pub(crate) fn embed_handle(frame: isize) -> isize {
    with_win(frame, |_, w| w.embed as isize).unwrap_or(0)
}

pub(crate) fn destroy_window(frame: isize) {
    let Some(c) = CONN.with(|c| c.borrow().clone()) else { return };
    let removed = c.windows.borrow_mut().remove(&(frame as XWindow));
    if let Some(w) = &removed {
        if w.host.get() != 0 {
            let _ = c.conn.destroy_window(w.host.get());
        }
        let _ = c.conn.destroy_window(frame as XWindow);
        let _ = c.conn.flush();
    }
    release_if_idle(&c);
}

pub(crate) fn show_window(frame: isize) {
    with_win(frame, |c, w| {
        // a flipped floating window's header is off in the settings window: the
        // window's own view shows first
        if w.flipped.get() {
            flip(c, w, false);
        }
        let x = &c.conn;
        map_in_place(c, w, None);
        let _ = x.configure_window(w.frame, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        if !w.docked.get() {
            // ask the window manager to bring it forward and give it focus (source: application)
            let msg = ClientMessageEvent::new(32, w.frame, c.atoms._NET_ACTIVE_WINDOW, [1, CURRENT_TIME, 0, 0, 0]);
            let _ = x.send_event(false, c.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, msg);
        }
        let _ = x.flush();
    });
}

/// Hide the window (unmapped; it stays open, its plugin keeps running).
pub(crate) fn hide_window(frame: isize) {
    with_win(frame, |c, w| {
        if w.flipped.get() {
            // hidden either way: no map for the window manager to answer late
            flip_with(c, w, false, false);
        }
        let _ = c.conn.unmap_window(w.frame);
        let _ = c.conn.flush();
    });
}

/// Put the window's top-left corner at (`x`, `y`) on the screen.
pub(crate) fn move_window(frame: isize, x: i32, y: i32) {
    with_win(frame, |c, w| {
        // while flipped a floating window's header rides in the settings window:
        // the window to move is the host's, the frame follows on the way back
        let win = if w.host.get() != 0 { w.host.get() } else { w.frame };
        // a child's coordinates are its parent's: translate the screen point
        let (x, y) = if w.docked.get() {
            c.conn
                .translate_coordinates(c.root, w.parent, x as i16, y as i16)
                .ok()
                .and_then(|t| t.reply().ok())
                .map(|t| (i32::from(t.dst_x), i32::from(t.dst_y)))
                .unwrap_or((x, y))
        } else {
            (x, y)
        };
        let _ = c.conn.configure_window(win, &ConfigureWindowAux::new().x(x).y(y));
        let _ = c.conn.flush();
    });
}

/// Where the app's settings panel docks while flipped: the rect the plugin's
/// area covers in the full-size window (screen device pixels) — from the frame,
/// not `embed`, which waits off the screen while flipped.
fn body_rect(c: &Conn, w: &Win) -> Option<(i32, i32, i32, i32)> {
    let (x, y, fw, _) = frame_rect(c, w)?;
    let (hh, b) = (header_height(c) as i32, w.border.get() as i32);
    let fh = if w.flipped.get() { w.saved.get().1 } else { w.size.get().1 } as i32;
    Some((x + b, y + hh, (fw - 2 * b).max(1), (fh - hh - b).max(1)))
}

/// Collapse the window to its header (`true`) or restore its plugin area
/// (`false`) — `set_flipped`'s heart, shared with the dock's unflip. The collapse
/// is the docked case: a floating window instead hands its place to the settings
/// view's window (`w.host`) — the frame waits unmapped with the plugin inside
/// (once the stand-in is there: `hide_behind`), and a stand-in header
/// (`w.header2`) rides the settings window's top band so the pair looks and
/// works as one.
fn flip(c: &Rc<Conn>, w: &Rc<Win>, on: bool) {
    flip_with(c, w, on, true);
}

/// `flip`, for the callers that place the frame themselves: with `remap` off, a
/// floating window coming back from its settings window stays unmapped (the dock
/// reparents it first, hiding keeps it hidden) and where it belongs on the screen
/// is returned instead. A map request the window manager is still answering while
/// the frame is reparented or unmapped again leaves it managing a window that is
/// gone — KWin then ignores the window's next map for good.
fn flip_with(c: &Rc<Conn>, w: &Rc<Win>, on: bool, remap: bool) -> Option<(i32, i32)> {
    let mut back = None;
    let x = &c.conn;
    let hh = header_height(c);
    w.flipped.set(on);
    w.state.header.borrow_mut().flipped = on;
    if on {
        w.saved.set(w.size.get());
        if w.docked.get() {
            // `embed` stays mapped (unmapping it tears the plugin's surface down —
            // its rebuild is the lag unflip used to pay) but leaves the screen: the
            // collapsed frame does not clip a plugin that draws with GL (Xwayland
            // shows it black over the settings panel).
            let _ = x.configure_window(w.embed, &ConfigureWindowAux::new().y(AWAY));
            for b in &w.borders {
                let _ = x.unmap_window(*b);
            }
            let (fw, _) = w.size.get();
            let _ = x.configure_window(w.frame, &ConfigureWindowAux::new().height(hh));
            w.size.set((fw, hh));
        } else {
            header_in(c, w);
            hide_behind(c, w);
        }
    } else {
        if w.docked.get() {
            let (fw, sh) = (w.size.get().0, w.saved.get().1);
            let _ = x.configure_window(w.frame, &ConfigureWindowAux::new().height(sh));
            w.size.set((fw, sh));
            // no `layout`: the borders kept their frame-relative places and `embed`
            // only comes back — a Resized would make the plugin lay out at the size
            // it already is
            let _ = x.configure_window(w.embed, &ConfigureWindowAux::new().y(hh as i32));
            for b in &w.borders {
                let _ = x.map_window(*b);
            }
        } else {
            // the header's copy goes first, then the frame takes the settings
            // window's place — a child dies with its parent, not the reverse
            let h2 = w.header2.replace(0);
            if h2 != 0 {
                let _ = x.destroy_window(h2);
            }
            let host = w.host.replace(0);
            // where the frame returns: where the settings window stands, else
            // where it stood when parked (a dead host translates to nothing)
            let at = (host != 0)
                .then(|| {
                    x.translate_coordinates(host, c.root, 0, 0)
                        .ok()
                        .and_then(|t| t.reply().ok())
                        .map(|t| (i32::from(t.dst_x), i32::from(t.dst_y)))
                })
                .flatten()
                .or_else(|| w.parked.get());
            if let Some((ax, ay)) = at {
                let _ = x.configure_window(w.frame, &ConfigureWindowAux::new().x(ax).y(ay));
            }
            w.parked.set(None);
            if host != 0 {
                // out of sight until the UI destroys it — no orphan settings window
                let _ = x.unmap_window(host);
            }
            if remap {
                map_in_place(c, w, at);
            } else {
                back = at;
            }
        }
    }
    paint(c, w);
    let _ = x.flush();
    back
}

/// The header's stand-in inside the settings window (`w.host`): a copy at its top
/// band that drives the same window state — the real header stays safe in the
/// frame while the settings window is alive.
fn header_in(c: &Conn, w: &Rc<Win>) {
    let (host, (fw, _)) = (w.host.get(), w.size.get());
    if host == 0 || w.header2.get() != 0 {
        return;
    }
    let x = &c.conn;
    let hh = header_height(c);
    let Ok(h2) = x.generate_id() else { return };
    let ok = x
        .create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            h2,
            host,
            0,
            0,
            fw as u16,
            hh as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new().background_pixel(FRAME_BG).event_mask(
                EventMask::EXPOSURE
                    | EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION
                    | EventMask::LEAVE_WINDOW,
            ),
        )
        .is_ok();
    if !ok {
        return;
    }
    let _ = x.configure_window(h2, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
    let _ = x.map_window(h2);
    w.header2.set(h2);
    paint(c, w);
}

/// Hide the frame once its stand-in rides the settings window (the plugin inside
/// keeps its surface: only the frame unmaps). Where it stood is kept for the way
/// back. No-op until `header2` exists, so a flip whose settings window never
/// arrives leaves the frame untouched. Not a move off the screen: a window manager
/// keeps a managed window inside the work area (KWin put it in the corner).
fn hide_behind(c: &Conn, w: &Rc<Win>) {
    if w.header2.get() == 0 || w.parked.get().is_some() {
        return;
    }
    let x = &c.conn;
    if let Some(at) =
        x.translate_coordinates(w.frame, c.root, 0, 0).ok().and_then(|t| t.reply().ok()).map(|t| (i32::from(t.dst_x), i32::from(t.dst_y)))
    {
        w.parked.set(Some(at));
        let _ = x.unmap_window(w.frame);
    }
}

/// Collapse the window to its header (`true`) or restore its plugin area
/// (`false`). For a floating window `host` is the settings view's own window: the
/// frame hides and the header's stand-in rides it — one OS window that moves,
/// snaps and closes as one (0: none yet — it slips in when it appears, and only
/// then does the frame leave the screen).
/// `None`: the window cannot flip (not embedded).
pub(crate) fn set_flipped(frame: isize, on: bool, host: XWindow) -> Option<crate::service::Flip> {
    with_win(frame, |c, w| {
        if !w.embedded {
            return None;
        }
        // the settings window gets the frame's own rect — before any change
        let outer = frame_rect(c, w)?;
        if on {
            if !w.docked.get() && host != 0 && host != w.host.get() {
                w.host.set(host);
                if w.flipped.get() {
                    // already flipped — the window arrived late: the header
                    // joins it and the frame hides now
                    header_in(c, w);
                    hide_behind(c, w);
                    let _ = c.conn.flush();
                }
            }
            if !w.flipped.get() {
                flip(c, w, true);
            }
        } else if w.flipped.get() {
            flip(c, w, false);
        }
        body_rect(c, w).map(|r| crate::service::Flip { rect: r, frame: outer, docked: w.docked.get(), hh: header_height(c) as i32 })
    })
    .flatten()
}

/// The properties a window manager reads when it manages the window: set on
/// undock (the WM adopts it with its name, delete protocol and no decorations —
/// Synkopa's header is the title bar), dropped on dock (a child has no manager).
fn float_props(c: &Conn, w: &Win, set: bool) {
    let x = &c.conn;
    let a = &c.atoms;
    if !set {
        for p in [a._NET_WM_NAME, a.WM_PROTOCOLS, a._NET_WM_PID, a._NET_WM_WINDOW_TYPE, a._MOTIF_WM_HINTS, a.WM_TRANSIENT_FOR] {
            let _ = x.delete_property(w.frame, p);
        }
        return;
    }
    let title = w.state.header.borrow().title.as_bytes().to_vec();
    let _ = x.change_property8(PropMode::REPLACE, w.frame, a._NET_WM_NAME, a.UTF8_STRING, &title);
    let _ = x.change_property32(PropMode::REPLACE, w.frame, a.WM_PROTOCOLS, AtomEnum::ATOM, &[a.WM_DELETE_WINDOW]);
    let _ = x.change_property32(PropMode::REPLACE, w.frame, a._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()]);
    let _ = x.change_property32(PropMode::REPLACE, w.frame, a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[a._NET_WM_WINDOW_TYPE_NORMAL]);
    // no WM decorations: Synkopa's header is the title bar (flags = decorations, decorations = none)
    let _ = x.change_property32(PropMode::REPLACE, w.frame, a._MOTIF_WM_HINTS, a._MOTIF_WM_HINTS, &[2, 0, 0, 0, 0]);
    // above the app window and minimised with it (`parent` is the app's window)
    let _ = x.change_property32(PropMode::REPLACE, w.frame, a.WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[w.parent]);
}

/// Move the frame between the app's window (`docked`) and the root (undocked —
/// its own undecorated top level, WM-managed: moves, snaps and resizes through it).
/// A flipped window restores first: its settings panel cannot dock to a window
/// the app's doesn't contain — reported like its plugin-view icon clicked.
fn dock_to(c: &Rc<Conn>, w: &Rc<Win>, docked: bool) {
    if !w.embedded || w.docked.get() == docked {
        return;
    }
    let x = &c.conn;
    // a floating window hidden behind its settings window comes back inside the
    // app's: it maps there, never at the root in between (`flip_with`)
    let hidden = w.flipped.get() && !w.docked.get() && w.parked.get().is_some();
    let mut back = None;
    if w.flipped.get() {
        back = flip_with(c, w, false, !hidden);
        crate::service::plugin_view_requested(w.state.tag);
    }
    let parent = if docked { w.parent } else { c.root };
    let at = match back {
        Some((rx, ry)) => x.translate_coordinates(c.root, parent, rx as i16, ry as i16),
        None => x.translate_coordinates(w.frame, parent, 0, 0),
    };
    let Some(at) = at.ok().and_then(|t| t.reply().ok()) else { return };
    let mapped = hidden
        || x.get_window_attributes(w.frame).ok().and_then(|r| r.reply().ok()).map(|a| a.map_state == MapState::VIEWABLE).unwrap_or(true);
    float_props(c, w, !docked);
    let _ = x.reparent_window(w.frame, parent, at.dst_x, at.dst_y);
    if mapped {
        let _ = x.map_window(w.frame);
    }
    w.docked.set(docked);
    let _ = x.flush();
}

/// Dock the window inside the app's (`true`) or float it on its own (`false`):
/// the header's dock icon follows. `None`: the window cannot dock — only an
/// embedded window has somewhere to dock to.
pub(crate) fn set_docked(frame: isize, docked: bool) -> Option<bool> {
    with_win(frame, |c, w| {
        if !w.embedded {
            return None;
        }
        w.state.set_docked_state(docked);
        dock_to(c, w, docked);
        paint(c, w);
        Some(w.docked.get())
    })
    .flatten()
}

/// The click's half: apply what the header's dock icon now says.
fn apply_dock(c: &Rc<Conn>, w: &Rc<Win>) {
    dock_to(c, w, w.state.docked());
    paint(c, w);
}

/// The frame's rect on the screen: (x, y, width, height), device pixels. A
/// hidden frame (behind its settings window) reports where it stood.
fn frame_rect(c: &Conn, w: &Win) -> Option<(i32, i32, i32, i32)> {
    let at = match w.parked.get() {
        Some(at) => at,
        None => {
            let t = c.conn.translate_coordinates(w.frame, c.root, 0, 0).ok()?.reply().ok()?;
            (i32::from(t.dst_x), i32::from(t.dst_y))
        }
    };
    let (fw, fh) = w.size.get();
    Some((at.0, at.1, fw as i32, fh as i32))
}

/// The window on the screen: (x, y, width, height).
pub(crate) fn outer_rect(frame: isize) -> Option<(i32, i32, i32, i32)> {
    with_win(frame, |c, w| frame_rect(c, w)).flatten()
}

/// The owner's tag of one of this module's windows.
pub(crate) fn tag_of(frame: isize) -> Option<u64> {
    with_win(frame, |_, w| w.state.tag)
}

/// Change what the header shows (`f`) and repaint it.
pub(crate) fn refresh_header(frame: isize, f: &dyn Fn(&WindowState)) {
    with_win(frame, |c, w| {
        f(&w.state);
        paint(c, w);
        let _ = c.conn.flush();
    });
}

/// Pin (`pinned`) or unpin the window on top of the app's: the window manager's "above"
/// state, changed the EWMH way (a client message to the root; a window manager that
/// refuses it simply leaves the stacking as it was). The header's pin follows.
pub(crate) fn set_always_on_top(frame: isize, pinned: bool) {
    with_win(frame, |c, w| {
        w.state.set_pinned_state(pinned);
        send_above(c, w, pinned);
        paint(c, w);
    });
}

/// The click's half: apply what the header's pin now says.
fn apply_pin(c: &Rc<Conn>, w: &Rc<Win>) {
    let pinned = w.state.pinned();
    send_above(c, w, pinned);
    paint(c, w);
}

/// Ask the window manager to keep (`set`) or stop keeping the frame above other windows
/// (`_NET_WM_STATE`, source: application, `_NET_WM_STATE_ABOVE`); for an embedded window
/// there is no window manager — it simply lands on top of its siblings (`set`) or back
/// at the bottom.
fn send_above(c: &Conn, w: &Win, set: bool) {
    if w.docked.get() {
        let _ =
            c.conn.configure_window(w.frame, &ConfigureWindowAux::new().stack_mode(if set { StackMode::ABOVE } else { StackMode::BELOW }));
        let _ = c.conn.flush();
        return;
    }
    let action = u32::from(set); // 0 = remove, 1 = add
    let msg = ClientMessageEvent::new(32, w.frame, c.atoms._NET_WM_STATE, [action, c.atoms._NET_WM_STATE_ABOVE, 0, 0, 0]);
    let _ = c.conn.send_event(false, c.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, msg);
    let _ = c.conn.flush();
}

pub(crate) fn request_close(frame: isize) {
    let Some(state_ok) = with_win(frame, |_, w| Rc::clone(w)) else { return };
    state_ok.state.post(WindowEvent::Closed);
    state_ok.state.run_tick();
}

pub(crate) fn set_tick_handler(frame: isize, handler: Option<Rc<dyn Fn()>>) {
    with_win(frame, |_, w| *w.state.tick.borrow_mut() = handler);
}

pub(crate) fn dpi(_frame: isize) -> u32 {
    CONN.with(|c| c.borrow().as_ref().map_or(96, |c| c.dpi.get()))
}

pub(crate) fn has_child_window(frame: isize) -> Result<bool, WindowError> {
    with_win(frame, |c, w| {
        c.conn
            .query_tree(w.embed)
            .map_err(|e| err("QueryTree", e))?
            .reply()
            .map(|r| !r.children.is_empty())
            .map_err(|e| err("QueryTree", e))
    })
    .unwrap_or(Ok(false))
}

pub(crate) fn embedded_size(frame: isize) -> Result<Option<WindowSize>, WindowError> {
    with_win(frame, |c, w| {
        let tree = c.conn.query_tree(w.embed).map_err(|e| err("QueryTree", e))?.reply().map_err(|e| err("QueryTree", e))?;
        let Some(&child) = tree.children.first() else { return Ok(None) };
        let g = c.conn.get_geometry(child).map_err(|e| err("GetGeometry", e))?.reply().map_err(|e| err("GetGeometry", e))?;
        Ok(Some(WindowSize::new(u32::from(g.width), u32::from(g.height))))
    })
    .unwrap_or(Ok(None))
}

pub(crate) fn client_size(id: WindowId, frame: isize) -> Result<WindowSize, WindowError> {
    with_win(frame, |c, w| {
        let g = c
            .conn
            .get_geometry(w.embed)
            .map_err(|e| WindowError::X11 { id, what: "GetGeometry", message: e.to_string() })?
            .reply()
            .map_err(|e| WindowError::X11 { id, what: "GetGeometry", message: e.to_string() })?;
        Ok(WindowSize::new(u32::from(g.width), u32::from(g.height)))
    })
    .unwrap_or(Err(WindowError::Closed(id)))
}

pub(crate) fn set_client_size(id: WindowId, frame: isize, size: WindowSize) -> Result<(), WindowError> {
    with_win(frame, |c, w| {
        let (fw, fh) = frame_size(c, size, w.border.get());
        if w.flipped.get() {
            // the frame stays header-only while the settings view is up: the new
            // size waits as the restore size
            let (cur, _) = w.saved.get();
            w.saved.set((cur.max(fw), fh));
            return Ok(());
        }
        set_size_hints(c, w, Some(size));
        c.conn.configure_window(w.frame, &ConfigureWindowAux::new().width(fw).height(fh)).map_err(|e| WindowError::X11 {
            id,
            what: "ConfigureWindow",
            message: e.to_string(),
        })?;
        w.size.set((fw, fh));
        layout(c, w);
        c.conn.flush().map_err(|e| WindowError::X11 { id, what: "flush", message: e.to_string() })
    })
    .unwrap_or(Err(WindowError::Closed(id)))
}

/// Place the embed child for the frame's current size and tell the owner the plugin area.
fn layout(c: &Conn, w: &Win) {
    let (fw, fh) = w.size.get();
    let (hh, b) = (header_height(c), w.border.get());
    let (pw, ph) = (fw.saturating_sub(2 * b).max(1), fh.saturating_sub(hh + b).max(1));
    let _ = c.conn.configure_window(w.header, &ConfigureWindowAux::new().width(fw.max(1)).height(hh));
    // a docked flipped window keeps its plugin off the screen (`flip`)
    let ey = if w.flipped.get() && w.docked.get() { AWAY } else { hh as i32 };
    let _ = c.conn.configure_window(w.embed, &ConfigureWindowAux::new().x(b as i32).y(ey).width(pw).height(ph));
    if let [left, right, bottom] = w.borders[..] {
        let side = fh.saturating_sub(hh).max(1);
        let edge = |x: u32, y: u32, width: u32, height: u32| {
            ConfigureWindowAux::new().x(x as i32).y(y as i32).width(width.max(1)).height(height.max(1))
        };
        let _ = c.conn.configure_window(left, &edge(0, hh, b, side));
        let _ = c.conn.configure_window(right, &edge(fw.saturating_sub(b), hh, b, side));
        let _ = c.conn.configure_window(bottom, &edge(0, fh.saturating_sub(b), fw, b));
    }
    w.state.post(WindowEvent::Resized(WindowSize::new(pw, ph)));
    paint(c, w);
}

/// Draw the header (split into requests the server accepts).
fn paint(c: &Conn, w: &Win) {
    let (fw, _) = w.size.get();
    let scale = scale_of(c.dpi.get());
    let h = header::height(scale);
    if fw == 0 || !c.image_ok {
        return;
    }
    let mut px = vec![0_u32; (fw * h) as usize];
    w.state.header.borrow().render(&mut Canvas { px: &mut px, width: fw, height: h }, scale);
    let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    let row = fw as usize * 4;
    let rows_per = ((c.conn.maximum_request_bytes().saturating_sub(64)) / row).clamp(1, h as usize);
    let mut y = 0;
    while y < h as usize {
        let n = rows_per.min(h as usize - y);
        for win in [w.header, w.header2.get()] {
            if win == 0 {
                continue;
            }
            let _ = c.conn.put_image(
                ImageFormat::Z_PIXMAP,
                win,
                c.gc,
                fw as u16,
                n as u16,
                0,
                y as i16,
                0,
                c.depth,
                &bytes[y * row..(y + n) * row],
            );
        }
        y += n;
    }
}

fn send_xembed(c: &Conn, to: XWindow, message: u32, detail: u32, data1: u32) {
    let msg = ClientMessageEvent::new(32, to, c.atoms._XEMBED, [CURRENT_TIME, message, detail, data1, 0]);
    let _ = c.conn.send_event(false, to, EventMask::NO_EVENT, msg);
}

/// A window appeared in (or was reparented into) the embed child: the plugin's.
fn adopt(c: &Conn, w: &Win, client: XWindow) {
    if w.client.get() == client {
        return;
    }
    w.client.set(client);
    let _ = c.conn.change_window_attributes(
        client,
        &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    );
    send_xembed(c, client, XEMBED_EMBEDDED_NOTIFY, 0, w.embed);
    map_if_wanted(c, client);
}

/// Map an XEmbed client whose `_XEMBED_INFO` says it wants to be mapped.
fn map_if_wanted(c: &Conn, client: XWindow) {
    let info = c
        .conn
        .get_property(false, client, c.atoms._XEMBED_INFO, c.atoms._XEMBED_INFO, 0, 2)
        .ok()
        .and_then(|r| r.reply().ok())
        .and_then(|r| r.value32().map(|v| v.collect::<Vec<u32>>()));
    if let Some(info) = info {
        if info.get(1).is_some_and(|flags| flags & XEMBED_MAPPED != 0) {
            let _ = c.conn.map_window(client);
        }
    }
}

/// Where a press resizes from: the header's top pixels (`which` = `None`) or a border strip
/// (`Some(0)` left, `Some(1)` right, `Some(2)` bottom); (`x`, `y`) in frame coordinates.
fn resize_edge(w: &Win, which: Option<usize>, x: i32, y: i32) -> Option<u32> {
    if !w.state.resizable || w.flipped.get() {
        return None;
    }
    let (fw, fh) = w.size.get();
    let (fw, fh, corner) = (fw as i32, fh as i32, 16);
    match which {
        None if y < TOP_RESIZE => Some(if x < corner {
            SIZE_TOPLEFT
        } else if x >= fw - corner {
            SIZE_TOPRIGHT
        } else {
            SIZE_TOP
        }),
        None => None,
        Some(0) => Some(if y >= fh - corner { SIZE_BOTTOMLEFT } else { SIZE_LEFT }),
        Some(1) => Some(if y >= fh - corner { SIZE_BOTTOMRIGHT } else { SIZE_RIGHT }),
        Some(_) => Some(if x < corner {
            SIZE_BOTTOMLEFT
        } else if x >= fw - corner {
            SIZE_BOTTOMRIGHT
        } else {
            SIZE_BOTTOM
        }),
    }
}

/// Hand a pointer drag to the window manager (move or resize).
fn wm_drag(c: &Conn, w: &Win, root_x: i16, root_y: i16, direction: u32) {
    let _ = c.conn.ungrab_pointer(CURRENT_TIME);
    // the toplevel the manager moves: the frame itself, or the settings window
    // its header rides in while flipped (the pair moves as one)
    let top = if w.host.get() != 0 { w.host.get() } else { w.frame };
    let msg = ClientMessageEvent::new(32, top, c.atoms._NET_WM_MOVERESIZE, [root_x as u32, root_y as u32, direction, 1, 1]);
    let _ = c.conn.send_event(false, c.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, msg);
}

/// Begin an embedded window's own move/resize (`direction` as `resize_edge`
/// answers, or `MOVE`): the press's implicit pointer grab carries the drag.
fn start_drag(c: &Conn, w: &Win, root_x: i16, root_y: i16, direction: u32) {
    let Ok(g) = c.conn.get_geometry(w.frame) else { return };
    let Ok(g) = g.reply() else { return };
    c.drag.replace(Some(Drag {
        frame: w.frame,
        dir: direction,
        root0: (i32::from(root_x), i32::from(root_y)),
        geo0: (i32::from(g.x), i32::from(g.y), i32::from(g.width), i32::from(g.height)),
    }));
}

/// The drag's geometry at `root_x`,`root_y` (parent coordinates, deltas equal
/// the screen's). Left/top edges clamp against the frame's minimum size while
/// keeping the far edge still.
fn drag_rect(d: &Drag, min: (i32, i32), root_x: i32, root_y: i32) -> (i32, i32, i32, i32) {
    let (dx, dy) = (root_x - d.root0.0, root_y - d.root0.1);
    let (mut x, mut y, mut w, mut h) = d.geo0;
    match d.dir {
        // a move never resizes: geo0's size holds, even below the minimum — a
        // flipped window's frame is collapsed to its header on purpose
        MOVE => {
            x += dx;
            y += dy;
            return (x, y, w, h);
        }
        dir => {
            if matches!(dir, SIZE_TOPLEFT | SIZE_LEFT | SIZE_BOTTOMLEFT) {
                x += dx;
                w -= dx;
            }
            if matches!(dir, SIZE_TOPLEFT | SIZE_TOP | SIZE_TOPRIGHT) {
                y += dy;
                h -= dy;
            }
            if matches!(dir, SIZE_TOPRIGHT | SIZE_RIGHT | SIZE_BOTTOMRIGHT) {
                w += dx;
            }
            if matches!(dir, SIZE_BOTTOMRIGHT | SIZE_BOTTOM | SIZE_BOTTOMLEFT) {
                h += dy;
            }
            let right = x + w;
            let bottom = y + h;
            w = w.max(min.0);
            h = h.max(min.1);
            if matches!(dir, SIZE_TOPLEFT | SIZE_LEFT | SIZE_BOTTOMLEFT) {
                x = right - w;
            }
            if matches!(dir, SIZE_TOPLEFT | SIZE_TOP | SIZE_TOPRIGHT) {
                y = bottom - h;
            }
        }
    }
    (x, y, w.max(min.0), h.max(min.1))
}

/// The pointer moved mid-drag: apply the new frame geometry (its
/// `ConfigureNotify` flows through `layout` like a window-manager resize).
fn drag_to(c: &Conn, w: &Win, root_x: i32, root_y: i32) {
    let Some(d) = *c.drag.borrow() else { return };
    if d.frame != w.frame {
        return;
    }
    let min = frame_size(c, w.state.min_size, w.border.get());
    let (x, y, fw, fh) = drag_rect(&d, (min.0 as i32, min.1 as i32), root_x, root_y);
    let _ = c.conn.configure_window(w.frame, &ConfigureWindowAux::new().x(x).y(y).width(fw as u32).height(fh as u32));
}

fn set_header(c: &Conn, w: &Win, hover: Option<Part>, pressed: Option<Part>) {
    if w.state.set_header_state(hover, pressed) {
        paint(c, w);
    }
}

/// The modifier keys of a pointer event.
fn mods_of(state: KeyButMask) -> crate::Mods {
    let held = |m: KeyButMask| u16::from(state) & u16::from(m) != 0;
    crate::Mods {
        shift: held(KeyButMask::SHIFT),
        ctrl: held(KeyButMask::CONTROL),
        alt: held(KeyButMask::MOD1),
        meta: held(KeyButMask::MOD4),
    }
}

fn frame_of(c: &Conn, window: XWindow) -> Option<Rc<Win>> {
    let ws = c.windows.borrow();
    ws.get(&window).cloned().or_else(|| {
        ws.values()
            .find(|w| {
                w.header == window
                    || w.header2.get() == window
                    || w.embed == window
                    || w.borders.contains(&window)
                    || w.client.get() == window
            })
            .cloned()
    })
}

/// The press came on `w`'s header — the real one or its copy inside the settings
/// window (`header2`, while an undocked window is flipped).
fn on_header(w: &Win, win: XWindow) -> bool {
    win == w.header || win == w.header2.get()
}

fn dispatch(c: &Rc<Conn>, event: Event) {
    let a = &c.atoms;
    match event {
        Event::Expose(e) if e.count == 0 => {
            if let Some(w) = frame_of(c, e.window).filter(|w| on_header(w, e.window)) {
                paint(c, &w);
            }
        }
        Event::ConfigureNotify(e) => {
            if let Some(w) = win(c, e.window as isize) {
                let size = (u32::from(e.width), u32::from(e.height));
                if size != w.size.get() && !w.flipped.get() {
                    w.size.set(size);
                    layout(c, &w);
                }
                if w.flipped.get() && w.docked.get() {
                    // the docked settings panel follows the header's moves (a floating
                    // window's frame moves with the settings window it rides in)
                    if let Some(r) = body_rect(c, &w) {
                        crate::service::moved(w.state.tag, r);
                    }
                }
            }
        }
        Event::ClientMessage(e) if e.type_ == a.WM_PROTOCOLS && e.format == 32 => {
            if e.data.as_data32()[0] == a.WM_DELETE_WINDOW {
                if let Some(w) = win(c, e.window as isize) {
                    w.state.post(WindowEvent::Closed);
                }
            }
        }
        // the wheel over the header: X11 reports it as buttons 4 (up) and 5 (down)
        Event::ButtonPress(e) if e.detail == 4 || e.detail == 5 => {
            let Some(w) = frame_of(c, e.event).filter(|w| on_header(w, e.event)) else { return };
            let fine = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
            if w.state.wheel(w.size.get().0, i32::from(e.event_x), i32::from(e.event_y), scale_of(c.dpi.get()), e.detail == 4, fine) {
                paint(c, &w);
            }
        }
        Event::ButtonPress(e) if e.detail == 2 || e.detail == 3 => {
            let Some(w) = frame_of(c, e.event).filter(|w| on_header(w, e.event)) else { return };
            let button = if e.detail == 2 { Button::Middle } else { Button::Right };
            w.state.pointer_down(
                w.size.get().0,
                i32::from(e.event_x),
                i32::from(e.event_y),
                scale_of(c.dpi.get()),
                button,
                mods_of(e.state),
            );
            paint(c, &w);
        }
        Event::ButtonPress(e) if e.detail == 1 => {
            let Some(w) = frame_of(c, e.event) else { return };
            let (x, y) = (i32::from(e.event_x), i32::from(e.event_y));
            let border = w.borders.iter().position(|b| *b == e.event);
            // strip-local to frame coordinates (the strips' origins, as `layout` puts them)
            let (hh, b, (fw, fh)) = (header_height(c) as i32, w.border.get() as i32, w.size.get());
            let (fx, fy) = match border {
                Some(0) => (x, y + hh),
                Some(1) => (x + fw as i32 - b, y + hh),
                Some(_) => (x, y + fh as i32 - b),
                None => (x, y),
            };
            if let Some(edge) = resize_edge(&w, border, fx, fy) {
                // no window manager inside the app's: a docked window resizes itself
                if w.docked.get() {
                    start_drag(c, &w, e.root_x, e.root_y, edge);
                } else {
                    wm_drag(c, &w, e.root_x, e.root_y, edge);
                }
                return;
            }
            if !on_header(&w, e.event) {
                return;
            }
            // a docked window is its own top level inside the app's: a click raises and
            // focuses it (a floating one: the window manager answers its own click)
            if w.docked.get() {
                let _ = c.conn.configure_window(w.frame, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
                let _ = c.conn.set_input_focus(InputFocus::PARENT, w.frame, CURRENT_TIME);
            }
            // the press's implicit grab keeps the pointer for a knob or box drag
            match w.state.pointer_down(w.size.get().0, x, y, scale_of(c.dpi.get()), Button::Left, mods_of(e.state)) {
                PressAction::Move if w.docked.get() => start_drag(c, &w, e.root_x, e.root_y, MOVE),
                PressAction::Move => wm_drag(c, &w, e.root_x, e.root_y, MOVE),
                PressAction::Capture | PressAction::None => paint(c, &w),
            }
        }
        Event::ButtonRelease(e) if e.detail == 1 => {
            c.drag.borrow_mut().take();
            let Some(w) = frame_of(c, e.event).filter(|w| on_header(w, e.event)) else { return };
            // the header's top-left corner on the screen
            let origin = (i32::from(e.root_x) - i32::from(e.event_x), i32::from(e.root_y) - i32::from(e.event_y));
            let clicked = w.state.pointer_up(w.size.get().0, i32::from(e.event_x), i32::from(e.event_y), scale_of(c.dpi.get()), origin);
            paint(c, &w);
            if clicked == Some(Part::Pin) {
                apply_pin(c, &w);
            }
            if clicked == Some(Part::Dock) {
                apply_dock(c, &w);
            }
        }
        Event::MotionNotify(e) => {
            if let Some(w) = frame_of(c, e.event) {
                // the press's implicit grab delivers the drag's motion to the pressed part's window
                if c.drag.borrow().is_some_and(|d| d.frame == w.frame) {
                    drag_to(c, &w, i32::from(e.root_x), i32::from(e.root_y));
                    return;
                }
                if !on_header(&w, e.event) {
                    return;
                }
                let (x, y) = (i32::from(e.event_x), i32::from(e.event_y));
                if w.state.pointer_move(w.size.get().0, x, y, scale_of(c.dpi.get()), mods_of(e.state)) {
                    paint(c, &w);
                }
            }
        }
        Event::LeaveNotify(e) => {
            if let Some(w) = frame_of(c, e.event).filter(|w| w.header == e.event && !w.state.pressing()) {
                let pressed = w.state.header.borrow().pressed;
                set_header(c, &w, None, pressed);
            }
        }
        Event::FocusIn(e) => {
            if let Some(w) = win(c, e.event as isize) {
                let client = w.client.get();
                if client != x11rb::NONE {
                    send_xembed(c, client, XEMBED_WINDOW_ACTIVATE, 0, 0);
                    send_xembed(c, client, XEMBED_FOCUS_IN, 0, 0);
                    // keys go to the plugin (its text fields), not to our frame
                    let _ = c.conn.set_input_focus(InputFocus::PARENT, client, CURRENT_TIME);
                }
            }
        }
        Event::FocusOut(e) => {
            if let Some(w) = win(c, e.event as isize) {
                let client = w.client.get();
                if client != x11rb::NONE {
                    send_xembed(c, client, XEMBED_FOCUS_OUT, 0, 0);
                    send_xembed(c, client, XEMBED_WINDOW_DEACTIVATE, 0, 0);
                }
            }
        }
        Event::CreateNotify(e) => {
            if let Some(w) = frame_of(c, e.parent).filter(|w| w.embed == e.parent) {
                adopt(c, &w, e.window);
            }
        }
        Event::ReparentNotify(e) => {
            if let Some(w) = frame_of(c, e.parent).filter(|w| w.embed == e.parent) {
                adopt(c, &w, e.window);
            }
        }
        Event::DestroyNotify(e) => {
            if let Some(w) = frame_of(c, e.window).filter(|w| w.client.get() == e.window) {
                w.client.set(x11rb::NONE);
            }
        }
        Event::PropertyNotify(e) if e.window == c.root && e.atom == a.RESOURCE_MANAGER => {
            let dpi = read_dpi(&c.conn, c.root, a);
            if dpi != c.dpi.get() {
                c.dpi.set(dpi);
                let all: Vec<Rc<Win>> = c.windows.borrow().values().cloned().collect();
                for w in all {
                    w.state.post(WindowEvent::DpiChanged { dpi });
                    w.border.set(border_for(c, w.state.resizable));
                    layout(c, &w);
                }
            }
        }
        Event::PropertyNotify(e) if e.atom == a._XEMBED_INFO && frame_of(c, e.window).is_some_and(|w| w.client.get() == e.window) => {
            map_if_wanted(c, e.window);
        }
        // errors of requests on windows a plugin destroyed meanwhile: nothing to do
        _ => {}
    }
}

/// Read and handle everything the server has sent.
fn pump(c: &Rc<Conn>) {
    loop {
        match c.conn.poll_for_event() {
            Ok(Some(event)) => dispatch(c, event),
            Ok(None) => break,
            Err(e) => {
                log::error!("plugin windows: the X11 connection failed: {e}");
                // close every window's owner side; the next window reconnects
                let all: Vec<Rc<Win>> = c.windows.borrow().values().cloned().collect();
                for w in all {
                    w.state.post(WindowEvent::Closed);
                }
                break;
            }
        }
    }
    let _ = c.conn.flush();
}

/// The owners' ticks (resize requests, closing), like `WM_TIMER` on Windows.
fn tick(c: &Rc<Conn>) {
    let all: Vec<Rc<Win>> = c.windows.borrow().values().cloned().collect();
    for w in all {
        // closed by an earlier window's tick (close_all)
        if !c.windows.borrow().contains_key(&w.frame) {
            continue;
        }
        w.state.ticks.fetch_add(1, Ordering::Relaxed);
        w.state.run_tick();
    }
    let _ = c.conn.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_scale_comes_from_xft_dpi() {
        assert_eq!(parse_xft_dpi("Xft.antialias:\t1\nXft.dpi:\t192\nXft.hinting:\t1\n"), Some(192));
        assert_eq!(parse_xft_dpi("Xft.dpi: 120.5"), Some(121));
        assert_eq!(parse_xft_dpi("Xcursor.size: 24"), None);
        assert_eq!(parse_xft_dpi("Xft.dpi: 0"), None, "nonsense is ignored");
        assert!((scale_of(144) - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn a_move_drag_never_resizes_the_frame() {
        // the flipped frame is collapsed to the header — below the minimum; a
        // move must keep that size instead of regrowing the frame over the panel
        let d = Drag {
            frame: 0,
            dir: MOVE,
            root0: (0, 0),
            geo0: (100, 200, 2559, 67),
        };
        assert_eq!(drag_rect(&d, (120, 147), 130, 250), (230, 450, 2559, 67));
        // resize drags still clamp against the minimum
        let d = Drag { dir: SIZE_BOTTOM, ..d };
        assert_eq!(drag_rect(&d, (120, 147), 0, 10), (100, 200, 2559, 147));
    }
}
