//! Error-budget integration tests: exact N/T boundaries, session disable/lock, one-shot re-enable,
//! forced reset and dependency-degradation semantics (`SABSE_PRODUCT_SPEC.md` §3.6/§3.7).

use sabse_modmodel::budget::{
    BudgetConfig, BudgetState, EnableOutcome, ErrorBudget, RecordOutcome, DEFAULT_ERROR_BUDGET_N,
    DEFAULT_ERROR_WINDOW_MS, REENABLE_ERROR_WEIGHT,
};

fn fill_to_disable(budget: &mut ErrorBudget, now: u64) {
    for _ in 0..DEFAULT_ERROR_BUDGET_N {
        let _ = budget.record_error(now);
    }
    assert!(budget.is_disabled());
}

#[test]
fn defaults_match_spec() {
    assert_eq!(DEFAULT_ERROR_BUDGET_N, 3);
    assert_eq!(DEFAULT_ERROR_WINDOW_MS, 10_000);
    assert_eq!(REENABLE_ERROR_WEIGHT, 3);
    let config = BudgetConfig::default();
    assert_eq!(config.max_errors, 3);
    assert_eq!(config.window_ms, 10_000);
    assert_eq!(config.reenable_weight, 3);
    let budget = ErrorBudget::default();
    assert_eq!(budget.state(), BudgetState::Enabled);
    assert!(!budget.is_disabled());
    assert!(!budget.is_locked());
}

#[test]
fn exactly_n_errors_disable_and_n_minus_one_do_not() {
    let mut budget = ErrorBudget::default();
    assert_eq!(
        budget.record_error(0),
        RecordOutcome::Recorded {
            errors_in_window: 1,
            weighted: 1
        }
    );
    assert_eq!(
        budget.record_error(1),
        RecordOutcome::Recorded {
            errors_in_window: 2,
            weighted: 2
        }
    );
    assert!(!budget.is_disabled());
    assert_eq!(
        budget.record_error(2),
        RecordOutcome::Disabled {
            locked: false,
            errors_in_window: 3
        }
    );
    assert_eq!(budget.state(), BudgetState::DisabledUnlocked);
}

#[test]
fn window_edge_is_inclusive() {
    let mut budget = ErrorBudget::default();
    budget.record_error(0);
    budget.record_error(1);
    let outcome = budget.record_error(DEFAULT_ERROR_WINDOW_MS);
    assert!(matches!(
        outcome,
        RecordOutcome::Disabled {
            locked: false,
            errors_in_window: 3
        }
    ));
}

#[test]
fn error_expires_after_window_plus_one() {
    let mut budget = ErrorBudget::default();
    budget.record_error(0);
    budget.record_error(1);
    let outcome = budget.record_error(DEFAULT_ERROR_WINDOW_MS + 1);
    assert_eq!(
        outcome,
        RecordOutcome::Recorded {
            errors_in_window: 2,
            weighted: 2
        }
    );
    assert_eq!(budget.errors_in_window(DEFAULT_ERROR_WINDOW_MS + 1), 2);
}

#[test]
fn errors_while_disabled_are_ignored() {
    let mut budget = ErrorBudget::default();
    fill_to_disable(&mut budget, 1_000);
    assert_eq!(budget.record_error(2_000), RecordOutcome::IgnoredDisabled);
    assert_eq!(budget.state(), BudgetState::DisabledUnlocked);
}

#[test]
fn reenable_once_then_single_error_locks_the_mod() {
    let mut budget = ErrorBudget::default();
    fill_to_disable(&mut budget, 0);
    assert_eq!(budget.enable(1_000), EnableOutcome::Reenabled);
    assert_eq!(budget.state(), BudgetState::ReenabledOnce);
    assert_eq!(budget.errors_in_window(1_000), 0);
    let outcome = budget.record_error(1_500);
    assert_eq!(
        outcome,
        RecordOutcome::Disabled {
            locked: true,
            errors_in_window: 1
        }
    );
    assert!(budget.is_locked());
    assert_eq!(budget.enable(2_000), EnableOutcome::Locked);
    assert_eq!(budget.record_error(2_001), RecordOutcome::IgnoredDisabled);
}

#[test]
fn force_enable_clears_lock_and_restarts_budget() {
    let mut budget = ErrorBudget::default();
    fill_to_disable(&mut budget, 0);
    budget.enable(0);
    budget.record_error(1);
    assert!(budget.is_locked());
    budget.force_enable();
    assert_eq!(budget.state(), BudgetState::Enabled);
    assert_eq!(budget.errors_in_window(1), 0);
    // A fresh budget now needs the full N errors again.
    assert_eq!(
        budget.record_error(10),
        RecordOutcome::Recorded {
            errors_in_window: 1,
            weighted: 1
        }
    );
}

#[test]
fn enable_on_healthy_budget_is_not_disabled() {
    let mut budget = ErrorBudget::default();
    assert_eq!(budget.enable(0), EnableOutcome::NotDisabled);
}

#[test]
fn purge_drops_only_expired_errors() {
    let mut budget = ErrorBudget::default();
    budget.record_error(0);
    budget.record_error(5_000);
    assert_eq!(budget.errors_in_window(15_000), 1);
    budget.purge(15_000);
    assert_eq!(budget.errors_in_window(15_000), 1);
    budget.purge(20_000);
    assert_eq!(budget.errors_in_window(20_000), 0);
}

#[test]
fn dependency_degradation_matches_spec_37() {
    let mut budget = ErrorBudget::default();
    assert!(!budget.is_degraded());
    assert!(budget.mark_dependency_disabled("hud_widget"));
    assert!(!budget.mark_dependency_disabled("hud_widget"));
    assert!(budget.is_degraded());
    assert_eq!(budget.degraded_by().collect::<Vec<_>>(), vec!["hud_widget"]);
    assert!(budget.mark_dependency_disabled("log_helper"));
    assert!(!budget.clear_dependency("hud_widget"));
    assert!(budget.is_degraded());
    assert!(budget.clear_dependency("log_helper"));
    assert!(!budget.is_degraded());
}

#[test]
fn state_tokens_are_stable() {
    assert_eq!(BudgetState::Enabled.as_str(), "enabled");
    assert_eq!(BudgetState::ReenabledOnce.as_str(), "reenabled_once");
    assert_eq!(BudgetState::DisabledUnlocked.as_str(), "disabled_session");
    assert_eq!(BudgetState::DisabledLocked.as_str(), "disabled_locked");
    assert!(!BudgetState::Enabled.is_disabled());
    assert!(BudgetState::DisabledLocked.is_disabled());
    assert!(!BudgetState::DisabledUnlocked.is_locked());
    assert!(BudgetState::DisabledLocked.is_locked());
}

#[test]
fn custom_boundaries_config() {
    let config = BudgetConfig::new(2, 5_000);
    let mut budget = ErrorBudget::new(config);
    assert_eq!(
        budget.record_error(0),
        RecordOutcome::Recorded {
            errors_in_window: 1,
            weighted: 1
        }
    );
    assert_eq!(
        budget.record_error(5_000),
        RecordOutcome::Disabled {
            locked: false,
            errors_in_window: 2
        }
    );
    // Custom window is honoured: the first error at 0 is exactly 5001 ms old for the next session.
    let mut budget = ErrorBudget::new(BudgetConfig::new(2, 5_000));
    budget.record_error(0);
    assert_eq!(
        budget.record_error(5_001),
        RecordOutcome::Recorded {
            errors_in_window: 1,
            weighted: 1
        }
    );
}

#[test]
fn weighted_error_count_is_exposed_after_reenable() {
    let mut budget = ErrorBudget::default();
    fill_to_disable(&mut budget, 0);
    budget.enable(0);
    // One weighted error is below threshold (3 < 3 is false), so it disables; verify the recorded
    // path cannot return below threshold at weight 3 with N=3 (single error already reaches it).
    let outcome = budget.record_error(1);
    assert!(matches!(
        outcome,
        RecordOutcome::Disabled { locked: true, .. }
    ));

    let mut budget = ErrorBudget::new(BudgetConfig {
        max_errors: 4,
        window_ms: 10_000,
        reenable_weight: 3,
    });
    for _ in 0..4 {
        budget.record_error(0);
    }
    assert!(budget.is_disabled());
    budget.enable(0);
    assert_eq!(
        budget.record_error(1),
        RecordOutcome::Recorded {
            errors_in_window: 1,
            weighted: 3
        }
    );
}
