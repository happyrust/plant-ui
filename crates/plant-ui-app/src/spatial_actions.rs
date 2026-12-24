#[cfg(not(target_arch = "wasm32"))]
use super::settings_store;
use super::{App, data, model_update_api};
use plant_ui::room_tree::Aabb;
use plant_ui::{
    Cmd, ModelAction, RefU64, room_range::*, settings::ReadFaceKind, vm::Selection, workbench::Pane,
};
use plant_ui_view3d::{DimensionBatch, DimensionLabel, DimensionLine, View3d};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

#[derive(Default)]
pub(super) struct State {
    original: Option<Snapshot>,
    mask: Option<Mask>,
    pub(super) readonly: HashSet<RefU64>,
    pub(super) branches: HashSet<RefU64>,
    late: HashSet<RefU64>,
    late_visible: HashSet<RefU64>,
    tracking: Option<Targets>,
    proxy: Option<Aabb>,
    pub(super) mask_dirty: bool,
    key: String,
    blocked: bool,
    initial: bool,
    dirty: bool,
    generation: u64,
    along_retried: bool,
    along_scene: AlongScene,
}
/// 只追踪本轮沿线测量请求显示的根及它们原先可见的实体。
#[derive(Default)]
struct AlongScene {
    roots: HashSet<RefU64>,
    visible_before: HashSet<RefU64>,
}

impl AlongScene {
    fn changes(
        &mut self,
        next: HashSet<RefU64>,
        scopes: &HashMap<RefU64, Vec<RefU64>>,
        visible: impl Fn(RefU64) -> bool,
    ) -> (Vec<RefU64>, Vec<RefU64>, Vec<RefU64>) {
        let mut show = Vec::new();
        let mut hide = HashSet::new();
        let mut cancel = Vec::new();
        let members = |roots: &HashSet<RefU64>| {
            roots.iter().flat_map(|id| {
                scopes.get(id).into_iter().flatten().copied().chain(std::iter::once(*id))
            }).collect::<HashSet<_>>()
        };
        let kept = members(&next);
        for id in self.roots.difference(&next) {
            if let Some(scope) = scopes.get(id) {
                hide.extend(scope.iter().copied().filter(|r| {
                    !kept.contains(r) && !self.visible_before.contains(r)
                }));
            } else if !self.visible_before.contains(id) {
                cancel.push(*id);
            }
        }
        let previous = members(&self.roots);
        for id in next.difference(&self.roots) {
            if let Some(scope) = scopes.get(id) {
                let mut needs_show = false;
                for &r in scope {
                    if visible(r) {
                        if !previous.contains(&r) {
                            self.visible_before.insert(r);
                        }
                    } else {
                        needs_show = true;
                    }
                }
                if needs_show {
                    show.push(*id);
                }
            } else {
                if visible(*id) {
                    self.visible_before.insert(*id);
                }
                show.push(*id);
            }
        }
        self.visible_before.retain(|r| kept.contains(r));
        self.roots = next;
        (show, hide.into_iter().collect(), cancel)
    }
}

impl State {
    pub(super) fn invalidate_annotations(&mut self) {
        self.dirty = true;
    }

    pub(super) fn mask_active(&self) -> bool {
        self.mask.is_some()
    }
}
struct Snapshot {
    scene: Scene,
    selection: Selection,
    camera: Option<plant_ui::CameraPose>,
    room: Option<RefU64>,
    hole_xray: bool,
    pending: HashMap<RefU64, bool>,
}
struct Mask {
    op: Op,
    targets: HashSet<RefU64>,
    branches: HashSet<RefU64>,
}

fn outside_mask(
    mask: &Mask,
    loaded: &HashSet<RefU64>,
    scopes: &HashMap<RefU64, Vec<RefU64>>,
    owners: &HashMap<RefU64, RefU64>,
    branches: &HashSet<RefU64>,
) -> Vec<RefU64> {
    let mut keep = mask.targets.clone();
    for root in &mask.targets {
        if let Some(scope) = scopes.get(root) {
            keep.extend(scope);
        }
    }
    // X-Ray 同时匹配 refno 与 owner。命中一个管件时保护所属 BRAN、隐式直管和已加载的同支构件。
    if mask.op == Op::Isolate {
        let protected: HashSet<_> = keep.iter().filter_map(|r| owners.get(r)).copied().collect();
        keep.extend(&protected);
        for (&leaf, owner) in owners {
            if protected.contains(owner)
                && (mask.branches.contains(owner) || branches.contains(owner))
            {
                keep.insert(leaf);
            }
        }
    }
    loaded.difference(&keep).copied().collect()
}
fn valid_box(a: &Aabb) -> bool {
    (0..3).all(|i| {
        (a.min[i] as f32).is_finite() && (a.max[i] as f32).is_finite() && a.min[i] <= a.max[i]
    }) && (0..3).any(|i| a.min[i] < a.max[i])
}
fn box_lines(a: Aabb, batch: &mut DimensionBatch) {
    let corner = |bits: usize| {
        std::array::from_fn(|i| {
            if bits & (1 << i) == 0 {
                a.min[i] as f32
            } else {
                a.max[i] as f32
            }
        })
    };
    for v in 0..8 {
        for bit in [1, 2, 4] {
            if v & bit == 0 {
                batch.lines.push(DimensionLine {
                    from: corner(v),
                    to: corner(v | bit),
                })
            }
        }
    }
    batch.labels.push(DimensionLabel {
        anchor: corner(7),
        text: "包围盒代理 · 无可用网格".into(),
    });
}
fn save_measurement(records: &mut Vec<Record>, a: RefU64, b: RefU64, value: Measurement) {
    let existing = records
        .iter()
        .position(|r| parse_id(&r.source) == Some(a) && parse_id(&r.target) == Some(b));
    let hidden = existing.is_some_and(|i| records.remove(i).hidden);
    records.push(Record {
        source: a.to_string(),
        target: b.to_string(),
        value,
        current: true,
        hidden,
    });
}
pub(super) fn key_for(parts: &[&str]) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    format!("plant-ui-clearance-v1-{:016x}", h.finish())
}
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn store(key: &str, write: Option<&str>) -> Result<Option<String>, String> {
    use std::{fs, io::ErrorKind};
    let file = settings_store::path()
        .map_err(|e| e.to_string())?
        .with_file_name(format!("{key}.json"));
    if let Some(body) = write {
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?
        }
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, body)
            .and_then(|_| fs::rename(&tmp, &file))
            .map_err(|e| e.to_string())?;
        Ok(None)
    } else {
        match fs::read_to_string(file) {
            Ok(raw) => Ok(Some(raw)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}
#[cfg(target_arch = "wasm32")]
pub(super) fn store(key: &str, write: Option<&str>) -> Result<Option<String>, String> {
    let storage = web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .ok_or("浏览器未允许本机存储")?;
    if let Some(body) = write {
        storage.set_item(key, body).map_err(|_| "本机存储不可写")?;
        Ok(None)
    } else {
        storage.get_item(key).map_err(|_| "无法读取本机记录".into())
    }
}
fn decode(raw: &str) -> Result<Vec<Record>, String> {
    let values: Vec<Record> =
        serde_json::from_str(raw).map_err(|_| "净距文件损坏，已保留原记录")?;
    let mut pairs = HashSet::new();
    for v in &values {
        let pair = (parse_id(&v.source), parse_id(&v.target));
        if pair.0.is_none()
            || pair.1.is_none()
            || pair.0 == pair.1
            || !pairs.insert(pair)
            || !v.value.valid()
        {
            return Err("净距记录无效，已保留原记录".into());
        }
    }
    Ok(values)
}
#[cfg(any(test, target_arch = "wasm32"))]
fn initial_query(search: &str) -> Option<(Query, bool)> {
    let params = url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .collect::<std::collections::HashMap<_, _>>();
    let get = |s: &str| params.get(s).map(|v| v.as_ref()).unwrap_or("");
    let id = parse_id(get("spatial_refno"))?;
    let radius = get("spatial_radius").parse::<f64>().ok()?;
    if !radius.is_finite() || radius <= 0. {
        return None;
    }
    let metres = if matches!(get("spatial_radius_unit"), "m" | "meter" | "meters") {
        radius
    } else {
        radius / 1000.
    };
    Some((
        Query {
            nearby: true,
            origin: Origin::Object(id, false),
            sort: Sort::Distance,
            cube: get("spatial_shape") == "cube",
            metres: metres.clamp(0.001, 100.),
            ..Default::default()
        },
        matches!(get("spatial_autorun"), "1" | "true" | "on"),
    ))
}
impl App {
    pub(super) fn spatial_ready(&mut self) {
        self.bind_records();
        if !self.spatial.initial {
            self.spatial.initial = true;
            #[cfg(target_arch = "wasm32")]
            if let Some((q, run)) = initial_query(&super::location_search()) {
                self.state.focus(Pane::SpatialQuery);
                self.vm.room_range.input(q.origin.clone());
                self.vm.room_range.prefill = Some(q.clone());
                if run {
                    self.spatial_action(Action::Submit(q));
                }
            }
        }
    }
    fn bind_records(&mut self) {
        let key = key_for(&[
            &model_update_api::base_url(),
            &self.vm.project,
            &self.mdb,
            &self.namespace,
            &self.vm.user,
        ]);
        if key == self.spatial.key {
            return;
        }
        self.spatial.key = key;
        let r = &mut self.vm.room_range;
        r.measure_epoch = r.measure_epoch.wrapping_add(1);
        r.measuring = None;
        r.along.clear();
        r.along.config_error = None;
        let plans = store(&format!("{}-along", self.spatial.key), None)
            .and_then(|raw| match raw {
                Some(body) => serde_json::from_str::<plant_ui::route_settings::Library>(&body)
                    .ok().filter(|v| v.valid()).ok_or_else(|| "方案数据无效，已使用默认设置".to_string()),
                None => Ok(Default::default()),
            });
        r.along.library = plans.unwrap_or_else(|e| {
            r.along.config_error = Some(e);
            Default::default()
        });
        r.along.mode = r.along.library.current.mode;
        self.spatial.blocked = false;
        r.storage_error = None;
        r.records.clear();
        match store(&self.spatial.key, None) {
            Ok(Some(raw)) => match decode(&raw) {
                Ok(rows) => r.records = rows,
                Err(e) => {
                    self.spatial.blocked = true;
                    r.storage_error = Some(e)
                }
            },
            Ok(None) => (),
            Err(e) => {
                self.spatial.blocked = true;
                r.storage_error = Some(e)
            }
        }
        self.spatial.dirty = true;
    }
    pub(super) fn reset_spatial(&mut self) {
        let initial = self.spatial.initial;
        if self.spatial.mask.is_some() {
            self.view3d_commands
                .push(Cmd::Model(ModelAction::SetXRay { refnos: vec![] }));
        }
        let epoch = self.vm.room_range.along.epoch.wrapping_add(1);
        self.vm.room_range.reset();
        self.vm.room_range.along.epoch = epoch;
        self.spatial = State {
            initial,
            dirty: true,
            generation: self.vm.refresh_generation,
            ..Default::default()
        };
    }
    fn save_records(&mut self) {
        self.spatial.dirty = true;
        if self.spatial.blocked || self.spatial.key.is_empty() {
            return;
        }
        let r = &mut self.vm.room_range;
        r.storage_error = serde_json::to_string(&r.records)
            .map_err(|e| e.to_string())
            .and_then(|raw| store(&self.spatial.key, Some(&raw)))
            .err()
            .map(|e| format!("本机保存失败，记录仍在内存中。{e}"));
    }
    pub(super) fn accept_measurement(&mut self, epoch: u64, result: Result<Measurement, String>) {
        let r = &mut self.vm.room_range;
        if epoch != r.measure_epoch {
            return;
        }
        let Some((a, b)) = r.measuring.take() else {
            return;
        };
        if let Ok(value) = result {
            save_measurement(&mut r.records, a, b, value);
            self.save_records();
        } else if let Err(e) = result {
            if let Some(record) = r
                .records
                .iter_mut()
                .find(|v| parse_id(&v.source) == Some(a) && parse_id(&v.target) == Some(b))
            {
                record.current = false;
            }
            r.measurement_error = Some(e);
            self.spatial.dirty = true;
        }
    }
    fn sync_along_models(&mut self, view: &mut View3d) {
        let along = &self.vm.room_range.along;
        let cfg = &along.library.current;
        let focus = along.focus.and_then(|m| along.report.as_ref()?.segments.get(m.0)?.readings.get(m.1))
            .and_then(|r| parse_id(&r.target));
        let targets: HashMap<_, _> = along.scene_models().into_iter().map(|(id, kind)| {
            let mut colour = match kind {
                "wall" => [48, 132, 194, 49],
                "above" | "below" => [130, 153, 171, 23],
                _ => [175, 133, 82, 93],
            };
            if cfg.highlight && Some(id) == focus { colour = [235, 149, 37, 118]; }
            colour[3] = (u16::from(colour[3]) * u16::from(100 - cfg.transparency) / 20).min(230) as u8;
            (id, colour)
        }).collect();
        let mut roots: HashSet<_> = targets.keys().copied().collect();
        if let Some(branch) = along.report.as_ref().and_then(|p| parse_id(&p.branch)) {
            roots.insert(branch);
        }
        let state = &mut self.spatial.along_scene;
        view.set_clearance_targets(targets);
        if roots == state.roots {
            return;
        }
        let (show, hide, cancel) = state.changes(roots, &self.tree.eyes.scopes, |id| {
            self.tree.eyes.pending_direction.get(&id).copied().unwrap_or_else(|| {
                self.tree.eyes.actual.get(&id).map_or_else(
                    || self.loaded_models.contains(&id),
                    |v| v.visible && !v.nothing_rendered(),
                )
            })
        });
        for id in cancel {
            if self.tree.eyes.querying.contains(&id) && self.spatial.readonly.contains(&id) {
                self.tree.eyes.pending_direction.insert(id, false);
                if let Some(batch) = &mut self.scope_batch {
                    batch.directions.insert(id, false);
                }
            }
        }
        if !hide.is_empty() {
            for &id in &hide {
                if let Some(direction) = self.tree.eyes.pending_direction.get_mut(&id) {
                    *direction = false;
                }
            }
            self.view3d_commands.push(Cmd::Model(ModelAction::SetVisible {
                refnos: hide,
                visible: false,
            }));
        }
        if !show.is_empty() {
            self.spatial.readonly.extend(show.iter().copied().filter(|id| {
                !self.tree.eyes.scopes.contains_key(id) && !self.tree.eyes.querying.contains(id)
            }));
            self.set_model_visibility(show, true);
            self.spatial.readonly.retain(|id| self.tree.eyes.querying.contains(id));
        }
    }

    pub(super) fn sync_spatial_dimensions(&mut self, view: &mut View3d) {
        if !self.state.is_pane_active(Pane::SpatialQuery)
            && !(self.vm.measurement.tool==Some(plant_ui::measurement::Tool::Structure) && self.vm.measurement.query.mode==plant_ui::measurement::Mode::Along)
            && (self.vm.room_range.along.job.is_some() || self.vm.room_range.along.report.is_some())
        {
            self.vm.room_range.along.clear();
            self.spatial.dirty = true;
        }
        if self.vm.data_source_ok {
            self.bind_records();
        }
        if self.spatial.generation != self.vm.refresh_generation {
            self.vm.room_range.along.clear();
            self.vm.room_range.clear_if_changed();
            self.cancel_spatial_focus();
            self.spatial.generation = self.vm.refresh_generation;
            for r in &mut self.vm.room_range.records {
                r.current = false
            }
            self.vm.room_range.measure_epoch = self.vm.room_range.measure_epoch.wrapping_add(1);
            self.vm.room_range.measuring = None;
            self.spatial.dirty = true;
        }
        if !std::mem::take(&mut self.spatial.dirty) {
            return;
        }
        self.sync_along_models(view);
        // 管道 MBD 单独投影，更新净距或代理盒时只替换空间查询自己的图层。
        let mut batch = DimensionBatch::default();
        let along = &self.vm.room_range.along;
        for (i, j, r) in along.visible_marks(&self.vm.room_range.scene) {
            let from = r.from;
            let to = r.to;
            let selected = along.hover == Some((i, j));
            if r.distance_mm > 0. && !r.intersects {
                batch.lines.push(DimensionLine { from, to });
            }
            if selected || r.intersects || r.distance_mm == 0. {
                for axis in 0..3 {
                    let mut a = from;
                    let mut b = from;
                    a[axis] -= 45.;
                    b[axis] += 45.;
                    batch.lines.push(DimensionLine { from: a, to: b });
                }
            }
            batch.labels.push(DimensionLabel {
                anchor: std::array::from_fn(|n| (from[n] + to[n]) * 0.5),
                text: along.text(i,j,r),
            });
        }
        if let Some(a) = self.spatial.proxy {
            box_lines(a, &mut batch);
        }
        let results = &self.vm.room_range;
        for record in results
            .records
            .iter()
            .filter(|v| v.drawable(&results.scene))
        {
            let m = &record.value;
            let from = m.source_point.mm().map(|v| v as f32);
            let to = m.target_point.mm().map(|v| v as f32);
            batch.lines.push(DimensionLine { from, to });
            for p in [from, to] {
                for k in 0..3 {
                    let mut a = p;
                    let mut b = p;
                    a[k] -= 10.;
                    b[k] += 10.;
                    batch.lines.push(DimensionLine { from: a, to: b });
                }
            }
            let prefix = if !record.current {
                "历史值 "
            } else if m.intersects {
                "相交 "
            } else {
                ""
            };
            batch.labels.push(DimensionLabel {
                anchor: std::array::from_fn(|i| (from[i] + to[i]) * 0.5),
                text: format!("{prefix}{:.2} mm", m.distance_mm),
            });
        }
        if batch.lines.is_empty() && batch.labels.is_empty() {
            view.clear_dimensions()
        } else {
            view.set_dimensions(batch)
        }
    }
    pub(super) fn sync_spatial_scene(&mut self) {
        let scene = &mut self.vm.room_range.scene;
        scene.models = self
            .tree
            .eyes.actual
            .iter()
            .filter(|(_, m)| !m.nothing_rendered())
            .map(|(r, m)| (*r, m.visible))
            .collect();
        scene.tubes.clone_from(&self.tube_visibility);
        scene.sync_hidden_scopes(&self.tree.eyes.scopes);
        if !self.vm.room_range.records.is_empty() || self.vm.room_range.along.report.is_some() {
            self.spatial.dirty = true;
        }
    }
    fn remember_spatial(&mut self) {
        if self.spatial.original.is_some() {
            return;
        }
        self.sync_spatial_scene();
        let mut scene = self.vm.room_range.scene.clone();
        for r in &self.loaded_models {
            scene
                .models
                .entry(*r)
                .or_insert_with(|| self.tree.eyes.pending_direction.get(r).copied().unwrap_or(true));
        }
        let pending = self
            .tree.eyes.querying
            .iter()
            .map(|r| {
                (
                    *r,
                    self.tree.eyes.pending_direction.get(r).copied().unwrap_or(true),
                )
            })
            .collect();
        self.spatial.original = Some(Snapshot {
            scene,
            selection: self.vm.selection.clone(),
            camera: self.camera_pose,
            room: self.xray_active_room,
            hole_xray: self.hole_session.xray(),
            pending,
        });
        self.vm.room_range.restore = true;
    }
    pub(super) fn cancel_spatial_focus(&mut self) {
        self.spatial.tracking = None;
        if self.spatial.proxy.take().is_some() {
            self.spatial.dirty = true
        }
        self.vm.room_range.scene_note = None;
    }
    fn restore_visibility(&mut self, old: &Scene) {
        for visible in [false, true] {
            let refnos: Vec<_> = self
                .loaded_models
                .iter()
                .filter(|id| old.models.get(*id).copied().unwrap_or(false) == visible)
                .copied()
                .collect();
            if !refnos.is_empty() {
                self.view3d_commands
                    .push(Cmd::Model(ModelAction::SetVisible { refnos, visible }));
            }
        }
        for (&bran, seg) in &old.tubes {
            for visible in [false, true] {
                let segments: Vec<_> = seg
                    .iter()
                    .filter(|(_, v)| **v == visible)
                    .map(|(s, _)| s.clone())
                    .collect();
                if !segments.is_empty() {
                    self.view3d_commands
                        .push(Cmd::Model(ModelAction::SetTubeSegmentsVisible {
                            bran,
                            visible,
                            segments,
                        }));
                }
            }
        }
    }
    fn restore_spatial(&mut self) {
        let Some(old) = self.spatial.original.take() else {
            return;
        };
        self.vm.room_range.restore = false;
        self.supersede_camera_intents();
        self.spatial.mask = None;
        self.spatial.mask_dirty = false;
        for id in self
            .spatial
            .readonly
            .intersection(&self.tree.eyes.querying)
        {
            let visible = old.pending.get(id).copied().unwrap_or(false);
            self.tree.eyes.pending_direction.insert(*id, visible);
            if let Some(batch) = &mut self.scope_batch {
                batch.directions.insert(*id, visible);
            }
            if !visible {
                self.spatial.late.insert(*id);
            }
        }
        // 迟到的范围可能与原场景重叠，回包时按旧可见性保留共享几何。
        if !self.spatial.late.is_empty() {
            self.spatial.late_visible = old
                .scene
                .models
                .iter()
                .filter_map(|(id, v)| v.then_some(*id))
                .collect();
        }
        self.restore_visibility(&old.scene);
        self.set_selection(old.selection);
        self.clear_room_xray();
        self.xray_active_room = old.room;
        let refnos = old
            .room
            .and_then(|id| self.room_panel_cache.get(&id).cloned())
            .unwrap_or_default();
        self.view3d_commands
            .push(Cmd::Model(ModelAction::SetXRay { refnos }));
        if self.hole_session.xray() != old.hole_xray {
            self.hole_session.set_xray(old.hole_xray);
            self.pending_hole_ops
                .push(super::VirtualHoleOp::SetXRay(old.hole_xray));
            self.sync_hole_vm();
        }
        if let Some(camera) = old.camera {
            self.view3d_commands.push(Cmd::RestoreCamera(camera));
        }
    }
    pub(super) fn sync_spatial_loads(&mut self) {
        if self.spatial.mask_dirty {
            self.spatial.mask_dirty = false;
            if let Some(mask) = &self.spatial.mask {
                let refnos = outside_mask(
                    mask,
                    &self.loaded_models,
                    &self.tree.eyes.scopes,
                    &self.model_owner,
                    &self.spatial.branches,
                );
                let action = if mask.op == Op::Only {
                    ModelAction::SetVisible {
                        refnos,
                        visible: false,
                    }
                } else {
                    ModelAction::SetXRay { refnos }
                };
                self.view3d_commands.push(Cmd::Model(action));
            }
        }
        if !self.spatial.late.is_empty() {
            let mut show = HashSet::new();
            self.spatial.late.retain(|id| {
                if self.tree.eyes.querying.contains(id) {
                    return true;
                }
                if let Some(scope) = self.tree.eyes.scopes.get(id) {
                    show.extend(
                        scope
                            .iter()
                            .copied()
                            .filter(|r| self.spatial.late_visible.contains(r)),
                    );
                }
                false
            });
            if !show.is_empty() {
                self.view3d_commands
                    .push(Cmd::Model(ModelAction::SetVisible {
                        refnos: show.into_iter().collect(),
                        visible: true,
                    }));
            }
            if self.spatial.late.is_empty() {
                self.spatial.late_visible.clear();
            }
        }
        let Some(t) = self.spatial.tracking.as_ref() else {
            return;
        };
        if t.ids
            .iter()
            .any(|id| self.tree.eyes.querying.contains(id) || self.tree.eyes.waiting.contains(id))
        {
            return;
        }
        let mut missing = 0;
        let mut partial = 0;
        for id in &t.ids {
            let mut rendered = false;
            let mut failed = false;
            for r in self.tree.eyes.scopes.get(id).into_iter().flatten() {
                let Some(v) = self.tree.eyes.actual.get(r) else {
                    return;
                };
                rendered |= v.mesh_loaded > 0;
                failed |= v.mesh_failed > 0;
            }
            if !rendered {
                missing += 1
            } else if failed {
                partial += 1
            }
        }
        if missing + partial > 0 {
            let mut note = format!(
                "{} 项没有可用几何，{} 项网格不完整。可再次加载。",
                missing, partial
            );
            if missing == 1
                && t.ids.len() == 1
                && let Some(a) = t.focus.filter(valid_box)
            {
                note.push_str("当前仅显示包围盒代理。");
                self.spatial.proxy = Some(a);
                self.spatial.dirty = true;
                self.view3d_commands
                    .push(Cmd::Model(ModelAction::FocusBounds {
                        min_mm: a.min.map(|v| v as f32),
                        max_mm: a.max.map(|v| v as f32),
                    }));
            }
            self.vm.room_range.scene_note = Some(note);
        }
        self.spatial.tracking = None;
    }
    fn apply_targets(&mut self, mut t: Targets, confirmed: bool) {
        if !t.prepare(self.vm.room_range.query.as_ref()) {
            return;
        }
        let unique = t.ids.iter().copied().collect::<HashSet<_>>();
        if !confirmed && t.needs_confirmation() {
            self.vm.room_range.confirm = Some(t);
            return;
        }
        self.remember_spatial();
        self.cancel_spatial_focus();
        if matches!(t.op, Op::Load | Op::Locate | Op::Only | Op::Isolate) {
            self.supersede_camera_intents();
            if t.op == Op::Locate {
                self.set_selection(Selection::single(t.ids[0]));
            }
            self.room_tree_frame = Some(t.ids.clone());
        }
        if matches!(t.op, Op::Only | Op::Isolate) {
            if self.spatial.mask.as_ref().is_some_and(|v| v.op == Op::Only)
                && let Some(old) = &self.spatial.original
            {
                let scene = old.scene.clone();
                self.restore_visibility(&scene);
            }
            self.clear_room_xray();
            if self.hole_session.xray() {
                self.hole_session.set_xray(false);
                self.pending_hole_ops
                    .push(super::VirtualHoleOp::SetXRay(false));
                self.sync_hole_vm();
            }
            let branches = self
                .vm
                .room_range
                .nodes
                .iter()
                .flat_map(plant_ui::room_tree::bran_units_under)
                .chain(self.tube_visibility.keys().copied())
                .collect();
            self.spatial.mask = Some(Mask {
                op: t.op,
                targets: unique,
                branches,
            });
            if t.op == Op::Only {
                self.view3d_commands
                    .push(Cmd::Model(ModelAction::SetXRay { refnos: vec![] }));
            }
            self.spatial.mask_dirty = true;
        } else if let Some(mask) = &mut self.spatial.mask
            && t.op != Op::Hide
        {
            mask.targets.extend(&t.ids);
            self.spatial.mask_dirty = true;
        }
        if t.op == Op::Hide {
            t.ids.retain(|r| {
                self.loaded_models.contains(r)
                    || self.tree.eyes.scopes.contains_key(r)
                    || self.tree.eyes.querying.contains(r)
            });
            if !t.ids.is_empty() {
                self.set_model_visible(t.ids, false)
            }
        } else {
            for r in &t.ids {
                self.spatial.late.remove(r);
                if !self.tree.eyes.scopes.contains_key(r) {
                    self.spatial.readonly.insert(*r);
                }
            }
            self.spatial.tracking = Some(t.clone());
            self.set_model_visible(t.ids, true);
            self.spatial
                .readonly
                .retain(|r| self.tree.eyes.querying.contains(r));
            self.settle_room_tree_frame();
        }
    }
    fn send_along(&mut self) {
        let a = &mut self.vm.room_range.along;
        if let Some(job) = a.job.clone()
            && self
                .bridge
                .req
                .send(data::Req::SpatialAlong {
                    epoch: a.epoch,
                    job,
                })
                .is_err()
        {
            a.error = Some("模型查询线程已停止".into());
            a.job = None;
        }
    }
    pub(super) fn accept_along(
        &mut self,
        epoch: u64,
        result: Result<plant_ui::branch_structure::Page, String>,
    ) {
        let a = &mut self.vm.room_range.along;
        if a.epoch != epoch || a.job.is_none() {
            return;
        }
        if let Err(error) = result.and_then(|p| a.accept(p)) {
            let retry = !self.spatial.along_retried && error.contains("模型版本变化");
            let last_job = a.job.take();
            a.clear();
            if retry {
                self.spatial.along_retried = true;
                a.job = last_job.map(|mut job| {
                    job.offset = 0;
                    job.snapshot = None;
                    job
                });
            } else {
                a.error = Some(error);
            }
        }
        self.spatial.dirty = true;
        self.send_along();
    }
    pub(super) fn spatial_action(&mut self, action: Action) {
        match action {
            Action::Submit(_) | Action::Change(_) | Action::Expand(_) | Action::Complete => {
                let complete = matches!(action, Action::Complete);
                if matches!(action, Action::Submit(_)) {
                    self.cancel_spatial_focus();
                }
                let r = &mut self.vm.room_range;
                let (query, only, previous) = match action {
                    Action::Submit(q) => {
                        r.clear();
                        (q, None, Version::default())
                    }
                    Action::Change(q) => {
                        let mut v = r.data.version();
                        if q.list {
                            v.tree = None
                        }
                        (q, None, v)
                    }
                    Action::Complete => {
                        let Some(q) = r.query.clone() else { return };
                        if q.list || r.pending.is_some() {
                            return;
                        }
                        (q, None, r.data.version())
                    }
                    Action::Expand(sel) => {
                        let Some(q) = r.query.clone() else { return };
                        if r.pending.is_some() {
                            return;
                        }
                        (q, Some(sel), r.data.version())
                    }
                    _ => unreachable!(),
                };
                r.cancel();
                if self.read_face == ReadFaceKind::Store {
                    r.error = Some("空间查询需要切换到模型服务供数".into());
                    return;
                }
                if let Err(e) = query.validate() {
                    r.error = Some(e);
                    return;
                }
                let scene = if query.loaded || query.visible {
                    r.scene.clone()
                } else {
                    Scene::default()
                };
                let mut request = query.clone();
                if matches!(query.origin, Origin::Selected(_))
                    && let Some(center) = &r.data.resolved
                {
                    request.origin = center.clone();
                }
                r.expanding = only.clone();
                r.completing = complete;
                let job = Box::new(Search {
                    complete,
                    query: request,
                    only,
                    previous,
                    scene,
                });
                r.pending = Some(query);
                if self
                    .bridge
                    .req
                    .send(data::Req::SpatialRange {
                        serial: r.serial,
                        job,
                    })
                    .is_err()
                {
                    r.pending = None;
                    r.completing = false;
                    r.error = Some("模型查询线程已停止".into())
                }
            }
            Action::Cancel => self.vm.room_range.cancel(),
            Action::Clear => {
                self.vm.room_range.clear();
                self.supersede_camera_intents();
            }
            Action::Pick(mode) => {
                self.measure_action(plant_ui::measurement::Action::Exit);
                self.vm.room_range.picking = mode;
            }
            Action::Picked(id, point) => {
                if let Some(object) = self.vm.room_range.picking {
                    self.vm.room_range.input(if object {
                        Origin::Object(id, false)
                    } else {
                        Origin::Point(point.map(f64::from))
                    });
                    self.state.focus(Pane::SpatialQuery);
                }
            }
            Action::Room(id) => {
                self.set_selection(Selection::single(id));
                self.state.focus(Pane::Properties);
            }
            Action::Scene(t) => self.apply_targets(t, false),
            Action::Confirm(ok) => {
                if let Some(t) = self.vm.room_range.confirm.take()
                    && ok
                {
                    self.apply_targets(t, true)
                }
            }
            Action::Restore => self.restore_spatial(),
            Action::Tube(b, s, v) => {
                if !self
                    .tube_visibility
                    .get(&b)
                    .is_some_and(|m| m.contains_key(&s))
                {
                    self.vm.room_range.error = Some("请先加载所属管道，再切换直段显隐".into());
                    return;
                }
                self.remember_spatial();
                self.set_tube_segment_visible(b, s, v, "空间查询");
            }
            Action::Along(event) => {
                use plant_ui::branch_structure::Event;
                let a = &mut self.vm.room_range.along;
                match event {
                    Event::Focus(mark)=>{a.focus=Some(mark);a.current=mark.0;}
                    Event::Current(index)=>{a.current=index;a.focus=None;a.hover=None;}
                    Event::Run(job) => {
                        self.spatial.along_retried = false;
                        a.reset_results();
                        if self.read_face == ReadFaceKind::Store {
                            a.error = Some("沿线测量需要模型服务供数".into());
                        } else {
                            a.job = Some(job);
                            self.send_along();
                        }
                    }
                    Event::Clear => a.clear(),
                    Event::Stop => {
                        a.epoch = a.epoch.wrapping_add(1);
                        a.job = None;
                        a.error = Some("计算已停止，未完成的管段保留估算".into());
                    }
                    Event::Configure(library) => {
                        if !library.valid() { return; }
                        let changed = library.current.scope() != a.library.current.scope();
                        a.library = *library;
                        a.mode = a.library.current.mode;
                        a.hover = None;
                        a.config_error = if self.spatial.key.is_empty() {
                            Some("项目未就绪，配置仅在当前会话生效".into())
                        } else {
                            serde_json::to_string(&a.library).map_err(|e| e.to_string())
                                .and_then(|body| store(&format!("{}-along", self.spatial.key), Some(&body)))
                                .err().map(|_| "本机保存失败，设置仍在本次会话生效".into())
                        };
                        if changed {
                            a.reset_results();
                        } else if let Some(mark) = a.focus
                            && !a.report.as_ref().and_then(|p| p.segments.get(mark.0))
                                .and_then(|s| s.readings.get(mark.1)).is_some_and(|r| a.visible(r))
                        {
                            a.focus = None;
                        }
                    }
                    Event::Hover(row) => a.hover = row,
                }
                self.spatial.dirty = true;
            }
            Action::Measure(source, target) => {
                if self.read_face == ReadFaceKind::Store {
                    self.vm.room_range.measurement_error = Some("请切换到模型服务供数".into());
                    return;
                }
                let r = &mut self.vm.room_range;
                r.measure_epoch = r.measure_epoch.wrapping_add(1);
                r.measurement_error = None;
                r.measuring = Some((source, target));
                if self
                    .bridge
                    .req
                    .send(data::Req::SpatialMeasure {
                        epoch: r.measure_epoch,
                        source,
                        target,
                    })
                    .is_err()
                {
                    r.measuring = None;
                    r.measurement_error = Some("模型查询线程已停止".into());
                }
            }
            Action::Toggle(i) => {
                if let Some(item) = self.vm.room_range.records.get_mut(i) {
                    item.hidden = !item.hidden;
                    self.save_records()
                }
            }
            Action::Remove(i) => {
                if i < self.vm.room_range.records.len() {
                    let r = &mut self.vm.room_range;
                    let removed = r.records.remove(i);
                    if r.measuring.is_some_and(|(a, b)| {
                        Some(a) == parse_id(&removed.source) && Some(b) == parse_id(&removed.target)
                    }) {
                        r.measure_epoch = r.measure_epoch.wrapping_add(1);
                        r.measuring = None;
                    }
                    self.save_records()
                }
            }
            Action::Save => {
                if self.spatial.blocked {
                    let pending = std::mem::take(&mut self.vm.room_range.records);
                    self.spatial.key.clear();
                    self.bind_records();
                    for entry in pending {
                        self.vm
                            .room_range
                            .records
                            .retain(|v| v.source != entry.source || v.target != entry.target);
                        self.vm.room_range.records.push(entry);
                    }
                }
                self.save_records()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_clearances_follow_the_hit_leaf_and_preserve_manual_visibility_and_history() {
        let mut scene = Scene::default();
        let id = |n| RefU64::from_two_nums(24381, n);
        let mut records = decode(
            r#"[{
            "source":"24381_146830","target":"24381_146810","hidden":false,
            "value":{"source_leaf_refno":"24381/146830","target_leaf_refno":"24381/146816",
            "distance_mm":184.49452,"intersects":false,"source_point":{"x":1,"y":2,"z":3},
            "target_point":{"x":1,"y":2,"z":187.49452}}
        }]"#,
        )
        .unwrap();
        let row = &mut records[0];
        let snapshot = serde_json::to_string(row).unwrap();
        assert!(!row.current && row.drawable(&scene));
        scene.models.insert(id(146817), false);
        assert!(row.drawable(&scene));
        scene.models.insert(id(146816), false);
        assert!(!row.drawable(&scene));
        scene.models.insert(id(146830), false);
        scene.models.insert(id(146816), true);
        assert!(!row.drawable(&scene));
        scene.models.insert(id(146830), true);
        assert!(row.drawable(&scene));
        assert_eq!(serde_json::to_string(row).unwrap(), snapshot);
        row.hidden = true;
        for visible in [false, true] {
            scene.models.insert(id(146816), visible);
            assert!(!row.drawable(&scene));
        }
        row.hidden = false;
        row.value.target_leaf_refno = None;
        scene.models.insert(id(146810), false);
        assert!(!row.drawable(&scene));
        scene.models.clear();
        assert!(row.drawable(&scene));
    }

    #[test]
    fn remeasurement_is_latest_and_keeps_visibility() {
        let (a, b, c) = (
            RefU64::from_two_nums(1, 10),
            RefU64::from_two_nums(1, 11),
            RefU64::from_two_nums(1, 12),
        );
        let value = Measurement {
            source_leaf_refno: None,
            target_leaf_refno: None,
            source_point: Point {
                x: 1.,
                y: 2.,
                z: 3.,
            },
            target_point: Point {
                x: 2.,
                y: 2.,
                z: 3.,
            },
            distance_mm: 1.,
            intersects: false,
        };
        let mut records = vec![];
        save_measurement(&mut records, a, b, value.clone());
        records[0].hidden = true;
        save_measurement(&mut records, a, c, value.clone());
        save_measurement(&mut records, a, b, value);
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].target, b.to_string());
        assert!(records[1].current && records[1].hidden);
    }
    #[test]
    fn spatial_mask_keeps_branch_and_handles_late_models() {
        let id = |n| RefU64::from_two_nums(24381, n);
        let (bran, hit, other, unrelated, late) = (id(10), id(11), id(12), id(20), id(21));
        let owners = HashMap::from([(hit, bran), (other, bran)]);
        let mut loaded = HashSet::from([bran, hit, other, unrelated]);
        let mut mask = Mask {
            op: Op::Isolate,
            targets: HashSet::from([hit]),
            branches: HashSet::from([bran]),
        };
        let scopes = HashMap::new();
        let branches = HashSet::new();
        assert_eq!(
            outside_mask(&mask, &loaded, &scopes, &owners, &branches),
            vec![unrelated]
        );
        loaded.insert(late);
        assert_eq!(
            HashSet::from_iter(outside_mask(&mask, &loaded, &scopes, &owners, &branches)),
            HashSet::from([unrelated, late])
        );
        mask.op = Op::Only;
        assert_eq!(
            outside_mask(&mask, &loaded, &scopes, &owners, &branches).len(),
            4
        );
        mask.targets = HashSet::from([bran]);
        let scopes = HashMap::from([(bran, vec![bran, hit, other])]);
        assert_eq!(
            outside_mask(&mask, &loaded, &scopes, &owners, &branches).len(),
            2
        );
    }
    #[test]
    fn spatial_proxy_only_accepts_valid_boxes() {
        let a = Aabb {
            min: [0., 1., 2.],
            max: [3., 4., 5.],
        };
        assert!(valid_box(&a));
        assert!(!valid_box(&Aabb {
            min: [1., f64::INFINITY, 0.],
            ..a
        }));
        assert!(!valid_box(&Aabb {
            max: [-1., 1., 2.],
            ..a
        }));
        assert!(!valid_box(&Aabb { max: a.min, ..a }));
        let mut batch = DimensionBatch::default();
        box_lines(a, &mut batch);
        assert_eq!(batch.lines.len(), 12);
        assert!(batch.labels[0].text.contains("代理"));
    }
    #[test]
    fn spatial_url_normalizes_and_requires_explicit_autorun() {
        let (q,run)=initial_query("?spatial_refno=24381%2F145018&spatial_radius=2&spatial_radius_unit=m&spatial_shape=cube&spatial_autorun=1").unwrap();
        assert!(q.cube && run);
        assert_eq!(q.metres, 2.);
        assert_eq!(
            initial_query("?spatial_refno=24381_145018&spatial_radius=500000")
                .map(|(q, run)| (q.metres, run)),
            Some((100., false))
        );
        assert!(initial_query("spatial_refno=bad&spatial_radius=3").is_none());
    }
    #[test]
    fn along_changes_keep_shared_meshes_and_restore_only_temporary_objects() {
        let id = |n| RefU64::from_two_nums(1, n);
        let mut state = AlongScene::default();
        let mut scopes = HashMap::from([
            (id(1), vec![id(2), id(3)]),
            (id(4), vec![id(4)]),
            (id(5), vec![id(5), id(4)]),
        ]);
        let (show, hide, _) = state.changes(
            HashSet::from([id(1), id(4), id(6)]), &scopes, |r| r == id(2) || r == id(3),
        );
        assert_eq!(HashSet::from_iter(show), HashSet::from([id(4), id(6)]));
        assert!(hide.is_empty());
        let (show, hide, cancel) = state.changes(
            HashSet::from([id(1), id(5)]), &scopes, |r| r != id(5),
        );
        assert_eq!(show, [id(5)]);
        assert!(hide.is_empty());
        assert_eq!(cancel, [id(6)]);
        scopes.insert(id(6), vec![id(6)]);
        let (show, hide, _) = state.changes(HashSet::new(), &scopes, |_| true);
        assert!(show.is_empty());
        assert_eq!(HashSet::from_iter(hide), HashSet::from([id(4), id(5)]));
        assert!(state.visible_before.is_empty());
    }

    #[test]
    fn restored_clearances_are_stale_and_invalid_records_are_rejected() {
        let item = Record {
            source: "24381_10".into(),
            target: "24381_12".into(),
            hidden: true,
            current: true,
            value: Measurement {
                source_leaf_refno: None,
                target_leaf_refno: None,
                source_point: Point {
                    x: 1.,
                    y: 2.,
                    z: 3.,
                },
                target_point: Point {
                    x: 2.,
                    y: 2.,
                    z: 3.,
                },
                distance_mm: 1.,
                intersects: false,
            },
        };
        let restored = decode(&serde_json::to_string(&[&item]).unwrap()).unwrap();
        assert!(restored[0].hidden && !restored[0].current);
        assert!(decode(&serde_json::to_string(&[&item, &item]).unwrap()).is_err());
        assert!(decode("oops").is_err());
        assert_ne!(key_for(&["a", "bc"]), key_for(&["ab", "c"]));
    }
}
