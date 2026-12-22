//! M0.6 acceptance: synthetic registry publication, replay semantics and catalogue verification.
//!
//! The synthetic `_G` stands in for the game's 26 namespace tables / 898 bindings
//! (`sabse-research/prior-art-vase/catalogue/EngineCatalog.json`, frozen). These tests prove the
//! fake host can drive the M0.5-style catalogue verification offline: 898/898 entries present as
//! functions, per-table counts matching the catalogue, stock idempotent re-registration across VM
//! generations, and precise detection of injected missing/mistyped entries.

use sabse_fakehost::catalogue::{self, TABLES};
use sabse_fakehost::lua::Lua;
use sabse_fakehost::synthetic::{self, publish, scan_expected};
use sabse_fakehost::vm::{self, Value};

fn vm_with_synthetic_globals() -> Lua {
    let lua = Lua::new_with_stdlib().expect("lua_State");
    let published = publish(&lua).expect("synthetic _G publish");
    assert_eq!(published.tables, 26);
    assert_eq!(published.bindings, 898);
    assert_eq!(lua.top(), 0, "publish must leave the stack balanced");
    lua
}

#[test]
fn catalogue_data_matches_the_frozen_fixture() {
    let checks = catalogue::invariants();
    assert!(checks.is_ok(), "{}", checks.report());
    assert_eq!(TABLES.len(), 26);
    assert_eq!(catalogue::total_bindings(), 898);
    assert_eq!(
        catalogue::CATALOGUE_SHA256,
        catalogue::FROZEN_CATALOGUE_SHA256
    );
    assert_eq!(
        catalogue::CATALOGUE_BYTES,
        catalogue::FROZEN_CATALOGUE_BYTES
    );
    // Sanity: known frozen fixture rows (from EngineCatalog.json).
    assert!(catalogue::has_binding("Actor", "AddFaceExpression"));
    assert!(catalogue::has_binding("Util", "RegisterLuaUpdate"));
    let actor = catalogue::table("Actor").expect("Actor table");
    assert_eq!(actor.bindings.len(), 111);
}

#[test]
fn publishes_26_tables_and_898_callable_bindings() {
    let lua = vm_with_synthetic_globals();
    let report = synthetic::count_from_lua(&lua).expect("count synthetic _G");
    assert_eq!(report.tables, 26);
    assert_eq!(report.bindings, 898);
    assert!(report.missing.is_empty(), "missing: {:?}", report.missing);

    // Per-table counts must reproduce the catalogue exactly.
    for (table, count) in TABLES.iter().zip(report.per_table.iter()) {
        assert_eq!(*count, table.bindings.len(), "table `{}` count", table.name);
        assert!(!table.bindings.is_empty());
    }

    // Every binding is a Lua function and a C function (the engine registers thunks; the fake host
    // registers marker C functions).
    for table in TABLES {
        lua.globals_get(table.name).expect("globals get");
        assert_eq!(
            lua.type_name(-1),
            "table",
            "`_G.{}` must be a table",
            table.name
        );
        for binding in table.bindings {
            lua.get_field(-1, binding);
            assert_eq!(
                lua.type_name(-1),
                "function",
                "`_G.{}.{binding}`",
                table.name
            );
            assert!(
                lua.to_c_function(-1).is_some(),
                "`_G.{}.{binding}` must be a C function (a real thunk in game terms)",
                table.name
            );
            lua.pop(1);
        }
        lua.pop(1);
    }
    assert_eq!(lua.top(), 0);
}

#[test]
fn binding_call_dispatches_to_the_publishing_table() {
    let lua = vm_with_synthetic_globals();
    for table in TABLES {
        let binding = table.bindings[0];
        let chunk = format!("return tostring(_G[{:?}][{:?}]())", table.name, binding);
        let values = vm::run_chunk(&lua, "=(binding-call)", &chunk).expect("binding call");
        assert_eq!(
            values,
            vec![Value::String(table.name.to_string())],
            "{}.{}() did not dispatch to its table marker",
            table.name,
            binding
        );
    }
    assert_eq!(lua.top(), 0);
}

#[test]
fn republish_reuses_tables_and_restores_898_bindings() {
    let lua = vm_with_synthetic_globals();

    // Remember a table identity from generation 1.
    let first =
        vm::run_chunk(&lua, "=(save)", "SABSE_TEST_ACTOR = _G.Actor; return true").expect("save");
    assert_eq!(first, vec![Value::Bool(true)]);

    // A "new VM generation": the host re-publishes on the same state (like a re-published VM would
    // arrive at a new state; on one state this exercises stock `luaL_register` reuse semantics).
    let published = publish(&lua).expect("re-publish");
    assert_eq!(published.bindings, 898);
    assert_eq!(lua.top(), 0);
    lua.gc_collect(); // the replay must not depend on the old tables being kept alive by the stack

    let same = vm::run_chunk(
        &lua,
        "=(same)",
        "return rawequal(SABSE_TEST_ACTOR, _G.Actor)",
    )
    .expect("rawequal");
    assert_eq!(
        same,
        vec![Value::Bool(true)],
        "stock luaL_register must reuse the namespace table"
    );

    let report = synthetic::count_from_lua(&lua).expect("count after replay");
    assert_eq!(report.bindings, 898);
    assert_eq!(report.tables, 26);
    assert!(report.missing.is_empty());
}

#[test]
fn injected_missing_and_mistyped_entries_are_detected_precisely() {
    let lua = vm_with_synthetic_globals();

    let _ = vm::run_chunk(
        &lua,
        "=(inject)",
        "SABSE_TEST_SAVED = _G.Actor; _G.Actor = { MisTyped = 5 }; _G.Util.RegisterLuaUpdate = nil",
    )
    .expect("inject");

    let scan = scan_expected(&lua).expect("scan");
    assert_eq!(scan.expected, 898);
    assert!(
        scan.missing
            .iter()
            .any(|name| name == "Util.RegisterLuaUpdate"),
        "{:?}",
        scan.missing
    );
    assert!(
        scan.missing.iter().any(|name| name.starts_with("Actor."))
            || scan.missing.iter().any(|name| name == "Actor"),
        "injected Actor table must be reported, got {:?}",
        scan.missing
    );

    // Restore and confirm full recovery (the stock re-publish path only reuses `_LOADED`).
    let _ = vm::run_chunk(&lua, "=(restore)", "_G.Actor = SABSE_TEST_SAVED").expect("restore");
    publish(&lua).expect("re-publish");
    let scan = scan_expected(&lua).expect("scan after restore");
    assert!(scan.missing.is_empty(), "{:?}", scan.missing);
    assert_eq!(lua.top(), 0);
}

#[test]
fn synthetic_registry_checks_are_green() {
    let lua = Lua::new_with_stdlib().expect("lua_State");
    let checks = synthetic::publish_and_check(&lua);
    assert!(checks.is_ok(), "{}", checks.report());
    assert_eq!(lua.top(), 0);
}

#[test]
fn error_containment_keeps_the_engine_style_stack_clean() {
    let lua = vm_with_synthetic_globals();
    // A failing mod chunk must return a status/traceback to the host and leave the stack untouched
    // (this is the property the SABSE exec seam relies on).
    let base = lua.top();
    let err = vm::run_chunk(
        &lua,
        "=(bad-mod)",
        "_G.Actor.Missing = 1; error('mod blew up')",
    )
    .unwrap_err();
    assert!(err.message.contains("mod blew up"), "{err}");
    assert_eq!(lua.top(), base);
    // The synthetic _G is still intact and callable afterwards.
    let values =
        vm::run_chunk(&lua, "=(after)", "return _G.Actor.AddFaceExpression()").expect("after");
    assert_eq!(values, vec![Value::String("Actor".into())]);
    assert_eq!(lua.top(), 0);
}
