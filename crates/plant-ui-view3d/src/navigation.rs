//! 缓存已收敛的大场景。更新模型或执行精确操作前归还全部原件。
mod hits;
use super::*;
use bevy::camera::primitives::Aabb;
use bevy::ecs::entity::EntityHashSet;
use bevy::ecs::entity_disabling::Disabled;
pub(super) use hits::Originals;
use scene_blocks::{ProjectionTest, Sphere};

pub(super) const MIN_OBJECTS: usize = 32_768;
const MIN_MOTION_OBJECTS: usize = 8192;

fn warrants_motion_cache(objects: usize, triangles: u64) -> bool {
    objects >= MIN_OBJECTS || (objects >= MIN_MOTION_OBJECTS && triangles >= 750_000)
}
const BATCH_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    #[default]
    Live,
    Still,
    Moving,
    Restoring,
}

fn advances_camera(cmd: &ViewCommand) -> bool {
    matches!(
        cmd,
        ViewCommand::Camera(
            CameraGesture::Begin { .. } | CameraGesture::Drag(_) | CameraGesture::Zoom { .. }
        )
    )
}

fn navigation_enabled(web: bool, cull: Option<&str>, requested: bool, max: Option<&str>) -> bool {
    requested
        && web
        && matches!(cull, None | Some("auto"))
        && max.is_none_or(|v| v.parse::<u8>().is_ok_and(|x| x >= 3))
}

#[derive(Resource, Default)]
pub(super) struct Navigation {
    pub(super) picks: hits::PickIndex,
    parked: Vec<Entity>,
    batches: Vec<Entity>,
    replaced: EntityHashSet,
    phase: Phase,
    force_redraw: bool,
    camera_scale: f32,
    look: Option<ViewportLook>,
    selection_appearance: plant_ui::settings::SelectionAppearance,
    rendered_after: Option<u64>,
    background: Option<(Color, Color)>,
    pixels_per_point: f32,
    full: Vec<Entity>,
    totals: (usize, u64),
    last_drawn: (usize, u64),
    hover: Option<(Option<[f32; 2]>, Instant)>,
    awaiting: Vec<Entity>,
    batch_sources: usize,
    drawn: (usize, u64),
    sources: HashSet<AssetId<Mesh>>,
    appearances: HashSet<AssetId<SglLookMaterial>>,
    live: bevy::ecs::entity::EntityHashMap<LiveSource>,
    quiet: u8,
    gpu_instances: Arc<std::sync::atomic::AtomicBool>,
}

impl Navigation {
    pub(super) fn redraw(&self) -> bool {
        self.force_redraw
    }
    pub(super) fn update_stats(&self, scene: &mut plant_ui::viewport_stats::SceneStats) {
        if !self.active() {
            return;
        }
        scene.instances = self.totals.0 as u64;
        scene.triangles = self.totals.1;
        scene.meshes = self.sources.len() as u64;
        let drawn = self.moving_drawn().unwrap_or(self.last_drawn);
        scene.instances_drawn = drawn.0 as u64;
        scene.triangles_drawn = drawn.1;
    }
    pub(super) fn still(&self) -> bool {
        self.phase == Phase::Still
    }
    pub(super) fn moving_drawn(&self) -> Option<(usize, u64)> {
        (self.phase == Phase::Moving).then_some(self.drawn)
    }

    pub(super) fn full(&self) -> Option<(usize, u64)> {
        (!self.full.is_empty() && matches!(self.phase, Phase::Restoring | Phase::Still))
            .then_some(self.last_drawn)
    }
    pub(super) fn active(&self) -> bool {
        self.phase != Phase::Live
    }
}

pub(super) fn configured() -> bool {
    navigation_enabled(
        cfg!(target_arch = "wasm32"),
        scene_hints::value("scene_cull").as_deref(),
        scene_hints::enabled("scene_navigation", true)
            && scene_dtx::enabled()
            && scene_hints::value("lod").is_none(),
        scene_hints::value("scene_quality_max").as_deref(),
    )
}

pub(super) fn install(app: &mut App) {
    if !configured() {
        return;
    }
    let nav = Navigation::default();
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        let gpu = nav.gpu_instances.clone();
        render.add_systems(
            bevy::render::RenderStartup,
            move |instances: Option<Res<bevy::pbr::RenderMeshInstances>>| {
                gpu.store(
                    matches!(
                        instances.as_deref(),
                        Some(bevy::pbr::RenderMeshInstances::GpuBuilding(_))
                    ),
                    Ordering::Release,
                );
            },
        );
    }
    app.insert_resource(nav)
        .add_systems(Update, resume.before(load_models))
        .add_systems(Last, park)
        .add_systems(
            PostUpdate,
            draw_batches
                .after(scene_batches::filter_draws)
                .before(motion_quality::finish)
                .before(scene_load::observe_visible)
                .before(stats::collect_view_stats),
        );
}

fn ready(view: &View3d) -> bool {
    view.drag_downgrade
        && !view.has_pending_scene()
        && view.failed_meshes.is_empty()
        && view.retrying_meshes.is_empty()
        && view.pending_resize.is_none()
        && view.room_clip_ops.is_empty()
        && view.virtual_hole_ops.is_empty()
        && view.model_line_ops.is_empty()
        && !view.load_tracker.measuring
        && view.xray.is_empty()
        && view.clearance_targets.is_empty()
        && !view.is_isolated()
        && !view.material_dirty
        && !view.selection_dirty
        && view.load_tracker.discard.is_empty()
}

#[derive(PartialEq)]
struct LiveSource {
    transform: Transform,
    visibility: Visibility,
    mesh: Option<AssetId<Mesh>>,
    model: Option<(RefU64, RefU64, [u8; 4], bool, bool)>,
    target: Option<(RefU64, Arc<str>)>,
}

type LiveComponents<'a> = (
    Entity,
    &'a Transform,
    &'a Visibility,
    Option<&'a Mesh3d>,
    Option<&'a ModelMesh>,
    Option<&'a ModelPickTarget>,
);

impl LiveSource {
    fn read((_, transform, visibility, mesh, model, target): LiveComponents<'_>) -> Self {
        Self {
            transform: *transform,
            visibility: *visibility,
            mesh: mesh.map(|m| m.0.id()),
            model: model.map(|m| (m.refno, m.owner, m.colour, m.line, m.room_shell)),
            target: target.map(|t| (t.refno, t.noun.clone())),
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct SourceChanges<'w, 's> {
    edited: Query<
        'w,
        's,
        LiveComponents<'static>,
        (
            Or<(With<ModelMesh>, With<ModelRoot>, With<SceneRoot>)>,
            Or<(
                Changed<Visibility>,
                Changed<Transform>,
                Changed<Mesh3d>,
                Changed<ModelMesh>,
                Changed<ModelPickTarget>,
            )>,
        ),
    >,
    removed: RemovedComponents<'w, 's, ModelMesh>,
    roots: RemovedComponents<'w, 's, ModelRoot>,
    pages: RemovedComponents<'w, 's, scene_dtx::Page>,
}

impl SourceChanges<'_, '_> {
    fn changed(&mut self, nav: &Navigation) -> bool {
        let changed = (nav.active()
            && self
                .edited
                .iter()
                .any(|row| nav.live.get(&row.0) != Some(&LiveSource::read(row))))
            || !self.removed.is_empty()
            || !self.roots.is_empty()
            || !self.pages.is_empty();
        self.removed.clear();
        self.roots.clear();
        self.pages.clear();
        changed
    }
}

fn resume(
    mut nav: ResMut<Navigation>,
    mut view: ResMut<View3d>,
    orbit: Res<OrbitCamera>,
    originals: Originals,
    cameras: Query<(&Camera, &GlobalTransform), With<ViewCamera>>,
    meshes: Res<Assets<Mesh>>,
    mut commands: Commands,
    (mut events, mut materials): (
        MessageReader<AssetEvent<Mesh>>,
        MessageReader<AssetEvent<SglLookMaterial>>,
    ),
    mut changes: SourceChanges,
    gate: Res<render_gate::ViewportRenderGate>,
    sync: Option<Res<ViewportResizeSync>>,
    pending: Option<Res<render_gate::PipelinesPending>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    clip: Option<Res<room_clip::RoomClip>>,
    holes: Option<Res<virtual_hole::HolePreview>>,
) {
    let source_changed = changes.changed(&nav);
    let changed = events.read().any(|event| match event {
        AssetEvent::Modified { id } | AssetEvent::Removed { id } => nav.sources.contains(id),
        _ => false,
    });
    let material_changed = materials.read().any(|evt| match evt {
        AssetEvent::Modified { id } | AssetEvent::Removed { id } => nav.appearances.contains(id),
        _ => false,
    });
    materials.clear();
    nav.force_redraw = false;
    events.clear();
    if !nav.active() {
        return;
    }
    let now = Instant::now();
    // A CPU-backed restore unpacks the entire scene. Allow a short gap
    // between drag inputs, without renewing the deadline on stationary frames.
    if nav.full.is_empty()
        && let Some(until) = view.interacting_until
    {
        match view.commands.iter().rev().find_map(|cmd| match cmd {
            ViewCommand::Camera(gesture) => Some(gesture),
            _ => None,
        }) {
            Some(CameraGesture::Drag(_)) => {
                view.interacting_until = Some(until + Duration::from_millis(500));
            }
            Some(CameraGesture::End) => {
                view.interacting_until = Some(until.min(now + INTERACTION_QUALITY_HOLD));
            }
            _ => {}
        }
    }
    let moving = view.commands.iter().any(advances_camera)
        || (!windows.single().is_ok_and(|w| !w.focused)
            && (view.interacting_until.is_some_and(|end| end > now) || orbit.anim.is_some()));
    let view_hover_was_set = view.hovered.is_some();
    view.commands.retain(|cmd| {
        let ViewCommand::Hover(uv) = cmd else {
            return true;
        };
        if uv.is_none() && !view_hover_was_set {
            nav.hover = None;
        } else if nav.hover.is_none_or(|(previous, _)| previous != *uv) {
            nav.hover = Some((*uv, now));
        }
        false
    });
    if moving {
        nav.hover = None;
        if view_hover_was_set {
            view.commands.push_back(ViewCommand::Preview(None));
        }
    } else if let Some((uv, since)) = nav.hover
        && !view
            .commands
            .iter()
            .any(|cmd| !matches!(cmd, ViewCommand::Camera(CameraGesture::End)))
        && now.saturating_duration_since(since) >= Duration::from_millis(280)
    {
        nav.hover = None;
        if let Ok((camera, transform)) = cameras.single() {
            let hit = uv.and_then(|uv| {
                originals
                    .hit(&nav.picks, camera, transform, uv, &meshes)
                    .map(|v| v.0)
            });
            if hit != view.hovered {
                view.commands.push_back(ViewCommand::Preview(hit));
            }
        } else {
            view.commands.push_back(ViewCommand::Hover(uv));
        }
    }
    let refresh = view.commands.iter().any(|cmd| match cmd {
        ViewCommand::Camera(_) => false,
        ViewCommand::Hover(None) | ViewCommand::Preview(None) => view.hovered.is_some() && !moving,
        ViewCommand::Preview(target) => *target != view.hovered,
        _ => true,
    });
    let scale = view_scale(&view);
    let zoomed =
        !scale.is_finite() || scale > nav.camera_scale * 1.8 || scale < nav.camera_scale * 0.55;
    if gate.enabled
        && ready(&view)
        && !changed
        && !material_changed
        && !source_changed
        && !refresh
        && nav.look == Some(view.look)
        && nav.selection_appearance == view.selection_appearance
        && !mesh_lod::exact_required(&view, clip.as_deref(), holes.as_deref())
        && nav.pixels_per_point == view.pixels_per_point
        && nav.background == view.theme_background
        && (moving || nav.phase != Phase::Moving || (!nav.full.is_empty() && !zoomed))
    {
        if moving {
            if nav.phase != Phase::Moving && view.load_tracker.timing {
                trace("moving", nav.parked.len(), true);
            }
            nav.phase = Phase::Moving;
            nav.rendered_after = None;
        } else if nav.phase == Phase::Moving {
            nav.phase = Phase::Restoring;
            if view.load_tracker.timing {
                trace("full", nav.full.len(), false);
            }
        } else if nav.phase == Phase::Restoring
            && nav
                .rendered_after
                .is_some_and(|at| sync.as_ref().is_some_and(|s| s.rendered_frames() > at))
            && !pending.as_ref().is_some_and(|p| p.get())
        {
            nav.phase = Phase::Still;
            if view.load_tracker.timing {
                trace("full-submitted", nav.full.len(), false);
            }
        }
        return;
    }
    if view.load_tracker.timing {
        emit(format!(
            r#"[plant-navigation] {{"event":"invalidate","geometry":{},"appearance":{},"source":{},"command":{},"ready":{},"zoom":{},"moving":{},"full":{}}}"#,
            changed,
            material_changed,
            source_changed,
            refresh,
            ready(&view),
            zoomed,
            moving,
            nav.full.len()
        ));
    }
    for entity in nav.batches.drain(..) {
        commands.entity(entity).try_despawn();
    }
    let entities = std::mem::take(&mut nav.parked);
    nav.phase = Phase::Live;
    nav.awaiting.clear();
    nav.batch_sources = 0;
    nav.rendered_after = None;
    nav.hover = None;
    nav.sources.clear();
    nav.appearances.clear();
    nav.live.clear();
    nav.picks = default();
    nav.full.clear();
    nav.force_redraw = true;
    nav.quiet = 0;
    if view.load_tracker.timing {
        trace("resume", entities.len(), moving);
    }
    commands.queue(move |world: &mut World| {
        for id in entities {
            if let Ok(mut entity) = world.get_entity_mut(id) {
                entity.remove::<Disabled>();
            }
        }
    });
}

fn trace(event: &str, count: usize, moving: bool) {
    let line =
        format!(r#"[plant-navigation] {{"event":"{event}","entities":{count},"moving":{moving}}}"#);
    emit(line);
}
fn emit(line: String) {
    #[cfg(target_arch = "wasm32")]
    web_sys::console::info_1(&line.into());
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{line}");
}

type Parts<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static ModelPickTarget,
        &'static ModelMesh,
        &'static GlobalTransform,
        Option<&'static Aabb>,
        Has<RenderLayers>,
        &'static Mesh3d,
        Option<&'static MeshMaterial3d<SglLookMaterial>>,
        &'static InheritedVisibility,
    ),
>;

fn park(
    mut nav: ResMut<Navigation>,
    view: Res<View3d>,
    cameras: Query<(&Camera, &bevy::camera::visibility::VisibleEntities), With<ViewCamera>>,
    parts: Parts,
    mut meshes: ResMut<Assets<Mesh>>,
    (roots, batch_meshes, uploads): (
        Query<(Entity, &Children), With<ModelRoot>>,
        Query<(&Mesh3d, &scene_batches::PresentationBatch), With<MotionBatch>>,
        Option<Res<scene_upload::Uploads>>,
    ),
    scene: Query<Entity, With<SceneRoot>>,
    active_sources: Query<
        LiveComponents<'static>,
        Or<(With<ModelMesh>, With<ModelRoot>, With<SceneRoot>)>,
    >,
    pages: Query<(Entity, &scene_dtx::Page)>,
    cache: Option<Res<scene_dtx::Cache>>,
    gate: Res<render_gate::ViewportRenderGate>,
    (pending, sync): (Res<render_gate::PipelinesPending>, Res<ViewportResizeSync>),
    materials: Res<Assets<SglLookMaterial>>,
    (clip, holes, lod): (
        Res<room_clip::RoomClip>,
        Res<virtual_hole::HolePreview>,
        Res<mesh_lod::DisplayMeshes>,
    ),
    mut commands: Commands,
) {
    if nav.active() {
        if !nav.awaiting.is_empty()
            && let Some(uploads) = uploads
            && nav.awaiting.iter().all(|&id| {
                batch_meshes
                    .get(id)
                    .is_ok_and(|(mesh, _)| uploads.prepared(mesh.0.id()))
            })
        {
            let mut packed = Vec::with_capacity(nav.batch_sources);
            for id in nav.awaiting.drain(..) {
                if let Ok((_, batch)) = batch_meshes.get(id) {
                    packed.extend(batch.sources.iter().map(|&(entity, _)| entity));
                }
            }
            if view.load_tracker.timing {
                trace("batched", packed.len(), false);
            }
            nav.parked.extend_from_slice(&packed);
            commands.insert_batch(
                packed
                    .into_iter()
                    .map(|id| (id, Disabled))
                    .collect::<Vec<_>>(),
            );
        }
        if nav.phase == Phase::Restoring
            && view.image_scale == view.render_scale
            && view.prepared_resize.is_none()
            && !view.interacting()
            && !pending.get()
            && cameras.single().is_ok_and(|(c, _)| c.is_active)
        {
            nav.rendered_after = Some(sync.rendered_frames());
        }
        return;
    }
    if !gate.enabled
        || !ready(&view)
        || pending.get()
        || view.prepared_resize.is_some()
        || view.interacting()
        || view.hover_dirty
        || !view.commands.is_empty()
        || view.image_scale != view.render_scale
        || parts.iter().len() < MIN_MOTION_OBJECTS
        || !cameras.single().is_ok_and(|(camera, _)| !camera.is_active)
        || mesh_lod::exact_required(&view, Some(&clip), Some(&holes))
        || mesh_lod::owns_display(Some(&lod), &view)
        || cache.as_ref().is_some_and(|c| !c.settled())
    {
        nav.quiet = 0;
        return;
    }
    nav.quiet = nav.quiet.saturating_add(1);
    if nav.quiet != 2 {
        return;
    }
    let Ok((_, visible)) = cameras.single() else {
        return;
    };
    let list = visible.get(std::any::TypeId::of::<Mesh3d>());
    let mut full = Vec::with_capacity(list.len());
    let mut covered = EntityHashSet::with_capacity(parts.iter().len());
    let mut drawn = (0usize, 0u64);

    for &entity in list {
        if let Ok((_, page)) = pages.get(entity) {
            full.push(entity);
            for id in page.visible_sources() {
                if !covered.insert(id) || !parts.contains(id) {
                    return;
                }
            }
        } else if parts.contains(entity) {
            if !covered.insert(entity) {
                return;
            }
            full.push(entity);
        }
    }
    nav.full.clear();
    let mut visible_count = 0;
    let mut moving_count = 0;
    let mut moving_triangles = 0u64;
    let mut sizes = [0usize; 9];
    nav.last_drawn = (0, 0);
    nav.totals = (0, 0);
    nav.camera_scale = view_scale(&view);
    nav.look = Some(view.look);
    nav.selection_appearance = view.selection_appearance;
    nav.pixels_per_point = view.pixels_per_point;
    nav.background = view.theme_background;
    let projection = ProjectionTest::adaptive(
        view.clip_from_world,
        view.size.y as f32 / view.pixels_per_point.max(1.),
        (0., 0.),
    );
    let mut hidden = EntityHashSet::with_capacity(parts.iter().len());
    nav.sources.clear();
    nav.appearances.clear();
    let mut major = Vec::new();
    let mut picks = hits::PickIndex::default();
    for (id, pick, model, world, bounds, masked, mesh, material, visible) in &parts {
        let Some(src) = meshes.get(mesh.0.id()) else {
            return;
        };
        let triangles = stats::triangle_count(src);
        nav.totals.0 += 1;
        nav.totals.1 += triangles;
        if covered.contains(&id) {
            if !visible.get() {
                return;
            }
            drawn.0 += 1;
            drawn.1 += triangles;
        }
        let sphere = bounds.and_then(|b| Sphere::from_bounds(b, world));
        if visible.get() {
            visible_count += 1;
            moving_count += 1;
            moving_triangles += triangles;
            if let Some(ball) = sphere {
                picks.insert(id, ball);
            } else if bounds.is_some() {
                return;
            }
        }
        nav.sources.insert(mesh.0.id());
        let Some(mat) = material else { continue };
        if !view
            .hovered
            .is_some_and(|h| h == model.refno || h == model.owner)
        {
            nav.appearances.insert(mat.0.id());
        }
        if model.line
            || model.colour[3] != 255
            || materials
                .get(&mat.0)
                .is_none_or(|m| m.opacity() != 1. || m.params.flags.z != 0 || m.params.flags.w != 0)
            || masked
            || mesh_lod::selected(&view, model.refno, model.owner)
            || view
                .hovered
                .is_some_and(|h| h == model.refno || h == model.owner)
        {
            continue;
        }
        let Some(size) = sphere.and_then(|s| projection.diameter(s)) else {
            continue;
        };
        if !visible.get() || size < cutoff(&pick.noun) {
            hidden.insert(id);
            if visible.get() {
                moving_count -= 1;
                moving_triangles -= triangles;
            }
        } else {
            let band = size_band(size, &pick.noun);
            sizes[band] += 1;
            major.push((
                id,
                *world,
                mesh.0.id(),
                mat.0.clone(),
                src.count_vertices(),
                band,
                triangles,
            ));
        }
    }
    let cpu_built = !nav.gpu_instances.load(Ordering::Acquire);
    let band = if cpu_built && visible_count >= 100_000 {
        density_band(&sizes, 350, 600)
    } else {
        density_band(&sizes, 1300, 2300)
    };
    major.retain(|&(entity, _, _, _, _, importance, triangles)| {
        if importance >= band {
            return true;
        }
        hidden.insert(entity);
        moving_count -= 1;
        moving_triangles -= triangles;
        false
    });
    nav.last_drawn = drawn;
    if view.load_tracker.timing {
        emit(format!(
            r#"[plant-navigation] {{"event":"candidate","objects":{},"triangles":{},"min_band":{},"bands":{:?}}}"#,
            moving_count, moving_triangles, band, sizes
        ));
    }
    if moving_count == 0
        || !warrants_motion_cache(nav.totals.0, nav.totals.1)
        || drawn.0 == 0
        || hidden.len() < parts.iter().len() / 2
        || moving_count > 20_000
    {
        return;
    }
    if drawn.0 == visible_count && nav.gpu_instances.load(Ordering::Acquire) {
        nav.full = full;
    }
    let mut groups = HashMap::<Handle<SglLookMaterial>, scene_batches::Geometry>::new();
    let mut packed = Vec::new();
    let mut budget = BATCH_BYTES;
    major.sort_unstable_by_key(|p| (std::cmp::Reverse(p.5), p.0));
    for (id, world, mesh, material, vertices, _, _) in major {
        let Some(src) = meshes.get(mesh) else {
            continue;
        };
        let cost = vertices.saturating_mul(32).saturating_add(
            src.indices()
                .map_or(vertices, |i| i.len())
                .saturating_mul(4),
        );
        if cost > budget {
            continue;
        }
        let group = groups.entry(material.clone()).or_default();
        if group.len() + vertices > 65535 && group.len() > 0 {
            packed.push((material, std::mem::take(group)));
        }
        if group.add_major(id, src, &world) {
            budget -= cost;
        }
    }
    packed.extend(groups.into_iter().filter(|(_, g)| g.len() > 0));
    for (material, mut group) in packed {
        let sources = std::mem::take(&mut group.spans);
        if sources.len() < 2 {
            continue;
        }
        nav.batch_sources += sources.len();
        let mesh = meshes.add(group.finish());
        let entity = commands
            .spawn((
                MotionBatch,
                scene_batches::PresentationBatch { sources },
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::IDENTITY,
                Visibility::Visible,
                NotShadowCaster,
                NotShadowReceiver,
            ))
            .id();
        nav.batches.push(entity);
        nav.awaiting.push(entity);
    }
    let mut parked = Vec::with_capacity(hidden.len() * 2 + pages.iter().len() + nav.batch_sources);
    for (root, children) in &roots {
        if children.iter().all(|child| hidden.contains(&child)) {
            parked.push(root);
        }
    }
    parked.extend(scene.iter());
    parked.extend(hidden);
    parked.extend(pages.iter().map(|(id, _)| id));
    if view.load_tracker.timing {
        trace("park", parked.len(), false);
        let msg = format!(
            r#"[plant-navigation] {{"event":"coverage","source":{},"visible":{},"covered":{},"moving":{},"batches":{},"batch_bytes":{},"full":{}}}"#,
            nav.totals.0,
            visible_count,
            drawn.0,
            moving_count,
            nav.batches.len(),
            BATCH_BYTES - budget,
            nav.full.len()
        );
        emit(msg);
    }
    nav.live.clear();
    let asleep: EntityHashSet = parked.iter().copied().collect();
    nav.live.extend(
        active_sources
            .iter()
            .filter(|row| !asleep.contains(&row.0))
            .map(|row| (row.0, LiveSource::read(row))),
    );
    nav.phase = Phase::Still;
    nav.parked = parked;
    nav.picks = picks;
    commands.insert_batch(
        nav.parked
            .iter()
            .map(|&id| (id, Disabled))
            .collect::<Vec<_>>(),
    );
}

fn view_scale(view: &View3d) -> f32 {
    let clip = view.clip_from_world;
    let center = view
        .scene_aabb
        .map_or(Vec3::ZERO, |(lo, hi)| (lo + hi) * 0.5);
    clip.row(1).truncate().length() / (clip * center.extend(1.)).w.max(0.0001)
}

fn size_band(diameter: f32, noun: &str) -> usize {
    let ratio = diameter / cutoff(noun);
    [1.25, 1.5, 2., 2.5, 3., 4., 6., 8.].partition_point(|&threshold| ratio >= threshold)
}

fn density_band(counts: &[usize; 9], floor: usize, target: usize) -> usize {
    let mut retained = 0;
    for (band, &count) in counts.iter().enumerate().rev() {
        if retained >= floor && retained + count > target {
            return band + 1;
        }
        retained += count;
    }
    0
}

fn cutoff(noun: &str) -> f32 {
    match noun {
        "EQUI" | "WALL" | "FLOOR" | "ROOF" | "STRU" | "PIPE" | "BRAN" => 4.,
        "TUBI" | "FTUB" | "SCTN" | "GENSEC" | "PANE" | "GWALL" | "STWALL" => 8.,
        _ => 14.,
    }
}

#[derive(Component)]
pub(super) struct MotionBatch;
pub(super) fn draw_batches(
    mut nav: ResMut<Navigation>,
    uploads: Option<Res<scene_upload::Uploads>>,
    mut cameras: Query<(&Camera, &mut bevy::camera::visibility::VisibleEntities), With<ViewCamera>>,
    batches: Query<(&scene_batches::PresentationBatch, &Mesh3d), With<MotionBatch>>,
    originals: Query<&Mesh3d, With<ModelMesh>>,
    assets: Res<Assets<Mesh>>,
    models: Query<
        (),
        (
            bevy::ecs::query::Allow<Disabled>,
            Or<(With<ModelMesh>, With<scene_dtx::Page>)>,
        ),
    >,
) {
    if !nav.active() || nav.still() {
        return;
    }
    for (camera, mut visible) in &mut cameras {
        if !camera.is_active {
            continue;
        }
        let list = visible.get_mut(std::any::TypeId::of::<Mesh3d>());
        if nav.phase == Phase::Restoring {
            list.retain(|e| !batches.contains(*e) && !models.contains(*e));
            list.extend_from_slice(&nav.full);
            list.sort_unstable();
            debug_assert_eq!(
                list.iter().copied().collect::<EntityHashSet>().len(),
                list.len()
            );
            continue;
        }
        nav.replaced.clear();
        let mut drawn = (0usize, 0u64);
        let waiting = !nav.awaiting.is_empty() || nav.batch_sources == 0;
        list.retain(|id| {
            if let Ok((batch, mesh)) = batches.get(*id) {
                if !uploads.as_ref().is_some_and(|u| u.prepared(mesh.0.id())) {
                    return false;
                }
                drawn.0 += batch.sources.len();
                drawn.1 += batch.sources.last().map_or(0, |(_, count)| *count as u64);
                if waiting {
                    nav.replaced.extend(batch.sources.iter().map(|s| s.0));
                }
            }
            true
        });
        list.retain(|id| {
            if waiting && nav.replaced.contains(id) {
                return false;
            }
            if let Ok(mesh) = originals.get(*id) {
                drawn.0 += 1;
                drawn.1 += assets.get(mesh.0.id()).map_or(0, stats::triangle_count);
            }
            true
        });
        nav.drawn = drawn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetEvent, AssetPlugin};
    use bevy::camera::visibility::VisibleEntities;
    use bevy::mesh::MeshPlugin;
    use std::any::TypeId;

    fn app() -> App {
        let mut app = App::new();
        let mut view = blank_view();
        view.drag_downgrade = true;
        view.look.mesh_lod = false;
        view.size = UVec2::new(900, 600);
        view.clip_from_world = Mat4::IDENTITY;
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), MeshPlugin))
            .insert_resource(view)
            .init_resource::<Navigation>()
            .init_resource::<OrbitCamera>()
            .init_resource::<render_gate::ViewportRenderGate>()
            .init_resource::<scene_upload::Uploads>()
            .add_message::<AssetEvent<SglLookMaterial>>()
            .add_systems(Update, resume)
            .add_systems(PostUpdate, draw_batches);
        app
    }

    fn prepare(app: &mut App) -> (Entity, Entity, Entity) {
        let original = app
            .world_mut()
            .spawn((
                ModelMesh {
                    edges: true,
                    refno: RefU64(7),
                    owner: RefU64(19),
                    line: false,
                    room_shell: false,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [255; 4],
                },
                Mesh3d::default(),
            ))
            .id();
        let detail = app
            .world_mut()
            .spawn((
                ModelMesh {
                    edges: true,
                    refno: RefU64(11),
                    owner: RefU64(13),
                    line: false,
                    room_shell: false,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [255; 4],
                },
                Disabled,
            ))
            .id();
        let page = app
            .world_mut()
            .spawn((
                ModelMesh {
                    edges: true,
                    refno: RefU64(12),
                    owner: RefU64(13),
                    line: false,
                    room_shell: false,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [255; 4],
                },
                Disabled,
            ))
            .id();
        let batch = app
            .world_mut()
            .spawn((
                MotionBatch,
                scene_batches::PresentationBatch {
                    sources: vec![(original, 12)],
                },
                Mesh3d::default(),
            ))
            .id();
        let mut visible = VisibleEntities::default();
        visible
            .get_mut(TypeId::of::<Mesh3d>())
            .extend([original, batch]);
        let camera = app
            .world_mut()
            .spawn((Camera::default(), ViewCamera, visible))
            .id();
        app.update();
        let view = app.world().resource::<View3d>();
        let look = view.look;
        let ppp = view.pixels_per_point;
        let selection_appearance = view.selection_appearance;
        let scale = view_scale(view);
        let mut nav = app.world_mut().resource_mut::<Navigation>();
        nav.phase = Phase::Still;
        nav.parked = vec![detail, page];
        nav.batches.push(batch);
        nav.full.push(page);
        nav.look = Some(look);
        nav.selection_appearance = selection_appearance;
        nav.pixels_per_point = ppp;
        nav.camera_scale = scale;
        nav.totals = (2, 36);
        nav.last_drawn = (2, 36);
        (camera, original, detail)
    }
    fn list(app: &App, camera: Entity) -> &[Entity] {
        app.world()
            .get::<VisibleEntities>(camera)
            .unwrap()
            .get(TypeId::of::<Mesh3d>())
    }

    #[test]
    fn exact_redraw_uses_one_representation_per_original() {
        let mut app = app();
        let (camera, original, detail) = prepare(&mut app);
        let page = app.world().resource::<Navigation>().full[0];
        let batch = app.world().resource::<Navigation>().batches[0];
        app.world_mut()
            .resource_mut::<View3d>()
            .camera(CameraGesture::Drag([2., 0.]));
        app.update();
        assert_eq!(list(&app, camera), [original]);
        app.world_mut()
            .resource_mut::<scene_upload::Uploads>()
            .prepared
            .insert(Handle::<Mesh>::default().id());
        app.world_mut()
            .get_mut::<VisibleEntities>(camera)
            .unwrap()
            .get_mut(TypeId::of::<Mesh3d>())
            .push(batch);
        app.update();
        assert_eq!(list(&app, camera), [batch]);
        let mut v = app.world_mut().resource_mut::<View3d>();
        v.commands.clear();
        v.interacting_until = None;
        app.world_mut()
            .get_mut::<VisibleEntities>(camera)
            .unwrap()
            .get_mut(TypeId::of::<Mesh3d>())
            .push(original);
        app.update();
        assert_eq!(list(&app, camera), [page]);
        assert!(app.world().get::<Disabled>(detail).is_some());
        let mut stats = plant_ui::viewport_stats::SceneStats::default();
        app.world()
            .resource::<Navigation>()
            .update_stats(&mut stats);
        assert_eq!(
            (
                stats.instances,
                stats.instances_drawn,
                stats.triangles_drawn
            ),
            (2, 2, 36)
        );
    }
    #[test]
    fn exact_actions_release_models_before_consumers() {
        for event in 0..6 {
            let mut app = app();
            let (_, _, detail) = prepare(&mut app);
            let mut view = app.world_mut().resource_mut::<View3d>();
            match event {
                0 => view.set_measuring(true),
                1 => view.model(ModelAction::HideAll),
                2 => view.set_selection(vec![RefU64(11)], Some(RefU64(11))),
                3 => view.resize([1100, 800]),
                4 => view.load(Vec::new()),
                _ => view.pick([0.5, 0.5]),
            }
            app.update();
            assert!(app.world().get::<Disabled>(detail).is_none(), "{event}");
            assert!(!app.world().resource::<Navigation>().active());
            assert!(app.world().resource::<Navigation>().redraw());
            let mut q = app.world_mut().query::<&MotionBatch>();
            assert_eq!(q.iter(app.world()).count(), 0);
        }
    }
    #[test]
    fn restoration_waits_for_render_graph_and_restarts_on_input() {
        let mut app = app();
        app.init_resource::<ViewportResizeSync>()
            .init_resource::<render_gate::PipelinesPending>();
        prepare(&mut app);
        {
            let mut nav = app.world_mut().resource_mut::<Navigation>();
            nav.phase = Phase::Restoring;
            nav.rendered_after = Some(0);
        }
        app.update();
        assert!(!app.world().resource::<Navigation>().still());
        app.world()
            .resource::<ViewportResizeSync>()
            .acknowledge_rendered();
        app.world()
            .resource::<render_gate::PipelinesPending>()
            .set(true);
        app.update();
        assert!(!app.world().resource::<Navigation>().still());
        app.world()
            .resource::<render_gate::PipelinesPending>()
            .set(false);
        app.update();
        assert!(app.world().resource::<Navigation>().still());
        app.world_mut()
            .resource_mut::<View3d>()
            .camera(CameraGesture::Drag([3., 1.]));
        app.update();
        let nav = app.world().resource::<Navigation>();
        assert_eq!(nav.phase, Phase::Moving);
        assert_eq!(nav.rendered_after, None);
    }

    #[test]
    fn cached_drag_can_resume_after_a_short_pause_and_still_restore() {
        for lost_focus in [false, true] {
            let mut app = app();
            let (_, _, detail) = prepare(&mut app);
            app.world_mut().resource_mut::<Navigation>().full.clear();
            app.world_mut().resource_mut::<OrbitCamera>().motion = Some(CameraMotion::Orbit);
            app.world_mut()
                .resource_mut::<View3d>()
                .camera(CameraGesture::Drag([2., 0.]));
            app.update();
            {
                let mut view = app.world_mut().resource_mut::<View3d>();
                view.commands.clear();
                let until = view.interacting_until.unwrap();
                view.interacting_until = Some(until - Duration::from_millis(380));
            }
            app.update();
            assert!(app.world().get::<Disabled>(detail).is_some());
            let deadline = app.world().resource::<View3d>().interacting_until;
            app.update();
            assert_eq!(app.world().resource::<View3d>().interacting_until, deadline);
            if lost_focus {
                app.world_mut().spawn((
                    Window {
                        focused: false,
                        ..default()
                    },
                    bevy::window::PrimaryWindow,
                ));
            } else {
                app.world_mut()
                    .resource_mut::<View3d>()
                    .camera(CameraGesture::End);
                app.update();
                let mut view = app.world_mut().resource_mut::<View3d>();
                assert!(
                    view.interacting_until.unwrap() <= Instant::now() + INTERACTION_QUALITY_HOLD
                );
                view.commands.clear();
                view.interacting_until = Some(Instant::now() - Duration::from_millis(1));
            }
            app.update();
            assert!(app.world().get::<Disabled>(detail).is_none());
            assert!(!app.world().resource::<Navigation>().active());
        }
    }

    #[test]
    fn a_partial_or_cpu_built_list_returns_to_originals_on_release() {
        let mut app = app();
        let (_, _, detail) = prepare(&mut app);
        {
            let mut nav = app.world_mut().resource_mut::<Navigation>();
            nav.phase = Phase::Moving;
            nav.full.clear();
        }
        app.update();
        assert!(!app.world().resource::<Navigation>().active());
        assert!(app.world().get::<Disabled>(detail).is_none());
    }

    #[test]
    fn a_new_scene_does_not_reenable_an_unrelated_disabled_mesh() {
        let mut app = app();
        let (_, _, detail) = prepare(&mut app);
        let other = app.world_mut().spawn(Disabled).id();
        app.world_mut().resource_mut::<View3d>().load(Vec::new());
        app.update();
        assert!(app.world().get::<Disabled>(detail).is_none());
        assert!(app.world().get::<Disabled>(other).is_some());
    }

    #[test]
    fn clearing_hover_immediately_before_drag_never_rebuilds_the_whole_scene() {
        let mut app = app();
        let (_, _, detail) = prepare(&mut app);
        let mut view = app.world_mut().resource_mut::<View3d>();
        view.hovered = Some(RefU64(7));
        view.hover(None);
        app.update();
        assert!(app.world().resource::<Navigation>().still());
        app.world_mut()
            .resource_mut::<View3d>()
            .camera(CameraGesture::Begin {
                motion: CameraMotion::Orbit,
                anchor: [0.5, 0.5],
            });
        app.update();
        assert!(app.world().get::<Disabled>(detail).is_some());
        assert!(
            app.world()
                .resource::<View3d>()
                .commands
                .iter()
                .any(|c| matches!(c, ViewCommand::Preview(None)))
        );
    }

    #[test]
    fn writing_the_same_mesh_does_not_interrupt_drag_but_a_new_transform_does() {
        let mut app = app();
        let (_, original, detail) = prepare(&mut app);
        let transform = Transform::IDENTITY;
        let visibility = Visibility::Visible;
        app.world_mut()
            .entity_mut(original)
            .insert((transform, visibility));
        let mut state = app.world_mut().query::<LiveComponents>();
        let row = state.get(app.world(), original).unwrap();
        let saved = LiveSource::read(row);
        app.world_mut()
            .resource_mut::<Navigation>()
            .live
            .insert(original, saved);
        app.world_mut()
            .resource_mut::<View3d>()
            .camera(CameraGesture::Drag([2., 1.]));
        app.update();
        app.world_mut()
            .entity_mut(original)
            .insert(Mesh3d::default());
        app.update();
        assert!(app.world().get::<Disabled>(detail).is_some());
        app.world_mut()
            .entity_mut(original)
            .insert(Transform::from_xyz(1., 0., 0.));
        app.update();
        assert!(app.world().get::<Disabled>(detail).is_none());
    }

    #[test]
    fn model_retirement_invalidates_saved_draws_even_while_parked() {
        let mut app = app();
        let (_, original, detail) = prepare(&mut app);
        app.world_mut().entity_mut(original).despawn();
        app.update();
        assert!(app.world().get::<Disabled>(detail).is_none());
        assert!(!app.world().resource::<Navigation>().active());
    }

    #[test]
    fn releasing_a_temporary_material_keeps_the_drag_cache() {
        let mut app = app();
        let (_, _, detail) = prepare(&mut app);
        let id = Handle::<SglLookMaterial>::default().id();
        app.world_mut()
            .write_message(AssetEvent::<SglLookMaterial>::Removed { id });
        app.world_mut()
            .resource_mut::<View3d>()
            .camera(CameraGesture::Drag([2., 1.]));
        app.update();
        assert!(app.world().get::<Disabled>(detail).is_some());
        app.world_mut()
            .resource_mut::<Navigation>()
            .appearances
            .insert(id);
        app.world_mut()
            .write_message(AssetEvent::<SglLookMaterial>::Modified { id });
        app.update();
        assert!(app.world().get::<Disabled>(detail).is_none());
    }

    #[test]
    fn density_changes_only_the_lower_bands_and_keeps_whole_ties() {
        let required_band = |sizes| density_band(sizes, 1300, 2300);
        assert_eq!(
            density_band(&[400, 300, 300, 200, 80, 20, 1, 2, 3], 450, 900),
            2
        );
        assert_eq!(required_band(&[100; 9]), 0);
        assert_eq!(required_band(&[3000, 500, 800, 200, 0, 0, 0, 0, 0]), 1);
        assert_eq!(required_band(&[3000, 0, 0, 0, 0, 0, 0, 0, 5000]), 8);
        assert!(size_band(16., "EQUI") > size_band(16., "HNUT"));
        assert!(size_band(60., "PANE") > size_band(20., "PANE"));
    }

    #[test]
    fn medium_scenes_require_a_real_triangle_load() {
        assert!(!warrants_motion_cache(8_191, 3_000_000));
        assert!(!warrants_motion_cache(14_470, 749_999));
        assert!(warrants_motion_cache(10_910, 994_842));
        assert!(warrants_motion_cache(14_470, 2_424_428));
        assert!(warrants_motion_cache(32_768, 16_384));
    }

    #[test]
    fn explicit_switches_and_low_quality_caps_keep_the_requested_path() {
        assert!(navigation_enabled(true, None, true, None));
        assert!(navigation_enabled(true, Some("auto"), true, Some("4")));
        assert!(!navigation_enabled(true, Some("0"), true, None));
        assert!(!navigation_enabled(true, Some("1"), true, None));
        assert!(!navigation_enabled(true, None, true, Some("2")));
        assert!(!navigation_enabled(false, None, true, None));
        assert!(!navigation_enabled(true, None, false, None));
    }
}
