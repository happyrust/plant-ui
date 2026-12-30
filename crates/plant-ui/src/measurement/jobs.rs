use super::*;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Pairs,
    Row,
    Whole,
    Along,
    Support,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub tool: Tool,
    pub mode: Mode,
    pub targets: Vec<Anchor>,
    pub segment_only: bool,
    pub bottom: bool,
    pub range: f64,
    pub common: f64,
    pub adjacent: f64,
    pub axis_tolerance: f64,
    pub category: String,
    pub nouns: String,
    pub exclude: String,
    pub vertical: String,
    pub thickness: [f64; 2],
    pub insulation: usize,
    pub use_scene: bool,
    pub row_metric: usize,
    pub operation: usize,
    pub s2: bool,
    pub tolerance: f64,
    pub limit: usize,
    pub refine: Vec<Record>,
    pub normal: usize,
    pub ignore_connected: bool,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            tool: Tool::Distance,
            mode: Mode::Pairs,
            targets: vec![],
            segment_only: false,
            bottom: false,
            range: 500.,
            common: 300.,
            adjacent: 1000.,
            axis_tolerance: 5.,
            category: "all".into(),
            nouns: "WALL,PANE,GWALL,STWALL,FLOOR,COLU,SCTN,GENSEC".into(),
            exclude: "WELD,ATTA".into(),
            vertical: "FLOOR".into(),
            thickness: [0.; 2],
            insulation: 0,
            use_scene: false,
            row_metric: 0,
            operation: 0,
            s2: false,
            tolerance: 1.,
            limit: 3,
            refine: vec![],
            normal: 0,
            ignore_connected: true,
        }
    }
}
impl Query {
    pub fn validate(&self) -> Result<(), String> {
        if self.targets.is_empty() || self.targets.iter().any(|a| a.id().is_none()) {
            return Err("请先选择有效的构件或输入编号".into());
        }
        if self.tool == Tool::Structure
            && self.insulation < 3
            && self.refine.is_empty()
            && self.targets.len() != 1
        {
            return Err("请只选一个源构件".into());
        }
        if self.segment_only && self.targets.iter().any(|a| a.segment.is_none()) {
            return Err("请使用点选或框选指定直段".into());
        }
        if matches!(self.tool, Tool::Wall | Tool::Centers | Tool::Rows) || self.mode == Mode::Row {
            if self.targets.len() < 2 {
                return Err("请至少选择两个不同的目标".into());
            }
        }
        if !(1.0..=100000.).contains(&self.range)
            || !(0.0..=45.).contains(&self.axis_tolerance)
            || !(0.0..=100000.).contains(&self.tolerance)
            || !self.adjacent.is_finite()
            || self.adjacent <= 0.
            || !self.common.is_finite()
            || self.common <= 0.
            || self.thickness.iter().any(|n| !(0.0..=1000.).contains(n))
        {
            return Err("请核对搜索半径、容差、长度和保温厚度".into());
        }
        Ok(())
    }
}
pub const SUPPORT: [(&str, &str); 5] = [
    ("support-position", "支架定位"),
    ("support-panel", "对应埋板"),
    ("support-panel-offset", "埋板偏移"),
    ("pcla-component", "管夹管件"),
    ("support-span", "托盘跨度"),
];
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub failed: Vec<(usize, String)>,
    pub records: Vec<Record>,
    pub support: Option<SupportResult>,
    pub warnings: Vec<String>,
    pub candidates: Vec<RefU64>,
    pub group: String,
}
