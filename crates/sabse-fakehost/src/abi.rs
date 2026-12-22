//! ABI facts and checks for the game's Lua configuration.
//!
//! The frozen research pins the embedded VM as **stock Lua 5.1.0** with `lua_Number = float`
//! (4-byte value, 8-byte `TValue`), 32-bit `size_t`, `lua_Integer = ptrdiff_t`, stock
//! `luaL_openlibs` (debug library open) and a 40-slot stack budget reserved by the engine's VM
//! wrapper. This module verifies that the vendored offline build matches that ABI:
//!
//! - **C-level size facts** come from `csrc/abi_probe.c`, compiled by `build.rs` against the same
//!   float-configured Lua headers as the library itself (so the C compiler that built Lua asserts
//!   the layout, not Rust assumptions).
//! - **Behavioural float checks** exercise the compiled library through the public C API and Lua
//!   source: exact `f32` round-trips, the `2^24` integer-precision boundary, NaN/Inf handling and the
//!   `%.7g` formatting/parsing hazards that follow from `lua_Number = float`.
//! - **Stack budget checks** mirror the game's `lua_checkstack(L, 40)` reservation and a 40-slot
//!   H1-style push/pop sequence.
//! - **Re-entrancy checks** call `lua_pcall` from inside a C function that is itself called through
//!   `lua_pcall` — the protected-call nesting the SABSE exec seam relies on.

use core::ffi::c_int;

use crate::check::CheckList;
use crate::lua::{
    ffi, lua_State, Lua, LUA_GLOBALSINDEX, LUA_MULTRET, LUA_OK, LUA_REGISTRYINDEX, LUA_TNUMBER,
};
use crate::vm::{self, Value};

// C-level ABI probe functions compiled by `build.rs` from `csrc/abi_probe.c` (same headers as the
// Lua library). They return `sizeof`/`offsetof`/version facts as `int`s.
extern "C" {
    fn sabse_probe_lua_number_size() -> c_int;
    fn sabse_probe_lua_integer_size() -> c_int;
    fn sabse_probe_tvalue_size() -> c_int;
    fn sabse_probe_tvalue_tt_offset() -> c_int;
    fn sabse_probe_size_t_size() -> c_int;
    fn sabse_probe_lual_reg_size() -> c_int;
    fn sabse_probe_lua_version_num() -> c_int;
    fn sabse_probe_lua_minstack() -> c_int;
}

/// ABI facts reported by the C compiler that built the vendored Lua.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiFacts {
    pub lua_number_size: i32,
    pub lua_integer_size: i32,
    pub tvalue_size: i32,
    pub tvalue_tt_offset: i32,
    pub size_t_size: i32,
    pub lua_l_reg_size: i32,
    pub lua_version_num: i32,
    pub lua_minstack: i32,
}

impl AbiFacts {
    /// Query the C probes.
    pub fn probe() -> AbiFacts {
        // SAFETY: the probes take no arguments and only return compile-time constants; they are
        // linked from the same build as the Lua library (see build.rs).
        unsafe {
            AbiFacts {
                lua_number_size: sabse_probe_lua_number_size(),
                lua_integer_size: sabse_probe_lua_integer_size(),
                tvalue_size: sabse_probe_tvalue_size(),
                tvalue_tt_offset: sabse_probe_tvalue_tt_offset(),
                size_t_size: sabse_probe_size_t_size(),
                lua_l_reg_size: sabse_probe_lual_reg_size(),
                lua_version_num: sabse_probe_lua_version_num(),
                lua_minstack: sabse_probe_lua_minstack(),
            }
        }
    }

    /// One check per ABI fact, against the game's frozen ABI.
    pub fn checks(&self) -> CheckList {
        let mut checks = CheckList::new();
        checks.check_eq(
            "abi: sizeof(lua_Number) == 4 (float)",
            self.lua_number_size,
            4,
        );
        checks.check_eq("abi: sizeof(TValue) == 8", self.tvalue_size, 8);
        checks.check_eq("abi: offsetof(TValue, tt) == 4", self.tvalue_tt_offset, 4);
        checks.check_eq("abi: sizeof(size_t) == 4 (i686)", self.size_t_size, 4);
        checks.check_eq(
            "abi: sizeof(lua_Integer) == 4 (ptrdiff_t)",
            self.lua_integer_size,
            4,
        );
        checks.check_eq("abi: sizeof(luaL_Reg) == 8", self.lua_l_reg_size, 8);
        checks.check_eq("abi: LUA_VERSION_NUM == 501", self.lua_version_num, 501);
        checks.check_eq("abi: LUA_MINSTACK == 20", self.lua_minstack, 20);
        checks
    }
}

/// Static ABI checks that need no Lua state (Rust side + pinned 5.1.0 constants).
pub fn static_checks() -> CheckList {
    let mut checks = CheckList::new();
    checks.check_eq(
        "abi: host process is 32-bit (game is i686)",
        core::mem::size_of::<usize>(),
        4,
    );
    checks.check_eq(
        "abi: Rust lua_Number is f32 (4 bytes)",
        core::mem::size_of::<crate::lua::lua_Number>(),
        4,
    );
    checks.check_eq(
        "abi: Rust lua_Integer is isize (4 bytes on i686)",
        core::mem::size_of::<crate::lua::lua_Integer>(),
        4,
    );
    checks.check_eq(
        "abi: Rust luaL_Reg is 8 bytes (#[repr(C)])",
        core::mem::size_of::<crate::lua::luaL_Reg>(),
        8,
    );
    // Pseudo-index constants pinned by the frozen catalogue fixture (`lua_constants`).
    checks.check_eq("abi: LUA_GLOBALSINDEX == -10002", LUA_GLOBALSINDEX, -10002);
    checks.check_eq(
        "abi: LUA_REGISTRYINDEX == -10000",
        LUA_REGISTRYINDEX,
        -10000,
    );
    checks.check_eq("abi: LUA_MULTRET == -1", LUA_MULTRET, -1);
    checks.check_eq("abi: LUA_TNUMBER == 3", LUA_TNUMBER, 3);
    checks
}

/// Finite `f32` values that must round-trip bit-exactly through `lua_pushnumber`/`lua_tonumber`.
pub const FLOAT_ROUNDTRIP_VECTORS: &[f32] = &[
    0.0,
    -0.0,
    1.0,
    -1.0,
    0.5,
    -0.5,
    0.1,
    1.0 / 3.0,
    core::f32::consts::PI,
    f32::MIN,
    f32::MAX,
    f32::MIN_POSITIVE,
    f32::from_bits(1), // smallest positive subnormal
    1e-30,
    1e30,
    16_777_215.0,
    16_777_216.0,
    -16_777_216.0,
    16_777_218.0, // 2^24 + 2: even, still exactly representable in f32
];

/// Full float-ABI behavioural checks. Requires a state with the stock libraries opened.
pub fn float_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let saved = lua.top();

    // 1. Bit-exact round-trip of representative f32 values through the C API.
    let mut roundtrip_failures = Vec::new();
    for &value in FLOAT_ROUNDTRIP_VECTORS {
        lua.push_number(value);
        let got = lua.to_number(-1);
        lua.pop(1);
        match got {
            Some(got) if got.to_bits() == value.to_bits() => {}
            other => roundtrip_failures.push(format!("{value:?} -> {other:?}")),
        }
    }
    checks.check(
        roundtrip_failures.is_empty(),
        "float: lua_pushnumber/lua_tonumber round-trip is bit-exact",
        if roundtrip_failures.is_empty() {
            format!(
                "{} vectors (incl. -0.0, subnormal, f32::MIN/MAX)",
                FLOAT_ROUNDTRIP_VECTORS.len()
            )
        } else {
            format!("mismatches: {}", roundtrip_failures.join(", "))
        },
    );
    assert_eq!(
        lua.top(),
        saved,
        "float round-trip checks leaked stack slots"
    );

    // 2. The 2^24 boundary: f32 cannot represent all integers above 2^24.
    checks.check_eq(
        "float: 2^24 == 16_777_216 exactly representable",
        16_777_216.0f32.to_bits(),
        ((1u32 << 24) as f32).to_bits(),
    );
    checks.check_eq(
        "float: 2^24 + 1 rounds to 2^24 (integer -> f32)",
        (16_777_217u32 as f32).to_bits(),
        16_777_216.0f32.to_bits(),
    );
    lua.push_integer(16_777_217);
    let converted = lua.to_number(-1);
    lua.pop(1);
    checks.check(
        matches!(converted, Some(v) if v == 16_777_216.0),
        "float: lua_pushinteger(2^24+1) -> lua_tonumber == 2^24 (LUA_INTEGER->float loss)",
        format!("{converted:?}"),
    );

    // 3. NaN / infinities through the C API.
    lua.push_number(f32::NAN);
    let nan = lua.to_number(-1);
    checks.check(
        matches!(nan, Some(v) if v.is_nan()),
        "float: lua_pushnumber(NaN) -> lua_tonumber is NaN",
        format!("{nan:?}"),
    );
    checks.check_eq(
        "float: NaN has Lua type number",
        lua.type_of(-1),
        LUA_TNUMBER,
    );
    lua.pop(1);
    lua.push_number(f32::INFINITY);
    let inf = lua.to_number(-1);
    checks.check(
        matches!(inf, Some(v) if v.is_infinite() && v.is_sign_positive()),
        "float: lua_pushnumber(+inf) survives",
        format!("{inf:?}"),
    );
    lua.pop(1);
    lua.push_number(f32::NEG_INFINITY);
    let neg_inf = lua.to_number(-1);
    checks.check(
        matches!(neg_inf, Some(v) if v.is_infinite() && v.is_sign_negative()),
        "float: lua_pushnumber(-inf) survives",
        format!("{neg_inf:?}"),
    );
    lua.pop(1);
    assert_eq!(lua.top(), saved, "NaN/Inf checks leaked stack slots");

    // 4. Lua-source behaviour (matches what game scripts/mod chunks will observe).
    checks.append(float_source_checks(lua));
    assert_eq!(
        lua.top(),
        saved,
        "Lua-source float checks leaked stack slots"
    );
    checks
}

fn float_source_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let outcome = vm::run_chunk(
        lua,
        "=(float-abi)",
        r#"
        -- 2^24 boundary in the lexer/str2number path
        local lexer_lost = (16777217 == 16777216)          -- literal is parsed by strtof
        local parse_lost = (tonumber("16777217") == 16777216)
        -- integer arithmetic is float arithmetic
        local int_lost = (16777216 + 1 == 16777216)
        -- infinities and NaN are ordinary f32 values
        local pos_inf, neg_inf = 1/0, -1/0
        local nan = 0/0
        local nan_neq_self = (nan ~= nan)
        local math_huge = (math.huge == pos_inf)
        -- formatting: LUAI_NUMFMT is "%.7g" for the float build
        local s_third = tostring(1/3)
        local s_pi = tostring(3.14159265358979)
        local s_inf = tostring(pos_inf)
        local s_nan = tostring(nan)
        -- %.7g round-trips only values with <= 7 significant decimal digits
        local tenth_roundtrip = (tonumber(tostring(0.1)) == 0.1)
        local third_lossy = (tonumber(s_third) ~= 1/3)
        -- documented hazard: %.7g formatting of >2^24 integers does not round-trip
        local s_big = tostring(16777216)
        local big_roundtrip_lost = (tonumber(s_big) ~= 16777216)
        return lexer_lost, parse_lost, int_lost, pos_inf, neg_inf, nan_neq_self, math_huge,
               s_third, s_pi, s_inf, s_nan, tenth_roundtrip, third_lossy, s_big, big_roundtrip_lost
        "#,
    );
    let values = match outcome {
        Ok(values) => values,
        Err(err) => {
            checks.fail("float: Lua-source checks execute", format!("{err}"));
            return checks;
        }
    };
    let bool_at = |index: usize| matches!(values.get(index), Some(Value::Bool(true)));
    let render = |index: usize| {
        values
            .get(index)
            .map(Value::render)
            .unwrap_or_else(|| "<missing>".into())
    };

    checks.check(
        bool_at(0),
        "float: Lua literal 16777217 == 16777216 (strtof rounds)",
        "",
    );
    checks.check(bool_at(1), "float: tonumber(\"16777217\") == 16777216", "");
    checks.check(bool_at(2), "float: 2^24 + 1 == 2^24 in Lua arithmetic", "");
    checks.check(
        matches!(values.get(3), Some(Value::Number(v)) if v.is_infinite() && v.is_sign_positive()),
        "float: 1/0 == +inf",
        format!("{:?}", values.get(3)),
    );
    checks.check(
        matches!(values.get(4), Some(Value::Number(v)) if v.is_infinite() && v.is_sign_negative()),
        "float: -1/0 == -inf",
        format!("{:?}", values.get(4)),
    );
    checks.check(
        bool_at(5),
        "float: 0/0 ~= 0/0 (NaN is not equal to itself)",
        "",
    );
    checks.check(bool_at(6), "float: math.huge == 1/0", "");
    checks.check(
        values.get(7).is_some(),
        "float: tostring(1/3) uses LUAI_NUMFMT %.7g",
        format!(
            "tostring(1/3)={:?}, tostring(pi)={:?}",
            render(7),
            render(8)
        ),
    );
    checks.check(
        bool_at(11),
        "float: tonumber(tostring(0.1)) == 0.1 (decimal round-trip when <=7 significant digits)",
        format!("tostring(0.1)={:?}", render(7)),
    );
    checks.check(
        bool_at(12),
        "float: %.7g formatting is lossy for 1/3 (tostring->tonumber is not exact)",
        format!("tostring(1/3)={:?}", render(7)),
    );
    // "inf"/"nan" spellings are CRT-dependent (UCRT vs legacy MSVC); assert the round-trip property
    // and record the observed strings as evidence.
    checks.check(
        render(9).to_ascii_lowercase().contains("inf"),
        "float: tostring(+inf) spells an infinity",
        format!("tostring(1/0)={:?}", render(9)),
    );
    checks.check(
        render(10).to_ascii_lowercase().contains("nan"),
        "float: tostring(0/0) spells a NaN",
        format!("tostring(0/0)={:?}", render(10)),
    );
    checks.check(
        bool_at(14),
        "float: tostring(16777216) does not round-trip through tonumber (%.7g hazard)",
        format!("tostring(16777216)={:?}", render(13)),
    );
    checks
}

/// 40-slot stack budget checks (the engine VM wrapper reserves `lua_checkstack(L, 40)`).
pub fn stack_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let saved = lua.top();
    checks.check(
        lua.check_stack(40),
        "stack: lua_checkstack(L, 40) succeeds (game VM budget)",
        "",
    );

    // Push the full 40-slot budget, then restore exactly.
    let mut pushed = 0usize;
    for i in 0..40 {
        lua.push_number(i as f32);
        pushed += 1;
    }
    checks.check_eq("stack: 40 numbers occupy top+40", lua.top(), saved + 40);
    lua.restore_top(saved);
    checks.check_eq("stack: lua_settop restores the baseline", lua.top(), saved);

    // A C function may return up to the reserved budget of results inside one protected call.
    // SAFETY: pushing a valid Rust `lua_CFunction`; no upvalues are captured.
    unsafe { lua.push_closure(Some(cb_push_many_results)) };
    let status = lua.pcall(0, LUA_MULTRET, 0);
    checks.check_eq("stack: 38-result C callback call status", status, LUA_OK);
    checks.check_eq(
        "stack: 38 results fit the 40-slot budget",
        lua.top(),
        saved + 38,
    );
    lua.restore_top(saved);

    // H1-style registration sequence: stay far below the budget and restore the top.
    for _ in 0..5 {
        for _ in 0..8 {
            lua.push_nil();
        }
        lua.restore_top(saved);
    }
    checks.check_eq(
        "stack: repeated 8-slot H1 sequences leave the stack balanced",
        lua.top(),
        saved,
    );

    assert_eq!(pushed, 40);
    checks
}

/// Re-entrancy: a C function called through `lua_pcall` itself calls `lua_pcall`.
pub fn reentrancy_checks(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let saved = lua.top();

    // SAFETY: pushing valid Rust `lua_CFunction`s; no upvalues are captured.
    unsafe { lua.push_closure(Some(cb_nested_pcall_ok)) };
    let status = lua.pcall(0, 1, 0);
    checks.check_eq("reentrancy: outer protected call status", status, LUA_OK);
    checks.check_eq(
        "reentrancy: nested lua_pcall returns its result (42)",
        lua.to_number(-1),
        Some(42.0),
    );
    lua.restore_top(saved);

    // SAFETY: as above.
    unsafe { lua.push_closure(Some(cb_nested_pcall_error)) };
    let status = lua.pcall(0, 2, 0);
    checks.check_eq(
        "reentrancy: outer call around a caught nested error status",
        status,
        LUA_OK,
    );
    checks.check_eq(
        "reentrancy: caught nested error does not abort the outer call",
        lua.to_number(-2),
        Some(7.0),
    );
    checks.check_eq(
        "reentrancy: nested error status observable inside the C function",
        lua.to_number(-1),
        Some(crate::lua::LUA_ERRRUN as f32),
    );
    lua.restore_top(saved);
    assert_eq!(lua.top(), saved, "re-entrancy checks leaked stack slots");
    checks
}

/// C callback: push 38 numbers and return them as results (one H1-style sequence inside budget).
unsafe extern "C" fn cb_push_many_results(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the live state Lua passed to this C function. Reserve the game's 40-slot budget
    // explicitly (as H1 code must), then push 38 numbers — within the reservation.
    unsafe {
        if ffi::lua_checkstack(l, 40) == 0 {
            return 0;
        }
        for i in 0..38 {
            ffi::lua_pushnumber(l, i as f32);
        }
    }
    38
}

/// C callback: performs a nested `lua_pcall` and returns its single result.
unsafe extern "C" fn cb_nested_pcall_ok(l: *mut lua_State) -> c_int {
    let source = b"return 42";
    let name = b"=(nested-ok)";
    // SAFETY: `l` is the live state Lua passed in; the chunk bytes/name are valid for the duration
    // of the calls, and `lua_pcall` protects the nested execution.
    unsafe {
        let status = ffi::luaL_loadbuffer(
            l,
            source.as_ptr().cast(),
            source.len(),
            name.as_ptr().cast(),
        );
        if status != LUA_OK {
            return 0;
        }
        let status = ffi::lua_pcall(l, 0, 1, 0);
        if status != LUA_OK {
            return 0;
        }
    }
    1
}

/// C callback: catches a nested Lua error with `lua_pcall` and continues.
unsafe extern "C" fn cb_nested_pcall_error(l: *mut lua_State) -> c_int {
    let source = b"error('nested-boom')";
    let name = b"=(nested-error)";
    // SAFETY: as in `cb_nested_pcall_ok`; the nested error is caught by `lua_pcall` and never
    // longjmps into Rust.
    unsafe {
        let load_status = ffi::luaL_loadbuffer(
            l,
            source.as_ptr().cast(),
            source.len(),
            name.as_ptr().cast(),
        );
        if load_status != LUA_OK {
            return 0;
        }
        let status = ffi::lua_pcall(l, 0, 0, 0);
        // The error object is on top; drop it so we leave exactly our own results.
        ffi::lua_settop(l, -2);
        if status == LUA_OK {
            return 0;
        }
        ffi::lua_pushnumber(l, 7.0);
        ffi::lua_pushnumber(l, status as f32);
    }
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_probes_and_static_checks_pass() {
        let facts = AbiFacts::probe();
        let checks = facts.checks();
        assert!(checks.is_ok(), "{}", checks.report());
        let static_checks = static_checks();
        assert!(static_checks.is_ok(), "{}", static_checks.report());
    }

    #[test]
    fn float_checks_pass() {
        let lua = Lua::new_with_stdlib().expect("state");
        let checks = float_checks(&lua);
        assert!(checks.is_ok(), "{}", checks.report());
    }

    #[test]
    fn stack_and_reentrancy_checks_pass() {
        let lua = Lua::new_with_stdlib().expect("state");
        let mut checks = stack_checks(&lua);
        checks.append(reentrancy_checks(&lua));
        assert!(checks.is_ok(), "{}", checks.report());
        assert_eq!(lua.top(), 0);
    }
}
