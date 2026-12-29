//! Conservative interaction-only draw reduction. Business visibility stays on ModelRoot.
//! A batch is a presentation proxy, never a pick target or an engineering geometry source.
use super::scene_blocks::{self as blocks, ProjectionTest, Sphere, omit};
use super::*;
use bevy::camera::primitives::Aabb;
use bevy::mesh::{Indices, VertexAttributeValues};
use std::collections::{HashMap, HashSet};

#[derive(Resource, Default)]
pub(super) struct SpatialBatches {
    hidden: HashSet<Entity>,
    index: blocks::Index,
    metrics: blocks::Metrics,
    timed: bool,
    pub(super) redraw: bool,
    proxies: Vec<Entity>,
    originals: HashSet<Entity>,
    replaced: HashSet<Entity>,
    selection: HashSet<RefU64>,
    look: Option<ViewportLook>,
    colour_revision: u64,
    hover: Option<RefU64>,
    active: bool,
    last: Option<Mat4>,
    viewport: Option<(UVec2, f32)>,
}

pub(super) fn protected(noun: &str) -> bool {
    let noun = noun.trim();
    let uppercase = noun
        .bytes()
        .any(|c| c.is_ascii_lowercase())
        .then(|| noun.to_ascii_uppercase());
    let noun = uppercase.as_deref().unwrap_or(noun);
    matches!(
        noun,
        "PIPE"
            | "BRAN"
            | "TUBI"
            | "BEND"
            | "ELBO"
            | "TEES"
            | "TEE"
            | "VALV"
            | "REDU"
            | "FLAN"
            | "OLET"
            | "EQUI"
            | "WALL"
            | "FLOOR"
            | "ROOF"
            | "SCTN"
            | "PANE"
            | "STRU"
            | "HAND"
            | "HANG"
            | "SUPPO"
            | "CWBR"
            | "GENSEC"
            | "TRAY"
            | "HVAC"
            | "FTUB"
            | "CROS"
            | "CAP"
            | "COUP"
            | "WELD"
            | "PCOM"
            | "CTRAY"
            | "SUPP"
            | "HROD"
            | "HELE"
            | "PCLA"
    )
}

#[derive(Default)]
pub(super) struct Geometry {
    pos: Vec<[f32; 3]>,
    norm: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
    indices: Vec<u32>,
    pub(super) spans: Vec<(Entity, usize)>,
}
impl Geometry {
    pub(super) fn len(&self) -> usize {
        self.pos.len()
    }

    fn add(&mut self, entity: Entity, mesh: &Mesh, world: &GlobalTransform) -> bool {
        self.add_bounded(entity, mesh, world, 1536, 16_384)
    }

    pub(super) fn add_major(&mut self, entity: Entity, mesh: &Mesh, world: &GlobalTransform) -> bool {
        self.add_bounded(entity, mesh, world, 65_535, 196_605)
    }

    fn add_bounded(
        &mut self,
        entity: Entity,
        mesh: &Mesh,
        world: &GlobalTransform,
        max_vertices: usize,
        max_indices: usize,
    ) -> bool {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return false;
        }
        let Some(VertexAttributeValues::Float32x3(pos)) =
            mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()
        else {
            return false;
        };
        let Some(VertexAttributeValues::Float32x3(norm)) =
            mesh.try_attribute(Mesh::ATTRIBUTE_NORMAL).ok()
        else {
            return false;
        };
        if pos.len() != norm.len()
            || pos.is_empty()
            || pos.len() > max_vertices
            || self.pos.len() + pos.len() > 65_535
        {
            return false;
        }
        let m = world.affine();
        if !m.is_finite() || m.matrix3.determinant() <= 0. {
            return false;
        }
        let normal = m.matrix3.inverse().transpose();
        if !normal.is_finite()
            || pos
                .iter()
                .chain(norm)
                .any(|v| !Vec3::from_array(*v).is_finite())
        {
            return false;
        }
        let base = self.pos.len() as u32;
        match mesh.try_indices_option() {
            Ok(Some(idx)) => {
                if idx.is_empty()
                    || idx.len() > max_indices
                    || !idx.len().is_multiple_of(3)
                    || idx.iter().any(|v| v >= pos.len())
                {
                    return false;
                }
                self.indices.extend(idx.iter().map(|v| v as u32 + base))
            }
            Ok(None) => {
                if !pos.len().is_multiple_of(3) {
                    return false;
                }
                self.indices.extend(base..base + pos.len() as u32)
            }
            Err(_) => return false,
        }
        self.pos.extend(
            pos.iter()
                .map(|v| world.transform_point(Vec3::from_array(*v)).to_array()),
        );
        self.norm.extend(norm.iter().map(|v| {
            (normal * Vec3::from_array(*v))
                .normalize_or_zero()
                .to_array()
        }));
        if let Ok(VertexAttributeValues::Float32x2(uv)) = mesh.try_attribute(Mesh::ATTRIBUTE_UV_0)
            && uv.len() == pos.len()
        {
            self.uv.extend_from_slice(uv)
        } else {
            self.uv.resize(self.pos.len(), [0., 0.]);
        }
        self.spans.push((entity, self.indices.len() / 3));
        true
    }
    pub(super) fn finish(self) -> Mesh {
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.pos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.norm)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uv)
        .with_inserted_indices(Indices::U32(self.indices))
    }
}

#[derive(Component)]
pub(super) struct PresentationBatch {
    // Exclusive end of each original's triangle range, in index order.
    pub(super) sources: Vec<(Entity, usize)>,
}

type Parts<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static ModelMesh,
        &'static ModelPickTarget,
        &'static GlobalTransform,
        &'static Mesh3d,
        &'static InheritedVisibility,
        Option<&'static Aabb>,
        Option<&'static MeshMaterial3d<SglLookMaterial>>,
        Has<RenderLayers>,
    ),
>;

type UpdatedParts<'w, 's> = Query<
    'w,
    's,
    (),
    (
        With<ModelMesh>,
        Or<(
            Changed<Mesh3d>,
            Changed<GlobalTransform>,
            Changed<InheritedVisibility>,
            Changed<MeshMaterial3d<SglLookMaterial>>,
            Changed<ModelMesh>,
            Changed<Aabb>,
            Changed<RenderLayers>,
            Changed<ModelPickTarget>,
        )>,
    ),
>;

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    mut cache: ResMut<SpatialBatches>,
    parts: Parts,
    mut meshes: ResMut<Assets<Mesh>>,
    clip: Res<room_clip::RoomClip>,
    holes: Res<virtual_hole::HolePreview>,
    mut changed: MessageReader<AssetEvent<Mesh>>,
    updated: UpdatedParts,
    mut removed: RemovedComponents<ModelMesh>,
    mut lost_bounds: RemovedComponents<Aabb>,
    mut lost_layers: RemovedComponents<RenderLayers>,
) {
    if cache.redraw {
        cache.redraw = false;
    }
    let cull = view.load_tracker.interaction_cull;
    let indexed = cull && view.load_tracker.block_cull;
    let batches = view.load_tracker.static_batch;
    if !cull && !batches && !cache.active {
        return;
    }
    let usable = view.interacting()
        && !view.load_tracker.measuring
        && !clip.needs_exact_meshes()
        && !holes.needs_exact_meshes()
        && !view.has_pending_scene()
        && view.xray.is_empty()
        && view.clearance_targets.is_empty()
        && !view.is_isolated();
    if !usable && !cache.active {
        return;
    }
    let timed = view.load_tracker.timing && cull;
    let start = timed.then(Instant::now);
    let mut modified = false;
    for event in changed.read() {
        modified |= matches!(event, AssetEvent::Modified { .. });
    }
    // 代理、辅助图层的边界变化不应使源网格索引失效。
    let retired = !removed.is_empty()
        || lost_bounds.read().any(|id| parts.contains(id))
        || lost_layers.read().any(|id| parts.contains(id));
    removed.clear();
    lost_bounds.clear();
    lost_layers.clear();
    let viewport = (view.size, view.pixels_per_point);
    // 相机运动也会推进 pick_revision。只有源实体、材质或显示条件改变才重建代理。
    let reset = !usable
        || retired
        || !updated.is_empty()
        || cache.viewport != Some(viewport)
        || modified
        || cache.selection != view.selected
        || cache.colour_revision != view.colours.revision
        || cache.look != Some(view.look)
        || cache.hover != view.hovered;
    if reset && cache.active {
        if !usable {
            cache.metrics.finish();
        }
        cache.redraw = true;
        cache.index.clear();
        cache.hidden.clear();
        for e in cache.proxies.drain(..) {
            commands.entity(e).try_despawn();
        }
        cache.originals.clear();
        cache.replaced.clear();
        cache.active = false;
        cache.last = None;
        view.load_tracker.counters.culled = 0;
        view.load_tracker.counters.merged = 0;
        view.load_tracker.counters.batches = 0;
    }
    if !usable || cache.last == Some(view.clip_from_world) {
        return;
    }
    // 只做静态合批时，旋转不改变代理的世界坐标，直接复用上次构建结果。
    if cache.active && !cull {
        return;
    }
    let first = !cache.active;
    cache.active = true;
    cache.redraw |= first;
    cache.timed = timed;
    cache.last = Some(view.clip_from_world);
    cache.viewport = Some(viewport);
    cache.selection.clone_from(&view.selected);
    cache.look = Some(view.look);
    cache.colour_revision=view.colours.revision;
    cache.hover = view.hovered;
    let height = view.size.y as f32 / view.pixels_per_point.max(1.);
    let projection = ProjectionTest::new(view.clip_from_world, height);
    if indexed && !first {
        let work = cache.index.update(projection);
        view.load_tracker.counters.culled = work.hidden;
        cache.metrics.sample(work, false, start);
        return;
    }
    let mut candidates = Vec::new();
    let mut reference = blocks::Work::default();
    let mut groups = HashMap::new();
    let mut staged_bytes = 0usize;
    let mut frequencies = HashMap::<AssetId<Mesh>, usize>::new();
    if batches && first {
        for (_, _, _, _, mesh, ..) in &parts {
            *frequencies.entry(mesh.0.id()).or_default() += 1;
        }
    }
    for (entity, model, target, world, mesh, shown, bounds, material, masked) in &parts {
        if cache.originals.contains(&entity) {
            continue;
        }
        if !shown.get() || model.line || model.room_shell || model.colour[3] != 255 {
            cache.hidden.remove(&entity);
            continue;
        }
        if protected(&target.noun) {
            reference.protected += 1;
            cache.hidden.remove(&entity);
            continue;
        }
        if view.hovered == Some(model.refno) || view.hovered == Some(model.owner) {
            reference.hovered += 1;
            cache.hidden.remove(&entity);
            continue;
        }
        if masked || view.selected.contains(&model.refno) || view.selected.contains(&model.owner) {
            cache.hidden.remove(&entity);
            continue;
        }
        if cull && let Some(sphere) = bounds.and_then(|b| Sphere::from_bounds(b, world)) {
            if indexed {
                candidates.push((entity, sphere));
                // 只有首次构建代理才需要在分组前单独排除过小零件。
                if !batches || omit(true, projection.diameter(sphere)) {
                    continue;
                }
            } else {
                reference.tested += 1;
                if omit(!cache.hidden.contains(&entity), projection.diameter(sphere)) {
                    cache.hidden.insert(entity);
                    continue;
                }
                cache.hidden.remove(&entity);
            }
        } else {
            cache.hidden.remove(&entity);
        }
        // Leave repeated prototypes to Bevy's native instancing path.
        if !first
            || !batches
            || staged_bytes >= 16 * 1024 * 1024
            || frequencies.get(&mesh.0.id()) != Some(&1)
        {
            continue;
        }
        let Some(mat) = material else { continue };
        let cell = (world.translation() / blocks::CELL).floor().as_ivec3();
        let key = (cell, mat.0.id());
        if groups.len() >= 128 && !groups.contains_key(&key) {
            continue;
        }
        let entry = groups
            .entry(key)
            .or_insert_with(|| (mat.0.clone(), Geometry::default()));
        if let Some(source) = meshes.get(&mesh.0) {
            let before = entry.1.pos.len() * 32 + entry.1.indices.len() * 4;
            if entry.1.add(entity, source, world) {
                staged_bytes += entry.1.pos.len() * 32 + entry.1.indices.len() * 4 - before;
            }
        }
    }
    let mut bytes = 0;
    for (_, (mat, geo)) in groups {
        if geo.spans.len() < 4 {
            continue;
        }
        bytes += geo.pos.len() * 32 + geo.indices.len() * 4;
        if bytes > 16 * 1024 * 1024 {
            break;
        }
        let spans = geo.spans.clone();
        cache.originals.extend(spans.iter().map(|(id, _)| *id));
        let handle = meshes.add(geo.finish());
        let proxy = commands
            .spawn((
                PresentationBatch { sources: spans },
                Mesh3d(handle),
                MeshMaterial3d(mat),
                Transform::IDENTITY,
                Visibility::Visible,
                NotShadowCaster,
                NotShadowReceiver,
            ))
            .id();
        cache.proxies.push(proxy);
    }
    view.load_tracker.counters.merged = cache.originals.len();
    view.load_tracker.counters.batches = cache.proxies.len();
    if indexed {
        let cache = &mut *cache;
        cache.index.rebuild(
            candidates
                .into_iter()
                .filter(|(id, _)| !cache.originals.contains(id)),
        );
        cache.index.work.protected = reference.protected;
        cache.index.work.hovered = reference.hovered;
        let work = cache.index.update(projection);
        view.load_tracker.counters.culled = work.hidden;
        cache.metrics.sample(work, first, start);
    } else {
        reference.hidden = cache.hidden.len();
        view.load_tracker.counters.culled = reference.hidden;
        cache.metrics.sample(reference, first, start);
    }
}

/// Filter only the camera draw list. Source Visibility, exact picking and tree
/// receipts are untouched. Suppress originals only once their proxy is visible.
pub(super) fn filter_draws(
    mut cache: ResMut<SpatialBatches>,
    mut cameras: Query<&mut bevy::camera::visibility::VisibleEntities, With<ViewCamera>>,
    batches: Query<(&PresentationBatch, &Mesh3d)>,
    uploads: Option<Res<scene_upload::Uploads>>,
) {
    if !cache.active {
        return;
    }
    let cache = &mut *cache;
    let start = cache.timed.then(Instant::now);
    for mut visible in &mut cameras {
        let list = visible.get_mut(std::any::TypeId::of::<Mesh3d>());
        if cache.proxies.is_empty() {
            if cache.index.work.hidden > 0 {
                list.retain(|id| !cache.index.hidden(id));
            } else if !cache.hidden.is_empty() {
                list.retain(|id| !cache.hidden.contains(id));
            }
            continue;
        }
        cache.replaced.clear();
        // 多个视口的相机名单各自独立。代理未完成上传时只绘制来源，避免重叠和闪空。
        list.retain(|id| {
            if let Ok((proxy, mesh)) = batches.get(*id) {
                if uploads.as_ref().is_some_and(|u| !u.prepared(mesh.0.id())) {
                    return false;
                }
                cache
                    .replaced
                    .extend(proxy.sources.iter().map(|source| source.0));
            }
            true
        });
        if cache.index.work.hidden > 0 || !cache.hidden.is_empty() || !cache.replaced.is_empty() {
            list.retain(|id| {
                !cache.index.hidden(id)
                    && !cache.hidden.contains(id)
                    && !cache.replaced.contains(id)
            });
        }
    }
    if let Some(t) = start {
        cache.metrics.filtering(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_objects_have_hysteresis_and_pipes_are_protected() {
        assert!(omit(true, Some(0.9)));
        assert!(!omit(true, Some(1.1)));
        assert!(omit(false, Some(1.1)));
        assert!(!omit(false, Some(1.5)));
        assert!(!omit(false, None));
        for n in [
            "TUBI", "PIPE", "BRAN", "SCTN", "WALL", "PANE", "EQUI", "weld", " supp ", "FTUB",
        ] {
            assert!(protected(n));
        }
    }
    #[test]
    fn merged_indices_transform_and_keep_source_identity() {
        let mut g = Geometry::default();
        let mut world = World::new();
        let a = world.spawn_empty().id();
        let b = world.spawn_empty().id();
        let mesh = Mesh::from(Cuboid::from_size(Vec3::ONE));
        let tr = GlobalTransform::from_translation(Vec3::new(5., 0., 0.));
        assert!(g.add(a, &mesh, &tr));
        assert!(g.add(b, &mesh, &tr));
        assert_eq!(g.spans, vec![(a, 12), (b, 24)]);
        assert!(g.pos.iter().all(|v| v[0] >= 4.5));
        assert_eq!(g.finish().count_vertices(), 48);
    }

    #[test]
    fn camera_revision_keeps_static_proxy_until_geometry_changes_or_drag_ends() {
        let mut app = App::new();
        let mut view = blank_view();
        view.load_tracker.static_batch = true;
        view.load_tracker.interaction_cull = false;
        view.interacting_until = Some(Instant::now() + Duration::from_secs(5));
        let mut meshes = Assets::<Mesh>::default();
        let mut parts = vec![];
        for i in 0..4 {
            let id = RefU64(100 + i);
            parts.push(
                app.world_mut()
                    .spawn((
                        ModelMesh {
                            edges: true,
                            refno: id,
                            owner: id,
                            engineering: crate::EngineeringRole::Inherit,
                            colour: [255; 4],
                            line: false,
                            room_shell: false,
                        },
                        ModelPickTarget {
                            segment: None,
                            refno: id,
                            noun: Arc::from("BOX"),
                        },
                        Mesh3d(meshes.add(Mesh::from(Cuboid::from_size(Vec3::ONE)))),
                        MeshMaterial3d::<SglLookMaterial>(Handle::default()),
                        GlobalTransform::from_translation(Vec3::new(i as f32, 0., 0.)),
                        InheritedVisibility::VISIBLE,
                    ))
                    .id(),
            );
        }
        app.insert_resource(view)
            .insert_resource(meshes)
            .init_resource::<room_clip::RoomClip>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<SpatialBatches>()
            .add_message::<AssetEvent<Mesh>>()
            .add_systems(Startup, virtual_hole::setup_virtual_hole)
            .add_systems(PostUpdate, prepare);
        app.update();
        let batches = app.world().resource::<SpatialBatches>();
        assert_eq!(batches.originals.len(), 4);
        assert_eq!(batches.proxies.len(), 1);
        let proxy = batches.proxies[0];
        for i in 1..4 {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.pick_revision += 1;
            view.clip_from_world = Mat4::from_rotation_y(i as f32 * 0.1);
            app.update();
            assert_eq!(
                app.world().resource::<SpatialBatches>().proxies,
                vec![proxy]
            );
        }
        *app.world_mut()
            .get_mut::<InheritedVisibility>(parts[0])
            .unwrap() = InheritedVisibility::HIDDEN;
        app.update();
        assert!(app.world().resource::<SpatialBatches>().proxies.is_empty());
        assert!(app.world().get_entity(proxy).is_err());
        *app.world_mut()
            .get_mut::<InheritedVisibility>(parts[0])
            .unwrap() = InheritedVisibility::VISIBLE;
        app.update();
        assert_eq!(app.world().resource::<SpatialBatches>().proxies.len(), 1);
        app.world_mut().resource_mut::<View3d>().interacting_until = None;
        app.update();
        assert!(app.world().resource::<SpatialBatches>().proxies.is_empty());
        assert!(
            parts
                .iter()
                .all(|&e| app.world().get::<ModelMesh>(e).is_some())
        );
    }

    #[test]
    fn unprepared_proxy_never_replaces_visible_sources() {
        use bevy::camera::visibility::VisibleEntities;
        let mut app = App::new();
        let original = app.world_mut().spawn_empty().id();
        let other = app.world_mut().spawn_empty().id();
        let handle = Handle::<Mesh>::default();
        let proxy = app
            .world_mut()
            .spawn((
                PresentationBatch {
                    sources: vec![(original, 1)],
                },
                Mesh3d(handle.clone()),
            ))
            .id();
        let key = std::any::TypeId::of::<Mesh3d>();
        let list = || {
            let mut list = VisibleEntities::default();
            list.get_mut(key).extend([original, other, proxy]);
            list
        };
        let camera = app.world_mut().spawn((ViewCamera, list())).id();
        app.insert_resource(SpatialBatches {
            active: true,
            proxies: vec![proxy],
            ..default()
        })
        .init_resource::<scene_upload::Uploads>()
        .add_systems(Update, filter_draws);
        app.update();
        assert_eq!(
            app.world().get::<VisibleEntities>(camera).unwrap().get(key),
            &[original, other]
        );
        app.world_mut()
            .resource_mut::<scene_upload::Uploads>()
            .prepared
            .insert(handle.id());
        app.world_mut().entity_mut(camera).insert(list());
        app.update();
        assert_eq!(
            app.world().get::<VisibleEntities>(camera).unwrap().get(key),
            &[other, proxy]
        );
        let mut absent = list();
        absent.get_mut(key).pop();
        app.world_mut().entity_mut(camera).insert(absent);
        app.update();
        assert_eq!(
            app.world().get::<VisibleEntities>(camera).unwrap().get(key),
            &[original, other]
        );
    }

    #[test]
    fn interaction_keeps_protected_selected_and_hovered_parts_and_restores_on_exit() {
        let mut app = App::new();
        let mut view = blank_view();
        view.load_tracker.interaction_cull = true;
        view.load_tracker.block_cull = true;
        view.load_tracker.static_batch = false;
        view.size = UVec2::splat(600);
        view.pixels_per_point = 1.;
        view.clip_from_world = Mat4::IDENTITY;
        view.interacting_until = Some(Instant::now() + Duration::from_secs(3));
        view.selected.insert(RefU64(111));
        view.hovered = Some(RefU64(12));
        let mut parts = Vec::new();
        for n in 0..4 {
            let id = RefU64(10 + n);
            let owner = RefU64(110 + n);
            let noun = if n == 0 { "PIPE" } else { "BOX" };
            parts.push(
                app.world_mut()
                    .spawn((
                        ModelMesh {
                            edges: true,
                            refno: id,
                            owner,
                            engineering: crate::EngineeringRole::Inherit,
                            colour: [255; 4],
                            line: false,
                            room_shell: false,
                        },
                        ModelPickTarget {
                            segment: None,
                            refno: id,
                            noun: Arc::from(noun),
                        },
                        Mesh3d(Handle::default()),
                        GlobalTransform::IDENTITY,
                        InheritedVisibility::VISIBLE,
                        Aabb::from_min_max(Vec3::splat(-0.0001), Vec3::splat(0.0001)),
                    ))
                    .id(),
            );
        }
        app.insert_resource(view)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<room_clip::RoomClip>()
            .init_resource::<SpatialBatches>()
            .add_message::<AssetEvent<Mesh>>()
            .add_systems(Startup, virtual_hole::setup_virtual_hole)
            .add_systems(PostUpdate, prepare);
        app.update();
        let index = &app.world().resource::<SpatialBatches>().index;
        assert_eq!(
            (index.work.protected, index.work.hovered, index.work.tiny),
            (1, 1, 1)
        );
        assert!(parts[..3].iter().all(|e| !index.hidden(e)));
        assert!(index.hidden(&parts[3]));
        app.world_mut().resource_mut::<View3d>().hovered = None;
        app.update();
        assert_eq!(app.world().resource::<SpatialBatches>().index.work.tiny, 2);
        app.world_mut().entity_mut(parts[3]).remove::<Aabb>();
        app.update();
        assert!(
            !app.world()
                .resource::<SpatialBatches>()
                .index
                .hidden(&parts[3])
        );
        app.world_mut().resource_mut::<View3d>().set_measuring(true);
        app.update();
        let cache = app.world().resource::<SpatialBatches>();
        assert!(!cache.active && cache.redraw);
        assert!(parts.iter().all(|e| !cache.index.hidden(e)));
        app.world_mut()
            .resource_mut::<View3d>()
            .set_measuring(false);
        app.update();
        assert!(app.world().resource::<SpatialBatches>().active);
        app.world_mut().resource_mut::<View3d>().interacting_until = None;
        app.update();
        let cache = app.world().resource::<SpatialBatches>();
        assert!(cache.redraw && !cache.active);
        assert_eq!(cache.index.work.blocks, 0);
        app.update();
        assert!(!app.world().resource::<SpatialBatches>().redraw);
    }
}
