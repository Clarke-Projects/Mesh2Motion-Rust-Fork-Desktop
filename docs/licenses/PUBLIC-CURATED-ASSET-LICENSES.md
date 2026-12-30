# Curated humanoid art — attribution and license supplement

The software license (MIT) does not replace the licenses applying to character
art. The following entries cover the five visible curated human character
choices and their associated files. The original source and attribution pages
are retained below; no sponsorship or endorsement by the original creators is
implied.

## CC0 characters

- **Male mannequin (split-face)** — original artwork by **Quaternius**, adapted
  for Mesh2Motion by Mesh2Motion contributors; split-face UV/atlas adjustment
  and supporting preview rendering by Clarke-Projects contributors. Released
  under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
- **Female mannequin** — **Quaternius**, distributed in Mesh2Motion's
  articulated character library. [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
- **Zombie** — **Kenney.nl**, adapted to Mesh2Motion's rig and distributed
  in the original Mesh2Motion character library under its CC0 designation.
  [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
  Kenney also independently publishes [Animated Characters 3](https://kenney-assets.itch.io/animated-characters-3)
  (including zombie skins) under CC0. The precise upstream pack-to-mesh
  derivation has not been independently reconstructed; the exact distributed
  Mesh2Motion model and its creator attribution are pinned below.

The original project's source-art CC0 and Quaternius CC0 notices are preserved
in [MESH2MOTION-ASSETS-CC0-LICENSE.txt](MESH2MOTION-ASSETS-CC0-LICENSE.txt)
and [QUATERNIUS-CC0-LICENSE.txt](QUATERNIUS-CC0-LICENSE.txt). Credit is not
a condition of CC0, but the original creators deserve and retain it.

## CC BY 4.0 characters

- **Sintel**, from the open film *Sintel*: © **Blender Foundation / Blender
  Studio and the Sintel production team**. Character rig published by
  Andy Goralczyk (v1, Blender 2.80) and Beau Gerbrands (v2, Blender 3.4).
  Creator's source: [Sintel character rig v1](https://studio.blender.org/characters/5d41a32b8307e9cd1023fa78/v1/)
  and [v2](https://studio.blender.org/characters/5d41a32b8307e9cd1023fa78/v2/).
  License: [CC BY 4.0 International](https://creativecommons.org/licenses/by/4.0/).
  Changes: Mesh2Motion adaptation to its humanoid skeleton, runtime materials,
  GLB export/optimization and generated thumbnail; this fork redistributes the
  exact Mesh2Motion GLB and PNG unchanged.
- **Bunny (JC/The Rabbit)**, from *Big Buck Bunny*: © **Blender Foundation /
  Blender Studio and the Big Buck Bunny production team**. Original rig by
  Nathan Vegdahl, updated by Wayne Dixon and Hjalti Hjalmarsson; character
  rig published by Andy Goralczyk (v1, Blender 2.80) and Beau Gerbrands
  (v2, Blender 3.4). Creator's source: [Bunny character rig v1](https://studio.blender.org/characters/5d4046ba8bcf3aae3bb20ff7/v1/)
  and [v2](https://studio.blender.org/characters/5d4046ba8bcf3aae3bb20ff7/v2/).
  [Production credits](https://studio.blender.org/projects/big-buck-bunny/pages/credits/).
  License: [CC BY 4.0 International](https://creativecommons.org/licenses/by/4.0/).
  Changes: Mesh2Motion adaptation to its humanoid skeleton, runtime materials,
  GLB export/optimization and generated thumbnail; this fork redistributes the
  exact Mesh2Motion GLB and PNG unchanged.

Both Blender Studio character pages explicitly identify CC BY, and
[Blender Studio's licensing terms](https://studio.blender.org/terms-and-conditions/)
specify version 4.0 by default. Its [remixing policy](https://studio.blender.org/remixing/)
identifies Blender Foundation as the copyright holder. The [full legal code](https://creativecommons.org/licenses/by/4.0/legalcode.en)
and [license deed](https://creativecommons.org/licenses/by/4.0/) explain
redistribution and adaptation rights, attribution, source/license links,
identifying modifications and the prohibition against additional restrictions.
The licenses do not imply trademark permissions or endorsement. The original
character titles and rights-holder notices must accompany redistribution,
including exported/modified character artwork. CC BY is a separate art
license and does not impose ShareAlike licensing on the software.

The Blender Studio version pages establish the character identity and creator
license but the precise original source .blend version used by Mesh2Motion has
not been independently established; both known versions carry CC BY. The
distribution identity below pins the actual adapted Mesh2Motion payload.
Inspection of each shipped GLB found one embedded character texture (Sintel:
image Sintel, materials SintelMaterial and Hair; Bunny: image rabbit,
material Rabbit), with no external image URI. This does not independently
reconstruct all historical texture authorship.

## Exact distribution provenance and retained hashes

The official Mesh2Motion app distribution is
[commit 017169ae6f7574d8fa75d893c38c2776386ca40b](https://github.com/Mesh2Motion/mesh2motion-app/commit/017169ae6f7574d8fa75d893c38c2776386ca40b).
Its [character licensing and credit definitions](https://github.com/Mesh2Motion/mesh2motion-app/blob/017169ae6f7574d8fa75d893c38c2776386ca40b/src/lib/RigConfig.ts)
and its static asset manifest identify the respective sources. Original
Mesh2Motion source-art repo:
[commit 5f5b23426cca0de00093cd6ac81797cf95644278](https://github.com/Mesh2Motion/mesh2motion-assets/commit/5f5b23426cca0de00093cd6ac81797cf95644278)
with source paths `rig-variations/human-base.blend`,
`rig-variations/human-mannequin-female.blend`,
`rig-variations/human-zombie.blend`,
`rig-variations/human-sintel.blend` and
`rig-variations/human-bunny.blend` identified by the original distribution
manifest. The latter two retain their specific CC BY licenses despite the
source-art repository's general CC0 designation.

SHA-256 inventory (relative paths, exact bytes):

| File | SHA-256 |
| --- | --- |
| `native-assets/assets/human/variations/base.glb` | `0f4d69ed8c9a8b7ff4a4567c1ef8aa192a791837d00fc2944d3b9a68d1a475a6` |
| `native-assets/variation-previews/human/base.png` | `6f061ff4d72475ae031f8bcc03bd5741520407da413a55d0bc1eff811bb8ce1b` |
| `native-assets/assets/human/variations/mannequin-split-face.glb` | `c111706492d5305a7582e9519b371dc6cfb25d7a82e7493ae7a015bce4885e84` |
| `native-assets/variation-previews/human/mannequin-gold.png` | `cf458308f248ae9a59e90d50c92fd47e2ac1401bc8faf4ad5f4079d14717fb0b` |
| `native-assets/assets/human/variations/mannequin-female.glb` | `9fefe4da6f3777634929227df04a1cbc8977c2bf1a1b0568e0c3e7c6fe960c68` |
| `native-assets/variation-previews/human/mannequin-female.png` | `494aa258515d4148931734f185127421ac8aaa8af04a490bb615a6784b725486` |
| `native-assets/assets/human/variations/zombie.glb` | `118a7ec40fa2a965be1717b91cf8edf1979de7a86fc132d63672ca37d1a795a6` |
| `native-assets/variation-previews/human/zombie.png` | `e6adc5c3de56514753f9762bd0460211306bd4a06c0cdf52051b671e0c8879b0` |
| `native-assets/assets/human/variations/sintel.glb` | `4279836f77e3018964382cb74f1b4b681c1b76fb5a54809219e32c9de99ae117` |
| `native-assets/variation-previews/human/sintel.png` | `fc5301abd9205babaeb8ffc3f1399e64d0f2a9530b8ba6745f41e0614917a260` |
| `native-assets/assets/human/variations/bunny.glb` | `149d8658c6b2acbdee3d9031c1e8c9873f0ef099268253d822e31fb61e6bcf64` |
| `native-assets/variation-previews/human/bunny.png` | `366c587f9b52f274ac813f3623fcb941bbc04828b795fac936a9741b0d6f6ecf` |

The base male GLB and its base preview (if retained as native reference
resources) are not additional curated visible models. The split-face model
and gold preview are documented CC0 derivatives; the remaining ten entries
were verified to be byte-identical to their respective official Mesh2Motion
app Git blobs. In particular Sintel's GLB/PNG object IDs are
`29f0e13bfae4670665c439fae2f20dcb649600be` /
`0ce7751fd52f668d3f5b2fcd54885ecefa247824`; Bunny's are
`8fa3e33105b5704336ba1bdb89b07922114c9ccf` /
`fb9f3b5423bb5ff7a327f8371492becf65bbeb49`. License/provenance
information is additional to the exact inventory in [ASSET-PROVENANCE.md](ASSET-PROVENANCE.md).
