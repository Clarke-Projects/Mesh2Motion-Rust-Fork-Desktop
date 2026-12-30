"""Small independent package boundary tests; no binary/path fabrication."""
import importlib.util
import json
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

if __name__ == "__main__":
    unittest.main()
