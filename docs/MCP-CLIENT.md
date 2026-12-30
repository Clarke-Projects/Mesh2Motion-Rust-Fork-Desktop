# Mesh2Motion native MCP client

**Development source, not a qualified native installation.** This guide describes
the Rust GTK4 application and local Rust MCP sidecar in this source tree, not
the historical Tauri application. The protocol advertises 83 tools. That is
the schema inventory, not evidence that every operation is attached to a
native page or that every model, animation or export is supported. A tool can
return an explicit refusal when the owning page, source, state or format is
unqualified. Do not retry by changing unrelated settings or invoking the old
frontend as a fallback.

## Build, start and permission

Build both native binaries from the same source revision as described in the
[root README](../README.md). From a clean source checkout, using the example
target directory in that README:

```sh
M2M_UI_STATIC_ROOT="$PWD/native-assets" \
M2M_MCP_SIDECAR_PATH="$PWD/target/native/debug/mesh2motion-rust-fork-desktop-mcp" \
"$PWD/target/native/debug/m2m-ui-gtk4"
```

These are source-build commands, not an installer or a live qualification
receipt. The application locates the sidecar through an explicit absolute
`M2M_MCP_SIDECAR_PATH`, or a sibling executable named
`mesh2motion-rust-fork-desktop-mcp`. Use the matching, reviewed static payload.

Open **Settings → Integrations / MCP** and press **Enable**. The host is off
by default; explicitly launching the GTK binary with `M2M_MCP_ENABLE=1` is an
alternative local opt-in. Use **Test connection** and **Copy config** after
enabling. The latter copies the actual binary and socket path, rather than a
guessed path or account ID. For clients that use an `mcpServers` JSON object,
the copied stdio configuration has this shape (placeholders are not valid
paths):

```json
{
  "mcpServers": {
    "mesh2motion-rust-fork-desktop": {
      "command": "<absolute path to matching Rust MCP sidecar>",
      "env": {
        "M2M_MCP_IPC_ENDPOINT": "<actual socket path from Copy config>"
      }
    }
  }
}
```

On Linux the application owns a private Unix socket in its runtime directory;
the host requires a private non-symlink directory, mode 0600 socket and
matching peer UID. Use the actual path returned by the GUI. Stdio protocol
bytes use stdout; diagnostics use stderr. Tools do not execute shell commands
or accept arbitrary filesystem paths.

The sidecar also contains an optional Linux autostart facility
(`M2M_MCP_AUTOSTART_APP=1`), which requires the exact IPC endpoint and can start
an absolute executable specified by `M2M_MCP_APP_PATH`. Its built-in default
executable path is from historical packaging, **not** a qualified GTK install
path. Keep autostart disabled for the source-built workflow unless you
explicitly choose, configure and qualify it against the native binary and
static assets. This guide makes no claim that an existing installed app is
this source revision.

### Streamable HTTP

For a compatible client, the same native panel offers **Start HTTP** with a
local port (default 8766), **Test HTTP** and **Copy HTTP config**. HTTP is
opt-in, restricted to IPv4 loopback, session-bound and bearer-authenticated;
the managed sidecar uses the same private application socket. Copy the actual
endpoint and temporary token; do not expose the port to the network or include
that token in public configs, logs or screenshots. **Stop HTTP** revokes its
HTTP process/token while local IPC can remain enabled; **Disable** stops both
and returns agent-owned authoring control. An absent, disabled, stale or
disconnected host is not success.

Native persistent commit, commit-undo and delete operations require visible
owner confirmation. GUI-owned draft handoff is a separate explicit
authorization, not implied by enabling the host. A rejected or expired
confirmation is not permission. Do not infer native auto-approval from older
Tauri UI descriptions.

## Tool groups (83 protocol tools)

The inventory is defined in
[`mcp-server/src/lib.rs`](../crates/mcp-server/src/lib.rs)
(`MCP_TOOL_NAMES`) and compared against actual router schemas by
[`server.rs`](../crates/mcp-server/src/server.rs).
Here are the exact names grouped by workflow. Inspect live `tools/list` for
required arguments, and actual application results for availability and
refusals.

- Inspect: `application_get_status`, `renderer_get_state`, `rigs_list`,
  `animations_list`, `scene_inspect`, `skeleton_get_catalog`.
- Navigate and select: `application_set_page`, `application_select_rig`,
  `application_variation_catalog`, `application_select_variation`.
- Library and saved clips: `animation_library_catalog`, `animation_library_status`,
  `animation_library_playback`, `animation_library_import_glb`,
  `animation_saved_clip_catalog`, `animation_saved_clip_get`,
  `animation_open_saved_clip`, `animation_delete_saved_clip`.
- Drafts: `animation_create_draft`, `animation_import_draft`,
  `animation_get_draft`, `animation_set_bone_keyframes`,
  `animation_validate_draft`, `animation_preview_draft`,
  `animation_commit_draft`, `animation_cancel_draft`, `animation_undo_commit`,
  `animation_export_draft`, `animation_session_status`, `animation_cancel_session`.
- Shared history and handoff: `animation_edit_history`, `animation_undo_edit`,
  `animation_redo_edit`, `animation_draft_handoff_status`, `animation_attach_draft`.
- Pose observation: `animation_pose_guide`, `animation_pose_presets`,
  `animation_observe_pose`, `animation_capture_view`.
- Managed file export: `animation_export_glb`.
- Managed model import: `rigging_import_catalog`, `rigging_import_glb`,
  `rigging_import_fbx_catalog`, `rigging_import_fbx`.
- Create: `rigging_get_state`, `rigging_load_reference_model`,
  `rigging_select_template`, `rigging_bind_model`, `rigging_transform_model`,
  `rigging_edit_bone`, `rigging_undo`, `rigging_redo`.
- Geometry and branch review: `rigging_geometry_review`,
  `rigging_branch_review`, `rigging_candidate_review`.
- Weight painting: `rigging_preview_weights`, `rigging_mesh_vertices`,
  `rigging_paint_vertices`, `rigging_weight_undo`, `rigging_weight_redo`,
  `rigging_weight_test_mode`, `rigging_finish_weight_painting`.
- Remix: `remix_get_state`, `remix_set_slots`, `remix_playback`.
- Viewport: `viewport_get_state`, `viewport_set`.
- Retarget: `retarget_get_state`, `retarget_select_source`,
  `retarget_auto_map`, `retarget_set_mapping`, `retarget_continue`,
  `retarget_listing_state`, `retarget_playback`,
  `retarget_set_arm_extension`, `retarget_back_to_mapping`,
  `retarget_export_glb`, `retarget_export_fbx`.
- Retarget review and policy: `retarget_chain_coverage`,
  `retarget_motion_evidence`, `retarget_set_motion_limits`,
  `retarget_set_adaptive_chains`, `retarget_seam_review`.

### Native page authority and current limitations

The [native controller](../crates/m2m-ui-gtk4/src/mcp_controller.rs)
dispatches only against the actual authoritative page. Use
`application_set_page` with `explore`, `create`, `retarget`, `remix` or
`new-animation`, wait for the real page/status, and refresh state tokens and
rig/clip identities. Navigation cannot discard active authoring or rigging
input. Stale tokens, mismatched rigs, unsupported operations, and active
pointer edits can explicitly refuse.

- **Explore** has native rig/variation selection and library catalog/status/
  playback routes. The shared protocol still lists
  `animation_library_import_glb`, but Explore's native dispatcher does not
  currently route its LibraryImport operations. The ordinary Explore
  `animation_export_glb` prepare route is also not attached. These shared
  schemas are not evidence of completed native Explore import/export.
- **New Animation** supports native revision-bound draft operations and
  explicit GUI handoff. Inspect the actual draft after a GUI edit or stale
  response. The native observation adapter requires New Animation to be
  active, the owner not interacting, and an authorized matching draft. Match
  camera, dimensions, rig fingerprint, revision and timestamp before using
  synchronized joint projections or returned image blocks. A visible
  confirmation is required for persistent changes.
- **Use Your Model** and **Use Your Rigged Model** use the managed import
  routes below, and do not silently replace an existing model or mapping.
- **Create geometry review** can fit a current template and propose
  independently verified paths for explicit preview/acceptance; it does not
  bind or infer complete anatomy. `rigging_branch_review` opens exact
  source/member/donor evidence and accepts only an actual previewed proposal
  token. Manual reviewed disjoint intents may be batched atomically; ambiguous
  or overlapping memberships refuse. `rigging_candidate_review` adds named
  `review_support` and `preview_candidate` actions through that same native
  worker. It requires the current state/review/source identities, explicit
  support and sealed candidate digest, reviewed donor and metric policy for
  preview. It never implicitly applies or accepts anatomy. The actual
  viewport review and branch acceptance are separate actions. It is not a
  blanket auto-rig or material/physics qualification.
- **Weight painting** uses actual Create vertex IDs, bounded strokes (1–256
  distinct indices) and the GUI history. Request
  `open_weight_painting: true` during bind for the optional post-bind stage;
  read the actual linked test-animation list and use
  `rigging_weight_test_mode` instead of Explore playback on this page.
  `rigging_finish_weight_painting` advances the accepted native workflow.
- **Remix** uses exact upper/lower slot IDs and state token, commits the pair
  atomically and supplies a composed ID for managed GLB export. Use
  `remix_playback` for actual select/play/pause/seek. There is no remote
  mutation of a hidden editor.
- **Retarget** starts with exact source and target selection; review
  auto-mapping or explicit stable bone pairs (null source clears one).
  `retarget_chain_coverage` reports geometry support, not confirmed semantic
  anatomy. `retarget_motion_evidence` reports authored local rotations and
  speeds without imposing limits. `retarget_set_motion_limits` and
  `retarget_set_adaptive_chains` change explicit reviewed policies, not source
  takes or arbitrary anatomy. Empty selections clear the respective policy
  as specified in the schema. `retarget_seam_review` reports exact topology/
  influence evidence and may evaluate a bounded private proposal on specified
  takes by job ID, same state/session, poll/cancel; no repair is implicitly
  applied or file handed out. Continue to the actual listing for playback and
  export. Unsupported mappings, incomplete geometry or format semantics refuse.
- **Viewport** state is based on actual accepted render observations.
  Camera/target adjustments are specifically routed on Explore and Create;
  other pages can refuse unsupported fields. Both position and target are
  required together for camera movement; active pointer interaction or
  turntable can block it. View-only changes do not authorize rig/draft edits.

## Managed import and export boundaries

On Linux the managed data directory is derived from the user's absolute
`XDG_DATA_HOME`, or absolute home directory plus `.local/share`. The catalog
returns the actual managed `mesh2motion-rust-fork-desktop/imports` directory.
Place only owner-selected source files there. Read filename, SHA-256 and
current page/rig token from the actual paged catalog/state before importing.
The native Create/Retarget model GLB transport admits up to 64 MiB;
animation GLB and managed FBX transports admit up to 16 MiB. The native
loader can reject smaller files for unsupported semantics or resource limits.
Symlinks, arbitrary paths and external dependencies are not authorized.

- `rigging_import_glb` accepts a self-contained model GLB; explicit
  Create-only `rerig_geometry=true` removes prior rig/animations from a private
  copy while preserving the original file. Retarget preserves the imported
  authored rig rather than silently re-rigging it.
- `rigging_import_fbx` uses the separate exact FBX catalog and the native
  Rust loader, one raw FBX with contained resources, without an external
  companion file read or a legacy fallback.
- `animation_library_import_glb` retains its shared 16 MiB schema and matching
  rig requirement, but the current native Explore route is unimplemented as
  noted above.

For **Remix**, export the returned composed ID via `animation_export_glb`,
using its state token as expected catalog revision, matching fingerprint,
and no mirroring. For **Retarget**, use the actual listing token and target
fingerprint with `retarget_export_glb`. Both require safe filename stems and
refuse unsupported requested data. The direct Retarget FBX tool
`retarget_export_fbx` requires one to eight selected listing IDs, exact token
and fingerprint, explicit compatible bone naming and a preset:
`unity` / `unreal` for qualified ordinary diffuse targets, or
`source-skin` for qualified source-material or nonordinary sources with
original bone names. The dedicated native encoder refuses unqualified
features instead of routing through legacy Three.

Successful managed exports report actual path, byte length, digest and clip
count after verification; failures must not publish incomplete output.
Files go in the managed exports directory (not an arbitrary client path),
and existing files are not overwritten. Current shared transport caps
export files at 32 MiB. General GUI and MCP feature/format parity, physics
authoring and packaging remain separate qualification tasks.
