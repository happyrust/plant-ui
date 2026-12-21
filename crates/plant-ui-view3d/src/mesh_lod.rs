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

/// 实例只保留原网格和当前档位。粗网格按内容键共用。
#[derive(Component)]
pub(super) struct DisplayMesh {
    original: Handle<Mesh>,
    coarse: bool,
}

impl DisplayMesh {
    pub(super) fn new(original: Handle<Mesh>) -> Self {
        Self {
            original,
            coarse: false,
        }
    }
}

#[derive(Resource, Default)]
pub(super) struct DisplayMeshes {
    requested: HashMap<AssetId<Mesh>, Handle<Mesh>>,
    failed: HashSet<AssetId<Mesh>>,
    queue: VecDeque<AssetId<Mesh>>,
    // 仅记录当前视图等待该副本的实体，单键到达时不必重扫整座厂。
    waiting: HashMap<AssetId<Mesh>, Vec<Entity>>,
    bounds: HashMap<AssetId<Mesh>, Aabb>,
    keys: HashMap<AssetId<Mesh>, String>,
    loading: HashSet<AssetId<Mesh>>,
    last: Option<(Mat4, f32)>,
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
    mesh.0 = state.original.clone();
    state.coarse = false;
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
    if cache.last.is_none() || (view.room_clip_ops.is_empty() && view.virtual_hole_ops.is_empty()) {
        return;
    }
    for (entity, mut state, mut mesh) in &mut models {
        if state.coarse {
            restore(&mut commands, entity, &mut state, &mut mesh);
        }
    }
    cache.last = None;
}

fn valid_key(key: &str) -> bool {
    (1..=128).contains(&key.len()) && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

impl DisplayMeshes {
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
                self.waiting.remove(key);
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
}

fn install(
    commands: &mut Commands,
    entity: Entity,
    state: &mut DisplayMesh,
    mesh: &mut Mesh3d,
    bounds: Aabb,
    cache: &mut DisplayMeshes,
    meshes: &Assets<Mesh>,
) {
    let id = state.original.id();
    if state.coarse || mesh.0.id() != id || cache.failed.contains(&id) {
        return;
    }
    let Some(handle) = cache.requested.get(&id) else {
        return;
    };
    let Some(coarse) = meshes.get(handle) else {
        return;
    };
    let union = if let Some(existing) = cache.bounds.get(&id) {
        *existing
    } else {
        let Some(fine) = meshes.get(id) else {
            return;
        };
        if triangle_count(coarse) == 0 || triangle_count(coarse) >= triangle_count(fine) {
            cache.failed.insert(id);
            return;
        }
        let Some(other) = coarse.get_aabb() else {
            cache.failed.insert(id);
            return;
        };
        let union = Aabb::from_min_max(
            bounds.min().min(other.min()).into(),
            bounds.max().max(other.max()).into(),
        );
        cache.bounds.insert(id, union);
        union
    };
    // Bevy 先用 AABB 粗筛，随后优先取 SimplifiedMesh 作为射线用几何。
    commands
        .entity(entity)
        .insert((SimplifiedMesh(state.original.clone()), NoAutoAabb, union));
    mesh.0 = handle.clone();
    state.coarse = true;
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
    meshes: Res<Assets<Mesh>>,
    changes: Query<(), (With<DisplayMesh>, Changes)>,
    mut removed: RemovedComponents<DisplayMesh>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    owners: Query<&super::ModelMesh>,
    mut models: Models,
) {
    let removed = removed.read().count() > 0;
    let mut source_changed = false;
    for event in events.read() {
        if let AssetEvent::Modified { id } = event {
            cache.bounds.remove(id);
            source_changed = true;
        }
    }
    let enabled = view.look.mesh_lod
        && !view.load_tracker.measuring
        && !clip.needs_exact_meshes()
        && !holes.needs_exact_meshes();
    #[cfg(not(target_arch = "wasm32"))]
    let changed_source = enabled && cache.directory != mesh_source::mesh_dir();
    #[cfg(target_arch = "wasm32")]
    let changed_source = false;
    if !enabled || changed_source {
        if cache.last.is_some() {
            for (entity, mut state, mut mesh, ..) in &mut models {
                if state.coarse {
                    restore(&mut commands, entity, &mut state, &mut mesh);
                }
            }
        }
        if cache.last.is_some() || !cache.requested.is_empty() || changed_source {
            *cache = DisplayMeshes::default();
        }
        if !enabled {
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
    if cache.last == Some(frame)
        && cache.selection == view.selected
        && !removed
        && !source_changed
        && changes.is_empty()
    {
        for key in arrived {
            for entity in cache.waiting.remove(&key).unwrap_or_default() {
                if let Ok((_, mut state, mut mesh, _, visible, Some(bounds))) =
                    models.get_mut(entity)
                    && visible.get()
                    && state.original.id() == key
                {
                    install(
                        &mut commands,
                        entity,
                        &mut state,
                        &mut mesh,
                        *bounds,
                        &mut cache,
                        &meshes,
                    );
                }
            }
        }
        cache.fill(&assets);
        return;
    }
    cache.last = Some(frame);
    cache.selection.clone_from(&view.selected);
    let mut retained = HashSet::new();
    cache.queue.clear();
    cache.waiting.clear();
    for (entity, mut state, mut mesh, transform, visible, aabb) in &mut models {
        let id = state.original.id();
        if removed {
            retained.insert(id);
        }
        if !state.coarse && mesh.0.id() != id {
            continue;
        }
        let Some(fine) = meshes.get(id) else {
            continue;
        };
        if triangle_count(fine) < MIN_TRIANGLES {
            continue;
        }
        let Some(bounds) = aabb else {
            continue;
        };
        let selected = owners.get(entity).is_ok_and(|model| {
            view.selected.contains(&model.refno) || view.selected.contains(&model.owner)
        });
        let want = !selected
            && visible.get()
            && projected(frame.0, frame.1, transform, bounds)
                .is_some_and(|px| level(state.coarse, px));
        if !want {
            if state.coarse {
                restore(&mut commands, entity, &mut state, &mut mesh);
            }
            continue;
        }
        if state.coarse || cache.failed.contains(&id) {
            continue;
        }
        if cache.loading.contains(&id) || !cache.requested.contains_key(&id) {
            if let std::collections::hash_map::Entry::Vacant(entry) = cache.keys.entry(id) {
                let Some(key) = state
                    .original
                    .path()
                    .and_then(|path| path.path().file_stem())
                    .and_then(|name| name.to_str())
                    .filter(|key| valid_key(key))
                else {
                    continue;
                };
                entry.insert(key.to_owned());
            }
            let first = !cache.waiting.contains_key(&id);
            cache.waiting.entry(id).or_default().push(entity);
            if first && !cache.loading.contains(&id) {
                cache.queue.push_back(id);
            }
            continue;
        }
        install(
            &mut commands,
            entity,
            &mut state,
            &mut mesh,
            *bounds,
            &mut cache,
            &meshes,
        );
    }
    if removed {
        cache.keys.retain(|id, _| retained.contains(id));
        cache.bounds.retain(|id, _| retained.contains(id));
        cache.requested.retain(|id, _| retained.contains(id));
        cache.loading.retain(|id| retained.contains(id));
        cache.failed.retain(|id| retained.contains(id));
    }
    cache.fill(&assets);
}

#[cfg(test)]
mod tests {
    use super::*;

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
    view: Res<View3d>,
    clip: Res<RoomClip>,
    holes: Res<HolePreview>,
    assets: Res<AssetServer>,
    meshes: Res<Assets<Mesh>>,
    mut query: Query<(
        Entity,
        &Preview,
        &super::ModelMesh,
        &mut DisplayMesh,
        &mut Mesh3d,
    )>,
) {
    let exact = view.load_tracker.measuring
        || !view.look.mesh_lod
        || !view.room_clip_ops.is_empty()
        || !view.virtual_hole_ops.is_empty()
        || clip.needs_exact_meshes()
        || holes.needs_exact_meshes();
    for (entity, preview, model, mut display, mut mesh) in &mut query {
        let source = display.original.id();
        if exact
            || view.selected.contains(&model.refno)
            || view.selected.contains(&model.owner)
            || meshes.contains(source)
            || matches!(assets.get_load_state(source), Some(LoadState::Failed(_)))
            || matches!(
                assets.get_load_state(preview.0.id()),
                Some(LoadState::Failed(_))
            )
        {
            if mesh.0.id() == preview.0.id() {
                restore(&mut commands, entity, &mut display, &mut mesh);
            }
            commands.entity(entity).remove::<Preview>();
        } else if mesh.0.id() == source && meshes.contains(preview.0.id()) {
            mesh.0 = preview.0.clone();
            display.coarse = true;
            commands
                .entity(entity)
                .insert(SimplifiedMesh(display.original.clone()));
        }
    }
}
