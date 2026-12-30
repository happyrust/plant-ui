use super::*;
mod editor;
pub use editor::*;
use glam::DVec3 as V;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Linear,
    Projected,
    Angular,
    Radial,
    Chain,
}
impl Kind {
    pub const ALL: [Self; 5] = [
        Self::Linear,
        Self::Projected,
        Self::Angular,
        Self::Radial,
        Self::Chain,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "线性",
            Self::Projected => "投影",
            Self::Angular => "角度",
            Self::Radial => "半径/直径",
            Self::Chain => "链式",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refno: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accuracy {
    Exact,
    Approximate,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pin {
    pub snapshot: Option<P>,
    pub accuracy: Accuracy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic_ref: Option<Reference>,
}
impl Pin {
    pub fn from_anchor(a: &Anchor, p: P, approximate: bool) -> Self {
        let src = match a.source {
            Source::Connection => "p-point",
            Source::Origin => "instance-origin",
            Source::Surface | Source::Face | Source::Edge => "model-surface",
            _ => "primitive-key-point",
        };
        let surface = matches!(a.source, Source::Surface | Source::Face | Source::Edge)
            && a.label == "表面点";
        Self {
            snapshot: Some(p.map(|v| v / 1000.)),
            accuracy: if approximate || surface {
                Accuracy::Approximate
            } else {
                Accuracy::Exact
            },
            semantic_ref: a.id().map(|_| Reference {
                source: src.into(),
                refno: Some(a.refno.clone()),
                candidate_id: Some(a.caption()),
            }),
        }
    }
    pub fn point(&self) -> Option<P> {
        self.snapshot.map(|a| a.map(|v| v * 1000.))
    }
    pub fn id(&self) -> Option<RefU64> {
        crate::room_range::parse_id(self.semantic_ref.as_ref()?.refno.as_deref()?)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
    Z,
}
impl Axis {
    pub fn unit(self) -> P {
        match self {
            Self::X => V::X,
            Self::Y => V::Y,
            Self::Z => V::Z,
        }
        .into()
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AxisRef {
    DesignAxis {
        axis: Axis,
    },
    SemanticDirection {
        snapshot: P,
        #[serde(rename = "semanticRef")]
        semantic_ref: Reference,
    },
}
impl AxisRef {
    pub fn direction(&self) -> P {
        match self {
            Self::DesignAxis { axis } => axis.unit(),
            Self::SemanticDirection { snapshot, .. } => *snapshot,
        }
    }
    pub fn picked(n: P, a: &Anchor) -> Self {
        Self::SemanticDirection {
            snapshot: n,
            semantic_ref: Reference {
                source: "direction".into(),
                refno: a.id().map(|r| r.to_slash_string()),
                candidate_id: Some(a.caption()),
            },
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearPlacement {
    pub offset_m: f64,
    pub label_t: f64,
    pub side: i8,
}
impl Default for LinearPlacement {
    fn default() -> Self {
        Self {
            offset_m: 0.15,
            label_t: 0.5,
            side: 1,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArcChoice {
    Minor,
    Major,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AngularPlacement {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius_m: Option<f64>,
    pub label_t: f64,
    pub arc_choice: ArcChoice,
    #[serde(default)]
    pub orthogonal_snap: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Leader {
    pub leader_direction: P,
    pub label_distance_m: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Display {
    Radius,
    Diameter,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Body {
    Linear {
        a: Pin,
        b: Pin,
        placement: LinearPlacement,
        #[serde(skip_serializing_if = "Option::is_none")]
        directions: Option<serde_json::Value>,
    },
    Projected {
        a: Pin,
        b: Pin,
        axis: AxisRef,
        placement: LinearPlacement,
        #[serde(skip_serializing_if = "Option::is_none")]
        directions: Option<serde_json::Value>,
    },
    Angular {
        vertex: Pin,
        ray_a: Pin,
        ray_b: Pin,
        placement: AngularPlacement,
        #[serde(skip_serializing_if = "Option::is_none")]
        angle_plane: Option<serde_json::Value>,
    },
    Radial {
        center: Pin,
        rim: Pin,
        normal: AxisRef,
        display: Display,
        placement: Leader,
        #[serde(skip_serializing_if = "Option::is_none")]
        referenced_radius_m: Option<f64>,
    },
    Chain {
        anchors: Vec<Pin>,
        placement: LinearPlacement,
        show_overall: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        directions: Option<serde_json::Value>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Validity {
    Valid,
    Invalid,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dimension {
    pub id: String,
    pub author_id: String,
    pub author_role: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub label_pinned: bool,
    pub validity: Validity,
    #[serde(flatten)]
    pub body: Body,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Document {
    pub schema_version: u8,
    pub document_id: String,
    pub records: Vec<Dimension>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            schema_version: 2,
            document_id: String::new(),
            records: vec![],
        }
    }
}
impl Document {
    pub fn parse(mut raw: serde_json::Value) -> Result<Self, String> {
        if raw["schemaVersion"] == 1 {
            raw["schemaVersion"] = serde_json::json!(2);
            if let Some(rows) = raw["records"].as_array_mut() {
                for r in rows {
                    if let Some(obj) = r.as_object_mut() {
                        obj.insert("labelPinned".into(), false.into());
                    }
                }
            }
        }
        let d: Self = serde_json::from_value(raw).map_err(|e| format!("尺寸文档无效：{e}"))?;
        if d.schema_version != 2 || d.document_id.trim().is_empty() {
            return Err("未知尺寸版本或缺少文档号".into());
        }
        let mut ids = HashSet::new();
        for r in &d.records {
            if r.id.trim().is_empty()
                || r.author_id.trim().is_empty()
                || r.author_role.trim().is_empty()
                || !ids.insert(&r.id)
                || r.created_at < 0
                || r.updated_at < r.created_at
            {
                return Err("尺寸身份、作者、时间无效或编号重复".into());
            }
            r.body.validate(r.validity == Validity::Invalid)?;
        }
        Ok(d)
    }
}
fn unit(p: P) -> Result<V, String> {
    V::from(p)
        .try_normalize()
        .filter(|n| n.is_finite())
        .ok_or_else(|| "方向无效或两点重合".to_owned())
}
fn validate_directions(data: &serde_json::Value, angular: bool) -> Result<(), String> {
    if data["schema"] != 1
        || !matches!(data["source"].as_str(), Some("explicit" | "legacy-derived"))
    {
        return Err("未知的尺寸方向版本或来源".into());
    }
    let direction = |v: &serde_json::Value| -> Result<(), String> {
        let p: P = serde_json::from_value(v.clone()).map_err(|_| "尺寸方向格式错误")?;
        unit(p).map(|_| ())
    };
    if angular {
        return direction(&data["normal"]);
    }
    for key in ["measuredAxis", "dimensionDirection", "projectionDirection"] {
        if let Some(v) = data.get(key) {
            direction(v)?
        }
    }
    if let Some(plane) = data.get("dimensionPlane") {
        direction(&plane["normal"])?
    }
    Ok(())
}
fn axis_of(d: &Option<serde_json::Value>) -> Option<P> {
    serde_json::from_value(d.as_ref()?.get("dimensionDirection")?.clone()).ok()
}
impl Body {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Linear { .. } => Kind::Linear,
            Self::Projected { .. } => Kind::Projected,
            Self::Angular { .. } => Kind::Angular,
            Self::Radial { .. } => Kind::Radial,
            Self::Chain { .. } => Kind::Chain,
        }
    }
    pub fn pins(&self) -> Vec<&Pin> {
        match self {
            Self::Linear { a, b, .. } | Self::Projected { a, b, .. } => vec![a, b],
            Self::Angular {
                vertex,
                ray_a,
                ray_b,
                ..
            } => vec![vertex, ray_a, ray_b],
            Self::Radial { center, rim, .. } => vec![center, rim],
            Self::Chain { anchors, .. } => anchors.iter().collect(),
        }
    }
    pub fn rebind(&mut self, slot: usize, point: Pin) -> Result<(), String> {
        let target = match self {
            Self::Linear {
                a, b, directions, ..
            }
            | Self::Projected {
                a, b, directions, ..
            } => {
                if directions
                    .as_ref()
                    .is_some_and(|d| d["source"] == "legacy-derived")
                {
                    *directions = None
                }
                match slot {
                    0 => Some(a),
                    1 => Some(b),
                    _ => None,
                }
            }
            Self::Angular {
                vertex,
                ray_a,
                ray_b,
                angle_plane,
                ..
            } => {
                if angle_plane
                    .as_ref()
                    .is_some_and(|d| d["source"] == "legacy-derived")
                {
                    *angle_plane = None
                }
                match slot {
                    0 => Some(vertex),
                    1 => Some(ray_a),
                    2 => Some(ray_b),
                    _ => None,
                }
            }
            Self::Radial {
                center,
                rim,
                referenced_radius_m,
                ..
            } => {
                *referenced_radius_m = None;
                match slot {
                    0 => Some(center),
                    1 => Some(rim),
                    _ => None,
                }
            }
            Self::Chain {
                anchors,
                directions,
                ..
            } => {
                if directions
                    .as_ref()
                    .is_some_and(|d| d["source"] == "legacy-derived")
                {
                    *directions = None
                }
                anchors.get_mut(slot)
            }
        };
        *target.ok_or("尺寸没有此锚点")? = point;
        Ok(())
    }
    pub fn points(&self) -> Result<Vec<P>, String> {
        self.pins()
            .into_iter()
            .map(|a| a.point().ok_or_else(|| "锚点失效，请重新绑定".into()))
            .collect()
    }
    pub fn approximate(&self) -> bool {
        self.pins()
            .iter()
            .any(|a| a.accuracy == Accuracy::Approximate)
    }
    pub fn placement(&self) -> Option<&LinearPlacement> {
        match self {
            Self::Linear { placement, .. }
            | Self::Projected { placement, .. }
            | Self::Chain { placement, .. } => Some(placement),
            _ => None,
        }
    }
    pub fn axis(&self, p: &[P]) -> Result<V, String> {
        unit(match self {
            Self::Projected { axis, .. } => axis.direction(),
            Self::Chain { directions, .. } => axis_of(directions)
                .unwrap_or_else(|| (V::from(p[p.len() - 1]) - V::from(p[0])).into()),
            _ => (V::from(p[1]) - V::from(p[0])).into(),
        })
    }
    pub fn readings(&self) -> Result<Vec<f64>, String> {
        let p = self.points()?;
        if p.len() < 2 {
            return Err("链式尺寸至少需要两个点".into());
        }
        let a = V::from(p[0]);
        let b = V::from(p[1]);
        let len = a.distance(b);
        if len <= 1e-6 {
            return Err("起终点重合".into());
        }
        let values = match self {
            Self::Linear { .. } => vec![len],
            Self::Projected { .. } => vec![(b - a).dot(self.axis(&p)?).abs()],
            Self::Radial {
                normal, display, ..
            } => {
                let n = unit(normal.direction())?;
                if (b - a).dot(n).abs() > 0.01 {
                    return Err("圆周点不在标注平面内".into());
                }
                vec![if *display == Display::Diameter {
                    2. * len
                } else {
                    len
                }]
            }
            Self::Angular { placement, .. } => {
                let mut d = geometry::angle(p[0], p[1], p[2])?;
                if placement.orthogonal_snap && ((d / 90.).round() - d / 90.).abs() < 0.01 {
                    d = (d / 90.).round() * 90.
                }
                vec![if placement.arc_choice == ArcChoice::Major {
                    360. - d
                } else {
                    d
                }]
            }
            Self::Chain { show_overall, .. } => {
                let axis = self.axis(&p)?;
                let mut lengths: Vec<_> = p
                    .windows(2)
                    .map(|v| (V::from(v[1]) - V::from(v[0])).dot(axis).abs())
                    .collect();
                if *show_overall && p.len() > 2 {
                    lengths.push((V::from(*p.last().unwrap()) - a).dot(axis).abs())
                }
                lengths
            }
        };
        if values.iter().any(|n| !n.is_finite() || *n <= 1e-6) {
            return Err("尺寸投影为零或数值无效".into());
        }
        Ok(values)
    }
    pub fn label(&self, s: &Settings) -> String {
        let Ok(nums) = self.readings() else {
            return "待重绑".into();
        };
        let prefix = match self {
            Self::Radial {
                display: Display::Radius,
                ..
            } => "R ",
            Self::Radial { .. } => "Ø ",
            _ => "",
        };
        let text = nums
            .into_iter()
            .map(|n| {
                if self.kind() == Kind::Angular {
                    let (v, u) = s.value(n, true);
                    format!("{v}{u}")
                } else {
                    s.length(n)
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
        format!(
            "{}{prefix}{text}",
            if self.approximate() { "≈ " } else { "" }
        )
    }
    pub fn validate(&self, stale: bool) -> Result<(), String> {
        match self {
            Self::Linear {
                directions: Some(d),
                ..
            }
            | Self::Projected {
                directions: Some(d),
                ..
            }
            | Self::Chain {
                directions: Some(d),
                ..
            } => validate_directions(d, false)?,
            Self::Angular {
                angle_plane: Some(d),
                ..
            } => validate_directions(d, true)?,
            _ => (),
        }
        if let Self::Projected { axis, .. } | Self::Radial { normal: axis, .. } = self {
            unit(axis.direction())?;
            if let AxisRef::SemanticDirection { semantic_ref, .. } = axis
                && (semantic_ref
                    .refno
                    .as_deref()
                    .is_some_and(|s| crate::room_range::parse_id(s).is_none())
                    || !matches!(
                        semantic_ref.source.as_str(),
                        "direction"
                            | "arc"
                            | "circle"
                            | "p-point"
                            | "primitive-key-point"
                            | "model-surface"
                            | "instance-origin"
                    ))
            {
                return Err("轴向来源无效".into());
            }
        }
        let pins = self.pins();
        if pins.len() < 2
            || pins.iter().any(|p| {
                p.point().is_some_and(|p| !valid(p))
                    || p.semantic_ref.as_ref().is_some_and(|s| {
                        !matches!(
                            s.source.as_str(),
                            "p-point"
                                | "instance-origin"
                                | "primitive-key-point"
                                | "model-surface"
                                | "circle"
                                | "arc"
                                | "direction"
                        ) || s.refno.is_some() && p.id().is_none()
                    })
            })
        {
            return Err("锚点类型、数量或坐标无效".into());
        }
        if let Some(l) = self.placement()
            && (!matches!(l.side, -1 | 1)
                || l.offset_m < 0.
                || !l.offset_m.is_finite()
                || !l.label_t.is_finite())
        {
            return Err("尺寸放置无效".into());
        }
        match self {
            Self::Angular { placement, .. }
                if placement
                    .radius_m
                    .is_some_and(|r| !r.is_finite() || r <= 0.)
                    || !placement.label_t.is_finite() =>
            {
                return Err("角度半径或文字位置无效".into());
            }
            Self::Radial {
                placement,
                referenced_radius_m,
                ..
            } if unit(placement.leader_direction).is_err()
                || !placement.label_distance_m.is_finite()
                || placement.label_distance_m < 0.
                || referenced_radius_m.is_some_and(|v| !v.is_finite() || v <= 0.) =>
            {
                return Err("半径或引线无效".into());
            }
            _ => {}
        }
        if !stale {
            self.readings()?;
        }
        Ok(())
    }
    pub fn build(kind: Kind, pins: Vec<Pin>, axis: Option<AxisRef>) -> Result<Self, String> {
        let mut it = pins.into_iter();
        let mut next = || it.next().ok_or("请继续拾点");
        let a = next()?;
        let b = next()?;
        let body = match kind {
            Kind::Linear => Self::Linear {
                a,
                b,
                placement: Default::default(),
                directions: None,
            },
            Kind::Projected => Self::Projected {
                a,
                b,
                axis: axis.ok_or("请选择投影轴")?,
                placement: Default::default(),
                directions: None,
            },
            Kind::Angular => Self::Angular {
                vertex: a,
                ray_a: b,
                ray_b: next()?,
                angle_plane: None,
                placement: AngularPlacement {
                    radius_m: None,
                    label_t: 0.5,
                    arc_choice: ArcChoice::Minor,
                    orthogonal_snap: false,
                },
            },
            Kind::Radial => {
                let d = V::from(b.point().ok_or("缺圆周点")?) - V::from(a.point().ok_or("缺圆心")?);
                Self::Radial {
                    normal: axis.ok_or("请选择圆面法向")?,
                    display: Display::Radius,
                    placement: Leader {
                        leader_direction: unit(d.into())?.into(),
                        label_distance_m: d.length() / 1000. + 0.12,
                    },
                    center: a,
                    rim: b,
                    referenced_radius_m: Some(d.length() / 1000.),
                }
            }
            Kind::Chain => Self::Chain {
                anchors: [a, b].into_iter().chain(it).collect(),
                placement: Default::default(),
                show_overall: true,
                directions: None,
            },
        };
        body.validate(false)?;
        Ok(body)
    }
    pub fn convert(r: &Record, frame: &Frame) -> Result<Self, String> {
        if !r.valid()
            || r.status != Status::Current
            || matches!(r.method, Method::Intersection | Method::Review)
            || r.tool == Tool::Elevation
        {
            return Err("相交、单点标高、待复核或失效的记录不能转尺寸".into());
        }
        let (kind, axis) = match r.tool {
            Tool::Angle => (Kind::Angular, None),
            Tool::Delta => (
                Kind::Projected,
                Some(if frame == &Frame::default() {
                    AxisRef::DesignAxis { axis: Axis::Z }
                } else {
                    AxisRef::picked(frame.axes[2], &r.inputs[0])
                }),
            ),
            _ => (Kind::Linear, None),
        };
        let approximate = r.method.approximate() || matches!(r.method, Method::Gap);
        let points = r
            .points
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let index = if r.method == Method::Perpendicular {
                    1 - i
                } else {
                    if r.method == Method::LineAngle {
                        i.saturating_sub(1)
                    } else {
                        i.min(r.inputs.len() - 1)
                    }
                };
                let mut pin = Pin::from_anchor(&r.inputs[index], p, approximate);
                if r.method == Method::LineAngle && i == 0 {
                    pin.semantic_ref = None;
                }
                pin
            })
            .collect();
        let result = Self::build(kind, points, axis)?;
        let value = result.readings()?[0];
        let expected = if r.tool == Tool::Delta {
            r.reading(frame).abs()
        } else {
            r.value
        };
        if expected <= 0.
            || (value - expected).abs() > if kind == Kind::Angular { 1e-5 } else { 0.01 }
        {
            return Err("实际落点与读数不一致，不能用中心距或裸面代替净距".into());
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
