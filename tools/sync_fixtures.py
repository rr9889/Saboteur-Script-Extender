#!/usr/bin/env python3
"""sync_fixtures.py -- generate the typed Rust engine-fact tables for `sabse-catalogue`.

Reads the **frozen, vendored** fixtures and emits deterministic Rust source under
``crates/sabse-catalogue/src/generated/``:

    fixtures/frozen/EngineCatalog.json   (898 bindings / 26 tables, build key, hook sites,
                                          Lua-API helpers, constants)
    fixtures/frozen/builds.json          (5 build identities + per-check results + diffs)
    fixtures/frozen/addresses.json       (36 addresses / 22 byte checks)

The vendored copies are byte-identical to the frozen research dossier artifacts
(``sabse-research/...``, outside this repository); see ``fixtures/frozen/PROVENANCE.md``.

Usage (from ``sabse/``)::

    python tools/sync_fixtures.py            # regenerate the generated/ tree
    python tools/sync_fixtures.py --check    # exit 1 if the generated/ tree is stale
    python tools/sync_fixtures.py --check --research-root ../sabse-research
                                             # additionally fail if the vendored copies and
                                             # the research dossier disagree

Design rules (task M0-fixtures / M0.4 / M0.5 / MF5):

* stdlib only, Python 3.8+; no network, no game install, no writes outside the repository;
* self-contained: only ``fixtures/frozen/`` is required -- an isolated ``git archive`` export of
  this repository can regenerate and verify the catalogue without the research dossier;
* deterministic output -- sorted keys, stable field order, LF line endings, no timestamps,
  no absolute paths; two runs on the same inputs are byte-identical;
* fail closed -- every enum value, count and VA range is validated while generating, so a
  schema drift in the frozen fixtures stops the sync instead of silently baking a wrong fact;
* the generated code records the sha256 of every source JSON (provenance) and of every
  generated file (so the Rust tests can re-check the build artefact against this manifest).

Exit codes: 0 = current / regenerated, 1 = generated tree stale (--check), 2 = generator error.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

# --------------------------------------------------------------------------------------------------
# Paths and constants
# --------------------------------------------------------------------------------------------------

GENERATOR = "sabse/tools/sync_fixtures.py"
PROVENANCE_SCHEMA = "sabse-catalogue-provenance/1"
GENERATED_MODULE = "crates/sabse-catalogue/src/generated"

SABSE_DIR = Path(__file__).resolve().parent.parent
WORKSPACE_DIR = SABSE_DIR.parent  # sibling layout only; used to auto-doc the dossier origin
FIXTURE_DIR = SABSE_DIR / "fixtures" / "frozen"
OUT_DIR = SABSE_DIR / GENERATED_MODULE

CATALOG_PATH = FIXTURE_DIR / "EngineCatalog.json"
BUILDS_PATH = FIXTURE_DIR / "builds.json"
ADDRESSES_PATH = FIXTURE_DIR / "addresses.json"

# Roles are part of the provenance schema; order is fixed (used for the combined hash payload).
SOURCE_ROLES = (
    ("engine_catalog", CATALOG_PATH),
    ("builds", BUILDS_PATH),
    ("addresses", ADDRESSES_PATH),
)

# Dossier-relative names of the same three artifacts (for optional drift comparison against
# `--research-root <workspace>/sabse-research`; the dossier is NOT needed to generate/verify).
DOSSIER_SOURCES = (
    ("engine_catalog", "prior-art-vase/catalogue/EngineCatalog.json"),
    ("builds", "in-process-audit/address-table/builds.json"),
    ("addresses", "in-process-audit/address-table/addresses.json"),
)
DEFAULT_RESEARCH_DIR = WORKSPACE_DIR / "sabse-research"

# Expected corpus shape of the frozen fixtures (a change here is a review-gated event).
EXPECTED_BINDINGS = 898
EXPECTED_TABLES = 26
EXPECTED_BUILDS = 5
EXPECTED_ADDRESSES = 36
EXPECTED_ADDRESS_CHECKS = 22
EXPECTED_HOOK_SITES = 6
EXPECTED_LUA_API = 16
EXPECTED_LUA_CONSTANTS = 5
EXPECTED_BLANK_NRESULTS = 17

# Typed enums (fixture string -> Rust variant). Unknown values are generator errors.
FAMILY = {"LuaGlueFunctor0": "LuaGlueFunctor0", "LuaGlueFunctor0R": "LuaGlueFunctor0R"}
SHAPE = {"adapter": "Adapter", "inlined": "Inlined", "jmp": "Jmp"}
EVIDENCE_STATUS = {
    "confirmed": "Confirmed",
    "static-confirmed": "StaticConfirmed",
    "inferred": "Inferred",
    "open": "Open",
}
CLASSIFICATION = {
    "gog-family-reference": "GogFamilyReference",
    "known-community-patched": "KnownCommunityPatched",
}
VERIFICATION_RESULT = {"PASS": "Pass", "FAIL": "Fail"}
CHECK_KIND = {"code_signature": "CodeSignature", "prologue": "Prologue"}
ADDRESS_KIND = {
    "hook_site": "HookSite",
    "code_signature": "CodeSignature",
    "direct_call": "DirectCall",
    "global_read": "GlobalRead",
    "data_reference": "DataReference",
}


class FixtureError(RuntimeError):
    """Raised when a frozen fixture does not match the schema this generator understands."""


def require(condition: bool, message: str) -> None:
    if not condition:
        raise FixtureError(message)


# --------------------------------------------------------------------------------------------------
# Generic helpers
# --------------------------------------------------------------------------------------------------


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def load_fixture(path: Path) -> tuple[bytes, dict]:
    try:
        raw = path.read_bytes()
    except OSError as exc:  # pragma: no cover - environment error
        raise FixtureError(
            "cannot read frozen fixture %s: %s (vendored copies live in %s and must be committed)"
            % (path, exc, FIXTURE_DIR)
        ) from exc
    try:
        doc = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise FixtureError("frozen fixture %s is not UTF-8 JSON: %s" % (path, exc)) from exc
    require(isinstance(doc, dict), "%s: top-level JSON value must be an object" % path)
    return raw, doc


def relative_sabse_path(path: Path) -> str:
    """Repository-relative POSIX path recorded in the generated manifest/headers."""
    try:
        return path.resolve().relative_to(SABSE_DIR).as_posix()
    except ValueError as exc:  # pragma: no cover - layout error
        raise FixtureError("fixture path is outside the repository: %s" % path) from exc


def rs_str(value: object, context: str) -> str:
    """Rust string literal for a JSON string (UTF-8, JSON escaping made Rust-compatible)."""
    require(isinstance(value, str), "%s: expected a string, got %s" % (context, type(value).__name__))
    literal = json.dumps(value, ensure_ascii=False)
    # JSON emits \uXXXX for control characters; Rust wants \u{XXXX}.
    return re.sub(r"\\u([0-9a-fA-F]{4})", lambda m: "\\u{%s}" % m.group(1).lower(), literal)


def rs_opt_str(value: object, context: str) -> str:
    if value is None:
        return "None"
    return "Some(" + rs_str(value, context) + ")"


def rs_bytes(value: object, context: str) -> str:
    if value is None:
        return "&[]"
    require(isinstance(value, list) and value, "%s: expected a non-empty byte array" % context)
    out = []
    for index, byte in enumerate(value):
        require(
            isinstance(byte, int) and not isinstance(byte, bool) and 0 <= byte <= 0xFF,
            "%s[%d]: expected a byte, got %r" % (context, index, byte),
        )
        out.append("0x%02x" % byte)
    return "&[" + ", ".join(out) + "]"


def rs_str_slice(value: object, context: str) -> str:
    require(isinstance(value, list) and value, "%s: expected a non-empty string array" % context)
    for index, item in enumerate(value):
        require(
            isinstance(item, str) and item,
            "%s[%d]: expected a non-empty string" % (context, index),
        )
    return "&[" + ", ".join(json.dumps(item, ensure_ascii=False) for item in value) + "]"


def rs_enum(mapping: dict[str, str], value: object, context: str, enum_name: str) -> str:
    require(isinstance(value, str), "%s: expected a string enum value" % context)
    require(
        value in mapping,
        "%s: unknown %s %r (known: %s)" % (context, enum_name, value, sorted(mapping)),
    )
    return enum_name + "::" + mapping[value]


def parse_va(value: object, context: str) -> int:
    require(
        isinstance(value, str) and re.fullmatch(r"0x[0-9a-f]{1,8}", value) is not None,
        "%s: expected a canonical 0x%%08x VA string, got %r" % (context, value),
    )
    number = int(value, 16)
    require(number <= 0xFFFF_FFFF, "%s: VA does not fit in 32 bits: %r" % (context, value))
    return number


def parse_hex_u32(value: object, context: str) -> int:
    require(isinstance(value, str) and value.startswith("0x"), "%s: expected a 0x hex string" % context)
    try:
        number = int(value, 16)
    except ValueError as exc:
        raise FixtureError("%s: not a hex number: %r" % (context, value)) from exc
    require(0 <= number <= 0xFFFF_FFFF, "%s: hex value does not fit in 32 bits: %r" % (context, value))
    return number


def parse_machine(value: object, context: str) -> int:
    require(isinstance(value, str), "%s: expected a machine string" % context)
    match = re.match(r"0x([0-9a-fA-F]+)", value)
    require(match is not None, "%s: machine field does not start with 0x hex: %r" % (context, value))
    number = int(match.group(1), 16)
    require(0 <= number <= 0xFFFF, "%s: machine value does not fit in 16 bits" % context)
    return number


def parse_hex_bytes(value: object, context: str) -> tuple[int, ...]:
    """Parse a space-separated uppercase/lowercase hex byte string ("53 55 56 ...")."""
    require(isinstance(value, str) and value, "%s: expected a hex byte string" % context)
    parts = value.split()
    require(parts, "%s: empty hex byte string" % context)
    out = []
    for part in parts:
        require(
            re.fullmatch(r"[0-9A-Fa-f]{2}", part) is not None,
            "%s: expected two-digit hex bytes, got %r" % (context, part),
        )
        out.append(int(part, 16))
    return tuple(out)


def rs_va(number: int) -> str:
    return "0x%08x" % number


def rs_hex32(number: int) -> str:
    """Readable 32-bit constant, e.g. 0x0040_0000."""
    text = "%08x" % number
    return "0x" + text[:4] + "_" + text[4:]


def inline_obj(type_name: str, fields: list[tuple[str, str]]) -> str:
    return type_name + " { " + ", ".join(key + ": " + value for key, value in fields) + " }"


def multi_obj(type_name: str, fields: list[tuple[str, str]], indent: int) -> str:
    pad = " " * indent
    body = "".join(pad + "    " + key + ": " + value + ",\n" for key, value in fields)
    return pad + type_name + " {\n" + body + pad + "}"


def slice_block(items: list[str], indent: int) -> str:
    """Render ``&[ ... ]`` with one item per line, items already formatted as expressions."""
    pad = " " * indent
    body = "".join(pad + "    " + item + ",\n" for item in items)
    return "&[\n" + body + pad + "]"


def item_block(attributes: list[str], declaration: str, items: list[str], indent: int = 0) -> list[str]:
    """Render a rustfmt-skipped static/slice item as source lines."""
    pad = " " * indent
    lines = list(attributes)
    lines.append(pad + declaration + " = &[")
    for item in items:
        lines.append(pad + "    " + item + ",")
    lines.append(pad + "];")
    return lines


def header(doc_lines: list[str]) -> list[str]:
    lines = [
        "//! @generated by `%s` -- DO NOT EDIT." % GENERATOR,
        "//!",
    ]
    for line in doc_lines:
        lines.append("//!" + (" " + line if line else ""))
    lines.append("")
    lines.append("use crate::model::*;")
    lines.append("")
    return lines


def generated_source(doc_lines: list[str], body: list[str]) -> str:
    return "\n".join(header(doc_lines) + body) + "\n"


# --------------------------------------------------------------------------------------------------
# EngineCatalog.json
# --------------------------------------------------------------------------------------------------


def render_catalog_data(doc: dict, source_sha: str, image_base: int, size_of_image: int) -> tuple[str, dict]:
    """Render ``catalog_data.rs`` from the engine catalogue. Returns (source, stats)."""
    require(doc.get("schema") == "sabse-engine-catalog/1", "EngineCatalog: unexpected schema %r" % doc.get("schema"))

    build = doc["build"]
    entries = doc["entries"]
    tables = doc["tables"]
    totals = doc["totals"]
    rules = doc["rules"]
    game = doc["game"]
    corpus = doc["corpus"]
    known_exe_copies = doc["known_exe_copies"]
    known_defects = doc["known_defects"]
    runtime_api = doc["runtime_api"]
    hook_sites = doc["hook_sites"]
    lua_constants = doc["lua_constants"]

    require(len(entries) == EXPECTED_BINDINGS, "EngineCatalog: %d entries, expected %d" % (len(entries), EXPECTED_BINDINGS))
    require(len(tables) == EXPECTED_TABLES, "EngineCatalog: %d tables, expected %d" % (len(tables), EXPECTED_TABLES))
    require(totals.get("bindings") == EXPECTED_BINDINGS, "EngineCatalog: totals.bindings mismatch")
    require(totals.get("tables") == EXPECTED_TABLES, "EngineCatalog: totals.tables mismatch")
    require(len(runtime_api) == EXPECTED_LUA_API, "EngineCatalog: %d runtime_api rows, expected %d" % (len(runtime_api), EXPECTED_LUA_API))
    require(len(hook_sites) == EXPECTED_HOOK_SITES, "EngineCatalog: %d hook_sites, expected %d" % (len(hook_sites), EXPECTED_HOOK_SITES))
    require(len(lua_constants) == EXPECTED_LUA_CONSTANTS, "EngineCatalog: lua_constants count mismatch")
    require(len(known_exe_copies) == EXPECTED_BUILDS, "EngineCatalog: known_exe_copies count mismatch")

    catalog_build_sha = build.get("sha256")
    require(isinstance(catalog_build_sha, str) and len(catalog_build_sha) == 64, "EngineCatalog: bad build sha256")
    require(parse_hex_u32(build["image_base"], "build.image_base") == image_base, "EngineCatalog: image base mismatch")
    require(parse_hex_u32(build["size_of_image"], "build.size_of_image") == size_of_image, "EngineCatalog: size_of_image mismatch")
    require(len(build["sections"]) == build.get("sections_count") == 5, "EngineCatalog: section table mismatch")

    # ---- binding rows ---------------------------------------------------------------------------
    rows: list[str] = []
    shape_counts = {"adapter": 0, "inlined": 0, "jmp": 0}
    family_counts = {"LuaGlueFunctor0": 0, "LuaGlueFunctor0R": 0}
    blank_rows = 0
    inlined_impl_eq_thunk = 0
    lua_name_ne_cpp_symbol = 0
    cpp_class_counts = {"": 0, "WSTrain": 0}
    table_sequence: list[str] = []

    for index, entry in enumerate(entries):
        context = "entries[%d] (%s.%s)" % (index, entry.get("table"), entry.get("lua_name"))
        table = entry.get("table")
        lua_name = entry.get("lua_name")
        cpp_symbol = entry.get("cpp_symbol")
        require(isinstance(table, str) and table, context + ": bad table")
        require(isinstance(lua_name, str) and lua_name, context + ": bad lua_name")
        require(isinstance(cpp_symbol, str) and cpp_symbol, context + ": bad cpp_symbol")
        require(entry.get("source_row") == index + 1, context + ": source_row not sequential")

        family = rs_enum(FAMILY, entry.get("family"), context + ".family", "Family")
        shape = rs_enum(SHAPE, entry.get("shape"), context + ".shape", "Shape")
        status = rs_enum(EVIDENCE_STATUS, entry.get("status"), context + ".status", "EvidenceStatus")

        nresults = entry.get("nresults")
        nresults_raw = entry.get("nresults_raw")
        flags = entry.get("flags") or []
        require(isinstance(flags, list), context + ": flags must be a list")

        if isinstance(nresults, bool) or not isinstance(nresults, (int, str)):
            raise FixtureError("%s: unexpected nresults %r" % (context, nresults))
        if isinstance(nresults, str):
            require(nresults == "eax", "%s: unknown nresults string %r" % (context, nresults))
            nresults_expr = "NResults::Eax"
            blank = False
            require(nresults_raw == "eax", context + ": nresults string but raw is not eax")
        else:
            require(0 <= nresults <= 0xFF, context + ": nresults out of u8 range")
            nresults_expr = "NResults::Fixed(%d)" % nresults
            blank = nresults_raw == ""
            require(nresults_raw in ("1", ""), "%s: unknown nresults_raw %r" % (context, nresults_raw))
            require(nresults == 1, context + ": numeric nresults must be the effective count 1")

        if blank:
            require(flags == ["nresults_blank_known_defect"], context + ": blank nresults must carry the known-defect flag")
            blank_rows += 1
        else:
            require(flags == [], context + ": unexpected row flags %r" % (flags,))

        impl_va = parse_va(entry.get("impl_va"), context + ".impl_va")
        thunk_va = parse_va(entry.get("thunk_va"), context + ".thunk_va")
        stub_va = parse_va(entry.get("stub_va"), context + ".stub_va")
        vtable_va = parse_va(entry.get("vtable_va"), context + ".vtable_va")
        for label, va in (("impl_va", impl_va), ("thunk_va", thunk_va), ("stub_va", stub_va), ("vtable_va", vtable_va)):
            require(image_base <= va < image_base + size_of_image, "%s: %s 0x%08x outside the image" % (context, label, va))

        shape_key = entry.get("shape")
        family_key = entry.get("family")
        if shape_key == "adapter":
            require(family_key == "LuaGlueFunctor0", context + ": adapter must use LuaGlueFunctor0")
            require(not isinstance(nresults, str) and nresults == 1 and nresults_raw == "1", context + ": adapter nresults rule")
            require(impl_va != thunk_va, context + ": adapter impl_va must differ from thunk_va")
        elif shape_key == "jmp":
            require(family_key == "LuaGlueFunctor0R", context + ": jmp must use LuaGlueFunctor0R")
            require(isinstance(nresults, str) and nresults == "eax", context + ": jmp nresults must be eax")
            require(impl_va != thunk_va, context + ": jmp impl_va must differ from thunk_va")
        elif shape_key == "inlined":
            require(not isinstance(nresults, str), context + ": inlined effective nresults must be 1")
            require(impl_va == thunk_va, context + ": inlined impl_va must equal thunk_va")
            inlined_impl_eq_thunk += 1
        else:  # pragma: no cover - unreachable after rs_enum
            raise FixtureError(context + ": unknown shape")

        shape_counts[shape_key] += 1
        family_counts[family_key] += 1
        cpp_class = entry.get("cpp_class")
        require(cpp_class in cpp_class_counts, context + ": unexpected cpp_class %r" % (cpp_class,))
        cpp_class_counts[cpp_class] += 1
        if lua_name != cpp_symbol:
            lua_name_ne_cpp_symbol += 1
        if not table_sequence or table_sequence[-1] != table:
            require(table not in table_sequence, context + ": table group is not contiguous")
            table_sequence.append(table)

        rows.append(
            inline_obj(
                "Binding",
                [
                    ("table", rs_str(table, context + ".table")),
                    ("lua_name", rs_str(lua_name, context + ".lua_name")),
                    ("cpp_symbol", rs_str(cpp_symbol, context + ".cpp_symbol")),
                    ("family", family),
                    ("shape", shape),
                    ("nresults", nresults_expr),
                    ("nresults_blank", "true" if blank else "false"),
                    ("impl_va", rs_va(impl_va)),
                    ("thunk_va", rs_va(thunk_va)),
                    ("stub_va", rs_va(stub_va)),
                    ("vtable_va", rs_va(vtable_va)),
                    ("status", status),
                ],
            )
        )

    require(blank_rows == EXPECTED_BLANK_NRESULTS, "EngineCatalog: %d blank nresults rows, expected %d" % (blank_rows, EXPECTED_BLANK_NRESULTS))
    require(inlined_impl_eq_thunk == totals.get("inlined_impl_eq_thunk"), "EngineCatalog: inlined impl==thunk count mismatch")
    require(lua_name_ne_cpp_symbol == totals.get("lua_name_ne_cpp_symbol"), "EngineCatalog: lua_name!=cpp_symbol count mismatch")
    require(shape_counts == totals.get("shapes"), "EngineCatalog: shape totals mismatch: %r vs %r" % (shape_counts, totals.get("shapes")))
    require(family_counts == totals.get("families"), "EngineCatalog: family totals mismatch")
    require(cpp_class_counts == totals.get("cpp_class"), "EngineCatalog: cpp_class totals mismatch")

    # ---- tables + canonical counts --------------------------------------------------------------
    require([t["name"] for t in tables] == sorted(t["name"] for t in tables), "EngineCatalog: tables are not sorted by name")
    canonical = rules["table_counts_canonical"]
    require(set(canonical) == {t["name"] for t in tables}, "EngineCatalog: canonical table set mismatch")
    table_rows: list[str] = []
    canonical_rows: list[str] = []
    cursor = 0
    for index, table in enumerate(tables):
        name = table["name"]
        count = table["count"]
        require(isinstance(count, int) and count > 0, "EngineCatalog: bad count for table %r" % name)
        require(canonical[name] == count, "EngineCatalog: canonical count mismatch for table %r" % name)
        require(table_sequence[index] == name, "EngineCatalog: table order disagrees with binding groups")
        table_rows.append(
            inline_obj(
                "TableInfo",
                [
                    ("name", rs_str(name, "tables.name")),
                    ("count", str(count)),
                    ("first_binding", str(cursor)),
                ],
            )
        )
        canonical_rows.append("(" + rs_str(name, "canonical") + ", " + str(count) + ")")
        cursor += count
    require(cursor == EXPECTED_BINDINGS, "EngineCatalog: table counts sum to %d, expected %d" % (cursor, EXPECTED_BINDINGS))
    require(all(t["count"] == canonical[t["name"]] for t in tables), "EngineCatalog: canonical counts mismatch")

    # ---- totals ---------------------------------------------------------------------------------
    def total(*path: str) -> int:
        node: object = totals
        for key in path:
            require(isinstance(node, dict) and key in node, "EngineCatalog: missing totals.%s" % ".".join(path))
            node = node[key]
        require(isinstance(node, int) and not isinstance(node, bool), "EngineCatalog: totals.%s must be an int" % ".".join(path))
        return node

    blank_rules = rules["counts"]["blank_nresults"]
    require(blank_rules == EXPECTED_BLANK_NRESULTS, "EngineCatalog: rules blank_nresults mismatch")

    # ---- game / corpus / build / sections -------------------------------------------------------
    game_lua = game.get("lua")
    require(isinstance(game_lua, dict), "EngineCatalog: game.lua missing")
    require(game_lua.get("version") == "5.1" and game_lua.get("lua_Number") == "float", "EngineCatalog: unexpected Lua ABI")
    require(game_lua.get("tvalue_size_bytes") == 8, "EngineCatalog: unexpected TValue size")
    require(game.get("title") == "The Saboteur" and game.get("year") == 2009 and game.get("platform") == "win32-x86", "EngineCatalog: unexpected game identity")

    corpus_rows: list[str] = []
    for role in ("registration_map", "lua_bindings"):
        item = corpus.get(role)
        require(isinstance(item, dict), "EngineCatalog: corpus.%s missing" % role)
        require(item.get("rows") == EXPECTED_BINDINGS, "EngineCatalog: corpus.%s rows mismatch" % role)
        require(isinstance(item.get("sha256"), str) and len(item["sha256"]) == 64, "EngineCatalog: corpus.%s sha256" % role)
        require(isinstance(item.get("path"), str) and item["path"], "EngineCatalog: corpus.%s path" % role)
        normalisation = item.get("normalisation")
        require(normalisation is None or isinstance(normalisation, str), "EngineCatalog: corpus.%s normalisation" % role)
        corpus_rows.append(
            inline_obj(
                "CorpusFile",
                [
                    ("role", rs_str(role, "corpus.role")),
                    ("path", rs_str(item["path"], "corpus.path")),
                    ("sha256", rs_str(item["sha256"], "corpus.sha256")),
                    ("rows", str(item["rows"])),
                    ("normalisation", rs_opt_str(normalisation, "corpus.normalisation")),
                ],
            )
        )

    require(build.get("file") == "Saboteur.exe", "EngineCatalog: unexpected executable name")
    require(build.get("machine") == "0x014c" and build.get("machine_name") == "i386", "EngineCatalog: unexpected machine")
    require(build.get("pe32") is True and build.get("aslr") is False, "EngineCatalog: expected PE32 + fixed mapping")
    require(build.get("file") == game.get("executable"), "EngineCatalog: build file != game executable")
    catalog_build = multi_obj(
        "CatalogBuild",
        [
            ("file", rs_str(build["file"], "build.file")),
            ("sha256", rs_str(build["sha256"], "build.sha256")),
            ("size", str(build["size"])),
            ("machine", "0x%04x" % parse_machine(build["machine"], "build.machine")),
            ("machine_name", rs_str(build["machine_name"], "build.machine_name")),
            ("image_base", rs_hex32(parse_hex_u32(build["image_base"], "build.image_base"))),
            ("size_of_image", rs_hex32(parse_hex_u32(build["size_of_image"], "build.size_of_image"))),
            ("timestamp", rs_hex32(parse_hex_u32(build["timestamp"], "build.timestamp"))),
            ("checksum", rs_hex32(parse_hex_u32(build["checksum"], "build.checksum"))),
            ("dll_characteristics", rs_hex32(parse_hex_u32(build["dll_characteristics"], "build.dll_characteristics"))),
            ("aslr", "false"),
            ("pe32", "true"),
            ("sections_count", str(build["sections_count"])),
        ],
        0,
    )
    section_rows: list[str] = []
    require(len(build["sections"]) == 5, "EngineCatalog: expected 5 PE sections")
    for section in build["sections"]:
        require(isinstance(section.get("name"), str), "EngineCatalog: bad section name")
        section_rows.append(
            inline_obj(
                "PeSection",
                [
                    ("name", rs_str(section["name"], "section.name")),
                    ("va", str(section["va"])),
                    ("vsize", str(section["vsize"])),
                    ("raw_offset", str(section["raw_offset"])),
                    ("raw_size", str(section["raw_size"])),
                ],
            )
        )

    # ---- known copies / defects / hook sites / Lua API / constants ------------------------------
    copy_rows: list[str] = []
    for index, copy in enumerate(known_exe_copies):
        context = "known_exe_copies[%d]" % index
        require(isinstance(copy.get("file"), str) and copy["file"], context + ": bad file")
        require(isinstance(copy.get("sha256"), str) and len(copy["sha256"]) == 64, context + ": bad sha256")
        require(isinstance(copy.get("note"), str), context + ": bad note")
        copy_rows.append(
            inline_obj(
                "KnownExeCopy",
                [
                    ("file", rs_str(copy["file"], context + ".file")),
                    ("sha256", rs_str(copy["sha256"], context + ".sha256")),
                    ("note", rs_str(copy["note"], context + ".note")),
                ],
            )
        )

    defect_rows: list[str] = []
    for index, defect in enumerate(known_defects):
        context = "known_defects[%d]" % index
        require(isinstance(defect.get("id"), str) and defect["id"], context + ": bad id")
        require(isinstance(defect.get("count"), int), context + ": bad count")
        require(isinstance(defect.get("detail"), str), context + ": bad detail")
        defect_rows.append(
            inline_obj(
                "KnownDefect",
                [
                    ("id", rs_str(defect["id"], context + ".id")),
                    ("count", str(defect["count"])),
                    ("detail", rs_str(defect["detail"], context + ".detail")),
                ],
            )
        )
    require(any(d.get("id") == "nresults-blank-inlined" and d.get("count") == EXPECTED_BLANK_NRESULTS for d in known_defects), "EngineCatalog: blank-nresults defect row missing")

    hook_rows: list[str] = []
    for index, site in enumerate(hook_sites):
        context = "hook_sites[%d]" % index
        require(isinstance(site.get("name"), str) and site["name"], context + ": bad name")
        va = parse_va(site.get("va"), context + ".va")
        require(image_base <= va < image_base + size_of_image, context + ": VA outside the image")
        fingerprint = parse_hex_bytes(site.get("fingerprint"), context + ".fingerprint")
        hook_rows.append(
            inline_obj(
                "HookSite",
                [
                    ("name", rs_str(site["name"], context + ".name")),
                    ("va", rs_va(va)),
                    ("fingerprint", rs_bytes(list(fingerprint), context + ".fingerprint")),
                    ("status", rs_enum(EVIDENCE_STATUS, site.get("status"), context + ".status", "EvidenceStatus")),
                    ("evidence", rs_str(site.get("evidence", ""), context + ".evidence")),
                ],
            )
        )

    lua_api_rows: list[str] = []
    open_helpers = 0
    for index, helper in enumerate(runtime_api):
        context = "runtime_api[%d]" % index
        require(isinstance(helper.get("name"), str) and helper["name"], context + ": bad name")
        status = rs_enum(EVIDENCE_STATUS, helper.get("status"), context + ".status", "EvidenceStatus")
        raw_va = helper.get("va")
        if status == "EvidenceStatus::Open":
            require(raw_va is None, context + ": open helper must have a null VA")
            va_expr = "None"
            open_helpers += 1
        else:
            va = parse_va(raw_va, context + ".va")
            require(image_base <= va < image_base + size_of_image, context + ": VA outside the image")
            va_expr = "Some(" + rs_va(va) + ")"
        raw_fingerprint = helper.get("fingerprint")
        if raw_fingerprint is None:
            fingerprint_expr = "None"
        else:
            fingerprint_expr = "Some(" + rs_bytes(list(parse_hex_bytes(raw_fingerprint, context + ".fingerprint")), context + ".fingerprint") + ")"
        lua_api_rows.append(
            inline_obj(
                "LuaApi",
                [
                    ("name", rs_str(helper["name"], context + ".name")),
                    ("va", va_expr),
                    ("fingerprint", fingerprint_expr),
                    ("status", status),
                    ("evidence", rs_str(helper.get("evidence", ""), context + ".evidence")),
                ],
            )
        )
    require(open_helpers == 2, "EngineCatalog: expected exactly 2 open Lua-API helpers, got %d" % open_helpers)

    constant_rows: list[str] = []
    for index, constant in enumerate(lua_constants):
        context = "lua_constants[%d]" % index
        require(isinstance(constant.get("name"), str) and constant["name"], context + ": bad name")
        value = constant.get("value")
        require(value is None or (isinstance(value, int) and not isinstance(value, bool)), context + ": bad value")
        constant_rows.append(
            inline_obj(
                "LuaConstant",
                [
                    ("name", rs_str(constant["name"], context + ".name")),
                    ("value", "None" if value is None else "Some(" + str(value) + ")"),
                    ("status", rs_enum(EVIDENCE_STATUS, constant.get("status"), context + ".status", "EvidenceStatus")),
                    ("evidence", rs_str(constant.get("evidence", ""), context + ".evidence")),
                ],
            )
        )

    image_end = image_base + size_of_image
    body: list[str] = []

    def add_const(name: str, type_name: str, expression: str) -> None:
        body.append("#[rustfmt::skip]")
        body.append("pub const %s: %s = %s;" % (name, type_name, expression))
        body.append("")

    add_const("CATALOGUE_SCHEMA_ID", "&str", rs_str(doc["schema"], "catalog.schema"))
    add_const("BINDING_COUNT", "usize", str(EXPECTED_BINDINGS))
    add_const("TABLE_COUNT", "usize", str(EXPECTED_TABLES))
    add_const("HOOK_SITE_COUNT", "usize", str(EXPECTED_HOOK_SITES))
    add_const("LUA_API_COUNT", "usize", str(EXPECTED_LUA_API))
    add_const("LUA_CONSTANT_COUNT", "usize", str(EXPECTED_LUA_CONSTANTS))
    add_const("PRIMARY_BUILD_SHA256", "&str", rs_str(catalog_build_sha, "build.sha256"))
    reference_sha = next((copy["sha256"] for copy in known_exe_copies if copy["sha256"] != catalog_build_sha), None)
    require(reference_sha is not None, "EngineCatalog: reference exe copy not found")
    add_const("REFERENCE_BUILD_SHA256", "&str", rs_str(reference_sha, "known_exe_copies.sha256"))
    add_const("IMAGE_BASE", "u32", rs_hex32(image_base))
    add_const("SIZE_OF_IMAGE", "u32", rs_hex32(size_of_image))
    add_const("IMAGE_END", "u32", rs_hex32(image_end))

    # GAME
    body.append("#[rustfmt::skip]")
    body.append(
        "pub static GAME: Game = "
        + inline_obj(
            "Game",
            [
                ("executable", rs_str(game["executable"], "game.executable")),
                ("title", rs_str(game["title"], "game.title")),
                ("year", str(game["year"])),
                ("platform", rs_str(game["platform"], "game.platform")),
                ("lua_version", rs_str(game_lua["version"], "game.lua.version")),
                ("lua_number", rs_str(game_lua["lua_Number"], "game.lua.lua_Number")),
                ("tvalue_size_bytes", str(game_lua["tvalue_size_bytes"])),
            ],
        )
        + ";"
    )
    body.append("")

    body.append("#[rustfmt::skip]")
    body.append("pub static CORPUS: &[CorpusFile] = &[")
    for item in corpus_rows:
        body.append("    " + item + ",")
    body.append("];")
    body.append("")

    body.append("#[rustfmt::skip]")
    body.append("pub static CATALOG_BUILD: CatalogBuild = " + catalog_build + ";")
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static CATALOG_SECTIONS: &[PeSection]", section_rows))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append(
        "pub static EXPECTED_TOTALS: Totals = "
        + multi_obj(
            "Totals",
            [
                ("bindings", str(totals["bindings"])),
                ("tables", str(totals["tables"])),
                ("shapes_adapter", str(total("shapes", "adapter"))),
                ("shapes_inlined", str(total("shapes", "inlined"))),
                ("shapes_jmp", str(total("shapes", "jmp"))),
                ("families_functor0", str(total("families", "LuaGlueFunctor0"))),
                ("families_functor0r", str(total("families", "LuaGlueFunctor0R"))),
                ("nresults_raw_blank", str(total("nresults_raw", ""))),
                ("nresults_raw_one", str(total("nresults_raw", "1"))),
                ("nresults_raw_eax", str(total("nresults_raw", "eax"))),
                ("nresults_effective_one", str(total("nresults_effective", "1"))),
                ("nresults_effective_eax", str(total("nresults_effective", "eax"))),
                ("inlined_impl_eq_thunk", str(total("inlined_impl_eq_thunk"))),
                ("lua_name_ne_cpp_symbol", str(total("lua_name_ne_cpp_symbol"))),
                ("blank_nresults", str(blank_rules)),
            ],
            0,
        )
        + ";"
    )
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static TABLES: &[TableInfo]", table_rows))
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static CANONICAL_TABLE_COUNTS: &[(&str, u32)]", canonical_rows))
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static BINDINGS: &[Binding]", rows))
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static HOOK_SITES: &[HookSite]", hook_rows))
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static LUA_API: &[LuaApi]", lua_api_rows))
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static LUA_CONSTANTS: &[LuaConstant]", constant_rows))
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static KNOWN_EXE_COPIES: &[KnownExeCopy]", copy_rows))
    body.append("")
    body.extend(item_block(["#[rustfmt::skip]"], "pub static KNOWN_DEFECTS: &[KnownDefect]", defect_rows))

    source = generated_source(
        [
            "Source: `%s`" % relative_sabse_path(CATALOG_PATH),
            "sha256: `%s`." % source_sha,
            "Regenerate from `sabse/`: `python tools/sync_fixtures.py`.",
        ],
        body,
    )
    stats = {
        "bindings": len(rows),
        "tables": len(table_rows),
        "hook_sites": len(hook_rows),
        "lua_api": len(lua_api_rows),
        "lua_constants": len(constant_rows),
        "known_copies": len(copy_rows),
        "known_defects": len(defect_rows),
    }
    return source, stats


# --------------------------------------------------------------------------------------------------
# builds.json
# --------------------------------------------------------------------------------------------------


def _build_check_rows(checks: list, context: str) -> list[str]:
    rows: list[str] = []
    for index, check in enumerate(checks):
        item_context = "%s[%d]" % (context, index)
        rows.append(
            inline_obj(
                "BuildCheck",
                [
                    ("va", rs_va(parse_va(check.get("va_hex"), item_context + ".va_hex"))),
                    ("kind", rs_enum(CHECK_KIND, check.get("type"), item_context + ".type", "CheckKind")),
                    ("names", rs_str_slice(check.get("names"), item_context + ".names")),
                ],
            )
        )
    return rows


def render_build_data(doc: dict, source_sha: str, catalog_build_sha: str) -> tuple[str, dict]:
    """Render ``build_data.rs`` from the build fixture. Returns (source, stats)."""
    require(doc.get("schema") == "sabse-builds/1", "builds: unexpected schema %r" % doc.get("schema"))
    builds = doc["builds"]
    require(isinstance(builds, list) and len(builds) == EXPECTED_BUILDS, "builds: %d rows, expected %d" % (len(builds), EXPECTED_BUILDS))

    build_items: list[str] = []
    classifications: dict[str, int] = {}
    primary_index = None
    reference_index = None

    for index, build in enumerate(builds):
        context = "builds[%d] (%s)" % (index, build.get("id"))
        require(isinstance(build.get("id"), str) and build["id"], context + ": bad id")
        require(isinstance(build.get("file_name"), str) and build["file_name"], context + ": bad file_name")
        require(isinstance(build.get("role"), str) and build["role"], context + ": bad role")
        require(isinstance(build.get("status_evidence"), str), context + ": bad status_evidence")

        classification_key = build.get("status")
        require(isinstance(classification_key, str), context + ": bad status")
        if classification_key not in CLASSIFICATION:
            raise FixtureError("%s: unknown build classification %r" % (context, classification_key))
        classifications[classification_key] = classifications.get(classification_key, 0) + 1
        classification = "Classification::" + CLASSIFICATION[classification_key]

        identity = build["identity"]
        sha256 = identity.get("sha256")
        require(isinstance(sha256, str) and re.fullmatch(r"[0-9a-f]{64}", sha256) is not None, context + ": bad identity sha256")
        if sha256 == catalog_build_sha:
            require(primary_index is None, "builds: duplicate primary build")
            primary_index = index
        if classification_key == "gog-family-reference":
            require(reference_index is None, "builds: duplicate reference build")
            reference_index = index

        verification = build["verification"]
        result = rs_enum(VERIFICATION_RESULT, verification.get("result"), context + ".verification.result", "VerificationResult")
        passed_rows = _build_check_rows(verification.get("passed_checks", []), context + ".passed_checks")
        failed_rows = _build_check_rows(verification.get("failed_checks", []), context + ".failed_checks")
        require(
            verification.get("byte_checks_total") == EXPECTED_ADDRESS_CHECKS,
            "%s: byte_checks_total %r, expected %d" % (context, verification.get("byte_checks_total"), EXPECTED_ADDRESS_CHECKS),
        )
        require(
            verification.get("byte_checks_passed") == EXPECTED_ADDRESS_CHECKS and verification.get("byte_checks_failed") == 0,
            context + ": expected all byte checks to pass in the frozen fixture",
        )
        require(verification.get("addresses") == EXPECTED_ADDRESSES, context + ": verification.addresses mismatch")
        require(len(passed_rows) == EXPECTED_ADDRESS_CHECKS, context + ": passed_checks row count mismatch")
        require(len(failed_rows) == 0, context + ": failed_checks must be empty in the frozen fixture")
        require(verification.get("errors") == 0, context + ": verification.errors must be 0")
        require(verification.get("structural_only") == 16, context + ": structural_only count changed")

        vs_reference = build.get("vs_reference")
        if vs_reference is None:
            diff_expr = "None"
        else:
            whole = vs_reference["whole_file"]
            runs = whole.get("largest_runs", [])
            run_rows: list[str] = []
            for run_index, run in enumerate(runs):
                run_context = context + ".largest_runs[%d]" % run_index
                run_rows.append(
                    inline_obj(
                        "DiffRun",
                        [
                            ("file_offset", rs_hex32(parse_hex_u32(run.get("file_offset"), run_context + ".file_offset"))),
                            ("length", str(run.get("length"))),
                            ("va", rs_hex32(parse_hex_u32(run.get("va"), run_context + ".va"))),
                        ],
                    )
                )
            require(
                whole.get("claimed_site_overlaps") == [],
                context + ": claimed_site_overlaps is expected to be empty for the frozen fixture",
            )
            diff_expr = "Some(&" + multi_obj(
                "BuildDiff",
                [
                    ("reference_id", rs_str(vs_reference["reference_id"], context + ".reference_id")),
                    ("same_16_byte_windows", str(vs_reference["same_16_byte_windows"])),
                    ("differing_16_byte_windows", str(vs_reference["differing_16_byte_windows"])),
                    ("unreadable_bss_windows", str(vs_reference["unreadable_bss_windows"])),
                    ("total_differing_bytes", str(whole["total_differing_bytes"])),
                    ("differing_runs", str(whole["differing_runs"])),
                    ("claimed_sites_affected", str(whole["claimed_sites_affected"])),
                    ("claimed_site_overlaps", "&[]"),
                    ("largest_runs", slice_block(run_rows, 8) if run_rows else "&[]"),
                ],
                0,
            ) + ")"

        build_items.append(
            multi_obj(
                "Build",
                [
                    ("id", rs_str(build["id"], context + ".id")),
                    ("file_name", rs_str(build["file_name"], context + ".file_name")),
                    ("role", rs_str(build["role"], context + ".role")),
                    ("classification", classification),
                    ("sha256", rs_str(sha256, context + ".sha256")),
                    ("size", str(identity["size"])),
                    ("pe_timestamp", str(identity["pe_timestamp"])),
                    ("pe_timestamp_utc", rs_str(identity["pe_timestamp_utc"], context + ".pe_timestamp_utc")),
                    ("size_of_image", str(identity["size_of_image"])),
                    ("image_base", rs_hex32(parse_hex_u32(identity["image_base"], context + ".image_base"))),
                    ("machine", "0x%04x" % parse_machine(identity["machine"], context + ".machine")),
                    ("aslr_capable", "true" if identity.get("aslr_capable_flag") else "false"),
                    ("number_of_sections", str(identity["number_of_sections"])),
                    ("result", result),
                    ("addresses", str(verification["addresses"])),
                    ("byte_checks_total", str(verification["byte_checks_total"])),
                    ("byte_checks_passed", str(verification["byte_checks_passed"])),
                    ("byte_checks_failed", str(verification["byte_checks_failed"])),
                    ("structural_only", str(verification["structural_only"])),
                    ("warnings", str(verification.get("warnings", 0))),
                    ("errors", str(verification.get("errors", 0))),
                    ("passed_checks", slice_block(passed_rows, 8)),
                    ("failed_checks", "&[]"),
                    ("vs_reference", diff_expr),
                    ("status_evidence", rs_str(build["status_evidence"], context + ".status_evidence")),
                ],
                4,
            )
        )

    require(primary_index is not None, "builds: primary (catalogued) build not found")
    require(reference_index is not None, "builds: gog-family-reference build not found")
    require(classifications.get("gog-family-reference") == 1, "builds: expected exactly one gog-family-reference row")
    require(classifications.get("known-community-patched") == EXPECTED_BUILDS - 1, "builds: expected 4 known-community-patched rows")
    require(reference_index != primary_index, "builds: reference and primary are the same copy")

    body: list[str] = []
    body.append("#[rustfmt::skip]")
    body.append("pub const BUILD_SCHEMA_ID: &str = %s;" % rs_str(doc["schema"], "builds.schema"))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const BUILD_COUNT: usize = %d;" % EXPECTED_BUILDS)
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const PRIMARY_BUILD_INDEX: usize = %d;" % primary_index)
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const REFERENCE_BUILD_INDEX: usize = %d;" % reference_index)
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const PRIMARY_BUILD_SHA256: &str = %s;" % rs_str(catalog_build_sha, "catalog.build.sha256"))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const REFERENCE_BUILD_SHA256: &str = %s;" % rs_str(builds[reference_index]["identity"]["sha256"], "reference.sha256"))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub static BUILDS: &[Build] = &[")
    for item in build_items:
        body.append(item + ",")
    body.append("];")

    source = generated_source(
        [
            "Source: `%s`" % relative_sabse_path(BUILDS_PATH),
            "sha256: `%s`." % source_sha,
            "Regenerate from `sabse/`: `python tools/sync_fixtures.py`.",
        ],
        body,
    )
    stats = {
        "builds": len(build_items),
        "primary_index": primary_index,
        "reference_index": reference_index,
        "checks_per_build": EXPECTED_ADDRESS_CHECKS,
        "diff_rows": sum(1 for b in builds if b.get("vs_reference") is not None),
    }
    return source, stats


# --------------------------------------------------------------------------------------------------
# addresses.json
# --------------------------------------------------------------------------------------------------


def render_address_data(doc: dict, source_sha: str, image_base: int, size_of_image: int) -> tuple[str, dict]:
    """Render ``address_data.rs`` from the address fixture. Returns (source, stats)."""
    require(doc.get("schema") == "sabse-address-table/1", "addresses: unexpected schema %r" % doc.get("schema"))
    addresses = doc["addresses"]
    image = doc["image"]
    summary = doc["summary"]
    require(isinstance(addresses, list) and len(addresses) == EXPECTED_ADDRESSES, "addresses: %d rows, expected %d" % (len(addresses), EXPECTED_ADDRESSES))
    require(summary.get("addresses") == EXPECTED_ADDRESSES, "addresses: summary count mismatch")
    require(summary.get("verified_checks") == EXPECTED_ADDRESS_CHECKS, "addresses: summary byte-check count mismatch")
    require(summary.get("documented_only") == len(doc["documented_only"]), "addresses: documented_only count mismatch")

    address_image_base = image.get("base_va")
    require(isinstance(address_image_base, int), "addresses: image.base_va must be an int")
    require(address_image_base == image_base, "addresses: image base disagrees with the engine catalogue image base")
    address_schema = doc["schema"]

    rows: list[str] = []
    seen_vas: set[int] = set()
    check_total = 0
    kind_counts: dict[str, int] = {}
    expected_bytes_rows = 0
    for index, address in enumerate(addresses):
        context = "addresses[%d] (%s)" % (index, ", ".join(address.get("names") or []))
        names = address.get("names")
        require(isinstance(names, list) and names, context + ": missing names")
        for name in names:
            require(isinstance(name, str) and name, context + ": bad name")
        va = address.get("va")
        require(isinstance(va, int) and not isinstance(va, bool), context + ": bad va")
        require(image_base <= va < image_base + size_of_image, "%s: VA 0x%08x outside the image" % (context, va))
        require(va not in seen_vas, context + ": duplicate VA 0x%08x" % va)
        seen_vas.add(va)
        kind_key = address.get("kind")
        require(isinstance(kind_key, str), context + ": bad kind")
        require(kind_key in ADDRESS_KIND, "%s: unknown address kind %r" % (context, kind_key))
        kind_counts[kind_key] = kind_counts.get(kind_key, 0) + 1
        kind = "AddressKind::" + ADDRESS_KIND[kind_key]
        checks = address.get("checks") or []
        check_rows: list[str] = []
        for check_index, check in enumerate(checks):
            check_context = context + ".checks[%d]" % check_index
            check_rows.append(
                inline_obj(
                    "AddressCheck",
                    [
                        ("kind", rs_enum(CHECK_KIND, check.get("type"), check_context + ".type", "CheckKind")),
                        ("bytes", rs_bytes(check.get("bytes"), check_context + ".bytes")),
                    ],
                )
            )
        check_total += len(check_rows)

        expected_bytes = address.get("expected_bytes")
        if expected_bytes:
            expected_bytes_rows += 1
            expected_expr = rs_bytes(expected_bytes, context + ".expected_bytes")
            require(
                any(check.get("type") == "code_signature" and check.get("bytes") == expected_bytes for check in checks),
                context + ": expected_bytes has no matching code_signature check",
            )
        else:
            expected_expr = "&[]"
            require(not checks, context + ": has checks but no expected_bytes")
            require(address.get("verify") is True, context + ": unverified address must be flagged verify")
        require(address.get("verify") is True, context + ": every frozen address is expected to be verified")

        sources = address.get("sources")
        require(isinstance(sources, list) and sources, context + ": missing sources")
        primary_source = sources[0]
        require(isinstance(primary_source.get("file"), str) and primary_source["file"], context + ": bad source file")
        require(isinstance(primary_source.get("line"), int) and primary_source["line"] > 0, context + ": bad source line")

        rows.append(
            multi_obj(
                "Address",
                [
                    ("name", rs_str(names[0], context + ".names[0]")),
                    ("names", rs_str_slice(names, context + ".names")),
                    ("kind", kind),
                    ("va", rs_va(va)),
                    ("expected_bytes", expected_expr),
                    ("checks", slice_block(check_rows, 8) if check_rows else "&[]"),
                    ("source_file", rs_str(primary_source["file"], context + ".source_file")),
                    ("source_line", str(primary_source["line"])),
                    ("verify", "true"),
                    ("detour", rs_opt_str(address.get("detour"), context + ".detour")),
                    ("install_gate", rs_opt_str(address.get("install_gate"), context + ".install_gate")),
                ],
                4,
            )
        )

    require(check_total == EXPECTED_ADDRESS_CHECKS, "addresses: %d byte checks found, expected %d" % (check_total, EXPECTED_ADDRESS_CHECKS))
    require(expected_bytes_rows == 20, "addresses: %d rows carry expected bytes, expected 20" % expected_bytes_rows)
    require(kind_counts == {"hook_site": 5, "code_signature": 16, "direct_call": 6, "global_read": 8, "data_reference": 1}, "addresses: kind histogram changed: %r" % kind_counts)
    require(len(doc["unresolved"]["addresses_without_expected_bytes"]) == 16, "addresses: unresolved count changed")
    require(doc["unresolved"]["hooks_without_va"] == [], "addresses: unresolved hooks changed")

    hook_vas = sorted(h["va"] for h in doc["hooks"])
    require(len(hook_vas) == 5, "addresses: expected 5 hook records")
    fixture_hook_vas = sorted(a["va"] for a in addresses if a["kind"] == "hook_site")
    require(hook_vas == fixture_hook_vas, "addresses: top-level hooks and hook_site rows disagree")

    max_plausible = parse_hex_u32(image.get("max_plausible_va"), "image.max_plausible_va")
    body: list[str] = []
    body.append("#[rustfmt::skip]")
    body.append("pub const ADDRESS_SCHEMA_ID: &str = %s;" % rs_str(address_schema, "addresses.schema"))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const ADDRESS_COUNT: usize = %d;" % EXPECTED_ADDRESSES)
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const ADDRESS_CHECK_COUNT: usize = %d;" % EXPECTED_ADDRESS_CHECKS)
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const ADDRESS_IMAGE_BASE: u32 = %s;" % rs_hex32(address_image_base))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const MAX_PLAUSIBLE_VA: u32 = %s;" % rs_hex32(max_plausible))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub static ADDRESSES: &[Address] = &[")
    for item in rows:
        body.append(item + ",")
    body.append("];")

    source = generated_source(
        [
            "Source: `%s`" % relative_sabse_path(ADDRESSES_PATH),
            "sha256: `%s`." % source_sha,
            "Regenerate from `sabse/`: `python tools/sync_fixtures.py`.",
        ],
        body,
    )
    stats = {
        "addresses": len(rows),
        "byte_checks": check_total,
        "expected_bytes_rows": expected_bytes_rows,
        "kinds": kind_counts,
    }
    return source, stats


# --------------------------------------------------------------------------------------------------
# manifest / mod / assembly
# --------------------------------------------------------------------------------------------------


def render_manifest(source_rows: list[tuple[str, str, str, int]], generated_hashes: dict[str, str]) -> str:
    """Render ``manifest.rs``: source JSON provenance + generated-file hashes + combined hash."""
    payload_parts = [PROVENANCE_SCHEMA + "\n"]
    for role, path, digest, _size in source_rows:
        payload_parts.append("%s\t%s\t%s\n" % (role, path, digest))
    combined = sha256_hex("".join(payload_parts).encode("utf-8"))

    body: list[str] = []
    body.append("#[rustfmt::skip]")
    body.append("pub const PROVENANCE_SCHEMA: &str = %s;" % rs_str(PROVENANCE_SCHEMA, "provenance.schema"))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const GENERATOR: &str = %s;" % rs_str(GENERATOR, "generator"))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub const COMBINED_PROVENANCE_SHA256: &str = %s;" % rs_str(combined, "provenance.combined"))
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub static SOURCE_PROVENANCE: &[SourceFile] = &[")
    for role, path, digest, size in source_rows:
        body.append(
            "    "
            + inline_obj(
                "SourceFile",
                [
                    ("role", rs_str(role, "source.role")),
                    ("path", rs_str(path, "source.path")),
                    ("sha256", rs_str(digest, "source.sha256")),
                    ("bytes", str(size)),
                ],
            )
            + ","
        )
    body.append("];")
    body.append("")
    body.append("#[rustfmt::skip]")
    body.append("pub static GENERATED_FILES: &[GeneratedFile] = &[")
    for name in sorted(generated_hashes):
        body.append(
            "    "
            + inline_obj(
                "GeneratedFile",
                [
                    ("file", rs_str(name, "generated.file")),
                    ("sha256", rs_str(generated_hashes[name], "generated.sha256")),
                ],
            )
            + ","
        )
    body.append("];")

    return generated_source(
        [
            "Provenance manifest for the generated catalogue data.",
            "The sha256 values are re-checked by `tests/fixtures.rs` and `tools/check_fixtures.py`.",
            "Regenerate from `sabse/`: `python tools/sync_fixtures.py`.",
        ],
        body,
    )


def render_mod() -> str:
    lines = [
        "//! @generated by `%s` -- DO NOT EDIT." % GENERATOR,
        "//!",
        "//! Generated modules for the frozen engine-facts fixtures.",
        "//! Regenerate from `sabse/`: `python tools/sync_fixtures.py`.",
        "",
        "pub mod address_data;",
        "pub mod build_data;",
        "pub mod catalog_data;",
        "pub mod manifest;",
        "",
    ]
    return "\n".join(lines)


def verify_research_root(research_root: Path) -> list[tuple[str, str, str]]:
    """Cross-check the vendored fixtures against the research dossier; fail on any drift.

    Returns the dossier rows (role, path, sha256) for the run summary. This is the
    *bidirectional* drift guard: ``check_fixtures.py`` checks vendored -> manifest, and this
    checks vendored <-> dossier when the dossier is present. The dossier is never written.
    """
    require(research_root.is_dir(), "research root is not a directory: %s" % research_root)
    rows: list[tuple[str, str, str]] = []
    for role, dossier_relative in DOSSIER_SOURCES:
        dossier_path = research_root / dossier_relative
        require(dossier_path.is_file(), "research fixture missing: %s" % dossier_path)
        local_path = dict(SOURCE_ROLES)[role]
        require(local_path.is_file(), "vendored fixture missing: %s" % local_path)
        local_sha = sha256_hex(local_path.read_bytes())
        dossier_sha = sha256_hex(dossier_path.read_bytes())
        require(
            local_sha == dossier_sha,
            "vendored fixture %s (sha256 %s) disagrees with the research dossier %s (sha256 %s)"
            % (local_path, local_sha, dossier_path, dossier_sha),
        )
        rows.append((role, dossier_path.as_posix(), dossier_sha))
    return rows


def build_generated_tree(research_root: Path | None = None) -> tuple[dict[str, str], dict]:
    """Load the vendored frozen fixtures and render every generated file (no disk writes)."""
    dossier_rows: list[tuple[str, str, str]] = []
    if research_root is not None:
        dossier_rows = verify_research_root(research_root)

    catalog_raw, catalog = load_fixture(CATALOG_PATH)
    builds_raw, builds = load_fixture(BUILDS_PATH)
    addresses_raw, addresses = load_fixture(ADDRESSES_PATH)

    catalog_sha = sha256_hex(catalog_raw)
    builds_sha = sha256_hex(builds_raw)
    addresses_sha = sha256_hex(addresses_raw)

    build_identity = catalog["build"]
    image_base = parse_hex_u32(build_identity["image_base"], "build.image_base")
    size_of_image = parse_hex_u32(build_identity["size_of_image"], "build.size_of_image")

    catalog_source, catalog_stats = render_catalog_data(catalog, catalog_sha, image_base, size_of_image)
    build_source, build_stats = render_build_data(builds, builds_sha, catalog["build"]["sha256"])
    address_source, address_stats = render_address_data(addresses, addresses_sha, image_base, size_of_image)

    files = {
        "address_data.rs": address_source,
        "build_data.rs": build_source,
        "catalog_data.rs": catalog_source,
        "mod.rs": render_mod(),
    }
    generated_hashes = {name: sha256_hex(content.encode("utf-8")) for name, content in files.items()}

    source_rows = []
    for role, path in SOURCE_ROLES:
        raw = {"engine_catalog": catalog_raw, "builds": builds_raw, "addresses": addresses_raw}[role]
        source_rows.append((role, relative_sabse_path(path), sha256_hex(raw), len(raw)))
    files["manifest.rs"] = render_manifest(source_rows, generated_hashes)

    stats = {
        "bindings": catalog_stats["bindings"],
        "tables": catalog_stats["tables"],
        "hook_sites": catalog_stats["hook_sites"],
        "lua_api": catalog_stats["lua_api"],
        "builds": build_stats["builds"],
        "primary_index": build_stats["primary_index"],
        "reference_index": build_stats["reference_index"],
        "addresses": address_stats["addresses"],
        "byte_checks": address_stats["byte_checks"],
        "sources": [(role, relative_sabse_path(path), sha256_hex(raw)) for (role, path), raw in zip(SOURCE_ROLES, (catalog_raw, builds_raw, addresses_raw))],
        "dossier": dossier_rows,
    }
    return files, stats


# --------------------------------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------------------------------


def stale_report(files: dict[str, str]) -> tuple[list[str], list[str]]:
    """Compare the in-memory tree with the generated directory. Returns (problems, extras)."""
    problems: list[str] = []
    if not OUT_DIR.is_dir():
        return ["generated directory is missing: %s" % OUT_DIR], []
    for name in sorted(files):
        path = OUT_DIR / name
        if not path.is_file():
            problems.append("missing: %s" % name)
            continue
        actual = path.read_bytes()
        if actual != files[name].encode("utf-8"):
            problems.append("stale: %s" % name)
    expected = set(files)
    extras = sorted(p.name for p in OUT_DIR.iterdir() if p.is_file() and p.name not in expected)
    return problems, extras


def write_tree(files: dict[str, str]) -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    for name in sorted(files):
        path = OUT_DIR / name
        path.write_bytes(files[name].encode("utf-8"))


def summary_line(stats: dict) -> str:
    return (
        "bindings=%d tables=%d hook_sites=%d lua_api=%d builds=%d addresses=%d byte_checks=%d"
        % (
            stats["bindings"],
            stats["tables"],
            stats["hook_sites"],
            stats["lua_api"],
            stats["builds"],
            stats["addresses"],
            stats["byte_checks"],
        )
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Generate/verify the sabse-catalogue typed tables from the vendored frozen fixtures.",
    )
    parser.add_argument("--check", action="store_true", help="verify the generated tree is current (exit 1 if stale)")
    parser.add_argument(
        "--research-root",
        type=Path,
        default=None,
        metavar="PATH",
        help="optional research dossier (e.g. ../sabse-research) to cross-check the vendored copies against; drift is an error",
    )
    args = parser.parse_args(argv)

    try:
        files, stats = build_generated_tree(args.research_root)
    except FixtureError as exc:
        print("sync_fixtures: error: %s" % exc, file=sys.stderr)
        return 2

    if stats["dossier"]:
        print(
            "sync_fixtures: research dossier cross-check OK (%d files, byte-identical to the vendored copies)"
            % len(stats["dossier"])
        )

    if args.check:
        problems, extras = stale_report(files)
        for problem in problems:
            print("sync_fixtures: %s" % problem)
        for extra in extras:
            print("sync_fixtures: unexpected generated file: %s" % extra)
        if problems or extras:
            print("sync_fixtures: generated tree STALE -- run `python tools/sync_fixtures.py`")
            return 1
        print("sync_fixtures: generated tree current (%s)" % summary_line(stats))
        return 0

    write_tree(files)
    print("sync_fixtures: wrote %d files to %s" % (len(files), GENERATED_MODULE))
    for name in sorted(files):
        print("  %-20s %7d bytes  sha256 %s" % (name, len(files[name].encode("utf-8")), sha256_hex(files[name].encode("utf-8"))))
    print("sync_fixtures: %s" % summary_line(stats))
    for role, path, digest in stats["sources"]:
        print("  source %-15s %s  sha256 %s" % (role, path, digest))
    return 0


if __name__ == "__main__":
    sys.exit(main())
