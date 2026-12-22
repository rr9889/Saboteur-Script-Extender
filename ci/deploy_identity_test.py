"""Read-only explicit save identity tests using dummy .profile files only."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]


class IdentityTests(unittest.TestCase):
    def setUp(self):
        self.root = ROOT / "target/deploy-identity-tests" / self._testMethodName
        if self.root.exists():
            if self.root.is_symlink() or ROOT / "target/deploy-identity-tests" not in self.root.parents:
                raise RuntimeError("unsafe test root")
            shutil.rmtree(self.root)
        self.root.mkdir(parents=True)
        self.profile = self.root / "chosen.profile"
        self.profile.write_bytes(b"EXPLICIT USER CHOICE")

    def run_snapshot(self, profile):
        return subprocess.run([sys.executable, "-B", str(ROOT / "tools/deploy_save_identity.py"),
                               "--profile", str(profile)], capture_output=True, text=True)

    def test_path_identity_stays_stable_as_save_contents_change(self):
        before = json.loads(self.run_snapshot(self.profile).stdout)
        self.profile.write_bytes(b"LATER CONTENT")
        after = json.loads(self.run_snapshot(self.profile).stdout)
        self.assertEqual(before["identity"], after["identity"])
        self.assertNotEqual(before["content_sha256"], after["content_sha256"])
        self.assertFalse(after["active_save_confirmed"])
        self.assertIsInstance(after["identity"], str)

    def test_distinct_paths_with_identical_content_have_distinct_identity(self):
        other = self.root / "copy.profile"
        other.write_bytes(self.profile.read_bytes())
        first = json.loads(self.run_snapshot(self.profile).stdout)
        second = json.loads(self.run_snapshot(other).stdout)
        self.assertNotEqual(first["identity"], second["identity"])
        self.assertEqual(first["content_sha256"], second["content_sha256"])

    def test_never_selects_newer_file_or_changes_original(self):
        newest = self.root / "newest.profile"
        newest.write_bytes(b"NEWER BUT UNSELECTED")
        before = self.profile.stat()
        result = json.loads(self.run_snapshot(self.profile).stdout)
        after = self.profile.stat()
        self.assertEqual(result["content_sha256"], hashlib.sha256(b"EXPLICIT USER CHOICE").hexdigest())
        self.assertEqual(before.st_mtime_ns, after.st_mtime_ns)
        self.assertEqual(before.st_size, after.st_size)

    def test_missing_nonprofile_and_unspecified_choices_are_refused(self):
        for path in (self.root, self.root / "missing.profile", self.root / "save.bin"):
            self.assertEqual(self.run_snapshot(path).returncode, 2)
        proc = subprocess.run([sys.executable, "-B", str(ROOT / "tools/deploy_save_identity.py")],
                              capture_output=True, text=True)
        self.assertEqual(proc.returncode, 2)


if __name__ == "__main__":
    unittest.main(verbosity=2)
