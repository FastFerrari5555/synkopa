//! Manual reproduction: spawn Vital's VST3 in a worker. Ignored by default —
//! needs the plugin on the machine.
#![cfg(target_os = "linux")]

use wave_engine::PluginRef;

const WORKER: &str = env!("CARGO_BIN_EXE_wave-iso-worker");

#[test]
fn vital_instrument_spawns() {
    std::env::set_var(wave_plugin_iso::WORKER_BIN_ENV, WORKER);
    let p = PluginRef {
        format: PluginRef::VST3.into(),
        path: "/usr/lib/vst3/Vital.vst3".into(),
        cid: "56535456697461766974616C00000000".into(),
        name: "Vital".into(),
        vendor: "Vital Audio".into(),
        state: None,
    };
    let state = std::fs::read_to_string("/tmp/vital_state.b64").ok().and_then(|s| {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(s.trim()).ok()
    });
    let (_inst, handle) = wave_plugin_iso::spawn_instrument(9, &p, "/usr/lib/vst3/Vital.vst3", state.as_deref(), 48_000.0, 512, false)
        .expect("Vital worker should answer");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while handle.worker_pid().is_none() {
        assert!(std::time::Instant::now() < end, "timed out waiting for the worker");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    eprintln!("worker pid: {:?}", handle.worker_pid());
}

/// The same for the CLAP build (`/usr/lib/clap/Vital.clap`): its
/// `instantiate_instrument` runs `create_core` through `on_main_thread` —
/// without `in_main_thread` around the worker's main thread that deadlocks.
#[test]
fn vital_clap_instrument_spawns() {
    std::env::set_var(wave_plugin_iso::WORKER_BIN_ENV, WORKER);
    let p = PluginRef {
        format: PluginRef::CLAP.into(),
        path: "/usr/lib/clap/Vital.clap".into(),
        cid: "audio.vital.synth".into(),
        name: "Vital".into(),
        vendor: "Vital Audio".into(),
        state: None,
    };
    let (_inst, handle) = wave_plugin_iso::spawn_instrument(10, &p, "/usr/lib/clap/Vital.clap", None, 48_000.0, 512, false)
        .expect("CLAP Vital worker should answer");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while handle.worker_pid().is_none() {
        assert!(std::time::Instant::now() < end, "timed out waiting for the worker");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    eprintln!("worker pid: {:?}", handle.worker_pid());
}

/// Repro for "Open Pad Sampler" not running in isolation (`~/.vst3/OpenPadSampler.vst3`).
#[test]
fn open_pad_sampler_spawns() {
    std::env::set_var(wave_plugin_iso::WORKER_BIN_ENV, WORKER);
    let path = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".vst3/OpenPadSampler.vst3");
    let p = PluginRef {
        format: PluginRef::VST3.into(),
        path: path.to_string_lossy().into(),
        cid: "48616D656C61746F697265506164735F".into(),
        name: "Open Pad Sampler".into(),
        vendor: "hamelatoire".into(),
        state: None,
    };
    let (_inst, handle) = wave_plugin_iso::spawn_instrument(11, &p, &path.to_string_lossy(), None, 48_000.0, 512, false)
        .expect("Open Pad Sampler worker should answer");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while handle.worker_pid().is_none() {
        assert!(std::time::Instant::now() < end, "timed out waiting for the worker");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    eprintln!("worker pid: {:?} status: {:?}", handle.worker_pid(), handle.status());
    eprintln!("has_editor: {:?}", handle.has_editor());
    eprintln!("open_editor: {:?}", handle.open_editor("Open Pad Sampler", "test", 11, 0));
    std::thread::sleep(std::time::Duration::from_secs(2));
    eprintln!("is_editor_open: {:?} close: {:?}", handle.is_editor_open(), handle.close_editor());
}

/// Open Vital CLAP's editor in a worker and hold it: watch the worker's threads.
#[test]
fn vital_clap_editor_open() {
    std::env::set_var(wave_plugin_iso::WORKER_BIN_ENV, WORKER);
    let p = PluginRef {
        format: PluginRef::CLAP.into(),
        path: "/usr/lib/clap/Vital.clap".into(),
        cid: "audio.vital.synth".into(),
        name: "Vital".into(),
        vendor: "Vital Audio".into(),
        state: None,
    };
    let (_inst, handle) = wave_plugin_iso::spawn_instrument(12, &p, "/usr/lib/clap/Vital.clap", None, 48_000.0, 512, false)
        .expect("CLAP Vital worker should answer");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while handle.worker_pid().is_none() {
        assert!(std::time::Instant::now() < end, "timed out waiting for the worker");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    eprintln!("worker pid: {:?}", handle.worker_pid());
    eprintln!("has_editor: {:?}", handle.has_editor());
    eprintln!("open_editor: {:?}", handle.open_editor("Vital", "test", 12, 0));
    std::thread::sleep(std::time::Duration::from_secs(20));
    eprintln!("is_editor_open: {:?} close: {:?}", handle.is_editor_open(), handle.close_editor());
}

/// Open Pad Sampler with a saved kit (a clap on pad note 48): a note-on in the
/// kit's range must render audio through the worker's event path.
#[test]
fn open_pad_sampler_plays_notes() {
    use wave_engine::{InstEvent, InstMsg, Instrument, ProcessCtx};
    std::env::set_var(wave_plugin_iso::WORKER_BIN_ENV, WORKER);
    let path = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".vst3/OpenPadSampler.vst3");
    let state = base64::engine::Engine::decode(&base64::engine::general_purpose::STANDARD, include_str!("ops_kit.b64").trim()).unwrap();
    let p = PluginRef {
        format: PluginRef::VST3.into(),
        path: path.to_string_lossy().into(),
        cid: "48616D656C61746F697265506164735F".into(),
        name: "Open Pad Sampler".into(),
        vendor: "hamelatoire".into(),
        state: None,
    };
    let (mut inst, handle) = wave_plugin_iso::spawn_instrument(11, &p, &path.to_string_lossy(), Some(&state), 48_000.0, 512, false)
        .expect("Open Pad Sampler worker should answer");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while handle.worker_pid().is_none() {
        assert!(std::time::Instant::now() < end, "timed out waiting for the worker");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let ctx = ProcessCtx { sample_rate: 48_000.0, bpm: 120.0, beat: 0.0, playing: true };
    let note = |offset| InstEvent { offset, msg: InstMsg::NoteOn { key: 48, vel: 1.0, id: 1, tuning: 0.0 } };
    let (mut l, mut r) = (vec![0.0f32; 512], vec![0.0f32; 512]);
    // A few silent blocks so the restore settles, then the note.
    for _ in 0..3 {
        inst.process(&[], &mut l, &mut r, &ctx);
    }
    let mut peak = 0.0f32;
    for i in 0..10 {
        inst.process(&[note(i * 512)], &mut l, &mut r, &ctx);
        peak = peak.max(l.iter().chain(&r).copied().fold(0.0, f32::max));
    }
    eprintln!("isolated peak after note-ons: {peak}");

    // The same plugin + state + notes in-process (no executor → plugin calls
    // run inline): the iso transport and the VST3 instrument path must agree.
    let (mut direct, _h) = wave_vst3::instantiate_instrument(&path.to_string_lossy(), &p.cid, Some(&state), 48_000.0, 512, false)
        .expect("in-process instantiate");
    for _ in 0..3 {
        direct.process(&[], &mut l, &mut r, &ctx);
    }
    let mut dpeak = 0.0f32;
    for i in 0..10 {
        direct.process(&[note(i * 512)], &mut l, &mut r, &ctx);
        dpeak = dpeak.max(l.iter().chain(&r).copied().fold(0.0, f32::max));
    }
    eprintln!("in-process peak after note-ons: {dpeak}");
    assert!(peak > 0.0, "no audio after note-ons to a loaded pad");
    assert!(dpeak > 0.0, "in-process: no audio after note-ons to a loaded pad");
}
