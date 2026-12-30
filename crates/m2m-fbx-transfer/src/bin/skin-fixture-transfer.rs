fn main() -> Result<(), Box<dyn std::error::Error>> {
    use m2m_fbx_scene::node_graph::KnownGraphFixture;
    serde_json::to_writer(
        std::io::stdout().lock(),
        &m2m_fbx_transfer::skin_scene_transfer::decode_known_bind(KnownGraphFixture::Bind.bytes())?,
    )?;
    Ok(())
}
