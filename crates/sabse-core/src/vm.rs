//! VM service seam: generation counter and publish/teardown lifecycle (M0.5/M1).
//!
//! Frozen model: each engine `Init` invocation allocates a fresh wrapper+VM and calls publish
//! (`0x6f8a90`); a script-system teardown (`FUN_006fb000`) exists and the loader-splice flag is once-only
//! (research `02-game-scripting.md` §2, `REPORT2.md` A4). The **per-level cadence is OPEN (E3b)**, so SABSE
//! must be correct under: publish-only sequences, teardown+publish, manager re-creation, and unchanged VM.
//!
//! This module is pure: it tracks the generation and answers whether work may run; it never holds or
//! dereferences a `lua_State` (that pointer stays on the game thread in M1).

/// Lifecycle state observed by the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmState {
    /// No VM has been published yet (before the first level load).
    NotReady,
    /// A VM is published and usable.
    Ready,
    /// The script system is shutting down/suspended; no engine calls allowed.
    Suspended,
    /// VM was replaced/closed; only a new publish may re-enable work.
    TornDown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleEvent {
    pub kind: LifecycleKind,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleKind {
    Published,
    Suspended,
    Teardown,
}

/// Pure lifecycle/generation tracker. The M1 hook wrapper calls these from the game thread only.
#[derive(Debug)]
pub struct VmService {
    state: VmState,
    generation: u64,
    publish_count: u64,
    teardown_count: u64,
    max_generation: u64,
}

impl Default for VmService {
    fn default() -> Self {
        Self::new()
    }
}

impl VmService {
    pub fn new() -> Self {
        Self {
            state: VmState::NotReady,
            generation: 0,
            publish_count: 0,
            teardown_count: 0,
            max_generation: 64,
        }
    }

    pub fn with_max_generation(max: u64) -> Self {
        Self {
            max_generation: max.max(1),
            ..Self::new()
        }
    }

    pub fn state(&self) -> VmState {
        self.state
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn publish_count(&self) -> u64 {
        self.publish_count
    }
    pub fn teardown_count(&self) -> u64 {
        self.teardown_count
    }

    /// The engine published a VM (hook `0x6f8a90` after the original call). Starts a new generation.
    pub fn on_publish(&mut self) -> LifecycleEvent {
        self.publish_count = self.publish_count.saturating_add(1);
        self.generation = self.generation.saturating_add(1);
        if self.generation >= self.max_generation {
            // Defensive: a runaway publication loop must not overflow; log-worthy but kept usable.
            self.generation = 1;
        }
        self.state = VmState::Ready;
        LifecycleEvent {
            kind: LifecycleKind::Published,
            generation: self.generation,
        }
    }

    /// Engine suspended script execution (suspend counter raised).
    pub fn on_suspended(&mut self) -> LifecycleEvent {
        if self.state == VmState::Ready {
            self.state = VmState::Suspended;
        }
        LifecycleEvent {
            kind: LifecycleKind::Suspended,
            generation: self.generation,
        }
    }

    /// Engine resumes script execution.
    pub fn on_resumed(&mut self) {
        if self.state == VmState::Suspended {
            self.state = VmState::Ready;
        }
    }

    /// Script-system teardown observed (e.g. a publish that found torn-down registries). Work is refused
    /// until the next publish; the generation is **not** bumped (nothing valid exists to run).
    pub fn on_teardown(&mut self) -> LifecycleEvent {
        self.teardown_count = self.teardown_count.saturating_add(1);
        self.state = VmState::TornDown;
        LifecycleEvent {
            kind: LifecycleKind::Teardown,
            generation: self.generation,
        }
    }

    /// May core code execute Lua / call engine bindings right now?
    pub fn can_execute(&self) -> bool {
        self.state == VmState::Ready
    }

    /// True if a queued item stamped with `generation` is still valid.
    pub fn accepts(&self, generation: u64) -> bool {
        self.can_execute() && generation == self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_service_is_not_ready() {
        let v = VmService::new();
        assert_eq!(v.state(), VmState::NotReady);
        assert!(!v.can_execute());
        assert_eq!(v.generation(), 0);
    }

    #[test]
    fn publish_starts_new_generation() {
        let mut v = VmService::new();
        let e1 = v.on_publish();
        assert_eq!(e1.kind, LifecycleKind::Published);
        assert_eq!(e1.generation, 1);
        assert!(v.can_execute());
        assert!(v.accepts(1));
        assert!(!v.accepts(0));
        let e2 = v.on_publish();
        assert_eq!(e2.generation, 2);
        assert!(!v.accepts(1), "stale generation refused");
        assert!(v.accepts(2));
    }

    #[test]
    fn suspend_blocks_execution_and_resume_restores() {
        let mut v = VmService::new();
        v.on_publish();
        v.on_suspended();
        assert!(!v.can_execute());
        assert_eq!(v.state(), VmState::Suspended);
        v.on_resumed();
        assert!(v.can_execute());
    }

    #[test]
    fn teardown_requires_new_publish() {
        let mut v = VmService::new();
        v.on_publish();
        let t = v.on_teardown();
        assert_eq!(t.kind, LifecycleKind::Teardown);
        assert_eq!(t.generation, 1);
        assert!(!v.can_execute());
        assert!(!v.accepts(1));
        v.on_publish();
        assert!(v.can_execute());
        assert!(v.accepts(2));
        assert_eq!(v.publish_count(), 2);
        assert_eq!(v.teardown_count(), 1);
    }

    #[test]
    fn generation_wraps_defensively() {
        let mut v = VmService::with_max_generation(2);
        v.on_publish();
        v.on_publish();
        // second publish hits the cap and wraps to 1; never 0 (0 = "no generation")
        assert_eq!(v.generation(), 1);
        assert!(v.can_execute());
    }
}
