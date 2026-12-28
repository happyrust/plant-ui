//! The host owns measurement lifetimes, storage and model-service requests.
//! A viewport change expires rays only. A project change retires every request.
mod design;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod http_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod live_tests;
mod service;
use super::{App, data, model_update_api, spatial_actions};
use crate::spatial_api::Identity;
use glam::DMat4;
use plant_ui::{ModelRecord, RefU64, measurement::*, room_range::parse_id, settings::ReadFaceKind};
use plant_ui_view3d::View3d;
use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
static NEXT: AtomicU64 = AtomicU64::new(1);
fn token() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) enum Request {
    Design(u64, RefU64, bool, bool),
    Compute(u64, Box<Query>, Arc<AtomicBool>),
}
pub(crate) enum Reply {
    Design(u64, RefU64, bool, Result<DesignData, String>),
    Compute(u64, Result<Output, String>),
    Progress(u64, usize, usize),
}
impl Request {
    pub(crate) fn unavailable(self) -> Reply {
        let why = "模拟模式没有模型服务数据，请连接模型服务或使用自由表面".to_string();
        match self {
            Self::Design(n, id, _, frame) => Reply::Design(n, id, frame, Err(why)),
            Self::Compute(n, ..) => Reply::Compute(n, Err(why)),
        }
    }
}
pub(crate) async fn run(
    base: &str,
    identity: &Identity,
    req: Request,
    progress: impl Fn(Reply),
) -> Reply {
    match req {
        Request::Design(n, id, parent, frame) => Reply::Design(
            n,
            id,
            frame,
            design::resolve(base, identity, id, parent, !frame).await,
        ),
        Request::Compute(n, job, cancel) => {
            let response = service::compute(base, identity, *job, &cancel, |i, count| {
                if i == 0 || i % 8 == 0 || i + 1 == count {
                    progress(Reply::Progress(n, i, count))
                }
            })
            .await;
            Reply::Compute(n, response)
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
struct Model {
    placement: [f64; 16],
    shape: u64,
    noun: String,
}
impl Model {
    fn of(r: &ModelRecord) -> Self {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for item in &r.insts {
            item.geo_hash.hash(&mut h);
            item.transform
                .to_matrix()
                .to_cols_array()
                .map(f32::to_bits)
                .hash(&mut h);
        }
        Self {
            placement: r.world_trans.to_matrix().to_cols_array().map(f64::from),
            shape: h.finish(),
            noun: r.generic.clone(),
        }
    }
}
type ModelKey = (RefU64, Option<plant_ui::TubeSegment>);
#[derive(Default)]
pub(super) struct Runtime {
    key: String,
    blocked: bool,
    revision: u64,
    refresh: u64,
    cache_token: u64,
    frame_token: u64,
    cancel: Option<Arc<AtomicBool>>,
    models: HashMap<ModelKey, Model>,
    fetch: Option<(u64, Vec<RefU64>, Option<[[f32; 2]; 2]>)>,
    pending_source: Option<Anchor>,
    pending_record: Option<Record>,
    versions: HashMap<u32, i64>,
    delayed: Option<(RefU64, web_time::Instant)>,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop()
    }
}
impl Runtime {
    fn stop(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.store(true, Ordering::Relaxed)
        }
        self.pending_record = None;
        self.pending_source = None;
        self.fetch = None
    }
    fn recover_mesh(
        &self,
        row: &Record,
        instances: &[Anchor],
        settings: &Settings,
    ) -> Result<Record, String> {
        let mut inputs = row.inputs.clone();
        if inputs.len() != 2 {
            return Err("原记录缺少两个测点".into());
        }
        for (index, a) in inputs.iter_mut().enumerate() {
            if row.method == Method::Mesh && index == 0 {
                self.remap(a)?;
                continue;
            }
            let mut matches = instances
                .iter()
                .filter(|m| m.id() == a.id() && m.segment == a.segment);
            let first = matches.next().ok_or("请先显示被测构件，再重测")?;
            let selected = if matches.next().is_none() {
                first
            } else {
                instances
                    .iter()
                    .find(|m| {
                        m.id() == a.id()
                            && m.segment == a.segment
                            && m.instance == a.instance
                            && a.instance != 0
                    })
                    .ok_or("构件包含多个网格，原实例已变更，请重新拾取")?
            };
            if row.method == Method::Sample {
                self.remap(a)?
            }
            a.mesh = selected.mesh.clone();
            a.instance = selected.instance;
            self.stamp(a);
        }
        let mut result = calculate(row.tool, settings, &inputs)?;
        result.id = row.id;
        result.hidden = row.hidden;
        Ok(result)
    }
    fn stamp(&self, a: &mut Anchor) {
        if let Some(model) = a
            .id()
            .and_then(|r| self.models.get(&(r, a.segment.clone())))
        {
            a.placement = Some(model.placement);
            a.shape = Some(model.shape);
        }
    }
    pub(super) fn models(
        &mut self,
        s: &mut Session,
        records: &[ModelRecord],
        stale: Option<&[RefU64]>,
        replace: bool,
    ) {
        let mut gone = HashSet::new();
        let mut changed = HashSet::new();
        let mut next: HashMap<ModelKey, Model> = HashMap::new();
        for r in records {
            let id = r.refno.refno();
            let key = (id, r.tube.clone());
            let model = Model::of(r);
            if self.models.get(&key).is_some_and(|old| *old != model) {
                changed.insert(id);
            }
            next.insert(key, model);
        }
        if stale.is_some() || replace {
            let remove = stale
                .unwrap_or_default()
                .iter()
                .copied()
                .collect::<HashSet<_>>();
            self.models.retain(|key, _| {
                if replace || remove.contains(&key.0) {
                    if !next.contains_key(key) {
                        gone.insert(key.0);
                    }
                    false
                } else {
                    true
                }
            });
        }
        for ((id, _), _) in &next {
            if gone.remove(id) {
                changed.insert(*id);
            }
        }
        self.models.extend(next);
        if !changed.is_empty() || !gone.is_empty() {
            self.stop();
            s.invalidate_job();
            s.invalidate_rays();
            s.loading.clear();
            self.cache_token = token();
            s.reconcile(&changed, &gone);
            s.clear_preview();
        }
        for row in &mut s.saved.records {
            if row.status == Status::Missing
                && row.inputs.iter().all(|a| {
                    a.id()
                        .is_none_or(|r| self.models.contains_key(&(r, a.segment.clone())))
                })
            {
                row.status = Status::Changed;
            }
        }
    }
    fn remap(&self, a: &mut Anchor) -> Result<(), String> {
        let Some(id) = a.id() else { return Ok(()) };
        let model = self
            .models
            .get(&(id, a.segment.clone()))
            .ok_or("请先显示被测构件")?;
        if a.shape != Some(model.shape) || !a.refs.is_empty() {
            return Err("几何或关联特征已变更，请重新拾取".into());
        }
        let old = DMat4::from_cols_array(&a.placement.ok_or("缺少测点变换，请重新拾取")?);
        let delta = DMat4::from_cols_array(&model.placement) * old.inverse();
        if !delta.is_finite() {
            return Err("测点变换无效，请重新拾取".into());
        }
        a.p = delta.transform_point3(a.p.into()).into();
        a.geom = a.geom.transformed(delta);
        a.direction = a.direction.and_then(|d| {
            delta
                .transform_vector3(d.into())
                .try_normalize()
                .map(Into::into)
        });
        self.stamp(a);
        Ok(())
    }
}
impl App {
    fn bind_survey(&mut self) {
        let key = spatial_actions::key_for(&[
            &model_update_api::base_url(),
            &self.vm.project,
            &self.mdb,
            &self.namespace,
            &self.vm.user,
        ]);
        let key = format!("{key}-measure");
        if self.survey.key == key {
            return;
        }
        let models = if self.survey.key.is_empty() {
            std::mem::take(&mut self.survey.models)
        } else {
            Default::default()
        };
        self.survey = Runtime::default();
        self.survey.models = models;
        self.survey.cache_token = token();
        self.survey.key = key;
        self.vm.measurement = Session::default();
        self.vm.measuring = false;
        match spatial_actions::store(&self.survey.key, None)
            .and_then(|s| s.as_deref().map(Saved::restore).transpose())
        {
            Ok(Some(saved)) => self.vm.measurement.saved = saved,
            Ok(None) => (),
            Err(e) => {
                self.vm.measurement.storage_error = e;
                self.survey.blocked = true
            }
        }
    }
    fn request_design(&mut self, id: RefU64, frame: bool, owner: bool) {
        let s = &mut self.vm.measurement;
        if self.read_face == ReadFaceKind::Store {
            s.pending_hit = None;
            s.error = "设计捕捉和构件参考系需要模型服务".into();
            return;
        }
        let n = if frame {
            s.frame_pending = true;
            self.survey.frame_token = token();
            self.survey.frame_token
        } else {
            if s.design.contains_key(&id) || !s.loading.insert(id) {
                return;
            }
            self.survey.cache_token
        };
        let req = Request::Design(n, id, owner, frame);
        if self.bridge.req.send(data::Req::Survey(req)).is_err() {
            s.loading.remove(&id);
            s.frame_pending = false;
            s.error = "模型查询线程已停止".into();
        }
    }
    pub(super) fn sync_measurement(&mut self, view: &mut View3d) {
        self.bind_survey();
        let s = &mut self.vm.measurement;
        if self.survey.refresh != self.vm.refresh_generation {
            self.survey.refresh = self.vm.refresh_generation;
            self.survey.stop();
            s.invalidate_job();
            self.survey.cache_token = token();
            self.survey.frame_token = token();
            s.frame_pending = false;
            s.design.clear();
            s.loading.clear();
            s.invalidate_rays();
            s.clear_preview();
            s.warning.clear();
            self.survey.versions.clear();
        }
        if view.pick_revision != self.survey.revision {
            self.survey.revision = view.pick_revision;
            s.invalidate_rays();
            self.survey.delayed = None;
        }
        let (click, hover) = view.take_measure_rays();
        if let Some(ray) = hover {
            s.hover = ray.filter(|v| v.revision == view.pick_revision && s.interactive());
            self.survey.delayed = s
                .hover
                .as_ref()
                .and_then(|r| r.hits.first())
                .map(|h| (h.id, web_time::Instant::now()));
        }
        if let Some(ray) = click.filter(|r| r.revision == view.pick_revision && s.interactive()) {
            s.click = Some(ray)
        }
        if let Some((n, instances)) = view.take_measure_objects()
            && n == s.serial
        {
            s.busy = false;
            s.progress = None;
            if let Some(old) = self.survey.pending_record.take() {
                if old.tool == Tool::PipeWall {
                    let mut source = old.inputs[0].clone();
                    if let Err(e) = self.survey.remap(&mut source) {
                        s.error = e;
                        return;
                    }
                    let mut matches = instances
                        .iter()
                        .filter(|a| a.id() == source.id() && a.segment == source.segment);
                    let candidate = matches.next();
                    let Some(item) = candidate.filter(|_| matches.next().is_none()).or_else(|| {
                        instances.iter().find(|a| {
                            a.id() == source.id()
                                && a.segment == source.segment
                                && a.instance == source.instance
                                && a.instance != 0
                        })
                    }) else {
                        s.error = "请显示原管道，或重新拾取明确的实例".into();
                        return;
                    };
                    source.mesh = item.mesh.clone();
                    source.instance = item.instance;
                    s.replacing = Some(old.id);
                    self.survey_query(Query {
                        tool: Tool::PipeWall,
                        targets: vec![source],
                        ..Default::default()
                    });
                    return;
                }
                match self
                    .survey
                    .recover_mesh(&old, &instances, &s.saved.settings)
                {
                    Ok(row) if s.saved.records.iter().any(|r| r.id == row.id) => {
                        if s.latest.as_ref().is_some_and(|r| r.id == row.id) {
                            s.latest = Some(row.clone())
                        }
                        s.retain(row);
                        s.info = "已按当前网格重测".into();
                        s.error.clear();
                    }
                    Err(e) => s.error = e,
                    _ => (),
                }
            } else if let Some(source) = self.survey.pending_source.take() {
                let mut winner = None;
                let mut best = f64::INFINITY;
                for candidate in instances {
                    if let Some(pair) =
                        geometry::sampled(&source.mesh, &candidate.mesh, source.p, None)
                    {
                        let d = distance(pair[0], pair[1]);
                        if d < best {
                            best = d;
                            winner = Some((candidate, pair))
                        }
                    }
                }
                if let Some((mut target, pair)) = winner {
                    let mut source = source;
                    source.mesh = Arc::default();
                    target.mesh = Arc::default();
                    source.p = pair[0];
                    target.p = pair[1];
                    self.survey.stamp(&mut source);
                    self.survey.stamp(&mut target);
                    if let Ok(row) = Record::new(
                        Tool::PipeWall,
                        Method::Sample,
                        vec![source, target],
                        pair.to_vec(),
                        best,
                    ) {
                        s.commit(row, false)
                    }
                    s.layers.clear();
                    s.layer_indices.clear();
                    s.last_request = None;
                } else {
                    s.replacing = None;
                    s.error = "候选墙柱没有已显示的网格，请先加载并显示".into()
                }
            } else {
                for mut item in instances {
                    if s.query.segment_only && item.segment.is_none() {
                        continue;
                    }
                    if !s.query.segment_only {
                        item.segment = None
                    }
                    if !s
                        .targets
                        .iter()
                        .any(|t| t.refno == item.refno && t.segment == item.segment)
                    {
                        s.targets.push(item)
                    }
                }
                s.box_pick = false;
                s.pick_list = false;
                s.clear_preview();
            }
        }
    }
    pub(super) fn flush_survey(&mut self, view: &mut View3d) {
        if let Some((n, ids, rect)) = self.survey.fetch.take() {
            view.measure_objects(n, ids, rect)
        }
        let s = &mut self.vm.measurement;
        if s.dirty && !self.survey.blocked && !self.survey.key.is_empty() {
            s.dirty = false;
            s.storage_error = serde_json::to_string(&s.saved)
                .map_err(|e| e.to_string())
                .and_then(|raw| spatial_actions::store(&self.survey.key, Some(&raw)))
                .err()
                .map(|e| format!("本机保存失败，记录仍保留在内存中。{e}"))
                .unwrap_or_default();
        }
        if !s.busy && self.survey.cancel.is_some() {
            self.survey.stop()
        }
        if s.design_needed()
            && let Some((id, start)) = self.survey.delayed
            && start.elapsed().as_millis() >= 80
        {
            self.survey.delayed = None;
            self.request_design(id, false, false);
        }
    }
    fn survey_query(&mut self, mut q: Query) {
        if self.read_face == ReadFaceKind::Store {
            self.vm.measurement.error = "请切换到模型服务供数".into();
            return;
        }
        let s = &mut self.vm.measurement;
        if q.mode == Mode::Support {
            s.clear_preview();
            s.warning.clear();
        }
        if q.use_scene {
            q.targets = self
                .vm
                .room_range
                .scene
                .tubes
                .iter()
                .flat_map(|(&id, segments)| {
                    segments.iter().filter_map(move |(seg, &vis)| {
                        vis.then(|| {
                            let mut a = Anchor::named(id, [0.; 3], "直段".into());
                            a.segment = Some(seg.clone());
                            a
                        })
                    })
                })
                .collect();
            if q.targets.is_empty() {
                q.targets = self
                    .survey
                    .models
                    .iter()
                    .filter(|((id, _), m)| {
                        m.noun == "TUBI" && !self.vm.room_range.scene.hit_hidden(*id, None)
                    })
                    .map(|((id, _), _)| Anchor::named(*id, [0.; 3], "BRAN".into()))
                    .collect();
            }
            // 场景表按哈希迭代。固定分支顺序，避免同一管排重算后首尾翻转和重复保留。
            q.targets.sort_by_key(|a| a.id().map(|id| id.0));
        }
        if let Err(e) = q.validate() {
            s.error = e;
            return;
        }
        let original_source = q.targets.first().cloned();
        if q.tool != Tool::Wall
            && q.mode != Mode::Support
            && q.insulation < 3
            && q.refine.is_empty()
        {
            for a in &mut q.targets {
                if let Some(id) = a.id()
                    && let Some(branch) = self
                        .tree
                        .dimension_branch(id)
                        .or_else(|| s.design.get(&id).and_then(|d| d.branch))
                {
                    a.refno = branch.to_slash_string();
                    a.label = "BRAN".into()
                }
            }
        }
        self.survey.stop();
        s.busy = true;
        s.serial = token();
        s.progress = None;
        s.error.clear();
        s.info.clear();
        s.warning.clear();
        let stop = Arc::new(AtomicBool::new(false));
        self.survey.cancel = Some(stop.clone());
        if q.tool == Tool::PipeWall {
            self.survey.pending_source = original_source;
        }
        s.last_request = Some(q.clone());
        if self
            .bridge
            .req
            .send(data::Req::Survey(Request::Compute(
                s.serial,
                Box::new(q),
                stop,
            )))
            .is_err()
        {
            s.busy = false;
            s.error = "模型查询线程已停止".into()
        }
    }
    pub(super) fn survey_reply(&mut self, reply: Reply) {
        let s = &mut self.vm.measurement;
        match reply {
            Reply::Progress(n, i, total) if s.serial == n && s.busy => {
                s.progress = Some((i, total))
            }
            Reply::Design(n, id, frame, result) => {
                if frame {
                    if self.survey.frame_token != n || !s.frame_pending {
                        return;
                    }
                    s.frame_pending = false;
                    match result.and_then(|d| d.frame.ok_or("参考轴无效，请重选".to_owned()))
                    {
                        Ok(f) => {
                            s.frame = f;
                            s.error.clear()
                        }
                        Err(e) => s.error = e,
                    }
                } else {
                    if n != self.survey.cache_token || !s.loading.remove(&id) {
                        return;
                    }
                    let data = result.unwrap_or_else(|note| DesignData {
                        note,
                        ..Default::default()
                    });
                    if data
                        .versions
                        .iter()
                        .any(|(db, no)| self.survey.versions.get(db).is_some_and(|old| old > no))
                    {
                        s.error = "连接点数据已过期，请重试".into();
                        s.pending_hit = None;
                        return;
                    }
                    for &(db, no) in &data.versions {
                        self.survey.versions.insert(db, no);
                    }
                    if s.design.len() >= 256 {
                        s.design.clear()
                    }
                    s.design.insert(id, data);
                }
            }
            Reply::Compute(n, result) if n == s.serial && s.busy => {
                s.progress = None;
                s.busy = false;
                let out = match result {
                    Ok(out) => out,
                    Err(e) => {
                        s.replacing = None;
                        s.error = e;
                        return;
                    }
                };
                if out
                    .records
                    .iter()
                    .flat_map(|r| &r.versions)
                    .chain(out.support.iter().flat_map(|r| &r.versions))
                    .any(|(db, no)| self.survey.versions.get(db).is_some_and(|old| old > no))
                {
                    s.error = "测量结果版本过旧，请重算".into();
                    return;
                }
                for &(db, no) in out
                    .records
                    .iter()
                    .flat_map(|r| &r.versions)
                    .chain(out.support.iter().flat_map(|r| &r.versions))
                {
                    self.survey
                        .versions
                        .entry(db)
                        .and_modify(|n| *n = (*n).max(no))
                        .or_insert(no);
                }
                s.warning = out.warnings.join("\n");
                let Some(job) = s.last_request.as_ref() else {
                    return;
                };
                if job.tool == Tool::PipeWall {
                    if out.candidates.is_empty() {
                        s.replacing = None;
                        s.error = "未找到墙柱候选".into();
                        return;
                    }
                    if self.survey.pending_source.is_none() {
                        self.survey.pending_source = job.targets.first().cloned();
                    }
                    self.survey.fetch = Some((n, out.candidates, None));
                    s.busy = true;
                    return;
                }
                let mut records = out.records;
                for row in &mut records {
                    for a in &mut row.inputs {
                        self.survey.stamp(a)
                    }
                }
                if !job.refine.is_empty() {
                    for (prev, row) in job.refine.iter().zip(records) {
                        if prev.id != 0 {
                            if let Some(old) = s.saved.records.iter_mut().find(|r| r.id == prev.id)
                            {
                                *old = row;
                                s.dirty = true
                            }
                        } else if let Some(old) = s.preview.iter_mut().find(|r| **r == *prev) {
                            *old = row
                        }
                    }
                    s.info = if s.warning.is_empty() {
                        "已完成精算复核"
                    } else {
                        "复核完成，请查看数据与覆盖提示"
                    }
                    .into();
                    return;
                }
                if job.tool.panel() {
                    s.info = format!("共 {} 条结果", records.len());
                    s.support = out.support;
                    s.support_selection = SupportSelection::default();
                    s.preview = records;
                    s.show_preview = true;
                    return;
                }
                if job.tool == Tool::Centers {
                    s.saved
                        .records
                        .retain(|r| r.tool != Tool::Centers || r.group != out.group);
                    s.latest = None;
                    s.dirty = true;
                }
                s.inputs.clear();
                s.layers.clear();
                s.layer_indices.clear();
                let count = records.len();
                for r in records {
                    s.commit(r, false)
                }
                s.info = format!("已计算 {count} 条");
            }
            _ => (),
        }
    }
    fn choose_survey(&mut self, a: Anchor, ray: Arc<Ray>, layer: usize) {
        let mut a = a;
        self.survey.stamp(&mut a);
        let s = &mut self.vm.measurement;
        s.choices.clear();
        s.choice_ray = None;
        s.error.clear();
        s.info.clear();
        match s.accept(a, ray, layer, &self.vm.room_range.scene) {
            Ok(Some(job)) => self.survey_query(job),
            Ok(None) => (),
            Err(e) => s.error = e,
        }
    }
    fn remeasure(&mut self, id: u64) {
        let s = &mut self.vm.measurement;
        let Some(mut row) = s.saved.records.iter().find(|r| r.id == id).cloned() else {
            return;
        };
        if row.status == Status::Missing {
            s.error = "所测构件已移出场景，请先重新加载".into();
            return;
        }
        if row.tool.service() {
            if row.tool == Tool::PipeWall {
                let Some(mut source) = row.inputs.first().cloned() else {
                    return;
                };
                if let Err(e) = self.survey.remap(&mut source) {
                    s.error = e;
                    return;
                }
                if source.id().is_none() {
                    s.error = "缺少管道身份".into();
                    return;
                }
                self.survey.stop();
                s.busy = true;
                s.serial = token();
                self.survey.fetch = Some((s.serial, vec![source.id().unwrap()], None));
                self.survey.pending_record = Some(row);
                return;
            }
            if matches!(
                row.method,
                Method::Support | Method::Review | Method::Insulation
            ) {
                s.error = "请在原工具中核对输入并重新计算".into();
                return;
            }
            let mut q = Query {
                tool: row.tool,
                targets: row.inputs.clone(),
                ..Default::default()
            };
            if row.tool == Tool::Centers {
                q.mode = Mode::Pairs;
            } else if row.tool == Tool::Rows
                || matches!(
                    row.method,
                    Method::Gap | Method::EstimatedGap | Method::Center
                )
            {
                s.error = "请在排管面板按当前显示范围重新检查".into();
                return;
            } else {
                q.refine = vec![row]
            }
            self.survey_query(q);
            return;
        }
        if matches!(row.method, Method::Mesh | Method::Sample) {
            self.survey.stop();
            s.busy = true;
            s.serial = token();
            self.survey.fetch = Some((
                s.serial,
                row.inputs.iter().filter_map(Anchor::id).collect(),
                None,
            ));
            self.survey.pending_record = Some(row);
            return;
        }
        for a in &mut row.inputs {
            if let Err(e) = self.survey.remap(a) {
                s.error = e;
                return;
            }
        }
        let settings = Settings {
            two_lines: row.method == Method::LineAngle,
            perpendicular: row.method == Method::Perpendicular,
            ..s.saved.settings.clone()
        };
        match calculate(row.tool, &settings, &row.inputs) {
            Ok(mut result) => {
                result.id = id;
                s.retain(result.clone());
                if s.latest.as_ref().is_some_and(|r| r.id == id) {
                    s.latest = Some(result)
                }
                s.error.clear();
                s.info = "已按最新构件重测".into()
            }
            Err(e) => s.error = e,
        }
    }
    pub(super) fn measure_action(&mut self, action: Action) {
        let store = self.read_face == ReadFaceKind::Store;
        let s = &mut self.vm.measurement;
        match action {
            Action::OpenSupport => {
                self.state
                    .focus(plant_ui::workbench::Pane::SupportCalculation);
                if !s.support_active() {
                    self.survey.stop();
                    self.survey.cache_token = token();
                    s.enter(Some(Tool::Structure), false, store);
                    s.query.mode = Mode::Support;
                    s.query.nouns.clear();
                    self.vm.room_range.picking = None;
                    if let Some(id) = self.vm.selection.primary() {
                        s.targets.push(Anchor::named(
                            id,
                            [0.; 3],
                            self.tree.noun_of(id).unwrap_or("构件").into(),
                        ));
                    }
                }
                s.panel = None;
            }
            Action::FilterSupport(filter) => s.filter_support(filter),
            Action::SupportFocus(sel) => {
                if let Some(data) = s.support.as_ref()
                    && let Some(g) = data.groups.get(sel.group)
                    && s.support_filter.matches(data, g)
                    && sel.part.is_none_or(|i| i < g.parts.len())
                {
                    s.support_selection = sel;
                    s.show_preview = true;
                    if let Some(row) = sel
                        .part
                        .and_then(|i| g.parts[i].row)
                        .and_then(|i| s.preview.get_mut(i))
                    {
                        row.hidden = false;
                    }
                }
            }
            Action::Start(t) => {
                if t.service() && store {
                    s.error = "需切换到模型服务供数".into();
                    return;
                }
                self.survey.stop();
                self.survey.cache_token = token();
                s.enter(Some(t), false, store);
                self.vm.room_range.picking = None;
                if t.panel() || t == Tool::Wall {
                    for id in self.vm.selection.iter() {
                        if t == Tool::Structure && self.vm.selection.primary() != Some(id) {
                            continue;
                        }
                        let a = Anchor::named(
                            id,
                            [0.; 3],
                            self.tree.noun_of(id).unwrap_or("构件").to_owned(),
                        );
                        if t == Tool::Wall {
                            if self.vm.selection.primary() == Some(id) {
                                s.inputs.push(a)
                            }
                        } else {
                            s.targets.push(a)
                        }
                    }
                }
            }
            Action::Exit | Action::Quick => {
                let quick = matches!(action, Action::Quick) && !s.active();
                self.survey.stop();
                self.survey.cache_token = token();
                s.enter(quick.then_some(Tool::Distance), quick, store);
                if quick {
                    self.vm.room_range.picking = None
                }
            }
            Action::Cancel => {
                if s.busy {
                    self.survey.stop();
                    s.replacing = None
                }
                if !s.cancel() {
                    s.enter(None, false, store)
                }
            }
            Action::Back => {
                if !s.busy {
                    s.back()
                }
            }
            Action::Panel(p) => s.panel = p,
            Action::Frame(None) => {
                s.frame = Frame::default();
                s.frame_pending = false;
                self.survey.frame_token = token();
                s.error.clear();
            }
            Action::Frame(Some((id, owner))) => self.request_design(id, true, owner),

            Action::Configure(settings) => s.set_filter(*settings),
            Action::Free(free) => {
                s.free = free;
                s.cross.clear();
                s.error.clear();
                s.pending_hit = None;
                s.replace = None;
            }
            Action::AddAid(f) => {
                s.aids.push(f);
                s.free = false;
                s.saved.settings.snaps.filter = Filter::Aid;
                s.dirty = true;
            }
            Action::RemoveAid(i) => {
                if i < s.aids.len() {
                    s.aids.remove(i);
                    s.cross.clear()
                }
            }
            Action::ClearAids => {
                s.aids.clear();
                s.cross.clear()
            }
            Action::Hit {
                ray,
                layer,
                items,
                other,
            } => {
                if ray.revision != self.vm.pick_revision {
                    return;
                }
                s.pending_hit = None;
                if let Some(hit) = ray.hits.get(layer)
                    && s.design_needed()
                    && !s.design.contains_key(&hit.id)
                {
                    let id = hit.id;
                    s.pending_hit = Some((ray, layer, other));
                    self.request_design(id, false, false);
                } else if items.is_empty() {
                    s.error = ray
                        .hits
                        .get(layer)
                        .and_then(|h| s.design.get(&h.id))
                        .map(|v| v.note.clone())
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| "未捕捉到有效测点，请调整拾取对象或切换自由表面".into());
                } else if other {
                    s.choices = items;
                    s.choice_ray = Some(ray);
                    s.choice_layer = layer;
                    if !s.support_active() {
                        s.panel = Some(if s.tool.is_some_and(Tool::panel) {
                            Panel::Special
                        } else {
                            Panel::Result
                        })
                    }
                } else {
                    self.choose_survey(items[0].anchor.clone(), ray, layer)
                }
            }
            Action::SelectCandidate(i) => {
                if let (Some(item), Some(ray)) = (s.choices.get(i), s.choice_ray.clone()) {
                    let (a, l) = (item.anchor.clone(), s.choice_layer);
                    self.choose_survey(a, ray, l)
                }
            }
            Action::SwitchLayer(i) => s.replace = Some(i),
            Action::Repeat => s.repeat(),
            Action::Retain => {
                if let Some(mut row) = s.latest.clone() {
                    row.id = s.retain(row.clone());
                    s.latest = Some(row)
                }
            }
            Action::Record(id, Change::Remeasure) => self.remeasure(id),
            Action::Record(id, op) => {
                if op == Change::Delete
                    && (s.replacing == Some(id)
                        || self
                            .survey
                            .pending_record
                            .as_ref()
                            .is_some_and(|r| r.id == id))
                {
                    s.invalidate_job();
                    self.survey.stop();
                }
                s.change(id, op)
            }
            Action::ShowAll(show) => {
                for r in &mut s.saved.records {
                    r.hidden = !show
                }
                if let Some(r) = s.latest.as_mut().filter(|r| r.id != 0) {
                    r.hidden = !show
                }
                s.dirty = true;
            }
            Action::Clear(clearance) => {
                if self
                    .survey
                    .pending_record
                    .as_ref()
                    .is_some_and(|r| r.tool.clearance() == clearance)
                {
                    self.survey.stop();
                    s.invalidate_job()
                }
                s.clear(clearance)
            }
            Action::Save => s.dirty = true,
            Action::Legacy(mut r, update) => {
                for a in &mut r.inputs {
                    self.survey.stamp(a)
                }
                s.commit(*r, update);
            }
            Action::SetQuery(q) => {
                if q.segment_only != s.query.segment_only {
                    s.targets.clear()
                }
                s.info.clear();
                s.error.clear();
                s.last_request = None;
                if s.query.mode == Mode::Support
                    && q.mode == Mode::Support
                    && (s.query.operation == 3) != (q.operation == 3)
                {
                    s.targets.clear();
                }
                s.query = *q;
                s.invalidate_job();
                s.clear_preview();
                s.warning.clear();
                self.survey.stop()
            }
            Action::Query(q) => self.survey_query(*q),
            Action::ResetSelection => {
                s.info.clear();
                s.error.clear();
                s.last_request = None;
                s.targets.clear();
                s.warning.clear();
                s.clear_preview();
                s.invalidate_job();
                self.survey.stop()
            }
            Action::Select(items) => {
                s.invalidate_job();
                self.survey.stop();
                s.last_request = None;
                s.info.clear();
                s.warning.clear();
                for a in items {
                    if !s
                        .targets
                        .iter()
                        .any(|x| x.refno == a.refno && x.segment == a.segment)
                    {
                        s.targets.push(a)
                    }
                }
                s.clear_preview()
            }
            Action::PickList(box_pick) => {
                s.pick_list = true;
                s.box_pick = box_pick;
            }
            Action::BoxPick(rect) => {
                s.serial = token();
                s.busy = true;
                self.survey.fetch = Some((s.serial, vec![], Some(rect)))
            }
            Action::Confirm => {
                if s.busy {
                    return;
                }
                s.pick_list = false;
                s.box_pick = false;
                if s.tool == Some(Tool::Wall) {
                    let q = Query {
                        tool: Tool::Wall,
                        targets: s.inputs.clone(),
                        ..Default::default()
                    };
                    self.survey_query(q)
                }
            }
            Action::Refine(i) => {
                if let Some(row) = s.preview.get(i) {
                    let q = Query {
                        targets: row.inputs.clone(),
                        refine: vec![row.clone()],
                        ..s.query.clone()
                    };
                    self.survey_query(q)
                }
            }
            Action::RefineAll => {
                let rows: Vec<_> = s
                    .preview
                    .iter()
                    .filter(|r| matches!(r.method, Method::Bounds | Method::VerticalEstimate))
                    .cloned()
                    .collect();
                if let Some(r) = rows.first() {
                    let q = Query {
                        targets: r.inputs.clone(),
                        refine: rows,
                        ..s.query.clone()
                    };
                    self.survey_query(q)
                }
            }
            Action::KeepPreview => s.keep_preview(),
            Action::HidePreview(i) => {
                if let Some(row) = s.preview.get_mut(i) {
                    row.hidden = !row.hidden
                }
            }
            Action::Stop => {
                self.survey.stop();
                s.invalidate_job();
                s.replacing = None;
                s.info = "已停止计算".into()
            }
            Action::Retry => {
                if let Some(id) = s.hover.as_ref().and_then(|r| r.hits.first()).map(|h| h.id) {
                    s.design.remove(&id);
                    self.request_design(id, false, false)
                } else if let Some(q) = s.last_request.clone() {
                    self.survey_query(q)
                } else {
                    s.design.clear();
                    s.error.clear()
                }
            }
            Action::TogglePreview => s.show_preview = !s.show_preview,
        }
        self.vm.measuring = self.vm.measurement.active();
    }
}
