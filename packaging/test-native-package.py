"""Small independent package boundary tests; no binary/path fabrication."""
import importlib.util
import json
import shutil
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("native_package", Path(__file__).with_name("native-package.py"))
assert SPEC is not None and SPEC.loader is not None
PACKAGE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PACKAGE)

class NativePackageBoundary(unittest.TestCase):
    def test_traversal_and_noncanonical(self):
        for path in ("/a", "../a", "a/../b", "a//b", "./a", ""):
            with self.subTest(path=path), self.assertRaises(ValueError):
                PACKAGE.safe_path(path)

    def test_immutable_source_rejects_changed_or_added_bytes(self):
        with tempfile.TemporaryDirectory() as t:
            root=Path(t)/"source"
            root.mkdir()
            (root/"VERSION").write_text("0.2.0-dev.1\n")
            manifest=Path(t)/"manifest.json"
            manifest.write_text(json.dumps({"schema":"m2m-public-native-source/v1",
                  "version":"0.2.0-dev.1","files":PACKAGE.inventory(root)}))
            PACKAGE.verify_source(root,manifest)
            (root/"new").write_text("unreviewed")
            with self.assertRaises(ValueError):
                PACKAGE.verify_source(root,manifest)
            (root/"new").unlink()
            (root/"VERSION").write_text("0.2.0-dev.2\n")
            with self.assertRaises(ValueError):
                PACKAGE.verify_source(root,manifest)

    def test_only_root_git_metadata_ignored(self):
        with tempfile.TemporaryDirectory() as t:
            root=Path(t)
            (root/".git").mkdir()
            (root/".git"/"metadata").write_text("ignored")
            self.assertEqual(PACKAGE.inventory(root),{})
            (root/"nested").mkdir()
            (root/"nested"/".git").mkdir()
            with self.assertRaises(ValueError):
                PACKAGE.inventory(root)

    def test_symlink_refused(self):
        with tempfile.TemporaryDirectory() as t:
            root=Path(t)
            (root/"link").symlink_to("/etc")
            with self.assertRaises(ValueError):
                PACKAGE.inventory(root)

    def test_exact_cargo_notice_payload_and_locks(self):
        root=Path(__file__).resolve().parents[1]
        tree=PACKAGE.CARGO_NOTICE_SOURCE
        payload=PACKAGE.cargo_notice_payload(root,tree,check_locks=True)
        self.assertEqual(len(payload),424)
        with tempfile.TemporaryDirectory() as t:
            scratch=Path(t)
            shutil.copytree(root/tree,scratch/tree)
            for path in PACKAGE.CARGO_NOTICE_LOCKS.values():
                (scratch/path).parent.mkdir(parents=True,exist_ok=True)
                shutil.copyfile(root/path,scratch/path)
            self.assertEqual(PACKAGE.cargo_notice_payload(scratch,tree,check_locks=True),payload)
            lock=scratch/PACKAGE.CARGO_NOTICE_LOCKS["gtk"]
            raw=lock.read_bytes()
            lock.write_bytes(raw+b"\n")
            with self.assertRaisesRegex(ValueError,"Cargo lock changed"):
                PACKAGE.cargo_notice_payload(scratch,tree,check_locks=True)
            lock.write_bytes(raw)
            notice=next(n for n in payload if "/" in n)
            target=scratch/tree/notice
            target.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError,"Cargo notice changed"):
                PACKAGE.cargo_notice_payload(scratch,tree,check_locks=True)
            target.unlink()
            with self.assertRaises(FileNotFoundError):
                PACKAGE.cargo_notice_payload(scratch,tree,check_locks=False)
            target.write_bytes(payload[notice])
            (scratch/tree/"extra.txt").write_text("unreviewed")
            with self.assertRaisesRegex(ValueError,"unreviewed"):
                PACKAGE.cargo_notice_payload(scratch,tree,check_locks=False)

    def test_prefix_rejects_license_stripped_consistent_manifest(self):
        # Even if the prefix manifest were internally consistent, an empty
        # notice payload cannot be packaged.
        with tempfile.TemporaryDirectory() as t:
            root=Path(t)
            (root/"package-manifest.json").write_text(json.dumps({"files":{}}))
            with self.assertRaises(FileNotFoundError):
                PACKAGE.verify_prefix(root)

if __name__ == "__main__":
    unittest.main()
