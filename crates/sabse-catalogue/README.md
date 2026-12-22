# sabse-catalogue — generated engine-facts data crate

Zero-dependency, `no_std`, allocation-free Rust crate that is the **single source of engine facts**
for SABSE (architecture decision D6 / plan items M0.4–M0.5). The core must never hand-type an
address, table name, build hash or hook fingerprint: it reads them from this crate.

Nothing in `src/generated/` is written by hand. `tools/sync_fixtures.py` derives the Rust tables
from the **vendored, frozen fixtures** in `fixtures/frozen/` and records their provenance;
`validate()` and the tests prove the baked tables still match their sources. The repository is
self-contained: the vendored copies make this crate buildable/testable in a clean `git archive`
export with no access to the research dossier (`sabse-research/`, outside this repo).

## Frozen inputs (vendored, read-only)

| Vendored source | sha256 | Content used here |
|---|---|---|
| `fixtures/frozen/EngineCatalog.json` | `cc41156e…87814e` | 898 bindings / 26 tables, build key, 6 hook sites, 16 Lua C-API helpers, Lua constants, 5 known exe copies, defect register, corpus provenance |
| `fixtures/frozen/builds.json` | `4639d6e1…b68eab` | 5 executable identities, 22/22 byte-check results per build, diffs vs the GOG-family reference |
| `fixtures/frozen/addresses.json` | `30a45d31…f5e1f20` | 36 addresses, 22 byte checks, fixed image range |

The files are byte-identical to their frozen research-dossier originals
(`sabse-research/prior-art-vase/catalogue/EngineCatalog.json`,
`sabse-research/in-process-audit/address-table/builds.json`,
`sabse-research/in-process-audit/address-table/addresses.json`); source paths, hashes, sizes and
the freeze date are recorded in [`fixtures/frozen/PROVENANCE.md`](../../fixtures/frozen/PROVENANCE.md).

The first two hashes are listed in `sabse-research/FREEZE.md`. `addresses.json` is frozen by the
same research pass (its hash is recorded in `builds.json:fixture.addresses_sha256` and asserted
here); it is not in the FREEZE hash table, so this crate records it as provenance too.

The installed executable (`Saboteur.exe`, sha256 `7c722494…f2a7e50`) is the catalogue build key;
the GOG-family reference copy is `628cdbb6…68e4ef` (hash CONFIRMED, pristine-retail provenance
OPEN — see the build fixture notes). The game install is never read by this crate or its tools.

## Generated files (`src/generated/`, all `#[generated]`)

| File | Content |
|---|---|
| `catalog_data.rs` | `BINDINGS` (898 rows), `TABLES` (26 rows + counts + first-row offsets), `CANONICAL_TABLE_COUNTS`, `EXPECTED_TOTALS`, `GAME`, `CORPUS`, `CATALOG_BUILD`, `CATALOG_SECTIONS`, `HOOK_SITES` (6), `LUA_API` (16), `LUA_CONSTANTS` (5), `KNOWN_EXE_COPIES` (5), `KNOWN_DEFECTS` (2), image/build constants |
| `build_data.rs` | `BUILDS` (5 rows: identity, classification, per-check results, `vs_reference` diffs), `BUILD_COUNT`, `PRIMARY_BUILD_INDEX` (0), `REFERENCE_BUILD_INDEX` (1), primary/reference sha256 |
| `address_data.rs` | `ADDRESSES` (36 rows: names, kind, VA, expected bytes, byte checks, source file/line, detour/gate), `ADDRESS_COUNT`, `ADDRESS_CHECK_COUNT` (22), image constants |
| `manifest.rs` | `SOURCE_PROVENANCE` (3 vendored JSONs with repository-relative path + sha256 + byte size), `GENERATED_FILES` (sha256 of the other generated files), `COMBINED_PROVENANCE_SHA256` |
| `mod.rs` | generated module declarations |

Generated data is **typed**, not copied JSON: `Shape`, `Family`, `NResults`, `EvidenceStatus`,
`Classification`, `VerificationResult`, `CheckKind`, `AddressKind` are enums; VAs are `u32`;
expected bytes are `&'static [u8]`; rows are `&'static [T]` so the core iterates without parsing.

## Public API

```rust
use sabse_catalogue as cat;

cat::bindings();              // &[Binding] — 898 rows, sorted by (table, lua_name)
cat::binding_count();         // 898
cat::tables();                // &[TableInfo] — 26 tables, counts + first_binding offsets
cat::bindings_for_table("Util"); // contiguous &[Binding] or None
cat::build();                 // &CatalogBuild — build key the address layout is valid for
cat::builds();                // &[Build] — 5 executable copies
cat::primary_build();         // installed copy 7c722494…
cat::reference_build();       // GOG-family reference 628cdbb6…
cat::hook_sites();            // &[HookSite] — 6 sites incl. publish 0x006f8a90
cat::addresses();             // &[Address] — 36 addresses / 22 byte checks
cat::lua_api();               // &[LuaApi] — 16 helpers (2 open: lua_tocfunction/lua_iscfunction)
cat::game(); cat::corpus(); cat::catalog_sections(); cat::lua_constants();
cat::known_exe_copies(); cat::known_defects(); cat::expected_totals();
cat::provenance();            // &[SourceFile] — source hashes
cat::provenance_hash();       // combined hash (see below)
cat::generated_files();       // &[GeneratedFile] — generated-file hashes
cat::is_populated();          // true once the stub is replaced
cat::validate();              // fail-closed: Result<CatalogueStats, ValidationError>
cat::validate_bindings(rows); // shape-rule validator usable with synthetic rows
```

Constants: `PRIMARY_BUILD_SHA256`, `REFERENCE_BUILD_SHA256`, `IMAGE_BASE` (`0x0040_0000`),
`SIZE_OF_IMAGE`, `IMAGE_END`, `BINDING_COUNT`, `TABLE_COUNT`, `BUILD_COUNT`, `ADDRESS_COUNT`,
`ADDRESS_CHECK_COUNT`, `HOOK_SITE_COUNT`, `LUA_API_COUNT`, plus the fixture schema ids.

## Regeneration

Run from `sabse/` (the generator resolves paths from its own location, so any CWD works):

```text
python tools/sync_fixtures.py            # rewrite src/generated/ (deterministic)
python tools/sync_fixtures.py --check    # exit 0 = current, 1 = stale, 2 = fixture error
python tools/check_fixtures.py           # CI gate: frozen hashes + independent invariant checks
cargo test -p sabse-catalogue            # crate acceptance tests (i686-pc-windows-msvc)
```

Only `fixtures/frozen/` is required. When the research dossier is present (or
`--research-root <path>` is given) the tools additionally prove the vendored copies and the
dossier still agree, so drift is caught in both directions:

```text
python tools/sync_fixtures.py --check --research-root ../sabse-research
python tools/check_fixtures.py --research-root ../sabse-research
```

A full standalone-export proof (self-contained, no dossier access) is
`pwsh -File ci/fresh-export.ps1`, which `git archive`s the committed repository, runs the
fixture gate and the Rust tests inside the export, and fails on any missing/tracked drift.

Determinism: the generator emits LF, stable ordering (source order for rows, sorted where the
source is a mapping, sorted file names in the manifest), no timestamps, no absolute paths and no
locale-dependent formatting. Two runs over the same frozen inputs are byte-identical; this is
enforced by `--check` in CI and by `cargo test`.

Do **not** edit `src/generated/*.rs`: change `tools/sync_fixtures.py` (or the frozen fixture, via
the project's unfreeze procedure) and regenerate. `check_fixtures.py` re-hashes every generated
file against `manifest.rs`, so a hand edit fails CI.

## Validation (`validate()`)

`validate()` re-derives the invariants from the baked tables (fail closed — the core refuses
engine features if it fails):

* binding rules: shape↔family, shape↔`nresults` (`adapter`/`inlined` ⇒ `Fixed(1)`, `jmp` ⇒
  `Eax`), `inlined` ⇒ `impl_va == thunk_va` (and the converse), blank-`nresults` flag only on
  `inlined`, all four VAs inside `[IMAGE_BASE, IMAGE_END)`, strict `(table, lua_name)` ordering;
* table layout: 26 tables, contiguous row groups, counts match rows and the canonical histogram;
* corpus totals: shapes `640/86/172`, families `722/176`, raw `nresults` `17/709/172`, effective
  `726/172`, 86 inlined `impl==thunk`, 256 `lua_name != cpp_symbol`, 17 blank-`nresults` rows;
* build table: exactly 5 rows, exactly one `GogFamilyReference`, primary = catalogue build key,
  every build `PASS` with 22/22 checks and 0 failures, no patch overlaps a catalogued site (0);
* hook sites: 6, unique names, VAs in image, non-empty fingerprints, all `confirmed`;
* addresses: 36 unique VAs in image, 22 byte checks, expected bytes match a `code_signature`
  check, all `verify`, image base agrees with the catalogue;
* Lua API: 16 unique helpers, exactly 2 `Open` with `va == None`, rest with in-image VAs;
* provenance: 3 sources with lowercase-hex sha256 and the expected roles, 4 generated-file
  hashes, well-formed combined hash.

`validate_bindings(&[...])` exposes the per-row rules for negative tests (synthetic bad rows are
rejected with an attributable `ValidationError` whose `Display` line is log-ready).

## Provenance hash

```
combined = sha256(
    "sabse-catalogue-provenance/1\n" +
    "engine_catalog\t<path>\t<sha256>\n" +
    "builds\t<path>\t<sha256>\n" +
    "addresses\t<path>\t<sha256>\n"
)
```

Any change to a frozen fixture changes `provenance_hash()`; `tests/fixtures.rs` re-reads the
three vendored JSONs from the repository and re-computes this hash, so a stale generated tree
cannot pass `cargo test` (and the test runs in a clean export without the dossier).

## Tests

`cargo test -p sabse-catalogue` (17 tests): counts 898/26, 61 `lua_name` containing `Callback`
(64 C++ symbols — 3 rows rename), shape/family/nresults rules and histograms, every VA inside the
fixed image, 5-build table with primary `7c722494…` and reference `628cdbb6…`, 36 addresses /
22 byte checks, hook-site and Lua-API spot checks, generated-file-vs-manifest sha256,
source-provenance-vs-vendored-fixture sha256, `validate()` accepts the embedded data, and
negative synthetic rows are rejected. The tests read only `fixtures/frozen/` (no dossier), so they
are meaningful in an isolated `git archive` export.

## Notes / known ambiguities (preserved, not "fixed")

* `nresults` is heterogeneous in the catalogue: an integer for `adapter`/`inlined` rows and the
  string `"eax"` for `jmp` rows. It is modelled as `NResults::{Fixed(u8), Eax}`; the effective
  count is `Fixed(1)` for 726 rows and `Eax` for 172.
* 17 `inlined` rows have a blank raw `nresults` (dumper artifact) and are flagged
  `nresults_blank_known_defect`; the effective count is 1 by the shape rule. The defect count is
  enforced (17), never silently normalised.
* 256 rows have `lua_name != cpp_symbol`; 61 `lua_name`s vs 64 `cpp_symbol`s contain `Callback`.
* `lua_tocfunction` / `lua_iscfunction` are `open` with no pinned VA (design item O1); the
  catalogue verifier therefore uses the documented existence+type fallback with a capability bit.
* 16 of the 36 addresses carry no expected bytes in the fixture (direct calls, global reads,
  data references and the `BODY_SETUP` hook); they are generated as empty `expected_bytes` and
  stay `verify == true`, matching the fixture's `unresolved.addresses_without_expected_bytes`.
* Absolute install paths from the fixture (`C:\Saboteur\…`) are deliberately **not** embedded;
  only file names and identities are generated.
* `known_community_patched` / `gog_family_reference` labels come from the research fixture; the
  reference is not pristine retail (audit C9/T6). `Classification::Unknown` exists for runtime
  hashes that are not in the frozen table; generated rows never use it.
