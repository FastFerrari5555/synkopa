//! The macOS backend: the only file in the crate that knows what an `NSWindow` is.
//!
//! # Who pumps the windows
//! Nothing extra: Tauri (tao) runs `NSApplication`'s loop on the main thread, which delivers
//! every window's events, ours and the plugin's views alike. Each window's tick is an `NSTimer`
//! on the main run loop in the *common* modes, so it keeps firing while the user drags or
//! resizes a window or a menu is open (a timer in the default mode alone stops then).
//!
//! # Layout
//! A borderless window (Synkopa's header is the title bar) whose content view holds the
//! header view on top and, below it, a flipped "embed" view the plugin's `NSView` is attached
//! to, so the plugin's view sits at the top-left like on the other platforms and can never
//! paint over the header. Dragging the header moves the window through AppKit's own move loop
//! (`performWindowDragWithEvent:`: snapping, Spaces); a resizable window resizes from its edges.
//!
//! # Units
//! VST3 on macOS (`kPlatformTypeNSView`) sizes views in **points**, not pixels, and plugins read
//! the Retina scale themselves (Steinberg: `IPlugViewContentScaleSupport` is for systems where a
//! plugin cannot, "like Windows"). So [`WindowSize`] is in points here and [`dpi`] always says
//! 100 %. Only the header is drawn at the screen's backing scale, so its text stays sharp.
//! Screen positions ([`outer_rect`], [`move_window`]) are what Tauri reports for its own
//! windows: top-left origin on the primary screen, points times the backing scale.
//!
//! # Stacking
//! Like Logic's and Live's plugin windows: floating above the app's windows while Synkopa is
//! the active app and hidden while another app is (`hidesOnDeactivate`). Pinned, a window stays
//! visible (and on top) when Synkopa is not active either -- the Windows backend's `TOPMOST`.
//!
//! # Keys
//! The window's `sendEvent:` sees every key before the plugin's view does, and asks
//! [`crate::keys`] whether Synkopa takes it (Command counts as Ctrl, as in the app's UI). Command
//! shortcuts the app's menu has are answered by the menu before any window sees them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSEventModifierFlags, NSEventType, NSFloatingWindowLevel, NSGraphicsContext, NSResponder,
    NSScreen, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGContext, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};

use crate::header::{self, Canvas, Part};
use crate::service::{Button, PressAction, WindowError, WindowEvent, WindowId, WindowOptions, WindowSize, WindowState, PUMP_INTERVAL_MS};

/// The header's height in points (the header's own unit at 100 %).
fn header_points() -> f64 {
    f64::from(header::height(1.0))
}

/// Trackpad scrolling, in points, that makes one wheel step on a header knob.
const PRECISE_SCROLL_STEP: f64 = 12.0;

/// One window's AppKit objects and its state. Kept in [`WINDOWS`], keyed by the window's address.
struct Mac {
    window: Retained<PluginWindow>,
    header: Retained<HeaderView>,
    embed: Retained<EmbedView>,
    delegate: Retained<Delegate>,
    timer: Retained<NSTimer>,
    state: Rc<WindowState>,
    /// Shown at least once (it is placed then; later shows keep where the user put it).
    placed: Cell<bool>,
    /// Trackpad scrolling over the header not yet turned into a step.
    scroll: Cell<f64>,
}

thread_local! {
    static WINDOWS: RefCell<HashMap<isize, Rc<Mac>>> = RefCell::new(HashMap::new());
    /// Where the next window cascades from (top-left, AppKit screen points).
    static CASCADE: Cell<Option<NSPoint>> = const { Cell::new(None) };
}

/// The live window behind `handle`. The borrow ends before the caller runs anything.
fn mac(handle: isize) -> Option<Rc<Mac>> {
    if handle == 0 {
        return None;
    }
    WINDOWS.with(|w| w.borrow().get(&handle).cloned())
}

/// Run `f`, never letting a panic unwind into AppKit's frames.
fn guard<T: Default>(what: &str, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        log::error!("plugin window: panic while handling {what}");
        T::default()
    })
}

// ---------------------------------------------------------------------------
// Classes. Their names are Synkopa's: a plugin cannot register the same ones.
// ---------------------------------------------------------------------------

define_class!(
    // SAFETY: NSWindow may be subclassed; nothing here implements Drop.
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SynkopaPluginWindow"]
    struct PluginWindow;

    impl PluginWindow {
        /// A borderless window refuses the keyboard by default; plugin editors have text
        /// fields and keys of their own.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        /// The app's main window stays the main one.
        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            false
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let handle = self as *const Self as isize;
            if guard("a key", || route_key(handle, event)) {
                return;
            }
            // SAFETY: the superclass's implementation of the method being overridden.
            unsafe {
                let _: () = msg_send![super(self), sendEvent: event];
            }
        }
    }
);

/// The views know their window's handle (the map key).
struct ViewIvars {
    handle: Cell<isize>,
}

define_class!(
    // SAFETY: NSView may be subclassed; nothing here implements Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SynkopaPluginHeader"]
    #[ivars = ViewIvars]
    struct HeaderView;

    impl HeaderView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            guard("drawing the header", || draw_header(self));
        }

        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }

        /// The first click on an inactive window presses the button under it.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            guard("a click", || press(self, event, Button::Left));
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            guard("a click", || press(self, event, Button::Right));
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            if event.buttonNumber() == 2 {
                guard("a click", || press(self, event, Button::Middle));
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            guard("a drag", || moved(self, event));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            guard("a move", || moved(self, event));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            guard("the pointer leaving", || left(self));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            guard("a release", || release(self, event));
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            guard("the wheel", || wheel(self, event));
        }
    }
);

define_class!(
    // SAFETY: NSView may be subclassed; nothing here implements Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SynkopaPluginEmbed"]
    struct EmbedView;

    impl EmbedView {
        /// Top-left origin: a plugin view at (0, 0) sits under the header, as on Windows and X11.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    // SAFETY: NSObject may be subclassed; nothing here implements Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SynkopaPluginWindowDelegate"]
    #[ivars = ViewIvars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSWindowDelegate for Delegate {
        /// Report, do not close: the editor must be detached first (Cmd+W, the Window menu).
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            if let Some(m) = mac(self.ivars().handle.get()) {
                m.state.post(WindowEvent::Closed);
            }
            false
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _note: &NSNotification) {
            guard("a resize", || {
                if let Some(m) = mac(self.ivars().handle.get()) {
                    layout(&m);
                }
            });
        }

        /// The keys this window took end here: their releases go wherever the focus went.
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _note: &NSNotification) {
            guard("losing the focus", || {
                if let Some(m) = mac(self.ivars().handle.get()) {
                    crate::keys::release_window(m.state.tag);
                }
            });
        }

        /// Another screen (Retina or not): redraw the header at its scale.
        #[unsafe(method(windowDidChangeBackingProperties:))]
        fn window_did_change_backing(&self, _note: &NSNotification) {
            if let Some(m) = mac(self.ivars().handle.get()) {
                m.header.setNeedsDisplay(true);
            }
        }
    }
);

// ---------------------------------------------------------------------------
// The backend's calls (see `service.rs`)
// ---------------------------------------------------------------------------

/// Plugin windows work wherever AppKit does; they are opened on the main thread.
pub(crate) fn available() -> Result<(), WindowError> {
    Ok(())
}

pub(crate) fn create_window(
    options: &WindowOptions,
    size: WindowSize,
    events: Sender<WindowEvent>,
    ticks: Arc<AtomicU64>,
    _owner: isize,
    // embedding into the app's window is X11-only for now
    _embed_parent: isize,
) -> Result<isize, WindowError> {
    let mtm = MainThreadMarker::new().ok_or(WindowError::NotMainThread)?;
    let state = Rc::new(WindowState::new(options, events, ticks));
    let hh = header_points();
    let content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(f64::from(size.width), f64::from(size.height) + hh));
    let mut style = NSWindowStyleMask::Borderless;
    if state.resizable {
        style |= NSWindowStyleMask::Resizable;
    }
    let window: Retained<PluginWindow> = {
        let this = mtm.alloc::<PluginWindow>().set_ivars(());
        // SAFETY: NSWindow's designated initialiser, on the main thread.
        unsafe {
            msg_send![super(this), initWithContentRect: content, styleMask: style, backing: NSBackingStoreType::Buffered, defer: false]
        }
    };
    let handle = Retained::as_ptr(&window) as isize;
    // SAFETY: we keep our own reference and close the window ourselves (`destroy_window`); a
    // window released by its own `close` would be freed under that reference.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(&options.title));
    window.setHasShadow(true);
    window.setOpaque(true);
    window.setBackgroundColor(Some(&NSColor::blackColor()));
    window.setMovableByWindowBackground(false);
    window.setLevel(NSFloatingWindowLevel);
    window.setHidesOnDeactivate(true);
    window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenAuxiliary);
    let min = state.min_size;
    window.setContentMinSize(NSSize::new(f64::from(min.width), f64::from(min.height) + hh));

    let ivars = || ViewIvars { handle: Cell::new(handle) };
    let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    // SAFETY (the three initialisers): NSView's and NSObject's designated initialisers.
    let header: Retained<HeaderView> = unsafe { msg_send![super(mtm.alloc::<HeaderView>().set_ivars(ivars())), initWithFrame: zero] };
    let embed: Retained<EmbedView> = unsafe { msg_send![super(mtm.alloc::<EmbedView>().set_ivars(())), initWithFrame: zero] };
    let delegate: Retained<Delegate> = unsafe { msg_send![super(mtm.alloc::<Delegate>().set_ivars(ivars())), init] };

    let tracking = {
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: designated initialiser; the owner (the header) outlives the area it owns.
        unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), zero, options, Some(&header), None) }
    };
    header.addTrackingArea(&tracking);
    let Some(root) = window.contentView() else {
        return Err(WindowError::Platform { what: "the window has no content view".into() });
    };
    root.addSubview(&header);
    root.addSubview(&embed);
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

    let block = RcBlock::new(move |_timer: NonNull<NSTimer>| guard("a tick", || tick(handle)));
    // SAFETY: a repeating timer whose block only looks the window up; added to the main loop
    // below, invalidated in `destroy_window`.
    let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(f64::from(PUMP_INTERVAL_MS) / 1000.0, true, &block) };
    // SAFETY: the main run loop, on the main thread; the mode is a valid global.
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };

    let m = Rc::new(Mac { window, header, embed, delegate, timer, state, placed: Cell::new(false), scroll: Cell::new(0.0) });
    m.state.embed.set(Retained::as_ptr(&m.embed) as isize);
    WINDOWS.with(|w| w.borrow_mut().insert(handle, Rc::clone(&m)));
    layout(&m);
    Ok(handle)
}

/// The view plugins attach to (`IPlugView::attached(NSView*, kPlatformTypeNSView)`).
pub(crate) fn embed_handle(handle: isize) -> isize {
    mac(handle).map_or(0, |m| Retained::as_ptr(&m.embed) as isize)
}

pub(crate) fn destroy_window(handle: isize) {
    let Some(m) = WINDOWS.with(|w| w.borrow_mut().remove(&handle)) else { return };
    m.timer.invalidate();
    m.window.setDelegate(None);
    // a plugin that forgot `removed()` must not draw into a window being torn down
    let views = m.embed.subviews();
    for i in 0..views.count() {
        views.objectAtIndex(i).removeFromSuperview();
    }
    m.window.orderOut(None);
    m.window.close();
    crate::keys::set_keys_to_plugin(m.state.tag, false);
    crate::keys::release_window(m.state.tag);
    let _ = &m.delegate;
}

pub(crate) fn show_window(handle: isize) {
    let Some(m) = mac(handle) else { return };
    if !m.placed.replace(true) {
        // the first window centred, the next ones cascading from it
        let from = CASCADE.with(Cell::get);
        if from.is_none() {
            m.window.center();
        }
        let next = m.window.cascadeTopLeftFromPoint(from.unwrap_or(NSPoint::new(0.0, 0.0)));
        CASCADE.with(|c| c.set(Some(next)));
    }
    m.window.makeKeyAndOrderFront(None);
}

/// Hide the window (it stays open, its plugin keeps running).
pub(crate) fn hide_window(handle: isize) {
    if let Some(m) = mac(handle) {
        m.window.orderOut(None);
    }
}

/// The primary screen's height in points: AppKit's screen origin is its bottom-left corner.
fn primary_height(window: &NSWindow) -> f64 {
    let mtm = MainThreadMarker::from(window);
    NSScreen::screens(mtm).firstObject().map_or(0.0, |s| s.frame().size.height)
}

/// The backing scale of the screen that physical point (`x`, `y`) is on: each screen's points
/// times its own scale, as tao reports positions on it. `None` off every screen.
fn scale_at(window: &NSWindow, x: f64, y: f64) -> Option<f64> {
    let mtm = MainThreadMarker::from(window);
    let screens = NSScreen::screens(mtm);
    let primary = primary_height(window);
    (0..screens.count()).map(|i| screens.objectAtIndex(i)).find_map(|s| {
        let f = s.frame();
        let scale = s.backingScaleFactor().max(1.0);
        let left = f.origin.x * scale;
        let top = (primary - (f.origin.y + f.size.height)) * scale;
        let inside = x >= left && x < left + f.size.width * scale && y >= top && y < top + f.size.height * scale;
        inside.then_some(scale)
    })
}

/// Put the window's top-left corner at (`x`, `y`) on screen (Tauri's physical coordinates),
/// converted with the scale of the screen it lands on, not the one the editor is leaving.
pub(crate) fn move_window(handle: isize, x: i32, y: i32) {
    let Some(m) = mac(handle) else { return };
    let scale = scale_at(&m.window, f64::from(x), f64::from(y)).unwrap_or_else(|| m.window.backingScaleFactor().max(1.0));
    let top_left = NSPoint::new(f64::from(x) / scale, primary_height(&m.window) - f64::from(y) / scale);
    m.window.setFrameTopLeftPoint(top_left);
    m.placed.set(true);
}

/// The window on screen: (x, y, width, height) in Tauri's physical coordinates.
pub(crate) fn outer_rect(handle: isize) -> Option<(i32, i32, i32, i32)> {
    let m = mac(handle)?;
    let f = m.window.frame();
    let scale = m.window.backingScaleFactor().max(1.0);
    let top = primary_height(&m.window) - (f.origin.y + f.size.height);
    let px = |v: f64| (v * scale).round() as i32;
    Some((px(f.origin.x), px(top), px(f.size.width), px(f.size.height)))
}

/// A floating window cannot dock the app's settings panel (X11 embedding only,
/// for now): the app flips its own window instead.
pub(crate) fn set_flipped(_handle: isize, _on: bool, _host: u32) -> Option<crate::service::Flip> {
    None
}

/// Docking is an X11-embedding thing: a floating window has nowhere to dock.
pub(crate) fn set_docked(_handle: isize, _docked: bool) -> Option<bool> {
    None
}

pub(crate) fn tag_of(handle: isize) -> Option<u64> {
    mac(handle).map(|m| m.state.tag)
}

/// Change what the header shows (`f`) and repaint it.
pub(crate) fn refresh_header(handle: isize, f: &dyn Fn(&WindowState)) {
    if let Some(m) = mac(handle) {
        f(&m.state);
        m.header.setNeedsDisplay(true);
    }
}

/// Pinned: stays visible (and floating) while another app is active. Unpinned: floats over
/// Synkopa's windows only while Synkopa is the active app.
pub(crate) fn set_always_on_top(handle: isize, pinned: bool) {
    let Some(m) = mac(handle) else { return };
    m.state.set_pinned_state(pinned);
    m.window.setHidesOnDeactivate(!pinned);
    m.header.setNeedsDisplay(true);
}

pub(crate) fn request_close(handle: isize) {
    if let Some(m) = mac(handle) {
        m.state.post(WindowEvent::Closed);
        m.state.run_tick();
    }
}

pub(crate) fn set_tick_handler(handle: isize, handler: Option<Rc<dyn Fn()>>) {
    if let Some(m) = mac(handle) {
        *m.state.tick.borrow_mut() = handler;
    }
}

/// Always 100 %: sizes are points and plugins read the Retina scale themselves (module docs).
pub(crate) fn dpi(_handle: isize) -> u32 {
    96
}

pub(crate) fn has_child_window(handle: isize) -> Result<bool, WindowError> {
    Ok(mac(handle).is_some_and(|m| m.embed.subviews().count() > 0))
}

pub(crate) fn embedded_size(handle: isize) -> Result<Option<WindowSize>, WindowError> {
    Ok(mac(handle).and_then(|m| m.embed.subviews().firstObject()).map(|v| points(v.frame().size)))
}

pub(crate) fn client_size(id: WindowId, handle: isize) -> Result<WindowSize, WindowError> {
    let m = mac(handle).ok_or(WindowError::Closed(id))?;
    Ok(points(m.embed.frame().size))
}

/// Resize so the plugin's area is exactly `size` (points), keeping the top-left corner.
pub(crate) fn set_client_size(id: WindowId, handle: isize, size: WindowSize) -> Result<(), WindowError> {
    let m = mac(handle).ok_or(WindowError::Closed(id))?;
    let content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(f64::from(size.width), f64::from(size.height) + header_points()));
    let mut frame = m.window.frameRectForContentRect(content);
    let old = m.window.frame();
    frame.origin = NSPoint::new(old.origin.x, old.origin.y + old.size.height - frame.size.height);
    // `windowDidResize:` lays the views out and reports the size
    m.window.setFrame_display(frame, true);
    Ok(())
}

fn points(size: NSSize) -> WindowSize {
    WindowSize::new(size.width.max(0.0).round() as u32, size.height.max(0.0).round() as u32)
}

// ---------------------------------------------------------------------------
// What the classes do
// ---------------------------------------------------------------------------

/// Header on top, the plugin's area below it, and the new size reported.
fn layout(m: &Mac) {
    let Some(root) = m.window.contentView() else { return };
    let b = root.bounds();
    let hh = header_points().min(b.size.height);
    let below = (b.size.height - hh).max(0.0);
    m.header.setFrame(NSRect::new(NSPoint::new(0.0, below), NSSize::new(b.size.width, hh)));
    m.embed.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(b.size.width, below)));
    m.header.setNeedsDisplay(true);
    m.state.post(WindowEvent::Resized(points(NSSize::new(b.size.width, below))));
}

fn tick(handle: isize) {
    let Some(m) = mac(handle) else { return };
    m.state.ticks.fetch_add(1, Ordering::Relaxed);
    // may destroy this window: `m` keeps everything alive until it returns
    m.state.run_tick();
}

/// Draw the header at the screen's backing scale into the view's bounds.
fn draw_header(view: &HeaderView) {
    let Some(m) = mac(view.ivars().handle.get()) else { return };
    let bounds = view.bounds();
    let scale = m.window.backingScaleFactor().max(1.0) as f32;
    let w = ((bounds.size.width as f32) * scale).round().max(1.0) as u32;
    let h = header::height(scale).max(1);
    let mut px = vec![0_u32; (w * h) as usize];
    m.state.header.borrow().render(&mut Canvas { px: &mut px, width: w, height: h }, scale);
    let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
    let Some(provider) = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&bytes))) else { return };
    let space = CGColorSpace::new_device_rgb();
    // 0x00RRGGBB words, little-endian: B, G, R, unused
    let info = CGBitmapInfo(CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::NoneSkipFirst.0);
    // SAFETY: `bytes` holds `w * h` 32-bit pixels, `bytes_per_row` = 4 * w; no decode array.
    let image = unsafe {
        CGImage::new(
            w as usize,
            h as usize,
            8,
            32,
            4 * w as usize,
            space.as_deref(),
            info,
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    };
    let Some(context) = NSGraphicsContext::currentContext() else { return };
    let cg: Retained<CGContext> = context.CGContext();
    CGContext::draw_image(Some(&cg), bounds, image.as_deref());
}

/// The header's width (points) and a point of `event` in its top-down coordinates.
/// Where `event` is on the header, in the backing pixels the header is drawn in, and that scale:
/// the shared header logic then hit-tests what was drawn, and places menus in screen pixels.
fn header_point(view: &HeaderView, event: &NSEvent) -> (u32, i32, i32, f32) {
    let p = view.convertPoint_fromView(event.locationInWindow(), None);
    let b = view.bounds();
    let scale = view.window().map_or(1.0, |w| w.backingScaleFactor().max(1.0));
    let px = |v: f64| (v * scale).floor() as i32;
    ((b.size.width.max(0.0) * scale).round() as u32, px(p.x), px(b.size.height - p.y), scale as f32)
}

/// Command counts as Ctrl, as everywhere in the app's UI.
fn mods_of(flags: NSEventModifierFlags) -> crate::Mods {
    crate::Mods {
        shift: flags.contains(NSEventModifierFlags::Shift),
        ctrl: flags.contains(NSEventModifierFlags::Command) || flags.contains(NSEventModifierFlags::Control),
        alt: flags.contains(NSEventModifierFlags::Option),
        meta: false,
    }
}

fn press(view: &HeaderView, event: &NSEvent, button: Button) {
    let Some(m) = mac(view.ivars().handle.get()) else { return };
    let (w, x, y, scale) = header_point(view, event);
    // may run the app's handlers
    let action = m.state.pointer_down(w, x, y, scale, button, mods_of(event.modifierFlags()));
    m.header.setNeedsDisplay(true);
    if action == PressAction::Move {
        // AppKit's own move loop: it returns when the button goes up
        m.window.performWindowDragWithEvent(event);
    }
    // `Capture` needs nothing: AppKit sends the drags and the release to this view
}

fn moved(view: &HeaderView, event: &NSEvent) {
    let Some(m) = mac(view.ivars().handle.get()) else { return };
    let (w, x, y, scale) = header_point(view, event);
    if m.state.pointer_move(w, x, y, scale, mods_of(event.modifierFlags())) {
        m.header.setNeedsDisplay(true);
    }
}

fn left(view: &HeaderView) {
    let Some(m) = mac(view.ivars().handle.get()) else { return };
    // a held press keeps its part lit
    if !m.state.pressing() {
        let pressed = m.state.header.borrow().pressed;
        if m.state.set_header_state(None, pressed) {
            m.header.setNeedsDisplay(true);
        }
    }
}

fn release(view: &HeaderView, event: &NSEvent) {
    let handle = view.ivars().handle.get();
    let Some(m) = mac(handle) else { return };
    let (w, x, y, scale) = header_point(view, event);
    // both in screen pixels: the insert list opens under the box on a Retina screen too
    let origin = outer_rect(handle).map_or((0, 0), |(x, y, _, _)| (x, y));
    let clicked = m.state.pointer_up(w, x, y, scale, origin);
    m.header.setNeedsDisplay(true);
    if clicked == Some(Part::Pin) {
        // the toggle already happened in `header_click`: apply it
        set_always_on_top(handle, m.state.pinned());
    }
}

fn wheel(view: &HeaderView, event: &NSEvent) {
    let Some(m) = mac(view.ivars().handle.get()) else { return };
    // up = away from the user, whatever "natural scrolling" says
    let mut dy = event.scrollingDeltaY();
    if event.isDirectionInvertedFromDevice() {
        dy = -dy;
    }
    let steps = if event.hasPreciseScrollingDeltas() {
        // a trackpad: one step per few points of travel, not one per event
        let total = m.scroll.get() + dy;
        let steps = (total / PRECISE_SCROLL_STEP).trunc();
        m.scroll.set(total - steps * PRECISE_SCROLL_STEP);
        steps as i32
    } else {
        dy.signum() as i32
    };
    let (w, x, y, scale) = header_point(view, event);
    let fine = event.modifierFlags().contains(NSEventModifierFlags::Shift);
    let mut repaint = false;
    for _ in 0..steps.unsigned_abs().min(20) {
        repaint |= m.state.wheel(w, x, y, scale, steps > 0, fine);
    }
    if repaint {
        m.header.setNeedsDisplay(true);
    }
}

/// A key event about to reach the window: `true` when Synkopa takes it ([`crate::keys`]).
fn route_key(handle: isize, event: &NSEvent) -> bool {
    let down = match event.r#type() {
        NSEventType::KeyDown => true,
        NSEventType::KeyUp => false,
        _ => return false,
    };
    let Some(m) = mac(handle) else { return false };
    let Some((code, key)) = crate::keys::code_for_mac_keycode(event.keyCode()) else { return false };
    let repeat = down && event.isARepeat();
    crate::keys::on_key(m.state.tag, code, key, down, repeat, mods_of(event.modifierFlags()))
}

/// Drive AppKit where no Tauri loop does: tests and the editor probe. See [`crate::probe`].
pub(crate) mod probe {
    use std::time::{Duration, Instant};

    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSString};

    use super::{header_points, Mac, WINDOWS};
    use crate::WindowError;

    fn app() -> Result<Retained<NSApplication>, WindowError> {
        Ok(NSApplication::sharedApplication(MainThreadMarker::new().ok_or(WindowError::NotMainThread)?))
    }

    pub fn prepare() -> Result<(), WindowError> {
        let app = app()?;
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();
        #[allow(deprecated)] // `activate` needs macOS 14; the runners and users may be older
        app.activateIgnoringOtherApps(true);
        Ok(())
    }

    pub fn pump(duration: Duration) {
        let Ok(app) = app() else { return };
        let end = Instant::now() + duration;
        while Instant::now() < end {
            let until = NSDate::dateWithTimeIntervalSinceNow(0.005);
            // SAFETY: the main thread's queue; the mode is a valid global.
            let event =
                unsafe { app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true) };
            if let Some(event) = event {
                app.sendEvent(&event);
            }
        }
    }

    fn by_tag(tag: u64) -> Option<std::rc::Rc<Mac>> {
        WINDOWS.with(|w| w.borrow().values().find(|m| m.state.tag == tag).cloned())
    }

    pub fn window_number(tag: u64) -> Option<isize> {
        by_tag(tag).map(|m| m.window.windowNumber())
    }

    pub fn is_visible(tag: u64) -> bool {
        by_tag(tag).is_some_and(|m| m.window.isVisible())
    }

    pub fn hides_with_app(tag: u64) -> Option<bool> {
        by_tag(tag).map(|m| m.window.hidesOnDeactivate())
    }

    /// A mouse event at (`x`, `y`): window content points from the top-left (the header's top
    /// edge is y = 0, the plugin's area starts at the header's height).
    pub fn mouse(tag: u64, kind: super::super::probe::Mouse, x: f64, y: f64) -> bool {
        use super::super::probe::Mouse;
        let Some(m) = by_tag(tag) else { return false };
        let Some(root) = m.window.contentView() else { return false };
        let at = NSPoint::new(x, root.bounds().size.height - y);
        let ty = match kind {
            Mouse::Down => NSEventType::LeftMouseDown,
            Mouse::Drag => NSEventType::LeftMouseDragged,
            Mouse::Up => NSEventType::LeftMouseUp,
            Mouse::Move => NSEventType::MouseMoved,
        };
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            ty,
            at,
            NSEventModifierFlags::empty(),
            0.0,
            m.window.windowNumber(),
            None,
            0,
            1,
            if kind == Mouse::Up { 0.0 } else { 1.0 },
        );
        event.is_some_and(|e| {
            m.window.sendEvent(&e);
            true
        })
    }

    pub fn key(tag: u64, key_code: u16, chars: &str, down: bool) -> bool {
        let Some(m) = by_tag(tag) else { return false };
        let chars = NSString::from_str(chars);
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            if down { NSEventType::KeyDown } else { NSEventType::KeyUp },
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags::empty(),
            0.0,
            m.window.windowNumber(),
            None,
            &chars,
            &chars,
            false,
            key_code,
        );
        event.is_some_and(|e| {
            m.window.sendEvent(&e);
            true
        })
    }

    pub fn header_height() -> f64 {
        header_points()
    }

    pub fn backing_scale(tag: u64) -> Option<f64> {
        by_tag(tag).map(|m| m.window.backingScaleFactor())
    }

    /// The plugin's views under the embed view: class and frame per line, nested by indent.
    pub fn views(tag: u64) -> String {
        fn walk(view: &objc2_app_kit::NSView, depth: usize, out: &mut String) {
            let f = view.frame();
            let class = view.class().name().to_string_lossy().into_owned();
            out.push_str(&format!(
                "{:indent$}{class} {}x{} at ({}, {}){}
",
                "",
                f.size.width,
                f.size.height,
                f.origin.x,
                f.origin.y,
                if view.isHidden() { " hidden" } else { "" },
                indent = depth * 2
            ));
            let subs = view.subviews();
            for i in 0..subs.count() {
                walk(&subs.objectAtIndex(i), depth + 1, out);
            }
        }
        let mut out = String::new();
        if let Some(m) = by_tag(tag) {
            walk(&m.embed, 0, &mut out);
        }
        out
    }
}
