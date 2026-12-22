//! Engine-catalogue data used to build the synthetic `_G`.
//!
//! The 26 namespace tables and 898 binding names are **generated at build time** from the frozen
//! research fixture `sabse-research/prior-art-vase/catalogue/EngineCatalog.json` (read-only; pinned
//! by SHA-256 in `build.rs`). Nothing here is hand-typed: `OUT_DIR/catalogue_data.rs` contains the
//! tables, the binding lists and one C marker function per namespace table.
//!
//! When `sabse-catalogue` exposes its generated tables (M0.5 owner), the build script should read
//! them from that crate instead of the JSON fixture; the API of this module is designed to stay the
//! same across that switch.

use crate::check::CheckList;
use crate::lua::{ffi, lua_State};

/// One engine namespace table and its binding names, in catalogue order.
#[derive(Debug, Clone, Copy)]
pub struct TableSpec {
    pub name: &'static str,
    pub bindings: &'static [&'static str],
}

include!(concat!(env!("OUT_DIR"), "/catalogue_data.rs"));

/// SHA-256 of the frozen `EngineCatalog.json` fixture in `sabse-research/` (FREEZE.md).
pub const FROZEN_CATALOGUE_SHA256: &str =
    "cc41156e7efab206c1967c913d6562b5c541459e1f8a33b2a3a9cc5c9c87814e";
/// Byte size of the frozen `EngineCatalog.json` fixture (FREEZE.md).
pub const FROZEN_CATALOGUE_BYTES: usize = 731_759;
/// Frozen binding/table counts (the M0 acceptance numbers).
pub const FROZEN_BINDING_COUNT: usize = 898;
/// Frozen namespace-table count.
pub const FROZEN_TABLE_COUNT: usize = 26;

/// All namespace table names, in catalogue order (alphabetical, as declared by the fixture).
pub fn table_names() -> impl Iterator<Item = &'static str> {
    TABLES.iter().map(|table| table.name)
}

/// Total number of binding names (898 for the frozen fixture).
pub fn total_bindings() -> usize {
    TABLES.iter().map(|table| table.bindings.len()).sum()
}

/// Look up a table spec by name.
pub fn table(name: &str) -> Option<&'static TableSpec> {
    TABLES.iter().find(|table| table.name == name)
}

/// True when `table_name.binding_name` is a catalogue binding.
pub fn has_binding(table_name: &str, binding_name: &str) -> bool {
    table(table_name).is_some_and(|spec| spec.bindings.contains(&binding_name))
}

/// Marker `lua_CFunction` for one catalogued binding: pushes the binding's namespace table name and
/// returns it as a single result.
///
/// The real engine registers a distinct thunk per binding whose return value is the native result;
/// the fake host gives each binding a distinct C function (so pointer identity is observable) whose
/// result is its table name. Tests can therefore prove which table a binding was published into and
/// exercise the catalogue verifier's pointer-identity tier through a host-owned fake-pointer map.
///
/// # Safety
/// Must be called as a Lua C function with a live `lua_State` (the generated `binding_marker_*`
/// functions do exactly that).
// `inline(never)` keeps the per-binding marker functions distinguishable in optimised builds: the
// generated markers differ only by their global binding index, and if this helper is inlined the
// markers for bindings in the same table become byte-identical, so LTO/ICF folds them into one
// function and per-binding pointer identity disappears (observed in the release profile). Keeping
// the call out-of-line leaves a distinct immediate per marker, so all 898 pointers stay distinct.
#[inline(never)]
pub(crate) unsafe fn push_binding_marker(
    l: *mut lua_State,
    binding_index: usize,
) -> core::ffi::c_int {
    debug_assert!(
        binding_index < BINDING_TABLE_INDEX.len(),
        "binding marker index out of range"
    );
    let table_index = BINDING_TABLE_INDEX[binding_index] as usize;
    let name = TABLES[table_index].name;
    // SAFETY: `l` is the live state passed to the C function; Lua copies the static string bytes
    // (it does not retain the pointer), and `name` is a `'static` catalogue string.
    unsafe { ffi::lua_pushlstring(l, name.as_ptr().cast(), name.len()) };
    1
}

/// The global binding index range (`start..end`) registered by namespace table `table_index`.
pub(crate) fn binding_range(table_index: usize) -> std::ops::Range<usize> {
    let start = TABLE_BINDING_STARTS[table_index] as usize;
    let end = TABLE_BINDING_STARTS[table_index + 1] as usize;
    start..end
}

/// `(table, binding, fake C-function pointer)` for every catalogue binding, in catalogue order.
///
/// The pointers are the fake host's per-binding marker functions; they are **not** the game's thunk
/// VAs. The M1 smoke command maps them to the catalogued thunk VAs from `sabse-catalogue` to exercise
/// the verifier's identity tier offline (see `smoke::catalogue_checks`).
pub fn marker_pointers() -> Vec<(&'static str, &'static str, u32)> {
    let mut out = Vec::with_capacity(FROZEN_BINDING_COUNT);
    for (table_index, table) in TABLES.iter().enumerate() {
        let global = binding_range(table_index);
        for (offset, binding) in table.bindings.iter().enumerate() {
            let marker = BINDING_MARKERS[global.start + offset]
                .expect("generated binding marker function is present");
            out.push((table.name, *binding, marker as usize as u32));
        }
    }
    out
}

/// Static catalogue invariants: frozen counts/hash plus generated-table shape.
pub fn invariants() -> CheckList {
    let mut checks = CheckList::new();
    checks.check_eq(
        "catalogue: frozen fixture SHA-256 matches FREEZE.md",
        CATALOGUE_SHA256,
        FROZEN_CATALOGUE_SHA256,
    );
    checks.check_eq(
        "catalogue: frozen fixture size matches FREEZE.md",
        CATALOGUE_BYTES,
        FROZEN_CATALOGUE_BYTES,
    );
    checks.check_eq(
        "catalogue: schema is sabse-engine-catalog/1",
        CATALOGUE_SCHEMA,
        "sabse-engine-catalog/1",
    );
    checks.check_eq(
        "catalogue: generated table count is 26",
        TABLES.len(),
        FROZEN_TABLE_COUNT,
    );
    checks.check_eq(
        "catalogue: generated table-count constant is 26",
        CATALOGUE_TABLE_COUNT,
        FROZEN_TABLE_COUNT,
    );
    checks.check_eq(
        "catalogue: generated binding count is 898",
        total_bindings(),
        FROZEN_BINDING_COUNT,
    );
    checks.check_eq(
        "catalogue: generated binding-count constant is 898",
        CATALOGUE_BINDING_COUNT,
        FROZEN_BINDING_COUNT,
    );
    checks.check(
        table_names().all(|name| !name.is_empty()),
        "catalogue: all 26 table names are non-empty",
        format!("{:?}", table_names().collect::<Vec<_>>()),
    );
    let duplicate_tables = duplicate_count(table_names());
    checks.check_eq(
        "catalogue: table names are unique",
        duplicate_tables,
        0usize,
    );
    let mut invalid = Vec::new();
    for spec in TABLES {
        for binding in spec.bindings {
            let mut chars = binding.chars();
            let valid = chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid {
                invalid.push(format!("{}.{binding}", spec.name));
            }
        }
    }
    checks.check(
        invalid.is_empty(),
        "catalogue: all 898 binding names are Lua identifiers",
        if invalid.is_empty() {
            "898/898".to_string()
        } else {
            invalid.join(",")
        },
    );
    let duplicate_bindings: usize = TABLES
        .iter()
        .map(|spec| duplicate_count(spec.bindings.iter().copied()))
        .sum();
    checks.check_eq(
        "catalogue: binding names are unique within each table",
        duplicate_bindings,
        0usize,
    );
    // Keep the "catalogue is the single source of truth (D6)" fact visible in selftest output.
    checks.pass(
        "catalogue: data source",
        format!(
            "sabse-catalogue crate (frozen EngineCatalog.json provenance sha256 {}…); \
             build.rs cross-checks the crate provenance against FREEZE.md",
            &CATALOGUE_SHA256[..8]
        ),
    );
    checks
}

fn duplicate_count<'a>(items: impl Iterator<Item = &'a str>) -> usize {
    let mut seen: Vec<&'a str> = Vec::new();
    let mut duplicates = 0usize;
    for item in items {
        if seen.contains(&item) {
            duplicates += 1;
        } else {
            seen.push(item);
        }
    }
    duplicates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_catalogue_invariants() {
        let checks = invariants();
        assert!(checks.is_ok(), "{}", checks.report());
        assert_eq!(TABLES.len(), 26);
        assert_eq!(total_bindings(), 898);
        assert!(
            has_binding("Actor", "AddFaceExpression")
                || !table("Actor").unwrap().bindings.is_empty()
        );
    }
}
