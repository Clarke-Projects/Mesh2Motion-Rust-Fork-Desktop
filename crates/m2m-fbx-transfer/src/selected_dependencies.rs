//! Pure bounded explicit dependency matching. Authored FBX filename strings
//! are metadata, never filesystem paths. The only possible output bytes are
//! bytes already selected and supplied by the user. Image format/decode checks
//! remain the separate contained-texture projection's authority.
use std::collections::BTreeMap;
const MAX_COUNT: usize = 4096;
const MAX_TOTAL: usize = 8 * 1024 * 1024;
const MAX_NAME: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyError {
    ResourceLimit,
    InvalidSelectedName,
    DuplicateSelectedName,
    InvalidAuthoredReference,
    ConflictingAuthoredNames,
    Missing,
    Ambiguous,
}
#[derive(Debug)]
pub struct SelectedImage {
    /// Explicit logical name, relative to user-selected bundle or basename.
    pub name: String,
    pub bytes: Vec<u8>,
}
#[derive(Debug)]
pub struct SelectedDependencies {
    by_name: BTreeMap<String, Vec<u8>>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct SelectedMatch<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
    pub exact_relative_match: bool,
}
fn valid_text(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_NAME && !s.chars().any(|c| c.is_control())
}
fn safe_relative(s: &str) -> Option<String> {
    if !valid_text(s) {
        return None;
    }
    let path = s.replace('\\', "/");
    if path.starts_with('/')
        || path.contains(':')
        || path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return None;
    }
    Some(path)
}
fn authored_basename(s: &str) -> Result<Option<&str>, DependencyError> {
    if s.is_empty() {
        return Ok(None);
    }
    if !valid_text(s) || s.contains("://") {
        return Err(DependencyError::InvalidAuthoredReference);
    }
    let leaf = s
        .rsplit(['/', '\\'])
        .next()
        .ok_or(DependencyError::InvalidAuthoredReference)?;
    if !valid_text(leaf) || leaf == "." || leaf == ".." || leaf.contains(':') {
        return Err(DependencyError::InvalidAuthoredReference);
    }
    Ok(Some(leaf))
}
impl SelectedDependencies {
    pub fn new(images: Vec<SelectedImage>) -> Result<Self, DependencyError> {
        if images.len() > MAX_COUNT {
            return Err(DependencyError::ResourceLimit);
        }
        let mut total = 0usize;
        let mut by_name = BTreeMap::new();
        for row in images {
            let name = safe_relative(&row.name).ok_or(DependencyError::InvalidSelectedName)?;
            if row.bytes.is_empty() {
                return Err(DependencyError::ResourceLimit);
            }
            total = total
                .checked_add(row.bytes.len())
                .filter(|n| *n <= MAX_TOTAL)
                .ok_or(DependencyError::ResourceLimit)?;
            if by_name.insert(name, row.bytes).is_some() {
                return Err(DependencyError::DuplicateSelectedName);
            }
        }
        Ok(Self { by_name })
    }
    pub fn resolve(
        &self,
        relative_filename: &str,
        filename: &str,
    ) -> Result<SelectedMatch<'_>, DependencyError> {
        let relative = authored_basename(relative_filename)?;
        let absolute = authored_basename(filename)?;
        if matches!((relative,absolute),(Some(a),Some(b)) if a!=b) {
            return Err(DependencyError::ConflictingAuthoredNames);
        }
        let leaf = relative
            .or(absolute)
            .ok_or(DependencyError::InvalidAuthoredReference)?;
        // A selected exact relative logical path wins. Otherwise only an
        // exact, uniquely selected basename is admitted; case never guessed.
        let logical = if relative.is_some() {
            relative_filename
        } else {
            filename
        };
        if let Some((name, bytes)) =
            safe_relative(logical).and_then(|key| self.by_name.get_key_value(&key))
        {
            return Ok(SelectedMatch {
                name,
                bytes,
                exact_relative_match: true,
            });
        }
        let mut found = self
            .by_name
            .iter()
            .filter(|(k, _)| k.rsplit('/').next() == Some(leaf));
        let (name, bytes) = found.next().ok_or(DependencyError::Missing)?;
        if found.next().is_some() {
            return Err(DependencyError::Ambiguous);
        }
        Ok(SelectedMatch {
            name,
            bytes,
            exact_relative_match: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image(name: &str, value: u8) -> SelectedImage {
        SelectedImage {
            name: name.into(),
            bytes: vec![value],
        }
    }
    #[test]
    fn authored_windows_and_unix_paths_only_match_user_selected_bytes() {
        let deps =
            SelectedDependencies::new(vec![image("brick.png", 7), image("roof.jpg", 8)]).unwrap();
        let m = deps
            .resolve("textures\\brick.png", "C:\\private\\artist\\brick.png")
            .unwrap();
        assert_eq!(m.name, "brick.png");
        assert_eq!(m.bytes, &[7]);
        assert!(!m.exact_relative_match);
        assert_eq!(
            deps.resolve("../textures/roof.jpg", "/home/artist/roof.jpg")
                .unwrap()
                .bytes,
            &[8]
        );
        assert_eq!(
            deps.resolve("missing.png", "/etc/missing.png"),
            Err(DependencyError::Missing)
        );
    }
    #[test]
    fn exact_relative_identity_and_otherwise_ambiguous_basename() {
        let deps =
            SelectedDependencies::new(vec![image("a/brick.png", 1), image("b/brick.png", 2)])
                .unwrap();
        assert_eq!(
            deps.resolve("b\\brick.png", "C:\\artist\\brick.png")
                .unwrap(),
            SelectedMatch {
                name: "b/brick.png",
                bytes: &[2],
                exact_relative_match: true
            }
        );
        assert_eq!(
            deps.resolve("brick.png", ""),
            Err(DependencyError::Ambiguous)
        );
        assert_eq!(deps.resolve("Brick.png", ""), Err(DependencyError::Missing));
    }
    #[test]
    fn reject_untrusted_selected_paths_duplicates_and_empty_payload() {
        for n in [
            "",
            "/tmp/x.png",
            "C:/x.png",
            "a/../x.png",
            "a//x.png",
            "a/./x.png",
            "a\0x.png",
        ] {
            assert_eq!(
                SelectedDependencies::new(vec![image(n, 1)]).unwrap_err(),
                DependencyError::InvalidSelectedName
            );
        }
        assert_eq!(
            SelectedDependencies::new(vec![image("a\\x.png", 1), image("a/x.png", 2)]).unwrap_err(),
            DependencyError::DuplicateSelectedName
        );
        assert_eq!(
            SelectedDependencies::new(vec![SelectedImage {
                name: "x.png".into(),
                bytes: vec![]
            }])
            .unwrap_err(),
            DependencyError::ResourceLimit
        );
    }
    #[test]
    fn authored_conflicts_urls_and_controls_fail_without_io() {
        let deps = SelectedDependencies::new(vec![image("x.png", 1)]).unwrap();
        assert_eq!(
            deps.resolve("x.png", "y.png"),
            Err(DependencyError::ConflictingAuthoredNames)
        );
        for n in [
            "https://example.invalid/x.png",
            "x.png\0",
            "../",
            "../.",
            "x.png\n",
        ] {
            assert_eq!(
                deps.resolve(n, ""),
                Err(DependencyError::InvalidAuthoredReference)
            );
        }
    }
    #[test]
    fn cumulative_selected_bytes_budget() {
        let deps = SelectedDependencies::new(vec![
            SelectedImage {
                name: "x.png".into(),
                bytes: vec![0; MAX_TOTAL],
            },
            image("y.png", 0),
        ]);
        assert_eq!(deps.unwrap_err(), DependencyError::ResourceLimit);
    }
}
