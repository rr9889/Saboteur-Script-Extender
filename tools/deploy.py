#!/usr/bin/env python3
"""Hash-verified SABSE staging and reversible, journalled file deployment (stdlib only)."""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import csv
import hashlib
from functools import wraps
import io
import json
import os
from pathlib import Path, PurePosixPath
import stat
import subprocess
import sys
import uuid

SCHEMA = 1
PACKAGE = "package.json"
LEDGER = "current.json"
JOURNAL = "transaction.json"


class DeploymentError(Exception):
    pass


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def relative(value: str) -> str:
    if not isinstance(value, str) or not value or "\\" in value or ":" in value:
        raise DeploymentError(f"invalid package path: {value!r}")
    parts = value.split("/")
    reserved = {"CON", "PRN", "AUX", "NUL", *(f"COM{i}" for i in range(1, 10)), *(f"LPT{i}" for i in range(1, 10))}
    if any(p in ("", ".", "..") or p[-1:] in (" ", ".") or any(ord(c) < 32 for c in p)
           or any(c in '<>"|?*' for c in p) or p.split(".")[0].upper() in reserved for p in parts):
        raise DeploymentError(f"unsafe package path: {value!r}")
    if value != "scripts/SABSE.asi" and not value.startswith("SABSE/"):
        raise DeploymentError(f"outside SABSE ownership scope: {value}")
    return str(PurePosixPath(value))


def assert_plain(path: Path) -> None:
    """Reject symlinks and Windows reparse points, including junctions."""
    try:
        s = path.lstat()
    except FileNotFoundError:
        return
    if stat.S_ISLNK(s.st_mode) or getattr(s, "st_file_attributes", 0) & 0x400:
        raise DeploymentError(f"linked/reparse path refused: {path}")


def root_path(path: Path) -> Path:
    path = Path(os.path.abspath(path))
    for component in reversed((path, *path.parents)):
        assert_plain(component)
    return path


def owned_path(root: Path, name: str) -> Path:
    relative(name)
    path = root
    for part in name.split("/"):
        path = path / part
        assert_plain(path)
    if path.exists() and not path.is_file():
        raise DeploymentError(f"expected ordinary file: {path}")
    return path


def file_bytes(path: Path) -> bytes | None:
    assert_plain(path)
    return path.read_bytes() if path.exists() else None


def sha_file(path: Path) -> str | None:
    value = file_bytes(path)
    return None if value is None else digest(value)


def atomic_write(path: Path, value: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    assert_plain(path.parent)
    tmp = path.with_name(path.name + ".sabse-" + uuid.uuid4().hex + ".tmp")
    try:
        with tmp.open("xb") as stream:
            stream.write(value)
            stream.flush()
            os.fsync(stream.fileno())
        if tmp.read_bytes() != value:
            raise DeploymentError(f"staged write mismatch: {path}")
        os.replace(tmp, path)
    finally:
        if tmp.exists():
            tmp.unlink()


def json_write(path: Path, value: dict) -> None:
    atomic_write(path, (json.dumps(value, indent=2, sort_keys=True) + "\n").encode())


def read_json(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(value, dict) or value.get("schema") != SCHEMA:
            raise ValueError("unsupported schema")
        return value
    except (ValueError, OSError) as error:
        raise DeploymentError(f"invalid metadata {path}: {error}") from error


def game_is_running() -> bool:
    if os.name != "nt":
        return False
    proc = subprocess.run(["tasklist", "/FI", "IMAGENAME eq Saboteur.exe", "/FO", "CSV", "/NH"],
                          capture_output=True, text=True, check=True)
    return any(row and row[0].casefold() == "saboteur.exe" for row in csv.reader(io.StringIO(proc.stdout)))


def ensure_closed() -> None:
    if game_is_running():
        raise DeploymentError("close Saboteur.exe before deployment or recovery")


def exclusive(method):
    @wraps(method)
    def guarded(self, *args, **kwargs):
        with self.lock():
            return method(self, *args, **kwargs)
    return guarded


def load_package(stage: Path) -> tuple[dict, dict[str, bytes]]:
    stage = root_path(stage)
    assert_plain(stage / PACKAGE)
    meta = read_json(stage / PACKAGE)
    rows = meta.get("files")
    if not isinstance(rows, list) or not rows:
        raise DeploymentError("package must contain files")
    values, folded = {}, set()
    for row in rows:
        name = relative(row["path"])
        if name.casefold() in folded:
            raise DeploymentError(f"duplicate/case-colliding package path: {name}")
        folded.add(name.casefold())
        value = owned_path(stage, name).read_bytes()
        if digest(value) != row["sha256"] or len(value) != row["size"]:
            raise DeploymentError(f"package hash/size mismatch: {name}")
        values[name] = value
    if "scripts/SABSE.asi" not in values:
        raise DeploymentError("package has no scripts/SABSE.asi")
    return meta, values


def stage_package(out: Path, artifact: Path, runtime: Path | None = None,
                  extras: list[tuple[Path, str]] | None = None, version: str = "development") -> dict:
    out = root_path(out)
    if out.exists():
        raise DeploymentError("stage output already exists; choose a new directory")
    artifact = root_path(artifact)
    mappings = [(artifact, "scripts/SABSE.asi")]
    if runtime is not None:
        runtime = root_path(runtime)
        if not runtime.is_dir():
            raise DeploymentError(f"runtime directory missing: {runtime}")
        for source in sorted(runtime.rglob("*")):
            assert_plain(source)
            if source.is_file() and source.suffix == ".lua":
                mappings.append((source, "SABSE/runtime/" + source.relative_to(runtime).as_posix()))
    mappings += extras or []
    values, folded = {}, set()
    for source, name in mappings:
        name = relative(name)
        if name.casefold() in folded:
            raise DeploymentError(f"duplicate destination: {name}")
        folded.add(name.casefold())
        source = root_path(source)
        values[name] = source.read_bytes()
    meta = {"schema": SCHEMA, "version": version, "files": [
        {"path": name, "sha256": digest(value), "size": len(value)} for name, value in sorted(values.items())]}
    out.mkdir(parents=True)
    for name, value in values.items():
        atomic_write(owned_path(out, name), value)
    json_write(out / PACKAGE, meta)
    load_package(out)
    return meta


class Deployment:
    def __init__(self, game: Path, state: Path):
        self.game, self.state = root_path(game), root_path(state)
        if not self.game.is_dir() or not (self.game / "Saboteur.exe").is_file():
            raise DeploymentError("game directory must contain Saboteur.exe")
        if self.state == self.game or self.game in self.state.parents or self.state in self.game.parents:
            raise DeploymentError("state directory must be separate from the game tree")
        self._lock_depth = 0

    def state_path(self, name: str) -> Path:
        if "\\" in name or ":" in name or any(p in ("", ".", "..") for p in name.split("/")):
            raise DeploymentError("invalid deployment state path")
        path = self.state
        assert_plain(path)
        for part in name.split("/"):
            path = path / part
            assert_plain(path)
        return path

    @contextmanager
    def lock(self):
        if self._lock_depth:
            yield
            return
        self.state.mkdir(parents=True, exist_ok=True)
        if os.name == "nt":
            import ctypes
            from ctypes import wintypes
            kernel = ctypes.WinDLL("kernel32", use_last_error=True)
            kernel.CreateMutexW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR]
            kernel.CreateMutexW.restype = wintypes.HANDLE
            kernel.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
            kernel.WaitForSingleObject.restype = wintypes.DWORD
            kernel.ReleaseMutex.argtypes = [wintypes.HANDLE]
            kernel.CloseHandle.argtypes = [wintypes.HANDLE]
            mutex_name = "Local\\SABSEDeploy_" + digest(str(self.game).casefold().encode())
            handle = kernel.CreateMutexW(None, False, mutex_name)
            if not handle:
                raise DeploymentError("cannot create deployment mutex")
            acquired = kernel.WaitForSingleObject(handle, 0) in (0, 0x80)
            if not acquired:
                kernel.CloseHandle(handle)
                raise DeploymentError("another deployment is active for this game")
            release = lambda: (kernel.ReleaseMutex(handle), kernel.CloseHandle(handle))
        else:
            import fcntl
            stream = self.state_path("operation.lock").open("ab")
            try:
                fcntl.flock(stream.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError as error:
                stream.close()
                raise DeploymentError("another deployment is active") from error
            release = stream.close
        self._lock_depth = 1
        try:
            yield
        finally:
            self._lock_depth = 0
            release()

    def ledger(self) -> dict:
        path = self.state_path(LEDGER)
        if not path.exists():
            return {"schema": SCHEMA, "game": str(self.game), "files": {}, "created_dirs": []}
        assert_plain(path)
        ledger = read_json(path)
        if ledger.get("game") != str(self.game):
            raise DeploymentError("state belongs to a different game directory")
        for name, row in ledger["files"].items():
            relative(name)
            backup = row.get("original")
            if backup and (not isinstance(backup, str) or not backup.startswith("originals/")
                           or ".." in backup.split("/") or "\\" in backup or ":" in backup):
                raise DeploymentError("invalid original backup path in ledger")
        return ledger

    def checked_original(self, row: dict) -> bytes | None:
        if row["original"] is None:
            return None
        source = self.state_path(row["original"])
        for component in (source, *source.parents):
            assert_plain(component)
            if component == self.state:
                break
        value = source.read_bytes()
        if digest(value) != row["original_sha256"]:
            raise DeploymentError("original backup integrity failure")
        return value

    def inspect(self) -> dict:
        old = self.ledger()
        drift = [name for name, row in old["files"].items()
                 if sha_file(owned_path(self.game, name)) != row["installed_sha256"]]
        existing_asi = self.game / "scripts" / "sab_asi.asi"
        return {"schema": SCHEMA, "game": str(self.game), "owned_files": len(old["files"]),
                "drift": drift, "recovery_needed": (self.state / JOURNAL).exists(),
                "sab_asi_present": existing_asi.is_file(), "game_running": game_is_running()}

    def _apply(self, path: Path, value: bytes | None) -> None:
        if value is None:
            if path.exists():
                path.unlink()
        else:
            atomic_write(path, value)
        if sha_file(path) != (None if value is None else digest(value)):
            raise DeploymentError(f"post-write verification failed: {path}")

    def _transaction(self, desired: dict[str, bytes | None], ledger: dict) -> None:
        if (self.state / JOURNAL).exists():
            raise DeploymentError("unfinished transaction; run recover first")
        self.state.mkdir(parents=True, exist_ok=True)
        tid = uuid.uuid4().hex
        undo = self.state_path("transactions/" + tid)
        undo.mkdir(parents=True)
        prior_ledger = file_bytes(self.state_path(LEDGER))
        if prior_ledger is not None:
            atomic_write(undo / "ledger.json", prior_ledger)
        operations = []
        created = set(ledger.get("created_dirs", []))
        for index, (name, value) in enumerate(sorted(desired.items())):
            target = owned_path(self.game, name)
            parent = target.parent
            while parent != self.game:
                if not parent.exists():
                    created.add(parent.relative_to(self.game).as_posix())
                parent = parent.parent
            before = file_bytes(target)
            backup = f"transactions/{tid}/{index}.bin" if before is not None else None
            if before is not None:
                atomic_write(self.state_path(backup), before)
            operations.append({"path": name, "before": None if before is None else digest(before),
                               "after": None if value is None else digest(value), "backup": backup})
        ledger["created_dirs"] = sorted(created)
        journal = {"schema": SCHEMA, "game": str(self.game), "id": tid, "phase": "prepared",
                   "operations": operations, "prior_ledger": prior_ledger is not None,
                   "created_dirs": sorted(created)}
        json_write(self.state_path(JOURNAL), journal)
        try:
            for name, value in sorted(desired.items()):
                self._apply(owned_path(self.game, name), value)
            json_write(self.state_path(LEDGER), ledger)
            journal["phase"] = "committed"
            json_write(self.state_path(JOURNAL), journal)
        except BaseException:
            # Recovery uses the journal and checks for foreign edits before restoring.
            self.recover()
            raise
        self.state_path(JOURNAL).unlink()

    @exclusive
    def recover(self) -> dict:
        ensure_closed()
        source = self.state_path(JOURNAL)
        assert_plain(source)
        if not source.exists():
            return {"recovered": False}
        journal = read_json(source)
        if journal.get("game") != str(self.game):
            raise DeploymentError("journal belongs to another game")
        tid = journal["id"]
        if not isinstance(tid, str) or len(tid) != 32 or any(c not in "0123456789abcdef" for c in tid):
            raise DeploymentError("invalid transaction ID")
        if journal["phase"] == "committed":
            source.unlink()
            return {"recovered": True, "committed": True}
        restores = []
        for index, row in enumerate(journal["operations"]):
            target = owned_path(self.game, row["path"])
            if sha_file(target) not in (row["before"], row["after"]):
                raise DeploymentError(f"foreign drift during recovery: {row['path']}")
            expected_backup = f"transactions/{tid}/{index}.bin"
            if row["backup"] not in (None, expected_backup):
                raise DeploymentError("invalid transaction backup path")
            value = file_bytes(self.state_path(expected_backup)) if row["backup"] else None
            if (None if value is None else digest(value)) != row["before"]:
                raise DeploymentError("transaction backup integrity failure")
            restores.append((target, value))
        # Rollback bypasses _apply so a failing install adapter cannot block its own recovery.
        for target, value in reversed(restores):
            if value is None:
                if target.exists():
                    target.unlink()
            else:
                atomic_write(target, value)
            if sha_file(target) != (None if value is None else digest(value)):
                raise DeploymentError(f"recovery verification failed: {target}")
        if journal["prior_ledger"]:
            atomic_write(self.state_path(LEDGER), self.state_path(f"transactions/{tid}/ledger.json").read_bytes())
        elif self.state_path(LEDGER).exists():
            self.state_path(LEDGER).unlink()
        self._prune_dirs(journal["created_dirs"])
        source.unlink()
        return {"recovered": True, "committed": False}

    def _prune_dirs(self, names: list[str]) -> None:
        for name in sorted(names, key=lambda x: len(x.split("/")), reverse=True):
            # Apply the same component validation as files, including the top-level SABSE dir.
            if name == "scripts":
                assert_plain(self.game / name)
            else:
                owned_path(self.game, name + "/.directory-check")
            target = self.game / name
            if target.is_dir():
                try:
                    target.rmdir()
                except OSError:
                    pass  # A mod/user file may now occupy a previously empty directory.

    @exclusive
    def install(self, stage: Path, coexistence: str = "refuse") -> dict:
        ensure_closed()
        meta, values = load_package(stage)
        if (self.game / "SABSE.asi").exists():
            raise DeploymentError("root SABSE.asi already exists; refusing a duplicate core installation")
        report = self.inspect()
        if report["drift"]:
            raise DeploymentError("owned files changed: " + ", ".join(report["drift"]))
        if report["sab_asi_present"] and coexistence != "allow":
            raise DeploymentError("sab_asi.asi is present; explicit --coexistence allow requires a verified compatibility build")
        old = self.ledger()
        old_names = {name.casefold(): name for name in old["files"]}
        for name in values:
            if name.casefold() in old_names and old_names[name.casefold()] != name:
                raise DeploymentError(f"case-only path change across upgrades refused: {name}")
        entries = {}
        for name, value in values.items():
            if name in old["files"]:
                row = dict(old["files"][name])
                self.checked_original(row)
            else:
                original = file_bytes(owned_path(self.game, name))
                sha = None if original is None else digest(original)
                backup = None if original is None else f"originals/{sha}.bin"
                if original is not None:
                    atomic_write(self.state_path(backup), original)
                row = {"original": backup, "original_sha256": sha}
            row["installed_sha256"] = digest(value)
            entries[name] = row
        desired = dict(values)
        for name, row in old["files"].items():
            if name not in values:
                desired[name] = self.checked_original(row)
        new = {"schema": SCHEMA, "game": str(self.game), "version": meta["version"],
               "package_sha256": digest((Path(stage) / PACKAGE).read_bytes()), "files": entries,
               "created_dirs": old.get("created_dirs", [])}
        self._transaction(desired, new)
        return {"installed": len(entries), "version": meta["version"], "state": str(self.state)}

    @exclusive
    def uninstall(self) -> dict:
        ensure_closed()
        report = self.inspect()
        if report["drift"]:
            raise DeploymentError("owned files changed; refusing to erase edits: " + ", ".join(report["drift"]))
        old = self.ledger()
        desired = {name: self.checked_original(row) for name, row in old["files"].items()}
        empty = {"schema": SCHEMA, "game": str(self.game), "files": {},
                 "created_dirs": old.get("created_dirs", [])}
        self._transaction(desired, empty)
        self._prune_dirs(old.get("created_dirs", []))
        return {"restored": len(desired), "backups_retained": str(self.state)}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    stage = sub.add_parser("stage")
    stage.add_argument("--out", type=Path, required=True)
    stage.add_argument("--artifact", type=Path, required=True)
    stage.add_argument("--runtime", type=Path)
    stage.add_argument("--extra", action="append", default=[], help="source=package/path")
    stage.add_argument("--version", default="development")
    for name in ("install", "uninstall", "status", "recover"):
        cmd = sub.add_parser(name)
        cmd.add_argument("--game", type=Path, required=True)
        cmd.add_argument("--state", type=Path, required=True)
        if name == "install":
            cmd.add_argument("--stage", type=Path, required=True)
            cmd.add_argument("--coexistence", choices=("refuse", "allow"), default="refuse")
    args = parser.parse_args()
    try:
        if args.command == "stage":
            extras = []
            for value in args.extra:
                source, target = value.rsplit("=", 1)
                extras.append((Path(source), target))
            result = stage_package(args.out, args.artifact, args.runtime, extras, args.version)
        else:
            deployment = Deployment(args.game, args.state)
            if args.command == "install":
                result = deployment.install(args.stage, args.coexistence)
            elif args.command == "uninstall":
                result = deployment.uninstall()
            elif args.command == "recover":
                result = deployment.recover()
            else:
                result = deployment.inspect()
        print(json.dumps(result, indent=2))
        return 0
    except (DeploymentError, OSError, KeyError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        print(f"deployment refused: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
