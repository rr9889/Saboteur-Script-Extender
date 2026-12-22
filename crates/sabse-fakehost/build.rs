//! Build script for the SABSE offline fake host (M0, `m0-fakehost` lane).
//!
//! Three jobs, all offline and deterministic:
//!
//! 1. **Vendor integrity** — every file under `third_party/lua-5.1.0/` is checked against
//!    `third_party/sha256s.txt` (SHA-256 of the official Lua 5.1 release tarball, see
//!    `third_party/PROVENANCE.md`). A modified/added/removed vendored file aborts the build.
//! 2. **Float-configured Lua 5.1.0 static library** — copies the pristine `src/` tree into
//!    `OUT_DIR/lua-5.1.0-float/`, applies the documented 7-line `LUA_NUMBER=float` edit to the copy's
//!    `luaconf.h` (see `third_party/ABI_CONFIG.md`; stock 5.1.0 has no compile-time switch, and the
//!    vendored tree itself stays untouched), then compiles the 29 Lua library translation units plus
//!    `csrc/abi_probe.c` with the `cc` crate for the pinned i686-pc-windows-msvc target.
//! 3. **Catalogue codegen** — reads the frozen `EngineCatalog.json` fixture (read-only) and emits the
//!    26 namespace tables / 898 binding names as Rust constants for the synthetic `_G`, plus the C
//!    marker stubs used as the fake binding functions.
//!
//! The fixture path can be overridden with `SABSE_ENGINE_CATALOG` for relocated/standalone checkouts
//! (structure/counts are still validated; the pinned SHA-256/size check applies to the in-repo copy).

#![forbid(unsafe_code)]

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/sha256.rs"]
#[allow(dead_code)]
mod sha256;

/// SHA-256 of the official Lua 5.1 release tarball the vendored tree was extracted from.
const LUA_TARBALL_SHA256: &str = "7f5bb9061eb3b9ba1e406a5aa68001a66cb82bac95748839dc02dd10048472c1";
/// Human-readable upstream identity recorded in the generated build metadata.
const LUA_UPSTREAM: &str = "Lua 5.1 (5.1.0) release distribution, Lua.org / PUC-Rio, MIT";

/// Frozen `EngineCatalog.json` fixture pin (FREEZE.md: 898 bindings / 26 tables). The catalogue
/// crate records this hash in its provenance manifest; `build.rs` cross-checks it so the fake
/// host's synthetic `_G` can never silently drift from the frozen research fixture.
const CATALOGUE_SHA256: &str = "cc41156e7efab206c1967c913d6562b5c541459e1f8a33b2a3a9cc5c9c87814e";
const CATALOGUE_BYTES: usize = 731_759;
const CATALOGUE_SCHEMA: &str = "sabse-engine-catalog/1";
const CATALOGUE_TABLES: usize = 26;
const CATALOGUE_BINDINGS: usize = 898;

/// Lua library translation units that make up `liblua` (standalone interpreter/tools excluded).
const LUA_LIB_SOURCES: &[&str] = &[
    "lapi.c",
    "lauxlib.c",
    "lbaselib.c",
    "lcode.c",
    "ldblib.c",
    "ldebug.c",
    "ldo.c",
    "ldump.c",
    "lfunc.c",
    "lgc.c",
    "linit.c",
    "liolib.c",
    "llex.c",
    "lmathlib.c",
    "lmem.c",
    "loadlib.c",
    "lobject.c",
    "lopcodes.c",
    "loslib.c",
    "lparser.c",
    "lstate.c",
    "lstring.c",
    "lstrlib.c",
    "ltable.c",
    "ltablib.c",
    "ltm.c",
    "lundump.c",
    "lvm.c",
    "lzio.c",
];

fn main() {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=csrc/abi_probe.c");
    println!("cargo:rerun-if-changed=src/sha256.rs");
    println!("cargo:rerun-if-changed=third_party/sha256s.txt");
    println!("cargo:rerun-if-changed=third_party/lua-5.1.0");

    let vendor_root = manifest_dir.join("third_party/lua-5.1.0");
    verify_vendor(&vendor_root);

    let lua_src = prepare_lua_float_tree(&out_dir, &vendor_root);
    build_lua(&manifest_dir, &lua_src, &out_dir);

    let catalogue = load_catalogue();
    write_catalogue_rs(&out_dir, &catalogue);
}

// ---------------------------------------------------------------------------------------------------
// 1. Vendor integrity
// ---------------------------------------------------------------------------------------------------

fn verify_vendor(vendor_root: &Path) {
    let manifest = include_str!("third_party/sha256s.txt");
    let mut expected: Vec<(String, String)> = Vec::new();
    for line in manifest.lines().filter(|line| !line.trim().is_empty()) {
        let (hash, rel) = line
            .split_once("  ")
            .unwrap_or_else(|| panic!("third_party/sha256s.txt: malformed line {line:?}"));
        assert!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "third_party/sha256s.txt: bad digest for `{rel}`"
        );
        expected.push((rel.to_string(), hash.to_ascii_lowercase()));
    }
    assert!(!expected.is_empty(), "third_party/sha256s.txt is empty");

    let mut actual: Vec<String> = Vec::new();
    collect_files(vendor_root, vendor_root, &mut actual);
    actual.sort();

    let mut problems: Vec<String> = Vec::new();
    for (rel, hash) in &expected {
        let path = vendor_root.join(rel);
        if !path.is_file() {
            problems.push(format!("missing vendored file: {rel}"));
            continue;
        }
        let got = sha256::file_hex(&path)
            .unwrap_or_else(|e| panic!("cannot hash vendored file {}: {e}", path.display()));
        if &got != hash {
            problems.push(format!(
                "modified vendored file: {rel} (expected {hash}, got {got})"
            ));
        }
    }
    for rel in &actual {
        if !expected.iter().any(|(e, _)| e == rel) {
            problems.push(format!("unexpected file in vendored tree: {rel}"));
        }
    }
    if !problems.is_empty() {
        panic!(
            "vendored Lua 5.1.0 source failed integrity verification against third_party/sha256s.txt:\n  {}\n\
             The vendored tree is provenance-pinned (see third_party/PROVENANCE.md); do not edit it.",
            problems.join("\n  ")
        );
    }

    // Sanity: the pinned tarball digest is at least well-formed and referenced consistently.
    assert_eq!(
        LUA_TARBALL_SHA256.len(),
        64,
        "LUA_TARBALL_SHA256 must be a SHA-256 hex digest"
    );
    println!(
        "cargo:warning=sabse-fakehost: vendored {} ({} files) integrity OK",
        LUA_UPSTREAM,
        expected.len()
    );
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("read_dir entry").path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else {
            let rel = path
                .strip_prefix(root)
                .expect("walked path below root")
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
}

// ---------------------------------------------------------------------------------------------------
// 2. Float-configured Lua 5.1.0 build tree + static library
// ---------------------------------------------------------------------------------------------------

/// Copy the pristine vendored `src/` tree into OUT_DIR and apply the documented float configuration
/// edit to the copy's `luaconf.h`. Returns the path of the generated source directory.
fn prepare_lua_float_tree(out_dir: &Path, vendor_root: &Path) -> PathBuf {
    let build_root = out_dir.join("lua-5.1.0-float");
    if build_root.exists() {
        fs::remove_dir_all(&build_root)
            .unwrap_or_else(|e| panic!("cannot clean {}: {e}", build_root.display()));
    }
    let build_src = build_root.join("src");
    fs::create_dir_all(&build_src)
        .unwrap_or_else(|e| panic!("cannot create {}: {e}", build_src.display()));

    let vendor_src = vendor_root.join("src");
    let mut copied = 0usize;
    for entry in fs::read_dir(&vendor_src).expect("vendored src/ readable") {
        let path = entry.expect("entry").path();
        assert!(
            path.is_file(),
            "unexpected directory in vendored src/: {}",
            path.display()
        );
        let name = path.file_name().expect("file name");
        fs::copy(&path, build_src.join(name))
            .unwrap_or_else(|e| panic!("cannot copy vendored {}: {e}", path.display()));
        copied += 1;
    }
    assert!(
        copied >= LUA_LIB_SOURCES.len(),
        "vendored src/ unexpectedly small: {copied} files"
    );

    let luaconf = build_src.join("luaconf.h");
    let original = fs::read_to_string(&luaconf).expect("vendored luaconf.h readable");
    let patched = apply_float_config(&original);
    fs::write(&luaconf, &patched).expect("cannot write configured luaconf.h");

    // Self-check the configured header: these are the contract the ABI probes then verify at C level.
    assert!(
        !patched.contains("#define LUA_NUMBER_DOUBLE"),
        "float configuration failed: LUA_NUMBER_DOUBLE still defined"
    );
    assert!(
        patched.contains("#define LUA_NUMBER\tfloat"),
        "float configuration failed: LUA_NUMBER is not float"
    );
    assert!(
        patched.contains("#define lua_str2number(s,p)\tstrtof((s), (p))"),
        "float configuration failed: strtof not selected"
    );

    let mut config = String::new();
    let _ = writeln!(
        config,
        "generated by sabse-fakehost build.rs on demand (do not edit)"
    );
    let _ = writeln!(config, "upstream: {LUA_UPSTREAM}");
    let _ = writeln!(config, "tarball sha256: {LUA_TARBALL_SHA256}");
    let _ = writeln!(
        config,
        "vendored luaconf.h sha256: {}",
        sha256::digest_hex(original.as_bytes())
    );
    let _ = writeln!(
        config,
        "configured luaconf.h sha256: {}",
        sha256::digest_hex(patched.as_bytes())
    );
    let _ = writeln!(config, "edits (see third_party/ABI_CONFIG.md):");
    for (anchor, replacement, description) in FLOAT_CONFIG_EDITS {
        let _ = writeln!(config, "  - {description}: {anchor:?} -> {replacement:?}");
    }
    let _ = writeln!(
        config,
        "compiled sources: {} Lua library translation units",
        LUA_LIB_SOURCES.len()
    );
    let _ = writeln!(
        config,
        "target: i686-pc-windows-msvc, static CRT (crt-static)"
    );
    fs::write(build_root.join("CONFIG.txt"), config).expect("cannot write CONFIG.txt");

    build_src
}

/// The exact float-configuration deltas applied to the copy of Lua 5.1.0's `luaconf.h`.
/// `(anchor, replacement, description)`; each anchor must occur exactly once in the pristine header.
const FLOAT_CONFIG_EDITS: &[(&str, &str, &str)] = &[
    (
        "#define LUA_NUMBER_DOUBLE\n",
        "",
        "remove LUA_NUMBER_DOUBLE (also disables the x87 double cast path)",
    ),
    (
        "#define LUA_NUMBER\tdouble\n",
        "#define LUA_NUMBER\tfloat\n",
        "LUA_NUMBER: double -> float",
    ),
    (
        "#define LUAI_UACNUMBER\tdouble\n",
        "#define LUAI_UACNUMBER\tfloat\n",
        "LUAI_UACNUMBER: double -> float",
    ),
    (
        "#define LUA_NUMBER_SCAN\t\t\"%lf\"\n",
        "#define LUA_NUMBER_SCAN\t\t\"%f\"\n",
        "LUA_NUMBER_SCAN: %lf -> %f",
    ),
    (
        "#define LUA_NUMBER_FMT\t\t\"%.14g\"\n",
        "#define LUA_NUMBER_FMT\t\t\"%.7g\"\n",
        "LUA_NUMBER_FMT: %.14g -> %.7g",
    ),
    (
        "#define LUAI_MAXNUMBER2STR\t32 /* 16 digits, sign, point, and \\0 */\n",
        "#define LUAI_MAXNUMBER2STR\t16 /* 8 digits, sign, point, and \\0 (float) */\n",
        "LUAI_MAXNUMBER2STR: 32 -> 16",
    ),
    (
        "#define lua_str2number(s,p)\tstrtod((s), (p))\n",
        "#define lua_str2number(s,p)\tstrtof((s), (p))\n",
        "lua_str2number: strtod -> strtof",
    ),
];

fn apply_float_config(original: &str) -> String {
    let mut text = original.to_string();
    for (anchor, replacement, description) in FLOAT_CONFIG_EDITS {
        let matches = text.matches(anchor).count();
        assert_eq!(
            matches, 1,
            "luaconf.h float configuration failed for `{description}`: expected exactly 1 occurrence of \
             {anchor:?} in the pristine header, found {matches}. The vendored source may not be stock Lua 5.1.0."
        );
        text = text.replacen(anchor, replacement, 1);
    }
    text
}

/// Compile the configured Lua library and the ABI probe translation unit as static libraries.
fn build_lua(manifest_dir: &Path, lua_src: &Path, out_dir: &Path) {
    let mut lua = cc::Build::new();
    lua.include(lua_src)
        .define("_CRT_SECURE_NO_WARNINGS", None)
        .warnings(false)
        // No C debug info: /Z7 (which cc emits for a `debug` cargo profile) triggers a harness
        // cl.exe failure (`D8050 ... failed to get command line into debug records`) on this
        // toolchain. The fake host only needs the optimized static library, and Rust debug info
        // still covers the Rust side of the host. See third_party/ABI_CONFIG.md §2.
        .debug(false)
        .opt_level(2)
        // Vendored 5.1.0 sources contain a few non-ASCII comment characters; keep MSVC quiet
        // about code-page conversion. No semantic effect, ignored on other compilers.
        .flag_if_supported("/utf-8")
        // Mirrors `sabse/.cargo/config.toml` (`-C target-feature=+crt-static`): exactly one CRT in
        // the resulting binary. cc cannot infer this from RUSTFLAGS, so it is stated explicitly.
        .static_crt(true);
    for source in LUA_LIB_SOURCES {
        lua.file(lua_src.join(source));
    }
    // Compile only; archiving is done here (see `archive_static_lib`) because cc-rs' batched
    // `lib.exe -out:X X obj...` append invocation fails in this harness.
    let lua_objects = lua.try_compile_intermediates().unwrap_or_else(|err| {
        panic!("failed to compile the vendored float-configured Lua 5.1.0 sources: {err}")
    });
    archive_static_lib(&lua, out_dir, "lua510_float", &lua_objects);

    let mut probe = cc::Build::new();
    probe
        .include(lua_src)
        .define("_CRT_SECURE_NO_WARNINGS", None)
        .warnings(false)
        // No C debug info: /Z7 (which cc emits for a `debug` cargo profile) triggers a harness
        // cl.exe failure (`D8050 ... failed to get command line into debug records`) on this
        // toolchain. The fake host only needs the optimized static library, and Rust debug info
        // still covers the Rust side of the host. See third_party/ABI_CONFIG.md §2.
        .debug(false)
        .opt_level(2)
        .static_crt(true)
        .file(manifest_dir.join("csrc/abi_probe.c"));
    let probe_objects = probe.try_compile_intermediates().unwrap_or_else(|err| {
        panic!("failed to compile csrc/abi_probe.c against the configured Lua headers: {err}")
    });
    archive_static_lib(&probe, out_dir, "sabse_lua_abi_probe", &probe_objects);
}

/// Create the static library `<out_dir>/<name>.lib` (plus the `lib<name>.a` alias rustc accepts)
/// from already-compiled objects, and tell cargo how to link it.
///
/// **Why not `cc::Build::compile`:** in this harness, cc-rs batches the archive step as
/// `lib.exe -out:<lib> <lib> <objects...>` (an append invocation), whose `lib.exe` fails with
/// `LINK : fatal error LNK1104: cannot open file '%TEMP%\lnk{...}.tmp'` when spawned from a cargo
/// build script. A single create-mode invocation driven from a response file works reliably here,
/// so the archive is built explicitly. If the archiver still fails, the object files are handed to
/// the linker directly instead (`cargo:rustc-link-arg`) so the host can always be built.
fn archive_static_lib(build: &cc::Build, out_dir: &Path, name: &str, objects: &[PathBuf]) {
    assert!(
        !objects.is_empty(),
        "no object files to archive for `{name}`"
    );
    let lib_path = out_dir.join(format!("{name}.lib"));
    let _ = fs::remove_file(&lib_path);

    // One create-mode lib.exe invocation via a response file: no command-line length limits and no
    // append batches.
    let rsp_path = out_dir.join(format!("{name}.rsp"));
    let mut rsp = String::new();
    rsp.push_str(&format!("-out:\"{}\"\n", lib_path.display()));
    for object in objects {
        rsp.push_str(&format!("\"{}\"\n", object.display()));
    }
    fs::write(&rsp_path, rsp)
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", rsp_path.display()));

    let mut archiver = build.get_archiver();
    archiver
        .arg("-nologo")
        .arg(format!("@{}", rsp_path.display()));
    let archived = matches!(archiver.status(), Ok(status) if status.success());
    if !archived {
        println!(
            "cargo:warning=sabse-fakehost: static archiver failed for `{name}`; \
             linking the object files directly instead"
        );
        for object in objects {
            println!("cargo:rustc-link-arg={}", object.display());
        }
        return;
    }

    // rustc looks for both `foo.lib` and `libfoo.a` on MSVC targets; keep the alias cc normally adds.
    let alias = out_dir.join(format!("lib{name}.a"));
    let _ = fs::remove_file(&alias);
    if let Err(err) = fs::copy(&lib_path, &alias) {
        println!(
            "cargo:warning=sabse-fakehost: could not create {}: {err} (the .lib is still used)",
            alias.display()
        );
    }
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static={name}");
}

// ---------------------------------------------------------------------------------------------------
// ---------------------------------------------------------------------------------------------------
// 3. Catalogue codegen (26 tables / 898 binding names from the workspace `sabse-catalogue` crate)
// ---------------------------------------------------------------------------------------------------

struct Catalogue {
    source: String,
    sha256: String,
    bytes: usize,
    tables: Vec<CatalogueTable>,
}

struct CatalogueTable {
    name: String,
    bindings: Vec<String>,
}

impl Catalogue {
    fn binding_count(&self) -> usize {
        self.tables.iter().map(|table| table.bindings.len()).sum()
    }
}

/// Read the 26 namespace tables / 898 binding names from the frozen `sabse-catalogue` crate (D6:
/// the catalogue is the single source of truth for engine facts). The crate's provenance manifest
/// records the SHA-256 of the frozen `EngineCatalog.json`; it is cross-checked here against the
/// FREEZE.md pin, so the synthetic `_G` cannot silently drift from the frozen fixture.
fn load_catalogue() -> Catalogue {
    if !sabse_catalogue::is_populated() {
        panic!(
            "sabse-catalogue is not populated (M0.5 generated data missing); the fake host builds \
             its synthetic _G from `sabse_catalogue::tables()`/`bindings()` — regenerate the \
             catalogue (`cd sabse && python tools/sync_fixtures.py`) before building sabse-fakehost"
        );
    }
    let stats = sabse_catalogue::validate()
        .unwrap_or_else(|err| panic!("sabse-catalogue failed self-validation: {err}"));
    assert_eq!(
        sabse_catalogue::table_count(),
        CATALOGUE_TABLES,
        "catalogue table count mismatch"
    );
    assert_eq!(
        sabse_catalogue::binding_count(),
        CATALOGUE_BINDINGS,
        "catalogue binding count mismatch"
    );
    assert_eq!(
        stats.tables, CATALOGUE_TABLES,
        "catalogue validation stats: table count"
    );
    assert_eq!(
        stats.bindings, CATALOGUE_BINDINGS,
        "catalogue validation stats: binding count"
    );

    let provenance = sabse_catalogue::provenance()
        .iter()
        .find(|source| source.role == "engine_catalog")
        .unwrap_or_else(|| panic!("sabse-catalogue provenance has no `engine_catalog` entry"));
    assert_eq!(
        provenance.sha256, CATALOGUE_SHA256,
        "catalogue crate provenance SHA-256 {} does not match the frozen EngineCatalog.json pin {} (FREEZE.md)",
        provenance.sha256, CATALOGUE_SHA256
    );
    assert_eq!(
        provenance.bytes as usize, CATALOGUE_BYTES,
        "catalogue crate provenance size does not match the frozen EngineCatalog.json size"
    );

    let mut tables: Vec<CatalogueTable> = Vec::with_capacity(CATALOGUE_TABLES);
    for info in sabse_catalogue::tables() {
        assert_valid_lua_identifier(info.name, "table name");
        let rows = sabse_catalogue::bindings_for_table(info.name)
            .unwrap_or_else(|| panic!("catalogue has no binding rows for table `{}`", info.name));
        assert_eq!(
            rows.len(),
            info.count as usize,
            "catalogue row count mismatch for table `{}`",
            info.name
        );
        let mut bindings: Vec<String> = Vec::with_capacity(rows.len());
        for row in rows {
            assert_eq!(row.table, info.name, "catalogue row table mismatch");
            assert_valid_lua_identifier(row.lua_name, "lua_name");
            bindings.push(row.lua_name.to_string());
        }
        assert!(
            !tables.iter().any(|table| table.name == info.name),
            "duplicate catalogue table name `{}`",
            info.name
        );
        tables.push(CatalogueTable {
            name: info.name.to_string(),
            bindings,
        });
    }
    assert_eq!(
        tables.len(),
        CATALOGUE_TABLES,
        "catalogue table list length mismatch"
    );
    let total: usize = tables.iter().map(|table| table.bindings.len()).sum();
    assert_eq!(
        total, CATALOGUE_BINDINGS,
        "catalogue per-table counts do not sum to 898"
    );

    Catalogue {
        source: format!(
            "sabse-catalogue crate ({} tables / {} bindings; provenance {}: {} bytes, sha256 {})",
            stats.tables, stats.bindings, provenance.path, provenance.bytes, provenance.sha256
        ),
        sha256: provenance.sha256.to_string(),
        bytes: provenance.bytes as usize,
        tables,
    }
}

fn assert_valid_lua_identifier(name: &str, what: &str) {
    let mut chars = name.chars();
    let first = chars
        .next()
        .unwrap_or_else(|| panic!("empty catalogue {what}"));
    assert!(
        first.is_ascii_alphabetic() || first == '_',
        "catalogue {what} `{name}` is not a Lua identifier"
    );
    assert!(
        name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "catalogue {what} `{name}` is not a Lua identifier"
    );
}

fn write_catalogue_rs(out_dir: &Path, catalogue: &Catalogue) {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// @generated by sabse/crates/sabse-fakehost/build.rs — do not edit."
    );
    let _ = writeln!(out, "// Source: {}", catalogue.source);
    let _ = writeln!(
        out,
        "// {} tables / {} bindings",
        catalogue.tables.len(),
        catalogue.binding_count()
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// SHA-256 of the frozen EngineCatalog.json fixture this synthetic `_G` was generated from."
    );
    let _ = writeln!(
        out,
        "pub const CATALOGUE_SHA256: &str = {:?};",
        catalogue.sha256
    );
    let _ = writeln!(
        out,
        "/// Size of the frozen EngineCatalog.json fixture in bytes."
    );
    let _ = writeln!(
        out,
        "pub const CATALOGUE_BYTES: usize = {};",
        catalogue.bytes
    );
    let _ = writeln!(out, "/// Frozen catalogue schema identifier.");
    let _ = writeln!(
        out,
        "pub const CATALOGUE_SCHEMA: &str = {:?};",
        CATALOGUE_SCHEMA
    );
    let _ = writeln!(
        out,
        "/// Number of namespace tables in the synthetic `_G` (frozen catalogue fact)."
    );
    let _ = writeln!(
        out,
        "pub const CATALOGUE_TABLE_COUNT: usize = {};",
        catalogue.tables.len()
    );
    let _ = writeln!(
        out,
        "/// Number of binding names in the synthetic `_G` (frozen catalogue fact)."
    );
    let _ = writeln!(
        out,
        "pub const CATALOGUE_BINDING_COUNT: usize = {};",
        catalogue.binding_count()
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// The 26 Saboteur engine namespace tables and their binding names, in catalogue order."
    );
    let _ = writeln!(out, "pub static TABLES: &[TableSpec] = &[");
    for table in &catalogue.tables {
        let _ = writeln!(out, "    TableSpec {{");
        let _ = writeln!(out, "        name: {:?},", table.name);
        let _ = writeln!(out, "        bindings: &[");
        for binding in &table.bindings {
            let _ = writeln!(out, "            {binding:?},");
        }
        let _ = writeln!(out, "        ],");
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);

    // Per-binding C marker functions: one *distinct* `lua_CFunction` per catalogued binding. The
    // engine registers a distinct thunk per binding; giving the fake host one marker per binding lets
    // the M1 smoke command exercise the catalogue verifier's pointer-identity tier through a
    // host-owned `fake function pointer -> catalogued thunk VA` map (see `src/smoke.rs`). The marker
    // still returns its namespace table name (see `catalogue::push_binding_marker`).
    let binding_count = catalogue.binding_count();
    let mut starts: Vec<u32> = Vec::with_capacity(catalogue.tables.len() + 1);
    starts.push(0);
    for table in &catalogue.tables {
        starts.push(starts.last().copied().unwrap() + table.bindings.len() as u32);
    }
    assert_eq!(starts.last().copied(), Some(binding_count as u32));

    let _ = writeln!(
        out,
        "/// First global binding index of each namespace table (plus the end sentinel)."
    );
    let _ = writeln!(
        out,
        "pub(crate) static TABLE_BINDING_STARTS: [u32; {}] = {:?};",
        starts.len(),
        starts
    );
    let _ = writeln!(
        out,
        "/// Namespace-table index for each global binding index (0..{binding_count})."
    );
    let mut table_index_of: Vec<u16> = Vec::with_capacity(binding_count);
    for (table_index, table) in catalogue.tables.iter().enumerate() {
        for _ in &table.bindings {
            table_index_of.push(table_index as u16);
        }
    }
    let _ = writeln!(
        out,
        "pub(crate) static BINDING_TABLE_INDEX: [u16; {}] = {:?};",
        table_index_of.len(),
        table_index_of
    );
    let _ = writeln!(out);

    for index in 0..binding_count {
        let _ = writeln!(
            out,
            "unsafe extern \"C\" fn binding_marker_{index}(l: *mut crate::lua::lua_State) -> core::ffi::c_int {{"
        );
        let _ = writeln!(
            out,
            "    // SAFETY: Lua invokes this as a C function with a live `lua_State`;"
        );
        let _ = writeln!(
            out,
            "    // `push_binding_marker` only pushes a static table-name string and returns 1 result."
        );
        let _ = writeln!(
            out,
            "    unsafe {{ crate::catalogue::push_binding_marker(l, {index}) }}"
        );
        let _ = writeln!(out, "}}");
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Marker `lua_CFunction` per catalogued binding (used by the synthetic `_G` publisher)."
    );
    let _ = writeln!(
        out,
        "pub(crate) static BINDING_MARKERS: [crate::lua::lua_CFunction; {}] = [",
        binding_count
    );
    for index in 0..binding_count {
        let _ = writeln!(out, "    Some(binding_marker_{index}),");
    }
    let _ = writeln!(out, "];");

    let path = out_dir.join("catalogue_data.rs");
    fs::write(&path, out).unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
}
