# FBX Layered Alpha — genuine binary/ASCII fixtures

The product uses Rust-native FBX code. Blender was used strictly as an independent raw
FBX tree writer/parser for QA fixtures, never as product code.

## Fixtures (fixtures/fbx/)

Base: `generic-layered-skin.fbx` (source IDs/UVs/geometry preserved exactly; sha in
manifest.json). Written with Blender's raw FBX tree writer (`io_scene_fbx`), never
Mesh2Motion's decoder/exporter.

| Fixture | binary sha256 (12) | modes | alphas | top sampled α | ASCII twin sha (12) |
|---|---|---|---|---|---|
| alpha-source-over-a0 | 0c8af6d9b814 | [0,0] | [1.0,1.0] | 0 | 44012b7fe879 |
| alpha-source-over-a127 | 5dd384254672 | [0,0] | [1.0,1.0] | 127 | 44012b7fe879 |
| alpha-source-over-a255 | ee79a6a1287e | [0,0] | [1.0,1.0] | 255 | 44012b7fe879 |
| alpha-negative-base-alpha | db10d91491aa | [0,0] | [0.5,1.0] | 255 | 330c214f78d5 |
| alpha-negative-screen-partial | 090566565a48 | [0,12] | [1.0,0.5] | 255 | 414a93c4762f |
| alpha-negative-multiply-partial | f459f00f409e | [0,2] | [1.0,0.5] | 255 | 8f991ab7c8ea |

All binaries 25,836 B; twins ~22.5 KB. **The three positive twins are graph-identical
by design** — the α variants live only in the embedded PNG bytes, and the ASCII twin
drops binary `Content` (no ASCII form; M2M-035-R1 ascii-twin-generator). Twin graph
equivalence is the point: same source graph, different image payloads.

### Source IDs (exact, from base fixture; VideoB new)

- VideoA `782339938` (AuthoredColors) → OO → LayerBase `248818115` (kept)
- VideoB `987747798` (AuthoredColorsTop, new) → OO → LayerTop `987747796` (retargeted from VideoA)
- LayerBase/LayerTop → OO → LayeredTexture `987747797` (LayeredDiffuse)
- LayeredTexture → OP DiffuseColor → Material `325319244` (AuthoredDiffuse)
- Definitions Video count +1; geometry/UV subtrees tree_eq-identical to base.

### Two independently authored embedded RGBA PNGs (2×2, 8-bit, top-down storage)

- **Base PNG** (VideoA): row0 [(10,20,30,255),(40,50,60,255)], row1 [(200,60,30,255),(90,80,70,255)].
  Sampled texel (TextureUV centroid): **row1 col0 = (200,60,30,255)** — opaque.
- **Top PNG** (VideoB, per variant): row0 [(255,0,0,255),(0,255,0,**0**)], row1 [(0,0,255,**127**),(0,200,100,**α**)].
  Sampled texel (DetailUV centroid): **row1 col1 = (0,200,100,α)** with α ∈ {0,127,255}.
  The image itself varies alpha: 0 (row0 col1), 127 (row1 col0), variant (row1 col1) —
  "varying top alpha including 0/partial/255" proven inside a single image.

### Sampling geometry

UV centroids (nondegenerate, from base fixture): TextureUV triangle (.2,.2),(.2,.3),(.35,.25)
→ centroid (0.25,0.25); DetailUV (.7,.2),(.7,.3),(.85,.25) → centroid (0.75,0.25).
Three flipY=true ⇒ V=0.25 samples the PNG **bottom row** (storage row1). Column from U
(0.25→col0, 0.75→col1).

## Per-sample expected linear results (independent closed-form, NOT Rust re-runs)

Composition: `Cnext = Cdst*(1-a) + Csrc*a`, `a = image_coverage * authored_layer_alpha`;
back-to-front; destination opaque (base 255 × Alphas[0]=1.0) ⇒ result alpha 1.
`srgb_to_linear(c) = c/255/12.92 if ≤0.04045 else ((c/255+0.055)/1.055)^2.4`.

- Cdst = linear(200,60,30) = [0.5775804404296506, 0.04518620438567554, 0.012983032342173012]
- Csrc = linear(0,200,100) = [0.0, 0.5775804404296506, 0.12743768043564743]

| Variant | a | expected linear RGB | derivation |
|---|---|---|---|
| a0 | 0.0 | [0.5775804404296506, 0.04518620438567554, 0.012983032342173012] | a=(0/255)*1=0 ⇒ Cnext=Cdst |
| a127 | 0.4980392156862745 | [0.28992273088233445, 0.31033941214091015, 0.06998593551029557] | a=(127/255)*1; Cdst*0.5019607843137255+Csrc*0.4980392156862745 |
| a255 | 1.0 | [0.0, 0.5775804404296506, 0.12743768043564743] | a=1 ⇒ Cnext=Csrc |

Sanity: a=0 ⇒ pure destination; a=1 ⇒ pure source; a127 midway — all exact float64.

## Negative expectations (typed refusals at canonical 884a3a14)

| Fixture | authored | expected Rust refusal |
|---|---|---|
| negative-base-alpha | Alphas [0.5,1.0] | Unsupported `layered first opacity must be opaque` (layered_sample_plan.rs:237-243) — destination must remain opaque |
| negative-screen-partial | [0,12] / [1.0,0.5] | Unsupported `unqualified layered blend mode or opacity` (:244-250) — screen requires full opacity |
| negative-multiply-partial | [0,2] / [1.0,0.5] | Unsupported `unqualified layered blend mode or opacity` (:244-250) — multiply requires full opacity |

## Proof chain (raw graph + independent compositing, per 6789)

1. **Binary re-parse** (Blender `parse_fbx`): exact source IDs, 2 Video nodes with
   byte-exact Content, exact BlendModes/Alphas, retargeted OO (videoA→base kept,
   videoB→top), geometry/UV subtree `tree_eq`-identical to base. (Generator-internal,
   all 6 variants asserted before write.)
2. **Independent PNG decode**: chunk CRCs valid, filter bytes 0, 18-byte IDAT payload,
   sampled texels exact, varying-alpha texels (row0col1 α=0, row1col0 α=127) proven.
3. **Pinned syntax layer**: ASCII twins re-parsed with fbx-rs 0.1.4 `syntax::parse`
   (verify_twin.rs, copied here): videos=[782339938,987747798], modes/alphas exact per
   variant, oo_count=18, op_diffuse=[(987747797,325319244)]. The binary fixtures were
   consumed by the twin generator through the same pinned layer — parseability proven.
4. **Independent compositing**: Python closed-form (above), not Rust re-runs.

## Tools / reproducibility

- `generate-alpha-fbx-fixtures.py` — `blender --background --python-exit-code 1 --python generate-alpha-fbx-fixtures.py -- <outdir>`
- ASCII twin: M2M-035-R1 `ascii-twin-generator.rs` in a scratch cargo project (`fbx-rs = "=0.1.4"`, single crate — not a workspace build)
- `verify_twin.rs` (this dir) — twin graph extractor; rebuild same way, `--bin verify_twin`

## What this enables next (awaiting HAL scope)

Per 6789: precise patch proposal for `layered_sample_plan` (bounded source-over path with
real RGBA coverage), Rust program + native WGPU layered fragment, export raw-alpha
preservation, and source/native roundtrip gates using these fixtures. No arbitrary
inferred modes; no active runtime edits from my side until scoped.