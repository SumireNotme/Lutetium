//! Expectations start at observations, including unexplained changes with
//! no intent, timer or guard event at all. Never infer a user's keystroke.
use super::*;

#[derive(Default, Serialize)]
pub(super) struct Coverage {
    full_enabled_ms: u64,
    basic_enabled_ms: u64,
    off_ms: u64,
    unknown_ms: u64,
    observed_pairs_ms: u64,
    blind_intervals_ms: u64,
    desktop_or_sleep_ms: u64,
    observation_masks: [u64; 16],
    modes: [u64; 3],
    filtered_hits: u64,
    fg_transitions: u64,
    near_request: u64,
    near_button: u64,
    unattributed: u64,
    os_fg_matches: u64,
    opportunities: u64,
    matched_decisions: u64,
    interrupted: u64,
    insufficient_tail: u64,
    overdue: u64,
    decisions_no_context: u64,
    observation_lag_ms: [u64; 6],
    activation_latency_ms: [u64; 6],
}
impl Coverage {
    pub fn latency(&mut self, ms: u64) {
        self.activation_latency_ms[bucket(ms)] += 1
    }
}
fn bucket(ms: u64) -> usize {
    [16, 32, 60, 110, 350].partition_point(|&v| v < ms)
}

#[derive(Default)]
pub(super) struct Audit {
    clock: Option<u64>,
    enabled: Option<bool>,
    full: bool,
    manual: Option<bool>,
    snapshot: Option<(u64, Sample, u64)>,
    pending: Option<Opportunity>,
    call: Option<(u64, u64)>,
    button: Option<u64>,
    displaced: Option<(u64, u64, u64)>,
    switch: Option<u64>,
    selected: Option<(u64, u64)>,
    last_signal: Option<(u64, u64)>,
    physical: Option<(u64, Sample)>,
    expected_since: Option<u64>,
    missing: bool,
    has_witness: bool,
    beta: bool,
    witness_start: u64,
    witness_last: Option<u64>,
    missing_witness: bool,
    os_divergence: Option<u64>,
    reported: bool,
    protected: Option<(u64, u64)>,
}
struct Opportunity {
    start: u64,
    initial: Sample,
    handled: bool,
    landing: Option<u64>,
}
impl Audit {
    fn end(&mut self, c: &mut Coverage, interrupted: bool) {
        if let Some(p) = self.pending.take()
            && !p.handled
        {
            if interrupted {
                c.interrupted += 1
            } else {
                c.insufficient_tail += 1
            }
        }
    }
    pub fn cut(&mut self, c: &mut Coverage) {
        self.end(c, false);
        self.snapshot = None;
        self.button = None;
        self.call = None;
        self.displaced = None;
        self.switch = None;
        self.selected = None;
        self.physical = None;
        self.last_signal = None;
        self.protected = None;
        self.os_divergence = None;
        self.reported = false;
    }
    fn observe(&mut self, a: &mut Analyzer, e: &Event) {
        let (t, s, hit) = (e.ms, e.s, e.id);
        let c = &mut a.coverage;
        if let Some((at, p, _)) = self.snapshot {
            let dt = t.saturating_sub(at);
            c.observation_lag_ms[bucket(dt)] += 1;
            if dt > 110 {
                c.blind_intervals_ms += dt;
                self.cut(c);
            } else if (p.blockers | s.blockers) & (DESKTOP | SLEEP) != 0 {
                c.desktop_or_sleep_ms += dt;
            } else {
                c.observed_pairs_ms += dt;
            }
        }
        self.expected_since = Some(t);
        self.missing = false;
        for (i, total) in c.observation_masks.iter_mut().enumerate() {
            if s.blockers & (1 << i) != 0 {
                *total += 1
            }
        }
        c.modes[s.mode as usize] += 1;
        if hit != 0 && s.entry.map_or(s.target, |x| x.hover) == 0 {
            c.filtered_hits += 1
        }
        let prev = self.snapshot.replace((t, s, hit));
        if s.blockers & BUTTON != 0 {
            self.button = Some(t)
        }
        let click = self.button.is_some_and(|at| t.abs_diff(at) <= 100);
        if click || hit == s.fg || s.blockers & (MANUAL | DESKTOP | SLEEP | OFF) != 0 {
            self.displaced = None;
        }
        if let Some((_, p, prior_hit)) = prev
            && p.fg != s.fg
        {
            c.fg_transitions += 1;
            self.displaced = None;
            let own = self
                .call
                .is_some_and(|(at, target)| t.abs_diff(at) <= 400 && target == s.fg);
            if own {
                c.near_request += 1
            } else if click {
                c.near_button += 1
            } else {
                c.unattributed += 1;
                // A foreground change with the pointer left behind. A later
                // automatic return deserves review even if every switch signal vanished.
                if s.fg != 0
                    && hit != 0
                    && s.fg != hit
                    && prior_hit == hit
                    && s.blockers & (MANUAL | OFF | DESKTOP | SLEEP) == 0
                    && self.manual != Some(false)
                {
                    self.displaced = Some((t, s.fg, hit));
                }
            }
        }
        if let Some((at, os)) = self.physical
            && t.abs_diff(at) <= 650
        {
            let mismatch = (os.fg != 0 && os.fg != s.fg)
                || (os.target != 0 && os.target != hit)
                || os.blockers & (CAPTURE | MENU | MOVE) & !s.blockers != 0;
            if mismatch && s.blockers & (OFF | DESKTOP | SLEEP | DISPLAY) == 0 {
                let since = *self.os_divergence.get_or_insert(t);
                if t.saturating_sub(since) >= 80 && !self.reported {
                    a.note(t, "uncertain.os_reader_conflict", s.fg);
                    self.reported = true;
                }
            } else {
                self.os_divergence = None;
                self.reported = false
            }
        }
        if let Some((at, id)) = self.last_signal
            && t.abs_diff(at) <= 150
            && id == s.fg
            && id != 0
        {
            a.coverage.os_fg_matches += 1;
            self.last_signal = None;
        }
        if let Some((at, id)) = self.selected
            && t >= at.saturating_add(100)
        {
            if t - at <= 500
                && id == s.fg
                && s.blockers & (MANUAL | SWITCH) == 0
                && !click
                && self.manual == Some(true)
            {
                a.note(t, "uncertain.os_selection_unprotected", id);
            }
            self.selected = None;
        }
        let Some((_, p, _)) = prev else { return };
        let same = s.mode == p.mode && s.monitor == p.monitor && s.fg == p.fg && s.delay == p.delay;
        let always = s.mode == Mode::Always;
        let usable = s.blockers == 0 && s.fg != 0 && s.monitor != 0 && s.mode != Mode::Disabled;
        if !same || !usable || (always && s.target != p.target) {
            self.end(&mut a.coverage, true);
        }
        // Do not let a core cancel/invalidate erase independent evidence.
        // A protective interruption shorter than a poll can be legitimate.
        let crossing =
            p.monitor != 0 && s.monitor != p.monitor && p.fg == s.fg && p.blockers == 0 && s.motion;
        let trigger = if always {
            s.target != 0 && s.target != s.fg && (s.motion || p.blockers & RESUME != 0)
        } else {
            crossing
        };
        if usable && trigger && self.pending.is_none() {
            self.pending = Some(Opportunity {
                start: t,
                initial: s,
                handled: false,
                landing: None,
            });
            a.coverage.opportunities += 1;
        }
        if let Some(v) = &mut self.pending
            && !v.handled
        {
            let elapsed = t.saturating_sub(v.start);
            if !always && elapsed >= u64::from(s.delay) {
                let target = *v.landing.get_or_insert(s.target);
                if (s.delay != 0 && p.target != s.target) || target != s.target {
                    v.handled = true;
                    a.coverage.insufficient_tail += 1;
                    a.note(t, "uncertain.entry_boundary", s.monitor);
                    return;
                }
                if target == 0 || target == s.fg {
                    v.handled = true;
                    a.coverage.interrupted += 1;
                    return;
                }
            }
            if elapsed > u64::from(s.delay) + 170 {
                v.handled = true;
                a.coverage.overdue += 1;
                a.note(t, "review.unserved_visit", s.target);
            }
        }
    }
    fn check(&mut self, a: &mut Analyzer, e: &Event) {
        let (t, s, id) = (e.ms, e.s, e.id);
        let at = self.clock.unwrap_or(t);
        self.clock = Some(t.max(at));
        let dt = t.saturating_sub(at);
        let c = &mut a.coverage;
        match self.enabled {
            Some(true) if self.full => c.full_enabled_ms += dt,
            Some(true) => c.basic_enabled_ms += dt,
            Some(false) => c.off_ms += dt,
            None => c.unknown_ms += dt,
        }
        if self.enabled == Some(true) && self.full && !a.suspended {
            if self
                .expected_since
                .is_some_and(|at| t.saturating_sub(at) > 2000)
                && !self.missing
            {
                self.missing = true;
                a.note(t, "uncertain.observation_silence", 0);
            }
            if (self.has_witness || self.beta)
                && t.saturating_sub(self.witness_last.unwrap_or(self.witness_start)) > 2000
                && self.expected_since.is_some()
                && !self.missing_witness
                && e.kind == "pulse"
            {
                self.missing_witness = true;
                a.note(t, "uncertain.witness_silence", 0);
            }
        }
        match e.kind.as_ref() {
            "schema_020" => self.beta = true,
            "manual_config" => self.manual = Some(id != 0),
            "settings" => {
                self.cut(&mut a.coverage);
                self.enabled = Some(s.blockers & OFF == 0);
                self.full = e.value != 0;
                self.expected_since = Some(t);
                self.witness_start = t;
                self.witness_last = None;
                self.missing_witness = false;
                self.missing = false;
                self.has_witness = false;
            }
            "lost" => {
                self.enabled = None;
                self.manual = None;
                self.witness_last = None;
                self.witness_start = t;
            }
            "suspend" | "resume" | "session_change" => {
                self.cut(&mut a.coverage);
                self.expected_since = Some(t);
                self.witness_start = t;
                self.witness_last = None;
                self.missing_witness = false;
            }
            "os_hooks" => {
                self.has_witness = true;
                if e.value != 3 {
                    a.note(t, "uncertain.os_hooks_failed", e.value)
                }
            }
            "os_sample" => {
                if self.enabled == Some(true)
                    && self.full
                    && !a.suspended
                    && !self.missing_witness
                    && self
                        .witness_last
                        .is_some_and(|at| t.saturating_sub(at) > 2000)
                {
                    a.note(t, "uncertain.witness_silence", 0);
                }
                self.physical = Some((t, s));
                self.witness_last = Some(t);
                self.has_witness = true;
                self.missing_witness = false;
            }
            "os_foreground" | "os_switch_start" | "os_switch_end" => {
                if e.value > 500 {
                    a.note(t, "uncertain.late_os_event", id);
                    return;
                }
                let at = t.saturating_sub(e.value);
                match e.kind.as_ref() {
                    "os_foreground" => {
                        if self.last_signal.replace((at, id)).is_some() {
                            a.note(t, "uncertain.unsampled_foreground", id)
                        }
                    }
                    "os_switch_start" => self.switch = Some(at),
                    _ => {
                        let paired = self.switch.take().is_some();
                        if !paired {
                            a.note(t, "uncertain.unpaired_os_end", id)
                        }
                        if id != 0
                            && self
                                .protected
                                .is_none_or(|(ms, w)| w != id || ms.abs_diff(at) > 500)
                            && (paired || self.snapshot.is_none_or(|(_, p, _)| p.fg != id))
                        {
                            self.selected = Some((at, id));
                        }
                    }
                }
            }
            "manual_start" => {
                self.protected = Some((t, id));
                self.displaced = None;
                self.selected = None;
            }
            "manual_dwell" | "manual_click" | "manual_gone" => {
                self.displaced = None;
                self.selected = None;
            }
            "observe" => self.observe(a, e),
            "attempt" => {
                self.call = Some((t, s.target));
                if self.enabled == Some(true) && !self.full {
                    a.note(t, "uncertain.basic_attempt", id)
                }
            }
            "dispatch" | "busy" => {
                if e.kind == "dispatch" {
                    if self.displaced.is_some_and(|(at, w, hit)| {
                        t.abs_diff(at) <= 2000 && w == s.fg && hit == s.target
                    }) {
                        a.note(t, "review.unguarded_return", id);
                    }
                    if self.manual == Some(true)
                        && (self.switch.is_some_and(|at| t.abs_diff(at) <= 2000)
                            || self
                                .selected
                                .is_some_and(|(at, w)| t.abs_diff(at) <= 500 && w == s.fg))
                    {
                        a.note(t, "review.os_choice_activation", id);
                    }
                }
                if let Some(v) = &mut self.pending
                    && self.snapshot.is_some_and(|(at, p, _)| {
                        t.abs_diff(at) <= 110
                            && p.fg == s.fg
                            && p.monitor == s.monitor
                            && p.mode == s.mode
                            && (p.mode != Mode::Always || v.initial.target == s.target)
                    })
                {
                    if v.handled {
                        a.note(t, "review.repeat_or_late_decision", id)
                    } else {
                        a.coverage.matched_decisions += 1;
                        if t.saturating_sub(v.start) + 40 < u64::from(v.initial.delay) {
                            a.note(t, "review.short_observed_delay", id)
                        }
                        v.handled = true;
                    }
                } else {
                    a.coverage.decisions_no_context += 1;
                    if self.enabled.is_some() || self.snapshot.is_some() {
                        a.note(t, "uncertain.decision_without_observed_trigger", id);
                    }
                }
            }
            "session_listener_failed"
            | "configuration_error"
            | "gui_launch_failed"
            | "resources_failed"
            | "foreground_listener_failed"
            | "ipc_error"
            | "marker_unavailable"
            | "save_failed"
            | "startup_failed"
            | "osd_failed"
            | "tray_events_lost"
            | "shortcut_unavailable"
            | "ipc_busy"
            | "ipc_timeout" => {
                a.note(t, &format!("uncertain.{}", e.kind), id);
            }
            _ => {}
        }
    }
}
impl Analyzer {
    pub(super) fn audit(&mut self, e: &Event) {
        let mut state = std::mem::take(&mut self.audit_state);
        state.check(self, e);
        self.audit_state = state;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn witness_age_survives_observer_cut() {
        let mut a = start();
        put(&mut a, 2350, "os_sample", s(9), 0, 0);
        put(&mut a, 2351, "observe", s(9), 9, 0);
        put(&mut a, 2352, "pulse", s(9), 0, 0);
        assert!(!a.groups.contains_key("uncertain.witness_silence"));
        put(&mut a, 4400, "pulse", s(9), 0, 0);
        assert_eq!(a.groups["uncertain.witness_silence"], 1);
    }
    fn s(fg: u64) -> Sample {
        Sample {
            monitor: 1,
            fg,
            target: 9,
            delay: 100,
            ..Default::default()
        }
    }
    fn put(a: &mut Analyzer, ms: u64, kind: &'static str, s: Sample, id: u64, value: u64) {
        a.feed(Event {
            seq: a.last_seq + 1,
            ms,
            kind: kind.into(),
            s,
            id,
            value,
        })
    }
    fn start() -> Analyzer {
        let mut a = Analyzer::default();
        put(&mut a, 0, "schema_020", s(0), 0, 0);
        put(&mut a, 0, "manual_config", s(0), 1, 200);
        put(&mut a, 0, "settings", s(0), 0, 1);
        put(&mut a, 1, "observe", s(9), 9, 0);
        a
    }
    #[test]
    fn removal_of_all_switch_signals_still_exposes_return() {
        for case in 0..5 {
            let mut a = start();
            match case {
                1 => put(
                    &mut a,
                    8,
                    "observe",
                    Sample {
                        blockers: BUTTON,
                        ..s(9)
                    },
                    9,
                    0,
                ),
                2 => put(&mut a, 8, "manual_config", s(0), 0, 200),
                3 => put(&mut a, 8, "lost", s(0), 0, 1),
                4 => put(
                    &mut a,
                    8,
                    "observe",
                    Sample {
                        blockers: MANUAL,
                        ..s(5)
                    },
                    9,
                    0,
                ),
                _ => (),
            }
            put(&mut a, 16, "observe", s(5), 9, 0);
            for t in (32..=144).step_by(16) {
                put(
                    &mut a,
                    t,
                    "observe",
                    Sample {
                        motion: true,
                        ..s(5)
                    },
                    9,
                    0,
                )
            }
            put(&mut a, 145, "dispatch", s(5), 7, 0);
            assert_eq!(a.groups.contains_key("review.unguarded_return"), case == 0);
        }
    }
    #[test]
    fn os_selection_and_missing_channels() {
        let mut a = start();
        put(&mut a, 2, "os_switch_start", s(0), 0, 0);
        put(&mut a, 10, "os_switch_end", s(0), 5, 0);
        put(&mut a, 30, "observe", s(5), 9, 0);
        put(&mut a, 50, "dispatch", s(5), 1, 0);
        put(&mut a, 112, "observe", s(5), 9, 0);
        put(&mut a, 2120, "pulse", s(5), 0, 0);
        for key in [
            "review.os_choice_activation",
            "uncertain.os_selection_unprotected",
            "uncertain.observation_silence",
            "uncertain.witness_silence",
        ] {
            assert_eq!(a.groups[key], 1)
        }
    }
    #[test]
    fn spurious_core_cancel_cannot_erase_entry_obligation() {
        for masked in [false, true] {
            let mut a = start();
            let entry = Sample {
                monitor: 2,
                mode: Mode::RestoreOnEntry,
                motion: true,
                fg: 9,
                target: 5,
                ..s(9)
            };
            put(&mut a, 16, "observe", entry, 5, 0);
            put(&mut a, 17, "entry_armed", entry, 1, 116);
            put(&mut a, 33, "cancel", entry, 1, 0);
            for t in (32..400).step_by(16) {
                let b = if masked && t == 64 { CTRL } else { 0 };
                put(
                    &mut a,
                    t,
                    "observe",
                    Sample {
                        blockers: b,
                        ..entry
                    },
                    5,
                    0,
                );
            }
            assert_eq!(a.coverage.overdue, u64::from(!masked));
            assert_eq!(a.coverage.opportunities, 1);
            assert_eq!(a.coverage.interrupted, u64::from(masked));
        }
    }
    #[test]
    fn plausible_chain_without_motion_and_no_return() {
        let mut a = start();
        put(&mut a, 5, "observe", s(5), 9, 0);
        put(&mut a, 6, "armed", s(5), 1, 106);
        put(&mut a, 100, "observe", s(5), 9, 0);
        put(&mut a, 106, "dispatch", s(5), 1, 0);
        put(&mut a, 107, "attempt", s(5), 1, 0);
        put(&mut a, 108, "observe", s(9), 9, 0);
        put(&mut a, 210, "observe", s(9), 9, 0);
        a.finish();
        assert_eq!(a.groups["uncertain.decision_without_observed_trigger"], 1);
        assert_eq!(a.groups["uncertain.match_without_return"], 1);
        assert!(!a.groups.contains_key("observed.stable"));
    }
    #[test]
    fn strong_and_missing_coverage_are_separate() {
        let mut a = start();
        put(&mut a, 21, "observe", s(9), 9, 0);
        put(&mut a, 200, "observe", s(9), 9, 0);
        put(&mut a, 220, "settings", s(0), 0, 0);
        put(
            &mut a,
            320,
            "settings",
            Sample {
                blockers: OFF,
                ..s(0)
            },
            0,
            1,
        );
        put(&mut a, 340, "exit", s(0), 0, 0);
        assert_eq!(a.coverage.observed_pairs_ms, 20);
        assert_eq!(a.coverage.blind_intervals_ms, 179);
        assert_eq!(a.coverage.off_ms, 20);
        assert_eq!(a.coverage.basic_enabled_ms, 100);
        assert_eq!(a.coverage.full_enabled_ms, 220);
    }
}
