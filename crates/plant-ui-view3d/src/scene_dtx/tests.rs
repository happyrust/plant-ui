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
            triangles: 78,
            compact: None,
            row_triangles: vec![12, 66],
            active: vec![0; 2],
            next: vec![0; 2],
            in_view: false,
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
        slots: [(a, (page, 0)), (b, (page, 1))].into_iter().collect(),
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
    // 相机移出再移回时不能沿用上一帧的页标记，页也可以排在原件之前。
    app.world_mut().entity_mut(camera).insert(list(vec![a, b]));
    app.update();
    assert_eq!(read(&app), [a, b]);
    assert_eq!(app.world().get::<Page>(page).unwrap().active, [0, 0]);
    app.world_mut()
        .entity_mut(camera)
        .insert(list(vec![page, b, a]));
    app.update();
    assert_eq!(read(&app), [page]);
    assert_eq!(app.world().get::<Page>(page).unwrap().active, [255, 255]);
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
        .insert_resource(PageSettings {
            threshold: MIN_OBJECTS,
            spatial: true,
            compact: true,
            auto: false,
        })
        .init_resource::<Selection>()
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
                        segment: None,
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
        submitted_pages: 43,
        submitted_triangles: 4_320_192,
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
    assert!(
        DrawCounts {
            submitted_pages: 42,
            ..partial
        }
        .changed(partial, all.replaced)
    );
    assert!(
        DrawCounts {
            submitted_triangles: 3_900_000,
            ..partial
        }
        .changed(partial, all.replaced)
    );
}

fn buffer_app() -> (App, Handle<SglLookMaterial>) {
    let (mut app, mat) = app_with_parts();
    app.insert_resource(Selection::choose(true, Ok(())))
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

#[test]
fn requested_storage_respects_the_backend_and_retryable_shaders() {
    use bevy::shader::ShaderCacheError;
    assert_eq!(
        Selection::choose(false, Ok(())).active,
        Some(Storage::Texture)
    );
    assert_eq!(Selection::choose(false, Err("backend")).reason, "");
    let unsupported = Selection::choose(true, Err("backend"));
    assert_eq!(unsupported.active, Some(Storage::Texture));
    assert_eq!(unsupported.reason, "backend");
    assert_eq!(pipeline_ready(&CachedPipelineState::Queued), Ok(false));
    for error in [
        ShaderCacheError::ShaderNotLoaded(AssetId::default()),
        ShaderCacheError::ShaderImportNotYetAvailable,
    ] {
        assert_eq!(pipeline_ready(&CachedPipelineState::Err(error)), Ok(false));
    }
    for error in [
        ShaderCacheError::ProcessShaderError(String::new()),
        ShaderCacheError::CreateShaderModule(String::new()),
    ] {
        assert_eq!(
            pipeline_ready(&CachedPipelineState::Err(error)),
            Err("shader")
        );
    }
}

#[test]
fn fallback_retires_a_generation_once_and_keeps_the_originals() {
    let (mut app, mat) = buffer_app();
    let parts = add_objects(&mut app, &mat, 10);
    settle(&mut app);
    let cache = app.world().resource::<Cache>();
    let page = cache.slots[&parts[0]].0;
    let version = cache.generation;
    app.world()
        .resource::<Ready>()
        .0
        .lock()
        .unwrap()
        .insert((page, version + 1), Receipt::Failed("stale"));
    app.update();
    assert_eq!(
        app.world().resource::<Selection>().active,
        Some(Storage::Buffer)
    );
    deliver(&mut app, page, Receipt::Failed("buffer_upload"));
    let w = app.world();
    assert!(w.get_entity(page).is_err());
    assert!(w.resource::<Cache>().slots.is_empty());
    assert!(w.resource::<Cache>().staged.is_empty());
    assert!(w.resource::<scene_batches::SpatialBatches>().redraw);
    assert_eq!(w.resource::<Selection>().active, Some(Storage::Texture));
    assert!(parts.iter().all(|&e| w.get::<Mesh3d>(e).is_some()));
    settle(&mut app);
    let page2 = app.world().resource::<Cache>().slots[&parts[0]].0;
    assert!(matches!(
        app.world().get::<Page>(page2).unwrap().resources,
        PageResources::Texture(_)
    ));
    deliver(&mut app, page, Receipt::Failed("stale"));
    assert_eq!(
        app.world().resource::<Selection>().active,
        Some(Storage::Texture)
    );
    deliver(&mut app, page2, Receipt::Failed("shader"));
    add_objects(&mut app, &mat, 100);
    settle(&mut app);
    let w = app.world();
    assert_eq!(w.resource::<Selection>().active, None);
    assert!(w.resource::<Cache>().pages.is_empty());
    assert!(parts.iter().all(|&e| w.get::<Mesh3d>(e).is_some()));
}

#[test]
fn both_stores_suspend_for_clearance_and_measurement_and_retire_for_lod_or_pbr() {
    for use_buffer in [false, true] {
        let (mut app, mat) = if use_buffer {
            buffer_app()
        } else {
            app_with_parts()
        };
        let parts = add_objects(&mut app, &mat, 100);
        settle(&mut app);
        let page = app.world().resource::<Cache>().slots[&parts[0]].0;
        deliver(&mut app, page, Receipt::Pipelines);
        for action in 0..4 {
            {
                let mut view = app.world_mut().resource_mut::<View3d>();
                match action {
                    0 => {
                        view.clearance_targets.insert(RefU64(100), [255; 4]);
                    }
                    1 => view.clearance_targets.clear(),
                    2 => view.load_tracker.measuring = true,
                    _ => view.load_tracker.measuring = false,
                }
            }
            app.update();
            let cache = app.world().resource::<Cache>();
            assert_eq!(cache.suspended, action % 2 == 0);
            assert_eq!(cache.slots[&parts[0]].0, page);
            assert!(app.world().get::<Page>(page).unwrap().ready);
        }
        for (mode, lod) in [
            (LookMode::Pbr, false),
            (LookMode::E3d, true),
            (LookMode::E3d, false),
        ] {
            let mut v = app.world_mut().resource_mut::<View3d>();
            v.look.mode = mode;
            v.look.mesh_lod = lod;
            settle(&mut app);
            let w = app.world();
            assert_eq!(
                w.resource::<Cache>().pages.len(),
                usize::from(mode == LookMode::E3d && !lod)
            );
            assert!(parts.iter().all(|&e| w.get::<Mesh3d>(e).is_some()));
            assert_eq!(
                w.resource::<Selection>().active == Some(Storage::Buffer),
                use_buffer
            );
        }
    }
}

#[test]
fn isolated_buffer_rows_and_highlights_update_only_the_changed_mask() {
    let (mut app, mat) = buffer_app();
    let sources = add_objects(&mut app, &mat, 200);
    settle(&mut app);
    let page = app.world().resource::<Cache>().slots[&sources[0]].0;
    let mesh = app.world().resource::<Cache>().staged[0].mesh.id();
    app.world_mut()
        .resource_mut::<scene_upload::Uploads>()
        .prepared
        .insert(mesh);
    app.update();
    deliver(&mut app, page, Receipt::Pipelines);
    let key = TypeId::of::<Mesh3d>();
    let list = |items: &[Entity]| {
        let mut v = VisibleEntities::default();
        v.get_mut(key).extend_from_slice(items);
        v.get_mut(key).push(page);
        v
    };
    let camera = app
        .world_mut()
        .spawn((ViewCamera, Camera::default(), list(&sources)))
        .id();
    app.init_resource::<Updates>()
        .add_systems(Update, filter_draws);
    app.update();
    let actual = |app: &App| {
        app.world()
            .get::<VisibleEntities>(camera)
            .unwrap()
            .get(key)
            .to_vec()
    };
    assert_eq!(actual(&app), [page]);
    let tint = app
        .world()
        .resource::<Assets<SglLookMaterial>>()
        .get(&mat)
        .unwrap()
        .clone()
        .tint();
    let tint = app
        .world_mut()
        .resource_mut::<Assets<SglLookMaterial>>()
        .add(tint);
    app.world_mut()
        .entity_mut(sources[0])
        .insert(MeshMaterial3d(tint));
    app.world_mut()
        .entity_mut(camera)
        .insert(list(&sources[..2]));
    app.update();
    assert_eq!(actual(&app), [sources[0], page]);
    let original = app.world().get::<Page>(page).unwrap();
    assert_eq!(original.visible_sources().collect::<Vec<_>>(), [sources[1]]);
    let row = app.world().resource::<Cache>().slots[&sources[1]].1;
    let masks = &app.world().resource::<Updates>().masks;
    assert_eq!(masks.len(), 1);
    assert_eq!(masks[0].1[row], 255);
    assert_eq!(masks[0].1.iter().filter(|&&v| v != 0).count(), 1);
    app.world_mut()
        .entity_mut(camera)
        .insert(list(&sources[..2]));
    app.update();
    assert!(app.world().resource::<Updates>().masks.is_empty());
    app.world_mut().entity_mut(camera).insert(list(&[]));
    app.update();
    assert!(actual(&app).is_empty());
    app.world_mut()
        .entity_mut(sources[0])
        .insert(MeshMaterial3d(mat));
    app.world_mut().entity_mut(camera).insert(list(&sources));
    app.update();
    assert_eq!(actual(&app), [page]);
    assert_eq!(
        app.world().resource::<Updates>().masks[0].1,
        [255; MIN_OBJECTS]
    );
}

#[test]
fn triangle_diagnostics_count_only_the_next_visible_rows() {
    let mut world = World::new();
    let mut page = Page {
        generation: 2,
        material: AssetId::default(),
        resources: PageResources::Texture([AssetId::default(); 3]),
        uploaded: true,
        sources: (0..3).map(|_| world.spawn_empty().id()).collect(),
        triangles: 102,
        compact: None,
        row_triangles: vec![12, 24, 66],
        active: vec![255, 255, 0],
        next: vec![0, 0, 255],
        in_view: true,
        ready: true,
    };
    assert_eq!(page.next_visible_triangles(), 66);
    page.next.fill(255);
    assert_eq!(page.next_visible_triangles(), page.triangles);
    page.next.fill(0);
    assert_eq!(page.next_visible_triangles(), 0);
}

#[test]
fn explicit_lod_suppresses_pages_and_off_overrides_legacy() {
    let (mut app, mat) = app_with_parts();
    add_objects(&mut app, &mat, 200);
    settle(&mut app);
    assert!(!app.world().resource::<Cache>().pages.is_empty());
    for mode in ["lod=adaptive", "lod=auto", "lod=1", "lod=2"] {
        app.insert_resource(mesh_lod::DisplayMeshes::for_test(mode));
        settle(&mut app);
        let cache = app.world().resource::<Cache>();
        assert!(cache.pages.is_empty() && cache.slots.is_empty(), "{mode}");
    }
    app.world_mut().resource_mut::<View3d>().look.mesh_lod = true;
    app.insert_resource(mesh_lod::DisplayMeshes::for_test("lod=off"));
    settle(&mut app);
    assert!(!app.world().resource::<Cache>().pages.is_empty());
    app.insert_resource(mesh_lod::DisplayMeshes::for_test(""));
    settle(&mut app);
    assert!(app.world().resource::<Cache>().pages.is_empty());
}
