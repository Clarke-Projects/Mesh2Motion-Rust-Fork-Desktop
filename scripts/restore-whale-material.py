#!/usr/bin/env python3
"""Restore the authenticated original whale palette without re-exporting its rig."""

import argparse
import hashlib
import json
import struct
from pathlib import Path
from typing import Any

ORIGINAL_SHA = "968a63ead6ae92c9f8c4453b95e34144596c2404b8d2bb024747df94ab76a9d4"
PALETTE_SHA = "76815d927cb7edebd8833aecf42dd24c3efeefe19116ce45e5840f23178c7daf"
ORIGINAL_BIN_SHA = "d0646607d9f8a52572dc7f3ae58efc65eea61771f349c595373a1f1da4411fbd"


def unpack_glb(raw: bytes) -> tuple[dict[str, Any], bytes]:
    magic, version, extent, json_size, json_type = struct.unpack_from("<5I", raw)
    if (magic, version, extent, json_type) != (0x46546C67, 2, len(raw), 0x4E4F534A):
        raise ValueError("Invalid GLB header")
    size, bin_type = struct.unpack_from("<2I", raw, 20 + json_size)
    binary = raw[28 + json_size :]
    if bin_type != 0x004E4942 or size != len(binary):
        raise ValueError("Invalid GLB binary extent")
    return json.loads(raw[20 : 20 + json_size]), binary


def restore(original: bytes, palette: bytes) -> bytes:
    if hashlib.sha256(original).hexdigest() != ORIGINAL_SHA:
        raise ValueError("Unexpected original whale asset")
    if hashlib.sha256(palette).hexdigest() != PALETTE_SHA:
        raise ValueError("Unexpected authored whale palette")
    document, binary = unpack_glb(original)
    if hashlib.sha256(binary).hexdigest() != ORIGINAL_BIN_SHA:
        raise ValueError("Unexpected whale geometry/skin extent")
    if any(key in document for key in ("images", "textures", "samplers")):
        raise ValueError("Original material is not the expected textureless asset")
    if document["materials"] != [
        {"name": "WhaleMaterial", "doubleSided": True, "pbrMetallicRoughness": {}}
    ]:
        raise ValueError("Unexpected original whale material")
    if document["buffers"] != [{"byteLength": len(binary)}] or len(binary) % 4:
        raise ValueError("Unexpected original whale buffer layout")
    image_view = len(document["bufferViews"])
    document["bufferViews"].append(
        {"buffer": 0, "byteOffset": len(binary), "byteLength": len(palette)}
    )
    document["images"] = [
        {"bufferView": image_view, "mimeType": "image/png", "name": "color-palette"}
    ]
    document["textures"] = [{"sampler": 0, "source": 0}]
    document["samplers"] = [{"magFilter": 9729, "minFilter": 9987}]
    document["materials"][0]["pbrMetallicRoughness"] = {
        "baseColorTexture": {"index": 0},
        "metallicFactor": 0,
        "roughnessFactor": 0.5,
    }
    repaired_binary = binary + palette
    document["buffers"][0]["byteLength"] = len(repaired_binary)
    json_bytes = json.dumps(
        document, separators=(",", ":"), ensure_ascii=False
    ).encode()
    json_bytes += b" " * (-len(json_bytes) % 4)
    repaired_binary += b"\x00" * (-len(repaired_binary) % 4)
    return (
        struct.pack(
            "<5I",
            0x46546C67,
            2,
            28 + len(json_bytes) + len(repaired_binary),
            len(json_bytes),
            0x4E4F534A,
        )
        + json_bytes
        + struct.pack("<2I", len(repaired_binary), 0x004E4942)
        + repaired_binary
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("original", type=Path)
    parser.add_argument("palette", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    repaired = restore(args.original.read_bytes(), args.palette.read_bytes())
    with args.output.open("xb") as stream:
        stream.write(repaired)
    print(hashlib.sha256(repaired).hexdigest())


if __name__ == "__main__":
    main()
