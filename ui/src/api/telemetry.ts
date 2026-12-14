// Binary telemetry frame (little-endian), see docs/architecture.md.
//
//   u32 magic 'WAVT' · u32 seq · f64 beat · u8 flags · u8 pad · u16 pad
//   f32 inLevel · f32 previewPos · f32 cpu
//   u32 nIns × {u32 insertId, f32 peakL, f32 peakR, f32 rmsL, f32 rmsR}
//   u32 nFx  × {u32 fxId, f32 inPeak, f32 outPeak, f32 grDb, f32 meters[32], f32 specIn[128], f32 specOut[128], f32 scopeIn[256], f32 scopeOut[256],
//               u32 nXy, f32 xy[2*nXy] (interleaved L, R of the newest output samples; Stereo and Analyzer only)}
//   u32 rec (0 | 1 + {u32 track, f64 clipStart, f32 seconds, u32 peakOffset, u32 nPeaks, f32 peaks[2*nPeaks]})
//   f64 patBeat (beats into the pattern the loop preview plays; −1 = stopped; absent in old frames)
//   u32 underruns (output underruns since the engine started: late callbacks + driver xruns; absent in old frames)
//   u32 nCol × {u32 masker, u32 protect, f32 lo, f32 hi, f32 center, f32 overlap, f32 keyDb} (mix assistant; absent = none)
//   f64 patCount (beats of count-in left before the pattern loop starts; 0 = none; absent in old frames)
//   u32 patRec (0 | 1 + {u32 pattern, u32 serial, u32 offset, u32 nDone × note, u32 nHeld × note}): a pattern
//       recording's notes — the finished ones not sent before (from index `offset` of the take) and the held ones,
//       each note {u32 channel, u32 key, f32 velocity 0..1, f32 step, f32 len (steps)}
//   u32 chordAuditionId · f32 chordAuditionPos (last audition to reach audio, seconds or -1)
//   u32 sheds · u32 hogged · u64 hogId (realtime shed count, watchdog-muted fx count and last muted id; absent in old frames)
//   u32 isoLate · u32 isoDied · u32 isoRestarts · u64 isoId (process-isolated plugins: late blocks, worker
//       deaths, respawns and the last crashed instance's id; absent in old frames)
//   u32 noteDrops · u32 isoDropped (notes lost to full plugin event schedules / remote rt rings)
//
// The decoder writes into long-lived objects so a 60 Hz stream does not allocate per frame.

export const MAGIC = 0x54564157;
export const SPEC_BANDS = 128;
export const SCOPE_LEN = 256;
const FX_BYTES = 148 + 4 * (2 * SPEC_BANDS + 2 * SCOPE_LEN);
/** Most X/Y pairs the engine sends (analysis.rs `XY`). */
export const XY_MAX = 1024;

export interface FxFrame {
  id: number;
  inPeak: number; outPeak: number; grDb: number;
  /** per-type live readings (pitch, envelope, …), see docs/architecture.md */
  meters: Float32Array;
  specIn: Float32Array; specOut: Float32Array; scopeIn: Float32Array; scopeOut: Float32Array;
  /** Interleaved L, R output samples for a vectorscope (`xyN` pairs valid; 0 for most effects). */
  xy: Float32Array; xyN: number;
  /** Telemetry seq of the last analysis frame that carried this fx. */
  seq: number;
  /** performance.now() when that frame was decoded (for time-based, de-jittered scrolling). */
  at: number;
}

export interface RecFrame {
  track: number; clipStart: number; seconds: number; peakOffset: number; nPeaks: number;
  peaks: Float32Array; // view of length 2*nPeaks (reused buffer)
}

/** A note of a pattern recording, in the pattern's steps as it will land (engine `PatRecFrame`). */
export interface RecNoteF { ch: number; key: number; vel: number; step: number; len: number }
/** A pattern recording's notes in one frame: `done` are the finished notes from index `offset` of take `serial`. */
export interface PatRecF { pattern: number; serial: number; offset: number; done: RecNoteF[]; held: RecNoteF[] }

/** A mix assistant collision: `masker` covers `protect` in `lo`..`hi` Hz (crates/engine/src/masking.rs). */
export interface Collision { masker: number; protect: number; lo: number; hi: number; center: number; overlap: number; keyDb: number }

export interface Frame {
  seq: number; beat: number;
  playing: boolean; recording: boolean; previewing: boolean;
  inLevel: number; previewPos: number; cpu: number;
  /** Last chord audition that reached audio, and its cursor (-1 when inactive). */
  chordAuditionId: number; chordAuditionPos: number;
  /** Pattern loop preview position in beats, −1 when stopped. */
  patBeat: number;
  /** Output underruns since the engine started (never decreases; the UI keeps its own reset). */
  underruns: number;
  /** Mix assistant collisions, worst first. A new array only when they changed (compare by identity). */
  collisions: Collision[];
  /** Beats of count-in left before the pattern loop starts (a pattern recording), 0 = none. */
  patCount: number;
  /** The pattern recording's notes in this frame, or null when none runs. */
  patRec: PatRecF | null;
  /** Per insert: peak L/R since the last frame, and the smoothed RMS L/R (engine-side ballistics). */
  ins: Map<number, { l: number; r: number; rl: number; rr: number }>;
  /** fx present in *this* frame (analysis frames only). */
  fxIds: number[];
  rec: RecFrame | null;
  /** Realtime sheds: times the engine muted itself to survive a blown CPU budget (0 = none). */
  sheds: number;
  /** Effects the hog watchdog muted for repeatedly missing the deadline (0 = none). */
  hogged: number;
  /** Id of the last watchdog-muted effect (0 = none). */
  hogId: number;
  /** Blocks a process-isolated plugin answered too late (silence went out). */
  isoLate: number;
  /** Hosted-plugin worker deaths since start (0 = none). */
  isoDied: number;
  /** Workers that came back with their last saved state. */
  isoRestarts: number;
  /** Id of the last instance whose worker died (0 = none). */
  isoId: number;
  /** Notes plugin instruments never played: their event schedules were full (0 = none). */
  noteDrops: number;
  /** Notes/CCs remote workers dropped with their realtime ring full (0 = none). */
  isoDropped: number;
}

export class TelemetryDecoder {
  frame: Frame = {
    seq: 0, beat: 0, playing: false, recording: false, previewing: false,
    inLevel: 0, previewPos: -1, cpu: 0, chordAuditionId: 0, chordAuditionPos: -1,
    patBeat: -1, underruns: 0, collisions: [], patCount: 0, patRec: null, ins: new Map(), fxIds: [], rec: null,
    sheds: 0, hogged: 0, hogId: 0,
    isoLate: 0, isoDied: 0, isoRestarts: 0, isoId: 0,
    noteDrops: 0, isoDropped: 0,
  };
  /** Latest analysis per fx id (persists across frames that carry no fx). */
  fx = new Map<number, FxFrame>();
  private recBuf = new Float32Array(1024);
  private recObj: RecFrame = { track: 0, clipStart: 0, seconds: 0, peakOffset: 0, nPeaks: 0, peaks: new Float32Array(0) };

  /** Returns false (and leaves state untouched) for a malformed frame. */
  decode(buf: ArrayBuffer): boolean {
    if (buf.byteLength < 36) return false;
    const v = new DataView(buf);
    if (v.getUint32(0, true) !== MAGIC) return false;
    const f = this.frame;
    try {
      f.seq = v.getUint32(4, true);
      f.beat = v.getFloat64(8, true);
      const flags = v.getUint8(16);
      f.playing = (flags & 1) !== 0;
      f.recording = (flags & 2) !== 0;
      f.previewing = (flags & 4) !== 0;
      f.inLevel = v.getFloat32(20, true);
      f.previewPos = v.getFloat32(24, true);
      f.cpu = v.getFloat32(28, true);
      let o = 32;
      const nIns = v.getUint32(o, true); o += 4;
      for (let i = 0; i < nIns; i++) {
        const id = v.getUint32(o, true);
        let e = f.ins.get(id);
        if (!e) { e = { l: 0, r: 0, rl: 0, rr: 0 }; f.ins.set(id, e); }
        e.l = v.getFloat32(o + 4, true);
        e.r = v.getFloat32(o + 8, true);
        e.rl = v.getFloat32(o + 12, true);
        e.rr = v.getFloat32(o + 16, true);
        o += 20;
      }
      const nFx = v.getUint32(o, true); o += 4;
      f.fxIds.length = 0;
      for (let i = 0; i < nFx; i++) {
        if (o + FX_BYTES > buf.byteLength) return false;
        const id = v.getUint32(o, true);
        let e = this.fx.get(id);
        if (!e) {
          e = { id, inPeak: 0, outPeak: 0, grDb: 0, seq: 0, at: 0, meters: new Float32Array(32),
            specIn: new Float32Array(SPEC_BANDS), specOut: new Float32Array(SPEC_BANDS),
            scopeIn: new Float32Array(SCOPE_LEN), scopeOut: new Float32Array(SCOPE_LEN), xy: new Float32Array(0), xyN: 0 };
          this.fx.set(id, e);
        }
        e.inPeak = v.getFloat32(o + 4, true);
        e.outPeak = v.getFloat32(o + 8, true);
        e.grDb = v.getFloat32(o + 12, true);
        o += 16;
        o = readF32(v, o, e.meters);
        o = readF32(v, o, e.specIn);
        o = readF32(v, o, e.specOut);
        o = readF32(v, o, e.scopeIn);
        o = readF32(v, o, e.scopeOut);
        const nXy = Math.min(XY_MAX, v.getUint32(o, true)); o += 4;
        if (o + nXy * 8 > buf.byteLength) return false;
        if (e.xy.length < 2 * nXy) e.xy = new Float32Array(2 * XY_MAX);
        for (let k = 0; k < 2 * nXy; k++) e.xy[k] = v.getFloat32(o + k * 4, true);
        o += nXy * 8; e.xyN = nXy;
        e.seq = f.seq;
        e.at = typeof performance !== 'undefined' ? performance.now() : 0;
        f.fxIds.push(id);
      }
      const rec = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      if (rec === 1) {
        const r = this.recObj;
        r.track = v.getUint32(o, true);
        r.clipStart = v.getFloat64(o + 4, true);
        r.seconds = v.getFloat32(o + 12, true);
        r.peakOffset = v.getUint32(o + 16, true);
        r.nPeaks = v.getUint32(o + 20, true);
        o += 24;
        const n = r.nPeaks * 2;
        if (o + n * 4 > buf.byteLength) return false;
        if (this.recBuf.length < n) this.recBuf = new Float32Array(Math.max(n, this.recBuf.length * 2));
        for (let i = 0; i < n; i++) this.recBuf[i] = v.getFloat32(o + i * 4, true);
        r.peaks = this.recBuf.subarray(0, n);
        f.rec = r;
        o += n * 4;
      } else f.rec = null;
      f.patBeat = o + 8 <= buf.byteLength ? v.getFloat64(o, true) : -1; o += 8;
      f.underruns = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      const nCol = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      if (nCol && o + nCol * 28 > buf.byteLength) return false;
      // usually the same few entries every frame: build a new array only when something moved
      // by more than display precision, so readers can compare by identity
      const cur = f.collisions;
      let same = cur.length === nCol;
      for (let i = 0; same && i < nCol; i++) {
        const b = o + i * 28, c = cur[i];
        same = c.masker === v.getUint32(b, true) && c.protect === v.getUint32(b + 4, true)
          && Math.abs(c.lo - v.getFloat32(b + 8, true)) < 0.5 && Math.abs(c.hi - v.getFloat32(b + 12, true)) < 0.5;
      }
      if (!same) {
        const next: Collision[] = [];
        for (let i = 0; i < nCol; i++) {
          const b = o + i * 28;
          next.push({ masker: v.getUint32(b, true), protect: v.getUint32(b + 4, true), lo: v.getFloat32(b + 8, true), hi: v.getFloat32(b + 12, true),
            center: v.getFloat32(b + 16, true), overlap: v.getFloat32(b + 20, true), keyDb: v.getFloat32(b + 24, true) });
        }
        f.collisions = next;
      } else {
        // overlap and key level drift slowly: refresh them in place (no new array)
        for (let i = 0; i < nCol; i++) { const b = o + i * 28; cur[i].center = v.getFloat32(b + 16, true); cur[i].overlap = v.getFloat32(b + 20, true); cur[i].keyDb = v.getFloat32(b + 24, true); }
      }
      o += nCol * 28;
      f.patCount = o + 8 <= buf.byteLength ? v.getFloat64(o, true) : 0; o += 8;
      const pr = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      if (pr === 1) {
        if (o + 16 > buf.byteLength) return false;
        const r: PatRecF = { pattern: v.getUint32(o, true), serial: v.getUint32(o + 4, true), offset: v.getUint32(o + 8, true), done: [], held: [] };
        o += 12;
        for (const list of [r.done, r.held]) {
          const n = v.getUint32(o, true); o += 4;
          if (o + n * 20 > buf.byteLength) return false;
          for (let i = 0; i < n; i++, o += 20) {
            list.push({ ch: v.getUint32(o, true), key: v.getUint32(o + 4, true), vel: v.getFloat32(o + 8, true), step: v.getFloat32(o + 12, true), len: v.getFloat32(o + 16, true) });
          }
        }
        f.patRec = r;
      } else f.patRec = null;
      if (o < buf.byteLength && o + 8 > buf.byteLength) return false;
      f.chordAuditionId = o + 8 <= buf.byteLength ? v.getUint32(o, true) : 0;
      f.chordAuditionPos = o + 8 <= buf.byteLength ? v.getFloat32(o + 4, true) : -1;
      o += 8;
      f.sheds = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      f.hogged = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      f.hogId = o + 8 <= buf.byteLength ? Number(v.getBigUint64(o, true)) : 0; o += 8;
      f.isoLate = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      f.isoDied = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      f.isoRestarts = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      f.isoId = o + 8 <= buf.byteLength ? Number(v.getBigUint64(o, true)) : 0; o += 8;
      f.noteDrops = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0; o += 4;
      f.isoDropped = o + 4 <= buf.byteLength ? v.getUint32(o, true) : 0;
    } catch {
      return false;
    }
    return true;
  }
}

function readF32(v: DataView, o: number, out: Float32Array): number {
  for (let i = 0; i < out.length; i++) out[i] = v.getFloat32(o + i * 4, true);
  return o + out.length * 4;
}

// ---- encoder (used by the in-browser mock backend and tests) ----

export interface EncFx {
  id: number; inPeak: number; outPeak: number; grDb: number; meters?: ArrayLike<number>;
  specIn: ArrayLike<number>; specOut: ArrayLike<number>; scopeIn: ArrayLike<number>; scopeOut: ArrayLike<number>;
  /** interleaved L, R pairs */
  xy?: ArrayLike<number>;
}
export interface EncFrame {
  seq: number; beat: number; playing: boolean; recording: boolean; previewing: boolean;
  inLevel: number; previewPos: number; cpu: number;
  chordAuditionId?: number; chordAuditionPos?: number;
  patBeat?: number;
  underruns?: number;
  collisions?: Collision[];
  patCount?: number;
  patRec?: PatRecF | null;
  sheds?: number;
  hogged?: number;
  hogId?: number;
  isoLate?: number;
  isoDied?: number;
  noteDrops?: number;
  isoDropped?: number;
  isoRestarts?: number;
  isoId?: number;
  ins: { id: number; l: number; r: number; rl?: number; rr?: number }[];
  fx: EncFx[];
  rec: null | { track: number; clipStart: number; seconds: number; peakOffset: number; peaks: ArrayLike<number> };
}

export function encodeFrame(f: EncFrame): ArrayBuffer {
  const recBytes = f.rec ? 24 + f.rec.peaks.length * 4 : 0;
  const xyBytes = f.fx.reduce((a, e) => a + (e.xy?.length ?? 0) * 4, 0);
  const nCol = f.collisions?.length ?? 0;
  const prBytes = f.patRec ? 12 + 8 + (f.patRec.done.length + f.patRec.held.length) * 20 : 0;
  const size = 36 + f.ins.length * 20 + 4 + f.fx.length * FX_BYTES + xyBytes + 4 + recBytes + 8 + 4 + 4 + nCol * 28 + 8 + 4 + prBytes + 8 + 16 + 20 + 8;
  const buf = new ArrayBuffer(size);
  const v = new DataView(buf);
  v.setUint32(0, MAGIC, true);
  v.setUint32(4, f.seq >>> 0, true);
  v.setFloat64(8, f.beat, true);
  v.setUint8(16, (f.playing ? 1 : 0) | (f.recording ? 2 : 0) | (f.previewing ? 4 : 0));
  v.setFloat32(20, f.inLevel, true);
  v.setFloat32(24, f.previewPos, true);
  v.setFloat32(28, f.cpu, true);
  let o = 32;
  v.setUint32(o, f.ins.length, true); o += 4;
  for (const e of f.ins) {
    v.setUint32(o, e.id, true); v.setFloat32(o + 4, e.l, true); v.setFloat32(o + 8, e.r, true);
    v.setFloat32(o + 12, e.rl ?? 0, true); v.setFloat32(o + 16, e.rr ?? 0, true);
    o += 20;
  }
  v.setUint32(o, f.fx.length, true); o += 4;
  const w = (a: ArrayLike<number>, n: number) => { for (let i = 0; i < n; i++) v.setFloat32(o + i * 4, a[i] ?? 0, true); o += n * 4; };
  for (const e of f.fx) {
    v.setUint32(o, e.id, true); v.setFloat32(o + 4, e.inPeak, true); v.setFloat32(o + 8, e.outPeak, true); v.setFloat32(o + 12, e.grDb, true);
    o += 16;
    w(e.meters ?? [], 32);
    w(e.specIn, SPEC_BANDS); w(e.specOut, SPEC_BANDS); w(e.scopeIn, SCOPE_LEN); w(e.scopeOut, SCOPE_LEN);
    const nXy = (e.xy?.length ?? 0) >> 1;
    v.setUint32(o, nXy, true); o += 4;
    if (nXy) w(e.xy!, 2 * nXy);
  }
  if (f.rec) {
    v.setUint32(o, 1, true); o += 4;
    v.setUint32(o, f.rec.track, true);
    v.setFloat64(o + 4, f.rec.clipStart, true);
    v.setFloat32(o + 12, f.rec.seconds, true);
    v.setUint32(o + 16, f.rec.peakOffset, true);
    v.setUint32(o + 20, f.rec.peaks.length / 2, true);
    o += 24;
    w(f.rec.peaks, f.rec.peaks.length);
  } else {
    v.setUint32(o, 0, true); o += 4;
  }
  v.setFloat64(o, f.patBeat ?? -1, true); o += 8;
  v.setUint32(o, (f.underruns ?? 0) >>> 0, true); o += 4;
  v.setUint32(o, nCol, true); o += 4;
  for (const c of f.collisions ?? []) {
    v.setUint32(o, c.masker, true); v.setUint32(o + 4, c.protect, true); v.setFloat32(o + 8, c.lo, true); v.setFloat32(o + 12, c.hi, true);
    v.setFloat32(o + 16, c.center, true); v.setFloat32(o + 20, c.overlap, true); v.setFloat32(o + 24, c.keyDb, true);
    o += 28;
  }
  v.setFloat64(o, f.patCount ?? 0, true); o += 8;
  const pr = f.patRec;
  v.setUint32(o, pr ? 1 : 0, true); o += 4;
  if (pr) {
    v.setUint32(o, pr.pattern, true); v.setUint32(o + 4, pr.serial >>> 0, true); v.setUint32(o + 8, pr.offset, true); o += 12;
    for (const list of [pr.done, pr.held]) {
      v.setUint32(o, list.length, true); o += 4;
      for (const n of list) {
        v.setUint32(o, n.ch, true); v.setUint32(o + 4, n.key, true); v.setFloat32(o + 8, n.vel, true); v.setFloat32(o + 12, n.step, true); v.setFloat32(o + 16, n.len, true);
        o += 20;
      }
    }
  }
  v.setUint32(o, f.chordAuditionId ?? 0, true);
  v.setFloat32(o + 4, f.chordAuditionPos ?? -1, true);
  o += 8;
  v.setUint32(o, (f.sheds ?? 0) >>> 0, true); o += 4;
  v.setUint32(o, (f.hogged ?? 0) >>> 0, true); o += 4;
  v.setBigUint64(o, BigInt(f.hogId ?? 0), true); o += 8;
  v.setUint32(o, (f.isoLate ?? 0) >>> 0, true); o += 4;
  v.setUint32(o, (f.isoDied ?? 0) >>> 0, true); o += 4;
  v.setUint32(o, (f.isoRestarts ?? 0) >>> 0, true); o += 4;
  v.setBigUint64(o, BigInt(f.isoId ?? 0), true); o += 8;
  v.setUint32(o, (f.noteDrops ?? 0) >>> 0, true); o += 4;
  v.setUint32(o, (f.isoDropped ?? 0) >>> 0, true);
  return buf;
}
