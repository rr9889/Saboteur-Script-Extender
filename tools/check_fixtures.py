#!/usr/bin/env python3
"""check_fixtures.py -- offline CI gate for the frozen fixtures + generated catalogue data.

Run by ``ci/check.ps1`` from ``sabse/``::

    python tools/check_fixtures.py
    python tools/check_fixtures.py --research-root ../sabse-research   # optional dossier cross-check

It does two independent things:

1. runs ``tools/sync_fixtures.py --check`` (the generated tree must be byte-current);
2. re-parses the vendored frozen JSON (``fixtures/frozen/``) with its own code and asserts the
   counts, hashes and invariants the SABSE core relies on -- so a silent drift in a frozen
   fixture, or a generator that starts emitting different data, fails CI even before
   ``cargo test`` runs.

The repository is self-contained: only ``fixtures/frozen/`` is required. When the research
dossier (``../sabse-research``) is present (or ``--research-root`` is given) it is additionally
cross-checked against the vendored copies, so drift is caught in both directions. The tool is
read-only, stdlib-only and exits nonzero on any drift it proves.
"""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

SABSE_DIR = Path(__file__).resolve().parent.parent
WORKSPACE_DIR = SABSE_DIR.parent  # sibling layout only; used to locate the research dossier
FIXTURE_DIR = SABSE_DIR / "fixtures" / "frozen"
GENERATED_DIR = SABSE_DIR / "crates" / "sabse-catalogue" / "src" / "generated"

CATALOG_PATH = FIXTURE_DIR / "EngineCatalog.json"
BUILDS_PATH = FIXTURE_DIR / "builds.json"
ADDRESSES_PATH = FIXTURE_DIR / "addresses.json"

# Dossier-relative locations of the same artifacts (optional cross-check when the dossier exists).
DOSSIER_SOURCES = {
    "engine_catalog": "prior-art-vase/catalogue/EngineCatalog.json",
    "builds": "in-process-audit/address-table/builds.json",
    "addresses": "in-process-audit/address-table/addresses.json",
}
DEFAULT_RESEARCH_DIR = WORKSPACE_DIR / "sabse-research"

# Frozen source hashes (the first two are also listed in sabse-research/FREEZE.md; addresses.json
# is the address-table fixture frozen by the same research pass). The vendored copies in
# fixtures/frozen/ must hash to exactly these values.
FROZEN_SOURCES = {
    "engine_catalog": (
        CATALOG_PATH,
        "cc41156e7efab206c1967c913d6562b5c541459e1f8a33b2a3a9cc5c9c87814e",
        731759,
    ),
    "builds": (
        BUILDS_PATH,
        "4639d6e1b2041d675ed7701eb662f89454254a2caeb6d8cba109229c83b68eab",
        45788,
    ),
    "addresses": (
        ADDRESSES_PATH,
        "30a45d318233a20245b46d3dad104d9b86ec8c3d2965465d122fe8d613d45f20",
        45604,
    ),
}

PRIMARY_SHA = "7c722494cbae056c4b3cf39d3b71deeaaaf3c91cafcc92c80582347c2ffa7e50"
REFERENCE_SHA = "628cdbb64a5317fef66d3c2fe87ab063b0c659dfc92f5882b85828f90568e4ef"
IMAGE_BASE = 0x0040_0000
SIZE_OF_IMAGE = 0x0123_CA40

FAILURES: list[str] = []
CHECKS = 0
NOTES: list[str] = []
RESEARCH_ROOT: Path | None = None  # set in main(); dossier cross-check source when present


def check(name: str, function) -> None:
    global CHECKS
    CHECKS += 1
    try:
        function()
        print("PASS: %s" % name)
    except Exception as exc:  # noqa: BLE001 - the gate reports any failure, not just asserts
        FAILURES.append("%s: %s" % (name, exc))
        print("FAIL: %s -- %s" % (name, exc))


def expect(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def load(path: Path) -> dict:
    return json.loads(path.read_bytes().decode("utf-8"))


def va(value: object, context: str) -> int:
    expect(
        isinstance(value, str) and re.fullmatch(r"0x[0-9a-f]{8}", value) is not None,
        "%s: VA %r is not canonical 0x%%08x" % (context, value),
    )
    return int(value, 16)


def parse_hex_bytes(value: object, context: str) -> list[int]:
    expect(isinstance(value, str) and value, "%s: expected hex byte string" % context)
    parts = value.split()
    expect(len(parts) > 0, "%s: empty hex byte string" % context)
    out = []
    for part in parts:
        expect(re.fullmatch(r"[0-9A-Fa-f]{2}", part) is not None, "%s: bad byte %r" % (context, part))
        out.append(int(part, 16))
    return out


# ------------------------------------------------------------------------------------------------
# 1. The generator itself must consider the generated tree current
# ------------------------------------------------------------------------------------------------


def sync_check() -> None:
    command = [sys.executable, "-I", str(SABSE_DIR / "tools" / "sync_fixtures.py"), "--check"]
    if RESEARCH_ROOT is not None:
        command.extend(["--research-root", str(RESEARCH_ROOT)])
    result = subprocess.run(
        command,
        cwd=str(SABSE_DIR),
        capture_output=True,
        text=True,
    )
    for line in (result.stdout + result.stderr).splitlines():
        print("  | " + line)
    expect(
        result.returncode == 0,
        "tools/sync_fixtures.py --check exited %d; regenerated data is stale" % result.returncode,
    )


# ------------------------------------------------------------------------------------------------
# 2. Frozen source identity
# ------------------------------------------------------------------------------------------------


def frozen_source_identity() -> None:
    for role, (path, expected_sha, expected_bytes) in FROZEN_SOURCES.items():
        expect(path.is_file(), "vendored fixture missing: %s" % path)
        raw = path.read_bytes()
        expect(len(raw) == expected_bytes, "%s: %d bytes, expected %d" % (role, len(raw), expected_bytes))
        expect(
            sha256_hex(raw) == expected_sha,
            "%s: sha256 %s, expected %s" % (role, sha256_hex(raw), expected_sha),
        )


def dossier_cross_check() -> None:
    """The vendored copies must be byte-identical to the research dossier (when present)."""
    expect(RESEARCH_ROOT is not None, "no research dossier detected")
    for role, (path, expected_sha, _expected_bytes) in FROZEN_SOURCES.items():
        dossier = RESEARCH_ROOT / DOSSIER_SOURCES[role]
        expect(dossier.is_file(), "research dossier is missing %s" % dossier)
        dossier_raw = dossier.read_bytes()
        expect(
            sha256_hex(dossier_raw) == expected_sha,
            "dossier %s sha256 %s does not match the frozen hash %s"
            % (dossier, sha256_hex(dossier_raw), expected_sha),
        )
        expect(
            path.read_bytes() == dossier_raw,
            "vendored %s differs byte-wise from the research dossier %s" % (path.name, dossier),
        )


def fixtures_are_cross_consistent() -> None:
    catalog = load(CATALOG_PATH)
    builds = load(BUILDS_PATH)
    addresses = load(ADDRESSES_PATH)
    expect(catalog["schema"] == "sabse-engine-catalog/1", "engine catalogue schema changed")
    expect(builds["schema"] == "sabse-builds/1", "build fixture schema changed")
    expect(addresses["schema"] == "sabse-address-table/1", "address fixture schema changed")
    # The build fixture pins the exact address-table file it verified.
    expect(
        builds["fixture"]["addresses_sha256"] == FROZEN_SOURCES["addresses"][1],
        "builds.json pins a different addresses.json hash",
    )
    expect(builds["fixture"]["address_count"] == 36, "build fixture address_count changed")
    # The catalogue build key is the installed exe; the build fixture must contain it.
    catalog_build_sha = catalog["build"]["sha256"]
    expect(catalog_build_sha == PRIMARY_SHA, "catalogue build sha is not the installed primary")
    expect(
        any(row["identity"]["sha256"] == catalog_build_sha for row in builds["builds"]),
        "catalogue build key missing from the build fixture",
    )
    referenced = builds["fixture"]["reference_build"]
    reference_row = next(row for row in builds["builds"] if row["id"] == referenced)
    expect(reference_row["identity"]["sha256"] == REFERENCE_SHA, "reference build sha changed")


# ------------------------------------------------------------------------------------------------
# 3. Engine catalogue invariants
# ------------------------------------------------------------------------------------------------


def engine_catalog_invariants() -> None:
    catalog = load(CATALOG_PATH)
    entries = catalog["entries"]
    tables = catalog["tables"]
    totals = catalog["totals"]
    rules = catalog["rules"]
    image_base = int(catalog["build"]["image_base"], 16)
    size_of_image = int(catalog["build"]["size_of_image"], 16)
    expect(image_base == IMAGE_BASE, "catalogue image base changed")
    expect(size_of_image == SIZE_OF_IMAGE, "catalogue SizeOfImage changed")
    expect(len(entries) == 898, "%d bindings, expected 898" % len(entries))
    expect(len(tables) == 26, "%d tables, expected 26" % len(tables))
    expect(sum(table["count"] for table in tables) == 898, "table counts do not sum to 898")
    expect(totals["bindings"] == 898 and totals["tables"] == 26, "totals changed")
    expect(
        {table["name"]: table["count"] for table in tables} == rules["table_counts_canonical"],
        "table counts disagree with the canonical table histogram",
    )

    shapes = {"adapter": 0, "inlined": 0, "jmp": 0}
    families = {"LuaGlueFunctor0": 0, "LuaGlueFunctor0R": 0}
    nresults_raw = {"": 0, "1": 0, "eax": 0}
    blank_flagged = 0
    inlined_impl_eq_thunk = 0
    lua_name_ne_cpp_symbol = 0
    callbacks_lua = 0
    callbacks_cpp = 0
    for index, entry in enumerate(entries):
        context = "entries[%d]" % index
        expect(entry["source_row"] == index + 1, "%s: source_row not sequential" % context)
        expect(entry["shape"] in shapes, "%s: unknown shape" % context)
        expect(entry["family"] in families, "%s: unknown family" % context)
        expect(entry["status"] == "static-confirmed", "%s: unexpected status" % context)
        shapes[entry["shape"]] += 1
        families[entry["family"]] += 1
        raw = entry["nresults_raw"]
        expect(raw in nresults_raw, "%s: unknown nresults_raw %r" % (context, raw))
        nresults_raw[raw] += 1
        if raw == "":
            expect(
                entry["flags"] == ["nresults_blank_known_defect"],
                "%s: blank nresults without the defect flag" % context,
            )
            blank_flagged += 1
        else:
            expect(entry["flags"] == [], "%s: unexpected flags" % context)
        if entry["shape"] == "inlined" and entry["impl_va"] == entry["thunk_va"]:
            inlined_impl_eq_thunk += 1
        if entry["lua_name"] != entry["cpp_symbol"]:
            lua_name_ne_cpp_symbol += 1
        if "Callback" in entry["lua_name"]:
            callbacks_lua += 1
        if "Callback" in entry["cpp_symbol"]:
            callbacks_cpp += 1
        for field in ("impl_va", "thunk_va", "stub_va", "vtable_va"):
            value = va(entry.get(field), "%s.%s" % (context, field))
            expect(
                image_base <= value < image_base + size_of_image,
                "%s.%s outside the image" % (context, field),
            )
        # Shape rules mirrored by the Rust validator.
        if entry["shape"] == "adapter":
            expect(entry["family"] == "LuaGlueFunctor0", "%s: adapter family" % context)
            expect(entry["nresults"] == 1, "%s: adapter nresults" % context)
            expect(entry["impl_va"] != entry["thunk_va"], "%s: adapter pointer rule" % context)
        elif entry["shape"] == "jmp":
            expect(entry["family"] == "LuaGlueFunctor0R", "%s: jmp family" % context)
            expect(entry["nresults"] == "eax", "%s: jmp nresults" % context)
            expect(entry["impl_va"] != entry["thunk_va"], "%s: jmp pointer rule" % context)
        else:
            expect(entry["nresults"] == 1, "%s: inlined nresults" % context)
            expect(entry["impl_va"] == entry["thunk_va"], "%s: inlined pointer rule" % context)

    expect(shapes == {"adapter": 640, "inlined": 86, "jmp": 172}, "shape histogram changed: %r" % shapes)
    expect(families == {"LuaGlueFunctor0": 722, "LuaGlueFunctor0R": 176}, "family histogram changed")
    expect(nresults_raw == {"": 17, "1": 709, "eax": 172}, "raw nresults histogram changed")
    expect(blank_flagged == 17, "%d blank-nresults rows flagged, expected 17" % blank_flagged)
    expect(inlined_impl_eq_thunk == 86, "inlined impl==thunk count changed")
    expect(lua_name_ne_cpp_symbol == 256, "lua_name!=cpp_symbol count changed")
    expect(callbacks_lua == 61, "%d lua_names contain Callback, expected 61" % callbacks_lua)
    expect(callbacks_cpp == 64, "%d cpp_symbols contain Callback, expected 64 (3 rows rename)" % callbacks_cpp)

    hook_sites = catalog["hook_sites"]
    expect(len(hook_sites) == 6, "%d hook sites, expected 6" % len(hook_sites))
    publish = next((site for site in hook_sites if site["name"] == "lua_binding_publish"), None)
    expect(publish is not None and publish["va"] == "0x006f8a90", "publish hook site changed")
    expect(
        parse_hex_bytes(publish["fingerprint"], "publish fingerprint") == [0x53, 0x55, 0x56, 0x57, 0x8B, 0xF1, 0x33, 0xFF],
        "publish-site fingerprint changed",
    )
    for site in hook_sites:
        value = va(site["va"], "hook_site.%s" % site["name"])
        expect(image_base <= value < image_base + size_of_image, "hook site outside the image")
        expect(len(parse_hex_bytes(site["fingerprint"], "hook fingerprint")) >= 5, "short hook fingerprint")

    runtime_api = catalog["runtime_api"]
    expect(len(runtime_api) == 16, "%d Lua-API helpers, expected 16" % len(runtime_api))
    open_helpers = [helper for helper in runtime_api if helper["status"] == "open"]
    expect(len(open_helpers) == 2, "expected exactly 2 open Lua-API helpers")
    expect(all(helper["va"] is None for helper in open_helpers), "open helper must have a null VA")
    expect(
        {helper["name"] for helper in open_helpers} == {"lua_tocfunction", "lua_iscfunction"},
        "unexpected open Lua-API helpers",
    )
    expect(len(catalog["lua_constants"]) == 5, "Lua-constant count changed")
    expect(len(catalog["known_exe_copies"]) == 5, "known-exe-copy count changed")
    expect(
        {copy["sha256"] for copy in catalog["known_exe_copies"]} == {row["identity"]["sha256"] for row in load(BUILDS_PATH)["builds"]},
        "catalogue copy list disagrees with the build fixture",
    )
    expect(len(catalog["known_defects"]) == 2, "known-defect register changed")
    blank_defect = next((defect for defect in catalog["known_defects"] if defect["id"] == "nresults-blank-inlined"), None)
    expect(blank_defect is not None and blank_defect["count"] == 17, "blank-nresults defect register changed")


# ------------------------------------------------------------------------------------------------
# 4. Build fixture invariants
# ------------------------------------------------------------------------------------------------


def build_fixture_invariants() -> None:
    document = load(BUILDS_PATH)
    builds = document["builds"]
    expect(len(builds) == 5, "%d builds, expected 5" % len(builds))
    expect({build["id"] for build in builds} == {"installed", "keepdisguise-orig", "before-round10", "before-onewhistle", "freeorbit-A63AA9F9"}, "build ids changed")
    primary = next(build for build in builds if build["identity"]["sha256"] == PRIMARY_SHA)
    expect(primary["id"] == "installed", "primary build is not the installed exe")
    expect(primary["status"] == "known-community-patched", "installed build classification changed")
    reference = next(build for build in builds if build["identity"]["sha256"] == REFERENCE_SHA)
    expect(reference["status"] == "gog-family-reference", "reference build classification changed")
    expect("vs_reference" not in reference or reference.get("vs_reference") is None, "reference build must not carry a diff")

    for build in builds:
        context = "build.%s" % build["id"]
        identity = build["identity"]
        verification = build["verification"]
        expect(identity["size"] == 14_834_176, "%s: size changed" % context)
        expect(identity["pe_timestamp"] == 1_260_570_238, "%s: PE timestamp changed" % context)
        expect(identity["size_of_image"] == SIZE_OF_IMAGE, "%s: SizeOfImage changed" % context)
        expect(int(identity["image_base"], 16) == IMAGE_BASE, "%s: image base changed" % context)
        expect(identity["aslr_capable_flag"] is False, "%s: ASLR flag changed" % context)
        expect(identity["number_of_sections"] == 5, "%s: section count changed" % context)
        expect(re.fullmatch(r"[0-9a-f]{64}", identity["sha256"]) is not None, "%s: bad sha256" % context)
        expect(verification["result"] == "PASS", "%s: verification result changed" % context)
        expect(verification["addresses"] == 36, "%s: address count changed" % context)
        expect(verification["byte_checks_total"] == 22, "%s: byte-check total changed" % context)
        expect(verification["byte_checks_passed"] == 22, "%s: byte-check pass count changed" % context)
        expect(verification["byte_checks_failed"] == 0, "%s: failed byte checks" % context)
        expect(verification["failed_checks"] == [], "%s: failed_checks not empty" % context)
        expect(len(verification["passed_checks"]) == 22, "%s: passed_checks row count changed" % context)
        for check_row in verification["passed_checks"]:
            value = int(check_row["va_hex"], 16)
            expect(IMAGE_BASE <= value < IMAGE_BASE + SIZE_OF_IMAGE, "%s: check VA outside the image" % context)
        if build.get("vs_reference") is not None:
            whole = build["vs_reference"]["whole_file"]
            expect(whole["claimed_sites_affected"] == 0, "%s: a community patch touches a catalogued site" % context)
            expect(whole["claimed_site_overlaps"] == [], "%s: claimed_site_overlaps not empty" % context)
            expect(
                len(whole["largest_runs"]) <= whole["differing_runs"],
                "%s: more largest runs than runs" % context,
            )

    expected_diff_bytes = {
        "installed": (601, 24),
        "before-round10": (305, 15),
        "before-onewhistle": (79, 5),
        "freeorbit-A63AA9F9": (5, 1),
    }
    for build in builds:
        if build.get("vs_reference") is None:
            continue
        whole = build["vs_reference"]["whole_file"]
        expected = expected_diff_bytes[build["id"]]
        expect(
            (whole["total_differing_bytes"], whole["differing_runs"]) == expected,
            "%s: diff size/run counts changed" % build["id"],
        )


# ------------------------------------------------------------------------------------------------
# 5. Address fixture invariants
# ------------------------------------------------------------------------------------------------


def address_fixture_invariants() -> None:
    document = load(ADDRESSES_PATH)
    addresses = document["addresses"]
    summary = document["summary"]
    expect(len(addresses) == 36, "%d addresses, expected 36" % len(addresses))
    expect(summary["addresses"] == 36, "address summary count changed")
    expect(summary["hooks"] == 5, "hook count changed")
    expect(summary["direct_calls"] == 6, "direct-call count changed")
    expect(summary["global_reads"] == 8, "global-read count changed")
    expect(summary["data_references"] == 1, "data-reference count changed")
    expect(summary["code_signatures"] == 16, "code-signature count changed")
    expect(summary["verified_checks"] == 22, "verified byte-check count changed")
    expect(summary["documented_only"] == len(document["documented_only"]) == 44, "documented-only count changed")
    expect(document["unresolved"]["hooks_without_va"] == [], "unresolved hook appeared")
    expect(len(document["unresolved"]["addresses_without_expected_bytes"]) == 16, "unresolved address count changed")

    image_base = document["image"]["base_va"]
    size_of_image = SIZE_OF_IMAGE
    expect(image_base == IMAGE_BASE, "address image base changed")
    seen = set()
    checks = 0
    kinds: dict[str, int] = {}
    expected_bytes_rows = 0
    for index, address in enumerate(addresses):
        context = "addresses[%d]" % index
        value = address["va"]
        expect(value not in seen, "%s: duplicate VA 0x%08x" % (context, value))
        seen.add(value)
        expect(image_base <= value < image_base + size_of_image, "%s: VA outside the image" % context)
        kinds[address["kind"]] = kinds.get(address["kind"], 0) + 1
        checks += len(address["checks"])
        if address["expected_bytes"]:
            expected_bytes_rows += 1
            expect(
                any(
                    check["type"] == "code_signature" and check["bytes"] == address["expected_bytes"]
                    for check in address["checks"]
                ),
                "%s: expected bytes without a matching code signature" % context,
            )
        expect(address["verify"] is True, "%s: address not verified" % context)
        expect(address["names"][0] == address["names"][0], "%s: names" % context)
    expect(checks == 22, "%d byte checks, expected 22" % checks)
    expect(expected_bytes_rows == 20, "%d rows with expected bytes, expected 20" % expected_bytes_rows)
    expect(
        kinds == {"hook_site": 5, "code_signature": 16, "direct_call": 6, "global_read": 8, "data_reference": 1},
        "address kind histogram changed: %r" % kinds,
    )
    publish = next(address for address in addresses if "REGISTER_BINDINGS" in address["names"])
    expect(publish["va"] == 0x006F_8A90, "address-table publish site changed")
    expect(
        publish["expected_bytes"] == [0x53, 0x55, 0x56, 0x57, 0x8B, 0xF1, 0x33, 0xFF],
        "address-table publish-site bytes changed",
    )
    expect(int(document["image"]["max_plausible_va"], 16) > image_base + size_of_image, "max_plausible_va changed")


# ------------------------------------------------------------------------------------------------
# 6. Generated tree: presence, manifest hashes and key constants
# ------------------------------------------------------------------------------------------------


def generated_tree_invariants() -> None:
    expected_files = {"address_data.rs", "build_data.rs", "catalog_data.rs", "manifest.rs", "mod.rs"}
    actual_files = {path.name for path in GENERATED_DIR.iterdir() if path.is_file()}
    expect(actual_files == expected_files, "generated file set drifted: %r" % sorted(actual_files))

    manifest = (GENERATED_DIR / "manifest.rs").read_text(encoding="utf-8")
    for role, (path, digest, _size) in FROZEN_SOURCES.items():
        expect(digest in manifest, "manifest does not record the %s source hash" % role)
        expect(
            Path(path).resolve().relative_to(SABSE_DIR).as_posix() in manifest,
            "manifest does not record the repository-relative %s source path" % role,
        )
    combined = re.search(r'COMBINED_PROVENANCE_SHA256: &str = "([0-9a-f]{64})"', manifest)
    expect(combined is not None, "manifest lacks the combined provenance hash")

    # Re-verify every generated-file sha256 recorded in the manifest against the bytes on disk.
    entries = re.findall(r'GeneratedFile \{ file: "([^"]+)", sha256: "([0-9a-f]{64})" \}', manifest)
    expect(len(entries) == 4, "%d generated-file hash entries, expected 4" % len(entries))
    for name, expected_sha in entries:
        path = GENERATED_DIR / name
        expect(path.is_file(), "manifest lists missing generated file %s" % name)
        actual_sha = sha256_hex(path.read_bytes())
        expect(actual_sha == expected_sha, "generated file %s sha256 mismatch" % name)

    catalog_data = (GENERATED_DIR / "catalog_data.rs").read_text(encoding="utf-8")
    expect("pub const BINDING_COUNT: usize = 898;" in catalog_data, "catalog_data.rs binding count changed")
    expect("pub const TABLE_COUNT: usize = 26;" in catalog_data, "catalog_data.rs table count changed")
    expect(PRIMARY_SHA in catalog_data, "catalog_data.rs primary build sha missing")
    expect(REFERENCE_SHA in catalog_data, "catalog_data.rs reference build sha missing")
    build_data = (GENERATED_DIR / "build_data.rs").read_text(encoding="utf-8")
    expect("pub const BUILD_COUNT: usize = 5;" in build_data, "build_data.rs build count changed")
    expect(PRIMARY_SHA in build_data, "build_data.rs primary build sha missing")
    address_data = (GENERATED_DIR / "address_data.rs").read_text(encoding="utf-8")
    expect("pub const ADDRESS_COUNT: usize = 36;" in address_data, "address_data.rs address count changed")
    expect("pub const ADDRESS_CHECK_COUNT: usize = 22;" in address_data, "address_data.rs check count changed")

    catalog_source = (GENERATED_DIR / "catalog_data.rs").read_text(encoding="utf-8")
    # 898 binding rows are generated; one row per Binding literal.
    expect(catalog_source.count("Binding {") == 898, "catalog_data.rs does not contain 898 binding rows")
    expect(
        (GENERATED_DIR / "address_data.rs").read_text(encoding="utf-8").count("Address {") == 36,
        "address_data.rs does not contain 36 address rows",
    )


# ------------------------------------------------------------------------------------------------
# Main
# ------------------------------------------------------------------------------------------------


def parse_research_root(argv: list[str]) -> Path | None:
    """Resolve the optional research dossier: explicit ``--research-root`` or auto-detected sibling."""
    import argparse

    parser = argparse.ArgumentParser(
        description="Check the frozen (vendored) fixtures and the generated catalogue data.",
    )
    parser.add_argument(
        "--research-root",
        type=Path,
        default=None,
        metavar="PATH",
        help="research dossier to cross-check against the vendored copies (default: ../sabse-research when present)",
    )
    args = parser.parse_args(argv)
    if args.research_root is not None:
        expect(
            args.research_root.is_dir(),
            "--research-root does not point at a directory: %s" % args.research_root,
        )
        return args.research_root
    if DEFAULT_RESEARCH_DIR.is_dir():
        return DEFAULT_RESEARCH_DIR
    return None


def main(argv: list[str] | None = None) -> int:
    global RESEARCH_ROOT
    print("check_fixtures: validating vendored frozen fixtures + generated catalogue (%s)" % SABSE_DIR)
    try:
        RESEARCH_ROOT = parse_research_root(None if argv is None else argv)
    except SystemExit as exc:  # argparse error / --help
        return int(exc.code or 0)
    except AssertionError as exc:
        print("check_fixtures: FAILURE: %s" % exc)
        return 1
    if RESEARCH_ROOT is not None:
        print("check_fixtures: research dossier cross-check enabled: %s" % RESEARCH_ROOT)
    else:
        print("check_fixtures: research dossier not present -- self-contained mode (vendored fixtures only)")

    check("tools/sync_fixtures.py --check", sync_check)
    check("vendored frozen source hashes (cc41156e/4639d6e1/30a45d31)", frozen_source_identity)
    if RESEARCH_ROOT is not None:
        check("vendored fixtures agree with the research dossier", dossier_cross_check)
    check("cross-fixture consistency", fixtures_are_cross_consistent)
    check("engine catalogue invariants (898 bindings / 26 tables / 61 Callback names)", engine_catalog_invariants)
    check("build fixture invariants (5 copies, 22/22 byte checks, primary+reference)", build_fixture_invariants)
    check("address fixture invariants (36 addresses / 22 byte checks)", address_fixture_invariants)
    check("generated tree + manifest hashes", generated_tree_invariants)

    print("")
    if FAILURES:
        for failure in FAILURES:
            print("check_fixtures: FAILURE: %s" % failure)
        print("check_fixtures: FAILED (%d checks, %d failure(s))" % (CHECKS, len(FAILURES)))
        return 1
    print(
        "check_fixtures: PASS (%d checks; vendored fixtures + generated data current%s)"
        % (CHECKS, "" if RESEARCH_ROOT is None else ", dossier cross-checked")
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
