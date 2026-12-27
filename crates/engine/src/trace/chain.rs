use super::*;

// One timer and one worker can coexist. Busy consumes only the timer.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Dispatched,
    Attempted,
    Returned,
}
#[derive(Clone, Copy)]
pub(super) struct Job {
    id: u64,
    s: Sample,
    stage: Stage,
}
pub(super) struct Evidence {
    start: u64,
    id: u64,
    s: Sample,
    first: Option<u64>,
    changed: bool,
    core_hit: bool,
    core_interrupted: bool,
    returned: bool,
    api_ok: bool,
    series_stable: bool,
}
impl Analyzer {
    pub(super) fn cut_call(&mut self, t: u64) {
        if self.attempt.as_ref().is_some_and(|a| !a.returned) {
            if let Some(a) = self.attempt.take() {
                self.note(t, "uncertain.cut_during_call", a.id);
            }
        } else {
            self.unknown(t);
        }
    }
    pub(super) fn incomplete(&mut self, t: u64) {
        if let Some(job) = self.job.take() {
            self.note(
                t,
                match job.stage {
                    Stage::Dispatched => "uncertain.incomplete_dispatch",
                    Stage::Attempted => "uncertain.incomplete_attempt",
                    Stage::Returned => "uncertain.missing_verdict",
                },
                job.id,
            );
        }
    }
    pub(super) fn unknown(&mut self, t: u64) {
        if let Some(a) = self.attempt.take() {
            self.note(
                t,
                if a.series_stable && !a.returned {
                    "uncertain.match_without_return"
                } else {
                    "uncertain.foreground"
                },
                a.id,
            );
        }
    }
    pub(super) fn finish(&mut self) {
        self.finish_click();
        self.audit_state.cut(&mut self.coverage);
        let t = self.last_ms;
        self.incomplete(t);
        self.unknown(t);
        if let Some((_, id, _)) = self.arm.take() {
            self.note(t, "uncertain.open_timer", id);
        }
        if self.last_seq != 0 && !self.exited {
            self.note(t, "uncertain.missing_exit", 0);
        }
    }
    fn timer(&mut self, e: &Event) {
        let (s, t, id) = (e.s, e.ms, e.id);
        if let Some((at, n, a)) = self.arm.take() {
            if n != id {
                self.note(t, "error.timer_id", id);
            }
            if a.monitor != s.monitor
                || a.mode != s.mode
                || a.fg != s.fg
                || a.delay != s.delay
                || (a.mode == Mode::Always && a.target != s.target)
            {
                self.note(t, "error.wrong_candidate", id);
            }
            if t.saturating_sub(at).saturating_add(2) < u64::from(a.delay) {
                self.note(t, "error.early_attempt", id);
            }
        } else if s.delay != 0 {
            self.note(t, "uncertain.missing_timer", id);
        }
    }
    pub(super) fn chain(&mut self, e: &Event) {
        let (s, t, id) = (e.s, e.ms, e.id);
        if matches!(e.kind.as_ref(), "state" | "sample" | "confirmed")
            && let Some(a) = &mut self.attempt
            && t >= a.start
        {
            if self.prev.is_none() && t.saturating_sub(a.start) > 110 {
                self.unknown(t);
            } else if s.fg == a.s.target && s.fg != 0 {
                a.core_hit = true;
            } else if a.first.is_some() && s.fg != 0 {
                a.core_interrupted = true;
            }
        }
        let job = self.job.filter(|j| j.id == id);
        match e.kind.as_ref() {
            "armed" | "entry_armed" => {
                if let Some((_, n, _)) = self.arm.replace((t, id, s)) {
                    self.note(t, "uncertain.open_timer", n);
                }
            }
            "dispatch" | "busy" => {
                self.timer(e);
                if !s.ready() {
                    self.note(t, "error.blocked_decision", id);
                }
                if e.kind == "dispatch" {
                    self.unknown(t);
                    self.incomplete(t);
                    self.job = Some(Job {
                        id,
                        s,
                        stage: Stage::Dispatched,
                    });
                }
                self.last_attempt = Some((t, s));
                if let Some((_, w, seen)) = &mut self.watch
                    && w.same_visit(s)
                {
                    *seen = true;
                }
            }
            "entry_probe_fallback" => {
                if let Some(mut j) = job.filter(|j| j.stage == Stage::Dispatched) {
                    if !j.s.entry.is_some_and(|entry| {
                        let mut expected = j.s;
                        expected.target = entry.hover;
                        expected.entry = Some(crate::history::Entry {
                            route: crate::history::Route::Probe,
                            ..entry
                        });
                        entry.route == crate::history::Route::Restore && expected == s && s.ready()
                    }) {
                        self.note(t, "error.wrong_fallback", id);
                    }
                    j.s = s;
                    self.job = Some(j);
                } else {
                    self.note(t, "uncertain.missing_dispatch", id);
                }
            }
            "attempt" => {
                if !s.ready() {
                    self.note(t, "error.blocked_attempt", id);
                }
                if let Some(j) = job.filter(|j| j.stage == Stage::Dispatched) {
                    if !s.same_visit(j.s) {
                        self.note(t, "error.wrong_candidate", id);
                        if j.s
                            .entry
                            .is_some_and(|entry| entry.route == crate::history::Route::Restore)
                        {
                            self.note(t, "error.wrong_restore", id);
                        }
                    }
                } else {
                    self.incomplete(t);
                    self.note(t, "uncertain.missing_dispatch", id);
                    self.timer(e);
                }
                if s.mode == Mode::Always && self.last_call.is_some_and(|p| p.same_visit(s)) {
                    self.note(t, "uncertain.repeated_attempt", id);
                }
                self.last_call = Some(s);
                if let Some(p) = &self.prev
                    && t.abs_diff(p.ms) <= 60
                    && !p.s.same_visit(s)
                {
                    self.note(
                        t,
                        if p.s.target != s.target {
                            "uncertain.observer_target"
                        } else {
                            "uncertain.observer_state"
                        },
                        id,
                    );
                }
                self.job = Some(Job {
                    id,
                    s,
                    stage: Stage::Attempted,
                });
                self.last_attempt = Some((t, s));
                if let Some((_, w, seen)) = &mut self.watch
                    && w.same_visit(s)
                {
                    *seen = true;
                }
                self.unknown(t);
                if !self.basic {
                    self.attempt = Some(Evidence {
                        start: t,
                        id,
                        s,
                        first: None,
                        changed: false,
                        core_hit: false,
                        core_interrupted: false,
                        returned: false,
                        api_ok: false,
                        series_stable: false,
                    });
                }
            }
            "returned" => {
                if job.is_some_and(|j| j.stage == Stage::Attempted && !j.s.same_visit(s)) {
                    self.note(t, "error.return_identity", id);
                    self.unknown(t);
                    self.job = None;
                    return;
                }
                if let Some(a) = &mut self.attempt
                    && a.id == id
                    && job.is_some_and(|j| j.stage == Stage::Attempted)
                {
                    a.returned = true;
                    a.api_ok = e.value != 0;
                }
                if !job.is_some_and(|j| j.stage == Stage::Attempted) {
                    self.incomplete(t);
                    self.note(t, "uncertain.missing_call_start", id);
                }
                self.job = Some(Job {
                    id,
                    s: job.map_or(s, |j| j.s),
                    stage: Stage::Returned,
                });
            }
            "confirmed" | "unconfirmed" | "interrupted" => {
                if let Some(j) = job {
                    if j.stage != Stage::Returned {
                        self.note(t, "uncertain.missing_return", id);
                    }
                    if (s.fg == j.s.target) != (e.kind == "confirmed") || s.target != j.s.target {
                        self.note(t, "error.inconsistent_verdict", id);
                    }
                    self.job = None;
                } else {
                    self.note(t, "uncertain.orphan_verdict", id);
                }
            }
            "changed" | "unresponsive" | "attach_source" | "attach_target" | "detach_error"
            | "send_failed" => {
                if job.is_some() {
                    self.job = None;
                } else {
                    self.note(t, "uncertain.orphan_rejection", id);
                }
                if self.attempt.as_ref().is_some_and(|a| a.id == id) {
                    self.unknown(t);
                }
            }
            _ => {}
        }
    }
    pub(super) fn evidence(&mut self, t: u64, s: Sample) {
        if let Some(mut a) = self.attempt.take() {
            let id = a.id;
            if t < a.start {
                self.attempt = Some(a);
                return;
            }
            if self.prev.is_none() && t.saturating_sub(a.start) > 110 {
                self.note(t, "uncertain.foreground", id);
                return;
            }
            if s.fg == a.s.target && s.fg != 0 {
                if a.first.is_none() {
                    self.coverage.latency(t.saturating_sub(a.start));
                    self.note(t, "observed.foreground_match", id);
                }
                if t.saturating_sub(*a.first.get_or_insert(t)) >= 100 {
                    a.series_stable = true;
                    if a.core_interrupted {
                        self.note(t, "uncertain.core_interruption", id);
                    } else if !a.returned {
                        // The API can return after the observed series. Retain
                        // the evidence until the matching return or a cut.
                        self.attempt = Some(a);
                        return;
                    } else {
                        self.note(t, "observed.stable", id);
                        if !a.api_ok {
                            self.note(t, "uncertain.stable_after_zero_return", id);
                        }
                    }
                    return;
                }
            } else if s.fg == 0 {
                self.note(t, "uncertain.foreground", id);
                return;
            } else if a.first.is_some() {
                self.note(
                    t,
                    if s.fg == a.s.fg {
                        "observed.transient_return"
                    } else {
                        "observed.transient_switch"
                    },
                    id,
                );
                return;
            } else if s.fg != a.s.fg {
                self.note(t, "observed.external_switch", id);
                if a.s
                    .entry
                    .is_some_and(|entry| entry.route == crate::history::Route::Restore)
                {
                    self.note(t, "uncertain.unexpected_restore_foreground", id);
                }
                return;
            } else {
                a.changed |= !s.same_visit(a.s);
                if t.saturating_sub(a.start) >= 350 {
                    self.note(
                        t,
                        if a.core_hit {
                            "uncertain.core_only_match"
                        } else if a.changed {
                            "uncertain.intervened"
                        } else {
                            "error.no_foreground_change"
                        },
                        id,
                    );
                    return;
                }
            }
            self.attempt = Some(a);
        }
    }
}
