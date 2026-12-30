//! Bounded independent reader for the upstream backend-neutral TNPK QA record
//! format. These immutable reference packs are not an app model import route.
use std::collections::BTreeMap;
const MAX_INPUT: usize = 8 * 1024 * 1024;
const MAX_RECORDS: usize = 256;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DType {
    F32,
    U32,
    U8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackError {
    Extent,
    Header,
    Name,
    Duplicate,
    Type,
    Padding,
    Trailing,
    Missing,
    Nonfinite,
}
#[derive(Clone, Copy, Debug)]
pub struct Record<'a> {
    pub dtype: DType,
    pub count: usize,
    bytes: &'a [u8],
}
impl Record<'_> {
    pub fn u32s(&self) -> Result<Vec<u32>, PackError> {
        if self.dtype != DType::U32 {
            return Err(PackError::Type);
        }
        Ok(self
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u32::from_le_bytes(*p))
            .collect())
    }
    pub fn f32s(&self) -> Result<Vec<f32>, PackError> {
        if self.dtype != DType::F32 {
            return Err(PackError::Type);
        }
        self.bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                let v = f32::from_le_bytes(*p);
                if v.is_finite() {
                    Ok(v)
                } else {
                    Err(PackError::Nonfinite)
                }
            })
            .collect()
    }
    pub fn text(&self) -> Result<&str, PackError> {
        if self.dtype != DType::U8 {
            return Err(PackError::Type);
        }
        std::str::from_utf8(self.bytes).map_err(|_| PackError::Name)
    }
}
pub struct Pack<'a> {
    records: BTreeMap<&'a str, Record<'a>>,
}
impl<'a> Pack<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, PackError> {
        if bytes.len() > MAX_INPUT || bytes.len() < 12 {
            return Err(PackError::Extent);
        }
        if &bytes[..4] != b"TNPK" {
            return Err(PackError::Header);
        }
        let mut at = 4;
        fn integer(b: &[u8], at: &mut usize) -> Result<u32, PackError> {
            let v = b
                .get(*at..at.checked_add(4).ok_or(PackError::Extent)?)
                .ok_or(PackError::Extent)?;
            *at += 4;
            Ok(u32::from_le_bytes(v.try_into().expect("four bytes")))
        }
        fn padded<'a>(b: &'a [u8], at: &mut usize, count: usize) -> Result<&'a [u8], PackError> {
            let end = at.checked_add(count).ok_or(PackError::Extent)?;
            let finish = end.checked_add(3).ok_or(PackError::Extent)? & !3;
            let v = b.get(*at..end).ok_or(PackError::Extent)?;
            if b.get(end..finish)
                .ok_or(PackError::Extent)?
                .iter()
                .any(|&v| v != 0)
            {
                return Err(PackError::Padding);
            }
            *at = finish;
            Ok(v)
        }
        if integer(bytes, &mut at)? != 1 {
            return Err(PackError::Header);
        }
        let n = integer(bytes, &mut at)? as usize;
        if n > MAX_RECORDS {
            return Err(PackError::Extent);
        }
        let mut records = BTreeMap::new();
        for _ in 0..n {
            let len = integer(bytes, &mut at)? as usize;
            if len == 0 || len > 128 {
                return Err(PackError::Name);
            }
            let name =
                std::str::from_utf8(padded(bytes, &mut at, len)?).map_err(|_| PackError::Name)?;
            if !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
            {
                return Err(PackError::Name);
            }
            let (dtype, size) = match integer(bytes, &mut at)? {
                0 => (DType::F32, 4),
                1 => (DType::U32, 4),
                2 => (DType::U8, 1),
                _ => return Err(PackError::Type),
            };
            let count = integer(bytes, &mut at)? as usize;
            let data = padded(
                bytes,
                &mut at,
                count.checked_mul(size).ok_or(PackError::Extent)?,
            )?;
            if records
                .insert(
                    name,
                    Record {
                        dtype,
                        count,
                        bytes: data,
                    },
                )
                .is_some()
            {
                return Err(PackError::Duplicate);
            }
        }
        if at != bytes.len() {
            return Err(PackError::Trailing);
        }
        Ok(Self { records })
    }
    pub fn record(&self, name: &str) -> Result<Record<'a>, PackError> {
        self.records.get(name).copied().ok_or(PackError::Missing)
    }
}
/// Upstream uses the little-word representation of FNV1a64 to correlate
/// scene and golden. This is identity evidence, not cryptographic security.
pub fn fnv1a64_words(bytes: &[u8]) -> [u32; 2] {
    let h = bytes.iter().fold(0xcbf29ce484222325u64, |h, &v| {
        (h ^ u64::from(v)).wrapping_mul(0x100000001b3)
    });
    [h as u32, (h >> 32) as u32]
}
