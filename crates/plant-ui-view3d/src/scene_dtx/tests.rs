use super::*;

fn model(n: u64) -> ModelMesh {
    ModelMesh {
        refno: RefU64(n),
        owner: RefU64(n + 1),
        colour: [255; 4],
        line: false,
        room_shell: false,
    }
}
#[test]
fn staged_objects_fall_back_individually_and_only_modified_masks_upload() {
    let mut app = App::new();
    let mat = MeshMaterial3d::<SglLookMaterial>(Handle::default());
    let a = app.world_mut().spawn((model(1), mat.clone())).id();
    let b = app.world_mut().spawn((model(3), mat.clone())).id();
    let page = app
        .world_mut()
        .spawn((Page {
            generation: 1,
            material: mat.0.id(),
            resources: PageResources::Texture([AssetId::default(); 3]),
            uploaded: false,
            sources: vec![a, b],
            active: vec![0; 2],
            next: vec![0; 2],
            ready: false,
        },))
        .id();
    let key = TypeId::of::<Mesh3d>();
    let list = |items: Vec<Entity>| {
        let mut visible = VisibleEntities::default();
        visible.get_mut(key).extend(items);
        visible
    };
    let camera = app
        .world_mut()
        .spawn((ViewCamera, Camera::default(), list(vec![a, b, page])))
        .id();
    let read = |app: &App| {
        app.world()
            .get::<VisibleEntities>(camera)
            .unwrap()
            .get(key)
            .to_vec()
    };
    app.insert_resource(Cache {
        pages: HashSet::from([page]),
        slots: HashMap::from([(a, (page, 0)), (b, (page, 1))]),
        ..default()
    })
    .init_resource::<Updates>()
    .add_systems(Update, filter_draws);
    app.update();
    assert_eq!(read(&app), [a, b, page]);
    assert_eq!(app.world().resource::<Updates>().pending[0].entity, page);
    app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = false;
    app.update();
    assert_eq!(app.world().resource::<Updates>().pending[0].entity, page);
    app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = true;
    assert!(app.world().resource::<Updates>().masks.is_empty());
    app.world_mut().get_mut::<Page>(page).unwrap().ready = true;
    app.update();
    assert_eq!(read(&app), [page]);
    assert_eq!(app.world().resource::<Updates>().masks[0].1, [255, 255]);
    app.world_mut()
        .entity_mut(camera)
        .insert(list(vec![a, b, page]));
    app.update();
    assert!(app.world().resource::<Updates>().masks.is_empty());
    app.world_mut().entity_mut(a).insert(RenderLayers::layer(0));
    app.world_mut()
        .entity_mut(camera)
        .insert(list(vec![a, page]));
    app.update();
    assert_eq!(read(&app), [a]);
    assert_eq!(app.world().resource::<Updates>().masks[0].1, [0, 0]);
    app.world_mut()
        .entity_mut(camera)
        .insert(list(vec![b, page]));
    app.update();
    assert_eq!(read(&app), [page]);
    assert_eq!(app.world().resource::<Updates>().masks[0].1, [0, 255]);
    assert_eq!(
        app.world()
            .get::<Page>(page)
            .unwrap()
            .visible_sources()
            .collect::<Vec<_>>(),
        [b]
    );
    app.world_mut().entity_mut(camera).insert(list(vec![a, b]));
    app.update();
    assert_eq!(read(&app), [a, b]);
    app.world_mut().resource_mut::<Cache>().suspended = true;
    app.world_mut()
        .entity_mut(camera)
        .insert(list(vec![a, b, page]));
    app.update();
    assert_eq!(read(&app), [a, b]);
    app.world_mut().resource_mut::<Cache>().suspended = false;
    app.world_mut()
        .entity_mut(camera)
        .insert(list(vec![a, b, page]));
    app.update();
    assert_eq!(read(&app), [a, page]);
    assert_eq!(app.world().get::<Page>(page).unwrap().active, [0, 255]);
}

fn app_with_parts() -> (App, Handle<SglLookMaterial>) {
    let mut app = App::new();
    let mut view = blank_view();
    view.look.mode = LookMode::E3d;
    view.look.mesh_lod = false;
    let mut materials = Assets::<SglLookMaterial>::default();
    let mat = materials.add(SglLookMaterial::new(
        0xcccccc,
        1.,
        &crate::e3d_look::presets::SGL_DEFAULT_LIGHT,
        None,
        3,
    ));
    app.insert_resource(view)
        .insert_resource(materials)
        .insert_resource(Threshold(MIN_OBJECTS))
        .init_resource::<Storage>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<room_clip::RoomClip>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<Assets<DtxMaterial>>()
        .init_resource::<Assets<Image>>()
        .init_resource::<Cache>()
        .init_resource::<Ready>()
        .init_resource::<scene_upload::Uploads>()
        .init_resource::<scene_batches::SpatialBatches>()
        .add_message::<AssetEvent<Mesh>>()
        .add_message::<AssetEvent<SglLookMaterial>>()
        .add_systems(Startup, virtual_hole::setup_virtual_hole)
        .add_systems(PostUpdate, prepare);
    (app, mat)
}

fn add_objects(app: &mut App, mat: &Handle<SglLookMaterial>, start: u64) -> Vec<Entity> {
    (0..MIN_OBJECTS as u64)
        .map(|i| {
            let mesh = app
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(Mesh::from(Cuboid::from_size(Vec3::ONE)));
            app.world_mut()
                .spawn((
                    model(start + i),
                    ModelPickTarget {
                        refno: RefU64(start + i),
                        noun: Arc::from("BOX"),
                    },
                    Mesh3d(mesh),
                    MeshMaterial3d(mat.clone()),
                    GlobalTransform::from_translation(Vec3::new(i as f32, 0., 0.)),
                ))
                .id()
        })
        .collect()
}

fn settle(app: &mut App) {
    for _ in 0..5 {
        app.update();
    }
}

fn deliver(app: &mut App, page: Entity, receipt: Receipt) {
    let version = app.world().get::<Page>(page).map_or(0, |p| p.generation);
    app.world()
        .resource::<Ready>()
        .0
        .lock()
        .unwrap()
        .insert((page, version), receipt);
    app.world_mut()
        .resource_mut::<scene_batches::SpatialBatches>()
        .redraw = false;
    app.update();
}

#[test]
fn append_keeps_ready_pages_and_upload_wakes_idle_camera() {
    let (mut app, mat) = app_with_parts();
    let first = add_objects(&mut app, &mat, 100);
    settle(&mut app);
    let page = app.world().resource::<Cache>().slots[&first[0]].0;
    let bytes = app.world().resource::<Cache>().bytes;
    assert!(app.world().get::<Mesh3d>(page).is_none());
    assert!(
        app.world()
            .get::<MeshMaterial3d<DtxMaterial>>(page)
            .is_none()
    );
    assert!(
        first
            .iter()
            .all(|&id| app.world().get::<Mesh3d>(id).is_some())
    );
    let mesh_id = app.world().resource::<Cache>().staged[0].mesh.id();
    app.world_mut()
        .resource_mut::<scene_upload::Uploads>()
        .prepared
        .insert(mesh_id);
    app.update();
    assert_eq!(app.world().get::<Mesh3d>(page).unwrap().0.id(), mesh_id);
    assert!(app.world().resource::<Cache>().staged.is_empty());
    assert!(app.world().get::<NoFrustumCulling>(page).is_some());
    deliver(&mut app, page, Receipt::Uploaded);
    assert!(
        app.world()
            .resource::<scene_batches::SpatialBatches>()
            .redraw
    );
    assert_eq!(app.world().resource::<Cache>().ready_count, 0);
    // 预热窗口结束后，重复到达的旧回执不能再次唤醒相机。
    for _ in 0..16 {
        app.update();
    }
    deliver(&mut app, page, Receipt::Uploaded);
    assert!(
        !app.world()
            .resource::<scene_batches::SpatialBatches>()
            .redraw
    );
    deliver(&mut app, page, Receipt::Pipelines);
    assert!(app.world().get::<NoFrustumCulling>(page).is_none());
    assert_eq!(app.world().resource::<Cache>().ready_count, 1);
    let extra = add_objects(&mut app, &mat, 200);
    settle(&mut app);
    let cache = app.world().resource::<Cache>();
    assert_eq!(cache.pages.len(), 2);
    assert_eq!(cache.slots.len(), 2 * MIN_OBJECTS);
    assert_eq!(cache.slots[&first[0]].0, page);
    assert_ne!(cache.slots[&extra[0]].0, page);
    assert_eq!(cache.bytes, bytes * 2);
    assert!(app.world().get::<Page>(page).unwrap().ready);
    for measuring in [true, false] {
        app.world_mut()
            .resource_mut::<View3d>()
            .load_tracker
            .measuring = measuring;
        app.update();
        let cache = app.world().resource::<Cache>();
        assert_eq!(cache.suspended, measuring);
        assert!(cache.pages.contains(&page));
        assert_eq!(cache.bytes, 2 * bytes);
    }
    let same = *app.world().get::<GlobalTransform>(first[0]).unwrap();
    app.world_mut().entity_mut(first[0]).insert(same);
    app.update();
    assert!(app.world().resource::<Cache>().pages.contains(&page));
    app.world_mut()
        .entity_mut(first[0])
        .insert(GlobalTransform::from_xyz(3., 4., 5.));
    app.update();
    assert!(app.world().get_entity(page).is_err());
    deliver(&mut app, page, Receipt::Pipelines);
    assert_eq!(app.world().resource::<Cache>().ready_count, 0);
    settle(&mut app);
    assert_eq!(app.world().resource::<Cache>().slots.len(), 2 * MIN_OBJECTS);
    app.world_mut().despawn(first[0]);
    app.update();
    assert!(app.world().resource::<Cache>().pages.is_empty());
    settle(&mut app);
    assert_eq!(
        app.world().resource::<Cache>().slots.len(),
        2 * MIN_OBJECTS - 1
    );
}

#[test]
fn transparent_and_highlighted_materials_keep_original_meshes() {
    let (mut app, mat) = app_with_parts();
    let regular = add_objects(&mut app, &mat, 100);
    let mut assets = app.world_mut().resource_mut::<Assets<SglLookMaterial>>();
    let base = assets.get(&mat).unwrap().clone();
    let mut transparent = base.clone();
    transparent.params.shading.y = 0.5;
    let glass = assets.add(transparent);
    let tint = assets.add(base.tint());
    add_objects(&mut app, &glass, 200);
    add_objects(&mut app, &tint, 300);
    settle(&mut app);
    let cache = app.world().resource::<Cache>();
    assert_eq!(cache.slots.len(), regular.len());
    let page = cache.slots[&regular[0]].0;
    app.world_mut()
        .entity_mut(regular[0])
        .insert(MeshMaterial3d(tint));
    app.update();
    assert!(app.world().resource::<Cache>().pages.contains(&page));
    app.world_mut()
        .write_message(AssetEvent::<SglLookMaterial>::Modified { id: mat.id() });
    app.update();
    assert!(app.world().get_entity(page).is_err());
    app.world_mut()
        .entity_mut(regular[0])
        .insert(MeshMaterial3d(mat));
    settle(&mut app);
    let mesh = app.world().get::<Mesh3d>(regular[0]).unwrap().0.id();
    assert_eq!(app.world().resource::<Cache>().slots.len(), regular.len());
    app.world_mut()
        .write_message(AssetEvent::<Mesh>::Modified { id: mesh });
    app.update();
    assert!(app.world().resource::<Cache>().pages.is_empty());
}

#[test]
fn pending_warmup_stops_when_stalled_and_restarts_only_on_progress() {
    let mut w = World::new();
    let mut cache = Cache::default();
    cache.pages.insert(w.spawn_empty().id());
    assert!(cache.needs_warmup(true));
    for _ in 0..16 {
        cache.needs_warmup(false);
    }
    assert!(!cache.needs_warmup(false));
    assert!(cache.needs_warmup(true));
    cache.suspended = true;
    assert!(!cache.needs_warmup(true));
    cache.suspended = false;
    cache.ready_count = 1;
    assert!(!cache.needs_warmup(true));
}

#[test]
fn overview_transition_reports_even_one_object_without_repeating_identical_counts() {
    let all = DrawCounts {
        generation: 1,
        total: 43,
        ready: 43,
        in_view: 43,
        pending: 0,
        staging: 0,
        replaced: 53_730,
    };
    let partial = DrawCounts {
        replaced: 53_312,
        ..all
    };
    let one_hidden = DrawCounts {
        replaced: all.replaced - 1,
        ..all
    };
    assert!(all.changed(partial, all.replaced));
    assert!(one_hidden.changed(all, all.replaced));
    assert!(all.changed(one_hidden, all.replaced));
    assert!(!all.changed(all, all.replaced));
    assert!(!partial.changed(partial, all.replaced));
}

fn buffer_app() -> (App, Handle<SglLookMaterial>) {
    let (mut app, mat) = app_with_parts();
    app.insert_resource(Storage::Buffer)
        .init_resource::<Assets<PageBuffer>>()
        .init_resource::<Assets<BufferMaterial>>();
    (app, mat)
}

#[test]
fn buffer_pages_use_only_counted_assets_and_keep_their_own_generation_on_append() {
    let (mut app, mat) = buffer_app();
    let parts = add_objects(&mut app, &mat, 10);
    settle(&mut app);
    let w = app.world();
    let cache = w.resource::<Cache>();
    let entity = cache.slots[&parts[0]].0;
    let page = w.get::<Page>(entity).unwrap();
    let version = page.generation;
    let PageResources::Buffer(ids) = page.resources else {
        panic!()
    };
    assert_eq!(w.resource::<Assets<Image>>().len(), 0);
    assert_eq!(w.resource::<Assets<DtxMaterial>>().len(), 0);
    let buffers = w.resource::<Assets<PageBuffer>>();
    assert_eq!(buffers.len(), 3);
    let sizes = ids.map(|id| buffers.get(id).unwrap().0.len());
    assert_eq!(sizes[1], MIN_OBJECTS * 112);
    assert_eq!(buffers.get(ids[2]).unwrap().0, vec![0; MIN_OBJECTS]);
    let stage = &cache.staged[0];
    let mesh = w.resource::<Assets<Mesh>>().get(stage.mesh.id()).unwrap();
    use bevy::render::{mesh::RenderMesh, render_asset::RenderAsset};
    assert_eq!(
        cache.bytes,
        sizes.into_iter().sum::<usize>() + RenderMesh::byte_len(mesh).unwrap()
    );
    let mesh_id = stage.mesh.id();
    app.world_mut()
        .resource_mut::<scene_upload::Uploads>()
        .prepared
        .insert(mesh_id);
    app.update();
    assert!(
        app.world()
            .get::<MeshMaterial3d<BufferMaterial>>(entity)
            .is_some()
    );
    add_objects(&mut app, &mat, 30);
    settle(&mut app);
    let w = app.world();
    let latest = w.resource::<Cache>().generation;
    assert_ne!(latest, version);
    w.resource::<Ready>()
        .0
        .lock()
        .unwrap()
        .insert((entity, latest), Receipt::Pipelines);
    app.update();
    assert!(!app.world().get::<Page>(entity).unwrap().ready);
    deliver(&mut app, entity, Receipt::Pipelines);
    assert_eq!(app.world().resource::<Cache>().ready_count, 1);
}
