"""Independent Blender import and evaluated-pose parity for actual 004Z GLB.

Run background only with disposable HOME/XDG directories. A skeleton-only
GLB contains no skin, so this intentionally compares whatever actual object
hierarchy Blender constructs rather than asserting it creates an Armature.
"""

import json
import math
import sys
from pathlib import Path

import bpy


def import_readback(path):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.fps = 24
    scene.render.fps_base = 1.0
    result = bpy.ops.import_scene.gltf(filepath=str(path))
    assert result == {"FINISHED"}
    objects = sorted(scene.objects, key=lambda obj: obj.name)
    names = [obj.name for obj in objects]
    assert len(set(names)) == len(names)
    hierarchy = {
        obj.name: {
            "type": obj.type,
            "parent": obj.parent.name if obj.parent is not None else None,
            "rotation_mode": obj.rotation_mode,
        }
        for obj in objects
    }
    actions = sorted(
        (action.name, float(action.frame_range[0]), float(action.frame_range[1]))
        for action in bpy.data.actions
    )
    assert actions
    first = min(a[1] for a in actions)
    last = max(a[2] for a in actions)
    assert last >= first
    poses = []
    for i in range(13):
        frame = first + (last - first) * i / 12
        base = math.floor(frame)
        scene.frame_set(base, subframe=frame - base)
        depsgraph = bpy.context.evaluated_depsgraph_get()
        pose = {}
        for obj in objects:
            evaluated = obj.evaluated_get(depsgraph)
            pose[obj.name] = [float(v) for row in evaluated.matrix_world for v in row]
        poses.append(pose)
    return hierarchy, actions, poses


def main():
    args = sys.argv[sys.argv.index("--") + 1 :]
    assert len(args) == 2
    original, candidate = [Path(p).resolve(strict=True) for p in args]
    base_hierarchy, base_actions, base_poses = import_readback(original)
    actual_hierarchy, actual_actions, actual_poses = import_readback(candidate)
    assert actual_hierarchy == base_hierarchy
    # Action names may include import-generated node names but both files use
    # exact default source names. Compare actual action contracts directly.
    assert actual_actions == base_actions
    max_error = 0.0
    compared = 0
    for a, b in zip(base_poses, actual_poses, strict=True):
        assert a.keys() == b.keys()
        for name in a:
            for x, y in zip(a[name], b[name], strict=True):
                assert math.isfinite(x) and math.isfinite(y)
                max_error = max(max_error, abs(x - y))
                compared += 1
    assert max_error <= 1e-6, max_error
    print(
        "M2M_BLENDER_READBACK_PASS "
        + json.dumps(
            {
                "blender_version": bpy.app.version_string,
                "objects": len(actual_hierarchy),
                "object_types": sorted({v["type"] for v in actual_hierarchy.values()}),
                "actions": len(actual_actions),
                "world_matrix_components": compared,
                "max_error": max_error,
            }
        )
    )


if __name__ == "__main__":
    main()
