//! The non-real-time side of the engine: owns the project, undo history and the
//! loaded audio, turns edits into ready-built structures for the audio thread,
//! finalises recordings, and publishes telemetry.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::analysis::Analyzer;
use crate::catalog::param_block_in;
use crate::errors::{ERR_INVALID_TARGET, ERR_REVISION_CONFLICT};
use crate::midi::{self, MidiMsg, MidiRecorder};
use crate::model::*;
use crate::ops::{self, Dirty, Op};
use crate::synth::MetronomeSound;

mod analysis;
mod chord_audition;
pub use chord_audition::{AuditionMix, AuditionRequest, AuditionSpan};
mod clip_sampler;
mod graph;
mod import;
mod midi_cc;
mod preview;
pub(crate) mod tempo;
pub use preview::{PreviewWave, PREVIEW_WAVE_PAIRS};
mod project_files;
mod render;
mod takes;
mod variation;
pub use variation::VariationInput;

pub use analysis::{PitchView, VoiceBake};

impl Engine {
    /// The tempo map's beat → seconds conversion (the phrase-timing clock the
    /// voice bake shares with playback).
    pub fn tempo_seconds_at(&self, beat: f64) -> f64 {
        self.core.lock().project.tempo_map().seconds_at(beat)
    }
}
pub use clip_sampler::ClipSample;
use graph::{build_graph, build_timeline, c_watch, comp_audio, live_audition, mix_state, monitor_of, playback_latency_with, sample_audio};
pub use graph::{playback_latency, DECLICK_S};
pub use import::{Fitted, ImportFileError, Imported};
pub(crate) use project_files::project_document;
use project_files::{audio_dir, fresh_path, load_library_sources, sanitize};
pub use project_files::{backup_path, scratch_dir};
pub use render::{
    decay_hold_s, pattern_project, AppliedCleanup, CleanupTarget, InPlace, PlacedStems, StemFile, StemRegion, TailReport,
    IN_PLACE_MAX_TAIL_S, STEMS_MAX_S,
};

use crate::processor::{ParamBlock, Processor};
use crate::rt::*;
use crate::sources::{write_wav, Audio, SourceStore};

/// Creates processors the engine cannot build itself (hosted plugins).
pub trait PluginFactory: Send + Sync {
    /// `live` is false for offline renders: the factory must not replace the live instance's handle.
    fn create(&self, fx_id: Id, plugin: &PluginRef, sample_rate: f32, max_block: usize, live: bool) -> Result<Box<dyn Processor>, String>;
    /// A plugin instrument for channel `chan_id`, prepared for `sample_rate` / `max_block`.
    /// `live` as for [`PluginFactory::create`] (false: an offline render's own instance, in
    /// offline processing mode). [`PluginFactory::release`] and [`PluginFactory::state`] take
    /// the channel id for it (ids are unique across effects and channels).
    fn create_instrument(
        &self,
        _chan_id: Id,
        plugin: &PluginRef,
        _sample_rate: f32,
        _max_block: usize,
        _live: bool,
    ) -> Result<Box<dyn crate::processor::Instrument>, String> {
        Err(format!("{} cannot be loaded: this build has no plugin host", plugin.name))
    }
    /// Prepare everything about these plugins that may be slow and needs no instance (Synkopa's
    /// safety check of a plugin used for the first time), so the `create` calls the engine
    /// makes under its lock are quick. Called without the engine lock, before an edit or a
    /// project load that adds them; `instrument` per plugin. Default: nothing.
    fn vet(&self, _plugins: &[(Id, &PluginRef, bool)]) {}
    /// The effect left the project (or the engine is rebuilding everything).
    fn release(&self, _fx_id: Id) {}
    /// Current opaque state of a live instance (base64), for saving.
    fn state(&self, _fx_id: Id) -> Option<String> {
        None
    }
    /// Whether hosted plugin `fx_id` (an effect, or a plugin instrument's channel) currently
    /// lists parameter `param_id`. Automation targets (`AutoTarget::Plugin`,
    /// `AutoTarget::PluginInst`) are validated against this at
    /// `apply` time, so a stale or unknown id is an error, not a dead envelope.
    fn has_plugin_param(&self, _fx_id: Id, _param_id: u32) -> bool {
        false
    }
    /// The latency a live instance reports now, when it may have changed since it was
    /// created (a plugin switching to a look-ahead mode). `None`: unknown or unchanged
    /// is the processor's own [`Processor::latency_samples`]. Called without the engine
    /// lock held, from the engine's housekeeping thread (about twice a second).
    fn latency(&self, _fx_id: Id) -> Option<usize> {
        None
    }
    /// Totals for process-isolated plugins (see `wave-plugin-iso`): blocks a
    /// remote worker answered too late, worker deaths, successful respawns and
    /// the last affected instance id. Polled by housekeeping into `Shared` for
    /// the telemetry frame. Default: isolation off or nothing to report.
    fn iso_stats(&self) -> IsoStats {
        IsoStats::default()
    }
}

/// Running totals for process-isolated plugins, surfaced in the telemetry frame
/// the same way `sheds`/`hogged` are. `last_id` is the fx or channel id of the
/// most recently crashed instance (0 while none).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IsoStats {
    /// Blocks a remote worker answered too late (silence went out instead).
    pub late: u32,
    /// Realtime messages (notes, CCs) dropped with a worker's ring full.
    pub dropped: u32,
    /// Worker process deaths.
    pub died: u32,
    /// Workers that came back with the last saved state.
    pub restarts: u32,
    /// The last instance (fx or channel id) whose worker died.
    pub last_id: u64,
}

pub struct NoPlugins;
impl PluginFactory for NoPlugins {
    fn create(&self, _: Id, p: &PluginRef, _: f32, _: usize, _: bool) -> Result<Box<dyn Processor>, String> {
        Err(format!("{} cannot be loaded: this build has no plugin host", p.name))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TransportDto {
    pub playing: bool,
    pub rec: bool,
    pub monitor: bool,
    pub metro: bool,
    pub count_in: bool,
    pub start_beat: f64,
    /// The recording filter (FL's right-click on Record): the input's audio becomes takes.
    pub rec_audio: bool,
    /// The recording filter: notes played on a MIDI keyboard become a pattern.
    pub rec_notes: bool,
    /// Input quantize of recorded notes: their starts move to multiples of this many beats
    /// (lengths kept); 0 = as played.
    pub rec_quantize: f64,
    /// The recording filter: control tweaks during playback are captured into automation
    /// envelopes. The UI's capture reads this; the MIDI-controller capture to come reads it
    /// in the audio thread. Stored here so every transport setting lives in one place.
    pub rec_automation: bool,
    /// Automation capture keeps writing the held value after the control is released, until
    /// the transport stops (Ableton's latch; the default is touch).
    pub rec_auto_latch: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StateDto {
    pub project: Project,
    pub revision: u64,
    pub can_undo: bool,
    pub can_redo: bool,
    /// What the step Ctrl+Z would take back was called (the UI's drag name, a script's
    /// `--label`): "Move clips", "synkopa watch: song.rs" — for the Edit menu.
    pub undo_label: Option<String>,
    /// Same for the step Ctrl+Shift+Z would redo.
    pub redo_label: Option<String>,
    pub transport: TransportDto,
    pub path: Option<String>,
    pub dirty: bool,
    /// The revision at which the current project replaced another one (new, open, recovery).
    /// It moves only then: the UI arms every learned CC binding a state holds when it
    /// moves, and only the new or changed ones otherwise.
    pub replaced_at: u64,
    /// Effects that failed to load (plugin missing etc.): fx id → message.
    pub fx_errors: HashMap<Id, String>,
    /// Comp id → take being auditioned (played instead of the comp). Live only.
    pub audition: HashMap<Id, Id>,
    /// Audio clips whose time-stretch is being rendered; they play resampled until it is.
    pub stretching: Vec<Id>,
    /// Audio clips whose time-stretch failed (they play resampled): clip id → message.
    pub stretch_errors: HashMap<Id, String>,
    /// Automations a manual tweak overrode while playing (see [`Core::auto_overrides`]).
    pub overridden_autos: Vec<Id>,
    /// Sources whose audio is not loaded (file moved, deleted, unreadable; they play
    /// silence): source id → why. Relink them with [`Engine::relink_sources`].
    pub missing: HashMap<Id, String>,
}

/// A source to point at another file ([`Engine::relink_sources`]).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Relink {
    pub source_id: Id,
    pub path: String,
}

/// How one relink went.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relinked {
    pub source_id: Id,
    pub path: String,
    /// `None` = done; otherwise why not (the source is unchanged).
    pub error: Option<String>,
    /// Done, but the file's length differs from the one the project remembers.
    pub length_differs: bool,
}

/// What [`Engine::relink_search`] did.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelinkSearch {
    /// Sources relinked (one undo step).
    pub relinked: Vec<Relinked>,
    /// Missing sources the user has to choose for: id → files, best first (several files of
    /// that name, only a converted one, or a different length).
    pub candidates: HashMap<Id, Vec<crate::relink::Candidate>>,
    /// Missing sources nothing was found for.
    pub not_found: Vec<Id>,
    /// Directory entries looked at.
    pub scanned: usize,
    /// The search stopped at its limit before seeing the whole folder.
    pub truncated: bool,
}

/// What `Engine::make_unique_audio` made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MadeUnique {
    pub source_id: Id,
    /// Index of the new track (right below the clips' old one).
    pub track: u32,
    /// The insert the new track plays into: the old track's (the master unless routed).
    pub insert_id: Id,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Op(#[from] ops::OpError),
    #[error("{0}")]
    Msg(String),
    /// Offline render was aborted by the caller before a file was written.
    #[error("cancelled")]
    Cancelled,
}

#[derive(Clone, Copy, Debug)]
pub enum RenderTail {
    Seconds(f64),
    /// Let one full pass initialize effects, then keep a second pass of the same length.
    Wrap,
    /// Let effects and releases ring out after `to` until the output has stayed below
    /// [`DECAY_FLOOR`] for [`decay_hold_s`] (a delay's silent gap between echoes is not the end),
    /// at most `max` seconds; the result ends on the last audible frame, never before `to`.
    /// The render may run up to [`decay_hold_s`] past `max` only to hear that silence (none of
    /// it is kept); a tail still sounding at `max` is cut there and reported as limited.
    Decay {
        max: f64,
    },
}

/// Level under which a ringing tail counts as finished (-90 dBFS).
pub const DECAY_FLOOR: f32 = 3.162e-5;
/// Longest tail a [`RenderTail::Decay`] export keeps after the end: a 20 s reverb (the
/// Reverb's longest) falls 90 dB in 30 s; a feedback delay set never to die out, or a plugin
/// that hums on its own, stops here instead of rendering forever.
pub const AUTO_TAIL_MAX_S: f64 = 30.0;

/// Progress of an offline render, reported between DSP blocks (on the rendering thread).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderProgress {
    /// Time-stretching clips nobody has played yet: `done` of `total` finished.
    Preparing { done: usize, total: usize },
    /// `done` of `total` frames rendered (a wrapped loop's warm-up pass and the delay
    /// compensation count too); `peak` is the largest |sample| since the previous report and
    /// `beat` the song position just rendered (past `to` while the tail rings out).
    Rendering { done: usize, total: usize, peak: f32, beat: f64 },
}

impl From<String> for EngineError {
    fn from(s: String) -> Self {
        EngineError::Msg(s)
    }
}

type Listener = Box<dyn Fn(&StateDto) + Send + Sync>;
type FrameSink = Box<dyn Fn(Vec<u8>) + Send + Sync>;

/// Input being recorded. With loop recording it holds several passes; `marks` are the
/// frames where each later pass begins (the audio thread sends a NaN frame at the wrap).
struct RecBuf {
    track: usize,
    /// Beat where the first pass starts (NaN until the audio thread has punched in).
    start: f64,
    /// Frames of input to drop from the front so the take lines up with what the
    /// performer heard: device round trip + plugin delay compensation of the playback.
    /// Set at the start from the device estimate then; replaced in [`RecBuf::resolve`] by the
    /// mean round trip measured while the take was capturing, when there is one.
    skip: usize,
    /// The mixer's playback latency `skip` was taken with: the graph keeps it until the take ends.
    pdc: usize,
    /// Loop range when recording in passes.
    lap: Option<(f64, f64)>,
    sr: u32,
    data: Vec<f32>,
    marks: Vec<usize>,
    nans: u32,
    /// Peaks of the current pass only (the live clip restarts every pass).
    peaks: Vec<f32>,
    peaks_sent: usize,
    acc: (f32, f32, usize),
    /// The take reached [`TAKE_MAX_SECONDS`]: input is dropped from here on and the take
    /// ends at the next housekeeping tick.
    full: bool,
}

impl RecBuf {
    fn frames(&self) -> usize {
        self.data.len() / 2
    }
    fn pass_start_frame(&self) -> usize {
        self.marks.last().copied().unwrap_or(0)
    }
    fn pass_start_beat(&self) -> f64 {
        match (self.lap, self.marks.is_empty()) {
            (Some((a, _)), false) => a,
            _ => self.start,
        }
    }
    /// Reads what the audio thread learned during the take (before its `Shared` goes away):
    /// a punch-in take starts where capturing began, and the device round trip is the one
    /// measured while it captured (the estimate at the start may not have settled).
    fn resolve(&mut self, shared: &Shared) {
        if self.start.is_nan() {
            self.start = shared.rec_start();
        }
        if let Some(io) = shared.take_latency() {
            self.skip = io as usize + self.pdc;
        }
    }
    fn push(&mut self, x: f32) {
        if self.full {
            return;
        }
        if self.frames() >= TAKE_MAX_SECONDS * self.sr as usize {
            self.full = true;
            return;
        }
        if x.is_nan() {
            self.nans += 1;
            if self.nans.is_multiple_of(2) {
                self.marks.push(self.frames());
                self.peaks.clear();
                self.peaks_sent = 0;
                self.acc = (0.0, 0.0, 0);
            }
            return;
        }
        self.data.push(x);
        if self.data.len() % 2 == 1 {
            return;
        }
        let f = self.frames() - 1;
        let v = (self.data[f * 2] + self.data[f * 2 + 1]) * 0.5;
        self.acc.0 = self.acc.0.min(v);
        self.acc.1 = self.acc.1.max(v);
        self.acc.2 += 1;
        if self.acc.2.is_multiple_of((self.sr as usize / 100).max(1)) {
            self.peaks.push(self.acc.0);
            self.peaks.push(self.acc.1);
            self.acc.0 = 0.0;
            self.acc.1 = 0.0;
        }
    }
}

struct Wires {
    cmds: rtrb::Producer<Cmd>,
    garbage: rtrb::Consumer<Garbage>,
    record: rtrb::Consumer<f32>,
    analyzer: Analyzer,
    sr: f32,
    max_block: usize,
}

/// The mix assistant's side of a stream (`crate::masking`): the inserts' post-fader taps (by
/// insert index) and the detector. Its own lock, so the analysis never holds up an edit.
struct MaskWires {
    taps: Vec<rtrb::Consumer<f32>>,
    detector: crate::masking::Detector,
    /// Project revision the detector was last configured for (`u64::MAX`: never).
    rev: u64,
}

/// One undo step: the project before the edit, and what the edit was called (the UI's drag
/// name, a script's `--label`) — the Edit menu shows it.
#[derive(Clone, PartialEq)]
pub struct UndoStep {
    pub project: Project,
    pub label: Option<String>,
}

/// Which way [`Engine::time_travel`] moves: pop an undo step (redo pushes back onto undo) or
/// the reverse.
enum Travel {
    Back,
    Forward,
}

/// A remembered pickup anchor: the normalized value the UI armed, and the binding (target
/// and range on its CC) whose parameter position it is.
#[derive(Clone)]
pub(crate) struct CcAnchor {
    id: Id,
    target: AutoTarget,
    min: f32,
    max: f32,
    value: f32,
}

impl CcAnchor {
    /// True while `cc` still carries the enabled binding this anchor was armed for — the
    /// binding that drives now: a project's map shadows the app-level global one on the
    /// same CC, so only the winner counts (an anchor whose binding is shadowed must not
    /// arm the binding that replaced it).
    fn still_bound(&self, c: &Core, cc: u8) -> bool {
        let active = c
            .project
            .cc_maps
            .iter()
            .find(|m| m.enabled && m.cc == cc)
            .or_else(|| c.global_cc_maps.iter().find(|m| m.enabled && m.cc == cc));
        active.is_some_and(|m| m.id == self.id && m.target == self.target && m.min == self.min && m.max == self.max)
    }
}

pub(crate) struct Core {
    project: Project,
    undo: Vec<UndoStep>,
    redo: Vec<UndoStep>,
    revision: u64,
    gesture: Option<Project>,
    /// What the open gesture is called (the drag's label).
    gesture_label: Option<String>,
    /// A transient edit inside the open gesture was not reported to listeners yet.
    gesture_unreported: bool,
    /// A file imported on the way to another edit (`import_audio_with`, `step` false): the
    /// project before it, and the revision the import left. The next undo step taken while the
    /// project is still at that revision starts from here, so undoing that edit takes the
    /// imported source back out too.
    import_base: Option<(u64, Project)>,
    sources: SourceStore,
    path: Option<PathBuf>,
    saved_revision: u64,
    /// The revision at which the current project replaced another one (new, open, recovery).
    /// Ordinary edits move `revision` too, so equality with it says nothing about which
    /// project a caller read: a learned binding's anchor, computed at revision `r`, is stale
    /// once `r < replaced_at`.
    replaced_at: u64,
    /// The pickup anchor the UI last armed per CC number (0..127), with the binding it is
    /// the position of: what a learned binding picks up against. Cleared when another
    /// project replaces this one, and handed to every new audio stream — a fresh `Rt` starts
    /// with no anchors of its own, and a binding without one is inert. An anchor whose
    /// binding has since changed (the CC re-learned, the binding undone away) is dropped at
    /// that hand-over, never given to what rides the CC now.
    cc_anchors: Vec<Option<CcAnchor>>,
    /// Last static value of each enabled CC target, before any realtime MIDI or automation.
    cc_manual_values: Vec<Option<(MidiMap, f32)>>,
    /// The packed landed value (`rt::pack_cc`) last read per CC number from the stream's
    /// [`Shared`]: only a new one is committed to the project.
    cc_seen: Vec<u64>,
    /// `Cmd::CcReset`s sent to the current stream: a landed value written before the
    /// audio thread processed the last one belongs to the replaced project.
    cc_resets: u32,
    /// The controller burst being committed: one undo step per burst, like a knob drag.
    cc_burst: Option<midi_cc::CcBurst>,
    /// The targets of the enabled bindings when the audio thread was last synced: one that
    /// loses its binding is sent its project value again (the controller wrote it live).
    cc_bound: Vec<AutoTarget>,
    /// App-level CC bindings that survive projects (`global-midi-maps.json`, see the app
    /// crate): merged into the timeline under the project's own maps — a CC the project
    /// binds shadows its global twin until the project link is gone. Not part of the
    /// project: no undo step, no save with the song, nothing for an offline render — like
    /// `program_volume`. Targets are restricted to what means the same thing in every
    /// project (`model::is_global_target`): the master insert and the selected channel.
    global_cc_maps: Vec<MidiMap>,
    /// The Channel Rack channel the UI selects: what the global maps' `SelChan*` targets
    /// address right now. UI state, not project state.
    selected_channel: Option<Id>,
    transport: TransportDto,
    /// Effect ids the audio thread currently holds a processor for, with their kind: a kind
    /// change under the same id is a different effect, and its processor must be rebuilt.
    live_fx: HashMap<Id, FxKind>,
    sent_params: HashMap<Id, (Option<ParamBlock>, f32)>,
    /// Warp maps the audio thread has, by effect id (a change is sent as `Cmd::FxData`).
    sent_maps: HashMap<Id, crate::model::WarpMaps>,
    /// Audio clip id → the audio (read rate, source) the live timeline last sent plays, to
    /// crossfade a clip whose audio is replaced (see `graph::mark_swaps`).
    sent_clip_audio: HashMap<Id, graph::SentClipAudio>,
    fx_errors: HashMap<Id, String>,
    /// Latency each live hosted plugin reported, by effect id (plugin delay compensation).
    plugin_lat: HashMap<Id, usize>,
    /// Bumped whenever hosted-plugin instances may have been replaced (a mixer rebuild, a
    /// retry, a stream rebuild): a latency report collected before it is stale.
    plugin_gen: u64,
    /// Why a source's audio did not load when the project was opened (by source id).
    source_errors: HashMap<Id, String>,
    wires: Option<Wires>,
    /// Invalidates an in-flight preset render when a newer preview or transport command arrives.
    preview_generation: u64,
    pending_chord_token: Option<u64>,
    chord_preview_token: Option<u64>,
    stopped_chord_tokens: std::collections::VecDeque<u64>,
    take: Option<RecBuf>,
    /// The pattern the loop preview plays and the part of it that loops (PAT mode).
    pat_loop: Option<(Id, Option<(f64, f64)>)>,
    /// The loop generation to hand the next pattern loop (see `Shared::pat_gen`).
    pat_gen: u64,
    /// The track a recording added because no track had room (removed again if nothing
    /// lands on it, and left out of the undo snapshots taken while it was empty).
    rec_added: Option<Id>,
    /// A mixer change that would alter the playback latency arrived during a take: the
    /// audio thread keeps the old graph until the take ends (its `skip` stays right).
    graph_deferred: bool,
    watch: Vec<Id>,
    /// Comp id → take played instead of the comp (live only: not saved, not undone).
    audition: HashMap<Id, Id>,
    /// Automations a manual tweak overrode while playing: they stop driving their target
    /// until re-enabled (or the transport stops). Live only: not saved, not undone.
    auto_overrides: HashSet<Id>,
    midi: MidiState,
    /// Synth channels the audio thread holds an instance for, with the patch it was last sent.
    synths: HashMap<Id, crate::poly::Patch>,
    /// Last Resonator params sent to the audio thread.
    resonators: HashMap<Id, crate::resonator::Params>,
    resonator_routes: Vec<crate::resonator::FxRoute>,
    /// The last timeline did not fit in the audio command queue: the next sync sends one again.
    timeline_retry: bool,
    /// Resonator routes or parameters did not fit in the audio command queue: the next sync
    /// sends them again.
    res_retry: bool,
    /// Plugin-instrument channels an instance was made for (or failed to be: the error is in
    /// `fx_errors`), with the plugin it hosts. A failed one is retried when its plugin changes
    /// or the audio device is rebuilt, not on every edit.
    plugs: HashMap<Id, PluginRef>,
    /// Synkopa Instruments instruments the app has loaded, by catalog id.
    keys: HashMap<String, Arc<crate::keys::KeysBank>>,
}

/// Live MIDI input state kept under the core lock (see [`Engine::midi_configure`]).
#[derive(Default)]
struct MidiState {
    /// Channel the keyboard plays; `None` = the first pitched channel.
    target: Option<Id>,
    /// A device is connected: notes play, and an armed recording captures them.
    live: bool,
}

/// The MIDI take being recorded; its own lock, so keyboard events never wait for the core.
#[derive(Default)]
struct MidiTake {
    /// The take being played in: recorder, armed track index, target channel.
    rec: Option<(MidiRecorder, usize, Id)>,
    /// The running take received notes (then its audio take is dropped).
    played: bool,
    /// Set when the take records into the looping pattern (PAT mode) instead of the song.
    pat: Option<PatLoopRec>,
    /// Counts the pattern takes begun: the live notes the telemetry shows name their take.
    serial: u32,
    /// Finished notes of the pattern take the telemetry has already sent.
    sent: usize,
}

/// A MIDI take over the pattern loop: its notes are added to pattern `id` (FL's pattern-mode
/// recording, overdubbing what the pattern holds).
struct PatLoopRec {
    id: Id,
    /// The loop: from beat `la` of the pattern, `span` beats long.
    la: f64,
    span: f64,
    /// No loop range: the pattern plays on past its end and the take extends it (beats are
    /// pattern beats as they are, nothing folds).
    grow: bool,
    /// The loop generation this recorder is for (notes of other loops are not captured).
    gen: u64,
    /// The last pattern beat seen, and the beats of the passes completed before it.
    prev: f64,
    laps: f64,
}

impl PatLoopRec {
    /// Pattern beat `b` counted on from the first pass (a jump back is the loop wrapping);
    /// a stopped loop (`b` < 0) stays where it was.
    fn unwrap(&mut self, b: f64) -> f64 {
        let at = self.peek(b);
        if b >= 0.0 {
            if self.wrapped(b) {
                self.laps += self.span;
                self.prev = b;
            } else {
                self.prev = self.prev.max(b);
            }
        }
        at
    }

    /// [`Self::unwrap`] without moving on: where pattern beat `b` is counted from the first pass.
    fn peek(&self, b: f64) -> f64 {
        if b < 0.0 {
            return self.prev.max(self.la) + self.laps;
        }
        if self.wrapped(b) {
            return b + self.laps + self.span;
        }
        b + self.laps
    }

    /// `b` is on the next pass: the playhead went back more than half the loop. A smaller step
    /// back is a position read a moment before the last one seen (the MIDI thread, the typing
    /// keyboard and the housekeeping tick read it each on their own), not a wrap.
    fn wrapped(&self, b: f64) -> bool {
        !self.grow && b + self.span * 0.5 < self.prev
    }
}

impl MidiTake {
    /// The beat a keyboard event lands on: the song's, or the pattern loop's while recording
    /// into it. During the pattern's count-in (`count` beats left) it is before the take's
    /// start, so the recorder drops it, as the song's count-in does.
    fn beat(&mut self, song: f64, pat: f64, count: f64) -> f64 {
        match self.pat.as_mut() {
            Some(p) if count > 0.0 => p.la - count,
            Some(p) => p.unwrap(pat),
            None => song,
        }
    }
}

/// What a keyboard event needs, readable without the core lock: whether a device is live,
/// the channel and insert the keys play (refreshed whenever the project changes) and the
/// audio thread's MIDI ring (separate from the command ring, so it has its own producer).
struct MidiFast {
    live: AtomicBool,
    chan: std::sync::atomic::AtomicU64,
    ins: std::sync::atomic::AtomicUsize,
    tx: Mutex<Option<rtrb::Producer<Cmd>>>,
}

impl MidiFast {
    fn send(&self, cmd: Cmd) {
        if let Some(tx) = self.tx.lock().as_mut() {
            if tx.push(cmd).is_err() {
                log::warn!("audio MIDI queue full; dropping an event");
            }
        }
    }
}

/// The app's device manager, called with one already-due MIDI out message at a time
/// (see [`crate::midi::MidiOutEv`]).
pub type MidiOutSink = Mutex<Option<Box<dyn FnMut(&crate::midi::MidiOutEv) + Send>>>;

pub struct Engine {
    core: Mutex<Core>,
    shared: Mutex<Arc<Shared>>,
    factory: Arc<dyn PluginFactory>,
    listeners: Mutex<Vec<Listener>>,
    sink: Mutex<Option<FrameSink>>,
    /// Effect chains that are silent past their tails are not processed (on by default).
    skip_silent: std::sync::atomic::AtomicBool,
    /// The program volume's linear gain (f32 bits), carried over to each new stream's `Shared`.
    program_gain: AtomicU32,
    midi_fast: MidiFast,
    midi_take: Mutex<MidiTake>,
    /// MIDI out (issue #477): the consumer side of the audio thread's out ring, replaced
    /// per stream; the drain thread below owns it.
    midi_out_rx: Mutex<Option<rtrb::Consumer<crate::midi::MidiOutEv>>>,
    /// Where drained MIDI out messages go (the app's device manager). Absent: the thread
    /// just drains, without pacing.
    midi_out_sink: MidiOutSink,
    /// Serializes transport changes while the callback drains a stopped take.
    transport_control: Mutex<()>,
    /// Threads an offline render may use for the insert chains.
    render_workers: std::sync::atomic::AtomicUsize,
    chord_auditions: Mutex<chord_audition::AuditionCache>,
    /// The cancel flag of the newest chord audition request (`begin_chord_audition`).
    audition_cancel: Mutex<Arc<AtomicBool>>,
    /// The mix assistant listens while playing (`crate::masking`; on by default).
    assist: AtomicBool,
    /// The stream's mix assistant taps and detector (`None` without a stream).
    mask: Mutex<Option<MaskWires>>,
    /// What the mix assistant reports now.
    collisions: Mutex<Vec<crate::masking::Collision>>,
}

const UNDO_LIMIT: usize = 200;
/// Counter for half-written trim/flatten side files (`.tmp-<pid>-<n>.wav`): the final name is
/// only chosen under the commit lock, so two runs of the same operation cannot share a file.
static SIDE_FILE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Longest take kept in RAM (decoding an import stops at the same 30 minutes): recording
/// buffers in memory, so an hour would hold ~1.4 GB. When a take reaches it, the take ends
/// (as when the song reaches its end) and what was captured lands as the clip.
const TAKE_MAX_SECONDS: usize = 30 * 60;
/// Audio a loop pass keeps on each side of its loop range (see `finalize_take`).
const TAKE_HANDLE_SECONDS: f64 = 1.0;

impl Engine {
    pub fn new(mut project: Project, factory: Arc<dyn PluginFactory>) -> Arc<Self> {
        project.migrate();
        let mut sources = SourceStore::default();
        load_library_sources(&project, &mut sources);
        let e = Arc::new(Self {
            core: Mutex::new(Core {
                project,
                undo: vec![],
                gesture_label: None,
                redo: vec![],
                revision: 1,
                gesture: None,
                gesture_unreported: false,
                import_base: None,
                sources,
                path: None,
                saved_revision: 1,
                replaced_at: 1,
                cc_anchors: vec![None; 128],
                cc_manual_values: vec![None; 128],
                cc_seen: vec![u64::MAX; 128],
                cc_resets: 0,
                cc_burst: None,
                cc_bound: vec![],
                global_cc_maps: vec![],
                selected_channel: None,
                transport: TransportDto {
                    playing: false,
                    rec: false,
                    monitor: false,
                    metro: false,
                    count_in: true,
                    start_beat: 0.0,
                    rec_audio: true,
                    rec_notes: true,
                    rec_quantize: 0.0,
                    rec_automation: true,
                    rec_auto_latch: false,
                },
                live_fx: HashMap::new(),
                sent_params: HashMap::new(),
                sent_maps: HashMap::new(),
                sent_clip_audio: HashMap::new(),
                fx_errors: HashMap::new(),
                plugin_lat: HashMap::new(),
                plugin_gen: 0,
                source_errors: HashMap::new(),
                wires: None,
                preview_generation: 0,
                pending_chord_token: None,
                chord_preview_token: None,
                stopped_chord_tokens: Default::default(),
                take: None,
                pat_loop: None,
                pat_gen: 0,
                rec_added: None,
                graph_deferred: false,
                watch: vec![],
                audition: HashMap::new(),
                auto_overrides: HashSet::new(),
                midi: MidiState::default(),
                synths: HashMap::new(),
                resonators: HashMap::new(),
                resonator_routes: Vec::new(),
                timeline_retry: false,
                res_retry: false,
                plugs: HashMap::new(),
                keys: HashMap::new(),
            }),
            shared: Mutex::new(Arc::new(Shared::new())),
            factory,
            listeners: Mutex::new(vec![]),
            sink: Mutex::new(None),
            skip_silent: std::sync::atomic::AtomicBool::new(true),
            program_gain: AtomicU32::new(1f32.to_bits()),
            assist: AtomicBool::new(true),
            mask: Mutex::new(None),
            collisions: Mutex::new(vec![]),
            midi_fast: MidiFast {
                live: AtomicBool::new(false),
                chan: std::sync::atomic::AtomicU64::new(u64::MAX),
                ins: std::sync::atomic::AtomicUsize::new(usize::MAX),
                tx: Mutex::new(None),
            },
            midi_take: Mutex::new(MidiTake::default()),
            midi_out_rx: Mutex::new(None),
            midi_out_sink: Mutex::new(None),
            transport_control: Mutex::new(()),
            chord_auditions: Mutex::default(),
            audition_cancel: Mutex::default(),
            render_workers: std::sync::atomic::AtomicUsize::new(
                std::thread::available_parallelism().map(|n| n.get().saturating_sub(2).clamp(1, 8)).unwrap_or(1),
            ),
        });
        let weak = Arc::downgrade(&e);
        thread::Builder::new()
            .name("wave-housekeeping".into())
            .spawn(move || {
                // fixed 60 Hz cadence (sleeping a fixed time *after* the work made frames uneven)
                let period = Duration::from_micros(16_667);
                let mut next = std::time::Instant::now();
                let mut tick = 0u32;
                while let Some(e) = weak.upgrade() {
                    e.housekeeping(tick);
                    drop(e);
                    tick = tick.wrapping_add(1);
                    next += period;
                    let now = std::time::Instant::now();
                    if next > now {
                        thread::sleep(next - now);
                    } else {
                        next = now;
                    }
                }
            })
            .expect("spawn housekeeping thread");
        let weak_out = Arc::downgrade(&e);
        thread::Builder::new()
            .name("wave-midi-out".into())
            .spawn(move || {
                // The one place MIDI out bytes leave the engine (issue #477, Nota's shape):
                // the audio thread only pushes into the ring; this thread takes a bounded
                // batch (at most the ring's capacity), orders it by `due` — the producer
                // pushes per pass, so a note scheduled at frame 960 can sit ahead of the
                // transport start at frame 0 — and paces each event to its due (sample-exact
                // against the callback's wall clock) before the app's device manager sends
                // it. Equal dues keep arrival order, except transport messages, which lead.
                // With no sink it just drains.
                loop {
                    // the batch pops and sends under the sink lock: `create_rt`'s stop flush
                    // takes the same lock around its own flush + receiver swap, so an old
                    // stream's note-ons can never follow that flush to the gear (they either
                    // went out before it — and the flush releases them — or their receiver
                    // is already the new one)
                    let Some(e) = weak_out.upgrade() else { return };
                    let mut sink = e.midi_out_sink.lock();
                    let mut batch: Vec<crate::midi::MidiOutEv> = Vec::new();
                    {
                        let rx = &mut *e.midi_out_rx.lock();
                        while let Some(ev) = rx.as_mut().and_then(|c| c.pop().ok()) {
                            batch.push(ev);
                        }
                    }
                    if batch.is_empty() {
                        drop(sink);
                        drop(e);
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    batch.sort_by(|a, b| {
                        a.due.cmp(&b.due).then_with(|| {
                            let ta = a.chan == crate::midi::MIDI_OUT_ALL;
                            let tb = b.chan == crate::midi::MIDI_OUT_ALL;
                            tb.cmp(&ta)
                        })
                    });
                    if let Some(sink) = sink.as_mut() {
                        for ev in &batch {
                            let now = std::time::Instant::now();
                            if ev.due > now {
                                thread::sleep(ev.due - now);
                            }
                            sink(ev);
                        }
                    }
                    drop(sink);
                    drop(e);
                }
            })
            .expect("spawn midi-out thread");
        e
    }

    /// Registers where MIDI out messages go (the app's device manager; see
    /// [`crate::midi::MidiOutEv`]). Replaces any previous sink.
    pub fn set_midi_out_sink(&self, sink: Box<dyn FnMut(&crate::midi::MidiOutEv) + Send>) {
        *self.midi_out_sink.lock() = Some(sink);
    }

    /// Turns silence skipping of effect chains on/off for Rts created from now on and for
    /// offline renders. The output is the same (below -120 dB); off is for A/B tests.
    pub fn set_silence_skip(&self, on: bool) {
        self.skip_silent.store(on, Relaxed);
    }

    /// Threads the synth instances and insert chains may use, in offline renders and in the
    /// streams (`create_rt`) made from now on (1 = single-threaded). The default leaves two
    /// cores to the rest of the machine, at most 8. The output is identical whatever the count.
    pub fn set_render_workers(&self, n: usize) {
        self.render_workers.store(n.max(1), Relaxed);
    }

    // ------------------------------------------------------------ device attach

    /// Builds the audio-thread half for a device running at `sample_rate` with
    /// blocks of at most `max_block`. Any previous `Rt` becomes inert: drop it
    /// (off the audio thread) once its stream has stopped.
    pub fn create_rt(&self, sample_rate: f32, max_block: usize) -> Rt {
        let max_block = max_block.clamp(16, 8192);
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::<Cmd>::new(4096);
        let (midi_tx, midi_rx) = rtrb::RingBuffer::<Cmd>::new(1024);
        // MIDI out: 24-PPQ clock (≤ 96/s at the BPM cap) plus notes, so a quarter of this
        // is generous headroom for one callback period
        let (mout_tx, mout_rx) = rtrb::RingBuffer::<crate::midi::MidiOutEv>::new(1024);
        let (gb_tx, gb_rx) = rtrb::RingBuffer::<Garbage>::new(4096);
        let (rec_tx, rec_rx) = rtrb::RingBuffer::<f32>::new(sample_rate as usize * 2 * 20);
        let mut inputs = vec![];
        let mut outputs = vec![];
        let mut ain = vec![];
        let mut aout = vec![];
        for _ in 0..WATCH_SLOTS {
            let (a, b) = rtrb::RingBuffer::<f32>::new(TAP_CAPACITY);
            inputs.push(a);
            ain.push(b);
            let (a, b) = rtrb::RingBuffer::<f32>::new(TAP_CAPACITY);
            outputs.push(a);
            aout.push(b);
        }
        let shared = Arc::new(Shared::new());
        shared.assist.store(self.assist.load(Relaxed), Relaxed);
        shared.set_program_gain(f32::from_bits(self.program_gain.load(Relaxed)));
        let (mut mask_tx, mut mask_rx) = (vec![], vec![]);
        for _ in 0..MAX_INSERTS {
            let (a, b) = rtrb::RingBuffer::<f32>::new(crate::masking::MASK_TAP_CAPACITY);
            mask_tx.push(a);
            mask_rx.push(b);
        }
        {
            // a punched-in take learns its start beat from the stream that is going away
            let mut c = self.core.lock();
            let old = self.shared.lock().clone();
            if let Some(t) = c.take.as_mut() {
                t.resolve(&old);
            }
        }
        // ...and a MIDI take (keyboard or computer keyboard) ends at its playhead
        self.finish_midi_take();
        {
            let mut current = self.shared.lock();
            shared.set_metronome_sound(current.metronome_sound());
            *current = shared.clone();
        }
        let mut rt = Rt::new(sample_rate, max_block, cmd_rx, gb_tx, shared.clone(), Taps { input: inputs, output: outputs }, rec_tx);
        rt.set_skip_silent(self.skip_silent.load(Relaxed));
        // synth instances and insert chains spread over several cores while playing too
        rt.set_workers(self.render_workers.load(Relaxed));
        rt.set_midi_ring(midi_rx);
        rt.set_midi_out_ring(mout_tx);
        rt.set_mask_taps(mask_tx);
        *self.midi_fast.tx.lock() = Some(midi_tx);
        // a stream swap (a device change mid-play) drops the old runtime with its parked
        // note-offs: flush the gear here — under the same sink lock the drain thread sends
        // from, with the receiver swapped before the lock lets go, so an old stream's
        // note-ons can never follow this flush to the gear
        {
            let mut sink = self.midi_out_sink.lock();
            if let Some(sink) = sink.as_mut() {
                let now = std::time::Instant::now();
                let ev = |bytes| crate::midi::MidiOutEv { due: now, chan: crate::midi::MIDI_OUT_ALL, bytes, len: 3 };
                sink(&ev([0xFC, 0, 0]));
                for n in 0u8..16 {
                    sink(&ev(crate::midi::MidiOutEv::all_notes_off(n)));
                    sink(&ev([0xB0 | n, 64, 0]));
                }
            }
            *self.midi_out_rx.lock() = Some(mout_rx);
        }
        *self.mask.lock() = Some(MaskWires { taps: mask_rx, detector: crate::masking::Detector::new(sample_rate), rev: u64::MAX });
        self.collisions.lock().clear();
        let mut c = self.core.lock();
        // everything is rebuilt for the new rate: hosted plugins keep their state through the project
        self.snapshot_plugin_states(&mut c.project);
        for id in c.live_fx.drain().map(|(id, _)| id).collect::<Vec<_>>() {
            self.factory.release(id);
        }
        c.plugin_lat.clear();
        c.sent_params.clear();
        c.sent_maps.clear();
        c.sent_clip_audio.clear();
        c.synths.clear();
        c.resonators.clear();
        c.resonator_routes.clear();
        self.forget_plugs(&mut c);
        // the old stream is gone: keep what it captured instead of orphaning the take
        if let Err(e) = self.finalize_take(&mut c) {
            log::error!("{e}");
        }
        // a new stream: nothing has landed on its `Shared`, and it has seen no reset
        c.cc_seen.fill(u64::MAX);
        c.cc_resets = 0;
        // A preview on the outgoing stream cannot survive the device swap.
        if c.wires.is_some() {
            c.preview_generation += 1;
            c.pending_chord_token = None;
            c.chord_preview_token = None;
            shared.set_chord_preview(c.preview_generation as u32, -1.0);
        }
        c.wires = Some(Wires {
            cmds: cmd_tx,
            garbage: gb_rx,
            record: rec_rx,
            analyzer: Analyzer::new(ain, aout, sample_rate),
            sr: sample_rate,
            max_block,
        });
        c.auto_overrides.clear(); // before the rebuild: the new stream starts clean
        self.sync(&mut c, Dirty { timeline: true, mixer: true, params: true });
        // the new stream's bindings start inert (above): the anchors the UI armed are handed
        // over here, so a rebuilt stream picks up where the old one did — each only to the
        // binding it was armed for; one whose CC was re-learned meanwhile is dropped
        for cc in 0..c.cc_anchors.len() {
            if let Some(a) = c.cc_anchors[cc].clone() {
                if a.still_bound(&c, cc as u8) {
                    send(&mut c, Cmd::CcArm { cc: cc as u8, anchor: a.value });
                } else {
                    c.cc_anchors[cc] = None;
                }
            }
        }
        let flags = Cmd::Flags { metro: c.transport.metro, monitor: c.transport.monitor };
        let watch = watch_cmd(&c.watch);
        send(&mut c, flags);
        send(&mut c, watch);
        c.transport.playing = false;
        c.pat_loop = None; // the new stream plays nothing
        self.settle_rec_track(&mut c);
        self.changed(c);
        rt
    }

    /// FL Studio's main volume: how loud the app plays, independent of the project's Master
    /// fader. `vol` is a fader position (0..1, [`crate::model::VOL_UNITY`] = 0 dB) on the
    /// mixer's curve. It scales the device output — song, pattern and sample previews, the
    /// metronome — and survives device changes; exports and bounces are not affected.
    pub fn set_program_volume(&self, vol: f32) {
        use crate::model::{fader_gain, VOL_UNITY};
        let g = fader_gain(if vol.is_finite() { vol.clamp(0.0, 1.0) } else { VOL_UNITY }) / fader_gain(VOL_UNITY);
        self.program_gain.store(g.to_bits(), Relaxed);
        self.shared().set_program_gain(g);
    }

    pub fn set_metronome_sound(&self, sound: MetronomeSound) {
        self.shared.lock().set_metronome_sound(sound);
    }

    /// The app-level global CC bindings (a copy: the caller may persist them to
    /// `global-midi-maps.json`).
    pub fn global_cc_maps(&self) -> Vec<MidiMap> {
        self.core.lock().global_cc_maps.clone()
    }

    /// Replaces the app-level global CC bindings (the mappings manager's Global list).
    /// Normalizes like [`crate::model::normalize_cc_maps`] and refuses the whole batch
    /// when a target is not one a global link may address ([`crate::model::is_global_target`])
    /// — like the ops, an error leaves the engine exactly as it was. Nothing is persisted
    /// here: the caller (the app layer) owns the file. Returns the normalized list.
    pub fn set_global_cc_maps(&self, maps: Vec<MidiMap>) -> Result<Vec<MidiMap>, String> {
        if let Some(m) = maps.iter().find(|m| !crate::model::is_global_target(&m.target)) {
            return Err(format!(
                "cc {}: this target cannot be a global link — only the master insert and the selected channel survive a project switch",
                m.cc
            ));
        }
        let maps = crate::model::normalize_cc_maps(maps);
        let mut c = self.core.lock();
        // a controller value that landed just before the swap belongs to the OUTGOING
        // binding: commit it first, or unlinking drops the write the controller already made
        // (the landed word names the map id, and that map is gone after the swap)
        let _ = self.commit_cc(&mut c);
        c.global_cc_maps = maps.clone();
        self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
        self.changed(c);
        Ok(maps)
    }

    /// The Channel Rack channel the UI selects: what the global maps' selected-channel
    /// targets address. A change re-resolves those bindings (timeline rebuild) and re-syncs
    /// the manual values, so the pickup follows the newly selected channel.
    pub fn set_selected_channel(&self, id: Option<Id>) {
        let mut c = self.core.lock();
        if c.selected_channel == id {
            return;
        }
        // a landed value waiting in the publish ring was captured under the OLD selection
        // (the word carries the value, not the target): commit it against that channel
        // before the swap, or the write lands on the newly selected one
        let _ = self.commit_cc(&mut c);
        c.selected_channel = id;
        self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
        self.changed(c);
    }

    pub fn shared(&self) -> Arc<Shared> {
        self.shared.lock().clone()
    }

    // ------------------------------------------------------------ state & listeners

    pub fn on_change(&self, f: impl Fn(&StateDto) + Send + Sync + 'static) {
        self.listeners.lock().push(Box::new(f));
    }

    pub fn set_frame_sink(&self, f: Option<FrameSink>) {
        // a new subscriber (a reloaded UI) has none of the running pattern take's notes:
        // its next frame sends them all again from the take's start
        self.midi_take.lock().sent = 0;
        *self.sink.lock() = f;
    }

    fn dto(&self, c: &Core) -> StateDto {
        let (stretching, stretch_errors) = c.sources.stretch_status(&c.project.clips);
        StateDto {
            project: c.project.clone(),
            revision: c.revision,
            can_undo: !c.undo.is_empty(),
            can_redo: !c.redo.is_empty(),
            undo_label: c.undo.last().and_then(|s| s.label.clone()),
            redo_label: c.redo.last().and_then(|s| s.label.clone()),
            transport: c.transport.clone(),
            path: c.path.as_ref().map(|p| p.display().to_string()),
            dirty: c.revision != c.saved_revision,
            replaced_at: c.replaced_at,
            fx_errors: c.fx_errors.clone(),
            audition: live_audition(c),
            stretching,
            stretch_errors,
            missing: missing_sources(c),
            overridden_autos: {
                let mut v: Vec<Id> = c.auto_overrides.iter().copied().collect();
                v.sort_unstable();
                v
            },
        }
    }

    pub fn state(&self) -> StateDto {
        let c = self.core.lock();
        self.dto(&c)
    }

    pub fn project(&self) -> Project {
        self.core.lock().project.clone()
    }

    /// The project with every VST3 slot's state read from its running plugin, as a save writes it.
    pub fn project_with_plugin_states(&self) -> Project {
        let mut project = self.project();
        self.snapshot_plugin_states(&mut project);
        project
    }

    pub fn revision(&self) -> u64 {
        self.core.lock().revision
    }

    fn notify(&self, dto: StateDto) {
        for l in self.listeners.lock().iter() {
            l(&dto);
        }
    }

    fn changed(&self, c: parking_lot::MutexGuard<'_, Core>) {
        let dto = self.dto(&c);
        drop(c);
        self.notify(dto);
    }

    // ------------------------------------------------------------ edits

    /// Applies a batch. `transient` edits (inside a gesture) do not create undo steps.
    /// With `if_revision`, fails if the project changed since that revision.
    pub fn apply(&self, ops: &[Op], transient: bool, if_revision: Option<u64>) -> Result<u64, EngineError> {
        self.apply_labeled(ops, transient, if_revision, None)
    }

    /// [`Engine::apply`] where the edit is named: the name lands on the undo step and the
    /// Edit menu shows it ("Move clips", a script's `--label`).
    pub fn apply_labeled(&self, ops: &[Op], transient: bool, if_revision: Option<u64>, label: Option<&str>) -> Result<u64, EngineError> {
        let added: Vec<(Id, &PluginRef, bool)> = ops
            .iter()
            .filter_map(|op| match op {
                Op::PutFx { fx, .. } => fx.plugin.as_ref().map(|p| (fx.id, p, false)),
                Op::PutChannel { channel, .. } => channel.plugin().map(|p| (channel.id, p, true)),
                _ => None,
            })
            .collect();
        if !added.is_empty() {
            self.factory.vet(&added);
        }
        self.apply_locked(self.core.lock(), ops, transient, if_revision, label.map(str::to_owned))
    }

    /// [`PluginFactory::vet`] for every hosted plugin of `p` (outside the lock).
    fn vet_project(&self, p: &Project) {
        let fx = p.inserts.iter().flat_map(|m| m.fx.iter()).filter_map(|f| f.plugin.as_ref().map(|p| (f.id, p, false)));
        let inst = p.channels.iter().filter_map(|c| c.plugin().map(|p| (c.id, p, true)));
        let all: Vec<(Id, &PluginRef, bool)> = fx.chain(inst).collect();
        if !all.is_empty() {
            self.factory.vet(&all);
        }
    }

    fn apply_locked(
        &self,
        mut c: parking_lot::MutexGuard<'_, Core>,
        ops: &[Op],
        transient: bool,
        if_revision: Option<u64>,
        label: Option<String>,
    ) -> Result<u64, EngineError> {
        if let Some(r) = if_revision {
            if r != c.revision {
                return Err(EngineError::Msg(format!("{ERR_REVISION_CONFLICT} project is at revision {}, not {r}", c.revision)));
            }
        }
        // what a controller landed so far is its own undo step, before this edit's: and a
        // binding this batch removes leaves its target at the value it last wrote
        let flushed = self.commit_cc(&mut c) | midi_cc::close_cc_burst(&mut c);
        let in_gesture = transient && c.gesture.is_some();
        // Inside a gesture the undo base is the snapshot begin_gesture took, so a frame does
        // not push undo and skips the whole-project copy: a no-op frame is detected against
        // that snapshot (an equality walk, no copy) and a batch of lane-height edits
        // snapshots just the (small) track list, to carry heights into the history below.
        let track_before =
            if !ops.is_empty() && ops.iter().all(|op| matches!(op, Op::PutTrack { .. })) { Some(c.project.tracks.clone()) } else { None };
        let before = if in_gesture { None } else { Some(c.project.clone()) };
        // plugin automation targets are validated here, not in `ops::apply_all`:
        // whether a parameter id exists is knowledge the plugin factory holds
        for op in ops {
            if let Op::PutAutomation { automation } = op {
                // an edit of a lane already aiming there (points, name, colour) is not checked
                // again: its plugin may be missing on this computer or have failed to load
                if c.project.automations.iter().any(|a| a.id == automation.id && a.target == automation.target) {
                    continue;
                }
                if let AutoTarget::Plugin { fx_id, param_id } = &automation.target {
                    let in_project = c.project.find_fx(*fx_id).is_some_and(|(_, f)| f.kind == FxKind::Plugin);
                    if !in_project || !self.factory.has_plugin_param(*fx_id, *param_id) {
                        return Err(EngineError::Msg(format!(
                            "{ERR_INVALID_TARGET} effect {fx_id} has no plugin parameter {param_id} to automate"
                        )));
                    }
                }
                if let AutoTarget::PluginInst { chan_id, param_id } = &automation.target {
                    let in_project = c.project.channel(*chan_id).is_some_and(|ch| ch.plugin().is_some());
                    if !in_project || !self.factory.has_plugin_param(*chan_id, *param_id) {
                        return Err(EngineError::Msg(format!(
                            "{ERR_INVALID_TARGET} channel {chan_id} has no plugin parameter {param_id} to automate"
                        )));
                    }
                }
            }
        }
        let d = ops::apply_all(&mut c.project, ops)?;
        let unchanged = match (&before, c.gesture.as_ref()) {
            (Some(b), _) => c.project == *b,
            // a frame that returns the drag to where it started (fader A → B → A) matches the
            // gesture snapshot again — but the live graph was left at B, so it still has to sync
            (None, Some(g)) => c.project == *g && !c.gesture_unreported,
            (None, None) => false,
        };
        if unchanged {
            let rev = c.revision;
            if flushed {
                self.changed(c);
            }
            return Ok(rev);
        }
        // Lane heights are how the Playlist is viewed, not what the song is: zooming the tracks
        // is not an undo step (Ctrl+Z after it must take back the last edit, not the zoom). The
        // height is saved with the song, so it is carried into the history instead: undoing an
        // older edit keeps the lanes as they are now.
        let height_only = track_before.as_deref().filter(|tb| only_track_heights(ops, tb, &c.project.tracks));
        if ops.iter().any(|op| matches!(op, Op::RemoveSource { .. })) {
            gc_sources(&mut c);
        }
        if let Some(tb) = height_only {
            // only the lanes whose height changed, and only into the same track: a track's id stays
            // with its slot when lanes swap (Move up / down), so the history is walked step by step
            // from now, and the carry stops at the first step where the lane at that id became
            // another track (see `same_lane`: a rename keeps it the same track)
            let changed: Vec<Track> =
                c.project.tracks.iter().zip(tb).filter(|(t, b)| t.id == b.id && t.h != b.h).map(|(t, _)| t.clone()).collect();
            let core = &mut *c;
            for now in &changed {
                // undo: the newest snapshot is last; redo: the next state is last
                for stack in [&mut core.undo, &mut core.redo] {
                    carry_height(now, stack.iter_mut().rev().map(|s| &mut s.project));
                }
                carry_height(now, core.gesture.iter_mut());
            }
        } else if let Some(before) = before {
            push_undo(&mut c, before, label);
        }
        c.revision += 1;
        self.sync(&mut c, d);
        let rev = c.revision;
        // inside a gesture (a drag sends one batch per frame) listeners are not sent the whole
        // project each time: the UI holds those states back anyway, and `end_gesture` reports
        // the result. On a big song that was ~1 MB serialised, sent and parsed per frame.
        if in_gesture {
            c.gesture_unreported = true;
        } else {
            self.changed(c);
        }
        Ok(rev)
    }

    pub fn begin_gesture(&self, label: Option<String>) {
        let mut c = self.core.lock();
        if c.gesture.is_none() {
            c.gesture = Some(c.project.clone());
            c.gesture_label = label;
        }
    }

    pub fn end_gesture(&self) {
        let mut c = self.core.lock();
        let unreported = std::mem::take(&mut c.gesture_unreported);
        let label = c.gesture_label.take();
        if let Some(g) = c.gesture.take() {
            if g != c.project {
                // the gesture's start predates any file imported during it: that start is the
                // state Ctrl+Z returns to, not the import's base (taken mid-gesture)
                c.import_base = None;
                push_undo(&mut c, g, label);
                // renders skipped during the drag (pitch edits) happen now
                self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
                self.changed(c);
            } else if unreported {
                // dragged and back: nothing to undo, but listeners have not seen the revisions
                self.changed(c);
            }
        }
    }

    /// The shared body of [`Self::undo`] and [`Self::redo`]: drop any live gesture, pop one
    /// step off `dir`'s stack, push the displaced project onto the other, and reconcile the
    /// sources. `None` when the stack was empty (no revision bump, no state event).
    fn time_travel(&self, dir: Travel) -> Option<Vec<(Id, String)>> {
        let mut c = self.core.lock();
        // a controller burst still settling is the newest step: Ctrl+Z takes it back
        self.commit_cc(&mut c);
        midi_cc::close_cc_burst(&mut c);
        c.gesture = None;
        c.gesture_label = None;
        c.gesture_unreported = false;
        let Core { undo, redo, project, sources, .. } = &mut *c;
        let (pop, push) = match dir {
            Travel::Back => (undo, redo),
            Travel::Forward => (redo, undo),
        };
        let step = pop.pop()?;
        let cur = std::mem::replace(&mut *project, step.project);
        push.push(UndoStep { project: cur, label: step.label });
        let need = sources.reconcile(&project.sources);
        gc_sources(&mut c);
        c.revision += 1;
        Some(need)
    }

    /// The tail of [`Self::undo`]/[`Self::redo`]: a relink whose parked audio aged out is
    /// decoded again, without the lock (a long file must not stall the engine); then the whole
    /// UI is synced — the timeline, the mixer and the params all moved.
    fn settle_travel(&self, need: Vec<(Id, String)>) {
        let loaded = self.decode_again(need);
        let mut c = self.core.lock();
        self.adopt_redecoded(&mut c, loaded);
        self.sync(&mut c, Dirty { timeline: true, mixer: true, params: true });
        self.changed(c);
    }

    pub fn undo(&self) -> bool {
        let Some(need) = self.time_travel(Travel::Back) else { return false };
        self.settle_travel(need);
        true
    }
    /// Replaces the whole project with `project` as one undo step, without stopping the
    /// transport (`synkopa watch`: a script's result, made on a copy, applied in one go). Audio
    /// already loaded for a source of the same id and file is kept; a new source's file is
    /// decoded first, outside the lock (a file that does not decode makes the source missing,
    /// as on open). Hosted plugins of the same class keep their running instance and sound;
    /// effects keep their DSP state by id, as after an undo. `Ok(revision)`; a project equal to
    /// the current one changes nothing. Refused while recording, or when `if_revision` is not
    /// the current revision.
    pub fn set_project(&self, project: Project, if_revision: Option<u64>, label: Option<&str>) -> Result<u64, EngineError> {
        let mut project = project;
        project.migrate();
        if project.inserts.first().map(|m| m.id) != Some(0) {
            return Err(EngineError::Msg("the project has no master insert".into()));
        }
        self.vet_project(&project);
        let have =
            |c: &Core, s: &Source| c.sources.get(s.id).is_some() && c.project.sources.iter().any(|o| o.id == s.id && o.path == s.path);
        let todo: Vec<(Id, String)> = {
            let c = self.core.lock();
            project.sources.iter().filter(|s| !have(&c, s)).map(|s| (s.id, s.path.clone())).collect()
        };
        let loaded: Vec<(Id, String, Result<Audio, String>)> =
            todo.into_iter().map(|(id, path)| (id, path.clone(), Audio::load_path(&path, Path::new(".")))).collect();
        let mut c = self.core.lock();
        if let Some(r) = if_revision {
            if r != c.revision {
                return Err(EngineError::Msg(format!("{ERR_REVISION_CONFLICT} project is at revision {}, not {r}", c.revision)));
            }
        }
        if c.take.is_some() || self.midi_take.lock().rec.is_some() {
            return Err(EngineError::Msg("recording: stop it first".into()));
        }
        if c.project == project {
            return Ok(c.revision);
        }
        for (id, path, r) in loaded {
            // the project may have changed while the files decoded: only what is still wanted
            if !project.sources.iter().any(|s| s.id == id && s.path == path) {
                continue;
            }
            match r {
                Ok(a) => {
                    c.sources.insert(id, Arc::new(a));
                    c.source_errors.remove(&id);
                }
                Err(e) => {
                    c.sources.drop_audio(id);
                    c.source_errors.insert(id, e);
                }
            }
        }
        self.commit_cc(&mut c);
        midi_cc::close_cc_burst(&mut c);
        c.gesture = None;
        c.gesture_unreported = false;
        let before = std::mem::replace(&mut c.project, project);
        push_undo(&mut c, before, label.map(str::to_owned));
        gc_sources(&mut c);
        c.revision += 1;
        self.sync(&mut c, Dirty { timeline: true, mixer: true, params: true });
        let rev = c.revision;
        self.changed(c);
        Ok(rev)
    }

    pub fn redo(&self) -> bool {
        let Some(need) = self.time_travel(Travel::Forward) else { return false };
        self.settle_travel(need);
        true
    }

    /// Decodes the (id, path) pairs [`SourceStore::reconcile`] could not restore from its
    /// parking (the parked copy aged out of the budget) — without the engine lock. The
    /// project may move on while a file decodes: [`Self::adopt_redecoded`] keeps only what
    /// the project still wants.
    fn decode_again(&self, need: Vec<(u64, String)>) -> Vec<(u64, String, Result<Audio, String>)> {
        need.into_iter()
            .map(|(id, path)| {
                let r = Audio::load_path(&path, Path::new("."));
                (id, path, r)
            })
            .collect()
    }

    /// Adopts what [`Self::decode_again`] brought back: the source plays the file again, or
    /// (a file that no longer decodes) stays missing with the error surfaced.
    fn adopt_redecoded(&self, c: &mut Core, loaded: Vec<(u64, String, Result<Audio, String>)>) {
        for (id, path, r) in loaded {
            if !c.project.sources.iter().any(|s| s.id == id && s.path == path) {
                continue;
            }
            match c.sources.adopt(id, r) {
                Ok(()) => {
                    c.source_errors.remove(&id);
                }
                Err(e) => {
                    c.source_errors.insert(id, e);
                }
            }
        }
    }

    // ------------------------------------------------------------ transport

    pub fn play(&self, from: f64) {
        let control = self.transport_control.lock();
        let mut c = self.core.lock();
        // starting the song stops the pattern loop: notes recorded over it join their pattern
        let recorded = self.finish_pat_take(&mut c);
        if c.take.is_some() || self.midi_take.lock().rec.is_some() {
            drop(control);
            if recorded {
                self.changed(c);
            }
            return;
        }
        let from = from.max(0.0);
        let p = &c.project;
        let rec = c.transport.rec;
        let (ls, le) = p.loop_range.map(|l| (l.a, l.b)).unwrap_or((0.0, p.song_end()));
        // with a loop set, recording cycles over it: one take per pass
        let lap = p.loop_range.filter(|l| rec && l.b > l.a).map(|l| (l.a, l.b));
        let from = match lap {
            Some((a, b)) if from < a || from >= b => a,
            Some(_) => from,
            None if !rec && (from >= le || from < ls && p.loop_range.is_some()) => ls,
            None => from,
        };
        c.pat_loop = None; // the song and the pattern loop are exclusive
        let rec_track = rec.then(|| self.rec_target(&mut c, from, lap.map_or(f64::INFINITY, |l| l.1)));
        // one bar of count-in — the signature at the record start (3/4 counts three, 7/8 counts its 3.5)
        let count_in = if rec_track.is_some() && c.transport.count_in { c.project.sig_map().bar_beats_at(from) } else { 0.0 };
        if let Some(track) = rec_track {
            if c.transport.rec_audio {
                c.take = self.new_take(&c, track, from, lap);
                self.send_monitor(&mut c);
            }
            self.begin_midi_take(&mut c, track, from);
        }
        c.transport.start_beat = from;
        c.transport.playing = true;
        send(&mut c, Cmd::Play { from, count_in, rec: rec_track.is_some(), rec_loop: lap.is_some() });
        drop(control);
        self.changed(c);
    }

    pub fn stop(&self) -> Result<TransportDto, EngineError> {
        let control = self.transport_control.lock();
        let mut c = self.core.lock();
        let drain = self.end_take(&mut c, true);
        if drain.is_none() {
            send(&mut c, Cmd::Stop);
        }
        c.transport.playing = false;
        drop(c);
        if let Some((shared, timeout)) = drain {
            wait_for_take_input(&shared, timeout);
        }
        // the transport stops either way; a take that could not be written is the error the
        // caller came here to hear about (the UI shows it where it shows every action error)
        let written = self.finish_take();
        self.finish_midi_take();
        let mut c = self.core.lock();
        self.settle_rec_track(&mut c);
        if !c.auto_overrides.is_empty() {
            // a stopped transport re-arms every automation: rebuild now, so the next
            // play starts from a timeline that drives every envelope again
            c.auto_overrides.clear();
            self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
        }
        let t = c.transport.clone();
        drop(control);
        self.changed(c);
        written.map(|_| t)
    }

    /// The recording filter: what a recording captures (the input's audio, keyboard notes,
    /// control tweaks into automation envelopes). One capturer stays on (audio, notes or
    /// automation); a recording running keeps what it started with. The latch is always free.
    pub fn set_rec_filter(
        &self,
        audio: Option<bool>,
        notes: Option<bool>,
        automation: Option<bool>,
        auto_latch: Option<bool>,
    ) -> TransportDto {
        let mut c = self.core.lock();
        let (a, n) = (audio.unwrap_or(c.transport.rec_audio), notes.unwrap_or(c.transport.rec_notes));
        let au = automation.unwrap_or(c.transport.rec_automation);
        if a || n || au {
            c.transport.rec_audio = a;
            c.transport.rec_notes = n;
            c.transport.rec_automation = au;
        }
        if let Some(v) = auto_latch {
            c.transport.rec_auto_latch = v;
        }
        let t = c.transport.clone();
        self.changed(c);
        t
    }

    /// Whether automation `id` drives its target while playing (`on` false re-enables it).
    /// A manual tweak on an automated control overrides it (Ableton): the fader wins until
    /// "Re-enable automation" or the transport stops. Rebuilding the timeline drops the
    /// automation from it, so the static value the tweak wrote stands.
    pub fn automation_override(&self, id: Id, on: bool) -> TransportDto {
        let mut c = self.core.lock();
        // both directions rebuild now: the override must take effect even when the tweak
        // that follows sends no ops (a hosted plugin parameter is written to directly)
        if on {
            if c.auto_overrides.insert(id) {
                self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
            }
        } else if c.auto_overrides.remove(&id) {
            self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
        }
        let t = c.transport.clone();
        self.changed(c);
        t
    }

    /// Input quantize of recorded notes, in beats (0 = off; 1/4 = a step). A take running
    /// uses the value it ends with.
    pub fn set_rec_quantize(&self, grid: f64) -> TransportDto {
        let mut c = self.core.lock();
        if grid.is_finite() && (0.0..=4.0).contains(&grid) {
            c.transport.rec_quantize = grid;
        }
        let t = c.transport.clone();
        self.changed(c);
        t
    }

    pub fn set_start(&self, beat: f64) {
        let mut c = self.core.lock();
        c.transport.start_beat = beat.max(0.0);
        self.changed(c);
    }

    pub fn set_transport(&self, metro: Option<bool>, count_in: Option<bool>, rec: Option<bool>, monitor: Option<bool>) -> TransportDto {
        let control = self.transport_control.lock();
        let mut c = self.core.lock();
        if let Some(v) = metro {
            c.transport.metro = v;
        }
        if let Some(v) = count_in {
            c.transport.count_in = v;
        }
        if let Some(v) = rec {
            c.transport.rec = v;
        }
        if let Some(v) = monitor {
            c.transport.monitor = v;
        }
        let punch_out = !c.transport.rec && (c.take.is_some() || self.midi_take.lock().rec.is_some());
        let drain = if punch_out { self.end_take(&mut c, false) } else { None };
        // arming while the song plays punches in right away (on the armed track, else where
        // there is room from the playhead on)
        let punch_in = c.transport.rec && c.transport.playing && c.take.is_none() && self.midi_take.lock().rec.is_none();
        if punch_in {
            let at = self.shared().beat();
            let lap = c.project.loop_range.filter(|l| l.b > l.a).map(|l| (l.a, l.b));
            let track = self.rec_target(&mut c, at, lap.map_or(f64::INFINITY, |l| l.1));
            let take = if c.transport.rec_audio { self.new_take(&c, track, f64::NAN, lap) } else { None };
            if let Some(t) = take {
                self.shared().set_rec_start(f64::NAN);
                c.take = Some(t);
                self.send_monitor(&mut c);
                send(&mut c, Cmd::PunchIn { rec_loop: lap.is_some() });
            }
            self.begin_midi_take(&mut c, track, at);
        }
        // Record turned on while a pattern loops (PAT mode): the keyboard records into it from
        // here (no count-in: it already plays), and without a loop range the pattern plays on
        // past its end. The loop's generation stays: keys count at once, and a growing take
        // never counts a wrap, so one the audio thread makes before it grows lands where heard.
        if c.transport.rec && !c.transport.playing && c.pat_loop.is_some() && self.midi_take.lock().rec.is_none() {
            let gen = c.pat_gen;
            let grow = self.begin_pat_take(&mut c).unwrap_or(false);
            send(&mut c, Cmd::PatGrow(grow, gen));
        }
        let f = Cmd::Flags { metro: c.transport.metro, monitor: c.transport.monitor };
        send(&mut c, f);
        let t = c.transport.clone();
        if punch_out {
            drop(c);
            if let Some((shared, timeout)) = drain {
                wait_for_take_input(&shared, timeout);
            }
            if let Err(e) = self.finish_take() {
                log::error!("{e}");
            }
            self.finish_midi_take();
            let mut c = self.core.lock();
            self.settle_rec_track(&mut c);
            drop(control);
            self.changed(c);
        } else {
            drop(control);
            self.changed(c);
        }
        t
    }

    /// The track a recording starting at `from` goes to: the armed one ("Record into this
    /// track"), else, as in FL, the first track with nothing on it from `from` to `until`
    /// (the loop end, or for good), else a new track added below the others.
    fn rec_target(&self, c: &mut Core, from: f64, until: f64) -> usize {
        let p = &c.project;
        if let Some(i) = p.tracks.iter().position(|t| t.arm).or_else(|| free_track(p, from, until)) {
            return i;
        }
        let n = c.project.tracks.len();
        let id = c.project.alloc_id();
        c.project.tracks.push(Track::new(id, format!("Track {}", n + 1), "#8b93a1", 0));
        c.rec_added = Some(id);
        c.revision += 1;
        self.sync(c, Dirty { timeline: true, mixer: true, params: true });
        n
    }

    /// Tells the audio thread which track the live input is monitored through (see [`monitor_of`]).
    fn send_monitor(&self, c: &mut Core) {
        let mut m = mix_state(&c.project);
        m.monitor_track = monitor_of(c);
        send(c, Cmd::Mix(Box::new(m)));
    }

    /// After a take landed (or did not): a track added for it that stayed empty goes away,
    /// and undo snapshots holding it empty forget it, so undoing the take removes it too.
    fn settle_rec_track(&self, c: &mut Core) {
        self.send_monitor(c);
        let Some(id) = c.rec_added.take() else { return };
        for snap in c.undo.iter_mut() {
            drop_empty_track(&mut snap.project, id);
        }
        if drop_empty_track(&mut c.project, id) {
            c.revision += 1;
            self.sync(c, Dirty { timeline: true, mixer: true, params: true });
        }
    }

    fn end_take(&self, c: &mut Core, stop: bool) -> Option<(Arc<Shared>, Duration)> {
        let take = c.take.as_ref()?;
        let shared = self.shared();
        let frames = take.skip.max(shared.take_latency().unwrap_or_else(|| shared.io_latency()) as usize + take.pdc);
        let timeout = Duration::from_millis(100) + Duration::from_secs_f64((frames as f64 / f64::from(take.sr)).min(2.0));
        let cmd = Cmd::EndTake { stop, fallback_skip: take.skip, pdc: take.pdc };
        shared.finishing_take.store(true, Release);
        send(c, cmd);
        Some((shared, timeout))
    }

    /// An empty take buffer for the live device (`None` without one). Its start is `start`
    /// (NaN = learned from the audio thread at punch-in).
    fn new_take(&self, c: &Core, track: usize, start: f64, lap: Option<(f64, f64)>) -> Option<RecBuf> {
        let w = c.wires.as_ref()?;
        let sr = w.sr as u32;
        let pdc = playback_latency_with(&c.project, w.sr, &c.plugin_lat);
        let shared = self.shared();
        let skip = shared.io_latency() as usize + pdc;
        shared.reset_take_latency();
        Some(RecBuf {
            track,
            start,
            skip,
            pdc,
            lap,
            sr,
            data: Vec::with_capacity(sr as usize * 2 * 60),
            marks: vec![],
            nans: 0,
            peaks: vec![],
            peaks_sent: 0,
            acc: (0.0, 0.0, 0),
            full: false,
        })
    }

    /// Turns the mix assistant on or off (on by default). Off, nothing is tapped or analysed
    /// and nothing is reported; on again, it starts from scratch.
    pub fn set_mix_assistant(&self, on: bool) {
        self.assist.store(on, Relaxed);
        self.shared().assist.store(on, Relaxed);
        if !on {
            self.collisions.lock().clear();
            if let Some(m) = self.mask.lock().as_mut() {
                m.detector = crate::masking::Detector::new(m.detector.sample_rate());
                m.rev = u64::MAX;
                // what queued up while it was on is stale
                for t in m.taps.iter_mut() {
                    let n = t.slots();
                    if let Ok(c) = t.read_chunk(n) {
                        c.commit_all();
                    }
                }
            }
        }
    }

    pub fn mix_assistant(&self) -> bool {
        self.assist.load(Relaxed)
    }

    /// What the mix assistant reports now (live: from what played since the stream started).
    pub fn collisions(&self) -> Vec<crate::masking::Collision> {
        if self.assist.load(Relaxed) {
            self.collisions.lock().clone()
        } else {
            vec![]
        }
    }

    pub fn watch_fx(&self, ids: &[Id]) {
        let mut c = self.core.lock();
        c.watch = ids.iter().copied().take(WATCH_SLOTS).collect();
        let w = watch_cmd(&c.watch);
        send(&mut c, w);
    }
}

impl Engine {
    /// Peaks of what the clip actually plays (including pitch edits), for drawing. In source
    /// time: a stretched clip draws them stretched (`Clip::stretch`).
    pub fn clip_peaks(&self, clip_id: Id) -> Option<Vec<f32>> {
        let mut c = self.core.lock();
        let clip = c.project.clips.iter().find(|x| x.id == clip_id).cloned()?;
        let bpm = c.project.bpm;
        c.sources.clip_source_audio(&clip, true, bpm).map(|a| a.peaks.clone())
    }

    /// Candidate slice points of a source (see [`crate::slices::onsets`]). Slow on a long file
    /// (tens of ms per minute of audio): call off the UI thread. The core lock is held only to
    /// take the audio.
    pub fn source_onsets(&self, id: Id) -> Option<Vec<crate::slices::Onset>> {
        let audio = {
            let mut c = self.core.lock();
            c.sources.variant(id, false, false)?
        };
        Some(crate::slices::onsets(&audio))
    }

    /// Waveform detail of a source finer than its 100/s overview (`Audio::wave_tile`): one tile
    /// of [min,max] pairs at `level`. Computed after the lock is let go.
    pub fn source_wave_tile(&self, id: Id, norm: bool, rev: bool, level: u32, tile: usize) -> Option<Vec<f32>> {
        let a = self.core.lock().sources.variant(id, norm, rev)?;
        Some(a.wave_tile(level, tile))
    }

    /// [min,max] pairs at 100/s for drawing.
    pub fn source_peaks(&self, id: Id, norm: bool, rev: bool) -> Option<Vec<f32>> {
        let mut c = self.core.lock();
        c.sources.variant(id, norm, rev).map(|a| a.peaks.clone())
    }

    /// Replaces the clip's source by a new file holding only the clip's region. The copy
    /// and the WAV write run without the engine lock (a long region can take a while on
    /// disk), so the UI keeps moving while the file is written; when the lock comes back,
    /// the clip, the bpm and the source's audio are re-checked and the trim refuses ("try
    /// again") if any of them changed in the meantime. The id and the final name are only
    /// taken then, from the project as it stands then, so an undo that rewinds ids while
    /// the write is running cannot make a second trim collide with this one.
    pub fn trim_clip(&self, clip_id: Id) -> Result<Id, EngineError> {
        let (clip, old, audio, bpm, a, b, tmp) = {
            let mut c = self.core.lock();
            let clip = c.project.clips.iter().find(|x| x.id == clip_id).cloned().ok_or(EngineError::Msg("no such clip".into()))?;
            if clip.kind != ClipKind::Audio {
                return Err(EngineError::Msg("only audio clips can be trimmed".into()));
            }
            if clip.warp_active() {
                // the trimmed file is the region of the *source*, linearly — a warped clip
                // plays a mapped render of it, so the pins would point at the wrong audio
                return Err(EngineError::Msg(
                    "clear the clip's warp markers before trimming it (trim changes the source the markers point into)".into(),
                ));
            }
            let audio = c.sources.variant(clip.source, clip.norm, clip.rev).ok_or(EngineError::Msg("audio not loaded".into()))?;
            let sr = audio.sr as f64;
            // the source region (a stretched clip keeps its stretch over the trimmed source)
            let (sa, sb) = clip.source_span(c.project.bpm);
            let a = ((sa * sr) as usize).min(audio.frames);
            let b = ((sb * sr) as usize).min(audio.frames);
            if b <= a + 16 {
                return Err(EngineError::Msg("the region is empty".into()));
            }
            let old = c.project.sources.iter().find(|s| s.id == clip.source).cloned().unwrap();
            let tmp = audio_dir(&c).join(format!(".tmp-{}-{}.wav", std::process::id(), SIDE_FILE.fetch_add(1, Relaxed)));
            (clip, old, audio, c.project.bpm, a, b, tmp)
        };
        let data = audio.content()[a * 2..b * 2].to_vec();
        write_wav(&tmp, &data, audio.sr)?;
        let new = Audio::from_stereo(data, audio.sr, audio.channels);
        let mut c = self.core.lock();
        let now = c.project.clips.iter().find(|x| x.id == clip_id).cloned();
        let same_audio = c.sources.variant(clip.source, clip.norm, clip.rev).is_some_and(|a| Arc::ptr_eq(&a, &audio));
        if now.as_ref() != Some(&clip) || c.project.bpm != bpm || !same_audio {
            // the half-written file is ours alone: no trim, no file
            let _ = std::fs::remove_file(&tmp);
            return Err(EngineError::Msg(if same_audio {
                "the clip changed while it was trimmed; try again".into()
            } else {
                "the clip's audio changed while it was trimmed; try again".into()
            }));
        }
        let id = c.project.alloc_id();
        let path = fresh_path(&audio_dir(&c), &format!("{} trim {}", sanitize(&old.name), id));
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(EngineError::Msg(format!("could not write the trimmed audio: {e}")));
        }
        let before = c.project.clone();
        c.project.sources.push(Source {
            id,
            path: path.display().to_string(),
            dur: new.seconds(),
            peak_db: crate::dsp::gain_to_db(new.peak()),
            ..old
        });
        c.sources.insert(id, Arc::new(new));
        if let Some(x) = c.project.clips.iter_mut().find(|x| x.id == clip_id) {
            x.source = id;
            x.offset = 0.0;
            x.norm = false;
            x.rev = false;
        }
        push_undo(&mut c, before, Some("Trim clip".into()));
        c.revision += 1;
        self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
        self.changed(c);
        Ok(id)
    }

    /// FL Studio's "Make unique" for audio clips. The clips (all of one source, on one track)
    /// get their own copy of the source entry — the same file and decoded audio, nothing is
    /// written — with its own name ("Name #2") and colour, and move to a new track right below
    /// theirs, named and coloured after the copy. The new track plays where the old one does
    /// (the master unless the user routed it): no mixer insert is claimed or created on its
    /// behalf, routing is the user's choice. One undo step. Other clips of the source keep it,
    /// their track and their routing.
    pub fn make_unique_audio(&self, clip_ids: &[Id]) -> Result<MadeUnique, EngineError> {
        let mut c = self.core.lock();
        let err = |m: &str| EngineError::Msg(m.into());
        let clips: Vec<Clip> = clip_ids
            .iter()
            .map(|id| c.project.clips.iter().find(|x| x.id == *id).cloned().ok_or(err("no such clip")))
            .collect::<Result<_, _>>()?;
        let first = clips.first().ok_or(err("no clips given"))?.clone();
        if clips.iter().any(|x| x.kind != ClipKind::Audio) {
            return Err(err("only audio clips can be made unique this way"));
        }
        if clips.iter().any(|x| x.source != first.source || x.track != first.track) {
            return Err(err("the clips must play the same sample on the same track"));
        }
        let old = c.project.sources.iter().find(|s| s.id == first.source).cloned().ok_or(err("the clip's source is missing"))?;
        let audio = c.sources.get(old.id).cloned().ok_or(err("audio not loaded"))?;
        let track = c.project.tracks.get(first.track as usize).cloned().ok_or(err("the clip's track is missing"))?;
        // "Guitar", "Guitar #2", … : the next number no source of that name has yet
        let base = unique_base(&old.name);
        let name = (2..).map(|k| format!("{base} #{k}")).find(|n| !c.project.sources.iter().any(|s| &s.name == n)).unwrap();

        let before = c.project.clone();
        let id = c.project.alloc_id();
        c.project.sources.push(Source { id, name: name.clone(), ..old.clone() });
        c.sources.insert(id, audio);
        let insert_id = track.insert;
        let track_id = c.project.alloc_id();
        let at = first.track + 1;
        c.project.tracks.insert(
            at as usize,
            Track { h: track.h, icon: track.icon.clone(), ..Track::new(track_id, name.clone(), old.color.clone(), insert_id) },
        );
        for x in c.project.clips.iter_mut() {
            if clip_ids.contains(&x.id) {
                x.track = at;
                x.source = id;
            } else if x.track >= at {
                x.track += 1;
            }
        }
        push_undo(&mut c, before, Some("Make unique".into()));
        c.revision += 1;
        self.sync(&mut c, Dirty { timeline: true, mixer: true, ..Default::default() });
        self.changed(c);
        Ok(MadeUnique { source_id: id, track: at, insert_id })
    }
}

impl Engine {
    /// Hands the engine a loaded instrument (or takes it away). Keys channels that play it are
    /// silent without it; with it they play at once.
    pub fn set_keys_bank(&self, instrument: &str, bank: Option<Arc<crate::keys::KeysBank>>) {
        let mut c = self.core.lock();
        match bank {
            Some(b) => c.keys.insert(instrument.to_string(), b),
            None => c.keys.remove(instrument),
        };
        self.sync(&mut c, Dirty { timeline: true, mixer: false, params: false });
    }

    pub fn has_keys_bank(&self, instrument: &str) -> bool {
        self.core.lock().keys.contains_key(instrument)
    }

    /// Instruments the engine holds (loaded), by catalog id.
    pub fn keys_banks(&self) -> Vec<String> {
        let mut v: Vec<String> = self.core.lock().keys.keys().cloned().collect();
        v.sort();
        v
    }

    /// The instruments the project's Keys and Hybrid channels play, each once, in catalog-id order.
    pub fn keys_instruments(&self) -> Vec<String> {
        let c = self.core.lock();
        let mut v: Vec<String> = c
            .project
            .channels
            .iter()
            .filter_map(|ch| match &ch.src {
                ChannelSrc::Keys { keys } => Some(keys.instrument.clone()),
                ChannelSrc::Hybrid { hybrid } => Some(hybrid.instrument.clone()),
                _ => None,
            })
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// True when a channel of the project plays Synkopa Instruments recordings.
    pub fn uses_keys(&self) -> bool {
        self.core.lock().project.channels.iter().any(|c| matches!(c.src, ChannelSrc::Keys { .. } | ChannelSrc::Hybrid { .. }))
    }
}

impl Engine {
    fn housekeeping(&self, tick: u32) {
        {
            // finished time-stretches replace their resampled stand-ins
            let mut c = self.core.lock();
            // what a full audio command queue turned away goes out once there is room again
            if c.timeline_retry || c.res_retry {
                self.sync(&mut c, Dirty::default());
            }
            if c.sources.poll_stretch() {
                self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
                self.changed(c);
            }
        }
        // what a MIDI controller moved lands in the project (the knob on screen follows)
        if tick.is_multiple_of(midi_cc::COMMIT_TICKS) {
            self.cc_feedback(false);
        }
        // a plugin may change its latency (a look-ahead switch): re-plan the compensation
        if tick % 30 == 15 {
            self.refresh_plugin_latency();
        }
        let shared = self.shared();
        // remote-plugin counters (late blocks, deaths, respawns) ride the telemetry frame
        shared.set_iso(&self.factory.iso_stats());
        self.track_pat_take();
        let frame_parts;
        let mut take_capped = false;
        {
            let mut guard = self.core.lock();
            let c = &mut *guard;
            let Some(w) = c.wires.as_mut() else { return };
            while w.garbage.pop().is_ok() {}
            let analysis = if c.watch.is_empty() {
                None
            } else {
                let detail: Vec<crate::analysis::Detail> = c
                    .watch
                    .iter()
                    .map(|id| {
                        crate::analysis::Detail::of(
                            c.project.inserts.iter().flat_map(|m| m.fx.iter()).find(|f| f.id == *id).map(|f| f.kind),
                        )
                    })
                    .collect();
                Some(w.analyzer.analyze(&c_watch(&c.watch), &detail, &shared))
            };
            let w = c.wires.as_mut().unwrap();
            // drain recorded input
            let n = w.record.slots();
            if n > 0 {
                if let Ok(chunk) = w.record.read_chunk(n) {
                    let (a, b) = chunk.as_slices();
                    if let Some(t) = c.take.as_mut() {
                        for &x in a.iter().chain(b.iter()) {
                            t.push(x);
                        }
                        take_capped = t.full;
                    }
                    chunk.commit_all();
                }
            }
            let ids: Vec<Id> = c.project.inserts.iter().map(|m| m.id).collect();
            if let Some(t) = c.take.as_mut() {
                t.resolve(&shared);
            }
            let rec = c.take.as_mut().filter(|t| !t.start.is_nan()).map(|t| {
                let new = t.peaks[t.peaks_sent..].to_vec();
                let off = t.peaks_sent / 2;
                t.peaks_sent = t.peaks.len();
                (t.track as u32, t.pass_start_beat(), (t.frames() - t.pass_start_frame()) as f32 / t.sr as f32, off as u32, new)
            });
            // a pattern recording's notes, only for a frame that goes out: each is sent once
            let pat_rec = if self.sink.lock().is_some() { self.pat_rec_frame_in(c) } else { None };
            frame_parts = Some((ids, analysis, rec, pat_rec));
            // the mix assistant learns which pairs to compare when the project changed
            if self.assist.load(Relaxed) {
                if let Some(m) = self.mask.lock().as_mut().filter(|m| m.rev != c.revision) {
                    m.detector.configure(&c.project);
                    m.rev = c.revision;
                }
            }
        }
        // ...and analyses what played, outside the project lock
        if self.assist.load(Relaxed) {
            let found = self.mask.lock().as_mut().map(|m| {
                m.detector.drain(&mut m.taps);
                m.detector.collisions()
            });
            if let Some(found) = found {
                let mut now = self.collisions.lock();
                if *now != found {
                    *now = found;
                }
            }
        }
        if shared.stopped_at_end.swap(false, Relaxed) {
            {
                let mut c = self.core.lock();
                c.transport.playing = false;
                if !c.auto_overrides.is_empty() {
                    c.auto_overrides.clear();
                    self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
                }
            }
            if let Err(e) = self.finish_take() {
                log::error!("{e}");
            }
            self.finish_midi_take();
            let c = self.core.lock();
            self.changed(c);
        }
        if take_capped {
            // the take hit the RAM cap: it ends here (as at the song's end), the transport
            // keeps rolling, further input is dropped. Stop may have finalized it and a new
            // take may have started while this lock was away: only a still-full one ends.
            log::warn!("recording stopped at {} minutes: the take keeps what it captured", TAKE_MAX_SECONDS / 60);
            let shared = self.shared();
            let mut c = self.core.lock();
            if c.take.as_ref().is_some_and(|t| t.full) {
                if let Some(t) = c.take.as_mut() {
                    t.resolve(&shared);
                }
                if let Err(e) = self.finalize_take(&mut c) {
                    log::warn!("could not finish the capped take: {e}");
                }
                if c.graph_deferred {
                    self.sync(&mut c, Dirty { timeline: false, mixer: true, params: true });
                }
                self.changed(c);
            }
        }
        if let Some((ids, analysis, rec, pat_rec)) = frame_parts {
            let sink = self.sink.lock();
            if let Some(sink) = sink.as_ref() {
                let found = self.collisions();
                let frame = crate::telemetry::frame(tick, &shared, &ids, analysis.as_deref(), rec.as_ref(), &found, pat_rec.as_ref());
                sink(frame);
            } else {
                // still consume meters so the first frame after subscribing is fresh
                for i in 0..ids.len().min(MAX_INSERTS) {
                    shared.take_meter(i);
                }
            }
        }
    }
}

impl Engine {
    /// Plays one whole take instead of the comp (`None` = back to the comp). Live only.
    pub fn audition(&self, comp: Id, take: Option<Id>) -> Result<(), EngineError> {
        let mut c = self.core.lock();
        let cp = c.project.comp(comp).ok_or(EngineError::Msg(format!("no comp {comp}")))?;
        match take {
            Some(t) if cp.take(t).is_none() => return Err(EngineError::Msg(format!("comp {comp} has no take {t}"))),
            Some(t) => {
                c.audition.insert(comp, t);
            }
            None => {
                c.audition.remove(&comp);
            }
        }
        self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
        self.changed(c);
        Ok(())
    }

    /// Renders what a comp clip plays into a new source and replaces the clip by an
    /// ordinary audio clip (gain, fades and pan stay on the clip). The take group goes
    /// when no other clip plays it. One undo step. The render and the WAV write run
    /// without the engine lock (a long comp takes a while), so the UI keeps moving; the
    /// clip, its comp, the tempo and the takes' audio are re-checked when the lock comes
    /// back and the flatten refuses ("try again") if any of them changed in the meantime.
    /// The id and the final name are only taken then, from the project as it stands then.
    pub fn flatten_comp(&self, clip_id: Id) -> Result<Id, EngineError> {
        let (clip, comp, map, tempo, sr, ch, frames, name, tmp) = {
            let c = self.core.lock();
            let clip = c.project.clips.iter().find(|x| x.id == clip_id).cloned().ok_or(EngineError::Msg("no such clip".into()))?;
            if clip.kind != ClipKind::Comp {
                return Err(EngineError::Msg("only comp clips can be flattened".into()));
            }
            let comp = c.project.comp(clip.source).cloned().ok_or(EngineError::Msg("the clip's comp is missing".into()))?;
            let map = comp_audio(&c.sources, std::slice::from_ref(&comp));
            let first =
                comp.takes.iter().find_map(|t| map.get(&t.source)).ok_or(EngineError::Msg("the takes' audio is not loaded".into()))?;
            let (sr, ch) = (first.sr, comp.takes.iter().filter_map(|t| map.get(&t.source)).map(|a| a.channels).max().unwrap_or(1));
            let tempo = c.project.tempo_map();
            let frames = (tempo.seconds_between(clip.start, clip.start + clip.len) * sr as f64).round() as usize;
            if frames < 16 {
                return Err(EngineError::Msg("the clip is empty".into()));
            }
            // Guard frames cover rounding at the clip boundary during playback.
            let frames = frames + 2;
            let name = format!("{} (flat)", comp.name);
            let tmp = audio_dir(&c).join(format!(".tmp-{}-{}.wav", std::process::id(), SIDE_FILE.fetch_add(1, Relaxed)));
            (clip, comp, map, tempo, sr, ch, frames, name, tmp)
        };
        let rt = crate::comp::build(&comp, &tempo, None, &map);
        let (mut l, mut r) = (vec![0f32; frames], vec![0f32; frames]);
        rt.render_add(tempo.seconds_at(clip.start), clip.start - clip.offset, f64::from(sr), &mut l, &mut r, &tempo);
        let data: Vec<f32> = l.iter().zip(&r).flat_map(|(a, b)| [*a, *b]).collect();
        write_wav(&tmp, &data, sr)?;
        let audio = Audio::from_stereo(data, sr, ch);
        let mut c = self.core.lock();
        let now = c.project.clips.iter().find(|x| x.id == clip_id).cloned();
        let now_map = comp_audio(&c.sources, std::slice::from_ref(&comp));
        let takes_same = now_map.len() == map.len() && map.iter().all(|(k, a)| now_map.get(k).is_some_and(|b| Arc::ptr_eq(a, b)));
        if now.as_ref() != Some(&clip) || c.project.comp(clip.source) != Some(&comp) || c.project.tempo_map() != tempo || !takes_same {
            // the half-written file is ours alone: no flatten, no file
            let _ = std::fs::remove_file(&tmp);
            return Err(EngineError::Msg(if takes_same {
                "the comp changed while it was flattened; try again".into()
            } else {
                "the comp's audio changed while it was flattened; try again".into()
            }));
        }
        let id = c.project.alloc_id();
        let path = fresh_path(&audio_dir(&c), &format!("{} flat {}", sanitize(&comp.name), id));
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(EngineError::Msg(format!("could not write the flattened audio: {e}")));
        }
        let before = c.project.clone();
        c.project.sources.push(Source {
            id,
            name,
            color: "#e05263".into(),
            path: path.display().to_string(),
            dur: audio.seconds(),
            sr,
            ch,
            peak_db: crate::dsp::gain_to_db(audio.peak()),
        });
        c.sources.insert(id, Arc::new(audio));
        if let Some(x) = c.project.clips.iter_mut().find(|x| x.id == clip_id) {
            *x = Clip {
                kind: ClipKind::Audio,
                source: id,
                offset: 0.0,
                norm: false,
                rev: false,
                tune: None,
                stretch: 1.0,
                resample: false,
                follow_tempo: false,
                ..clip.clone()
            };
        }
        if !c.project.clips.iter().any(|x| x.kind == ClipKind::Comp && x.source == comp.id) {
            c.project.comps.retain(|x| x.id != comp.id);
            c.audition.remove(&comp.id);
        }
        push_undo(&mut c, before, Some("Flatten comp".into()));
        c.revision += 1;
        self.sync(&mut c, Dirty { timeline: true, ..Default::default() });
        self.changed(c);
        Ok(id)
    }
}

/// A clip's name as the playlist shows it: its sample's or its pattern's.
fn clip_name(p: &Project, c: &Clip) -> String {
    match c.kind {
        ClipKind::Pat => p.patterns.iter().find(|x| x.id == c.source).map(|x| x.name.clone()),
        ClipKind::Comp => p.comp(c.source).map(|x| x.name.clone()),
        _ => p.sources.iter().find(|x| x.id == c.source).map(|x| x.name.clone()),
    }
    .unwrap_or_else(|| "Render".into())
}

fn clip_color(p: &Project, c: &Clip) -> String {
    match c.kind {
        ClipKind::Pat => p.patterns.iter().find(|x| x.id == c.source).map(|x| x.color.clone()),
        _ => p.sources.iter().find(|x| x.id == c.source).map(|x| x.color.clone()),
    }
    .unwrap_or_else(|| "#47b8a8".into())
}

/// The name without a trailing " #n" (the number "Make unique" adds).
fn unique_base(name: &str) -> &str {
    match name.rsplit_once(" #") {
        Some((b, n)) if !b.is_empty() && !n.is_empty() && n.bytes().all(|d| d.is_ascii_digit()) => b,
        _ => name,
    }
}

/// Sources the project has whose audio is not loaded, with why (see [`StateDto::missing`]).
fn missing_sources(c: &Core) -> HashMap<Id, String> {
    c.project
        .sources
        .iter()
        .filter(|s| c.sources.get(s.id).is_none())
        .map(|s| (s.id, c.source_errors.get(&s.id).cloned().unwrap_or_else(|| format!("{}: not loaded", s.path))))
        .collect()
}

/// True when `ops` changed nothing but lane heights: every op puts a track, and `after` is
/// `before` with other heights.
fn only_track_heights(ops: &[Op], before: &[Track], after: &[Track]) -> bool {
    if ops.is_empty() || !ops.iter().all(|op| matches!(op, Op::PutTrack { .. })) || before.len() != after.len() {
        return false;
    }
    let same_but_height = |a: &Track, b: &Track| {
        let mut a = a.clone();
        a.h = b.h;
        a == *b
    };
    before.iter().zip(after).all(|(a, b)| same_but_height(a, b))
}

/// True when `a` and `b` (the lane at one id in two consecutive history states) are the same
/// track: the same name, or everything but the name (and height) the same, a rename. Lanes that
/// swapped places (Move up / down keeps ids with their slots) differ in more than the name.
fn same_lane(a: &Track, b: &Track) -> bool {
    if a.name == b.name {
        return true;
    }
    let mut a = a.clone();
    a.name.clone_from(&b.name);
    a.h = b.h;
    a == *b
}

/// Gives the lane `now` its current height in each history state of `states`, nearest first,
/// until a state where that lane holds another track (or no lane has its id).
fn carry_height<'a>(now: &Track, states: impl Iterator<Item = &'a mut Project>) {
    let mut prev = now.clone();
    for p in states {
        let Some(t) = p.tracks.iter_mut().find(|t| t.id == now.id) else { break };
        if !same_lane(&prev, t) {
            break;
        }
        prev = t.clone();
        t.h = now.h;
    }
}

fn push_undo(c: &mut Core, before: Project, label: Option<String>) {
    // a file imported for this edit (and nothing else since) is undone with it
    let before = match c.import_base.take() {
        Some((r, b)) if r == c.revision => b,
        _ => before,
    };
    // history may drop its last reference to a source here (the oldest entry leaves the
    // limit, redo goes): its decoded audio is collected now, not at some later undo
    let evicted = c.undo.len() >= UNDO_LIMIT;
    let redo_dropped = !c.redo.is_empty();
    c.undo.push(UndoStep { project: before, label });
    if c.undo.len() > UNDO_LIMIT {
        c.undo.remove(0);
    }
    c.redo.clear();
    if evicted || redo_dropped {
        gc_sources(c);
    }
}

/// Asks the source store to drop what no part of the history can reach: the project, its
/// undo and redo snapshots, the open gesture. Rare and cheap (two id sets), and what keeps
/// a long session's decoded audio bounded — a source whose every history entry has aged out
/// of the undo limit holds its decoded audio and its relink parking for nothing.
fn gc_sources(c: &mut Core) {
    let mut sources: HashSet<Id> = HashSet::new();
    let mut clips: HashSet<Id> = HashSet::new();
    {
        let mut acc = |p: &Project| {
            sources.extend(p.sources.iter().map(|s| s.id));
            clips.extend(p.clips.iter().map(|x| x.id));
        };
        acc(&c.project);
        for s in c.undo.iter().chain(c.redo.iter()) {
            acc(&s.project);
        }
        if let Some(g) = &c.gesture {
            acc(g);
        }
    }
    c.sources.gc(&sources, &clips);
}

/// The channel the keyboard plays: the chosen one if it exists, else the first pitched
/// channel, else the first channel.
fn midi_channel(c: &Core) -> Option<Id> {
    let p = &c.project;
    c.midi.target.filter(|id| p.channel(*id).is_some()).or_else(|| p.channels.first().map(|x| x.id))
}

/// Mixer insert index of the first armed track (where the keyboard is heard through).
fn armed_insert(c: &Core) -> Option<usize> {
    let p = &c.project;
    let t = p.tracks.iter().find(|t| t.arm)?;
    p.inserts.iter().position(|m| m.id == t.insert)
}

fn send(c: &mut Core, cmd: Cmd) {
    if matches!(&cmd, Cmd::Preview(_) | Cmd::LoopPreview(..) | Cmd::Play { .. } | Cmd::PatPlay { .. } | Cmd::Stop | Cmd::Silence) {
        c.preview_generation += 1;
        c.pending_chord_token = None;
        c.chord_preview_token = None;
    }
    if let Some(w) = c.wires.as_mut() {
        if w.cmds.push(cmd).is_err() {
            log::warn!("audio command queue full; dropping a command");
        }
    }
}

fn wait_for_take_input(shared: &Shared, timeout: Duration) {
    let start = std::time::Instant::now();
    while shared.finishing_take.load(Acquire) {
        if start.elapsed() >= timeout {
            // A disconnected or stalled device must not prevent Stop from completing.
            shared.finishing_take.store(false, Release);
            return;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn watch_cmd(ids: &[Id]) -> Cmd {
    let mut a = [u64::MAX; WATCH_SLOTS];
    for (i, id) in ids.iter().take(WATCH_SLOTS).enumerate() {
        a[i] = *id;
    }
    Cmd::Watch { ids: a, n: ids.len().min(WATCH_SLOTS) as u8 }
}

/// The first track with no clip between beats `from` and `until`.
pub fn free_track(p: &Project, from: f64, until: f64) -> Option<usize> {
    (0..p.tracks.len()).find(|&i| !p.clips.iter().any(|c| c.track as usize == i && c.start < until - 1e-9 && c.start + c.len > from + 1e-9))
}

/// Removes track `id` if no clip is on it (the tracks below move up). True when it did.
fn drop_empty_track(p: &mut Project, id: Id) -> bool {
    let Some(i) = p.tracks.iter().position(|t| t.id == id) else { return false };
    if p.clips.iter().any(|c| c.track as usize == i) {
        return false;
    }
    p.tracks.remove(i);
    for c in p.clips.iter_mut().filter(|c| c.track as usize > i) {
        c.track -= 1;
    }
    true
}

#[cfg(test)]
mod rec_cap_tests {
    use super::*;

    #[test]
    fn a_take_stops_growing_at_the_ram_cap() {
        let mut t = RecBuf {
            track: 0,
            start: 0.0,
            skip: 0,
            pdc: 0,
            lap: None,
            sr: 48000,
            data: vec![],
            marks: vec![],
            nans: 0,
            peaks: vec![],
            peaks_sent: 0,
            acc: (0.0, 0.0, 0),
            full: false,
        };
        let cap = TAKE_MAX_SECONDS * 48000;
        for _ in 0..(cap - 10) * 2 {
            t.push(0.1);
        }
        assert_eq!(t.frames(), cap - 10);
        for _ in 0..40 {
            t.push(0.1);
        }
        assert!(t.full, "crossing the cap marks the take full");
        assert_eq!(t.frames(), cap, "the take stops growing at the cap");
    }
}

#[cfg(test)]
mod sent_clip_audio_tests {
    use super::*;

    fn seed(e: &Engine) {
        let a = Arc::new(crate::sources::Audio::from_stereo(vec![0.5; 96], 48000, 2));
        e.core.lock().sent_clip_audio.insert(1, (a, 1.0, 1, false, false));
    }

    /// Clip ids are per project: what the old project's clips played must not crossfade into
    /// the clips of the next project that reuse those ids.
    #[test]
    fn a_new_or_opened_project_forgets_the_audio_the_old_one_played() {
        let e = Engine::new(Project::sketch(), Arc::new(NoPlugins));
        seed(&e);
        e.new_project(Project::empty()).unwrap();
        assert!(e.core.lock().sent_clip_audio.is_empty(), "new project");
        let dir = std::env::temp_dir().join(format!("synkopa-sent-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.synkopa");
        e.save(&path).unwrap();
        seed(&e);
        e.open(&path).unwrap();
        assert!(e.core.lock().sent_clip_audio.is_empty(), "opened project");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod full_queue_tests {
    use super::*;

    const RES: Id = 9100;

    fn engine() -> (Arc<Engine>, Rt) {
        let mut p = Project::empty();
        p.channels.push(Channel::new(RES, "R", "#4ea8c9", ChannelSrc::Resonator { resonator: Default::default() }));
        let e = Engine::new(p, Arc::new(NoPlugins));
        let rt = e.create_rt(48_000.0, 512);
        (e, rt)
    }

    fn fill_queue(e: &Engine) {
        let mut c = e.core.lock();
        let w = c.wires.as_mut().unwrap();
        while w.cmds.push(Cmd::Silence).is_ok() {}
    }

    fn drain(rt: &mut Rt) {
        let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
        for _ in 0..64 {
            rt.process(&mut l, &mut r, None);
        }
    }

    /// What a full audio command queue turned away is not forgotten: the Resonator parameter
    /// cache stays behind until the values reach the audio thread, and a dropped timeline is sent
    /// again, without another edit marking anything dirty.
    #[test]
    fn resonator_params_and_the_timeline_retry_after_a_full_queue() {
        let (e, mut rt) = engine();
        drain(&mut rt);
        fill_queue(&e);

        let mut ch = e.core.lock().project.channel(RES).unwrap().clone();
        let ChannelSrc::Resonator { resonator } = &mut ch.src else { unreachable!() };
        resonator.material = 80.0;
        let want = resonator.to_params();
        e.apply(&[Op::PutChannel { channel: ch, index: None }], false, None).unwrap();
        {
            let c = e.core.lock();
            assert_ne!(c.resonators.get(&RES), Some(&want), "the cache must not run ahead of the audio thread");
            assert!(c.res_retry);
        }
        e.apply(&[Op::SetBpm { bpm: 100.0 }], false, None).unwrap();
        assert!(e.core.lock().timeline_retry, "a dropped timeline is remembered");

        drain(&mut rt);
        // the periodic retry (housekeeping) with nothing marked dirty
        {
            let mut c = e.core.lock();
            e.sync(&mut c, Dirty::default());
            assert_eq!(c.resonators.get(&RES), Some(&want));
            assert!(!c.res_retry && !c.timeline_retry);
        }
    }

    /// New Resonator routes and the timeline whose notes use them go out together: with no room
    /// for both, both wait.
    #[test]
    fn new_routes_and_their_timeline_wait_for_each_other() {
        let (e, mut rt) = engine();
        drain(&mut rt);
        let before = e.core.lock().resonator_routes.clone();
        {
            let mut c = e.core.lock();
            let w = c.wires.as_mut().unwrap();
            while w.cmds.slots() > 1 {
                let _ = w.cmds.push(Cmd::Silence);
            }
        }
        // a second Resonator: a new route and a new timeline
        let ch = Channel::new(RES + 1, "R2", "#4ea8c9", ChannelSrc::Resonator { resonator: Default::default() });
        e.apply(&[Op::PutChannel { channel: ch, index: None }], false, None).unwrap();
        {
            let c = e.core.lock();
            assert_eq!(c.resonator_routes, before, "one free slot holds the routes back");
            assert!(c.timeline_retry, "and the timeline with them");
        }
        drain(&mut rt);
        let mut c = e.core.lock();
        e.sync(&mut c, Dirty::default());
        assert_eq!(c.resonator_routes.len(), before.len() + 1);
        assert!(!c.timeline_retry && !c.res_retry);
    }
}
