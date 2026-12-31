#!/usr/bin/env python3
"""Compare target-filtered SDK Cargo metadata with reviewed notice evidence.

Pass two actual cargo metadata --locked --offline --format-version 1
--filter-platform x86_64-unknown-linux-gnu JSON results from the GTK/MCP crates.
The metadata contains local paths; keep it outside public source.
"""
import argparse
import importlib.util
import hashlib
import tarfile
import json
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("native_package", Path(__file__).with_name("native-package.py"))
assert SPEC is not None and SPEC.loader is not None
PACKAGE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PACKAGE)


def metadata_closure(path: Path, expected_name: str):
    data = json.loads(path.read_bytes())
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {p["id"]: p for p in data["resolve"]["nodes"]}
    root = data["resolve"]["root"]
    if packages[root]["name"] != expected_name:
        raise ValueError("Wrong SDK package metadata")

    def walk(kinds):
        seen = set()
        todo = [root]
        while todo:
            key = todo.pop()
            if key in seen:
                continue
            seen.add(key)
            todo.extend(dep["pkg"] for dep in nodes[key]["deps"]
                        if any(kind["kind"] in kinds for kind in dep["dep_kinds"]))
        return seen

    normal = walk({None})
    combined = walk({None, "build"})
    entries = {}
    for key in combined:
        p = packages[key]
        if p["source"] is None:
            continue
        identity = (p["name"], p["version"], p["source"])
        if identity in entries:
            raise ValueError("Duplicate registry identity in resolved closure")
        entries[identity] = "normal" if key in normal else "build-only"
    return entries, len(normal), len(combined)


def verify_archives(cache: Path, evidence: dict, payload: dict):
    """Read-only archive replay against exact Cargo.lock pins; no extraction."""
    direct = 0
    for row in evidence["packages"]:
        name = f'{row["package"]}-{row["version"]}'
        folder = name.replace("+", "--build--")
        archive = cache / (name + ".crate")
        if not archive.is_file():
            raise ValueError("Missing offline Cargo archive: " + name)
        with archive.open("rb") as stream:
            checksum = hashlib.file_digest(stream, "sha256").hexdigest()
        if checksum != row["checksum"]:
            raise ValueError("Cargo archive differs from locked checksum: " + name)
        expected = {name + "/" + n["path"]: n for n in row["notice_files"]
                    if n["source"] == "exact Cargo archive"}
        observed = set()
        with tarfile.open(archive, mode="r:gz") as tar:
            for member in tar:
                if member.name not in expected:
                    continue
                notice = expected[member.name]
                if (member.name in observed or not member.isfile()
                        or member.size != notice["bytes"] or member.size > 4 << 20):
                    raise ValueError("Ambiguous/corrupt license archive member: " + member.name)
                stream = tar.extractfile(member)
                if stream is None:
                    raise ValueError("Unreadable license archive member: " + member.name)
                with stream:
                    original = stream.read()
                if original != payload[folder + "/" + notice["path"]]:
                    raise ValueError("Retained notice differs from original: " + member.name)
                observed.add(member.name)
        if observed != set(expected):
            raise ValueError("Missing exact Cargo archive notice: " + name)
        direct += len(observed)
    # The reviewed same-commit Naga notices were omitted from its release
    # archive but are byte-identical in the exact wgpu and wgpu-core siblings.
    rows = {r["package"]+"-"+r["version"]:r for r in evidence["packages"]}
    naga = rows["naga-22.1.0"]
    for notice in naga["notice_files"]:
        if notice["source"] != "exact same-commit upstream wgpu/wgpu-core Cargo archive siblings":
            continue
        rel = notice["path"]
        for sibling in ("wgpu-22.1.0", "wgpu-core-22.1.0"):
            if (rows[sibling]["vcs"]["git"]["sha1"] != naga["vcs"]["git"]["sha1"]
                    or payload[sibling+"/"+rel] != payload["naga-22.1.0/"+rel]):
                raise ValueError("Same-commit Naga sibling notice differs")
    print(f"PASS offline archive replay: {len(evidence['packages'])} exact locked archives; "
          f"{direct} original notice members; same-commit sibling proof")
    print("Other upstream-supplemented notices remain immutable reviewed source/hash evidence; no network fetch.")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("gtk_metadata", type=Path)
    parser.add_argument("mcp_metadata", type=Path)
    parser.add_argument("--crate-cache", type=Path,
                        help="Optionally replay exact cached .crate checksums and retained archive notices")
    args = parser.parse_args()
    payload = PACKAGE.cargo_notice_payload(
        args.source.resolve(), PACKAGE.CARGO_NOTICE_SOURCE, check_locks=True)
    evidence = json.loads(payload["CARGO-LICENSE-INVENTORY.json"])
    for lane, path, name in (("gtk",args.gtk_metadata,"m2m-ui-gtk4"),
                             ("mcp",args.mcp_metadata,"mesh2motion-rust-fork-desktop-mcp")):
        actual, normal, combined = metadata_closure(path,name)
        expected = {(r["package"],r["version"],r["registry"]):r["lanes"][lane]
                    for r in evidence["packages"] if lane in r["lanes"]}
        counts = evidence["source_locks"][lane]
        if (actual != expected or normal != counts["normal_count"]
                or combined != counts["normal_and_build_count"]):
            raise ValueError(f"{lane} target graph differs from exact reviewed closure")
        print(f"{lane}: {len(actual)} registry normal/build releases; "
              f"{normal} normal and {combined} combined nodes including local crates")
    print(f"PASS exact union: {evidence['registry_packages']} registry releases")
    if args.crate_cache is not None:
        verify_archives(args.crate_cache, evidence, payload)


if __name__ == "__main__":
    main()
