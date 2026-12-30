//! Independent classifier reference table and ordered boundary truth table.
//! No production Rust skin solver is imported; source-bound expected bytes are
//! the old Three/TypeScript oracle, not recalculated by the implementation under test.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/bone-classifier-oracle.tsv";
const INPUT: &str = "crates/m2m-document/tests/fixtures/rig-identity-oracle.json";
const EXTREMITY: &[&str] = &[
    "hand", "foot", "feet", "toe", "ball", "thumb", "index", "middle", "ring", "pinky", "finger",
    "teeth", "eye", "tongue", "wing", "feather", "leaf", "ear", "horn",
];
const LIMB: &[&str] = &[
    "arm", "upperarm", "lowerarm", "forearm", "elbow", "wrist", "nose", "shoulder", "clavicle",
    "ankle", "fin", "head", "chin", "jaw", "mouth", "thigh", "calf", "shin", "knee", "leg",
    "upleg", "lowleg", "neck", "humerus",
];
const TORSO: &[&str] = &[
    "spine", "chest", "hips", "pelvis", "torso", "abdomen", "body", "tail", "stomach", "collar",
    "scapula", "ribcage",
];
// Ordered boundary truth table: torso, limb, extremity, root, other.
// Bit 0 = limb; bit 1 = both extremity; bit 2 = torso without extremity.
const BOUNDARY: [[u8; 5]; 5] = [
    [4, 5, 0, 4, 4],
    [5, 1, 1, 1, 1],
    [0, 1, 2, 0, 0],
    [4, 1, 0, 0, 0],
    [4, 1, 0, 0, 0],
];
const CATEGORY: [&str; 5] = ["torso", "limb", "extremity", "root", "other"];
const LABELS: [&str; 28] = [
    "root",
    "hips",
    "SPINE",
    "Neck",
    "WingTail",
    "forearm_hand",
    "fin",
    "finger",
    "leaf",
    "ear",
    "upperleg",
    "Foot",
    "BODY",
    "custom",
    "HÉAD",
    "İndex",
    "Knee",
    "尾",
    "",
    "unknown",
    "unknown_2",
    "collar",
    "ball",
    "tail",
    "thigh",
    "👋 hand",
    "HeadTop_End",
    "pelvis",
];
#[derive(Deserialize)]
struct Bone {
    name: String,
    parent: Option<usize>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    bones: Vec<Bone>,
}
#[derive(Deserialize)]
struct Input {
    cases: Vec<Case>,
}
fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn classify(b: &Bone) -> usize {
    let lower = b.name.to_lowercase();
    for (rules, index) in [(EXTREMITY, 2), (LIMB, 1), (TORSO, 0)] {
        if rules.iter().any(|key| lower.contains(key)) {
            return index;
        }
    }
    if b.parent.is_none() {
        3
    } else {
        4
    }
}
fn emit(out: &mut String, label: &str, bones: &[Bone]) -> io::Result<()> {
    let n = bones.len();
    if label.contains(['\n', '\t'])
        || bones
            .iter()
            .any(|b| b.name.contains(['\n', '\t']) || b.parent.is_some_and(|p| p >= n))
    {
        return Err(io::Error::other("Invalid historical bone record"));
    }
    out.push_str(&format!("G\t{label}\t{n}\n"));
    let mut cats = Vec::new();
    for b in bones {
        let c = classify(b);
        cats.push(c);
        out.push_str(&format!(
            "B\t{}\t{}\t{}\n",
            b.name,
            u8::from(b.parent.is_some()),
            CATEGORY[c]
        ));
    }
    cats.push(4);
    for &a in &cats {
        out.push_str("P\t");
        for &b in &cats {
            out.push(char::from(b'0' + BOUNDARY[a][b]));
        }
        out.push('\n');
    }
    Ok(())
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let output = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err(io::Error::other(
            "usage: m2m-skin-reference [repo-root [new-output-file]]",
        ));
    }
    let input = fs::read(repo.join(INPUT))?;
    let source = m2m_skin_reference::historical_classifier_bytes(&repo)?;
    let expected = fs::read_to_string(repo.join(FIXTURE))?;
    let mut generated = format!("V\t1\t187\t{}\t{}\n", sha(&source), sha(&input));
    if expected.lines().next() != generated.trim_end().lines().next() {
        return Err(io::Error::other(
            "Historical classifier source/input identity differs; requalification required",
        ));
    }
    let data: Input = serde_json::from_slice(&input).map_err(io::Error::other)?;
    let mut cases = 0;
    let mut bones = 0;
    for c in data.cases.iter().filter(|v| v.name.starts_with("native-")) {
        emit(&mut generated, &c.name, &c.bones)?;
        cases += 1;
        bones += c.bones.len();
    }
    let synthetic: Vec<_> = LABELS
        .iter()
        .enumerate()
        .map(|(i, name)| Bone {
            name: (*name).to_owned(),
            parent: if i % 2 == 0 { None } else { Some(0) },
        })
        .collect();
    emit(&mut generated, "anatomical-precedence", &synthetic)?;
    emit(&mut generated, "empty", &[])?;
    if generated != expected {
        let offset = generated
            .bytes()
            .zip(expected.bytes())
            .position(|(a, b)| a != b)
            .unwrap_or(generated.len().min(expected.len()));
        return Err(io::Error::other(format!(
            "Original frozen classifier differs at byte {offset}"
        )));
    }
    if let Some(path) = output {
        let mut writer = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        writer.write_all(generated.as_bytes())?;
    }
    println!("{cases} native classifier groups, {bones} real bones + {} synthetic names, all ordered masks exact",synthetic.len());
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_and_root() {
        let b = |name: &str, parent| Bone {
            name: name.into(),
            parent,
        };
        assert_eq!(classify(&b("WingTail", None)), 2);
        assert_eq!(classify(&b("neck", None)), 1);
        assert_eq!(classify(&b("hips", None)), 0);
        assert_eq!(classify(&b("unknown", None)), 3);
        assert_eq!(classify(&b("unknown", Some(0))), 4);
        assert_eq!(classify(&b("Knee", None)), 1);
        assert_eq!(BOUNDARY[0][1], 5);
        assert_eq!(BOUNDARY[2][2], 2);
        assert_eq!(BOUNDARY[0][2], 0);
    }
}
