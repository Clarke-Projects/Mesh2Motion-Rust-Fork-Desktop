//! Shared canonical base64 codec, originally the actual native MCP transport.
use crate::managed_glb::{ImportKind, ManagedImportFormat, MAX_IMPORT_BYTES, MAX_IMPORT_CHUNK};

pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = *chunk.get(1).unwrap_or(&0);
        let c = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(a >> 2) as usize] as char);
        out.push(TABLE[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    if !input.len().is_multiple_of(4) {
        return None;
    }
    let mut output = Vec::with_capacity(input.len() / 4 * 3);
    for (index, chunk) in input.as_bytes().chunks(4).enumerate() {
        let last = index == input.len() / 4 - 1;
        let value = |byte| match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        };
        let a = value(chunk[0])?;
        let b = value(chunk[1])?;
        output.push((a << 2) | (b >> 4));
        if chunk[2] == b'=' {
            if !last || chunk[3] != b'=' || b & 15 != 0 {
                return None;
            }
            continue;
        }
        let c = value(chunk[2])?;
        output.push((b << 4) | (c >> 2));
        if chunk[3] == b'=' {
            if !last || c & 3 != 0 {
                return None;
            }
            continue;
        }
        let d = value(chunk[3])?;
        output.push((c << 6) | d);
    }
    Some(output)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ChunkError {
    InvalidChunk,
    InvalidBase64,
    IncorrectLength,
}
#[derive(Debug, PartialEq, Eq)]
pub struct ChunkReceipt {
    pub bytes: Vec<u8>,
    pub next_offset: usize,
}

/// Observed browser atob grammar followed by the same canonical native codec.
/// This preserves the three original browser error classes, without asking
/// the host to decode or re-encode bytes. No noncanonical bytes are published.
pub fn admit_import_chunk(
    total: usize,
    received: usize,
    requested_offset: f64,
    input: &str,
) -> Result<ChunkReceipt, ChunkError> {
    admit_import_chunk_with_limit(total, received, requested_offset, input, MAX_IMPORT_BYTES)
}

pub fn admit_import_chunk_for(
    format: ManagedImportFormat, kind: ImportKind, total: usize, received: usize,
    requested_offset: f64, input: &str,
) -> Result<ChunkReceipt, ChunkError> {
    admit_import_chunk_with_limit(total, received, requested_offset, input, format.max_import_bytes(kind))
}

fn admit_import_chunk_with_limit(
    total: usize, received: usize, requested_offset: f64, input: &str, max_bytes: usize,
) -> Result<ChunkReceipt, ChunkError> {
    if !(20..=max_bytes).contains(&total)
        || received > total
        || requested_offset != received as f64
        || input.len() > MAX_IMPORT_CHUNK.div_ceil(3) * 4
    {
        return Err(ChunkError::InvalidChunk);
    }
    let data_len = input.trim_end_matches('=').len();
    let padding = input.len() - data_len;
    if padding > 2
        || !input.as_bytes()[..data_len]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'+' | b'/'))
    {
        return Err(ChunkError::InvalidChunk);
    }
    // Browser atob permits non-padded length residues 2/3 but the original
    // canonical btoa comparison rejects them as incorrect chunk length.
    if (padding == 0 && data_len % 4 == 1)
        || (padding > 0
            && (!input.len().is_multiple_of(4)
                || (padding == 1 && data_len % 4 != 3)
                || (padding == 2 && data_len % 4 != 2)))
    {
        return Err(ChunkError::InvalidBase64);
    }
    let expected = (total - received).min(MAX_IMPORT_CHUNK);
    let bytes = decode_base64(input).ok_or(ChunkError::IncorrectLength)?;
    if expected == 0 || bytes.len() != expected {
        return Err(ChunkError::IncorrectLength);
    }
    Ok(ChunkReceipt {
        next_offset: received + bytes.len(),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_native_codec_and_browser_boundaries() {
        for n in [0, 1, 2, 3, 4, 20, MAX_IMPORT_CHUNK] {
            let bytes: Vec<_> = (0..n).map(|i| (i * 37) as u8).collect();
            assert_eq!(decode_base64(&encode_base64(&bytes)), Some(bytes.clone()));
            if n > 0 {
                let total = n.max(20);
                let received = total - n;
                let receipt =
                    admit_import_chunk(total, received, received as f64, &encode_base64(&bytes))
                        .unwrap();
                assert_eq!(receipt.bytes, bytes);
                assert_eq!(receipt.next_offset, total);
            }
        }
        let bytes = vec![0x31; MAX_IMPORT_CHUNK];
        let first =
            admit_import_chunk(MAX_IMPORT_CHUNK + 1, 0, -0.0, &encode_base64(&bytes)).unwrap();
        assert_eq!(first.next_offset, MAX_IMPORT_CHUNK);
        assert_eq!(
            admit_import_chunk(
                MAX_IMPORT_CHUNK + 1,
                first.next_offset,
                first.next_offset as f64,
                "AQ=="
            )
            .unwrap()
            .bytes,
            [1]
        );
    }
    #[test]
    fn larger_exact_native_model_chunks_keep_original_sequence_and_format_guards() {
        let total=31_097_928;
        let last=total-1;
        assert_eq!(admit_import_chunk(total,last,last as f64,"AQ=="),Err(ChunkError::InvalidChunk));
        assert_eq!(admit_import_chunk_for(ManagedImportFormat::Glb,ImportKind::Model,total,last,last as f64,"AQ==").unwrap().next_offset,total);
        for (format,kind) in [(ManagedImportFormat::Fbx,ImportKind::Model),(ManagedImportFormat::Glb,ImportKind::Animation)] {
            assert_eq!(admit_import_chunk_for(format,kind,total,last,last as f64,"AQ=="),Err(ChunkError::InvalidChunk));
        }
        assert_eq!(admit_import_chunk_for(ManagedImportFormat::Glb,ImportKind::Model,total,last,(last-1) as f64,"AQ=="),Err(ChunkError::InvalidChunk));
    }
    #[test]
    fn original_browser_three_refusal_classes() {
        use ChunkError::*;
        for input in ["A?", "A Q=", "AQ=Z", "A===", "=A==", "AQ==AAAA", "😀"] {
            assert_eq!(
                admit_import_chunk(20, 19, 19.0, input),
                Err(InvalidChunk),
                "{input}"
            );
        }
        for input in ["A", "AQ=", "A=", "AAAAA", "AAAA=", "===="] {
            let expected = if input == "====" {
                InvalidChunk
            } else {
                InvalidBase64
            };
            assert_eq!(
                admit_import_chunk(20, 19, 19.0, input),
                Err(expected),
                "{input}"
            );
        }
        for input in ["", "AQ", "AR==", "AAE=", "AAA", "AAAA"] {
            assert_eq!(
                admit_import_chunk(20, 19, 19.0, input),
                Err(IncorrectLength),
                "{input}"
            );
        }
        assert_eq!(
            admit_import_chunk(20, 19, f64::NAN, "AQ=="),
            Err(InvalidChunk)
        );
        assert_eq!(
            admit_import_chunk(20, 20, 20.0, "AQ=="),
            Err(IncorrectLength)
        );
    }
}
