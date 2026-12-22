//! Acceptance tests for the generated engine-facts catalogue (task M0-fixtures / plan M0.4–M0.5).
//!
//! These tests are the offline, game-free gate: they assert the baked tables still describe the
//! frozen research fixtures (counts, shape/nresults contract, VA ranges, build table, address
//! table, provenance hashes) and that the runtime validator rejects deliberately broken rows.

mod common;

use common::sha256_hex;
use sabse_catalogue::*;

// ------------------------------------------------------------------------------------------------
// Counts and table layout
// ------------------------------------------------------------------------------------------------

#[test]
fn crate_is_populated() {
    assert!(is_populated());
    assert_eq!(CATALOGUE_SCHEMA_VERSION, 1);
    assert_eq!(CATALOGUE_SCHEMA_ID, "sabse-engine-catalog/1");
    assert_eq!(GENERATOR, "sabse/tools/sync_fixtures.py");
    assert_eq!(PROVENANCE_SCHEMA, "sabse-catalogue-provenance/1");
}

#[test]
fn binding_and_table_counts_match_the_frozen_catalogue() {
    assert_eq!(binding_count(), 898);
    assert_eq!(bindings().len(), 898);
    assert_eq!(table_count(), 26);
    assert_eq!(tables().len(), 26);
    assert_eq!(BINDING_COUNT, 898);
    assert_eq!(TABLE_COUNT, 26);

    // Per-table counts are accessible and each table owns a contiguous, in-order row range.
    let mut next = 0usize;
    let mut total = 0usize;
    for info in tables() {
        assert_eq!(
            info.first_binding as usize, next,
            "table {} start",
            info.name
        );
        let rows = bindings_for_table(info.name).expect("every table must resolve");
        assert_eq!(rows.len(), info.count as usize, "table {} count", info.name);
        assert!(rows.iter().all(|row| row.table == info.name));
        next += info.count as usize;
        total += info.count as usize;
    }
    assert_eq!(next, 898);
    assert_eq!(total, 898);

    // Spot checks against the canonical table histogram.
    assert_eq!(table("Actor").unwrap().count, 111);
    assert_eq!(table("Util").unwrap().count, 173);
    assert_eq!(table("Zone").unwrap().count, 2);
    assert!(table("NoSuchTable").is_none());
    assert!(bindings_for_table("NoSuchTable").is_none());

    // Rows are sorted by (table, lua_name) as the catalogue promises.
    let mut previous: Option<(&str, &str)> = None;
    for row in bindings() {
        let key = (row.table, row.lua_name);
        if let Some(previous) = previous {
            assert!(previous < key, "binding order broken at {:?}", key);
        }
        previous = Some(key);
    }
}

#[test]
fn callback_name_counts() {
    // 61 registration-time lua_names contain "Callback"; 64 C++ symbols do (3 rows rename).
    let lua_names = bindings()
        .iter()
        .filter(|row| row.lua_name.contains("Callback"))
        .count();
    let cpp_symbols = bindings()
        .iter()
        .filter(|row| row.cpp_symbol.contains("Callback"))
        .count();
    assert_eq!(lua_names, 61);
    assert_eq!(cpp_symbols, 64);
}

#[test]
fn shape_family_and_nresults_rules() {
    let mut adapter = 0usize;
    let mut inlined = 0usize;
    let mut jmp = 0usize;
    let mut functor0 = 0usize;
    let mut functor0r = 0usize;
    let mut blank = 0usize;
    let mut inlined_impl_eq_thunk = 0usize;
    let mut lua_name_ne_cpp_symbol = 0usize;

    for row in bindings() {
        match row.shape {
            Shape::Adapter => {
                adapter += 1;
                assert_eq!(row.family, Family::LuaGlueFunctor0);
                assert_eq!(row.nresults, NResults::Fixed(1));
                assert!(!row.nresults_blank);
                assert_ne!(row.impl_va, row.thunk_va);
            }
            Shape::Inlined => {
                inlined += 1;
                assert_eq!(row.nresults, NResults::Fixed(1));
                assert_eq!(row.impl_va, row.thunk_va);
                if row.nresults_blank {
                    blank += 1;
                }
            }
            Shape::Jmp => {
                jmp += 1;
                assert_eq!(row.family, Family::LuaGlueFunctor0R);
                assert_eq!(row.nresults, NResults::Eax);
                assert!(!row.nresults_blank);
                assert_ne!(row.impl_va, row.thunk_va);
            }
        }
        match row.family {
            Family::LuaGlueFunctor0 => functor0 += 1,
            Family::LuaGlueFunctor0R => functor0r += 1,
        }
        if row.shape == Shape::Inlined && row.impl_va == row.thunk_va {
            inlined_impl_eq_thunk += 1;
        }
        if row.lua_name != row.cpp_symbol {
            lua_name_ne_cpp_symbol += 1;
        }
    }

    assert_eq!((adapter, inlined, jmp), (640, 86, 172));
    assert_eq!((functor0, functor0r), (722, 176));
    assert_eq!(blank, 17, "17 inlined rows carry the blank-nresults defect");
    assert_eq!(inlined_impl_eq_thunk, 86);
    assert_eq!(lua_name_ne_cpp_symbol, 256);

    let totals = expected_totals();
    assert_eq!(totals.bindings, 898);
    assert_eq!(totals.tables, 26);
    assert_eq!(totals.shapes_adapter, 640);
    assert_eq!(totals.shapes_inlined, 86);
    assert_eq!(totals.shapes_jmp, 172);
    assert_eq!(totals.families_functor0, 722);
    assert_eq!(totals.families_functor0r, 176);
    assert_eq!(totals.blank_nresults, 17);
    assert_eq!(totals.nresults_raw_blank, 17);
    assert_eq!(totals.nresults_raw_eax, 172);
    assert_eq!(totals.nresults_effective_eax, 172);
}

#[test]
fn game_and_corpus_facts() {
    let game = game();
    assert_eq!(game.title, "The Saboteur");
    assert_eq!(game.year, 2009);
    assert_eq!(game.platform, "win32-x86");
    assert_eq!(game.lua_version, "5.1");
    assert_eq!(game.lua_number, "float", "float Lua ABI is load-bearing");
    assert_eq!(game.tvalue_size_bytes, 8);
    assert_eq!(game.executable, "Saboteur.exe");

    assert_eq!(corpus().len(), 2);
    assert_eq!(corpus()[0].role, "registration_map");
    assert_eq!(corpus()[1].role, "lua_bindings");
    for source in corpus() {
        assert_eq!(source.rows, 898);
        assert_eq!(source.sha256.len(), 64);
    }
}

// ------------------------------------------------------------------------------------------------
// VA ranges and build identity
// ------------------------------------------------------------------------------------------------

fn assert_in_image(va: u32, what: &str) {
    assert!(
        (IMAGE_BASE..IMAGE_END).contains(&va),
        "{what} VA 0x{va:08x} outside the fixed image 0x{IMAGE_BASE:08x}..0x{IMAGE_END:08x}",
    );
}

#[test]
fn every_address_is_inside_the_fixed_image() {
    assert_eq!(IMAGE_BASE, 0x0040_0000);
    assert_eq!(SIZE_OF_IMAGE, 0x0123_ca40);
    assert_eq!(IMAGE_END, IMAGE_BASE + SIZE_OF_IMAGE);
    assert_eq!(build().image_base, IMAGE_BASE);
    assert_eq!(build().size_of_image, SIZE_OF_IMAGE);
    assert!(!build().aslr, "the catalogued image is fixed (no ASLR)");
    assert_eq!(build().machine, 0x014c);
    assert_eq!(build().sha256, PRIMARY_BUILD_SHA256);

    for row in bindings() {
        for va in [row.impl_va, row.thunk_va, row.stub_va, row.vtable_va] {
            assert_in_image(va, "binding");
        }
    }
    for address in addresses() {
        assert_in_image(address.va, "address");
        for check in address.checks {
            assert!(!check.bytes.is_empty());
        }
    }
    for site in hook_sites() {
        assert_in_image(site.va, "hook site");
        assert!(!site.fingerprint.is_empty());
    }
    for helper in lua_api() {
        if let Some(va) = helper.va {
            assert_in_image(va, "lua helper");
        }
        if let Some(fingerprint) = helper.fingerprint {
            assert!(!fingerprint.is_empty());
        }
    }
    for build in builds() {
        for check in build.passed_checks {
            assert_in_image(check.va, "build check");
        }
    }
}

#[test]
fn build_table_has_five_copies_with_primary_and_reference() {
    assert_eq!(build_count(), 5);
    assert_eq!(builds().len(), 5);
    assert_eq!(BUILD_SCHEMA_ID, "sabse-builds/1");

    assert_eq!(
        primary_build().sha256,
        "7c722494cbae056c4b3cf39d3b71deeaaaf3c91cafcc92c80582347c2ffa7e50"
    );
    assert_eq!(primary_build().id, "installed");
    assert_eq!(
        primary_build().classification,
        Classification::KnownCommunityPatched
    );
    assert_eq!(PRIMARY_BUILD_SHA256, primary_build().sha256);
    assert_eq!(PRIMARY_BUILD_INDEX, 0);

    assert_eq!(
        reference_build().sha256,
        "628cdbb64a5317fef66d3c2fe87ab063b0c659dfc92f5882b85828f90568e4ef"
    );
    assert_eq!(
        reference_build().classification,
        Classification::GogFamilyReference
    );
    assert_eq!(REFERENCE_BUILD_SHA256, reference_build().sha256);
    assert!(
        reference_build().vs_reference.is_none(),
        "reference has no diff against itself"
    );

    assert_eq!(
        builds()
            .iter()
            .filter(|build| build.classification == Classification::GogFamilyReference)
            .count(),
        1
    );
    assert_eq!(
        builds()
            .iter()
            .filter(|build| build.classification == Classification::KnownCommunityPatched)
            .count(),
        4
    );

    for build in builds() {
        assert_eq!(build.result, VerificationResult::Pass);
        assert_eq!(build.addresses, 36);
        assert_eq!(build.byte_checks_total, 22);
        assert_eq!(build.byte_checks_passed, 22);
        assert_eq!(build.byte_checks_failed, 0);
        assert!(build.failed_checks.is_empty());
        assert_eq!(build.passed_checks.len(), 22);
        assert_eq!(build.size, 14_834_176);
        assert_eq!(build.pe_timestamp, 1_260_570_238);
        assert_eq!(build.size_of_image, 19_122_752);
        assert_eq!(build.image_base, IMAGE_BASE);
        assert!(!build.aslr_capable);
        assert_eq!(build.number_of_sections, 5);
    }

    let diff = primary_build()
        .vs_reference
        .expect("patched primary build must carry a reference diff");
    assert_eq!(diff.reference_id, "keepdisguise-orig");
    assert_eq!(
        diff.claimed_sites_affected, 0,
        "community patches must not touch catalogued sites"
    );
    assert_eq!(diff.total_differing_bytes, 601);
    assert_eq!(diff.differing_runs, 24);
    assert_eq!(diff.differing_16_byte_windows, 0);
    assert!(!diff.largest_runs.is_empty());
    assert!(diff.largest_runs.len() <= diff.differing_runs as usize);

    // The catalogue's fallback copy list and the build fixture describe the same copies.
    assert_eq!(known_exe_copies().len(), 5);
    for copy in known_exe_copies() {
        assert!(
            builds().iter().any(|build| build.sha256 == copy.sha256),
            "known copy {} missing from the build fixture",
            copy.file
        );
    }
}

// ------------------------------------------------------------------------------------------------
// Hook sites, Lua API helpers, address table
// ------------------------------------------------------------------------------------------------

#[test]
fn hook_sites_include_the_publish_site() {
    assert_eq!(hook_sites().len(), 6);
    assert_eq!(HOOK_SITE_COUNT, 6);
    let publish = hook_sites()
        .iter()
        .find(|site| site.name == "lua_binding_publish")
        .expect("publish hook site missing");
    assert_eq!(publish.va, 0x006f_8a90);
    assert_eq!(
        publish.fingerprint,
        &[0x53, 0x55, 0x56, 0x57, 0x8b, 0xf1, 0x33, 0xff][..]
    );
    assert_eq!(publish.status, EvidenceStatus::Confirmed);
    assert!(hook_sites()
        .iter()
        .all(|site| site.status == EvidenceStatus::Confirmed));
}

#[test]
fn lua_api_helpers_match_the_catalogue() {
    assert_eq!(lua_api().len(), 16);
    assert_eq!(LUA_API_COUNT, 16);
    let pcall = lua_api()
        .iter()
        .find(|helper| helper.name == "lua_pcall")
        .expect("lua_pcall helper missing");
    assert_eq!(pcall.va, Some(0x0040_8310));
    assert_eq!(pcall.status, EvidenceStatus::Confirmed);
    assert_eq!(
        pcall.fingerprint,
        Some(&[0x55, 0xeb, 0x13, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc][..])
    );

    let open: Vec<&LuaApi> = lua_api()
        .iter()
        .filter(|helper| helper.status == EvidenceStatus::Open)
        .collect();
    assert_eq!(
        open.len(),
        2,
        "lua_tocfunction/lua_iscfunction are the two open helpers (O1)"
    );
    assert!(open.iter().all(|helper| helper.va.is_none()));

    let tvalue = lua_constants()
        .iter()
        .find(|constant| constant.name == "TValue_size_bytes")
        .expect("TValue size constant missing");
    assert_eq!(tvalue.value, Some(8));
}

#[test]
fn address_table_has_36_addresses_and_22_byte_checks() {
    assert_eq!(addresses().len(), 36);
    assert_eq!(ADDRESS_COUNT, 36);
    assert_eq!(ADDRESS_CHECK_COUNT, 22);
    assert_eq!(ADDRESS_SCHEMA_ID, "sabse-address-table/1");
    assert_eq!(ADDRESS_IMAGE_BASE, IMAGE_BASE);
    let highest_address_va = addresses()
        .iter()
        .map(|address| address.va)
        .max()
        .expect("address table is not empty");
    assert!(
        MAX_PLAUSIBLE_VA > highest_address_va,
        "plausibility ceiling must cover the address table"
    );

    let checks: usize = addresses().iter().map(|address| address.checks.len()).sum();
    assert_eq!(checks, 22);
    assert_eq!(
        addresses()
            .iter()
            .filter(|address| !address.expected_bytes.is_empty())
            .count(),
        20
    );
    assert_eq!(
        addresses()
            .iter()
            .filter(|a| a.kind == AddressKind::HookSite)
            .count(),
        5
    );
    assert_eq!(
        addresses()
            .iter()
            .filter(|a| a.kind == AddressKind::DirectCall)
            .count(),
        6
    );
    assert_eq!(
        addresses()
            .iter()
            .filter(|a| a.kind == AddressKind::GlobalRead)
            .count(),
        8
    );
    assert_eq!(
        addresses()
            .iter()
            .filter(|a| a.kind == AddressKind::DataReference)
            .count(),
        1
    );
    assert_eq!(
        addresses()
            .iter()
            .filter(|a| a.kind == AddressKind::CodeSignature)
            .count(),
        16
    );

    let lua_pcall = addresses()
        .iter()
        .find(|address| address.name == "LUA_PCALL")
        .expect("LUA_PCALL address missing");
    assert_eq!(lua_pcall.va, 0x0040_8310);
    assert_eq!(lua_pcall.kind, AddressKind::HookSite);
    assert_eq!(lua_pcall.detour, Some("pcall_detour"));
    assert_eq!(lua_pcall.install_gate, Some("always"));
    assert_eq!(
        lua_pcall.expected_bytes,
        &[0x55, 0xeb, 0x13, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc][..]
    );

    let publish = addresses()
        .iter()
        .find(|address| address.name == "REGISTER_BINDINGS")
        .expect("REGISTER_BINDINGS address missing");
    assert_eq!(publish.va, 0x006f_8a90);
    assert_eq!(publish.kind, AddressKind::HookSite);
    assert_eq!(
        publish.expected_bytes,
        &[0x53, 0x55, 0x56, 0x57, 0x8b, 0xf1, 0x33, 0xff][..]
    );

    for address in addresses() {
        assert!(address.verify);
        assert!(address.source_line > 0);
        assert!(!address.source_file.is_empty());
        assert_eq!(address.names[0], address.name);
        assert_eq!(
            address.detour.is_some(),
            address.kind == AddressKind::HookSite
        );
    }
}

#[test]
fn known_defects_are_preserved() {
    assert_eq!(known_defects().len(), 2);
    let blank = known_defects()
        .iter()
        .find(|defect| defect.id == "nresults-blank-inlined")
        .expect("blank-nresults defect missing");
    assert_eq!(blank.count, 17);
    assert!(known_defects()
        .iter()
        .any(|defect| defect.id == "list-insert-sites-vs-stanzas"));
}

// ------------------------------------------------------------------------------------------------
// Provenance manifest (generated artifact vs frozen sources)
// ------------------------------------------------------------------------------------------------

#[test]
fn generated_files_match_their_manifest_hashes() {
    let files = generated_files();
    assert_eq!(
        files.len(),
        4,
        "four data files are hashed (the manifest cannot hash itself)"
    );
    for entry in files {
        let bytes: &[u8] = match entry.file {
            "address_data.rs" => {
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/src/generated/address_data.rs"
                ))
            }
            "build_data.rs" => {
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/src/generated/build_data.rs"
                ))
            }
            "catalog_data.rs" => {
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/src/generated/catalog_data.rs"
                ))
            }
            "mod.rs" => {
                include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/generated/mod.rs"))
            }
            other => panic!("manifest lists unexpected generated file {other}"),
        };
        assert_eq!(
            sha256_hex(bytes),
            entry.sha256,
            "generated file hash mismatch for {}",
            entry.file
        );
    }
}

#[test]
fn source_provenance_matches_the_vendored_fixtures() {
    let expected = [
        (
            "engine_catalog",
            "fixtures/frozen/EngineCatalog.json",
            "cc41156e7efab206c1967c913d6562b5c541459e1f8a33b2a3a9cc5c9c87814e",
        ),
        (
            "builds",
            "fixtures/frozen/builds.json",
            "4639d6e1b2041d675ed7701eb662f89454254a2caeb6d8cba109229c83b68eab",
        ),
        (
            "addresses",
            "fixtures/frozen/addresses.json",
            "30a45d318233a20245b46d3dad104d9b86ec8c3d2965465d122fe8d613d45f20",
        ),
    ];
    assert_eq!(provenance().len(), expected.len());

    let root = common::repo_root();
    let mut payload = String::from(PROVENANCE_SCHEMA);
    payload.push('\n');
    for (source, (role, path, digest)) in provenance().iter().zip(expected) {
        assert_eq!(source.role, role);
        assert_eq!(source.path, path);
        assert_eq!(
            source.sha256, digest,
            "vendored source hash changed for {path}"
        );
        let bytes = std::fs::read(root.join(path))
            .unwrap_or_else(|error| panic!("cannot read vendored fixture {path}: {error}"));
        assert_eq!(source.bytes as usize, bytes.len());
        assert_eq!(
            sha256_hex(&bytes),
            source.sha256,
            "vendored source file drifted: {path}"
        );
        payload.push_str(&format!(
            "{}\t{}\t{}\n",
            source.role, source.path, source.sha256
        ));
    }

    assert_eq!(provenance_hash(), COMBINED_PROVENANCE_SHA256);
    assert_eq!(
        sha256_hex(payload.as_bytes()),
        provenance_hash(),
        "combined provenance hash"
    );
    assert_eq!(provenance_hash().len(), 64);
    assert!(provenance_hash()
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
}

// ------------------------------------------------------------------------------------------------
// Runtime validator
// ------------------------------------------------------------------------------------------------

#[test]
fn validate_accepts_the_embedded_catalogue() {
    let stats = validate().expect("embedded catalogue must validate");
    assert_eq!(
        stats,
        CatalogueStats {
            bindings: 898,
            tables: 26,
            builds: 5,
            addresses: 36,
            address_checks: 22,
            hook_sites: 6,
            lua_api: 16,
        }
    );
}

#[test]
fn validator_rejects_synthetic_bad_rows() {
    let base = bindings()[0];
    assert_eq!(base.shape, Shape::Adapter);

    assert_eq!(validate_bindings(&[]), Err(ValidationError::NoBindings));

    let bad_shape = [Binding {
        family: Family::LuaGlueFunctor0R,
        ..base
    }];
    assert_eq!(
        validate_bindings(&bad_shape),
        Err(ValidationError::ShapeFamilyMismatch { index: 0 })
    );

    let bad_nresults = [Binding {
        nresults: NResults::Eax,
        ..base
    }];
    assert_eq!(
        validate_bindings(&bad_nresults),
        Err(ValidationError::NResultsRuleMismatch { index: 0 })
    );

    let bad_blank = [Binding {
        nresults_blank: true,
        ..base
    }];
    assert_eq!(
        validate_bindings(&bad_blank),
        Err(ValidationError::BlankFlagMismatch { index: 0 })
    );

    let bad_va = [Binding {
        vtable_va: 0x0000_1000,
        ..base
    }];
    assert_eq!(
        validate_bindings(&bad_va),
        Err(ValidationError::BindingVaOutOfImage {
            index: 0,
            va: 0x0000_1000
        })
    );

    let unsorted = [bindings()[1], bindings()[0]];
    assert_eq!(
        validate_bindings(&unsorted),
        Err(ValidationError::BindingNotSorted { index: 1 })
    );

    let inlined = bindings()
        .iter()
        .find(|row| row.shape == Shape::Inlined)
        .expect("inlined row missing");
    let bad_pointer = [Binding {
        thunk_va: inlined.thunk_va + 0x10,
        ..*inlined
    }];
    assert_eq!(
        validate_bindings(&bad_pointer),
        Err(ValidationError::PointerRuleMismatch { index: 0 })
    );

    let empty_name = [Binding {
        lua_name: "",
        ..base
    }];
    assert_eq!(
        validate_bindings(&empty_name),
        Err(ValidationError::BindingFieldEmpty { index: 0 })
    );

    // Every rejection has an attributable Display line (no silent fallbacks).
    for error in [
        ValidationError::NoBindings,
        ValidationError::ShapeFamilyMismatch { index: 3 },
        ValidationError::AddressCheckCountMismatch {
            expected: 22,
            actual: 0,
        },
    ] {
        assert!(!error.to_string().is_empty());
    }
}
