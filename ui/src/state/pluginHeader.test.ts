import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { MockBackend } from '../api/mock';
import type { PluginChan } from '../api/backend';
import { syncEngine } from '../test/engine';
import type { Channel, PluginInfo } from '../api/types';

// FL's plugin wrapper: the header above a plugin instrument's own window carries the channel's LED, pan, volume and
// mixer box (an effect's: its mix). The header reports gestures (`plugin-chan`); the app commits them as ops, one
// undo step per gesture, and pushes the values back. The gear flips between the plugin window and the settings window.
vi.mock('../ui/Confirm', () => ({ confirmUnsaved: async () => 'discard', confirmRecover: async () => 'later' }));
const localStorageMap = new Map<string, string>();
beforeAll(() => {
  const noop = () => {};
  vi.stubGlobal('window', { addEventListener: noop, removeEventListener: noop, innerWidth: 1600, innerHeight: 900, setTimeout, setInterval, clearInterval, clearTimeout });
  vi.stubGlobal('localStorage', {
    getItem: (k: string) => localStorageMap.get(k) ?? null,
    setItem: (k: string, v: string) => void localStorageMap.set(k, v),
    removeItem: (k: string) => void localStorageMap.delete(k),
  });
  vi.stubGlobal('document', { querySelector: () => null, activeElement: null });
  vi.stubGlobal('requestAnimationFrame', (f: () => void) => setTimeout(f, 0));
});

let mock: MockBackend;
let A: typeof import('./actions');
let store: typeof import('./store');
let ui: typeof import('./ui');
let pw: typeof import('./pluginWindows');
let ph: typeof import('./pluginHeader');
let pattern: typeof import('./pattern');
let wo: typeof import('./winOrder');
let edit: typeof import('./edit');
const sync = () => syncEngine(mock, store, edit);

beforeEach(async () => {
  vi.resetModules();
  localStorageMap.clear();
  const backend = await import('../api/backend');
  mock = (await backend.getBackend()) as MockBackend;
  edit = await import('./edit');
  A = await import('./actions');
  store = await import('./store');
  ui = await import('./ui');
  pw = await import('./pluginWindows');
  ph = await import('./pluginHeader');
  pattern = await import('./pattern');
  wo = await import('./winOrder');
  await sync();
});

const vst3 = (name: string, category = 'Instrument'): PluginInfo => ({ format: 'vst3', path: `/vst3/${name}.vst3`, cid: name.padEnd(32, '0').slice(0, 32), name, vendor: 'Test', category });

/** A plugin instrument channel with its window open. */
async function pluginChannel(): Promise<Channel> {
  // one of the mock's installed instruments
  const vital = (await mock.pluginScan(false)).instruments?.find(i => i.name === 'Vital')!;
  pattern.addPlugin(vital);
  await sync();
  const c = pattern.channels().at(-1)!;
  expect(c.kind).toBe('plugin');
  await pw.showPlugin(c.id, () => { throw new Error('the mock plugin has a window'); });
  expect(pw.editorOpen(c.id)).toBe(true);
  return c;
}
const chan = (id: number) => pattern.chanById(id)!;
const send = (e: PluginChan) => ph.onPluginChan(e);

describe('the strip in a plugin window\'s header (FL wrapper)', () => {
  it('a volume drag is one undo step, whatever the moves', async () => {
    const c = await pluginChannel();
    const before = c.vol;
    send({ id: c.id, what: 'vol', phase: 'start', value: before });
    for (const v of [0.5, 0.42, 0.33]) send({ id: c.id, what: 'vol', phase: 'move', value: v });
    send({ id: c.id, what: 'vol', phase: 'end', value: 0.33 });
    await sync();
    expect(chan(c.id).vol).toBe(0.33);
    await A.undo();
    await sync();
    expect(chan(c.id).vol).toBe(before);
    await A.redo();
    await sync();
    expect(chan(c.id).vol).toBe(0.33);
  });

  it('pan maps the knob around the centre; reset and the wheel', async () => {
    const c = await pluginChannel();
    send({ id: c.id, what: 'pan', phase: 'start', value: 0.5 });
    send({ id: c.id, what: 'pan', phase: 'move', value: 0.25 });
    send({ id: c.id, what: 'pan', phase: 'end', value: 0.25 });
    await sync();
    expect(chan(c.id).pan).toBe(-0.5);
    send({ id: c.id, what: 'pan', phase: 'reset', value: 0 });
    await sync();
    expect(chan(c.id).pan).toBe(0);
    send({ id: c.id, what: 'pan', phase: 'wheel', value: 0.52 });
    send({ id: c.id, what: 'pan', phase: 'wheel', value: 0.54 });
    await vi.waitFor(async () => { await sync(); expect(chan(c.id).pan).toBe(0.08); });
    send({ id: c.id, what: 'vol', phase: 'reset', value: 0 });
    await sync();
    expect(chan(c.id).vol).toBe(0.7937);
  });

  it('the LED mutes and unmutes; right-click solos', async () => {
    const c = await pluginChannel();
    const others = pattern.channels().filter(x => x.id !== c.id);
    expect(others.length).toBeGreaterThan(0);
    const audible = (id: number) => pattern.chanAudible(chan(id), pattern.channels());
    expect(audible(c.id)).toBe(true);
    send({ id: c.id, what: 'mute' });
    await sync();
    expect(audible(c.id)).toBe(false);
    send({ id: c.id, what: 'mute' });
    await sync();
    expect(audible(c.id)).toBe(true);
    send({ id: c.id, what: 'solo' });
    await sync();
    expect(audible(c.id)).toBe(true);
    expect(others.every(o => !audible(o.id))).toBe(true);
  });

  it('dragging the mixer box steps through the inserts as one undo step; the wheel steps one at a time', async () => {
    const c = await pluginChannel();
    const from = chan(c.id).insert ?? null;
    const ids = [null, ...store.S.project.inserts.filter(m => m.id !== 0).map(m => m.id)];
    const at = (n: number) => ids[Math.min(ids.length - 1, Math.max(0, ids.indexOf(from) + n))];
    send({ id: c.id, what: 'insertStep', phase: 'start', value: 0 });
    send({ id: c.id, what: 'insertStep', phase: 'move', value: 1 });
    send({ id: c.id, what: 'insertStep', phase: 'move', value: 2 });
    send({ id: c.id, what: 'insertStep', phase: 'end', value: 2 });
    await sync();
    expect(chan(c.id).insert ?? null).toBe(at(2));
    expect(at(2)).not.toBe(from);
    await A.undo();
    await sync();
    expect(chan(c.id).insert ?? null).toBe(from);
    send({ id: c.id, what: 'insertStep', phase: 'wheel', value: 1 });
    await vi.waitFor(async () => { await sync(); expect(chan(c.id).insert ?? null).toBe(at(1)); });
  });

  it('a click on the mixer box lists the inserts beside the plugin window; a double-click shows the insert instead', async () => {
    const c = await pluginChannel();
    vi.useFakeTimers();
    try {
      send({ id: c.id, what: 'insertMenu', box: { x: 700, y: 130, w: 28, h: 20 }, window: { x: 300, y: 120, w: 600, h: 400 }, view: { w: 1600, h: 900 } });
      expect(ui.U.menu).toBeNull();
      vi.advanceTimersByTime(ph.MENU_DELAY + 10);
      expect(ui.U.menu?.items.some(i => i.t === 'item' && i.label === 'Master')).toBe(false);
      expect(ui.U.menu?.x).toBe(300 - 240 - 6);
      expect(ui.U.menu?.y).toBe(130);
      ui.setU('menu', null);
      // double-click: the menu never opens, the mixer shows (a channel without an insert of its own gets one, FL)
      send({ id: c.id, what: 'insertMenu', box: null, window: null, view: null });
      send({ id: c.id, what: 'insertShow' });
      vi.advanceTimersByTime(ph.MENU_DELAY + 10);
      expect(ui.U.menu).toBeNull();
    } finally {
      vi.useRealTimers();
    }
    await sync();
    expect(chan(c.id).insert).not.toBeNull();
    expect(ui.U.mixSel).toBe(chan(c.id).insert);
  });

  it('places the insert list beside the plugin window, on the other side when there is no room, else under the box', () => {
    const box = { x: 500, y: 50, w: 28, h: 20 }, view = { w: 800, h: 450 };
    // the app at 200 % (innerWidth 1600 over an 800 px wide main window)
    expect(ph.menuPlace(box, { x: 200, y: 40, w: 340, h: 300 }, view)).toEqual({ x: 400 - 246, y: 100 });
    expect(ph.menuPlace(box, { x: 10, y: 40, w: 300, h: 300 }, view)).toEqual({ x: 620 + 6, y: 100 });
    expect(ph.menuPlace(box, { x: 10, y: 40, w: 760, h: 300 }, view)).toEqual({ x: 1000, y: 142 });
    expect(ph.menuPlace(null, null, null).y).toBe(80);
  });

  it('pushes the channel\'s values to the open window\'s header, and again when they change', async () => {
    ph.startHeaderSync();
    const c = await pluginChannel();
    await vi.waitFor(() => expect(mock.editorHeader(c.id)).toBeTruthy());
    const h = mock.editorHeader(c.id)!;
    expect(h.led).toBe(true);
    expect(h.knobs.map(k => [k.ctl, k.label])).toEqual([['pan', 'PAN'], ['vol', 'VOL'], ['pitch', 'TRANSPOSE']]);
    expect(h.knobs[0]).toMatchObject({ pos: 0.5, zero: 0.5, text: 'C' });
    expect(h.knobs[1]).toMatchObject({ zero: 0, text: '0.0 dB' });
    expect(h.knobs[2]).toMatchObject({ pos: 0.5, zero: 0.5, text: '0' });
    expect(h.insert?.label).toBe(c.insert == null ? '—' : String(store.S.project.inserts.findIndex(m => m.id === c.insert)));
    // an edit elsewhere (the rack, undo, automation) shows in the header
    await edit.commit([pattern.chanOp(chan(c.id), { pan: -1, insert: null })], 'test');
    await sync();
    await vi.waitFor(() => expect(mock.editorHeader(c.id)?.knobs[0]).toMatchObject({ pos: 0, text: '100L' }));
    expect(mock.editorHeader(c.id)?.insert).toEqual({ label: '—', auto: true });
    pattern.toggleChanMute(chan(c.id));
    await sync();
    await vi.waitFor(() => expect(mock.editorHeader(c.id)?.led).toBe(false));
  });

  it('an effect\'s header has its mix knob, committed like the effect window\'s', async () => {
    ph.startHeaderSync();
    const m = store.S.project.inserts.find(x => x.id !== 0)!;
    A.addPlugin(m.id, vst3('Valhalla', 'Fx'));
    await sync();
    const fx = store.S.project.inserts.find(x => x.id === m.id)!.fx.at(-1)!;
    await vi.waitFor(() => expect(mock.editorHeader(fx.id)?.knobs).toEqual([{ ctl: 'mix', label: 'MIX', pos: 1, zero: 0, text: '100%' }]));
    expect(mock.editorHeader(fx.id)?.led).toBeUndefined();
    send({ id: fx.id, what: 'mix', phase: 'start', value: 1 });
    send({ id: fx.id, what: 'mix', phase: 'move', value: 0.4 });
    send({ id: fx.id, what: 'mix', phase: 'end', value: 0.4 });
    await sync();
    expect(store.findFx(fx.id)?.f.mix).toBe(0.4);
    await vi.waitFor(() => expect(mock.editorHeader(fx.id)?.knobs[0].text).toBe('40%'));
    await A.undo();
    await sync();
    expect(store.findFx(fx.id)?.f.mix ?? 1).toBe(1);
  });

  it('a drag of the transpose knob commits func.transpose in semitones, one undo step', async () => {
    const c = await pluginChannel();
    // the func patch must reach the op plain — the channel's arp/echo are store proxies that
    // a shallow spread would send to structuredClone and kill the commit
    send({ id: c.id, what: 'pitch', phase: 'start', value: 0.5 });
    send({ id: c.id, what: 'pitch', phase: 'move', value: 0.75 });
    send({ id: c.id, what: 'pitch', phase: 'end', value: 0.75 });
    await sync();
    expect(chan(c.id).func?.transpose).toBe(24);
    await A.undo();
    await sync();
    expect(chan(c.id).func?.transpose ?? 0).toBe(0);
  });
});

describe('the gear flips between the plugin window and the settings window', () => {
  const openSettings = (id: number) => wo.setWin({ id, x: 40, y: 60, w: 560, z: 1 });

  it('the settings view docks under the plugin window\'s header; Plugin brings the plugin back', async () => {
    ph.startHeaderSync();
    const c = await pluginChannel();
    expect(ph.canShowPlugin(c.id)).toBe(true);
    await ph.flipToSettings(c.id, openSettings);
    expect(mock.editorIsFlipped(c.id)).toBe(true);
    expect(ph.isFlipped(c.id)).toBe(true);
    // the settings window covers the whole frame (the mock's window at 300,120, 600×400): no separate settings window
    expect(ph.tabRect(c.id)).toMatchObject({ x: 300, y: 120, w: 600, h: 400 });
    expect(wo.win()).toBeNull();
    await ph.flipToPlugin(c.id, () => wo.setWin(null));
    expect(mock.editorIsFlipped(c.id)).toBe(false);
    expect(ph.isFlipped(c.id)).toBe(false);
    expect(ph.tabRect(c.id)).toBeUndefined();
    // Plugin does not close the plugin
    expect(pw.editorOpen(c.id)).toBe(true);
  });

  it('the gear toggles: pressed again while flipped, it brings the plugin back', async () => {
    ph.startHeaderSync();
    const c = await pluginChannel();
    await ph.flipToSettings(c.id, openSettings);
    expect(ph.isFlipped(c.id)).toBe(true);
    // the same gear press on the stand-in header emits plugin-settings again — it unflips
    await ph.flipToSettings(c.id, openSettings);
    expect(mock.editorIsFlipped(c.id)).toBe(false);
    expect(ph.isFlipped(c.id)).toBe(false);
    expect(ph.tabRect(c.id)).toBeUndefined();
    expect(pw.editorOpen(c.id)).toBe(true);
  });

  it('a dragged tab-flipped settings panel takes the hidden window along', async () => {
    ph.startHeaderSync();
    const c = await pluginChannel();
    await ph.flipToSettings(c.id, openSettings);
    ph.moveTab(c.id, 500, 342);
    ph.tabMoved(c.id);
    expect(ph.tabRect(c.id)).toMatchObject({ x: 500, y: 342 });
    await vi.waitFor(() => expect(mock.editorAt(c.id)).toEqual({ x: 500, y: 342 }));
    ph.onPluginView({ id: c.id });
    await vi.waitFor(() => expect(mock.editorIsFlipped(c.id)).toBe(false));
    expect(ph.tabRect(c.id)).toBeUndefined();
  });

  it('a pinned settings panel rides above the floating panels; unflip drops the pin', async () => {
    ph.startHeaderSync();
    const c = await pluginChannel();
    await ph.flipToSettings(c.id, openSettings);
    const z = ph.tabRect(c.id)!.z;
    ph.pinTab(c.id);
    expect(ph.tabPinned(c.id)).toBe(true);
    expect(ph.tabZ(c.id)).toBeGreaterThan(z);
    ph.pinTab(c.id);
    expect(ph.tabPinned(c.id)).toBe(false);
    expect(ph.tabZ(c.id)).toBe(z);
    ph.pinTab(c.id);
    ph.onPluginView({ id: c.id });
    await vi.waitFor(() => expect(mock.editorIsFlipped(c.id)).toBe(false));
    expect(ph.tabPinned(c.id)).toBe(false);
  });

  it('closing the plugin window while tab-flipped drops the settings panel', async () => {
    ph.startHeaderSync();
    const c = await pluginChannel();
    await ph.flipToSettings(c.id, openSettings);
    expect(ph.tabRect(c.id)).toBeTruthy();
    await pw.closeEditor(c.id);
    await vi.waitFor(() => expect(ph.isFlipped(c.id)).toBe(false));
    expect(ph.tabRect(c.id)).toBeUndefined();
    expect(mock.editorLabel(c.id)).toBeUndefined();
  });

  it('a window that cannot flip falls back to the settings window, and either closing drops the other', async () => {
    vi.spyOn(mock, 'pluginEditorFlip').mockResolvedValue(null);
    ph.startHeaderSync();
    const c = await pluginChannel();
    await ph.flipToSettings(c.id, openSettings);
    expect(mock.editorIsHidden(c.id)).toBe(true);
    expect(ph.isFlipped(c.id)).toBe(true);
    expect(wo.win()).toMatchObject({ id: c.id, x: 300, y: 120, w: 600 });
    // the user moves the settings window, then asks for the plugin again
    wo.setWin(w => w && { ...w, x: 420, y: 200 });
    await ph.flipToPlugin(c.id, () => wo.setWin(null));
    expect(wo.win()).toBeNull();
    expect(mock.editorIsHidden(c.id)).toBe(false);
    expect(mock.editorAt(c.id)).toEqual({ x: 420, y: 200 });
    expect(pw.editorOpen(c.id)).toBe(true);
    // and closing the plugin window (a click in the Channel Rack) closes its settings window
    await ph.flipToSettings(c.id, openSettings);
    await pw.closeEditor(c.id);
    await vi.waitFor(() => expect(wo.win()).toBeNull());
  });

  it('a plugin without a window of its own: the settings window only, no Plugin button', async () => {
    ph.startHeaderSync();
    pattern.addPlugin(vst3('WAVE Demo Synth'));
    await sync();
    const c = pattern.channels().at(-1)!;
    let fell = false;
    await pw.showPlugin(c.id, () => { fell = true; });
    expect(fell).toBe(true);
    await ph.flipToSettings(c.id, openSettings);
    expect(wo.win()).toMatchObject({ id: c.id, x: 40, y: 60, w: 560 });
    expect(ph.isFlipped(c.id)).toBe(false);
    expect(ph.canShowPlugin(c.id)).toBe(false);
  });
});
