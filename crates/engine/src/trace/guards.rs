//! Cross-check transitions against physical hits, not the policy timer.
//! Input intent itself cannot be reconstructed from anonymous samples.
use super::*;

#[derive(Default)]
pub(super) struct Guards {
    intent: Option<u64>,
    switched: bool,
    observed: Option<u64>,
    awaiting: Option<(u64, u64)>,
    origin: u64,
    lock: Option<bool>,
    manual: Option<Selection>,
    last_click: Option<(u64, u64)>,
    pending_click: Option<(u64, u64, Option<u64>)>,
    released: Option<(u64, u64)>,
}
struct Selection {
    window: u64,
    start: u64,
    delay: u64,
    over: Option<u64>,
    late: bool,
}
impl Analyzer {
    pub(super) fn finish_click(&mut self) {
        if let Some((seq, ms, _)) = self.guards.pending_click.take() {
            self.note_seq(seq, ms, "uncertain.release_click", 0);
        }
    }
    pub(super) fn check_guards(&mut self, e: &Event) {
        let (t, s) = (e.ms, e.s);
        if let Some((seq, ms, previous)) = self.guards.pending_click {
            let matches = e.kind == "observe"
                && s.blockers & BUTTON != 0
                && t >= ms
                && t - ms <= 80
                && e.id != 0
                && previous.is_some_and(|p| p != e.id);
            if matches || t > ms.saturating_add(80) {
                self.guards.pending_click = None;
                self.note_seq(
                    seq,
                    ms,
                    if matches {
                        "observed.release_click"
                    } else {
                        "uncertain.release_click"
                    },
                    0,
                );
            }
        }
        let g = &mut self.guards;
        let mut alert = None;
        match e.kind.as_ref() {
            "manual_config" if e.id == 0 || s.blockers & OFF != 0 => {
                g.observed = None;
                g.awaiting = None;
            }
            "intent_raw" | "intent_async" | "intent_shell" | "intent_event" | "intent_panel" => {
                g.intent = Some(e.id);
                g.released = None;
                g.origin = s.fg;
            }
            "switch_on" => {
                g.switched = true;
                if g.intent != Some(e.id) || s.blockers & SWITCH == 0 {
                    alert = Some("uncertain.switch_unpaired")
                }
            }
            "switch_selected" | "switch_timeout" | "switch_reset" | "switch_aux"
            | "switch_cancel" | "switch_click" => {
                if e.kind == "switch_selected" && g.manual.is_none() {
                    alert = Some("error.missing_manual_start")
                }
                if e.kind == "switch_timeout" {
                    alert = Some("uncertain.switch_timeout")
                }
                g.switched = false;
                g.intent = None;
                g.awaiting = None;
            }
            "obs_choice" => {
                g.observed = Some(t);
                g.awaiting = None;
                if !g.switched {
                    g.origin = self.last_observation.map_or(0, |p| p.fg);
                }
            }
            "obs_choice_end" => {
                g.observed = None;
                if g.released
                    .is_some_and(|(at, w)| w == s.fg && t.abs_diff(at) <= 100)
                {
                    alert = Some("uncertain.choice_after_release");
                } else if g.manual.as_ref().is_none_or(|m| m.window != s.fg)
                    && s.fg != 0
                    && s.fg != g.origin
                {
                    g.awaiting = Some((t, s.fg));
                }
            }
            "manual_start" => g.awaiting = None,
            "dispatch" | "attempt" if g.switched || g.intent.is_some() => {
                alert = Some("error.activation_during_choice")
            }
            "dispatch" | "attempt" if g.observed.is_some() || g.awaiting.is_some() => {
                alert = Some("uncertain.unprotected_activation")
            }
            "dispatch" | "attempt" if g.manual.is_some() && s.target == g.origin => {
                alert = Some("error.return_before_resume")
            }
            "observe" => {
                if g.observed.is_some_and(|at| t.saturating_sub(at) > 50)
                    && s.blockers & SWITCH == 0
                    && !g.switched
                {
                    alert = Some("uncertain.missing_switch");
                    g.observed = None;
                }
                if let Some((at, w)) = g.awaiting
                    && t.saturating_sub(at) > 100
                {
                    if w == s.fg && s.blockers & (MANUAL | SWITCH) == 0 {
                        alert = Some("uncertain.missing_manual_start")
                    }
                    g.awaiting = None;
                }
            }
            "state" if s.blockers & MANUAL != 0 && g.manual.is_none() => {
                alert = Some("uncertain.manual_without_start")
            }
            "state" if (s.blockers & SWITCH != 0) != g.switched => {
                alert = Some("uncertain.switch_mask")
            }
            _ => {}
        }
        if let Some(reason) = alert {
            self.note(t, reason, e.id);
        }
        let g = &mut self.guards;
        match e.kind.as_ref() {
            "start" | "lock_off" => g.lock = Some(false),
            "lock_on" => g.lock = Some(true),
            "lock_click" | "manual_click" => {
                if let Some((seq, ms, _)) = g.pending_click.take() {
                    self.note_seq(seq, ms, "uncertain.release_click", 0);
                }
                let g = &mut self.guards;
                let previous = if e.kind == "lock_click" {
                    g.lock = Some(false);
                    self.last_observation.map(|s| s.fg)
                } else {
                    g.manual.take().map(|m| m.window)
                };
                let corroborated = g.last_click.is_some_and(|(at, target)| {
                    t.abs_diff(at) <= 80 && target != 0 && previous.is_some_and(|p| p != target)
                });
                if corroborated {
                    self.note(t, "observed.release_click", 0);
                } else {
                    g.pending_click = Some((e.seq, t, previous));
                }
            }
            "manual_start" => {
                g.manual = Some(Selection {
                    window: e.id,
                    start: t,
                    delay: e.value,
                    over: None,
                    late: false,
                });
                if e.id == 0 || e.id != s.fg || !(100..=500).contains(&e.value) {
                    self.note(t, "error.invalid_selection", e.id);
                }
            }
            "manual_reset" => g.manual = None,
            "manual_gone" => {
                if let Some(m) = g.manual.take() {
                    g.released = Some((t, m.window));
                    if t.saturating_sub(m.start) < 100 {
                        self.note(t, "review.early_manual_loss", m.window);
                    }
                }
            }
            "manual_dwell" => {
                let reason = match g.manual.take() {
                    Some(m) if m.window == e.id && t.saturating_sub(m.start) + 2 < m.delay => {
                        "error.early_resume"
                    }
                    Some(m)
                        if m.window == e.id
                            && m.over
                                .is_some_and(|at| t.saturating_sub(at) + 25 >= m.delay)
                            && self.last_obs_ms.is_some_and(|at| t.abs_diff(at) <= 40) =>
                    {
                        "observed.manual_dwell"
                    }
                    _ => "uncertain.manual_dwell",
                };
                self.note(t, reason, e.id);
            }
            "observe" => {
                if s.blockers & BUTTON != 0 {
                    g.last_click = Some((t, e.id))
                }
                if let Some(m) = &mut g.manual {
                    if self.last_obs_ms.is_none_or(|at| t.abs_diff(at) > 110) {
                        m.over = None
                    }
                    if e.id != m.window
                        || s.blockers
                            & (BUTTON
                                | CAPTURE
                                | MOVE
                                | MENU
                                | TARGET_MENU
                                | DESKTOP
                                | DISPLAY
                                | UNAVAILABLE
                                | SLEEP
                                | SWITCH)
                            != 0
                    {
                        m.over = None;
                    } else if t.saturating_sub(*m.over.get_or_insert(t)) > m.delay + 110 && !m.late
                    {
                        m.late = true;
                        self.note(t, "uncertain.manual_resume_late", e.id);
                    }
                }
            }
            "dispatch" | "attempt"
                if self.prev.as_ref().is_some_and(|p| {
                    t.abs_diff(p.ms) <= 40
                        && p.s.fg == s.fg
                        && p.s.blockers & (EXCLUDED | UNKNOWN_APP | LOCK | MANUAL | SWITCH) != 0
                }) =>
            {
                self.note(t, "uncertain.physical_guard", e.id);
            }
            "dispatch" | "attempt" if g.lock == Some(true) || g.manual.is_some() => {
                self.note(t, "uncertain.guard_race", e.id);
            }
            "state" => {
                let mismatch = g
                    .lock
                    .is_some_and(|locked| locked != (s.blockers & LOCK != 0))
                    || (g.manual.is_some() && s.blockers & MANUAL == 0);
                if mismatch {
                    self.note(t, "uncertain.guard_transition", 0);
                }
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn click_corroboration_works_on_both_sides() {
        for (before, after, expected) in [
            (true, false, true),
            (false, true, true),
            (false, false, false),
        ] {
            let mut a = Analyzer::default();
            let mut put = |ms, kind: &'static str, id, blockers| {
                a.feed(Event {
                    seq: a.last_seq + 1,
                    ms,
                    kind: kind.into(),
                    id,
                    value: 200,
                    s: Sample {
                        fg: 9,
                        blockers,
                        ..Default::default()
                    },
                });
            };
            put(0, "manual_start", 9, MANUAL);
            if before {
                put(5, "observe", 5, BUTTON);
            }
            put(10, "manual_click", 0, 0);
            if after {
                put(15, "observe", 5, BUTTON);
            }
            put(100, "pulse", 0, 0);
            a.finish();
            assert_eq!(a.groups.contains_key("observed.release_click"), expected);
            assert_eq!(a.groups.contains_key("uncertain.release_click"), !expected);
            if after {
                let row = &a.examples["observed.release_click"][0];
                assert_eq!((row.1, row.2), (2, 10));
            }
        }
    }
    #[test]
    fn missing_path_and_negative_controls() {
        for scenario in 0..5 {
            let mut a = Analyzer::default();
            let mut feed = |ms, kind: &'static str, fg, blockers| {
                a.feed(Event {
                    seq: a.last_seq + 1,
                    ms,
                    kind: kind.into(),
                    s: Sample {
                        fg,
                        target: 9,
                        blockers,
                        ..Default::default()
                    },
                    id: fg,
                    value: 200,
                })
            };
            feed(0, "observe", 9, 0);
            if scenario == 0 {
                feed(1, "obs_choice", 10, 0);
                feed(60, "observe", 10, 0);
                feed(62, "obs_choice_end", 5, 0);
                feed(70, "observe", 5, 0);
                feed(165, "observe", 5, 0);
                assert_eq!(a.groups["uncertain.missing_switch"], 1);
                assert_eq!(a.groups["uncertain.missing_manual_start"], 1);
            } else if scenario == 1 {
                feed(2, "state", 5, MANUAL);
                assert_eq!(a.groups["uncertain.manual_without_start"], 1);
            } else if scenario == 2 {
                feed(1, "intent_async", 9, 0);
                feed(2, "switch_on", 9, SWITCH);
                feed(20, "dispatch", 10, 0);
                assert_eq!(a.groups["error.activation_during_choice"], 1);
            } else if scenario == 3 {
                feed(1, "intent_event", 9, 0);
                feed(2, "switch_on", 9, SWITCH);
                feed(20, "manual_start", 5, MANUAL);
                feed(21, "switch_selected", 9, 0);
                feed(80, "dispatch", 5, 0);
                assert_eq!(a.groups["error.return_before_resume"], 1);
            } else {
                feed(15, "observe", 5, BUTTON);
                feed(30, "observe", 5, 0);
                feed(50, "observe", 9, 0);
                assert!(a.groups.is_empty())
            }
        }
    }
    #[test]
    fn physical_coverage_and_early_release() {
        for (end, miss, reason) in [
            (99, false, "error.early_resume"),
            (200, true, "uncertain.manual_dwell"),
            (200, false, "observed.manual_dwell"),
        ] {
            let mut a = Analyzer::default();
            let mut feed = |ms, kind: &'static str, id| {
                a.feed(Event {
                    seq: a.last_seq + 1,
                    ms,
                    kind: kind.into(),
                    s: Sample {
                        fg: 1,
                        blockers: MANUAL,
                        ..Default::default()
                    },
                    id,
                    value: 200,
                })
            };
            feed(0, "manual_start", 1);
            for ms in (0..end).step_by(16) {
                feed(ms, "observe", if miss && ms == 96 { 2 } else { 1 });
            }
            feed(end, "manual_dwell", 1);
            assert_eq!(a.groups[reason], 1)
        }
    }
}
