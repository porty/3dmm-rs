//! Affine transforms in double precision, in BRender's row-vector layout (`p' = p · M`,
//! rows 0–2 linear, row 3 the translation; "first A then B" is `A.then(&B)`), with the
//! conversions to and from glTF's column-vector TRS.
//!
//! glTF composes a node as `T · R · S` acting on column vectors: scale first, then
//! rotate, then translate. In row-vector form that is `S · Rᵀ · T`.

use mm_math::{Fixed, FixedMat34, Mat34};

/// An affine transform, row-vector convention (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xf {
    pub m: [[f64; 3]; 4],
}

impl Default for Xf {
    fn default() -> Self {
        Xf::IDENTITY
    }
}

impl Xf {
    pub const IDENTITY: Xf = Xf {
        m: [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        ],
    };

    /// `self` first, then `o`.
    pub fn then(&self, o: &Xf) -> Xf {
        let a = &self.m;
        let b = &o.m;
        let mut m = [[0.0; 3]; 4];
        for i in 0..4 {
            for j in 0..3 {
                m[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
                if i == 3 {
                    m[i][j] += b[3][j];
                }
            }
        }
        Xf { m }
    }

    pub fn determinant(&self) -> f64 {
        let m = &self.m;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    pub fn inverse(&self) -> Option<Xf> {
        let det = self.determinant();
        if !det.is_normal() {
            return None;
        }
        let m = &self.m;
        let inv = 1.0 / det;
        let mut r = [[0.0; 3]; 4];
        r[0][0] = (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv;
        r[0][1] = (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv;
        r[0][2] = (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv;
        r[1][0] = (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv;
        r[1][1] = (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv;
        r[1][2] = (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv;
        r[2][0] = (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv;
        r[2][1] = (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv;
        r[2][2] = (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv;
        for j in 0..3 {
            r[3][j] = -(m[3][0] * r[0][j] + m[3][1] * r[1][j] + m[3][2] * r[2][j]);
        }
        Some(Xf { m: r })
    }

    pub fn point(&self, p: [f64; 3]) -> [f64; 3] {
        let m = &self.m;
        std::array::from_fn(|j| p[0] * m[0][j] + p[1] * m[1][j] + p[2] * m[2][j] + m[3][j])
    }

    pub fn vector(&self, v: [f64; 3]) -> [f64; 3] {
        let m = &self.m;
        std::array::from_fn(|j| v[0] * m[0][j] + v[1] * m[1][j] + v[2] * m[2][j])
    }

    /// The transform for normals: the inverse transpose of the linear part.
    pub fn normal_matrix(&self) -> Option<[[f64; 3]; 3]> {
        let inv = self.inverse()?;
        Some(std::array::from_fn(|i| {
            std::array::from_fn(|j| inv.m[j][i])
        }))
    }

    pub fn translation(&self) -> [f64; 3] {
        self.m[3]
    }

    /// glTF's TRS (translation, unit quaternion `[x, y, z, w]`, scale).
    pub fn from_trs(t: [f64; 3], q: [f64; 4], s: [f64; 3]) -> Xf {
        let r = quat_to_rows(q);
        let mut m = [[0.0; 3]; 4];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = s[i] * r[i][j];
            }
        }
        m[3] = t;
        Xf { m }
    }

    /// A glTF column-major 4×4 matrix (`node.matrix`).
    pub fn from_column_major(c: &[f64; 16]) -> Xf {
        // Column j of the 4x4 is c[4j..4j+4]; the row-vector form is its transpose.
        Xf {
            m: [
                [c[0], c[1], c[2]],
                [c[4], c[5], c[6]],
                [c[8], c[9], c[10]],
                [c[12], c[13], c[14]],
            ],
        }
    }

    /// Uniformly scale the translation (a change of units).
    pub fn scale_translation(mut self, s: f64) -> Xf {
        for v in &mut self.m[3] {
            *v *= s;
        }
        self
    }

    pub fn from_mat34(m: &Mat34) -> Xf {
        Xf {
            m: m.m.map(|r| r.map(f64::from)),
        }
    }

    pub fn from_fixed(m: &FixedMat34) -> Xf {
        Xf {
            m: m.m.map(|r| r.map(Fixed::to_f64)),
        }
    }

    /// The nearest 16.16 matrix; `None` if an entry is out of range or not finite.
    pub fn to_fixed(&self) -> Option<FixedMat34> {
        let mut out = FixedMat34::IDENTITY;
        for (i, row) in self.m.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                let f = v * 65536.0;
                if !f.is_finite() || f.abs() > f64::from(i32::MAX) {
                    return None;
                }
                out.m[i][j] = Fixed(f.round() as i32);
            }
        }
        Some(out)
    }

    pub fn is_finite(&self) -> bool {
        self.m.iter().flatten().all(|v| v.is_finite())
    }

    /// Decompose into glTF TRS if the linear part is a rotation times a per-axis scale
    /// (`S · R` in row form, the only kind a single glTF node can hold); `None` for a
    /// shear (a scale applied after a rotation) or a singular matrix.
    pub fn to_trs(&self) -> Option<Trs> {
        let m = &self.m;
        let mut s = [0.0; 3];
        let mut r = [[0.0; 3]; 3];
        for i in 0..3 {
            let l = (m[i][0] * m[i][0] + m[i][1] * m[i][1] + m[i][2] * m[i][2]).sqrt();
            if l.is_nan() || l <= 1e-12 {
                return None;
            }
            s[i] = l;
            r[i] = [m[i][0] / l, m[i][1] / l, m[i][2] / l];
        }
        // A mirror: flip one axis' scale so that the rotation is proper.
        if det3(&r) < 0.0 {
            s[0] = -s[0];
            r[0] = r[0].map(|v| -v);
        }
        let ortho = (0..3).all(|i| {
            (0..3).all(|j| {
                let d: f64 = (0..3).map(|k| r[i][k] * r[j][k]).sum();
                (d - if i == j { 1.0 } else { 0.0 }).abs() < 1e-9
            })
        });
        ortho.then(|| Trs {
            t: m[3],
            r: rows_to_quat(&r),
            s,
        })
    }

    /// Split into two glTF nodes, `inner` then `outer` (`self = inner · outer`), each of
    /// which a TRS can hold: `inner` a rotation, `outer` a scale, rotation and the
    /// translation (a singular value decomposition of the linear part). This is how a
    /// `GLXF` matrix that scales after rotating (squash and stretch) is exported.
    pub fn split_shear(&self) -> Option<(Trs, Trs)> {
        let a: [[f64; 3]; 3] = [self.m[0], self.m[1], self.m[2]];
        let (u, sig, v) = svd3(&a)?;
        // a = u · diag(sig) · v (row form): inner = u, outer = diag(sig) · v + t.
        Some((
            Trs {
                t: [0.0; 3],
                r: rows_to_quat(&u),
                s: [1.0; 3],
            },
            Trs {
                t: self.m[3],
                r: rows_to_quat(&v),
                s: sig,
            },
        ))
    }
}

/// A glTF node transform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trs {
    pub t: [f64; 3],
    /// Unit quaternion `[x, y, z, w]`.
    pub r: [f64; 4],
    pub s: [f64; 3],
}

impl Trs {
    pub fn to_xf(&self) -> Xf {
        Xf::from_trs(self.t, self.r, self.s)
    }
}

fn det3(r: &[[f64; 3]; 3]) -> f64 {
    r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
        - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
        + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0])
}

/// The rotation of a unit quaternion in row-vector form (`p' = p · R`), i.e. the
/// transpose of the usual column-vector matrix.
pub fn quat_to_rows(q: [f64; 4]) -> [[f64; 3]; 3] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let [x, y, z, w] = if n > 0.0 && n.is_finite() {
        q.map(|v| v / n)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    // Column-vector matrix C; rows of R are columns of C.
    let c = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    std::array::from_fn(|i| std::array::from_fn(|j| c[j][i]))
}

/// The unit quaternion of a proper rotation in row-vector form.
pub fn rows_to_quat(r: &[[f64; 3]; 3]) -> [f64; 4] {
    // Column-vector matrix c = rᵀ (Shepperd's method).
    let c = |i: usize, j: usize| r[j][i];
    let tr = c(0, 0) + c(1, 1) + c(2, 2);
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (c(2, 1) - c(1, 2)) / s,
            (c(0, 2) - c(2, 0)) / s,
            (c(1, 0) - c(0, 1)) / s,
            0.25 * s,
        ]
    } else if c(0, 0) > c(1, 1) && c(0, 0) > c(2, 2) {
        let s = (1.0 + c(0, 0) - c(1, 1) - c(2, 2)).sqrt() * 2.0;
        [
            0.25 * s,
            (c(0, 1) + c(1, 0)) / s,
            (c(0, 2) + c(2, 0)) / s,
            (c(2, 1) - c(1, 2)) / s,
        ]
    } else if c(1, 1) > c(2, 2) {
        let s = (1.0 + c(1, 1) - c(0, 0) - c(2, 2)).sqrt() * 2.0;
        [
            (c(0, 1) + c(1, 0)) / s,
            0.25 * s,
            (c(1, 2) + c(2, 1)) / s,
            (c(0, 2) - c(2, 0)) / s,
        ]
    } else {
        let s = (1.0 + c(2, 2) - c(0, 0) - c(1, 1)).sqrt() * 2.0;
        [
            (c(0, 2) + c(2, 0)) / s,
            (c(1, 2) + c(2, 1)) / s,
            0.25 * s,
            (c(1, 0) - c(0, 1)) / s,
        ]
    };
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let q = q.map(|v| v / n);
    // A canonical sign (w >= 0) keeps exported keys from flipping between cels.
    if q[3] < 0.0 { q.map(|v| -v) } else { q }
}

/// Spherical linear interpolation of unit quaternions (glTF's `LINEAR` for rotations).
pub fn slerp(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    let mut d: f64 = (0..4).map(|i| a[i] * b[i]).sum();
    let b = if d < 0.0 {
        d = -d;
        b.map(|v| -v)
    } else {
        b
    };
    let (ka, kb) = if d > 0.9995 {
        (1.0 - t, t)
    } else {
        let th = d.clamp(-1.0, 1.0).acos();
        let s = th.sin();
        (((1.0 - t) * th).sin() / s, (t * th).sin() / s)
    };
    let q: [f64; 4] = std::array::from_fn(|i| ka * a[i] + kb * b[i]);
    let n = (q.iter().map(|v| v * v).sum::<f64>()).sqrt();
    if n > 0.0 {
        q.map(|v| v / n)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// `(u, s, v)` of [`svd3`].
type Svd = ([[f64; 3]; 3], [f64; 3], [[f64; 3]; 3]);

/// Singular value decomposition `a = u · diag(s) · v` (row form; `u`, `v` proper
/// rotations; one `s` may be negative for a mirror), by Jacobi on `aᵀa`.
#[allow(clippy::needless_range_loop)]
fn svd3(a: &[[f64; 3]; 3]) -> Option<Svd> {
    // a = P Σ Q with P, Q orthogonal: Q's rows are the eigenvectors of aᵀa, P's columns
    // a · Q's rows / σ.
    let mut ata = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            ata[i][j] = (0..3).map(|k| a[k][i] * a[k][j]).sum();
        }
    }
    let (evals, evecs) = jacobi_eigen(ata)?;
    // q rows = eigenvectors (sorted by eigenvalue, descending).
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&x, &y| evals[y].total_cmp(&evals[x]));
    let mut q = [[0.0; 3]; 3];
    let mut s = [0.0; 3];
    for (r, &k) in idx.iter().enumerate() {
        q[r] = [evecs[0][k], evecs[1][k], evecs[2][k]];
        s[r] = evals[k].max(0.0).sqrt();
    }
    if det3(&q) < 0.0 {
        q[2] = q[2].map(|v| -v);
    }
    // p columns: a · q_rᵀ / s_r.
    let mut p = [[0.0; 3]; 3];
    for r in 0..3 {
        if s[r] > 1e-12 {
            for i in 0..3 {
                p[i][r] = (0..3).map(|k| a[i][k] * q[r][k]).sum::<f64>() / s[r];
            }
        }
    }
    // Complete rank-deficient columns to an orthonormal basis.
    for r in 0..3 {
        if s[r] <= 1e-12 {
            let (c0, c1) = ((r + 1) % 3, (r + 2) % 3);
            let col = |m: &[[f64; 3]; 3], c: usize| [m[0][c], m[1][c], m[2][c]];
            let (x, y) = (col(&p, c0), col(&p, c1));
            let mut n = [
                x[1] * y[2] - x[2] * y[1],
                x[2] * y[0] - x[0] * y[2],
                x[0] * y[1] - x[1] * y[0],
            ];
            let l = (n.iter().map(|v| v * v).sum::<f64>()).sqrt();
            if l < 1e-9 {
                n = [0.0; 3];
                n[r] = 1.0;
            } else {
                n = n.map(|v| v / l);
            }
            for i in 0..3 {
                p[i][r] = n[i];
            }
        }
    }
    if det3(&p) < 0.0 {
        // A mirror: carried by the smallest singular value's sign.
        for i in 0..3 {
            p[i][2] = -p[i][2];
        }
        s[2] = -s[2];
    }
    // a = p · diag(s) · q.
    let check = |i: usize, j: usize| (0..3).map(|k| p[i][k] * s[k] * q[k][j]).sum::<f64>();
    let ok = (0..3)
        .all(|i| (0..3).all(|j| (check(i, j) - a[i][j]).abs() < 1e-6 * (1.0 + a[i][j].abs())));
    ok.then_some((p, s, q))
}

/// Eigen decomposition of a symmetric 3×3 matrix (cyclic Jacobi). Returns the
/// eigenvalues and the eigenvectors as columns.
#[allow(clippy::needless_range_loop)]
fn jacobi_eigen(mut a: [[f64; 3]; 3]) -> Option<([f64; 3], [[f64; 3]; 3])> {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..64 {
        let off = a[0][1].abs() + a[0][2].abs() + a[1][2].abs();
        if off < 1e-15 {
            break;
        }
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q].abs() < 1e-300 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let t = if theta == 0.0 { 1.0 } else { t };
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            for k in 0..3 {
                let (akp, akq) = (a[k][p], a[k][q]);
                a[k][p] = c * akp - s * akq;
                a[k][q] = s * akp + c * akq;
            }
            for k in 0..3 {
                let (apk, aqk) = (a[p][k], a[q][k]);
                a[p][k] = c * apk - s * aqk;
                a[q][k] = s * apk + c * aqk;
            }
            for k in 0..3 {
                let (vkp, vkq) = (v[k][p], v[k][q]);
                v[k][p] = c * vkp - s * vkq;
                v[k][q] = s * vkp + c * vkq;
            }
        }
    }
    let e = [a[0][0], a[1][1], a[2][2]];
    e.iter().all(|x| x.is_finite()).then_some((e, v))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Xf, b: &Xf) -> bool {
        a.m.iter()
            .flatten()
            .zip(b.m.iter().flatten())
            .all(|(x, y)| (x - y).abs() < 1e-9)
    }

    #[test]
    fn trs_round_trips_and_composes_like_gltf() {
        let q = [0.1, 0.7, -0.2, 0.5];
        let n = (q.iter().map(|v| v * v).sum::<f64>()).sqrt();
        let q = q.map(|v| v / n);
        let x = Xf::from_trs([1.0, 2.0, 3.0], q, [2.0, 0.5, 1.5]);
        let t = x.to_trs().unwrap();
        assert!(close(&t.to_xf(), &x));
        // Row vectors: the scale applies first, the translation last.
        let p = x.point([1.0, 0.0, 0.0]);
        let r = quat_to_rows(q);
        let expect = [
            2.0 * r[0][0] + 1.0,
            2.0 * r[0][1] + 2.0,
            2.0 * r[0][2] + 3.0,
        ];
        assert!((0..3).all(|i| (p[i] - expect[i]).abs() < 1e-12));
        assert!(close(&x.then(&x.inverse().unwrap()), &Xf::IDENTITY));
    }

    #[test]
    fn shear_splits_into_two_nodes() {
        // A rotation followed by a non-uniform scale (squash).
        let r = Xf::from_trs([0.0; 3], [0.0, 0.0, 0.38268343, 0.92387953], [1.0; 3]);
        let s = Xf::from_trs([4.0, 5.0, 6.0], [0.0, 0.0, 0.0, 1.0], [1.0, 0.25, 1.0]);
        let m = r.then(&s);
        assert!(m.to_trs().is_none());
        let (inner, outer) = m.split_shear().unwrap();
        assert!(close(&inner.to_xf().then(&outer.to_xf()), &m));
        // Mirrors and singular matrices.
        let mut mirror = m;
        mirror.m[1] = mirror.m[1].map(|v| -v);
        let (i, o) = mirror.split_shear().unwrap();
        assert!(close(&i.to_xf().then(&o.to_xf()), &mirror));
        let flat = Xf::from_trs([0.0; 3], [0.0, 0.0, 0.0, 1.0], [1.0, 0.0, 1.0]);
        let (i, o) = r.then(&flat).split_shear().unwrap();
        assert!(close(&i.to_xf().then(&o.to_xf()), &r.then(&flat)));
    }
}
