//! The child process: maps the shared region, loads the plugin, serves blocks.
//!
//! Two threads. The main thread is the plugin's "UI thread": the hosts'
//! `main_thread` executor posts onto its queue, `wave_plugin_windows`'s
//! `PollLoop` is its event loop, and it owns the handle (params, state, the
//! editor) — every `main_ring` op. The DSP thread owns the `Processor` /
//! `Instrument`, drains `rt_ring`, spins on `req_seq` and fills `resp`.
//!
//! The DSP thread spins rather than sleeps (no futex/eventfd): it burns a core
//! so that a request never waits on a wakeup — the same trade every out-of-
//! process plugin sandbox makes. `heartbeat` moves constantly; a stall means
//! the plugin is hung inside `process`.

use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::mpsc::{channel, Receiver};

use wave_engine::processor::NoDenormals;
use wave_engine::{InstEvent, Instrument, ParamBlock, ProcessCtx, Processor};

use crate::proto::*;

/// The local "UI thread" job queue the hosts' executors post to.
type Job = Box<dyn FnOnce() + Send + 'static>;

/// The plugin, as the DSP thread sees it.
enum Hosted {
    Fx(Box<dyn Processor>),
    Inst(Box<dyn Instrument>),
}

/// The handle the control thread talks to (format dispatch).
enum HostedHandle {
    Vst3(wave_vst3::Vst3Handle),
    Clap(wave_clap::ClapHandle),
    #[cfg(target_os = "linux")]
    Lv2(wave_lv2::Lv2Handle),
    /// `Format::Echo` — the test passthrough; most ops are inert successes.
    Echo,
}

/// The parent's audio-thread promotion may have self-capped `RLIMIT_RTTIME`
/// (the rtkit path in audio-thread-priority arms a one-quantum fuse before the
/// dbus call); the cap is inherited and a bridged plugin's own RT threads —
/// a Wine host's in particular — can burn it during init and get SIGKILLed.
/// Raising the soft limit to the hard limit is unprivileged and keeps the
/// outer bound rtkit imposed.
fn raise_rttime() {
    #[cfg(target_os = "linux")]
    unsafe {
        let mut lim = std::mem::zeroed::<libc::rlimit>();
        if libc::getrlimit(libc::RLIMIT_RTTIME, &mut lim) == 0 && lim.rlim_cur < lim.rlim_max {
            lim.rlim_cur = lim.rlim_max;
            libc::setrlimit(libc::RLIMIT_RTTIME, &lim);
        }
    }
}

/// **Call at the top of `main`**, before anything plugin- or window-shaped:
/// when this process is a plugin worker it never returns.
pub fn run_worker_if_requested() -> bool {
    if std::env::var_os(crate::host::WORKER_ENV).is_none() {
        return false;
    }
    std::process::exit(worker_main());
}

/// This process's parent pid (the app); 0 where the platform cannot report
/// it, in which case [`parent_died`] never fires.
fn parent_pid() -> u32 {
    #[cfg(unix)]
    {
        std::os::unix::process::parent_id()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// The app dying reparents the worker (init or a subreaper), so a changed
/// parent means orphaned — nothing is left to reap it, exit rather than
/// keep a core spinning forever.
fn parent_died(ppid: u32) -> bool {
    ppid != 0 && parent_pid() != ppid
}

fn worker_main() -> i32 {
    raise_rttime();
    let parent = parent_pid();
    let Some(fd) = std::env::var(crate::host::SHM_FD_ENV).ok().and_then(|s| s.parse::<i32>().ok()) else {
        eprintln!("plugin-iso worker: no shared-memory fd");
        return 2;
    };
    let region = match crate::shm::Region::from_fd(fd, std::mem::size_of::<IsoShm>()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("plugin-iso worker: mapping shared memory: {e}");
            return 2;
        }
    };
    // `ptr` outlives both threads — the region is never unmapped (the process exits).
    let shm: *mut IsoShm = unsafe { region.shm_mut() };
    if unsafe { &*shm }.header.magic != MAGIC || unsafe { &*shm }.header.version != VERSION {
        eprintln!("plugin-iso worker: bad handshake magic/version");
        return 2;
    }
    let spec = &unsafe { &*shm }.header.spawn;
    if spec.format().is_none() {
        eprintln!("plugin-iso worker: unknown format {}", spec.format);
        return 2;
    }
    let state_len = (spec.state_len as usize).min(STATE_BYTES);
    let state = unsafe { &*shm }.state[..state_len].to_vec();
    let name = spec.name().to_owned();

    // This thread is the plugin's "main thread": route the hosts' job posts to
    // a local queue it drains, and give plugin windows a loop of their own.
    let (tx, rx) = channel::<Job>();
    wave_vst3::set_main_thread_executor({
        let tx = tx.clone();
        move |job| drop(tx.send(job))
    });
    wave_clap::set_main_thread_executor(move |job| drop(tx.send(job)));
    let poll = wave_plugin_windows::event_loop::PollLoop::new();
    wave_plugin_windows::event_loop::install(poll.clone());

    // This thread plays the plugin's "main thread" — mark it so: CLAP's
    // `on_main_thread` keys on that flag, and without it `instantiate` and
    // every ctrl op post a job to `tx` then wait for a drain that only starts
    // in `ctrl_loop` — a self-deadlock. (VST3 tracks the UI thread by id and
    // already runs inline here.)
    wave_clap::in_main_thread(|| {
        let hosted = match instantiate(spec, &state) {
            Ok(h) => h,
            Err(e) => {
                fail(shm, &format!("{name}: {e}"));
                return 2;
            }
        };
        unsafe { &*shm }.header.flags.fetch_or(FLAG_READY, Release);

        // The DSP thread owns the processor; this thread keeps the handle.
        let shm_r = unsafe { &mut *shm };
        std::thread::Builder::new().name("plugin-iso-dsp".into()).spawn(move || dsp_loop(shm_r, hosted.0)).expect("spawn dsp thread");
        ctrl_loop(shm, hosted.1, rx, &poll, parent)
    })
}

/// Instantiation failed: tell the host (via `state`) and mark the header.
fn fail(shm: *mut IsoShm, message: &str) {
    let shm = unsafe { &mut *shm };
    let bytes = message.as_bytes();
    let n = bytes.len().min(STATE_BYTES - 1);
    shm.state[..n].copy_from_slice(&bytes[..n]);
    shm.state[n] = 0;
    shm.header.flags.fetch_or(FLAG_FAILED, Release);
}

fn instantiate(spec: &SpawnSpec, state: &[u8]) -> Result<(Hosted, HostedHandle), String> {
    let (path, cid, sr, max_block, offline) = (spec.path(), spec.cid(), spec.sample_rate, spec.max_block as usize, spec.offline != 0);
    let state = if state.is_empty() { None } else { Some(state) };
    match (spec.format().unwrap(), spec.role()) {
        (Format::Vst3, Role::Effect) => wave_vst3::instantiate(path, cid, state, sr, max_block)
            .map(|(p, h)| (Hosted::Fx(p), HostedHandle::Vst3(h)))
            .map_err(|e| e.to_string()),
        (Format::Vst3, Role::Instrument) => wave_vst3::instantiate_instrument(path, cid, state, sr, max_block, offline)
            .map(|(p, h)| (Hosted::Inst(p), HostedHandle::Vst3(h)))
            .map_err(|e| e.to_string()),
        (Format::Clap, Role::Effect) => wave_clap::instantiate(path, cid, state, sr, max_block)
            .map(|(p, h)| (Hosted::Fx(p), HostedHandle::Clap(h)))
            .map_err(|e| e.to_string()),
        (Format::Clap, Role::Instrument) => wave_clap::instantiate_instrument(path, cid, state, sr, max_block)
            .map(|(p, h)| (Hosted::Inst(p), HostedHandle::Clap(h)))
            .map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        (Format::Lv2, Role::Effect) => {
            wave_lv2::instantiate(cid, state, sr, max_block).map(|(p, h)| (Hosted::Fx(p), HostedHandle::Lv2(h))).map_err(|e| e.to_string())
        }
        (Format::Echo, Role::Effect) => Ok((Hosted::Fx(Box::new(EchoFx)), HostedHandle::Echo)),
        (f, r) => Err(format!("a {f:?} {r:?} cannot be hosted in a worker")),
    }
}

/// The test passthrough: halves its input, so a round-trip is observable.
struct EchoFx;
impl Processor for EchoFx {
    fn prepare(&mut self, _sr: f32, _mb: usize) {}
    fn process(&mut self, l: &mut [f32], r: &mut [f32], _ctx: &ProcessCtx) {
        for x in l.iter_mut().chain(r.iter_mut()) {
            *x *= 0.5;
        }
    }
    fn tail_samples(&self) -> Option<usize> {
        Some(0)
    }
}

// ------------------------------------------------------------ DSP thread

/// Serve a request slot + `rt_ring` until the process dies.
fn dsp_loop(shm: &mut IsoShm, mut hosted: Hosted) {
    wave_engine::rt::install_shed_handler();
    // The host's audio thread spin-waits on this one: it has to beat the GUI
    // and plugin-host threads to the core or every block arrives late. Same
    // class as the in-process pool workers — direct SCHED_FIFO when rtprio is
    // held, rtkit otherwise (that path self-caps RLIMIT_RTTIME, and
    // worker_main's raise_rttime already lifted the inherited soft bound, so
    // re-capping here would resurrect the fuse for any Wine host we spawn).
    // `promote_fifo_top`: a hosted plugin can give its own GUI/timer threads
    // realtime priority (JUCE does) — the dsp thread below them is preempted by
    // the editor, and every round-trip it misses lands as silence in the host.
    if !wave_engine::rt::promote_fifo_top(10) {
        let _ = audio_thread_priority::promote_current_thread_to_real_time(512, 48_000);
    }
    let mut last_served = 0u64;
    let mut hb = 0u64;
    let mut scratch = Vec::with_capacity(2048);
    loop {
        drain_rt(shm, &mut hosted, &mut scratch);
        let seq = shm.header.req_seq.load(Acquire);
        if seq != last_served {
            last_served = seq;
            serve(shm, &mut hosted);
            shm.header.done_seq.store(seq, Release);
            shm.header.heartbeat.store(hb, Relaxed);
        }
        hb = hb.wrapping_add(1);
        if hb.is_multiple_of(1024) {
            shm.header.heartbeat.store(hb, Relaxed);
        }
        // Same-priority RT threads waiting on this loop's `done_seq` only ever run
        // when this thread lets them: yield so a same-core peer is not starved.
        std::thread::yield_now();
    }
}

/// Apply the queued audio-side ops (they are all `&mut` on the processor).
fn drain_rt(shm: &mut IsoShm, hosted: &mut Hosted, scratch: &mut Vec<u8>) {
    while shm.rt_ring.read_msg(scratch) {
        let mut r = Read::new(&scratch[1..]);
        match scratch[0] {
            rt_op::PREPARE => {
                if let (Some(sr), Some(mb)) = (r.f32(), r.u32()) {
                    let mb = (mb as usize).min(MAX_BLOCK);
                    match hosted {
                        Hosted::Fx(p) => p.prepare(sr, mb),
                        Hosted::Inst(p) => p.prepare(sr, mb),
                    }
                }
            }
            rt_op::SET_PLUGIN_PARAM => {
                if let (Some(id), Some(v)) = (r.u32(), r.f32()) {
                    match hosted {
                        Hosted::Fx(p) => p.set_plugin_param(id, v),
                        Hosted::Inst(p) => p.set_plugin_param(id, v),
                    }
                }
            }
            rt_op::SET_PARAMS => {
                if r.rest().len() >= std::mem::size_of::<ParamBlock>() {
                    // Unaligned bytes → aligned POD on the stack (same-binary layout).
                    let mut block = std::mem::MaybeUninit::<ParamBlock>::uninit();
                    unsafe {
                        std::ptr::copy_nonoverlapping(r.rest().as_ptr(), block.as_mut_ptr().cast(), std::mem::size_of::<ParamBlock>());
                    }
                    if let Hosted::Fx(p) = hosted {
                        p.set_params(unsafe { &block.assume_init() });
                    }
                }
            }
            rt_op::NOTE_ONS => {
                let mut offs = [0u32; MAX_NOTE_ONS];
                let n = r.u32().unwrap_or(0) as usize;
                let n = n.min(MAX_NOTE_ONS);
                let mut got = true;
                for o in offs.iter_mut().take(n) {
                    match r.u32() {
                        Some(v) => *o = v,
                        None => {
                            got = false;
                            break;
                        }
                    }
                }
                if got {
                    if let Hosted::Fx(p) = hosted {
                        p.note_ons(&offs[..n]);
                    }
                }
            }
            rt_op::RESET => {
                if let Hosted::Fx(p) = hosted {
                    p.reset();
                }
            }
            rt_op::PARK => {
                if let Hosted::Fx(p) = hosted {
                    p.park();
                }
            }
            _ => {}
        }
    }
}

/// One block: run the plugin on the request's buffers, write the response.
fn serve(shm: &mut IsoShm, hosted: &mut Hosted) {
    let _no_denormals = NoDenormals::new();
    let n = (shm.req.n as usize).min(MAX_BLOCK);
    let ctx = ProcessCtx::from(&shm.req.ctx);
    match hosted {
        Hosted::Fx(p) => {
            let (l, r) = (&mut shm.req.in_l[..n], &mut shm.req.in_r[..n]);
            if shm.req.flags & REQ_HAS_KEY != 0 {
                p.process_keyed(l, r, &shm.req.key[..n], &ctx);
            } else {
                p.process(l, r, &ctx);
            }
            shm.resp.out_l[..n].copy_from_slice(&shm.req.in_l[..n]);
            shm.resp.out_r[..n].copy_from_slice(&shm.req.in_r[..n]);
            shm.resp.latency = p.latency_samples() as u64;
            shm.resp.tail = p.tail_samples().map_or(u64::MAX, |t| t as u64);
            shm.resp.gain_red = p.gain_reduction_db();
            p.meters(&mut shm.resp.meters);
        }
        Hosted::Inst(p) => {
            shm.req.in_l[..n].fill(0.0);
            shm.req.in_r[..n].fill(0.0);
            let mut events = [InstEvent { offset: 0, msg: wave_engine::InstMsg::Bend(0.0) }; MAX_EVENTS];
            let evc = (shm.req.ev_count as usize).min(MAX_EVENTS);
            for (i, e) in events.iter_mut().take(evc).enumerate() {
                *e = InstEvent::from(&shm.req.events[i]);
            }
            p.process(&events[..evc], &mut shm.req.in_l[..n], &mut shm.req.in_r[..n], &ctx);
            shm.resp.out_l[..n].copy_from_slice(&shm.req.in_l[..n]);
            shm.resp.out_r[..n].copy_from_slice(&shm.req.in_r[..n]);
            shm.resp.latency = 0;
            shm.resp.tail = u64::MAX;
            shm.resp.gain_red = 0.0;
        }
    }
}

// ------------------------------------------------------------ control thread

/// The worker's "UI thread" loop: the hosts' job queue, `main_ring` ops and the
/// plugin-windows `PollLoop`, until `SHUTDOWN`.
fn ctrl_loop(
    shm: *mut IsoShm,
    handle: HostedHandle,
    rx: Receiver<Job>,
    poll: &wave_plugin_windows::event_loop::PollLoop,
    parent: u32,
) -> i32 {
    let shm = unsafe { &mut *shm };
    let mut windows: Option<std::rc::Rc<wave_plugin_windows::Service>> = None;
    let mut buf = Vec::with_capacity(4096);
    loop {
        while let Ok(job) = rx.try_recv() {
            job();
        }
        while shm.main_ring.read_msg(&mut buf) {
            if serve_ctrl(shm, &handle, &buf, &mut windows) {
                shm.header.flags.fetch_or(FLAG_SHUT_DOWN, Release);
                return 0;
            }
        }
        poll.run_once(std::time::Duration::from_millis(1));
        if parent_died(parent) {
            return 0;
        }
    }
}

/// The window service, created on first use, with the header's events
/// forwarded into `event_ring` (the host emits them as the app's `plugin-*`).
fn service(
    windows: &mut Option<std::rc::Rc<wave_plugin_windows::Service>>,
    shm: *mut IsoShm,
) -> &std::rc::Rc<wave_plugin_windows::Service> {
    windows.get_or_insert_with(|| {
        let w = std::rc::Rc::new(wave_plugin_windows::Service::new());
        install_window_handlers(&w, shm);
        w
    })
}

/// A header event into `event_ring`; drops when the host is gone or flooded.
fn push_event(shm: *mut IsoShm, m: &[u8]) {
    if !unsafe { &mut *shm }.event_ring.write_msg(m) {
        log::warn!("plugin-iso worker: the window event ring is full — dropping an event");
    }
}

/// What the header's gear, pin, keyboard button and strip do here: serialized
/// into `event_ring`; the host re-emits them as the same `plugin-*` events its
/// own window service raises for in-process plugins.
fn install_window_handlers(w: &std::rc::Rc<wave_plugin_windows::Service>, shm: *mut IsoShm) {
    w.set_settings_handler(std::rc::Rc::new(move |tag| {
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::Settings(tag));
        push_event(shm, &m);
    }));
    w.set_plugin_view_handler(std::rc::Rc::new(move |tag| {
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::PluginView(tag));
        push_event(shm, &m);
    }));
    w.set_pinned_handler(std::rc::Rc::new(move |tag, pinned| {
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::Pin(tag, pinned));
        push_event(shm, &m);
    }));
    w.set_dock_handler(std::rc::Rc::new(move |tag, docked| {
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::Dock(tag, docked));
        push_event(shm, &m);
    }));
    w.set_keys_to_plugin_handler(std::rc::Rc::new(move |tag, on| {
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::KeysToPlugin(tag, on));
        push_event(shm, &m);
    }));
    w.set_key_handler(std::rc::Rc::new(move |k: &wave_plugin_windows::KeyEvent| {
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::Key(k));
        push_event(shm, &m);
    }));
    let w2 = w.clone();
    w.set_channel_handler(std::rc::Rc::new(move |tag, e| {
        let rect = w2.window_rect(tag).map(|(x, y, w, h)| [x, y, w, h]).unwrap_or([i32::MIN; 4]);
        let mut m = Vec::new();
        put_event(&mut m, &EventOut::Chan(tag, rect, e));
        push_event(shm, &m);
    }));
}

/// One control message → a `resp_ring` answer. `true` on `SHUTDOWN` (leave).
fn serve_ctrl(
    shm: &mut IsoShm,
    handle: &HostedHandle,
    msg: &[u8],
    windows: &mut Option<std::rc::Rc<wave_plugin_windows::Service>>,
) -> bool {
    let (op, mut r) = (msg[0], Read::new(&msg[1..]));
    let req_id = r.u32().unwrap_or(0);
    if op == ctrl_op::SHUTDOWN {
        if let Some(w) = windows.take() {
            w.close_all();
        }
        return true;
    }
    let (status, data) = run_ctrl(handle, op, r, windows, shm);
    respond(shm, req_id, status, &data);
    false
}

fn run_ctrl(
    handle: &HostedHandle,
    op: u8,
    mut r: Read<'_>,
    windows: &mut Option<std::rc::Rc<wave_plugin_windows::Service>>,
    shm: &mut IsoShm,
) -> (i32, Vec<u8>) {
    let shm_p = shm as *mut IsoShm;
    let one = |v: bool| vec![v as u8];
    match op {
        ctrl_op::GET_STATE => match get_state(handle) {
            Ok(b) => (0, b),
            Err(e) => (1, e.into_bytes()),
        },
        ctrl_op::PARAMS_LIST => match params_json(handle) {
            Ok(b) => (0, b),
            Err(e) => (1, e.into_bytes()),
        },
        ctrl_op::SET_PARAM => {
            let Some(id) = r.u32() else { return (1, b"short message".to_vec()) };
            let Some(v) = r.f64() else { return (1, b"short message".to_vec()) };
            match set_param(handle, id, v) {
                Ok(()) => (0, vec![]),
                Err(e) => (1, e.into_bytes()),
            }
        }
        ctrl_op::HAS_EDITOR => (0, one(has_editor(handle))),
        ctrl_op::IS_EDITOR_OPEN => (0, one(is_editor_open(handle))),
        ctrl_op::OPEN_EDITOR => {
            let (Some(tag), Some(embed_xid)) = (r.u64(), r.u64()) else {
                return (1, b"short message".to_vec());
            };
            let (Some(title), Some(subtitle)) = (r.str(), r.str()) else {
                return (1, b"short message".to_vec());
            };
            let label = wave_plugin_windows::Label { title: title.to_owned(), subtitle: subtitle.to_owned(), tag };
            let w = service(windows, shm_p).clone();
            if embed_xid != 0 {
                w.set_embed_parent(embed_xid as isize);
            }
            match open_editor(handle, &w, &label) {
                Ok(()) => (0, vec![]),
                Err(e) => (1, e.into_bytes()),
            }
        }
        ctrl_op::CLOSE_EDITOR => match close_editor(handle) {
            Ok(()) => (0, vec![]),
            Err(e) => (1, e.into_bytes()),
        },
        ctrl_op::SET_EDITOR_PINNED => {
            let pinned = r.u8().unwrap_or(0) != 0;
            set_editor_pinned(handle, pinned);
            (0, vec![])
        }
        ctrl_op::SET_STRIP => {
            let Some(tag) = r.u64() else { return (1, b"short message".to_vec()) };
            let Some(strip) = read_strip(&mut r) else { return (1, b"bad strip".to_vec()) };
            match service(windows, shm_p).set_strip(tag, strip) {
                Ok(()) => (0, vec![]),
                Err(e) => (1, e.to_string().into_bytes()),
            }
        }
        ctrl_op::WINDOW_RECT => {
            let Some(tag) = r.u64() else { return (1, b"short message".to_vec()) };
            match windows.as_ref().and_then(|w| w.window_rect(tag)) {
                Some((x, y, w, h)) => {
                    let mut v = Vec::with_capacity(16);
                    for n in [x, y, w, h] {
                        put_u32(&mut v, n as u32);
                    }
                    (0, v)
                }
                None => (1, b"no such window".to_vec()),
            }
        }
        ctrl_op::SET_VISIBLE => {
            let (Some(tag), Some(visible), Some(x), Some(y)) = (r.u64(), r.u8(), r.i32(), r.i32()) else {
                return (1, b"short message".to_vec());
            };
            let at = if x == i32::MIN && y == i32::MIN { None } else { Some((x, y)) };
            match windows.as_ref().map(|w| w.set_visible(tag, visible != 0, at)) {
                Some(Ok(open)) => (0, one(open)),
                Some(Err(e)) => (1, e.to_string().into_bytes()),
                None => (0, one(false)),
            }
        }
        ctrl_op::SET_KEYS_TO_PLUGIN => {
            let (Some(tag), Some(on)) = (r.u64(), r.u8()) else { return (1, b"short message".to_vec()) };
            wave_plugin_windows::set_keys_to_plugin(tag, on != 0);
            (0, vec![])
        }
        ctrl_op::SET_FLIPPED => {
            let (Some(tag), Some(flipped), Some(host)) = (r.u64(), r.u8(), r.u64()) else {
                return (1, b"short message".to_vec());
            };
            match windows.as_ref().and_then(|w| w.set_flipped(tag, flipped != 0, host as u32).ok().flatten()) {
                Some(f) => {
                    let (x, y, w, h) = f.rect;
                    let (fx, fy, fw, fh) = f.frame;
                    let mut v = Vec::with_capacity(37);
                    for n in [x, y, w, h, fx, fy, fw, fh] {
                        put_u32(&mut v, n as u32);
                    }
                    v.push(f.docked as u8);
                    put_u32(&mut v, f.hh as u32);
                    (0, v)
                }
                None => (1, b"no flippable window".to_vec()),
            }
        }
        ctrl_op::SET_DOCKED => {
            let (Some(tag), Some(docked)) = (r.u64(), r.u8()) else {
                return (1, b"short message".to_vec());
            };
            match windows.as_ref().and_then(|w| w.set_docked(tag, docked != 0).ok().flatten()) {
                Some(d) => (0, one(d)),
                None => (1, b"window cannot dock".to_vec()),
            }
        }
        ctrl_op::MOVE_WINDOW => {
            let (Some(tag), Some(x), Some(y)) = (r.u64(), r.i32(), r.i32()) else {
                return (1, b"short message".to_vec());
            };
            match windows.as_ref().and_then(|w| w.move_window(tag, x, y).ok()) {
                Some(found) => (0, one(found)),
                None => (0, one(false)),
            }
        }
        ctrl_op::LATENCY => (0, latency(handle).to_le_bytes().to_vec()),
        _ => (1, format!("unknown control op {op}").into_bytes()),
    }
}

/// Write the response: payload inline when small, else through `state`
/// (serialized by `req_mu` on the host — the region never races a writer).
fn respond(shm: &mut IsoShm, req_id: u32, status: i32, data: &[u8]) {
    let mut m = Vec::with_capacity(17 + data.len().min(INLINE_RESP));
    m.push(RESP_OP);
    put_u32(&mut m, req_id);
    put_u32(&mut m, status as u32);
    put_u32(&mut m, data.len() as u32);
    if data.len() <= INLINE_RESP {
        m.extend_from_slice(data);
    } else {
        shm.state[..data.len().min(STATE_BYTES)].copy_from_slice(&data[..data.len().min(STATE_BYTES)]);
        put_u32(&mut m, 1); // "payload is in `state`"
    }
    if !shm.resp_ring.write_msg(&m) {
        log::error!("plugin-iso worker: the response ring is full — dropping a reply");
    }
}

// The handle dispatch — every op maps straight onto the format's handle.
fn get_state(h: &HostedHandle) -> Result<Vec<u8>, String> {
    match h {
        HostedHandle::Vst3(h) => h.get_state().map_err(|e| e.to_string()),
        HostedHandle::Clap(h) => h.get_state().map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.get_state(),
        HostedHandle::Echo => Ok(b"echo-state".to_vec()),
    }
}
fn params_json(h: &HostedHandle) -> Result<Vec<u8>, String> {
    match h {
        HostedHandle::Vst3(h) => serde_json::to_vec(&h.params()).map_err(|e| e.to_string()),
        HostedHandle::Clap(h) => serde_json::to_vec(&h.params()).map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => serde_json::to_vec(&h.params()).map_err(|e| e.to_string()),
        HostedHandle::Echo => Ok(b"[{\"id\":1,\"name\":\"Echo\",\"value\":0.5,\"display\":\"\",\"def\":0.5}]".to_vec()),
    }
}
fn set_param(h: &HostedHandle, id: u32, v: f64) -> Result<(), String> {
    match h {
        HostedHandle::Vst3(h) => h.set_param(id, v).map_err(|e| e.to_string()),
        HostedHandle::Clap(h) => h.set_param(id, v).map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.set_param(id, v),
        HostedHandle::Echo => Ok(()),
    }
}
fn has_editor(h: &HostedHandle) -> bool {
    match h {
        HostedHandle::Vst3(h) => h.has_editor(),
        HostedHandle::Clap(h) => h.has_editor(),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.has_editor(),
        HostedHandle::Echo => false,
    }
}
fn is_editor_open(h: &HostedHandle) -> bool {
    match h {
        HostedHandle::Vst3(h) => h.is_editor_open(),
        HostedHandle::Clap(h) => h.is_editor_open(),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.is_editor_open(),
        HostedHandle::Echo => false,
    }
}
fn open_editor(h: &HostedHandle, w: &wave_plugin_windows::Service, label: &wave_plugin_windows::Label) -> Result<(), String> {
    match h {
        HostedHandle::Vst3(h) => h.open_editor(w, label).map_err(|e| e.to_string()),
        HostedHandle::Clap(h) => h.open_editor(w, label).map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.open_editor(w, label),
        HostedHandle::Echo => Ok(()),
    }
}
fn close_editor(h: &HostedHandle) -> Result<(), String> {
    match h {
        HostedHandle::Vst3(h) => h.close_editor().map_err(|e| e.to_string()),
        HostedHandle::Clap(h) => h.close_editor().map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.close_editor(),
        HostedHandle::Echo => Ok(()),
    }
}
fn set_editor_pinned(h: &HostedHandle, pinned: bool) {
    match h {
        HostedHandle::Vst3(h) => {
            let _ = h.set_editor_pinned(pinned);
        }
        HostedHandle::Clap(h) => h.set_editor_pinned(pinned),
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.set_editor_pinned(pinned),
        HostedHandle::Echo => {}
    }
}
fn latency(h: &HostedHandle) -> u64 {
    match h {
        HostedHandle::Vst3(h) => h.latency() as u64,
        HostedHandle::Clap(h) => h.latency() as u64,
        #[cfg(target_os = "linux")]
        HostedHandle::Lv2(h) => h.latency() as u64,
        HostedHandle::Echo => 0,
    }
}
