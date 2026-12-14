// Detached panels (FL Studio's "Detached" window option, Discord request): the Channel Rack, the
// Piano roll or the Mixer in an OS window of its own, which can be moved to another monitor.
//
// The window is a same-origin popup (`window.open('', name)`; the desktop app turns it into a
// window of its own in `app/src/detach.rs`). Its document starts empty; this module copies the
// main window's styles into it and `DetachedPanes` (views/Detached.tsx) renders the panel there
// through a portal. So the panel is the very same component reading the very same store: what it
// shows and what it edits cannot drift from the main window. `ui/surfaces.ts` makes the keyboard,
// drags, menus and canvases work there.
//
// Lifecycle: a detached panel has its window while it is open; closing the panel (its ×, F7)
// closes the window, and opening it again opens the window again, where it was (FL). Closing the
// window with the system's × closes the panel. Attach (the dock button, the title bar's menu, the
// View menu) brings it back into the main window as a floating window; docking it does too.
import { createRoot } from 'solid-js';
import { createSignal, effect } from '../lib/reactive';
import { t } from '../lib/i18n';
import { PANES, type PaneId } from '../lib/dock';
import type { Geo } from '../lib/layout';
import { addSurface, removeSurface } from '../ui/surfaces';
import { modalOpen } from '../ui/modal';
import { be } from '../api/backend';
import { setU, U, say } from './ui';

/** The open windows' mount points, by panel: what `DetachedPanes` portals into. */
export const [hosts, setHosts] = createSignal<Partial<Record<PaneId, HTMLElement>>>({});

interface Pop { w: Window; host: HTMLElement; stop: () => void }
const pops = new Map<PaneId, Pop>();
/** Set by docking.ts (the panel's open state and its close action; imported this way to avoid a cycle). */
const panes: { open: (id: PaneId) => boolean; close: (id: PaneId) => void; name: (id: PaneId) => string } = {
  open: () => false, close: () => {}, name: id => id,
};
export function bindPanes(p: typeof panes) {
  Object.assign(panes, p);
  // open / close the windows as the panels open, close, detach and attach
  createRoot(() => effect(() => {
    for (const id of PANES) {
      const want = U.detached.includes(id) && panes.open(id);
      if (want && !pops.has(id)) {
        if (!openWindow(id)) {
          // the window did not open (a browser blocking it, an old webview): the panel stays in the main window
          removeDetached(id);
          say(t('b.dk.detachFailed', { name: panes.name(id) }));
        }
      } else if (!want && pops.has(id)) closeWindow(id);
    }
  }));
}

const winName = (id: PaneId) => 'synkopa-' + id;
/** The input a dialog in the main window keeps from a detached window. */
const BLOCKED = ['pointerdown', 'mousedown', 'pointerup', 'click', 'dblclick', 'auxclick', 'contextmenu', 'wheel', 'keydown', 'keyup'] as const;
/** A new window's size when the panel has never been detached: its floating size in the main window. */
const DEFAULT: Record<PaneId, { w: number; h: number }> = { rack: { w: 720, h: 420 }, roll: { w: 1100, h: 620 }, mix: { w: 1100, h: 460 } };

/** Screen coordinates at or below this are a minimized window's parking spot, not a place. */
const MINIMIZED = -30000;
/** The window's place now (screen px), or null when the browser does not tell. */
function rectOf(w: Window): Geo | null {
  try {
    // a minimized window (Windows parks it at -32000, -32000; a hidden document reports whatever
    // the OS has) is not a place to come back to
    if (w.document.hidden) return null;
    const g = { x: w.screenX, y: w.screenY, w: w.innerWidth, h: w.innerHeight };
    return g.w >= 100 && g.h >= 100 && g.x > MINIMIZED && g.y > MINIMIZED ? g : null;
  } catch { return null; }
}
function remember(id: PaneId, w: Window) {
  const g = rectOf(w);
  const o = U.detachRect[id];
  if (g && (!o || o.x !== g.x || o.y !== g.y || o.w !== g.w || o.h !== g.h)) setU('detachRect', { ...U.detachRect, [id]: g });
}

/** The features string for `window.open`: the remembered place, else beside the main window's corner. */
function features(id: PaneId): string {
  const g = U.detachRect[id];
  const d = DEFAULT[id];
  const x = g ? g.x : window.screenX + 60, y = g ? g.y : window.screenY + 80;
  return `popup=yes,left=${Math.round(x)},top=${Math.round(y)},width=${Math.round(g?.w ?? d.w)},height=${Math.round(g?.h ?? d.h)}`;
}

/** Copy the main document's look: stylesheets (and later ones, e.g. a lazily loaded chunk's), the root's theme, zoom and language. */
export function mirrorLook(doc: Document): () => void {
  const copy = (n: Node) => {
    if (n instanceof HTMLStyleElement || (n instanceof HTMLLinkElement && n.rel === 'stylesheet')) {
      const c = n.cloneNode(true) as HTMLElement;
      // the original's id: a dev server replacing a <style> in place is followed by its id
      c.dataset.mirrorOf = mirrorId(n);
      doc.head.appendChild(c);
    }
  };
  const ids = new WeakMap<Node, string>();
  let next = 0;
  function mirrorId(n: Node) { let v = ids.get(n); if (!v) { v = 'm' + next++; ids.set(n, v); } return v; }
  for (const n of document.head.childNodes) copy(n);
  const root = () => {
    const src = document.documentElement, dst = doc.documentElement;
    for (const a of [...dst.attributes]) if (!src.hasAttribute(a.name)) dst.removeAttribute(a.name);
    for (const a of [...src.attributes]) if (dst.getAttribute(a.name) !== a.value) dst.setAttribute(a.name, a.value);
  };
  root();
  const headObs = new MutationObserver(list => {
    for (const m of list) {
      for (const n of m.addedNodes) copy(n);
      for (const n of m.removedNodes) doc.head.querySelector(`[data-mirror-of="${mirrorId(n)}"]`)?.remove();
      // a <style> whose text a dev server replaced
      if (m.type === 'characterData' || (m.type === 'childList' && m.target.parentNode === document.head)) {
        const st = m.target.nodeType === Node.TEXT_NODE ? m.target.parentNode : m.target;
        if (st instanceof HTMLStyleElement) {
          const c = doc.head.querySelector(`[data-mirror-of="${mirrorId(st)}"]`);
          if (c) c.textContent = st.textContent;
        }
      }
    }
  });
  headObs.observe(document.head, { childList: true, subtree: true, characterData: true });
  const rootObs = new MutationObserver(root);
  rootObs.observe(document.documentElement, { attributes: true });
  return () => { headObs.disconnect(); rootObs.disconnect(); };
}

/** Open the panel's window; false when it could not open (blocked, unsupported). */
function openWindow(id: PaneId): boolean {
  let w: Window | null = null;
  // the fragment names the panel: the desktop app labels the window by it (app/src/detach.rs)
  try { w = window.open('about:blank#' + id, winName(id), features(id)); } catch { w = null; }
  if (!w) return false;
  let doc: Document;
  try { doc = w.document; } catch { try { w.close(); } catch { /* gone */ } return false; }
  // a window left over from before a reload of the main window: start it over
  doc.open(); doc.write('<!doctype html><html><head><meta charset="utf-8"></head><body></body></html>'); doc.close();
  const base = doc.createElement('base'); base.href = document.baseURI; doc.head.appendChild(base);
  doc.title = panes.name(id) + ' — Synkopa';
  const stopLook = mirrorLook(doc);
  const app = doc.createElement('div');
  app.className = 'app detached-app';
  // the main window's own context menu (Back, Reload, Inspect) never shows
  app.addEventListener('contextmenu', e => e.preventDefault());
  const host = doc.createElement('div');
  host.className = 'dockpane detached-pane';
  app.appendChild(host); doc.body.appendChild(app);
  // a dialog open in the main window (save, export, recover) has the app to itself, as there: a
  // press or key in the detached window does nothing but bring the main window (and the dialog) up.
  // Registered before the shared listeners, so it runs first and stops them.
  const block = (e: Event) => {
    if (!modalOpen()) return;
    e.preventDefault(); e.stopImmediatePropagation();
    if (e.type === 'pointerdown' || e.type === 'keydown') window.focus();
  };
  for (const type of BLOCKED) w.addEventListener(type, block, { capture: true, passive: false });
  addSurface(w);
  // the system's ×: the panel closes (it stays detached and reopens in its own window)
  const gone = () => {
    if (pops.get(id)?.w !== w) return;
    // not remembered here: a closing window reports no place (0, 0); the last one looked at stands
    drop(id);
    if (panes.open(id)) panes.close(id);
  };
  w.addEventListener('pagehide', gone);
  // its place survives a restart; moves fire no event, so it is looked at while it is open
  const timer = setInterval(() => { if (w!.closed) gone(); else remember(id, w!); }, 1000);
  pops.set(id, { w, host, stop: () => { clearInterval(timer); stopLook(); try { w!.removeEventListener('pagehide', gone); for (const type of BLOCKED) w!.removeEventListener(type, block, true); } catch { /* gone */ } } });
  setHosts(h => ({ ...h, [id]: host }));
  return true;
}

/** Forget the panel's window (it closed or is closing): the portal unmounts first, so its content leaves cleanly. */
function drop(id: PaneId) {
  const p = pops.get(id);
  if (!p) return;
  pops.delete(id);
  setHosts(h => { const n = { ...h }; delete n[id]; return n; });
  p.stop();
  removeSurface(p.w);
}
function closeWindow(id: PaneId) {
  const p = pops.get(id);
  if (!p) return;
  remember(id, p.w);
  drop(id);
  try { p.w.close(); } catch { /* gone */ }
  void be().closeDetached(id).catch(() => {});
}

/** Detach a panel (it must not be docked: docking.ts floats it first). */
export function addDetached(id: PaneId) {
  if (!U.detached.includes(id)) setU('detached', [...U.detached, id]);
}
/** Back into the main window (the window closes; the panel stays open there). */
export function removeDetached(id: PaneId) {
  if (U.detached.includes(id)) setU('detached', U.detached.filter(x => x !== id));
}
export function closeDetachedSurface(w: Window | null): boolean {
  for (const [id, pop] of pops) {
    if (pop.w !== w) continue;
    panes.close(id);
    return true;
  }
  return false;
}

/** The detached window of a panel, to bring to the front (F6 / F7 on a panel that is already open). */
export function focusDetached(id: PaneId): boolean {
  const p = pops.get(id);
  if (!p) return false;
  try { p.w.focus(); } catch { return false; }
  return true;
}

// a reload or close of the main window takes the detached ones with it (their script lives here)
if (typeof window !== 'undefined' && window.addEventListener) {
  window.addEventListener('pagehide', () => { for (const id of [...pops.keys()]) closeWindow(id); });
}

/** The open windows, by panel (a system drop on one is hit-tested in its document; tests). */
export const detachedWindows = () => new Map([...pops].map(([id, p]) => [id, p.w]));
