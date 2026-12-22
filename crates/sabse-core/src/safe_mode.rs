//! Safe-mode decision (frozen contract: product spec §5.4, §6.1 `safety.safe_mode`/`auto_safe_after`).
//!
//! Safe mode = core loads and logs, **all mods are disabled**, and the reason is surfaced in the log and
//! in `sabse.about`. It is entered when:
//!   - forced in config (`safe_mode = 1`), or
//!   - the sentinel file `<game>/SABSE/SABSE.safe` exists (user-created recovery), or
//!   - the previous run ended without a clean-shutdown marker (crash recovery), or
//!   - `auto_safe_after > 0` and the last N consecutive runs were dirty.
//!
//! Pure state machine: the caller supplies the persisted state and receives a decision; the persistence
//! (breadcrumb file / sentinel) is tested in `diag`.

/// Why safe mode is (not) active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafeModeReason {
    Off,
    ForcedByConfig,
    SentinelFilePresent,
    PreviousRunDidNotShutDownCleanly,
    TooManyConsecutiveDirtyRuns,
}

/// The persisted state read at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PersistedState {
    /// True when the last run wrote the clean-shutdown marker (or there was no previous run).
    pub previous_run_clean: bool,
    /// Number of consecutive runs that ended dirty (persisted by the core in its state file).
    pub consecutive_dirty_runs: u32,
    /// True when `<game>/SABSE/SABSE.safe` exists.
    pub sentinel_present: bool,
}

/// Configuration inputs (subset of `config::SafetyCfg` needed here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SafeModeConfig {
    pub force_safe_mode: bool,
    /// 0 = never auto-enter safe mode; N = enter after N consecutive dirty runs.
    pub auto_safe_after: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub active: bool,
    pub reason: SafeModeReason,
    /// Human-readable line for the log/`about`.
    pub message: String,
}

impl Decision {
    fn off() -> Self {
        Self {
            active: false,
            reason: SafeModeReason::Off,
            message: "normal mode".into(),
        }
    }

    fn on(reason: SafeModeReason, message: impl Into<String>) -> Self {
        Self {
            active: true,
            reason,
            message: message.into(),
        }
    }

    /// New value of `consecutive_dirty_runs` to persist: reset on a clean previous run, capped at `u32::MAX`.
    pub fn next_dirty_counter(&self, state: &PersistedState) -> u32 {
        if state.previous_run_clean {
            0
        } else {
            state.consecutive_dirty_runs.saturating_add(1)
        }
    }
}

/// Decide whether this run starts in safe mode (and why). Precedence: forced > sentinel > dirty >
/// consecutive-dirty threshold.
///
/// `state.consecutive_dirty_runs` is the number of **completed** consecutive runs that ended without the
/// clean-shutdown marker (the core persists it; this function is pure).
pub fn decide(cfg: &SafeModeConfig, state: &PersistedState) -> Decision {
    if cfg.force_safe_mode {
        return Decision::on(
            SafeModeReason::ForcedByConfig,
            "safe mode forced by config (safety.safe_mode = 1)",
        );
    }
    if state.sentinel_present {
        return Decision::on(
            SafeModeReason::SentinelFilePresent,
            "safe mode: SABSE/SABSE.safe sentinel present (delete it to return to normal mode)",
        );
    }
    if !state.previous_run_clean {
        if cfg.auto_safe_after > 0 && state.consecutive_dirty_runs >= cfg.auto_safe_after {
            return Decision::on(
                SafeModeReason::TooManyConsecutiveDirtyRuns,
                format!(
                    "safe mode: {} consecutive runs did not shut down cleanly (auto_safe_after = {})",
                    state.consecutive_dirty_runs, cfg.auto_safe_after
                ),
            );
        }
        // One crash does not force safe mode unless auto_safe_after says so; log it and continue.
        return Decision::off();
    }
    Decision::off()
}

/// Full summary line for the startup log (always emitted, on or off).
pub fn startup_line(decision: &Decision) -> String {
    if decision.active {
        format!("safe mode ACTIVE: {}", decision.message)
    } else {
        "safe mode OFF: normal mode".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(prev_clean: bool, dirty: u32, sentinel: bool) -> PersistedState {
        PersistedState {
            previous_run_clean: prev_clean,
            consecutive_dirty_runs: dirty,
            sentinel_present: sentinel,
        }
    }

    fn cfg(force: bool, auto_after: u32) -> SafeModeConfig {
        SafeModeConfig {
            force_safe_mode: force,
            auto_safe_after: auto_after,
        }
    }

    #[test]
    fn normal_run_is_off() {
        let d = decide(&cfg(false, 2), &state(true, 0, false));
        assert!(!d.active);
        assert_eq!(d.reason, SafeModeReason::Off);
        assert!(startup_line(&d).contains("OFF"));
    }

    #[test]
    fn forced_by_config_wins() {
        let d = decide(&cfg(true, 0), &state(true, 0, false));
        assert!(d.active);
        assert_eq!(d.reason, SafeModeReason::ForcedByConfig);
    }

    #[test]
    fn sentinel_wins_over_dirty() {
        let d = decide(&cfg(false, 2), &state(false, 5, true));
        assert!(d.active);
        assert_eq!(d.reason, SafeModeReason::SentinelFilePresent);
    }

    #[test]
    fn auto_safe_threshold_boundaries() {
        // auto_safe_after = 2 with one completed dirty run: still normal.
        let d = decide(&cfg(false, 2), &state(false, 1, false));
        assert!(!d.active, "one completed dirty run is not enough");
        // two completed consecutive dirty runs -> safe mode.
        let d = decide(&cfg(false, 2), &state(false, 2, false));
        assert!(d.active);
        assert_eq!(d.reason, SafeModeReason::TooManyConsecutiveDirtyRuns);
        // auto_safe_after = 0 means never.
        let d = decide(&cfg(false, 0), &state(false, 99, false));
        assert!(!d.active);
        // auto_safe_after = 1: one completed dirty run triggers the next start.
        let d = decide(&cfg(false, 1), &state(false, 1, false));
        assert!(d.active);
    }

    #[test]
    fn dirty_counter_resets_on_clean() {
        let d = decide(&cfg(false, 2), &state(true, 5, false));
        assert!(!d.active);
        assert_eq!(d.next_dirty_counter(&state(true, 5, false)), 0);
        assert_eq!(d.next_dirty_counter(&state(false, 1, false)), 2);
        assert_eq!(
            d.next_dirty_counter(&state(false, u32::MAX, false)),
            u32::MAX
        );
    }
}
