# Retained upstream art provenance

This source development fork preserves exact source association and the original publisher's CC0 art designation for the reviewed retained subset. This is not a blanket grant for unrelated content or full packaged-release clearance.

- Official app distribution: [pinned commit](https://github.com/Mesh2Motion/mesh2motion-app/commit/017169ae6f7574d8fa75d893c38c2776386ca40b); [app art license](https://github.com/Mesh2Motion/mesh2motion-app/blob/017169ae6f7574d8fa75d893c38c2776386ca40b/LICENSE-CC0.MD), [README](https://github.com/Mesh2Motion/mesh2motion-app/blob/017169ae6f7574d8fa75d893c38c2776386ca40b/README.md), [variation license and credits](https://github.com/Mesh2Motion/mesh2motion-app/blob/017169ae6f7574d8fa75d893c38c2776386ca40b/src/lib/RigConfig.ts).
- Official source art: [pinned commit](https://github.com/Mesh2Motion/mesh2motion-assets/commit/5f5b23426cca0de00093cd6ac81797cf95644278); [CC0 legal text](MESH2MOTION-ASSETS-CC0-LICENSE.txt), [Quaternius CC0 notice](QUATERNIUS-CC0-LICENSE.txt). Every retained manifest Blend path was confirmed in that official source-art tree.
- Original project credits: Scott Petrovic and contributors; Quaternius for base Human model/rig, animations and props; Kenney.nl for Zombie; Kay Lousberg for props. See [upstream contributor list](https://github.com/Mesh2Motion/mesh2motion-app/blob/017169ae6f7574d8fa75d893c38c2776386ca40b/src/lib/Generators.ts). The Kenney designation is the original publisher's explicit attribution and CC0 label for the exact distributed model, not an independently reconstructed original pack license.

## Reviewed variant and preview payload

25 of 27 reviewed files are exact official historical distribution blobs; the remaining two are the byte-reproduced Whale source-palette repair and documented fork-authored Gold preview.

| Variant | Creator credit | Source Blend | Distribution evidence |
| --- | --- | --- | --- |
| bird/eagle | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/bird-eagle.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/bird-eagle.blend) | Exact upstream GLB + PNG |
| bird/seagull | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/bird-seagull.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/bird-seagull.blend) | Exact upstream GLB + PNG |
| fox/base | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/fox-base.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/fox-base.blend) | Exact upstream GLB + PNG |
| fox/dog | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/fox-dog.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/fox-dog.blend) | Exact upstream GLB + PNG |
| fox/horse | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/fox-horse.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/fox-horse.blend) | Exact upstream GLB + PNG |
| fox/panda | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/fox-panda.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/fox-panda.blend) | Exact upstream GLB + PNG |
| human/base | Quaternius | [rig-variations/human-base.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/human-base.blend) | Exact upstream GLB + PNG |
| human/mannequin-female | Quaternius | [rig-variations/human-mannequin-female.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/human-mannequin-female.blend) | Exact upstream GLB + PNG |
| human/zombie | Kenney.nl | [rig-variations/human-zombie.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/human-zombie.blend) | Exact upstream GLB + PNG |
| kaiju/base | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/kaiju-base.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/kaiju-base.blend) | Exact upstream GLB + PNG |
| kaiju/trex | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/kaiju-trex.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/kaiju-trex.blend) | Exact upstream GLB + PNG |
| shark/shark | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/fish-shark.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/fish-shark.blend) | Exact upstream GLB + PNG |
| shark/whale | Mesh2Motion source-art repo; no separate creator in upstream UI | [rig-variations/fish-whale.blend](https://github.com/Mesh2Motion/mesh2motion-assets/blob/5f5b23426cca0de00093cd6ac81797cf95644278/rig-variations/fish-whale.blend) | Exact upstream GLB + PNG |


[Exact provenance manifest](ASSET-PROVENANCE.json) includes full retained SHA-256 and Git blob IDs, official source Blend IDs, source commit/tree/license IDs and static art file counts.

The hidden Fox/Horse is in the official asset manifest and source-art tree; its model and preview are exact upstream blobs. Canonical Shark is byte-identical to the named Shark variant. Whale's exact palette and deterministic repair have [source provenance](../../tools/asset-fixes/README.md). The new CC0 split-face mannequin is a fork derivative of the exact official Quaternius Male source; the new Gold preview renders that upstream model, both hashes matching archived authoring records.

The broader static art inventory contains 451 exact upstream asset files, two modified (Whale palette and Shark rest-pose correction) and one new split-face model. All 684 MP4 previews are exact upstream; 1368 WebP animated preview/poster derivatives were fork-generated from that inventory. Nine rig-reference images and five retained native test art inputs are exact upstream files. Six additional historical test art/archive inputs are preserved at the pinned historical source commit, not in current native assets.

Known creator-conflict and unresolved non-CC0 variants, their preview bytes and held third-party fixtures are excluded. Historical references to their metadata do not authorize redistribution. Third-party terms are unchanged; user-provided models and other unrelated assets are outside this scope.
