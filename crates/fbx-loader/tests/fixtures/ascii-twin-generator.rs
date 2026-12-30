//! QA fixture tooling (NOT production codec code): transliterates a binary FBX
//! fixture into an equivalent ASCII FBX source via the pinned bounded syntax
//! layer (fbx_rs::syntax), so independent ASCII characterization fixtures can
//! be derived from known-good binary fixtures without hand-guessing structure.
//! Emission follows the ASCII syntax the pinned parser accepts: `Name: v1, v2 {`,
//! arrays `*N { a: ... }`, entity escapes &quot;/&cr;/&lf;, and packed object
//! names emitted as a SINGLE "Class::Name" token (the form the pinned parser's
//! ufbxi_split_type_and_name and the committed bind twin read). Embedded binary
//! content (Video "Content" Raw) has no ASCII form and is dropped — the
//! acquisition under test never reads content bytes.
use fbx_rs::syntax::{self, Document, Node, Property};
use std::fmt::Write as _;

fn esc(s: &[u8]) -> String {
    let mut out = String::new();
    for &b in s {
        match b {
            b'"' => out.push_str("&quot;"),
            b'\r' => out.push_str("&cr;"),
            b'\n' => out.push_str("&lf;"),
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\x{:02x}", b)), // should not occur after name split
        }
    }
    out
}

fn f64_token(bits: u64) -> String {
    let v = f64::from_bits(bits);
    if v == 0.0 && bits >> 63 == 1 {
        return "-0".into();
    }
    format!("{:?}", v)
}

fn array_tokens(kind: u8, bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    match kind {
        b'd' => {
            for c in bytes.chunks_exact(8) {
                out.push(f64_token(u64::from_le_bytes(c.try_into().unwrap())));
            }
        }
        b'f' => {
            for c in bytes.chunks_exact(4) {
                let v = f32::from_le_bytes(c.try_into().unwrap()) as f64;
                out.push(format!("{:?}", v));
            }
        }
        b'i' => {
            for c in bytes.chunks_exact(4) {
                out.push(i32::from_le_bytes(c.try_into().unwrap()).to_string());
            }
        }
        b'l' => {
            for c in bytes.chunks_exact(8) {
                out.push(i64::from_le_bytes(c.try_into().unwrap()).to_string());
            }
        }
        b'b' => {
            for &b in bytes {
                out.push(if b != 0 { "1".into() } else { "0".into() });
            }
        }
        k => return Err(format!("unsupported array kind {}", k)),
    }
    Ok(out)
}

fn prop_tokens(doc: &Document, p: &Property, out: &mut Vec<String>) -> Result<(), String> {
    match p {
        Property::I16(v) => out.push(v.to_string()),
        Property::Bool(v) => out.push(if *v != 0 { "1".into() } else { "0".into() }),
        Property::BoolAlt(v) => out.push(if *v != 0 { "1".into() } else { "0".into() }),
        Property::I32(v) => out.push(v.to_string()),
        Property::F32(v) => out.push(format!("{:?}", f32::from_bits(*v) as f64)),
        Property::F64(v) => out.push(f64_token(*v)),
        Property::I64(v) => out.push(v.to_string()),
        Property::String(s) => {
            // Packed binary object names carry a \x00\x01 name/type separator.
            // The pinned parser's ufbxi_split_type_and_name — and the committed
            // bind twin — read them as a SINGLE "Class::basename" token; two
            // separate tokens misalign the type property (the 3-prop object
            // identity requires the single-token form).
            if let Some(idx) = s.windows(2).position(|w| w == [0, 1]) {
                out.push(format!("\"{}::{}\"", esc(&s[idx + 2..]), esc(&s[..idx])));
            } else {
                out.push(format!("\"{}\"", esc(s)));
            }
        }
        Property::Raw(_) => {
            // Embedded binary content (e.g. a Video "Content" pixel blob) has
            // no ASCII representation. Drop it for fixture transliteration; the
            // acquisition under test (video graph / layered arrays / samplers)
            // never reads content bytes.
        }
        Property::AsciiBare(t) => out.push(String::from_utf8_lossy(t).into_owned()),
        Property::AsciiNegativeZero => out.push("-0".into()),
        Property::AsciiArray(_) => return Err("nested ASCII array unexpected".into()),
        Property::Array { kind, count, big_endian, bytes } => {
            if *big_endian {
                return Err("big-endian array unsupported".into());
            }
            let toks = array_tokens(*kind, bytes)?;
            if toks.len() != *count as usize {
                return Err("array count mismatch".into());
            }
            out.push(format!("*{} {{ a: {} }}", count, toks.join(", ")));
        }
    }
    Ok(())
}

fn emit(doc: &Document, idx: usize, depth: usize, out: &mut String) -> Result<(), String> {
    let node = &doc.nodes[idx];
    let name = String::from_utf8_lossy(node.name).replace('\n', " ");
    let mut toks = Vec::new();
    for p in &doc.properties[node.properties.clone()] {
        prop_tokens(doc, p, &mut toks)?;
    }
    let children: Vec<usize> = (0..doc.nodes.len())
        .filter(|&j| doc.nodes[j].parent == Some(idx))
        .collect();
    let indent = "    ".repeat(depth);
    if toks.is_empty() && children.is_empty() {
        // A node left with neither values nor children (e.g. a Video
        // "Content" blob whose Raw bytes were dropped) carries no
        // transliterable information; omit it rather than emit an empty
        // `Name:` record the parser may reject.
        return Ok(());
    } else if children.is_empty() {
        writeln!(out, "{}{}: {}", indent, name, toks.join(", ")).unwrap();
    } else {
        writeln!(out, "{}{}: {} {{", indent, name, toks.join(", ")).unwrap();
        for c in children {
            emit(doc, c, depth + 1, out)?;
        }
        writeln!(out, "{}}}", indent).unwrap();
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).unwrap();
    let doc = syntax::parse(&bytes, &syntax::Limits::default()).unwrap();
    let v = doc.version;
    let magic = format!("; FBX {}.{}.0 project file", v / 1000, (v / 100) % 10);
    let mut out = format!("{}\n; M2M-035-R1 ASCII twin transliterated from the binary fixture via\n; the pinned bounded syntax layer. QA fixture tooling, not production code.\n", magic);
    let tops: Vec<usize> = (0..doc.nodes.len()).filter(|&j| doc.nodes[j].parent.is_none()).collect();
    let top_count = tops.len();
    for t in tops {
        emit(&doc, t, 0, &mut out).unwrap();
    }
    std::fs::write(&args[2], out.as_bytes()).unwrap();
    println!("twin written: {} bytes, version {}, top-level {}", out.len(), v, top_count);
}
