//! Hook seam and detour-chain semantics (M0.10), **no machine-code patching in M0**.
//!
//! The real install (MinHook / a hand-rolled trampoline) is deferred to M1 and is gated by the frozen
//! decision D3b/E8 (coexistence with the installed `sab_asi`). What M0 can and must prove offline is the
//! **contract** every hook will rely on:
//! - a site is only hooked after its expected bytes were verified (the build gate does this);
//! - multiple layers compose in a deterministic order;
//! - a layer may call the next one, skip it entirely, or replace the result;
//! - re-entrant callbacks are detected by a guard the wrappers use;
//! - a failed install reports the exact site/reason and never leaves a half-installed layer.
//!
//! This module is pure; tests exercise the contract with ordinary Rust functions.

use std::cell::Cell;

use crate::buildgate::SignatureCheck;

/// Metadata for one hook site (frozen catalogue supplies VA + expected bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookSite {
    pub name: String,
    pub va: u32,
    pub signature: SignatureCheck,
}

/// One layer in a detour chain. `next` invokes the next inner layer (or the original function).
pub type Layer<R> = fn(u32, &dyn Fn(u32) -> R) -> R;

/// A deterministic, pure detour chain (the M0 stand-in for a trampoline; M1 maps it to machine code).
pub struct DetourChain<R> {
    base: fn(u32) -> R,
    layers: Vec<Layer<R>>,
}

impl<R> DetourChain<R> {
    pub fn new(base: fn(u32) -> R) -> Self {
        Self {
            base,
            layers: Vec::new(),
        }
    }

    pub fn add_layer(&mut self, layer: Layer<R>) {
        self.layers.push(layer);
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Call the chain: `layers[0]` is outermost, then `layers[1]`, ..., then `base`.
    pub fn call(&self, arg: u32) -> R {
        invoke(self.base, &self.layers, 0, arg)
    }
}

fn invoke<R>(base: fn(u32) -> R, layers: &[Layer<R>], index: usize, arg: u32) -> R {
    if index >= layers.len() {
        return base(arg);
    }
    let next = |a: u32| invoke(base, layers, index + 1, a);
    (layers[index])(arg, &next)
}

/// Re-entrancy guard used by hook wrappers: the engine can call a hooked function while an earlier call is
/// still on the stack. Nested entries are allowed up to `max_depth`; beyond that the guard refuses, which is
/// the deterministic "runaway recursion" policy. Not thread-safe on purpose: hooks run on the game thread.
#[derive(Debug)]
pub struct ReentrancyGuard {
    depth: Cell<u32>,
    max_depth: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardError {
    TooDeep,
}

impl ReentrancyGuard {
    pub fn new(max_depth: u32) -> Self {
        Self {
            depth: Cell::new(0),
            max_depth: max_depth.max(1),
        }
    }

    /// Enter one nested level; the returned token exits on drop.
    pub fn enter(&self) -> Result<GuardToken<'_>, GuardError> {
        if self.depth.get() >= self.max_depth {
            return Err(GuardError::TooDeep);
        }
        self.depth.set(self.depth.get() + 1);
        Ok(GuardToken { guard: self })
    }

    pub fn depth(&self) -> u32 {
        self.depth.get()
    }
}

#[derive(Debug)]
pub struct GuardToken<'a> {
    guard: &'a ReentrancyGuard,
}

impl Drop for GuardToken<'_> {
    fn drop(&mut self) {
        self.guard
            .depth
            .set(self.guard.depth.get().saturating_sub(1));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    /// The site's expected bytes were not supplied / cannot be checked outside the build gate.
    NoSignature,
    /// The site is already owned by another module (coexistence rule, D3b/E8).
    AlreadyOwned { site: String },
}

/// Plan-only installer: validates and records what M1 would install. Never patches memory.
#[derive(Debug, Default)]
pub struct InstallPlan {
    installed: Vec<HookSite>,
}

impl InstallPlan {
    pub fn plan(&mut self, site: HookSite) -> Result<(), InstallError> {
        if site.signature.expected.is_empty() {
            return Err(InstallError::NoSignature);
        }
        if self.installed.iter().any(|s| s.va == site.va) {
            return Err(InstallError::AlreadyOwned { site: site.name });
        }
        self.installed.push(site);
        Ok(())
    }

    pub fn sites(&self) -> &[HookSite] {
        &self.installed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(x: u32) -> u32 {
        x * 2
    }
    fn add_one(x: u32, next: &dyn Fn(u32) -> u32) -> u32 {
        next(x) + 1
    }
    fn times_three(x: u32, next: &dyn Fn(u32) -> u32) -> u32 {
        next(x) * 3
    }
    fn replace_with_42(_x: u32, _next: &dyn Fn(u32) -> u32) -> u32 {
        42
    }
    fn skip_and_return(x: u32, _next: &dyn Fn(u32) -> u32) -> u32 {
        x
    }

    #[test]
    fn chain_order_and_results() {
        let mut c = DetourChain::new(base);
        assert_eq!(c.call(5), 10, "no layers = original");
        c.add_layer(add_one);
        assert_eq!(c.call(5), 11, "base(5)=10 +1");
        c.add_layer(times_three);
        // layers[0] (add_one) is outermost, then times_three, then base: 5*2=10, *3=30, +1=31
        assert_eq!(c.call(5), 31);
        assert_eq!(c.layer_count(), 2);
    }

    #[test]
    fn layer_can_skip_original() {
        let mut c = DetourChain::new(base);
        c.add_layer(skip_and_return);
        assert_eq!(c.call(7), 7);
    }

    #[test]
    fn layer_can_replace_result() {
        let mut c = DetourChain::new(base);
        c.add_layer(replace_with_42);
        assert_eq!(c.call(7), 42);
    }

    #[test]
    fn reentrancy_guard_semantics() {
        let g = ReentrancyGuard::new(2);
        let t1 = g.enter().unwrap();
        assert_eq!(g.depth(), 1);
        let t2 = g.enter().unwrap();
        assert_eq!(g.depth(), 2);
        assert_eq!(g.enter().unwrap_err(), GuardError::TooDeep);
        drop(t2);
        drop(t1);
        assert_eq!(g.depth(), 0);
        let _t = g.enter().unwrap();
        assert_eq!(g.depth(), 1);
    }

    #[test]
    fn install_plan_validates_signatures_and_ownership() {
        let sig = SignatureCheck {
            name: "publish".into(),
            va: 0x6f8a90,
            expected: vec![0x53, 0x55],
            required: true,
        };
        let site = HookSite {
            name: "publish".into(),
            va: 0x6f8a90,
            signature: sig.clone(),
        };
        let mut plan = InstallPlan::default();
        assert!(plan.plan(site.clone()).is_ok());
        assert_eq!(plan.sites().len(), 1);
        assert_eq!(
            plan.plan(site).unwrap_err(),
            InstallError::AlreadyOwned {
                site: "publish".into()
            }
        );

        let unsigned = HookSite {
            name: "no-sig".into(),
            va: 0x1234,
            signature: SignatureCheck {
                name: "no-sig".into(),
                va: 0x1234,
                expected: vec![],
                required: true,
            },
        };
        assert_eq!(
            InstallPlan::default().plan(unsigned).unwrap_err(),
            InstallError::NoSignature
        );
    }
}
