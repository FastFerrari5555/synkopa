//! `wave-engine` — everything Synkopa does with sound, independent of any window or device.

pub mod audio_midi;
pub mod autovocal;
pub mod catalog;
pub mod chanfunc;
pub mod chord_coach;
pub mod chord_loops;
pub mod chords;
mod clipmix;
pub mod comp;
pub mod content;
pub mod demo;
pub mod factory;
pub mod melody;
pub mod midi;
pub mod model;
pub mod music;
pub mod musicbox;
pub mod musicxml;
pub mod notation;
pub mod note_track;
pub mod ops;
pub mod pitch;
pub mod plug;
pub mod poly;
pub mod pool;
pub mod processor;
pub mod project_key;
pub mod reference;
pub mod resonator;
pub mod rider;
pub mod routing;
pub mod sample_info;
pub mod singer;
pub mod structure;
pub mod take_kind;
pub mod transform;

pub use model::*;
pub use ops::{Dirty, Op, OpError};
pub use processor::{BandParams, FxData, InstEvent, InstMsg, Instrument, ParamBlock, ProcessCtx, Processor, MAX_INST_EVENTS, MAX_PARAMS};
pub mod analysis;
pub mod denoise;
pub mod dsp;
pub mod engine;
pub mod errors;
pub mod keys;
pub mod masking;
pub mod mastering;
pub mod midi_file;
pub mod pitch_api;
mod project_zip;
pub use project_zip::extract as extract_project_zip;
pub mod relink;
pub mod rt;
pub mod sfz;
pub mod slices;
pub mod sources;
pub mod synth;
pub mod telemetry;
pub mod tune_edit;
pub mod tune_render;
pub mod vocal;

pub use engine::{
    decay_hold_s, pattern_project, AppliedCleanup, AuditionMix, AuditionRequest, AuditionSpan, CleanupTarget, ClipSample, Engine,
    EngineError, InPlace, IsoStats, MadeUnique, NoPlugins, PlacedStems, PluginFactory, PreviewWave, Relink, RelinkSearch, Relinked,
    RenderProgress, RenderTail, StateDto, StemFile, StemRegion, TailReport, TransportDto, AUTO_TAIL_MAX_S, DECAY_FLOOR, DECLICK_S,
    IN_PLACE_MAX_TAIL_S, PREVIEW_WAVE_PAIRS, STEMS_MAX_S,
};
pub use rt::Rt;
/// The audio file extensions this build decodes: one list for the library, dialogs and relink.
pub use wave_audio_file::AUDIO_EXTENSIONS;
