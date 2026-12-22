//! Bridge between the generated `sabse-catalogue` data and the core's build gate / runtime verification.
//!
//! This is the only module allowed to translate catalogue rows into the core's `BuildIdentity`,
//! `SignatureCheck`, `BindingSpec` types. Everything is `&'static` data from the generated crate; nothing
//! engine-specific is hand-typed here (architecture decision D6).

use crate::bindings::{self, BindingProbe, BindingSpec, VerifyReport};
use crate::buildgate::{BuildIdentity, SignatureCheck};
use crate::pe::PeImage;

/// Build identity for the gate, from the frozen build fixture.
///
/// All five local copies share one layout: same image base/SizeOfImage/sections/timestamp. The SHA-256
/// allowlist is populated for logging/telemetry only (the gate never refuses on an unknown hash when the
/// signatures match — product spec §7.1).
pub fn build_identity() -> BuildIdentity {
    let primary = sabse_catalogue::primary_build();
    BuildIdentity {
        known_sha256: sabse_catalogue::builds()
            .iter()
            .map(|b| b.sha256.to_string())
            .collect(),
        size_of_image: primary.size_of_image,
        image_base: primary.image_base,
        timestamp: primary.pe_timestamp,
        sections: sabse_catalogue::catalog_sections()
            .iter()
            .map(|s| s.name.to_string())
            .collect(),
    }
}

/// Required code signatures for the engine features: the 6 catalogued hook sites plus every catalogued
/// address byte check that has expected bytes. Deduplicated by `(va, length, bytes)`.
pub fn signature_checks() -> Vec<SignatureCheck> {
    let mut out: Vec<SignatureCheck> = Vec::new();
    let mut push = |name: &str, va: u32, bytes: &[u8], required: bool| {
        if bytes.is_empty() {
            return;
        }
        if out.iter().any(|s| s.va == va && s.expected == bytes) {
            return;
        }
        out.push(SignatureCheck {
            name: name.to_string(),
            va,
            expected: bytes.to_vec(),
            required,
        });
    };

    for hook in sabse_catalogue::hook_sites() {
        push(hook.name, hook.va, hook.fingerprint, true);
    }
    for addr in sabse_catalogue::addresses() {
        if !addr.verify {
            continue;
        }
        push(addr.name, addr.va, addr.expected_bytes, true);
        for check in addr.checks {
            push(addr.name, addr.va, check.bytes, true);
        }
    }
    out
}

/// The 898 catalogued bindings as runtime specs (expected `lua_CFunction` = thunk VA; the image is
/// fixed at `0x0040_0000` with no ASLR/relocations, so the absolute pointer equals the catalogued VA).
pub fn binding_specs() -> Vec<BindingSpec<'static>> {
    sabse_catalogue::bindings()
        .iter()
        .map(|b| BindingSpec {
            table: b.table,
            name: b.lua_name,
            expected_ptr: Some(b.thunk_va),
        })
        .collect()
}

/// Verify the live VM's published tables against the catalogue (called once per VM generation).
pub fn verify_bindings<P: BindingProbe>(probe: &mut P) -> VerifyReport {
    let specs = binding_specs();
    bindings::verify(probe, &specs)
}

/// Build ids a manifest may declare in `gameBuilds` (v0.1: the GOG family; `"any"` is always accepted by
/// the model). Kept coarse on purpose: the signature set is what actually decides compatibility.
pub fn known_build_ids() -> Vec<String> {
    let mut ids = vec!["gog-family".to_string()];
    let primary = sabse_catalogue::primary_build();
    // The fixture does not carry a marketing version; expose the sha prefix as a diagnostic id too.
    ids.push(format!(
        "gog-sha-{}",
        &primary.sha256[..12.min(primary.sha256.len())]
    ));
    ids
}

/// Catalogue health check used by boot: fail-closed if the generated data is malformed.
pub fn validate_catalogue() -> Result<sabse_catalogue::CatalogueStats, String> {
    sabse_catalogue::validate().map_err(|e| format!("catalogue invalid: {e}"))
}

/// Verify the gate's signature addresses map into the *actual* image (defensive: the fixture is checked
/// against a real PE32 file when one is available). Returns the number of checks whose VA is not file-backed.
pub fn count_non_file_backed(pe: &PeImage) -> usize {
    signature_checks()
        .iter()
        .filter(|s| pe.bytes_at_va(s.va, s.expected.len()).is_none())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_matches_frozen_fixture() {
        let id = build_identity();
        assert_eq!(id.image_base, 0x0040_0000);
        assert_eq!(id.size_of_image, 0x0123_ca40);
        assert_eq!(
            id.sections,
            vec![".text", ".rdata", ".data", ".rsrc", ".secu"]
        );
        assert_eq!(id.known_sha256.len(), 5);
        assert!(id
            .known_sha256
            .iter()
            .any(|h| h == "7c722494cbae056c4b3cf39d3b71deeaaaf3c91cafcc92c80582347c2ffa7e50"));
        assert!(id
            .known_sha256
            .iter()
            .any(|h| h == "628cdbb64a5317fef66d3c2fe87ab063b0c659dfc92f5882b85828f90568e4ef"));
    }

    #[test]
    fn signature_set_covers_hooks_and_addresses() {
        let sigs = signature_checks();
        assert!(sigs.len() >= 6, "at least the 6 hook sites");
        assert!(sigs
            .iter()
            .any(|s| s.va == 0x006f_8a90 && s.name.contains("publish")));
        assert!(
            sigs.iter().all(|s| s.required),
            "all engine-feature signatures are required"
        );
        // Dedup invariant: no two identical (va, bytes) pairs.
        for (i, a) in sigs.iter().enumerate() {
            for b in sigs.iter().skip(i + 1) {
                assert!(
                    !(a.va == b.va && a.expected == b.expected),
                    "duplicate signature {:#x}",
                    a.va
                );
            }
        }
    }

    #[test]
    fn binding_specs_are_complete() {
        let specs = binding_specs();
        assert_eq!(specs.len(), 898);
        let mut tables: Vec<&str> = specs.iter().map(|s| s.table).collect();
        tables.sort_unstable();
        tables.dedup();
        assert_eq!(tables.len(), 26);
        // The publish registration map is the authority; every row tells us the thunk pointer.
        assert!(specs.iter().all(|s| s.expected_ptr.is_some()));
        assert!(specs
            .iter()
            .any(|s| s.table == "Actor" && s.name == "Ragdoll"));
    }

    /// Probe that answers exactly what the catalogue expects (the fake host proves the same logic against
    /// the real generated Lua VM; this test proves the mapping/verify loop).
    struct CatalogueEchoProbe {
        specs: Vec<BindingSpec<'static>>,
    }

    impl BindingProbe for CatalogueEchoProbe {
        fn table_exists(&mut self, table: &str) -> bool {
            self.specs.iter().any(|s| s.table == table)
        }
        fn field_is_function(&mut self, table: &str, name: &str) -> bool {
            self.specs
                .iter()
                .any(|s| s.table == table && s.name == name)
        }
        fn function_ptr(&mut self, table: &str, name: &str) -> Option<u32> {
            self.specs
                .iter()
                .find(|s| s.table == table && s.name == name)
                .and_then(|s| s.expected_ptr)
        }
    }

    #[test]
    fn verify_898_against_echo_probe() {
        let specs = binding_specs();
        let mut probe = CatalogueEchoProbe {
            specs: specs.clone(),
        };
        let report = super::bindings::verify(&mut probe, &specs);
        assert!(report.ok(), "report: {report:?}");
        assert_eq!(report.checked, 898);
        assert!(report.identity_available);
        assert!(report.summary().contains("898/898"));
    }

    #[test]
    fn catalogue_validation_is_fail_closed() {
        let stats = validate_catalogue().expect("generated catalogue must validate");
        assert_eq!(stats.bindings, 898);
        assert_eq!(stats.tables, 26);
        assert_eq!(stats.builds, 5);
        assert_eq!(stats.addresses, 36);
        assert_eq!(stats.address_checks, 22);
        assert_eq!(stats.hook_sites, 6);
    }

    #[test]
    fn known_build_ids_contain_gog_family() {
        let ids = known_build_ids();
        assert!(ids.iter().any(|s| s == "gog-family"));
        assert_eq!(ids.len(), 2);
    }
}
