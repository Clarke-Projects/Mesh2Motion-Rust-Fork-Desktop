# AlphaSource / PremultiplyAlpha semantics resolution

The raw AlphaSource/PremultiplyAlpha semantics on the varying-alpha tops were checked
against pinned SDK/source authority. Old opaque flags are neutral only when opacity is
proven; ambiguous/premultiplied flags require an explicit straight-alpha candidate
and typed refusals for negative cases.

## 1. What the fixtures ACTUALLY carry (raw evidence)

The alpha fixtures inherit a complete **`PropertyTemplate "FbxFileTexture"`** in
Definitions (Blender exporter default set; detected by the loader at
`editor_raw.rs:357-385` — Definitions → ObjectType "Texture" → PropertyTemplate
"FbxFileTexture"; opt-in association, `editor_raw.rs:83-85` "never implicitly mixed"):

| Property | Template value | Object-level value | sampler() sees |
|---|---|---|---|
| TextureTypeUse | 0 | — | 0 ✓ (gate ==0) |
| **AlphaSource** | **2** | (candidates: **2** explicit) | 2 ✓ (gate ∈{0,2}) |
| **Texture alpha** | **1.0** | (candidates: **1.0** explicit) | 1.0 ✓ (gate ==1.0) |
| **PremultiplyAlpha** | **1** | (candidates: **0** explicit) | template 1 / candidates 0 ✓ (gate ∈{0,1}) |
| CurrentTextureBlendMode | 1 | — | not read by sampler gate |
| CurrentMappingType | 0 | — | 0 ✓ (gate ∈{0,6}) |
| UVSwap | 0 | — | 0 ✓ |
| UseMipMap | 0 | — | 0 ✓ |
| UseMaterial | 0 | **1** | 1 ✓ (object wins, gate ==1) |
| UVSet | "default" | TextureUV / DetailUV | per-texture ✓ |
| WrapModeU/V | 0 | **1 / 1** | 1/1 == t.wrap ✓ |
| Translation/Rotation | (0,0,0) | — | ✓ placement vectors present |
| Scaling | (1,1,1) | — | ✓ |
| TextureRotationPivot/TextureScalingPivot | (0,0,0) | — | ✓ |

`sampler()` (`layered_sample_plan.rs:83-139`) resolves each flag **object-first, template
fallback** (`prop()` :97-102). So the flagless object properties in the original six
fixtures do NOT cause a missing-flag refusal — the template supplies them, and the flag
gate (:120-130) PASSES. The varying-alpha tops are then refused at the IMAGE gate
(`:214-216` "varying layered image alpha not yet qualified") — a typed refusal, as required.

## 2. Semantics via pinned source authority

- **AlphaSource=2** — Blender exporter default (`export_fbx_bin.py:400`:
  `(2, "p_enum", False)` with comment *"Black (i.e. texture's alpha), XXX name guessed!."*
  ⇒ 2 ≈ "the texture's own alpha channel"; the label itself is admittedly guessed).
  Project-qualified precedents: phong route REQUIRES `AlphaSource == 2`
  (`phong_scene.rs:312`); editor raw template test uses 2 (`editor_raw.rs:1848`);
  layered sampler allows {0, 2} (`layered_sample_plan.rs:122`). ⇒ **2 = file alpha
  channel, supported**; 1 (RGB-derived luminance alpha) is the ambiguous value ⇒ refused.
- **PremultiplyAlpha=1** — Blender exporter default True (`export_fbx_bin.py:402`);
  phong route requires ==1 (`phong_scene.rs:313`); sampler allows {0, 1}
  (`layered_sample_plan.rs:123`). SDK plain-boolean semantics: true ⇒ RGB already
  premultiplied by alpha. ⇒ **0 = straight alpha, supported**; 2 = out of domain ⇒ refused.
- **Texture alpha=1.0** — neutral multiplier; fbx-rs default 1.0
  (`scene_material.rs:1784`); sampler requires ==1.0 (`:127`).
- **Verification item (unchanged):** FBX SDK `EAlphaSource` enum LABEL names are not present
  in any pinned source (fbx-rs reads only `Texture alpha`; Blender's comment admits the
  guess). The VALUES {0,2}×{0,1} are qualified by the project routes above; exact SDK
  label mapping stays a verification item against FBX SDK 2020 headers.

## 3. Neutrality proof — why the template's PremultiplyAlpha=1 is NOT neutral here

- **a255 (proven-opaque top):** every pixel α=255 ⇒ premultiplied interpretation is the
  identity (rgb×1 == rgb). Template PremultiplyAlpha=1 is **neutral — opacity proven**.
- **a0/a127 (varying tops):** the PNGs are **straight-alpha data** (rgb NOT multiplied by
  coverage — e.g. (0,200,100) at α=127; a premultiplied reading would un-premultiply to
  (0, 200·255/127, 100·255/127) = (0, 401, 201) → clamp = wrong color). Template
  PremultiplyAlpha=1 therefore **misdescribes** the data ⇒ semantic mismatch. Current Rust
  refuses these at the image gate (`:215`) — correct, and kept as a typed refusal.

## 4. Explicit straight-alpha candidates (created)

Object-level overrides win over the template in `sampler()` (`prop()` object-first). The
candidates carry on BOTH textures: **PremultiplyAlpha=0 (explicit straight), AlphaSource=2
(file alpha channel), Texture alpha=1.0 (neutral)** — the documented supported setting for
straight-alpha varying coverage. Everything else (source IDs, UVs, PNG bytes, arrays,
connections, geometry) is byte-identical to the corresponding source-over fixture.

| Fixture | top α | overrides | binary sha256 (12) | twin sha verified |
|---|---|---|---|---|
| alpha-straight-a0 | 0 | PM=0, AS=2, TA=1.0 | 3e8e64304878 | videos/modes/alphas/op ✓ |
| alpha-straight-a127 | 127 | PM=0, AS=2, TA=1.0 | f0777ba77c4c | ✓ |
| alpha-straight-a255 | 255 | PM=0, AS=2, TA=1.0 | d3dd4084dcb5 | ✓ |
| alpha-negative-alphasource1 | 255 | AS=1 (ambiguous) | 8673e66993a2 | ✓ |
| alpha-negative-premultiply2 | 255 | PM=2 (out of domain) | 4c1ab1f10889 | ✓ |

Verification per candidate (generator-internal, all passed): object-level overrides present
with exact values/types; **template defaults intact** (AlphaSource=2/PremultiplyAlpha=1/
Texture alpha=1.0 unchanged); PNG bytes identical to counterparts; arrays/connections exact;
ASCII twins re-parsed with the pinned fbx-rs 0.1.4 syntax layer.

## 5. Negative proofs (typed refusals, pinned)

| Case | Fixture / state | Expected refusal (canonical 884a3a14) |
|---|---|---|
| N16 AlphaSource=1 (ambiguous RGB-derived) | alpha-negative-alphasource1.fbx | Unsupported `unqualified layered file sampler flags or alpha source` (layered_sample_plan.rs:122,129) |
| N17 PremultiplyAlpha=2 (out of domain) | alpha-negative-premultiply2.fbx | Unsupported `unqualified layered file sampler flags or alpha source` (:123,129) |
| N18 varying alpha + PremultiplyAlpha=1 (mismatch) | alpha-source-over-a0/a127.fbx | Unsupported `varying layered image alpha not yet qualified` (:215,216) — kept refused even after any straight-alpha patch |

## 6. Twin role (per HAL 6886)

ASCII graph twins with Content dropped are **parse/preservation witnesses, NOT contained
alpha render qualification** — recorded as such; alpha qualification rests on the binary
fixtures + independent decode + closed-form expectations (ALPHA-FBX-FIXTURES.md).