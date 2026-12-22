//! Composed `selftest` suite for the offline fake Lua host (M0.6 acceptance).
//!
//! The suite is deterministic and game-free. It verifies, in order:
//!
//! 1. host environment + crate wiring (`sabse-core`, `sabse-catalogue`, `sabse-modmodel` linked),
//! 2. the game's Lua ABI (C-level sizes/offsets, pinned 5.1.0 constants),
//! 3. float behaviour (`lua_Number=float`: bit-exact round-trips, `2^24` boundary, NaN/Inf, `%.7g`),
//! 4. the 40-slot stack budget and protected-call re-entrancy,
//! 5. stock `luaL_openlibs` surface + minimal script execution,
//! 6. the error/traceback path (C-side `errfunc` and the frozen Lua-side recipe),
//! 7. the synthetic 26-table / 898-binding `_G` published into a real stock Lua 5.1.0 VM,
//! 8. the frozen catalogue provenance and the vendored Lua source digests.
//!
//! Output format (machine-readable): one `[ok]`/`[FAIL]` line per check, then `PASS <n>` / `FAIL <n>`.

use crate::check::CheckList;
use crate::lua::Lua;
use crate::{abi, catalogue, synthetic, vendor, vm};

/// Run the full selftest. Returns the collected checks; `is_ok()` means PASS.
pub fn run() -> CheckList {
    let mut all = CheckList::new();

    // 1. Environment / crate wiring.
    let mut env = CheckList::new();
    env.check_eq(
        "env: host process is 32-bit (i686 WoW64)",
        core::mem::size_of::<usize>(),
        4,
    );
    env.check(
        true,
        "env: linked SABSE crates",
        format!(
            "sabse-core {} ; sabse-catalogue populated={} ; sabse-modmodel populated={} (schema {})",
            crate::sabse_core_version(),
            crate::catalogue_crate_populated(),
            sabse_modmodel::is_populated(),
            sabse_modmodel::MODEL_SCHEMA_VERSION
        ),
    );
    env.check(
        true,
        "env: crate versions",
        format!(
            "sabse-fakehost {} ; vendored Lua: {}",
            crate::FAKEHOST_VERSION,
            vendor::LUA_UPSTREAM
        ),
    );
    all.append(env);

    // 2. ABI facts (C compiler probes + Rust side + pinned 5.1.0 constants).
    all.append(abi::static_checks());
    let facts = abi::AbiFacts::probe();
    all.append(facts.checks());

    // 8b (cheap, no Lua state needed): vendor + catalogue provenance.
    all.append(vendor::integrity_checks());
    all.append(catalogue::invariants());

    // 3-7. Everything else needs a live stock Lua 5.1.0 state with the stdlib opened.
    match Lua::new_with_stdlib() {
        Ok(lua) => {
            all.pass(
                "vm: create stock Lua 5.1.0 state + luaL_openlibs + 40-slot budget",
                crate::GAME_LUA_ABI,
            );
            all.append(abi::float_checks(&lua));
            all.append(abi::stack_checks(&lua));
            all.append(abi::reentrancy_checks(&lua));
            all.append(vm::execution_checks(&lua));
            all.append(synthetic::publish_and_check(&lua));
            if lua.top() != 0 {
                all.fail(
                    "vm: selftest leaves the Lua stack balanced",
                    format!("top = {}", lua.top()),
                );
            } else {
                all.pass("vm: selftest leaves the Lua stack balanced", "top = 0");
            }
        }
        Err(err) => {
            all.fail(
                "vm: create stock Lua 5.1.0 state + luaL_openlibs + 40-slot budget",
                err,
            );
        }
    }

    all
}
