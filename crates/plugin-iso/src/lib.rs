//! `wave-plugin-iso` -- hosted plugins (VST3/CLAP/LV2) in their own processes.
//!
//! When enabled (`SYNKOPA_PLUGIN_ISO=1`, Linux only for this prototype) each
//! live plugin instance gets a child process — the same binary re-executed with
//! `WAVE_PLUGIN_WORKER` in its environment — and a `memfd` region the two
//! share. The audio thread writes a request slot and spin-polls a counter for
//! the remaining fraction of the block period: it never locks, never blocks,
//! never allocates; a late or dead worker gets silence. A supervisor thread
//! notices a dead or stuck child and respawns it with the last state snapshot.
//!
//! The engine's `PluginFactory` wraps real instantiates in
//! [`spawn_effect`] / [`spawn_instrument`] (see `app/src/plugins.rs`); the
//! returned `RemoteHandle` covers everything `params`/`state`/editor calls need
//! over a control ring. `IsoCounters` feeds the telemetry notice.
//!
//! ```ignore
//! fn main() {
//!     if wave_plugin_iso::run_worker_if_requested() { return; } // a worker exits inside
//! }
//! ```
//!
//! Prototype limits: the worker DSP thread spin-waits (burns a core per
//! instance); the editor is a standalone window owned by the worker process;
//! `swap_data` and `wet_tap` are not bridged; offline renders stay in-process.
//! On non-Linux platforms `Region::create` fails and `enabled()` is false, so
//! every `spawn_*` falls back to an error and the app hosts in-process.

pub mod proto;
pub mod ring;
pub mod shm;

mod host;
mod worker;

pub use host::{
    enabled, spawn_echo_effect, spawn_effect, spawn_instrument, total_stats, IsoCounters, IsoStats, IsoStatus, RemoteHandle,
    RemoteInstrument, RemoteProcessor, WindowEvent, SHM_FD_ENV, TOGGLE_ENV, WORKER_BIN_ENV, WORKER_ENV,
};
pub use worker::run_worker_if_requested;

pub use proto::MAX_BLOCK;
