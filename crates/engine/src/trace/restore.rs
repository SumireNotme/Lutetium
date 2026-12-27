//! Cross-check both the declared decision and the observer's own history.
//! A mismatch between readers alone may reflect a missed foreground change.
use super::*;
use crate::history::Route;

impl Analyzer {
    pub(super) fn restore(&mut self, e: &Event) {
        let (s, id, t) = (e.s, e.id, e.ms);
        let kind = e.kind.as_ref();
        if matches!(kind, "history_failed" | "obs_history_failed") {
            self.note(t, "uncertain.history_unavailable", id);
        }
        let Some(entry) = s.entry else { return }; // Legacy traces
        if !matches!(
            kind,
            "dispatch" | "entry_probe_fallback" | "attempt" | "confirmed" | "cancel" | "busy"
        ) {
            return;
        }
        let restore = entry.route == Route::Restore;
        let expected = if restore { entry.saved } else { entry.hover };
        if kind != "cancel"
            && (expected == 0
                || expected != s.target
                || s.mode != Mode::RestoreOnEntry
                || (kind == "confirmed" && s.fg != expected))
        {
            self.note(
                t,
                if restore {
                    "error.wrong_restore"
                } else {
                    "error.wrong_fallback"
                },
                id,
            );
        }
        if kind == "confirmed" {
            if s.fg == expected && s.target == expected {
                self.note(
                    t,
                    if restore {
                        "worker.restored"
                    } else {
                        "worker.fallback"
                    },
                    id,
                );
            }
            return;
        }
        if kind == "attempt" {
            return;
        }
        if kind == "cancel" {
            if restore && s.fg == expected && s.blockers == 0 {
                self.note(t, "normal.already_active", id);
            }
            return;
        }
        self.note(
            t,
            match entry.route {
                Route::Restore => "entry.restore",
                Route::Empty => "fallback.empty",
                Route::Minimized => "fallback.minimized",
                Route::Closed => "fallback.closed",
                Route::Moved => "fallback.moved",
                Route::Reused => "fallback.reused",
                Route::Unavailable => "fallback.unavailable",
                Route::Hung => "fallback.hung",
                Route::Untracked => "fallback.untracked",
                Route::Probe => "fallback.probe",
            },
            id,
        );
        if self.basic || kind != "dispatch" {
            return;
        }
        let observed = self
            .prev
            .as_ref()
            .filter(|p| {
                t.abs_diff(p.ms) <= 60
                    && p.s.monitor == s.monitor
                    && p.s.fg == s.fg
                    && p.s.blockers == 0
            })
            .and_then(|p| p.s.entry);
        let Some(physical) = observed else {
            self.note(t, "uncertain.entry_history", id);
            return;
        };
        // Derive the expected HWND independently of either reader's target.
        let saved = physical.route == Route::Restore;
        let candidate = if saved {
            physical.saved
        } else {
            physical.hover
        };
        if candidate == s.target && saved == restore {
            self.note(
                t,
                if saved {
                    "observed.restore_choice"
                } else {
                    "observed.fallback_choice"
                },
                id,
            );
        } else {
            self.note(t, "uncertain.entry_history", id);
        }
    }
}
