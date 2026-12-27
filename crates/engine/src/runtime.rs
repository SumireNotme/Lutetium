use crate::{
    focus::*,
    platform::{self, Frame, Reader},
    trace::Trace,
};
use common::{Settings, View};
use std::{
    ptr::{null, null_mut},
    sync::{Arc, Mutex, atomic::Ordering::*, mpsc::*},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        UI::{Input::*, WindowsAndMessaging::*},
    },
    w,
};
pub type Shared = Arc<Mutex<View>>;
// A synchronous Win32 call cannot safely be cancelled or detached by
// another thread. Bound the exit wait, and never certify a partial run.
fn drained(threads: impl IntoIterator<Item = JoinHandle<()>>, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    let mut complete = true;
    for handle in threads {
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        complete &= handle.is_finished() && handle.join().is_ok();
    }
    complete
}
pub fn shutdown(tr: &Trace, threads: [JoinHandle<()>; 3]) {
    tr.finish(drained(threads, Duration::from_secs(3)));
}

fn poll_worker(
    result: Result<bool, TryRecvError>,
    busy: &mut Option<u64>,
    fatal: &mut bool,
) -> bool {
    match result {
        Ok(broken) => {
            *busy = None;
            *fatal |= broken;
            false
        }
        Err(TryRecvError::Disconnected) if !*fatal => {
            *busy = None;
            *fatal = true;
            true
        }
        _ => false,
    }
}
fn worker(tr: Trace, jobs: Receiver<(Frame, Arc<Settings>, u64)>, done: Sender<bool>) {
    // Establish a message queue, but never own a window on this thread.
    unsafe {
        PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
    }
    while let Ok((mut f, cfg, id)) = jobs.recv() {
        let start = tr.now();
        let mut times = platform::Timings::default();
        let (kind, ret) =
            platform::activate(&mut f, &cfg, &mut times, |kind, s| tr.log(kind, s, id, 0));
        tr.log(kind, f.s, id, ret as u64);
        if kind == "returned" {
            let mut actual = platform::foreground();
            let mut intervened = false;
            let deadline = tr.now() + 220;
            while actual != f.target && tr.now() < deadline {
                if actual.hwnd != 0 && actual != f.fg {
                    intervened = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(8));
                actual = platform::foreground();
            }
            tr.log(
                if actual == f.target {
                    "confirmed"
                } else if intervened {
                    "interrupted"
                } else {
                    "unconfirmed"
                },
                Sample {
                    fg: actual.id(),
                    ..f.s
                },
                id,
                tr.now() - start,
            );
        }
        if let Some((reason, error)) = times.rejection {
            tr.log(reason, f.s, id, error.into());
        }
        if let Some(reason) = times.change {
            tr.log(reason, f.s, id, 0);
        }
        if let Some(error) = times.fallback_error {
            tr.log("fallback_probe_failed", f.s, id, error.into());
        }
        if tr.enabled() {
            for (phase, us) in times.phases {
                if !phase.is_empty() {
                    tr.log(phase, f.s, id, us);
                }
            }
        }
        let fatal = kind == "detach_error";
        if done.send(fatal).is_err() || fatal {
            break;
        }
    }
}
fn register(hwnd: HWND, on: bool, keyboard: bool) -> bool {
    let dev = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { hwnd } else { null_mut() },
    };
    let devices = [dev, RAWINPUTDEVICE { usUsage: 6, ..dev }];
    unsafe {
        RegisterRawInputDevices(
            devices.as_ptr(),
            if keyboard { 2 } else { 1 },
            size_of::<RAWINPUTDEVICE>() as u32,
        ) != 0
    }
}
pub fn run(tr: Trace, state: Shared) {
    let (send, jobs) = sync_channel(1);
    let (done, completed) = channel();
    let t = tr.clone();
    let worker = std::thread::spawn(move || worker(t, jobs, done));
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    let mut policy = Policy::default();
    let mut reader = Reader::default();
    let mut previous = Sample::default();
    let _history = crate::history::Listener::install(&tr, true);
    let _listener = crate::protection::Listener::install(&tr);
    let mut protection = crate::protection::Protection::default();
    let mut registered = (false, false);
    let mut unavailable = false;
    let mut last_wait = None;
    let mut retry_at = 0;
    let mut last_cycle = 0;
    let mut last_wake = 0;
    let mut grace = 0;
    let mut epoch = 0;
    let mut id = 0;
    let mut busy = None;
    let mut active_id = 0;
    let mut stalled = false;
    let mut fatal = false;
    let mut pulse = 0;
    let mut totals = 10000;
    let mut last_input = 0;
    let mut raw = 0;
    let mut observer_failed = false;
    let mut last_sample = None;
    let mut filtered = (0, 0);
    let mut peak = 0;
    while !tr.quit.load(Acquire) {
        let cycle_start = tr.now();
        let snapshot = platform::EPOCH.load(SeqCst);
        let cfg = tr.cfg.lock().unwrap().clone();
        let armed = cfg.enabled;
        let needed = (
            armed || platform::GATE.load(SeqCst) & LOCK != 0,
            armed && cfg.manual,
        );
        if needed != registered && tr.now() >= retry_at {
            if registered.0 {
                register(hwnd, false, registered.1);
            }
            if needed.0 && (hwnd.is_null() || !register(hwnd, true, needed.1)) {
                registered = (false, false);
                retry_at = tr.now() + 1000;
                tr.log(
                    "input_failed",
                    Sample::default(),
                    needed.1 as u64,
                    unsafe { GetLastError() }.into(),
                );
            } else {
                registered = needed;
                tr.log(
                    "input_registered",
                    Sample::default(),
                    needed.0 as u64,
                    needed.1 as u64,
                );
            }
        }
        // Do not continue autofocus on a degraded input subscription. A
        // successful retry starts a new visit with no inherited motion.
        let missing = armed && registered != needed;
        if unavailable != missing {
            unavailable = missing;
            platform::gate(UNAVAILABLE, missing);
        }
        let mut left_entry = false;
        let mut msg = MSG::default();
        for _ in 0..256 {
            unsafe {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_INPUT {
                    // Even a round trip between cursor samples can leave an
                    // off-monitor point in the input queue. Cancel immediately.
                    if !left_entry
                        && previous.mode == common::Mode::RestoreOnEntry
                        && (policy.pending.is_some() || busy.is_some())
                        && !crate::displays::still_on(msg.pt, previous.monitor)
                    {
                        platform::revoke_visit();
                        left_entry = true;
                        if policy.pending.is_some() {
                            tr.log("cancel", previous, id + 1, 0);
                        }
                        policy.leave();
                    }
                    protection.input(&msg, &cfg, &tr, &mut raw);
                }
                DispatchMessageW(&msg);
            }
        }
        let now = tr.now();
        let wake = crate::protection::WAKE.load(SeqCst);
        if wake != last_wake || now.saturating_sub(last_cycle) > 1800 {
            grace = now + 2000;
            tr.grace.store(grace, Relaxed);
            last_wake = wake;
        }
        last_cycle = now;
        if now >= totals {
            protection.counters(&tr);
            totals = now + 10000;
        }
        if now >= pulse {
            tr.log("pulse", previous, id, raw);
            if peak != 0 {
                tr.log("cycle_peak_ms", previous, id, peak);
                peak = 0;
            }
            pulse = now + 500;
            let lost = now >= grace
                && previous.blockers & (DESKTOP | SLEEP) == 0
                && tr.enabled()
                && now.saturating_sub(tr.obs_ms.load(Relaxed)) > 2000;
            if lost && !observer_failed {
                tr.simple("observer_stall");
            }
            observer_failed = lost;
        }
        if poll_worker(completed.try_recv(), &mut busy, &mut fatal) {
            platform::invalidate();
            tr.log("worker_disconnected", previous, active_id, 0);
        }
        if busy.is_none() {
            stalled = false;
        }
        if busy.is_some_and(|t| now.saturating_sub(t) > 1200) && !stalled {
            stalled = true;
            platform::invalidate();
            tr.log("worker_stall", previous, active_id, 0);
        }
        let read_start = tr.now();
        let mut f = reader.sample(&cfg, false);
        crate::history::sample(&mut f);
        protection.tick(&f, &cfg, &tr);
        if snapshot != f.epoch || snapshot != platform::EPOCH.load(SeqCst) {
            continue;
        }
        // Preserve the last real sample during a transient settings write.
        if armed && f.s.blockers & OFF != 0 {
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }
        let sampled = tr.now();
        let interval = sampled.saturating_sub(last_sample.unwrap_or(sampled));
        if armed {
            peak = peak.max(interval);
        }
        let gap = armed && interval > 110;
        last_sample = armed.then_some(sampled);
        if gap || !previous.same_visit(f.s) {
            f.begin_visit();
        }
        if gap || f.epoch != epoch {
            f.s.motion = false;
            epoch = f.epoch;
            if policy.pending.is_some() {
                tr.log("cancel", f.s, id + 1, f.epoch);
            }
            policy.reset();
            if !gap
                && previous.blockers & (LOCK | EXCLUDED) != 0
                && f.s.ready()
                && f.s.mode == common::Mode::Always
            {
                policy.resume();
            }
            if gap {
                tr.log("sample_gap", f.s, id, interval);
            } else {
                tr.simple("invalidate");
            }
        }
        let s = f.s;
        if tr.enabled() && filtered != (f.raw_target, f.filter_code) {
            filtered = (f.raw_target, f.filter_code);
            if f.raw_target != 0 && f.filter_code != 0 {
                tr.log("core_filtered", s, f.raw_target, f.filter_code);
            }
        }
        if sampled.saturating_sub(read_start) >= 4 && tr.enabled() {
            tr.log("slow_sample_ms", s, id, sampled - read_start);
            for (phase, us) in reader.timing.phases {
                if !phase.is_empty() {
                    tr.log(phase, s, id, us);
                }
            }
        }
        if let Some((at, budget)) = last_wait.take() {
            let overhead = cycle_start.saturating_sub(at).saturating_sub(budget);
            let pump = read_start.saturating_sub(cycle_start);
            if pump >= 4 && tr.enabled() {
                tr.log("core_pump_us", s, id, pump * 1000);
            }
            if overhead >= 8 && tr.enabled() {
                tr.log("core_wake_us", s, id, overhead * 1000)
            }
        }
        if s.monitor != previous.monitor || s.mode != previous.mode {
            tr.log("monitor", s, previous.monitor, 0);
        }
        if s != previous || raw != 0 || s.motion {
            if tr.enabled() {
                tr.log("sample", s, f.raw_target, raw);
            }
            raw = 0;
        }
        if s.motion {
            last_input = now;
        }
        if s.blockers != previous.blockers || s.fg != previous.fg {
            tr.log("state", s, id, 0);
        }
        let status = if unavailable {
            "Input unavailable · retrying"
        } else if fatal {
            "Activation stopped · restart required"
        } else if stalled {
            "Activation worker unresponsive"
        } else {
            s.status()
        };
        {
            let mut v = state.lock().unwrap();
            v.locked = s.blockers & LOCK != 0;
            tr.status_epoch.store(snapshot, Release);
            if v.status != status {
                v.status = status.into();
            }
        }
        let old = policy.pending;
        let step = policy.step(sampled, s);
        if old.is_some()
            && (step == Step::Arm || (step == Step::Try && previous.monitor != s.monitor))
        {
            tr.log("cancel", s, id + 1, 0);
        }
        match step {
            Step::Arm => {
                let kind = if s.mode == common::Mode::RestoreOnEntry {
                    "entry_armed"
                } else {
                    "armed"
                };
                tr.log(kind, s, id + 1, policy.pending.unwrap());
            }
            Step::Cancel => tr.log("cancel", s, id + 1, 0),
            Step::Try => {
                id += 1;
                if busy.is_some() || fatal {
                    tr.log("busy", s, id, active_id);
                } else {
                    // Enqueue the decision before the worker can publish its attempt.
                    tr.log("dispatch", s, id, now);
                    if send.try_send((f, cfg.clone(), id)).is_ok() {
                        busy = Some(now);
                        active_id = id;
                    } else {
                        fatal = true;
                        tr.log("send_failed", s, id, 0);
                        tr.log("worker_stall", s, id, 0);
                    }
                }
            }
            Step::Idle => {}
        }
        previous = s;
        let wait = if !registered.0 {
            120
        } else if policy.pending.is_some()
            || s.blockers & (CTRL | MANUAL | SWITCH) != 0
            || now - last_input < 300
        {
            8
        } else {
            30
        };
        let wait = policy
            .pending
            .map_or(wait, |due| wait.min(due.saturating_sub(tr.now()) as u32));
        last_wait = Some((tr.now(), u64::from(wait)));
        unsafe {
            MsgWaitForMultipleObjectsEx(0, null(), wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    protection.counters(&tr);
    if registered.0 {
        register(hwnd, false, registered.1);
    }
    unsafe {
        DestroyWindow(hwnd);
    }
    drop(send);
    // shutdown() bounds the outer join and marks the archive incomplete
    // if this worker is still inside Windows when the deadline expires.
    if let Err(panic) = worker.join() {
        std::panic::resume_unwind(panic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disconnect_is_terminal_even_with_a_pending_job() {
        let (tx, rx) = channel();
        let (mut busy, mut fatal) = (Some(1), false);
        assert!(!poll_worker(rx.try_recv(), &mut busy, &mut fatal));
        assert_eq!(busy, Some(1));
        drop(tx);
        assert!(poll_worker(rx.try_recv(), &mut busy, &mut fatal));
        assert!(fatal && busy.is_none());
        assert!(!poll_worker(rx.try_recv(), &mut busy, &mut fatal));
    }
    #[test]
    fn exit_orders_producers_or_marks_timeout() {
        let (tr, rx) = crate::trace::channel(&Settings::default(), 16);
        let producer = |kind| {
            let t = tr.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(35));
                t.simple(kind)
            })
        };
        shutdown(
            &tr,
            [
                producer("worker"),
                producer("observer"),
                producer("display"),
            ],
        );
        tr.simple("late");
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), 4);
        let (tx, wait) = channel::<()>();
        let blocked = std::thread::spawn(move || {
            let _ = wait.recv();
        });
        assert!(!drained([blocked], Duration::from_millis(15)));
        drop(tx);
    }
}
