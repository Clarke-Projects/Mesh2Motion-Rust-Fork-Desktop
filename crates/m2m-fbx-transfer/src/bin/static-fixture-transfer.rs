fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let bytes: &[u8] = match args.as_slice() {
        [name] if name == "transformed" => {
            include_bytes!("../../../fbx-loader/tests/fixtures/fixture-transformed.fbx")
        }
        [name] if name == "instanced" => {
            include_bytes!("../../../fbx-loader/tests/fixtures/fixture-instanced.fbx")
        }
        _ => return Err("only transformed or instanced exact test fixture accepted".into()),
    };
    let result = m2m_fbx_transfer::decode_static_fixture(bytes)?;
    serde_json::to_writer(std::io::stdout().lock(), &result)?;
    Ok(())
}
