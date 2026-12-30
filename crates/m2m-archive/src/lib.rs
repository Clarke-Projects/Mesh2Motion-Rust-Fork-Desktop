//! Bounded, lazy ZIP model envelope. No filesystem extraction, no model parsing.
//! Raw ordinary single-disk directory preflight is the allocation/provenance gate;
//! zip-rs independently checks directory metadata; one bounded payload decoder
//! validates exact compressed consumption and CRC. No desktop wiring yet.
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{Decompress, FlushDecompress, Status};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
};
use zip::ZipArchive;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub archive_bytes: usize,
    pub directory_bytes: usize,
    pub entries: usize,
    pub name_bytes: usize,
    pub entry_bytes: u64,
    pub total_bytes: u64,
    pub inline_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            archive_bytes: 128 * 1024 * 1024,
            directory_bytes: 8 * 1024 * 1024,
            entries: 4096,
            name_bytes: 1024,
            entry_bytes: 64 * 1024 * 1024,
            total_bytes: 256 * 1024 * 1024,
            inline_bytes: 16 * 1024 * 1024,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Malformed(&'static str),
    Limit(&'static str),
    Unsupported(&'static str),
    UnsafePath(String),
    DuplicatePath(String),
    AmbiguousModels(Vec<String>),
    MissingModel,
    MissingResource(String),
    AmbiguousResource(String),
    Decode(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Gltf,
    Dae,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub path: String,
    pub format: Format,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    ExactOnly,
    UniqueLegacyAlias,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    Member(String),
    Inline { mime: String, bytes: Vec<u8> },
}
#[derive(Debug, Clone)]
struct Member {
    path: String,
    directory: bool,
    compressed: u64,
    size: u64,
    crc: u32,
    method: u16,
    flags: u16,
    local: usize,
    index: usize,
}

fn u16_at(b: &[u8], p: usize) -> Result<u16, Error> {
    Ok(u16::from_le_bytes(
        b.get(
            p..p.checked_add(2)
                .ok_or(Error::Malformed("offset overflow"))?,
        )
        .ok_or(Error::Malformed("truncated u16"))?
        .try_into()
        .map_err(|_| Error::Malformed("u16"))?,
    ))
}
fn u32_at(b: &[u8], p: usize) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(
        b.get(
            p..p.checked_add(4)
                .ok_or(Error::Malformed("offset overflow"))?,
        )
        .ok_or(Error::Malformed("truncated u32"))?
        .try_into()
        .map_err(|_| Error::Malformed("u32"))?,
    ))
}
fn add(a: usize, b: usize) -> Result<usize, Error> {
    a.checked_add(b).ok_or(Error::Malformed("offset overflow"))
}
fn signature(b: &[u8], p: usize, s: &[u8]) -> bool {
    p.checked_add(s.len()).and_then(|e| b.get(p..e)) == Some(s)
}
fn checked_path(raw: &[u8], limit: usize) -> Result<(String, bool), Error> {
    if raw.is_empty() || raw.len() > limit {
        return Err(Error::Limit("entry name bytes"));
    }
    let full = std::str::from_utf8(raw).map_err(|_| Error::Unsupported("non-UTF8 member name"))?;
    let dir = full.ends_with('/');
    let path = if dir { &full[..full.len() - 1] } else { full };
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.chars().any(char::is_control)
        || path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(Error::UnsafePath(full.to_owned()));
    }
    Ok((path.to_owned(), dir))
}
fn reject_zip64_extra(extra: &[u8]) -> Result<(), Error> {
    let mut p = 0;
    while p < extra.len() {
        let tag = u16_at(extra, p)?;
        let n = u16_at(extra, add(p, 2)?)? as usize;
        p = add(add(p, 4)?, n)?;
        if p > extra.len() {
            return Err(Error::Malformed("extra extent"));
        }
        if tag == 1 {
            return Err(Error::Unsupported("ZIP64"));
        }
    }
    Ok(())
}
fn preflight(bytes: &[u8], limits: Limits) -> Result<Vec<Member>, Error> {
    if bytes.len() > limits.archive_bytes {
        return Err(Error::Limit("compressed archive bytes"));
    }
    if bytes.len() < 22 {
        return Err(Error::Malformed("EOCD missing"));
    }
    let lo = bytes.len().saturating_sub(65557);
    let mut matches = (lo..=bytes.len() - 22).rev().filter(|&p| {
        signature(bytes, p, b"PK\x05\x06")
            && u16_at(bytes, p + 20)
                .ok()
                .is_some_and(|n| p + 22 + n as usize == bytes.len())
    });
    let end = matches.next().ok_or(Error::Malformed("EOCD missing"))?;
    if matches.next().is_some() {
        return Err(Error::Malformed("ambiguous EOCD"));
    }
    if u16_at(bytes, end + 4)? != 0 || u16_at(bytes, end + 6)? != 0 {
        return Err(Error::Unsupported("multi-disk ZIP"));
    }
    let count = u16_at(bytes, end + 10)?;
    if count == u16::MAX {
        return Err(Error::Unsupported("ZIP64"));
    }
    if u16_at(bytes, end + 8)? != count {
        return Err(Error::Malformed("directory count mismatch"));
    }
    let n = count as usize;
    if n > limits.entries {
        return Err(Error::Limit("directory entries"));
    }
    let len = u32_at(bytes, end + 12)?;
    let start = u32_at(bytes, end + 16)?;
    if len == u32::MAX || start == u32::MAX {
        return Err(Error::Unsupported("ZIP64"));
    }
    let start = start as usize;
    let len = len as usize;
    if len > limits.directory_bytes {
        return Err(Error::Limit("central directory bytes"));
    }
    if add(start, len)? != end {
        return Err(Error::Malformed("central extent"));
    }
    let mut at = start;
    let mut total = 0u64;
    let mut out = Vec::new();
    out.try_reserve_exact(n)
        .map_err(|_| Error::Limit("manifest allocation"))?;
    let mut seen = BTreeMap::new();
    for index in 0..n {
        if add(at, 46)? > end || !signature(bytes, at, b"PK\x01\x02") {
            return Err(Error::Malformed("central record"));
        }
        let origin = bytes[at + 5];
        let flags = u16_at(bytes, at + 8)?;
        let method = u16_at(bytes, at + 10)?;
        if flags & !0x080e != 0 {
            return Err(Error::Unsupported("encrypted or unsupported ZIP flags"));
        }
        if method != 0 && method != 8 {
            return Err(Error::Unsupported("compression method"));
        }
        let crc = u32_at(bytes, at + 16)?;
        let c = u32_at(bytes, at + 20)?;
        let u = u32_at(bytes, at + 24)?;
        let local = u32_at(bytes, at + 42)?;
        if c == u32::MAX || u == u32::MAX || local == u32::MAX {
            return Err(Error::Unsupported("ZIP64"));
        }
        if u16_at(bytes, at + 34)? != 0 {
            return Err(Error::Unsupported("multi-disk member"));
        }
        let name_len = u16_at(bytes, at + 28)? as usize;
        let extra_len = u16_at(bytes, at + 30)? as usize;
        let comment = u16_at(bytes, at + 32)? as usize;
        let name_start = at + 46;
        let name_end = add(name_start, name_len)?;
        let extra_end = add(name_end, extra_len)?;
        let record_end = add(extra_end, comment)?;
        if record_end > end {
            return Err(Error::Malformed("central member extent"));
        }
        let (path, directory) = checked_path(&bytes[name_start..name_end], limits.name_bytes)?;
        reject_zip64_extra(&bytes[name_end..extra_end])?;
        if seen.insert(path.clone(), directory).is_some() {
            return Err(Error::DuplicatePath(path));
        }
        let attr = u32_at(bytes, at + 38)?;
        if origin == 3 || origin == 19 {
            let kind = (attr >> 16) & 0o170000;
            if kind != 0 && kind != if directory { 0o040000 } else { 0o100000 } {
                return Err(Error::Unsupported("non-regular archive member"));
            }
        }
        if attr & 0x10 != 0 && !directory {
            return Err(Error::Malformed("directory name/attribute mismatch"));
        }
        if directory && (u != 0 || c > 16 || crc != 0) {
            return Err(Error::Malformed("directory payload"));
        }
        if method == 0 && u != c {
            return Err(Error::Malformed("stored size mismatch"));
        }
        if u as u64 > limits.entry_bytes {
            return Err(Error::Limit("declared entry bytes"));
        }
        total = total
            .checked_add(u as u64)
            .ok_or(Error::Limit("declared total bytes"))?;
        if total > limits.total_bytes {
            return Err(Error::Limit("declared total bytes"));
        }
        out.push(Member {
            path,
            directory,
            compressed: c as u64,
            size: u as u64,
            crc,
            method,
            flags,
            local: local as usize,
            index,
        });
        at = record_end;
    }
    if at != end {
        return Err(Error::Malformed("extra central records"));
    }
    // File-as-directory conflict, including a parent listed after its child.
    for p in seen.keys() {
        for (i, _) in p.match_indices('/') {
            if seen.get(&p[..i]) == Some(&false) {
                return Err(Error::UnsafePath(p.clone()));
            }
        }
    }
    let mut ordered: Vec<_> = out.iter().collect();
    ordered.sort_by_key(|e| e.local);
    let mut expected = 0;
    for member in ordered {
        let p = member.local;
        if p != expected || add(p, 30)? > start || !signature(bytes, p, b"PK\x03\x04") {
            return Err(Error::Malformed("local record order/extent"));
        }
        if u16_at(bytes, p + 6)? != member.flags || u16_at(bytes, p + 8)? != member.method {
            return Err(Error::Malformed("local flags/method"));
        }
        let name_len = u16_at(bytes, p + 26)? as usize;
        let extra_len = u16_at(bytes, p + 28)? as usize;
        let name_end = add(p + 30, name_len)?;
        let data_start = add(name_end, extra_len)?;
        if data_start > start {
            return Err(Error::Malformed("local header extent"));
        }
        let (name, dir) = checked_path(&bytes[p + 30..name_end], limits.name_bytes)?;
        if name != member.path || dir != member.directory {
            return Err(Error::Malformed("local/central name mismatch"));
        }
        reject_zip64_extra(&bytes[name_end..data_start])?;
        let data_end = add(data_start, member.compressed as usize)?;
        if data_end > start {
            return Err(Error::Malformed("compressed payload extent"));
        }
        let local_crc = u32_at(bytes, p + 14)?;
        let local_c = u32_at(bytes, p + 18)?;
        let local_u = u32_at(bytes, p + 22)?;
        if member.flags & 8 == 0 {
            if local_crc != member.crc
                || local_c as u64 != member.compressed
                || local_u as u64 != member.size
            {
                return Err(Error::Malformed("local/central sizes or CRC"));
            }
            expected = data_end;
        } else {
            if (local_crc != 0 && local_crc != member.crc)
                || (local_c != 0 && local_c as u64 != member.compressed)
                || (local_u != 0 && local_u as u64 != member.size)
            {
                return Err(Error::Malformed("local descriptor fields"));
            }
            let q = if signature(bytes, data_end, b"PK\x07\x08") {
                add(data_end, 4)?
            } else {
                data_end
            };
            let stop = add(q, 12)?;
            if stop > start
                || u32_at(bytes, q)? != member.crc
                || u32_at(bytes, q + 4)? as u64 != member.compressed
                || u32_at(bytes, q + 8)? as u64 != member.size
            {
                return Err(Error::Malformed("data descriptor mismatch"));
            }
            expected = stop;
        }
    }
    if expected != start {
        return Err(Error::Malformed("unindexed local bytes"));
    }
    Ok(out)
}

// zip-rs read() accepts trailing bytes after a valid DEFLATE stream. Keep
// metadata validation there, but use one exact bounded payload decoder here.
fn decode_member(bytes: &[u8], member: &Member) -> Result<Vec<u8>, Error> {
    let p = member.local;
    let data_start = add(
        add(add(p, 30)?, u16_at(bytes, p + 26)? as usize)?,
        u16_at(bytes, p + 28)? as usize,
    )?;
    let compressed_size =
        usize::try_from(member.compressed).map_err(|_| Error::Limit("compressed entry extent"))?;
    let data_end = add(data_start, compressed_size)?;
    let input = bytes
        .get(data_start..data_end)
        .ok_or(Error::Malformed("compressed entry extent"))?;
    let size = usize::try_from(member.size).map_err(|_| Error::Limit("entry allocation"))?;
    let mut output = Vec::new();
    if member.method == 0 {
        if input.len() != size {
            return Err(Error::Malformed("stored entry extent"));
        }
        output
            .try_reserve_exact(size)
            .map_err(|_| Error::Limit("entry allocation"))?;
        output.extend_from_slice(input);
    } else {
        let capacity = size
            .checked_add(1)
            .ok_or(Error::Limit("entry allocation"))?;
        output
            .try_reserve_exact(capacity)
            .map_err(|_| Error::Limit("entry allocation"))?;
        output.resize(capacity, 0);
        let mut decoder = Decompress::new(false);
        let status = decoder
            .decompress(input, &mut output, FlushDecompress::Finish)
            .map_err(|e| Error::Decode(e.to_string()))?;
        if status != Status::StreamEnd
            || decoder.total_in() != member.compressed
            || decoder.total_out() != member.size
        {
            return Err(Error::Malformed("deflate stream/decoded extent"));
        }
        output.truncate(size);
    }
    if crc32fast::hash(&output) != member.crc {
        return Err(Error::Decode("invalid CRC32".into()));
    }
    Ok(output)
}

fn percent_segment(value: &str) -> Result<String, Error> {
    let mut out = Vec::with_capacity(value.len());
    let b = value.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let pair = b.get(i + 1..i + 3).ok_or(Error::Malformed("URI escape"))?;
            let hex = |c: u8| match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            };
            out.push(
                hex(pair[0])
                    .zip(hex(pair[1]))
                    .map(|(a, b)| a * 16 + b)
                    .ok_or(Error::Malformed("URI escape"))?,
            );
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).map_err(|_| Error::Malformed("URI UTF8"))?;
    if s.contains('/') || s.contains('\\') || s.contains(':') || s.chars().any(char::is_control) {
        return Err(Error::UnsafePath(value.to_owned()));
    }
    Ok(s)
}
fn format(p: &str) -> Option<Format> {
    let ext = p.rsplit_once('.')?.1;
    if ext.eq_ignore_ascii_case("gltf") {
        Some(Format::Gltf)
    } else if ext.eq_ignore_ascii_case("dae") {
        Some(Format::Dae)
    } else {
        None
    }
}
fn alias_keys(path: &str) -> BTreeSet<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut set = BTreeSet::from([name.to_owned(), name.to_lowercase()]);
    if let Ok(decoded) = percent_segment(name) {
        set.insert(decoded.to_lowercase());
        set.insert(decoded);
    }
    set
}

pub struct Archive<'a> {
    bytes: &'a [u8],
    members: BTreeMap<String, Member>,
    aliases: BTreeMap<String, BTreeSet<String>>,
    limits: Limits,
    read_bytes: u64,
    cache: BTreeMap<String, Vec<u8>>,
}
impl<'a> Archive<'a> {
    pub fn open(bytes: &'a [u8], limits: Limits) -> Result<Self, Error> {
        let entries = preflight(bytes, limits)?;
        let mut zip =
            ZipArchive::new(Cursor::new(bytes)).map_err(|e| Error::Decode(e.to_string()))?;
        if zip.len() != entries.len() || zip.has_duplicate_names() || zip.offset() != 0 {
            return Err(Error::Malformed("zip-rs central identity mismatch"));
        }
        zip.validate_header_consistency()
            .map_err(|e| Error::Decode(e.to_string()))?;
        let mut members = BTreeMap::new();
        let mut aliases: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for entry in entries {
            let f = zip
                .by_index_data(entry.index)
                .map_err(|e| Error::Decode(e.to_string()))?;
            let path = if entry.directory {
                format!("{}/", entry.path)
            } else {
                entry.path.clone()
            };
            if f.name_raw() != path.as_bytes()
                || f.name().map_err(|e| Error::Decode(e.to_string()))?.as_ref() != path
                || f.size() != entry.size
                || f.compressed_size() != entry.compressed
                || f.crc32() != entry.crc
                || f.is_dir() != entry.directory
                || f.is_symlink()
                || f.encrypted()
            {
                return Err(Error::Malformed("zip-rs member identity mismatch"));
            }
            if entry.directory && !decode_member(bytes, &entry)?.is_empty() {
                return Err(Error::Malformed("directory decoded data"));
            }
            if !entry.directory {
                for alias in alias_keys(&entry.path) {
                    aliases.entry(alias).or_default().insert(entry.path.clone());
                }
            }
            members.insert(entry.path.clone(), entry);
        }
        Ok(Self {
            bytes,
            members,
            aliases,
            limits,
            read_bytes: 0,
            cache: BTreeMap::new(),
        })
    }
    pub fn models(&self) -> Vec<Model> {
        self.members
            .values()
            .filter(|m| !m.directory)
            .filter_map(|m| {
                format(&m.path).map(|format| Model {
                    path: m.path.clone(),
                    format,
                })
            })
            .collect()
    }
    pub fn select(&self, requested: Option<&str>) -> Result<Model, Error> {
        let models = self.models();
        if let Some(path) = requested {
            return models
                .into_iter()
                .find(|m| m.path == path)
                .ok_or(Error::MissingModel);
        }
        let priority = if models.iter().any(|m| m.format == Format::Gltf) {
            Format::Gltf
        } else {
            Format::Dae
        };
        let mut candidates: Vec<_> = models
            .into_iter()
            .filter(|m| m.format == priority)
            .collect();
        match candidates.len() {
            0 => Err(Error::MissingModel),
            1 => Ok(candidates.remove(0)),
            _ => Err(Error::AmbiguousModels(
                candidates.into_iter().map(|m| m.path).collect(),
            )),
        }
    }
    pub fn resolve(&mut self, model: &Model, uri: &str, policy: Lookup) -> Result<Resource, Error> {
        if !self
            .members
            .get(&model.path)
            .is_some_and(|e| !e.directory && format(&e.path) == Some(model.format))
        {
            return Err(Error::MissingModel);
        }
        if uri
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
        {
            let max_encoded = (self.limits.inline_bytes.saturating_add(2) / 3)
                .saturating_mul(4)
                .saturating_add(128);
            if uri.len() > max_encoded {
                return Err(Error::Limit("inline bytes"));
            }
            let (meta, data) = uri[5..]
                .split_once(',')
                .ok_or(Error::Malformed("inline URI"))?;
            let (mime, encoding) = meta
                .split_once(';')
                .ok_or(Error::Unsupported("inline encoding"))?;
            let mime = mime.to_ascii_lowercase();
            if !matches!(
                mime.as_str(),
                "application/octet-stream"
                    | "application/gltf-buffer"
                    | "image/png"
                    | "image/jpeg"
                    | "image/webp"
                    | "image/avif"
            ) || !encoding.eq_ignore_ascii_case("base64")
            {
                return Err(Error::Unsupported("inline media/encoding"));
            }
            if data.len() % 4 != 0 {
                return Err(Error::Malformed("inline base64"));
            }
            let padding = if data.ends_with("==") {
                2
            } else if data.ends_with('=') {
                1
            } else {
                0
            };
            let estimate = (data.len() / 4)
                .checked_mul(3)
                .and_then(|n| n.checked_sub(padding))
                .ok_or(Error::Malformed("inline base64"))?;
            if estimate > self.limits.inline_bytes {
                return Err(Error::Limit("inline bytes"));
            }
            if self
                .read_bytes
                .checked_add(estimate as u64)
                .is_none_or(|n| n > self.limits.total_bytes)
            {
                return Err(Error::Limit("decoded total bytes"));
            }
            let bytes = STANDARD
                .decode(data)
                .map_err(|_| Error::Malformed("inline base64"))?;
            if bytes.len() > self.limits.inline_bytes {
                return Err(Error::Limit("inline bytes"));
            }
            self.charge(bytes.len() as u64)?;
            return Ok(Resource::Inline { mime, bytes });
        }
        if uri.len() > self.limits.name_bytes.saturating_mul(3) {
            return Err(Error::Limit("URI bytes"));
        }
        let clean = uri.split(['?', '#']).next().unwrap_or(uri);
        if clean.is_empty() || clean.starts_with('/') || clean.starts_with('\\') {
            return Err(Error::UnsafePath(uri.to_owned()));
        }
        let mut parts: Vec<String> = model.path.split('/').map(str::to_owned).collect();
        parts.pop();
        let final_segment = percent_segment(clean.rsplit('/').next().unwrap_or(clean))?;
        if final_segment.is_empty() || final_segment == "." || final_segment == ".." {
            return Err(Error::UnsafePath(uri.to_owned()));
        }
        for part in clean.split('/') {
            let d = percent_segment(part)?;
            if d == ".." {
                if parts.pop().is_none() {
                    return Err(Error::UnsafePath(uri.to_owned()));
                }
            } else if !d.is_empty() && d != "." {
                parts.push(d.clone());
            }
        }
        let path = parts.join("/");
        if self.members.get(&path).is_some_and(|e| !e.directory) {
            return Ok(Resource::Member(path));
        }
        if policy == Lookup::UniqueLegacyAlias {
            {
                let mut choices = BTreeSet::new();
                let raw = clean.rsplit('/').next().unwrap_or(clean);
                for key in BTreeSet::from([
                    raw.to_owned(),
                    raw.to_lowercase(),
                    final_segment.clone(),
                    final_segment.to_lowercase(),
                ]) {
                    if let Some(matches) = self.aliases.get(&key) {
                        choices.extend(matches.iter().cloned());
                    }
                }
                if choices.len() > 1 {
                    return Err(Error::AmbiguousResource(uri.to_owned()));
                }
                if let Some(key) = choices.into_iter().next() {
                    return Ok(Resource::Member(key));
                }
            }
        }
        Err(Error::MissingResource(uri.to_owned()))
    }
    fn charge(&mut self, len: u64) -> Result<(), Error> {
        let next = self
            .read_bytes
            .checked_add(len)
            .ok_or(Error::Limit("decoded total bytes"))?;
        if next > self.limits.total_bytes {
            return Err(Error::Limit("decoded total bytes"));
        }
        self.read_bytes = next;
        Ok(())
    }
    pub fn read(&mut self, path: &str) -> Result<&[u8], Error> {
        if !self.cache.contains_key(path) {
            let m = self
                .members
                .get(path)
                .filter(|m| !m.directory)
                .ok_or_else(|| Error::MissingResource(path.to_owned()))?;
            let size = m.size;
            let next = self
                .read_bytes
                .checked_add(size)
                .ok_or(Error::Limit("decoded total bytes"))?;
            if next > self.limits.total_bytes {
                return Err(Error::Limit("decoded total bytes"));
            }
            let out = decode_member(self.bytes, m)?;
            self.charge(size)?;
            self.cache.insert(path.to_owned(), out);
        }
        self.cache
            .get(path)
            .map(Vec::as_slice)
            .ok_or(Error::Malformed("cache invariant"))
    }
    pub fn decoded_bytes(&self) -> u64 {
        self.read_bytes
    }
}
