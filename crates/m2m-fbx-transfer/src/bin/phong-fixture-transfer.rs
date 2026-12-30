fn main() -> Result<(), Box<dyn std::error::Error>> {
    use m2m_fbx_scene::uv_graph::KnownUvFixture;
    let fixture = match std::env::args().nth(1).as_deref() {
        Some("independent") => KnownUvFixture::Independent,
        Some("sampling") => KnownUvFixture::Sampling,
        _ => return Err("only exact two known Phong fixtures accepted".into()),
    };
    serde_json::to_writer(
        std::io::stdout().lock(),
        &m2m_fbx_transfer::phong_scene_transfer::decode_known_phong(fixture.bytes())?,
    )?;
    Ok(())
}
