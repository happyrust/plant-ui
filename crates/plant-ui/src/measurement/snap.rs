use super::*;
use crate::room_range::parse_id;
use std::collections::HashMap;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Filter {
    #[default]
    Any,
    Element,
    Aid,
    Pline,
    Connection,
    Screen,
    Graphics,
}
impl Filter {
    pub const ALL: [Self; 7] = [
        Self::Any,
        Self::Element,
        Self::Aid,
        Self::Pline,
        Self::Connection,
        Self::Screen,
        Self::Graphics,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "常用",
            Self::Element => "构件",
            Self::Aid => "辅助线面",
            Self::Pline => "型材线",
            Self::Connection => "连接点",
            Self::Screen => "屏幕",
            Self::Graphics => "网格",
        }
    }
    pub fn accepts(self, src: Source, method: PickMethod) -> bool {
        use Source::*;
        match self {
            Self::Any => {
                matches!(src, Origin | Connection | Design | Pline | Axis | Key)
                    || src == Surface && method == PickMethod::Exact
            }
            Self::Element => {
                matches!(src, Origin | Axis | Key) || src == Surface && method == PickMethod::Exact
            }
            Self::Connection => matches!(src, Connection | Design),
            Self::Pline => src == Pline,
            Self::Aid => src == Aid,
            Self::Screen => src == Surface,
            Self::Graphics => matches!(src, Edge | Face),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PickMethod {
    #[default]
    Snap,
    Offset,
    Midpoint,
    Fraction,
    Ratio,
    Intersect,
    Exact,
}
impl PickMethod {
    pub const ALL: [Self; 7] = [
        Self::Snap,
        Self::Offset,
        Self::Midpoint,
        Self::Fraction,
        Self::Ratio,
        Self::Intersect,
        Self::Exact,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Snap => "就近捕捉",
            Self::Offset => "定距",
            Self::Midpoint => "中点",
            Self::Fraction => "等分",
            Self::Ratio => "比例",
            Self::Intersect => "交点",
            Self::Exact => "光标位置",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Surface,
    Connection,
    Design,
    Origin,
    Axis,
    Pline,
    Key,
    Edge,
    Face,
    Aid,
}
impl Source {
    pub const ALL: [Self; 10] = [
        Self::Surface,
        Self::Connection,
        Self::Design,
        Self::Origin,
        Self::Axis,
        Self::Pline,
        Self::Key,
        Self::Edge,
        Self::Face,
        Self::Aid,
    ];
    pub fn label(self) -> &'static str {
        use Source::*;
        match self {
            Surface => "模型表面点",
            Connection => "连接点",
            Design => "设计点",
            Origin => "构件原点",
            Axis => "直段轴线",
            Pline => "型材线",
            Key => "路径关键点",
            Edge => "网格边",
            Face => "网格面",
            Aid => "辅助线面",
        }
    }
    fn priority(self) -> u8 {
        use Source::*;
        match self {
            Key | Pline => 10,
            Aid => 15,
            Connection => 20,
            Design => 22,
            Axis => 25,
            Origin => 30,
            Edge => 35,
            Face => 36,
            Surface => 40,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapSettings {
    pub filter: Filter,
    pub method: PickMethod,
    pub enabled: [bool; 10],
    pub show: [bool; 10],
    pub radius: [f32; 10],
    pub offset: f64,
    pub fraction: u32,
    pub ratio: f64,
    pub significant: bool,
    pub cut: bool,
    pub split: [bool; 3],
}
impl Default for SnapSettings {
    fn default() -> Self {
        Self {
            filter: Filter::Any,
            method: PickMethod::Snap,
            enabled: [false, true, true, true, true, true, false, true, true, true],
            show: [
                true, true, true, true, false, false, false, false, false, true,
            ],
            radius: [12., 12., 12., 18., 18., 12., 12., 12., 12., 18.],
            offset: 0.,
            fraction: 2,
            ratio: 0.5,
            significant: true,
            cut: false,
            split: [false; 3],
        }
    }
}
impl SnapSettings {
    pub fn method(&self) -> PickMethod {
        if matches!(self.filter, Filter::Screen | Filter::Connection) {
            PickMethod::Exact
        } else {
            self.method
        }
    }
    pub fn derive(&self, f: &Feature, at: P) -> Result<P, String> {
        use PickMethod::*;
        let method = self.method();
        let Geometry::Line(a, b) = f.geom else {
            if method == Offset
                && let Some(dir) = f.direction
            {
                return Ok((V::from(at) + V::from(dir).normalize_or_zero() * self.offset).into());
            }
            return Ok(at);
        };
        if f.source == Source::Origin {
            return Ok(f.p);
        }
        let mut lo = V::from(a);
        let mut hi = V::from(b);
        let p = V::from(at);
        let d = (hi - lo).try_normalize().ok_or("线段长度为零")?;
        if self.significant && f.source == Source::Pline {
            let x = (p - lo).dot(d);
            let extent = hi.distance(lo);
            let (mut l, mut r) = (0., extent);
            for &(kind, pos) in &f.splits {
                if !self.split.get(kind).copied().unwrap_or(false) {
                    continue;
                }
                let t = (V::from(pos) - lo).dot(d);
                if t <= x && t > l && t < extent {
                    l = t
                }
                if t > x && t < r && t > 0. {
                    r = t
                }
            }
            hi = lo + r * d;
            lo += l * d;
        }
        if p.distance_squared(hi) < p.distance_squared(lo) {
            std::mem::swap(&mut lo, &mut hi)
        }
        let len = hi.distance(lo);
        if len < 1e-9 {
            return Err("分段过短".into());
        }
        let u = (hi - lo) / len;
        let t = (p - lo).dot(u) / len;
        let frac = match method {
            Exact | Intersect => return Ok(at),
            Snap => 0.,
            Offset => self.offset / len,
            _ if !(-1e-9..=1. + 1e-9).contains(&t) => 0.,
            Midpoint => 0.5,
            Ratio => self.ratio,
            Fraction if self.fraction == 0 => return Ok(at),
            Fraction => {
                let n = self.fraction as f64;
                (t * n - 0.5).ceil() / n
            }
        };
        Ok((lo + frac * len * u).into())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OperandUse {
    Intersect,
    AngleBase,
    AngleReference,
    Shortest,
    Perpendicular,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Anchor {
    pub refno: String,
    pub segment: Option<TubeSegment>,
    pub label: String,
    pub p: P,
    pub source: Source,
    pub geom: Geometry,
    pub direction: Option<P>,
    #[serde(default)]
    pub placement: Option<[f64; 16]>,
    #[serde(default)]
    pub shape: Option<u64>,
    #[serde(skip)]
    pub instance: u64,
    #[serde(default)]
    pub refs: Vec<String>,
    #[serde(skip)]
    pub mesh: Arc<[Triangle]>,
}
impl Anchor {
    pub fn named(id: RefU64, p: P, label: String) -> Self {
        Self {
            refno: id.to_slash_string(),
            p,
            label,
            ..Default::default()
        }
    }
    pub fn id(&self) -> Option<RefU64> {
        parse_id(&self.refno)
    }
    pub fn caption(&self) -> String {
        let seg = self
            .segment
            .as_ref()
            .map(|s| format!(" {}~{} #{}", s.from, s.to, s.ordinal))
            .unwrap_or_default();
        format!("{} {}{}", self.label, self.refno, seg)
    }
    pub fn valid(&self) -> bool {
        valid(self.p)
            && self.geom.valid()
            && self.direction.is_none_or(valid)
            && (self.refno.is_empty() || self.id().is_some())
            && self.refs.iter().all(|id| parse_id(id).is_some())
    }
    pub fn hidden(&self, scene: &Scene) -> bool {
        self.id()
            .is_some_and(|id| scene.hit_hidden(id, self.segment.as_ref()))
            || self
                .refs
                .iter()
                .filter_map(|id| parse_id(id))
                .any(|id| scene.hit_hidden(id, None))
    }
    pub(super) fn operand(&self, usage: OperandUse) -> (Geometry, P) {
        use OperandUse::*;
        let geom = match (self.geom, usage) {
            (Geometry::Arc { .. }, Intersect) => self.geom,
            (Geometry::Arc { .. }, Perpendicular) if self.source != Source::Origin => {
                self.geom.flat()
            }
            (Geometry::Arc { .. }, _) | (Geometry::Point, Shortest) => Geometry::Point,
            (Geometry::Point, _) => match self
                .direction
                .filter(|n| V::from(*n).length_squared() > 1e-24)
            {
                None => Geometry::Point,
                Some(n)
                    if usage == AngleReference
                        || (usage == Perpendicular && self.source == Source::Design) =>
                {
                    Geometry::Plane(self.p, n)
                }
                Some(n) => Geometry::Line(self.p, (V::from(self.p) + V::from(n)).into()),
            },
            (g, _) => g,
        };
        (geom, self.p)
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feature {
    pub source: Source,
    pub label: String,
    pub p: P,
    pub geom: Geometry,
    pub direction: Option<P>,
    pub owner: Option<RefU64>,
    pub cut: Option<[P; 2]>,
    pub splits: Vec<(usize, P)>,
    pub extent: Option<f64>,
    pub hidden: bool,
}
impl Feature {
    pub fn line(source: Source, label: String, a: P, b: P) -> Self {
        Self {
            source,
            label,
            p: a,
            geom: Geometry::Line(a, b),
            ..Default::default()
        }
    }
    pub fn aid(name: String, points: [P; 3], kind: usize, size: f64) -> Result<Self, String> {
        let [a, b, c] = points.map(V::from);
        if !points.into_iter().all(valid) || !size.is_finite() || size <= 0. {
            return Err("请填写有效坐标和正的尺寸".into());
        }
        if kind < 2 {
            let end = if kind == 0 {
                b
            } else {
                a + size * b.normalize_or_zero()
            };
            if end.distance(a) < 1e-9 {
                return Err("辅助线需要两个不同端点或非零方向".into());
            }
            return Ok(Self::line(Source::Aid, name, a.into(), end.into()));
        }
        let normal = if kind == 2 { b } else { (b - a).cross(c - a) }
            .try_normalize()
            .ok_or("法向不能为零，三点不能共线")?;
        Ok(Self {
            source: Source::Aid,
            label: name,
            p: a.into(),
            geom: Geometry::Plane(a.into(), normal.into()),
            extent: Some(size),
            ..Default::default()
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hit {
    pub id: RefU64,
    pub segment: Option<TubeSegment>,
    pub noun: String,
    pub p: P,
    pub instance: u64,
    pub features: Vec<Feature>,
    pub mesh: Arc<[Triangle]>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ray {
    pub id: u64,
    pub revision: u64,
    pub origin: P,
    pub direction: P,
    pub hits: Vec<Hit>,
    pub uv: [f32; 2],
}
#[derive(Debug, Clone, Default)]
pub struct DesignData {
    pub features: Vec<Feature>,
    pub frame: Option<Frame>,
    pub owner: Option<RefU64>,
    pub branch: Option<RefU64>,
    pub note: String,
    pub versions: Vec<(u32, i64)>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub anchor: Anchor,
    pub px: f32,
    pub index: usize,
}
impl Ray {
    /// The aperture is measured in logical screen points, independently of
    /// texture scale, camera projection, and cropping in the dock.
    pub fn candidates(
        &self,
        settings: &SnapSettings,
        cache: &HashMap<RefU64, DesignData>,
        aids: &[Feature],
        layer: usize,
        mut pixels: impl FnMut(P) -> Option<f32>,
    ) -> Vec<Candidate> {
        let hit = self.hits.get(layer);
        let semantic = hit.and_then(|h| cache.get(&h.id));
        let segment_label = hit
            .and_then(|h| h.segment.as_ref())
            .map(|s| format!("设计直段轴线 {}~{}", s.from, s.to));
        let design_axis = semantic.and_then(|d| {
            d.features
                .iter()
                .find(|f| f.source == Source::Axis && segment_label.as_ref() == Some(&f.label))
        });
        let surface = hit.map(|h| Feature {
            source: Source::Surface,
            label: "表面点".into(),
            p: h.p,
            ..Default::default()
        });
        let mut result = vec![];
        let mut has_edge = false;
        let method = settings.method();
        let all = surface
            .iter()
            .chain(hit.into_iter().flat_map(|h| &h.features))
            .chain(semantic.into_iter().flat_map(|s| &s.features))
            .chain(aids);
        for (index, raw) in all.enumerate() {
            let src = raw.source;
            if src == Source::Axis
                && (raw.label.starts_with("设计直段轴线 ")
                    && segment_label.as_ref() != Some(&raw.label)
                    || design_axis.is_some() && raw.label == "直段轴线")
            {
                continue;
            }
            if raw.hidden
                || !settings.filter.accepts(src, method)
                || !settings.enabled[src as usize]
            {
                continue;
            }
            let mut feature;
            let f = if let Some([a, b]) = raw.cut.filter(|_| settings.cut) {
                feature = raw.clone();
                feature.geom = Geometry::Line(a, b);
                &feature
            } else {
                raw
            };
            if !f.geom.valid() {
                continue;
            }
            let ray = (self.origin, self.direction);
            let raw_p = match f.geom {
                Geometry::Point => f.p,
                _ if src == Source::Origin
                    && !(method == PickMethod::Intersect
                        && matches!(f.geom, Geometry::Arc { .. })) =>
                {
                    f.p
                }
                _ => match f.geom.control(ray) {
                    Ok(v) => v,
                    Err(_) => continue,
                },
            };
            let mut check = raw_p;
            if let Geometry::Line(a, b) = f.geom
                && src != Source::Origin
            {
                let d = V::from(b) - V::from(a);
                let t = (V::from(raw_p) - V::from(a)).dot(d) / d.length_squared();
                check = (V::from(a) + t.clamp(0., 1.) * d).into();
            }
            if let Some(side) = f.extent
                && let Geometry::Plane(o, n) = f.geom
            {
                let d = V::from(check) - V::from(o);
                let x = V::from(n).any_orthonormal_vector();
                if d.dot(x).abs().max(d.dot(x.cross(n.into())).abs()) > side / 2. {
                    continue;
                }
            }
            let radius = settings.radius[src as usize].clamp(1., 100.);
            let mut px = match pixels(check).filter(|v| v.is_finite()) {
                Some(n) => n,
                None if matches!(src, Source::Origin | Source::Axis) && hit.is_some() => radius,
                None => continue,
            };
            if px > radius {
                if matches!(src, Source::Origin | Source::Axis) && hit.is_some() {
                    px = radius
                } else {
                    continue;
                }
            }
            let Ok(p) = settings.derive(f, raw_p) else {
                continue;
            };
            let mut anchor = Anchor {
                p,
                geom: f.geom,
                source: src,
                label: f.label.clone(),
                direction: f.direction,
                ..Default::default()
            };
            if let Some(h) = hit.filter(|_| src != Source::Aid) {
                anchor.refno = f.owner.unwrap_or(h.id).to_slash_string();
                anchor.segment = h.segment.clone();
                anchor.instance = h.instance;
                anchor.mesh = h.mesh.clone();
                if f.owner.is_some_and(|id| id != h.id) {
                    anchor.refs.push(h.id.to_slash_string())
                }
            }
            if !anchor.valid() {
                continue;
            }
            if src == Source::Edge {
                has_edge = true
            }
            result.push(Candidate { anchor, px, index });
        }
        if has_edge {
            result.retain(|c| c.anchor.source != Source::Face)
        }
        rank(&mut result);
        result
    }
}

pub fn rank(result: &mut [Candidate]) {
    result.sort_by(|a, b| a.px.total_cmp(&b.px));
    let mut start = 0;
    while start < result.len() {
        let end = start + result[start..].partition_point(|c| c.px - result[start].px <= 4.);
        result[start..end].sort_by(|a, b| {
            a.anchor
                .source
                .priority()
                .cmp(&b.anchor.source.priority())
                .then(a.px.total_cmp(&b.px))
                .then(a.index.cmp(&b.index))
        });
        start = end;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_end_and_fraction() {
        let f = Feature::line(Source::Pline, "NA".into(), [0.; 3], [100., 0., 0.]);
        let mut s = SnapSettings::default();
        let at = |x| [x, 0., 0.];
        for (method, p, v) in [
            (PickMethod::Snap, 75., 100.),
            (PickMethod::Midpoint, 70., 50.),
            (PickMethod::Midpoint, 120., 100.),
            (PickMethod::Offset, 20., -40.),
            (PickMethod::Ratio, 90., 75.),
            (PickMethod::Fraction, 25., 0.),
            (PickMethod::Fraction, 75., 100.),
        ] {
            s.method = method;
            s.offset = -40.;
            s.ratio = 0.25;
            assert_eq!(s.derive(&f, at(p)).unwrap(), at(v));
        }
        let mut f = f;
        f.splits.push((1, at(60.)));
        s.split[1] = true;
        s.method = PickMethod::Midpoint;
        assert_eq!(s.derive(&f, at(75.)).unwrap(), at(80.));
    }
    #[test]
    fn screen_and_design_candidates_are_separate() {
        let hit = Hit {
            id: RefU64::from_two_nums(123, 456),
            p: [0.; 3],
            features: vec![
                Feature {
                    source: Source::Origin,
                    p: [1., 0., 0.],
                    ..Default::default()
                },
                Feature {
                    source: Source::Connection,
                    p: [4., 0., 0.],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let ray = Ray {
            hits: vec![hit],
            ..Default::default()
        };
        let mut s = SnapSettings::default();
        let picks = |s: &SnapSettings| {
            ray.candidates(s, &Default::default(), &[], 0, |p| Some(p[0] as f32))
        };
        assert_eq!(picks(&s)[0].anchor.source, Source::Connection);
        s.filter = Filter::Screen;
        assert!(picks(&s).is_empty());
        s.enabled[0] = true;
        assert_eq!(picks(&s)[0].anchor.source, Source::Surface);
    }
    #[test]
    fn aid_plane_click_does_not_need_a_model() {
        let aid = Feature::aid("平面".into(), [[0.; 3], [0., 0., 1.], [0.; 3]], 2, 50.).unwrap();
        let ray = Ray {
            origin: [1., 2., 3.],
            direction: [0., 0., -1.],
            ..Default::default()
        };
        let picks = ray.candidates(
            &SnapSettings {
                filter: Filter::Aid,
                ..Default::default()
            },
            &Default::default(),
            &[aid],
            0,
            |_| Some(0.),
        );
        assert_eq!(picks[0].anchor.p, [1., 2., 0.]);
    }
    #[test]
    fn snapped_tubi_design_axis_ignores_mesh_and_respects_order() {
        let id = RefU64::from_two_nums(7, 3);
        let mut ray = Ray {
            origin: [250., 0., 10.],
            direction: [0., 0., -1.],
            hits: vec![Hit {
                id,
                segment: Some(TubeSegment {
                    from: "Head".into(),
                    to: "7_2".into(),
                    ordinal: 0,
                }),
                features: vec![Feature::line(
                    Source::Axis,
                    "直段轴线".into(),
                    [0.; 3],
                    [500., 0., 1.],
                )],
                ..Default::default()
            }],
            ..Default::default()
        };
        let design = DesignData {
            features: vec![Feature::line(
                Source::Axis,
                "设计直段轴线 Head~7_2".into(),
                [0.; 3],
                [500., 0., 0.],
            )],
            ..Default::default()
        };
        let cache = HashMap::from([(id, design)]);
        let mut s = SnapSettings::default();
        s.enabled.fill(false);
        s.enabled[Source::Axis as usize] = true;
        s.method = PickMethod::Midpoint;
        let result = ray.candidates(&s, &cache, &[], 0, |_| Some(0.));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].anchor.p, [250., 0., 0.]);
        ray.hits[0].segment.as_mut().unwrap().from = "7_1".into();
        let fallback = ray.candidates(&s, &cache, &[], 0, |_| Some(0.));
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].anchor.p, [250., 0., 0.5]);
    }
}
