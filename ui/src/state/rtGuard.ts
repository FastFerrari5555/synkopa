// Realtime-guard events from the engine. Two running totals ride each telemetry frame:
// `sheds` — times the engine muted itself because its realtime CPU budget ran out (the
// SIGXCPU fuse or a long run of blown deadlines; the audio drops for about a second and the
// playhead holds its place), and `hogged` — effects the watchdog muted for hogging the audio
// thread, with `hogId` naming the last one. Each rise gets one notice, once.
import { t } from '../lib/i18n';
import type { Fx } from '../api/types';
import { notify } from './notice';
import { findFx, insName, S } from './store';

/** Engine totals at the last frame (-1 = no frame yet: the first only syncs). */
let lastSheds = -1, lastHogged = -1;

const fxLabel = (f: Fx) => f.type === 'plugin' ? (f.plugin?.name ?? 'Plugin') : (S.catalog?.types[f.type]?.name ?? f.type);

/** Feed one telemetry frame's guard totals. */
export function noteRtGuard(sheds: number, hogged: number, hogId: number) {
  if (lastSheds >= 0 && sheds > lastSheds) notify(t('a.guard.shed'), [], 12000);
  lastSheds = sheds;
  if (lastHogged >= 0 && hogged > lastHogged) {
    const ff = findFx(hogId);
    notify(t('a.guard.hog', { name: ff ? fxLabel(ff.f) : '?', ins: ff ? insName(ff.m) : '?' }), [], 12000);
  }
  lastHogged = hogged;
}

/** For tests: forget everything, as at startup. */
export function _resetRtGuardState() { lastSheds = -1; lastHogged = -1; }
