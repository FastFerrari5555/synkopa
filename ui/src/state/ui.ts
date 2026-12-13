// UI-only state (not saved, not undone).
import { createRoot } from 'solid-js';
import { createSignal, createStore, effect } from '../lib/reactive';
import { t } from '../lib/i18n';
import type { AutoTarget, ClipKind, Id } from '../api/types';
import type { MenuGlyph } from '../ui/menuIcons';
import type { DeviceRef } from '../ui/deviceIcons';
import { parseLayout, type Geo } from '../lib/layout';
import { activeSurface } from '../ui/surfaces';
import { defaultDock, defaultHomes, defaultSizes, isDocked, type DockHomes, type DockLayout, type PaneId, type PaneSizes } from '../lib/dock';
export { parseLayout } from '../lib/layout';

export type Tool = 'draw' | 'paint' | 'erase' | 'mute' | 'slip' | 'slice' | 'select';

/** The LFO dialog's request (`state/automation.ts` opens it, `views/LfoDialog.tsx` renders it):
 * a new automation for a control over `start`..`start+len`, or a regen of an existing clip. */
export type LfoRequest =
  | { mode: 'create'; target: AutoTarget; start: number; len: number; paramLabel?: string; current?: number; color?: string }
  | { mode: 'clip'; clipId: Id };

/** `z`: stacking order — the most recently opened/focused window has the highest. */
export interface PlugWin { fxId: Id; x: number; y: number; w: number; z: number }
/** `melody`: open with this channel's notes as the reference (`span`: seconds of the source; a Piano roll selection). */
export interface PitchWin { clipId: Id; x: number; y: number; w: number; h: number; z?: number; melody?: { channel: Id; span?: [number, number] | null } }
/** `take`: for a comp clip, the take the window shows (the one heard where it was opened). */
export type SampleTarget = { kind: 'clip' | 'channel'; id: Id; take?: Id };
/** `z`: its place in the window stacking order (`UiState.zTop`), see `outerZ`. */
export type EditorWin = SampleTarget & { x: number; y: number; w: number; z?: number };
export interface MusicWin { clipId?: Id; fxId?: Id }
/**
 * A pattern window: the Channel Rack (F6) or the Piano roll (F7), open while set. Both show the
 * current pattern (`UiState.pat`); the piano roll edits the selected channel. Floating, they live
 * in the effect-window layer (F5 / a playlist click hide them with the effect windows, "Windows"
 * brings them back) at x/y/w/h; docked (`UiState.dock`) they sit in the main layout and
 * x/y/w/h keep the floating place for when they float again.
 */
export interface PatWin { x: number; y: number; w: number; h: number; z: number }

export type MenuItem =
  | { t: 'title'; label: string; detail?: string; rename?: { label: string; title?: string; act: () => void } }
  | { t: 'sep' }
  /** Small section heading inside a menu. */
  | { t: 'sec'; label: string }
  /** Opens a nested menu on hover. `glyph` overrides the icon guessed from the label. */
  | { t: 'sub'; label: string; items: MenuItem[]; glyph?: MenuGlyph; device?: DeviceRef }
  /** `icon` (24×24 stroke path in a coloured tile) wins over `glyph`, which wins over the label guess. */
  | { t: 'item'; label: string; kbd?: string; act: () => void; danger?: boolean; disabled?: boolean; icon?: string; iconColor?: string; title?: string; glyph?: MenuGlyph;
      /** A device's own icon (deviceIcons.tsx): wins over `icon` and `glyph`. */
      device?: DeviceRef;
      /** A standalone command label when the menu already supplies context. */
      paletteLabel?: string;
      /** A toggle: shows a check mark in the icon slot while on (and nothing while off). */
      checked?: boolean }
  | { t: 'swatches'; current?: string; pick: (c: string) => void }
  /** Row of instrument icons; picking the current one clears it. */
  | { t: 'icons'; current?: string | null; suggested?: string | null; color?: string; pick: (id: string | null) => void }
  | { t: 'gain'; clipId: Id }
  | { t: 'rename'; value: string; done: (v: string) => void }
  | { t: 'gradient'; from: string; to: string; count: number; apply: (colors: string[]) => void }
  /** A row of small toggle buttons (one click picks, menu stays coherent with the current value). */
  | { t: 'chips'; label?: string; options: string[]; optionLabels?: string[]; active: number; pick: (i: number) => void; disabled?: boolean; close?: boolean };

export interface Menu { x: number; y: number; items: MenuItem[] }

export interface UiState {
  tool: Tool; snap: number; bw: number;
  /** Brush source: a clicked playlist clip paints that exact region; a Browser pick paints the full source. */
  sel: Id[]; cur: { kind: ClipKind; ref: Id; clipId: Id | null } | null;
  start: number; follow: boolean; alt: boolean;
  /** The Mixer is hidden: docked alone in its strip it is a thin handle (`paneSize.mix`: the size it opens to again). */
  mixMin: boolean; mixSel: Id; fxSel: Id | null; fxDrag: Id | null;
  /** Mixer strips selected besides `mixSel` (Ctrl+Shift+click, FL): their faders and mutes move together. */
  mixMulti: Id[];
  /** F9: the Mix view fills the workspace with the mixer (not saved: a launch starts in the arrange layout). */
  mixView: boolean;
  plugs: PlugWin[];
  /**
   * Floating windows tucked behind the workspace (FL-style: clicking the playlist brings it to the front):
   * those whose place in the stack (`z`) is at most `tuckZ`. A window opened or raised afterwards gets a
   * higher `z` and shows on its own; the others stay tucked until F5 / the toolbar shows them.
   */
  plugsHidden: boolean; tuckZ: number;
  editor: EditorWin | null; menu: Menu | null; help: boolean; settings: boolean; exportOpen: boolean; videoExportOpen: boolean;
  /** The LFO tool dialog (issue #478), when open. */
  lfo: LfoRequest | null;
  /** The "MIDI mappings" manager (Ctrl+Alt+M): every CC binding of the project in one list. */
  midiMaps: boolean;
  /** True while `exportAudio` is in flight (so Escape can abort and report). */
  exportBusy: boolean;
  /** True while exportVideo is in flight (so Escape can abort and report). */
  videoExportBusy: boolean;
  projectZipBusy: boolean;
  openingProject: boolean;
  vstPicker: { insId: Id } | null;
  /** add-effect picker, anchored at (x, y) (−1 = centred) */
  fxPicker: { insId: Id; x: number; y: number } | null;
  /** "Load FX chain preset" list for an insert, opened at x/y. */
  fxChainWin: { insId: Id; x: number; y: number } | null;
  musicWin: MusicWin | null;
  /** The "New song sketch" dialog (the Song Starter's genre picker). */
  newProjWin: boolean;
  /** The "Missing audio" dialog (relink moved files). */
  missingOpen: boolean;
  /** The plugin diagnosis dialog: the plugin whose isolated worker isn't answering. */
  pluginDiag: Id | null;
  /** The "Import MIDI" dialog: the file, where a new pattern goes, or the channel a part goes into. */
  midiWin: { path: string; beat?: number; track?: number; into?: { pattern: Id; ch: Id } } | null;
  /** The "Import MusicXML" dialog: the file, where a new pattern goes, or the channel a part goes into. */
  musicxmlWin: { path: string; beat?: number; track?: number; into?: { pattern: Id; ch: Id } } | null;
  readout: string;
  headW: number; pickW: number; pickOpen: boolean; browserTab: 'patterns' | 'audio' | 'library';
  /** Whole Library sections the user closed (STANDARD LIBRARY, KITS, FOLDERS); absent = open. Survives a restart. */
  browserSec: Record<'std' | 'kits' | 'folders', boolean | undefined>;
  ghost: { x: number; y: number; name: string; color: string } | null;
  dragOver: boolean;
  /** The files being dragged in include a project (.synkopa / .zip): dropping opens it instead of adding audio. */
  dragProject: boolean;
  eqSel: Record<number, number>;
  fetMode: Record<number, 'gr' | 'out'>;
  pitchEd: PitchWin | null;
  /** The current pattern (FL's pattern selector): what the Channel Rack, the Piano roll and PAT mode show. */
  pat: Id | null;
  /** The selected Channel Rack channel: the Piano roll's channel, the graph editor's, the typing keyboard's. */
  selCh: Id | null;
  /** More selected Channel Rack channels (Shift+click / Shift+Ctrl+click), `selCh` among them; empty = only `selCh`. */
  chSel: Id[];
  /** Patterns selected together in the Browser (Ctrl / Shift+click), to drag onto the Playlist at once; empty = none. */
  patSel: Id[];
  /** Project sounds selected in the Browser's Audio tab (Ctrl / Shift+click), in pick order; empty = only `cur`. */
  srcSel: Id[];
  rackWin: PatWin | null;
  rollWin: PatWin | null;
  /** Which panels (Channel Rack, Piano roll, Mixer) are docked and where (`lib/dock.ts`); the others float. */
  dock: DockLayout;
  /** The docked panels' wanted thickness per edge kind (the rack's `w` 0 = as wide as the pattern). */
  paneSize: PaneSizes;
  /** Where the dock button puts each panel back. */
  dockHome: DockHomes;
  /** Panels detached into a window of their own (FL Studio's Detached option, `state/detach.ts`); never docked at the same time. */
  detached: PaneId[];
  /** Where each panel's detached window was last (screen px): detaching it again puts it back there, on another monitor too. */
  detachRect: Partial<Record<PaneId, Geo>>;
  /** Where the floating Channel Rack / Piano roll was last (they reopen there, also after a restart). */
  rackFloat: Geo | null; rollFloat: Geo | null;
  /** The floating Piano roll fills everything under the toolbar (follows the app window, reopens full screen). */
  rollMax: boolean;
  /** The floating Mixer's place (used while it is not docked; `mixMin`: closed). */
  mixWin: PatWin;
  /** The Channel Rack's graph editor (per-step velocity / key of the selected channel) is shown. */
  rackGraph: 'vel' | 'key' | 'pan' | 'shift' | null;
  /** Height (px) the user gave the Piano roll's lane (velocity, pan, fine pitch); it stays within what the window leaves. */
  rollLaneH: number;
  /** True while the engine loops a pattern on its own (telemetry `patBeat` ≥ 0). */
  patPlaying: boolean;
  /** track id → take lanes expanded */
  takesOpen: Record<number, boolean>;
  /** comp time selection (comp beats): the last swiped range, the target of Ctrl+↑/↓ */
  compSel: { clipId: Id; from: number; to: number } | null;
  /** selected points of one automation clip's envelope (indices into its points) */
  autoSel: { clip: Id; idx: number[] } | null;
  /** next z for plugin windows (monotonic) */
  zTop: number;
  marquee: { x0: number; y0: number; x1: number; y1: number } | null;
  /** True while the engine reports playback (from telemetry flags / transport replies). */
  playing: boolean;
  previewing: boolean;
  previewPath: string | null;
  /** Dragging an audio clip's edge stretches it instead of trimming (Shift+M). Not saved: a
   *  launch starts in trim mode, so a forgotten stretch mode cannot surprise the next session. */
  stretchMode: boolean;
}

/**
 * A request to bring a Playlist spot into view: the track (index) and beat of something just made
 * off screen (an automation clip on a new bottom track). `n` makes each request a new value.
 */
export const [revealReq, setRevealReq] = createSignal<{ track: number; beat: number; n: number } | null>(null);
export const revealInPlaylist = (track: number, beat: number) => setRevealReq(r => ({ track, beat, n: (r?.n ?? 0) + 1 }));

export const [U, setU] = createStore<UiState>({
  tool: 'draw', snap: -1, bw: 22, sel: [], cur: { kind: 'pat', ref: 1, clipId: null },
  start: 0, follow: true, alt: false,
  mixMin: false, mixView: false, mixSel: 6, fxSel: 903, fxDrag: null, mixMulti: [],
  plugs: [], plugsHidden: false, tuckZ: 0, editor: null, menu: null, help: false, settings: false, exportOpen: false, videoExportOpen: false, midiMaps: false, exportBusy: false, videoExportBusy: false, vstPicker: null, fxPicker: null, fxChainWin: null, musicWin: null, newProjWin: false, missingOpen: false, pluginDiag: null, midiWin: null, musicxmlWin: null, lfo: null,
  openingProject: false,
  projectZipBusy: false,
  readout: t('d.ui.ready'),
  headW: 196, pickW: 220, pickOpen: true, browserTab: 'patterns',
  browserSec: { std: undefined, kits: undefined, folders: undefined },
  ghost: null, dragOver: false, dragProject: false, eqSel: {}, fetMode: {}, pitchEd: null, pat: 1, selCh: null, chSel: [], patSel: [], srcSel: [], rackWin: null, rollWin: null,
  dock: defaultDock(), paneSize: defaultSizes(), dockHome: defaultHomes(), detached: [], detachRect: {}, rackFloat: null, rollFloat: null, rollMax: true, mixWin: { x: 120, y: 140, w: 1100, h: 420, z: 0 },
  rackGraph: null, rollLaneH: 92, patPlaying: false, takesOpen: {}, compSel: null, autoSel: null, zTop: 1, marquee: null,
  playing: false, previewing: false, previewPath: null, stretchMode: false,
});

// Until the first status message the readout follows the language (a live switch re-translates "Ready").
let readoutPristine = true;
createRoot(() => effect(() => { const ready = t('d.ui.ready'); if (readoutPristine) setU('readout', ready); }));

// The working set-up survives a restart: tool, snap, zoom, follow and the panel layout used to
// reset on every launch (the mixer reopened, the browser went back to the Project tab, ...).
const LAYOUT_KEY = 'wave.layout';
try { setU(parseLayout(localStorage.getItem(LAYOUT_KEY))); } catch { /* private window */ }
const geo = (w: PatWin): Geo => ({ x: w.x, y: w.y, w: w.w, h: w.h });
createRoot(() => effect(() => {
  const s = JSON.stringify({ tool: U.tool, snap: U.snap, bw: U.bw, follow: U.follow, mixMin: U.mixMin, headW: U.headW, pickW: U.pickW, pickOpen: U.pickOpen, browserTab: U.browserTab, browserSec: U.browserSec,
    dock: U.dock, paneSize: U.paneSize, dockHome: U.dockHome, detached: U.detached, detachRect: U.detachRect, rollMax: U.rollMax, rollLaneH: U.rollLaneH,
    // the floating place: live while the window is open (a restart with it open keeps it), else where it closed
    rackFloat: U.rackWin ? geo(U.rackWin) : U.rackFloat, rollFloat: U.rollWin ? geo(U.rollWin) : U.rollFloat, mixFloat: geo(U.mixWin) });
  try { localStorage.setItem(LAYOUT_KEY, s); } catch { /* private window */ }
}));
/** A floating window at stack place `z` is tucked behind the workspace (see `plugsHidden`). */
export const tucked = (z: number | undefined) => U.plugsHidden && (z ?? 0) <= U.tuckZ;
/** The panel is docked (anywhere); otherwise it floats as a window when open. */
export const docked = (id: PaneId) => isDocked(U.dock, id);
/** The panel lives in a window of its own (when open). */
export const detached = (id: PaneId) => U.detached.includes(id);
export const say = (msg: string) => { readoutPristine = false; setU('readout', msg); };
export const closeMenu = () => { if (U.menu) setU('menu', null); };

/**
 * After a lane was inserted at `i` ([`insertTrackOps`]): ids stay with their slots while the
 * lanes shift down, so what is keyed by a slot's id must follow the lanes — the open take lanes.
 * `ids` are the track ids before the insert, `movedId` the id the insert appended.
 */
export function shiftTakesOpen(ids: readonly Id[], i: number, movedId: Id) {
  const n = ids.length;
  // the setter merges, so the fresh lane's key is freed with an undefined, which the store deletes
  const open = Object.fromEntries([
    ...ids.map((id, j) => [id, j === i ? undefined : U.takesOpen[ids[j < i ? j : j - 1]]]),
    // appending (i = n): every lane keeps its slot, the appended one starts with none
    [movedId, i < n ? U.takesOpen[ids[n - 1]] : undefined],
  ]);
  setU('takesOpen', { ...U.takesOpen, ...open });
}
export function menuPos(x: number, y: number, h: number, w: Window = window) {
  return { x: Math.max(4, Math.min(x, w.innerWidth - 240)), y: Math.max(4, Math.min(y, w.innerHeight - h)) };
}
/** The window the open menu shows in: where the user right-clicked (a detached panel's window too). */
export const [menuSurface, setMenuSurface] = createSignal<Window>(typeof window === 'undefined' ? (undefined as unknown as Window) : window);
export function openMenu(x: number, y: number, items: MenuItem[], h = 300) {
  const w = activeSurface();
  setMenuSurface(() => w);
  setU('menu', { ...menuPos(x, y, h, w), items });
}
export function openRename(x: number, y: number, value: string, done: (v: string) => void, title = t('d.ui.renameTitle')) {
  openMenu(x, y, [{ t: 'title', label: title }, { t: 'rename', value, done }], 80);
}
export function openGradient(x: number, y: number, from: string, to: string, count: number, apply: (colors: string[]) => void) {
  openMenu(x, y, [
    { t: 'title', label: t('a.ui.gradientTitle', { n: count }) },
    { t: 'gradient', from, to, count, apply },
  ], 210);
}
