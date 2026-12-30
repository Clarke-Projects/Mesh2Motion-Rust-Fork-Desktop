"""Verify the bundled reference camera convention from actual GLB metadata."""
from __future__ import annotations

import hashlib
import json
import math
import struct
from pathlib import Path


def test_bundled_rig_root_bind_convention() -> None:
    repo = Path(__file__).resolve().parents[1]
    root = repo / "native-assets/assets"
    scope = json.loads((repo / "crates/m2m-rig-catalog/data/public-catalog-scope.json").read_text())
    raw = (root / "manifest.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == scope["public_subset_manifest_sha256"]
    manifest = json.loads(raw)
    assert len(manifest["rigs"]) == scope["families"]
    assert sum(len(r.get("variations", [])) for r in manifest["rigs"].values()) == scope["manifest_variants"]
    checked = 0
    target = (-math.sqrt(0.5), 0.0, 0.0, math.sqrt(0.5))
    for rig in manifest["rigs"].values():
        for asset in (rig["model"], rig["skeleton"], *rig.get("variations", [])):
            path = root / asset["file"]
            with path.open("rb") as stream:
                magic, version, _ = struct.unpack("<4sII", stream.read(12))
                length, chunk = struct.unpack("<I4s", stream.read(8))
                assert (magic, version, chunk) == (b"glTF", 2, b"JSON")
                scene = json.loads(stream.read(length))
            joint = next(node for node in scene["nodes"] if node.get("name", "").lower() == "root")
            q = joint["rotation"]
            assert abs(sum(x * y for x, y in zip(q, target, strict=True))) > 0.999, path
            checked += 1
    # The separately reviewed public catalog excludes 27 withheld variants.
    # Every remaining model, variation and skeleton must be checked.
    assert checked == 2 * scope['families'] + scope['manifest_variants'] == 31
