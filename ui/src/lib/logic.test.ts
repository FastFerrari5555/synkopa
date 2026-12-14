import { describe, expect, it } from 'vitest';
import { encodeFrame, MAGIC, SCOPE_LEN, SPEC_BANDS, TelemetryDecoder } from '../api/telemetry';
import { sketchProject, mockCatalog } from '../api/mockData';
import { TOTAL_BEATS, type Clip } from '../api/types';
import { applyAll, OpError } from './applyOps';
import { clampMove, duplicateSpan, insertTrackOps, moveClips, paintCells, pasteClips, placeClipCopy, resizeClip, resizeClips, sliceAcross, sliceClip, slipClip, slipClips, slipRange, MIN_CLIP_LEN, stretchClip, stretchClips, swapTrackOps, moveTrackOps } from './clipOps';
import { eqCurve } from './eq';
import { exportRange, exportSeconds, fmtExportLen, songEnd } from './export';
import { fmtClock, fmtPos, panText, TapTracker, volText } from './format';
import { loadPreset, newFx, paramsMatch, presetInfo, presetList, pFmt, pNorm, pVal, resolvePreset } from './presets';
import { autoSnap, FREE_PER_BEAT, freeRound, snapFloor, snapLabel, snapRes, snapRound } from './snap';
import { snapStep } from './pattern';

const cat = mockCatalog();
const clip = (o: Partial<Clip>): Clip => ({ id: 1, track: 0, start: 0, len: 4, offset: 0, kind: 'pat', ref: 1, muted: false, gain: 0, fadeIn: 0, fadeOut: 0, pan: 0, norm: false, rev: false, ...o });

describe('playlist drawing from a picked clip', () => {
  it('places the same two-bar slice of a long sample, preserving its source offset and audio settings', () => {
    const original = clip({ kind: 'audio', ref: 8, start: 12, len: 8, offset: 40,
      stretch: 1.5, resample: true, pitch: 2, fadeIn: 0.1, fadeOut: 0.2, rev: true });
    const copy = placeClipCopy(original, 23, 3, 36);
    expect(copy).toEqual({ ...original, id: 23, track: 3, start: 36 });
    expect(original.start).toBe(12);
    expect(original.offset).toBe(40);
  });

  it('keeps the complete slice when drawing close to the end of the playlist', () => {
    const copy = placeClipCopy(clip({ kind: 'audio', len: 8, offset: 64 }), 24, 1, TOTAL_BEATS - 2);
    expect(copy.start).toBe(TOTAL_BEATS - 8);
    expect(copy.len).toBe(8);
    expect(copy.offset).toBe(64);
  });
});

describe('snap', () => {
  it('auto picks the smallest unit at least 10 px wide', () => {
    expect(autoSnap(40)).toBe(0.25);
    expect(autoSnap(39.9)).toBe(0.5);
    expect(autoSnap(22)).toBe(0.5);
    expect(autoSnap(10)).toBe(1);
    expect(autoSnap(6)).toBe(2);
    expect(autoSnap(4)).toBe(4);
    expect(autoSnap(1)).toBe(4);
  });
  it('auto goes down to 1/16 beat when zoomed in for detail', () => {
    expect(autoSnap(80)).toBe(0.125);
    expect(autoSnap(160)).toBe(1 / 16);
    expect(autoSnap(1024)).toBe(1 / 16);
    expect(snapLabel(-1, 160)).toBe('Snap: auto · 1/64');
    expect(snapLabel(0.125, 22)).toBe('Snap: 1/32');
  });
  it('labels show the resolved auto unit', () => {
    expect(snapLabel(-1, 22)).toBe('Snap: auto · 1/8');
    expect(snapLabel(-1, 60)).toBe('Snap: auto · 1/16');
    expect(snapLabel(-1, 5)).toBe('Snap: auto · 1/2');
    expect(snapLabel(4, 22)).toBe('Snap: bar');
  });
  it('rounds and floors', () => {
    expect(snapRes(-1, 22)).toBe(0.5);
    expect(snapRes(1, 22)).toBe(1);
    expect(snapRound(1.3, 0.5)).toBe(1.5);
    expect(snapFloor(1.9, 0.5)).toBe(1.5);
    expect(snapFloor(2, 0.5)).toBe(2);
    expect(snapRound(1.30001, 0)).toBe(1.30078125);
  });
  it('free positions (Alt, Snap: off) are 1/256 beat apart, in the Playlist and the Piano roll alike', () => {
    expect(FREE_PER_BEAT).toBe(256);
    const step = 1 / FREE_PER_BEAT;
    // every step of the free grid is reachable, and nothing lands between two of them
    expect(snapRound(2 + step, 0)).toBe(2 + step);
    expect(snapRound(2 + step * 0.4, 0)).toBe(2);
    expect(snapRound(2 + step * 0.6, 0)).toBe(2 + step);
    expect(snapFloor(2 + step * 3, 0)).toBe(2 + step * 3);
    // at least twice as fine as the 1/64 beat the Playlist had and the 1/128 the Piano roll had
    expect(step).toBeLessThanOrEqual(1 / 128 / 2);
    // positions written on the old grids are positions of the new one: old projects edit cleanly
    for (const old of [5 / 64, 7 / 128, 1001 / 64]) expect(freeRound(old)).toBe(old);
    // the roll counts steps (quarter beats): the same resolution
    expect(snapStep(1 + 1 / 64, 0)).toBe(1 + 1 / 64);
    expect(snapStep(1.3, 0) * 64 % 1).toBe(0);
    // a negative distance (a drag to the left) lands on the grid too
    expect(snapRound(-step * 2.6, 0)).toBe(-step * 3);
  });
});

describe('telemetry decoder', () => {
  it('round-trips a full frame', () => {
    const spec = Array.from({ length: SPEC_BANDS }, (_, i) => -i);
    const sc = Array.from({ length: SCOPE_LEN }, (_, i) => Math.sin(i));
    const buf = encodeFrame({
      seq: 42, beat: -2.5, playing: true, recording: true, previewing: false, inLevel: 0.5, previewPos: -1, cpu: 0.25,
      chordAuditionId: 91, chordAuditionPos: 1.25,
      ins: [{ id: 0, l: 0.1, r: 0.2, rl: 0.05, rr: 0.06 }, { id: 7, l: 0.3, r: 0.4, rl: 0.15, rr: 0.16 }],
      fx: [{ id: 904, inPeak: 0.6, outPeak: 0.7, grDb: -3, specIn: spec, specOut: spec.map(x => x - 1), scopeIn: sc, scopeOut: sc }],
      rec: { track: 5, clipStart: 16.25, seconds: 1.5, peakOffset: 100, peaks: [-0.5, 0.5, -0.25, 0.25] },
      isoLate: 3, isoDied: 1, isoRestarts: 1, isoId: 904,
    });
    const v = new DataView(buf);
    expect(v.getUint32(0, true)).toBe(MAGIC);
    const d = new TelemetryDecoder();
    expect(d.decode(buf)).toBe(true);
    const f = d.frame;
    expect(f.seq).toBe(42); expect(f.beat).toBe(-2.5);
    expect(f.playing).toBe(true); expect(f.recording).toBe(true); expect(f.previewing).toBe(false);
    expect(f.inLevel).toBeCloseTo(0.5); expect(f.cpu).toBeCloseTo(0.25); expect(f.previewPos).toBe(-1);
    expect(f.ins.get(7)).toEqual({ l: expect.closeTo(0.3), r: expect.closeTo(0.4), rl: expect.closeTo(0.15), rr: expect.closeTo(0.16) });
    expect(f.fxIds).toEqual([904]);
    const fx = d.fx.get(904)!;
    expect(fx.grDb).toBeCloseTo(-3); expect(fx.specIn[10]).toBe(-10); expect(fx.specOut[127]).toBe(-128);
    expect(fx.scopeOut[3]).toBeCloseTo(Math.sin(3));
    expect(f.rec).toMatchObject({ track: 5, clipStart: 16.25, peakOffset: 100, nPeaks: 2 });
    expect(Array.from(f.rec!.peaks)).toEqual([-0.5, 0.5, -0.25, 0.25]);
    expect(d.frame).toMatchObject({ chordAuditionId: 91, chordAuditionPos: 1.25, isoLate: 3, isoDied: 1, isoRestarts: 1, isoId: 904 });
    // drop the shed/hog/iso tail and the chord-audition block: the decoder defaults them all
    expect(d.decode(buf.slice(0, -8 - 16 - 20 - 8))).toBe(true);
    expect(d.frame).toMatchObject({ chordAuditionId: 0, chordAuditionPos: -1, sheds: 0, hogged: 0, isoDied: 0, isoId: 0 });
  });
  it('keeps the last analysis when a frame carries no fx, and rejects bad magic', () => {
    const d = new TelemetryDecoder();
    const base = { seq: 1, beat: 0, playing: false, recording: false, previewing: false, inLevel: 0, previewPos: -1, cpu: 0, ins: [], rec: null };
    d.decode(encodeFrame({ ...base, fx: [{ id: 1, inPeak: 1, outPeak: 1, grDb: 0, specIn: [], specOut: [], scopeIn: [], scopeOut: [] }] }));
    d.decode(encodeFrame({ ...base, seq: 2, fx: [] }));
    expect(d.frame.fxIds).toEqual([]);
    expect(d.fx.get(1)!.seq).toBe(1);
    expect(d.frame.rec).toBeNull();
    const bad = encodeFrame({ ...base, fx: [] }); new DataView(bad).setUint32(0, 1, true);
    expect(d.decode(bad)).toBe(false);
  });
  it('carries the output underrun count at the engine offset and reads 0 from older frames', () => {
    const base = { seq: 1, beat: 0, playing: false, recording: false, previewing: false, inLevel: 0, previewPos: -1, cpu: 0.5, ins: [], fx: [], rec: null };
    // The same layout crates/engine/tests/underruns.rs checks on the writer's side.
    const buf = encodeFrame({ ...base, underruns: 2 });
    expect(buf.byteLength).toBe(124);
    expect(new DataView(buf).getFloat64(44, true)).toBe(-1);
    expect(new DataView(buf).getUint32(52, true)).toBe(2);
    expect(new DataView(buf).getFloat64(60, true)).toBe(0);
    expect(new DataView(buf).getUint32(68, true)).toBe(0);
    const d = new TelemetryDecoder();
    expect(d.decode(buf)).toBe(true);
    expect(d.frame.underruns).toBe(2);
    expect(d.frame.sheds).toBe(0);
    expect(d.frame.hogged).toBe(0);
    expect(d.frame.hogId).toBe(0);
    expect(d.frame.isoDied).toBe(0);
    expect(d.frame.isoId).toBe(0);
    expect(d.decode(buf.slice(0, 52))).toBe(true);
    expect(d.frame.underruns).toBe(0);
    expect(d.frame.cpu).toBeCloseTo(0.5);
    expect(d.frame.patCount).toBe(0);
    expect(d.frame.patRec).toBeNull();
  });
  it('carries a pattern count-in and the pattern recording notes after the collisions (engine layout)', () => {
    const base = { seq: 1, beat: 0, playing: false, recording: false, previewing: false, inLevel: 0, previewPos: -1, cpu: 0, ins: [], fx: [], rec: null };
    const n = (step: number, len: number) => ({ ch: 77, key: 61, vel: 0.5, step, len });
    const patRec = { pattern: 9, serial: 3, offset: 1, done: [n(4, 2)], held: [n(20, 6.5)] };
    const buf = encodeFrame({ ...base, patCount: 2.5, patRec });
    // crates/engine/tests/underruns.rs `a_pattern_recordings_notes_follow_the_count_in`
    expect(buf.byteLength).toBe(68 + 4 + 12 + 4 + 20 + 4 + 20 + 8 + 16 + 20 + 8);
    const v = new DataView(buf);
    expect([v.getUint32(68, true), v.getUint32(72, true), v.getUint32(76, true), v.getUint32(80, true), v.getUint32(84, true)]).toEqual([1, 9, 3, 1, 1]);
    expect([v.getUint32(88, true), v.getUint32(92, true), v.getFloat32(96, true), v.getFloat32(100, true), v.getFloat32(104, true)]).toEqual([77, 61, 0.5, 4, 2]);
    const d = new TelemetryDecoder();
    expect(d.decode(buf)).toBe(true);
    expect(d.frame.patCount).toBe(2.5);
    expect(d.frame.patRec).toEqual(patRec);
    // a truncated note list is a malformed frame (past the 44 trailing shed/iso/drop bytes)
    expect(d.decode(buf.slice(0, buf.byteLength - 44 - 12))).toBe(false);
    expect(d.decode(buf.slice(0, buf.byteLength - 44 - 4))).toBe(false);
  });
});

describe('presets', () => {
  it('new effects load preset 0 and match it', () => {
    const f = newFx(cat, 10, 'comp', 128);
    expect(f.preset).toBe(0);
    expect(presetInfo(cat, f, 128)).toEqual({ idx: 0, name: 'Domyślny', mod: false });
  });
  it('a moved parameter shows the last preset as modified', () => {
    const f = loadPreset(cat, newFx(cat, 10, 'reverb', 128), 4, 128);
    expect(presetInfo(cat, f, 128).name).toBe('Ballada — długi plate');
    const g = { ...f, params: { ...f.params, mix: 40 } };
    expect(presetInfo(cat, g, 128)).toEqual({ idx: 4, name: 'Ballada — długi plate', mod: true });
  });
  it('tempo-synced delay presets store beats, so a tempo change keeps them matching', () => {
    const i = presetList(cat, 'delay').findIndex(p => p.name === 'Kropkowana 1/8');
    const r = resolvePreset(cat, 'delay', i, 120)!;
    expect(r.params.sync).toBe(0);
    expect(r.params.beats).toBeCloseTo(0.75);
    const f = loadPreset(cat, newFx(cat, 1, 'delay', 120), i, 120);
    expect(presetInfo(cat, f, 120).mod).toBe(false);
    expect(presetInfo(cat, f, 140).mod).toBe(false); // the echo follows the tempo, the preset still matches
  });
  it('EQ presets compare bands', () => {
    const f = loadPreset(cat, newFx(cat, 1, 'eq', 128), 1, 128);
    expect(presetInfo(cat, f, 128).name).toBe('Wokal — obecność');
    const bands = f.bands!.map(b => ({ ...b })); bands[2].g = -1;
    expect(paramsMatch({ params: f.params, bands }, resolvePreset(cat, 'eq', 1, 128)!)).toBe(false);
    expect(presetInfo(cat, { ...f, bands }, 128).mod).toBe(true);
  });
  it('stepping wraps around', () => {
    const f = newFx(cat, 1, 'limit', 128);
    expect(loadPreset(cat, f, -1, 128).preset).toBe(4);
    expect(loadPreset(cat, f, 5, 128).preset).toBe(0);
  });
  it('knob mapping is log where asked', () => {
    const ratio = cat.types.comp!.params.find(p => p.id === 'ratio')!;
    expect(pVal(ratio, pNorm(ratio, 4))).toBeCloseTo(4);
    expect(pNorm(ratio, Math.sqrt(20))).toBeCloseTo(0.5);
    expect(pFmt(ratio, 4)).toBe('4.0:1');
    const hi = cat.types.reverb!.params.find(p => p.id === 'hi')!;
    expect(pFmt(hi, 8000)).toBe('8.00 kHz');
  });
});

describe('op builders', () => {
  it('clamps group moves to the timeline and tracks', () => {
    const cs = [clip({ id: 1, start: 2, track: 1 }), clip({ id: 2, start: 8, track: 3 })];
    expect(clampMove(cs, -5, -3, 8)).toEqual([-2, -1]);
    expect(clampMove(cs, 5000, 10, 8)).toEqual([TOTAL_BEATS - 12, 4]);
    expect(moveClips(cs, 1, 1).map(c => [c.start, c.track])).toEqual([[3, 2], [9, 4]]);
  });
  it('slices inside only', () => {
    const c = clip({ start: 4, len: 8, offset: 1, fadeIn: 0.1, fadeOut: 0.2 });
    expect(sliceClip(c, 4, 9)).toBeNull();
    const [a, z] = sliceClip(c, 6, 9)!;
    expect([a.start, a.len, a.fadeOut]).toEqual([4, 2, 0]);
    expect([z.id, z.start, z.len, z.offset, z.fadeIn]).toEqual([9, 6, 6, 3, 0]);
  });
  it('slips the content inside the clip: start and length stay, the offset moves against the drag', () => {
    // 4 beats shown of a 10-beat sample, from beat 3 of it
    const c = clip({ kind: 'audio', start: 8, len: 4, offset: 3 });
    expect(slipRange(c, 10)).toEqual([0, 6]);
    // content dragged 1 beat later: the clip starts 1 beat earlier in the sample
    expect(slipClip(c, 1, 10)).toMatchObject({ start: 8, len: 4, offset: 2 });
    expect(slipClip(c, -2.5, 10)).toMatchObject({ start: 8, len: 4, offset: 5.5 });
    // nothing else changes, and a slip of nothing returns the clip itself
    expect({ ...slipClip(c, 1, 10), offset: 3 }).toEqual(c);
    expect(slipClip(c, 0, 10)).toBe(c);
  });
  it('a slip stops at the start and at the end of the content: no silence is uncovered', () => {
    const c = clip({ kind: 'audio', start: 8, len: 4, offset: 3 });
    expect(slipClip(c, 50, 10).offset).toBe(0); // the sample's start at the clip's start
    expect(slipClip(c, -50, 10).offset).toBe(6); // the sample's end at the clip's end
    // a clip that shows all of its content has nowhere to go
    const whole = clip({ kind: 'audio', start: 0, len: 10, offset: 0 });
    expect(slipRange(whole, 10)).toEqual([0, 0]);
    expect(slipClip(whole, 2, 10)).toBe(whole);
    // one that already reaches past its content (an older project) keeps its offset as the bound: it only moves back in
    const over = clip({ kind: 'audio', start: 0, len: 8, offset: 4 });
    expect(slipRange(over, 10)).toEqual([0, 4]);
    expect(slipClip(over, -3, 10)).toBe(over);
    expect(slipClip(over, 1, 10).offset).toBe(3);
  });
  it('a stretched clip slips in its stretched beats: the content is the stretched sample', () => {
    // a 10-beat sample at x2 is 20 beats of content; offset and length are on that axis
    const c = clip({ kind: 'audio', start: 0, len: 4, offset: 12, stretch: 2, warp: [{ at: 1, to: 2 }] });
    expect(slipRange(c, 20)).toEqual([0, 16]);
    const s = slipClip(c, -10, 20);
    expect(s).toMatchObject({ offset: 16, stretch: 2, len: 4 });
    expect(s.warp).toBe(c.warp); // pins sit on the source: they travel with the content, untouched
  });
  it('pattern and comp clips slip within their content; automation does not', () => {
    const pat = clip({ kind: 'pat', start: 4, len: 2, offset: 1 });
    expect(slipClip(pat, 0.5, 8).offset).toBe(0.5);
    expect(slipClip(pat, -100, 8).offset).toBe(6);
    expect(slipClip(clip({ kind: 'comp', start: 0, len: 2, offset: 0 }), -1, 6).offset).toBe(1);
    const au = clip({ kind: 'auto', start: 0, len: 4, offset: 0 });
    expect(slipRange(au, Infinity)).toBeNull();
    expect(slipClip(au, 1, Infinity)).toBe(au);
    // a pattern that is gone (no known length) is left alone too
    expect(slipRange(pat, Infinity)).toBeNull();
  });
  it('a selection slips by the same distance, each clip within its own content', () => {
    const a = clip({ id: 1, kind: 'audio', len: 4, offset: 3 }), b = clip({ id: 2, kind: 'audio', len: 4, offset: 0.5 }), p = clip({ id: 3, kind: 'pat', len: 2, offset: 1 });
    const lens: Record<number, number> = { 1: 10, 2: 10, 3: 8 };
    const out = slipClips([a, b, p], 1, c => lens[c.id]);
    expect(out.map(c => c.offset)).toEqual([2, 0, 0]); // b had only half a beat before its start
    expect(out.map(c => [c.start, c.len])).toEqual([a, b, p].map(c => [c.start, c.len]));
  });
  it('the shortest trim is a 128th note (half the old 1/16 beat)', () => {
    expect(MIN_CLIP_LEN).toBe(1 / 32);
    const c = clip({ kind: 'audio', start: 4, len: 1, offset: 0 });
    expect(resizeClip(c, 'r', 4, MIN_CLIP_LEN, 8).len).toBe(1 / 32);
    expect(resizeClip(c, 'l', 5, MIN_CLIP_LEN, 8)).toMatchObject({ start: 5 - 1 / 32, len: 1 / 32 });
  });
  it('resizes audio clips within the source', () => {
    const c = clip({ kind: 'audio', start: 4, len: 4, offset: 1 });
    expect(resizeClip(c, 'r', 20, 0.25, 6).len).toBe(5); // source is 6 beats, offset 1
    const l = resizeClip(c, 'l', 0, 0.25, 6);
    expect([l.start, l.offset, l.len]).toEqual([3, 0, 5]);
  });
  it('the slice line cuts every clip it crosses on the lanes it was dragged over, and only those', () => {
    const cs = [clip({ id: 1, track: 0, start: 0, len: 8 }), clip({ id: 2, track: 1, start: 2, len: 4 }), clip({ id: 3, track: 2, start: 0, len: 8 }), clip({ id: 4, track: 1, start: 8, len: 4 }), clip({ id: 5, track: 3, start: 0, len: 8 })];
    let next = 100;
    const out = sliceAcross(cs, 4, 2, 0, () => next++); // dragged upwards: lanes 0..2
    expect(out.map(c => [c.id, c.track, c.start, c.len])).toEqual([[1, 0, 0, 4], [100, 0, 4, 4], [2, 1, 2, 2], [101, 1, 4, 2], [3, 2, 0, 4], [102, 2, 4, 4]]);
    // a line that crosses nothing (clip edges, empty lanes) cuts nothing
    expect(sliceAcross(cs, 8, 0, 3, () => next++)).toEqual([]);
  });
  it('paint puts a clip in each free cell of the first clip\'s grid, left or right and on other lanes', () => {
    const first = { start: 8, len: 4, track: 1 }, taken = new Set(['1:0']);
    expect(paintCells(first, 9, 1, 4, 512, taken)).toEqual([]); // still over the first clip
    expect(paintCells(first, 13.5, 1, 4, 512, taken)).toEqual([{ track: 1, start: 12, key: '1:1' }]);
    expect(paintCells(first, 5, 1, 4, 512, taken)).toEqual([{ track: 1, start: 4, key: '1:-1' }]); // leftwards
    expect(paintCells(first, 9, 3, 4, 512, taken)).toEqual([{ track: 3, start: 8, key: '3:0' }]); // another lane
    expect(paintCells(first, 9, 9, 4, 512, taken)).toEqual([{ track: 3, start: 8, key: '3:0' }]); // past the last lane: the last one
    expect(paintCells(first, -2, 1, 4, 512, taken)).toEqual([]); // before the song's start
    expect(paintCells({ start: 10, len: 4, track: 1 }, 511, 1, 4, 512, taken)).toEqual([]); // would run past the end
  });
  it('never grows a clip that is shorter than the grid unit when its edge is dragged inwards', () => {
    // a quarter-beat slice, grid at half a beat
    const c = clip({ kind: 'pat', start: 4, len: 0.25 });
    // right edge dragged left: it stays (it used to jump out to the half-beat minimum)
    expect(resizeClip(c, 'r', 4.1, 0.5, Infinity)).toMatchObject({ start: 4, len: 0.25 });
    // left edge dragged right: the start stays (it used to move left)
    expect(resizeClip(c, 'l', 4.2, 0.5, Infinity)).toMatchObject({ start: 4, len: 0.25 });
    // outwards it still grows, and a longer clip still stops at the grid unit
    expect(resizeClip(c, 'r', 5, 0.5, Infinity).len).toBe(1);
    expect(resizeClip(clip({ kind: 'pat', start: 4, len: 2 }), 'r', 4.1, 0.5, Infinity).len).toBe(0.5);
    // with the Alt minimum (a 64th) a trim goes below the grid unit
    expect(resizeClip(clip({ kind: 'pat', start: 4, len: 2 }), 'r', 4.125, 1 / 16, Infinity).len).toBe(0.125);
  });
  it('stops a pattern clip\'s edges at the pattern\'s end and start (#245)', () => {
    // an 8-beat pattern
    const c = clip({ kind: 'pat', start: 4, len: 4, offset: 0 });
    expect(resizeClip(c, 'r', 40, 0.25, 8).len).toBe(8); // one pass, no loop
    expect(resizeClip(c, 'r', 10, 0.25, 8).len).toBe(6); // within it: as dragged
    // trimmed from the left: the window ends at the pattern's end
    const t = clip({ kind: 'pat', start: 4, len: 2, offset: 3 });
    expect(resizeClip(t, 'r', 40, 0.25, 8).len).toBe(5);
    // the left edge stops at the pattern's start (offset 0)
    expect(resizeClip(t, 'l', 0, 0.25, 8)).toMatchObject({ start: 1, offset: 0, len: 5 });
    // a clip already longer than its pattern (an older loop, a pattern since shortened) keeps
    // its length but cannot grow; it can still be shortened, and then not regrown past the pattern
    const loop = clip({ kind: 'pat', start: 0, len: 16, offset: 0 });
    expect(resizeClip(loop, 'r', 40, 0.25, 4).len).toBe(16);
    expect(resizeClip(loop, 'r', 6, 0.25, 4).len).toBe(6);
    expect(resizeClip(resizeClip(loop, 'r', 2, 0.25, 4), 'r', 40, 0.25, 4).len).toBe(4);
    // an empty pattern is one bar long: the cap is that bar
    expect(resizeClip(clip({ kind: 'pat', start: 0, len: 1 }), 'r', 40, 0.25, 4).len).toBe(4);
    // automation clips are not bounded
    expect(resizeClip(clip({ kind: 'auto', start: 0, len: 4 }), 'r', 40, 0.25, Infinity).len).toBe(40);
  });
  it('trims a selection together, each clip within its own limits', () => {
    const pat = clip({ id: 1, kind: 'pat', start: 0, len: 4 }), short = clip({ id: 2, kind: 'pat', start: 0, len: 1 });
    const audio = clip({ id: 3, kind: 'audio', start: 0, len: 4, offset: 0 });
    const out = resizeClips([pat, short, audio], 'r', 4, 0.25, c => (c.kind === 'audio' ? 6 : Infinity));
    expect(out.map(c => c.len)).toEqual([8, 5, 6]); // the audio clip stops at its source
    expect(resizeClips([pat, short], 'r', -2, 0.25, () => Infinity).map(c => c.len)).toEqual([2, 0.25]);
    expect(resizeClips([pat], 'l', 1, 0.25, () => Infinity).map(c => [c.start, c.len])).toEqual([[1, 3]]);
  });
  it('stretches an audio clip from the right edge, keeping the part of the source it shows', () => {
    const c = clip({ kind: 'audio', start: 4, len: 4, offset: 1 });
    const s = stretchClip(c, 'r', 12, 0.25, 0);
    expect([s.start, s.len, s.offset, s.stretch]).toEqual([4, 8, 2, 2]);
    // back to the original length is exactly unstretched again
    const back = stretchClip(s, 'r', 8, 0.25, 0);
    expect([back.start, back.len, back.offset, 'stretch' in back]).toEqual([4, 4, 1, false]);
  });
  it('stretches from the left edge with the end fixed', () => {
    const c = clip({ kind: 'audio', start: 4, len: 4, offset: 0 });
    const s = stretchClip(c, 'l', 2, 0.25, 0);
    expect([s.start, s.len, s.stretch]).toEqual([2, 6, 1.5]);
    // the start of the song limits it
    const z = stretchClip(c, 'l', -10, 0.25, 0);
    expect([z.start, z.len, z.stretch]).toEqual([0, 8, 2]);
  });
  it('keeps the stretch within 0.25..4', () => {
    const c = clip({ kind: 'audio', start: 0, len: 4, offset: 0, stretch: 2 });
    expect(stretchClip(c, 'r', 100, 0.25, 0).stretch).toBe(4);
    expect(stretchClip(c, 'r', 100, 0.25, 0).len).toBe(8);
    expect(stretchClip(c, 'r', 0, 0.25, 0).stretch).toBe(0.25);
    expect(stretchClip(c, 'r', 0, 0.25, 0).len).toBe(0.5);
    // the minimum length wins over a stretch the clip could still take
    expect(stretchClip(c, 'r', 0, 1, 0).len).toBe(1);
  });
  it('stretches a selection by the same factor', () => {
    const a = clip({ id: 1, kind: 'audio', start: 0, len: 4 }), b = clip({ id: 2, kind: 'audio', start: 8, len: 2, stretch: 0.5 });
    const out = stretchClips([a, b], 'r', 1.5, 0.25, () => 0);
    expect(out.map(c => [c.start, c.len, c.stretch])).toEqual([[0, 6, 1.5], [8, 3, 0.75]]);
    const left = stretchClips([b], 'l', 2, 0.25, () => 0);
    expect(left.map(c => [c.start, c.len])).toEqual([[6, 4]]);
  });
  it('the mock rejects stretches the engine rejects', () => {
    const p = sketchProject(cat);
    const pat = p.clips.find(c => c.kind === 'pat')!;
    expect(() => applyAll(p, [{ op: 'putClips', clips: [{ ...pat, stretch: 2 }] }])).toThrow(OpError);
    const audio: Clip = { ...pat, id: 9999, kind: 'audio', ref: p.sources[0].id };
    expect(() => applyAll(p, [{ op: 'putClips', clips: [{ ...audio, stretch: 5 }] }])).toThrow(OpError);
    expect(() => applyAll(p, [{ op: 'putClips', clips: [{ ...audio, stretch: Number.NaN }] }])).toThrow(OpError);
    expect(applyAll(p, [{ op: 'putClips', clips: [{ ...audio, stretch: 2 }] }]).clips.find(c => c.id === 9999)!.stretch).toBe(2);
  });
  it('duplicate span rounds up to the snap', () => {
    expect(duplicateSpan([clip({ start: 0, len: 3 })], 4)).toBe(4);
    expect(duplicateSpan([clip({ start: 1, len: 2 }), clip({ start: 4, len: 1 })], 1)).toBe(4);
  });
  it('pastes relative to the first clip', () => {
    let id = 100;
    const out = pasteClips([clip({ start: 8, track: 2 }), clip({ start: 10, track: 3 })], 0, 0, 8, () => id++);
    expect(out.map(c => [c.id, c.start, c.track])).toEqual([[100, 0, 0], [101, 2, 1]]);
  });
  it('moving a track up or down swaps the two lanes with their clips and keeps volume automation on its track', () => {
    const p = sketchProject(cat);
    const [t0, t1] = p.tracks, on0 = p.clips.filter(c => c.track === 0).map(c => c.id), on1 = p.clips.filter(c => c.track === 1).map(c => c.id);
    p.automations = [{ id: 9001, name: 'Vol', target: { kind: 'trackVol', id: t0.id }, points: [] } as unknown as NonNullable<typeof p.automations>[number]];
    const q = applyAll(p, swapTrackOps(p, 0, 1));
    expect(q.tracks.map(t => t.id)).toEqual(p.tracks.map(t => t.id)); // ids stay with their slots
    expect([q.tracks[0].name, q.tracks[1].name]).toEqual([t1.name, t0.name]);
    expect([q.tracks[0].insert, q.tracks[1].insert]).toEqual([t1.insert, t0.insert]);
    expect(q.clips.filter(c => c.track === 1).map(c => c.id).sort()).toEqual([...on0].sort());
    expect(q.clips.filter(c => c.track === 0).map(c => c.id).sort()).toEqual([...on1].sort());
    // the automation made for the first track now names the slot that holds it
    expect(q.automations![0].target).toEqual({ kind: 'trackVol', id: t1.id });
    // moving it back restores the project
    const back = applyAll(q, swapTrackOps(q, 1, 0)), byId = (cs: typeof p.clips) => [...cs].sort((a, b) => a.id - b.id);
    expect(back.tracks).toEqual(p.tracks);
    expect(byId(back.clips)).toEqual(byId(p.clips));
    expect(back.automations).toEqual(p.automations);
    expect(swapTrackOps(p, 0, 0)).toEqual([]);
    expect(swapTrackOps(p, 0, 99)).toEqual([]);
  });
  it('dragging a lane far moves it with its clips and automation; the lanes between shift; back again restores', () => {
    const p = sketchProject(cat);
    const names = p.tracks.map(t => t.name), ids = p.tracks.map(t => t.id);
    const on = (i: number) => p.clips.filter(c => c.track === i).map(c => c.id).sort();
    p.automations = [{ id: 9001, name: 'Vol', target: { kind: 'trackVol', id: ids[0] }, points: [] } as unknown as NonNullable<typeof p.automations>[number]];
    const q = applyAll(p, moveTrackOps(p, 0, 3));
    expect(q.tracks.map(t => t.id)).toEqual(ids);
    expect(q.tracks.slice(0, 5).map(t => t.name)).toEqual([names[1], names[2], names[3], names[0], names[4]]);
    expect(q.clips.filter(c => c.track === 3).map(c => c.id).sort()).toEqual(on(0));
    expect(q.clips.filter(c => c.track === 0).map(c => c.id).sort()).toEqual(on(1));
    expect(q.clips.filter(c => c.track === 4).map(c => c.id).sort()).toEqual(on(4)); // outside the move: untouched
    expect(q.automations![0].target).toEqual({ kind: 'trackVol', id: ids[3] });
    const back = applyAll(q, moveTrackOps(q, 3, 0)), byId = (cs: typeof p.clips) => [...cs].sort((a, b) => a.id - b.id);
    expect(back.tracks).toEqual(p.tracks);
    expect(byId(back.clips)).toEqual(byId(p.clips));
    expect(back.automations).toEqual(p.automations);
    // a move of one place is the same as a swap
    expect(applyAll(p, moveTrackOps(p, 2, 3)).tracks).toEqual(applyAll(p, swapTrackOps(p, 2, 3)).tracks);
    expect(moveTrackOps(p, 2, 2)).toEqual([]);
    expect(moveTrackOps(p, 0, 99)).toEqual([]);
  });
  it('inserting a track shifts lanes and clips (valid batch)', () => {
    const p = sketchProject(cat);
    const ops = insertTrackOps(p, 1, p.nextId);
    const q = applyAll(p, ops);
    expect(q.tracks.length).toBe(9);
    expect(q.tracks[1].name).toBe('Track 9');
    expect(q.tracks[2].name).toBe('Hats');
    expect(q.tracks.map(t => t.id)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, p.nextId]);
    expect(q.clips.find(c => c.id === 3)!.track).toBe(2);
    expect(q.clips.find(c => c.id === 1)!.track).toBe(0);
  });
  it('inserting a track keeps a volume automation on the lane it was made for', () => {
    const p = sketchProject(cat);
    const ids = p.tracks.map(t => t.id);
    const vol = (id: number) => ({ id: 9000 + id, name: 'Vol', target: { kind: 'trackVol', id }, points: [] }) as unknown as NonNullable<typeof p.automations>[number];
    p.automations = [vol(ids[0]), vol(ids[2])];
    const q = applyAll(p, insertTrackOps(p, 1, p.nextId));
    // lane 0 stays put; lane 2's envelope follows its lane down one slot; nothing points at the fresh lane
    expect(q.automations!.map(a => a.target)).toEqual([{ kind: 'trackVol', id: ids[0] }, { kind: 'trackVol', id: ids[3] }]);
    // the last lane's envelope lands on the appended track's id
    const last = ids[ids.length - 1];
    p.automations = [vol(last)];
    expect(applyAll(p, insertTrackOps(p, 1, p.nextId)).automations![0].target).toEqual({ kind: 'trackVol', id: p.nextId });
    // a lane above the insert keeps its own envelope untouched
    p.automations = [vol(ids[0])];
    expect(applyAll(p, insertTrackOps(p, 2, p.nextId)).automations![0].target).toEqual({ kind: 'trackVol', id: ids[0] });
  });
});

describe('mock op application', () => {
  it('is atomic', () => {
    const p = sketchProject(cat);
    expect(() => applyAll(p, [{ op: 'setBpm', bpm: 100 }, { op: 'removeInsert', id: 0 }])).toThrow(OpError);
    expect(p.bpm).toBe(128);
  });
  it('moves effects and bumps nextId', () => {
    const p = applyAll(sketchProject(cat), [{ op: 'moveFx', fxId: 902, to: 2 }, { op: 'putFx', insertId: 2, fx: newFx(cat, 5000, 'sat', 128) }]);
    expect(p.inserts[6].fx.map(f => f.id)).toEqual([903, 904, 902]);
    expect(p.nextId).toBe(5001);
  });
});

describe('formatting & eq', () => {
  it('formats', () => {
    expect(volText(0.7937)).toBe('0.0 dB');
    expect(volText(0)).toBe('-∞ dB');
    expect(panText(-0.25)).toBe('25L');
    // one notation: bar:beat:16th, counted from 1, in the status line and on the transport
    expect(fmtPos(5.5)).toBe('2:2:3');
    expect(fmtPos(0)).toBe('1:1:1');
    expect(fmtPos(4)).toBe('2:1:1');
    expect(fmtPos(1 / 3)).toBe('1:1:2.33'); // between 16ths: the fraction, not a floor
    expect(fmtPos(3.999)).toBe('2:1:1'); // rounding carries into the bar
    expect(fmtClock(5.5)).toBe('2:2:3');
    expect(fmtClock(5.6)).toBe('2:2:3'); // the counter shows the 16th being played
    expect(fmtClock(-1.2)).toBe('COUNT 2');
  });
  it('a flat EQ is flat and a bell peaks at its gain', () => {
    const bands = newFx(cat, 1, 'eq', 128).bands!;
    const fr = Float32Array.from([30, 100, 1000, 10000]);
    expect(Array.from(eqCurve(bands, 0, fr, new Float32Array(4))).every(v => Math.abs(v) < 0.05)).toBe(true);
    bands[3] = { ...bands[3], g: 6 };
    expect(eqCurve(bands, 0, Float32Array.from([1000]), new Float32Array(1))[0]).toBeCloseTo(6, 1);
  });
  it('TapTracker averages taps, cancels jitter and resets after pause', () => {
    const t = new TapTracker(8, 2000);
    expect(t.tap(1000)).toEqual({ bpm: null, count: 1, fresh: true });
    // 120 BPM = 500 ms per beat, with ±10 ms human jitter on intermediate taps
    expect(t.tap(1510, false).bpm).toBeCloseTo(117.65, 1);
    expect(t.tap(1990, false).bpm).toBeCloseTo(121.21, 1);
    expect(t.tap(2500, true)).toEqual({ bpm: 120, count: 4, fresh: false });
    // after > 2000 ms pause, starts a fresh tap sequence
    expect(t.tap(5000)).toEqual({ bpm: null, count: 1, fresh: true });
    expect(t.tap(5400)).toEqual({ bpm: 150, count: 2, fresh: false });
  });
});

describe('song end', () => {
  const clip = (start: number, len: number) => ({ start, len }) as never;
  it('is the bar the last clip ends in, at least one bar', () => {
    expect(songEnd({ clips: [] })).toBe(4);
    expect(songEnd({ clips: [clip(0, 16)] })).toBe(16);
    expect(songEnd({ clips: [clip(0, 13)] })).toBe(16);
  });
  it('does not add a bar for an audio file a hair longer than its bars', () => {
    expect(songEnd({ clips: [clip(0, 16.05)] })).toBe(16);
    expect(songEnd({ clips: [clip(0, 16.2)] })).toBe(16);
    expect(songEnd({ clips: [clip(0, 16.5)] })).toBe(20);
  });
  it('keeps the bar of a clip that starts in it, however short', () => {
    expect(songEnd({ clips: [clip(0, 16), clip(16, 0.1)] })).toBe(20);
  });
});

describe('export range', () => {
  it('uses song by default and loop when asked', () => {
    const p = sketchProject(cat);
    expect(songEnd(p)).toBe(32);
    expect(exportRange(p, false)).toEqual({ from: 0, to: 32 });
    expect(exportRange(p, true)).toEqual({ from: 0, to: 32 });
    p.loop = { a: 4, b: 12 };
    expect(exportRange(p, false)).toEqual({ from: 0, to: 32 });
    expect(exportRange(p, true)).toEqual({ from: 4, to: 12 });
    expect(exportSeconds(0, 32, 128, 2)).toBeCloseTo(17, 5);
    // with tempo points the estimate integrates the map, like the render
    expect(exportSeconds(0, 8, 120, 0, [{ beat: 4, bpm: 240 }])).toBeCloseTo(3, 5);
    expect(exportSeconds(0, 8, 60, 0, [{ beat: 0, bpm: 60, ramp: true }, { beat: 8, bpm: 120 }])).toBeCloseTo(8 * Math.log(2), 3);
    // a range that starts past a point never reaches back before it (loop estimates)
    expect(exportSeconds(6, 8, 120, 0, [{ beat: 4, bpm: 240 }])).toBeCloseTo(0.5, 5);
    // a range that starts mid-ramp counts only its own stretch of the ramp
    const halfRamp = [{ beat: 0, bpm: 60, ramp: true }, { beat: 4, bpm: 120 }] as const;
    expect(exportSeconds(2, 4, 120, 0, [...halfRamp])).toBeCloseTo(4 * Math.log(4 / 3), 3);
    // and a range ending mid-ramp backs the later part out the same way
    expect(exportSeconds(0, 2, 120, 0, [...halfRamp])).toBeCloseTo(4 * Math.log(1.5), 3);
    expect(fmtExportLen(17)).toBe('17 s');
    expect(fmtExportLen(75)).toBe('1:15');
  });
});
