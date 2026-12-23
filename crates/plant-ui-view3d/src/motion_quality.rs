//! 只在自动模式下采集活动三维帧。配置独立于统计面板和用户的持久外观。
use super::*;

const WINDOW: Duration = Duration::from_millis(500);
const HOLD: Duration = Duration::from_secs(1);
const MIN_FRAMES: u32 = 6;
const MAX_GAP: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Settings {
    fps: u8,
    max: u8,
    effects: bool,
}

impl Settings {
    pub(super) fn configured() -> Option<Self> {
        let cull = scene_hints::value("scene_cull");
        let automatic = cull.as_deref() == Some("auto")
            || (cull.is_none()
                && cfg!(target_arch = "wasm32")
                && scene_dtx::enabled()
                && scene_hints::enabled("scene_navigation", true)
                && scene_hints::value("lod").is_none());
        automatic.then(|| {
            Self::parse(
                scene_hints::value("scene_target_fps").as_deref(),
                scene_hints::value("scene_quality_max").as_deref(),
                scene_hints::enabled("scene_quality_effects", true),
            )
        })
    }

    fn parse(fps: Option<&str>, max: Option<&str>, effects: bool) -> Self {
        let fps = match fps {
            Some("45") => 45,
            None | Some("60") => 60,
            _ => 30,
        };
        let max = max
            .and_then(|v| v.parse().ok())
            .filter(|&v| v <= 4)
            .unwrap_or(4);
        Self { fps, max, effects }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Load {
    objects: usize,
    triangles: u64,
}

impl Load {
    fn level(self) -> u8 {
        match (self.objects, self.triangles) {
            (50_000.., _) | (_, 3_000_000..) => 3,
            (20_000.., _) | (_, 1_500_000..) => 2,
            (5_000.., _) | (_, 300_000..) => 1,
            _ => 0,
        }
    }
}

// 索引就是档位。0 档保留全部几何，正在操作时仍使用原有的 AO 和超采样策略。
const PIXELS: [(f32, f32); 5] = [(0., 0.), (0.75, 1.1), (1.5, 2.25), (2.5, 3.75), (4., 6.)];

#[derive(Default)]
struct Meter {
    last: Option<Instant>,
    time: Duration,
    frames: u32,
    submitted: u64,
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    ms: f64,
    submitted: u64,
    frames: u32,
}

impl Meter {
    fn tick(&mut self, now: Instant, submitted: u64) -> Option<Sample> {
        let prev = self.last.replace(now)?;
        let delta = now.saturating_duration_since(prev);
        if delta.is_zero() || delta > MAX_GAP {
            *self = Self {
                last: Some(now),
                ..default()
            };
            return None;
        }
        self.time += delta;
        self.frames += 1;
        self.submitted += submitted;
        if self.time < WINDOW || self.frames < MIN_FRAMES {
            return None;
        }
        let result = Sample {
            ms: self.time.as_secs_f64() * 1000. / f64::from(self.frames),
            submitted: self.submitted / u64::from(self.frames),
            frames: self.frames,
        };
        *self = Self {
            last: Some(now),
            ..default()
        };
        Some(result)
    }
}

#[derive(Default)]
struct Control {
    level: u8,
    slow: u8,
    fast: u8,
    changed: Option<Instant>,
    // 升档后用下一完整窗口核对几何提交。无收益时回退并锁住本次手势的上限。
    trial: Option<u64>,
    ceiling: u8,
}

impl Control {
    fn start(load: Load, settings: Settings, now: Instant) -> Self {
        Self {
            level: load.level().min(settings.max),
            ceiling: settings.max,
            changed: Some(now),
            ..default()
        }
    }

    fn adjust(&mut self, now: Instant, sample: Sample, fps: u8) -> &'static str {
        let budget = 1000. / f64::from(fps);
        if sample.ms > budget * 1.10 {
            self.slow = self.slow.saturating_add(1);
            self.fast = 0;
        } else if sample.ms < budget * 0.85 {
            self.fast = self.fast.saturating_add(1);
            self.slow = 0;
        } else {
            self.fast = 0;
            self.slow = 0;
        }
        if self
            .changed
            .is_some_and(|at| now.saturating_duration_since(at) < HOLD)
        {
            return "hold";
        }
        let reason = if self
            .trial
            .take()
            .is_some_and(|before| sample.submitted >= before)
        {
            self.level = self.level.saturating_sub(1);
            self.ceiling = self.level;
            "no_saving"
        } else if self.slow >= 2 && self.level < self.ceiling {
            self.trial = Some(sample.submitted);
            self.level += 1;
            "slow"
        } else if self.fast >= 3 && self.level > 0 {
            self.level -= 1;
            "fast"
        } else {
            return "steady";
        };
        self.slow = 0;
        self.fast = 0;
        self.changed = Some(now);
        reason
    }
}

use bevy::{
    camera::{primitives::Aabb, visibility::VisibleEntities},
    ecs::entity::EntityHashMap,
};
use scene_blocks::{Index, ProjectionTest, Sphere};
use std::any::TypeId;

// 合并同帧的原始提交和真正走短索引的三角形量。交互、档位和场景切换时更换版本。
#[derive(Resource, Clone, Default)]
pub(super) struct DrawFeedback(Arc<std::sync::Mutex<Option<(u64, u64)>>>);
impl DrawFeedback {
    pub(super) fn publish(&self, epoch: u64, triangles: u64) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((epoch, triangles));
    }
    fn take(&self, epoch: u64) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .filter(|&(e, _)| e == epoch)
            .map(|(_, n)| n)
    }
}

pub(super) fn install(app: &mut App) {
    let Some(settings) = Settings::configured() else {
        return;
    };
    let mut quality = Quality::new(settings);
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        let feedback = DrawFeedback::default();
        quality.feedback = Some(feedback.clone());
        render.insert_resource(feedback);
    }
    app.insert_resource(quality)
        .add_systems(
            PostUpdate,
            prepare
                .after(publish_camera)
                .after(scene_batches::prepare)
                .before(sync_camera_look)
                .before(render_gate::gate_viewport_render),
        )
        .add_systems(
            PostUpdate,
            finish
                .after(scene_batches::filter_draws)
                .before(stats::collect_view_stats)
                .before(scene_load::observe_visible),
        );
}

#[derive(Default)]
struct Counters {
    input: Load,
    hidden: Load,
    pages: u64,
    covered: u64,
    visited: bool,
}

#[derive(Clone, Copy)]
struct Member {
    triangles: u32,
    slot: Option<(usize, usize)>,
    refno: RefU64,
    owner: RefU64,
    protected: bool,
}
#[derive(Default)]
struct Catalog {
    index: Index,
    members: EntityHashMap<Member>,
    mesh_ids: HashSet<AssetId<Mesh>>,
    // 在连续的实体索引区间复用行号。按完整 Entity 校验代次，稀疏大索引走原映射。
    dense: Vec<Option<(Entity, Member)>>,
    selected: HashSet<RefU64>,
    hovered: Option<RefU64>,
    last: Option<(Mat4, u8, UVec2, f32)>,
    dirty: bool,
}
#[derive(Resource)]
pub(super) struct Quality {
    settings: Settings,
    feedback: Option<DrawFeedback>,
    control: Option<Control>,
    meter: Meter,
    stable: Load,
    catalog: Catalog,
    counts: Counters,
    report_load: bool,
    restore: Option<Instant>,
    work: Duration,
    samples: u32,
    revision: u64,
    warmup: u8,
    epoch: u64,
    filter_time: Duration,
    filters: u32,
    last_input: Option<Instant>,
}

impl Quality {
    fn new(settings: Settings) -> Self {
        Self {
            settings,
            feedback: None,
            control: None,
            meter: default(),
            stable: default(),
            catalog: Catalog {
                dirty: true,
                ..default()
            },
            counts: default(),
            report_load: true,
            restore: None,
            work: Duration::ZERO,
            samples: 0,
            revision: 0,
            warmup: 0,
            epoch: 0,
            filter_time: Duration::ZERO,
            filters: 0,
            last_input: None,
        }
    }
    pub(super) fn level(&self) -> u8 {
        self.control.as_ref().map_or(0, |c| c.level)
    }
    pub(super) fn visiting(&self) -> bool {
        self.report_load || self.control.is_some()
    }
    pub(super) fn omit(&mut self, entity: Entity) -> bool {
        let Some(member) = self.catalog.get(entity) else {
            return false;
        };
        let n = u64::from(member.triangles);
        self.counts.input.objects += 1;
        self.counts.input.triangles += n;
        if member.protected || self.level() == 0 {
            return false;
        }
        if let Some(slot) = member.slot
            && self.catalog.index.hidden_at(slot)
            && self.catalog.hovered != Some(member.refno)
            && self.catalog.hovered != Some(member.owner)
        {
            self.counts.hidden.objects += 1;
            self.counts.hidden.triangles += n;
            return true;
        }
        false
    }
    pub(super) fn add_filter_time(&mut self, elapsed: Duration) {
        self.filter_time += elapsed;
        self.filters += 1;
    }
    fn gross(&self) -> u64 {
        self.counts.pages
            + self
                .counts
                .input
                .triangles
                .saturating_sub(self.counts.hidden.triangles + self.counts.covered)
    }
    pub(super) fn submission(&self) -> Option<(u64, u64)> {
        self.control.as_ref().map(|_| (self.epoch, self.gross()))
    }
    pub(super) fn account_pages(&mut self, submitted: u64, covered: u64) {
        self.counts.visited = true;
        self.counts.pages = submitted;
        self.counts.covered = covered;
    }
}

type Sources<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static ModelMesh,
        &'static ModelPickTarget,
        &'static GlobalTransform,
        &'static Mesh3d,
        Option<&'static Aabb>,
        Has<RenderLayers>,
        Option<&'static MeshMaterial3d<SglLookMaterial>>,
    ),
>;
type ChangedSources<'w, 's> = Query<
    'w,
    's,
    (),
    (
        With<ModelMesh>,
        Or<(
            Changed<Mesh3d>,
            Changed<GlobalTransform>,
            Changed<ModelMesh>,
            Changed<ModelPickTarget>,
            Changed<Aabb>,
        )>,
    ),
>;

impl Catalog {
    fn get(&self, id: Entity) -> Option<&Member> {
        if self.dense.is_empty() {
            return self.members.get(&id);
        }
        let (stored, member) = self.dense.get(id.index().index() as usize)?.as_ref()?;
        (*stored == id).then_some(member)
    }
    fn commit_index(&mut self) {
        let extent = self
            .members
            .keys()
            .map(|e| e.index().index() as usize + 1)
            .max()
            .unwrap_or(0);
        self.dense.clear();
        if extent == 0 || extent > self.members.len().saturating_mul(4) {
            return;
        }
        self.dense.resize(extent, None);
        for (id, member) in self.members.drain() {
            self.dense[id.index().index() as usize] = Some((id, member));
        }
    }

    fn rebuild(&mut self, sources: &Sources, meshes: &Assets<Mesh>) {
        self.members.clear();
        self.dense.clear();
        self.mesh_ids.clear();
        let mut candidates = Vec::new();
        let mut counts = HashMap::new();
        for (id, model, target, world, mesh, bounds, _, _) in sources.iter() {
            self.mesh_ids.insert(mesh.0.id());
            let triangles = *counts.entry(mesh.0.id()).or_insert_with(|| {
                meshes
                    .get(&mesh.0)
                    .filter(|m| m.primitive_topology() == PrimitiveTopology::TriangleList)
                    .map_or(0, |m| {
                        m.indices().map_or_else(|| m.count_vertices(), |v| v.len()) as u32 / 3
                    })
            });
            if !model.line
                && !model.room_shell
                && model.colour[3] == 255
                && triangles > 0
                && !scene_batches::protected(&target.noun)
                && let Some(ball) = bounds.and_then(|b| Sphere::from_bounds(b, world))
            {
                candidates.push((id, ball));
            }
            self.members.insert(
                id,
                Member {
                    triangles,
                    slot: None,
                    refno: model.refno,
                    owner: model.owner,
                    protected: true,
                },
            );
        }
        self.index.rebuild(candidates);
        for (id, member) in &mut self.members {
            member.slot = self.index.slot(id);
        }
        self.commit_index();
        self.last = None;
        self.dirty = false;
    }
    fn protect(
        &mut self,
        id: Entity,
        masked: bool,
        material: Option<&MeshMaterial3d<SglLookMaterial>>,
        materials: &Assets<SglLookMaterial>,
    ) {
        let member = if self.dense.is_empty() {
            self.members.get_mut(&id)
        } else {
            self.dense
                .get_mut(id.index().index() as usize)
                .and_then(Option::as_mut)
                .filter(|(stored, _)| *stored == id)
                .map(|(_, row)| row)
        };
        let Some(member) = member else {
            return;
        };
        member.protected = member.slot.is_none()
            || masked
            || self.selected.contains(&member.refno)
            || self.selected.contains(&member.owner)
            || material.is_none_or(|mat| {
                materials.get(&mat.0).is_none_or(|m| {
                    m.opacity() != 1. || m.params.flags.z != 0 || m.params.flags.w != 0
                })
            });
    }
}
type Appearance<'w, 's> = Query<
    'w,
    's,
    Entity,
    (
        With<ModelMesh>,
        Or<(
            Changed<RenderLayers>,
            Changed<MeshMaterial3d<SglLookMaterial>>,
        )>,
    ),
>;

#[derive(bevy::ecs::system::SystemParam)]
struct Changes<'w, 's> {
    modified: ChangedSources<'w, 's>,
    removed: RemovedComponents<'w, 's, ModelMesh>,
    lost: RemovedComponents<'w, 's, Aabb>,
    meshes: MessageReader<'w, 's, AssetEvent<Mesh>>,
    materials: MessageReader<'w, 's, AssetEvent<SglLookMaterial>>,
    appearance: Appearance<'w, 's>,
    layers: RemovedComponents<'w, 's, RenderLayers>,
    lost_material: RemovedComponents<'w, 's, MeshMaterial3d<SglLookMaterial>>,
}

#[derive(bevy::ecs::system::SystemParam)]
struct SceneInputs<'w> {
    meshes: Res<'w, Assets<Mesh>>,
    materials: Res<'w, Assets<SglLookMaterial>>,
    clip: Res<'w, room_clip::RoomClip>,
    holes: Res<'w, virtual_hole::HolePreview>,
}

fn prepare(
    navigation: Option<Res<super::navigation::Navigation>>,
    mut q: ResMut<Quality>,
    mut view: ResMut<View3d>,
    mut spatial: ResMut<scene_batches::SpatialBatches>,
    mut changes: Changes,
    sources: Sources,
    inputs: SceneInputs,
    lod: Option<Res<mesh_lod::DisplayMeshes>>,
) {
    let SceneInputs {
        meshes,
        materials,
        clip,
        holes,
    } = inputs;
    let q = &mut *q;
    let cached = navigation.as_deref().is_some_and(|nav| nav.active());
    let now = Instant::now();
    let timing = view.load_tracker.timing;
    let pending = view.has_pending_scene();
    let mut source_dirty = !changes.modified.is_empty() || !changes.removed.is_empty();
    changes.removed.clear();
    for id in changes.lost.read() {
        source_dirty |= q.catalog.get(id).is_some();
    }
    for event in changes.meshes.read() {
        if let AssetEvent::Modified { id } | AssetEvent::Removed { id } | AssetEvent::Added { id } =
            event
        {
            // 辅助网格会随相机缩放改变，不能触发模型重建。
            source_dirty |= q.catalog.mesh_ids.contains(id);
        }
    }
    let mut appearance = false;
    for event in changes.materials.read() {
        appearance |= matches!(
            event,
            AssetEvent::Modified { .. } | AssetEvent::Removed { .. }
        );
    }
    if source_dirty && timing && !pending {
        log(format!(
            r#"{{"event":"invalidate","pending":{},"revision":{}}}"#,
            pending, q.revision
        ));
    }
    q.catalog.dirty |= source_dirty || pending || navigation.as_deref().is_some_and(|n| n.redraw());
    if q.catalog.dirty {
        if pending {
            q.stable = Load::default();
        }
        q.report_load = true;
    }
    let active = view.interacting()
        && view.look.mode == LookMode::E3d
        && view.drag_downgrade
        && !pending
        && !mesh_lod::exact_required(&view, Some(&clip), Some(&holes))
        && view.xray.is_empty()
        && !view.is_isolated()
        && view.clearance_targets.is_empty()
        && !mesh_lod::owns_display(lod.as_deref(), &view);
    if !active {
        if q.control.take().is_some() {
            q.restore = Some(q.last_input.take().unwrap_or(now));
            q.epoch = q.epoch.wrapping_add(1);
            q.meter = default();
            q.catalog.index.reset_history();
            q.catalog.last = None;
            q.report_load = true;
            spatial.redraw = true;
            if timing {
                log(format!(
                    r#"{{"event":"restore","hidden":{},"level":0}}"#,
                    q.counts.hidden.objects
                ));
            }
        }
        view.motion_level = 0;
    }
    q.counts = default();
    if pending {
        q.report_load = false;
        return;
    }
    let rebuilt = q.catalog.dirty && !cached;
    if rebuilt {
        q.catalog.rebuild(&sources, &meshes);
        q.revision = q.revision.wrapping_add(1);
        q.epoch = q.epoch.wrapping_add(1);
        if q.catalog.members.is_empty() && q.catalog.dense.is_empty() {
            q.stable = Load::default();
        }
        spatial.redraw = true;
    }
    let all = rebuilt || appearance;
    let selected_changed = q.catalog.selected != view.selected;
    q.catalog.hovered = view.hovered;
    if all {
        q.catalog.selected.clone_from(&view.selected);
        for (id, _, _, _, _, _, masked, mat) in sources.iter() {
            q.catalog.protect(id, masked, mat, &materials);
        }
        changes.layers.clear();
        changes.lost_material.clear();
    } else {
        if selected_changed {
            let changed: Vec<_> = q
                .catalog
                .selected
                .symmetric_difference(&view.selected)
                .copied()
                .collect();
            q.catalog.selected.clone_from(&view.selected);
            for key in changed {
                if let Some(ids) = view.load_tracker.material_index.by_ref.get(&key) {
                    for &id in ids {
                        if let Ok((_, _, _, _, _, _, masked, mat)) = sources.get(id) {
                            q.catalog.protect(id, masked, mat, &materials);
                        }
                    }
                }
            }
        }
        for id in changes
            .appearance
            .iter()
            .chain(changes.layers.read())
            .chain(changes.lost_material.read())
        {
            if let Ok((_, _, _, _, _, _, masked, mat)) = sources.get(id) {
                q.catalog.protect(id, masked, mat, &materials);
            }
        }
    }
    if !active {
        q.report_load = true;
        q.warmup = 2;
        return;
    }
    if q.control.is_none() {
        q.control = Some(Control::start(q.stable, q.settings, now));
        q.epoch = q.epoch.wrapping_add(1);
        q.filter_time = Duration::ZERO;
        q.filters = 0;
        q.restore = None;
        q.meter = default();
        q.warmup = 2;
        q.work = Duration::ZERO;
        q.samples = 0;
        spatial.redraw = true;
        if timing {
            log(format!(
                r#"{{"event":"start","level":{},"target":{},"objects":{},"triangles":{}}}"#,
                q.level(),
                q.settings.fps,
                q.stable.objects,
                q.stable.triangles
            ));
        }
    }
    let level = q.level();
    q.last_input = view
        .interacting_until
        .and_then(|at| at.checked_sub(INTERACTION_QUALITY_HOLD));
    view.motion_level = if q.settings.effects { level } else { 0 };
    let pose = (
        view.clip_from_world,
        level,
        view.size,
        view.pixels_per_point,
    );
    if cached {
        return;
    }
    if q.catalog.last != Some(pose) {
        if q.catalog.last.is_some_and(|current| current.1 != level) {
            spatial.redraw = true;
        }
        let start = timing.then(Instant::now);
        if level != 0 {
            let h = view.size.y as f32 / view.pixels_per_point.max(1.);
            let projection =
                ProjectionTest::adaptive(view.clip_from_world, h, PIXELS[level as usize]);
            q.catalog.index.update(projection);
        } else {
            q.catalog.index.reset_history();
        }
        if let Some(t) = start {
            q.work += t.elapsed();
            q.samples += 1;
        }
        q.catalog.last = Some(pose);
    }
}

fn log(data: String) {
    let line = format!("[plant-quality] {data}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::info_1(&line.into());
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{line}");
}

pub(super) fn finish(
    navigation: Option<Res<super::navigation::Navigation>>,
    mut q: ResMut<Quality>,
    view: Res<View3d>,
    pending: Res<render_gate::PipelinesPending>,
    mut cameras: Query<(&Camera, &mut VisibleEntities), With<ViewCamera>>,
) {
    let q = &mut *q;
    let Ok((camera, mut visible)) = cameras.single_mut() else {
        q.meter = default();
        return;
    };
    let cached = navigation.as_deref().filter(|n| n.active());
    let restored = cached.is_some_and(|n| n.still() && n.full().is_some()) && q.restore.is_some();
    if (!camera.is_active && !restored) || view.has_pending_scene() {
        q.meter = default();
        return;
    }
    if let Some((objects, triangles)) = cached.and_then(|nav| nav.moving_drawn()) {
        q.counts.input = Load { objects, triangles };
    }
    if !q.counts.visited && q.visiting() && cached.is_none() {
        let start = view.load_tracker.timing.then(Instant::now);
        let list = visible.get_mut(TypeId::of::<Mesh3d>());
        list.retain(|id| !q.omit(*id));
        if let Some(t) = start {
            q.add_filter_time(t.elapsed());
        }
    }
    let now = Instant::now();
    let ready = view.pending_resize.is_none()
        && view.prepared_resize.is_none()
        && view.image_scale == view.render_scale
        && !pending.get();
    if q.control.is_none() {
        q.stable = cached
            .and_then(|nav| nav.full())
            .map_or(q.counts.input, |(objects, triangles)| Load { objects, triangles });
        q.report_load = false;
        if ready
            && let Some(since) = q.restore.take()
            && view.load_tracker.timing
        {
            log(format!(
                r#"{{"event":"restored","level":0,"objects":{},"triangles":{},"ms":{},"scale":{}}}"#,
                q.stable.objects,
                q.stable.triangles,
                now.saturating_duration_since(since).as_millis(),
                view.render_scale
            ));
        }
        return;
    }
    if !ready || q.warmup > 0 {
        q.warmup = q.warmup.saturating_sub(1);
        q.meter = default();
        return;
    }
    let gross = q.gross();
    let submitted = q
        .feedback
        .as_ref()
        .and_then(|f| f.take(q.epoch))
        .unwrap_or(gross);
    if let Some(sample) = q.meter.tick(now, submitted) {
        let level = q.level();
        let reason = q
            .control
            .as_mut()
            .unwrap()
            .adjust(now, sample, q.settings.fps);
        if level != q.level() {
            q.epoch = q.epoch.wrapping_add(1);
        }
        if view.load_tracker.timing {
            let avg = q.work.as_micros() / u128::from(q.samples.max(1));
            log(format!(
                r#"{{"event":"window","level":{},"next":{},"reason":"{}","frames":{},"ms":{:.3},"objects":{},"triangles":{},"hidden":{},"hidden_triangles":{},"page_triangles":{},"project_us":{},"index_revision":{},"gross_triangles":{},"effect_level":{},"filter_us":{}}}"#,
                level,
                q.level(),
                reason,
                sample.frames,
                sample.ms,
                q.counts.input.objects,
                q.counts.input.triangles,
                q.counts.hidden.objects,
                q.counts.hidden.triangles,
                sample.submitted,
                avg,
                q.revision,
                gross,
                view.motion_level,
                q.filter_time.as_micros() / u128::from(q.filters.max(1))
            ));
            q.work = Duration::ZERO;
            q.samples = 0;
            q.filter_time = Duration::ZERO;
            q.filters = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_maximum_workload_select_the_starting_level() {
        assert_eq!(
            Settings::parse(Some("24"), Some("9"), false),
            Settings {
                fps: 30,
                max: 4,
                effects: false
            }
        );
        for (objects, triangles, expected) in [
            (4999, 299999, 0),
            (5000, 0, 1),
            (0, 300000, 1),
            (20000, 200, 2),
            (2, 1500000, 2),
            (50000, 0, 3),
            (100, 3000000, 3),
            (53736, 4320552, 3),
        ] {
            assert_eq!(Load { objects, triangles }.level(), expected);
        }
        let control = Control::start(
            Load {
                objects: 50000,
                triangles: 0,
            },
            Settings::parse(Some("45"), Some("1"), true),
            Instant::now(),
        );
        assert_eq!((control.level, control.ceiling), (1, 1));
        assert_eq!(PIXELS[4], (4., 6.));
    }

    #[test]
    fn slow_then_fast_windows_change_one_step_and_obey_cooldown() {
        let t = Instant::now();
        for fps in [30, 45, 60] {
            let mut c = Control::start(
                Load {
                    objects: 6000,
                    triangles: 20,
                },
                Settings {
                    fps,
                    max: 4,
                    effects: true,
                },
                t,
            );
            let sample = |ratio: f64, submitted| Sample {
                ms: ratio * 1000. / f64::from(fps),
                submitted,
                frames: 20,
            };
            let mut feed =
                |ms, ratio, n| c.adjust(t + Duration::from_millis(ms), sample(ratio, n), fps);
            assert_eq!(feed(500, 1.25, 1000), "hold");
            assert_eq!(feed(1000, 1.25, 1000), "slow");
            assert_eq!(feed(1500, 1.25, 920), "hold");
            assert_eq!(feed(2000, 1., 910), "steady");
            assert_eq!(feed(2500, 0.72, 900), "steady");
            assert_eq!(feed(3000, 0.72, 900), "steady");
            assert_eq!(feed(3500, 0.72, 900), "fast");
            assert_eq!(c.level, 1);
        }
    }

    #[test]
    fn no_geometry_gain_rolls_back_and_caps_further_degradation() {
        let t = Instant::now();
        let mut c = Control::start(Load::default(), Settings::parse(None, None, true), t);
        let mut reasons = Vec::new();
        for i in 1..=7 {
            reasons.push(c.adjust(
                t + Duration::from_millis(i * 500),
                Sample {
                    ms: 60.,
                    submitted: 4000,
                    frames: 9,
                },
                30,
            ));
        }
        assert_eq!(reasons[1], "slow");
        assert_eq!(reasons[3], "no_saving");
        assert_eq!((c.level, c.ceiling), (0, 0));
    }

    #[test]
    fn measures_only_contiguous_active_intervals_and_ignores_background_gaps() {
        for fps in [15u64, 25, 30, 45, 60] {
            let now = Instant::now();
            let mut meter = Meter::default();
            assert!(meter.tick(now, 17).is_none());
            assert!(meter.tick(now + Duration::from_secs(4), 18).is_none());
            let mut samples = Vec::new();
            for i in 1..=fps * 2 {
                if let Some(s) = meter.tick(
                    now + Duration::from_secs(4) + Duration::from_micros(i * 1_000_000 / fps),
                    500,
                ) {
                    assert!(s.frames >= 6);
                    assert_eq!(s.submitted, 500);
                    assert!((s.ms - 1000. / fps as f64).abs() < 0.001);
                    samples.push(s);
                }
            }
            assert!(samples.len() >= 3);
        }
    }
}

#[cfg(test)]
mod behavior;
