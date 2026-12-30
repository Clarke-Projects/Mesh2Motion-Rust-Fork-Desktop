# Attribution and retained license texts

This is an unofficial independent fork derived from Mesh2Motion by Scott
Petrovic and contributors. Inherited upstream notices remain in the tree:

- [Upstream MIT license](native-assets/licenses/LICENSE-MIT.MD).
- [Upstream CC0 text](native-assets/licenses/LICENSE-CC0.MD).

The following additional notices retain the license texts for known
components or independently inspected source/reference implementations:

- [Three.js MIT license](docs/licenses/THREE-MIT-LICENSE), the historical
  frontend's Three.js dependency and renderer reference.
- [meshoptimizer MIT license](docs/licenses/MESHOPTIMIZER-MIT-LICENSE.md),
  the pinned meshopt codec/reference used for interoperability checks.
- [tinyNeDO Apache-2.0 license](crates/m2m-deform-physics/third_party/tiny_nedo/LICENSE)
  and its [upstream NOTICE](crates/m2m-deform-physics/third_party/tiny_nedo/NOTICE),
  including the retained NeDO and Newton attributions.

First-party fork software is released under the [MIT license](LICENSE), with
upstream copyright retained and new fork contributions attributed to
Clarke-Projects and contributors. Third-party code and assets retain their
own applicable license texts, copyright notices and attribution requirements.

The [retained art provenance inventory](docs/licenses/ASSET-PROVENANCE.md) records exact official upstream source/distribution identities and specified CC0 fork derivatives. Source-art license texts are preserved as [Mesh2Motion source-art CC0](docs/licenses/MESH2MOTION-ASSETS-CC0-LICENSE.txt) and [Quaternius CC0](docs/licenses/QUATERNIUS-CC0-LICENSE.txt). Upstream credits include Quaternius, Kenney.nl and Kay Lousberg.

The retired historical embedded WebAssembly artifact is retained only in the pinned historical source revision, with its [runtime dependency notices](docs/licenses/WASM-DEPENDENCIES.md) and [Rust standard-library copyright notices](docs/licenses/RUST-STD-COPYRIGHT-library.html). Its publication-only [source-location privacy derivative](docs/licenses/WASM-PRIVACY.md) preserves executable code and documented host/digest behavior.

These notices identify reviewed retained scope, not a blanket grant for unrelated assets, externally supplied content or other binaries. Known creator-conflict and unresolved third-party asset payloads are excluded. No third-party license is replaced by the root MIT license.

## Curated humanoid model supplement

The five visible humanoid models and retained male reference data are documented in [the public curated asset license supplement](docs/licenses/PUBLIC-CURATED-ASSET-LICENSES.md). Sintel and Bunny are credited Blender Studio / Blender Foundation derivatives under CC BY 4.0; their attribution and modification notices must accompany redistribution. The earlier CC0 provenance inventory describes the frozen base subset; the public curated supplement adds the two reviewed CC BY models, not unrelated assets.
