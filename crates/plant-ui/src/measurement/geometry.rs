//! All geometry in this module uses design millimetres (east, north, up).
use glam::{DMat3, DVec3 as V};
use serde::{Deserialize, Serialize};

pub type P = [f64; 3];
pub type Triangle = [P; 3];

pub fn design([x, y, z]: [f32; 3]) -> P {
    [x as f64, -f64::from(z), y as f64]
}
pub fn viewer([x, y, z]: P) -> [f32; 3] {
    [x as f32, z as f32, -y as f32]
}
pub fn distance(a: P, b: P) -> f64 {
    V::from(a).distance(b.into())
}
/// Compass convention shared by the angle and distance reports.
/// Use the dominant horizontal axis first, then the inclination.
pub fn compass(p: P) -> String {
    let Some(v) = V::from(p).try_normalize() else {
        return "—".into();
    };
    let [x, y, z] = v.to_array().map(|n| if n.abs() < 1e-10 { 0. } else { n });
    let (u, w, h) = (
        if x < 0. { "W" } else { "E" },
        if y < 0. { "S" } else { "N" },
        if z < 0. { "D" } else { "U" },
    );
    let format_angle = |deg: f64| {
        let places = (5. - deg.abs().max(1e-9).log10().floor()).clamp(0., 12.) as usize;
        format!("{deg:.places$}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    };
    let horizontal = x.hypot(y);
    if horizontal < 1e-10 {
        return h.into();
    }
    let mut text = if x == 0. {
        w.into()
    } else if y == 0. {
        u.into()
    } else if x.abs() > y.abs() {
        format!(
            "{u} {} {w}",
            format_angle(y.abs().atan2(x.abs()).to_degrees())
        )
    } else {
        format!(
            "{w} {} {u}",
            format_angle(x.abs().atan2(y.abs()).to_degrees())
        )
    };
    if z != 0. {
        text.push_str(&format!(
            " {} {h}",
            format_angle(z.abs().atan2(horizontal).to_degrees())
        ))
    }
    text
}
pub fn valid(a: P) -> bool {
    a.iter().all(|n| n.is_finite() && (*n as f32).is_finite())
}
fn unit(v: V) -> Result<V, String> {
    v.try_normalize()
        .filter(|_| v.length() > 1e-9)
        .ok_or_else(|| "两点重合或方向无效，请重选".into())
}
fn clean(v: V) -> V {
    V::from(v.to_array().map(|x| if x.abs() < 1e-6 { 0. } else { x })).normalize_or_zero()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub name: String,
    pub origin: P,
    pub axes: [P; 3],
    pub section: Option<[P; 3]>,
    pub gensec: bool,
}
impl Default for Frame {
    fn default() -> Self {
        Self {
            name: "世界坐标系".into(),
            origin: [0.; 3],
            axes: DMat3::IDENTITY.to_cols_array_2d(),
            section: None,
            gensec: false,
        }
    }
}
impl Frame {
    pub fn from_matrix(name: String, a: &[f64], gensec: bool) -> Result<Self, String> {
        if a.len() != 16
            || !a.iter().all(|n| n.is_finite())
            || (a[15] - 1.).abs() > 1e-6
            || [3, 7, 11].iter().any(|&i| a[i].abs() > 1e-6)
        {
            return Err("参考系变换矩阵无效".into());
        }
        let col = |i: usize| unit(V::from_slice(&a[i..i + 3]));
        let (x, y, z) = (col(0)?, col(4)?, col(8)?);
        if x.cross(y).dot(z) <= 0. {
            return Err("参考轴奇异或为左手系".into());
        }
        if x.dot(y).abs().max(y.dot(z).abs()).max(x.dot(z).abs()) > 1e-4 {
            return Err("参考轴不正交".into());
        }
        Ok(Self {
            name,
            origin: [a[12], a[13], a[14]],
            axes: [x.into(), y.into(), z.into()],
            section: None,
            gensec,
        })
    }
    pub fn point(&self, p: P) -> P {
        let d = V::from(p) - V::from(self.origin);
        self.axes.map(|axis| d.dot(axis.into()))
    }
    pub fn offsets(&self, a: P, b: P) -> P {
        let d = V::from(b) - V::from(a);
        self.section.unwrap_or(self.axes).map(|axis| {
            let x = d.dot(axis.into());
            if self.gensec { x.abs() } else { x }
        })
    }
    pub fn direction(&self, a: P, b: P) -> Option<P> {
        let d = if self.gensec {
            V::from(b) - V::from(a)
        } else {
            V::from(self.offsets(a, b))
        };
        d.try_normalize().map(Into::into)
    }
    /// Fit the cross-section X and Y directions from catalogue offsets and
    /// world starts, retaining the placement axes if the samples disagree.
    pub fn fit_section(&mut self, samples: &[([f64; 2], P, P)]) {
        let Some(&(base, p, z)) = samples.first() else {
            return;
        };
        let Some(z) = V::from(z).try_normalize() else {
            return;
        };
        let mut x = V::ZERO;
        for &(uv, start, dir) in samples {
            if V::from(dir).normalize_or_zero().cross(z).length() > 1e-6 {
                return;
            }
            let d = V::from(start) - V::from(p);
            x += d * (uv[0] - base[0]) - z.cross(d) * (uv[1] - base[1]);
        }
        let Some(x) = (x - z * x.dot(z)).try_normalize() else {
            return;
        };
        let y = z.cross(x);
        for &(uv, start, _) in samples {
            let d = V::from(start) - V::from(p);
            if (x * (uv[0] - base[0]) + y * (uv[1] - base[1]) - d).length()
                > 1e-6 * d.length().max(1.)
            {
                return;
            }
        }
        self.section = Some([x.into(), y.into(), z.into()]);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Geometry {
    #[default]
    Point,
    Line(P, P),
    Plane(P, P),
    Arc {
        center: P,
        rim: P,
        normal: P,
    },
}
impl Geometry {
    pub fn valid(self) -> bool {
        match self {
            Self::Point => true,
            Self::Line(a, b) => valid(a) && valid(b) && distance(a, b) > 1e-9,
            Self::Plane(a, n) => valid(a) && valid(n) && V::from(n).length() > 1e-9,
            Self::Arc {
                center,
                rim,
                normal,
            } => Self::Plane(center, normal).valid() && Self::Line(center, rim).valid(),
        }
    }
    pub fn flat(self) -> Self {
        if let Self::Arc { center, normal, .. } = self {
            Self::Plane(center, normal)
        } else {
            self
        }
    }
    pub fn foot(self, p: P) -> Result<P, String> {
        let p = V::from(p);
        Ok(match self.flat() {
            Self::Line(a, b) => {
                let a = V::from(a);
                let d = unit(V::from(b) - a)?;
                a + d * (p - a).dot(d)
            }
            Self::Plane(a, n) => {
                let n = unit(n.into())?;
                p - n * (p - V::from(a)).dot(n)
            }
            _ => return Err("请选择轴线或平面".into()),
        }
        .into())
    }
    pub fn control(self, ray: (P, P)) -> Result<P, String> {
        let (o, d) = (V::from(ray.0), unit(ray.1.into())?);
        match self.flat() {
            Self::Line(a, b) => Ok(lines(a.into(), unit(V::from(b) - V::from(a))?, o, d, 1e-9)?
                .0
                .into()),
            Self::Plane(p, n) => Ok(line_plane(o, d, p.into(), unit(n.into())?, 1e-9)?.into()),
            _ => Err("没有可用方向".into()),
        }
    }
    pub fn transformed(self, m: glam::DMat4) -> Self {
        let point = |p: P| m.transform_point3(p.into()).to_array();
        let normal = |p: P| {
            m.inverse()
                .transpose()
                .transform_vector3(p.into())
                .normalize_or_zero()
                .to_array()
        };
        match self {
            Self::Line(a, b) => Self::Line(point(a), point(b)),
            Self::Plane(a, n) => Self::Plane(point(a), normal(n)),
            Self::Arc {
                center,
                rim,
                normal: n,
            } => Self::Arc {
                center: point(center),
                rim: point(rim),
                normal: normal(n),
            },
            Self::Point => Self::Point,
        }
    }
}
fn lines(a: V, u: V, b: V, v: V, eps: f64) -> Result<(V, V), String> {
    let n = u.cross(v);
    if n.length() <= eps {
        return Err("两线平行，请重选第二条线".into());
    }
    let t = (b - a).cross(v).dot(n) / n.length_squared();
    let p = a + t * u;
    Ok((p, b + v * (p - b).dot(v)))
}
fn line_plane(a: V, u: V, b: V, n: V, eps: f64) -> Result<V, String> {
    let cos = u.dot(n);
    if cos.abs() <= eps {
        return Err("直线与平面平行，请重选".into());
    }
    Ok(a + u * (b - a).dot(n) / cos)
}
fn plane_line(p: V, n: V, q: V, m: V) -> Result<Geometry, String> {
    let v = n.cross(m);
    if v.length() < 1e-9 {
        return Err("两平面平行，无法确定交线".into());
    }
    let a = p + v.cross(n) * ((q - p).dot(m) / v.length_squared());
    Ok(Geometry::Line(a.into(), (a + v.normalize()).into()))
}
/// A plane pair supplies a line to the third sub-pick. For skew lines E3D
/// resolves the point on the first line, not the midpoint between both lines.
pub fn intersect(a: Geometry, b: Geometry, near: P) -> Result<Crossing, String> {
    use Geometry::*;
    let hit = match (a, b) {
        (Plane(p, n), Plane(q, m)) => {
            return plane_line(p.into(), unit(n.into())?, q.into(), unit(m.into())?)
                .map(Crossing::NeedThird);
        }
        (Line(p, q), Line(r, s)) => {
            lines(
                p.into(),
                unit(V::from(q) - V::from(p))?,
                r.into(),
                unit(V::from(s) - V::from(r))?,
                1e-9,
            )?
            .0
        }
        (Line(p, q), Plane(o, n)) | (Plane(o, n), Line(p, q)) => line_plane(
            p.into(),
            unit(V::from(q) - V::from(p))?,
            o.into(),
            unit(n.into())?,
            1e-9,
        )?,
        (
            Arc {
                center,
                rim,
                normal,
            },
            other,
        )
        | (
            other,
            Arc {
                center,
                rim,
                normal,
            },
        ) => {
            let c = V::from(center);
            let r = c.distance(rim.into());
            let n = unit(normal.into())?;
            let line = match other {
                Line(..) => other,
                Plane(p, m) => plane_line(c, n, p.into(), unit(m.into())?)?,
                Arc {
                    center: o,
                    rim: w,
                    normal: m,
                } => {
                    let v = V::from(o) - c;
                    let t = v.length();
                    let x = unit(v)?;
                    if n.cross(unit(m.into())?).length() > 1e-6 || v.dot(n).abs() > 1e-5 {
                        return Err("两弧不共面，请换一项".into());
                    }
                    let foot = c + x * ((t * t + r * r - distance(o, w).powi(2)) / (2. * t));
                    Line(foot.into(), (foot + n.cross(x)).into())
                }
                Point => return Err("此项无法求交".into()),
            };
            let Line(p, q) = line else { unreachable!() };
            let d = unit(V::from(q) - V::from(p))?;
            // The positioning tool intersects the line's projection, not its piercing point.
            let start = V::from(p) - n * (V::from(p) - c).dot(n);
            let projected = d - n * d.dot(n);
            let tol = 1e-9 * r.max(1000.);
            if projected.length() <= 1e-9 {
                if (start.distance(c) - r).abs() > tol {
                    return Err("所选项与弧没有交点".into());
                }
                start
            } else {
                let d = projected.normalize();
                let foot = start + d * (c - start).dot(d);
                let gap = foot.distance(c);
                if gap > r + tol {
                    return Err("所选项与弧没有交点".into());
                }
                let off = if gap >= r - tol {
                    V::ZERO
                } else {
                    d * (r * r - gap * gap).sqrt()
                };
                if (V::from(near) - foot).dot(d) < 0. {
                    foot - off
                } else {
                    foot + off
                }
            }
        }
        _ => return Err("此项无法求交，请选线、面或圆弧".into()),
    };
    if !hit.is_finite() {
        return Err("交点坐标无效".into());
    }
    Ok(Crossing::Position(hit.into()))
}

// A resolved hit and an intermediate line are distinct; position is never
// inferred from the caller's cursor after the intersection has been solved.
pub enum Crossing {
    Position(P),
    NeedThird(Geometry),
}

pub fn shortest(a: (Geometry, P), b: (Geometry, P)) -> Result<[P; 2], String> {
    use Geometry::*;
    let (u, v) = (a.0.flat(), b.0.flat());
    let eps = 0.01_f64.to_radians().sin();
    let pair = match (u, v) {
        (Point, Point) => [a.1, b.1],
        (Point, _) => [a.1, v.foot(a.1)?],
        (_, Point) => [u.foot(b.1)?, b.1],
        (Line(p, q), Line(r, s)) => {
            let x = unit(V::from(q) - V::from(p))?;
            let y = unit(V::from(s) - V::from(r))?;
            if x.cross(y).length() <= eps {
                let start = u.foot(a.1)?;
                [start, v.foot(start)?]
            } else {
                let (start, end) = lines(p.into(), x, r.into(), y, eps)?;
                [start.into(), end.into()]
            }
        }
        (Line(p, q), Plane(_, n)) | (Plane(_, n), Line(p, q)) => {
            if unit(V::from(q) - V::from(p))?.dot(unit(n.into())?).abs() > eps {
                return Err("直线穿过平面，最短距离为零".into());
            }
            let (line, at, plane) = if matches!(u, Line(..)) {
                (u, a.1, v)
            } else {
                (v, b.1, u)
            };
            let x = line.foot(at)?;
            [x, plane.foot(x)?]
        }
        (Plane(_, n), Plane(_, m)) => {
            if unit(n.into())?.cross(unit(m.into())?).length() > eps {
                return Err("两平面相交，最短距离为零".into());
            }
            let x = u.foot(a.1)?;
            [x, v.foot(x)?]
        }
        _ => unreachable!(),
    };
    if !pair.into_iter().all(valid) || distance(pair[0], pair[1]) <= 1e-6 {
        return Err("最短距离为零，请重选".into());
    }
    Ok(pair)
}

pub fn angle(root: P, a: P, b: P) -> Result<f64, String> {
    let (x, y) = (
        unit(V::from(a) - V::from(root))?,
        unit(V::from(b) - V::from(root))?,
    );
    if x.cross(y).length() < 1e-12 {
        return Err("三点共线，无法确定角度".into());
    }
    let (x, y) = (clean(x), clean(y));
    Ok((x.cross(y).length().atan2(x.dot(y)).to_degrees() * 1e5).round() / 1e5)
}
pub fn line_angle(a: (Geometry, P), b: (Geometry, P)) -> Result<([P; 3], f64), String> {
    use Geometry::*;
    let Line(p, q) = a.0 else {
        return Err("第一项请选择直线".into());
    };
    let u = unit(V::from(q) - V::from(p))?;
    let toward = |axis: V, d: V| if axis.dot(d) < 0. { -axis } else { axis };
    let eps = 0.01_f64.to_radians().sin();
    let (root, y, len) = match b.0.flat() {
        Line(r, s) => {
            let v = unit(V::from(s) - V::from(r))?;
            let (x, z) = lines(p.into(), u, r.into(), v, eps)?;
            (x, toward(v, V::from(b.1) - z), distance(r, s))
        }
        Plane(o, n) => {
            let n = unit(n.into())?;
            if [p, q]
                .iter()
                .all(|&at| (V::from(at) - V::from(o)).dot(n).abs() < 0.1)
            {
                let root = V::from(b.0.foot(p)?);
                return Ok((
                    [
                        root.into(),
                        (root + u * 100.).into(),
                        (root + u * 100.).into(),
                    ],
                    0.,
                ));
            }
            let x = line_plane(p.into(), u, o.into(), n, eps)?;
            let projected = u - u.dot(n) * n;
            (
                x,
                toward(
                    projected
                        .try_normalize()
                        .unwrap_or_else(|| n.any_orthonormal_vector()),
                    V::from(a.1) - x,
                ),
                projected.length() * distance(p, q),
            )
        }
        _ => return Err("第二项请选择直线或平面".into()),
    };
    let x = toward(u, V::from(a.1) - root);
    let t = (root - V::from(p)).dot(u);
    let r = if (0.0..=distance(p, q)).contains(&t) {
        0.5 * len.min(distance(p, q))
    } else {
        root.distance(p.into()).min(root.distance(q.into()))
    }
    .max(500.);
    let pts = [root.into(), (root + x * r).into(), (root + y * r).into()];
    Ok((pts, angle(pts[0], pts[1], pts[2])?))
}

fn closest_segment(a: V, b: V, p: V) -> V {
    let d = b - a;
    if d.length_squared() < 1e-18 {
        a
    } else {
        a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.)
    }
}
pub fn closest_triangle(tri: Triangle, p: P) -> P {
    let [a, b, c] = tri.map(V::from);
    let p = V::from(p);
    if let Some(n) = (b - a).cross(c - a).try_normalize() {
        let q = p - (p - a).dot(n) * n;
        if [(a, b), (b, c), (c, a)]
            .into_iter()
            .all(|(u, v)| (v - u).cross(q - u).dot(n) >= -1e-10)
        {
            return q.into();
        }
    }
    [(a, b), (b, c), (c, a)]
        .map(|(a, b)| closest_segment(a, b, p))
        .into_iter()
        .min_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p)))
        .unwrap()
        .into()
}
pub fn nearest(mesh: &[Triangle], p: P) -> Option<P> {
    mesh.iter()
        .map(|&tri| closest_triangle(tri, p))
        .filter(|&q| valid(q))
        .min_by(|&a, &b| distance(a, p).total_cmp(&distance(b, p)))
}
/// Bidirectional vertex seeds followed by alternating projections. This is
/// explicitly a sampled estimate and cannot establish mesh intersection.
pub fn sampled(a: &[Triangle], b: &[Triangle], p: P, q: Option<P>) -> Option<[P; 2]> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let mut best = None;
    let mut limit = f64::INFINITY;
    let mut update = |p, q| {
        let d = distance(p, q);
        if d < limit {
            limit = d;
            best = Some([p, q])
        }
    };
    for (src, dst, seed, flip) in [(a, b, Some(p), false), (b, a, q, true)] {
        let step = src.len().div_ceil(16).max(1);
        for s in seed
            .into_iter()
            .chain(src.iter().step_by(step).flat_map(|t| t.iter().copied()))
        {
            let t = nearest(dst, s)?;
            if flip { update(t, s) } else { update(s, t) }
        }
    }
    let mut pair = best?;
    for _ in 0..5 {
        let x = nearest(a, pair[1])?;
        let y = nearest(b, x)?;
        if distance(x, y) >= distance(pair[0], pair[1]) {
            break;
        }
        pair = [x, y];
    }
    Some(pair)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Geometry::*;
    const O: P = [0.; 3];
    const X: P = [1., 0., 0.];
    const Y: P = [0., 1., 0.];
    const Z: P = [0., 0., 1.];
    #[test]
    fn world_units_and_rotated_frame() {
        assert_eq!(design([1., 3., -2.]), [1., 2., 3.]);
        assert_eq!(viewer(design([4., 7., 1.])), [4., 7., 1.]);
        let mut f = Frame::from_matrix(
            "柱".into(),
            &[
                0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1., 0., 10., 20., 30., 1.,
            ],
            true,
        )
        .unwrap();
        assert_eq!(f.point([13., 24., 27.]), [4., -3., -3.]);
        f.fit_section(&[
            ([0., 0.], O, Z),
            ([1., 0.], X, Z),
            ([0., 2.], [0., 2., 0.], Z),
        ]);
        assert_eq!(f.offsets(O, [-1., -2., 3.]), [1., 2., 3.]);
        assert!(f.direction(O, [-1., -2., 3.]).unwrap()[0] < 0.);
        assert!(Frame::from_matrix("bad".into(), &[0.; 16], false).is_err());
    }
    /// PLANT3D WEB e3dRotatedWrt G3-02 and e3dGensecWrt G3-04.
    #[test]
    fn e3d_rotated_and_gensec_golden() {
        let a = [9769.75, 10047.18, 18664.8];
        let b = [7849.61, 10447.46, 14234.127];
        let check = |v: P, w: P| {
            for i in 0..3 {
                assert!((v[i] - w[i]).abs() < 0.01, "{v:?} vs {w:?}")
            }
        };
        assert!((distance(a, b) - 4845.4130910139).abs() < 0.01);
        let world = Frame::default();
        check(world.offsets(a, b), [-1920.14, 400.28, -4430.67]);
        assert_eq!(
            compass(world.direction(a, b).unwrap()),
            "W 11.7755 N 66.1215 D"
        );
        let f = Frame::from_matrix(
            "RCS151MM".into(),
            &[
                0., -1., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0., -6696.92, 9656.05, 6133., 1.,
            ],
            false,
        )
        .unwrap();
        check(f.offsets(a, b), [-400.28, -1920.14, -4430.67]);
        check(f.point(a), [-391.13, 16466.67, 12531.8]);
        assert_eq!(compass(f.direction(a, b).unwrap()), "S 11.7755 W 66.1215 D");
        let (s, c) = 21_f64.to_radians().sin_cos();
        let f = Frame::from_matrix(
            "RCS616MD".into(),
            &[
                c, s, 0., 0., 0., 0., 1., 0., s, -c, 0., 0., -6376.75, 16349.28, 2430., 1.,
            ],
            false,
        )
        .unwrap();
        check(f.offsets(a, b), [-1649.16, -4430.67, -1061.81]);
        let mut g = Frame::from_matrix(
            "GENSEC".into(),
            &[
                0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
            ],
            true,
        )
        .unwrap();
        g.fit_section(&[
            ([0., 0.], O, Z),
            ([3., 0.], [-3., 0., 0.], Z),
            ([0., 4.], [0., -4., 0.], Z),
        ]);
        check(g.offsets(a, b), [1920.14, 400.28, 4430.67]);
        assert_eq!(g.direction(a, b), world.direction(a, b));
        assert_eq!(compass([0., 0., -1.]), "D");
    }
    #[test]
    fn all_six_shortest_pairs() {
        let x = (Line(O, X), X);
        let xy = (Plane(O, Z), O);
        let at = (Point, [3., 4., 12.]);
        assert_eq!(shortest((Point, O), at).unwrap()[1], at.1);
        assert_eq!(shortest(at, x).unwrap()[1], [3., 0., 0.]);
        assert_eq!(shortest(xy, at).unwrap()[0], [3., 4., 0.]);
        assert_eq!(shortest(x, (Line(Z, [0., 1., 1.]), Z)).unwrap(), [O, Z]);
        assert_eq!(shortest((Plane(Z, Z), Z), x).unwrap(), [X, [1., 0., 1.]]);
        assert_eq!(shortest(xy, (Plane(Z, Z), Z)).unwrap(), [O, Z]);
        assert!(shortest(x, (Line(O, Y), Y)).is_err());
        assert!(shortest(xy, (Plane(X, X), X)).is_err());
        assert!(shortest(x, (Plane(O, X), O)).is_err());
    }
    #[test]
    fn angles_and_intersections() {
        assert_eq!(angle(O, X, Y).unwrap(), 90.);
        assert!(angle(O, X, [-1., 0., 0.]).is_err());
        assert_eq!(
            line_angle((Line(O, X), X), (Line(Z, [0., 1., 1.]), Y))
                .unwrap()
                .1,
            90.
        );
        assert_eq!(
            line_angle((Line(O, [1., 0., 1.]), X), (Plane(O, Z), O))
                .unwrap()
                .1,
            45.
        );
        assert!(line_angle((Line(O, X), X), (Line(Z, [1., 0., 1.]), Z)).is_err());
        let Crossing::NeedThird(line) = intersect(Plane(O, X), Plane(O, Y), O).unwrap() else {
            panic!()
        };
        let Crossing::Position(p) = intersect(line, Plane(Z, Z), Z).unwrap() else {
            panic!()
        };
        assert_eq!(p, Z);
        let Crossing::Position(p) = intersect(
            Arc {
                center: O,
                rim: X,
                normal: Z,
            },
            Line(O, X),
            [-4., 0., 0.],
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(p, [-1., 0., 0.]);
    }
    #[test]
    fn finite_surface_does_not_extend_face() {
        assert_eq!(closest_triangle([O, X, Y], [3., 0., 4.]), X);
        assert_eq!(
            closest_triangle([O, X, Y], [0.25, 0.25, 3.]),
            [0.25, 0.25, 0.]
        );
        assert_eq!(
            sampled(&[[O, X, Y]], &[[Z, [1., 0., 1.], [0., 1., 1.]]], O, None),
            Some([O, Z])
        );
    }
}
