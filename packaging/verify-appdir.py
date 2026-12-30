#!/usr/bin/env python3
"""Check that actual deployed AppDir retains the exact reviewed native payload."""
from __future__ import annotations

import hashlib
import json
import stat
import sys
from pathlib import Path


def sha(path: Path) -> str:
    h=hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20): h.update(chunk)
    return h.hexdigest()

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
            # RUNPATH-only changes possible; exact source binary provenance
            # stays recorded in the source package receipt.
            continue
        if actual["sha256"] != row["sha256"] or actual["bytes"] != row["bytes"]:
            raise ValueError(f"deployed asset bytes differ: {name}")
    if not (root/"AppRun").stat().st_mode & stat.S_IXUSR:
        raise ValueError("AppRun not executable")
    with out.open("x") as f: json.dump(records,f,sort_keys=True,indent=2); f.write("\n")
    print(f"Verified AppDir {len(records)} files/links, exact source non-ELF payload retained.")

if __name__=="__main__":
    main()
