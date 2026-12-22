//! Offline validation of the generated catalogue data.
//!
//! The core is expected to call [`validate`] once before it trusts the catalogue (fail closed:
//! if the baked tables do not satisfy their own schema, engine features are refused). The same
//! checks run from `tests/fixtures.rs` so a drifted regeneration cannot ship.
//!
//! Everything here is `no_std`, allocation-free and deterministic: validation is a linear scan
//! over the generated tables plus a handful of O(n²) uniqueness checks over the small tables.

use crate::generated::{address_data, build_data, catalog_data, manifest};
use crate::model::*;

/// Result of [`validate`]: the row counts that were checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogueStats {
    pub bindings: usize,
    pub tables: usize,
    pub builds: usize,
    pub addresses: usize,
    pub address_checks: usize,
    pub hook_sites: usize,
    pub lua_api: usize,
}

/// Why a catalogue table failed validation. Every variant is attributable (module contract:
/// no silent fallbacks), and [`core::fmt::Display`] renders a log-ready line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationError {
    /// The binding table is empty (the crate stub was never generated).
    NoBindings,
    /// A binding row has an empty identifying string.
    BindingFieldEmpty { index: usize },
    /// `(table, lua_name)` is not strictly ascending (duplicate or unsorted row).
    BindingNotSorted { index: usize },
    /// The thunk shape and glue family disagree.
    ShapeFamilyMismatch { index: usize },
    /// The thunk shape and return-count contract disagree.
    NResultsRuleMismatch { index: usize },
    /// The blank-`nresults` defect flag is set on a row where it is not allowed.
    BlankFlagMismatch { index: usize },
    /// The `impl_va`/`thunk_va` pointer rule does not hold for the shape.
    PointerRuleMismatch { index: usize },
    /// A binding VA falls outside the fixed image.
    BindingVaOutOfImage { index: usize, va: u32 },
    /// The tables table disagrees with the row count.
    TableCountMismatch { table_index: usize },
    /// Two table groups are not contiguous in the binding table.
    TableGrouping { table_index: usize },
    /// A per-table count disagrees with the catalogue's canonical table counts.
    CanonicalTableCountMismatch { table_index: usize },
    /// A computed corpus total disagrees with the catalogue's canonical totals.
    TotalsMismatch { field: &'static str },
    /// The build table does not have the expected number of rows.
    BuildCountMismatch { expected: usize, actual: usize },
    /// The build table does not contain a primary (catalogued) executable copy.
    PrimaryBuildMissing,
    /// The build table does not contain exactly one GOG-family reference copy.
    ReferenceBuildMismatch,
    /// A build row fails its own verification (result/counts/checks disagree).
    BuildVerificationMismatch { build_index: usize },
    /// A build identity field disagrees with the engine catalogue's build key.
    BuildIdentityMismatch { build_index: usize },
    /// A byte check attached to a build falls outside the fixed image.
    BuildCheckVaOutOfImage { build_index: usize, va: u32 },
    /// The catalogue's known-exe-copy list and the build fixture disagree.
    KnownExeCopiesMismatch,
    /// The hook-site table count changed.
    HookSiteCountMismatch { expected: usize, actual: usize },
    /// Two hook sites share a name.
    HookSiteDuplicateName { index: usize },
    /// A hook-site VA or fingerprint is invalid.
    HookSiteInvalid { index: usize },
    /// The address table count changed.
    AddressCountMismatch { expected: usize, actual: usize },
    /// Two address rows share a VA.
    AddressDuplicateVa { index: usize, va: u32 },
    /// An address VA falls outside the fixed image.
    AddressVaOutOfImage { index: usize, va: u32 },
    /// An address row's expected bytes and byte checks disagree.
    AddressCheckMismatch { index: usize },
    /// An address row is not marked as verified.
    AddressNotVerified { index: usize },
    /// The address byte-check total changed.
    AddressCheckCountMismatch { expected: usize, actual: usize },
    /// The address table's image base disagrees with the engine catalogue.
    AddressImageBaseMismatch,
    /// The Lua-API helper count changed.
    LuaApiCountMismatch { expected: usize, actual: usize },
    /// Two Lua-API helpers share a name.
    LuaApiDuplicateName { index: usize },
    /// A Lua-API helper VA/evidence combination is invalid.
    LuaApiInvalid { index: usize },
    /// The Lua-constant count changed.
    LuaConstantCountMismatch { expected: usize, actual: usize },
    /// The provenance manifest is malformed.
    ProvenanceMalformed,
    /// Two generated-file manifest entries share a file name.
    GeneratedFileDuplicate { index: usize },
}

impl core::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ValidationError::NoBindings => write!(f, "binding table is empty"),
            ValidationError::BindingFieldEmpty { index } => {
                write!(f, "binding row {index} has an empty table/name field")
            }
            ValidationError::BindingNotSorted { index } => {
                write!(
                    f,
                    "binding row {index} is not strictly sorted by (table, lua_name)"
                )
            }
            ValidationError::ShapeFamilyMismatch { index } => {
                write!(f, "binding row {index}: shape and family disagree")
            }
            ValidationError::NResultsRuleMismatch { index } => {
                write!(f, "binding row {index}: shape and nresults disagree")
            }
            ValidationError::BlankFlagMismatch { index } => {
                write!(
                    f,
                    "binding row {index}: blank-nresults flag not allowed for this shape"
                )
            }
            ValidationError::PointerRuleMismatch { index } => {
                write!(f, "binding row {index}: impl_va/thunk_va rule violated")
            }
            ValidationError::BindingVaOutOfImage { index, va } => {
                write!(f, "binding row {index}: VA 0x{va:08x} outside the image")
            }
            ValidationError::TableCountMismatch { table_index } => {
                write!(f, "table {table_index}: count/row-range mismatch")
            }
            ValidationError::TableGrouping { table_index } => {
                write!(
                    f,
                    "table {table_index}: bindings are not contiguous per table"
                )
            }
            ValidationError::CanonicalTableCountMismatch { table_index } => {
                write!(
                    f,
                    "table {table_index}: count disagrees with canonical table counts"
                )
            }
            ValidationError::TotalsMismatch { field } => {
                write!(
                    f,
                    "corpus total `{field}` disagrees with the generated rows"
                )
            }
            ValidationError::BuildCountMismatch { expected, actual } => {
                write!(f, "build table has {actual} rows, expected {expected}")
            }
            ValidationError::PrimaryBuildMissing => write!(f, "primary build copy not found"),
            ValidationError::ReferenceBuildMismatch => {
                write!(f, "expected exactly one GOG-family reference build")
            }
            ValidationError::BuildVerificationMismatch { build_index } => {
                write!(
                    f,
                    "build {build_index}: verification counts/result disagree"
                )
            }
            ValidationError::BuildIdentityMismatch { build_index } => {
                write!(
                    f,
                    "build {build_index}: identity disagrees with the catalogue build key"
                )
            }
            ValidationError::BuildCheckVaOutOfImage { build_index, va } => {
                write!(
                    f,
                    "build {build_index}: check VA 0x{va:08x} outside the image"
                )
            }
            ValidationError::KnownExeCopiesMismatch => {
                write!(
                    f,
                    "known-executable-copy list disagrees with the build fixture"
                )
            }
            ValidationError::HookSiteCountMismatch { expected, actual } => {
                write!(f, "hook-site table has {actual} rows, expected {expected}")
            }
            ValidationError::HookSiteDuplicateName { index } => {
                write!(f, "hook site {index}: duplicate name")
            }
            ValidationError::HookSiteInvalid { index } => {
                write!(f, "hook site {index}: invalid VA or empty fingerprint")
            }
            ValidationError::AddressCountMismatch { expected, actual } => {
                write!(f, "address table has {actual} rows, expected {expected}")
            }
            ValidationError::AddressDuplicateVa { index, va } => {
                write!(f, "address row {index}: duplicate VA 0x{va:08x}")
            }
            ValidationError::AddressVaOutOfImage { index, va } => {
                write!(f, "address row {index}: VA 0x{va:08x} outside the image")
            }
            ValidationError::AddressCheckMismatch { index } => {
                write!(
                    f,
                    "address row {index}: expected bytes do not match its byte checks"
                )
            }
            ValidationError::AddressNotVerified { index } => {
                write!(f, "address row {index}: not marked verified")
            }
            ValidationError::AddressCheckCountMismatch { expected, actual } => {
                write!(
                    f,
                    "address table has {actual} byte checks, expected {expected}"
                )
            }
            ValidationError::AddressImageBaseMismatch => {
                write!(f, "address-table image base disagrees with the catalogue")
            }
            ValidationError::LuaApiCountMismatch { expected, actual } => {
                write!(
                    f,
                    "Lua-API helper table has {actual} rows, expected {expected}"
                )
            }
            ValidationError::LuaApiDuplicateName { index } => {
                write!(f, "Lua-API helper {index}: duplicate name")
            }
            ValidationError::LuaApiInvalid { index } => {
                write!(f, "Lua-API helper {index}: VA/evidence combination invalid")
            }
            ValidationError::LuaConstantCountMismatch { expected, actual } => {
                write!(
                    f,
                    "Lua-constant table has {actual} rows, expected {expected}"
                )
            }
            ValidationError::ProvenanceMalformed => {
                write!(f, "provenance manifest is malformed")
            }
            ValidationError::GeneratedFileDuplicate { index } => {
                write!(f, "generated-file manifest entry {index}: duplicate file")
            }
        }
    }
}

// --------------------------------------------------------------------------------------------------
// Helpers
// --------------------------------------------------------------------------------------------------

fn in_image(va: u32) -> bool {
    (catalog_data::IMAGE_BASE..catalog_data::IMAGE_END).contains(&va)
}

fn is_lower_hex_64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn shape_ok(binding: &Binding) -> bool {
    match binding.shape {
        Shape::Adapter => {
            binding.family == Family::LuaGlueFunctor0
                && binding.nresults == NResults::Fixed(1)
                && !binding.nresults_blank
                && binding.impl_va != binding.thunk_va
        }
        Shape::Inlined => {
            binding.nresults == NResults::Fixed(1) && binding.impl_va == binding.thunk_va
        }
        Shape::Jmp => {
            binding.family == Family::LuaGlueFunctor0R
                && binding.nresults == NResults::Eax
                && !binding.nresults_blank
                && binding.impl_va != binding.thunk_va
        }
    }
}

// --------------------------------------------------------------------------------------------------
// Binding validation (shape rules only; used by tests with synthetic rows)
// --------------------------------------------------------------------------------------------------

/// Validate the shape/naming/VA rules of a binding table without comparing it to the embedded
/// canonical totals. Useful for negative tests: pass synthetic rows and assert the rejection.
pub fn validate_bindings(rows: &[Binding]) -> Result<(), ValidationError> {
    if rows.is_empty() {
        return Err(ValidationError::NoBindings);
    }
    for (index, binding) in rows.iter().enumerate() {
        if binding.table.is_empty() || binding.lua_name.is_empty() || binding.cpp_symbol.is_empty()
        {
            return Err(ValidationError::BindingFieldEmpty { index });
        }
        if !shape_ok(binding) {
            // Distinguish the individual rule failures for attributable diagnostics.
            match binding.shape {
                Shape::Adapter | Shape::Jmp
                    if (binding.shape == Shape::Adapter
                        && binding.family != Family::LuaGlueFunctor0)
                        || (binding.shape == Shape::Jmp
                            && binding.family != Family::LuaGlueFunctor0R) =>
                {
                    return Err(ValidationError::ShapeFamilyMismatch { index });
                }
                Shape::Adapter | Shape::Jmp
                    if binding.nresults
                        != match binding.shape {
                            Shape::Jmp => NResults::Eax,
                            _ => NResults::Fixed(1),
                        } =>
                {
                    return Err(ValidationError::NResultsRuleMismatch { index });
                }
                Shape::Adapter | Shape::Jmp if binding.nresults_blank => {
                    return Err(ValidationError::BlankFlagMismatch { index });
                }
                Shape::Inlined if binding.nresults != NResults::Fixed(1) => {
                    return Err(ValidationError::NResultsRuleMismatch { index });
                }
                _ => return Err(ValidationError::PointerRuleMismatch { index }),
            }
        }
        for va in [
            binding.impl_va,
            binding.thunk_va,
            binding.stub_va,
            binding.vtable_va,
        ] {
            if !in_image(va) {
                return Err(ValidationError::BindingVaOutOfImage { index, va });
            }
        }
        if index > 0 {
            let previous = &rows[index - 1];
            let ordered = (previous.table, previous.lua_name) < (binding.table, binding.lua_name);
            if !ordered {
                return Err(ValidationError::BindingNotSorted { index });
            }
        }
    }
    Ok(())
}

// --------------------------------------------------------------------------------------------------
// Full validation
// --------------------------------------------------------------------------------------------------

fn validate_tables(rows: &[Binding]) -> Result<(), ValidationError> {
    let tables = catalog_data::TABLES;
    let canonical = catalog_data::CANONICAL_TABLE_COUNTS;
    if tables.len() != canonical.len() {
        return Err(ValidationError::CanonicalTableCountMismatch { table_index: 0 });
    }
    let mut cursor: usize = 0;
    for (table_index, table) in tables.iter().enumerate() {
        if table.count == 0 || cursor + table.count as usize > rows.len() {
            return Err(ValidationError::TableCountMismatch { table_index });
        }
        if table.first_binding != cursor as u32 {
            return Err(ValidationError::TableCountMismatch { table_index });
        }
        for row in &rows[cursor..cursor + table.count as usize] {
            if row.table != table.name {
                return Err(ValidationError::TableGrouping { table_index });
            }
        }
        if canonical[table_index] != (table.name, table.count) {
            return Err(ValidationError::CanonicalTableCountMismatch { table_index });
        }
        cursor += table.count as usize;
    }
    if cursor != rows.len()
        || rows.len() != catalog_data::BINDING_COUNT
        || tables.len() != catalog_data::TABLE_COUNT
    {
        return Err(ValidationError::TableCountMismatch {
            table_index: tables.len().saturating_sub(1),
        });
    }
    Ok(())
}

fn validate_totals(rows: &[Binding]) -> Result<(), ValidationError> {
    let totals = &catalog_data::EXPECTED_TOTALS;
    let mut stats = Totals {
        bindings: rows.len() as u32,
        tables: catalog_data::TABLES.len() as u32,
        shapes_adapter: 0,
        shapes_inlined: 0,
        shapes_jmp: 0,
        families_functor0: 0,
        families_functor0r: 0,
        nresults_raw_blank: 0,
        nresults_raw_one: 0,
        nresults_raw_eax: 0,
        nresults_effective_one: 0,
        nresults_effective_eax: 0,
        inlined_impl_eq_thunk: 0,
        lua_name_ne_cpp_symbol: 0,
        blank_nresults: 0,
    };
    for binding in rows {
        match binding.shape {
            Shape::Adapter => stats.shapes_adapter += 1,
            Shape::Inlined => stats.shapes_inlined += 1,
            Shape::Jmp => stats.shapes_jmp += 1,
        }
        match binding.family {
            Family::LuaGlueFunctor0 => stats.families_functor0 += 1,
            Family::LuaGlueFunctor0R => stats.families_functor0r += 1,
        }
        if binding.nresults_blank {
            stats.nresults_raw_blank += 1;
            stats.blank_nresults += 1;
        } else if binding.nresults == NResults::Eax {
            stats.nresults_raw_eax += 1;
        } else {
            stats.nresults_raw_one += 1;
        }
        match binding.nresults {
            NResults::Eax => stats.nresults_effective_eax += 1,
            NResults::Fixed(_) => stats.nresults_effective_one += 1,
        }
        if binding.shape == Shape::Inlined && binding.impl_va == binding.thunk_va {
            stats.inlined_impl_eq_thunk += 1;
        }
        if binding.lua_name != binding.cpp_symbol {
            stats.lua_name_ne_cpp_symbol += 1;
        }
    }
    let checks: [(&'static str, u32, u32); 14] = [
        ("bindings", stats.bindings, totals.bindings),
        ("tables", stats.tables, totals.tables),
        (
            "shapes_adapter",
            stats.shapes_adapter,
            totals.shapes_adapter,
        ),
        (
            "shapes_inlined",
            stats.shapes_inlined,
            totals.shapes_inlined,
        ),
        ("shapes_jmp", stats.shapes_jmp, totals.shapes_jmp),
        (
            "families_functor0",
            stats.families_functor0,
            totals.families_functor0,
        ),
        (
            "families_functor0r",
            stats.families_functor0r,
            totals.families_functor0r,
        ),
        (
            "nresults_raw_blank",
            stats.nresults_raw_blank,
            totals.nresults_raw_blank,
        ),
        (
            "nresults_raw_one",
            stats.nresults_raw_one,
            totals.nresults_raw_one,
        ),
        (
            "nresults_raw_eax",
            stats.nresults_raw_eax,
            totals.nresults_raw_eax,
        ),
        (
            "nresults_effective_one",
            stats.nresults_effective_one,
            totals.nresults_effective_one,
        ),
        (
            "nresults_effective_eax",
            stats.nresults_effective_eax,
            totals.nresults_effective_eax,
        ),
        (
            "inlined_impl_eq_thunk",
            stats.inlined_impl_eq_thunk,
            totals.inlined_impl_eq_thunk,
        ),
        (
            "lua_name_ne_cpp_symbol",
            stats.lua_name_ne_cpp_symbol,
            totals.lua_name_ne_cpp_symbol,
        ),
    ];
    for (field, computed, expected) in checks {
        if computed != expected {
            return Err(ValidationError::TotalsMismatch { field });
        }
    }
    if stats.blank_nresults != totals.blank_nresults {
        return Err(ValidationError::TotalsMismatch {
            field: "blank_nresults",
        });
    }
    Ok(())
}

fn validate_builds() -> Result<(), ValidationError> {
    let builds = build_data::BUILDS;
    let expected = build_data::BUILD_COUNT;
    if builds.len() != expected {
        return Err(ValidationError::BuildCountMismatch {
            expected,
            actual: builds.len(),
        });
    }
    let catalog_build = &catalog_data::CATALOG_BUILD;
    let primary = builds
        .get(build_data::PRIMARY_BUILD_INDEX)
        .ok_or(ValidationError::PrimaryBuildMissing)?;
    if primary.sha256 != catalog_data::PRIMARY_BUILD_SHA256
        || primary.sha256 != catalog_build.sha256
        || primary.size != catalog_build.size
        || primary.pe_timestamp != catalog_build.timestamp
        || primary.size_of_image != catalog_build.size_of_image
    {
        return Err(ValidationError::PrimaryBuildMissing);
    }
    let mut references = 0usize;
    let mut reference_sha: Option<&'static str> = None;
    for (build_index, build) in builds.iter().enumerate() {
        if !is_lower_hex_64(build.sha256) {
            return Err(ValidationError::BuildIdentityMismatch { build_index });
        }
        if build.size == 0
            || build.image_base != catalog_data::IMAGE_BASE
            || build.size_of_image != catalog_data::SIZE_OF_IMAGE
            || build.machine != catalog_build.machine
            || build.aslr_capable
            || build.number_of_sections != catalog_build.sections_count
        {
            return Err(ValidationError::BuildIdentityMismatch { build_index });
        }
        if build.result != VerificationResult::Pass
            || build.byte_checks_failed != 0
            || build.errors != 0
            || !build.failed_checks.is_empty()
            || build.byte_checks_total != build.byte_checks_passed
            || build.passed_checks.len() != build.byte_checks_total as usize
            || build.byte_checks_total as usize != address_data::ADDRESS_CHECK_COUNT
            || build.addresses as usize != address_data::ADDRESS_COUNT
        {
            return Err(ValidationError::BuildVerificationMismatch { build_index });
        }
        for check in build.passed_checks {
            if !in_image(check.va) {
                return Err(ValidationError::BuildCheckVaOutOfImage {
                    build_index,
                    va: check.va,
                });
            }
        }
        match build.classification {
            Classification::GogFamilyReference => {
                references += 1;
                reference_sha = Some(build.sha256);
                if build.vs_reference.is_some() {
                    return Err(ValidationError::ReferenceBuildMismatch);
                }
            }
            Classification::KnownCommunityPatched | Classification::Unknown => {
                if let Some(diff) = build.vs_reference {
                    if diff.claimed_sites_affected != 0 || !diff.claimed_site_overlaps.is_empty() {
                        return Err(ValidationError::BuildVerificationMismatch { build_index });
                    }
                }
            }
        }
    }
    if references != 1
        || reference_sha != Some(catalog_data::REFERENCE_BUILD_SHA256)
        || build_data::REFERENCE_BUILD_SHA256 != catalog_data::REFERENCE_BUILD_SHA256
    {
        return Err(ValidationError::ReferenceBuildMismatch);
    }
    let reference = builds
        .get(build_data::REFERENCE_BUILD_INDEX)
        .ok_or(ValidationError::ReferenceBuildMismatch)?;
    if reference.classification != Classification::GogFamilyReference {
        return Err(ValidationError::ReferenceBuildMismatch);
    }
    // Known-copy list and build fixture must describe the same five executable copies.
    let copies = catalog_data::KNOWN_EXE_COPIES;
    if copies.len() != builds.len() {
        return Err(ValidationError::KnownExeCopiesMismatch);
    }
    for copy in copies {
        if !is_lower_hex_64(copy.sha256) || !builds.iter().any(|build| build.sha256 == copy.sha256)
        {
            return Err(ValidationError::KnownExeCopiesMismatch);
        }
    }
    for build in builds {
        if !copies.iter().any(|copy| copy.sha256 == build.sha256) {
            return Err(ValidationError::KnownExeCopiesMismatch);
        }
    }
    Ok(())
}

fn validate_hook_sites() -> Result<(), ValidationError> {
    let sites = catalog_data::HOOK_SITES;
    let expected = catalog_data::HOOK_SITE_COUNT;
    if sites.len() != expected {
        return Err(ValidationError::HookSiteCountMismatch {
            expected,
            actual: sites.len(),
        });
    }
    for (index, site) in sites.iter().enumerate() {
        if site.name.is_empty() || !in_image(site.va) || site.fingerprint.is_empty() {
            return Err(ValidationError::HookSiteInvalid { index });
        }
        for earlier in &sites[..index] {
            if earlier.name == site.name {
                return Err(ValidationError::HookSiteDuplicateName { index });
            }
        }
        if site.status != EvidenceStatus::Confirmed {
            return Err(ValidationError::HookSiteInvalid { index });
        }
    }
    Ok(())
}

fn validate_addresses() -> Result<(), ValidationError> {
    if address_data::ADDRESS_IMAGE_BASE != catalog_data::IMAGE_BASE {
        return Err(ValidationError::AddressImageBaseMismatch);
    }
    if address_data::MAX_PLAUSIBLE_VA <= catalog_data::IMAGE_END {
        return Err(ValidationError::AddressImageBaseMismatch);
    }
    let addresses = address_data::ADDRESSES;
    let expected = address_data::ADDRESS_COUNT;
    if addresses.len() != expected {
        return Err(ValidationError::AddressCountMismatch {
            expected,
            actual: addresses.len(),
        });
    }
    let mut checks = 0usize;
    for (index, address) in addresses.iter().enumerate() {
        if address.name.is_empty() || address.names.is_empty() || address.names[0] != address.name {
            return Err(ValidationError::AddressCheckMismatch { index });
        }
        if !in_image(address.va) {
            return Err(ValidationError::AddressVaOutOfImage {
                index,
                va: address.va,
            });
        }
        for earlier in &addresses[..index] {
            if earlier.va == address.va {
                return Err(ValidationError::AddressDuplicateVa {
                    index,
                    va: address.va,
                });
            }
        }
        if !address.verify {
            return Err(ValidationError::AddressNotVerified { index });
        }
        if address.source_file.is_empty() || address.source_line == 0 {
            return Err(ValidationError::AddressCheckMismatch { index });
        }
        if address.detour.is_some() != (address.kind == AddressKind::HookSite) {
            return Err(ValidationError::AddressCheckMismatch { index });
        }
        checks += address.checks.len();
        let mut expected_bytes_matched = address.expected_bytes.is_empty();
        for check in address.checks {
            if check.bytes.is_empty() {
                return Err(ValidationError::AddressCheckMismatch { index });
            }
            if check.kind == CheckKind::CodeSignature
                && !address.expected_bytes.is_empty()
                && check.bytes == address.expected_bytes
            {
                expected_bytes_matched = true;
            }
        }
        if !expected_bytes_matched {
            return Err(ValidationError::AddressCheckMismatch { index });
        }
        if address.checks.is_empty() != address.expected_bytes.is_empty() {
            return Err(ValidationError::AddressCheckMismatch { index });
        }
    }
    if checks != address_data::ADDRESS_CHECK_COUNT {
        return Err(ValidationError::AddressCheckCountMismatch {
            expected: address_data::ADDRESS_CHECK_COUNT,
            actual: checks,
        });
    }
    Ok(())
}

fn validate_lua_api() -> Result<(), ValidationError> {
    let helpers = catalog_data::LUA_API;
    let expected = catalog_data::LUA_API_COUNT;
    if helpers.len() != expected {
        return Err(ValidationError::LuaApiCountMismatch {
            expected,
            actual: helpers.len(),
        });
    }
    let mut open = 0usize;
    for (index, helper) in helpers.iter().enumerate() {
        if helper.name.is_empty() || helper.evidence.is_empty() {
            return Err(ValidationError::LuaApiInvalid { index });
        }
        if helper.status == EvidenceStatus::Open {
            open += 1;
            if helper.va.is_some() {
                return Err(ValidationError::LuaApiInvalid { index });
            }
        } else {
            match helper.va {
                Some(va) if in_image(va) => {}
                _ => return Err(ValidationError::LuaApiInvalid { index }),
            }
        }
        for earlier in &helpers[..index] {
            if earlier.name == helper.name {
                return Err(ValidationError::LuaApiDuplicateName { index });
            }
        }
    }
    if open != 2 {
        return Err(ValidationError::LuaApiInvalid { index: 0 });
    }
    if catalog_data::LUA_CONSTANTS.len() != catalog_data::LUA_CONSTANT_COUNT {
        return Err(ValidationError::LuaConstantCountMismatch {
            expected: catalog_data::LUA_CONSTANT_COUNT,
            actual: catalog_data::LUA_CONSTANTS.len(),
        });
    }
    Ok(())
}

fn validate_provenance() -> Result<(), ValidationError> {
    let sources = manifest::SOURCE_PROVENANCE;
    if sources.len() != 3 {
        return Err(ValidationError::ProvenanceMalformed);
    }
    let mut expected_roles = ["engine_catalog", "builds", "addresses"].iter();
    for source in sources {
        if source.path.is_empty() || source.bytes == 0 || !is_lower_hex_64(source.sha256) {
            return Err(ValidationError::ProvenanceMalformed);
        }
        match expected_roles.next() {
            Some(role) if *role == source.role => {}
            _ => return Err(ValidationError::ProvenanceMalformed),
        }
    }
    if expected_roles.next().is_some() {
        return Err(ValidationError::ProvenanceMalformed);
    }
    let files = manifest::GENERATED_FILES;
    if files.is_empty() {
        return Err(ValidationError::ProvenanceMalformed);
    }
    for (index, file) in files.iter().enumerate() {
        if file.file.is_empty() || !is_lower_hex_64(file.sha256) {
            return Err(ValidationError::ProvenanceMalformed);
        }
        for earlier in &files[..index] {
            if earlier.file == file.file {
                return Err(ValidationError::GeneratedFileDuplicate { index });
            }
        }
    }
    if !is_lower_hex_64(manifest::COMBINED_PROVENANCE_SHA256) {
        return Err(ValidationError::ProvenanceMalformed);
    }
    Ok(())
}

/// Validate every generated table against its own schema and canonical counts.
///
/// This is the fail-closed check the core runs before trusting the baked catalogue, and the
/// acceptance test for M0.5's catalogue fixture. `Ok` returns the checked row counts.
pub fn validate() -> Result<CatalogueStats, ValidationError> {
    let rows = catalog_data::BINDINGS;
    validate_bindings(rows)?;
    validate_tables(rows)?;
    validate_totals(rows)?;
    validate_builds()?;
    validate_hook_sites()?;
    validate_addresses()?;
    validate_lua_api()?;
    validate_provenance()?;
    if catalog_data::IMAGE_END
        != catalog_data::IMAGE_BASE.saturating_add(catalog_data::SIZE_OF_IMAGE)
    {
        return Err(ValidationError::AddressImageBaseMismatch);
    }
    if catalog_data::CATALOG_BUILD.aslr {
        return Err(ValidationError::BuildIdentityMismatch { build_index: 0 });
    }
    Ok(CatalogueStats {
        bindings: rows.len(),
        tables: catalog_data::TABLES.len(),
        builds: build_data::BUILDS.len(),
        addresses: address_data::ADDRESSES.len(),
        address_checks: address_data::ADDRESSES
            .iter()
            .map(|address| address.checks.len())
            .sum::<usize>(),
        hook_sites: catalog_data::HOOK_SITES.len(),
        lua_api: catalog_data::LUA_API.len(),
    })
}
