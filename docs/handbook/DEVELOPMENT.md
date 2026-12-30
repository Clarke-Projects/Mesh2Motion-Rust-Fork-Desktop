# Volume 7 — MCP, development, verification and release

[Handbook](README.md) · [Architecture](SYSTEM-ARCHITECTURE.md) · [User guide](USER-GUIDE.md)

The native candidate reference is 22b5b30c. Blood is the separate
development-only coordination service; its tasks, credentials, worktrees
and local paths are not part of the installed application or public API.

## DEV-01 — MCP client and tool contract

The Rust sidecar supports stdio and optional authenticated, IPv4 loopback-only
streamable HTTP. Both communicate with the actual app-owned, same-user
local IPC socket. Launch the app, enable **Settings → Integrations / MCP**,
and copy the generated configuration. The socket path is specific to the
app's runtime profile. The fixed default installed sidecar name is
mesh2motion-rust-fork-desktop-mcp. Do not copy a private preview socket
path into a permanent installation. The existing [MCP guide](../MCP-CLIENT.md)
has the installed configuration commands and historical 72-tool schema;
the exact native ab0bdd11 candidate exposed 75 tools, including three
explicit FBX tools. The 12ade399 native reviewed-branch host advertised
82 tools; 33f9d098 extends only the new rigging_branch_review input schema
with an optional ordered batch. The previously advertised 81 tool
descriptors remain unchanged by that extension; source regression and
private runtime gates are separate evidence. Discover the actual advertised
tools/list at connection, not a hardcoded integer in a client.

MCP tool calls are typed and bounded; no shell, arbitrary filesystem
path, silent model loads or uncontrolled external resources. Starting an
app automatically requires explicit client opt-in. Tools return an
envelope with result or specific error/unavailable/stale state. The visible
host can be stopped to revoke access. Copy tokens only into the local
client, never a public log. Use fresh state tokens for all mutations,
exact model/clip/bone IDs and rig fingerprint; do not retry stale commands
blindly.

| Workflow | Actual tool sequence (discover schema at runtime) |
|---|---|
| Inspect | application_get_status, renderer_get_state, rigs_list, animations_list, scene_inspect, skeleton_get_catalog |
| Explore | application_set_page, application_select_rig, application_variation_catalog, application_select_variation; animation_library_catalog, animation_library_playback, animation_export_glb |
| Create | rigging_get_state, rigging_load_reference_model or rigging_import_catalog + rigging_import_glb, rigging_transform_model, rigging_select_template, rigging_edit_bone, rigging_undo/redo, rigging_bind_model |
| Explicit reviewed topology | rigging_get_state, rigging_branch_review (open, preview, accept, undo, redo, cancel, discard_source as appropriate); independent GUI export after acceptance |
| Weight editing | rigging_preview_weights, rigging_mesh_vertices, rigging_paint_vertices, rigging_weight_undo/redo, rigging_finish_weight_painting, rigging_weight_test_mode where supported; check actual native capability before attempting test playback |
| Retarget | retarget_get_state, retarget_select_source, managed import, retarget_auto_map, retarget_set_mapping, retarget_continue, retarget_listing_state, retarget_playback, retarget_back_to_mapping, retarget_export_glb, retarget_set_arm_extension |
| FBX | rigging_import_fbx_catalog, rigging_import_fbx, retarget_export_fbx |
| Remix | remix_get_state, remix_set_slots, remix_playback, animation_export_glb |
| Author | animation_create_draft/import_draft, animation_get_draft, animation_set_bone_keyframes, animation_validate_draft, animation_preview_draft, animation_commit_draft/cancel_draft, animation_undo_commit, animation_export_draft |
| History & consent | animation_edit_history, animation_undo_edit/redo_edit, animation_draft_handoff_status, animation_attach_draft, animation_session_status, animation_cancel_session |
| Vision and camera | viewport_get_state, viewport_set, animation_observe_pose, animation_capture_view |

Tool families above describe actual declared tool names or paired actions,
not every schema field or guarantee that a given page implements every
legacy capability. Inspect actual schema and errors. The candidate
retarget_get_state.chain_suggestions field conveys proposals; mapping
acceptance remains a revisioned assignment operation, not a new
unadvertised automation tool.

Three examples of **argument objects**, with placeholders to be replaced
by exact IDs/tokens from readback; not direct commands to run unchanged.
The source is mcp-server/src/server/args.rs.

Select a source skeleton (after reading retarget_get_state):

```json
{"source_type":"human","expected_state_token":"<fresh-token>"}
```

If the actual tool schema/catalog uses a different source enum spelling,
use that exact value. Map a functional source joint to a target
joint (target_bone and source_bone are exact names returned by this route):

```json
{"target_bone":"<target bone>","source_bone":"<source bone>","expected_state_token":"<fresh-token>"}
```

Pass null for source_bone to clear one mapping. Read state again before
assigning the next. To seek the current retargeted clip:

```json
{"expected_state_token":"<fresh-listing-token>","action":"seek","animation_id":"<exact-listed-id>","time_seconds":0.5}
```

Check that current accepted display/pose and timestamp correspond. A
managed rigging_import_glb request uses file_name, expected_sha256,
expected_state_token from the bounded managed catalog. The managed folder
is under the app's local XDG data directory, normally
~/.local/share/mesh2motion-rust-fork-desktop/imports; local GUI
limits and managed cap are distinct. Select actual requested files only.
The sidecar refuses traversal/symlinks and does not permit arbitrary paths.

FBX export accepts one-to-eight actual selected clips, exact listing token
and fingerprint, an explicitly admitted preset (unity/unreal ordinary or
source-skin in supported source-preserving cases) and safe filename stem.
The writer refuses unsupported combinations. For full GLB export,
read the actual tool schema for expected_catalog_revision,
expected_rig_fingerprint, selected animation IDs and mirror flags. Never
invent export success from an envelope's requested path; verify returned
file identity and independent readback.

### Native explicit branch review tool (82nd tool, candidate)

The dedicated route is rigging_branch_review, not rigging_geometry_review.
The latter only reviews positions along an existing template chain. Start
in idle **Use Your Model / Edit Skeleton** with Bones visible and an
admitted geometry-only source. Read rigging_get_state for a fresh
expected_state_token. Every successful transition must be read back before
using the next state token; stale state is not authorization.

| Action | Exact additional evidence |
|---|---|
| open | Fresh state token; no review token, proposal token or intent |
| preview | Fresh state and exact opened expected_review_token, exactly one of intent (legacy single) or intents (ordered batch); no proposal token |
| accept, undo, redo | Fresh state, exact expected_review_token and current expected_proposal_token; no intent fields |
| cancel | Fresh state, exact expected_review_token, no proposal/intent; open, preview or undone only |
| discard_source | Fresh state and review token for explicit invalid-source recovery; no reload of changed private bytes |

Each intent names the original parent_bone_id and parent_slot, exact
instance and primitive, source points and equivalent_points, named chain
world_position rows, and explicit numeric policy including
min_segment_length, max_projection_distance, distance_tie_tolerance,
arclength_tolerance, equivalence_tolerance and fade_distance. Do not
substitute renderer indices for source control-point IDs or guess chain
positions. Open returns the private admitted source hash, geometry
generation, original donor options and review token. It supplies neither
anatomical labels nor discovery output. The candidate wire bounds an ordered
batch to at most 16 intents or 128 added joints, subject to tighter current
palette, source-row and per-chain limits. Use exactly one form; mixing or
omitting the preview forms is refused.

Single-intent proposal identity retains the original exact token
derivation. The batch token binds the opened review, ordered intents,
actual custom rig identity, and per-branch receipts (including source
point/expanded row mapping SHA-256, owner/donor, counts and palette
interval). An overlapping intent or invalid later component cannot
publish an earlier partial result or replace an accepted viewport.
The actual GUI worker publishes only the accepted ready generation and
can undo/redo the complete reviewed candidate; stock-template operations
are locked while the review is open. Separate explicit discard is required
if admitted source bytes are lost. Export remains the independent accepted
GUI GLB action; an MCP preview or successful JSON response is not proof of
an export.

The 12ade399 single-branch source/host and native private preview are
verified independently of the 9496084f 42-joint authored-animation
round-trip (Blood 7823). At the 33f9d098 source checkpoint the ordered-batch
tool path and tests are implemented, strict GTK and MCP are green in
partial receipt 7858, and actual test compilation was interrupted twice
by the resource-pressure guard. No complete source or 60-joint private
batch viewport/export qualification is claimed. The 4e3f159b combined UX
candidate's actual integrated gate remains pending. Nothing here converts manual
reviewed inputs into qualified automatic skeleton-generation, IK or physics
capability. See RIG-02 for the algorithm and GUI-04 for user workflow.

## DEV-02 — Shared data and application contracts

Version schemas at boundaries. The major identity layers are:
- Source byte hash and explicit dependency resource identities.
- Scene-local typed IDs and actual geometry/attribute order.
- Rig fingerprint of hierarchy, joint identity and rest/bind data.
- Clip ID and validated channels, time domain and revision.
- Active edit/job state token and expected accepted frame generation.
- Durable committed library revision and idempotent write receipt.

The frontend or MCP client submits intent, never arbitrary internal
buffer addresses or an unchecked JSON route. The owner validates
capability, state, ownership and output. Roundtripping a DTO through
serialization must preserve its explicit semantics; missing fields
cannot become a silent guess. Use finite numbers, checked counts and
indices, typed errors, operation-specific limits. Time is seconds,
canonical scene length meters, matrices column-major according to the
source type. See MATH-01. The same geometry-to-render or export mapping
can transform input without changing original bytes. An opaque generation
is not an authentication credential; ownership and actual state must
also be validated.

The authoritative Rust public/internal types are in m2m-document,
m2m-scene, m2m-retarget-map/src/wire.rs, mcp-server/src/server/args.rs.
The historical persistence architecture is documented separately.
A changed wire contract requires client discovery, new schema fixtures
and incompatible change/migration policy, not just updating a tool count.

## DEV-03 — Qualification, reproducible tests and incident triage

The owner expects actual human workflows, not widget existence only.
A test matrix has distinct rows for source, mandatory tools, actual native
GPU/GUI/MCP, independent interchange and packaging. The evidence records
revision, manifest/features, exact input digests, fixture provenance,
command and exit, observed outputs, pass/fail/skip reasons, resource
budget and independent result. A failed gate cannot qualify a task;
a guard interruption is not a compiler failure or pass.

| Scope | Representative acceptance |
|---|---|
| Pure domains | Frozen original Three/reference fixtures, strict comparisons, invalid dimensions, finite/overflow tests |
| Native codecs | FBX/GLB/selected-resource negative input, source fidelity and export refusal; independent Blender/Three world-space oracle |
| GUI | Five actual tabs, physical file chooser/drop, mouse/keyboard/scroll interactions, cancel/back/replacement, settings, viewport, save |
| Rendering | Nine rigs, 326 library clips × three posed frames, all relevant variants, material/overlay/morph/skin cases and camera |
| Editing/storage | History, stale edit, actual pointer and agent consent, save/restart, interrupted write and rollback, delete restrictions |
| Adaptive rig | Functional missing/additional chains, distinct proportions and axes, actual holdout motion and skin distortion metrics |
| Physics | Frozen kernel goldens, GPU limits, exact dispatch schedule, full trajectory/contact/seek only when wired |
| Release | Exact source/package revision, clean path scope, checksum, platform and actual installed workflow acceptance |

Actual recent examples: 6040 (102 ordinary native GTK tests, 20 explicitly
ignored GPU/physical); 5984 mandatory gate; 5962 Create real URI drop/bind/
export and 5970 physical chain suggestion dialog; 5835 original take
readback; 6046 physics scan support. Full older Vulkan animation sweep
326/978 is not a fresh 22b5b30c result. See Volume 6 for physics exact
receipts. All tests must remain at their appropriate stage.

Current mandatory tooling consists of Rust formatting/test/Clippy,
project Ruff, ty, pytest, ast-grep, bacon and BugStalker real breakpoint
with successful process exit; historical TS/reference lanes also use
TypeScript check, lint and Vitest where changed. Prior BugStalker internal
panic on larger debuggee was recorded, not silently counted as pass;
a real Rust sampler breakpoint passed separately.

Examples to run from the exact clean worktree **inside the guarded developer
workflow** (not on the owner's installed binary; no parallel heavy jobs):

```bash
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
cargo test --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml --tests -- --test-threads=1
cargo clippy --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml --test display_native actual_all_clips_render_and_keep_gpu_materials_and_camera_stable -- --ignored --exact --nocapture
```

Use the actual pinned prerequisite caches/environment and Blood gate.
The optional physics crate exists on its separate candidate branch:
similarly run its locked tests (explicit ignored GPU tests according to
source), strict Clippy and actual hardware conformance once the build
slot is available. Tests may require Vulkan or the isolated Wayland
session; do not silently substitute headless mocks for actual GPU checks.
Record exact fixture names/versions and branch identities. For incidents
first find matching failing frame/model/camera and isolate import,
canonical scene, skin pose, renderer, export and independent readback.
Never rewrite assets or clear caches to claim a failed behavior disappeared.

## DEV-04 — Build, installation and rollback

Product and development crate versions are separate. Normal packaged
Linux binary and external data layout carry checksums and BUILD-METADATA;
test packages are private and must not be accepted by the normal installer.
Use guarded scripts/build-desktop.sh and installer contract in scripts/install.sh
for a qualified normal package. The GTK source crate is a development
candidate; compiling it (with build revision stamp) doesn't make it a
qualified replacement package. Example source-only build:

```bash
export CARGO_BUILD_JOBS=1 CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
export M2M_UI_REVISION="$(git rev-parse HEAD)"
cargo build --locked --manifest-path crates/m2m-ui-gtk4/Cargo.toml
```

The existing normal/staged build scripts and Windows build-desktop.ps1
remain authoritative for their actual platform/layout. Native GTK normal
release compatibility on Windows/macOS must be independently supported
and verified; do not infer cross-platform parity from a Linux build.
No owner-installed app update should be performed by a test runner.

Install only with the owner's explicit approval of the tested package.
Close any running installed app normally if replacement requires it; retain
a rollback copy and preserve saved data. Verify metadata, binary and
payload hashes and correct desktop identity/icon. After installation
check ordinary launcher, source revision, real UI and MCP, saved
animations and actual export; if rollback necessary, restore the previous
binary/package and compatible current data without overwriting newer user
files. Avoid optional package/bootstrap downloads unless approved.

Resource guard in external Blood: one heavy run at once, low priority,
idle IO, quiet memory PSI for 15 seconds, available ≥3 GiB; sustained
full pressure >2 or available <3 GiB triggers stop. Use process identity
and scoped cleanup, never kill another worker or user application.
Use isolated private Wayland compositor/runtime and D-Bus with test
HOME/XDG roots. Never overwrite global systemd user-manager or D-Bus
display environment. The owner machine previously suffered a bad
graphical restart; resource and environment isolation are part of
acceptance, not incidental.

## DEV-05 — Rust migration and retirement

The project migrated numerous TS/JS numeric/domain operations into Rust.
There is a critical difference between a standalone port, a compiled
adapter, an actual active route and a retired predecessor. Preserve the
installed 137b697... behavior as original reference; do not reimplement
from memory or retire a file just because the Rust counterpart exists.
Check source call graphs/reexports/feature gates, path ownership and
normal GUI/MCP use. Reproduce original edge-case semantics using frozen
source reference, document any deliberate safety refusal and verify actual
native behavior and accepted exports. Remove only after all consuming
routes, references, package/CI/testing inputs are accounted for. The
per-file ledger in coordination/plans/M2M-035-per-file-migration.tsv
records historical/current work rows; Blood controls current coordination.

Known remaining boundaries: overall advanced FBX specialist gate, GLB/glTF
complex, generalized retarget fidelity, remaining direct gizmo/manipulation,
full native visual parity and normal release promotion. Optional physics
is separate research/porting; it does not supersede completion of original
workflows. The user inspection preview is not installed release.
Avoid deleting git-tracked functional sources and build artifacts still
referenced by test/installer scripts. Any cleanup must validate actual
dependencies, keep rollback and respect peer worktree claims.

For documentation changes use the topic IDs and this handbook index;
update the capability/readme, actual source references and test receipt
and limitation in the same migration milestone. An inventory or source
document passing its own gate cannot make a code port qualified.

## DEV-06 — License, research and third-party provenance

Preserve upstream Mesh2Motion project/asset licenses and individual
variant attribution in About/catalog and distribution. The Rust fork
and bundled code have their respective licenses; model tiles may show
CC0, CC-BY or CC-SA terms, which must be checked for each actual asset,
not inferred from a generic card. Keep user-owned/private game assets
out of public fixtures and reports.

Rigsmith-AutoRig was evaluated as a separate GPL-3.0 Blender/Python
benchmark; do not import its source into the MIT Rust implementation
under that evaluation plan. Its own benchmark is not an independent
quality claim; our tests found worsening on some actual models.
OneClickRetarget MIT was tested independently as a reference for IK and
contact; four output cases preserved rig/mesh/material but showed
motion/quality tradeoffs. Keep exact reviewed source revision and
case metrics; only integrate proven compatible improvements, with
appropriate attribution. Blender and pinned Three are independent QA
oracles, not an implicit runtime fallback.

Optional tinyNeDO Apache-2.0 plus NOTICE attribution is pinned to
4add69b0a58375a8cace0a77036ca5d99e071dfa; native crate carries third-party
notices, exact WGSL and modified support source attribution and weight
checksum. FS/resource limits and actual selected files apply even to
trusted format input. No external API or runtime JS dependency is
required for the verified isolated FP32 component. Licensing and
provenance checks are separate from mathematical conformance.

## DEV-07 — Blood development orchestration and evidence ledger

The external Blood project is not a dependency, build module or
shipped app resource. Its persistent state is the cross-agent coordination
authority. Rules: create a narrow task with paths, dependencies and
gates; assign/claim from the current revision; work in its detached
worktree; commit only declared paths; revise the exact descendant;
run guarded source/mandatory/live gates; complete only when required
verified receipts pass; reconcile source changes into canonical without
overwriting unrelated changes.

Illustrative actual CLI syntax (developer sets ledger executable and
state directory according to its separate README):

```bash
"$L" "$S" board
"$L" "$S" ready HAL
"$L" "$S" claim-worktree HAL TASK-ID 3600 "$(git rev-parse HEAD)" "$P"
# Keep the immutable lease token private.
"$L" "$S" revise HAL TASK-ID "$TOKEN" "$NEW_REV" "scoped change"
"$L" "$S" run-gate HAL TASK-ID "$TOKEN" source 900 -- <actual command>
"$L" "$S" complete HAL TASK-ID "$TOKEN" "verified outcome"
```

Replace placeholders with actual values; never run the illustrative
command literally. Claims are cooperative, not an OS write sandbox;
stale claims still fence scopes. Recover only after verifying the
recorded supervisor and owned groups are absent, preserving evidence.
Use one heavy process group and no competing compile jobs. The ledger
stores append-only hash-linked events and content-addressed artifacts;
it is not a signature against a party with full ledger write access.
A historical external receipt is an assertion, not a replay of a test.
For each behavior change identify affected handbook topic IDs and an
evidence delta; use precise revision, source anchor, result, refusal and
open limitations. No untracked direct handoff that creates conflicting
work. The external orchestrator can be removed from a final delivered
application without modifying runtime dependencies.

End of handbook. For outstanding items follow the current Blood
board, not the historical migration prose alone.
