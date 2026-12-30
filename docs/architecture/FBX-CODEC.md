# FBX import/export architecture — live desktop and Rust migration

[Architecture atlas](README.md) · [QA, deployment and migration gates](QA-AND-MIGRATION.md)

**Status (2026-12-26 00:58 CET, Rust codec commit `ea42d3b`):** the product's current Create, Explore/custom-animation and Retarget FBX workflows still use existing TypeScript/Three.js paths. Independent strict binary structure/LayeredTexture array correction now integrated atop Hermes `e296d50`: 86 Rust tests, 25 bounded malformed full files refused, 12 positive outputs byte-identical to Blender-qualified baseline, eight public DTO validation controls. Fresh independent `21d7db4`/`cdff09c` demonstrated authored TransformAssociateModel and ambiguous extra Model→Cluster association can be silently lost, with actual Blender deformation changes; exact preservation and typed unsupported link/frame handling must pass before activation. Private four-fixture scene projection `5127d65` and isolated single checked traversal candidate `bc05e55` (89 tests) retain source identities/matrices/connection provenance without a second permissive raw walker; explicitly not editor-qualified. Refer to [strict structure report](../../coordination/reports/M2M-035-r1-fbx/strict-structure-ea42d3b/STRICT_STRUCTURE_HANDOFF.md), [associate model numerical proof](../../coordination/reports/M2M-035-r1-fbx/INDEPENDENT_ASSOCIATE_MODEL_QUALIFICATION.md) and [single-acquisition candidate](../../coordination/reports/M2M-035-r1-fbx/EDITOR_SINGLE_ACQUISITION_EA42D3B.md).

## Runtime and migration paths

```mermaid
flowchart TD
  A[Owner opens FBX file in Create / Retarget / custom animation] --> B[TypeScript input workflow]
  B --> C[FBXLoader.ts: load / parse]
  C --> D{Binary or ASCII}
  D --> E[BinaryReader + BinaryParser]
  D --> F[TextParser]
  E --> G[FBXTree / fbxGlobals]
  F --> G
  G --> H[FBXTreeParser: connections, images, textures, materials, deformers]
  H --> I[GeometryParser: positions, polygon corners, UVs, normals, weights]
  H --> J[Scene nodes + skeleton bind pose + AnimationParser]
  I --> K[Three.js Group / Scene]
  J --> K
  K --> L[Current editor / animation / retarget ownership]
  L --> M[StepExportToFile / StepExportRetargetedAnimations]
  M --> N[Export settings + texture compatibility service]
  N --> O[FBXExporter parseAsync: JS library]
  O --> P[Current desktop FBX artifact]

  Q[Standalone FBX bytes in test/CLI] --> R[fbx-rs 0.1.4 semantic loader]
  Q --> S[raw_settings.rs metadata / Video + sampler scan]
  R --> T[lib.rs Scene: bones / mesh / ancestor / bind / animation / material]
  S --> T
  T --> U[export.rs from_loader_scene]
  U --> V[validate_scene: typed support/consistency refusals]
  V --> W[FBX 7400 NodeWriter + Objects / Connections / Definitions]
  W --> X[Independent Blender / raw parser / legacy application diff]
  X -. qualified seam, not yet live .-> Y[Future m2m-scene interchange adapter]
```

The dashed arrow is planned: the new [canonical Rust scene domain](../../coordination/plans/M2M-035-B1-scene-contract.md) must become a shared validated model rather than a second mutable application state. Neither the currently staged native renderer nor the CPU GLB decoder extraction activates native FBX import. The live webview/editor remains authoritative while the Rust modules qualify; renderer and MCP must consume the same future owner state, not independent codec copies.

## Live TypeScript paths (current behavior)

| Responsibility | Actual source / entry point |
|---|---|
| Create model input | [`StepLoadModel.ts`](../../mesh2motion-app/src/lib/processes/load-model/StepLoadModel.ts), `load_fbx_file` invokes [`CustomFBXLoader.loadFBX`](../../mesh2motion-app/src/lib/processes/load-model/CustomFBXLoader.ts); wraps the returned Group into a Three.js Scene then `process_loaded_scene`. Loader manager detects missing external images and existing UI can substitute basic material. |
| Existing animation FBX input | [`AnimationLoader.ts`](../../mesh2motion-app/src/lib/processes/animations-listing/AnimationLoader.ts), custom animation `load` path calls local FBXLoader and reads `fbx.animations`. Managed MCP custom import has separately verified GLB exact-bind policy; do not infer generic managed FBX support from GUI support. |
| Actual file decoding | [`FBXLoader.ts`](../../mesh2motion-app/src/lib/io/FBXLoader.ts) `load/parse` invokes [`BinaryParser`](../../mesh2motion-app/src/lib/io/fbx/BinaryParser.ts) + [`BinaryReader`](../../mesh2motion-app/src/lib/io/fbx/BinaryReader.ts), or [`TextParser`](../../mesh2motion-app/src/lib/io/fbx/TextParser.ts) for ASCII (version checked). Structured tree and shared loader context live in [`FBXTree`](../../mesh2motion-app/src/lib/io/fbx/FBXTree.ts), [`FBXNodes`](../../mesh2motion-app/src/lib/io/fbx/FBXNodes.ts), [`fbx-globals`](../../mesh2motion-app/src/lib/io/fbx/fbx-globals.ts). |
| Semantic construction | [`FBXTreeParser.ts`](../../mesh2motion-app/src/lib/io/fbx/FBXTreeParser.ts) `parse` builds connection map, parses images/texture/material/deformers, invokes [`GeometryParser`](../../mesh2motion-app/src/lib/io/fbx/GeometryParser.ts), then builds scene hierarchy, binds bones and animations. [`AnimationParser`](../../mesh2motion-app/src/lib/io/fbx/AnimationParser.ts) handles curve/stack conversion; [`fbx-utils`](../../mesh2motion-app/src/lib/io/fbx/fbx-utils.ts) converts transform/Euler/time and layer mappings. |
| Actual export | [`StepExportToFile.ts`](../../mesh2motion-app/src/lib/processes/export-to-file/StepExportToFile.ts) and [`StepExportRetargetedAnimations.ts`](../../mesh2motion-app/src/retarget/steps/StepExportRetargetedAnimations.ts), `export_fbx` assigns exported clips and calls `@comfyorg/fbx-exporter-three` `FBXExporter.parseAsync` against a prepared Three.js Scene. [`FbxTextureCompatibilityService`](../../mesh2motion-app/src/lib/processes/export-to-file/FbxTextureCompatibilityService.ts) prepares compatible texture inputs, cleanup after export. [`DownloadSettings`](../../mesh2motion-app/src/lib/processes/export-to-file/DownloadSettings.ts) owns presets/axis overrides/bone naming/export contents. |

Existing TS is the behavioral reference, not a perfect correctness oracle. It warns and drops extra weights above four, discards all but first layered texture, may ignore further animation layers and handles Z-up via object rotation rather than general axis conversion. These limitations are visible in source; preserve correct existing behavior, use independently established geometry/deformation/material values to resolve discrepancies (do not blindly reproduce known data loss in Rust).

## Rust codec candidate: concrete source boundaries

- [`src-tauri/fbx-loader/Cargo.toml`](../../src-tauri/fbx-loader/Cargo.toml) standalone private Rust crate (`mesh2motion-rust-fork-desktop-fbx`, `fbx-rs` pinned by lock, flate2/serde). No GUI renderer dependency and no installed app dependency. [`fbx-dump`](../../src-tauri/fbx-loader/src/bin/fbx-dump.rs) emits scene inspection; [`fbx-export`](../../src-tauri/fbx-loader/src/bin/fbx-export.rs) reads explicit input bytes, `load → from_loader_scene → export`, writes only after successful candidate conversion. Existing runtime Tauri and renderer do not route here.
- [`lib.rs`](../../src-tauri/fbx-loader/src/lib.rs) `load(bytes)` adapts the already adopted `fbx-rs` semantic parser, not a second from-scratch parser. `Scene` stores shared bones/source node IDs, indexed control points + per-triangle-corner normals and first UV set, local transform evidence, instance count, skin clusters, bind pose and ancestor chain, material slots/per-triangle assignment, material maps, texture relationships and baked clip tracks. Name normalization is secondary matching, not object identity. Warnings/unsupported count, failed takes and derived missing-bind evidence are surfaced. Ordinary timeline data is in seconds; fbx-rs uses its normalized meter/axis domain. Missing original setting evidence is surfaced, not silently treated as verified.
- [`raw_settings.rs`](../../src-tauri/fbx-loader/src/raw_settings.rs) supplements the semantic parser with bounded binary node-record scans: `read_global_settings` for original axes/signs/unit scale/TimeMode/custom FPS; `read_video_graph` and `walk_video_graph` for original Video IDs, names, OO links and explicit UV/sampler P70 Mapping Translation/Rotation/Scaling. Handles both 32/64-bit FBX headers; this is a targeted supplementary scanner, not an alternative full FBX parser. Partial/unreadable facts must be explicit, not treated as source defaults. Binary fixtures independently cover mapping; ASCII metadata and wider grammar have yet to be fully qualified.
- [`export.rs`](../../src-tauri/fbx-loader/src/export.rs) `from_loader_scene` creates validated export candidate geometry/bones/material/etc; `validate_scene` checks arrays, references, finiteness, parent cycles, bone bindings and feature-specific refusals; `export` emits binary FBX 7400 using NodeWriter, model/geometry/deformer/pose/animation/material/texture/video objects, OO/OP connections, Definitions and original source settings with one deliberate unit restoration. Public struct inputs need their own complete validation; a loader-internal invariant alone is not sufficient for reusable export API.

### Transform/skin path

FBX geometry position/control-point pool is distinct from polygon corner attributes. `fbx-rs` reports triangle corner→control-point mapping and per-corner normal/UV indices; preserve those to avoid smoothing hard edges or losing UV seams. Exporter de-indexes to FBX authored triangle-corner geometry, expands sparse weights to every matching corner, keeps material assignment by actual triangle. The corrected affine conversion preserves contiguous 3-element column groups when written as FBX 4×4 raw layout; wrong transpose inverted rotations on authored transformed fixture. Original file units restored **once** at export (translation/geometry units); source frame/axis metadata belongs to the source domain, not an excuse to apply a second transform.

Bind evidence uses source hierarchy (including non-bone armature Null ancestor chains), `Transform = geometry_to_bone`, `TransformLink = bind_to_world`; for ordinary normalized LBS `G_j=B_j(bind)^-1*M_bind`, `world(pose)=Σ w_j B_j(pose)G_j p_local`. The independent translated two-bone mixed-weight fixture proves actual weighted positions, not just bone counts. Leaf-tip omitted bind poses can be explicitly derived from known parent-bind and node-local; unknown required bind poses refuse. Cluster modes such as associate-model/additive/dual-quaternion and incomplete nonstandard pose coverage need independent proof; do not assume normal LBS. Non-bone animation refusal and instance refusal are explicit until faithful representation. Orthogonality/negative scale/axis/units/timebase beyond tested fixtures remain scope gates.

### Material and image identity path

Material IDs map source slots and face assignments, named properties (e.g. DiffuseColor / NormalMap / TransparencyFactor) attach Texture IDs; Video IDs represent source objects/embedded image edges, not just equal filename or identical PNG payload. `073a073` carries source `video_id` and edge count, groups by source Video ID, emits actual Video group count in Definitions and rejects missing/ambiguous links. Distinct Video IDs with identical data must remain distinct nodes; byte storage may intern separately. Raw mapping and wrap/UV binding must remain exact within supported model. Earlier defects fixed: default-only Material and missing Video, duplicate shared Video, dropped sampler wrap/UVSet, lost Translation/Rotation/Scaling, incorrectly merged distinct source identity/count (both independently 2/2 PASS at 073a073). Color-space/opacity interpretation is not proven simply by comparing raw graph. `MatAlpha` opacity image RGB varies but alpha channel constant 1.0; Blender importer actually connects Alpha output, so verified graph+decoded pixels are **not rendered varying-opacity fidelity**.

**Independently confirmed shared-Video edge semantic defects at `073a073`:** loader selects all OO edges with destination Texture in raw scan, without filtering source IDs against actual Video records. A malformed Material→Texture OO replacing the actual Video link exports successfully and fabricates an empty Video (true missing/ambiguous Video links safely refuse). Shared Video with distinct Texture file aliases exports successfully but overwrites the original Video’s relative filename with the first Texture alias. The [raw Video link/metadata oracle](../../coordination/reports/M2M-035-r1-fbx/INDEPENDENT_VIDEO_LINK_VALIDATION_ORACLE.md) records exact fixture results. The public DTO `video_id=None` with count one can reach `expect` rather than typed refusal (source-reviewed, not dynamically executed). Preserve authoritative Video record independently of Texture aliases, filter actual typed edges and explicitly validate DTO consistency. External image reference handling still requires contained resource/security and diagnostics; do not automatically follow arbitrary source paths.

## Independent evidence, limits and reproduction links

These reproducible tests use synthetic authored fixtures, existing repo-authorized assets, actual Blender 5.3.1 independent import/evaluation and its binary parser; no owner model/profile. Compare semantic geometry, graph links, pixels and posed world coordinates, not only file header/round-trip counts.

| Gate / report | Verified scope and remaining boundary |
|---|---|
| [R1 spike and exporter qualification](../../coordination/reports/M2M-035-r1-fbx/R1-FBX-SPIKE-REPORT.md), [R1 exporter report](../../coordination/reports/M2M-035-r1-fbx/R1-FBX-EXPORTER.md), [integration review](../../coordination/handoffs/M2M-035-R1-INTEGRATION-REVIEW.md) | fbx-rs adopted for exact golden Mixamo, TS + Blender as independent readers; not universal parser correctness. |
| [Weighted bind oracle](../../coordination/handoffs/M2M-035-R1-INDEPENDENT-BIND-ORACLE.md) | `653daa0` exact translated armature/root/child 50/50 deformation points at rest and child Z+90; raw bind matrices and hierarchy proven. |
| [Material oracle](../../coordination/handoffs/M2M-035-R1-INDEPENDENT-MATERIAL-ORACLE.md) and [sampling qualification](../../coordination/reports/M2M-035-r1-fbx/INDEPENDENT_MATERIAL_AND_SAMPLING_QUALIFICATION.md) | Actual 2-material, embedded decoded PNG, per-face UV seam and raw named material graph 6/6; one UV sampler wrap + explicit name fixed. |
| [Normal and opacity variants](../../coordination/reports/M2M-035-r1-fbx/INDEPENDENT_MATERIAL_VARIANTS_ORACLE.md) | 9/9 raw texture/Video roles, three exact payload hashes, actual Blender diffuse/NormalMap/Alpha links and decoded pixels; source alpha semantic limitation as above. |
| [Extended texture oracle](../../coordination/reports/M2M-035-r1-fbx/INDEPENDENT_EXTENDED_TEXTURE_ORACLE.md) | Actual nondefault texture Mapping + shared Video; independently passed 8/8 at b52b62f. **Second named DetailUV and LayeredTexture** typed refuse/no output (not implemented). Blender does not bind named UVSet nor prove layered blend rendering, so raw named semantic graph + independent geometric/actual decoded pixels/analytic simple sample checks are separate. |
| [Video identity oracle](../../coordination/reports/M2M-035-r1-fbx/INDEPENDENT_VIDEO_IDENTITY_ORACLE.md) | Original b52b62f merged distinct equal-tuple IDs, emitted wrong Definitions count; 073a073 independent shared + distinct identity/count each 2/2 PASS, 68 crate tests reported by implementation lane. New raw [link and metadata fixtures](../../coordination/reports/M2M-035-r1-fbx/INDEPENDENT_VIDEO_LINK_VALIDATION_ORACLE.md) isolate remaining same-ID alias and non-Video edge defects. |

Unit/corpus coverage and source-bound checks live in [`fbx-loader/tests`](../../src-tauri/fbx-loader/tests), generation tools in [`tools/spikes/r1-fbx`](../../tools/spikes/r1-fbx). Current Rust default support is intentionally constrained: exact verified ordinary skeletal/material/texture paths, typed refusal for instancing, unsupported named UV other than sole layer, layered semantics, non-bone animation, pose/cluster incompatibility. Full multi-UV, layered blend graph/rendering, associate-model semantics, generic scene features, alternate axes/units/ASCII broader fixtures, external resources and unresolved edge semantic audit are open. A warning-only successful export with missing authored features is not acceptance.

## Integration gate and future ownership

1. Resolve independent typed validation and Video metadata/identity issues; keep independently authored material and deformation gates passing. Exact geometry/material source semantics or explicit supported capability/refusal; user requested full fidelity, so refusal is only a temporary safe boundary for unimplemented ordinary features.
2. Adapt the existing FBX codec to the one shared [`m2m-scene`](../../src-tauri/m2m-scene/src/lib.rs) scene model, preserving original node/mesh/skin/primitive/texture identities and multiple UV/instance relationships; no second FBX loader. Shared GLB decoder and scene adapter are separate B1 lanes. See [scene contract and migration](../../coordination/plans/M2M-035-B1-scene-contract.md) and [TypeScript elimination plan](../../coordination/plans/M2M-035-typescript-elimination.md).
3. Opt-in bounded native read-only comparison while TS GUI owner remains current, validate actual Create/import, template assignment, clip/Retarget flow, material/texture/render fidelity, FBX reimport in Blender and app parser, undo/restore and real MCP/UI agreement. Then migrate single native owner through planned D0/D2, not parallel state stores.
4. Verify source-level mandatory gates, independent fixtures, actual native compositor benchmark and user-visible regressions; separate release/install decision. Remove obsolete TS parser/exporter only after native route reaches tested feature parity and failure behavior with no unsupported silent degradation.
