#!/usr/bin/env python3
"""Read-only snapshot of one explicitly chosen .profile; does not infer the active game save."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import sys

from deploy import DeploymentError, root_path


def snapshot(profile: Path) -> dict:
    profile = root_path(profile)
    if profile.suffix.lower() != ".profile" or not profile.is_file():
        raise DeploymentError("choose an existing .profile file explicitly")
    canonical = profile.resolve(strict=True)
    normalized = os.path.normcase(str(canonical))
    sha = hashlib.sha256()
    with profile.open("rb") as stream:
        before = os.fstat(stream.fileno())
        while True:
            block = stream.read(1024 * 1024)
            if not block:
                break
            sha.update(block)
        after = os.fstat(stream.fileno())
    if before.st_size != after.st_size or before.st_mtime_ns != after.st_mtime_ns:
        raise DeploymentError("profile changed during snapshot; retry after saving finishes")
    return {
        "schema": 1,
        "identity": "profile-" + hashlib.sha256(normalized.encode("utf-8")).hexdigest(),
        "identity_basis": "explicit canonical profile path; stable when contents change, changes on rename/copy",
        "path": str(canonical),
        "content_sha256": sha.hexdigest(),
        "size_bytes": after.st_size,
        "modified_utc": datetime.fromtimestamp(after.st_mtime, timezone.utc).isoformat(),
        "observed_utc": datetime.now(timezone.utc).isoformat(),
        "active_save_confirmed": False,
        "binding": "explicit_user_selection",
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", type=Path, required=True,
                        help="exact chosen .profile; never selects newest file automatically")
    args = parser.parse_args()
    try:
        print(json.dumps(snapshot(args.profile), indent=2))
        return 0
    except (OSError, DeploymentError) as error:
        print(f"save identity refused: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
