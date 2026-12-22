//! Provenance tests: the vendored Lua 5.1.0 source is byte-identical to the pinned official
//! release tarball, and the crate still contains the pristine (double-config) headers — the float
//! configuration is applied to a generated build copy only (`third_party/ABI_CONFIG.md`).

use std::path::Path;

use sabse_fakehost::vendor;

fn vendored(path: &str) -> String {
    let full = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("third_party/lua-5.1.0")
        .join(path);
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("cannot read {}: {e}", full.display()))
}

#[test]
fn vendored_tree_matches_the_pinned_digests() {
    let report = vendor::verify().expect("vendored Lua 5.1.0 tree must verify");
    assert_eq!(report.files_checked, vendor::VENDORED_FILE_COUNT);
    assert_eq!(vendor::expected_files().len(), 60);
}

#[test]
fn provenance_constants_are_recorded() {
    assert_eq!(vendor::LUA_TARBALL_SHA256.len(), 64);
    assert!(vendor::LUA_TARBALL_SHA256
        .bytes()
        .all(|b| b.is_ascii_hexdigit()));
    assert!(vendor::LUA_UPSTREAM.contains("Lua 5.1"));
    assert!(vendor::SHA256S_MANIFEST.lines().count() == 60);
}

#[test]
fn vendored_source_is_the_official_510_release() {
    let lua_h = vendored("src/lua.h");
    assert!(
        lua_h.contains("#define LUA_VERSION\t\"Lua 5.1\""),
        "unexpected Lua version header"
    );
    assert!(
        lua_h.contains("#define LUA_VERSION_NUM\t501"),
        "unexpected Lua version number"
    );
    assert!(
        lua_h.contains("Copyright (C) 1994-2006 Lua.org, PUC-Rio"),
        "unexpected copyright"
    );
    // 5.1.0 does not define LUA_RELEASE (later 5.1.x releases do) — matches the game's banner finding.
    assert!(
        !lua_h.contains("LUA_RELEASE"),
        "LUA_RELEASE must not exist in the 5.1.0 header"
    );

    let manifest = vendored("MANIFEST");
    assert!(
        manifest.contains("contents of Lua 5.1 distribution on Mon Feb 20"),
        "MANIFEST release line"
    );
    assert!(
        manifest.contains("lua-5.1/src/lapi.c"),
        "MANIFEST inventory"
    );
    assert!(
        vendored("COPYRIGHT").contains("Permission is hereby granted"),
        "MIT licence text"
    );
}

#[test]
fn vendored_headers_stay_pristine_double_config() {
    // The float configuration must live in the generated OUT_DIR build copy, not in the vendored tree.
    let luaconf = vendored("src/luaconf.h");
    assert!(
        luaconf.contains("#define LUA_NUMBER_DOUBLE"),
        "vendored luaconf.h must stay stock"
    );
    assert!(
        luaconf.contains("#define LUA_NUMBER\tdouble"),
        "vendored luaconf.h must stay stock"
    );
    // The compiled library is float (proven by the C probes) — see tests/abi.rs.
    let report = sabse_fakehost::abi::AbiFacts::probe();
    assert_eq!(report.lua_number_size, 4);
    assert_eq!(report.tvalue_size, 8);
}

#[test]
fn manifest_covers_all_sources_and_tools_but_not_the_standalone_interpreter_build() {
    let files = vendor::expected_files();
    for required in [
        "COPYRIGHT",
        "HISTORY",
        "MANIFEST",
        "README",
        "src/lapi.c",
        "src/lauxlib.c",
        "src/lbaselib.c",
        "src/lcode.c",
        "src/ldblib.c",
        "src/ldebug.c",
        "src/ldo.c",
        "src/ldump.c",
        "src/lfunc.c",
        "src/lgc.c",
        "src/linit.c",
        "src/liolib.c",
        "src/llex.c",
        "src/lmathlib.c",
        "src/lmem.c",
        "src/loadlib.c",
        "src/lobject.c",
        "src/lopcodes.c",
        "src/loslib.c",
        "src/lparser.c",
        "src/lstate.c",
        "src/lstring.c",
        "src/lstrlib.c",
        "src/ltable.c",
        "src/ltablib.c",
        "src/ltm.c",
        "src/lundump.c",
        "src/lvm.c",
        "src/lzio.c",
        // standalone tools are vendored for completeness (not compiled)
        "src/lua.c",
        "src/luac.c",
        "src/print.c",
        "src/luaconf.h",
        "src/lua.h",
        "src/lauxlib.h",
        "src/lualib.h",
        "src/lobject.h",
        "src/lstate.h",
    ] {
        assert!(
            files.iter().any(|(path, _)| path == required),
            "manifest is missing {required}"
        );
    }
}
