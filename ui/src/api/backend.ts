// Typed wrappers over the Tauri commands/events in docs/architecture.md.
// When `window.__TAURI_INTERNALS__` is absent (plain browser) the in-browser mock is used.
import type { AskService } from '../lib/askLink';
import { Channel, invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { BeatRange } from '../lib/patLoop';
import type { MidiMap, MidiTransportConfig, MidiTransportEvent,
  ClipSample, PreviewWave,
  AudioConfig, AudioDevices, AudioHost, AudioStatus, LatencyReport, Catalog, CliStatus, ExportAudioOptions, ExportProgress, ExportResult, ExportStemsOptions, ExportStemsResult, ExportVideoOptions, ExportVideoResult, F0ModelStatus, FxChainLoadResult, FxChainPreset, Id, ImportResult, MidiExportResult, MidiImportArgs, MidiImportResult, MidiInfo, MusicXmlExportResult, MusicXmlImportArgs, MusicXmlImportResult, MusicXmlInfo, Relinked, RelinkSearch, StaffViewArgs, StaffViewResult,
  KeysStatus, LibraryFiles, LibraryList, LibraryProgress, SampleAnalysisBatch, SampleAnalyzed, ProjectKey, Melody, MelodyChannel, MidiDevice, MidiNoteEvent, MidiOutputs, MidiStatus, VelocityCurve, ModelProgress, AppInfo, UpdateInfo, UpdateProgress, MusicAnalysis, MetronomeSound, AutoVocalPlan, AutoVocalResult, AutoVocalStyle, MasterListenResult, Op, OpenResult, PitchAnalysis, ProjectTemplate, RecentDraft, RecentProject, PitchTarget, RecoveredProject, RefTune, SaveResult, StateDto, TransportDto, PluginFolders, PluginScan, PluginScanTarget, PluginParam, PluginCrashSuspect, PluginStatus, StoreCatalog, StoreLink,
  AudioToMidiArgs, AudioToMidiResult, RenderVoiceResult, VoiceBanksResult, ExtractStemsResult, StemId, StemModelStatus, StemsProgress,
  CleanupAnalysis, CleanupApplyResult, CleanupModelStatus, CleanupProgress, CleanupSettings,
  ChordAnalysis, ChordDetail, ChordModelStatus, InsertChords, StructureModelStatus, StructureProgress, ChordsToPatternArgs, ChordsToPatternResult, ChordAuditionArgs, ChordAuditionResult,
} from './types';

/** A key pressed (`down`) or released in a focused plugin window that Synkopa answers (`KeyboardEvent.code` / `.key`). */
export interface PluginKey { id: Id; code: string; key: string; down: boolean; shift: boolean; ctrl: boolean; alt: boolean }

/** `panel`: the drop is on that detached panel's window, `x, y` in its client area (else the main window's). */
export interface OsDropEvent { type: 'over' | 'drop' | 'leave'; paths: string[]; x: number; y: number; panel?: 'rack' | 'roll' | 'mix' }

/** A rectangle in the main window's client area, logical pixels (CSS pixels at 100 % zoom). */
export interface LogicalRect { x: number; y: number; w: number; h: number }

/**
 * What the strip in a plugin window's header reported (FL's wrapper: an instrument channel's LED, pan, volume and
 * mixer box; an effect's mix). Knobs (`vol` / `pan` / `mix`): `start` / `move` / `end` of a drag with the new
 * position 0..1 in `value`, `wheel` (one step, the new position) or `reset`. `mute` / `solo`: the LED.
 * `insertStep`: the mixer box dragged (`value`: inserts from where it was pressed, up = higher) or wheeled (±1).
 * `insertMenu`: the box clicked (`box` / `window`: the box and the plugin window in the main window's logical
 * coordinates, `view` that area's logical size). `insertShow`: the box double-clicked.
 */
export type PluginChan =
  | { id: Id; what: 'vol' | 'pan' | 'mix' | 'pitch'; phase: 'start' | 'move' | 'end' | 'wheel' | 'reset'; value: number }
  | { id: Id; what: 'mute' | 'solo' }
  | { id: Id; what: 'insertStep'; phase: 'start' | 'move' | 'end' | 'wheel'; value: number }
  | { id: Id; what: 'insertMenu'; box: LogicalRect | null; window: LogicalRect | null; view: { w: number; h: number } | null }
  | { id: Id; what: 'insertShow' };

/** The strip a plugin window's header shows (`pluginHeaderState`): labels and value texts in the UI's language. */
export interface PluginStrip {
  /** The channel's LED (lit = audible); effects have none. */
  led?: boolean;
  /** Pan, volume, transpose (instrument channels) or mix (effects): `pos` 0..1, the arc from `zero`. */
  knobs: { ctl: 'pan' | 'vol' | 'mix' | 'pitch'; label: string; pos: number; zero: number; text: string }[];
  /** The mixer box: the insert's number, M for the master, — for "follows the clip's track" (`auto`). */
  insert?: { label: string; auto: boolean };
}

export interface EventMap {
  state: StateDto;
  'project-open-requested': null;
  /** The gear in a plugin window's header (Synkopa's header above a plugin's own interface): show Synkopa's window for that effect or plugin channel. */
  'plugin-settings': { id: Id };
  /** The pin in a plugin window's header: the user pinned (`pinned`) or unpinned the window on top of the app. */
  'plugin-pin': { id: Id; pinned: boolean };
  /** The dock button in a plugin window's header: the window now lives inside the app's (`docked`) or as its own OS-level window. */
  'plugin-dock': { id: Id; docked: boolean };
  /** The keyboard button in a plugin window's header: every key now goes to the plugin (`toPlugin`), or Synkopa answers its keys first again. */
  'plugin-keys': { id: Id; toPlugin: boolean };
  /** A key Synkopa took from a focused plugin window (typing keyboard, Space, global shortcuts): handle it as if pressed in the main window. */
  'plugin-key': PluginKey;
  /** The strip in a plugin window's header: commit it as project ops (one undo step per gesture). */
  'plugin-chan': PluginChan;
  /** The plugin-view icon in a plugin window's header: back to the plugin from the settings view. */
  'plugin-view': { id: Id };

  'library-progress': LibraryProgress;
  /** A voicebank or the g2p pack downloading (`voice_bank_install` / `voice_g2p_install`); `error` set means the install failed. */
  'voice-progress': { name: string; done: number; total: number; error?: string };
  /** The background sample analysis finished some files (`libraryAnalyze`). */
  'library-analysis': SampleAnalysisBatch;
  /** Synkopa Instruments: the piano started loading, is ready, or is not on this computer. */
  'keys-status': KeysStatus;
  'model-progress': ModelProgress;
  /** A Plugin Store download moved on, or failed (`error`). */
  'store-progress': ModelProgress;
  /** `extractStems` moved on (stage, fraction of the separation done). */
  'stems-progress': StemsProgress;
  /** `cleanupPreview` / `cleanupApply` moved on. */
  'cleanup-progress': CleanupProgress;
  'structure-progress': StructureProgress;
  /** A stem export (`exportStems`) started the next file. */
  'export-progress': ExportProgress;
  /** The update installer is downloading (`updateDownload`). `total` is 0 when the size is unknown. */
  'update-progress': UpdateProgress;
  'audio-status': AudioStatus;
  /** Keyboard connected, unplugged or failed, or the choice changed. */
  'midi-status': MidiStatus;
  /** A key went down or up on the MIDI keyboard. */
  'midi-note': MidiNoteEvent;
  /** A controller change arrived (MIDI learn binds the next one). */
  'midi-transport': MidiTransportEvent;
  'midi-cc': { cc: number; value: number };
}

/** Serial of the last variation download started, and of the last one a Cancel covered. */
let variationDownloadStart = 0, variationDownloadCancelled = 0;
export interface VariationChoices {
  models: {id: string; name: string; bytes: number; installed: boolean}[];
  devices: string[];
  ready: boolean;
}
export interface Backend {
  readonly isMock: boolean;
  getState(): Promise<StateDto>;
  applyOps(ops: Op[], opts?: { label?: string; transient?: boolean; ifRevision?: number }): Promise<{ revision: number }>;
  beginGesture(label?: string): Promise<void>;
  endGesture(label?: string): Promise<void>;
  undo(): Promise<StateDto>;
  redo(): Promise<StateDto>;
  transportPlay(fromBeat: number): Promise<void>;
  transportStop(): Promise<void>;
  /** A second Stop (panic): cut every tail still ringing — voices, effect tails, the preview. Not an edit. */
  transportSilence(): Promise<void>;
  transportSet(patch: Partial<Pick<TransportDto, 'metro' | 'countIn' | 'rec' | 'monitor' | 'recAudio' | 'recNotes' | 'recQuantize' | 'recAutomation' | 'recAutoLatch'>>): Promise<TransportDto>;
  /** Whether automation `id` drives its target while playing; `on: false` re-enables it (a tweak had overridden it). */
  automationOverride(id: Id, on: boolean): Promise<TransportDto>;
  subscribeTelemetry(onFrame: (buf: ArrayBuffer) => void): Promise<void>;
  watchFx(ids: Id[]): Promise<void>;
  fxCatalog(): Promise<Catalog>;
  /** `step: false`: the files are loaded for an edit that follows (a sampler channel made from them), which is the undo step. */
  /** `fit`: a placed loop of known tempo is stretched (pitch kept) to the song's and follows its tempo. */
  importAudio(args: { paths: string[]; track?: number; beat?: number; step?: boolean; fit?: boolean }): Promise<ImportResult>;
  /** Native "open files" dialog for audio; null when cancelled. */
  pickAudioFiles(): Promise<string[] | null>;
  sourcePeaks(id: Id, norm?: boolean, rev?: boolean): Promise<Float32Array>;
  /** Waveform detail finer than `sourcePeaks` (100/s), for a zoomed-in or short sound drawn as
   *  sharp as the screen: tile `tile` of [min,max] pairs at `level`, where a column is 1/2^level
   *  of an overview column (level 0 is the overview). At most 1024 pairs; fewer at the end of
   *  the sound, none past it. */
  sourceWaveTile(id: Id, norm: boolean, rev: boolean, level: number, tile: number): Promise<Float32Array>;
  /** Candidate slice points of a source (the sampler's slice mode): [position 0..1, strength 0..1] pairs. */
  sourceOnsets(id: Id): Promise<Float32Array>;
  /** Like sourcePeaks, but of what the clip actually plays (norm/rev/pitch edits applied); whole source length. */
  clipPeaks(clipId: Id): Promise<Float32Array>;
  /** Pitch curve, levels and note segmentation of an audio clip's source (seconds of the source). */
  pitchAnalyze(clipId: Id): Promise<PitchAnalysis>;
  /** Tune to Reference target of an audio clip: with `reference` a preview for those parameters,
   *  without it the clip's own `tune.reference`. The alignment is cached, so changing parameters is cheap. */
  pitchTarget(clipId: Id, reference?: RefTune): Promise<PitchTarget>;
  /** Which pitch detector analyses (RMVPE when its model is installed, else YIN). */
  f0ModelStatus(): Promise<F0ModelStatus>;
  /** Downloads the RMVPE model (progress: `model-progress`), verifies it, starts using it. */
  f0ModelInstall(): Promise<F0ModelStatus>;
  /** The optional GAME note model: installed or not, and what finds the notes now ("game" | "tracker"). */
  noteModelStatus(): Promise<F0ModelStatus>;
  /** Downloads the GAME note model (progress: `model-progress` with id `game`), SHA-256 checked, unpacks and uses it. */
  noteModelInstall(): Promise<F0ModelStatus>;
  /** Tempo (BPM) and musical key of an audio clip, or key/tempo of the project's active audio clips (excluding `excludeFx`'s insert). */
  musicAnalyze(args?: { clipId?: Id; excludeFx?: Id }): Promise<MusicAnalysis>;
  /** The key the song's pitched notes and audio sound in now, and whether to suggest it over the key in use. Changes nothing. */
  projectKey(): Promise<ProjectKey>;
  /** The chord recognition model (ChordMini): size, licence, whether it is installed. */
  chordsModelStatus(): Promise<ChordModelStatus>;
  /** Downloads the chord model (progress: `model-progress` with id `chordmini`), SHA-256 checked. */
  chordsModelInstall(): Promise<ChordModelStatus>;
  /** The chords of an audio clip on the project's beats. Rejects with `ERR_NO_CHORD_MODEL` when the model is missing.
   *  The first call per source takes a second or two; later ones (other detail, moved clip, new tempo) are instant. */
  chordsAnalyze(clipId: Id, detail?: ChordDetail, structure?: boolean): Promise<ChordAnalysis>;
  /** The Chords effect's timeline: the chords of everything its insert plays (pattern notes exactly; audio clips
   *  through the chord model when installed, else `needsModel`). Its own Chords setting is the detail. The first
   *  call per audio source takes a second or two. */
  /** The chords the Chords effect `fxId`'s insert plays, at `detail` (default: the effect's own setting). */
  chordsInsert(fxId: Id, detail?: ChordDetail): Promise<InsertChords>;
  structureModelStatus(): Promise<StructureModelStatus>;
  structureModelInstall(): Promise<StructureModelStatus>;
  structureCancel(clipId?: Id): Promise<void>;
  /** "Send to piano roll": the clip's chords between project beats `from..to` (default the whole clip) as block chords
   *  (root in the bass, smooth voice leading) in a new pattern on `channel` (default a new Synkopa Keys piano), placed on
   *  the Playlist from the bar of the first chord on a free track below the audio. One undo step. */
  /** Hear a chord loop or part (see `ChordAuditionArgs`); `previewStop` stops it. Not an edit. */
  chordsAudition(args: ChordAuditionArgs): Promise<ChordAuditionResult>;
  chordsToPattern(args: ChordsToPatternArgs): Promise<ChordsToPatternResult>;
  /** Convert to MIDI (melody): the clip's notes as a new pattern under it in one undo step; `preview` changes nothing. */
  audioToMidi(args: AudioToMidiArgs): Promise<AudioToMidiResult>;
  /** "Auto wokal": measures a vocal clip (key from `beatClipId`, else from the other tracks) and returns the calibrated
   *  insert chain. Read-only; takes a few seconds per minute of audio. `bakeRider`: the rider is left out of
   *  `chain` and returned as `riderBake` — pass its params to `bakeRider` (no live look-ahead delay on the insert). */
  autoVocalPlan(args: { clipId: Id; beatClipId?: Id; style?: AutoVocalStyle; bakeRider?: boolean }): Promise<AutoVocalPlan>;
  /** Renders the Vocal Rider (`params`: catalog ids, e.g. `plan.riderBake.params`) into an audio clip's audio
   *  (region, clip gain, norm/rev/pitch edits; fades stay) as a new source; the clip (same id) plays it with gain
   *  0 dB. One undo step; the original source stays in the project. Slow: seconds per minute of audio. */
  bakeRider(args: { clipId: Id; params: Record<string, number> }): Promise<{ sourceId: Id; clipId: Id }>;
  /** The voicebanks installed for the voice bake, and whether the phonemizer's g2p pack is ready. */
  voiceBanks(): Promise<VoiceBanksResult>;
  /** Bakes a pattern clip's lyrics into a sung vocal (DiffSinger): renders offline through the installed
   *  bank and swaps the clip `pattern → audio` with the notes kept on their grid positions; the pattern
   *  (notes + lyrics) stays. Muted notes sing as rests, a chord its top note (warned), slide notes are
   *  skipped. Slow: seconds of CPU. */
  renderVoice(args: { clipId: Id; bank?: string; language?: string; ifRevision?: Id }): Promise<RenderVoiceResult>;
  /** Downloads and installs a curated voicebank (the g2p pack comes along when missing). Progress streams as
   *  `voice-progress {name, done, total}` events; a failure arrives the same way. */
  voiceBankInstall(name: string): Promise<{ name: string; dir: string; licenceNote: string; licenceUrl: string; attribution: string; g2p: string | null }>;
  /** Downloads the g2p pack alone (for an already-installed bank). */
  voiceG2pInstall(): Promise<{ dir: string }>;
  /** The whole Auto Vocal journey in one command (`synkopa auto-vocal`): measures the clip (key from
   *  `beatClipId`), bakes the rider unless `noBake` or the source was baked before, and applies the calibrated
   *  chain to the insert — same-kind effects replaced, an EQ in front stays. The bake and the chain are two undo
   *  steps; `label` names the chain's. Progress arrives as `auto-vocal {clipId, stage}` events
   *  ("plan", "bake", "chain") — `onStage` receives them in the mock too. */
  autoVocal(
    args: { clipId: Id; beatClipId?: Id; style?: AutoVocalStyle; noBake?: boolean; label?: string },
    onStage?: (stage: string) => void,
  ): Promise<AutoVocalResult>;
  /** The Master listens to the whole song as it reaches the effect and sets every control
   *  (`synkopa master-listen`, app/src/actions.rs `master_listen`): one undo step. `target` overrides
   *  the effect's own Target. Progress 0..1 arrives as `master-listen {fxId, progress}` events —
   *  `onProgress` receives them in the mock too. Rejects with "cancelled" after `masterListenCancel`. */
  masterListen(args: { fxId: Id; target?: number; label?: string }, onProgress?: (p: number) => void): Promise<MasterListenResult>;
  /** Stops a running Master listen; it changes nothing. */
  masterListenCancel(): Promise<void>;
  /** FL's "Sidechain to ▸" and the Compressor window's source menu, as one command (`synkopa sidechain`):
   *  with `fxId`, that Compressor listens to `from` (`off`: back to its own input); with `from`/`to`, the
   *  target's first free Compressor is keyed or a ducking one is added (`added`); `off` without `fxId`: every
   *  Compressor on `to` keyed from `from` goes back to its own input. The engine validates every key. */
  sidechain(args: { fxId?: Id; from?: Id; to?: Id; off?: boolean; ifRevision?: number; label?: string }): Promise<{ fxId: Id | null; added: boolean; revision: number }>;
  trimClip(clipId: Id): Promise<{ sourceId: Id }>;
  /** FL's "Make unique" for audio clips (all of one source, on one track): they get their own copy of the source
   *  (same file and audio, own name "Name #2" and colour) on a new track right below theirs, routed to a free mixer
   *  insert (no track or channel routed to it, no effects; a new one when none is free), named after the copy.
   *  One undo step; other clips of the source are untouched. Rejects other clip kinds and mixed sources/tracks. */
  makeUnique(clipIds: Id[]): Promise<{ sourceId: Id; track: number; insertId: Id }>;
  /** What a sampler channel playing exactly what audio clip `clipId` plays needs: its part of the file (region), reversed or
   *  normalized like it, a turntable stretch as the sampler's pitch, its fades. A clip with a pitch-keeping stretch, warp
   *  markers, a transposition, pitch edits or fades longer than the sampler's has its part (fades included) rendered into a
   *  new source first (`rendered`); that source is no undo step of its own: the channel added next takes it with it.
   *  Named "<sample> (clip)", rooted at the clip's root key. The caller adds the channel. */
  clipSample(clipId: Id): Promise<ClipSample>;
  /** FL's *Export in place*: the clips rendered (through their inserts and effects, not the master's, tails kept) over the span
   *  they cover into one audio clip on a new track right below them, routed to the master; the originals are muted.
   *  With `range` (the playlist's time selection, beats `[from, to]`) only that span is rendered: the given clips that overlap
   *  it, or with none given every clip that plays there; a clip crossing an edge is split and only its inside part muted.
   *  One undo step. Rejects a selection that renders silent; `exportCancel` stops it (`cancelled`). */
  exportInPlace(clipIds: Id[], range?: [number, number]): Promise<{ sourceId: Id; clipId: Id; track: number } | { cancelled: true }>;
  /** The stem separation model (HTDemucs): size, licence, whether it is installed. */
  stemsModelStatus(): Promise<StemModelStatus>;
  /** Downloads the stem model (progress: `model-progress` with id `htdemucs`), SHA-256 checked. `stemsCancel` stops it. */
  stemsModelInstall(): Promise<StemModelStatus | { cancelled: true }>;
  /** FL's *Extract stems*: the audio clip separated into `stems` (progress: `stems-progress`), one new track per stem
   *  right below the clip with a clip at the same place playing the same part the same way; the clip is muted. One
   *  undo step. Rejects with `ERR_NO_STEM_MODEL` when the model is missing; `stemsCancel` stops it (`cancelled`). */
  extractStems(clipId: Id, stems: StemId[]): Promise<ExtractStemsResult | { cancelled: true }>;
  /** Stops a running `extractStems` or `stemsModelInstall`; nothing is left behind. */
  stemsCancel(): Promise<void>;
  /** DeepFilterNet3 speech denoising model status (downloaded on demand when Speech mode is used). */
  cleanupModelStatus(): Promise<CleanupModelStatus>;
  /** Downloads the DeepFilterNet3 speech denoising model (`model-progress` with id `deepfilternet3`). */
  cleanupModelInstall(): Promise<CleanupModelStatus | { cancelled: true }>;
  /** Whole-take analysis for *Clean up recording* (noise floor, SNR, mains hum, clicks, speech vs. music). */
  cleanupAnalyze(clipId: Id): Promise<CleanupAnalysis>;
  /** A/B preview for *Clean up recording*: plays `'original'` or `'cleaned'` from `fromS` seconds. */
  cleanupPreview(clipId: Id, settings: CleanupSettings, which: 'original' | 'cleaned', fromS?: number): Promise<{ cancelled: boolean }>;
  /** Applies *Clean up recording* to `clipId`, writing a new WAV and pointing the clip at it in one undo step. */
  cleanupApply(clipId: Id, settings: CleanupSettings): Promise<CleanupApplyResult | { cancelled: true }>;
  /** Cancels a running cleanup download, preview render, or apply. */
  cleanupCancel(): Promise<void>;
  /** Points sources at other files (decoded first), one undo step. Rejects when no file decodes. */
  relinkSources(items: { sourceId: Id; path: string }[]): Promise<Relinked[]>;
  /** Finds the missing sources' files in `folder` (and below) by name; relinks the unambiguous ones of the remembered length. */
  relinkSearch(folder: string): Promise<RelinkSearch>;
  /** Native folder dialog (starting in `start`); null when cancelled. */
  pickFolder(start?: string): Promise<string | null>;
  /** Native "open file" dialog for one audio file (starting in `start`); null when cancelled. */
  pickAudioFile(start?: string): Promise<string | null>;
  /** The parts of a standard MIDI file and what each would become. */
  midiInspect(path: string): Promise<MidiInfo>;
  /** Imports parts as a new pattern on the Playlist (or one part into a channel): one undo step. */
  midiImport(args: MidiImportArgs): Promise<MidiImportResult>;
  /** Writes the song (pattern clips as placed), one pattern, or one channel of a pattern (`channel` needs `pattern`) as a .mid file. */
  midiExport(args: { out: string; pattern?: Id; channel?: Id }): Promise<MidiExportResult>;
  /** A MusicXML score's parts, signature and tempo marks. */
  musicxmlInspect(path: string): Promise<MusicXmlInfo>;
  /** Imports parts as a new pattern on the Playlist (or one part into a channel): one undo step. */
  musicxmlImport(args: MusicXmlImportArgs): Promise<MusicXmlImportResult>;
  /** Writes one pattern as a .musicxml score the notation apps open as a piano part. */
  musicxmlExport(args: { out: string; pattern: Id }): Promise<MusicXmlExportResult>;
  /** One channel's played notes as a notation layout for the Piano Roll's Score view — a read, no undo step. */
  staffView(args: StaffViewArgs): Promise<StaffViewResult>;
  /** Mix assistant (app/src/mix_assist.rs): `mix_assistant` {on?} → {on}; `masking` {from?, to?, scan?}
   *  → {collisions}; `unmask` {masker, protect, lo, hi, keyDb} → {fxId, insert, revision} (one undo
   *  step); `mask_ignore` {a, b} → {revision}. */
  mixAssist(cmd: 'mix_assistant' | 'masking' | 'unmask' | 'mask_ignore', args: Record<string, unknown>): Promise<Record<string, unknown>>;
  /** FX chain presets in the user's library, by name, and the folder they are kept in. */
  fxChains(): Promise<{ dir: string; presets: FxChainPreset[] }>;
  /** Saves the effects of `insert` as preset `name`; an existing name fails with `EXISTS:` unless `overwrite`. */
  fxChainSave(insert: Id, name: string, overwrite?: boolean): Promise<{ name: string; effects: number }>;
  /** Puts a preset on `insert` as one undo step; an insert with effects needs `mode`. Never touches volume, pan or routing. */
  fxChainLoad(insert: Id, name: string, mode?: 'replace' | 'append'): Promise<FxChainLoadResult>;
  fxChainRename(name: string, to: string): Promise<{ name: string }>;
  /** Deletes the preset's file for good. */
  fxChainDelete(name: string): Promise<unknown>;
  /** Native "open" dialog for a .mid file; null when cancelled. */
  pickMidiFile(): Promise<string | null>;
  /** Native "save" dialog for a .mid file, suggesting `name`; null when cancelled. */
  pickMidiSave(name: string): Promise<string | null>;
  /** Native "open" dialog for a .musicxml file; null when cancelled. */
  pickMusicXmlFile(): Promise<string | null>;
  /** Native "save" dialog for a .musicxml file, suggesting `name`; null when cancelled. */
  pickMusicXmlSave(name: string): Promise<string | null>;
  /** Renders a comp clip to a new source; the clip becomes an ordinary audio clip (one undo step). */
  variationChoices(): Promise<VariationChoices>;
  /** Downloads one variation model; `progress` gets bytes done and total. Rejects with "download cancelled" after `cancelVariationDownload`. */
  downloadVariationModel(id: string, progress?: (done: number, total: number) => void): Promise<void>;
  cancelVariationDownload(): Promise<void>;
  /** Renders `from..to` of an audio, comp or pattern clip once for variations; take 0 is the original. */
  sketchVarySource(id: string, clipId: Id, from: number, to: number): Promise<{ peaks: number[]; takes: number }>;
  /** One more AI variation of the session's source range. */
  sketchVary(id: string, direction: string, options: {model: string; device: string}): Promise<{ index: number; peaks: number[] }>;
  /** Plays take `index` (0 = the original) alone and looped; null stops. */
  sketchVaryAudition(id: string, index: number | null): Promise<void>;
  /** Replaces the source range of the clip with variation `index` (one undo step). */
  sketchVaryReplace(id: string, index: number): Promise<{ clipId: Id; revision: number }>;
  flattenComp(clipId: Id): Promise<{ sourceId: Id }>;
  /** Plays one whole take instead of the comp (null = back to the comp). Live only, not undone. */
  compAudition(compId: Id, takeId: Id | null): Promise<void>;
  /** Plays one clip alone. `from` (seconds of the source): from there, the take with its pitch edits at the
   *  source's own speed, to the end of the clip (the pitch editor's Solo); rejects when nothing is left after it. */
  previewClip(clipId: Id, from?: number): Promise<void>;
  /** The sample editor's keyboard on an audio clip: its sample at MIDI `key`, transposed from the clip's root (plus its
   *  pitch knob) at the sample's own speed, over the clip's region. `vel` 0..1. Rejects for a missing clip. */
  previewClipKey(args: { clipId: Id; key: number; vel?: number }): Promise<void>;
  /** Channels whose notes play over an audio clip (pattern clips in the playlist), best fit to the singing first. */
  melodyChannels(clipId: Id): Promise<MelodyChannel[]>;
  /** The notes `channel` plays over the clip as a melody reference (a copy; `span`: seconds of the source). */
  melodyReference(clipId: Id, channel: Id, span?: [number, number] | null): Promise<{ melody: Melody; fit: number }>;
  /** Start a Generate audio session or recheck setup for the same ID. Hiding the dialog leaves it active. */
  sketchOpen(id: string): Promise<{ ready: boolean; root: string; installable: boolean }>;
  sketchInstall(id: string, progress: (done: number, total: number) => void): Promise<void>;
  sketchSlip(id: string, index: number, start: number): Promise<{peaks:number[]; start:number}>;
  /** Discard unplaced takes and cancel pending work for this session. */
  sketchClose(id: string): Promise<void>;
  sketchCancel(id: string): Promise<void>;
  sketchGenerate(id: string, request: { prompt: string; bpm: number; bars: number; key: string | null; seed: number }): Promise<{ index: number; peaks: number[]; start: number; maxStart: number }>;
  sketchAudition(id: string, index: number | null, anchor: number | null): Promise<void>;
  sketchPlace(id: string, index: number, track: number, beat: number): Promise<ImportResult>;
  /** Play a file alone (the Browser's preview); resolves with its length and waveform (the toolbar's status line). */
  previewFile(path: string): Promise<PreviewWave>;
  /** Hear the loaded factory preset on a short phrase while the transport is stopped. */
  previewSynthPreset(ch: Id, name: string): Promise<void>;
  previewStop(token?: number): Promise<void>;
  /** Play a project source alone (Browser ▸ Project ▸ Audio), from its loaded audio; resolves like `previewFile`. */
  /** `span`: only that part, in seconds of the source (a comp take's recorded part). */
  previewSource(id: Id, span?: [number, number]): Promise<PreviewWave>;
  /** Play one note of a channel now (not an edit). `key` MIDI (default: the channel's root), `vel` 0..1, `pattern`: the one being edited (routing). */
  noteAudition(args: { ch: Id; key?: number; vel?: number; pattern?: Id }): Promise<void>;
  /** Computer keyboard as a piano: key down (`on`) / up on a channel. */
  typingNote(args: { ch: Id; key: number; vel?: number; on: boolean }): Promise<void>;
  /** Loop one pattern on its own (null stops), from `from` beats into it (default 0) and only
   *  over `range` (beats; none = the whole pattern). Exclusive with the song transport. Starting
   *  the pattern that plays again jumps to `from`. */
  patternPlay(pattern: Id | null, opts?: { from?: number; range?: BeatRange | null }): Promise<void>;
  /** The playing pattern loop's range (null = the whole pattern), without restarting it. */
  patternLoop(range: BeatRange | null): Promise<void>;
  audioHosts(): Promise<AudioHost[]>;
  audioDevices(host: string): Promise<AudioDevices>;
  audioGetConfig(): Promise<AudioStatus>;
  audioSetConfig(cfg: AudioConfig): Promise<AudioStatus>;
  /** Plays 8 clicks on the output (instead of the mix) for ~5 s while recording the input
   *  (microphone at the speaker, or a cable from an output to an input) and finds them by
   *  cross-correlation. Transport must be stopped. Saves nothing: apply `suggestedOffsetMs`
   *  with `audioSetConfig({ ...cfg, recOffsetMs })`. Rejects when no click came back. */
  audioMeasureLatency(): Promise<LatencyReport>;
  /** MIDI input ports the OS lists right now. */
  midiListDevices(): Promise<MidiDevice[]>;
  midiListOutputs(): Promise<MidiOutputs>;
  midiSetClockPorts(names: string[]): Promise<void>;
  /** Choose the MIDI keyboard (null = none) and open it. Saved with the audio settings and reopened at startup. */
  midiSelectDevice(id: string | null): Promise<MidiStatus>;
  midiGetTransport(): Promise<MidiTransportConfig>;
  midiSetTransport(config: MidiTransportConfig): Promise<MidiTransportConfig>;
  midiTransportLearn(token: number | null): Promise<void>;
  midiStatus(): Promise<MidiStatus>;
  /** Which channel (instrument) the keyboard plays (null = the first pitched channel). With a track armed and transport recording, played notes land as a pattern clip on that track. */
  midiSetTarget(channel: Id | null): Promise<MidiStatus>;
  /** Plays every key at `fixed` (1..127), or at the keyboard's velocity (null); saved across sessions. */
  midiSetVelocity(fixed: number | null): Promise<MidiStatus>;
  /** Shape the keyboard's own velocity (touch curve + output range); the engine sanitizes it. Saved with the app settings. */
  midiSetVelocityCurve(curve: VelocityCurve): Promise<MidiStatus>;
  /** Arms a learned CC binding's pickup anchor: the parameter's normalized value. A binding is inert
   * on the audio thread until this arrives. `sinceRevision` is the project revision that value was
   * read at: the engine drops the anchor once a project was opened or created after it (an ordinary
   * edit does not drop it), and refuses it when the project holds no enabled binding on that CC. */
  armMidiCc(cc: number, anchor: number, sinceRevision: number): Promise<void>;
  /** The MIDI learn banner is up (`true`) or gone: the app forwards controller moves as
   * `midi-cc` events only while it is. */
  midiLearnListen(on: boolean): Promise<void>;
  /** The app-level global MIDI links (they survive opening another project; the mappings
   * manager's Global list). The engine normalizes like a project load and refuses targets
   * that cannot be global (only the master insert and the selected channel survive). */
  globalMidiMaps(): Promise<MidiMap[]>;
  setGlobalMidiMaps(maps: MidiMap[]): Promise<MidiMap[]>;
  /** The Channel Rack channel the UI selects: what the global links' selected-channel
   * targets address right now. A change re-resolves those bindings on the audio thread. */
  setSelectedChannel(id: Id | null): Promise<void>;
  libraryList(): Promise<LibraryList>;
  libraryInstall(id: string): Promise<void>;
  /** Synkopa Instruments: whether the piano's recordings are on this computer and loaded. */
  keysStatus(): Promise<KeysStatus>;
  /** Loads a missing or failed Keys instrument (or a kit's instruments) again. */
  keysRetry(id: string): Promise<KeysStatus>;
  libraryFiles(q: { kit?: string; folder?: string }): Promise<LibraryFiles>;
  /** What library files are: the cached answers now, the rest later as `library-analysis` events. */
  libraryAnalyze(paths: string[]): Promise<SampleAnalyzed[]>;
  /** The `n` analysed files among `among` that sound most like `path`, closest first. */
  librarySimilar(path: string, among: string[], n?: number): Promise<{ path: string; dist: number }[]>;
  libraryAddFolder(): Promise<string[]>;
  libraryRemoveFolder(path: string): Promise<string[]>;
  /** A new project: empty (eight tracks, the starter kit in the Channel Rack), or with `demo` the built-in demo project. */
  projectNew(demo?: boolean): Promise<StateDto>;
  /** The file dialog when `path` is omitted. */
  /** `withoutPlugins`: every plugin of the project stays unloaded (its slot offers Load anyway) — a project that closed Synkopa while opening. */
  projectOpen(path?: string, ifRevision?: number, draftId?: string, withoutPlugins?: boolean): Promise<OpenResult>;
  /** File → Open recent: projects opened or saved lately, newest first (at most 10). */
  draftList(): Promise<RecentDraft[]>;
  draftKeep(): Promise<void>;
  templateList(): Promise<ProjectTemplate[]>;
  templateSave(name: string): Promise<void>;
  templateOpen(name: string, ifRevision?: number): Promise<StateDto>;
  recentProjects(): Promise<RecentProject[]>;
  /** Takes `path` off the recent list; without a path, clears it. */
  recentForget(path?: string): Promise<void>;
  /** Project paths received at launch or forwarded by another instance. */
  takeProjectOpenRequests(): Promise<string[]>;
  /** The save dialog when the project has no path yet or `saveAs`. */
  /** `version`: save beside the current file as the next `Name_N` and continue there (FL's save new version); a project never saved asks for a name. */
  projectSave(saveAs?: boolean, version?: boolean): Promise<SaveResult>;
  projectExportZip(ifRevision: number): Promise<SaveResult>;
  /** Autosave tick: keeps the crash-recovery snapshot of the unsaved changes current, saved project
   *  or not, without touching the project's file (removes it once nothing is unsaved). True when written. */
  recoveryWrite(): Promise<boolean>;
  /** Unsaved projects left behind by a Synkopa that crashed or was killed, newest first. */
  recoveryList(): Promise<RecoveredProject[]>;
  /** Opens a recovered project with its changes unsaved: as its own file again (Save writes there), or untitled. */
  recoveryRestore(id: string): Promise<{ state: StateDto; warnings: string[] }>;
  /** Deletes a recovered project the user does not want. */
  recoveryDiscard(id: string): Promise<void>;
  /** Offline bounce of the master mix to stereo WAV or MP3. */
  exportAudio(opts: ExportAudioOptions): Promise<ExportResult>;
  /**
   * Stem export, like FL Studio's "Split mixer tracks": asks for a folder, then writes one
   * WAV per mixer insert that has sound (named after the insert, after its effects and fader, before the
   * master), plus `Master.wav` (the mix with master effects) when `includeMaster`. Muted inserts and
   * inserts with nothing routed into them get no file; solo is ignored. All files have the same length.
   * Progress: `export-progress`. No file is left behind when aborted.
   */
  exportStems(opts: ExportStemsOptions): Promise<ExportStemsResult>;
  /**
   * Visualizer video export: bounces the mix, draws spectrum bands, an oscilloscope and optional
   * cover art per video frame from it, and encodes WebM (default) or MP4 with the mix as the
   * soundtrack. The ffmpeg binary comes from the PATH, or is downloaded once into the app's
   * Tools directory on first use. Progress: `export-progress` (the download reports its own stage).
   */
  exportVideo(opts: ExportVideoOptions): Promise<ExportVideoResult>;
  /** Pick an image (PNG/JPEG) for the video export's cover art; `null` when dismissed. */
  pickCoverArt(): Promise<string | null>;
  /** Abort an in-flight `exportAudio` / `exportStems` / `exportVideo` before a file is finished. */
  exportCancel(): Promise<void>;
  /** Installed effects of every hosted format (VST3; LV2 on Linux). A cold `rescan` is slow. */
  pluginThumbnail(path: string, cid: string): Promise<string | null>;
  pluginSearchFolders(path?: string, remove?: boolean): Promise<PluginFolders>;
  pluginScan(rescan: boolean, retry?: PluginScanTarget): Promise<PluginScan>;
  /** Plugin Store: free plugins for this computer (a copy up to a day old unless `refresh`; the saved copy when offline). */
  storeCatalog(refresh: boolean): Promise<StoreCatalog>;
  /** Downloads (progress: `store-progress`), checks size and SHA-256, installs into the user VST3 folder, rescans. */
  storeInstall(id: string): Promise<StoreCatalog>;
  /** Stops a `storeInstall` download; it then rejects with "install cancelled" and nothing changes. */
  storeCancel(): Promise<void>;
  /** Removes a plugin the store installed, then rescans. Rejects while the plugin is loaded (Windows). */
  storeUninstall(id: string): Promise<StoreCatalog>;
  /** Opens a store plugin's page (or the catalog's, `list`) in the system browser. */
  storeOpen(id: string, which: StoreLink): Promise<void>;
  /** A plugin's own window (VST3; LV2 with an X11 interface on Linux) under Synkopa's header showing `label`. Rejects with
   *  `NO_EDITOR: …` when the plugin has no window of its own, and with the reason when none can be shown here. */
  pluginEditor(fxId: Id, open: boolean, label?: { title: string; subtitle: string }, pinned?: boolean, keysToPlugin?: boolean, docked?: boolean): Promise<void>;
  /** Tell plugin windows whether the typing keyboard is on: its piano keys then play from a focused plugin window too (`plugin-key`). */
  /** `scale`: the typing keyboard plays the song scale (its middle letter row plays too). */
  pluginTypingKeys(on: boolean, scale?: boolean): Promise<void>;
  /** Whether the plugin's own window is open (it may have been closed with its X). */
  pluginEditorOpen(fxId: Id): Promise<boolean>;
  /** What the strip in the header of the plugin window of `fxId` shows (`null`: none); pushed whenever its channel or effect changes. */
  pluginHeaderState(fxId: Id, state: PluginStrip | null): Promise<void>;
  /** The plugin window of `fxId` in the main window's logical client coordinates, and that area's logical size; null when it is not open. */
  pluginEditorRect(fxId: Id): Promise<{ rect: LogicalRect; view: { w: number; h: number } } | null>;
  /** Hide the plugin window of `fxId` (it stays open) or show it again, first moved to `at` (logical client coordinates). Whether it is open. */
  pluginEditorShow(fxId: Id, visible: boolean, at?: { x: number; y: number }): Promise<boolean>;
  /** Flip the plugin window of `fxId` to its settings view (a docked frame hides; `rect` is the frame's whole rect — the DOM settings window covers it, title bar and all) or back. `null` when it cannot flip — use the window flip then. */
  /** `screen` (undocked window): `rect` is the window's rect in screen coordinates — the settings view is a window of its own there, keeping its top `hh` device pixels clear for the header. */
  pluginEditorFlip(fxId: Id, flipped: boolean): Promise<{ rect: LogicalRect; view: { w: number; h: number }; screen?: boolean; hh?: number } | null>;
  /** Move the plugin window of `fxId` so its top-left corner sits at `at` (logical client coordinates) — a flipped docked window's settings panel drags the hidden frame, which reappears there. */
  pluginEditorMove(fxId: Id, at: { x: number; y: number }): Promise<boolean>;
  /** Dock the plugin window of `fxId` inside the main window (`docked`) or float it on its own — the DOM settings panel's float button while flipped. Whether it is docked now. */
  pluginEditorDock(fxId: Id, docked: boolean): Promise<boolean>;
  /** The plugins that were loaded when the last session ended without exiting (usually empty): Synkopa did not leave through the front door, and one of these may be why. */
  pluginCrashSuspects(): Promise<PluginCrashSuspect[]>;
  /** The project Synkopa closed on while opening it last time (it was not reopened at start), until answered; null when none. */
  openingCrash(): Promise<string | null>;
  /** The offer of `openingCrash` was answered or dismissed. */
  openingCrashDismiss(): Promise<void>;
  /** Keep a plugin's module out of future scans (the follow-up to `pluginCrashSuspects`). */
  pluginBlock(format: string, path: string): Promise<void>;
  /** Load a plugin Synkopa's safety check refused (its `fxErrors` entry contains `UNSAFE_PLUGIN`), from now on; every slot with it is retried. */
  pluginLoadAnyway(fxId: Id): Promise<void>;
  pluginParams(fxId: Id): Promise<PluginParam[]>;
  /** A live plugin's current state (base64, what `PluginRef.state` stores): an effect or a plugin channel by id. */
  pluginState(fxId: Id): Promise<string>;
  pluginSetParam(fxId: Id, id: number, value: number): Promise<void>;
  pluginRestart(fxId: Id): Promise<void>;
  /** The isolated worker's status for the plugin's diagnosis view (`isolated: false` when the plugin runs in-process). */
  pluginStatus(fxId: Id): Promise<PluginStatus>;
  cliStatus(): Promise<CliStatus>;
  /** The running version, the version whose release notes were last shown, and whether updates are checked automatically. */
  appInfo(): Promise<AppInfo>;
  /** Asks GitHub Releases for a newer version (null = this is the newest). Rejects when offline or the release is malformed. */
  updateCheck(): Promise<UpdateInfo | null>;
  /** Downloads the update found by `updateCheck` (progress: `update-progress`) and verifies its signature. Nothing restarts. */
  updateDownload(): Promise<void>;
  /** Installs the downloaded update and restarts Synkopa (the call does not return then). Rejects on a failure; the old version keeps running. */
  updateInstall(): Promise<void>;
  updateSetAuto(on: boolean): Promise<void>;
  /** Whether downloads (sample kits, models) skip the HTTPS certificate check: for a company proxy whose root certificate is not installed. Downloads are checksum-verified either way. */
  netIgnoreCertErrors(): Promise<boolean>;
  /** The toolbar's main volume (a fader position, `VOL_UNITY` = 0 dB): how loud the app plays,
   *  independent of the Master fader and of the project. A per-user setting. */
  programVolume(): Promise<number>;
  metronomeSound(sound?: MetronomeSound): Promise<MetronomeSound>;
  /** Sets the main volume at once; `save` writes it to the settings. Returns the clamped value. */
  setProgramVolume(vol: number, save: boolean): Promise<number>;
  netSetIgnoreCertErrors(on: boolean): Promise<void>;
  /** Remembers that the release notes of `version` were shown. */
  updateMarkSeen(version: string): Promise<void>;
  /** Opens the release page of `version` (null = the releases list) in the system browser. */
  openReleasePage(version?: string | null): Promise<void>;
  /** "Ask AI": opens `service` in the system browser (ChatGPT with `prompt` in the link, DeepWiki on the
   *  repository). No ChatGPT prompt opens a new chat; one whose link is past MAX_ASK_URL (lib/askLink) is rejected. */
  openAsk(service: AskService, prompt: string | null): Promise<void>;
  /** Opens the published Synkopa user guide in the system browser. */
  openDocs(): Promise<void>;
  /** Opens the Synkopa Discord server in the system browser. */
  openDiscord(): Promise<void>;
  /** Opens Synkopa's source repository on GitHub in the system browser. */
  openSourceCode(): Promise<void>;
  on<K extends keyof EventMap>(ev: K, cb: (payload: EventMap[K]) => void): Promise<() => void>;
  /** OS file drag & drop with real paths (Tauri) or file names (mock). */
  onOsDrop(cb: (e: OsDropEvent) => void): Promise<() => void>;
  /** Window title (file name + dirty mark). */
  setTitle(title: string): void;
  /** Close a detached panel's own window (`state/detach.ts`; the desktop app's `window.close()` leaves the OS window). */
  closeDetached(id: string): Promise<void>;
  /** Zoom the detached panels' windows to the interface scale (`win.setZoom` zooms only the main webview). */
  setDetachedZoom(z: number): Promise<void>;
  /** Native window controls for the custom title bar; null in the browser mock (no window chrome to drive). */
  readonly win: WindowCtl | null;
}

export interface WindowCtl {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  isMaximized(): Promise<boolean>;
  startDragging(): Promise<void>;
  /** Full screen (F11): no taskbar, no window frame. */
  isFullscreen(): Promise<boolean>;
  setFullscreen(on: boolean): Promise<void>;
  /** Called on every window resize (maximise state may have changed). */
  onResized(cb: () => void): Promise<() => void>;
  /** The user asked to close the window (its X, Alt+F4): decide (save prompts) and call
   *  `destroy()` to really close it, or do nothing to keep it open. */
  onCloseRequested(cb: (destroy: () => Promise<void>) => Promise<void>): Promise<() => void>;
  /** The webview's own zoom (the View menu's scale; keeps text crisp). False = not supported
   *  here, the caller falls back to CSS zoom. */
  setZoom(z: number): Promise<boolean>;
  /** Put the system pointer at a client position (CSS px) of the main window: a drag that hid
   *  the pointer gives it back on the control's grip. Absent or failing: the pointer stays. */
  setCursor?(x: number, y: number): Promise<void>;
}

function tauriWindow(): WindowCtl {
  const w = () => import('@tauri-apps/api/window').then(m => m.getCurrentWindow());
  // the webview's zoom, as last set here: a client px is that many logical px of the window
  let zoom = 1;
  return {
    minimize: async () => (await w()).minimize(),
    toggleMaximize: async () => (await w()).toggleMaximize(),
    close: async () => (await w()).close(),
    isMaximized: async () => (await w()).isMaximized(),
    startDragging: async () => (await w()).startDragging(),
    isFullscreen: async () => (await w()).isFullscreen(),
    setFullscreen: async on => (await w()).setFullscreen(on),
    onResized: async cb => (await w()).onResized(() => cb()),
    onCloseRequested: async cb => {
      const win = await w();
      // one guard at a time: a second close event while the save prompt is open is swallowed
      // (the window stays open) instead of prompting again or destroying mid-prompt
      let guarding = false;
      return win.onCloseRequested(async ev => {
        ev.preventDefault();
        if (guarding) return;
        guarding = true;
        try {
          await cb(async () => { await win.destroy(); });
        } finally {
          guarding = false;
        }
      });
    },
    setZoom: async z => {
      try {
        const { getCurrentWebview } = await import('@tauri-apps/api/webview');
        await getCurrentWebview().setZoom(z);
        zoom = z;
        return true;
      } catch {
        return false;
      }
    },
    setCursor: async (x, y) => {
      try {
        const { LogicalPosition } = await import('@tauri-apps/api/dpi');
        await (await w()).setCursorPosition(new LogicalPosition(x * zoom, y * zoom));
      } catch { /* not supported here (Wayland): the pointer stays where the drag began */ }
    },
  };
}

const toF32 = (r: unknown): Float32Array => {
  if (r instanceof ArrayBuffer) return new Float32Array(r.slice(0, r.byteLength - (r.byteLength % 4)));
  if (ArrayBuffer.isView(r)) { const b = r as ArrayBufferView; return new Float32Array(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength - (b.byteLength % 4))); }
  if (Array.isArray(r)) {
    // A Vec<u8> serialised as JSON numbers: reinterpret as little-endian bytes.
    const u8 = Uint8Array.from(r as number[]);
    return new Float32Array(u8.buffer, 0, u8.byteLength >> 2);
  }
  return new Float32Array(0);
};

export function tauriBackend(): Backend {
  return {
    isMock: false,
    win: tauriWindow(),
    getState: () => invoke('get_state'),
    applyOps: (ops, opts) => invoke('apply_ops', { ops, label: opts?.label ?? null, transient: opts?.transient ?? false, ifRevision: opts?.ifRevision ?? null }),
    beginGesture: label => invoke('begin_gesture', { label: label ?? null }),
    endGesture: label => invoke('end_gesture', { label: label ?? null }),
    undo: () => invoke('undo'),
    redo: () => invoke('redo'),
    transportPlay: fromBeat => invoke('transport_play', { fromBeat }),
    transportStop: () => invoke('transport_stop'),
    transportSilence: () => invoke('transport_silence'),
    transportSet: patch => invoke('transport_set', patch),
    automationOverride: (id, on) => invoke('automation_override', { id, on }),
    async subscribeTelemetry(onFrame) {
      const ch = new Channel<ArrayBuffer>();
      ch.onmessage = m => onFrame(m instanceof ArrayBuffer ? m : (toF32(m).buffer as ArrayBuffer));
      await invoke('telemetry_subscribe', { channel: ch });
    },
    watchFx: ids => invoke('watch_fx', { ids }),
    fxCatalog: () => invoke('fx_catalog'),
    importAudio: a => invoke('import_audio', { paths: a.paths, track: a.track ?? null, beat: a.beat ?? null, step: a.step ?? true, fit: a.fit ?? false }),
    async pickAudioFiles() {
      // tauri-plugin-dialog's command, invoked directly so the UI needs no extra npm dependency.
      const r = await invoke<string | string[] | null>('plugin:dialog|open', {
        options: { multiple: true, directory: false, filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'flac', 'ogg', 'aif', 'aiff', 'm4a'] }] },
      });
      return r == null ? null : Array.isArray(r) ? r : [r];
    },
    sourcePeaks: async (id, norm, rev) => toF32(await invoke('source_peaks', { id, norm: !!norm, rev: !!rev })),
    sourceWaveTile: async (id, norm, rev, level, tile) => toF32(await invoke('source_wave_tile', { id, norm, rev, level, tile })),
    sourceOnsets: async id => toF32(await invoke('source_onsets', { id })),
    clipPeaks: async clipId => toF32(await invoke('clip_peaks', { clipId })),
    pitchAnalyze: clipId => invoke('pitch_analyze', { clipId }),
    pitchTarget: (clipId, reference) => invoke('pitch_target', { clipId, reference: reference ?? null }),
    f0ModelStatus: () => invoke('f0_model_status'),
    f0ModelInstall: () => invoke('f0_model_install'),
    noteModelStatus: () => invoke('note_model_status'),
    noteModelInstall: () => invoke('note_model_install'),
    projectKey: () => invoke('project_key'),
    musicAnalyze: a => invoke('music_analyze', { clipId: a?.clipId ?? null, excludeFx: a?.excludeFx ?? null }),
    chordsModelStatus: () => invoke('chords_model_status'),
    chordsModelInstall: () => invoke('chords_model_install'),
    chordsAnalyze: (clipId, detail, structure = false) => invoke('chords_analyze', { clipId, detail: detail ?? null, structure }),
    chordsInsert: (fxId, detail) => invoke('chords_insert', { fxId, detail: detail ?? null }),
    structureModelStatus: () => invoke('structure_model'),
    structureModelInstall: () => invoke('structure_model_install'),
    structureCancel: clipId => invoke('structure_cancel', { clipId: clipId ?? null }),
    chordsAudition: args => invoke('chords_audition', { args }),
    chordsToPattern: args => invoke('chords_to_pattern', { args }),
    audioToMidi: args => invoke('audio_to_midi', { args }),
    autoVocalPlan: a => invoke('auto_vocal_plan', { clipId: a.clipId, beatClipId: a.beatClipId ?? null, style: a.style ?? null, bakeRider: a.bakeRider ?? null }),
    bakeRider: a => invoke('bake_rider', { clipId: a.clipId, params: a.params }),
    voiceBanks: () => invoke('voice_banks'),
    voiceBankInstall: name => invoke('voice_bank_install', { name }),
    voiceG2pInstall: () => invoke('voice_g2p_install'),
    renderVoice: a => invoke('render_voice', { clipId: a.clipId, bank: a.bank ?? null, language: a.language ?? null, ifRevision: a.ifRevision ?? null }),
    autoVocal: async (a, onStage) => {
      // stage events are best-effort: a failed listen() must never mask the command's result,
      // and a journey only hears its own clip's stages (the payload carries the clipId)
      const off = onStage
        ? listen('auto-vocal', e => {
            const p = e.payload as { clipId?: Id; stage?: string };
            if (p.clipId === a.clipId) onStage(p.stage ?? '');
          }).catch(() => null)
        : null;
      try {
        return await invoke('auto_vocal', { clipId: a.clipId, beatClipId: a.beatClipId ?? null, style: a.style ?? null, noBake: a.noBake ?? null, label: a.label ?? null });
      } finally {
        void off?.then(unlisten => unlisten?.(), () => {});
      }
    },
    masterListen: async (a, onProgress) => {
      // progress events are best-effort, like Auto Vocal's stages
      const off = onProgress
        ? listen('master-listen', e => {
            const p = e.payload as { fxId?: Id; progress?: number };
            if (p.fxId === a.fxId && typeof p.progress === 'number') onProgress(p.progress);
          }).catch(() => null)
        : null;
      try {
        return await invoke('master_listen', { fxId: a.fxId, target: a.target ?? null, label: a.label ?? null });
      } finally {
        void off?.then(unlisten => unlisten?.(), () => {});
      }
    },
    masterListenCancel: () => invoke('master_listen_cancel'),
    sidechain: a => invoke('sidechain', { fxId: a.fxId ?? null, from: a.from ?? null, to: a.to ?? null, off: a.off ?? null, ifRevision: a.ifRevision ?? null, label: a.label ?? null }),
    trimClip: clipId => invoke('trim_clip', { clipId }),
    makeUnique: clipIds => invoke('make_unique', { clipIds }),
    clipSample: clipId => invoke('clip_sample', { clipId }),
    exportInPlace: (clipIds, range) => invoke('export_in_place', { clipIds, range: range ?? null }),
    stemsModelStatus: () => invoke('stems_model_status'),
    stemsModelInstall: () => invoke('stems_model_install'),
    variationChoices: () => invoke('variation_choices'),
    downloadVariationModel: async (id, progress) => {
      // a Cancel that lands while the listener is still being attached must stop the start too
      const start = ++variationDownloadStart;
      const off = await listen('variation-download-progress', e => {
        const p = e.payload as { id:string; done:number; total:number };
        if (p.id === id) progress?.(p.done, p.total);
      });
      try {
        if (variationDownloadCancelled === start) throw new Error('download cancelled');
        await invoke('download_variation_model', { id });
      } finally { off(); }
    },
    cancelVariationDownload: () => { variationDownloadCancelled = variationDownloadStart; return invoke('cancel_variation_download'); },
    sketchVarySource: (id, clipId, from, to) => invoke('sketch_vary_source', { id, clipId, from, to }),
    sketchVary: (id, direction, options) => invoke('sketch_vary', { id, direction, options }),
    sketchVaryAudition: (id, index) => invoke('sketch_vary_audition', { id, index }),
    sketchVaryReplace: (id, index) => invoke('sketch_vary_replace', { id, index }),
    extractStems: (clipId, stems) => invoke('extract_stems', { clipId, stems }),
    stemsCancel: () => invoke('stems_cancel'),
    cleanupModelStatus: () => invoke('cleanup_model_status'),
    cleanupModelInstall: () => invoke('cleanup_model_install'),
    cleanupAnalyze: clipId => invoke('cleanup_analyze', { clipId }),
    cleanupPreview: (clipId, settings, which, fromS) => invoke('cleanup_preview', { clipId, settings, which, fromS: fromS ?? null }),
    cleanupApply: (clipId, settings) => invoke('cleanup_apply', { clipId, settings }),
    cleanupCancel: () => invoke('cleanup_cancel'),
    relinkSources: async items => (await invoke<{ relinked: Relinked[] }>('relink_sources', { args: { items } })).relinked,
    relinkSearch: async folder => (await invoke<{ search: RelinkSearch }>('relink_search', { args: { folder } })).search,
    async pickFolder(start) {
      const r = await invoke<string | null>('plugin:dialog|open', { options: { directory: true, multiple: false, defaultPath: start ?? undefined } });
      return r ?? null;
    },
    async pickAudioFile(start) {
      const r = await invoke<string | string[] | null>('plugin:dialog|open', {
        options: { multiple: false, directory: false, defaultPath: start ?? undefined, filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'flac', 'ogg', 'oga'] }] },
      });
      return r == null ? null : Array.isArray(r) ? r[0] ?? null : r;
    },
    mixAssist: (cmd, args) => invoke('mix_assist', { cmd, args }),
    fxChains: () => invoke('fx_chain', { cmd: 'fx_chains', args: {} }),
    fxChainSave: (insert, name, overwrite = false) => invoke('fx_chain', { cmd: 'fx_chain_save', args: { insert, name, overwrite } }),
    fxChainLoad: (insert, name, mode) => invoke('fx_chain', { cmd: 'fx_chain_load', args: { insert, name, mode } }),
    fxChainRename: (name, to) => invoke('fx_chain', { cmd: 'fx_chain_rename', args: { name, to } }),
    fxChainDelete: name => invoke('fx_chain', { cmd: 'fx_chain_delete', args: { name } }),
    midiInspect: path => invoke('midi', { cmd: 'midi_inspect', args: { path } }),
    midiImport: args => invoke('midi', { cmd: 'midi_import', args }),
    midiExport: args => invoke('midi', { cmd: 'midi_export', args }),
    musicxmlInspect: path => invoke('musicxml', { cmd: 'musicxml_inspect', args: { path } }),
    musicxmlImport: args => invoke('musicxml', { cmd: 'musicxml_import', args }),
    musicxmlExport: args => invoke('musicxml', { cmd: 'musicxml_export', args }),
    staffView: args => invoke('musicxml', { cmd: 'staff_view', args }),
    async pickMidiFile() {
      const r = await invoke<string | string[] | null>('plugin:dialog|open', { options: { multiple: false, directory: false, filters: [{ name: 'MIDI', extensions: ['mid', 'midi'] }] } });
      return r == null ? null : Array.isArray(r) ? r[0] ?? null : r;
    },
    async pickMidiSave(name) {
      return (await invoke<string | null>('plugin:dialog|save', { options: { defaultPath: name, filters: [{ name: 'MIDI', extensions: ['mid'] }] } })) ?? null;
    },
    async pickMusicXmlFile() {
      const r = await invoke<string | string[] | null>('plugin:dialog|open', { options: { multiple: false, directory: false, filters: [{ name: 'MusicXML', extensions: ['musicxml', 'xml'] }] } });
      return r == null ? null : Array.isArray(r) ? r[0] ?? null : r;
    },
    async pickMusicXmlSave(name) {
      return (await invoke<string | null>('plugin:dialog|save', { options: { defaultPath: name, filters: [{ name: 'MusicXML', extensions: ['musicxml'] }] } })) ?? null;
    },
    flattenComp: clipId => invoke('flatten_comp', { clipId }),
    compAudition: (compId, takeId) => invoke('comp_audition', { compId, takeId }),
    previewClip: (clipId, from) => invoke('preview_clip', { clipId, from: from ?? null }),
    previewClipKey: a => invoke('preview_clip_key', { clipId: a.clipId, key: a.key, vel: a.vel ?? null }),
    melodyChannels: clipId => invoke('melody_channels', { clipId }),
    melodyReference: (clipId, channel, span) => invoke('melody_reference', { clipId, channel, span: span ?? null }),
    sketchOpen: id => invoke('sketch_open', { id }),
    sketchInstall: async (id, progress) => {
      const off = await listen('sketch-install-progress', e => {
        const p = e.payload as { id:string; done:number; total:number };
        if (p.id === id && p.total > 0) progress(p.done, p.total);
      });
      try { await invoke('sketch_install', { id }); } finally { off(); }
    },
    sketchSlip: (id,index,start) => invoke('sketch_slip', {id,index,start}),
    sketchClose: id => invoke('sketch_close', { id }),
    sketchCancel: id => invoke('sketch_cancel', { id }),
    sketchGenerate: (id, request) => invoke('sketch_generate', { id, request }),
    sketchAudition: (id, index, anchor) => invoke('sketch_audition', { id, index, anchor }),
    sketchPlace: (id, index, track, beat) => invoke('sketch_place', { id, index, track, beat }),
    previewFile: path => invoke('preview_file', { path }),
    previewSynthPreset: (ch, name) => invoke('preview_synth_preset', { ch, name }),
    previewStop: token => invoke('preview_stop', { token }),
    previewSource: (id, span) => invoke('preview_source', { id, from: span?.[0] ?? null, to: span?.[1] ?? null }),
    typingNote: a => invoke('typing_note', { ch: a.ch, key: a.key, vel: a.vel ?? null, on: a.on }),
    noteAudition: a => invoke('note_audition', { ch: a.ch, key: a.key ?? null, vel: a.vel ?? null, pattern: a.pattern ?? null }),
    patternPlay: (pattern, o) => invoke('pattern_play', { pattern, from: o?.from ?? null, range: o?.range ? [o.range.a, o.range.b] : null }),
    patternLoop: range => invoke('pattern_loop', { range: range ? [range.a, range.b] : null }),
    audioHosts: () => invoke('audio_hosts'),
    audioDevices: host => invoke('audio_devices', { host }),
    audioGetConfig: () => invoke('audio_get_config'),
    // Sent both as `config` and flattened, so either command signature deserialises it.
    audioSetConfig: cfg => invoke('audio_set_config', { config: cfg, ...cfg }),
    audioMeasureLatency: () => invoke('audio_measure_latency'),
    midiListDevices: () => invoke('midi_list_devices'),
    midiListOutputs: () => invoke('midi_list_outputs'),
    midiSetClockPorts: names => invoke('midi_set_clock_ports', { names }),
    midiSelectDevice: id => invoke('midi_select_device', { id }),
    midiStatus: () => invoke('midi_status'),
    midiGetTransport: () => invoke('midi_get_transport'),
    midiSetTransport: config => invoke('midi_set_transport', { config }),
    midiTransportLearn: token => invoke('midi_transport_learn', { token }),
    midiSetTarget: channel => invoke('midi_set_target', { channel }),
    midiSetVelocity: fixed => invoke('midi_set_velocity', { fixed }),
    midiSetVelocityCurve: curve => invoke('midi_set_velocity_curve', { curve }),
    armMidiCc: (cc, anchor, sinceRevision) => invoke('midi_arm_cc', { cc, anchor, sinceRevision }),
    midiLearnListen: on => invoke('midi_learn_listen', { on }),
    libraryList: () => invoke('library_list'),
    libraryInstall: id => invoke('library_install', { id }),
    keysStatus: () => invoke('keys_status'),
    keysRetry: (id: string) => invoke('keys_retry', { id }),
    libraryFiles: q => invoke('library_files', { kit: q.kit ?? null, folder: q.folder ?? null }),
    libraryAnalyze: paths => invoke('library_analyze', { paths }),
    librarySimilar: (path, among, n) => invoke('library_similar', { path, among, n: n ?? null }),
    libraryAddFolder: () => invoke('library_add_folder'),
    libraryRemoveFolder: path => invoke('library_remove_folder', { path }),
    projectNew: demo => invoke('project_new', { demo: !!demo }),
    projectOpen: (path, ifRevision, draftId, withoutPlugins) => invoke('project_open', { path: path ?? null, ifRevision, draftId, withoutPlugins: withoutPlugins ?? false }),
    draftList: () => invoke('draft_list'),
    draftKeep: () => invoke('draft_keep'),
    templateList: () => invoke('template_list'),
    templateSave: name => invoke('template_save', { name }),
    templateOpen: (name, ifRevision) => invoke('template_open', { name, ifRevision: ifRevision ?? null }),
    takeProjectOpenRequests: () => invoke('take_project_open_requests'),
    recentProjects: () => invoke('recent_projects'),
    recentForget: path => invoke('recent_forget', { path: path ?? null }),
    projectSave: (saveAs, version) => invoke('project_save', { saveAs: !!saveAs, version: !!version }),
    projectExportZip: ifRevision => invoke('project_export_zip', { ifRevision }),
    recoveryWrite: () => invoke('recovery_write'),
    recoveryList: () => invoke('recovery_list'),
    recoveryRestore: id => invoke('recovery_restore', { id }),
    recoveryDiscard: id => invoke('recovery_discard', { id }),
    exportAudio: opts => invoke('export_audio', { ...opts }),
    exportStems: opts => invoke('export_stems', { ...opts }),
    exportVideo: opts => invoke('export_video', { ...opts }),
    pickCoverArt: () => invoke('pick_cover_art'),
    exportCancel: () => invoke('export_cancel'),
    pluginThumbnail: (path, cid) => invoke('plugin_thumbnail', { path, cid }),
    pluginSearchFolders: (path, remove) => invoke('plugin_search_folders', { path: path ?? null, remove: remove ?? false }),
    pluginScan: (rescan, retry) => invoke('plugin_scan', { rescan, retry }),
    storeCatalog: refresh => invoke('store_catalog', { refresh }),
    storeInstall: id => invoke('store_install', { id }),
    storeCancel: () => invoke('store_cancel'),
    storeUninstall: id => invoke('store_uninstall', { id }),
    storeOpen: (id, which) => invoke('store_open', { id, which }),
    pluginEditor: (fxId, open, label, pinned, keysToPlugin, docked) =>
      invoke('plugin_editor', { fxId, open, title: label?.title, subtitle: label?.subtitle, pinned, keysToPlugin, docked }),
    pluginTypingKeys: (on, scale) => invoke('plugin_typing_keys', { on, scale: scale ?? false }),
    pluginEditorOpen: fxId => invoke('plugin_editor_open', { fxId }),
    pluginHeaderState: (fxId, state) => invoke('plugin_header_state', { fxId, state }),
    pluginEditorRect: fxId => invoke('plugin_editor_rect', { fxId }),
    pluginEditorShow: (fxId, visible, at) => invoke('plugin_editor_show', { fxId, visible, x: at?.x, y: at?.y }),
    pluginEditorFlip: (fxId, flipped) => invoke('plugin_editor_flip', { fxId, flipped }),
    pluginEditorMove: (fxId, at) => invoke('plugin_editor_move', { fxId, x: at.x, y: at.y }),
    pluginEditorDock: (fxId, docked) => invoke('plugin_editor_dock', { fxId, docked }),
    pluginCrashSuspects: () => invoke('plugin_crash_suspects'),
    openingCrash: () => invoke('opening_crash'),
    openingCrashDismiss: () => invoke('opening_crash_dismiss'),
    pluginBlock: (format, path) => invoke('plugin_block', { format, path }),
    pluginLoadAnyway: fxId => invoke('plugin_load_anyway', { fxId }),
    pluginParams: fxId => invoke('plugin_params', { fxId }),
    pluginState: fxId => invoke('plugin_state', { fxId }),
    pluginSetParam: (fxId, id, value) => invoke('plugin_set_param', { fxId, id, value }),
    pluginRestart: fxId => invoke('plugin_restart', { fxId }),
    pluginStatus: fxId => invoke('plugin_status', { fxId }),
    cliStatus: () => invoke('cli_status'),
    appInfo: () => invoke('app_info'),
    updateCheck: () => invoke('update_check'),
    updateDownload: () => invoke('update_download'),
    updateInstall: () => invoke('update_install'),
    updateSetAuto: on => invoke('update_set_auto', { on }),
    netIgnoreCertErrors: () => invoke('net_ignore_cert_errors'),
    globalMidiMaps: () => invoke('global_midi_maps'),
    setGlobalMidiMaps: maps => invoke('set_global_midi_maps', { maps }),
    setSelectedChannel: id => invoke('set_selected_channel', { id: id ?? null }),
    programVolume: () => invoke('program_volume'),
    metronomeSound: sound => invoke('metronome_sound', { sound }),
    setProgramVolume: (vol, save) => invoke('set_program_volume', { vol, save }),
    netSetIgnoreCertErrors: on => invoke('net_set_ignore_cert_errors', { on }),
    updateMarkSeen: version => invoke('update_mark_seen', { version }),
    openReleasePage: version => invoke('open_release_page', { version: version ?? null }),
    openAsk: (service, prompt) => invoke('open_ask', { service, prompt }),
    openDiscord: () => invoke('open_discord'),
    openDocs: () => invoke('open_docs'),
    openSourceCode: () => invoke('open_source_code'),
    on: async (ev, cb) => listen(ev, e => cb(e.payload as never)),
    async onOsDrop(cb) {
      const { getCurrentWebview } = await import('@tauri-apps/api/webview');
      const emit = (type: string, paths: string[] | undefined, px: number, py: number, dpr: number, panel?: OsDropEvent['panel']) => {
        const x = px / dpr, y = py / dpr, at = panel ? { panel } : {};
        if (type === 'over' || type === 'enter') cb({ type: 'over', paths: paths ?? [], x, y, ...at });
        else if (type === 'drop') cb({ type: 'drop', paths: paths ?? [], x, y, ...at });
        else cb({ type: 'leave', paths: [], x, y, ...at });
      };
      const offMain = await getCurrentWebview().onDragDropEvent(e => {
        const p = e.payload as { type: string; paths?: string[]; position?: { x: number; y: number } };
        emit(p.type, p.paths, p.position?.x ?? 0, p.position?.y ?? 0, window.devicePixelRatio || 1);
      });
      // a detached panel's window (app/src/detach.rs): already in that page's CSS px
      const offDetached = await listen<{ panel: OsDropEvent['panel']; type: string; paths: string[]; x: number; y: number }>('detached-drop', e => {
        const p = e.payload;
        emit(p.type, p.paths, p.x, p.y, 1, p.panel);
      });
      return () => { offMain(); offDetached(); };
    },
    closeDetached: id => invoke('close_detached', { id }),
    setDetachedZoom: z => invoke('set_detached_zoom', { zoom: z }),
    setTitle(title) {
      document.title = title;
      import('@tauri-apps/api/window').then(m => m.getCurrentWindow().setTitle(title)).catch(() => {});
    },
  };
}

export const isTauri = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

let instance: Backend | null = null;
let pending: Promise<Backend> | null = null;
/** The one backend; callers racing at startup share the same instance. */
export function getBackend(): Promise<Backend> {
  if (instance) return Promise.resolve(instance);
  pending ??= (async () => {
    if (isTauri()) instance = tauriBackend();
    else {
      const { MockBackend } = await import('./mock');
      instance = new MockBackend();
    }
    return instance;
  })();
  return pending;
}
/** Synchronous access after `getBackend()` resolved once (at startup). */
export const be = (): Backend => {
  if (!instance) throw new Error('backend not initialised');
  return instance;
};
