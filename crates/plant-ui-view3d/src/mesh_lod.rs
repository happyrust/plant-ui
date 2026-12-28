//! 显示副本只参与选档。装载、取景和可见性回执继续使用原网格。
use std::collections::{HashMap, HashSet, VecDeque};

use bevy::asset::LoadState;
use bevy::camera::primitives::{Aabb, MeshAabb};
use bevy::camera::visibility::NoAutoAabb;
use bevy::picking::mesh_picking::ray_cast::SimplifiedMesh;
use bevy::prelude::*;

use super::{
    View3d, mesh_source, room_clip::RoomClip, stats::triangle_count, virtual_hole::HolePreview,
};

const ENTER: f32 = 48.;
const LEAVE: f32 = ENTER * 1.15;
const MIN_TRIANGLES: u64 = 256;
const MAX_LOADING: usize = 6;
// Frozen E3D pipe-array sweep. At 8192 instances FPS improved in all six
// runs. At 7168 P95 frame time still improved in all six. Do not churn
// proxies when a user hides a small group near the entry threshold.
const ADAPTIVE_ENTER: usize = 8_192;
const ADAPTIVE_STAY: usize = 7_168;

mod levels;
use levels::{Level, Mode};

type Job = (AssetId<Mesh>, Level);

#[derive(Clone, Copy, Debug)]
struct ZoomBand {
    low: f32,
    high: f32,
}

impl Default for ZoomBand {
    fn default() -> Self {
        Self {
            low: 0.,
            high: f32::INFINITY,
        }
    }
}

impl ZoomBand {
    fn include(&mut self, mode: Mode, level: Level, pixels: f32, scale: f32, active: bool) {
        if !pixels.is_finite() || pixels <= 0. || !scale.is_finite() || scale <= 0. {
            self.high = 0.;
            return;
        }
        let (lower, upper) = match (mode, level) {
            (Mode::Auto | Mode::Adaptive, Level::Full) => (102., f32::INFINITY),
            (Mode::Auto | Mode::Adaptive, Level::One) => (25.5, 138.),
            (Mode::Auto | Mode::Adaptive, Level::Two) => (0., 34.5),
            // 旧版只有已显示的低模才沿用退出阈值。等待上传时仍按进入阈值选档。
            (Mode::Scene, Level::One) => (0., if active { LEAVE } else { ENTER }),
            (Mode::Scene, _) => (ENTER, f32::INFINITY),
            (Mode::Fixed(_), _) => return,
        };
        self.low = self.low.max(lower * (scale / pixels));
        self.high = self.high.min(upper * (scale / pixels));
    }

    fn contains(self, scale: f32) -> bool {
        scale.is_finite() && scale > self.low * 1.00001 && scale < self.high * 0.99999
    }
}

#[derive(Clone, Copy)]
struct MeshFacts {
    triangles: u64,
    bounds: Aabb,
}

#[derive(Component)]
pub(super) struct DisplayMesh {
    pub(super) original: Handle<Mesh>,
    // 区分首次投影和已有滞回状态。等待副本时仍显示 L0。
    previous: Option<Level>,
    // The mesh currently owned by LOD. Full is temporary while changing
    // proxies, so an edit can still revoke the picking and bounds overrides.
    active: Option<(Level, AssetId<Mesh>)>,
}

impl DisplayMesh {
    pub(super) fn new(original: Handle<Mesh>) -> Self {
        Self {
            original,
            previous: None,
            active: None,
        }
    }
}

struct Proxy {
    handle: Handle<Mesh>,
    bounds: Aabb,
}

#[derive(Resource, Default)]
pub(super) struct DisplayMeshes {
    mode: Mode,
    requested: HashMap<AssetId<Mesh>, Handle<Mesh>>,
    failed: HashSet<AssetId<Mesh>>,
    queue: VecDeque<AssetId<Mesh>>,
    waiting: HashMap<Job, Vec<Entity>>,
    generate: VecDeque<Job>,
    // None 表示本次源版本无法生成，无需在下一次相机移动时重试。
    ready: HashMap<Job, Option<Proxy>>,
    pending_upload: HashSet<Job>,
    bounds: HashMap<AssetId<Mesh>, Aabb>,
    facts: HashMap<AssetId<Mesh>, MeshFacts>,
    keys: HashMap<AssetId<Mesh>, String>,
    loading: HashSet<AssetId<Mesh>>,
    last: Option<(Mat4, f32)>,
    band: Option<ZoomBand>,
    preview_changed: bool,
    selection: HashSet<plant_ui::RefU64>,
    #[cfg(not(target_arch = "wasm32"))]
    directory: std::path::PathBuf,
}

fn level(previous: bool, diameter: f32) -> bool {
    diameter.is_finite() && diameter >= 0. && diameter < if previous { LEAVE } else { ENTER }
}

/// 使用 L0 的局部包围盒。世界变换中各轴缩放独立，不能只取第一根轴。
fn projected(clip: Mat4, height: f32, transform: &GlobalTransform, bounds: &Aabb) -> Option<f32> {
    let affine = transform.affine();
    let center = clip * transform.transform_point(bounds.center.into()).extend(1.);
    let radius = (affine.matrix3.x_axis.abs() * bounds.half_extents.x
        + affine.matrix3.y_axis.abs() * bounds.half_extents.y
        + affine.matrix3.z_axis.abs() * bounds.half_extents.z)
        .length();
    let x = clip.row(0).truncate().length() * radius;
    let y = clip.row(1).truncate().length() * radius;
    if clip.row(3).truncate() == Vec3::ZERO && center.w > 0. && center.is_finite() && height > 0. {
        // Orthographic motion does not change the projected diameter. Keep the
        // current proxy when outside the frustum instead of moving archetypes.
        return Some(height * y / center.w);
    }
    let w = clip.row(3).truncate().length() * radius;
    let z = clip.row(2).truncate().length() * radius;
    if height <= 0.
        || !center.is_finite()
        || center.w <= w
        || center.x.abs() > center.w + x + w
        || center.y.abs() > center.w + y + w
        || center.z < -z
        || center.z > center.w + z + w
    {
        return None;
    }
    Some(height * y / center.w)
}

fn restore(commands: &mut Commands, entity: Entity, state: &mut DisplayMesh, mesh: &mut Mesh3d) {
    if state
        .active
        .is_some_and(|(_, handle)| handle == mesh.0.id() && handle != state.original.id())
    {
        mesh.0 = state.original.clone();
    }
    state.active = None;
    state.previous = None;
    commands
        .entity(entity)
        .remove::<(SimplifiedMesh, NoAutoAabb)>();
}

// 截断和开孔会读取并暂时接管 Mesh3d，必须在它们读取前归还精确几何。
pub(super) fn restore_before_edits(
    mut commands: Commands,
    view: Res<View3d>,
    mut cache: ResMut<DisplayMeshes>,
    mut models: Query<(Entity, &mut DisplayMesh, &mut Mesh3d)>,
) {
    if cache.last.is_none() || !edits_pending(&view) {
        return;
    }
    for (entity, mut state, mut mesh) in &mut models {
        if state.active.is_some() {
            restore(&mut commands, entity, &mut state, &mut mesh);
        }
    }
    cache.last = None;
}

/// Preview tiles and first-load placeholders have no reliable scene size yet.
/// Adaptive mode waits for regular selection. Explicit off overrides legacy LOD.
pub(super) fn allow_preview(cache: Option<&DisplayMeshes>, view: &View3d) -> bool {
    cache.map_or(view.look.mesh_lod, |c| c.mode.enabled(view.look.mesh_lod))
}

// Adaptive owns the scene even before its entry threshold is reached.
// Its first-load preview is deliberately off, so allow_preview alone is insufficient.
pub(super) fn owns_display(cache: Option<&DisplayMeshes>, view: &View3d) -> bool {
    cache.is_some_and(|c| c.mode == Mode::Adaptive) || allow_preview(cache, view)
}

fn edits_pending(view: &View3d) -> bool {
    !view.room_clip_ops.is_empty() || !view.virtual_hole_ops.is_empty()
}

pub(super) fn exact_required(
    view: &View3d,
    clip: Option<&RoomClip>,
    holes: Option<&HolePreview>,
) -> bool {
    view.load_tracker.measuring
        || edits_pending(view)
        || clip.is_some_and(RoomClip::needs_exact_meshes)
        || holes.is_some_and(HolePreview::needs_exact_meshes)
}

pub(super) fn selected(view: &View3d, refno: plant_ui::RefU64, owner: plant_ui::RefU64) -> bool {
    view.selected.contains(&refno) || view.selected.contains(&owner)
}

fn valid_key(key: &str) -> bool {
    (1..=128).contains(&key.len()) && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

impl DisplayMeshes {
    #[cfg(test)]
    pub(super) fn for_test(query: &str) -> Self {
        Self {
            mode: Mode::parse(query),
            ..Default::default()
        }
    }

    #[cfg(any(test, all(target_arch = "wasm32", feature = "viewport-bench")))]
    pub(super) fn busy(&self) -> bool {
        !self.queue.is_empty()
            || !self.loading.is_empty()
            || !self.generate.is_empty()
            || !self.pending_upload.is_empty()
    }

    fn poll(&mut self, assets: &AssetServer, meshes: &Assets<Mesh>) -> Vec<AssetId<Mesh>> {
        let mut ready = Vec::new();
        self.loading.retain(|key| {
            let copy = &self.requested[key];
            if meshes.contains(copy.id()) {
                ready.push(*key);
                return false;
            }
            if matches!(assets.get_load_state(copy.id()), Some(LoadState::Failed(_))) {
                self.failed.insert(*key);
                ready.push(*key);
                return false;
            }
            true
        });
        ready
    }

    fn fill(&mut self, assets: &AssetServer) {
        while self.loading.len() < MAX_LOADING {
            let Some(id) = self.queue.pop_front() else {
                break;
            };
            let Some(key) = self.keys.get(&id) else {
                continue;
            };
            let path = mesh_source::coarse_path(key);
            self.requested.insert(id, assets.load(path));
            self.loading.insert(id);
        }
    }

    fn accept(&mut self, job: Job, handle: Handle<Mesh>, meshes: &Assets<Mesh>) -> bool {
        let (Some(fine), Some(copy)) = (meshes.get(job.0), meshes.get(&handle)) else {
            return false;
        };
        if triangle_count(copy) == 0 || triangle_count(copy) >= triangle_count(fine) {
            return false;
        }
        let (Some(bounds), Some(other)) = (fine.get_aabb(), copy.get_aabb()) else {
            return false;
        };
        self.bounds.insert(job.0, bounds);
        let union = Aabb::from_min_max(
            bounds.min().min(other.min()).into(),
            bounds.max().max(other.max()).into(),
        );
        self.ready.insert(
            job,
            Some(Proxy {
                handle,
                bounds: union,
            }),
        );
        true
    }

    fn fallback(&mut self, job: Job) {
        if self.mode == Mode::Scene {
            self.ready.insert(job, None);
            self.waiting.remove(&job);
        } else {
            self.generate.push_back(job);
        }
    }

    fn upstream(&mut self, id: AssetId<Mesh>, meshes: &Assets<Mesh>) {
        let job = (id, Level::One);
        if !self.failed.contains(&id)
            && let Some(handle) = self.requested.get(&id).cloned()
            && self.accept(job, handle, meshes)
        {
            return;
        }
        self.failed.insert(id);
        self.fallback(job);
    }

    fn request(&mut self, job: Job, original: &Handle<Mesh>, meshes: &Assets<Mesh>) {
        let (id, level) = job;
        if level == Level::Two || self.failed.contains(&id) {
            self.fallback(job);
        } else if self.loading.contains(&id) {
            // 正在装载，本帧只更新等待名单。
        } else if self.requested.contains_key(&id) {
            self.upstream(id, meshes);
        } else if let Some(key) = original
            .path()
            .and_then(|path| path.path().file_stem())
            .and_then(|name| name.to_str())
            .filter(|key| valid_key(key))
        {
            self.keys.entry(id).or_insert_with(|| key.to_owned());
            self.queue.push_back(id);
        } else {
            self.fallback(job);
        }
    }

    fn invalidate_proxies(
        &mut self,
        changed: &HashSet<AssetId<Mesh>>,
        meshes: &Assets<Mesh>,
    ) -> bool {
        if changed.is_empty() {
            return false;
        }
        // 缓存由原网格和档位索引。副本自身的变更需要按句柄反查，重新校验包围盒和上传回执。
        let before = self.ready.len();
        self.ready.retain(|_, proxy| {
            !proxy
                .as_ref()
                .is_some_and(|p| changed.contains(&p.handle.id()))
        });
        let mut invalid = before != self.ready.len();
        self.requested.retain(|source, handle| {
            if changed.contains(&handle.id()) && !meshes.contains(handle.id()) {
                self.loading.remove(source);
                self.failed.insert(*source);
                invalid = true;
                return false;
            }
            true
        });
        invalid
    }

    fn invalidate(&mut self, id: AssetId<Mesh>, meshes: &Assets<Mesh>) {
        self.facts.remove(&id);
        self.bounds.remove(&id);
        self.requested.remove(&id);
        self.failed.remove(&id);
        self.loading.remove(&id);
        for level in [Level::One, Level::Two] {
            self.ready.remove(&(id, level));
            self.pending_upload.remove(&(id, level));
        }
        // 源内容已被替换，原路径的旧副本也不可再用。
        if let Some(fine) = meshes.get(id)
            && let Some(bounds) = fine.get_aabb()
        {
            self.bounds.insert(id, bounds);
            self.failed.insert(id);
        }
    }
}

fn install(
    commands: &mut Commands,
    entity: Entity,
    state: &mut DisplayMesh,
    mesh: &mut Mesh3d,
    level: Level,
    proxy: &Proxy,
) {
    if mesh.0.id() != state.original.id()
        && state.active.is_none_or(|(_, handle)| mesh.0.id() != handle)
    {
        return;
    }
    if state.active == Some((level, proxy.handle.id())) && mesh.0.id() == proxy.handle.id() {
        return;
    }
    commands.entity(entity).insert((
        SimplifiedMesh(state.original.clone()),
        NoAutoAabb,
        proxy.bounds,
    ));
    mesh.0 = proxy.handle.clone();
    state.active = Some((level, proxy.handle.id()));
}

type Models<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static mut DisplayMesh,
        &'static mut Mesh3d,
        &'static GlobalTransform,
        &'static InheritedVisibility,
        Option<&'static Aabb>,
    ),
>;

type Changes = Or<(
    Added<Aabb>,
    Added<DisplayMesh>,
    Changed<GlobalTransform>,
    Changed<InheritedVisibility>,
)>;

#[allow(clippy::too_many_arguments)]
pub(super) fn select(
    mut commands: Commands,
    view: Res<View3d>,
    clip: Res<RoomClip>,
    holes: Res<HolePreview>,
    mut cache: ResMut<DisplayMeshes>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    uploads: Option<Res<super::scene_upload::Uploads>>,
    mut access: ParamSet<(Query<(), (With<DisplayMesh>, Changes)>, Models)>,
    mut adaptive_scene: Local<Option<(u64, bool)>>,
    mut removed: RemovedComponents<DisplayMesh>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    #[cfg(target_arch = "wasm32")] options: Option<Res<super::mesh_opt::Options>>,
    owners: Query<&super::ModelMesh>,
) {
    let removed = removed.read().count() > 0;
    let adaptive = cache.mode == Mode::Adaptive && view.look.mode == plant_ui::LookMode::E3d;
    let enabled = allow_preview(Some(&cache), &view);
    let unchanged = (adaptive || (cache.last.is_some() && enabled)) && access.p0().is_empty();
    let mut models = access.p1();
    // Count inherited visibility before frustum culling, so orbiting does not
    // toggle the policy. A new scene must meet the entry threshold on its own.
    let enabled = if adaptive {
        let scene = view.load_tracker.scene_epoch;
        match *adaptive_scene {
            Some((id, active)) if id == scene && !removed && unchanged => active,
            previous => {
                let threshold = if previous == Some((scene, true)) {
                    ADAPTIVE_STAY
                } else {
                    ADAPTIVE_ENTER
                };
                let active = models
                    .iter()
                    .filter(|(_, _, _, _, visible, _)| visible.get())
                    .nth(threshold - 1)
                    .is_some();
                *adaptive_scene = Some((scene, active));
                active
            }
        }
    } else {
        *adaptive_scene = None;
        enabled
    };
    let mut source_changed = false;
    let mut changed = HashSet::new();
    for event in events.read() {
        if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = event {
            changed.insert(*id);
            if cache.facts.contains_key(id)
                || cache.bounds.contains_key(id)
                || cache.requested.contains_key(id)
                || cache.failed.contains(id)
                || [Level::One, Level::Two].into_iter().any(|level| {
                    cache.ready.contains_key(&(*id, level))
                        || cache.waiting.contains_key(&(*id, level))
                })
            {
                cache.invalidate(*id, &meshes);
                source_changed = true;
            }
        }
    }
    source_changed |= cache.invalidate_proxies(&changed, &meshes);
    let enabled = enabled && !exact_required(&view, Some(&clip), Some(&holes));
    #[cfg(not(target_arch = "wasm32"))]
    let changed_source = enabled && cache.directory != mesh_source::mesh_dir();
    #[cfg(target_arch = "wasm32")]
    let changed_source = false;
    if !enabled || changed_source {
        if cache.last.is_some() {
            for (entity, mut state, mut mesh, ..) in &mut models {
                if state.active.is_some() {
                    restore(&mut commands, entity, &mut state, &mut mesh);
                }
            }
        }
        if cache.last.is_some()
            || !cache.requested.is_empty()
            || !cache.ready.is_empty()
            || changed_source
        {
            *cache = DisplayMeshes {
                mode: cache.mode,
                ..Default::default()
            };
        }
        if !enabled {
            #[cfg(target_arch = "wasm32")]
            if options.as_ref().is_some_and(|o| o.diagnostics) && !view.has_pending_scene() {
                report(&mut models, &meshes);
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            cache.directory = mesh_source::mesh_dir();
        }
    }
    let frame = (
        view.clip_from_world,
        view.size.y as f32 / view.pixels_per_point.max(0.01),
    );
    let arrived = cache.poll(&assets, &meshes);
    let ortho = frame.0.row(3) == Vec4::W;
    let scale = frame.0.row(1).truncate().length() * frame.1;
    let unchanged_projection = match (cache.band, ortho) {
        (Some(band), true) => band.contains(scale),
        _ => cache.last == Some(frame),
    };
    let rescan = std::mem::take(&mut cache.preview_changed)
        || cache.last.is_none()
        || !unchanged_projection
        || cache.selection != view.selected
        || removed
        || source_changed
        || !unchanged;
    let prepared = |id| {
        uploads
            .as_deref()
            .is_none_or(|u| !changed.contains(&id) && u.prepared(id))
    };
    let mut completed = Vec::new();
    if rescan {
        cache.last = Some(frame);
        let mut band = ZoomBand::default();
        cache.selection.clone_from(&view.selected);
        let mut retained = HashSet::new();
        cache.queue.clear();
        cache.waiting.clear();
        cache.pending_upload.clear();
        cache.generate.clear();
        for (entity, mut state, mut mesh, transform, visible, aabb) in &mut models {
            let id = state.original.id();
            if removed {
                retained.insert(id);
            }
            if state.active.is_some_and(|(_, handle)| {
                handle != mesh.0.id() || changed.contains(&id) || changed.contains(&handle)
            }) {
                restore(&mut commands, entity, &mut state, &mut mesh);
            }
            if state.active.is_none() && mesh.0.id() != id {
                continue;
            }
            let Some(fine) = meshes.get(id) else {
                // 源网格尚未到达时，预览由 preview 管理。
                if state.active.is_some() && state.previous.is_some() {
                    restore(&mut commands, entity, &mut state, &mut mesh);
                }
                continue;
            };
            let facts = match cache.facts.get(&id).copied() {
                Some(facts) => facts,
                None => {
                    let Some(bounds) = fine.get_aabb().or(aabb.copied()) else {
                        continue;
                    };
                    let facts = MeshFacts {
                        triangles: triangle_count(fine),
                        bounds,
                    };
                    cache.facts.insert(id, facts);
                    facts
                }
            };
            if facts.triangles < MIN_TRIANGLES && state.active.is_none() {
                continue;
            }
            let selected = !view.selected.is_empty()
                && owners
                    .get(entity)
                    .is_ok_and(|model| selected(&view, model.refno, model.owner));
            let pixels = if visible.get() && !selected && facts.triangles >= MIN_TRIANGLES {
                projected(frame.0, frame.1, transform, &facts.bounds)
            } else {
                None
            };
            let previous = if cache.mode == Mode::Scene {
                state.active.map(|(level, _)| level)
            } else {
                state.previous
            };
            let want = pixels.map(|px| cache.mode.choose(px, previous));
            let job = (id, want.unwrap_or(Level::Full));
            if ortho && let Some(px) = pixels {
                band.include(cache.mode, job.1, px, scale, previous == Some(Level::One));
            }
            if job.1 != Level::Full && !cache.ready.contains_key(&job) {
                let first = !cache.waiting.contains_key(&job);
                cache.waiting.entry(job).or_default().push(entity);
                if first {
                    cache.request(job, &state.original, &meshes);
                    if cache.ready.contains_key(&job) {
                        cache.waiting.remove(&job);
                    }
                }
            }
            if state.active.is_some_and(|(current, handle)| {
                current == job.1
                    && mesh.0.id() == handle
                    && cache
                        .ready
                        .get(&job)
                        .and_then(Option::as_ref)
                        .is_some_and(|p| p.handle.id() == handle)
            }) {
                continue;
            }
            let proxy = cache.ready.get(&job).and_then(Option::as_ref);
            if proxy.is_some_and(|p| !prepared(p.handle.id())) {
                cache.pending_upload.insert(job);
                cache.waiting.entry(job).or_default().push(entity);
            } else if let Some(proxy) = proxy.filter(|p| meshes.contains(p.handle.id())) {
                install(&mut commands, entity, &mut state, &mut mesh, job.1, proxy);
                state.previous = want;
                continue;
            }
            if state.active.is_some() {
                if matches!(cache.mode, Mode::Adaptive | Mode::Auto)
                    && cache.waiting.contains_key(&job)
                {
                    // A zoom can move thousands of instances between two proxies
                    // at once. Show L0 during the wait without migrating entities
                    // to another table and back just to drop the picking handle.
                    if mesh.0.id() != id {
                        mesh.0 = state.original.clone();
                        state.active = Some((Level::Full, id));
                        commands.entity(entity).insert(facts.bounds);
                    }
                } else {
                    restore(&mut commands, entity, &mut state, &mut mesh);
                }
            }
            if state.previous != want {
                state.previous = want;
            }
        }
        cache.band = ortho.then_some(band);
        if removed {
            cache.keys.retain(|id, _| retained.contains(id));
            cache.bounds.retain(|id, _| retained.contains(id));
            cache.facts.retain(|id, _| retained.contains(id));
            cache.requested.retain(|id, _| retained.contains(id));
            cache.loading.retain(|id| retained.contains(id));
            cache.failed.retain(|id| retained.contains(id));
            cache.ready.retain(|(id, _), _| retained.contains(id));
        }
    } else {
        let mut pending = std::mem::take(&mut cache.pending_upload);
        pending.retain(|job| {
            let Some(Some(proxy)) = cache.ready.get(job) else {
                return false;
            };
            if prepared(proxy.handle.id()) {
                completed.push(*job);
                false
            } else {
                true
            }
        });
        cache.pending_upload = pending;
        for id in arrived {
            let job = (id, Level::One);
            if cache.waiting.contains_key(&job) {
                cache.upstream(id, &meshes);
                if cache.ready.contains_key(&job) {
                    completed.push(job);
                }
            }
        }
    }
    cache.fill(&assets);
    if let Some(job) = cache.generate.pop_front() {
        #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
        super::cpu_probe::mark("proxyStart");
        let generated = meshes
            .get(job.0)
            .and_then(|mesh| levels::generate(mesh, job.1));
        #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
        super::cpu_probe::mark("proxyEnd");
        if !generated.is_some_and(|copy| cache.accept(job, meshes.add(copy), &meshes)) {
            cache.ready.insert(job, None);
        }
        // Failed jobs must also release temporary L0 overrides on a still view.
        completed.push(job);
    }
    // 相机静止时只处理本帧有副本到达的实体。
    for job in &completed {
        // 收到渲染世界的网格上传回执后再切换 Mesh3d。
        if cache
            .ready
            .get(job)
            .and_then(Option::as_ref)
            .is_some_and(|proxy| !prepared(proxy.handle.id()))
        {
            cache.pending_upload.insert(*job);
            continue;
        }
        let waiting = cache.waiting.remove(job).unwrap_or_default();
        let proxy = cache.ready.get(job).and_then(Option::as_ref);
        for entity in waiting {
            if let Ok((_, mut state, mut mesh, _, visible, _)) = models.get_mut(entity)
                && visible.get()
                && state.original.id() == job.0
                && state.previous == Some(job.1)
            {
                if state.active == Some((Level::Full, job.0))
                    && (proxy.is_none() || mesh.0.id() != job.0)
                {
                    restore(&mut commands, entity, &mut state, &mut mesh);
                } else if let Some(proxy) = proxy {
                    install(&mut commands, entity, &mut state, &mut mesh, job.1, proxy);
                }
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    if (rescan || !completed.is_empty()) && options.as_ref().is_some_and(|o| o.diagnostics) {
        report(&mut models, &meshes);
    }
}

#[cfg(target_arch = "wasm32")]
fn report(models: &mut Models, meshes: &Assets<Mesh>) {
    let mut counts = [0u32; 3];
    let mut displayed = 0u64;
    let mut original = 0u64;
    for (_, state, mesh, _, visible, _) in models.iter() {
        if !visible.get() {
            continue;
        }
        let (Some(fine), Some(current)) = (meshes.get(&state.original), meshes.get(mesh.0.id()))
        else {
            continue;
        };
        let level = state.active.map_or(Level::Full, |(level, _)| level);
        counts[level as usize] += 1;
        displayed += triangle_count(current);
        original += triangle_count(fine);
    }
    // 保持前三项的既有顺序，第四项为当前显示与原网格的三角形总数之比。
    let stats = js_sys::Array::from_iter(
        counts
            .into_iter()
            .map(|n| wasm_bindgen::JsValue::from_f64(n as f64)),
    );
    stats.push(&wasm_bindgen::JsValue::from_f64(
        displayed as f64 / original.max(1) as f64,
    ));
    let _ = js_sys::Reflect::set(&js_sys::global(), &"__plantLod".into(), &stats);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_follows_current_visible_instances_and_look() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, first, fine, _) = scene();
        app.world_mut().resource_mut::<DisplayMeshes>().mode = Mode::Adaptive;
        app.world_mut().resource_mut::<View3d>().look.mode = plant_ui::LookMode::E3d;
        let bounds = *app.world().get::<Aabb>(first).unwrap();
        let spawn = |app: &mut App| {
            app.world_mut()
                .spawn((
                    Mesh3d(fine.clone()),
                    DisplayMesh::new(fine.clone()),
                    GlobalTransform::from_translation(Vec3::new(0., 0., -100.)),
                    InheritedVisibility::VISIBLE,
                    bounds,
                ))
                .id()
        };
        let others: Vec<_> = (1..ADAPTIVE_ENTER - 1).map(|_| spawn(&mut app)).collect();
        app.update();
        assert_eq!(shown(&app, first), fine.id());
        let last = spawn(&mut app);
        app.update();
        let proxy = shown(&app, first);
        assert_ne!(proxy, fine.id());
        app.world_mut()
            .entity_mut(last)
            .insert(InheritedVisibility::HIDDEN);
        app.update();
        assert_eq!(shown(&app, first), proxy);
        // Starting an incremental batch in the same scene preserves the exit band.
        app.world_mut()
            .resource_mut::<View3d>()
            .load_tracker
            .start_progress();
        app.update();
        assert_eq!(shown(&app, first), proxy, "an append must not restart LOD");

        app.world_mut().resource_mut::<View3d>().stop_scene_load();
        app.update();
        assert_eq!(
            shown(&app, first),
            proxy,
            "cancelling a batch keeps the scene"
        );

        // Replacing the scene while inside the hysteresis band starts at full detail.
        app.world_mut()
            .resource_mut::<View3d>()
            .load_tracker
            .replace_scene();
        app.update();
        assert_eq!(shown(&app, first), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(first).is_none());
        app.world_mut().resource_mut::<View3d>().look.mode = plant_ui::LookMode::Pbr;
        app.world_mut()
            .entity_mut(last)
            .insert(InheritedVisibility::VISIBLE);
        app.update();
        assert_eq!(shown(&app, first), fine.id());
        assert!(!app.world().resource::<DisplayMeshes>().busy());
        app.world_mut().resource_mut::<View3d>().look.mode = plant_ui::LookMode::E3d;
        app.update();
        assert_ne!(shown(&app, first), fine.id());
        app.world_mut().resource_mut::<View3d>().set_measuring(true);
        app.update();
        assert_eq!(shown(&app, first), fine.id());
        app.world_mut()
            .resource_mut::<View3d>()
            .set_measuring(false);
        app.update();
        assert_ne!(shown(&app, first), fine.id());
        let excess = ADAPTIVE_ENTER - ADAPTIVE_STAY;
        for &entity in &others[..excess] {
            app.world_mut()
                .entity_mut(entity)
                .insert(InheritedVisibility::HIDDEN);
        }
        app.update();
        assert_ne!(shown(&app, first), fine.id());
        app.world_mut().despawn(last);
        app.update();
        assert_eq!(shown(&app, first), fine.id());
        assert!(!app.world().resource::<DisplayMeshes>().busy());
        assert!(app.world().get::<NoAutoAabb>(first).is_none());
    }

    #[test]
    fn hysteresis_and_bad_values() {
        let mut coarse = false;
        let levels = [60., 48., 47., 49., 55., 56.].map(|px| {
            coarse = level(coarse, px);
            coarse
        });
        assert_eq!(levels, [false, false, true, true, true, false]);
        assert!(!level(true, 55.2));
        assert!(!level(true, f32::NAN));
        assert!(!level(true, -1.));
        assert!(!valid_key("../missing"));
    }

    #[test]
    fn orthographic_pan_does_not_swap_back_to_exact_mesh() {
        let aabb = Aabb::from_min_max(-Vec3::splat(0.1), Vec3::splat(0.1));
        let ortho = bevy::math::proj::orthographic(-1., 1., -1., 1., 0.01, 100.);
        let at = |x| GlobalTransform::from_translation(Vec3::new(x, 0., -2.));
        let on = projected(ortho, 800., &at(0.), &aabb);
        assert!(on.is_some());
        assert_eq!(on, projected(ortho, 800., &at(1_000.), &aabb));
    }

    #[test]
    fn orthographic_is_depth_independent_and_perspective_scales_by_depth() {
        let aabb = Aabb::from_min_max(-Vec3::splat(0.1), Vec3::splat(0.1));
        let at = |z| GlobalTransform::from_translation(Vec3::new(0., 0., z));
        let ortho = bevy::math::proj::orthographic(-1., 1., -1., 1., 0.01, 100.);
        let camera = bevy::math::proj::perspective(1., 1., 0.01, 100.);
        let measure = |m, z| projected(m, 800., &at(z), &aabb);
        assert_eq!(measure(ortho, -2.), measure(ortho, -20.));
        assert!(measure(camera, -2.).unwrap() > measure(camera, -20.).unwrap() * 9.);
        assert_eq!(measure(camera, -0.05), None);
        assert_eq!(measure(camera, 3.), None);
    }

    fn scene() -> (App, Entity, Handle<Mesh>, Handle<Mesh>) {
        use bevy::asset::{AssetApp, AssetPlugin};
        let mut app = App::new();
        let mut view = crate::blank_view();
        view.size = UVec2::splat(800);
        view.pixels_per_point = 1.;
        view.look.mesh_lod = true;
        view.clip_from_world = bevy::math::proj::perspective(1., 1., 0.01, 1000.);
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .insert_resource(view)
            .init_resource::<RoomClip>()
            .init_resource::<HolePreview>()
            .init_resource::<DisplayMeshes>()
            .add_systems(Update, restore_before_edits)
            .add_systems(PostUpdate, select);
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let detailed = Sphere::new(1.).mesh().uv(32, 24);
        let bounds = detailed.get_aabb().unwrap();
        let fine = meshes.add(detailed);
        let coarse = meshes.add(Cuboid::new(0.2, 0.2, 0.2));
        let mut cache = app.world_mut().resource_mut::<DisplayMeshes>();
        #[cfg(not(target_arch = "wasm32"))]
        {
            cache.directory = mesh_source::mesh_dir();
        }
        cache.mode = Mode::Scene;
        cache.requested.insert(fine.id(), coarse.clone());
        let entity = app
            .world_mut()
            .spawn((
                Mesh3d(fine.clone()),
                DisplayMesh::new(fine.clone()),
                GlobalTransform::from_translation(Vec3::new(0., 0., -100.)),
                InheritedVisibility::VISIBLE,
                ViewVisibility::default(),
                bounds,
            ))
            .id();
        (app, entity, fine, coarse)
    }

    #[test]
    fn switches_instances_independently_and_raycast_uses_original_surface() {
        use bevy::ecs::system::SystemState;
        use bevy::picking::mesh_picking::ray_cast::{
            MeshRayCast, MeshRayCastSettings, RayCastVisibility,
        };
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, far, fine, coarse) = scene();
        let bounds = *app.world().get::<Aabb>(far).unwrap();
        let near = app
            .world_mut()
            .spawn((
                Mesh3d(fine.clone()),
                DisplayMesh::new(fine.clone()),
                GlobalTransform::from_translation(Vec3::new(0., 0., -3.)),
                InheritedVisibility::VISIBLE,
                ViewVisibility::default(),
                bounds,
            ))
            .id();
        app.update();
        let handle = |app: &App, e| app.world().get::<Mesh3d>(e).unwrap().0.id();
        assert_eq!(handle(&app, far), coarse.id());
        assert_eq!(handle(&app, near), fine.id());
        assert!(app.world().get::<NoAutoAabb>(far).is_some());
        assert_eq!(
            app.world().get::<SimplifiedMesh>(far).unwrap().0.id(),
            fine.id()
        );
        let mut casts = SystemState::<MeshRayCast>::new(app.world_mut());
        let mut ray = casts.get_mut(app.world_mut()).unwrap();
        // x=0.6 的射线在粗网格包围盒外，仍须命中原球体。
        let filter = |entity| entity == far;
        let hits = ray.cast_ray(
            Ray3d::new(Vec3::new(0.6, 0., 0.), Dir3::NEG_Z),
            &MeshRayCastSettings::default()
                .with_visibility(RayCastVisibility::Visible)
                .with_filter(&filter),
        );
        assert_eq!(hits.len(), 1);
        assert!((hits[0].1.distance - 99.2).abs() < 0.05);
        app.world_mut()
            .entity_mut(far)
            .insert(GlobalTransform::from_translation(Vec3::new(0., 0., -3.)));
        app.update();
        assert_eq!(handle(&app, far), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(far).is_none());
        assert!(app.world().get::<NoAutoAabb>(far).is_none());
        app.world_mut()
            .entity_mut(near)
            .insert(GlobalTransform::from_translation(Vec3::new(0., 0., -100.)));
        app.update();
        assert_eq!(handle(&app, near), coarse.id());
        app.world_mut().resource_mut::<View3d>().look.mesh_lod = false;
        app.update();
        assert_eq!(handle(&app, near), fine.id());
        assert!(app.world().resource::<DisplayMeshes>().requested.is_empty());
    }

    #[test]
    fn changing_room_or_opening_preview_restores_exact_mesh_before_the_operation() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, coarse) = scene();
        app.update();
        assert_eq!(
            app.world().get::<Mesh3d>(entity).unwrap().0.id(),
            coarse.id()
        );
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(true);
        app.world_mut().run_schedule(Update);
        assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        app.world_mut()
            .resource_mut::<View3d>()
            .room_clip_ops
            .clear();
        app.update();
        assert_eq!(
            app.world().get::<Mesh3d>(entity).unwrap().0.id(),
            coarse.id()
        );
        app.world_mut()
            .resource_mut::<View3d>()
            .virtual_hole_op(plant_ui::virtual_hole::VirtualHoleOp::Clear);
        app.world_mut().run_schedule(Update);
        assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), fine.id());
        let replacement = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::default());
        app.world_mut()
            .entity_mut(entity)
            .insert(Mesh3d(replacement.clone()));
        app.update();
        assert_eq!(
            app.world().get::<Mesh3d>(entity).unwrap().0.id(),
            replacement.id()
        );
    }

    #[test]
    fn unloading_and_hiding_prevent_late_installs() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, _) = scene();
        app.world_mut()
            .entity_mut(entity)
            .insert(InheritedVisibility::HIDDEN);
        app.update();
        assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), fine.id());
        app.world_mut().despawn(entity);
        app.update();
        assert!(app.world().resource::<DisplayMeshes>().requested.is_empty());
    }

    fn shown(app: &App, entity: Entity) -> AssetId<Mesh> {
        app.world().get::<Mesh3d>(entity).unwrap().0.id()
    }

    #[test]
    fn auto_uses_logical_pixels_reuses_upstream_and_restores_selected_owners() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, coarse) = scene();
        app.world_mut().resource_mut::<DisplayMeshes>().mode = Mode::Auto;
        app.world_mut().resource_mut::<View3d>().look.mesh_lod = false;
        let owner = plant_ui::RefU64(77);
        app.world_mut().entity_mut(entity).insert(crate::ModelMesh {
            refno: plant_ui::RefU64(12),
            owner,
            colour: [255; 4],
            line: false,
            room_shell: false,
        });
        // 远处球体约 25 个逻辑像素，首次选 L2。
        app.update();
        let two = shown(&app, entity);
        assert_ne!(two, fine.id());
        assert_ne!(two, coarse.id());
        assert_eq!(
            app.world().get::<SimplifiedMesh>(entity).unwrap().0.id(),
            fine.id()
        );
        assert!(app.world().get::<NoAutoAabb>(entity).is_some());
        // 距离 16 时约 159 个物理像素，缩放两倍后为 79 个逻辑像素，复用 L1。
        app.world_mut().resource_mut::<View3d>().pixels_per_point = 2.;
        app.world_mut()
            .entity_mut(entity)
            .insert(GlobalTransform::from_translation(Vec3::new(0., 0., -16.)));
        app.update();
        assert_eq!(shown(&app, entity), coarse.id());
        app.world_mut()
            .resource_mut::<View3d>()
            .selected
            .insert(owner);
        app.update();
        assert_eq!(shown(&app, entity), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        assert!(app.world().get::<NoAutoAabb>(entity).is_none());
        app.world_mut().resource_mut::<View3d>().selected.clear();
        app.update();
        assert_eq!(shown(&app, entity), coarse.id());
        app.world_mut()
            .resource_mut::<View3d>()
            .load_tracker
            .measuring = true;
        app.update();
        assert_eq!(shown(&app, entity), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
    }

    #[test]
    fn forced_levels_share_proxies_and_reset_when_source_changes() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, far, fine, _) = scene();
        let bounds = *app.world().get::<Aabb>(far).unwrap();
        let near = app
            .world_mut()
            .spawn((
                Mesh3d(fine.clone()),
                DisplayMesh::new(fine.clone()),
                GlobalTransform::from_translation(Vec3::new(0., 0., -4.)),
                InheritedVisibility::VISIBLE,
                bounds,
            ))
            .id();
        app.world_mut().resource_mut::<DisplayMeshes>().mode = Mode::Fixed(Level::Two);
        app.update();
        let proxy = shown(&app, far);
        assert_ne!(proxy, fine.id());
        assert_eq!(shown(&app, near), proxy);
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&fine)
            .unwrap() = Mesh::from(Cuboid::default());
        // Bevy 从 Assets 在 PostUpdate 发送消息，下一帧之前须消除过期副本。
        app.update();
        app.update();
        for entity in [far, near] {
            assert_eq!(shown(&app, entity), fine.id());
            assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
            assert!(app.world().get::<NoAutoAabb>(entity).is_none());
        }
    }

    #[test]
    fn local_generation_is_bounded_and_pending_instances_keep_the_original() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, first, fine, _) = scene();
        let second_mesh = Sphere::new(1.).mesh().uv(32, 20);
        let bounds = second_mesh.get_aabb().unwrap();
        let second_fine = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(second_mesh);
        let second = app
            .world_mut()
            .spawn((
                Mesh3d(second_fine.clone()),
                DisplayMesh::new(second_fine.clone()),
                GlobalTransform::from_translation(Vec3::new(0., 0., -4.)),
                InheritedVisibility::VISIBLE,
                bounds,
            ))
            .id();
        let mut cache = app.world_mut().resource_mut::<DisplayMeshes>();
        cache.mode = Mode::Fixed(Level::One);
        cache.requested.clear();
        app.update();
        let pending = [
            shown(&app, first) == fine.id(),
            shown(&app, second) == second_fine.id(),
        ];
        assert_ne!(pending[0], pending[1]);
        app.update();
        assert_ne!(shown(&app, first), fine.id());
        assert_ne!(shown(&app, second), second_fine.id());
        app.world_mut().resource_mut::<DisplayMeshes>().mode = Mode::Fixed(Level::Full);
        app.update();
        assert_eq!(shown(&app, first), fine.id());
        assert_eq!(shown(&app, second), second_fine.id());
    }

    #[test]
    fn missing_normals_keep_the_original_without_picking_overrides() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, _) = scene();
        app.world_mut().resource_mut::<DisplayMeshes>().mode = Mode::Fixed(Level::Two);
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&fine)
            .unwrap()
            .remove_attribute(Mesh::ATTRIBUTE_NORMAL);
        app.update();
        app.update();
        assert_eq!(shown(&app, entity), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        assert!(app.world().get::<NoAutoAabb>(entity).is_none());
    }

    #[test]
    fn an_edit_that_replaces_an_active_proxy_keeps_ownership() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, _, coarse) = scene();
        app.update();
        assert_eq!(shown(&app, entity), coarse.id());
        let replacement = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::default());
        app.world_mut()
            .entity_mut(entity)
            .insert(Mesh3d(replacement.clone()));
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(true);
        app.world_mut().run_schedule(Update);
        assert_eq!(shown(&app, entity), replacement.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        assert!(app.world().get::<NoAutoAabb>(entity).is_none());
    }

    #[test]
    fn coarse_geometry_is_not_used_until_its_upload_is_acknowledged() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, coarse) = scene();
        app.init_resource::<crate::scene_upload::Uploads>();
        app.update();
        assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        app.world_mut()
            .resource_mut::<crate::scene_upload::Uploads>()
            .prepared
            .insert(coarse.id());
        app.update();
        assert_eq!(
            app.world().get::<Mesh3d>(entity).unwrap().0.id(),
            coarse.id()
        );
        assert_eq!(
            app.world().get::<SimplifiedMesh>(entity).unwrap().0.id(),
            fine.id()
        );
    }

    #[test]
    fn removing_a_proxy_cancels_its_upload_and_restores_the_original() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        for uploaded in [false, true] {
            let (mut app, entity, fine, coarse) = scene();
            app.init_resource::<crate::scene_upload::Uploads>();
            if uploaded {
                app.world_mut()
                    .resource_mut::<crate::scene_upload::Uploads>()
                    .prepared
                    .insert(coarse.id());
            }
            app.update();
            assert_eq!(
                shown(&app, entity),
                if uploaded { coarse.id() } else { fine.id() }
            );
            assert_eq!(app.world().resource::<DisplayMeshes>().busy(), !uploaded);
            app.world_mut()
                .resource_mut::<Assets<Mesh>>()
                .remove(coarse.id());
            app.update();
            app.update();
            assert!(!app.world().resource::<DisplayMeshes>().busy());
            assert_eq!(shown(&app, entity), fine.id());
            assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
            assert!(app.world().get::<NoAutoAabb>(entity).is_none());
        }
    }

    #[test]
    fn modified_proxy_waits_for_a_new_upload_and_refreshes_bounds() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, coarse) = scene();
        app.init_resource::<crate::scene_upload::Uploads>();
        app.world_mut()
            .resource_mut::<crate::scene_upload::Uploads>()
            .prepared
            .insert(coarse.id());
        app.update();
        assert_eq!(shown(&app, entity), coarse.id());
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&coarse)
            .unwrap() = Mesh::from(Cuboid::new(8., 1., 1.));
        app.world_mut()
            .resource_mut::<crate::scene_upload::Uploads>()
            .prepared
            .remove(&coarse.id());
        app.update();
        app.update();
        assert_eq!(shown(&app, entity), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        app.world_mut()
            .resource_mut::<crate::scene_upload::Uploads>()
            .prepared
            .insert(coarse.id());
        app.update();
        assert_eq!(shown(&app, entity), coarse.id());
        assert_eq!(app.world().get::<Aabb>(entity).unwrap().half_extents.x, 4.);
        assert_eq!(
            app.world().get::<SimplifiedMesh>(entity).unwrap().0.id(),
            fine.id()
        );
    }

    #[test]
    fn pending_scene_proxy_does_not_acquire_hysteresis_before_install() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, coarse) = scene();
        app.init_resource::<crate::scene_upload::Uploads>();
        let radius = app
            .world()
            .get::<Aabb>(entity)
            .unwrap()
            .half_extents
            .length();
        let zoom = |app: &mut App, pixels: f32| {
            let r = 800. * radius / pixels;
            app.world_mut().resource_mut::<View3d>().clip_from_world =
                bevy::math::proj::orthographic(-r, r, -r, r, 0.01, 1000.);
            app.update();
        };
        zoom(&mut app, 47.);
        assert!(app.world().resource::<DisplayMeshes>().busy());
        zoom(&mut app, 52.);
        assert!(!app.world().resource::<DisplayMeshes>().busy());
        app.world_mut()
            .resource_mut::<crate::scene_upload::Uploads>()
            .prepared
            .insert(coarse.id());
        app.update();
        assert_eq!(shown(&app, entity), fine.id());
        zoom(&mut app, 47.);
        assert_eq!(shown(&app, entity), coarse.id());
        zoom(&mut app, 52.);
        assert_eq!(shown(&app, entity), coarse.id());
        zoom(&mut app, 56.);
        assert_eq!(shown(&app, entity), fine.id());
    }

    #[test]
    fn replacing_an_active_source_waits_for_the_new_local_proxy() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, _) = scene();
        app.world_mut().resource_mut::<DisplayMeshes>().mode = Mode::Fixed(Level::Two);
        app.update();
        let old = shown(&app, entity);
        assert_ne!(old, fine.id());
        app.init_resource::<crate::scene_upload::Uploads>();
        app.world_mut()
            .resource_mut::<crate::scene_upload::Uploads>()
            .prepared
            .insert(old);
        *app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&fine)
            .unwrap() = Sphere::new(2.).mesh().uv(32, 24);
        app.update();
        app.update();
        assert_eq!(shown(&app, entity), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        assert!(app.world().resource::<DisplayMeshes>().busy());
    }

    #[test]
    fn scale_range_only_skips_zoom_that_keeps_every_instance_in_its_current_level() {
        for mode in [Mode::Scene, Mode::Auto, Mode::Fixed(Level::Two)] {
            for pixels in [8., 23., 29., 30., 31., 46., 80., 120., 131., 400.] {
                let previous = mode.choose(pixels, None);
                let mut band = ZoomBand::default();
                band.include(mode, previous, pixels, 2., true);
                for step in 1..=800 {
                    let scale = step as f32 / 100.;
                    if band.contains(scale) {
                        assert_eq!(mode.choose(pixels * scale / 2., Some(previous)), previous);
                    }
                }
            }
        }
        let mut band = ZoomBand::default();
        band.include(Mode::Auto, Level::Full, 120., 1., true);
        band.include(Mode::Auto, Level::Two, 30., 1., true);
        assert!(band.contains(1.));
        assert!(!band.contains(0.8));
        assert!(!band.contains(1.2));
    }

    #[test]
    fn same_size_copy_cannot_replace_the_original() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        let (mut app, entity, fine, _) = scene();
        app.world_mut()
            .resource_mut::<DisplayMeshes>()
            .requested
            .insert(fine.id(), fine.clone());
        app.update();
        assert!(
            app.world()
                .resource::<DisplayMeshes>()
                .failed
                .contains(&fine.id())
        );
        assert_eq!(app.world().get::<Mesh3d>(entity).unwrap().0.id(), fine.id());
    }
}

/// An optional preview may arrive before its precise source. It never participates
/// in completion, editing or picking.
#[derive(Component)]
pub(super) struct Preview(pub Handle<Mesh>);

pub(super) fn preview(
    mut commands: Commands,
    uploads: Option<Res<super::scene_upload::Uploads>>,
    view: Res<View3d>,
    clip: Res<RoomClip>,
    holes: Res<HolePreview>,
    assets: Res<AssetServer>,
    meshes: Res<Assets<Mesh>>,
    mut cache: ResMut<DisplayMeshes>,
    mut query: Query<(
        Entity,
        &Preview,
        &super::ModelMesh,
        &mut DisplayMesh,
        &mut Mesh3d,
    )>,
) {
    let exact =
        !allow_preview(Some(&cache), &view) || exact_required(&view, Some(&clip), Some(&holes));
    for (entity, preview, model, mut display, mut mesh) in &mut query {
        let source = display.original.id();
        if exact
            || selected(&view, model.refno, model.owner)
            || meshes.contains(source)
            || matches!(assets.get_load_state(source), Some(LoadState::Failed(_)))
            || matches!(
                assets.get_load_state(preview.0.id()),
                Some(LoadState::Failed(_))
            )
        {
            cache.preview_changed = true;
            // 复用先到的 lod1-v1 句柄，避免原网格就绪后重新请求。
            if !exact && meshes.contains(source) && meshes.contains(preview.0.id()) {
                cache
                    .requested
                    .entry(source)
                    .or_insert_with(|| preview.0.clone());
            }
            if mesh.0.id() == preview.0.id() {
                restore(&mut commands, entity, &mut display, &mut mesh);
            }
            commands.entity(entity).remove::<Preview>();
        } else if mesh.0.id() == preview.0.id()
            && (!meshes.contains(preview.0.id())
                || uploads
                    .as_deref()
                    .is_some_and(|u| !u.prepared(preview.0.id())))
        {
            restore(&mut commands, entity, &mut display, &mut mesh);
        } else if mesh.0.id() == source
            && meshes.contains(preview.0.id())
            && uploads
                .as_deref()
                .is_none_or(|u| u.prepared(preview.0.id()))
        {
            mesh.0 = preview.0.clone();
            display.active = Some((Level::One, preview.0.id()));
            display.previous = None;
            commands
                .entity(entity)
                .insert(SimplifiedMesh(display.original.clone()));
        }
    }
}

#[cfg(test)]
mod interaction_tests;
