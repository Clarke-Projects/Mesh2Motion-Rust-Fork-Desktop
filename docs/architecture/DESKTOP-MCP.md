# Desktop shell, MCP and application bridge

[Architecture atlas](README.md) · [Workflow routes](WORKFLOWS-UI.md) · [Document/storage](AUTHORED-DOCUMENT-STORAGE.md)

## Normal path and ownership

```mermaid
sequenceDiagram
 participant C as Local MCP client
 participant S as Rust sidecar rmcp
 participant H as Tauri host IPC
 participant F as Frontend authoring bridge
 participant E as Actual mounted app engine/editor
 C->>S: JSON-RPC tool + expected revision/state token
 S->>H: Bounded authoring or snapshot/observation IPC
 H->>F: Versioned Tauri event + request/deadline
 F->>F: Permission, replay/shape/identity/session checks
 F->>E: Actual route/owner edit or read
 E-->>F: Real state/revision/readback + GUI notification
 F-->>H: Versioned response
 H-->>S: IPC response or bounded capture chunks
 S-->>C: Typed structured result / image or export receipt
 E-->>H: Separate sanitized live snapshot publisher
```

**Process boundary:** normal Linux packaged desktop has two normal cooperating executables (Tauri GUI, optional sidecar), plus the isolated native viewport helper. Sidecar stdio is default; optional managed Streamable HTTP binds loopback and uses per-session token. Sidecar does not own/edit an independent scene or committed library. The GUI is still the draft/scene/library owner; Rust sidecar maintains only a session-owned mirror and checks exact real owner readback.

| Responsibility | Actual source / entry point |
|---|---|
| Shell bootstrap, command registry, host feature state | [`src-tauri/src/main.rs`](../../src-tauri/src/main.rs), [`lib.rs`](../../src-tauri/src/lib.rs) `run`, `McpHostState`, `AuthoringBridgeState`, `make_authoring_handler`, `make_pose_observation_handler`, `make_pose_image_chunk_handler`, `mcp_host_enable/disable/status`, `renderer_native_*` |
| Sidecar startup and transports | [`mcp-server/src/main.rs`](../../src-tauri/mcp-server/src/main.rs) `main`, opt-in validated Linux autostart, `--http-port` / `--managed-http-port`; [`http.rs`](../../src-tauri/mcp-server/src/http.rs) `serve`, session/token handling; Tauri [`mcp_http.rs`](../../src-tauri/src/mcp_http.rs) process lifecycle and config |
| Actual tool implementation | [`server.rs`](../../src-tauri/mcp-server/src/server.rs) `Mesh2MotionMcp`; [`server/args.rs`](../../src-tauri/mcp-server/src/server/args.rs) request DTOs/schema; [`server/observation.rs`](../../src-tauri/mcp-server/src/server/observation.rs) session-owned observation/capture and disposal. Rust public 72 schemas canonical SHA pinned below |
| IPC boundary / snapshots | [`ipc.rs`](../../src-tauri/mcp-server/src/ipc.rs) `IpcClient`, `IpcRequest`, `IpcResponse`, `IpcMethod`; [`host.rs`](../../src-tauri/mcp-server/src/host.rs) `McpHost::start_with_handlers`, local same-UID socket, bounded requests; [`store.rs`](../../src-tauri/mcp-server/src/store.rs) `SnapshotStore`, `publish_json`, fresh/stale diagnostics; [`model.rs`](../../src-tauri/mcp-server/src/model.rs) snapshot model |
| Actual frontend publication | [`integrations/mcp/attachControl.ts`](../../mesh2motion-app/src/integrations/mcp/attachControl.ts) `maybe_attach_desktop_control`; [`ControlPublisher.ts`](../../mesh2motion-app/src/integrations/mcp/ControlPublisher.ts) `attach_control_publisher`; [`EngineControlHost.ts`](../../mesh2motion-app/src/integrations/mcp/EngineControlHost.ts), `contracts.ts`, `sanitize.ts`, `ControlSession.ts`; old [`control/`](../../mesh2motion-app/src/control/) is mainly compatibility reexports, no second state owner |
| Live mutation bridge | [`authoringBridge/attach.ts`](../../mesh2motion-app/src/authoringBridge/attach.ts) actual app+rig attachment, [`rigLifecycle.ts`](../../mesh2motion-app/src/authoringBridge/rigLifecycle.ts) reattachment, [`tauriAdapter.ts`](../../mesh2motion-app/src/authoringBridge/tauriAdapter.ts), [`service.ts`](../../mesh2motion-app/src/authoringBridge/service.ts) `FrontendAuthoringBridge`, `build_handlers`, `require_document`; [`dispatcher.ts`](../../mesh2motion-app/src/authoringBridge/dispatcher.ts), [`types.ts`](../../mesh2motion-app/src/authoringBridge/types.ts), [`replayLedger.ts`](../../mesh2motion-app/src/authoringBridge/replayLedger.ts), [`permission.ts`](../../mesh2motion-app/src/authoringBridge/permission.ts) |
| Permissions / confirmations | [`confirmationPanel.ts`](../../mesh2motion-app/src/authoringBridge/confirmationPanel.ts), [`applicationOwner.ts`](../../mesh2motion-app/src/authoringBridge/applicationOwner.ts), [`animation-document/confirmation.ts`](../../mesh2motion-app/src/animation-document/confirmation.ts); trusted request/session/live rig/revision/document digest exact binding, GUI requires user action for deletion/handoff; session disable/revocation cancels or detaches agent edits as applicable |
| Session draft mirror | [`animation_document.rs`](../../src-tauri/mcp-server/src/animation_document.rs) `AnimationDraftStore`, [`m2m-document`](../../src-tauri/m2m-document/) pure DTO + validator, frontend [`animation-document/store.ts`](../../mesh2motion-app/src/animation-document/store.ts) current draft/committed owner; details in storage map |
| Observation/vision | [`pose_observation.rs`](../../src-tauri/mcp-server/src/pose_observation.rs) versioned request/image chunks; [`authoringObservation/service.ts`](../../mesh2motion-app/src/authoringObservation/service.ts), [`poseEvaluation.ts`](../../mesh2motion-app/src/authoringObservation/poseEvaluation.ts), [`cameraGeometry.ts`](../../mesh2motion-app/src/authoringObservation/cameraGeometry.ts), [`capture.ts`](../../mesh2motion-app/src/authoringObservation/capture.ts). Synchronized rig/revision/time+camera, actual retained PNG/JPEG via bounded chunks; capture-only neutral lighting not a viewport/scene mutation. |
| Managed local import/export | [`managed_import.rs`](../../src-tauri/mcp-server/src/managed_import.rs) `catalog`, `load_checked`, `validate_self_contained_glb`; [`managed_export.rs`](../../src-tauri/mcp-server/src/managed_export.rs) `write_verified`; front [`importArtifacts.ts`](../../mesh2motion-app/src/authoringBridge/importArtifacts.ts), [`exportArtifacts.ts`](../../mesh2motion-app/src/authoringBridge/exportArtifacts.ts). Explicit owner-staged local file, SHA, size, state tokens, contained GLB only; no arbitrary path/URI/symlink. Export owner-visible verified artifact, never silent overwrite |
| Settings UI / local provisioning | [`ui/settings/SettingsDropdownManager.ts`](../../mesh2motion-app/src/ui/settings/SettingsDropdownManager.ts), [`integrations/mcp/McpSettingsPanel.ts`](../../mesh2motion-app/src/integrations/mcp/McpSettingsPanel.ts), [`McpHostApi.ts`](../../mesh2motion-app/src/integrations/mcp/McpHostApi.ts), [`settings-dropdown.css`](../../mesh2motion-app/src/settings-dropdown.css): local status, enable/disable, copy config, HTTP start/stop/test and expandable tool inventory; no global session settings writes |

## Shared Rust authority at the transport boundaries

```mermaid
flowchart LR
  N[Native IPC host] --> R[Shared replay policy in m2m-document]
  B[Browser dispatcher / page / observation ledger] --> W[Shared Rust WASM ABI] --> R
  N --> NS[Native HashMap and FIFO receipt storage]
  B --> BS[Actual browser Map and Set storage]
  U[Managed upload and import routes] --> G[Shared GLB containment, canonical chunk and upload lifecycle Rust policy]
  U --> BY[Host-owned real bytes, clock observation and Three loader]
```

The shared [replay policy](../../src-tauri/m2m-document/src/replay_policy.rs) owns duplicate/stale/capacity order, eviction and default limits. Native sequence values keep their full u64 precision; browser values keep JS-safe f64 semantics. The hosts retain real ID/watermark storage; no second mutable scene or replay authority is introduced. Actual native duplicate/stale/cross-route and independent-session receipts passed in the [d6fc8de qualification](../../coordination/reports/M2M-035-IMPORT-DISPATCH-QUALIFICATION/REPLAY-POLICY-NATIVE-QUALIFICATION.md).

Managed resource policy is shared through [managed_glb](../../src-tauri/m2m-document/src/managed_glb.rs), [managed_transport](../../src-tauri/m2m-document/src/managed_transport.rs), and [managed_upload_policy](../../src-tauri/m2m-document/src/managed_upload_policy.rs). The browser sends only bounded header/JSON/metadata observations or individual raw chunks; the actual payload buffer and model loader remain host-owned. The [401f268 qualification](../../coordination/reports/M2M-035-IMPORT-DISPATCH-QUALIFICATION/MANAGED-UPLOAD-POLICY-NATIVE-QUALIFICATION.md) covers all nine actual rigs plus the known Human variant. The shared [authoring contract](../../src-tauri/m2m-document/src/authoring_contract.rs) now owns the exact 69 native serde operation values, UTF-8 identifier and frame extent, deadline, and browser JSON-safe sequence admission. The native typed host keeps full u64, and browser shape observation (seven own fields, object payload) calls the shared Rust WASM semantic bounds on both dispatcher and independent page-control routes before replay. [96d5eb6 qualification](../../coordination/reports/M2M-035-IMPORT-DISPATCH-QUALIFICATION/AUTHORING-CONTRACT-NATIVE-QUALIFICATION.md) proves the four formerly admitted direct-browser malformed classes are refused and repaired sequences accepted, plus ten actual native typed malformed-and-repaired IPC requests. The separate [pose observation contract](../../src-tauri/m2m-document/src/observation_contract.rs) shares the four operation values, common scalar/frame bounds, safe observation sequence domain and MIME/caller image limits across native and browser. [eaa7ee4 qualification](../../coordination/reports/M2M-035-OBSERVATION-CONTRACT/NATIVE-QUALIFICATION.md) reproduces and closes the direct-browser nonfinite image-cap defect; 29 actual typed IPC receipts and all nine rig workflows pass. Capture, view geometry, retained-image lifecycle, response/chunk routing and owner/permission lifecycle remain explicit host gates; do not infer full TypeScript retirement.

## Tool families — actual 72 staged schemas

Canonical sorted JSON schema SHA-256 `54390dc3e35a1447b2d3205a08b73975bfbc0765154c03e92a604fdd0badb45e` verified by querying actual `tools/list` in normal staged native library run, not by counting a static list. The [client guide](../MCP-CLIENT.md) has the actual tool instructions. Groups: app status/renderer/scene/rig catalog; page and canonical/variation selection; library and managed custom animation GLB import/playback; saved authored clips; draft create/import/validate/edit/preview/commit/cancel/undo; shared edit history and GUI attach; camera presets and observation/capture; actual GLB export; Create reference GLB import/model transform/template/bind; skin weights preview/paint/history/test; Remix slots/playback; Retarget source/mapping/listing/playback/export; viewport controls.

### Important contracts

- `coordination/contracts/authoring-bridge-v1.md`, `animation-document-v1.md`, `mcp-pose-observation-v1.md` are versioned wire contracts. Resource and schema checks are in code; historical docs may state older tool counts.
- Whole authoring IPC frame limit 256 KiB; document domain limits 256 bones, 512 channels, 4096 keys; managed GLB file caps and chunk bounds separately enforced. Do not conflate document limit with file/import limit.
- Rely on current `skeleton_get_catalog`, actual fingerprint and state token/revision; stale, disposed, foreign session, unsupported route, nonmatching catalog and malformed document refuse. No mock success, no silently substituted blank draft. The 642e84a transport-only exact shape guard rejects malformed provided create/validate inputs/forged rig while preserving intentional absent/null Rust Option; legacy saved-library compatibility is handled separately.
- `application_set_page` changes actual mounted workflow. The lifecycle retires previous bridge rather than editing a hidden listing. Stable catalog identities and `applicationOwner` receipt are used for real UI workflows; do not write directly to snapshots or sidecar mirror.
- Use private environment in QA: no real owner socket, token, WebKit storage or session service mutation. `M2M_MCP_AUTOSTART_APP=1` is explicit client configuration only; tests must unset it. IPC private directory and host lifecycle constraints documented in [QA map](QA-AND-MIGRATION.md).
