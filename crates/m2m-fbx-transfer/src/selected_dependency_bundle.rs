//! Bounded binary selected-local dependency IPC envelope. No source path IO,
//! network, or filename-based opening. Only the exact supplied payloads.
use crate::{
    selected_dependencies::{SelectedDependencies, SelectedImage},
    TransferError, MAX_INPUT,
};
const MAGIC: &[u8; 8] = b"M2FBXDEP";
const MAX_NAMES: usize = 64 * 1024;
const MAX_PAYLOAD: usize = 8 * 1024 * 1024;
const MAX_COUNT: usize = 4096;
pub const MAX_BUNDLE_INPUT: usize = MAX_INPUT + MAX_PAYLOAD + MAX_NAMES + MAX_COUNT * 8 + 20;
pub struct SelectedBundle<'a> {
    pub model: &'a [u8],
    pub dependencies: SelectedDependencies,
}
fn invalid(reason: &'static str) -> TransferError {
    TransferError::Invalid(reason)
}
fn take<'a>(input: &mut &'a [u8], count: usize) -> Result<&'a [u8], TransferError> {
    let value = input
        .get(..count)
        .ok_or(invalid("truncated selected dependency bundle"))?;
    *input = &input[count..];
    Ok(value)
}
fn u32le(input: &mut &[u8]) -> Result<usize, TransferError> {
    Ok(u32::from_le_bytes(take(input, 4)?.try_into().unwrap()) as usize)
}
pub fn parse_selected_bundle(mut input: &[u8]) -> Result<SelectedBundle<'_>, TransferError> {
    if input.len() > MAX_BUNDLE_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    if take(&mut input, 8)? != MAGIC || u32le(&mut input)? != 1 {
        return Err(invalid("selected dependency bundle signature/version"));
    }
    let model_len = u32le(&mut input)?;
    let count = u32le(&mut input)?;
    if model_len == 0 || model_len > MAX_INPUT || count == 0 || count > MAX_COUNT {
        return Err(TransferError::ResourceLimit);
    }
    let model = take(&mut input, model_len)?;
    let mut images = Vec::new();
    let mut names = 0usize;
    let mut data = 0usize;
    for _ in 0..count {
        let name_len = u32le(&mut input)?;
        let byte_len = u32le(&mut input)?;
        if name_len == 0 || byte_len == 0 {
            return Err(invalid("empty selected resource record"));
        }
        names = names
            .checked_add(name_len)
            .filter(|n| *n <= MAX_NAMES)
            .ok_or(TransferError::ResourceLimit)?;
        data = data
            .checked_add(byte_len)
            .filter(|n| *n <= MAX_PAYLOAD)
            .ok_or(TransferError::ResourceLimit)?;
        let name = std::str::from_utf8(take(&mut input, name_len)?)
            .map_err(|_| invalid("selected resource name encoding"))?
            .to_owned();
        let bytes = take(&mut input, byte_len)?.to_vec();
        images.push(SelectedImage { name, bytes });
    }
    if !input.is_empty() {
        return Err(invalid("selected dependency bundle trailing bytes"));
    }
    let dependencies = SelectedDependencies::new(images)
        .map_err(|_| invalid("invalid selected resource inventory"))?;
    Ok(SelectedBundle {
        model,
        dependencies,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn bundle(name: &str, data: &[u8]) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        for n in [1u32, 3, 1] {
            b.extend(n.to_le_bytes())
        }
        b.extend(b"FBX");
        b.extend((name.len() as u32).to_le_bytes());
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(name.as_bytes());
        b.extend(data);
        b
    }
    #[test]
    fn exact_extent_and_selected_bytes() {
        let b = bundle("my.png", b"IMAGE");
        let p = parse_selected_bundle(&b).unwrap();
        assert_eq!(p.model, b"FBX");
        assert_eq!(
            p.dependencies.resolve("my.png", "").unwrap().bytes,
            b"IMAGE"
        );
        for len in 0..b.len() {
            assert!(parse_selected_bundle(&b[..len]).is_err())
        }
        let mut trailing = b.clone();
        trailing.push(0);
        assert!(parse_selected_bundle(&trailing).is_err());
        assert!(parse_selected_bundle(&bundle("../my.png", b"IMAGE")).is_err());
    }
}
