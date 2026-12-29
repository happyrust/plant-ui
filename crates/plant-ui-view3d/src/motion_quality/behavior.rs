use super::*;
use bevy::camera::primitives::Aabb;
use bevy::mesh::Indices;

fn material(app: &mut App, opacity: f32) -> Handle<SglLookMaterial> {
    app.world_mut()
        .resource_mut::<Assets<SglLookMaterial>>()
        .add(SglLookMaterial::new(
            0xcccccc,
            opacity,
            &crate::e3d_look::presets::SGL_DEFAULT_LIGHT,
            None,
            3,
        ))
}

fn setup() -> (App, Entity, Vec<Entity>) {
    let mut app = App::new();
    let mut view = blank_view();
    view.look.mesh_lod = false;
    view.size = UVec2::new(800, 600);
    view.pixels_per_point = 1.;
    view.clip_from_world = Mat4::IDENTITY;
    let settings = Settings::parse(None, None, true);
    app.insert_resource(view)
        .insert_resource(Quality::new(settings))
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<SglLookMaterial>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<scene_batches::SpatialBatches>()
        .init_resource::<room_clip::RoomClip>()
        .init_resource::<render_gate::PipelinesPending>()
        .add_message::<AssetEvent<Mesh>>()
        .add_message::<AssetEvent<SglLookMaterial>>()
        .add_systems(Startup, virtual_hole::setup_virtual_hole)
        .add_systems(PostUpdate, (prepare, finish).chain());
    let camera = app
        .world_mut()
        .spawn((ViewCamera, Camera::default(), VisibleEntities::default()))
        .id();
    let mat = material(&mut app, 1.);
    let transparent = material(&mut app, 0.4);
    let mut cube = Mesh::from(Cuboid::from_size(Vec3::splat(0.001)));
    cube.insert_indices(Indices::U32(vec![0, 1, 2]));
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(cube);
    let mut objects = Vec::new();
    for i in 0..10 {
        let refno = RefU64(100 + i);
        let owner = RefU64(200 + i);
        let world = if i == 7 {
            GlobalTransform::from_translation(Vec3::Z)
        } else {
            GlobalTransform::IDENTITY
        };
        let mut e = app.world_mut().spawn((
            ModelMesh {
                edges: true,
                refno,
                owner,
                line: i == 4,
                room_shell: i == 5,
                engineering: crate::EngineeringRole::Inherit,
                colour: [255; 4],
            },
            ModelPickTarget {
                segment: None,
                refno,
                noun: Arc::from(if i == 0 { "PIPE" } else { "BOX" }),
            },
            Mesh3d(mesh.clone()),
            MeshMaterial3d(if i == 6 {
                transparent.clone()
            } else {
                mat.clone()
            }),
            world,
        ));
        if i != 8 {
            e.insert(Aabb::from_min_max(
                Vec3::splat(-0.0005),
                Vec3::splat(0.0005),
            ));
        }
        if i == 3 {
            e.insert(RenderLayers::layer(0));
        }
        let id = e.id();
        app.world_mut()
            .resource_mut::<View3d>()
            .load_tracker
            .material_index
            .insert(id, [refno, owner]);
        objects.push(id);
    }
    (app, camera, objects)
}

fn step(app: &mut App, camera: Entity, objects: &[Entity]) -> Vec<Entity> {
    let key = TypeId::of::<Mesh3d>();
    let mut visible = VisibleEntities::default();
    visible.get_mut(key).extend(objects);
    app.world_mut().entity_mut(camera).insert(visible);
    app.update();
    app.world()
        .get::<VisibleEntities>(camera)
        .unwrap()
        .get(key)
        .to_vec()
}

#[test]
fn adaptive_filter_preserves_engineering_rows_and_restores_exact_list() {
    let (mut app, camera, objects) = setup();
    assert_eq!(step(&mut app, camera, &objects), objects);
    let rev = app.world().resource::<Quality>().revision;
    app.world_mut().resource_mut::<Quality>().stable = Load {
        objects: 55000,
        triangles: 0,
    };
    {
        let mut v = app.world_mut().resource_mut::<View3d>();
        v.interacting_until = Some(Instant::now() + Duration::from_secs(5));
        v.selected.insert(RefU64(201));
        v.hovered = Some(RefU64(202));
    }
    assert_eq!(step(&mut app, camera, &objects), objects[..9]);
    assert_eq!(app.world().resource::<Quality>().level(), 3);
    {
        let mut v = app.world_mut().resource_mut::<View3d>();
        v.selected.clear();
        v.hovered = Some(RefU64(109));
    }
    let expected: Vec<_> = objects
        .iter()
        .copied()
        .filter(|&e| e != objects[1] && e != objects[2])
        .collect();
    assert_eq!(step(&mut app, camera, &objects), expected);
    assert_eq!(app.world().resource::<Quality>().revision, rev);
    app.world_mut().resource_mut::<View3d>().interacting_until = None;
    assert_eq!(step(&mut app, camera, &objects[..8]), objects[..8]);
    assert_eq!(app.world().resource::<View3d>().motion_level, 0);
    assert!(
        app.world()
            .resource::<scene_batches::SpatialBatches>()
            .redraw
    );
    assert!(app.world().resource::<Quality>().control.is_none());
}

#[test]
fn exact_operations_suspend_and_auxiliary_asset_changes_do_not_reset_the_gesture() {
    let (mut app, camera, objects) = setup();
    step(&mut app, camera, &objects);
    let rev = app.world().resource::<Quality>().revision;
    app.world_mut().resource_mut::<Quality>().stable = Load {
        objects: 55000,
        triangles: 0,
    };
    app.world_mut().resource_mut::<View3d>().interacting_until =
        Some(Instant::now() + Duration::from_secs(5));
    let filtered = step(&mut app, camera, &objects);
    assert!(filtered.len() < objects.len());
    app.world_mut().write_message(AssetEvent::<Mesh>::Modified {
        id: AssetId::default(),
    });
    assert_eq!(step(&mut app, camera, &objects), filtered);
    assert_eq!(app.world().resource::<Quality>().revision, rev);
    for mode in 0..5 {
        {
            let mut v = app.world_mut().resource_mut::<View3d>();
            v.load_tracker.measuring = mode == 0;
            v.xray.clear();
            v.clearance_targets.clear();
            v.isolate_restore = None;
            v.look.mesh_lod = mode == 4;
            match mode {
                1 => {
                    v.xray.insert(RefU64(100));
                }
                2 => {
                    v.clearance_targets.insert(RefU64(100), [255; 4]);
                }
                3 => v.isolate_restore = Some(HashMap::new()),
                _ => {}
            }
        }
        assert_eq!(step(&mut app, camera, &objects), objects);
        assert_eq!(app.world().resource::<View3d>().motion_level, 0);
    }
}

#[test]
fn delayed_draw_feedback_is_consumed_once_and_cannot_cross_gestures() {
    let f = DrawFeedback::default();
    f.publish(3, 1234);
    assert_eq!(f.take(3), Some(1234));
    assert_eq!(f.take(3), None);
    f.publish(4, 99);
    assert_eq!(f.take(5), None);
    assert_eq!(f.take(4), None);
}

#[test]
fn auto_mode_releases_a_stationary_drag_and_keeps_an_animation_active() {
    let mut app = App::new();
    let mut view = blank_view();
    view.interacting_until = Some(Instant::now() - Duration::from_millis(1));
    let orbit = OrbitCamera {
        motion: Some(CameraMotion::Pan),
        ..default()
    };
    app.insert_resource(view)
        .insert_resource(orbit)
        .insert_resource(Quality::new(Settings::parse(None, None, true)))
        .add_systems(Update, update_interaction_quality);
    app.update();
    assert!(!app.world().resource::<View3d>().interacting());
    let camera = Transform::from_xyz(1., 2., 10.);
    app.world_mut().resource_mut::<OrbitCamera>().anim =
        Some(snap_anim(&camera, Vec3::ZERO, Vec3::NEG_X, Vec3::Y, 10.));
    app.update();
    assert!(app.world().resource::<View3d>().interacting());
    app.world_mut().spawn((
        Window {
            focused: false,
            ..default()
        },
        bevy::window::PrimaryWindow,
    ));
    app.update();
    assert!(!app.world().resource::<View3d>().interacting());
    assert!(app.world().resource::<OrbitCamera>().motion.is_none());
}

#[test]
fn reduced_effects_keep_the_original_look_and_debug_views() {
    let post = SglLookPost::new(true, false, 1., 1);
    let simple = post.with_motion(3, SglLookDebugView::Off);
    assert!(simple.hlr_on());
    assert_eq!(simple.toggles.x, 2);
    assert!(post.with_motion(4, SglLookDebugView::Off).effects_off());
    assert_eq!(post.with_motion(4, SglLookDebugView::Edges), post);
    assert_eq!(post.toggles.x, 1);
}

#[test]
fn explicit_lod_suspends_auto_cull_and_off_overrides_legacy() {
    let (mut app, camera, objects) = setup();
    step(&mut app, camera, &objects);
    app.world_mut().resource_mut::<Quality>().stable = Load {
        objects: 55000,
        triangles: 0,
    };
    app.world_mut().resource_mut::<View3d>().interacting_until =
        Some(Instant::now() + Duration::from_secs(5));
    assert!(step(&mut app, camera, &objects).len() < objects.len());
    for mode in ["lod=adaptive", "lod=auto", "lod=1", "lod=2"] {
        app.insert_resource(mesh_lod::DisplayMeshes::for_test(mode));
        assert_eq!(step(&mut app, camera, &objects), objects, "{mode}");
        assert_eq!(app.world().resource::<View3d>().motion_level, 0);
    }
    app.world_mut().resource_mut::<View3d>().look.mesh_lod = true;
    app.insert_resource(mesh_lod::DisplayMeshes::for_test("lod=off"));
    app.world_mut().resource_mut::<Quality>().stable = Load {
        objects: 55000,
        triangles: 0,
    };
    assert!(step(&mut app, camera, &objects).len() < objects.len());
}
