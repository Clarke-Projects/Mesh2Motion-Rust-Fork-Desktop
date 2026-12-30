use m2m_fbx_transfer::generic_texture_resources::project_layered_source_resources;
#[test]
fn actual_layered_skin_fixture_preserves_shared_video_and_uv_bindings() {
    let source = include_bytes!("fixtures/generic-layered-skin.fbx");
    let g = project_layered_source_resources(source, None).unwrap();
    assert_eq!(g.files.images.len(), 1);
    assert_eq!(g.files.images[0].dimensions, [2, 2]);
    assert_eq!(g.files.textures.len(), 2);
    let [comp] = g.composites.as_slice() else {
        panic!("one composite")
    };
    let [a, b] = comp.layers.as_slice() else {
        panic!("two ordered layers")
    };
    assert_eq!([a.mode, b.mode], [0, 4]);
    assert_eq!([a.alpha, b.alpha], [1., 0.35]);
    let at = g
        .files
        .textures
        .iter()
        .find(|t| t.source_id == a.source_id)
        .unwrap();
    let bt = g
        .files
        .textures
        .iter()
        .find(|t| t.source_id == b.source_id)
        .unwrap();
    assert_eq!(at.uv_name, "TextureUV");
    assert_eq!(bt.uv_name, "DetailUV");
    assert_eq!(at.image, bt.image);
    assert_eq!(at.wrap, [1, 1]);
    assert_eq!(bt.wrap, [1, 1]);
    assert_eq!(g.material_bindings.len(), 1);
    assert_eq!(g.material_bindings[0].property, b"DiffuseColor");
    assert_eq!(g.material_bindings[0].texture_source_id, comp.source_id);
    assert_eq!(g.uv_bindings.len(), 2);
    assert_eq!(g.uv_bindings[0].uv_index, 0);
    assert_eq!(g.uv_bindings[1].uv_index, 1);
}
