// Pointer drag helper: window-level move/up listeners plus a forced cursor while dragging.
import { clamp } from '../lib/format';
import { edgeSpeed } from '../lib/viewNav';
import { listenAll, listenGesture } from './surfaces';

/**
 * Force `cursor` on the whole page until `null`: a drag shows its own cursor (a closed hand while
 * something is held) even over elements that set their own, such as a canvas showing `grab` on hover.
 * A body cursor alone loses to those (styles.css `html.dragcur`).
 */
export function dragCursor(cursor: string | null) {
  const el = document.documentElement;
  if (cursor) { el.style.setProperty('--drag-cursor', cursor); el.classList.add('dragcur'); }
  else { el.classList.remove('dragcur'); el.style.removeProperty('--drag-cursor'); }
}

export function track(move: (e: PointerEvent) => void, up?: ((e: PointerEvent) => void) | null, cursor?: string) {
  // on every window: a drag in a detached panel window sends its moves to that window
  const offs: (() => void)[] = [];
  const u = (ev: PointerEvent) => {
    for (const off of offs) off();
    if (cursor) dragCursor(null);
    up?.(ev);
  };
  if (cursor) dragCursor(cursor);
  offs.push(listenGesture('pointermove', move), listenGesture('pointerup', u), listenGesture('pointercancel', u));
}

/** Move a fixed window by its header; `up` runs when the drag lets go. */
export function moveWindow(e: PointerEvent, get: () => { x: number; y: number; w: number }, set: (x: number, y: number) => void, up?: (e: PointerEvent) => void) {
  if (e.button !== 0 || (e.target as HTMLElement).closest('button,select,input,.miniknob,.knob')) return;
  e.preventDefault();
  const sx = e.clientX, sy = e.clientY, o = { ...get() };
  track(ev => set(clamp(o.x + ev.clientX - sx, 80 - o.w, window.innerWidth - 80), clamp(o.y + ev.clientY - sy, 0, window.innerHeight - 40)), up, 'grabbing');
}

/** How far (px) the pointer may travel between or during the two presses of a double click. */
export const DBL_SLOP = 4;
let lastTap: { k: string; t: number; x: number; y: number } | null = null;
/** Where the press being handled went down (recorded in capture, before any view's handler). */
let press: { x: number; y: number } | null = null;
let watching = false;
/**
 * A double click is two presses in one place. Without this, grabbing a knob again right after a
 * drag (or pressing two controls that share a key) counted as one and reset the value.
 */
function watchPresses() {
  if (watching || typeof window === 'undefined' || !window.addEventListener) return;
  watching = true;
  listenAll('pointerdown', (e: PointerEvent) => { press = { x: e.clientX, y: e.clientY }; }, true);
  listenAll('pointermove', (e: PointerEvent) => {
    // the first press turned into a drag: the next press starts over
    if (lastTap && e.buttons && Math.hypot(e.clientX - lastTap.x, e.clientY - lastTap.y) > DBL_SLOP) lastTap = null;
  }, true);
}
/**
 * True when this is the second press on `key` within 320 ms, at the same spot, with no drag in
 * between (pointerdown-based double click).
 */
export function dblCheck(key: string): boolean {
  watchPresses();
  const now = performance.now();
  const at = press ?? { x: 0, y: 0 };
  const d = !!lastTap && lastTap.k === key && now - lastTap.t < 320 && Math.hypot(at.x - lastTap.x, at.y - lastTap.y) <= DBL_SLOP;
  lastTap = d ? null : { k: key, t: now, x: at.x, y: at.y };
  return d;
}
watchPresses(); // from page load, so the first double click of a session counts too
/** Test hook: forget the last press. */
export function resetDblCheck() { lastTap = null; press = null; }

/** Drag speed for a continuous control: Ctrl or Shift is fine adjust (FL uses Ctrl; Shift is kept). */
export const fineMul = (e: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }) => (e.shiftKey || e.ctrlKey || e.metaKey ? 0.2 : 1);

/** Full travel of a knob drag (px from one end to the other, before the fine factor). */
export const KNOB_TRAVEL = 150;
/** Largest locked move (px) taken as real in one pointermove; bigger ones are lock glitches. */
const MAX_LOCKED_STEP = 80;

/** Longest gap (ms) from releasing a knob to pressing it again that still makes a double click. */
const KNOB_DBL_MS = 320;
/** The knob last clicked without turning it (its `knobDrag` key), and when it was released. */
let lastKnobClick: { key: string; t: number } | null = null;
/**
 * Is this left press on the knob `key` the second click of a double click (it then resets the
 * knob instead of dragging)? Only a press the pointer did not move during counts as the first:
 * two quick nudges (or a sideways drag and a press) stay two presses. The drag's pointer lock keeps the pointer still, so a
 * position check (`dblCheck`) cannot tell a nudge from a click; `knobDrag` records the clicks.
 */
export function knobDblPress(key: string): boolean {
  const dbl = !!lastKnobClick && lastKnobClick.key === key && performance.now() - lastKnobClick.t < KNOB_DBL_MS;
  lastKnobClick = null;
  return dbl;
}
/** Test hook: forget the last knob click. */
export function resetKnobClick() { lastKnobClick = null; }

/** Where a locked drag puts the pointer back (client px), or null to leave it where it pressed. */
export type DragLand = () => { x: number; y: number } | null;
/** Puts the system pointer at a client position (the desktop app; a browser cannot). Set by `main.tsx`. */
let warp: ((x: number, y: number) => void) | null = null;
export function setPointerWarp(fn: ((x: number, y: number) => void) | null) { warp = fn; }
/** Pointer lock is used for drags here (off where the webview's lock misbehaves). */
let lockOk = true;
export function setPointerLock(on: boolean) { lockOk = on; }

/**
 * A drag with the pointer hidden and held where it pressed (pointer lock), as FL Studio's
 * controls do it: a long or a fine (Ctrl / Shift) drag never runs the pointer away from the
 * control or into the screen's edge. `move(dx, dy, ev)` gets each event's travel in px (right and
 * down positive), already scaled for fine adjust. After the release the pointer is back where it
 * pressed, or at `land()` for a control whose grip moved with the drag (a fader's cap, an EQ
 * point) where the app can place the pointer. Where the lock is refused, the pointer moves as usual.
 * `key`: the control's name for `knobDblPress`.
 */
export function lockDrag(e: PointerEvent, el: Element, move: (dx: number, dy: number, ev: PointerEvent) => void, end?: () => void, opts: { key?: string; land?: DragLand; cursor?: string } = {}) {
  let lx = e.clientX, ly = e.clientY, done = false, travel = 0, everLocked = false;
  const sx = e.clientX, sy = e.clientY, key = opts.key;
  const doc = el.ownerDocument;
  const release = () => { if (doc.pointerLockElement === el) doc.exitPointerLock(); };
  const off = () => { doc.removeEventListener('pointerlockchange', onLock); doc.removeEventListener('pointerlockerror', off); };
  // the pointer comes back where it pressed when the lock ends: only then can it be put on the grip
  const landNow = () => {
    const at = everLocked ? opts.land?.() : null;
    // the warp takes the main window's coordinates: in a detached window the pointer stays where it pressed
    if (at && warp && doc === document && Math.hypot(at.x - sx, at.y - sy) > 2) warp(at.x, at.y);
  };
  // the lock is granted asynchronously: one that lands after a quick click is let go at once
  const onLock = () => {
    if (!done) return;
    if (doc.pointerLockElement === el) return release();
    off(); landNow();
  };
  doc.addEventListener('pointerlockchange', onLock);
  doc.addEventListener('pointerlockerror', off);
  try {
    if (!lockOk) off();
    else {
      const p = (el as Element & { requestPointerLock?: () => Promise<void> | void }).requestPointerLock?.();
      if (p && typeof p.then === 'function') p.then(() => { if (done) release(); }, off);
      else if (!('requestPointerLock' in el)) off();
    }
  } catch { off(); /* no lock: an ordinary drag */ }
  let wasLocked = false;
  track(ev => {
    // locked, the pointer stands still (clientX / clientY do not change) and reports only its
    // movement. Asked per event: the lock is in place before its change event arrives
    const locked = doc.pointerLockElement === el;
    let dx = locked ? ev.movementX : ev.clientX - lx, dy = locked ? ev.movementY : ev.clientY - ly;
    lx = ev.clientX; ly = ev.clientY;
    // Chromium on Windows (WebView2) warps the cursor when the lock engages and reports that
    // warp as the first locked move, and now and then a locked move spikes by hundreds of px:
    // either one threw the control to its end on a tiny drag. Skip the move that enters the lock
    // and any locked move no hand makes in one event.
    if (locked && (!wasLocked || Math.abs(dx) > MAX_LOCKED_STEP || Math.abs(dy) > MAX_LOCKED_STEP)) dx = dy = 0;
    // a lock lost mid-drag (the control was re-rendered, the window lost focus) shows the pointer
    // somewhere else than the press it stood still at: go on from there, without that jump
    if (!locked && wasLocked) dx = dy = 0;
    wasLocked = locked; everLocked ||= locked;
    // how far the hand moved, any direction (locked: the reported movement; else: from the press)
    travel = locked ? travel + Math.hypot(ev.movementX, ev.movementY) : Math.max(travel, Math.hypot(ev.clientX - sx, ev.clientY - sy));
    if (dx || dy) { const k = fineMul(ev); move(dx * k, dy * k, ev); }
  }, () => {
    done = true;
    // a click (the pointer stayed put) may be the first of a double click (`knobDblPress`)
    if (key != null && travel <= DBL_SLOP) lastKnobClick = { key, t: performance.now() };
    if (doc.pointerLockElement === el) release();
    end?.();
  }, opts.cursor ?? 'ns-resize');
}

/**
 * A knob's drag, as in FL Studio: vertical only (up raises), relative to where the knob was,
 * Ctrl or Shift for fine steps, the pointer hidden and held where it pressed (`lockDrag`).
 * `move(dy)` gets each event's travel in px (positive = up), already scaled for fine adjust.
 */
export function knobDrag(e: PointerEvent, el: Element, move: (dy: number) => void, end?: () => void, key?: string) {
  lockDrag(e, el, (_dx, dy) => { if (dy) move(-dy); }, end, { key });
}

/** `track` with the moves coalesced to one per animation frame (high-rate mice and touchpads send
 * several pointermoves per frame; each one re-applied a whole pattern). The last move is flushed
 * before `up`. */
export function trackFrame(move: (e: PointerEvent) => void, up?: ((e: PointerEvent) => void) | null, cursor?: string) {
  let last: PointerEvent | null = null, raf = 0;
  const run = () => { raf = 0; const e = last; last = null; if (e) move(e); };
  track(e => { last = e; if (!raf) raf = requestAnimationFrame(run); }, e => { if (raf) cancelAnimationFrame(raf); run(); up?.(e); }, cursor);
}

/**
 * Auto-scroll while dragging near the edge of a view. Call `move(e)` from the drag's move
 * handler and `stop()` when it ends. While the pointer sits in an edge zone of `rect()`, every
 * frame `scrollBy(dx, dy)` is called (return false when the view could not scroll any further)
 * and `replay(e)` re-runs the drag with the last pointer event, so what is dragged keeps up
 * with the view. `axes`: which directions scroll.
 */
export function edgeScroller(
  rect: () => { left: number; top: number; right: number; bottom: number },
  scrollBy: (dx: number, dy: number) => boolean,
  replay: (e: PointerEvent) => void,
  axes: { x?: boolean; y?: boolean } = { x: true, y: true },
) {
  let last: PointerEvent | null = null, raf = 0;
  const tick = () => {
    raf = 0;
    const e = last; if (!e) return;
    const r = rect();
    const dx = axes.x ? edgeSpeed(e.clientX, r.left, r.right) : 0, dy = axes.y ? edgeSpeed(e.clientY, r.top, r.bottom) : 0;
    if (!dx && !dy) return;
    if (scrollBy(dx, dy)) { replay(e); raf = requestAnimationFrame(tick); }
  };
  return {
    move(e: PointerEvent) { last = e; if (!raf) raf = requestAnimationFrame(tick); },
    stop() { last = null; if (raf) cancelAnimationFrame(raf); raf = 0; },
  };
}

/**
 * Middle-button pan (FL): call from pointerdown; returns true when it took the event. `at()` is
 * the view's scroll (px), `set(x, y)` applies a new one (the view clamps it).
 */
export function panDrag(e: PointerEvent, at: () => { x: number; y: number }, set: (x: number, y: number) => void): boolean {
  if (e.button !== 1) return false;
  e.preventDefault();
  const o = at(), sx = e.clientX, sy = e.clientY;
  track(ev => set(o.x - (ev.clientX - sx), o.y - (ev.clientY - sy)), null, 'grabbing');
  return true;
}

/** Escape cancels a drag (capture-phase on window, so it wins over the app's own Escape
 * handling): while `lifted()` is true, the key marks the drag cancelled and calls `onCancel`.
 * The returned `off` removes the listener — call it when the pointer interaction ends. */
export function escCancels(lifted: () => boolean, onCancel: () => void): { off: () => void } {
  const esc = (ev: KeyboardEvent) => {
    if (ev.key !== 'Escape' || !lifted()) return;
    ev.preventDefault(); ev.stopPropagation(); onCancel();
  };
  return { off: listenGesture('keydown', esc, true) };
}
