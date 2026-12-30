# Mesh2Motion Rust Fork Desktop — documentation inventory

**Inventory v1.0 — 2026-12-29.** This is the master table of contents and
writing/verification backlog, not a declaration that all listed capabilities
are implemented. Keep this inventory in the application repository; Blood
remains the external, temporary development coordination tool.

## Source and evidence baseline

The existing [architecture atlas](README.md) and its twelve detailed maps are
valuable historical evidence, but much of the atlas still describes the
December 26 Tauri/TypeScript authority. Do not silently rewrite history or
present that topology as the current GTK candidate. The owner-approved
installed behavior is the reference when replacing a route.

| Snapshot | Exact identity and qualification boundary |
|---|---|
| Canonical repository | `9aeac38b32a5de9aab3c927974eac4297cbaef17` before this documentation change |
| Installed behavior reference | `137b69788a8b4a7e34a8b4a8a3051d2497110e97f4256` |
| Owner inspection preview | `ab0bdd1160856ea1e6bc879bfd19622bd6063585`; separate private GTK preview, not installed replacement |
| Active GTK / adaptive mapping candidate | `22b5b30c0e7a3873e91d7198129999eac017b6b6`; 102 ordinary source tests; physical re-rig and chain-suggestion probes, not complete deformation qualification |
| FBX active specialist branch | `b61ebffa1704fa10a8b0129893da0162d407bb2e`; Blood FBX-SKIN-NONORDINARY-NATIVE is blocked; do not infer entire format completion from qualified individual cases |
| Optional deformable physics branch | `c031c4853aa18e08c649b6216732a4d6db1e0826`; native standalone tinyNeDO port, not wired into the owner app |
| Prior architecture reference | [Architecture atlas](README.md), [Rust migration](RUST-CORE-MIGRATION.md), [per-file migration ledger](../../coordination/plans/M2M-035-per-file-migration.tsv), [QA](QA-AND-MIGRATION.md) |

Use these snapshots to reproduce the inventory and locate code, not as a
replacement for fresh revision-specific gate results. All code paths below are
relative to `src-tauri/` unless stated otherwise. Candidate paths may exist only
on the named branch. Source paths are anchors, not exhaustive call graphs.

**Status vocabulary:** **existing** = a source/documented implementation exists;
**candidate** = partial or isolated/native-tested functionality, not necessarily
owner-installed; **research** = proposed work, not an available feature.
Every chapter will separately record the actual route, release version, source
qualification, GUI/MCP qualification, independent interchange evidence, and
known omissions. A documentation task passing its gate does not qualify software.

## A. Product and GUI manual (10 topics)

Accessible, screenshot-led instructions based on the actual GTK controls and
Industrial Workshop design, with separate labeled screenshots of the legacy
reference when useful.

| ID | Chapter / inventory coverage | Source or evidence anchor | Priority |
|---|---|---|---|
| GUI-01 | Getting started, installation/update/rollback, local data, licenses, rig/model distinction | README; scripts/install.sh; app_state.rs; existing design package | P0 |
| GUI-02 | Industrial Workshop design system: colors, typography, spacing, SVG rig icons, panels, responsive sizing, splash/About, accessibility and keyboard navigation | m2m-ui-gtk4/src/theme.css, workshop.rs, poster.rs; docs/branding design package | P0 |
| GUI-03 | Explore: all nine rig families, variants, animation library, favorites, tags, search, props, selected list, export | m2m-ui-gtk4/src/explore.rs, catalog.rs, props.rs; m2m-rig-catalog | P0 |
| GUI-04 | Use Your Model: chooser/drop, alignment, scale, rig fitting, picking/mirror, gizmo, weight paint, bind/back/rebind, new-copy re-rig opt-in, export | m2m-ui-gtk4/src/rigging_view.rs, rigging_drag.rs, rigging_edit.rs, rigging_weights.rs, import_scene.rs | P0 |
| GUI-05 | Use Your Rigged Model: import/source clips, mapping colors and confidence, automatic suggestions, manual assignment/remove, chain review, playback/seek, export | m2m-ui-gtk4/src/retarget_view.rs, retarget.rs, source_animation.rs, gltf_ingress.rs | P0 |
| GUI-06 | Remix: blending/composition, clip selection, sequence/timing, playback and export | m2m-ui-gtk4/src/remix_ui.rs, remix_core.rs; m2m-remix | P0 |
| GUI-07 | New Animation: create/import draft, bone selection, transform modes and coordinate space, keyframes, interpolation, timeline, save/delete/history and export | m2m-ui-gtk4/src/author_view.rs, author.rs, author_library.rs; installed behavior reference; direct-manipulation lane | P0 |
| GUI-08 | Viewport: orbit/pan/zoom, framing, axes, perspective/orthographic, grid, bones, wireframe, picking, render statistics | m2m-ui-gtk4/src/viewport.rs; m2m-observation-geometry; wgpu-renderer | P0 |
| GUI-09 | Settings and integration: viewport/material/light settings, turntable, bone opacity, MCP connection/consent, persistent preferences | m2m-ui-gtk4/src/settings.rs, mcp_ui.rs, persistence.rs | P0 |
| GUI-10 | Troubleshooting and diagnostics: rejected file, missing textures, red/unmapped bones, invalid target, visual artifacts, undo/cancel and recovery | GUI import/retarget/author modules; QA receipts; known issues | P0 |

**User guide acceptance:** every documented operation must have an actual
mouse/keyboard walkthrough, breadcrumb from a clean launch, successful end
state and cancellation/recovery. Also test the equivalent MCP operation where
available. Screenshots must name exact build + visible state; not use a mock
as proof. Do not describe a pending gizmo/physics feature as available.

## B. Architecture, ownership, runtime and rendering (9 topics)

| ID | Chapter / inventory coverage | Source anchor | Priority |
|---|---|---|---|
| SYS-01 | System topology: GTK4/Rust native candidate, legacy installed Tauri/Three reference, routes, crate graph, feature flags, dependencies, platform support | m2m-ui-gtk4/Cargo.toml; root Cargo.toml; existing architecture atlas | P0 |
| SYS-02 | Canonical scene contract: mesh/primitive/node IDs, ordered hierarchy, coordinates, units, rest/morph/material/animation identity; validation and limits | m2m-scene/src/lib.rs, validate.rs, math.rs | P0 |
| SYS-03 | GUI/MCP shared edit authority: state machine, jobs, revision tokens, consent, snapshot scheduling, cancellation, stale events, error paths | m2m-ui-gtk4/src/app_state.rs, mcp_controller.rs, mcp.rs; m2m-document | P0 |
| SYS-04 | Document and persistence: DTO schema, saved clips, undo/redo, commit/CAS/rollback, idempotency, crash recovery, migration from old storage | m2m-document/src/authoring_contract.rs, document_history_plan.rs; m2m-persistence; m2m-ui-gtk4/src/author_library.rs | P0 |
| SYS-05 | Native rendering: GPU device/capabilities, geometry/render plan, skin/morph compute, texture upload, resource lifetime, frame delivery and pause | wgpu-renderer/src/device.rs, skinned.rs, morph_gpu.rs, scene.rs; m2m-scene-render-plan | P0 |
| SYS-06 | Materials and lighting: PBR, Phong/Lambert, source colors/textures, UV sets/sampler transforms, gamma, normals/tangents, shadow bias, alpha/depth/double sidedness and z-fighting | m2m-glb-scene/src/material.rs; m2m-fbx-scene/src/material_graph.rs; m2m-ui-gtk4/src/native_materials.rs; renderer | P0 |
| SYS-07 | Camera and observation: projection matrices, framing, six-axis views, shake, viewport resize/DPI, world-space ray and selection; capture metadata | m2m-observation-geometry/src/; m2m-ui-gtk4/src/pose_capture.rs, observation_ipc.rs; wgpu-renderer/src/math.rs | P1 |
| SYS-08 | Performance and resource safety: CPU/GPU dataflow, caching, mip selection vs untouched export, allocations, GPU readback, frame timing, memory pressure | renderer; m2m-ui-gtk4/src/import_scene.rs, display_adjustment.rs; guarded build scripts | P0 |
| SYS-09 | Asset catalog and identity: all nine rigs, variants, fingerprints, clip catalogs, manifests/checksums, props, external-static packaging, licenses | m2m-rig-catalog; m2m-document/src/rig_identity.rs; scripts/stage-external-static-assets.py; RIG-IDENTITY-AND-VARIANTS.md | P1 |

## C. Interchange and file-format contracts (9 topics)

Write one definitive capability matrix with direction (import/export),
workflow (Create/Retarget/Explore/Remix/Author/MCP), source subtype, semantics,
limits, exact test fixture, expected refusal and independent readback.
Preserving a source encoding, rendering a feature, evaluating it and exporting
it are distinct capabilities.

| ID | Chapter / inventory coverage | Source anchor | Priority |
|---|---|---|---|
| IO-01 | Input dispatch and safe file access: file chooser/drag-drop/MCP, extension vs actual header, size/URI/dependency policies, cancellation, typed refusal; explicit non-destructive re-rig | m2m-ui-gtk4/src/import_scene.rs, gltf_ingress.rs, managed_incoming.rs, managed_artifact.rs; m2m-document/src/managed_upload_policy.rs | P0 |
| IO-02 | FBX container/parser: binary vs ASCII, version/limits/compression, object/connection IDs and names, geometry/layer-element mapping, unsupported inputs | fbx-loader/src/lib.rs, ascii_editor.rs, editor_raw.rs; m2m-fbx-scene/src/node_graph.rs | P0 |
| IO-03 | FBX geometry and transforms: pivots, pre/post rotation, geometric transforms, axis/handedness/units, triangulation/winding, vertex colors, tangents/normal frames | m2m-fbx-scene/src/geometry_graph.rs, source_space.rs; fbx-loader/src/tangent_frame.rs | P0 |
| IO-04 | FBX rig and animation: clusters, bind poses and link modes (Normalize/TotalOne/Additive/Rigid), linear/DQ/Blend, interpolation/euler branches, fractional clocks, morph shapes/animated weights | m2m-fbx-scene/src/skin_graph.rs, skin_weights.rs, animation_graph.rs; m2m-fbx-transfer/src/animation.rs, transfer_morphs.rs | P0 |
| IO-05 | FBX materials/textures: authored Phong/Lambert, Video/object IDs vs names, UV transforms and layering, all qualified channels, embedded/selected external assets | m2m-fbx-scene/src/material_graph.rs, uv_graph.rs; m2m-fbx-transfer/src/layered_*.rs, selected_dependencies.rs | P0 |
| IO-06 | FBX output: native route, Unity/Unreal presets, dimensional conversion, textured/animated/full/skeleton-only exports, raw source preservation vs reconstructed output, Blender readback/refusals | fbx-loader/src/export.rs; m2m-fbx-transfer/src/skin_export.rs, animated_skin_export.rs; m2m-ui-gtk4/src/fbx_export.rs | P0 |
| IO-07 | GLB/glTF input: chunks/JSON/accessors/buffer views, meshopt, indices/strip/fan, sparse and normalized attributes, skins, morph targets, extensions and explicit unsupported variants; embedded/companion resource policy | m2m-glb/src/lib.rs, strict.rs; m2m-glb-scene/src/geometry.rs, material.rs, motion.rs, topology.rs | P0 |
| IO-08 | GLB/glTF output: bind snapshot, duplicate equivalent skins, source image bytes, primitive/attribute preservation, animation samplers, skeleton-only vs full, multi-clip, morph export, roundtrip | m2m-glb-animation-export; m2m-ui-gtk4/src/full_glb_export.rs, display_export.rs; m2m-document/src/glb_skin_cleanup.rs | P0 |
| IO-09 | Other file types and internal interchange: exact registered types (including legacy DAE/OBJ or others only if source confirms), ZIP/resource limits, authored JSON and mappings, versioned schema and backward compatibility | m2m-archive; m2m-document/src/managed_glb.rs, zip_resource_guard.rs; live ingress/legacy reference | P1 |

Current native FBX and GLB routes have numerous qualified individual cases.
Neither full specification coverage nor global interchange parity follows from
those tests. In particular the FBX specialist task is blocked, and GLB-COMPLEX
remains open. A precise refusal is preferred to silent engine switching or
silent feature loss. Record tests involving independent Blender evaluation
and the known STEP-import interpretation difference separately.

## D. Rigging, animation and adaptive anatomy (9 topics)

| ID | Chapter / inventory coverage | Source anchor | Priority |
|---|---|---|---|
| RIG-01 | Template skeletons and rig identity: topology, rest lengths, semantic roles, mirror pairs, root and multiple roots; names vs stable identity | m2m-rig-catalog; m2m-retarget-map/src/hierarchy.rs, graph_mapping.rs, retarget_multiroot.rs | P0 |
| RIG-02 | Create solver: model fitting/alignment, volume picking, mirrored bone editing, independent movement, constraints, bind and rest-pose invariants | m2m-skeleton-edit; m2m-ui-gtk4/src/rigging_edit.rs, rigging_drag.rs | P0 |
| RIG-03 | Skin weight generation/painting: bone classification, midpoint/geodesic approaches, normalization, smoothing, extremity/head corrections, brush falloff, influence pruning, mirror and undo | m2m-skin-core/src/weight_calculator.rs, weight_normalizer.rs, skinning_pipeline.rs, paint_brush.rs, smoother_kernel.rs | P0 |
| RIG-04 | Retargeting: humanoid chain config, rest-pose alignment, quaternion/axis transfer, root, scale/translation, twist, different proportions; source-to-target mapping contracts | m2m-retarget-map/src/retarget_retargeter.rs, retarget_frame.rs, retarget_transform.rs, retarget_chaintwist.rs | P0 |
| RIG-05 | Adaptive anatomy (candidate): name/graph/topology evidence, open endpoints, interior arc, confidence/ambiguity, missing/different joint counts, multiple limbs, unused/accessory roles, manual review and reusable profiles | m2m-retarget-map/src/adaptive_chain.rs; m2m-ui-gtk4/src/retarget.rs, retarget_view.rs | P0 |
| RIG-06 | Contact preservation and IK: wrist/foot targets, reachability, poles, foot locking, Bow contact, blend in/out, limits, measures vs mesh collision | m2m-retarget-map/src/contact_constraint.rs, bow_contact_profiles.rs; archived independent OneClickRetarget benchmark | P0 |
| RIG-07 | Animation evaluation, editing and timing: FK, channels, keyframe interpolation, quaternion shortest path, STEP/LINEAR/CUBICSPLINE coverage, playback, looping, frame/time, sampling/baking | m2m-document/src/evaluation.rs, keyframe_editor.rs, frame_schedule.rs; m2m-ui-gtk4/src/source_animation.rs | P0 |
| RIG-08 | Deformation quality: LBS/DQS/FBX skin modes, candy-wrapper, corrective morphs, pose-space correction, normal handling, stretch/compression/volume/penetration metrics | m2m-scene/src/skin_deformation.rs; m2m-skin-core/src/corrective_morph.rs; renderer nonordinary_skin_gpu.rs | P0 |
| RIG-09 | Blending and animation composition: clip time and root-motion alignment, blend curves, mirror/additive operations, output and deterministic sampling | m2m-remix/src/; m2m-retarget-map/src/retarget_axis_additive.rs | P1 |

**Adaptive rigging acceptance:** An adapted biped is one regression case, never a
production special case. Original 41-bone/9-clip file preserved; new-copy re-rig
physically exported 38,162 triangles and all three image blobs. Name-only
automap originally found 3/41; manual 24 functional pairs and reviewed
topology suggestions worked as transactions, but native retargeted Walk had
1,381 edges above 2.5 stretch vs 353 in its authored Walk. That is a quality
failure, not successful retargeting. Include independently authored fixtures
covering mono-claws, flippers, absent fingers, extra arms, long tails,
asymmetry, unusual proportions and multiple roots. Keep private user assets
out of public fixtures. Review/ignore accessory roles rather than forcing a
humanoid match.

## E. Mathematical reference (8 topics)

Every mathematical chapter must specify variable dimensions, units, spaces,
handedness, multiplication convention, numerical precision, preconditions,
failure cases, algorithm, complexity, code location, independent oracle and
worked example. Separate derivations from verified implementation. In
particular, statistical effective degrees of freedom is not the physical
number of joint axes.

| ID | Chapter / inventory coverage | Source or planned anchor | Priority |
|---|---|---|---|
| MATH-01 | Linear algebra and precision: vectors, dot/cross, matrices, affine transforms, inverse/inverse-transpose, determinant/conditioning, finite checks, f64/f32 boundaries | m2m-scene/src/math.rs, m2m-numeric/src/lib.rs, m2m-skeleton-edit/src/math.rs, m2m-retarget-map/src/retarget_math.rs | P0 |
| MATH-02 | Rotation mathematics: quaternions, normalization, composition, slerp, Euler branches, swing/twist, handedness and singularity; source/rest/local/world frames | m2m-retarget-map/src/retarget_quat.rs, retarget_transform.rs, retarget_joint.rs; FBX transforms | P0 |
| MATH-03 | Skeleton/skin mathematics: recursive FK, inverse bind, weighted matrices, LBS, DQ normalization/sign alignment, normals and nonuniform scales, arbitrary hierarchy order | m2m-scene/src/skin_deformation.rs, skeleton_edit.rs; renderer skinned.rs, nonordinary_dq_gpu.rs | P0 |
| MATH-04 | Physical/kinematic DoF: per-joint translation/rotation/scale masks, hinge/ball joint, joint limits, constrained rank, reachability, IK nullspace and model-specific freedoms | m2m-skeleton-edit; retarget constraint source; exact constraints to be inventoried | P0 |
| MATH-05 | Effective DoF / numerical adaptation (research): Jacobian J, weighted regularized least squares, SVD/rank/condition, trace of influence operator, sensitivity and damping, optional stochastic trace only for large matrices | No verified EDF implementation in candidate scan; separate future solver/diagnostic qualification required | P0 |
| MATH-06 | Geometric algorithms: triangulation, barycentric coordinates, adjacency/graph paths, BVH/hash grid, rays and intersections, nearest points, topology signatures, tangents | m2m-glb-scene/src/topology.rs; m2m-skin-core/src/smoother_adjacency.rs; adaptive_chain.rs; wgpu-renderer | P1 |
| MATH-07 | Numerical optimization and deformation: constrained objectives, regularizers, gradients, elastic/energy terms, finite-difference and holdout checks, adaptive correction | m2m-skin-core/src/corrective_morph.rs; physics candidate; experimental corrective evidence | P0 |
| MATH-08 | Sampling and error analysis: frame/seconds conversions, fractional rates, interpolation and precision, tolerances (absolute/relative/ULP), error distribution, deterministic output | m2m-document/src/frame_schedule.rs; m2m-remix/src/; physics conformance | P1 |

For MATH-05, the proposed diagnostic for a **local linearized** weighted
problem is A = sqrt(W) J and H = A (A^T A + lambda I)^(-1) A^T.
For positive scalar ridge lambda, edf = tr(H) = sum_i sigma_i^2 /
(sigma_i^2 + lambda). This is an analysis of correction sensitivity, not
a global skinning rule. Hard/soft constraints and nonlinear objectives need
their own derivation; a zero-damping singular matrix needs a pseudoinverse.
Do not claim this is currently implemented just because constrained rig
mathematics exists. Global DQS replacement also previously failed deformation
holdouts; correct by measured case, not by default engine replacement.

## F. Secondary motion, cloth and soft physics (8 topics)

These are intentionally separate from mandatory skeletal evaluation. The
optional native tinyNeDO research/port uses pinned upstream
`4add69b0a58375a8cace0a77036ca5d99e071dfa`, Apache-2.0 plus attribution;
no JS runtime. The current isolated crate has source/real GPU receipts for
41 pipeline compilations, 12 optimizer goldens, 6 gradient goldens, and
3,291 timestep dispatch records, plus real rod and broadphase support tests.
It does **not** yet have a fully qualified collision/timestep simulation,
GUI controls, bake/export or a measured in-app 60 FPS guarantee.

| ID | Chapter / inventory coverage | Source or planned anchor | Priority |
|---|---|---|---|
| PHY-01 | Secondary skeletal chains (planned): whiskers, antennae, tails, scarves, tentacles; driver bone/anchor, spring/damping, velocity/acceleration response, angular/bend/twist limits, manual override and authored motion preservation | Blood ADAPTIVE-SECONDARY-CHAINS; proposed secondary_motion.rs | P0 |
| PHY-02 | Physics architecture: animation → anchor motion → predicted configurations → constraints/solve → render/bake; opt-in activation, units, CPU/GPU boundaries, deterministic stepping and reset | m2m-deform-physics/src/step.rs, lib.rs (candidate) | P0 |
| PHY-03 | Rods and flexible appendages: segment stretch/bend/twist, pinning, rest lengths, force balance, damping and scale | m2m-deform-physics/src/rod.rs; analytic GPU receipt | P1 |
| PHY-04 | Cloth: triangle membrane/stretch/shear, dihedral bending, seams/pins, attachments, gravity/inertia/damping, material presets, layering and animated collision bodies | m2m-deform-physics/src/gradient.rs; pinned shaders and conformance fixtures (gradient only) | P0 |
| PHY-05 | Soft-body volumes: tetrahedral topology, Neo-Hookean elasticity, inversion/volume checks, stiffness, coupling surface and simulated volume; ABD/affine-body constraints where actually qualified | m2m-deform-physics/src/gradient.rs, forward.rs; upstream provenance | P1 |
| PHY-06 | Collision and contact: analytic plane/sphere/capsule, broadphase grid and prefix scans, vertex-triangle and edge-edge candidates, self-contact, DAT truncation/acceptance, friction policy and overflow/failure bounds | m2m-deform-physics/src/broadphase_support.rs, step.rs; pair search/full DAT pending | P0 |
| PHY-07 | Neural optimizer and GPU execution: exact pinned weights, hierarchy/V-cycle, scale updates, persistent buffer layout, FP32 vs optional FP16, divergence, diagnostics, hardware and validation budget | m2m-deform-physics/src/forward.rs, gradient.rs, conformance.rs; upstream NOTICE / fixtures | P1 |
| PHY-08 | Authoring and delivery (planned): cloth/soft selection/attachment UI, collisions, stiffness and damping controls, preview cache, fixed-step replay/seek, keyframe or mesh bake policy, FBX/GLB export capabilities and fallback/refusal | Future GUI and export gates; no current normal route | P0 |

Physics acceptance: independent reference scenes, initially separated
surfaces, moving animated pins and rigid collision bodies, multiple timestep
sizes, repeatability, high-speed movement, collision overflow, no NaNs,
finite gradients, contact residuals and meaningful real-time performance
measurements. DAT is not a general repair algorithm for pre-existing mesh
intersections. Avoid claiming cloth or arbitrary deformable simulations can
be faithfully represented in every export format; document exact baking
choices and loss/refusal semantics per format.

## G. Public interfaces, validation, development and release (7 topics)

| ID | Chapter / inventory coverage | Source anchor | Priority |
|---|---|---|---|
| DEV-01 | MCP user/developer API: actual advertised schemas, setup, session/consent, file limits, managed paths, typed errors, revision guards, exact request examples per tab | mcp-server/src/server.rs, ipc.rs, managed_import.rs, managed_export.rs; docs/MCP-CLIENT.md | P0 |
| DEV-02 | API/data contracts: scene/document/rig identifiers, revisioned edit DTOs, matrix conventions, serialization and versioning, migration/compatibility, recoverable failures | m2m-document; m2m-scene; m2m-retarget-map/src/wire.rs | P0 |
| DEV-03 | QA and test matrix: source/unit/oracle, strict lint/mandatory tools, actual native GUI/MCP, nine rigs/all clips/variants, Blender readback, deform/physics metrics, regression and negative fixtures | tests/; tools/; QA-AND-MIGRATION.md; Blood receipts | P0 |
| DEV-04 | Build and deployment: dependencies, Linux/Windows/macOS support by real evidence, package metadata, checksums, private staging vs installed, asset layout, rollback and performance budgets | scripts/build-desktop.sh, build-desktop.ps1, install.sh, guarded_qa_build.py; m2m-ui-gtk4/Cargo.toml | P0 |
| DEV-05 | Migration and retirement: per-file original oracles, source/live/mandatory gates, still-active routes, removal criteria, exact release status and remaining work | coordination/plans/M2M-035-per-file-migration.tsv; RUST-CORE-MIGRATION.md; Blood | P0 |
| DEV-06 | License/provenance and independent dependencies: upstream Mesh2Motion/assets, Blender reference tools, Rigsmith GPL benchmark only, OneClickRetarget MIT benchmark, tinyNeDO Apache-2.0 attribution, frozen revisions | repository and asset licenses; pinned research receipts; physics candidate LICENSE/NOTICE | P1 |
| DEV-07 | Development workflow and ledger (external, not shipping code): claims/scopes, worktree ownership, gates, facts, crash recovery, resource guard, decision and evidence trail | external Blood orchestrator README/docs; coordination/AGENTS.md historical reference | P1 |

## Documentation production and maintenance

The 60 topic IDs above form a stable inventory, not 60 mandatory separate
physical files. Group closely related chapters; never lose a topic ID.
P0 = foundation or important user workflow/quality risk; P1 = supporting
reference. Start with the shared scene/coordinate conventions, actual GTK
workflow states, format capability matrix and current status manifest.
Then complete rigging/retarget/math and physics chapters as their evidence
lands. Do not wait for final release to write source contracts already known.
Document stable intent now, clearly label pending features.

For every chapter record:

1. Audience, scope, maturity, exact revision and links to prerequisites.
2. Actual route diagram, owning component, input/output/units and invariants.
3. Data schema or GUI procedure; a small reproducible worked example.
4. Supported versus refused behavior with exact error and recovery.
5. Tests/receipts, fixture identity, numerical tolerances, actual GUI/MCP
   evidence and version where shipped; distinguish tests from release status.
6. Limitations, open gaps, cross-links, licenses and last verification date.

Use Mermaid for dataflow and state diagrams; math notation plus a small
numerical example for derivations; actual version-labeled screenshots for
GUI. Maintain one canonical source per contract, link rather than duplicate.
Generate a small machine-readable capability table and source/dependency
index when the contracts stabilize. Future behavior-changing tasks must
include affected topic IDs and documentation delta in Blood before closure.
Documentation must never be treated as evidence instead of an actual gate.

**Inventory acceptance:** validate topic IDs and count, inspect named source
anchors at the pinned revisions, identify historical and candidate-only
routes, link to actual evidence and preserve existing documentation. No
runtime build, install or user asset modification is needed to qualify this
inventory. Full chapter authoring and verification are follow-up work.
