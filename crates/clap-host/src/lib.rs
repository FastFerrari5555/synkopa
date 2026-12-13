//! `wave-clap` -- CLAP plugins for the Synkopa engine: stereo insert effects and
//! Channel Rack instruments across Linux, macOS, and Windows.
//!
//! Mirrors `wave-vst3`:
//! - [`ClapEffect`] (`Box<dyn wave_engine::Processor>`) / [`ClapInstrument`]
//!   (`Box<dyn wave_engine::Instrument>`) run on the audio thread (RT-safe: no
//!   allocations, no locks, no syscalls).
//! - [`ClapHandle`] (`Send + Sync`, cheap clone) manages parameters, state,
//!   latency and native editor windows (`wave-plugin-windows` via `clap.gui`).
//! - Discovery uses [`wave_plugin_scan::ModuleScan`] for crash-proof
//!   out-of-process scanning, caching (`clap-scan-cache.json`) and blocklisting
//!   (`clap-blocklist.txt`).

mod editor;
mod effect;
mod error;
mod main_thread;
mod module;
mod scan;
pub mod sys;

pub use effect::{instantiate, instantiate_instrument, ClapEffect, ClapHandle, ClapInstrument, ParamInfo, MAX_STATE_BYTES};
pub use error::ClapError;
pub use main_thread::{in_main_thread, on_main_thread, set_main_thread_executor, MainThreadJob};
pub use scan::{
    block_module, default_search_paths, fingerprint_path, run_scan_worker_if_requested, scan, scan_both, scan_instruments, scan_inventory,
    worker_handler, PluginInfo,
};
