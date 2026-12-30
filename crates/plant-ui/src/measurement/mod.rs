//! Measurement world space is always PDMS millimetres. Only the view boundary
//! uses Bevy Y-up, and only formatting converts to display units.
pub mod dimensions;
pub mod engineering;
pub mod exchange;
pub mod geometry;
pub use geometry::{Frame, Geometry, P, Triangle, design, distance, valid, viewer};
mod jobs;
mod support;
pub use support::*;
pub mod pipes;
mod session;
pub mod snap;
use crate::{RefU64, TubeSegment, room_range::Scene};
use glam::DVec3 as V;
pub use jobs::*;
use serde::{Deserialize, Serialize};
pub use session::*;
pub use snap::{Anchor, DesignData, Feature, Filter, Hit, PickMethod, Ray, SnapSettings, Source};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash, Default)]
pub enum Tool {
    #[default]
    Distance,
    Elevation,
    Delta,
    Angle,
    Shortest,
    Surface,
    Objects,
    PipeWall,
    Centers,
    Wall,
    Rows,
    Pipes,
    Structure,
}
impl Tool {
    pub const ALL: [Self; 13] = [
        Self::Distance,
        Self::Elevation,
        Self::Delta,
        Self::Angle,
        Self::Shortest,
        Self::Surface,
        Self::Objects,
        Self::PipeWall,
        Self::Centers,
        Self::Wall,
        Self::Rows,
        Self::Pipes,
        Self::Structure,
    ];
    pub const fn label(self) -> &'static str {
        use Tool::*;
        match self {
            Distance => "距离",
            Elevation => "点标高",
            Delta => "高差",
            Angle => "角度",
            Shortest => "最短距离",
            Surface => "点到面",
            Objects => "构件最近点",
            PipeWall => "管道至墙柱净距",
            Centers => "管间中心距",
            Wall => "构件至墙净距",
            Rows => "排管标注",
            Pipes => "管道距离",
            Structure => "结构净距",
        }
    }
    pub const fn hint(self) -> &'static str {
        use Tool::*;
        match self {
            Distance => "测量两点距离或点到线面的垂距",
            Elevation => "测量一点的绝对和相对标高",
            Delta => "按终点减起点计算高差",
            Angle => "测量三点角度、两线夹角或线面夹角",
            Shortest => "求点、无限直线、无限平面之间的最短距离",
            Surface => "从一点到目标实例三角网格的最近距离",
            Objects => "按两侧网格采样估算最近点",
            PipeWall => "点选管件，查询最近墙柱并在已载入网格上估算净距",
            Centers => "选两根管道，测量有重叠的平行直段中心距",
            Wall => "选择构件，再点选墙体并确认外表面精算",
            Rows => "检查场景或所选直段的相邻间隔",
            Pipes => "按单管周边、管对或连排计算间距",
            Structure => "整管、沿线自动测量和支吊架计算",
        }
    }
    pub fn service(self) -> bool {
        matches!(
            self,
            Self::PipeWall
                | Self::Centers
                | Self::Wall
                | Self::Rows
                | Self::Pipes
                | Self::Structure
        )
    }
    pub fn panel(self) -> bool {
        matches!(self, Self::Rows | Self::Pipes | Self::Structure)
    }
    pub fn design(self) -> bool {
        matches!(
            self,
            Self::Distance | Self::Elevation | Self::Delta | Self::Angle | Self::Shortest
        )
    }
    pub fn clearance(self) -> bool {
        self.service() || self == Self::Objects
    }
    pub fn count(self, settings: &Settings) -> usize {
        match self {
            Self::Elevation | Self::PipeWall => 1,
            Self::Angle if !settings.two_lines => 3,
            _ => 2,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LengthUnit {
    #[default]
    Mm,
    Cm,
    M,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AngleUnit {
    #[default]
    Degrees,
    Radians,
    Gradians,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub snaps: SnapSettings,
    pub unit: LengthUnit,
    pub angles: AngleUnit,
    pub precision: usize,
    pub angle_precision: usize,
    pub datum: f64,
    pub axes: bool,
    pub shortest_axes: bool,
    pub direct: bool,
    pub continuous: bool,
    pub retain: bool,
    pub two_lines: bool,
    pub perpendicular: bool,
    pub markers: bool,
    pub relative: bool,
    pub absolute: bool,
    pub guides: bool,
    pub distance_unit: Option<LengthUnit>,
    pub keep_lines: bool,
    pub angle_label: bool,
    pub angle_markers: bool,
    pub elevation_leader: bool,
    pub delta_ends: bool,
    pub delta_label: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            snaps: Default::default(),
            unit: LengthUnit::Mm,
            angles: AngleUnit::Degrees,
            precision: 2,
            angle_precision: 2,
            datum: 0.,
            axes: true,
            shortest_axes: false,
            direct: true,
            continuous: false,
            retain: true,
            two_lines: false,
            perpendicular: false,
            markers: true,
            relative: true,
            absolute: true,
            guides: true,
            distance_unit: None,
            keep_lines: true,
            angle_label: true,
            angle_markers: true,
            elevation_leader: true,
            delta_ends: true,
            delta_label: true,
        }
    }
}
impl Settings {
    pub fn value(&self, n: f64, angle: bool) -> (String, &'static str) {
        let (v, u, dp) = if angle {
            let (v, u) = match self.angles {
                AngleUnit::Degrees => (n, "°"),
                AngleUnit::Radians => (n.to_radians(), "rad"),
                AngleUnit::Gradians => (n * 10. / 9., "gon"),
            };
            (v, u, self.angle_precision)
        } else {
            let (v, u) = match self.unit {
                LengthUnit::Mm => (n, "mm"),
                LengthUnit::Cm => (n / 10., "cm"),
                LengthUnit::M => (n / 1000., "m"),
            };
            (v, u, self.precision)
        };
        let dp = dp.min(8);
        let v = if v.abs() < 0.5 * 10.0_f64.powi(-(dp as i32)) {
            0.
        } else {
            v
        };
        (format!("{v:.dp$}"), u)
    }
    pub fn distance_value(&self, n: f64) -> (String, &'static str) {
        let Some(unit) = self.distance_unit else {
            return self.value(n, false);
        };
        let (v, u) = match unit {
            LengthUnit::Mm => (format!("{n:.2}"), "mm"),
            LengthUnit::Cm => (format!("{:.3}", n / 10.), "cm"),
            LengthUnit::M => (format!("{:.3}", n / 1000.), "m"),
        };
        let value = v.trim_end_matches('0').trim_end_matches('.');
        ((if value == "-0" { "0" } else { value }).into(), u)
    }
    pub fn distance_text(&self, n: f64) -> String {
        let (v, u) = self.distance_value(n);
        format!("{v} {u}")
    }
    pub fn length(&self, n: f64) -> String {
        let (v, u) = self.value(n, false);
        format!("{v} {u}")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    Direct,
    Perpendicular,
    Shortest,
    Angle,
    LineAngle,
    Mesh,
    Sample,
    Center,
    Gap,
    EstimatedGap,
    Bounds,
    VerticalEstimate,
    Surface,
    Vertical,
    Intersection,
    Support,
    Review,
    Insulation,
}
impl Method {
    pub fn label(self) -> &'static str {
        use Method::*;
        match self {
            Direct => "测点",
            Perpendicular => "垂距",
            Shortest => "几何最短距离",
            Angle => "三点角度",
            LineAngle => "两线或线面夹角",
            Mesh => "点到三角网格",
            Sample => "网格采样估算",
            Center => "直段中心距",
            Gap => "名义管壁间隔",
            EstimatedGap => "估算管壁间隔",
            Bounds => "包围盒估算",
            VerticalEstimate => "标高估算",
            Surface => "外表面精算",
            Vertical => "竖直射线精算",
            Intersection => "已确认相交",
            Support => "支吊架已确认",
            Review => "待复核",
            Insulation => "保温余量试算",
        }
    }
    pub fn approximate(self) -> bool {
        matches!(
            self,
            Self::Sample
                | Self::Bounds
                | Self::VerticalEstimate
                | Self::Review
                | Self::EstimatedGap
                | Self::Insulation
        )
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Current,
    History,
    Changed,
    Missing,
}
impl Status {
    pub fn text(self) -> &'static str {
        match self {
            Self::Current => "",
            Self::History => "历史值，待核实",
            Self::Changed => "模型已变更，请重测",
            Self::Missing => "构件已移出场景",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub id: u64,
    pub tool: Tool,
    pub method: Method,
    pub inputs: Vec<Anchor>,
    pub points: Vec<P>,
    pub value: f64,
    pub hidden: bool,
    pub status: Status,
    pub detail: String,
    pub group: String,
    #[serde(default)]
    pub versions: Vec<(u32, i64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<SupportEvidence>,
}
impl Record {
    pub fn new(
        tool: Tool,
        method: Method,
        inputs: Vec<Anchor>,
        points: Vec<P>,
        value: f64,
    ) -> Result<Self, String> {
        let row = Self {
            id: 0,
            tool,
            method,
            inputs,
            points,
            value,
            hidden: false,
            status: Status::Current,
            detail: String::new(),
            group: String::new(),
            versions: vec![],
            support: None,
        };
        if !row.valid() {
            return Err("测量缺少有效的坐标或读数".into());
        }
        Ok(row)
    }
    pub fn valid(&self) -> bool {
        let min = match self.tool {
            Tool::Elevation => 1,
            Tool::Angle => 3,
            _ => 2,
        };
        let sources = match self.tool {
            Tool::Elevation => 1,
            Tool::Angle if self.method != Method::LineAngle => 3,
            _ => 2,
        };
        self.value.is_finite()
            && self.support.as_ref().is_none_or(|e| {
                self.tool == Tool::Structure
                    && matches!(self.method, Method::Support | Method::Review)
                    && e.relation.valid()
            })
            && self.points.len() == min
            && self.inputs.len() == sources
            && self.inputs.iter().all(Anchor::valid)
            && self.points.iter().copied().all(valid)
            && (self.value >= 0.
                || matches!(self.tool, Tool::Elevation | Tool::Delta)
                || matches!(
                    self.method,
                    Method::Gap
                        | Method::EstimatedGap
                        | Method::Insulation
                        | Method::Support
                        | Method::Review
                ))
            && (self.tool != Tool::Angle || self.value <= 180.)
    }
    pub fn visible(&self, scene: &Scene) -> bool {
        !self.hidden
            && self.status != Status::Missing
            && !self.inputs.iter().any(|a| a.hidden(scene))
    }
    pub fn reading(&self, frame: &Frame) -> f64 {
        match self.tool {
            Tool::Elevation => frame.point(self.points[0])[2],
            Tool::Delta => frame.point(self.points[1])[2] - frame.point(self.points[0])[2],
            _ => self.value,
        }
    }
    pub fn number(&self, s: &Settings, frame: &Frame) -> String {
        self.formatted(s, frame).0
    }
    fn formatted(&self, s: &Settings, frame: &Frame) -> (String, &'static str) {
        if matches!(self.tool, Tool::Distance | Tool::Shortest) {
            s.distance_value(self.reading(frame))
        } else {
            s.value(self.reading(frame), self.tool == Tool::Angle)
        }
    }
    pub fn label(&self, s: &Settings, frame: &Frame) -> String {
        let n = self.reading(frame);
        let (v, u) = self.formatted(s, frame);
        let prefix = if self.status != Status::Current {
            "历史 "
        } else if self.method.approximate() {
            "≈ "
        } else {
            ""
        };
        let text = match self.tool {
            _ if self.panel_location().is_some() => format!("表面间隙 {v} {u}"),
            Tool::Elevation => {
                let abs = if s.absolute || !s.relative {
                    format!("标高 {v} {u}")
                } else {
                    String::new()
                };
                if s.relative {
                    format!("{abs} 相对 {}", s.length(n - s.datum))
                        .trim()
                        .to_string()
                } else {
                    abs
                }
            }
            Tool::Delta => format!("高差 {v} {u}"),
            Tool::Angle => format!("{v}{u}"),
            _ if matches!(self.method, Method::Support | Method::Review)
                && self.inputs.first().is_some_and(|a| a.label == "定位点标高") =>
            {
                format!("定位点标高 {v} {u}")
            }
            _ if self.method == Method::Intersection => format!("相交 {v} {u}"),
            _ => format!("{v} {u}"),
        };
        format!("{prefix}{text}")
    }
    pub fn components(&self, s: &Settings, frame: &Frame) -> String {
        if let Some(location) = self.panel_location() {
            return match location {
                Some(p) => format!(
                    "板面测点 [{:.3}, {:.3}, {:.3}] mm · 世界坐标",
                    p[0], p[1], p[2]
                ),
                None => "无可核实的板面测点，仅定位板件".into(),
            };
        }
        let a = self.points[0];
        if self.tool == Tool::Angle {
            return format!(
                "顶点 {}  ·  {}\n度分秒 {}° {}′ {}″\n两边方向 {} / {}",
                self.inputs[0].label,
                self.method.label(),
                self.value.trunc() as u32,
                (self.value.fract() * 60.).trunc() as u32,
                ((self.value.fract() - (self.value.fract() * 60.).trunc() / 60.) * 3600.).trunc()
                    as u32,
                frame
                    .direction(a, self.points[1])
                    .map(geometry::compass)
                    .unwrap_or_default(),
                frame
                    .direction(a, self.points[2])
                    .map(geometry::compass)
                    .unwrap_or_default()
            );
        }
        let Some(&b) = self.points.get(1) else {
            return format!("基准 {}", s.length(s.datum));
        };
        if self.tool == Tool::Delta {
            return format!(
                "起点 {}   终点 {}",
                s.length(frame.point(a)[2]),
                s.length(frame.point(b)[2])
            );
        }
        if self.method == Method::Perpendicular {
            return format!(
                "垂直 {}   水平 {}",
                s.distance_text((b[2] - a[2]).abs()),
                s.distance_text((b[0] - a[0]).hypot(b[1] - a[1]))
            );
        }
        let axes = if frame.name == "世界坐标系" {
            ["X", "Y", "Z"]
        } else {
            ["U", "V", "W"]
        };
        let v = frame.offsets(a, b);
        let values = (0..3)
            .map(|i| {
                format!(
                    "Δ{} {}",
                    axes[i],
                    if matches!(self.tool, Tool::Distance | Tool::Shortest) {
                        s.distance_text(v[i])
                    } else {
                        s.length(v[i])
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("   ");
        let direction = frame
            .direction(a, b)
            .filter(|_| distance(a, b) >= 0.005)
            .map(|p| format!("\n方向 {}", geometry::compass(p)))
            .unwrap_or_default();
        format!("{values}{direction}")
    }
    pub fn report(&self, s: &Settings, f: &Frame) -> String {
        let names = self
            .inputs
            .iter()
            .map(Anchor::caption)
            .collect::<Vec<_>>()
            .join(" → ");
        let warning = self.support_warning();
        format!(
            "{} {}  {}  {}\n{}\n{}\n{}\n{}{}",
            self.tool.label(),
            self.label(s, f),
            self.method.label(),
            self.status.text(),
            names,
            if self.method == Method::Perpendicular || self.panel_location().is_some() {
                "世界坐标系"
            } else {
                &f.name
            },
            self.components(s, f),
            self.detail,
            if warning.is_empty() {
                String::new()
            } else {
                format!("\n{warning}")
            }
        )
    }
}

pub fn calculate(tool: Tool, s: &Settings, a: &[Anchor]) -> Result<Record, String> {
    use Tool::*;
    use snap::OperandUse;
    if a.len() != tool.count(s) || !a.iter().all(Anchor::valid) {
        return Err("请完成有效取点".into());
    }
    let p = a[0].p;
    let mut points = a.iter().map(|x| x.p).collect::<Vec<_>>();
    let mut method = Method::Direct;
    let value = match tool {
        Elevation => p[2],
        Delta => a[1].p[2] - p[2],
        Angle if s.two_lines => {
            let (arc, deg) = geometry::line_angle(
                a[0].operand(OperandUse::AngleBase),
                a[1].operand(OperandUse::AngleReference),
            )?;
            points = arc.to_vec();
            method = Method::LineAngle;
            deg
        }
        Angle => {
            method = Method::Angle;
            geometry::angle(p, a[1].p, a[2].p)?
        }
        Shortest => {
            method = Method::Shortest;
            points = geometry::shortest(
                a[0].operand(OperandUse::Shortest),
                a[1].operand(OperandUse::Shortest),
            )?
            .to_vec();
            distance(points[0], points[1])
        }
        Distance if s.perpendicular => {
            let (target, at) = a[1].operand(OperandUse::Perpendicular);
            let foot = if target == Geometry::Point {
                at
            } else {
                target.foot(p)?
            };
            let len = distance(p, foot);
            if len <= 0.001 {
                return Err("垂距为零，请重选目标".into());
            }
            points = vec![foot, p];
            method = Method::Perpendicular;
            len
        }
        Distance => distance(p, a[1].p),
        Surface => {
            let target = geometry::nearest(&a[1].mesh, p).ok_or("目标的三角网格尚未就绪")?;
            points[1] = target;
            method = Method::Mesh;
            distance(p, target)
        }
        Objects => {
            if a[0].refno == a[1].refno && a[0].instance == a[1].instance {
                return Err("请再选择另一个构件".into());
            }
            points = geometry::sampled(&a[0].mesh, &a[1].mesh, p, Some(a[1].p))
                .ok_or("需要两个已加载的网格")?
                .to_vec();
            method = Method::Sample;
            distance(points[0], points[1])
        }
        _ => return Err("该测量需要模型服务".into()),
    };
    let mut inputs = a.to_vec();
    for x in &mut inputs {
        x.mesh = Arc::default()
    }
    Record::new(tool, method, inputs, points, value)
}
