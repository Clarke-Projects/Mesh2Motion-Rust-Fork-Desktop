"""Permanent checks for archived CI bytes and current checkout integrity.

Historical launcher and Tauri manifest tests are retained separately in
archived source evidence; they are not current native regression entry points.
"""

import hashlib
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def test_public_source_has_no_active_github_workflows():
    # Until a separately qualified native CI is introduced, no workflow may
    # run on pushes, pull requests, tags, schedules or manual dispatch.
    active = ROOT / ".github/workflows"
    assert not [
        path
        for path in active.glob("*")
        if path.suffix.casefold() in {".yml", ".yaml"}
    ]


def test_archived_legacy_ci_preserves_exact_source_bytes():
    expected = {
        "native-wgpu-check.yml": (
            "61bd6625b5227857b81040835e12f97c25cfd75c946ced585962d6222c661702"
        ),
        "release.yml": (
            "c6dcf373f6bcaeca4cb3fbfe5e3a9a69deea8266191812409976c7dc3d446fdb"
        ),
    }
    for name, digest in expected.items():
        path = ROOT / "docs/legacy-ci" / name
        assert hashlib.sha256(path.read_bytes()).hexdigest() == digest


def test_frozen_text_and_source_provenance_survive_autocrlf_checkout(tmp_path):
    paths = [
        line.split()[0].lstrip("/")
        for line in (ROOT / ".gitattributes").read_text().splitlines()
        if line and not line.startswith("#")
    ]
    assert "crates/m2m-scene/tests/fixtures/skeleton-finalization-trs.txt" in paths
    assert len(paths) >= 38
    # A standalone local source snapshot deliberately has no .git/index.
    # Preserve the exact historic bytes via the initial copy manifest instead;
    # Git checkouts still execute the actual autocrlf checkout-index assertion.
    if not (ROOT / ".git").exists():
        manifest_path = ROOT / "LOCAL-SOURCE-MANIFEST.json"
        assert manifest_path.is_file(), (
            "Use a real indexed public checkout for autocrlf verification, "
            "or an explicit local source snapshot with its matching manifest"
        )
        manifest = json.loads(manifest_path.read_text())
        assert manifest["schema"] == "m2m-local-native-source-manifest/v1"
        rows = manifest["files"]
        pinned = {row["path"]: row for row in rows}
        assert len(pinned) == len(rows), "duplicate source manifest path"
        for file in paths:
            path = ROOT / file
            assert path.is_file() and not path.is_symlink(), file
            source = path.read_bytes()
            assert len(source) == pinned[file]["bytes"], file
            assert hashlib.sha256(source).hexdigest() == pinned[file]["sha256"], file
        return
    destination = tmp_path / "windows-style-checkout"
    destination.mkdir()
    subprocess.run(
        [
            "git",
            "-c",
            "core.autocrlf=true",
            "checkout-index",
            f"--prefix={destination}/",
            "--",
            *paths,
        ],
        cwd=ROOT,
        check=True,
        timeout=30,
    )
    for file in paths:
        assert (destination / file).read_bytes() == (ROOT / file).read_bytes(), file


# The private-specific historical live runner and its dedicated isolation test
# are held together outside this public snapshot. The public native GTK/MCP
# launcher qualification is not replaced by the generic checks above.
# See docs/legacy-ci/PRIVATE-LIVE-QA-BOUNDARY.md.
