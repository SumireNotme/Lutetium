//! Pure hover policy. Each continuous visit has at most one activation.
use crate::history::Entry;
use common::Mode;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    #[serde(default)]
    pub monitor: u64,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<Entry>,
    pub target: u64,
    pub fg: u64,
    pub blockers: u16,
    pub delay: u32,
    pub motion: bool,
}
pub const OFF: u16 = 1;
pub const CTRL: u16 = 2;
pub const BUTTON: u16 = 4;
pub const MENU: u16 = 8;
pub const DESKTOP: u16 = 16;
pub const CAPTURE: u16 = 32;
pub const MOVE: u16 = 64;
pub const UNAVAILABLE: u16 = 128;
pub const TARGET_MENU: u16 = 256;
pub const DISPLAY: u16 = 512;
pub const LOCK: u16 = 1024;
pub const EXCLUDED: u16 = 2048;
pub const MANUAL: u16 = 4096;
pub const SWITCH: u16 = 8192;
pub const UNKNOWN_APP: u16 = 16384;
pub const SLEEP: u16 = 32768;
pub const RESUME: u16 = CTRL | LOCK | EXCLUDED;
impl Sample {
    pub fn same_visit(self, other: Self) -> bool {
        // The pointer can cross other windows while a restore is probing.
        let key = |mut s: Self| {
            s.motion = false;
            if let Some(entry) = &mut s.entry {
                entry.hover = 0;
            }
            s
        };
        key(self) == key(other)
    }
    pub fn ready(self) -> bool {
        self.mode != Mode::Disabled
            && self.blockers == 0
            && self.target != 0
            && self.fg != 0
            && self.fg != self.target
    }
    pub fn status(self) -> &'static str {
        for (flag, text) in [
            (OFF, "Off"),
            (SLEEP, "Suspended"),
            (LOCK, "Focus locked"),
            (EXCLUDED, "App excluded"),
            (UNKNOWN_APP, "Waiting for app identity"),
            (MANUAL, "Manual focus protected"),
            (SWITCH, "Switching windows"),
            (DESKTOP, "Desktop unavailable"),
            (DISPLAY, "Waiting for display information"),
            (CTRL, "Paused · Left Ctrl"),
            (BUTTON, "Paused · mouse button"),
            (CAPTURE, "Paused · capture"),
            (MOVE, "Paused · move or resize"),
            (MENU | TARGET_MENU, "Paused · menu"),
            (UNAVAILABLE, "Waiting for a window"),
        ] {
            if self.blockers & flag != 0 {
                return text;
            }
        }
        match self.mode {
            Mode::Always => "On",
            Mode::RestoreOnEntry => "On · restore on entry",
            Mode::Disabled => "Off on this monitor",
        }
    }
}
#[derive(Default)]
pub struct Policy {
    previous: Option<Sample>,
    pub pending: Option<u64>,
    spent: bool,
    resuming: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Idle,
    Arm,
    Cancel,
    Try,
}
impl Policy {
    pub fn leave(&mut self) {
        // Keep the sampled monitor as the baseline for a new crossing.
        self.pending = None;
    }
    pub fn resume(&mut self) {
        self.resuming = true;
    }
    pub fn step(&mut self, now: u64, s: Sample) -> Step {
        let old = self.previous.replace(s).unwrap_or_default();
        let resume = std::mem::take(&mut self.resuming);
        let crossing = s.monitor != 0 && old.monitor != 0 && old.monitor != s.monitor && s.motion;
        if s.mode == Mode::RestoreOnEntry {
            // A single appointment, with no window selected until it expires.
            // Crossing while paused consumes the entry. Releasing Ctrl never
            // creates a new entry on this display.
            let interrupted = old.monitor != s.monitor
                || old.mode != s.mode
                || s.delay != old.delay
                || s.fg != old.fg
                || s.blockers != 0
                || s.fg == 0;
            let canceled = interrupted && self.pending.take().is_some();
            self.spent = false;
            if crossing && old.blockers == 0 && s.blockers == 0 && old.fg == s.fg && s.fg != 0 {
                self.pending = Some(now + u64::from(s.delay));
                if s.delay > 0 {
                    return Step::Arm;
                }
            }
            if self.pending.is_some_and(|due| now >= due) {
                self.pending = None;
                return if s.ready() { Step::Try } else { Step::Cancel };
            }
            return if canceled { Step::Cancel } else { Step::Idle };
        }
        let change = !s.same_visit(old);
        let canceled = change && self.pending.take().is_some();
        if change {
            self.spent = false;
        }
        if !s.ready() {
            return if canceled { Step::Cancel } else { Step::Idle };
        }
        if self.spent {
            return Step::Idle;
        }
        // Ignore keyboard switches and changes under a stationary pointer.
        // Releasing a user pause starts a fresh delay in Always only.
        if self.pending.is_none() {
            if !s.motion && !resume && old.blockers & RESUME == 0 {
                return if canceled { Step::Cancel } else { Step::Idle };
            }
            self.pending = Some(now + s.delay as u64);
            if s.delay > 0 {
                return Step::Arm;
            }
        }
        if self.pending.is_some_and(|due| now >= due) {
            self.pending = None;
            self.spent = true;
            return Step::Try;
        }
        Step::Idle
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn s() -> Sample {
        Sample {
            fg: 1,
            target: 2,
            blockers: 0,
            delay: 100,
            motion: true,
            ..Default::default()
        }
    }
    #[test]
    fn nested_locks_and_fresh_delay() {
        for mask in [LOCK, EXCLUDED, LOCK | EXCLUDED, MANUAL, SWITCH, UNKNOWN_APP] {
            let mut p = Policy::default();
            let mut a = s();
            assert_eq!(p.step(0, a), Step::Arm);
            a.blockers = mask | CTRL | BUTTON;
            assert_eq!(p.step(99, a), Step::Cancel);
            a.motion = false;
            a.blockers = mask;
            assert_eq!(p.step(300, a), Step::Idle);
            a.blockers = 0;
            if mask & RESUME != 0 {
                assert_eq!(p.step(301, a), Step::Arm);
                assert_eq!(p.step(400, a), Step::Idle);
                assert_eq!(p.step(401, a), Step::Try);
            } else {
                assert_eq!(p.step(301, a), Step::Idle)
            }
        }
    }
    fn display(monitor: u64, mode: Mode) -> Sample {
        Sample {
            monitor,
            mode,
            ..s()
        }
    }
    #[test]
    fn one_delayed_landing_no_later_theft() {
        let mut f = Policy::default();
        let mut a = display(1, Mode::RestoreOnEntry);
        assert_eq!(f.step(0, a), Step::Idle);
        assert_eq!(f.step(1, display(2, Mode::Disabled)), Step::Idle);
        a.target = 0;
        assert_eq!(f.step(2, a), Step::Arm);
        a.target = 4;
        assert_eq!(f.step(101, a), Step::Idle);
        a.motion = false;
        assert_eq!(f.step(102, a), Step::Try);
        for i in 5..50 {
            a.motion = true;
            a.target = i;
            a.fg = i - 1;
            assert_eq!(f.step(200 * i, a), Step::Idle);
        }
    }
    #[test]
    fn interruptions_consume_entry() {
        for b in [
            CTRL,
            BUTTON,
            CAPTURE,
            MOVE,
            MENU,
            TARGET_MENU,
            OFF,
            DESKTOP,
            UNAVAILABLE,
            DISPLAY,
            LOCK,
            EXCLUDED,
            UNKNOWN_APP,
            MANUAL,
            SWITCH,
            SLEEP,
            LOCK | CTRL | EXCLUDED | MANUAL,
            CTRL | BUTTON,
        ] {
            for during in [false, true] {
                let mut f = Policy::default();
                let a = display(1, Mode::RestoreOnEntry);
                f.step(0, display(2, Mode::Always));
                if during {
                    assert_eq!(f.step(10, a), Step::Arm);
                }
                assert_eq!(f.step(20, Sample { blockers: b, ..a }), Step::Cancel);
                assert_eq!(f.step(200, a), Step::Idle);
                assert_eq!(f.step(400, a), Step::Idle);
            }
        }
    }
    #[test]
    fn reset_no_target_and_manual_switch() {
        for change in [
            Sample { fg: 3, ..s() },
            Sample { target: 0, ..s() },
            Sample { fg: 2, ..s() },
            Sample { delay: 50, ..s() },
        ] {
            let mut f = Policy::default();
            let a = display(1, Mode::RestoreOnEntry);
            f.step(0, display(2, Mode::Disabled));
            assert_eq!(f.step(20, a), Step::Arm);
            assert_eq!(
                f.step(
                    120,
                    Sample {
                        mode: a.mode,
                        monitor: 1,
                        ..change
                    }
                ),
                Step::Cancel
            );
            assert_eq!(f.step(300, a), Step::Idle);
            f.step(301, display(2, Mode::Always));
            f.reset();
            assert_eq!(f.step(500, a), Step::Idle);
        }
    }
    #[test]
    fn queued_exit_revokes_timer_even_when_the_cursor_is_back() {
        let mut p = Policy::default();
        let a = display(1, Mode::RestoreOnEntry);
        let b = display(2, Mode::Disabled);
        p.step(0, b);
        assert_eq!(p.step(10, a), Step::Arm);
        p.leave();
        assert_eq!(p.step(110, a), Step::Idle);
        p.step(130, b);
        assert_eq!(p.step(140, a), Step::Arm);
        assert_eq!(p.step(240, a), Step::Try);
    }
    #[test]
    fn rapid_round_trip_in_spanning_window() {
        let mut f = Policy::default();
        let a = display(1, Mode::RestoreOnEntry);
        let b = display(2, Mode::Always);
        for (t, s) in [(0, b), (50, a), (80, b), (100, a)] {
            assert_eq!(f.step(t, s), Step::Arm);
        }
        assert_eq!(f.step(199, a), Step::Idle);
        assert_eq!(f.step(200, a), Step::Try);
        assert_eq!(f.step(250, b), Step::Arm);
        assert_eq!(f.step(350, b), Step::Try);
    }
    #[test]
    fn immediate_and_disabled() {
        let mut f = Policy::default();
        let a = Sample {
            delay: 0,
            ..display(1, Mode::RestoreOnEntry)
        };
        let b = Sample {
            delay: 0,
            ..display(2, Mode::Disabled)
        };
        for i in 0..10 {
            assert_eq!(f.step(i * 3, b), Step::Idle);
            assert_eq!(f.step(i * 3 + 1, a), Step::Try);
            assert_eq!(f.step(i * 3 + 2, a), Step::Idle);
        }
    }
    #[test]
    fn dwell_once() {
        let mut f = Policy::default();
        assert_eq!(f.step(2, s()), Step::Arm);
        assert_eq!(f.step(100, s()), Step::Idle);
        assert_eq!(f.step(102, s()), Step::Try);
        assert_eq!(f.step(200, s()), Step::Idle);
    }
    #[test]
    fn ctrl_restart() {
        let mut f = Policy::default();
        f.step(0, s());
        let mut a = s();
        a.blockers = CTRL;
        a.motion = false;
        assert_eq!(f.step(99, a), Step::Cancel);
        a.blockers = 0;
        assert_eq!(f.step(150, a), Step::Arm);
        assert_eq!(f.step(249, a), Step::Idle);
        assert_eq!(f.step(250, a), Step::Try);
    }
    #[test]
    fn no_drag_or_keyboard_theft() {
        let mut f = Policy::default();
        f.step(0, s());
        let mut a = s();
        a.blockers = CTRL | BUTTON;
        f.step(100, a);
        a.blockers = BUTTON;
        a.motion = false;
        f.step(150, a);
        a.blockers = 0;
        assert_eq!(f.step(500, a), Step::Idle);
        a.fg = 3;
        assert_eq!(f.step(600, a), Step::Idle);
    }
    #[test]
    fn zero_and_change() {
        let mut f = Policy::default();
        f.step(0, s());
        let mut a = s();
        a.target = 3;
        assert_eq!(f.step(99, a), Step::Arm);
        assert_eq!(f.step(100, a), Step::Idle);
        a.delay = 0;
        assert_eq!(f.step(110, a), Step::Try);
    }
}
