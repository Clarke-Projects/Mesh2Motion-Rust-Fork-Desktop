//! Strict independent raw GLB view/accessor reader for reference assets only.
//! Intentionally not linked to the production glTF decoder.
use serde_json::Value;
use std::io;
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
pub fn index(v: &Value) -> io::Result<usize> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| bad("Expected unsigned index"))
}
pub fn array(v: &Value) -> io::Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| bad("Expected array"))
}
fn u32at(b: &[u8], i: usize) -> io::Result<u32> {
    let end = i.checked_add(4).ok_or_else(|| bad("GLB offset overflow"))?;
    Ok(u32::from_le_bytes(
        b.get(i..end)
            .ok_or_else(|| bad("Truncated GLB"))?
            .try_into()
            .expect("checked length"),
    ))
}
fn optional(v: &Value, default: usize) -> io::Result<usize> {
    if v.is_null() {
        Ok(default)
    } else {
        index(v)
    }
}
pub struct Glb<'a> {
    pub root: Value,
    bin: &'a [u8],
}
impl<'a> Glb<'a> {
    pub fn parse(b: &'a [u8]) -> io::Result<Self> {
        if b.len() > 64 * 1024 * 1024
            || b.get(..4) != Some(b"glTF")
            || u32at(b, 4)? != 2
            || u32at(b, 8)? as usize != b.len()
            || u32at(b, 16)? != 0x4e4f534a
        {
            return Err(bad("Unsupported GLB header"));
        }
        let meta = u32at(b, 12)? as usize;
        let at = 20usize
            .checked_add(meta)
            .ok_or_else(|| bad("JSON overflow"))?;
        let root = serde_json::from_slice(b.get(20..at).ok_or_else(|| bad("JSON missing"))?)
            .map_err(io::Error::other)?;
        if u32at(b, at + 4)? != 0x004e4942 {
            return Err(bad("BIN chunk missing"));
        }
        let count = u32at(b, at)? as usize;
        let begin = at.checked_add(8).ok_or_else(|| bad("BIN overflow"))?;
        let end = begin
            .checked_add(count)
            .ok_or_else(|| bad("BIN size overflow"))?;
        if end != b.len() {
            return Err(bad("Unexpected GLB chunks"));
        }
        Ok(Self {
            root,
            bin: b.get(begin..end).ok_or_else(|| bad("BIN truncated"))?,
        })
    }
    pub fn binary(&self) -> &[u8] {
        self.bin
    }
    pub fn count(&self, a: usize) -> io::Result<usize> {
        index(
            &self.root["accessors"]
                .get(a)
                .ok_or_else(|| bad("Missing accessor"))?["count"],
        )
    }
    pub fn row<const N: usize>(&self, i: usize, row: usize) -> io::Result<[f64; N]> {
        let a = self.root["accessors"]
            .get(i)
            .ok_or_else(|| bad("Missing accessor"))?;
        let v = self.root["bufferViews"]
            .get(index(&a["bufferView"])?)
            .ok_or_else(|| bad("Missing view"))?;
        if !a["sparse"].is_null()
            || !v["extensions"].is_null()
            || index(&v["buffer"])? != 0
            || row >= self.count(i)?
        {
            return Err(bad("Unsupported accessor"));
        }
        let shape = match a["type"].as_str() {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            _ => return Err(bad("Unsupported shape")),
        };
        if shape != N {
            return Err(bad("Accessor arity"));
        }
        let component = index(&a["componentType"])?;
        let width = match component {
            5121 => 1,
            5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(bad("Unsupported component")),
        };
        let view_offset = optional(&v["byteOffset"], 0)?;
        let view_end = view_offset
            .checked_add(index(&v["byteLength"])?)
            .ok_or_else(|| bad("View overflow"))?;
        let view = self
            .bin
            .get(view_offset..view_end)
            .ok_or_else(|| bad("View extent"))?;
        let stride = optional(&v["byteStride"], N * width)?;
        if stride < N * width {
            return Err(bad("Invalid stride"));
        }
        let begin = optional(&a["byteOffset"], 0)?
            .checked_add(
                row.checked_mul(stride)
                    .ok_or_else(|| bad("Row stride overflow"))?,
            )
            .ok_or_else(|| bad("Row offset"))?;
        let end = begin
            .checked_add(N * width)
            .ok_or_else(|| bad("Row overflow"))?;
        let bytes = view
            .get(begin..end)
            .ok_or_else(|| bad("Row exceeds view"))?;
        let mut output = [0.; N];
        for (k, d) in output.iter_mut().enumerate() {
            let src = &bytes[k * width..(k + 1) * width];
            *d = match component {
                5121 => f64::from(src[0]),
                5123 => f64::from(u16::from_le_bytes(src.try_into().expect("width"))),
                5125 => f64::from(u32::from_le_bytes(src.try_into().expect("width"))),
                5126 => f64::from(f32::from_le_bytes(src.try_into().expect("width"))),
                _ => return Err(bad("Component changed")),
            };
        }
        Ok(output)
    }
}
