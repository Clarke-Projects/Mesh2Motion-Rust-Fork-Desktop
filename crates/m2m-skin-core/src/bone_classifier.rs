//! Category and boundary rules from the production BoneClassifier.ts.
//! Anatomical substring precedence is intentional (e.g. neck is a limb,
//! wings are extremities, and an anatomical root retains its category).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BoneCategory {
    Torso = 0,
    Limb = 1,
    Extremity = 2,
    Root = 3,
    Other = 4,
}

impl BoneCategory {
    pub const ALL: [Self; 5] = [
        Self::Torso,
        Self::Limb,
        Self::Extremity,
        Self::Root,
        Self::Other,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Torso => "torso",
            Self::Limb => "limb",
            Self::Extremity => "extremity",
            Self::Root => "root",
            Self::Other => "other",
        }
    }

    pub fn is_limb_boundary(self, other: Self) -> bool {
        self == Self::Limb || other == Self::Limb
    }

    pub fn is_extremity_boundary(self, other: Self) -> bool {
        self == Self::Extremity && other == Self::Extremity
    }

    pub fn is_torso_boundary(self, other: Self) -> bool {
        (self == Self::Torso || other == Self::Torso)
            && self != Self::Extremity
            && other != Self::Extremity
    }

    /// Compact immutable receipt; bit0 limb, bit1 extremity, bit2 torso.
    pub fn boundary_mask(self, other: Self) -> u8 {
        u8::from(self.is_limb_boundary(other))
            | (u8::from(self.is_extremity_boundary(other)) << 1)
            | (u8::from(self.is_torso_boundary(other)) << 2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoneClassificationInput<'a> {
    pub name: &'a str,
    pub has_bone_parent: bool,
}

pub fn classify_bone(input: BoneClassificationInput<'_>) -> BoneCategory {
    classify_observed_lowercase(&input.name.to_lowercase(), input.has_bone_parent)
}

/// Use the browser's observed ECMAScript lowercase spelling without applying
/// Rust Unicode case conversion a second time. Classification only searches
/// ASCII keywords; an unpaired UTF-16 surrogate is equivalent to U+FFFD here.
pub fn classify_observed_lowercase(name: &str, has_bone_parent: bool) -> BoneCategory {
    use BoneCategory::*;
    let contains = |keywords: &[&str]| keywords.iter().any(|keyword| name.contains(keyword));
    if contains(&[
        "hand", "foot", "feet", "toe", "ball", "thumb", "index", "middle", "ring", "pinky",
        "finger", "teeth", "eye", "tongue", "wing", "feather", "leaf", "ear", "horn",
    ]) {
        Extremity
    } else if contains(&[
        "arm", "upperarm", "lowerarm", "forearm", "elbow", "wrist", "nose", "shoulder", "clavicle",
        "ankle", "fin", "head", "chin", "jaw", "mouth", "thigh", "calf", "shin", "knee", "leg",
        "upleg", "lowleg", "neck", "humerus",
    ]) {
        Limb
    } else if contains(&[
        "spine", "chest", "hips", "pelvis", "torso", "abdomen", "body", "tail", "stomach",
        "collar", "scapula", "ribcage",
    ]) {
        Torso
    } else if !has_bone_parent {
        Root
    } else {
        Other
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoneClassifier {
    categories: Vec<BoneCategory>,
}

impl BoneClassifier {
    pub fn new(bones: &[BoneClassificationInput<'_>]) -> Self {
        Self {
            categories: bones.iter().copied().map(classify_bone).collect(),
        }
    }

    pub fn category(&self, index: usize) -> BoneCategory {
        self.categories
            .get(index)
            .copied()
            .unwrap_or(BoneCategory::Other)
    }

    pub fn is_limb_boundary(&self, a: usize, b: usize) -> bool {
        self.category(a).is_limb_boundary(self.category(b))
    }

    pub fn is_extremity_boundary(&self, a: usize, b: usize) -> bool {
        self.category(a).is_extremity_boundary(self.category(b))
    }

    pub fn is_torso_boundary(&self, a: usize, b: usize) -> bool {
        self.category(a).is_torso_boundary(self.category(b))
    }
}
