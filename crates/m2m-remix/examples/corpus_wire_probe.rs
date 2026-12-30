//! Private standalone fixture probe, never a production command. Reads one
//! bounded request on stdin, independently trusted tracked Composer base binding,
//! independently supplied test-owner token, writes one bounded typed receipt.
use m2m_remix::{
    boundary::{calculate, ComposeRequest},
    RigBinding,
};
use serde::Deserialize;
use std::io::{self, Read};

#[derive(Deserialize)]
struct Corpus {
    rig: RigBinding,
}
const MAX: u64 = 8 * 1024 * 1024;
fn run() -> Result<(), &'static str> {
    let mut args = std::env::args().skip(1);
    let owner = args.next().ok_or("OWNER_REQUIRED")?;
    if args.next().is_some() {
        return Err("UNEXPECTED_ARGUMENT");
    }
    let mut request = Vec::new();
    io::stdin()
        .take(MAX + 1)
        .read_to_end(&mut request)
        .map_err(|_| "READ_FAILED")?;
    if request.len() as u64 > MAX {
        return Err("REQUEST_LIMIT");
    }
    let request: ComposeRequest =
        serde_json::from_slice(&request).map_err(|_| "INVALID_REQUEST")?;
    let trusted: Corpus =
        serde_json::from_str(include_str!("../tests/fixtures/composer-real-sources.json"))
            .map_err(|_| "FIXTURE_INVALID")?;
    let receipt = calculate(&request, &trusted.rig, &owner).map_err(|_| "CALCULATION_REFUSED")?;
    struct Capped(Vec<u8>);
    impl io::Write for Capped {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.0.len().saturating_add(data.len()) > MAX as usize {
                return Err(io::Error::other("receipt limit"));
            }
            self.0.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut capped = Capped(Vec::new());
    serde_json::to_writer(&mut capped, &receipt).map_err(|_| "RECEIPT_FAILED_OR_LIMIT")?;
    use std::io::Write;
    io::stdout()
        .write_all(&capped.0)
        .map_err(|_| "WRITE_FAILED")?;
    Ok(())
}
fn main() {
    if let Err(stage) = run() {
        eprintln!("{stage}");
        std::process::exit(2);
    }
}
