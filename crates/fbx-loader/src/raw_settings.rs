//! Minimal binary-FBX `GlobalSettings` reader — source metadata (axis system
//! + frame rate) so the exporter reproduces the source file exactly instead
//! of hard-coding conventions (M2M-035-R1-FIXES item 6).
//!
//! Strategy: the top-level scan skips every record except `GlobalSettings`
//! via its `endOffset` (no array parsing outside the target subtree); the
//! `GlobalSettings` subtree holds scalar properties only. Node headers come
//! in two widths — 32-bit (FBX < 7500, e.g. 7400) and 64-bit (>= 7500, e.g.
//! the 7700 Mixamo golden) — per the app's `BinaryParser` (version >= 7500:
//! u64 end/numProperties/propertyListLen). Property tags and the 12-byte
//! array header follow the same reference.
//!
//! Failure mode: any structural surprise returns `None` (callers fall back
//! to [`SourceMetadata::reference_defaults`] and report it — never silent).

use fbx_rs::syntax::{AsciiValue, Document, Property};

/// Source-file metadata the exporter reproduces exactly.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SourceMetadata {
    /// 0 = X, 1 = Y, 2 = Z.
    pub up_axis: i32,
    pub up_axis_sign: i32,
    pub front_axis: i32,
    pub front_axis_sign: i32,
    pub coord_axis: i32,
    pub coord_axis_sign: i32,
    /// FBX TimeMode enum (11 = 24 fps per Blender's FBX_FRAMERATES; 14 =
    /// custom, uses `custom_frame_rate`).
    pub time_mode: i32,
    pub custom_frame_rate: f64,
    /// FBX `UnitScaleFactor` (file units per metre basis; 1.0 = centimetres,
    /// the FBX default). fbx-rs scales geometry translations and animated
    /// positions by `unit_scale_factor * 0.01` on import, so exporters must
    /// restore file units with `100.0 / unit_scale_factor` (app-parser
    /// parity: the app's parser reads raw file values with no unit
    /// conversion).
    pub unit_scale_factor: f64,
}

impl SourceMetadata {
    /// Reference/Mixamo convention (all-positive axes, 24 fps, centimetres).
    /// Used ONLY when a file's `GlobalSettings` cannot be read; `fbx-dump`
    /// reports the fallback instead of hiding it. The unit factor matches
    /// fbx-rs's own default (`UnitScaleFactor` absent => 1.0), so the
    /// restore factor stays correct even on the fallback path.
    pub const fn reference_defaults() -> Self {
        Self {
            up_axis: 1,
            up_axis_sign: 1,
            front_axis: 2,
            front_axis_sign: 1,
            coord_axis: 0,
            coord_axis_sign: 1,
            time_mode: 11,
            custom_frame_rate: 24.0,
            unit_scale_factor: 1.0,
        }
    }
}

/// Read `GlobalSettings` metadata from binary FBX bytes, or `None` when the
/// file is not binary FBX or the section cannot be parsed safely. All nine
/// fields must be present; a partial read is treated as unreadable.
pub fn read_global_settings(bytes: &[u8]) -> Option<SourceMetadata> {
    if bytes.len() < 27 || &bytes[..23] != b"Kaydara FBX Binary  \x00\x1a\x00" {
        return None;
    }
    let version = u32::from_le_bytes(bytes[23..27].try_into().ok()?);
    let wide = version >= 7500;
    let mut cur = Cursor { b: bytes, pos: 27 };
    loop {
        let (end, _num_props, prop_len, name_len) = read_header(&mut cur, wide)?;
        if end == 0 && name_len == 0 {
            return None; // root null terminator before GlobalSettings
        }
        let name = read_s_prop(&mut cur, name_len as usize)?;
        let end = cur.node_end(end, prop_len, bytes.len())?;
        if name == "GlobalSettings" {
            return parse_global_settings(&mut cur, prop_len, end, wide);
        }
        // Only a forward jump to a validated record boundary is allowed.
        cur.pos = end;
    }
}

/// Read `GlobalSettings` source metadata from an ASCII FBX `syntax::parse`
/// Document (M2M-035-R1 Route 1 — unified bounded acquisition). Mirrors the
/// binary reader's nine fields and validation exactly; an ASCII `P` entry is
/// `[name, type, type2, flag, value]`. Any partial/invalid read returns `None`
/// (callers fall back to [`SourceMetadata::reference_defaults`] and report —
/// never silent). ASCII arrays/scalars carry the exact authored values.
pub fn read_global_settings_ascii(doc: &Document<'_>) -> Option<SourceMetadata> {
    let gs = doc
        .nodes
        .iter()
        .position(|n| n.parent.is_none() && n.name == b"GlobalSettings")?;
    let p70 = (0..doc.nodes.len())
        .find(|&j| doc.nodes[j].parent == Some(gs) && doc.nodes[j].name == b"Properties70")?;
    let mut md = SourceMetadata::reference_defaults();
    let mut found = [false; 9];
    for p in (0..doc.nodes.len())
        .filter(|&j| doc.nodes[j].parent == Some(p70) && doc.nodes[j].name == b"P")
    {
        let props: &[Property] = &doc.properties[doc.nodes[p].properties.clone()];
        if props.len() < 5 {
            continue;
        }
        let field = match &props[0] {
            Property::String(s) => &s[..],
            Property::AsciiBare(s) => s,
            _ => continue,
        };
        let idx = match field {
            b"UpAxis" => 0,
            b"UpAxisSign" => 1,
            b"FrontAxis" => 2,
            b"FrontAxisSign" => 3,
            b"CoordAxis" => 4,
            b"CoordAxisSign" => 5,
            b"TimeMode" => 6,
            b"CustomFrameRate" => 7,
            b"UnitScaleFactor" => 8,
            _ => continue,
        };
        let value = &props[4];
        if idx <= 6 {
            // Axis/sign/time-mode fields are authored integers.
            let v = match value {
                Property::I64(v) => *v,
                Property::I32(v) => *v as i64,
                _ => continue,
            };
            let i32v = match i32::try_from(v) {
                Ok(x) => x,
                Err(_) => continue,
            };
            match idx {
                0 => md.up_axis = i32v,
                1 => md.up_axis_sign = i32v,
                2 => md.front_axis = i32v,
                3 => md.front_axis_sign = i32v,
                4 => md.coord_axis = i32v,
                5 => md.coord_axis_sign = i32v,
                _ => md.time_mode = i32v,
            }
        } else {
            // Frame rate / unit scale are authored reals (int tokens exact).
            let v = match value {
                Property::F64(bits) => f64::from_bits(*bits),
                Property::F32(bits) => f32::from_bits(*bits) as f64,
                Property::I64(v) => *v as f64,
                Property::I32(v) => *v as f64,
                _ => continue,
            };
            if idx == 7 {
                md.custom_frame_rate = v;
            } else {
                md.unit_scale_factor = v;
            }
        }
        found[idx] = true;
    }
    if found.iter().any(|&f| !f) {
        return None; // partial read — treat as unreadable
    }
    let mut axes = [md.up_axis, md.front_axis, md.coord_axis];
    axes.sort_unstable();
    if axes != [0, 1, 2]
        || ![md.up_axis_sign, md.front_axis_sign, md.coord_axis_sign]
            .iter()
            .all(|v| matches!(v, -1 | 1))
        || !md.custom_frame_rate.is_finite()
        || !md.unit_scale_factor.is_finite()
        || md.unit_scale_factor <= 0.0
    {
        return None;
    }
    Some(md)
}

/// Parse the GlobalSettings subtree: skip its direct properties, then walk
/// child nodes looking for `Properties70` P entries.
///
/// Robustness rule: every node record is self-delimiting via its absolute
/// `endOffset`, and its direct properties via `propertyListLen` — anything
/// we do not need is skipped by JUMP, never parsed (exotic value types like
/// the golden's `TimeMarker` Compound cannot derail the reader). Only the
/// nine scalar fields of interest are parsed in place.
fn parse_global_settings(
    cur: &mut Cursor,
    prop_len: u64,
    end: usize,
    wide: bool,
) -> Option<SourceMetadata> {
    // Direct properties: type-agnostic skip by propertyListLen.
    cur.skip(usize::try_from(prop_len).ok()?)?;
    let mut md = SourceMetadata::reference_defaults();
    let mut found = [false; 9];
    while cur.pos < end {
        let (c_end, _c_num_props, c_prop_len, c_name_len) = read_header(cur, wide)?;
        if cur.pos > end {
            return None;
        }
        if c_end == 0 && c_name_len == 0 {
            break; // null terminator
        }
        let c_name = read_s_prop(cur, c_name_len as usize)?;
        let c_end = cur.node_end(c_end, c_prop_len, end)?;
        if c_name == "Properties70" {
            parse_properties70(cur, c_prop_len, c_end, wide, &mut md, &mut found)?;
        } else {
            // Self-delimiting record: jump to its end.
            cur.pos = c_end;
        }
    }
    if found.iter().any(|&f| !f) {
        return None; // partial read — treat as unreadable
    }
    let mut axes = [md.up_axis, md.front_axis, md.coord_axis];
    axes.sort_unstable();
    if axes != [0, 1, 2]
        || ![md.up_axis_sign, md.front_axis_sign, md.coord_axis_sign]
            .iter()
            .all(|v| matches!(v, -1 | 1))
        || !md.custom_frame_rate.is_finite()
        || !md.unit_scale_factor.is_finite()
        || md.unit_scale_factor <= 0.0
    {
        return None;
    }
    Some(md)
}

/// Parse a `Properties70` node's `P` entries, extracting the nine fields.
/// Unknown P entries (Compound values, arrays, anything exotic) are skipped
/// wholesale via their record end — never parsed.
fn parse_properties70(
    cur: &mut Cursor,
    prop_len: u64,
    end: usize,
    wide: bool,
    md: &mut SourceMetadata,
    found: &mut [bool; 9],
) -> Option<()> {
    cur.skip(usize::try_from(prop_len).ok()?)?;
    while cur.pos < end {
        let (p_end, _p_num_props, p_prop_len, p_name_len) = read_header(cur, wide)?;
        if cur.pos > end {
            return None;
        }
        if p_end == 0 && p_name_len == 0 {
            break;
        }
        let p_name = read_s_prop(cur, p_name_len as usize)?;
        let p_end = cur.node_end(p_end, p_prop_len, end)?;
        if p_name != "P" {
            cur.pos = p_end;
            continue;
        }
        let prop_end = cur.pos.checked_add(usize::try_from(p_prop_len).ok()?)?;
        // Constrain the scalar reader to the declared property bytes, not
        // subsequent nodes (including malformed oversized string lengths).
        let parent_bytes = cur.b;
        cur.b = cur.b.get(..prop_end)?;
        // P entry: [S name][S type][S type2][S flag][value]
        let field = read_str_prop(cur)?;
        if !matches!(
            field.as_str(),
            "UpAxis"
                | "UpAxisSign"
                | "FrontAxis"
                | "FrontAxisSign"
                | "CoordAxis"
                | "CoordAxisSign"
                | "TimeMode"
                | "CustomFrameRate"
                | "UnitScaleFactor"
        ) {
            // Some real FBX Compound metadata P nodes have only the four
            // string descriptors and no scalar; unknown fields need not
            // have the known fields' schema.
            cur.b = parent_bytes;
            cur.pos = p_end;
            continue;
        }
        let _t = read_str_prop(cur)?;
        let _t2 = read_str_prop(cur)?;
        let _flag = read_str_prop(cur)?;
        // The value property: read its tag, then dispatch by field name.
        let tag = cur.u8()?;
        let known = match (field.as_str(), tag) {
            ("UpAxis", b'I') => {
                md.up_axis = cur.i32()?;
                0
            }
            ("UpAxis", b'L') => {
                md.up_axis = i32::try_from(cur.i64()?).ok()?;
                0
            }
            ("UpAxisSign", b'I') => {
                md.up_axis_sign = cur.i32()?;
                1
            }
            ("UpAxisSign", b'L') => {
                md.up_axis_sign = i32::try_from(cur.i64()?).ok()?;
                1
            }
            ("FrontAxis", b'I') => {
                md.front_axis = cur.i32()?;
                2
            }
            ("FrontAxis", b'L') => {
                md.front_axis = i32::try_from(cur.i64()?).ok()?;
                2
            }
            ("FrontAxisSign", b'I') => {
                md.front_axis_sign = cur.i32()?;
                3
            }
            ("FrontAxisSign", b'L') => {
                md.front_axis_sign = i32::try_from(cur.i64()?).ok()?;
                3
            }
            ("CoordAxis", b'I') => {
                md.coord_axis = cur.i32()?;
                4
            }
            ("CoordAxis", b'L') => {
                md.coord_axis = i32::try_from(cur.i64()?).ok()?;
                4
            }
            ("CoordAxisSign", b'I') => {
                md.coord_axis_sign = cur.i32()?;
                5
            }
            ("CoordAxisSign", b'L') => {
                md.coord_axis_sign = i32::try_from(cur.i64()?).ok()?;
                5
            }
            ("TimeMode", b'I') => {
                md.time_mode = cur.i32()?;
                6
            }
            ("TimeMode", b'L') => {
                md.time_mode = i32::try_from(cur.i64()?).ok()?;
                6
            }
            ("CustomFrameRate", b'D') => {
                md.custom_frame_rate = cur.f64()?;
                7
            }
            ("CustomFrameRate", b'F') => {
                md.custom_frame_rate = cur.f32()? as f64;
                7
            }
            ("UnitScaleFactor", b'D') => {
                md.unit_scale_factor = cur.f64()?;
                8
            }
            ("UnitScaleFactor", b'F') => {
                md.unit_scale_factor = cur.f32()? as f64;
                8
            }
            _ => usize::MAX,
        };
        cur.b = parent_bytes;
        if known == usize::MAX {
            // Unknown field or unexpected value type: skip the whole record.
            cur.pos = p_end;
        } else {
            if found[known] {
                return None;
            }
            found[known] = true;
            // Defensive: any trailing properties in this P entry are skipped
            // by the record end (the nine fields are always 4 strings + 1
            // scalar; anything else means misalignment).
            cur.pos = p_end;
        }
    }
    Some(())
}

/// Node-record header: (endOffset, numProperties, propertyListLen, nameLen).
fn read_header(cur: &mut Cursor, wide: bool) -> Option<(u64, u64, u64, u8)> {
    let (end, num_props, prop_len) = if wide {
        (cur.u64()?, cur.u64()?, cur.u64()?)
    } else {
        (
            u64::from(cur.u32()?),
            u64::from(cur.u32()?),
            u64::from(cur.u32()?),
        )
    };
    let name_len = cur.u8()?;
    Some((end, num_props, prop_len, name_len))
}

/// Read an `S`-style string property of the given length (the length prefix
/// was already consumed by the caller for node names; for P-entry strings
/// the length prefix is part of the property).
fn read_s_prop(cur: &mut Cursor, len: usize) -> Option<String> {
    cur.string(len)
}

/// Read a full `S` property: `[tag 'S'][u32 length][bytes]` — the type tag
/// byte precedes EVERY property in the binary format (node names are the
/// exception: their length is part of the node header, untagged).
fn read_str_prop(cur: &mut Cursor) -> Option<String> {
    let tag = cur.u8()?;
    if tag != b'S' {
        return None;
    }
    let len = cur.u32()? as usize;
    cur.string(len)
}

/// Bounds-checked little-endian cursor.
struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.pos)?;
        self.pos += 1;
        Some(v)
    }

    fn u32(&mut self) -> Option<u32> {
        let s = self.b.get(self.pos..self.pos.checked_add(4)?)?;
        self.pos += 4;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        let s = self.b.get(self.pos..self.pos.checked_add(8)?)?;
        self.pos += 8;
        Some(u64::from_le_bytes(s.try_into().ok()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(self.u32()? as i32)
    }

    fn i64(&mut self) -> Option<i64> {
        Some(self.u64()? as i64)
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.u32()?))
    }

    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_bits(self.u64()?))
    }

    fn string(&mut self, len: usize) -> Option<String> {
        let s = self.b.get(self.pos..self.pos.checked_add(len)?)?;
        self.pos += len;
        String::from_utf8(s.to_vec()).ok()
    }

    /// A record cannot end before its header/name/property list, beyond
    /// its parent, or outside the file. The header/name already advanced
    /// the cursor, so even a zero-property record always makes progress.
    fn node_end(&self, end: u64, prop_len: u64, parent_end: usize) -> Option<usize> {
        let end = usize::try_from(end).ok()?;
        let prop_end = self.pos.checked_add(usize::try_from(prop_len).ok()?)?;
        (prop_end <= end && end <= parent_end && end <= self.b.len()).then_some(end)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        let target = self.pos.checked_add(n)?;
        if target > self.b.len() {
            return None;
        }
        self.pos = target;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_word(bytes: &mut [u8], at: usize, n: u64, wide: bool) {
        let len = if wide { 8 } else { 4 };
        bytes[at..at + len].copy_from_slice(&n.to_le_bytes()[..len]);
    }

    fn node(
        bytes: &mut Vec<u8>,
        name: &str,
        props: &[u8],
        count: u64,
        wide: bool,
        children: impl FnOnce(&mut Vec<u8>),
    ) -> usize {
        let len = if wide { 8 } else { 4 };
        let at = bytes.len();
        bytes.resize(at + len * 3 + 1, 0);
        write_word(bytes, at + len, count, wide);
        write_word(bytes, at + 2 * len, props.len() as u64, wide);
        bytes[at + 3 * len] = name.len() as u8;
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(props);
        children(bytes);
        let end = bytes.len() as u64;
        write_word(bytes, at, end, wide);
        at
    }

    fn metadata(wide: bool, extra: Option<(&str, i64)>) -> (Vec<u8>, [usize; 4]) {
        let mut bytes = b"Kaydara FBX Binary  \x00\x1a\x00".to_vec();
        bytes.extend_from_slice(&(if wide { 7700u32 } else { 7400u32 }).to_le_bytes());
        let root = node(&mut bytes, "Header", &[], 0, wide, |_| {});
        let mut child = 0;
        let mut property = 0;
        let settings = node(&mut bytes, "GlobalSettings", &[], 0, wide, |b| {
            child = node(b, "Properties70", &[], 0, wide, |b| {
                let mut fields = vec![
                    ("UpAxis", 1),
                    ("FrontAxis", 2),
                    ("CoordAxis", 0),
                    ("UpAxisSign", 1),
                    ("FrontAxisSign", 1),
                    ("CoordAxisSign", 1),
                    ("TimeMode", 11),
                    ("CustomFrameRate", 24),
                    ("UnitScaleFactor", 1),
                ];
                fields.extend(extra);
                for (field, value) in fields {
                    let mut props = Vec::new();
                    for text in [field, "", "", ""] {
                        props.push(b'S');
                        props.extend_from_slice(&(text.len() as u32).to_le_bytes());
                        props.extend_from_slice(text.as_bytes());
                    }
                    if field == "UnitScaleFactor" || field == "CustomFrameRate" {
                        props.push(b'D');
                        props.extend_from_slice(&(value as f64).to_le_bytes());
                    } else {
                        props.push(b'L');
                        props.extend_from_slice(&value.to_le_bytes());
                    }
                    let at = node(b, "P", &props, 5, wide, |_| {});
                    if property == 0 {
                        property = at;
                    }
                }
            });
        });
        (bytes, [root, settings, child, property])
    }

    #[test]
    fn rejects_backward_and_outside_record_extents_in_both_header_widths() {
        for wide in [false, true] {
            let (bytes, offsets) = metadata(wide, None);
            assert_eq!(
                read_global_settings(&bytes),
                Some(SourceMetadata::reference_defaults())
            );
            for at in offsets {
                for bad_end in [at as u64, (bytes.len() + 1) as u64] {
                    let mut malformed = bytes.clone();
                    write_word(&mut malformed, at, bad_end, wide);
                    assert!(
                        read_global_settings(&malformed).is_none(),
                        "wide={wide} at={at} bad_end={bad_end}"
                    );
                }
            }
            // A property declaration may not consume the next node's data.
            let mut malformed = bytes.clone();
            let len = if wide { 8 } else { 4 };
            write_word(&mut malformed, offsets[3] + 2 * len, 1, wide);
            assert!(read_global_settings(&malformed).is_none());
            assert!(read_global_settings(&bytes[..bytes.len() - 1]).is_none());
        }
    }

    #[test]
    fn duplicate_fields_are_not_accepted_as_exact_source_metadata() {
        for wide in [false, true] {
            let (bytes, _) = metadata(wide, Some(("UpAxis", 1)));
            assert!(read_global_settings(&bytes).is_none());
        }
    }
    #[test]
    fn layered_array_guard_supports_both_widths_and_leaf_terminator_forms() {
        for wide in [false, true] {
            for sentinel in [false, true] {
                let mut bytes = b"Kaydara FBX Binary  \x00\x1a\x00".to_vec();
                bytes.extend_from_slice(&(if wide { 7700u32 } else { 7400u32 }).to_le_bytes());
                let header = if wide { 25 } else { 13 };
                let mut layer_props = vec![b'L'];
                layer_props.extend_from_slice(&7i64.to_le_bytes());
                for name in ["Layer", ""] {
                    layer_props.push(b'S');
                    layer_props.extend_from_slice(&(name.len() as u32).to_le_bytes());
                    layer_props.extend_from_slice(name.as_bytes());
                }
                let mut modes = vec![b'i'];
                for field in [2u32, 0, 8, 0, 4] {
                    modes.extend_from_slice(&field.to_le_bytes());
                }
                let mut alphas = vec![b'd'];
                for field in [2u32, 0, 16] {
                    alphas.extend_from_slice(&field.to_le_bytes());
                }
                for alpha in [1.0f64, 0.35] {
                    alphas.extend_from_slice(&alpha.to_le_bytes());
                }
                let layer_offset = node(
                    &mut bytes,
                    "LayeredTexture",
                    &layer_props,
                    3,
                    wide,
                    |layer| {
                        node(layer, "BlendModes", &modes, 1, wide, |n| {
                            if sentinel {
                                n.resize(n.len() + header, 0);
                            }
                        });
                        node(layer, "Alphas", &alphas, 1, wide, |n| {
                            if sentinel {
                                n.resize(n.len() + header, 0);
                            }
                        });
                        if sentinel {
                            layer.resize(layer.len() + header, 0);
                        }
                    },
                );
                let without_footer = bytes.clone();
                assert!(check_layered_raw_arrays(&without_footer).is_ok());
                bytes.resize(bytes.len() + header, 0);
                bytes.extend_from_slice(b"ignored root footer");
                assert!(check_layered_raw_arrays(&bytes).is_ok());
                let raw = read_video_graph(&bytes);
                assert_eq!(raw.layered.len(), 1);
                assert_eq!(raw.layered[0].modes, [0, 4]);
                assert_eq!(raw.layered[0].alphas, [1.0, 0.35]);
                // Parent/header extent errors must not fall through.
                let mut bad = without_footer.clone();
                let bad_end = (bad.len() + 1) as u64;
                write_word(&mut bad, layer_offset, bad_end, wide);
                assert!(check_layered_raw_arrays(&bad).is_err());

                // Two separately valid array nodes for one semantic array
                // are ambiguous, even if equal bytes.
                let mut duplicate = without_footer[..27].to_vec();
                node(
                    &mut duplicate,
                    "LayeredTexture",
                    &layer_props,
                    3,
                    wide,
                    |layer| {
                        node(layer, "BlendModes", &modes, 1, wide, |_| {});
                        node(layer, "BlendModes", &modes, 1, wide, |_| {});
                        node(layer, "Alphas", &alphas, 1, wide, |_| {});
                    },
                );
                assert!(check_layered_raw_arrays(&duplicate)
                    .unwrap_err()
                    .contains("duplicate array"));
                let mut extra_child = without_footer[..27].to_vec();
                node(
                    &mut extra_child,
                    "LayeredTexture",
                    &layer_props,
                    3,
                    wide,
                    |layer| {
                        node(layer, "BlendModes", &modes, 1, wide, |n| {
                            node(n, "Unexpected", &[], 0, wide, |_| {});
                        });
                        node(layer, "Alphas", &alphas, 1, wide, |_| {});
                    },
                );
                assert!(check_layered_raw_arrays(&extra_child)
                    .unwrap_err()
                    .contains("unexpected child"));
            }
        }
    }

    #[test]
    fn raw_structure_walk_depth_is_bounded() {
        fn nest(bytes: &mut Vec<u8>, level: usize) {
            if level > 0 {
                node(bytes, "Nested", &[], 0, false, |b| nest(b, level - 1));
            }
        }
        let mut bytes = b"Kaydara FBX Binary  \x00\x1a\x00".to_vec();
        assert!(check_layered_raw_arrays(&bytes).is_err());
        bytes.extend_from_slice(&7400u32.to_le_bytes());
        nest(&mut bytes, MAX_RAW_NODE_DEPTH + 3);
        assert!(check_layered_raw_arrays(&bytes)
            .unwrap_err()
            .contains("depth"));
    }
}

/// One source `Texture` node's raw sampler facts (M2M-035-R1 extended
/// texture scene). fbx-rs does not expose the Texture node's Mapping
/// children (`UVSet`/`Translation`/`Rotation`/`Scaling` single-property
/// records), so the raw bytes are scanned; exporters write the source's raw
/// values back verbatim (Blender's negated-rotation/reciprocal-scaling is an
/// IMPORT convention — the raw FBX values are authoritative).
#[derive(Debug, Clone, Default)]
pub struct TextureRawOut {
    /// The Texture node's object id (pairs with `Scene::textures` via
    /// `Texture::source_id`).
    pub id: i64,
    /// `UVSet` child value, when present.
    pub uv_set: Option<String>,
    /// `Translation` child (raw FBX vector), when present.
    pub translation: Option<[f64; 3]>,
    /// `Rotation` child (raw FBX vector — NOT a quaternion), when present.
    pub rotation: Option<[f64; 3]>,
    /// `Scaling` child (raw FBX vector), when present.
    pub scaling: Option<[f64; 3]>,
}

/// Video-node graph facts the exporter needs to reproduce the source's
/// material→texture→video bindings EXACTLY (M2M-035-R1-MATERIAL-INTEGRATION):
/// `Video` object (id, name property), Connections `OO` rows, and `Texture`
/// node sampler children. fbx-rs merges the Video node into its Texture
/// projection and does not expose the video node's NAME — and Blender names
/// the Video node after the image DATABLOCK, which may differ from the file
/// reference (the independent material oracle catches exactly that). The raw
/// bytes are the only exact source, so the loader scans them; failure mode:
/// an empty graph (the exporter then falls back to the filename-derived name
/// — reported via the corpus/oracle evidence, never silently "corrected").
#[derive(Debug, Default)]
pub struct VideoGraph {
    /// (object id, name property) per `Video` node, file order.
    pub videos: Vec<(i64, String)>,
    /// Per-Video-node OWN reference metadata (Filename/RelativeFilename
    /// child properties), keyed by object id — distinct from per-Texture
    /// aliases (HAL video-link gate: never take a Texture's file reference
    /// as the group's Video metadata).
    pub video_meta: std::collections::HashMap<i64, VideoMetaOut>,
    /// Connections `OO` rows (from, to), file order.
    pub oo_edges: Vec<(i64, i64)>,
    /// `Texture` node sampler facts, file order.
    pub textures: Vec<TextureRawOut>,
    /// `LayeredTexture` node authoritative arrays (BlendModes/Alphas),
    /// file order.
    pub layered: Vec<LayeredRawOut>,
}

#[path = "associate_model.rs"]
pub(crate) mod associate_model;
#[path = "editor_raw.rs"]
pub mod editor_raw;

#[derive(Clone, Copy)]
struct CheckedRecord<'a> {
    name: &'a [u8],
    props: &'a [u8],
    nprops: usize,
    depth: usize,
    record_start: usize,
    props_start: usize,
    props_end: usize,
    node_end: usize,
    leaf: bool,
}

/// HAL raw-array safety gate (PRE-PARSE): scan every LayeredTexture node
/// and decode its authoritative BlendModes/Alphas arrays with the bounded
/// exact-extent decoder BEFORE any third-party parsing runs. A structural
/// surprise (count over cap, length overrun, zlib extent mismatch —
/// truncated/trailing/overrunning — or unsupported encoding) is returned
/// as an error so `fbx::load` refuses before fbx-rs/ufbx ever sees the
/// malformed arrays: no unbounded decode, no allocation driven by an
/// untrusted count, no hang/OOM. Semantic validation (mode range, alpha
/// finiteness, child-count consistency) stays in the exporter's
/// `validate_scene`; this gate is purely the memory-safety boundary.
pub fn check_layered_raw_arrays(bytes: &[u8]) -> Result<(), String> {
    // Binary guard only; ASCII stays on the existing parser path.
    if !bytes.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return Ok(());
    }
    let version = u32::from_le_bytes(
        bytes
            .get(23..27)
            .ok_or("truncated binary FBX version")?
            .try_into()
            .unwrap(),
    );
    check_walk(
        bytes,
        27,
        bytes.len(),
        version >= 7500,
        0,
        false,
        &mut |_| Ok(()),
    )
}

/// Bound recursion; every sibling advances within its actual parent extent.
/// Root null can be followed by SDK footer; child null must end the parent.
const MAX_RAW_NODE_DEPTH: usize = 128;

fn check_walk(
    bytes: &[u8],
    mut pos: usize,
    end: usize,
    wide: bool,
    depth: usize,
    parent_layered: bool,
    visitor: &mut impl FnMut(CheckedRecord<'_>) -> Result<(), String>,
) -> Result<(), String> {
    if depth > MAX_RAW_NODE_DEPTH || pos > end || end > bytes.len() {
        return Err("binary FBX record depth or parent extent invalid".into());
    }
    let word = if wide { 8 } else { 4 };
    let hdr = word * 3 + 1;
    let mut modes_seen = false;
    let mut alphas_seen = false;
    while pos < end {
        let header_end = pos.checked_add(hdr).ok_or("binary FBX header overflow")?;
        let header = bytes
            .get(pos..header_end)
            .filter(|_| header_end <= end)
            .ok_or("truncated binary FBX node header within parent")?;
        if header.iter().all(|&b| b == 0) {
            if depth != 0 && header_end != end {
                return Err("binary FBX child null record precedes parent end".into());
            }
            // Top-level null terminates the root list; footer is not a node.
            return Ok(());
        }
        let read_word = |offset: usize| -> Result<usize, String> {
            let raw = if wide {
                u64::from_le_bytes(header[offset..offset + word].try_into().unwrap())
            } else {
                u64::from(u32::from_le_bytes(
                    header[offset..offset + word].try_into().unwrap(),
                ))
            };
            usize::try_from(raw).map_err(|_| "binary FBX node word exceeds address space".into())
        };
        let node_end = read_word(0)?;
        let nprops = read_word(word)?;
        let plen = read_word(word * 2)?;
        let nlen = usize::from(header[hdr - 1]);
        let name_end = header_end
            .checked_add(nlen)
            .ok_or("binary FBX name extent overflow")?;
        let props_end = name_end
            .checked_add(plen)
            .ok_or("binary FBX property extent overflow")?;
        if node_end <= pos || name_end > node_end || props_end > node_end || node_end > end {
            return Err(format!("binary FBX node extent invalid at byte {pos}"));
        }
        // Every property consumes at least a tag byte; ordinary property
        // decoding remains the downstream parser's job.
        if (nprops == 0) != (plen == 0) || nprops > plen {
            return Err(format!(
                "binary FBX node property count/extent invalid at byte {pos}"
            ));
        }
        let name = &bytes[header_end..name_end];
        let layered_array = if parent_layered {
            match name {
                b"BlendModes" => Some((b'i', "BlendModes", &mut modes_seen)),
                b"Alphas" => Some((b'd', "Alphas", &mut alphas_seen)),
                _ => None,
            }
        } else {
            None
        };
        let has_layered_array = layered_array.is_some();
        if let Some((want, label, seen)) = layered_array {
            if *seen {
                return Err(format!(
                    "LayeredTexture array {label}: duplicate array node"
                ));
            }
            *seen = true;
            if nprops != 1 {
                return Err(format!(
                    "LayeredTexture array {label}: expected exactly one property, got {nprops}"
                ));
            }
            // Only a leaf (optionally with a complete terminal null record)
            // is valid. The property must use its *own* exact extent.
            let tail = &bytes[props_end..node_end];
            if !tail.is_empty() && (tail.len() != hdr || tail.iter().any(|&b| b != 0)) {
                return Err(format!(
                    "LayeredTexture array {label}: unexpected child/record extent"
                ));
            }
            if decode_array_bytes(bytes, name_end, props_end, want).is_none() {
                return Err(format!(
                    "LayeredTexture array {label}: decode failed (count over cap, length overrun, zlib extent mismatch, or unsupported encoding)"
                ));
            }
        }
        // Only a structurally checked record and its exact owned-by-input
        // property extent reach the scoped evidence visitor. A later error
        // drops its entire accumulator; no partial-source report is returned.
        visitor(CheckedRecord {
            name,
            props: &bytes[name_end..props_end],
            nprops,
            depth,
            record_start: pos,
            props_start: name_end,
            props_end,
            node_end,
            leaf: props_end == node_end
                || (node_end - props_end == hdr
                    && bytes[props_end..node_end].iter().all(|&b| b == 0)),
        })?;
        if !has_layered_array && props_end < node_end {
            check_walk(
                bytes,
                props_end,
                node_end,
                wide,
                depth + 1,
                name == b"LayeredTexture",
                visitor,
            )?;
        }
        pos = node_end;
    }
    Ok(())
}

/// A Video node's own reference metadata (HAL video-link gate).
#[derive(Debug, Clone, Default)]
pub struct VideoMetaOut {
    pub filename: Option<String>,
    pub relative_filename: Option<String>,
}

/// Authoritative raw LayeredTexture arrays (HAL UV-layered validation
/// gate): the BlendModes i32 / Alphas f64 arrays exactly as written.
/// fbx-rs/ufbx coerce unknown blend modes (e.g. 999 -> 0), so the raw
/// bytes are the only exact source for preservation and validation.
#[derive(Debug, Clone, Default)]
pub struct LayeredRawOut {
    /// The LayeredTexture node's object id (pairs with `Scene::textures`).
    pub id: i64,
    pub modes: Vec<i32>,
    pub alphas: Vec<f64>,
}

/// Element-count cap for raw FBX array decode (HAL raw-array gate:
/// "count over cap 4097 > source gate bounded 4096 proposal"). Enforced
/// BEFORE any allocation or third-party decoding — an untrusted count must
/// never drive memory.
const MAX_RAW_ARRAY_ELEMENTS: usize = 4096;

/// Bounded, exact-extent zlib decode (HAL raw-array gate): the stream must
/// finish with a verified adler32 (`MZStatus::StreamEnd`), write exactly
/// `expected` bytes, and consume the ENTIRE payload — trailing data,
/// truncation and over-decoding are all refusals. Output is bounded to
/// `expected + 1` so an overrunning stream fails instead of growing memory
/// (the independent oracle's Python decoder uses `decompress(payload,
/// expected + 1)` + `eof` + `unused_data` + `unconsumed_tail` checks —
/// this is the Rust equivalent).
fn zlib_decode_exact(payload: &[u8], expected: usize) -> Option<Vec<u8>> {
    use miniz_oxide::inflate::stream::{inflate as mz_inflate, InflateState};
    use miniz_oxide::{DataFormat, MZFlush, MZStatus};
    let mut out = vec![0u8; expected + 1];
    let mut state = InflateState::new(DataFormat::Zlib);
    let res = mz_inflate(&mut state, payload, &mut out, MZFlush::Finish);
    if !matches!(res.status, Ok(MZStatus::StreamEnd)) {
        return None;
    }
    if res.bytes_written != expected || res.bytes_consumed != payload.len() {
        return None;
    }
    Some(out[..expected].to_vec())
}

/// Decode an FBX binary typed array: `[type][count u32][encoding u32]
/// [len u32][data]` — encoding 0 = raw (`len` bytes, must equal
/// `count * element_size`), 1 = zlib (`len` is the COMPRESSED stored
/// length, not `count * element_size` — decoded extent is verified
/// exactly by `zlib_decode_exact`). The count is capped BEFORE any
/// allocation; a declared `len` reaching past the property extent is a
/// corruption refusal, never a longer read. Returns the decoded elements,
/// or None on any structural surprise (fail-closed).
fn decode_array_bytes(bytes: &[u8], pos: usize, end: usize, want_type: u8) -> Option<Vec<u8>> {
    if end > bytes.len() || pos.checked_add(13)? > end || bytes.get(pos).copied() != Some(want_type)
    {
        return None;
    }
    let mut p = pos + 1;
    let count = u32::from_le_bytes(bytes.get(p..p + 4)?.try_into().ok()?) as usize;
    p += 4;
    // Bound BEFORE allocation or decoding (HAL raw-array safety gate:
    // count-overflow u32::MAX and count-over-cap 4097 both refuse here).
    if count > MAX_RAW_ARRAY_ELEMENTS {
        return None;
    }
    let encoding = u32::from_le_bytes(bytes.get(p..p + 4)?.try_into().ok()?);
    p += 4;
    let len = u32::from_le_bytes(bytes.get(p..p + 4)?.try_into().ok()?) as usize;
    p += 4;
    let elem = if want_type == b'i' { 4 } else { 8 };
    let expected = count.checked_mul(elem)?;
    // Declared payload must fit inside the property extent (length-overrun
    // refusal — a declared length beyond the node is corruption).
    let payload_end = p.checked_add(len)?;
    if payload_end != end {
        return None;
    }
    let data = &bytes[p..payload_end];
    match encoding {
        0 => {
            if len != expected {
                return None;
            }
            Some(data.to_vec())
        }
        1 => zlib_decode_exact(data, expected),
        _ => None,
    }
}

/// Scan the binary FBX tree for `Video` nodes and `OO` connection rows.
/// Handles both node-header widths (32-bit FBX < 7500, 64-bit >= 7500) per
/// the file's version. Structural surprises stop the walk and keep what was
/// found (callers fall back, never fail the whole load).
pub fn read_video_graph(bytes: &[u8]) -> VideoGraph {
    let mut out = VideoGraph::default();
    if bytes.len() < 27 {
        return out;
    }
    let version = u32::from_le_bytes([bytes[23], bytes[24], bytes[25], bytes[26]]);
    let wide = version >= 7500;
    walk_video_graph(bytes, 27, bytes.len(), wide, &mut out);
    out
}

fn walk_video_graph(bytes: &[u8], pos: usize, end: usize, wide: bool, out: &mut VideoGraph) {
    // Header: 32-bit [end u32][nprops u32][plen u32][nlen u8] (13 B);
    // 64-bit [end u64][nprops u64][plen u64][nlen u8] (25 B). Property
    // values ('L' i64, 'S' [u32 len][bytes]) are width-independent.
    let hdr = if wide { 25 } else { 13 };
    let mut pos = pos;
    while pos + hdr <= end {
        // Null record terminates the child list.
        if bytes[pos..pos + hdr].iter().all(|&b| b == 0) {
            break;
        }
        let u64_at = |p: usize| -> Option<u64> {
            bytes
                .get(p..p + 8)
                .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
        };
        let u32_at = |p: usize| -> Option<u32> {
            bytes
                .get(p..p + 4)
                .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        };
        let (node_end, nprops, plen) = if wide {
            match (u64_at(pos), u64_at(pos + 8), u64_at(pos + 16)) {
                (Some(e), Some(np), Some(pl)) => (e as usize, np, pl),
                _ => break,
            }
        } else {
            match (u32_at(pos), u32_at(pos + 4), u32_at(pos + 8)) {
                (Some(e), Some(np), Some(pl)) => (e as usize, np as u64, pl as u64),
                _ => break,
            }
        };
        let nlen_pos = if wide { pos + 24 } else { pos + 12 };
        let nlen = bytes[nlen_pos] as usize;
        let name_start = nlen_pos + 1;
        let name_end = name_start + nlen;
        if name_end > bytes.len() || node_end > bytes.len() || node_end <= pos {
            break; // structural surprise — stop, keep what we have
        }
        let name = &bytes[name_start..name_end];
        let props_start = name_end;
        let props_end = props_start + plen as usize;
        if props_end > node_end {
            break;
        }
        match name {
            b"Video" if nprops == 3 => {
                // Direct properties: [L id][S name][S attrType].
                if bytes.get(props_start).copied() == Some(b'L') && props_start + 9 <= props_end {
                    let id = i64::from_le_bytes(
                        bytes[props_start + 1..props_start + 9].try_into().unwrap(),
                    );
                    let q = props_start + 9;
                    if bytes.get(q).copied() == Some(b'S') && q + 5 <= props_end {
                        let sl =
                            u32::from_le_bytes(bytes[q + 1..q + 5].try_into().unwrap()) as usize;
                        if q + 5 + sl <= props_end {
                            let name =
                                String::from_utf8_lossy(&bytes[q + 5..q + 5 + sl]).into_owned();
                            // The Video record's OWN reference metadata
                            // lives as child nodes ("Filename"/
                            // "RelativeFilename", each one 'S' property) —
                            // distinct from per-Texture aliases (HAL
                            // video-link gate).
                            let mut meta = VideoMetaOut::default();
                            let mut q2 = props_end;
                            while q2 + hdr <= node_end {
                                if bytes[q2..q2 + hdr].iter().all(|&b| b == 0) {
                                    break;
                                }
                                let (cne2, _cnp2, _cpl2) = if wide {
                                    match (u64_at(q2), u64_at(q2 + 8), u64_at(q2 + 16)) {
                                        (Some(e), Some(np), Some(pl)) => (e as usize, np, pl),
                                        _ => break,
                                    }
                                } else {
                                    match (u32_at(q2), u32_at(q2 + 4), u32_at(q2 + 8)) {
                                        (Some(e), Some(np), Some(pl)) => {
                                            (e as usize, np as u64, pl as u64)
                                        }
                                        _ => break,
                                    }
                                };
                                let cnl_pos2 = if wide { q2 + 24 } else { q2 + 12 };
                                let cnl2 = bytes[cnl_pos2] as usize;
                                let cname_start2 = cnl_pos2 + 1;
                                let cname_end2 = cname_start2 + cnl2;
                                if cne2 > node_end || cne2 <= q2 || cname_end2 > cne2 {
                                    break;
                                }
                                let cname2 = &bytes[cname_start2..cname_end2];
                                if cname2 == b"Filename" || cname2 == b"RelativeFilename" {
                                    // The child's property region starts
                                    // immediately after its name (cne2 already
                                    // accounts for the property length).
                                    let pstart2 = cname_end2;
                                    if bytes.get(pstart2).copied() == Some(b'S')
                                        && pstart2 + 5 <= cne2
                                    {
                                        let l2 = u32::from_le_bytes(
                                            bytes[pstart2 + 1..pstart2 + 5].try_into().unwrap(),
                                        ) as usize;
                                        if pstart2 + 5 + l2 <= cne2 {
                                            let v = String::from_utf8_lossy(
                                                &bytes[pstart2 + 5..pstart2 + 5 + l2],
                                            )
                                            .into_owned();
                                            if cname2 == b"Filename" {
                                                meta.filename = Some(v);
                                            } else {
                                                meta.relative_filename = Some(v);
                                            }
                                        }
                                    }
                                }
                                q2 = cne2;
                            }
                            if meta.filename.is_some() || meta.relative_filename.is_some() {
                                out.video_meta.insert(id, meta);
                            }
                            out.videos.push((id, name));
                        }
                    }
                }
            }
            b"Texture" => {
                // Direct properties: [L id][S name][S type]. The id pairs
                // this record with `Scene::textures` via `Texture::
                // source_id`. Sampler facts (UVSet/Translation/Rotation/
                // Scaling) live as P70 `P` entries inside the node's
                // Properties70 child: [S name][S type][S type2][S flag]
                // [value...] — vectors as three individual 'D' doubles
                // (the app's BinaryParser + HAL's oracle agree on this
                // layout).
                let mut tex = TextureRawOut::default();
                if bytes.get(props_start).copied() == Some(b'L') && props_start + 9 <= props_end {
                    tex.id = i64::from_le_bytes(
                        bytes[props_start + 1..props_start + 9].try_into().unwrap(),
                    );
                }
                // Scan the Texture node's children for Properties70.
                let mut q = props_end;
                while q + hdr <= node_end {
                    if bytes[q..q + hdr].iter().all(|&b| b == 0) {
                        break;
                    }
                    let (cne, _cnp, cpl) = if wide {
                        match (u64_at(q), u64_at(q + 8), u64_at(q + 16)) {
                            (Some(e), Some(np), Some(pl)) => (e as usize, np, pl),
                            _ => break,
                        }
                    } else {
                        match (u32_at(q), u32_at(q + 4), u32_at(q + 8)) {
                            (Some(e), Some(np), Some(pl)) => (e as usize, np as u64, pl as u64),
                            _ => break,
                        }
                    };
                    let cnl_pos = if wide { q + 24 } else { q + 12 };
                    let cnl = bytes[cnl_pos] as usize;
                    let cname_start = cnl_pos + 1;
                    let cname_end = cname_start + cnl;
                    if cne > node_end || cne <= q || cname_end > cne {
                        break;
                    }
                    let cname = &bytes[cname_start..cname_end];
                    let children_start = cname_end + cpl as usize;
                    if cname == b"Properties70" {
                        // Parse its P entries.
                        let mut r = children_start;
                        while r + hdr <= cne {
                            if bytes[r..r + hdr].iter().all(|&b| b == 0) {
                                break;
                            }
                            let (rne, rnp, _rpl) = if wide {
                                match (u64_at(r), u64_at(r + 8), u64_at(r + 16)) {
                                    (Some(e), Some(np), Some(pl)) => (e as usize, np, pl),
                                    _ => break,
                                }
                            } else {
                                match (u32_at(r), u32_at(r + 4), u32_at(r + 8)) {
                                    (Some(e), Some(np), Some(pl)) => {
                                        (e as usize, np as u64, pl as u64)
                                    }
                                    _ => break,
                                }
                            };
                            let rnl_pos = if wide { r + 24 } else { r + 12 };
                            let rnl = bytes[rnl_pos] as usize;
                            let rname_start = rnl_pos + 1;
                            let rname_end = rname_start + rnl;
                            if rne > cne || rne <= r || rname_end > rne {
                                break;
                            }
                            if &bytes[rname_start..rname_end] == b"P" && rnp >= 5 {
                                // [S name][S type][S type2][S flag][value]
                                let mut sp = rname_end;
                                let mut ok = true;
                                let mut field = [0u8; 16];
                                let mut flen = 0usize;
                                for idx in 0..4u32 {
                                    if bytes.get(sp).copied() != Some(b'S') || sp + 5 > rne {
                                        ok = false;
                                        break;
                                    }
                                    let l = u32::from_le_bytes(
                                        bytes[sp + 1..sp + 5].try_into().unwrap(),
                                    ) as usize;
                                    if sp + 5 + l > rne {
                                        ok = false;
                                        break;
                                    }
                                    if idx == 0 {
                                        flen = field.len().min(l);
                                        field[..flen]
                                            .copy_from_slice(&bytes[sp + 5..sp + 5 + flen]);
                                    }
                                    sp += 5 + l;
                                }
                                if !ok {
                                    r = rne;
                                    continue;
                                }
                                let name = &field[..flen];
                                if name == b"UVSet" {
                                    if bytes.get(sp).copied() == Some(b'S') && sp + 5 <= rne {
                                        let l = u32::from_le_bytes(
                                            bytes[sp + 1..sp + 5].try_into().unwrap(),
                                        ) as usize;
                                        if sp + 5 + l <= rne {
                                            tex.uv_set = Some(
                                                String::from_utf8_lossy(&bytes[sp + 5..sp + 5 + l])
                                                    .into_owned(),
                                            );
                                        }
                                    }
                                } else if matches!(name, b"Translation" | b"Rotation" | b"Scaling")
                                {
                                    let mut comps = [0f64; 3];
                                    let mut good = true;
                                    for c in comps.iter_mut() {
                                        if bytes.get(sp).copied() != Some(b'D') || sp + 9 > rne {
                                            good = false;
                                            break;
                                        }
                                        *c = f64::from_le_bytes(
                                            bytes[sp + 1..sp + 9].try_into().unwrap(),
                                        );
                                        sp += 9;
                                    }
                                    if good {
                                        match name {
                                            b"Translation" => tex.translation = Some(comps),
                                            b"Rotation" => tex.rotation = Some(comps),
                                            _ => tex.scaling = Some(comps),
                                        }
                                    }
                                }
                            }
                            r = rne;
                        }
                    }
                    q = cne;
                }
                out.textures.push(tex);
            }
            b"LayeredTexture" if nprops == 3 => {
                // Direct properties: [L id][S name][S attrType]. The
                // authoritative BlendModes/Alphas arrays live as child
                // nodes — fbx-rs/ufbx coerce unknown blend modes (e.g.
                // 999 -> 0), so the raw bytes are the only exact source
                // (HAL UV-layered validation gate).
                if bytes.get(props_start).copied() == Some(b'L') && props_start + 9 <= props_end {
                    let id = i64::from_le_bytes(
                        bytes[props_start + 1..props_start + 9].try_into().unwrap(),
                    );
                    let mut modes: Option<Vec<i32>> = None;
                    let mut alphas: Option<Vec<f64>> = None;
                    let mut q = props_end;
                    while q + hdr <= node_end {
                        if bytes[q..q + hdr].iter().all(|&b| b == 0) {
                            break;
                        }
                        let (cne, _cnp, _cpl) = if wide {
                            match (u64_at(q), u64_at(q + 8), u64_at(q + 16)) {
                                (Some(e), Some(np), Some(pl)) => (e as usize, np, pl),
                                _ => break,
                            }
                        } else {
                            match (u32_at(q), u32_at(q + 4), u32_at(q + 8)) {
                                (Some(e), Some(np), Some(pl)) => (e as usize, np as u64, pl as u64),
                                _ => break,
                            }
                        };
                        let cnl_pos = if wide { q + 24 } else { q + 12 };
                        let cnl = bytes[cnl_pos] as usize;
                        let cname_start = cnl_pos + 1;
                        let cname_end = cname_start + cnl;
                        if cne > node_end || cne <= q || cname_end > cne {
                            break;
                        }
                        let cname = &bytes[cname_start..cname_end];
                        let Some(array_end) = usize::try_from(_cpl)
                            .ok()
                            .and_then(|n| cname_end.checked_add(n))
                        else {
                            break;
                        };
                        if array_end > cne {
                            break;
                        }
                        if cname == b"BlendModes" && modes.is_none() && _cnp == 1 {
                            if let Some(d) = decode_array_bytes(bytes, cname_end, array_end, b'i') {
                                modes = Some(
                                    d.as_chunks::<4>()
                                        .0
                                        .iter()
                                        .map(|w| i32::from_le_bytes(*w))
                                        .collect(),
                                );
                            }
                        } else if cname == b"Alphas" && alphas.is_none() && _cnp == 1 {
                            if let Some(d) = decode_array_bytes(bytes, cname_end, array_end, b'd') {
                                alphas = Some(
                                    d.as_chunks::<8>()
                                        .0
                                        .iter()
                                        .map(|w| f64::from_le_bytes(*w))
                                        .collect(),
                                );
                            }
                        }
                        q = cne;
                    }
                    if modes.is_some() || alphas.is_some() {
                        out.layered.push(LayeredRawOut {
                            id,
                            modes: modes.unwrap_or_default(),
                            alphas: alphas.unwrap_or_default(),
                        });
                    }
                }
            }
            b"C" if nprops >= 2
                && bytes.get(props_start).copied() == Some(b'S')
                && props_start + 5 <= props_end =>
            {
                // [S kind][L from][L to]([S prop]) — collect OO rows.
                let sl =
                    u32::from_le_bytes(bytes[props_start + 1..props_start + 5].try_into().unwrap())
                        as usize;
                let kind_start = props_start + 5;
                let kind_end = kind_start + sl;
                if kind_end + 18 <= props_end && &bytes[kind_start..kind_end] == b"OO" {
                    let a = kind_end;
                    let b = a + 9;
                    if bytes[a] == b'L' && bytes[b] == b'L' && b + 8 <= props_end {
                        let from = i64::from_le_bytes(bytes[a + 1..a + 9].try_into().unwrap());
                        let to = i64::from_le_bytes(bytes[b + 1..b + 9].try_into().unwrap());
                        out.oo_edges.push((from, to));
                    }
                }
            }
            _ => {}
        }
        // Recurse into children (properties..node_end); the null record
        // breaks the child loop.
        walk_video_graph(bytes, props_end, node_end, wide, out);
        pos = node_end;
    }
}

/// ASCII counterpart to [`read_video_graph`]: acquires the same Video /
/// Texture / LayeredTexture / connection facts from an ASCII source's bounded
/// syntax `Document` (Route 1 extended to the layered + video classes).
///
/// Encoding differences from the binary walker, all grounded against the
/// committed ASCII twin's parsed `Document`:
/// - object names arrive as single `Class::Name` tokens; the binary path stores
///   the packed `Name\x00\x01Class` and `lib.rs` strips it to the basename, so
///   here the basename is extracted directly and `lib.rs`'s `split('\x00')`
///   becomes a no-op — both paths yield the identical `video_name`;
/// - P-entry vector values (Translation/Rotation/Scaling) are three separate
///   properties, with `-0` re-parsing as `AsciiNegativeZero` (mapped to -0.0 so
///   signed zero survives exactly);
/// - BlendModes/Alphas are `AsciiArray` (I64 / F64-bits) rather than binary
///   typed arrays;
/// - embedded video content (Raw) has no ASCII representation and is never read
///   by this acquisition (the binary walker ignores it too).
pub fn read_video_graph_ascii(doc: &Document<'_>) -> Result<VideoGraph, String> {
    let mut out = VideoGraph::default();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); doc.nodes.len()];
    for (j, n) in doc.nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            if j != p {
                children[p].push(j);
            }
        }
    }
    for (i, node) in doc.nodes.iter().enumerate() {
        let props: &[Property] = &doc.properties[node.properties.clone()];
        match node.name {
            b"Video" if props.len() == 3 => {
                let id = match ascii_i64_prop(&props[0]) {
                    Some(id) => id,
                    None => continue,
                };
                let full_name = match ascii_str_prop(&props[1]) {
                    Some(s) => s,
                    None => continue,
                };
                let name = ascii_object_basename(full_name);
                // The Video record's OWN reference metadata lives as child
                // nodes ("Filename"/"RelativeFilename", one value each) —
                // distinct from per-Texture aliases (HAL video-link gate).
                let mut meta = VideoMetaOut::default();
                for &c in &children[i] {
                    let cn = &doc.nodes[c];
                    let cp: &[Property] = &doc.properties[cn.properties.clone()];
                    if cp.len() != 1 {
                        continue;
                    }
                    let val = match ascii_str_prop(&cp[0]) {
                        Some(v) => v,
                        None => continue,
                    };
                    match cn.name {
                        b"Filename" => meta.filename = Some(val.to_string()),
                        b"RelativeFilename" => meta.relative_filename = Some(val.to_string()),
                        _ => {}
                    }
                }
                if meta.filename.is_some() || meta.relative_filename.is_some() {
                    out.video_meta.insert(id, meta);
                }
                out.videos.push((id, name));
            }
            b"Texture" => {
                // Direct properties: [id][name][type]; sampler facts (UVSet /
                // Translation / Rotation / Scaling) live as P70 `P` entries.
                let mut tex = TextureRawOut::default();
                if let Some(id) = props.first().and_then(ascii_i64_prop) {
                    tex.id = id;
                }
                for &c in &children[i] {
                    let cn = &doc.nodes[c];
                    if cn.name != b"Properties70" {
                        continue;
                    }
                    for &pc in &children[c] {
                        let pn = &doc.nodes[pc];
                        if pn.name != b"P" {
                            continue;
                        }
                        let pp: &[Property] = &doc.properties[pn.properties.clone()];
                        if pp.len() < 5 {
                            continue;
                        }
                        let pname = match ascii_str_prop(&pp[0]) {
                            Some(s) => s,
                            None => continue,
                        };
                        match pname {
                            "UVSet" => {
                                if let Some(s) = ascii_str_prop(&pp[4]) {
                                    tex.uv_set = Some(s.to_string());
                                }
                            }
                            "Translation" | "Rotation" | "Scaling" => {
                                if let Some(comps) = ascii_f64_triple(&pp[4..]) {
                                    match pname {
                                        "Translation" => tex.translation = Some(comps),
                                        "Rotation" => tex.rotation = Some(comps),
                                        _ => tex.scaling = Some(comps),
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                out.textures.push(tex);
            }
            b"LayeredTexture" if props.len() == 3 => {
                // Direct properties: [id][name][type]; the authoritative
                // BlendModes/Alphas arrays live as child nodes (HAL raw-array
                // gate — fbx-rs coerces unknown blend modes, raw bytes are the
                // only exact source). Malformed array nodes refuse with a typed
                // error mirroring the binary `check_walk` gate (duplicate array
                // node, property count, decode failure) — never a silent
                // coercion to an empty array (M2M-035-R1 ASCII parity).
                let id = match ascii_i64_prop(&props[0]) {
                    Some(id) => id,
                    None => continue,
                };
                let mut modes: Option<Vec<i32>> = None;
                let mut alphas: Option<Vec<f64>> = None;
                let mut modes_seen = false;
                let mut alphas_seen = false;
                for &c in &children[i] {
                    let cn = &doc.nodes[c];
                    let cp: &[Property] = &doc.properties[cn.properties.clone()];
                    if cn.name == b"BlendModes" {
                        if modes_seen {
                            return Err(
                                "LayeredTexture array BlendModes: duplicate array node".into()
                            );
                        }
                        modes_seen = true;
                        if cp.len() != 1 {
                            return Err(format!(
                                "LayeredTexture array BlendModes: expected exactly one property, got {}",
                                cp.len()
                            ));
                        }
                        modes = Some(ascii_i32_array(&cp[0]).ok_or_else(|| {
                            "LayeredTexture array BlendModes: decode failed (count over cap 4096, unsupported element type or value out of range)".to_string()
                        })?);
                    } else if cn.name == b"Alphas" {
                        if alphas_seen {
                            return Err("LayeredTexture array Alphas: duplicate array node".into());
                        }
                        alphas_seen = true;
                        if cp.len() != 1 {
                            return Err(format!(
                                "LayeredTexture array Alphas: expected exactly one property, got {}",
                                cp.len()
                            ));
                        }
                        alphas = Some(ascii_f64_array(&cp[0]).ok_or_else(|| {
                            "LayeredTexture array Alphas: decode failed (count over cap 4096, unsupported element type or value out of range)".to_string()
                        })?);
                    }
                }
                if modes.is_some() || alphas.is_some() {
                    out.layered.push(LayeredRawOut {
                        id,
                        modes: modes.unwrap_or_default(),
                        alphas: alphas.unwrap_or_default(),
                    });
                }
            }
            b"C" if props.len() >= 2 => {
                // [kind][from][to]([prop]) — collect OO rows.
                let kind = match ascii_str_prop(&props[0]) {
                    Some(k) => k,
                    None => continue,
                };
                if kind == "OO" && props.len() >= 3 {
                    if let (Some(from), Some(to)) =
                        (ascii_i64_prop(&props[1]), ascii_i64_prop(&props[2]))
                    {
                        out.oo_edges.push((from, to));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn ascii_str_prop<'a, 'b>(p: &'b Property<'a>) -> Option<&'b str> {
    let bytes: &'b [u8] = match p {
        Property::String(s) => &s[..],
        Property::AsciiBare(s) => s,
        _ => return None,
    };
    std::str::from_utf8(bytes).ok()
}

fn ascii_i64_prop(p: &Property) -> Option<i64> {
    match p {
        Property::I64(v) => Some(*v),
        Property::I32(v) => Some(*v as i64),
        _ => None,
    }
}

fn ascii_f64_prop(p: &Property) -> Option<f64> {
    match p {
        Property::F64(bits) => Some(f64::from_bits(*bits)),
        Property::F32(bits) => Some(f32::from_bits(*bits) as f64),
        // `-0` re-parses as this variant; keep signed zero exact.
        Property::AsciiNegativeZero => Some(f64::from_bits(0x8000_0000_0000_0000)),
        Property::I64(v) => Some(*v as f64),
        Property::I32(v) => Some(*v as f64),
        _ => None,
    }
}

fn ascii_f64_triple(vals: &[Property]) -> Option<[f64; 3]> {
    if vals.len() < 3 {
        return None;
    }
    Some([
        ascii_f64_prop(&vals[0])?,
        ascii_f64_prop(&vals[1])?,
        ascii_f64_prop(&vals[2])?,
    ])
}

fn ascii_i32_array(p: &Property) -> Option<Vec<i32>> {
    let values = match p {
        Property::AsciiArray(values) => values,
        _ => return None,
    };
    // Source-gate cap parity (FBX-ASCII-LAYERED-BOUNDARY): the binary
    // decode_array_bytes refuses a declared count over
    // MAX_RAW_ARRAY_ELEMENTS before any allocation; the ASCII path enforces
    // the same bound here (the parser's own limit is 1<<27, far above the
    // source gate). The parser already enforces declared == actual count.
    if values.len() > MAX_RAW_ARRAY_ELEMENTS {
        return None;
    }
    let mut out = Vec::with_capacity(values.len());
    for v in values {
        match v {
            AsciiValue::I64(n) => out.push(i32::try_from(*n).ok()?),
            _ => return None,
        }
    }
    Some(out)
}

fn ascii_f64_array(p: &Property) -> Option<Vec<f64>> {
    let values = match p {
        Property::AsciiArray(values) => values,
        _ => return None,
    };
    // Source-gate cap parity (FBX-ASCII-LAYERED-BOUNDARY): see
    // ascii_i32_array.
    if values.len() > MAX_RAW_ARRAY_ELEMENTS {
        return None;
    }
    let mut out = Vec::with_capacity(values.len());
    for v in values {
        match v {
            AsciiValue::F64(bits) => out.push(f64::from_bits(*bits)),
            AsciiValue::NegativeZero => out.push(f64::from_bits(0x8000_0000_0000_0000)),
            _ => return None,
        }
    }
    Some(out)
}

fn ascii_object_basename(name: &str) -> String {
    // ASCII object names are single `Class::Name` tokens. Split at the first
    // `::` so the result matches the binary path's basename (the packed
    // `Name\x00\x01Class` stripped by lib.rs); a name without `::` is used
    // as-is.
    match name.split_once("::") {
        Some((_, after)) => after.to_string(),
        None => name.to_string(),
    }
}

#[path = "ordinary_associate.rs"]
pub mod ordinary_associate;
