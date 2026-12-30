# Mesh2Motion (Rust Fork Desktop) — technical handbook

Version 1.0, 29 December 2026. A user and developer reference for the Rust
fork. The handbook covers the 60 topics in the
[documentation inventory](../architecture/DOCUMENTATION-INVENTORY.md).
It does not change application behavior.

## Which build does this describe?

| Designation | Revision | Meaning |
|---|---|---|
| Installed behavior reference | 137b69788a8b4a7e34a8b4a8a3051d2497110e97f4256 | Historical installed 0.1.10 behavior used as the parity oracle; not proof of GTK behavior |
| Owner inspection preview | ab0bdd1160856ea1e6bc879bfd19622bd6063585 | Tested native preview, separate from installed release |
| Native GUI and mapping candidate | 22b5b30c0e7a3873e91d7198129999eac017b6b6 | Primary source baseline for this handbook; new re-rig and chain suggestions not in the older preview |
| Specialist FBX lane | b61ebffa1704fa10a8b0129893da0162d407bb2e | Separate specialist work; outstanding gate, not a fully certified FBX specification |
| Native physics candidate | 445eb11a0a5f68b4da40ed79fa50948a10af5a33 | Isolated fully coupled typed cloth/tet runtime with verified reference trajectories; no normal app/GUI wiring |
| Private native rod timestep | 595204d8a8972fae85231f1308d6506f894a7b5d | Blood 7939/7947: pinned straight and alternate intrinsic-curved-rest strict rod timestep, actual 27 reviewed particles/21 bends with no rest/held drift and deterministic replay; historical standalone particle gate, no normal app/biological/strand collision claim |
| Reviewed three-branch physical swim/export | eec3975d67735f0c5c0fd346e41f3741d206a0f8 | Blood 8011/8016: 81 actual native GPU frame samples, 27 manually reviewed branch particles, 60-joint GLB pose export and frozen native playback; no automatic discovery or normal physics editing; independent 8030 audit rejects production material/strain and body/branch collision quality |
| Reviewed-branch animation witness | 9496084f3f7cd5a24c4e26e30ba1e7e68f4afb1c | Blood 7823: one explicitly reviewed native weighted custom rig and authored animation round-trip verified; not whole geometry inference |
| Single-branch GTK/MCP host | 12ade399dac956332de94ae7f2e484c3926ef2b1 | Source-qualified review transaction and actual native single-branch preview; distinct from the installed application |
| Ordered multi-branch source candidate | 33f9d098820ffe046961bc0b625deea43a939de9 | Same native authority with atomic reviewed disjoint intents; strict GTK and MCP passed (partial receipt 7858); actual test compilation interrupted twice by resource-pressure guard; no full source or live batch/export gate claim |
| Actual detached anatomy inventory and frozen supplier proof | c8820c3afd0b010c0233d3d70eca1a8df0851f92 | Blood 8097: eight actual source components, one reviewed spherical pivot, 68 centers/65 entire segments across both exact decoded sources; no anatomical semantics or skin approval |
| Actual generated lamina/slender review | 1a137caf85389879c8d58f7399c3ff14652fd8e4 | Blood 8117: two five-station pectoral and two nine-station slender paths at three root scales each, fragmented-root refusal, exact BVH and donor tests; candidate geometry only, not automatic accepted weighting |
| Actual bounded candidate-resolution orchestration | 969175c61800929d41c5b5f8837abaf433df917b | Blood 8123: explicit proximity support and 5→9→17 plan, front fins qualify at 5, curved paths refine to 9, fragmented root terminal refusal, full actual source/debug review passed; normal UI and accepted weighting separate |
| Combined UX candidate | 4e3f159b54bed23c6580ddeb9601c254e33a733c | Current integrated source checkpoint; actual candidate gate remains pending |
| Canonical repository at documentation start | 208afb75812208100d49296117a6d75597b6a37a | Inventory commit; active candidate branches may have newer code |

**Read the revision displayed by your actual app.** Candidate features may
not exist in the installed application. In this handbook, *verified* means a
specific test passed on a specific source/build; *candidate* means a
development route or partial feature; *planned/research* means not a shipped
capability. No page asserts universal support on the basis of an isolated
kernel. The older [architecture atlas](../architecture/README.md) remains
useful for understanding the Tauri/Three.js baseline.

## Contents

1. [User guide and Industrial Workshop GUI](USER-GUIDE.md) — GUI-01–10.
2. [System architecture and native renderer](SYSTEM-ARCHITECTURE.md) — SYS-01–09.
3. [File formats, interoperability and error contracts](INTERCHANGE.md) — IO-01–09.
4. [Rigging, skin weights, retargeting and animation](RIGGING-ANIMATION.md) — RIG-01–09.
5. [Underlying mathematics and degrees of freedom](MATHEMATICS.md) — MATH-01–08.
6. [Secondary chains, cloth, soft-body and GPU physics](DEFORMABLE-PHYSICS.md) — PHY-01–08.
7. [MCP, development, verification and deployment](DEVELOPMENT.md) — DEV-01–07.

Source references are relative to the repository root or the named crate
within crates. To inspect candidate-only code, use Git at the exact
revision above or the appropriate Blood worktree; do not assume the main
checkout has been promoted. The evidence numbers are immutable Blood event
references from the development ledger, not public application features.
The ledger remains separate from the application. See [development](DEVELOPMENT.md)
for how to reproduce and extend the record.

## First choices

- **Unrigged model?** Use Your Model.
- **Already rigged model with weights or authored clips?** Use Your Rigged
  Model. Preserve the existing rig unless you intentionally choose a new copy.
- **Combine or edit animations?** Remix combines clips; New Animation edits an
  animation document.
- **Want additional whiskers, fins or other branches?** See the reviewed custom
  branch workflow in the user guide and RIG-02. It requires explicit reviewed
  geometry evidence; automatic anatomical discovery and default dynamic
  motion are not provided. Cloth/soft-body/secondary-motion solver evidence
  is separate; read the physics reference before assuming GUI availability.
- **Export?** Choose the required format and contents, then verify the result
  in the target application. A successful preview is not an export test.

Documentation diagrams are explanatory, not screenshots or test evidence.
The GUI walkthroughs cite actual physical interaction results; visual parity,
advanced geometry and simulation limitations are stated where appropriate.
