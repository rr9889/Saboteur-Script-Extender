//! Synthetic `_G`: publish the 26 engine namespace tables and 898 binding names from the frozen
//! catalogue into a real stock Lua 5.1.0 VM — the offline stand-in for the game's script system.
//!
//! Publication goes through stock `luaL_register` (5.1.0's `luaL_openlib`), the same path the
//! engine's own registration uses (frozen recipe §3.1: `luaL_openlib` 0x015fd2d0 creates-or-reuses
//! `_G[libname]`, sets `_LOADED[libname]`, then stores each function). Consequences:
//!
//! - **re-publish is idempotent/stock**: a second publish finds `_LOADED[lib]` and reuses the same
//!   table object, re-setting the function fields — exactly what SABSE must tolerate at each VM
//!   generation (`06-roadmap` / recipe §3.2 rule 5; E3b cadence OPEN).
//! - **binding entries are real functions**: each binding is a C closure marker that returns its
//!   table name, so `type(_G.Actor.AddFaceExpression) == "function"` and calls are observable.
//!
//! The publisher keeps the stack balanced and stays well inside the game wrapper's 40-slot budget
//! (one table is on the stack at a time; `luaL_register` leaves it there and it is popped).

use crate::catalogue::TABLES;
use crate::check::CheckList;
use crate::lua::{luaL_Reg, Lua, LUA_TTABLE};
use crate::vm::{self, Value};
use std::ffi::CString;

/// Result of a publish: how many tables/bindings were registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Published {
    pub tables: usize,
    pub bindings: usize,
}

/// Report of the synthetic `_G` as observed *from Lua*.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountReport {
    /// Tables that exist as Lua tables.
    pub tables: usize,
    /// Function-valued entries across those tables.
    pub bindings: usize,
    /// Names that were expected but are missing/wrong.
    pub missing: Vec<String>,
    /// Per-table function counts, in catalogue order.
    pub per_table: Vec<usize>,
}

/// Publish (or re-publish) the synthetic engine `_G`: 26 namespace tables, 898 binding functions.
///
/// On success the stack is restored to its previous top and the same tables are reused on a replay
/// (stock `luaL_register` semantics).
pub fn publish(lua: &Lua) -> Result<Published, String> {
    let base = lua.top();
    if !lua.check_stack(8) {
        return Err("cannot reserve the 8-slot registration working stack".to_string());
    }
    let mut bindings = 0usize;
    for (table_index, table) in TABLES.iter().enumerate() {
        // One `luaL_Reg` entry per binding, with a distinct per-binding marker C function (the engine
        // registers a distinct thunk per binding; distinct pointers let smoke verify pointer identity).
        let global = crate::catalogue::binding_range(table_index);
        let mut names: Vec<CString> = Vec::with_capacity(table.bindings.len());
        for binding in table.bindings {
            names.push(
                CString::new(*binding)
                    .map_err(|_| format!("binding name {binding:?} contains NUL"))?,
            );
        }
        let entries: Vec<luaL_Reg> = names
            .iter()
            .enumerate()
            .map(|(offset, name)| luaL_Reg {
                name: name.as_ptr(),
                func: crate::catalogue::BINDING_MARKERS[global.start + offset],
            })
            .collect();
        // SAFETY: every `names` CString outlives the call (the vec is dropped after it returns);
        // each `func` comes from the generated marker table (valid C functions).
        unsafe { lua.register_lib(table.name, &entries) };
        // `luaL_register` leaves the library table on the stack; drop it and keep the invariant.
        debug_assert_eq!(
            lua.top(),
            base + 1,
            "luaL_register should leave one table on the stack"
        );
        lua.restore_top(base);
        bindings += table.bindings.len();
    }
    debug_assert_eq!(
        lua.top(),
        base,
        "synthetic publish left the stack unbalanced"
    );
    Ok(Published {
        tables: TABLES.len(),
        bindings,
    })
}

/// Build the Lua chunk that inspects every expected `table.binding` in `_G`.
fn expected_bindings_chunk() -> String {
    let mut spec = String::from("{\n");
    for table in TABLES {
        spec.push_str(&format!("  [{:?}] = {{", table.name));
        for binding in table.bindings {
            spec.push_str(&format!("{:?},", binding));
        }
        spec.push_str("},\n");
    }
    spec.push('}');
    format!(
        r#"
        local spec = {spec}
        local expected, missing, tables_registered = 0, {{}}, 0
        for table_name, names in pairs(spec) do
          local tab = _G[table_name]
          if type(tab) ~= "table" then
            missing[#missing + 1] = table_name
          else
            tables_registered = tables_registered + 1
            for _, binding in ipairs(names) do
              if type(tab[binding]) ~= "function" then
                missing[#missing + 1] = table_name .. "." .. binding
              end
            end
          end
          expected = expected + #names
        end
        return expected, #missing, table.concat(missing, ","), tables_registered
        "#
    )
}

/// Report from scanning every expected `table.binding` entry in `_G`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedScan {
    /// Number of expected binding names checked (898).
    pub expected: usize,
    /// Number of namespace tables that exist as Lua tables (26).
    pub tables: usize,
    /// `table` or `table.binding` names that are missing or not functions.
    pub missing: Vec<String>,
}

/// Scan the synthetic `_G` for every expected `table.binding` entry.
///
/// This deliberately does not require the namespace tables to contain *only* binding functions, so
/// a deliberately injected missing/mistyped entry is reported in [`ExpectedScan::missing`] instead
/// of failing the chunk.
pub fn scan_expected(lua: &Lua) -> Result<ExpectedScan, String> {
    fn as_usize(value: Option<&Value>, what: &str) -> Result<usize, String> {
        match value {
            Some(Value::Number(n)) if *n >= 0.0 && n.fract() == 0.0 => Ok(*n as usize),
            other => Err(format!("unexpected {what}: {other:?}")),
        }
    }
    let spec_chunk = expected_bindings_chunk();
    let values = vm::run_chunk(lua, "=(synthetic-expected)", &spec_chunk)
        .map_err(|err| format!("synthetic verification chunk failed: {err}"))?;
    let expected = as_usize(values.first(), "expected binding count")?;
    let missing_count = as_usize(values.get(1), "missing count")?;
    let tables = as_usize(values.get(3), "registered table count")?;
    let missing_text = match values.get(2) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Nil) | None => String::new(),
        other => return Err(format!("unexpected missing list: {other:?}")),
    };
    let missing: Vec<String> = if missing_text.is_empty() {
        Vec::new()
    } else {
        missing_text.split(',').map(str::to_string).collect()
    };
    if missing.len() != missing_count {
        return Err(format!(
            "inconsistent missing list: {} items vs {missing_count}",
            missing.len()
        ));
    }
    Ok(ExpectedScan {
        expected,
        tables,
        missing,
    })
}

/// Count the synthetic `_G` from inside Lua: per-table function counts, missing/typed names, total.
pub fn count_from_lua(lua: &Lua) -> Result<CountReport, String> {
    fn as_usize(value: Option<&Value>, what: &str) -> Result<usize, String> {
        match value {
            Some(Value::Number(n)) if *n >= 0.0 && n.fract() == 0.0 => Ok(*n as usize),
            other => Err(format!("unexpected {what}: {other:?}")),
        }
    }

    // Chunk 1: every expected `table.binding` exists and is a function.
    let scan = scan_expected(lua)?;
    if scan.expected != crate::catalogue::FROZEN_BINDING_COUNT {
        return Err(format!(
            "expected-binding chunk saw {} names, not 898",
            scan.expected
        ));
    }

    // Chunk 2: per-table function counts and total key count (proves nothing extra was published).
    let mut names = String::from("{");
    for table in TABLES {
        names.push_str(&format!("{:?},", table.name));
    }
    names.push('}');
    let count_chunk = format!(
        r#"
        local names = {names}
        local per, total, all_keys = {{}}, 0, 0
        for i, table_name in ipairs(names) do
          local tab = _G[table_name]
          local functions = 0
          if type(tab) == "table" then
            for _, value in pairs(tab) do
              all_keys = all_keys + 1
              if type(value) == "function" then functions = functions + 1 end
            end
          end
          per[i] = functions
          total = total + functions
        end
        return total, all_keys, unpack(per)
        "#
    );
    let counts = vm::run_chunk(lua, "=(synthetic-count)", &count_chunk)
        .map_err(|err| format!("synthetic count chunk failed: {err}"))?;
    let total = as_usize(counts.first(), "function total")?;
    let all_keys = as_usize(counts.get(1), "key total")?;
    if all_keys != total {
        return Err(format!(
            "synthetic tables contain non-function entries: {all_keys} keys vs {total} functions"
        ));
    }
    let per_table: Vec<usize> = counts
        .iter()
        .skip(2)
        .map(|value| match value {
            Value::Number(n) if *n >= 0.0 => Ok(*n as usize),
            other => Err(format!("unexpected per-table count: {other:?}")),
        })
        .collect::<Result<_, _>>()?;
    if per_table.len() != TABLES.len() {
        return Err(format!(
            "expected {} per-table counts, got {}",
            TABLES.len(),
            per_table.len()
        ));
    }

    Ok(CountReport {
        tables: scan.tables,
        bindings: total,
        missing: scan.missing,
        per_table,
    })
}

/// Run the synthetic publish and the full structural acceptance checks against it.
pub fn publish_and_check(lua: &Lua) -> CheckList {
    let mut checks = CheckList::new();
    let base = lua.top();

    let published = match publish(lua) {
        Ok(published) => published,
        Err(err) => {
            checks.fail("synthetic: publish 26 tables / 898 bindings", err);
            return checks;
        }
    };
    checks.check_eq(
        "synthetic: 26 namespace tables published",
        published.tables,
        26,
    );
    checks.check_eq("synthetic: 898 bindings published", published.bindings, 898);
    checks.check_eq("synthetic: stack balanced after publish", lua.top(), base);

    // Re-publish must be stock-idempotent: `_LOADED[lib]` exists, so the same table object is
    // reused and the function fields are overwritten (recipe §3.2 rule 5, E3b tolerance).
    if let Ok(values) = vm::run_chunk(
        lua,
        "=(remember-actor)",
        "SABSE_TEST_SAVED_ACTOR = _G.Actor; return true",
    ) {
        checks.check(
            values == vec![Value::Bool(true)],
            "synthetic: remember _G.Actor before replay",
            "",
        );
    } else {
        checks.fail("synthetic: remember _G.Actor before replay", "chunk failed");
    }
    match publish(lua) {
        Ok(again) => checks.check(
            again.bindings == 898,
            "synthetic: re-publish (VM generation replay) succeeds",
            format!("{again:?}"),
        ),
        Err(err) => checks.fail("synthetic: re-publish (VM generation replay) succeeds", err),
    }
    match vm::run_chunk(
        lua,
        "=(replay-identity)",
        "return rawequal(SABSE_TEST_SAVED_ACTOR, _G.Actor)",
    ) {
        Ok(values) => checks.check(
            values == vec![Value::Bool(true)],
            "synthetic: re-publish reuses the same namespace table (stock luaL_register)",
            format!("{values:?}"),
        ),
        Err(err) => checks.fail(
            "synthetic: re-publish reuses the same namespace table",
            format!("{err}"),
        ),
    }

    // Verify all 898 table.binding entries are functions (M0.5-style catalogue verification, offline).
    match count_from_lua(lua) {
        Ok(report) => {
            checks.check_eq(
                "synthetic: expected binding entries registered",
                report.missing.len(),
                0usize,
            );
            checks.check_eq(
                "synthetic: function-valued entries == 898",
                report.bindings,
                898,
            );
            checks.check_eq("synthetic: all 26 tables are Lua tables", report.tables, 26);
            checks.check(
                report.missing.is_empty(),
                "synthetic: every table.binding is present and a function (898/898)",
                if report.missing.is_empty() {
                    "898/898".to_string()
                } else {
                    format!("missing: {}", report.missing.join(","))
                },
            );
            let expected_counts: Vec<usize> =
                TABLES.iter().map(|table| table.bindings.len()).collect();
            checks.check_eq(
                "synthetic: per-table function counts match the catalogue",
                report.per_table,
                expected_counts,
            );
        }
        Err(err) => checks.fail(
            "synthetic: catalogue verification against the synthetic VM",
            err,
        ),
    }

    // A binding is callable and returns its table marker (proves the table -> binding wiring).
    let first_table = TABLES[0].name;
    let first_binding = TABLES[0].bindings[0];
    let call_chunk = format!(
        "local f = _G[{:?}][{:?}]; if type(f) ~= \"function\" then return nil end; return f()",
        first_table, first_binding
    );
    match vm::run_chunk(lua, "=(call-binding)", &call_chunk) {
        Ok(values) => checks.check(
            values == vec![Value::String(first_table.to_string())],
            "synthetic: binding call dispatches to its table marker",
            format!("{first_table}.{first_binding}() -> {values:?}"),
        ),
        Err(err) => checks.fail(
            "synthetic: binding call dispatches to its table marker",
            format!("{err}"),
        ),
    }

    // Every binding has a distinct marker `lua_CFunction`: observable per-binding pointer identity,
    // which the M1 smoke command maps to the catalogued thunk VAs to exercise the verifier's
    // pointer-identity tier offline. (This is a fake-host pointer, never an engine address.)
    let pointers = crate::catalogue::marker_pointers();
    let mut unique_pointers: Vec<u32> = pointers.iter().map(|(_, _, ptr)| *ptr).collect();
    unique_pointers.sort_unstable();
    unique_pointers.dedup();
    checks.check_eq(
        "synthetic: marker pointer table covers 898 bindings",
        pointers.len(),
        898,
    );
    checks.check_eq(
        "synthetic: 898 distinct per-binding marker C functions (observable pointer identity)",
        unique_pointers.len(),
        898,
    );

    // The task's M0.6 acceptance example, evaluated in the synthetic VM.
    let script = r#"
        local actor = _G.Actor
        return type(actor), (actor ~= nil), (type(actor.AddFaceExpression) == "function")
    "#;
    match vm::run_chunk(lua, "=(m0-acceptance)", script) {
        Ok(values) => checks.check(
            values
                == vec![
                    Value::String("table".into()),
                    Value::Bool(true),
                    Value::Bool(true),
                ],
            "synthetic: `_G.Actor ~= nil` and bindings are functions",
            format!("{values:?}"),
        ),
        Err(err) => checks.fail(
            "synthetic: `_G.Actor ~= nil` and bindings are functions",
            format!("{err}"),
        ),
    }

    // Injected missing/mistyped entries must be detected precisely (verification-algorithm shape).
    let inject = r#"
        SABSE_TEST_SAVED_ACTOR = _G.Actor
        _G.Actor = { MisTyped = 5 }
    "#;
    let _ = vm::run_chunk(lua, "=(inject)", inject);
    match scan_expected(lua) {
        Ok(scan) => {
            let detected = scan.missing.iter().any(|name| name == "Actor")
                || scan.missing.iter().any(|name| name.starts_with("Actor."));
            let preview: Vec<&str> = scan.missing.iter().take(3).map(String::as_str).collect();
            checks.check(
                detected,
                "synthetic: injected missing/mistyped binding is detected",
                format!(
                    "detected {} problem(s): {}…",
                    scan.missing.len(),
                    preview.join(",")
                ),
            );
        }
        Err(err) => checks.fail(
            "synthetic: injected missing/mistyped binding is detected",
            err,
        ),
    }
    // Restore the real namespace table. A re-publish alone is not enough here because it reuses
    // `_LOADED.Actor` (the stock behavior proven above) and leaves the injected `_G.Actor` in place.
    if let Err(err) = vm::run_chunk(lua, "=(restore-actor)", "_G.Actor = SABSE_TEST_SAVED_ACTOR") {
        checks.fail(
            "synthetic: restore synthetic _G after injection test",
            format!("{err}"),
        );
    }
    checks.check_eq(
        "synthetic: stack balanced after synthetic checks",
        lua.top(),
        base,
    );
    checks
}

/// True when the object at stack index `idx` is a table.
pub fn is_table(lua: &Lua, idx: i32) -> bool {
    lua.type_of(idx) == LUA_TTABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_26_tables_and_898_bindings() {
        let lua = Lua::new_with_stdlib().expect("state");
        let published = publish(&lua).expect("publish");
        assert_eq!(
            published,
            Published {
                tables: 26,
                bindings: 898
            }
        );
        assert_eq!(lua.top(), 0);
        let report = count_from_lua(&lua).expect("count");
        assert_eq!(report.bindings, 898);
        assert_eq!(report.tables, 26);
        assert!(report.missing.is_empty(), "{:?}", report.missing);
        for (table, count) in TABLES.iter().zip(report.per_table.iter()) {
            assert_eq!(*count, table.bindings.len(), "table {}", table.name);
        }
    }

    #[test]
    fn publish_and_check_passes() {
        let lua = Lua::new_with_stdlib().expect("state");
        let checks = publish_and_check(&lua);
        assert!(checks.is_ok(), "{}", checks.report());
        assert_eq!(lua.top(), 0);
    }
}
