//! Per-reader foreground history. WinEvent callbacks run on the installing
//! thread. Never hold the book across a Win32 call (callbacks can reenter).
use crate::{
    displays,
    focus::*,
    platform::{self, Frame, Window},
    protection::{Surface, surface},
    trace::Trace,
};
use common::Mode;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::atomic::{AtomicU64, Ordering::SeqCst},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::SystemInformation::GetTickCount64,
    UI::{Accessibility::*, Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Restore,
    Empty,
    Closed,
    Reused,
    Minimized,
    Unavailable,
    Moved,
    Hung,
    Untracked,
    Probe,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub route: Route,
    pub saved: u64,
    pub hover: u64,
}

#[derive(Clone, Copy)]
pub struct Saved {
    window: Window,
    class: u32,
    generation: u64,
    slot: usize,
}
// Only the core publishes tokens. A snapshot can be revoked independently
// of every other monitor, including while a worker holds a copied Frame.
const CAPACITY: usize = 128;
const NO_SLOT: usize = CAPACITY;
static TOKENS: [AtomicU64; CAPACITY] = [const { AtomicU64::new(0) }; CAPACITY];
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

impl Saved {
    pub fn current(self) -> bool {
        self.slot < CAPACITY
            && self.generation != 0
            && TOKENS[self.slot].load(SeqCst) == self.generation
    }
    // Also used for the last, allocation-free check while queues are linked.
    pub fn matches(self, monitor: u64) -> bool {
        let w = self.window;
        self.current()
            && Window::from(w.raw()) == w
            && displays::of_window(w.raw()) == Some(monitor)
            && unsafe {
                GetClassLongW(w.raw(), GCW_ATOM) == self.class
                    && IsIconic(w.raw()) == 0
                    && IsWindowVisible(w.raw()) != 0
                    && IsWindowEnabled(w.raw()) != 0
            }
    }
    fn inspect(self, monitor: u64) -> Route {
        let w = self.window;
        let now = Window::from(w.raw());
        if now.hwnd == 0 {
            return Route::Closed;
        }
        if now != w || unsafe { GetClassLongW(w.raw(), GCW_ATOM) } != self.class {
            return Route::Reused;
        }
        if unsafe { IsIconic(w.raw()) } != 0 {
            return Route::Minimized;
        }
        if !w.eligible() || surface(w) != Surface::App {
            return Route::Unavailable;
        }
        match displays::of_window(w.raw()) {
            None => Route::Unavailable,
            Some(m) if m != monitor => Route::Moved,
            _ if unsafe { IsHungAppWindow(w.raw()) } != 0 => Route::Hung,
            _ => Route::Restore,
        }
    }
}
#[derive(Clone, Copy)]
struct Slot {
    monitor: u64,
    saved: Saved,
    retired: Option<Route>,
    at: u64,
}

#[derive(Default)]
struct Book {
    slots: Vec<Slot>,
    mapping: u64,
    active: bool,
    core: bool,
    foreground: bool,
}
impl Book {
    fn sync(&mut self, mapping: u64) {
        if self.mapping != mapping {
            self.clear();
            self.mapping = mapping;
        }
    }
    fn slot(&self, monitor: u64) -> Option<Slot> {
        self.slots.iter().find(|s| s.monitor == monitor).copied()
    }
    fn revoke(saved: Saved) {
        if saved.slot < CAPACITY {
            let _ = TOKENS[saved.slot].compare_exchange(saved.generation, 0, SeqCst, SeqCst);
        }
    }
    fn clear(&mut self) {
        if self.core {
            for s in &self.slots {
                Self::revoke(s.saved);
            }
        }
        self.slots.clear();
    }
    fn usable(&self) -> bool {
        self.active && (!self.core || self.foreground)
    }
    fn remember(&mut self, monitor: u64, mut saved: Saved, at: u64) {
        let existing = self.slots.iter().position(|s| s.monitor == monitor);
        if existing.is_some_and(|i| self.slots[i].at > at) {
            return;
        }
        if existing.is_none() && self.slots.len() == CAPACITY {
            let old = self.slots.remove(0);
            if self.core {
                Self::revoke(old.saved);
            }
        }
        if self.core {
            // Reuse a slot only after revoking its previous token.
            let index = if let Some(i) = existing {
                let old = self.slots[i].saved;
                Self::revoke(old);
                old.slot
            } else {
                (0..CAPACITY)
                    .find(|i| !self.slots.iter().any(|s| s.saved.slot == *i))
                    .expect("bounded history has a free slot")
            };
            saved.slot = index;
            saved.generation = NEXT_TOKEN.fetch_add(1, SeqCst);
            TOKENS[index].store(saved.generation, SeqCst);
        }
        let slot = Slot {
            monitor,
            saved,
            retired: None,
            at,
        };
        if let Some(i) = existing {
            self.slots[i] = slot;
        } else {
            self.slots.push(slot);
        }
    }
    fn retire(&mut self, hwnd: usize, why: Route) {
        for s in &mut self.slots {
            if s.saved.window.hwnd == hwnd {
                if self.core {
                    Self::revoke(s.saved);
                }
                s.retired = Some(why);
            }
        }
    }
}
thread_local! { static BOOK: RefCell<Book> = RefCell::default(); }

unsafe extern "system" fn lifetime(
    _: HWINEVENTHOOK,
    event: u32,
    h: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW && child == 0 && !h.is_null() {
        let why = if event == EVENT_OBJECT_DESTROY {
            Route::Closed
        } else {
            Route::Reused
        };
        BOOK.with_borrow_mut(|b| b.retire(h as usize, why));
    }
}
pub struct Listener(HWINEVENTHOOK);
impl Listener {
    pub fn install(tr: &Trace, core: bool) -> Self {
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_DESTROY,
                null_mut(),
                Some(lifetime),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            tr.simple(if core {
                "history_failed"
            } else {
                "obs_history_failed"
            });
        }
        BOOK.set(Book {
            active: !hook.is_null(),
            core,
            ..Default::default()
        });
        Self(hook)
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                UnhookWinEvent(self.0);
            }
        }
        BOOK.with_borrow_mut(|b| b.clear());
        BOOK.set(Book::default());
    }
}

// Called on the installing input thread after the foreground hook is registered.
pub fn foreground_listener(available: bool) {
    BOOK.with_borrow_mut(|b| {
        if b.core {
            b.foreground = available;
            if !available {
                b.clear();
            }
        }
    });
}

pub fn on_foreground(w: Window, time: u32) {
    // Don't lose a short visit to another monitor just because the next
    // poll already saw a different foreground.
    let now = unsafe { GetTickCount64() };
    let age = (now as u32).wrapping_sub(time);
    if age <= 500 {
        remember(w, now.saturating_sub(u64::from(age)));
    }
}
fn remember(w: Window, at: u64) {
    if w.hwnd == 0 || platform::GATE.load(SeqCst) & (SLEEP | DESKTOP) != 0 {
        return;
    }
    let Some(monitor) = displays::of_window(w.raw()) else {
        return;
    };
    let mapping = displays::MAPPING.load(SeqCst);
    let known = BOOK.with_borrow_mut(|b| {
        b.sync(mapping);
        if !b.usable() {
            return true;
        }
        if let Some(s) = b.slots.iter_mut().find(|s| s.monitor == monitor) {
            if s.at > at {
                return true;
            }
            if s.retired.is_none() && s.saved.window == w {
                s.at = at;
                return true;
            }
        }
        false
    });
    if known || !w.eligible() || surface(w) != Surface::App {
        return;
    }
    let Some(app) = common::apps::identify(w.hwnd) else {
        return;
    };
    if service(app.name()) {
        return;
    }
    let class = unsafe { GetClassLongW(w.raw(), GCW_ATOM) };
    if class == 0 || Window::from(w.raw()) != w {
        return;
    }
    let saved = Saved {
        window: w,
        class,
        generation: 0,
        slot: NO_SLOT,
    };
    BOOK.with_borrow_mut(|b| b.remember(monitor, saved, at));
}
fn service(process: &str) -> bool {
    [
        "Lutetium",
        "lutetium-engine",
        "ShellExperienceHost",
        "StartMenuExperienceHost",
        "SearchHost",
    ]
    .iter()
    .any(|name| process.eq_ignore_ascii_case(name))
}

fn pick(frame: &mut Frame, saved: Option<Saved>, route: Route) {
    frame.s.entry = Some(Entry {
        route,
        saved: saved.map_or(0, |w| w.window.id()),
        hover: frame.s.target,
    });
    if let Some(saved) = saved.filter(|_| route == Route::Restore) {
        frame.saved = Some(saved);
        frame.target = saved.window;
        frame.s.target = frame.target.id();
    }
}
fn select(frame: &mut Frame, saved: Option<Saved>, mut route: Route) {
    if let Some(w) = saved.filter(|s| route == Route::Restore && s.window.thread != frame.fg.thread)
    {
        match platform::gui(w.window.thread) {
            UNAVAILABLE => route = Route::Unavailable,
            0 => (),
            _ => frame.s.blockers |= TARGET_MENU,
        }
    }
    pick(frame, saved, route);
    #[cfg(test)]
    if !crate::lab::PAIR
        .get()
        .is_some_and(|p| p.contains(&frame.target.pid))
    {
        frame.s.blockers |= UNAVAILABLE;
    }
}
pub fn sample(frame: &mut Frame) {
    BOOK.with_borrow_mut(|b| b.sync(displays::MAPPING.load(SeqCst)));
    if frame.fg.hwnd != 0 && frame.fg == platform::foreground() {
        remember(frame.fg, unsafe { GetTickCount64() });
    }
    if frame.s.mode != Mode::RestoreOnEntry {
        return;
    }
    let monitor = frame.s.monitor;
    let (active, slot) =
        BOOK.with_borrow(|b| (b.usable(), if b.usable() { b.slot(monitor) } else { None }));
    let (saved, route) = match slot {
        None => (
            None,
            if active {
                Route::Empty
            } else {
                Route::Untracked
            },
        ),
        Some(s) => {
            let saved = s.saved;
            (
                Some(saved),
                s.retired.unwrap_or_else(|| saved.inspect(monitor)),
            )
        }
    };
    if matches!(route, Route::Closed | Route::Reused)
        && let Some(s) = saved
    {
        BOOK.with_borrow_mut(|b| b.retire(s.window.hwnd, route));
    }
    select(frame, saved, route);
}

// Worker gets an immutable snapshot. It cannot learn from a requested target.
pub fn recheck(frame: &mut Frame, original: Frame) {
    if let Some(saved) = original.saved {
        let route = if saved.current() {
            saved.inspect(frame.s.monitor)
        } else {
            Route::Reused
        };
        select(frame, Some(saved), route);
    } else {
        frame.s.entry = original.s.entry;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn window(hwnd: usize) -> Window {
        Window {
            hwnd,
            thread: 1,
            pid: 2,
        }
    }
    fn saved(hwnd: usize) -> Saved {
        Saved {
            window: window(hwnd),
            class: 5,
            generation: 0,
            slot: NO_SLOT,
        }
    }
    fn landing(hover: usize) -> Frame {
        let mut f = platform::Reader::default().sample(&common::Settings::default(), false);
        f.hit = window(hover);
        f.target = f.hit;
        f.fg = window(10);
        f.s = Sample {
            fg: f.fg.id(),
            target: f.hit.id(),
            monitor: 1,
            mode: Mode::RestoreOnEntry,
            delay: 100,
            motion: true,
            ..Default::default()
        };
        f
    }
    #[test]
    fn explorer_over_browser_and_manual_replacement() {
        let mut book = Book::default();
        book.remember(1, saved(2), 10); // browser
        book.remember(1, saved(3), 10); // smaller Explorer
        book.remember(2, saved(10), 10);
        book.remember(1, saved(2), 9); // late event
        assert_eq!(book.slot(2).unwrap().saved.window, window(10));
        let explorer = book.slot(1).unwrap().saved;
        let mut f = landing(2);
        pick(&mut f, Some(explorer), Route::Restore);
        assert_eq!(f.hit, window(2));
        assert_eq!(f.target, window(3));
        let mut p = Policy::default();
        let other = Sample {
            monitor: 2,
            mode: Mode::Disabled,
            ..f.s
        };
        p.step(0, other);
        assert_eq!(p.step(10, f.s), Step::Arm);
        let mut moved = landing(4);
        pick(&mut moved, Some(explorer), Route::Restore);
        assert!(moved.s.same_visit(f.s));
        assert_eq!(p.step(109, moved.s), Step::Idle);
        assert_eq!(p.step(110, f.s), Step::Try);
        book.remember(1, saved(4), 10);
        let mut manual = landing(2);
        pick(
            &mut manual,
            Some(book.slot(1).unwrap().saved),
            Route::Restore,
        );
        assert_eq!(manual.target, window(4));
        assert_eq!(p.step(210, manual.s), Step::Idle);
        assert_eq!(p.step(220, other), Step::Idle);
        assert_eq!(p.step(230, manual.s), Step::Arm);
        assert_eq!(p.step(330, manual.s), Step::Try);
        assert!(f.probe_fallback());
        assert_eq!(f.target, f.hit);
        assert_eq!(f.s.entry.unwrap().route, Route::Probe);
        assert!(!f.probe_fallback());
    }
    #[test]
    fn already_active_never_raises_browser_and_no_replay_after_wake() {
        let mut f = landing(2);
        pick(&mut f, Some(saved(10)), Route::Restore);
        let mut p = Policy::default();
        let other = Sample {
            monitor: 2,
            mode: Mode::Disabled,
            ..f.s
        };
        p.step(0, other);
        assert_eq!(p.step(1, f.s), Step::Arm);
        assert_eq!(p.step(101, f.s), Step::Cancel);
        p.step(130, other);
        let mut back = landing(2);
        pick(&mut back, Some(saved(3)), Route::Restore);
        assert_eq!(p.step(140, back.s), Step::Arm);
        assert_eq!(p.step(160, other), Step::Cancel);
        assert_eq!(p.step(170, back.s), Step::Arm);
        assert_eq!(p.step(240, back.s), Step::Idle);
        p.reset();
        assert_eq!(p.step(100000, back.s), Step::Idle);
    }
    #[test]
    fn same_process_same_thread_reuse_and_topology() {
        let mut book = Book::default();
        book.sync(1);
        book.remember(1, saved(7), 10);
        book.retire(7, Route::Closed);
        book.retire(7, Route::Reused);
        let old = book.slot(1).unwrap();
        assert_eq!(old.saved.window, window(7));
        let mut f = landing(2);
        pick(&mut f, Some(old.saved), old.retired.unwrap());
        assert_eq!(f.target, window(2));
        assert_eq!(f.s.entry.unwrap().route, Route::Reused);
        book.remember(1, saved(7), 10);
        book.sync(1);
        assert!(book.slot(1).unwrap().retired.is_none());
        book.sync(2);
        assert!(book.slot(1).is_none());
        assert!(service("LUTETIUM") && service("ShellExperienceHost"));
        assert!(!service("explorer"));
    }
    #[test]
    fn foreground_hook_failure_disables_core_history() {
        let mut book = Book {
            core: true,
            active: true,
            foreground: false,
            ..Default::default()
        };
        assert!(!book.usable());
        book.foreground = true;
        assert!(book.usable());
        book.active = false;
        assert!(!book.usable());
    }
    #[test]
    #[ignore = "Two real displays, passive windows in a child test process, run alone"]
    fn native_restoration() {
        use std::{
            io::{BufRead, BufReader, Write},
            process::{Command, Stdio},
        };
        use windows_sys::{Win32::Foundation::POINT, w};
        let displays = displays::test_desktop();
        let [x, y, _, _] = displays[0];
        let [x2, y2, _, _] = *displays
            .iter()
            .find(|s| **s != displays[0])
            .expect("two screens");
        if std::env::var_os("LUTETIUM_WINDOW_FIXTURE").is_some() {
            unsafe {
                let create = |width| {
                    CreateWindowExW(
                        WS_EX_TOPMOST,
                        w!("STATIC"),
                        std::ptr::null(),
                        WS_POPUP,
                        x + 25,
                        y + 25,
                        width,
                        80,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        std::ptr::null(),
                    )
                };
                let base = create(180);
                let mut h = create(100);
                assert!(!h.is_null() && !base.is_null());
                ShowWindow(base, SW_SHOWNOACTIVATE);
                ShowWindow(h, SW_SHOWNOACTIVATE);
                println!("ready");
                for action in std::io::stdin().lock().lines().map_while(Result::ok) {
                    match action.as_str() {
                        "close" => {
                            DestroyWindow(h);
                            h = null_mut();
                        }
                        "hide" => {
                            ShowWindow(h, SW_HIDE);
                        }
                        "show" => {
                            ShowWindow(h, SW_SHOWNOACTIVATE);
                        }
                        "min" => {
                            ShowWindow(h, SW_SHOWMINNOACTIVE);
                        }
                        "move" => {
                            assert_ne!(
                                SetWindowPos(
                                    h,
                                    null_mut(),
                                    x2 + 25,
                                    y2 + 25,
                                    100,
                                    80,
                                    SWP_NOACTIVATE | SWP_NOZORDER
                                ),
                                0
                            );
                        }
                        _ => break,
                    }
                    println!("ready");
                }
                if !h.is_null() {
                    DestroyWindow(h);
                }
                DestroyWindow(base);
            }
            return;
        }
        let fg = platform::foreground();
        let (tr, _) = crate::trace::channel(&common::Settings::default(), 8);
        let _listener = Listener::install(&tr, true);
        let _foreground = crate::protection::Listener::install(&tr);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "history::tests::native_restoration",
                "--ignored",
                "--nocapture",
            ])
            .env("LUTETIUM_WINDOW_FIXTURE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
        let pid = child.id();
        let mut action = |a: &str| {
            if !a.is_empty() {
                writeln!(child.stdin.as_mut().unwrap(), "{a}").unwrap();
            }
            assert!(
                out.by_ref()
                    .map_while(Result::ok)
                    .any(|line| line.ends_with("ready"))
            );
            unsafe {
                PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
            }
        };
        action("");
        let w = Window::from(unsafe {
            WindowFromPoint(POINT {
                x: x + 50,
                y: y + 50,
            })
        });
        assert_eq!(w.pid, pid);
        let m = displays::of_window(w.raw()).unwrap();
        let pt = POINT {
            x: x + 155,
            y: y + 50,
        };
        let base = Window::from(unsafe { WindowFromPhysicalPoint(pt) });
        assert!(base != w && base.pid == pid && base.eligible());
        remember(base, 1);
        remember(w, 2);
        let saved = BOOK.with_borrow(|b| b.slot(m)).unwrap().saved;
        assert!(saved.matches(m));
        for (command, expected) in [
            ("", Route::Restore),
            ("hide", Route::Unavailable),
            ("show", Route::Restore),
            ("min", Route::Minimized),
            ("show", Route::Restore),
            ("move", Route::Moved),
            ("close", Route::Closed),
        ] {
            if !command.is_empty() {
                action(command);
            }
            assert_eq!(saved.inspect(m), expected);
            let mut f = landing(base.hwnd);
            f.hit = Window::from(unsafe { WindowFromPoint(pt) });
            f.s.monitor = m;
            f.target = f.hit;
            f.s.target = f.hit.id();
            let mut check = f;
            sample(&mut f);
            assert_eq!(f.hit, base);
            assert_eq!(f.s.entry.unwrap().route, expected);
            assert_eq!(f.target, if expected == Route::Restore { w } else { base });
            recheck(&mut check, f);
            assert_eq!(check.target, f.target);
        }
        assert!(child.wait().unwrap().success());
        assert_eq!(saved.inspect(m), Route::Closed);
        for _ in 0..50 {
            unsafe {
                PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
            }
            if !saved.current() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!saved.current());
        assert_eq!(platform::foreground(), fg);
    }
}

// Regression for an unrelated monitor closing a saved window.
#[cfg(test)]
mod regression_021 {
    use super::*;
    fn saved(hwnd: usize) -> Saved {
        Saved {
            window: Window {
                hwnd,
                thread: 1,
                pid: 2,
            },
            class: 5,
            generation: 0,
            slot: NO_SLOT,
        }
    }
    #[test]
    fn unrelated_close_keeps_snapshot_current() {
        let mut book = Book {
            core: true,
            ..Default::default()
        };
        book.remember(1, saved(7), 10);
        book.remember(2, saved(8), 10);
        let first = book.slot(1).unwrap().saved;
        let second = book.slot(2).unwrap().saved;
        book.retire(8, Route::Closed);
        assert!(first.current());
        assert!(!second.current());
        book.remember(2, saved(8), 11);
        assert!(
            !second.current(),
            "reused HWND must not revive an old snapshot"
        );
        assert!(book.slot(2).unwrap().saved.current());
        book.sync(1);
        assert!(!first.current(), "topology change revokes old snapshots");
    }
}
