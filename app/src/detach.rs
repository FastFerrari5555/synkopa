//! Detached panels (FL Studio's "Detached" window option): the Channel Rack, the Piano roll or the
//! Mixer in a window of its own that can sit on another monitor.
//!
//! The UI opens one with `window.open("about:blank#<panel>", name, features)`. The new webview
//! shares the main webview's web process and starts at `about:blank` of the same origin, so the
//! main window's script renders the panel straight into it: one UI state, one store, no second app
//! to keep in sync. This module only creates that OS window and closes it again
//! (`close_detached`: a page's own `window.close()` only tears down the webview on Windows, the
//! window would stay). Anything else a page tries to open is refused (links go out through
//! `open_url`).
//!
//! Also here, the parts of a detached window the page cannot do itself: its zoom follows the
//! interface scale (`set_detached_zoom`), files dropped on it from the system reach the main
//! window's script as `detached-drop` events (the webview's own drop events only reach its own
//! page, which has no script), and it goes when the main window goes (`close_all`).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use serde_json::json;
use tauri::webview::{NewWindowFeatures, NewWindowResponse};
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, Runtime, Url, WebviewEvent, WebviewUrl, WebviewWindowBuilder};

static NEXT: AtomicU32 = AtomicU32::new(1);
/// The interface scale the main webview is zoomed to (f64 bits; 0 = never set, 100 %).
static ZOOM: AtomicU64 = AtomicU64::new(0);

/// The label prefix of every detached window.
const DETACHED: &str = "detached-";

/// The panels that can be detached (the UI's `PaneId`).
const PANELS: [&str; 3] = ["rack", "roll", "mix"];

/// The panel a `window.open` asks a window for: only the blank page of a known panel becomes one.
/// `plugtab-<id>` is an undocked plugin window's settings view — a bare window in the plugin
/// window's place, its header riding the top band; one per plugin window (`id`: its window tag).
fn panel_of(url: &Url) -> Option<String> {
    if url.scheme() != "about" || url.path() != "blank" || url.query().is_some() {
        return None;
    }
    let f = url.fragment()?;
    if let Some(id) = f.strip_prefix("plugtab-") {
        return id.parse::<u64>().ok().map(|_| f.to_string());
    }
    PANELS.into_iter().find(|p| *p == f).map(String::from)
}

/// The window label of plugin window `tag`'s undocked settings view (one at a time, so a fixed
/// label: the app repositions and closes it by it).
pub fn plugtab_label(tag: u64) -> String {
    format!("{DETACHED}plugtab-{tag}")
}

/// The label prefix of a panel's windows (a counter follows: a window being destroyed still holds its label).
fn label_prefix(panel: &str) -> String {
    format!("{DETACHED}{panel}-")
}

/// Close a detached panel's window (the UI closes the panel or brings it back into the main window).
#[tauri::command]
pub fn close_detached(app: AppHandle, id: String) {
    let prefix = label_prefix(&id);
    let exact = format!("{DETACHED}{id}");
    for (label, w) in app.webview_windows() {
        if label.starts_with(&prefix) || label == exact {
            let _ = w.destroy();
        }
    }
}

/// The settings window's X11 window — an undocked plugin window's header stand-in
/// lives in it while flipped, so the pair is one OS window (0: no such window or not on X11 —
/// the same `owner_xid` the plugin windows' embed parent comes from).
#[cfg(target_os = "linux")]
pub fn plugtab_xid(app: &AppHandle, tag: u64) -> u32 {
    app.get_webview_window(&plugtab_label(tag)).and_then(|w| crate::plugin_loop::owner_xid(&w)).map(|x| x as u32).unwrap_or(0)
}

/// Plugin-window embedding is X11-only — a settings window that hosts a plugin
/// window's header exists only there.
#[cfg(not(target_os = "linux"))]
pub fn plugtab_xid(_app: &AppHandle, _tag: u64) -> u32 {
    0
}

/// The plugin window `tag` on the screen (device pixels) — the rect its settings-view
/// window takes: the webview hands a new window no size or place on Linux (wry's
/// features are empty there), so the window gets them here, before it shows.
fn plugtab_rect(app: &AppHandle, tag: u64) -> Option<(i32, i32, i32, i32)> {
    let state = app.try_state::<std::sync::Arc<crate::App>>()?;
    if let Some(r) = state.plugins.remote_handle(tag) {
        return r.window_rect(tag).ok().flatten();
    }
    app.try_state::<wave_plugin_windows::Service>()?.window_rect(tag)
}

/// The settings-view window just built takes the plugin window's place (x11
/// `set_flipped`: the header's stand-in joins it, the plugin window hides): attach it
/// the moment it exists — its XID is surely realized here, where a lookup after
/// `window.open` returns could still race the window's creation. `false`: nowhere to
/// attach — it stays a bare window then.
#[cfg(target_os = "linux")]
fn attach_plugtab(app: &AppHandle, tag: u64, window: &tauri::WebviewWindow) -> bool {
    let Some(host) = crate::plugin_loop::owner_xid(window).map(|x| x as u32) else { return false };
    // `try_state`, not `state`: this runs in webkit's create trampoline — a panic
    // there cannot unwind and takes the process with it
    let Some(state) = app.try_state::<std::sync::Arc<crate::App>>() else { return false };
    if let Some(r) = state.plugins.remote_handle(tag) {
        return r.set_flipped(tag, true, host).ok().flatten().is_some();
    }
    app.try_state::<wave_plugin_windows::Service>().and_then(|s| s.set_flipped(tag, true, host).ok().flatten()).is_some()
}

/// Plugin windows exist on X11 only.
#[cfg(not(target_os = "linux"))]
fn attach_plugtab(_app: &AppHandle, _tag: u64, _window: &tauri::WebviewWindow) -> bool {
    false
}

/// The interface scale (View ▸ UI scale) for the detached windows: the main webview zooms itself,
/// these follow, now and when they open.
#[tauri::command]
pub fn set_detached_zoom(app: AppHandle, zoom: f64) -> Result<(), String> {
    if !(0.25..=5.0).contains(&zoom) {
        return Err(format!("invalid zoom {zoom}"));
    }
    ZOOM.store(zoom.to_bits(), Ordering::Relaxed);
    for (label, w) in app.webview_windows() {
        if label.starts_with(DETACHED) {
            let _ = w.set_zoom(zoom);
        }
    }
    Ok(())
}
fn zoom() -> Option<f64> {
    let z = f64::from_bits(ZOOM.load(Ordering::Relaxed));
    (z > 0.0).then_some(z)
}

/// Close every detached window (the main window is gone: on macOS they are not owned by it and would stay).
pub fn close_all<R: Runtime>(app: &AppHandle<R>) {
    for (label, w) in app.webview_windows() {
        if label.starts_with(DETACHED) {
            let _ = w.destroy();
        }
    }
}

/// A monitor's area in logical px (its physical rect over its scale factor).
#[derive(Clone, Copy, Debug)]
struct Screen {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
/// Whether a window whose client area starts at `x, y` (logical) and is `w` wide can be grabbed:
/// a strip of its top (where the title bar is) lies on some monitor. A remembered place on a
/// monitor that is gone now (unplugged, another layout) is not.
fn reachable(x: f64, y: f64, w: f64, screens: &[Screen]) -> bool {
    const STRIP: f64 = 24.0;
    let need = w.clamp(1.0, 80.0);
    screens.iter().any(|s| {
        let ix = (x + w).min(s.x + s.w) - x.max(s.x);
        // the strip from a title bar's height above the client corner to just below it
        let iy = (y + STRIP).min(s.y + s.h) - (y - STRIP).max(s.y);
        ix >= need && iy >= STRIP
    })
}
fn screens<R: Runtime>(app: &AppHandle<R>) -> Vec<Screen> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let (p, z, k) = (m.position(), m.size(), m.scale_factor().max(0.1));
            Screen { x: p.x as f64 / k, y: p.y as f64 / k, w: z.width as f64 / k, h: z.height as f64 / k }
        })
        .collect()
}

/// The `on_new_window` handler of the main webview.
pub fn new_window(app: &AppHandle, url: Url, features: NewWindowFeatures) -> NewWindowResponse<tauri::Wry> {
    let Some(panel) = panel_of(&url) else {
        log::warn!("refused to open a window for {url}");
        return NewWindowResponse::Deny;
    };
    let plugtab = panel.starts_with("plugtab-");
    // a plugtab's label is fixed (the plugin window's tag): the app repositions and
    // closes it by name; a panel's gets a counter (its predecessor may still be dying)
    let label = if plugtab {
        plugtab_label(panel[8..].parse().unwrap_or(0))
    } else {
        format!("{}{}", label_prefix(&panel), NEXT.fetch_add(1, Ordering::Relaxed))
    };
    // the page's own corner on screen (`screenX` / `screenY` of the window it remembers): the
    // window goes where that corner lands, so it reopens exactly where it was instead of
    // drifting by its frame each time
    let page_at = features.position();
    let width = features.size().map_or(400.0, |s| s.width);
    let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .window_features(features)
        .title("Synkopa")
        .min_inner_size(360.0, 220.0)
        .background_color(tauri::window::Color(14, 16, 19, 255))
        .on_document_title_changed(|w, title| {
            let _ = w.set_title(&title);
        });
    // a settings view's window is a bare panel: no frame of its own (the plugin window's
    // header in its top band is the title bar), no taskbar entry, and exactly the plugin
    // window's rect (min = max: the window manager offers no resize)
    let builder = if plugtab {
        let scale = app.get_webview_window("main").and_then(|m| m.scale_factor().ok()).filter(|s| *s > 0.0).unwrap_or(1.0);
        let builder = builder.decorations(false).skip_taskbar(true);
        match plugtab_rect(app, panel[8..].parse().unwrap_or(0)) {
            Some((x, y, w, h)) => {
                let l = |v: i32| f64::from(v) / scale;
                builder.position(l(x), l(y)).inner_size(l(w), l(h)).min_inner_size(l(w), l(h)).max_inner_size(l(w), l(h))
            }
            None => builder.min_inner_size(120.0, 40.0),
        }
    } else {
        builder
    };
    // Windows / Linux: owned by the main window, so it minimizes and restores with it and stays
    // in front of it on the same monitor. Not on macOS, where a child window is dragged along
    // with its parent and could not be left on another screen.
    #[cfg(not(target_os = "macos"))]
    let builder = match app.get_webview_window("main") {
        Some(main) => match builder.parent(&main) {
            Ok(b) => b,
            Err(e) => {
                log::warn!("detached window without owner: {e}");
                return NewWindowResponse::Deny;
            }
        },
        None => builder,
    };
    match builder.build() {
        Ok(window) => {
            // a plugtab takes the plugin window's place the moment it exists (it was
            // built at that window's rect): no remembered corner to go to
            if plugtab {
                attach_plugtab(app, panel[8..].parse().unwrap_or(0), &window);
            }
            if let (Some(p), false) = (page_at, plugtab) {
                let monitors = screens(app);
                // no monitor list (an odd platform): trust the place rather than move it
                if monitors.is_empty() || reachable(p.x, p.y, width, &monitors) {
                    place_page_corner(&window, p);
                } else {
                    center_on_main(app, &window);
                }
            }
            if let Some(z) = zoom() {
                let _ = window.set_zoom(z);
            }
            let (to, panel, label) = (app.clone(), panel, label.clone());
            window.on_webview_event(move |e| {
                let WebviewEvent::DragDrop(d) = e else { return };
                // CSS px of the page: physical px over the monitor's scale and the page's zoom
                let scale = to.get_webview_window(&label).and_then(|w| w.scale_factor().ok()).unwrap_or(1.0);
                let _ = to.emit_to("main", "detached-drop", drop_payload(&panel, d, scale * zoom().unwrap_or(1.0)));
            });
            NewWindowResponse::Create { window }
        }
        Err(e) => {
            log::warn!("could not open a detached window: {e}");
            NewWindowResponse::Deny
        }
    }
}

/// A system drop on a detached window, for the main window's script (`backend.ts` `onOsDrop`):
/// the panel, what happened and where, in the page's CSS px (`px_per_css`: physical px per CSS px).
fn drop_payload(panel: &str, d: &DragDropEvent, px_per_css: f64) -> serde_json::Value {
    let k = if px_per_css > 0.0 { px_per_css } else { 1.0 };
    let paths = |p: &[std::path::PathBuf]| p.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let at = |p: &tauri::PhysicalPosition<f64>| (p.x / k, p.y / k);
    match d {
        DragDropEvent::Enter { paths: p, position } => {
            let (x, y) = at(position);
            json!({"panel": panel, "type": "enter", "paths": paths(p), "x": x, "y": y})
        }
        DragDropEvent::Over { position } => {
            let (x, y) = at(position);
            json!({"panel": panel, "type": "over", "paths": [], "x": x, "y": y})
        }
        DragDropEvent::Drop { paths: p, position } => {
            let (x, y) = at(position);
            json!({"panel": panel, "type": "drop", "paths": paths(p), "x": x, "y": y})
        }
        _ => json!({"panel": panel, "type": "leave", "paths": [], "x": 0.0, "y": 0.0}),
    }
}

/// Centre `window` on the main window's monitor (its remembered place is on no monitor now).
fn center_on_main<R: Runtime>(app: &AppHandle<R>, window: &tauri::WebviewWindow<R>) {
    let monitor =
        app.get_webview_window("main").and_then(|m| m.current_monitor().ok().flatten()).or_else(|| app.primary_monitor().ok().flatten());
    let (Some(m), Ok(size)) = (monitor, window.outer_size()) else {
        let _ = window.center();
        return;
    };
    let (p, z) = (m.position(), m.size());
    let x = p.x + (z.width as i32 - size.width as i32).max(0) / 2;
    let y = p.y + (z.height as i32 - size.height as i32).max(0) / 2;
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

/// Move `window` so its client area's corner (what the page reads as `screenX` / `screenY`) is at `p`.
fn place_page_corner<R: Runtime>(window: &tauri::WebviewWindow<R>, p: tauri::LogicalPosition<f64>) {
    let (Ok(inner), Ok(outer), Ok(scale)) = (window.inner_position(), window.outer_position(), window.scale_factor()) else {
        return;
    };
    let want = p.to_physical::<i32>(scale);
    let at = tauri::PhysicalPosition::new(want.x - (inner.x - outer.x), want.y - (inner.y - outer.y));
    if at != outer {
        let _ = window.set_position(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_panels_blank_page_opens_a_window() {
        let p = |s: &str| panel_of(&Url::parse(s).unwrap());
        assert_eq!(p("about:blank#rack").as_deref(), Some("rack"));
        assert_eq!(p("about:blank#roll").as_deref(), Some("roll"));
        assert_eq!(p("about:blank#mix").as_deref(), Some("mix"));
        assert_eq!(p("about:blank#plugtab-1010").as_deref(), Some("plugtab-1010"));
        assert_eq!(p("about:blank#plugtab-x"), None);
        assert_eq!(p("about:blank#plugtab-"), None);
        assert_eq!(p("about:blank"), None);
        assert_eq!(p("about:blank#x"), None);
        assert_eq!(p("about:blank?a=1#mix"), None);
        assert_eq!(p("https://example.com/#mix"), None);
        assert_eq!(p("http://tauri.localhost/index.html#rack"), None);
    }

    #[test]
    fn a_place_off_every_monitor_is_not_reachable() {
        let one = [Screen { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }];
        assert!(reachable(100.0, 100.0, 900.0, &one));
        // mostly off the right edge, but its title bar's left end is still on screen
        assert!(reachable(1800.0, 300.0, 900.0, &one));
        // a second monitor that was unplugged
        assert!(!reachable(2100.0, 140.0, 900.0, &one));
        // a minimized window's parking place
        assert!(!reachable(-32000.0, -32000.0, 900.0, &one));
        // below the bottom edge: the title bar cannot be grabbed
        assert!(!reachable(100.0, 1100.0, 900.0, &one));
        // left of the screen with only a sliver showing
        assert!(!reachable(-890.0, 100.0, 900.0, &one));
        // on the second monitor while it is there (left of the primary, at another height)
        let two = [one[0], Screen { x: -1280.0, y: -200.0, w: 1280.0, h: 1024.0 }];
        assert!(reachable(-1200.0, -100.0, 900.0, &two));
        assert!(!reachable(-1200.0, -100.0, 900.0, &one));
    }

    #[test]
    fn a_system_drop_names_its_panel_and_files() {
        let pos = tauri::PhysicalPosition::new(300.0, 450.0);
        // 150 % monitor scale: the page's CSS px are 1.5 physical px
        let v = drop_payload("rack", &DragDropEvent::Drop { paths: vec!["C:/a/kick.wav".into()], position: pos }, 1.5);
        assert_eq!(v, json!({"panel": "rack", "type": "drop", "paths": ["C:/a/kick.wav"], "x": 200.0, "y": 300.0}));
        assert_eq!(drop_payload("mix", &DragDropEvent::Over { position: pos }, 1.0)["type"], "over");
        assert_eq!(drop_payload("mix", &DragDropEvent::Leave, 1.0)["type"], "leave");
    }

    #[test]
    fn labels_of_one_panel_do_not_match_another() {
        assert!(!format!("{}7", label_prefix("rack")).starts_with(&label_prefix("roll")));
        assert!(format!("{}12", label_prefix("mix")).starts_with(&label_prefix("mix")));
    }
}
