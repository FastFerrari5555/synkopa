// The settings view a tab-flipped plugin window trades places with (FL's view
// tabs: the plugin icon and the gear). Docked, the plugin window's frame hides
// whole and this panel is a window of the app's own — the same `.win` + `.winhd`
// every floating panel has, so it drags like they do; the hidden frame is told
// where the panel went and reappears there on unflip. Its toolbar is one row:
// the page tabs, the plugin's badge and path, and the tools.
import { For, Show } from 'solid-js';
import { t } from '../lib/i18n';
import { noteName } from '../lib/pitch';
import { audition, chanById, chanOp } from '../state/pattern';
import { commit } from '../state/edit';
import { findFx, insName } from '../state/store';
import { prefs, setPref } from '../state/prefs';
import { say } from '../state/ui';
import { be } from '../api/backend';
import { chanChoice, flipToPlugin, isFlipped, moveTab, pinTab, tabFlippedIds, tabFront, tabMoved, tabPinned, tabRect, tabZ } from '../state/pluginHeader';
import { closeEditor, pluginLabel } from '../state/pluginWindows';
import { osTabHosts } from '../state/plugTab';
import { Portal, registerDelegatedRoot, unregisterDelegatedRoot } from '@solidjs/web';
import { captureOn, onCleanup } from '../lib/reactive';
import { moveWindow } from '../ui/drag';
import { InsertPicker } from '../ui/InsertPicker';
import { PianoKeys } from '../ui/PianoKeys';
import { PanelBoundary } from '../ui/PanelBoundary';
import { MixControl, PluginBody } from './FxWindow';
import { DeviceIcon, fxDevice } from '../ui/deviceIcons';
import { FunctionsPage, funcActive, funcRange } from './ChannelFunc';
import { ChannelHeadStrip, ChannelTransposeKnob, chPage, setChPage } from './ChannelWindow';
import * as A from '../state/actions';
import { PLUGIN_FORMAT_LABEL, type Channel, type Id, type PluginRef } from '../api/types';

/** The header's buttons, drawn from the same numbers as the native plugin header
 * (`header.rs`: `play`, `gear`, `dock`, `pin`, `cross` at its icon scale 1.15), in
 * CSS px about the cell's centre — so a docked flip and a floating one show the
 * same glyphs at the same size. */
const HD_PLAY = 'M-5.52 -6.67L5.52 0L-5.52 6.67Z';
const HD_GEAR = (() => {
  const O = 7.59, B = 5.635, H = 2.3, w = 0.22 * 45;
  const pt = (r: number, deg: number) => { const a = deg * Math.PI / 180; return (r * Math.cos(a)).toFixed(2) + ' ' + (r * Math.sin(a)).toFixed(2); };
  let d = 'M' + pt(B, -w);
  for (let i = 0; i < 8; i++) { const c = i * 45; d += `L${pt(O, c - w)}A${O} ${O} 0 0 1 ${pt(O, c + w)}L${pt(B, c + w)}A${B} ${B} 0 0 1 ${pt(B, c + 45 - w)}`; }
  return d + `ZM${H} 0A${H} ${H} 0 1 0 ${-H} 0A${H} ${H} 0 1 0 ${H} 0Z`;
})();
const HD_DOCK = 'M-6.44 -5.06H6.44V5.06H-6.44ZM-5.405 -4.025V4.025H5.405V-4.025Z';
const HD_DOCK_ARROW = 'M-2.53 1.78V3.28L2.53 -1.78V-3.28ZM-0.92 -3.105H3.105V-1.955H-0.92ZM1.955 -3.105H3.105V0.92H1.955Z';
const HD_PIN = 'M-2.11 -0.575A2.875 2.875 0 1 1 2.11 -0.575ZM-2.415 -0.575H2.415L0.805 3.565H-0.805ZM-0.483 3.565H0.483V5.29H-0.483Z';
const HD_CROSS = 'M-5.69 -5.69H-4.47L5.69 4.47V5.69H4.47L-5.69 -4.47ZM5.69 -5.69H4.47L-5.69 4.47V5.69H-4.47L5.69 -4.47Z';
const HdGlyph = (p: { d: string; over?: string }) => (
  <svg width="20" height="20" viewBox="-10 -10 20 20" fill="currentColor" aria-hidden="true">
    <path d={p.d} fill-rule="evenodd" />
    {p.over ? <path d={p.over} /> : null}
  </svg>
);

/** One settings panel per tab-flipped plugin window: a DOM panel docked in the app's
 * window when the plugin window is docked, or the same component portaled into a bare
 * OS window under its header when it floats (state/plugTab.ts). */
export function PluginTabs() {
  return (
    <>
      <For each={tabFlippedIds()}>{id => <PluginTab id={id} />}</For>
      <For each={Object.keys(osTabHosts()).map(Number)}>{id => (
        <Show when={osTabHosts()[id]} keyed>{host => <Show when={isFlipped(id)}><OsPluginTab id={id} host={host} /></Show>}</Show>
      )}</For>
    </>
  );
}

function PluginTab(props: { id: Id }) {
  const r = () => tabRect(props.id);
  // the window's own title bar: the plugin's name and kind, the channel's strip,
  // then the header's buttons in its order — the undocked window's stand-in
  // header draws the same layout natively, so docked and floating flips look alike
  const label = () => pluginLabel(props.id);
  const move = (e: PointerEvent) => moveWindow(e, () => r()!, (x, y) => moveTab(props.id, x, y), () => tabMoved(props.id));
  return (
    <Show when={r() && isFlipped(props.id)}>
      <div class="win plugtab" data-plugtab={props.id}
        ref={captureOn('pointerdown', () => tabFront(props.id))}
        style={{ left: r()!.x + 'px', top: r()!.y + 'px', width: r()!.w + 'px', height: r()!.h + 'px', 'z-index': tabZ(props.id) }}>
        <div class="winhd plughd" onPointerDown={move}>
          <span class="title ell">{label().title}</span>
          <span class="sub ell">{label().subtitle}</span>
          <div style={{ flex: 1 }} />
          <div class="winstrip">
            <Show when={chanById(props.id)}>{c => (
              <ChannelHeadStrip channel={c}
                pitch={<ChannelTransposeKnob channel={c()} head />}
                insert={<InsertPicker {...chanChoice(c())} title={t('b.cw.mixerTip')} />} />
            )}</Show>
            <Show when={!chanById(props.id) && findFx(props.id)}>{ff => <MixControl fx={ff().f} />}</Show>
          </div>
          <button class="iconbtn" title={t('b.cw.pluginTip')} aria-label={t('b.cw.pluginTip')} onClick={() => void flipToPlugin(props.id, () => {})}>
            <HdGlyph d={HD_PLAY} />
          </button>
          <button class="iconbtn on" title={t('b.cw.pluginTip')} aria-label={t('b.cw.pluginTip')} aria-pressed="true" onClick={() => void flipToPlugin(props.id, () => {})}>
            <HdGlyph d={HD_GEAR} />
          </button>
          <button class="iconbtn dockbtn" title={t('b.dk.floatTip')} aria-label={t('b.dk.floatTip')} onClick={() => void be().pluginEditorDock(props.id, false)}>
            <HdGlyph d={HD_DOCK} over={HD_DOCK_ARROW} />
          </button>
          <button class={['iconbtn', { on: tabPinned(props.id) }]} title={t('b.pe.pinTip')} aria-label={t('b.pe.pinTip')} aria-pressed={tabPinned(props.id) ? 'true' : 'false'} onClick={() => pinTab(props.id)}>
            <HdGlyph d={HD_PIN} />
          </button>
          <button class="closebtn" title={t('b.pe.close')} aria-label={t('b.pe.close')} onClick={() => closeEditor(props.id)}>
            <HdGlyph d={HD_CROSS} />
          </button>
        </div>
        <PluginTabView id={props.id} />
      </div>
    </Show>
  );
}

/** The settings view in the floating window: same content, portaled into its document
 * (Detached.tsx's pane does the same for the detached panels). */
function OsPluginTab(props: { id: Id; host: HTMLElement }) {
  // Solid hands events to their handlers from a listener on the root it rendered into; the
  // window's events never reach the main window's root, so its own root listens too
  const root = props.host.parentElement ?? props.host;
  registerDelegatedRoot(root);
  onCleanup(() => unregisterDelegatedRoot(root));
  return <Portal mount={props.host}><PluginTabView id={props.id} /></Portal>;
}

/** The settings view itself: the channel's tabs or the effect's list (what a plugin
 * window flips to, in whatever surface). */
function PluginTabView(props: { id: Id }) {
  return (
    <PanelBoundary name={t('d.ui.pn.chan')}>
      <Show when={chanById(props.id)} fallback={<FxTab id={props.id} />}>
        {c => <ChanTab c={c()} />}
      </Show>
    </PanelBoundary>
  );
}

/** The plugin's format badge + vendor·path, inline in the toolbar (what the body's
 * top row shows in a standalone window — chromeless there, it lives here). */
function PluginMeta(props: { plugin?: PluginRef }) {
  return (
    <>
      <span class="fxp-badge" style={{ flex: 'none' }}>{PLUGIN_FORMAT_LABEL[props.plugin?.format ?? 'vst3']}</span>
      <span class="note ell" style={{ flex: 1, 'min-width': 0 }} title={props.plugin?.cid}>
        {[props.plugin?.vendor, props.plugin?.path || props.plugin?.cid].filter(Boolean).join(' · ')}
      </span>
    </>
  );
}

/** The settings view of a plugin instrument channel: the plugin's parameters or its
 * Functions behind tabs (the same `chPage` the settings window's gear toggles), with
 * the badge, the keyboard toggle and the audition preview inline. */
function ChanTab(props: { c: Channel }) {
  const c = () => chanById(props.c.id) ?? props.c;
  const plugin = () => { const x = c(); return x.kind === 'plugin' ? x.plugin : undefined; };
  return (
    <div class="tabpanel">
      <div class="tabtools">
        <div class="seg">
          <button class={{ on: chPage() !== 'func' }} onClick={() => setChPage('inst')}>{t('b.cw.plugin')}</button>
          <button class={{ on: chPage() === 'func' }} aria-pressed={chPage() === 'func' ? 'true' : 'false'} title={t(funcActive(c()) ? 'b.fn.gearOn' : 'b.fn.gearOff')} onClick={() => setChPage('func')}>
            {t('b.fn.tab')}<Show when={funcActive(c())}><i class="fndot" /></Show>
          </button>
        </div>
        <PluginMeta plugin={plugin()} />
        <button class={['iconbtn cwkeys', { on: prefs().chanKeys }]} data-chan-keys aria-pressed={prefs().chanKeys ? 'true' : 'false'} aria-label={t('b.cw.keys')} title={t('b.cw.keysTip')}
          onClick={() => { const on = !prefs().chanKeys; setPref('chanKeys', on); say(t(on ? 'b.cw.keysOn' : 'b.cw.keysOff')); }}>
          <svg width="16" height="13" viewBox="0 0 16 13" aria-hidden="true"><rect x="1" y="1" width="14" height="11" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.3" /><path d="M5.7 7.5V12M10.3 7.5V12" stroke="currentColor" stroke-width="1.1" /><path d="M4.4 1h2.6v6.5H4.4zM9 1h2.6v6.5H9z" fill="currentColor" /></svg>
        </button>
        <button class="smallbtn" title={t('b.cw.previewTitle')} onClick={() => audition(c().id, undefined, 0.9, true)}>{t('b.cw.preview')}</button>
      </div>
      <div class="tabbody">
        <Show when={chPage() === 'func'}><FunctionsPage channel={c} /></Show>
        <div style={{ display: chPage() === 'func' ? 'none' : 'contents' }}>
          <Show when={plugin()?.cid} keyed>
            {_cid => <PluginBody id={c().id} plugin={plugin()} instrument chromeless />}
          </Show>
        </div>
        <Show when={prefs().chanKeys}>
          <PianoKeys player={{ ch: c().id }} lo={36} hi={96} root={c().root} range={funcRange(c())}
            onRoot={key => { commit([chanOp(chanById(c().id) ?? c(), { root: key })], t('b.cw.rootCh')); say(t('b.pk.rootSay', { name: c().name, note: noteName(key) })); }} />
        </Show>
      </div>
    </div>
  );
}

/** The settings view of a plugin effect: its parameter list, with the bypass
 * toggle and the badge inline (the window's Plugin button is the header's tab). */
function FxTab(props: { id: Id }) {
  const ff = () => findFx(props.id);
  return (
    <Show when={ff()}>
      {got => {
        const fx = () => got().f;
        return (
          <div class="tabpanel">
            <div class="tabtools">
              <button class={['pwr', { off: fx().bypass }]} title={fx().bypass ? t('c.fx.bypassOn') : t('c.fx.bypassOff')}
                onPointerDown={e => { e.stopPropagation(); A.toggleBypass(fx().id); }} />
              <DeviceIcon d={fxDevice(fx())} size={18} />
              <span class="ell" style={{ flex: 'none', 'max-width': '40%', font: '12px var(--sans)', color: 'var(--dim)' }}>{A.fxName(fx())} · {insName(got().m)}</span>
              <Show when={fx().bypass}><span class="bypasstag">BYPASS</span></Show>
              <PluginMeta plugin={fx().plugin} />
            </div>
            <div class="tabbody">
              <PluginBody id={fx().id} plugin={fx().plugin} chromeless />
            </div>
          </div>
        );
      }}
    </Show>
  );
}
