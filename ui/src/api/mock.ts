import type { Automation, ImportResult, MetronomeSound } from './types';
// In-browser fake engine, used when the page is not running inside Tauri.
// Holds the demo project, applies ops with undo/gestures, plays a fake transport and
// streams binary telemetry frames (encoded exactly like the real ones).
import { filterEnvStep, gateStep } from './mockGateFilter';
import { MOCK_STORE, mockStoreCatalog } from './mockStore';
import { askUrl, DISCORD_URL, DOCS_URL, MAX_ASK_URL, REPO_URL, type AskService } from '../lib/askLink';
import { newClip } from '../lib/clipOps';
import { foldTempo } from '../lib/loopFit';
import { loop16Of } from '../lib/pattern';
import { modeOf, projectKeyFromNotes } from '../lib/projectKey';
import { chordsOfNotes, feeds, finishChords, soundingNotes, uncovered } from '../lib/chordCoach';
import { audibleInserts } from '../lib/routing';
import { mockSampleInfo, mockSimilar, nameTags } from './mockSamples';
import { delayMs, loopGain } from '../lib/delay';
import { loopPos, loopSpan, type BeatRange } from '../lib/patLoop';
import { patTakeNotes, type PlayedNote } from '../lib/patTake';
import type { Backend, EventMap, OsDropEvent, PluginChan, PluginStrip } from './backend';
import type { Json } from '../lib/projectEq';
import { encodeFrame, SCOPE_LEN, SPEC_BANDS, type EncFx } from './telemetry';
import { BUILTIN, demoProject, emptyProject, mockCatalog, sketchProject } from './mockData';
import { FACTORY_FILES, FACTORY_KIT, FACTORY_LISTED_FILES, factoryFile, LIB_SCHEME, libPath } from '../lib/factory';

/** Reverb mix (%) the engine computes for the research plate at a -18 dB send (autovocal::reverb_mix_for_send). */
const MOCK_REVERB_MIX = 37.2;
import { ERR_EXISTS, ERR_INVALID_TARGET, ERR_NO_CHORD_MODEL, ERR_NO_STRUCTURE_MODEL, ERR_NO_EDITOR, ERR_NO_STEM_MODEL, ERR_REVISION_CONFLICT, VARY_CLIP_CHANGED } from './errors';
import { chordName, chordsIn, keyUsesFlats, simpleQuality, voiceChord } from '../lib/chords';
import { findChordLoops, fitBars, nameChordLoops } from '../lib/chordLoops';
import { projectEq } from '../lib/projectEq';
import { LINEAR_CURVE, mapVelocity, sanitizeCurve } from '../lib/velocityCurve';
import { applyAll, stripClipDefaults } from '../lib/applyOps';
import { barOf, loops16Of, stripPatternDefaults } from '../lib/pattern';
import { barAt, barBeatsAt, beatAtBar, compiledSig, type SigPoint } from '../lib/signatures';
import { landTakes, takeEnd } from '../lib/comp';
import { bpmAt, tempoClock } from '../lib/tempoLane';
import { dropEmptyTrack, recTarget } from '../lib/recTarget';
import { newTrack } from '../lib/clipOps';
import { satDriveDb } from '../lib/saturator';
import { notesReach, PUMP_LEN_BEATS, pumpGain } from '../lib/pump';
import { WarpSim } from './mockWarp';
import { onsetsFromPeaks } from '../lib/slicer';
import { songEnd } from '../lib/export';
import { MASTER_TARGETS, THIRDS, toneDb } from '../lib/master';
import { eqCurve } from '../lib/eq';
import { CLICK_RATE, patinaScaled, toCents, wearCutoff, wowDepth } from '../lib/patina';
import { bloomEff, bloomKey, sprayLanes, voicingNotes } from '../lib/bloom';
import { ATTACK as MB_ATTACK, BAND_IN_DB as MB_BAND_IN_DB, bandGain as mbBandGain, MAKEUP_DB as MB_MAKEUP_DB, RELEASE as MB_RELEASE } from '../lib/multiband';
import { clamp, dbg } from '../lib/format';
import { t } from '../lib/i18n';
import { midiToHz, noteAt, scaleMask, simpleTarget, snapNote } from '../lib/pitch';
import { collectMelody, melodyFit, melodyTarget } from '../lib/melody';
import { MELODY_DEFAULTS, melodyNotes, type HeardNote, type MelodyOptions } from '../lib/audioMidi';
import { newFx } from '../lib/presets';
import { comparedPairs, fixFx, keyedFrom } from '../lib/mixAssist';
import type { Collision } from './telemetry';
import { synthVocal, vocalAt, vocalPeaks, type VocalSample } from './mockVocal';
import type {
  AudioToMidiArgs, ClipSample, AudioToMidiResult,
  PreviewWave,
  AudioConfig, AudioStatus, LatencyReport, AnyBuiltinKind, AutoVocalPlan, AutoVocalResult, RenderVoiceResult, VoiceBanksResult, AutoVocalStyle, Catalog, MasterListenResult, Clip, ExportAudioOptions, ExportResult, ExportStemsOptions, ExportStemsResult, ExportVideoOptions, ExportVideoResult, F0ModelStatus, Fx, Id, KeysStatus, LibraryFiles, LibraryList, Melody, MelodyChannel, MidiDevice, MidiStatus, MidiTransportConfig, MidiTransportButton, VelocityCurve, MusicAnalysis, ChordAnalysis, ChordDetail, InsertChords, CoachChord, ChordModelStatus, StructureModelStatus, Structure, Section, ChordQuality, ChordSegment, ChordsToPatternArgs, ChordsToPatternResult, ChordAuditionArgs, ChordAuditionResult, Op, OpenResult, PitchAnalysis, PitchTarget, Project, RefTune, MidiBecomes, MidiExportResult, MidiImportArgs, MidiImportResult, MidiInfo, Channel, Note, Pattern, SaveResult, RecentProject, Source, StateDto, Track, TransportDto, PluginInfo, PluginParam, PluginRef, PluginScan, PluginScanProblem, PluginScanTarget, PluginCrashSuspect, PluginStatus, RelinkCandidate, StoreCatalog, StoreLink,
  ExtractStemsResult, StemId, StemModelStatus, StemsProgress, SampleAnalyzed, SampleInfo, ProjectKey, MidiMap,
  CleanupAnalysis, CleanupApplyResult, CleanupModelStatus, CleanupProgress, CleanupSettings,
  MusicXmlExportResult, MusicXmlImportArgs, MusicXmlImportResult, MusicXmlInfo, NotationEvent, NotationMeasure, NotationScore, StaffViewArgs, StaffViewResult,
} from './types';
import { exportRange, exportSeconds, patternProject, patternSilent, safeFileStem, stemInserts, uniqueFileStems } from '../lib/export';
import { MockUpdates } from './mockUpdates';
import { MOCK_LV2 } from './mockPlugins';
import { MAX_CC_MAPS, MAX_CC_SMOOTH_MS, RESERVED_CCS, STRETCH_MAX, STRETCH_MIN, TOTAL_BEATS, UNSAFE_PLUGIN, VOL_UNITY, isGlobalTarget } from './types';
/** engine `sample_info::FIT_MAX_BEATS`: the longest file a drop stretches to the song. */
const FIT_MAX_BEATS = 64.5;
import { fromNormalized, lv2Param } from '../lib/pluginParam';
import { KEYS_DEFAULT_INSTRUMENT, KEYS_DYNAMICS, SAMPLE_ROOT, samplerDefault, tuneActive } from './types';
import { KEYS_CATALOG } from '../lib/keysCatalog';
import { newSynthChannel } from '../lib/synth';
import { routeNewChannels } from '../lib/mixer';
import { candidate, rank, unambiguous } from '../lib/relink';

const TC = ['#4f8ef7', '#5aa9e6', '#69c3d6', '#47b8a8', '#5fbf8a', '#7c8cf8', '#e0a44a', '#9a8cf0', '#d9678f', '#8b93a1'];
const BAND_F = new Float32Array(SPEC_BANDS).map((_, k) => 20 * Math.pow(1000, k / (SPEC_BANDS - 1)));
const delay = (ms = 0) => new Promise<void>(r => setTimeout(r, ms));
/** The stem model download (crates/stems `MODEL_BYTES`). */
const MOCK_CHORD_MODEL_BYTES = 17_080_550;
const MOCK_STRUCTURE_MODEL_BYTES = 11_051_257;
const MOCK_STEM_MODEL_BYTES = 90_358_774;
const STEM_IDS: StemId[] = ['drums', 'bass', 'other', 'vocals'];
/** stems_actions.rs `STEMS` (names and colours of the new tracks); `scale` shapes the mock's fake waveforms. */
const STEM_META: Record<StemId, { label: string; color: string; scale: number }> = {
  drums: { label: 'Drums', color: '#e8a33d', scale: 0.9 }, bass: { label: 'Bass', color: '#8f6ee8', scale: 0.7 },
  other: { label: 'Other', color: '#47b8a8', scale: 0.55 }, vocals: { label: 'Vocals', color: '#e05a8a', scale: 0.6 },
};
/** A believable waveform for a preview (a hit that decays, its seed's own wobble), like the engine's
 *  `PreviewWave`: [min,max] pairs over the length, at most 1024 of them (100 per second below that). */
function mockWave(secs: number, seed: number): PreviewWave {
  const n = Math.max(1, Math.min(1024, Math.ceil(secs * 100))), peaks: number[] = [];
  for (let i = 0; i < n; i++) {
    const t = i / n, env = Math.min(1, t * 60) * Math.exp(-t * (2 + (seed % 5))), w = 0.65 + 0.35 * Math.abs(Math.sin(i * 0.9 + seed));
    peaks.push(-env * w, env * w);
  }
  return { secs, peaks };
}
const hash = (s: string) => { let h = 2166136261; for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619); return h >>> 0; };

/** notation.rs `key_scale_from_fifths`: the project key and scale a score's key signature reads
 *  as (`mode` beyond the spelled scales keeps its fifths and reads major). */
const TONIC_FIFTHS = [0, -5, 2, -3, 4, -1, -6, 1, -4, 3, -2, 5];
function keyScaleFromFifths(fifths: number, mode: string | undefined): { key: number; scale: number } {
  const major = TONIC_FIFTHS.indexOf(Math.max(-6, Math.min(6, fifths)));
  const down = (n: number) => (major + 24 - n) % 12;
  switch (mode) {
    case 'minor': case 'aeolian': return { key: down(3), scale: 2 };
    case 'harmonic minor': return { key: down(3), scale: 5 };
    case 'dorian': return { key: down(10), scale: 7 };
    case 'phrygian': return { key: down(8), scale: 8 };
    case 'lydian': return { key: down(7), scale: 10 };
    case 'mixolydian': return { key: down(5), scale: 11 };
    default: return { key: major, scale: 1 };
  }
}
/** notation.rs `key_fifths`: the key signature a project key + scale reads as (no key set or
 *  the chromatic scale give none; the signature is the parent major key's). */
function keyFifthsOf(key: number | null | undefined, scale: number): { fifths: number; mode?: string } {
  if (key == null || scale === 0) return { fifths: 0 };
  const rel = (n: number) => TONIC_FIFTHS[(key + n) % 12];
  switch (scale) {
    case 1: case 3: return { fifths: TONIC_FIFTHS[key % 12], mode: scale === 1 ? 'major' : 'major pentatonic' };
    case 2: return { fifths: rel(3), mode: 'minor' };
    case 4: return { fifths: rel(3), mode: 'minor pentatonic' };
    case 5: return { fifths: rel(3), mode: 'harmonic minor' };
    case 6: return { fifths: rel(3), mode: 'blues' };
    case 7: return { fifths: rel(10), mode: 'dorian' };
    case 8: return { fifths: rel(8), mode: 'phrygian' };
    case 9: return { fifths: rel(8), mode: 'phrygian dominant' };
    case 10: return { fifths: rel(7), mode: 'lydian' };
    case 11: return { fifths: rel(5), mode: 'mixolydian' };
    default: return { fifths: 0 };
  }
}
/** score_actions.rs `sig_transitions`: the meter changes of the score's first part. An explicit
 *  opening signature travels too (a 4/4 score adopted into a 7/8 project still opens its
 *  section in 4/4); a score that never states one stays silent, as MIDI's implicit 4/4 does. */
function sigTransitions(measures: readonly { num: number; den: number; timeExplicit?: boolean }[]): SigPoint[] {
  const out: SigPoint[] = [];
  let beat = 0, cur: { num: number; den: number } | null = null;
  for (const m of measures) {
    const changed = cur === null ? (m.timeExplicit === true || m.num !== 4 || m.den !== 4) : m.num !== cur.num || m.den !== cur.den;
    if (changed) out.push({ beat, num: m.num, den: m.den });
    cur = { num: m.num, den: m.den };
    beat += (m.num * 4) / m.den;
  }
  return out;
}

function rng(seed: number) {
  let s = seed || 7;
  return () => ((s = Math.imul(s, 16807) % 2147483647) & 0x7fffffff) / 2147483647;
}

/** Synthetic waveform peaks: a loop of transients with decays, 100 [min,max] pairs per second. */
function synthPeaks(seed: number, dur: number, bpm: number): Float32Array {
  const n = Math.max(1, Math.round(dur * 100)), out = new Float32Array(n * 2), r = rng(seed);
  const style = seed % 3, spb = 60 / bpm;
  for (let i = 0; i < n; i++) {
    const t = i / 100, ph = (t % (spb / (style === 1 ? 2 : 1))) / spb;
    const env = style === 0 ? Math.exp(-ph * 9) * 0.85 + 0.05 : style === 1 ? Math.exp(-ph * 4) * 0.6 + 0.2 : 0.45 + 0.25 * Math.sin(t * 2.1) * Math.sin(t * 0.7);
    const a = clamp(env * (0.75 + 0.25 * r()), 0, 1);
    out[2 * i] = -a * (0.85 + 0.15 * r()); out[2 * i + 1] = a;
  }
  return out;
}

/** Peaks of a one-shot (a standard-library sample): a hit that decays over its length. */
function oneShotPeaks(seed: number, dur: number): Float32Array {
  const n = Math.max(1, Math.round(dur * 100)), out = new Float32Array(n * 2), r = rng(seed);
  for (let i = 0; i < n; i++) {
    const a = clamp(Math.exp(-(i / n) * 5) * (0.8 + 0.2 * r()), 0, 1);
    out[2 * i] = -a * (0.85 + 0.15 * r()); out[2 * i + 1] = a;
  }
  return out;
}

interface MockSource extends Source { seed: number; vocal?: boolean; trimFrom?: { id: Id; offSec: number } }
const isVocalName = (n: string) => /vocal|vox|wokal|śpiew/i.test(n);
const VOCAL_DUR = 14;

/** Per-effect DSP state of the fake processors (so meters move like the engine's). */
interface FxSim { t: number; corr: number; center: number; held: number; last: number; m: number[]; gr: number; dyn: Float32Array; vocBands?: Float32Array }
const newSim = (): FxSim => ({ t: 0, corr: 0, center: 0, held: 0, last: 0, m: [0, 0, 0, 0, 0, 0], gr: 0, dyn: new Float32Array(32) });

/** Spectrum (dBFS per band) of a sung vowel at `midi` with level `lv`, plus sibilant noise `sib`. */
function vocalSpec(s: VocalSample, out: Float32Array) {
  const pw = new Float64Array(SPEC_BANDS);
  const lvDb = s.level > 1e-4 ? 20 * Math.log10(s.level) : -120;
  const idx = (f: number) => Math.round(Math.log(f / 20) / Math.log(1000) * (SPEC_BANDS - 1));
  if (s.midi != null && s.level > 0.01) {
    const f0 = midiToHz(s.midi);
    for (let h = 1; h * f0 < 12000; h++) {
      const f = h * f0, oct = Math.log2(f / 500);
      // formants around 700 Hz and 2.6 kHz on a −9 dB/oct tilt
      const env = -9 * Math.max(0, oct) + 9 * Math.exp(-((Math.log2(f / 700)) ** 2) * 3) + 7 * Math.exp(-((Math.log2(f / 2600)) ** 2) * 4);
      const k = idx(f); if (k < 0 || k >= SPEC_BANDS) continue;
      pw[k] += Math.pow(10, (lvDb - 14 + env) / 10);
    }
  }
  for (let k = 0; k < SPEC_BANDS; k++) {
    const f = BAND_F[k];
    const hiss = s.sib > 0 ? Math.pow(10, (-24 + 6 * s.sib - 18 * Math.max(0, Math.log2(4500 / f)) ** 2 * (f < 4500 ? 1 : 0) - 3 * Math.max(0, Math.log2(f / 9000))) / 10) : 0;
    const floor = Math.pow(10, (-92 - 3 * Math.log2(f / 1000)) / 10);
    out[k] = 10 * Math.log10(pw[k] + hiss + floor) + (Math.random() - 0.5) * 2.5;
  }
}

/** A VST3 plugin the mock reports as installed (class id derived from its name, like a real scan's stable id). */
const mockVst3 = (name: string, vendor: string, category: string): PluginInfo => ({ format: 'vst3', name, vendor, category, path: 'C:\\Program Files\\Common Files\\VST3\\' + name + '.vst3', cid: hash(name).toString(16).padStart(32, '0') });
/** A CLAP plugin the mock reports as installed. */
const mockClap = (name: string, vendor: string, category: string, cid: string): PluginInfo => ({ format: 'clap', name, vendor, category, path: '/usr/lib/clap/' + name + '.clap', cid });
/** The VST3 instruments the mock's scan finds: name, vendor, category. */
const MOCK_INSTRUMENTS: [string, string, string][] = [['Serum', 'Xfer Records', 'Instrument|Synth'], ['Analog Lab V', 'Arturia', 'Instrument|Synth'], ['Kontakt 7', 'Native Instruments', 'Instrument|Sampler'], ['Vital', 'Vital Audio', 'Instrument|Synth']];
/** The CLAP instruments the mock's scan finds. */
const MOCK_CLAP_INSTRUMENTS: PluginInfo[] = [mockClap('Surge XT', 'Surge Synth Team', 'Instrument | Synthesizer', 'org.surge-synth-team.surge-xt')];

/** The tail a mock export keeps: none when wrapped; an automatic one ends at once (the mock
 *  renders no effects or releases, so nothing rings on after the end, as in the engine's dry song). */
function mockTail(opts: ExportAudioOptions): number {
  if (opts.format !== 'mp3' && 'wrapTail' in opts && opts.wrapTail) return 0;
  return opts.autoTail ? 0 : opts.tail;
}


/** A sung phrase's display peaks (100 pairs/s): a decaying vowel tone per note, silence for rests and the head lead. */
function voicePeaks(phrase: { midi: number; lyric: string; durS: number }[], headS: number): Float32Array {
  const totalS = headS + phrase.reduce((s, n) => s + n.durS, 0) + 0.1;
  const out = new Float32Array(Math.ceil(totalS * 100) * 2);
  let t0 = headS;
  for (const n of phrase) {
    if (n.lyric !== '-') {
      const f = 440 * Math.pow(2, (n.midi - 69) / 12);
      const i0 = Math.floor(t0 * 100), i1 = Math.ceil((t0 + n.durS) * 100);
      for (let i = i0; i < i1 && i * 2 + 1 < out.length; i++) {
        const t = i / 100 - t0;
        const env = Math.min(1, t * 40) * Math.exp(-t * 1.5);
        const v = Math.abs(Math.sin(2 * Math.PI * f * t)) * 0.25 * env;
        out[2 * i] = -v - 0.01;
        out[2 * i + 1] = v + 0.01;
      }
    }
    t0 += n.durS;
  }
  return out;
}

export class MockBackend implements Backend {
  readonly isMock = true;
  /** No window chrome in a browser; `?chrome` previews the custom title bar with inert buttons. */
  readonly win = typeof location !== 'undefined' && new URLSearchParams(location.search).has('chrome')
    ? { minimize: async () => {}, toggleMaximize: async () => {}, close: async () => {}, isMaximized: async () => false, startDragging: async () => {}, isFullscreen: async () => !!document.fullscreenElement, setFullscreen: async (on: boolean) => { if (on) await document.documentElement.requestFullscreen?.(); else if (document.fullscreenElement) await document.exitFullscreen(); }, onResized: async () => () => {}, onCloseRequested: async () => () => {}, setZoom: async () => false }
    : null;
  private cat: Catalog = mockCatalog();
  // perf harness hook: perf/ui_bench.mjs injects a generated long project here (see perf/README)
  private p: Project = this.adoptFixture();
  private revision = 1;
  private savedRev = 1;
  private path: string | null = null;
  /** Undo steps: the project before the edit and what the edit was called (engine.rs `UndoStep`). */
  private undoStack: { p: Project; label?: string }[] = [];
  private redoStack: { p: Project; label?: string }[] = [];
  private gestureLabel: string | undefined = undefined;
  private gesture: Project | null = null;
  /** A gesture's transient batches changed the project without a state event (engine.rs gesture_unreported). */
  private gestureUnreported = false;
  private tr: TransportDto = { playing: false, rec: false, monitor: false, metro: false, countIn: true, startBeat: 0, recAudio: true, recNotes: true, recQuantize: 0, recAutomation: true, recAutoLatch: false };
  /** Automations a manual tweak overrode while playing (engine.rs `auto_overrides`). */
  private overriddenAutos = new Set<Id>();
  private listeners = new Map<string, Set<(p: unknown) => void>>();
  private teleCb: ((b: ArrayBuffer) => void) | null = null;
  private watched: Id[] = [];
  private seq = 0;
  private playT0 = 0; private playFrom = 0;
  private rec: null | { track: number; clipStart: number; t0: number; peaks: number[]; sent: number; lap: [number, number] | null; pass: number } = null;
  private audition: Record<string, Id> = {};
  private preview: null | { t0: number; dur: number; off: number; rate?: number; chordLoopSecs?: number } = null;
  private previewGeneration = 0;
  private pendingChordToken?: number;
  private stoppedChordTokens = new Set<number>();
  private chordAuditionId = 0;
  /** Pattern loop preview (engine `pattern_play`) and recent auditions (insert id → time) for the meters. */
  /** The pattern loop: since `t0` (ms) it plays on from `from` beats, within `range`, after
   *  `count` beats of count-in; `grow` = a recording extends it (no wrap), like the engine. */
  private patPlay: null | { id: Id; t0: number; from: number; range: BeatRange | null; count: number; grow: boolean } = null;
  /** A pattern recording (engine takes.rs `begin_pat_take`): keys typed while the loop plays
   *  land in the pattern when it ends. Beats counted on from the loop's first pass. */
  private patRec: null | { id: Id; grow: boolean; la: number; span: number; serial: number; done: PlayedNote[]; open: PlayedNote[]; sent: number } = null;
  private patRecSerial = 0;
  private flash = new Map<Id, number>();
  private srcMeta = new Map<Id, MockSource>();
  private takeN = 0;
  private kits = [
    { id: FACTORY_KIT, name: 'Standard library', description: 'Drums, percussion and tonal one-shots that ship with Synkopa', bytes: FACTORY_FILES.reduce((n, f) => n + f.bytes, 0), count: FACTORY_LISTED_FILES.length, installed: true },
    { id: 'wave-drums', name: 'Synkopa Drums', description: 'Stopy, werble, hi-haty i pętle perkusyjne', bytes: 86e6, count: 240, installed: false },
    { id: 'wave-keys', name: 'Synkopa Instruments & Pads', description: 'Akordy, pady i tekstury', bytes: 142e6, count: 96, installed: true },
    { id: 'wave-fx', name: 'Synkopa FX', description: 'Uplightery, impakty, szumy', bytes: 38e6, count: 64, installed: false },
    // the kits of the downloadable Synkopa Instruments instruments (the grand piano ships with the app)
    ...[...new Map(KEYS_CATALOG.filter(i => !i.bundled).map(i => [i.kit, i])).values()]
      .map(i => ({ id: i.kit, name: i.name, description: i.description, bytes: i.bytes, count: 1, installed: false })),
  ];
  private folders = ['C:\\Users\\michal\\Music\\Samples'];
  /** Library files listed so far, by path: their group (the mock's analysis hears a file's timbre as its group's). */
  private libGroups = new Map<string, string>();
  /** The mock's analysis cache, and the files it has yet to "analyse" (`libraryAnalyze`). */
  private sampleCache = new Map<string, SampleInfo>();
  private sampleQueue: string[] = [];
  private sampleTimer: ReturnType<typeof setTimeout> | null = null;
  /** Live plugin instances' parameters (VST3: normalized only; LV2: by port, with their real values). */
  private plugParams = new Map<Id, PluginParam[]>();
  /** Plugins whose isolated worker the mock calls dead (test hook `killPlugin`). */
  private dead = new Set<Id>();
  /** Test hook: the plugin's isolated worker stops answering until `pluginRestart`. */
  killPlugin(fxId: Id) { this.dead.add(fxId); }
  private lv2Real = new Map<Id, Map<number, number>>();
  private audio: AudioStatus = {
    host: 'wasapi', output: 'Głośniki (Realtek High Definition Audio)', input: 'Mikrofon (USB Audio)', sampleRate: null, bufferSize: null, inputChannel: null,
    running: true, actualRate: 48000, actualBuffer: 480, latencyMs: 20, inputChannels: 2, error: null, note: t('d.mock.noaudio'), asioCompiled: true,
    unavailableOutput: null,
    recOffsetMs: 0, inputUnderruns: 0, inputOverruns: 0, inputDriftPpm: 0, restarts: 0, inputError: null,
  };
  /** Output underruns since the engine started (telemetry `underruns`): the browser renders
   *  nothing, so none happen unless a test injects them with {@link mockUnderrun}. */
  private underrunTotal = 0;
  /** Mix assistant: on/off, and seconds played since it last forgot (the mock "hears" a kick
   *  and a bass that share the sub range once they have played together for a few seconds). */
  private assist = true;
  private assistHeard = 0;
  private focusritePresent = true;
  private wasapiOutputPresent = true;

  private midiPorts: MidiDevice[] = [{ id: 'mock-keys', name: 'Mock Keystation 61' }, { id: 'mock-pads', name: 'Mock Pad Controller' }];
  private midiOutPorts: MidiDevice[] = [{ id: 'mock-out-a', name: 'Mock Out A' }, { id: 'mock-out-b', name: 'Mock Out B' }];
  private midiOutClock: string[] = [];
  private midi: MidiStatus = { connected: null, selected: null, error: null, lastNote: null, noteCount: 0, target: null, fixedVelocity: null, velocityCurve: { ...LINEAR_CURVE } };

  private clock: ReturnType<typeof setInterval>;
  constructor() {
    this.clock = setInterval(() => this.tick(), 1000 / 60);
    (window as unknown as { __waveMock: MockBackend }).__waveMock = this;
  }

  /** Stops the frame clock (tests call this so intervals do not outlive a case). */
  dispose() { clearInterval(this.clock); }

  /** The engine never writes a field at its serde default, so its state JSON never carries
   * one; an injected fixture may. Normalize once at the door — the engine compares structs,
   * where "missing" and "default value" are not two states, and the no-op check below must
   * see what the engine sees. */
  private adoptFixture(): Project {
    const f = typeof window !== 'undefined' && (window as unknown as { __waveFixture?: Project }).__waveFixture;
    if (!f) return sketchProject(this.cat);
    const p = structuredClone(f);
    for (const c of p.clips) stripClipDefaults(c);
    for (const pt of p.patterns) stripPatternDefaults(pt);
    for (const a of p.automations ?? []) {
      for (const q of a.points) {
        if (!q.tension) delete (q as { tension?: number }).tension;
        if (q.shape === 'curve') delete (q as { shape?: unknown }).shape;
      }
    }
    // old projects may lack `key`; the engine writes it as null (no skip on the field)
    if (p.key === undefined) p.key = null;
    return p;
  }

  // ---------- state ----------
  private dto(): StateDto {
    this.pruneCcAnchors();
    return structuredClone({ project: this.p, revision: this.revision, canUndo: this.undoStack.length > 0, canRedo: this.redoStack.length > 0,
      undoLabel: this.undoStack.at(-1)?.label ?? null, redoLabel: this.redoStack.at(-1)?.label ?? null,
      transport: this.tr, path: this.path, dirty: this.revision !== this.savedRev, replacedAt: this.replacedAt, audition: this.liveAudition(), missing: this.missing(), fxErrors: this.fxErrors(),
      overriddenAutos: [...this.overriddenAutos].sort((a, b) => a - b) });
  }
  /**
   * Like the engine's `fx_errors`: LV2 slots whose plugin is not "installed" here, or cannot run, and plugin
   * channels whose instrument is not one of the mock's installed ones or a Plugin Store install (by channel id).
   */
  private fxErrors(): Record<string, string> {
    const out: Record<string, string> = {};
    const installed = new Set([
      ...MOCK_INSTRUMENTS.map(([name, vendor, category]) => mockVst3(name, vendor, category).cid),
      ...MOCK_CLAP_INSTRUMENTS.map(p => p.cid),
    ]);
    // what the Plugin Store installed loads too, as it does in the engine
    for (const p of this.storePlugins('instrument')) installed.add(p.cid);
    for (const c of this.p.channels ?? []) {
      if (c.kind === 'plugin' && !installed.has(c.plugin.cid)) {
        const fmt = c.plugin.format === 'clap' ? 'CLAP' : 'VST3';
        out[c.id] = `${c.plugin.name}: ${fmt} plugin module not found: ${c.plugin.path}`;
      }
    }
    for (const f of this.p.inserts.flatMap(m => m.fx)) {
      if (f.type !== 'plugin' || f.plugin?.format !== 'lv2') continue;
      const p = MOCK_LV2[f.plugin.cid];
      if (!p) out[f.id] = `${f.plugin.name} (LV2): the LV2 plugin ${f.plugin.cid} is not installed`;
      else if (p.unsupported) out[f.id] = `${f.plugin.name} (LV2): ${p.name} cannot be used: ${p.unsupported}`;
      else if (p.crashes && !this.trusted.has(f.plugin.cid)) out[f.id] = `${f.plugin.name}: ${UNSAFE_PLUGIN}it crashed in Synkopa's safety check (the test process was killed by signal 11), so it was not loaded: loaded here it would close WAVE. Update the plugin, or load it anyway at your own risk.`;
    }
    // the engine refuses a held plugin before anything else is tried, so its reason wins
    const heldMsg = (name: string) => `${name}: ${UNSAFE_PLUGIN}not loaded: Synkopa closed while it was opening this project, so it was opened without plugins. Load anyway to try this one.`;
    for (const c of this.p.channels ?? []) if (c.kind === 'plugin' && this.held.has(this.heldKey(c.id, c.plugin, true))) out[c.id] = heldMsg(c.plugin.name);
    for (const f of this.p.inserts.flatMap(m => m.fx)) if (f.type === 'plugin' && f.plugin && this.held.has(this.heldKey(f.id, f.plugin, false))) out[f.id] = heldMsg(f.plugin.name);
    return out;
  }
  private emit<K extends keyof EventMap>(ev: K, payload: EventMap[K]) {
    const ls = this.listeners.get(ev); if (!ls) return;
    setTimeout(() => ls.forEach(cb => cb(payload)), 0);
  }
  private changed() { this.revision++; this.emit('state', this.dto()); }
  /** engine.rs `import_base`: a file loaded for the next edit (and the revision it left) is undone with that edit. */
  private importBase: { rev: number; p: Project } | null = null;
  private pushUndo(prev: Project, label?: string) {
    const base = this.importBase; this.importBase = null;
    if (base && base.rev === this.revision) prev = base.p;
    // engine.rs UNDO_LIMIT
    this.undoStack.push({ p: prev, label }); if (this.undoStack.length > 200) this.undoStack.shift(); this.redoStack = []; }

  async getState() { return this.dto(); }
  async applyOps(ops: Op[], opts?: { label?: string; transient?: boolean; ifRevision?: number }) {
    await delay();
    // like the engine: a plugin automation target must name a parameter the hosted
    // plugin lists, else it would be a dead envelope
    for (const op of ops) {
      if (op.op === 'putAutomation' && op.automation.target.kind === 'plugin') {
        const { fxId, paramId } = op.automation.target;
        const fx = this.p.inserts.flatMap(m => m.fx).find(f => f.id === fxId);
        if (fx?.type !== 'plugin' || !(await this.pluginParams(fxId).catch(() => [])).some(q => q.id === paramId))
          throw new Error(`${ERR_INVALID_TARGET} effect ${fxId} has no plugin parameter ${paramId} to automate`);
      }
      if (op.op === 'putAutomation' && op.automation.target.kind === 'pluginInst') {
        const { chanId, paramId } = op.automation.target;
        const ch = this.p.channels?.find(c => c.id === chanId);
        if (ch?.kind !== 'plugin' || !(await this.pluginParams(chanId).catch(() => [])).some(q => q.id === paramId))
          throw new Error(`${ERR_INVALID_TARGET} channel ${chanId} has no plugin parameter ${paramId} to automate`);
      }
    }
    const prev = this.p;
    if (opts?.ifRevision != null && opts.ifRevision !== this.revision) throw new Error(`${ERR_REVISION_CONFLICT} project changed`);
    const next = applyAll(prev, ops); // throws (rejects) on an invalid batch
    if (projectEq(prev as unknown as Json, next as unknown as Json)) {
      // like the engine (engine.rs apply): an unchanged batch is not an edit — no undo
      // step, no revision, no state event
      return { revision: this.revision };
    }
    this.p = next;
    // like the engine (engine.rs only_track_heights): lane heights are view state — no undo step, and
    // the history takes the new heights so undoing an older edit keeps the lanes as they are now
    const heightsOnly = ops.every(op => op.op === 'putTrack') && prev.tracks.length === next.tracks.length
      && prev.tracks.every((t, i) => projectEq({ ...t, h: next.tracks[i].h } as unknown as Json, next.tracks[i] as unknown as Json));
    if (heightsOnly) {
      // only the lanes that changed, and only into the same track (ids stay with their slots when lanes
      // swap): like the engine (carry_height) the history is walked from now, nearest state first, and the
      // carry stops where the lane at that id became another track (a rename keeps it the same track)
      const changed = next.tracks.filter((t, i) => prev.tracks[i].h !== t.h);
      const sameLane = (a: Track, b: Track) => a.name === b.name
        || projectEq({ ...a, name: b.name, h: b.h } as unknown as Json, b as unknown as Json);
      const carry = (states: { p: Project; label?: string }[]) => {
        for (const now of changed) {
          let last: Track = now;
          for (let i = 0; i < states.length; i++) {
            const t = states[i].p.tracks.find(x => x.id === now.id);
            if (!t || !sameLane(last, t)) break;
            last = t;
            states[i] = { ...states[i], p: { ...states[i].p, tracks: states[i].p.tracks.map(x => x.id === now.id ? { ...x, h: now.h } : x) } };
          }
        }
        return states;
      };
      // nearest first: the undo stack's newest is last, the redo stack's next state is last
      this.undoStack = carry([...this.undoStack].reverse()).reverse();
      this.redoStack = carry([...this.redoStack].reverse()).reverse();
      if (this.gesture) this.gesture = carry([{ p: this.gesture }])[0].p;
      if (opts?.transient && this.gesture) { this.revision++; this.gestureUnreported = true; } else this.changed();
      return { revision: this.revision };
    }
    // like the engine: no state event per transient batch of a gesture (endGesture reports it)
    if (opts?.transient && this.gesture) { this.revision++; this.gestureUnreported = true; }
    else { this.pushUndo(prev, opts?.label); this.changed(); }
    return { revision: this.revision };
  }
  async beginGesture(label?: string) { this.gesture = structuredClone(this.p); this.gestureLabel = label; }
  async endGesture() {
    const g = this.gesture; this.gesture = null;
    const unreported = this.gestureUnreported; this.gestureUnreported = false;
    if (g && JSON.stringify(g) !== JSON.stringify(this.p)) {
      this.pushUndo(g, this.gestureLabel);
      this.gestureLabel = undefined;
      // pitch edits are rendered offline at the end of a gesture: the state event comes after the render
      const tuned = this.p.clips.some(c => { const o = g.clips.find(x => x.id === c.id); return JSON.stringify(o?.tune ?? null) !== JSON.stringify(c.tune ?? null); });
      if (tuned) { this.revision++; this.renderReady = performance.now() + 380; setTimeout(() => this.emit('state', this.dto()), 380); } else this.changed();
    } else if (g && unreported) {
      // like the engine (end_gesture, gesture_unreported): nothing to undo — dragged and back, or lane
      // heights only — but listeners have not seen the revisions of the gesture's batches
      this.emit('state', this.dto());
    }
  }
  async undo() {
    const step = this.undoStack.pop();
    if (step) { this.redoStack.push({ p: this.p, label: step.label }); this.p = step.p; this.changed(); }
    return this.dto();
  }
  async redo() {
    const step = this.redoStack.pop();
    if (step) { this.undoStack.push({ p: this.p, label: step.label }); this.p = step.p; this.changed(); }
    return this.dto();
  }

  // ---------- transport ----------
  private spb() { return 60 / this.p.bpm; }
  private songEnd() { return songEnd(this.p); }
  /** Playhead without loop wrapping (beats since start, negative during count-in). */
  private rawBeat(): number { return this.playFrom + (performance.now() - this.playT0) / 1000 / this.spb(); }
  private beatNow(): number {
    if (!this.tr.playing) return this.tr.startBeat;
    let b = this.rawBeat();
    if (this.rec) {
      // loop recording cycles over the loop, like the engine (one take per pass)
      const lap = this.rec.lap;
      if (lap && b >= lap[1]) b = lap[0] + ((b - lap[1]) % (lap[1] - lap[0]));
      return b;
    }
    const lp = this.p.loop, a = lp ? lp.a : 0, e = lp ? lp.b : this.songEnd();
    if (b >= e && e > a) { b = a + ((b - a) % (e - a)); }
    return b;
  }
  async transportPlay(fromBeat: number) {
    this.interruptChordAudition();
    if (this.tr.playing) this.finishRec();
    this.finishPatRec(); // notes recorded over the pattern loop join it before the song starts
    this.patPlay = null; // the song and the pattern preview are exclusive (like the engine)
    // one bar of count-in — the signature at the record start, like the engine
    const pre = this.tr.rec && this.tr.countIn ? barBeatsAt(compiledSig(this.p.sigPoints), fromBeat) : 0;
    const lp = this.p.loop;
    if (this.tr.rec && lp && lp.b > lp.a && (fromBeat < lp.a || fromBeat >= lp.b)) fromBeat = lp.a;
    this.tr = { ...this.tr, playing: true, startBeat: fromBeat };
    this.playFrom = fromBeat - pre; this.playT0 = performance.now();
    if (this.tr.rec) this.startRec(fromBeat);
    this.changedTransport();
  }
  async transportStop() {
    this.interruptChordAudition();
    this.finishRec();
    this.tr = { ...this.tr, playing: false };
    this.overriddenAutos.clear(); // like the engine: a stopped transport re-arms every automation
    this.changedTransport();
  }
  /** Like the engine's Silence: the preview stops (the mock renders no tails to cut). */
  async transportSilence() { this.replacePreview(null); }
  async transportSet(patch: Partial<TransportDto>) {
    const wasRec = this.tr.rec;
    // like the engine: one capturer stays on (audio, notes or automation)
    const ra = patch.recAudio ?? this.tr.recAudio, rn = patch.recNotes ?? this.tr.recNotes;
    const au = patch.recAutomation ?? this.tr.recAutomation;
    if (!ra && !rn && !au) patch = { ...patch, recAudio: this.tr.recAudio, recNotes: this.tr.recNotes, recAutomation: this.tr.recAutomation };
    this.tr = { ...this.tr, ...patch };
    if (wasRec && !this.tr.rec) { this.finishRec(); this.finishPatRec(); }
    if (!wasRec && this.tr.rec && this.tr.playing) this.startRec(this.beatNow());
    // Record on while a pattern loops: the keys record into it from here (no count-in)
    if (!wasRec && this.tr.rec && !this.tr.playing && this.patPlay && !this.patRec) {
      const pp = this.patPlay, pt = this.p.patterns.find(x => x.id === pp.id);
      if (pt) {
        this.patPlay = { ...pp, ...this.patNow(pt.len) };
        if (this.beginPatRec()) this.patPlay.grow = this.patRec!.grow;
      }
    }
    this.changedTransport();
    return { ...this.tr };
  }
  /** Like the engine: an overridden automation stops driving; re-enabling rebuilds the mock's one project (already the truth). */
  async automationOverride(id: Id, on: boolean) {
    if (on) this.overriddenAutos.add(id); else this.overriddenAutos.delete(id);
    this.changedTransport();
    return { ...this.tr };
  }
  private changedTransport() { this.emit('state', this.dto()); }
  private startRec(clipStart: number) {
    // the mock has no MIDI keyboard: with Audio unticked nothing is recorded
    if (!this.tr.recAudio) return;
    // like the native engine: with no running audio device there is no take either, so a
    // reset stays allowed (a take needs the input the device would deliver)
    if (!this.audio.running) return;
    // like the engine: the armed track, else the first one with room, else a new track
    const lp = this.p.loop;
    const lap: [number, number] | null = lp && lp.b > lp.a && clipStart >= lp.a && clipStart < lp.b ? [lp.a, lp.b] : null;
    let t = recTarget(this.p, clipStart, lap ? lap[1] : Infinity);
    if (t === 'new') {
      t = this.p.tracks.length;
      const id = this.p.nextId++;
      this.p.tracks.push(newTrack(id, t));
      this.recAdded = id;
      this.changed();
    }
    this.rec = { track: t, clipStart: Math.max(0, clipStart), t0: 0, peaks: [], sent: 0, lap, pass: 0 };
  }
  /** The track a recording added for want of room (the engine's `rec_added`). */
  private recAdded: Id | null = null;
  /** After a take: a track added for it that stayed empty goes, also from the undo snapshots. */
  private settleRecTrack() {
    const id = this.recAdded; this.recAdded = null;
    if (id == null) return;
    for (const snap of this.undoStack) dropEmptyTrack(snap.p, id);
    if (dropEmptyTrack(this.p, id)) this.changed();
  }
  /** Peak-pair index where each pass after the first begins (100 pairs per second). */
  private passMarks(r: NonNullable<MockBackend['rec']>, total: number, tempo = tempoClock(this.p.tempoPoints, this.p.bpm)): number[] {
    if (!r.lap) return [];
    const end = tempo.secondsAt(r.lap[1]);
    const first = (end - tempo.secondsAt(r.clipStart)) * 100, lapLen = (end - tempo.secondsAt(r.lap[0])) * 100;
    const out: number[] = [];
    if (lapLen <= 0) return out;
    for (let m = first; m < total; m += lapLen) out.push(Math.round(m));
    return out;
  }
  private finishRec() {
    const r = this.rec; this.rec = null;
    if (!r) return;
    const total = r.peaks.length / 2;
    const tempo = tempoClock(this.p.tempoPoints, this.p.bpm);
    const bounds = [0, ...this.passMarks(r, total, tempo), total];
    // like the engine: a loop pass's file keeps a second of the performance on each side
    const handle = r.lap ? 100 : 0;
    const passes: [Float32Array, number, number, number][] = [];
    for (let k = 0; k < bounds.length - 1; k++) {
      const n = bounds[k + 1] - bounds[k];
      const cutShort = k > 0 && k === bounds.length - 2;
      if (n < (cutShort ? 100 * tempo.secondsPerBeat(r.clipStart) : 10)) continue;
      const a = Math.max(0, bounds[k] - handle), b = Math.min(total, bounds[k + 1] + handle);
      passes.push([Float32Array.from(r.peaks.slice(a * 2, b * 2)), k === 0 ? r.clipStart : r.lap![0], n, bounds[k] - a]);
    }
    if (!passes.length) return this.settleRecTrack();
    const prev = structuredClone(this.p);
    const landed: [Id, number, number, number][] = [];
    for (const [pk, start, n, lead] of passes) {
      const id = this.p.nextId++, dur = pk.length / 2 / 100;
      const src: MockSource = { id, name: 'Take ' + (++this.takeN), color: '#d9678f', path: 'recordings/take' + this.takeN + '.wav', dur, sr: 48000, ch: 1, peakDb: -6, seed: id };
      this.srcMeta.set(id, src);
      this.recPeaks.set(id, pk);
      this.p.sources.push(strip(src));
      const end = tempo.beatAt(tempo.secondsAt(start) + n / 100);
      landed.push([id, start, end - start, lead / 100 / tempo.secondsPerBeat(start)]);
    }
    landTakes(this.p, r.track, landed, () => this.p.nextId++);
    this.pushUndo(prev); this.changed();
    this.settleRecTrack();
  }
  private recPeaks = new Map<Id, Float32Array>();

  // ---------- telemetry ----------
  async subscribeTelemetry(cb: (b: ArrayBuffer) => void) { this.teleCb = cb; }
  async watchFx(ids: Id[]) { this.watched = ids.slice(0, 8); }

  private tick() {
    if (!this.teleCb) return;
    const seq = ++this.seq, beat = this.beatNow(), playing = this.tr.playing, t = performance.now() / 1000;
    const spb = this.spb(), frac = ((beat % 1) + 1) % 1;
    // meters: inserts whose tracks have a live clip under the playhead
    const live = new Map<Id, number>();
    if (playing && beat >= 0) for (const c of this.p.clips) {
      if (c.muted || beat < c.start || beat >= c.start + c.len) continue;
      const tr = this.p.tracks[c.track]; if (!tr || tr.muted) continue;
      const lvl = (c.kind === 'pat' ? 0.25 + 0.55 * Math.exp(-frac * 5) : 0.45 + 0.2 * Math.sin(t * 7)) * 2 * tr.vol ** 3 * dbg(c.gain);
      live.set(tr.insert, Math.max(live.get(tr.insert) ?? 0, lvl));
    }
    // pattern loop preview and auditions (engine: rt.rs schedule_pattern / Cmd::Audition)
    let patBeat = -1, direct = 0; // `direct`: what plays straight into the master
    if (this.patPlay) {
      const pt = this.p.patterns.find(x => x.id === this.patPlay!.id);
      if (!pt) this.patPlay = null;
      else {
        patBeat = this.patPos(pt.len, spb);
        // each channel into its own insert, else the master: never the playlist track's insert
        const pf = ((patBeat % 1) + 1) % 1, lvl = 0.25 + 0.55 * Math.exp(-pf * 5);
        for (const id of new Set(pt.notes.map(n => this.p.channels?.find(c => c.id === n.ch)?.insert ?? 0))) {
          if (id === 0) direct = Math.max(direct, lvl); else live.set(id, Math.max(live.get(id) ?? 0, lvl));
        }
      }
    }
    for (const [id, at] of this.flash) {
      const age = (performance.now() - at) / 1000;
      if (age > 0.6) { this.flash.delete(id); continue; }
      live.set(id, Math.max(live.get(id) ?? 0, 0.7 * Math.exp(-age * 9)));
    }
    let master = direct;
    const lvOf = new Map<Id, number>();
    for (const m of this.p.inserts) if (m.id !== 0) {
      const lv = (live.get(m.id) ?? 0) * (m.muted ? 0 : 2 * m.vol ** 3) * (0.9 + 0.1 * Math.random());
      lvOf.set(m.id, lv); master += lv * 0.6;
    }
    const ins = this.p.inserts.map(m => {
      const lv = m.id === 0 ? Math.min(1.2, master * (m.muted ? 0 : 2 * m.vol ** 3)) : lvOf.get(m.id) ?? 0;
      return { id: m.id, l: lv * Math.min(1, 1 - m.pan), r: lv * Math.min(1, 1 + m.pan) };
    });
    const insLvl = new Map(ins.map(e => [e.id, Math.max(e.l, e.r)]));
    const fx: EncFx[] = [];
    if (seq % 2 === 0) for (const id of this.watched) {
      const found = this.findFx(id); if (!found) continue;
      fx.push(this.fakeAnalysis(found.fx, found.ins, playing ? (insLvl.get(found.ins) ?? 0) + (found.fx.type === 'vocoder' ? 0 : 0.05) : 0, t, beat, playing, patBeat, insLvl.get(found.fx.key ?? -1) ?? 0));
    }
    let rec = null;
    if (this.rec && playing && this.rawBeat() >= this.rec.clipStart) {
      const r = this.rec;
      if (!r.t0) r.t0 = performance.now();
      const want = Math.floor((performance.now() - r.t0) / 10);
      while (r.peaks.length / 2 < want) { const a = 0.15 + 0.6 * Math.abs(Math.sin(r.peaks.length / 37)) * Math.random(); r.peaks.push(-a, a); }
      // the live clip restarts every loop pass, like the engine's telemetry
      const marks = this.passMarks(r, r.peaks.length / 2), pass = marks.length, p0 = pass ? marks[pass - 1] : 0;
      if (pass !== r.pass) { r.pass = pass; r.sent = p0; }
      const off = r.sent - p0; r.sent = r.peaks.length / 2;
      rec = { track: r.track, clipStart: pass ? r.lap![0] : r.clipStart, seconds: (r.peaks.length / 2 - p0) / 100, peakOffset: off, peaks: r.peaks.slice((off + p0) * 2) };
    }
    let previewPos = -1;
    if (this.preview) {
      const el = (performance.now() - this.preview.t0) / 1000;
      previewPos = this.preview.chordLoopSecs ? el % this.preview.chordLoopSecs : this.preview.off + el * (this.preview.rate ?? 1);
      if (el >= this.preview.dur) { this.preview = null; this.chordAudition = null; previewPos = -1; }
    }
    const inLevel = this.tr.rec ? 0.2 + 0.5 * Math.abs(Math.sin(t * 3)) * Math.random() : 0;
    void spb;
    if (playing && this.assist) this.assistHeard += 1 / 60;
    this.teleCb(encodeFrame({ seq, beat, playing, recording: !!this.rec && this.rawBeat() >= (this.rec?.clipStart ?? 0), previewing: !!this.preview,
      inLevel, previewPos, cpu: playing ? 0.12 + 0.03 * Math.random() : 0.02, ins, fx, rec, patBeat, underruns: this.underrunTotal,
      collisions: this.fakeCollisions(), patCount: this.patPlay ? this.patCount() : 0, patRec: this.patRecFrame(),
      chordAuditionId: this.chordAuditionId, chordAuditionPos: this.chordAudition ? previewPos : -1 }));
  }
  /** The pattern recording's notes for this frame (engine `pat_rec_frame`): finished ones once, held ones growing. */
  private patRecFrame() {
    const r = this.patRec; if (!r || !this.patPlay) return null;
    const pt = this.p.patterns.find(x => x.id === r.id); if (!pt) return null;
    const now = this.patRecBeat(), loops = loops16Of(pt), offset = r.sent;
    const f = (ns: Note[]) => ns.map(n => ({ ch: n.ch, key: n.p ?? 60, vel: n.v ?? 1, step: n.step, len: n.len }));
    const done = f(patTakeNotes(r.done.slice(offset), r, this.tr.recQuantize, loops));
    const held = f(patTakeNotes(r.open.map(n => ({ ...n, end: Math.max(n.start, now) })), r, this.tr.recQuantize, loops));
    r.sent = r.done.length;
    return { pattern: r.id, serial: r.serial, offset, done, held };
  }

  /** A kick and a bass/808 insert that do not feed each other, after 3 s of playing: the bass
   *  covers the kick in the sub range (the engine measures; the mock pretends). */
  private fakeCollisions(): Collision[] {
    if (!this.assist || this.assistHeard < 3) return [];
    const name = (id: Id) => this.p.inserts.find(m => m.id === id)?.name ?? '';
    const out: Collision[] = [];
    for (const [a, b] of comparedPairs(this.p)) {
      const kick = (id: Id) => /kick|stopa/i.test(name(id)), bass = (id: Id) => /808|bass|sub|bas\b/i.test(name(id));
      let pair = kick(a) && bass(b) ? [b, a] : kick(b) && bass(a) ? [a, b] : null;
      // The mock has no DSP: simulate a residual warning in the existing direction.
      if (pair) {
        const x = this.p.inserts.find(m => m.id === a)!, y = this.p.inserts.find(m => m.id === b)!;
        if (keyedFrom(x, b)) pair = [a, b];
        else if (keyedFrom(y, a)) pair = [b, a];
      }
      if (pair) out.push({ masker: pair[0], protect: pair[1], lo: 44.547726, hi: 56.126617, center: 50.00313, overlap: 0.9, keyDb: -12.7 });
    }
    return out;
  }

  private findFx(id: Id): { fx: Fx; ins: Id } | null {
    for (const m of this.p.inserts) { const f = m.fx.find(x => x.id === id); if (f) return { fx: f, ins: m.id }; }
    return null;
  }

  private sims = new Map<Id, FxSim>();
  /** The vocal heard on insert `ins` now: a vocal clip under the playhead, or (for vocal processors) the looping demo take. */
  private vocalFor(fx: Fx, ins: Id, beat: number, t: number, playing: boolean): VocalSample | null {
    if (!playing) return null;
    for (const c of this.p.clips) {
      if (c.kind !== 'audio' || c.muted || beat < c.start || beat >= c.start + c.len) continue;
      const tr = this.p.tracks[c.track]; if (!tr || tr.insert !== ins || tr.muted) continue;
      const m = this.srcMeta.get(c.ref); if (!m?.vocal) continue;
      // source seconds: a stretched clip reads its source `stretch` times slower
      return vocalAt(synthVocal(m.seed, m.dur), (c.offset + beat - c.start) * this.spb() / (c.stretch ?? 1));
    }
    return fx.type === 'tune' || fx.type === 'voice' || fx.type === 'deess' || fx.type === 'fet' ? vocalAt(synthVocal(4242, VOCAL_DUR), t) : null;
  }

  /** Warp's transport state per effect (mockWarp.ts), stepped by the telemetry frames. */
  private warpSims = new Map<number, WarpSim>();
  private fakeAnalysis(fx: Fx, ins: Id, level: number, t: number, beat: number, playing: boolean, patBeat = -1, keyLevel = 0): EncFx {
    const specIn = new Float32Array(SPEC_BANDS), specOut = new Float32Array(SPEC_BANDS);
    const scopeIn = new Float32Array(SCOPE_LEN), scopeOut = new Float32Array(SCOPE_LEN);
    const meters = new Float32Array(32);
    let xy: Float32Array | undefined;
    let sim = this.sims.get(fx.id); if (!sim) { sim = newSim(); this.sims.set(fx.id, sim); }
    const dt = sim.t ? clamp(t - sim.t, 0, 0.25) : 1 / 30; sim.t = t;
    const voc = this.vocalFor(fx, ins, beat, t, playing);
    if (voc) { voc.level *= 0.4; level = voc.level; }
    const lvDb = level > 1e-4 ? 20 * Math.log10(level) : -120;
    const pulse = voc ? 1 - voc.level : Math.exp(-(((beat % 1) + 1) % 1) * 4);
    if (voc) vocalSpec(voc, specIn);
    else {
      for (let k = 0; k < SPEC_BANDS; k++) {
        const f = BAND_F[k], oct = Math.log2(f / 1000);
        const shape = -4.5 * oct - 6 * Math.max(0, oct - 2.5) ** 2 + 10 * Math.exp(-((Math.log2(f / 70)) ** 2) * 2) * pulse;
        specIn[k] = level > 0 ? lvDb - 28 + shape + (Math.random() - 0.5) * 5 : -120;
      }
    }
    const pr = fx.params;
    let gr = 0, out = level, pumpIn = 0;
    if (fx.type === 'eq' && fx.bands) {
      // dynamic bands: the band's level vs its threshold, 6 dB soft knee, full range 12 dB over (dsp.rs)
      fx.bands.forEach((b, k) => {
        if (!b.on || !b.dynamic) { sim!.dyn[k] = 0; return; }
        const bi = clamp(Math.round(Math.log(b.f / 20) / Math.log(1000) * (SPEC_BANDS - 1)), 0, SPEC_BANDS - 1);
        let e = 0; for (let j = Math.max(0, bi - 3); j <= Math.min(SPEC_BANDS - 1, bi + 3); j++) e += Math.pow(10, specIn[j] / 10);
        const lvl = 10 * Math.log10(e + 1e-12) + 6;
        const target = b.dynamic.range * clamp((lvl - b.dynamic.thr + 3) / 15, 0, 1);
        const tau = Math.abs(target) > Math.abs(sim!.dyn[k]) ? 0.01 : 0.08; // fast in, slower out
        sim!.dyn[k] += (target - sim!.dyn[k]) * (1 - Math.exp(-dt / tau));
        meters[k] = sim!.dyn[k];
      });
      const c = eqCurve(fx.bands, pr.out ?? 0, BAND_F, new Float32Array(SPEC_BANDS), 'mid', sim.dyn);
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + (fx.bypass ? 0 : c[k]);
    } else if (fx.type === 'tune') {
      this.simTune(fx, sim, voc, dt);
      for (let i = 0; i < 6; i++) meters[i] = sim.m[i];
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k];
    } else if (fx.type === 'voice') {
      // vocal.rs `Voice`: [input Hz, output Hz, confidence, applied shift st]
      const mode = Math.round(pr.mode ?? 0), pitch = pr.pitch ?? 0, drive = pr.drive ?? 0;
      if (voc && voc.midi != null && voc.level > 0.02) {
        const m = voc.midi, shift = clamp(mode === 1 ? Math.round(m) - m + pitch : mode === 2 ? 60 + Math.round(pitch) - m : pitch, -24, 24);
        meters[0] = midiToHz(m); meters[1] = midiToHz(m + shift); meters[2] = 0.88 + Math.random() * 0.1; meters[3] = shift;
      } else meters[2] = 0.15 + Math.random() * 0.2;
      const fShift = (pr.formant ?? 0) + ((pr.link ?? 0) >= 0.5 ? meters[3] : 0);
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[clamp(Math.round(k - fShift / 12 * (SPEC_BANDS / 10)), 0, SPEC_BANDS - 1)] + drive * 0.15 * (k > 60 ? 2 : 1) + (pr.out ?? 0);
      out = level * dbg(pr.out ?? 0);
    } else if (fx.type === 'fet') {
      const inDb = level > 1e-5 ? 20 * Math.log10(level) + (pr.input ?? 8) : -120;
      const ri = Math.round(pr.ratio ?? 0), abi = ri >= 4, ratio = [4, 8, 12, 20, 20][clamp(ri, 0, 4)];
      const over = inDb + 10, knee = abi ? 2 : ratio <= 4 ? 8 : 4, slope = 1 / ratio - 1;
      let target = over <= -knee / 2 ? 0 : over >= knee / 2 ? slope * over : slope * (over + knee / 2) ** 2 / (2 * knee);
      if (abi && over > 0) target -= 4 * Math.min(1, over / 6) * (1 - Math.min(1, over / 30));
      const rel = (pr.release ?? 300) / 1000 * (abi ? 1.4 : 1);
      sim.gr = target < sim.gr ? target : target + (sim.gr - target) * Math.exp(-dt / rel);
      gr = sim.gr;
      const outDb = inDb + gr + (pr.output ?? 0);
      meters[0] = gr; meters[1] = Math.max(-120, inDb); meters[2] = Math.max(-120, outDb);
      out = dbg(outDb);
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + (pr.input ?? 8) + gr + (pr.output ?? 0);
    } else if (fx.type === 'denoise') {
      // noise floor ~ −62 dB tilted toward the lows, per-band reduction where the input is near it
      const red = pr.reduction ?? 12;
      let tot = 0;
      for (let b = 0; b < 16; b++) {
        const f = 50 * Math.pow(320, (b + 0.5) / 16), nz = -58 - 10 * Math.log10(f / 50);
        let near = 0, c = 0;
        for (let k = 0; k < SPEC_BANDS; k++) if (BAND_F[k] >= 50 * Math.pow(320, b / 16) && BAND_F[k] < 50 * Math.pow(320, (b + 1) / 16)) { near += specIn[k]; c++; }
        const lv = c ? near / c : -120, snr = lv - nz;
        const gdb = -Math.min(red, Math.max(0, 10 - snr) * red / 10);
        meters[b] = nz; meters[16 + b] = gdb; tot += gdb;
      }
      for (let k = 0; k < SPEC_BANDS; k++) { const b = Math.max(0, Math.min(15, Math.floor(Math.log(BAND_F[k] / 50) / Math.log(320) * 16))); specOut[k] = specIn[k] + meters[16 + b]; }
      gr = tot / 16; out = level * dbg(gr * 0.3);
    } else if (fx.type === 'deess') {
      const sib = voc?.sib ?? 0, lv = voc?.level ?? 0;
      const hiDb = lv > 1e-4 ? 20 * Math.log10(lv) + (sib > 0 ? 3 + 4 * sib : -26 + (Math.random() - 0.5) * 3) : -120;
      const over = Math.max(0, hiDb - (pr.thr ?? -32));
      const target = -Math.min(over * 0.8 * sib, pr.range ?? 8);
      sim.gr = target < sim.gr ? target + (sim.gr - target) * Math.exp(-dt / 0.004) : target + (sim.gr - target) * Math.exp(-dt / 0.06);
      gr = sim.gr;
      meters[0] = gr; meters[1] = Math.max(-120, hiDb); meters[2] = sib; meters[3] = pr.thr ?? -32;
      out = level * dbg(gr * (pr.mode ? 1 : 0.85));
      const fc = pr.freq ?? 6000;
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + (pr.mode || BAND_F[k] >= fc ? gr : 0);
    } else if (fx.type === 'comp' || fx.type === 'limit') {
      // a sidechain (dsp::Comp::process_keyed): the detector hears the key, a kick on every beat
      const keyed = fx.type === 'comp' && fx.key != null;
      const keyDb = playing ? -4 + 20 * Math.log10(Math.max(1e-6, pulse)) : -120;
      const inDb = keyed ? keyDb : lvDb + (fx.type === 'limit' ? pr.gain : 0), thr = fx.type === 'limit' ? pr.ceil : pr.thr;
      const over = inDb - thr;
      gr = (keyed || level > 0) && over > 0 ? -(fx.type === 'limit' ? over : over - over / pr.ratio) : 0;
      if (fx.type === 'comp') { meters[0] = Math.max(-120, inDb); meters[1] = keyed ? 1 : 0; }
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + gr + (pr.gain ?? 0);
      out = level * dbg(gr);
    } else if (fx.type === 'gate') {
      // dsp::gate meters: [0] detector dBFS, [1] gain dB, [2] state (0 closed, 1 open, 2 hold, 3 closing), [3] keyed.
      // The detector hears the key (a kick every beat) or the insert's level; hysteresis, a release in dB.
      const keyed = fx.key != null;
      const keyDb = playing ? -4 + 20 * Math.log10(Math.max(1e-6, pulse)) : -120;
      const det = keyed ? keyDb : lvDb;
      const gs = { state: sim.held, hold: sim.corr, gr: sim.gr };
      gr = gateStep(pr, det, dt, gs);
      sim.held = gs.state; sim.corr = gs.hold; sim.gr = gs.gr;
      meters[0] = Math.max(-120, det); meters[1] = gr; meters[2] = sim.held; meters[3] = keyed ? 1 : 0;
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + gr;
      out = level * dbg(gr);
    } else if (fx.type === 'filter') {
      // dsp::filter meters: [0]/[1] cutoff left/right Hz, [2] envelope 0..1, [3] LFO phase, [4] DJ wet, [5] clip, [6] keyed
      const synced = (pr.sync ?? 1) >= 0.5, div = [0.25, 0.5, 1, 2, 4, 8, 16, 32][Math.round(pr.div ?? 2)] ?? 1;
      const ph = synced ? (((beat / div) % 1) + 1) % 1 : (t * (pr.rate ?? 1)) % 1;
      const shape = Math.round(pr.shape ?? 0);
      const lfo = (x: number) => {
        const q = ((x % 1) + 1) % 1;
        return shape === 1 ? (q < 0.25 ? 4 * q : q < 0.75 ? 2 - 4 * q : 4 * q - 4) : shape === 2 ? 2 * q - 1 : shape === 3 ? 1 - 2 * q
          : shape === 4 ? (q < 0.5 ? 1 : -1) : shape === 5 ? Math.sin(Math.floor(synced ? beat / div : t * (pr.rate ?? 1)) * 12.9898) : Math.sin(2 * Math.PI * q);
      };
      const keyed = fx.key != null, keyDb = playing ? -4 + 20 * Math.log10(Math.max(1e-6, pulse)) : -120;
      const env = sim.center = filterEnvStep(pr, keyed ? keyDb : lvDb, dt, sim.center);
      const type = Math.round(pr.type ?? 1);
      const dj = clamp((pr.dj ?? 0) / 100, -1, 1), m = Math.abs(dj), tt = clamp((m - 0.01) / 0.99, 0, 1);
      const base = type === 5 ? (dj < 0 ? 20000 * Math.pow(2, -9.966 * tt) : 20 * Math.pow(2, 9.966 * tt)) : pr.cutoff ?? 1600;
      const st = (pr.stereo ?? 0) / 360;
      for (let c = 0; c < 2; c++) meters[c] = clamp(base * Math.pow(2, (pr.lfo ?? 0) * lfo(ph + (c ? st : 0)) + (pr.env ?? 0) * env), 16, 21000);
      meters[2] = env; meters[3] = ph; meters[4] = type === 5 ? clamp((m - 0.01) / 0.04, 0, 1) : 1; meters[5] = 0; meters[6] = keyed ? 1 : 0;
      const fc = meters[0];
      for (let k = 0; k < SPEC_BANDS; k++) {
        const r = BAND_F[k] / fc, hp = type === 2 || (type === 5 && dj > 0);
        specOut[k] = specIn[k] - (hp ? 24 * Math.max(0, -Math.log2(r)) : type === 3 ? 12 * Math.abs(Math.log2(r)) : type === 4 ? 0 : 24 * Math.max(0, Math.log2(r)));
      }
    } else if (fx.type === 'reverb') {
      const hi = pr.hi ?? 8000, lo = pr.lo ?? 120, wet = 20 * Math.log10(Math.max(1e-3, (pr.mix ?? 25) / 100));
      const sustain = 6 * Math.log10(1 + (pr.size ?? 2));
      for (let k = 0; k < SPEC_BANDS; k++) {
        const f = BAND_F[k], r = (f / lo) ** 2;
        specOut[k] = level > 0 ? specIn[k] - 6 * (1 - pulse) + sustain + wet - 10 * Math.log10(1 + (f / hi) ** 2) + 20 * Math.log10(r / Math.sqrt(1 + r * r)) : -120;
      }
    } else if (fx.type === 'sat') {
      // harmonics grow with the drive; auto gain keeps the level (dsp/saturator.rs)
      const dd = satDriveDb(pr);
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + (pr.auto ?? 1 ? 0 : dd * 0.5) + (k > 60 ? dd * 0.3 : 0);
    } else if (fx.type === 'pump') {
      // dsp::pump meters: [0] phase in the cycle (−1 stopped / idle), [1] gain (the low band's with Split), [2] the high band's,
      // [3] detector level dBFS (Audio), [4] triggers so far, [5] keyed. Audio/MIDI: the mock's drums hit on every beat,
      // so a one-shot starts on each beat while there is a source (Audio also hears its own input)
      const b = playing ? beat : patBeat, on = playing || patBeat >= 0, c = this.cat.pump?.[Math.round(pr.curve ?? 0)];
      const len = PUMP_LEN_BEATS[Math.round(pr.len ?? 1)] ?? 1, trig = Math.round(pr.trig ?? 0);
      // hits like the engine's: MIDI only when notes reach the source insert; Audio when the kick's peak
      // (0.9, about −1 dBFS) clears the threshold; its own steady bass never re-arms, so it never fires
      const since = ((b % 1) + 1) % 1;
      const hits = on && (trig === 2 ? fx.key != null && notesReach(this.p, fx.key) : trig === 1 && fx.key != null && (pr.thr ?? -24) < -1);
      const ph = trig === 0 ? (on ? (((b / len) % 1) + 1) % 1 : -1) : hits && since < len ? since / len : -1;
      const cv = ph >= 0 && c ? pumpGain(c, ph, (pr.slope ?? 0) / 100, 1) : 1, mix = (pr.mix ?? 80) / 100, split = (pr.split ?? 0) >= 0.5;
      const glo = 1 + (cv - 1) * mix * (split ? (pr.lo ?? 100) / 100 : 1), ghi = 1 + (cv - 1) * mix * (split ? (pr.hi ?? 0) / 100 : 1);
      meters[0] = ph; meters[1] = glo; meters[2] = ghi;
      // a held bass in, and a kick on every beat from the source (the mock's insert levels are often silent)
      pumpIn = on ? 0.45 + 0.05 * Math.sin(t * 7) : 0;
      const kick = on && fx.key != null ? 0.9 * Math.exp(-since * 9) : 0;
      meters[3] = fx.key != null || trig === 1 ? 20 * Math.log10(Math.max(1e-6, fx.key != null ? kick : pumpIn)) : -120; meters[4] = hits ? Math.floor(b) : 0; meters[5] = fx.key != null ? 1 : 0;
      const xo = pr.xover ?? 150;
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + 20 * Math.log10(Math.max(1e-4, split && BAND_F[k] > xo ? ghi : glo));
    } else if (fx.type === 'warp') {
      // dsp::warp meters: [0] map position (−1 stopped), [1]/[2] playing slots, [3]/[4] queued (−1), [9] hold, [10] seconds buffered;
      // like the engine, tempo-locked effects follow the pattern loop preview too
      const b = playing ? beat : patBeat, on = playing || patBeat >= 0;
      let sim = this.warpSims.get(fx.id);
      if (!sim) { sim = new WarpSim(); this.warpSims.set(fx.id, sim); }
      sim.step(pr, on ? b : -1, this.p.bpm, meters);
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k];
    } else if (fx.type === 'chorus' || fx.type === 'phaser') {
      // dsp::modulation meters. Chorus: [0] LFO phase, [1..4]/[4..7] left/right voices' delay ms, [7] voices.
      // Phaser: [0]/[1] stages' break frequency left/right, [2] stages, [3] LFO phase.
      const synced = (pr.sync ?? 0) >= 0.5, div = [0.25, 0.5, 1, 2, 4, 8, 16, 32][Math.round(pr.div ?? 4)] ?? 4;
      const ph = synced ? (((beat / div) % 1) + 1) % 1 : (t * (pr.rate ?? 0.5)) % 1;
      if (fx.type === 'chorus') {
        const mode = Math.round(pr.mode ?? 0), voices = mode === 1 ? 3 : mode === 2 ? 1 : 2;
        const depth = (pr.depth ?? 40) / 100, base = pr.delay ?? 12, swing = mode === 2 ? 2 : Math.min(depth * 0.25 * base, 6);
        meters[0] = ph; meters[7] = voices;
        for (let c = 0; c < 2; c++) for (let v = 0; v < voices; v++) {
          const centre = mode === 2 ? swing + 1 : voices === 2 && v === 1 ? base * 1.37 : base;
          meters[1 + c * 3 + v] = centre + swing * Math.sin(2 * Math.PI * (ph + (c ? (mode === 1 ? 1 / 6 : mode === 2 ? 0 : 0.25) : 0) + v / voices));
        }
      } else {
        const tri = (x: number) => { const q = ((x % 1) + 1) % 1; return q < 0.5 ? 4 * q - 1 : 3 - 4 * q; };
        const c = pr.center ?? 800, d = (pr.depth ?? 70) / 100, st = (pr.stereo ?? 90) / 360;
        meters[0] = c * Math.pow(2, 3 * d * tri(ph)); meters[1] = c * Math.pow(2, 3 * d * tri(ph + st));
        meters[2] = [2, 4, 6, 8, 12][Math.round(pr.stages ?? 1)] ?? 4; meters[3] = ph;
      }
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k];
    } else if (fx.type === 'stereo' || fx.type === 'analyzer') {
      // a beat with a centred kick and bass and a wide top, as X/Y points (analysis.rs XY) and the
      // meters of dsp::stereo / dsp::loudness
      const st = fx.type === 'stereo', w = st ? (pr.width ?? 100) / 100 : 1, sp = st ? (pr.spread ?? 0) / 100 : 0;
      const bassMono = st && (pr.bass ?? 0) >= 0.5, n = 512, sr = 48000;
      xy = new Float32Array(2 * n);
      let ll = 0, rr = 0, lr = 0, il = 0, ir = 0, ilr = 0, bl = 0, br = 0, blr = 0;
      for (let i = 0; i < n; i++) {
        const tt = t + i / sr;
        const bass = level * 0.5 * Math.sin(2 * Math.PI * 55 * tt) * (0.4 + 0.6 * pulse);
        const top = level * 0.22 * (Math.random() - 0.5);
        const side = level * 0.16 * (Math.sin(2 * Math.PI * 330 * tt) + (Math.random() - 0.5));
        const lowSide = level * 0.08 * Math.sin(2 * Math.PI * 61 * tt);
        const inL = bass + top + side + lowSide, inR = bass + top - side - lowSide;
        const s2 = side * w + top * sp * 0.9, ls = bassMono ? 0 : lowSide * w;
        const L = bass + top + s2 + ls, R = bass + top - s2 - ls;
        xy[2 * i] = L; xy[2 * i + 1] = R;
        ll += L * L; rr += R * R; lr += L * R; il += inL * inL; ir += inR * inR; ilr += inL * inR;
        const bL = bass + ls, bR = bass - ls; bl += bL * bL; br += bR * bR; blr += bL * bR;
      }
      const corr = (a: number, b: number, c: number) => (a * b > 1e-12 ? clamp(c / Math.sqrt(a * b), -1, 1) : 1);
      const smDb = (a: number, b: number, c: number) => { const m = a + b + 2 * c, s = a + b - 2 * c; return m + s > 1e-12 ? clamp(10 * Math.log10((Math.max(0, s) + 1e-12) / (Math.max(0, m) + 1e-12)), -60, 30) : -60; };
      if (st) {
        meters[0] = corr(ll, rr, lr); meters[1] = ll + rr > 1e-12 ? (rr - ll) / (rr + ll) : 0; meters[2] = smDb(ll, rr, lr);
        meters[3] = corr(bl, br, blr); meters[4] = corr(il, ir, ilr); meters[5] = smDb(il, ir, ilr); meters[6] = pr.bassf ?? 120; meters[7] = level > 0 ? 1 : 0;
        const g = (pr.gain ?? 0) <= -59.5 ? 0 : dbg(pr.gain ?? 0);
        out = level * g;
        for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + 20 * Math.log10(Math.max(1e-6, g));
      } else {
        // loudness: momentary follows the level, short-term and integrated are slow averages;
        // integrated and the peak hold start over when playback starts (dsp::loudness)
        if (playing && !sim.held) { sim.m = [0, 0, 0, 0, -200, 0]; }
        sim.held = playing ? 1 : 0;
        const mom = level > 0 ? lvDb - 7 + 2 * pulse : -200;
        sim.center = sim.center ? sim.center + (Math.max(mom, -70) - sim.center) * Math.min(1, dt / 1.5) : Math.max(mom, -70);
        if (playing && mom > -70) { sim.m[0] += Math.pow(10, mom / 10) * dt; sim.m[1] += dt; sim.m[2] = Math.max(sim.m[2], 0); }
        const integ = sim.m[1] > 0.4 ? 10 * Math.log10(sim.m[0] / sim.m[1]) : -200;
        sim.m[4] = playing ? Math.max(sim.m[4], lvDb + 0.6) : sim.m[4];
        meters[0] = mom; meters[1] = level > 0 ? sim.center : -200; meters[2] = integ; meters[3] = sim.m[1] > 3 ? 6.5 : -1;
        meters[4] = sim.m[4]; meters[5] = lvDb + 0.6; meters[6] = corr(ll, rr, lr); meters[7] = 0; meters[8] = sim.m[1]; meters[9] = smDb(ll, rr, lr);
        for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k];
      }
    } else if (fx.type === 'multiband') {
      // dsp::multiband: band level → gain computers → smoothed gain; meters [0..3] in, [3..6] gain, [6..9] out
      const edges = [20, pr.xlo ?? 88.3, pr.xhi ?? 2500, 20000], inG = pr.in ?? 0, depth = (pr.depth ?? 40) / 100;
      const time = (pr.time ?? 100) / 100;
      const bandOf = (f: number) => (f < edges[1] ? 0 : f < edges[2] ? 1 : 2);
      const gains = [0, 0, 0];
      for (let b = 0; b < 3; b++) {
        let e = 0;
        for (let k = 0; k < SPEC_BANDS; k++) if (bandOf(BAND_F[k]) === b) e += Math.pow(10, specIn[k] / 10);
        const lvl = level > 0 ? 10 * Math.log10(e + 1e-12) - 8 + inG + MB_BAND_IN_DB : -120;
        const target = mbBandGain(b, lvl, pr);
        const prev = sim.dyn[b];
        const tau = (target < prev ? MB_ATTACK[b] : MB_RELEASE[b]) * time;
        sim.dyn[b] = prev + (target - prev) * (1 - Math.exp(-dt / Math.max(1e-3, tau)));
        gains[b] = sim.dyn[b];
        meters[b] = Math.max(-120, lvl); meters[3 + b] = sim.dyn[b];
        meters[6 + b] = Math.max(-120, lvl + sim.dyn[b] + MB_MAKEUP_DB[b] + (pr['g' + ['l', 'm', 'h'][b]] ?? 0) + (pr.out ?? 0));
      }
      meters[9] = edges[1]; meters[10] = edges[2];
      for (let k = 0; k < SPEC_BANDS; k++) {
        const b = bandOf(BAND_F[k]);
        const wet = gains[b] + MB_MAKEUP_DB[b] + MB_BAND_IN_DB + inG + (pr['g' + ['l', 'm', 'h'][b]] ?? 0) + (pr.out ?? 0);
        specOut[k] = specIn[k] + 20 * Math.log10(Math.max(1e-6, (1 - depth) + depth * dbg(wet)));
      }
      out = level * ((1 - depth) + depth * dbg((gains[0] + gains[1] + gains[2]) / 3 + 12));
    } else if (fx.type === 'master') {
      // dsp::master: [0..3] band gain dB, [3] clipper dB, [4] limiter dB, [5] in / [6] out loudness, [7] level-match dB
      const drive = pr.drive ?? 0, ceil = pr.ceil ?? -1, ratio = Math.max(1, pr.ratio ?? 2);
      const inL = level > 0 ? lvDb - 7 : -200;
      for (let b = 0; b < 3; b++) {
        const thr = pr[['tl', 'tm', 'th'][b]] ?? 0, lvl = inL + 2 - 4 * b;
        meters[b] = level > 0 && thr < 0 ? Math.min(0, Math.max(0, lvl - thr) * (1 / ratio - 1)) : 0;
        meters[8 + b] = level > 0 ? lvl + 4 * pulse : -120;
      }
      const over = level > 0 ? Math.max(0, lvDb + 0.6 + drive - ceil) : 0, clipShare = (pr.clip ?? 0) / 100 * 0.4;
      meters[3] = -over * clipShare; meters[4] = -over * (1 - clipShare);
      const outL = level > 0 ? inL + drive + meters[3] + meters[4] : -200;
      meters[5] = inL; meters[6] = outL;
      meters[7] = (pr.match ?? 0) >= 0.5 && level > 0 ? inL - outL : 0;
      const gain = drive + meters[3] + meters[4] + meters[7];
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + gain + toneDb(pr, BAND_F[k]);
      out = level * dbg(gain);
    } else if (fx.type === 'patina') {
      // dsp::patina meters: [0] noise peak, [1]/[2] cents, [3] drive in, [4] rate, [5] bits, [6]/[7] dropouts,
      // [8] wear low-pass, [9] wear GR, [10..15] module amounts, [15] magnitude, [16] clicks started
      const k = patinaScaled(pr), ty = Math.round(pr.ntype ?? 0);
      const follow = (pr.nfollow ?? 0) / 100, e = Math.min(2, level * 10);
      const dyn = follow >= 0 ? 1 - follow + follow * e : 1 / (1 - 6 * follow * e);
      meters[0] = k[0] ** 1.5 * 0.08 * dyn * (0.7 + 0.3 * Math.random());
      const cents = toCents(wowDepth(k[1]));
      meters[1] = cents * Math.cos(2 * Math.PI * (pr.wrate ?? 0.6) * t); meters[2] = cents * Math.cos(2 * Math.PI * (pr.wrate ?? 0.6) * t + Math.PI / 2 * (pr.wstereo ?? 0) / 100);
      meters[3] = level * 0.8; meters[4] = Math.min(48000, pr.srate ?? 12000); meters[5] = pr.bits ?? 12;
      sim.m[0] = Math.max(0, (sim.m[0] ?? 0) - dt * 6);
      if (Math.random() < (0.15 + 3.4 * k[5] * k[5]) * dt && k[5] > 0) sim.m[0] = Math.sqrt(k[5]);
      meters[6] = sim.m[0]; meters[7] = (pr.dstereo ?? 0) >= 0.5 ? 0 : sim.m[0];
      meters[8] = wearCutoff(k[4], pr.tape ?? 0); meters[9] = level > 0.25 ? -k[4] * 2 : 0;
      for (let i = 0; i < 5; i++) meters[10 + i] = k[i];
      meters[15] = (pr.amount ?? 100) / 100;
      sim.m[1] = ((sim.m[1] ?? 0) + CLICK_RATE[ty] * dt * (k[0] > 0 ? 1 : 0)) % 16777216; meters[16] = sim.m[1];
      for (let i = 0; i < SPEC_BANDS; i++) specOut[i] = specIn[i] - (BAND_F[i] > meters[8] ? 12 * Math.log2(BAND_F[i] / meters[8]) : 0);
    } else if (fx.type === 'bloom') {
      // dsp::bloom meters: [0..12) grains ±(st + 48 + back/4 s), [12..28) modes round(midi·10) + level,
      // [28] shimmer peak, [29] grain peak, [30] leveler dB, [31] duck dB (see views/fx/bloom.ts)
      const e = bloomEff(pr), on = level > 0.002;
      const k = bloomKey(e, this.p.key, this.p.scale ?? 1);
      const lanes = sprayLanes(e.gPmode, e.gPspray);
      const n = e.gMix > 0 ? Math.min(12, Math.round((e.gBeats > 0 ? this.p.bpm / 60 / e.gBeats : e.gRate) * e.gSize)) : 0;
      for (let i = 0; i < 12; i++) {
        if (i >= n || !on) { meters[i] = 0; continue; }
        const lane = Math.random() < e.gPspray ? lanes[1 + Math.floor(Math.random() * Math.max(1, lanes.length - 1))] ?? 0 : 0;
        const st = Math.round(e.gPitch + lane), back = Math.min(3.99, 0.015 + Math.random() * e.gSpray);
        const v = st + 48 + back / 4 * 0.999;
        meters[i] = Math.random() < e.gRev ? -v : v;
      }
      const notes = e.rMix > 0 ? voicingNotes(k.key, k.scale, e.rVoice, k.none) : [];
      for (let i = 0; i < 16; i++) {
        const m = notes[i];
        meters[12 + i] = m == null ? 0 : m * 10 + Math.min(0.999, on ? 0.35 + 0.5 * Math.random() * level * 4 : 0.05);
      }
      meters[28] = on ? e.sMix * level * 2 : (sim.m[2] ?? 0) * 0.9; sim.m[2] = meters[28];
      meters[29] = on ? e.gMix * level * 2 : 0; meters[30] = 0; meters[31] = on ? -e.duck * 6 : 0;
    } else if (fx.type === 'vocoder') {
      // dsp::vocoder meters: [0..24) spectral bands, [24] mod, [25] car, [26] V/UV, [27] engine,
      // [28] out, [29] freeze, [30] dyn, [31] sidechain active
      const src = Math.round(pr.source ?? 0), keyed = fx.key != null;
      const mod = src === 2 ? keyLevel : level;
      const car = src === 2 || src === 3 ? level : src === 1 ? keyLevel : 0.65;
      const on = mod > 0.002;
      const formant = (pr.formant ?? 0) / 12, tilt = (pr.tilt ?? 0) / 100, frozen = (pr.freeze ?? 0) >= 0.5;
      const f1 = 5.5 + formant * 3 + Math.sin(t * 2.1) * 1.4;
      const f2 = 12.5 + formant * 4 + Math.cos(t * 1.7) * 2.0;
      const f3 = 18.0 + formant * 3 + Math.sin(t * 3.1) * 1.1;
      if (!frozen) for (let i = 0; i < 24; i++) {
        const p = Math.exp(-((i - f1) ** 2) / 5) * 0.85 + Math.exp(-((i - f2) ** 2) / 7) * 0.65 + Math.exp(-((i - f3) ** 2) / 9) * 0.4;
        const tAdj = 1 + tilt * 0.35 * ((i / 23) * 2 - 1);
        meters[i] = on ? Math.min(1, Math.max(0, p * tAdj * Math.min(1, mod * 2.4))) : 0;
      }
      if (frozen) { if (sim.vocBands) meters.set(sim.vocBands); }
      else sim.vocBands = meters.slice(0, 24);
      meters[24] = Math.min(1, mod * 2.2);
      meters[25] = src === 0 ? 0.65 : Math.min(1, car * 2.2);
      meters[26] = on && Math.sin(t * 5.3) > 0.72 ? 0.8 : 0.05;
      meters[27] = Math.round(pr.engine ?? 0);
      meters[28] = meters[24] * 0.85;
      meters[29] = frozen ? 1 : 0;
      meters[30] = 0;
      meters[31] = keyed ? 1 : 0;
    } else if (fx.type === 'delay') {
      // dsp::delay meters: [0]/[1] read heads ms (LFO on time), [2] loop dB, [3] drive dB, [4] LFO, [5] model, [6] wet dB, [7] time ms, [8] ducking dB
      const model = Math.round(pr.model ?? 1), base = delayMs(pr, this.p.bpm), lfo = Math.sin(t * 2 * Math.PI * (pr.rate ?? 0.5));
      const mod = (pr.mtime ?? 0) / 100 * lfo * Math.min(6, 0.45 * base), off = (pr.offset ?? 0) / 100;
      const loopDb = level > 0 ? lvDb + 20 * Math.log10(Math.max(1e-3, Math.min(1, loopGain(pr)) * 0.9)) : -120;
      meters[0] = model === 3 ? 0 : base * (model === 0 ? 1 + Math.max(0, -off) : 1) + mod;
      meters[1] = model === 3 ? 0 : base * (model === 0 ? 1 + Math.max(0, off) : 1) + mod;
      meters[2] = Math.min(loopDb, pr.level ?? 0); meters[3] = Math.min(0, (pr.level ?? 0) - Math.max(lvDb, -60)) * 0.3;
      // dsp::ducker: −45 … −15 dBFS of input ramps the wet down by 0 … Ducking dB
      const duckDb = level > 0 ? -(pr.duck ?? 0) * Math.min(1, Math.max(0, (lvDb + 45) / 30)) : 0;
      meters[4] = lfo; meters[5] = model; meters[6] = loopDb + duckDb + 20 * Math.log10(Math.max(1e-3, (pr.mix ?? 25) / 100)); meters[7] = base;
      meters[8] = duckDb;
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + 20 * Math.log10(1 + (pr.mix ?? 25) / 100);
    } else {
      for (let k = 0; k < SPEC_BANDS; k++) specOut[k] = specIn[k] + 20 * Math.log10(1 + (pr.mix ?? 25) / 100);
    }
    const drive = fx.type === 'sat' ? dbg(satDriveDb(pr)) * 0.6 : 1, f0 = 2 + 3 * Math.sin(t * 0.3);
    for (let i = 0; i < SCOPE_LEN; i++) {
      const x = level * (Math.sin(i / SCOPE_LEN * Math.PI * 2 * f0 + t * 9) * 0.8 + (Math.random() - 0.5) * 0.12);
      scopeIn[i] = x;
      scopeOut[i] = fx.type === 'sat' ? Math.tanh(x * drive) / ((pr.auto ?? 1) ? drive : 0.6) * dbg(pr.out ?? 0) : x * dbg(gr);
    }
    // Pump scales its input by the gain it reports
    const outPk = fx.type === 'pump' ? pumpIn * meters[1] : out;
    return { id: fx.id, inPeak: fx.type === 'pump' ? pumpIn : level, outPeak: outPk, grDb: gr, meters, specIn, specOut, scopeIn, scopeOut, xy };
  }

  /** vocal.rs `Tune::process`, stepped every 4 ms hop. */
  private simTune(fx: Fx, s: FxSim, voc: VocalSample | null, dt: number) {
    const p = fx.params, key = Math.round(p.key ?? 0), mask = scaleMask(p.scale ?? 0);
    const vib = (p.vibrato ?? 0) / 100, flex = (p.flex ?? 0) / 100, hum = (p.humanize ?? 0) / 100, tr = p.transpose ?? 0;
    const hop = 0.004, steps = Math.max(1, Math.round(dt / hop));
    for (let i = 0; i < steps; i++) {
      if (voc && voc.midi != null && voc.level > 0.02) {
        const m = voc.midi + (Math.random() - 0.5) * 0.02;
        if (s.center === 0 || Math.abs(m - s.center) > 1.5) s.center = m;
        s.center += (m - s.center) * Math.min(1, hop / 0.15);
        const fol = s.center * vib + m * (1 - vib);
        const note = snapNote(fol, key, mask);
        if (note !== s.last) { s.last = note; s.held = 0; } else s.held += hop;
        const err = note - fol, win = 1 - 0.9 * flex;
        const want = flex > 0 && Math.abs(err) > win * 0.5 ? 0 : err;
        let tau = (p.retune ?? 20) / 1000;
        if (hum > 0 && s.held > 0.25) tau += hum * 0.4 * Math.min(1, (s.held - 0.25) / 0.5);
        const k = tau <= 0.0005 ? 1 : 1 - Math.exp(-hop / tau);
        s.corr += (want - s.corr) * k;
        s.m = [midiToHz(m), midiToHz(note + tr), midiToHz(m + s.corr + tr), 0.88 + Math.random() * 0.1, (m - note) * 100, s.corr * 100];
      } else {
        s.corr *= 0.9; s.center = 0;
        s.m = [0, 0, 0, 0.15 + Math.random() * 0.2, 0, 0];
      }
    }
  }

  // ---------- catalog / audio files ----------
  async fxCatalog() { await delay(); return structuredClone(this.cat); }
  async importAudio(a: { paths: string[]; track?: number; beat?: number; step?: boolean; fit?: boolean }) {
    await delay(30);
    const prev = structuredClone(this.p);
    const sourceIds: Id[] = [], clipIds: Id[] = [];
    const fitted: { clipId: Id; from: number; to: number }[] = [];
    a.paths.forEach((path, k) => {
      // a file of the sample library is one source however often it is used (engine.rs `import_audio`)
      const lib = path.startsWith(LIB_SCHEME), had = lib ? this.p.sources.find(s => s.path === path) : undefined;
      const fac = factoryFile(path);
      const name = fac?.name ?? (path.split(/[\\/]/).pop() ?? path).replace(/\.[^.]+$/, '');
      const h = hash(path), id = had?.id ?? this.p.nextId++;
      const vocal = isVocalName(name);
      const mins = /(\d+)\s*min/i.exec(name); // e.g. "Long take 4min.wav" (dev/perf checks)
      const dur = had?.dur ?? fac?.dur ?? (mins ? +mins[1] * 60 : vocal ? VOCAL_DUR : /loop/i.test(name) ? 4 * 4 * (nameTags(name).bpm ? 60 / nameTags(name).bpm![0] : this.spb()) : 0.6 + (h % 700) / 100);
      if (!had) {
        const src: MockSource = fac
          ? { id, name, color: fac.color, path, dur, sr: 44100, ch: fac.ch, peakDb: -1, seed: h }
          : { id, name, color: vocal ? '#d9678f' : TC[(this.p.sources.length + 3) % TC.length], path, dur, sr: 48000, ch: vocal ? 1 : 2, peakDb: -1 - (h % 60) / 10, seed: h, vocal };
        this.srcMeta.set(id, src); this.p.sources.push(strip(src));
      }
      sourceIds.push(id);
      if (a.track != null && a.beat != null) {
        const tr = clamp(a.track + k, 0, this.p.tracks.length - 1), cid = this.p.nextId++;
        // engine `import_audio_fit`: a loop of known tempo, in a song of one tempo, stretched to it
        const info = a.fit ? mockSampleInfo(path, this.libGroups.get(path) ?? '') : null;
        // (sample_info `fit_tempo`: a file longer than any loop is a stem, placed as it is)
        const loopTempo = info?.kind === 'loop' && info.tempo && info.tempo.beats <= FIT_MAX_BEATS ? info.tempo : null;
        const song = this.p.bpm, at = loopTempo && !this.p.tempoPoints?.length ? foldTempo(loopTempo.bpm, song) : null;
        if (loopTempo && at != null && at / song >= STRETCH_MIN && at / song <= STRETCH_MAX) {
          // a loop cut to whole beats is exactly that long (to 1/64 beat), as the engine places it
          const beats = dur * at / 60, tidy = Math.round(beats * 64) / 64;
          const clip = newClip(cid, tr, a.beat, Math.max(1 / 16, Math.min(Math.abs(beats - tidy) < 2e-3 ? tidy : beats, TOTAL_BEATS - a.beat)), 'audio', id);
          clip.stretch = at / song; clip.followTempo = true;
          this.p.clips.push(clip); clipIds.push(cid);
          fitted.push({ clipId: cid, from: loopTempo.bpm, to: song });
          return;
        }
        const len = Math.max(1 / 16, Math.min(dur / this.spb(), TOTAL_BEATS - a.beat));
        this.p.clips.push(newClip(cid, tr, a.beat, len, 'audio', id)); clipIds.push(cid);
      }
    });
    // like the engine (import_audio_with): one undo step, unless the caller loads the files for an edit
    // that follows; a new source then still clears redo
    const added = this.p.sources.length !== prev.sources.length;
    const errors: { path: string; error: string }[] = [];
    const fold = a.step === false && !clipIds.length && added;
    if (!fold && (a.step !== false || clipIds.length)) this.pushUndo(prev);
    else if (added) this.redoStack = [];
    this.changed();
    // the edit that follows (the sampler channel) is the step, and it takes the source with it
    if (fold) this.importBase = { rev: this.revision, p: this.importBase && this.importBase.rev + 1 === this.revision ? this.importBase.p : prev };
    return { sourceIds, clipIds, errors, fitted };
  }
  async pickAudioFiles(): Promise<string[] | null> {
    return new Promise(res => {
      const inp = document.createElement('input');
      inp.type = 'file'; inp.accept = 'audio/*'; inp.multiple = true;
      inp.onchange = () => res(inp.files && inp.files.length ? [...inp.files].map(f => f.name) : null);
      inp.click();
    });
  }
  /** engine `source_onsets`: the mock finds them in the peak envelope (lib/slicer `onsetsFromPeaks`). */
  async sourceOnsets(id: Id) {
    const o = onsetsFromPeaks(await this.sourcePeaks(id));
    return Float32Array.from(o.flatMap(x => [x.pos, x.strength]));
  }
  async sourcePeaks(id: Id, norm?: boolean, rev?: boolean) {
    await delay(5);
    const s = this.srcMeta.get(id) ?? this.p.sources.find(x => x.id === id);
    if (!s) throw new Error('no source ' + id);
    if (this.moved.has(this.p.sources.find(x => x.id === id)?.path ?? '')) throw new Error('audio not loaded');
    let pk: Float32Array;
    const meta = this.srcMeta.get(id);
    if (this.recPeaks.has(id)) pk = this.recPeaks.get(id)!.slice();
    else if (meta?.trimFrom) {
      const full = await this.sourcePeaks(meta.trimFrom.id);
      const a = Math.round(meta.trimFrom.offSec * 100) * 2;
      pk = full.slice(a, a + Math.round(s.dur * 100) * 2);
    } else if (meta?.vocal) pk = vocalPeaks(synthVocal(meta.seed, s.dur));
    else if (s.path.startsWith(LIB_SCHEME)) pk = oneShotPeaks(meta?.seed ?? id, s.dur);
    else pk = synthPeaks(meta?.seed ?? id, s.dur, 128);
    if (rev) { const n = pk.length / 2, o = new Float32Array(pk.length); for (let i = 0; i < n; i++) { o[2 * i] = pk[2 * (n - 1 - i)]; o[2 * i + 1] = pk[2 * (n - 1 - i) + 1]; } pk = o; }
    if (norm) { let m = 0; for (const v of pk) m = Math.max(m, Math.abs(v)); const g = m > 1e-6 ? dbg(-0.3) / m : 1; for (let i = 0; i < pk.length; i++) pk[i] *= g; }
    return pk;
  }
  /** Like the engine's `source_wave_tile`: tile `tile` of detail columns at `level`, each
   *  1/2^level of an overview column, at most 1024, none past the end. The mock has no samples:
   *  an overview column's detail swings below its [min,max] (a deterministic texture), its first
   *  column reaching it, so the detail adds up to the overview like the engine's. */
  async sourceWaveTile(id: Id, norm: boolean, rev: boolean, level: number, tile: number) {
    const pk = await this.sourcePeaks(id, norm, rev), n = pk.length / 2;
    const L = Math.max(0, Math.min(10, Math.floor(level))), first = Math.max(0, Math.floor(tile)) * 1024;
    const cols = Math.max(0, Math.min(1024, (n << L) - first)), out = new Float32Array(cols * 2);
    for (let j = 0; j < cols; j++) {
      const g = first + j, i = g >> L, sub = g & ((1 << L) - 1);
      const f = sub ? 0.3 + 0.7 * Math.abs(Math.sin(g * 0.37 + i)) : 1;
      out[2 * j] = pk[2 * i] * f; out[2 * j + 1] = pk[2 * i + 1] * f;
    }
    return out;
  }
  private renderReady = 0;
  async clipPeaks(clipId: Id) {
    await delay(Math.max(0, this.renderReady - performance.now())); // the render of the last gesture
    const c = this.p.clips.find(x => x.id === clipId); if (!c || c.kind !== 'audio') throw new Error('no such clip');
    const tune = structuredClone(c.tune ?? null);
    const pk = await this.sourcePeaks(c.ref, c.norm, c.rev);
    await delay(20);
    if (tune?.notes.length) {
      const n = pk.length / 2;
      for (let i = 0; i < n; i++) {
        const j = noteAt(tune.notes, i / 100); if (j < 0) continue;
        const nt = tune.notes[j], edge = clamp(Math.min(i / 100 - nt.start, nt.end - i / 100) / 0.01, 0, 1);
        const g = 1 + (dbg(nt.gain) - 1) * edge;
        pk[2 * i] = clamp(pk[2 * i] * g, -1, 0); pk[2 * i + 1] = clamp(pk[2 * i + 1] * g, 0, 1);
      }
    }
    return pk;
  }
  async pitchAnalyze(clipId: Id): Promise<PitchAnalysis> {
    await delay(120); // the engine analyses on a worker thread; keep the loading state visible
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c) throw new Error('no such clip');
    if (c.kind !== 'audio') throw new Error('only audio clips have pitch');
    const s = this.srcMeta.get(c.ref) ?? this.p.sources.find(x => x.id === c.ref) as MockSource | undefined;
    if (!s) throw new Error('audio not loaded');
    const v = synthVocal(s.seed ?? s.id, s.dur);
    return structuredClone({ rate: v.rate, curve: v.curve, levels: v.levels, notes: v.notes, confidence: v.curve.map(x => (x == null ? 0 : 0.9)), backend: this.f0Backend, noteBackend: this.noteBackend });
  }
  async pitchTarget(clipId: Id, reference?: RefTune): Promise<PitchTarget> {
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c || c.kind !== 'audio') throw new Error('only audio clips have pitch');
    const p = reference ?? c.tune?.reference;
    if (!p) throw new Error('this clip has no reference');
    const take = await this.pitchAnalyze(clipId);
    if (p.melody) return melodyTarget(take, c.tune?.notes.length ? c.tune.notes : take.notes, p.melody.notes, p);
    const rs = this.srcMeta.get(p.source) ?? this.p.sources.find(x => x.id === p.source) as MockSource | undefined;
    if (!rs) throw new Error(`no reference source ${p.source}`);
    const rv = synthVocal(rs.seed ?? rs.id, rs.dur);
    const notes = c.tune?.notes.length ? c.tune.notes : take.notes;
    return simpleTarget(take, { rate: rv.rate, curve: rv.curve, levels: rv.levels, notes: rv.notes }, notes, p);
  }
  async melodyChannels(clipId: Id): Promise<MelodyChannel[]> {
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c || c.kind !== 'audio') throw new Error('only audio clips have pitch');
    const take = await this.pitchAnalyze(clipId), spb = 60 / this.p.bpm, st = c.stretch ?? 1;
    const region: [number, number] = [c.offset * spb / st, (c.offset + c.len) * spb / st];
    return (this.p.channels ?? [])
      .map(ch => { const ns = collectMelody(this.p, c, ch.id); return { channel: ch.id, name: ch.name, notes: ns.length, fit: melodyFit(take, region, ns) }; })
      .filter(x => x.notes > 0)
      .sort((a, b) => b.fit - a.fit || b.notes - a.notes);
  }
  async melodyReference(clipId: Id, channel: Id, span?: [number, number] | null): Promise<{ melody: Melody; fit: number }> {
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c || c.kind !== 'audio') throw new Error('only audio clips have pitch');
    if (!(this.p.channels ?? []).some(x => x.id === channel)) throw new Error('no such channel');
    const take = await this.pitchAnalyze(clipId), spb = 60 / this.p.bpm, st = c.stretch ?? 1;
    const notes = collectMelody(this.p, c, channel, span);
    return structuredClone({ melody: { channel, ...(span ? { span } : {}), notes }, fit: melodyFit(take, [c.offset * spb / st, (c.offset + c.len) * spb / st], notes) });
  }
  private f0Backend = 'yin';
  async f0ModelStatus(): Promise<F0ModelStatus> {
    return {
      id: 'rmvpe', name: 'RMVPE vocal pitch model', bytes: 361_688_443, installed: this.f0Backend === 'rmvpe', backend: this.f0Backend,
      licenseNote: 'RMVPE weights from the RVC project (lj1995/VoiceConversionWebUI). The RVC code is MIT and the RMVPE reference code Apache-2.0, but the weights\' licence file restricts use to research. Downloading is your decision; without the model WAVE uses its built-in YIN detector.',
      licenseUrl: 'https://huggingface.co/lj1995/VoiceConversionWebUI/blob/main/%E4%BD%BF%E7%94%A8%E9%9C%80%E9%81%B5%E5%AE%88%E7%9A%84%E5%8D%8F%E8%AE%AE-LICENSE.txt',
      path: 'C:\\Users\\michal\\AppData\\Local\\WAVE\\Models\\rmvpe.onnx', error: null,
    };
  }
  async f0ModelInstall(): Promise<F0ModelStatus> {
    const total = 361_688_443;
    for (let k = 1; k <= 20; k++) { await delay(50); this.emit('model-progress', { id: 'rmvpe', done: Math.round(total * k / 20), total }); }
    this.f0Backend = 'rmvpe';
    return this.f0ModelStatus();
  }
  /** The mock has no note model to run: installing it only changes what the status reports. */
  private noteBackend = 'tracker';
  async noteModelStatus(): Promise<F0ModelStatus> {
    return {
      id: 'game', name: 'GAME singing note model', bytes: 45_676_364, installed: this.noteBackend === 'game', backend: this.noteBackend,
      licenseNote: 'GAME by Team OpenVPI: the code is MIT, the model weights are licensed CC BY-NC-SA 4.0 (non-commercial). Downloading is your decision; without the model Synkopa finds notes with its built-in note tracker.',
      licenseUrl: 'https://github.com/openvpi/GAME/releases/tag/v1.0.0',
      path: 'C:\\Users\\michal\\AppData\\Local\\WAVE\\Models\\game-small', error: null,
    };
  }
  async noteModelInstall(): Promise<F0ModelStatus> {
    const total = 45_676_364;
    for (let k = 1; k <= 10; k++) { await delay(50); this.emit('model-progress', { id: 'game', done: Math.round(total * k / 10), total }); }
    this.noteBackend = 'game';
    return this.noteModelStatus();
  }
  /** engine `project_key`: the mock hears no audio, so the notes alone decide. */
  async projectKey(): Promise<ProjectKey> { await delay(10); return projectKeyFromNotes(this.p); }
  async musicAnalyze(a?: { clipId?: Id; excludeFx?: Id }): Promise<MusicAnalysis> {
    await delay(80);
    if (a?.clipId != null) {
      const c = this.p.clips.find(x => x.id === a.clipId);
      if (!c) throw new Error('no such clip');
      if (c.kind !== 'audio') throw new Error('only audio clips have tempo and key');
      const s = this.p.sources.find(x => x.id === c.ref);
      const bpm = Math.round(this.p.bpm);
      // C minor profile (demo song is in C minor at 128 BPM)
      const root = (s ? s.id % 2 === 0 ? 0 : 0 : 0), minor = true;
      const chroma = [1, 0.08, 0.42, 0.78, 0.09, 0.51, 0.07, 0.89, 0.36, 0.12, 0.44, 0.19];
      return {
        tempo: {
          bpm,
          confidence: 0.86,
          candidates: [
            { bpm, score: 1 },
            { bpm: bpm / 2, score: 0.58 },
            { bpm: bpm * 2, score: 0.44 },
          ],
          firstBeat: 0,
        },
        key: {
          root, minor, confidence: 0.84,
          candidates: [
            { root, minor: true, score: 0.91 },
            { root: (root + 3) % 12, minor: false, score: 0.78 },
            { root: (root + 7) % 12, minor: true, score: 0.62 },
          ],
          chroma,
          tuningCents: 0,
        },
      };
    }
    const exIns = a?.excludeFx != null ? this.p.inserts.find(ins => ins.fx.some(f => f.id === a.excludeFx))?.id : undefined;
    const anySolo = this.p.tracks.some(t => t.solo);
    const active = this.p.clips.filter(c => {
      if (c.kind !== 'audio' || c.muted) return false;
      const tr = this.p.tracks[c.track];
      return tr && !tr.muted && (!anySolo || tr.solo);
    });
    const nonEx = exIns != null ? active.filter(c => this.p.tracks[c.track]?.insert !== exIns) : active;
    const chosen = nonEx.length ? nonEx : active;
    if (!chosen.length) return { tempo: null, key: null };
    return this.musicAnalyze({ clipId: chosen[0].id });
  }
  // ---------- chords (app/src/chords_actions.rs, crates/engine/src/chords.rs) ----------
  private chordModel = false;
  private structureModel = false;
  private structureInstallJob: AbortController | undefined;
  private structureAnalysisJob: { clipId: Id; controller: AbortController; done: Promise<unknown> } | undefined;

  async structureCancel(clipId?: Id): Promise<void> {
    if (clipId === undefined) this.structureInstallJob?.abort();
    else if (this.structureAnalysisJob?.clipId === clipId) this.structureAnalysisJob.controller.abort();
  }
  async structureModelStatus(): Promise<StructureModelStatus> {
    return {
      id: 'allin1', name: 'All-in-one song structure model', bytes: MOCK_STRUCTURE_MODEL_BYTES, installed: this.structureModel,
      licenseNote: 'All-in-one by Taejun Kim et al. The code is MIT. The checkpoint repository is tagged MIT; distribution of the converted weights is pending confirmation.',
      licenseUrl: 'https://huggingface.co/taejunkim/allinone',
      path: 'Models/allin1.onnx',
    };
  }
  async structureModelInstall(): Promise<StructureModelStatus> {
    if (this.structureInstallJob) throw new Error('a song structure operation is already in progress');
    if (this.structureModel) return this.structureModelStatus();
    const job = new AbortController();
    this.structureInstallJob = job;
    try {
      const total = MOCK_STRUCTURE_MODEL_BYTES;
      for (let k = 0; k <= 10; k++) {
        if (job.signal.aborted) throw new Error('cancelled');
        if (this.stemsOffline) {
          this.emit('model-progress', { id: 'allin1', done: 0, total: 0, error: 'download failed: offline' });
          throw new Error('download failed: io: offline');
        }
        this.emit('model-progress', { id: 'allin1', done: Math.round(total * k / 10), total });
        await delay(40);
      }
      if (job.signal.aborted) throw new Error('cancelled');
      this.structureModel = true;
      return this.structureModelStatus();
    } finally {
      this.structureInstallJob = undefined;
    }
  }
  /** engine `Engine::insert_chords`: the notes exactly, then the audio clips (longest first) where they leave gaps. */
  async chordsInsert(fxId: Id, detailArg?: ChordDetail): Promise<InsertChords> {
    await delay(20);
    const m = this.p.inserts.find(i => i.fx.some(f => f.id === fxId));
    const fx = m?.fx.find(f => f.id === fxId);
    if (!m || !fx) throw new Error(`no effect ${fxId}`);
    if (fx.type !== 'chords') throw new Error(`effect ${fxId} is not a Chords effect`);
    const detail: ChordDetail = detailArg ?? ((fx.params.detail ?? 0) >= 0.5 ? 'simple' : 'full');
    const p = this.p, trackSolo = p.tracks.some(t => t.solo), heard = audibleInserts(p);
    const audio = p.clips.filter(c => c.kind === 'audio' && !c.muted && (() => { const t = p.tracks[c.track]; return !!t && !t.muted && (!trackSolo || t.solo); })()
      && feeds(p, heard, c.insert != null && p.inserts.some(i => i.id === c.insert) ? c.insert : p.tracks[c.track].insert, m.id))
      .sort((a, b) => b.len - a.len);
    const [notes, patternClips] = soundingNotes(p, m.id);
    const flats = p.key != null ? keyUsesFlats(p.key % 12, modeOf(p.scale ?? 1) ?? false)
      : audio.length ? keyUsesFlats(0, true)
      : (() => { const k = projectKeyFromNotes(p).key; return !!k && keyUsesFlats(k.root, k.minor); })();
    const fromNotes = chordsOfNotes(notes, detail, flats);
    const covered: ChordSegment[] = [...fromNotes];
    const timeline: [ChordSegment, CoachChord['from']][] = fromNotes.map(s => [s, 'notes']);
    let audioRead = 0;
    if (this.chordModel) {
      for (const c of audio) {
        // like the engine: an unreadable clip leaves the rest standing (audioRead < audioClips)
        const an = await this.analyzeChords(c.id, detail).catch(() => null);
        if (!an) continue;
        const add = uncovered(covered, an.segments.map(s => ({ ...s, name: chordName(s.root, s.quality, flats) })));
        covered.push(...add);
        timeline.push(...add.map((s): [ChordSegment, CoachChord['from']] => [s, 'audio']));
        audioRead++;
      }
    }
    timeline.sort((a, b) => a[0].start - b[0].start);
    return { insertId: m.id, detail, flats, chords: finishChords(timeline), audioClips: audio.length, audioRead, patternClips, needsModel: !this.chordModel && audio.length > 0 };
  }
  async chordsModelStatus(): Promise<ChordModelStatus> {
    return {
      id: 'chordmini', name: 'ChordMini chord recognition model', bytes: MOCK_CHORD_MODEL_BYTES, installed: this.chordModel,
      licenseNote: 'ChordMini by Nghia Phan et al.: code and pretrained weights under the MIT licence (ONNX export by the musetric project, also MIT).',
      licenseUrl: 'https://github.com/ptnghia-j/ChordMini/blob/main/LICENSE',
      path: 'C:\Users\michal\AppData\Local\WAVE\Models\chordmini.onnx',
    };
  }
  async chordsModelInstall(): Promise<ChordModelStatus> {
    const total = MOCK_CHORD_MODEL_BYTES;
    for (let k = 0; k <= 10; k++) {
      if (this.stemsOffline) { this.emit('model-progress', { id: 'chordmini', done: 0, total: 0, error: 'download failed: offline' }); throw new Error('download failed: io: offline'); }
      this.emit('model-progress', { id: 'chordmini', done: Math.round(total * k / 10), total });
      await delay(40);
    }
    this.chordModel = true;
    return this.chordsModelStatus();
  }
  /** The demo audio "plays" a bar-long i–VI–III–VII loop in C minor (Cm7 Abmaj7 Eb Bb7) from the source's first beat;
   *  like the engine: on the project's beats, transposed by the clip's pitch, spelled for its key, folded at "simple". */
  async chordsAnalyze(clipId: Id, detail: ChordDetail = 'full', structure = false): Promise<ChordAnalysis> {
    if (!structure) return this.analyzeChords(clipId, detail);
    // like the engine: a cancelled job (the dialog was closed) is waited for, not reported as busy
    while (this.structureAnalysisJob?.controller.signal.aborted) await this.structureAnalysisJob.done.catch(() => {});
    if (this.structureAnalysisJob) throw new Error('a song structure operation is already in progress');
    const controller = new AbortController();
    const run = (async () => {
      this.emit('structure-progress', { clipId, stage: 'chords', frac: 0 });
      if (!this.structureModel) throw new Error(ERR_NO_STRUCTURE_MODEL + ' song section detection needs the all-in-one model');
      return await this.analyzeChords(clipId, detail, controller.signal);
    })();
    const job = { clipId, controller, done: run };
    this.structureAnalysisJob = job;
    try {
      return await run;
    } finally {
      if (this.structureAnalysisJob === job) this.structureAnalysisJob = undefined;
    }
  }

  private async analyzeChords(clipId: Id, detail: ChordDetail, signal?: AbortSignal): Promise<ChordAnalysis> {
    const checkCancelled = () => { if (signal?.aborted) throw new Error('cancelled'); };
    await delay(60);
    checkCancelled();
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c) throw new Error('no such clip');
    if (c.kind !== 'audio') throw new Error('only audio clips have chords');
    if (!this.chordModel) throw new Error(`${ERR_NO_CHORD_MODEL} chord detection needs its model (17 MB), which is not installed`);
    if (signal) {
      if (!this.stemModel) throw new Error(ERR_NO_STEM_MODEL + ' structure analysis needs the HTDemucs model to separate this audio');
      this.emit('structure-progress', { clipId, stage: 'prepare', frac: 0 });
      for (let k = 0; k <= 10; k++) {
        checkCancelled();
        this.emit('structure-progress', { clipId, stage: 'separate', frac: k / 10 });
        await delay(16);
      }
      for (const stage of ['spectrogram', 'infer', 'decode'] as const) {
        checkCancelled();
        this.emit('structure-progress', { clipId, stage, frac: 0 });
      }
    }
    // a song of 32-bar sections: verse (Cm7 Abmaj7 Eb Bb7) for 16 bars, chorus (Ab Bb Gm Cm) for 8, the verse
    // again; the model mishears two bars (Gm for Eb in bar 7, Fm for Bb7 in bar 12), as a real one does
    const verse: [number, ChordQuality][] = [[0, 'm7'], [8, 'maj7'], [3, 'maj'], [10, '7']];
    const chorus: [number, ChordQuality][] = [[8, 'maj'], [10, 'maj'], [7, 'min'], [0, 'min']];
    const misheard: Record<number, [number, ChordQuality]> = { 6: [7, 'min'], 11: [5, 'min'] };
    const songBar = (k: number): [number, ChordQuality] => misheard[k] ?? ((k % 32) >= 16 && (k % 32) < 24 ? chorus : verse)[k % 4];
    const stretch = c.stretch ?? 1;
    const transpose = Math.round((c.pitch ?? 0) + (c.resample ? -12 * Math.log2(Math.max(0.25, stretch)) : 0));
    const flats = keyUsesFlats(0, true);
    // the mock song is in C minor; loops start on its root as the clip sounds
    const tonic = (transpose + 120) % 12;
    // source bars at the project's tempo: bar k of the audio plays at clip.start - offset + 4k
    const origin = c.start - c.offset, end = c.start + c.len;
    const segs: ChordSegment[] = [];
    for (let k = Math.max(0, Math.floor((c.start - origin) / 4)); origin + 4 * k < end - 1e-6; k++) {
      const [r, q0] = songBar(k);
      const q = detail === 'simple' ? simpleQuality(q0) : q0;
      const root = (r + transpose + 120) % 12;
      const prev = segs[segs.length - 1];
      const a = Math.max(origin + 4 * k, c.start), b = Math.min(origin + 4 * k + 4, end);
      if (b - a < 0.5 - 1e-9 && prev) { prev.end = b; continue; }
      if (prev && prev.end === a && prev.root === root && prev.quality === q) { prev.end = b; continue; }
      segs.push({ start: a, end: b, root, quality: q, name: chordName(root, q, flats), confidence: 0.62 + 0.08 * ((k * 7) % 5) });
    }
    if (!signal) {
      // The project's whole signature-grid bars when structure is off.
      const sig = compiledSig(this.p.sigPoints), bars: [number, number][] = [];
      for (let k = barAt(sig, c.start - 1e-6), guard = 0; guard < 100_000; k++, guard++) {
        const a = beatAtBar(sig, k), b = beatAtBar(sig, k + 1);
        if (a < c.start - 1e-6) continue;
        if (b > end + 1e-6) break;
        bars.push([a, b - a]);
      }
      const firstBar = bars.length ? Math.max(0, barAt(sig, bars[0][0] + 1e-9)) : 0;
      const loops = findChordLoops(segs, fitBars(segs, bars), firstBar, c.offset > 1e-6, flats, tonic);
      return { clipId, start: c.start, end, detail, transpose, flats, segments: segs, loops, model: 'chordmini' };
    }
    const sourceBar = Math.max(0, Math.ceil((c.start - origin - 1e-6) / 4));
    const songForm: Structure = { model: 'allin1', downbeats: [], sections: [] };
    for (let k = sourceBar; origin + 4 * k <= end + 1e-6; k++) {
      songForm.downbeats.push(Math.min(end, Math.max(c.start, origin + 4 * k)));
    }
    const addSection = (startBar: number, endBar: number, label: Section['label'], confidence: number) => {
      const start = Math.max(c.start, origin + startBar * 4);
      const stop = Math.min(end, origin + endBar * 4);
      if (stop > start) songForm.sections.push({ start, end: stop, label, confidence });
    };
    for (let k = Math.max(0, Math.floor(c.offset / 128)) * 32; origin + k * 4 < end; k += 32) {
      addSection(k, k + 16, 'verse', 0.88);
      addSection(k + 16, k + 24, 'chorus', 0.94);
      addSection(k + 24, k + 32, 'verse', 0.86);
    }
    const downbeatBars: [number, number][] = songForm.downbeats.slice(1).map((b, i) => [songForm.downbeats[i], b - songForm.downbeats[i]]);
    const named = findChordLoops(segs, downbeatBars, sourceBar, c.offset > 1e-6, flats, tonic);
    nameChordLoops(named, songForm.sections);
    checkCancelled();
    this.emit('structure-progress', { clipId, stage: 'complete', frac: 1 });
    return { clipId, start: c.start, end, detail, transpose, flats, segments: segs, loops: named, model: 'chordmini', structure: songForm };
  }
  /** The mock's current chord preview, with the same selection and clock as the desktop. */
  chordAudition: null | { key: string; token?: number; mix: ChordAuditionArgs['mix']; once: boolean; segments: ChordSegment[] } = null;
  async chordsAudition(a: ChordAuditionArgs): Promise<ChordAuditionResult> {
    if ((a.token != null && this.stoppedChordTokens.has(a.token))
      || (a.replace && (a.token == null || this.chordAudition?.token !== a.token))) throw new Error('cancelled');
    const generation = ++this.previewGeneration, revision = this.revision;
    this.pendingChordToken = a.token;
    const an = await this.chordsAnalyze(a.clipId, a.detail ?? 'full', a.structure);
    if (generation !== this.previewGeneration) throw new Error('cancelled');
    if (revision !== this.revision) throw new Error('the project changed while preparing the chord audition; play it again');
    if (a.channel != null) {
      const ch = (this.p.channels ?? []).find(c => c.id === a.channel);
      if (!ch) throw new Error(`no channel ${a.channel}`);
      if (ch.kind === 'sample') throw new Error(`channel ${a.channel} plays a sample, not notes: pick a melodic channel`);
    }
    let from: number, to: number, segments: ChordSegment[];
    if (a.loop != null) {
      const l = an.loops[a.loop];
      if (!l) throw new Error(`the clip has ${an.loops.length} chord loops, there is no loop ${a.loop}`);
      const chord = a.chord == null ? null : l.chords[a.chord];
      if (a.chord != null && !chord) throw new Error(`there is no chord ${a.chord} in loop ${a.loop}`);
      from = l.start + (chord?.start ?? 0); to = l.start + (chord?.end ?? l.len);
      segments = (chord ? [chord] : l.chords).map(s => ({ ...s, start: s.start + l.start, end: s.end + l.start }));
    } else {
      if (a.chord != null) throw new Error('chord requires a loop index');
      from = Math.min(Math.max(a.from ?? an.start, an.start), an.end); to = Math.min(Math.max(a.to ?? an.end, from), an.end);
      segments = chordsIn(an.segments, from, to);
    }
    if (!(to > from)) throw new Error('the chord audition span is empty');
    if (!segments.length) throw new Error('no chords were detected in that part of the clip');
    const tempo = tempoClock(this.p.tempoPoints, this.p.bpm);
    const beats = to - from, secs = tempo.secondsAt(to) - tempo.secondsAt(from), once = a.once ?? a.chord != null;
    const key = [revision, a.clipId, from, to, an.detail, !!a.structure].join('|');
    const cur = this.chordAudition;
    const keep = !once && cur && !cur.once && cur.key === key && cur.token === a.token && this.preview;
    this.pendingChordToken = undefined;
    const id = this.chordAuditionId = generation >>> 0;
    this.chordAudition = { key, token: a.token, mix: a.mix, once, segments };
    if (!keep) this.preview = { t0: performance.now(), dur: once ? secs : Infinity, off: 0, chordLoopSecs: once ? undefined : secs };
    return { id, from, to, beats, secs };
  }
  private interruptChordAudition() {
    this.previewGeneration++;
    this.pendingChordToken = undefined;
    if (this.chordAudition) {
      this.chordAudition = null;
      this.preview = null;
    }
  }
  private replacePreview(preview: MockBackend['preview']) {
    this.interruptChordAudition();
    this.preview = preview;
  }
  async chordsToPattern(a: ChordsToPatternArgs): Promise<ChordsToPatternResult> {
    const an = await this.chordsAnalyze(a.clipId, a.detail ?? 'full', a.structure);
    let segs: ChordSegment[], start: number, end: number, clipLen: number | null = null;
    if (a.loop != null) {
      const l = an.loops[a.loop];
      if (!l) throw new Error(`the clip has ${an.loops.length} chord loops, there is no loop ${a.loop}`);
      segs = l.chords.map(s => ({ ...s, start: s.start + l.start, end: s.end + l.start }));
      // a loop read on detected downbeats is a hair off the grid: snap to a sixteenth, like the engine
      const len = Math.max(0.25, Math.round(l.len * 4) / 4);
      start = l.start; end = l.start + len;
      const spanEnd = l.spans.find(s => s[0] <= l.start + 1e-6 && l.start < s[1])?.[1] ?? l.start + l.len;
      clipLen = Math.max(1, Math.floor((spanEnd - l.start) / l.len + 1e-6)) * len;
    } else {
      const from = Math.min(Math.max(a.from ?? an.start, an.start), an.end), to = Math.min(Math.max(a.to ?? an.end, from), an.end);
      segs = chordsIn(an.segments, from, to);
      if (!segs.length) throw new Error('no chords were detected in that part of the clip');
      // the pattern starts on the bar of the first chord (the signature map's, like the engine)
      const sig = compiledSig(this.p.sigPoints);
      start = beatAtBar(sig, barAt(sig, segs[0].start));
      end = segs[segs.length - 1].end;
    }
    const src = this.p.sources.find(x => x.id === this.p.clips.find(c => c.id === a.clipId)?.ref)?.name ?? '';
    const made = this.putPatternUnderClip({
      clipId: a.clipId, channel: a.channel ?? null, name: src ? `Chords – ${src}` : 'Chords', color: '#e0a44a', start,
      end, clipLen, label: 'Send chords to piano roll',
    }, ch => {
      const notes: Note[] = [];
      let up: number[] | null = null;
      for (const s of segs) {
        const keys = voiceChord(s.root, s.quality, up);
        for (const k of keys) notes.push({ ch, step: (s.start - start) * 4, len: (s.end - s.start) * 4, p: k, v: 0.8, trig: false });
        up = keys.slice(1);
      }
      return notes;
    });
    return { ...made, chords: segs.length };
  }
  /** The engine's `put_pattern_under_clip` (app/src/chords_actions.rs): a pattern from bar beat `start` to at least `end`
   *  on `channel` (else a new Synkopa Keys piano), its clip on the first free track below the audio, one undo step. */
  private putPatternUnderClip(
    pl: { clipId: Id; channel: Id | null; name: string; color: string; start: number; end: number; clipLen?: number | null; label: string },
    notesFor: (ch: Id) => Note[],
  ): { patternId: Id; channelId: Id; newChannel: boolean; clipId: Id | null; track: number; start: number; revision: number } {
    const clip = this.p.clips.find(x => x.id === pl.clipId);
    if (!clip) throw new Error('the clip is gone');
    if (pl.channel != null && !(this.p.channels ?? []).some(ch => ch.id === pl.channel)) throw new Error(`no channel ${pl.channel}`);
    const prev = this.p, ops: Op[] = [];
    let next = this.p.nextId;
    let ch = pl.channel;
    if (ch == null) {
      ch = next++;
      ops.push({ op: 'putChannel', channel: { id: ch, name: KEYS_CATALOG.find(i => i.id === KEYS_DEFAULT_INSTRUMENT)?.name ?? 'Grand Piano', color: pl.color, kind: 'keys', keys: { instrument: KEYS_DEFAULT_INSTRUMENT, dynamics: KEYS_DYNAMICS.def }, vol: 0.7937, pan: 0, mute: false, solo: false, insert: null, root: 60 } });
    }
    const start = pl.start;
    // whole bars of the signature where the pattern lands; the pattern keeps that grid
    let bar = barBeatsAt(compiledSig(this.p.sigPoints), start);
    // a loop over bars of mixed lengths is not whole bars of its first: the pattern takes the loop as its bar, so
    // its clip repeats it exactly (the engine's `put_pattern_under_clip`)
    const exact = pl.end - start;
    if (pl.clipLen != null && Math.abs(Math.round(exact / bar) * bar - exact) > 1e-6 && Math.abs(exact * 4 - Math.round(exact * 4)) < 1e-9) bar = exact;
    const len = Math.max(1, Math.ceil((pl.end - start) / bar - 1e-6)) * bar;
    const taken = (n: string) => this.p.patterns.some(p => p.name === n);
    let name = pl.name;
    for (let k = 2; taken(name); k++) name = `${pl.name} ${k}`;
    const patternId = next++;
    ops.push({ op: 'putPattern', pattern: { id: patternId, name, color: pl.color, len, minLen: bar, ...(Math.abs(bar - 4) > 1e-9 ? { bar } : {}), notes: notesFor(ch) } });
    const nt = this.p.tracks.length;
    const clipLen = Math.max(len, pl.clipLen ?? len);
    const free = (t: number) => !this.p.clips.some(x => x.track === t && x.start < start + clipLen && x.start + x.len > start);
    const order = [...Array.from({ length: Math.max(0, nt - clip.track - 1) }, (_, i) => clip.track + 1 + i), ...Array.from({ length: Math.min(clip.track + 1, nt) }, (_, i) => i)];
    const track = order.find(free) ?? Math.max(0, nt - 1);
    const clipId = next++;
    if (nt > 0) ops.push({ op: 'putClips', clips: [newClip(clipId, track, start, clipLen, 'pat', patternId)] });
    try { this.p = applyAll(this.p, ops); } catch (e) { this.p = prev; throw e; }
    this.p.nextId = Math.max(this.p.nextId, next);
    // the engine commits this through `apply_with_library_labeled` with the same label
    this.pushUndo(prev, pl.label); this.changed();
    return { patternId, channelId: ch, newChannel: pl.channel == null, clipId: nt > 0 ? clipId : null, track, start, revision: this.revision };
  }
  /** The engine's `audio_to_midi` (app/src/audio_midi_actions.rs) on the mock's synthetic vocal: the clip's notes
   *  (its own edited notes when it has some) through the same conversion (`lib/audioMidi.ts`). */
  async audioToMidi(a: AudioToMidiArgs): Promise<AudioToMidiResult> {
    for (const k of ['low', 'high'] as const) {
      const x = a[k];
      if (x != null && (x < 0 || x > 127)) throw new Error(`BAD_ARGS: \`${k}\` must be a MIDI key 0–127`);
    }
    if (a.low != null && a.high != null && a.low > a.high) throw new Error('BAD_ARGS: `low` is above `high`');
    if (a.channel != null && !(this.p.channels ?? []).some(ch => ch.id === a.channel)) throw new Error(`no channel ${a.channel}`);
    const an = await this.pitchAnalyze(a.clipId);
    const c = this.p.clips.find(x => x.id === a.clipId)!;
    const spb = 60 / this.p.bpm, st = c.stretch ?? 1;
    const region: [number, number] = [c.offset * spb / st, (c.offset + c.len) * spb / st];
    const beatOf = (t: number) => c.start + t * st / spb - c.offset;
    const median = (f0: number, f1: number) => {
      const v = an.curve.slice(f0, f1).filter((x): x is number => x != null).sort((x, y) => x - y);
      return v.length ? v[v.length >> 1] : null;
    };
    // the keys the Playlist plays (the engine adds the same shift)
    const transpose = Math.round((c.pitch ?? 0) + (c.resample ? -12 * Math.log2(Math.max(0.25, st)) : 0));
    const own = c.tune?.notes?.length ? c.tune.notes : null;
    const spans = own ?? an.notes.map(n => ({ start: n.start, end: n.end, shift: 0, gain: 0 }));
    const heard: HeardNote[] = spans.flatMap(n => {
      const f0 = Math.floor(n.start * an.rate), f1 = Math.min(an.levels.length, Math.ceil(n.end * an.rate));
      const m = median(f0, f1); if (m == null) return [];
      const lv = an.levels.slice(f0, f1).reduce((s, x) => s + x, 0) / Math.max(1, f1 - f0);
      return [{ start: n.start, end: n.end, pitch: m + (n.shift ?? 0) / 100 + transpose, level: lv * dbg(n.gain ?? 0) }];
    });
    const o: MelodyOptions = {
      shortest: clamp(a.shortest ?? MELODY_DEFAULTS.shortest, 0, 2), quantize: clamp(a.quantize ?? 0, 0, 16),
      velocity: a.velocity == null ? null : clamp(a.velocity, 0, 1), low: a.low ?? null, high: a.high ?? null,
    };
    const notes = melodyNotes(heard, region, beatOf, o);
    const keys = heard.filter(n => n.end > region[0] && n.start < region[1]).map(n => clamp(Math.round(n.pitch), 0, 127)).sort((x, y) => x - y);
    const q = (p: number) => keys[Math.round((keys.length - 1) * p)];
    // the bar of the signature map that holds the first note (7/8's second bar opens at beat 3.5)
    const sig = compiledSig(this.p.sigPoints);
    const bar = notes.length ? beatAtBar(sig, barAt(sig, notes[0].step / 4)) * 4 : 0;
    const end = notes.reduce((m, n) => Math.max(m, n.step + n.len), bar);
    const res: AudioToMidiResult = {
      clipId: a.clipId, count: notes.length, notes: notes.map(n => ({ ...n, step: Math.round((n.step - bar) * 1000) / 1000 })), start: bar / 4,
      takeRange: keys.length ? [q(0.05), q(0.95)] : null,
      low: notes.length ? Math.min(...notes.map(n => n.p)) : null, high: notes.length ? Math.max(...notes.map(n => n.p)) : null,
      backend: this.f0Backend, noteBackend: this.noteBackend, edited: !!own,
    };
    if (a.preview) return res;
    if (!notes.length) throw new Error('no notes were found in the part of the clip the Playlist plays');
    const src = this.p.sources.find(x => x.id === c.ref)?.name ?? '';
    const made = this.putPatternUnderClip(
      { clipId: a.clipId, channel: a.channel ?? null, name: src ? `Melody – ${src}` : 'Melody', color: '#4f8ef7', start: bar / 4, end: end / 4, label: 'Convert melody to MIDI' },
      ch => res.notes.map(n => ({ ch, step: n.step, len: n.len, p: n.p, v: n.v, trig: false })),
    );
    return { ...res, patternId: made.patternId, channelId: made.channelId, newChannel: made.newChannel, patternClipId: made.clipId, track: made.track, revision: made.revision };
  }
  /** Same contract as the engine's `auto_vocal_plan`, with fixed measurements of a typical take
   *  (the real calibration renders the audio; the mock has no audio to render). */
  async autoVocalPlan(a: { clipId: Id; beatClipId?: Id; style?: AutoVocalStyle; bakeRider?: boolean }): Promise<AutoVocalPlan> {
    await delay(300);
    const c = this.p.clips.find(x => x.id === a.clipId);
    if (!c) throw new Error('no such clip');
    if (c.kind !== 'audio') throw new Error('only audio clips have pitch');
    const style = a.style ?? 'natural';
    const music = a.beatClipId != null ? await this.musicAnalyze({ clipId: a.beatClipId }) : await this.musicAnalyze();
    const cat = mockCatalog();
    const params = (t: AnyBuiltinKind, kv: Record<string, number>) =>
      ({ ...Object.fromEntries(cat.types[t]!.params.map(d => [d.id, d.def])), ...kv });
    const hard = style === 'hard';
    const key = music.key;
    const names = ['C', 'C#', 'D', 'D#', 'E', 'F', 'F#', 'G', 'G#', 'A', 'A#', 'B'];
    const keyName = key ? `${names[key.root]} ${key.minor ? 'minor' : 'major'}` : '';
    const tune = key
      ? params('tune', { key: key.root, scale: key.minor ? 2 : 1, retune: hard ? 0 : 20, humanize: 0, flex: 0, vibrato: hard ? 20 : 60 })
      : params('tune', {});
    const chain: AutoVocalPlan['chain'] = [
      { type: 'tune', params: tune, mix: 1, enabled: !!key, note: key ? `${keyName} from the beat (confidence ${key.confidence.toFixed(2)})` : 'no key detected in the beat: pitch correction left off' },
      { type: 'rider', params: params('rider', { amount: 50, phrase: 20, up: 5, down: 6, speed: hard ? 1 : 0, auto: 0, target: -24, floor: -70, gate: -48, look: 1, out: 0 }), mix: 1, enabled: true, note: 'target -24.0 dB, noise floor -70.0 dB; gain p5/p50/p95 -2.1/0.3/2.4 dB' },
      { type: 'fet', params: params('fet', { input: 12, output: -12, ratio: 0, attack: 800, release: 60, mix: 100 }), mix: 1, enabled: true, note: 'fast 4:1 peak stage, 4.8 dB on the loudest 1 %' },
      { type: 'comp', params: params('comp', { thr: -32, ratio: 2.5, att: 10, rel: 250, gain: 0, det: 1 }), mix: 1, enabled: true, note: 'slow 2.5:1 stage, 4.1 dB mean reduction' },
      { type: 'deess', params: params('deess', { thr: -9, range: 12, freq: 5000, mode: 0, look: 5, listen: 0, detect: 1 }), mix: 1, enabled: true, note: 'sibilance -4.0 → -5.1 dB (pro median -6.0)' },
      { type: 'reverb', params: params('reverb', { size: 1.2, pre: 30, lo: 300, hi: 7000, width: 100, mix: MOCK_REVERB_MIX, tone: 0, space: 0, duck: 0, bass: 1 }), mix: 1, enabled: true, note: 'small plate, T60 1.2 s, -18 dB send' },
      { type: 'limit', params: params('limit', { gain: 0, ceil: -1, rel: 80, auto: 0, look: 5, link: 100, out: 0 }), mix: 1, enabled: true, note: 'true-peak ceiling -1 dBTP' },
    ];
    const ri = chain.findIndex(p => p.type === 'rider');
    const riderBake = a.bakeRider ? chain.splice(ri, 1)[0] : null;
    return {
      version: 1, style, riderBake,
      analysis: {
        durationS: c.len * 60 / this.p.bpm, sampleRate: 48000, peakDbfs: -3.2, truePeakDbtp: -3.0, lufs: -21.5,
        wordLevelDb: -24, noiseFloorDb: -70, sungShare: 0.62, sibilanceDb: -4,
        key: key ? { root: key.root, minor: key.minor, name: keyName, confidence: key.confidence } : null,
        scaleShare: key ? 0.86 : null, pitchOffCents: key ? 18 : null, beatLufs: a.beatClipId != null ? -11 : null,
      },
      chain,
      trackGainDb: a.beatClipId != null ? 6.4 : null,
      stages: { riderGainDb: [-2.1, 0.3, 2.4], fetP99GrDb: [4.8, 4.8], compMeanGrDb: [4.1, 4.1], sibilanceAfterDb: [-5.1, -5.1], iqr400Db: [5.6, 2.3], lufsAfter: -23.6, truePeakAfterDbtp: -6.2 },
      warnings: [],
    };
  }
  private liveAudition(): Record<string, Id> {
    const out: Record<string, Id> = {};
    for (const [k, t] of Object.entries(this.audition)) if (this.p.comps?.some(c => String(c.id) === k && c.takes.some(x => x.id === t))) out[k] = t;
    return out;
  }
  async compAudition(compId: Id, takeId: Id | null) {
    const cp = this.p.comps?.find(c => c.id === compId);
    if (!cp) throw new Error('no comp ' + compId);
    if (takeId != null && !cp.takes.some(t => t.id === takeId)) throw new Error(`comp ${compId} has no take ${takeId}`);
    if (takeId == null) delete this.audition[compId]; else this.audition[compId] = takeId;
    this.emit('state', this.dto());
  }
  private variationModels = new Set(['Turbo']);
  async variationChoices() {
    return {ready: true, devices: ['CPU'], models: ['Turbo','Base','XL Turbo','XL Base'].map(name => ({
      name, id: 'acestep-v15-' + name.toLowerCase().replace(' ','-') + '-Q4_K_M.gguf',
      bytes: name.startsWith('XL') ? 2989922688 : 1445710272, installed: this.variationModels.has(name),
    }))};
  }
  private variationDownload: { stop: boolean } | null = null;
  /** Streams in ten steps like the engine's chunked fetch, so the progress bar and Cancel are exercised. */
  async downloadVariationModel(id: string, progress?: (done: number, total: number) => void) {
    const model = (await this.variationChoices()).models.find(m => m.id === id);
    if (!model) throw new Error('Unknown variation model.');
    if (this.variationDownload) throw new Error('A model download is already running.');
    const job = this.variationDownload = { stop: false };
    try {
      for (let i = 0; i <= 10; i++) {
        if (job.stop) throw new Error('download cancelled');
        progress?.(Math.round(model.bytes * i / 10), model.bytes);
        if (i < 10) await delay(60);
      }
      this.variationModels.add(model.name);
    } finally { this.variationDownload = null; }
  }
  async cancelVariationDownload() { if (this.variationDownload) this.variationDownload.stop = true; }
  // ---------- AI variations (app/src/sketchpad.rs `vary_*`, engine/variation.rs) ----------
  private vary: { session: string; clip: Clip; content: string; from: number; to: number; epoch: number; takes: number; busy: { stop: boolean } | null; insert?: Id | null } | null = null;
  /** engine/variation.rs `Content` and the tempo map: what the clip plays, as it was rendered. */
  private varyContent(c: Clip) {
    const pat = c.kind === 'pat' ? this.p.patterns.find(x => x.id === c.ref) : undefined;
    const channels = pat ? (this.p.channels ?? []).filter(ch => pat.notes.some(n => n.ch === ch.id)) : [];
    const comp = c.kind === 'comp' ? this.p.comps?.find(x => x.id === c.ref) : undefined;
    const files = (comp ? comp.takes.map(t => t.ref) : c.kind === 'audio' ? [c.ref] : []).map(id => this.p.sources.find(x => x.id === id)?.path);
    return JSON.stringify([this.p.bpm, this.p.tempoPoints ?? [], pat, channels, comp, files]);
  }
  private varyPeaks(seed: number) { return Array.from({ length: 240 }, (_, i) => 0.25 + 0.6 * Math.abs(Math.sin(i * 0.21 + seed))); }
  private varyCurrent(id: string) {
    const v = this.vary;
    if (!v || v.session !== id) throw new Error('Choose a clip range first.');
    return v;
  }
  async sketchVarySource(id: string, clipId: Id, from: number, to: number) {
    if (this.vary?.session === id && this.vary.busy) throw new Error('A render is already running.');
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c) throw new Error('Clip no longer exists.');
    if (c.kind === 'auto') throw new Error('Select an audio, comp or pattern clip.');
    if (!Number.isFinite(from) || !Number.isFinite(to) || from < c.start - 1e-8 || to > c.start + c.len + 1e-8 || from >= to) throw new Error('Select a range inside the clip.');
    from = Math.max(from, c.start); to = Math.min(to, c.start + c.len);
    const clock = tempoClock(this.p.tempoPoints, this.p.bpm), duration = clock.secondsAt(to) - clock.secondsAt(from);
    if (duration < 0.1 || duration > 60) throw new Error('Select between 0.1 and 60 seconds inside the clip.');
    // engine: one destination insert renders before it; a pattern spread over several goes to the master
    let insert = c.kind === 'pat' ? undefined : c.insert;
    if (c.kind === 'pat') {
      const pat = this.p.patterns.find(x => x.id === c.ref);
      const own = c.insert ?? this.p.tracks[c.track]?.insert ?? 0;
      const dests = [...new Set((this.p.channels ?? []).filter(ch => pat?.notes.some(n => n.ch === ch.id)).map(ch => (ch.insert != null && this.p.inserts.some(m => m.id === ch.insert) ? ch.insert : own)))]; // a deleted insert falls back, like clip_sources
      insert = dests.length > 1 ? 0 : dests[0] !== undefined && dests[0] !== own ? dests[0] : c.insert;
    }
    const busy = { stop: false };
    const v = this.vary = { session: id, clip: structuredClone(c), content: this.varyContent(c), from, to, epoch: this.replacedAt, takes: 0, busy: busy as { stop: boolean } | null, insert };
    await delay(120);
    v.busy = null;
    if (busy.stop) { if (this.vary === v) this.vary = null; throw new Error('Cancelled.'); }
    return { peaks: this.varyPeaks(0), takes: 0 };
  }
  async sketchVary(id: string, _direction: string, options = { model: '', device: '' }) {
    const v = this.varyCurrent(id);
    if (v.busy) throw new Error('A render is already running.');
    if (v.takes >= 16) throw new Error('All 16 take slots are used.');
    if (options.device && options.device !== 'CPU') throw new Error(`Device ${options.device} is unavailable. Select Auto or another device.`);
    const busy = v.busy = { stop: false };
    await delay(350);
    v.busy = null;
    if (busy.stop) throw new Error('Cancelled.');
    if (this.vary !== v) throw new Error('The range changed during generation.');
    const index = ++v.takes;
    return { index, peaks: this.varyPeaks(index) };
  }
  async sketchVaryAudition(id: string, index: number | null) {
    if (index == null) return;
    const v = this.varyCurrent(id);
    if (index > v.takes) throw new Error('Unknown take');
  }
  async sketchVaryReplace(id: string, index: number) {
    const v = this.varyCurrent(id);
    if (index === 0) throw new Error('Choose a variation.');
    if (index > v.takes) throw new Error('Unknown take');
    const cur = this.p.clips.find(x => x.id === v.clip.id);
    // like the engine: takes of a changed clip are dropped; any other failure keeps them
    this.vary = null;
    if (this.replacedAt !== v.epoch || !cur || JSON.stringify(cur) !== JSON.stringify(v.clip) || this.varyContent(cur) !== v.content) throw new Error(VARY_CLIP_CHANGED);
    const prev = structuredClone(this.p), c = v.clip, { from, to } = v;
    const baseName = (c.kind === 'pat' ? this.p.patterns.find(x => x.id === c.ref)?.name : c.kind === 'comp' ? this.p.comps?.find(x => x.id === c.ref)?.name : this.srcMeta.get(c.ref)?.name) ?? 'Render';
    const color = (c.kind === 'pat' ? this.p.patterns.find(x => x.id === c.ref)?.color : this.srcMeta.get(c.ref)?.color) ?? '#47b8a8';
    const clock = tempoClock(this.p.tempoPoints, this.p.bpm), name = baseName + ' variation';
    const source = this.p.nextId++;
    const meta: MockSource = { id: source, name, color, path: 'C:\\Users\\michal\\Music\\' + name + '.wav', dur: clock.secondsAt(to) - clock.secondsAt(from), sr: 48000, ch: 2, peakDb: -3, seed: source };
    this.srcMeta.set(source, meta); this.p.sources.push(strip(meta));
    const crop = (x: Clip, a: number, b: number): Clip => {
      const s0 = Math.max(a, x.start), e0 = Math.min(b, x.start + x.len), r = { ...x, start: s0, len: e0 - s0 };
      if (s0 > x.start) { r.offset = x.offset + (s0 - x.start); r.fadeIn = 0; }
      if (e0 < x.start + x.len) r.fadeOut = 0;
      return r;
    };
    const SEAM = 0.003, end = c.start + c.len, parts: Clip[] = [];
    if (c.start < from - 1e-6) parts.push({ ...crop(c, c.start, from), fadeOut: SEAM });
    if (end > to + 1e-6) parts.push({ ...crop(c, to, end), fadeIn: SEAM });
    this.p.clips = this.p.clips.filter(x => x.id !== c.id);
    parts.forEach((x, i) => {
      if (!i) { this.p.clips.push(x); return; }
      // the part after the range gets a copy of the clip's gain/pan automation and its clips
      const id = this.p.nextId++;
      this.p.clips.push({ ...x, id });
      for (const a of (this.p.automations ?? []).filter(a => (a.target.kind === 'clipGain' || a.target.kind === 'clipPan') && a.target.id === c.id)) {
        const copy: Automation = { ...structuredClone(a), id: this.p.nextId++, target: { kind: a.target.kind as 'clipGain' | 'clipPan', id } };
        for (const ac of this.p.clips.filter(y => y.kind === 'auto' && y.ref === a.id)) this.p.clips.push({ ...ac, id: this.p.nextId++, ref: copy.id });
        this.p.automations!.push(copy);
      }
    });
    const clipId = this.p.nextId++;
    this.p.clips.push({ ...newClip(clipId, c.track, from, to - from, 'audio', source), muted: c.muted,
      fadeIn: from > c.start + 1e-6 ? SEAM : 0, fadeOut: to < end - 1e-6 ? SEAM : 0, ...(v.insert !== undefined ? { insert: v.insert } : {}) });
    this.pushUndo(prev); this.changed();
    return { clipId, revision: this.revision };
  }
  async flattenComp(clipId: Id) {
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c || c.kind !== 'comp') throw new Error('only comp clips can be flattened');
    const cp = this.p.comps?.find(x => x.id === c.ref); if (!cp) throw new Error("the clip's comp is missing");
    const spb = this.spb(), n = Math.round(c.len * spb * 100), out = new Float32Array(n * 2);
    const pk = new Map<Id, Float32Array>();
    for (const t of cp.takes) pk.set(t.id, await this.sourcePeaks(t.ref));
    for (let i = 0; i < n; i++) {
      const cb = c.offset + i / 100 / spb;
      const r = cp.regions.find(x => cb >= x.from && cb < x.to); if (!r) continue;
      const t = cp.takes.find(x => x.id === r.take)!, src = pk.get(t.id)!;
      if (cb >= takeEnd(t)) continue;
      const j = Math.floor((cb - t.start + t.offset) * spb * 100);
      if (j >= 0 && j * 2 + 1 < src.length) { out[2 * i] = src[2 * j]; out[2 * i + 1] = src[2 * j + 1]; }
    }
    const prev = structuredClone(this.p), id = this.p.nextId++;
    const src: MockSource = { id, name: cp.name + ' (flat)', color: '#e05263', path: 'recordings/' + cp.name + ' flat.wav', dur: n / 100, sr: 48000, ch: 1, peakDb: -3, seed: id };
    this.srcMeta.set(id, src); this.recPeaks.set(id, out); this.p.sources.push(strip(src));
    Object.assign(this.p.clips.find(x => x.id === clipId)!, { kind: 'audio', ref: id, offset: 0, norm: false, rev: false, tune: null });
    if (!this.p.clips.some(x => x.kind === 'comp' && x.ref === cp.id)) { this.p.comps = this.p.comps!.filter(x => x.id !== cp.id); delete this.audition[cp.id]; }
    this.pushUndo(prev); this.changed();
    return { sourceId: id };
  }
  /** The mock has no audio to render: the clip moves to a copy of its region (clip gain applied), as one undo step. */
  async bakeRider(a: { clipId: Id; params: Record<string, number> }) {
    await delay(200);
    const c = this.p.clips.find(x => x.id === a.clipId);
    if (!c || c.kind !== 'audio') throw new Error('only audio clips can be baked');
    const s = this.srcMeta.get(c.ref); if (!s) throw new Error('audio not loaded');
    const prev = structuredClone(this.p), id = this.p.nextId++;
    // the source region (source seconds); a time-stretched clip bakes its stretched audio (engine `bake_rider`)
    const st = c.stretch ?? 1, keep = st !== 1 && !c.resample;
    const spb = this.spb(), a0 = c.offset * spb / st, dur = Math.max(0, Math.min(s.dur, (c.offset + c.len) * spb / st) - a0);
    const src: MockSource = { ...s, id, name: s.name + ' (rider)', path: s.path.replace(/\.wav$/i, '') + ' rider.wav', dur: keep ? dur * st : dur, trimFrom: undefined };
    this.srcMeta.set(id, src);
    const pk = await this.sourcePeaks(c.ref, c.norm, c.rev);
    const g = dbg(c.gain);
    let baked = pk.slice(Math.floor(a0 * 100) * 2, Math.ceil((a0 + dur) * 100) * 2).map(v => v * g);
    if (keep) {
      const n = Math.round(baked.length / 2 * st), out = new Float32Array(n * 2);
      for (let i = 0; i < n; i++) { const j = Math.min(baked.length / 2 - 1, Math.floor(i / st)); out[2 * i] = baked[2 * j]; out[2 * i + 1] = baked[2 * j + 1]; }
      baked = out;
    }
    this.recPeaks.set(id, baked);
    this.p.sources.push(strip(src));
    Object.assign(c, { ref: id, offset: 0, gain: 0, norm: false, rev: false, tune: null });
    if (keep) { delete c.stretch; delete c.resample; }
    this.pushUndo(prev); this.changed();
    return { sourceId: id, clipId: c.id };
  }
  /** The engine's whole journey (app/src/actions.rs `auto_vocal`) on the mock's own pieces:
   *  the insert is checked first, then the plan, the bake unless the source was baked before,
   *  and the chain as ops (same-kind effects replaced, an EQ in front stays, the level
   *  suggestion folded into the limiter's gain). The chain is one undo step named `label`. */
  /** The demo bank is downloadable, not installed: a fresh mock starts with
   *  an empty library, and installing flips the flags like the engine does. */
  private demoVoiceInstalled = false;
  private demoG2pInstalled = false;

  async voiceBanks(): Promise<VoiceBanksResult> {
    await delay(30);
    return {
      banks: this.demoVoiceInstalled ? [{ name: 'Demo voice' }] : [],
      downloads: [
        {
          name: 'Demo voice', bytes: 451_343_533,
          licenceNote: 'Works made with the demo voice may be used commercially; credit the singer.',
          licenceUrl: 'https://example.com/demo-voice', attribution: 'Vocal: Demo voice',
          installed: this.demoVoiceInstalled,
        },
      ],
      g2p: { installed: this.demoG2pInstalled, error: null },
    };
  }

  /** The engine's `voice_bank_install` on the mock: the download is a delay
   *  and the bank is already installed, so this resolves after the wait. */
  async voiceBankInstall(name: string): Promise<{ name: string; dir: string; licenceNote: string; licenceUrl: string; attribution: string; g2p: string | null }> {
    await delay(1800); // the download, slowed so the progress bar reads in the demo
    const d = (await this.voiceBanks()).downloads.find(x => x.name === name);
    if (!d) throw new Error(`no downloadable voicebank named ${name}`);
    this.demoVoiceInstalled = true;
    this.demoG2pInstalled = true; // the pack comes along when missing, like the engine's install
    return { name: d.name, dir: `Voicebanks/${d.name}`, licenceNote: d.licenceNote, licenceUrl: d.licenceUrl, attribution: d.attribution, g2p: 'G2P/g2p-arpabet-plus' };
  }

  async voiceG2pInstall(): Promise<{ dir: string }> {
    await delay(200);
    this.demoG2pInstalled = true;
    return { dir: 'G2P/g2p-arpabet-plus' };
  }

  /** The engine's `render_voice` on the mock's own pieces: the sung line's rules
   *  (app/src/actions.rs `voice_span_notes`), a synthesized phrase standing in for the
   *  seconds of ONNX, and the clip swapped `pattern → audio` with the notes on their
   *  grid positions (the pattern stays). */
  async renderVoice(a: { clipId: Id; bank?: string; language?: string; ifRevision?: Id }): Promise<RenderVoiceResult> {
    // the guard arms like the engine's: refuse before the render, and again
    // before the swap when the project moved during it
    const rev = this.revision;
    if (a.ifRevision != null && a.ifRevision !== rev) throw new Error(`REVISION_CONFLICT: the project is at revision ${rev}, not ${a.ifRevision}`);
    const c = this.p.clips.find(x => x.id === a.clipId);
    if (!c) throw new Error('no such clip');
    if (c.kind !== 'pat') throw new Error('only pattern clips can be baked to voice');
    if (c.muted) throw new Error('the clip is muted');
    const pt = this.p.patterns.find(x => x.id === c.ref);
    if (!pt) throw new Error("the clip's pattern is gone");
    // the engine refuses to sing without a bank: the demo starts with none
    if (!this.demoVoiceInstalled) throw new Error('no voicebank is installed — install one in the Library first');
    let warnings: string[] = [];
    const stepBeat = (n: { step: number }) => n.step / 4;
    const line = pt.notes.filter(n => !n.slide && stepBeat(n) >= c.offset - 1e-6 && stepBeat(n) < c.offset + c.len - 1e-6);
    line.sort((x, y) => x.step - y.step || (x.p ?? 0) - (y.p ?? 0));
    const top: typeof line = [];
    for (let i = 0; i < line.length;) {
      let j = i;
      while (j < line.length && line[j].step === line[i].step) j++;
      const group = line.slice(i, j);
      if (group.length > 1) warnings.push(`a chord at step ${line[i].step} sings only its top note`);
      top.push(group.reduce((best, n) => ((n.p ?? 0) > (best.p ?? 0) ? n : best)));
      i = j;
    }
    const first = top.findIndex(n => n.lyric != null);
    if (first < 0) throw new Error('the clip has no lyrics to sing (type syllables on its notes in the Piano roll first)');
    const phrase = top.slice(first);
    if (phrase[0].lyric === '-') throw new Error("the clip's first sung note is a rest");
    // the engine refuses MIDI key 0 (its melody input reads 0 as a rest)
    if (phrase.some(n => n.lyric !== '-' && n.lyric !== 'br' && (n.p ?? 60) <= 0))
      throw new Error('a note at MIDI key 0 cannot be sung (that value is a rest)');
    await delay(600);
    const headS = 0.093;
    // the same spans the engine sings (voice_span_notes) — timed through the
    // tempo map, not the base BPM: overlaps truncate at the next note's start,
    // gaps hold as rests, drawn lengths pass through
    const tempo = tempoClock(this.p.tempoPoints, this.p.bpm);
    const clipBeat = (step: number) => c.start + step / 4 - c.offset;
    const sung: { midi: number; lyric: string; durS: number }[] = [];
    for (let i = 0; i < phrase.length; i++) {
      const n = phrase[i];
      const startB = clipBeat(n.step), drawnEndB = clipBeat(n.step + n.len);
      if (i > 0) {
        const prevEndB = clipBeat(phrase[i - 1].step + phrase[i - 1].len);
        if (startB - prevEndB > 1e-9) {
          const gap = tempo.secondsAt(startB) - tempo.secondsAt(prevEndB);
          if (gap > 0) sung.push({ midi: 0, lyric: '-', durS: gap });
        }
      }
      const nextStartB = i + 1 < phrase.length ? clipBeat(phrase[i + 1].step) : null;
      const endB = nextStartB == null ? drawnEndB : Math.min(nextStartB, drawnEndB);
      const durS = tempo.secondsAt(endB) - tempo.secondsAt(startB);
      if (durS <= 0) {
        warnings.push(`a note at step ${n.step} has no audible length and is skipped`);
        continue;
      }
      sung.push({ midi: (n.p ?? 60) + (n.fine ?? 0) / 100, lyric: n.muted ? '-' : n.lyric ?? '', durS });
    }
    if (phrase.some(n => n.p == null)) warnings.push('notes without a key sing at C4');
    const audioLen = headS + sung.reduce((s, n) => s + n.durS, 0) + 0.09;
    // the guard fires BEFORE any mutation: a rejected bake must not consume an
    // id or insert a source (a guarded call refuses when the project moved
    // during the render; an unguarded one refuses when it moved at all, so it
    // cannot return success with an orphan source after an intervening edit)
    if (this.revision !== (a.ifRevision ?? rev)) throw new Error(`REVISION_CONFLICT: the project moved while the voice was rendering (revision ${this.revision}, not ${a.ifRevision ?? rev})`);
    const prev = structuredClone(this.p), id = this.p.nextId++;
    const src: MockSource = { id, name: pt.name + ' (voice)', color: '#b07fe0', path: `voice-bakes/bake-${id}.wav`, dur: audioLen, sr: 44100, ch: 2, peakDb: -8, seed: id };
    this.srcMeta.set(id, src);
    this.recPeaks.set(id, voicePeaks(sung, headS));
    this.p.sources.push(strip(src));
    // the placement goes through the tempo map too, and a lead reaching past
    // beat 0 trims into the clip's source offset (bake_voice's clamp) instead
    // of a negative visible start
    const firstSec = tempo.secondsAt(clipBeat(phrase[0].step));
    const audioStartSec = firstSec - headS;
    const startBeat = audioStartSec < 0 ? audioStartSec * (bpmAt(this.p.tempoPoints, this.p.bpm, 0) / 60) : tempo.beatAt(audioStartSec);
    const offset = Math.max(0, -startBeat);
    const endBeat = tempo.beatAt(audioStartSec + audioLen);
    Object.assign(c, { kind: 'audio' as const, ref: id, start: Math.max(0, startBeat), len: endBeat - startBeat - offset, offset });
    this.pushUndo(prev);
    this.changed();
    return { clipId: c.id, sourceId: id, revision: this.revision, bank: a.bank ?? 'Demo voice', warnings };
  }

  async autoVocal(
    a: { clipId: Id; beatClipId?: Id; style?: AutoVocalStyle; noBake?: boolean; label?: string },
    onStage?: (stage: string) => void,
  ): Promise<AutoVocalResult> {
    const c = this.p.clips.find(x => x.id === a.clipId);
    if (!c) throw new Error('no such clip');
    const ins = this.p.tracks[c.track]?.insert ?? 0;
    if (!ins) throw new Error('the clip plays on the master insert; route its track to its own mixer insert first');
    const m = this.p.inserts.find(x => x.id === ins);
    if (!m) throw new Error('no insert ' + ins);
    onStage?.('plan');
    const plan = await this.autoVocalPlan({ clipId: a.clipId, beatClipId: a.beatClipId, style: a.style, bakeRider: !a.noBake });
    let baked: { sourceId: Id; clipId: Id } | null = null;
    const src = this.srcMeta.get(c.ref);
    if (plan.riderBake && src && !src.name.endsWith(' (rider)')) {
      onStage?.('bake');
      baked = await this.bakeRider({ clipId: a.clipId, params: plan.riderBake.params });
    }
    onStage?.('chain');
    const types = new Set<string>(plan.chain.map(s => s.type));
    types.add('rider'); // an old live rider would ride the vocal a second time
    const ops: Op[] = m.fx.filter(f => types.has(f.type)).map(f => ({ op: 'removeFx', fxId: f.id }) as Op);
    // the plan leaves the vocal far under the limiter: the level suggestion folds into its gain
    const makeup = Math.round(clamp(plan.trackGainDb ?? -18 - plan.stages.lufsAfter, 0, 24) * 10) / 10;
    const fxIds: Id[] = [];
    for (const s of plan.chain) {
      const f = newFx(this.cat, this.p.nextId++, s.type, this.p.bpm);
      f.params = { ...f.params, ...s.params };
      f.mix = s.mix;
      f.preset = null;
      f.bypass = !s.enabled;
      if (s.type === 'limit') f.params.gain = clamp((f.params.gain ?? 0) + makeup, 0, 24);
      ops.push({ op: 'putFx', insertId: ins, fx: f } as Op);
      fxIds.push(f.id);
    }
    const { revision } = await this.applyOps(ops, { label: a.label });
    return {
      revision, clipId: a.clipId, insertId: ins, style: plan.style, riderBaked: baked, fxIds,
      fxCount: plan.chain.filter(s => s.enabled).length,
      trackGainDb: plan.trackGainDb, warnings: plan.warnings, key: plan.analysis.key?.name ?? null, spread: plan.stages.iqr400Db,
    };
  }
  private listenCancel = false;
  /** The engine's `master_listen` (app/src/actions.rs, mastering.rs) on the mock's pieces: the same
   *  refusals, progress 0..1, the same parameters set (tone, glue, punch, bass mono, clip, loudness; ceiling,
   *  crossovers, width and level match kept) and a report — from fixed measurements of a typical
   *  unmastered mix (−18.4 LUFS, a little boomy and dull), as the mock has no audio to render. */
  async masterListen(a: { fxId: Id; target?: number; label?: string }, onProgress?: (p: number) => void): Promise<MasterListenResult> {
    const m = this.p.inserts.find(x => x.fx.some(f => f.id === a.fxId));
    const f = m?.fx.find(x => x.id === a.fxId);
    if (!m || !f) throw new Error(`no effect ${a.fxId}`);
    if (f.type !== 'master') throw new Error(`effect ${a.fxId} is not a Master`);
    if (this.songEnd() <= 0 || !this.p.clips.length) throw new Error('the song is empty: there is nothing to listen to');
    if (a.target != null && (a.target < 0 || a.target >= MASTER_TARGETS.length)) throw new Error(`\`target\` is 0..${MASTER_TARGETS.length - 1}`);
    const base = this.revision;
    this.listenCancel = false;
    for (const p of [0.1, 0.4, 0.6, 0.8, 1]) {
      await new Promise(r => setTimeout(r, 40));
      if (this.listenCancel) throw new Error('cancelled');
      onProgress?.(p);
    }
    const target = a.target ?? Math.round(f.params.target ?? 1);
    const asked = MASTER_TARGETS[target];
    // the engine's clean-loudness guard: this typical mix peaks 16.3 dB over its loudness
    const cut = 16.3 - ((f.params.ceil ?? -1) - asked), guarded = cut > 7.5;
    const goal = Math.round((guarded ? asked - (cut - 7.5) : asked) * 10) / 10;
    const balance = THIRDS.map(fq => Math.round(((fq >= 125 && fq <= 315 ? 3.6 : 0) + (fq >= 8000 ? -4.2 : 0) + (fq < 40 ? -6 : 0)) * 10) / 10);
    // the engine's clipper rule: it takes the peak reduction beyond 4 dB, 6 % per dB, at most 35 %
    const clip = Math.min(35, Math.round(Math.max(0, Math.min(cut, 7.5) - 4) * 6));
    // punch 100: the mock's songs are beats (drums on a grid)
    const params: Record<string, number> = { ...f.params, target, tone: 100, sub: 0, low: -0.6, mid: 0, pres: 0, air: 0.6, tl: -18.2, tm: -21.4, th: -27.3, ratio: 2, gt: 150, punch: 100, wl: 50, wm: 100, wh: 120, clip };
    params.drive = Math.round(Math.max(0, Math.min(24, goal + 18.4 + 1.2)) * 100) / 100;
    const ceil = params.ceil ?? -1;
    const listen = {
      seconds: Math.round(this.songEnd() * 60 / this.p.bpm * 10) / 10, target,
      inLufs: -18.4, inTp: -2.1, inLra: 7.2, outLufs: goal, outTp: Math.min(ceil, -0.1) - 0.1, outLra: 5.1,
      balance, balanceOut: balance.map((v, i) => Math.round((v + toneDb(params, THIRDS[i])) * 10) / 10), short: false,
      peakCut: Math.max(0, Math.round(cut * 10) / 10),
      guarded, aim: goal,
    };
    if (this.revision !== base) throw new Error(`${ERR_REVISION_CONFLICT} the project changed while the Master was listening; listen again`);
    const fx: Fx = { ...structuredClone(f), params, listen, preset: null };
    const { revision } = await this.applyOps([{ op: 'putFx', insertId: m.id, fx } as Op], { label: a.label ?? 'Master: listen' });
    return { revision, fxId: a.fxId, fx: structuredClone(fx), listen };
  }
  async masterListenCancel() { this.listenCancel = true; }
  /** The ducking setup a Compressor is added with by "Sidechain to" (the engine's
   *  `actions.rs` DUCK_PARAMS): fast attack, a release that swells back before the next beat. */
  static readonly DUCK_PARAMS: Record<string, number> = { thr: -24, ratio: 6, att: 1, rel: 150, gain: 0, det: 0 };
  /** The engine's action (app/src/actions.rs `sidechain`) on the mock's pieces. The policy is
   *  the same — keyed Compressor kept, the first free one keyed, else a ducking one added — and
   *  every key the ops carry is validated like the engine's (the ops fixture pins putFx). */
  async sidechain(a: { fxId?: Id; from?: Id; to?: Id; off?: boolean; ifRevision?: number; label?: string }): Promise<{ fxId: Id | null; added: boolean; revision: number }> {
    // the same optimistic-concurrency guard the engine applies (apply_labeled's if_revision)
    if (a.ifRevision != null && a.ifRevision !== this.revision) throw new Error(`${ERR_REVISION_CONFLICT} project changed`);
    if (a.fxId != null) {
      const m = this.p.inserts.find(x => x.fx.some(f => f.id === a.fxId));
      const f = m?.fx.find(x => x.id === a.fxId);
      if (!m || !f) throw new Error(`no effect ${a.fxId}`);
      const fx = structuredClone(f);
      if (a.off) delete fx.key;
      else {
        if (a.from == null) throw new Error('pass --from INSERT (or --off)');
        fx.key = a.from;
      }
      const revision = (await this.applyOps([{ op: 'putFx', insertId: m.id, fx }], { label: a.label })).revision;
      return { fxId: a.fxId, added: false, revision };
    }
    if (a.from == null) throw new Error('pass --from INSERT');
    if (a.to == null) throw new Error('pass --to INSERT (or --fx ID)');
    const dst = this.p.inserts.find(x => x.id === a.to);
    if (!dst) throw new Error(`no insert ${a.to}`);
    if (!this.p.inserts.some(x => x.id === a.from)) throw new Error(`no insert ${a.from}`);
    // the engine's off and reuse paths are Compressor-only (a keyed Gate or Filter is its own window's)
    const keyed = dst.fx.filter(f => f.type === 'comp' && f.key === a.from);
    if (a.off) {
      const ops: Op[] = keyed.map(f => { const x = structuredClone(f); delete x.key; return { op: 'putFx', insertId: a.to!, fx: x } as Op; });
      if (!ops.length) throw new Error(`no effect on insert ${a.to} listens to insert ${a.from}`);
      return { fxId: null, added: false, revision: (await this.applyOps(ops, { label: a.label })).revision };
    }
    if (keyed.length) return { fxId: keyed[0].id, added: false, revision: this.revision };
    // ducking means a Compressor: a Gate or Filter is keyed from its own window
    const free = dst.fx.find(f => f.type === 'comp' && f.key == null);
    if (free) {
      const fx = structuredClone(free);
      fx.key = a.from;
      return { fxId: free.id, added: false, revision: (await this.applyOps([{ op: 'putFx', insertId: a.to, fx }], { label: a.label })).revision };
    }
    const f = newFx(this.cat, this.p.nextId++, 'comp', this.p.bpm);
    f.params = { ...f.params, ...MockBackend.DUCK_PARAMS };
    f.preset = null;
    f.key = a.from;
    return { fxId: f.id, added: true, revision: (await this.applyOps([{ op: 'putFx', insertId: a.to, fx: f }], { label: a.label })).revision };
  }
  async trimClip(clipId: Id) {
    const c = this.p.clips.find(x => x.id === clipId); if (!c) throw new Error('no clip');
    const s = this.srcMeta.get(c.ref); if (!s) throw new Error('no source');
    const prev = structuredClone(this.p), spb = this.spb(), id = this.p.nextId++;
    // the source region in source seconds: a stretched clip keeps its stretch over the trimmed file
    const st = c.stretch ?? 1;
    const ns: MockSource = { ...s, id, dur: c.len * spb / st, path: s.path.replace(/(\.\w+)?$/, '-trim.wav'), trimFrom: { id: s.id, offSec: c.offset * spb / st } };
    this.srcMeta.set(id, ns); this.p.sources.push(strip(ns));
    Object.assign(this.p.clips.find(x => x.id === clipId)!, { ref: id, offset: 0, norm: false, rev: false });
    this.pushUndo(prev); this.changed();
    return { sourceId: id };
  }
  // ---------- missing audio (engine.rs `relink_sources` / `relink_search`) ----------
  /** Files moved on the fake disk: old path → where copies of it are now. A source whose path is a key is missing. */
  private moved = new Map<string, string[]>();
  private missing(): Record<string, string> {
    const out: Record<string, string> = {};
    for (const s of this.p.sources) if (this.moved.has(s.path)) out[s.id] = `${s.path}: file not found`;
    return out;
  }
  /** Dev/tests: those files moved (each to the given places; [] = deleted). Their sources go missing. */
  simulateMovedFiles(m: Record<string, string[]>) {
    for (const [from, to] of Object.entries(m)) this.moved.set(from, to);
    this.emit('state', this.dto());
  }
  private fileExists(path: string) { return !this.moved.has(path) && /^([a-z]:[\\/]|[\\/])/i.test(path) && /\.(wav|flac|ogg|oga|mp3)$/i.test(path); }
  async relinkSources(items: { sourceId: Id; path: string }[]) {
    await delay(20);
    for (const it of items) {
      const s = this.p.sources.find(x => x.id === it.sourceId);
      if (!s) throw new Error(`no source ${it.sourceId}`);
      if (s.path.startsWith(LIB_SCHEME)) throw new Error(`${s.name}: a library sample; install its kit instead`);
    }
    const out = items.map(it => ({ sourceId: it.sourceId, path: it.path, error: this.fileExists(it.path) ? null : `${it.path}: file not found`, lengthDiffers: false }));
    if (!out.some(r => r.error == null)) throw new Error(out.map(r => r.error).join('; '));
    const prev = structuredClone(this.p);
    for (const r of out) if (r.error == null) {
      const source = this.p.sources.find(x => x.id === r.sourceId)!;
      source.path = r.path;
      const meta = this.srcMeta.get(r.sourceId) ?? {...source, seed:hash(source.name)};
      this.srcMeta.set(r.sourceId, {...meta, path:r.path});
    }
    this.pushUndo(prev); this.changed();
    return out;
  }
  async relinkSearch(folder: string) {
    await delay(60);
    const under = (p: string) => p.toLowerCase().startsWith(folder.replace(/[\\/]+$/, '').toLowerCase());
    const candidates: Record<string, RelinkCandidate[]> = {}, notFound: Id[] = [], take: { sourceId: Id; path: string }[] = [];
    const missing = this.missing();
    let scanned = 0;
    for (const s of this.p.sources) {
      if (!(s.id in missing) || s.path.startsWith(LIB_SCHEME)) continue;
      const found = rank((this.moved.get(s.path) ?? []).filter(under).map(p => candidate(s.path, p)).filter((c): c is RelinkCandidate => !!c));
      scanned += found.length;
      if (!found.length) { notFound.push(s.id); continue; }
      const best = unambiguous(found);
      if (best) take.push({ sourceId: s.id, path: best.path }); else candidates[s.id] = found;
    }
    const relinked = take.length ? await this.relinkSources(take) : [];
    return { relinked, candidates, notFound, scanned, truncated: false };
  }
  /** Tests: what the next folder / file dialog returns (null = cancelled). */
  nextPick: string | null = 'C:\\Users\\michal\\Music';
  async pickFolder() { return this.dialog() ? this.nextPick : null; }
  async pickAudioFile() { return this.dialog() ? this.nextPick : null; }
  // ---------- MIDI files (app/src/midi_actions.rs) ----------
  /** The fake disk's MIDI file: 2 bars at 97 BPM, a fingered bass, a piano chord and GM drums
   *  (the same file app/src/midi_actions_tests.rs writes). Notes: [key, start beats, len beats, velocity]. */
  private midiFile(path: string) {
    const bass = [[36, 0, 1, 100], [36, 1.5, 0.5, 80], [43, 4, 3.75, 127]], piano = [[60, 0, 2, 70], [64, 0, 2, 70], [67, 0, 2, 70], [72, 6.25, 0.25, 1]];
    const drums = [[36, 0, 0.25, 110], [42, 0.5, 0.25, 60], [38, 1, 0.25, 100], [42, 1.5, 0.25, 60], [36, 4, 0.25, 110]];
    const part = (index: number, name: string, channel: number, program: number | null, gmName: string, raw: number[][], becomes: MidiBecomes) => ({
      index, track: index + 1, channel, name, program, gmName, drums: channel === 10, notes: raw.length,
      lowest: Math.min(...raw.map(n => n[0])), highest: Math.max(...raw.map(n => n[0])), end: Math.max(...raw.map(n => n[1] + n[2])), becomes, raw,
    });
    const parts = [
      part(0, 'Bass', 2, 33, 'Fingered Bass', bass, { kind: 'synth', preset: 'Bas Analog' }),
      part(1, 'Piano', 1, 0, 'Acoustic Grand Piano', piano, { kind: 'keys' }),
      part(2, 'Drums', 10, null, 'Drums', drums, { kind: 'drums', drums: [{ key: 36, name: 'Bass Drum', notes: 2 }, { key: 38, name: 'Snare', notes: 1 }, { key: 42, name: 'Closed Hi-hat', notes: 2 }] }),
    ];
    // a change at beat 4 so the dialog and the import exercise the tempo map (the engine
    // mirrors: base 97, then 105 from beat 4)
    return { path, format: 1, ppq: 960, bpm: 97, tempoChanges: 1, tempoPoints: [{ beat: 4, bpm: 105 }], sigPoints: [] as SigPoint[], end: 8, warnings: [] as string[], parts, projectBpm: this.p.bpm };
  }
  async midiInspect(path: string): Promise<MidiInfo> {
    await delay(20);
    if (!/\.midi?$/i.test(path)) throw new Error(`${path}: not a MIDI file`);
    const f = this.midiFile(path);
    return { ...f, parts: f.parts.map(({ raw: _r, ...rest }) => { void _r; return rest; }) };
  }
  async midiImport(a: MidiImportArgs): Promise<MidiImportResult> {
    await delay(30);
    const f = this.midiFile(a.path);
    const parts = a.parts.map(i => { const p = f.parts[i]; if (!p) throw new Error(`the file has no part ${i} (it has ${f.parts.length})`); return p; });
    if (!parts.length) throw new Error('no notes to import (choose at least one part with notes)');
    const prev = structuredClone(this.p);
    const note = (ch: Id, n: number[], key: boolean): Note => ({ ch, step: n[1] * 4, len: n[2] * 4, ...(key ? { p: n[0] } : {}), ...(n[3] !== 127 ? { v: n[3] / 127 } : {}), trig: false });
    if (a.into) {
      if (parts.length !== 1) throw new Error('import into a channel takes exactly one part');
      const into = a.into, pat = this.p.patterns.find(x => x.id === into.pattern);
      if (!pat) throw new Error(`no pattern ${into.pattern}`);
      const notes = [...(into.replace ? pat.notes.filter(n => n.ch !== into.ch) : pat.notes), ...parts[0].raw.map(n => note(into.ch, n, true))];
      this.p = applyAll(this.p, [{ op: 'putPattern', pattern: { ...structuredClone(pat), notes } }]);
      this.pushUndo(prev); this.changed();
      return { patternId: pat.id, channelIds: [into.ch], notes: parts[0].raw.length, revision: this.revision };
    }
    // engine.rs `apply_with_library`: the drum samples become sources, then all of it is one undo step
    const DRUM: Record<number, [string, string]> = { 36: ['kick-808.flac', 'Bass Drum'], 38: ['snare-studio.flac', 'Snare'], 42: ['hat-808-closed.flac', 'Closed Hi-hat'] };
    const keys = [...new Set(parts.filter(p => p.drums).flatMap(p => p.raw.map(n => n[0])))].sort((x, y) => x - y);
    const ops: Op[] = [];
    let next = this.p.nextId;
    // the opt-in covers the file's musical time — its tempo (#320) and its meters (#321) —
    // and everything lands relative to the insertion beat, as midi_actions.rs shifts it
    const insBeat = Math.max(0, a.beat ?? 0);
    if (a.setTempo && (f.bpm != null || f.tempoPoints.length || f.sigPoints?.length)) {
      if (f.bpm != null || f.tempoPoints.length) ops.push({ op: 'setBpm', bpm: f.bpm ?? 120 });
      if (f.tempoPoints.length) ops.push({ op: 'setTempoPoints', points: f.tempoPoints.map(t => ({ beat: t.beat + insBeat, bpm: t.bpm, ramp: false })) });
      if (f.sigPoints?.length) ops.push({ op: 'setSigPoints', points: f.sigPoints.map(s => ({ beat: s.beat + insBeat, num: s.num, den: s.den })) });
    }
    const patternId = next++, notes: Note[] = [], channelIds: Id[] = [], drumCh = new Map<number, Id>();
    // the channels this import creates, so `routeFree` can route each to a mixer insert of its own
    // (the result mirrors midi_actions.rs's `InsertRouter`, ui/src/lib/mixer.ts `routeNewChannels`)
    const made: Channel[] = [];
    for (const k of keys) {
      const [file, name] = DRUM[k], path = libPath(file), fac = factoryFile(path)!;
      let src = this.p.sources.find(s => s.path === path);
      if (!src) {
        const sm: MockSource = { id: next++, name: fac.name, color: fac.color, path, dur: fac.dur, sr: 44100, ch: fac.ch, peakDb: -1, seed: hash(path) };
        this.srcMeta.set(sm.id, sm); this.p.sources.push(strip(sm)); src = this.p.sources[this.p.sources.length - 1];
      }
      const id = next++;
      const dch: Channel = { id, name, color: fac.color, kind: 'sample', source: src.id, sampler: samplerDefault(), vol: 0.7937, pan: 0, mute: false, solo: false, insert: null, root: k };
      ops.push({ op: 'putChannel', channel: dch });
      drumCh.set(k, id); channelIds.push(id); made.push(dch);
    }
    for (const p of parts) {
      if (p.drums) { for (const n of p.raw) notes.push(note(drumCh.get(n[0])!, n, false)); continue; }
      const id = next++;
      const base = { id, name: p.name, vol: 0.7937, pan: 0, mute: false, solo: false, insert: null };
      const b = p.becomes;
      const ch: Channel = b.kind === 'synth'
        ? { ...newSynthChannel(this.cat.synth!, id, b.preset), ...base, root: /Bas|808/.test(b.preset) ? 36 : 60 }
        : { ...base, color: '#e0a44a', kind: 'keys', keys: { instrument: KEYS_DEFAULT_INSTRUMENT, dynamics: KEYS_DYNAMICS.def }, root: 60 };
      ops.push({ op: 'putChannel', channel: ch });
      channelIds.push(id); made.push(ch);
      for (const n of p.raw) notes.push(note(id, n, true));
    }
    if (a.routeFree && made.length) {
      // every new channel a mixer insert of its own (FL): the inserts go first, so the whole
      // import stays one undo step, like the engine's batch
      const plan = routeNewChannels(this.p, made, () => next++);
      ops.splice(ops.findIndex(o => o.op === 'putChannel'), 0, ...plan.inserts.map(m => ({ op: 'putInsert', insert: m } as Op)));
      plan.ids.forEach((id, k) => { made[k].insert = id; });
    }
    const end = Math.max(...parts.flatMap(p => p.raw.map(n => n[1] + n[2])));
    // whole bars of the signature where the pattern lands — under the map as the batch
    // leaves it (the file's meter, when it imports one); the pattern re-fits once its clip
    // exists, so it reads the map through the clip exactly like the engine's batch
    const beat = Math.max(0, a.beat ?? 0);
    const map = a.setTempo && f.sigPoints?.length
      ? compiledSig(f.sigPoints.map(s => ({ beat: s.beat + beat, num: s.num, den: s.den })))
      : compiledSig(this.p.sigPoints);
    const bar = barBeatsAt(map, beat);
    const len = Math.max(bar, Math.ceil((end / bar - 1e-6)) * bar);
    const pat: Pattern = { id: patternId, name: (a.path.split(/[\\/]/).pop() ?? 'MIDI').replace(/\.[^.]+$/, ''), color: '#7c8cf8', len, minLen: bar, bar, notes };
    ops.push({ op: 'putPattern', pattern: pat });
    const free = (t: number) => !this.p.clips.some(c => c.track === t && c.start < beat + len && c.start + c.len > beat);
    const track = a.track != null && a.track < this.p.tracks.length ? a.track : Math.max(0, this.p.tracks.findIndex((_, i) => free(i)));
    const clipId = next++;
    ops.push({ op: 'putClips', clips: [newClip(clipId, track, beat, len, 'pat', patternId)] });
    try { this.p = applyAll(this.p, ops); } catch (e) { this.p = prev; throw e; }
    this.p.nextId = Math.max(this.p.nextId, next);
    // the engine commits this through `apply_with_library_labeled` with the same name
    this.pushUndo(prev, 'Import MIDI'); this.changed();
    // warnings: [] is the engine's answer for this fixture file — it never trips the clamp or
    // the point cap the engine discloses
    return { patternId, channelIds, clipId, track, beat, len, bar, revision: this.revision, warnings: [], tempoSet: !!(a.setTempo && (f.bpm != null || f.tempoPoints.length || f.sigPoints?.length)) };
  }
  async midiExport(a: { out: string; pattern?: Id; channel?: Id }): Promise<MidiExportResult> {
    await delay(20);
    if (a.channel != null && a.pattern == null) throw new Error('`channel` needs `pattern`: a channel is exported from one pattern');
    const chan = a.channel != null ? this.p.channels?.find(c => c.id === a.channel) : undefined;
    if (a.channel != null && !chan) throw new Error(`no channel ${a.channel}`);
    const pats = a.pattern != null
      ? this.p.patterns.filter(p => p.id === a.pattern)
      : this.p.clips.filter(c => c.kind === 'pat' && !c.muted).map(c => this.p.patterns.find(p => p.id === c.ref)).filter((p): p is Pattern => !!p);
    if (a.pattern != null && !pats.length) throw new Error(`no pattern ${a.pattern}`);
    // slide notes have no sound of their own and no MIDI equivalent, muted notes never sound:
    // both left out, as the engine does
    const sounding = pats.flatMap(p => p.notes.filter(n => !n.slide && !n.muted && (!chan || n.ch === chan.id)));
    const notes = sounding.length;
    const what = a.pattern != null ? (chan ? `${pats[0].name} · ${chan.name}` : pats[0].name) : 'song';
    if (!notes) throw new Error(`the ${what} has no notes to export`);
    return { out: a.out, what, tracks: new Set(sounding.map(n => n.ch)).size, notes, bpm: this.p.bpm };
  }
  // ---------- MusicXML files (app/src/score_actions.rs) ----------
  /** The fake disk's score: a Piano grand staff over a Cello in Eb major, 4/4 turning to 6/8 for
   *  the last two measures, 97 BPM then 105 from beat 8 — the shapes app/src/score_actions_tests.rs
   *  exercises. Notes: [key, step, len] in steps, ready-made (the import converts nothing). */
  private musicXmlFile(path: string) {
    const part = (index: number, name: string, staves: number, raw: number[][]) => ({ index, name, staves, measures: 4, notes: raw.length, raw });
    const parts = [
      part(0, 'Piano', 2, [[72, 0, 4], [71, 4, 2], [67, 6, 2], [69, 8, 3], [72, 11, 3], [48, 0, 8], [55, 0, 8], [60, 8, 6], [64, 8, 6]]),
      part(1, 'Cello', 1, [[39, 0, 8], [34, 8, 6]]),
    ];
    return {
      path, title: 'Sketch' as string | undefined,
      // the first measure's signature and key: what inspect reports and a setTempo import adopts
      num: 4, den: 4, fifths: -3, mode: 'major' as string | undefined,
      // a mark at beat 0 (the import sets the project tempo to it) and one at beat 8 (the tempo map)
      tempo: [{ beat: 0, bpm: 97 }, { beat: 8, bpm: 105 }],
      // the parts share the meter map, as a score's parts do
      measures: [{ num: 4, den: 4, timeExplicit: true }, { num: 4, den: 4, timeExplicit: true }, { num: 6, den: 8, timeExplicit: true }, { num: 6, den: 8, timeExplicit: true }],
      parts, projectBpm: this.p.bpm,
    };
  }
  async musicxmlInspect(path: string): Promise<MusicXmlInfo> {
    await delay(20);
    if (!/\.(musicxml|xml)$/i.test(path)) throw new Error(`${path}: not a MusicXML file`);
    const f = this.musicXmlFile(path);
    return {
      path, title: f.title, num: f.num, den: f.den, fifths: f.fifths, mode: f.mode,
      tempoPoints: f.tempo.map(t => ({ beat: t.beat, bpm: t.bpm })), projectBpm: f.projectBpm,
      parts: f.parts.map(({ raw: _r, ...rest }) => { void _r; return rest; }),
    };
  }
  async musicxmlImport(a: MusicXmlImportArgs): Promise<MusicXmlImportResult> {
    await delay(30);
    const f = this.musicXmlFile(a.path);
    const picks = (a.parts ?? f.parts.map((_, i) => i)).map(i => { const p = f.parts[i]; if (!p) throw new Error(`the file has no part ${i} (it has ${f.parts.length})`); return p; })
      .filter(p => p.raw.length > 0);
    if (!picks.length) throw new Error('no notes to import (choose at least one part with notes)');
    const prev = structuredClone(this.p);
    const note = (ch: Id, n: number[]): Note => ({ ch, step: n[1], len: Math.max(n[2], 0.01), p: n[0], trig: false });
    if (a.into) {
      if (picks.length !== 1) throw new Error('import into a channel takes exactly one part');
      const into = a.into, pat = this.p.patterns.find(x => x.id === into.pattern);
      if (!pat) throw new Error(`no pattern ${into.pattern}`);
      if (!this.p.channels?.some(c => c.id === into.ch)) throw new Error(`no channel ${into.ch}`);
      const next: Pattern = { ...structuredClone(pat), notes: [...(into.replace ? pat.notes.filter(n => n.ch !== into.ch) : pat.notes), ...picks[0].raw.map(n => note(into.ch, n))] };
      // replacing the channel's notes replaces its loop too: notes beyond a loop that stays
      // behind sit in the pattern without ever playing, and the automatic loop MODE goes as
      // well — putPattern's fit re-derives the loop from it (score_actions.rs removes both)
      if (into.replace && next.channelLoops) {
        delete next.channelLoops[String(into.ch)];
        if (!Object.keys(next.channelLoops).length) delete next.channelLoops;
      }
      if (into.replace && next.channelLoopModes) {
        delete next.channelLoopModes[String(into.ch)];
        if (!Object.keys(next.channelLoopModes).length) delete next.channelLoopModes;
      }
      this.p = applyAll(this.p, [{ op: 'putPattern', pattern: next }]);
      this.pushUndo(prev, 'Import MusicXML'); this.changed();
      return { patternId: pat.id, channelIds: [into.ch], notes: picks[0].raw.length, revision: this.revision };
    }
    // engine.rs `apply_with_library_labeled`: all of it is one undo step named "Import MusicXML"
    const ops: Op[] = [];
    let next = this.p.nextId;
    // the opt-in adopts the score's musical time with the notes — its key, meters and tempo marks
    // (score_actions.rs `import`), everything relative to the insertion beat
    const insBeat = Math.max(0, a.beat ?? 0);
    const sigs = sigTransitions(f.measures);
    if (a.setTempo && (f.tempo.length || sigs.length || f.fifths !== 0 || !!f.mode)) {
      const { key, scale } = keyScaleFromFifths(f.fifths, f.mode);
      ops.push({ op: 'setKey', key, scale });
      if (sigs.length) ops.push({ op: 'setSigPoints', points: sigs.map(s => ({ beat: s.beat + insBeat, num: s.num, den: s.den })) });
      if (f.tempo.length) {
        // the base tempo moves only when the score's first mark IS the song's first beat;
        // the map is REPLACED (one musical decision, one undo back), as the midi import does
        if (f.tempo[0].beat <= 1e-9 && insBeat <= 1e-9) ops.push({ op: 'setBpm', bpm: Math.min(300, Math.max(20, f.tempo[0].bpm)) });
        ops.push({ op: 'setTempoPoints', points: f.tempo.map(t => ({ beat: t.beat + insBeat, bpm: t.bpm, ramp: false })) });
      }
    }
    const patternId = next++, notes: Note[] = [], channelIds: Id[] = [], made: Channel[] = [];
    for (const p of picks) {
      const id = next++;
      const base = { id, name: p.name, vol: 0.7937, pan: 0, mute: false, solo: false, insert: null };
      const ch: Channel = { ...base, color: '#e0a44a', kind: 'keys', keys: { instrument: KEYS_DEFAULT_INSTRUMENT, dynamics: KEYS_DYNAMICS.def }, root: 60 };
      ops.push({ op: 'putChannel', channel: ch });
      channelIds.push(id); made.push(ch);
      for (const n of p.raw) notes.push(note(id, n));
    }
    if (a.routeFree && made.length) {
      // every new channel a mixer insert of its own (FL), like the midi import's batch
      const plan = routeNewChannels(this.p, made, () => next++);
      ops.splice(ops.findIndex(o => o.op === 'putChannel'), 0, ...plan.inserts.map(m => ({ op: 'putInsert', insert: m } as Op)));
      plan.ids.forEach((id, k) => { made[k].insert = id; });
    }
    // the pattern's own fit in BEATS (Pattern::content_len_in), not raw steps: the clip and
    // the reply must agree with the pattern the engine refits on putPattern
    const end = Math.max(0, ...picks.flatMap(p => p.raw.map(n => (n[1] + n[2]) / 4)));
    // whole bars of the signature where the pattern lands — under the map as the batch leaves it
    // (the score's meters, when the import adopts them)
    const beat = Math.max(0, a.beat ?? 0);
    const map = a.setTempo && sigs.length ? compiledSig(sigs.map(s => ({ beat: s.beat + beat, num: s.num, den: s.den }))) : compiledSig(this.p.sigPoints);
    const bar = barBeatsAt(map, beat);
    const len = Math.min(TOTAL_BEATS, Math.max(bar, Math.ceil(end / bar - 1e-6) * bar));
    const pat: Pattern = { id: patternId, name: (a.path.split(/[\\/]/).pop() ?? 'Score').replace(/\.[^.]+$/, ''), color: '#7c8cf8', len, minLen: bar, bar, notes };
    ops.push({ op: 'putPattern', pattern: pat });
    const free = (t: number) => !this.p.clips.some(c => c.track === t && c.start < beat + len && c.start + c.len > beat);
    const track = a.track != null && a.track < this.p.tracks.length ? a.track : Math.max(0, this.p.tracks.findIndex((_, i) => free(i)));
    const clipId = next++;
    ops.push({ op: 'putClips', clips: [newClip(clipId, track, beat, len, 'pat', patternId)] });
    try { this.p = applyAll(this.p, ops); } catch (e) { this.p = prev; throw e; }
    this.p.nextId = Math.max(this.p.nextId, next);
    // the engine commits this through `apply_with_library_labeled` with the same name
    this.pushUndo(prev, 'Import MusicXML'); this.changed();
    return { patternId, channelIds, clipId, track, beat, len, bar, tempoSet: !!a.setTempo, revision: this.revision };
  }
  async musicxmlExport(a: { out: string; pattern: Id }): Promise<MusicXmlExportResult> {
    await delay(20);
    const pat = this.p.patterns.find(p => p.id === a.pattern);
    if (!pat) throw new Error(`no pattern ${a.pattern}`);
    // the mock has no notation engine (score_actions.rs `export` spells, ties and quantizes via
    // notation::notate and reports what it dropped): the mock counts the same notes a MIDI export
    // writes and never drops or quantizes any
    const sounding = pat.notes.filter(n => !n.slide && !n.muted);
    if (!sounding.length) throw new Error(`the pattern ${pat.name} has no notes to export`);
    return { out: a.out, what: pat.name, measures: Math.max(1, Math.ceil(pat.len / barOf(pat))), notes: sounding.length, dropped: 0, quantized: 0, bpm: this.p.bpm };
  }
  async staffView(a: StaffViewArgs): Promise<StaffViewResult> {
    await delay(20);
    const pat = this.p.patterns.find(p => p.id === a.pattern);
    if (!pat) throw new Error(`no pattern ${a.pattern}`);
    const chan = this.p.channels?.find(c => c.id === a.ch);
    if (!chan) throw new Error(`no channel ${a.ch}`);
    const layout = a.layout ?? 'grand';
    if (layout !== 'grand' && layout !== 'treble' && layout !== 'bass') throw new Error(`unknown layout ${JSON.stringify(layout)} (grand, treble or bass)`);
    // notation.rs `bar_to_time_sig`: the smallest sensible unit that counts the bar exactly
    const bar = pat.bar ?? 4;
    let num = Math.max(1, Math.round(bar)), den = 4;
    for (const d of [4, 2, 8, 16, 1]) { const n = bar * d / 4; if (Number.isInteger(n) && n >= 1 && n <= 32) { num = n; den = d; break; } }
    const measureUnits = (num * 192) / den;
    const { fifths, mode } = keyFifthsOf(this.p.key, this.p.scale ?? 1);
    // The mock has no notation engine (score_actions.rs `staff_view` quantizes onto the 48-unit
    // grid, assigns voices, spells against the key signature and fills the rests via
    // notation::notate_split): each sounding note becomes its own value at its exact position,
    // a second voice only where two notes overlap. Black keys read the key's own side; rests
    // are left out, so an empty measure draws bare staff lines.
    const split = layout === 'treble' ? 0 : layout === 'bass' ? 128 : 60;
    const VALUES: [number, string][] = [[192, 'whole'], [96, 'half'], [48, 'quarter'], [24, 'eighth'], [12, '16th'], [6, '32nd']];
    const valueOf = (units: number): { noteType: string; dots: number } => {
      for (const [u, name] of VALUES) for (const [dots, mul] of [[0, 1], [1, 1.5], [2, 1.75]] as const)
        if (Math.round(units) === Math.round(u * mul)) return { noteType: name, dots };
      const fit = VALUES.find(([u]) => u <= units) ?? VALUES[VALUES.length - 1];
      return { noteType: fit[1], dots: 0 };
    };
    // black keys read the key's own side: a flat key spells B flat (letter B, alter −1),
    // not A sharp, so the displayed pitch never changes with the spelling
    const SPELL: [number, number][] = fifths < 0
      ? [[0, 0], [1, -1], [1, 0], [2, -1], [2, 0], [3, 0], [4, -1], [4, 0], [5, -1], [5, 0], [6, -1], [6, 0]]
      : [[0, 0], [0, 1], [1, 0], [1, 1], [2, 0], [3, 0], [3, 1], [4, 0], [4, 1], [5, 0], [5, 1], [6, 0]];
    // the notes as they play, one channel: a channel loop repeats its cell across the pattern
    // and that channel's own notes from the loop step on are dropped (model.rs `played_notes`,
    // minus the cross-channel bookkeeping the notation never sees)
    // the loop counts the channel's own lane steps: convert to 16ths (model.rs `loop_16ths`),
    // so a non-default lane rate repeats at the right places here as the engine does
    const loop = loop16Of(pat, a.ch);
    const steps = Math.round(pat.len * 4);
    let sounding: Note[] = [];
    if (loop > 0 && loop < steps) {
      const cell = pat.notes.filter(n => n.ch === a.ch && n.step < loop - 1e-4);
      for (let k = 0; k * loop < steps; k++) for (const n of cell) { const step = n.step + k * loop; if (step < steps - 1e-4) sounding.push({ ...n, step }); }
    } else sounding = pat.notes.filter(n => n.ch === a.ch);
    sounding = sounding.filter(n => !n.slide && !n.muted);
    const events: NotationEvent[] = [];
    let dropped = 0;
    // notes sounding together are one group on the staff of the group's lowest note — the
    // engine's hand-span rule (an octave's reach, a fifth between neighbours, a sixth for a
    // bare pair) — so a chord straddling middle C keeps its shape instead of tearing at it
    const midiOf = (n: Note) => n.p ?? chan.root ?? 60;
    const staffOf = new Map<Note, 1 | 2>();
    const onsets = new Map<number, Note[]>();
    for (const n of sounding) { const g = onsets.get(n.step); if (g) g.push(n); else onsets.set(n.step, [n]); }
    for (const g of onsets.values()) {
      const sorted = [...g].sort((x, y) => midiOf(x) - midiOf(y));
      let low = midiOf(sorted[0]), staff: 1 | 2 = low >= split ? 1 : 2, inGroup = 0;
      staffOf.set(sorted[0], staff);
      for (let i = 1; i < sorted.length; i++) {
        const m = midiOf(sorted[i]);
        if (m - midiOf(sorted[i - 1]) > (inGroup === 0 ? 9 : 7) || m - low > 12) { low = m; staff = m >= split ? 1 : 2; inGroup = 0; }
        else inGroup++;
        staffOf.set(sorted[i], staff);
      }
    }
    // accidental glyphs: within a measure, the first note whose alter differs from what is in
    // force — the key signature, or an earlier accidental — carries the glyph (black keys read
    // sharp-side, so a flat key's deviation shows natural rather than its flat)
    const SHARP_ORDER = [3, 0, 4, 1, 5, 2, 6], FLAT_ORDER = [6, 2, 5, 1, 4, 0, 3];
    const keyAlter = (letter: number) => {
      const s = SHARP_ORDER.slice(0, Math.max(0, fifths)).indexOf(letter), f = FLAT_ORDER.slice(0, Math.max(0, -fifths)).indexOf(letter);
      return s >= 0 ? 1 : f >= 0 ? -1 : 0;
    };
    const accState = new Map<string, number>();
    let accMeasure = -1;
    const ends: [number, number][] = [[0, 0], [0, 0]]; // per staff, both voices' last ends
    const group: { onset: [number, number]; voice: [1 | 2, 1 | 2] } = { onset: [-1, -1], voice: [1, 1] };
    for (const n of sounding.slice().sort((x, y) => x.step - y.step || (y.len - x.len))) {
      const midi = n.p ?? chan.root ?? 60;
      const units = Math.max(6, Math.round(n.len * 12));
      const { noteType, dots } = valueOf(units);
      const staff: 1 | 2 = staffOf.get(n) ?? (midi >= split ? 1 : 2);
      const measure = Math.floor((n.step * 12) / measureUnits);
      const [letter, alter] = SPELL[midi % 12];
      if (measure !== accMeasure) { accState.clear(); accMeasure = measure; }
      const accKey = `${staff}:${letter}:${Math.floor(midi / 12) - 1}`;
      const inForce = accState.get(accKey) ?? keyAlter(letter);
      // the glyph is the one that writes the target alteration: sharp, flat or natural
      const accidental = alter === inForce ? undefined : alter > 0 ? 'sharp' : alter < 0 ? 'flat' : 'natural';
      const two = ends[staff - 1];
      // a note takes voice 1 when it starts after voice 1's last end, voice 2 otherwise; a
      // chord member shares its onset group's voice — the group is tracked per staff, since
      // the two staves' groups interleave in this sorted order — and when both voices already
      // sound past the note it merges away (the engine drops it and says so)
      let voice: 1 | 2;
      if (n.step === group.onset[staff - 1]) voice = group.voice[staff - 1];
      else if (n.step >= two[0]) voice = 1;
      else if (n.step >= two[1]) voice = 2;
      else { dropped++; continue; }
      two[voice - 1] = Math.max(two[voice - 1], n.step + units / 12);
      group.onset[staff - 1] = n.step; group.voice[staff - 1] = voice;
      const ev: NotationEvent = {
        measure, staff, voice, rest: false,
        step: SPELL[midi % 12][0], alter: SPELL[midi % 12][1], octave: Math.floor(midi / 12) - 1,
        units, noteType, dots, tieStart: false, tieStop: false,
        onset: n.step, lenSteps: n.len, midi, noteIx: events.length,
        ...(accidental ? { accidental } : {}),
      };
      events.push(ev);
      // the measure's sounding state only moves for notes that survive the voice capacity:
      // a dropped note must not hide a later, visible note's glyph
      accState.set(accKey, alter);
    }
    const count = Math.max(1, Math.ceil((pat.len * 48) / measureUnits));
    const measures: NotationMeasure[] = Array.from({ length: count }, (_, index) => ({ index, units: measureUnits }));
    const score: NotationScore = { divisions: 48, timeNum: num, timeDen: den, fifths, ...(mode ? { mode } : {}), measures, events, dropped, quantized: 0 };
    return { pattern: pat.id, ch: a.ch, layout, score, dropped, quantized: 0 };
  }
  // ---- FX chain presets (app/src/fx_chains.rs): kept for the session, across projects
  private chains = new Map<string, { name: string; fx: Fx[] }>();
  private chainName(name: string) {
    const n = name.trim();
    if (!n) throw new Error('give the preset a name');
    if ([...n].length > 80) throw new Error('a preset name can have at most 80 characters');
    if (/[<>:"/\\|?*\u0000-\u001f]/.test(n) || /[. ]$/.test(n) || n.startsWith('.')) throw new Error('a preset name cannot contain < > : " / \\ | ? * or end with a dot');
    return n;
  }
  private chainOf(name: string) {
    const c = this.chains.get(name.trim().toLowerCase());
    if (!c) throw new Error(`no FX chain preset called ${name.trim()}`);
    return c;
  }
  async mixAssist(cmd: 'mix_assistant' | 'masking' | 'unmask' | 'mask_ignore', args: Record<string, unknown>): Promise<Record<string, unknown>> {
    await delay();
    const num = (k: string) => { const v = args[k]; if (typeof v !== 'number' || !isFinite(v)) throw new Error(`\`${k}\` (number) is required`); return v; };
    switch (cmd) {
      case 'mix_assistant':
        if (args.on != null) { if (typeof args.on !== 'boolean') throw new Error('`on` must be true or false'); this.assist = args.on; if (!this.assist) this.assistHeard = 0; }
        return { on: this.assist };
      case 'masking': return { on: this.assist, live: true, collisions: this.fakeCollisions() };
      case 'unmask': {
        const c: Collision = { masker: num('masker'), protect: num('protect'), lo: num('lo'), hi: num('hi'), center: 0, overlap: 0, keyDb: num('keyDb') };
        if (!(c.lo > 0 && c.hi > c.lo && c.hi <= 24000)) throw new Error('`lo` and `hi` must be frequencies with lo < hi');
        if (c.keyDb < -120 || c.keyDb > 24) throw new Error('`keyDb` must be a level in dBFS');
        for (const id of [c.masker, c.protect]) if (id === 0 || !this.p.inserts.some(m => m.id === id)) throw new Error(`insert ${id} is not a mixer insert`);
        const masker = this.p.inserts.find(m => m.id === c.masker)!, protect = this.p.inserts.find(m => m.id === c.protect)!;
        if (keyedFrom(masker, c.protect) || keyedFrom(protect, c.masker)) throw new Error('This pair already has a ducking sidechain; adjust the existing effect instead');
        const fx = fixFx(this.cat, this.p.nextId, c);
        // the key is checked like any sidechain (applyOps: keyError, no loop through the sends)
        const r = await this.applyOps([{ op: 'putFx', insertId: c.masker, fx }], { label: typeof args.label === 'string' ? args.label : undefined });
        return { fxId: fx.id, insert: c.masker, revision: r.revision };
      }
      case 'mask_ignore': {
        const pairs = [...(this.p.maskIgnore ?? []), [num('a'), num('b')] as [Id, Id]];
        return await this.applyOps([{ op: 'setMaskIgnore', pairs }], { label: typeof args.label === 'string' ? args.label : undefined });
      }
    }
  }

  async fxChains() {
    await delay(10);
    const label = (f: Fx) => f.type === 'plugin' ? (f.plugin?.name ?? 'Plugin') : (mockCatalog().types[f.type]?.name ?? f.type);
    const presets = [...this.chains.values()].sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()))
      .map(c => ({ name: c.name, effects: c.fx.map(f => ({ type: f.type, name: label(f) })), plugins: c.fx.filter(f => f.type === 'plugin').length }));
    return { dir: 'C:\\Users\\michal\\AppData\\Local\\WAVE\\FX Chains', presets };
  }
  async fxChainSave(insert: Id, name: string, overwrite = false) {
    await delay(10);
    const n = this.chainName(name), m = this.p.inserts.find(x => x.id === insert);
    if (!m) throw new Error(`no insert ${insert}`);
    if (!m.fx.length) throw new Error(`${m.name.trim() || 'the insert'} has no effects to save`);
    if (this.chains.has(n.toLowerCase()) && !overwrite) throw new Error(`${ERR_EXISTS} a preset called ${n} already exists`);
    this.chains.set(n.toLowerCase(), { name: n, fx: m.fx.map(f => ({ ...structuredClone(f), id: 0 })) });
    return { name: n, effects: m.fx.length };
  }
  async fxChainLoad(insert: Id, name: string, mode?: 'replace' | 'append') {
    await delay(10);
    const c = this.chainOf(name), m = this.p.inserts.find(x => x.id === insert);
    if (!m) throw new Error(`no insert ${insert}`);
    if (m.fx.length && !mode) throw new Error('the insert already has effects: say whether the preset replaces them or goes after them (mode replace or append)');
    const prev = structuredClone(this.p);
    const ids = c.fx.map((_, i) => this.p.nextId + i);
    const ops: Op[] = [
      ...(mode === 'replace' ? m.fx.map(f => ({ op: 'removeFx' as const, fxId: f.id })) : []),
      ...c.fx.map((f, i) => ({ op: 'putFx' as const, insertId: insert, fx: { ...structuredClone(f), id: ids[i] } })),
    ];
    this.p = applyAll(this.p, ops);
    this.p.nextId = Math.max(this.p.nextId, ids[ids.length - 1] + 1);
    this.pushUndo(prev); this.changed();
    return { revision: this.revision, fxIds: ids, replaced: mode === 'replace', failed: [] };
  }
  async fxChainRename(name: string, to: string) {
    await delay(10);
    const c = this.chainOf(name), n = this.chainName(to), other = this.chains.get(n.toLowerCase());
    if (other && other !== c) throw new Error(`${ERR_EXISTS} a preset called ${n} already exists`);
    this.chains.delete(c.name.toLowerCase());
    this.chains.set(n.toLowerCase(), { ...c, name: n });
    return { name: n };
  }
  async fxChainDelete(name: string) {
    await delay(10);
    const c = this.chainOf(name);
    this.chains.delete(c.name.toLowerCase());
    return { deleted: c.name };
  }
  async pickMidiFile() { return this.dialog() ? 'C:\\Users\\michal\\Music\\Groove.mid' : null; }
  async pickMidiSave(name: string) { return this.dialog() ? 'C:\\Users\\michal\\Music\\' + name : null; }
  async pickMusicXmlFile() { return this.dialog() ? 'C:\\Users\\michal\\Music\\Sketch.musicxml' : null; }
  async pickMusicXmlSave(name: string) { return this.dialog() ? 'C:\\Users\\michal\\Music\\' + name : null; }

  async makeUnique(clipIds: Id[]) {
    const cs = clipIds.map(id => this.p.clips.find(x => x.id === id));
    const first = cs[0];
    if (!first || cs.some(c => !c)) throw new Error(first ? 'no such clip' : 'no clips given');
    if (cs.some(c => c!.kind !== 'audio')) throw new Error('only audio clips can be made unique this way');
    if (cs.some(c => c!.ref !== first.ref || c!.track !== first.track)) throw new Error('the clips must play the same sample on the same track');
    const old = this.p.sources.find(s => s.id === first.ref), meta = this.srcMeta.get(first.ref), tr = this.p.tracks[first.track];
    if (!old || !meta) throw new Error("the clip's source is missing");
    if (!tr) throw new Error("the clip's track is missing");
    // engine.rs `unique_base`: "Guitar #2" counts on from "Guitar"
    const base = old.name.replace(/(.) #\d+$/, '$1');
    let k = 2; while (this.p.sources.some(s => s.name === base + ' #' + k)) k++;
    const name = base + ' #' + k;
    const prev = structuredClone(this.p), id = this.p.nextId++;
    this.srcMeta.set(id, { ...meta, id, name }); this.p.sources.push({ ...old, id, name });
    const rp = this.recPeaks.get(first.ref); if (rp) this.recPeaks.set(id, rp);
    // the new track plays where the old one does (engine.rs `make_unique_audio`): no insert is claimed
    const at = first.track + 1, insertId = tr.insert;
    this.p.tracks.splice(at, 0, { id: this.p.nextId++, name, color: old.color, muted: false, solo: false, arm: false, vol: 0.7937, h: tr.h, insert: insertId, ...(tr.icon ? { icon: tr.icon } : {}) });
    for (const c of this.p.clips) {
      if (clipIds.includes(c.id)) { c.track = at; c.ref = id; } else if (c.track >= at) c.track++;
    }
    this.pushUndo(prev); this.changed();
    return { sourceId: id, track: at, insertId };
  }
  /** engine `clip_sampler.rs`: what a sampler channel made from the clip plays (see `Backend.clipSample`). The mock has no
   *  stretch renderer: a clip the engine would render gets a new source entry of the clip's length, folded into the next edit. */
  async clipSample(clipId: Id): Promise<ClipSample> {
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c) throw new Error('no such clip');
    if (c.kind !== 'audio') throw new Error('only an audio clip can become a sampler channel');
    const src = this.p.sources.find(s => s.id === c.ref);
    if (!src) throw new Error("the clip's source is missing");
    // the demo's sources have no mock metadata: the project's own entry has what is needed
    const meta: MockSource = this.srcMeta.get(c.ref) ?? { ...src, seed: hash(src.name) };
    const pts = this.p.tempoPoints;
    // clip seconds from the source origin (start - offset) to beat x, through the tempo map
    const origin = c.start - c.offset;
    const secs = (x: number) => origin >= 0 ? exportSeconds(origin, x, this.p.bpm, 0, pts) : -origin * 60 / this.p.bpm + exportSeconds(0, x, this.p.bpm, 0, pts);
    const t0 = secs(c.start), t1 = secs(c.start + c.len);
    const stretch = c.stretch ?? 1, resample = !!c.resample, rate = resample ? 1 / stretch : 1;
    const long = (s: number) => s * rate * 1000 > 5000;
    // the clip's gain and pan are the channel's; gain past the fader's top (+6 dB) goes into a render
    const top = 20 * Math.log10(2), gain = Number.isFinite(c.gain) ? c.gain : 0;
    const vol = Math.min(1, Math.max(0, Math.cbrt(10 ** (Math.min(gain, top) / 20) / 2)));
    const pan = Number.isFinite(c.pan) ? Math.min(1, Math.max(-1, c.pan)) : 0;
    const render = (stretch !== 1 && !resample) || (c.pitch ?? 0) !== 0 || (!!c.warp?.length && !resample) || tuneActive(c.tune)
      || long(c.fadeIn) || long(c.fadeOut) || gain > top;
    const name = src.name + ' (clip)';
    const sampler = samplerDefault();
    // mixed in, not rendered: the sampler carries them in both cases
    if (c.polarity) sampler.polarity = true;
    if (c.swapStereo) sampler.swapStereo = true;
    if (render) {
      if (t1 - t0 < 32 / 48000) throw new Error('the clip plays too little of its file for a sampler');
      const prev = structuredClone(this.p), sourceId = this.p.nextId++;
      const ns: MockSource = { ...meta, id: sourceId, name, path: 'C:\\Users\\michal\\Music\\' + name + '.wav', dur: t1 - t0, ch: 2, seed: hash(name) };
      this.srcMeta.set(sourceId, ns); this.p.sources.push(strip(ns));
      // like the engine: no step of its own; the channel added next takes the source with it
      this.redoStack = [];
      this.changed();
      this.importBase = { rev: this.revision, p: this.importBase && this.importBase.rev + 1 === this.revision ? this.importBase.p : prev };
      return { sourceId, sampler, root: c.root ?? SAMPLE_ROOT, name, color: src.color, rendered: true, vol, pan };
    }
    const dur = Math.max(meta.dur, 1e-9);
    let a = Math.min(1, Math.max(0, t0 * rate / dur)), b = Math.min(1, Math.max(0, t1 * rate / dur));
    if (c.rev) [a, b] = [1 - b, 1 - a];
    if (b - a < 0.001) throw new Error('the clip plays too little of its file for a sampler');
    const semis = Math.max(-24, Math.min(24, 12 * Math.log2(rate))), semi = Math.round(semis);
    Object.assign(sampler, { start: a, end: b, reverse: c.rev, norm: c.norm, semi, fine: (semis - semi) * 100,
      fadeInMs: c.fadeIn * rate * 1000, fadeOutMs: c.fadeOut * rate * 1000 });
    return { sourceId: src.id, sampler, root: c.root ?? SAMPLE_ROOT, name, color: src.color, rendered: false, vol, pan };
  }
  /** engine.rs `export_in_place`: one audio clip over the selection's span on a new track below it, routed to the master.
   *  The engine's clip also carries the effect tail past the span; the mock renders no effects, so it has none. */
  async exportInPlace(clipIds: Id[], range?: [number, number]) {
    await delay(30);
    if (range && !(range[1] - range[0] >= 1e-6 && range[0] >= 0)) throw new Error('the time selection is empty');
    const anySolo = this.p.tracks.some(t => t.solo);
    const audible = (c: Clip) => { const t = this.p.tracks[c.track]; return !c.muted && !!t && !t.muted && (!anySolo || t.solo); };
    const inside = (c: Clip) => !range || (c.start < range[1] - 1e-6 && c.start + c.len > range[0] + 1e-6);
    const cs = this.p.clips.filter(c => c.kind !== 'auto' && inside(c) && (!clipIds.length && range ? audible(c) : clipIds.includes(c.id)));
    if (!cs.length) throw new Error(range ? 'nothing plays in the time selection to export in place' : 'select the clips to export in place (automation clips alone make no sound)');
    let from = Math.min(...cs.map(c => c.start)), to = Math.max(...cs.map(c => c.start + c.len));
    if (range) { from = Math.max(from, range[0]); to = Math.min(to, range[1]); }
    const ids = new Set(cs.map(c => c.id));
    const first = [...cs].sort((a, b) => a.track - b.track || a.start - b.start)[0];
    const low = Math.max(...cs.map(c => c.track));
    const srcName = (c: Clip) => (c.kind === 'pat' ? this.p.patterns.find(x => x.id === c.ref)?.name : this.p.sources.find(x => x.id === c.ref)?.name) ?? 'Render';
    const color = (first.kind === 'pat' ? this.p.patterns.find(x => x.id === first.ref)?.color : this.p.sources.find(x => x.id === first.ref)?.color) ?? '#47b8a8';
    const name = cs.length === 1 ? srcName(first) + ' (in place)' : srcName(first) + ' + ' + (cs.length - 1) + ' (in place)';
    const prev = structuredClone(this.p), sourceId = this.p.nextId++;
    const src: MockSource = { id: sourceId, name, color, path: 'C:\\Users\\michal\\Music\\' + name + '.wav', dur: (to - from) * this.spb(), sr: 48000, ch: 2, peakDb: -3, seed: hash(name) };
    this.srcMeta.set(sourceId, src); this.p.sources.push(strip(src));
    const at = Math.min(low + 1, this.p.tracks.length);
    this.p.tracks.splice(at, 0, { id: this.p.nextId++, name, color, muted: false, solo: false, arm: false, vol: 0.7937, h: this.p.tracks[low]?.h ?? 60, insert: 0 });
    // engine.rs `crop_clip`: a clip crossing an edge of the time selection is split there, the inside part muted
    const crop = (c: Clip, a: number, b: number): Clip => {
      const s = Math.max(a, c.start), e = Math.min(b, c.start + c.len);
      const r = { ...c, start: s, len: e - s };
      if (s > c.start) { r.offset = c.offset + (s - c.start); r.fadeIn = 0; }
      if (e < c.start + c.len) r.fadeOut = 0;
      return r;
    };
    const outside: Clip[] = [];
    this.p.clips = this.p.clips.map(c => {
      if (c.track >= at) c.track++;
      if (!ids.has(c.id)) return c;
      if (!range) return { ...c, muted: true };
      if (c.start < from - 1e-6) outside.push({ ...crop(c, c.start, from), id: 0 });
      if (c.start + c.len > to + 1e-6) outside.push({ ...crop(c, to, c.start + c.len), id: 0 });
      return { ...crop(c, from, to), muted: true };
    });
    for (const c of outside) this.p.clips.push({ ...c, id: this.p.nextId++ });
    const clipId = this.p.nextId++;
    this.p.clips.push(newClip(clipId, at, from, to - from, 'audio', sourceId));
    this.pushUndo(prev); this.changed();
    return { sourceId, clipId, track: at };
  }
  // ---------- stem separation (app/src/stems_actions.rs) ----------
  private stemModel = false;
  private stemsCancelled = false;
  private stemsBusy = false;
  /** Dev/tests: the model download fails (also `?offline` in the URL, like the updater mock). */
  stemsOffline = (() => { try { return new URLSearchParams(location.search).has('offline'); } catch { return false; } })();
  async stemsModelStatus(): Promise<StemModelStatus> {
    return {
      id: 'htdemucs', name: 'HTDemucs stem separation model', bytes: MOCK_STEM_MODEL_BYTES, installed: this.stemModel,
      licenseNote: 'Demucs v4 (HTDemucs) by Meta AI Research: code and pretrained weights under the MIT licence.',
      licenseUrl: 'https://github.com/facebookresearch/demucs/blob/main/LICENSE',
      path: 'C:\\Users\\michal\\AppData\\Local\\WAVE\\Models\\htdemucs.onnx', stems: [...STEM_IDS],
    };
  }
  async stemsModelInstall(): Promise<StemModelStatus | { cancelled: true }> {
    this.stemsCancelled = false;
    const total = MOCK_STEM_MODEL_BYTES;
    for (let k = 0; k <= 20; k++) {
      if (this.stemsCancelled) return { cancelled: true };
      if (this.stemsOffline) { this.emit('model-progress', { id: 'htdemucs', done: 0, total: 0, error: 'download failed: offline' }); throw new Error('download failed: io: offline'); }
      this.emit('model-progress', { id: 'htdemucs', done: Math.round(total * k / 20), total });
      await delay(60);
    }
    this.stemModel = true;
    return this.stemsModelStatus();
  }
  async stemsCancel() { this.stemsCancelled = true; }
  /** stems_actions.rs `extract` + engine.rs `stem_region`/`place_stems`: the region under the clip plus 3 s either side is
   *  "separated" (fake stems: the source's waveform, scaled per stem), then one track per stem right below the clip, a clip at
   *  the same place playing the same part the same way, the clip muted — one undo step. */
  async extractStems(clipId: Id, stems: StemId[]): Promise<ExtractStemsResult | { cancelled: true }> {
    const picked = STEM_IDS.filter(s => stems.includes(s));
    const bad = stems.find(s => !STEM_IDS.includes(s));
    if (bad) throw new Error(`no stem called \`${bad}\` (drums, bass, other, vocals)`);
    if (!picked.length) throw new Error('pick at least one stem');
    if (!this.stemModel) throw new Error(`${ERR_NO_STEM_MODEL} the stem separation model is not installed (90 MB download)`);
    if (this.stemsBusy) throw new Error('stems are already being extracted from another clip; wait for it or cancel it');
    const c0 = this.p.clips.find(x => x.id === clipId);
    if (!c0) throw new Error('no such clip');
    if (c0.kind !== 'audio') throw new Error('stems can be extracted from audio clips only');
    if (this.missing()[c0.ref]) throw new Error(`the clip's audio file is missing (${this.missing()[c0.ref]}); relink it first`);
    const s = this.p.sources.find(x => x.id === c0.ref); if (!s) throw new Error('audio not loaded');
    const snap = { ...c0 }, spb0 = this.spb(), st0 = c0.stretch ?? 1;
    const sa0 = c0.offset * spb0 / st0, sb0 = Math.min(s.dur, (c0.offset + c0.len) * spb0 / st0);
    if (sb0 - sa0 < 0.05) throw new Error('the clip plays less than 50 ms of its audio: nothing to separate');
    if (sb0 - sa0 > 1800) throw new Error(`the clip plays ${Math.round((sb0 - sa0) / 60)} minutes of audio; stems can be extracted from at most 30 minutes at a time (split the clip first)`);
    const fromS = Math.max(0, sa0 - 3), toS = Math.min(s.dur, sb0 + 3);
    this.stemsBusy = true; this.stemsCancelled = false;
    try {
      const prog = (stage: StemsProgress['stage'], frac: number) => this.emit('stems-progress', { clipId, stage, frac });
      prog('prepare', 0); await delay(40);
      prog('load', 0); await delay(120);
      const steps = Math.max(4, Math.min(30, Math.ceil((toS - fromS) / 5.85)));
      for (let k = 0; k < steps; k++) {
        if (this.stemsCancelled) return { cancelled: true };
        prog('separate', k / steps); await delay(150);
      }
      prog('separate', 1);
      if (this.stemsCancelled) return { cancelled: true };
      prog('place', 1);
      // like place_stems: the clip as it is now must still play that region of that source
      const c = this.p.clips.find(x => x.id === clipId);
      if (!c) throw new Error('the clip was deleted while its stems were extracted; nothing was added');
      const spb = this.spb(), st = c.stretch ?? 1, sa = c.offset * spb / st, sb = (c.offset + c.len) * spb / st;
      if (c.kind !== 'audio' || c.ref !== snap.ref || !!c.norm !== !!snap.norm || !!c.rev !== !!snap.rev || sa < fromS - 1e-6 || Math.min(sb, s.dur) > toS + 1e-3)
        throw new Error('the clip changed while its stems were extracted (another sample or region); extract them again');
      const tr = this.p.tracks[c.track]; if (!tr) throw new Error("the clip's track is missing");
      const pk = await this.sourcePeaks(c.ref, c.norm, c.rev);
      const prev = structuredClone(this.p), at = c.track + 1, n = picked.length;
      for (const x of this.p.clips) { if (x.track >= at) x.track += n; if (x.id === c.id) x.muted = true; }
      const name = s.name, offset = (sa - fromS) * st / spb;
      const sourceIds: Id[] = [], clipIds: Id[] = [];
      picked.forEach((stem, k) => {
        const meta = STEM_META[stem], sname = `${name} – ${meta.label}`, id = this.p.nextId++;
        const src: MockSource = { id, name: sname, color: meta.color, path: `C:\\Users\\michal\\Music\\${name} - ${meta.label}.wav`, dur: toS - fromS, sr: 44100, ch: 2, peakDb: s.peakDb - 3, seed: hash(sname) };
        this.srcMeta.set(id, src); this.p.sources.push(strip(src));
        this.recPeaks.set(id, pk.slice(Math.floor(fromS * 100) * 2, Math.ceil(toS * 100) * 2).map((v, i) => v * meta.scale * (stem === 'drums' && (i >> 4) % 3 ? 0.35 : 1)));
        this.p.tracks.splice(at + k, 0, { id: this.p.nextId++, name: sname, color: meta.color, muted: false, solo: false, arm: false, vol: 0.7937, h: tr.h, insert: tr.insert });
        const cid = this.p.nextId++;
        const nc: Clip = { ...structuredClone(c), id: cid, track: at + k, ref: id, offset, muted: false, norm: false, rev: false };
        delete nc.tune;
        this.p.clips.push(nc);
        sourceIds.push(id); clipIds.push(cid);
      });
      this.pushUndo(prev); this.changed();
      return { sourceIds, clipIds, track: at, mutedClip: c.id, revision: this.revision };
    } finally {
      this.stemsBusy = false;
    }
  }

  // ---------- clean up recording (app/src/cleanup_actions.rs) ----------
  private cleanupModelInstalled = false;
  private cleanupCancelled = false;
  async cleanupModelStatus(): Promise<CleanupModelStatus> {
    return {
      id: 'deepfilternet3',
      name: 'DeepFilterNet3 speech denoising model',
      bytes: 8_587_242,
      installed: this.cleanupModelInstalled,
      licenseNote: 'DeepFilterNet3 by Hendrik Schröter et al.: code and pretrained weights under the MIT or Apache-2.0 licence.',
      licenseUrl: 'https://github.com/Rikorose/DeepFilterNet#license',
      path: 'C:\\Users\\michal\\AppData\\Local\\WAVE\\Models\\deepfilternet3',
    };
  }
  async cleanupModelInstall(): Promise<CleanupModelStatus | { cancelled: true }> {
    this.cleanupCancelled = false;
    const total = 8_587_242;
    for (const f of [0, 0.35, 0.7, 1]) {
      await delay(30);
      if (this.cleanupCancelled) return { cancelled: true };
      if (this.stemsOffline) { this.emit('model-progress', { id: 'deepfilternet3', done: 0, total: 0, error: 'download failed: offline' }); throw new Error('download failed: io: offline'); }
      this.emit('model-progress', { id: 'deepfilternet3', done: Math.round(total * f), total });
    }
    this.cleanupModelInstalled = true;
    return this.cleanupModelStatus();
  }
  async cleanupCancel() { this.cleanupCancelled = true; }
  async cleanupAnalyze(clipId: Id): Promise<CleanupAnalysis> {
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c) throw new Error('no such clip');
    if (c.kind !== 'audio') throw new Error('clean up recording works on audio clips only');
    const s = this.p.sources.find(x => x.id === c.ref);
    if (!s || this.missing()[c.ref]) throw new Error('the clip\'s audio file is missing; relink it first');
    await delay(20);
    const speech = /speech|talk|voice|pod|mic|narrat/i.test(s.name);
    const kind = speech ? 'speech' : 'music';
    const hum = { f0: 50.0, harmonics: [1, 2, 3], levelDb: -42.5 };
    const clickCount = 4;
    const noiseDb = -46.2;
    const signalDb = -14.8;
    return {
      clipId,
      sr: s.sr || 48000,
      durS: s.dur,
      noiseDb,
      signalDb,
      snrDb: signalDb - noiseDb,
      noisy: true,
      hum,
      clickCount,
      kind,
      suggested: { amount: 0.5, declick: clickCount > 0, dehum: true, denoise: true, kind: null },
    };
  }
  async cleanupPreview(clipId: Id, settings: CleanupSettings, which: 'original' | 'cleaned', fromS?: number): Promise<{ cancelled: boolean }> {
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c) throw new Error('no such clip');
    const s = this.p.sources.find(x => x.id === c.ref);
    if (!s || this.missing()[c.ref]) throw new Error('the clip\'s audio file is missing; relink it first');
    this.cleanupCancelled = false;
    if (which === 'cleaned') {
      const kind = settings.kind ?? (/speech|talk|voice|pod|mic|narrat/i.test(s.name) ? 'speech' : 'music');
      if (settings.denoise && settings.amount > 0 && kind === 'speech' && !this.cleanupModelInstalled) {
        throw new Error('the speech denoising model is not installed');
      }
      for (const stage of ['declick', 'dehum', 'denoise'] as CleanupProgress['stage'][]) {
        if (this.cleanupCancelled) return { cancelled: true };
        this.emit('cleanup-progress', { clipId, stage, frac: 0.5 });
        await delay(15);
        this.emit('cleanup-progress', { clipId, stage, frac: 1 });
      }
    }
    const start = Math.max(0, Math.min(s.dur, fromS ?? c.offset * this.spb()));
    this.replacePreview({ t0: performance.now(), dur: Math.max(0.1, s.dur - start), off: start, rate: 1 });
    return { cancelled: false };
  }
  async cleanupApply(clipId: Id, settings: CleanupSettings): Promise<CleanupApplyResult | { cancelled: true }> {
    const c0 = this.p.clips.find(x => x.id === clipId);
    if (!c0) throw new Error('no such clip');
    if (c0.kind !== 'audio') throw new Error('clean up recording works on audio clips only');
    const s0 = this.p.sources.find(x => x.id === c0.ref);
    if (!s0 || this.missing()[c0.ref]) throw new Error('the clip\'s audio file is missing; relink it first');
    const kind = settings.kind ?? (/speech|talk|voice|pod|mic|narrat/i.test(s0.name) ? 'speech' : 'music');
    if (settings.denoise && settings.amount > 0 && kind === 'speech' && !this.cleanupModelInstalled) {
      throw new Error('the speech denoising model is not installed');
    }
    this.cleanupCancelled = false;
    for (const stage of ['declick', 'dehum', 'denoise', 'apply'] as CleanupProgress['stage'][]) {
      if (this.cleanupCancelled) return { cancelled: true };
      this.emit('cleanup-progress', { clipId, stage, frac: 0.5 });
      await delay(20);
      this.emit('cleanup-progress', { clipId, stage, frac: 1 });
    }
    if (this.cleanupCancelled) return { cancelled: true };
    const c = this.p.clips.find(x => x.id === clipId);
    if (!c || c.ref !== s0.id) throw new Error('the clip changed while cleaning up; run Clean up recording again');
    const prev = structuredClone(this.p);
    const id = this.p.nextId++;
    const name = `${s0.name} – Clean`;
    const path = `C:\\Users\\michal\\Music\\${s0.name} - Clean.wav`;
    const src: MockSource = { id, name, color: s0.color, path, dur: s0.dur, sr: s0.sr, ch: s0.ch, peakDb: s0.peakDb, seed: hash(name) };
    this.srcMeta.set(id, src);
    this.p.sources.push(strip(src));
    const pk = await this.sourcePeaks(s0.id, false, false);
    this.recPeaks.set(id, pk.slice());
    c.ref = id;
    this.pushUndo(prev, 'Clean up recording');
    this.changed();
    return { sourceId: id, clipId, path, revision: this.revision };
  }
  async previewClip(clipId: Id, from?: number) {
    const c = this.p.clips.find(x => x.id === clipId); if (!c) return;
    // like the engine: positions in seconds of the source (a stretched clip plays `stretch` times longer)
    const st = c.stretch ?? 1, a = c.offset * this.spb() / st, b = (c.offset + c.len) * this.spb() / st;
    if (from == null) { this.replacePreview({ t0: performance.now(), dur: c.len * this.spb(), off: a, rate: 1 / st }); return; }
    const f = clamp(from, a, b);
    if (f >= b) throw new Error('nothing to play after that point');
    this.replacePreview({ t0: performance.now(), dur: b - f, off: f, rate: 1 });
  }
  async previewClipKey(a: { clipId: Id; key: number; vel?: number }) {
    const c = this.p.clips.find(x => x.id === a.clipId && x.kind === 'audio'); if (!c) throw new Error('no such clip');
    // like the engine: the region at the sample's own speed, read faster by the distance from the root
    const st = c.stretch ?? 1, a0 = c.offset * this.spb() / st, b0 = (c.offset + c.len) * this.spb() / st;
    const rate = 2 ** ((Math.min(127, a.key) - (c.root ?? SAMPLE_ROOT) + (c.pitch ?? 0)) / 12);
    this.replacePreview({ t0: performance.now(), dur: (b0 - a0) / rate, off: a0, rate });
  }
  async sketchOpen() { return { ready: false, root: '', installable: false }; }
  async sketchInstall() { throw new Error('Loop Sketchpad requires the desktop runtime.'); }
  async sketchSlip(): Promise<{peaks:number[]; start:number}> { throw new Error('Loop Sketchpad requires the desktop runtime.'); }
  async sketchClose(id: string) { const v = this.vary; if (v && v.session === id) { if (v.busy) v.busy.stop = true; this.vary = null; } }
  async sketchCancel(id: string) { const v = this.vary; if (v && v.session === id && v.busy) v.busy.stop = true; }
  async sketchGenerate(): Promise<{ index:number; peaks:number[]; start:number; maxStart:number }> { throw new Error('Loop Sketchpad requires the desktop runtime.'); }
  async sketchAudition() { throw new Error('Loop Sketchpad requires the desktop runtime.'); }
  async sketchPlace(): Promise<ImportResult> { throw new Error('Loop Sketchpad requires the desktop runtime.'); }
  async previewFile(path: string): Promise<PreviewWave> {
    const dur = 0.6 + (hash(path) % 400) / 100;
    this.replacePreview({ t0: performance.now(), dur, off: 0 });
    return mockWave(dur, hash(path));
  }
  // The mock has no synth audio or preset-preview position to report.
  async previewSynthPreset(_ch: Id, _name: string) { this.replacePreview(null); }
  async previewStop(token?: number) {
    if (token == null) { this.replacePreview(null); return; }
    this.stoppedChordTokens.add(token);
    if (this.stoppedChordTokens.size > 64) {
      const oldest = this.stoppedChordTokens.values().next();
      if (!oldest.done) this.stoppedChordTokens.delete(oldest.value);
    }
    if (this.pendingChordToken === token) {
      this.previewGeneration++;
      this.pendingChordToken = undefined;
    }
    if (this.chordAudition?.token === token) {
      this.preview = null;
      this.chordAudition = null;
    }
  }
  async previewSource(id: Id, span?: [number, number]) {
    const src = this.p.sources.find(s => s.id === id);
    if (!src) throw new Error('audio not loaded');
    // like the engine: the span clamped to the file, an empty one is an error
    const a = span ? clamp(span[0], 0, src.dur) : 0, b = span ? clamp(span[1], 0, src.dur) : src.dur;
    if (!(b > a)) throw new Error('nothing to play in that range');
    this.replacePreview({ t0: performance.now(), dur: b - a, off: a });
    return mockWave(src.dur, id);
  }
  /** Insert of the track of the pattern's first clip (rt.rs `PatRt.home`). */
  private patHome(id: Id): Id | null {
    const c = this.p.clips.filter(x => x.kind === 'pat' && x.ref === id).sort((a, b) => a.start - b.start)[0];
    return c ? this.p.tracks[c.track]?.insert ?? null : null;
  }
  async noteAudition(a: { ch: Id; key?: number; vel?: number; pattern?: Id }) {
    const c = this.p.channels?.find(x => x.id === a.ch); if (!c) throw new Error('no channel ' + a.ch);
    const heard = this.p.patterns.find(pt => pt.notes.some(n => n.ch === c.id));
    // over a pattern loop it goes where the loop goes (rt.rs `Cmd::Audition`)
    const ins = this.patPlay ? c.insert ?? 0 : c.insert ?? (a.pattern != null ? this.patHome(a.pattern) : null) ?? (heard ? this.patHome(heard.id) : null) ?? 0;
    this.flash.set(ins, performance.now());
  }
  async typingNote(a: { ch: Id; key: number; vel?: number; on: boolean }) {
    // like the engine: while a pattern recording runs, the computer keyboard plays into it
    const r = this.patRec;
    if (r && this.patPlay?.id === r.id) {
      const at = this.patRecBeat(), i = r.open.findIndex(n => n.key === a.key && n.ch === a.ch);
      if (i >= 0) { const [n] = r.open.splice(i, 1); r.done.push({ ...n, end: Math.max(n.start, at) }); }
      if (a.on && at >= r.la) r.open.push({ ch: a.ch, key: a.key, vel: Math.round(Math.min(1, Math.max(0, a.vel ?? 0.8)) * 127), start: at, end: at });
    }
    if (a.on) await this.noteAudition({ ch: a.ch, key: a.key, vel: a.vel });
  }
  async patternPlay(id: Id | null, o?: { from?: number; range?: BeatRange | null }) {
    const from = o?.from ?? 0, r = o?.range ?? null;
    if (!Number.isFinite(from) || (r && (!Number.isFinite(r.a) || !Number.isFinite(r.b)))) throw new Error('pattern position: not a number');
    if (id != null && !this.p.patterns.some(x => x.id === id)) throw new Error('no pattern ' + id);
    this.interruptChordAudition();
    if (id != null && this.tr.playing) { this.finishRec(); this.tr = { ...this.tr, playing: false }; this.changedTransport(); }
    // like the engine: a jump inside the loop that plays does not count in again
    const jump = id != null && this.patPlay?.id === id;
    this.finishPatRec();
    this.patPlay = id == null ? null : { id, t0: performance.now(), from: Math.max(0, from), range: r ? { a: r.a, b: r.b } : null, count: 0, grow: false };
    if (this.patPlay && this.beginPatRec()) {
      const pt = this.p.patterns.find(x => x.id === id)!;
      this.patPlay.grow = this.patRec!.grow;
      if (this.tr.countIn && !jump) this.patPlay.count = barOf(pt);
    }
  }
  async patternLoop(range: BeatRange | null) {
    if (range && (!Number.isFinite(range.a) || !Number.isFinite(range.b))) throw new Error('pattern loop: not a number');
    const pp = this.patPlay; if (!pp) return;
    const pt = this.p.patterns.find(x => x.id === pp.id); if (!pt) return;
    // like the engine: notes recorded over the old range land first, then a new take begins;
    // the position stays (outside the new range it goes to its start)
    const now = this.patNow(pt.len);
    this.finishPatRec();
    const len = this.p.patterns.find(x => x.id === pp.id)?.len ?? pt.len;
    this.patPlay = { ...pp, ...now, from: loopPos(now.from, 0, range, len), range: range ? { a: range.a, b: range.b } : null, grow: false };
    if (this.beginPatRec()) this.patPlay.grow = this.patRec!.grow;
  }
  /** The pattern loop's position now (beats into the pattern); at its start during a count-in. */
  private patPos(len: number, spb: number) {
    const pp = this.patPlay!, el = (performance.now() - pp.t0) / 1000 / spb - pp.count;
    if (pp.grow) return Math.min(Math.max(0, pp.from) + Math.max(0, el), TOTAL_BEATS);
    return loopPos(pp.from, Math.max(0, el), pp.range, len);
  }
  /** The playing loop re-based to now: its position, and the count-in it still has (the
   *  engine keeps counting through Record and range changes; until it ends, the position stays). */
  private patNow(len: number) {
    const count = this.patCount();
    return { t0: performance.now(), from: count > 0 ? this.patPlay!.from : this.patPos(len, this.spb()), count };
  }
  /** Beats of count-in left before the pattern loop starts (0 = none). */
  private patCount() {
    const pp = this.patPlay; if (!pp || pp.count <= 0) return 0;
    return Math.max(0, pp.count - (performance.now() - pp.t0) / 1000 / this.spb());
  }
  /** Where a key lands in the pattern recording: beats counted on from the loop's first pass
   *  (the engine's `PatLoopRec::unwrap`); during the count-in, before the take (dropped). */
  private patRecBeat(): number {
    const pp = this.patPlay!, pt = this.p.patterns.find(x => x.id === pp.id);
    const el = (performance.now() - pp.t0) / 1000 / this.spb() - pp.count;
    if (el < 0 || !pt) return -Infinity;
    if (pp.grow) return Math.max(0, pp.from) + el;
    const { a, b } = loopSpan(pp.range, pt.len), p0 = pp.from >= a && pp.from < b ? pp.from : a;
    return p0 + el;
  }
  /** Begins a pattern recording over the loop that plays, when Record captures notes (engine `begin_pat_take`). */
  private beginPatRec(): boolean {
    const pp = this.patPlay; if (!pp || this.patRec || !this.tr.rec || !this.tr.recNotes) return false;
    const pt = this.p.patterns.find(x => x.id === pp.id); if (!pt) return false;
    const grow = pp.range == null, { a, b } = loopSpan(pp.range, pt.len);
    this.patRec = { id: pp.id, grow, la: grow ? 0 : a, span: b - a, serial: ++this.patRecSerial, done: [], open: [], sent: 0 };
    return true;
  }
  /** Ends the pattern recording: its notes join the pattern as one undo step, the pattern fitted
   *  to whole bars over them; a loop that grew wraps at the pattern's end again (engine `finish_pat_take`). */
  private finishPatRec() {
    const r = this.patRec; if (!r) return;
    const pp = this.patPlay;
    const end = pp && pp.id === r.id ? this.patRecBeat() : -Infinity;
    this.patRec = null;
    const played = [...r.done, ...r.open.map(n => ({ ...n, end: Math.max(n.start, end) }))];
    const pt = this.p.patterns.find(x => x.id === r.id);
    if (pp && r.grow && pt) this.patPlay = { ...pp, ...this.patNow(pt.len), grow: false };
    if (!pt || !played.length) return;
    const notes = patTakeNotes(played, r, this.tr.recQuantize, loops16Of(pt));
    if (!notes.length) return;
    const prev = this.p;
    this.p = applyAll(this.p, [{ op: 'putPattern', pattern: { ...structuredClone(pt), notes: [...pt.notes, ...notes] } }]);
    this.pushUndo(prev, 'Record notes');
    this.changed();
  }

  // ---------- audio device ----------
  async audioHosts() { return [{ id: 'wasapi', name: 'WASAPI' }, { id: 'asio', name: 'ASIO' }]; }
  async audioDevices(host: string) {
    return host === 'asio'
      ? { outputs: ['Focusrite USB ASIO'], inputs: [] }
      : { outputs: this.wasapiOutputPresent ? ['Głośniki (Realtek High Definition Audio)', 'Słuchawki (USB Audio)'] : [], inputs: ['Mikrofon (USB Audio)', 'Line In (Realtek)'] };
  }
  async audioGetConfig() { return { ...this.audio }; }
  async audioSetConfig(cfg: AudioConfig) {
    await delay(80);
    // like the app: a config without recOffsetMs keeps the saved calibration
    cfg = { ...cfg, recOffsetMs: cfg.recOffsetMs ?? this.audio.recOffsetMs ?? 0 };
    const unavailableOutput = cfg.host === 'asio' && (!this.focusritePresent || cfg.output && cfg.output !== 'Focusrite USB ASIO')
      ? cfg.output || 'Focusrite USB ASIO' : null;
    const error = cfg.host === 'wasapi' && !this.wasapiOutputPresent ? 'no output device' : null;
    const running = !unavailableOutput && !error;
    this.audio = { ...this.audio, ...cfg, running, error, unavailableOutput, inputError: null,
      actualRate: running ? cfg.sampleRate ?? 48000 : 0, actualBuffer: running ? cfg.bufferSize ?? 480 : 0,
      latencyMs: running ? Math.round(((cfg.bufferSize ?? 480) * 2 / (cfg.sampleRate ?? 48000)) * 10000) / 10 : 0,
      inputChannels: running ? 2 : 0 };
    this.emit('audio-status', { ...this.audio });
    return { ...this.audio };
  }

  /** Simulates the attached hardware independently of the registered ASIO driver. */
  async setFocusritePresent(present: boolean) {
    this.focusritePresent = present;
    if (!present && this.audio.host === 'asio' && this.audio.running) {
      await this.transportStop();
      await this.transportSet({ rec: false, monitor: false });
      await this.audioSetConfig(this.audio);
    }
  }

  setWasapiOutputPresent(present: boolean) { this.wasapiOutputPresent = present; }

  /** Test hook: the output could not be opened (the engine's status after a WASAPI/ASIO open error); the next `audioSetConfig` opens it again. */
  audioOpenFailed(err: string) {
    this.audio = { ...this.audio, running: false, error: err };
    this.emit('audio-status', { ...this.audio });
  }
  /** Dev tools / tests: the device stops by itself and the audio thread reopens it, as in the app. */
  audioDeviceLost(why = 'The requested device is no longer available') {
    this.audio = { ...this.audio, running: true, error: null, restarts: this.audio.restarts + 1, note: `Audio restarted by itself: ${why}.` };
    this.emit('audio-status', { ...this.audio });
  }

  /** Dev tools / tests: the recording input is unplugged; the app closes it and the output plays on. */
  audioInputLost(why = 'The requested device is no longer available') {
    // like the engine: a take would go on recording silence, so it punches out and stops monitoring
    if (this.tr.rec || this.tr.monitor) void this.transportSet({ rec: false, monitor: false });
    this.audio = { ...this.audio, inputError: `${this.audio.input ?? 'The recording input'} stopped (${why}).` };
    this.emit('audio-status', { ...this.audio });
  }

  async audioMeasureLatency(): Promise<LatencyReport> {
    if (this.tr.playing) throw new Error('Stop playback before measuring the latency.');
    await delay(5200);
    const reportedMs = 21.3, roundTripMs = 25.8;
    return { roundTripMs, reportedMs, suggestedOffsetMs: Math.round((roundTripMs - reportedMs) * 100) / 100, confidence: 0.93 };
  }

  // ---------- MIDI keyboard ----------
  async midiListDevices() { return this.midiPorts.map(d => ({ ...d })); }
  mockMidiInputPorts(ports: MidiDevice[]) { this.midiPorts = structuredClone(ports); }

  async midiListOutputs() { return { devices: this.midiOutPorts.map(d => ({ ...d })), clock: [...this.midiOutClock] }; }

  async midiSetClockPorts(names: string[]) { this.midiOutClock = [...names]; }
  async midiSelectDevice(id: string | null) {
    const before = this.controlStatus();
    const d = id == null ? null : this.midiPorts.find(x => x.id === id) ?? null;
    if (id != null && !d) this.midi = { ...this.midi, connected: null, selected: { id, name: id }, error: `${id} is not connected` };
    else this.midi = { ...this.midi, connected: d && { ...d }, selected: d && { ...d }, error: null };
    const after = this.controlStatus();
    if (before.connected?.id !== after.connected?.id || before.shared !== after.shared) {
      this.controlGeneration++;
      this.controlDown.clear();
    }
    this.emit('midi-status', await this.midiStatus());
    return this.midiStatus();
  }
  private control: MidiTransportConfig = { input: null, bindings: [] };
  private controlGeneration = 0;
  private controlLearn: number | null = null;
  private controlDown = new Set<string>();
  private controlStatus() {
    const { input } = this.control;
    const shared = !input || input.id === this.midi.connected?.id;
    const connected = shared ? this.midi.connected : this.midiPorts.find(d => d.id === input.id) ?? null;
    return { connected, shared, error: !connected && input ? 'Not connected' : null, generation: this.controlGeneration };
  }
  async midiGetTransport() { return structuredClone(this.control); }
  async midiSetTransport(cfg: MidiTransportConfig) {
    const before = this.controlStatus();
    this.control = structuredClone(cfg);
    this.controlLearn = null;
    this.controlGeneration++;
    if (before.connected?.id !== this.controlStatus().connected?.id) this.controlDown.clear();
    this.emit('midi-status', await this.midiStatus());
    return this.midiGetTransport();
  }
  async midiTransportLearn(token: number | null) {
    this.controlLearn = token;
    if (token !== null) this.ccLearnListen = false;
  }
  /** Control-port input fixture. Note On may repeat with no Note Off. */
  sendMidiTransport(button: MidiTransportButton, value = 127) {
    const { connected, shared, generation } = this.controlStatus();
    if (!connected) return;
    if (button.kind === 'cc') {
      if (RESERVED_CCS.includes(button.number)) return;
      const key = JSON.stringify(button);
      if (value < 64) { this.controlDown.delete(key); return; }
      if (this.controlDown.has(key)) return;
      this.controlDown.add(key);
    } else if (value <= 0) return;
    const binding = this.control.bindings.find(b => b.device.id === connected.id
      && b.button.kind === button.kind && b.button.number === button.number && b.button.channel === button.channel);
    const token = this.controlLearn;
    this.controlLearn = null;
    if (binding || token !== null) {
      this.emit('midi-transport', { action: token === null ? binding?.action ?? null : null, token,
        device: { ...connected }, button, shared, generation });
    }
  }
  async midiStatus() { return { ...this.midi, transport: this.controlStatus() }; }
  async midiSetVelocity(fixed: number | null) {
    this.midi = { ...this.midi, fixedVelocity: fixed == null ? null : Math.min(127, Math.max(1, Math.round(fixed))) };
    return this.midiStatus();
  }
  async midiSetVelocityCurve(curve: VelocityCurve) {
    this.midi = { ...this.midi, velocityCurve: sanitizeCurve(curve) };
    return { ...await this.midiStatus(), velocityCurve: { ...this.midi.velocityCurve } };
  }
  /** A mock MIDI key press (velocity 1..127) or release (0), reported as a `midi-note` event. */
  mockMidiKey(key: number, vel: number) {
    const on = vel > 0;
    const out = on ? (this.midi.fixedVelocity ?? mapVelocity(this.midi.velocityCurve, vel)) : 0;
    const note = { key, velocity: out, inVelocity: vel, on };
    this.midi = { ...this.midi, lastNote: note, noteCount: this.midi.noteCount + 1 };
    this.emit('midi-note', { note, count: this.midi.noteCount });
    return out;
  }
  async midiSetTarget(channel: Id | null) {
    this.midi = { ...this.midi, target: channel };
    this.emit('midi-status', await this.midiStatus());
    return this.midiStatus();
  }
  /** Mirrors the engine's `cc_learn_arm`: an anchor is refused for a CC the project holds no
   * enabled binding on, and dropped when a project replaced the one its value was read in
   * (`sinceRevision` is older than the replacement — every edit moves the revision, so
   * equality would drop the anchor of each successful learn). The mock's fake mixer computes
   * values directly, so an accepted anchor is only recorded: tests read it back through
   * `midiCcAnchors`. */
  private replacedAt = 1;
  /** Per CC: the anchor and the binding it is the position of (the engine's `CcAnchor`). */
  private ccAnchors = new Map<number, { value: number; binding: string }>();
  private static ccBinding(m: MidiMap) {
    return JSON.stringify([m.id, m.cc, m.target, m.min, m.max]);
  }
  async armMidiCc(cc: number, anchor: number, sinceRevision: number) {
    if (cc > 127 || !Number.isFinite(anchor)) return;
    if (sinceRevision != null && sinceRevision < this.replacedAt) return;
    const m = (this.p.ccMaps ?? []).find(m => m.enabled && m.cc === cc);
    if (!m) return;
    this.ccAnchors.set(cc, { value: Math.min(1, Math.max(0, anchor)), binding: MockBackend.ccBinding(m) });
  }
  /** As the engine's `sync`: an anchor whose binding is gone or changed (removed, re-learned,
   * undone away) is forgotten at the project change — restoring the binding later does not
   * bring it back. */
  private pruneCcAnchors() {
    for (const [cc, a] of this.ccAnchors) {
      const live = (this.p.ccMaps ?? []).some(m => m.enabled && m.cc === cc && MockBackend.ccBinding(m) === a.binding);
      if (!live) this.ccAnchors.delete(cc);
    }
  }
  /** The anchors the backend currently holds, by CC number (the engine's audio-thread slots). */
  midiCcAnchors(): Record<number, number> {
    this.pruneCcAnchors();
    return Object.fromEntries([...this.ccAnchors].map(([cc, a]) => [cc, a.value]));
  }
  /** Whether the learn banner listens (the app forwards controller moves only then). */
  private ccLearnListen = false;
  async midiLearnListen(on: boolean) { this.ccLearnListen = on; if (on) this.controlLearn = null; }
  /** A controller change "from the keyboard": what the Tauri app emits on `midi-cc` — only
   * while a learn listens, like the app (tests and journeys drive MIDI learn through this). */
  sendMidiCc(cc: number, value: number) {
    if (!this.ccLearnListen) return;
    this.emit('midi-cc', { cc, value });
  }

  // ---------- library ----------
  async libraryList(): Promise<LibraryList> { await delay(); return { kits: this.kits.map(k => ({ ...k })), folders: [...this.folders] }; }
  async libraryInstall(id: string) {
    const kit = this.kits.find(k => k.id === id); if (!kit) throw new Error('no kit');
    let done = 0; const total = kit.bytes;
    const iv = setInterval(() => {
      done = Math.min(total, done + total / 25);
      this.emit('library-progress', { id, done, total });
      if (done >= total) { clearInterval(iv); kit.installed = true; this.emit('keys-status', this.keysNow()); }
    }, 60);
  }
  /** The browser preview has no recordings to load: an instrument that is "installed" (bundled, or its kit
   *  downloaded here) is "ready" while a channel plays it, and silent like every mock instrument. */
  async keysStatus(): Promise<KeysStatus> { await delay(); return this.keysNow(); }
  // the mock never fails a load: a retry reports the status as it is
  async keysRetry(_id: string): Promise<KeysStatus> { await delay(); return this.keysNow(); }
  private keysNow(): KeysStatus {
    // a Hybrid plays its instrument's recordings too
    const used = new Set((this.p.channels ?? []).flatMap(c => (c.kind === 'keys' ? [c.keys.instrument ?? KEYS_DEFAULT_INSTRUMENT] : c.kind === 'hybrid' ? [c.hybrid.instrument ?? KEYS_DEFAULT_INSTRUMENT] : [])));
    return {
      instruments: KEYS_CATALOG.map(i => {
        const installed = i.bundled || !!this.kits.find(k => k.id === i.kit)?.installed;
        const state = !used.has(i.id) ? 'idle' : installed ? 'ready' : 'missing';
        return { ...i, articulations: [...i.articulations], range: [...i.range] as [number, number], auto: i.auto && { ...i.auto }, installed, state, error: null };
      }),
    };
  }
  async libraryFiles(q: { kit?: string; folder?: string }): Promise<LibraryFiles> {
    const r = await this.libraryFilesNow(q);
    for (const f of r.files) this.libGroups.set(f.path, f.group);
    return r;
  }
  /** Like the engine's index: cached answers now, the rest in batches as they are "analysed". */
  async libraryAnalyze(paths: string[]): Promise<SampleAnalyzed[]> {
    await delay(5);
    const now: SampleAnalyzed[] = [];
    for (const p of paths) {
      const c = this.sampleCache.get(p);
      if (c) now.push({ path: p, info: c });
      else if (!this.sampleQueue.includes(p)) this.sampleQueue.push(p);
    }
    const tick = () => {
      const items = this.sampleQueue.splice(0, 24).map(p => {
        const info = mockSampleInfo(p, this.libGroups.get(p) ?? '');
        this.sampleCache.set(p, info);
        return { path: p, info };
      });
      this.emit('library-analysis', { items, pending: this.sampleQueue.length });
      this.sampleTimer = this.sampleQueue.length ? setTimeout(tick, 40) : null;
    };
    if (this.sampleQueue.length && !this.sampleTimer) this.sampleTimer = setTimeout(tick, 40);
    return now;
  }
  async librarySimilar(path: string, among: string[], n = 30) {
    await delay(5);
    const names = [...new Set([path, ...among])].filter(p => this.sampleCache.has(p));
    if (!names.includes(path)) return [];
    const pool = names.map(p => this.sampleCache.get(p)!);
    return mockSimilar(names.indexOf(path), pool, n).map(([i, dist]) => ({ path: names[i], dist }));
  }
  private async libraryFilesNow(q: { kit?: string; folder?: string }): Promise<LibraryFiles> {
    await delay(10);
    // the standard library is listed by its portable paths (the app lists where it is installed; importing either gives `lib:` sources)
    if (q.kit === FACTORY_KIT) return { truncated: false, files: FACTORY_LISTED_FILES.map(f => ({ name: f.name, path: libPath(f.file), group: f.group, root: f.root, ...(f.pitched ? { pitched: true } : {}) })) };
    const root = q.kit ? 'C:\\WAVE\\Library\\' + q.kit : q.folder ?? '';
    const groups: Record<string, string[]> = q.kit === 'wave-keys'
      ? { Pady: ['Warm Pad C', 'Glass Pad Am', 'Choir Pad F'], Akordy: ['Rhodes Chord 1', 'Rhodes Chord 2', 'Piano Stab'], Pętle: ['Keys Loop 120', 'Pad Loop Am-F'] }
      : q.kit === 'wave-fx' ? { Uplightery: ['Riser 8 bar', 'Riser 4 bar'], Impakty: ['Impact Deep', 'Impact Metal'], Szumy: ['White Sweep', 'Vinyl Crackle'] }
      : q.kit ? { Kick: ['Kick 808', 'Kick Punch', 'Kick Deep'], Snare: ['Snare Tight', 'Snare Room', 'Clap 909'], Hats: ['Hat Closed', 'Hat Open', 'Ride'], Loops: ['Drum Loop 128', 'Perc Loop 128', 'Top Loop'] }
      // a user folder as the engine walks it: its own files (no group), then each sub-folder by
      // its path below the folder, in name order
      : {
        '': ['vox_take1', 'vox_take2', 'guitar_di', 'bass_di', 'fx_loop'],
        'Drums\\Kicks': ['Kick Hard', 'Kick Soft'],
        'Drums\\Snares\\Acoustic': ['Snare Room', 'Snare Dry'],
        'Drums\\Snares\\Electronic': ['Snare 909', 'Clap Wide'],
        'Loops\\Drums': ['Drum Loop 128', 'Break 140'],
      };
    return { truncated: false, files: Object.entries(groups).flatMap(([group, names]) => names.map(n => ({ name: n + '.wav', path: root + '\\' + (group ? group + '\\' : '') + n + '.wav', group }))) };
  }
  async libraryAddFolder() { this.folders.push('D:\\Sample packs\\Pack ' + (this.folders.length + 1)); return [...this.folders]; }
  async libraryRemoveFolder(path: string) { this.folders = this.folders.filter(f => f !== path); return [...this.folders]; }

  // ---------- project files ----------
  private resetTo(p: Project, path: string | null) {
    this.patPlay = null; this.patRec = null; // a pattern take never reaches another project
    if (this.vary) void this.sketchClose(this.vary.session);
    // ids start over in a new project: the audio of the previous one must not answer to them
    this.srcMeta.clear(); this.recPeaks.clear();
    this.overriddenAutos.clear(); // overrides of the previous project are gone with it
    this.p = p; this.undoStack = []; this.redoStack = []; this.path = path;
    this.tr = { ...this.tr, playing: false }; this.revision++; this.savedRev = this.revision;
    // as the engine: anchors computed in the replaced project are stale from here on, and
    // the pending ones are gone
    this.replacedAt = this.revision; this.ccAnchors.clear();
    this.emit('state', this.dto());
  }
  private drafts = new Map<string, { savedMs: number; project: Project }>();
  private activeDraft: string | undefined;
  private draftSeq = 0;

  async draftList() {
    return [...this.drafts].reverse().filter(([id]) => id !== this.activeDraft).map(([id, { savedMs, project }]) => ({
      id, savedMs, details: { bpm: project.bpm, tracks: project.tracks.length },
    }));
  }
  async draftKeep(opening?: string) {
    if (this.path || this.revision === this.savedRev) return;
    const id = this.activeDraft ??= String(++this.draftSeq);
    this.drafts.delete(id);
    this.drafts.set(id, { savedMs: Date.now(), project: structuredClone(this.p) });
    if (this.drafts.size > 3) {
      const oldest = [...this.drafts.keys()].find(key => key !== opening && key !== id)!;
      this.drafts.delete(oldest);
    }
  }
  async projectNew(demo?: boolean) {
    // like the engine: a refused reset (recording) keeps the project and its recovery copy
    if (this.rec || this.patRec) throw new Error('recording: stop it first');
    await this.draftKeep();
    this.activeDraft = undefined;
    this.held.clear();
    this.resetTo(demo ? demoProject() : emptyProject(), null); this.recovery = null; return this.dto();
  }
  // the user's templates: named snapshots of whole projects (a same-name save replaces)
  private templates = new Map<string, { savedMs: number; project: Project }>();

  async templateList() {
    return [...this.templates.entries()]
      .sort((a, b) => a[0].toLowerCase().localeCompare(b[0].toLowerCase()) || a[0].localeCompare(b[0]))
      .map(([name, { savedMs, project }]) => ({ name, savedMs, bpm: project.bpm, tracks: project.tracks.length }));
  }
  async templateSave(name: string) {
    const stem = safeFileStem(name.trim());
    if (name.trim() === '' || /^_+$/.test(stem)) throw new Error('template name is empty');
    const key = [...this.templates.keys()].find(k => k.toLowerCase() === stem.toLowerCase()) ?? stem;
    this.templates.set(key, { savedMs: Date.now(), project: structuredClone(this.p) });
  }
  async templateOpen(name: string, ifRevision?: number) {
    // like the engine: a refused reset (recording) keeps the project and its recovery copy
    if (this.rec || this.patRec) throw new Error('recording: stop it first');
    if (ifRevision != null && ifRevision !== this.revision) throw new Error(`${ERR_REVISION_CONFLICT} project changed`);
    const stem = safeFileStem(name.trim());
    const key = [...this.templates.keys()].find(k => k.toLowerCase() === stem.toLowerCase());
    if (!key) throw new Error(`no template named ${name}`);
    await this.draftKeep();
    this.activeDraft = undefined;
    this.held.clear();
    this.resetTo(structuredClone(this.templates.get(key)!.project), null);
    this.revision++; // a template opens unnamed with unsaved content, like a draft
    this.recovery = null;
    this.emit('state', this.dto()); // subscribers saw resetTo's clean clone; the open is dirty
    return this.dto();
  }
  /** Tests: the next native file dialog is dismissed, as when the user presses Cancel. */
  dismissNextDialog = false;
  private dialog(): boolean { const ok = !this.dismissNextDialog; this.dismissNextDialog = false; return ok; }
  async projectOpen(path?: string, ifRevision?: number, draftId?: string, withoutPlugins = false): Promise<OpenResult> {
    if (draftId && draftId === this.activeDraft) return { cancelled: true };
    if (path == null && !draftId && !this.dialog()) return { cancelled: true };
    // the engine's `open_at_revision`: a take in progress first, then the approved revision
    if (this.rec || this.patRec) throw new Error('recording: stop it first');
    if (ifRevision != null && ifRevision !== this.revision) throw new Error(`${ERR_REVISION_CONFLICT} project changed`);
    if (path != null && this.gone.has(path)) throw new Error(`could not open ${path}: the file is not there`);
    const draft = draftId ? this.drafts.get(draftId) : undefined;
    if (draftId && !draft) throw new Error('draft no longer exists');
    await this.draftKeep(draftId);
    // like the engine's hold: a draft opens as usual; a project opened without plugins holds
    // only its own plugins once it is open
    this.held.clear();
    if (draft) {
      this.resetTo(structuredClone(draft.project), null);
      this.activeDraft = draftId;
      this.recovery = null;
      this.revision++;
      this.emit('state', this.dto());
      return { state: this.dto(), warnings: [] };
    }
    this.activeDraft = undefined;
    // a shared project (.zip) unpacks into a folder of its name beside it (engine project_zip::extract)
    const zip = path && /^(.*[\\/])?([^\\/]+)\.zip$/i.exec(path);
    if (zip) path = `${zip[1] ?? ''}${zip[2]}\\${zip[2]}.synkopa`;
    this.resetTo(sketchProject(this.cat), path ?? 'C:\\Users\\michal\\Music\\Demo.synkopa');
    if (withoutPlugins) this.holdProject();
    this.remember(this.path!);
    this.recovery = null;
    return { state: this.dto(), warnings: [] };
  }
  async takeProjectOpenRequests(): Promise<string[]> { return []; }
  // ---------- File → Open recent (app/src/settings.rs `remember` / `forget`) ----------
  /** Newest first, at most 10. The mock pretends a user who has worked on a few songs, one since deleted. */
  private recent: string[] = ['C:\\Users\\michal\\Music\\Demo.synkopa', 'C:\\Users\\michal\\Music\\Night drive.synkopa',
    'D:\\Beats\\2026\\Beat.synkopa', 'C:\\Users\\michal\\Music\\Beat.synkopa', 'E:\\Old\\idea 3.synkopa'];
  /** Files the mock's pretend disk no longer has. */
  private gone = new Set(['E:\\Old\\idea 3.synkopa']);
  private remember(path: string) {
    const key = (p: string) => p.replace(/\\/g, '/').toLowerCase();
    this.recent = [path, ...this.recent.filter(p => key(p) !== key(path))].slice(0, 10);
    this.gone.delete(path);
  }
  async recentProjects(): Promise<RecentProject[]> {
    return this.recent.map(path => {
      const m = /^(.*)[\\/]([^\\/]+?)(\.[^.\\/]+)?$/.exec(path);
      return { path, name: m?.[2] ?? path, dir: m?.[1] ?? '', exists: !this.gone.has(path) };
    });
  }
  async recentForget(path?: string): Promise<void> {
    const key = (p: string) => p.replace(/\\/g, '/').toLowerCase();
    this.recent = path == null ? [] : this.recent.filter(p => key(p) !== key(path));
  }
  async projectSave(saveAs?: boolean, version?: boolean): Promise<SaveResult> {
    // save new version: Name → Name_2 → Name_3 beside the current file (actions.rs next_version_path)
    if (this.path && !saveAs && version) {
      const m = /^(.*[\\/])?(.+?)(\.[^.\\/]+)?$/.exec(this.path)!, v = /^(.+)_(\d{1,6})$/.exec(m[2]);
      this.path = (m[1] ?? '') + (v ? v[1] + '_' + Math.max(2, +v[2] + 1) : m[2] + '_2') + (m[3] ?? '.synkopa');
    }
    if (!this.path || saveAs) {
      if (!this.dialog()) return { cancelled: true };
      this.path = 'C:\\Users\\michal\\Music\\Projekt ' + (1 + (this.revision % 9)) + '.synkopa';
    }
    if (this.activeDraft) this.drafts.delete(this.activeDraft);
    this.activeDraft = undefined;
    this.savedRev = this.revision; this.recovery = null; this.remember(this.path); this.emit('state', this.dto());
    return { path: this.path };
  }

  async projectExportZip(ifRevision: number): Promise<SaveResult> {
    if (!this.dialog()) return { cancelled: true };
    if (this.rec || this.patRec) throw new Error('recording: stop it first');
    if (ifRevision !== this.revision) throw new Error(`${ERR_REVISION_CONFLICT} project changed`);
    return { path: this.path?.replace(/\.(synkopa|wave)$/i, '.zip') ?? 'Song.zip' };
  }

  // ---------- crash recovery (app/src/recovery.rs) ----------
  /** This session's snapshot of the unsaved changes; `path`: the project file they belong to. */
  private recovery: { project: Project; savedMs: number; path: string | null } | null = null;
  /** Snapshots left by sessions that "crashed" (see `simulateCrash`). */
  private orphans = new Map<string, { project: Project; savedMs: number; path: string | null }>();
  /** Like recovery.rs: a snapshot whenever something is unsaved, saved project or not; the project's own file is never written. */
  async recoveryWrite() {
    if (this.revision === this.savedRev) { this.recovery = null; return false; }
    this.recovery = { project: JSON.parse(JSON.stringify(this.p)), savedMs: Date.now(), path: this.path };
    return true;
  }
  async recoveryList() {
    return [...this.orphans].map(([id, o]) => ({ id, savedMs: o.savedMs, ...(o.path ? { project: o.path } : {}) })).sort((a, b) => b.savedMs - a.savedMs);
  }
  async recoveryRestore(id: string) {
    const o = this.orphans.get(id);
    if (!o) throw new Error(`no recovered project \`${id}\``);
    await this.draftKeep();
    this.orphans.delete(id);
    this.activeDraft = undefined;
    this.held.clear();
    this.resetTo(o.project, o.path);
    this.revision++; // unsaved changes: Save writes them to the project (or asks where, for one never saved)
    this.recovery = o;
    this.emit('state', this.dto());
    return { state: this.dto(), warnings: [] };
  }
  async recoveryDiscard(id: string) {
    if (!this.orphans.delete(id)) throw new Error(`no recovered project \`${id}\``);
  }
  /** Tests: the app dies without a normal exit and starts again with an empty project. */
  simulateCrash() {
    if (this.recovery) this.orphans.set(`${1000 + this.orphans.size}-${this.recovery.savedMs}`, this.recovery);
    this.recovery = null;
    this.resetTo(emptyProject(), null);
  }

  private exportAbort = false;
  async exportAudio(opts: ExportAudioOptions): Promise<ExportResult> {
    this.exportAbort = false;
    this.checkExportRange(opts);
    const { from, to } = exportRange(this.p, opts.useLoop, opts.pattern);
    const tail = mockTail(opts);
    // a pattern bounce plays at one constant tempo (the base BPM, like PAT mode)
    const secs = exportSeconds(from, to, this.p.bpm, tail, opts.pattern != null ? undefined : this.p.tempoPoints);
    const name = (this.path ? this.path.replace(/\.(synkopa|wave)$/i, '') : 'C:\\Users\\michal\\Music\\Song') + (opts.format === 'mp3' ? '.mp3' : opts.format === 'flac' ? '.flac' : '.wav');
    // a short offline bounce with the engine's progress reports, so the dialog's readout and cancel work
    if (!(await this.mockBounce(0, 1, name.split(/[\\/]/).pop()!, from, to, 12))) return { cancelled: true };
    this.emit('export-progress', { done: 1, total: 1, name: '', stage: 'done', frac: 1, beat: to, peak: 0, wave: [] });
    const silent = opts.pattern != null ? patternSilent(this.p, opts.pattern) : this.p.clips.length === 0 || this.p.tracks.every(t => t.muted);
    return {
      out: name,
      fromBeat: from,
      toBeat: to,
      tail,
      ...(opts.autoTail ? { autoTail: true, tailLimited: false } : {}),
      stats: {
        seconds: secs,
        sampleRate: opts.sampleRate,
        peakDbfs: silent ? -180 : -3.2,
        rmsDbfs: silent ? -180 : -14.5,
        crestDb: silent ? 0 : 11.3,
        clippedSamples: 0,
        silent,
      },
    };
  }
  /** Like the engine: one file per insert with sound (+ Master), the same names, nothing written when cancelled. */
  async exportStems(opts: ExportStemsOptions): Promise<ExportStemsResult> {
    this.exportAbort = false;
    this.checkExportRange(opts);
    const { from, to } = exportRange(this.p, opts.useLoop, opts.pattern);
    const format = opts.format ?? 'wav';
    const tail = mockTail(opts);
    // a pattern bounce plays at one constant tempo (the base BPM, like PAT mode)
    const secs = exportSeconds(from, to, this.p.bpm, tail, opts.pattern != null ? undefined : this.p.tempoPoints);
    const jobs = [
      ...(opts.includeMaster ? [{ name: 'Master', master: true }] : []),
      ...stemInserts(opts.pattern != null ? patternProject(this.p, opts.pattern) : this.p).map(m => ({ name: m.name.trim() || `Insert ${m.id}`, master: false })),
    ];
    if (!jobs.length) throw new Error('nothing to export: every mixer track is muted or has no sound routed to it');
    const stems = uniqueFileStems(jobs.map(j => j.name));
    const files: Extract<ExportStemsResult, { files: unknown }>['files'] = [];
    for (let i = 0; i < jobs.length; i++) {
      if (!(await this.mockBounce(i, jobs.length, jobs[i].name, from, to, 5))) return { cancelled: true };
      files.push({
        name: jobs[i].name, file: `${stems[i]}.${format}`, master: jobs[i].master,
        stats: { seconds: secs, sampleRate: opts.sampleRate, peakDbfs: -6.1, rmsDbfs: -18.2, crestDb: 12.1, clippedSamples: 0, silent: false },
      });
    }
    this.emit('export-progress', { done: jobs.length, total: jobs.length, name: '', stage: 'done', frac: 1, beat: to, peak: 0, wave: [] });
    const dir = this.path ? this.path.replace(/[\\/][^\\/]*$/, '') : 'C:\\Users\\michal\\Music';
    return { dir, fromBeat: from, toBeat: to, tail, format, files, skipped: [], ...(opts.autoTail ? { autoTail: true, tailLimited: false } : {}) };
  }
  async exportCancel() { this.exportAbort = true; }
  /** Like the engine's video export: the mix bounced once (the dialog shows its progress), then
   *  the encode as a short write stage. Nothing is written in the mock. */
  async exportVideo(opts: ExportVideoOptions): Promise<ExportVideoResult> {
    this.exportAbort = false;
    this.checkExportRange(opts);
    const { from, to } = exportRange(this.p, opts.useLoop, opts.pattern);
    const tail = mockTail(opts);
    // a pattern bounce plays at one constant tempo (the base BPM, like PAT mode)
    const secs = exportSeconds(from, to, this.p.bpm, tail, opts.pattern != null ? undefined : this.p.tempoPoints);
    const container = opts.container ?? 'webm';
    const name = (this.path ? this.path.replace(/\.(synkopa|wave)$/i, '') : 'C:\\Users\\michal\\Music\\Song') + '.' + container;
    if (!(await this.mockBounce(0, 1, name.split(/[\\/]/).pop()!, from, to, 12))) return { cancelled: true };
    const short = name.split(/[\\/]/).pop()!;
    for (let i = 1; i <= 6; i++) {
      await delay(40);
      if (this.exportAbort) return { cancelled: true };
      this.emit('export-progress', { done: 0, total: 1, name: short, stage: 'write', frac: i / 6, beat: to, peak: 0.7, wave: [] });
    }
    this.emit('export-progress', { done: 1, total: 1, name: '', stage: 'done', frac: 1, beat: to, peak: 0, wave: [] });
    const silent = opts.pattern != null ? patternSilent(this.p, opts.pattern) : this.p.clips.length === 0 || this.p.tracks.every(t => t.muted);
    return {
      out: name,
      fromBeat: from,
      toBeat: to,
      tail,
      ...(opts.autoTail ? { autoTail: true, tailLimited: false } : {}),
      container,
      width: opts.resolution === 720 ? (opts.portrait ? 720 : 1280) : opts.portrait ? 1080 : 1920,
      height: opts.resolution === 720 ? (opts.portrait ? 1280 : 720) : opts.portrait ? 1920 : 1080,
      fps: opts.fps ?? 30,
      frames: Math.max(1, Math.round(secs * (opts.fps ?? 30))),
      stats: {
        seconds: secs,
        sampleRate: opts.sampleRate,
        peakDbfs: silent ? -180 : -3.2,
        rmsDbfs: silent ? -180 : -14.5,
        crestDb: silent ? 0 : 11.3,
        clippedSamples: 0,
        silent,
      },
    };
  }
  /** A stand-in path: the mock has no native dialog to open. */
  async pickCoverArt(): Promise<string | null> {
    return 'C:\\Users\\michal\\Pictures\\cover.jpg';
  }
  /** The checks of lib.rs `export_span`: a pattern export names a pattern that exists and has no wrapped tail. */
  private checkExportRange(opts: ExportAudioOptions | ExportVideoOptions) {
    const fmt = ('format' in opts ? opts.format : undefined) ?? 'wav';
    if (fmt === 'flac') {
      const bits = (opts as { wavBits?: number }).wavBits;
      if (bits != null && bits !== 16 && bits !== 24) throw new Error('FLAC bit depth must be 16 or 24');
    }
    const wrap = 'wrapTail' in opts && (opts as { wrapTail?: boolean }).wrapTail === true;
    if (fmt !== 'wav' && wrap) throw new Error('wrap tail requires WAV export');
    if (wrap && opts.autoTail) throw new Error('an automatic tail and a wrapped one exclude each other');
    if (opts.pattern == null) return;
    if (fmt !== 'mp3' && wrap) throw new Error('wrap tail is for a loop of the song, not a pattern export');
    if (!this.p.patterns.some(x => x.id === opts.pattern)) throw new Error('that pattern no longer exists');
  }
  /** One file of a mock export: prepare, `steps` render reports with a growing waveform, write. False when cancelled. */
  private async mockBounce(done: number, total: number, name: string, from: number, to: number, steps: number): Promise<boolean> {
    const SLICES = 240, wave: number[] = new Array(SLICES).fill(0);
    let peak = 0;
    this.emit('export-progress', { done, total, name, stage: 'prepare', frac: 0, beat: from, peak: 0, wave: [...wave] });
    for (let k = 1; k <= steps; k++) {
      await delay(40);
      if (this.exportAbort) return false;
      for (let i = Math.floor((k - 1) * SLICES / steps); i < Math.floor(k * SLICES / steps); i++) {
        // a beat-shaped envelope, quieter for later stems
        const v = (0.35 + 0.5 * Math.exp(-((i * 16 / SLICES) % 1) * 5)) / (1 + done * 0.4);
        wave[i] = Math.round(v * 255);
        peak = Math.max(peak, v);
      }
      this.emit('export-progress', { done, total, name, stage: 'render', frac: k / steps, beat: from + (to - from) * k / steps, peak, wave: [...wave] });
    }
    this.emit('export-progress', { done, total, name, stage: 'write', frac: 1, beat: to, peak, wave: [...wave] });
    await delay(20);
    return !this.exportAbort;
  }

  // ---------- hosted plugins ----------
  private customPluginFolders = new Set<string>();
  /** Like a real scan, only some plugins ship a picture of themselves: here Pro-Q 3. */
  async pluginThumbnail(path: string, _cid: string) {
    if (!path.includes('Pro-Q 3')) return null;
    const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 180"><rect width="320" height="180" fill="#1b2330"/>'
      + '<path d="M0 120 C60 120 80 60 120 60 S170 140 210 120 S280 90 320 95" stroke="#f0c040" stroke-width="3" fill="none"/>'
      + '<circle cx="120" cy="60" r="7" fill="#4fa3ff"/><circle cx="210" cy="120" r="7" fill="#ff6a8a"/><circle cx="285" cy="92" r="7" fill="#5fd08a"/></svg>';
    return 'data:image/svg+xml;base64,' + btoa(svg);
  }
  async pluginSearchFolders(path?: string, remove = false) {
    const standard = ['/usr/lib/vst3', '/usr/local/lib/vst3'];
    if (path && remove) this.customPluginFolders.delete(path);
    else if (path && !standard.includes(path)) this.customPluginFolders.add(path);
    return { supported: true, standard, custom: [...this.customPluginFolders] };
  }
  // Dev/test fixtures; a normal mock session does not invent scan problems.
  scanProblems: PluginScanProblem[] = [];
  private recoveredPlugins: PluginInfo[] = [];
  async pluginScan(rescan: boolean, retry?: PluginScanTarget): Promise<PluginScan> {
    await delay(rescan || retry ? 600 : 20);
    if (retry) {
      const problem = this.scanProblems.find(it => it.format === retry.format && it.path === retry.path);
      if (!problem) throw new Error('This plugin is no longer listed as a scan problem.');
      // A reported refusal remains visible; the fixture with no reason recovers.
      if (!problem.reason) {
        this.scanProblems = this.scanProblems.filter(it => it !== problem);
        const name = problem.path.split(/[\\/]/).at(-1)?.replace(/\.[^.]+$/, '') ?? problem.path;
        this.recoveredPlugins.push({ ...retry, cid: name, name, vendor: 'Test vendor', category: 'Instrument' });
      }
    }
    const mk = mockVst3;
    const lv2 = Object.entries(MOCK_LV2).map(([cid, p]): PluginInfo => ({ format: 'lv2', cid, name: p.name, vendor: p.vendor, category: p.category, path: '/usr/lib/lv2/' + p.bundle, ...(p.unsupported ? { unsupported: p.unsupported } : {}) }));
    return {
      plugins: [...this.storePlugins('effect'), mk('Pro-Q 3', 'FabFilter', 'Fx|EQ'), mk('Pro-C 2', 'FabFilter', 'Fx|Dynamics'), mk('Valhalla VintageVerb', 'Valhalla DSP', 'Fx|Reverb'),
        mk('Decapitator', 'Soundtoys', 'Fx|Distortion'), mk('EchoBoy', 'Soundtoys', 'Fx|Delay'), mk('OTT', 'Xfer Records', 'Fx|Dynamics'), mk('Serum FX', 'Xfer Records', 'Fx'),
        mockClap('Dragonfly Room', 'Michael Willis', 'audio-effect | reverb', 'org.dragonfly.room'), ...lv2],
      instruments: [...MOCK_INSTRUMENTS.map(([name, vendor, category]) => mk(name, vendor, category)), ...MOCK_CLAP_INSTRUMENTS, ...this.storePlugins('instrument'), ...this.recoveredPlugins],
      unavailable: {},
      problems: [...this.scanProblems],
    };
  }
  /** What the Plugin Store installed, as the scan finds it (a bundle counts as an effect). */
  private storePlugins(kind: 'instrument' | 'effect'): PluginInfo[] {
    return MOCK_STORE.filter(p => this.storeInstalled.has(p.id) && (kind === 'instrument') === (p.kind === 'instrument'))
      .map(p => mockVst3(p.name, p.developer, kind === 'instrument' ? 'Instrument|Synth' : 'Fx'));
  }
  storeInstalled = new Map<string, string>();
  private storeCancelled = false;
  private storeBusy = false;
  /** `?offline` in the URL: the catalog cannot be downloaded and the saved copy is shown. */
  async storeCatalog(_refresh: boolean): Promise<StoreCatalog> {
    await delay(_refresh ? 400 : 80);
    return mockStoreCatalog(this.storeInstalled, this.stemsOffline ? 'the plugin catalog could not be downloaded: io: offline' : null);
  }
  async storeInstall(id: string): Promise<StoreCatalog> {
    const p = MOCK_STORE.find(x => x.id === id);
    if (!p) throw new Error(`${id} is not in the plugin catalog`);
    if (!p.download) throw new Error(`${p.name} is not available for this computer`);
    if (p.download.kind !== 'archive') throw new Error(`${p.name} installs with its own installer: open its download page`);
    if (this.storeBusy) throw new Error('another plugin is installing');
    this.storeBusy = true; this.storeCancelled = false;
    try {
      const total = p.download.size ?? 1;
      for (let k = 0; k <= 10; k++) {
        if (this.storeCancelled) { this.emit('store-progress', { id, done: 0, total: 0, error: 'install cancelled' }); throw new Error('install cancelled'); }
        if (this.stemsOffline) { this.emit('store-progress', { id, done: 0, total: 0, error: 'download failed: io: offline' }); throw new Error('download failed: io: offline'); }
        this.emit('store-progress', { id, done: Math.round(total * k / 10), total });
        await delay(60);
      }
      this.storeInstalled.set(id, p.version);
      return mockStoreCatalog(this.storeInstalled, null);
    } finally { this.storeBusy = false; }
  }
  async storeCancel() { this.storeCancelled = true; }
  async storeUninstall(id: string): Promise<StoreCatalog> {
    if (!this.storeInstalled.delete(id)) throw new Error(`${id} was not installed by the Plugin Store`);
    return mockStoreCatalog(this.storeInstalled, null);
  }
  async storeOpen(id: string, which: StoreLink) {
    const p = MOCK_STORE.find(x => x.id === id);
    if (!p && which !== 'list') throw new Error(`${id} is not in the plugin catalog`);
    const has = which === 'list' || which === 'download' || (which === 'homepage' ? p!.hasHomepage : which === 'source' ? p!.hasSource : p!.hasDonate);
    if (!has) throw new Error(`${p!.name} has no ${which} link`);
    const url = which === 'list' ? 'https://miskibin.github.io/awesome-free-vst/' : `https://miskibin.github.io/awesome-free-vst/#${id}`;
    try { window.open(url, '_blank', 'noopener'); } catch { /* no window */ }
  }
  /** A loaded hosted plugin by id, like the engine's handles: an effect slot, or a plugin channel that loaded. */
  private hosted(id: Id): PluginRef | undefined {
    const fx = this.p.inserts.flatMap(m => m.fx).find(f => f.id === id);
    if (fx?.type === 'plugin') return fx.plugin;
    const ch = (this.p.channels ?? []).find(c => c.id === id);
    return ch?.kind === 'plugin' && !this.fxErrors()[id] ? ch.plugin : undefined;
  }
  /** Like the engine: a plugin's own window under Synkopa's header (`label`), pinned on top when `pinned`; WAVE Demo Synth has none (plugins.rs `NO_EDITOR`). */
  async pluginEditor(fxId: Id, open: boolean, label?: { title: string; subtitle: string }, pinned?: boolean, keysToPlugin?: boolean, docked?: boolean) {
    const pl = this.hosted(fxId);
    if (!pl) throw new Error(`${fxId} is not a loaded plugin effect or instrument`);
    if (open && /demo synth/i.test(pl.name)) throw new Error(ERR_NO_EDITOR + ' this plugin has no window of its own; its parameters are listed below');
    if (open) {
      if (!this.editors.has(fxId)) this.editorKeys.set(fxId, !!keysToPlugin);
      this.editors.set(fxId, label ?? { title: '', subtitle: '' });
      this.editorPins.set(fxId, !!pinned);
      this.editorDocks.set(fxId, docked ?? true);
    } else this.closeEditorWindow(fxId);
    // like the real window: opening (or bringing forward) shows a hidden one
    if (open) this.editorHidden.delete(fxId);
  }
  private editorHeaders = new Map<Id, PluginStrip | null>();
  private editorHidden = new Set<Id>();
  private editorPos = new Map<Id, { x: number; y: number }>();
  /** Like the engine: the strip is kept for the tag, shown by its window now or when it opens. */
  async pluginHeaderState(fxId: Id, state: PluginStrip | null) { this.editorHeaders.set(fxId, state ? structuredClone(state) : null); }
  /** The mock's plugin windows are 600 x 400 at their place (default 300, 120), in a 1600 x 900 main window. */
  async pluginEditorRect(fxId: Id) {
    if (!this.editors.has(fxId)) return null;
    const p = this.editorPos.get(fxId) ?? { x: 300, y: 120 };
    return { rect: { ...p, w: 600, h: 400 }, view: { w: 1600, h: 900 } };
  }
  async pluginEditorShow(fxId: Id, visible: boolean, at?: { x: number; y: number }) {
    if (!this.editors.has(fxId)) return false;
    if (at) this.editorPos.set(fxId, { ...at });
    if (visible) this.editorHidden.delete(fxId); else this.editorHidden.add(fxId);
    return true;
  }
  private editorFlipped = new Set<Id>();
  /** The mock's windows always flip: docked, the settings window covers the frame's
   * whole rect with a title bar of its own; undocked (`screen`), the reply's rect is
   * in screen coordinates for a window of its own. */
  async pluginEditorFlip(fxId: Id, flipped: boolean) {
    if (!this.editors.has(fxId)) return null;
    if (flipped) this.editorFlipped.add(fxId); else this.editorFlipped.delete(fxId);
    const p = this.editorPos.get(fxId) ?? { x: 300, y: 120 };
    if (!(this.editorDocks.get(fxId) ?? true)) return { screen: true, rect: { x: p.x, y: p.y, w: 600, h: 400 }, hh: 42, view: { w: 1600, h: 900 } };
    return { rect: { x: p.x, y: p.y, w: 600, h: 400 }, view: { w: 1600, h: 900 } };
  }
  /** A flipped docked window's DOM panel drags the hidden frame: it takes the position. */
  async pluginEditorMove(fxId: Id, at: { x: number; y: number }) {
    if (!this.editors.has(fxId)) return false;
    this.editorPos.set(fxId, { ...at });
    return true;
  }
  /** The settings panel's float button: undock the plugin window (it unflips, like the header's). */
  async pluginEditorDock(fxId: Id, docked: boolean) {
    if (!this.editors.has(fxId)) return false;
    this.editorDocks.set(fxId, docked);
    if (this.editorFlipped.delete(fxId)) this.emit('plugin-view', { id: fxId });
    this.emit('plugin-dock', { id: fxId, docked });
    return docked;
  }
  /** Test hook: what the strip in the header of `fxId`'s window shows (undefined: never pushed). */
  editorHeader(fxId: Id) { return this.editorHeaders.get(fxId); }
  /** Test hook: whether the plugin window is open but hidden (behind Synkopa's settings window). */
  editorIsHidden(fxId: Id) { return this.editorHidden.has(fxId); }
  /** Test hook: where the plugin window is (logical client coordinates). */
  editorAt(fxId: Id) { return this.editorPos.get(fxId) ?? { x: 300, y: 120 }; }
  /** Test hook: whether the plugin window is flipped to its settings view. */
  editorIsFlipped(fxId: Id) { return this.editorFlipped.has(fxId); }
  /** Test hook: the user did something on the strip of a plugin window's header (`plugin-chan`). */
  pressEditorChan(ev: PluginChan) { this.emit('plugin-chan', ev); }
  private editorKeys = new Map<Id, boolean>();
  private typingForPlugins = false;
  private typingScaleForPlugins = false;
  async pluginTypingKeys(on: boolean, scale?: boolean) { this.typingForPlugins = on; this.typingScaleForPlugins = !!scale; }
  /** Test hook: whether a plugin window sends every key to its plugin (undefined when closed). */
  editorKeysToPlugin(fxId: Id) { return this.editorKeys.get(fxId); }
  /** Test hook: the keyboard button in a plugin window's header (toggles, like the real header). */
  pressEditorKeys(fxId: Id) { const on = !this.editorKeys.get(fxId); this.editorKeys.set(fxId, on); this.emit('plugin-keys', { id: fxId, toPlugin: on }); }
  /** Test hook: a key pressed or released in the plugin window `fxId` while it has the focus. Like the
   *  engine (crates/plugin-windows/src/keys.rs), Synkopa takes only its keys and only while the window's
   *  keyboard button is off; a taken press is followed by its release. Returns whether Synkopa took it. */
  pluginWindowKey(fxId: Id, code: string, down: boolean, mods: { shift?: boolean; ctrl?: boolean; alt?: boolean } = {}) {
    if (!this.editors.has(fxId)) return false;
    const { shift = false, ctrl = false, alt = false } = mods;
    let id = fxId;
    if (!down) {
      const owner = this.pluginKeysHeld.get(code);
      if (owner == null) return false;
      id = owner;
      this.pluginKeysHeld.delete(code);
    } else {
      if (this.pluginKeysHeld.has(code)) return true; // auto-repeat: swallowed, not reported
      if (this.editorKeys.get(fxId) || !mockTakesKey(code, shift, ctrl, alt, this.typingForPlugins, this.typingScaleForPlugins)) return false;
      this.pluginKeysHeld.set(code, fxId);
    }
    const key = code.startsWith('Key') ? code.slice(3).toLowerCase() : code.startsWith('Digit') ? code.slice(5) : code === 'Space' ? ' ' : code;
    this.emit('plugin-key', { id, code, key, down, shift, ctrl, alt });
    return true;
  }
  /** Test hook: the focused plugin window lost the focus: every key it took is released. */
  pluginWindowBlur(fxId: Id) {
    for (const [code, id] of this.pluginKeysHeld) if (id === fxId) this.pluginWindowKey(fxId, code, false);
  }
  private pluginKeysHeld = new Map<string, Id>();
  private editors = new Map<Id, { title: string; subtitle: string }>();
  private editorPins = new Map<Id, boolean>();
  private editorDocks = new Map<Id, boolean>();
  async pluginEditorOpen(fxId: Id) { return this.editors.has(fxId); }
  /** Like the engine: the mock's sessions always exit cleanly, so nobody is ever a suspect. */
  async pluginCrashSuspects(): Promise<PluginCrashSuspect[]> { return []; }
  /** Test hook: the project the last (pretend) session closed on while opening it. */
  openingCrashPath: string | null = null;
  async openingCrash() { return this.openingCrashPath; }
  async openingCrashDismiss() { this.openingCrashPath = null; }
  /** A project opened without plugins: its own plugins (slot, format, role, class id, path — the
   *  engine's key) still held; a plugin added afterwards is not among them. Empty: no hold. */
  private held = new Set<string>();
  private heldKey = (id: Id, p: PluginRef, instrument: boolean) => `${id}|${p.format}|${instrument ? 'inst' : 'fx'}|${p.cid}|${p.path}`;
  /** The engine's `hold_project`: every plugin of the open project. */
  private holdProject() {
    this.held = new Set([
      ...(this.p.channels ?? []).flatMap(c => (c.kind === 'plugin' ? [this.heldKey(c.id, c.plugin, true)] : [])),
      ...this.p.inserts.flatMap(m => m.fx).flatMap(f => (f.type === 'plugin' && f.plugin ? [this.heldKey(f.id, f.plugin, false)] : [])),
    ]);
  }
  async pluginBlock(_format: string, _path: string) { /* nothing to block in the mock */ }
  /** Plugins loaded although the safety check refused them (the engine keeps this per user, not per project). */
  private trusted = new Set<string>();
  async pluginLoadAnyway(fxId: Id) {
    await delay();
    const f = this.p.inserts.flatMap(m => m.fx).find(x => x.id === fxId);
    const c = (this.p.channels ?? []).find(x => x.id === fxId);
    const plugin = f?.plugin ?? (c?.kind === 'plugin' ? c.plugin : undefined);
    if (!plugin) throw new Error(`no plugin effect or plugin channel has id ${fxId}`);
    this.trusted.add(plugin.cid);
    this.held.delete(this.heldKey(fxId, plugin, !f));
    // not an edit: the state is sent again without a new revision
    this.emit('state', this.dto());
  }
  /** Test hook: the output ran dry `n` times (a late callback or a driver xrun in the engine). */
  mockUnderrun(n = 1) { this.underrunTotal += n; }
  /** Test hook: the header a plugin window shows (undefined when closed). */
  editorLabel(fxId: Id) { return this.editors.get(fxId); }
  /** Test hook: whether the plugin's window is pinned on top (undefined when closed). */
  editorPinned(fxId: Id) { return this.editorPins.get(fxId); }
  /** Test hook: the user closed the plugin's window with its X. */
  closeEditorWindow(fxId: Id) {
    this.pluginWindowBlur(fxId);
    this.editors.delete(fxId);
    this.editorPins.delete(fxId);
    this.editorKeys.delete(fxId);
    this.editorDocks.delete(fxId);
    this.editorHidden.delete(fxId);
  }
  /** Test hook: the gear in a plugin window's header. */
  pressEditorSettings(fxId: Id) { this.emit('plugin-settings', { id: fxId }); }
  /** Test hook: the plugin-view icon in a plugin window's header (back from the settings view). */
  pressEditorView(fxId: Id) { this.emit('plugin-view', { id: fxId }); }
  /** Test hook: the pin in a plugin window's header (toggles, like the real header). */
  pressEditorPin(fxId: Id) { const pinned = !this.editorPins.get(fxId); this.editorPins.set(fxId, pinned); this.emit('plugin-pin', { id: fxId, pinned }); }
  /** Test hook: the dock button in a plugin window's header (toggles, like the real header). */
  pressEditorDock(fxId: Id) { const docked = !(this.editorDocks.get(fxId) ?? true); this.editorDocks.set(fxId, docked); this.emit('plugin-dock', { id: fxId, docked }); }
  editorDocked(fxId: Id) { return this.editorDocks.get(fxId); }
  async pluginState(fxId: Id): Promise<string> {
    if (!this.hosted(fxId)) throw new Error(`${fxId} is not a loaded plugin effect or instrument`);
    // the mock's "state" is its parameter values
    return btoa(JSON.stringify((this.plugParams.get(fxId) ?? []).map(p => [p.id, p.value])));
  }
  async pluginParams(fxId: Id): Promise<PluginParam[]> {
    const fx = { plugin: this.hosted(fxId) };
    if (!fx.plugin) throw new Error(`${fxId} is not a loaded plugin effect or instrument`);
    const lv2 = fx.plugin.format === 'lv2' ? MOCK_LV2[fx.plugin.cid] : undefined;
    if (fx.plugin.format === 'lv2') {
      if (!lv2 || lv2.unsupported) throw new Error(`effect ${fxId} is not a loaded plugin`);
      const real = this.lv2Real.get(fxId) ?? new Map(lv2.ports.map(s => [s.id, s.def]));
      this.lv2Real.set(fxId, real);
      return lv2.ports.map(s => lv2Param(s, real.get(s.id) ?? s.def));
    }
    if (!this.plugParams.has(fxId)) {
      const names = ['Input', 'Output', 'Mix', 'Drive', 'Tone', 'Attack', 'Release', 'Threshold', 'Ratio', 'Width', 'Low', 'High'];
      this.plugParams.set(fxId, names.map((name, i) => { const v = ((hash(name + fxId) % 100) / 100); return { id: i, name, value: v, def: 0.5, display: (v * 100).toFixed(0) + ' %' }; }));
    }
    return structuredClone(this.plugParams.get(fxId)!);
  }
  async pluginSetParam(fxId: Id, id: number, value: number) {
    if (!(value >= 0 && value <= 1)) throw new Error('plugin parameter values are normalised 0..1');
    const fx = { plugin: this.hosted(fxId) };
    if (!fx.plugin) throw new Error(`${fxId} is not a loaded plugin effect or instrument`);
    if (fx.plugin.format === 'lv2') {
      await this.pluginParams(fxId);
      const spec = MOCK_LV2[fx.plugin.cid]?.ports.find(s => s.id === id);
      if (!spec) throw new Error(`${fx.plugin.name} has no parameter ${id}`);
      this.lv2Real.get(fxId)!.set(id, fromNormalized(spec, value));
      return;
    }
    const p = this.plugParams.get(fxId)?.find(x => x.id === id);
    if (p) { p.value = value; p.display = (value * 100).toFixed(0) + ' %'; }
  }
  async pluginRestart(fxId: Id) {
    if (!this.hosted(fxId)) throw new Error(`${fxId} is not a loaded plugin effect or instrument`);
    this.dead.delete(fxId);
  }
  async pluginStatus(fxId: Id): Promise<PluginStatus> {
    if (!this.hosted(fxId)) throw new Error(`${fxId} is not a loaded plugin effect or instrument`);
    const dead = this.dead.has(fxId);
    return { isolated: true, alive: !dead, late: 0, died: dead ? 1 : 0, restarts: 0, lastError: '' };
  }

  private readonly upd = new MockUpdates((done, total) => this.emit('update-progress', { done, total }));
  appInfo() { return this.upd.appInfo(); }
  updateCheck() { return this.upd.updateCheck(); }
  updateDownload() { return this.upd.updateDownload(); }
  updateInstall() { return this.upd.updateInstall(); }
  updateSetAuto(on: boolean) { return this.upd.updateSetAuto(on); }
  private ignoreCertErrors = false;
  async netIgnoreCertErrors() { return this.ignoreCertErrors; }
  async netSetIgnoreCertErrors(on: boolean) { this.ignoreCertErrors = on; }
  async metronomeSound(sound?: MetronomeSound): Promise<MetronomeSound> {
    const key = 'synkopa.metronomeSound';
    if (sound) {
      localStorage.setItem(key, sound);
      return sound;
    }
    const saved = localStorage.getItem(key);
    return saved === 'wood' || saved === 'softPulse' ? saved : 'classic';
  }
  private programVol = VOL_UNITY;
  async programVolume() { return this.programVol; }
  private globalMaps: MidiMap[] = [];
  private selChan: Id | null = null;
  async globalMidiMaps() { return this.globalMaps; }
  async setGlobalMidiMaps(maps: MidiMap[]) {
    // like the engine: the whole batch refuses when a target cannot be global, then the
    // list normalizes (bad/reserved CCs drop, endpoints clamp, one per CC, the cap holds)
    for (const m of maps) {
      if (!isGlobalTarget(m.target)) throw new Error(`cc ${m.cc}: this target cannot be a global link`);
    }
    const out: MidiMap[] = [];
    for (const m of maps) {
      if (m.cc > 127 || RESERVED_CCS.includes(m.cc)) continue;
      const a = Number.isFinite(m.min) ? m.min : 0;
      const b = Number.isFinite(m.max) ? m.max : 1;
      const found = out.find(x => x.cc === m.cc);
      const norm: MidiMap = { ...m, min: Math.min(1, Math.max(0, a)), max: Math.min(1, Math.max(0, b)), timeMs: Math.min(MAX_CC_SMOOTH_MS, m.timeMs ?? 0) };
      if (found) Object.assign(found, norm);
      else out.push(norm);
    }
    out.length = Math.min(out.length, MAX_CC_MAPS);
    this.globalMaps = out;
    return out;
  }
  async setSelectedChannel(id: Id | null) { this.selChan = id; }
  /** Test/inspection hook: the channel the global links' selected-channel targets address. */
  selectedChannel() { return this.selChan; }
  async setProgramVolume(vol: number, _save: boolean) {
    this.programVol = Number.isFinite(vol) ? Math.min(1, Math.max(0, vol)) : VOL_UNITY;
    return this.programVol;
  }
  updateMarkSeen(version: string) { return this.upd.updateMarkSeen(version); }
  openReleasePage(version?: string | null) { return this.upd.openReleasePage(version); }
  async openAsk(service: AskService, prompt: string | null) {
    // like links::ask_url: a ChatGPT question must fit in the link
    const url = askUrl(service, prompt);
    if (!url) throw new Error(`the question is too long for a link (> ${MAX_ASK_URL} characters)`);
    try { window.open(url, '_blank', 'noopener'); } catch { /* no window */ }
  }
  async openDocs() {
    window.open(DOCS_URL, '_blank', 'noopener');
  }
  async openDiscord() {
    try { window.open(DISCORD_URL, '_blank', 'noopener'); } catch { /* no window */ }
  }
  async openSourceCode() {
    try { window.open(REPO_URL, '_blank', 'noopener'); } catch { /* no window */ }
  }
  async cliStatus() { return { installed: false, command: 'synkopa', path: null, note: t('d.mock.nocli') }; }

  async on<K extends keyof EventMap>(ev: K, cb: (p: EventMap[K]) => void) {
    let s = this.listeners.get(ev); if (!s) this.listeners.set(ev, s = new Set());
    const f = cb as (p: unknown) => void; s.add(f);
    return () => { s!.delete(f); };
  }
  async onOsDrop(cb: (e: OsDropEvent) => void) {
    const over = (e: DragEvent) => { if (e.dataTransfer && [...e.dataTransfer.types].includes('Files')) { e.preventDefault(); cb({ type: 'over', paths: [], x: e.clientX, y: e.clientY }); } };
    const leave = (e: DragEvent) => { if (!e.relatedTarget) cb({ type: 'leave', paths: [], x: 0, y: 0 }); };
    const drop = (e: DragEvent) => {
      e.preventDefault();
      const files = [...(e.dataTransfer?.files ?? [])].filter(f => f.type.startsWith('audio') || /\.(wav|mp3|ogg|flac|m4a|aif+|synkopa|zip)$/i.test(f.name));
      cb({ type: 'drop', paths: files.map(f => f.name), x: e.clientX, y: e.clientY });
    };
    window.addEventListener('dragover', over); window.addEventListener('dragleave', leave); window.addEventListener('drop', drop);
    return () => { window.removeEventListener('dragover', over); window.removeEventListener('dragleave', leave); window.removeEventListener('drop', drop); };
  }
  setTitle(title: string) { document.title = title; }
  /** The browser closes a popup itself (`window.close()` in state/detach.ts): nothing more to do. */
  async closeDetached(_id: string) { /* closed by the page */ }
  /** A browser popup is not zoomed apart from its page: the CSS zoom the main document carries is mirrored into it (state/detach.ts). */
  async setDetachedZoom(_z: number) { /* nothing to zoom */ }

  /** Dev helper: a sung vocal take on the Vocal track and a vocal chain on its insert. */
  async addDemoVocal() {
    const r = await this.importAudio({ paths: ['Vocal take 1.wav'], track: this.vocalTrack(), beat: 0 });
    const ins = this.p.inserts.find(m => m.name === 'Vocal') ?? this.p.inserts[6];
    const mk = (type: Fx['type']) => newFx(this.cat, this.p.nextId++, type as never, this.p.bpm);
    const eq = ins.fx.find(f => f.type === 'eq');
    if (eq?.bands) {
      eq.bands.push({ on: true, type: 'peak', f: 5200, g: 0, q: 2.2, slope: 12, place: 'stereo', dynamic: { range: -6, thr: -40 } });
      eq.bands.push({ on: true, type: 'highshelf', f: 9000, g: 2.5, q: 0.71, slope: 12, place: 'side' });
    }
    const fx = ins.fx.filter(f => f.type !== 'comp');
    ins.fx = [mk('tune'), ...fx.filter(f => f.type === 'eq'), mk('deess'), mk('fet'), ...fx.filter(f => f.type !== 'eq')];
    this.changed();
    return r;
  }

  /**
   * Dev helper: five sung takes of a 4-bar phrase on the Vocal track, as if loop-recorded
   * over bars 9–12 (what `finishRec` produces), so take lanes can be tried without a mic.
   */
  async addDemoTakes(track = this.vocalTrack(), from = 32, bars = 4) {
    const prev = structuredClone(this.p), spb = this.spb(), len = bars * 4, dur = len * spb, landed: [Id, number, number][] = [];
    for (let k = 0; k < 5; k++) {
      const id = this.p.nextId++;
      const src: MockSource = { id, name: 'Take ' + (++this.takeN), color: '#d9678f', path: 'recordings/take' + this.takeN + '.wav', dur, sr: 48000, ch: 1, peakDb: -6, seed: 7100 + k * 13, vocal: true };
      this.srcMeta.set(id, src); this.p.sources.push(strip(src));
      landed.push([id, from, len]);
    }
    landTakes(this.p, Math.min(track, this.p.tracks.length - 1), landed, () => this.p.nextId++);
    this.pushUndo(prev); this.changed();
  }

  /** Dev helper: two audio loops on the vocal track (free of pattern clips in every starting project). */
  async addDemoAudio() {
    await this.importAudio({ paths: ['Pad Loop Am-F.wav'], track: this.vocalTrack(), beat: 32 });
    await this.importAudio({ paths: ['Perc Loop.wav'], track: this.vocalTrack(), beat: 64 });
  }
  /** Index of the track named "Vocal" (the armed one in the demo), else the sixth. */
  private vocalTrack() { const i = this.p.tracks.findIndex(t => t.name === 'Vocal'); return i >= 0 ? i : Math.min(5, this.p.tracks.length - 1); }
}

function strip(s: MockSource): Source {
  const { seed: _s, trimFrom: _t, ...rest } = s; void _s; void _t;
  return rest;
}
void BUILTIN;

/** crates/plugin-windows/src/keys.rs `takes`: the keys Synkopa answers in a focused plugin window. */
const MOCK_PIANO_KEYS = new Set(['KeyZ', 'KeyS', 'KeyX', 'KeyD', 'KeyC', 'KeyV', 'KeyG', 'KeyB', 'KeyH', 'KeyN', 'KeyJ', 'KeyM', 'Comma', 'KeyL', 'Period', 'Semicolon', 'Slash',
  'KeyQ', 'Digit2', 'KeyW', 'Digit3', 'KeyE', 'KeyR', 'Digit5', 'KeyT', 'Digit6', 'KeyY', 'Digit7', 'KeyU', 'KeyI', 'Digit9', 'KeyO', 'Digit0', 'KeyP', 'BracketLeft', 'Equal', 'BracketRight']);
/** engine `plugin-windows` `SCALE_KEYS`: the song scale layout's note keys (its three letter rows). */
const MOCK_SCALE_KEYS = new Set(['KeyZ', 'KeyX', 'KeyC', 'KeyV', 'KeyB', 'KeyN', 'KeyM', 'Comma', 'Period', 'Slash',
  'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyG', 'KeyH', 'KeyJ', 'KeyK', 'KeyL', 'Semicolon', 'Quote',
  'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyT', 'KeyY', 'KeyU', 'KeyI', 'KeyO', 'KeyP', 'BracketLeft', 'BracketRight']);
function mockTakesKey(code: string, shift: boolean, ctrl: boolean, alt: boolean, typing: boolean, scale = false): boolean {
  const plain = !ctrl && !alt;
  const note = scale ? MOCK_SCALE_KEYS.has(code) : MOCK_PIANO_KEYS.has(code);
  if (typing && plain && (note || code === 'PageUp' || code === 'PageDown')) return true;
  if (code === 'Space') return plain && !shift;
  if (code === 'KeyT' || code === 'KeyH') return ctrl && !alt && !shift;
  if (code === 'KeyS') return ctrl && !alt;
  if (['F5', 'F6', 'F7', 'F9'].includes(code)) return plain;
  return false;
}
