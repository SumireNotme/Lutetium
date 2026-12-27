//! Single-pass diagnostics. The observer never consumes policy decisions.
mod archive;
pub(crate) use archive::replay;
mod audit;
mod chain;
mod guards;
mod restore;
mod witness;
use crate::{focus::*, platform};
use common::{Mode, Settings};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::*},
        mpsc::*,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    seq: u64,
    ms: u64,
    kind: std::borrow::Cow<'static, str>,
    s: Sample,
    id: u64,
    value: u64,
}
#[derive(Default, Serialize)]
pub struct Analyzer {
    coverage: audit::Coverage,
    #[serde(skip)]
    index: Option<archive::Findings>,
    index_omitted: u64,
    #[serde(skip)]
    audit_state: audit::Audit,
    pub counts: BTreeMap<String, u64>,
    groups: BTreeMap<String, u64>,
    examples: BTreeMap<String, VecDeque<(String, u64, u64, u64)>>,
    max_observe_ms: u64,
    max_active_observe_ms: u64,
    max_active_engine_gap_ms: u64,
    #[serde(skip)]
    guards: guards::Guards,
    #[serde(skip)]
    suspended: bool,
    max_engine_ms: u64,
    max_us: BTreeMap<String, u64>,
    #[serde(skip)]
    run: String,
    #[serde(skip)]
    last_ms: u64,
    #[serde(skip)]
    exited: bool,
    #[serde(skip)]
    job: Option<chain::Job>,
    #[serde(skip)]
    divergence: Option<(u64, bool)>,
    #[serde(skip)]
    last_obs_ms: Option<u64>,
    pub lost: u64,
    pub malformed: u64,
    pub expired_segments: u64,
    markers: VecDeque<u64>,
    last_sample: Option<Sample>,
    last_observation: Option<Sample>,
    #[serde(skip)]
    basic: bool,

    #[serde(skip)]
    prev: Option<Event>,
    #[serde(skip)]
    last_seq: u64,
    #[serde(skip)]
    watch: Option<(u64, Sample, bool)>,
    #[serde(skip)]
    attempt: Option<chain::Evidence>,
    #[serde(skip)]
    last_call: Option<Sample>,
    #[serde(skip)]
    last_attempt: Option<(u64, Sample)>,
    #[serde(skip)]
    entry: Option<(u64, Sample)>,
    #[serde(skip)]
    dispatched_entry: Option<u64>,
    #[serde(skip)]
    last_engine: u64,
    #[serde(skip)]
    stalled: bool,
    #[serde(skip)]
    arm: Option<(u64, u64, Sample)>,
}
impl Analyzer {
    fn note(&mut self, ms: u64, key: &str, id: u64) {
        self.note_seq(self.last_seq, ms, key, id);
    }
    fn note_seq(&mut self, seq: u64, ms: u64, key: &str, id: u64) {
        if let Some(index) = &mut self.index
            && (key.starts_with("review.")
                || key.starts_with("error.")
                || key.starts_with("uncertain.")
                || key.starts_with("user."))
            && !index.push((&self.run, seq, ms, id, key))
        {
            self.index_omitted += 1;
        }
        *self.groups.entry(key.to_string()).or_default() += 1;
        let list = self.examples.entry(key.into()).or_default();
        if list.len() == 8 {
            list.pop_front();
        }
        list.push_back((self.run.clone(), seq, ms, id));
    }
    fn gap(&mut self, ms: u64) {
        self.audit_state.cut(&mut self.coverage);
        self.policy_gap(ms);
    }
    fn policy_gap(&mut self, ms: u64) {
        self.finish_click();
        self.guards = Default::default();
        self.note(ms, "uncertain.coverage_gap", 0);
        self.watch = None;
        self.prev = None;
        self.entry = None;
        self.dispatched_entry = None;
        self.unknown(ms);
        self.divergence = None;
        self.arm = None;
        self.last_attempt = None;
        self.last_call = None;
    }
    // Reconstruct from physical observations, independently of Policy and armed.
    fn observe_monitor(&mut self, t: u64, s: Sample) {
        let Some(p) = self.prev.as_ref().map(|p| p.s) else {
            return;
        };
        if s.mode != Mode::RestoreOnEntry {
            self.entry = None;
            return;
        }
        if p.monitor != s.monitor {
            self.entry = None;
            if p.monitor != 0
                && s.monitor != 0
                && s.motion
                && p.blockers == 0
                && s.blockers == 0
                && s.fg != 0
                && s.fg == p.fg
            {
                self.entry = Some((t, s));
            } else {
                self.note(t, "normal.entry_skipped", s.monitor);
            }
        }
        if let Some((start, a)) = self.entry {
            if s.blockers != 0 || s.fg != a.fg || s.delay != a.delay {
                self.entry = None;
                self.note(t, "normal.entry_ended", s.monitor);
            } else if t.saturating_sub(start) >= u64::from(a.delay) {
                self.entry = None;
                let seen = self.last_attempt.is_some_and(|(at, w)| {
                    at.saturating_add(30) >= start && w.monitor == s.monitor
                });
                if !seen && s.ready() {
                    // A change across the sampling boundary obscures the exact landing window.
                    if s.delay != 0 && p.target != s.target {
                        self.note(t, "uncertain.entry_target", s.monitor);
                    } else {
                        self.watch = Some((start, s, false));
                    }
                } else if !seen {
                    self.note(t, "normal.entry_no_target", s.monitor);
                }
            }
        } else if self.watch.is_none()
            && s.ready()
            && (p.target != s.target || p.fg != s.fg || !p.ready())
        {
            self.note(t, "normal.entry_only", s.monitor);
        }
    }
    pub fn feed(&mut self, e: Event) {
        let t = e.ms;
        let s = e.s;
        if self.exited {
            self.note_seq(e.seq, t, "error.event_after_exit", e.id);
            self.exited = false;
        }
        // A retained segment may start hours into a session. No heartbeat
        // expectation can be established before the first retained timestamp.
        if self.last_seq == 0 {
            self.last_engine = t;
        }
        let broken = e.seq != self.last_seq.saturating_add(1);
        let backstep = self.last_ms.saturating_sub(t);
        if backstep > 5 {
            self.note_seq(e.seq, t, "uncertain.producer_order", backstep);
        }
        self.last_seq = e.seq;
        self.last_ms = t;
        if broken {
            self.last_engine = t;
            self.gap(t);
        }
        if matches!(e.kind.as_ref(), "session_change" | "topology") {
            self.finish_click();
            self.audit_state.cut(&mut self.coverage);
            self.cut_call(t);
            if e.kind == "session_change" {
                self.guards = Default::default();
            }
            self.prev = None;
            self.watch = None;
            self.entry = None;
            self.dispatched_entry = None;
            self.arm = None;
            self.last_attempt = None;
            self.last_call = None;
            self.last_sample = None;
            self.last_observation = None;
            self.last_obs_ms = None;
            self.divergence = None;
        }
        if matches!(e.kind.as_ref(), "sample" | "observe" | "state")
            && self.last_call.is_some_and(|a| !a.same_visit(s))
        {
            self.last_call = None;
        }
        self.restore(&e);
        self.chain(&e);
        self.check_guards(&e);
        if e.kind == "suspend" {
            self.suspended = true
        }
        if e.kind == "resume" {
            self.suspended = false
        }
        let inactive = self.suspended || s.blockers & (DESKTOP | SLEEP) != 0;
        let active = !inactive
            && self
                .last_observation
                .is_some_and(|p| p.blockers & (DESKTOP | SLEEP) == 0);
        if e.kind == "settings" {
            self.basic = e.value == 0;
        }
        if matches!(e.kind.as_ref(), "pulse" | "state" | "sample") {
            self.last_sample = Some(s);
        }
        if e.kind == "observe" {
            self.last_observation = Some(s);
            if let Some(at) = self.last_obs_ms.replace(t) {
                let dt = t.saturating_sub(at);
                self.max_observe_ms = self.max_observe_ms.max(dt);
                if active {
                    self.max_active_observe_ms = self.max_active_observe_ms.max(dt)
                }
                if dt > 1800 {
                    self.last_engine = t;
                    self.stalled = false;
                }
                if dt > 110 {
                    self.note(t, "uncertain.observer_gap", 0);
                    let timer = self.arm;
                    let entry = self.dispatched_entry;
                    self.policy_gap(t);
                    self.arm = timer;
                    self.dispatched_entry = entry;
                }
            }
        }
        self.audit(&e);
        if let Some(n) = self.counts.get_mut(e.kind.as_ref()) {
            *n += 1;
        } else if self.counts.len() < 160 && e.kind.len() <= 48 {
            self.counts.insert(e.kind.to_string(), 1);
        } else {
            self.malformed += 1;
        }
        if e.kind == "observe"
            || (e.kind.ends_with("_us") && self.counts.contains_key(e.kind.as_ref()))
        {
            if let Some(v) = self.max_us.get_mut(e.kind.as_ref()) {
                *v = (*v).max(e.value);
            } else if e.value != 0 {
                self.max_us.insert(e.kind.to_string(), e.value);
            }
        }
        match e.kind.as_ref() {
            "cycle_peak_ms" => self.max_engine_ms = self.max_engine_ms.max(e.value),
            "sample_gap" => {
                self.max_engine_ms = self.max_engine_ms.max(e.value);
                if active {
                    self.max_active_engine_gap_ms = self.max_active_engine_gap_ms.max(e.value);
                }
                self.note(t, "uncertain.engine_gap", 0);
                self.policy_gap(t)
            }
            "lost" => {
                self.last_engine = t;
                self.lost = self.lost.saturating_add(e.value);
                self.gap(t);
            }
            "settings" | "resume" | "suspend" => {
                self.watch = None;
                self.prev = None;
                self.entry = None;
                self.dispatched_entry = None;
                self.arm = None;
                self.cut_call(t);
                self.last_obs_ms = None;
                self.divergence = None;
                self.last_engine = t;
                self.last_attempt = None;
                self.last_call = None;
            }
            "pulse" => {
                self.last_engine = t;
                self.stalled = false;
            }
            "monitor" => {
                self.dispatched_entry = None;
                if s.mode == Mode::Disabled {
                    self.note(t, "normal.monitor_disabled", s.monitor);
                }
            }
            "dispatch" if s.mode == Mode::RestoreOnEntry => {
                if self.dispatched_entry == Some(s.monitor) {
                    self.note(t, "error.repeated_entry", e.id);
                }
                self.dispatched_entry = Some(s.monitor);
            }
            "cancel" => {
                if let Some((_, _, prior)) = self.arm.take()
                    && prior.mode == Mode::RestoreOnEntry
                {
                    // The slower observer can miss a brief pause or see
                    // a different window at expiry. Never report that as a missed call.
                    if self.entry.is_some_and(|(_, a)| a.monitor == prior.monitor) {
                        self.entry = None;
                    }
                    if self
                        .watch
                        .is_some_and(|(_, a, _)| a.monitor == prior.monitor)
                    {
                        self.watch = None;
                    }
                }
                self.note(t, "normal.cancel", e.id);
            }
            "returned" => {
                if e.value == 0 {
                    self.note(t, "api.zero_return", e.id);
                }
            }
            "changed" | "unresponsive" | "attach_source" | "attach_target" | "busy" => {
                // A protective refusal consumes this visit too.
                if let Some((_, w, seen)) = &mut self.watch
                    && w.same_visit(s)
                {
                    *seen = true;
                }
                self.note(
                    t,
                    if e.kind == "changed" {
                        "normal.revalidated_cancel"
                    } else {
                        "uncertain.worker_rejection"
                    },
                    e.id,
                );
            }
            "observer_stall"
                if self.suspended
                    || self
                        .last_observation
                        .is_some_and(|p| p.blockers & (DESKTOP | SLEEP) != 0) =>
            {
                self.note(t, "uncertain.desktop_stall", 0)
            }
            "detach_error"
            | "worker_stall"
            | "worker_disconnected"
            | "input_failed"
            | "tray_error"
            | "observer_stall"
            | "osd_failed" => self.note(t, &format!("error.{}", e.kind), e.id),
            "source_wm_null" | "target_wm_null" | "source_hung" | "target_hung" => {
                self.note(t, &format!("probe.{}", e.kind), e.id)
            }
            "marker" => {
                if self.markers.len() >= 64 {
                    self.markers.pop_front();
                }
                self.markers.push_back(t);
                self.note(t, "user.marker", e.id);
            }
            "unconfirmed" => self.note(t, "uncertain.worker_timeout", e.id),
            "interrupted" => self.note(t, "uncertain.intervened_worker", e.id),
            "exit" => self.exited = true,
            "shutdown_incomplete" => self.note(t, "uncertain.shutdown_incomplete", 0),
            "invalidate" | "topology" => {
                // A manual or lock edge also invalidates a job. Do not erase
                // guard state or independent observations at that boundary.
                self.cut_call(t);
                if e.kind == "topology" && e.value == 0 {
                    self.note(t, "uncertain.display_unavailable", 0);
                }
                self.prev = None;
                self.entry = None;
                self.dispatched_entry = None;
                self.last_attempt = None;
                self.last_call = None;
                self.arm = None;
                self.watch = None;
            }
            "observe" => {
                if !inactive && t.saturating_sub(self.last_engine) > 1800 && !self.stalled {
                    self.note(t, "error.engine_heartbeat_missing", 0);
                    self.stalled = true;
                }
                self.evidence(t, s);
                if self.last_sample.is_some_and(|p| !p.same_visit(s)) && !self.basic {
                    let (at, reported) = self.divergence.get_or_insert((t, false));
                    if !*reported && t.saturating_sub(*at) >= 80 {
                        *reported = true;
                        self.note(t, "uncertain.reader_divergence", 0);
                    }
                } else {
                    self.divergence = None;
                }
                if let Some((start, a, seen)) = self.watch {
                    if !s.ready() || !s.same_visit(a) {
                        if !seen && t.saturating_sub(start) > u64::from(a.delay) + 60 {
                            self.note(t, "uncertain.short_unserved_hover", a.target);
                        } else if !seen {
                            self.note(
                                t,
                                if s.fg == a.target {
                                    "normal.external_transition"
                                } else {
                                    "normal.hover_ended"
                                },
                                0,
                            );
                        }
                        self.watch = None;
                    } else if !seen && t.saturating_sub(start) > u64::from(a.delay) + 170 {
                        self.note(t, "error.missing_attempt", a.target);
                        self.watch = Some((start, a, true));
                    }
                }
                self.observe_monitor(t, s);
                if self.watch.is_none()
                    && s.mode == Mode::Always
                    && s.ready()
                    && let Some(p) = self.prev.as_ref()
                {
                    let ctrl_release = p.s.blockers & RESUME != 0;
                    if ctrl_release || s.motion {
                        let seen = self.last_attempt.is_some_and(|(at, a)| {
                            a.same_visit(s) && at.saturating_add(30) >= p.ms
                        });
                        self.watch = Some((t, s, seen));
                    }
                }
                self.prev = Some(e);
            }
            _ => {}
        }
    }
}
#[derive(Clone)]
pub struct Trace {
    start: Instant,
    tx: SyncSender<Event>,
    drops: Arc<AtomicU64>,
    producers: Arc<AtomicU64>,
    pub full: Arc<AtomicBool>,
    pub failed: Arc<AtomicBool>,
    pub captured: Arc<AtomicBool>,
    pub limit: Arc<AtomicBool>,
    pub near_limit: Arc<AtomicBool>,
    pub report_error: Arc<AtomicBool>,
    pub seal: Arc<AtomicBool>,
    pub report: Arc<AtomicBool>,
    pub obs_ms: Arc<AtomicU64>,
    pub grace: Arc<AtomicU64>,
    pub status_epoch: Arc<AtomicU64>,
    pub quit: Arc<AtomicBool>,
    pub cfg: Arc<Mutex<Arc<Settings>>>,
}
impl Trace {
    pub fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    pub fn log(&self, kind: &'static str, s: Sample, id: u64, value: u64) {
        const CLOSED: u64 = 1 << 63;
        if self
            .producers
            .try_update(AcqRel, Acquire, |n| (n & CLOSED == 0).then_some(n + 1))
            .is_err()
        {
            return;
        }
        let e = Event {
            seq: 0,
            ms: self.now(),
            kind: kind.into(),
            s,
            id,
            value,
        };
        if self.tx.try_send(e).is_err() {
            self.drops.fetch_add(1, Relaxed);
        }
        self.producers.fetch_sub(1, Release);
    }
    // Close admission, wait for in-flight sends, then enqueue the terminal
    // record before asking the writer to drain and seal.
    pub fn finish(&self, complete: bool) {
        const CLOSED: u64 = 1 << 63;
        if self.producers.fetch_or(CLOSED, AcqRel) & CLOSED != 0 {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        while self.producers.load(Acquire) != CLOSED && Instant::now() < deadline {
            std::thread::yield_now();
        }
        if self.producers.load(Acquire) != CLOSED {
            self.failed.store(true, Release);
            self.seal.store(true, Release);
            return;
        }
        let e = Event {
            seq: 0,
            ms: self.now(),
            kind: if complete {
                "exit"
            } else {
                "shutdown_incomplete"
            }
            .into(),
            s: Sample::default(),
            id: 0,
            value: 0,
        };
        let mut pending = e;
        loop {
            match self.tx.try_send(pending) {
                Ok(()) => break,
                Err(TrySendError::Full(e)) if Instant::now() < deadline => {
                    pending = e;
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(_) => {
                    self.failed.store(true, Release);
                    break;
                }
            }
        }
        self.seal.store(true, Release);
    }
    pub fn simple(&self, k: &'static str) {
        self.log(k, Sample::default(), 0, 0);
    }
    pub fn enabled(&self) -> bool {
        self.full.load(Relaxed)
    }
    pub fn configure(&self, c: &Settings) {
        *self.cfg.lock().unwrap() = Arc::new(c.clone());
        self.full.store(c.full_trace, SeqCst);
        self.log(
            "manual_config",
            Sample {
                delay: c.delay_ms,
                blockers: if c.enabled { 0 } else { OFF },
                ..Default::default()
            },
            c.manual as u64,
            c.resume_ms.into(),
        );
        self.log(
            "settings",
            Sample {
                delay: c.delay_ms,
                blockers: if c.enabled { 0 } else { OFF },
                ..Default::default()
            },
            u64::from(c.pause_ctrl),
            u64::from(c.full_trace),
        );
    }
    pub fn health(&self) -> String {
        if self.limit.load(Relaxed) {
            "Trace stopped · archive full or low disk".into()
        } else if self.failed.load(Relaxed) {
            "Log write error".into()
        } else if self.drops.load(Relaxed) > 0 {
            "Trace loss detected".into()
        } else if self.enabled()
            && platform::GATE.load(Relaxed) & (SLEEP | DESKTOP) == 0
            && self.now() >= self.grace.load(Relaxed)
            && self.now().saturating_sub(self.obs_ms.load(Relaxed)) > 2000
        {
            "Observer unresponsive".into()
        } else if self.report_error.load(Relaxed) {
            "Report write failed".into()
        } else if self.near_limit.load(Relaxed) {
            "Trace space low".into()
        } else if self.captured.load(Relaxed) {
            "Saved capture.json".into()
        } else {
            "Ready".into()
        }
    }
    pub fn warning(&self) -> bool {
        self.failed.load(Relaxed)
            || self.drops.load(Relaxed) > 0
            || self.report_error.load(Relaxed)
            || self.near_limit.load(Relaxed)
    }
}
pub(crate) fn channel(cfg: &Settings, capacity: usize) -> (Trace, Receiver<Event>) {
    let (tx, rx) = sync_channel(capacity);
    let tr = Trace {
        start: Instant::now(),
        tx,
        drops: Default::default(),
        producers: Default::default(),
        full: Arc::new(AtomicBool::new(cfg.full_trace)),
        failed: Default::default(),
        captured: Default::default(),
        limit: Default::default(),
        near_limit: Default::default(),
        report_error: Default::default(),
        seal: Default::default(),
        report: Default::default(),
        obs_ms: Default::default(),
        grace: Default::default(),
        status_epoch: Default::default(),
        quit: Default::default(),
        cfg: Arc::new(Mutex::new(Arc::new(cfg.clone()))),
    };
    (tr, rx)
}
pub fn start(
    cfg: &Settings,
) -> (
    Trace,
    std::thread::JoinHandle<()>,
    std::thread::JoinHandle<()>,
) {
    let (tr, rx) = channel(cfg, 8192);
    let t = tr.clone();
    let writer = std::thread::spawn(move || {
        if let Err(e) = archive::write_log(&t, rx) {
            use common::fault::{Fault, record};
            t.failed.store(true, SeqCst);
            record(
                if t.limit.load(Acquire) {
                    Fault::Capacity
                } else {
                    Fault::Archive
                },
                e.raw_os_error(),
            );
        }
    });
    tr.simple("schema_020");
    tr.configure(cfg);
    let t = tr.clone();
    let observer = std::thread::spawn(move || observe_loop(t));
    (tr, writer, observer)
}
fn observe_loop(t: Trace) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let mut history = None;
    let mut observer = None;
    let mut reader = platform::Reader::default();
    let mut choosing = false;
    let mut next_context = 0;
    let mut context = None;
    let mut filtered = None;
    let mut due = Instant::now();
    while !t.quit.load(Relaxed) {
        let start = Instant::now();
        let late = start.saturating_duration_since(due);
        let mut interval = 150;
        if t.enabled() {
            let cfg = t.cfg.try_lock().ok().map(|v| v.clone());
            if let Some(c) = cfg {
                if c.enabled {
                    interval = 16;
                    history.get_or_insert_with(|| crate::history::Listener::install(&t, false));
                    let witness = observer.get_or_insert_with(|| witness::Witness::install(&t));
                    // Deliver lifetime events on the observer's own thread.
                    unsafe {
                        PeekMessageW(&mut MSG::default(), std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                    }
                    witness.read(&t);
                    let mut f = reader.sample(&c, true);
                    crate::history::sample(&mut f);
                    let rejection = (f.raw_target != 0 && f.filter_code != 0)
                        .then_some((f.raw_target, f.filter_code));
                    if rejection != filtered {
                        if let Some((target, reason)) = rejection {
                            t.log("obs_filtered", f.s, target, reason);
                        }
                        filtered = rejection;
                    }
                    let shell = crate::protection::surface(f.fg);
                    let signal = c.manual
                        && (shell == crate::protection::Surface::Switcher
                            || crate::protection::chord());
                    if signal != choosing {
                        t.log(
                            if signal {
                                "obs_choice"
                            } else {
                                "obs_choice_end"
                            },
                            f.s,
                            0,
                            shell as u64,
                        );
                        choosing = signal;
                    }
                    let cost = start.elapsed();
                    t.log("observe", f.s, f.raw_target, cost.as_micros() as u64);
                    if late >= Duration::from_millis(8) {
                        t.log("obs_wake_us", f.s, 0, late.as_micros() as u64);
                    }
                    if cost >= Duration::from_millis(4) {
                        for (name, us) in reader.timing.phases {
                            if !name.is_empty() {
                                t.log(name, f.s, 0, us);
                            }
                        }
                    }
                    if f.s.fg != 0
                        && (t.now() >= next_context
                            || context
                                .is_none_or(|(fg, target, _)| (fg, target) != (f.s.fg, f.s.target)))
                    {
                        let at = Instant::now();
                        let value = platform::context(f);
                        let state = (f.s.fg, f.s.target, value);
                        if context.replace(state) != Some(state) {
                            t.log("context", f.s, 0, value);
                        }
                        next_context = t.now() + 250;
                        if at.elapsed() >= Duration::from_millis(4) {
                            t.log("obs_context_us", f.s, 0, at.elapsed().as_micros() as u64);
                        }
                    }
                    let post = start.elapsed().saturating_sub(cost);
                    if post >= Duration::from_millis(4) {
                        t.log("obs_post_us", f.s, 0, post.as_micros() as u64);
                    }
                } else {
                    choosing = false;
                    reader = Default::default();
                    context = None;
                    filtered = None;
                }
            } else {
                interval = 16;
                t.simple("obs_config_busy");
            }
        } else {
            choosing = false;
            reader = Default::default();
            context = None;
            filtered = None;
        }
        if interval == 150 {
            history = None;
            observer = None;
        }
        t.obs_ms.store(t.now(), Relaxed);
        due = start + Duration::from_millis(interval);
        std::thread::sleep(
            due.saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1)),
        );
    }
}
impl Analyzer {
    fn reset_run(&mut self, tag: String) {
        *self = Self {
            run: tag,
            index: self.index.take(),
            index_omitted: self.index_omitted,
            coverage: std::mem::take(&mut self.coverage),
            counts: std::mem::take(&mut self.counts),
            groups: std::mem::take(&mut self.groups),
            examples: std::mem::take(&mut self.examples),
            max_us: std::mem::take(&mut self.max_us),
            max_observe_ms: self.max_observe_ms,
            max_engine_ms: self.max_engine_ms,
            max_active_observe_ms: self.max_active_observe_ms,
            max_active_engine_gap_ms: self.max_active_engine_gap_ms,
            lost: self.lost,
            malformed: self.malformed,
            markers: std::mem::take(&mut self.markers),
            ..Default::default()
        }
    }
}
// Main-loop heartbeat and process-only measurements. No process enumeration.
pub fn resources(tr: &Trace) {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{ProcessStatus::*, Threading::*},
    };
    let mut k = FILETIME::default();
    let mut u = FILETIME::default();
    let mut mem = PROCESS_MEMORY_COUNTERS::default();
    let ticks = |v: FILETIME| ((v.dwHighDateTime as u64) << 32) + v.dwLowDateTime as u64;
    let ok = unsafe {
        let p = GetCurrentProcess();
        GetProcessTimes(
            p,
            &mut FILETIME::default(),
            &mut FILETIME::default(),
            &mut k,
            &mut u,
        ) != 0
            && K32GetProcessMemoryInfo(p, &mut mem, size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
                != 0
    };
    if ok {
        tr.log(
            "resources",
            Sample::default(),
            (ticks(k) + ticks(u)) / 10,
            mem.WorkingSetSize as u64,
        );
    } else {
        tr.simple("resources_failed")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn event(a: &mut Analyzer, t: u64, kind: &'static str, fg: u64, b: u16) {
        a.feed(Event {
            seq: a.last_seq + 1,
            ms: t,
            kind: kind.into(),
            s: Sample {
                target: 2,
                fg,
                delay: 100,
                motion: true,
                blockers: b,
                ..Default::default()
            },
            id: 11,
            value: 0,
        })
    }
    fn record(a: &mut Analyzer, ms: u64, kind: &'static str, s: Sample) {
        a.feed(Event {
            seq: a.last_seq + 1,
            ms,
            kind: kind.into(),
            s,
            id: 7,
            value: 0,
        });
    }
    fn landing() -> Sample {
        Sample {
            monitor: 2,
            mode: Mode::RestoreOnEntry,
            entry: None,
            fg: 1,
            target: 3,
            motion: true,
            delay: 100,
            blockers: 0,
        }
    }
    #[test]
    fn entry_routes_and_wrong_restore() {
        use crate::history::{Entry, Route::*};
        for (route, key) in [
            (Restore, "entry.restore"),
            (Moved, "fallback.moved"),
            (Closed, "fallback.closed"),
            (Minimized, "fallback.minimized"),
            (Reused, "fallback.reused"),
            (Empty, "fallback.empty"),
            (Unavailable, "fallback.unavailable"),
            (Hung, "fallback.hung"),
            (Untracked, "fallback.untracked"),
        ] {
            let mut a = Analyzer::default();
            let restoring = route == Restore;
            let s = Sample {
                entry: Some(Entry {
                    route,
                    saved: if route == Empty { 0 } else { 42 },
                    hover: 3,
                }),
                target: if restoring { 42 } else { 3 },
                ..landing()
            };
            record(&mut a, 0, "entry_armed", s);
            record(&mut a, 95, "observe", s);
            record(&mut a, 100, "dispatch", s);
            assert_eq!(a.groups[key], 1);
            let observed = if restoring {
                "observed.restore_choice"
            } else {
                "observed.fallback_choice"
            };
            assert_eq!(a.groups[observed], 1);
            record(&mut a, 101, "attempt", s);
            record(&mut a, 102, "returned", s);
            record(&mut a, 103, "confirmed", Sample { fg: s.target, ..s });
            assert!(!a.groups.keys().any(|k| k.starts_with("error.")));
            let mut bad = Analyzer::default();
            record(&mut bad, 80, "observe", s);
            record(
                &mut bad,
                100,
                "dispatch",
                Sample {
                    target: if restoring { 3 } else { 42 },
                    ..s
                },
            );
            assert_eq!(
                bad.groups[if restoring {
                    "error.wrong_restore"
                } else {
                    "error.wrong_fallback"
                }],
                1
            );
            assert_eq!(bad.groups["uncertain.entry_history"], 1);
        }
    }
    #[test]
    fn one_probe_fallback_and_legacy_replay() {
        use crate::history::{Entry, Route};
        let mut a = Analyzer::default();
        let entry = Entry {
            route: Route::Restore,
            saved: 42,
            hover: 3,
        };
        let s = Sample {
            entry: Some(entry),
            target: 42,
            ..landing()
        };
        record(&mut a, 0, "entry_armed", s);
        record(&mut a, 95, "observe", s);
        record(&mut a, 100, "dispatch", s);
        let hit = Sample {
            target: 3,
            entry: Some(Entry {
                route: Route::Probe,
                ..entry
            }),
            ..s
        };
        record(&mut a, 145, "entry_probe_fallback", hit);
        record(&mut a, 147, "attempt", hit);
        record(&mut a, 148, "returned", hit);
        record(&mut a, 150, "confirmed", Sample { fg: 3, ..hit });
        assert_eq!(a.groups["fallback.probe"], 1);
        assert_eq!(a.groups["worker.fallback"], 1);
        assert!(!a.groups.keys().any(|k| k.starts_with("error.")));
        let legacy = serde_json::to_string(&landing())
            .unwrap()
            .replace("restore_on_entry", "on_monitor_entry");
        assert_eq!(serde_json::from_str::<Sample>(&legacy).unwrap(), landing());
    }
    #[test]
    fn observer_expects_only_real_crossings() {
        for mode in [Mode::Disabled, Mode::RestoreOnEntry] {
            let mut a = Analyzer::default();
            let s = Sample { mode, ..landing() };
            record(&mut a, 0, "monitor", s);
            for i in 1..40 {
                record(
                    &mut a,
                    i * 20,
                    "observe",
                    Sample {
                        target: 2 + i / 10,
                        ..s
                    },
                );
            }
            assert!(!a.groups.keys().any(|k| k.starts_with("error.")));
            assert!(a.groups.contains_key(if mode == Mode::Disabled {
                "normal.monitor_disabled"
            } else {
                "normal.entry_only"
            }));
        }
    }
    #[test]
    fn observed_missing_or_skipped_entry() {
        for blockers in [0, CTRL, CAPTURE, BUTTON] {
            let mut a = Analyzer::default();
            record(
                &mut a,
                0,
                "observe",
                Sample {
                    monitor: 1,
                    ..landing()
                },
            );
            for i in 1..32 {
                record(
                    &mut a,
                    i * 20,
                    "observe",
                    Sample {
                        blockers: if i == 3 { blockers } else { 0 },
                        ..landing()
                    },
                );
            }
            assert_eq!(
                a.groups.contains_key("error.missing_attempt"),
                blockers == 0
            );
        }
    }
    #[test]
    fn landing_target_and_illegal_dispatch() {
        let mut a = Analyzer::default();
        let s = landing();
        record(&mut a, 0, "observe", Sample { monitor: 1, ..s });
        record(&mut a, 20, "observe", s);
        record(&mut a, 20, "entry_armed", s);
        let s = Sample { target: 4, ..s };
        record(&mut a, 80, "observe", s);
        record(&mut a, 120, "dispatch", s);
        record(&mut a, 120, "attempt", s);
        record(&mut a, 130, "observe", Sample { fg: 4, ..s });
        assert_eq!(a.groups["observed.foreground_match"], 1);
        assert!(!a.groups.keys().any(|k| k.starts_with("error.")));
        record(&mut a, 140, "dispatch", s);
        record(
            &mut a,
            150,
            "attempt",
            Sample {
                mode: Mode::Disabled,
                ..s
            },
        );
        assert_eq!(a.groups["error.repeated_entry"], 1);
        assert_eq!(a.groups["error.blocked_attempt"], 1);
    }
    #[test]
    fn omitted() {
        let mut a = Analyzer::default();
        for t in 0..30 {
            event(&mut a, t * 20, "observe", 1, 0);
        }
        assert_eq!(a.groups["error.missing_attempt"], 1);
    }
    #[test]
    fn no_false_miss() {
        let mut a = Analyzer::default();
        for t in 0..30 {
            event(&mut a, t * 20, "observe", 1, if t < 4 { 0 } else { BUTTON });
        }
        assert!(!a.groups.contains_key("error.missing_attempt"));
    }
    #[test]
    fn actual_beats_bool() {
        let mut a = Analyzer::default();
        event(&mut a, 0, "attempt", 1, 0);
        event(&mut a, 1, "returned", 1, 0);
        event(&mut a, 15, "observe", 2, 0);
        assert_eq!(a.groups["observed.foreground_match"], 1);
    }
    #[test]
    fn stalled_and_uncertain() {
        for b in [0, CTRL] {
            let mut a = Analyzer::default();
            event(&mut a, 0, "attempt", 1, 0);
            for i in 1..22 {
                event(&mut a, i * 20, "observe", 1, b);
            }
            assert_eq!(
                a.groups[if b == 0 {
                    "error.no_foreground_change"
                } else {
                    "uncertain.intervened"
                }],
                1
            );
        }
    }
    #[test]
    fn blocked_and_early() {
        let mut a = Analyzer::default();
        event(&mut a, 10, "armed", 1, 0);
        event(&mut a, 20, "attempt", 1, CTRL);
        assert_eq!(a.groups["error.blocked_attempt"], 1);
        assert_eq!(a.groups["error.early_attempt"], 1);
    }
    #[test]
    fn partial_session_has_no_assumed_heartbeat_history() {
        let mut a = Analyzer::default();
        for t in 0..15 {
            event(&mut a, 500000 + t * 100, "observe", 1, 0);
        }
        assert!(!a.groups.contains_key("error.engine_heartbeat_missing"));
        for t in 15..25 {
            event(&mut a, 500000 + t * 100, "observe", 1, 0);
        }
        assert_eq!(a.groups["error.engine_heartbeat_missing"], 1);
    }
    #[test]
    fn shared_pause_and_resume_before_pulse() {
        let mut a = Analyzer::default();
        event(&mut a, 0, "pulse", 1, 0);
        event(&mut a, 5, "observe", 1, DESKTOP);
        event(&mut a, 3200, "observer_stall", 1, 0);
        event(&mut a, 3300, "suspend", 1, 0);
        event(&mut a, 500000, "observe", 1, SLEEP);
        event(&mut a, 500010, "resume", 1, 0);
        event(&mut a, 500020, "observe", 1, 0);
        event(&mut a, 500040, "pulse", 1, 0);
        assert!(!a.groups.keys().any(|k| k.starts_with("error.")));
        assert_eq!(a.groups["uncertain.desktop_stall"], 1);
    }
    #[test]
    fn losses_and_hangs() {
        let mut a = Analyzer::default();
        event(&mut a, 1, "pulse", 1, 0);
        event(&mut a, 2010, "observe", 1, 0);
        event(&mut a, 2050, "lost", 1, 0);
        assert_eq!(a.groups["error.engine_heartbeat_missing"], 1);
        assert_eq!(a.groups["uncertain.coverage_gap"], 1);
    }
    #[test]
    fn conflicting_samples_do_not_certify_stability() {
        for hit in [true, false] {
            let mut a = Analyzer::default();
            event(&mut a, 0, "attempt", 1, 0);
            event(&mut a, 5, "observe", if hit { 2 } else { 1 }, 0);
            event(&mut a, 10, "sample", if hit { 1 } else { 2 }, 0);
            for i in 1..=20 {
                event(&mut a, i * 20, "observe", if hit { 2 } else { 1 }, 0);
            }
            assert_eq!(
                a.groups[if hit {
                    "uncertain.core_interruption"
                } else {
                    "uncertain.core_only_match"
                }],
                1
            );
            assert!(!a.groups.contains_key("observed.stable"));
            assert!(!a.groups.contains_key("error.no_foreground_change"));
        }
    }
    #[test]
    fn foreground_series() {
        for (next, key) in [
            (1, "observed.transient_return"),
            (2, "observed.stable"),
            (3, "observed.transient_switch"),
            (0, "uncertain.foreground"),
        ] {
            let mut a = Analyzer::default();
            event(&mut a, 0, "attempt", 1, 0);
            event(&mut a, 1, "returned", 1, 0);
            event(&mut a, 5, "observe", 2, 0);
            event(&mut a, 22, "observe", next, 0);
            event(&mut a, 105, "observe", next, 0);
            assert_eq!(a.groups[key], 1);
            assert_eq!(a.groups.contains_key("observed.stable"), next == 2);
        }
        let mut a = Analyzer::default();
        event(&mut a, 0, "attempt", 1, 0);
        event(&mut a, 15, "observe", 3, 0);
        assert_eq!(a.groups["observed.external_switch"], 1);
    }
    #[test]
    fn refusal_consumes_only_this_visit() {
        for kind in ["busy", "unresponsive"] {
            let mut a = Analyzer::default();
            for i in 0..7 {
                event(&mut a, i * 20, "observe", 1, 0);
            }
            if kind != "busy" {
                event(&mut a, 125, "dispatch", 1, 0);
            }
            event(&mut a, 130, kind, 1, 0);
            for i in 7..30 {
                event(&mut a, i * 20, "observe", 1, 0);
            }
            assert!(!a.groups.contains_key("error.missing_attempt"));
            for i in 30..60 {
                event(&mut a, i * 20, "observe", 3, 0);
            }
            assert_eq!(a.groups["error.missing_attempt"], 1);
        }
    }
    #[test]
    fn unfinished_survives_gaps_and_busy() {
        for (stages, key) in [
            (1, "uncertain.incomplete_dispatch"),
            (2, "uncertain.incomplete_attempt"),
            (3, "uncertain.missing_verdict"),
        ] {
            let mut a = Analyzer::default();
            for k in ["dispatch", "attempt", "returned"].iter().take(stages) {
                event(&mut a, 1, k, 1, 0);
            }
            event(&mut a, 2, "sample_gap", 1, 0);
            record(&mut a, 3, "busy", landing());
            event(&mut a, 4, "exit", 1, 0);
            a.finish();
            assert_eq!(a.groups[key], 1);
            assert_eq!(a.examples[key][0].3, 11);
        }
    }
    #[test]
    fn boundaries_do_not_certify_old_foreground() {
        for boundary in ["session_change", "topology", "invalidate"] {
            let mut a = Analyzer::default();
            let s = landing();
            record(&mut a, 0, "dispatch", s);
            record(&mut a, 1, "attempt", s);
            record(&mut a, 2, "returned", s);
            let hit = Sample { fg: s.target, ..s };
            record(&mut a, 10, "observe", hit);
            record(&mut a, 60, "observe", hit);
            record(&mut a, 70, boundary, Sample::default());
            for t in [90, 130, 170] {
                record(&mut a, t, "observe", hit);
            }
            assert!(!a.groups.contains_key("observed.stable"), "{boundary}");
        }
    }
    #[test]
    fn returned_must_match_attempt_identity() {
        let mut a = Analyzer::default();
        let s = landing();
        record(&mut a, 0, "dispatch", s);
        record(&mut a, 1, "attempt", s);
        record(&mut a, 2, "returned", Sample { target: 77, ..s });
        for t in [10, 50, 90, 130] {
            record(&mut a, t, "observe", Sample { fg: s.target, ..s });
        }
        assert!(!a.groups.contains_key("observed.stable"));
        assert_eq!(a.groups["error.return_identity"], 1);
    }
    #[test]
    fn delayed_return_keeps_continuous_observation() {
        let mut a = Analyzer::default();
        let s = landing();
        record(&mut a, 0, "dispatch", s);
        record(&mut a, 1, "attempt", s);
        let hit = Sample { fg: s.target, ..s };
        for t in [10, 50, 90, 130] {
            record(&mut a, t, "observe", hit);
        }
        assert!(!a.groups.contains_key("observed.stable"));
        record(&mut a, 150, "returned", s);
        record(&mut a, 160, "observe", hit);
        assert_eq!(a.groups["observed.stable"], 1);
        assert_eq!(a.groups["uncertain.stable_after_zero_return"], 1);
        assert!(!a.groups.contains_key("uncertain.match_without_return"));
    }
    #[test]
    fn terminal_record_rejects_late_producers() {
        for complete in [true, false] {
            let (tr, rx) = channel(&Settings::default(), 8);
            tr.simple("pulse");
            tr.finish(complete);
            tr.simple("late");
            tr.finish(!complete);
            let events: Vec<_> = rx.try_iter().collect();
            assert_eq!(events.len(), 2);
            assert_eq!(events[0].kind, "pulse");
            assert_eq!(
                events[1].kind,
                if complete {
                    "exit"
                } else {
                    "shutdown_incomplete"
                }
            );
            assert!(tr.seal.load(Acquire));
        }
    }
    #[test]
    fn compare_landing_to_recent_physical_sample() {
        let mut a = Analyzer::default();
        let s = landing();
        record(&mut a, 0, "entry_armed", s);
        record(&mut a, 10, "sample", s);
        let other = Sample { target: 9, ..s };
        for i in 1..=5 {
            record(&mut a, i * 20, "observe", other);
        }
        record(&mut a, 101, "dispatch", s);
        record(&mut a, 102, "attempt", s);
        assert_eq!(a.groups["uncertain.reader_divergence"], 1);
        assert_eq!(a.groups["uncertain.observer_target"], 1);
        assert!(!a.groups.contains_key("error.wrong_candidate"));
    }
    #[test]
    fn zero_delay_requires_no_arm() {
        let mut a = Analyzer::default();
        let s = Sample {
            delay: 0,
            ..landing()
        };
        record(&mut a, 0, "dispatch", s);
        record(&mut a, 0, "attempt", s);
        assert!(a.groups.is_empty());
    }
    #[test]
    #[ignore = "Uses a local desktop and real timing"]
    fn observer_survives_stopped_consumer() {
        let (tr, rx) = channel(
            &Settings {
                enabled: true,
                ..Default::default()
            },
            1,
        );
        let t = tr.clone();
        let observer = std::thread::spawn(move || observe_loop(t));
        let next = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
        while next().kind != "observe" {}
        let until = Instant::now() + Duration::from_secs(3);
        while tr.drops.load(Relaxed) < 4 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(tr.drops.load(Relaxed) >= 4);
        let prev = tr.obs_ms.load(Relaxed);
        let _ = next();
        let mut e = next();
        while e.kind != "observe" && Instant::now() < until {
            e = next();
        }
        assert_eq!(e.kind, "observe");
        assert!(e.ms >= prev);
        println!(
            "Stopped consumer: drops={}, resumed at {} ms",
            tr.drops.load(Relaxed),
            e.ms
        );
        tr.quit.store(true, SeqCst);
        observer.join().unwrap();
    }
    #[test]
    fn gap() {
        let mut a = Analyzer::default();
        event(&mut a, 0, "observe", 1, 0);
        event(&mut a, 20, "observe", 1, 0);
        event(&mut a, 600, "observe", 1, 0);
        assert!(!a.groups.contains_key("error.missing_attempt"));
        assert_eq!(a.groups["uncertain.coverage_gap"], 1);
    }
}
