#!/usr/bin/env python3
"""Offline SABSE authoring/diagnostics. Reads game files; emits only to explicit external paths."""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import stat
import struct
import sys

ROOT = Path(__file__).resolve().parents[1]
CATALOGUE_SHA = "cc41156e7efab206c1967c913d6562b5c541459e1f8a33b2a3a9cc5c9c87814e"
POSITION_TAG = "05d7fc60"
FORMAT = "sabse.content/1"
IDENTIFIER = re.compile(r"[A-Za-z0-9_.-]{1,128}\Z")


class AuthoringError(ValueError):
    pass


def plain(path: Path) -> Path:
    path = Path(os.path.abspath(path))
    for part in reversed((path, *path.parents)):
        try:
            info = part.lstat()
        except FileNotFoundError:
            continue
        if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
            raise AuthoringError(f"linked/reparse path refused: {part}")
    return path


def relative(value: str) -> str:
    if not isinstance(value, str) or not value or len(value) > 240 or "\\" in value or ":" in value:
        raise AuthoringError("expected bounded forward-slash relative path")
    reserved = {"CON", "PRN", "AUX", "NUL", *(f"COM{i}" for i in range(1, 10)), *(f"LPT{i}" for i in range(1, 10))}
    if any(p in ("", ".", "..") or p[-1] in " ." or p.split(".")[0].upper() in reserved
           or any(ord(c) < 32 or c in '<>"|?*' for c in p) for p in value.split("/")):
        raise AuthoringError(f"unsafe relative path: {value!r}")
    return value


def child(root: Path, value: str) -> Path:
    return plain(plain(root) / relative(value))


def read_bounded(path: Path, maximum: int) -> bytes:
    path = plain(path)
    with path.open("rb") as stream:
        data = stream.read(maximum + 1)
    if len(data) > maximum:
        raise AuthoringError(f"file exceeds {maximum} bytes: {path}")
    return data


def no_duplicates(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise AuthoringError(f"duplicate JSON key {key}")
        out[key] = value
    return out


def load_json(path: Path) -> dict:
    data = read_bounded(path, 16 * 1024 * 1024)
    try:
        value = json.loads(data.decode("utf-8-sig"), object_pairs_hook=no_duplicates,
                           parse_constant=lambda x: (_ for _ in ()).throw(AuthoringError(f"nonfinite JSON {x}")))
    except (UnicodeError, json.JSONDecodeError, RecursionError) as error:
        raise AuthoringError(f"invalid JSON {path}: {error}") from error
    if not isinstance(value, dict):
        raise AuthoringError("JSON root must be an object")
    return value


def sha_file(path: Path) -> str:
    path = plain(path)
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        while block := stream.read(1024 * 1024):
            digest.update(block)
    return digest.hexdigest()


def sha_text(value) -> str:
    if not isinstance(value, str) or not re.fullmatch("[a-fA-F0-9]{64}", value):
        raise AuthoringError("expected SHA-256 hex string")
    return value.lower()


class LuaDataParser:
    """Bounded table-literal subset; no Lua interpreter, eval, imports or calls."""
    def __init__(self, text: str):
        if len(text.encode("utf-8")) > 65536:
            raise AuthoringError("manifest exceeds 64 KiB")
        self.text, self.pos, self.nodes = text, 0, 0

    def ws(self):
        while self.pos < len(self.text):
            if self.text[self.pos].isspace():
                self.pos += 1
            elif self.text.startswith("--[[", self.pos):
                end = self.text.find("]]", self.pos + 4)
                if end < 0:
                    raise AuthoringError("unterminated manifest comment")
                self.pos = end + 2
            elif self.text.startswith("--", self.pos):
                end = self.text.find("\n", self.pos)
                self.pos = len(self.text) if end < 0 else end + 1
            else:
                break

    def take(self, token):
        self.ws()
        if not self.text.startswith(token, self.pos):
            raise AuthoringError(f"manifest expected {token!r} at {self.pos}")
        self.pos += len(token)

    def value(self, depth=0):
        self.ws()
        self.nodes += 1
        if depth > 16 or self.nodes > 4096:
            raise AuthoringError("manifest complexity exceeds limits")
        if self.pos >= len(self.text):
            raise AuthoringError("unexpected manifest end")
        current = self.text[self.pos]
        if current in "\"'":
            quote = current
            self.pos += 1
            out = []
            while self.pos < len(self.text):
                c = self.text[self.pos]
                self.pos += 1
                if c == quote:
                    return "".join(out)
                if ord(c) < 32:
                    raise AuthoringError("raw control character in manifest string")
                if c == "\\":
                    if self.pos == len(self.text):
                        break
                    c = self.text[self.pos]
                    self.pos += 1
                    escapes = {"n": "\n", "r": "\r", "t": "\t", "\\": "\\", "\"": "\"", "'": "'"}
                    if c not in escapes:
                        raise AuthoringError("unsupported manifest string escape")
                    c = escapes[c]
                out.append(c)
            raise AuthoringError("unterminated manifest string")
        if current == "{":
            self.pos += 1
            fields, array, mode = {}, [], None
            while True:
                self.ws()
                if self.text.startswith("}", self.pos):
                    self.pos += 1
                    return array if mode == "array" else fields
                match = re.match(r"([A-Za-z_][A-Za-z0-9_]*)\s*=", self.text[self.pos:])
                if match:
                    if mode == "array":
                        raise AuthoringError("mixed manifest tables are unsupported")
                    mode = "object"
                    name = match.group(1)
                    if name in fields:
                        raise AuthoringError(f"duplicate manifest field {name}")
                    self.pos += match.end()
                    fields[name] = self.value(depth + 1)
                else:
                    if mode == "object":
                        raise AuthoringError("mixed manifest tables are unsupported")
                    mode = "array"
                    array.append(self.value(depth + 1))
                self.ws()
                if self.text.startswith(",", self.pos):
                    self.pos += 1
                elif not self.text.startswith("}", self.pos):
                    raise AuthoringError("expected manifest table separator")
        for token, result in (("true", True), ("false", False)):
            if self.text.startswith(token, self.pos):
                self.pos += len(token)
                return result
        number = re.match(r"-?[0-9]+(?:\.[0-9]+)?", self.text[self.pos:])
        if number:
            self.pos += number.end()
            value = float(number.group()) if "." in number.group() else int(number.group())
            if not math.isfinite(value):
                raise AuthoringError("nonfinite manifest number")
            return value
        raise AuthoringError(f"manifest contains executable/unsupported syntax at {self.pos}")

    def parse(self):
        self.take("return")
        if self.pos < len(self.text) and (self.text[self.pos].isalnum() or self.text[self.pos] == "_"):
            raise AuthoringError("expected return keyword")
        value = self.value()
        self.ws()
        if self.pos != len(self.text) or not isinstance(value, dict):
            raise AuthoringError("manifest must return one keyed table and nothing else")
        return value


def manifest(path: Path) -> dict:
    value = LuaDataParser(read_bounded(path, 65536).decode("utf-8-sig")).parse()
    if not isinstance(value.get("name"), str) or not IDENTIFIER.fullmatch(value["name"]):
        raise AuthoringError("invalid manifest name")
    if not isinstance(value.get("version"), str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", value["version"]):
        raise AuthoringError("invalid manifest version")
    api = value.get("apiVersion", 1)
    if type(api) is not int or api != 1:
        raise AuthoringError("unsupported manifest apiVersion")
    value["entry"] = relative(value.get("entry", "main.lua"))
    if not value["entry"].endswith(".lua"):
        raise AuthoringError("manifest entry must be .lua")
    if not child(path.parent, value["entry"]).is_file():
        raise AuthoringError("manifest entry missing")
    return value


def inspect(game: Path) -> dict:
    game = plain(game)
    report = {"schema": "sabse.inspect/1", "game": str(game), "mods": [], "native_plugins": [],
              "safe_mode_sentinel": child(game, "SABSE/SABSE.safe").is_file(),
              "command_pending": child(game, "SABSE/command.lua").is_file(),
              "runtime_claim": "file inspection only; runtime state is not inferred"}
    for name in ("Saboteur.exe", "scripts/SABSE.asi", "scripts/sab_asi.asi", "dinput8.dll"):
        path = child(game, name)
        report[name] = {"present": path.is_file(), "sha256": sha_file(path) if path.is_file() else None}
    mods = child(game, "SABSE/mods")
    if mods.is_dir():
        dirs = sorted(mods.iterdir())
        if len(dirs) > 256:
            raise AuthoringError("mod directory count exceeds 256")
        for directory in dirs:
            plain(directory)
            if not directory.is_dir():
                continue
            row = {"directory": directory.name}
            try:
                path = directory / "manifest.lua"
                value = manifest(path)
                row.update(valid=True, manifest=value, manifest_sha256=sha_file(path),
                           entry_sha256=sha_file(child(directory, value["entry"])))
            except (AuthoringError, OSError, UnicodeError) as error:
                row.update(valid=False, error=str(error))
            report["mods"].append(row)
    plugins = child(game, "SABSE/plugins")
    if plugins.is_dir():
        paths = sorted(plugins.glob("*.dll"))
        if len(paths) > 256:
            raise AuthoringError("plugin count exceeds 256")
        for path in paths:
            report["native_plugins"].append({"file": path.name, "sha256": sha_file(path), "loaded": "unknown"})
    return report


def catalogue(namespace=None, name=None, markdown=False):
    path = ROOT / "fixtures/frozen/EngineCatalog.json"
    if sha_file(path) != CATALOGUE_SHA:
        raise AuthoringError("frozen catalogue hash mismatch")
    data = load_json(path)
    entries = [e for e in data["entries"] if (namespace is None or e["table"].casefold() == namespace.casefold())
               and (name is None or name.casefold() in e["lua_name"].casefold())]
    if markdown:
        lines = ["# Saboteur existing Lua binding catalogue", "", f"Source SHA-256: `{CATALOGUE_SHA}`.", "",
                 "These are existing game bindings. A row is not proof of live support or a documented argument signature.", "",
                 "| Binding | Implementation VA | Evidence |", "|---|---|---|"]
        lines += [f"| `{e['table']}.{e['lua_name']}` | `{e['impl_va']}` | {e['status']} |" for e in entries]
        return "\n".join(lines) + "\n"
    return {"schema": "sabse.catalogue/1", "source_sha256": CATALOGUE_SHA, "count": len(entries), "entries": entries}


def position(value):
    if not isinstance(value, list) or len(value) != 3 or any(type(v) not in (int, float) or not math.isfinite(v) or abs(v) > 1e7 for v in value):
        raise AuthoringError("expected three finite world coordinates within +/-1e7")
    return value


def resources(recipe: Path, game: Path) -> dict:
    data = load_json(recipe)
    if data.get("schema") != FORMAT or data.get("reference_only") is not True or data.get("approved") is not True:
        raise AuthoringError("recipe must be approved sabse.content/1 reference-only data")
    objects, assets, markers = data.get("objects", []), data.get("assets", []), data.get("markers", [])
    if any(not isinstance(v, list) or len(v) > 16384 for v in (objects, assets, markers)):
        raise AuthoringError("recipe lists exceed limits")
    names = set()
    for item in objects:
        if not isinstance(item, dict):
            raise AuthoringError("object reference must be an object")
        name = item.get("name")
        if not isinstance(name, str) or not 1 <= len(name.encode()) <= 256 or any(ord(c) < 32 for c in name):
            raise AuthoringError("expected bounded existing-world object name")
        if name in names:
            raise AuthoringError("duplicate object name")
        names.add(name)
        if "position" in item:
            position(item["position"])
    for item in markers:
        if not isinstance(item, dict):
            raise AuthoringError("marker must be an object")
        position(item.get("position"))
    checked, seen = [], set()
    for item in assets:
        if not isinstance(item, dict) or item.get("role") != "reference":
            raise AuthoringError("only asset references are supported")
        name = relative(item.get("path"))
        if name.casefold() in seen:
            raise AuthoringError("duplicate asset reference")
        seen.add(name.casefold())
        expected = sha_text(item.get("sha256"))
        actual = sha_file(child(game, name))
        if actual != expected:
            raise AuthoringError(f"asset hash mismatch: {name}")
        checked.append({"path": name, "sha256": actual})
    return {"schema": "sabse.resources/1", "recipe_sha256": sha_file(recipe), "asset_checks": checked,
            "named_objects": len(objects), "markers": len(markers), "runtime_objects_verified": False,
            "meaning": "hashes/paths verified; object existence must be resolved in the running game"}


def import_editor(project: Path) -> dict:
    value = load_json(project)
    if value.get("format") != "sab_placement_project" or value.get("version") not in (1, 2):
        raise AuthoringError("supported input is sab_placement_project v1/v2")
    edits, cursor = value.get("edits"), value.get("cursor")
    if not isinstance(edits, list) or len(edits) > 16384 or type(cursor) is not int or not 0 <= cursor <= len(edits):
        raise AuthoringError("invalid editor journal/cursor")
    inputs = value.get("inputs", {})
    if not isinstance(inputs, dict):
        raise AuthoringError("editor inputs must be an object")
    assets = []
    for key, path in (
        ("loosefiles_sha256", "France/loosefiles_BinPC.pack"),
        ("dlc_editnodes_sha256", "DLC/01/France/EditNodes/EditNodes.pack"),
    ):
        assets.append({"path": path, "sha256": sha_text(inputs.get(key)), "role": "reference"})
    aliases = {}
    minted = value.get("minted_names", {})
    if not isinstance(minted, dict):
        raise AuthoringError("minted_names must be an object")
    for tag, name in minted.items():
        if isinstance(name, str):
            aliases[tag.lower()] = name
    # Receipts supply human-readable names, never executable commands or file paths.
    patches = value.get("patches", [])
    if not isinstance(patches, list) or len(patches) > 16384:
        raise AuthoringError("invalid receipt list")
    for patch in patches:
        if not isinstance(patch, dict) or not isinstance(patch.get("receipt", {}), dict):
            raise AuthoringError("invalid receipt")
        results = patch.get("receipt", {}).get("results", [])
        if not isinstance(results, list) or len(results) > 16384:
            raise AuthoringError("invalid receipt results")
        for result in results:
            if (isinstance(result, dict) and isinstance(result.get("name"), str)
                    and isinstance(result.get("tag"), str)
                    and not re.fullmatch(r"0x[0-9a-fA-F]{8}", result["name"])):
                aliases[result["tag"].lower()] = result["name"]
    markers, objects, skipped = {}, {}, 0
    structural_containers = {
        e.get("container") for e in edits[:cursor]
        if isinstance(e, dict) and e.get("kind") in ("insert", "remove")
        and isinstance(e.get("container"), str)
    }
    for edit in edits[:cursor]:
        if not isinstance(edit, dict):
            raise AuthoringError("editor edit must be an object")
        if edit.get("kind", "param") != "param":
            skipped += 1
            continue
        container, tag, index = edit.get("container"), edit.get("object_tag"), edit.get("object_index")
        param_tag = edit.get("param_tag", "")
        if not isinstance(param_tag, str):
            raise AuthoringError("invalid editor parameter tag")
        if param_tag.lower() != POSITION_TAG or (isinstance(container, str) and container in structural_containers):
            skipped += 1
            continue
        if any(not isinstance(t, str) or not re.fullmatch("[a-fA-F0-9]{8}", t) for t in (container, tag)) or type(index) is not int or index < 0:
            raise AuthoringError("invalid editor object reference")
        blob = edit.get("new")
        if not isinstance(blob, str) or not re.fullmatch("[a-fA-F0-9]{24}", blob):
            raise AuthoringError("Position edit must contain exactly 12 little-endian bytes")
        coordinates = position(list(struct.unpack("<fff", bytes.fromhex(blob))))
        source = {"container": container.lower(), "object_tag": tag.lower(), "object_index": index}
        marker = {"position": coordinates, "source": source, "name": aliases.get(tag.lower()), "runtime_verified": False}
        key = (container.lower(), tag.lower(), index)
        markers[key] = marker
        if marker["name"]:
            objects[marker["name"]] = {"name": marker["name"], "position": coordinates, "source": source}
    return {"schema": FORMAT, "reference_only": True, "approved": False,
            "source_project": {"file": project.name, "sha256": sha_file(project), "format": value["format"], "version": value["version"], "cursor": cursor},
            "assets": assets, "objects": list(objects.values()), "markers": list(markers.values()),
            "notes": ["Review the recipe and set approved=true before resource preflight.",
                      "Coordinates describe editor edits, not current in-game positions; placement staging remains the editor's responsibility.",
                      f"Skipped {skipped} non-position/structurally affected edit(s); unknown names remain reference markers."]}


def lua_quote(text: str) -> str:
    # Decimal byte escapes are valid in Lua5.1 and avoid code/quote/newline injection.
    return '"' + ''.join(f"\\{b:03d}" for b in text.encode("utf-8")) + '"'


def emit(action: str, mod=None, object_name=None) -> str:
    if action in ("reload", "disable"):
        if not isinstance(mod, str) or not IDENTIFIER.fullmatch(mod):
            raise AuthoringError("expected bounded mod identifier")
        return f"assert(SABSE and SABSE.{action},'SABSE unavailable'); return SABSE.{action}({lua_quote(mod)})\n"
    if action == "snapshot":
        return "assert(SABSE and SABSE.snapshot,'SABSE unavailable'); local s=SABSE.snapshot(); for _,m in ipairs(s.mods) do SABSEHost.Log(m.id,'snapshot',tostring(m.enabled)..' errors='..tostring(m.errors)..' '..tostring(m.last_error)) end; return s.version\n"
    if action == "object":
        if not isinstance(object_name, str) or not 1 <= len(object_name.encode()) <= 256 or any(ord(c) < 32 for c in object_name):
            raise AuthoringError("invalid existing object name")
        return f"local o,e=SABSE.engine.named({lua_quote(object_name)}); assert(o,e); local p,why=SABSE.engine.position(o); assert(p,why); SABSEHost.Log('authoring','object',p.x..','..p.y..','..p.z); return true\n"
    raise AuthoringError("unsupported request")


def write_output(path: Path, content: str, game=None):
    path = plain(path)
    known_game = plain(Path("C:/Saboteur/The Saboteur"))
    roots = [known_game] + ([plain(game)] if game else [])
    if any(path == root or root in path.parents for root in roots):
        raise AuthoringError("authoring outputs must be outside the game install")
    if path.exists():
        raise AuthoringError("output already exists; choose a new artifact path")
    path.parent.mkdir(parents=True, exist_ok=True)
    plain(path.parent)
    with path.open("x", encoding="utf-8", newline="\n") as stream:
        stream.write(content)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)
    p = sub.add_parser("inspect"); p.add_argument("--game", type=Path, required=True); p.add_argument("--out", type=Path)
    p = sub.add_parser("catalogue"); p.add_argument("--namespace"); p.add_argument("--name"); p.add_argument("--markdown", action="store_true"); p.add_argument("--out", type=Path)
    p = sub.add_parser("resources"); p.add_argument("--recipe", type=Path, required=True); p.add_argument("--game", type=Path, required=True); p.add_argument("--out", type=Path)
    p = sub.add_parser("import-editor"); p.add_argument("--project", type=Path, required=True); p.add_argument("--out", type=Path, required=True)
    p = sub.add_parser("emit"); p.add_argument("action", choices=("snapshot", "reload", "disable", "object")); p.add_argument("--mod"); p.add_argument("--object", dest="object_name"); p.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.mode == "inspect": result = inspect(args.game)
        elif args.mode == "catalogue": result = catalogue(args.namespace, args.name, args.markdown)
        elif args.mode == "resources": result = resources(args.recipe, args.game)
        elif args.mode == "import-editor": result = import_editor(args.project)
        else: result = emit(args.action, args.mod, args.object_name)
        content = result if isinstance(result, str) else json.dumps(result, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
        if args.out:
            write_output(args.out, content, getattr(args, "game", None))
            print(f"wrote {args.out}; sha256={sha_file(args.out)}")
            if args.mode == "emit":
                print("Request generated only. The active live-session owner may submit it through SABSE/command.lua.")
        else:
            print(content, end="")
        return 0
    except (AuthoringError, OSError, UnicodeError, RecursionError) as error:
        print(f"sabse-cli: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
