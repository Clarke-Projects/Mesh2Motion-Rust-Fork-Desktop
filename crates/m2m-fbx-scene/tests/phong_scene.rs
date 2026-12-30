use m2m_fbx_scene::node_graph::GraphError;
use m2m_fbx_scene::phong_scene::{project_known_phong, PhongError, RawScalar, UnsupportedPhong};
use m2m_fbx_scene::uv_graph::KnownUvFixture as F;
use m2m_scene::{AlphaMode, ColorSpace, Limits, MaterialModel, NodeId, TextureRole, Wrap};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::SourceId;
#[test]
fn actual_two_ordinary_canonical_scenes_bind_each_primitive_material_and_image() {
    for f in [F::Independent, F::Sampling] {
        let p = project_known_phong(f, f.bytes(), &Limits::default()).unwrap();
        assert!(
            !p.full_scene_supported()
                && !p.exact_filtering_supported()
                && !p.rendered_shading_supported()
        );
        let s = p.validated().scene();
        assert_eq!(
            (
                s.nodes.len(),
                s.meshes.len(),
                s.primitives.len(),
                s.materials.len(),
                s.textures.len(),
                s.images.len(),
                s.samplers.len()
            ),
            (1, 1, 2, 2, 1, 1, 1)
        );
        assert_eq!(
            p.validated().world(NodeId::new(0)),
            Some(p.split().geometry().node_world())
        );
        for (i, prim) in p.split().primitives().iter().enumerate() {
            let actual = &s.primitives[i];
            assert_eq!(
                actual.material,
                Some(p.material_map()[&prim.source_material])
            );
            assert_eq!(actual.positions, prim.positions);
            assert_eq!(actual.corner_to_position, prim.corner_to_position);
            assert_eq!(actual.triangles, prim.triangles);
            assert_eq!(
                actual.corner_normals.as_ref().unwrap(),
                &prim.corner_normals
            );
        }
        let color = &s.materials[p.material_map()[&SourceId(758014747)].index()];
        let blue = &s.materials[p.material_map()[&SourceId(593787144)].index()];
        assert!(matches!(
            color.model,
            MaterialModel::Phong {
                diffuse: [1., 1., 1., 1.],
                specular: [0.25, 0.25, 0.25],
                shininess: 25.,
                emissive: [0., 0., 0.]
            }
        ));
        let MaterialModel::Phong {
            diffuse,
            specular,
            shininess,
            emissive,
        } = blue.model
        else {
            panic!("actual Phong material")
        };
        let raw_blue = [0.03999999910593033, 0.11999999731779099, 0.6399999856948853];
        assert_eq!(diffuse, [raw_blue[0], raw_blue[1], raw_blue[2], 1.]);
        assert_eq!(specular, raw_blue.map(|x| x * 0.25));
        assert_eq!(shininess, 25.);
        assert_eq!(emissive, [0.; 3]);
        assert_eq!(color.alpha, AlphaMode::Opaque);
        assert_eq!(blue.alpha, AlphaMode::Opaque);
        assert!(color.double_sided && blue.double_sided);
        let [binding] = color.textures.as_slice() else {
            panic!("actual direct diffuse binding")
        };
        assert_eq!(binding.role, TextureRole::BaseColor);
        assert_eq!(binding.color_space, ColorSpace::Srgb);
        assert_eq!(
            (
                binding.offset,
                binding.scale,
                binding.rotation,
                binding.uv_set
            ),
            ([0., 0.], [1., 1.], 0., 0)
        );
        assert_eq!(binding.texture, p.texture_map()[&SourceId(459126450)]);
        assert!(blue.textures.is_empty());
        let texture = &s.textures[binding.texture.index()];
        assert_eq!(texture.image, p.image_map()[&SourceId(748114149)]);
        assert_eq!(texture.sampler, Some(p.sampler_map()[&SourceId(459126450)]));
        let image = &s.images[texture.image.index()];
        assert_eq!(image.encoded.len(), 623);
        assert_eq!(image.dimensions, Some([2, 2]));
        assert_eq!(
            image.sha256,
            Some(
                p.split().geometry().uv().material().videos[0]
                    .raw
                    .content
                    .sha256
            )
        );
        let sampler = &s.samplers[texture.sampler.unwrap().index()];
        assert_eq!(
            sampler.wrap_u,
            if f == F::Sampling {
                Wrap::Clamp
            } else {
                Wrap::Repeat
            }
        );
        assert_eq!(sampler.wrap_v, Wrap::Repeat);
        assert_eq!((sampler.min, sampler.mag), (None, None));
        // Source absence/template is not conflated with effective canonical values.
        assert!(!p.raw().materials[0]
            .props
            .iter()
            .any(|r| r.name == b"DiffuseFactor"));
        assert_eq!(
            p.raw()
                .material_template
                .iter()
                .find(|r| r.name == b"DiffuseFactor")
                .unwrap()
                .values,
            [RawScalar::F64(1.0f64.to_bits())]
        );
        assert_eq!(
            p.raw()
                .texture_template
                .iter()
                .find(|r| r.name == b"UseMipMap")
                .unwrap()
                .values,
            [RawScalar::I32(0)]
        );
        assert!(p.raw().videos[0]
            .png
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[3] == 255));
    }
}
#[test]
fn unsupported_other_known_material_semantics_refuse_whole_scene() {
    for (f, wanted) in [
        (
            F::Textured,
            UnsupportedPhong::UnspecifiedTransferOrTextureTint,
        ),
        (F::Variants, UnsupportedPhong::NormalAndOpacityBinding),
        (
            F::SharedVideo,
            UnsupportedPhong::TextureTransformAndSpecularRole,
        ),
        (
            F::DistinctVideo,
            UnsupportedPhong::TextureTransformAndSpecularRole,
        ),
        (
            F::MultiUv,
            UnsupportedPhong::TextureTransformAndSpecularRole,
        ),
    ] {
        assert!(
            matches!(project_known_phong(f,f.bytes(),&Limits::default()),Err(PhongError::Unsupported(e)) if e==wanted)
        );
    }
    let f = F::Sampling;
    assert!(matches!(
        project_known_phong(f, F::Independent.bytes(), &Limits::default()),
        Err(PhongError::Source(GraphError::UnapprovedBytes))
    ));
    assert!(matches!(
        project_known_phong(f, &f.bytes()[..f.bytes().len() - 1], &Limits::default()),
        Err(PhongError::Source(GraphError::UnapprovedBytes))
    ));
    let limits = Limits {
        encoded_bytes: 622,
        ..Limits::default()
    };
    assert!(project_known_phong(f, f.bytes(), &limits).is_err());
}
