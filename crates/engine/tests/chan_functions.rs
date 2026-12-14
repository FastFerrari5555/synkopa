//! A channel's Miscellaneous functions (FL Studio's Channel settings): key range, mono with
//! glide, the arpeggiator, note echo and swing — on pattern notes (song, export) and live keys.

use std::path::PathBuf;
use std::sync::Arc;

use wave_engine::chanfunc;
use wave_engine::midi::MidiMsg;
use wave_engine::rt::NoteRt;
use wave_engine::*;

const SR: u32 = 48000;
const BLOCK: usize = 256;

// ------------------------------------------------------------------ the note transform

fn n(beat: f64, len: f64, key: u8, vel: f32) -> NoteRt {
    NoteRt { beat, len, sampler_trigger: Some(false), chan: 0, key, vel, pan: 0.0, fine: 0.0, slide: false, origin: 0.0, glide: 0.0 }
}

fn arp(mode: u8, rate: u8, range: u8, gate: f32) -> ChanFunc {
    ChanFunc { arp: Arp { mode, rate, range, gate }, ..ChanFunc::default() }
}

/// (beat, key) of the sounding notes, in time order.
fn run(notes: Vec<NoteRt>, f: ChanFunc, glide: bool, len: f64) -> Vec<NoteRt> {
    let mut out = chanfunc::apply(notes, &[f], &[glide], &[7], len);
    out.sort_by(|a, b| a.beat.total_cmp(&b.beat).then(a.key.cmp(&b.key)));
    out
}

fn seq(v: &[NoteRt]) -> Vec<(f64, u8)> {
    v.iter().filter(|n| !n.slide).map(|n| (n.beat, n.key)).collect()
}

/// C E G held for a beat (C on top of the list to show order does not matter).
fn chord() -> Vec<NoteRt> {
    vec![n(0.0, 1.0, 67, 0.9), n(0.0, 1.0, 60, 0.8), n(0.0, 1.0, 64, 0.7)]
}

#[test]
fn defaults_change_nothing() {
    let notes = vec![n(0.0, 1.0, 60, 0.8), n(0.5, 2.0, 64, 0.5), n(3.0, 0.25, 30, 1.0)];
    let out = run(notes.clone(), ChanFunc::default(), true, 4.0);
    assert_eq!(seq(&out), seq(&notes));
    assert!(out.iter().zip(&notes).all(|(a, b)| a.len == b.len && a.vel == b.vel && a.origin == a.beat));
}

#[test]
fn key_range_leaves_out_notes_outside_it() {
    let f = ChanFunc { key_lo: 48, key_hi: 64, ..ChanFunc::default() };
    let out = run(vec![n(0.0, 1.0, 47, 1.0), n(0.0, 1.0, 48, 1.0), n(1.0, 1.0, 64, 1.0), n(2.0, 1.0, 65, 1.0)], f, false, 4.0);
    assert_eq!(seq(&out), vec![(0.0, 48), (1.0, 64)]);
}

#[test]
fn arpeggio_up_down_and_up_down_walk_the_held_chord_on_the_rate() {
    // rate 6 = 1/16 (a quarter beat): four steps over the held beat
    let up = run(chord(), arp(1, 6, 1, 0.5), false, 4.0);
    assert_eq!(seq(&up), vec![(0.0, 60), (0.25, 64), (0.5, 67), (0.75, 60)]);
    // each step sounds `gate` of a step, at the velocity of the key it plays
    assert!(up.iter().all(|n| (n.len - 0.125).abs() < 1e-9));
    assert_eq!(up.iter().map(|n| n.vel).collect::<Vec<_>>(), vec![0.8, 0.7, 0.9, 0.8]);

    let down = run(chord(), arp(2, 6, 1, 0.5), false, 4.0);
    assert_eq!(seq(&down), vec![(0.0, 67), (0.25, 64), (0.5, 60), (0.75, 67)]);

    // two beats at 1/16 = 8 steps; up-down does not repeat its ends
    let long = vec![n(0.0, 2.0, 60, 1.0), n(0.0, 2.0, 64, 1.0), n(0.0, 2.0, 67, 1.0)];
    let ud = run(long.clone(), arp(3, 6, 1, 0.5), false, 4.0);
    assert_eq!(ud.iter().map(|n| n.key).collect::<Vec<_>>(), vec![60, 64, 67, 64, 60, 64, 67, 64]);

    // range 2: the chord again an octave up
    let r2 = run(long, arp(1, 6, 2, 0.5), false, 4.0);
    assert_eq!(r2.iter().map(|n| n.key).collect::<Vec<_>>(), vec![60, 64, 67, 72, 76, 79, 60, 64]);
}

#[test]
fn arpeggio_rate_follows_the_rate_table() {
    // rate 5 = 1/8: half a beat
    let out = run(vec![n(0.0, 2.0, 60, 1.0), n(0.0, 2.0, 62, 1.0)], arp(1, 5, 1, 1.0), false, 4.0);
    assert_eq!(seq(&out), vec![(0.0, 60), (0.5, 62), (1.0, 60), (1.5, 62)]);
    assert!(out.iter().all(|n| (n.len - 0.5).abs() < 1e-9));
}

#[test]
fn arpeggio_is_locked_to_the_pattern_grid_and_restarts_after_silence() {
    // a chord starting off the grid plays at once, then on the grid; after a gap the walk starts over
    let notes = vec![n(0.1, 0.65, 60, 1.0), n(0.1, 0.65, 64, 1.0), n(2.0, 0.5, 60, 1.0), n(2.0, 0.5, 64, 1.0)];
    let out = run(notes, arp(1, 6, 1, 0.5), false, 4.0);
    let s = seq(&out);
    let expect = [(0.1, 60), (0.25, 64), (0.5, 60), (2.0, 60), (2.25, 64)];
    assert_eq!(s.len(), expect.len(), "{s:?}");
    for (a, b) in s.iter().zip(expect) {
        assert!((a.0 - b.0).abs() < 1e-9 && a.1 == b.1, "{s:?}");
    }
}

#[test]
fn a_chord_change_without_a_gap_continues_the_walk() {
    let notes = vec![n(0.0, 0.5, 60, 1.0), n(0.0, 0.5, 64, 1.0), n(0.5, 0.5, 62, 1.0), n(0.5, 0.5, 65, 1.0)];
    let out = run(notes, arp(1, 6, 1, 0.5), false, 4.0);
    // step 2 is the new chord's index 2 % 2 = 0, step 3 index 1
    assert_eq!(seq(&out), vec![(0.0, 60), (0.25, 64), (0.5, 62), (0.75, 65)]);
}

#[test]
fn random_arpeggio_is_reproducible_and_plays_the_chord() {
    let long = || vec![n(0.0, 4.0, 60, 1.0), n(0.0, 4.0, 64, 1.0), n(0.0, 4.0, 67, 1.0)];
    let a = run(long(), arp(4, 6, 1, 0.5), false, 4.0);
    let b = run(long(), arp(4, 6, 1, 0.5), false, 4.0);
    assert_eq!(seq(&a), seq(&b), "the same notes every time: an export is reproducible");
    assert_eq!(a.len(), 16);
    assert!(a.iter().all(|n| [60, 64, 67].contains(&n.key)));
    let distinct: std::collections::BTreeSet<u8> = a.iter().map(|n| n.key).collect();
    assert_eq!(distinct.len(), 3, "a random walk visits every key over 16 steps");
}

#[test]
fn echo_repeats_with_decaying_velocity_at_the_rate() {
    let f = ChanFunc { echo: Echo { on: true, times: 3, rate: 5, fade: 0.5 }, ..ChanFunc::default() };
    let out = run(vec![n(1.0, 0.25, 60, 0.8)], f, false, 4.0);
    let got: Vec<(f64, f32, f64)> = out.iter().map(|n| (n.beat, n.vel, n.len)).collect();
    assert_eq!(got, vec![(1.0, 0.8, 0.25), (1.5, 0.4, 0.25), (2.0, 0.2, 0.25), (2.5, 0.1, 0.25)]);
    // a repeat belongs to its source
    assert!(out.iter().all(|n| n.origin == 1.0));
    // repeats that would be inaudible are dropped
    let quiet = ChanFunc { echo: Echo { on: true, times: 8, rate: 5, fade: 0.05 }, ..ChanFunc::default() };
    let out = run(vec![n(0.0, 0.25, 60, 1.0)], quiet, false, 4.0);
    assert_eq!(out.len(), 3, "1, 0.05, 0.0025 — 0.000125 is under −60 dB");
}

#[test]
fn echoes_of_arpeggio_steps_and_past_the_pattern_end() {
    let f = ChanFunc { echo: Echo { on: true, times: 1, rate: 4, fade: 0.5 }, ..arp(1, 5, 1, 0.5) };
    let out = run(vec![n(3.5, 0.5, 60, 1.0)], f, false, 4.0);
    // the arpeggio's single step and its echo a beat later, past the 4-beat pattern
    assert_eq!(seq(&out), vec![(3.5, 60), (4.5, 60)]);
    assert_eq!(out[1].origin, 3.5);
}

#[test]
fn mono_cuts_the_previous_note_and_a_loop_wraps() {
    let f = ChanFunc { mono: true, ..ChanFunc::default() };
    let out = run(vec![n(0.0, 2.0, 60, 1.0), n(1.0, 2.0, 64, 1.0), n(1.0, 1.0, 62, 1.0), n(3.5, 1.0, 67, 1.0)], f, true, 4.0);
    // notes starting together keep the highest; each stops where the next starts; the last one
    // stops where the next pass's first starts
    let got: Vec<(f64, u8, f64)> = out.iter().map(|n| (n.beat, n.key, n.len)).collect();
    assert_eq!(got, vec![(0.0, 60, 1.0), (1.0, 64, 2.0), (3.5, 67, 0.5)]);
    // a sampler trigger stopped early becomes a timed note
    let mut t = n(0.0, 1.0, 60, 1.0);
    t.sampler_trigger = Some(true);
    let out = run(vec![t, n(0.5, 1.0, 64, 1.0)], f, false, 4.0);
    assert_eq!(out[0].sampler_trigger, Some(false));
}

#[test]
fn mono_glide_turns_a_legato_note_into_a_glide() {
    let f = ChanFunc { mono: true, glide: 150.0, ..ChanFunc::default() };
    let out = run(vec![n(0.0, 1.0, 60, 1.0), n(0.5, 1.0, 64, 1.0), n(2.0, 1.0, 67, 1.0)], f, true, 4.0);
    assert_eq!(out.len(), 3);
    // the first note lasts to the legato note's end, which glides it there over 150 ms
    assert_eq!((out[0].beat, out[0].len, out[0].slide), (0.0, 1.5, false));
    assert!(out[1].slide && out[1].key == 64 && (out[1].glide - 0.15).abs() < 1e-6);
    // a note after a gap starts again
    assert_eq!((out[2].beat, out[2].slide), (2.0, false));
    // a plugin cannot glide: the previous note stops instead
    let out = run(vec![n(0.0, 1.0, 60, 1.0), n(0.5, 1.0, 64, 1.0)], f, false, 4.0);
    assert_eq!(out.iter().map(|n| (n.len, n.slide)).collect::<Vec<_>>(), vec![(0.5, false), (1.0, false)]);
}

// ------------------------------------------------------------------ rendered

/// One second of a 440 Hz sine at 0.5: a sampler channel's sample (root C4 = 60 plays 440 Hz).
fn sine_wav(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wave-chanfunc-{}-{}", std::process::id(), name));
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("sine.wav");
    let spec = hound::WavSpec { channels: 1, sample_rate: SR, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..SR * 2 {
        w.write_sample((0.5 * (std::f64::consts::TAU * 440.0 * i as f64 / SR as f64).sin()) as f32).unwrap();
    }
    w.finalize().unwrap();
    path
}

/// (step, length in steps, key)
type N = (f32, f32, u8);

/// An engine at 120 BPM (a step is 1/8 s) with a sampler channel (envelope on, 5 ms release)
/// with the functions `f` playing `notes` from a two-bar pattern clip. Returns it and the channel.
fn engine(name: &str, notes: &[N], f: ChanFunc) -> (Arc<Engine>, Id) {
    let mut p = Project::empty();
    p.bpm = 120.0;
    p.inserts[0].fx.clear();
    let e = Engine::new(p, Arc::new(NoPlugins));
    let (srcs, ..) = e.import_audio(&[sine_wav(name)], None).unwrap();
    let mut q = e.project();
    let a = q.alloc_id();
    let sampler = SamplerState { env: true, release: 5.0, ..SamplerState::default() };
    let mut ch = Channel::new(a, "A", "#4f8ef7", ChannelSrc::Sample { source: srcs[0], sampler, slices: vec![] });
    ch.func = f;
    let pattern = Pattern {
        id: 1,
        name: "P".into(),
        color: "#4f8ef7".into(),
        len: 8.0,
        min_len: 8.0,
        bar: 4.0,
        notes: notes.iter().map(|&(s, l, k)| Note::new(a, s, l, Some(k))).collect(),
        swing: 0.0,
        channel_loops: std::collections::BTreeMap::new(),
        channel_rates: std::collections::BTreeMap::new(),
        channel_loop_modes: std::collections::BTreeMap::new(),
    };
    let clip = Clip {
        warp: Vec::new(),
        polarity: false,
        swap_stereo: false,
        id: 2,
        track: 0,
        start: 0.0,
        len: 8.0,
        offset: 0.0,
        kind: ClipKind::Pat,
        source: 1,
        muted: false,
        gain: 0.0,
        fade_in: 0.0,
        fade_out: 0.0,
        pan: 0.0,
        norm: false,
        rev: false,
        tune: None,
        stretch: 1.0,
        resample: false,
        follow_tempo: false,
        pitch: 0.0,
        insert: None,
        root: 60,
    };
    e.apply(&[Op::PutChannel { channel: ch, index: None }, Op::PutPattern { pattern }, Op::PutClips { clips: vec![clip] }], false, None)
        .unwrap();
    (e, a)
}

fn render(e: &Engine, beats: f64) -> Vec<f32> {
    e.render(0.0, beats, 0.0, SR).unwrap().as_chunks::<2>().0.iter().map(|f| f[0]).collect()
}

/// Frequency of `x` between two times (seconds), from the period of its autocorrelation peak.
fn hz(x: &[f32], a: f64, b: f64) -> f64 {
    let x = &x[(a * SR as f64) as usize..(b * SR as f64) as usize];
    let ac = |lag: usize| x.iter().zip(&x[lag..]).map(|(p, q)| (p * q) as f64).sum::<f64>() / (x.len() - lag) as f64;
    let e0 = ac(0);
    let (lo, hi) = (SR as usize / 2000, SR as usize / 60);
    let lag = (lo..hi).find(|&l| ac(l) > 0.5 * e0 && ac(l) >= ac(l - 1) && ac(l) >= ac(l + 1)).expect("no period");
    let (y0, y1, y2) = (ac(lag - 1), ac(lag), ac(lag + 1));
    let d = 0.5 * (y0 - y2) / (y0 - 2.0 * y1 + y2);
    SR as f64 / (lag as f64 + d)
}

fn peak(x: &[f32], a: f64, b: f64) -> f32 {
    x[(a * SR as f64) as usize..(b * SR as f64) as usize].iter().fold(0f32, |m, v| m.max(v.abs()))
}

fn key_hz(key: u8) -> f64 {
    440.0 * 2f64.powf((key as f64 - 60.0) / 12.0)
}

fn near(got: f64, want: f64) -> bool {
    (got / want).log2().abs() * 1200.0 < 15.0
}

/// When the output first goes above a whisper, seconds.
fn onset(x: &[f32]) -> f64 {
    x.iter().position(|v| v.abs() > 1e-3).unwrap() as f64 / SR as f64
}

#[test]
fn rendered_key_range_silences_notes_outside_it() {
    let f = ChanFunc { key_lo: 40, key_hi: 65, ..ChanFunc::default() };
    let (e, _) = engine("range", &[(0.0, 4.0, 60), (8.0, 4.0, 72)], f);
    let x = render(&e, 8.0);
    assert!(near(hz(&x, 0.1, 0.4), key_hz(60)));
    assert!(peak(&x, 1.05, 1.5) < 1e-4, "the out-of-range note is silent");
}

#[test]
fn rendered_mono_stops_the_sounding_note() {
    // G starts while C is still held
    let (poly, _) = engine("poly", &[(0.0, 8.0, 60), (4.0, 8.0, 67)], ChanFunc::default());
    let (mono, _) = engine("mono", &[(0.0, 8.0, 60), (4.0, 8.0, 67)], ChanFunc { mono: true, ..ChanFunc::default() });
    let (xp, xm) = (render(&poly, 8.0), render(&mono, 8.0));
    // both sound together without mono: louder than one sine
    assert!(peak(&xp, 0.7, 0.95) > 0.75);
    assert!(peak(&xm, 0.7, 0.95) < 0.55);
    assert!(near(hz(&xm, 0.6, 0.95), key_hz(67)));
}

#[test]
fn rendered_glide_bends_the_pitch_over_the_glide_time() {
    // C held two beats, E legato from step 4 (0.5 s): it glides there over 200 ms
    let f = ChanFunc { mono: true, glide: 200.0, ..ChanFunc::default() };
    let (e, _) = engine("glide", &[(0.0, 8.0, 60), (4.0, 8.0, 64)], f);
    let x = render(&e, 8.0);
    assert!(near(hz(&x, 0.3, 0.48), key_hz(60)));
    // halfway through the glide: between the two
    let mid = hz(&x, 0.58, 0.62);
    assert!(mid > key_hz(60) * 1.03 && mid < key_hz(64) * 0.97, "{mid}");
    assert!(near(hz(&x, 0.75, 1.2), key_hz(64)));
    // one sine all along: the legato note did not start a second voice
    assert!(peak(&x, 0.5, 1.2) < 0.55);
}

#[test]
fn rendered_arpeggio_plays_the_chord_one_note_per_step() {
    // C and G held for a bar; 1/16 steps (1/8 s), gate 0.5
    let (e, _) = engine("arp", &[(0.0, 16.0, 60), (0.0, 16.0, 67)], arp(1, 6, 1, 0.5));
    let x = render(&e, 8.0);
    assert!(near(hz(&x, 0.005, 0.055), key_hz(60)));
    assert!(near(hz(&x, 0.13, 0.18), key_hz(67)));
    assert!(near(hz(&x, 0.255, 0.305), key_hz(60)));
    // the gate: silent in the second half of each step
    assert!(peak(&x, 0.085, 0.12) < 1e-3);
    // one note at a time
    assert!(peak(&x, 0.0, 2.0) < 0.55);
}

#[test]
fn rendered_echo_repeats_quieter_at_the_rate() {
    // one step, echo twice every 1/8 (a quarter second), half as loud each time
    let f = ChanFunc { echo: Echo { on: true, times: 2, rate: 5, fade: 0.5 }, ..ChanFunc::default() };
    let (e, _) = engine("echo", &[(0.0, 1.0, 60)], f);
    let x = render(&e, 8.0);
    let (a, b, c) = (peak(&x, 0.0, 0.12), peak(&x, 0.25, 0.37), peak(&x, 0.5, 0.62));
    assert!((a - 0.5).abs() < 0.02 && (b / a - 0.5).abs() < 0.03 && (c / b - 0.5).abs() < 0.05, "{a} {b} {c}");
    assert!(peak(&x, 0.14, 0.24) < 1e-3, "silence between the repeats");
    assert!(peak(&x, 0.76, 1.5) < 1e-3, "no third repeat");
}

#[test]
fn rendered_echo_of_the_last_note_rings_past_the_clip_end_but_not_before_the_clip() {
    // the pattern is two bars; the last note's echo lands a beat after the clip ends
    let f = ChanFunc { echo: Echo { on: true, times: 1, rate: 4, fade: 0.5 }, ..ChanFunc::default() };
    let (e, _) = engine("echo-end", &[(30.0, 1.0, 60)], f);
    let x = render(&e, 10.0);
    // the note at 3.75 s, its echo a beat (0.5 s) later, past the clip's end at 4 s
    assert!(peak(&x, 3.75, 3.85) > 0.4);
    assert!(peak(&x, 4.25, 4.35) > 0.2);
    // nothing at the clip start from a pass that never played
    assert!(peak(&x, 0.0, 3.7) < 1e-4);
}

#[test]
fn rendered_channel_swing_delays_off_beat_steps() {
    let (straight, _) = engine("swing0", &[(1.0, 1.0, 60)], ChanFunc::default());
    let (swung, _) = engine("swing1", &[(1.0, 1.0, 60)], ChanFunc { swing: 1.0, ..ChanFunc::default() });
    let (a, b) = (onset(&render(&straight, 2.0)), onset(&render(&swung, 2.0)));
    assert!((a - 0.125).abs() < 0.002, "{a}");
    // full swing: half a step later
    assert!((b - 0.1875).abs() < 0.002, "{b}");
    // an on-beat step is not swung
    let (on, _) = engine("swing2", &[(2.0, 1.0, 60)], ChanFunc { swing: 1.0, ..ChanFunc::default() });
    assert!((onset(&render(&on, 2.0)) - 0.25).abs() < 0.002);
}

// ------------------------------------------------------------------ live keys

fn live(name: &str, f: ChanFunc) -> (Arc<Engine>, Rt) {
    let (e, a) = engine(name, &[], f);
    let mut rt = e.create_rt(SR as f32, BLOCK);
    e.midi_configure(Some(a), true);
    run_rt(&mut rt, BLOCK);
    (e, rt)
}

/// Renders `secs` seconds and returns the left channel.
fn run_rt(rt: &mut Rt, frames: usize) -> Vec<f32> {
    let (mut l, mut r) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
    let mut out = Vec::with_capacity(frames);
    while out.len() < frames {
        let n = BLOCK.min(frames - out.len());
        rt.process(&mut l[..n], &mut r[..n], None);
        out.extend_from_slice(&l[..n]);
    }
    out
}

fn secs(s: f64) -> usize {
    (s * SR as f64) as usize
}

fn on(key: u8) -> MidiMsg {
    MidiMsg::NoteOn { ch: 0, key, vel: 127 }
}
fn off(key: u8) -> MidiMsg {
    MidiMsg::NoteOff { ch: 0, key }
}

#[test]
fn live_key_range_ignores_keys_outside_it() {
    let (e, mut rt) = live("live-range", ChanFunc { key_lo: 60, key_hi: 72, ..ChanFunc::default() });
    e.midi_event(on(50));
    assert_eq!(peak(&run_rt(&mut rt, secs(0.2)), 0.0, 0.2), 0.0);
    e.midi_event(on(60));
    assert!(peak(&run_rt(&mut rt, secs(0.2)), 0.0, 0.2) > 0.3);
}

#[test]
fn live_mono_stops_the_held_key_and_glides_legato() {
    let (e, mut rt) = live("live-mono", ChanFunc { mono: true, ..ChanFunc::default() });
    e.midi_event(on(60));
    run_rt(&mut rt, secs(0.2));
    e.midi_event(on(67));
    let x = run_rt(&mut rt, secs(0.3));
    assert!(peak(&x, 0.05, 0.3) < 0.55, "one note at a time");
    assert!(near(hz(&x, 0.05, 0.3), key_hz(67)));
    e.midi_event(off(67));
    e.midi_event(off(60));
    run_rt(&mut rt, secs(0.1));
    assert!(peak(&run_rt(&mut rt, secs(0.1)), 0.0, 0.1) < 1e-4);

    let (e, mut rt) = live("live-glide", ChanFunc { mono: true, glide: 100.0, ..ChanFunc::default() });
    e.midi_event(on(60));
    run_rt(&mut rt, secs(0.2));
    e.midi_event(on(64));
    let x = run_rt(&mut rt, secs(0.4));
    let mid = hz(&x, 0.03, 0.07);
    assert!(mid > key_hz(60) * 1.03 && mid < key_hz(64) * 0.97, "gliding: {mid}");
    assert!(near(hz(&x, 0.15, 0.4), key_hz(64)));
    assert!(peak(&x, 0.0, 0.4) < 0.55, "the same voice, not a second one");
    // letting go of the first key keeps the glided note; letting go of the second ends it
    e.midi_event(off(60));
    assert!(peak(&run_rt(&mut rt, secs(0.1)), 0.0, 0.1) > 0.3);
    e.midi_event(off(64));
    run_rt(&mut rt, secs(0.1));
    assert!(peak(&run_rt(&mut rt, secs(0.1)), 0.0, 0.1) < 1e-4);
}

#[test]
fn live_arpeggio_steps_through_the_held_keys_from_the_first_key() {
    // stopped, 120 BPM: 1/8 steps = a quarter second, gate 0.5
    let (e, mut rt) = live("live-arp", arp(1, 5, 1, 0.5));
    e.midi_event(on(60));
    e.midi_event(on(67));
    let x = run_rt(&mut rt, secs(1.0));
    assert!(near(hz(&x, 0.01, 0.1), key_hz(60)));
    assert!(peak(&x, 0.14, 0.24) < 1e-3, "the gate closes half way through the step");
    assert!(near(hz(&x, 0.26, 0.35), key_hz(67)));
    assert!(near(hz(&x, 0.51, 0.6), key_hz(60)));
    e.midi_event(off(60));
    e.midi_event(off(67));
    run_rt(&mut rt, secs(0.2));
    assert!(peak(&run_rt(&mut rt, secs(0.5)), 0.0, 0.5) < 1e-4, "the arpeggio stops with the keys");
}

#[test]
fn live_echo_repeats_a_released_key() {
    let f = ChanFunc { echo: Echo { on: true, times: 2, rate: 5, fade: 0.5 }, ..ChanFunc::default() };
    let (e, mut rt) = live("live-echo", f);
    e.midi_event(on(60));
    run_rt(&mut rt, secs(0.1));
    e.midi_event(off(60));
    // the key sounded 0.1 s; its repeats at 0.25 s and 0.5 s after it went down, as long
    let x = run_rt(&mut rt, secs(0.9));
    let (a, b) = (peak(&x, 0.16, 0.24), peak(&x, 0.41, 0.49));
    assert!(peak(&x, 0.03, 0.13) < 1e-3, "silence after the key");
    assert!((a - 0.25).abs() < 0.03 && (b - 0.125).abs() < 0.03, "{a} {b}");
    assert!(peak(&x, 0.3, 0.38) < 1e-3, "a repeat lasts as long as the key was held");
    assert!(peak(&x, 0.6, 0.9) < 1e-4, "only two repeats");
}

#[test]
fn key_range_also_bounds_the_arpeggio_octaves() {
    let f = ChanFunc { key_lo: 0, key_hi: 72, ..arp(1, 6, 2, 0.5) };
    let long = vec![n(0.0, 2.0, 60, 1.0), n(0.0, 2.0, 67, 1.0)];
    // 60 67 72 (79 is above the range): the walk keeps its place, the silent step is left out
    let keys: Vec<u8> = run(long, f, false, 4.0).iter().map(|n| n.key).collect();
    assert_eq!(keys, vec![60, 67, 72, 60, 67, 72]);
}

#[test]
fn a_note_added_to_a_held_chord_joins_on_the_next_grid_step() {
    // 1/16 steps; a third note comes in at beat 0.3 while the chord sounds
    let out = run(vec![n(0.0, 2.0, 60, 1.0), n(0.0, 2.0, 64, 1.0), n(0.3, 1.7, 67, 1.0)], arp(1, 6, 1, 0.5), false, 4.0);
    for nt in &out {
        let steps = nt.beat / 0.25;
        assert!((steps - steps.round()).abs() < 1e-9, "a step off the grid at {}", nt.beat);
    }
    assert!(out.iter().any(|nt| nt.key == 67), "the added note plays from the next step");
}

#[test]
fn mono_at_a_loop_cuts_echoes_that_would_sound_into_the_next_pass() {
    let f = ChanFunc { mono: true, echo: Echo { on: true, times: 3, rate: 4, fade: 0.8 }, ..ChanFunc::default() };
    let out = run(vec![n(0.0, 0.5, 60, 1.0), n(3.0, 0.5, 64, 1.0)], f, false, 4.0);
    // the next pass starts at 4: nothing of this pass sounds from there on
    assert!(out.iter().all(|nt| nt.beat < 4.0 && nt.beat + nt.len <= 4.0 + 1e-9), "{:?}", seq(&out));
}

#[test]
fn live_mono_echo_never_leaves_a_note_ringing() {
    // 120 BPM: 1/8 echoes every quarter second, while the key is still held
    let f = ChanFunc { mono: true, echo: Echo { on: true, times: 2, rate: 5, fade: 0.8 }, ..ChanFunc::default() };
    let (e, mut rt) = live("live-mono-echo", f);
    e.midi_event(on(60));
    run_rt(&mut rt, secs(0.6));
    e.midi_event(off(60));
    run_rt(&mut rt, secs(1.0));
    assert!(peak(&run_rt(&mut rt, secs(0.2)), 0.0, 0.2) < 1e-4, "a note still rings after the key and its echoes");
}

#[test]
fn live_echo_releases_a_key_pushed_out_of_the_held_list() {
    // more keys than the slot keeps track of: the oldest one still sounds, and its release
    // must still stop it
    let f = ChanFunc { echo: Echo { on: true, times: 1, rate: 5, fade: 0.5 }, ..ChanFunc::default() };
    let (e, mut rt) = live("live-echo-full", f);
    for k in 0..17u8 {
        e.midi_event(on(48 + k));
    }
    run_rt(&mut rt, secs(0.1));
    for k in 0..17u8 {
        e.midi_event(off(48 + k));
    }
    run_rt(&mut rt, secs(1.5));
    assert!(peak(&run_rt(&mut rt, secs(0.2)), 0.0, 0.2) < 1e-4, "a released key still rings");
}

#[test]
fn live_mono_returns_to_the_key_still_held() {
    let (e, mut rt) = live("live-mono-back", ChanFunc { mono: true, ..ChanFunc::default() });
    e.midi_event(on(60));
    run_rt(&mut rt, secs(0.2));
    e.midi_event(on(67));
    run_rt(&mut rt, secs(0.2));
    // the newer key up: the first one, still held, sounds again
    e.midi_event(off(67));
    let x = run_rt(&mut rt, secs(0.3));
    assert!(near(hz(&x, 0.05, 0.3), key_hz(60)), "{}", hz(&x, 0.05, 0.3));
    e.midi_event(off(60));
    run_rt(&mut rt, secs(0.1));
    assert!(peak(&run_rt(&mut rt, secs(0.1)), 0.0, 0.1) < 1e-4);
}

#[test]
fn a_transpose_change_mid_hold_releases_the_key_the_note_sounded() {
    let (e, mut rt) = live("live-xpose", ChanFunc { transpose: 2, ..ChanFunc::default() });
    e.midi_event(on(60)); // sounds 62
    let x = run_rt(&mut rt, secs(0.3));
    assert!(near(hz(&x, 0.1, 0.3), key_hz(62)), "{}", hz(&x, 0.1, 0.3));
    // the knob moves while the key is held
    let mut q = e.project();
    let i = q.channels.iter().position(|c| c.func.transpose == 2).unwrap();
    q.channels[i].func.transpose = 12;
    e.apply(&[Op::PutChannel { channel: q.channels[i].clone(), index: None }], false, None).unwrap();
    // the held note goes on sounding at the pitch it started (new notes take the new shift)
    let x = run_rt(&mut rt, secs(0.3));
    assert!(near(hz(&x, 0.1, 0.3), key_hz(62)), "{}", hz(&x, 0.1, 0.3));
    e.midi_event(off(60)); // re-transposed now it would try 72 — it must let go of 62
    run_rt(&mut rt, secs(0.4));
    assert!(peak(&run_rt(&mut rt, secs(0.2)), 0.0, 0.2) < 1e-4, "the released note still rings");
}

#[test]
fn a_transpose_change_mid_hold_releases_the_key_the_note_sounded_under_mono() {
    let (e, mut rt) = live("live-xpose-mono", ChanFunc { transpose: 2, mono: true, ..ChanFunc::default() });
    e.midi_event(on(60)); // sounds 62 through the mono slot
    run_rt(&mut rt, secs(0.2));
    let mut q = e.project();
    let i = q.channels.iter().position(|c| c.func.transpose == 2).unwrap();
    q.channels[i].func.transpose = 12;
    e.apply(&[Op::PutChannel { channel: q.channels[i].clone(), index: None }], false, None).unwrap();
    e.midi_event(off(60));
    run_rt(&mut rt, secs(0.4));
    assert!(peak(&run_rt(&mut rt, secs(0.2)), 0.0, 0.2) < 1e-4, "the released note still rings");
}
