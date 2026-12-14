#![recursion_limit = "512"]
//! Synkopa desktop app: Tauri commands around the engine, the audio device, the
//! sample library, VST3 plugins and the live session the `wave` CLI talks to.

mod actions;
mod audio_midi_actions;
#[cfg(test)]
mod audio_midi_actions_tests;
mod boot;
mod chords_actions;
#[cfg(test)]
mod chords_actions_tests;
mod cleanup_actions;
mod cli_shim;
mod detach;
mod drafts;
mod fx_chains;
mod global_maps;
mod headless;
mod keys;
mod library;
mod links;
#[cfg(test)]
mod markers_tests;
mod midi_actions;
mod mix_assist;
mod models;
mod net;
mod open_guard;
mod pitch_actions;
mod plugin_folders;
mod plugin_header;
#[cfg(target_os = "linux")]
mod plugin_loop;
pub mod plugin_probe;
mod plugin_snapshot;
mod plugin_store;
mod plugins;
mod project_launch;
mod recovery;
mod sample_index;
mod score_actions;
mod settings;
mod sketchpad;
mod stems_actions;
#[cfg(test)]
mod stems_actions_tests;
mod structure_actions;
mod templates;
#[cfg(test)]
mod ui_prefixes_tests;
mod updater;
#[cfg(test)]
mod voice_actions_tests;
#[cfg(test)]
mod watch_tests;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody, Response};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use wave_audio_io::{AudioConfig, AudioIo, AudioStatus, LatencyReport};
use wave_engine::midi::MidiMsg;
use wave_engine::{Engine, Op, Project, StateDto};
use wave_midi_in::{transport as midi_transport, MidiDevice, MidiInput, MidiStatus, VelocityCurve};
use wave_midi_out::{MidiOutManager, MidirOutBackend, OutMsg};

pub use cli_shim::CliStatus;

pub struct App {
    pub engine: Arc<Engine>,
    pub audio: AudioIo,
    pub midi: Arc<MidiInput>,
    /// MIDI out: the port manager the engine's drained messages go to (issue #477).
    pub midi_out: Arc<MidiOutManager>,
    pub plugins: Arc<plugins::Plugins>,
    pub settings: Mutex<settings::Settings>,
    pub status: Mutex<AudioStatus>,
    /// Serializes Settings → Audio changes (opening a device can take seconds).
    pub audio_apply: Mutex<()>,
    pub cli: Mutex<CliStatus>,
    /// Set while an offline bounce is running; flipped by `export_cancel`.
    pub export_cancel: AtomicBool,
    /// Set to stop a running stem extraction or model download; flipped by `stems_cancel`.
    pub stems_cancel: AtomicBool,
    /// Set to stop a Plugin Store download; flipped by `store_cancel`.
    pub store_cancel: AtomicBool,
    /// Set to stop a running recording cleanup or speech model download; flipped by `cleanup_cancel`.
    pub cleanup_cancel: AtomicBool,
    /// Why the installed RMVPE model could not be used, if it could not.
    pub model_error: Mutex<Option<String>>,
    session: Mutex<Option<wave_session::Server>>,
    /// Synkopa Instruments piano: where it is and whether it is loaded.
    pub keys: keys::Keys,
    /// The update found by the last check and its downloaded installer.
    pub updater: updater::State,
    /// Set once the window exists (events to the UI).
    pub handle: std::sync::OnceLock<AppHandle>,
    /// Crash-recovery copy of a project that was never saved.
    pub recovery: recovery::Recovery,
    /// The project being opened, kept on disk until Synkopa survives it (a crash loop guard).
    pub open_guard: Arc<open_guard::OpenGuard>,
    drafts: drafts::Drafts,
    templates: templates::Templates,
    /// The library's loop / one-shot / tempo / key analysis, in the background.
    samples: sample_index::Index,
    /// Startup progress: the UI's first state reply waits for the last project here.
    pub boot: Arc<boot::Boot>,
}

impl App {
    pub fn audio_status(&self) -> AudioStatus {
        let s = self.audio.status();
        *self.status.lock() = s.clone();
        s
    }
}

impl actions::Host for App {
    fn variation_gpu(&self) -> Option<std::path::PathBuf> {
        sketchpad::packaged_gpu(self)
    }
    fn engine(&self) -> &Arc<Engine> {
        &self.engine
    }
    fn plugins(&self) -> &Arc<plugins::Plugins> {
        &self.plugins
    }
    fn live(&self) -> bool {
        true
    }
    fn audio_json(&self) -> Value {
        json!(self.audio_status())
    }
    fn cli_json(&self) -> Value {
        json!(*self.cli.lock())
    }
    fn model_error(&self) -> Option<String> {
        self.model_error.lock().clone()
    }
    fn set_model_error(&self, e: Option<String>) {
        *self.model_error.lock() = e;
    }
    fn wait_keys(&self) -> R<()> {
        keys::wait(self)
    }
    fn audition_keys(&self, id: &str) -> R<Arc<wave_engine::keys::KeysBank>> {
        keys::audition_bank(self, id)
    }
    fn keys_installed(&self) -> bool {
        keys::piano_installed(self)
    }
}

/// `Synkopa --cli …`: the `synkopa` command. Commands go to the running app, or with
/// `--project FILE` run here, on the file, with no window and no audio device.
pub fn cli_main(args: Vec<String>) -> std::process::ExitCode {
    net::init(settings::Settings::load().ignore_cert_errors);
    wave_cli::run_cli_with(args, Some(&headless::Files))
}

type St<'a> = State<'a, Arc<App>>;
type R<T> = Result<T, String>;

fn es<E: ToString>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------- project & undo

#[tauri::command]
async fn get_state(app: St<'_>) -> R<StateDto> {
    // the first call is the UI booting: hold it until the last project has been reopened
    let boot = app.boot.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !boot.wait(std::time::Duration::from_secs(60)) {
            log::warn!("the last project is still loading; starting without it");
        }
        boot.mark("first state served to the UI");
    })
    .await
    .map_err(es)?;
    Ok(app.engine.state())
}

#[tauri::command]
async fn apply_ops(app: St<'_>, ops: Vec<Op>, transient: Option<bool>, label: Option<String>, if_revision: Option<u64>) -> R<Value> {
    let rev = app.engine.apply_labeled(&ops, transient.unwrap_or(false), if_revision, label.as_deref()).map_err(es)?;
    Ok(json!({ "revision": rev }))
}

#[tauri::command]
async fn begin_gesture(app: St<'_>, label: Option<String>) -> R<()> {
    app.engine.begin_gesture(label);
    Ok(())
}

#[tauri::command]
async fn end_gesture(app: St<'_>, label: Option<String>) -> R<()> {
    let _ = label; // already sent with begin_gesture; this one is ignored
    app.engine.end_gesture();
    Ok(())
}

#[tauri::command]
async fn undo(app: St<'_>) -> R<StateDto> {
    app.engine.undo();
    Ok(app.engine.state())
}

#[tauri::command]
async fn redo(app: St<'_>) -> R<StateDto> {
    app.engine.redo();
    Ok(app.engine.state())
}

#[tauri::command]
async fn fx_catalog() -> R<wave_engine::catalog::Catalog> {
    Ok(wave_engine::catalog::catalog())
}

// ---------------------------------------------------------------- transport & telemetry

#[tauri::command]
async fn transport_play(app: St<'_>, from_beat: f64) -> R<()> {
    app.engine.play(from_beat);
    Ok(())
}

#[tauri::command]
async fn transport_stop(app: St<'_>) -> R<()> {
    let a = app.inner().clone();
    let (written, st) = tauri::async_runtime::spawn_blocking(move || {
        // the transport stops even when the take could not be written: the input is
        // released either way, and only then is the write failure reported
        let written = a.engine.stop();
        let t = a.engine.state().transport;
        (written, (!t.rec && !t.monitor).then(|| a.audio.set_input(false)))
    })
    .await
    .map_err(es)?;
    if let Some(st) = st {
        *app.status.lock() = st;
    }
    written.map(|_| ()).map_err(es)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // one optional argument per transport setting
async fn transport_set(
    app: St<'_>,
    metro: Option<bool>,
    count_in: Option<bool>,
    rec: Option<bool>,
    monitor: Option<bool>,
    start_beat: Option<f64>,
    rec_audio: Option<bool>,
    rec_notes: Option<bool>,
    rec_quantize: Option<f64>,
    rec_automation: Option<bool>,
    rec_auto_latch: Option<bool>,
) -> R<wave_engine::TransportDto> {
    let e = app.engine.clone();
    let t = tauri::async_runtime::spawn_blocking(move || {
        if let Some(b) = start_beat {
            e.set_start(b);
        }
        if rec_audio.is_some() || rec_notes.is_some() || rec_automation.is_some() || rec_auto_latch.is_some() {
            e.set_rec_filter(rec_audio, rec_notes, rec_automation, rec_auto_latch);
        }
        if let Some(q) = rec_quantize {
            e.set_rec_quantize(q);
        }
        e.set_transport(metro, count_in, rec, monitor)
    })
    .await
    .map_err(es)?;
    // the mic is opened only while recording or monitoring is on (Bluetooth headphones
    // drop to the low-quality headset profile whenever a mic stream is open). It opens and
    // closes without touching the output, so a punch-in keeps the song playing; closing
    // still waits for the transport to stop (a punch-out may be followed by another punch-in).
    // (notes-only recording needs no mic)
    if rec.is_some() || monitor.is_some() || rec_audio.is_some() {
        let need = t.rec && t.rec_audio || t.monitor;
        if need || !t.playing {
            let a = app.inner().clone();
            let st = tauri::async_runtime::spawn_blocking(move || a.audio.set_input(need)).await.map_err(es)?;
            *app.status.lock() = st;
        }
    }
    Ok(t)
}

#[tauri::command]
async fn telemetry_subscribe(app: St<'_>, channel: Channel<InvokeResponseBody>) -> R<()> {
    app.engine.set_frame_sink(Some(Box::new(move |bytes| {
        let _ = channel.send(InvokeResponseBody::Raw(bytes));
    })));
    Ok(())
}

#[tauri::command]
async fn watch_fx(app: St<'_>, ids: Vec<u64>) -> R<()> {
    app.engine.watch_fx(&ids);
    Ok(())
}

// ---------------------------------------------------------------- audio sources

#[tauri::command]
async fn import_audio(
    app: St<'_>,
    paths: Vec<String>,
    track: Option<u32>,
    beat: Option<f64>,
    step: Option<bool>,
    fit: Option<bool>,
) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        actions::import(
            &*a,
            &json!({ "paths": paths, "track": track, "beat": beat, "step": step.unwrap_or(true), "fit": fit.unwrap_or(false) }),
        )
    })
    .await
    .map_err(es)?
}

/// Candidate slice points of a source: [pos, strength] f32 pairs (see `slices::onsets`).
#[tauri::command]
async fn source_onsets(app: St<'_>, id: u64) -> R<Response> {
    let e = app.engine.clone();
    let o = tauri::async_runtime::spawn_blocking(move || e.source_onsets(id)).await.map_err(es)?.ok_or("no such source")?;
    let mut b = Vec::with_capacity(o.len() * 8);
    for x in o {
        b.extend_from_slice(&x.pos.to_le_bytes());
        b.extend_from_slice(&x.strength.to_le_bytes());
    }
    Ok(Response::new(b))
}

/// Waveform detail finer than the 100/s overview: one tile of [min,max] pairs (`Audio::wave_tile`).
#[tauri::command]
async fn source_wave_tile(app: St<'_>, id: u64, norm: bool, rev: bool, level: u32, tile: usize) -> R<Response> {
    let e = app.engine.clone();
    let p = tauri::async_runtime::spawn_blocking(move || e.source_wave_tile(id, norm, rev, level, tile))
        .await
        .map_err(es)?
        .ok_or("no such source")?;
    let mut b = Vec::with_capacity(p.len() * 4);
    for x in p {
        b.extend_from_slice(&x.to_le_bytes());
    }
    Ok(Response::new(b))
}

#[tauri::command]
async fn source_peaks(app: St<'_>, id: u64, norm: Option<bool>, rev: Option<bool>) -> R<Response> {
    let p = app.engine.source_peaks(id, norm.unwrap_or(false), rev.unwrap_or(false)).ok_or("no such source")?;
    let mut b = Vec::with_capacity(p.len() * 4);
    for x in p {
        b.extend_from_slice(&x.to_le_bytes());
    }
    Ok(Response::new(b))
}

#[tauri::command]
async fn pitch_analyze(app: St<'_>, clip_id: u64) -> R<std::sync::Arc<wave_engine::pitch::PitchAnalysis>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::pitch_analysis(&*a, clip_id)).await.map_err(es)?
}

#[tauri::command]
async fn melody_channels(app: St<'_>, clip_id: u64) -> R<Value> {
    let e = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || crate::actions::melody_channels(&e, clip_id)).await.map_err(es)?
}

#[tauri::command]
async fn melody_reference(app: St<'_>, clip_id: u64, channel: u64, span: Option<[f64; 2]>) -> R<Value> {
    let e = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || crate::actions::melody_reference(&e, clip_id, channel, span)).await.map_err(es)?
}

#[tauri::command]
async fn pitch_target(
    app: St<'_>,
    clip_id: u64,
    reference: Option<wave_engine::RefTune>,
) -> R<std::sync::Arc<wave_engine::reference::PitchTarget>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::pitch_target(&*a, clip_id, reference)).await.map_err(es)?
}

#[tauri::command]
async fn f0_model_status(app: St<'_>) -> R<models::ModelStatus> {
    Ok(models::status(&app.engine, app.model_error.lock().clone()))
}

#[tauri::command]
async fn f0_model_install(app: St<'_>, handle: AppHandle) -> R<models::ModelStatus> {
    let a = app.inner().clone();
    let h = handle.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        // progress streams as model-progress events; a failure is announced the same way
        actions::f0_model_install(&*a, &|done, total| {
            let _ = h.emit("model-progress", json!({ "id": "rmvpe", "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    if let Err(e) = &res {
        let _ = handle.emit("model-progress", json!({ "id": "rmvpe", "done": 0, "total": 0, "error": e }));
    }
    res
}

#[tauri::command]
async fn note_model_status(app: St<'_>) -> R<models::ModelStatus> {
    Ok(models::note_status(&app.engine))
}

#[tauri::command]
async fn note_model_install(app: St<'_>, handle: AppHandle) -> R<models::ModelStatus> {
    let a = app.inner().clone();
    let h = handle.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        models::note_install(&a.engine, |done, total| {
            let _ = h.emit("model-progress", json!({ "id": wave_game::MODEL_ID, "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    if let Err(e) = &res {
        let _ = handle.emit("model-progress", json!({ "id": wave_game::MODEL_ID, "done": 0, "total": 0, "error": e }));
    }
    res
}

/// The key the song sounds in now and whether to suggest it (`wave_engine::project_key`).
#[tauri::command]
async fn project_key(app: St<'_>) -> R<wave_engine::project_key::ProjectKey> {
    let e = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || e.project_key()).await.map_err(es)
}

#[tauri::command]
async fn music_analyze(app: St<'_>, clip_id: Option<u64>, exclude_fx: Option<u64>) -> R<wave_engine::music::MusicAnalysis> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::music_analysis(&*a, clip_id, exclude_fx)).await.map_err(es)?
}

/// "Auto wokal": measures a vocal clip (and the beat's key) and returns the calibrated
/// insert chain for its track. Read-only: the UI applies the chain with `apply_ops`.
/// `bake_rider: true`: the rider is left out of `chain` and returned as `riderBake`, for
/// `bake_rider` (then the chain goes on the insert with no live look-ahead delay).
#[tauri::command]
async fn auto_vocal_plan(
    app: St<'_>,
    clip_id: u64,
    beat_clip_id: Option<u64>,
    style: Option<wave_engine::autovocal::Style>,
    bake_rider: Option<bool>,
) -> R<wave_engine::autovocal::AutoVocalPlan> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        actions::vocal_plan(&*a, clip_id, beat_clip_id, style.unwrap_or_default(), bake_rider.unwrap_or(false))
    })
    .await
    .map_err(es)?
}

/// Renders the Vocal Rider (`params`, e.g. a plan's `riderBake.params`) into an audio clip's
/// audio as a new source and swaps the clip onto it (one undo step; the original source stays).
#[tauri::command]
async fn bake_rider(app: St<'_>, clip_id: u64, params: std::collections::BTreeMap<String, f64>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::bake_rider(&*a, clip_id, &params, None)).await.map_err(es)?
}

/// The pattern clip's lyrics baked into a sung vocal (DiffSinger) — see [`actions::render_voice`].
/// `if_revision` refuses a stale bake before the render.
#[tauri::command]
async fn render_voice(app: St<'_>, clip_id: u64, bank: Option<String>, language: Option<String>, if_revision: Option<u64>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::render_voice(&*a, clip_id, bank.as_deref(), language.as_deref(), if_revision))
        .await
        .map_err(es)?
}

/// The installed voicebanks and the g2p pack's state (the bake menu's truth).
#[tauri::command]
async fn voice_banks(app: St<'_>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::voice_banks(&*a)).await.map_err(es)?
}

/// Downloads and installs a curated voicebank (and the g2p pack when it is
/// missing) — see [`actions::voice_bank_install`]. Progress streams as
/// `voice-progress {name, done, total}` events; a failure is announced the
/// same way.
#[tauri::command]
async fn voice_bank_install(app: St<'_>, handle: AppHandle, name: String) -> R<Value> {
    let a = app.inner().clone();
    let h = handle.clone();
    let tag = name.clone();
    let emit_name = name.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        actions::voice_bank_install(&*a, &name, &|done, total| {
            let _ = h.emit("voice-progress", json!({ "name": emit_name, "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    if let Err(e) = &res {
        let _ = handle.emit("voice-progress", json!({ "name": tag, "done": 0, "total": 0, "error": e }));
    }
    res
}

/// Downloads the g2p pack alone (for an already-installed bank) — the same
/// `voice-progress` events.
#[tauri::command]
async fn voice_g2p_install(app: St<'_>, handle: AppHandle) -> R<Value> {
    let a = app.inner().clone();
    let h = handle.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        actions::voice_g2p_install(&*a, &|done, total| {
            let _ = h.emit("voice-progress", json!({ "name": "g2p", "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    if let Err(e) = &res {
        let _ = handle.emit("voice-progress", json!({ "name": "g2p", "done": 0, "total": 0, "error": e }));
    }
    res
}

/// "Auto wokal" as one command — the whole journey `synkopa auto-vocal` runs
/// ([`actions::auto_vocal`]): measure the clip, bake the rider unless already baked or
/// `noBake`, put the calibrated chain on its insert. `label` names the chain's undo step.
/// Progress arrives as `auto-vocal` `{clipId, stage}` events ("plan", "bake", "chain").
#[tauri::command]
async fn auto_vocal(
    app: St<'_>,
    handle: AppHandle,
    clip_id: u64,
    beat_clip_id: Option<u64>,
    style: Option<wave_engine::autovocal::Style>,
    no_bake: Option<bool>,
    label: Option<String>,
) -> R<Value> {
    let a = app.inner().clone();
    let h = handle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |stage: &str| {
            let _ = h.emit("auto-vocal", json!({ "clipId": clip_id, "stage": stage }));
        };
        actions::auto_vocal(
            &*a,
            clip_id,
            beat_clip_id,
            style.unwrap_or_default(),
            no_bake.unwrap_or(false),
            None,
            label.as_deref(),
            &progress,
        )
    })
    .await
    .map_err(es)?
}

/// The Master's whole-song listen ([`actions::master_listen`]): renders what reaches the
/// effect, measures it and sets the effect (one undo step). Progress arrives as
/// `master-listen` `{fxId, progress}` events (0..1); `master_listen_cancel` stops it.
#[tauri::command]
async fn master_listen(app: St<'_>, handle: AppHandle, fx_id: u64, target: Option<usize>, label: Option<String>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut last = -1.0f32;
        let mut progress = |p: f32| {
            // a few dozen events per listen, not one per block
            if p - last >= 0.02 || p >= 1.0 {
                last = p;
                let _ = handle.emit("master-listen", json!({ "fxId": fx_id, "progress": p }));
            }
        };
        actions::master_listen(&*a, fx_id, target, None, label.as_deref(), &mut progress)
    })
    .await
    .map_err(es)?
}

/// Stops a running Master listen (it returns `cancelled` and changes nothing).
#[tauri::command]
fn master_listen_cancel() {
    actions::MASTER_LISTEN_CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[tauri::command]
async fn clip_peaks(app: St<'_>, clip_id: u64) -> R<Response> {
    let e = app.engine.clone();
    let p = tauri::async_runtime::spawn_blocking(move || e.clip_peaks(clip_id)).await.map_err(es)?.ok_or("no such clip")?;
    let mut b = Vec::with_capacity(p.len() * 4);
    for x in p {
        b.extend_from_slice(&x.to_le_bytes());
    }
    Ok(Response::new(b))
}

#[tauri::command]
async fn trim_clip(app: St<'_>, clip_id: u64) -> R<Value> {
    let e = app.engine.clone();
    let id = tauri::async_runtime::spawn_blocking(move || e.trim_clip(clip_id)).await.map_err(es)?.map_err(es)?;
    Ok(json!({ "sourceId": id }))
}

/// "Sidechain to ▸" as one command — the same action `synkopa sidechain` runs
/// ([`actions::sidechain`]): with `fx_id`, that Compressor listens to `from` (`off`: back to
/// its own input); with `from`/`to`, the target's first free Compressor is keyed or a ducking
/// one is added. `label` names the undo step; the engine validates every key.
#[tauri::command]
async fn sidechain(
    app: St<'_>,
    fx_id: Option<u64>,
    from: Option<u64>,
    to: Option<u64>,
    off: Option<bool>,
    if_revision: Option<u64>,
    label: Option<String>,
) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        actions::sidechain(&*a, fx_id, from, to, off.unwrap_or(false), if_revision, label.as_deref())
    })
    .await
    .map_err(es)?
}

/// Mix assistant (`mix_assist.rs`): the switch, collisions, the fix (on request), ignoring a pair.
/// The undo label rides in `args.label`.
#[tauri::command]
async fn mix_assist(app: St<'_>, cmd: String, args: Value) -> R<Value> {
    if !mix_assist::COMMANDS.contains(&cmd.as_str()) {
        return Err(format!("not a mix assistant command: {cmd}"));
    }
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::control(&*a, &cmd, &args, None, None)).await.map_err(es)?
}

/// FX chain presets (`fx_chains.rs`): list, save, load onto an insert, rename, delete.
#[tauri::command]
async fn fx_chain(app: St<'_>, cmd: String, args: Value) -> R<Value> {
    if !fx_chains::COMMANDS.contains(&cmd.as_str()) {
        return Err(format!("not an FX chain command: {cmd}"));
    }
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::control(&*a, &cmd, &args, None, None)).await.map_err(es)?
}

/// `midi_inspect` / `midi_import` / `midi_export` (`midi_actions.rs`), off the UI thread.
#[tauri::command]
async fn midi(app: St<'_>, cmd: String, args: Value) -> R<Value> {
    if !midi_actions::COMMANDS.contains(&cmd.as_str()) {
        return Err(format!("not a MIDI command: {cmd}"));
    }
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::control(&*a, &cmd, &args, None, None)).await.map_err(es)?
}

/// `musicxml_inspect` / `musicxml_import` / `musicxml_export` (`score_actions.rs`), off the UI thread.
#[tauri::command]
async fn musicxml(app: St<'_>, cmd: String, args: Value) -> R<Value> {
    if !score_actions::COMMANDS.contains(&cmd.as_str()) {
        return Err(format!("not a MusicXML command: {cmd}"));
    }
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::control(&*a, &cmd, &args, None, None)).await.map_err(es)?
}

#[tauri::command]
async fn missing_sources(app: St<'_>) -> R<Value> {
    Ok(actions::missing(app.inner().as_ref()))
}

#[tauri::command]
async fn relink_sources(app: St<'_>, args: Value) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::relink(&*a, &args)).await.map_err(es)?
}

#[tauri::command]
async fn relink_search(app: St<'_>, args: Value) -> R<Value> {
    let a = app.inner().clone();
    let folder = args.get("folder").and_then(Value::as_str).ok_or("`folder` is required")?.to_string();
    tauri::async_runtime::spawn_blocking(move || actions::relink(&*a, &json!({ "folder": folder }))).await.map_err(es)?
}

#[tauri::command]
async fn clip_sample(app: St<'_>, clip_id: u64) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::clip_sample(&*a, clip_id)).await.map_err(es)?
}

#[tauri::command]
async fn make_unique(app: St<'_>, clip_ids: Vec<u64>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::make_unique(&*a, &clip_ids)).await.map_err(es)?
}

#[tauri::command]
async fn flatten_comp(app: St<'_>, clip_id: u64) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::flatten_comp(&*a, clip_id)).await.map_err(es)?
}

/// FL's *Export in place*: the selected clips (or, with `range`, the part of the arrangement in
/// that time selection) rendered to one audio clip on a new track below them (originals muted,
/// one undo step). Off the IPC thread; `export_cancel` stops it.
#[tauri::command]
async fn export_in_place(app: St<'_>, clip_ids: Vec<u64>, range: Option<(f64, f64)>) -> R<Value> {
    app.export_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    // the shared action waits for the piano; a cancelled bounce comes back as ERR_CANCELLED
    let r = tauri::async_runtime::spawn_blocking(move || actions::export_in_place(&*a, &clip_ids, range, &a.export_cancel, &mut |_| {}))
        .await
        .map_err(es)?;
    match r {
        Ok(v) => Ok(v),
        Err(e) if e == wave_engine::errors::ERR_CANCELLED => Ok(json!({ "cancelled": true })),
        Err(e) => Err(e),
    }
}

#[tauri::command]
async fn chords_model_status() -> R<chords_actions::ChordModelStatus> {
    Ok(chords_actions::status())
}

/// Downloads the chord model (`model-progress` with id "chordmini").
#[tauri::command]
async fn chords_model_install(handle: AppHandle) -> R<chords_actions::ChordModelStatus> {
    let h = handle.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        models::fetch(&chords_actions::download(), None, |done, total| {
            let _ = h.emit("model-progress", json!({ "id": wave_chords::MODEL_ID, "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    match res {
        Ok(()) => Ok(chords_actions::status()),
        Err(e) => {
            let _ = handle.emit("model-progress", json!({ "id": wave_chords::MODEL_ID, "done": 0, "total": 0, "error": e }));
            Err(e)
        }
    }
}

/// The chords of an audio clip, off the IPC thread (the first analysis of a source takes a second or two).
#[tauri::command]
async fn chords_analyze(app: St<'_>, handle: AppHandle, clip_id: u64, detail: Option<String>, structure: Option<bool>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let d = chords_actions::detail_arg(&json!({ "detail": detail }))?;
        if a.engine.chord_backend().is_some() || wave_chords::model_path().is_file() {
            let a = a.clone();
            drop(tauri::async_runtime::spawn_blocking(move || keys::warm_audition_piano(&a)));
        }
        let progress = |stage: &'static str, frac| {
            let _ = handle.emit("structure-progress", json!({ "clipId": clip_id, "stage": stage, "frac": frac }));
            true
        };
        chords_actions::analyze(&a.engine, clip_id, d, structure.unwrap_or(false), &progress).map(|a| json!(a))
    })
    .await
    .map_err(es)?
}

/// The Chords effect's timeline, off the IPC thread (an audio source's first analysis takes a second or two).
#[tauri::command]
async fn chords_insert(app: St<'_>, fx_id: Option<u64>, insert_id: Option<u64>, detail: Option<String>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        chords_actions::insert_chords(&a.engine, &json!({ "fxId": fx_id, "insertId": insert_id, "detail": detail })).map(|c| json!(c))
    })
    .await
    .map_err(es)?
}

/// Cancels a structure analysis by clip id, or the model download when omitted.
#[tauri::command]
fn structure_cancel(clip_id: Option<u64>) {
    structure_actions::cancel(clip_id);
}

#[tauri::command]
async fn structure_model() -> R<structure_actions::StructureModelStatus> {
    Ok(structure_actions::status())
}

#[tauri::command]
async fn structure_model_install(handle: AppHandle) -> R<structure_actions::StructureModelStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let result = structure_actions::install(|done, total| {
            let _ = handle.emit("model-progress", json!({ "id": wave_structure::MODEL_ID, "done": done, "total": total }));
        });
        if let Err(error) = &result {
            if error == wave_engine::errors::ERR_CANCELLED {
                return result;
            }
            let _ = handle.emit("model-progress", json!({ "id": wave_structure::MODEL_ID, "done": 0, "total": 0, "error": error }));
        }
        result
    })
    .await
    .map_err(es)?
}

/// "Send to piano roll": see `chords_actions::to_pattern`.
#[tauri::command]
async fn chords_to_pattern(app: St<'_>, args: Value) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || chords_actions::to_pattern(&*a, &args, None)).await.map_err(es)?
}

#[tauri::command]
async fn chords_audition(app: St<'_>, args: Value) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::control(&*a, "chords_audition", &args, None, None)).await.map_err(es)?
}

#[tauri::command]
fn sketch_open(app: St<'_>, id: String) -> R<Value> {
    sketchpad::open(&**app, id, sketchpad::bundled(&app))
}
#[tauri::command]
fn sketch_close(app: St<'_>, id: String) {
    sketchpad::close(&**app, &id);
}
#[tauri::command]
fn sketch_cancel(id: String) {
    sketchpad::cancel(&id);
}
#[tauri::command]
async fn variation_choices(app: St<'_>) -> R<Value> {
    let gpu = sketchpad::packaged_gpu(&app);
    tauri::async_runtime::spawn_blocking(move || sketchpad::variation_choices(gpu.as_deref())).await.map_err(es)
}
#[tauri::command]
async fn download_variation_model(handle: AppHandle, id: String) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        sketchpad::download_variation_model(&id, |done, total| {
            let _ = handle.emit("variation-download-progress", serde_json::json!({"id":id,"done":done,"total":total}));
        })
    })
    .await
    .map_err(es)?
}
#[tauri::command]
fn cancel_variation_download() {
    sketchpad::cancel_variation_download();
}
#[tauri::command]
async fn sketch_vary_source(app: St<'_>, id: String, clip_id: u64, from: f64, to: f64) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || sketchpad::vary_source(&*a, &id, clip_id, from, to)).await.map_err(es)?
}
#[tauri::command]
async fn sketch_vary(app: St<'_>, id: String, direction: String, options: Option<wave_loop_sketchpad::RepaintOptions>) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        use actions::Host;
        sketchpad::vary(&id, &direction, &options.unwrap_or_default(), a.variation_gpu().as_deref())
    })
    .await
    .map_err(es)?
}
#[tauri::command]
async fn sketch_vary_audition(app: St<'_>, id: String, index: Option<usize>) -> R<()> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || sketchpad::vary_audition(&*a, &id, index)).await.map_err(es)?
}
#[tauri::command]
async fn sketch_vary_replace(app: St<'_>, id: String, index: usize) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || sketchpad::vary_replace(&*a, &id, index)).await.map_err(es)?
}
#[tauri::command]
async fn sketch_generate(id: String, request: wave_loop_sketchpad::Request) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || sketchpad::generate(&id, request)).await.map_err(es)?
}
#[tauri::command]
async fn sketch_install(app: St<'_>, handle: AppHandle, id: String) -> R<()> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        sketchpad::install(sketchpad::bundled(&a), &id, |done, total| {
            let _ = handle.emit("sketch-install-progress", serde_json::json!({"id":id,"done":done,"total":total}));
        })
    })
    .await
    .map_err(es)?
}
#[tauri::command]
async fn sketch_slip(id: String, index: usize, start: usize) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || sketchpad::slip(&id, index, start)).await.map_err(es)?
}
#[tauri::command]
async fn sketch_audition(app: St<'_>, id: String, index: Option<usize>, anchor: Option<f64>) -> R<()> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || sketchpad::audition(&*a, &id, index, anchor)).await.map_err(es)?
}
#[tauri::command]
async fn sketch_place(app: St<'_>, id: String, index: usize, track: u32, beat: f64) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || sketchpad::place(&*a, &id, index, track, beat)).await.map_err(es)?
}

/// Convert to MIDI (preview or convert): see `audio_midi_actions::audio_to_midi`.
#[tauri::command]
async fn audio_to_midi(app: St<'_>, args: Value) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || audio_midi_actions::audio_to_midi(&*a, &args, None)).await.map_err(es)?
}

#[tauri::command]
async fn stems_model_status() -> R<stems_actions::StemModelStatus> {
    Ok(stems_actions::status())
}

/// Downloads the stem model (`model-progress` with id "htdemucs"); `stems_cancel` stops it.
#[tauri::command]
async fn stems_model_install(app: St<'_>, handle: AppHandle) -> R<Value> {
    app.stems_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    let h = handle.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        models::fetch(&stems_actions::download(), Some(&a.stems_cancel), |done, total| {
            let _ = h.emit("model-progress", json!({ "id": wave_stems::MODEL_ID, "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    match res {
        Ok(()) => Ok(json!(stems_actions::status())),
        Err(e) if e == models::DOWNLOAD_CANCELLED => Ok(json!({ "cancelled": true })),
        Err(e) => {
            let _ = handle.emit("model-progress", json!({ "id": wave_stems::MODEL_ID, "done": 0, "total": 0, "error": e }));
            Err(e)
        }
    }
}

/// "Extract stems" on an audio clip, off the IPC thread: `stems-progress {clipId, stage, frac}`
/// as it goes, `{cancelled: true}` after `stems_cancel`. See `stems_actions::extract`.
#[tauri::command]
async fn extract_stems(app: St<'_>, handle: AppHandle, clip_id: u64, stems: Vec<String>) -> R<Value> {
    app.stems_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        // throttled: the separator reports once per 5.85 s segment, the other stages once
        let progress = |stage: &'static str, frac: f64| {
            let _ = handle.emit("stems-progress", json!({ "clipId": clip_id, "stage": stage, "frac": frac }));
        };
        match stems_actions::extract(&a.engine, clip_id, &stems, &a.stems_cancel, &progress)? {
            Some(p) => Ok(stems_actions::placed_json(&p, a.engine.revision())),
            None => Ok(json!({ "cancelled": true })),
        }
    })
    .await
    .map_err(es)?
}

#[tauri::command]
async fn stems_cancel(app: St<'_>) -> R<()> {
    app.stems_cancel.store(true, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
async fn cleanup_model_status() -> R<cleanup_actions::CleanupModelStatus> {
    Ok(cleanup_actions::model_status())
}

/// Downloads the DeepFilterNet3 speech denoising model (`model-progress` with id `deepfilternet3`).
#[tauri::command]
async fn cleanup_model_install(app: St<'_>, handle: AppHandle) -> R<Value> {
    app.cleanup_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    let h = handle.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        cleanup_actions::install_model(Some(&a.cleanup_cancel), |done, total| {
            let _ = h.emit("model-progress", json!({ "id": wave_cleanup::dfn::MODEL_ID, "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    match res {
        Ok(()) => Ok(json!(cleanup_actions::model_status())),
        Err(e) if e == models::DOWNLOAD_CANCELLED => Ok(json!({ "cancelled": true })),
        Err(e) => {
            let _ = handle.emit("model-progress", json!({ "id": wave_cleanup::dfn::MODEL_ID, "done": 0, "total": 0, "error": e }));
            Err(e)
        }
    }
}

#[tauri::command]
async fn cleanup_analyze(app: St<'_>, clip_id: u64) -> R<cleanup_actions::CleanupAnalysisDto> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || cleanup_actions::analyze(&a.engine, clip_id)).await.map_err(es)?
}

#[tauri::command]
async fn cleanup_preview(
    app: St<'_>,
    handle: AppHandle,
    clip_id: u64,
    settings: cleanup_actions::CleanupSettingsDto,
    which: String,
    from_s: Option<f64>,
) -> R<Value> {
    app.cleanup_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |stage: &'static str, frac: f64| {
            let _ = handle.emit("cleanup-progress", json!({ "clipId": clip_id, "stage": stage, "frac": frac }));
        };
        let played = cleanup_actions::preview(&a.engine, clip_id, &settings, &which, from_s, &a.cleanup_cancel, &progress)?;
        Ok(json!({ "cancelled": !played }))
    })
    .await
    .map_err(es)?
}

#[tauri::command]
async fn cleanup_apply(app: St<'_>, handle: AppHandle, clip_id: u64, settings: cleanup_actions::CleanupSettingsDto) -> R<Value> {
    app.cleanup_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |stage: &'static str, frac: f64| {
            let _ = handle.emit("cleanup-progress", json!({ "clipId": clip_id, "stage": stage, "frac": frac }));
        };
        match cleanup_actions::apply(&a.engine, clip_id, &settings, &a.cleanup_cancel, &progress)? {
            Some(applied) => Ok(cleanup_actions::applied_json(&applied, a.engine.revision())),
            None => Ok(json!({ "cancelled": true })),
        }
    })
    .await
    .map_err(es)?
}

#[tauri::command]
async fn cleanup_cancel(app: St<'_>) -> R<()> {
    app.cleanup_cancel.store(true, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
async fn comp_audition(app: St<'_>, comp_id: u64, take_id: Option<u64>) -> R<()> {
    app.engine.audition(comp_id, take_id).map_err(es)
}

#[tauri::command]
async fn preview_clip(app: St<'_>, clip_id: u64, from: Option<f64>) -> R<()> {
    let e = app.engine.clone();
    // a start inside the clip may render its pitch edits first: off the IPC thread
    tauri::async_runtime::spawn_blocking(move || e.preview_clip(clip_id, from)).await.map_err(es)?.map_err(es)
}

/// The sample editor's keyboard on an audio clip: its sample at `key` (see `Engine::preview_clip_key`).
#[tauri::command]
async fn preview_clip_key(app: St<'_>, clip_id: u64, key: u8, vel: Option<f32>) -> R<()> {
    let e = app.engine.clone();
    // the clip's pitch edits may render first: off the IPC thread
    tauri::async_runtime::spawn_blocking(move || e.preview_clip_key(clip_id, key, vel.unwrap_or(0.8))).await.map_err(es)?.map_err(es)
}

#[tauri::command]
async fn preview_file(app: St<'_>, path: String) -> R<wave_engine::PreviewWave> {
    let e = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || e.preview_file(&PathBuf::from(path))).await.map_err(es)?.map_err(es)
}

#[tauri::command]
async fn preview_synth_preset(app: St<'_>, ch: u64, name: String) -> R<()> {
    let e = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || e.preview_synth_preset(ch, &name)).await.map_err(es)
}

#[tauri::command]
async fn preview_source(app: St<'_>, id: u64, from: Option<f64>, to: Option<f64>) -> R<wave_engine::PreviewWave> {
    app.engine.preview_source_span(id, from.zip(to)).map_err(es)
}

/// A second Stop: cut every tail still ringing (voices, effect tails, the preview).
#[tauri::command]
async fn transport_silence(app: St<'_>) -> R<()> {
    app.engine.silence();
    Ok(())
}

#[tauri::command]
async fn note_audition(app: St<'_>, ch: u64, key: Option<u8>, vel: Option<f32>, pattern: Option<u64>) -> R<()> {
    app.engine.note_audition(ch, key, vel.unwrap_or(0.8), pattern).map_err(es)
}

/// Computer keyboard as a piano: key down / up on a Channel Rack channel.
/// Handle these IPC calls in order, including when a plugin window releases keys on blur.
#[tauri::command]
fn typing_note(app: St<'_>, ch: u64, key: u8, vel: Option<f32>, on: bool) -> R<()> {
    app.engine.typing_note(ch, key, vel.unwrap_or(0.8), on);
    Ok(())
}

#[tauri::command]
async fn pattern_play(app: St<'_>, pattern: Option<u64>, from: Option<f64>, range: Option<(f64, f64)>) -> R<()> {
    app.engine.pattern_play(pattern, from.unwrap_or(0.0), range).map_err(es)
}

#[tauri::command]
async fn pattern_loop(app: St<'_>, range: Option<(f64, f64)>) -> R<()> {
    app.engine.pattern_loop(range).map_err(es)
}

#[tauri::command]
async fn preview_stop(app: St<'_>, token: Option<u64>) -> R<()> {
    actions::preview_stop(&**app, token);
    Ok(())
}

// ---------------------------------------------------------------- audio device

#[tauri::command]
async fn audio_hosts() -> R<Vec<wave_audio_io::HostInfo>> {
    Ok(wave_audio_io::hosts())
}

#[tauri::command]
async fn audio_devices(host: String) -> R<wave_audio_io::DeviceList> {
    tauri::async_runtime::spawn_blocking(move || wave_audio_io::devices(&host)).await.map_err(es)
}

#[tauri::command]
async fn audio_get_config(app: St<'_>) -> R<AudioStatus> {
    Ok(app.audio_status())
}

#[tauri::command]
async fn audio_set_config(app: St<'_>, mut config: AudioConfig) -> R<AudioStatus> {
    let a = app.inner().clone();
    let st = tauri::async_runtime::spawn_blocking(move || {
        // one device change at a time, saved in the order applied; the settings lock is not
        // held while the device opens (seconds on WASAPI during an unplug): everything else
        // that reads the settings must not wait for it
        let _one = a.audio_apply.lock();
        // a config sent without `recOffsetMs` keeps the calibration (a device change does
        // not lose it); changing only the offset does not restart the streams
        if config.rec_offset_ms.is_none() {
            config.rec_offset_ms = a.settings.lock().audio.rec_offset_ms;
        }
        let st = a.audio.start(config.clone());
        {
            let mut s = a.settings.lock();
            s.audio = config;
            s.save();
        }
        *a.status.lock() = st.clone();
        st
    })
    .await
    .map_err(es)?;
    Ok(st)
}

/// Measures the recording round trip with clicks played on the output and recorded back
/// (microphone at the speaker, or a loopback cable). Opens the input for the ~6 s it takes
/// and closes it again unless recording or monitoring needs it. The suggested offset is
/// what `recOffsetMs` should be; nothing is saved here.
#[tauri::command]
async fn audio_measure_latency(app: St<'_>) -> R<LatencyReport> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if a.engine.state().transport.playing {
            return Err("Stop playback before measuring the latency.".to_string());
        }
        *a.status.lock() = a.audio.set_input(true);
        let res = a.audio.measure_latency();
        let t = a.engine.state().transport;
        if !t.rec && !t.monitor {
            *a.status.lock() = a.audio.set_input(false);
        }
        res
    })
    .await
    .map_err(es)?
}

// ---------------------------------------------------------------- MIDI keyboard

/// The input ports the OS lists right now (rescanned on every call).
#[tauri::command]
async fn midi_list_devices(app: St<'_>) -> R<Vec<MidiDevice>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || a.midi.list()).await.map_err(es)
}

/// Chooses the keyboard (`None` = none) and opens it; the choice is saved and reopened at startup.
#[tauri::command]
async fn midi_select_device(app: St<'_>, id: Option<String>) -> R<MidiStatus> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = a.midi.select(id.as_deref(), None);
        let mut s = a.settings.lock();
        s.midi_device = st.selected.clone();
        s.save();
        st
    })
    .await
    .map_err(es)
}

#[tauri::command]
async fn midi_status(app: St<'_>) -> R<MidiStatus> {
    Ok(app.midi.status())
}

#[tauri::command]
async fn midi_get_transport(app: St<'_>) -> R<midi_transport::Config> {
    let config = app.settings.lock().midi_transport.clone();
    Ok(if config.validate().is_ok() { config } else { Default::default() })
}

#[tauri::command]
async fn midi_set_transport(app: St<'_>, config: midi_transport::Config) -> R<midi_transport::Config> {
    config.validate().map_err(es)?;
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut settings = a.settings.lock();
        let mut next = settings.clone();
        next.midi_transport = config.clone();
        next.try_save().map_err(es)?;
        *settings = next;
        a.midi.set_transport_config(config.clone());
        Ok(config)
    })
    .await
    .map_err(es)?
}

#[tauri::command]
async fn midi_transport_learn(app: St<'_>, token: Option<u32>) -> R<()> {
    if token.is_some() {
        CC_LEARN_ARMED.store(false, std::sync::atomic::Ordering::Relaxed);
    }
    app.midi.transport_learn(token);
    Ok(())
}

/// Plays every key at one velocity (`None` = the keyboard's own); saved and restored at startup.
#[tauri::command]
async fn midi_set_velocity(app: St<'_>, fixed: Option<u8>) -> R<MidiStatus> {
    // the settings lock is held across the live change and the save: two overlapping calls
    // apply and persist in the same order, so the saved value is the one that plays
    let mut s = app.settings.lock();
    let st = app.midi.set_fixed_velocity(fixed);
    s.midi_fixed_velocity = st.fixed_velocity;
    s.save();
    Ok(st)
}

/// Shapes the keyboard's own velocity (touch curve and output range); saved and restored at startup.
#[tauri::command]
async fn midi_set_velocity_curve(app: St<'_>, curve: VelocityCurve) -> R<MidiStatus> {
    // held across the live change and the save, as in `midi_set_velocity`
    let mut s = app.settings.lock();
    let st = app.midi.set_velocity_curve(curve);
    s.midi_velocity_curve = st.velocity_curve;
    s.save();
    Ok(st)
}

/// Which Channel Rack channel (instrument) the keyboard plays; `None` = the first pitched one.
#[tauri::command]
async fn midi_set_target(app: St<'_>, channel: Option<u64>) -> R<MidiStatus> {
    let st = app.midi.set_target(channel);
    app.engine.midi_configure(channel, st.connected.is_some());
    Ok(st)
}

/// The ports Settings ▸ Outputs lists plus which have transport sync on (the saved clock set).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiOutputs {
    devices: Vec<wave_midi_out::MidiDevice>,
    clock: Vec<String>,
}

#[tauri::command]
async fn midi_list_outputs(app: St<'_>) -> R<MidiOutputs> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || MidiOutputs {
        devices: a.midi_out.list(),
        clock: a.settings.lock().midi_clock_ports.clone(),
    })
    .await
    .map_err(es)
}

/// Which output ports transport sync goes out on (by exact name); saved and applied at once.
#[tauri::command]
async fn midi_set_clock_ports(app: St<'_>, names: Vec<String>) -> R<()> {
    app.midi_out.set_clock_ports(names.clone());
    app.midi_out.reconcile();
    {
        let mut s = app.settings.lock();
        s.midi_clock_ports = names;
        s.save();
    }
    Ok(())
}

/// Arms a learned CC binding's pickup anchor: the parameter's normalized value read by
/// the UI. A binding is inert on the audio thread until this arrives; the controller's
/// takeover then starts exactly where the parameter sits (FL's pickup, without jumping
/// the value). `since_revision` is the revision that value was read at: the anchor is
/// dropped once a project was opened or created after it.
/// The MIDI learn banner is up: controller moves are sent to the webview (`midi-cc`) only
/// while it is, so an unarmed app does no per-message UI work.
static CC_LEARN_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Arms or cancels the MIDI learn's controller listening (the UI's learn banner).
#[tauri::command]
async fn midi_learn_listen(app: St<'_>, on: bool) -> R<()> {
    if on {
        app.midi.transport_learn(None);
    }
    CC_LEARN_ARMED.store(on, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
async fn midi_arm_cc(app: St<'_>, cc: u8, anchor: f32, since_revision: Option<u64>) -> R<()> {
    app.engine.cc_learn_arm(cc, anchor, since_revision);
    Ok(())
}

// ---------------------------------------------------------------- library

#[tauri::command]
async fn library_list(app: St<'_>) -> R<Value> {
    Ok(json!({ "kits": library::kits(), "folders": app.settings.lock().folders }))
}

/// Synkopa Instruments: is the piano on this computer, and is it loaded?
#[tauri::command]
async fn keys_status(app: St<'_>) -> R<keys::KeysStatus> {
    Ok(keys::status(&app))
}

/// Synkopa Instruments: loads a missing or failed instrument again (the Keys window's Retry).
#[tauri::command]
async fn keys_retry(app: St<'_>, id: String) -> R<keys::KeysStatus> {
    keys::retry(app.inner(), &id);
    Ok(keys::status(&app))
}

#[tauri::command]
async fn library_install(app: St<'_>, handle: AppHandle, id: String) -> R<()> {
    let h = handle.clone();
    let kid = id.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        library::install(&kid, |done, total| {
            let _ = h.emit("library-progress", json!({ "id": kid, "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    if let Err(e) = &res {
        let _ = handle.emit("library-progress", json!({ "id": id, "done": 0, "total": 0, "error": e }));
    } else if wave_engine::keys::CATALOG.iter().any(|i| i.kit == id) {
        // an instrument just arrived: Keys channels that play it start playing
        keys::retry(app.inner(), &id);
    }
    res
}

#[tauri::command]
async fn library_files(kit: Option<String>, folder: Option<String>) -> R<library::Listing> {
    tauri::async_runtime::spawn_blocking(move || match (kit, folder) {
        (Some(k), _) => library::kit_files(&k),
        (None, Some(f)) => Ok(library::folder_files(&PathBuf::from(f))),
        _ => Err("pass `kit` or `folder`".to_string()),
    })
    .await
    .map_err(es)?
}

/// What library files are (loop or one-shot, tempo, key, fingerprint): the cached ones now,
/// the others as `library-analysis` events while the background analysis gets to them.
#[tauri::command]
async fn library_analyze(app: St<'_>, handle: AppHandle, paths: Vec<String>) -> R<Vec<sample_index::Analyzed>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        a.samples.request(
            &paths,
            Arc::new(move |b| {
                let _ = handle.emit("library-analysis", b);
            }),
        )
    })
    .await
    .map_err(es)
}

/// The `n` files among `among` that sound most like `path` (analysed ones only).
#[tauri::command]
async fn library_similar(app: St<'_>, path: String, among: Vec<String>, n: Option<usize>) -> R<Vec<Value>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        a.samples.similar(&path, &among, n.unwrap_or(30)).into_iter().map(|(p, d)| json!({ "path": p, "dist": d })).collect()
    })
    .await
    .map_err(es)
}

#[tauri::command]
async fn library_add_folder(app: St<'_>, handle: AppHandle) -> R<Vec<String>> {
    let picked = handle.dialog().file().blocking_pick_folder();
    let mut s = app.settings.lock();
    if let Some(p) = picked.and_then(|p| p.into_path().ok()) {
        let p = p.display().to_string();
        if !s.folders.contains(&p) {
            s.folders.push(p);
            s.save();
        }
    }
    Ok(s.folders.clone())
}

#[tauri::command]
async fn library_remove_folder(app: St<'_>, path: String) -> R<Vec<String>> {
    let mut s = app.settings.lock();
    s.folders.retain(|f| *f != path);
    s.save();
    Ok(s.folders.clone())
}

// ---------------------------------------------------------------- project files

struct ProjectOpenRequests(Mutex<Vec<String>>);

#[tauri::command]
fn take_project_open_requests(requests: State<'_, ProjectOpenRequests>) -> Vec<String> {
    std::mem::take(&mut *requests.0.lock())
}

#[tauri::command]
async fn project_new(app: St<'_>, demo: Option<bool>) -> R<StateDto> {
    // clear crash recovery only once the reset really happened: a refused reset (recording)
    // must keep the still-unsaved project's recovery copy, like open/save do
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        a.drafts.switch(&a.engine, None, || {
            opening_hold(&a, false, || {
                a.engine.new_project(if demo.unwrap_or(false) { Project::demo() } else { Project::empty() }).map_err(es)
            })
        })
    })
    .await
    .map_err(es)??;
    app.recovery.clear();
    Ok(app.engine.state())
}

/// Replace the open project (`open`) with or without its plugins: the hold changes as the old
/// project goes, so its plugins never see it; a failed open leaves the project still open with
/// the hold it had; a project opened without plugins then holds only its own plugins.
fn opening_hold<T>(a: &App, without_plugins: bool, open: impl FnOnce() -> R<T>) -> R<T> {
    let before = a.plugins.begin_open(without_plugins);
    let res = open();
    match &res {
        Err(_) => a.plugins.restore_hold(before),
        Ok(_) if without_plugins => a.plugins.hold_project(&a.engine.project()),
        Ok(_) => {}
    }
    res
}

/// `project_open`'s reply: the opened project's whole state (the UI replaces its own with it)
/// and the sources that could not be loaded.
fn open_reply(state: StateDto, warnings: Vec<String>) -> Value {
    json!({ "state": state, "warnings": warnings })
}

#[tauri::command]
async fn project_open(
    app: St<'_>,
    handle: AppHandle,
    path: Option<String>,
    if_revision: Option<u64>,
    draft_id: Option<String>,
    without_plugins: Option<bool>,
) -> R<Value> {
    let revision = if_revision.unwrap_or_else(|| app.engine.revision());
    if let Some(id) = draft_id {
        let a = app.inner().clone();
        let warnings = tauri::async_runtime::spawn_blocking(move || {
            a.drafts.switch(&a.engine, Some(&id), || opening_hold(&a, false, || a.drafts.open(&a.engine, &id, revision)))
        })
        .await
        .map_err(es)??;
        let Some(warnings) = warnings else { return Ok(json!({ "cancelled": true })) };
        app.recovery.clear();
        return Ok(open_reply(app.engine.state(), warnings));
    }
    let path = match path {
        Some(p) => Some(PathBuf::from(p)),
        None => handle
            .dialog()
            .file()
            .add_filter("Synkopa project", &["synkopa", "wave", "zip"])
            .blocking_pick_file()
            .and_then(|p| p.into_path().ok()),
    };
    let Some(path) = path else { return Ok(json!({ "cancelled": true })) };
    let a = app.inner().clone();
    // a shared project (.zip) is unpacked beside the archive; the project is the file inside
    let prepared = tauri::async_runtime::spawn_blocking(move || actions::prepare_project_file(&path)).await.map_err(es)??;
    let path = prepared.file.clone();
    let p2 = path.clone();
    let held = without_plugins.unwrap_or(false);
    let shown = path.display().to_string();
    let opened = tauri::async_runtime::spawn_blocking(move || {
        a.drafts.switch(&a.engine, None, || {
            opening_hold(&a, held, || {
                let guard = a.open_guard.opening(&shown);
                let res = a.engine.open_at_revision(&p2, Some(revision)).map_err(es);
                a.open_guard.opened(guard, res.is_ok());
                res
            })
        })
    })
    .await
    .map_err(es)
    .and_then(|r| r);
    // a ZIP's unpacked folder stays only when the project in it opened
    prepared.settle(matches!(opened, Ok(Some(_))));
    let warnings = opened?;
    let Some(warnings) = warnings else { return Ok(json!({ "cancelled": true })) };
    if app.open_guard.is_crashed(&path.display().to_string()) {
        app.open_guard.clear_crashed();
    }
    app.recovery.clear();
    let mut s = app.settings.lock();
    s.remember(&path.display().to_string());
    if held {
        // still the project that crashed: not reopened at the next start before it is saved
        s.last_project = None;
    }
    s.save();
    Ok(open_reply(app.engine.state(), warnings))
}

/// File → Open recent: the projects opened or saved lately, newest first, each with whether
/// the file is still there.
#[tauri::command]
async fn recent_projects(app: St<'_>) -> R<Value> {
    let list = app.settings.lock().recent.clone();
    let rows: Vec<Value> = list
        .iter()
        .map(|p| {
            let path = std::path::Path::new(p);
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
            let dir = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
            json!({ "path": p, "name": name, "dir": dir, "exists": path.is_file() })
        })
        .collect();
    Ok(json!(rows))
}

/// Takes a project off File → Open recent (`path` absent: clears the list).
#[tauri::command]
async fn recent_forget(app: St<'_>, path: Option<String>) -> R<()> {
    let mut s = app.settings.lock();
    s.forget(path.as_deref());
    s.save();
    Ok(())
}

#[tauri::command]
async fn project_save(app: St<'_>, handle: AppHandle, save_as: Option<bool>, version: Option<bool>) -> R<Value> {
    let cur = app.engine.state().path.map(PathBuf::from);
    let path = match (cur, save_as.unwrap_or(false)) {
        // save new version: the next free `Name_N` beside the current file; the project then continues there
        (Some(p), false) if version.unwrap_or(false) => Some(actions::next_version_path(&p, |q| q.exists())),
        (Some(p), false) => Some(p),
        (cur, _) => {
            // start from the project's own name and folder, not a fixed "Song"
            let mut dialog = handle.dialog().file().add_filter("Synkopa project", &["synkopa", "wave"]);
            let name = cur.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            dialog = dialog.set_file_name(name.unwrap_or_else(|| "Song.synkopa".into()));
            if let Some(dir) = cur.as_ref().and_then(|p| p.parent()).filter(|d| d.is_dir()) {
                dialog = dialog.set_directory(dir);
            }
            dialog.blocking_save_file().and_then(|p| p.into_path().ok())
        }
    };
    let Some(mut path) = path else { return Ok(json!({ "cancelled": true })) };
    if path.extension().is_none() {
        path.set_extension("synkopa");
    }
    let e = app.engine.clone();
    let p2 = path.clone();
    tauri::async_runtime::spawn_blocking(move || e.save(&p2)).await.map_err(es)?.map_err(es)?;
    app.recovery.clear();
    app.drafts.named();
    let mut s = app.settings.lock();
    s.remember(&path.display().to_string());
    s.save();
    Ok(json!({ "path": path.display().to_string() }))
}

#[tauri::command]
async fn project_export_zip(app: St<'_>, handle: AppHandle, if_revision: u64) -> R<Value> {
    let suggested = app
        .engine
        .state()
        .path
        .as_deref()
        .and_then(|p| PathBuf::from(p).file_stem().map(|s| format!("{}.zip", s.to_string_lossy())))
        .unwrap_or_else(|| "Song.zip".into());
    let path = handle.dialog().file().add_filter("ZIP", &["zip"]).set_file_name(suggested).blocking_save_file();
    let Some(path) = path.and_then(|p| p.into_path().ok()) else { return Ok(json!({ "cancelled": true })) };
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || actions::export_project_zip(&engine, &path, Some(if_revision))).await.map_err(es)?
}

/// Autosave tick for a project that was never saved: writes (or, once it has a file or
/// nothing to lose, removes) the crash-recovery copy. `true` when a copy was written.
#[tauri::command]
async fn recovery_write(app: St<'_>) -> R<bool> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || a.recovery.write(&a.engine)).await.map_err(es)?
}

#[tauri::command]
async fn draft_list(app: St<'_>) -> R<Vec<drafts::Draft>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || a.drafts.list().map_err(es)).await.map_err(es)?
}

#[tauri::command]
async fn draft_keep(app: St<'_>) -> R<()> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || a.drafts.keep(&a.engine)).await.map_err(es)?
}

#[tauri::command]
async fn template_list(app: St<'_>) -> R<Vec<templates::Template>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || a.templates.list().map_err(es)).await.map_err(es)?
}

/// Keep the current project as the named template (an existing one of that name is replaced).
#[tauri::command]
async fn template_save(app: St<'_>, name: String) -> R<()> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || a.templates.save(&a.engine, &name)).await.map_err(es)?
}

/// Open a template as a fresh unnamed project; replies like `project_new`. `if_revision` is
/// the revision the user approved in the UI: an edit that landed meanwhile refuses the open,
/// so the template cannot silently replace a project the user has not seen.
#[tauri::command]
async fn template_open(app: St<'_>, name: String, if_revision: Option<u64>) -> R<StateDto> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        a.drafts.switch(&a.engine, None, || {
            let revision = if_revision.unwrap_or_else(|| a.engine.revision());
            opening_hold(&a, false, || a.templates.open(&a.engine, &name, revision).map(|_| ()))
        })
    })
    .await
    .map_err(es)??;
    app.recovery.clear();
    Ok(app.engine.state())
}

/// Unsaved projects left behind by a Synkopa that crashed or was killed, newest first.
#[tauri::command]
async fn recovery_list(app: St<'_>) -> R<Vec<recovery::Orphan>> {
    Ok(app.recovery.orphans())
}

/// Opens a recovered project as an unsaved project; replies like `project_open`.
#[tauri::command]
async fn recovery_restore(app: St<'_>, id: String) -> R<Value> {
    let a = app.inner().clone();
    let warnings = tauri::async_runtime::spawn_blocking(move || {
        a.drafts.switch(&a.engine, None, || opening_hold(&a, false, || a.recovery.restore(&a.engine, &id)))
    })
    .await
    .map_err(es)??
    .unwrap_or_default();
    Ok(open_reply(app.engine.state(), warnings))
}

/// Deletes a recovered project the user does not want back.
#[tauri::command]
async fn recovery_discard(app: St<'_>, id: String) -> R<()> {
    app.recovery.discard(&id)
}

/// The beat range of an export: pattern `pattern` alone (PAT mode's export, FL Studio's), the
/// project loop (`use_loop`), or the song. A loop is needed to wrap the tail.
fn export_span(project: &Project, use_loop: bool, wrap: bool, pattern: Option<u64>) -> R<(f64, f64)> {
    if let Some(id) = pattern {
        if wrap {
            return Err("wrap tail is for a loop of the song, not a pattern export".into());
        }
        return Engine::pattern_range(project, id).ok_or_else(|| "that pattern no longer exists".into());
    }
    if wrap && (!use_loop || project.loop_range.is_none_or(|l| l.b <= l.a)) {
        return Err("select a loop to wrap its tail".into());
    }
    Ok(Engine::export_range(project, use_loop))
}

/// Pick an image for the video export's cover art (PNG/JPEG); `null` when dismissed.
#[tauri::command]
async fn pick_cover_art(handle: AppHandle) -> R<Option<String>> {
    Ok(handle
        .dialog()
        .file()
        .add_filter("Image", &["png", "jpg", "jpeg"])
        .blocking_pick_file()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.display().to_string()))
}

/// Render a visualizer video of the song, loop or pattern — spectrum bands, an oscilloscope and
/// optional cover art drawn from the mixdown, with the mix as the soundtrack — as WebM (default)
/// or MP4. Same range and tail options as `export_audio`. The ffmpeg binary comes from the PATH,
/// or is downloaded once into the app's Tools directory (progress emits the `download` stage).
/// The render runs off the UI thread; call `export_cancel` to abort before the file is finished.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_video(
    app: St<'_>,
    handle: AppHandle,
    use_loop: bool,
    pattern: Option<u64>,
    tail: f64,
    sample_rate: u32,
    container: Option<String>,
    portrait: Option<bool>,
    resolution: Option<f64>,
    fps: Option<f64>,
    accent: Option<String>,
    quality: Option<String>,
    cover_art: Option<String>,
    wrap_tail: Option<bool>,
    auto_tail: Option<bool>,
) -> R<Value> {
    let container = container.as_deref().unwrap_or("webm");
    let ext = match container {
        "webm" => "webm",
        "mp4" => "mp4",
        other => return Err(format!("container must be \"webm\" or \"mp4\", not `{other}`")),
    };
    if !(sample_rate == 44_100 || sample_rate == 48_000) {
        return Err("sample rate must be 44100 or 48000".into());
    }
    let wrap = wrap_tail.unwrap_or(false);
    let auto_tail = auto_tail.unwrap_or(false);
    if auto_tail && wrap {
        return Err("an automatic tail and a wrapped one exclude each other".into());
    }
    if !(tail == 0.0 || tail == 2.0 || tail == 8.0) {
        return Err("tail must be 0, 2 or 8 seconds".into());
    }
    let st = app.engine.state();
    let (from, to) = export_span(&st.project, use_loop, wrap, pattern)?;
    let bounce = actions::Bounce { from, to, tail, rate: sample_rate, wrap, auto_tail, pattern };
    let look = actions::VideoLook::parse(
        &json!({
            "container": container, "portrait": portrait, "resolution": resolution,
            "fps": fps, "accent": accent, "quality": quality,
        }),
        Path::new(&format!("v.{ext}")),
    )?;
    let suggested = st
        .path
        .as_deref()
        .and_then(|p| PathBuf::from(p).file_stem().map(|s| format!("{}.{ext}", s.to_string_lossy())))
        .unwrap_or_else(|| format!("Song.{ext}"));
    let picked = handle
        .dialog()
        .file()
        .add_filter(
            match ext {
                "mp4" => "MP4 video",
                _ => "WebM video",
            },
            &[ext],
        )
        .set_file_name(&suggested)
        .blocking_save_file()
        .and_then(|p| p.into_path().ok());
    let Some(mut path) = picked else {
        return Ok(json!({ "cancelled": true }));
    };
    if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case(ext)) != Some(true) {
        path.set_extension(ext);
    }
    app.export_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    let out = path.clone();
    let h = handle.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let progress = |s: &actions::ExportStatus| {
            let _ = h.emit("export-progress", s);
        };
        actions::export_video_to_file(a.as_ref(), &out, bounce, look, cover_art.as_deref().map(Path::new), &a.export_cancel, &progress)
    })
    .await
    .map_err(es)?;
    match result {
        Ok(v) => Ok(v),
        Err(e) if e == "cancelled" => Ok(json!({ "cancelled": true })),
        Err(e) => Err(e),
    }
}

/// Bounce the master mix to a 32-bit float or 16/24-bit PCM stereo WAV, or a CBR MP3 (`format: "mp3"`,
/// `mp3_kbps` 128/192/256/320, default 320), song or loop + tail. An MP3 carries the project's
/// song info ("Project info") as its ID3 title/artist tags (the license in the comment); an
/// unnamed song falls back to the project file's name.
///
/// Opens a native save dialog first. The render runs off the UI thread so playback
/// keeps going; it emits `export-progress` as it goes. Call `export_cancel` to abort before a
/// file is written.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_audio(
    app: St<'_>,
    handle: AppHandle,
    use_loop: bool,
    pattern: Option<u64>,
    tail: f64,
    sample_rate: u32,
    format: Option<String>,
    mp3_kbps: Option<u32>,
    wav_bits: Option<u32>,
    dither: Option<bool>,
    wrap_tail: Option<bool>,
    auto_tail: Option<bool>,
) -> R<Value> {
    let fmt = actions::ExportFormat::parse(format.as_deref(), mp3_kbps, wav_bits, dither.unwrap_or(false))?;
    let wrap = wrap_tail.unwrap_or(false);
    fmt.check_wrap(wrap)?;
    let ext = fmt.extension();
    if !(sample_rate == 44_100 || sample_rate == 48_000) {
        return Err("sample rate must be 44100 or 48000".into());
    }
    let auto_tail = auto_tail.unwrap_or(false);
    if auto_tail && wrap {
        return Err("an automatic tail and a wrapped one exclude each other".into());
    }
    if !(tail == 0.0 || tail == 2.0 || tail == 8.0) {
        return Err("tail must be 0, 2 or 8 seconds".into());
    }
    let st = app.engine.state();
    let (from, to) = export_span(&st.project, use_loop, wrap, pattern)?;
    let bounce = actions::Bounce { from, to, tail, rate: sample_rate, wrap, auto_tail, pattern };
    let suggested = st
        .path
        .as_deref()
        .and_then(|p| PathBuf::from(p).file_stem().map(|s| format!("{}.{ext}", s.to_string_lossy())))
        .unwrap_or_else(|| format!("Song.{ext}"));
    let picked = handle
        .dialog()
        .file()
        .add_filter(
            match ext {
                "mp3" => "MP3 audio",
                "flac" => "FLAC audio",
                _ => "WAV audio",
            },
            &[ext],
        )
        .set_file_name(&suggested)
        .blocking_save_file()
        .and_then(|p| p.into_path().ok());
    let Some(mut path) = picked else {
        return Ok(json!({ "cancelled": true }));
    };
    if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case(ext)) != Some(true) {
        path.set_extension(ext);
    }
    app.export_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    let out = path.clone();
    let h = handle.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let progress = |s: &actions::ExportStatus| {
            let _ = h.emit("export-progress", s);
        };
        actions::render_to_file(a.as_ref(), &out, bounce, &a.export_cancel, fmt, &progress)
    })
    .await
    .map_err(es)?;
    match result {
        Ok(v) => Ok(v),
        Err(e) if e == "cancelled" => Ok(json!({ "cancelled": true })),
        Err(e) => Err(e),
    }
}

/// Export one WAV, FLAC or MP3 per mixer insert with sound, plus the optional master mix,
/// into a native folder selection. Emits `export-progress` as files render.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_stems(
    app: St<'_>,
    handle: AppHandle,
    use_loop: bool,
    pattern: Option<u64>,
    tail: f64,
    sample_rate: u32,
    include_master: bool,
    format: Option<String>,
    mp3_kbps: Option<u32>,
    wav_bits: Option<u32>,
    dither: Option<bool>,
    wrap_tail: Option<bool>,
    auto_tail: Option<bool>,
) -> R<Value> {
    let fmt = actions::ExportFormat::parse(format.as_deref(), mp3_kbps, wav_bits, dither.unwrap_or(false))?;
    let wrap = wrap_tail.unwrap_or(false);
    fmt.check_wrap(wrap)?;
    if !(sample_rate == 44_100 || sample_rate == 48_000) {
        return Err("sample rate must be 44100 or 48000".into());
    }
    let auto_tail = auto_tail.unwrap_or(false);
    if auto_tail && wrap {
        return Err("an automatic tail and a wrapped one exclude each other".into());
    }
    if !(tail == 0.0 || tail == 2.0 || tail == 8.0) {
        return Err("tail must be 0, 2 or 8 seconds".into());
    }
    let project = app.engine.project();
    let (from, to) = export_span(&project, use_loop, wrap, pattern)?;
    let bounce = actions::Bounce { from, to, tail, rate: sample_rate, wrap, auto_tail, pattern };
    let Some(dir) = handle.dialog().file().blocking_pick_folder().and_then(|p| p.into_path().ok()) else {
        return Ok(json!({ "cancelled": true }));
    };
    app.export_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    let h = handle.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let progress = |s: &actions::ExportStatus| {
            let _ = h.emit("export-progress", s);
        };
        // a stem export must not start while the piano is still loading (its stems would be silent)
        keys::wait(&a)?;
        actions::render_stems_to_dir(&a.engine, &dir, bounce, &a.export_cancel, include_master, fmt, &progress)
    })
    .await
    .map_err(es)?;
    match result {
        Ok(v) => Ok(v),
        Err(e) if e == "cancelled" => Ok(json!({ "cancelled": true })),
        Err(e) => Err(e),
    }
}

#[tauri::command]
async fn export_cancel(app: St<'_>) -> R<()> {
    app.export_cancel.store(true, Ordering::Relaxed);
    Ok(())
}

// ---------------------------------------------------------------- plugins

#[tauri::command]
async fn plugin_thumbnail(app: St<'_>, path: String, cid: String) -> R<Option<String>> {
    let plugins = app.plugins.clone();
    tauri::async_runtime::spawn_blocking(move || plugins.thumbnail(&path, &cid)).await.map_err(es)
}

#[tauri::command]
async fn plugin_search_folders(path: Option<std::path::PathBuf>, remove: Option<bool>) -> R<plugin_folders::Folders> {
    tauri::async_runtime::spawn_blocking(move || plugin_folders::folders(path, remove.unwrap_or(false))).await.map_err(es)?
}

#[tauri::command]
async fn plugin_scan(app: St<'_>, rescan: bool, retry: Option<plugins::ScanRetry>) -> R<plugins::ScanResult> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || match retry {
        Some(retry) => a.plugins.scan_inventory(false, Some(&retry)),
        None => actions::plugin_scan(&*a, rescan),
    })
    .await
    .map_err(es)?
}

/// Plugin Store: the free-plugin catalog for this computer (a day-old copy unless `refresh`).
#[tauri::command]
async fn store_catalog(refresh: bool) -> R<plugin_store::StoreCatalog> {
    tauri::async_runtime::spawn_blocking(move || actions::store_catalog(refresh)).await.map_err(es)?
}

/// Plugin Store: installs `id` (progress: `store-progress`), then rescans. `store_cancel` stops the download.
#[tauri::command]
async fn store_install(app: St<'_>, handle: AppHandle, id: String) -> R<plugin_store::StoreCatalog> {
    app.store_cancel.store(false, Ordering::Relaxed);
    let a = app.inner().clone();
    let (h, pid) = (handle.clone(), id.clone());
    let res = tauri::async_runtime::spawn_blocking(move || {
        actions::store_install(&*a, &pid, &a.store_cancel, &|done, total| {
            let _ = h.emit("store-progress", json!({ "id": pid, "done": done, "total": total }));
        })
    })
    .await
    .map_err(es)?;
    if let Err(e) = &res {
        let _ = handle.emit("store-progress", json!({ "id": id, "done": 0, "total": 0, "error": e }));
    }
    res
}

#[tauri::command]
async fn store_cancel(app: St<'_>) -> R<()> {
    app.store_cancel.store(true, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
async fn store_uninstall(app: St<'_>, id: String) -> R<plugin_store::StoreCatalog> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::store_uninstall(&*a, &id)).await.map_err(es)?
}

/// Plugin Store: opens a plugin's `homepage`, `source`, `donate` or `download` page (or the
/// catalog's own `list` page) in the system browser. The link is taken from the catalog.
#[tauri::command]
async fn store_open(id: String, which: String) -> R<()> {
    let url = tauri::async_runtime::spawn_blocking(move || plugin_store::link(&id, &which)).await.map_err(es)??;
    links::open_browser(&url)
}

#[tauri::command]
async fn plugin_add(
    app: St<'_>,
    insert_id: u64,
    format: Option<String>,
    path: Option<String>,
    cid: String,
    index: Option<usize>,
) -> R<Value> {
    let format = format.unwrap_or_else(|| wave_engine::PluginRef::VST3.into());
    let (id, rev) = actions::plugin_add(&**app, insert_id, &format, path.as_deref().unwrap_or(""), &cid, index)?;
    Ok(json!({ "fxId": id, "revision": rev }))
}

/// Open or close a plugin's own window. `title` / `subtitle`: what Synkopa's header above it
/// says (the UI's names, in its language); `pinned`: kept on top of the app; `keys_to_plugin`:
/// every key goes to the plugin instead of Synkopa answering its keys first; `docked`: inside
/// the app's window rather than as its own OS-level window (X11). The header's gear emits
/// `plugin-settings`, its pin `plugin-pin`, its dock `plugin-dock`, its keyboard button `plugin-keys`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn plugin_editor(
    app: St<'_>,
    handle: AppHandle,
    fx_id: u64,
    open: bool,
    title: Option<String>,
    subtitle: Option<String>,
    pinned: Option<bool>,
    keys_to_plugin: Option<bool>,
    docked: Option<bool>,
) -> R<()> {
    let label = wave_plugin_windows::Label { title: title.unwrap_or_default(), subtitle: subtitle.unwrap_or_default(), tag: fx_id };
    app.plugins.editor(&handle, fx_id, open, label, pinned.unwrap_or(false), keys_to_plugin.unwrap_or(false), docked.unwrap_or(true))
}

/// Whether the typing keyboard is on (the UI's Ctrl+T): its piano keys then play from a focused
/// plugin window too (`plugin-key`), unless that window sends its keys to the plugin.
/// `scale`: the song scale layout, whose middle letter row plays too.
#[tauri::command]
fn plugin_typing_keys(on: bool, scale: Option<bool>) {
    wave_plugin_windows::set_typing_keyboard(on);
    wave_plugin_windows::set_scale_layout(scale.unwrap_or(false));
}

/// "Load anyway": the effect or plugin channel `fx_id` loads although Synkopa's safety check
/// refused it (see `plugin_probe`).
#[tauri::command]
async fn plugin_load_anyway(app: St<'_>, fx_id: u64) -> R<()> {
    actions::plugin_load_anyway(&**app, fx_id)
}

#[tauri::command]
async fn plugin_editor_open(app: St<'_>, fx_id: u64) -> R<bool> {
    app.plugins.editor_open(fx_id)
}

/// What the strip in the header of the plugin window of `fx_id` shows (`null`: none): the UI
/// pushes it whenever the channel or effect changes. Answers `plugin-chan`.
#[tauri::command]
async fn plugin_header_state(app: St<'_>, handle: AppHandle, fx_id: u64, state: Option<plugin_header::StripDto>) -> R<()> {
    if let Some(r) = app.plugins.remote_handle(fx_id) {
        return r.set_strip(fx_id, state.map(plugin_header::StripDto::into_strip).as_ref());
    }
    plugin_header::set_state(&handle, fx_id, state)
}

/// The plugin window of `fx_id` in the main window's logical client coordinates (`rect`), and
/// that area's logical size (`view`); `null` when it is not open.
#[tauri::command]
async fn plugin_editor_rect(app: St<'_>, handle: AppHandle, fx_id: u64) -> R<Option<Value>> {
    if let Some(r) = app.plugins.remote_handle(fx_id) {
        let Some((x, y, w, h)) = r.window_rect(fx_id)? else { return Ok(None) };
        let Some(main) = plugin_header::on_ui(&handle, plugin_header::MainArea::of)? else {
            return Err("no main window".into());
        };
        return Ok(Some(json!({ "rect": main.to_logical(x, y, w, h), "view": { "w": main.w, "h": main.h } })));
    }
    plugin_header::editor_rect(&handle, fx_id)
}

/// Hide the plugin window of `fx_id` (it stays open) or show it again, first moved to (`x`, `y`)
/// (the main window's logical client coordinates): the header's gear flips between it and
/// Synkopa's settings window. Whether the window is open.
#[tauri::command]
async fn plugin_editor_show(app: St<'_>, handle: AppHandle, fx_id: u64, visible: bool, x: Option<f64>, y: Option<f64>) -> R<bool> {
    if let Some(r) = app.plugins.remote_handle(fx_id) {
        let at = match x.zip(y) {
            Some((x, y)) => Some(
                plugin_header::on_ui(&handle, move |a| plugin_header::MainArea::of(a).map(|m| m.to_screen(x, y)))?
                    .ok_or("no main window")?,
            ),
            None => None,
        };
        return r.set_visible(fx_id, visible, at);
    }
    plugin_header::editor_show(&handle, fx_id, visible, x.zip(y))
}

/// Flip the plugin window of `fx_id` to its settings view (`true`) or back (`false`):
/// the window collapses to its header and the UI docks a settings panel at `rect`
/// (logical client coordinates). `null` when the window cannot flip — the UI uses
/// its own window flip then.
#[tauri::command]
async fn plugin_editor_flip(app: St<'_>, handle: AppHandle, fx_id: u64, flipped: bool) -> R<Option<Value>> {
    if let Some(r) = app.plugins.remote_handle(fx_id) {
        // the settings window the frame slips into — a GTK call, so on the GTK thread
        let Some((host, main)) =
            plugin_header::on_ui(&handle, move |a| plugin_header::MainArea::of(a).map(|main| (detach::plugtab_xid(a, fx_id), main)))?
        else {
            return Err("no main window".into());
        };
        let Some(f) = r.set_flipped(fx_id, flipped, host)? else { return Ok(None) };
        return Ok(Some(plugin_header::flip_reply(&main, f.rect, f.frame, f.docked, f.hh)));
    }
    plugin_header::editor_flip(&handle, fx_id, flipped)
}

/// Move the plugin window of `fx_id` so its top-left corner sits at (`x`, `y`)
/// (the main window's logical client coordinates) — a flipped docked window's
/// DOM panel drags itself and the hidden frame follows, so it reappears there.
#[tauri::command]
async fn plugin_editor_move(app: St<'_>, handle: AppHandle, fx_id: u64, x: f64, y: f64) -> R<bool> {
    if let Some(r) = app.plugins.remote_handle(fx_id) {
        let at =
            plugin_header::on_ui(&handle, move |a| plugin_header::MainArea::of(a).map(|m| m.to_screen(x, y)))?.ok_or("no main window")?;
        return r.move_window(fx_id, at.0, at.1);
    }
    plugin_header::editor_move(&handle, fx_id, x, y)
}

/// Dock the plugin window of `fx_id` inside the main window (`docked`) or float
/// it on its own — the DOM settings panel's float button while flipped.
#[tauri::command]
async fn plugin_editor_dock(app: St<'_>, handle: AppHandle, fx_id: u64, docked: bool) -> R<bool> {
    if let Some(r) = app.plugins.remote_handle(fx_id) {
        return Ok(r.set_docked(fx_id, docked)?.unwrap_or(false));
    }
    plugin_header::editor_dock(&handle, fx_id, docked)
}

/// The plugins that were loaded when the last session ended without exiting: the UI asks
/// once at start, and offers to keep them out of future scans.
/// The project Synkopa closed on while opening it last time (it was not reopened at start), if
/// the user has not answered yet: the UI offers it back without its plugins.
#[tauri::command]
async fn opening_crash(app: St<'_>) -> R<Option<String>> {
    Ok(app.open_guard.crashed())
}

/// The offer is answered or dismissed: not asked again this session.
#[tauri::command]
async fn opening_crash_dismiss(app: St<'_>) -> R<()> {
    app.open_guard.clear_crashed();
    Ok(())
}

#[tauri::command]
async fn plugin_crash_suspects(app: St<'_>) -> R<Vec<plugins::CrashSuspect>> {
    Ok(app.plugins.crash_suspects())
}

/// Keep a plugin's module out of future scans (the follow-up to `plugin_crash_suspects`).
#[tauri::command]
async fn plugin_block(app: St<'_>, format: String, path: String) -> R<()> {
    let plugins = app.plugins.clone();
    tauri::async_runtime::spawn_blocking(move || plugins.block(&format, &path)).await.map_err(es)?
}

#[tauri::command]
async fn plugin_params(app: St<'_>, fx_id: u64) -> R<Vec<plugins::ParamInfo>> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::plugin_params(&*a, fx_id)).await.map_err(es)?
}

#[tauri::command]
async fn plugin_state(app: St<'_>, fx_id: u64) -> R<String> {
    app.plugins.state(fx_id)
}

#[tauri::command]
async fn plugin_set_param(app: St<'_>, fx_id: u64, id: u32, value: f64) -> R<()> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::plugin_set_param(&*a, fx_id, id, value)).await.map_err(es)?
}

/// Kill a process-isolated plugin's worker; the supervisor respawns it with the plugin's
/// last state. In-process plugins (isolation off) have no worker: the call errors.
#[tauri::command]
async fn plugin_restart(app: St<'_>, fx_id: u64) -> R<()> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::plugin_restart(&*a, fx_id)).await.map_err(es)?
}

/// The isolated worker's status for the plugin's diagnosis view (isolated: false when
/// the plugin runs in-process): alive, late/died/restarts counters, the last spawn error.
#[tauri::command]
async fn plugin_status(app: St<'_>, fx_id: u64) -> R<Value> {
    let a = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || actions::plugin_status(&*a, fx_id)).await.map_err(es)?
}

/// Whether automation `id` drives its target while playing (false = re-enable it): a manual
/// tweak on an automated control overrides the envelope until re-enabled or stopped.
#[tauri::command]
async fn automation_override(app: St<'_>, id: u64, on: bool) -> R<wave_engine::TransportDto> {
    let e = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || e.automation_override(id, on)).await.map_err(es)
}

#[tauri::command]
async fn app_info(app: St<'_>, handle: AppHandle) -> R<updater::AppInfo> {
    let s = app.settings.lock();
    Ok(updater::AppInfo {
        version: handle.package_info().version.to_string(),
        seen_version: s.seen_version.clone(),
        auto_update: !s.no_auto_update,
        plugin_editors: wave_plugin_windows::available().is_ok(),
        plugin_editors_why: wave_plugin_windows::available().err().map(|e| e.to_string()),
    })
}

/// Whether downloads skip the certificate check.
#[tauri::command]
async fn net_ignore_cert_errors(app: St<'_>) -> R<bool> {
    Ok(app.settings.lock().ignore_cert_errors)
}

#[tauri::command]
async fn net_set_ignore_cert_errors(app: St<'_>, on: bool) -> R<()> {
    let mut s = app.settings.lock();
    s.ignore_cert_errors = on;
    s.save();
    net::set_insecure(on);
    Ok(())
}

/// The toolbar's main volume (a fader position, 0 dB = `VOL_UNITY`): how loud the app plays.
#[tauri::command]
async fn program_volume(app: St<'_>) -> R<f32> {
    Ok(app.settings.lock().program_volume.unwrap_or(wave_engine::VOL_UNITY))
}

/// Sets the main volume at once; `save` writes it to the settings (at the end of a drag).
#[tauri::command]
async fn set_program_volume(app: St<'_>, vol: f32, save: bool) -> R<f32> {
    let vol = if vol.is_finite() { vol.clamp(0.0, 1.0) } else { wave_engine::VOL_UNITY };
    app.engine.set_program_volume(vol);
    let mut s = app.settings.lock();
    s.program_volume = Some(vol);
    if save {
        s.save();
    }
    Ok(vol)
}

/// Read or change the app-wide sound used by the metronome and count-in.
#[tauri::command]
async fn metronome_sound(app: St<'_>, sound: Option<wave_engine::synth::MetronomeSound>) -> R<wave_engine::synth::MetronomeSound> {
    let mut settings = app.settings.lock();
    if let Some(sound) = sound {
        app.engine.set_metronome_sound(sound);
        settings.metronome_sound = sound;
        settings.save();
    }
    Ok(settings.metronome_sound)
}

/// The app-level global MIDI links (the mappings manager's Global list): CC bindings
/// that survive opening another project. They live beside `settings.json`, not in the
/// song.
#[tauri::command]
async fn global_midi_maps(app: St<'_>) -> R<Vec<wave_engine::model::MidiMap>> {
    Ok(app.engine.global_cc_maps())
}

/// Replaces the app-level global MIDI links and persists them. The engine normalizes
/// like `Project::migrate` and refuses the whole batch when a target cannot be global
/// (only the master insert and the selected channel survive a project switch).
#[tauri::command]
async fn set_global_midi_maps(app: St<'_>, maps: Vec<wave_engine::model::MidiMap>) -> R<Vec<wave_engine::model::MidiMap>> {
    let normalized = app.engine.set_global_cc_maps(maps)?;
    let mut g = global_maps::GlobalMaps::load();
    g.set(normalized.clone())?;
    Ok(normalized)
}

/// The Channel Rack channel the UI selects: what the global links' selected-channel
/// targets address right now. UI state, not project state — a change re-resolves those
/// bindings on the audio thread.
#[tauri::command]
async fn set_selected_channel(app: St<'_>, id: Option<wave_engine::Id>) -> R<()> {
    app.engine.set_selected_channel(id);
    Ok(())
}

#[tauri::command]
async fn update_set_auto(app: St<'_>, on: bool) -> R<()> {
    let mut s = app.settings.lock();
    s.no_auto_update = !on;
    s.save();
    Ok(())
}

/// Remembers that the release notes of `version` were shown.
#[tauri::command]
async fn update_mark_seen(app: St<'_>, version: String) -> R<()> {
    let mut s = app.settings.lock();
    s.seen_version = Some(version);
    s.save();
    Ok(())
}

/// Asks GitHub for a newer release. `None` = this is the newest.
#[tauri::command]
async fn update_check(app: St<'_>, handle: AppHandle) -> R<Option<updater::UpdateInfo>> {
    updater::check(&handle, &app.updater).await
}

/// Downloads and verifies the update found by `update_check` (progress: `update-progress`).
#[tauri::command]
async fn update_download(app: St<'_>, handle: AppHandle) -> R<()> {
    updater::download(&handle, &app.updater).await
}

/// Installs the downloaded update and restarts the app. On Windows the installer takes over
/// and the process ends; it does not return then.
#[tauri::command]
async fn update_install(app: St<'_>, handle: AppHandle) -> R<()> {
    let a = app.inner().clone();
    let h = handle.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let ready = updater::ready(&a.updater)?;
        // the installer may end the process without a normal exit: detach plugin editors and stop audio first
        shutdown(&h, &a);
        ready.update.install(ready.bytes.as_slice()).map_err(es)
    })
    .await
    .map_err(es)?;
    match res {
        Ok(()) => handle.restart(),
        Err(e) => {
            sketchpad::resume_after_failed_update();
            // the old version keeps running: audio comes back
            let a = app.inner().clone();
            let st = tauri::async_runtime::spawn_blocking(move || {
                // in order with Settings → Audio changes: never re-apply an older choice
                let _one = a.audio_apply.lock();
                let cfg = a.settings.lock().audio.clone();
                a.audio.start(cfg)
            })
            .await
            .map_err(es)?;
            *app.status.lock() = st;
            Err(e)
        }
    }
}

#[tauri::command]
async fn open_release_page(version: Option<String>) -> R<()> {
    updater::open_release(version.as_deref())
}

/// "Ask AI": opens `service` in the system browser, with `prompt` when the service takes one.
#[tauri::command]
async fn open_ask(service: links::AskService, prompt: Option<String>) -> R<()> {
    links::open_browser(&links::ask_url(service, prompt.as_deref())?)
}

/// Help ▸ User guide: opens the published documentation in the system browser.
#[tauri::command]
async fn open_docs() -> R<()> {
    links::open_browser(links::DOCS_URL)
}

/// Help ▸ Join the Discord: opens the community server in the system browser.
#[tauri::command]
async fn open_discord() -> R<()> {
    links::open_browser(links::DISCORD_URL)
}

/// Help ▸ About Synkopa ▸ Source code: opens the GitHub repository in the system browser.
#[tauri::command]
async fn open_source_code() -> R<()> {
    links::open_browser(links::REPO_URL)
}

#[tauri::command]
async fn cli_status(app: St<'_>) -> R<CliStatus> {
    Ok(app.cli.lock().clone())
}

// ---------------------------------------------------------------- boot

/// Plugin editors detach first, then audio stops, then instances go.
fn shutdown(h: &AppHandle, app: &App) {
    sketchpad::shutdown();
    if let Some(w) = h.try_state::<wave_plugin_windows::Service>() {
        w.close_all();
    }
    app.audio.stop();
    // a normal exit: the user already answered the unsaved-changes question
    app.recovery.close();
    // nothing is suspect when Synkopa left the front door
    app.plugins.clean_exit();
    app.open_guard.clear();
}

/// Keeps `LC_NUMERIC` in the C locale. `gtk_init` runs `setlocale(LC_ALL, "")`,
/// so on comma-decimal locales (de, da, pl, …) every C-side text parse of a
/// VST3 preset — `atof` inside DPF-style state restore — reads `0.4` as `0`,
/// which some plugins turn into division-by-zero NaNs. Hosts keep numeric
/// formatting themselves (the UI formats for the user), so nothing else sees
/// the change. Call once before any plugin work and again after `gtk_init`.
pub fn ensure_c_numeric_locale() {
    // SAFETY: `setlocale` with a valid category and NUL-terminated string; the
    // returned locale string is ignored. `LC_NUMERIC` and "C" are C-ABI constants.
    unsafe extern "C" {
        fn setlocale(category: i32, locale: *const std::ffi::c_char) -> *mut std::ffi::c_char;
    }
    unsafe {
        setlocale(libc::LC_NUMERIC, c"C".as_ptr());
    }
}

pub fn run(project_arg: Option<&str>) {
    // plugin windows are X11: keep them above Synkopa's window under Wayland too
    #[cfg(target_os = "linux")]
    plugin_loop::prefer_x11();
    // Choose a WebKitGTK transport before GTK initializes, for responsive input and stable zoom.
    #[cfg(target_os = "linux")]
    let sync_webkit_overflow = plugin_loop::webkit_renderer();
    let boot = boot::Boot::new();
    boot.mark("run() entered");
    let setup_boot = boot.clone();
    let cwd = std::env::current_dir().ok();
    let launch_project = project_arg.and_then(|arg| project_launch::project_path(arg, cwd.as_deref()));
    let reopen_last = launch_project.is_none();
    let requests = ProjectOpenRequests(Mutex::new(launch_project.into_iter().collect()));

    let builder = tauri::Builder::default().manage(requests);
    // The automation bridge (journey tools over WebSocket) — debug builds, and only when the
    // rig asks for it: no socket, no driver surface by default. Loopback only, so no other
    // host on the network reaches it either.
    #[cfg(debug_assertions)]
    let builder = if std::env::var_os("SYNKOPA_MCP_BRIDGE").is_some() {
        builder.plugin(tauri_plugin_mcp_bridge::init_with_config(tauri_plugin_mcp_bridge::Config::localhost_only()))
    } else {
        builder
    };
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        let cwd = std::path::Path::new(&cwd);
        if let Some(path) = args.get(1).and_then(|arg| project_launch::project_path(arg, Some(cwd))) {
            app.state::<ProjectOpenRequests>().0.lock().push(path);
            let _ = app.emit("project-open-requested", ());
        }
    }));

    let tapp = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |tapp| {
            // The main window is built here, not from the config alone: its webview needs the
            // handler that turns `window.open` into a detached panel window (`detach.rs`).
            let main_cfg = tapp
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "main")
                .cloned()
                .ok_or("the main window is missing from tauri.conf.json")?;
            let opener = tapp.handle().clone();
            let main = tauri::WebviewWindowBuilder::from_config(tapp.handle(), &main_cfg)?
                .on_new_window(move |url, features| detach::new_window(&opener, url, features))
                .build()?;
            // the detached panels go with the main window (their script lives there; on macOS
            // they are not owned by it and would stay open, empty)
            let closer = tapp.handle().clone();
            main.on_window_event(move |e| {
                if matches!(e, tauri::WindowEvent::Destroyed) {
                    detach::close_all(&closer);
                }
            });
            #[cfg(target_os = "linux")]
            if let Some(window) = tapp.get_webview_window("main").filter(|_| sync_webkit_overflow) {
                if let Err(error) = plugin_loop::sync_webkit_overflow(&window) {
                    log::warn!("Could not configure WebKitGTK scrolling: {error}");
                }
            }
            start_app(tapp, setup_boot, reopen_last);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            detach::close_detached,
            detach::set_detached_zoom,
            apply_ops,
            begin_gesture,
            end_gesture,
            undo,
            redo,
            fx_catalog,
            auto_vocal,
            master_listen,
            master_listen_cancel,
            sidechain,
            transport_play,
            transport_stop,
            transport_silence,
            transport_set,
            automation_override,
            telemetry_subscribe,
            watch_fx,
            import_audio,
            source_peaks,
            source_wave_tile,
            source_onsets,
            clip_peaks,
            pitch_analyze,
            pitch_target,
            melody_channels,
            melody_reference,
            f0_model_status,
            f0_model_install,
            note_model_status,
            note_model_install,
            chords_model_status,
            chords_model_install,
            chords_analyze,
            chords_insert,
            structure_model,
            structure_model_install,
            structure_cancel,
            chords_to_pattern,
            chords_audition,
            sketch_open,
            sketch_close,
            sketch_cancel,
            sketch_generate,
            sketch_vary_source,
            sketch_vary,
            sketch_vary_audition,
            sketch_vary_replace,
            variation_choices,
            download_variation_model,
            cancel_variation_download,
            sketch_audition,
            sketch_install,
            sketch_slip,
            sketch_place,
            audio_to_midi,
            stems_model_status,
            stems_model_install,
            extract_stems,
            stems_cancel,
            cleanup_model_status,
            cleanup_model_install,
            cleanup_analyze,
            cleanup_preview,
            cleanup_apply,
            cleanup_cancel,
            music_analyze,
            project_key,
            auto_vocal_plan,
            bake_rider,
            render_voice,
            voice_banks,
            voice_bank_install,
            voice_g2p_install,
            trim_clip,
            make_unique,
            clip_sample,
            missing_sources,
            relink_sources,
            relink_search,
            midi,
            musicxml,
            fx_chain,
            mix_assist,
            flatten_comp,
            export_in_place,
            comp_audition,
            preview_clip,
            preview_clip_key,
            preview_file,
            preview_synth_preset,
            preview_source,
            preview_stop,
            note_audition,
            typing_note,
            pattern_play,
            pattern_loop,
            audio_hosts,
            audio_devices,
            audio_get_config,
            audio_set_config,
            audio_measure_latency,
            midi_list_devices,
            midi_list_outputs,
            midi_set_clock_ports,
            midi_select_device,
            midi_status,
            midi_get_transport,
            midi_set_transport,
            midi_transport_learn,
            midi_set_target,
            midi_set_velocity,
            midi_set_velocity_curve,
            midi_arm_cc,
            midi_learn_listen,
            program_volume,
            set_program_volume,
            metronome_sound,
            global_midi_maps,
            set_global_midi_maps,
            set_selected_channel,
            library_list,
            library_install,
            keys_status,
            keys_retry,
            library_files,
            library_analyze,
            library_similar,
            library_add_folder,
            library_remove_folder,
            project_new,
            project_open,
            take_project_open_requests,
            project_save,
            recent_projects,
            recent_forget,
            project_export_zip,
            recovery_write,
            draft_list,
            draft_keep,
            template_list,
            template_save,
            template_open,
            recovery_list,
            recovery_restore,
            recovery_discard,
            export_audio,
            export_stems,
            export_video,
            pick_cover_art,
            export_cancel,
            plugin_scan,
            store_catalog,
            store_install,
            store_cancel,
            store_uninstall,
            store_open,
            plugin_search_folders,
            plugin_thumbnail,
            plugin_add,
            plugin_editor,
            plugin_editor_open,
            plugin_header_state,
            plugin_editor_rect,
            plugin_editor_show,
            plugin_editor_flip,
            plugin_editor_move,
            plugin_editor_dock,
            plugin_typing_keys,
            plugin_crash_suspects,
            opening_crash,
            opening_crash_dismiss,
            plugin_block,
            plugin_load_anyway,
            plugin_params,
            plugin_state,
            plugin_set_param,
            plugin_restart,
            plugin_status,
            cli_status,
            app_info,
            net_ignore_cert_errors,
            net_set_ignore_cert_errors,
            update_set_auto,
            update_mark_seen,
            update_check,
            update_download,
            update_install,
            open_release_page,
            open_ask,
            open_discord,
            open_docs,
            open_source_code
        ])
        .build(tauri::generate_context!())
        .expect("error while building Synkopa");
    boot.mark("tauri built, entering the event loop");
    tapp.run(|h, ev| {
        if let tauri::RunEvent::Exit = ev {
            if let Some(app) = h.try_state::<Arc<App>>() {
                shutdown(h, &app);
            }
        }
    });
}

fn start_app(tapp: &mut tauri::App, boot: Arc<boot::Boot>, reopen_last: bool) {
    // gtk_init pulled the user locale back over LC_NUMERIC; plugin state
    // text parsing must stay in the C locale (see ensure_c_numeric_locale)
    ensure_c_numeric_locale();
    let plugins = plugins::Plugins::new();
    // the plugins the installer ships (Synkopa Demo Synth): listed without a rescan
    plugins::register_bundled(tapp.path().resource_dir().ok());
    let settings = settings::Settings::load();
    net::init(settings.ignore_cert_errors);
    // reopened on a thread of its own once the window exists (decoding its audio is slow)
    // ... unless it closed Synkopa while it was opening last time: the UI offers it back then
    // (`opening_crash`), without plugins
    let open_guard = open_guard::OpenGuard::load();
    let mut settings = settings;
    // not reopened at the next start either until it opens and Synkopa survives it (File → Open
    // remembers it again); it stays in Open recent
    if settings.last_project.as_deref().is_some_and(|p| open_guard.is_crashed(p)) {
        settings.last_project = None;
        settings.save();
    }
    let last_project =
        settings.last_project.as_ref().filter(|p| reopen_last && std::path::Path::new(p).is_file() && !open_guard.is_crashed(p)).cloned();
    let engine = Engine::new(Project::empty(), plugins.factory());
    let startup_revision = engine.revision();
    // MIDI out (issue #477): the engine's paced messages go to the port manager; the
    // watcher opens/reconnects the ports the routes and the clock switches want
    let midi_out = MidiOutManager::new(Arc::new(MidirOutBackend));
    midi_out.start();
    {
        let m = midi_out.clone();
        engine.set_midi_out_sink(Box::new(move |ev| {
            m.sink(OutMsg { chan: ev.chan, bytes: ev.bytes });
        }));
    }
    {
        let m = midi_out.clone();
        engine.on_change(move |dto| {
            // state changes re-resolve the routes (no I/O here — the watcher does that)
            let routes: Vec<(u64, String)> =
                dto.project.channels.iter().filter_map(|c| c.midi_out.as_ref().map(|o| (c.id, o.device.clone()))).collect();
            m.set_routes(routes);
        });
    }
    let loading = boot.loading();
    let events: Arc<std::sync::OnceLock<AppHandle>> = Arc::new(std::sync::OnceLock::new());
    // Audio status changes are published in the order processed by the audio thread.
    let audio = {
        let ev = events.clone();
        AudioIo::spawn_watched(engine.clone(), move |st| {
            if let Some(h) = ev.get() {
                let _ = h.emit("audio-status", st);
            }
        })
    };
    let midi = {
        let (e1, e2, ev1, ev2, ev3) = (engine.clone(), engine.clone(), events.clone(), events.clone(), events.clone());
        let transport_events = events.clone();
        let keyboard_id = Mutex::new(None::<String>);
        MidiInput::start(
            Arc::new(wave_midi_in::MidirBackend),
            wave_midi_in::Hooks {
                // the engine plays the note; the UI hears controllers for MIDI learn: the
                // reserved ones arrive as their fixed meanings, and while the learn is
                // armed the toast explains they stay what they are (nothing binds)
                message: Arc::new(move |m| {
                    e1.midi_event(m);
                    // nothing listens unless a learn is armed: no webview event per controller move
                    if !CC_LEARN_ARMED.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    let learnable = match m {
                        MidiMsg::Controller { cc, value, .. } => Some((cc, value)),
                        MidiMsg::ModWheel { value, .. } => Some((1, value)),
                        MidiMsg::Sustain { down, .. } => Some((64, if down { 127 } else { 0 })),
                        // all-notes/sound-off: no value to speak of, but the armed learn
                        // must explain that this reserved CC stays what it is
                        MidiMsg::AllNotesOff { cc, .. } => Some((cc, 0)),
                        _ => None,
                    };
                    if let (Some((cc, value)), Some(h)) = (learnable, ev3.get()) {
                        let _ = h.emit("midi-cc", json!({ "cc": cc, "value": value }));
                    }
                }),
                status: Arc::new(move |st: &MidiStatus| {
                    // Moving a port between roles must not leave the old keyboard's
                    // held notes sounding. A control-only change leaves performance alone.
                    let mut old = keyboard_id.lock();
                    let next = st.connected.as_ref().map(|d| d.id.clone());
                    if *old != next {
                        if old.is_some() && next.is_some() {
                            e2.midi_configure(st.target, false);
                        }
                        e2.midi_configure(st.target, next.is_some());
                        *old = next;
                    }
                    if let Some(h) = ev1.get() {
                        let _ = h.emit("midi-status", st);
                    }
                }),
                transport: Arc::new(move |event| {
                    if let Some(handle) = transport_events.get() {
                        if let Some(main) = handle.get_webview_window("main") {
                            let _ = main.emit("midi-transport", event);
                        }
                    }
                }),
                note: Arc::new(move |n| {
                    if let Some(h) = ev2.get() {
                        let _ = h.emit("midi-note", n);
                    }
                }),
            },
        )
    };
    let app = Arc::new(App {
        engine: engine.clone(),
        audio,
        midi,
        midi_out,
        plugins,
        status: Mutex::new(AudioStatus::default()),
        audio_apply: Mutex::new(()),
        settings: Mutex::new(settings),
        cli: Mutex::new(cli_shim::install()),
        export_cancel: AtomicBool::new(false),
        stems_cancel: AtomicBool::new(false),
        store_cancel: AtomicBool::new(false),
        cleanup_cancel: AtomicBool::new(false),
        model_error: Mutex::new(None),
        session: Mutex::new(None),
        keys: keys::Keys::default(),
        updater: updater::State::default(),
        handle: std::sync::OnceLock::new(),
        drafts: drafts::Drafts::new(recovery::default_dir().join("Drafts")),
        samples: sample_index::Index::new(),
        templates: templates::Templates::new(wave_engine::engine::scratch_dir().parent().unwrap().join("Templates")),
        recovery: recovery::Recovery::start(recovery::default_dir()),
        open_guard,
        boot: boot.clone(),
    });
    boot.mark("app state built");
    // the pitch model loads in the background; analysis uses YIN until it is ready
    let a = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = models::activate_all(&a.engine) {
            log::warn!("{e}");
            *a.model_error.lock() = Some(e);
        }
    });

    tapp.manage(app.clone());
    // plugin work that must happen on the UI thread is posted here
    let mh = tapp.handle().clone();
    wave_vst3::set_main_thread_executor(move |job| {
        let _ = mh.run_on_main_thread(job);
    });
    let ch = tapp.handle().clone();
    wave_clap::set_main_thread_executor(move |job| {
        let _ = ch.run_on_main_thread(job);
    });
    // Linux: GTK's loop reads the plugin windows' X11 connection and serves the plugins' IRunLoop
    #[cfg(target_os = "linux")]
    plugin_loop::install();
    let plugin_windows = wave_plugin_windows::Service::new();
    // plugin editors belong to the main window: they open in front of it and stay there
    #[cfg(windows)]
    if let Some(hwnd) = tapp.get_webview_window("main").and_then(|w| w.hwnd().ok()) {
        plugin_windows.set_owner_window(hwnd.0 as isize);
    }
    #[cfg(target_os = "linux")]
    if let Some(xid) = tapp.get_webview_window("main").and_then(|w| plugin_loop::owner_xid(&w)) {
        plugin_windows.set_owner_window(xid as isize);
        // plugin windows live inside the app's (FL): the X11 backend embeds them
        plugin_windows.set_embed_parent(xid as isize);
    }
    // the gear in a plugin window's header: Synkopa's own window for that effect or channel
    let sh = tapp.handle().clone();
    plugin_windows.set_settings_handler(std::rc::Rc::new(move |id| {
        if let Some(w) = sh.get_webview_window("main") {
            let _ = w.set_focus();
        }
        let _ = sh.emit("plugin-settings", json!({ "id": id }));
    }));
    // the plugin-view icon in a plugin window's header: back to the plugin from
    // the settings view (the UI unflips it; an undocked window's view window goes)
    let pv = tapp.handle().clone();
    plugin_windows.set_plugin_view_handler(std::rc::Rc::new(move |id| {
        // the settings window survives until the UI unflips: an undocked window's
        // frame still rides inside it — destroy it and the plugin window dies too
        let _ = pv.emit("plugin-view", json!({ "id": id }));
    }));
    // the pin in a plugin window's header: the UI keeps the per-plugin choice for next time
    let ph = tapp.handle().clone();
    plugin_windows.set_pinned_handler(std::rc::Rc::new(move |id, pinned| {
        let _ = ph.emit("plugin-pin", json!({ "id": id, "pinned": pinned }));
    }));
    // the dock button in a plugin window's header (inside the app's window or floating
    // on its own): the UI keeps the per-plugin choice for next time
    let dh = tapp.handle().clone();
    plugin_windows.set_dock_handler(std::rc::Rc::new(move |id, docked| {
        let _ = dh.emit("plugin-dock", json!({ "id": id, "docked": docked }));
    }));
    // keys Synkopa takes from a focused plugin window (the typing keyboard, Space, global
    // shortcuts): the UI runs them through the main window's key handling
    let kh = tapp.handle().clone();
    plugin_windows.set_key_handler(std::rc::Rc::new(move |k: &wave_plugin_windows::KeyEvent| {
        let m = k.mods;
        let _ = kh.emit(
            "plugin-key",
            json!({ "id": k.tag, "code": k.code, "key": k.key, "down": k.down, "shift": m.shift, "ctrl": m.ctrl, "alt": m.alt }),
        );
    }));
    // the keyboard button in a plugin window's header: the UI keeps the per-plugin choice
    let kp = tapp.handle().clone();
    plugin_windows.set_keys_to_plugin_handler(std::rc::Rc::new(move |id, on| {
        let _ = kp.emit("plugin-keys", json!({ "id": id, "toPlugin": on }));
    }));
    // the strip in a plugin window's header (an instrument's LED, pan, volume and mixer box; an
    // effect's mix): the UI commits each gesture as ops and pushes the values back
    let ch = tapp.handle().clone();
    plugin_windows.set_channel_handler(std::rc::Rc::new(move |id, e: &wave_plugin_windows::ChanEvent| {
        let (main, window) = match e {
            wave_plugin_windows::ChanEvent::InsertMenu { .. } => {
                // the list opens in the main window: bring it up under the plugin window
                if let Some(w) = ch.get_webview_window("main") {
                    let _ = w.set_focus();
                }
                (plugin_header::MainArea::of(&ch), ch.try_state::<wave_plugin_windows::Service>().and_then(|s| s.window_rect(id)))
            }
            _ => (None, None),
        };
        let _ = ch.emit("plugin-chan", plugin_header::chan_payload(id, e, main, window));
    }));
    tapp.manage(plugin_windows);
    let _ = events.set(tapp.handle().clone());
    app.engine.set_metronome_sound(app.settings.lock().metronome_sound);
    // open the audio device off the UI thread
    let a = app.clone();
    // (the settings are not locked while it opens: the setup below reads them on the UI thread)
    std::thread::spawn(move || {
        // in order with Settings → Audio changes: never re-apply an older choice
        let _one = a.audio_apply.lock();
        let cfg = a.settings.lock().audio.clone();
        let st = a.audio.start(cfg);
        *a.status.lock() = st;
    });
    let _ = app.handle.set(tapp.handle().clone());
    keys::ensure(&app);
    // reopen the saved keyboard (it may be unplugged: the status says so, and it opens when it returns)
    let a = app.clone();
    a.midi.set_fixed_velocity(a.settings.lock().midi_fixed_velocity);
    a.midi.set_velocity_curve(a.settings.lock().midi_velocity_curve);
    a.engine.set_program_volume(a.settings.lock().program_volume.unwrap_or(wave_engine::VOL_UNITY));
    // reopen the global MIDI links (they survive projects). A target that cannot be
    // global drops here, the way a hand-edited file's bad entries drop on project load.
    {
        let mut maps = global_maps::GlobalMaps::load().maps().to_vec();
        maps.retain(|m| wave_engine::is_global_target(&m.target));
        if let Err(e) = a.engine.set_global_cc_maps(maps) {
            log::warn!("global MIDI links: {e}");
        }
    }
    // MIDI out: reopen the clock switches' ports (routes re-resolve on the first state)
    a.midi_out.set_clock_ports(a.settings.lock().midi_clock_ports.clone());
    a.midi_out.reconcile();
    std::thread::spawn(move || {
        let settings = a.settings.lock();
        // Open the keyboard before a separately configured control port, so an explicit
        // choice of that same port never creates a second connection.
        if let Some(d) = &settings.midi_device {
            a.midi.select(Some(&d.id), Some(&d.name));
        }
        if settings.midi_transport.validate().is_ok() {
            a.midi.set_transport_config(settings.midi_transport.clone());
        }
    });
    let h = tapp.handle().clone();
    let a = app.clone();
    engine.on_change(move |dto| {
        // the core lock is released before listeners run: the loader may read the engine
        keys::ensure(&a);
        let _ = h.emit("state", dto);
    });
    if let Some(w) = tapp.get_webview_window("main") {
        let _ = w.set_title("Synkopa");
    }
    app.boot.mark("tauri setup done");
    // the last project and the CLI session come in off the critical path: the UI's first
    // state reply (see `get_state`) is the only thing that waits for them
    let a = app.clone();

    std::thread::Builder::new()
        .name("wave-boot".into())
        .spawn(move || {
            let _loading = loading; // released when this thread ends, however it ends
            if let Some(p) = last_project {
                let guard = a.open_guard.opening(&p);
                let res = a.engine.open_at_revision(std::path::Path::new(&p), Some(startup_revision));
                a.open_guard.opened(guard, res.is_ok());
                if let Err(e) = res {
                    log::warn!("could not reopen {p}: {e}");
                }
                a.boot.mark("last project loaded");
            }
            let weak = Arc::downgrade(&a);
            let handler: Arc<wave_session::Handler> = Arc::new(move |req: &wave_session::Request| {
                let Some(app) = weak.upgrade() else { return Err(wave_session::ErrorBody::new("GONE", "the app is closing")) };
                let res = actions::control(app.as_ref(), &req.command, &req.args, req.if_revision, req.label.as_deref());
                let rev = app.engine.revision();
                res.map(|d| (d, rev)).map_err(|m| {
                    let code = m
                        .split(':')
                        .next()
                        .filter(|c| c.chars().all(|ch| ch.is_ascii_uppercase() || ch == '_') && c.len() > 2)
                        .unwrap_or("REFUSED")
                        .to_string();
                    wave_session::ErrorBody::new(&code, m)
                })
            });
            match wave_session::Server::start(handler) {
                Ok(s) => *a.session.lock() = Some(s),
                Err(e) => log::warn!("CLI session unavailable: {e}"),
            }
            a.boot.mark("CLI session up");
        })
        .expect("spawn boot thread");
}

#[cfg(test)]
mod tests {
    use super::open_reply;
    use std::sync::Arc;
    use wave_engine::{Engine, NoPlugins, Project};

    /// The UI replaces its whole state with `state` after an open: it must be a full StateDto
    /// (a reply with only `warnings` crashed the UI on every open).
    #[test]
    fn open_reply_carries_the_opened_state() {
        let dir = std::env::temp_dir().join(format!("wave-open-reply-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Song.wave");
        Engine::new(Project::sketch(), Arc::new(NoPlugins)).save(&path).unwrap();

        let e = Engine::new(Project::empty(), Arc::new(NoPlugins));
        let warnings = e.open(&path).unwrap();
        let v = open_reply(e.state(), warnings);
        std::fs::remove_dir_all(&dir).ok();

        let state = &v["state"];
        assert!(state["project"]["clips"].as_array().is_some_and(|c| !c.is_empty()), "{v}");
        assert!(state["revision"].is_u64());
        assert_eq!(state["dirty"], false);
        assert!(state["path"].as_str().is_some_and(|p| p.ends_with("Song.wave")));
        assert!(v["warnings"].is_array());
        assert!(v.get("cancelled").is_none());
    }
}

#[cfg(test)]
mod locale_tests {
    use super::ensure_c_numeric_locale;

    /// `gtk_init` pulls `LC_NUMERIC` to the user's locale; plugin preset text
    /// (`atof` in state restore) must keep parsing `0.4` as 0.4 regardless.
    /// Skips when no comma-decimal locale is installed (Windows, macOS, a bare
    /// local Linux) — except on Linux CI (`CI` set), whose workflow generates
    /// `de_DE.UTF-8`: there a missing locale fails instead of passing untested.
    ///
    /// The locale swap runs in a dedicated child process: `setlocale` is
    /// process-global and glibc documents it as thread-unsafe, and the test
    /// harness runs tests on parallel threads, so unrelated tests or native
    /// dependencies must not observe the temporary comma locale.
    #[test]
    fn numeric_parsing_survives_the_user_locale() {
        const CHILD_ENV: &str = "WAVE_LOCALE_TEST_CHILD";
        if std::env::var_os(CHILD_ENV).is_none() {
            // parent: rerun this binary for just this test with the child
            // marker set (keep the --exact name in sync with the fn name)
            let exe = std::env::current_exe().expect("test executable path");
            let out = std::process::Command::new(exe)
                .args(["--exact", "locale_tests::numeric_parsing_survives_the_user_locale", "--nocapture"])
                .env(CHILD_ENV, "1")
                .output()
                .expect("spawn the locale test child process");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "locale child process failed: {}\n{stdout}", out.status);
            return;
        }

        // child process only from here on: the swap stays out of the shared
        // test process
        // SAFETY: setlocale/strtod with valid NUL-terminated strings; this
        // test is all the child runs, so no other thread reads the locale.
        unsafe extern "C" {
            fn setlocale(category: i32, locale: *const std::ffi::c_char) -> *mut std::ffi::c_char;
            fn strtod(s: *const std::ffi::c_char, end: *mut *mut std::ffi::c_char) -> f64;
        }
        let parse = |s: &str| unsafe {
            let c = std::ffi::CString::new(s).unwrap();
            strtod(c.as_ptr(), std::ptr::null_mut())
        };

        // find an installed comma-decimal locale; the machine's own locale set
        // decides, the test only needs one
        let mut found = None;
        for loc in ["de_DE.UTF-8", "da_DK.UTF-8", "fr_FR.UTF-8", "pl_PL.UTF-8"] {
            let c = std::ffi::CString::new(loc).unwrap();
            let set = unsafe { setlocale(libc::LC_NUMERIC, c.as_ptr()) };
            if !set.is_null() && parse("0.4") != 0.4 {
                found = Some(loc);
                break;
            }
        }
        let Some(loc) = found else {
            // Linux CI generates de_DE.UTF-8 (.github/workflows/ci.yml): a silent
            // skip there would mean the guard is never tested
            assert!(
                !(cfg!(target_os = "linux") && std::env::var_os("CI").is_some()),
                "no comma-decimal locale on Linux CI: generate one (sudo locale-gen de_DE.UTF-8)"
            );
            return; // no comma-decimal locale installed: nothing to guard against
        };

        ensure_c_numeric_locale();
        assert_eq!(parse("0.4"), 0.4, "after ensure_c_numeric_locale, {loc} must not break decimal parsing");
    }
}
