// An undocked plugin window's settings view: the DOM panel that docks under a docked
// window's header cannot reach a window the app's does not contain, so like the
// detached panels (state/detach.ts) it is a bare OS window instead — `window.open`
// (app/src/detach.rs turns it into one), the same component in the same store rendered
// through a portal. And it is still one window: the plugin window's header rides
// this window's top band (a stand-in x11 set_flipped puts there, over the view's
// `hh` offset), the plugin window waits hidden meanwhile.
import { createSignal } from '../lib/reactive';
import { addSurface, removeSurface } from '../ui/surfaces';
import { modalOpen } from '../ui/modal';
import { mirrorLook } from './detach';
import { be, type LogicalRect } from '../api/backend';
import type { Id } from '../api/types';

/** The open windows' mount points, by plugin window tag: what `PluginTabs` portals into. */
export const [osTabHosts, setOsTabHosts] = createSignal<Record<number, HTMLElement>>({});

interface Pop { w: Window; stop: () => void }
const pops = new Map<Id, Pop>();
/** The input a dialog in the main window keeps from a settings-view window (detach.ts). */
const BLOCKED = ['pointerdown', 'mousedown', 'pointerup', 'click', 'dblclick', 'auxclick', 'contextmenu', 'wheel', 'keydown', 'keyup'] as const;

/** The window of `id`'s settings view is gone: `gone()` unflips the plugin window.
 * `rect` is the window's own rect — the plugin window's, header included (where the
 * webview hands the app no features, app/src/detach.rs places it); the header's
 * stand-in covers its top `hh` device pixels, so the portal's host starts below. */
export function openOsTab(id: Id, rect: LogicalRect, hh: number, gone: (id: Id) => void): boolean {
  const old = pops.get(id);
  if (old) {
    if (!old.w.closed) return true;
    // a window that died silently (the poll has not swept it yet): reuse is a no-show
    drop(id);
  }
  let w: Window | null = null;
  try {
    w = window.open('about:blank#plugtab-' + id, 'synkopa-plugtab-' + id,
      `popup=yes,left=${Math.round(rect.x)},top=${Math.round(rect.y)},width=${Math.round(rect.w)},height=${Math.round(rect.h)}`);
  } catch { w = null; }
  if (!w) return false;
  const pop = w;
  // the document the window showed last (its first one, then the one the view is in)
  let cur: Document;
  try { cur = pop.document; } catch { try { pop.close(); } catch { /* gone */ } return false; }
  // a dialog open in the main window has the app to itself (detach.ts): a press or key in
  // this window does nothing but bring the main window (and the dialog) up
  const block = (e: Event) => {
    if (!modalOpen()) return;
    e.preventDefault(); e.stopImmediatePropagation();
    if (e.type === 'pointerdown' || e.type === 'keydown') window.focus();
  };
  const left = () => {
    if (pops.get(id)?.w !== pop) return;
    drop(id);
    // the page is gone, its OS window may not be (a page cannot close the window everywhere)
    void be().closeDetached('plugtab-' + id).catch(() => {});
    gone(id);
  };
  let stopLook = () => {};
  let settle: ReturnType<typeof setInterval> | undefined;
  // The webview loads the blank page into a new window after `window.open` returned
  // (WebKitGTK: some 100 ms later), replacing the document — and with it whatever was
  // written there. So the view is written into the document that stays: `waitDoc`
  // watches for the replacement, `late` runs when none came within `tries` × 25 ms.
  const waitDoc = (tries: number, late: () => void) => {
    if (settle !== undefined) return;
    settle = setInterval(() => {
      let now: Document | null = null;
      let closed = true;
      try { closed = pop.closed; now = pop.document; } catch { /* gone */ }
      const replaced = !closed && !!now && now !== cur;
      if (!replaced && !closed && --tries > 0) return;
      clearInterval(settle); settle = undefined;
      if (pops.get(id)?.w !== pop) return;
      if (closed) left(); else if (replaced) fill(); else late();
    }, 25);
  };
  // the page left: the window closed, or (a late first load) its document was replaced
  const hidden = () => { if (pops.get(id)?.w === pop) waitDoc(80, left); };
  /** Write the view's page into the window's current document and point the portal at it. */
  const fill = () => {
    stopLook();
    const doc = cur = pop.document;
    // a window left over from before a reload of the main window: start it over
    doc.open(); doc.write('<!doctype html><html><head><meta charset="utf-8"></head><body></body></html>'); doc.close();
    const base = doc.createElement('base'); base.href = document.baseURI; doc.head.appendChild(base);
    doc.title = 'Synkopa';
    stopLook = mirrorLook(doc);
    const app = doc.createElement('div');
    app.className = 'app detached-app';
    app.addEventListener('contextmenu', e => e.preventDefault());
    const host = doc.createElement('div');
    host.className = 'win plugtab';
    // the stand-in header's band is device pixels: this window's own ratio converts (zoom included)
    const place = () => { host.style.cssText = `position:fixed;left:0;right:0;bottom:0;top:${hh / (pop.devicePixelRatio || 1)}px`; };
    place();
    app.appendChild(host); doc.body.appendChild(app);
    // `document.open` dropped the window's listeners: all of them go on again
    pop.addEventListener('resize', place);
    for (const type of BLOCKED) pop.addEventListener(type, block, { capture: true, passive: false });
    pop.addEventListener('pagehide', hidden);
    // the shared listeners after the block, which runs first and stops them
    removeSurface(pop); addSurface(pop);
    setOsTabHosts(h => ({ ...h, [id]: host }));
  };
  const timer = setInterval(() => { if (pop.closed && settle === undefined) left(); }, 1000);
  pops.set(id, { w: pop, stop: () => { clearInterval(timer); if (settle !== undefined) clearInterval(settle); stopLook(); try { pop.removeEventListener('pagehide', hidden); for (const type of BLOCKED) pop.removeEventListener(type, block, true); } catch { /* gone */ } } });
  // not written yet: the first document is about to go (300 ms without a replacement: it stays)
  waitDoc(12, fill);
  return true;
}

/** Forget the window (it closed or is closing): the portal unmounts first, so its content leaves cleanly. */
function drop(id: Id) {
  const p = pops.get(id);
  if (!p) return;
  pops.delete(id);
  setOsTabHosts(h => { const n = { ...h }; delete n[id]; return n; });
  p.stop();
  removeSurface(p.w);
}

/** Close `id`'s settings-view window (the view unflipped or the plugin window closed). */
export function closeOsTab(id: Id) {
  const p = pops.get(id);
  if (!p) return;
  drop(id);
  try { p.w.close(); } catch { /* gone */ }
  void be().closeDetached('plugtab-' + id).catch(() => {});
}

// a reload or close of the main window takes the settings-view windows with it (their script lives here)
if (typeof window !== 'undefined' && window.addEventListener) {
  window.addEventListener('pagehide', () => { for (const id of [...pops.keys()]) closeOsTab(id); });
}
