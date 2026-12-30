use super::*;
use crate::room_range::parse_id;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Review,
    Engineering,
    Dimensions,
    Tools,
    Result,
    Settings,
    Aids,
    History,
    Special,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub version: u8,
    pub settings: Settings,
    pub records: Vec<Record>,
    #[serde(default)]
    pub last_id: u64,
}
impl Default for Saved {
    fn default() -> Self {
        Self {
            version: 1,
            settings: Default::default(),
            records: vec![],
            last_id: 0,
        }
    }
}
impl Saved {
    pub fn restore(raw: &str) -> Result<Self, String> {
        let header: serde_json::Value =
            serde_json::from_str(raw).map_err(|_| "本机测量记录损坏，保留原文件")?;
        if header.get("version").and_then(|v| v.as_u64()) != Some(1)
            || !header["records"].is_array()
        {
            return Err("未知的测量记录格式，保留原文件".into());
        }
        let mut state: Self =
            serde_json::from_value(header).map_err(|_| "本机测量记录损坏，保留原文件")?;
        let mut ids = HashSet::new();
        if state.version != 1
            || state
                .records
                .iter()
                .any(|r| r.id == 0 || r.id == u64::MAX || !r.valid() || !ids.insert(r.id))
        {
            return Err("测量记录版本或数据无效，保留原文件".into());
        }
        state.last_id = state
            .last_id
            .max(state.records.iter().map(|r| r.id).max().unwrap_or(0));
        if state.last_id >= u64::MAX - 1 {
            return Err("记录编号超出范围，保留原文件".into());
        }
        for row in &mut state.records {
            row.hidden = true;
            row.status = Status::History
        }
        state.settings.precision = state.settings.precision.min(8);
        state.settings.angle_precision = state.settings.angle_precision.min(8);
        state
            .settings
            .snaps
            .radius
            .iter_mut()
            .for_each(|r| *r = r.clamp(1., 100.));
        Ok(state)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Exchange(exchange::Command),
    Engineering(engineering::Command),
    Dimension(dimensions::Command),
    TogglePreview,
    Start(Tool),
    OpenSupport,
    SupportFocus(SupportSelection),
    FilterSupport(SupportFilter),
    Exit,
    Cancel,
    Back,
    Panel(Option<Panel>),
    Quick,
    Configure(Box<Settings>),
    Free(bool),
    Frame(Option<(RefU64, bool)>),
    SetQuery(Box<Query>),
    AddAid(Feature),
    RemoveAid(usize),
    ToggleAid(usize),
    ClearAids,
    Hit {
        ray: Arc<Ray>,
        layer: usize,
        items: Vec<snap::Candidate>,
        other: bool,
    },
    BoxPick([[f32; 2]; 2]),
    Retry,
    SelectCandidate(usize),
    SwitchLayer(usize),
    Retain,
    Repeat,
    Record(u64, Change),
    ShowAll(bool),
    Clear(bool),
    AskClear(bool),
    Save,
    Legacy(Box<Record>, bool),
    Query(Box<Query>),
    PickList(bool),
    Select(Vec<Anchor>),
    ResetSelection,
    Confirm,
    Refine(usize),
    RefineAll,
    RefineVisible,
    RefineFailed,
    OnlyGroup(String),
    RevealPreview,
    KeepPreview,
    HidePreview(usize),
    Stop,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Activate,
    Visible,
    Delete,
    Remeasure,
}
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub exchange: exchange::State,
    pub engineering: engineering::State,
    pub dimensions: dimensions::Editor,
    pub frame_pending: bool,
    pub tool: Option<Tool>,
    pub panel: Option<Panel>,
    pub quick: bool,
    pub free: bool,
    pub saved: Saved,
    pub frame: Frame,
    pub aids: Vec<Feature>,
    pub inputs: Vec<Anchor>,
    pub cross: Vec<Anchor>,
    pub latest: Option<Record>,
    pub previous: Option<String>,
    pub selected: Option<u64>,
    pub layers: Vec<Arc<Ray>>,
    pub layer_indices: Vec<usize>,
    pub replace: Option<usize>,
    pub hover: Option<Arc<Ray>>,
    pub nearby: Option<Arc<Ray>>,
    pub click: Option<Arc<Ray>>,
    pub choices: Vec<snap::Candidate>,
    pub choice_ray: Option<Arc<Ray>>,
    pub choice_layer: usize,
    pub design: HashMap<RefU64, DesignData>,
    pub loading: HashSet<RefU64>,
    pub info: String,
    pub error: String,
    pub storage_error: String,
    pub dirty: bool,
    pub confirm_clear: Option<bool>,
    pub serial: u64,
    pub pending_hit: Option<(Arc<Ray>, usize, bool)>,
    pub busy: bool,
    pub generation: u64,
    pub preview: Vec<Record>,
    pub refine_errors: HashMap<usize, String>,
    pub support: Option<SupportResult>,
    pub support_selection: SupportSelection,
    pub support_filter: SupportFilter,
    pub targets: Vec<Anchor>,
    pub query: Query,
    pub box_pick: bool,
    pub pick_list: bool,
    pub show_preview: bool,
    pub last_request: Option<Query>,
    pub replacing: Option<u64>,
    pub progress: Option<(usize, usize)>,
    pub warning: String,
}
impl Session {
    pub fn active(&self) -> bool {
        self.tool.is_some()
    }
    pub fn precise(&self) -> bool {
        self.active() || self.busy
    }
    pub fn interactive(&self) -> bool {
        self.active() && !self.quick
    }
    pub fn render(&self) -> bool {
        self.dimensions.visible()
            || self.panel.is_some()
            || self.active()
            || !self.preview.is_empty()
            || self.saved.records.iter().any(|r| !r.hidden)
    }
    pub fn snaps(&self) -> SnapSettings {
        if self.free || self.tool.is_some_and(|t| !t.design()) {
            let mut s = SnapSettings {
                filter: Filter::Screen,
                method: PickMethod::Exact,
                ..Default::default()
            };
            s.enabled[0] = true;
            s
        } else {
            self.saved.settings.snaps.clone()
        }
    }
    pub fn design_needed(&self) -> bool {
        self.tool.is_some_and(Tool::design)
            && !self.free
            && !matches!(
                self.snaps().filter,
                Filter::Screen | Filter::Graphics | Filter::Aid
            )
    }
    pub fn invalidate_rays(&mut self) {
        self.pending_hit = None;
        self.hover = None;
        self.nearby = None;
        self.click = None;
        self.choice_ray = None;
        self.choices.clear();
        self.layers.clear();
        self.layer_indices.clear();
        self.replace = None;
    }
    pub fn failed_refinements(&self) -> Vec<Record> {
        self.preview
            .iter()
            .enumerate()
            .filter(|(i, _)| self.refine_errors.contains_key(i))
            .map(|(_, r)| r.clone())
            .collect()
    }
    pub fn clear_preview(&mut self) {
        self.refine_errors.clear();
        self.preview.clear();
        if self.support.take().is_some() {
            self.info.clear();
            self.warning.clear();
        }
        self.support_selection = SupportSelection::default();
        self.support_filter = SupportFilter::default();
    }
    pub fn support_active(&self) -> bool {
        self.tool == Some(Tool::Structure) && self.query.mode == Mode::Support
    }
    pub fn invalidate_job(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.busy = false;
        self.progress = None;
    }
    pub fn reset_draft(&mut self) {
        self.inputs.clear();
        self.cross.clear();
        self.invalidate_rays();
        self.latest = None;
        self.replacing = None;
        self.info.clear();
        self.error.clear();
    }
    pub fn enter(&mut self, tool: Option<Tool>, quick: bool, store: bool) {
        self.invalidate_job();
        self.confirm_clear = None;
        self.dimensions.edit = None;
        self.engineering.picking = false;
        self.engineering.report = None;
        self.engineering.meshes.clear();
        self.engineering.spec.support_part = None;
        self.engineering.heatmap = false;
        self.reset_draft();
        self.generation = self.generation.wrapping_add(1);
        self.frame_pending = false;
        self.loading.clear();
        self.previous = None;
        self.panel = tool.filter(|_| !quick).map(|t| {
            if t.panel() {
                Panel::Special
            } else {
                Panel::Result
            }
        });
        self.tool = tool;
        self.quick = quick && tool.is_some();
        self.free = quick || store;
        self.clear_preview();
        self.targets.clear();
        self.warning.clear();
        self.pick_list = false;
        self.box_pick = false;
        self.last_request = None;
        self.show_preview = true;
        self.selected = None;
        self.query = Query {
            tool: tool.unwrap_or_default(),
            ..Default::default()
        };
        if tool == Some(Tool::Structure) {
            self.query.mode = Mode::Whole;
            self.query.range = 5000.
        }
        if tool == Some(Tool::Rows) {
            self.query.mode = Mode::Row;
        }
    }
    pub fn cancel(&mut self) -> bool {
        if self.pending_hit.take().is_some() {
            self.replace = None;
            return true;
        }
        if self.busy {
            self.invalidate_job();
            self.info = "已停止计算".into();
            return true;
        }
        if self.choice_ray.take().is_some() {
            self.choices.clear();
            return true;
        }
        if self.pick_list {
            self.pick_list = false;
            self.box_pick = false;
            return true;
        }
        if !self.cross.is_empty() {
            self.cross.clear();
            return true;
        }
        if self.replace.take().is_some() {
            return true;
        }
        if !self.inputs.is_empty() {
            self.inputs.clear();
            self.invalidate_rays();
            self.replacing = None;
            self.error.clear();
            return true;
        }
        if matches!(
            self.panel,
            Some(Panel::Tools | Panel::Aids | Panel::Settings | Panel::History)
        ) {
            self.panel = self.tool.map(|t| {
                if t.panel() {
                    Panel::Special
                } else {
                    Panel::Result
                }
            });
            return true;
        }
        false
    }
    pub fn prompt(&self) -> String {
        if self.engineering.picking {
            return "通道 · 依次选择地面点，Esc 结束绘制".into();
        }
        if self.dimensions.edit.is_some() {
            return self.dimensions.prompt();
        }
        if self.busy {
            return self
                .progress
                .map(|(i, n)| format!("计算中 {i}/{n}"))
                .unwrap_or_else(|| "计算中…".into());
        }
        if self.support_active() {
            let target = if self.query.operation == 3 {
                "管夹 PCLA"
            } else {
                "支架"
            };
            return if self.pick_list {
                format!("点选{target}，Enter 确认")
            } else if self.support.is_some() {
                "支吊架 · 点击图中读数定位".into()
            } else {
                format!("支吊架 · 选择{target}")
            };
        }
        if self.pick_list {
            return if self.box_pick {
                "框选管道或直段，Enter 确认"
            } else {
                "点选管道或直段，Enter 确认"
            }
            .into();
        }
        if !self.cross.is_empty() {
            return format!("求交点 · 选择第 {} 项", self.cross.len() + 1);
        }
        if let Some(i) = self.replace {
            return format!("重新选择第 {} 点", i + 1);
        }
        let Some(t) = self.tool else {
            return "普通选择".into();
        };
        let i = self.inputs.len();
        use Tool::*;
        let step = match t {
            Distance if i == 1 && self.saved.settings.perpendicular => "选择轴线或平面",
            Elevation => "选择标高点",
            Delta | Distance if i == 0 => "选择起点",
            Delta | Distance => "选择终点",
            Angle if self.saved.settings.two_lines => {
                if i == 0 {
                    "选择第一条线"
                } else {
                    "选择第二条线或平面"
                }
            }
            Angle => ["选择顶点", "选择第一边上的点", "选择第二边上的点"][i.min(2)],
            Shortest => {
                if i == 0 {
                    "选择第一项，点、线或面"
                } else {
                    "选择第二项，点、线或面"
                }
            }
            Surface => {
                if i == 0 {
                    "选择起点"
                } else {
                    "选择目标网格"
                }
            }
            Objects => {
                if i == 0 {
                    "选择源构件"
                } else {
                    "选择目标构件"
                }
            }
            Wall => {
                if i == 0 {
                    "选择源构件"
                } else if i == 1 {
                    "选择墙体"
                } else {
                    "确认计算净距"
                }
            }
            Centers => {
                if i == 0 {
                    "选择第一根管道"
                } else {
                    "选择第二根管道"
                }
            }
            PipeWall => "选择管件或直段",
            Rows | Pipes => "点选管道或直段",
            Structure => "选择管道或支吊架",
        };
        format!("{} · {step}", t.label())
    }
    pub fn retain(&mut self, mut r: Record) -> u64 {
        if r.id == 0 {
            r.id = self.saved.last_id.saturating_add(1)
        }
        let id = r.id;
        self.saved.last_id = self.saved.last_id.max(id);
        if let Some(old) = self.saved.records.iter_mut().find(|x| x.id == id) {
            *old = r
        } else {
            self.saved.records.push(r)
        }
        self.selected = Some(id);
        self.dirty = true;
        id
    }
    pub fn commit(&mut self, mut r: Record, update: bool) {
        if update && let Some(old) = &self.latest {
            r.id = old.id
        }
        if let Some(id) = self.replacing.take() {
            r.id = id
        }
        if !self.saved.settings.keep_lines && matches!(r.tool, Tool::Distance | Tool::Shortest) {
            for previous in self
                .saved
                .records
                .iter_mut()
                .filter(|v| v.id != r.id && matches!(v.tool, Tool::Distance | Tool::Shortest))
            {
                previous.hidden = true;
                self.dirty = true;
            }
        }
        if self.saved.settings.retain || r.tool.clearance() || r.id != 0 {
            r.id = self.retain(r.clone())
        }
        if !update && let Some(old) = self.latest.take() {
            self.previous = Some(old.report(&self.saved.settings, &self.frame))
        }
        self.latest = Some(r);
        self.error.clear();
        self.info.clear();
        self.inputs.clear();
        if self.tool == Some(Tool::Distance)
            && self.saved.settings.continuous
            && !self.saved.settings.perpendicular
            && !self.quick
        {
            self.repeat()
        }
    }
    pub fn repeat(&mut self) {
        if self.tool != Some(Tool::Distance)
            || self.saved.settings.perpendicular
            || !self.inputs.is_empty()
        {
            return;
        }
        if let Some(row) = self.latest.as_ref().filter(|row| {
            row.tool == Tool::Distance
                && row.method == Method::Direct
                && row.status == Status::Current
        }) && let Some(b) = row.inputs.last()
        {
            self.inputs.push(b.clone());
            if let Some(ray) = self.layers.last().cloned() {
                let i = self.layer_indices.last().copied().unwrap_or_default();
                self.layers = vec![ray];
                self.layer_indices = vec![i]
            }
        }
    }
    pub fn selected_record(&self) -> Option<&Record> {
        self.selected
            .and_then(|id| self.saved.records.iter().find(|r| r.id == id))
    }
    pub fn back(&mut self) {
        self.error.clear();
        if self.cross.pop().is_some() {
            return;
        }
        if self.inputs.is_empty()
            && let Some(r) = &self.latest
            && self.tool == Some(r.tool)
            && r.tool.design()
        {
            self.inputs = r.inputs.clone();
            self.replacing = Some(r.id);
        }
        self.inputs.pop();
        self.layers.pop();
        self.layer_indices.pop();
        self.replace = None;
        if self.inputs.is_empty() {
            self.replacing = None
        }
    }
    pub fn change(&mut self, id: u64, op: Change) {
        let Some(i) = self.saved.records.iter().position(|r| r.id == id) else {
            return;
        };
        match op {
            Change::Activate => {
                self.selected = Some(id);
                if self.tool == Some(self.saved.records[i].tool) && self.inputs.is_empty() {
                    self.latest = Some(self.saved.records[i].clone());
                    self.invalidate_rays();
                }
                return;
            }
            Change::Visible => {
                let r = &mut self.saved.records[i];
                r.hidden = !r.hidden;
                if let Some(latest) = self.latest.as_mut().filter(|v| v.id == id) {
                    latest.hidden = r.hidden
                }
            }
            Change::Delete => {
                self.saved.records.remove(i);
                if self.selected == Some(id) {
                    self.selected = None
                }
                if self.latest.as_ref().is_some_and(|r| r.id == id) {
                    self.latest = None
                }
                if self.replacing == Some(id) {
                    self.replacing = None
                }
            }
            Change::Remeasure => return,
        }
        self.dirty = true;
    }
    pub fn clear(&mut self, clearance: bool) {
        self.saved
            .records
            .retain(|r| r.tool.clearance() != clearance);
        if self
            .latest
            .as_ref()
            .is_some_and(|r| r.tool.clearance() == clearance)
        {
            self.latest = None
        }
        if self.selected_record().is_none() {
            self.selected = None
        }
        if self.busy
            && self
                .last_request
                .as_ref()
                .is_some_and(|q| q.tool.clearance() == clearance)
        {
            self.invalidate_job();
        }
        if self.tool.is_some_and(|t| t.clearance() == clearance) {
            self.invalidate_job();
            self.reset_draft();
            self.clear_preview();
            self.generation = self.generation.wrapping_add(1)
        }
        if !clearance {
            self.previous = None;
        }
        self.dirty = true;
    }
    pub fn set_filter(&mut self, settings: Settings) {
        if settings.two_lines != self.saved.settings.two_lines
            || settings.perpendicular != self.saved.settings.perpendicular
        {
            self.reset_draft()
        } else if settings.snaps != self.saved.settings.snaps {
            self.cross.clear();
            self.choices.clear();
            self.choice_ray = None;
            self.pending_hit = None;
            self.replace = None;
        }
        self.saved.settings = settings;
        self.dirty = true;
    }
    pub fn accept(
        &mut self,
        mut a: Anchor,
        ray: Arc<Ray>,
        layer: usize,
        scene: &Scene,
    ) -> Result<Option<Query>, String> {
        let t = self.tool.ok_or("测量已结束")?;
        if self.busy {
            return Err("请等待当前计算完成，或先停止".into());
        }
        if !a.valid() || a.hidden(scene) {
            return Err("该测点不可用，请重新选择".into());
        }
        if self.engineering.picking {
            let path = &mut self.engineering.spec.path;
            if !path.is_empty() {
                path.push('\n')
            }
            path.push_str(&format!("{:.6}, {:.6}, {:.6}", a.p[0], a.p[1], a.p[2]));
            self.engineering.report = None;
            return Ok(None);
        }
        if t == Tool::Wall
            && self.inputs.first().is_some_and(|p| p.id() == a.id())
            && self.replace != Some(0)
        {
            return Err("请选择另一构件作为墙体".into());
        }
        if t.panel() {
            if self.query.segment_only && a.segment.is_none() {
                return Err("请点选带有分支身份的直段".into());
            }
            if !self.query.segment_only {
                a.segment = None
            }
            a.mesh = Arc::default();
            if t == Tool::Structure && self.query.insulation < 3 {
                self.targets.clear()
            }
            if let Some(i) = self
                .targets
                .iter()
                .position(|x| x.refno == a.refno && x.segment == a.segment)
            {
                self.targets.remove(i);
            } else {
                self.targets.push(a)
            }
            self.clear_preview();
            self.warning.clear();
            self.last_request = None;
            return Ok(None);
        }
        if self.snaps().method() == PickMethod::Intersect {
            let next = a.operand(snap::OperandUse::Intersect).0;
            if next == Geometry::Point {
                return Err("请选择线、面或圆弧求交".into());
            }
            if let Some(first) = self.cross.first() {
                let base = if self.cross.len() == 2 {
                    let geometry::Crossing::NeedThird(line) =
                        geometry::intersect(first.geom, self.cross[1].geom, first.p)?
                    else {
                        return Err("请重新选择交点".into());
                    };
                    line
                } else {
                    first.geom
                };
                let near = if matches!(next, Geometry::Arc { .. }) {
                    a.p
                } else {
                    first.p
                };
                match geometry::intersect(base, next, near) {
                    Ok(geometry::Crossing::Position(p)) => {
                        a.p = p;
                        a.label = "交点".into();
                        a.geom = Geometry::Point;
                        a.direction = None;
                        for prev in self.cross.drain(..) {
                            if !prev.refno.is_empty() {
                                a.refs.push(prev.refno)
                            }
                        }
                    }
                    Ok(geometry::Crossing::NeedThird(_)) => {
                        a.geom = next;
                        self.cross.push(a);
                        return Ok(None);
                    }
                    Err(e) => {
                        if self.cross.len() == 2 {
                            self.cross.clear()
                        }
                        return Err(e);
                    }
                }
            } else {
                a.geom = next;
                self.cross.push(a);
                return Ok(None);
            }
        }
        if self.dimensions.edit.is_some() {
            self.dimensions.pick(&a)?;
            self.panel = Some(Panel::Dimensions);
            self.error.clear();
            return Ok(None);
        }
        if self.inputs.iter().any(|p| p.hidden(scene)) {
            self.inputs.clear();
            self.layers.clear();
            self.layer_indices.clear()
        }
        let replace = self.replace.take();
        let mut points = if replace.is_some() && self.inputs.is_empty() {
            self.latest
                .as_ref()
                .map(|r| r.inputs.clone())
                .unwrap_or_default()
        } else {
            self.inputs.clone()
        };
        if t == Tool::Wall && points.len() > 1 && replace.is_none() {
            points.truncate(1)
        }
        if matches!(t, Tool::Objects | Tool::Surface) && replace.is_some() {
            for (i, previous) in points.iter_mut().enumerate() {
                if let Some(h) = self
                    .layers
                    .get(i)
                    .and_then(|r| r.hits.get(*self.layer_indices.get(i)?))
                    && Some(i) != replace
                {
                    previous.mesh = h.mesh.clone();
                }
            }
        }
        let slot = replace.unwrap_or(points.len());
        if slot < points.len() {
            points[slot] = a
        } else if slot == points.len() {
            points.push(a)
        } else {
            return Err("换层目标已失效".into());
        }
        if slot == 0 && replace.is_none() {
            self.layers.clear();
            self.layer_indices.clear()
        }
        if slot < self.layers.len() {
            self.layers[slot] = ray;
            self.layer_indices[slot] = layer
        } else if slot == self.layers.len() {
            self.layers.push(ray);
            self.layer_indices.push(layer)
        }
        if points.len() < t.count(&self.saved.settings) {
            if t == Tool::Angle
                && self.saved.settings.two_lines
                && !matches!(
                    points[0].operand(snap::OperandUse::AngleBase).0,
                    Geometry::Line(..)
                )
            {
                return Err("请选择第一条直线".into());
            }
            self.inputs = points;
            return Ok(None);
        }
        if t.service() {
            if t == Tool::Wall {
                self.inputs = points;
                return Ok(None);
            }
            if t == Tool::Centers && points[0].id() == points[1].id() {
                return Err("请选择不同的管道分支".into());
            }
            return Ok(Some(Query {
                tool: t,
                targets: points,
                ..self.query.clone()
            }));
        }
        let row = calculate(t, &self.saved.settings, &points)?;
        self.commit(row, replace.is_some());
        Ok(None)
    }
    pub fn keep_preview(&mut self) {
        let support = self.support.is_some();
        let rows: Vec<_> = if support {
            self.support_rows()
        } else {
            self.preview
                .iter()
                .enumerate()
                .filter_map(|(i, r)| (!r.hidden).then_some(i))
                .collect()
        };
        if rows.is_empty() {
            return;
        }
        let (mut added, mut updated, mut skipped) = (0, 0, 0);
        for i in rows {
            let mut row = self.preview[i].clone();
            if let Some(old) = self.saved.records.iter().find(|x| x.same_preview(&row)) {
                row.id = old.id;
                if support && old == &row {
                    skipped += 1;
                    continue;
                }
                updated += 1;
            } else {
                added += 1;
            }
            self.retain(row);
        }
        self.show_preview = false;
        self.info = if support {
            format!("新增 {added} 条，更新 {updated} 条，跳过 {skipped} 条")
        } else {
            format!("已保留 {} 条结果", added + updated)
        };
    }
    pub fn reconcile(&mut self, changed: &HashSet<RefU64>, gone: &HashSet<RefU64>) {
        self.dimensions.invalidate(changed, gone);
        self.engineering.report = None;
        self.engineering.baseline = None;
        let mut touched = false;
        for r in self.saved.records.iter_mut().chain(self.latest.iter_mut()) {
            let mut state = None;
            for id in r.inputs.iter().flat_map(|a| {
                a.id()
                    .into_iter()
                    .chain(a.refs.iter().filter_map(|s| parse_id(s)))
            }) {
                if gone.contains(&id) {
                    state = Some(Status::Missing);
                    break;
                }
                if changed.contains(&id) {
                    state = Some(Status::Changed)
                }
            }
            if let Some(state) = state {
                r.status = state;
                touched = true
            }
        }
        if touched {
            self.dirty = true
        }
        self.design.retain(|id, data| {
            !changed.contains(id)
                && !gone.contains(id)
                && !data
                    .features
                    .iter()
                    .filter_map(|f| f.owner)
                    .any(|r| changed.contains(&r) || gone.contains(&r))
        });
        if self.inputs.iter().any(|a| {
            a.id()
                .is_some_and(|id| changed.contains(&id) || gone.contains(&id))
        }) {
            self.reset_draft()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn p(i: u32, z: f64) -> Anchor {
        Anchor::named(
            RefU64::from_two_nums(1, i as _),
            [0., 0., z],
            "表面点".into(),
        )
    }
    fn pick(s: &mut Session, a: Anchor) {
        s.accept(a, Arc::default(), 0, &Scene::default()).unwrap();
    }
    #[test]
    fn signed_results_and_scoped_history() {
        let mut s = Session::default();
        s.enter(Some(Tool::Delta), false, false);
        pick(&mut s, p(1, 30.));
        pick(&mut s, p(2, 10.));
        assert_eq!(s.latest.as_ref().unwrap().value, -20.);
        s.enter(Some(Tool::Elevation), false, false);
        pick(&mut s, p(3, -60.));
        s.saved.settings.datum = -120.;
        assert!(
            s.latest
                .as_ref()
                .unwrap()
                .label(&s.saved.settings, &s.frame)
                .contains("60.00")
        );
        s.reconcile(&[p(2, 0.).id().unwrap()].into(), &Default::default());
        assert_eq!(s.saved.records[0].status, Status::Changed);
        assert_eq!(s.saved.records[1].status, Status::Current);
        let raw = serde_json::to_string(&s.saved).unwrap();
        assert!(
            Saved::restore(&raw)
                .unwrap()
                .records
                .iter()
                .all(|r| r.hidden && r.status == Status::History)
        );
        assert!(Saved::restore("oops").is_err());
        s.clear(true);
        assert_eq!(s.saved.records.len(), 2);
    }
    #[test]
    fn continuous_undo_and_degenerate() {
        let mut s = Session::default();
        s.enter(Some(Tool::Distance), false, false);
        s.saved.settings.continuous = true;
        pick(&mut s, p(1, 0.));
        pick(&mut s, p(1, 0.));
        assert_eq!(s.latest.as_ref().unwrap().value, 0.);
        pick(&mut s, p(2, 2.));
        assert_eq!(s.saved.records.len(), 2);
        assert!(s.previous.is_some());
        s.cancel();
        s.enter(Some(Tool::Angle), false, false);
        pick(&mut s, p(1, 0.));
        pick(&mut s, p(1, 1.));
        assert!(
            s.accept(p(2, 3.), Arc::default(), 0, &Scene::default())
                .is_err()
        );
        assert_eq!(s.inputs.len(), 2);
        assert!(s.cancel());
        assert!(!s.cancel());
    }
}

#[cfg(test)]
mod regression {
    use super::*;
    fn hit(id: u32, xyz: P) -> Anchor {
        Anchor::named(RefU64::from_two_nums(7, id), xyz, "表面点".into())
    }
    fn add(s: &mut Session, id: u32, p: P) {
        s.accept(
            hit(id, p),
            Arc::new(Ray {
                revision: 1,
                ..Default::default()
            }),
            0,
            &Scene::default(),
        )
        .unwrap();
    }
    #[test]
    fn layer_replacement_is_atomic_and_cancel_drops_pending_geometry() {
        let mut s = Session::default();
        s.enter(Some(Tool::Distance), false, false);
        add(&mut s, 1, [0.; 3]);
        add(&mut s, 2, [3., 4., 0.]);
        let id = s.latest.as_ref().unwrap().id;
        s.replace = Some(1);
        add(&mut s, 3, [0., 0., 12.]);
        assert_eq!(s.saved.records.len(), 1);
        assert_eq!(s.saved.records[0].id, id);
        assert_eq!(s.saved.records[0].value, 12.);
        s.pending_hit = Some((Arc::default(), 0, false));
        assert!(s.cancel());
        assert!(s.pending_hit.is_none());
        assert_eq!(s.saved.records.len(), 1);
        s.enter(Some(Tool::Angle), false, false);
        assert!(s.inputs.is_empty() && s.latest.is_none() && s.layers.is_empty());
        assert_eq!(s.saved.records[0].value, 12.);
    }
    #[test]
    fn a_temporary_measurement_is_not_serialized_and_can_be_retained_once() {
        let mut s = Session::default();
        s.enter(Some(Tool::Distance), false, false);
        s.saved.settings.retain = false;
        add(&mut s, 1, [0.; 3]);
        add(&mut s, 2, [3., 4., 0.]);
        assert!(s.saved.records.is_empty());
        assert!(!serde_json::to_string(&s.saved).unwrap().contains("7/2"));
        let mut row = s.latest.take().unwrap();
        row.id = s.retain(row.clone());
        s.retain(row);
        assert_eq!(s.saved.records.len(), 1);
        let raw = serde_json::to_string(&s.saved).unwrap();
        assert!(Saved::restore(&raw.replace("\"version\":1", "\"version\":8")).is_err());
        assert!(
            Saved::restore(
                &raw.replace("\"points\":[[0.0,0.0,0.0],[3.0,4.0,0.0]]", "\"points\":[]")
            )
            .is_err()
        );
    }
    #[test]
    fn direction_does_not_turn_a_point_into_a_plane_for_every_command() {
        let a = hit(1, [-500., 0., 0.]);
        let mut p = hit(2, [0.; 3]);
        let n = [0.6, 0.8, 0.];
        p.source = Source::Connection;
        p.direction = Some(n);
        let settings = Settings {
            perpendicular: true,
            ..Default::default()
        };
        let measure =
            |tool, end: &Anchor| calculate(tool, &settings, &[a.clone(), end.clone()]).unwrap();
        let line = measure(Tool::Distance, &p);
        assert_eq!(line.method, Method::Perpendicular);
        assert!((line.value - 400.).abs() < 1e-8);
        assert!(distance(line.points[0], [-180., -240., 0.]) < 1e-8);
        assert_eq!(measure(Tool::Shortest, &p).value, 500.);
        assert_eq!(
            calculate(Tool::Shortest, &settings, &[p.clone(), a.clone()])
                .unwrap()
                .value,
            500.
        );
        p.source = Source::Design;
        let plane = measure(Tool::Distance, &p);
        assert_eq!(plane.value, 300.);
        assert!(distance(plane.points[0], [-320., 240., 0.]) < 1e-8);
        p.source = Source::Origin;
        p.direction = None;
        p.geom = Geometry::Arc {
            center: [-80., 60., 100.],
            rim: [-80., 60., 0.],
            normal: n,
        };
        for tool in [Tool::Distance, Tool::Shortest] {
            let r = measure(tool, &p);
            assert_eq!(r.value, 500.);
            assert!(r.points.contains(&p.p));
        }
        p.geom = Geometry::Point;
        let plain = measure(Tool::Distance, &p);
        assert_eq!(plain.method, Method::Perpendicular);
        assert_eq!(plain.value, 500.);
        p.p = a.p;
        assert!(calculate(Tool::Distance, &settings, &[a.clone(), p]).is_err());
    }
    #[test]
    fn arc_intersects_the_line_projected_onto_its_plane() {
        let circle = Geometry::Arc {
            center: [0.; 3],
            rim: [100., 0., 0.],
            normal: [0., 0., 1.],
        };
        let line = Geometry::Line([-300., 100., 50.], [300., 100., 50.]);
        for (x, y) in [(line, circle), (circle, line)] {
            let geometry::Crossing::Position(point) = geometry::intersect(x, y, [0.; 3]).unwrap()
            else {
                panic!()
            };
            assert!(distance(point, [0., 100., 0.]) < 1e-6);
        }
    }
    #[test]
    fn perpendicular_is_foot_to_source_even_outside_segment() {
        let first = hit(1, [30., 3., 4.]);
        let mut second = hit(2, [1., 0., 0.]);
        second.geom = Geometry::Line([0.; 3], [1., 0., 0.]);
        let r = calculate(
            Tool::Distance,
            &Settings {
                perpendicular: true,
                ..Default::default()
            },
            &[first, second],
        )
        .unwrap();
        assert_eq!(r.points, [[30., 0., 0.], [30., 3., 4.]]);
        assert_eq!(r.value, 5.);
        assert_eq!(
            r.components(&Settings::default(), &Frame::default()),
            "垂直 4.00 mm   水平 3.00 mm"
        );
    }
    #[test]
    fn display_conversion_does_not_change_design_coordinates() {
        let mut s = Settings::default();
        let r = calculate(
            Tool::Delta,
            &s,
            &[hit(1, [2., 3., 1200.]), hit(2, [2., 3., -300.])],
        )
        .unwrap();
        for (unit, expected) in [
            (LengthUnit::Mm, "-1500.00"),
            (LengthUnit::Cm, "-150.00"),
            (LengthUnit::M, "-1.50"),
        ] {
            s.unit = unit;
            assert_eq!(r.number(&s, &Frame::default()), expected);
        }
        s.angles = AngleUnit::Radians;
        assert_eq!(s.value(90., true).0, "1.57");
        s.angles = AngleUnit::Gradians;
        assert_eq!(s.value(90., true).0, "100.00");
        assert_eq!(r.points[1], [2., 3., -300.]);
    }
}

#[cfg(test)]
mod support_history_tests {
    use super::*;

    fn panel() -> Record {
        let points = vec![[1., 2., 3.], [21., 12., 3.]];
        let inputs = points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                Anchor::named(
                    RefU64::from_two_nums(7, (i + 1) as _),
                    *p,
                    "对应埋板".into(),
                )
            })
            .collect();
        let mut row = Record::new(Tool::Structure, Method::Support, inputs, points, 0.).unwrap();
        row.group = "对应埋板".into();
        row.id = 1;
        row
    }
    #[test]
    fn legacy_panel_only_has_a_location() {
        let saved = Saved {
            records: vec![panel()],
            ..Default::default()
        };
        let raw = serde_json::to_string(&saved).unwrap();
        let restored = Saved::restore(&raw).unwrap();
        let r = &restored.records[0];
        assert!(r.hidden && r.status == Status::History);
        assert_eq!(r.value, 0.);
        let report = r.report(&restored.settings, &Frame::default());
        assert!(
            !report.contains("ΔX") && !report.contains("方向"),
            "{report}"
        );
    }

    fn sample() -> Session {
        let mut s = Session::default();
        s.enter(Some(Tool::Structure), false, false);
        s.query.mode = Mode::Support;
        let mut groups = vec![];
        for (index, section) in ["7/30", "7/31"].into_iter().enumerate() {
            let mut r = panel();
            r.group = "埋板偏移".into();
            r.id = 0;
            r.value = distance(r.points[0], r.points[1]);
            r.versions = vec![(10, 8)];
            r.support = Some(SupportEvidence {
                relation: SupportRelation::Offset {
                    section: section.into(),
                    anchor: format!("7/{}", 41 + index),
                },
                partial: true,
                warnings: vec!["缺少网格".into()],
            });
            s.preview.push(r);
            groups.push(SupportGroup {
                title: format!("型钢 {section}"),
                basis: "PNOD".into(),
                pending: index == 1,
                kind: SupportKind::Offset {
                    start: [1., 2., 3.],
                    center: [21., 12., 3.],
                    delta: [20., 10., 0.],
                },
                parts: [20., 10., 0.]
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| SupportPart {
                        row: Some(index),
                        label: SupportLabel::Delta(i),
                        value: Some(v),
                        pending: index == 1,
                        reason: "PNOD".into(),
                        points: None,
                    })
                    .collect(),
            });
        }
        s.support = Some(SupportResult {
            source: "7/1".into(),
            versions: vec![(10, 8)],
            partial: true,
            groups,
        });
        s
    }

    #[test]
    fn support_filter_sets_scope_for_diagram_and_retention() {
        let mut s = sample();
        s.support_selection.part = Some(1);
        s.filter_support(SupportFilter {
            text: "7/31".into(),
            pending: false,
        });
        assert_eq!(s.support_group().unwrap().title, "型钢 7/31");
        assert_eq!(s.support_selection.part, None);
        assert_eq!(s.support_rows(), [1]);
        s.preview[1].hidden = true;
        s.keep_preview();
        assert!(s.saved.records.is_empty());
        s.preview[1].hidden = false;
        s.keep_preview();
        assert_eq!(s.saved.records.len(), 1);
        assert!(
            matches!(&s.saved.records[0].support.as_ref().unwrap().relation,SupportRelation::Offset{section,..} if section=="7/31")
        );
        s.filter_support(SupportFilter {
            text: "not present".into(),
            pending: false,
        });
        assert!(s.support_group().is_none());
        s.keep_preview();
        assert_eq!(s.saved.records.len(), 1);
        s.filter_support(SupportFilter {
            text: String::new(),
            pending: true,
        });
        assert_eq!(s.support_group().unwrap().title, "型钢 7/31");
        s.clear_preview();
        assert_eq!(s.support_filter, SupportFilter::default());
        assert!(s.support_group().is_none());
    }

    #[test]
    fn coincident_pairs_keep_their_id_and_evidence_after_reopen() {
        let mut s = sample();
        s.keep_preview();
        assert_eq!(s.saved.records.len(), 2);
        assert_ne!(s.saved.records[0].id, s.saved.records[1].id);
        let first = s.saved.clone();
        s.keep_preview();
        assert_eq!(s.saved, first);
        let raw = serde_json::to_string(&s.saved).unwrap();
        s.saved = Saved::restore(&raw).unwrap();
        assert_eq!(s.saved.records.len(), 2);
        for row in &s.saved.records {
            assert!(row.hidden);
            let report = row.report(&s.saved.settings, &Frame::default());
            assert!(report.contains("覆盖不完整") && report.contains("缺少网格"));
        }
        s.keep_preview();
        assert_eq!(s.saved.records.len(), 2);
        s.preview[0].versions[0].1 += 1;
        s.keep_preview();
        assert_eq!(s.saved.records.len(), 3);
        s.preview[0].method = Method::Review;
        s.keep_preview();
        assert_eq!(s.saved.records.len(), 4);
    }

    #[test]
    fn no_measured_line_for_plate_contact_or_missing_witness() {
        for contact in [Some([20., 10., 0.]), None] {
            let mut row = panel();
            let center = [0., 0., 0.];
            row.points = vec![contact.unwrap_or(center); 2];
            row.support = Some(SupportEvidence {
                partial: false,
                warnings: vec![],
                relation: SupportRelation::Panel {
                    section: "7/32".into(),
                    contact,
                    center,
                },
            });
            let saved = Saved {
                records: vec![row],
                ..Default::default()
            };
            let state = Saved::restore(&serde_json::to_string(&saved).unwrap()).unwrap();
            let restored = &state.records[0];
            assert_eq!(restored.panel_location(), Some(contact));
            let output = restored.report(&state.settings, &Frame::default());
            assert!(!output.contains("ΔX") && !output.contains("方向"));
            assert_eq!(output.contains("仅定位板件"), contact.is_none());
        }
    }
}

#[cfg(test)]
mod retention_checks {
    use super::*;
    #[test]
    fn clearing_does_not_reassign_a_dimension_source_id() {
        let mut s = Session::default();
        let a = Anchor::default();
        let b = Anchor {
            p: [2., 3., 4.],
            ..Default::default()
        };
        let row = calculate(Tool::Distance, &Settings::default(), &[a, b]).unwrap();
        let old = s.retain(row.clone());
        s.saved.records.clear();
        s.saved = Saved::restore(&serde_json::to_string(&s.saved).unwrap()).unwrap();
        assert_ne!(s.retain(row), old);
    }
}
