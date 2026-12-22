//! Pure, testable SABSE model layer: mod manifests, deterministic load order, dependency graph,
//! per-mod error budget, console grammar and command registry, log formatting.
//!
//! **No Win32, no Lua, no engine, no I/O.** Everything here is a pure state machine tested by unit
//! tests; `sabse-core` wires it to the real environment later.
//!
//! M0 owner: `m0-modmodel` lane. Contract:
//! `sabse-research/external-prior-art/SABSE_PRODUCT_SPEC.md` (§2 manifest + validation E000–E040,
//! §3 lifecycle/isolation/error budget, §4 console grammar, §5 log/safe-mode contracts), with frozen
//! decisions in `sabse-research/04-architecture.md` (D8 mod layer, D10 events) and `FREEZE.md`.
//!
//! Module map:
//! - [`errors`] — stable error-code register (E000–E040) + message/diagnostic helpers
//! - [`manifest`] — strict-subset `manifest.lua` data-form parser + typed manifest + field validator
//! - [`loadorder`] — discovery filtering, dependency graph, cycle detection, deterministic order
//! - [`budget`] — per-mod rolling error budget, session disable/lock, re-enable semantics
//! - [`console`] — console tokenizer/grammar, command registry, help rendering, headless files
//! - [`logfmt`] — log-line builders, safe-mode state machine, `about` report, crash breadcrumb
//!
//! Constraints (frozen): zero external crates, `#![forbid(unsafe_code)]`, deterministic output, no
//! allocations beyond `std`.

#![forbid(unsafe_code)]

pub mod budget;
pub mod console;
pub mod errors;
pub mod loadorder;
pub mod logfmt;
pub mod manifest;

/// Crate schema version for the model types (bump on breaking type changes).
pub const MODEL_SCHEMA_VERSION: u32 = 1;

/// SABSE core API version this model implements (`apiVersion == 1` for v0.1).
pub const MODEL_API_VERSION: u32 = 1;

/// Lifecycle states of a mod, per product spec §3.1. The model crates report these; the core drives
/// the transitions that need the engine (LOADING/ACTIVE/ERROR/RELOADING).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModState {
    /// Directory lacks `manifest.lua` (debug log only).
    Ignored,
    /// Discovered, not yet validated.
    Discovered,
    /// Manifest validated.
    Validated,
    /// Ordered for startup loading.
    Ordered,
    /// Entry chunk is running.
    Loading,
    /// Loaded and registered.
    Active,
    /// Entry/init failed; dependents are blocked.
    Error,
    /// Dependency failed/cycle/conflict; never executed.
    Blocked,
    /// Validation failed; never executed.
    Rejected,
    /// Disabled by `state/disabled.txt` or `sabse.disable`.
    DisabledUser,
    /// Disabled by the error budget for this session.
    DisabledSession,
}

impl ModState {
    /// Stable lowercase token used in logs and `/list` (product spec §3.1/§4.3).
    pub const fn as_str(self) -> &'static str {
        match self {
            ModState::Ignored => "ignored",
            ModState::Discovered => "discovered",
            ModState::Validated => "validated",
            ModState::Ordered => "ordered",
            ModState::Loading => "loading",
            ModState::Active => "active",
            ModState::Error => "error",
            ModState::Blocked => "blocked",
            ModState::Rejected => "rejected",
            ModState::DisabledUser => "disabled_user",
            ModState::DisabledSession => "disabled_session",
        }
    }

    /// True when the mod is expected to have running code (for `/list` filters and dependency checks).
    pub const fn is_runnable(self) -> bool {
        matches!(self, ModState::Active)
    }

    /// True when this state prevents a dependent from loading (spec §3.7).
    pub const fn blocks_dependents(self) -> bool {
        matches!(
            self,
            ModState::Blocked
                | ModState::Rejected
                | ModState::Error
                | ModState::DisabledUser
                | ModState::DisabledSession
        )
    }
}

/// M0 acceptance marker: the model crate is populated (was `false` in the scaffold stub).
pub const fn is_populated() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_is_populated_and_versioned() {
        assert!(is_populated());
        assert_eq!(MODEL_SCHEMA_VERSION, 1);
        assert_eq!(MODEL_API_VERSION, 1);
    }

    #[test]
    fn state_tokens_are_stable() {
        assert_eq!(ModState::Active.as_str(), "active");
        assert_eq!(ModState::DisabledSession.as_str(), "disabled_session");
        assert_eq!(ModState::DisabledUser.as_str(), "disabled_user");
        assert!(ModState::Active.is_runnable());
        assert!(!ModState::Blocked.is_runnable());
        assert!(ModState::Error.blocks_dependents());
        assert!(!ModState::Active.blocks_dependents());
    }
}
