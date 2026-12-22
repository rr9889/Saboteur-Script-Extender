"""Isolated deployment acceptance: dummy exe/DLL bytes, no game install access."""
import importlib.util
import json
from pathlib import Path
import shutil
import os
import subprocess
import sys
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("sabse_deploy", ROOT / "tools/deploy.py")
deploy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(deploy)


class DeploymentTests(unittest.TestCase):
    def setUp(self):
        self.root = ROOT / "target/deploy-tests" / self._testMethodName
        if self.root.exists():
            # Fixed workspace test path; refuse unsafe cleanup if a caller replaced it with a link.
            deploy.root_path(self.root)
            if ROOT / "target/deploy-tests" not in self.root.parents:
                raise RuntimeError("unsafe test root")
            shutil.rmtree(self.root)
        self.game = self.root / "game"
        self.game.mkdir(parents=True)
        (self.game / "Saboteur.exe").write_bytes(b"DUMMY EXE: NOT EXECUTABLE")
        self.dll = self.root / "source.dll"
        self.dll.write_bytes(b"DUMMY ASI: NOT EXECUTABLE")
        self.state = self.root / "state"
        self.stage = self.root / "stage"
        self.host = deploy.Deployment(self.game, self.state)
        self.runtime = self.root / "lua"
        self.runtime.mkdir()
        (self.runtime / "core.lua").write_text("return {}")
        deploy.stage_package(self.stage, self.dll, self.runtime)
        self.process = patch.object(deploy, "game_is_running", return_value=False)
        self.process.start()

    def tearDown(self):
        self.process.stop()

    def test_install_uninstall_preserves_original_and_foreign_files(self):
        target = self.game / "scripts/SABSE.asi"
        target.parent.mkdir()
        target.write_bytes(b"PREVIOUS SABSE")
        foreign = self.game / "scripts/Other.asi"
        foreign.write_bytes(b"OTHER MOD")
        self.host.install(self.stage)
        self.assertEqual(target.read_bytes(), self.dll.read_bytes())
        self.host.uninstall()
        self.assertEqual(target.read_bytes(), b"PREVIOUS SABSE")
        self.assertEqual(foreign.read_bytes(), b"OTHER MOD")
        self.assertFalse((self.game / "SABSE/runtime/core.lua").exists())
        self.assertFalse((self.game / "SABSE").exists())
        self.assertEqual(self.host.inspect()["owned_files"], 0)

    def test_uninstall_new_install_removes_created_directories(self):
        self.host.install(self.stage)
        self.host.uninstall()
        self.assertEqual(sorted(p.name for p in self.game.iterdir()), ["Saboteur.exe"])

    def test_package_tampering_refused_before_game_mutation(self):
        (self.stage / "scripts/SABSE.asi").write_bytes(b"TAMPERED")
        with self.assertRaises(deploy.DeploymentError):
            self.host.install(self.stage)
        self.assertFalse((self.game / "scripts").exists())

    def test_foreign_drift_prevents_upgrade_and_uninstall(self):
        self.host.install(self.stage)
        target = self.game / "scripts/SABSE.asi"
        target.write_bytes(b"USER EDIT")
        for operation in (lambda: self.host.install(self.stage), self.host.uninstall):
            with self.assertRaises(deploy.DeploymentError):
                operation()
        self.assertEqual(target.read_bytes(), b"USER EDIT")

    def test_upgrade_preserves_first_original_and_removes_retired_files(self):
        target = self.game / "scripts/SABSE.asi"
        target.parent.mkdir()
        target.write_bytes(b"ORIGINAL")
        self.host.install(self.stage)
        self.dll.write_bytes(b"SECOND RELEASE")
        next_stage = self.root / "stage2"
        deploy.stage_package(next_stage, self.dll)
        self.host.install(next_stage)
        self.assertFalse((self.game / "SABSE/runtime/core.lua").exists())
        self.assertEqual(target.read_bytes(), b"SECOND RELEASE")
        self.host.uninstall()
        self.assertEqual(target.read_bytes(), b"ORIGINAL")

    def test_case_only_upgrade_path_change_refused(self):
        extra = self.root / "a.lua"
        extra.write_text("return 1")
        first = self.root / "case1"
        second = self.root / "case2"
        deploy.stage_package(first, self.dll, extras=[(extra, "SABSE/mods/A.lua")])
        deploy.stage_package(second, self.dll, extras=[(extra, "SABSE/mods/a.lua")])
        self.host.install(first)
        with self.assertRaisesRegex(deploy.DeploymentError, "case-only"):
            self.host.install(second)
        self.assertEqual(self.host.inspect()["drift"], [])

    def test_partial_write_failure_rolls_back(self):
        calls = [0]
        original = self.host._apply
        def fail_second(path, value):
            calls[0] += 1
            if calls[0] == 2:
                raise OSError("simulated second write failure")
            original(path, value)
        with patch.object(self.host, "_apply", side_effect=fail_second):
            with self.assertRaises(OSError):
                self.host.install(self.stage)
        self.assertEqual(sorted(p.name for p in self.game.iterdir()), ["Saboteur.exe"])
        self.assertFalse((self.state / deploy.JOURNAL).exists())
        self.assertEqual(self.host.inspect()["owned_files"], 0)

    def test_upgrade_failure_rolls_back_installed_release_and_ledger(self):
        self.host.install(self.stage)
        prior = (self.state / deploy.LEDGER).read_bytes()
        self.dll.write_bytes(b"NEW")
        new_stage = self.root / "new_stage"
        deploy.stage_package(new_stage, self.dll)
        calls = [0]
        original = self.host._apply
        def fail_second(path, value):
            calls[0] += 1
            if calls[0] == 2:
                raise OSError("failure")
            original(path, value)
        with patch.object(self.host, "_apply", side_effect=fail_second):
            with self.assertRaises(OSError):
                self.host.install(new_stage)
        self.assertEqual((self.state / deploy.LEDGER).read_bytes(), prior)
        self.assertEqual(self.host.inspect()["drift"], [])

    def test_existing_sab_asi_requires_explicit_compatibility_choice(self):
        folder = self.game / "scripts"
        folder.mkdir()
        (folder / "sab_asi.asi").write_bytes(b"OTHER MOD")
        with self.assertRaises(deploy.DeploymentError):
            self.host.install(self.stage)
        self.host.install(self.stage, "allow")
        self.host.uninstall()
        self.assertEqual((folder / "sab_asi.asi").read_bytes(), b"OTHER MOD")

    def test_running_game_refuses_changes(self):
        with patch.object(deploy, "game_is_running", return_value=True):
            for operation in (lambda: self.host.install(self.stage), self.host.uninstall, self.host.recover):
                with self.assertRaises(deploy.DeploymentError):
                    operation()

    def test_path_traversal_reserved_names_and_case_duplicates(self):
        for name in ("../escape", "SABSE/../escape", "SABSE/x:ads", "SABSE/CON.txt", "SABSE/x.",
                     "SABSE//x", "SABSE/../Saboteur.exe", "Saboteur.exe", "SABSE\\x"):
            with self.subTest(name=name), self.assertRaises(deploy.DeploymentError):
                deploy.relative(name)
        extra = self.root / "a.lua"
        extra.write_text("return 1")
        with self.assertRaises(deploy.DeploymentError):
            deploy.stage_package(self.root / "badstage", self.dll,
                                 extras=[(extra, "SABSE/A.lua"), (extra, "SABSE/a.lua")])

    def test_symlink_escape_refused(self):
        outside = self.root / "outside"
        outside.mkdir()
        try:
            (self.game / "SABSE").symlink_to(outside, target_is_directory=True)
        except OSError:
            self.skipTest("host cannot create symbolic links")
        with self.assertRaises(deploy.DeploymentError):
            self.host.install(self.stage)
        self.assertEqual(list(outside.iterdir()), [])

    def test_state_bound_to_game_and_separate_tree(self):
        with self.assertRaises(deploy.DeploymentError):
            deploy.Deployment(self.game, self.game / "SABSE/state")
        self.host.install(self.stage)
        other = self.root / "other"
        other.mkdir()
        (other / "Saboteur.exe").write_bytes(b"EXE")
        with self.assertRaises(deploy.DeploymentError):
            deploy.Deployment(other, self.state).uninstall()

    def test_backup_tampering_prevents_uninstall(self):
        target = self.game / "scripts/SABSE.asi"
        target.parent.mkdir()
        target.write_bytes(b"ORIGINAL")
        self.host.install(self.stage)
        backup = next((self.state / "originals").iterdir())
        backup.write_bytes(b"CORRUPTED")
        with self.assertRaises(deploy.DeploymentError):
            self.host.uninstall()
        self.assertEqual(target.read_bytes(), self.dll.read_bytes())

    def test_recovery_refuses_foreign_drift(self):
        original = self.host._apply
        def fail_with_foreign_edit(path, value):
            original(path, value)
            path.write_bytes(b"FOREIGN EDIT DURING INSTALL")
            raise OSError("failure after external mutation")
        with patch.object(self.host, "_apply", side_effect=fail_with_foreign_edit):
            with self.assertRaisesRegex(deploy.DeploymentError, "foreign drift"):
                self.host.install(self.stage)
        self.assertTrue((self.state / deploy.JOURNAL).exists())
        with self.assertRaisesRegex(deploy.DeploymentError, "foreign drift"):
            self.host.recover()

    def test_process_interruption_journal_recovers_from_new_instance(self):
        original = self.host._apply
        calls = [0]
        def fail_second(path, value):
            calls[0] += 1
            if calls[0] == 2:
                raise OSError("process interrupted")
            original(path, value)
        # Emulate a killed process: durable journal remains while no in-process rollback runs.
        with patch.object(self.host, "_apply", side_effect=fail_second), \
             patch.object(self.host, "recover", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.host.install(self.stage)
        recovered = deploy.Deployment(self.game, self.state).recover()
        self.assertEqual(recovered, {"recovered": True, "committed": False})
        self.assertEqual(sorted(p.name for p in self.game.iterdir()), ["Saboteur.exe"])

    @unittest.skipUnless(os.name == "nt", "Windows named mutex is per game across state paths")
    def test_concurrent_installers_with_different_state_paths_are_refused(self):
        result = []
        def contender():
            try:
                with deploy.Deployment(self.game, self.root / "second-state").lock():
                    result.append("incorrectly acquired")
            except deploy.DeploymentError:
                result.append("refused")
        with self.host.lock():
            worker = threading.Thread(target=contender)
            worker.start()
            worker.join(timeout=5)
        self.assertEqual(result, ["refused"])

    @unittest.skipUnless(os.name == "nt", "Windows junction containment")
    def test_windows_junction_escape_refused(self):
        outside = self.root / "outside"
        outside.mkdir()
        link = self.game / "SABSE"
        created = subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(outside)],
                                 capture_output=True, text=True)
        self.assertEqual(created.returncode, 0, created.stdout + created.stderr)
        try:
            with self.assertRaises(deploy.DeploymentError):
                self.host.install(self.stage)
            self.assertEqual(list(outside.iterdir()), [])
        finally:
            # rmdir removes the junction itself, never recursively touches the target.
            link.rmdir()

    def test_state_reparse_escape_refused(self):
        self.host.install(self.stage)
        old_transactions = self.state / "transactions"
        old_transactions.rename(self.state / "transactions-saved")
        outside = self.root / "outside-state"
        outside.mkdir()
        if os.name == "nt":
            created = subprocess.run(["cmd", "/c", "mklink", "/J", str(old_transactions), str(outside)],
                                     capture_output=True, text=True)
            self.assertEqual(created.returncode, 0, created.stdout + created.stderr)
        else:
            old_transactions.symlink_to(outside, target_is_directory=True)
        try:
            with self.assertRaises(deploy.DeploymentError):
                self.host.uninstall()
            self.assertEqual(list(outside.iterdir()), [])
        finally:
            if os.name == "nt":
                old_transactions.rmdir()
            else:
                old_transactions.unlink()


if __name__ == "__main__":
    unittest.main(verbosity=2)
