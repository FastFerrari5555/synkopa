//! The app's strip in a plugin window's header (FL Studio's wrapper): an instrument channel's
//! LED, pan, volume and mixer box, an effect's mix knob. The header only reports what the user
//! does (`plugin-chan`); the UI commits it as project ops (one undo step per gesture) and pushes
//! the values back (`plugin_header_state`), so automation, undo and edits elsewhere show live.
//!
//! Also the gear's flip between the plugin's window and Synkopa's settings window for the same
//! channel: the UI hides the plugin's window and opens its own where it was
//! (`plugin_editor_rect`, `plugin_editor_show`), and the reverse.
//!
//! Coordinates the UI sees are the main window's client area in logical pixels (CSS pixels at
//! 100 % zoom); the plugin windows live in screen device pixels.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use wave_plugin_windows::{ChanEvent, Ctl, InsertView, KnobView, Service, Strip};

/// A strip as the UI sends it (`plugin_header_state`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StripDto {
    #[serde(default)]
    pub led: Option<bool>,
    #[serde(default)]
    pub knobs: Vec<KnobDto>,
    #[serde(default)]
    pub insert: Option<InsertDto>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KnobDto {
    /// `pan`, `vol` or `mix`.
    pub ctl: String,
    pub label: String,
    pub pos: f32,
    #[serde(default)]
    pub zero: f32,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InsertDto {
    pub label: String,
    #[serde(default)]
    pub auto: bool,
}

impl StripDto {
    /// What the header draws. Unknown knobs are left out (a newer UI, an older header).
    pub fn into_strip(self) -> Strip {
        let finite = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
        Strip {
            led: self.led,
            knobs: self
                .knobs
                .into_iter()
                .filter_map(|k| {
                    Some(KnobView {
                        ctl: Ctl::parse(&k.ctl)?,
                        label: k.label,
                        pos: finite(k.pos, 0.0),
                        zero: finite(k.zero, 0.0),
                        text: k.text,
                    })
                })
                .collect(),
            insert: self.insert.map(|b| InsertView { label: b.label, auto: b.auto }),
        }
    }
}

/// A rectangle in the main window's client area, logical pixels.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The main window's client area on screen: its top-left corner (device pixels), its scale,
/// and its size in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MainArea {
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub w: f64,
    pub h: f64,
}

impl MainArea {
    pub fn of(h: &AppHandle) -> Option<Self> {
        let w = h.get_webview_window("main")?;
        let at = w.inner_position().ok()?;
        let scale = w.scale_factor().ok().filter(|s| *s > 0.0)?;
        let size = w.inner_size().ok()?;
        Some(Self { x: at.x, y: at.y, scale, w: f64::from(size.width) / scale, h: f64::from(size.height) / scale })
    }

    /// A screen rectangle (device pixels) in the main window's logical client coordinates.
    pub fn to_logical(self, x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect {
            x: f64::from(x - self.x) / self.scale,
            y: f64::from(y - self.y) / self.scale,
            w: f64::from(w) / self.scale,
            h: f64::from(h) / self.scale,
        }
    }

    /// A logical client point on the screen (device pixels).
    pub fn to_screen(self, x: f64, y: f64) -> (i32, i32) {
        (self.x + (x * self.scale).round() as i32, self.y + (y * self.scale).round() as i32)
    }
}

/// `plugin-chan`'s payload for what the strip of the window tagged `id` reported. `main`: the
/// main window's area (the insert list's place); `window`: the plugin window on screen.
pub fn chan_payload(id: u64, e: &ChanEvent, main: Option<MainArea>, window: Option<(i32, i32, i32, i32)>) -> Value {
    match *e {
        ChanEvent::Knob { ctl, phase, value } => json!({ "id": id, "what": ctl.as_str(), "phase": phase.as_str(), "value": value }),
        ChanEvent::Mute => json!({ "id": id, "what": "mute" }),
        ChanEvent::Solo => json!({ "id": id, "what": "solo" }),
        ChanEvent::InsertStep { phase, steps } => json!({ "id": id, "what": "insertStep", "phase": phase.as_str(), "value": steps }),
        ChanEvent::InsertShow => json!({ "id": id, "what": "insertShow" }),
        ChanEvent::InsertMenu { at } => {
            let (anchor, win) = match main {
                Some(m) => {
                    (Some(m.to_logical(at[0], at[1], at[2] - at[0], at[3] - at[1])), window.map(|(x, y, w, h)| m.to_logical(x, y, w, h)))
                }
                None => (None, None),
            };
            json!({ "id": id, "what": "insertMenu", "box": anchor, "window": win, "view": main.map(|m| json!({ "w": m.w, "h": m.h })) })
        }
    }
}

/// Run `f` on the UI thread (where the plugin windows live) and wait for its answer.
pub fn on_ui<T: Send + 'static>(h: &AppHandle, f: impl FnOnce(&AppHandle) -> T + Send + 'static) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let a = h.clone();
    h.run_on_main_thread(move || {
        let _ = tx.send(f(&a));
    })
    .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())
}

/// What the plugin window rect command answers: the window in the main window's logical client
/// coordinates, and that area's logical size (the UI's zoom is `innerWidth / view.w`).
pub fn editor_rect(h: &AppHandle, id: u64) -> Result<Option<Value>, String> {
    on_ui(h, move |a| {
        let main = MainArea::of(a)?;
        let (x, y, w, hh) = a.state::<Service>().window_rect(id)?;
        Some(json!({ "rect": main.to_logical(x, y, w, hh), "view": { "w": main.w, "h": main.h } }))
    })
}

/// Show (`visible`) or hide the plugin window of `id`, its top-left corner first moved to `at`
/// (the main window's logical client coordinates). Whether such a window is open.
pub fn editor_show(h: &AppHandle, id: u64, visible: bool, at: Option<(f64, f64)>) -> Result<bool, String> {
    on_ui(h, move |a| {
        let screen = at.and_then(|(x, y)| Some(MainArea::of(a)?.to_screen(x, y)));
        a.state::<Service>().set_visible(id, visible, screen).map_err(|e| e.to_string())
    })?
}

/// The strip the plugin window of `id` shows (`None`: none).
pub fn set_state(h: &AppHandle, id: u64, strip: Option<StripDto>) -> Result<(), String> {
    on_ui(h, move |a| a.state::<Service>().set_strip(id, strip.map(StripDto::into_strip)).map_err(|e| e.to_string()))?
}

/// Flip the plugin window of `id` to its settings view (`true`) or back (`false`):
/// the frame collapses to its header and the UI's settings panel docks at the
/// returned `rect` (logical client coordinates). `None` when it cannot flip — the
/// UI falls back to its own window flip.
/// The `plugin_editor_flip` answer: `rect` is the settings panel's place — for a docked
/// window, the frame's whole rect in logical client coordinates (the UI covers it with
/// a DOM window of its own, title bar and all); for an undocked one (`screen`), the
/// window's own rect in logical screen coordinates — its settings view is a window of
/// exactly that size (detach.rs places it), the header's stand-in over its top `hh` —
/// device pixels: the view converts with its own pixel ratio.
pub fn flip_reply(main: &MainArea, rect: (i32, i32, i32, i32), frame: (i32, i32, i32, i32), docked: bool, hh: i32) -> Value {
    if docked {
        json!({ "rect": main.to_logical(rect.0, rect.1, rect.2, rect.3), "view": { "w": main.w, "h": main.h } })
    } else {
        let r = |v: i32| f64::from(v) / main.scale;
        json!({ "screen": true, "rect": { "x": r(frame.0), "y": r(frame.1), "w": r(frame.2), "h": r(frame.3) }, "hh": hh, "view": { "w": main.w, "h": main.h } })
    }
}

pub fn editor_flip(h: &AppHandle, id: u64, flipped: bool) -> Result<Option<Value>, String> {
    on_ui(h, move |a| {
        let main = MainArea::of(a)?;
        // the settings window the frame slips into — a GTK call, so on the GTK thread
        let host = crate::detach::plugtab_xid(a, id);
        let f = a.state::<Service>().set_flipped(id, flipped, host).ok()??;
        Some(flip_reply(&main, f.rect, f.frame, f.docked, f.hh))
    })
}

/// Move the plugin window of `id` so its top-left corner sits at (`x`, `y`)
/// (the main window's logical client coordinates). A flipped docked window's
/// DOM panel drags itself like every floating panel and tells the hidden frame
/// where it went — the frame reappears there on unflip.
pub fn editor_move(h: &AppHandle, id: u64, x: f64, y: f64) -> Result<bool, String> {
    on_ui(h, move |a| {
        let at = MainArea::of(a).ok_or_else(|| "no main window".to_string())?.to_screen(x, y);
        a.state::<Service>().move_window(id, at.0, at.1).map_err(|e| e.to_string())
    })?
}

/// Dock the plugin window of `id` inside the main window (`true`) or float it
/// on its own (`false`) — the DOM panel's float button while flipped.
pub fn editor_dock(h: &AppHandle, id: u64, docked: bool) -> Result<bool, String> {
    on_ui(h, move |a| a.state::<Service>().set_docked(id, docked).map(|d| d.unwrap_or(false)).map_err(|e| e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use wave_plugin_windows::Phase;

    #[test]
    fn the_strip_comes_from_the_uis_json_and_drops_what_it_does_not_know() {
        let dto: StripDto = serde_json::from_value(json!({
            "led": true,
            "knobs": [
                { "ctl": "pan", "label": "PAN", "pos": 0.25, "zero": 0.5, "text": "50L" },
                { "ctl": "vol", "label": "VOL", "pos": 7.0, "text": "+5.6 dB" },
                { "ctl": "pitch", "label": "PITCH", "pos": 0.6, "zero": 0.5, "text": "+2" },
                { "ctl": "detune", "label": "DET", "pos": 0.5, "text": "0" }
            ],
            "insert": { "label": "M" }
        }))
        .unwrap();
        let s = dto.into_strip();
        assert_eq!(s.led, Some(true));
        assert_eq!(s.knobs.len(), 3, "an unknown knob is left out");
        assert_eq!((s.knobs[0].ctl, s.knobs[0].pos, s.knobs[0].zero), (Ctl::Pan, 0.25, 0.5));
        assert_eq!(s.knobs[2].ctl, Ctl::Pitch);
        assert_eq!((s.knobs[1].pos, s.knobs[1].zero), (1.0, 0.0), "clamped, the arc from the left by default");
        assert_eq!(s.insert, Some(InsertView { label: "M".into(), auto: false }));
        // an effect: its mix knob alone
        let fx: StripDto =
            serde_json::from_value(json!({ "knobs": [{ "ctl": "mix", "label": "MIX", "pos": 1, "text": "100%" }] })).unwrap();
        let s = fx.into_strip();
        assert_eq!((s.led, s.insert, s.knobs[0].ctl), (None, None, Ctl::Mix));
    }

    #[test]
    fn strip_events_reach_the_ui_in_the_shape_it_expects() {
        let knob = chan_payload(7, &ChanEvent::Knob { ctl: Ctl::Vol, phase: Phase::Move, value: 0.5 }, None, None);
        assert_eq!(knob, json!({ "id": 7, "what": "vol", "phase": "move", "value": 0.5 }));
        let reset = chan_payload(7, &ChanEvent::Knob { ctl: Ctl::Pan, phase: Phase::Reset, value: 0.0 }, None, None);
        assert_eq!(reset["phase"], "reset");
        assert_eq!(chan_payload(7, &ChanEvent::Mute, None, None), json!({ "id": 7, "what": "mute" }));
        assert_eq!(chan_payload(7, &ChanEvent::Solo, None, None)["what"], "solo");
        assert_eq!(
            chan_payload(7, &ChanEvent::InsertStep { phase: Phase::Wheel, steps: -1 }, None, None),
            json!({ "id": 7, "what": "insertStep", "phase": "wheel", "value": -1 })
        );
        assert_eq!(chan_payload(7, &ChanEvent::InsertShow, None, None)["what"], "insertShow");
        // the list goes where the box is, in the main window's logical coordinates
        let main = MainArea { x: 100, y: 50, scale: 1.5, w: 1200.0, h: 800.0 };
        let menu = chan_payload(7, &ChanEvent::InsertMenu { at: [700, 80, 742, 110] }, Some(main), Some((400, 50, 600, 330)));
        assert_eq!(menu["what"], "insertMenu");
        assert_eq!(menu["box"], json!({ "x": 400.0, "y": 20.0, "w": 28.0, "h": 20.0 }));
        assert_eq!(menu["window"], json!({ "x": 200.0, "y": 0.0, "w": 400.0, "h": 220.0 }));
        assert_eq!(menu["view"], json!({ "w": 1200.0, "h": 800.0 }));
        assert_eq!(chan_payload(7, &ChanEvent::InsertMenu { at: [0, 0, 1, 1] }, None, None)["box"], Value::Null);
    }

    #[test]
    fn logical_and_screen_coordinates_round_trip() {
        let main = MainArea { x: -1920, y: 30, scale: 1.25, w: 1536.0, h: 800.0 };
        let r = main.to_logical(-1420, 280, 500, 250);
        assert_eq!(r, Rect { x: 400.0, y: 200.0, w: 400.0, h: 200.0 });
        assert_eq!(main.to_screen(r.x, r.y), (-1420, 280));
    }
}
