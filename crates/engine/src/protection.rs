//! Owned by the input loop. Only explicit switch gestures can arm protection.
//! No input payloads are retained or forwarded to diagnostics.
use super::{
    focus::*,
    platform::{self, Frame, Window},
    trace::Trace,
};
use common::{Settings, apps::class};
use std::sync::atomic::{AtomicU64, Ordering::*};
use windows_sys::Win32::UI::{
    Input::{KeyboardAndMouse::*, *},
    WindowsAndMessaging::*,
};

pub static WAKE: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Dwell {
    since: Option<u64>,
    last: u64,
}
impl Dwell {
    fn reached(&mut self, now: u64, over: bool, delay: u32) -> bool {
        if !over || now.saturating_sub(self.last) > 110 {
            self.since = None
        }
        self.last = now;
        over && now.saturating_sub(*self.since.get_or_insert(now)) >= u64::from(delay)
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Gesture {
    Alt,
    View,
    Taskbar,
    Shell,
}
struct Pending {
    gesture: Gesture,
    from: Window,
    until: u64,
}
#[derive(Default)]
pub struct Protection {
    current: Window,
    selected: Window,
    dwell: Dwell,
    pending: Option<Pending>,
    wake: u64,
    alt: bool,
    win: bool,
    packets: u64,
    makes: u64,
    recognized: u64,
    episode: u64,
    held: bool,
    escaping: bool,
    closed: u32,
    uncertain_until: u64,
    gone: Dwell,
    gone_fg: Window,
}
fn taskbar(c: &str) -> bool {
    matches!(
        c,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "TaskListThumbnailWnd"
    )
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Surface {
    App,
    Switcher,
    Panel,
    Other,
    Unknown,
}
fn classify(c: &str, shell: bool, top: bool) -> Surface {
    match c {
        "" => Surface::Unknown,
        "MultitaskingViewFrame" | "TaskSwitcherWnd" => Surface::Switcher,
        "XamlExplorerHostIslandWindow" | "ForegroundStaging" if shell && top => Surface::Switcher,
        "NotifyIconOverflowWindow"
        | "TopLevelWindowForOverflowXamlIsland"
        | "#32768"
        | "Progman"
        | "WorkerW"
        | "DV2ControlHost"
        | "SysShadow"
        | "tooltips_class32"
        | "ForegroundStaging"
        | "XamlExplorerHostIslandWindow" => Surface::Other,
        "Windows.UI.Core.CoreWindow" | "Windows.UI.Composition.DesktopWindowContentBridge"
            if shell =>
        {
            Surface::Other
        }
        _ if taskbar(c) => Surface::Panel,
        _ => Surface::App,
    }
}
pub fn surface(w: Window) -> Surface {
    if w.hwnd == 0 {
        return Surface::Unknown;
    }
    let c = class(w.hwnd);
    let shell = matches!(
        c.as_str(),
        "ForegroundStaging"
            | "XamlExplorerHostIslandWindow"
            | "Windows.UI.Core.CoreWindow"
            | "Windows.UI.Composition.DesktopWindowContentBridge"
    ) && Window::from(unsafe { GetShellWindow() }).pid == w.pid;
    classify(
        &c,
        shell,
        shell && unsafe { GetWindowLongW(w.raw(), GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0,
    )
}
pub fn chord() -> bool {
    platform::down(VK_TAB)
        && (platform::down(VK_LWIN)
            || platform::down(VK_RWIN)
            || (platform::down(VK_MENU) && !platform::down(VK_RMENU)))
}
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::{Foundation::HWND, UI::Accessibility::*};
// WinEvent delivery can trail the completed selection. Compare the OS
// event time, not the callback time, including around 32-bit rollover.
static SEEN: AtomicU64 = AtomicU64::new(0);
fn recent(event: u64, closed: u32, now: u32) -> bool {
    event != 0
        && now.wrapping_sub(event as u32) <= 500
        && (event as u32).wrapping_sub(closed) as i32 > 0
}
unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    _: u32,
    h: HWND,
    _: i32,
    _: i32,
    _: u32,
    time: u32,
) {
    let w = Window::from(h);
    crate::history::on_foreground(w, time);
    if surface(w) == Surface::Switcher {
        SEEN.store((1 << 32) | u64::from(time), SeqCst);
    }
}
pub struct Listener(HWINEVENTHOOK);
impl Listener {
    pub fn install(tr: &Trace) -> Self {
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                std::ptr::null_mut(),
                Some(changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        crate::history::foreground_listener(!hook.is_null());
        if hook.is_null() {
            tr.simple("foreground_listener_failed");
        }
        Self(hook)
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        crate::history::foreground_listener(false);
        if !self.0.is_null() {
            unsafe {
                UnhookWinEvent(self.0);
            }
        }
    }
}
fn gate(bit: u16, on: bool) {
    if (platform::GATE.load(SeqCst) & bit != 0) != on {
        platform::gate(bit, on)
    }
}
fn other(clicked: Window, current: Window) -> bool {
    clicked.hwnd != 0 && current.hwnd != 0 && clicked != current
}
// A failed visibility/identity check is not sufficient evidence that the
// user's selection ended. In particular a shell transition can hide a window
// briefly while it remains the foreground.
fn selection_valid(selected: Window) -> bool {
    selected.hwnd != 0
        && Window::from(selected.raw()) == selected
        && unsafe { IsIconic(selected.raw()) == 0 && IsWindowVisible(selected.raw()) != 0 }
}
impl Protection {
    pub fn counters(&mut self, tr: &Trace) {
        if self.packets > 0 {
            tr.log(
                "input_totals",
                Sample::default(),
                std::mem::take(&mut self.packets),
                std::mem::take(&mut self.makes) << 32 | std::mem::take(&mut self.recognized),
            );
        }
    }
    fn clear(&mut self, tr: &Trace, reason: &'static str) {
        if self.selected.hwnd != 0 {
            tr.log(reason, Sample::default(), self.selected.id(), 0);
            self.selected = Window::default();
            self.dwell = Dwell::default();
            self.gone = Dwell::default();
            self.gone_fg = Window::default();
            gate(MANUAL, false)
        }
    }
    fn end_pending(&mut self, tr: &Trace, reason: &'static str) {
        if self.pending.is_some() {
            self.closed = unsafe { GetTickCount64() } as u32;
            tr.log(
                reason,
                Sample::default(),
                self.episode,
                platform::EPOCH.load(SeqCst),
            );
        }
        self.escaping = false;
        self.uncertain_until = 0;
        self.pending = None;
    }
    fn cancel(&mut self, tr: &Trace, reason: &'static str) {
        self.end_pending(tr, reason);
        gate(SWITCH, false);
    }
    fn start(&mut self, gesture: Gesture, until: u64, tr: &Trace, source: &'static str) {
        // A new explicit gesture supersedes a prior Escape or input gap.
        self.escaping = false;
        self.uncertain_until = 0;
        if self.pending.is_none() {
            self.episode += 1;
            self.dwell = Dwell::default();
        }
        tr.log(
            source,
            Sample {
                fg: self.current.id(),
                ..Default::default()
            },
            self.episode,
            0,
        );
        gate(SWITCH, true);
        tr.log(
            "switch_on",
            Sample {
                fg: self.current.id(),
                blockers: platform::GATE.load(SeqCst),
                ..Default::default()
            },
            self.episode,
            platform::EPOCH.load(SeqCst),
        );
        self.pending = Some(Pending {
            gesture,
            from: self.current,
            until,
        });
    }
    fn decode(&mut self, k: RAWKEYBOARD, now: u64, tr: &Trace, modifiers: (bool, bool, bool)) {
        let (alt, win, right_alt) = modifiers;
        self.packets += 1;

        let pressed = k.Flags as u32 & RI_KEY_BREAK == 0;
        if k.VKey == VK_TAB && pressed {
            self.makes += 1;
        }
        match k.VKey {
            VK_MENU | VK_LMENU | VK_RMENU => {
                self.alt = pressed;
                if !pressed
                    && let Some(p) = &mut self.pending
                    && p.gesture == Gesture::Alt
                {
                    p.until = now + 450
                }
            }
            VK_LWIN | VK_RWIN => self.win = pressed,
            VK_TAB if pressed && (self.win || win) => {
                self.recognized += 1;
                self.start(Gesture::View, now + 1500, tr, "intent_raw")
            }
            VK_TAB if pressed && !right_alt && (self.alt || alt) => {
                self.recognized += 1;
                self.start(Gesture::Alt, now + 1500, tr, "intent_raw")
            }
            VK_ESCAPE if pressed && self.pending.is_some() => {
                tr.log("switch_escape", Default::default(), self.episode, 0);
                self.end_pending(tr, "switch_cancel");
                // Keep SWITCH blocked while the old switcher is still visible.
                self.escaping = true;
            }
            _ => {}
        }
    }
    fn input_gap(&mut self, now: u64, tr: &Trace) {
        // Block before discarding the pending gesture. A worker must never
        // see an unblocked interval while the input stream is uncertain.
        gate(SWITCH, true);
        platform::invalidate();
        if self.pending.is_some() {
            tr.log(
                "switch_reset",
                Default::default(),
                self.episode,
                platform::EPOCH.load(SeqCst),
            );
        }
        self.pending = None;
        self.escaping = false;
        self.alt = false;
        self.win = false;
        self.held = false;
        SEEN.store(0, SeqCst);
        self.closed = unsafe { GetTickCount64() } as u32;
        // A missing packet may have carried a new switch gesture. Keep
        // activation blocked while the foreground/switcher can settle.
        self.uncertain_until = now.saturating_add(500);
    }
    pub fn input(&mut self, msg: &MSG, cfg: &Settings, tr: &Trace, mouse_packets: &mut u64) {
        let mut data = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let now = tr.now();
        let manual = cfg.enabled && cfg.manual;
        unsafe {
            let read = GetRawInputData(
                msg.lParam as _,
                RID_INPUT,
                (&mut data as *mut RAWINPUT).cast(),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
            if read == u32::MAX
                || (read as usize) < size_of::<RAWINPUTHEADER>()
                || data.header.dwSize > read
                || (data.header.dwType == RIM_TYPEKEYBOARD
                    && (read as usize)
                        < std::mem::offset_of!(RAWINPUT, data) + size_of::<RAWKEYBOARD>())
                || (data.header.dwType == RIM_TYPEMOUSE
                    && (read as usize)
                        < std::mem::offset_of!(RAWINPUT, data) + size_of::<RAWMOUSE>())
            {
                tr.simple("input_failed");
                self.input_gap(now, tr);
                return;
            }
            if data.header.dwType == RIM_TYPEKEYBOARD && manual {
                let k = data.data.keyboard;
                let tab = k.VKey == VK_TAB;
                self.decode(
                    k,
                    now,
                    tr,
                    (
                        tab && platform::down(VK_MENU),
                        tab && (platform::down(VK_LWIN) || platform::down(VK_RWIN)),
                        tab && platform::down(VK_RMENU),
                    ),
                );
            }
            if data.header.dwType != RIM_TYPEMOUSE {
                return;
            }
            *mouse_packets += 1;
            let flags = data.data.mouse.Anonymous.Anonymous.usButtonFlags as u32;
            if flags
                & (RI_MOUSE_LEFT_BUTTON_DOWN
                    | RI_MOUSE_RIGHT_BUTTON_DOWN
                    | RI_MOUSE_MIDDLE_BUTTON_DOWN
                    | RI_MOUSE_BUTTON_4_DOWN
                    | RI_MOUSE_BUTTON_5_DOWN)
                == 0
            {
                return;
            }
            let hit = Window::from(GetAncestor(WindowFromPoint(msg.pt), GA_ROOT));
            match surface(hit) {
                Surface::Panel => {
                    if manual && flags & RI_MOUSE_LEFT_BUTTON_DOWN != 0 {
                        self.start(Gesture::Taskbar, now + 650, tr, "intent_panel")
                    }
                    return;
                }
                Surface::Switcher => {
                    if manual && self.pending.is_none() {
                        self.start(Gesture::Shell, now + 500, tr, "intent_shell")
                    }
                    return;
                }
                Surface::Other | Surface::Unknown => return,
                Surface::App => self.cancel(tr, "switch_click"),
            }
            if other(hit, self.current) && platform::GATE.fetch_and(!LOCK, SeqCst) & LOCK != 0 {
                platform::invalidate();
                tr.simple("lock_click");
            }
            if other(hit, self.selected) {
                self.clear(tr, "manual_click")
            }
        }
    }
    fn advance(
        &mut self,
        f: &Frame,
        cfg: &Settings,
        tr: &Trace,
        now: u64,
        evidence: (Surface, bool, bool),
    ) {
        let (kind, pressed, seen) = evidence;
        let fg = f.fg;
        // An event delivered after Escape can describe the old switch UI.
        // Without a live surface or chord it only corroborates a changed foreground.
        let seen = seen && other(fg, self.current);
        let edge = pressed && !self.held;
        self.held = pressed;
        if self.escaping && self.pending.is_none() {
            if !pressed && kind != Surface::Switcher {
                self.escaping = false;
                gate(SWITCH, false);
            }
            return;
        }
        if self.uncertain_until != 0 && self.pending.is_none() {
            if now < self.uncertain_until || pressed || kind == Surface::Switcher {
                return;
            }
            self.uncertain_until = 0;
            gate(SWITCH, false);
        }
        if self.pending.is_none() && (edge || seen || kind == Surface::Switcher) {
            self.start(
                Gesture::Shell,
                now + 500,
                tr,
                if edge {
                    "intent_async"
                } else if seen {
                    "intent_event"
                } else {
                    "intent_shell"
                },
            );
        }
        let Some(p) = &mut self.pending else { return };
        if kind == Surface::Switcher
            || pressed
            || (p.gesture == Gesture::Alt && platform::down(VK_MENU))
        {
            p.until = now + 500;
            return;
        }
        if self.escaping {
            self.cancel(tr, "switch_cancel");
            return;
        }
        if now > p.until {
            self.cancel(tr, "switch_timeout");
            return;
        }
        if kind == Surface::Other && p.gesture == Gesture::Taskbar {
            self.cancel(tr, "switch_aux");
            return;
        }
        if kind != Surface::App || !other(fg, p.from) {
            return;
        }
        self.selected = fg;
        self.dwell = Dwell::default();
        gate(MANUAL, true);
        tr.log(
            "manual_start",
            Sample {
                blockers: platform::GATE.load(SeqCst),
                ..f.s
            },
            fg.id(),
            cfg.resume_ms.into(),
        );
        self.cancel(tr, "switch_selected");
    }
    fn gone_ready(&mut self, now: u64, fg: Window, reliable: bool) -> bool {
        if self.gone_fg != fg {
            self.gone = Dwell::default();
            self.gone_fg = fg;
        }
        self.gone
            .reached(now, fg.hwnd != 0 && fg != self.selected && reliable, 500)
    }
    pub fn tick(&mut self, f: &Frame, cfg: &Settings, tr: &Trace) {
        let now = tr.now();
        let wake = WAKE.load(SeqCst);
        let fg = if !cfg.enabled && platform::GATE.load(SeqCst) & LOCK != 0 {
            platform::foreground()
        } else {
            f.fg
        };
        if self.wake != wake || !cfg.enabled || !cfg.manual {
            self.wake = wake;
            self.cancel(tr, "switch_reset");
            self.held = false;
            self.escaping = false;
            SEEN.store(0, SeqCst);
            self.closed = unsafe { GetTickCount64() } as u32;
            self.clear(tr, "manual_reset");
            self.alt = false;
            self.win = false;
        } else {
            let stamp = SEEN.swap(0, SeqCst);
            let clock = unsafe { GetTickCount64() } as u32;
            let seen = recent(
                stamp,
                if self.closed == 0 {
                    clock.wrapping_sub(501)
                } else {
                    self.closed
                },
                clock,
            );
            if stamp != 0 && !seen {
                tr.simple("switch_stale_event");
            }
            self.advance(f, cfg, tr, now, (surface(fg), chord(), seen));
            if self.selected.hwnd != 0 {
                let valid = selection_valid(self.selected);
                if !valid {
                    // Visibility and identity can transiently disagree just
                    // after a shell selection. Keep the guard until a
                    // different, known foreground has settled.
                    self.dwell = Dwell::default();
                    if self.gone_ready(
                        now,
                        fg,
                        surface(fg) == Surface::App
                            && self.pending.is_none()
                            && f.s.blockers & (UNAVAILABLE | DESKTOP | DISPLAY | SLEEP) == 0,
                    ) {
                        self.clear(tr, "manual_gone");
                    }
                } else {
                    self.gone = Dwell::default();
                    self.gone_fg = Window::default();
                    if self.dwell.reached(
                        now,
                        f.hit == self.selected
                            && self.pending.is_none()
                            && f.s.blockers
                                & (BUTTON
                                    | CAPTURE
                                    | MOVE
                                    | MENU
                                    | TARGET_MENU
                                    | DESKTOP
                                    | DISPLAY
                                    | SLEEP
                                    | UNAVAILABLE)
                                == 0,
                        cfg.resume_ms,
                    ) {
                        self.clear(tr, "manual_dwell")
                    }
                }
            }
        }
        if fg.hwnd != 0 && self.pending.is_none() {
            self.current = fg
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_event_and_shell_controls() {
        assert!(!recent(112, 114, 116));
        assert!(!recent(114, 114, 116));
        assert!(recent(118, 114, 119));
        assert!(recent((1 << 32) | 2, u32::MAX - 5, 4));
        assert_eq!(
            classify("Windows.UI.Core.CoreWindow", false, true),
            Surface::App
        );
        assert_eq!(classify("ordinary", true, true), Surface::App);
        for c in [
            "NotifyIconOverflowWindow",
            "TopLevelWindowForOverflowXamlIsland",
            "#32768",
        ] {
            assert_eq!(classify(c, true, true), Surface::Other)
        }
    }
    #[test]
    fn resume_bounds() {
        for delay in [100u32, 200, 500] {
            let mut d = Dwell::default();
            let end = delay as u64;
            for t in 0..end - 1 {
                assert!(!d.reached(t, true, delay))
            }
            assert!(!d.reached(end - 1, false, delay));
            for t in end..2 * end {
                assert!(!d.reached(t, true, delay))
            }
            assert!(d.reached(2 * end, true, delay));
        }
    }
    #[test]
    #[ignore = "Uses process-wide barriers. Run separately"]
    fn switch_pipeline() {
        let cfg = Settings::default();
        let (log, _rx) = crate::trace::channel(&cfg, 64);
        let mut decoder = Protection::default();
        let key = |v| RAWKEYBOARD {
            VKey: v,
            ..Default::default()
        };
        decoder.decode(key(VK_MENU), 1, &log, (false, false, false));
        assert!(decoder.pending.is_none());
        decoder.decode(key(VK_TAB), 2, &log, (true, false, true));
        assert!(decoder.pending.is_none());
        decoder.decode(key(VK_TAB), 3, &log, (false, false, false));
        assert!(decoder.pending.is_some());
        decoder.cancel(&log, "switch_reset");
        decoder.decode(key(VK_LWIN), 4, &log, (false, false, false));
        decoder.decode(key(VK_TAB), 5, &log, (false, false, false));
        assert!(decoder.pending.is_some());
        decoder.cancel(&log, "switch_reset");
        let mut cfg = Settings {
            enabled: true,
            ..Default::default()
        };
        for mode in [common::Mode::Always, common::Mode::RestoreOnEntry] {
            for source in 0..3 {
                cfg.full_trace = source != 1;
                let (tr, _rx) = crate::trace::channel(&cfg, 64);
                let mut frame = platform::Reader::default().sample(&Settings::default(), false);
                let window = |hwnd| Window {
                    hwnd,
                    ..Default::default()
                };
                let mut p = Protection {
                    current: window(9),
                    ..Default::default()
                };
                let mut policy = Policy::default();
                frame.s = Sample {
                    monitor: 1,
                    mode,
                    fg: window(9).id(),
                    target: window(5).id(),
                    delay: 100,
                    motion: true,
                    ..Default::default()
                };
                policy.step(0, frame.s);
                frame.s.monitor = 2;
                assert_eq!(policy.step(1, frame.s), Step::Arm);
                frame.hit = window(9);
                frame.s.target = frame.hit.id();
                let mut step = |t, fg, kind, pressed, seen| {
                    frame.fg = window(fg);
                    frame.s.fg = frame.fg.id();
                    p.advance(&frame, &cfg, &tr, t, (kind, pressed, seen));
                    frame.s.blockers = platform::GATE.load(SeqCst);
                    assert_ne!(policy.step(t, frame.s), Step::Try);
                    frame.s.blockers
                };
                assert_eq!(step(2, 9, Surface::App, false, true), 0);
                if source != 2 {
                    let stage = classify("ForegroundStaging", true, true);
                    assert_eq!(
                        step(
                            50,
                            10,
                            if source == 0 { stage } else { Surface::App },
                            source == 1,
                            false
                        ),
                        SWITCH
                    );
                    assert_eq!(
                        step(
                            180,
                            11,
                            classify("XamlExplorerHostIslandWindow", true, true),
                            false,
                            false
                        ),
                        SWITCH
                    );
                }
                assert_eq!(step(200, 5, Surface::App, false, source == 2), MANUAL);
                for t in (210..=1210).step_by(10) {
                    assert_eq!(step(t, 5, Surface::App, false, false), MANUAL)
                }
                assert_eq!(p.selected, window(5));
                assert!(p.dwell.since.is_none());
                p.clear(&tr, "manual_reset");
            }
        }
    }
    #[test]
    fn continuous_exposed_hit_required() {
        let mut d = Dwell::default();
        for (t, hit) in [
            (0, true),
            (99, true),
            (100, false),
            (120, true),
            (220, true),
            (319, true),
            (440, true),
            (540, true),
        ] {
            assert!(!d.reached(t, hit, 200))
        }
        assert!(d.reached(640, true, 200));
    }
    #[test]
    #[ignore = "Own visible, non-activating windows. Run separately"]
    fn overlap_and_resume() {
        use windows_sys::{Win32::Foundation::POINT, w};
        let cfg = Settings {
            enabled: true,
            ..Default::default()
        };
        let (tr, _) = crate::trace::channel(&cfg, 32);
        let mut p = Protection::default();
        unsafe {
            let fg = GetForegroundWindow();
            let create = || {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    w!("BUTTON"),
                    std::ptr::null(),
                    WS_POPUP,
                    25,
                    25,
                    120,
                    80,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            let a = create();
            let b = create();
            assert!(!a.is_null() && !b.is_null());
            ShowWindow(a, SW_SHOWNOACTIVATE);
            let pt = POINT { x: 70, y: 50 };
            assert_eq!(WindowFromPoint(pt), a);
            let mut frame = platform::Reader::default().sample(&cfg, false);
            frame.fg = Window::from(a);
            frame.hit = frame.fg;
            frame.s.fg = frame.fg.id();
            frame.s.blockers = 0;
            p.current = Window::from(b);
            p.start(Gesture::Taskbar, tr.now() + 650, &tr, "intent_panel");
            p.tick(&frame, &cfg, &tr);
            assert_eq!(p.selected, frame.fg);
            ShowWindow(b, SW_SHOWNOACTIVATE);
            assert_eq!(WindowFromPoint(pt), b);
            assert_eq!(WindowFromPhysicalPoint(pt), b);
            frame.hit = Window::from(b);
            p.tick(&frame, &cfg, &tr);
            assert!(p.dwell.since.is_none());
            p.start(Gesture::View, tr.now() + 500, &tr, "intent_raw");
            frame.fg = frame.hit;
            frame.s.fg = frame.fg.id();
            p.tick(&frame, &cfg, &tr);
            assert_eq!(p.selected, Window::from(b));
            gate(LOCK, true);
            gate(SLEEP, true);
            WAKE.fetch_add(1, SeqCst);
            gate(SLEEP, false);
            p.tick(&frame, &cfg, &tr);
            assert_eq!(p.selected, Window::default());
            assert_eq!(platform::GATE.load(SeqCst), LOCK);
            gate(LOCK, false);
            DestroyWindow(b);
            DestroyWindow(a);
            assert_eq!(GetForegroundWindow(), fg);
        }
    }
    #[test]
    fn transient_gone_cannot_drop_manual_protection() {
        let w = |hwnd| Window {
            hwnd,
            thread: 1,
            pid: 2,
        };
        let mut p = Protection {
            selected: w(1),
            ..Default::default()
        };
        // The old branch cleared immediately on the first invalid sample.
        assert!(!p.gone_ready(0, w(1), true));
        assert!(!p.gone_ready(100, w(2), true));
        assert!(!p.gone_ready(200, w(2), false));
        for t in (210..710).step_by(10) {
            assert!(!p.gone_ready(t, w(2), true));
        }
        assert!(p.gone_ready(710, w(2), true));
        // A different foreground or a sampling gap restarts the interval.
        assert!(!p.gone_ready(720, w(3), true));
        assert!(!p.gone_ready(900, w(3), true));
        assert_eq!(p.selected, w(1));
    }
    #[test]
    #[ignore = "Creates a private nonactivating window. Run alone"]
    fn native_transient_visibility() {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::w;
        unsafe {
            let h: HWND = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                std::ptr::null(),
                WS_OVERLAPPEDWINDOW,
                25,
                25,
                120,
                80,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!h.is_null());
            let selected = Window::from(h);
            assert!(!selection_valid(selected));
            ShowWindow(h, SW_SHOWNOACTIVATE);
            assert!(selection_valid(selected));
            ShowWindow(h, SW_HIDE);
            assert!(!selection_valid(selected));
            // The old branch would clear here. The new state retains the
            // selection while the same foreground is temporarily hidden.
            let mut p = Protection {
                selected,
                ..Default::default()
            };
            for t in (0..1000).step_by(10) {
                assert!(!p.gone_ready(t, selected, true));
            }
            ShowWindow(h, SW_SHOWNOACTIVATE);
            assert!(selection_valid(selected));
            ShowWindow(h, SW_SHOWMINNOACTIVE);
            assert!(!selection_valid(selected));
            DestroyWindow(h);
            assert!(!selection_valid(selected));
        }
    }
    #[test]
    fn click_needs_distinct_known_window() {
        let a = Window {
            hwnd: 10,
            ..Default::default()
        };
        assert!(!other(a, a));
        assert!(!other(Window::default(), a));
        assert!(other(Window { hwnd: 20, ..a }, a));
    }
}

// Controlled regression scenarios. No input is injected and no external
// window is activated. Run alone because protection gates are process-wide.
#[cfg(test)]
mod regression_021 {
    use super::*;
    fn window(hwnd: usize) -> Window {
        Window {
            hwnd,
            thread: 1,
            pid: 2,
        }
    }
    fn frame(fg: Window) -> Frame {
        let mut f = platform::Reader::default().sample(&Settings::default(), false);
        f.fg = fg;
        f.s = Sample {
            fg: fg.id(),
            ..Default::default()
        };
        f
    }
    #[test]
    #[ignore = "Uses process-wide protection gates. Run alone"]
    fn failed_auto_then_manual_same_target() {
        let cfg = Settings {
            enabled: true,
            ..Default::default()
        };
        let (tr, _) = crate::trace::channel(&cfg, 64);
        let mut p = Protection {
            current: window(1),
            ..Default::default()
        };
        p.start(Gesture::Taskbar, 1000, &tr, "intent_panel");
        // A failed automatic attempt cannot claim the new foreground.
        p.advance(
            &frame(window(2)),
            &cfg,
            &tr,
            20,
            (Surface::App, false, false),
        );
        let selected = p.selected;
        p.clear(&tr, "manual_reset");
        p.cancel(&tr, "switch_reset");
        assert_eq!(selected, window(2));
    }
    #[test]
    #[ignore = "Uses process-wide protection gates. Run alone"]
    fn escape_then_taskbar_selection() {
        let cfg = Settings {
            enabled: true,
            ..Default::default()
        };
        let (tr, _) = crate::trace::channel(&cfg, 64);
        let mut p = Protection {
            current: window(1),
            ..Default::default()
        };
        p.start(Gesture::View, 1000, &tr, "intent_raw");
        p.decode(
            RAWKEYBOARD {
                VKey: VK_ESCAPE,
                ..Default::default()
            },
            10,
            &tr,
            (false, false, false),
        );
        assert_ne!(platform::GATE.load(SeqCst) & SWITCH, 0);
        p.start(Gesture::Taskbar, 1000, &tr, "intent_panel");
        p.advance(
            &frame(window(2)),
            &cfg,
            &tr,
            20,
            (Surface::App, false, false),
        );
        let selected = p.selected;
        p.clear(&tr, "manual_reset");
        p.cancel(&tr, "switch_reset");
        assert_eq!(selected, window(2));
    }
    #[test]
    #[ignore = "Creates a private nonactivating window and uses process-wide gates"]
    fn hidden_selection_keeps_protection() {
        use windows_sys::w;
        let cfg = Settings {
            enabled: true,
            ..Default::default()
        };
        let (tr, _) = crate::trace::channel(&cfg, 64);
        unsafe {
            let h = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                std::ptr::null(),
                WS_POPUP,
                25,
                25,
                100,
                80,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!h.is_null());
            let selected = Window::from(h);
            ShowWindow(h, SW_SHOWNOACTIVATE);
            ShowWindow(h, SW_HIDE);
            let mut p = Protection {
                selected,
                current: selected,
                ..Default::default()
            };
            gate(MANUAL, true);
            p.tick(&frame(selected), &cfg, &tr);
            let retained = p.selected == selected;
            p.clear(&tr, "manual_reset");
            p.cancel(&tr, "switch_reset");
            DestroyWindow(h);
            assert!(retained);
        }
    }
    #[test]
    #[ignore = "Uses process-wide protection gates. Run alone"]
    fn raw_read_failure_revokes_pending() {
        let cfg = Settings {
            enabled: true,
            ..Default::default()
        };
        let (tr, _) = crate::trace::channel(&cfg, 64);
        let mut p = Protection {
            current: window(1),
            ..Default::default()
        };
        p.start(Gesture::Taskbar, 1000, &tr, "intent_panel");
        let epoch = platform::EPOCH.load(SeqCst);
        p.input(&MSG::default(), &cfg, &tr, &mut 0);
        let canceled = p.pending.is_none();
        let revoked = platform::EPOCH.load(SeqCst) != epoch;
        let blocked = platform::GATE.load(SeqCst) & SWITCH != 0;
        p.cancel(&tr, "switch_reset");
        assert!(canceled && revoked && blocked);
    }
}
