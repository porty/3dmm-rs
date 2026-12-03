//! The FBX object graph over the node tree: objects by id, connections, `Properties70`
//! with the `Definitions` templates' defaults, node transforms (the FBX SDK's pivot and
//! pre/post-rotation chain) and animation curves.

use std::collections::HashMap;

use mm_core::{Error, Result};

use super::tree::{Document, Node, Prop};
use crate::xf::Xf;

/// FBX time units per second (`KTime`).
pub const KTIME_PER_SECOND: f64 = 46_186_158_000.0;

fn bad(m: impl Into<String>) -> Error {
    Error::invalid(format!("FBX: {}", m.into()))
}

/// A property value from `Properties70` (`P: name, type, label, flags, values…`).
#[derive(Debug, Clone, PartialEq)]
pub struct Property<'a> {
    pub ty: &'a str,
    pub flags: &'a str,
    pub values: &'a [Prop],
}

impl Property<'_> {
    pub fn f64(&self) -> Option<f64> {
        self.values.first().and_then(Prop::as_f64)
    }
    pub fn i64(&self) -> Option<i64> {
        self.values.first().and_then(Prop::as_i64)
    }
    pub fn vec3(&self) -> Option<[f64; 3]> {
        let v: Vec<f64> = self.values.iter().filter_map(Prop::as_f64).collect();
        (v.len() >= 3).then(|| [v[0], v[1], v[2]])
    }
    pub fn str(&self) -> Option<&str> {
        self.values.first().and_then(Prop::as_str)
    }
}

/// A `Properties70` block, by name.
#[derive(Debug, Clone, Default)]
pub struct Props<'a> {
    map: HashMap<&'a str, Property<'a>>,
    /// In file order: user properties become glTF extras in this order.
    order: Vec<&'a str>,
}

impl<'a> Props<'a> {
    pub fn read(n: Option<&'a Node>) -> Props<'a> {
        let mut p = Props::default();
        let Some(n) = n else {
            return p;
        };
        for c in n.children_named("P") {
            let s = |i: usize| c.prop(i).and_then(Prop::as_str).unwrap_or("");
            let Some(name) = c.prop(0).and_then(Prop::as_str) else {
                continue;
            };
            let prop = Property {
                ty: s(1),
                flags: s(3),
                values: c.props.get(4..).unwrap_or(&[]),
            };
            if p.map.insert(name, prop).is_none() {
                p.order.push(name);
            }
        }
        p
    }

    pub fn get(&self, name: &str) -> Option<&Property<'a>> {
        self.map.get(name)
    }

    /// User-defined properties (flag `U`), in file order.
    pub fn user(&self) -> impl Iterator<Item = (&'a str, &Property<'a>)> + '_ {
        self.order
            .iter()
            .filter_map(|n| self.map.get(n).map(|p| (*n, p)))
            .filter(|(_, p)| p.flags.contains('U'))
    }
}

/// One object of the `Objects` section.
#[derive(Debug, Clone)]
pub struct Object<'a> {
    pub id: i64,
    /// The record name: `Model`, `Geometry`, `Material`, `Deformer`, …
    pub kind: &'a str,
    /// The object's name (without its class).
    pub name: String,
    /// The subclass: `Mesh`, `LimbNode`, `Null`, `Skin`, `Cluster`, `Camera`, …
    pub sub: String,
    pub node: &'a Node,
    pub props: Props<'a>,
}

/// A connection: `child` → `parent`, with the parent's property for `OP`.
#[derive(Debug, Clone)]
pub struct Link<'a> {
    pub child: i64,
    pub parent: i64,
    pub property: Option<&'a str>,
}

/// The object graph of a document.
pub struct Scene<'a> {
    pub doc: &'a Document,
    pub objects: Vec<Object<'a>>,
    pub by_id: HashMap<i64, usize>,
    /// Connections whose child is this object, in file order (its parents).
    pub up: HashMap<i64, Vec<Link<'a>>>,
    /// Connections whose parent is this object, in file order (its children).
    pub down: HashMap<i64, Vec<Link<'a>>>,
    /// `Definitions` property templates by object record name (`Model`, `Material`…).
    templates: HashMap<String, Props<'a>>,
    pub settings: Props<'a>,
}

/// `Name\0\x01Class` (binary) or `Class::Name` (ASCII) → the name.
pub fn object_name(raw: &str) -> String {
    if let Some((name, _class)) = raw.split_once("\u{0}\u{1}") {
        return name.to_string();
    }
    match raw.split_once("::") {
        Some((_class, name)) => name.to_string(),
        None => raw.to_string(),
    }
}

impl<'a> Scene<'a> {
    /// The application that wrote the file (`SceneInfo`'s `Original|ApplicationName`,
    /// e.g. "Unreal Engine", "Blender (stable FBX IO)").
    pub fn application(&self) -> Option<&'a str> {
        let props = self
            .doc
            .root("FBXHeaderExtension")?
            .child("SceneInfo")?
            .child("Properties70")?;
        props
            .children
            .iter()
            .find(|p| p.prop(0).and_then(Prop::as_str) == Some("Original|ApplicationName"))?
            .prop(4)
            .and_then(Prop::as_str)
    }

    pub fn new(doc: &'a Document) -> Result<Scene<'a>> {
        let mut objects = Vec::new();
        let mut by_id = HashMap::new();
        if let Some(objs) = doc.root("Objects") {
            for n in &objs.children {
                let Some(id) = n.prop(0).and_then(Prop::as_i64) else {
                    continue;
                };
                let name = object_name(n.prop(1).and_then(Prop::as_str).unwrap_or(""));
                let sub = n.prop(2).and_then(Prop::as_str).unwrap_or("").to_string();
                if by_id.insert(id, objects.len()).is_some() {
                    return Err(bad(format!("two objects with id {id}")));
                }
                objects.push(Object {
                    id,
                    kind: n.name.as_str(),
                    name,
                    sub,
                    node: n,
                    props: Props::read(n.child("Properties70")),
                });
            }
        }
        let mut up: HashMap<i64, Vec<Link<'a>>> = HashMap::new();
        let mut down: HashMap<i64, Vec<Link<'a>>> = HashMap::new();
        if let Some(conns) = doc.root("Connections") {
            for c in conns.children_named("C") {
                let kind = c.prop(0).and_then(Prop::as_str).unwrap_or("");
                let (Some(child), Some(parent)) = (
                    c.prop(1).and_then(Prop::as_i64),
                    c.prop(2).and_then(Prop::as_i64),
                ) else {
                    continue;
                };
                let property = match kind {
                    "OP" | "PP" => c.prop(3).and_then(Prop::as_str),
                    _ => None,
                };
                let l = Link {
                    child,
                    parent,
                    property,
                };
                up.entry(child).or_default().push(l.clone());
                down.entry(parent).or_default().push(l);
            }
        }
        let mut templates = HashMap::new();
        if let Some(defs) = doc.root("Definitions") {
            for t in defs.children_named("ObjectType") {
                let Some(kind) = t.prop(0).and_then(Prop::as_str) else {
                    continue;
                };
                if let Some(pt) = t.child("PropertyTemplate") {
                    templates.insert(kind.to_string(), Props::read(pt.child("Properties70")));
                }
            }
        }
        let settings = Props::read(
            doc.root("GlobalSettings")
                .and_then(|g| g.child("Properties70")),
        );
        Ok(Scene {
            doc,
            objects,
            by_id,
            up,
            down,
            templates,
            settings,
        })
    }

    pub fn object(&self, id: i64) -> Option<&Object<'a>> {
        self.by_id.get(&id).map(|&i| &self.objects[i])
    }

    /// A property of an object, else its template's default.
    pub fn prop<'s>(&'s self, o: &'s Object<'a>, name: &str) -> Option<&'s Property<'a>> {
        o.props
            .get(name)
            .or_else(|| self.templates.get(o.kind).and_then(|t| t.get(name)))
    }

    pub fn f64(&self, o: &Object<'a>, name: &str, default: f64) -> f64 {
        self.prop(o, name)
            .and_then(Property::f64)
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    }

    pub fn i64(&self, o: &Object<'a>, name: &str, default: i64) -> i64 {
        self.prop(o, name)
            .and_then(Property::i64)
            .unwrap_or(default)
    }

    pub fn vec3(&self, o: &Object<'a>, name: &str, default: [f64; 3]) -> [f64; 3] {
        self.prop(o, name)
            .and_then(Property::vec3)
            .filter(|v| v.iter().all(|x| x.is_finite()))
            .unwrap_or(default)
    }

    /// Objects connected below `id` (its children), optionally of one record kind.
    pub fn children_of(&self, id: i64, kind: Option<&str>) -> Vec<(&Object<'a>, Option<&'a str>)> {
        self.down
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|l| self.object(l.child).map(|o| (o, l.property)))
            .filter(|(o, _)| kind.is_none_or(|k| o.kind == k))
            .collect()
    }

    /// Objects `id` is connected to (its parents), optionally of one record kind.
    pub fn parents_of(&self, id: i64, kind: Option<&str>) -> Vec<(&Object<'a>, Option<&'a str>)> {
        self.up
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|l| {
                if l.parent == 0 {
                    return None;
                }
                self.object(l.parent).map(|o| (o, l.property))
            })
            .filter(|(o, _)| kind.is_none_or(|k| o.kind == k))
            .collect()
    }

    /// A global setting.
    pub fn setting_i64(&self, name: &str, default: i64) -> i64 {
        self.settings
            .get(name)
            .and_then(Property::i64)
            .unwrap_or(default)
    }

    pub fn setting_f64(&self, name: &str, default: f64) -> f64 {
        self.settings
            .get(name)
            .and_then(Property::f64)
            .filter(|v| v.is_finite() && *v != 0.0)
            .unwrap_or(default)
    }
}

// --- Transforms ---------------------------------------------------------------------------

/// The local transform inputs of a `Model` (FBX SDK `FbxNode`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Local {
    pub t: [f64; 3],
    /// Euler angles in degrees.
    pub r: [f64; 3],
    pub s: [f64; 3],
    pub order: i64,
    pub pre: [f64; 3],
    pub post: [f64; 3],
    pub r_offset: [f64; 3],
    pub r_pivot: [f64; 3],
    pub s_offset: [f64; 3],
    pub s_pivot: [f64; 3],
    pub inherit: i64,
}

/// A row-form matrix (the crate's [`Xf`]: `p' = p · m`) from a rotation about one axis.
fn axis_rotation(axis: usize, deg: f64) -> Xf {
    let (s, c) = deg.to_radians().sin_cos();
    let mut m = Xf::IDENTITY;
    let (a, b) = match axis {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    // Column-vector R maps e_a → c e_a + s e_b, e_b → -s e_a + c e_b; the row form
    // stores the image of each basis vector as a row.
    m.m[a][a] = c;
    m.m[a][b] = s;
    m.m[b][a] = -s;
    m.m[b][b] = c;
    m
}

/// The rotation of Euler angles (degrees) in an FBX rotation order (`eEulerXYZ` = 0
/// applies X first, then Y, then Z; spheric XYZ, 6, is taken as XYZ).
pub fn euler(r: [f64; 3], order: i64) -> Xf {
    let seq: [usize; 3] = match order {
        1 => [0, 2, 1], // XZY
        2 => [1, 2, 0], // YZX
        3 => [1, 0, 2], // YXZ
        4 => [2, 0, 1], // ZXY
        5 => [2, 1, 0], // ZYX
        _ => [0, 1, 2], // XYZ
    };
    // Row form: applying A then B is A.then(B).
    let mut m = Xf::IDENTITY;
    for a in seq {
        m = m.then(&axis_rotation(a, r[a]));
    }
    m
}

fn translate(t: [f64; 3]) -> Xf {
    let mut m = Xf::IDENTITY;
    m.m[3] = t;
    m
}

fn scale(s: [f64; 3]) -> Xf {
    let mut m = Xf::IDENTITY;
    for k in 0..3 {
        m.m[k][k] = s[k];
    }
    m
}

fn neg(v: [f64; 3]) -> [f64; 3] {
    v.map(|x| -x)
}

impl Local {
    /// The local matrix: `T · Roff · Rp · Rpre · R · Rpost⁻¹ · Rp⁻¹ · Soff · Sp · S · Sp⁻¹`
    /// (column vectors, as the FBX SDK writes it), in row form.
    pub fn matrix(&self) -> Xf {
        let r = euler(self.r, self.order);
        let pre = euler(self.pre, 0);
        let post_inv = euler(self.post, 0).inverse().unwrap_or(Xf::IDENTITY);
        // Row form composes the other way round: the rightmost factor applies first.
        translate(neg(self.s_pivot))
            .then(&scale(self.s))
            .then(&translate(self.s_pivot))
            .then(&translate(self.s_offset))
            .then(&translate(neg(self.r_pivot)))
            .then(&post_inv)
            .then(&r)
            .then(&pre)
            .then(&translate(self.r_pivot))
            .then(&translate(self.r_offset))
            .then(&translate(self.t))
    }
}

impl<'a> Scene<'a> {
    /// A model's local transform inputs at rest.
    pub fn local(&self, o: &Object<'a>) -> Local {
        Local {
            t: self.vec3(o, "Lcl Translation", [0.0; 3]),
            r: self.vec3(o, "Lcl Rotation", [0.0; 3]),
            s: self.vec3(o, "Lcl Scaling", [1.0; 3]),
            order: self.i64(o, "RotationOrder", 0),
            pre: self.vec3(o, "PreRotation", [0.0; 3]),
            post: self.vec3(o, "PostRotation", [0.0; 3]),
            r_offset: self.vec3(o, "RotationOffset", [0.0; 3]),
            r_pivot: self.vec3(o, "RotationPivot", [0.0; 3]),
            s_offset: self.vec3(o, "ScalingOffset", [0.0; 3]),
            s_pivot: self.vec3(o, "ScalingPivot", [0.0; 3]),
            inherit: self.i64(o, "InheritType", 1),
        }
    }

    /// A model's geometric transform (applies to its own geometry, not its children).
    pub fn geometric(&self, o: &Object<'a>) -> Xf {
        let t = self.vec3(o, "GeometricTranslation", [0.0; 3]);
        let r = self.vec3(o, "GeometricRotation", [0.0; 3]);
        let s = self.vec3(o, "GeometricScaling", [1.0; 3]);
        scale(s).then(&euler(r, 0)).then(&translate(t))
    }
}

/// A 16-number FBX matrix (column-major, column vectors) in row form.
pub fn matrix16(v: &[f64]) -> Option<Xf> {
    if v.len() < 16 || v[..16].iter().any(|x| !x.is_finite()) {
        return None;
    }
    let c: [f64; 16] = std::array::from_fn(|k| v[k]);
    Some(Xf::from_column_major(&c))
}

// --- Animation curves -------------------------------------------------------------------

/// An `AnimationCurve`: keys with their interpolation.
#[derive(Debug, Clone, Default)]
pub struct Curve {
    /// Seconds.
    pub times: Vec<f64>,
    pub values: Vec<f64>,
    pub keys: Vec<Key>,
    pub default: f64,
}

/// What a key does until the next one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Interp {
    /// Hold the value (or jump to the next one at once: `eConstantNext`).
    Constant {
        next: bool,
    },
    Linear,
    /// A cubic Bézier in (time, value): slopes in value per second and weights as
    /// fractions of the interval (1/3 when unweighted, which is Hermite).
    Cubic {
        right_slope: f64,
        next_left_slope: f64,
        right_weight: f64,
        next_left_weight: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub interp: Interp,
}

const INTERP_CONSTANT: i64 = 0x2;
const INTERP_LINEAR: i64 = 0x4;
const INTERP_CUBIC: i64 = 0x8;
const CONSTANT_NEXT: i64 = 0x100;
const WEIGHTED_RIGHT: i64 = 0x0100_0000;
const WEIGHTED_NEXT_LEFT: i64 = 0x0200_0000;

impl Curve {
    /// Read a curve; `max_keys` bounds what it may hold.
    pub fn read(n: &Node, max_keys: usize) -> Result<Curve> {
        let arr = |name: &str| n.child(name).and_then(|c| c.prop(0));
        let times: Vec<f64> = arr("KeyTime")
            .and_then(Prop::to_i64s)
            .unwrap_or_default()
            .into_iter()
            .map(|t| t as f64 / KTIME_PER_SECOND)
            .collect();
        let values = arr("KeyValueFloat")
            .and_then(Prop::to_f64s)
            .unwrap_or_default();
        if times.len() != values.len() {
            return Err(bad(format!(
                "an animation curve with {} key times and {} values",
                times.len(),
                values.len()
            )));
        }
        if times.len() > max_keys {
            return Err(Error::too_large("FBX: too many animation keys"));
        }
        if times.iter().chain(&values).any(|v| !v.is_finite()) {
            return Err(bad("an animation key that is not finite"));
        }
        if times.windows(2).any(|w| w[1] < w[0]) {
            return Err(bad("animation key times out of order"));
        }
        let flags = arr("KeyAttrFlags")
            .and_then(Prop::to_i64s)
            .unwrap_or_default();
        let data = arr("KeyAttrDataFloat").and_then(|p| match p {
            Prop::F32Array(v) => Some(v.clone()),
            // Stored as floats; an ASCII file's integers are the floats' bit patterns.
            Prop::I32Array(v) => Some(v.iter().map(|&b| f32::from_bits(b as u32)).collect()),
            Prop::I64Array(v) => Some(v.iter().map(|&b| f32::from_bits(b as u32)).collect()),
            Prop::F64Array(v) => Some(v.iter().map(|&b| b as f32).collect()),
            _ => None,
        });
        let data = data.unwrap_or_default();
        let refs = arr("KeyAttrRefCount")
            .and_then(Prop::to_i64s)
            .unwrap_or_default();
        // Attribute runs: attribute a holds for refs[a] keys.
        let mut keys = Vec::with_capacity(times.len());
        let mut a = 0usize;
        let mut left = refs.first().copied().unwrap_or(i64::MAX);
        for _ in 0..times.len() {
            while left <= 0 && a + 1 < refs.len() {
                a += 1;
                left = refs[a];
            }
            left -= 1;
            let f = flags
                .get(a)
                .or(flags.last())
                .copied()
                .unwrap_or(INTERP_CUBIC);
            let d = |k: usize| {
                data.get(a * 4 + k)
                    .map(|&x| f64::from(x))
                    .filter(|x| x.is_finite())
                    .unwrap_or(0.0)
            };
            let interp = if f & INTERP_CONSTANT != 0 {
                Interp::Constant {
                    next: f & CONSTANT_NEXT != 0,
                }
            } else if f & INTERP_LINEAR != 0 {
                Interp::Linear
            } else {
                // Weights: two 16-bit fixed-point fractions (/ 9999) in the third
                // float's bits.
                let bits = data.get(a * 4 + 2).map_or(0, |x| x.to_bits());
                let w = |v: u32, on: bool| {
                    let w = f64::from(v & 0xffff) / 9999.0;
                    if on && w > 0.0 && w <= 1.0 {
                        w
                    } else {
                        1.0 / 3.0
                    }
                };
                Interp::Cubic {
                    right_slope: d(0),
                    next_left_slope: d(1),
                    right_weight: w(bits, f & WEIGHTED_RIGHT != 0),
                    next_left_weight: w(bits >> 16, f & WEIGHTED_NEXT_LEFT != 0),
                }
            };
            keys.push(Key { interp });
        }
        let default = n
            .child("Default")
            .and_then(|d| d.prop(0))
            .and_then(Prop::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(values.first().copied().unwrap_or(0.0));
        Ok(Curve {
            times,
            values,
            keys,
            default,
        })
    }

    /// The value at `t` seconds (held before the first key and after the last).
    pub fn eval(&self, t: f64) -> f64 {
        let n = self.times.len();
        if n == 0 {
            return self.default;
        }
        if t <= self.times[0] {
            return self.values[0];
        }
        if t >= self.times[n - 1] {
            return self.values[n - 1];
        }
        // The last key at or before t.
        let i = self.times.partition_point(|&k| k <= t) - 1;
        let (t0, t1) = (self.times[i], self.times[i + 1]);
        let (v0, v1) = (self.values[i], self.values[i + 1]);
        let dt = t1 - t0;
        if dt <= 0.0 {
            return v1;
        }
        let u = (t - t0) / dt;
        match self.keys[i].interp {
            Interp::Constant { next } => {
                if next {
                    v1
                } else {
                    v0
                }
            }
            Interp::Linear => v0 + (v1 - v0) * u,
            Interp::Cubic {
                right_slope,
                next_left_slope,
                right_weight,
                next_left_weight,
            } => {
                // Control points in (time, value).
                let x1 = right_weight * dt;
                let y1 = v0 + right_slope * x1;
                let x2 = dt - next_left_weight * dt;
                let y2 = v1 - next_left_slope * next_left_weight * dt;
                let bez = |p0: f64, p1: f64, p2: f64, p3: f64, s: f64| {
                    let r = 1.0 - s;
                    r * r * r * p0 + 3.0 * r * r * s * p1 + 3.0 * r * s * s * p2 + s * s * s * p3
                };
                // Solve x(s) = t − t0 (x is monotonic for weights in (0, 1]).
                let target = t - t0;
                let (mut lo, mut hi) = (0.0f64, 1.0f64);
                let mut s = u;
                for _ in 0..48 {
                    let x = bez(0.0, x1, x2, dt, s);
                    if (x - target).abs() < 1e-9 * dt.max(1e-9) {
                        break;
                    }
                    if x < target {
                        lo = s;
                    } else {
                        hi = s;
                    }
                    s = 0.5 * (lo + hi);
                }
                bez(v0, y1, y2, v1, s)
            }
        }
    }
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
    fn euler_orders_apply_the_first_axis_first() {
        // XYZ: X first. A point on +Y turned 90° about X goes to +Z, then 90° about Z
        // leaves it there.
        let m = euler([90.0, 0.0, 90.0], 0);
        let p = m.point([0.0, 1.0, 0.0]);
        assert!((p[2] - 1.0).abs() < 1e-12, "{p:?}");
        // ZYX: Z first: +Y → −X, then X leaves it.
        let m = euler([90.0, 0.0, 90.0], 5);
        let p = m.point([0.0, 1.0, 0.0]);
        assert!((p[0] + 1.0).abs() < 1e-12, "{p:?}");
    }

    #[test]
    fn pivots_rotate_about_the_pivot() {
        let l = Local {
            t: [0.0; 3],
            r: [0.0, 0.0, 90.0],
            s: [1.0; 3],
            order: 0,
            pre: [0.0; 3],
            post: [0.0; 3],
            r_offset: [0.0; 3],
            r_pivot: [1.0, 0.0, 0.0],
            s_offset: [0.0; 3],
            s_pivot: [0.0; 3],
            inherit: 1,
        };
        // The pivot stays where it is.
        let p = l.matrix().point([1.0, 0.0, 0.0]);
        assert!((p[0] - 1.0).abs() < 1e-12 && p[1].abs() < 1e-12, "{p:?}");
        // Pre-rotation then rotation equals the composition.
        let l2 = Local {
            r_pivot: [0.0; 3],
            pre: [0.0, 0.0, 90.0],
            r: [90.0, 0.0, 0.0],
            ..l
        };
        let want = euler([90.0, 0.0, 0.0], 0).then(&euler([0.0, 0.0, 90.0], 0));
        assert!(close(&l2.matrix(), &want));
    }

    fn curve(times: &[f64], values: &[f64], interp: Interp) -> Curve {
        Curve {
            times: times.to_vec(),
            values: values.to_vec(),
            keys: vec![Key { interp }; times.len()],
            default: 0.0,
        }
    }

    #[test]
    fn curves_interpolate() {
        let c = curve(&[0.0, 1.0], &[0.0, 10.0], Interp::Linear);
        assert_eq!(c.eval(0.25), 2.5);
        assert_eq!(c.eval(-1.0), 0.0);
        assert_eq!(c.eval(2.0), 10.0);
        let c = curve(&[0.0, 1.0], &[0.0, 10.0], Interp::Constant { next: false });
        assert_eq!(c.eval(0.9), 0.0);
        // Hermite with the slope of the line is the line.
        let c = curve(
            &[0.0, 2.0],
            &[0.0, 10.0],
            Interp::Cubic {
                right_slope: 5.0,
                next_left_slope: 5.0,
                right_weight: 1.0 / 3.0,
                next_left_weight: 1.0 / 3.0,
            },
        );
        assert!((c.eval(0.5) - 2.5).abs() < 1e-9);
        // Flat tangents: smoothstep, 0.5 at the middle, below the line before it.
        let c = curve(
            &[0.0, 1.0],
            &[0.0, 1.0],
            Interp::Cubic {
                right_slope: 0.0,
                next_left_slope: 0.0,
                right_weight: 1.0 / 3.0,
                next_left_weight: 1.0 / 3.0,
            },
        );
        assert!((c.eval(0.5) - 0.5).abs() < 1e-9);
        let s = 0.25f64;
        assert!((c.eval(s) - (3.0 * s * s - 2.0 * s * s * s)).abs() < 1e-9);
    }
}
