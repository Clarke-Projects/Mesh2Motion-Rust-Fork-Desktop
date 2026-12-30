#!/usr/bin/env python3
"""Check that actual deployed AppDir retains the exact reviewed native payload."""
from __future__ import annotations

import hashlib
import json
import stat
import struct
import sys
from pathlib import Path


def sha(path: Path) -> str:
    h=hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20): h.update(chunk)
    return h.hexdigest()

def native_elf_sections(path: Path) -> dict[str, str]:
    """Hash code/data/unwind sections unchanged by the verified RUNPATH rewrite."""
    data = path.read_bytes()
    if data[:6] != b"\x7fELF\x02\x01" or len(data) < 64:
        raise ValueError(f"expected ELF64 little-endian native executable: {path.name}")
    offset = struct.unpack_from("<Q", data, 40)[0]
    size, count, string_index = struct.unpack_from("<HHH", data, 58)
    if size != 64 or not 0 < count <= 4096 or string_index >= count or offset + size * count > len(data):
        raise ValueError(f"invalid ELF section inventory: {path.name}")
    rows = [struct.unpack_from("<IIQQQQIIQQ", data, offset + i * size) for i in range(count)]
    table = rows[string_index]
    if table[4] + table[5] > len(data):
        raise ValueError("invalid ELF section names")
    strings = data[table[4]:table[4] + table[5]]
    result: dict[str, str] = {}
    for row in rows:
        end = strings.find(b"\0", row[0])
        if end < row[0]:
            raise ValueError("invalid ELF section label")
        name = strings[row[0]:end].decode("ascii")
        if name in {".text", ".rodata", ".data", ".eh_frame", ".gcc_except_table"}:
            if name in result or row[4] + row[5] > len(data):
                raise ValueError("duplicate or truncated ELF code/data section")
            result[name] = hashlib.sha256(data[row[4]:row[4] + row[5]]).hexdigest()
    if not {".text", ".rodata", ".data"} <= result.keys():
        raise ValueError("missing expected native ELF code/data sections")
    return result


def main() -> None:
    root, manifest, out=map(Path,sys.argv[1:])
    root=root.resolve(strict=True)
    records={}
    for p in sorted(root.rglob("*")):
        name=p.relative_to(root).as_posix()
        mode=p.lstat().st_mode
        if mode & (stat.S_ISUID | stat.S_ISGID):
            raise ValueError(f"privileged payload: {name}")
        if p.is_symlink():
            link=p.readlink()
            if link.is_absolute() or not p.resolve(strict=True).is_relative_to(root):
                raise ValueError(f"external AppDir symlink: {name}")
            records[name]={"link":str(link)}
        elif p.is_file():
            if not stat.S_ISREG(mode):
                raise ValueError(f"nonregular file: {name}")
            records[name]={"sha256":sha(p),"bytes":p.stat().st_size,"mode":stat.S_IMODE(mode)}
        if any(s in name.casefold() for s in ("webkit2gtk","javascriptcoregtk")):
            raise ValueError(f"forbidden payload: {name}")
    expected=json.loads(manifest.read_text())
    expected_assets = {f"usr/{name}" for name in expected["files"]
                       if name.startswith("share/mesh2motion/")}
    actual_assets = {name for name in records if name.startswith("usr/share/mesh2motion/")}
    actual_assets.discard("usr/share/mesh2motion/source-package-manifest.json")
    if actual_assets != expected_assets:
        raise ValueError("unexpected runtime asset path in AppDir")
    for name,row in expected["files"].items():
        actual=records["usr/"+name]
        if name.startswith("bin/"):
            # RUNPATH-only changes possible; the main and sidecar must
            # still be regular executable native ELFs, never launcher text.
            binary = root / "usr" / name
            if binary.is_symlink() or binary.read_bytes()[:4] != b"\x7fELF" or not binary.stat().st_mode & stat.S_IXUSR:
                raise ValueError(f"native ELF replaced: {name}")
            original = manifest.parent / name
            if sha(original) != row["sha256"] or native_elf_sections(original) != native_elf_sections(binary):
                raise ValueError(f"native ELF source code/data section changed: {name}")
            continue
        if actual["sha256"] != row["sha256"] or actual["bytes"] != row["bytes"]:
            raise ValueError(f"deployed asset bytes differ: {name}")
    if not (root/"AppRun").stat().st_mode & stat.S_IXUSR:
        raise ValueError("AppRun not executable")
    with out.open("x") as f: json.dump(records,f,sort_keys=True,indent=2); f.write("\n")
    print(f"Verified AppDir {len(records)} files/links, exact source non-ELF payload retained.")

if __name__=="__main__":
    main()
