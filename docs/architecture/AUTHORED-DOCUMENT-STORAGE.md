# Authored animation document, saved library and storage authority architecture

[Architecture atlas](README.md) · [QA, deployment and migration gates](QA-AND-MIGRATION.md)

Status snapshot: 2026-12-25/26 development tree. **Live in the normal desktop application** means the actual GUI and optional MCP call this code today. **Standalone/QA-only** means a qualified candidate component or deliberately isolated test path; it is not the normal application's writable library. Do not equate independent tests of a journal/format with a completed product migration.

## 1. Live dataflow: one application-owned authoring workflow

```text
                  GUI New Animation / Explore / saved clips
                  newAnimation/newAnimationWorkspace.ts
                              │
                   SharedDraftController (TS)
                              │
MCP client ── native local transport / sidecar ── trusted request event
                              │                    │
                              └──────┬─────────────┘
                                     ▼
                            FrontendAuthoringBridge
                           authoringBridge/service.ts
                     AuthoringDispatcher + owner/session
                    expected rig, revision, request binding
                                     │
                      ┌──────────────┼────────────────┐
                      ▼              ▼                ▼
                 draft document   real pose        saved-clip
                 and edit history engine/preview   catalog/get/open/delete
                 store.ts            │                │
                      │              │                │
                      └───── commit / undo ───────────┘
                                  owner approval
                  binding = session, request, rig, revision, digest
                                     │
                                     ▼
                             ApplicationOwner (TS)
                        authoringBridge/applicationOwner.ts
                         │ storage succeeds before live insert
                 ┌───────┴────────────┐
                 ▼                    ▼
          authoredLibrary.ts     actual StepAnimationsListing
          LegacyStorageSerializer clip conversion, stable authored-ID
          localStorage v1        tag, replace/select, preview rendering
          (LIVE authority)
                 │                    │
                 └── real confirmed catalog/receipt + UI change event
```

- `mesh2motion-app/src/animation-document/sharedDraft.ts::SharedDraftController` delegates GUI operations to the active bridge; `authoringBridge/service.ts::FrontendAuthoringBridge` accepts and routes the existing operations through `authoringBridge/dispatcher.ts::AuthoringDispatcher`. `authoringBridge/attach.ts` installs bridge hooks against the actual engine; the native host's IPC/HTTP bridge does not create a second GUI scene. `src-tauri/src/mcp_http.rs`, `src-tauri/src/lib.rs` and `src-tauri/mcp-server/src/server.rs` are native transport/authorization and tool routing. Existing 72 public MCP tool schema fingerprint is explicitly locked in `server.rs` (`54390dc3e35a1447b2d3205a08b73975bfbc0765154c03e92a604fdd0badb45e`). The document-storage changes do not add normal MCP tools.
- `animation-document/types.ts` + `validation.ts` own TS wire/document validation used by the actual scene. `animation-document/store.ts::InMemoryAnimationDocumentStore` owns current frontend draft/committed in-memory revision history. `liveRigAdapter.ts` reads the real skeleton, `rigIdentity.ts` fingerprints inverse-bind-derived rest data and bone hierarchy, `conversion.ts` translates document tracks to actual animation clips. `enginePreview.ts` and the authoring bridge preview/capture path evaluate the actual scene. They are distinct from persisted authored clip storage.
- `FrontendAuthoringBridge` `draft_commit` checks current live rig, supplied/expected revision and validated next document, binds the request to SHA digest/revision/live rig/session, obtains authorized approval, stops preview, commits its in-memory store, then calls `ApplicationOwner.apply_committed_clip`. On insertion failure the in-memory commit is compensated and the current draft remains; a prior unrelated commit must not be rolled back. `draft_undo` inserts the replacement before removing exact current revision, then finalizes; failure compensates only the pending insertion. Since `db071e6`, `ApplicationOwner` retains a checked serializer transaction until `finalize_last()`: visible frames render in memory immediately, optional persisted preview waits until successful actual commit/undo finalization (digest-bound new mutation). This prevents its own cache write from invalidating pending compensation. Empty drafts remain editable but commit/preview preflight refuses no channels before approval or mutation. This is a genuine live workflow, not a held Rust repository transaction.
- **Stable saved ID vs live catalog ID vs revision:** `authoredLibrary.ts::save_authored_document_once` computes `SHA256(JSON.stringify(document))`, identifies existing clip by name + rig identifier + fingerprint; exact digest and revision idempotence returns existing ID, changed keyframes replace in place and keep the saved ID. `ApplicationOwner` attaches the persisted ID as `authored-id:<id>` metadata; actual listing `entry_id` can differ. This is why existing MCP commit receipts return both `stored_id` and `entry_id`. Copy/open from saved clip preserves distinct naming and source provenance; it does not mutate underlying saved clip merely by opening.
- `FrontendAuthoringBridge.saved_catalog/get/open/delete` reads the same `authoredLibrary.ts` catalog, checks `stored_id` and `saved_clip_digest`, exact live rig for open, no dirty draft replacement, and name distinctness for copy. Delete binds exact stored ID/digest/revision/rig + trusted request/session and owner confirmation; rechecks after approval/deadline; then removes matching actual visible entries after persistence succeeds. GUI `newAnimation/newAnimationWorkspace.ts` and `lib/processes/animations-listing/StepAnimationsListing.ts` now call the same `authoringBridge/savedLibraryDelete.ts::delete_saved_from_listing` and `FrontendAuthoringBridge.delete_saved_from_gui` after existing GUI confirmation, exact expected saved digest, actual listing identity and same no-active-draft/store/history/preview guard as MCP. The serializer holds the pending deletion through real listing removal; on failure checked compensation restores exact source and actual removed clip pairs, preview cache and prior selection (restored entry IDs remapped in owner records). If source changed, refuse compensation and preserve latest bytes, expose reconciliation without falsely restoring a stale projection. Runtime-only custom imports and bundled protection unchanged. The strict saved catalog rejects damaged/duplicate records; tolerant display reads can filter invalid ones. A future migration must use strict complete inspection, not tolerant display filtering.

## 2. Live saved record, digest and actual preview restore

```text
m2m.authored-animations.v1  (WebKit localStorage)
   JSON array ≤20 records / ≤4 MiB
   stable id, document(v1), source_name, saved_at,
   optional preview_frames/preview_version/document_digest
        ├─ read/view: load_authored_documents (tolerant legacy)
        ├─ strict read: saved_clip_catalog / require_saved_clip
        ├─ write: save_authored_document_once / preview / delete
        └─ AUTHORED_LIBRARY_CHANGED → GUI workspace refresh

Actual Human/model listing transition on startup or rig switch
 Mesh2MotionEngine.ts::process_step_changed → restore_authored_documents
      ├─ compare identifier + bone IDs/names/hierarchy/rest/fingerprint
      ├─ compatible only: draft_document_to_clip + actual listing insert
      └─ stale derived preview (version != 3 or empty)
           → generate_authored_preview (real renderer capture)
             or generate_skeleton_preview (existing actual projected rig)
           → set_stored_preview_frames → full legacy JSON-array write
```

`authoredLibrary.ts` is still synchronous and authoritative through one private in-WebView `LegacyStorageSerializer` (`58e0fc3`, `db071e6`): sole raw adapter, exact well-formed UTF-8 snapshot SHA/byte length and absence vs present-empty, local owner epoch/generation, pending writer gate, checked readback, exact-token finalize/compensation, digest-bound preview and projection invalidation. Writes preserve valid full records and stable IDs, enforce limits and may explicitly discard only derived preview cache if size pressure; `generate_authored_preview` or existing skeleton projection creates preview frames from evaluated actual pose. The real restore can write a new preview even during startup. This matters because a raw legacy migration hash acquired before restore is not necessarily still current after it. `saved_clip_digest` is the established JavaScript **document** SHA over `JSON.stringify(document)`; optional historical `document_digest` is persisted metadata and may be absent/stale; neither is an exact native **whole-library** CAS hash. The Rust payload SHA is exact source UTF-8 bytes including order/whitespace, not a semantic document fingerprint. Do not round-trip unrelated numbers through a different serializer.

Actual independently recorded Human Explore fingerprint `1a167d80d91326d763af6c04914790d814010341d843008129ca2102d7f4c31d`; New Animation `e02f544092433209e1360d242ed35e969bb50688d12cdc7136c5a51b61e4280a` (see the public historical rig identity tables). The independently authored public no-rest document in `src-tauri/m2m-document/tests/fixtures/owned-animation-documents/` retains the latter fingerprint and exact ordered catalog. `liveRigAdapter.ts::check_rig_compatibility` rejects no-rest documents if the live fingerprint differs, while explicit rest-bearing documents can be qualified by actual topology and numerical rest checks. The first historical private old-preview QA run failed with a generic marker; this was strong reason the original fixture was ineligible, not proof the actual race ran. Follow-up `13c949a` used a rest-bearing fixture and closed-stage diagnostics. It did **not** invent a new fingerprint or suppress restore. That corrected historical two-process old-preview race passed: ordinary preview regeneration changed the exact legacy source SHA, stale native migration was refused, the latest key was preserved, native revision 1 bytes and manager fingerprint were unchanged. The historical private fixture and exact payload receipts are retained separately; the public synthetic revision 13 rest-compatible replacement is intentionally not claimed as that native qualification.

Current compensation in `persist_authored_document` and `delete_authored_document_transaction` is checked against the exact transaction's committed raw token; external source change refuses rollback, preserves latest bytes and requires reconciliation. It is an in-WebView synchronous gate, **not cross-process browser CAS**. Local owner generation detects observed ABA, not unobserved external ABA. The pure freeze primitive is tested but not activated in normal runtime. Actual application-wide lifetime admission and startup-before-preview restoration are required for native authority cutover.

### Exact mixed interpolation live preview (e8f066b)

```text
validated actual AnimationDocument
   ├─ uniform segments → ordinary isolated Three mixer
   └─ mixed STEP/LINEAR/SLERP → canonical evaluator → reusable local pose
          → actual compatible Bone transforms, world/GPU Skeleton matrices
          → existing native renderer/WebGL projection
                    (no approximation or exportable AnimationClip)
```

`authoringBridge/livePreview.ts::LiveDraftPreview` and `animation-document/preview.ts` choose one exact playback mode. `authoringObservation/poseEvaluation.ts` applies cached bind TRS and evaluated local channels to actual live compatible skeletons; shared Bone identities posed once and every GPU Skeleton buffer updated, incomplete alias hierarchies refused. On stop/replacement/exception restore exact original pose, preserve player timestamp across mode/revision changes; failed replacement restores previous preview. Mixed active edit and undo/redo preflight exact mode, Float32 key-time collision still refuses before mutation. Strict normal Three/glTF conversion refuses unsupported mixed discontinuous/continuous tracks for commit/export before approval or store writes; original draft remains editable and JSON-exportable. No custom approximation claimed. `coordination/reports/M2M-035-A0/animation-step-interpolation.md`: 140/140 focused tests across 12 files, targeted ESLint/full TSC, actual Three Skeleton/Bone/SkinnedMesh programmatic verification at nine timestamps, world/GPU matrices and exact non-rest original pose restoration, ordinary STEP roundtrip regressions preserved. Not a native visual capture or restarted owner app.

## 3. Rust typed document / MCP mirror: qualified, not storage authority

```text
src-tauri/m2m-document/src/lib.rs
   AnimationDocument / Rig / Bone / RestTransform / Channel / Keyframe
   typed v1 intrinsic validation + LiveRigCatalog
                         ▲ re-export exact shared DTO/validator
                         │
src-tauri/mcp-server/src/animation_document.rs
   AnimationDraftStore (Arc<Mutex<BTreeMap<session, draft>>>)
   session-scoped native mirror, revision and rig checks
                         │
   existing authenticated IPC / local HTTP bridge → real frontend owner
```

`m2m-document` extraction `bfff5c5` preserves public sidecar reexports, typed validation, fixture schema and existing session semantics; no application-owned stored library was moved. Later `422c84a`/`642e84a` improve frontend wire boundary and topology/draft checks. Standalone Rust and frontend validation are intentionally inspected for exact acceptance differences (optional rest fields, malformed duplicate channels, parent shape/fingerprint, digest serialization); legacy reader remains protected from an unverified strict migration. Exact JS wire digest oracle `81bf347` pins three source cases (actual legacy/current animation docs and deliberately noncanonical insertion order/Unicode/signed zero/exponent spellings): `jsWireDigestParity.test.ts`, `m2m-document/tests/js_wire_digest.rs`, fixture generator+oracle under `m2m-document/tests/fixtures/`. Existing JS parser/stringifier bytes and SHA checked against independent Node crypto and Rust SHA over exact supplied compact wire bytes. A compact legacy array may contain exact contiguous document bytes; verified substring is usable only if the existing recorded JS digest matches. Pretty/changed wire form or missing/stale historical digest requires explicit existing JS adapter confirmation or typed incompatibility, no guessed rehash from Rust serde. This is a digest contract oracle, not a new export/authority implementation. The pure Rust shared document library is independent of renderer/FBX import/export and scene graph. Importers emit/consume runtime animation or asset data; they are not a second authored-document authority.

## 4. Native persistence and authority candidates (not live in normal app)

```text
Explicit private synthetic QA source → authored_library_migration.rs
  optional Linux feature, exact strict parse, bounded receipt, no write
        │ private guarded QA only (actual local native GUI)
        ▼
  m2m-persistence::Repository (standalone exact-byte file)
     authored-library.v1  [canonical header | immutable original | current]
     persistent .authored-library.lock; replace(expected rev + payload SHA)
     create_new temp → write/flush/sync → readback exact SHA → atomic rename
     → directory sync; post-rename sync failure is committed/uncertain
        │
  m2m-persistence::authority (pure journal, not current app routing)
     canonical marker generation + SHA, explicit phases/known proof requirements
        │
  authority_marker.rs (standalone marker and lease tests PASS)
     separate lifetime OS owner lock + fixed marker atomic persistence
     typed legal transition intents, validated exact marker CAS
        │
  Future qualified owner adapter (not implemented/activated)
     real lifetime ownership + freeze ALL legacy writers + external backup
     source/target recheck + explicit authority marker commit + GUI projection
```

`src-tauri/m2m-persistence/src/lib.rs::parse_legacy/Repository` preserves exact raw array and immutable original throughout revisions, including optional preview and unknown-but-valid rig records; no remapping/partial migration, max 20 records/4MiB each. Native header exact length/hash, transaction lock guards read/revision+digest compare/stage/rename; `restore_original(expected)` is explicit new revision, never delete-first. Standalone A3.1 plus A3.3c.2 real process exit tests cover pre-rename and post-rename process death (not device power-loss), ENOSPC injection, standalone sync failure receipt and true concurrent processes/initializers. Atomic repository cannot make a cross-WebKit/native transaction by itself.

`authored_library_migration.rs`, `authored_library_migration_qa.rs`, `*_qa.inc.rs`, `authored_library_migration_probe.rs`, `mesh2motion-app/src/animation-document/authoredLibraryMigrationQa.ts`: explicitly separate Linux feature + private XDG/HOME/Wayland/DBus guard, exact synthetic fixture, no real owner profile or source selection. A3.2 historical actual native read-only dry run; A3.3a historical private initialization/idempotence; A3.3b historical actual two separate processes using the same disposable profile, revision 1→2→3 native CAS/restore, old replace/restore refused. Corrected exact wire oracle confirmed every unaffected byte, after earlier serde floating-point last-bit drift was detected and fixed with targeted raw edit. The historical original and revision 2 payload SHA receipts remain private; restored revision 3 matched the original byte-for-byte. The archived actual source never changed by migration; the private native file never became GUI's authority. The public replacement wire fixtures retain the same 66-bone identity and revision, no-rest/rest-bearing, raw correction, digest and error contracts with independently authored keyframes. Native and live optional QA requalification for the replacements is separate from the historical evidence.

Pure `authority.rs::AuthorityJournal/recovery_decision` (`89718a5`) states:

```text
Legacy (only this store writable)
   → Preparing [blocked, owner lease, frozen exact legacy snapshot]
   → Prepared [blocked, verified distinct external original backup + native rev1]
   → NativeActive [only native writable, exact source/repo/backup recheck]
   → RollbackPreparing [blocked, latest native snapshot and old source]
   → RollbackPrepared [blocked, verified latest backup + exact staged source]
   → Legacy [retained native backup/repo, not deleted or silently adopted]
Any phase → Reconciliation [blocked, prior state preserved]
```

Generation **and** canonical journal wire SHA are the marker CAS. No missing/invalid marker fallback, no ignored interruption, no automatic reinit over retained native repo, stale/mismatched source/backup/lease/revision refuses. The pure module is an instruction validator, not a filesystem lock or real backup proof. A future marker adapter must qualify actual observations. `authority_marker.rs` candidate uses explicit existing canonical private root, fixed `authored-library-authority.v1`, `.authored-library-authority-owner.lock` separate from transaction lock, RAII actual OS lock, typed state transitions only, atomic same-directory write and explicit sync uncertainty/reopen. This is standalone and no ordinary runtime invokes it. Verify final status in durable marker report, not this map's snapshot.

## 5. Required next routing change and rollback guarantees

The actual normal legacy writer is now unified behind the synchronous service, with checked GUI/MCP projection compensation. A future native asynchronous adapter must preserve that same transaction/confirmation contract; native ordinary commands remain disabled until a private cutover rehearsal establishes actual lifetime single-writer lease. Legacy adapter remains active while candidate is prepared, no dual writing; freeze ALL writers before capturing exact source, recheck after backup/native creation and before marker commit. Independently verified private external original backup required in addition to embedded copy. Preserve source, stable IDs, JS document digest/request confirmation and unknown-rig records. After committing durable NativeActive marker, one confirmed revisioned projection drives GUI/MCP immediately; native storage becomes sole authority, legacy key remains unchanged as backup/downgrade source. On missing/corrupt native, blocked reconciliation, never fallback to stale legacy.

Rollback after native edits requires explicit expected current native revision+digest, latest independently verified distinct backup, source conflict/compatibility check, actual private staged exact latest legacy payload while both writers frozen, durable Legacy marker activation only after verification. Crash before marker leaves candidate unauthoritative and blocks ambiguous state; failure after atomic rename but before directory sync is explicit uncertainty, reopen/verify before further actions. No automatic restore of pre-migration source over newer saves. Older version unable to check marker cannot safely downgrade without controlled export/launcher path. Real owner migration requires separate approved qualified release; no currently active normal feature switches this authority.

## 6. Evidence and open gates

- Current shared Rust document and standalone persistence gates passed 27 ordinary tests plus strict Clippy including the durable marker milestone; subprocess worker deliberately ignored in top-level listing but actually invoked by parent races. Current normal frontend/sidecar schema compatibility, live GUI/MCP workflows separately tested; source validation hardening does not make native persisted state authoritative.
- Historical actual private dry/write/restart and exact raw independent proofs are archived separately; the first stale fixture attempt failed and the corrected rest-bearing fixture passed the actual stale-source gate. Public fixture generation and independent wire-digest checks are documented in `src-tauri/m2m-document/tests/fixtures/owned-animation-documents/README.md`; they do not themselves establish the historical native/live acceptance. Durable marker isolated lock/fault/process gates passed; existing native GUI/MCP test suite and deterministic schema fingerprint remain regression gates.
- Remaining: actual native end-to-end verification of unified serializer and direct GUI deletion, A3.4a explicit private freeze rehearsal (no backend switch); A3.4b typed native adapter preserving exact existing JS confirmation digest proof; A3.4c explicit synthetic authority marker cutover/recovery/visual parity; A3.4d rollback/downgrade rehearsal, external backups; all-rig/actual native app and MCP compatibility, then separate owner decision. No app installation/profile migration claimed here.

Related plans: `coordination/plans/M2M-035-A2-document-domain-extraction.md`, `M2M-035-A3-native-library-foundation.md`, `M2M-035-A3-native-library-dry-run.md`, `M2M-035-A3-private-restart-and-cas.md`, `M2M-035-A3-stale-race-and-storage-authority.md`, `M2M-035-A3-authority-journal-foundation.md`, `M2M-035-A3-durable-marker-private-store.md`.
