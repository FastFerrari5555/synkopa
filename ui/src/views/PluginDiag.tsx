// A hosted plugin whose isolated worker isn't answering: clicking it in the Channel Rack or
// Mixer opens this — what the supervisor sees (whether a worker answers, the counters, the last
// spawn error) and Restart to kill the worker and respawn it with the plugin's last state.
import { Show } from 'solid-js';
import { createSignal, onCleanup, onMount } from '../lib/reactive';
import { be } from '../api/backend';
import type { Id, PluginStatus } from '../api/types';
import { t } from '../lib/i18n';
import { pluginOf } from '../state/pluginWindows';
import { setU, U } from '../state/ui';
import { DialogBoundary } from '../ui/PanelBoundary';
import { modal } from '../ui/modal';

export function PluginDiag() {
  return <Show when={U.pluginDiag}>{fx => <PluginDiagBody id={fx()} />}</Show>;
}

function PluginDiagBody(props: { id: Id }) {
  const [st, setSt] = createSignal<PluginStatus | null>(null);
  const [err, setErr] = createSignal('');
  const name = () => pluginOf(props.id)?.ref.name ?? '';
  const close = () => setU('pluginDiag', null);
  const poll = async () => {
    try {
      setSt(await be().pluginStatus(props.id));
    } catch (e) {
      setErr(String(e));
    }
  };
  onMount(() => {
    void poll();
    const timer = setInterval(() => void poll(), 1000);
    onCleanup(() => clearInterval(timer));
  });
  const restart = async () => {
    try {
      await be().pluginRestart(props.id);
      void poll();
    } catch (e) {
      setErr(String(e));
    }
  };
  const alive = () => st()?.alive === true;
  return (
    <DialogBoundary name={t('d.pdiag.title')} close={close}>
    <div class="overlay" onPointerDown={close}>
      <div class="dialog" aria-label={t('d.pdiag.title')} ref={el => modal(el, { close })} onPointerDown={e => e.stopPropagation()}>
        <div class="hd">
          <span>{t('d.pdiag.title')}</span>
          <button onClick={close} aria-label={t('d.pdiag.close')}>×</button>
        </div>
        <p class="note" title={name()}>{t(alive() ? 'd.pdiag.introUp' : 'd.pdiag.introDown', { name: name() })}</p>
        <div class="row"><span>{t('d.pdiag.status')}</span><div style={{ flex: 1 }} /><b class={alive() ? '' : 'warn'}>{alive() ? t('d.pdiag.alive') : t('d.pdiag.waiting')}</b></div>
        <div class="row"><span>{t('d.pdiag.late')}</span><div style={{ flex: 1 }} /><span class="mono">{st()?.late ?? 0}</span></div>
        <div class="row"><span>{t('d.pdiag.dropped')}</span><div style={{ flex: 1 }} /><span class="mono">{st()?.dropped ?? 0}</span></div>
        <div class="row"><span>{t('d.pdiag.died')}</span><div style={{ flex: 1 }} /><span class="mono">{st()?.died ?? 0}</span></div>
        <div class="row"><span>{t('d.pdiag.restarts')}</span><div style={{ flex: 1 }} /><span class="mono">{st()?.restarts ?? 0}</span></div>
        <Show when={st()?.lastError}><p class="note warn mono" role="alert">{st()!.lastError}</p></Show>
        <Show when={err()}><p class="note warn" role="alert">{err()}</p></Show>
        <div class="dlgfoot">
          <button class="smallbtn" onClick={close}>{t('d.pdiag.close')}</button>
          <Show when={!alive()}>
            <button class="smallbtn primary" data-autofocus onClick={() => void restart()}>{t('d.pdiag.restart')}</button>
          </Show>
        </div>
      </div>
    </div>
    </DialogBoundary>
  );
}
