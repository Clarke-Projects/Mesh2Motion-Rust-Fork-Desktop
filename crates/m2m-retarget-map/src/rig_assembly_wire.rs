//! Static rig/pose construction and config assembly over actual observed
//! Three local transforms and first-parent world values. Stateless, no
//! persistent rig handle or per-scalar math crossing. f64 exact bits.
use crate::retarget_joint::Joint;
use crate::retarget_pose::{BoneInput, ParentWorld, Pose};
use crate::retarget_rig::{config_axes, Rig};
use crate::retarget_rigitem::RigItem;
use crate::retarget_transform::Transform;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

const MAX_BONES: usize = 4096;
const MAX_INPUT: usize = 4 * 1024 * 1024;
type Res<T> = Result<T, RigAssemblyError>;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RigAssemblyError;

#[derive(Clone, Copy, Debug)]
struct Bits(f64);
impl Serialize for Bits {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{:016x}", self.0.to_bits()))
    }
}
impl<'de> Deserialize<'de> for Bits {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        if text.len() != 16 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(serde::de::Error::custom("invalid f64 bits"));
        }
        Ok(Self(f64::from_bits(
            u64::from_str_radix(&text, 16).map_err(serde::de::Error::custom)?,
        )))
    }
}
fn encode<const N: usize>(v: [f64; N]) -> [Bits; N] {
    v.map(Bits)
}
fn decode<const N: usize>(v: [Bits; N]) -> [f64; N] {
    v.map(|b| b.0)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tr {
    rot: [Bits; 4],
    pos: [Bits; 3],
    scl: [Bits; 3],
}
impl From<Transform> for Tr {
    fn from(x: Transform) -> Self {
        Self {
            rot: encode(x.rot),
            pos: encode(x.pos),
            scl: encode(x.scl),
        }
    }
}
impl From<Tr> for Transform {
    fn from(x: Tr) -> Self {
        Self {
            rot: decode(x.rot),
            pos: decode(x.pos),
            scl: decode(x.scl),
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bone {
    name: String,
    pos: [Bits; 3],
    rot: [Bits; 4],
    scl: [Bits; 3],
    parent_name: Option<String>,
    parent_is_bone: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct J {
    name: String,
    index: i32,
    pindex: i32,
    #[serde(rename = "isRoot")]
    is_root: bool,
    children: Vec<i32>,
    local: Tr,
    world: Tr,
    idx: i32,
}
impl From<&Joint> for J {
    fn from(j: &Joint) -> Self {
        Self {
            name: j.name.clone(),
            index: j.index,
            pindex: j.pindex,
            is_root: j.is_root,
            children: j.children.clone(),
            local: j.local.into(),
            world: j.world.into(),
            idx: j.idx,
        }
    }
}
impl From<J> for Joint {
    fn from(j: J) -> Self {
        Self {
            name: j.name,
            index: j.index,
            pindex: j.pindex,
            is_root: j.is_root,
            children: j.children,
            local: j.local.into(),
            world: j.world.into(),
            idx: j.idx,
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct P {
    src_pose: String,
    name_idx: Vec<(String, i32)>,
    joints: Vec<J>,
    root_offset: Tr,
    pose_offset: Tr,
}
impl From<&Pose> for P {
    fn from(p: &Pose) -> Self {
        Self {
            src_pose: "null".into(),
            name_idx: p.name_idx.clone(),
            joints: p.joints.iter().map(J::from).collect(),
            root_offset: p.root_offset.into(),
            pose_offset: p.pose_offset.into(),
        }
    }
}
fn valid_index(i: i32, n: usize) -> bool {
    i >= 0 && (i as usize) < n
}
fn valid_parent(i: i32, n: usize) -> bool {
    i == -1 || valid_index(i, n)
}
fn valid_name(s: &str) -> bool {
    s.len() <= 4096
}
impl TryFrom<P> for Pose {
    type Error = RigAssemblyError;
    fn try_from(p: P) -> Res<Self> {
        let n = p.joints.len();
        if n > MAX_BONES
            || p.src_pose != "null"
            || p.name_idx.len() > n
            || p.joints.iter().enumerate().any(|(i, j)| {
                !valid_name(&j.name)
                    || j.index != i as i32
                    || !valid_parent(j.pindex, n)
                    || j.children.len() > n
                    || j.children.iter().any(|v| !valid_index(*v, n))
            })
            || p.name_idx.iter().enumerate().any(|(i, (key, index))| {
                !valid_name(key)
                    || !valid_index(*index, n)
                    || p.joints[*index as usize].name != *key
                    || p.name_idx[..i].iter().any(|(prev, _)| prev == key)
            })
        {
            return Err(RigAssemblyError);
        }
        Ok(Self {
            joints: p.joints.into_iter().map(Joint::from).collect(),
            name_idx: p.name_idx,
            root_offset: p.root_offset.into(),
            pose_offset: p.pose_offset.into(),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    idx: i32,
    pidx: i32,
    swing: [Bits; 3],
    twist: [Bits; 3],
}
impl From<&RigItem> for Item {
    fn from(x: &RigItem) -> Self {
        Self {
            idx: x.idx,
            pidx: x.pidx,
            swing: encode(x.swing),
            twist: encode(x.twist),
        }
    }
}
impl From<Item> for RigItem {
    fn from(x: Item) -> Self {
        Self {
            idx: x.idx,
            pidx: x.pidx,
            swing: decode(x.swing),
            twist: decode(x.twist),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct R {
    tpose: P,
    chains: Vec<(String, Vec<Item>)>,
    scalar: Bits,
    console: Vec<(String, Vec<String>)>,
    #[serde(default)]
    changed_keys: Vec<String>,
}
impl R {
    fn from_rig(r: &Rig, console: Vec<(String, Vec<String>)>, changed_keys: Vec<String>) -> Self {
        Self {
            tpose: (&r.tpose).into(),
            chains: r
                .chains
                .iter()
                .map(|(k, items)| (k.clone(), items.iter().map(Item::from).collect()))
                .collect(),
            scalar: Bits(r.scalar),
            console,
            changed_keys,
        }
    }
}
impl TryFrom<R> for Rig {
    type Error = RigAssemblyError;
    fn try_from(r: R) -> Res<Self> {
        let pose = Pose::try_from(r.tpose)?;
        let n = pose.joints.len();
        if r.chains.len() > 256
            || r.chains.iter().enumerate().any(|(i, (k, items))| {
                !valid_name(k)
                    || items.len() > MAX_BONES
                    || r.chains[..i].iter().any(|(prev, _)| prev == k)
                    || items
                        .iter()
                        .any(|item| !valid_index(item.idx, n) || !valid_parent(item.pidx, n))
            })
        {
            return Err(RigAssemblyError);
        }
        Ok(Self {
            tpose: pose,
            chains: r
                .chains
                .into_iter()
                .map(|(k, items)| (k, items.into_iter().map(RigItem::from).collect()))
                .collect(),
            scalar: r.scalar.0,
        })
    }
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Construct {
        bones: Vec<Bone>,
        parent_world: Option<Tr>,
    },
    Configure {
        rig: R,
        cfg: Vec<(String, Vec<String>)>,
    },
    BuildItem {
        rig: R,
        key: String,
        names: Vec<String>,
        swing: [Bits; 3],
        twist: [Bits; 3],
    },
}
fn check_names(names: &[String]) -> bool {
    names.len() <= MAX_BONES && names.iter().all(|v| valid_name(v))
}
fn assemble(request: Request) -> Res<R> {
    match request {
        Request::Construct {
            bones,
            parent_world,
        } => {
            if bones.len() > MAX_BONES
                || bones.iter().any(|b| {
                    !valid_name(&b.name) || b.parent_name.as_ref().is_some_and(|x| !valid_name(x))
                })
            {
                return Err(RigAssemblyError);
            }
            let inputs: Vec<_> = bones
                .iter()
                .map(|b| BoneInput {
                    name: &b.name,
                    pos: decode(b.pos),
                    rot: decode(b.rot),
                    scl: decode(b.scl),
                    parent_name: b.parent_name.as_deref(),
                    parent_is_bone: b.parent_is_bone,
                })
                .collect();
            let pw = parent_world.map(|p| ParentWorld {
                pos: decode(p.pos),
                rot: decode(p.rot),
                scl: decode(p.scl),
            });
            let r = Rig::new(Pose::new_from_skeleton(&inputs, pw));
            Ok(R::from_rig(&r, vec![], vec![]))
        }
        Request::Configure { rig, cfg } => {
            let mut r = Rig::try_from(rig)?;
            if cfg.len() > 256
                || cfg
                    .iter()
                    .any(|(k, names)| !valid_name(k) || !check_names(names))
            {
                return Err(RigAssemblyError);
            }
            let mut console = Vec::new();
            let mut changed_keys = Vec::new();
            for (key, names) in cfg {
                if names.is_empty() {
                    console.push((
                        "log".into(),
                        vec![
                            "Error - Rig.fromConfig : No joint names for chain ".into(),
                            key.clone(),
                        ],
                    ));
                }
                let changed = !names.is_empty()
                    && names.iter().any(|n| !n.is_empty())
                    && config_axes(&key).is_some();
                let pelvis = key == "pelvis" && changed;
                if changed && !changed_keys.contains(&key) {
                    changed_keys.push(key.clone());
                }
                r.from_config(&[(key, names)]);
                if pelvis && r.chains_get("pelvis").is_none_or(|items| items.is_empty()) {
                    console.push(("warn".into(),vec!["Rig.buildRigScalar: chain \"pelvis\" resolved to no joints, keeping default scalar.".into()]));
                }
            }
            Ok(R::from_rig(&r, console, changed_keys))
        }
        Request::BuildItem {
            rig,
            key,
            names,
            swing,
            twist,
        } => {
            let mut r = Rig::try_from(rig)?;
            if !valid_name(&key) || !check_names(&names) {
                return Err(RigAssemblyError);
            }
            r.build_item(&key, &names, decode(swing), decode(twist));
            Ok(R::from_rig(&r, vec![], vec![key]))
        }
    }
}
pub fn run_rig_assembly_wire(input: &[u8]) -> Res<Vec<u8>> {
    if input.len() > MAX_INPUT {
        return Err(RigAssemblyError);
    }
    let request = serde_json::from_slice::<Request>(input).map_err(|_| RigAssemblyError)?;
    let output = serde_json::to_vec(&assemble(request)?).map_err(|_| RigAssemblyError)?;
    if output.len() > MAX_INPUT {
        return Err(RigAssemblyError);
    }
    Ok(output)
}

/// Optional additive operation. The working pose is a read-only observation;
/// return a single atomic local quaternion receipt, never mutate the live rig.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChainTwistRequest {
    working: P,
    start: i32,
    parent: i32,
    end: i32,
    angle: Bits,
    half_sin: Bits,
    half_cos: Bits,
}
#[derive(Serialize)]
struct ChainTwistReceipt {
    index: i32,
    rot: [Bits; 4],
}
pub fn run_chain_twist_wire(input: &[u8]) -> Res<Vec<u8>> {
    if input.len() > MAX_INPUT {
        return Err(RigAssemblyError);
    }
    let req: ChainTwistRequest = serde_json::from_slice(input).map_err(|_| RigAssemblyError)?;
    let angle = req.angle.0;
    if angle == 0.0 {
        return Ok(b"null".to_vec());
    }
    let working = Pose::try_from(req.working)?;
    let n = working.joints.len();
    if !crate::retarget_frame::pose_ok(&working)
        || !valid_index(req.start, n)
        || !valid_parent(req.parent, n)
        || !valid_index(req.end, n)
    {
        return Err(RigAssemblyError);
    }
    let parent = working
        .get_world(req.parent)
        .map_err(|_| RigAssemblyError)?;
    let start =
        crate::retarget_transform::from_mul(&parent, &working.joints[req.start as usize].local);
    let end = working.get_world(req.end).map_err(|_| RigAssemblyError)?;
    // JS Math trigonometry is implementation-approximated across engines.
    // The host supplies only those two observed intrinsic results; Rust owns
    // transform composition, normalized axis, quaternion and receipt.
    let rot = crate::retarget_chaintwist::chain_twist_q_from_half_trig(
        start.pos,
        start.rot,
        parent.rot,
        end.pos,
        req.half_sin.0,
        req.half_cos.0,
    );
    serde_json::to_vec(&ChainTwistReceipt {
        index: req.start,
        rot: encode(rot),
    })
    .map_err(|_| RigAssemblyError)
}
