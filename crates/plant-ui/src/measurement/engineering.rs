#[cfg(test)]
use super::distance;
use super::{P, valid};
use crate::room_range::parse_id;
use glam::{DQuat, DVec3 as V};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Task {
    Support,
    Opening,
    #[default]
    Valve,
    Equipment,
    Path,
    Motion,
    Workbench,
    Rules,
}
impl Task {
    pub const ALL: [Self; 8] = [
        Self::Support,
        Self::Opening,
        Self::Valve,
        Self::Equipment,
        Self::Path,
        Self::Motion,
        Self::Workbench,
        Self::Rules,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Support => "支吊架净距",
            Self::Opening => "穿墙与孔洞",
            Self::Valve => "阀门操作空间",
            Self::Equipment => "设备检修空间",
            Self::Path => "通道净空",
            Self::Motion => "动态移位试算",
            Self::Workbench => "净空检查工作台",
            Self::Rules => "规范校验",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    #[default]
    Wheel,
    Handle,
    Stem,
    Extract,
    Lift,
    Cabinet,
    Box,
    Cylinder,
}
impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Self::Wheel => "手轮旋转",
            Self::Handle => "手柄摆动",
            Self::Stem => "阀杆升降",
            Self::Extract => "设备抽出",
            Self::Lift => "向上拆卸",
            Self::Cabinet => "柜门开启",
            Self::Box => "长方体检修区",
            Self::Cylinder => "圆柱检修区",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Search {
    #[default]
    Archive,
    Branches,
    Rooms,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spec {
    pub task: Task,
    pub shape: Shape,
    pub source: String,
    pub target: String,
    pub exclude: String,
    pub origin: P,
    pub axis: P,
    pub size: P,
    pub delta: P,
    pub travel: f64,
    pub reach: f64,
    pub extra: f64,
    pub start: f64,
    pub sweep: f64,
    pub layers: [f64; 2],
    pub path: String,
    pub rotation: bool,
    pub angles: String,
    pub scope: String,
    pub rules: String,
    pub limit: f64,
    pub read_design: bool,
    pub manual_plane: bool,
    #[serde(skip)]
    pub support_part: Option<super::Anchor>,
    pub peer: String,
    pub peer_od: f64,
    pub peer_layer: f64,
    pub sleeve: f64,
    #[serde(default)]
    pub wall_radius: f64,
    #[serde(default)]
    pub full_scope: bool,
    #[serde(default)]
    pub search: Search,
}
impl Default for Spec {
    fn default() -> Self {
        Self {
            task: Task::Valve,
            shape: Shape::Wheel,
            source: String::new(),
            target: String::new(),
            exclude: String::new(),
            origin: [0.; 3],
            axis: [0., 0., 1.],
            size: [100., 400., 120.],
            delta: [100., 0., 0.],
            travel: 500.,
            reach: 500.,
            extra: 0.,
            start: 0.,
            sweep: 90.,
            layers: [0.; 2],
            path: String::new(),
            rotation: false,
            angles: String::new(),
            scope: String::new(),
            rules: String::new(),
            limit: 0.,
            read_design: false,
            manual_plane: false,
            support_part: None,
            peer: String::new(),
            peer_od: 0.,
            peer_layer: 0.,
            sleeve: 0.,
            wall_radius: 0.,
            full_scope: false,
            search: Search::Archive,
        }
    }
}
impl Spec {
    pub fn new(task: Task) -> Self {
        let mut spec = Self {
            task,
            ..Default::default()
        };
        match task {
            Task::Equipment => {
                spec.shape = Shape::Extract;
                spec.size = [500., 500., 750.];
                spec.axis = [1., 0., 0.]
            }
            Task::Path => {
                spec.size = [1000., 900., 2100.];
                spec.scope = "普通通行".into();
            }
            Task::Support | Task::Opening => spec.axis = [0., 0., 1.],
            _ => {}
        }
        spec
    }
}
pub fn ids(raw: &str) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut result = vec![];
    for text in raw
        .split(|x: char| x.is_whitespace() || matches!(x, ',' | '，' | ';' | '；'))
        .filter(|s| !s.is_empty())
    {
        let v = parse_id(text)
            .ok_or_else(|| format!("无效的构件编号 {text}"))?
            .to_slash_string();
        if !seen.insert(v.clone()) {
            return Err(format!("编号重复 {v}"));
        }
        result.push(v);
    }
    Ok(result)
}
pub fn path_points(raw: &str) -> Result<Vec<P>, String> {
    raw.split([';', '；', '\n'])
        .filter(|r| !r.trim().is_empty())
        .map(|row| {
            let nums = row
                .split(|c: char| c.is_whitespace() || c == ',' || c == '，')
                .filter(|s| !s.is_empty())
                .map(str::parse::<f64>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "坐标须为数字")?;
            let xyz: P = nums.try_into().map_err(|_| "每行填写三个坐标")?;
            if !valid(xyz) {
                return Err("坐标超出范围".to_owned());
            }
            Ok(xyz)
        })
        .collect()
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub center_mm: P,
    pub axis: P,
    pub up: P,
    pub size_mm: P,
    pub shape: String,
}
impl Pose {
    pub fn basis(&self) -> [V; 3] {
        let x = V::from(self.axis).normalize();
        let y = V::from(self.up).cross(x).normalize();
        [x, y, x.cross(y)]
    }
    pub fn corners(&self) -> [P; 8] {
        let v = self.basis();
        std::array::from_fn(|i| {
            let mut p = V::from(self.center_mm);
            for k in 0..3 {
                p += v[k] * (if i & (1 << k) == 0 { -0.5 } else { 0.5 }) * self.size_mm[k]
            }
            p.into()
        })
    }
}
impl Spec {
    pub fn poses(&self) -> Result<(Vec<Pose>, f64), String> {
        let [l, w, h] = self.size;
        if !valid(self.origin)
            || !valid(self.axis)
            || self.size.iter().any(|x| !x.is_finite() || *x <= 0.)
            || ![self.travel, self.extra, self.reach]
                .iter()
                .all(|x| x.is_finite() && *x >= 0.)
            || self.reach > 10000.
            || ![self.start, self.sweep].iter().all(|x| x.abs() <= 360.)
        {
            return Err("请核对尺寸、轴向、摆角和搜索范围".into());
        }
        let x = V::from(self.axis).try_normalize().ok_or("轴向不能为零")?;
        let y = if x.z.abs() < 0.999 { V::Z } else { V::Y }
            .cross(x)
            .normalize();
        let z = x.cross(y);
        let o = V::from(self.origin);
        let mut out = vec![];
        let mut bound = 0.;
        let mut add = |c: V, axis: V, up: V, size: P, cylinder: bool| -> Result<(), String> {
            let size = size.map(|v| v + 2. * self.extra);
            if size
                .iter()
                .any(|v| !v.is_finite() || *v <= 0. || *v > 100000.)
                || !valid(c.into())
            {
                return Err("包络尺寸或位置超限".into());
            }
            out.push(Pose {
                center_mm: c.into(),
                axis: axis.into(),
                up: up.into(),
                size_mm: size,
                shape: if cylinder { "cylinder" } else { "box" }.into(),
            });
            Ok(())
        };
        if self.task == Task::Path {
            let path = path_points(&self.path)?;
            if !(2..=64).contains(&path.len()) {
                return Err("通道须有 2 至 64 个地面点".into());
            }
            for (i, pair) in path.windows(2).enumerate() {
                let a = V::from(pair[0]);
                let b = V::from(pair[1]);
                let d = b - a;
                let run = d.x.hypot(d.y);
                if run < 1. || d.z.abs() > run {
                    return Err("水平投影须至少 1 mm，坡度不能超过 45°".into());
                }
                if i > 0 {
                    add(a + V::Z * h / 2., V::Z, V::X, [h, w, w], true)?;
                }
                let u = d.normalize();
                add(
                    (a + b + V::Z * h) * 0.5,
                    u,
                    V::Z,
                    [d.length() + u.z.abs() * h, w, h * run / d.length()],
                    false,
                )?;
            }
        } else {
            match self.shape {
                Shape::Wheel => add(o, x, z, [l, w, w], true)?,
                Shape::Cabinet | Shape::Handle => {
                    if self.sweep == 0. {
                        return Err("摆角不能为零".into());
                    }
                    let radius = (l + self.extra).hypot(w / 2. + self.extra);
                    let steps = (self.sweep.abs().to_radians() / 3f64.to_radians().min(w / radius))
                        .ceil()
                        .clamp(1., 127.) as usize;
                    bound = 2. * radius * (self.sweep.abs().to_radians() / steps as f64 / 4.).sin();
                    for i in 0..=steps {
                        let arm = DQuat::from_axis_angle(
                            x,
                            (self.start + self.sweep * i as f64 / steps as f64).to_radians(),
                        ) * y;
                        let mut c = o + arm * l / 2.;
                        if self.shape == Shape::Cabinet {
                            c += x * h / 2.;
                        }
                        add(c, arm, x, [l, w, h], false)?;
                    }
                }
                shape => {
                    let moving = matches!(shape, Shape::Extract | Shape::Lift | Shape::Stem);
                    let circular = matches!(shape, Shape::Stem | Shape::Cylinder);
                    if moving && self.travel <= 0. {
                        return Err("行程须大于零".into());
                    }
                    let depth = if moving { l + self.travel } else { l };
                    add(
                        o + x * depth / 2.,
                        x,
                        z,
                        [depth, w, if circular { w } else { h }],
                        circular,
                    )?;
                }
            }
        }
        Ok((out, bound))
    }
    pub fn motion(&self) -> Result<serde_json::Value, String> {
        let a = ids(&self.source)?;
        let b = ids(&self.target)?;
        if !(1..=64).contains(&a.len())
            || !(1..=64).contains(&b.len())
            || a.iter().any(|id| b.contains(id))
        {
            return Err("来源与目标不得重复，每侧 1 至 64 项".into());
        }
        let via = path_points(&self.path)?;
        if via.len() > 16
            || via
                .iter()
                .chain([&self.delta])
                .flatten()
                .any(|n| !n.is_finite() || n.abs() > 1e6)
            || self.layers.iter().any(|n| !(0.0..=1000.).contains(n))
        {
            return Err("位移、途经点或保温值超出范围".into());
        }
        let mut body = serde_json::json!({"source_refnos":a,"target_refnos":b,"delta_mm":self.delta,"insulation_mm":self.layers,"path_via_mm":via});
        let mut angles = vec![0.0_f64];
        if self.rotation {
            let axis = V::from(self.axis).try_normalize().ok_or("旋转轴不能为零")?;
            let values = self
                .angles
                .split(|c: char| c.is_whitespace() || c == ',' || c == '，')
                .filter(|s| !s.is_empty())
                .map(str::parse::<f64>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "请输入有效角度")?;
            if !valid(self.origin)
                || self
                    .origin
                    .into_iter()
                    .chain(self.axis)
                    .any(|x| x.abs() > 1e7)
                || V::from(self.axis).length() < 1e-8
                || values.len() != via.len() + 1
                || values.iter().any(|n| !n.is_finite() || n.abs() > 3600.)
            {
                return Err("为每个途经点和终点各填一个累计角度".into());
            }
            body["rotation"] = serde_json::json!({"axis":axis.to_array(),"pivot_mm":self.origin,"angles_deg":values});
            angles.extend(values)
        } else {
            angles.resize(via.len() + 2, 0.)
        }
        let mut prev: P = [0.; 3];
        for (i, p) in via.iter().chain([&self.delta]).enumerate() {
            if (p.map(|x| x as f32) == prev.map(|x| x as f32)
                && (angles[i] - angles[i + 1]).abs() < 1e-7)
                || (!self.rotation && V::from(*p).distance(prev.into()) < 0.001)
            {
                return Err("不允许相邻姿态相同".into());
            }
            prev = *p;
        }
        Ok(body)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub name: String,
    pub value: Option<f64>,
    pub points: Option<[P; 2]>,
    pub note: String,
    pub risk: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub scope: String,
    pub fingerprints: std::collections::BTreeSet<String>,
}
impl Snapshot {
    pub fn difference(&self, baseline: &Self) -> Option<(usize, usize, usize)> {
        if self.scope != baseline.scope {
            return None;
        }
        Some((
            self.fingerprints.difference(&baseline.fingerprints).count(),
            self.fingerprints
                .intersection(&baseline.fingerprints)
                .count(),
            baseline.fingerprints.difference(&self.fingerprints).count(),
        ))
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub lines: Vec<Reading>,
    pub notes: Vec<String>,
    pub json: String,
    pub poses: Vec<Pose>,
    pub proposal: Option<Box<Spec>>,
    pub snapshot: Option<Snapshot>,
    pub focus: Vec<usize>,
}
impl Report {
    pub fn csv(&self) -> String {
        fn safe(v: &str) -> String {
            let guard = if v.starts_with(['\t', '\r', '\n'])
                || v.trim_start().starts_with(['+', '-', '@', '='])
            {
                "'"
            } else {
                ""
            };
            format!("\"{guard}{}\"", v.replace('"', "\"\""))
        }
        let mut text = String::from("\u{feff}对象,数值 mm,性质,依据,覆盖说明\r\n");
        let notes = safe(&self.notes.join(" / "));
        for r in &self.lines {
            text.push_str(&format!(
                "{},{},{},{},{}\r\n",
                safe(&r.name),
                r.value.map(|v| v.to_string()).unwrap_or_default(),
                if r.risk { "待复核" } else { "参考" },
                safe(&r.note),
                notes
            ));
        }
        text
    }
}
#[derive(Clone, Debug, Default)]
pub struct State {
    pub spec: Spec,
    pub report: Option<Report>,
    pub selected: usize,
    pub baseline: Option<(Spec, Report)>,
    pub picking: bool,
    pub meshes: Vec<super::Anchor>,
    pub progress: f64,
    pub undo: Vec<Spec>,
    pub redo: Vec<Spec>,
    pub heatmap: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Open(Task),
    Configure(Box<Spec>),
    Run(Box<Spec>),
    PickPath(bool),
    Select(usize),
    Baseline,
    Export(bool),
    Html,
    SceneParts,
    Scrub(f64),
    Undo,
    Redo,
    Heatmap(bool),
}
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub entry: P,
    pub exit: P,
    pub clearances: Vec<f64>,
    pub minimum: f64,
}
pub fn penetration(
    start: P,
    end: P,
    center: P,
    normal: P,
    thick: f64,
    radius: f64,
    aperture: [f64; 2],
    round: bool,
) -> Result<Opening, String> {
    wall_opening(
        start, end, center, normal, thick, radius, aperture, round, 0.,
    )
}
pub fn wall_opening(
    start: P,
    end: P,
    center: P,
    normal: P,
    thick: f64,
    radius: f64,
    aperture: [f64; 2],
    round: bool,
    wall_radius: f64,
) -> Result<Opening, String> {
    let n = V::from(normal).try_normalize().ok_or("墙面法向无效")?;
    let (p, d, c) = (
        V::from(start),
        V::from(end) - V::from(start),
        V::from(center),
    );
    if ![start, end, center, normal].into_iter().all(valid)
        || [thick, radius, aperture[0], aperture[1]]
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.)
    {
        return Err("缺少管径、厚度、孔径或测点".into());
    }
    let dot = n.dot(d);
    if dot.abs() < 1e-8 {
        return Err("直段与墙平行".into());
    }
    let (lo, hi) = if wall_radius == 0. {
        let at = (c - p).dot(n) / dot;
        let half = thick * 0.5 / dot.abs();
        (at - half, at + half)
    } else {
        if !wall_radius.is_finite() || wall_radius <= thick * 0.5 || n.z.abs() > 1e-7 {
            return Err("弧墙须给水平向外法线和大于半墙厚的中心半径".into());
        }
        let o = c - n * wall_radius;
        let q = (p - o).with_z(0.);
        let dir = d.with_z(0.);
        let a = dir.length_squared();
        let b = q.dot(dir);
        let face = |r: f64| -> Result<f64, String> {
            let disc = b * b - a * (q.length_squared() - r * r);
            if disc <= 1e-8 {
                return Err("管段没有贯穿弧墙或与墙面相切".into());
            }
            let t = (-b + dot.signum() * disc.sqrt()) / a;
            if (q + dir * t).dot(n) <= 0. {
                return Err("交点位于孔背面，需重选弧段".into());
            }
            Ok(t)
        };
        let first = face(wall_radius - thick / 2.)?;
        let last = face(wall_radius + thick / 2.)?;
        (first.min(last), first.max(last))
    };
    if !(0.0..=1.).contains(&lo) || !(0.0..=1.).contains(&hi) {
        return Err("直段没有穿过两侧墙面".into());
    }
    let a = p + d * lo;
    let b = p + d * hi;
    let dir = d.normalize();
    let u = if n.z.abs() < 0.999 {
        V::Z.cross(n).normalize()
    } else {
        V::X.cross(n).normalize()
    };
    let v = n.cross(u);
    let mut gaps = vec![];
    if round {
        let eccentricity = [a - c, b - c]
            .into_iter()
            .map(|x| (x - n * x.dot(n)).length())
            .fold(0., f64::max);
        gaps.push(aperture[0] * 0.5 - eccentricity - radius / n.dot(dir).abs());
    } else {
        for (axis, dim) in [
            (u, aperture[0]),
            (-u, aperture[0]),
            (v, aperture[1]),
            (-v, aperture[1]),
        ] {
            let radial = radius * (1. + (dir.dot(axis) / dir.dot(n)).powi(2)).sqrt();
            gaps.push(dim * 0.5 - (a - c).dot(axis).max((b - c).dot(axis)) - radial)
        }
    }
    Ok(Opening {
        entry: a.into(),
        exit: b.into(),
        minimum: gaps.iter().copied().fold(f64::INFINITY, f64::min),
        clearances: gaps,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baseline_requires_identical_coverage_and_version() {
        let a = Snapshot {
            scope: "A".into(),
            fingerprints: ["1".into(), "2".into()].into(),
        };
        let mut b = Snapshot {
            scope: "B".into(),
            fingerprints: ["1".into(), "3".into(), "4".into()].into(),
        };
        assert_eq!(b.difference(&a), None);
        b.scope = "A".into();
        assert_eq!(b.difference(&a), Some((2, 1, 1)));
    }
    #[test]
    fn formula_like_labels_remain_text() {
        let r = Report {
            lines: vec![Reading {
                name: "  =SUM(1)".into(),
                value: Some(-0.3),
                points: None,
                note: "@cmd".into(),
                risk: true,
            }],
            ..Default::default()
        };
        assert!(r.csv().contains("\"'  =SUM(1)\",-0.3,待复核,\"'@cmd\""));
    }
    #[test]
    fn corridor_turn_and_slope() {
        let mut s = Spec::new(Task::Path);
        s.path = "0 0 0; 1000 0 0; 1000 2000 0".into();
        let p = s.poses().unwrap().0;
        assert_eq!(p.len(), 3);
        assert_eq!(p[1].shape, "cylinder");
        assert_eq!(p[0].center_mm, [500., 0., 1050.]);
        s.path = "0 0 0;10 0 20".into();
        assert!(s.poses().is_err());
    }
    #[test]
    fn turn_in_place_and_missing_angles() {
        let mut s = Spec::new(Task::Motion);
        s.source = "2/3".into();
        s.target = "2/5".into();
        s.delta = [0.; 3];
        assert!(s.motion().is_err());
        s.rotation = true;
        s.angles = "360".into();
        assert!(s.motion().is_ok());
        s.path = "0 0 1".into();
        assert!(s.motion().is_err());
    }
    #[test]
    fn curved_wall_requires_two_finite_intersections() {
        let cut = |p, q| {
            wall_opening(
                p,
                q,
                [1000., 0., 0.],
                [1., 0., 0.],
                200.,
                50.,
                [400., 400.],
                true,
                1000.,
            )
        };
        let a = [500., 50., 0.];
        let b = [1500., 50., 0.];
        let f = cut(a, b).unwrap();
        let r = cut(b, a).unwrap();
        assert!(distance(f.entry, r.exit) < 1e-6 && distance(f.exit, r.entry) < 1e-6);
        assert!((V::from(f.entry).length() - 900.).abs() < 1e-6);
        assert!((V::from(f.exit).length() - 1100.).abs() < 1e-6);
        assert!((f.minimum - 100.).abs() < 1e-6);
        assert!(cut([1000., 50., 0.], b).is_err());
    }
    #[test]
    fn finite_opening() {
        let p = penetration(
            [0., 0., -400.],
            [0., 0., 400.],
            [0.; 3],
            V::Z.into(),
            100.,
            40.,
            [100., 200.],
            false,
        )
        .unwrap();
        assert_eq!(p.minimum, 10.);
        assert_eq!(distance(p.entry, p.exit), 100.);
        assert!(
            penetration(
                [0.; 3],
                [0., 0., 400.],
                [0.; 3],
                V::Z.into(),
                100.,
                40.,
                [100., 200.],
                true
            )
            .is_err()
        );
    }
}

impl Report {
    pub fn html(&self, title: &str) -> String {
        let escape = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        };
        let mut out = format!(
            "<!doctype html><html lang=zh-CN><meta charset=utf-8><meta http-equiv=Content-Security-Policy content=\"default-src 'none';style-src 'unsafe-inline'\"><title>{}</title><style>body{{font:15px system-ui;max-width:1100px;margin:3em auto;color:#183148}}td,th{{padding:.65em;text-align:left;border-bottom:1px solid #ddd;overflow-wrap:anywhere}}table{{width:100%;border-collapse:collapse}}th{{background:#eef4fa}}tr{{break-inside:avoid}}.warn{{color:#943415}}</style><h1>{}</h1><p>共 {} 项 · 按 Ctrl+P 打印或保存 PDF · 试算不能代替正式验收。</p>",
            escape(title),
            escape(title),
            self.lines.len()
        );
        for note in &self.notes {
            out.push_str(&format!("<p>{}</p>", escape(note)))
        }
        out.push_str("<table><thead><tr><th>对象</th><th>读数 mm</th><th>状态</th><th>依据</th></tr></thead><tbody>");
        for line in &self.lines {
            let (class, state) = if line.risk {
                ("warn", "待复核")
            } else {
                ("", "参考")
            };
            out.push_str(&format!(
                "<tr class='{class}'><td>{}</td><td>{}</td><td>{state}</td><td>{}</td></tr>",
                escape(&line.name),
                line.value
                    .map(|v| format!("{v:.3}"))
                    .unwrap_or_else(|| "—".to_owned()),
                escape(&line.note)
            ));
        }
        out.push_str("</tbody></table></html>");
        out
    }
}
impl State {
    pub fn change(&mut self, spec: Spec) {
        if self.spec.task == Task::Motion && self.spec != spec {
            self.undo.push(self.spec.clone());
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
        if self.spec.source != spec.source {
            self.meshes.clear()
        }
        self.spec = spec;
        self.report = None;
        self.selected = 0;
        self.progress = 1.;
    }
    pub fn history(&mut self, undo: bool) {
        let (src, dst) = if undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some(next) = src.pop() {
            if self.spec.source != next.source {
                self.meshes.clear()
            }
            dst.push(std::mem::replace(&mut self.spec, next));
            self.report = None;
            self.selected = 0;
            self.progress = 1.;
        }
    }
}
impl Spec {
    pub fn motion_at(&self, t: f64) -> Result<glam::DMat4, String> {
        let spec = self.motion()?;
        let mut nodes = vec![V::ZERO];
        nodes.extend(path_points(&self.path)?.into_iter().map(V::from));
        nodes.push(self.delta.into());
        let u = t.clamp(0., 1.) * (nodes.len() - 1) as f64;
        let i = (u.floor() as usize).min(nodes.len() - 2);
        let f = u - i as f64;
        let delta = nodes[i].lerp(nodes[i + 1], f);
        let mat = glam::DMat4::from_translation(delta);
        if !self.rotation {
            return Ok(mat);
        }
        let p = V::from(self.origin);
        let angles = &spec["rotation"]["angles_deg"];
        let a = if i == 0 {
            0.
        } else {
            angles[i - 1].as_f64().ok_or("缺少途经角")?
        };
        let b = angles[i].as_f64().ok_or("缺少终点角")?;
        Ok(mat
            * glam::DMat4::from_translation(p)
            * glam::DMat4::from_axis_angle(
                V::from(self.axis).normalize(),
                (a + (b - a) * f).to_radians(),
            )
            * glam::DMat4::from_translation(-p))
    }
}
#[cfg(test)]
mod preview_checks {
    use super::*;
    #[test]
    fn motion_undo_and_ghost_do_not_mutate_the_source() {
        let mut state = State {
            spec: Spec::new(Task::Motion),
            ..Default::default()
        };
        state.spec.source = "7/1".into();
        state.spec.target = "7/2".into();
        let mut next = state.spec.clone();
        next.path = "50,0,0".into();
        next.rotation = true;
        next.angles = "90,180".into();
        state.change(next.clone());
        let p = V::X;
        assert!(
            state
                .spec
                .motion_at(0.5)
                .unwrap()
                .transform_point3(p)
                .distance(V::new(50., 1., 0.))
                < 1e-6
        );
        state.history(true);
        assert!(!state.spec.rotation);
        state.history(false);
        assert_eq!(state.spec, next);
        assert_eq!(p, V::X);
    }
    #[test]
    fn printable_report_escapes_all_external_strings() {
        let report = Report {
            lines: vec![Reading {
                name: "<img>".into(),
                note: "&<script>".into(),
                points: None,
                risk: true,
                value: None,
            }],
            ..Default::default()
        };
        let html = report.html("<script>");
        assert!(
            !html.contains("<script>")
                && !html.contains("<img>")
                && html.contains("&amp;")
                && html.contains("待复核")
        );
    }
}
