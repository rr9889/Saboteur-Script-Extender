//! M0.6 acceptance: the game's Lua ABI and float behaviour.
//!
//! These are the "fake Lua" tests from the M0 test matrix (`M0_IMPLEMENTATION_PLAN.md` §4):
//! float vectors, `>2^24` precision, NaN/Inf, the 40-slot stack budget and protected-call
//! re-entrancy — all against the vendored stock Lua 5.1.0 built with `LUA_NUMBER=float`.

use sabse_fakehost::abi::{self, AbiFacts, FLOAT_ROUNDTRIP_VECTORS};
use sabse_fakehost::lua::Lua;

#[test]
fn c_probes_report_the_games_lua_abi() {
    let facts = AbiFacts::probe();
    assert_eq!(
        facts.lua_number_size, 4,
        "lua_Number must be float (4 bytes)"
    );
    assert_eq!(facts.tvalue_size, 8, "TValue must be 8 bytes");
    assert_eq!(facts.tvalue_tt_offset, 4, "TValue.tt must be at offset 4");
    assert_eq!(facts.size_t_size, 4, "size_t must be 32-bit");
    assert_eq!(
        facts.lua_integer_size, 4,
        "lua_Integer (ptrdiff_t) must be 4 bytes"
    );
    assert_eq!(facts.lua_l_reg_size, 8, "luaL_Reg must be 8 bytes");
    assert_eq!(facts.lua_version_num, 501, "stock Lua 5.1.0");
    assert_eq!(facts.lua_minstack, 20, "LUA_MINSTACK is 20 in 5.1.0");

    let checks = facts.checks();
    assert!(checks.is_ok(), "{}", checks.report());
}

#[test]
fn static_abi_checks_are_green() {
    let checks = abi::static_checks();
    assert!(checks.is_ok(), "{}", checks.report());
}

#[test]
fn float_roundtrip_vectors_are_bit_exact() {
    let lua = Lua::new_with_stdlib().expect("lua_State");
    for &value in FLOAT_ROUNDTRIP_VECTORS {
        lua.push_number(value);
        let got = lua.to_number(-1).expect("number type preserved");
        lua.pop(1);
        assert_eq!(
            got.to_bits(),
            value.to_bits(),
            "round-trip mismatch for {value:?}"
        );
    }
    assert_eq!(lua.top(), 0);
}

#[test]
fn integers_above_2pow24_lose_precision_in_float_lua() {
    let lua = Lua::new_with_stdlib().expect("lua_State");
    // 2^24 is the first integer not representable exactly by f32.
    assert_eq!((16_777_217u32 as f32).to_bits(), 16_777_216.0f32.to_bits());
    // LUA_INTEGER -> lua_Number conversion loses the same bit.
    lua.push_integer(16_777_217);
    assert_eq!(lua.to_number(-1), Some(16_777_216.0));
    lua.pop(1);
    // Lua-source and str2number paths round identically (strtof).
    let values = sabse_fakehost::vm::run_chunk(
        &lua,
        "=(precision)",
        "return 16777217 == 16777216, tonumber('16777217') == 16777216, 2^24 + 1 == 2^24",
    )
    .expect("chunk");
    assert_eq!(
        values,
        vec![
            sabse_fakehost::vm::Value::Bool(true),
            sabse_fakehost::vm::Value::Bool(true),
            sabse_fakehost::vm::Value::Bool(true),
        ]
    );
}

#[test]
fn nan_and_infinity_follow_f32_semantics() {
    let lua = Lua::new_with_stdlib().expect("lua_State");
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        lua.push_number(value);
        let got = lua.to_number(-1).expect("type number");
        lua.pop(1);
        if value.is_nan() {
            assert!(got.is_nan(), "NaN did not survive: {got:?}");
        } else {
            assert_eq!(got, value, "infinity did not survive");
        }
    }
    let checks = abi::float_checks(&lua);
    assert!(checks.is_ok(), "{}", checks.report());
    assert_eq!(lua.top(), 0);
}

#[test]
fn stack_budget_is_the_games_40_slots() {
    let lua = Lua::new_with_stdlib().expect("lua_State");
    let checks = abi::stack_checks(&lua);
    assert!(checks.is_ok(), "{}", checks.report());
    assert_eq!(lua.top(), 0);
}

#[test]
fn protected_calls_are_reentrant() {
    let lua = Lua::new_with_stdlib().expect("lua_State");
    let checks = abi::reentrancy_checks(&lua);
    assert!(checks.is_ok(), "{}", checks.report());
    assert_eq!(lua.top(), 0);
}

#[test]
fn error_and_traceback_paths_return_status_and_traceback() {
    let lua = Lua::new_with_stdlib().expect("lua_State");

    // Syntax error: load phase, no pcall entered.
    let err = sabse_fakehost::vm::run_chunk(&lua, "=(syntax)", "return +").unwrap_err();
    assert_eq!(err.status, sabse_fakehost::lua::LUA_ERRSYNTAX);
    assert_eq!(err.phase, sabse_fakehost::vm::ChunkPhase::Load);
    assert_eq!(lua.top(), 0);

    // Runtime error: C-side debug.traceback errfunc yields a traceback string.
    let err = sabse_fakehost::vm::run_chunk(&lua, "=(runtime)", "error('traceback-boom', 0)")
        .unwrap_err();
    assert_eq!(err.status, sabse_fakehost::lua::LUA_ERRRUN);
    assert_eq!(err.phase, sabse_fakehost::vm::ChunkPhase::Run);
    assert!(err.message.contains("traceback-boom"), "{err}");
    assert!(
        err.has_traceback(),
        "expected a debug.traceback object, got: {err}"
    );
    assert_eq!(lua.top(), 0);
}
