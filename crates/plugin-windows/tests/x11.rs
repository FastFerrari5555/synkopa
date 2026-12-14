//! The X11 backend against a real X server (CI: Xvfb; set `WAVE_REQUIRE_X11=1` to fail
//! instead of skipping without one): the window, its embed child, a "plugin" window that
//! appears in it, the header's gear and close button clicked through XTEST, and the window
//! manager's close message.
#![cfg(target_os = "linux")]

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use std::sync::Mutex;
use wave_plugin_windows::event_loop::{self, PollLoop};
use wave_plugin_windows::{header, Label, Service, WindowEvent, WindowOptions, WindowSize};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, WindowClass};
use x11rb::protocol::xtest::ConnectionExt as _;

/// XTEST moves the one real pointer: tests that fake input serialise on it.
static POINTER: Mutex<()> = Mutex::new(());

/// Can fake input move the pointer? On an X server run by a Wayland compositor
/// (XWayland) pointer warps from clients are ignored — the clicks land wherever
/// the user's real pointer is, so the input-driven asserts would be noise, not
/// signal: skip like `display()` does for a missing display.
fn input(c: &x11rb::rust_connection::RustConnection, root: u32) -> bool {
    let p = c.query_pointer(root).unwrap().reply().unwrap();
    c.xtest_fake_input(6, 0, 0, root, p.root_x + 20, p.root_y + 20, 0).unwrap();
    c.flush().unwrap();
    std::thread::sleep(Duration::from_millis(30));
    let moved = c.query_pointer(root).unwrap().reply().unwrap();
    // put the user's pointer back either way
    c.xtest_fake_input(6, 0, 0, root, p.root_x, p.root_y, 0).unwrap();
    c.flush().unwrap();
    (moved.root_x, moved.root_y) == (p.root_x + 20, p.root_y + 20)
}

/// The scale the windows draw at on this display (`Xft.dpi`/96 — the header's buttons
/// grow with it, so a click's coordinates are computed, never hardcoded).
fn scale(c: &x11rb::rust_connection::RustConnection, root: u32) -> f32 {
    let rm = c.intern_atom(false, b"RESOURCE_MANAGER").unwrap().reply().unwrap().atom;
    let value = c
        .get_property(false, root, rm, AtomEnum::STRING, 0, 1 << 16)
        .ok()
        .and_then(|k| k.reply().ok())
        .map(|r| r.value)
        .unwrap_or_default();
    let s = String::from_utf8_lossy(&value);
    let dpi = s.lines().find_map(|l| l.strip_prefix("Xft.dpi:")).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(96.0);
    dpi.max(1.0) / 96.0
}

/// A header part's center x in a `width`-pixel header on this display (`dockable`:
/// the window carries the dock button — embedded windows do).
fn part_x(c: &x11rb::rust_connection::RustConnection, root: u32, width: u32, dockable: bool, part: header::Part) -> i16 {
    let s = scale(c, root);
    let h = header::Header { keys_button: header::KEYS_BUTTON, dockable, ..Default::default() };
    let (mut lo, mut hi) = (width as i32, -1_i32);
    for x in 0..width as i32 {
        if h.hit(width, x, 10, s) == Some(part) {
            lo = lo.min(x);
            hi = x;
        }
    }
    assert!(hi > lo, "a header this wide has {part:?}");
    ((lo + hi + 1) / 2) as i16
}

/// The frame's root position, once it stops moving: a real window manager places a
/// floating window where it likes, and it can move it again while settling.
fn settled(c: &x11rb::rust_connection::RustConnection, root: u32, frame: u32, lp: &PollLoop) -> (i16, i16) {
    let mut last = c.translate_coordinates(frame, root, 0, 0).unwrap().reply().unwrap();
    let stable = |last: &mut x11rb::protocol::xproto::TranslateCoordinatesReply| {
        let t = c.translate_coordinates(frame, root, 0, 0).unwrap().reply().unwrap();
        let still = (t.dst_x, t.dst_y) == (last.dst_x, last.dst_y);
        *last = t;
        still
    };
    let mut gone = 0;
    while gone < 100 && !stable(&mut last) {
        lp.run_once(Duration::from_millis(10));
        gone += 1;
    }
    (last.dst_x, last.dst_y)
}

fn display() -> bool {
    let required = std::env::var_os("WAVE_REQUIRE_X11").is_some_and(|v| v == "1");
    match wave_plugin_windows::available() {
        Ok(()) => true,
        Err(e) => {
            assert!(!required, "WAVE_REQUIRE_X11=1 but: {e}");
            eprintln!("skipping: {e}");
            false
        }
    }
}

/// Turn the loop until `done` or 3 s.
fn until(lp: &PollLoop, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        lp.run_once(Duration::from_millis(5));
        if done() {
            return true;
        }
    }
    false
}

#[test]
fn a_plugin_window_hosts_a_child_and_its_header_buttons_work() {
    if !display() {
        return;
    }
    let _pointer = POINTER.lock().unwrap();
    let lp = PollLoop::new();
    event_loop::install(lp.clone());
    let service = Service::new();
    let asked = Rc::new(Cell::new(0_u64));
    let a = Rc::clone(&asked);
    service.set_settings_handler(Rc::new(move |tag| a.set(tag)));
    let label = Label { title: "Test plugin".into(), subtitle: "VST3 effect".into(), tag: 4242 };
    let window = service.open_window(&WindowOptions::labelled(&label, WindowSize::new(320, 200))).expect("window");
    window.show().unwrap();
    let embed = window.native_handle() as u32;
    assert_ne!(embed, 0);
    assert!(until(&lp, || window.client_size().ok() == Some(WindowSize::new(320, 200))), "the plugin area is the size asked");
    assert!(!window.has_child_window().unwrap());
    assert_eq!(window.embedded_size().unwrap(), None);

    // a "plugin" on its own connection embeds a window
    let (other, screen) = x11rb::connect(None).unwrap();
    let root = other.setup().roots[screen].root;
    if !input(&other, root) {
        eprintln!("skipping: fake input does not move the pointer (Wayland compositor?)");
        return;
    }
    let child = other.generate_id().unwrap();
    other
        .create_window(
            0,
            child,
            embed,
            0,
            0,
            300,
            180,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::BUTTON_PRESS),
        )
        .unwrap();
    other.map_window(child).unwrap();
    other.flush().unwrap();
    assert!(until(&lp, || window.has_child_window().unwrap_or(false)));
    assert_eq!(window.embedded_size().unwrap(), Some(WindowSize::new(300, 180)));

    // resizing keeps the header above the plugin area
    window.set_client_size(WindowSize::new(400, 260)).unwrap();
    assert!(until(&lp, || window.client_size().ok() == Some(WindowSize::new(400, 260))));

    // the header's gear and close button, clicked like a user (XTEST) — where the
    // window manager actually put and sized the frame, at this display's scale
    let frame = other.query_tree(embed).unwrap().reply().unwrap().parent;
    let (x0, y0) = settled(&other, root, frame, &lp);
    let w = u32::from(other.get_geometry(frame).unwrap().reply().unwrap().width);
    let hh = header::height(scale(&other, root)) as i16;
    let click = |x: i16, y: i16| {
        other.xtest_fake_input(6, 0, 0, root, x, y, 0).unwrap(); // motion
        other.xtest_fake_input(4, 1, 0, root, 0, 0, 0).unwrap(); // press
        other.xtest_fake_input(5, 1, 0, root, 0, 0, 0).unwrap(); // release
        other.flush().unwrap();
    };
    click(x0 + part_x(&other, root, w, false, header::Part::Settings), y0 + 14);
    assert!(until(&lp, || asked.get() == 4242), "the gear reports the window's tag");
    window.drain_events();
    click(x0 + part_x(&other, root, w, false, header::Part::Close), y0 + 14);
    assert!(until(&lp, || window.drain_events().contains(&WindowEvent::Closed)), "the close button asks the owner to close");

    // a press in the plugin's area is the plugin's: no implicit grab by Synkopa's frame
    click(x0 + 50, y0 + hh + 50);
    let got = Instant::now() + Duration::from_secs(2);
    let mut pressed = false;
    while Instant::now() < got && !pressed {
        lp.run_once(Duration::from_millis(5));
        while let Ok(Some(ev)) = other.poll_for_event() {
            pressed |= matches!(ev, x11rb::protocol::Event::ButtonPress(e) if e.event == child);
        }
    }
    assert!(pressed, "the plugin's window gets its clicks");

    // the window manager's close message
    let a = other.intern_atom(false, b"WM_PROTOCOLS").unwrap().reply().unwrap().atom;
    let d = other.intern_atom(false, b"WM_DELETE_WINDOW").unwrap().reply().unwrap().atom;
    let frame = other.query_tree(embed).unwrap().reply().unwrap().parent;
    other.send_event(false, frame, EventMask::NO_EVENT, ClientMessageEvent::new(32, frame, a, [d, 0, 0, 0, 0])).unwrap();
    other.flush().unwrap();
    assert!(until(&lp, || window.drain_events().contains(&WindowEvent::Closed)));

    window.close().unwrap();
    assert!(!window.is_open());
    assert!(until(&lp, || lp.is_empty()), "the connection's loop sources go with the last window");
    event_loop::uninstall();
}

#[test]
fn an_embedded_window_is_a_child_of_its_parent_and_drags() {
    if !display() {
        return;
    }
    let _pointer = POINTER.lock().unwrap();
    let lp = PollLoop::new();
    event_loop::install(lp.clone());
    let service = Service::new();
    let asked = Rc::new(Cell::new(0_u64));
    let a = Rc::clone(&asked);
    service.set_settings_handler(Rc::new(move |tag| a.set(tag)));

    // a stand-in for the app's main window
    let (other, screen) = x11rb::connect(None).unwrap();
    let root = other.setup().roots[screen].root;
    if !input(&other, root) {
        eprintln!("skipping: fake input does not move the pointer (Wayland compositor?)");
        return;
    }
    let parent = other.generate_id().unwrap();
    other
        .create_window(
            0,
            parent,
            root,
            100,
            100,
            800,
            600,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::EXPOSURE),
        )
        .unwrap();
    other.map_window(parent).unwrap();
    other.flush().unwrap();

    service.set_embed_parent(parent as isize);
    let label = Label { title: "Embedded".into(), subtitle: "VST3".into(), tag: 77 };
    let window = service.open_window(&WindowOptions::labelled(&label, WindowSize::new(320, 200))).expect("window");
    window.show().unwrap();
    let embed = window.native_handle() as u32;
    assert!(until(&lp, || window.client_size().ok() == Some(WindowSize::new(320, 200))));

    // the frame is a direct child of the app's stand-in window
    let frame = other.query_tree(embed).unwrap().reply().unwrap().parent;
    assert_eq!(other.query_tree(frame).unwrap().reply().unwrap().parent, parent, "the frame embeds into the app's window");
    let (x0, y0) = {
        let g = other.get_geometry(frame).unwrap().reply().unwrap();
        (i32::from(g.x), i32::from(g.y))
    };

    // a drag on the header's title area moves the window inside the parent
    let at = other.translate_coordinates(frame, root, 0, 0).unwrap().reply().unwrap();
    let (hx, hy) = (at.dst_x + 20, at.dst_y + header::HEIGHT as i16 / 2);
    other.xtest_fake_input(6, 0, 0, root, hx, hy, 0).unwrap();
    other.xtest_fake_input(4, 1, 0, root, 0, 0, 0).unwrap();
    other.xtest_fake_input(6, 0, 0, root, hx + 60, hy + 30, 0).unwrap();
    other.flush().unwrap();
    assert!(
        until(&lp, || other.get_geometry(frame).unwrap().reply().map(|g| (i32::from(g.x), i32::from(g.y))).ok()
            == Some((x0 + 60, y0 + 30))),
        "the drag moves the window by the pointer delta"
    );
    other.xtest_fake_input(5, 1, 0, root, 0, 0, 0).unwrap();
    other.flush().unwrap();

    // the gear still reports the tag; the window hides and shows inside the parent
    let g = other.get_geometry(frame).unwrap().reply().unwrap();
    let (cx, cy) = {
        let at = other.translate_coordinates(frame, root, 0, 0).unwrap().reply().unwrap();
        (at.dst_x + part_x(&other, root, u32::from(g.width), true, header::Part::Settings), at.dst_y + 14)
    };
    other.xtest_fake_input(6, 0, 0, root, cx, cy, 0).unwrap();
    other.xtest_fake_input(4, 1, 0, root, 0, 0, 0).unwrap();
    other.xtest_fake_input(5, 1, 0, root, 0, 0, 0).unwrap();
    other.flush().unwrap();
    assert!(until(&lp, || asked.get() == 77), "the gear reports the window's tag");

    service.set_visible(77, false, None).unwrap();
    let unmapped = |other: &x11rb::rust_connection::RustConnection| {
        other.get_window_attributes(frame).unwrap().reply().unwrap().map_state == x11rb::protocol::xproto::MapState::UNMAPPED
    };
    assert!(until(&lp, || unmapped(&other)), "hidden unmaps");
    service.set_visible(77, true, Some((140, 160))).unwrap();
    assert!(until(&lp, || window.client_size().ok() == Some(WindowSize::new(320, 200)) && !unmapped(&other)));
    assert_eq!(other.get_geometry(frame).unwrap().reply().map(|g| (g.x, g.y)).ok(), Some((40, 60)), "set_visible moves the child");

    window.close().unwrap();
    assert!(!window.is_open());
    event_loop::uninstall();
}

#[test]
fn without_an_installed_loop_no_window_opens() {
    if !display() {
        return;
    }
    event_loop::uninstall();
    let err = Service::new().open_window(&WindowOptions::new("x", WindowSize::new(200, 100))).unwrap_err();
    assert!(matches!(err, wave_plugin_windows::WindowError::NoEventLoop), "{err:?}");
}
