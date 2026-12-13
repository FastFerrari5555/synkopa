// The settings panel docked under a tab-flipped plugin window's header (FL's view
// tabs: the plugin icon and the gear). The native header stays — the gear is lit
// on this view — and this panel covers where the plugin's interface was.
import { For, Show } from 'solid-js';
import { t } from '../lib/i18n';
import { noteName } from '../lib/pitch';
import { audition, chanById, chanOp } from '../state/pattern';
import { commit } from '../state/edit';
import { findFx, insName } from '../state/store';
import { prefs, setPref } from '../state/prefs';
import { say } from '../state/ui';
import { canShowPlugin, flipToPlugin, isFlipped, tabFlippedIds, tabRect } from '../state/pluginHeader';
import { PianoKeys } from '../ui/PianoKeys';
import { PanelBoundary } from '../ui/PanelBoundary';
import { PluginBody } from './FxWindow';
import { DeviceIcon, fxDevice } from '../ui/deviceIcons';
import { FunctionsPage, funcActive, funcRange } from './ChannelFunc';
import { chPage, FuncGear, setChPage } from './ChannelWindow';
import * as A from '../state/actions';
import type { Channel, Id } from '../api/types';

/** One docked settings panel per tab-flipped plugin window. */
export function PluginTabs() {
  return <For each={tabFlippedIds()}>{id => <PluginTab id={id} />}</For>;
}

function PluginTab(props: { id: Id }) {
  const r = () => tabRect(props.id);
  return (
    <Show when={r() && isFlipped(props.id)}>
      <div class="win plugtab" data-plugtab={props.id}
        style={{ left: r()!.x + 'px', top: r()!.y + 'px', width: r()!.w + 'px', height: r()!.h + 'px', 'z-index': r()!.z }}>
        <PanelBoundary name={t('d.ui.pn.chan')}>
          <Show when={chanById(props.id)} fallback={<FxTab id={props.id} />}>
            {c => <ChanTab c={c()} />}
          </Show>
        </PanelBoundary>
      </div>
    </Show>
  );
}

/** A back-to-plugin chip: the panel's own way to the plugin view (the header's play icon is the main one). */
function PluginChip(props: { id: Id }) {
  return (
    <button class="chip cwplug" title={t('b.cw.pluginTip')} onClick={() => void flipToPlugin(props.id, () => {})}>{t('b.cw.plugin')}</button>
  );
}

/** The settings view of a plugin instrument channel: the same body its settings
 * window shows (its Functions and keyboard included), minus the window chrome the
 * native header already gives. */
function ChanTab(props: { c: Channel }) {
  const c = () => chanById(props.c.id) ?? props.c;
  const plugin = () => { const x = c(); return x.kind === 'plugin' ? x.plugin : undefined; };
  return (
    <div class="tabpanel">
      <div class="tabtools">
        <FuncGear open={() => chPage() === 'func'} active={() => funcActive(c())} toggle={() => setChPage(chPage() === 'func' ? 'inst' : 'func')} />
        <span class="ell" style={{ flex: 1, 'min-width': 0, font: '12px var(--sans)', color: 'var(--dim)' }}>{c().name}</span>
        <button class={['iconbtn cwkeys', { on: prefs().chanKeys }]} data-chan-keys aria-pressed={prefs().chanKeys ? 'true' : 'false'} aria-label={t('b.cw.keys')} title={t('b.cw.keysTip')}
          onClick={() => { const on = !prefs().chanKeys; setPref('chanKeys', on); say(t(on ? 'b.cw.keysOn' : 'b.cw.keysOff')); }}>
          <svg width="16" height="13" viewBox="0 0 16 13" aria-hidden="true"><rect x="1" y="1" width="14" height="11" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.3" /><path d="M5.7 7.5V12M10.3 7.5V12" stroke="currentColor" stroke-width="1.1" /><path d="M4.4 1h2.6v6.5H4.4zM9 1h2.6v6.5H9z" fill="currentColor" /></svg>
        </button>
        <button class="iconbtn" aria-label={t('b.cw.previewTitle')} title={t('b.cw.previewTitle')} onClick={() => audition(c().id, undefined, 0.9, true)}>▶</button>
        <Show when={canShowPlugin(c().id)}><PluginChip id={c().id} /></Show>
      </div>
      <div class="tabbody">
        <Show when={chPage() === 'func'}><FunctionsPage channel={c} /></Show>
        <div style={{ display: chPage() === 'func' ? 'none' : 'contents' }}>
          <Show when={plugin()?.cid} keyed>
            {_cid => <PluginBody id={c().id} plugin={plugin()} instrument />}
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

/** The settings view of a plugin effect: the parameter list its Synkopa window
 * shows, with the bypass toggle the window's own header carries. */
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
              <span class="ell" style={{ flex: 1, 'min-width': 0, font: '12px var(--sans)', color: 'var(--dim)' }}>{A.fxName(fx())} · {insName(got().m)}</span>
              <Show when={fx().bypass}><span class="bypasstag">BYPASS</span></Show>
              <PluginChip id={fx().id} />
            </div>
            <div class="tabbody">
              <PluginBody id={fx().id} plugin={fx().plugin} />
            </div>
          </div>
        );
      }}
    </Show>
  );
}
