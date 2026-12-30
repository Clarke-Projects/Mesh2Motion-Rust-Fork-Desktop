# Independently authored material/UV fixture provenance

These four byte-pinned synthetic FBX 7.4 fixtures are relocated from historical internal QA so the source crate and its tests do not require private QA directories. All source geometry, UVs and image pixels were originally generated specifically for the project. They contain no downloaded model, animation, external source image or user data.

* independent-material: source authored by the project in 932569475578c8e88f8ae31ef086036fa8aa0fd5. The included independent-material-oracle.py creates a 4-point, 2-triangle panel, two named materials, authored UV seams and a 2x2 RGBA image with four explicit pixels.
* transform-shared and multi-uv: 20123a2f3c2b24bf3968d926351afc0fbdd09562, independent-extended-texture-oracle.py imports only that synthetic authored source, adds exact UV and mapping transforms and shared Video graph.
* distinct-video-identity: 3cb1596ef08248564e39c1cd200b1b7eae269724, independent-video-identity-oracle.py clones that same synthetic Video object with a distinct ID, redirects one texture edge and updates counts. Equal bytes deliberately do not equate to identical source object identity.

The packed 623-byte PNG payload in every Video has SHA-256 7fb5918ac29fcbc8b70982e9175e3943731486d1d89812bdd4991e1537446276. No external reference is resolved. Embedded absolute paths refer exclusively to generated anonymous /tmp fixture scratch PNG locations; no home/project/user location or private URI is present. Retain them byte-exact because the fixture parser oracles explicitly pin raw record offsets, path lengths, and hashes. No file is fetched or read from those locations.

First-party synthetic fixtures and project-authored generator/oracle code follow the root project's applicable first-party licensing policy. This is not a license grant for Blender or unrelated third-party assets. The generators use Blender APIs but do not distribute Blender itself.

## Exact fixture and generator checksums
- 53f0f7e55e2290496a9866c03b67c97b37ea2062178922bfcec3a3dabf7ea65e  fixture-independent-material.fbx
- a43e34fcab9a550b397c76edadaca999b861e894c10e39f1f6cb338cd6524ca3  fixture-extended-texture-transform-shared.fbx
- a69f7ff1ab55e45eba98fd8767d9826319a9492ccf977f50d90c33620c98faa7  fixture-extended-texture-distinct-video-identity.fbx
- ef78d6fba488e7c95e01a22f2801931a26114223be29c7e9e5daaee224a96d27  fixture-extended-texture-multi-uv.fbx
- e6ae53515db4e33c3acd3289f11e03525469297750bf9917bbc1c6ecdedc7bbe  independent-material-oracle.py
- af46dab0398c8e73cc59e51c935f46870255f5bbc8044fba9cca028f3b141312  independent-extended-texture-oracle.py
- 08ab628fc82a8ee72158f19086ecafb1ac69bbbaf59f91ed01ff50ef8f63b306  independent-video-identity-oracle.py
