import { AudibilityLight } from '../ui/AudibilityLight';
// Channel settings window (FL "Channel settings"): click a Channel Rack name to see what makes
// the sound — the synth, Synkopa Instruments or a hosted VST3 instrument (its editor and parameters) — plus level,
// pan, root key, mixer routing and a keyboard to play it.
import { Show } from 'solid-js';
import type { JSX } from '@solidjs/web';
import { effect } from '../lib/reactive';
import { VOL_UNITY, type AutoTarget, type Channel, type Id } from '../api/types';
import { clamp, panText, volText } from '../lib/format';
import { t, type TranslationKey } from '../lib/i18n';
import { noteName } from '../lib/pitch';
import { autoDisplay, autoTweak, autoWheel, controlMenu, isAutomated, isOverridden, paramMenu, type Tweak } from '../state/automation';
import { locateMatches } from '../state/locate';
import { commit } from '../state/edit';
import { audition, chanAudible, chanById, chanOp, channels, toggleChanMute, toggleChanSolo } from '../state/pattern';
import { outerZ, setWin, win, type Win } from '../state/winOrder';
import { docked, say, setU, tucked, U } from '../state/ui';
import { showInsert } from '../state/mixView';
import { ChannelIcon } from '../ui/ChannelIcon';
import { Knob, type KnobSize } from '../ui/Knob';
import { PianoKeys } from '../ui/PianoKeys';
import { InsertPicker } from '../ui/InsertPicker';
import { PluginBody } from './FxWindow';
import { KeysPanel, keysKeyboard } from './KeysPanel';
import { MusicBoxPanel } from './MusicBoxPanel';
import { ResonatorPanel } from './ResonatorPanel';
import { SynthPanel } from './SynthPanel';
import { S } from '../state/store';
import { closeEditor, openSampleEditor } from '../state/actions';
import { togglePlugin } from '../state/pluginWindows';
import { canShowPlugin, flipToPlugin } from '../state/pluginHeader';
import { WindowBoundary } from '../ui/PanelBoundary';
import { createSignal } from '../lib/reactive';
import { FunctionsPage, funcActive, funcOf, funcRange } from './ChannelFunc';
import { ChannelFrame } from './ChannelFrame';
import { ICONS } from '../ui/icons';
import { prefs, setPref } from '../state/prefs';

/** The channel window's page: its instrument, or its Functions (FL's Miscellaneous settings). */
export const [chPage, setChPage] = createSignal<'inst' | 'func'>('inst');

/** Shows the instrument page of the channel window (Locate: a control on it must be visible). */
export function showInstrumentPage(): void {
  setChPage('inst');
}

/** The insert a channel is heard on: its own, else the track of the first playlist clip of a pattern with its
 *  notes (rt.rs `ChanRt::heard`); null when it plays nowhere yet. */
export function chanHeardInsert(c: Channel): Id | null {
  if (c.insert != null) return c.insert;
  const pats = new Set(S.project.patterns.filter(p => p.notes.some(n => n.ch === c.id)).map(p => p.id));
  const first = S.project.clips.filter(x => x.kind === 'pat' && pats.has(x.ref)).sort((a, b) => a.start - b.start)[0];
  return first ? S.project.tracks[first.track]?.insert ?? null : null;
}

/**
 * The gear in the header of an instrument with an interface of its own (the Synth, Synkopa Instruments,
 * a Music Box, a plugin), FL's wrench: the channel's Functions in the window's body, and the instrument
 * again on a second click. A dot on it says something there changes how the notes play. The Sampler has
 * pages of its own, so Functions is one of its tabs.
 */
export function FuncGear(props: { open: () => boolean; active: () => boolean; toggle: () => void }) {
  return <button class={['iconbtn fngear', { on: props.open() }]} data-func-gear aria-pressed={props.open() ? 'true' : 'false'} aria-label={t('b.fn.tab')}
    title={t(props.active() ? 'b.fn.gearOn' : 'b.fn.gearOff')} onClick={props.toggle}>
    <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden="true"><path d={ICONS.gear} fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" /></svg>
    <Show when={props.active()}><i class="fndot" /></Show>
  </button>;
}

/** The channel window over the plugin / pattern windows (it is used last). */
function chanFront() {
  const w = win(); if (!w || (w.z === U.zTop && !tucked(w.z))) return;
  const z = U.zTop + 1;
  setU('zTop', z); setWin({ ...w, z });
}
export function chanWin() {
  const ed = U.editor;
  return ed?.kind === 'channel' ? { id: ed.id, x: ed.x, y: ed.y, w: ed.w } : win();
}

/**
 * Open the channel's window, or close it when it is already showing that channel. A plugin instrument shows its
 * own window instead (FL), and a second click closes that; Synkopa's window comes from its header's gear
 * (`settings`), or when the plugin has no window of its own.
 */
export function toggleChannelWindow(id: Id, settings = false) {
  const w = win();
  const kind = chanById(id)?.kind;
  if (!kind) return;
  if (kind === 'plugin' && !settings) { togglePlugin(id, () => toggleChannelWindow(id, true)); return; }
  if (settings && chanWin()?.id === id) return;
  if (chanWin()?.id === id) { closeChannelWindow(); return; }
  const width = kind === 'synth' || kind === 'hybrid' ? Math.min(1060, window.innerWidth - 20) : kind === 'keys' ? 980 : kind === 'resonator' ? 960 : kind === 'musicbox' ? 760 : kind === 'plugin' ? Math.min(640, window.innerWidth - 20) : Math.min(620, window.innerWidth - 20);
  // beside the Channel Rack: the floating window, or the docked panel's place on screen
  const dk = docked('rack') ? document.querySelector('.rackwin')?.getBoundingClientRect() : undefined;
  const r = dk ? { x: dk.left, y: dk.top, w: dk.width } : U.rackWin, W = window.innerWidth;
  const center = Math.max(20, (W - width) / 2);
  const x = r && r.x + r.w + 8 + width <= W - 10 ? r.x + r.w + 8 : r && r.x - 8 - width >= 10 ? r.x - 8 - width : center;
  const y = r && x !== center ? r.y : kind === 'synth' || kind === 'hybrid' ? 70 : 110;
  if (kind === 'sample') {
    setWin(null);
    openSampleEditor({ kind: 'channel', id }, w ?? { x, y });
    return;
  }
  if (U.editor?.kind === 'channel') closeEditor();
  const z = U.zTop + 1;
  setU({ zTop: z });
  setWin({ id, x: w?.x ?? x, y: w?.y ?? y, w: width, z });
}
export function closeChannelWindow() {
  if (U.editor?.kind === 'channel') closeEditor();
  setWin(null);
}

export function ChannelWindow() {
  effect(() => {
    const w = win();
    if (!w) return;
    const c = chanById(w.id);
    if (c?.kind === 'sample') openSampleEditor({ kind: 'channel', id: c.id }, w);
    if (!c || c.kind === 'sample') setWin(null);
  });
  return (
    <Show when={win()}>
      {w => (
        <Show when={chanById(w().id)}>
          {/* a failure of the window itself (its title bar) keeps a frame that moves and closes */}
          {c => (
            <WindowBoundary name={t('d.ui.pn.chan')} class="chanwin" geom={() => w()} z={outerZ(w().z)} front={chanFront} close={closeChannelWindow} closeTip={t('b.cw.close')}
              move={(x, y) => setWin(v => v && { ...v, x, y })}>
              <Body w={w()} c={c()} />
            </WindowBoundary>
          )}
        </Show>
      )}
    </Show>
  );
}

function Body(props: { w: Win; c: Channel }) {
  const c = () => chanById(props.c.id) ?? props.c;
  const live = () => chanById(props.c.id)!;
  const setPos = (x: number, y: number) => setWin(v => v && { ...v, x, y });
  const plugin = () => { const x = c(); return x.kind === 'plugin' ? x.plugin : undefined; };
  return (
    <ChannelFrame geom={() => props.w} front={chanFront} move={setPos} close={closeChannelWindow} closeTip={t('b.cw.close')} channelId={c().id}
      icon={<ChannelIcon c={c()} size={14} deviceSize={18} />} color={c().color} name={c().name}
      description={t(c().kind === 'synth' ? 'b.cw.kSynth' : c().kind === 'hybrid' ? 'b.cw.kHybrid' : c().kind === 'plugin' ? 'b.cw.kPlugin' : c().kind === 'musicbox' ? 'b.cw.kMusicBox' : c().kind === 'resonator' ? 'b.cw.kResonator' : 'b.cw.kKeys')}
      showInsert={() => showInsert(chanHeardInsert(c()) ?? 0)}
      // first in the title bar, where FL has its wrench: the instrument fills the body, the gear swaps it for what the channel does to its notes
      lead={<FuncGear open={() => chPage() === 'func'} active={() => funcActive(c())} toggle={() => setChPage(chPage() === 'func' ? 'inst' : 'func')} />}
      // a plugin's and a Music Box's root (the pitch of their steps) has no other home while the
      // keyboard is hidden: a Root knob beside the levels, as the Synth's beside its panel
      strip={<ChannelHeadStrip channel={c} pitch={<Show when={c().kind === 'plugin' || c().kind === 'musicbox' || c().kind === 'resonator'}><ChannelRootKnob channel={c()} head /></Show>} insert={
        <InsertPicker value={c().insert} nullLabel={t('b.cw.likeClipTrack')} ops={id => [chanOp(live(), { insert: id })]} label={t('b.pe.mixCh')} free={{ name: c().name, color: c().color }}
          wheelKey={'cwroute' + props.c.id} title={t('b.cw.mixerTip')} />} />}
      // the keyboard under the instrument, off until asked for, for every instrument window (a tall synth wants the room)
      actions={<button class={['iconbtn cwkeys', { on: prefs().chanKeys }]} data-chan-keys aria-pressed={prefs().chanKeys ? 'true' : 'false'} aria-label={t('b.cw.keys')} title={t('b.cw.keysTip')}
        onClick={() => { const on = !prefs().chanKeys; setPref('chanKeys', on); say(t(on ? 'b.cw.keysOn' : 'b.cw.keysOff')); }}>
        <svg width="16" height="13" viewBox="0 0 16 13" aria-hidden="true"><rect x="1" y="1" width="14" height="11" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.3" /><path d="M5.7 7.5V12M10.3 7.5V12" stroke="currentColor" stroke-width="1.1" /><path d="M4.4 1h2.6v6.5H4.4zM9 1h2.6v6.5H9z" fill="currentColor" /></svg>
      </button>}
      preview={{ act: () => audition(c().id, undefined, 0.9, true) }}
      // the plugin's own window again, in this window's place (the reverse of its header's gear)
      after={<Show when={c().kind === 'plugin' && canShowPlugin(c().id)}>
        <button class="chip cwplug" title={t('b.cw.pluginTip')} onClick={() => void flipToPlugin(c().id, closeChannelWindow)}>{t('b.cw.plugin')}</button>
      </Show>}
      // on a screen too short for the whole window, the body scrolls under a title bar that stays put
      boundary={t('d.ui.pn.chan')} scroll>
        <Show when={chPage() === 'func'}><FunctionsPage channel={c} /></Show>
        <div style={{ display: chPage() === 'func' ? 'none' : 'contents' }}>
        <Show when={c().kind === 'synth' || c().kind === 'hybrid'}><SynthPanel c={c()} side={<ChannelRootKnob channel={c()} size="sm" />} /></Show>
        <Show when={c().kind === 'keys' && c()}>{k => <KeysPanel c={k() as Extract<Channel, { kind: 'keys' }>} />}</Show>
        <Show when={c().kind === 'musicbox' && c()}>{k => <MusicBoxPanel c={k() as Extract<Channel, { kind: 'musicbox' }>} />}</Show>
        <Show when={c().kind === 'resonator' && c()}>{k => <ResonatorPanel c={k() as Extract<Channel, { kind: 'resonator' }>} />}</Show>
        {/* keyed by the plugin class: a replaced instrument gets a fresh list, an edit elsewhere keeps its editor open */}
        <Show when={plugin()?.cid} keyed>
          {_cid => <PluginBody id={c().id} plugin={plugin()} instrument />}
        </Show>
        </div>
        <Show when={prefs().chanKeys}>
          <Show when={c().kind === 'keys'} fallback={
            <PianoKeys player={{ ch: c().id }} lo={c().kind === 'musicbox' ? 48 : 36} hi={c().kind === 'musicbox' ? 108 : 96} root={c().root} range={funcRange(c())}
              onRoot={key => { commit([chanOp(live(), { root: key })], t('b.cw.rootCh')); say(t('b.pk.rootSay', { name: c().name, note: noteName(key) })); }} />
          }>
            {/* Synkopa Instruments plays every key at its own pitch (no root): the keyboard shows the instrument's range and keyswitches */}
            <PianoKeys player={{ ch: c().id }} lo={21} hi={108} range={funcRange(c()) ?? keysKeyboard(c() as Extract<Channel, { kind: 'keys' }>).range}
              switches={keysKeyboard(c() as Extract<Channel, { kind: 'keys' }>).switches} />
          </Show>
        </Show>
    </ChannelFrame>
  );
}

/** The channel's LED (FL), in its Channel Rack row and its window's header: lit = it plays. Click = on / off, Ctrl+click or right-click = solo. */
export function ChannelLed(props: { channel: () => Channel }) {
  const c = props.channel;
  const audible = () => chanAudible(c(), channels());
  return <AudibilityLight class="rkled" name={c().name} audible={audible()} muted={!!c().mute} solo={!!c().solo}
    onToggle={() => toggleChanMute(c())} onSolo={() => toggleChanSolo(c())} />;
}

/**
 * A channel window's header strip (FL's channel settings strip), the same for every kind of channel:
 * the LED, pan, volume, then `pitch` where the channel has one, and the mixer box.
 */
export function ChannelHeadStrip(props: { channel: () => Channel; pitch?: JSX.Element; insert: JSX.Element }) {
  return <>
    <ChannelLed channel={props.channel} />
    <ChannelLevelKnobs channel={props.channel()} head />
    {props.pitch}
    {props.insert}
  </>;
}

function ChannelKnob(props: { channel: Channel; lab: TranslationKey; undoLab: TranslationKey; position: () => number; text: () => string; patch: (v: number) => Partial<Channel>; def: number; zero?: number; target?: () => AutoTarget; color?: string; size?: KnobSize; headerValueChars?: number }) {
  const { lab, undoLab, position, text, patch, def, zero, target } = props;
  let g: Tweak | null = null;
  const staticOps = (v: number) => [chanOp(props.channel, patch(v))];
  const reset = () => commit([chanOp(props.channel, patch(def))], t(undoLab));
  return (
    <Knob key={'cw' + lab + props.channel.id} size={props.size} headerValueChars={props.headerValueChars} color={props.color} label={t(lab)} title={t('b.cw.knobTitle')} t={position} text={text}
      automated={() => !!target && isAutomated(target())}
      overridden={() => !!target && isOverridden(target())}
      locate={() => !!target && locateMatches(target())}
      onMenu={(x, y) => target ? paramMenu(x, y, target(), reset, props.channel.color) : controlMenu(x, y, props.channel.name + ' · ' + t(lab), reset, t('a.au.noRoot'))}
      zero={zero != null ? () => zero : undefined}
      onStart={() => { g = autoTweak(target?.() ?? null, t(undoLab), staticOps); }}
      onChange={v => { g?.move(v); say(props.channel.name + ' · ' + t(lab).toLowerCase() + ' ' + text()); }}
      onEnd={() => { g?.end(); g = null; }}
      onReset={reset}
      onWheel={v => autoWheel(target?.() ?? null, 'cw' + lab + props.channel.id, t(undoLab), v, staticOps)} />
  );
}

/** Pan then volume (`head`: the header's small knobs, FL's order). */
export function ChannelLevelKnobs(props: { channel: Channel; sample?: boolean; head?: boolean }) {
  const volT = () => ({ kind: 'chanVol' as const, id: props.channel.id });
  const panT = () => ({ kind: 'chanPan' as const, id: props.channel.id });
  const vol = () => autoDisplay(volT()) ?? props.channel.vol;
  const pan = () => autoDisplay(panT()) ?? props.channel.pan;
  const size = props.head ? 'hd' as const : undefined;
  return <>
    <ChannelKnob channel={props.channel} size={size} lab={props.sample || props.head ? 'd.smp.k.pan' : 'b.cw.pan'} undoLab="b.cw.panCh" position={() => (pan() + 1) / 2} text={() => panText(pan())}
      patch={t => ({ pan: Math.round(clamp(t * 2 - 1, -1, 1) * 100) / 100 })} def={0.5} zero={0.5} target={panT} color="var(--pan)" />
    <ChannelKnob channel={props.channel} size={size} headerValueChars={9} lab={props.sample || props.head ? 'd.smp.k.vol' : 'b.cw.vol'} undoLab="b.cw.volCh" position={vol} text={() => volText(vol())}
      patch={t => ({ vol: Math.round(clamp(t, 0, 1) * 10000) / 10000 })} def={VOL_UNITY} target={volT} />
  </>;
}

/** The channel's root note (`head`: the header's small knob, beside pan and volume). */
export function ChannelRootKnob(props: { channel: Channel; head?: boolean; size?: 'sm' | 'md' | 'hd' }) {
  const lo = 24, hi = 96;
  return <ChannelKnob channel={props.channel} size={props.size ?? (props.head ? 'hd' : undefined)} lab={props.head ? 'b.cw.rootHd' : 'b.cw.root'} undoLab="b.cw.rootCh" position={() => (props.channel.root - lo) / (hi - lo)}
    text={() => noteName(props.channel.root)} patch={t => ({ root: Math.round(lo + clamp(t, 0, 1) * (hi - lo)) })} def={(60 - lo) / (hi - lo)} />;
}

/** The channel's transpose — the pitch knob a plugin window's native header carries. */
export function ChannelTransposeKnob(props: { channel: Channel; head?: boolean }) {
  const SEMIS = 48;
  const tr = () => funcOf(props.channel).transpose;
  const text = () => (tr() === 0 ? '0' : (tr() > 0 ? '+' : '−') + Math.abs(tr()));
  return <ChannelKnob channel={props.channel} size={props.head ? 'hd' : undefined} lab="b.fn.transpose" undoLab="b.fn.transpose" position={() => (tr() + SEMIS) / (2 * SEMIS)}
    text={text} patch={t => ({ func: { ...funcOf(props.channel), transpose: Math.round(clamp(t, 0, 1) * 2 * SEMIS - SEMIS) } })} def={0.5} zero={0.5} />;
}
