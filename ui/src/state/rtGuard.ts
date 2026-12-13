// Realtime-guard events from the engine. Three running totals ride each telemetry frame:
// `sheds` — times the engine muted itself because its realtime CPU budget ran out (the
// SIGXCPU fuse or a long run of blown deadlines; the audio drops for about a second and the
// playhead holds its place), `hogged` — effects the watchdog muted for hogging the audio
// thread, with `hogId` naming the last one, and `isoDied` — process-isolated plugins whose
// worker process died, with `isoId` naming the last instance. Each rise gets one notice, once.
import { t } from '../lib/i18n';
import { be } from '../api/backend';
import type { Fx } from '../api/types';
import { notify } from './notice';
import { findFx, insName, S } from './store';

/** Engine totals at the last frame (-1 = no frame yet: the first only syncs). */
let lastSheds = -1, lastHogged = -1, lastIsoDied = -1;

const fxLabel = (f: Fx) => f.type === 'plugin' ? (f.plugin?.name ?? 'Plugin') : (S.catalog?.types[f.type]?.name ?? f.type);

/** Feed one telemetry frame's guard totals. */
export function noteRtGuard(sheds: number, hogged: number, hogId: number, isoDied = 0, isoId = 0) {
  const shedRose = lastSheds >= 0 && sheds > lastSheds;
  const hogRose = lastHogged >= 0 && hogged > lastHogged;
  const isoRose = lastIsoDied >= 0 && isoDied > lastIsoDied;
  lastSheds = sheds;
  lastHogged = hogged;
  lastIsoDied = isoDied;
  // a notice replaces the one before it: when both counters rose in one frame, both causes
  // go into a single notice so neither is lost; a crash is reported after them so it wins
  if (hogRose) {
    const ff = findFx(hogId);
    const name = ff ? fxLabel(ff.f) : '?', ins = ff ? insName(ff.m) : '?';
    notify(t(shedRose ? 'a.guard.both' : 'a.guard.hog', { name, ins }), [], 12000);
  } else if (shedRose) {
    notify(t('a.guard.shed'), [], 12000);
  }
  if (isoRose) {
    const ff = isoId ? findFx(isoId) : null;
    // A worker can always be asked to start again — the supervisor respawns
    // it with the plugin's last state, even after it gave up on its own.
    const act = isoId ? [{ label: t('a.guard.restart'), act: () => void be().pluginRestart(isoId) }] : [];
    if (ff) {
      notify(t('a.guard.crash', { name: fxLabel(ff.f), ins: insName(ff.m) }), act, 12000);
    } else {
      notify(t('a.guard.crashAnon'), act, 12000);
    }
  }
}

/** For tests: forget everything, as at startup. */
export function _resetRtGuardState() { lastSheds = -1; lastHogged = -1; lastIsoDied = -1; }
