// The settings panel docked under a tab-flipped plugin window's header (FL's view
// tabs: the plugin icon and the gear). The native header stays — the gear is lit
// on this view — and this panel covers where the plugin's interface was. Its
// toolbar is one row: the page tabs, the plugin's badge and path, and the tools.
import { For, Show } from 'solid-js';
import { t } from '../lib/i18n';
import { noteName } from '../lib/pitch';
import { audition, chanById, chanOp } from '../state/pattern';
import { commit } from '../state/edit';
import { findFx, insName } from '../state/store';
import { prefs, setPref } from '../state/prefs';
import { say } from '../state/ui';
import { isFlipped, tabFlippedIds, tabRect } from '../state/pluginHeader';
import { osTabHosts } from '../state/plugTab';
import { Portal, registerDelegatedRoot, unregisterDelegatedRoot } from '@solidjs/web';
import { onCleanup } from '../lib/reactive';
import { PianoKeys } from '../ui/PianoKeys';
import { PanelBoundary } from '../ui/PanelBoundary';
import { PluginBody } from './FxWindow';
import { DeviceIcon, fxDevice } from '../ui/deviceIcons';
import { FunctionsPage, funcActive, funcRange } from './ChannelFunc';
import { chPage, setChPage } from './ChannelWindow';
import * as A from '../state/actions';
import { PLUGIN_FORMAT_LABEL, type Channel, type Id, type PluginRef } from '../api/types';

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
  return (
    <Show when={r() && isFlipped(props.id)}>
      <div class="win plugtab" data-plugtab={props.id}
        style={{ left: r()!.x + 'px', top: r()!.y + 'px', width: r()!.w + 'px', height: r()!.h + 'px', 'z-index': r()!.z }}>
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
