"""Independent exact reference facts from two previous real native TS exports.

No generated geometry, no candidate writer code. This script uses the actual
MCP catalog and independently decodes glTF nodes/accessors in prior QA output.
The full C4 mesh is not copied into the candidate crate; only its bone projection
and independent actual animation-channel digest are retained.
"""

import hashlib
import json
import struct
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[3]
REPORTS = PROJECT / "coordination/reports/M2M-MCP/native-quality"


def catalog(log):
    requests = set()
    for line in log.read_text().splitlines():
        row = json.loads(line)
        if (r := row.get("request")) and r.get("params", {}).get(
            "name"
        ) == "skeleton_get_catalog":
            requests.add(r["id"])
        if (r := row.get("response")) and r.get("id") in requests:
            env = r["result"].get("structuredContent") or json.loads(
                r["result"]["content"][0]["text"]
            )
            data = env["data"]
            return data["rig"], [
                {k: b[k] for k in ("id", "display_name", "index", "parent_id")}
                for b in data["bones"]
            ]
    raise RuntimeError("actual catalog unavailable")


def extract(glb, log):
    raw = glb.read_bytes()
    magic, version, length, jlength, jtype = struct.unpack_from("<4sIII4s", raw)
    assert (magic, version, length, jtype) == (b"glTF", 2, len(raw), b"JSON")
    doc = json.loads(raw[20 : 20 + jlength])
    n, tag = struct.unpack_from("<I4s", raw, 20 + jlength)
    binary = raw[28 + jlength :]
    assert tag == b"BIN\0" and n == len(binary)
    rig, bones = catalog(log)
    by_name = {b["display_name"]: b for b in bones}
    nodes = doc["nodes"]
    indices = {
        node["name"]: i for i, node in enumerate(nodes) if node.get("name") in by_name
    }
    assert len(indices) == len(bones)
    parent = {
        child: i for i, node in enumerate(nodes) for child in node.get("children", [])
    }
    snapshot = []
    for b in bones:
        i = indices[b["display_name"]]
        node = nodes[i]
        parent_name = nodes[parent[i]]["name"] if i in parent else None
        parent_id = by_name[parent_name]["id"] if parent_name in by_name else None
        assert parent_id == b["parent_id"]
        # Only actual glTF omitted-property identities; no inferred rest.
        assert "matrix" not in node
        snapshot.append(
            {
                "position": node.get("translation", [0, 0, 0]),
                "quaternion": node.get("rotation", [0, 0, 0, 1]),
                "scale": node.get("scale", [1, 1, 1]),
            }
        )

    def accessor(index):
        a = doc["accessors"][index]
        v = doc["bufferViews"][a["bufferView"]]
        width = {"SCALAR": 1, "VEC3": 3, "VEC4": 4}[a["type"]]
        assert (
            a["componentType"] == 5126
            and v["buffer"] == 0
            and v.get("byteStride", width * 4) == width * 4
        )
        off = v.get("byteOffset", 0) + a.get("byteOffset", 0)
        return binary[off : off + a["count"] * width * 4]

    anim = doc["animations"][0]
    records = []
    all_times = 0
    all_values = 0
    end = 0.0
    for ch in anim["channels"]:
        node = nodes[ch["target"]["node"]]
        sampler = anim["samplers"][ch["sampler"]]
        t = accessor(sampler["input"])
        v = accessor(sampler["output"])
        assert node["name"] in by_name
        all_times += len(t) // 4
        all_values += len(v) // 4
        end = max(end, struct.unpack_from("<f", t, len(t) - 4)[0])
        records.append(
            {
                "bone_id": by_name[node["name"]]["id"],
                "path": ch["target"]["path"],
                "interpolation": sampler.get("interpolation", "LINEAR"),
                "times_sha256": hashlib.sha256(t).hexdigest(),
                "values_sha256": hashlib.sha256(v).hexdigest(),
            }
        )
    return {
        "source_sha256": hashlib.sha256(raw).hexdigest(),
        "rig": rig,
        "bones": bones,
        "snapshot_local": snapshot,
        "name": anim["name"],
        "duration_seconds": end,
        "channels": records,
        "times": all_times,
        "values": all_values,
        "mesh_count": len(doc.get("meshes", [])),
        "skin_count": len(doc.get("skins", [])),
    }


def main():
    for target, glb, log in [
        (
            "actual-004z-reference.json",
            HERE / "actual-004z-skeleton.glb",
            REPORTS / "004Z-native-bind-matrix/native-animation-import.ndjson",
        ),
        (
            "actual-c4-projection-reference.json",
            REPORTS / "private-remix-18ee4be-live-catalog/pair-1.glb",
            REPORTS / "private-remix-18ee4be-live-catalog/native-remix.ndjson",
        ),
    ]:
        data = extract(glb, log)
        (HERE / target).write_text(json.dumps(data, separators=(",", ":")) + "\n")
        print(
            target,
            data["source_sha256"],
            len(data["bones"]),
            len(data["channels"]),
            data["times"],
            data["values"],
        )


if __name__ == "__main__":
    main()
