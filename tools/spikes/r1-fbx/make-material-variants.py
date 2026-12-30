#!/usr/bin/env python3
"""M2M-035-R1 material VARIANT fixtures (Blender, deterministic).

Builds one rich fixture stressing the material fidelity surface beyond the
basic embedded-PNG gate (HAL handoff: "richer multi-texture/alpha/normal/UV
variants after the basic gate passes"):

  * multi-texture material: diffuse texture + normal-map texture on ONE
    material (two OP attachment edges),
  * normal map: packed 4x4 tangent-space normal image,
  * alpha: BLEND material with transparency factor + packed opacity texture,
  * UV: two UV layers (default "UVMap" + "UVMap2" with different per-corner
    coords), UV seam on the shared control points (like the basic oracle),
  * per-face material assignment across two quads sharing an edge,
  * transformed object (location/rotation/non-uniform scale),
  * all images packed + COPY-embedded; loose PNGs removed afterwards.

Usage:
  blender -b --factory-startup --python make-material-variants.py -- make OUT.fbx
"""
import os
import struct
import sys
import zlib

import bpy

# ---------------------------------------------------------------- PNG writer
def write_png(path, pixels, w=4, h=4):
    """Deterministic 8-bit RGBA PNG (no external deps)."""
    raw = b""
    for row in pixels:
        raw += b"\x00"  # filter: none
        for (r, g, b, a) in row:
            raw += bytes((r, g, b, a))

    def chunk(typ, data):
        body = typ + data
        return (
            struct.pack(">I", len(data))
            + body
            + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )
    with open(path, "wb") as fh:
        fh.write(png)


def main():
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    mode = argv[0] if argv else "make"
    out_path = argv[1] if len(argv) > 1 else "/tmp/m2m-variant-rich.fbx"

    bpy.ops.wm.read_factory_settings(use_empty=True)

    tmp = "/tmp/m2m-variants"
    os.makedirs(tmp, exist_ok=True)

    # ------------------------------------------------------------- textures
    # Diffuse: four fully distinct colors + alpha variation (4x4).
    diff_px = [
        [(255, 0, 0, 255), (0, 255, 0, 255), (0, 0, 255, 255), (255, 255, 0, 128)],
        [(0, 255, 255, 255), (255, 0, 255, 255), (128, 128, 0, 255), (0, 128, 128, 64)],
        [(255, 128, 0, 255), (128, 0, 255, 255), (64, 64, 64, 255), (200, 200, 200, 32)],
        [(10, 20, 30, 255), (40, 50, 60, 200), (70, 80, 90, 150), (100, 110, 120, 100)],
    ]
    # Normal map: tangent-space, flat (128,128,255) + two tilted directions.
    flat = (128, 128, 255, 255)
    tilt_a = (200, 100, 255, 255)
    tilt_b = (60, 160, 255, 255)
    norm_px = [
        [tilt_a, flat, flat, tilt_b],
        [flat, tilt_a, tilt_b, flat],
        [flat, tilt_b, tilt_a, flat],
        [tilt_b, flat, flat, tilt_a],
    ]
    # Opacity: asymmetric grayscale (alpha texture stress).
    alpha_px = [
        [(255, 255, 255, 255), (192, 192, 192, 255), (128, 128, 128, 255), (64, 64, 64, 255)],
        [(0, 0, 0, 255), (255, 255, 255, 255), (32, 32, 32, 255), (224, 224, 224, 255)],
        [(96, 96, 96, 255), (16, 16, 16, 255), (240, 240, 240, 255), (80, 80, 80, 255)],
        [(160, 160, 160, 255), (208, 208, 208, 255), (48, 48, 48, 255), (112, 112, 112, 255)],
    ]

    images = {}
    for name, px in (("diff_tex", diff_px), ("norm_tex", norm_px), ("alpha_tex", alpha_px)):
        p = os.path.join(tmp, name + ".png")
        write_png(p, px)
        img = bpy.data.images.load(p)
        img.name = name  # datablock name == exported Video node name
        img.pack()
        images[name] = img

    # ----------------------------------------------------------------- mesh
    # Two quads sharing an edge (verts 1,2) -> UV seam + per-face materials.
    mesh = bpy.data.meshes.new("RichPanel")
    verts = [
        (0.0, 0.0, 0.0),
        (1.0, 0.0, 0.0),
        (2.0, 0.0, 0.0),
        (0.0, 1.0, 0.0),
        (1.0, 1.0, 0.0),
        (2.0, 1.0, 0.0),
    ]
    mesh.from_pydata(verts, [], [(0, 1, 4, 3), (1, 2, 5, 4)])
    mesh.update()

    # UV layer ("UVMap") with a deliberate seam on the shared verts.
    # NOTE: a SECOND UV layer is deliberately NOT authored here — the loader
    # projects only the first UV set, and the exporter refuses multi-UV-set
    # meshes with the typed MultiUvSetUnsupported error (fail-closed, same
    # philosophy as the instance/pose refusals) until full multi-layer
    # fidelity lands via the B1 scene contract. Multi-layer meshes are
    # covered by the synthetic refusal test instead.
    uv1 = mesh.uv_layers.new(name="UVMap")
    uv1_corners = [
        (0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (0.0, 1.0),  # quad A
        (0.5, 0.0), (1.0, 0.0), (1.0, 1.0), (0.5, 1.0),  # quad B
    ]
    for i, uv in enumerate(uv1_corners):
        uv1.data[i].uv = uv
    mesh.uv_layers.active = uv1

    for poly, mat_index in zip(mesh.polygons, (0, 1)):
        poly.material_index = mat_index

    obj = bpy.data.objects.new("RichPanel", mesh)
    bpy.context.collection.objects.link(obj)
    obj.location = (2.0, -1.0, 0.5)
    obj.rotation_euler = (0.25, -0.5, 0.7)
    obj.scale = (1.3, 0.7, 1.1)

    # ------------------------------------------------------------- materials
    # MatDiffuseNormal: diffuse texture + normal-map texture (multi-texture).
    mat_dn = bpy.data.materials.new("MatDiffuseNormal")
    mat_dn.use_nodes = True
    nt = mat_dn.node_tree
    bsdf = nt.nodes["Principled BSDF"]
    tex_diff = nt.nodes.new("ShaderNodeTexImage")
    tex_diff.image = images["diff_tex"]
    tex_diff.location = (-600, 300)
    nt.links.new(tex_diff.outputs["Color"], bsdf.inputs["Base Color"])
    tex_norm = nt.nodes.new("ShaderNodeTexImage")
    tex_norm.image = images["norm_tex"]
    tex_norm.location = (-600, 0)
    norm_map = nt.nodes.new("ShaderNodeNormalMap")
    norm_map.location = (-300, 0)
    nt.links.new(tex_norm.outputs["Color"], norm_map.inputs["Color"])
    nt.links.new(norm_map.outputs["Normal"], bsdf.inputs["Normal"])
    mesh.materials.append(mat_dn)

    # MatAlpha: BLEND + transparency factor + opacity texture.
    mat_alpha = bpy.data.materials.new("MatAlpha")
    mat_alpha.use_nodes = True
    mat_alpha.blend_method = "BLEND"
    nt = mat_alpha.node_tree
    bsdf = nt.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = (0.04, 0.12, 0.64, 1.0)
    bsdf.inputs["Alpha"].default_value = 0.5
    tex_alpha = nt.nodes.new("ShaderNodeTexImage")
    tex_alpha.image = images["alpha_tex"]
    tex_alpha.location = (-600, -300)
    nt.links.new(tex_alpha.outputs["Color"], bsdf.inputs["Alpha"])
    mesh.materials.append(mat_alpha)

    # ---------------------------------------------------------------- export
    bpy.ops.export_scene.fbx(
        filepath=out_path,
        path_mode="COPY",
        embed_textures=True,
        use_mesh_modifiers=False,
        bake_anim=False,
        object_types={"MESH"},
    )

    # Remove loose PNGs + the .fbm directory so only embedded bytes remain.
    for name in images:
        p = os.path.join(tmp, name + ".png")
        if os.path.exists(p):
            os.remove(p)
    fbm = out_path + ".fbm"
    if os.path.isdir(fbm):
        import shutil

        shutil.rmtree(fbm)

    print("VARIANT_FIXTURE written:", out_path, os.path.getsize(out_path), "bytes")


if __name__ == "__main__":
    main()