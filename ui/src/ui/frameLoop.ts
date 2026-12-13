// The one requestAnimationFrame loop. Everything that animates (playhead, clock, meters,
// effect visualisations) registers a task here and writes straight to canvas/DOM.
import { theme } from './theme';
import { dprOf, frameHost, listenAll, onSurfaceRemoved } from './surfaces';

export type FrameTask = (now: number) => void;

const tasks = new Set<FrameTask>();
let pendingHost: Window | null = null;
let pendingId = 0;

// Work time per frame, for the performance check (window.__wavePerf).
const N = 600;
const work = new Float32Array(N);
const gaps = new Float32Array(N);
let wi = 0, wn = 0, lastStart = 0;

// Unit tests run in a stubbed DOM without requestAnimationFrame: nothing pumps the loop there
// and tasks simply never fire.
function schedule(host = frameHost() ?? (typeof window === 'undefined' ? null : window)) {
  pendingHost = host;
  if (typeof host?.requestAnimationFrame !== 'function') return;
  pendingId = host.requestAnimationFrame(frame);
}

function moveFrame() {
  const host = frameHost() ?? (typeof window === 'undefined' ? null : window);
  if (!host || !pendingHost || pendingHost === host) return;
  try { pendingHost.cancelAnimationFrame?.(pendingId); } catch { /* the popup already closed */ }
  schedule(host);
}

listenAll('visibilitychange', moveFrame);
onSurfaceRemoved(moveFrame);

function frame() {
  schedule();
  // Tasks get performance.now(), not the rAF timestamp: telemetry arrival times are taken with
  // performance.now() too, and some webviews (WebKitGTK) use a different base for rAF stamps.
  const t0 = performance.now();
  for (const t of tasks) {
    try { t(t0); } catch (e) { console.error(e); }
  }
  const t1 = performance.now();
  work[wi] = t1 - t0;
  gaps[wi] = lastStart ? t0 - lastStart : 16.7;
  lastStart = t0;
  wi = (wi + 1) % N; wn = Math.min(N, wn + 1);
}

export function addFrameTask(t: FrameTask): () => void {
  tasks.add(t);
  if (!pendingHost) schedule();
  return () => { tasks.delete(t); };
}

function stats(a: Float32Array) {
  const v = Array.from(a.subarray(0, wn)).sort((x, y) => x - y);
  if (!v.length) return { avg: 0, p95: 0, max: 0 };
  return { avg: v.reduce((s, x) => s + x, 0) / v.length, p95: v[Math.floor(v.length * 0.95)], max: v[v.length - 1] };
}

if (typeof window !== 'undefined') (window as unknown as { __wavePerf: unknown }).__wavePerf = {
  reset() { wi = 0; wn = 0; lastStart = 0; },
  get work() { return stats(work); },
  get gaps() { return stats(gaps); },
  get frames() { return wn; },
};

/** Size a canvas backing store to its CSS box × devicePixelRatio. Returns true if it changed. */
export function fitCanvas(cv: HTMLCanvasElement, W: number, H: number): boolean {
  const dpr = dprOf(cv);
  const w = Math.max(1, Math.round(W * dpr)), h = Math.max(1, Math.round(H * dpr));
  if (cv.width === w && cv.height === h) return false;
  cv.width = w; cv.height = h;
  return true;
}

let scratch: HTMLCanvasElement | null = null;
/**
 * Moves a canvas's pixels by (`dx`, `dy`) device px; what is uncovered becomes transparent.
 * Goes through a scratch canvas: Chromium's software (non-GPU) canvas clears a canvas drawn onto
 * itself with `copy` before reading it, which left the playlist blank but for the newly drawn
 * strips after a scroll. One scratch canvas, sized to the largest canvas shifted (a playlist tile).
 */
export function shiftCanvas(cv: HTMLCanvasElement, dx: number, dy: number) {
  const s = scratch ??= document.createElement('canvas');
  if (s.width < cv.width || s.height < cv.height) { s.width = Math.max(s.width, cv.width); s.height = Math.max(s.height, cv.height); }
  const sg = s.getContext('2d')!, g = cv.getContext('2d')!;
  sg.setTransform(1, 0, 0, 1, 0, 0);
  sg.globalCompositeOperation = 'copy';
  sg.drawImage(cv, 0, 0);
  g.save();
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.clearRect(0, 0, cv.width, cv.height);
  g.drawImage(s, 0, 0, cv.width, cv.height, dx, dy, cv.width, cv.height);
  g.restore();
}

/** Bumped when web fonts finish loading, so canvases drawn with fallback glyphs redraw. */
export const fonts = { epoch: 0 };
if (typeof document !== 'undefined' && document.fonts) {
  document.fonts.ready.then(() => { fonts.epoch++; });
  document.fonts.addEventListener('loadingdone', () => { fonts.epoch++; });
}

/** Offscreen layer cache: re-rendered only when `key` changes. */
export class Layer {
  cv: HTMLCanvasElement | OffscreenCanvas | null = null;
  key = '';
  get(W: number, H: number, key: string, draw: (g: CanvasRenderingContext2D, W: number, H: number) => void, dpr = window.devicePixelRatio || 1) {
    const fullKey = key + '|' + W + 'x' + H + '@' + dpr + '#' + fonts.epoch + 't' + theme.epoch;
    if (this.cv && this.key === fullKey) return this.cv;
    if (!this.cv) this.cv = document.createElement('canvas');
    const cv = this.cv as HTMLCanvasElement;
    const w = Math.max(1, Math.round(W * dpr)), h = Math.max(1, Math.round(H * dpr));
    if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; }
    const g = cv.getContext('2d')!;
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, w, h);
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    draw(g, W, H);
    this.key = fullKey;
    return cv;
  }
}
