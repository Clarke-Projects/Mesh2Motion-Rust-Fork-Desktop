//! Independent fixture math/spelling, not production scene math.
use serde_json::{json, Value};
use std::io;
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
pub fn matmul(a: [f64; 16], b: [f64; 16]) -> [f64; 16] {
    std::array::from_fn(|i| {
        let row = i % 4;
        let c = i / 4 * 4;
        a[row] * b[c] + a[row + 4] * b[c + 1] + a[row + 8] * b[c + 2] + a[row + 12] * b[c + 3]
    })
}
pub fn js_num(x: f64) -> io::Result<Value> {
    if !x.is_finite() {
        return Err(bad("Nonfinite direction result"));
    }
    if x == 0. {
        return Ok(json!(0));
    }
    let mut buf = ryu::Buffer::new();
    let out = buf.format_finite(x.abs());
    let (m, e) = out.split_once('e').map_or((out, 0), |(m, e)| {
        (m, e.parse::<i32>().expect("Ryu exponent"))
    });
    let mut point = m.find('.').unwrap_or(m.len()) as i32 + e;
    let mut digits = m.replace('.', "");
    while digits.starts_with('0') && digits.len() > 1 {
        digits.remove(0);
        point -= 1
    }
    while digits.ends_with('0') && digits.len() > 1 {
        digits.pop();
    }
    let mut s = if x < 0. {
        "-".to_owned()
    } else {
        String::new()
    };
    if point > 0 && point <= 21 {
        let p = point as usize;
        if p >= digits.len() {
            s.push_str(&digits);
            s.push_str(&"0".repeat(p - digits.len()));
        } else {
            s.push_str(&digits[..p]);
            s.push('.');
            s.push_str(&digits[p..]);
        }
    } else if (-5..=0).contains(&point) {
        s.push_str("0.");
        s.push_str(&"0".repeat((-point) as usize));
        s.push_str(&digits)
    } else {
        s.push_str(&digits[..1]);
        if digits.len() > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        s.push('e');
        s.push_str(&format!("{:+}", point - 1));
    }
    serde_json::from_str(&s).map_err(io::Error::other)
}
pub fn js_vector(v: [f64; 3]) -> io::Result<Value> {
    Ok(Value::Array(
        v.into_iter().map(js_num).collect::<io::Result<_>>()?,
    ))
}

pub fn fixed_legacy(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v == f64::INFINITY {
        return "Infinity".into();
    }
    if v == f64::NEG_INFINITY {
        return "-Infinity".into();
    }
    if v.abs() >= 1e21 {
        let mut b = ryu::Buffer::new();
        let out = b.format_finite(v);
        if let Some((m, e)) = out.split_once('e') {
            let e = e.parse::<i32>().expect("Ryu exponent");
            return format!("{m}e{e:+}");
        }
        return out.into();
    }
    let raw = v.abs().to_bits();
    let exp = ((raw >> 52) & 0x7ff) as i32;
    let fraction = raw & ((1u64 << 52) - 1);
    let (mantissa, exponent) = if exp == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), exp - 1023 - 52)
    };
    let numerator = u128::from(mantissa) * 1_000_000;
    let units = if exponent >= 0 {
        numerator << (exponent as u32)
    } else {
        let shift = (-exponent) as u32;
        if shift >= 128 {
            0
        } else {
            (numerator >> shift)
                + u128::from((numerator & ((1u128 << shift) - 1)) >= 1u128 << (shift - 1))
        }
    };
    format!(
        "{}{}.{:06}",
        if v < 0. { "-" } else { "" },
        units / 1_000_000,
        units % 1_000_000
    )
}

/// Independent full 4x4 cofactor inverse, matching the original external
/// Three GLTF reference's arithmetic order. Not the native scene solver.
pub fn inverse(m: [f64; 16]) -> io::Result<[f64; 16]> {
    let [a, e, i, m, b, f, j, n, c, g, k, o, d, h, l, p] = m;
    let t1 = a * f - e * b;
    let t2 = a * j - i * b;
    let t3 = a * n - m * b;
    let t4 = e * j - i * f;
    let t5 = e * n - m * f;
    let t6 = i * n - m * j;
    let t7 = c * h - g * d;
    let t8 = c * l - k * d;
    let t9 = c * p - o * d;
    let t10 = g * l - k * h;
    let t11 = g * p - o * h;
    let t12 = k * p - o * l;
    let det = t1 * t12 - t2 * t11 + t3 * t10 + t4 * t9 - t5 * t8 + t6 * t7;
    if det == 0. || !det.is_finite() {
        return Err(bad("Singular reference matrix"));
    }
    let r = 1. / det;
    Ok([
        (f * t12 - j * t11 + n * t10) * r,
        (i * t11 - e * t12 - m * t10) * r,
        (h * t6 - l * t5 + p * t4) * r,
        (k * t5 - g * t6 - o * t4) * r,
        (j * t9 - b * t12 - n * t8) * r,
        (a * t12 - i * t9 + m * t8) * r,
        (l * t3 - d * t6 - p * t2) * r,
        (c * t6 - k * t3 + o * t2) * r,
        (b * t11 - f * t9 + n * t7) * r,
        (e * t9 - a * t11 - m * t7) * r,
        (d * t5 - h * t3 + p * t1) * r,
        (g * t3 - c * t5 - o * t1) * r,
        (f * t8 - b * t10 - j * t7) * r,
        (a * t10 - e * t8 + i * t7) * r,
        (h * t2 - d * t4 - l * t1) * r,
        (c * t4 - g * t2 + k * t1) * r,
    ])
}
pub fn transform_point(v: [f64; 3], m: [f64; 16]) -> [f64; 3] {
    let [x, y, z] = v;
    let w = 1. / (m[3] * x + m[7] * y + m[11] * z + m[15]);
    std::array::from_fn(|i| (m[i] * x + m[i + 4] * y + m[i + 8] * z + m[i + 12]) * w)
}
pub fn determinant_affine(m: [f64; 16]) -> f64 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2])
}
pub fn compose_trs(
    [px, py, pz]: [f64; 3],
    [x, y, z, w]: [f64; 4],
    [sx, sy, sz]: [f64; 3],
) -> [f64; 16] {
    let (x2, y2, z2) = (x + x, y + y, z + z);
    let (xx, xy, xz, yy, yz, zz, wx, wy, wz) = (
        x * x2,
        x * y2,
        x * z2,
        y * y2,
        y * z2,
        z * z2,
        w * x2,
        w * y2,
        w * z2,
    );
    [
        (1. - (yy + zz)) * sx,
        (xy + wz) * sx,
        (xz - wy) * sx,
        0.,
        (xy - wz) * sy,
        (1. - (xx + zz)) * sy,
        (yz + wx) * sy,
        0.,
        (xz + wy) * sz,
        (yz - wx) * sz,
        (1. - (xx + yy)) * sz,
        0.,
        px,
        py,
        pz,
        1.,
    ]
}
pub fn normalize_quat(q: [f64; 4]) -> [f64; 4] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n == 0. {
        [0., 0., 0., 1.]
    } else {
        let r = 1. / n;
        q.map(|v| v * r)
    }
}
pub fn multiply_quat([x, y, z, w]: [f64; 4], [a, b, c, d]: [f64; 4]) -> [f64; 4] {
    [
        x * d + w * a + y * c - z * b,
        y * d + w * b + z * a - x * c,
        z * d + w * c + x * b - y * a,
        w * d - x * a - y * b - z * c,
    ]
}
pub fn matrix_quat(m: [f64; 16]) -> [f64; 4] {
    let (a, b, c, d, e, f, g, h, i) = (m[0], m[4], m[8], m[1], m[5], m[9], m[2], m[6], m[10]);
    let trace = a + e + i;
    if trace > 0. {
        let s = 0.5 / (trace + 1.).sqrt();
        [(h - f) * s, (c - g) * s, (d - b) * s, 0.25 / s]
    } else if a > e && a > i {
        let s = 2. * (1. + a - e - i).sqrt();
        [0.25 * s, (b + d) / s, (c + g) / s, (h - f) / s]
    } else if e > i {
        let s = 2. * (1. + e - a - i).sqrt();
        [(b + d) / s, 0.25 * s, (f + h) / s, (c - g) / s]
    } else {
        let s = 2. * (1. + i - a - e).sqrt();
        [(c + g) / s, (f + h) / s, 0.25 * s, (d - b) / s]
    }
}
pub fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn norm3(a: [f64; 3]) -> [f64; 3] {
    let n = dot3(a, a).sqrt();
    let r = 1. / if n == 0. { 1. } else { n };
    a.map(|x| x * r)
}
pub fn unit_arc(a: [f64; 3], b: [f64; 3]) -> [f64; 4] {
    let r = dot3(a, b) + 1.;
    normalize_quat(if r < 1e-8 {
        if a[0].abs() > a[2].abs() {
            [-a[1], a[0], 0., 0.]
        } else {
            [0., -a[2], a[1], 0.]
        }
    } else {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
            r,
        ]
    })
}
pub fn decompose_trs(m: [f64; 16]) -> ([f64; 3], [f64; 4], [f64; 3]) {
    let p = [m[12], m[13], m[14]];
    let d = determinant_affine(m);
    if d == 0. {
        return (p, [0., 0., 0., 1.], [1.; 3]);
    }
    let mut s = std::array::from_fn::<_, 3, _>(|i| {
        let v = [m[4 * i], m[4 * i + 1], m[4 * i + 2]];
        dot3(v, v).sqrt()
    });
    if d < 0. {
        s[0] = -s[0]
    }
    let mut r = m;
    for i in 0..3 {
        let n = 1. / s[i];
        for j in 0..3 {
            r[i * 4 + j] *= n
        }
    }
    (p, normalize_quat(matrix_quat(r)), s)
}
