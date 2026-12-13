//! The spawn → process → kill → respawn loop with the built-in passthrough
//! plugin — no real VST3/CLAP/LV2 needed. The worker is the `wave-iso-worker`
//! binary (`WAVE_PLUGIN_WORKER_BIN` points the spawn at it).
#![cfg(target_os = "linux")]

use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use wave_engine::{ProcessCtx, Processor};

const WORKER: &str = env!("CARGO_BIN_EXE_wave-iso-worker");

fn ctx() -> ProcessCtx {
    ProcessCtx { sample_rate: 48_000.0, bpm: 120.0, beat: 0.0, playing: true }
}

fn until(deadline: Duration, what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + deadline;
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_remote_effect_processes_dies_and_respawns() {
    // The spawn target is the test worker binary, not this test executable.
    std::env::set_var(wave_plugin_iso::WORKER_BIN_ENV, WORKER);

    let (mut proc, handle) = wave_plugin_iso::spawn_echo_effect(7, 48_000.0, 256).unwrap();
    let counters = handle.counters();
    let first_pid = handle.worker_pid().unwrap();

    // The echo plugin halves its input — a real round-trip, not a stub.
    let mut l = vec![0.8f32; 256];
    let mut r = vec![-0.4f32; 256];
    proc.process(&mut l, &mut r, &ctx());
    assert!(l.iter().all(|&x| (x - 0.4).abs() < 1e-7), "halved, got {}", l[0]);
    assert!(r.iter().all(|&x| (x + 0.2).abs() < 1e-7));

    // handle ops ride the control ring
    let state = handle.get_state().unwrap();
    assert_eq!(state, b"echo-state");
    let params = String::from_utf8(handle.params_json().unwrap()).unwrap();
    assert!(params.contains("Echo"), "{params}");
    assert_eq!(handle.latency().unwrap(), 0);
    assert!(!handle.has_editor().unwrap());

    // Kill the worker: the supervisor notices, latches `dead`, respawns.
    handle.kill_worker_for_test();
    until(Duration::from_secs(10), "the death to be counted", || counters.died.load(Relaxed) >= 1);
    until(Duration::from_secs(30), "the respawn", || counters.restarts.load(Relaxed) >= 1);
    assert_eq!(counters.last_id.load(Relaxed), 7);

    let second_pid = handle.worker_pid().unwrap();
    assert_ne!(first_pid, second_pid, "a fresh worker process runs the plugin now");

    // And it answers again — same plugin, state restored (echo has none).
    let mut l = vec![1.0f32; 256];
    let mut r = vec![1.0f32; 256];
    proc.process(&mut l, &mut r, &ctx());
    assert_eq!(l[0], 0.5);

    // Dropping the processor shuts the worker down.
    let pid = second_pid;
    drop(proc);
    drop(handle);
    until(Duration::from_secs(10), "the worker to exit", || unsafe { libc::kill(pid as i32, 0) } != 0);
}
