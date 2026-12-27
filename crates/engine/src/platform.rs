//! HWND values never leave the process. RandomState is scoped to this run.
use crate::focus::*;
use common::Settings;
use std::{
    hash::{BuildHasher, RandomState},
    ptr::null_mut,
    sync::{
        LazyLock,
        atomic::{AtomicU16, AtomicU64, Ordering::*},
    },
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::Threading::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
pub static GATE: AtomicU16 = AtomicU16::new(0);
pub static EPOCH: AtomicU64 = AtomicU64::new(1);
// Only the sampling loop can revoke a job for an observed interruption.
// A return to the same HWND cannot revive the old job.
static VISIT: AtomicU64 = AtomicU64::new(1);
pub fn revoke_visit() {
    VISIT.fetch_add(1, SeqCst);
}
static HASH: LazyLock<RandomState> = LazyLock::new(RandomState::new);
#[derive(Default, Copy, Clone, PartialEq, Eq, Debug)]
pub struct Window {
    pub hwnd: usize,
    pub thread: u32,
    pub pid: u32,
}
impl Window {
    pub fn from(h: HWND) -> Self {
        let mut pid = 0;
        if h.is_null() {
            return Self::default();
        }
        let thread = unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if thread == 0 {
            return Self::default();
        }
        Self {
            hwnd: h as usize,
            thread,
            pid,
        }
    }
    pub fn id(self) -> u64 {
        if self.hwnd == 0 {
            0
        } else {
            HASH.hash_one((self.hwnd, self.thread, self.pid))
        }
    }
    pub fn raw(self) -> HWND {
        self.hwnd as HWND
    }
    // A style of zero is legal. Read the error immediately on the same thread.
    fn style(self) -> Option<u32> {
        unsafe {
            SetLastError(0);
            let style = GetWindowLongW(self.raw(), GWL_EXSTYLE) as u32;
            (style != 0 || GetLastError() == 0).then_some(style)
        }
    }
    // Allocation-free subset repeated immediately before the request.
    // Never call DWM while input queues are attached.
    fn basic_filter(self) -> u64 {
        let h = self.raw();
        unsafe {
            if self.hwnd == 0 {
                return 1;
            }
            if IsWindowVisible(h) == 0 {
                return 2;
            }
            if IsWindowEnabled(h) == 0 {
                return 3;
            }
            if IsIconic(h) != 0 {
                return 4;
            }
            if h == GetShellWindow() || h == GetDesktopWindow() {
                return 5;
            }
            let Some(ex) = self.style() else {
                return 6;
            };
            if ex & (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) != 0
                || (ex & WS_EX_TOOLWINDOW != 0 && ex & WS_EX_APPWINDOW == 0)
            {
                return 7;
            }
            0
        }
    }
    pub(crate) fn eligible(self) -> bool {
        self.filter() == 0
    }
    fn class_atom(self) -> u32 {
        unsafe { GetClassLongW(self.raw(), GCW_ATOM) }
    }
    fn ready_for_request(self, atom: u32) -> bool {
        atom != 0
            && self.class_atom() == atom
            && self.basic_filter() == 0
            && Window::from(self.raw()) == self
    }
    fn filter(self) -> u64 {
        if self.pid == unsafe { GetCurrentProcessId() } {
            return 1;
        }
        let code = self.basic_filter();
        if code != 0 {
            return code;
        }
        let h = self.raw();
        unsafe {
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                h,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                4,
            ) < 0
            {
                return 8;
            }
            if cloaked != 0 {
                return 9;
            }
            let mut class = [0u16; 128];
            let n = GetClassNameW(h, class.as_mut_ptr(), 128);
            if n == 0 {
                return 10;
            }
            if matches!(
                String::from_utf16_lossy(&class[..n as usize]).as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "Windows.UI.Core.CoreWindow"
                    | "XamlExplorerHostIslandWindow"
                    | "MultitaskingViewFrame"
                    | "TaskSwitcherWnd"
                    | "#32768"
                    | "tooltips_class32"
                    | "SysShadow"
                    | "DV2ControlHost"
                    | "TaskListThumbnailWnd"
            ) {
                11
            } else {
                0
            }
        }
    }
}
// Rare observer-only geometry checks. No class, bounds or cursor data is exported.
pub fn context(f: Frame) -> u64 {
    fn covers(w: Window) -> u64 {
        unsafe {
            let mut r = RECT::default();
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if w.hwnd == 0
                || GetWindowRect(w.raw(), &mut r) == 0
                || GetMonitorInfoW(MonitorFromWindow(w.raw(), MONITOR_DEFAULTTONULL), &mut info)
                    == 0
            {
                return 0;
            }
            let m = info.rcMonitor;
            if r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom {
                2
            } else {
                1
            }
        }
    }
    let mut r = RECT::default();
    let clip = unsafe {
        if GetClipCursor(&mut r) == 0 {
            0
        } else if r.left > GetSystemMetrics(SM_XVIRTUALSCREEN)
            || r.top > GetSystemMetrics(SM_YVIRTUALSCREEN)
            || r.right < GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN)
            || r.bottom < GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN)
        {
            2
        } else {
            1
        }
    };
    let top = |w: Window| {
        u64::from(
            w.hwnd != 0
                && unsafe { GetWindowLongW(w.raw(), GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0,
        )
    };
    covers(f.fg)
        | (covers(f.target) << 2)
        | (clip << 4)
        | (top(f.fg) << 6)
        | (top(f.target) << 7)
        | (top(f.hit) << 8)
}
pub fn foreground() -> Window {
    Window::from(unsafe { GetForegroundWindow() })
}
pub fn down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}
pub fn buttons() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
        .into_iter()
        .any(down)
}
pub(crate) fn gui(thread: u32) -> u16 {
    let mut g = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if thread == 0 || unsafe { GetGUIThreadInfo(thread, &mut g) } == 0 {
        return UNAVAILABLE;
    }
    let mut b = 0;
    if g.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0
        || !g.hwndMenuOwner.is_null()
    {
        b |= MENU
    }
    if g.flags & GUI_INMOVESIZE != 0 || !g.hwndMoveSize.is_null() {
        b |= MOVE
    }
    if !g.hwndCapture.is_null() {
        b |= CAPTURE
    }
    b
}
#[derive(Default)]
pub struct Reader {
    last: Option<(i32, i32)>,
    pub timing: Timings,
    cache: Option<(Window, u64, Instant, u16)>,
}
#[derive(Copy, Clone)]
pub struct Frame {
    pub s: Sample,
    pub target: Window,
    pub fg: Window,
    pub epoch: u64,
    visit: u64,
    sampled_at: std::time::Instant,
    pub raw_target: u64,
    pub filter_code: u64,
    pub hit: Window,
    pub saved: Option<crate::history::Saved>,
}
impl Frame {
    // A failed probe is still before any attachment or focus request. Only
    // the eligible hit from the original deadline may be considered instead.
    pub(crate) fn probe_fallback(&mut self) -> bool {
        let Some(entry) = &mut self.s.entry else {
            return false;
        };
        if self.saved.is_none()
            || entry.hover == 0
            || self.hit.id() != entry.hover
            || self.hit == self.target
            || self.hit == self.fg
        {
            return false;
        }
        entry.route = crate::history::Route::Probe;
        self.target = self.hit;
        self.s.target = entry.hover;
        self.saved = None;
        true
    }
    pub fn begin_visit(&mut self) {
        self.visit = VISIT.fetch_add(1, SeqCst) + 1;
    }
    fn current(self) -> bool {
        // Up to three 45 ms probes with a fallback. Never revive a job
        // after the sampling loop and worker have both been suspended.
        self.sampled_at.elapsed() <= std::time::Duration::from_millis(150)
            && GATE.load(SeqCst) == 0
            && EPOCH.load(SeqCst) == self.epoch
            && VISIT.load(SeqCst) == self.visit
            && self.saved.is_none_or(|w| w.current())
    }
}
impl Reader {
    pub fn sample(&mut self, cfg: &Settings, observer: bool) -> Frame {
        self.timing = Timings::default();
        let epoch = EPOCH.load(SeqCst);
        let mut b = GATE.load(SeqCst);
        let mut out = Frame {
            s: Sample {
                delay: cfg.delay_ms,
                ..Default::default()
            },
            target: Window::default(),
            fg: Window::default(),
            epoch,
            visit: VISIT.load(SeqCst),
            sampled_at: std::time::Instant::now(),
            raw_target: 0,
            filter_code: 0,
            hit: Window::default(),
            saved: None,
        };
        if !cfg.enabled {
            b |= OFF;
        }
        if b & (OFF | DESKTOP | SLEEP) != 0 {
            self.last = None;
            out.s.blockers = b;
            return out;
        }
        unsafe {
            let mut pt = POINT::default();
            if (if observer {
                GetPhysicalCursorPos(&mut pt)
            } else {
                GetCursorPos(&mut pt)
            }) == 0
            {
                self.last = None;
                out.s.blockers = b | DESKTOP;
                return out;
            }
            self.timing.mark(
                if observer {
                    "obs_cursor_us"
                } else {
                    "core_cursor_us"
                },
                out.sampled_at,
            );
            let display_at = Instant::now();
            let display = if observer {
                crate::displays::lookup(pt, cfg, true)
            } else {
                crate::displays::at(pt, cfg)
            };
            self.timing.mark(
                if observer {
                    "obs_display_us"
                } else {
                    "core_display_us"
                },
                display_at,
            );
            let input_at = Instant::now();
            let Some((monitor, mode)) = display else {
                self.last = None;
                out.s.blockers = b | DISPLAY;
                return out;
            };
            out.s.monitor = monitor;
            out.s.mode = mode;
            let point = (pt.x, pt.y);
            out.s.motion = self.last.replace(point).is_some_and(|p| point != p);
            if cfg.pause_ctrl && down(VK_LCONTROL) {
                b |= CTRL
            }
            if buttons() {
                b |= BUTTON
            }
            self.timing.mark(
                if observer {
                    "obs_input_us"
                } else {
                    "core_input_us"
                },
                input_at,
            );
            let at = Instant::now();
            out.fg = foreground();
            out.s.fg = out.fg.id();
            b |= gui(out.fg.thread);
            self.timing.mark(
                if observer {
                    "obs_gui_us"
                } else {
                    "core_gui_us"
                },
                at,
            );
            let at = Instant::now();
            let hit = if observer {
                WindowFromPhysicalPoint(pt)
            } else {
                WindowFromPoint(pt)
            };
            let root = if hit.is_null() {
                null_mut()
            } else {
                GetAncestor(hit, GA_ROOT)
            };
            let target = Window::from(root);
            #[cfg(test)]
            if !crate::lab::PAIR
                .get()
                .is_some_and(|p| p.contains(&target.pid) && p.contains(&out.fg.pid))
            {
                b |= UNAVAILABLE;
            }
            out.raw_target = target.id();
            out.hit = target;
            self.timing.mark(
                if observer {
                    "obs_hit_us"
                } else {
                    "core_hit_us"
                },
                at,
            );
            let at = Instant::now();
            out.filter_code = target.filter();
            if out.filter_code == 0 {
                out.target = target;
                out.s.target = target.id();
                if target.thread != out.fg.thread && gui(target.thread) != 0 {
                    b |= TARGET_MENU
                }
            }
            self.timing.mark(
                if observer {
                    "obs_filter_us"
                } else {
                    "core_filter_us"
                },
                at,
            );
            if !cfg.excluded.is_empty() && out.fg.hwnd != 0 {
                let at = Instant::now();
                let mask = match self.cache {
                    Some((w, g, t, m))
                        if w == out.fg && g == epoch && t.elapsed().as_millis() < 250 =>
                    {
                        m
                    }
                    _ => {
                        let m = match common::apps::identify(out.fg.hwnd) {
                            Some(a) if cfg.excluded.iter().any(|b| a.matches(b)) => EXCLUDED,
                            Some(_) => 0,
                            None => UNKNOWN_APP,
                        };
                        self.cache = Some((out.fg, epoch, at, m));
                        m
                    }
                };
                b |= mask;
                self.timing.mark(
                    if observer {
                        "obs_identity_us"
                    } else {
                        "core_identity_us"
                    },
                    at,
                );
            }
            if observer && foreground() != out.fg {
                b |= UNAVAILABLE
            }
            if out.fg.hwnd == 0 || out.fg.pid == GetCurrentProcessId() {
                b |= UNAVAILABLE
            }
        }
        out.s.blockers = b;
        out
    }
}
pub fn invalidate() {
    EPOCH.fetch_add(1, SeqCst);
}
pub fn gate(reason: u16, on: bool) {
    if on {
        GATE.fetch_or(reason, SeqCst);
    } else {
        GATE.fetch_and(!reason, SeqCst);
    }
    invalidate();
}
// Wall times include preemption. No heap or trace queue while links are active.
#[derive(Default)]
pub struct Timings {
    pub phases: [(&'static str, u64); 12],
    used: usize,
    pub rejection: Option<(&'static str, u32)>,
    pub change: Option<&'static str>,
    pub fallback_error: Option<u32>,
}
impl Timings {
    fn mark(&mut self, phase: &'static str, start: Instant) {
        self.phases[self.used] = (phase, start.elapsed().as_micros() as u64);
        self.used += 1;
    }
}
fn responsive(w: Window) -> Result<(), (&'static str, u32)> {
    unsafe {
        if IsHungAppWindow(w.raw()) != 0 {
            return Err(("hung", 0));
        }
        SetLastError(0);
        if SendMessageTimeoutW(
            w.raw(),
            WM_NULL,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            45,
            null_mut(),
        ) == 0
        {
            return Err(("wm_null", GetLastError()));
        }
    }
    Ok(())
}
struct Link(u32, u32);
impl Link {
    unsafe fn make(thread: u32) -> Option<Self> {
        let me = unsafe { GetCurrentThreadId() };
        if thread == me || unsafe { AttachThreadInput(me, thread, 1) } == 0 {
            None
        } else {
            Some(Self(me, thread))
        }
    }
    fn release(&mut self) -> bool {
        if self.1 == 0 {
            return true;
        }
        // One matching detach per successful attach. On failure the worker
        // retires. Do not retry a possibly expired or recycled thread ID.
        let to = std::mem::take(&mut self.1);
        unsafe { AttachThreadInput(self.0, to, 0) != 0 }
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        self.release();
    }
}
pub fn activate(
    job: &mut Frame,
    cfg: &Settings,
    times: &mut Timings,
    mut log: impl FnMut(&'static str, Sample),
) -> (&'static str, bool) {
    let fg = job.fg;
    if !job.current() {
        times.change = Some("stale_job");
        return ("changed", false);
    }
    for (side, w) in [("probe_source_us", fg), ("probe_target_us", job.target)] {
        let at = Instant::now();
        let result = responsive(w);
        times.mark(side, at);
        if let Err((reason, code)) = result {
            times.rejection = Some((
                match (w == fg, reason) {
                    (true, "hung") => "source_hung",
                    (false, "hung") => "target_hung",
                    (true, _) => "source_wm_null",
                    (false, _) => "target_wm_null",
                },
                code,
            ));
            if w == fg || !job.current() || !job.probe_fallback() {
                return ("unresponsive", false);
            }
            log("entry_probe_fallback", job.s);
            let at = Instant::now();
            let fallback = responsive(job.target);
            times.mark("probe_fallback_us", at);
            if let Err((_, code)) = fallback {
                times.fallback_error = Some(code);
                return ("unresponsive", false);
            }
        }
    }
    let frame = *job;
    let Frame { target, epoch, .. } = frame;
    let atom = target.class_atom();
    let at = Instant::now();
    let mut check = Reader::default().sample(cfg, false);
    crate::history::recheck(&mut check, frame);
    times.mark("recheck_us", at);
    if !frame.current()
        || !check.s.ready()
        || !frame.s.same_visit(check.s)
        || check.epoch != epoch
        || check.fg != fg
        || check.target != target
    {
        times.change = Some(if !frame.current() || check.epoch != epoch {
            "stale_recheck"
        } else if check.fg != fg {
            "source_changed"
        } else if check.target != target {
            "target_changed"
        } else {
            "visit_changed"
        });
        return ("changed", false);
    }
    if cfg.manual
        && (crate::protection::chord()
            || crate::protection::surface(fg) == crate::protection::Surface::Switcher)
    {
        times.change = Some("switch_recheck");
        return ("changed", false);
    }
    // No disk IO, IPC, logging or sleeps while foreign queues are linked.
    log("attempt", check.s);
    unsafe {
        if !frame.current() || buttons() || (cfg.pause_ctrl && down(VK_LCONTROL)) {
            times.change = Some("prelink_changed");
            return ("changed", false);
        }
        let at = Instant::now();
        let link_start = at;
        SetLastError(0);
        let source = Link::make(fg.thread);
        let code = GetLastError();
        times.mark("link_source_us", at);
        let Some(mut a) = source else {
            times.rejection = Some((
                if fg.thread == GetCurrentThreadId() {
                    "source_self"
                } else if fg.thread == target.thread {
                    "source_shared_thread"
                } else {
                    "source_attach_failed"
                },
                code,
            ));
            return ("attach_source", false);
        };
        let mut b = if target.thread == fg.thread {
            Link(0, 0)
        } else {
            let at = Instant::now();
            SetLastError(0);
            let link = Link::make(target.thread);
            let code = GetLastError();
            times.mark("link_target_us", at);
            let Some(link) = link else {
                times.rejection = Some(("target_attach_failed", code));
                let at = Instant::now();
                let detached = a.release();
                times.mark("unlink_source_us", at);
                times.mark("link_span_us", link_start);
                return if detached {
                    ("attach_target", false)
                } else {
                    ("detach_error", false)
                };
            };
            link
        };
        let at = Instant::now();
        let mut pt = POINT::default();
        let valid = frame.current()
            && foreground() == fg
            && GetCursorPos(&mut pt) != 0
            && crate::displays::still_on(pt, frame.s.monitor)
            && match frame.saved {
                Some(saved) => saved.matches(frame.s.monitor),
                None => Window::from(GetAncestor(WindowFromPoint(pt), GA_ROOT)) == target,
            }
            && gui(fg.thread) == 0
            && gui(target.thread) == 0
            && !buttons()
            && !(cfg.manual && crate::protection::chord())
            && !(cfg.pause_ctrl && down(VK_LCONTROL))
            && target.ready_for_request(atom)
            && frame.current();
        times.mark("validate_us", at);
        let at = Instant::now();
        let ok = valid && SetForegroundWindow(target.raw()) != 0;
        if valid {
            times.mark("foreground_us", at);
        }
        let at = Instant::now();
        let target_ok = b.release();
        if target.thread != fg.thread {
            times.mark("unlink_target_us", at);
        }
        let at = Instant::now();
        let source_ok = a.release();
        times.mark("unlink_source_us", at);
        times.mark("link_span_us", link_start);
        if !(target_ok && source_ok) {
            return ("detach_error", ok);
        }
        if valid {
            ("returned", ok)
        } else {
            times.change = Some("linked_recheck");
            ("changed", false)
        }
    }
}

#[cfg(test)]
mod controlled;

// No foreground requests or synthetic input. Only our own message-only window.
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc::channel,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn observed_interruption_revokes_even_identical_frame() {
        let mut f = Reader::default().sample(&Settings::default(), false);
        let old = f;
        assert!(old.current());
        revoke_visit();
        assert!(!old.current());
        f.begin_visit();
        assert!(!old.current());
        assert!(f.current());
        f.sampled_at -= Duration::from_secs(1);
        assert!(!f.current());
    }

    #[test]
    #[ignore = "Isolated epoch test. Run separately from other platform tests"]
    fn locks_revoke_dispatched_jobs() {
        for bit in [LOCK, MANUAL, SWITCH, SLEEP, OFF] {
            let mut frame = Reader::default().sample(&Settings::default(), false);
            frame.begin_visit();
            assert!(frame.current());
            gate(bit, true);
            assert!(!frame.current());
            gate(bit, false);
            assert!(!frame.current());
            let outcome = activate(
                &mut frame,
                &Settings::default(),
                &mut Timings::default(),
                |_, _| panic!("stale attempt"),
            );
            assert_eq!(outcome, ("changed", false));
        }
    }
    #[test]
    fn private_queue_probe() {
        let (tx, rx) = channel();
        let (pause, requested) = channel();
        let (ack, paused) = channel();
        let owner = thread::spawn(move || unsafe {
            let h = CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!h.is_null());
            tx.send(Window::from(h)).unwrap();
            loop {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&m);
                }
                match requested.try_recv() {
                    Ok(true) => {
                        ack.send(()).unwrap();
                        thread::sleep(Duration::from_millis(250));
                    }
                    Ok(false) | Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                    _ => thread::sleep(Duration::from_millis(1)),
                }
            }
            DestroyWindow(h);
        });
        let w = rx.recv().unwrap();
        thread::spawn(move || unsafe {
            PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
            // Compare only local queue proxies. Never record the values,
            // alter any state or infer what the user is typing.
            let modifiers = || {
                [VK_LCONTROL, VK_RCONTROL, VK_MENU, VK_SHIFT]
                    .map(|vk| GetKeyState(i32::from(vk)) < 0)
            };
            let mut differences = 0;
            for _ in 0..20 {
                responsive(w).unwrap();
                let before = modifiers();
                let mut link = Link::make(w.thread).unwrap();
                let during = modifiers();
                assert!(link.release());
                if before != during || before != modifiers() {
                    differences += 1;
                }
            }
            println!("Cycles with changed queue modifiers: {differences}");
            pause.send(true).unwrap();
            paused.recv().unwrap();
            let start = Instant::now();
            let reason = responsive(w).unwrap_err();
            let rejected = reason.0 == "wm_null";
            println!("Probe {reason:?}");
            println!(
                "20 checked link cycles. Non-pumping window rejected={rejected} in {:?}",
                start.elapsed()
            );
            assert!(rejected);
            pause.send(false).unwrap();
        })
        .join()
        .unwrap();
        owner.join().unwrap();
    }
}
