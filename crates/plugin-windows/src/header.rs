//! Synkopa's header above a plugin's own interface (FL Studio's wrapper bar): the window's name,
//! the app's strip for it (an instrument channel's LED, pan, volume and mixer box; an effect's
//! mix knob; [`Strip`]), a gear that opens Synkopa's settings for the plugin, and a close
//! button. The OS frame is off; the header is the title bar (drag it to move the window).
//!
//! Drawn in software into a `0x00RRGGBB` pixel buffer, identical on every platform: Win32
//! blits it with `StretchDIBits`, X11 with `PutImage`. Text is Geist (the app's UI font,
//! SIL OFL, `fonts/`), rasterised by `fontdue`.

use std::sync::OnceLock;

/// Header height at 100 %, in pixels.
pub const HEIGHT: f32 = 42.0;
/// Width of each button at 100 %.
const BUTTON_W: f32 = 38.0;
/// Text size at 100 %.
const TEXT_PX: f32 = 13.0;
const PAD: f32 = 12.0;

// Synkopa's dark theme (ui/src/styles.css)
const BG: u32 = 0x171b21; // --bg5
const RULE: u32 = 0x0a0c0f; // --bg0
const FG: u32 = 0xd5dae2; // --fg
const FG_DIM: u32 = 0x7d8592; // --fg4
const ICON: u32 = 0x9aa2ad; // --fg3
const ICON_HI: u32 = 0xf2f4f7; // --fg-hi
const HOVER: u32 = 0x252b34; // --line
const CLOSE_HOVER: u32 = 0xe05263; // --red
const ACCENT: u32 = 0x4f8ef7; // --blue
                              // the strip (ui/src/styles.css `.knob.hd`, `.rkled`, `.cins.hd`)
const KNOB_TRACK: u32 = 0x3c4452; // --line3
const KNOB_PTR: u32 = 0xf4f6f9; // --fg-hi
const PAN: u32 = 0xb18cf5; // --pan
const LABEL: u32 = 0x7d8592; // --fg4
const VALUE: u32 = 0xf2f4f7; // --fg-hi
const LED_ON: u32 = 0x4ec08a; // --green
const LED_OFF: u32 = 0x2f343d; // --fg5 at 30 % over --bg1
const BOX_BG: u32 = 0x111318; // --bg1
const BOX_LINE: u32 = 0x2a303b; // --line
const BOX_LINE_HI: u32 = 0x4a5362; // between --line3 and --fg6: the hovered box
const BOX_FG: u32 = 0x8fb6ff; // --blue-hi

// the strip's geometry at 100 %
const LED_W: f32 = 20.0;
const KNOB_DIAL: f32 = 28.0;
/// A knob with its label and value beside the dial (`.knob.hd`).
const KNOB_W: f32 = 88.0;
/// A knob without them, in a narrow window.
const KNOB_COMPACT_W: f32 = 32.0;
const BOX_MIN_W: f32 = 34.0;
const BOX_H: f32 = 26.0;
const STRIP_GAP: f32 = 6.0;
/// Room the title keeps before the strip gives way.
const TITLE_MIN: f32 = 48.0;
/// Text sizes of the strip at 100 %.
const LABEL_PX: f32 = 10.0;
const VALUE_PX: f32 = 11.5;
const BOX_PX: f32 = 12.0;

/// A part of the header under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Moves the window.
    Drag,
    /// The plugin view's tab: back to the plugin's own interface when the window
    /// is flipped to the settings view (lit while the plugin is shown).
    Plugin,
    /// The settings view's tab: Synkopa's settings for this plugin (lit while the
    /// window is flipped to them).
    Settings,
    /// Docks the window inside the app's or floats it as its own OS-level window
    /// (the icon's arrow points southwest docked, northwest undocked; lit while
    /// undocked). Only where the backend can reparent it (X11 embedded windows).
    Dock,
    /// Pins the window on top of the app's (a plugin the user tweaks while the
    /// arrangement plays stays in sight).
    Pin,
    /// Sends every key to the plugin instead of letting Synkopa answer its keys first
    /// (FL Studio's "Typing keyboard priority"; [`crate::keys`]). Lit while on.
    Keys,
    Close,
    /// The channel's LED: lit = audible. Click mutes / unmutes, right-click (or Ctrl+click) solos.
    Led,
    /// A knob of the strip.
    Knob(Ctl),
    /// The mixer box: the insert the channel plays into.
    Insert,
}

impl Part {
    /// A part of the app's strip, not one of the window's own buttons.
    pub fn is_strip(self) -> bool {
        matches!(self, Part::Led | Part::Knob(_) | Part::Insert)
    }
}

/// A knob in the header's strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ctl {
    Pan,
    Vol,
    /// An effect's dry / wet.
    Mix,
    /// A channel's transpose in semitones.
    Pitch,
}

impl Ctl {
    /// Its name in what the app hears and says (`plugin-chan`'s `what`, the strip's `ctl`).
    pub fn as_str(self) -> &'static str {
        match self {
            Ctl::Pan => "pan",
            Ctl::Vol => "vol",
            Ctl::Mix => "mix",
            Ctl::Pitch => "pitch",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pan" => Ctl::Pan,
            "vol" => Ctl::Vol,
            "mix" => Ctl::Mix,
            "pitch" => Ctl::Pitch,
            _ => return None,
        })
    }

    fn color(self) -> u32 {
        match self {
            Ctl::Pan | Ctl::Pitch => PAN,
            Ctl::Vol | Ctl::Mix => ACCENT,
        }
    }
}

/// A knob as the app shows it: the label and value text come from the app (its language, its
/// units); `pos` is the normalised position 0..1 and `zero` where its arc starts (0.5 for pan).
#[derive(Debug, Clone, PartialEq)]
pub struct KnobView {
    pub ctl: Ctl,
    pub label: String,
    pub pos: f32,
    pub zero: f32,
    pub text: String,
}

/// The mixer box: the insert's number ("M" for the master, "—" for "follows the clip's track").
#[derive(Debug, Clone, PartialEq)]
pub struct InsertView {
    pub label: String,
    /// The channel has no insert of its own (drawn dimmer).
    pub auto: bool,
}

/// The app's controls for the plugin's channel or effect, right of the title (FL's wrapper):
/// what the app last pushed ([`crate::Service::set_strip`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Strip {
    /// The channel's LED (`Some(lit)`); effects have none.
    pub led: Option<bool>,
    pub knobs: Vec<KnobView>,
    pub insert: Option<InsertView>,
}

/// Whether headers carry the keyboard button: only where the backend routes keys
/// ([`crate::keys`]; Windows and macOS). Elsewhere it would be a button that does nothing.
pub const KEYS_BUTTON: bool = cfg!(any(windows, target_os = "macos"));

/// What the header shows. `hover` / `pressed` are the part under the pointer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub title: String,
    pub subtitle: String,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    /// Whether the window is pinned on top of the app's: the pin is lit.
    pub pinned: bool,
    /// Whether the window is flipped to Synkopa's settings view: the gear is lit
    /// and the plugin-view icon clicks back (the plugin icon is lit otherwise).
    pub flipped: bool,
    /// Whether the dock button is drawn (and hit) at all: only where the backend
    /// can reparent the window between the app's and the root (X11 embedded
    /// windows — a window that floats either way gains nothing from it).
    pub dockable: bool,
    /// Whether the window lives inside the app's (`true`) or as its own OS-level
    /// window (`false`): the dock button's arrow and lit state.
    pub docked: bool,
    /// The window's tag: the keyboard button is lit while [`crate::keys::keys_to_plugin`].
    pub tag: u64,
    /// Whether the keyboard button is drawn (and hit) at all ([`KEYS_BUTTON`]).
    pub keys_button: bool,
    /// The app's strip, once the app gave one.
    pub strip: Option<Strip>,
}

/// Where the header's parts are, device pixels: `parts` are `(part, x0, x1)` spans across the
/// full height; the title runs up to `title_end`.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub parts: Vec<(Part, i32, i32)>,
    pub title_end: i32,
    /// The knobs are drawn without their label and value (a narrow window).
    pub compact: bool,
}

impl Layout {
    pub fn span(&self, part: Part) -> Option<(i32, i32)> {
        self.parts.iter().find(|(p, ..)| *p == part).map(|&(_, a, b)| (a, b))
    }
}

/// Header height in device pixels at `scale`.
pub fn height(scale: f32) -> u32 {
    (HEIGHT * scale.max(0.5)).round() as u32
}

/// The part of a `width`-pixel header without a strip at (`x`, `y`), device pixels;
/// `keys_button`: the header carries the keyboard button (left of the pin).
pub fn hit(width: u32, x: i32, y: i32, scale: f32, keys_button: bool) -> Option<Part> {
    Header { keys_button, ..Header::default() }.hit(width, x, y, scale)
}

/// The mixer box's height and top edge in a header `h` pixels tall (the rule excluded).
pub fn box_rows(h: i32, scale: f32) -> (i32, i32) {
    let bh = (BOX_H * scale.max(0.5)).round() as i32;
    (((h - 1 - bh) as f32 / 2.0).round() as i32, bh)
}

impl Header {
    /// Where everything goes in a `width`-pixel header at `scale`.
    pub fn layout(&self, width: u32, scale: f32) -> Layout {
        let s = scale.max(0.5);
        let px = |v: f32| (v * s).round() as i32;
        let bw = px(BUTTON_W);
        let right = width as i32;
        // right to left: close, pin, keys, dock, gear, the plugin view — the view
        // tabs and the dock sit together, the window's own controls outermost
        let mut side = vec![Part::Close, Part::Pin];
        if self.keys_button {
            side.push(Part::Keys);
        }
        if self.dockable {
            side.push(Part::Dock);
        }
        side.extend([Part::Settings, Part::Plugin]);
        let mut parts: Vec<(Part, i32, i32)> =
            side.iter().enumerate().map(|(i, &p)| (p, right - (i as i32 + 1) * bw, right - i as i32 * bw)).collect();
        let buttons = parts.iter().map(|p| p.1).min().unwrap_or(right);
        let mut title_end = buttons - px(PAD);
        let mut compact = false;
        if let Some(strip) = &self.strip {
            let box_w = strip.insert.as_ref().map(|b| px(BOX_MIN_W).max((text_width(&b.label, BOX_PX * s) + 10.0 * s).ceil() as i32));
            let widths = |compact: bool| {
                let mut w: Vec<(Part, i32)> = Vec::new();
                if strip.led.is_some() {
                    w.push((Part::Led, px(LED_W)));
                }
                for k in &strip.knobs {
                    // a long label (TRANSPOSE vs PAN) widens its cell rather than cropping
                    let wide = px(4.0 + KNOB_DIAL + 6.0 + 2.0) + (text_width(&k.label, LABEL_PX * s)).ceil() as i32;
                    w.push((Part::Knob(k.ctl), if compact { px(KNOB_COMPACT_W) } else { px(KNOB_W).max(wide) }));
                }
                if let Some(bw) = box_w {
                    w.push((Part::Insert, bw));
                }
                w
            };
            let total = |w: &[(Part, i32)]| w.iter().map(|p| p.1).sum::<i32>() + px(STRIP_GAP) * (w.len() as i32 - 1).max(0);
            // leftwards from the buttons: a gap, the strip, a gap, at least a short title
            let room = buttons - 2 * px(PAD) - px(TITLE_MIN);
            let full = widths(false);
            let chosen = if total(&full) <= room {
                Some(full)
            } else {
                let small = widths(true);
                compact = total(&small) <= room;
                compact.then_some(small)
            };
            if let Some(w) = chosen.filter(|w| !w.is_empty()) {
                let mut x = buttons - px(PAD) - total(&w);
                title_end = x - px(PAD);
                for (part, pw) in w {
                    parts.push((part, x, x + pw));
                    x += pw + px(STRIP_GAP);
                }
            }
        }
        Layout { parts, title_end, compact }
    }

    /// The part at (`x`, `y`) of a `width`-pixel header, device pixels.
    pub fn hit(&self, width: u32, x: i32, y: i32, scale: f32) -> Option<Part> {
        let h = height(scale) as i32;
        if y < 0 || y >= h || x < 0 || x >= width as i32 {
            return None;
        }
        let layout = self.layout(width, scale);
        Some(layout.parts.iter().find(|(_, a, b)| x >= *a && x < *b).map_or(Part::Drag, |p| p.0))
    }

    /// The strip's knob `ctl`.
    pub fn knob(&self, ctl: Ctl) -> Option<&KnobView> {
        self.strip.as_ref()?.knobs.iter().find(|k| k.ctl == ctl)
    }

    /// Show `pos` on the knob `ctl` at once (the app's own value follows when it answers).
    pub fn set_knob_pos(&mut self, ctl: Ctl, pos: f32) {
        if let Some(k) = self.strip.as_mut().and_then(|s| s.knobs.iter_mut().find(|k| k.ctl == ctl)) {
            k.pos = pos.clamp(0.0, 1.0);
        }
    }
}

struct Fonts {
    main: fontdue::Font,
    ext: fontdue::Font,
}

fn fonts() -> &'static Fonts {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    FONTS.get_or_init(|| {
        let load =
            |bytes: &[u8]| fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).expect("the bundled Geist font parses");
        Fonts { main: load(include_bytes!("../fonts/Geist-Medium.ttf")), ext: load(include_bytes!("../fonts/Geist-Medium-LatinExt.ttf")) }
    })
}

/// The font that has `c`, and the character to draw (`?` when neither has it).
fn font_for(c: char) -> (&'static fontdue::Font, char) {
    let f = fonts();
    if f.main.lookup_glyph_index(c) != 0 {
        (&f.main, c)
    } else if f.ext.lookup_glyph_index(c) != 0 {
        (&f.ext, c)
    } else {
        (&f.main, '?')
    }
}

fn advance(c: char, px: f32) -> f32 {
    let (font, c) = font_for(c);
    font.metrics(c, px).advance_width
}

fn text_width(s: &str, px: f32) -> f32 {
    s.chars().map(|c| advance(c, px)).sum()
}

/// `s` cut to `max` pixels with an ellipsis (empty when not even that fits).
pub fn fit(s: &str, px: f32, max: f32) -> String {
    if text_width(s, px) <= max {
        return s.to_owned();
    }
    let dots = advance('…', px);
    let mut out = String::new();
    let mut w = 0.0;
    for c in s.chars() {
        let a = advance(c, px);
        if w + a + dots > max {
            break;
        }
        w += a;
        out.push(c);
    }
    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}…")
    }
}

/// A `width` x `height` image to draw into.
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub width: u32,
    pub height: u32,
}

impl Canvas<'_> {
    fn blend(&mut self, x: i32, y: i32, color: u32, alpha: f32) {
        if alpha <= 0.0 || x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let i = (y as u32 * self.width + x as u32) as usize;
        let a = alpha.min(1.0);
        let mix = |shift: u32| {
            let d = ((self.px[i] >> shift) & 0xff) as f32;
            let s = ((color >> shift) & 0xff) as f32;
            ((d + (s - d) * a).round() as u32) << shift
        };
        self.px[i] = mix(16) | mix(8) | mix(0);
    }

    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        for y in y0.max(0)..y1.min(self.height as i32) {
            for x in x0.max(0)..x1.min(self.width as i32) {
                self.px[(y as u32 * self.width + x as u32) as usize] = color;
            }
        }
    }

    /// Text with its baseline at `y`, from `x`.
    fn text(&mut self, s: &str, x: f32, baseline: f32, px: f32, color: u32) {
        let mut pen = x.round();
        for c in s.chars() {
            let (font, c) = font_for(c);
            let (m, bitmap) = font.rasterize(c, px);
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
            for row in 0..m.height {
                for col in 0..m.width {
                    let a = bitmap[row * m.width + col] as f32 / 255.0;
                    self.blend(gx + col as i32, gy + row as i32, color, a);
                }
            }
            pen += m.advance_width;
        }
    }

    /// Coverage-sampled shape: `inside(x, y)` in pixel coordinates, 4x4 samples per pixel.
    fn shape(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32, inside: impl Fn(f32, f32) -> bool) {
        for y in y0..y1 {
            for x in x0..x1 {
                let mut n = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        if inside(x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0) {
                            n += 1;
                        }
                    }
                }
                self.blend(x, y, color, n as f32 / 16.0);
            }
        }
    }

    /// A rectangle with corners rounded by `r`, filled.
    fn round_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, color: u32) {
        self.shape(x0.floor() as i32, y0.floor() as i32, x1.ceil() as i32, y1.ceil() as i32, color, |x, y| {
            if x < x0 || x > x1 || y < y0 || y > y1 {
                return false;
            }
            let cx = x.clamp(x0 + r, x1 - r);
            let cy = y.clamp(y0 + r, y1 - r);
            (x - cx).powi(2) + (y - cy).powi(2) <= r * r
        });
    }

    /// An arc of a knob: radius `r`, stroke `th`, round ends, from `a0` to `a1` degrees
    /// clockwise from straight up.
    #[allow(clippy::too_many_arguments)]
    fn arc(&mut self, cx: f32, cy: f32, r: f32, th: f32, a0: f32, a1: f32, color: u32) {
        let end = |a: f32| {
            let t = a.to_radians();
            (cx + r * t.sin(), cy - r * t.cos())
        };
        let (e0, e1) = (end(a0), end(a1));
        let half = th / 2.0;
        let reach = (r + th).ceil() as i32 + 1;
        self.shape(cx as i32 - reach, cy as i32 - reach, cx as i32 + reach + 1, cy as i32 + reach + 1, color, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let d = (dx * dx + dy * dy).sqrt();
            let near = |p: (f32, f32)| (x - p.0).powi(2) + (y - p.1).powi(2) <= half * half;
            if near(e0) || near(e1) {
                return true;
            }
            if (d - r).abs() > half {
                return false;
            }
            let a = dx.atan2(-dy).to_degrees();
            a >= a0 && a <= a1
        });
    }
}

/// A play triangle pointing right: the plugin view's glyph (back to the plugin).
fn play(c: &mut Canvas, cx: f32, cy: f32, s: f32, color: u32) {
    let (hw, hh) = (4.8 * s, 5.8 * s);
    let r = hh.ceil() as i32 + 1;
    c.shape(cx as i32 - r, cy as i32 - r, cx as i32 + r + 1, cy as i32 + r + 1, color, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        dx >= -hw && dx <= hw && dy.abs() <= hh * (hw - dx) / (2.0 * hw)
    });
}

fn gear(c: &mut Canvas, cx: f32, cy: f32, s: f32, color: u32) {
    let (outer, body, hole, teeth) = (6.6 * s, 4.9 * s, 2.0 * s, 8.0);
    let r = outer.ceil() as i32 + 1;
    c.shape(cx as i32 - r, cy as i32 - r, cx as i32 + r + 1, cy as i32 + r + 1, color, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        let d = (dx * dx + dy * dy).sqrt();
        if d < hole {
            return false;
        }
        if d <= body {
            return true;
        }
        if d > outer {
            return false;
        }
        // a tooth: within half a tooth's angular width of its centre line
        let a = dy.atan2(dx) * teeth / std::f32::consts::TAU;
        let frac = (a - a.round()).abs();
        frac < 0.22
    });
}

fn cross(c: &mut Canvas, cx: f32, cy: f32, s: f32, color: u32) {
    let (half, th) = (4.2 * s, 0.75 * s);
    let r = half.ceil() as i32 + 2;
    c.shape(cx as i32 - r, cy as i32 - r, cx as i32 + r + 1, cy as i32 + r + 1, color, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        if dx.abs() > half + th || dy.abs() > half + th {
            return false;
        }
        let d1 = (dx - dy).abs() / std::f32::consts::SQRT_2;
        let d2 = (dx + dy).abs() / std::f32::consts::SQRT_2;
        d1.min(d2) <= th
    });
}

/// A pushpin pointing down: head, collar, taper, needle (the pin button's glyph).
fn pin(c: &mut Canvas, cx: f32, cy: f32, s: f32, color: u32) {
    let (head, th) = (2.5 * s, 0.7 * s);
    let r = (5.0 * s).ceil() as i32 + 1;
    c.shape(cx as i32 - r, cy as i32 - r, cx as i32 + r + 1, cy as i32 + r + 1, color, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        // the head: a disc sitting above the centre line
        if dy <= -0.5 * s {
            return (dx * dx + (dy + 2.2 * s) * (dy + 2.2 * s)) <= head * head;
        }
        // the taper: from the collar's width down to the needle's
        if dy <= 3.1 * s {
            let t = (dy + 0.5 * s) / (3.6 * s);
            return dx.abs() <= 2.1 * s * (1.0 - t) + th * t;
        }
        // the needle
        dy <= 4.6 * s && dx.abs() <= 0.42 * s
    });
}

/// A window's frame outline with a diagonal arrow: the dock button's glyph. The
/// arrow points southwest (`docked` — into the app's window) or northwest
/// (undocked — out on its own).
fn dock(c: &mut Canvas, cx: f32, cy: f32, s: f32, docked: bool, color: u32) {
    let (hw, hh, th) = (5.6 * s, 4.4 * s, 0.9 * s);
    let r = (hw + 1.0).ceil() as i32 + 1;
    c.shape(cx as i32 - r, cy as i32 - r, cx as i32 + r + 1, cy as i32 + r + 1, color, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        if dx.abs() > hw || dy.abs() > hh {
            return false;
        }
        // the frame's outline (a window of its own)
        if dx.abs() >= hw - th || dy.abs() >= hh - th {
            return true;
        }
        // the arrow inside it, mirrored vertically for northwest
        let (ax, ay) = (dx, if docked { dy } else { -dy });
        // the shaft: the anti-diagonal from the centre toward the corner
        let shaft = (ax + ay).abs() <= 0.65 * s && ax >= -3.0 * s && ax <= -0.4 * s;
        // the head: an L at the arrow's tip (its corner is the pointing corner)
        let head = (ax + 3.0 * s).abs() <= 0.55 * s && ay >= 0.9 * s || (ay - 3.0 * s).abs() <= 0.55 * s && ax <= -0.9 * s;
        shaft || head
    });
}

/// A computer keyboard: an outlined body, two rows of keys and a space bar (the keyboard
/// button's glyph).
fn keyboard(c: &mut Canvas, cx: f32, cy: f32, s: f32, color: u32) {
    let (hw, hh, th) = (6.5 * s, 4.3 * s, 0.9 * s);
    let r = (hw + 1.0).ceil() as i32 + 1;
    c.shape(cx as i32 - r, cy as i32 - r, cx as i32 + r + 1, cy as i32 + r + 1, color, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        if dx.abs() > hw || dy.abs() > hh {
            return false;
        }
        // the outline
        if dx.abs() > hw - th || dy.abs() > hh - th {
            return true;
        }
        // the space bar
        if (dy - 1.9 * s).abs() <= 0.5 * s {
            return dx.abs() <= 2.6 * s;
        }
        // two rows of keys above it, the lower one offset by half a key
        for (row_y, offset, last) in [(-1.6, 0.0, 4.4), (0.15, 0.5, 3.9)] {
            if (dy - row_y * s).abs() <= 0.55 * s {
                let k = (dx + hw) / (2.0 * hw) * 5.0 - offset;
                return (k - k.round()).abs() > 0.22 && k > 0.6 && k < last;
            }
        }
        false
    });
}

/// A 28 px dial (`.knob.hd`): the track, the value arc from `zero` and the pointer.
fn dial(c: &mut Canvas, cx: f32, cy: f32, s: f32, k: &KnobView) {
    let stroke = 3.0 * s;
    let r = KNOB_DIAL * s / 2.0 - stroke / 2.0 - 1.5 * s;
    let angle = |t: f32| -135.0 + t.clamp(0.0, 1.0) * 270.0;
    c.arc(cx, cy, r, stroke, -135.0, 135.0, KNOB_TRACK);
    let (lo, hi) = (k.pos.min(k.zero), k.pos.max(k.zero));
    if hi - lo > 0.001 {
        c.arc(cx, cy, r, stroke, angle(lo), angle(hi), k.ctl.color());
    }
    // the pointer: from near the centre towards the arc
    let a = angle(k.pos).to_radians();
    let (sin, cos) = (a.sin(), a.cos());
    let (inner, outer, half) = (1.5 * s, r - 1.5 * s, 1.15 * s);
    let reach = r.ceil() as i32 + 1;
    c.shape(cx as i32 - reach, cy as i32 - reach, cx as i32 + reach + 1, cy as i32 + reach + 1, KNOB_PTR, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        // along the pointer and across it
        let along = dx * sin - dy * cos;
        let across = dx * cos + dy * sin;
        along >= inner && along <= outer && across.abs() <= half
    });
}

impl Header {
    /// Draw the header across the top `height(scale)` rows of `canvas`.
    pub fn render(&self, canvas: &mut Canvas, scale: f32) {
        let s = scale.max(0.5);
        let h = height(s) as i32;
        let w = canvas.width as i32;
        canvas.fill(0, 0, w, h, BG);
        canvas.fill(0, h - 1, w, h, RULE);
        let layout = self.layout(canvas.width, s);
        let state = |p: Part| (self.hover == Some(p), self.pressed == Some(p));
        let mid = (h - 1) as f32 / 2.0;
        let icon_s = s * 1.15;
        for &(part, x0, x1) in &layout.parts {
            let (hov, down) = state(part);
            let cx = (x0 + x1) as f32 / 2.0;
            let plain = if hov || down { ICON_HI } else { ICON };
            let button_bg = |canvas: &mut Canvas| {
                if hov || down {
                    canvas.fill(x0, 0, x1, h - 1, if down { ACCENT } else { HOVER });
                }
            };
            match part {
                Part::Close => {
                    if hov || down {
                        canvas.fill(x0, 0, x1, h - 1, CLOSE_HOVER);
                    }
                    cross(canvas, cx, mid, icon_s, plain);
                }
                // the view tabs: the active view's icon is lit — the plugin icon on the
                // plugin view, the gear while flipped to Synkopa's settings
                Part::Plugin => {
                    button_bg(canvas);
                    play(canvas, cx, mid, icon_s, if self.flipped { plain } else { ACCENT });
                }
                Part::Settings => {
                    button_bg(canvas);
                    gear(canvas, cx, mid, icon_s, if self.flipped { ACCENT } else { plain });
                }
                // lit while the window floats on its own (undocked)
                Part::Dock => {
                    button_bg(canvas);
                    dock(canvas, cx, mid, icon_s, self.docked, if self.docked { plain } else { ACCENT });
                }
                // lit while the window is pinned on top of the app's
                Part::Pin => {
                    button_bg(canvas);
                    pin(canvas, cx, mid, icon_s, if self.pinned { ACCENT } else { plain });
                }
                // lit while every key goes to the plugin
                Part::Keys => {
                    button_bg(canvas);
                    keyboard(canvas, cx, mid, icon_s, if crate::keys::keys_to_plugin(self.tag) { ACCENT } else { plain });
                }
                Part::Led => {
                    let lit = self.strip.as_ref().and_then(|st| st.led).unwrap_or(false);
                    if hov {
                        canvas.round_rect(x0 as f32, mid - 14.0 * s, x1 as f32, mid + 14.0 * s, 4.0 * s, HOVER);
                    }
                    let (lw, lh) = (8.0 * s, 16.0 * s);
                    if lit {
                        // the glow round a lit LED
                        canvas.round_rect(
                            cx - lw / 2.0 - 2.0 * s,
                            mid - lh / 2.0 - 2.0 * s,
                            cx + lw / 2.0 + 2.0 * s,
                            mid + lh / 2.0 + 2.0 * s,
                            4.0 * s,
                            0x24493a,
                        );
                    }
                    canvas.round_rect(
                        cx - lw / 2.0,
                        mid - lh / 2.0,
                        cx + lw / 2.0,
                        mid + lh / 2.0,
                        2.0 * s,
                        if lit { LED_ON } else { LED_OFF },
                    );
                }
                Part::Knob(ctl) => {
                    let Some(k) = self.knob(ctl) else { continue };
                    if hov {
                        canvas.round_rect(x0 as f32, mid - 16.0 * s, x1 as f32, mid + 16.0 * s, 5.0 * s, HOVER);
                    }
                    let pad = 4.0 * s;
                    let dcx = if layout.compact { cx } else { x0 as f32 + pad + KNOB_DIAL * s / 2.0 };
                    dial(canvas, dcx, mid, s, k);
                    if !layout.compact {
                        let tx = x0 as f32 + pad + (KNOB_DIAL + 6.0) * s;
                        let room = x1 as f32 - tx - 2.0 * s;
                        canvas.text(&fit(&k.label, LABEL_PX * s, room), tx, (mid - 2.0 * s).round(), LABEL_PX * s, LABEL);
                        canvas.text(&fit(&k.text, VALUE_PX * s, room), tx, (mid + 10.5 * s).round(), VALUE_PX * s, VALUE);
                    }
                }
                Part::Insert => {
                    let Some(b) = self.strip.as_ref().and_then(|st| st.insert.as_ref()) else { continue };
                    let (top, bh) = box_rows(h, s);
                    let (fx0, fy0, fx1, fy1) = (x0 as f32, top as f32, x1 as f32, (top + bh) as f32);
                    canvas.round_rect(fx0, fy0, fx1, fy1, 3.0 * s, if hov || down { BOX_LINE_HI } else { BOX_LINE });
                    canvas.round_rect(fx0 + s, fy0 + s, fx1 - s, fy1 - s, 2.0 * s, BOX_BG);
                    let px = BOX_PX * s;
                    let label = fit(&b.label, px, (x1 - x0) as f32 - 4.0 * s);
                    let tw = text_width(&label, px);
                    let color = if hov || down {
                        ICON_HI
                    } else if b.auto {
                        LABEL
                    } else {
                        BOX_FG
                    };
                    canvas.text(&label, cx - tw / 2.0, (mid + px * 0.36).round(), px, color);
                }
                Part::Drag => {}
            }
        }
        // title and subtitle
        let px = TEXT_PX * s;
        let baseline = (mid + px * 0.36).round();
        let room = layout.title_end as f32 - PAD * s;
        let title = fit(&self.title, px, room);
        let tw = text_width(&title, px);
        canvas.text(&title, PAD * s, baseline, px, FG);
        let gap = 8.0 * s;
        if !self.subtitle.is_empty() && title == self.title && room - tw - gap > 20.0 * s {
            let sub = fit(&self.subtitle, px, room - tw - gap);
            canvas.text(&sub, PAD * s + tw + gap, baseline, px, FG_DIM);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_header_is_split_into_drag_pin_settings_and_close() {
        assert_eq!(height(1.0), 42);
        assert_eq!(height(2.0), 84);
        assert_eq!(hit(400, 5, 5, 1.0, false), Some(Part::Drag));
        assert_eq!(hit(400, 399, 5, 1.0, false), Some(Part::Close));
        assert_eq!(hit(400, 362, 5, 1.0, false), Some(Part::Close));
        assert_eq!(hit(400, 361, 5, 1.0, false), Some(Part::Pin));
        assert_eq!(hit(400, 324, 41, 1.0, false), Some(Part::Pin));
        assert_eq!(hit(400, 323, 5, 1.0, false), Some(Part::Settings));
        assert_eq!(hit(400, 286, 5, 1.0, false), Some(Part::Settings));
        assert_eq!(hit(400, 285, 5, 1.0, false), Some(Part::Plugin));
        assert_eq!(hit(400, 248, 5, 1.0, false), Some(Part::Plugin));
        assert_eq!(hit(400, 247, 5, 1.0, false), Some(Part::Drag));
        assert_eq!(hit(400, 5, 42, 1.0, false), None, "below the header is the plugin");
        assert_eq!(hit(800, 723, 10, 2.0, false), Some(Part::Pin));
        assert_eq!(hit(800, 647, 10, 2.0, false), Some(Part::Settings));
    }

    #[test]
    fn the_dock_button_sits_between_the_gear_and_the_pin() {
        let header = Header { dockable: true, ..Header::default() };
        let l = header.layout(400, 1.0);
        let bw = BUTTON_W as i32;
        assert_eq!(l.span(Part::Dock), Some((400 - 3 * bw, 400 - 2 * bw)));
        assert_eq!(l.span(Part::Settings), Some((400 - 4 * bw, 400 - 3 * bw)), "the gear follows the view tab");
        assert_eq!(l.span(Part::Plugin), Some((400 - 5 * bw, 400 - 4 * bw)));
        assert_eq!(l.span(Part::Pin), Some((400 - 2 * bw, 400 - bw)));
        assert_eq!(header.hit(400, 400 - 3 * bw + 5, 5, 1.0), Some(Part::Dock));
        // without a backend that can reparent it there is no dock button at all
        assert_eq!(header.layout(400, 1.0).span(Part::Dock), Some((400 - 3 * bw, 400 - 2 * bw)));
        assert_eq!(Header::default().layout(400, 1.0).span(Part::Dock), None);
    }

    #[test]
    fn the_keyboard_button_sits_left_of_the_pin_where_keys_are_routed() {
        assert_eq!(hit(400, 323, 5, 1.0, true), Some(Part::Keys));
        assert_eq!(hit(400, 286, 5, 1.0, true), Some(Part::Keys));
        assert_eq!(hit(400, 285, 5, 1.0, true), Some(Part::Settings));
        assert_eq!(hit(400, 361, 5, 1.0, true), Some(Part::Pin));
        assert_eq!(hit(400, 247, 5, 1.0, true), Some(Part::Plugin), "the view tab sits left of the gear");
        assert_eq!(hit(800, 650, 10, 2.0, true), Some(Part::Pin));
    }

    #[test]
    fn the_keyboard_button_is_lit_while_keys_go_to_the_plugin() {
        let (w, s) = (360_u32, 1.0);
        let h = height(s);
        let tag = 0x5EED;
        let header = Header { title: "Kontakt".into(), tag, keys_button: true, ..Header::default() };
        let draw = || {
            let mut px = vec![BG; (w * h) as usize];
            header.render(&mut Canvas { px: &mut px, width: w, height: h }, s);
            px
        };
        let bw = BUTTON_W as u32;
        let lit = |px: &[u32]| (0..h).flat_map(|y| (w - 3 * bw..w - 2 * bw).map(move |x| (y * w + x) as usize)).any(|i| px[i] == ACCENT);
        crate::keys::set_keys_to_plugin(tag, false);
        let off = draw();
        assert!(
            (0..h).flat_map(|y| (w - 3 * bw..w - 2 * bw).map(move |x| (y * w + x) as usize)).any(|i| off[i] != BG),
            "the keyboard is drawn"
        );
        assert!(!lit(&off), "off: not lit");
        crate::keys::set_keys_to_plugin(tag, true);
        assert!(lit(&draw()), "on: lit in the accent colour");
        crate::keys::set_keys_to_plugin(tag, false);
    }

    #[test]
    fn long_names_are_cut_with_an_ellipsis() {
        assert_eq!(fit("Kick", 12.0, 500.0), "Kick");
        let cut = fit("A very long plugin name that cannot fit in the header", 12.0, 80.0);
        assert!(cut.ends_with('…') && cut.len() < 30, "{cut}");
        assert!(text_width(&cut, 12.0) <= 80.0);
        assert_eq!(fit("Name", 12.0, 2.0), "");
        assert_eq!(fit("Zażółć gęślą", 12.0, 500.0), "Zażółć gęślą", "Polish letters come from the latin-ext subset");
    }

    #[test]
    fn rendering_draws_the_name_and_the_icons() {
        let (w, s) = (360_u32, 1.0);
        let h = height(s);
        let bw = BUTTON_W as u32;
        let mut px = vec![0; (w * h) as usize];
        let mut header =
            Header { title: "Vitalium".into(), subtitle: "VST3".into(), hover: Some(Part::Settings), pinned: true, ..Header::default() };
        header.render(&mut Canvas { px: &mut px, width: w, height: h }, s);
        let region =
            |x0: u32, x1: u32| (0..h).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| px[(y * w + x) as usize] != BG).count();
        assert!(region(10, 80) > 40, "the title is drawn");
        assert!(region(w - 3 * bw, w - 2 * bw) > 100, "the hovered gear button is highlighted");
        assert!(region(w - 2 * bw, w - bw) > 10, "the pin is drawn");
        assert!(px.contains(&ACCENT), "the pinned pin is lit in the accent colour");
        assert!(region(w - bw, w) > 10, "the close cross is drawn");
        assert_eq!(px[((h - 1) * w + 5) as usize], RULE, "a rule under the header");
        assert!(px.iter().all(|p| p >> 24 == 0), "no alpha byte: Win32 and X11 read 0x00RRGGBB");
        // unpinned: the plugin view's icon is lit — the only accent left
        let mut px2 = vec![BG; (w * h) as usize];
        header.pinned = false;
        header.hover = None;
        header.render(&mut Canvas { px: &mut px2, width: w, height: h }, s);
        assert!(
            (0..h)
                .flat_map(|y| (0..w).map(move |x| (y * w + x) as usize))
                .all(|i| px2[i] != ACCENT || (w - 4 * bw..w - 3 * bw).contains(&(i as u32 % w))),
            "an unpinned window's only accent is the lit plugin icon"
        );
    }

    pub(crate) fn channel_strip() -> Strip {
        Strip {
            led: Some(true),
            knobs: vec![
                KnobView { ctl: Ctl::Pan, label: "PAN".into(), pos: 0.5, zero: 0.5, text: "C".into() },
                KnobView { ctl: Ctl::Vol, label: "VOL".into(), pos: 0.7937, zero: 0.0, text: "0.0 dB".into() },
            ],
            insert: Some(InsertView { label: "3".into(), auto: false }),
        }
    }

    #[test]
    fn an_instrument_strip_sits_left_of_the_buttons_in_fl_order() {
        let header = Header { title: "Vitalium".into(), keys_button: false, strip: Some(channel_strip()), ..Header::default() };
        let l = header.layout(600, 1.0);
        assert!(!l.compact);
        let (led, pan, vol, ins, plugin) = (
            l.span(Part::Led).unwrap(),
            l.span(Part::Knob(Ctl::Pan)).unwrap(),
            l.span(Part::Knob(Ctl::Vol)).unwrap(),
            l.span(Part::Insert).unwrap(),
            l.span(Part::Plugin).unwrap(),
        );
        // left to right: LED, pan, volume, mixer box, then the window's buttons
        assert!(led.1 <= pan.0 && pan.1 <= vol.0 && vol.1 <= ins.0 && ins.1 < plugin.0, "{l:?}");
        assert_eq!(plugin.0 - ins.1, 12, "a gap before the buttons");
        assert_eq!((led.1 - led.0, pan.1 - pan.0, vol.1 - vol.0), (20, 88, 88));
        assert!(ins.1 - ins.0 >= 34);
        assert!(l.title_end <= led.0 - 12, "the title stops before the strip");
        // hit testing follows the layout
        assert_eq!(header.hit(600, led.0 + 3, 21, 1.0), Some(Part::Led));
        assert_eq!(header.hit(600, pan.0 + 10, 21, 1.0), Some(Part::Knob(Ctl::Pan)));
        assert_eq!(header.hit(600, vol.1 - 1, 2, 1.0), Some(Part::Knob(Ctl::Vol)));
        assert_eq!(header.hit(600, ins.0, 38, 1.0), Some(Part::Insert));
        assert_eq!(header.hit(600, pan.1 + 1, 21, 1.0), Some(Part::Drag), "the gaps between parts move the window");
        assert_eq!(header.hit(600, 20, 21, 1.0), Some(Part::Drag), "the title moves the window");
        assert_eq!(header.hit(600, 599, 21, 1.0), Some(Part::Close), "the buttons do not move");
    }

    #[test]
    fn the_strip_scales_with_the_monitor_and_narrows_before_it_goes() {
        let header = Header { title: "Vitalium".into(), keys_button: true, strip: Some(channel_strip()), ..Header::default() };
        let one = header.layout(800, 1.0);
        let two = header.layout(1600, 2.0);
        let width = |l: &Layout, p: Part| l.span(p).map(|(a, b)| b - a);
        assert_eq!(width(&two, Part::Knob(Ctl::Vol)), width(&one, Part::Knob(Ctl::Vol)).map(|w| w * 2));
        assert_eq!(header.hit(1600, two.span(Part::Led).unwrap().0 + 4, 70, 2.0), Some(Part::Led));
        // a narrow window: dials without their text
        let narrow = header.layout(420, 1.0);
        assert!(narrow.compact, "{narrow:?}");
        assert_eq!(width(&narrow, Part::Knob(Ctl::Pan)), Some(32));
        // too narrow for even that: the strip goes, the buttons stay
        let tiny = header.layout(240, 1.0);
        assert_eq!(tiny.span(Part::Led), None);
        assert!(tiny.span(Part::Close).is_some() && tiny.span(Part::Keys).is_some());
    }

    #[test]
    fn an_effect_strip_is_its_mix_knob_alone() {
        let strip = Strip {
            led: None,
            knobs: vec![KnobView { ctl: Ctl::Mix, label: "MIX".into(), pos: 1.0, zero: 0.0, text: "100%".into() }],
            insert: None,
        };
        let header = Header { title: "Valhalla".into(), strip: Some(strip), ..Header::default() };
        let l = header.layout(400, 1.0);
        assert_eq!(l.parts.iter().filter(|p| p.0.is_strip()).count(), 1);
        let mix = l.span(Part::Knob(Ctl::Mix)).unwrap();
        assert_eq!(mix.1, l.span(Part::Plugin).unwrap().0 - 12);
        assert_eq!(header.hit(400, mix.0 + 5, 10, 1.0), Some(Part::Knob(Ctl::Mix)));
    }

    #[test]
    fn the_strip_draws_the_led_the_arcs_and_the_box() {
        let (w, s) = (600_u32, 1.0);
        let h = height(s);
        let mut header = Header { title: "Vitalium".into(), strip: Some(channel_strip()), ..Header::default() };
        let draw = |header: &Header| {
            let mut px = vec![0; (w * h) as usize];
            header.render(&mut Canvas { px: &mut px, width: w, height: h }, s);
            px
        };
        let l = header.layout(w, s);
        let px = draw(&header);
        let any = |px: &[u32], (x0, x1): (i32, i32), c: u32| {
            (0..h).flat_map(|y| (x0..x1).map(move |x| (y * w + x as u32) as usize)).any(|i| px[i] == c)
        };
        assert!(any(&px, l.span(Part::Led).unwrap(), LED_ON), "a lit LED is green");
        assert!(any(&px, l.span(Part::Knob(Ctl::Vol)).unwrap(), ACCENT), "the volume arc is blue");
        assert!(!any(&px, l.span(Part::Knob(Ctl::Pan)).unwrap(), PAN), "a centred pan has no arc");
        assert!(any(&px, l.span(Part::Knob(Ctl::Pan)).unwrap(), KNOB_PTR), "but its pointer");
        assert!(any(&px, l.span(Part::Insert).unwrap(), BOX_BG), "the mixer box");
        // muted, panned left
        let st = header.strip.as_mut().unwrap();
        st.led = Some(false);
        st.knobs[0].pos = 0.2;
        let px = draw(&header);
        assert!(!any(&px, l.span(Part::Led).unwrap(), LED_ON), "a muted LED is out");
        assert!(any(&px, l.span(Part::Led).unwrap(), LED_OFF));
        assert!(any(&px, l.span(Part::Knob(Ctl::Pan)).unwrap(), PAN), "pan left: an arc from the centre");
        assert!(px.iter().all(|p| p >> 24 == 0));
    }

    #[test]
    fn a_knob_shows_a_new_position_at_once() {
        let mut header = Header { strip: Some(channel_strip()), ..Header::default() };
        header.set_knob_pos(Ctl::Vol, 1.4);
        assert_eq!(header.knob(Ctl::Vol).unwrap().pos, 1.0, "clamped");
        header.set_knob_pos(Ctl::Mix, 0.3);
        assert_eq!(header.knob(Ctl::Mix), None, "no such knob: nothing happens");
        assert_eq!(Ctl::parse("pan"), Some(Ctl::Pan));
        assert_eq!(Ctl::parse(Ctl::Mix.as_str()), Some(Ctl::Mix));
        assert_eq!(Ctl::parse("wet"), None);
    }
}
