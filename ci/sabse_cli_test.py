"""Offline tests for the SABSE content/editor handoff."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import sabse_cli as cli  # noqa: E402


class AuthoringHandoffTests(unittest.TestCase):
    def setUp(self):
        (ROOT / "target").mkdir(exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(prefix="sabse-cli-test-", dir=ROOT / "target")
        self.root = Path(self.temp.name)
        self.game = self.root / "game"
        (self.game / "France").mkdir(parents=True)
        (self.game / "DLC" / "01" / "France" / "EditNodes").mkdir(parents=True)
        self.assets = {
            "loosefiles_sha256": self._asset("France/loosefiles_BinPC.pack", b"loose-pack"),
            "dlc_editnodes_sha256": self._asset("DLC/01/France/EditNodes/EditNodes.pack", b"edit-nodes"),
        }

    def tearDown(self):
        self.temp.cleanup()

    def _asset(self, relative, content):
        path = self.game / relative
        path.write_bytes(content)
        return hashlib.sha256(content).hexdigest()

    def _project(self, *, edits=None, cursor=None):
        if edits is None:
            edits = [{
                "kind": "param", "container": "AABBCCDD", "object_tag": "01020304",
                "object_index": 0, "param_tag": cli.POSITION_TAG,
                "new": struct.pack("<fff", 1.25, 2.5, -3.75).hex(),
            }]
        return {
            "format": "sab_placement_project", "version": 2,
            "inputs": self.assets, "edits": edits,
            "cursor": len(edits) if cursor is None else cursor,
            "minted_names": {"01020304": "sabse_anchor_1"}, "patches": [],
        }

    def test_editor_journal_becomes_review_only_resource_recipe(self):
        source = self.root / "editor.json"
        source.write_text(json.dumps(self._project()), encoding="utf-8")
        recipe = cli.import_editor(source)
        self.assertEqual(recipe["schema"], cli.FORMAT)
        self.assertTrue(recipe["reference_only"])
        self.assertFalse(recipe["approved"])
        self.assertEqual(recipe["objects"][0]["name"], "sabse_anchor_1")
        self.assertEqual(recipe["objects"][0]["position"], [1.25, 2.5, -3.75])
        self.assertFalse(recipe["markers"][0]["runtime_verified"])

        recipe["approved"] = True
        recipe_path = self.root / "recipe.json"
        recipe_path.write_text(json.dumps(recipe), encoding="utf-8")
        result = cli.resources(recipe_path, self.game)
        self.assertEqual(result["named_objects"], 1)
        self.assertEqual(result["markers"], 1)
        self.assertEqual(len(result["asset_checks"]), 2)
        self.assertEqual({item["path"] for item in result["asset_checks"]}, {
            "France/loosefiles_BinPC.pack", "DLC/01/France/EditNodes/EditNodes.pack",
        })
        self.assertFalse(result["runtime_objects_verified"])

    def test_resource_preflight_rejects_changed_asset(self):
        source = self.root / "editor.json"
        source.write_text(json.dumps(self._project()), encoding="utf-8")
        recipe = cli.import_editor(source)
        recipe["approved"] = True
        recipe_path = self.root / "recipe.json"
        recipe_path.write_text(json.dumps(recipe), encoding="utf-8")
        (self.game / "DLC" / "01" / "France" / "EditNodes" / "EditNodes.pack").write_bytes(b"changed")
        with self.assertRaisesRegex(cli.AuthoringError, "asset hash mismatch"):
            cli.resources(recipe_path, self.game)

    def test_hex_fallback_from_editor_receipt_is_not_an_object_name(self):
        source = self.root / "editor.json"
        project = self._project()
        project["minted_names"] = {}
        project["patches"] = [{"receipt": {"results": [{"tag": "01020304", "name": "0x01020304"}]}}]
        source.write_text(json.dumps(project), encoding="utf-8")
        recipe = cli.import_editor(source)
        self.assertIsNone(recipe["markers"][0]["name"])
        self.assertEqual(recipe["objects"], [])

    def test_editor_import_refuses_invalid_position_and_unsafe_project_path(self):
        source = self.root / "editor.json"
        project = self._project()
        project["edits"][0]["new"] = "00"
        source.write_text(json.dumps(project), encoding="utf-8")
        with self.assertRaisesRegex(cli.AuthoringError, "exactly 12 little-endian bytes"):
            cli.import_editor(source)
        with self.assertRaises(FileNotFoundError):
            cli.import_editor(self.root / "missing.json")

    def test_editor_import_handles_untyped_parameter_tag(self):
        source = self.root / "editor.json"
        project = self._project()
        project["edits"][0]["param_tag"] = 123
        source.write_text(json.dumps(project), encoding="utf-8")
        with self.assertRaises(cli.AuthoringError):
            cli.import_editor(source)

    def test_object_request_quotes_names_as_data(self):
        code = cli.emit("object", object_name='Name"; os.execute("bad")--')
        self.assertIn(r"\034", code)
        self.assertNotIn('Name"; os.execute', code)


if __name__ == "__main__":
    unittest.main(verbosity=2)
