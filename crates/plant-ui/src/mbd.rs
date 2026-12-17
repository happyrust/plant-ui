//! 单条管道的只读 MBD 显示记录。所有点都在模型源空间（Z 朝上，毫米）。
//! 契约映射由宿主做一次，布局随视图变化，同一份记录可切换三维与原位。
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod controls;
mod inspector;
mod layout;
pub(crate) use controls::{overlay, panel};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Linear,
    Angle,
    Slope,
    Weld,
    Tag,
    Leader,
    Line,
    Arc,
    Circle,
    Point,
    Text,
}

impl Kind {
    const ALL: [(Self, &'static str); 11] = [
        (Self::Linear, "长度尺寸"),
        (Self::Angle, "安装角"),
        (Self::Slope, "坡度"),
        (Self::Weld, "焊缝"),
        (Self::Tag, "位号与标高"),
        (Self::Leader, "引线"),
        (Self::Line, "辅助线"),
        (Self::Arc, "辅助弧"),
        (Self::Circle, "辅助圆"),
        (Self::Point, "辅助点"),
        (Self::Text, "辅助文字"),
    ];
    const fn bit(self) -> u16 {
        1 << self as u16
    }

    fn name(self) -> &'static str {
        Self::ALL[self as usize].1
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub from: [f32; 3],
    pub to: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub anchor: [f32; 3],
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Running {
    pub roots: [[f32; 3]; 2],
    pub direction: [f32; 3],
    pub surface_mm: f32,
    pub row: f32,
    pub height_mm: f32,
}

impl Running {
    fn offset(self, height_mm: f32) -> glam::Vec3 {
        glam::Vec3::from(self.direction) * (self.surface_mm + (1.2 + self.row * 1.7) * height_mm)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagStyle {
    Card,
    Frame,
    Pill,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Presentation {
    /// 弧线在前，角边在后。两者的数量由求解器数据决定。
    Angle {
        center: [f32; 3],
        arc_segments: usize,
    },
    Linear {
        running: Option<Running>,
        arrow_count: usize,
        small: bool,
        secondary: bool,
    },
    Tag {
        style: TagStyle,
        /// 求解器提供的引线端点。原位模式只绘制此引线。
        target: Option<[f32; 3]>,
        /// 只有一条尺寸的界线落在连接点时，卡片优先沿管道外向排布。
        away: Option<[f32; 3]>,
        /// 无显式引线的焊号在三维布局时跟随对应的焊点。
        weld_point: Option<[f32; 3]>,
    },
    Mark {
        position: [f32; 3],
        field: bool,
    },
    /// 同一支流向箭头保留独立的辅助线。arrow 是包内分组键，不能用作记录下标。
    Flow {
        arrow: usize,
        shaft: Line,
        /// 箭杆为 None，成对的箭翼分别位于屏幕轴的正侧和负侧。
        wing: Option<bool>,
    },
    Plain,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,
    pub kind: Kind,
    /// 同一个标注可能由多种图元组成，例如焊缝的点和编号。
    pub category: Kind,
    /// 求解器的 FUNCTION 用于明细和搜索，不改变管道按直段分组的规则。
    pub function: Option<String>,
    pub isoline: Option<usize>,
    /// 只有服务返回可识别的单一构件时，才提供模型树定位。
    pub object: Option<crate::RefU64>,
    pub lines: Vec<Line>,
    pub label: Option<Label>,
    pub height_mm: Option<f32>,
    pub text_dir: Option<[f32; 3]>,
    pub text_up: Option<[f32; 3]>,
    pub presentation: Presentation,
    pub detail: bool,
    pub companion_of: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IsolineInfo {
    pub members: usize,
    pub height_mm: f32,
    pub od_mm: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawing {
    pub records: Vec<Record>,
    pub isolines: BTreeMap<usize, IsolineInfo>,
    pub bounds_mm: Option<[[f32; 3]; 2]>,
    pub members: Vec<crate::RefU64>,
}

impl Drawing {
    fn parent(&self, index: usize) -> Option<usize> {
        let id = self.records.get(index)?.companion_of.as_ref()?;
        self.records.iter().position(|other| &other.id == id)
    }
}

impl Record {
    fn flow_arrow(&self) -> Option<usize> {
        match self.presentation {
            Presentation::Flow { arrow, .. } => Some(arrow),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    pub clip_from_mm: [[f32; 4]; 4],
    pub obstacles_mm: Arc<Vec<[[f32; 3]; 2]>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    kinds: u16,
    spatial: bool,
    lod: bool,
    selected: Option<usize>,
    hidden: Arc<BTreeSet<usize>>,
}

const ALL_KINDS: u16 = (1 << Kind::ALL.len()) - 1;

impl Default for Options {
    fn default() -> Self {
        Self {
            kinds: ALL_KINDS,
            spatial: true,
            lod: true,
            selected: None,
            hidden: Arc::default(),
        }
    }
}

impl Options {
    fn shows(&self, kind: Kind) -> bool {
        self.kinds & kind.bit() != 0
    }

    fn selected_parent(&self, drawing: &Drawing) -> Option<usize> {
        self.selected
            .filter(|_| self.spatial)
            .and_then(|i| drawing.parent(i))
    }

    fn clear_hidden_selection(&mut self, drawing: &Drawing) {
        if self
            .selected
            .into_iter()
            .chain(self.selected_parent(drawing))
            .any(|i| {
                self.hidden.contains(&i)
                    || drawing
                        .records
                        .get(i)
                        .is_none_or(|r| !self.shows(r.category))
            })
        {
            self.selected = None;
        }
    }
}
