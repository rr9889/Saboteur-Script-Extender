//! SABSE offline fake host — **stock Lua 5.1.0 with `lua_Number = float` + a synthetic engine `_G`**.
//!
//! Owner: `m0-fakehost` lane (M0.6, extended for M1-offline integration). This is the integration
//! surface that makes the whole SABSE Lua layer testable without The Saboteur: it links the
//! provenance-pinned stock Lua 5.1.0 source compiled with the game's exact numeric ABI
//! (`lua_Number = float`, 8-byte `TValue`, 32-bit `size_t`), opens the stock libraries
//! (`luaL_openlibs`, `debug` included), publishes a synthetic 26-table / 898-binding `_G` generated
//! from the frozen catalogue (`sabse-catalogue`), and drives the **real** core seams
//! (`sabse_core::boot`, `catalogue_glue`, `bindings`, `vm`, `exec`, `modman`) against it.
//!
//! Commands: `selftest` (M0.6 ABI/golden/error checks), `smoke` (M1-offline core integration),
//! `run`, `dump-loaders`, `abi`.
//!
//! See `README.md` and `sabse/docs/M1_OFFLINE_INTEGRATION.md` for the mapping to the game VM and the
//! explicit non-claims (no engine, no game, no thunks/allocator/LTCG/hooks).
//!
//! Module map:
//! - [`lua`] — documented raw FFI + RAII `Lua` wrapper (stack discipline, protected calls)
//! - [`abi`] — C-level ABI probes and float/stack/re-entrancy checks
//! - [`catalogue`] — build-time-generated 26 tables / 898 binding names + catalogue invariants
//! - [`synthetic`] — synthetic `_G` publisher and Lua-side verification (898/898)
//! - [`vm`] — chunk execution with the C-side `debug.traceback` errfunc, loader dump, script checks
//! - [`smoke`] — M1-offline integration of the real SABSE core seams against this fake VM
//! - [`vendor`] — runtime re-verification of the vendored Lua source digests
//! - [`check`], [`sha256`], [`selftest`] — check collector, SHA-256, full suites

#![deny(unsafe_op_in_unsafe_fn)]

pub mod abi;
pub mod catalogue;
pub mod check;
pub mod lua;
pub mod selftest;
pub mod sha256;
pub mod smoke;
pub mod synthetic;
pub mod vendor;
pub mod vm;

/// Version of the fake host crate.
pub const FAKEHOST_VERSION: &str = env!("CARGO_PKG_VERSION");

/// One-line description of the Lua ABI the fake host reproduces (frozen facts).
pub const GAME_LUA_ABI: &str = "stock Lua 5.1.0, lua_Number=float (4 B), TValue=8 B, lua_Integer=4 B, size_t=32-bit, luaL_openlibs incl. debug, 40-slot stack budget";

/// Version of the SABSE core crate this host links against (`rlib` form for offline testing).
pub fn sabse_core_version() -> &'static str {
    sabse_core::SABSE_VERSION
}

/// Whether the upstream `sabse-catalogue` crate exposes its generated tables (M0.5 owner).
///
/// `build.rs` requires this to be `true`: the synthetic `_G` is generated from
/// `sabse_catalogue::tables()`/`bindings()` (D6: the catalogue is the single source of truth for
/// engine facts), with the crate's provenance SHA-256 cross-checked against FREEZE.md.
pub fn catalogue_crate_populated() -> bool {
    sabse_catalogue::is_populated()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_metadata_is_exposed() {
        assert_eq!(FAKEHOST_VERSION, env!("CARGO_PKG_VERSION"));
        assert!(GAME_LUA_ABI.contains("Lua 5.1.0"));
        assert!(GAME_LUA_ABI.contains("lua_Number=float"));
        assert!(!sabse_core_version().is_empty());
        assert!(
            catalogue_crate_populated(),
            "M0.5 catalogue must be populated"
        );
    }
}
