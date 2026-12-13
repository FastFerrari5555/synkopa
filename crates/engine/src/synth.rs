//! The sampler, the piano voices and the metronome click, rendered sample by sample from a
//! fixed voice pool.
//!
//! Every note voice belongs to a channel: an index into the timeline's channel table
//! (re-mapped by channel id when a new timeline arrives). The voice reads its channel's
//! gain, pan and mute every block, so Channel Rack knobs also move notes that are ringing.

use crate::model::Id;
use crate::rt::{ChanRt, InsertRt};

pub const MAX_VOICES: usize = 128;

/// How a scheduled note ends. Sampler triggers have no note-off; explicit held sampler notes
/// stop at their end (envelope off) or release from it (envelope on), while auditions and
/// legacy notes ring out (envelope off) or release (envelope on).
#[derive(Clone, Copy)]
pub enum NoteEnd {
    Natural,
    Release(f32),
    Timed(f32),
}

impl NoteEnd {
    pub fn seconds(self) -> Option<f32> {
        match self {
            Self::Natural => None,
            Self::Release(s) | Self::Timed(s) => Some(s),
        }
    }
}

/// The app-wide click sound for playback and recording count-ins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum MetronomeSound {
    Wood,
    SoftPulse,
    #[default]
    #[serde(other)]
    Classic,
}

impl MetronomeSound {
    pub(crate) fn from_byte(value: u8) -> Self {
        match value {
            x if x == Self::Wood as u8 => Self::Wood,
            x if x == Self::SoftPulse as u8 => Self::SoftPulse,
            _ => Self::Classic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VoiceKind {
    /// The sample of the voice's channel, pitched by the note and shaped by the channel's
    /// sampler settings (part of the file, direction, fades, volume envelope).
    Sample,
    /// Synkopa Instruments: a region of the channel's instrument (see `crate::keys`), picked by key,
    /// velocity and round robin; it rings for the note's length under its envelope, then
    /// releases over the region's (or the channel's) release time.
    Keys,
    /// A synth channel: its notes go to the channel's `poly::SynthInst`, not this pool.
    Synth,
    /// A Music Box channel: a modeled comb tine (see `crate::musicbox`).
    MusicBox,
    /// A Resonator channel: physical-modeling modal + waveguide instrument (see `crate::resonator`).
    Resonator,
    /// A plugin-instrument channel: its notes go to the channel's `plug::PlugInst`.
    Plugin,
    Click {
        accent: bool,
        sound: MetronomeSound,
    },
}

/// Where a voice plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dest {
    /// A playlist track (then its fader and its insert).
    Track(usize),
    /// Straight into a mixer insert (by index).
    Insert(usize),
    /// The metronome bus.
    Click,
}

/// Every note-on of the block with where it plays and its frame offset, for effects that a
/// note triggers (Pump's MIDI trigger: `Processor::note_ons`). Fixed size, filled by `rt::play`
/// and the live-note paths; `rt` hands each insert its own after scheduling. A full list drops
/// the rest of the block's notes.
pub struct NoteTaps {
    pub ev: [(Dest, u32); NOTE_TAPS],
    pub n: usize,
}
pub const NOTE_TAPS: usize = 1024;
impl Default for NoteTaps {
    fn default() -> Self {
        Self { ev: [(Dest::Click, 0); NOTE_TAPS], n: 0 }
    }
}
impl NoteTaps {
    #[inline]
    pub fn push(&mut self, dest: Dest, delay: u32) {
        if self.n < NOTE_TAPS && dest != Dest::Click {
            self.ev[self.n] = (dest, delay);
            self.n += 1;
        }
    }
}

/// Voice without a channel (the metronome).
pub const NO_CHAN: usize = usize::MAX;

#[derive(Clone, Copy)]
pub struct Voice {
    pub kind: VoiceKind,
    pub dest: Dest,
    /// Index into the channel table, or [`NO_CHAN`].
    pub chan: usize,
    /// Id of that channel, to find it again in a rebuilt table.
    pub chan_id: Id,
    /// Note velocity (gain).
    vel: f32,
    /// The note's own pan, added to its channel's (-1..=1).
    pan: f32,
    /// Sampler: read position in source frames and step per output sample.
    pos: f64,
    rate: f64,
    /// Samples to wait before the voice starts (sub-block accuracy).
    pub delay: u32,
    t: u32,
    /// Note length in samples until release. A step trigger uses `u32::MAX`.
    len: u32,
    timed: bool,
    phase: f32,
    pub alive: bool,
    /// Live (MIDI) note whose key is still down: it sounds until released.
    held: bool,
    /// Key let go while the sustain pedal was down: released when the pedal comes up.
    sus: bool,
    /// MIDI key of a live note (and of every piano note).
    key: u8,
    /// Keys: the bank's zone (region) this voice plays.
    zone: u16,
    /// Keys: the note's envelope (after its per-note modulations), its level now, its stage
    /// (0 delay, 1 attack, 2 hold, 3 decay, 4 sustain) and the samples spent in that stage.
    eg: crate::sfz::Eg,
    lvl: f32,
    stage: u8,
    stage_t: u32,
    /// Keys: a key-release voice (it plays its noise to the end and is never damped), and the
    /// velocity the note was struck with (its release noise follows it).
    rel: bool,
    note_vel: f32,
    /// Keys: the tone shelf's low-pass state (left, right) and the knobs as this voice has
    /// glided to them (high-shelf gain, side level, noise gain), so a turned or automated knob
    /// moves smoothly instead of stepping at block edges.
    tlp: (f32, f32),
    /// Keys, a fretted instrument: the string the note sounds on ([`NO_STRING`] = none), and
    /// whether a new note on that string stops it (it then fades over [`CHOKE_SECONDS`]).
    string: u8,
    choked: bool,
    k_tone: f32,
    k_width: f32,
    k_noise: f32,
    /// Music Box: the sounding note's tine model.
    pub mb: crate::musicbox::Tine,
    /// Resonator: index into `VoicePool::res_voices` (`NO_RES` when not a Resonator voice).
    res_slot: u16,
    /// Release (and cut) level: 1 until the note ends, then it falls.
    env: f32,
    /// Sampler: the channel's cut group when the note started (0 = none), and the voice's
    /// own time at which a note of that group cuts it (`u32::MAX` = not cut).
    cut: u8,
    cut_at: u32,
    /// Sampler in slice mode: the slice this note plays ([`NO_SLICE`] = the channel's region).
    slice: u16,
    /// Slide notes: the pitch offset in semitones now, where its glide ends, the step per
    /// sample and samples left of it.
    st: f32,
    st_goal: f32,
    st_step: f32,
    st_left: u32,
    /// A slide waiting to start: the voice's own time it starts at (`u32::MAX` = none), the
    /// offset it glides to and over how many samples.
    slide_at: u32,
    slide_to: f32,
    slide_len: u32,
    /// The note's fine pitch as a rate factor (2^(cents/1200), 1 = none): constant for the
    /// voice's life, on top of the slide offset and the pitch bend.
    tune: f64,
    /// Sampler: the audio the note reads (its address, to notice a replaced one), the part
    /// `[lo, hi)` it played last block and the transpose factor inside `rate`.
    src: usize,
    reg: (f64, f64),
    m_rate: f64,
    /// Sampler loop: moving backwards (ping-pong, or a reversed part), and the loop came round
    /// at least once (the part's fades no longer apply).
    back: bool,
    looped: bool,
    /// Sampler filter: the state-variable filter's state (left ic1, ic2, right ic1, ic2), its
    /// smoothed `g` (negative before the first sample) and the `g` it glides to.
    svf: [f32; 4],
    fg: f32,
    fg_to: f32,
    /// Sampler LFOs: beats since the note-on.
    beats: f64,
}

impl Voice {
    /// One sample of a slide: the playback-rate factor of the pitch offset now, times the
    /// note's fine pitch.
    #[inline]
    fn slide_tick(&mut self) -> f64 {
        if self.t == self.slide_at {
            self.slide_at = u32::MAX;
            self.st_goal = self.slide_to;
            if self.slide_len == 0 {
                self.st = self.slide_to;
                self.st_left = 0;
            } else {
                self.st_left = self.slide_len;
                self.st_step = (self.slide_to - self.st) / self.slide_len as f32;
            }
        }
        if self.st_left > 0 {
            self.st_left -= 1;
            self.st = if self.st_left == 0 { self.st_goal } else { self.st + self.st_step };
        }
        if self.st == 0.0 {
            self.tune
        } else {
            self.tune * (self.st as f64 / 12.0).exp2()
        }
    }
}

/// A sampler voice that plays the channel's region, not a slice.
const NO_SLICE: u16 = u16::MAX;
/// Sentinel when a voice does not own a slot in `VoicePool::res_voices`.
const NO_RES: u16 = u16::MAX;
/// Active Resonator polyphony cap before steal-fading the oldest voice.
const MAX_RES_ACTIVE: usize = 32;
/// Preallocated Resonator voice slots: 32 active plus room for a whole chord of steal-fades
/// in one block (a fading voice keeps its slot until its 6 ms fade ends).
const MAX_RES_SLOTS: usize = MAX_RES_ACTIVE + 16;

impl Voice {
    fn dead() -> Self {
        Self {
            kind: VoiceKind::Sample,
            dest: Dest::Click,
            chan: NO_CHAN,
            chan_id: 0,
            vel: 1.0,
            pan: 0.0,
            pos: 0.0,
            rate: 1.0,
            delay: 0,
            t: 0,
            len: 0,
            timed: false,
            phase: 0.0,
            alive: false,
            held: false,
            sus: false,
            key: 0,
            zone: 0,
            eg: crate::sfz::Eg { delay: 0.0, attack: 0.0, hold: 0.0, decay: 0.0, sustain: 1.0, release: 0.0 },
            lvl: 0.0,
            stage: 0,
            stage_t: 0,
            rel: false,
            note_vel: 0.0,
            tlp: (0.0, 0.0),
            string: NO_STRING,
            choked: false,
            k_tone: 1.0,
            k_width: 1.0,
            k_noise: 1.0,
            mb: crate::musicbox::Tine::default(),
            res_slot: NO_RES,
            env: 1.0,
            cut: 0,
            cut_at: u32::MAX,
            slice: NO_SLICE,
            st: 0.0,
            st_goal: 0.0,
            st_step: 0.0,
            st_left: 0,
            slide_at: u32::MAX,
            slide_to: 0.0,
            slide_len: 0,
            tune: 1.0,
            src: 0,
            reg: (0.0, 0.0),
            m_rate: 1.0,
            back: false,
            looped: false,
            svf: [0.0; 4],
            fg: -1.0,
            fg_to: 0.0,
            beats: 0.0,
        }
    }
}

/// Output level of Synkopa Instruments against its recordings (−12 dB). The Salamander bank is
/// levelled hot: one full-velocity note peaks at +1 dBFS, ten keys at +10.5 dBFS. With this
/// headroom a loud note sits near −11 dBFS and a ten-note chord near −1.8 dBFS, so chords sum
/// linearly instead of being squashed by a limiter (which made them pump and change tone).
pub const KEYS_HEADROOM: f32 = 0.251;

pub struct VoicePool {
    pub voices: Vec<Voice>,
    sr: f32,
    /// Sustain pedal state (live MIDI).
    pedal: bool,
    /// Pitch-bend factor applied to live notes (1 = none).
    bend: f32,
    /// Keys: notes struck so far per key (round robins rotate on it), a random generator
    /// (`lorand`/`hirand`), and the keyswitch each channel last pressed.
    rr: [u32; 128],
    rng: u32,
    switches: [(Id, u8); 16],
    /// The block's note-ons and where they play (see [`NoteTaps`]).
    pub taps: NoteTaps,
    /// Preallocated Resonator voice states (mutated in place, zero allocation on note-on/render).
    res_voices: Vec<crate::resonator::ResVoice>,
    /// Deterministic per-note counter for Resonator Life seeding.
    res_seq: u32,
    /// Shared Ensemble + Space per Resonator channel and destination, sorted by route.
    res_fx: Vec<crate::resonator::FxSlot>,
    /// The parameters the next Resonator note starts from instead of its channel's current ones
    /// (a sequenced note's automation at its own beat). Taken by that note.
    pub res_onset: Option<crate::resonator::Params>,
}

/// A live note's length: it lasts until its key comes up.
const LIVE_SECONDS: f32 = 3600.0;
/// A Keys voice on no string (every instrument that is not fretted).
const NO_STRING: u8 = u8::MAX;

/// True when `v` (a voice already started) still holds its note at `delay` samples into this
/// block, when a new note starts: its key is down and it was not stopped.
fn held_at(v: &Voice, delay: u32) -> bool {
    if v.delay >= delay {
        return true;
    }
    v.t.saturating_add(delay - v.delay) < v.len && v.cut_at == u32::MAX
}

/// No channel in a keyswitch slot.
const NO_ID: Id = Id::MAX;

#[inline]
fn exp_ramp(v0: f32, v1: f32, t: f32, dur: f32) -> f32 {
    v0 * (v1 / v0).powf((t / dur).min(1.0))
}

pub fn mtof(key: f32) -> f32 {
    440.0 * 2f32.powf((key - 69.0) / 12.0)
}

/// The Ensemble + Space a Resonator voice of `chan` playing to `dest` sums into: its route,
/// else (an unrouted channel's live or pattern-mode note to an insert) the channel's audition
/// route, which then plays out to `dest`. `res_fx` is sorted by route.
fn res_fx_for(res_fx: &mut [crate::resonator::FxSlot], chan: Id, dest: Dest) -> Option<&mut crate::resonator::ChannelFx> {
    let key = |s: &crate::resonator::FxSlot| (s.route.chan, s.route.dest);
    let i = match res_fx.binary_search_by_key(&(chan, dest), key) {
        Ok(i) => i,
        Err(_) if matches!(dest, Dest::Insert(_)) => {
            let i = res_fx.binary_search_by_key(&(chan, Dest::Insert(crate::resonator::AUDITION)), key).ok()?;
            res_fx[i].out = dest;
            i
        }
        Err(_) => return None,
    };
    res_fx[i].effect.as_deref_mut()
}

/// Balance pan law shared with the mixer: the far side is attenuated linearly.
#[inline]
pub fn pan_gains(pan: f32) -> (f32, f32) {
    (if pan > 0.0 { 1.0 - pan } else { 1.0 }, if pan < 0.0 { 1.0 + pan } else { 1.0 })
}

/// Ends a held voice: its release (the channel's release time) starts now. A sampler with its
/// envelope off ignores it and rings out, and so does a voice with no length of its own (a
/// one-shot Keys region: a harp string rings on after the finger leaves it).
fn release(v: &mut Voice) {
    v.held = false;
    v.sus = false;
    if v.len != u32::MAX {
        v.len = v.t;
    }
}

/// Time for a cut voice to fall 60 dB: fast, but not a click.
const CUT_SECONDS: f32 = 0.006;
/// A guitar string's old note under a new pick: the pick damps it over a few tens of ms
/// (a 6 ms cut of a ringing string is heard as a click).
const CHOKE_SECONDS: f32 = 0.03;
/// Fade at a trimmed edge of a sample, where the waveform does not start or end at zero.
const EDGE_SECONDS: f32 = 0.0015;
/// Fades at the start and the end of a slice, seconds.
const SLICE_HEAD_SECONDS: f32 = 0.0004;
const SLICE_TAIL_SECONDS: f32 = 0.005;

impl VoicePool {
    pub fn new(sr: f32) -> Self {
        Self {
            voices: vec![Voice::dead(); MAX_VOICES],
            sr,
            pedal: false,
            bend: 1.0,
            rr: [0; 128],
            rng: 0x9e37_79b9,
            switches: [(NO_ID, 0); 16],
            taps: NoteTaps::default(),
            res_voices: (0..MAX_RES_SLOTS).map(|_| crate::resonator::ResVoice::new(sr)).collect(),
            res_seq: 0,
            res_fx: Vec::new(),
            res_onset: None,
        }
    }

    /// Keeps the tails of routes that stay (matched by bus id, so a bus that only moved to
    /// another index keeps its tail). The old table and unused states go to off-thread disposal.
    /// Linear matching: the tables hold a few routes per Resonator channel; allocation-free.
    pub fn replace_res_fx(&mut self, mut next: Vec<crate::resonator::FxSlot>) -> Vec<crate::resonator::FxSlot> {
        for slot in &mut next {
            if slot.effect.is_some() {
                continue;
            }
            if let Some(old) = self.res_fx.iter_mut().find(|o| o.effect.is_some() && o.route.same_bus(&slot.route)) {
                std::mem::swap(&mut slot.effect, &mut old.effect);
                // an audition effect plays on where its tail was going
                if slot.route.dest == crate::synth::Dest::Insert(crate::resonator::AUDITION) {
                    slot.out = old.out;
                }
            }
        }
        std::mem::replace(&mut self.res_fx, next)
    }

    pub fn set_sr(&mut self, sr: f32) {
        self.sr = sr;
        self.res_voices = (0..MAX_RES_SLOTS).map(|_| crate::resonator::ResVoice::new(sr)).collect();
        self.clear();
    }

    pub fn clear(&mut self) {
        self.voices.iter_mut().for_each(|v| v.alive = false);
        self.pedal = false;
        self.bend = 1.0;
        self.rr = [0; 128];
        self.switches = [(NO_ID, 0); 16];
        // the notes it was told about are gone with their voices
        self.taps.n = 0;
        self.res_seq = 0;
        for fx in self.res_fx.iter_mut().filter_map(|s| s.effect.as_deref_mut()) {
            fx.reset();
        }
    }

    /// A live key went down: the note sounds until [`Self::note_off`] (and the pedal) let it go.
    /// Same routing and voices as a sequenced note; percussion and samples ring out by themselves.
    pub fn note_on(&mut self, ch: &ChanRt, idx: usize, dest: Dest, key: u8, vel: f32) -> bool {
        // the same key struck again releases its previous note
        self.release_where(|v| v.held && v.chan_id == ch.id && v.key == key);
        let Some(i) = self.note_slot(ch, idx, dest, 0, NoteEnd::Release(LIVE_SECONDS), key, vel, 1.0, 0.0, 0.0) else { return false };
        let v = &mut self.voices[i];
        v.held = true;
        v.key = key;
        if v.kind == VoiceKind::Keys {
            // every region the key started (layers, crossfades) is the same live note: the key,
            // the pedal and the bend hold or let go of all of them
            for v in self.voices.iter_mut().filter(|v| {
                v.alive
                    && v.kind == VoiceKind::Keys
                    && v.chan_id == ch.id
                    && v.key == key
                    && !v.rel
                    && v.t == 0
                    && v.delay == 0
                    && v.len > 0
            }) {
                v.held = true;
            }
        }
        true
    }

    /// A live key went up. With the pedal down the note keeps sounding until it comes up.
    /// A Keys note that ends now plays its instrument's key-release noise.
    pub fn note_off(&mut self, chans: &[ChanRt], chan_id: Id, key: u8) {
        let pedal = self.pedal;
        let mut ended: Option<Voice> = None;
        for v in self.voices.iter_mut().filter(|v| v.alive && v.held && v.chan_id == chan_id && v.key == key) {
            if pedal {
                v.sus = true;
            } else {
                if v.kind == VoiceKind::Keys && !v.rel && ended.is_none() {
                    ended = Some(*v);
                }
                release(v);
            }
        }
        if let Some(v) = ended {
            self.keys_release(chans, &v);
        }
    }

    pub fn sustain(&mut self, chans: &[ChanRt], down: bool) {
        self.pedal = down;
        if down {
            return;
        }
        // the dampers fall on every key the pedal was holding: one release noise per key
        let mut done: [(Id, u128); 8] = [(NO_ID, 0); 8];
        for i in 0..self.voices.len() {
            let v = self.voices[i];
            if !(v.alive && v.sus) {
                continue;
            }
            release(&mut self.voices[i]);
            if v.kind != VoiceKind::Keys || v.rel {
                continue;
            }
            let bit = 1u128 << (v.key & 127);
            match done.iter().position(|d| d.0 == v.chan_id).or_else(|| done.iter().position(|d| d.0 == NO_ID)) {
                Some(s) if done[s].1 & bit != 0 => {}
                Some(s) => {
                    done[s] = (v.chan_id, done[s].1 | bit);
                    self.keys_release(chans, &v);
                }
                None => self.keys_release(chans, &v),
            }
        }
    }

    /// Starts the key-release regions of the Keys note `v`, which ends now.
    fn keys_release(&mut self, chans: &[ChanRt], v: &Voice) {
        let Some(ch) = chans.get(v.chan).filter(|c| c.id == v.chan_id) else { return };
        let Some(bank) = ch.keys.clone() else { return };
        if !bank.has_release(v.key) {
            return;
        }
        let held = v.t as f32 / self.sr;
        let rand = self.rand();
        let sw = self.switch(ch.id).or(ch.keys_sw);
        let rr = self.rr[v.key as usize & 127];
        let (dest, chan, key, pan, vel, string) = (v.dest, v.chan, v.key, v.pan, v.note_vel, v.string);
        bank.pick(crate::sfz::Trigger::Release, key, vel, rr, rand, sw, ch.keys_dynamics, held, |h| {
            if let Some(i) = self.keys_zone(ch, &bank, chan, dest, 0, NoteEnd::Natural, key, vel, 1.0, pan, h, true) {
                self.voices[i].string = string;
            }
        });
    }

    fn rand(&mut self) -> f32 {
        // xorshift32: deterministic and allocation-free
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    fn switch(&self, chan_id: Id) -> Option<u8> {
        self.switches.iter().find(|s| s.0 == chan_id).map(|s| s.1)
    }

    fn set_switch(&mut self, chan_id: Id, key: u8) {
        let i = self.switches.iter().position(|s| s.0 == chan_id).or_else(|| self.switches.iter().position(|s| s.0 == NO_ID)).unwrap_or(0);
        self.switches[i] = (chan_id, key);
    }

    /// Starts one zone of a Keys note; returns its voice slot.
    #[allow(clippy::too_many_arguments)]
    fn keys_zone(
        &mut self,
        ch: &ChanRt,
        bank: &crate::keys::KeysBank,
        idx: usize,
        dest: Dest,
        delay: u32,
        end: NoteEnd,
        key: u8,
        vel: f32,
        gain: f32,
        pan: f32,
        h: crate::keys::Hit,
        rel: bool,
    ) -> Option<usize> {
        let z = bank.zone(h.zone)?;
        // a group's note silences the voices that are `off_by` it (an open hi-hat by a closed one)
        if z.group != 0 {
            for v in self.voices.iter_mut().filter(|v| v.alive && v.kind == VoiceKind::Keys && v.chan_id == ch.id && v.cut_at == u32::MAX) {
                if bank.zone(v.zone).is_some_and(|o| o.off_by == z.group) {
                    v.cut_at = v.t.saturating_add(delay.saturating_sub(v.delay));
                }
            }
        }
        let rate = bank.pcm(z).sr as f64 / self.sr as f64 * 2f64.powf(h.semis as f64 / 12.0);
        // a one-shot region plays to its end whatever the note's length
        let end = if z.loop_mode == crate::sfz::LoopMode::OneShot { NoteEnd::Natural } else { end };
        let i = self.trigger(VoiceKind::Keys, dest, idx, ch.id, delay, end, h.gain * gain * KEYS_HEADROOM, rate);
        let v = &mut self.voices[i];
        v.zone = h.zone;
        v.key = key;
        v.pan = (pan + h.pan).clamp(-1.0, 1.0);
        v.pos = z.offset;
        v.eg = h.eg;
        // the channel's attack only slows a note's own fade-in (a release noise plays as recorded)
        if !rel {
            v.eg.attack = v.eg.attack.max(ch.keys_knobs.attack);
        }
        v.rel = rel;
        v.note_vel = vel;
        v.tlp = (0.0, 0.0);
        v.k_tone = ch.keys_knobs.tone;
        v.k_width = ch.keys_knobs.width;
        v.k_noise = ch.keys_knobs.noise;
        Some(i)
    }

    /// Pitch bend of live notes, in semitones.
    pub fn set_bend(&mut self, semitones: f32) {
        self.bend = 2f32.powf(semitones / 12.0);
    }

    /// Lets go of every live note and the pedal (device unplugged, panic).
    pub fn all_notes_off(&mut self) {
        self.pedal = false;
        self.bend = 1.0;
        self.release_where(|v| v.held);
    }

    fn release_where(&mut self, f: impl Fn(&Voice) -> bool) {
        for v in self.voices.iter_mut().filter(|v| v.alive && f(v)) {
            release(v);
        }
    }

    /// A new channel table arrived: point every voice at its channel's new index, and
    /// silence voices whose channel is gone. RT-safe (no allocation).
    pub fn remap(&mut self, chans: &[ChanRt]) {
        // the project's articulation is the truth again: a keyswitch played live lasts until the next edit
        self.switches = [(NO_ID, 0); 16];
        for v in self.voices.iter_mut().filter(|v| v.alive && v.chan != NO_CHAN) {
            match chans.iter().position(|c| c.id == v.chan_id) {
                Some(i) => v.chan = i,
                None => v.alive = false,
            }
        }
    }

    /// The metronome click.
    pub fn click(&mut self, accent: bool, delay: u32, sound: MetronomeSound) {
        self.trigger(VoiceKind::Click { accent, sound }, Dest::Click, NO_CHAN, 0, delay, NoteEnd::Release(0.06), 1.0, 1.0);
    }

    /// A note of channel `ch` (index `idx` in the table). `key` is a MIDI key, `vel` the
    /// velocity 0..1 and `gain` level on top of it (the track gain when the channel skips the track).
    /// `fine`: the note's detune in cents, for its whole life (a sampler slice too).
    /// Returns false when nothing can play (a sampler channel without audio).
    #[allow(clippy::too_many_arguments)]
    pub fn note(
        &mut self,
        ch: &ChanRt,
        idx: usize,
        dest: Dest,
        delay: u32,
        end: NoteEnd,
        key: u8,
        vel: f32,
        gain: f32,
        pan: f32,
        fine: f32,
    ) -> bool {
        self.note_slot(ch, idx, dest, delay, end, key, vel, gain, pan, fine).is_some()
    }

    /// A slide note of channel `chan_id`, `delay` samples from now: the channel's sampler and
    /// piano voices that sound then (started, not yet at their end) glide by the distance from
    /// the highest of them to `key`, over `len` samples. A slice plays at the file's pitch, so
    /// it does not slide.
    pub fn slide(&mut self, chan_id: Id, delay: u32, key: u8, len: u32) {
        let at = |v: &Voice| v.t.saturating_add(delay - v.delay);
        let sounding = |v: &Voice| {
            v.alive
                && v.chan_id == chan_id
                && matches!(v.kind, VoiceKind::Sample | VoiceKind::Keys | VoiceKind::MusicBox | VoiceKind::Resonator)
                && !v.rel
                && v.slice == NO_SLICE
                && v.delay <= delay
                && v.cut_at == u32::MAX
                && at(v) < v.len
        };
        // where each voice is headed: a slide still waiting, else the end of its glide
        let goal = |v: &Voice| if v.slide_at != u32::MAX { v.slide_to } else { v.st_goal };
        let Some(top) = self.voices.iter().filter(|v| sounding(v)).map(|v| v.key as f32 + goal(v)).max_by(f32::total_cmp) else {
            return;
        };
        let by = key as f32 - top;
        for v in self.voices.iter_mut().filter(|v| sounding(v)) {
            // a second slide before the first began: the first jumps to its end there
            if v.slide_at != u32::MAX {
                v.st = v.slide_to;
                v.st_goal = v.slide_to;
                v.st_left = 0;
            }
            v.slide_at = at(v);
            v.slide_to = goal(v) + by;
            v.slide_len = len;
        }
    }

    /// A mono channel's new note, `delay` samples from now: every note of channel `chan_id`
    /// that has started by then stops there (a fast fade; a music box tine is damped).
    /// Key-release noises play on.
    pub fn cut_chan(&mut self, chan_id: Id, delay: u32) {
        for v in self.voices.iter_mut().filter(|v| v.alive && v.chan_id == chan_id && !v.rel && v.delay <= delay) {
            let at = v.t.saturating_add(delay - v.delay);
            v.held = false;
            v.sus = false;
            match v.kind {
                VoiceKind::MusicBox => v.len = v.len.min(at),
                VoiceKind::Resonator if v.cut_at == u32::MAX => v.cut_at = at,
                VoiceKind::Sample | VoiceKind::Keys if v.cut_at == u32::MAX => v.cut_at = at,
                _ => {}
            }
        }
    }

    /// Like [`Self::note`], returning the voice slot that was started.
    #[allow(clippy::too_many_arguments)]
    fn note_slot(
        &mut self,
        ch: &ChanRt,
        idx: usize,
        dest: Dest,
        delay: u32,
        end: NoteEnd,
        key: u8,
        vel: f32,
        gain: f32,
        pan: f32,
        fine: f32,
    ) -> Option<usize> {
        let level = vel * gain;
        let tune = if fine.is_finite() && fine != 0.0 { (fine.clamp(-1200.0, 1200.0) as f64 / 1200.0).exp2() } else { 1.0 };
        match ch.kind {
            VoiceKind::Sample => {
                let a = ch.sample.as_ref()?;
                let m = &ch.smp;
                // slice mode: the key picks the slice (root = the first), the pitch stays the file's
                let slice = match &ch.slices {
                    Some(sl) => {
                        let i = key as i32 - ch.root as i32;
                        if i < 0 || i as usize >= sl.len() {
                            return None;
                        }
                        // a new slice cuts the one sounding (chops play one at a time, as on an MPC)
                        for v in self.voices.iter_mut().filter(|v| {
                            v.alive && v.kind == VoiceKind::Sample && v.chan_id == ch.id && v.slice != NO_SLICE && v.cut_at == u32::MAX
                        }) {
                            v.cut_at = v.t.saturating_add(delay.saturating_sub(v.delay));
                        }
                        i as u16
                    }
                    None => NO_SLICE,
                };
                let pitch = if slice == NO_SLICE { key as f64 - ch.root as f64 } else { 0.0 };
                let rate = a.sr as f64 / self.sr as f64 * 2f64.powf(pitch / 12.0) * m.rate;
                // a note of a cut group silences what the group is playing, when it starts
                if m.cut != 0 {
                    for v in
                        self.voices.iter_mut().filter(|v| v.alive && v.kind == VoiceKind::Sample && v.cut == m.cut && v.cut_at == u32::MAX)
                    {
                        v.cut_at = v.t.saturating_add(delay.saturating_sub(v.delay));
                    }
                }
                let i = self.trigger(VoiceKind::Sample, dest, idx, ch.id, delay, end, level, rate);
                let (lo, hi) = match &ch.slices {
                    Some(sl) if slice != NO_SLICE => slice_region(sl, slice, a.frames),
                    _ => region(m.start, m.end, a.frames),
                };
                let v = &mut self.voices[i];
                v.pos = if m.reverse { hi - 1.0 } else { lo };
                v.src = std::sync::Arc::as_ptr(a) as usize;
                v.reg = (lo, hi);
                v.m_rate = m.rate;
                v.back = m.reverse;
                v.cut = m.cut;
                v.key = key;
                v.slice = slice;
                v.pan = pan;
                v.tune = tune;
                Some(i)
            }
            VoiceKind::Keys => {
                let bank = ch.keys.clone()?;
                if bank.is_switch(key) {
                    // a keyswitch picks the articulation; it does not sound
                    self.set_switch(ch.id, key);
                    return None;
                }
                // the same key struck again: the string's previous note is damped, and the
                // key-release noise scheduled for its end is dropped (the key never came up)
                for v in self.voices.iter_mut().filter(|v| v.alive && v.kind == VoiceKind::Keys && v.chan_id == ch.id && v.key == key) {
                    if v.rel {
                        if v.delay > delay {
                            v.alive = false;
                        }
                        continue;
                    }
                    v.held = false;
                    v.sus = false;
                    v.len = v.len.min(v.t.saturating_add(delay.saturating_sub(v.delay)));
                }
                // a fretted instrument: the note takes a string, and stops what that string was ringing
                // (a guitar string sounds one note; restruck, its old note is gone)
                let string = match crate::keys::pick_string(ch.keys_strings, key, |s| {
                    self.voices.iter().any(|v| {
                        v.alive && v.kind == VoiceKind::Keys && v.chan_id == ch.id && !v.rel && v.string as usize == s && held_at(v, delay)
                    })
                }) {
                    Some(s) => {
                        for v in self
                            .voices
                            .iter_mut()
                            .filter(|v| v.alive && v.kind == VoiceKind::Keys && v.chan_id == ch.id && v.string as usize == s)
                        {
                            if v.rel {
                                // the release noise scheduled for the stopped note's end: it never comes
                                if v.delay > delay {
                                    v.alive = false;
                                }
                            } else if v.cut_at == u32::MAX {
                                v.cut_at = v.t.saturating_add(delay.saturating_sub(v.delay));
                                v.choked = true;
                            }
                        }
                        s as u8
                    }
                    None => NO_STRING,
                };
                let k = key as usize & 127;
                let rr = self.rr[k];
                self.rr[k] = rr.wrapping_add(1);
                let rand = self.rand();
                // a keyswitch played live, else the channel's articulation, else the auto one by length
                let sw = self.switch(ch.id).or(ch.keys_sw).or_else(|| {
                    ch.keys_auto.map(|a| match end.seconds().filter(|s| *s < LIVE_SECONDS) {
                        Some(s) if s < a.seconds => a.short,
                        _ => a.long,
                    })
                });
                let mut first = None;
                bank.pick(crate::sfz::Trigger::Attack, key, vel, rr, rand, sw, ch.keys_dynamics, 0.0, |h| {
                    let i = self.keys_zone(ch, &bank, idx, dest, delay, end, key, vel, gain, pan, h, false);
                    if let Some(i) = i {
                        self.voices[i].string = string;
                        self.voices[i].tune = tune;
                    }
                    first = first.or(i);
                });
                // a sequenced note knows when it ends: its key-release noise is scheduled with it
                // (a live note plays it at its note-off)
                if let Some(s) = end.seconds().filter(|s| *s < LIVE_SECONDS) {
                    if first.is_some() && bank.has_release(key) {
                        let at = delay.saturating_add((s * self.sr) as u32);
                        bank.pick(crate::sfz::Trigger::Release, key, vel, rr, rand, sw, ch.keys_dynamics, s, |h| {
                            if let Some(i) = self.keys_zone(ch, &bank, idx, dest, at, NoteEnd::Natural, key, vel, gain, pan, h, true) {
                                self.voices[i].string = string;
                                self.voices[i].tune = tune;
                            }
                        });
                    }
                }
                first
            }
            VoiceKind::MusicBox => {
                let p = crate::musicbox::Params {
                    ring: ch.mb_ring,
                    brightness: ch.mb_brightness,
                    body: ch.mb_body,
                    mechanical: ch.mb_mechanical,
                    spread: ch.mb_spread,
                    release: ch.mb_release,
                };
                // the same key struck again: the pin catches the tine and damps it — at the new
                // note's start, not here (the new voice begins after its delay)
                for v in self.voices.iter_mut().filter(|v| v.alive && v.kind == VoiceKind::MusicBox && v.chan_id == ch.id && v.key == key) {
                    v.held = false;
                    v.sus = false;
                    v.len = v.len.min(v.t.saturating_add(delay.saturating_sub(v.delay)));
                }
                // velocity is the gain: a zero-velocity note is silent, and above that it shapes
                // the timbre (a harder pluck excites the overtones) on top of the level
                if vel <= 0.0 {
                    return None;
                }
                let level = vel.clamp(0.0, 1.0).powf(1.5) * gain * crate::musicbox::HEADROOM;
                let tine = crate::musicbox::Tine::new(key, vel, &p, self.sr);
                let i = self.trigger(VoiceKind::MusicBox, dest, idx, ch.id, delay, end, level, 1.0);
                let v = &mut self.voices[i];
                v.mb = tine;
                v.key = key;
                v.tune = tune;
                // the pattern's own pan plus the comb's spread across the image
                v.pan = (pan + tine.pan).clamp(-1.0, 1.0);
                Some(i)
            }
            VoiceKind::Resonator => {
                if vel <= 0.0 {
                    return None;
                }
                // Damp repeats on the same route without cutting an overlapping part on another track.
                for v in self
                    .voices
                    .iter_mut()
                    .filter(|v| v.alive && v.kind == VoiceKind::Resonator && v.chan_id == ch.id && v.key == key && v.dest == dest)
                {
                    v.held = false;
                    v.sus = false;
                    let at = v.t.saturating_add(delay.saturating_sub(v.delay));
                    v.cut_at = v.cut_at.min(at);
                }
                // If already at MAX_RES_ACTIVE non-fading voices, start a 6 ms steal fade on the oldest one.
                let mut active_cnt = 0usize;
                let mut oldest_idx: Option<usize> = None;
                let mut oldest_t = 0u32;
                for (vi, v) in self.voices.iter().enumerate() {
                    if v.alive && v.kind == VoiceKind::Resonator && v.cut_at == u32::MAX {
                        active_cnt += 1;
                        if oldest_idx.is_none() || v.t >= oldest_t {
                            oldest_t = v.t;
                            oldest_idx = Some(vi);
                        }
                    }
                }
                if active_cnt >= MAX_RES_ACTIVE {
                    if let Some(oi) = oldest_idx {
                        let ov = &mut self.voices[oi];
                        ov.held = false;
                        ov.sus = false;
                        // the fade starts where the new note does (as for a repeat), not now
                        ov.cut_at = ov.t.saturating_add(delay.saturating_sub(ov.delay));
                    }
                }
                // Pick a free slot in `self.res_voices`, or recycle the oldest resonator voice's slot.
                let mut used = [false; MAX_RES_SLOTS];
                for v in self.voices.iter().filter(|v| v.alive && v.kind == VoiceKind::Resonator) {
                    if (v.res_slot as usize) < MAX_RES_SLOTS {
                        used[v.res_slot as usize] = true;
                    }
                }
                let slot = match used.iter().position(|&u| !u) {
                    Some(s) => s,
                    None => {
                        // every slot is taken: reuse the oldest voice that is already fading out,
                        // else the oldest one; a voice that has not sounded yet (t == 0, a note
                        // of this same block) is never cut — the new note is dropped instead
                        let victim = self
                            .voices
                            .iter()
                            .enumerate()
                            .filter(|(_, v)| v.alive && v.kind == VoiceKind::Resonator && v.t > 0)
                            .max_by_key(|(_, v)| (v.cut_at != u32::MAX, v.t))
                            .map(|(vi, _)| vi);
                        let vi = victim?;
                        let s = (self.voices[vi].res_slot as usize).min(MAX_RES_SLOTS - 1);
                        self.voices[vi].alive = false;
                        s
                    }
                };
                self.res_seq = self.res_seq.wrapping_add(1);
                let seed = self.res_seq.wrapping_mul(0x9E37_79B9) ^ (ch.id as u32).wrapping_mul(0x85EB_CA6B);
                let onset = self.res_onset.take().unwrap_or(ch.res);
                self.res_voices[slot].note_on(key, vel, &onset, seed);
                let res_pan = self.res_voices[slot].pan;
                let level = gain * crate::resonator::HEADROOM;
                let i = self.trigger(VoiceKind::Resonator, dest, idx, ch.id, delay, end, level, 1.0);
                let v = &mut self.voices[i];
                v.res_slot = slot as u16;
                v.key = key;
                v.tune = tune;
                v.pan = (pan + res_pan).clamp(-1.0, 1.0);
                Some(i)
            }
            VoiceKind::Synth | VoiceKind::Plugin | VoiceKind::Click { .. } => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger(&mut self, kind: VoiceKind, dest: Dest, chan: usize, chan_id: Id, delay: u32, end: NoteEnd, vel: f32, rate: f64) -> usize {
        // steal the oldest voice if the pool is full
        let idx = match self.voices.iter().position(|v| !v.alive) {
            Some(i) => i,
            None => (0..self.voices.len()).max_by_key(|&i| self.voices[i].t).unwrap_or(0),
        };
        self.voices[idx] = Voice {
            kind,
            dest,
            chan,
            chan_id,
            vel: vel.max(0.0),
            rate,
            delay,
            len: end.seconds().map_or(u32::MAX, |seconds| (seconds * self.sr) as u32),
            timed: matches!(end, NoteEnd::Timed(_)),
            alive: true,
            ..Voice::dead()
        };
        idx
    }

    /// Adds every live voice into its destination: a track buffer, an insert's input, or
    /// the click bus. Samples are stereo (the channel's pan is a balance).
    /// `bpm`: the tempo now (the sampler's LFOs and fit to tempo follow it).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        n: usize,
        tracks: &mut [(Vec<f32>, Vec<f32>)],
        inserts: &mut [InsertRt],
        click: &mut [f32],
        chans: &[ChanRt],
        track_dirty: &mut [bool],
        bpm: f64,
        live: bool,
    ) {
        let sr = self.sr;
        let bend = self.bend;
        let bpm = if bpm.is_finite() && bpm > 1.0 { bpm } else { 120.0 };
        // Inactive routes already have zeroed buffers.
        for fx in self.res_fx.iter_mut().filter_map(|s| s.effect.as_deref_mut()).filter(|fx| fx.needs_clear()) {
            fx.clear_input();
        }
        for v in self.voices.iter_mut().filter(|v| v.alive) {
            if live && crate::rt::rt_shed() {
                // realtime shed: unrendered voices stay alive and resume next block instead
                // of keeping a blown realtime budget burning
                break;
            }
            let bend = if v.held { bend } else { 1.0 };
            let start = (v.delay as usize).min(n);
            v.delay = v.delay.saturating_sub(n as u32);
            // channel gain × velocity, split by the channel's pan
            let (g, pan, g0, pan0, sample, piano, mb) = match chans.get(v.chan) {
                Some(c) => {
                    let on = if c.on { v.vel } else { 0.0 } * if v.kind == VoiceKind::Sample { c.smp.gain } else { 1.0 };
                    let mb = matches!(c.kind, VoiceKind::MusicBox).then(|| crate::musicbox::Params {
                        ring: c.mb_ring,
                        brightness: c.mb_brightness,
                        body: c.mb_body,
                        mechanical: c.mb_mechanical,
                        spread: c.mb_spread,
                        release: c.mb_release,
                    });
                    (
                        c.gain * on,
                        c.pan,
                        c.gain0 * on,
                        c.pan0,
                        c.sample.as_deref().map(|a| (a, c.smp, c.slices.as_deref())),
                        c.keys.as_deref().map(|b| (b, c.keys_release, c.keys_knobs)),
                        mb,
                    )
                }
                None if v.chan == NO_CHAN => (v.vel, 0.0, v.vel, 0.0, None, None, None),
                None => {
                    v.alive = false;
                    continue;
                }
            };
            // the note's own pan moves it from where the channel sits
            let (pan, pan0) = ((pan + v.pan).clamp(-1.0, 1.0), (pan0 + v.pan).clamp(-1.0, 1.0));
            let (pl, pr) = pan_gains(pan);
            let (gl, gr) = (g * pl, g * pr);
            // an automated channel gain or pan glides from the previous block's value
            let (pl0, pr0) = pan_gains(pan0);
            let (gl0, gr0) = (g0 * pl0, g0 * pr0);
            let inv_n = 1.0 / n.max(1) as f32;
            let side = |i: usize| -> (f32, f32) {
                let t = i as f32 * inv_n;
                (gl0 + (gl - gl0) * t, gr0 + (gr - gr0) * t)
            };
            let (out_l, out_r): (&mut [f32], &mut [f32]) = match v.dest {
                // the click bus is mono
                Dest::Click => (&mut click[..], &mut []),
                Dest::Track(t) => match tracks.get_mut(t) {
                    Some((l, r)) => {
                        track_dirty[t] = true;
                        (&mut l[..], &mut r[..])
                    }
                    None => {
                        v.alive = false;
                        continue;
                    }
                },
                Dest::Insert(k) => match inserts.get_mut(k) {
                    Some(ins) => {
                        ins.dirty = true;
                        (&mut ins.l[..], &mut ins.r[..])
                    }
                    None => {
                        v.alive = false;
                        continue;
                    }
                },
            };
            let stereo = !out_r.is_empty();
            if v.kind == VoiceKind::Keys {
                let Some((bank, release_override, knobs)) = piano else {
                    v.alive = false;
                    continue;
                };
                let Some(z) = bank.zone(v.zone) else {
                    v.alive = false;
                    continue;
                };
                let p = bank.pcm(z);
                // a key-release noise plays out; otherwise the channel's release (if set) or the region's
                let release = if release_override >= 0.0 { release_override } else { v.eg.release };
                // -60 dB after `release` seconds
                let coef = 10f32.powf(-3.0 / (release.max(0.005) * sr));
                let eg = v.eg;
                let (delay_n, attack_n, hold_n) = ((eg.delay * sr) as u32, (eg.attack * sr).max(0.001 * sr), (eg.hold * sr) as u32);
                // the decay falls 60 dB of the way to the sustain level in `decay` seconds
                let dcoef = if eg.decay > 0.0 { 10f32.powf(-3.0 / (eg.decay * sr)) } else { 0.0 };
                let looping = z.loop_len > 0.0;
                let (cut, choke) = (10f32.powf(-3.0 / (CUT_SECONDS * sr)), 10f32.powf(-3.0 / (CHOKE_SECONDS * sr)));
                // the tone shelf: a one-pole low-pass splits off the highs, which the tone scales
                let tone_a = 1.0 - (-std::f32::consts::TAU * crate::keys::TONE_HZ / sr).exp();
                // knobs glide over ~10 ms
                let glide = 1.0 - (-1.0 / (0.01 * sr)).exp();
                let noise_goal = if v.rel { knobs.noise } else { 1.0 };
                let flat = (knobs.tone - 1.0).abs() < 1e-6 && (v.k_tone - 1.0).abs() < 1e-6;
                let rate = v.rate * knobs.tune;
                for i in start..n {
                    if looping && (z.loop_mode == crate::sfz::LoopMode::Continuous || v.t < v.len) && v.pos >= z.loop_start + z.loop_len {
                        v.pos -= z.loop_len * ((v.pos - z.loop_start) / z.loop_len).floor();
                    }
                    if v.pos >= z.end {
                        v.alive = false;
                        break;
                    }
                    if v.cut_at != u32::MAX && v.t >= v.cut_at {
                        v.env *= if v.choked { choke } else { cut };
                        if v.env < 1e-4 {
                            v.alive = false;
                            break;
                        }
                    } else if v.t >= v.len {
                        v.env *= coef;
                        if v.env < 1e-4 {
                            v.alive = false;
                            break;
                        }
                    } else {
                        // the envelope advances while the note is held; a release starts from its level
                        match v.stage {
                            0 => {
                                v.lvl = 0.0;
                                if v.stage_t >= delay_n {
                                    v.stage = 1;
                                    v.stage_t = 0;
                                }
                            }
                            1 => {
                                v.lvl = (v.stage_t as f32 / attack_n).min(1.0);
                                if v.lvl >= 1.0 {
                                    v.stage = 2;
                                    v.stage_t = 0;
                                }
                            }
                            2 => {
                                v.lvl = 1.0;
                                if v.stage_t >= hold_n {
                                    v.stage = 3;
                                    v.stage_t = 0;
                                }
                            }
                            3 => {
                                v.lvl = eg.sustain + (v.lvl - eg.sustain) * dcoef;
                                if (v.lvl - eg.sustain).abs() < 1e-4 {
                                    v.lvl = eg.sustain;
                                    v.stage = 4;
                                }
                            }
                            _ => {}
                        }
                        v.stage_t += 1;
                        // a fully decayed note (an electric piano's tine) is over
                        if v.stage == 4 && eg.sustain <= 0.0 {
                            v.alive = false;
                            break;
                        }
                    }
                    let (mut x, mut y) = p.sample(v.pos);
                    v.k_width += (knobs.width - v.k_width) * glide;
                    v.k_noise += (noise_goal - v.k_noise) * glide;
                    if p.channels == 2 {
                        let (m, sd) = ((x + y) * 0.5, (x - y) * 0.5 * v.k_width);
                        (x, y) = (m + sd, m - sd);
                    }
                    if !flat {
                        v.k_tone += (knobs.tone - v.k_tone) * glide;
                        v.tlp.0 += tone_a * (x - v.tlp.0);
                        v.tlp.1 += tone_a * (y - v.tlp.1);
                        x = v.tlp.0 + v.k_tone * (x - v.tlp.0);
                        y = v.tlp.1 + v.k_tone * (y - v.tlp.1);
                    }
                    let a = v.lvl * v.env * v.k_noise;
                    let (gl, gr) = side(i);
                    out_l[i] += x * gl * a;
                    if stereo {
                        out_r[i] += y * gr * a;
                    }
                    v.pos += rate * bend as f64 * v.slide_tick();
                    v.t += 1;
                }
                continue;
            }
            if v.kind == VoiceKind::MusicBox {
                let mb = mb.unwrap_or_default();
                // −60 dB after `release` seconds
                let coef = 10f32.powf(-3.0 / (mb.release.max(0.005) * sr));
                for i in start..n {
                    // decayed into inaudibility on its own
                    if v.mb.spent() {
                        v.alive = false;
                        break;
                    }
                    if v.t >= v.len {
                        v.env *= coef;
                        if v.env < 1e-4 {
                            v.alive = false;
                            break;
                        }
                    }
                    let slide = v.slide_tick() as f32;
                    let y = v.mb.sample(bend * slide, sr);
                    let fade = (v.t as f32 / (0.001 * sr)).min(1.0) * v.env;
                    let (gl, gr) = side(i);
                    out_l[i] += y * gl * fade;
                    if stereo {
                        out_r[i] += y * gr * fade;
                    }
                    v.t += 1;
                }
                continue;
            }
            if v.kind == VoiceKind::Resonator {
                let slot = v.res_slot as usize;
                let Some(rv) = self.res_voices.get_mut(slot) else {
                    v.alive = false;
                    continue;
                };
                let res_p = chans.get(v.chan).map(|c| c.res).unwrap_or_default();
                let effect = res_fx_for(&mut self.res_fx, v.chan_id, v.dest);
                let mut effect = effect.filter(|fx| n <= fx.buf_l.len());
                // into the shared effects with the note's and the channel's pan added (one balance
                // law, as on the dry path): the effect's output then takes the channel's gain only
                let (vpl, vpr) = pan_gains(pan);
                let (vpl0, vpr0) = pan_gains(pan0);
                let fade_n = (0.0002 * sr).max(1.0);
                for i in start..n {
                    if v.t >= v.len {
                        rv.release();
                    }
                    if v.cut_at != u32::MAX && v.t >= v.cut_at {
                        rv.start_steal_fade();
                    }
                    if rv.spent() {
                        v.alive = false;
                        break;
                    }
                    let slide = v.slide_tick() as f32;
                    let fade = (v.t as f32 / fade_n).min(1.0);
                    let y = rv.sample(&res_p, bend * slide) * fade;
                    if let Some(fx) = effect.as_deref_mut() {
                        let a = y * v.vel;
                        let t = i as f32 * inv_n;
                        fx.buf_l[i] += a * (vpl0 + (vpl - vpl0) * t);
                        fx.buf_r[i] += a * (vpr0 + (vpr - vpr0) * t);
                        fx.dirty = true;
                    } else {
                        let (gl, gr) = side(i);
                        out_l[i] += y * gl;
                        if stereo {
                            out_r[i] += y * gr;
                        }
                    }
                    v.t += 1;
                }
                continue;
            }
            if v.kind == VoiceKind::Sample {
                let Some((a, m, slices)) = sample else {
                    v.alive = false;
                    continue;
                };
                // a slice whose markers moved or vanished while it played: the channel's region
                let slice = slices.filter(|sl| (v.slice as usize) < sl.len());
                let (lo, hi) = match slice {
                    Some(sl) => slice_region(sl, v.slice, a.frames),
                    None => region(m.start, m.end, a.frames),
                };
                // the audio was replaced under the sounding note (its pitch-keeping stretch is
                // ready, or the part changed and it is not yet): it goes on from the same point
                // of the part, at the new audio's transpose
                let src = a as *const crate::sources::Audio as usize;
                if src != v.src {
                    let (olo, ohi) = v.reg;
                    let x = ((v.pos - olo) / (ohi - olo).max(1.0)).clamp(0.0, 1.0);
                    v.pos = (lo + x * (hi - lo)).min(hi - 1.0);
                    v.rate = v.rate / v.m_rate * m.rate;
                    v.m_rate = m.rate;
                    v.src = src;
                }
                v.reg = (lo, hi);
                // the loop: notes with a note-off only (a step trigger would never end)
                let mut lp = m.loop_mode != 0 && slice.is_none() && v.len != u32::MAX;
                let (llo, lhi) = if lp {
                    let (a0, b0) = region(m.loop_start.max(m.start), m.loop_end.min(m.end), a.frames);
                    (a0.max(lo), b0.min(hi))
                } else {
                    (lo, hi)
                };
                lp &= lhi - llo >= 2.0;
                let ll = lhi - llo;
                let pingpong = lp && m.loop_mode == 2;
                // the forward loop's crossfade: the audio before the loop start (after the loop
                // end, reversed) fades in over the loop's last frames
                let xf = if lp && !pingpong {
                    let room = if m.reverse { a.frames as f64 - lhi } else { llo };
                    (m.loop_xfade * a.sr as f64).min(ll).min(room).max(0.0).floor()
                } else {
                    0.0
                };
                // fit to tempo: the part lasts `length` beats at the tempo now
                let fit = if m.length > 0.0 && slice.is_none() { (hi - lo) / a.sr as f64 * bpm / (60.0 * m.length) } else { 1.0 };
                let modded = m.modulated();
                let filt = m.filter != 0;
                let beat_step = bpm / 60.0 / sr as f64;
                let f_glide = 1.0 - (-1.0 / (0.001 * sr)).exp();
                let f_max = 0.45 * sr;
                let (del, att, hold, dec, rel) = (m.delay * sr, m.attack * sr, m.hold * sr, m.decay * sr, m.release * sr);
                // the envelope's level `t` samples into the note, before its note-off
                let held = |t: f32| -> f32 {
                    let t = t - del;
                    if t < 0.0 {
                        0.0
                    } else if t < att {
                        curve(t / att, m.attack_bend)
                    } else if t < att + hold {
                        1.0
                    } else if t < att + hold + dec {
                        1.0 - (1.0 - m.sustain) * curve((t - att - hold) / dec, m.decay_bend)
                    } else {
                        m.sustain
                    }
                };
                let shaped = del + att + hold + dec;
                // a note-off (`len`) starts the release from wherever the envelope was
                let released = m.env && v.len != u32::MAX;
                let from = if released { held(v.len as f32) } else { 0.0 };
                let cut = fall(CUT_SECONDS, sr);
                // a trimmed or reversed part starts and ends inside the waveform: fade its edges
                let edge = EDGE_SECONDS * sr;
                // a slice ends inside a sound (a kick's tail): a longer fade than the start's, which
                // must keep the attack sharp
                let edge_tail = if slice.is_some() { SLICE_TAIL_SECONDS * sr } else { edge };
                // and its start a shorter one than a trimmed region's: the attack is right there
                let edge_head = if slice.is_some() { SLICE_HEAD_SECONDS * sr } else { edge };
                let note_edge = (edge.min(v.len as f32)).recip();
                let (edge_in, edge_out) = (slice.is_some() || m.reverse || m.edge_in, slice.is_some() || m.reverse || m.edge_out);
                let step = v.rate * bend as f64 * fit;
                let span = (hi - lo - 1.0).max(0.0);
                let fade_in = (m.fade_in * a.sr as f64).min(span);
                let fade_out = (m.fade_out * a.sr as f64).min(span);
                let in_scale = if fade_in > 0.0 { fade_in.recip() } else { 0.0 };
                let out_scale = if fade_out > 0.0 { fade_out.recip() } else { 0.0 };
                // without the envelope a sized note stops at its end (declicked); with it, it releases.
                // A looping note without it fades out over a few ms from its note-off.
                let stops = v.timed && !m.env && !lp;
                let gate = lp && !m.env;
                for i in start..n {
                    if lp {
                        if pingpong {
                            let top = lhi - 1.0;
                            if !v.back && v.pos > top {
                                v.pos = (2.0 * top - v.pos).max(llo);
                                v.back = true;
                                v.looped = true;
                            } else if v.back && v.pos < llo {
                                v.pos = (2.0 * llo - v.pos).min(top);
                                v.back = false;
                                v.looped = true;
                            }
                        } else if (!m.reverse && v.pos >= lhi) || (m.reverse && v.pos < llo) {
                            v.pos = llo + (v.pos - llo).rem_euclid(ll);
                            v.looped = true;
                        }
                    }
                    if (stops && v.t >= v.len) || v.pos < lo || v.pos >= hi {
                        v.alive = false;
                        break;
                    }
                    let t = v.t as f32;
                    let shape = if !m.env {
                        1.0
                    } else if released && v.t >= v.len {
                        let x = (t - v.len as f32) / rel.max(1.0);
                        if x >= 1.0 {
                            v.alive = false;
                            break;
                        }
                        from * (1.0 - curve(x, m.release_bend))
                    } else {
                        held(t)
                    };
                    if v.t >= v.cut_at || (gate && v.t >= v.len) {
                        v.env *= cut;
                    }
                    // decayed to nothing or cut: the voice is over
                    if v.env < 1e-4 || (m.env && m.sustain <= 0.0 && t >= shaped) {
                        v.alive = false;
                        break;
                    }
                    let mut fade = shape * v.env;
                    let from_start = if m.reverse { hi - 1.0 - v.pos } else { v.pos - lo };
                    let to_end = if m.reverse { v.pos - lo } else { hi - v.pos };
                    let edge_start = if edge_in { (t / edge_head).min(1.0) } else { 1.0 };
                    // a looping note never reaches the part's end, and after the first lap its start is
                    // the loop's
                    let edge_end = if edge_out && !lp { (to_end / step.max(1e-9) / edge_tail as f64).min(1.0) as f32 } else { 1.0 };
                    let fade_start = if in_scale > 0.0 && !v.looped { (from_start * in_scale).clamp(0.0, 1.0) as f32 } else { 1.0 };
                    let fade_end = if out_scale > 0.0 && !lp {
                        let remaining = if m.reverse { to_end } else { to_end - 1.0 };
                        (remaining * out_scale).clamp(0.0, 1.0) as f32
                    } else {
                        1.0
                    };
                    fade *= edge_start.min(fade_start);
                    let note_end = if stops { ((v.len - v.t) as f32 * note_edge).min(1.0) } else { 1.0 };
                    fade *= edge_end.min(fade_end).min(note_end);
                    let (mut x, mut y) = a.sample(v.pos);
                    if xf > 0.0 {
                        let (w, other) =
                            if m.reverse { ((llo + xf - v.pos) / xf, v.pos + ll) } else { ((v.pos - (lhi - xf)) / xf, v.pos - ll) };
                        if w > 0.0 {
                            let w = w.min(1.0) as f32;
                            let (x2, y2) = a.sample(other);
                            x += (x2 - x) * w;
                            y += (y2 - y) * w;
                        }
                    }
                    if m.swap {
                        (x, y) = (y, x);
                    }
                    if m.invert {
                        (x, y) = (-x, -y);
                    }
                    // modulation: envelopes from the note-on (released at the note-off), LFOs on
                    // the beat clock started at the note-on
                    let (mut pitch, mut pan_by) = (1.0f64, 0.0f32);
                    if modded {
                        let (len, beats) = (v.len, v.beats);
                        let st = m.pitch_env.level_by(t, len, sr) + m.pitch_lfo.value_by(beats, t, sr, bpm);
                        if st != 0.0 {
                            pitch = (st as f64 / 12.0).exp2();
                        }
                        pan_by = m.pan_env.level_by(t, len, sr) + m.pan_lfo.value_by(beats, t, sr, bpm);
                        if m.vol_lfo.on() {
                            // tremolo: full level at the LFO's top, 1 − depth at its bottom (the
                            // depth fades in with the LFO)
                            let l = &m.vol_lfo;
                            fade *= 1.0 - l.amount * (l.ramp(t, sr) - l.value(beats, t, sr, bpm)) * 0.5;
                        }
                    }
                    if filt {
                        // the cutoff (modulated) is worked out every 16 samples; `g` glides to it
                        if v.t & 15 == 0 || v.fg < 0.0 {
                            let st =
                                if modded { m.filter_env.level_by(t, v.len, sr) + m.filter_lfo.value_by(v.beats, t, sr, bpm) } else { 0.0 };
                            let fc = (m.cutoff * (st / 12.0).exp2()).clamp(20.0, f_max);
                            v.fg_to = (std::f32::consts::PI * fc / sr).tan();
                            if v.fg < 0.0 {
                                v.fg = v.fg_to;
                            }
                        }
                        v.fg += (v.fg_to - v.fg) * f_glide;
                        let (g, k) = (v.fg, m.damping);
                        let a1 = 1.0 / (1.0 + g * (g + k));
                        let (a2, a3) = (g * a1, g * g * a1);
                        let svf = |x: f32, s: &mut [f32]| -> f32 {
                            let v3 = x - s[1];
                            let v1 = a1 * s[0] + a2 * v3;
                            let v2 = s[1] + a2 * s[0] + a3 * v3;
                            s[0] = 2.0 * v1 - s[0];
                            s[1] = 2.0 * v2 - s[1];
                            // no denormals in a decaying state
                            if s[0].abs() < 1e-20 {
                                s[0] = 0.0;
                            }
                            if s[1].abs() < 1e-20 {
                                s[1] = 0.0;
                            }
                            match m.filter {
                                1 => v2,
                                2 => k * v1,
                                _ => x - k * v1 - v2,
                            }
                        };
                        let (sl, sr2) = v.svf.split_at_mut(2);
                        x = svf(x, sl);
                        y = svf(y, sr2);
                    }
                    if modded {
                        v.beats += beat_step;
                    }
                    let (gl, gr) = if pan_by != 0.0 {
                        let at = i as f32 * inv_n;
                        let (pl, pr) = pan_gains((pan0 + (pan - pan0) * at + pan_by).clamp(-1.0, 1.0));
                        let gg = g0 + (g - g0) * at;
                        (gg * pl, gg * pr)
                    } else {
                        side(i)
                    };
                    out_l[i] += x * gl * fade;
                    if stereo {
                        out_r[i] += y * gr * fade;
                    }
                    let step = step * v.slide_tick() * pitch;
                    let back = if pingpong { v.back } else { m.reverse };
                    v.pos += if back { -step } else { step };
                    v.t += 1;
                }
                continue;
            }
            // the metronome click
            let VoiceKind::Click { accent, sound } = v.kind else {
                v.alive = false;
                continue;
            };
            let (freq, attack, decay, peak) = match sound {
                MetronomeSound::Classic => (if accent { 1760.0 } else { 1320.0 }, 0.002, 0.048, 0.22),
                MetronomeSound::Wood => (if accent { 1180.0 } else { 850.0 }, 0.001, 0.030, 0.32),
                MetronomeSound::SoftPulse => (if accent { 880.0 } else { 660.0 }, 0.004, 0.052, 0.23),
            };
            let step = freq / sr;
            for i in start..n {
                let t = v.t as f32 / sr;
                v.phase = (v.phase + step).fract();
                let phase = v.phase * std::f32::consts::TAU;
                let wave = match sound {
                    MetronomeSound::Classic => {
                        if v.phase < 0.5 {
                            1.0
                        } else {
                            -1.0
                        }
                    }
                    MetronomeSound::Wood => 0.72 * phase.sin() + 0.28 * (3.0 * phase).sin(),
                    MetronomeSound::SoftPulse => phase.sin(),
                };
                let a = if t < attack { exp_ramp(0.0001, peak, t, attack) } else { exp_ramp(peak, 0.0001, t - attack, decay) };
                let (gl, gr) = side(i);
                out_l[i] += wave * a * gl;
                if stereo {
                    out_r[i] += wave * a * gr;
                }
                v.t += 1;
                if t > 0.06 {
                    v.alive = false;
                    break;
                }
            }
        }
        // Process each route independently, including tails after its notes end.
        let inv_n = 1.0 / n.max(1) as f32;
        for slot in &mut self.res_fx {
            let Some(fx) = slot.effect.as_deref_mut().filter(|fx| fx.active()) else { continue };
            let Some(c) = chans.iter().find(|c| c.id == slot.route.chan) else { continue };
            let len = n.min(fx.buf_l.len());
            fx.process(len, &c.res, bpm);
            if !c.on && c.gain0 == 0.0 {
                continue;
            }
            let (out_l, out_r): (&mut [f32], &mut [f32]) = match slot.out {
                Dest::Track(t) => match tracks.get_mut(t) {
                    Some((l, r)) => {
                        track_dirty[t] = true;
                        (&mut l[..], &mut r[..])
                    }
                    None => continue,
                },
                Dest::Insert(k) => match inserts.get_mut(k) {
                    Some(ins) => {
                        ins.dirty = true;
                        (&mut ins.l[..], &mut ins.r[..])
                    }
                    None => continue,
                },
                Dest::Click => continue,
            };
            // the channel's pan was applied per voice on the way in (added to the note's)
            let g1 = if c.on { c.gain } else { 0.0 };
            let g0 = if c.on { c.gain0 } else { 0.0 };
            for i in 0..len {
                let g = g0 + (g1 - g0) * (i as f32 * inv_n);
                out_l[i] += fx.buf_l[i] * g;
                out_r[i] += fx.buf_r[i] * g;
            }
        }
    }
}

/// The bend factor of an envelope tension −1..1 for [`curve`]: 1 is straight, 1/8..8 the extremes.
#[inline]
pub fn bend(tension: f32) -> f32 {
    8f32.powf(tension.clamp(-1.0, 1.0))
}

/// A segment's progress 0..1 at `x` 0..1 of its time, bent by `g` (1 = straight, below 1 rises
/// early, above 1 rises late). One division, so it is cheap per sample.
#[inline]
pub fn curve(x: f32, g: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x / (x + g * (1.0 - x))
}

/// Per-sample factor that falls 60 dB in `seconds`.
#[inline]
fn fall(seconds: f32, sr: f32) -> f32 {
    10f32.powf(-3.0 / (seconds.max(0.0005) * sr))
}

/// The frames `[lo, hi)` a sampler plays: fractions of the file, at least one frame.
#[inline]
/// Frames of slice `i`: from its marker to the next one (the last one to the end of the file).
fn slice_region(slices: &[f32], i: u16, frames: usize) -> (f64, f64) {
    let i = i as usize;
    let end = slices.get(i + 1).copied().unwrap_or(1.0);
    region(slices[i], end, frames)
}

pub(crate) fn region(start: f32, end: f32, frames: usize) -> (f64, f64) {
    let n = frames as f64;
    let lo = (start as f64 * n).floor().clamp(0.0, (n - 1.0).max(0.0));
    let hi = (end as f64 * n).ceil().clamp(lo + 1.0, n.max(lo + 1.0));
    (lo, hi)
}

#[cfg(test)]
mod resonator_pool_tests {
    use super::*;

    fn resonator_chan() -> ChanRt {
        ChanRt {
            id: 7,
            kind: VoiceKind::Resonator,
            sample: None,
            smp: crate::rt::SmpRt::default(),
            slices: None,
            keys: None,
            keys_release: -1.0,
            keys_sw: None,
            keys_auto: None,
            keys_dynamics: 1.0,
            keys_knobs: crate::rt::KeysKnobs::from_state(&crate::model::KeysState::default()),
            keys_strings: &[],
            mb_ring: 0.0,
            mb_brightness: 0.0,
            mb_body: 0.0,
            mb_mechanical: 0.0,
            mb_spread: 0.0,
            mb_release: 0.0,
            res: crate::resonator::Params::default(),
            root: 60,
            gain: 1.0,
            pan: 0.0,
            gain0: 1.0,
            pan0: 0.0,
            on: true,
            insert: None,
            heard: None,
            midi_out: None,
            home: 0,
            func: crate::model::ChanFunc::default(),
        }
    }

    fn fill(pool: &mut VoicePool, ch: &ChanRt) {
        for k in 0..MAX_RES_ACTIVE as u8 {
            assert!(pool.note(ch, 0, Dest::Track(0), 0, NoteEnd::Timed(4.0), 30 + k, 0.8, 1.0, 0.0, 0.0));
        }
    }

    fn cut(pool: &VoicePool) -> Vec<u32> {
        pool.voices.iter().filter(|v| v.alive && v.kind == VoiceKind::Resonator && v.cut_at != u32::MAX).map(|v| v.cut_at).collect()
    }

    /// The 33rd overlapping note steals the oldest voice, and its 6 ms fade starts where the new
    /// note does: 900 samples into the block, not at the block's start.
    #[test]
    fn a_steal_fades_out_at_the_replacing_notes_onset() {
        let ch = resonator_chan();
        let mut pool = VoicePool::new(48_000.0);
        fill(&mut pool, &ch);
        assert!(cut(&pool).is_empty(), "32 voices fit");
        assert!(pool.note(&ch, 0, Dest::Track(0), 900, NoteEnd::Timed(4.0), 100, 0.8, 1.0, 0.0, 0.0));
        assert_eq!(cut(&pool), vec![900]);

        let mut pool = VoicePool::new(48_000.0);
        fill(&mut pool, &ch);
        assert!(pool.note(&ch, 0, Dest::Track(0), 0, NoteEnd::Timed(4.0), 100, 0.8, 1.0, 0.0, 0.0));
        assert_eq!(cut(&pool), vec![0], "a replacement at once fades the victim at once");
    }

    /// A chord landing on a full pool fades the voices it steals instead of cutting any: every
    /// stolen voice keeps its slot through its fade, and nothing that just started is killed.
    #[test]
    fn a_chord_on_a_full_pool_never_hard_cuts_a_voice() {
        let ch = resonator_chan();
        let mut pool = VoicePool::new(48_000.0);
        fill(&mut pool, &ch);
        for k in 0..16u8 {
            assert!(pool.note(&ch, 0, Dest::Track(0), 0, NoteEnd::Timed(4.0), 100 + k, 0.8, 1.0, 0.0, 0.0));
        }
        let alive = pool.voices.iter().filter(|v| v.alive && v.kind == VoiceKind::Resonator).count();
        assert_eq!(alive, MAX_RES_SLOTS, "every voice still sounds (16 of them fading)");
        assert_eq!(cut(&pool).len(), 16);
        // one more note than the slots hold: with only fresh voices left it is dropped, not a cut
        let _ = pool.note(&ch, 0, Dest::Track(0), 0, NoteEnd::Timed(4.0), 120, 0.8, 1.0, 0.0, 0.0);
        let alive = pool.voices.iter().filter(|v| v.alive && v.kind == VoiceKind::Resonator).count();
        assert_eq!(alive, MAX_RES_SLOTS);
    }

    /// A sequenced note's onset parameters (its automation at its own beat) win over the
    /// channel's current ones, and only for that note.
    #[test]
    fn onset_parameters_are_used_once() {
        let ch = resonator_chan();
        let mut pool = VoicePool::new(48_000.0);
        pool.res_onset = Some(crate::resonator::Params { exciter: 1, ..ch.res });
        assert!(pool.note(&ch, 0, Dest::Track(0), 0, NoteEnd::Timed(1.0), 60, 0.8, 1.0, 0.0, 0.0));
        assert!(pool.res_onset.is_none(), "taken by the note");
    }
}
