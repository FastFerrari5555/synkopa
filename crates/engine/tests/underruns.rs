//! Output underruns: a callback that fits its period is not counted, driver xruns are, and the
//! count rides in the telemetry frame, before the mix assistant's collisions (the late-callback
//! rule itself is tested in rt.rs).

use std::sync::Arc;

use wave_engine::*;

/// The u32 after the pattern beat in a frame with no inserts, fx or recording.
fn frame_underruns(s: &rt::Shared) -> u32 {
    let f = telemetry::frame(1, s, &[], None, None, &[], None);
    u32::from_le_bytes(f[52..56].try_into().unwrap())
}

#[test]
fn a_callback_that_fits_its_period_is_not_an_underrun() {
    let e = Engine::new(Project::routed(), Arc::new(NoPlugins));
    // 4096 frames at 48 kHz: 85 ms to render an idle mix
    let mut rt = e.create_rt(48000.0, 4096);
    let (mut l, mut r) = (vec![0f32; 4096], vec![0f32; 4096]);
    for _ in 0..8 {
        rt.process(&mut l, &mut r, None);
    }
    assert_eq!(e.shared().underruns(), 0);
    assert_eq!(frame_underruns(&e.shared()), 0);
}

#[test]
fn an_empty_frame_has_the_layout_the_ui_decodes() {
    // ui/src/api/telemetry.ts reads the same 116 bytes (logic.test.ts checks its side):
    // 32 header · u32 nIns · u32 nFx · u32 rec · f64 patBeat · u32 underruns · u32 nCol ·
    // f64 patCountIn · u32 patRec · u32 chordAuditionId · f32 chordAuditionPos ·
    // u32 sheds · u32 hogged · u64 hogId · u32 isoLate · u32 isoDied · u32 isoRestarts · u64 isoId
    let s = rt::Shared::new();
    s.add_underrun();
    s.add_underrun();
    let f = telemetry::frame(7, &s, &[], None, None, &[], None);
    assert_eq!(f.len(), 124);
    assert_eq!(f64::from_le_bytes(f[44..52].try_into().unwrap()), -1.0);
    assert_eq!(u32::from_le_bytes(f[52..56].try_into().unwrap()), 2);
    assert_eq!(u32::from_le_bytes(f[56..60].try_into().unwrap()), 0);
    assert_eq!(f64::from_le_bytes(f[60..68].try_into().unwrap()), 0.0);
    assert_eq!(u32::from_le_bytes(f[68..72].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(f[72..76].try_into().unwrap()), 0);
    assert_eq!(f32::from_le_bytes(f[76..80].try_into().unwrap()), -1.0);
    assert_eq!(u32::from_le_bytes(f[80..84].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(f[84..88].try_into().unwrap()), 0);
    assert_eq!(u64::from_le_bytes(f[88..96].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(f[96..100].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(f[100..104].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(f[104..108].try_into().unwrap()), 0);
    assert_eq!(u64::from_le_bytes(f[108..116].try_into().unwrap()), 0);
}

#[test]
fn a_pattern_recordings_notes_follow_the_count_in() {
    // pattern 9, take 3, from note 1: one finished note and one held, 20 bytes each
    let s = rt::Shared::new();
    let n = |step: f32, len: f32| Note { v: 0.5, ..Note::new(77, step, len, Some(61)) };
    let r = telemetry::PatRecFrame { pattern: 9, serial: 3, offset: 1, done: vec![n(4.0, 2.0)], held: vec![n(20.0, 6.5)] };
    let f = telemetry::frame(1, &s, &[], None, None, &[], Some(&r));
    let u = |o: usize| u32::from_le_bytes(f[o..o + 4].try_into().unwrap());
    let x = |o: usize| f32::from_le_bytes(f[o..o + 4].try_into().unwrap());
    assert_eq!(f.len(), 68 + 4 + 12 + 4 + 20 + 4 + 20 + 8 + 16 + 20 + 8);
    assert_eq!((u(68), u(72), u(76), u(80)), (1, 9, 3, 1));
    assert_eq!(u(84), 1);
    assert_eq!((u(88), u(92), x(96), x(100), x(104)), (77, 61, 0.5, 4.0, 2.0));
    assert_eq!(u(108), 1);
    assert_eq!((u(112), x(124), x(128)), (77, 20.0, 6.5));
}

#[test]
fn a_driver_xrun_reaches_the_frame() {
    let e = Engine::new(Project::routed(), Arc::new(NoPlugins));
    let mut rt = e.create_rt(48000.0, 4096);
    let (mut l, mut r) = (vec![0f32; 4096], vec![0f32; 4096]);
    rt.process(&mut l, &mut r, None);
    // what the device layer does for a cpal xrun
    e.shared().add_underrun();
    assert_eq!(frame_underruns(&e.shared()), 1);
}
