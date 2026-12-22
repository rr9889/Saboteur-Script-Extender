//! Per-mod error budget (product spec §3.6) and dependency-failure health state (§3.7).
//!
//! Contract: a mod is disabled for the session when it produces **N errors inside a rolling T-second
//! window** (defaults N=3, T=10 s; configured by `[safety] error_budget_n` / `error_budget_s`).
//! `sabse.enable` re-enables it **once**; any error after that re-enable counts with weight 3, so a
//! single further error re-disables it **locked**; only a restart or `sabse.enable --force` can reset
//! the lock. Init errors do not enter the budget (they are one-shot, §3.6).
//!
//! Time is **injected** (monotonic milliseconds from the caller). No clocks, no I/O, no engine: the
//! whole state machine is deterministic and unit-tested, including exact N/T boundary cases.

use std::collections::{BTreeSet, VecDeque};

/// Default number of errors inside the window that disables a mod (spec §3.6).
pub const DEFAULT_ERROR_BUDGET_N: u32 = 3;

/// Default rolling window in milliseconds (spec §3.6: T=10 s).
pub const DEFAULT_ERROR_WINDOW_MS: u64 = 10_000;

/// Weight of one error after a session re-enable (spec §3.6: counts 3x).
pub const REENABLE_ERROR_WEIGHT: u32 = 3;

/// Budget configuration; `BudgetConfig::default()` is N=3 / T=10 s / weight 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetConfig {
    /// Errors inside the window that disable the mod (`>= 1`).
    pub max_errors: u32,
    /// Rolling window length in milliseconds (`>= 1`).
    pub window_ms: u64,
    /// Weight of each error after a session re-enable.
    pub reenable_weight: u32,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        BudgetConfig {
            max_errors: DEFAULT_ERROR_BUDGET_N,
            window_ms: DEFAULT_ERROR_WINDOW_MS,
            reenable_weight: REENABLE_ERROR_WEIGHT,
        }
    }
}

impl BudgetConfig {
    /// Construct a config; zero values are clamped to the defaults (a zero budget makes no sense and
    /// must never disable a mod instantly by accident).
    pub fn new(max_errors: u32, window_ms: u64) -> Self {
        BudgetConfig {
            max_errors: max_errors.max(1),
            window_ms: window_ms.max(1),
            reenable_weight: REENABLE_ERROR_WEIGHT,
        }
    }
}

/// Budget state of one mod.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetState {
    /// Running normally.
    Enabled,
    /// Re-enabled once for this session; further errors are weighted.
    ReenabledOnce,
    /// Disabled for the session by the budget; can be re-enabled once.
    DisabledUnlocked,
    /// Disabled and locked (re-enable limit reached); `sabse.enable --force` or restart required.
    DisabledLocked,
}

impl BudgetState {
    /// Stable token for logs/`/list`.
    pub const fn as_str(self) -> &'static str {
        match self {
            BudgetState::Enabled => "enabled",
            BudgetState::ReenabledOnce => "reenabled_once",
            BudgetState::DisabledUnlocked => "disabled_session",
            BudgetState::DisabledLocked => "disabled_locked",
        }
    }

    /// True for both disabled states.
    pub const fn is_disabled(self) -> bool {
        matches!(
            self,
            BudgetState::DisabledUnlocked | BudgetState::DisabledLocked
        )
    }

    /// True when only a forced re-enable (or restart) can retry.
    pub const fn is_locked(self) -> bool {
        matches!(self, BudgetState::DisabledLocked)
    }
}

/// Outcome of recording one error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordOutcome {
    /// Error recorded; the mod stays enabled.
    Recorded {
        /// Errors currently inside the window.
        errors_in_window: u32,
        /// Weighted count used against the threshold (equals `errors_in_window` before a re-enable).
        weighted: u32,
    },
    /// Threshold reached; the mod was disabled for the session.
    Disabled {
        /// True when the re-enable limit is now reached (locked).
        locked: bool,
        /// Errors inside the window at the moment of disabling.
        errors_in_window: u32,
    },
    /// The budget is already disabled; the error was ignored (disabled mods do not run).
    IgnoredDisabled,
}

/// Outcome of a normal `sabse.enable` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnableOutcome {
    /// Was disabled and is now re-enabled once.
    Reenabled,
    /// Re-enable limit reached; use `--force` or restart (spec §3.6).
    Locked,
    /// Mod was not disabled; nothing to do.
    NotDisabled,
}

/// Per-mod error budget + dependency-degradation state.
///
/// One instance per active mod, owned by the mod manager. Time is supplied by the caller so the state
/// machine is fully deterministic (tests use exact timestamps).
#[derive(Clone, Debug)]
pub struct ErrorBudget {
    config: BudgetConfig,
    state: BudgetState,
    errors: VecDeque<u64>,
    degraded_by: BTreeSet<String>,
}

impl Default for ErrorBudget {
    fn default() -> Self {
        Self::new(BudgetConfig::default())
    }
}

impl ErrorBudget {
    /// Fresh budget in [`BudgetState::Enabled`].
    pub fn new(config: BudgetConfig) -> Self {
        ErrorBudget {
            config,
            state: BudgetState::Enabled,
            errors: VecDeque::new(),
            degraded_by: BTreeSet::new(),
        }
    }

    /// The configuration in force.
    pub fn config(&self) -> BudgetConfig {
        self.config
    }

    /// Current budget state.
    pub fn state(&self) -> BudgetState {
        self.state
    }

    /// True when the mod is disabled by the budget.
    pub fn is_disabled(&self) -> bool {
        self.state.is_disabled()
    }

    /// True when the re-enable limit has been reached.
    pub fn is_locked(&self) -> bool {
        self.state.is_locked()
    }

    /// Number of recorded errors that are still inside the rolling window at `now_ms`.
    ///
    /// Window semantics (documented in README; spec §3.6 leaves the edge unspecified): a recorded
    /// error at `t` is inside the window at `now` when `now - t <= window_ms` (inclusive), so an error
    /// exactly `T` milliseconds old still counts. Saturating subtraction keeps pre-epoch/clock-reset
    /// values safe.
    pub fn errors_in_window(&self, now_ms: u64) -> u32 {
        self.errors
            .iter()
            .filter(|&&t| now_ms.saturating_sub(t) <= self.config.window_ms)
            .count() as u32
    }

    /// Record one runtime error at `now_ms`.
    pub fn record_error(&mut self, now_ms: u64) -> RecordOutcome {
        if self.state.is_disabled() {
            return RecordOutcome::IgnoredDisabled;
        }
        self.errors.push_back(now_ms);
        self.purge(now_ms);
        let count = self.errors.len() as u32;
        let weight = if self.state == BudgetState::ReenabledOnce {
            self.config.reenable_weight
        } else {
            1
        };
        let weighted = count.saturating_mul(weight);
        if weighted >= self.config.max_errors {
            let locked = self.state == BudgetState::ReenabledOnce;
            self.state = if locked {
                BudgetState::DisabledLocked
            } else {
                BudgetState::DisabledUnlocked
            };
            RecordOutcome::Disabled {
                locked,
                errors_in_window: count,
            }
        } else {
            RecordOutcome::Recorded {
                errors_in_window: count,
                weighted,
            }
        }
    }

    /// Handle `sabse.enable` (normal, not `--force`). A disabled mod can be re-enabled **once** for the
    /// session; the lock then requires a restart or `sabse.enable --force` (spec §3.6).
    pub fn enable(&mut self, _now_ms: u64) -> EnableOutcome {
        match self.state {
            BudgetState::DisabledUnlocked => {
                self.state = BudgetState::ReenabledOnce;
                self.errors.clear();
                EnableOutcome::Reenabled
            }
            BudgetState::DisabledLocked => EnableOutcome::Locked,
            BudgetState::Enabled | BudgetState::ReenabledOnce => EnableOutcome::NotDisabled,
        }
    }

    /// `sabse.enable --force`: clear the lock and the window (console only; logs a WARN, spec §3.6).
    pub fn force_enable(&mut self) {
        self.state = BudgetState::Enabled;
        self.errors.clear();
    }

    /// Drop errors outside the window (lazy cleanup; callers need not call this — every query and
    /// record already ignores stale entries).
    pub fn purge(&mut self, now_ms: u64) {
        let window = self.config.window_ms;
        while let Some(&front) = self.errors.front() {
            if now_ms.saturating_sub(front) <= window {
                break;
            }
            self.errors.pop_front();
        }
    }

    /// A dependency was disabled/recycled after this mod loaded: the dependent stays ACTIVE but becomes
    /// DEGRADED and receives `mod_disabled(dep)` (spec §3.7). Returns true when newly degraded.
    pub fn mark_dependency_disabled(&mut self, dependency: &str) -> bool {
        self.degraded_by.insert(dependency.to_string())
    }

    /// A previously degraded dependency became available again (reload/enable); returns true if the
    /// mod is no longer degraded.
    pub fn clear_dependency(&mut self, dependency: &str) -> bool {
        self.degraded_by.remove(dependency) && self.degraded_by.is_empty()
    }

    /// True when at least one dependency has been disabled after load (DEGRADED per spec §3.7).
    pub fn is_degraded(&self) -> bool {
        !self.degraded_by.is_empty()
    }

    /// Names of the dependencies currently known to be disabled (sorted).
    pub fn degraded_by(&self) -> impl Iterator<Item = &str> {
        self.degraded_by.iter().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disables_at_exact_n_outside_window_edge() {
        let mut budget = ErrorBudget::default();
        assert_eq!(
            budget.record_error(0),
            RecordOutcome::Recorded {
                errors_in_window: 1,
                weighted: 1
            }
        );
        assert_eq!(
            budget.record_error(100),
            RecordOutcome::Recorded {
                errors_in_window: 2,
                weighted: 2
            }
        );
        // 9_999 ms after the first error: still inside the inclusive 10_000 ms window.
        assert_eq!(
            budget.record_error(9_999),
            RecordOutcome::Disabled {
                locked: false,
                errors_in_window: 3
            }
        );
        assert_eq!(budget.state(), BudgetState::DisabledUnlocked);
    }

    #[test]
    fn exact_window_boundary_is_inclusive() {
        let mut budget = ErrorBudget::default();
        budget.record_error(0);
        budget.record_error(1);
        // Exactly T after the first error: inclusive window still counts it.
        let outcome = budget.record_error(DEFAULT_ERROR_WINDOW_MS);
        assert_eq!(
            outcome,
            RecordOutcome::Disabled {
                locked: false,
                errors_in_window: 3
            }
        );
    }

    #[test]
    fn first_error_expires_one_ms_after_boundary() {
        let mut budget = ErrorBudget::default();
        budget.record_error(0);
        budget.record_error(1);
        let now = DEFAULT_ERROR_WINDOW_MS + 1; // error at 0 is outside now (T+1 old)
        let outcome = budget.record_error(now);
        assert_eq!(
            outcome,
            RecordOutcome::Recorded {
                errors_in_window: 2,
                weighted: 2
            }
        );
        assert_eq!(budget.state(), BudgetState::Enabled);
    }

    #[test]
    fn errors_after_disabled_are_ignored() {
        let mut budget = ErrorBudget::default();
        for _ in 0..3 {
            budget.record_error(0);
        }
        assert!(budget.is_disabled());
        assert_eq!(budget.record_error(1_000), RecordOutcome::IgnoredDisabled);
    }

    #[test]
    fn reenable_once_then_single_error_locks() {
        let mut budget = ErrorBudget::default();
        for _ in 0..3 {
            budget.record_error(0);
        }
        assert_eq!(budget.enable(1_000), EnableOutcome::Reenabled);
        assert_eq!(budget.state(), BudgetState::ReenabledOnce);
        let outcome = budget.record_error(2_000);
        assert_eq!(
            outcome,
            RecordOutcome::Disabled {
                locked: true,
                errors_in_window: 1
            }
        );
        assert!(budget.is_locked());
        assert_eq!(budget.enable(3_000), EnableOutcome::Locked);
    }

    #[test]
    fn force_enable_resets_lock_and_window() {
        let mut budget = ErrorBudget::default();
        for _ in 0..3 {
            budget.record_error(0);
        }
        budget.enable(0);
        budget.record_error(1);
        assert!(budget.is_locked());
        budget.force_enable();
        assert_eq!(budget.state(), BudgetState::Enabled);
        assert_eq!(budget.errors_in_window(1), 0);
        let mut budget2 = ErrorBudget::default();
        for _ in 0..3 {
            budget2.record_error(0);
        }
        assert_eq!(budget2.enable(0), EnableOutcome::Reenabled);
        assert_eq!(budget2.enable(0), EnableOutcome::NotDisabled);
    }

    #[test]
    fn dependency_degradation_is_tracked() {
        let mut budget = ErrorBudget::default();
        assert!(!budget.is_degraded());
        assert!(budget.mark_dependency_disabled("hud_widget"));
        assert!(!budget.mark_dependency_disabled("hud_widget"));
        assert!(budget.is_degraded());
        assert_eq!(budget.degraded_by().collect::<Vec<_>>(), vec!["hud_widget"]);
        assert!(budget.clear_dependency("hud_widget"));
        assert!(!budget.is_degraded());
    }

    #[test]
    fn config_clamps_zero_values() {
        let config = BudgetConfig::new(0, 0);
        assert_eq!(config.max_errors, 1);
        assert_eq!(config.window_ms, 1);
        assert_eq!(config.reenable_weight, REENABLE_ERROR_WEIGHT);
    }
}
