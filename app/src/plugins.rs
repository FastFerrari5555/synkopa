//! Plugin hosting glue: the engine's `PluginFactory` for every hosted format (VST3
//! everywhere, LV2 on Linux), per-effect and per-instrument-channel handles (by id: effect
//! and channel ids never collide), scanning, editors.
//!
//! Threading: VST3 instantiate/params/state block on a UI-thread job, so they are only
//! ever reached from async commands or worker threads â€” never from the UI thread itself.
//! LV2 work runs on the calling thread.

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::Manager;
use wave_engine::{Id, Instrument, PluginFactory, PluginRef, Processor};

/// A live hosted effect's non-real-time side. `Remote` is the
/// process-isolated instance (`SYNKOPA_PLUGIN_ISO=1`): the plugin runs in a
/// worker process and every call is a control-ring round-trip.
#[derive(Clone)]
enum Handle {
    Vst3(wave_vst3::Vst3Handle),
    Clap(wave_clap::ClapHandle),
    Lv2(wave_lv2::Lv2Handle),
    Remote(wave_plugin_iso::RemoteHandle),
}

impl Handle {
    fn params(&self) -> Vec<ParamInfo> {
        match self {
            Handle::Vst3(h) => h.params().into_iter().map(ParamInfo::Vst3).collect(),
            Handle::Clap(h) => h.params().into_iter().map(ParamInfo::Clap).collect(),
            Handle::Lv2(h) => h.params().into_iter().map(ParamInfo::Lv2).collect(),
            // the worker answers with the format's own ParamInfo JSON array
            Handle::Remote(h) => remote_params(h).unwrap_or_default(),
        }
    }
    fn set_param(&self, id: u32, v: f64) -> Result<(), String> {
        match self {
            Handle::Vst3(h) => h.set_param(id, v).map_err(|e| e.to_string()),
            Handle::Clap(h) => h.set_param(id, v).map_err(|e| e.to_string()),
            Handle::Lv2(h) => h.set_param(id, v),
            Handle::Remote(h) => h.set_param(id, v),
        }
    }
    fn state(&self) -> Result<Vec<u8>, String> {
        match self {
            Handle::Vst3(h) => h.get_state().map_err(|e| e.to_string()),
            Handle::Clap(h) => h.get_state().map_err(|e| e.to_string()),
            Handle::Lv2(h) => h.get_state(),
            Handle::Remote(h) => h.get_state(),
        }
    }
    fn latency(&self) -> usize {
        match self {
            Handle::Vst3(h) => h.latency(),
            Handle::Clap(h) => h.latency(),
            Handle::Lv2(h) => h.latency(),
            Handle::Remote(h) => h.latency().unwrap_or(0),
        }
    }
}

/// Deserialize a remote handle's `params` payload into the stored format's
/// `ParamInfo` type; a dead worker or an unknown shape degrades to an empty
/// list, matching how an unreadable in-process handle surfaces no parameters.
fn remote_params(h: &wave_plugin_iso::RemoteHandle) -> Result<Vec<ParamInfo>, String> {
    let json = h.params_json()?;
    Ok(match h.format() {
        wave_plugin_iso::proto::Format::Vst3 => serde_json::from_slice::<Vec<wave_vst3::ParamInfo>>(&json)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(ParamInfo::Vst3)
            .collect(),
        wave_plugin_iso::proto::Format::Clap => serde_json::from_slice::<Vec<wave_clap::ParamInfo>>(&json)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(ParamInfo::Clap)
            .collect(),
        wave_plugin_iso::proto::Format::Lv2 => {
            serde_json::from_slice::<Vec<wave_lv2::ParamInfo>>(&json).map_err(|e| e.to_string())?.into_iter().map(ParamInfo::Lv2).collect()
        }
        _ => Vec::new(),
    })
}

/// One parameter of a hosted plugin as `plugin_params` reports it: `{id, name, value,
/// display, def}` for every format (values normalized 0..1); LV2 adds the port's real
/// range and kind (`symbol, real, min, max, unit, steps, toggle, integer, log, options`).
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum ParamInfo {
    Vst3(wave_vst3::ParamInfo),
    Clap(wave_clap::ParamInfo),
    Lv2(wave_lv2::ParamInfo),
}

impl ParamInfo {
    pub fn id(&self) -> u32 {
        match self {
            ParamInfo::Vst3(p) => p.id,
            ParamInfo::Clap(p) => p.id,
            ParamInfo::Lv2(p) => p.id,
        }
    }
    pub fn name(&self) -> &str {
        match self {
            ParamInfo::Vst3(p) => &p.name,
            ParamInfo::Clap(p) => &p.name,
            ParamInfo::Lv2(p) => &p.name,
        }
    }
}

/// One installed effect, as `plugin_scan` lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanEntry {
    /// `vst3` or `lv2`.
    pub format: String,
    pub path: String,
    /// VST3 class id, LV2 plugin URI.
    pub cid: String,
    pub name: String,
    pub vendor: String,
    pub category: String,
    /// Why it cannot be used here (LV2: a host feature it needs); absent when it can.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsupported: Option<String>,
}

/// What `plugin_scan` returns: the effects, the instruments, and per format why it is
/// unavailable here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub plugins: Vec<ScanEntry>,
    /// Plugin instruments for the Channel Rack (VST3).
    pub instruments: Vec<ScanEntry>,
    /// Format â†’ the sentence explaining why it is not available (LV2 without liblilv).
    pub unavailable: HashMap<String, String>,
    pub problems: Vec<wave_plugin_scan::ScanProblem>,
}

#[derive(Debug, Deserialize)]
pub struct ScanRetry {
    pub format: String,
    pub path: std::path::PathBuf,
}

/// Tells the VST3 scan where the plugins that ship with Synkopa are (`plugins/` among the app's
/// resources: Synkopa Demo Synth). `resource_dir`: the app's, when a Tauri app runs; otherwise
/// (the CLI on a file) next to the executable, or the Linux packages' `/usr/lib/Synkopa`.
pub fn register_bundled(resource_dir: Option<std::path::PathBuf>) {
    let dirs: Vec<std::path::PathBuf> = match resource_dir {
        Some(dir) => vec![dir],
        None => std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
            .map(|dir| vec![dir.clone(), dir.join("..").join("lib").join("Synkopa")])
            .unwrap_or_default(),
    };
    for dir in dirs {
        wave_vst3::add_bundled_dir(dir.join("plugins"));
    }
}

/// The error of a plugin that has no window of its own (Synkopa Demo Synth): the UI matches its
/// prefix (`wave_engine::errors::ERR_NO_EDITOR`, pinned by `src/ui_prefixes_tests.rs`).
pub const NO_EDITOR: &str = "NO_EDITOR: this plugin has no window of its own; its parameters are listed below";

fn vst3_editor_error(e: wave_vst3::Vst3Error) -> String {
    match e {
        // the UI recognises this one: it turns the button into a note instead of an error
        wave_vst3::Vst3Error::NoEditor => NO_EDITOR.to_string(),
        e => e.to_string(),
    }
}

fn clap_editor_error(e: wave_clap::ClapError) -> String {
    match e {
        wave_clap::ClapError::NoEditor => NO_EDITOR.to_string(),
        e => e.to_string(),
    }
}

pub struct Plugins {
    handles: Mutex<HashMap<Id, Handle>>,
    known: Mutex<Option<ScanResult>>,
    /// This session's live plugins, mirrored into the marker file (`live_loaded`).
    live: Mutex<HashMap<Id, CrashSuspect>>,
    /// Plugins still live when the last session ended: the suspects of a crash (a session
    /// that exits normally leaves the marker file empty).
    crash_suspects: Mutex<Vec<CrashSuspect>>,
    /// The safety check every plugin passes before it is first loaded into Synkopa.
    safety: Arc<crate::plugin_probe::Safety>,
    /// Where the live marker file is (`None`: nowhere â€” a machine without Synkopa's data
    /// folder, and every test).
    marker: Option<std::path::PathBuf>,
    /// Per-instance counters of process-isolated plugins (dead workers stay
    /// counted after `release`, so crashes survive a project edit).
    iso_counters: Mutex<Vec<Arc<wave_plugin_iso::IsoCounters>>>,
}

/// A plugin to ask the user about: it was loaded when Synkopa last died without exiting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashSuspect {
    pub format: String,
    /// VST3 class id, LV2 plugin URI.
    pub cid: String,
    pub name: String,
    /// The module (bundle) path, as the scan block list knows it.
    pub path: String,
}

/// The file naming every live plugin; its absence or emptiness means a normal exit.
fn live_marker() -> Option<std::path::PathBuf> {
    wave_plugin_scan::data_file("live-plugins.json")
}

fn read_marker_at(path: &std::path::Path) -> Vec<CrashSuspect> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_marker_at(path: &std::path::Path, live: &[CrashSuspect]) {
    if let Ok(t) = serde_json::to_string(live) {
        let _ = std::fs::write(path, t);
    }
}

struct Factory(Arc<Plugins>);

impl PluginFactory for Factory {
    fn create(&self, fx_id: Id, p: &PluginRef, sr: f32, max_block: usize, live: bool) -> Result<Box<dyn Processor>, String> {
        let state = p.state.as_deref().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok());
        let path = self.0.safe(fx_id, p, false).map_err(|e| format!("{}: {e}", p.name))?;
        // Process isolation: a live instance runs in a child process so a crash
        // or hang takes down only the worker. Offline renders stay in-process.
        if live && wave_plugin_iso::enabled() {
            let (proc, handle) = wave_plugin_iso::spawn_effect(fx_id, p, &path, state.as_deref(), sr, max_block)
                .map_err(|e| format!("{} (isolated): {e}", p.name))?;
            self.0.iso_counters.lock().push(handle.counters());
            self.0.handles.lock().insert(fx_id, Handle::Remote(handle));
            self.0.live_loaded(fx_id, p);
            return Ok(Box::new(proc));
        }
        let (proc, handle) = match p.format.as_str() {
            PluginRef::LV2 => {
                let (proc, h) =
                    wave_lv2::instantiate(&p.cid, state.as_deref(), sr, max_block).map_err(|e| format!("{} (LV2): {e}", p.name))?;
                (proc, Handle::Lv2(h))
            }
            PluginRef::VST3 => {
                let (proc, h) =
                    wave_vst3::instantiate(&path, &p.cid, state.as_deref(), sr, max_block).map_err(|e| format!("{}: {e}", p.name))?;
                (proc, Handle::Vst3(h))
            }
            PluginRef::CLAP => {
                let (proc, h) = wave_clap::instantiate(&path, &p.cid, state.as_deref(), sr, max_block)
                    .map_err(|e| format!("{} (CLAP): {e}", p.name))?;
                (proc, Handle::Clap(h))
            }
            other => return Err(format!("{}: Synkopa does not host `{other}` plugins", p.name)),
        };
        if live {
            self.0.handles.lock().insert(fx_id, handle);
            self.0.live_loaded(fx_id, p);
        }
        Ok(proc)
    }
    fn create_instrument(&self, chan_id: Id, p: &PluginRef, sr: f32, max_block: usize, live: bool) -> Result<Box<dyn Instrument>, String> {
        let state = p.state.as_deref().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok());
        if live && wave_plugin_iso::enabled() {
            let path = self.0.safe(chan_id, p, true).map_err(|e| format!("{}: {e}", p.name))?;
            let (inst, handle) = wave_plugin_iso::spawn_instrument(chan_id, p, &path, state.as_deref(), sr, max_block, false)
                .map_err(|e| format!("{} (isolated): {e}", p.name))?;
            self.0.iso_counters.lock().push(handle.counters());
            self.0.handles.lock().insert(chan_id, Handle::Remote(handle));
            self.0.live_loaded(chan_id, p);
            return Ok(Box::new(inst));
        }
        let (inst, handle) = match p.format.as_str() {
            PluginRef::VST3 => {
                let path = self.0.safe(chan_id, p, true).map_err(|e| format!("{}: {e}", p.name))?;
                let (inst, h) = wave_vst3::instantiate_instrument(&path, &p.cid, state.as_deref(), sr, max_block, !live)
                    .map_err(|e| format!("{}: {e}", p.name))?;
                (inst, Handle::Vst3(h))
            }
            PluginRef::CLAP => {
                let path = self.0.safe(chan_id, p, true).map_err(|e| format!("{}: {e}", p.name))?;
                let (inst, h) = wave_clap::instantiate_instrument(&path, &p.cid, state.as_deref(), sr, max_block)
                    .map_err(|e| format!("{} (CLAP): {e}", p.name))?;
                (inst, Handle::Clap(h))
            }
            _ => return Err(format!("{}: {} instruments are not supported (VST3 and CLAP only)", p.name, p.format_label())),
        };
        if live {
            self.0.handles.lock().insert(chan_id, handle);
            self.0.live_loaded(chan_id, p);
        }
        Ok(inst)
    }
    fn vet(&self, plugins: &[(Id, &PluginRef, bool)]) {
        // first-time safety checks, a few at once (a project opening with ten new plugins)
        let mut seen = std::collections::HashSet::new();
        let todo: Vec<crate::plugin_probe::Request> = plugins
            .iter()
            .filter_map(|(id, p, inst)| {
                let request = self.0.request(p, *inst);
                (!self.0.safety.is_held(*id, &request)).then_some(request)
            })
            .filter(|r| self.0.safety.verdict(r).is_none() && seen.insert(r.clone()))
            .collect();
        std::thread::scope(|s| {
            for chunk in todo.chunks(todo.len().div_ceil(4).max(1)) {
                s.spawn(move || {
                    for r in chunk {
                        let _ = self.0.safety.check(r);
                    }
                });
            }
        });
    }
    fn release(&self, fx_id: Id) {
        self.0.handles.lock().remove(&fx_id);
        self.0.live_released(fx_id);
    }
    fn state(&self, fx_id: Id) -> Option<String> {
        let h = self.0.handles.lock().get(&fx_id).cloned()?;
        match h.state() {
            Ok(b) => Some(base64::engine::general_purpose::STANDARD.encode(b)),
            Err(e) => {
                log::warn!("plugin {fx_id}: its state could not be saved ({e}); the last saved state is kept");
                None
            }
        }
    }
    fn has_plugin_param(&self, fx_id: Id, param_id: u32) -> bool {
        self.0.params(fx_id).ok().is_some_and(|ps| ps.iter().any(|p| p.id() == param_id))
    }
    fn latency(&self, fx_id: Id) -> Option<usize> {
        let h = self.0.handles.lock().get(&fx_id).cloned()?;
        Some(h.latency())
    }
    fn iso_stats(&self) -> wave_engine::IsoStats {
        let list = self.0.iso_counters.lock().clone();
        let t = wave_plugin_iso::total_stats(&list);
        wave_engine::IsoStats { late: t.late, dropped: t.dropped, died: t.died, restarts: t.restarts, last_id: t.last_id }
    }
}

impl Plugins {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::open(live_marker(), crate::plugin_probe::Safety::load()))
    }

    /// For the CLI: no crash marker. The marker belongs to the GUI, which may be running
    /// meanwhile; a CLI command reading it would take the GUI's live plugins for crash
    /// suspects, and one that exits without a clean exit would leave its own there.
    pub fn headless() -> Arc<Self> {
        Arc::new(Self::open(None, crate::plugin_probe::Safety::load()))
    }

    /// With a given safety check (tests: one without a worker process or a file).
    pub fn with_safety(safety: crate::plugin_probe::Safety) -> Arc<Self> {
        Arc::new(Self::open(None, safety))
    }

    /// Whatever the last session left in the marker file names its crash suspects; this
    /// session starts clean (entries come back as plugins load).
    fn open(marker: Option<std::path::PathBuf>, safety: crate::plugin_probe::Safety) -> Self {
        let crash_suspects = marker.as_ref().map(|p| read_marker_at(p)).unwrap_or_default();
        if let Some(p) = &marker {
            write_marker_at(p, &[]);
        }
        // before anything (the last project, reopened at start) loads them again
        for s in &crash_suspects {
            safety.distrust_after_crash(&s.format, &s.cid, &s.path);
        }
        Plugins {
            handles: Mutex::new(HashMap::new()),
            known: Mutex::new(None),
            live: Mutex::new(HashMap::new()),
            crash_suspects: Mutex::new(crash_suspects),
            marker,
            safety: Arc::new(safety),
            iso_counters: Mutex::new(Vec::new()),
        }
    }

    /// A plugin loaded for real: it goes into the live marker, so a crash while it is
    /// loaded points here the next time Synkopa starts.
    fn live_loaded(&self, id: Id, p: &PluginRef) {
        let path = match p.format.as_str() {
            PluginRef::VST3 | PluginRef::CLAP => self.resolved_path(p),
            _ => p.path.clone(),
        };
        let suspect = CrashSuspect { format: p.format.clone(), cid: p.cid.clone(), name: p.name.clone(), path };
        let mut live = self.live.lock();
        live.insert(id, suspect);
        self.write_live(&live);
    }

    /// A plugin's instance went away: out of the live marker with it.
    fn live_released(&self, id: Id) {
        let mut live = self.live.lock();
        if live.remove(&id).is_some() {
            self.write_live(&live);
        }
    }

    /// The marker file follows the live set.
    fn write_live(&self, live: &HashMap<Id, CrashSuspect>) {
        if let Some(path) = &self.marker {
            let mut all: Vec<CrashSuspect> = live.values().cloned().collect();
            all.sort_by(|a, b| a.cid.cmp(&b.cid).then_with(|| a.path.cmp(&b.path)));
            write_marker_at(path, &all);
        }
    }

    /// The plugins that were live when the last session ended without exiting.
    pub fn crash_suspects(&self) -> Vec<CrashSuspect> {
        self.crash_suspects.lock().clone()
    }

    /// A clean exit: nothing is suspected any more.
    pub fn clear_crash_suspects(&self) {
        self.crash_suspects.lock().clear();
    }

    /// Synkopa is exiting normally: the live marker is emptied (the plugins still loaded are not
    /// crash suspects at the next start), and a plugin loaded anyway that Synkopa survived is
    /// trusted for good even when its trial had not run out.
    pub fn clean_exit(&self) {
        self.clear_crash_suspects();
        let mut live = self.live.lock();
        live.clear();
        self.write_live(&live);
        self.safety.survived_all();
    }

    /// Keep a plugin's module out of future scans (the user asked, after a crash).
    pub fn block(&self, format: &str, path: &str) -> Result<(), String> {
        let path = std::path::Path::new(path);
        match format {
            PluginRef::VST3 => wave_vst3::block_module(path),
            PluginRef::CLAP => wave_clap::block_module(path),
            PluginRef::LV2 => {
                let file = wave_plugin_scan::data_file("lv2-blocklist.txt").ok_or("Synkopa has no data folder for the block list")?;
                wave_plugin_scan::BlockList::with_file(file).block(path);
            }
            _ => return Err("Unknown plugin format.".into()),
        }
        *self.known.lock() = None;
        Ok(())
    }

    pub fn factory(self: &Arc<Self>) -> Arc<dyn PluginFactory> {
        Arc::new(Factory(self.clone()))
    }

    /// The safety check for `p` (cached; the first time, the plugin is tried in a worker
    /// process): `Err` when loading it would likely bring Synkopa down, or `Ok(resolved_path)`
    /// so the caller instantiates the exact module path that passed the check.
    fn safe(&self, id: Id, p: &PluginRef, instrument: bool) -> Result<String, String> {
        let req = self.request(p, instrument);
        self.safety.check_slot(id, &req)?;
        Ok(req.path)
    }

    fn request(&self, p: &PluginRef, instrument: bool) -> crate::plugin_probe::Request {
        let path = if p.format == PluginRef::VST3 || p.format == PluginRef::CLAP { self.resolved_path(p) } else { p.path.clone() };
        crate::plugin_probe::Request::of(p, path, instrument)
    }

    /// Load `p` from now on although the safety check refused it.
    pub fn trust(&self, id: Id, p: &PluginRef, instrument: bool) {
        self.safety.trust(id, &self.request(p, instrument));
    }

    /// The next project opens without its plugins (`true`: every plugin refused until it is
    /// open, see [`Self::hold_project`]) or as usual. Returns the hold before, for
    /// [`Self::restore_hold`] when the open fails.
    pub fn begin_open(&self, without_plugins: bool) -> crate::plugin_probe::Hold {
        self.safety.set_hold(crate::plugin_probe::Hold { all: without_plugins, slots: Default::default() })
    }

    /// An open failed: the project still open keeps the hold it had.
    pub fn restore_hold(&self, hold: crate::plugin_probe::Hold) {
        self.safety.set_hold(hold);
    }

    /// A project opened without plugins is open: its own plugins stay held until each is
    /// loaded anyway; plugins the user adds now load as usual.
    pub fn hold_project(&self, p: &wave_engine::Project) {
        let mut slots = std::collections::HashMap::new();
        for c in &p.channels {
            if let Some(pl) = c.plugin() {
                slots.insert(c.id, self.request(pl, true));
            }
        }
        for f in p.inserts.iter().flat_map(|m| &m.fx) {
            if let Some(pl) = &f.plugin {
                slots.insert(f.id, self.request(pl, false));
            }
        }
        self.safety.set_hold(crate::plugin_probe::Hold { all: false, slots });
    }

    /// Every installed effect of every format this platform hosts (VST3; LV2 on Linux).
    /// A cold `rescan` is slow: call it from a worker thread.
    pub fn scan(&self, rescan: bool) -> ScanResult {
        self.scan_inventory(rescan, None).expect("a scan without a retry cannot fail")
    }

    pub fn scan_inventory(&self, rescan: bool, retry: Option<&ScanRetry>) -> Result<ScanResult, String> {
        if retry.is_some_and(|request| !matches!(request.format.as_str(), PluginRef::VST3 | PluginRef::CLAP)) {
            return Err("Only VST3 and CLAP scan problems can be retried.".into());
        }
        let retry_path = |format| retry.filter(|request| request.format == format).map(|request| request.path.as_path());
        let rescan = rescan && retry.is_none();
        let vst3 = |p: wave_vst3::PluginInfo| ScanEntry {
            format: PluginRef::VST3.into(),
            path: p.path,
            cid: p.cid,
            name: p.name,
            vendor: p.vendor,
            category: p.category,
            unsupported: None,
        };
        let mut unavailable = HashMap::new();
        let folders = crate::plugin_folders::custom().unwrap_or_else(|e| {
            unavailable.insert(PluginRef::VST3.to_owned(), format!("Could not read custom VST3 folders: {e}"));
            Vec::new()
        });
        let (effects, instruments, mut problems) = wave_vst3::scan_inventory(rescan, &folders, retry_path(PluginRef::VST3))?;
        let mut plugins: Vec<ScanEntry> = effects.into_iter().map(vst3).collect();
        let mut instruments: Vec<ScanEntry> = instruments.into_iter().map(vst3).collect();
        let clap = |p: wave_clap::PluginInfo| ScanEntry {
            format: PluginRef::CLAP.into(),
            path: p.path,
            cid: p.cid,
            name: p.name,
            vendor: p.vendor,
            category: p.category,
            unsupported: None,
        };
        let (clap_fx, clap_inst, clap_problems) = wave_clap::scan_inventory(rescan, &[], retry_path(PluginRef::CLAP))?;
        problems.extend(clap_problems);
        plugins.extend(clap_fx.into_iter().map(clap));
        instruments.extend(clap_inst.into_iter().map(clap));
        if cfg!(target_os = "linux") {
            match wave_lv2::scan(rescan) {
                Ok(list) => plugins.extend(list.into_iter().map(|p| ScanEntry {
                    format: PluginRef::LV2.into(),
                    path: p.path,
                    cid: p.cid,
                    name: p.name,
                    vendor: p.vendor,
                    category: p.category,
                    unsupported: p.unsupported,
                })),
                Err(e) => {
                    unavailable.insert(PluginRef::LV2.to_owned(), e);
                }
            }
        }
        let r = ScanResult { plugins, instruments, unavailable, problems };
        *self.known.lock() = Some(r.clone());
        Ok(r)
    }

    pub fn thumbnail(&self, path: &str, cid: &str) -> Option<String> {
        let listed =
            self.known.lock().as_ref().is_some_and(|s| {
                s.plugins.iter().chain(&s.instruments).any(|p| p.format == PluginRef::VST3 && p.path == path && p.cid == cid)
            });
        if !listed {
            return None;
        }
        crate::plugin_snapshot::thumbnail(std::path::Path::new(path), cid)
    }

    /// A scanned effect: from the last scan, else a scan that opens nothing new.
    pub fn info(&self, format: &str, path: &str, cid: &str) -> Option<ScanEntry> {
        self.find(format, path, cid, |r| &r.plugins)
    }

    /// A scanned instrument (VST3): from the last scan, else a scan that opens nothing new.
    pub fn instrument(&self, path: &str, cid: &str) -> Option<ScanEntry> {
        self.find(PluginRef::VST3, path, cid, |r| &r.instruments)
    }

    fn find(&self, format: &str, path: &str, cid: &str, list: fn(&ScanResult) -> &Vec<ScanEntry>) -> Option<ScanEntry> {
        let find = |r: &ScanResult| {
            list(r)
                .iter()
                .find(|p| {
                    p.format == format
                        && match format {
                            PluginRef::LV2 => p.cid == cid,
                            _ => p.path == path && p.cid.eq_ignore_ascii_case(cid),
                        }
                })
                .cloned()
        };
        if let Some(x) = self.known.lock().as_ref().and_then(find) {
            return Some(x);
        }
        find(&self.scan(false))
    }

    /// Where to load a project's VST3 or CLAP plugin from: its saved path, or, when nothing is
    /// there any more, the installed plugin with the same class/plugin id.
    fn resolved_path(&self, p: &PluginRef) -> String {
        if std::path::Path::new(&p.path).exists() {
            return p.path.clone();
        }
        let find = |r: &ScanResult| {
            r.instruments
                .iter()
                .chain(&r.plugins)
                .find(|e| e.format == p.format && e.cid.eq_ignore_ascii_case(&p.cid) && std::path::Path::new(&e.path).exists())
                .map(|e| e.path.clone())
        };
        let known = self.known.lock().as_ref().map(find);
        known.unwrap_or_else(|| find(&self.scan(false))).unwrap_or_else(|| p.path.clone())
    }

    fn handle(&self, fx: Id) -> Result<Handle, String> {
        self.handles.lock().get(&fx).cloned().ok_or_else(|| format!("{fx} is not a loaded plugin effect or instrument"))
    }

    /// The remote handle when `fx` is an isolated plugin (`None` otherwise) —
    /// the header commands route to its worker's window service then.
    pub fn remote_handle(&self, fx: Id) -> Option<wave_plugin_iso::RemoteHandle> {
        match self.handle(fx).ok()? {
            Handle::Remote(r) => Some(r),
            _ => None,
        }
    }

    pub fn params(&self, fx: Id) -> Result<Vec<ParamInfo>, String> {
        Ok(self.handle(fx)?.params())
    }

    /// A live plugin's current state (base64, as a project stores it): what a copy of the
    /// effect or instrument channel needs to sound the same before the project is saved.
    pub fn state(&self, fx: Id) -> Result<String, String> {
        let b = self.handle(fx)?.state()?;
        Ok(base64::engine::general_purpose::STANDARD.encode(b))
    }

    /// Process-isolated plugins only: kill the worker and let the supervisor
    /// respawn it with the plugin's last state — also re-arms a supervisor
    /// that had given up. In-process plugins have nothing to restart.
    pub fn restart(&self, fx: Id) -> Result<(), String> {
        match self.handle(fx)? {
            Handle::Remote(h) => {
                h.restart();
                Ok(())
            }
            _ => Err("only a process-isolated plugin has a worker to restart".into()),
        }
    }

    /// The isolated worker's status for the plugin's diagnosis view; `None`
    /// for in-process plugins (isolation off — nothing to diagnose).
    pub fn iso_status(&self, fx: Id) -> Result<Option<wave_plugin_iso::IsoStatus>, String> {
        Ok(match self.handle(fx)? {
            Handle::Remote(h) => Some(h.status()),
            _ => None,
        })
    }

    pub fn set_param(&self, fx: Id, id: u32, v: f64) -> Result<(), String> {
        if !(0.0..=1.0).contains(&v) {
            return Err("plugin parameter values are normalised 0..1".into());
        }
        self.handle(fx)?.set_param(id, v)
    }

    /// Whether the plugin's own window is open (the user may have closed it with its X).
    pub fn editor_open(&self, fx: Id) -> Result<bool, String> {
        Ok(match self.handle(fx)? {
            Handle::Vst3(h) => h.is_editor_open(),
            Handle::Clap(h) => h.is_editor_open(),
            Handle::Lv2(h) => h.is_editor_open(),
            Handle::Remote(h) => h.is_editor_open().unwrap_or(false),
        })
    }

    /// Open (or bring forward) or close the plugin's own window, under Synkopa's header showing
    /// `label`, pinned on top of the app when `pinned`, docked inside the app's window when
    /// `docked` (X11 only — elsewhere the window floats either way). On Windows and macOS,
    /// `keys_to_plugin` sets keyboard priority for a new editor. This waits for the UI thread
    /// to handle the window.
    #[allow(clippy::too_many_arguments)]
    pub fn editor(
        &self,
        app: &tauri::AppHandle,
        fx: Id,
        open: bool,
        label: wave_plugin_windows::Label,
        pinned: bool,
        keys_to_plugin: bool,
        docked: bool,
    ) -> Result<(), String> {
        let h = self.handle(fx)?;
        if open {
            let has = match &h {
                Handle::Vst3(h) => h.has_editor(),
                Handle::Clap(h) => h.has_editor(),
                Handle::Lv2(h) => h.has_editor(),
                // Propagate a worker error: collapsing it into NO_EDITOR would
                // mark the cid editor-less permanently in the UI.
                Handle::Remote(h) => h.has_editor()?,
            };
            if !has {
                return Err(NO_EDITOR.into());
            }
        }
        // A remote plugin's editor is a floating window its worker process owns:
        // the app's own window service and main-thread hop do not apply. Its
        // header's events come back as `WindowEvent`s — re-emit them as the same
        // `plugin-*` events the app's window service raises, so the UI drives
        // remote and in-process editors identically.
        if let Handle::Remote(r) = &h {
            r.set_event_handler(remote_window_handler(app));
            // the main window's XID embeds the editor inside the app (X11; 0 floats)
            let xid = app.get_webview_window("main").and_then(|w| crate::plugin_loop::owner_xid(&w)).unwrap_or(0);
            return if open {
                r.open_editor(&label.title, &label.subtitle, label.tag, xid)?;
                let _ = r.set_editor_pinned(pinned);
                let _ = r.set_keys_to_plugin(label.tag, keys_to_plugin);
                if !docked {
                    let _ = r.set_docked(label.tag, false);
                }
                if xid != 0 {
                    centre_window(app, |tag| r.window_rect(tag).ok().flatten(), |tag, at| r.set_visible(tag, true, at).ok(), label.tag);
                }
                Ok(())
            } else {
                r.close_editor()
            };
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let a = app.clone();
        app.run_on_main_thread(move || {
            let w = a.state::<wave_plugin_windows::Service>();
            let opening = cfg!(any(windows, target_os = "macos"))
                && open
                && !match &h {
                    Handle::Vst3(h) => h.is_editor_open(),
                    Handle::Clap(h) => h.is_editor_open(),
                    Handle::Lv2(h) => h.is_editor_open(),
                    Handle::Remote(_) => false,
                };
            if opening {
                wave_plugin_windows::set_keys_to_plugin(fx, keys_to_plugin);
            }
            let r = match (&h, open) {
                (Handle::Vst3(h), true) => h.open_editor(&w, &label).map_err(vst3_editor_error),
                (Handle::Vst3(h), false) => h.close_editor().map_err(vst3_editor_error),
                (Handle::Clap(h), true) => h.open_editor(&w, &label).map_err(clap_editor_error),
                (Handle::Clap(h), false) => h.close_editor().map_err(clap_editor_error),
                (Handle::Lv2(h), true) => h.open_editor(&w, &label),
                (Handle::Lv2(h), false) => h.close_editor(),
                (Handle::Remote(_), _) => unreachable!("remote handles return above"),
            };
            if opening && r.is_err() {
                wave_plugin_windows::set_keys_to_plugin(fx, false);
            }
            if open && r.is_ok() {
                match &h {
                    Handle::Vst3(h) => {
                        let _ = h.set_editor_pinned(pinned);
                    }
                    Handle::Clap(h) => h.set_editor_pinned(pinned),
                    Handle::Lv2(h) => h.set_editor_pinned(pinned),
                    Handle::Remote(_) => {}
                }
                // the remembered home: inside the app's window or out on its own
                if !docked {
                    let _ = w.set_docked(fx, false);
                }
                // an embedded window comes up centred on the app's
                if w.embed_parent() != 0 {
                    centre_window(&a, |tag| w.window_rect(tag), |tag, at| w.set_visible(tag, true, at).ok(), fx);
                }
            }
            let _ = tx.send(r);
        })
        .map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?
    }
}

/// Put the plugin window tagged `tag` in the middle of the main window (`rect`,
/// `show` are the service's or the remote handle's — same semantics either way).
fn centre_window(
    app: &tauri::AppHandle,
    rect: impl Fn(u64) -> Option<(i32, i32, i32, i32)>,
    show: impl Fn(u64, Option<(i32, i32)>) -> Option<bool>,
    tag: u64,
) {
    let Some(m) = crate::plugin_header::MainArea::of(app) else { return };
    let Some((_, _, w, h)) = rect(tag) else { return };
    let at = (m.x + ((m.w * m.scale - f64::from(w)) / 2.0) as i32, m.y + ((m.h * m.scale - f64::from(h)) / 2.0) as i32);
    let _ = show(tag, Some(at));
}

/// A remote plugin window's header events → the same `plugin-*` emits the app's
/// window service produces for in-process editors (app/src/lib.rs). Runs on the
/// iso supervisor thread — only emits, the UI does the work.
fn remote_window_handler(app: &tauri::AppHandle) -> impl Fn(&wave_plugin_iso::WindowEvent) + Send + Sync + 'static {
    use tauri::Emitter;
    let app = app.clone();
    move |ev| match ev {
        wave_plugin_iso::WindowEvent::Settings(id) => {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
            let _ = app.emit("plugin-settings", serde_json::json!({ "id": id }));
        }
        wave_plugin_iso::WindowEvent::Pin(id, pinned) => {
            let _ = app.emit("plugin-pin", serde_json::json!({ "id": id, "pinned": pinned }));
        }
        wave_plugin_iso::WindowEvent::Dock(id, docked) => {
            let _ = app.emit("plugin-dock", serde_json::json!({ "id": id, "docked": docked }));
        }
        wave_plugin_iso::WindowEvent::KeysToPlugin(id, on) => {
            let _ = app.emit("plugin-keys", serde_json::json!({ "id": id, "toPlugin": on }));
        }
        wave_plugin_iso::WindowEvent::Key { tag, code, key, down, shift, ctrl, alt } => {
            let _ = app.emit(
                "plugin-key",
                serde_json::json!({ "id": tag, "code": code, "key": key, "down": down, "shift": shift, "ctrl": ctrl, "alt": alt }),
            );
        }
        wave_plugin_iso::WindowEvent::Chan(id, e, rect) => {
            if matches!(e, wave_plugin_windows::ChanEvent::InsertMenu { .. }) {
                // the list opens in the main window: bring it up under the plugin window
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_focus();
                }
            }
            let _ = app.emit("plugin-chan", crate::plugin_header::chan_payload(*id, e, crate::plugin_header::MainArea::of(&app), *rect));
        }
        wave_plugin_iso::WindowEvent::PluginView(id) => {
            // back to the plugin view: an undocked window's settings-view window goes
            crate::detach::plugtab_close(&app, *id);
            let _ = app.emit("plugin-view", serde_json::json!({ "id": id }));
        }
        wave_plugin_iso::WindowEvent::Moved(id, (x, y, w, h)) => {
            // a floating window's settings view follows it (a docked one's is a DOM panel)
            crate::detach::plugtab_move(&app, *id, (*x, *y, *w, *h));
            let main = crate::plugin_header::MainArea::of(&app);
            let _ = app.emit(
                "plugin-move",
                serde_json::json!({ "id": id, "rect": main.map(|m| m.to_logical(*x, *y, *w, *h)), "view": main.map(|m| serde_json::json!({ "w": m.w, "h": m.h })) }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires WAVE_VST3_TEST_INSTRUMENT and its WAVE_VST3_TEST_CID"]
    fn recovery_allows_a_fresh_instance_of_a_held_instrument() {
        use wave_engine::{Channel, ChannelSrc, Engine, Op, Project};

        let plugin = PluginRef {
            format: PluginRef::VST3.into(),
            path: std::env::var("WAVE_VST3_TEST_INSTRUMENT").unwrap(),
            cid: std::env::var("WAVE_VST3_TEST_CID").unwrap(),
            name: "Recovery test instrument".into(),
            vendor: String::new(),
            state: None,
        };
        let channel = |id| Channel::new(id, "Instrument", "#ffffff", ChannelSrc::Plugin { plugin: plugin.clone() });
        let plugins = Plugins::with_safety(crate::plugin_probe::Safety::with(None, wave_plugin_scan::WorkerSpawn::InProcess));
        let mut project = Project::empty();
        let saved = project.next_id;
        project.channels.push(channel(saved));
        project.next_id += 1;
        plugins.begin_open(true);
        let engine = Engine::new(project, plugins.factory());
        let _rt = engine.create_rt(48000.0, 256);
        plugins.hold_project(&engine.project());
        let fresh = engine.project().next_id;
        engine.apply(&[Op::PutChannel { channel: channel(fresh), index: None }], false, None).unwrap();
        let errors = engine.state().fx_errors;
        assert!(errors[&saved].contains("opened without plugins"));
        assert!(!errors.contains_key(&fresh), "{errors:?}");
        assert!(plugins.handle(fresh).is_ok());
    }

    /// A CLI command neither reads nor rewrites the GUI's marker: the GUI may be running.
    #[test]
    fn the_cli_leaves_the_gui_crash_marker_alone() {
        let plugins = Plugins::headless();
        assert!(plugins.marker.is_none());
        assert!(plugins.crash_suspects().is_empty());
    }

    /// The plugins that were live when the last session died are the next session's crash
    /// suspects; a clean exit names none, and a released plugin leaves the marker.
    #[test]
    fn crash_suspects_come_from_the_marker_a_crashed_session_left_behind() {
        let dir = std::env::temp_dir().join(format!("wave-suspects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("live-plugins.json");
        let vitalium = CrashSuspect {
            format: PluginRef::VST3.into(),
            cid: "Vitalium".repeat(8)[..32].to_owned(),
            name: "Vitalium".into(),
            path: "/vst3/Vitalium.vst3".into(),
        };
        // the "crashed" session left Vitalium in the marker
        write_marker_at(&marker, std::slice::from_ref(&vitalium));
        let plugins =
            Plugins::open(Some(marker.clone()), crate::plugin_probe::Safety::with(None, wave_plugin_scan::WorkerSpawn::InProcess));
        assert_eq!(plugins.crash_suspects(), vec![vitalium.clone()]);
        // this session starts clean: the marker no longer names anybody
        assert_eq!(read_marker_at(&marker), vec![]);
        plugins.clear_crash_suspects();
        assert!(plugins.crash_suspects().is_empty());
        // a live load lands in the marker, and its release takes it out again
        let p = PluginRef {
            format: PluginRef::VST3.into(),
            path: "/vst3/Vitalium.vst3".into(),
            cid: vitalium.cid.clone(),
            name: "Vitalium".into(),
            vendor: String::new(),
            state: None,
        };
        plugins.live_loaded(7, &p);
        assert_eq!(read_marker_at(&marker), vec![vitalium.clone()]);
        plugins.live_released(7);
        assert_eq!(read_marker_at(&marker), vec![]);
        // a normal exit with a plugin still loaded leaves no suspect for the next start
        plugins.live_loaded(8, &p);
        plugins.clean_exit();
        assert_eq!(read_marker_at(&marker), vec![]);
        // a refused load (the factory's error path) never entered the marker
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn block_writes_the_formats_block_list_for_future_scans() {
        let dir = std::env::temp_dir().join(format!("wave-block-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("vst3-blocklist.txt");
        let module = std::path::Path::new("/vst3/BadActor.vst3");
        wave_plugin_scan::BlockList::with_file(&file).block(module);
        let list = wave_plugin_scan::BlockList::with_file(&file);
        assert!(list.contains(module));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scan_entries_and_params_serialise_in_the_shapes_the_ui_expects() {
        let e = ScanEntry {
            format: "lv2".into(),
            path: "/usr/lib/lv2/amp.lv2".into(),
            cid: "http://example.org/amp".into(),
            name: "Amp".into(),
            vendor: "Ex".into(),
            category: "Amplifier".into(),
            unsupported: None,
        };
        let j = serde_json::to_value(&e).unwrap();
        assert_eq!(j["format"], "lv2");
        assert!(j.get("unsupported").is_none());
        let v = ParamInfo::Vst3(wave_vst3::ParamInfo { id: 3, name: "Gain".into(), value: 0.5, display: "-6 dB".into(), def: 1.0 });
        assert_eq!(
            serde_json::to_value(&v).unwrap(),
            serde_json::json!({"id": 3, "name": "Gain", "value": 0.5, "display": "-6 dB", "def": 1.0})
        );
        let spec = wave_lv2::ParamSpec::new(-24.0, 12.0, 0.0, false, false, false, false, vec![], "dB".into());
        let l = ParamInfo::Lv2(wave_lv2::ParamInfo::new(4, "gain", "Gain".into(), &spec, -6.0));
        let j = serde_json::to_value(&l).unwrap();
        assert_eq!((j["id"].as_u64(), j["unit"].as_str(), j["min"].as_f64()), (Some(4), Some("dB"), Some(-24.0)));
        assert_eq!(l.id(), 4);
        assert_eq!(l.name(), "Gain");
    }

    /// The whole path with a real LV2 plugin (Linux, liblilv and `swh-lv2` installed; CI
    /// sets `WAVE_REQUIRE_LV2=1`): scan â†’ slot â†’ live instance â†’ parameter â†’ offline render
    /// at the set gain â†’ save â†’ reopen in a fresh engine â†’ the same sound; and plugin
    /// delay compensation from a plugin that reports latency.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_lv2_effect_renders_saves_and_reopens_with_its_settings() {
        use wave_engine::{Engine, Op, Project};
        const AMP: &str = "http://plugin.org.uk/swh-plugins/amp";
        let required = std::env::var_os("WAVE_REQUIRE_LV2").is_some_and(|v| v == "1");
        let plugins = Plugins::new();
        let scan = plugins.scan(false);
        let Some(amp) = scan.plugins.iter().find(|p| p.cid == AMP).cloned() else {
            assert!(!required, "WAVE_REQUIRE_LV2=1 but {AMP} is not available: {:?}", scan.unavailable);
            eprintln!("skipping: {AMP} not installed ({:?})", scan.unavailable);
            return;
        };
        let dir = std::env::temp_dir().join(format!("wave-lv2-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut p = Project::routed();
        for m in p.inserts.iter_mut() {
            m.fx.clear();
        }
        let e = Engine::new(p, plugins.factory());
        e.save(&dir.join("song.wave")).unwrap();
        let wav = dir.join("sine.wav");
        let sine: Vec<f32> = (0..48_000).map(|i| 0.25 * (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin()).collect();
        wave_engine::sources::write_wav(&wav, &sine, 48_000).unwrap();
        e.import_audio(&[wav], Some((0, 0.0))).unwrap();
        let rms = |x: &[f32]| (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt();
        let dry = rms(&e.render(0.0, 1.0, 0.0, 48_000).unwrap());
        assert!(dry > 0.05, "the clip plays ({dry})");

        let ins = e.project().tracks[0].insert;
        let fx = wave_engine::catalog::new_fx(7000, wave_engine::FxKind::Plugin, 120.0);
        let fx = wave_engine::Fx {
            plugin: Some(PluginRef {
                format: amp.format.clone(),
                path: amp.path.clone(),
                cid: amp.cid.clone(),
                name: amp.name.clone(),
                vendor: amp.vendor.clone(),
                state: None,
            }),
            ..fx
        };
        e.apply(&[Op::PutFx { insert_id: ins, fx, index: None }], false, None).unwrap();
        let _rt = e.create_rt(48_000.0, 256);
        assert!(e.state().fx_errors.is_empty(), "{:?}", e.state().fx_errors);
        let gain = match plugins.params(7000).unwrap().into_iter().find(|p| p.name().to_lowercase().contains("gain")) {
            Some(ParamInfo::Lv2(p)) => p,
            other => panic!("no LV2 gain parameter: {other:?}"),
        };
        plugins.set_param(7000, gain.id, (-6.0 - gain.min) / (gain.max - gain.min)).unwrap();
        let want = 10f64.powf(-6.0 / 20.0);
        let wet = rms(&e.render(0.0, 1.0, 0.0, 48_000).unwrap());
        assert!((wet / dry - want).abs() < 0.01, "rendered gain {} want {want}", wet / dry);

        // the setting lives in the project file
        let saved = dir.join("saved.wave");
        e.save(&saved).unwrap();
        let st = e.project().find_fx(7000).unwrap().1.plugin.clone().unwrap().state;
        assert!(st.is_some_and(|s| !s.is_empty()), "no state saved");
        let plugins2 = Plugins::new();
        let e2 = Engine::new(Project::empty(), plugins2.factory());
        e2.open(&saved).unwrap();
        let again = rms(&e2.render(0.0, 1.0, 0.0, 48_000).unwrap());
        assert!((again / dry - want).abs() < 0.01, "reopened gain {} want {want}", again / dry);

        // a plugin that reports latency is compensated (x42 dpl has look-ahead)
        if let Some(dpl) = scan.plugins.iter().find(|p| p.cid.starts_with("http://gareus.org/oss/lv2/dpl#stereo")) {
            let ins1 = e.project().tracks[1].insert;
            let fx = wave_engine::Fx {
                plugin: Some(PluginRef {
                    format: dpl.format.clone(),
                    path: dpl.path.clone(),
                    cid: dpl.cid.clone(),
                    name: dpl.name.clone(),
                    vendor: dpl.vendor.clone(),
                    state: None,
                }),
                ..wave_engine::catalog::new_fx(7001, wave_engine::FxKind::Plugin, 120.0)
            };
            e.apply(&[Op::PutFx { insert_id: ins1, fx, index: None }], false, None).unwrap();
            let lat = Factory(plugins.clone()).latency(7001).unwrap();
            eprintln!("x42 dpl reports {lat} samples");
            assert!(lat > 0, "dpl should report its look-ahead");
            assert_eq!(e.playback_latency(), lat, "the compensation follows the plugin");
        } else {
            assert!(!required, "WAVE_REQUIRE_LV2=1 but x42 dpl is not installed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plugin_of_an_unknown_format_is_a_load_error_not_a_panic() {
        let f = Plugins::new().factory();
        let p = PluginRef { format: "au".into(), path: "x".into(), cid: "y".into(), name: "Z".into(), vendor: String::new(), state: None };
        let err = f.create(1, &p, 48_000.0, 256, true).err().unwrap();
        assert!(err.contains("does not host `au`"), "{err}");
        // and an LV2 that is not installed (or a platform without LV2) is a sentence too
        let p = PluginRef {
            format: "lv2".into(),
            path: String::new(),
            cid: "urn:wave:not-installed".into(),
            name: "Gone".into(),
            vendor: String::new(),
            state: None,
        };
        let err = f.create(2, &p, 48_000.0, 256, true).err().unwrap();
        assert!(err.starts_with("Gone (LV2): "), "{err}");
        assert!(f.latency(2).is_none() && f.state(2).is_none());
    }
}
