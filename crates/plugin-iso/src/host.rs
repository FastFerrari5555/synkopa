//! The host side: the engine-facing `RemoteProcessor` / `RemoteInstrument` and
//! the UI-facing `RemoteHandle` for a plugin that lives in a child process.
//!
//! Real-time contract: the audio thread only ever *writes a request slot and
//! spin-polls a counter for the rest of the block period* — never a lock it can
//! wait on, never allocation, never I/O. A worker that is late, dead or being
//! respawned gets silence, and a counter on `IsoCounters` says so.
//!
//! Ownership: `RemoteProcessor`/`RemoteInstrument` and `RemoteHandle` share one
//! `RemoteShared`; when the processor drops, the worker is told to shut down
//! and then killed. A supervisor thread (a `Weak` ref, so it keeps nothing
//! alive) watches `try_wait` + the worker heartbeat and respawns the worker —
//! with the last state snapshot it opportunistically took — when it dies.

use std::process::{Child, Command};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use wave_engine::processor::{FxData, InstEvent, METERS};
use wave_engine::{Instrument, ParamBlock, PluginRef, ProcessCtx, Processor};

use crate::proto::*;
use crate::shm::Region;

pub const WORKER_ENV: &str = "WAVE_PLUGIN_WORKER";
pub const SHM_FD_ENV: &str = "WAVE_PLUGIN_SHM_FD";
/// Overrides which executable is spawned as the worker (tests, nonstandard
/// packaging); defaults to this process's own binary.
pub const WORKER_BIN_ENV: &str = "WAVE_PLUGIN_WORKER_BIN";
/// The opt-in: `SYNKOPA_PLUGIN_ISO=1` hosts every live plugin in a child.
pub const TOGGLE_ENV: &str = "SYNKOPA_PLUGIN_ISO";

/// Process isolation is on (Linux only; `SYNKOPA_PLUGIN_ISO=1`).
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| cfg!(target_os = "linux") && std::env::var_os(TOGGLE_ENV).is_some_and(|v| v == "1"))
}

/// Bounded spin on `done_seq`: this fraction of the block's real-time period,
/// clamped — a late worker yields silence, never a stalled audio thread.
const WAIT_SHARE: f64 = 0.8;
const WAIT_MIN: Duration = Duration::from_micros(50);
const WAIT_MAX: Duration = Duration::from_millis(10);
/// A worker whose heartbeat has not moved this long is stuck inside the
/// plugin (or SIGSTOP'd): kill it.
const HEARTBEAT_STALE: Duration = Duration::from_millis(500);
const SUPERVISE_TICK: Duration = Duration::from_millis(5);
/// How long spawn may take (instantiate runs plugin code; a licence check can
/// legitimately be slow) and how long a control round-trip may take.
const SPAWN_TIMEOUT: Duration = Duration::from_secs(60);
const CTRL_TIMEOUT: Duration = Duration::from_secs(30);
/// Auto-checkpoint of the plugin state, for the respawn to restore.
const CHECKPOINT_EVERY: Duration = Duration::from_secs(30);
const RESPAWN_TRIES: u32 = 5;
/// After a full respawn burst failed, wait this long before trying again on
/// its own (a `RemoteHandle::restart` call skips the wait entirely).
const GIVEUP_RETRY: Duration = Duration::from_secs(60);
/// Grace for a `SHUTDOWN` message before `kill`.
const STOP_GRACE: Duration = Duration::from_millis(150);

/// Per-instance numbers, summed by the factory into the telemetry frame.
/// `id` is the engine id (fx or channel) the counters belong to.
#[derive(Debug)]
pub struct IsoCounters {
    pub id: u64,
    /// Blocks answered too late (silence went out instead).
    pub late: AtomicU32,
    /// Realtime messages (notes, CCs) the worker's ring had no room for — the
    /// event is gone: a note lost this way simply never plays.
    pub dropped: AtomicU32,
    /// Worker deaths seen by the supervisor.
    pub died: AtomicU32,
    /// Successful respawns.
    pub restarts: AtomicU32,
    /// Set together with `died` (same value as `id` — it rides a u64 wire).
    pub last_id: AtomicU64,
}

/// The wire-shape counterpart of `PluginFactory::iso_stats` (app aggregates).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IsoStats {
    pub late: u32,
    /// Realtime messages dropped with the worker's ring full.
    pub dropped: u32,
    pub died: u32,
    pub restarts: u32,
    pub last_id: u64,
}

/// What the plugin's diagnosis view shows: whether a worker is answering,
/// the counters, and the last error a spawn produced ("" = none seen).
#[derive(Clone, Debug)]
pub struct IsoStatus {
    pub alive: bool,
    pub late: u32,
    /// Realtime messages (notes, CCs) dropped with the worker's ring full.
    pub dropped: u32,
    pub died: u32,
    pub restarts: u32,
    pub last_error: String,
}

/// Owned spawn parameters, for respawning the worker as it was first spawned.
#[derive(Clone)]
struct Spec {
    format: Format,
    role: Role,
    path: String,
    cid: String,
    name: String,
    sr: f32,
    max_block: usize,
    offline: bool,
}

impl Spec {
    /// The host-side error when a piece does not fit the fixed wire fields.
    fn fits(&self) -> Result<(), String> {
        if self.path.len() > PATH_CAP || self.cid.len() > CID_CAP || self.name.len() > NAME_CAP {
            return Err(format!("{}: its path or id does not fit the isolation handshake", self.name));
        }
        if self.max_block > MAX_BLOCK {
            return Err(format!("{}: block size {} exceeds the isolated limit {MAX_BLOCK}", self.name, self.max_block));
        }
        Ok(())
    }
}

/// One worker process plus its shared region.
struct LinkInner {
    region: Region,
    dead: AtomicBool,
    child: Mutex<Child>,
    /// Serializes `main_ring` round-trips (one outstanding request at a time).
    req_mu: Mutex<()>,
}

impl LinkInner {
    /// # Safety: the region was created with `size_of::<IsoShm>()` bytes.
    fn shm(&self) -> &IsoShm {
        unsafe { self.region.shm() }
    }
    #[allow(clippy::mut_from_ref)] // the shared region is deliberately shared mutable memory
    fn shm_mut(&self) -> &mut IsoShm {
        unsafe { self.region.shm_mut() }
    }
    /// The worker is gone (or going): either latched here or flagged in shm.
    fn is_dead(&self) -> bool {
        self.dead.load(Relaxed) || self.shm().header.dead.load(Acquire) != 0
    }
    fn latch_dead(&self) {
        self.dead.store(true, Relaxed);
        self.shm().header.dead.store(1, Release);
    }
    /// SIGKILL; `latch_dead` first so the audio thread stops knocking.
    fn kill(&self) {
        self.latch_dead();
        let mut c = self.child.lock();
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl Drop for LinkInner {
    fn drop(&mut self) {
        // best effort: the child dying next to its mapping is the design
        let msg = [ctrl_op::SHUTDOWN];
        let _ = self.shm_mut().main_ring.write_msg(&msg);
        let t0 = Instant::now();
        loop {
            if let Ok(Some(_)) = self.child.get_mut().try_wait() {
                return;
            }
            if t0.elapsed() > STOP_GRACE {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let c = self.child.get_mut();
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Everything one plugin instance shares: the live link (swapped on respawn),
/// its counters, the spawn spec and the last known state for the respawn.
pub(crate) struct RemoteShared {
    id: u64,
    spec: Spec,
    link: Mutex<Option<Arc<LinkInner>>>,
    counters: Arc<IsoCounters>,
    /// The state the respawn restores: the spawn-time state, refreshed by
    /// `get_state` calls and the supervisor's checkpoints.
    last_state: Mutex<Vec<u8>>,
    shutdown: AtomicBool,
    /// Bumped by [`RemoteHandle::restart`]: the supervisor treats a change as a
    /// manual respawn — kills the live link and retries even after it gave up.
    restart_gen: AtomicU64,
    /// The last `spawn_link` error (set on every failed attempt, cleared by a
    /// landing worker) — the diagnosis view's evidence.
    last_error: Mutex<String>,
    /// The worker's plugin-window events (`event_ring`), drained by the
    /// supervisor and handed here — the app's `plugin-*` emitters.
    event_handler: Mutex<Option<EventHandler>>,
    next_req: AtomicU64,
}

impl RemoteShared {
    /// A link worth talking to; `None` while dead or mid-respawn.
    fn live_link(&self) -> Option<Arc<LinkInner>> {
        self.link.lock().clone().filter(|l| !l.is_dead())
    }
    /// The audio thread's version: never waits on the lock.
    fn live_link_rt(&self) -> Option<Arc<LinkInner>> {
        self.link.try_lock().and_then(|g| g.clone()).filter(|l| !l.is_dead())
    }

    /// A `main_ring` round-trip: `[op, req_id, payload]` → the response payload.
    /// `state` carries a payload too big for the message itself.
    fn request(&self, link: &Arc<LinkInner>, op: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
        let _one = link.req_mu.lock();
        let req_id = self.next_req.fetch_add(1, Relaxed) as u32;
        let mut msg = Vec::with_capacity(5 + payload.len());
        msg.push(op);
        put_u32(&mut msg, req_id);
        msg.extend_from_slice(payload);
        {
            let shm = link.shm_mut();
            if !shm.main_ring.write_msg(&msg) {
                return Err("the plugin's control queue is full".into());
            }
        }
        let deadline = Instant::now() + CTRL_TIMEOUT;
        let mut buf = Vec::new();
        loop {
            {
                let shm = link.shm_mut();
                while shm.resp_ring.read_msg(&mut buf) {
                    if buf.first() == Some(&RESP_OP) {
                        let mut r = Read::new(&buf[1..]);
                        let (id, status, total) = (r.u32().unwrap_or(0), r.i32().unwrap_or(-1), r.u32().unwrap_or(0));
                        if id != req_id {
                            log::warn!("plugin-iso: a stray response for request {id} (wanted {req_id})");
                            continue;
                        }
                        return if status != 0 {
                            let why = String::from_utf8_lossy(r.rest()).into_owned();
                            Err(if why.is_empty() { format!("worker error {status}") } else { why })
                        } else {
                            let total = total as usize;
                            if total <= INLINE_RESP {
                                Ok(r.rest()[..total.min(r.rest().len())].to_vec())
                            } else {
                                Ok(link.shm().state[..total.min(STATE_BYTES)].to_vec())
                            }
                        };
                    }
                }
            }
            if link.is_dead() || link.shm().header.dead.load(Acquire) != 0 {
                return Err(format!("{}: the plugin process died", self.spec.name));
            }
            if Instant::now() >= deadline {
                return Err(format!("{}: the plugin process did not answer", self.spec.name));
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// `GetState` round-trip; refreshes `last_state` for the respawn.
    fn get_state(&self, link: &Arc<LinkInner>) -> Result<Vec<u8>, String> {
        let blob = self.request(link, ctrl_op::GET_STATE, &[])?;
        *self.last_state.lock() = blob.clone();
        Ok(blob)
    }

    /// Post an audio-side op; drops (and counts) when the ring is full.
    fn post_rt(&self, link: &LinkInner, msg: &[u8]) {
        if !link.shm_mut().rt_ring.write_msg(msg) {
            self.counters.dropped.fetch_add(1, Relaxed);
        }
    }
}

/// Largest `rt_ring` message (`SetParams` carries a `ParamBlock`, `NoteOns` the
/// offsets) — built on the stack: the audio thread does not allocate.
const RT_MSG_CAP: usize = 2048;
const _: () = assert!(std::mem::size_of::<ParamBlock>() < RT_MSG_CAP);

/// A stack serializer for `rt_ring` messages.
struct RtMsg {
    b: [u8; RT_MSG_CAP],
    n: usize,
}
impl RtMsg {
    fn op(op: u8) -> Self {
        let mut m = Self { b: [0; RT_MSG_CAP], n: 0 };
        m.u8(op);
        m
    }
    fn u8(&mut self, v: u8) {
        self.b[self.n] = v;
        self.n += 1;
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn bytes(&mut self, bs: &[u8]) {
        let room = (RT_MSG_CAP - self.n).min(bs.len());
        self.b[self.n..self.n + room].copy_from_slice(&bs[..room]);
        self.n += room;
    }
    fn as_slice(&self) -> &[u8] {
        &self.b[..self.n]
    }
}

/// Spawn the worker for `spec` and wait through the instantiate handshake.
fn spawn_link(spec: &Spec, state: &[u8]) -> Result<Arc<LinkInner>, String> {
    spec.fits()?;
    if state.len() > STATE_BYTES {
        return Err(format!("{}: saved state ({} bytes) does not fit the handshake", spec.name, state.len()));
    }
    let region = Region::create(std::mem::size_of::<IsoShm>()).map_err(|e| format!("shared memory: {e}"))?;
    {
        let shm = unsafe { region.shm_mut() };
        shm.header.magic = MAGIC;
        shm.header.version = VERSION;
        shm.header.spawn = SpawnSpec {
            format: spec.format as u8,
            role: spec.role as u8,
            offline: spec.offline as u8,
            _pad: 0,
            sample_rate: spec.sr,
            max_block: spec.max_block as u32,
            state_len: state.len() as u32,
            path_len: spec.path.len() as u32,
            cid_len: spec.cid.len() as u32,
            name_len: spec.name.len() as u32,
            path: {
                let mut b = [0u8; PATH_CAP];
                b[..spec.path.len()].copy_from_slice(spec.path.as_bytes());
                b
            },
            cid: {
                let mut b = [0u8; CID_CAP];
                b[..spec.cid.len()].copy_from_slice(spec.cid.as_bytes());
                b
            },
            name: {
                let mut b = [0u8; NAME_CAP];
                b[..spec.name.len()].copy_from_slice(spec.name.as_bytes());
                b
            },
        };
        shm.state[..state.len()].copy_from_slice(state);
    }
    let exe = match std::env::var_os(WORKER_BIN_ENV) {
        Some(p) => std::path::PathBuf::from(p),
        None => std::env::current_exe().map_err(|e| e.to_string())?,
    };
    let child = Command::new(exe)
        .env(WORKER_ENV, "1")
        .env(SHM_FD_ENV, region.fd().to_string())
        // The worker's plugin windows are X11 — if the session exported
        // EGL_PLATFORM=wayland, a plugin initialising GL for its editor (e.g.
        // Open Pad Sampler's render thread) crashes in libwayland with a null
        // wl_display. Pin Mesa to the X11 path in workers.
        .env("EGL_PLATFORM", "x11")
        .spawn()
        .map_err(|e| format!("spawning the plugin worker: {e}"))?;
    let link = Arc::new(LinkInner { region, dead: AtomicBool::new(false), child: Mutex::new(child), req_mu: Mutex::new(()) });
    if let Err(e) = wait_ready(&link) {
        link.kill();
        return Err(e);
    }
    Ok(link)
}

/// Wait for `FLAG_READY` / `FLAG_FAILED` / a dead child, up to `SPAWN_TIMEOUT`.
fn wait_ready(link: &Arc<LinkInner>) -> Result<(), String> {
    let deadline = Instant::now() + SPAWN_TIMEOUT;
    loop {
        let flags = link.shm().header.flags.load(Acquire);
        if flags & FLAG_READY != 0 {
            return Ok(());
        }
        if flags & FLAG_FAILED != 0 {
            let n = link.shm().state.iter().position(|&b| b == 0).unwrap_or(256).min(256);
            let why = String::from_utf8_lossy(&link.shm().state[..n]).into_owned();
            return Err(if why.is_empty() { "the worker refused the plugin".into() } else { why });
        }
        if let Ok(Some(status)) = link.child.lock().try_wait() {
            return Err(format!("the plugin worker exited during startup ({status})"));
        }
        if Instant::now() >= deadline {
            return Err("the plugin worker did not answer".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The supervisor: watches `try_wait` and the heartbeat, respawns a dead worker
/// with `last_state`, checkpoints the state periodically for that respawn.
fn supervise(weak: Weak<RemoteShared>) {
    let mut last_hb = 0u64;
    let mut moved_at = Instant::now();
    let mut checkpoint_at = Instant::now() + CHECKPOINT_EVERY;
    let mut tries = 0u32;
    let mut last_gen = 0u64;
    let mut retry_at = Instant::now();
    loop {
        std::thread::sleep(SUPERVISE_TICK);
        let Some(shared) = weak.upgrade() else { return };
        if shared.shutdown.load(Relaxed) {
            return;
        }
        // A manual restart pokes the loop past any give-up wait.
        let gen = shared.restart_gen.load(Relaxed);
        let manual = gen != last_gen;
        if manual {
            last_gen = gen;
            tries = 0;
            retry_at = Instant::now();
        }
        let link = shared.link.lock().clone();
        let (exited, hb) = match &link {
            Some(l) => (matches!(l.child.lock().try_wait(), Ok(Some(_)) | Err(_)), l.shm().header.heartbeat.load(Acquire)),
            None => (false, 0),
        };
        if hb != last_hb {
            last_hb = hb;
            moved_at = Instant::now();
        }
        // `is_dead` catches a latch that did not come from this loop (a test
        // kill, another thread's `kill`): it needs the respawn just the same.
        // A missing link is a first spawn that failed — respawn it the same.
        let dead = manual
            || moved_at.elapsed() > HEARTBEAT_STALE
            || match &link {
                None => true,
                Some(l) => l.is_dead() || exited,
            };
        if !dead {
            if let Some(link) = &link {
                drain_events(link, &shared);
                // checkpoint the state every so often for the respawn
                if Instant::now() >= checkpoint_at
                    && shared.request(link, ctrl_op::GET_STATE, &[]).map(|b| *shared.last_state.lock() = b).is_ok()
                {
                    checkpoint_at = Instant::now() + CHECKPOINT_EVERY;
                }
            }
            continue;
        }
        if Instant::now() < retry_at {
            continue;
        }
        if let Some(link) = &link {
            link.latch_dead();
            link.kill();
        }
        // `died` counts a live worker's death (it also feeds the crash
        // notice): a first spawn that has not landed and a manual restart
        // are not crashes.
        if !manual && link.is_some() {
            shared.counters.died.fetch_add(1, Relaxed);
            shared.counters.last_id.store(shared.id, Relaxed);
        }
        let state = shared.last_state.lock().clone();
        // Spawn WITHOUT holding `link`: `spawn_link` can take the full
        // SPAWN_TIMEOUT per try, and every ctrl op and status call takes the
        // same lock — a slow worker (a Wine host's boot) must not stall them.
        // Meanwhile the dead link filters out of `live_link`, so those calls
        // see "no worker" instead of queueing behind the spawn.
        let mut spawned = None;
        while tries < RESPAWN_TRIES {
            if shared.shutdown.load(Relaxed) {
                return;
            }
            tries += 1;
            match spawn_link(&shared.spec, &state) {
                Ok(new_link) => {
                    spawned = Some(new_link);
                    break;
                }
                Err(e) => {
                    log::error!("plugin-iso: respawning {} failed ({e})", shared.spec.name);
                    *shared.last_error.lock() = e;
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
        let Some(new_link) = spawned else {
            log::error!(
                "plugin-iso: giving up on {} for now — it stays silent; a plugin restart or the next retry revives it",
                shared.spec.name
            );
            tries = 0;
            retry_at = Instant::now() + GIVEUP_RETRY;
            continue;
        };
        {
            // The shutdown check sits inside the lock: `shutdown` sets the flag
            // before taking `link`, so a flag seen here means it is about to
            // take the worker out — kill ours rather than orphan it.
            let mut guard = shared.link.lock();
            if shared.shutdown.load(Relaxed) {
                drop(guard);
                new_link.kill();
                return;
            }
            *guard = Some(new_link);
        }
        // A restart poked while this spawn was in flight is answered by the
        // worker just installed — swallow its generation.
        last_gen = shared.restart_gen.load(Relaxed);
        // `restarts` counts respawns of a worker that had been up — the first
        // spawn is no restart (and the diag view says so).
        if link.is_some() {
            shared.counters.restarts.fetch_add(1, Relaxed);
        }
        shared.last_error.lock().clear();
        tries = 0;
        if link.is_some() {
            log::warn!("plugin-iso: {} was restarted (its process died)", shared.spec.name);
        } else {
            log::warn!("plugin-iso: {}'s worker is up", shared.spec.name);
        }
        (last_hb, moved_at) = (0, Instant::now());
    }
}

/// The app drains plugin window events through a handler of this shape.
type EventHandler = Arc<dyn Fn(&WindowEvent) + Send + Sync>;

/// A plugin-window event carried from the worker (`event_ring`): what the
/// header's gear, pin, keyboard button and strip reported, and the keys the
/// window took for the app. The app re-emits them as the `plugin-*` events the
/// in-process window service raises, so remote and local editors look alike.
#[derive(Debug, Clone)]
/// One event a plugin window raised in the worker.
pub enum WindowEvent {
    /// The gear was clicked: open Synkopa's settings for this plugin.
    Settings(u64),
    /// The pin toggled: `bool` = now pinned on top.
    Pin(u64, bool),
    /// The dock button toggled: `bool` = now inside the app's window.
    Dock(u64, bool),
    /// The keyboard button toggled: `bool` = every key to the plugin.
    KeysToPlugin(u64, bool),
    /// A key the window took for the app (`KeyboardEvent` `code` / `key`).
    Key { tag: u64, code: String, key: String, down: bool, shift: bool, ctrl: bool, alt: bool },
    /// A strip gesture, plus the window's screen rect (device pixels) when
    /// it happened (`None` while the window is closed).
    Chan(u64, wave_plugin_windows::ChanEvent, Option<(i32, i32, i32, i32)>),
    /// The header's plugin-view icon: back to the plugin from the settings view.
    PluginView(u64),
}

/// One `event_ring` message → a `WindowEvent` (`None` on a layout this host
/// does not know — a newer worker).
fn decode_event(m: &[u8]) -> Option<WindowEvent> {
    let (&op, rest) = m.split_first()?;
    let mut r = Read::new(rest);
    match op {
        event_op::SETTINGS => Some(WindowEvent::Settings(r.u64()?)),
        event_op::PIN => Some(WindowEvent::Pin(r.u64()?, r.u8()? != 0)),
        event_op::DOCK => Some(WindowEvent::Dock(r.u64()?, r.u8()? != 0)),
        event_op::KEYS_TO_PLUGIN => Some(WindowEvent::KeysToPlugin(r.u64()?, r.u8()? != 0)),
        event_op::KEY => {
            let (tag, code, key, down, shift, ctrl, alt) = (r.u64()?, r.str()?, r.str()?, r.u8()?, r.u8()?, r.u8()?, r.u8()?);
            Some(WindowEvent::Key {
                tag,
                code: code.into(),
                key: key.into(),
                down: down != 0,
                shift: shift != 0,
                ctrl: ctrl != 0,
                alt: alt != 0,
            })
        }
        event_op::CHAN => {
            let tag = r.u64()?;
            let mut rect = [0; 4];
            for v in &mut rect {
                *v = r.i32()?;
            }
            let e = read_chan(&mut r)?;
            let rect = (rect[0] != i32::MIN).then_some((rect[0], rect[1], rect[2], rect[3]));
            Some(WindowEvent::Chan(tag, e, rect))
        }
        event_op::PLUGIN_VIEW => Some(WindowEvent::PluginView(r.u64()?)),
        _ => None,
    }
}

/// The worker's pending window events → the installed handler (the app emits
/// them). Runs on the supervisor thread — the handler must only hand them on.
fn drain_events(link: &Arc<LinkInner>, shared: &RemoteShared) {
    let mut buf = Vec::new();
    loop {
        let ev = {
            let shm = link.shm_mut();
            if !shm.event_ring.read_msg(&mut buf) {
                return;
            }
            decode_event(&buf)
        };
        if let Some(ev) = ev {
            if let Some(handler) = shared.event_handler.lock().clone() {
                handler(&ev);
            }
        }
    }
}

// ------------------------------------------------------------ engine objects

/// A `Processor` whose plugin runs in a child process; on any failure path it
/// outputs silence (and counts the reason) rather than block or crash.
pub struct RemoteProcessor {
    shared: Arc<RemoteShared>,
    max_block: usize,
    latency: usize,
    tail: Option<usize>,
    gain_red: f32,
    meters: [f32; METERS],
}

/// A plugin instrument in a child process.
pub struct RemoteInstrument {
    shared: Arc<RemoteShared>,
    max_block: usize,
}

/// The UI-side handle; clones are cheap (`Arc`).
#[derive(Clone)]
pub struct RemoteHandle {
    shared: Arc<RemoteShared>,
}

/// How long one `process` may wait on the worker, given the block.
fn block_budget(n: usize, sr: f32) -> Duration {
    let period = if sr > 0.0 { n as f64 / sr as f64 } else { 0.0 };
    Duration::from_secs_f64(period * WAIT_SHARE).clamp(WAIT_MIN, WAIT_MAX)
}

impl RemoteShared {
    /// Fill the request slot, bump `req_seq`, spin for `done_seq` within the
    /// budget. On success `f` consumes the response; on a timeout or a dead
    /// link the caller gets `false` and should emit silence.
    fn round_trip(&self, link: &Arc<LinkInner>, n: usize, ctx: &ProcessCtx, f: impl FnOnce(&mut Response)) -> bool {
        let shm = link.shm_mut();
        shm.req.n = n as u32;
        shm.req.ctx = IsoCtx::from(ctx);
        let seq = shm.header.req_seq.load(Relaxed).wrapping_add(1);
        shm.header.req_seq.store(seq, Release);
        let deadline = Instant::now() + block_budget(n, ctx.sample_rate);
        while shm.header.done_seq.load(Acquire) != seq && Instant::now() < deadline {
            std::hint::spin_loop();
            // The worker's DSP thread runs at this thread's same RT priority: a bare
            // spin starves it whenever both land on one core, so the peer must be
            // offered the CPU.
            std::thread::yield_now();
        }
        if shm.header.done_seq.load(Acquire) != seq {
            self.counters.late.fetch_add(1, Relaxed);
            return false;
        }
        f(&mut shm.resp);
        true
    }
}

impl RemoteProcessor {
    fn silence(&self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
    }
}

impl Processor for RemoteProcessor {
    fn prepare(&mut self, sample_rate: f32, max_block: usize) {
        self.max_block = max_block.min(MAX_BLOCK);
        if let Some(link) = self.shared.live_link_rt() {
            let mut m = RtMsg::op(rt_op::PREPARE);
            m.f32(sample_rate);
            m.u32(self.max_block as u32);
            self.shared.post_rt(&link, m.as_slice());
        }
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &ProcessCtx) {
        self.run(l, r, None, ctx);
    }

    fn process_keyed(&mut self, l: &mut [f32], r: &mut [f32], key: &[f32], ctx: &ProcessCtx) {
        self.run(l, r, Some(key), ctx);
    }

    fn is_remote(&self) -> bool {
        true
    }

    fn set_params(&mut self, params: &ParamBlock) {
        if let Some(link) = self.shared.live_link_rt() {
            // `ParamBlock` is plain POD; both ends are this same binary.
            let bytes = unsafe { std::slice::from_raw_parts(params as *const ParamBlock as *const u8, std::mem::size_of::<ParamBlock>()) };
            let mut m = RtMsg::op(rt_op::SET_PARAMS);
            m.bytes(bytes);
            self.shared.post_rt(&link, m.as_slice());
        }
    }

    fn set_plugin_param(&mut self, param_id: u32, normalized: f32) {
        if let Some(link) = self.shared.live_link_rt() {
            let mut m = RtMsg::op(rt_op::SET_PLUGIN_PARAM);
            m.u32(param_id);
            m.f32(normalized);
            self.shared.post_rt(&link, m.as_slice());
        }
    }

    fn swap_data(&mut self, data: FxData) -> Option<FxData> {
        Some(data) // variable-size user data does not cross processes
    }

    fn note_ons(&mut self, offsets: &[u32]) {
        if let Some(link) = self.shared.live_link_rt() {
            let n = offsets.len().min(MAX_NOTE_ONS);
            let mut m = RtMsg::op(rt_op::NOTE_ONS);
            m.u32(n as u32);
            for &o in &offsets[..n] {
                m.u32(o);
            }
            self.shared.post_rt(&link, m.as_slice());
        }
    }

    fn reset(&mut self) {
        if let Some(link) = self.shared.live_link_rt() {
            self.shared.post_rt(&link, &[rt_op::RESET]);
        }
    }

    fn latency_samples(&self) -> usize {
        self.latency
    }

    fn tail_samples(&self) -> Option<usize> {
        self.tail
    }

    fn park(&mut self) {
        if let Some(link) = self.shared.live_link_rt() {
            self.shared.post_rt(&link, &[rt_op::PARK]);
        }
    }

    fn gain_reduction_db(&self) -> f32 {
        self.gain_red
    }

    fn meters(&self, out: &mut [f32; METERS]) {
        *out = self.meters;
    }
}

impl RemoteProcessor {
    fn run(&mut self, l: &mut [f32], r: &mut [f32], key: Option<&[f32]>, ctx: &ProcessCtx) {
        let n = l.len().min(r.len());
        let (Some(link), true) = (self.shared.live_link_rt(), n <= MAX_BLOCK) else {
            self.silence(l, r);
            return;
        };
        {
            let shm = link.shm_mut();
            shm.req.flags = key.map_or(0, |_| REQ_HAS_KEY);
            shm.req.in_l[..n].copy_from_slice(&l[..n]);
            shm.req.in_r[..n].copy_from_slice(&r[..n]);
            if let Some(k) = key {
                shm.req.key[..k.len().min(n)].copy_from_slice(&k[..k.len().min(n)]);
            }
        }
        let ok = self.shared.round_trip(&link, n, ctx, |resp| {
            self.latency = resp.latency as usize;
            self.tail = if resp.tail == u64::MAX { None } else { Some(resp.tail as usize) };
            self.gain_red = resp.gain_red;
            self.meters = resp.meters;
            l[..n].copy_from_slice(&resp.out_l[..n]);
            r[..n].copy_from_slice(&resp.out_r[..n]);
        });
        if !ok {
            self.silence(l, r);
        }
    }
}

impl Instrument for RemoteInstrument {
    fn prepare(&mut self, sample_rate: f32, max_block: usize) {
        self.max_block = max_block.min(MAX_BLOCK);
        if let Some(link) = self.shared.live_link_rt() {
            let mut m = RtMsg::op(rt_op::PREPARE);
            m.f32(sample_rate);
            m.u32(self.max_block as u32);
            self.shared.post_rt(&link, m.as_slice());
        }
    }

    fn process(&mut self, events: &[InstEvent], l: &mut [f32], r: &mut [f32], ctx: &ProcessCtx) {
        let n = l.len().min(r.len());
        let (Some(link), true) = (self.shared.live_link_rt(), n <= MAX_BLOCK) else {
            l.fill(0.0);
            r.fill(0.0);
            return;
        };
        {
            let shm = link.shm_mut();
            shm.req.flags = REQ_INSTRUMENT;
            shm.req.ev_count = events.len().min(MAX_EVENTS) as u32;
            for (i, e) in events.iter().take(MAX_EVENTS).enumerate() {
                shm.req.events[i] = IsoEvent::from(e);
            }
        }
        let ok = self.shared.round_trip(&link, n, ctx, |resp| {
            l[..n].copy_from_slice(&resp.out_l[..n]);
            r[..n].copy_from_slice(&resp.out_r[..n]);
        });
        if !ok {
            l.fill(0.0);
            r.fill(0.0);
        }
    }

    fn set_plugin_param(&mut self, param_id: u32, normalized: f32) {
        if let Some(link) = self.shared.live_link_rt() {
            let mut m = RtMsg::op(rt_op::SET_PLUGIN_PARAM);
            m.u32(param_id);
            m.f32(normalized);
            self.shared.post_rt(&link, m.as_slice());
        }
    }
}

impl Drop for RemoteProcessor {
    fn drop(&mut self) {
        self.shared.shutdown();
    }
}
impl Drop for RemoteInstrument {
    fn drop(&mut self) {
        self.shared.shutdown();
    }
}

impl RemoteShared {
    /// The instance goes away: flag it (the supervisor stops), tell the worker
    /// to exit and give it a beat before the link drop kills it.
    fn shutdown(&self) {
        if self.shutdown.swap(true, Relaxed) {
            return;
        }
        if let Some(link) = self.link.lock().take() {
            let msg = [ctrl_op::SHUTDOWN];
            let _ = link.shm_mut().main_ring.write_msg(&msg);
            // `link` drops here → LinkInner::drop waits STOP_GRACE then kills
        }
    }
}

// ------------------------------------------------------------ handle (UI side)

impl RemoteHandle {
    pub fn counters(&self) -> Arc<IsoCounters> {
        self.shared.counters.clone()
    }
    /// Kill the worker so the supervisor respawns it with the plugin's last
    /// state — also re-arms a supervisor that had given up respawning. The
    /// actual respawn happens on the supervisor's next tick (a few ms).
    pub fn restart(&self) {
        self.shared.restart_gen.fetch_add(1, Relaxed);
    }
    /// Snapshot for the diagnosis view: is a worker answering, the counters,
    /// and the last spawn failure the supervisor saw. `alive` uses the
    /// non-blocking look — a locked `link` means a spawn is in flight, which
    /// is "no worker answering" for this purpose.
    pub fn status(&self) -> IsoStatus {
        IsoStatus {
            alive: self.shared.live_link_rt().is_some(),
            late: self.shared.counters.late.load(Relaxed),
            dropped: self.shared.counters.dropped.load(Relaxed),
            died: self.shared.counters.died.load(Relaxed),
            restarts: self.shared.counters.restarts.load(Relaxed),
            last_error: self.shared.last_error.lock().clone(),
        }
    }
    pub fn format(&self) -> Format {
        self.shared.spec.format
    }
    /// `params()` as the plugin's own JSON array (the caller deserializes into
    /// the format's `ParamInfo` type).
    pub fn params_json(&self) -> Result<Vec<u8>, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        self.shared.request(&link, ctrl_op::PARAMS_LIST, &[])
    }
    pub fn set_param(&self, id: u32, value: f64) -> Result<(), String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(12);
        put_u32(&mut p, id);
        put_f64(&mut p, value);
        self.shared.request(&link, ctrl_op::SET_PARAM, &p).map(|_| ())
    }
    /// `get_state`; also refreshes the snapshot the supervisor respawns with.
    pub fn get_state(&self) -> Result<Vec<u8>, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        self.shared.get_state(&link)
    }
    pub fn has_editor(&self) -> Result<bool, String> {
        self.bool_op(ctrl_op::HAS_EDITOR)
    }
    pub fn is_editor_open(&self) -> Result<bool, String> {
        self.bool_op(ctrl_op::IS_EDITOR_OPEN)
    }
    /// The editor opens in the worker process — as its own floating window, or
    /// embedded into the app's when `embed_xid` is its XID (X11; 0 = floating).
    pub fn open_editor(&self, title: &str, subtitle: &str, tag: u64, embed_xid: u64) -> Result<(), String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(72);
        put_u64(&mut p, tag);
        put_u64(&mut p, embed_xid);
        put_str(&mut p, title);
        put_str(&mut p, subtitle);
        self.shared.request(&link, ctrl_op::OPEN_EDITOR, &p).map(|_| ())
    }
    pub fn close_editor(&self) -> Result<(), String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        self.shared.request(&link, ctrl_op::CLOSE_EDITOR, &[]).map(|_| ())
    }
    pub fn set_editor_pinned(&self, pinned: bool) -> Result<(), String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        self.shared.request(&link, ctrl_op::SET_EDITOR_PINNED, &[pinned as u8]).map(|_| ())
    }
    /// The strip the plugin window's header shows (`None` clears it) — the same
    /// `Service::set_strip` the app pushes for in-process editors.
    pub fn set_strip(&self, tag: u64, strip: Option<&wave_plugin_windows::Strip>) -> Result<(), String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(64);
        put_u64(&mut p, tag);
        match strip {
            Some(s) => put_strip(&mut p, s),
            None => p.push(0),
        }
        self.shared.request(&link, ctrl_op::SET_STRIP, &p).map(|_| ())
    }
    /// The window tagged `tag` on screen (`x, y, w, h`, device pixels);
    /// `Ok(None)` when it is closed — the app converts it to its coordinates.
    pub fn window_rect(&self, tag: u64) -> Result<Option<(i32, i32, i32, i32)>, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(8);
        put_u64(&mut p, tag);
        match self.shared.request(&link, ctrl_op::WINDOW_RECT, &p) {
            Ok(b) => {
                let mut r = Read::new(&b);
                let (x, y, w, h) = (r.i32().unwrap_or(0), r.i32().unwrap_or(0), r.i32().unwrap_or(0), r.i32().unwrap_or(0));
                Ok(Some((x, y, w, h)))
            }
            // "no such window" is the closed answer, not a failure
            Err(_) => Ok(None),
        }
    }
    /// Hide (`false`) or show (`true`) the window tagged `tag`, moved to `at`
    /// first (screen device pixels); answers whether it is open.
    pub fn set_visible(&self, tag: u64, visible: bool, at: Option<(i32, i32)>) -> Result<bool, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let (x, y) = at.unwrap_or((i32::MIN, i32::MIN));
        let mut p = Vec::with_capacity(17);
        put_u64(&mut p, tag);
        p.push(visible as u8);
        put_u32(&mut p, x as u32);
        put_u32(&mut p, y as u32);
        Ok(self.shared.request(&link, ctrl_op::SET_VISIBLE, &p)?.first().copied().unwrap_or(0) != 0)
    }
    /// The header's keyboard button state for the window tagged `tag`.
    pub fn set_keys_to_plugin(&self, tag: u64, on: bool) -> Result<(), String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(9);
        put_u64(&mut p, tag);
        p.push(on as u8);
        self.shared.request(&link, ctrl_op::SET_KEYS_TO_PLUGIN, &p).map(|_| ())
    }
    /// Flip (`true`) or restore (`false`) the window tagged `tag` to its
    /// settings view; answers the settings panel's docking rect (screen device
    /// pixels) and whether the window is docked (a floating one's panel is a
    /// window of its own). `Ok(None)`: the window cannot flip (not embedded or
    /// not open) — the app flips its own window instead.
    pub fn set_flipped(&self, tag: u64, flipped: bool, host: u32) -> Result<Option<wave_plugin_windows::Flip>, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(17);
        put_u64(&mut p, tag);
        p.push(flipped as u8);
        put_u64(&mut p, u64::from(host));
        match self.shared.request(&link, ctrl_op::SET_FLIPPED, &p) {
            Ok(b) => {
                let mut r = Read::new(&b);
                let mut i32s = || [r.i32().unwrap_or(0), r.i32().unwrap_or(0), r.i32().unwrap_or(0), r.i32().unwrap_or(0)];
                let [x, y, w, h] = i32s();
                let [fx, fy, fw, fh] = i32s();
                Ok(Some(wave_plugin_windows::Flip {
                    rect: (x, y, w, h),
                    frame: (fx, fy, fw, fh),
                    docked: r.u8().unwrap_or(1) != 0,
                    hh: r.i32().unwrap_or(0),
                }))
            }
            // "cannot flip" is the fallback answer, not a failure
            Err(_) => Ok(None),
        }
    }
    /// Dock (`true`) or undock (`false`) the window tagged `tag`; answers the
    /// state it is in. `Ok(None)`: the window cannot dock (not embedded or not
    /// open — its header shows no dock button then anyway).
    pub fn set_docked(&self, tag: u64, docked: bool) -> Result<Option<bool>, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(9);
        put_u64(&mut p, tag);
        p.push(docked as u8);
        match self.shared.request(&link, ctrl_op::SET_DOCKED, &p) {
            Ok(b) => Ok(b.first().copied().map(|v| v != 0)),
            Err(_) => Ok(None),
        }
    }

    /// The window tagged `tag`'s top-left corner to (`x`, `y`) on the screen —
    /// a flipped docked window's DOM panel drags the hidden frame, which
    /// reappears there on unflip.
    pub fn move_window(&self, tag: u64, x: i32, y: i32) -> Result<bool, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let mut p = Vec::with_capacity(16);
        put_u64(&mut p, tag);
        put_u32(&mut p, x as u32);
        put_u32(&mut p, y as u32);
        match self.shared.request(&link, ctrl_op::MOVE_WINDOW, &p) {
            Ok(b) => Ok(b.first().copied().map(|v| v != 0).unwrap_or(false)),
            Err(e) => Err(e),
        }
    }
    /// Where the worker's plugin-window events go (`WindowEvent`) — the app
    /// installs an emitter; called on the supervisor thread, keep it a handoff.
    pub fn set_event_handler(&self, f: impl Fn(&WindowEvent) + Send + Sync + 'static) {
        *self.shared.event_handler.lock() = Some(Arc::new(f));
    }
    /// `latency()` — the plugin's own figure, through the worker.
    pub fn latency(&self) -> Result<usize, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let b = self.shared.request(&link, ctrl_op::LATENCY, &[])?;
        let mut r = Read::new(&b);
        Ok(r.u64().unwrap_or(0) as usize)
    }
    fn bool_op(&self, op: u8) -> Result<bool, String> {
        let link = self.shared.live_link().ok_or_else(|| self.gone())?;
        let b = self.shared.request(&link, op, &[])?;
        Ok(b.first().copied().unwrap_or(0) != 0)
    }
    fn gone(&self) -> String {
        format!("{}: the plugin process is not running", self.shared.spec.name)
    }
}

// ------------------------------------------------------------ the spawn entry

fn spawn_shared(id: u64, spec: Spec, state: Option<&[u8]>) -> Result<Arc<RemoteShared>, String> {
    spec.fits()?;
    let state = state.unwrap_or(&[]);
    if state.len() > STATE_BYTES {
        return Err(format!("{}: saved state ({} bytes) does not fit the handshake", spec.name, state.len()));
    }
    // The worker spawns on the supervisor thread — a plugin's slow init (a
    // Wine host's ~30 s boot) must not stall the caller, and a project load
    // spawns many of these at once. The slot is silent until the first
    // worker answers; the checks above stay hard errors: retrying cannot fix them.
    let shared = Arc::new(RemoteShared {
        id,
        spec,
        link: Mutex::new(None),
        counters: Arc::new(IsoCounters {
            id,
            late: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
            died: AtomicU32::new(0),
            restarts: AtomicU32::new(0),
            last_id: AtomicU64::new(0),
        }),
        last_state: Mutex::new(state.to_vec()),
        shutdown: AtomicBool::new(false),
        restart_gen: AtomicU64::new(0),
        last_error: Mutex::new(String::new()),
        event_handler: Mutex::new(None),
        next_req: AtomicU64::new(1),
    });
    let weak = Arc::downgrade(&shared);
    std::thread::Builder::new()
        .name(format!("plugin-iso-{id}"))
        .spawn(move || supervise(weak))
        .map_err(|e| format!("spawning the supervisor: {e}"))?;
    Ok(shared)
}

/// Spawn `p` as an insert effect in a child process. `resolved_path` is the
/// module path the safety check approved (LV2 ignores it — it loads by URI).
pub fn spawn_effect(
    id: u64,
    p: &PluginRef,
    resolved_path: &str,
    state: Option<&[u8]>,
    sr: f32,
    max_block: usize,
) -> Result<(RemoteProcessor, RemoteHandle), String> {
    let format = Format::of(&p.format).ok_or_else(|| format!("{}: Synkopa does not host `{}` plugins", p.name, p.format))?;
    let spec = Spec {
        format,
        role: Role::Effect,
        path: resolved_path.to_owned(),
        cid: p.cid.clone(),
        name: p.name.clone(),
        sr,
        max_block,
        offline: false,
    };
    let shared = spawn_shared(id, spec, state)?;
    let proc = RemoteProcessor {
        shared: shared.clone(),
        max_block: max_block.min(MAX_BLOCK),
        latency: 0,
        tail: None,
        gain_red: 0.0,
        meters: [0.0; METERS],
    };
    Ok((proc, RemoteHandle { shared }))
}

/// Spawn `p` as a Channel Rack instrument in a child process.
pub fn spawn_instrument(
    id: u64,
    p: &PluginRef,
    resolved_path: &str,
    state: Option<&[u8]>,
    sr: f32,
    max_block: usize,
    offline: bool,
) -> Result<(RemoteInstrument, RemoteHandle), String> {
    let format = Format::of(&p.format).ok_or_else(|| format!("{}: {} instruments are not supported", p.name, p.format_label()))?;
    let spec = Spec {
        format,
        role: Role::Instrument,
        path: resolved_path.to_owned(),
        cid: p.cid.clone(),
        name: p.name.clone(),
        sr,
        max_block,
        offline,
    };
    let shared = spawn_shared(id, spec, state)?;
    Ok((RemoteInstrument { shared: shared.clone(), max_block: max_block.min(MAX_BLOCK) }, RemoteHandle { shared }))
}

/// Test seam: spawn the built-in passthrough instead of a real plugin
/// (`Format::Echo`). Integration tests use it to exercise spawn → process →
/// kill → respawn without needing a VST3/CLAP/LV2 on the machine.
#[doc(hidden)]
pub fn spawn_echo_effect(id: u64, sr: f32, max_block: usize) -> Result<(RemoteProcessor, RemoteHandle), String> {
    let spec = Spec {
        format: Format::Echo,
        role: Role::Effect,
        path: String::new(),
        cid: String::new(),
        name: "iso echo".into(),
        sr,
        max_block,
        offline: false,
    };
    let shared = spawn_shared(id, spec, None)?;
    let proc = RemoteProcessor {
        shared: shared.clone(),
        max_block: max_block.min(MAX_BLOCK),
        latency: 0,
        tail: None,
        gain_red: 0.0,
        meters: [0.0; METERS],
    };
    Ok((proc, RemoteHandle { shared }))
}

/// Test seam: SIGKILL the worker directly, as a crashing plugin would.
#[doc(hidden)]
impl RemoteHandle {
    pub fn kill_worker_for_test(&self) {
        if let Some(link) = self.shared.link.lock().clone() {
            link.kill();
        }
    }
    /// The worker's process id, for `ps`-style checks.
    pub fn worker_pid(&self) -> Option<u32> {
        self.shared.link.lock().as_ref().map(|l| l.child.lock().id())
    }
}

/// Sum the live counters for `PluginFactory::iso_stats` — the app keeps a
/// `Vec<Arc<IsoCounters>>` of every remote instance it has made.
pub fn total_stats(list: &[Arc<IsoCounters>]) -> IsoStats {
    let mut s = IsoStats::default();
    for c in list {
        s.late = s.late.saturating_add(c.late.load(Relaxed));
        s.dropped = s.dropped.saturating_add(c.dropped.load(Relaxed));
        s.died = s.died.saturating_add(c.died.load(Relaxed));
        s.restarts = s.restarts.saturating_add(c.restarts.load(Relaxed));
        if c.died.load(Relaxed) > 0 {
            s.last_id = c.last_id.load(Relaxed);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use wave_plugin_windows::{ChanEvent, Ctl, KeyEvent, Mods, Phase};

    #[test]
    fn window_events_round_trip_the_wire() {
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::Settings(42));
        assert!(matches!(decode_event(&m), Some(WindowEvent::Settings(42))));

        m.clear();
        put_event(&mut m, &EventOut::Pin(7, true));
        assert!(matches!(decode_event(&m), Some(WindowEvent::Pin(7, true))));

        m.clear();
        put_event(&mut m, &EventOut::KeysToPlugin(9, false));
        assert!(matches!(decode_event(&m), Some(WindowEvent::KeysToPlugin(9, false))));

        m.clear();
        let k = KeyEvent {
            tag: 3,
            code: "KeyZ".into(),
            key: "z".into(),
            down: true,
            mods: Mods { shift: true, ctrl: false, alt: false, meta: false },
        };
        put_event(&mut m, &EventOut::Key(&k));
        match decode_event(&m) {
            Some(WindowEvent::Key { tag, code, key, down, shift, ctrl, alt }) => {
                assert_eq!((tag, code.as_str(), key.as_str(), down, shift, ctrl, alt), (3, "KeyZ", "z", true, true, false, false));
            }
            e => panic!("{e:?}"),
        }

        m.clear();
        let e = ChanEvent::Knob { ctl: Ctl::Pitch, phase: Phase::Move, value: 0.75 };
        put_event(&mut m, &EventOut::Chan(11, [10, 20, 640, 480], &e));
        match decode_event(&m) {
            Some(WindowEvent::Chan(11, ChanEvent::Knob { ctl: Ctl::Pitch, phase: Phase::Move, value }, Some((10, 20, 640, 480)))) => {
                assert_eq!(value, 0.75);
            }
            e => panic!("{e:?}"),
        }

        m.clear();
        put_event(&mut m, &EventOut::Chan(11, [i32::MIN; 4], &ChanEvent::Mute));
        assert!(matches!(decode_event(&m), Some(WindowEvent::Chan(11, ChanEvent::Mute, None))));

        // a message this host does not know decodes to None, not a panic
        assert!(decode_event(&[0xff, 1, 2, 3]).is_none());
        assert!(decode_event(&[]).is_none());
        assert!(decode_event(&[event_op::SETTINGS, 1]).is_none());
    }
}
