// The app's strip in a plugin window's header (FL Studio's wrapper): an instrument channel's LED, pan and volume
// knobs and mixer box, an effect's mix knob, drawn by the native header (crates/plugin-windows/src/header.rs). The
// header only reports what the user does (`plugin-chan`); this commits it with the same helpers as the channel
// window's header (one undo step per drag, the wheel's bursts, automation capture), and pushes the values back
// (`pluginHeaderState`) whenever they change, so undo, automation and edits elsewhere show in the header live.
//
// Also the gear's flip: the plugin window and Synkopa's settings window for the same channel take turns in one place.
// The gear hides the plugin's window and opens the settings window where it was; the settings window's Plugin button
// does the reverse. Closing either closes the channel's window entirely.
import { createDetachedRoot, createSignal, effect } from '../lib/reactive';
import { be, type PluginChan, type PluginStrip } from '../api/backend';
import { VOL_UNITY, chanFuncDefault, type AutoTarget, type Channel, type Id, type Op } from '../api/types';
import { clamp, panText, volText } from '../lib/format';
import { t } from '../lib/i18n';
import { autoDisplay, autoTweak, autoWheel, type Tweak } from './automation';
import { commit, Gesture, wheelEdit } from './edit';
import { chanAudible, chanById, chanOp, channels, toggleChanMute, toggleChanSolo } from './pattern';
import { findFx, insName, plain, S } from './store';
import { closeEditor, editorOpen, editorsHere, knownWithoutEditor, openEditors, pluginOf, showPlugin } from './pluginWindows';
import { openOsTab, closeOsTab } from './plugTab';
import { insertAfterDrag, insertBoxLabel, insertChoiceMenu, pickFreeInsert, type InsertChoice } from '../ui/InsertPicker';
import { followInsert, showInsert } from './mixView';
import { outerZ, setWin, win } from './winOrder';
import { closeMenu, say, setU, U } from './ui';
import { fxName, fxOp } from './actions';

/** The mixer box of a plugin channel: the same choice as its window's header box. */
export function chanChoice(c: Channel): InsertChoice {
  return {
    value: c.insert ?? null,
    nullLabel: t('b.cw.likeClipTrack'),
    ops: id => [chanOp(chanById(c.id) ?? c, { insert: id })],
    label: t('b.pe.mixCh'),
    free: { name: c.name, color: c.color },
    wheelKey: 'cwroute' + c.id,
  };
}

/** The header pitch knob's span in semitones (engine `ChanFunc.transpose`). */
export const PITCH_SEMIS = 48;
const pitchText = (s: number) => (s === 0 ? '0' : (s > 0 ? '+' : '−') + Math.abs(s));

/** What the header's strip shows for a plugin channel or a plugin effect (null: neither). */
export function headerStrip(id: Id): PluginStrip | null {
  const c = chanById(id);
  if (c?.kind === 'plugin') {
    const vol = autoDisplay({ kind: 'chanVol', id }) ?? c.vol;
    const pan = autoDisplay({ kind: 'chanPan', id }) ?? c.pan;
    const tr = c.func?.transpose ?? 0;
    return {
      led: chanAudible(c, channels()),
      knobs: [
        { ctl: 'pan', label: t('d.smp.k.pan'), pos: (pan + 1) / 2, zero: 0.5, text: panText(pan) },
        { ctl: 'vol', label: t('d.smp.k.vol'), pos: vol, zero: 0, text: volText(vol) },
        { ctl: 'pitch', label: t('b.fn.transpose').toUpperCase(), pos: (tr + PITCH_SEMIS) / (2 * PITCH_SEMIS), zero: 0.5, text: pitchText(tr) },
      ],
      insert: { label: insertBoxLabel(chanChoice(c)), auto: c.insert == null },
    };
  }
  const ff = findFx(id);
  if (ff?.f.type === 'plugin') {
    // a plugin effect's dry / wet (Fx.mix: the engine mixes it for every effect)
    const mix = autoDisplay({ kind: 'mix', fxId: id }) ?? ff.f.mix ?? 1;
    return { knobs: [{ ctl: 'mix', label: 'MIX', pos: mix, zero: 0, text: Math.round(mix * 100) + '%' }] };
  }
  return null;
}

/** A knob of the strip as the app's own knob commits it. */
interface KnobSpec { target: AutoTarget | null; label: string; ops: (v: number) => Op[]; def: number; say: (v: number) => string }
function knobSpec(id: Id, what: 'vol' | 'pan' | 'mix' | 'pitch'): KnobSpec | null {
  if (what === 'mix') {
    const ff = findFx(id);
    if (!ff) return null;
    return {
      target: { kind: 'mix', fxId: id }, label: 'Mix', def: 1,
      ops: v => { const f = findFx(id)?.f; return f ? [fxOp({ ...plain(f), mix: Math.round(clamp(v, 0, 1) * 1000) / 1000 })] : []; },
      say: v => fxName(ff.f) + ' · Mix ' + Math.round(v * 100) + '%',
    };
  }
  const c = chanById(id);
  if (!c) return null;
  const live = () => chanById(id) ?? c;
  if (what === 'pitch') {
    // the channel's transpose: not automatable (a static target, like the key range)
    const toSemi = (v: number) => Math.round(clamp(v, 0, 1) * 2 * PITCH_SEMIS - PITCH_SEMIS);
    return {
      target: null, label: t('b.fn.transpose'), def: 0.5,
      ops: v => [chanOp(live(), { func: plain({ ...chanFuncDefault(), ...live().func, transpose: toSemi(v) }) })],
      say: v => c.name + ' · ' + t('b.fn.transpose').toLowerCase() + ' ' + pitchText(toSemi(v)),
    };
  }
  if (what === 'vol') {
    return {
      target: { kind: 'chanVol', id }, label: t('b.cw.volCh'), def: VOL_UNITY,
      ops: v => [chanOp(live(), { vol: Math.round(clamp(v, 0, 1) * 10000) / 10000 })],
      say: v => c.name + ' · ' + t('d.smp.k.vol').toLowerCase() + ' ' + volText(clamp(v, 0, 1)),
    };
  }
  return {
    target: { kind: 'chanPan', id }, label: t('b.cw.panCh'), def: 0.5,
    ops: v => [chanOp(live(), { pan: Math.round(clamp(v * 2 - 1, -1, 1) * 100) / 100 })],
    say: v => c.name + ' · ' + t('d.smp.k.pan').toLowerCase() + ' ' + panText(clamp(v * 2 - 1, -1, 1)),
  };
}

/** Knob drags in progress, by window and knob. */
const tweaks = new Map<string, Tweak>();
/** Mixer box drags in progress, by window: the route at the press counts the steps. */
const boxDrags = new Map<Id, { g: Gesture; from: Id | null; cur: Id | null; choice: InsertChoice }>();
/** A click's insert list waits a moment for a possible double-click (`insertShow`). */
let menuTimer: ReturnType<typeof setTimeout> | null = null;
/** How long the list waits for the second click. */
// as long as the native header's double-click window (plugin-windows `service.rs`), so a slower
// double-click never opens the list as well
export const MENU_DELAY = 450;

const routedName = (p: InsertChoice, id: Id | null) => { const m = id == null ? undefined : S.project.inserts.find(x => x.id === id); return m ? insName(m) : p.nullLabel ?? ''; };
function routed(p: InsertChoice, id: Id | null) {
  if (id != null) { setU('mixSel', id); followInsert(id); }
  say(t('d.smp.routedTo', { name: routedName(p, id) }));
}

/** Commit what the strip of a plugin window's header reported. */
export function onPluginChan(e: PluginChan) {
  switch (e.what) {
    case 'vol': case 'pan': case 'mix': case 'pitch': {
      const k = knobSpec(e.id, e.what);
      if (!k) return;
      const key = e.id + ':' + e.what;
      const v = clamp(e.value, 0, 1);
      if (e.phase === 'reset') { tweaks.get(key)?.end(); tweaks.delete(key); void commit(k.ops(k.def), k.label); say(k.say(k.def)); return; }
      if (e.phase === 'wheel') { autoWheel(k.target, 'ph' + key, k.label, v, k.ops); say(k.say(v)); return; }
      if (e.phase === 'start') { tweaks.get(key)?.end(); tweaks.set(key, autoTweak(k.target, k.label, k.ops)); return; }
      let g = tweaks.get(key);
      // a move whose start was missed (the window opened mid-drag) still lands in one step
      if (!g && e.phase === 'move') { g = autoTweak(k.target, k.label, k.ops); tweaks.set(key, g); }
      if (!g) return;
      g.move(v);
      if (e.phase === 'move') say(k.say(v));
      else { g.end(); tweaks.delete(key); }
      return;
    }
    case 'mute': case 'solo': {
      const c = chanById(e.id);
      if (c) (e.what === 'mute' ? toggleChanMute : toggleChanSolo)(c);
      return;
    }
    case 'insertStep': {
      const c = chanById(e.id);
      if (!c) return;
      if (e.phase === 'wheel') {
        const p = chanChoice(c), next = insertAfterDrag(p, p.value, e.value > 0 ? 1 : -1);
        if (next === p.value) return;
        wheelEdit(p.wheelKey, p.label, p.ops(next));
        routed(p, next);
        return;
      }
      if (e.phase === 'start') {
        boxDrags.get(e.id)?.g.end();
        const p = chanChoice(c);
        boxDrags.set(e.id, { g: new Gesture(p.label), from: p.value, cur: p.value, choice: p });
        return;
      }
      const d = boxDrags.get(e.id);
      if (!d) return;
      if (e.phase === 'end') { d.g.end(); boxDrags.delete(e.id); return; }
      const next = insertAfterDrag(d.choice, d.from, e.value);
      if (next === d.cur) return;
      d.cur = next;
      d.g.update(d.choice.ops(next));
      routed(d.choice, next);
      return;
    }
    case 'insertMenu': {
      const c = chanById(e.id);
      if (!c) return;
      if (menuTimer) clearTimeout(menuTimer);
      menuTimer = setTimeout(() => {
        menuTimer = null;
        const now = chanById(e.id);
        if (!now) return;
        const { x, y } = menuPlace(e.box, e.window, e.view);
        insertChoiceMenu(chanChoice(now), t('b.pe.mixCh') + ' · ' + now.name, x, y);
      }, MENU_DELAY);
      return;
    }
    case 'insertShow': {
      if (menuTimer) { clearTimeout(menuTimer); menuTimer = null; }
      closeMenu();
      const c = chanById(e.id);
      if (!c) return;
      const p = chanChoice(c);
      // FL: a double-click on a channel without an insert of its own gives it one
      if (p.value == null && p.free) pickFreeInsert(p); else showInsert(p.value);
      return;
    }
  }
}

/** The list's width (`menuPos`). */
const MENU_W = 240;
type Rect = { x: number; y: number; w: number; h: number };
/**
 * Where the insert list goes in the main window: the plugin window stays in front of the app, so beside that window
 * (left, else right) at the box's height, else under the box. Rects are logical; the app may be zoomed.
 */
export function menuPlace(box: Rect | null, plugin: Rect | null, view: { w: number; h: number } | null): { x: number; y: number } {
  const W = window.innerWidth, k = view && view.w > 0 ? W / view.w : 1;
  if (!box) return { x: Math.max(4, (W - MENU_W) / 2), y: 80 };
  const y = box.y * k;
  if (plugin) {
    const left = plugin.x * k - MENU_W - 6, right = (plugin.x + plugin.w) * k + 6;
    if (left >= 4) return { x: left, y };
    if (right + MENU_W <= W - 4) return { x: right, y };
  }
  return { x: box.x * k, y: (box.y + box.h) * k + 2 };
}

// ---- the values back to the header

/** What each open window's header was last told. */
const sent = new Map<Id, string>();
let syncing = false;
/** Keep every open plugin window's strip up to date. Once, at startup (App). */
export function startHeaderSync() {
  if (syncing) return;
  syncing = true;
  createDetachedRoot(() => {
    effect(() => {
      const ids = openEditors();
      for (const id of ids) {
        const strip = headerStrip(id), json = JSON.stringify(strip);
        if (sent.get(id) === json) continue;
        sent.set(id, json);
        void be().pluginHeaderState(id, strip).catch(() => {});
      }
      // a closed window's next one starts from what the app says then
      for (const id of [...sent.keys()]) if (!ids.has(id)) sent.delete(id);
    });
    // the flip: a plugin window hidden behind the settings window goes when that window closes or shows another
    // channel, and the settings window goes when the plugin window was closed (a click in the Channel Rack); a
    // tab-flipped window keeps no settings window — its panel goes when the plugin window is closed
    effect(() => {
      const cur = win()?.id;
      for (const id of flipped()) {
        if (osTabs().has(id)) {
          if (!editorOpen(id)) { unflip(id); clearOs(id); closeOsTab(id); }
        } else if (tabRects()[id]) {
          if (!editorOpen(id)) { clearTab(id); unflip(id); }
        } else if (id !== cur) { unflip(id); void closeEditor(id); } else if (!editorOpen(id)) { unflip(id); setWin(null); }
      }
    });
  });
}

// ---- the gear's flip between the plugin window and Synkopa's settings window

const [flipped, setFlipped] = createSignal<ReadonlySet<Id>>(new Set());
const unflip = (id: Id) => setFlipped(s => { const n = new Set(s); n.delete(id); return n; });
// which flipped windows' settings view is a window of its own (undocked plugin window):
// it outlives `osTabHosts` (a closing popup drops its host before the unflip lands)
const [osTabs, setOsTabs] = createSignal<ReadonlySet<Id>>(new Set());
const clearOs = (id: Id) => setOsTabs(s => { if (!s.has(id)) return s; const n = new Set(s); n.delete(id); return n; });
/** Whether the plugin window of `id` is flipped to Synkopa's settings view. */
export const isFlipped = (id: Id) => flipped().has(id);
/** Where each tab-flipped window's settings panel docks ({x, y, w, h} in DOM pixels; `z` its order). */
const [tabRects, setTabRects] = createSignal<Record<string, { x: number; y: number; w: number; h: number; z: number }>>({});
const clearTab = (id: Id) => {
  setTabPins(s => { if (!s.has(id)) return s; const n = new Set(s); n.delete(id); return n; });
  setTabRects(m => { if (!(id in m)) return m; const n = { ...m }; delete n[id]; return n; });
};
/** Settings windows pinned on top of the other floating panels — the DOM answer
 * to the header's pin (which keeps the frame above its siblings). */
const [tabPins, setTabPins] = createSignal<ReadonlySet<Id>>(new Set());
export const tabPinned = (id: Id) => tabPins().has(id);
export function pinTab(id: Id) {
  setTabPins(s => { const n = new Set(s); if (n.has(id)) n.delete(id); else n.add(id); return n; });
}
/** The panel's z-index: a pinned one rides over `outerZ`'s band (its maximum is 48). */
export const tabZ = (id: Id) => (tabPins().has(id) ? 49 : tabRects()[id]?.z ?? 0);
/** The docked settings panel's rect for the tab-flipped plugin window of `id` (none while on the plugin view). */
export const tabRect = (id: Id) => tabRects()[id];
/** The ids whose plugin windows are tab-flipped (the settings panel renders for each). */
export const tabFlippedIds = () => [...flipped()].filter(id => tabRects()[id] != null);
/** The app's zoom as last measured against the main window's logical size (plugin windows live in its pixels). */
let zoom = 1;

const [editorsOk, setEditorsOk] = createSignal(false);
let askedEditors = false;
/**
 * Whether the settings window of plugin channel `id` offers its Plugin button: the plugin window is open (hidden
 * behind it), or it can be shown (the plugin has one, and this session can show plugin windows).
 */
export function canShowPlugin(id: Id): boolean {
  if (!askedEditors) { askedEditors = true; void editorsHere().then(setEditorsOk); }
  if (editorOpen(id)) return true;
  const p = pluginOf(id);
  return !!p && p.instrument && editorsOk() && !knownWithoutEditor(p.ref) && !S.fxErrors[id];
}

/**
 * The gear in the plugin window's header of channel `id`: the settings view in place — the
 * window collapses to its header and a settings panel docks under it (FL's tab). Without a
 * flippable plugin window, Synkopa's settings window (`open`) takes its place as before.
 */
export async function flipToSettings(id: Id, open: (id: Id) => void) {
  // the gear toggles: pressed on a flipped window (the stand-in header's gear
  // emits the same event), it goes back to the plugin view
  if (isFlipped(id)) {
    void flipToPlugin(id, () => setWin(null));
    return;
  }
  if (editorOpen(id)) {
    const r = await be().pluginEditorFlip(id, true).catch(() => null);
    if (r?.screen) {
      // the plugin window floats outside the app's: the settings view is a window of
      // its own — the plugin window's very rect — and the plugin window's header joins
      // its top band once it exists, so the pair is one OS window (state/plugTab.ts)
      if (openOsTab(id, r.rect, r.hh ?? 0, unid => void flipToPlugin(unid, () => {}))) {
        await be().pluginEditorFlip(id, true).catch(() => null);
        setOsTabs(s => new Set(s).add(id));
        setFlipped(s => new Set(s).add(id));
        return;
      }
      await be().pluginEditorFlip(id, false).catch(() => null);
    } else if (r) {
      zoom = r.view.w > 0 ? window.innerWidth / r.view.w : 1;
      const z = U.zTop + 1;
      setU('zTop', z);
      setTabRects(m => ({ ...m, [id]: { x: Math.max(0, Math.round(r.rect.x * zoom)), y: Math.round(r.rect.y * zoom), w: Math.round(r.rect.w * zoom), h: Math.round(r.rect.h * zoom), z: outerZ(z) } }));
      setFlipped(s => new Set(s).add(id));
      return;
    }
  }
  const r = editorOpen(id) ? await be().pluginEditorRect(id).catch(() => null) : null;
  open(id);
  if (!r) return;
  zoom = r.view.w > 0 ? window.innerWidth / r.view.w : 1;
  const w = win();
  if (w?.id !== id) return;
  setWin({ ...w, x: Math.max(0, Math.round(r.rect.x * zoom)), y: Math.max(0, Math.round(r.rect.y * zoom)), w: Math.max(360, Math.round(r.rect.w * zoom)) });
  setFlipped(s => new Set(s).add(id));
  await be().pluginEditorShow(id, false).catch(() => false);
}

/** The plugin view again: unflips a tab-flipped window, or the settings window's Plugin
 * button (`close`) puts the plugin window where the settings window was. */
export async function flipToPlugin(id: Id, close: () => void) {
  if (isFlipped(id) && osTabs().has(id)) {
    // unflip first: the cleanup effect must not see a still-flipped window whose
    // settings view is already gone — it would take that as its settings window
    // closed and close the editor. The frame remaps where the settings window stood
    // before the window is destroyed.
    unflip(id);
    clearOs(id);
    await be().pluginEditorFlip(id, false).catch(() => null);
    closeOsTab(id);
    return;
  }
  if (tabRects()[id]) {
    // unflip first: the cleanup effect must not see a still-flipped window whose panel is already gone
    unflip(id);
    clearTab(id);
    await be().pluginEditorFlip(id, false).catch(() => null);
    return;
  }
  // the zoom measured now: the settings window may have been opened from the Channel Rack, not the gear
  const r = editorOpen(id) ? await be().pluginEditorRect(id).catch(() => null) : null;
  if (r && r.view.w > 0) zoom = window.innerWidth / r.view.w;
  else zoom = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--ui-zoom')) || 1;
  const w = win();
  const at = w?.id === id ? { x: w.x / zoom, y: w.y / zoom } : undefined;
  unflip(id);
  close();
  if (editorOpen(id)) { await be().pluginEditorShow(id, true, at).catch(() => false); return; }
  // it was closed meanwhile (or never opened): open it, then put it there
  await showPlugin(id, () => {});
  if (at && editorOpen(id)) await be().pluginEditorShow(id, true, at).catch(() => false);
}

/** The header's plugin-view icon: back to the plugin from the settings view. */
export function onPluginView({ id }: { id: Id }) {
  if (isFlipped(id)) void flipToPlugin(id, () => setWin(null));
}

/** Bring a tab-flipped window's settings panel to the front (its title bar does
 * on press, like every floating panel's). */
export function tabFront(id: Id) {
  if (!tabRects()[id]) return;
  const z = U.zTop + 1;
  setU('zTop', z);
  setTabRects(m => ({ ...m, [id]: { ...m[id], z: outerZ(z) } }));
}

/** A tab-flipped window's settings panel dragged to (`x`, `y`) by its own title
 * bar — a DOM move like every floating panel's, instant. The hidden plugin
 * window's frame is told on the way and at the drop (`be().pluginEditorMove`),
 * so it reappears where the panel was. */
export function moveTab(id: Id, x: number, y: number) {
  if (!tabRects()[id]) return;
  setTabRects(m => ({ ...m, [id]: { ...m[id], x, y } }));
}
export function tabMoved(id: Id) {
  const r = tabRects()[id];
  if (r) void be().pluginEditorMove(id, { x: r.x / zoom, y: r.y / zoom }).catch(() => {});
}
