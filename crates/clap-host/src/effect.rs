//! Hosted CLAP effects (`wave_engine::Processor`) and instruments (`wave_engine::Instrument`).
//!
//! Real-time contract: `process()` performs zero allocations, zero locks, zero I/O,
//! and zero panics. All buffers and event queues are pre-allocated in `prepare()`.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use wave_engine::{InstEvent, InstMsg, Instrument, ProcessCtx, Processor};
use wave_plugin_windows::event_loop::{self, SourceKey};
use wave_plugin_windows::{Label, Service};

use crate::editor::{EditorSession, GuiRequests};
use crate::error::ClapError;
use crate::main_thread::{in_audio_thread, is_audio_thread, is_main_thread, on_main_thread, post_main_thread};
use crate::module::{cstr_to_string, Module};
use crate::scan::PluginInfo;
use crate::sys::{
    clap_audio_buffer, clap_audio_port_info, clap_event_header, clap_event_midi, clap_event_note, clap_event_note_expression,
    clap_event_param_value, clap_event_transport, clap_host, clap_host_gui, clap_host_latency, clap_host_log, clap_host_params,
    clap_host_posix_fd_support, clap_host_state, clap_host_thread_check, clap_host_timer_support, clap_id, clap_input_events, clap_istream,
    clap_note_port_info, clap_ostream, clap_output_events, clap_param_info, clap_plugin, clap_plugin_audio_ports, clap_plugin_gui,
    clap_plugin_latency, clap_plugin_note_ports, clap_plugin_params, clap_plugin_posix_fd_support, clap_plugin_state,
    clap_plugin_timer_support, clap_process, CLAP_BEATTIME_FACTOR, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI, CLAP_EVENT_NOTE_EXPRESSION,
    CLAP_EVENT_NOTE_OFF, CLAP_EVENT_NOTE_ON, CLAP_EVENT_PARAM_VALUE, CLAP_EVENT_TRANSPORT, CLAP_EXT_AUDIO_PORTS, CLAP_EXT_GUI,
    CLAP_EXT_LATENCY, CLAP_EXT_LOG, CLAP_EXT_NOTE_PORTS, CLAP_EXT_PARAMS, CLAP_EXT_POSIX_FD_SUPPORT, CLAP_EXT_STATE, CLAP_EXT_THREAD_CHECK,
    CLAP_EXT_TIMER_SUPPORT, CLAP_NOTE_DIALECT_CLAP, CLAP_NOTE_DIALECT_MIDI, CLAP_NOTE_EXPRESSION_TUNING, CLAP_PARAM_IS_BYPASS,
    CLAP_PARAM_IS_HIDDEN, CLAP_PARAM_IS_READONLY, CLAP_POSIX_FD_READ, CLAP_PROCESS_ERROR, CLAP_SECTIME_FACTOR,
    CLAP_TRANSPORT_HAS_BEATS_TIMELINE, CLAP_TRANSPORT_HAS_SECONDS_TIMELINE, CLAP_TRANSPORT_HAS_TEMPO, CLAP_TRANSPORT_HAS_TIME_SIGNATURE,
    CLAP_TRANSPORT_IS_PLAYING, CLAP_VERSION,
};

/// Maximum state blob accepted from a plugin (64 MiB, matching `wave-vst3`).
pub const MAX_STATE_BYTES: usize = 64 * 1024 * 1024;
const PARAM_RING_CAPACITY: usize = 512;
const EVENT_CAPACITY: usize = 2048;
const MAX_PORTS: usize = 64;

/// One parameter of a hosted CLAP plugin, matching Synkopa's `plugin_params` shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamInfo {
    pub id: u32,
    pub name: String,
    /// Normalized 0..=1.
    pub value: f64,
    pub display: String,
    /// Default value, normalized 0..=1.
    pub def: f64,
}

#[derive(Debug, Clone)]
struct ParamSpec {
    id: u32,
    name: String,
    min: f64,
    max: f64,
    def: f64,
    cookie: usize,
    visible: bool,
}

impl ParamSpec {
    fn normalize(&self, plain: f64) -> f64 {
        let span = self.max - self.min;
        if span <= 0.0 || !span.is_finite() {
            0.0
        } else {
            ((plain - self.min) / span).clamp(0.0, 1.0)
        }
    }

    fn denormalize(&self, norm: f64) -> f64 {
        let span = self.max - self.min;
        if span <= 0.0 || !span.is_finite() {
            self.min
        } else {
            self.min + norm.clamp(0.0, 1.0) * span
        }
    }
}

/// Compact RT-safe lookup entry (sorted by `id`).
#[derive(Debug, Clone, Copy)]
struct RtParamEntry {
    id: u32,
    min: f64,
    max: f64,
    cookie: usize,
}

impl RtParamEntry {
    fn denormalize(self, norm: f64) -> f64 {
        let span = self.max - self.min;
        if span <= 0.0 || !span.is_finite() {
            self.min
        } else {
            self.min + norm.clamp(0.0, 1.0) * span
        }
    }
}

/// Restart lifecycle states shared between `host_request_restart`, the RT audio runner,
/// and the cross-platform UI-thread relay.
const RESTART_IDLE: u8 = 0;
const RESTART_REQUESTED: u8 = 1;
const RESTART_STOPPED: u8 = 2;
const RESTART_RUNNING: u8 = 3;

/// Message sent from the main thread to the RT thread over the lock-free parameter ring.
#[derive(Debug, Clone, Copy)]
enum ParamMsg {
    /// Set parameter value directly using freshly-resolved plain value & cookie.
    Set { generation: u32, id: u32, plain: f64, cookie: usize },
}

/// How an instrument expects note-on/note-off events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteMode {
    Clap,
    Midi,
}

/// Host data attached to `clap_host.host_data`.
struct HostState {
    plugin_ptr: AtomicUsize,
    params_ext_ptr: AtomicUsize,
    alive: Arc<AtomicBool>,
    activated: Arc<AtomicBool>,
    processing: Arc<AtomicBool>,
    dirty: AtomicBool,
    latency_changed: AtomicBool,
    restart_state: Arc<AtomicU8>,
    callback_requested: Arc<AtomicBool>,
    params_rescan_flags: AtomicU32,
    gui_requests: Arc<GuiRequests>,
    next_timer_id: AtomicU32,
    timers: Mutex<HashMap<u32, SourceKey>>,
    fds: Mutex<HashMap<i32, SourceKey>>,
}

/// Cross-platform background relay that drains audio-thread `callback_requested` flags
/// and running-graph `RESTART_STOPPED` transitions onto the UI thread without relying on
/// the Linux-only GLib event loop or allocating on the audio thread.
fn register_relay(shared: Weak<Shared>) {
    static ENTRIES: OnceLock<Mutex<Vec<Weak<Shared>>>> = OnceLock::new();
    let list = ENTRIES.get_or_init(|| {
        let list = Mutex::new(Vec::<Weak<Shared>>::new());
        let _ = std::thread::Builder::new().name("clap-host-relay".into()).spawn(|| loop {
            std::thread::sleep(Duration::from_millis(16));
            let Some(entries) = ENTRIES.get() else {
                continue;
            };
            let live: Vec<Arc<Shared>> = {
                let mut guard = entries.lock();
                guard.retain(|w| w.strong_count() > 0);
                guard.iter().filter_map(Weak::upgrade).collect()
            };
            for sh in live {
                let state = unsafe { &*sh.core.host_state };
                if !sh.core.alive.load(Ordering::Acquire) {
                    continue;
                }
                if state.callback_requested.swap(false, Ordering::AcqRel) {
                    let sh_cb = Arc::clone(&sh);
                    post_main_thread(move || {
                        if !sh_cb.core.alive.load(Ordering::Acquire) {
                            return;
                        }
                        let p = sh_cb.core.plugin;
                        if let Some(cb) = unsafe { (*p).on_main_thread } {
                            unsafe { cb(p) };
                        }
                    });
                }
                let rs = state.restart_state.load(Ordering::Acquire);
                let ready = rs == RESTART_STOPPED || (rs == RESTART_REQUESTED && !sh.core.processing.load(Ordering::Acquire));
                if ready && state.restart_state.compare_exchange(rs, RESTART_RUNNING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    let sh_rs = Arc::clone(&sh);
                    post_main_thread(move || {
                        sh_rs.perform_restart_on_main();
                    });
                }
            }
        });
        list
    });
    list.lock().push(shared);
}

static HOST_THREAD_CHECK: clap_host_thread_check =
    clap_host_thread_check { is_main_thread: Some(host_is_main_thread), is_audio_thread: Some(host_is_audio_thread) };

static HOST_PARAMS: clap_host_params =
    clap_host_params { rescan: Some(host_params_rescan), clear: Some(host_params_clear), request_flush: Some(host_params_request_flush) };

static HOST_STATE: clap_host_state = clap_host_state { mark_dirty: Some(host_state_mark_dirty) };

static HOST_LATENCY: clap_host_latency = clap_host_latency { changed: Some(host_latency_changed) };

static HOST_GUI: clap_host_gui = clap_host_gui {
    resize_hints_changed: Some(host_gui_resize_hints_changed),
    request_resize: Some(host_gui_request_resize),
    request_show: Some(host_gui_request_show),
    request_hide: Some(host_gui_request_hide),
    closed: Some(host_gui_closed),
};

static HOST_LOG: clap_host_log = clap_host_log { log: Some(host_log) };

static HOST_TIMER_SUPPORT: clap_host_timer_support =
    clap_host_timer_support { register_timer: Some(host_register_timer), unregister_timer: Some(host_unregister_timer) };

static HOST_POSIX_FD_SUPPORT: clap_host_posix_fd_support = clap_host_posix_fd_support {
    register_fd: Some(host_register_fd),
    modify_fd: Some(host_modify_fd),
    unregister_fd: Some(host_unregister_fd),
};

unsafe extern "C" fn host_get_extension(_host: *const clap_host, id: *const c_char) -> *const c_void {
    if id.is_null() {
        return std::ptr::null();
    }
    let bytes = unsafe { CStr::from_ptr(id) }.to_bytes_with_nul();
    if bytes == CLAP_EXT_THREAD_CHECK {
        (&HOST_THREAD_CHECK as *const clap_host_thread_check).cast()
    } else if bytes == CLAP_EXT_PARAMS {
        (&HOST_PARAMS as *const clap_host_params).cast()
    } else if bytes == CLAP_EXT_STATE {
        (&HOST_STATE as *const clap_host_state).cast()
    } else if bytes == CLAP_EXT_LATENCY {
        (&HOST_LATENCY as *const clap_host_latency).cast()
    } else if bytes == CLAP_EXT_GUI {
        (&HOST_GUI as *const clap_host_gui).cast()
    } else if bytes == CLAP_EXT_LOG {
        (&HOST_LOG as *const clap_host_log).cast()
    } else if bytes == CLAP_EXT_TIMER_SUPPORT && event_loop::is_installed() {
        (&HOST_TIMER_SUPPORT as *const clap_host_timer_support).cast()
    } else if cfg!(unix) && bytes == CLAP_EXT_POSIX_FD_SUPPORT && event_loop::is_installed() {
        (&HOST_POSIX_FD_SUPPORT as *const clap_host_posix_fd_support).cast()
    } else {
        std::ptr::null()
    }
}

unsafe extern "C" fn host_request_restart(host: *const clap_host) {
    if let Some(s) = host_state(host) {
        let _ = s.restart_state.compare_exchange(RESTART_IDLE, RESTART_REQUESTED, Ordering::AcqRel, Ordering::Acquire);
    }
}
unsafe extern "C" fn host_request_process(_host: *const clap_host) {}

unsafe extern "C" fn host_request_callback(host: *const clap_host) {
    let Some(state) = host_state(host) else {
        return;
    };
    let ptr = state.plugin_ptr.load(Ordering::Acquire);
    if ptr == 0 {
        return;
    }
    // Never allocate or touch the UI dispatcher from the real-time audio thread:
    // set a lock-free atomic flag that the UI event loop drains on the main thread.
    if is_audio_thread() {
        state.callback_requested.store(true, Ordering::Release);
        return;
    }
    let alive = Arc::clone(&state.alive);
    post_main_thread(move || {
        if !alive.load(Ordering::Acquire) {
            return;
        }
        let plugin = ptr as *const clap_plugin;
        if let Some(cb) = unsafe { (*plugin).on_main_thread } {
            unsafe { cb(plugin) };
        }
    });
}

unsafe extern "C" fn host_is_main_thread(_host: *const clap_host) -> bool {
    is_main_thread()
}

unsafe extern "C" fn host_is_audio_thread(_host: *const clap_host) -> bool {
    is_audio_thread()
}

unsafe extern "C" fn host_params_rescan(host: *const clap_host, flags: u32) {
    if let Some(s) = host_state(host) {
        s.dirty.store(true, Ordering::Release);
        s.params_rescan_flags.fetch_or(flags.max(1), Ordering::Release);
    }
}

unsafe extern "C" fn host_params_clear(_host: *const clap_host, _param_id: clap_id, _flags: u32) {}

unsafe extern "C" fn host_params_request_flush(host: *const clap_host) {
    let Some(s) = host_state(host) else {
        return;
    };
    s.dirty.store(true, Ordering::Release);
    // CLAP 1.2: `params.flush` may only be called on the main thread while deactivated;
    // activated instances receive parameter updates via the audio runner.
    if s.activated.load(Ordering::Acquire) || s.processing.load(Ordering::Acquire) {
        return;
    }
    let plugin_addr = s.plugin_ptr.load(Ordering::Acquire);
    let params_addr = s.params_ext_ptr.load(Ordering::Acquire);
    if plugin_addr == 0 || params_addr == 0 {
        return;
    }
    let alive = Arc::clone(&s.alive);
    let activated = Arc::clone(&s.activated);
    let processing = Arc::clone(&s.processing);
    post_main_thread(move || {
        if !alive.load(Ordering::Acquire) || activated.load(Ordering::Acquire) || processing.load(Ordering::Acquire) {
            return;
        }
        let plugin = plugin_addr as *const clap_plugin;
        let ext = unsafe { &*(params_addr as *const clap_plugin_params) };
        if let Some(flush) = ext.flush {
            let empty_in = InEventQueue::with_capacity(0);
            let in_ev = empty_in.as_clap_input_events();
            let mut sink = OutSink::default();
            let out_ev = sink.as_clap_output_events();
            unsafe { flush(plugin, &in_ev, &out_ev) };
        }
    });
}

unsafe extern "C" fn host_register_timer(host: *const clap_host, period_ms: u32, timer_id: *mut clap_id) -> bool {
    if timer_id.is_null() {
        return false;
    }
    let (Some(s), Some(ev_loop)) = (host_state(host), event_loop::current()) else {
        return false;
    };
    let plugin_addr = s.plugin_ptr.load(Ordering::Acquire);
    if plugin_addr == 0 {
        return false;
    }
    let plugin = plugin_addr as *const clap_plugin;
    let ext_ptr = unsafe { (*plugin).get_extension.map_or(std::ptr::null(), |f| f(plugin, CLAP_EXT_TIMER_SUPPORT.as_ptr().cast())) };
    if ext_ptr.is_null() {
        return false;
    }
    let ext_addr = ext_ptr as usize;
    let id = s.next_timer_id.fetch_add(1, Ordering::Relaxed);
    let alive = Arc::clone(&s.alive);
    let period = Duration::from_millis(u64::from(period_ms.max(1)));
    let key = ev_loop.add_timer(
        period,
        Box::new(move || {
            if !alive.load(Ordering::Acquire) {
                return;
            }
            let ext = unsafe { &*(ext_addr as *const clap_plugin_timer_support) };
            if let Some(on_timer) = ext.on_timer {
                unsafe { on_timer(plugin_addr as *const clap_plugin, id) };
            }
        }),
    );
    s.timers.lock().insert(id, key);
    unsafe { *timer_id = id };
    true
}

unsafe extern "C" fn host_unregister_timer(host: *const clap_host, timer_id: clap_id) -> bool {
    let Some(s) = host_state(host) else {
        return false;
    };
    let Some(key) = s.timers.lock().remove(&timer_id) else {
        return false;
    };
    if let Some(ev_loop) = event_loop::current() {
        ev_loop.remove(key);
    }
    true
}

unsafe extern "C" fn host_register_fd(host: *const clap_host, fd: c_int, flags: u32) -> bool {
    // `EventLoop::watch_fd` currently subscribes to read/error readiness only; reject
    // write-interest requests instead of silently reporting success.
    if flags == 0 || (flags & crate::sys::CLAP_POSIX_FD_WRITE) != 0 {
        return false;
    }
    let (Some(s), Some(ev_loop)) = (host_state(host), event_loop::current()) else {
        return false;
    };
    let plugin_addr = s.plugin_ptr.load(Ordering::Acquire);
    if plugin_addr == 0 {
        return false;
    }
    let plugin = plugin_addr as *const clap_plugin;
    let ext_ptr = unsafe { (*plugin).get_extension.map_or(std::ptr::null(), |f| f(plugin, CLAP_EXT_POSIX_FD_SUPPORT.as_ptr().cast())) };
    if ext_ptr.is_null() {
        return false;
    }
    let ext_addr = ext_ptr as usize;
    let alive = Arc::clone(&s.alive);
    let Some(key) = ev_loop.watch_fd(
        fd,
        Box::new(move || {
            if !alive.load(Ordering::Acquire) {
                return;
            }
            let ext = unsafe { &*(ext_addr as *const clap_plugin_posix_fd_support) };
            if let Some(on_fd) = ext.on_fd {
                unsafe { on_fd(plugin_addr as *const clap_plugin, fd, CLAP_POSIX_FD_READ) };
            }
        }),
    ) else {
        return false;
    };
    if let Some(old) = s.fds.lock().insert(fd, key) {
        ev_loop.remove(old);
    }
    true
}

unsafe extern "C" fn host_modify_fd(host: *const clap_host, fd: c_int, flags: u32) -> bool {
    let Some(s) = host_state(host) else {
        return false;
    };
    if !s.fds.lock().contains_key(&fd) {
        return false;
    }
    if flags == 0 {
        return unsafe { host_unregister_fd(host, fd) };
    }
    if (flags & crate::sys::CLAP_POSIX_FD_WRITE) != 0 {
        return false;
    }
    true
}

unsafe extern "C" fn host_unregister_fd(host: *const clap_host, fd: c_int) -> bool {
    let Some(s) = host_state(host) else {
        return false;
    };
    let Some(key) = s.fds.lock().remove(&fd) else {
        return false;
    };
    if let Some(ev_loop) = event_loop::current() {
        ev_loop.remove(key);
    }
    true
}

unsafe extern "C" fn host_state_mark_dirty(host: *const clap_host) {
    if let Some(s) = host_state(host) {
        s.dirty.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_latency_changed(host: *const clap_host) {
    if let Some(s) = host_state(host) {
        s.latency_changed.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_gui_resize_hints_changed(_host: *const clap_host) {}

unsafe extern "C" fn host_gui_request_resize(host: *const clap_host, width: u32, height: u32) -> bool {
    if let Some(s) = host_state(host) {
        s.gui_requests.request_resize(width, height);
        true
    } else {
        false
    }
}

unsafe extern "C" fn host_gui_request_show(_host: *const clap_host) -> bool {
    true
}

unsafe extern "C" fn host_gui_request_hide(_host: *const clap_host) -> bool {
    true
}

unsafe extern "C" fn host_gui_closed(host: *const clap_host, _was_destroyed: bool) {
    if let Some(s) = host_state(host) {
        s.gui_requests.mark_closed();
    }
}

unsafe extern "C" fn host_log(_host: *const clap_host, severity: i32, msg: *const c_char) {
    if msg.is_null() || is_audio_thread() {
        return;
    }
    let text = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
    match severity {
        0 => log::debug!("clap plugin: {text}"),
        1 => log::info!("clap plugin: {text}"),
        2 => log::warn!("clap plugin: {text}"),
        _ => log::error!("clap plugin: {text}"),
    }
}

unsafe fn host_state<'a>(host: *const clap_host) -> Option<&'a HostState> {
    if host.is_null() {
        return None;
    }
    let ptr = unsafe { (*host).host_data }.cast::<HostState>();
    (!ptr.is_null()).then(|| unsafe { &*ptr })
}

// --- Core plugin lifetime ---

struct PluginCore {
    _module: Arc<Module>,
    plugin: *const clap_plugin,
    host: *mut clap_host,
    host_state: *mut HostState,
    alive: Arc<AtomicBool>,
    params_ext: *const clap_plugin_params,
    state_ext: *const clap_plugin_state,
    latency_ext: *const clap_plugin_latency,
    gui_ext: *const clap_plugin_gui,
    activated: Arc<AtomicBool>,
    processing: Arc<AtomicBool>,
    sample_rate: Mutex<f64>,
    max_block: Mutex<u32>,
}

// SAFETY: Main-thread methods are marshaled via `on_main_thread`; audio thread
// only calls `process()` while the plugin is activated and alive.
unsafe impl Send for PluginCore {}
unsafe impl Sync for PluginCore {}

impl Drop for PluginCore {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        let plugin_addr = self.plugin as usize;
        let host_addr = self.host as usize;
        let host_state_addr = self.host_state as usize;
        let activated = self.activated.swap(false, Ordering::AcqRel);
        let processing = self.processing.swap(false, Ordering::AcqRel);
        on_main_thread(move || {
            let plugin = plugin_addr as *const clap_plugin;
            let host = host_addr as *mut clap_host;
            let state = host_state_addr as *mut HostState;
            unsafe {
                if let Some(ev_loop) = event_loop::current() {
                    for (_, key) in (*state).timers.lock().drain() {
                        ev_loop.remove(key);
                    }
                    for (_, key) in (*state).fds.lock().drain() {
                        ev_loop.remove(key);
                    }
                }
                (*state).plugin_ptr.store(0, Ordering::Release);
                (*state).params_ext_ptr.store(0, Ordering::Release);
                if processing {
                    if let Some(stop) = (*plugin).stop_processing {
                        in_audio_thread(|| stop(plugin));
                    }
                }
                if activated {
                    if let Some(deact) = (*plugin).deactivate {
                        deact(plugin);
                    }
                }
                if let Some(destroy) = (*plugin).destroy {
                    destroy(plugin);
                }
                drop(Box::from_raw(host));
                drop(Box::from_raw(state));
            }
        });
    }
}

struct Shared {
    info: PluginInfo,
    /// Held on the UI thread while the editor is open; declared before `core` and
    /// explicitly closed on the main thread in `Drop` so it never outlives the plugin.
    editor: Mutex<Option<SendEditor>>,
    core: Arc<PluginCore>,
    specs: Mutex<Vec<ParamSpec>>,
    param_tx: Mutex<rtrb::Producer<ParamMsg>>,
    param_gen: AtomicU32,
    /// Lock-free channel sending complete replacement RT parameter tables to `RtRunner`.
    rt_table_tx: Mutex<rtrb::Producer<(u32, Vec<RtParamEntry>)>>,
    /// Lock-free return channel so old RT parameter tables are freed on the main thread, never RT.
    rt_table_garbage_rx: Mutex<rtrb::Consumer<Vec<RtParamEntry>>>,
    latency: AtomicU32,
    gui_requests: Arc<GuiRequests>,
    editor_open: Arc<AtomicBool>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(ed) = self.editor.get_mut().take() {
            on_main_thread(move || drop(ed));
        }
        self.editor_open.store(false, Ordering::Release);
    }
}

impl Shared {
    /// Re-query parameter descriptors if the plugin called `host_params_rescan`, publishing
    /// a complete replacement RT table and bumping `param_gen` so stale queued updates are retired.
    /// Must be called on the main thread.
    fn refresh_params_on_main(&self) {
        let flags = unsafe { (*self.core.host_state).params_rescan_flags.swap(0, Ordering::AcqRel) };
        if flags == 0 {
            return;
        }
        let fresh = query_params(self.core.plugin, self.core.params_ext);
        let mut rt_table: Vec<RtParamEntry> =
            fresh.iter().map(|s| RtParamEntry { id: s.id, min: s.min, max: s.max, cookie: s.cookie }).collect();
        rt_table.sort_by_key(|p| p.id);
        let next_gen = self.param_gen.load(Ordering::Acquire).wrapping_add(1);
        // Drain any old tables returned from the audio thread so they are freed here.
        {
            let mut garbage = self.rt_table_garbage_rx.lock();
            while garbage.pop().is_ok() {}
        }
        // Publish the generation and UI descriptors only if the audio thread
        // can receive the corresponding table. Otherwise retry the rescan.
        let mut specs = self.specs.lock();
        if self.rt_table_tx.lock().push((next_gen, rt_table)).is_ok() {
            *specs = fresh;
            self.param_gen.store(next_gen, Ordering::Release);
        } else {
            unsafe { (*self.core.host_state).params_rescan_flags.fetch_or(flags, Ordering::Release) };
        }
    }

    /// Perform a deactivate -> rescan -> activate -> latency-refresh cycle on the main thread
    /// once the audio runner has stopped processing (or while idle).
    fn perform_restart_on_main(&self) {
        if !self.core.alive.load(Ordering::Acquire) {
            unsafe { (*self.core.host_state).restart_state.store(RESTART_IDLE, Ordering::Release) };
            return;
        }
        let sr = *self.core.sample_rate.lock();
        let block = *self.core.max_block.lock();
        let p = unsafe { &*self.core.plugin };
        if self.core.activated.swap(false, Ordering::AcqRel) {
            if let Some(deact) = p.deactivate {
                unsafe { deact(self.core.plugin) };
            }
        }
        self.refresh_params_on_main();
        if let Some(act) = p.activate {
            if unsafe { act(self.core.plugin, sr, 1, block) } {
                self.core.activated.store(true, Ordering::Release);
            }
        }
        let lat = read_latency(&self.core);
        self.latency.store(lat, Ordering::Release);
        unsafe { (*self.core.host_state).restart_state.store(RESTART_IDLE, Ordering::Release) };
    }

    /// Perform a pending `request_restart` cycle on the main thread when idle.
    fn service_restart_if_idle(&self) {
        let state = unsafe { &*self.core.host_state };
        if self.core.processing.load(Ordering::Acquire) {
            return;
        }
        let rs = state.restart_state.load(Ordering::Acquire);
        if (rs == RESTART_REQUESTED || rs == RESTART_STOPPED)
            && state.restart_state.compare_exchange(rs, RESTART_RUNNING, Ordering::AcqRel, Ordering::Acquire).is_ok()
        {
            self.perform_restart_on_main();
        }
    }
}

/// Wrapper so `EditorSession` can be stored inside `Shared` (all access is on the UI thread).
struct SendEditor(EditorSession);
unsafe impl Send for SendEditor {}

/// Non-real-time handle kept by the app for each live CLAP effect or instrument.
#[derive(Clone)]
pub struct ClapHandle {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for ClapHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClapHandle").field("id", &self.shared.info.cid).field("name", &self.shared.info.name).finish()
    }
}

impl ClapHandle {
    pub fn info(&self) -> &PluginInfo {
        &self.shared.info
    }

    pub fn params(&self) -> Vec<ParamInfo> {
        self.shared.service_restart_if_idle();
        let shared = Arc::clone(&self.shared);
        on_main_thread(move || {
            shared.refresh_params_on_main();
            let ext = shared.core.params_ext;
            if ext.is_null() {
                return Vec::new();
            }
            let p_ext = unsafe { &*ext };
            let specs = shared.specs.lock();
            let mut out = Vec::with_capacity(specs.len());
            for spec in specs.iter() {
                if !spec.visible {
                    continue;
                }
                let mut plain = spec.def;
                if let Some(get_val) = p_ext.get_value {
                    unsafe {
                        get_val(shared.core.plugin, spec.id, &mut plain);
                    }
                }
                let display = format_param_value(shared.core.plugin, p_ext, spec.id, plain);
                out.push(ParamInfo {
                    id: spec.id,
                    name: spec.name.clone(),
                    value: spec.normalize(plain),
                    display,
                    def: spec.normalize(spec.def),
                });
            }
            out
        })
    }

    pub fn set_param(&self, id: u32, value: f64) -> Result<(), ClapError> {
        if unsafe { (*self.shared.core.host_state).params_rescan_flags.load(Ordering::Acquire) } != 0 {
            let shared = Arc::clone(&self.shared);
            on_main_thread(move || shared.refresh_params_on_main());
        }
        let norm = value.clamp(0.0, 1.0);
        let (plain, cookie, generation) = {
            let specs = self.shared.specs.lock();
            let Some(spec) = specs.iter().find(|s| s.id == id) else {
                return Err(ClapError::UnknownParam(id));
            };
            (spec.denormalize(norm), spec.cookie, self.shared.param_gen.load(Ordering::Acquire))
        };
        let _ = self.shared.param_tx.lock().push(ParamMsg::Set { generation, id, plain, cookie });
        unsafe {
            (*self.shared.core.host_state).dirty.store(true, Ordering::Release);
        }
        // CLAP 1.2: only flush on the main thread when the plugin is deactivated;
        // activated plugins receive parameter updates on the audio thread via `param_tx`.
        let core = Arc::clone(&self.shared.core);
        if !core.activated.load(Ordering::Acquire) && !core.params_ext.is_null() {
            on_main_thread(move || {
                if core.activated.load(Ordering::Acquire) {
                    return;
                }
                let p_ext = unsafe { &*core.params_ext };
                if let Some(flush) = p_ext.flush {
                    let mut q = InEventQueue::with_capacity(1);
                    q.push_param(0, id, cookie as *mut c_void, plain);
                    let in_ev = q.as_clap_input_events();
                    let mut sink = OutSink::default();
                    let out_ev = sink.as_clap_output_events();
                    unsafe { flush(core.plugin, &in_ev, &out_ev) };
                }
            });
        }
        Ok(())
    }

    pub fn get_state(&self) -> Result<Vec<u8>, ClapError> {
        let shared = Arc::clone(&self.shared);
        on_main_thread(move || {
            let ext = shared.core.state_ext;
            if ext.is_null() {
                return Ok(Vec::new());
            }
            let s_ext = unsafe { &*ext };
            let Some(save) = s_ext.save else {
                return Ok(Vec::new());
            };
            let mut buf = Vec::<u8>::new();
            let mut overflow = false;
            let mut ctx = OStreamCtx { buf: &mut buf, overflow: &mut overflow };
            let stream = clap_ostream { ctx: (&mut ctx as *mut OStreamCtx).cast(), write: Some(ostream_write) };
            let ok = unsafe { save(shared.core.plugin, &stream) };
            if overflow {
                return Err(ClapError::State { id: shared.info.cid.clone(), message: format!("state exceeds {MAX_STATE_BYTES} bytes") });
            }
            if !ok {
                return Err(ClapError::State { id: shared.info.cid.clone(), message: "clap.state.save returned false".into() });
            }
            Ok(buf)
        })
    }

    pub fn take_state_changed(&self) -> bool {
        unsafe { (*self.shared.core.host_state).dirty.swap(false, Ordering::AcqRel) }
    }

    pub fn latency(&self) -> usize {
        if unsafe { (*self.shared.core.host_state).latency_changed.swap(false, Ordering::AcqRel) } {
            let core = Arc::clone(&self.shared.core);
            let updated = on_main_thread(move || read_latency(&core));
            self.shared.latency.store(updated, Ordering::Release);
        }
        self.shared.latency.load(Ordering::Acquire) as usize
    }

    pub fn has_editor(&self) -> bool {
        !self.shared.core.gui_ext.is_null()
    }

    pub fn is_editor_open(&self) -> bool {
        self.shared.editor_open.load(Ordering::Acquire)
    }

    pub fn open_editor(&self, windows: &Service, label: &Label) -> Result<(), ClapError> {
        if !windows.on_owner_thread() {
            return Err(ClapError::WrongThread);
        }
        if self.shared.core.gui_ext.is_null() {
            return Err(ClapError::NoEditor);
        }
        {
            let guard = self.shared.editor.lock();
            if let Some(existing) = guard.as_ref() {
                if self.is_editor_open() {
                    existing.0.show();
                    return Ok(());
                }
            }
        }
        // Clear any stale closed editor first.
        self.shared.editor.lock().take();

        let shared_close = Arc::downgrade(&self.shared);
        let session = unsafe {
            EditorSession::open(
                self.shared.core.plugin,
                self.shared.core.gui_ext,
                windows,
                label,
                Arc::clone(&self.shared.gui_requests),
                Arc::clone(&self.shared.editor_open),
                move || {
                    if let Some(s) = shared_close.upgrade() {
                        s.editor.lock().take();
                    }
                },
            )?
        };
        *self.shared.editor.lock() = Some(SendEditor(session));
        Ok(())
    }

    pub fn close_editor(&self) -> Result<(), ClapError> {
        self.shared.editor.lock().take();
        Ok(())
    }

    pub fn set_editor_pinned(&self, pinned: bool) {
        if let Some(ed) = self.shared.editor.lock().as_ref() {
            ed.0.set_pinned(pinned);
        }
    }
}

fn format_param_value(plugin: *const clap_plugin, ext: &clap_plugin_params, id: u32, plain: f64) -> String {
    if let Some(v2t) = ext.value_to_text {
        let mut buf = [0 as c_char; 128];
        if unsafe { v2t(plugin, id, plain, buf.as_mut_ptr(), buf.len() as u32) } {
            let s = unsafe { cstr_to_string(buf.as_ptr()) };
            if !s.is_empty() {
                return s;
            }
        }
    }
    format!("{plain:.3}")
}

fn read_latency(core: &PluginCore) -> u32 {
    if core.latency_ext.is_null() {
        return 0;
    }
    let ext = unsafe { &*core.latency_ext };
    ext.get.map_or(0, |f| unsafe { f(core.plugin) })
}

// --- Streams for state save / load ---

struct OStreamCtx<'a> {
    buf: &'a mut Vec<u8>,
    overflow: &'a mut bool,
}

unsafe extern "C" fn ostream_write(stream: *const clap_ostream, buffer: *const c_void, size: u64) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    let ctx = unsafe { &mut *(*stream).ctx.cast::<OStreamCtx>() };
    let n = size as usize;
    if ctx.buf.len().saturating_add(n) > MAX_STATE_BYTES {
        *ctx.overflow = true;
        return -1;
    }
    let slice = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), n) };
    ctx.buf.extend_from_slice(slice);
    size as i64
}

struct IStreamCtx<'a> {
    data: &'a [u8],
    pos: usize,
}

unsafe extern "C" fn istream_read(stream: *const clap_istream, buffer: *mut c_void, size: u64) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    let ctx = unsafe { &mut *(*stream).ctx.cast::<IStreamCtx>() };
    let remaining = ctx.data.len().saturating_sub(ctx.pos);
    let to_read = remaining.min(size as usize);
    if to_read > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(ctx.data.as_ptr().add(ctx.pos), buffer.cast::<u8>(), to_read);
        }
        ctx.pos += to_read;
    }
    to_read as i64
}

// --- Pre-allocated RT event queue ---

#[derive(Clone, Copy)]
enum EventItem {
    Param(clap_event_param_value),
    Note(clap_event_note),
    NoteExpr(clap_event_note_expression),
    Midi(clap_event_midi),
}

impl EventItem {
    fn header_ptr(&self) -> *const clap_event_header {
        match self {
            EventItem::Param(e) => &e.header,
            EventItem::Note(e) => &e.header,
            EventItem::NoteExpr(e) => &e.header,
            EventItem::Midi(e) => &e.header,
        }
    }

    fn time(&self) -> u32 {
        match self {
            EventItem::Param(e) => e.header.time,
            EventItem::Note(e) => e.header.time,
            EventItem::NoteExpr(e) => e.header.time,
            EventItem::Midi(e) => e.header.time,
        }
    }
}

struct InEventQueue {
    items: Vec<EventItem>,
}

impl InEventQueue {
    fn with_capacity(cap: usize) -> Self {
        Self { items: Vec::with_capacity(cap) }
    }

    fn clear(&mut self) {
        self.items.clear();
    }

    fn push(&mut self, item: EventItem) {
        if self.items.len() < self.items.capacity() {
            self.items.push(item);
        }
    }

    fn push_param(&mut self, time: u32, param_id: u32, cookie: *mut c_void, value: f64) {
        self.push(EventItem::Param(clap_event_param_value {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_param_value>() as u32,
                time,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_PARAM_VALUE,
                flags: 0,
            },
            param_id,
            cookie,
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value,
        }));
    }

    fn push_note(&mut self, time: u32, ty: u16, key: u8, note_id: i32, velocity: f64) {
        self.push(EventItem::Note(clap_event_note {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_note>() as u32,
                time,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: ty,
                flags: 0,
            },
            note_id,
            port_index: 0,
            channel: 0,
            key: key as i16,
            velocity,
        }));
    }

    fn push_tuning(&mut self, time: u32, key: u8, note_id: i32, semitones: f64) {
        self.push(EventItem::NoteExpr(clap_event_note_expression {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_note_expression>() as u32,
                time,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_NOTE_EXPRESSION,
                flags: 0,
            },
            expression_id: CLAP_NOTE_EXPRESSION_TUNING,
            note_id,
            port_index: 0,
            channel: 0,
            key: key as i16,
            value: semitones,
        }));
    }

    fn push_midi(&mut self, time: u32, data: [u8; 3]) {
        self.push(EventItem::Midi(clap_event_midi {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_midi>() as u32,
                time,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_MIDI,
                flags: 0,
            },
            port_index: 0,
            data,
        }));
    }

    fn sort_by_time(&mut self) {
        // In-place stable insertion sort: zero heap allocations on the audio thread
        // and O(n) when events arrive nearly sorted.
        let len = self.items.len();
        for i in 1..len {
            let mut j = i;
            while j > 0 && self.items[j - 1].time() > self.items[j].time() {
                self.items.swap(j - 1, j);
                j -= 1;
            }
        }
    }

    fn as_clap_input_events(&self) -> clap_input_events {
        clap_input_events { ctx: (self as *const InEventQueue).cast_mut().cast(), size: Some(in_events_size), get: Some(in_events_get) }
    }
}

unsafe extern "C" fn in_events_size(list: *const clap_input_events) -> u32 {
    let q = unsafe { &*(*list).ctx.cast::<InEventQueue>() };
    q.items.len() as u32
}

unsafe extern "C" fn in_events_get(list: *const clap_input_events, index: u32) -> *const clap_event_header {
    let q = unsafe { &*(*list).ctx.cast::<InEventQueue>() };
    q.items.get(index as usize).map_or(std::ptr::null(), EventItem::header_ptr)
}

#[derive(Default)]
struct OutSink {
    dirty: bool,
}

impl OutSink {
    fn as_clap_output_events(&mut self) -> clap_output_events {
        clap_output_events { ctx: (self as *mut OutSink).cast(), try_push: Some(out_events_push) }
    }
}

unsafe extern "C" fn out_events_push(list: *const clap_output_events, event: *const clap_event_header) -> bool {
    if list.is_null() || event.is_null() {
        return false;
    }
    let sink = unsafe { &mut *(*list).ctx.cast::<OutSink>() };
    if unsafe { (*event).type_ } == CLAP_EVENT_PARAM_VALUE {
        sink.dirty = true;
    }
    true
}

// --- Pre-allocated multi-port audio buffer bank ---

struct PortBuffers {
    channels: Vec<Vec<f32>>,
    ptrs: Vec<*mut f32>,
}

impl PortBuffers {
    fn new(channel_count: usize, max_block: usize) -> Self {
        let mut channels = Vec::with_capacity(channel_count);
        for _ in 0..channel_count {
            channels.push(vec![0.0; max_block.max(1)]);
        }
        let ptrs = channels.iter_mut().map(|c| c.as_mut_ptr()).collect();
        Self { channels, ptrs }
    }

    fn resize(&mut self, max_block: usize) {
        let n = max_block.max(1);
        for c in &mut self.channels {
            if c.len() < n {
                c.resize(n, 0.0);
            }
        }
        self.ptrs.clear();
        for c in &mut self.channels {
            self.ptrs.push(c.as_mut_ptr());
        }
    }

    fn zero(&mut self, frames: usize) {
        for c in &mut self.channels {
            c[..frames].fill(0.0);
        }
    }

    fn as_clap_buffer(&mut self) -> clap_audio_buffer {
        clap_audio_buffer {
            data32: self.ptrs.as_mut_ptr(),
            data64: std::ptr::null_mut(),
            channel_count: self.channels.len() as u32,
            latency: 0,
            constant_mask: 0,
        }
    }
}

// --- Shared RT runner for both Effect and Instrument ---

struct RtRunner {
    core: Arc<PluginCore>,
    shared: Arc<Shared>,
    param_rx: rtrb::Consumer<ParamMsg>,
    rt_table_rx: rtrb::Consumer<(u32, Vec<RtParamEntry>)>,
    rt_table_garbage_tx: rtrb::Producer<Vec<RtParamEntry>>,
    rt_param_gen: u32,
    rt_params: Vec<RtParamEntry>,
    in_ports: Vec<PortBuffers>,
    out_ports: Vec<PortBuffers>,
    clap_in: Vec<clap_audio_buffer>,
    clap_out: Vec<clap_audio_buffer>,
    events: InEventQueue,
    note_mode: NoteMode,
    steady_time: i64,
    max_block: usize,
}

// SAFETY: `RtRunner` is exclusively owned by the engine's audio processor/instrument
// slot (never shared across threads concurrently).
unsafe impl Send for RtRunner {}

impl RtRunner {
    #[allow(clippy::too_many_arguments)]
    fn new(
        core: Arc<PluginCore>,
        shared: Arc<Shared>,
        param_rx: rtrb::Consumer<ParamMsg>,
        rt_table_rx: rtrb::Consumer<(u32, Vec<RtParamEntry>)>,
        rt_table_garbage_tx: rtrb::Producer<Vec<RtParamEntry>>,
        in_port_channels: &[usize],
        out_port_channels: &[usize],
        note_mode: NoteMode,
        max_block: usize,
    ) -> Self {
        let mut rt_params: Vec<RtParamEntry> =
            shared.specs.lock().iter().map(|s| RtParamEntry { id: s.id, min: s.min, max: s.max, cookie: s.cookie }).collect();
        rt_params.sort_by_key(|p| p.id);

        let in_ports: Vec<PortBuffers> = in_port_channels.iter().map(|&ch| PortBuffers::new(ch, max_block)).collect();
        let out_ports: Vec<PortBuffers> = out_port_channels.iter().map(|&ch| PortBuffers::new(ch, max_block)).collect();
        let clap_in = Vec::with_capacity(in_ports.len());
        let clap_out = Vec::with_capacity(out_ports.len());
        Self {
            core,
            shared,
            param_rx,
            rt_table_rx,
            rt_table_garbage_tx,
            rt_param_gen: 0,
            rt_params,
            in_ports,
            out_ports,
            clap_in,
            clap_out,
            events: InEventQueue::with_capacity(EVENT_CAPACITY),
            note_mode,
            steady_time: 0,
            max_block: max_block.max(1),
        }
    }

    fn prepare(&mut self, sample_rate: f32, max_block: usize) {
        let target_sr = f64::from(sample_rate);
        let target_block = max_block.max(1);
        for p in &mut self.in_ports {
            p.resize(target_block);
        }
        for p in &mut self.out_ports {
            p.resize(target_block);
        }
        self.max_block = target_block;

        let cur_sr = *self.core.sample_rate.lock();
        let cur_block = *self.core.max_block.lock() as usize;
        let restart = unsafe { (*self.core.host_state).restart_state.swap(RESTART_IDLE, Ordering::AcqRel) } != RESTART_IDLE;
        if !restart && (cur_sr - target_sr).abs() < 0.5 && target_block <= cur_block && self.core.activated.load(Ordering::Acquire) {
            return;
        }
        let core = Arc::clone(&self.core);
        let new_block = target_block.max(cur_block) as u32;
        on_main_thread(move || {
            let p = unsafe { &*core.plugin };
            if core.processing.swap(false, Ordering::AcqRel) {
                if let Some(stop) = p.stop_processing {
                    in_audio_thread(|| unsafe { stop(core.plugin) });
                }
            }
            if core.activated.swap(false, Ordering::AcqRel) {
                if let Some(deact) = p.deactivate {
                    unsafe { deact(core.plugin) };
                }
            }
            if let Some(act) = p.activate {
                if unsafe { act(core.plugin, target_sr, 1, new_block) } {
                    core.activated.store(true, Ordering::Release);
                    *core.sample_rate.lock() = target_sr;
                    *core.max_block.lock() = new_block;
                }
            }
        });
        let lat = on_main_thread({
            let core = Arc::clone(&self.core);
            move || read_latency(&core)
        });
        self.shared.latency.store(lat, Ordering::Release);
    }

    fn push_param_normalized(&mut self, param_id: u32, normalized: f64) {
        if let Ok(idx) = self.rt_params.binary_search_by_key(&param_id, |p| p.id) {
            let entry = self.rt_params[idx];
            let plain = entry.denormalize(normalized);
            self.events.push_param(0, param_id, entry.cookie as *mut c_void, plain);
        }
    }

    fn drain_param_ring(&mut self) {
        // Adopt any full replacement RT parameter table published after a rescan, returning
        // the old table to the main thread so the audio thread never deallocates.
        let table_budget = self.rt_table_rx.slots().min(4);
        for _ in 0..table_budget {
            let Ok((next_gen, next_table)) = self.rt_table_rx.pop() else {
                break;
            };
            let old = std::mem::replace(&mut self.rt_params, next_table);
            self.rt_param_gen = next_gen;
            if let Err(rtrb::PushError::Full(v)) = self.rt_table_garbage_tx.push(old) {
                std::mem::forget(v);
            }
        }
        let budget = self.param_rx.slots().min(PARAM_RING_CAPACITY);
        for _ in 0..budget {
            let Ok(msg) = self.param_rx.pop() else {
                break;
            };
            match msg {
                ParamMsg::Set { generation, id, plain, cookie } => {
                    if generation == self.rt_param_gen {
                        self.events.push_param(0, id, cookie as *mut c_void, plain);
                    }
                }
            }
        }
    }

    fn run_block(&mut self, frames: usize, ctx: &ProcessCtx) -> bool {
        let state = unsafe { &*self.core.host_state };
        let rs = state.restart_state.load(Ordering::Acquire);
        if rs != RESTART_IDLE {
            if rs == RESTART_REQUESTED {
                if self.core.processing.swap(false, Ordering::AcqRel) {
                    let p = unsafe { &*self.core.plugin };
                    if let Some(stop) = p.stop_processing {
                        in_audio_thread(|| unsafe { stop(self.core.plugin) });
                    }
                }
                let _ = state.restart_state.compare_exchange(RESTART_REQUESTED, RESTART_STOPPED, Ordering::AcqRel, Ordering::Acquire);
            }
            self.events.clear();
            return false;
        }
        if frames == 0 || !self.core.activated.load(Ordering::Acquire) {
            self.events.clear();
            return false;
        }
        let plugin = self.core.plugin;
        let p = unsafe { &*plugin };
        if !self.core.processing.load(Ordering::Acquire) {
            if let Some(start) = p.start_processing {
                let ok = in_audio_thread(|| unsafe { start(plugin) });
                if !ok {
                    self.events.clear();
                    return false;
                }
            }
            self.core.processing.store(true, Ordering::Release);
        }
        let Some(process_fn) = p.process else {
            self.events.clear();
            return false;
        };

        self.clap_in.clear();
        for port in &mut self.in_ports {
            self.clap_in.push(port.as_clap_buffer());
        }
        self.clap_out.clear();
        for port in &mut self.out_ports {
            port.zero(frames);
            self.clap_out.push(port.as_clap_buffer());
        }

        let bpm = ctx.bpm.max(1.0);
        let seconds = ctx.beat * (60.0 / bpm);
        let mut flags = CLAP_TRANSPORT_HAS_TEMPO
            | CLAP_TRANSPORT_HAS_BEATS_TIMELINE
            | CLAP_TRANSPORT_HAS_SECONDS_TIMELINE
            | CLAP_TRANSPORT_HAS_TIME_SIGNATURE;
        if ctx.playing {
            flags |= CLAP_TRANSPORT_IS_PLAYING;
        }
        let transport = clap_event_transport {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_transport>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_TRANSPORT,
                flags: 0,
            },
            flags,
            song_pos_beats: (ctx.beat * CLAP_BEATTIME_FACTOR) as i64,
            song_pos_seconds: (seconds * CLAP_SECTIME_FACTOR) as i64,
            tempo: bpm,
            tempo_inc: 0.0,
            loop_start_beats: 0,
            loop_end_beats: 0,
            loop_start_seconds: 0,
            loop_end_seconds: 0,
            bar_start: ((ctx.beat / 4.0).floor() * 4.0 * CLAP_BEATTIME_FACTOR) as i64,
            bar_number: (ctx.beat / 4.0).floor() as i32,
            tsig_num: 4,
            tsig_denom: 4,
        };

        let in_events = self.events.as_clap_input_events();
        let mut sink = OutSink::default();
        let out_events = sink.as_clap_output_events();

        let proc_data = clap_process {
            steady_time: self.steady_time,
            frames_count: frames as u32,
            transport: &transport,
            audio_inputs: if self.clap_in.is_empty() { std::ptr::null() } else { self.clap_in.as_ptr() },
            audio_outputs: if self.clap_out.is_empty() { std::ptr::null_mut() } else { self.clap_out.as_mut_ptr() },
            audio_inputs_count: self.clap_in.len() as u32,
            audio_outputs_count: self.clap_out.len() as u32,
            in_events: &in_events,
            out_events: &out_events,
        };

        let status = in_audio_thread(|| unsafe { process_fn(plugin, &proc_data) });
        if status == CLAP_PROCESS_ERROR {
            for port in &mut self.out_ports {
                port.zero(frames);
            }
        }
        if sink.dirty {
            unsafe { (*self.core.host_state).dirty.store(true, Ordering::Release) };
        }
        self.steady_time = self.steady_time.saturating_add(frames as i64);
        self.events.clear();
        true
    }
}

/// Real-time stereo insert effect backed by a CLAP plugin.
pub struct ClapEffect {
    runner: RtRunner,
}

impl Processor for ClapEffect {
    fn prepare(&mut self, sample_rate: f32, max_block: usize) {
        self.runner.prepare(sample_rate, max_block);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &ProcessCtx) {
        let frames = l.len().min(r.len()).min(self.runner.max_block);
        if frames == 0 {
            return;
        }
        self.runner.drain_param_ring();
        if let Some(in0) = self.runner.in_ports.first_mut() {
            match in0.channels.len() {
                0 => {}
                1 => {
                    for i in 0..frames {
                        in0.channels[0][i] = 0.5 * (l[i] + r[i]);
                    }
                }
                _ => {
                    in0.channels[0][..frames].copy_from_slice(&l[..frames]);
                    in0.channels[1][..frames].copy_from_slice(&r[..frames]);
                }
            }
        }
        for aux in self.runner.in_ports.iter_mut().skip(1) {
            aux.zero(frames);
        }
        if !self.runner.run_block(frames, ctx) {
            return;
        }
        if let Some(out0) = self.runner.out_ports.first() {
            match out0.channels.len() {
                0 => {
                    l[..frames].fill(0.0);
                    r[..frames].fill(0.0);
                }
                1 => {
                    l[..frames].copy_from_slice(&out0.channels[0][..frames]);
                    r[..frames].copy_from_slice(&out0.channels[0][..frames]);
                }
                _ => {
                    l[..frames].copy_from_slice(&out0.channels[0][..frames]);
                    r[..frames].copy_from_slice(&out0.channels[1][..frames]);
                }
            }
        }
    }

    fn set_plugin_param(&mut self, param_id: u32, normalized: f32) {
        self.runner.push_param_normalized(param_id, f64::from(normalized));
    }

    fn latency_samples(&self) -> usize {
        self.runner.shared.latency.load(Ordering::Acquire) as usize
    }
}

/// Real-time note-driven instrument backed by a CLAP plugin.
pub struct ClapInstrument {
    runner: RtRunner,
}

impl Instrument for ClapInstrument {
    fn prepare(&mut self, sample_rate: f32, max_block: usize) {
        self.runner.prepare(sample_rate, max_block);
    }

    fn process(&mut self, events: &[InstEvent], l: &mut [f32], r: &mut [f32], ctx: &ProcessCtx) {
        let frames = l.len().min(r.len()).min(self.runner.max_block);
        if frames == 0 {
            return;
        }
        for port in &mut self.runner.in_ports {
            port.zero(frames);
        }
        self.runner.drain_param_ring();
        let midi_notes = self.runner.note_mode == NoteMode::Midi;
        for ev in events {
            let t = ev.offset.min(frames.saturating_sub(1) as u32);
            match ev.msg {
                InstMsg::NoteOn { key, vel, id, tuning } => {
                    if midi_notes {
                        let v = (vel.clamp(0.0, 1.0) * 127.0).round().clamp(1.0, 127.0) as u8;
                        self.runner.events.push_midi(t, [0x90, key & 0x7f, v]);
                    } else {
                        self.runner.events.push_note(t, CLAP_EVENT_NOTE_ON, key, id, f64::from(vel.clamp(0.0, 1.0)));
                        if tuning.abs() > 1e-4 {
                            self.runner.events.push_tuning(t, key, id, f64::from(tuning) / 100.0);
                        }
                    }
                }
                InstMsg::NoteOff { key, id } => {
                    if midi_notes {
                        self.runner.events.push_midi(t, [0x80, key & 0x7f, 0]);
                    } else {
                        self.runner.events.push_note(t, CLAP_EVENT_NOTE_OFF, key, id, 0.0);
                    }
                }
                InstMsg::Bend(value) => {
                    let raw = (value.clamp(0.0, 1.0) * 16383.0).round() as u16;
                    let lsb = (raw & 0x7f) as u8;
                    let msb = ((raw >> 7) & 0x7f) as u8;
                    self.runner.events.push_midi(t, [0xE0, lsb, msb]);
                }
                InstMsg::Control { cc, value } => {
                    let v = (value.clamp(0.0, 1.0) * 127.0).round() as u8;
                    self.runner.events.push_midi(t, [0xB0, cc & 0x7f, v]);
                }
            }
        }
        self.runner.events.sort_by_time();
        if !self.runner.run_block(frames, ctx) {
            l[..frames].fill(0.0);
            r[..frames].fill(0.0);
            return;
        }
        if let Some(out0) = self.runner.out_ports.first() {
            match out0.channels.len() {
                0 => {
                    l[..frames].fill(0.0);
                    r[..frames].fill(0.0);
                }
                1 => {
                    l[..frames].copy_from_slice(&out0.channels[0][..frames]);
                    r[..frames].copy_from_slice(&out0.channels[0][..frames]);
                }
                _ => {
                    l[..frames].copy_from_slice(&out0.channels[0][..frames]);
                    r[..frames].copy_from_slice(&out0.channels[1][..frames]);
                }
            }
        } else {
            l[..frames].fill(0.0);
            r[..frames].fill(0.0);
        }
    }

    fn set_plugin_param(&mut self, param_id: u32, normalized: f32) {
        self.runner.push_param_normalized(param_id, f64::from(normalized));
    }
}

// --- Instantiation ---

fn create_core(
    path: &str,
    cid: &str,
    state: Option<&[u8]>,
    sample_rate: f32,
    max_block: usize,
    instrument: bool,
) -> Result<(RtRunner, ClapHandle), ClapError> {
    let path_owned = path.to_owned();
    let cid_owned = cid.to_owned();
    let state_owned = state.map(|s| s.to_vec());
    let sr = f64::from(sample_rate);
    let block = max_block.max(1) as u32;

    on_main_thread(move || {
        let module = Module::load(Path::new(&path_owned))?;
        let descs = module.descriptors()?;
        let desc = descs
            .into_iter()
            .find(|d| d.id == cid_owned)
            .ok_or_else(|| ClapError::PluginNotFound { path: module.path().to_path_buf(), id: cid_owned.clone() })?;
        let info = PluginInfo {
            path: path_owned.clone(),
            cid: desc.id.clone(),
            name: desc.name.clone(),
            vendor: desc.vendor.clone(),
            category: desc.features.join(" | "),
        };

        let alive = Arc::new(AtomicBool::new(true));
        let activated = Arc::new(AtomicBool::new(false));
        let processing = Arc::new(AtomicBool::new(false));
        let restart_state = Arc::new(AtomicU8::new(RESTART_IDLE));
        let callback_requested = Arc::new(AtomicBool::new(false));
        let gui_requests = Arc::new(GuiRequests::default());
        let host_state = Box::into_raw(Box::new(HostState {
            plugin_ptr: AtomicUsize::new(0),
            params_ext_ptr: AtomicUsize::new(0),
            alive: Arc::clone(&alive),
            activated: Arc::clone(&activated),
            processing: Arc::clone(&processing),
            dirty: AtomicBool::new(false),
            latency_changed: AtomicBool::new(false),
            restart_state: Arc::clone(&restart_state),
            callback_requested: Arc::clone(&callback_requested),
            params_rescan_flags: AtomicU32::new(0),
            gui_requests: Arc::clone(&gui_requests),
            next_timer_id: AtomicU32::new(1),
            timers: Mutex::new(HashMap::new()),
            fds: Mutex::new(HashMap::new()),
        }));
        let host = Box::into_raw(Box::new(clap_host {
            clap_version: CLAP_VERSION,
            host_data: host_state.cast(),
            name: c"Synkopa".as_ptr(),
            vendor: c"Synkopa".as_ptr(),
            url: c"https://synkopa.org".as_ptr(),
            version: c"0.4.0".as_ptr(),
            get_extension: Some(host_get_extension),
            request_restart: Some(host_request_restart),
            request_process: Some(host_request_process),
            request_callback: Some(host_request_callback),
        }));

        let cleanup_failed = |plugin: Option<*const clap_plugin>, host: *mut clap_host, host_state: *mut HostState| unsafe {
            (*host_state).alive.store(false, Ordering::Release);
            (*host_state).activated.store(false, Ordering::Release);
            (*host_state).plugin_ptr.store(0, Ordering::Release);
            (*host_state).params_ext_ptr.store(0, Ordering::Release);
            if let Some(ev_loop) = event_loop::current() {
                for (_, key) in (*host_state).timers.lock().drain() {
                    ev_loop.remove(key);
                }
                for (_, key) in (*host_state).fds.lock().drain() {
                    ev_loop.remove(key);
                }
            }
            if let Some(p) = plugin {
                if let Some(destroy) = (*p).destroy {
                    destroy(p);
                }
            }
            drop(Box::from_raw(host));
            drop(Box::from_raw(host_state));
        };

        let plugin = match unsafe { module.create_plugin(host, &cid_owned) } {
            Ok(p) => p,
            Err(e) => {
                cleanup_failed(None, host, host_state);
                return Err(e);
            }
        };
        unsafe { (*host_state).plugin_ptr.store(plugin as usize, Ordering::Release) };

        let init_ok = unsafe { (*plugin).init.is_some_and(|f| f(plugin)) };
        if !init_ok {
            cleanup_failed(Some(plugin), host, host_state);
            return Err(ClapError::PluginCall { id: cid_owned, step: "init" });
        }

        let get_ext = |ext_id: &[u8]| -> *const c_void {
            unsafe { (*plugin).get_extension.map_or(std::ptr::null(), |f| f(plugin, ext_id.as_ptr().cast())) }
        };
        let params_ext = get_ext(CLAP_EXT_PARAMS).cast::<clap_plugin_params>();
        unsafe { (*host_state).params_ext_ptr.store(params_ext as usize, Ordering::Release) };
        let state_ext = get_ext(CLAP_EXT_STATE).cast::<clap_plugin_state>();
        let latency_ext = get_ext(CLAP_EXT_LATENCY).cast::<clap_plugin_latency>();
        let audio_ports_ext = get_ext(CLAP_EXT_AUDIO_PORTS).cast::<clap_plugin_audio_ports>();
        let note_ports_ext = get_ext(CLAP_EXT_NOTE_PORTS).cast::<clap_plugin_note_ports>();
        let gui_ext = get_ext(CLAP_EXT_GUI).cast::<clap_plugin_gui>();

        // Load saved state BEFORE querying audio/note ports and params so any layout
        // or parameter changes carried by the preset are reflected in `RtRunner`.
        if let Some(bytes) = state_owned.as_deref() {
            if !bytes.is_empty() && !state_ext.is_null() {
                if let Some(load) = unsafe { (*state_ext).load } {
                    let mut ctx = IStreamCtx { data: bytes, pos: 0 };
                    let stream = clap_istream { ctx: (&mut ctx as *mut IStreamCtx).cast(), read: Some(istream_read) };
                    let ok = unsafe { load(plugin, &stream) };
                    if !ok {
                        cleanup_failed(Some(plugin), host, host_state);
                        return Err(ClapError::State { id: cid_owned, message: "clap.state.load returned false".into() });
                    }
                }
            }
        }

        // Query audio ports (preserving declared inputs even on instruments).
        let (in_channels, out_channels) = query_audio_ports(plugin, audio_ports_ext, instrument);
        if out_channels.is_empty() {
            cleanup_failed(Some(plugin), host, host_state);
            return Err(ClapError::NoAudioOutput);
        }

        let note_mode = if instrument { query_note_mode(plugin, note_ports_ext) } else { NoteMode::Clap };

        // Query parameter descriptors after state load.
        let specs = query_params(plugin, params_ext);

        // Activate plugin.
        let act_ok = unsafe { (*plugin).activate.is_some_and(|f| f(plugin, sr, 1, block)) };
        if !act_ok {
            cleanup_failed(Some(plugin), host, host_state);
            return Err(ClapError::PluginCall { id: cid_owned, step: "activate" });
        }
        activated.store(true, Ordering::Release);

        let core = Arc::new(PluginCore {
            _module: module,
            plugin,
            host,
            host_state,
            alive,
            params_ext,
            state_ext,
            latency_ext,
            gui_ext,
            activated,
            processing,
            sample_rate: Mutex::new(sr),
            max_block: Mutex::new(block),
        });

        let latency = read_latency(&core);
        let (param_tx, param_rx) = rtrb::RingBuffer::new(PARAM_RING_CAPACITY);
        let (rt_table_tx, rt_table_rx) = rtrb::RingBuffer::new(4);
        let (rt_table_garbage_tx, rt_table_garbage_rx) = rtrb::RingBuffer::new(4);
        let shared = Arc::new(Shared {
            info,
            editor: Mutex::new(None),
            core: Arc::clone(&core),
            specs: Mutex::new(specs),
            param_tx: Mutex::new(param_tx),
            param_gen: AtomicU32::new(0),
            rt_table_tx: Mutex::new(rt_table_tx),
            rt_table_garbage_rx: Mutex::new(rt_table_garbage_rx),
            latency: AtomicU32::new(latency),
            gui_requests,
            editor_open: Arc::new(AtomicBool::new(false)),
        });

        // Register with the cross-platform UI-thread relay so audio-thread `request_callback`
        // and running-graph `request_restart` work identically on Windows, macOS, and Linux.
        register_relay(Arc::downgrade(&shared));

        let runner = RtRunner::new(
            core,
            Arc::clone(&shared),
            param_rx,
            rt_table_rx,
            rt_table_garbage_tx,
            &in_channels,
            &out_channels,
            note_mode,
            max_block,
        );
        Ok((runner, ClapHandle { shared }))
    })
}

fn query_audio_ports(plugin: *const clap_plugin, ext: *const clap_plugin_audio_ports, instrument: bool) -> (Vec<usize>, Vec<usize>) {
    if ext.is_null() {
        return (if instrument { Vec::new() } else { vec![2] }, vec![2]);
    }
    let ap = unsafe { &*ext };
    let read_dir = |is_input: bool| -> Vec<usize> {
        let count = ap.count.map_or(0, |f| unsafe { f(plugin, is_input) }).min(MAX_PORTS as u32);
        let mut ports = Vec::with_capacity(count as usize);
        for i in 0..count {
            let mut info: clap_audio_port_info = unsafe { std::mem::zeroed() };
            if ap.get.is_some_and(|f| unsafe { f(plugin, i, is_input, &mut info) }) {
                ports.push((info.channel_count as usize).max(1));
            }
        }
        ports
    };
    let inputs = read_dir(true);
    let outputs = read_dir(false);
    (inputs, outputs)
}

fn query_note_mode(plugin: *const clap_plugin, ext: *const clap_plugin_note_ports) -> NoteMode {
    if ext.is_null() {
        return NoteMode::Clap;
    }
    let np = unsafe { &*ext };
    let count = np.count.map_or(0, |f| unsafe { f(plugin, true) });
    if count == 0 {
        return NoteMode::Clap;
    }
    let mut info: clap_note_port_info = unsafe { std::mem::zeroed() };
    if np.get.is_some_and(|f| unsafe { f(plugin, 0, true, &mut info) }) {
        let supports_clap = (info.supported_dialects & CLAP_NOTE_DIALECT_CLAP) != 0;
        let supports_midi = (info.supported_dialects & CLAP_NOTE_DIALECT_MIDI) != 0;
        if !supports_clap && supports_midi {
            return NoteMode::Midi;
        }
    }
    NoteMode::Clap
}

fn query_params(plugin: *const clap_plugin, ext: *const clap_plugin_params) -> Vec<ParamSpec> {
    if ext.is_null() {
        return Vec::new();
    }
    let p_ext = unsafe { &*ext };
    let count = p_ext.count.map_or(0, |f| unsafe { f(plugin) });
    let mut specs = Vec::with_capacity(count as usize);
    for i in 0..count {
        let mut info: clap_param_info = unsafe { std::mem::zeroed() };
        if p_ext.get_info.is_some_and(|f| unsafe { f(plugin, i, &mut info) }) {
            let name = unsafe { cstr_to_string(info.name.as_ptr()) };
            let visible = (info.flags & (CLAP_PARAM_IS_HIDDEN | CLAP_PARAM_IS_READONLY | CLAP_PARAM_IS_BYPASS)) == 0;
            specs.push(ParamSpec {
                id: info.id,
                name: if name.is_empty() { format!("Param {}", info.id) } else { name },
                min: info.min_value,
                max: info.max_value,
                def: info.default_value,
                cookie: info.cookie as usize,
                visible,
            });
        }
    }
    specs
}

/// Instantiate a CLAP stereo insert effect.
pub fn instantiate(
    path: &str,
    cid: &str,
    state: Option<&[u8]>,
    sample_rate: f32,
    max_block: usize,
) -> Result<(Box<dyn Processor>, ClapHandle), ClapError> {
    let (runner, handle) = create_core(path, cid, state, sample_rate, max_block, false)?;
    Ok((Box::new(ClapEffect { runner }), handle))
}

/// Instantiate a CLAP note-driven instrument.
pub fn instantiate_instrument(
    path: &str,
    cid: &str,
    state: Option<&[u8]>,
    sample_rate: f32,
    max_block: usize,
) -> Result<(Box<dyn Instrument>, ClapHandle), ClapError> {
    let (runner, handle) = create_core(path, cid, state, sample_rate, max_block, true)?;
    Ok((Box::new(ClapInstrument { runner }), handle))
}
