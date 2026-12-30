use std::io::Read;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Fixture-independent, bounded standard-input test utility; no path access.
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take((m2m_fbx_transfer::MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)?;
    let result = m2m_fbx_transfer::decode_static_scene(&bytes)?;
    serde_json::to_writer(std::io::stdout().lock(), &result)?;
    Ok(())
}
