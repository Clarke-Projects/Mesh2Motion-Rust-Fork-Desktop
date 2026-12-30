"""Guard the repaired whale and inventory shipped model material coverage."""

import hashlib
import json
import struct
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "native-assets" / "assets"
PALETTE_SHA = "76815d927cb7edebd8833aecf42dd24c3efeefe19116ce45e5840f23178c7daf"
ORIGINAL_GEOMETRY_SHA = (
    "d0646607d9f8a52572dc7f3ae58efc65eea61771f349c595373a1f1da4411fbd"
)


def glb(path: Path) -> tuple[dict[str, Any], bytes]:
    blob = path.read_bytes()
    magic, version, extent, json_size, json_type = struct.unpack_from("<5I", blob)
    assert (magic, version, extent, json_type) == (0x46546C67, 2, len(blob), 0x4E4F534A)
    binary_size, binary_type = struct.unpack_from("<2I", blob, 20 + json_size)
    data = blob[28 + json_size :]
    assert binary_type == 0x004E4942 and binary_size == len(data)
    return json.loads(blob[20 : 20 + json_size]), data


def test_whale_restores_exact_palette_and_preserves_every_original_geometry_byte():
    path = ASSETS / "shark/variations/whale.glb"
    doc, binary = glb(path)
    assert hashlib.sha256(binary[:63472]).hexdigest() == ORIGINAL_GEOMETRY_SHA
    assert len(doc["accessors"]) == 7 and len(doc["skins"][0]["joints"]) == 33
    assert doc["accessors"][0]["count"] == 1039
    assert doc["accessors"][5]["count"] == 3666
    assert doc["materials"] == [
        {
            "name": "WhaleMaterial",
            "doubleSided": True,
            "pbrMetallicRoughness": {
                "baseColorTexture": {"index": 0},
                "metallicFactor": 0,
                "roughnessFactor": 0.5,
            },
        }
    ]
    assert doc["samplers"] == [{"magFilter": 9729, "minFilter": 9987}]
    assert doc["textures"] == [{"sampler": 0, "source": 0}]
    image = doc["images"][0]
    assert image["mimeType"] == "image/png"
    view = doc["bufferViews"][image["bufferView"]]
    assert view == {"buffer": 0, "byteOffset": 63472, "byteLength": 44168}
    image_bytes = binary[63472 : 63472 + 44168]
    assert hashlib.sha256(image_bytes).hexdigest() == PALETTE_SHA
    assert (
        image_bytes == (ROOT / "tools/asset-fixes/whale-color-palette.png").read_bytes()
    )
    assert doc["buffers"] == [{"byteLength": len(binary)}]


def test_each_shipped_reference_and_variation_has_colour_data_and_actual_manifest_hash():
    # A future intentionally uncoloured model must be explicitly reviewed,
    # rather than silently accepting a lost material or texture export.
    raw = (ASSETS / "manifest.json").read_bytes()
    scope = json.loads((ROOT / "crates/m2m-rig-catalog/data/public-catalog-scope.json").read_text())
    assert hashlib.sha256(raw).hexdigest() == scope["public_subset_manifest_sha256"]
    manifest = json.loads(raw)
    assert len(manifest["rigs"]) == scope["families"]
    assert sum(len(r.get("variations", [])) for r in manifest["rigs"].values()) == scope["manifest_variants"]
    seen = set()
    for rig in manifest["rigs"].values():
        for entry in [rig["model"], *rig.get("variations", [])]:
            path = ASSETS / entry["file"]
            assert (
                hashlib.sha256(path.read_bytes()).hexdigest()[:16] == entry["hash"]
            ), path
            if path in seen:
                continue
            seen.add(path)
            document, _ = glb(path)
            primitives = [
                p for mesh in document.get("meshes", []) for p in mesh["primitives"]
            ]
            materials = document.get("materials", [])
            assert primitives and materials, path
            has_vertex_colour = any("COLOR_0" in p["attributes"] for p in primitives)
            has_material_colour = any(
                "baseColorTexture" in m.get("pbrMetallicRoughness", {})
                or m.get("pbrMetallicRoughness", {}).get(
                    "baseColorFactor", [1, 1, 1, 1]
                )
                != [1, 1, 1, 1]
                for m in materials
            )
            assert has_vertex_colour or has_material_colour, (
                f"Review lost/default-white model material: {path}"
            )
    assert len(seen) == scope['families'] + scope['manifest_variants'] == 22
