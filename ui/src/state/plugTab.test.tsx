// The settings-view window of an undocked plugin window (state/plugTab.ts): the page the
// app writes into it must survive the webview's own first load of the blank page, which
// lands after `window.open` returned and replaces the document (WebKitGTK).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

let pt: typeof import('./plugTab');
let closeDetached: ReturnType<typeof vi.spyOn>;

/** A stand-in for the popup: a window whose document the test can replace or close. */
function fakePopup() {
  const listeners = new Map<string, Set<EventListener>>();
  let doc = document.implementation.createHTMLDocument('');
  const w = {
    closed: false,
    devicePixelRatio: 2,
    get document() { return doc; },
    addEventListener: (type: string, fn: EventListener) => { let s = listeners.get(type); if (!s) listeners.set(type, s = new Set()); s.add(fn); },
    removeEventListener: (type: string, fn: EventListener) => { listeners.get(type)?.delete(fn); },
    close: () => { w.closed = true; },
    focus: () => {},
  };
  return {
    w: w as unknown as Window,
    /** The webview's own load lands: a new document, the old page's listeners gone, `pagehide` fired on it. */
    navigate() {
      const hide = [...(listeners.get('pagehide') ?? [])];
      listeners.clear();
      doc = document.implementation.createHTMLDocument('');
      for (const fn of hide) fn(new Event('pagehide'));
    },
    /** The window closes (the system's ×). */
    shut() { w.closed = true; for (const fn of [...(listeners.get('pagehide') ?? [])]) fn(new Event('pagehide')); },
    host: () => doc.querySelector<HTMLElement>('.plugtab'),
  };
}

beforeEach(async () => {
  vi.resetModules();
  vi.useFakeTimers();
  const backend = await import('../api/backend');
  const mock = await backend.getBackend();
  closeDetached = vi.spyOn(mock, 'closeDetached');
  pt = await import('./plugTab');
});
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

const RECT = { x: 10, y: 20, w: 600, h: 400 };

describe('the settings-view window of an undocked plugin window', () => {
  it('writes the view into the document that stays: the first load replacing it is no close', () => {
    const pop = fakePopup();
    vi.spyOn(window, 'open').mockReturnValue(pop.w);
    const gone = vi.fn();
    expect(pt.openOsTab(7, RECT, 84, gone)).toBe(true);
    // nothing is written into the first document: it is about to go
    expect(pop.host()).toBeNull();
    vi.advanceTimersByTime(60);
    pop.navigate();
    vi.advanceTimersByTime(60);
    const host = pop.host();
    expect(host).not.toBeNull();
    expect(pt.osTabHosts()[7]).toBe(host);
    // the header's band is device pixels: this window's ratio (2) converts
    expect(host!.style.top).toBe('42px');
    expect(gone).not.toHaveBeenCalled();
  });

  it('a load that lands after the view was written gets the view again, not an unflip', () => {
    const pop = fakePopup();
    vi.spyOn(window, 'open').mockReturnValue(pop.w);
    const gone = vi.fn();
    pt.openOsTab(7, RECT, 84, gone);
    // no replacement in time: the view goes into the document there is
    vi.advanceTimersByTime(400);
    const first = pop.host();
    expect(first).not.toBeNull();
    pop.navigate();
    vi.advanceTimersByTime(60);
    expect(pop.host()).not.toBeNull();
    expect(pop.host()).not.toBe(first);
    expect(pt.osTabHosts()[7]).toBe(pop.host());
    expect(gone).not.toHaveBeenCalled();
  });

  it('a window that closes unflips once, and its OS window is destroyed with it', () => {
    const pop = fakePopup();
    vi.spyOn(window, 'open').mockReturnValue(pop.w);
    const gone = vi.fn();
    pt.openOsTab(7, RECT, 84, gone);
    vi.advanceTimersByTime(400);
    pop.shut();
    vi.advanceTimersByTime(60);
    expect(gone).toHaveBeenCalledTimes(1);
    expect(gone).toHaveBeenCalledWith(7);
    expect(pt.osTabHosts()[7]).toBeUndefined();
    expect(closeDetached).toHaveBeenCalledWith('plugtab-7');
    // and it is not counted twice (the poll for a silent close finds nothing left)
    vi.advanceTimersByTime(3000);
    expect(gone).toHaveBeenCalledTimes(1);
  });

  it('a blocked popup opens nothing', () => {
    vi.spyOn(window, 'open').mockReturnValue(null);
    expect(pt.openOsTab(7, RECT, 84, vi.fn())).toBe(false);
    expect(pt.osTabHosts()[7]).toBeUndefined();
  });
});
