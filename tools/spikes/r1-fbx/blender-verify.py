# M2M-035-R1-FIXES — Blender re-verification: import golden vs Rust round-trip
# export and compare the semantics Blender derives (fps, bones, mesh, first
# vertex). Both files go through the SAME import path, so values are directly
# comparable regardless of Blender's internal unit handling.
import bpy
import json
import sys


def dump(path):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=path)
    out = {
        "fps": bpy.context.scene.render.fps,
        "frame_range": [
            bpy.context.scene.frame_start,
            bpy.context.scene.frame_end,
        ],
        "objects": len(bpy.data.objects),
        "armatures": 0,
        "bones": 0,
        "meshes": {},
        "hips": None,
        "actions": len(bpy.data.actions),
    }
    for obj in bpy.data.objects:
        if obj.type == "ARMATURE":
            out["armatures"] += 1
            out["bones"] = len(obj.data.bones)
            for bone in obj.data.bones:
                if "Hips" in bone.name or "HeadTop_End" in bone.name:
                    t = bone.matrix_local.to_translation()
                    key = "hips" if "Hips" in bone.name else "headtop_end"
                    out[key] = [round(t.x, 4), round(t.y, 4), round(t.z, 4)]
        elif obj.type == "MESH":
            mesh = obj.data
            entry = {"verts": len(mesh.vertices)}
            if len(mesh.vertices) > 0:
                co = mesh.vertices[0].co
                entry["v0"] = [round(co.x, 4), round(co.y, 4), round(co.z, 4)]
            out["meshes"][obj.name] = entry
    return out


paths = sys.argv[sys.argv.index("--") + 1 :]
result = {}
for p in paths:
    result[p] = dump(p)
print("BLENDER_VERIFY_JSON " + json.dumps(result, indent=1))