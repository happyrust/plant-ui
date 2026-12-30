use super::*;
use std::collections::HashMap;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OriginLink {
    pub record: u64,
    pub tool: Tool,
    pub method: Method,
    pub signed_value: f64,
    pub sources: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Local {
    pub document: Document,
    pub base_version: u64,
    #[serde(default)]
    pub links: HashMap<String, OriginLink>,
    #[serde(default)]
    pub next_id: u64,
}
impl Local {
    pub fn new(id: String) -> Self {
        Self {
            document: Document {
                document_id: id,
                ..Default::default()
            },
            base_version: 0,
            links: HashMap::new(),
            next_id: 0,
        }
    }
    pub fn read(raw: &str, id: &str) -> Result<Self, String> {
        let mut v: serde_json::Value =
            serde_json::from_str(raw).map_err(|_| "本机尺寸数据损坏，保留原文件")?;
        let doc = Document::parse(v["document"].take())?;
        if doc.document_id != id {
            return Err("尺寸文档与当前项目不匹配".into());
        }
        v["document"] = serde_json::to_value(doc).map_err(|e| e.to_string())?;
        let state: Self = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if state.links.iter().any(|(id, link)| {
            !link.signed_value.is_finite() || !state.document.records.iter().any(|r| &r.id == id)
        }) {
            return Err("尺寸来源不完整".into());
        }
        Ok(state)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    New {
        kind: Kind,
        pins: Vec<Pin>,
        axis: Option<AxisRef>,
    },
    Place {
        body: Body,
        origin: Option<OriginLink>,
    },
    Rebind {
        target: String,
        slot: usize,
    },
    Append {
        target: String,
    },
}
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Open,
    Start(Kind),
    Axis(Axis),
    Finish,
    Place,
    PlaceAt(f64, f64),
    Overall(String),
    Back,
    Cancel,
    Select(String),
    Convert(u64),
    Rebind(String, usize),
    Append(String),
    MoveLabel(String, f64, f64),
    Flip(String),
    Snap(String),
    Auto(String),
    DropLast(String),
    Delete(String),
    Undo,
    Redo,
    Export(String),
    Retry,
    Recover(bool),
}
#[derive(Clone, Debug)]
struct Change {
    index: usize,
    before: Option<Dimension>,
    after: Option<Dimension>,
    source: Option<OriginLink>,
}
#[derive(Clone, Debug)]
pub struct Editor {
    pub local: Local,
    pub edit: Option<Edit>,
    pub selected: Option<String>,
    pub actor: String,
    pub admin: bool,
    pub blocked: bool,
    pub warning: String,
    pub dirty: bool,
    pub journal_pending: bool,
    pub journal_base: Option<String>,
    pub recovery: Option<Local>,
    pub since: Option<web_time::Instant>,
    undo: Vec<Change>,
    redo: Vec<Change>,
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            local: Local::new(String::new()),
            edit: None,
            selected: None,
            actor: String::new(),
            admin: false,
            blocked: false,
            warning: String::new(),
            dirty: false,
            journal_pending: false,
            journal_base: None,
            recovery: None,
            since: None,
            undo: vec![],
            redo: vec![],
        }
    }
}
impl Editor {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() && self.edit.is_none()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty() && self.edit.is_none()
    }
    pub fn editable(&self, r: &Dimension) -> bool {
        !self.blocked
            && self.recovery.is_none()
            && !self.actor.is_empty()
            && (self.actor == r.author_id || self.admin)
    }
    pub fn visible(&self) -> bool {
        !self.local.document.records.is_empty() || self.edit.is_some()
    }
    pub fn prompt(&self) -> String {
        match &self.edit {
            None => "选择尺寸类型，或点选标注查看明细".into(),
            Some(Edit::New { kind, pins, .. }) => format!(
                "{} · {}",
                kind.label(),
                match (kind, pins.len()) {
                    (Kind::Chain, _) => "逐点选择，至少两点后结束拾点",
                    (Kind::Angular, 0) => "选择顶点",
                    (Kind::Angular, 1) => "选择第一条边",
                    (Kind::Angular, _) => "选择第二条边",
                    (Kind::Radial, 0) => "选择圆弧或圆心",
                    (Kind::Radial, 1) => "选择圆周点",
                    (_, 2) => "选择 X、Y、Z 或拾取方向",
                    (_, 0) => "选择起点",
                    _ => "选择终点",
                }
            ),
            Some(Edit::Place { .. }) => "确认放置，或在视口单击放置".into(),
            Some(Edit::Rebind { .. }) => "选择替代锚点".into(),
            Some(Edit::Append { .. }) => "选择追加点".into(),
        }
    }
    fn check(&self) -> Result<(), String> {
        if self.recovery.is_some() {
            return Err("请先处理未保存草稿".into());
        }
        if self.blocked {
            return Err("本机尺寸未能安全读取，已禁止覆盖".into());
        }
        if self.actor.trim().is_empty() {
            return Err("请先登录再编辑尺寸".into());
        }
        Ok(())
    }
    fn position(&self, id: &str) -> Result<usize, String> {
        let i = self
            .local
            .document
            .records
            .iter()
            .position(|r| r.id == id)
            .ok_or("尺寸不存在")?;
        if !self.editable(&self.local.document.records[i]) {
            return Err("仅作者或管理员可修改尺寸".into());
        }
        Ok(i)
    }
    pub fn changed(&mut self) {
        self.dirty = true;
        self.journal_pending = true;
        self.since = Some(web_time::Instant::now());
    }
    fn apply(&mut self, c: &Change, reverse: bool) -> Result<(), String> {
        self.check()?;
        let (before, after) = if reverse {
            (&c.after, &c.before)
        } else {
            (&c.before, &c.after)
        };
        let id = &before.as_ref().or(after.as_ref()).ok_or("没有编辑目标")?.id;
        if let Some(old) = before {
            if self.position(id)? != c.index
                || self.local.document.records.get(c.index) != Some(old)
            {
                return Err("尺寸已变更，请重新选择".into());
            }
        } else if self.local.document.records.iter().any(|r| &r.id == id)
            || c.index > self.local.document.records.len()
        {
            return Err("尺寸版本冲突".into());
        }
        if let Some(row) = after {
            if !self.editable(row) {
                return Err("尺寸没有编辑权限".into());
            }
            row.body.validate(row.validity == Validity::Invalid)?;
        }
        if before.is_some() {
            self.local.document.records.remove(c.index);
        }
        if let Some(row) = after {
            self.local.document.records.insert(c.index, row.clone());
            if let Some(link) = &c.source {
                self.local.links.insert(id.clone(), link.clone());
            }
            self.selected = Some(id.clone());
        } else {
            self.local.links.remove(id);
            self.selected = None;
        }
        self.changed();
        Ok(())
    }
    fn commit(&mut self, change: Change) -> Result<(), String> {
        self.apply(&change, false)?;
        self.undo.push(change);
        self.redo.clear();
        self.edit = None;
        Ok(())
    }
    fn update(
        &mut self,
        id: &str,
        f: impl FnOnce(&mut Dimension) -> Result<(), String>,
    ) -> Result<(), String> {
        let index = self.position(id)?;
        let before = self.local.document.records[index].clone();
        let mut after = before.clone();
        f(&mut after)?;
        after.updated_at = chrono::Utc::now().timestamp_millis().max(before.updated_at);
        self.commit(Change {
            index,
            before: Some(before),
            after: Some(after),
            source: self.local.links.get(id).cloned(),
        })
    }
    fn place(
        &mut self,
        body: Body,
        source: Option<OriginLink>,
        pinned: bool,
    ) -> Result<(), String> {
        body.validate(false)?;
        let stamp = chrono::Utc::now().timestamp_millis();
        let n = self.local.next_id.checked_add(1).ok_or("尺寸编号耗尽")?;
        let row = Dimension {
            id: format!("dim-{}-{stamp}-{n}", self.actor),
            author_id: self.actor.clone(),
            author_role: if self.admin { "admin" } else { "user" }.into(),
            created_at: stamp,
            updated_at: stamp,
            label_pinned: pinned,
            validity: Validity::Valid,
            body,
        };
        self.commit(Change {
            index: self.local.document.records.len(),
            before: None,
            after: Some(row),
            source,
        })?;
        self.local.next_id = n;
        Ok(())
    }
    fn stage(&mut self, finish: bool) -> Result<(), String> {
        let Some(Edit::New { pins, kind, axis }) = &self.edit else {
            return Err("请先创建尺寸".into());
        };
        let enough = match kind {
            Kind::Angular => pins.len() == 3,
            Kind::Chain => finish && pins.len() >= 2,
            Kind::Projected | Kind::Radial => pins.len() == 2 && axis.is_some(),
            Kind::Linear => pins.len() == 2,
        };
        if enough {
            let body = Body::build(*kind, pins.clone(), axis.clone())?;
            self.edit = Some(Edit::Place { body, origin: None });
        } else if finish {
            return Err("缺少测点或投影轴".into());
        }
        Ok(())
    }
    pub fn pick(&mut self, a: &Anchor) -> Result<(), String> {
        self.check()?;
        let pin = Pin::from_anchor(a, a.p, false);
        match self.edit.clone().ok_or("请先选择尺寸类型")? {
            Edit::New {
                kind,
                mut pins,
                mut axis,
            } => {
                if kind == Kind::Radial
                    && pins.is_empty()
                    && let Geometry::Arc {
                        center,
                        rim,
                        normal,
                    } = a.geom
                {
                    let mut c = Pin::from_anchor(a, center, false);
                    let mut r = Pin::from_anchor(a, rim, false);
                    for (p, slot) in [(&mut c, "center"), (&mut r, "rim")] {
                        if let Some(s) = p.semantic_ref.as_mut() {
                            s.source = "arc".into();
                            s.candidate_id = Some(format!("{}:{slot}", a.caption()));
                        }
                    }
                    pins = vec![c, r];
                    axis = Some(AxisRef::picked(normal, a));
                } else if matches!(kind, Kind::Projected | Kind::Radial) && pins.len() == 2 {
                    let n = match a.geom {
                        Geometry::Line(x, y) => (V::from(y) - V::from(x)).into(),
                        Geometry::Plane(_, n) | Geometry::Arc { normal: n, .. } => n,
                        _ => a.direction.ok_or("请选择带方向的锚点或设计轴")?,
                    };
                    axis = Some(AxisRef::picked(unit(n)?.into(), a))
                } else {
                    pins.push(pin)
                }
                let old = self.edit.replace(Edit::New { kind, pins, axis });
                if let Err(e) = self.stage(false) {
                    self.edit = old;
                    return Err(e);
                }
            }
            Edit::Rebind { target, slot } => self.update(&target, |r| {
                r.body.rebind(slot, pin)?;
                r.validity = if r.body.pins().iter().all(|p| p.snapshot.is_some()) {
                    Validity::Valid
                } else {
                    Validity::Invalid
                };
                Ok(())
            })?,
            Edit::Append { target } => self.update(&target, |r| {
                let Body::Chain {
                    anchors,
                    directions,
                    ..
                } = &mut r.body
                else {
                    return Err("请选择链式尺寸".into());
                };
                anchors.push(pin);
                *directions = None;
                Ok(())
            })?,
            Edit::Place { .. } => return Err("请在视口放置或点确认放置".into()),
        }
        Ok(())
    }
    pub fn command(&mut self, cmd: Command, rows: &[Record], frame: &Frame) -> Result<(), String> {
        use Command::*;
        match cmd {
            Open | Export(_) => return Ok(()),
            Recover(accept) => {
                if let Some(local) = self.recovery.take() {
                    if accept {
                        if self.actor.is_empty()
                            || self.blocked
                            || local.base_version != self.local.base_version
                        {
                            self.recovery = Some(local);
                            return Err("草稿与当前文档版本不一致，禁止直接覆盖".into());
                        }
                        self.local = local;
                        self.undo.clear();
                        self.redo.clear();
                        self.selected = None;
                        self.changed();
                    }
                }
                return Ok(());
            }
            Select(id) => {
                self.selected = Some(id);
                return Ok(());
            }
            Back => {
                match &mut self.edit {
                    Some(Edit::New { axis, .. }) if axis.is_some() => *axis = None,
                    Some(Edit::New { pins, .. }) if !pins.is_empty() => {
                        pins.pop();
                    }
                    Some(Edit::Place { body, origin: None }) => {
                        let mut pins: Vec<_> = body.pins().into_iter().cloned().collect();
                        if matches!(body, Body::Angular { .. } | Body::Linear { .. }) {
                            pins.pop();
                        }
                        self.edit = Some(Edit::New {
                            kind: body.kind(),
                            pins,
                            axis: None,
                        });
                    }
                    _ => self.edit = None,
                }
                return Ok(());
            }
            Cancel => {
                self.edit = None;
                return Ok(());
            }
            Retry => {
                self.check()?;
                self.changed();
                return Ok(());
            }
            _ => self.check()?,
        }
        match cmd {
            Start(kind) => {
                self.edit = Some(Edit::New {
                    kind,
                    pins: vec![],
                    axis: None,
                })
            }
            Axis(axis) => {
                let Some(Edit::New {
                    axis: target,
                    kind: Kind::Projected | Kind::Radial,
                    ..
                }) = &mut self.edit
                else {
                    return Err("当前步骤不需要定轴".into());
                };
                *target = Some(AxisRef::DesignAxis { axis });
                self.stage(false)?;
            }
            Finish => self.stage(true)?,
            Place | PlaceAt(..) => {
                let Some(Edit::Place { mut body, origin }) = self.edit.clone() else {
                    return Err("请先完成拾取".into());
                };
                if let PlaceAt(t, offset) = cmd {
                    body.position_label(t, offset)?;
                }
                self.place(body, origin, matches!(cmd, PlaceAt(..)))?
            }
            Convert(id) => {
                let row = rows.iter().find(|r| r.id == id).ok_or("请先保留测量结果")?;
                let body = Body::convert(row, frame)?;
                let origin = OriginLink {
                    record: id,
                    tool: row.tool,
                    method: row.method,
                    signed_value: row.reading(frame),
                    sources: row.inputs.iter().map(Anchor::caption).collect(),
                };
                self.edit = Some(Edit::Place {
                    body,
                    origin: Some(origin),
                });
            }
            Rebind(target, slot) => {
                self.position(&target)?;
                self.edit = Some(Edit::Rebind { target, slot })
            }
            Append(target) => {
                self.position(&target)?;
                self.edit = Some(Edit::Append { target })
            }
            Delete(id) => {
                let index = self.position(&id)?;
                self.commit(Change {
                    index,
                    before: Some(self.local.document.records[index].clone()),
                    after: None,
                    source: self.local.links.get(&id).cloned(),
                })?;
            }
            Undo | Redo => {
                if self.edit.is_some() {
                    return Err("请先完成或取消当前编辑".into());
                }
                let reverse = matches!(cmd, Undo);
                let c = if reverse {
                    self.undo.last()
                } else {
                    self.redo.last()
                }
                .cloned()
                .ok_or("没有可撤销或重做的操作")?;
                self.apply(&c, reverse)?;
                if reverse {
                    self.undo.pop();
                    self.redo.push(c)
                } else {
                    self.redo.pop();
                    self.undo.push(c)
                }
            }
            Overall(ref id)
            | Flip(ref id)
            | Snap(ref id)
            | DropLast(ref id)
            | Auto(ref id)
            | MoveLabel(ref id, ..) => self.update(id, |row| {
                match (&cmd, &mut row.body) {
                    (Overall(_), Body::Chain { show_overall, .. }) => {
                        *show_overall = !*show_overall
                    }
                    (Flip(_), Body::Angular { placement, .. }) => {
                        placement.arc_choice = if placement.arc_choice == ArcChoice::Minor {
                            ArcChoice::Major
                        } else {
                            ArcChoice::Minor
                        }
                    }
                    (Flip(_), Body::Radial { display, .. }) => {
                        *display = if *display == Display::Radius {
                            Display::Diameter
                        } else {
                            Display::Radius
                        }
                    }
                    (
                        Flip(_),
                        Body::Linear { placement, .. }
                        | Body::Projected { placement, .. }
                        | Body::Chain { placement, .. },
                    ) => placement.side *= -1,
                    (Snap(_), Body::Angular { placement, .. }) => {
                        placement.orthogonal_snap = !placement.orthogonal_snap
                    }
                    (
                        DropLast(_),
                        Body::Chain {
                            anchors,
                            directions,
                            ..
                        },
                    ) if anchors.len() > 2 => {
                        anchors.pop();
                        *directions = None;
                    }
                    (Auto(_), body) => {
                        body.position_label(0.5, 150.)?;
                        row.label_pinned = false
                    }
                    (MoveLabel(_, t, offset), body) => {
                        body.position_label(*t, *offset)?;
                        row.label_pinned = true
                    }
                    _ => return Err("不适用于当前尺寸或剩余点不足".into()),
                }
                Ok(())
            })?,
            _ => unreachable!(),
        }
        Ok(())
    }
    pub fn invalidate(&mut self, changed: &HashSet<RefU64>, gone: &HashSet<RefU64>) {
        let affected = |pin: &Pin| {
            pin.id()
                .is_some_and(|id| changed.contains(&id) || gone.contains(&id))
        };
        let mut updated = false;
        for r in &mut self.local.document.records {
            let mut missing = false;
            let mut clear = |pin: &mut Pin| {
                if affected(pin) && pin.snapshot.take().is_some() {
                    missing = true
                }
            };
            match &mut r.body {
                Body::Linear { a, b, .. } | Body::Projected { a, b, .. } => {
                    clear(a);
                    clear(b);
                }
                Body::Radial { center, rim, .. } => {
                    clear(center);
                    clear(rim);
                }
                Body::Angular {
                    vertex,
                    ray_a,
                    ray_b,
                    ..
                } => {
                    clear(vertex);
                    clear(ray_a);
                    clear(ray_b);
                }
                Body::Chain { anchors, .. } => anchors.iter_mut().for_each(clear),
            }
            if missing {
                r.validity = Validity::Invalid;
                updated = true;
            }
        }
        if updated
            || match self.edit.as_ref() {
                Some(Edit::New { pins, .. }) => pins.iter().any(affected),
                Some(Edit::Place { body, .. }) => body.pins().into_iter().any(affected),
                _ => false,
            }
        {
            self.edit = None
        }
        if updated {
            self.undo.clear();
            self.redo.clear();
            self.changed()
        }
    }
}
impl Body {
    pub fn position_label(&mut self, t: f64, offset_mm: f64) -> Result<(), String> {
        if !t.is_finite() || !offset_mm.is_finite() {
            return Err("放置位置无效".into());
        }
        match self {
            Self::Linear { placement, .. }
            | Self::Projected { placement, .. }
            | Self::Chain { placement, .. } => {
                placement.label_t = t.clamp(0., 1.);
                placement.offset_m = offset_mm.abs() / 1000.;
                placement.side = if offset_mm < 0. { -1 } else { 1 };
            }
            Self::Radial { placement, .. } => {
                placement.label_distance_m = offset_mm.abs().max(1.) / 1000.
            }
            Self::Angular { placement, .. } => {
                placement.label_t = t.clamp(0., 1.);
                placement.radius_m = Some(offset_mm.abs().max(1.) / 1000.)
            }
        }
        Ok(())
    }
}
