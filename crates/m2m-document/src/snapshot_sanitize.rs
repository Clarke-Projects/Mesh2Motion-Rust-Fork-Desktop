//! Shared control snapshot privacy projection. Browser observations remain
//! authoritative. The Rust domain copies only documented fields and redacts
//! observed local paths, never fabricating metrics or changing an enum to a
//! plausibly valid value. No native filesystem access or URI resolution.
use serde_json::{Map, Value};

pub const REDACTED: &str = "[redacted]";
pub const MAX_CONTROL_SNAPSHOT_INPUT: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidControlSnapshot;

type Res<T> = Result<T, InvalidControlSnapshot>;

/// Exact existing native asset-key rule, shared with the browser projection.
pub fn is_bundle_asset_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && !value.starts_with('/')
        && !value.starts_with('\\')
        && !value.contains('\\')
        && !value.contains(':')
        && !value.contains('\0')
        && value
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

fn boundary(c: u8) -> bool {
    c.is_ascii_whitespace()
        || matches!(
            c,
            b'"' | b'\'' | b'(' | b'[' | b'{' | b'=' | b':' | b'<' | b','
        )
}

/// First reproduce every existing path match, then conservatively cover local
/// path tokens in error strings (including other mount points and Windows
/// drive-slash/UNC spellings). Remote HTTP(S) URL tokens and relative bundle
/// keys are not local paths. Never consult the filesystem.
pub fn has_sensitive_path(value: &str) -> bool {
    let b = value.as_bytes();
    let lower = value.to_ascii_lowercase();
    let l = lower.as_bytes();
    if lower.starts_with("file:")
        || value.starts_with("//")
        || value.starts_with('/')
        || value.starts_with("\\\\")
        || value.contains("~/")
        || value.contains("~\\")
        || lower.contains("/home/")
        || lower.contains("/users/")
        || lower.contains("/root/")
        || lower.contains("c:\\users\\")
    {
        return true;
    }
    let mut i = 0;
    while i < b.len() {
        if i == 0 || boundary(b[i - 1]) {
            // Skip remote URL tokens for the new boundary scanner; the old
            // unconditional substring redactions above still apply exactly.
            if l[i..].starts_with(b"https://") || l[i..].starts_with(b"http://") {
                while i < b.len()
                    && !b[i].is_ascii_whitespace()
                    && !matches!(b[i], b'"' | b'\'' | b')' | b']' | b'}' | b'>')
                {
                    i += 1;
                }
                continue;
            }
            if l[i..].starts_with(b"file:") || b[i..].starts_with(b"\\\\") {
                return true;
            }
            if b[i] == b'/'
                && b.get(i + 1).is_some_and(|x| {
                    !x.is_ascii_whitespace() && !matches!(x, b')' | b']' | b'}' | b'"' | b'\'')
                })
            {
                return true;
            }
            if b[i].is_ascii_alphabetic()
                && b.get(i + 1) == Some(&b':')
                && b.get(i + 2).is_some_and(|x| matches!(x, b'/' | b'\\'))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}
pub fn redact_control_text(value: &str) -> &str {
    if has_sensitive_path(value) {
        REDACTED
    } else {
        value
    }
}

fn object(v: &Value) -> Res<&Map<String, Value>> {
    v.as_object().ok_or(InvalidControlSnapshot)
}
fn req<'a>(v: &'a Map<String, Value>, key: &str) -> Res<&'a Value> {
    v.get(key).ok_or(InvalidControlSnapshot)
}
fn text(v: &Value) -> Res<&str> {
    v.as_str().ok_or(InvalidControlSnapshot)
}
fn bool_value(v: &Value) -> Res<Value> {
    v.as_bool().map(Value::Bool).ok_or(InvalidControlSnapshot)
}
fn number(v: &Value) -> Res<Value> {
    if v.is_number() {
        Ok(v.clone())
    } else {
        Err(InvalidControlSnapshot)
    }
}
fn raw_string(v: &Value) -> Res<Value> {
    Ok(Value::String(text(v)?.to_owned()))
}
fn redacted(v: &Value) -> Res<Value> {
    Ok(Value::String(redact_control_text(text(v)?).to_owned()))
}
fn asset(v: &Value) -> Res<Value> {
    let s = text(v)?;
    Ok(Value::String(
        if is_bundle_asset_key(s) {
            redact_control_text(s)
        } else {
            REDACTED
        }
        .to_owned(),
    ))
}
const RIGS: &[&str] = &[
    "human", "fox", "bird", "dragon", "kaiju", "spider", "snake", "fish", "horse", "error", "none",
];
const PHASES: &[&str] = &[
    "uninitialized",
    "loading",
    "ready",
    "degraded",
    "fatal",
    "closed",
];
const PAGES: &[&str] = &[
    "explore",
    "new-animation",
    "create",
    "retarget",
    "remix",
    "preview-generator",
    "unknown",
];
const STEPS: &[&str] = &[
    "load-model",
    "load-skeleton",
    "edit-skeleton",
    "weight-skin",
    "animations-export",
    "export-to-file",
    "BindPose",
];
fn enum_text(v: &Value, allowed: &[&str]) -> Res<Value> {
    let x = text(v)?;
    if allowed.contains(&x) {
        Ok(v.clone())
    } else {
        Err(InvalidControlSnapshot)
    }
}
fn insert(
    m: &mut Map<String, Value>,
    v: &Map<String, Value>,
    key: &str,
    f: impl FnOnce(&Value) -> Res<Value>,
) -> Res<()> {
    m.insert(key.to_owned(), f(req(v, key)?)?);
    Ok(())
}
fn optional(
    m: &mut Map<String, Value>,
    v: &Map<String, Value>,
    key: &str,
    f: impl FnOnce(&Value) -> Res<Value>,
) -> Res<()> {
    if let Some(x) = v.get(key) {
        m.insert(key.to_owned(), f(x)?);
    }
    Ok(())
}
fn fields(v: &Value, numbers: &[&str], bools: &[&str]) -> Res<Map<String, Value>> {
    let old = object(v)?;
    let mut result = Map::new();
    for k in numbers {
        insert(&mut result, old, k, number)?;
    }
    for k in bools {
        insert(&mut result, old, k, bool_value)?;
    }
    Ok(result)
}
fn array(v: &Value, limit: usize, f: impl Fn(&Value) -> Res<Value>) -> Res<Value> {
    let a = v.as_array().ok_or(InvalidControlSnapshot)?;
    if a.len() > limit {
        return Err(InvalidControlSnapshot);
    }
    Ok(Value::Array(a.iter().map(f).collect::<Res<Vec<_>>>()?))
}

pub fn sanitize_control_snapshot(value: &Value) -> Res<Value> {
    let root = object(value)?;
    let meta = req(root, "meta")?;
    let mut m = fields(meta, &["sequence", "age_ms"], &[])?;
    insert(&mut m, object(meta)?, "schema_version", |v| {
        enum_text(v, &["1.0"])
    })?;
    insert(&mut m, object(meta)?, "captured_at", |v| {
        let s = text(v)?;
        if s.len() > 64 || has_sensitive_path(s) {
            return Err(InvalidControlSnapshot);
        }
        raw_string(v)
    })?;
    let app = req(root, "application")?;
    let a = object(app)?;
    let mut application = fields(app, &["uptime_ms"], &["diagnostics_enabled"])?;
    insert(&mut application, a, "phase", |v| enum_text(v, PHASES))?;
    insert(&mut application, a, "page", |v| enum_text(v, PAGES))?;
    for k in ["version", "build"] {
        insert(&mut application, a, k, redacted)?;
    }
    optional(&mut application, a, "last_error", redacted)?;
    optional(&mut application, a, "phase_inputs", |v| {
        let old = object(v)?;
        let mut p = fields(
            v,
            &[],
            &[
                "first_frame_rendered",
                "has_loaded_model",
                "engine_attached",
            ],
        )?;
        for k in ["active_meshes", "vertex_count"] {
            optional(&mut p, old, k, number)?;
        }
        Ok(Value::Object(p))
    })?;
    let render = req(root, "renderer")?;
    let r = object(render)?;
    let mut renderer = fields(render, &[], &["created", "context_lost"])?;
    insert(&mut renderer, r, "loop", |v| {
        Ok(Value::Object(fields(
            v,
            &["consecutive_failures"],
            &["active", "stopped"],
        )?))
    })?;
    insert(&mut renderer, r, "canvas", |v| {
        Ok(Value::Object(fields(v, &["width", "height"], &[])?))
    })?;
    optional(&mut renderer, r, "gl", |v| {
        let old = object(v)?;
        let mut gl = Map::new();
        for k in ["vendor", "renderer", "version"] {
            optional(&mut gl, old, k, redacted)?;
        }
        Ok(Value::Object(gl))
    })?;
    optional(&mut renderer, r, "last_error", redacted)?;
    let rigs = array(req(root, "rigs")?, 256, |v| {
        let old = object(v)?;
        let mut rig = Map::new();
        insert(&mut rig, old, "key", |v| enum_text(v, RIGS))?;
        insert(&mut rig, old, "display_name", redacted)?;
        for k in ["model_asset", "rig_asset"] {
            insert(&mut rig, old, k, asset)?;
        }
        insert(&mut rig, old, "animation_assets", |v| array(v, 4096, asset))?;
        Ok(Value::Object(rig))
    })?;
    let animations = array(req(root, "animations")?, 4096, |v| {
        let old = object(v)?;
        let mut anim = fields(v, &["index", "duration_s", "track_count"], &[])?;
        insert(&mut anim, old, "name", redacted)?;
        insert(&mut anim, old, "source_type", |v| {
            enum_text(v, &["default-library", "custom-import"])
        })?;
        insert(&mut anim, old, "tags", |v| array(v, 128, redacted))?;
        optional(&mut anim, old, "rig", |v| enum_text(v, RIGS))?;
        insert(&mut anim, old, "origin", |v| {
            enum_text(v, &["loaded", "manifest"])
        })?;
        Ok(Value::Object(anim))
    })?;
    let old = req(root, "scene")?;
    let r = object(old)?;
    let mut scene = fields(old, &["object_count"], &[])?;
    insert(&mut scene, r, "process_step", |v| enum_text(v, STEPS))?;
    insert(&mut scene, r, "model", |v| {
        Ok(Value::Object(fields(
            v,
            &["mesh_count", "vertex_count", "triangle_count"],
            &["loaded"],
        )?))
    })?;
    insert(&mut scene, r, "skeleton", |v| {
        let old = object(v)?;
        let mut s = fields(v, &["bone_count"], &["loaded"])?;
        insert(&mut s, old, "type", |v| enum_text(v, RIGS))?;
        optional(&mut s, old, "root_name", redacted)?;
        optional(&mut s, old, "truncated", bool_value)?;
        Ok(Value::Object(s))
    })?;
    insert(&mut scene, r, "animations", |v| {
        let old = object(v)?;
        let mut a = fields(v, &["loaded_count"], &[])?;
        optional(&mut a, old, "active_index", number)?;
        Ok(Value::Object(a))
    })?;
    insert(&mut scene, r, "camera", |v| {
        let mut camera = Map::new();
        let old = object(v)?;
        let position = req(old, "position")?;
        if position.as_array().is_none_or(|a| a.len() != 3) {
            return Err(InvalidControlSnapshot);
        }
        insert(&mut camera, old, "position", |v| array(v, 3, number))?;
        Ok(Value::Object(camera))
    })?;
    Ok(
        serde_json::json!({"meta":m,"application":application,"renderer":renderer,"rigs":rigs,"animations":animations,"scene":scene}),
    )
}
