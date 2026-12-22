# Frozen fixture provenance — `fixtures/frozen/`

These three JSON files are the **frozen engine-fact fixtures** that `sabse-catalogue` is
generated from. They are vendored into this repository so that a clean checkout / `git archive`
export is **self-contained**: `tools/sync_fixtures.py`, `tools/check_fixtures.py` and
`crates/sabse-catalogue/tests/fixtures.rs` read only these copies by default and never require
the research dossier (`sabse-research/`, a workspace sibling outside this repository).

## Vendored files

| File | SHA-256 | Bytes | Research-dossier source (outside this repo) |
|---|---|---:|---|
| `EngineCatalog.json` | `cc41156e7efab206c1967c913d6562b5c541459e1f8a33b2a3a9cc5c9c87814e` | 731,759 | `sabse-research/prior-art-vase/catalogue/EngineCatalog.json` |
| `builds.json` | `4639d6e1b2041d675ed7701eb662f89454254a2caeb6d8cba109229c83b68eab` | 45,788 | `sabse-research/in-process-audit/address-table/builds.json` |
| `addresses.json` | `30a45d318233a20245b46d3dad104d9b86ec8c3d2965465d122fe8d613d45f20` | 45,604 | `sabse-research/in-process-audit/address-table/addresses.json` |

- **Frozen on:** 2026-11-10 (America/Toronto), by the SABSE research freeze
  (`sabse-research/FREEZE.md`; the first two hashes are listed there; `addresses.json` is the
  address-table fixture frozen by the same research pass and pinned by `builds.json`'s
  `fixture.addresses_sha256`).
- **Vendored on:** 2026-11-10 by the M0-fixtures lane (audit must-fix MF5). Copied byte-for-byte
  (`Copy-Item`, no reformatting, no newline conversion); the hashes above are unchanged.
- **Method:** the files are machine-checked artifacts of the frozen research programme
  (byte-derived from the executable and cross-checked by the catalogue verifier); they contain
  engine facts (names, VAs, prologue bytes, build hashes), not game assets.
- **Frozen contract:** the research dossier is **read-only** for the implementation lanes. Do not
  edit these copies in place. A change requires the project's unfreeze procedure (dated evidence
  entry, re-run of the dossier verifiers, FREEZE hash-table update), followed by
  `python tools/sync_fixtures.py` and review of the regenerated `sabse-catalogue` data.

## Verification chain (all hash-pinned, no dossier required)

1. `tools/check_fixtures.py` asserts these files' SHA-256/byte sizes against hard-coded frozen
   constants, re-parses them with independent code, runs `tools/sync_fixtures.py --check`, and
   re-hashes every generated Rust file against the generated provenance manifest.
2. The generated manifest (`crates/sabse-catalogue/src/generated/manifest.rs`) records the
   repository-relative path + SHA-256 + byte size of each vendored file, and a combined
   provenance hash (`sha256` over the schema id and the three source hashes).
3. `crates/sabse-catalogue/tests/fixtures.rs` re-reads `fixtures/frozen/*` from the repository,
   recomputes the SHA-256s and the combined provenance hash, and checks the generated files
   against the manifest — so a stale or tampered generated tree cannot pass `cargo test`.
4. `ci/fresh-export.ps1` exports the repository with `git archive` and runs the whole fixture
   gate plus the Rust tests **inside the export**, proving no dependency on the dossier.

## Optional research-dossier cross-check

When the dossier is present (or `--research-root <path>` is passed), the tools additionally
verify that the vendored copies are byte-identical to their dossier originals, so drift is caught
in both directions:

```text
python tools/sync_fixtures.py --check --research-root ../sabse-research
python tools/check_fixtures.py --research-root ../sabse-research
```

In a standalone export the dossier is not present and the tools automatically run in
self-contained mode (this is the CI path).
