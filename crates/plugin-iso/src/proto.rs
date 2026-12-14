//! The shared-memory wire layout the host and a plugin worker both map.
//!
//! One `memfd` region per plugin instance, created by the host and inherited by
//! the worker (`WAVE_PLUGIN_SHM_FD`). Everything in it is plain `repr(C)` data:
//! a header with the handshake and the seq counters, one request slot and one
//! response slot (the audio path is strictly serialized — one block at a time
//! per instance), three SPSC byte rings for control traffic, and a blob region
//! for states and parameter lists.
//!
//! The plain (non-atomic) fields are data races under a strict reading of the
//! memory model; the seq counters give them release/acquire ordering, which is
//! what every audio plugin sandbox does in practice. Both sides are the same
//! build of the same binary, so `repr(Rust)` POD that is bit-copied
//! (`ParamBlock`) has identical layout on both ends.

use std::sync::atomic::{AtomicU32, AtomicU64};

use wave_engine::{InstEvent, InstMsg, ProcessCtx};

/// `b"WAVEISO1"`: guards a child that maps the wrong thing.
pub const MAGIC: u64 = 0x315F_4F53_4945_5641;
pub const VERSION: u32 = 1;

/// Largest block the shared buffers carry; a project needing more falls back to
/// in-process hosting (`create` refuses to spawn).
pub const MAX_BLOCK: usize = 8192;
/// Most note/CC events one `Instrument::process` carries (`MAX_INST_EVENTS`).
pub const MAX_EVENTS: usize = 512;
/// Most note-on offsets one `note_ons` control message carries.
pub const MAX_NOTE_ONS: usize = 256;
/// Blob region: plugin state snapshots (`get_state`) and serialized parameter
/// lists travel through here when they outgrow a control message.
pub const STATE_BYTES: usize = 8 * 1024 * 1024;
/// Host → worker, audio-side fire-and-forget ops (params, reset, note-ons, prepare).
pub const RT_RING_BYTES: usize = 64 * 1024;
/// Host → worker, round-trip control ops (state, params list, editor).
pub const MAIN_RING_BYTES: usize = 64 * 1024;
/// Worker → host control responses.
pub const RESP_RING_BYTES: usize = 64 * 1024;

pub const PATH_CAP: usize = 2048;
pub const CID_CAP: usize = 2048;
pub const NAME_CAP: usize = 256;
/// Response payload bytes that travel inside the message itself; bigger
/// payloads are put in `state` and the response carries only their length.
pub const INLINE_RESP: usize = 448;

/// `header.flags`: the worker is instantiated and serving (spawn handshake done).
pub const FLAG_READY: u32 = 1;
/// `header.flags`: instantiation failed; the reason is a string in `state`.
pub const FLAG_FAILED: u32 = 2;
/// `header.flags`: the worker has nothing to do — host-side `dead` covers death.
pub const FLAG_SHUT_DOWN: u32 = 4;

/// `spawn.format` values (255 = the test passthrough, no plugin loaded).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Format {
    Vst3 = 0,
    Clap = 1,
    Lv2 = 2,
    Echo = 255,
}

impl Format {
    pub fn of(s: &str) -> Option<Self> {
        match s {
            "vst3" => Some(Self::Vst3),
            "clap" => Some(Self::Clap),
            "lv2" => Some(Self::Lv2),
            _ => None,
        }
    }
    /// The `PluginRef::format` string it answers to.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vst3 => "vst3",
            Self::Clap => "clap",
            Self::Lv2 => "lv2",
            Self::Echo => "echo",
        }
    }
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Vst3,
            1 => Self::Clap,
            2 => Self::Lv2,
            255 => Self::Echo,
            _ => return None,
        })
    }
}

/// `spawn.role`: an insert effect or a Channel Rack instrument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
    Effect = 0,
    Instrument = 1,
}

/// What the worker loads. Strings are length-prefixed fixed arrays.
#[repr(C)]
pub struct SpawnSpec {
    pub format: u8,
    pub role: u8,
    /// `instantiate_instrument`'s offline flag (non-live instances render free-running).
    pub offline: u8,
    pub _pad: u8,
    pub sample_rate: f32,
    pub max_block: u32,
    /// Saved-state bytes in `state` (0 = fresh instance).
    pub state_len: u32,
    pub path_len: u32,
    pub cid_len: u32,
    pub name_len: u32,
    pub path: [u8; PATH_CAP],
    pub cid: [u8; CID_CAP],
    pub name: [u8; NAME_CAP],
}

impl SpawnSpec {
    pub fn format(&self) -> Option<Format> {
        Format::from_u8(self.format)
    }
    pub fn role(&self) -> Role {
        if self.role == 1 {
            Role::Instrument
        } else {
            Role::Effect
        }
    }
    fn str_of(bytes: &[u8], len: u32) -> &str {
        let n = (len as usize).min(bytes.len());
        std::str::from_utf8(&bytes[..n]).unwrap_or("")
    }
    pub fn path(&self) -> &str {
        Self::str_of(&self.path, self.path_len)
    }
    pub fn cid(&self) -> &str {
        Self::str_of(&self.cid, self.cid_len)
    }
    pub fn name(&self) -> &str {
        Self::str_of(&self.name, self.name_len)
    }
}

/// `req.ctx`: `ProcessCtx` as plain `repr(C)` words.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IsoCtx {
    pub sample_rate: f32,
    pub playing: u32,
    pub bpm: f64,
    pub beat: f64,
}

impl From<&ProcessCtx> for IsoCtx {
    fn from(c: &ProcessCtx) -> Self {
        Self { sample_rate: c.sample_rate, playing: c.playing as u32, bpm: c.bpm, beat: c.beat }
    }
}
impl From<&IsoCtx> for ProcessCtx {
    fn from(c: &IsoCtx) -> Self {
        Self { sample_rate: c.sample_rate, playing: c.playing != 0, bpm: c.bpm, beat: c.beat }
    }
}

/// One `InstEvent` as plain words: `kind` 0 note-on, 1 note-off, 2 CC, 3 bend;
/// `a`/`b` carry the variant's floats (vel/tuning, CC value, bend value).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IsoEvent {
    pub offset: u32,
    pub id: i32,
    pub a: f32,
    pub b: f32,
    pub kind: u8,
    pub key: u8,
    pub cc: u8,
    pub _pad: u8,
}

impl From<&InstEvent> for IsoEvent {
    fn from(e: &InstEvent) -> Self {
        match e.msg {
            InstMsg::NoteOn { key, vel, id, tuning } => Self { offset: e.offset, id, a: vel, b: tuning, kind: 0, key, cc: 0, _pad: 0 },
            InstMsg::NoteOff { key, id } => Self { offset: e.offset, id, a: 0.0, b: 0.0, kind: 1, key, cc: 0, _pad: 0 },
            InstMsg::Control { cc, value } => Self { offset: e.offset, id: 0, a: value, b: 0.0, kind: 2, key: 0, cc, _pad: 0 },
            InstMsg::Bend(v) => Self { offset: e.offset, id: 0, a: v, b: 0.0, kind: 3, key: 0, cc: 0, _pad: 0 },
        }
    }
}
impl From<&IsoEvent> for InstEvent {
    fn from(e: &IsoEvent) -> Self {
        let msg = match e.kind {
            0 => InstMsg::NoteOn { key: e.key, vel: e.a, id: e.id, tuning: e.b },
            1 => InstMsg::NoteOff { key: e.key, id: e.id },
            2 => InstMsg::Control { cc: e.cc, value: e.a },
            _ => InstMsg::Bend(e.a),
        };
        InstEvent { offset: e.offset, msg }
    }
}

/// `req.flags`: `in_*`/`out_*` are an instrument's buffers (events valid), the
/// key (sidechain) buffer is valid.
pub const REQ_INSTRUMENT: u32 = 1;
pub const REQ_HAS_KEY: u32 = 2;

/// The one block being processed. Written by the host before `req_seq` bumps,
/// read by the worker until `done_seq` bumps.
#[repr(C)]
pub struct Request {
    pub n: u32,
    pub flags: u32,
    pub ev_count: u32,
    pub _pad: u32,
    pub ctx: IsoCtx,
    pub events: [IsoEvent; MAX_EVENTS],
    pub key: [f32; MAX_BLOCK],
    pub in_l: [f32; MAX_BLOCK],
    pub in_r: [f32; MAX_BLOCK],
}

/// What the last block produced; `tail` uses `u64::MAX` for `None`.
#[repr(C)]
pub struct Response {
    pub latency: u64,
    pub tail: u64,
    pub gain_red: f32,
    pub _pad: u32,
    pub meters: [f32; wave_engine::processor::METERS],
    pub out_l: [f32; MAX_BLOCK],
    pub out_r: [f32; MAX_BLOCK],
}

/// Region header: handshake, liveness and the two audio-path seq counters.
#[repr(C)]
pub struct Header {
    pub magic: u64,
    pub version: u32,
    /// `FLAG_*`; the worker sets `READY`/`FAILED`, both may set `SHUT_DOWN`.
    pub flags: AtomicU32,
    /// Bumped by the host after filling `req`; the worker serves each new value.
    pub req_seq: AtomicU64,
    /// Bumped by the worker to the served `req_seq` after filling `resp`.
    pub done_seq: AtomicU64,
    /// Worker writes 1 on a fatal error it can still report; the host
    /// supervisor writes 1 when it kills or finds the child dead.
    pub dead: AtomicU32,
    pub _pad: u32,
    /// The worker's RT loop increments it constantly; a stall means the DSP
    /// thread is stuck inside the plugin (or dead).
    pub heartbeat: AtomicU64,
    pub spawn: SpawnSpec,
}

/// An SPSC byte ring inside shared memory: `head` reads, `tail` writes, both
/// monotonic and wrapping modulo `N`.
#[repr(C)]
pub struct Ring<const N: usize> {
    pub head: AtomicU64,
    pub tail: AtomicU64,
    pub data: [u8; N],
}

/// Worker → host window events (the plugin window header's gear, pin, keys,
/// channel strip and key presses), drained by the supervisor.
pub const EVENT_RING_BYTES: usize = 64 * 1024;

/// The whole shared region — `size_of::<IsoShm>()` is the mapping length.
#[repr(C)]
pub struct IsoShm {
    pub header: Header,
    pub req: Request,
    pub resp: Response,
    pub rt_ring: Ring<RT_RING_BYTES>,
    pub main_ring: Ring<MAIN_RING_BYTES>,
    pub resp_ring: Ring<RESP_RING_BYTES>,
    pub event_ring: Ring<EVENT_RING_BYTES>,
    pub state: [u8; STATE_BYTES],
}

// ------------------------------------------------------------ control messages

/// Ops on `rt_ring` — audio-side, fire-and-forget, drained by the worker's DSP
/// thread before each block (so a `prepare` lands before the next `process`).
pub mod rt_op {
    pub const PREPARE: u8 = 1; // {sr f32, max_block u32}
    pub const SET_PLUGIN_PARAM: u8 = 2; // {id u32, value f32}
    pub const SET_PARAMS: u8 = 3; // {ParamBlock bytes}
    pub const NOTE_ONS: u8 = 4; // {count u32, offsets [u32; count]}
    pub const RESET: u8 = 5; // {}
    pub const PARK: u8 = 6; // {}
}

/// Ops on `main_ring` — each carries `{req_id u32}` after the op byte and gets a
/// `resp` message with that id, except `SHUTDOWN`.
pub mod ctrl_op {
    pub const GET_STATE: u8 = 33; // → blob in `state`
    pub const PARAMS_LIST: u8 = 34; // → JSON array in `state`
    pub const SET_PARAM: u8 = 35; // {id u32, value f64} → status
    pub const HAS_EDITOR: u8 = 36; // → u8
    pub const IS_EDITOR_OPEN: u8 = 37; // → u8
    /// `embed_xid` 0: a floating window; else the app's XID the window embeds into.
    pub const OPEN_EDITOR: u8 = 38; // {tag u64, embed_xid u64, title str, subtitle str}
    pub const CLOSE_EDITOR: u8 = 39;
    pub const SET_EDITOR_PINNED: u8 = 40; // {u8}
    pub const LATENCY: u8 = 41; // → u64
    /// The header's strip contents: {tag u64, strip bytes} — `wincoder`'s format.
    pub const SET_STRIP: u8 = 42;
    /// → {x i32, y i32, w i32, h i32}: the window on the screen.
    pub const WINDOW_RECT: u8 = 43;
    /// {tag u64, visible u8, x i32, y i32}: map/unmap, moved to (x,y) first
    /// unless both are `i32::MIN`.
    pub const SET_VISIBLE: u8 = 44;
    /// {tag u64, on u8}: the header's keyboard button (every key to the plugin).
    pub const SET_KEYS_TO_PLUGIN: u8 = 45;
    /// {tag u64, flipped u8}: collapse the window to its header while the app's
    /// settings panel docks at the returned rect ({x i32, y i32, w i32, h i32}
    /// — the plugin area in screen device pixels); `false` restores it.
    /// Error status when the window cannot flip (not embedded or not open).
    pub const SET_FLIPPED: u8 = 46;
    /// {tag u64, docked u8}: the window lives inside the app's (`true`) or floats
    /// as its own undecorated top level, still under Synkopa's header (`false`);
    /// → {docked u8} the state it is in. Error status when it cannot dock
    /// (not embedded or not open).
    pub const SET_DOCKED: u8 = 47;
    /// No response; the worker exits after writing `FLAG_SHUT_DOWN`.
    pub const SHUTDOWN: u8 = 63;
}

/// Ops on `event_ring` — worker → host, no response: the plugin window's header
/// buttons and strip gestures, and keys taken from the plugin.
pub mod event_op {
    pub const SETTINGS: u8 = 1; // {tag u64}
    pub const PIN: u8 = 2; // {tag u64, pinned u8}
    pub const KEYS_TO_PLUGIN: u8 = 3; // {tag u64, on u8}
    pub const KEY: u8 = 4; // {tag u64, code u16, down u8, shift u8, ctrl u8, alt u8, chars str}
    /// A `ChanEvent` — `chan_op` below.
    pub const CHAN: u8 = 5; // {tag u64, chan bytes}
    /// The header's plugin-view icon: back to the plugin from the settings view.
    pub const PLUGIN_VIEW: u8 = 6; // {tag u64}
    /// A flipped window moved: {tag u64, x i32, y i32, w i32, h i32} — where its
    /// settings panel should dock now (screen device pixels).
    pub const MOVED: u8 = 7;
    /// The header's dock button: {tag u64, docked u8} — inside the app's window
    /// or floating on its own (the window has already applied it).
    pub const DOCK: u8 = 8;
}

/// The `CHAN` event's `what` — the app's `plugin-chan` names, serialized
/// worker-side without serde.
pub mod chan_op {
    pub const KNOB: u8 = 1; // {ctl u8 (1 pan, 2 vol, 3 mix, 4 pitch), phase u8 (0 start,1 move,2 end,3 reset,4 wheel), value f32}
    pub const MUTE: u8 = 2; // {}
    pub const SOLO: u8 = 3; // {}
    pub const INSERT_STEP: u8 = 4; // {phase u8, steps i32}
    pub const INSERT_SHOW: u8 = 5; // {}
    pub const INSERT_MENU: u8 = 6; // {at [i32;4] (the box's screen rect)}
}

/// The one `resp_ring` op: `{req_id u32, status i32, total_len u32, inline[..]}`.
/// `total_len` ≤ `INLINE_RESP`: the data follows inline; larger payloads are the
/// first `total_len` bytes of `state` (reads are serialized, so it cannot race).
pub const RESP_OP: u8 = 0xFF;

// ------------------------------------------------- window strips and events

/// `SET_STRIP`'s payload after the tag: `u8` 0 = clear, 1 = a `Strip`.
pub fn put_strip(b: &mut Vec<u8>, strip: &wave_plugin_windows::Strip) {
    use wave_plugin_windows::Ctl;
    b.push(1);
    b.push(match strip.led {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    });
    b.push(strip.knobs.len().min(16) as u8);
    for k in strip.knobs.iter().take(16) {
        b.push(match k.ctl {
            Ctl::Pan => 1,
            Ctl::Vol => 2,
            Ctl::Mix => 3,
            Ctl::Pitch => 4,
        });
        put_str(b, &k.label);
        put_f32(b, k.pos);
        put_f32(b, k.zero);
        put_str(b, &k.text);
    }
    match &strip.insert {
        None => b.push(0),
        Some(i) => {
            b.push(1);
            put_str(b, &i.label);
            b.push(i.auto as u8);
        }
    }
}

/// The `Strip` `put_strip` wrote (`None` on truncation — never malformed).
pub fn read_strip(r: &mut Read<'_>) -> Option<Option<wave_plugin_windows::Strip>> {
    use wave_plugin_windows::{Ctl, InsertView, KnobView, Strip};
    let has = r.u8()?;
    if has == 0 {
        return Some(None);
    }
    let led = match r.u8()? {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    };
    let n = r.u8()? as usize;
    let mut knobs = Vec::with_capacity(n);
    for _ in 0..n {
        let ctl = match r.u8()? {
            1 => Ctl::Pan,
            2 => Ctl::Vol,
            3 => Ctl::Mix,
            4 => Ctl::Pitch,
            other => {
                // A knob a newer app added: skip it, keep the rest.
                let (Some(_l), Some(_p), Some(_z), Some(_t)) = (r.str(), r.f32(), r.f32(), r.str()) else {
                    return None;
                };
                let _ = other;
                continue;
            }
        };
        let (Some(label), Some(pos), Some(zero), Some(text)) = (r.str(), r.f32(), r.f32(), r.str()) else {
            return None;
        };
        knobs.push(KnobView { ctl, label: label.to_owned(), pos, zero, text: text.to_owned() });
    }
    let insert = match r.u8()? {
        1 => {
            let (Some(label), Some(auto)) = (r.str(), r.u8()) else { return None };
            Some(InsertView { label: label.to_owned(), auto: auto != 0 })
        }
        _ => None,
    };
    Some(Some(Strip { led, knobs, insert }))
}

/// A `ChanEvent` on the wire (the `CHAN` event's `chan` bytes).
pub fn put_chan(b: &mut Vec<u8>, e: &wave_plugin_windows::ChanEvent) {
    use wave_plugin_windows::{ChanEvent, Ctl, Phase};
    let phase = |p: Phase| match p {
        Phase::Start => 0,
        Phase::Move => 1,
        Phase::End => 2,
        Phase::Wheel => 3,
        Phase::Reset => 4,
    };
    match *e {
        ChanEvent::Knob { ctl, phase: p, value } => {
            b.push(chan_op::KNOB);
            b.push(match ctl {
                Ctl::Pan => 1,
                Ctl::Vol => 2,
                Ctl::Mix => 3,
                Ctl::Pitch => 4,
            });
            b.push(phase(p));
            put_f64(b, value);
        }
        ChanEvent::Mute => b.push(chan_op::MUTE),
        ChanEvent::Solo => b.push(chan_op::SOLO),
        ChanEvent::InsertStep { phase: p, steps } => {
            b.push(chan_op::INSERT_STEP);
            b.push(phase(p));
            b.extend_from_slice(&steps.to_le_bytes());
        }
        ChanEvent::InsertMenu { at } => {
            b.push(chan_op::INSERT_MENU);
            for v in at {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        ChanEvent::InsertShow => b.push(chan_op::INSERT_SHOW),
    }
}

/// What `put_chan` wrote (`None` on a byte layout this host does not know).
pub fn read_chan(r: &mut Read<'_>) -> Option<wave_plugin_windows::ChanEvent> {
    use wave_plugin_windows::{ChanEvent, Ctl, Phase};
    let phase = |r: &mut Read<'_>| match r.u8()? {
        0 => Some(Phase::Start),
        1 => Some(Phase::Move),
        2 => Some(Phase::End),
        3 => Some(Phase::Wheel),
        4 => Some(Phase::Reset),
        _ => None,
    };
    Some(match r.u8()? {
        chan_op::KNOB => {
            let ctl = match r.u8()? {
                1 => Ctl::Pan,
                2 => Ctl::Vol,
                3 => Ctl::Mix,
                4 => Ctl::Pitch,
                _ => return None,
            };
            ChanEvent::Knob { ctl, phase: phase(r)?, value: r.f64()? }
        }
        chan_op::MUTE => ChanEvent::Mute,
        chan_op::SOLO => ChanEvent::Solo,
        chan_op::INSERT_STEP => ChanEvent::InsertStep { phase: phase(r)?, steps: r.i32()? },
        chan_op::INSERT_MENU => {
            let mut at = [0; 4];
            for v in &mut at {
                *v = r.i32()?;
            }
            ChanEvent::InsertMenu { at }
        }
        chan_op::INSERT_SHOW => ChanEvent::InsertShow,
        _ => return None,
    })
}

/// One worker→host window event, as the host's `decode_event` reads them.
pub enum EventOut<'a> {
    Settings(u64),
    Pin(u64, bool),
    KeysToPlugin(u64, bool),
    Key(&'a wave_plugin_windows::KeyEvent),
    /// The strip event plus the window's screen rect when it happened
    /// (`[i32::MIN; 4]` while the window is closed).
    Chan(u64, [i32; 4], &'a wave_plugin_windows::ChanEvent),
    /// The header's plugin-view icon: back to the plugin from the settings view.
    PluginView(u64),
    /// A flipped window moved: its settings panel's docking rect in screen
    /// device pixels.
    Moved(u64, [i32; 4]),
    /// The header's dock button: the window docked into the app's or floated on
    /// its own (it has already reparented).
    Dock(u64, bool),
}

/// The `event_ring` message for `e` (the mirror of the host's `decode_event`).
pub fn put_event(m: &mut Vec<u8>, e: &EventOut<'_>) {
    match e {
        EventOut::Settings(tag) => {
            m.push(event_op::SETTINGS);
            put_u64(m, *tag);
        }
        EventOut::Pin(tag, on) => {
            m.push(event_op::PIN);
            put_u64(m, *tag);
            m.push(*on as u8);
        }
        EventOut::Dock(tag, on) => {
            m.push(event_op::DOCK);
            put_u64(m, *tag);
            m.push(*on as u8);
        }
        EventOut::KeysToPlugin(tag, on) => {
            m.push(event_op::KEYS_TO_PLUGIN);
            put_u64(m, *tag);
            m.push(*on as u8);
        }
        EventOut::Key(k) => {
            m.push(event_op::KEY);
            put_u64(m, k.tag);
            put_str(m, k.code);
            put_str(m, k.key);
            m.push(k.down as u8);
            m.push(k.mods.shift as u8);
            m.push(k.mods.ctrl as u8);
            m.push(k.mods.alt as u8);
        }
        EventOut::Chan(tag, rect, e) => {
            m.push(event_op::CHAN);
            put_u64(m, *tag);
            for v in rect {
                put_u32(m, *v as u32);
            }
            put_chan(m, e);
        }
        EventOut::PluginView(tag) => {
            m.push(event_op::PLUGIN_VIEW);
            put_u64(m, *tag);
        }
        EventOut::Moved(tag, rect) => {
            m.push(event_op::MOVED);
            put_u64(m, *tag);
            for v in rect {
                put_u32(m, *v as u32);
            }
        }
    }
}

pub fn put_u32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}
pub fn put_u64(b: &mut Vec<u8>, v: u64) {
    b.extend_from_slice(&v.to_le_bytes());
}
pub fn put_f32(b: &mut Vec<u8>, v: f32) {
    b.extend_from_slice(&v.to_le_bytes());
}
pub fn put_f64(b: &mut Vec<u8>, v: f64) {
    b.extend_from_slice(&v.to_le_bytes());
}
/// Length-prefixed UTF-8 (`u32` + bytes).
pub fn put_str(b: &mut Vec<u8>, s: &str) {
    put_u32(b, s.len() as u32);
    b.extend_from_slice(s.as_bytes());
}

/// Cursor for decoding a message's payload.
pub struct Read<'a> {
    b: &'a [u8],
    at: usize,
}
impl<'a> Read<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Self { b, at: 0 }
    }
    pub fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    pub fn u32(&mut self) -> Option<u32> {
        let v = u32::from_le_bytes(self.b.get(self.at..self.at + 4)?.try_into().ok()?);
        self.at += 4;
        Some(v)
    }
    pub fn u64(&mut self) -> Option<u64> {
        let v = u64::from_le_bytes(self.b.get(self.at..self.at + 8)?.try_into().ok()?);
        self.at += 8;
        Some(v)
    }
    pub fn i32(&mut self) -> Option<i32> {
        Some(self.u32()? as i32)
    }
    pub fn f32(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.u32()?))
    }
    pub fn f64(&mut self) -> Option<f64> {
        Some(f64::from_bits(self.u64()?))
    }
    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let v = self.b.get(self.at..self.at + n)?;
        self.at += n;
        Some(v)
    }
    pub fn str(&mut self) -> Option<&'a str> {
        let n = self.u32()? as usize;
        std::str::from_utf8(self.bytes(n)?).ok()
    }
    pub fn rest(&self) -> &'a [u8] {
        &self.b[self.at..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_has_the_sizes_the_protocol_assumes() {
        assert_eq!(std::mem::size_of::<IsoEvent>(), 20);
        assert_eq!(std::mem::size_of::<IsoCtx>(), 24);
        // one region per plugin: ~8.7 MiB — the state blob dominates
        assert!(std::mem::size_of::<IsoShm>() < 9 * 1024 * 1024);
        assert!(std::mem::align_of::<IsoShm>() <= 8);
    }

    #[test]
    fn events_round_trip_through_the_wire_shape() {
        let cases = [
            InstEvent { offset: 3, msg: InstMsg::NoteOn { key: 60, vel: 0.75, id: -9, tuning: 12.5 } },
            InstEvent { offset: 0, msg: InstMsg::NoteOff { key: 60, id: -9 } },
            InstEvent { offset: 128, msg: InstMsg::Control { cc: 64, value: 1.0 } },
            InstEvent { offset: 1, msg: InstMsg::Bend(0.25) },
        ];
        for e in cases {
            let wire = IsoEvent::from(&e);
            assert_eq!(InstEvent::from(&wire), e);
        }
    }

    #[test]
    fn the_ctx_round_trip_keeps_every_field() {
        let c = ProcessCtx { sample_rate: 44_100.0, bpm: 131.5, beat: 2.5, playing: true };
        let w = IsoCtx::from(&c);
        let back = ProcessCtx::from(&w);
        assert_eq!(back.sample_rate, c.sample_rate);
        assert_eq!(back.bpm, c.bpm);
        assert_eq!(back.beat, c.beat);
        assert_eq!(back.playing, c.playing);
    }

    #[test]
    fn read_decodes_what_put_encodes() {
        let mut b = Vec::new();
        put_u32(&mut b, 42);
        put_f64(&mut b, -6.5);
        put_str(&mut b, "Vital");
        let mut r = Read::new(&b);
        assert_eq!(r.u32(), Some(42));
        assert_eq!(r.f64(), Some(-6.5));
        assert_eq!(r.str(), Some("Vital"));
        assert!(r.u8().is_none());
    }
}
