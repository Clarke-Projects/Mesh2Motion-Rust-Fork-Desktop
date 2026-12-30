//! Actual renderer-side shader program for nonordinary geometry-relative
//! FBX skin semantics. The host supplies the exact source ordered palette,
//! raw weights, bind matrices and (blend only) authored per-point DQ factor.
//! Requires runtime rigid-palette preflight for DQ; never silently decomposes
//! nonrigid matrices. Uses Three's actual skin-base, normal and position
//! chunk contract. Source-only names, no untrusted shader text.
use m2m_scene::SkinDeformation;

#[derive(Debug)]
pub struct SkinShaderProgram {
    pub key: &'static str,
    pub vertex_declarations: String,
    /// Appended immediately after the standard skinbase_vertex chunk.
    pub skinbase_suffix: String,
    pub skinnormal: &'static str,
    pub skinning: &'static str,
}

const QUATERNION: &str = r#"
vec4 m2mQMul(vec4 a, vec4 b) {
    return vec4(a.w*b.xyz+b.w*a.xyz+cross(a.xyz,b.xyz), a.w*b.w-dot(a.xyz,b.xyz));
}
vec4 m2mQConj(vec4 q){return vec4(-q.xyz,q.w);}
vec4 m2mQFromRigid(mat4 m) {
    float a=m[0][0], e=m[1][1], i=m[2][2];
    float tr=a+e+i;
    vec4 q;
    if(tr>0.0){
        float s=2.0*sqrt(tr+1.0);
        q=vec4((m[1][2]-m[2][1])/s,(m[2][0]-m[0][2])/s,(m[0][1]-m[1][0])/s,s*0.25);
    }else if(a>e && a>i){
        float s=2.0*sqrt(1.0+a-e-i);
        q=vec4(s*0.25,(m[1][0]+m[0][1])/s,(m[2][0]+m[0][2])/s,(m[1][2]-m[2][1])/s);
    }else if(e>i){
        float s=2.0*sqrt(1.0+e-a-i);
        q=vec4((m[1][0]+m[0][1])/s,s*0.25,(m[2][1]+m[1][2])/s,(m[2][0]-m[0][2])/s);
    }else{
        float s=2.0*sqrt(1.0+i-a-e);
        q=vec4((m[2][0]+m[0][2])/s,(m[2][1]+m[1][2])/s,s*0.25,(m[0][1]-m[1][0])/s);
    }
    return normalize(q);
}
void m2mDQAcc(inout vec4 r,inout vec4 d,mat4 m,float w){
    if(w>0.0){
        vec4 q=m2mQFromRigid(m);
        vec4 z=0.5*m2mQMul(vec4(m[3].xyz,0.0),q);
        float k=dot(r,q)<0.0?-w:w;
        r+=k*q;
        d+=k*z;
    }
}
mat4 m2mDQToMatrix(vec4 r,vec4 d){
    float len=length(r);
    r/=len;
    d/=len;
    d-=r*dot(r,d);
    vec3 translation=2.0*m2mQMul(d,m2mQConj(r)).xyz;
    float x=r.x,y=r.y,z=r.z,w=r.w;
    return mat4(
      vec4(1.0-2.0*(y*y+z*z),2.0*(x*y+w*z),2.0*(x*z-w*y),0.0),
      vec4(2.0*(x*y-w*z),1.0-2.0*(x*x+z*z),2.0*(y*z+w*x),0.0),
      vec4(2.0*(x*z+w*y),2.0*(y*z-w*x),1.0-2.0*(x*x+y*y),0.0),
      vec4(translation,1.0));
}
"#;
const BASE: &str = r#"
#ifdef USE_SKINNING
mat4 m2mLocalX=bindMatrixInverse * boneMatX * bindMatrix;
mat4 m2mLocalY=bindMatrixInverse * boneMatY * bindMatrix;
mat4 m2mLocalZ=bindMatrixInverse * boneMatZ * bindMatrix;
mat4 m2mLocalW=bindMatrixInverse * boneMatW * bindMatrix;
"#;
const LINEAR: &str = r#"
mat4 m2mLinear=skinWeight.x*m2mLocalX+skinWeight.y*m2mLocalY+skinWeight.z*m2mLocalZ+skinWeight.w*m2mLocalW;
"#;
const DQ: &str = r#"
vec4 m2mReal=vec4(0.0);
vec4 m2mDual=vec4(0.0);
m2mDQAcc(m2mReal,m2mDual,m2mLocalX,skinWeight.x);
m2mDQAcc(m2mReal,m2mDual,m2mLocalY,skinWeight.y);
m2mDQAcc(m2mReal,m2mDual,m2mLocalZ,skinWeight.z);
m2mDQAcc(m2mReal,m2mDual,m2mLocalW,skinWeight.w);
mat4 m2mDQ=m2mDQToMatrix(m2mReal,m2mDual);
"#;
const NORMAL: &str = r#"
#ifdef USE_SKINNING
objectNormal=(m2mSkinMatrix*vec4(objectNormal,0.0)).xyz;
#ifdef USE_TANGENT
objectTangent=(m2mSkinMatrix*vec4(objectTangent,0.0)).xyz;
#endif
#endif
"#;
const POSITION: &str = r#"
#ifdef USE_SKINNING
transformed=(m2mSkinMatrix*vec4(transformed,1.0)).xyz;
#endif
"#;

/// Keep normalized ordinary source on the exact existing shader.
pub fn nonordinary_skin_program(mode: &SkinDeformation) -> Option<SkinShaderProgram> {
    let (key, declarations, body) = match mode {
        SkinDeformation::LinearNormalized => return None,
        SkinDeformation::LinearTotalOne => (
            "m2m-skin-total-one-v1",
            String::new(),
            format!(
                "{LINEAR}mat4 m2mSkinMatrix=m2mLinear+(1.0-dot(skinWeight,vec4(1.0)))*mat4(1.0);\n"
            ),
        ),
        SkinDeformation::LinearAdditiveOrdered => (
            "m2m-skin-additive-v1",
            String::new(),
            r#"
mat4 m2mIdentity=mat4(1.0);
mat4 m2mSkinMatrix=(m2mIdentity+skinWeight.w*(m2mLocalW-m2mIdentity))
                  *(m2mIdentity+skinWeight.z*(m2mLocalZ-m2mIdentity))
                  *(m2mIdentity+skinWeight.y*(m2mLocalY-m2mIdentity))
                  *(m2mIdentity+skinWeight.x*(m2mLocalX-m2mIdentity));
"#
            .to_string(),
        ),
        SkinDeformation::DualQuaternionNormalized => (
            "m2m-skin-dq-v1",
            QUATERNION.to_string(),
            format!("{DQ}mat4 m2mSkinMatrix=m2mDQ;\n"),
        ),
        SkinDeformation::BlendedLinearDualQuaternion { .. } => (
            "m2m-skin-blend-dq-v1",
            format!("{QUATERNION}\nattribute float m2mDqBlend;\n"),
            format!(
                "{LINEAR}{DQ}mat4 m2mSkinMatrix=(1.0-m2mDqBlend)*m2mLinear+m2mDqBlend*m2mDQ;\n"
            ),
        ),
    };
    Some(SkinShaderProgram {
        key,
        vertex_declarations: declarations,
        skinbase_suffix: format!("{BASE}{body}#endif\n"),
        skinnormal: NORMAL,
        skinning: POSITION,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_program_variants() {
        assert!(nonordinary_skin_program(&SkinDeformation::LinearNormalized).is_none());
        let total = nonordinary_skin_program(&SkinDeformation::LinearTotalOne).unwrap();
        assert!(total.skinbase_suffix.contains("1.0-dot(skinWeight"));
        let add = nonordinary_skin_program(&SkinDeformation::LinearAdditiveOrdered).unwrap();
        assert!(
            add.skinbase_suffix.find("skinWeight.w*").unwrap()
                < add.skinbase_suffix.find("skinWeight.x*").unwrap()
        );
        let dq = nonordinary_skin_program(&SkinDeformation::DualQuaternionNormalized).unwrap();
        assert!(dq.vertex_declarations.contains("m2mDQAcc"));
        let blend = nonordinary_skin_program(&SkinDeformation::BlendedLinearDualQuaternion {
            weights: vec![],
        })
        .unwrap();
        assert!(blend
            .vertex_declarations
            .contains("attribute float m2mDqBlend"));
        assert_ne!(dq.key, blend.key);
    }
    #[test]
    #[ignore = "requires local glslangValidator"]
    fn real_glsl_skin_chunk_compile() {
        use std::{
            fs,
            process::Command,
            time::{SystemTime, UNIX_EPOCH},
        };
        let validator = std::env::var("M2M_GLSLANG_VALIDATOR").unwrap();
        let dir = std::env::temp_dir().join(format!(
            "m2m-skin-glsl-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        for mode in [
            SkinDeformation::LinearTotalOne,
            SkinDeformation::LinearAdditiveOrdered,
            SkinDeformation::DualQuaternionNormalized,
            SkinDeformation::BlendedLinearDualQuaternion { weights: vec![] },
        ] {
            let p = nonordinary_skin_program(&mode).unwrap();
            let text=format!("#version 100\nprecision highp float;\n#define USE_SKINNING\n#define USE_TANGENT\nattribute vec3 position;attribute vec4 skinWeight;uniform mat4 bindMatrix;uniform mat4 bindMatrixInverse;\n{}\nvoid main(){{mat4 boneMatX=mat4(1.0),boneMatY=mat4(1.0),boneMatZ=mat4(1.0),boneMatW=mat4(1.0);vec3 transformed=position,objectNormal=vec3(0.,0.,1.),objectTangent=vec3(1.,0.,0.);\n{}\n{}\n{}\ngl_Position=vec4(transformed+objectNormal+objectTangent,1.0);}}\n",p.vertex_declarations,p.skinbase_suffix,p.skinnormal,p.skinning);
            fs::write(dir.join("skin.vert"), text).unwrap();
            let output = Command::new(&validator)
                .current_dir(&dir)
                .args(["-S", "vert", "skin.vert"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{} {}",
                p.key,
                String::from_utf8_lossy(&output.stdout)
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
