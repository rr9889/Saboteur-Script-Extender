//! Machine-checked engine-facts catalogue for **The Saboteur** (SABSE).
//!
//! This zero-dependency, `no_std`, allocation-free data crate is the single place where the
//! SABSE core may obtain engine facts (architecture decision D6: "the catalogue is the single
//! source of truth for every engine fact"). Nothing here is hand-typed: the `generated` modules
//! are produced by `sabse/tools/sync_fixtures.py` from the **frozen** research fixtures and are
//! validated by [`validate`] before use:
//!
//! | Source (frozen, read-only) | Content |
//! |---|---|
//! | `sabse-research/prior-art-vase/catalogue/EngineCatalog.json` | 898 Lua bindings / 26 tables, build key, 6 hook sites, 16 Lua-C-API helpers, Lua constants, known exe copies, defect register |
//! | `sabse-research/in-process-audit/address-table/builds.json` | 5 executable identities, per-build byte-check results, diffs against the GOG-family reference |
//! | `sabse-research/in-process-audit/address-table/addresses.json` | 36 addresses, 22 byte checks, image range |
//!
//! M0 consumers: the PE/signature build gate (M0.4) embeds the build table and per-site byte
//! checks; the catalogue loader/verifier (M0.5) embeds the binding table and verifies
//! `_G[table][name]` existence + function type per VM generation.
//!
//! # Regeneration (deterministic)
//!
//! From `sabse/`:
//!
//! ```text
//! python tools/sync_fixtures.py          # rewrite src/generated/
//! python tools/sync_fixtures.py --check  # exit 1 if src/generated/ is stale
//! python tools/check_fixtures.py         # CI gate: frozen hashes + independent counts
//! ```
//!
//! Two runs over the same frozen fixtures are byte-identical; the generated manifest records the
//! sha256 of every source JSON ([`provenance`], [`provenance_hash`]) and of every generated file
//! ([`generated_files`]) so `tests/fixtures.rs` can prove the baked artifact matches the sources.
//!
//! # Fail-closed use
//!
//! ```no_run
//! match sabse_catalogue::validate() {
//!     Ok(stats) => {
//!         // 898 bindings, 26 tables, 5 builds, 36 addresses, 22 byte checks, 6 hook sites.
//!         let _ = stats;
//!     }
//!     Err(error) => {
//!         // Attribution: never trust a malformed baked catalogue.
//!         let _ = error.to_string();
//!     }
//! }
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod generated;
mod model;
mod validate;

pub use generated::address_data::{
    ADDRESS_CHECK_COUNT, ADDRESS_COUNT, ADDRESS_IMAGE_BASE, ADDRESS_SCHEMA_ID, MAX_PLAUSIBLE_VA,
};
pub use generated::build_data::{
    BUILD_COUNT, BUILD_SCHEMA_ID, PRIMARY_BUILD_INDEX, PRIMARY_BUILD_SHA256, REFERENCE_BUILD_INDEX,
    REFERENCE_BUILD_SHA256,
};
pub use generated::catalog_data::{
    BINDING_COUNT, CATALOGUE_SCHEMA_ID, HOOK_SITE_COUNT, IMAGE_BASE, IMAGE_END, LUA_API_COUNT,
    LUA_CONSTANT_COUNT, SIZE_OF_IMAGE, TABLE_COUNT,
};
pub use generated::manifest::{
    COMBINED_PROVENANCE_SHA256, GENERATED_FILES, GENERATOR, PROVENANCE_SCHEMA,
};
pub use model::*;
pub use validate::{validate, validate_bindings, CatalogueStats, ValidationError};

/// Version of the Rust-facing catalogue data layout (bump on any layout/API change).
pub const CATALOGUE_SCHEMA_VERSION: u32 = 1;

/// The 898 catalogued Lua bindings, sorted by `(table, lua_name)`.
///
/// Each row is a registration-time fact: `_G[binding.table][binding.lua_name]` is the engine
/// binding whose `lua_CFunction` pointer is `module_base + (binding.thunk_va - image_base)`.
pub fn bindings() -> &'static [Binding] {
    generated::catalog_data::BINDINGS
}

/// Number of catalogued Lua bindings (898).
pub fn binding_count() -> usize {
    BINDING_COUNT
}

/// The 26 namespace tables (`_G[table]`), sorted by name, with counts and row offsets.
pub fn tables() -> &'static [TableInfo] {
    generated::catalog_data::TABLES
}

/// Number of namespace tables (26).
pub fn table_count() -> usize {
    TABLE_COUNT
}

/// Look up one namespace table by name.
pub fn table(name: &str) -> Option<&'static TableInfo> {
    tables().iter().find(|table| table.name == name)
}

/// The binding rows registered under one namespace table (contiguous slice), if the table exists.
pub fn bindings_for_table(name: &str) -> Option<&'static [Binding]> {
    let info = table(name)?;
    let start = info.first_binding as usize;
    let end = start + info.count as usize;
    bindings().get(start..end)
}

/// Game identity facts (title, Lua ABI: Lua 5.1 with `lua_Number = float`).
pub fn game() -> &'static Game {
    &generated::catalog_data::GAME
}

/// Source-corpus provenance recorded inside the engine catalogue (registration map + RTTI list).
pub fn corpus() -> &'static [CorpusFile] {
    generated::catalog_data::CORPUS
}

/// Build identity the catalogued address layout is valid for (the `build` key).
pub fn build() -> &'static CatalogBuild {
    &generated::catalog_data::CATALOG_BUILD
}

/// PE sections of the catalogued executable (fixed mapping at `0x0040_0000`).
pub fn catalog_sections() -> &'static [PeSection] {
    generated::catalog_data::CATALOG_SECTIONS
}

/// Canonical corpus totals the bindings table must reproduce (checked by [`validate`]).
pub fn expected_totals() -> &'static Totals {
    &generated::catalog_data::EXPECTED_TOTALS
}

/// The 6 catalogued native hook sites with prologue fingerprints (publish site included).
pub fn hook_sites() -> &'static [HookSite] {
    generated::catalog_data::HOOK_SITES
}

/// The 16 stock Lua C-API helpers SABSE needs, with their evidence tiers.
pub fn lua_api() -> &'static [LuaApi] {
    generated::catalog_data::LUA_API
}

/// Lua ABI constants (pseudo-indices, `TValue` size, open stack-limit item).
pub fn lua_constants() -> &'static [LuaConstant] {
    generated::catalog_data::LUA_CONSTANTS
}

/// The 5 executable copies known at research time (catalogue fallback list).
pub fn known_exe_copies() -> &'static [KnownExeCopy] {
    generated::catalog_data::KNOWN_EXE_COPIES
}

/// Recorded catalogue defects (kept as facts, never silently normalised away).
pub fn known_defects() -> &'static [KnownDefect] {
    generated::catalog_data::KNOWN_DEFECTS
}

/// The 5 executable copies of the build fixture (primary first, reference third).
pub fn builds() -> &'static [Build] {
    generated::build_data::BUILDS
}

/// Number of executable copies in the build fixture (5).
pub fn build_count() -> usize {
    BUILD_COUNT
}

/// The primary (catalogued) executable copy: the installed GOG-family build `7c722494…`.
pub fn primary_build() -> &'static Build {
    &builds()[PRIMARY_BUILD_INDEX]
}

/// The GOG-family reference copy `628cdbb6…` (not pristine retail; see the fixture notes).
pub fn reference_build() -> &'static Build {
    &builds()[REFERENCE_BUILD_INDEX]
}

/// The 36 addresses of the offline address table with their expected bytes.
pub fn addresses() -> &'static [Address] {
    generated::address_data::ADDRESSES
}

/// sha256 of the three frozen source JSON files (one [`SourceFile`] each).
pub fn provenance() -> &'static [SourceFile] {
    generated::manifest::SOURCE_PROVENANCE
}

/// Combined provenance hash (`sha256` over the provenance schema + source hashes).
///
/// Any change to a source fixture changes this value, which makes a stale generated tree
/// detectable in logs and tests without re-reading the JSON at runtime.
pub fn provenance_hash() -> &'static str {
    COMBINED_PROVENANCE_SHA256
}

/// sha256 of every generated Rust file (re-checked by `tests/fixtures.rs`).
pub fn generated_files() -> &'static [GeneratedFile] {
    GENERATED_FILES
}

/// True when the generated tables are populated (M0 acceptance: the stub has been replaced).
pub fn is_populated() -> bool {
    !bindings().is_empty() && !builds().is_empty() && provenance_hash().len() == 64
}
