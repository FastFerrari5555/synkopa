// An undocked plugin window's settings view: the DOM panel that docks under a docked
// window's header cannot reach a window the app's does not contain, so like the
// detached panels (state/detach.ts) it is a bare OS window instead — `window.open`
// (app/src/detach.rs turns it into one), the same component in the same store rendered
// through a portal. And it is still one window: the plugin window's header rides
// this window's top band (a stand-in x11 set_flipped puts there, over the view's
// `hh` offset), the plugin window waits unmapped behind it.
import { createSignal } from '../lib/reactive';
import { addSurface, removeSurface } from '../ui/surfaces';
import { modalOpen } from '../ui/modal';
import { mirrorLook } from './detach';
import { be, type LogicalRect } from '../api/backend';
import type { Id } from '../api/types';

/** The open windows' mount points, by plugin window tag: what `PluginTabs` portals into. */
export const [osTabHosts, setOsTabHosts] = createSignal<Record<number, HTMLElement>>({});

interface Pop { w: Window; host: HTMLElement; stop: () => void }
const pops = new Map<Id, Pop>();
/** The input a dialog in the main window keeps from a settings-view window (detach.ts). */
const BLOCKED = ['pointerdown', 'mousedown', 'pointerup', 'click', 'dblclick', 'auxclick', 'contextmenu', 'wheel', 'keydown', 'keyup'] as const;

/** The window of `id`'s settings view is gone: `gone()` unflips the plugin window.
 * `rect` is the window's own rect — the plugin window's, header included; the
 * header's stand-in covers its top `hh` pixels, so the portal's host starts below. */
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
  let doc: Document;
  try { doc = w.document; } catch { try { w.close(); } catch { /* gone */ } return false; }
  // a window left over from before a reload of the main window: start it over
  doc.open(); doc.write('<!doctype html><html><head><meta charset="utf-8"></head><body></body></html>'); doc.close();
  const base = doc.createElement('base'); base.href = document.baseURI; doc.head.appendChild(base);
  doc.title = 'Synkopa';
  const stopLook = mirrorLook(doc);
  const app = doc.createElement('div');
  app.className = 'app detached-app';
  app.addEventListener('contextmenu', e => e.preventDefault());
  const host = doc.createElement('div');
  host.className = 'win plugtab';
  host.style.cssText = `position:fixed;left:0;right:0;bottom:0;top:${Math.round(hh)}px`;
  app.appendChild(host); doc.body.appendChild(app);
  // a dialog open in the main window has the app to itself (detach.ts): a press or key in
  // this window does nothing but bring the main window (and the dialog) up
  const block = (e: Event) => {
    if (!modalOpen()) return;
    e.preventDefault(); e.stopImmediatePropagation();
    if (e.type === 'pointerdown' || e.type === 'keydown') window.focus();
  };
  for (const type of BLOCKED) w.addEventListener(type, block, { capture: true, passive: false });
  addSurface(w);
  const left = () => {
    if (pops.get(id)?.w !== w) return;
    drop(id);
    gone(id);
  };
  w.addEventListener('pagehide', left);
  const timer = setInterval(() => { if (w!.closed) left(); }, 1000);
  pops.set(id, { w, host, stop: () => { clearInterval(timer); stopLook(); try { w!.removeEventListener('pagehide', left); for (const type of BLOCKED) w!.removeEventListener(type, block, true); } catch { /* gone */ } } });
  setOsTabHosts(h => ({ ...h, [id]: host }));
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
