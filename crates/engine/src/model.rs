//! The project: everything that is saved, undone, and shared between the GUI and the CLI.
//!
//! Plain data. The engine thread owns the one true copy; the UI and the CLI see
//! JSON snapshots of it and change it only through [`crate::ops::Op`]s.
//!
//! Units, so nobody has to guess:
//! * time on the playlist is in **beats** (quarter notes), `f64`;
//! * pattern notes are in **steps** (sixteenths), `f32`;
//! * fades are in **seconds** (they belong to the audio, not the grid);
//! * `vol` is a **fader position** 0..1, gain = 2·t³ (0.7937 ≈ 0 dB, 1.0 ≈ +6 dB);
//! * clip `gain` is in **dB**, `pan` is -1..1.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub type Id = u64;

/// Fader position that gives unity gain.
pub const VOL_UNITY: f32 = 0.7937;
/// Beats shown on the playlist. The arrangement may not go past this: 512 bars of 4/4,
/// 11:46 at 174 BPM, 17 minutes at 120. Nothing is allocated per beat, so the limit
/// only bounds the playlist's scroll width (≈200k px at the deepest zoom).
pub const TOTAL_BEATS: f64 = 2048.0;
/// How far (beats) a clip may run past a bar line before the song gets that extra bar: a 16th.
pub const SONG_END_SLACK: f64 = 0.25;

pub fn fader_gain(t: f32) -> f32 {
    2.0 * t * t * t
}

/// At most this many characters per song-info field (the op clamps on the way in, so a
/// hand-edited or scripted file cannot smuggle in a megabyte-long title).
pub const MAX_META_LEN: usize = 120;

/// The song info ("Project info"): what the musician says the song is. Exported files carry
/// it as their tags — the video's WebM/MP4 title/artist/license, the MP3's ID3 title/artist
/// (the license rides in the comment slot there; ID3 has no license field). Older projects
/// have none, and every field is optional: a tag only lands in the file when it is set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMeta {
    /// The song's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Who made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    /// The song's license, e.g. "CC BY 4.0" or "All rights reserved".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

impl ProjectMeta {
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.creator.is_none() && self.license.is_none()
    }

    /// The fields as they are stored: trimmed, empty → `None`, each clamped to
    /// [`MAX_META_LEN`] characters. The op and `migrate` (so every open) go through here.
    pub fn sanitized(mut self) -> Self {
        for f in [&mut self.title, &mut self.creator, &mut self.license] {
            let s = f.take().map(|s| s.trim().chars().take(MAX_META_LEN).collect()).filter(|s: &String| !s.is_empty());
            *f = s;
        }
        self
    }
}

/// The project format `migrate` brings a file up to. 3: the Reverb's Decay reaches 20 s
/// (was 6 s), so automation of it (stored normalised over the range) is rescaled once.
/// 4: tempo points (the tempo map). 5: signature points (mid-song meter changes). 6: clip
/// warp markers. 7: `cc_maps` (MIDI learn). 8: CC map curve + smoothing (mapping formulas).
/// 9: `meta`, the song info (title, creator, license) that exported files carry as their tags.
/// A build drops fields it does not know (serde
/// ignores them), so a round-trip through an older app loses them silently and the version
/// it leaves behind is the only trace — `open` warns about files saved by a newer app.
pub const PROJECT_VERSION: u32 = 9;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub version: u32,
    pub bpm: f64,
    /// Tempo points over the song (a tempo map). Empty = the constant [`Project::bpm`]
    /// everywhere. Sorted by beat on the way in; before the first point the tempo is `bpm`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tempo_points: Vec<TempoPoint>,
    /// Signature points over the song (mid-song meter changes). Empty = 4/4 everywhere.
    /// Sorted by beat on the way in; before the first point a bar is [`BAR_BEATS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sig_points: Vec<SigPoint>,
    pub tracks: Vec<Track>,
    /// `inserts[0]` is always the master (id 0).
    pub inserts: Vec<Insert>,
    pub patterns: Vec<Pattern>,
    pub sources: Vec<Source>,
    pub clips: Vec<Clip>,
    #[serde(rename = "loop")]
    pub loop_range: Option<LoopRange>,
    /// Automation envelopes; played by clips of kind `auto`.
    #[serde(default)]
    pub automations: Vec<Automation>,
    /// Take groups with their comps; played by clips of kind `comp`.
    #[serde(default)]
    pub comps: Vec<Comp>,
    /// Channel Rack rows, shared by every pattern (notes refer to them by `ch`).
    #[serde(default)]
    pub channels: Vec<Channel>,
    /// The lyrics notebook ("Notatnik"): pages of text where one line is one bar.
    #[serde(default)]
    pub notebook: Notebook,
    /// Named time markers on the Playlist ruler (FL Studio's time markers, Ableton's locators):
    /// sorted by position. Older projects have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    /// Musical key for the piano roll and the note transforms (0 = C … 11 = B).
    /// `None` = no key set: scale-aware tools stay pitch-neutral.
    #[serde(default)]
    pub key: Option<u8>,
    /// Which pitches are in (`pitch::scale_mask` id: 0 chromatic, 1 major, 2 natural
    /// minor, 3 major pentatonic, 4 minor pentatonic, 5 harmonic minor, 6 blues, 7 dorian,
    /// 8 phrygian, 9 phrygian dominant, 10 lydian, 11 mixolydian). Meaningful once `key` is set.
    #[serde(default = "major_scale")]
    pub scale: u32,
    /// Pairs of inserts the mix assistant no longer reports as masking each other
    /// (`crate::masking`), sorted within the pair, no repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_ignore: Vec<[Id; 2]>,
    /// Live MIDI CC → parameter bindings ("MIDI learn"). At most one map per CC
    /// number; a CC the keyboard already uses (see [`RESERVED_CCS`]) is refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cc_maps: Vec<MidiMap>,
    /// The song info ("Project info"): title, creator, license — exported files' tags.
    /// Older projects have none, and an all-empty info serializes to nothing.
    #[serde(default, skip_serializing_if = "ProjectMeta::is_empty")]
    pub meta: ProjectMeta,
    /// Next id handed out by [`Project::alloc_id`]. Ids are never reused.
    pub next_id: Id,
}

/// BPM limits of a tempo point, enforced on the way in and trusted by the audio compile.
pub const MIN_TEMPO_BPM: f64 = 20.0;
pub const MAX_TEMPO_BPM: f64 = 300.0;
/// The project's base BPM (`SetBpm`) may go past the point limit: it is the constant case,
/// not an explicit point, and the compile must keep it (clamping a 480 BPM project to the
/// point maximum would slow every constant-tempo path).
pub const MAX_BASE_BPM: f64 = 999.0;
/// At most this many tempo points per project (the compile trusts the write path's bound).
pub const MAX_TEMPO_POINTS: usize = 4096;
/// At most this many signature points per project (the compile trusts the write path's bound).
pub const MAX_SIG_POINTS: usize = 1024;
/// The largest [`SigPoint::num`] (a bar of at most 32 units).
pub const MAX_SIG_NUM: u8 = 32;
/// Legal [`SigPoint::den`] values. Every choice keeps a bar on the step grid exactly
/// (a bar is `16·num/den` steps, a whole number), and every bar length a dyadic beat
/// count — bar boundaries are exact in floating point, so the metronome's comparisons
/// need no fuzz.
pub const SIG_DENS: [u8; 5] = [1, 2, 4, 8, 16];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoopRange {
    pub a: f64,
    pub b: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: Id,
    pub name: String,
    pub color: String,
    pub muted: bool,
    pub solo: bool,
    pub arm: bool,
    pub vol: f32,
    /// Lane height in px. UI state, but it is saved with the song like in FL.
    pub h: f32,
    /// Mixer insert id this track plays into.
    pub insert: Id,
    /// Instrument icon id shown in the lane header (UI only); older songs have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

fn width_unity() -> f32 {
    1.0
}

impl Track {
    /// A track at unity, unmuted, with the default lane height, heard on the master:
    /// set what differs (`h`, `icon`, `insert`) at the call site.
    pub fn new(id: Id, name: impl Into<String>, color: impl Into<String>, insert: Id) -> Self {
        Self {
            id,
            name: name.into(),
            color: color.into(),
            muted: false,
            solo: false,
            arm: false,
            vol: VOL_UNITY,
            h: 56.0,
            insert,
            icon: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Insert {
    pub id: Id,
    pub name: String,
    pub color: String,
    pub vol: f32,
    pub pan: f32,
    /// Stereo width, 0 mono .. 1 unchanged .. 2 extra wide (old projects: 1).
    #[serde(default = "width_unity")]
    pub width: f32,
    pub muted: bool,
    pub solo: bool,
    pub fx: Vec<Fx>,
    /// Post-fader sends to other inserts (FL Studio's mixer routing, see `crate::routing`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sends: Vec<InsertSend>,
    /// The output also goes to the master (the default). Off: it goes only where it sends
    /// ("route to this track only").
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub master: bool,
    /// The track's own EQ and filter (FL's mixer-track EQ), after the effects, before the
    /// width, pan and fader. Flat by default; old projects have none.
    #[serde(default, skip_serializing_if = "StripEq::is_flat_default")]
    pub eq: StripEq,
}

/// How steep the strip EQ's high- and low-pass are: 12, 24 or 48 dB per octave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterSlope {
    Gentle,
    #[default]
    Normal,
    Hard,
}

impl FilterSlope {
    /// Second-order sections in each filter (12 dB/oct apiece).
    pub fn stages(self) -> usize {
        match self {
            FilterSlope::Gentle => 1,
            FilterSlope::Normal => 2,
            FilterSlope::Hard => 4,
        }
    }
}

/// A mixer insert's built-in EQ: a low shelf, a mid bell and a high shelf (gain in dB, corner
/// in Hz), then a high-pass and a low-pass. `hp` at [`StripEq::HP_OFF`] or below and `lp` at
/// [`StripEq::LP_OFF`] or above leave that filter out.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StripEq {
    /// The whole section (bands and filters); off it is bypassed.
    pub on: bool,
    pub lo: f32,
    pub lo_f: f32,
    pub mid: f32,
    pub mid_f: f32,
    pub hi: f32,
    pub hi_f: f32,
    pub hp: f32,
    pub lp: f32,
    pub slope: FilterSlope,
}

impl Default for StripEq {
    fn default() -> Self {
        Self {
            on: true,
            lo: 0.0,
            lo_f: 100.0,
            mid: 0.0,
            mid_f: 1000.0,
            hi: 0.0,
            hi_f: 8000.0,
            hp: Self::HP_OFF,
            lp: Self::LP_OFF,
            slope: FilterSlope::Normal,
        }
    }
}

/// One automatable strip EQ parameter: its id (`AutoTarget::InsertEq::param`), range and scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripEqParam {
    pub id: &'static str,
    pub min: f32,
    pub max: f32,
    /// Logarithmic (frequencies) or linear (gains).
    pub log: bool,
}

impl StripEq {
    /// Band gain range, dB.
    pub const GAIN: f32 = 18.0;
    pub const HP_OFF: f32 = 20.0;
    pub const LP_OFF: f32 = 20_000.0;
    /// Q of the mid bell (about two octaves wide) and of the shelves.
    pub const MID_Q: f32 = 0.7;
    pub const SHELF_Q: f32 = 0.707;
    pub const PARAMS: [StripEqParam; 8] = [
        StripEqParam { id: "lo", min: -Self::GAIN, max: Self::GAIN, log: false },
        StripEqParam { id: "loF", min: 20.0, max: 1000.0, log: true },
        StripEqParam { id: "mid", min: -Self::GAIN, max: Self::GAIN, log: false },
        StripEqParam { id: "midF", min: 100.0, max: 10_000.0, log: true },
        StripEqParam { id: "hi", min: -Self::GAIN, max: Self::GAIN, log: false },
        StripEqParam { id: "hiF", min: 1000.0, max: 20_000.0, log: true },
        StripEqParam { id: "hp", min: Self::HP_OFF, max: Self::LP_OFF, log: true },
        StripEqParam { id: "lp", min: Self::HP_OFF, max: Self::LP_OFF, log: true },
    ];

    /// Index of an automatable parameter in [`StripEq::PARAMS`].
    pub fn param_index(id: &str) -> Option<usize> {
        Self::PARAMS.iter().position(|p| p.id == id)
    }

    /// The parameter's value (in its own unit) for a normalized 0..1 position.
    pub fn denorm(idx: usize, v: f32) -> f32 {
        let p = Self::PARAMS[idx];
        let v = v.clamp(0.0, 1.0);
        if p.log {
            p.min * (p.max / p.min).powf(v)
        } else {
            p.min + v * (p.max - p.min)
        }
    }

    /// The normalized 0..1 position of a value.
    pub fn norm(idx: usize, x: f32) -> f32 {
        let p = Self::PARAMS[idx];
        let x = x.clamp(p.min, p.max);
        if p.log {
            (x / p.min).ln() / (p.max / p.min).ln()
        } else {
            (x - p.min) / (p.max - p.min)
        }
    }

    pub fn get(&self, idx: usize) -> f32 {
        [self.lo, self.lo_f, self.mid, self.mid_f, self.hi, self.hi_f, self.hp, self.lp][idx]
    }

    pub fn set(&mut self, idx: usize, x: f32) {
        let f = match idx {
            0 => &mut self.lo,
            1 => &mut self.lo_f,
            2 => &mut self.mid,
            3 => &mut self.mid_f,
            4 => &mut self.hi,
            5 => &mut self.hi_f,
            6 => &mut self.hp,
            _ => &mut self.lp,
        };
        *f = x;
    }

    /// Every value finite and in range (a project from elsewhere may hold anything).
    pub fn sanitized(mut self) -> Self {
        let d = Self::default();
        for (i, p) in Self::PARAMS.iter().enumerate() {
            let x = self.get(i);
            self.set(i, if x.is_finite() { x.clamp(p.min, p.max) } else { d.get(i) });
        }
        self
    }

    /// Changes nothing: off, or every band at 0 dB and both filters out.
    pub fn is_flat(&self) -> bool {
        !self.on || (self.lo == 0.0 && self.mid == 0.0 && self.hi == 0.0 && self.hp <= Self::HP_OFF && self.lp >= Self::LP_OFF)
    }

    /// Exactly the default (not written to the project file).
    pub fn is_flat_default(&self) -> bool {
        *self == Self::default()
    }
}

/// One send of an insert: the insert it feeds and the level (linear, 0..=2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InsertSend {
    pub to: Id,
    pub gain: f32,
}

fn yes() -> bool {
    true
}
fn is_yes(b: &bool) -> bool {
    *b
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FxKind {
    Eq,
    Comp,
    Sat,
    Delay,
    Reverb,
    Limit,
    Fet,
    Deess,
    Tune,
    Denoise,
    Voice,
    Rider,
    /// Tempo-locked slow-down (`dsp::halftime`).
    Half,
    /// Time and volume maps over a two-bar buffer (`dsp::warp`).
    Warp,
    /// Tempo-synced ducking curves, Warp's volume map behind a Kickstart-style panel (`dsp::pump`).
    Pump,
    /// Modulated delay voices: Chorus, Ensemble, Vibrato (`dsp::modulation`).
    Chorus,
    /// Swept all-pass stages with feedback (`dsp::modulation`).
    Phaser,
    /// Noise gate / downward expander / ducker with hysteresis, hold and look-ahead (`dsp::gate`).
    Gate,
    /// Resonant filter (SVF, ladder, DJ) moved by an LFO or an envelope follower (`dsp::filter`).
    Filter,
    /// Width, mono-safe spread, bass mono, gain, balance, polarity (`dsp::stereo`).
    Stereo,
    /// Loudness, true peak, spectrum and stereo field; passes the sound unchanged (`dsp::loudness`).
    Analyzer,
    /// Three-band upward + downward compression, the "OTT" sound (`dsp::multiband`).
    Multiband,
    /// Lo-fi character: noise, wobble, drive, digital and tape wear under one Magnitude (`dsp::patina`).
    Patina,
    /// Creative transformer: granular cloud, a resonator bank tuned to the song's key and a
    /// pitch-shifting diffuse feedback network, under four macros (`dsp::bloom`).
    Bloom,
    /// Mastering chain: tone EQ, three-band glue, width, clipper, true-peak limiter; set from a
    /// whole-song listen (`dsp::master`, `mastering`).
    Master,
    /// Shows the chord the insert plays now and the next one, on piano and guitar; passes the
    /// sound unchanged (`chord_coach`).
    Chords,
    /// Hybrid ZDF-SVF channel vocoder and LPC vocal-tract engine (`dsp::vocoder`).
    Vocoder,
    /// A hosted plugin (VST3 or LV2, see [`PluginRef::format`]). Written as `"plugin"`;
    /// projects from before LV2 support say `"vst3"`, which still loads.
    #[serde(alias = "vst3")]
    Plugin,
}

impl FxKind {
    /// Whether the effect can listen to another insert ([`Fx::key`]): the Compressor's and the
    /// Gate's detectors, the Filter's envelope follower, the EQ's dynamic bands (each through its
    /// own band-pass: a band ducks while the key is loud *there*), Pump's trigger, and the
    /// Vocoder's carrier or modulator sidechain.
    pub fn takes_key(self) -> bool {
        matches!(self, FxKind::Comp | FxKind::Gate | FxKind::Filter | FxKind::Eq | FxKind::Pump | FxKind::Vocoder)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fx {
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: FxKind,
    pub bypass: bool,
    /// Dry/wet: 1 = fully processed (default), 0 = dry.
    #[serde(default = "one")]
    pub mix: f32,
    /// Index into the built-in preset list this was last loaded from (UI shows `*` when edited).
    #[serde(default)]
    pub preset: Option<u32>,
    /// Built-in effects: parameter id -> value in the parameter's own unit (see [`crate::fx::params`]).
    #[serde(default)]
    pub params: BTreeMap<String, f64>,
    /// EQ only: up to 24 bands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bands: Option<Vec<EqBand>>,
    /// Hosted plugins only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginRef>,
    /// Warp only: its time and volume map slots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maps: Option<WarpMaps>,
    /// Sidechain ([`FxKind::takes_key`]): an insert whose post-fader output drives this
    /// effect's detector instead of its own input (a kick ducking the bass). Not the master,
    /// not its own insert; checked by `putFx` so the routing stays a DAG.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Id>,
    /// Master only: what its last whole-song listen measured and decided (`mastering::listen`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<MasterListen>,
}

/// A Master's whole-song listen: the song as it reaches the effect, the decisions taken, and
/// the result measured through the effect. Shown by the effect's window; kept in the project
/// so reopening it still explains the settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterListen {
    /// Length of audio heard, seconds.
    pub seconds: f64,
    /// Target index (`dsp::master::TARGETS`) the settings were made for.
    pub target: u32,
    /// The input: integrated loudness (LUFS), true peak (dBTP), loudness range (LU).
    pub in_lufs: f64,
    pub in_tp: f64,
    pub in_lra: f64,
    /// The output with the settings applied.
    pub out_lufs: f64,
    pub out_tp: f64,
    pub out_lra: f64,
    /// Input spectrum minus the reference balance, dB, one value per third-octave band of
    /// `mastering::THIRDS` (positive = more than the reference).
    pub balance: Vec<f64>,
    /// The same after the tone EQ.
    pub balance_out: Vec<f64>,
    /// The loudness asked for could not be reached within the limiter's range.
    #[serde(default)]
    pub short: bool,
    /// How far the song's peaks had to come down for the target (clipper + limiter), dB. Above
    /// `mastering::MAX_CLEAN_CUT_DB` it would audibly distort or pump (see `guarded`).
    #[serde(default)]
    pub peak_cut: f64,
    /// The target needed more than `mastering::MAX_CLEAN_CUT_DB`: the listen aimed at `aim`
    /// (the loudest clean level) instead.
    #[serde(default)]
    pub guarded: bool,
    /// The loudness the settings were made for, LUFS (the target, or lower when `guarded`).
    #[serde(default)]
    pub aim: f64,
}

/// Most slots of each Warp map bank.
pub const WARP_SLOTS: usize = 16;
/// Most points of one Warp map.
pub const WARP_POINTS: usize = 256;
/// Width of a Warp map, beats (one 4/4 bar).
pub const WARP_BAR: f64 = 4.0;
/// Depth of a Warp time map, beats: `v` 1 = now, 0 = this many beats ago.
pub const WARP_DEPTH: f64 = 8.0;

/// A Warp map: points over one bar (`t` 0..4 beats, `v` 0..1, the same segment shapes as
/// automation). Time maps: `v` 1 = the live input, lower = up to `WARP_DEPTH` beats back (the
/// slope sets speed and direction). Volume maps: `v` = gain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WarpSlot {
    #[serde(default)]
    pub name: String,
    pub points: Vec<AutoPoint>,
}

impl WarpSlot {
    /// Value at `x` beats into the bar (held before the first and after the last point; a
    /// segment of zero length is a vertical jump). `tension_add` bends every curve segment
    /// further (the volume maps' global tension).
    pub fn value_at(&self, x: f64, tension_add: f32) -> f32 {
        let p = &self.points;
        let Some(first) = p.first() else { return 1.0 };
        if x < first.t {
            return first.v;
        }
        let i = p.partition_point(|q| q.t <= x);
        if i >= p.len() {
            return p[p.len() - 1].v;
        }
        let (a, b) = (p[i - 1], p[i]);
        let f = (x - a.t) / (b.t - a.t).max(1e-9);
        let t = if b.shape == CurveShape::Curve { (b.tension + tension_add).clamp(-1.0, 1.0) } else { b.tension };
        let g = curve_at(b.shape, t, f);
        (a.v as f64 + (b.v as f64 - a.v as f64) * g) as f32
    }
}

/// The two banks of a Warp effect.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WarpMaps {
    pub time: Vec<WarpSlot>,
    pub vol: Vec<WarpSlot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BandType {
    Lowcut,
    Lowshelf,
    Peak,
    Highshelf,
    Highcut,
    Notch,
    Bandpass,
    Tilt,
}

/// Which part of the stereo image a band works on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    #[default]
    Stereo,
    Left,
    Right,
    Mid,
    Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub on: bool,
    #[serde(rename = "type")]
    pub kind: BandType,
    pub f: f64,
    pub g: f64,
    pub q: f64,
    /// Cut filters: 12, 24, 36 or 48 dB/oct.
    #[serde(default = "default_slope")]
    pub slope: u8,
    #[serde(default)]
    pub place: Placement,
    /// Dynamic EQ: when set, the band's gain moves by up to `range` dB
    /// as the band's own level goes over `thr`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic: Option<DynBand>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DynBand {
    /// dB, −30..30 (negative = duck when loud).
    pub range: f64,
    /// dBFS.
    pub thr: f64,
}

fn one() -> f32 {
    1.0
}

fn default_slope() -> u8 {
    12
}

/// Maximum EQ bands.
pub const MAX_BANDS: usize = 24;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRef {
    /// `"vst3"`, `"clap"`, or `"lv2"` ([`PluginRef::VST3`], [`PluginRef::CLAP`], [`PluginRef::LV2`]).
    pub format: String,
    /// VST3 / CLAP: the module bundle or file. LV2: the bundle directory (informational:
    /// LV2 plugins are found by URI).
    pub path: String,
    /// VST3: class id (hex). CLAP: plugin id string. LV2: the plugin URI.
    pub cid: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    /// Opaque plugin state (base64), refreshed on save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

impl PluginRef {
    pub const VST3: &'static str = "vst3";
    pub const CLAP: &'static str = "clap";
    pub const LV2: &'static str = "lv2";

    /// The format's label for people (`VST3`, `CLAP`, `LV2`).
    pub fn format_label(&self) -> &'static str {
        match self.format.as_str() {
            Self::CLAP => "CLAP",
            Self::LV2 => "LV2",
            _ => "VST3",
        }
    }

    /// Whether `other` names the same plugin class (state aside): an instance of one can
    /// stand for the other.
    pub fn same_class(&self, other: &PluginRef) -> bool {
        self.format == other.format && self.path == other.path && self.cid == other.cid
    }
}

/// MIDI key at which a sampler channel plays its sample unpitched (C5 in FL's naming).
pub const SAMPLE_ROOT: u8 = 60;
/// Most slices a sampler channel holds (keys `root` … `root + 127` can reach them).
pub const MAX_SLICES: usize = 128;

/// Standard-library files of a new project's channels, and the channel names.
pub const STARTER_KIT: [(&str, &str); 4] =
    [("kick-808-short.flac", "Kick"), ("clap-808.flac", "Clap"), ("hat-808-closed.flac", "Hat"), ("snare-808.flac", "Snare")];

/// What a channel plays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChannelSrc {
    /// The sampler: plays a project source, pitched by the note (`root` = original pitch).
    Sample {
        source: Id,
        #[serde(default)]
        sampler: SamplerState,
        /// Slice mode (FL Studio's Slicex, Ableton Simpler's Slice): where each slice starts, as
        /// sorted fractions of the file in 0..1. Key `root` plays slice 1, `root + 1` slice 2, …;
        /// a slice plays to the next one (the last to the end of the file) at the file's pitch,
        /// and a new slice cuts the one sounding. Empty = the sampler plays the region by pitch.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        slices: Vec<f32>,
    },
    /// The built-in polyphonic synthesizer (see `crate::poly`).
    Synth {
        #[serde(default)]
        synth: SynthState,
    },
    /// Synkopa Instruments: the sampled grand piano (see `crate::keys`).
    Keys {
        #[serde(default)]
        keys: KeysState,
    },
    /// Music Box: the modeled tine instrument (see `crate::musicbox`).
    MusicBox {
        #[serde(default, rename = "musicBox")]
        music_box: MusicBoxState,
    },
    /// Resonator: the physical-modeling instrument (see `crate::resonator`).
    Resonator {
        #[serde(default)]
        resonator: ResonatorState,
    },
    /// Hybrid: a recording of a Synkopa Instruments instrument layered with the synth's
    /// oscillators in one voice (see `crate::poly::voice::Layer`).
    Hybrid {
        #[serde(default)]
        hybrid: HybridState,
    },
    /// A hosted plugin instrument (VST3): its notes, live keys and auditions go to one
    /// instance of the plugin, whose stereo output plays like any channel's.
    Plugin { plugin: PluginRef },
}

/// How a sampler channel plays its sample (FL Studio's Sampler, Ableton's Simpler).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SamplerState {
    /// The part of the file that plays, as fractions of its length (`start` < `end`).
    #[serde(default)]
    pub start: f32,
    #[serde(default = "one")]
    pub end: f32,
    /// Plays the part backwards.
    #[serde(default)]
    pub reverse: bool,
    /// Brings the file's peak to −0.3 dBFS.
    #[serde(default)]
    pub norm: bool,
    /// Transpose in semitones (−24..24) and fine tune in cents (−100..100), on top of the note.
    #[serde(default)]
    pub semi: i8,
    #[serde(default)]
    pub fine: f32,
    /// The volume envelope switch (FL Studio's Channel settings ▸ Volume ▸ Envelope). Off, the
    /// sample plays as recorded: live keys, auditions and legacy notes ring to its end, sized
    /// notes stop at theirs. On, every note is shaped by the DAHDSR envelope below and fades over
    /// `release` from its note-off (a step trigger has none, so it holds the sustain level).
    #[serde(default)]
    pub env: bool,
    /// Envelope stage times in ms: `delay` (silence before the attack), `attack` (0 → full),
    /// `hold` (at full), `decay` (full → `sustain`), `release` (→ silence after note-off).
    /// `sustain` 0..1 is the level held until note-off (0 makes the decay the whole sound).
    #[serde(default)]
    pub delay: f32,
    #[serde(default)]
    pub attack: f32,
    #[serde(default)]
    pub hold: f32,
    #[serde(default)]
    pub decay: f32,
    #[serde(default = "one")]
    pub sustain: f32,
    #[serde(default = "sampler_release")]
    pub release: f32,
    /// Curve of the attack, decay and release, −1..1: 0 is a straight line, positive bows the
    /// segment up (a fast attack, a slow decay), negative bows it down.
    #[serde(default, rename = "attackTension")]
    pub attack_tension: f32,
    #[serde(default, rename = "decayTension")]
    pub decay_tension: f32,
    #[serde(default, rename = "releaseTension")]
    pub release_tension: f32,
    /// Cut group 1..8 (0 = none): a new note silences every sounding note of the channels in
    /// the same group, itself included. A closed hat that cuts the open one.
    #[serde(default)]
    pub cut: u8,
    /// Source milliseconds at the audible edges of the selected sample region.
    #[serde(default, rename = "fadeInMs")]
    pub fade_in_ms: f32,
    #[serde(default, rename = "fadeOutMs")]
    pub fade_out_ms: f32,
    /// How the selected part plays while a note is held (FL's SMP > Loop, Simpler's Loop):
    /// 0 = once (one-shot), 1 = forward loop, 2 = ping-pong. The loop runs between `loop_start`
    /// and `loop_end` (fractions of the file inside `start..end`) until the note's release ends.
    #[serde(default, rename = "loopMode")]
    pub loop_mode: u8,
    #[serde(default, rename = "loopStart")]
    pub loop_start: f32,
    #[serde(default = "one", rename = "loopEnd")]
    pub loop_end: f32,
    /// Crossfade at the loop point in ms (forward loops): the audio before `loop_start`
    /// fades into the loop's end so the seam does not click.
    #[serde(default, rename = "loopXfadeMs")]
    pub loop_xfade_ms: f32,
    /// Inverts the polarity of the sample.
    #[serde(default)]
    pub polarity: bool,
    /// Swaps the left and right channels of a stereo sample.
    #[serde(default, rename = "swapStereo")]
    pub swap_stereo: bool,
    /// The channel filter (FL's INS > filter): 0 = off, 1 = low pass, 2 = band pass, 3 = high
    /// pass; `cutoff` in Hz (20..20000), `res` 0..1 (resonance).
    #[serde(default, rename = "filterType")]
    pub filter_type: u8,
    #[serde(default = "cutoff_open")]
    pub cutoff: f32,
    #[serde(default)]
    pub res: f32,
    /// Envelopes of the filter cutoff, the pitch and the pan (the volume one is the fields
    /// above). Their `amount` -1..1 is +-60 semitones of cutoff, +-24 semitones of pitch, +-full pan.
    #[serde(default, rename = "filterEnv")]
    pub filter_env: ModEnv,
    #[serde(default, rename = "pitchEnv")]
    pub pitch_env: ModEnv,
    #[serde(default, rename = "panEnv")]
    pub pan_env: ModEnv,
    /// One LFO per target, synced to the tempo. `amount`: volume 0..1 depth (tremolo, the sign
    /// ignored), filter +-1 = +-48 semitones of cutoff, pitch +-1 = +-12 semitones, pan +-1 = full.
    #[serde(default, rename = "volLfo")]
    pub vol_lfo: Lfo,
    #[serde(default, rename = "filterLfo")]
    pub filter_lfo: Lfo,
    #[serde(default, rename = "pitchLfo")]
    pub pitch_lfo: Lfo,
    #[serde(default, rename = "panLfo")]
    pub pan_lfo: Lfo,
    /// Fit to tempo (FL's SMP > Time stretching): the selected part lasts `length` beats at the
    /// project tempo (0 = as recorded). `keep_pitch` false: by resampling (pitch follows), true:
    /// time-stretched at its own pitch.
    #[serde(default)]
    pub length: f32,
    #[serde(default, rename = "keepPitch")]
    pub keep_pitch: bool,
}

fn cutoff_open() -> f32 {
    SamplerState::CUTOFF_HZ.1
}

/// A sampler's modulation envelope (filter, pitch or pan): attack -> hold -> decay to `sustain`,
/// held until note-off, then release to 0; times in ms. `amount` -1..1 scales it (see the field
/// that holds it).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModEnv {
    pub on: bool,
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub amount: f32,
}

impl Default for ModEnv {
    fn default() -> Self {
        Self { on: false, attack: 0.0, hold: 0.0, decay: 300.0, sustain: 0.0, release: 100.0, amount: 0.5 }
    }
}

/// A tempo-synced LFO. `shape` 0 sine, 1 triangle, 2 saw (falling), 3 square; `rate` an index
/// into [`RATE_BEATS`]; `delay_ms` before it starts after the note-on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lfo {
    pub on: bool,
    pub shape: u8,
    pub rate: u8,
    pub amount: f32,
    #[serde(rename = "delayMs")]
    pub delay_ms: f32,
}

impl Default for Lfo {
    fn default() -> Self {
        Self { on: false, shape: 0, rate: 4, amount: 0.5, delay_ms: 0.0 }
    }
}

/// The tempo-synced rates of LFOs, arpeggios and echoes, in beats per cycle / step:
/// 4 bars, 2 bars, 1 bar, 1/2, 1/4, 1/8, 1/16, 1/32.
pub const RATE_BEATS: [f64; 8] = [16.0, 8.0, 4.0, 2.0, 1.0, 0.5, 0.25, 0.125];

/// What a channel does to its notes before they sound (FL's Channel settings > Miscellaneous):
/// every kind of channel, plugins too.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChanFunc {
    /// The keys it plays (inclusive): notes outside are silent. The range
    /// filters the note as played or written; `transpose` shifts it after.
    #[serde(rename = "keyLo")]
    pub key_lo: u8,
    #[serde(rename = "keyHi")]
    pub key_hi: u8,
    /// Every note shifts this many semitones before it sounds (−48..=48, the
    /// plugin window header's pitch knob and FL's channel-settings root note).
    /// Range-checked before the shift, so an out-of-range note stays silent.
    pub transpose: i8,
    /// One note at a time: a new note stops the sounding one; with `glide` ms > 0 (built-in
    /// instruments) it glides from the previous note's pitch instead (portamento).
    pub mono: bool,
    pub glide: f32,
    pub arp: Arp,
    pub echo: Echo,
    /// Swing of the channel's notes 0..1, on top of the pattern's.
    pub swing: f32,
}

impl Default for ChanFunc {
    fn default() -> Self {
        Self { key_lo: 0, key_hi: 127, transpose: 0, mono: false, glide: 0.0, arp: Arp::default(), echo: Echo::default(), swing: 0.0 }
    }
}

impl ChanFunc {
    pub const GLIDE_MS: (f32, f32) = (0.0, 2000.0);
    /// Why these settings cannot be used, if they cannot.
    pub fn check(&self) -> Result<(), String> {
        let within = |v: f32, (lo, hi): (f32, f32)| v.is_finite() && (lo..=hi).contains(&v);
        if self.key_lo > self.key_hi || self.key_hi > 127 {
            return Err("channel key range: low key 0..127, at most the high key".into());
        }
        if !(-48..=48).contains(&self.transpose) {
            return Err("channel transpose: -48..=48 semitones".into());
        }
        if !within(self.glide, Self::GLIDE_MS) || !within(self.swing, (0.0, 1.0)) {
            return Err("channel glide is 0..2000 ms and swing 0..1".into());
        }
        let a = &self.arp;
        if a.mode > 4 || a.rate as usize >= RATE_BEATS.len() || !(1..=4).contains(&a.range) || !within(a.gate, (0.05, 1.0)) {
            return Err("arpeggiator: mode 0..4, rate 0..7, range 1..4 octaves, gate 0.05..1".into());
        }
        let e = &self.echo;
        if !(1..=8).contains(&e.times) || e.rate as usize >= RATE_BEATS.len() || !within(e.fade, (0.0, 1.0)) {
            return Err("echo: 1..8 times, rate 0..7, fade 0..1".into());
        }
        Ok(())
    }
}

/// The arpeggiator (FL's Arp): the held chord plays one note at a time. `mode` 0 off, 1 up,
/// 2 down, 3 up-down, 4 random; `rate` an index into [`RATE_BEATS`]; `range` octaves 1..4;
/// `gate` the share of each step a note sounds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arp {
    pub mode: u8,
    pub rate: u8,
    pub range: u8,
    pub gate: f32,
}

impl Default for Arp {
    fn default() -> Self {
        Self { mode: 0, rate: 6, range: 1, gate: 0.5 }
    }
}

/// Note echo (FL's Echo delay): each note repeats `times` times every `rate` (an index into
/// [`RATE_BEATS`]), each repeat's velocity `fade` times the previous one's.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Echo {
    pub on: bool,
    pub times: u8,
    pub rate: u8,
    pub fade: f32,
}

impl Default for Echo {
    fn default() -> Self {
        Self { on: false, times: 3, rate: 5, fade: 0.5 }
    }
}

fn sampler_release() -> f32 {
    SamplerState::RELEASE_DEFAULT
}

impl SamplerState {
    pub const SEMI: (i8, i8) = (-24, 24);
    pub const FINE: (f32, f32) = (-100.0, 100.0);
    pub const DELAY_MS: (f32, f32) = (0.0, 5000.0);
    pub const ATTACK_MS: (f32, f32) = (0.0, 2000.0);
    pub const HOLD_MS: (f32, f32) = (0.0, 5000.0);
    pub const DECAY_MS: (f32, f32) = (0.0, 5000.0);
    pub const RELEASE_MS: (f32, f32) = (1.0, 5000.0);
    pub const FADE_MS: (f32, f32) = (0.0, 5000.0);
    pub const RELEASE_DEFAULT: f32 = 20.0;
    pub const CUT_GROUPS: u8 = 8;
    pub const CUTOFF_HZ: (f32, f32) = (20.0, 20000.0);
    pub const LOOP_XFADE_MS: (f32, f32) = (0.0, 1000.0);
    /// The longest fit-to-tempo length, in beats (32 bars of 4/4).
    pub const LENGTH_BEATS: (f32, f32) = (0.0, 128.0);
    /// The shortest part that may be selected, as a fraction of the file.
    pub const MIN_SPAN: f32 = 0.001;

    /// Why these settings cannot be used, if they cannot.
    pub fn check(&self) -> Result<(), String> {
        let within = |v: f32, (lo, hi): (f32, f32)| v.is_finite() && (lo..=hi).contains(&v);
        if !(within(self.start, (0.0, 1.0)) && within(self.end, (0.0, 1.0)) && self.end - self.start >= Self::MIN_SPAN - 1e-6) {
            return Err("sampler start and end are fractions 0..1 of the file, start before end".into());
        }
        if !(Self::SEMI.0..=Self::SEMI.1).contains(&self.semi) || !within(self.fine, Self::FINE) {
            return Err("sampler pitch is -24..24 semitones and -100..100 cents".into());
        }
        if !within(self.delay, Self::DELAY_MS)
            || !within(self.attack, Self::ATTACK_MS)
            || !within(self.hold, Self::HOLD_MS)
            || !within(self.decay, Self::DECAY_MS)
            || !within(self.sustain, (0.0, 1.0))
            || !within(self.release, Self::RELEASE_MS)
        {
            return Err("sampler envelope: delay 0..5000 ms, attack 0..2000 ms, hold 0..5000 ms, decay 0..5000 ms, sustain 0..1, release 1..5000 ms".into());
        }
        if ![self.attack_tension, self.decay_tension, self.release_tension].iter().all(|&k| within(k, (-1.0, 1.0))) {
            return Err("sampler envelope tensions are -1..1".into());
        }
        if !within(self.fade_in_ms, Self::FADE_MS) || !within(self.fade_out_ms, Self::FADE_MS) {
            return Err("sampler fades must be 0..5000 ms".into());
        }
        if self.cut > Self::CUT_GROUPS {
            return Err("sampler cut group is 0 (none) or 1..8".into());
        }
        if self.loop_mode > 2
            || !within(self.loop_start, (0.0, 1.0))
            || !within(self.loop_end, (0.0, 1.0))
            || self.loop_end - self.loop_start < Self::MIN_SPAN - 1e-6
            || !within(self.loop_xfade_ms, Self::LOOP_XFADE_MS)
        {
            return Err("sampler loop: mode 0..2, start before end (fractions 0..1), crossfade 0..1000 ms".into());
        }
        if self.filter_type > 3 || !within(self.cutoff, Self::CUTOFF_HZ) || !within(self.res, (0.0, 1.0)) {
            return Err("sampler filter: type 0..3, cutoff 20..20000 Hz, resonance 0..1".into());
        }
        for e in [&self.filter_env, &self.pitch_env, &self.pan_env] {
            if !within(e.attack, Self::ATTACK_MS)
                || !within(e.hold, Self::HOLD_MS)
                || !within(e.decay, Self::DECAY_MS)
                || !within(e.sustain, (0.0, 1.0))
                || !within(e.release, Self::RELEASE_MS)
                || !within(e.amount, (-1.0, 1.0))
            {
                return Err("sampler modulation envelope: attack 0..2000 ms, hold and decay 0..5000 ms, sustain 0..1, release 1..5000 ms, amount -1..1".into());
            }
        }
        for l in [&self.vol_lfo, &self.filter_lfo, &self.pitch_lfo, &self.pan_lfo] {
            if l.shape > 3 || l.rate as usize >= RATE_BEATS.len() || !within(l.amount, (-1.0, 1.0)) || !within(l.delay_ms, Self::DELAY_MS) {
                return Err("sampler LFO: shape 0..3, rate 0..7, amount -1..1, delay 0..5000 ms".into());
            }
        }
        if !within(self.length, Self::LENGTH_BEATS) {
            return Err("sampler length is 0 (as recorded) .. 128 beats".into());
        }
        Ok(())
    }
}

/// Files from before the volume-envelope switch (`env`) had a `gate` mode and always applied
/// attack, decay and sustain. A sampler that was gated or shaped opens with its envelope on, so
/// the shape keeps sounding; an untouched one-shot opens with it off and plays as before.
fn migrate_sampler_envelopes(v: &mut serde_json::Value) {
    use serde_json::Value;
    for c in v.get_mut("channels").and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(s) = c.get_mut("sampler").and_then(Value::as_object_mut) else { continue };
        if s.contains_key("env") {
            continue;
        }
        let num = |k: &str, d: f64| s.get(k).and_then(Value::as_f64).unwrap_or(d);
        let shaped = num("attack", 0.0) > 0.0 || num("sustain", 1.0) < 1.0;
        let gate = s.get("gate").and_then(Value::as_bool).unwrap_or(false);
        s.remove("gate");
        s.insert("env".into(), Value::Bool(gate || shaped));
    }
}

impl Default for SamplerState {
    fn default() -> Self {
        Self {
            start: 0.0,
            end: 1.0,
            reverse: false,
            norm: false,
            semi: 0,
            fine: 0.0,
            env: false,
            delay: 0.0,
            attack: 0.0,
            hold: 0.0,
            decay: 0.0,
            sustain: 1.0,
            release: Self::RELEASE_DEFAULT,
            attack_tension: 0.0,
            decay_tension: 0.0,
            release_tension: 0.0,
            cut: 0,
            fade_in_ms: 0.0,
            fade_out_ms: 0.0,
            loop_mode: 0,
            loop_start: 0.0,
            loop_end: 1.0,
            loop_xfade_ms: 0.0,
            polarity: false,
            swap_stereo: false,
            filter_type: 0,
            cutoff: Self::CUTOFF_HZ.1,
            res: 0.0,
            filter_env: ModEnv::default(),
            pitch_env: ModEnv::default(),
            pan_env: ModEnv::default(),
            vol_lfo: Lfo::default(),
            filter_lfo: Lfo::default(),
            pitch_lfo: Lfo::default(),
            pan_lfo: Lfo::default(),
            length: 0.0,
            keep_pitch: false,
        }
    }
}

/// A Synkopa Instruments channel's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeysState {
    /// Which instrument of `crate::keys::CATALOG` it plays (projects made before there was a
    /// choice play the grand piano).
    #[serde(default = "keys_instrument")]
    pub instrument: String,
    /// How long a note rings after its key is let go, in milliseconds; `None` = as the
    /// instrument's own mapping says (each region its own time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<f32>,
    /// 0..100 %: how much the velocity changes the level (the timbre always follows it).
    #[serde(default = "keys_dynamics")]
    pub dynamics: f32,
    /// The articulation it plays (the keyswitch key of `crate::keys::articulations`); `None`
    /// = the instrument's default. Keyswitch notes switch it while playing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub articulation: Option<u8>,
    /// Fade-in of every note, ms (0 = as recorded), `crate::keys::ATTACK_MS`.
    #[serde(default)]
    pub attack: f32,
    /// −100 (dark) .. +100 (bright), `crate::keys::TONE`.
    #[serde(default)]
    pub tone: f32,
    /// Stereo width of the recordings, %, `crate::keys::WIDTH`.
    #[serde(default = "keys_width")]
    pub width: f32,
    /// Fine tune, cents, `crate::keys::TUNE`.
    #[serde(default)]
    pub tune: f32,
    /// Level of the key-release noises, %, `crate::keys::NOISE`.
    #[serde(default = "keys_noise")]
    pub noise: f32,
}

fn keys_instrument() -> String {
    crate::keys::DEFAULT_INSTRUMENT.into()
}
fn keys_dynamics() -> f32 {
    crate::keys::DYNAMICS.2
}
fn keys_width() -> f32 {
    crate::keys::WIDTH.2
}
fn keys_noise() -> f32 {
    crate::keys::NOISE.2
}

impl Default for KeysState {
    fn default() -> Self {
        Self {
            instrument: keys_instrument(),
            release: None,
            dynamics: keys_dynamics(),
            articulation: None,
            attack: crate::keys::ATTACK_MS.2,
            tone: crate::keys::TONE.2,
            width: keys_width(),
            tune: crate::keys::TUNE.2,
            noise: keys_noise(),
        }
    }
}

/// A Music Box channel's settings (percentages and milliseconds; see `crate::musicbox`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MusicBoxState {
    /// 25..250 % of the natural decay time of the note's fundamental.
    #[serde(default = "mb_ring")]
    pub ring: f32,
    /// 0..100 %: how hard the pluck excites the overtone stack.
    #[serde(default = "mb_brightness")]
    pub brightness: f32,
    /// 0..100 %: the wooden box's own low resonance under the tines.
    #[serde(default = "mb_body")]
    pub body: f32,
    /// 0..100 %: the pin's tick at the start of every note.
    #[serde(default = "mb_mechanical")]
    pub mechanical: f32,
    /// 0..100 %: how far across the stereo image the comb's notes sit.
    #[serde(default = "mb_spread")]
    pub spread: f32,
    /// How long a note rings after its key is let go, in milliseconds.
    #[serde(default = "mb_release")]
    pub release: f32,
}

fn mb_ring() -> f32 {
    crate::musicbox::RING.2
}
fn mb_brightness() -> f32 {
    crate::musicbox::BRIGHTNESS.2
}
fn mb_body() -> f32 {
    crate::musicbox::BODY.2
}
fn mb_mechanical() -> f32 {
    crate::musicbox::MECHANICAL.2
}
fn mb_spread() -> f32 {
    crate::musicbox::SPREAD.2
}
fn mb_release() -> f32 {
    crate::musicbox::RELEASE_MS.2
}

impl Default for MusicBoxState {
    fn default() -> Self {
        Self {
            ring: mb_ring(),
            brightness: mb_brightness(),
            body: mb_body(),
            mechanical: mb_mechanical(),
            spread: mb_spread(),
            release: mb_release(),
        }
    }
}

/// A Resonator channel's settings (percentages, seconds, and discrete indices; see `crate::resonator`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResonatorState {
    /// Factory preset name (display only; `None` once edited or mutated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Exciter type: 0 = Strike, 1 = Pluck, 2 = Bow, 3 = Dust.
    #[serde(default = "res_exciter")]
    pub exciter: u8,
    /// Mallet/plectrum hardness (0..100 %).
    #[serde(default = "res_hardness")]
    pub hardness: f32,
    /// Exciter noise & soft saturation grit (0..100 %).
    #[serde(default = "res_grit")]
    pub grit: f32,
    /// Exciter length / bow swell / dust density (0..100 %).
    #[serde(default = "res_sustain")]
    pub sustain: f32,
    /// Material morph: 0 = String, 25 = Wood, 50 = Glass, 75 = Metal, 100 = Membrane.
    #[serde(default = "res_material")]
    pub material: f32,
    /// Mode ratio stretching / inharmonicity (0..100 %).
    #[serde(default = "res_structure")]
    pub structure: f32,
    /// Strike position: 0 % = center (hollow/dark), 100 % = edge (bright).
    #[serde(default = "res_position")]
    pub position: f32,
    /// High-frequency brilliance & damping balance (0..100 %).
    #[serde(default = "res_brightness")]
    pub brightness: f32,
    /// Fundamental decay time T60 in seconds (0.08..10.0 s).
    #[serde(default = "res_decay")]
    pub decay: f32,
    /// Velocity sensitivity driving level, Hardness and Brightness (0..100 %).
    #[serde(default = "res_dynamics")]
    pub dynamics: f32,
    /// Internal slow modulator amount (0..100 %).
    #[serde(default = "res_motion")]
    pub motion: f32,
    /// Slow modulator target: 0 = Position, 1 = Brightness, 2 = Shimmer.
    #[serde(default = "res_motion_target")]
    pub motion_target: u8,
    /// Organic acoustic imperfections (0..100 %).
    #[serde(default = "res_life")]
    pub life: f32,
    /// Stereo 3-voice BBD ensemble chorus (0..100 %).
    #[serde(default = "res_ensemble")]
    pub ensemble: f32,
    /// Acoustic space: early body reflections → diffuse room/ambient tail (0..100 %).
    #[serde(default = "res_space")]
    pub space: f32,
}

fn res_exciter() -> u8 {
    crate::resonator::EXCITER.2 as u8
}
fn res_hardness() -> f32 {
    crate::resonator::HARDNESS.2
}
fn res_grit() -> f32 {
    crate::resonator::GRIT.2
}
fn res_sustain() -> f32 {
    crate::resonator::SUSTAIN.2
}
fn res_material() -> f32 {
    crate::resonator::MATERIAL.2
}
fn res_structure() -> f32 {
    crate::resonator::STRUCTURE.2
}
fn res_position() -> f32 {
    crate::resonator::POSITION.2
}
fn res_brightness() -> f32 {
    crate::resonator::BRIGHTNESS.2
}
fn res_decay() -> f32 {
    crate::resonator::DECAY_S.2
}
fn res_dynamics() -> f32 {
    crate::resonator::DYNAMICS.2
}
fn res_motion() -> f32 {
    crate::resonator::MOTION.2
}
fn res_motion_target() -> u8 {
    crate::resonator::MOTION_TARGET.2 as u8
}
fn res_life() -> f32 {
    crate::resonator::LIFE.2
}
fn res_ensemble() -> f32 {
    crate::resonator::ENSEMBLE.2
}
fn res_space() -> f32 {
    crate::resonator::SPACE.2
}

impl Default for ResonatorState {
    fn default() -> Self {
        Self {
            preset: None,
            exciter: res_exciter(),
            hardness: res_hardness(),
            grit: res_grit(),
            sustain: res_sustain(),
            material: res_material(),
            structure: res_structure(),
            position: res_position(),
            brightness: res_brightness(),
            decay: res_decay(),
            dynamics: res_dynamics(),
            motion: res_motion(),
            motion_target: res_motion_target(),
            life: res_life(),
            ensemble: res_ensemble(),
            space: res_space(),
        }
    }
}

impl ResonatorState {
    /// Brings settings from a stored project into range, so the channel can be edited (an edit
    /// sends every setting, and `PutChannel` rejects any out of range). Valid values stay as they
    /// are; a missing number (NaN) takes the default.
    pub fn normalize(&mut self) {
        use crate::resonator as r;
        let fix = |v: &mut f32, (lo, hi, def): (f32, f32, f32)| *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
        fix(&mut self.hardness, r::HARDNESS);
        fix(&mut self.grit, r::GRIT);
        fix(&mut self.sustain, r::SUSTAIN);
        fix(&mut self.material, r::MATERIAL);
        fix(&mut self.structure, r::STRUCTURE);
        fix(&mut self.position, r::POSITION);
        fix(&mut self.brightness, r::BRIGHTNESS);
        fix(&mut self.decay, r::DECAY_S);
        fix(&mut self.dynamics, r::DYNAMICS);
        fix(&mut self.motion, r::MOTION);
        fix(&mut self.life, r::LIFE);
        fix(&mut self.ensemble, r::ENSEMBLE);
        fix(&mut self.space, r::SPACE);
        self.exciter = self.exciter.min(r::EXCITER.1 as u8);
        self.motion_target = self.motion_target.min(r::MOTION_TARGET.1 as u8);
    }

    /// Resolves model values into real-time audio parameters.
    pub fn to_params(&self) -> crate::resonator::Params {
        crate::resonator::Params {
            exciter: self.exciter.min(3),
            hardness: (self.hardness / 100.0).clamp(0.0, 1.0),
            grit: (self.grit / 100.0).clamp(0.0, 1.0),
            sustain: (self.sustain / 100.0).clamp(0.0, 1.0),
            material: (self.material / 100.0).clamp(0.0, 1.0),
            structure: (self.structure / 100.0).clamp(0.0, 1.0),
            position: (self.position / 100.0).clamp(0.0, 1.0),
            brightness: (self.brightness / 100.0).clamp(0.0, 1.0),
            decay: self.decay.clamp(crate::resonator::DECAY_S.0, crate::resonator::DECAY_S.1),
            dynamics: (self.dynamics / 100.0).clamp(0.0, 1.0),
            motion: (self.motion / 100.0).clamp(0.0, 1.0),
            motion_target: self.motion_target.min(2),
            life: (self.life / 100.0).clamp(0.0, 1.0),
            ensemble: (self.ensemble / 100.0).clamp(0.0, 1.0),
            space: (self.space / 100.0).clamp(0.0, 1.0),
        }
    }
}

/// A synth channel's sound: parameter values by catalog id (`fx_catalog().synth`). Missing ids
/// play their defaults, unknown ids are ignored. `preset` names the factory preset the values
/// came from (display only; `None` once edited or for a blank patch).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SynthState {
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, f64>,
}

/// A Hybrid channel's sound: the Synkopa Instruments instrument whose recordings are its sample
/// layer (`crate::keys::CATALOG` id) and the synth patch they play through. The parameters are
/// the synth's (`fx_catalog().synth`) over the Hybrid's own starting point
/// (`crate::poly::params::HYBRID_BASE`: the sample layer up, oscillator 1 down).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HybridState {
    #[serde(default = "hybrid_instrument")]
    pub instrument: String,
    #[serde(flatten)]
    pub synth: SynthState,
}

fn hybrid_instrument() -> String {
    crate::keys::DEFAULT_INSTRUMENT.into()
}

impl Default for HybridState {
    fn default() -> Self {
        Self { instrument: hybrid_instrument(), synth: SynthState::default() }
    }
}

/// A Channel Rack row. Channels are global to the project (like FL Studio): every pattern
/// can have notes for every channel, and a note says which channel it plays with `ch`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: Id,
    pub name: String,
    pub color: String,
    #[serde(flatten)]
    pub src: ChannelSrc,
    /// Fader position (0.7937 = unity, see [`fader_gain`]).
    #[serde(default = "vol_unity")]
    pub vol: f32,
    /// -1..1.
    #[serde(default)]
    pub pan: f32,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    /// Mixer insert the channel plays into. `None`: the insert of the playlist track
    /// the pattern clip is on (how every channel behaved before channels existed).
    #[serde(default)]
    pub insert: Option<Id>,
    /// Key a step plays when the note has no `p`; for a sampler also the key at which
    /// the sample plays at its original pitch.
    #[serde(default = "sample_root")]
    pub root: u8,
    /// The Channel Rack filter group it belongs to (FL's filter groups); `None` = unsorted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Key range, mono / glide, arpeggiator, echo and swing (FL's Miscellaneous settings).
    #[serde(default)]
    pub func: ChanFunc,
    /// Plays the channel out over a MIDI device instead of its instrument: the channel
    /// renders silence locally and its notes leave as MIDI (see [`MidiOut`]). `None` = the
    /// built-in instrument, as every channel behaved before this existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_out: Option<MidiOut>,
}

/// Where a channel's notes go when they leave as MIDI (issue #477): the output port by its
/// exact name (the app resolves the live device; a similarly named one never inherits the
/// route) and the MIDI channel number 0..15 the notes speak on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MidiOut {
    pub device: String,
    pub chan: u8,
}

fn vol_unity() -> f32 {
    VOL_UNITY
}
fn sample_root() -> u8 {
    SAMPLE_ROOT
}

impl Channel {
    /// A channel at unity, centred, following its clip's track, rooted at C5.
    pub fn new(id: Id, name: &str, color: &str, src: ChannelSrc) -> Self {
        Self {
            id,
            name: name.into(),
            color: color.into(),
            src,
            vol: VOL_UNITY,
            pan: 0.0,
            mute: false,
            solo: false,
            insert: None,
            root: SAMPLE_ROOT,
            group: None,
            func: ChanFunc::default(),
            midi_out: None,
        }
    }
    /// A sampler channel playing `source` with the default settings.
    pub fn sampler(id: Id, name: &str, color: &str, source: Id) -> Self {
        Self::new(id, name, color, ChannelSrc::Sample { source, sampler: SamplerState::default(), slices: Vec::new() })
    }
    /// The source a sampler channel plays.
    pub fn sample_source(&self) -> Option<Id> {
        match self.src {
            ChannelSrc::Sample { source, .. } => Some(source),
            _ => None,
        }
    }
    /// The plugin a plugin-instrument channel hosts.
    pub fn plugin(&self) -> Option<&PluginRef> {
        match &self.src {
            ChannelSrc::Plugin { plugin } => Some(plugin),
            _ => None,
        }
    }
    /// Channel gain: the fader curve normalised so the unity position is exactly 1.
    pub fn gain(&self) -> f32 {
        fader_gain(self.vol) / fader_gain(VOL_UNITY)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// Channel id.
    pub ch: Id,
    /// Start in steps (1/16) from the pattern start.
    pub step: f32,
    /// Length in steps. For a held note, when its note-off comes. For a trigger (`trig`), the
    /// grid cell it occupies (1 from the Channel Rack): the pattern length counts it, but a
    /// sampler never stops at it.
    pub len: f32,
    /// MIDI key; `None` = the channel's `root`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p: Option<u8>,
    /// Velocity 0..1 (gain).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub v: f32,
    /// Pan of this note, -1 (left) ..= 1 (right), added to its channel's pan (FL's per-note
    /// panning). Sampler and Synkopa Instruments channels play it; Synth and plugin channels ignore it.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub pan: f32,
    /// Fine pitch of this note in cents, -1200..=1200 (FL's per-note fine pitch): the note
    /// sounds that far off its key for its whole life, on top of pitch bend and slides.
    /// Sampler, Synkopa Instruments and Synth channels play it; a plugin instrument gets it as
    /// the note-on's tuning, which a plugin may ignore. A slide note's own value is ignored
    /// (the notes it glides keep theirs).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub fine: f32,
    /// A step-sequencer trigger (FL Studio's zero-length step): a note-on without a note-off.
    /// A sampler plays its part to the end (or until a cut group or its own decay stops it),
    /// whatever its One-shot / Gate mode. Synth and Synkopa Instruments channels hold it for `len`.
    /// `false` = a held Piano Roll note: a sampler stops at its end, or when the sample runs out.
    /// Legacy notes without this flag follow the channel's One-shot / Gate mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trig: Option<bool>,
    /// A slide note (FL Studio's): it starts no sound of its own. When it starts, the notes of
    /// its channel that are sounding glide by the distance from the highest of them to this
    /// note's key, over this note's length, and keep that pitch until they end. Sampler, Synkopa
    /// Keys and Synth channels play it; plugin instruments ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slide: bool,
    /// A muted note (FL Studio's Mute tool, Alt+M): it stays in the pattern, drawn dimmed in
    /// the Piano roll, but it never sounds, and the MIDI export leaves it out. It still counts
    /// for the pattern's length.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// Lyric syllable sung by this note on a Voice channel (`you`, `sun`, `br` for a breath,
    /// `-` for a rest). Notes without one carry the previous note's vowel. Ignored by every
    /// other channel kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyric: Option<String>,
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

impl Note {
    /// A held note: note-on at `step`, note-off `len` steps later.
    pub fn new(ch: Id, step: f32, len: f32, p: Option<u8>) -> Self {
        Self { ch, step, len, p, v: 1.0, trig: Some(false), pan: 0.0, fine: 0.0, slide: false, muted: false, lyric: None }
    }
    /// A Channel Rack step: a trigger in one grid cell.
    pub fn trigger(ch: Id, step: f32, p: Option<u8>) -> Self {
        Self { trig: Some(true), ..Self::new(ch, step, 1.0, p) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub id: Id,
    pub name: String,
    pub color: String,
    /// Length in beats, always whole bars: derived, never chosen directly. It is the end of
    /// the last note rounded up to a bar, but at least `min_len` (FL Studio's automatic
    /// pattern length). [`Pattern::fit_len`] sets it; every `putPattern` and file load does.
    #[serde(default = "bar")]
    pub len: f64,
    /// The shortest the pattern may be, in beats (whole bars, at least one): bars the user
    /// added on purpose ("+ bar") stay even while empty, e.g. a crash every second bar.
    #[serde(default = "bar", rename = "minLen")]
    pub min_len: f64,
    /// The bar length in beats the pattern's bars use: the signature where the pattern was
    /// **created** (4/4 when created without a place — FL and Live keep patterns independent
    /// of the arrangement). Kept stable afterwards: moving clips or editing the signature
    /// map never resizes a pattern; only its own edits ([`Pattern::fit_len`], "+ bar") do.
    /// A bar may be off the beat grid (7/8 is 3.5) but always lands on whole steps
    /// ([`SIG_DENS`]).
    #[serde(default = "bar", skip_serializing_if = "is_default_bar")]
    pub bar: f64,
    pub notes: Vec<Note>,
    /// 0..1: how far every second 16th is delayed (see [`swing_offset`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub swing: f32,
    /// Per-channel loop lengths in whole steps (FL Studio 20.1's channel looping): the
    /// channel's steps 0..n repeat to fill the pattern, phase-anchored to the pattern
    /// start, so a 3-step shaker can sit under a 16-step kick. Setting a loop removed
    /// that channel's notes beyond it in the same undo step, so nothing is ever hidden;
    /// clearing the loop keeps the cell. A loop never changes the pattern's length and
    /// never stretches its playlist clips.
    /// The loop counts the channel's own steps: with a lane step size ([`Self::channel_rates`])
    /// other than a 16th, 3 steps of 1/8 triplets are 3 × 4⁄3 sixteenths ([`Pattern::loop_16ths`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", rename = "channelLoops", deserialize_with = "id_map")]
    pub channel_loops: BTreeMap<Id, u32>,
    /// Per-channel step size in the Channel Rack (a lane resolution, as in Studio One's pattern
    /// editor), as steps per beat: one of [`LANE_RATES`]; absent = 4 (1/16). Notes keep their
    /// absolute positions in 16ths: the rate only decides the channel's step grid and the unit
    /// of its loop, so a 1/16-triplet hat can run under a 1/16 kick in one pattern.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", rename = "channelRates", deserialize_with = "id_map")]
    pub channel_rates: BTreeMap<Id, u32>,
    /// Channels whose loop follows their own notes (FL Studio's per-channel loop point Bar,
    /// Beat or Step): the loop ends at the next bar, beat or step after the channel's last
    /// note, so one bar of hats in a four-bar pattern loops every bar, and a note written in
    /// the second bar makes it a two-bar loop. [`Pattern::fit_len`] keeps
    /// [`Self::channel_loops`] in step on every write; a loop set by hand drops the mode.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", rename = "channelLoopModes", deserialize_with = "id_map")]
    pub channel_loop_modes: BTreeMap<Id, LoopMode>,
}

/// Where an automatic channel loop ends: at the next step, beat or bar after the channel's
/// last note (FL Studio's loop points).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoopMode {
    Step,
    Beat,
    Bar,
}

/// A `{channel id: n}` map as JSON writes it: object keys are strings ("1004"). serde_json
/// parses them into `Id` when it reads the map directly, but not once the map sits inside an
/// internally tagged enum (`Op` is `#[serde(tag = "op")]`): serde buffers the value first and
/// the keys stay strings. Every `putPattern` the app sends with a channel loop failed on that.
/// This accepts a key as a number or as a string holding one, on both paths.
fn id_map<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<BTreeMap<Id, T>, D::Error> {
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    struct Key(Id);
    impl<'de> Deserialize<'de> for Key {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl serde::de::Visitor<'_> for V {
                type Value = Key;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("a channel id (a number, or a string holding one)")
                }
                fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Key, E> {
                    Ok(Key(v))
                }
                fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Key, E> {
                    Id::try_from(v).map(Key).map_err(|_| E::custom("a channel id is not negative"))
                }
                fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Key, E> {
                    v.trim().parse().map(Key).map_err(|_| E::custom(format!("`{v}` is not a channel id")))
                }
            }
            d.deserialize_any(V)
        }
    }
    let m = BTreeMap::<Key, T>::deserialize(d)?;
    Ok(m.into_iter().map(|(k, v)| (k.0, v)).collect())
}

/// The lane step sizes a channel may use, in steps per beat: 1/8, 1/8 triplet, 1/16, 1/16
/// triplet, 1/32. Each divides the beat, so a step never straddles a beat.
pub const LANE_RATES: [u32; 5] = [2, 3, 4, 6, 8];
/// A lane without its own step size: 1/16.
pub const DEFAULT_LANE_RATE: u32 = 4;

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_default_bar(v: &f64) -> bool {
    *v == BAR_BEATS
}

fn bar() -> f64 {
    4.0
}

fn major_scale() -> u32 {
    1
}

/// Beats in one bar (the project is in 4/4).
pub const BAR_BEATS: f64 = 4.0;

/// A channel loop may not expand into more scheduled notes than this (the bound that
/// keeps a pathological 1-step loop in a long pattern from growing the audio graph's
/// per-pattern note list without limit).
pub const MAX_LOOP_NOTES: usize = 65_536;

impl Pattern {
    /// The length its notes need: the end of the last note rounded up to a whole bar of
    /// `bar_beats`, at least one bar, at most [`TOTAL_BEATS`]. A bar may be off the beat
    /// grid (7/8 is 3.5 beats) but always lands on whole steps (see [`SIG_DENS`]).
    pub fn content_len_in(notes: &[Note], bar_beats: f64) -> f64 {
        let end = notes.iter().map(|n| (n.step + n.len) as f64 / 4.0).fold(0.0, f64::max);
        ((end / bar_beats - 1e-6).ceil().max(1.0) * bar_beats).min(TOTAL_BEATS)
    }

    /// [`Self::content_len_in`] on the 4/4 grid (callers without a pattern context).
    pub fn content_len(notes: &[Note]) -> f64 {
        Self::content_len_in(notes, BAR_BEATS)
    }

    /// The bar length the pattern's grid uses, made safe to walk: a legal bar is a whole
    /// number of steps from 0.25 (1/16) up to the song; anything else (a hand-edited file)
    /// reads as [`BAR_BEATS`]. The audio thread loops over these bars, so it never sees
    /// the raw field.
    pub fn bar_beats(&self) -> f64 {
        legal_bar(self.bar).unwrap_or(BAR_BEATS)
    }

    /// The channel's lane step size in steps per beat ([`Self::channel_rates`], 4 when unset
    /// or not one of [`LANE_RATES`]).
    pub fn lane_rate(&self, ch: Id) -> u32 {
        self.channel_rates.get(&ch).copied().filter(|r| LANE_RATES.contains(r)).unwrap_or(DEFAULT_LANE_RATE)
    }

    /// The channel's loop length in 16ths (its loop counts its own lane steps), or `None`.
    pub fn loop_16ths(&self, ch: Id) -> Option<f64> {
        self.channel_loops.get(&ch).filter(|l| **l > 0).map(|&l| f64::from(l) * 4.0 / f64::from(self.lane_rate(ch)))
    }

    /// Every looped channel's loop length in 16ths ([`Self::loop_16ths`]).
    pub fn loops_16ths(&self) -> BTreeMap<Id, f64> {
        self.channel_loops.keys().filter_map(|&ch| Some((ch, self.loop_16ths(ch)?))).collect()
    }

    /// Changes the channel's lane step size, keeping its steps: step k stays step k, so the
    /// channel's notes (positions and lengths) stretch by old/new step length, as a pattern
    /// editor's lane resolution does. The loop keeps its step count; the pattern grows to hold
    /// what now runs past its end (never shrinks).
    pub fn set_lane_rate(&mut self, ch: Id, rate: u32) -> Result<(), String> {
        if !LANE_RATES.contains(&rate) {
            return Err(format!("a lane step size is one of {LANE_RATES:?} steps per beat"));
        }
        let old = self.lane_rate(ch);
        if old == rate {
            return Ok(());
        }
        // through the lane's own step count, snapped when it is a whole step: a triplet step
        // lands on the same float however often the rate goes back and forth
        let (old_u, new_u) = (4.0 / f64::from(old), 4.0 / f64::from(rate));
        let to_new = |x: f32| {
            let k = f64::from(x) / old_u;
            let k = if (k - k.round()).abs() < 1e-3 { k.round() } else { k };
            ((k * new_u * 1e4).round() / 1e4) as f32
        };
        for n in self.notes.iter_mut().filter(|n| n.ch == ch) {
            n.step = to_new(n.step);
            n.len = to_new(n.len).max(1e-3);
        }
        if rate == DEFAULT_LANE_RATE {
            self.channel_rates.remove(&ch);
        } else {
            self.channel_rates.insert(ch, rate);
        }
        // the loop's cell now spans a different time: the pattern holds it whole
        if let Some(l) = self.loop_16ths(ch) {
            self.min_len = self.min_len.max(l / 4.0);
        }
        self.fit_len();
        Ok(())
    }

    /// Sets `len` from the notes and `min_len` (whole bars of [`Pattern::bar`]), and
    /// normalises `min_len`.
    pub fn fit_len(&mut self) {
        let bar = self.bar_beats();
        let min = if self.min_len.is_finite() { (self.min_len / bar - 1e-6).ceil().max(1.0) * bar } else { bar };
        self.min_len = min.min(TOTAL_BEATS);
        self.len = Self::content_len_in(&self.notes, bar).max(self.min_len);
        self.fit_auto_loops();
    }

    /// The loop an automatic channel loop ([`Self::channel_loop_modes`]) has now, in the
    /// channel's lane steps: the next step, beat or bar after its last note (one unit when it
    /// has none), never past the pattern.
    pub fn auto_loop(&self, ch: Id, mode: LoopMode) -> u32 {
        let rate = self.lane_rate(ch);
        let unit = match mode {
            LoopMode::Step => 1,
            LoopMode::Beat => rate,
            LoopMode::Bar => ((self.bar_beats() * f64::from(rate)).round() as u32).max(1),
        };
        let last = self
            .notes
            .iter()
            .filter(|n| n.ch == ch)
            .map(|n| (f64::from(n.step) * f64::from(rate) / 4.0 + 1e-3).floor().max(0.0) as u32)
            .max();
        let want = last.map_or(unit, |k| (k / unit + 1) * unit);
        let steps = (self.len * f64::from(rate) + 1e-6).floor().max(1.0) as u32;
        want.min(steps)
    }

    /// Sets every automatic channel loop from the channel's notes ([`Self::auto_loop`]).
    pub fn fit_auto_loops(&mut self) {
        let modes: Vec<(Id, LoopMode)> = self.channel_loop_modes.iter().map(|(&c, &m)| (c, m)).collect();
        for (ch, mode) in modes {
            let l = self.auto_loop(ch, mode);
            self.channel_loops.insert(ch, l);
        }
    }
}

/// The notes of a pattern as the audio plays them: a channel's loop repeats its cell
/// (the steps below the loop) across the pattern and that channel's own notes from the
/// loop step on are dropped — exactly like the timeline's expansion (`engine/graph.rs`).
/// Consumers that must match playback (the MIDI export, for one) use this instead of the
/// raw notes. Muted notes are left out.
pub fn played_notes(pat: &Pattern) -> Vec<Note> {
    let steps = (pat.len * 4.0).round();
    let loops = pat.loops_16ths();
    let (mut base, mut extra): (Vec<Note>, Vec<Note>) = (vec![], vec![]);
    for (ch, &l) in &loops {
        let cell: Vec<Note> = pat.notes.iter().filter(|n| !n.muted && n.ch == *ch && (n.step as f64) < l - 1e-4).cloned().collect();
        base.extend(cell.iter().cloned());
        let reps = (steps / l).ceil() as u32;
        for k in 1..=reps {
            for n in &cell {
                let step = (f64::from(n.step) + f64::from(k) * l) as f32;
                if f64::from(step) >= steps - 1e-4 {
                    continue;
                }
                extra.push(Note { step, ..n.clone() });
            }
        }
    }
    // a muted note never sounds (the timeline skips it too)
    let mut out: Vec<Note> = pat.notes.iter().filter(|n| !n.muted && !loops.contains_key(&n.ch)).cloned().collect();
    out.append(&mut base);
    out.append(&mut extra);
    out.sort_by(|a, b| a.step.total_cmp(&b.step));
    out
}

/// A tempo point on the song's timeline: from this beat on, the tempo is `bpm` — or, when
/// [`TempoPoint::ramp`], it glides linearly (in beats) to the next point's BPM instead of
/// stepping at this beat. Points are beat-sorted on the way in; two points at one beat are
/// a jump. Before the first point the tempo is [`Project::bpm`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TempoPoint {
    /// Beat position on the playlist (0 = the song's start).
    pub beat: f64,
    /// Tempo from this beat on, in beats per minute (clamped 20..=300 when set).
    pub bpm: f64,
    /// Glide to the next point's BPM over the beats between them, instead of a step here.
    #[serde(default)]
    pub ramp: bool,
}

/// A time-signature change on the song's timeline: from this beat on, a bar counts `num`
/// units of `den` — `4·num/den` beats ([`BAR_BEATS`] is 4/4's four beats; 7/8 is 3.5, and
/// its boundaries land off the beat). Points are beat-sorted on the way in; two points at
/// one beat and the last governs, mirroring the tempo map. Before the first point a bar
/// is [`BAR_BEATS`]. Beats stay the timeline's axis: a change reflows only where the
/// bars fall ([`SigMap`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigPoint {
    /// Beat position on the playlist (0 = the song's start; a point at 0 replaces 4/4).
    pub beat: f64,
    /// How many units of `den` a bar counts from this beat on (clamped 1..=32 when set).
    pub num: u8,
    /// The unit: 1, 2, 4, 8 or 16 (a half note … a 16th). Anything else reads as 4.
    pub den: u8,
}

/// The compiled signature map: where the bars fall. A change may sit mid-bar; the partial
/// bar before it stays a fragment — it counts as a bar and the new grid starts at the
/// change (Live's crosshatched fragmentary bar).
///
/// Every conversion is a binary search over precompiled segments (the audio thread asks
/// per beat), and bar indices map to strictly increasing beats with no clamp anywhere, so
/// a walk "bar += 1 until past `b1`" always ends.
#[derive(Clone, Debug, PartialEq)]
pub struct SigMap {
    /// Sorted by `beat`; the first segment starts at beat 0 (4/4, unless a point sits there
    /// — the last one at 0 wins). `first` (the segment's first bar index) strictly
    /// increases: every segment but the last holds at least one bar, a fragment included.
    segs: Vec<SigSeg>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SigSeg {
    beat: f64,
    bar: f64,
    first: f64,
}

/// `bar` when it is a legal bar length in beats (whole steps, 0.25..=[`TOTAL_BEATS`]).
pub fn legal_bar(bar: f64) -> Option<f64> {
    (bar.is_finite() && (0.25..=TOTAL_BEATS).contains(&bar) && ((bar * 4.0).round() - bar * 4.0).abs() < 1e-9).then_some(bar)
}

/// Two signature points closer than this are one change (the last governs): a sliver of a
/// fragment would otherwise count as a whole bar in the numbering.
const SIG_EPS: f64 = 1e-6;

/// Rounding slack (beats) when a beat is floored to its bar: `0.35 - 0.1` is a hair under
/// one 0.25 bar in f64. Far below the 1e-9 probes callers use to ask "just before".
const BEAT_ROUNDING: f64 = 1e-11;

impl SigMap {
    /// The constant 4/4 map (what an empty point list compiles to).
    pub fn constant() -> Self {
        Self { segs: vec![SigSeg { beat: 0.0, bar: BAR_BEATS, first: 0.0 }] }
    }

    /// Compiles `points`: `num` clamps 1..=32, `den` snaps to [`SIG_DENS`] (anything else
    /// reads as 4), beat-sorted and capped; before the first point the bar is [`BAR_BEATS`].
    /// A hand-edited file cannot produce a map the write path would refuse.
    pub fn compile(points: &[SigPoint]) -> Self {
        let mut pts: Vec<(f64, f64)> = points
            .iter()
            .map(|p| {
                let den = if SIG_DENS.contains(&p.den) { p.den } else { 4 };
                let beat = if p.beat.is_nan() { 0.0 } else { p.beat.clamp(0.0, TOTAL_BEATS) };
                (beat, BAR_BEATS * f64::from(p.num.clamp(1, MAX_SIG_NUM)) / f64::from(den))
            })
            .collect();
        // stable: two points at one beat keep their order, so the last one governs
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        pts.truncate(MAX_SIG_POINTS);
        let mut segs = vec![SigSeg { beat: 0.0, bar: BAR_BEATS, first: 0.0 }];
        for (beat, bar) in pts {
            let last = segs.last_mut().unwrap();
            if beat - last.beat < SIG_EPS {
                // the same change (or one at beat 0 replacing the 4/4 opener)
                last.bar = bar;
                continue;
            }
            // the bars of the segment this change ends, the truncated fragment included (an
            // exact multiple, give or take rounding, leaves no phantom bar)
            let count = ((beat - last.beat - 1e-9) / last.bar).ceil().max(1.0);
            let first = last.first + count;
            segs.push(SigSeg { beat, bar, first });
        }
        Self { segs }
    }

    /// The bar length in beats at `beat` (the governing point's `4·num/den`).
    pub fn bar_beats_at(&self, beat: f64) -> f64 {
        self.segs[self.segment_of(beat)].bar
    }

    /// The 0-based bar `beat` falls in (bar 0 starts at beat 0). A change mid-bar
    /// truncates the bar it lands in — the fragment counts — and the new grid starts
    /// there. Beats before 0 (a count-in) continue backwards on the opening grid, so
    /// negative beats map to negative bars.
    pub fn bar_at(&self, beat: f64) -> f64 {
        if beat < 0.0 {
            return ((beat + BEAT_ROUNDING) / self.segs[0].bar).floor();
        }
        let i = self.segment_of(beat);
        let s = self.segs[i];
        let k = ((beat - s.beat + BEAT_ROUNDING) / s.bar).floor().max(0.0);
        // a beat a rounding error short of the next change stays in the last bar here
        let k = self.segs.get(i + 1).map_or(k, |n| k.min(n.first - s.first - 1.0));
        s.first + k
    }

    /// The beat where 0-based bar `bar` starts (the inverse of [`Self::bar_at`]; `bar` is
    /// expected to be a whole bar number). A fragment maps to its own start like any bar;
    /// beyond the song the grid continues at the last segment's bar length — callers
    /// clamp to [`TOTAL_BEATS`] where it matters. Strictly increasing in `bar`.
    pub fn beat_at_bar(&self, bar: f64) -> f64 {
        if bar < 0.0 {
            return bar * self.segs[0].bar;
        }
        let i = self.segs.partition_point(|s| s.first <= bar).saturating_sub(1);
        let s = self.segs[i];
        s.beat + (bar - s.first) * s.bar
    }

    /// The first bar start at or after `beat` (within rounding), with its bar index.
    pub fn next_bar_start(&self, beat: f64) -> (f64, f64) {
        let k = self.bar_at(beat);
        let s = self.beat_at_bar(k);
        if s >= beat - 1e-9 {
            (k, s)
        } else {
            (k + 1.0, self.beat_at_bar(k + 1.0))
        }
    }

    /// Whether `beat` sits on a bar boundary (a metronome accent lands there). Off-grid
    /// changes make boundaries land between beats — 7/8's second bar starts at beat 3.5 —
    /// so callers walking whole beats find fractional starts with [`Self::next_bar_start`].
    pub fn is_bar_start(&self, beat: f64) -> bool {
        (self.beat_at_bar(self.bar_at(beat)) - beat).abs() < 1e-6
    }

    /// The index of the segment `beat` plays in (the last point at or before it).
    fn segment_of(&self, beat: f64) -> usize {
        self.segs.partition_point(|s| s.beat <= beat + 1e-9).saturating_sub(1)
    }
}

/// Swing, in steps, added to a note that starts on an odd 16th (0-based 1, 3, 5 …).
/// `swing` 1 (100 %) delays it by half a step: the off-beat 16th lands at 75 % of its
/// 8th (MPC 75 %); 0.67 is close to a triplet feel (MPC 66 %). Notes off the 16th grid
/// and on even 16ths do not move.
pub fn swing_offset(step: f32, swing: f32) -> f32 {
    let r = step.round();
    if swing <= 0.0 || (step - r).abs() > 1e-3 || (r as i64).rem_euclid(2) != 1 {
        return 0.0;
    }
    0.5 * swing.clamp(0.0, 1.0)
}

/// An audio file the project uses. Samples live in the engine, not here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: Id,
    pub name: String,
    pub color: String,
    /// Where the audio is on disk. Recordings and edits are written next to the project.
    pub path: String,
    /// Seconds.
    pub dur: f64,
    /// Sample rate of the file (the engine resamples on load).
    pub sr: u32,
    pub ch: u16,
    pub peak_db: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipKind {
    Pat,
    Audio,
    Auto,
    /// Plays a [`Comp`]: `ref` is the comp id, `offset` is in the comp's own beats.
    Comp,
}

/// What an automation moves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AutoTarget {
    /// A built-in effect parameter (catalog id), or `band:<i>:f|g|q` of an EQ.
    Fx {
        fx_id: Id,
        param: String,
    },
    /// An effect's dry/wet.
    Mix {
        fx_id: Id,
    },
    InsertVol {
        id: Id,
    },
    InsertPan {
        id: Id,
    },
    /// A mixer insert's built-in EQ: `param` is an id of [`StripEq::PARAMS`] (`lo`, `loF`,
    /// `mid`, `midF`, `hi`, `hiF`, `hp`, `lp`).
    InsertEq {
        id: Id,
        param: String,
    },
    /// A mixer insert's stereo width (`Insert::width`, 0..2), normalized `width / 2`.
    InsertWidth {
        id: Id,
    },
    TrackVol {
        id: Id,
    },
    /// A Channel Rack channel's volume (fader position 0..1, like `vol`) and pan.
    ChanVol {
        id: Id,
    },
    ChanPan {
        id: Id,
    },
    /// A synth channel's patch parameter (catalog id, `poly::params`).
    Synth {
        chan_id: Id,
        param: String,
    },
    /// A Synkopa Instruments channel's knob: `release` or `attack` (ms, logarithmic), `dynamics`,
    /// `width` or `noise` (%), `tone` (−100..100) or `tune` (cents).
    Keys {
        chan_id: Id,
        param: String,
    },
    /// A Music Box channel's knob: `ring`, `brightness`, `body`, `mechanical`, `spread`
    /// (all %) or `release` (ms, logarithmic).
    MusicBox {
        chan_id: Id,
        param: String,
    },
    /// A Resonator channel's control: `exciter`, `hardness`, `grit`, `sustain`, `material`,
    /// `structure`, `position`, `brightness`, `decay` (s, logarithmic), `dynamics`, `motion`,
    /// `motionTarget`, `life`, `ensemble`, `space`.
    Resonator {
        chan_id: Id,
        param: String,
    },
    /// A hosted plugin parameter (`param_id` is the plugin's own id, as
    /// `plugin_params` reports it: VST3 parameter id, LV2 control port index).
    /// The envelope value is normalized 0..1 (LV2: over the port's range).
    Plugin {
        fx_id: Id,
        param_id: u32,
    },
    /// A parameter of the plugin instrument a Channel Rack channel hosts (kind `plugin`):
    /// `param_id` as for [`AutoTarget::Plugin`], the value normalized 0..1. It addresses the
    /// channel's current plugin, so replacing the plugin (another class) or removing the
    /// channel drops the automations and MIDI bindings of it (`ops`).
    PluginInst {
        chan_id: Id,
        param_id: u32,
    },
    /// An audio clip's own gain (−24..+12 dB) and pan.
    ClipGain {
        id: Id,
    },
    ClipPan {
        id: Id,
    },
    /// Global-scope bindings only ([`is_global_target`]): the Channel Rack channel the UI
    /// currently selects. The binding follows the selection — with none, or a selected
    /// channel that no longer exists, it stays dormant. A project's own maps may not use
    /// it (the op refuses; [`Project::migrate`] drops it from a file).
    SelChanVol,
    /// Global-scope bindings only: the selected channel's pan, as [`AutoTarget::SelChanVol`].
    SelChanPan,
}

/// Whether `target` may address a GLOBAL binding (the app-level maps that survive
/// projects): only what means the same thing in every project — the master mixer insert
/// (`inserts[0]`, always id 0) and the selected-channel targets. Everything else names a
/// project-scoped thing (a channel, an effect instance, a clip) whose id the next project
/// gives to something else.
pub fn is_global_target(t: &AutoTarget) -> bool {
    match t {
        AutoTarget::InsertVol { id } | AutoTarget::InsertPan { id } | AutoTarget::InsertWidth { id } | AutoTarget::InsertEq { id, .. } => {
            *id == 0
        }
        AutoTarget::SelChanVol | AutoTarget::SelChanPan => true,
        _ => false,
    }
}

/// Normalizes a list of CC maps with [`Project::migrate`]'s laws: an out-of-range or
/// reserved CC drops, non-finite endpoints read as the default full range, endpoints
/// clamp to 0..1 (min > max stays — the inverted map), the smoothing time caps, one map
/// per CC (a repeat replaces — the learn flow moves a binding), the list caps. The
/// global maps use the same rules; the project's op path refuses bad input outright
/// instead of dropping it, so a learn's whole batch fails loudly.
pub fn normalize_cc_maps(maps: Vec<MidiMap>) -> Vec<MidiMap> {
    let mut out: Vec<MidiMap> = vec![];
    for m in maps {
        if m.cc > 127 || RESERVED_CCS.contains(&m.cc) {
            continue;
        }
        let a = if m.min.is_finite() { m.min } else { 0.0 };
        let b = if m.max.is_finite() { m.max } else { 1.0 };
        let m = MidiMap { min: a.clamp(0.0, 1.0), max: b.clamp(0.0, 1.0), time_ms: m.time_ms.min(MAX_CC_SMOOTH_MS), ..m };
        match out.iter_mut().find(|x| x.cc == m.cc) {
            Some(x) => *x = m,
            None => out.push(m),
        }
    }
    out.truncate(MAX_CC_MAPS);
    out
}

/// At most this many MIDI CC maps per project (one per CC number).
pub const MAX_CC_MAPS: usize = 128;

/// Cap on a binding's smoothing time in ms (the op clamps; FL's field is the same order).
pub const MAX_CC_SMOOTH_MS: u32 = 2000;
/// CC numbers with a fixed meaning in the live-keyboard path (`MidiMsg::parse`): mod
/// wheel, damper pedal, all-sound-off, all-notes-off. They stay what they are and a
/// learn map may not take them.
pub const RESERVED_CCS: [u8; 4] = [1, 64, 120, 123];

/// How a controller's travel maps onto the target (FL's "mapping formula" presets, the
/// absolute family — the endless-encoder incremental family is a separate mechanism). Every
/// curve is monotonic non-decreasing, so the pickup's value-space crossing test keeps working.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CcCurve {
    /// One-to-one: the controller's travel maps straight through.
    #[default]
    Linear,
    /// Reversed: rising travel sweeps the target down (the range swap does the same thing —
    /// this composes with a partial range the way the swap does).
    Inverted,
    /// FL "Log scale": sensitive in the low range, less sensitive in the upper one.
    LogScale,
    /// FL "Inverted log scale": less sensitive in the low range, more in the upper one.
    InvertedLog,
    /// FL "Switch": past the halfway point the output jumps from 0 to full.
    Switch,
    /// FL "Steppy": ten even steps in the face of smooth input.
    Steppy,
    /// FL "First half": the travel drives the lower half of the target's range only.
    FirstHalf,
    /// FL "Last half": the travel drives the upper half of the target's range only.
    LastHalf,
}

impl CcCurve {
    /// The transfer function: controller travel `0.0..=1.0` in, mapped travel out. The
    /// linear and log curves hold the endpoints (0 → 0, 1 → 1) and the inverted one swaps
    /// them; the halves deliberately cover half the range and the switch/steppy are step
    /// functions.
    pub fn apply(self, v: f32) -> f32 {
        match self {
            Self::Linear => v,
            Self::Inverted => 1.0 - v,
            Self::LogScale => (1.0 + 9.0 * v).log10(),
            Self::InvertedLog => 1.0 - (1.0 + 9.0 * (1.0 - v)).log10(),
            Self::Switch => {
                if v > 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Steppy => ((v * 10.0).floor() / 9.0).min(1.0),
            Self::FirstHalf => v * 0.5,
            Self::LastHalf => 0.5 + v * 0.5,
        }
    }
}

/// One learned MIDI controller binding: CC number → parameter (`AutoTarget`, the
/// automation target set). `min`/`max` are the fraction of the target's own range the
/// CC sweep covers (normalized envelope domain, `0.0..=1.0`, full range by default —
/// range editing comes with the mappings manager).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MidiMap {
    pub id: Id,
    /// The controller number 0..=127 (outside [`RESERVED_CCS`]).
    pub cc: u8,
    pub target: AutoTarget,
    #[serde(default)]
    pub min: f32,
    #[serde(default = "one_f32")]
    pub max: f32,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// How the controller's travel maps onto the target ([`CcCurve`], FL's formulas).
    #[serde(default)]
    pub curve: CcCurve,
    /// Output smoothing in ms (FL's Time field): the landed value glides to the
    /// controller's position over this long. 0 = the built-in declick glide.
    #[serde(default)]
    pub time_ms: u32,
}

fn one_f32() -> f32 {
    1.0
}

/// How an automation segment travels from the previous point to this one (FL's curve types).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CurveShape {
    /// One curve, bent by the tension (straight at 0).
    #[default]
    Curve,
    /// An S: slow at both ends, fast in the middle; the tension sharpens or flattens it.
    Double,
    /// Holds the previous value until this point, then jumps.
    Hold,
    /// Even steps from the previous value to this one; the tension sets how many (2..16).
    Stairs,
    /// A square wave between the previous value and this one, starting at this one; the tension
    /// sets how many cycles (1..16). Ends at this point's value.
    Pulse,
    /// A cosine wave between the previous value and this one (an odd number of half cycles,
    /// 1..31 from the tension, so it ends at this point's value).
    Wave,
    /// A quarter sine: tension −1 = ease in (slow start: a tape stop), +1 = ease out (slow end:
    /// a tape start), 0 = the blend of both.
    HalfSine,
}

impl CurveShape {
    fn is_curve(&self) -> bool {
        *self == CurveShape::Curve
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutoPoint {
    /// Beats from the start of the automation.
    pub t: f64,
    /// Normalised 0..1 (log parameters are normalised logarithmically).
    pub v: f32,
    /// Bend of the segment that ends at this point, -1..1 (0 = straight). The first point's is unused.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tension: f32,
    /// Shape of the segment that ends at this point.
    #[serde(default, skip_serializing_if = "CurveShape::is_curve")]
    pub shape: CurveShape,
}

impl AutoPoint {
    /// A point ending a straight segment.
    pub fn at(t: f64, v: f32) -> Self {
        Self { t, v, ..Self::default() }
    }
}

/// `(e^(s·x) − 1) / (e^s − 1)`: 0 at 0, 1 at 1, slow start for s > 0, straight at s = 0.
fn bend(x: f64, s: f64) -> f64 {
    if s.abs() < 1e-6 {
        x
    } else {
        (s * x).exp_m1() / s.exp_m1()
    }
}

/// Progress 0..1 along a segment of `shape` and `tension` at `f` (0..1 of its time).
/// The UI (`ui/src/lib/automation.ts` `curveAt`) uses the same formulas; both are checked
/// against `tests/fixtures/curves.json`.
pub fn curve_at(shape: CurveShape, tension: f32, f: f64) -> f64 {
    let k = (tension as f64).clamp(-1.0, 1.0);
    let f = f.clamp(0.0, 1.0);
    match shape {
        CurveShape::Curve => bend(f, 8.0 * k),
        CurveShape::Double => {
            let s = 4.0 + 6.0 * k;
            if f < 0.5 {
                0.5 * bend(2.0 * f, s)
            } else {
                1.0 - 0.5 * bend(2.0 - 2.0 * f, s)
            }
        }
        CurveShape::Hold => 0.0,
        CurveShape::Stairs => {
            let n = stairs_of(tension) as f64;
            ((f * n).floor() / (n - 1.0)).min(1.0)
        }
        CurveShape::Pulse => {
            if f >= 1.0 {
                return 1.0;
            }
            let n = cycles_of(tension) as f64;
            if (f * n).fract() < 0.5 {
                1.0
            } else {
                0.0
            }
        }
        CurveShape::Wave => {
            let m = (2 * cycles_of(tension) - 1) as f64;
            0.5 - 0.5 * (std::f64::consts::PI * m * f).cos()
        }
        CurveShape::HalfSine => {
            let e = (k + 1.0) / 2.0;
            let a = f * std::f64::consts::FRAC_PI_2;
            e * a.sin() + (1.0 - e) * (1.0 - a.cos())
        }
    }
}

/// Cycles of a `Pulse` / `Wave` segment for `tension` -1..1: 1..16.
pub fn cycles_of(tension: f32) -> u32 {
    1 + (((tension as f64).clamp(-1.0, 1.0) + 1.0) / 2.0 * 15.0).round() as u32
}

/// Steps of a `Stairs` segment for `tension` -1..1: 2..16.
pub fn stairs_of(tension: f32) -> u32 {
    2 + (((tension as f64).clamp(-1.0, 1.0) + 1.0) / 2.0 * 14.0).round() as u32
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    pub id: Id,
    pub name: String,
    pub color: String,
    pub target: AutoTarget,
    pub points: Vec<AutoPoint>,
}

impl Automation {
    /// Value at `t` beats (each segment shaped by its end point, held at the ends).
    pub fn value_at(&self, t: f64) -> Option<f32> {
        let p = &self.points;
        let first = p.first()?;
        if t <= first.t {
            return Some(first.v);
        }
        let i = p.partition_point(|q| q.t <= t);
        if i >= p.len() {
            return Some(p[p.len() - 1].v);
        }
        let (a, b) = (p[i - 1], p[i]);
        let f = (t - a.t) / (b.t - a.t).max(1e-9);
        let g = curve_at(b.shape, b.tension, f);
        Some((a.v as f64 + (b.v as f64 - a.v as f64) * g) as f32)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: Id,
    /// Track index (lane).
    pub track: u32,
    pub start: f64,
    pub len: f64,
    /// Beats into the source/pattern where the clip begins.
    pub offset: f64,
    pub kind: ClipKind,
    #[serde(rename = "ref")]
    pub source: Id,
    pub muted: bool,
    /// dB.
    pub gain: f32,
    #[serde(default)]
    pub fade_in: f32,
    #[serde(default)]
    pub fade_out: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default)]
    pub norm: bool,
    #[serde(default)]
    pub rev: bool,
    /// Note-level pitch edits (the pitch editor). Rendered offline, latency-free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tune: Option<ClipTune>,
    /// Audio clips: how many times longer the clip plays its audio than the audio is
    /// (2 = half speed). `offset` and `len` are beats of the stretched audio, so a source
    /// second sits at `stretch` seconds of the clip. 1 for every other kind.
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub stretch: f64,
    /// Stretch by playing faster/slower (pitch follows, like a turntable) instead of the
    /// default pitch-preserving time-stretch.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resample: bool,
    /// Keep the audio region and its beat length when the project's constant BPM changes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub follow_tempo: bool,
    /// Audio clips: transposition in semitones (cents as the fraction), `CLIP_PITCH` either
    /// way; the length stays. Rendered offline with the stretch, like it.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub pitch: f32,
    /// Audio and comp clips: the mixer insert this clip plays into, past its track (FL: an audio
    /// clip's own mixer track; the editor sets it for every clip of the sample). `None` =
    /// the track's insert. The track still mutes it and scales it with its fader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insert: Option<Id>,
    /// Audio clips: the key at which the sample sounds at its own pitch (FL's root note of an
    /// audio clip channel, shared by every clip of the sample). The sample editor's keyboard
    /// plays the sample transposed from here; a sampler channel made from the clip starts here.
    #[serde(default = "clip_root", skip_serializing_if = "is_clip_root")]
    pub root: u8,
    /// Audio clips: warp markers pinning source moments to stretched-audio positions,
    /// sorted by `at` (see [`WarpPoint`]). Empty = the plain `stretch` mapping.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warp: Vec<WarpPoint>,
    /// Audio clips: inverted polarity (the sampler's `polarity`), shared by every clip of the
    /// sample like `rev`. Applied when the clip is mixed, so it holds for stretched audio too.
    #[serde(default, skip_serializing_if = "is_false")]
    pub polarity: bool,
    /// Audio clips: left and right swapped (the sampler's `swap_stereo`), before the clip's pan.
    #[serde(default, skip_serializing_if = "is_false")]
    pub swap_stereo: bool,
}

/// Default `Clip::root`: C5 (MIDI 60), like a new sampler channel.
pub const CLIP_ROOT: u8 = 60;
fn clip_root() -> u8 {
    CLIP_ROOT
}
fn is_clip_root(x: &u8) -> bool {
    *x == CLIP_ROOT
}

fn is_zero_f32(x: &f32) -> bool {
    *x == 0.0
}

/// Farthest `Clip::pitch`, in semitones either way.
pub const CLIP_PITCH: f32 = 12.0;

fn one_f64() -> f64 {
    1.0
}
fn is_one_f64(x: &f64) -> bool {
    *x == 1.0
}
fn is_false(x: &bool) -> bool {
    !*x
}

/// Shortest and longest `Clip::stretch`.
pub const STRETCH_MIN: f64 = 0.25;
pub const STRETCH_MAX: f64 = 4.0;

/// One warp marker: the audio at `at` seconds of the clip's source plays at `to` seconds
/// of the stretched clip audio. Markers sort by `at`; between two of them the material
/// stretches by their slope (so a marker pins a moment, and dragging it re-times the
/// material around it, Ableton Live's warp markers); before the first and after the last
/// it stretches to reach them. Markers need keep-pitch (`resample` maps linearly and
/// cannot honor them).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WarpPoint {
    pub at: f64,
    pub to: f64,
}

/// Most `Clip::warp` markers a clip may hold.
pub const WARP_MAX: usize = 1024;
/// Closest two markers may sit, seconds (tinier segments stretch nothing recognizably).
pub const WARP_SPACING: f64 = 0.005;

/// Whether a sorted marker map with every destination scaled by `f` keeps each segment —
/// including the implicit (0, 0) start and the (dur, dur × `stretch`) end — inside the
/// stretch bounds. Scaling the destinations multiplies every slope by `f`, so a tempo
/// change that keeps the baseline in range can still push a steep or shallow segment out.
pub fn warp_scaled_fits(warp: &[WarpPoint], f: f64, dur: f64, stretch: f64) -> bool {
    let mut prev = (0.0f64, 0.0f64);
    for next in warp.iter().map(|w| (w.at, w.to * f)).chain(std::iter::once((dur, dur * stretch))) {
        let d = next.0 - prev.0;
        if d > 0.0 {
            let r = (next.1 - prev.1) / d;
            if !(STRETCH_MIN - 1e-9..=STRETCH_MAX + 1e-9).contains(&r) {
                return false;
            }
        }
        prev = next;
    }
    true
}

/// Brings a stored marker map to what the op path would accept: sorts by `at`, drops
/// entries that are not finite or sit outside the source (or its stretchable range),
/// truncates to [`WARP_MAX`], then walks the map keeping only markers whose neighbours
/// — including the implicit (0, 0) and end anchors — keep every segment inside the
/// spacing and stretch bounds. A file is data: the load path must not refuse it, and a
/// map that pins less than it did is better than one the engine would reject.
pub fn normalize_warp(warp: &mut Vec<WarpPoint>, dur: f64, stretch: f64) {
    warp.retain(|w| {
        w.at.is_finite() && w.to.is_finite() && w.at >= 0.0 && w.to >= 0.0 && w.at <= dur + 1e-6 && w.to <= dur * STRETCH_MAX + 1e-6
    });
    warp.sort_by(|a, b| a.at.total_cmp(&b.at));
    warp.truncate(WARP_MAX);
    let end = (dur, dur * stretch);
    // both the segment into a marker and the one out of it (to the end) must hold, so a
    // kept pin never strands the tail it used to reach
    let ok = |prev: (f64, f64), next: (f64, f64)| {
        let d = next.0 - prev.0;
        if d < WARP_SPACING - 1e-9 {
            return false;
        }
        let r = (next.1 - prev.1) / d;
        (STRETCH_MIN - 1e-9..=STRETCH_MAX + 1e-9).contains(&r)
    };
    let mut kept: Vec<WarpPoint> = Vec::with_capacity(warp.len());
    let mut prev = (0.0f64, 0.0f64);
    for &w in warp.iter() {
        let cur = (w.at, w.to);
        if ok(prev, cur) && ok(cur, end) {
            kept.push(w);
            prev = cur;
        }
    }
    *warp = kept;
}

impl Clip {
    /// The part of its source the clip plays, in source seconds (before stretching).
    pub fn source_span(&self, bpm: f64) -> (f64, f64) {
        let spb = 60.0 / bpm.max(1.0);
        let s = self.stretch.max(STRETCH_MIN);
        (self.offset * spb / s, (self.offset + self.len) * spb / s)
    }
    /// [`Self::source_span`] through the warp map: the source range a clip's audio analysis
    /// must read, since a pinned moment plays where the map says, not where the baseline
    /// would put it. Identical to [`Self::source_span`] without markers.
    pub fn warped_source_span(&self, bpm: f64, dur: f64) -> (f64, f64) {
        let spb = 60.0 / bpm.max(1.0);
        (self.warped_from(self.offset * spb, dur), self.warped_from((self.offset + self.len) * spb, dur))
    }
    /// A pitch-preserving time-stretch and/or a transposition must be rendered for this clip.
    pub fn needs_stretch(&self) -> bool {
        self.kind == ClipKind::Audio
            && ((self.stretch != 1.0 && !self.resample) || self.pitch != 0.0 || (!self.warp.is_empty() && !self.resample))
    }
    /// The length ratio the render makes (a resampled clip is stretched by its read rate instead).
    pub fn render_ratio(&self) -> f64 {
        if self.resample {
            1.0
        } else {
            self.stretch
        }
    }
    /// The rate the rendered audio is read at (source seconds per clip second).
    pub fn rendered_rate(&self) -> f64 {
        if self.resample {
            1.0 / self.stretch
        } else {
            1.0
        }
    }
    /// Whether a warp map (not the plain `stretch` slope) shapes this clip's audio.
    pub fn warp_active(&self) -> bool {
        self.kind == ClipKind::Audio && !self.resample && !self.warp.is_empty()
    }
    /// The stretched-audio second the source second `s` plays at: piecewise through the
    /// markers (the baseline `stretch` slope at the ends, see [`WarpPoint`]), of a source
    /// `dur` seconds long.
    pub fn warped_to(&self, s: f64, dur: f64) -> f64 {
        let mut prev = (0.0, 0.0);
        for w in &self.warp {
            if s <= w.at {
                return prev.1 + (s - prev.0) * (w.to - prev.1) / (w.at - prev.0);
            }
            prev = (w.at, w.to);
        }
        let end = (dur, dur * self.stretch);
        prev.1 + (s - prev.0) * (end.1 - prev.1) / (end.0 - prev.0)
    }
    /// The inverse of [`Self::warped_to`]: the source second played at stretched second
    /// `t`, of a source `dur` seconds long.
    pub fn warped_from(&self, t: f64, dur: f64) -> f64 {
        let mut prev = (0.0, 0.0);
        for w in &self.warp {
            if t <= w.to {
                return prev.0 + (t - prev.1) * (w.at - prev.0) / (w.to - prev.1);
            }
            prev = (w.at, w.to);
        }
        let end = (dur, dur * self.stretch);
        prev.0 + (t - prev.1) * (end.0 - prev.0) / (end.1 - prev.1)
    }
    /// The warp map as whole-source render anchors in frames: `(0, 0)`, each marker, and
    /// the source's end at the baseline `stretch` — so the render is exactly as long as
    /// the plain one and every reader of the stretched axis keeps working.
    pub fn warp_anchors(&self, frames: usize, sr: u32) -> Vec<(f64, f64)> {
        let mut a: Vec<(f64, f64)> =
            std::iter::once((0.0, 0.0)).chain(self.warp.iter().map(|w| (w.at * f64::from(sr), w.to * f64::from(sr)))).collect();
        let dur = frames as f64 / f64::from(sr);
        a.push((frames as f64, dur * self.stretch * f64::from(sr)));
        a
    }
}

/// Pitch edits of an audio clip. `notes` starts as the analysis' segmentation and
/// is then the user's: split, merge, shift. Times are seconds into the source.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipTune {
    pub notes: Vec<NoteEdit>,
    /// Hand-drawn pitch (pencil): `[seconds, midi]` points, sorted. Within a
    /// drawn run it replaces the note's pitch; gaps > 30 ms end a run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pencil: Vec<[f32; 2]>,
    /// Tune to Reference: the base pitch comes from another performance of the
    /// same melody; note edits and pencil then apply on top of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<RefTune>,
}

impl ClipTune {
    /// True when rendering would change the source.
    pub fn is_active(&self) -> bool {
        !self.notes.is_empty() || !self.pencil.is_empty() || self.reference.is_some()
    }
}

/// Parameters of Tune to Reference. The target pitch is derived from them
/// deterministically (`crate::reference`), so only these are stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefTune {
    /// Audio source holding the reference vocal (a cappella). Unused (0) with a `melody`.
    #[serde(default)]
    pub source: Id,
    /// 0..1: how far the pitch moves from the sung one toward the target.
    pub correction: f32,
    /// 0..1: how much of the singer's own vibrato and note transitions is kept.
    pub vibrato: f32,
    /// 0..1: note centres from the reference (1) or from the nearest scale note (0).
    pub influence: f32,
    /// Reference transposition in semitones (a multiple of 12); `None` = automatic.
    #[serde(default)]
    pub octave: Option<i32>,
    /// Key (0 = C) and scale (`pitch::scale_mask`) for the scale part of `influence`.
    #[serde(default)]
    pub key: u32,
    #[serde(default)]
    pub scale: u32,
    /// Retune speed in ms (time to reach the target note, see `NoteEdit::speed`) for notes
    /// without their own; `None` = immediate (smoothed over 35 ms only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    /// The reference is a melody from the project (piano roll notes) instead of a recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub melody: Option<Melody>,
}

/// A melody used as the reference: a copy of piano roll notes, placed on the take's own time
/// axis (seconds of its source) where the playlist played them over the clip. A copy, so a
/// later change in the piano roll never changes the vocal by itself (`melody_reference`
/// collects them again on request).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Melody {
    /// The channel the notes were taken from.
    pub channel: Id,
    /// Only notes within these seconds of the source (a piano roll selection); `None` = all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<[f64; 2]>,
    pub notes: Vec<MelodyNote>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MelodyNote {
    /// Seconds of the take's source.
    pub start: f64,
    pub end: f64,
    /// MIDI key as written (the octave to sing it in is chosen at render time).
    pub key: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteEdit {
    pub start: f64,
    pub end: f64,
    /// Pitch move in cents.
    #[serde(default)]
    pub shift: f32,
    /// 0..1: how much of the pitch drift/vibrato inside the note is flattened toward its centre.
    #[serde(default)]
    pub drift: f32,
    /// Formant move in cents (0 = natural).
    #[serde(default)]
    pub formant: f32,
    /// Level change in dB.
    #[serde(default)]
    pub gain: f32,
    /// Retune speed in ms: how long the pitch takes to reach the corrected note (95 %) when it
    /// starts or the correction changes — 0 = instant (the hard "robot" step). `None` = the
    /// reference's speed, else immediate (as before speeds existed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
}

/// Default crossfade at comp region boundaries, seconds.
pub const DEFAULT_XFADE: f32 = 0.010;
/// Longest crossfade a comp boundary may have, seconds.
pub const MAX_XFADE: f32 = 0.5;

/// One recorded pass. Takes are never cut: the comp only chooses which parts play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Take {
    pub id: Id,
    pub name: String,
    /// Source with the audio.
    #[serde(rename = "ref")]
    pub source: Id,
    /// Beats from the comp's origin (comp time, see [`Comp`]).
    pub start: f64,
    /// Length in beats.
    pub len: f64,
    /// Offset into the source, in beats at the take's start tempo. Negative offsets
    /// leave silence before the start of the source.
    #[serde(default)]
    pub offset: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl Take {
    pub fn end(&self) -> f64 {
        self.start + self.len
    }
}

/// A piece of the comp: `take` plays over `[from, to)` (comp beats).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompRegion {
    pub take: Id,
    pub from: f64,
    pub to: f64,
    /// Crossfade at `from` in seconds (the comp default when absent). A region whose
    /// end is followed by silence uses it for its fade-out as well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xfade: Option<f32>,
}

/// The project's lyrics notebook. Text only: nothing here plays or renders, it is saved,
/// undone and shared with the CLI like the rest of the song.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notebook {
    /// Tabs in display order.
    #[serde(default)]
    pub pages: Vec<LyricPage>,
}

/// One notebook page (a verse, a hook, …). Each line of `text` is one bar, counted from
/// `start_bar` (1-based like the playlist ruler); an empty line is a bar of rest, a line
/// wrapped in square brackets (`[Refren]`) is a header and takes no bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricPage {
    pub id: Id,
    pub name: String,
    #[serde(default = "first_bar")]
    pub start_bar: u32,
    #[serde(default)]
    pub text: String,
}

fn first_bar() -> u32 {
    1
}

/// A named point on the song timeline ("Intro", "Hook", "Drop"): the Playlist draws it on the
/// ruler, the playhead jumps to it, and the stretch up to the next marker is a section that can
/// be looped. Only a label: it never changes what plays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub id: Id,
    /// Position in beats on the song timeline, like a clip's `start`.
    pub at: f64,
    #[serde(default)]
    pub name: String,
}

/// Limits of the markers (a bad CLI script must not bloat every undo snapshot).
pub const MARKERS_MAX: usize = 256;
pub const MARKER_NAME_MAX: usize = 80;

/// Limits of a notebook (a bad CLI script must not bloat every undo snapshot).
pub const NOTEBOOK_MAX_PAGES: usize = 64;
pub const NOTEBOOK_MAX_TEXT: usize = 100_000;
pub const NOTEBOOK_MAX_BAR: u32 = 9_999;

/// Length limit of one note's lyric syllable (a word or a short chunk, never a line).
pub const NOTE_LYRIC_MAX: usize = 64;

/// A take group and its comp. Times are in **comp beats**: a clip of kind `comp`
/// maps them to the timeline like an audio clip maps its source (`offset` = comp
/// beat at the clip's start), so moving, trimming or splitting the clip just works.
/// `regions` are sorted and do not overlap; gaps are silent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comp {
    pub id: Id,
    pub name: String,
    pub takes: Vec<Take>,
    pub regions: Vec<CompRegion>,
    /// Default crossfade at region boundaries, seconds.
    #[serde(default = "default_xfade")]
    pub xfade: f32,
}

fn default_xfade() -> f32 {
    DEFAULT_XFADE
}

impl Comp {
    pub fn take(&self, id: Id) -> Option<&Take> {
        self.takes.iter().find(|t| t.id == id)
    }
    /// Earliest take start and latest take end (comp beats).
    pub fn extent(&self) -> (f64, f64) {
        let a = self.takes.iter().map(|t| t.start).fold(f64::INFINITY, f64::min);
        let b = self.takes.iter().map(|t| t.end()).fold(f64::NEG_INFINITY, f64::max);
        if a.is_finite() {
            (a, b)
        } else {
            (0.0, 0.0)
        }
    }
    /// Puts `take` over `[from, to)`, replacing whatever played there, and merges
    /// neighbouring pieces of the same take. The range is clipped to the take.
    pub fn write(&mut self, take: Id, from: f64, to: f64) {
        let Some(t) = self.take(take) else { return };
        let (from, to) = (from.max(t.start), to.min(t.end()));
        if to - from <= 1e-9 {
            return;
        }
        let mut out = Vec::with_capacity(self.regions.len() + 2);
        for r in &self.regions {
            if r.to <= from || r.from >= to {
                out.push(*r);
                continue;
            }
            if r.from < from {
                out.push(CompRegion { to: from, ..*r });
            }
            if r.to > to {
                out.push(CompRegion { from: to, xfade: None, ..*r });
            }
        }
        out.push(CompRegion { take, from, to, xfade: None });
        out.sort_by(|a, b| a.from.total_cmp(&b.from));
        self.regions = merge_regions(out);
    }
    /// Removes a take and every region that plays it.
    pub fn remove_take(&mut self, id: Id) {
        self.takes.retain(|t| t.id != id);
        self.regions.retain(|r| r.take != id);
    }
}

/// Joins touching regions of the same take (input sorted by `from`).
pub fn merge_regions(sorted: Vec<CompRegion>) -> Vec<CompRegion> {
    let mut merged: Vec<CompRegion> = Vec::with_capacity(sorted.len());
    for r in sorted {
        match merged.last_mut() {
            Some(m) if m.take == r.take && (r.from - m.to).abs() < 1e-9 => m.to = m.to.max(r.to),
            _ => merged.push(r),
        }
    }
    merged
}

impl Project {
    pub fn alloc_id(&mut self) -> Id {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn channel(&self, id: Id) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// The sampler channel that plays a standard-library file: the first one there is, or a
    /// new one (appended, named and coloured after the file, rooted at the file's pitch).
    pub fn factory_channel(&mut self, file: &str) -> Option<Id> {
        let f = crate::factory::file(file)?;
        let source = crate::factory::source(self, file)?;
        if let Some(c) = self.channels.iter().find(|c| c.sample_source() == Some(source)) {
            return Some(c.id);
        }
        let id = self.alloc_id();
        let mut ch = Channel::sampler(id, f.name, crate::factory::color(f), source);
        ch.root = f.root;
        self.channels.push(ch);
        Some(id)
    }

    /// The kit a new project starts with, as in FL Studio's template: four samplers from the
    /// standard library. Returns their ids (kick, clap, hat, snare).
    pub fn add_starter_kit(&mut self) -> [Id; 4] {
        STARTER_KIT.map(|(file, name)| {
            let id = self.factory_channel(file).expect("the starter kit is in the standard library");
            if let Some(c) = self.channels.iter_mut().find(|c| c.id == id) {
                c.name = name.into();
            }
            id
        })
    }

    /// Brings a project up to date and makes it consistent: pattern lengths are derived, a
    /// project without channels gets the starter kit so the Channel Rack is never empty.
    /// Idempotent; a project that is already current is unchanged.
    pub fn migrate(&mut self) {
        // whole bars of the pattern's own grid (the signature where it was created, 4/4 for
        // everything from before the map): stable, never the arrangement's current state
        for pt in self.patterns.iter_mut() {
            pt.bar = pt.bar_beats();
            pt.fit_len();
        }
        if self.channels.is_empty() {
            self.add_starter_kit();
        }
        // a stored Resonator out of range would play (playback clamps) but refuse every edit
        for ch in &mut self.channels {
            if let ChannelSrc::Resonator { resonator } = &mut ch.src {
                resonator.normalize();
            }
        }
        // a hand-edited or scripted file may carry an unclamped song info: store it as the op would
        self.meta = std::mem::take(&mut self.meta).sanitized();
        // synth presets were named in Polish before 0.9.30: the preset reference follows the
        // rename, and so does a synth channel still called after a preset, and an insert named
        // after such a channel (any other name is the user's and stays)
        let renamed = |n: &str| crate::poly::presets::LEGACY_NAMES.iter().find(|(old, _)| *old == n).map(|(_, new)| new.to_string());
        let mut moved: Vec<(String, String)> = vec![];
        for ch in &mut self.channels {
            if let ChannelSrc::Synth { synth } = &mut ch.src {
                if let Some(new) = synth.preset.as_deref().and_then(renamed) {
                    synth.preset = Some(new);
                }
                if let Some(new) = renamed(&ch.name) {
                    moved.push((std::mem::replace(&mut ch.name, new.clone()), new));
                }
            }
        }
        for ins in &mut self.inserts {
            if let Some((_, new)) = moved.iter().find(|(old, _)| *old == ins.name) {
                ins.name = new.clone();
            }
        }
        // a pattern split per channel is called "<pattern> – <channel>"
        for pt in &mut self.patterns {
            if let Some((old, new)) = moved.iter().find(|(old, _)| pt.name.ends_with(&format!(" – {old}"))) {
                pt.name = format!("{} – {new}", &pt.name[..pt.name.len() - old.len() - " – ".len()]);
            }
        }
        // saturator parameters from before the character saturator
        for ins in &mut self.inserts {
            for fx in ins.fx.iter_mut().filter(|f| f.kind == FxKind::Sat) {
                if crate::dsp::saturator::migrate_params(&mut fx.params) {
                    fx.preset = None;
                }
            }
        }
        // the first delay (time / feedback / mix only): same sound with the new parameters, and
        // automation of its time and feedback rescaled to the new ranges
        let mut old_delays = vec![];
        for ins in &mut self.inserts {
            for fx in ins.fx.iter_mut().filter(|f| f.kind == FxKind::Delay) {
                if crate::dsp::delay::migrate_params(&mut fx.params) {
                    fx.preset = None;
                    old_delays.push(fx.id);
                }
            }
        }
        for a in &mut self.automations {
            if let AutoTarget::Fx { fx_id, param } = &a.target {
                if old_delays.contains(fx_id) {
                    for pt in a.points.iter_mut() {
                        pt.v = crate::dsp::delay::migrate_auto_value(param, pt.v);
                    }
                }
            }
        }
        // projects from before the 20 s reverb decay: its automation lands on the same seconds
        if self.version < 3 {
            let reverbs: Vec<Id> = self.inserts.iter().flat_map(|i| &i.fx).filter(|f| f.kind == FxKind::Reverb).map(|f| f.id).collect();
            for a in &mut self.automations {
                if let AutoTarget::Fx { fx_id, param } = &a.target {
                    if param == "size" && reverbs.contains(fx_id) {
                        for pt in a.points.iter_mut() {
                            pt.v = crate::dsp::reverb_v2::migrate_auto_size(pt.v);
                        }
                    }
                }
            }
        }
        // a file is data, not an op: nothing else on the load path bounds the map (the op path
        // refuses above the cap, the compiled copy truncates), so a hand-edited file with more
        // points than can ever play would sit raw in the project — bring it to the same bound
        // ON THE SAME ORDER: `TempoMap::compile` sorts by the clamped beat before it caps, and
        // capping in file order would keep a different set (a 4097-point file that stores its
        // beat-0 anchor last would lose it, and the next save would write the loss)
        self.tempo_points.sort_by(|a, b| a.beat.clamp(0.0, TOTAL_BEATS).total_cmp(&b.beat.clamp(0.0, TOTAL_BEATS)));
        self.tempo_points.truncate(MAX_TEMPO_POINTS);
        // signature points, same order (sort by the clamped beat, then cap)
        self.sig_points.sort_by(|a, b| a.beat.clamp(0.0, TOTAL_BEATS).total_cmp(&b.beat.clamp(0.0, TOTAL_BEATS)));
        self.sig_points.truncate(MAX_SIG_POINTS);
        // clip warp markers, the same idea per clip: a hand-edited file skips the op path's
        // validation, so the load path brings each map to what that path would accept (a
        // source that is not in the file leaves its clips' maps alone — they cannot render anyway)
        for clip in &mut self.clips {
            if clip.warp.is_empty() {
                continue;
            }
            if let Some(dur) = self.sources.iter().find(|s| s.id == clip.source).map(|s| s.dur) {
                normalize_warp(&mut clip.warp, dur, clip.stretch);
            }
        }
        // MIDI CC maps: one per CC number (a hand-edited file may repeat), last one wins;
        // ranges clamped into the normalized envelope domain (non-finite reads as the
        // default full range — clamp passes NaN through) and out-of-range CC numbers
        // dropped (a file is data: nothing here can refuse)
        // A global-only target (the selected channel) cannot address a project's binding:
        // the op refuses it, so a hand-edited file's entry drops here — a later learn
        // (whose whole list must pass the op) is not poisoned by it.
        let incoming: Vec<MidiMap> = std::mem::take(&mut self.cc_maps)
            .into_iter()
            .filter(|m| !matches!(m.target, AutoTarget::SelChanVol | AutoTarget::SelChanPan))
            .collect();
        self.cc_maps = normalize_cc_maps(incoming);
        self.version = self.version.max(PROJECT_VERSION);
        // ids the file used must stay taken (the CC maps' ids too: a retained binding's
        // id must not be handed out again)
        let max = self
            .channels
            .iter()
            .map(|c| c.id)
            .chain(self.sources.iter().map(|s| s.id))
            .chain(self.cc_maps.iter().map(|m| m.id))
            .max()
            .unwrap_or(0);
        if max >= self.next_id {
            self.next_id = max + 1;
        }
    }

    /// Reads a project from a file's JSON. Files from before the standard library named
    /// built-in synthesised drums (`"kind":"inst"` channels, or `inst` on notes before there
    /// were channels); those now play the closest standard-library sample.
    pub fn from_json(mut v: serde_json::Value) -> Result<Self, serde_json::Error> {
        use serde_json::{json, Value};
        const LEGACY: [(&str, &str); 4] =
            [("kick", "kick-808-short.flac"), ("clap", "clap-808.flac"), ("hat", "hat-808-closed.flac"), ("bass", "bass-808-short.flac")];
        migrate_sampler_envelopes(&mut v);
        let file_of = |inst: &Value| LEGACY.iter().find(|(k, _)| inst.as_str() == Some(k)).map(|(_, f)| *f);
        // (channel index or None for "notes of this instrument", file)
        let mut chans: Vec<(usize, &str)> = vec![];
        let mut loose: Vec<&str> = vec![];
        if let Some(list) = v.get("channels").and_then(Value::as_array) {
            for (i, c) in list.iter().enumerate() {
                if c.get("kind").and_then(Value::as_str) == Some("inst") {
                    chans.push((i, file_of(&c["inst"]).unwrap_or(LEGACY[0].1)));
                }
            }
        }
        for pt in v.get("patterns").and_then(Value::as_array).into_iter().flatten() {
            for n in pt.get("notes").and_then(Value::as_array).into_iter().flatten() {
                if n.get("ch").is_none() {
                    if let Some(f) = n.get("inst").and_then(file_of) {
                        if !loose.contains(&f) {
                            loose.push(f);
                        }
                    }
                }
            }
        }
        if chans.is_empty() && loose.is_empty() {
            return serde_json::from_value(v);
        }
        // park the legacy channels as samplers of source 0, read, then give them their sample
        for (i, _) in &chans {
            let c = &mut v["channels"][*i];
            c["kind"] = json!("sample");
            c["source"] = json!(0);
        }
        for pt in v.get_mut("patterns").and_then(Value::as_array_mut).into_iter().flatten() {
            for n in pt.get_mut("notes").and_then(Value::as_array_mut).into_iter().flatten() {
                if n.get("ch").is_none() {
                    // a negative-free marker: 1-based index into `loose`, resolved below
                    let k = n.get("inst").and_then(file_of).and_then(|f| loose.iter().position(|x| *x == f));
                    n["ch"] = json!(k.map(|k| k as u64 + 1).unwrap_or(0));
                    n["legacy"] = json!(true);
                }
            }
        }
        let legacy_notes: Vec<Vec<bool>> = v
            .get("patterns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|pt| pt.get("notes").and_then(Value::as_array).into_iter().flatten().map(|n| n.get("legacy").is_some()).collect())
            .collect();
        let mut p: Project = serde_json::from_value(v)?;
        let top = p.channels.iter().map(|c| c.id).chain(p.sources.iter().map(|s| s.id)).max().unwrap_or(0);
        p.next_id = p.next_id.max(top + 1);
        for (i, file) in chans {
            let (source, f) = (crate::factory::source(&mut p, file), crate::factory::file(file));
            if let (Some(source), Some(f), Some(c)) = (source, f, p.channels.get_mut(i)) {
                // the synthesised bass held its note; the drums rang out
                let sampler = SamplerState { env: file == LEGACY[3].1, ..Default::default() };
                c.src = ChannelSrc::Sample { source, sampler, slices: Vec::new() };
                c.root = f.root;
            }
        }
        let ids: Vec<Id> = loose.iter().map(|f| p.factory_channel(f).unwrap_or(0)).collect();
        for (id, file) in ids.iter().zip(&loose) {
            if let Some(ChannelSrc::Sample { sampler, .. }) = p.channels.iter_mut().find(|c| c.id == *id).map(|c| &mut c.src) {
                sampler.env = *file == LEGACY[3].1;
            }
        }
        for (pt, flags) in p.patterns.iter_mut().zip(legacy_notes) {
            for (n, legacy) in pt.notes.iter_mut().zip(flags) {
                if legacy {
                    n.ch = (n.ch as usize).checked_sub(1).and_then(|k| ids.get(k)).copied().unwrap_or(0);
                }
            }
            pt.notes.retain(|n| n.ch != 0);
        }
        Ok(p)
    }

    pub fn comp(&self, id: Id) -> Option<&Comp> {
        self.comps.iter().find(|c| c.id == id)
    }

    pub fn insert(&self, id: Id) -> Option<&Insert> {
        self.inserts.iter().find(|m| m.id == id)
    }

    pub fn find_fx(&self, fx_id: Id) -> Option<(&Insert, &Fx)> {
        self.inserts.iter().find_map(|m| m.fx.iter().find(|f| f.id == fx_id).map(|f| (m, f)))
    }

    /// A track plays: not muted, and when any track is soloed only the soloed ones do —
    /// the mixer's solo rule, which the graph, renders and analysis must agree on.
    pub fn track_audible(&self, t: &Track) -> bool {
        self.track_audible_with(t, self.tracks.iter().any(|t| t.solo))
    }
    /// The same rule with the solo aggregate hoisted: callers that loop over tracks or clips
    /// compute `any_solo` once per operation instead of rescanning per item.
    pub fn track_audible_with(&self, t: &Track, any_solo: bool) -> bool {
        !t.muted && (!any_solo || t.solo)
    }

    /// The mixer insert a clip is heard on: its own (audio and comp clips), else its track's.
    pub fn clip_insert(&self, c: &Clip) -> Id {
        c.insert
            .filter(|id| self.inserts.iter().any(|m| m.id == *id))
            .unwrap_or_else(|| self.tracks.get(c.track as usize).map_or(0, |t| t.insert))
    }

    pub fn marker(&self, id: Id) -> Option<&Marker> {
        self.markers.iter().find(|m| m.id == id)
    }

    /// The compiled signature map (no points = 4/4 everywhere). Every bars-math site —
    /// the ruler, snap, the metronome's accents, the CLI's bar conversions — reads this
    /// instead of a hard [`BAR_BEATS`].
    pub fn sig_map(&self) -> SigMap {
        SigMap::compile(&self.sig_points)
    }

    /// The file's signatures: the 4/4 opener when no point sits at beat 0, then every
    /// point — what [`crate::midi_file::write`] stamps, one signature meta per event.
    pub fn midi_sig_events(&self) -> Vec<(f64, u8, u8)> {
        let mut pts: Vec<&SigPoint> = self.sig_points.iter().collect();
        pts.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        let mut out: Vec<(f64, u8, u8)> = vec![];
        if pts.first().is_none_or(|p| p.beat > 1e-9) {
            out.push((0.0, 4, 4));
        }
        for p in pts {
            out.push((p.beat, p.num, p.den));
        }
        out
    }

    /// The section a marker starts: from it to the next marker further on, or to the song end
    /// when it is the last one (at least a bar). `None` for an unknown marker.
    pub fn marker_section(&self, id: Id) -> Option<LoopRange> {
        let m = self.marker(id)?;
        let next = self.markers.iter().filter(|x| x.at > m.at + 1e-9).map(|x| x.at).fold(f64::INFINITY, f64::min);
        let b = if next.is_finite() { next } else { self.song_end().max(m.at + self.sig_map().bar_beats_at(m.at)) };
        Some(LoopRange { a: m.at, b: b.min(TOTAL_BEATS).max(m.at + 1.0 / 64.0) })
    }

    /// End of the last clip, rounded up to a bar; at least one bar.
    /// Where the song ends (SONG playback wraps there, a song export stops there): the bar the
    /// last clip ends in. A clip running into the next bar by less than [`SONG_END_SLACK`] (an
    /// audio file a hair longer than its bars: encoder padding, a click of tail) does not add
    /// that bar, so the playhead goes back to the start as soon as the music is over. A clip
    /// that *starts* in a bar always keeps that bar.
    pub fn song_end(&self) -> f64 {
        let end = self.clips.iter().fold(4.0f64, |m, c| m.max(c.start + c.len - SONG_END_SLACK).max(c.start + 1e-6));
        // only the putClips op validates ranges; a project file can carry a clip past the
        // song, and a position that large overflows the bar count (1e308 over a 1/16 bar is
        // infinity) — clamp into the song before the map conversion
        let end = end.min(TOTAL_BEATS);
        let map = self.sig_map();
        map.beat_at_bar(map.bar_at(end - 1e-9) + 1.0).min(TOTAL_BEATS)
    }

    /// The demo song (see [`crate::demo::demo_project`]).
    pub fn demo() -> Self {
        crate::demo::demo_project()
    }

    /// The small fixed song tests and benchmarks build on.
    pub fn sketch() -> Self {
        crate::demo::sketch_project()
    }

    pub fn empty() -> Self {
        crate::demo::empty_project()
    }

    /// The empty project with track n sent to mixer insert n (tests and benchmarks).
    pub fn routed() -> Self {
        crate::demo::routed_project()
    }
}
