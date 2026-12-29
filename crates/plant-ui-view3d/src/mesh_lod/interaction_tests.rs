//! Exercise the viewport's own click and hover paths while display meshes change.
use super::*;
use crate::{ModelMesh, ModelPickTarget, pick_hits, scene_upload::Uploads, surface_hit};
use bevy::asset::{AssetApp, AssetPlugin};
use bevy::camera::RenderTargetInfo;
use bevy::ecs::system::SystemState;
use bevy::picking::mesh_picking::ray_cast::MeshRayCast;
use plant_ui::RefU64;

const FRONT: RefU64 = RefU64(11);
const BACK: RefU64 = RefU64(12);
const OWNER: RefU64 = RefU64(77);

fn scene() -> (App, [Entity; 2], Handle<Mesh>, Handle<Mesh>) {
    let mut app = App::new();
    let mut view = crate::blank_view();
    view.size = UVec2::splat(800);
    view.pixels_per_point = 1.;
    // Reverse Z, as in Bevy's orthographic camera.
    view.clip_from_world = bevy::math::proj::orthographic(-20., 20., -20., 20., 100., 0.01);
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .insert_resource(view)
        .init_resource::<RoomClip>()
        .init_resource::<HolePreview>()
        .init_resource::<DisplayMeshes>()
        .add_systems(Update, (preview, restore_before_edits).chain())
        .add_systems(PostUpdate, select);
    let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
    let sphere = Sphere::new(1.).mesh().uv(32, 24);
    let bounds = sphere.get_aabb().unwrap();
    let fine = meshes.add(sphere);
    let coarse = meshes.add(Cuboid::new(0.2, 0.2, 0.2));
    let mut cache = app.world_mut().resource_mut::<DisplayMeshes>();
    cache.mode = Mode::Auto;
    #[cfg(not(target_arch = "wasm32"))]
    {
        cache.directory = mesh_source::mesh_dir();
    }
    cache.requested.insert(fine.id(), coarse.clone());
    let entities = [(FRONT, -15.), (BACK, -20.)].map(|(refno, z)| {
        app.world_mut()
            .spawn((
                ModelMesh {
                    edges: true,
                    refno,
                    owner: OWNER,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [255; 4],
                    line: false,
                    room_shell: false,
                },
                ModelPickTarget {
                    segment: None,
                    refno,
                    noun: "VALV".into(),
                },
                Mesh3d(fine.clone()),
                DisplayMesh::new(fine.clone()),
                GlobalTransform::from_translation(Vec3::new(0., 0., z)),
                InheritedVisibility::VISIBLE,
                ViewVisibility::default(),
                bounds,
            ))
            .id()
    });
    (app, entities, fine, coarse)
}

fn shown(app: &App, entity: Entity) -> AssetId<Mesh> {
    app.world().get::<Mesh3d>(entity).unwrap().0.id()
}

fn pick(app: &mut App, x: f32) -> Vec<(RefU64, [f32; 3], f32)> {
    let view = app.world().resource::<View3d>();
    let mut camera = Camera::default();
    camera.computed.target_info = Some(RenderTargetInfo {
        physical_size: view.size,
        scale_factor: 1.,
    });
    camera.computed.clip_from_view = view.clip_from_world;
    let uv = [0.5 + x * view.clip_from_world.x_axis.x * 0.5, 0.5];
    let pose = GlobalTransform::IDENTITY;
    let mut state = SystemState::<(Query<&ModelPickTarget>, MeshRayCast)>::new(app.world_mut());
    let (targets, mut cast) = state.get_mut(app.world_mut()).unwrap();
    let hits = pick_hits(uv, &camera, &pose, &targets, &mut cast).unwrap();
    let hover = surface_hit(uv, &camera, &pose, &targets, &mut cast, true);
    assert_eq!(
        hover.map(|(id, p)| (id, (p * crate::MM_PER_WORLD).to_array())),
        hits.first().map(|hit| (hit.refno, hit.point_mm))
    );
    hits.into_iter()
        .map(|hit| (hit.refno, hit.point_mm, hit.distance_mm))
        .collect()
}

#[test]
fn delayed_upload_obeys_the_current_selection_and_preserves_both_hit_points() {
    #[cfg(not(target_arch = "wasm32"))]
    let _root = crate::mesh_source::tests::root_guard();
    let (mut app, entities, fine, coarse) = scene();
    app.init_resource::<Uploads>();
    app.update();
    let displayed = |app: &App| entities.map(|e| shown(app, e));
    assert_eq!(displayed(&app), [fine.id(); 2]);
    // x = 0.6 passes through both spheres but misses both display boxes.
    let exact = pick(&mut app, 0.6);
    assert_eq!(exact.iter().map(|h| h.0).collect::<Vec<_>>(), [FRONT, BACK]);
    assert!((exact[0].1[2] + 1420.).abs() < 5.);
    assert!((exact[1].2 - exact[0].2 - 500.).abs() < 0.1);
    app.world_mut()
        .resource_mut::<View3d>()
        .set_selection(vec![FRONT], Some(FRONT));
    app.world_mut()
        .resource_mut::<Uploads>()
        .prepared
        .insert(coarse.id());
    app.update();
    assert_eq!(displayed(&app), [fine.id(), coarse.id()]);
    assert_eq!(pick(&mut app, 0.6), exact);
    for (selection, expected) in [
        (vec![BACK], [coarse.id(), fine.id()]),
        (vec![OWNER], [fine.id(); 2]),
        (vec![], [coarse.id(); 2]),
    ] {
        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(selection, None);
        app.update();
        assert_eq!(displayed(&app), expected);
        assert_eq!(pick(&mut app, 0.6), exact);
    }
}

#[test]
fn measurement_round_trip_keeps_the_same_surface_on_generated_lod() {
    #[cfg(not(target_arch = "wasm32"))]
    let _root = crate::mesh_source::tests::root_guard();
    let (mut app, entities, fine, coarse) = scene();
    app.world_mut().resource_mut::<View3d>().clip_from_world =
        bevy::math::proj::orthographic(-90., 90., -90., 90., 100., 0.01);
    app.update();
    let proxy = shown(&app, entities[0]);
    assert_ne!(proxy, fine.id());
    assert_ne!(proxy, coarse.id());
    assert_eq!(shown(&app, entities[1]), proxy);
    let before = pick(&mut app, 0.6);
    assert_eq!(before.len(), 2);
    app.world_mut().resource_mut::<View3d>().set_measuring(true);
    app.update();
    for entity in entities {
        assert_eq!(shown(&app, entity), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
        assert!(app.world().get::<NoAutoAabb>(entity).is_none());
    }
    assert_eq!(pick(&mut app, 0.6), before);
    app.world_mut()
        .resource_mut::<View3d>()
        .set_measuring(false);
    app.update();
    assert_ne!(shown(&app, entities[0]), fine.id());
    assert_eq!(pick(&mut app, 0.6), before);
}

#[test]
fn missing_source_preview_is_not_pickable_and_is_withdrawn_before_edits() {
    #[cfg(not(target_arch = "wasm32"))]
    let _root = crate::mesh_source::tests::root_guard();
    for room in [true, false] {
        let (mut app, [front, back], _, coarse) = scene();
        app.world_mut().despawn(back);
        let source = app.world().resource::<Assets<Mesh>>().reserve_handle();
        app.world_mut().entity_mut(front).insert((
            Mesh3d(source.clone()),
            DisplayMesh::new(source.clone()),
            Preview(coarse.clone()),
        ));
        app.update();
        assert_eq!(shown(&app, front), coarse.id());
        assert!(pick(&mut app, 0.).is_empty());
        let mut view = app.world_mut().resource_mut::<View3d>();
        if room {
            view.set_room_truncation(true);
        } else {
            view.virtual_hole_op(plant_ui::virtual_hole::VirtualHoleOp::Clear);
        }
        app.world_mut().run_schedule(Update);
        assert_eq!(shown(&app, front), source.id());
        assert!(app.world().get::<Preview>(front).is_none());
        assert!(app.world().get::<SimplifiedMesh>(front).is_none());
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .insert(source.id(), Sphere::new(1.).mesh().uv(32, 24))
            .unwrap();
        let hits = pick(&mut app, 0.6);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, FRONT);
    }
}

fn pending_transition() -> (App, Entity, Handle<Mesh>, Handle<Mesh>) {
    let (mut app, [front, back], fine, _) = scene();
    app.world_mut().despawn(back);
    app.world_mut().resource_mut::<View3d>().clip_from_world =
        bevy::math::proj::orthographic(-90., 90., -90., 90., 100., 0.01);
    app.update();
    assert_eq!(
        app.world()
            .get::<DisplayMesh>(front)
            .unwrap()
            .active
            .unwrap()
            .0,
        Level::Two
    );
    app.init_resource::<Uploads>();
    // L1 is still in flight when the first zoom leaves L2.
    let request = app.world().resource::<Assets<Mesh>>().reserve_handle();
    let mut cache = app.world_mut().resource_mut::<DisplayMeshes>();
    cache.requested.insert(fine.id(), request.clone());
    cache.loading.insert(fine.id());
    app.world_mut().resource_mut::<View3d>().clip_from_world =
        bevy::math::proj::orthographic(-20., 20., -20., 20., 100., 0.01);
    (app, front, fine, request)
}

#[test]
fn zoom_waits_on_the_original_without_moving_the_entity_twice() {
    #[cfg(not(target_arch = "wasm32"))]
    let _root = crate::mesh_source::tests::root_guard();
    let (mut app, entity, fine, coarse) = pending_transition();
    let table = app.world().entity(entity).location().table_id;
    let exact = pick(&mut app, 0.6);
    assert_eq!(exact.len(), 1);
    app.update();
    assert_eq!(shown(&app, entity), fine.id());
    assert_eq!(app.world().entity(entity).location().table_id, table);
    assert_eq!(
        app.world().get::<SimplifiedMesh>(entity).unwrap().0.id(),
        fine.id()
    );
    assert_eq!(pick(&mut app, 0.6), exact);
    app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .insert(coarse.id(), Mesh::from(Cuboid::new(0.2, 0.2, 0.2)))
        .unwrap();
    app.update();
    assert_eq!(shown(&app, entity), fine.id());
    app.world_mut()
        .resource_mut::<Uploads>()
        .prepared
        .insert(coarse.id());
    app.update();
    assert_eq!(shown(&app, entity), coarse.id());
    assert_eq!(app.world().entity(entity).location().table_id, table);
    assert_eq!(pick(&mut app, 0.6), exact);
    assert!(!app.world().resource::<DisplayMeshes>().busy());
}

#[test]
fn a_waiting_zoom_releases_picking_overrides_on_selection_or_edit() {
    #[cfg(not(target_arch = "wasm32"))]
    let _root = crate::mesh_source::tests::root_guard();
    for edit in [false, true] {
        let (mut app, entity, fine, coarse) = pending_transition();
        app.update();
        assert_eq!(shown(&app, entity), fine.id());
        assert!(app.world().get::<NoAutoAabb>(entity).is_some());
        let expected = if edit {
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
            replacement.id()
        } else {
            app.world_mut()
                .resource_mut::<View3d>()
                .set_selection(vec![FRONT], Some(FRONT));
            fine.id()
        };
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .insert(coarse.id(), Mesh::from(Cuboid::default()))
            .unwrap();
        app.world_mut()
            .resource_mut::<Uploads>()
            .prepared
            .insert(coarse.id());
        app.update();
        assert_eq!(shown(&app, entity), expected);
        assert!(app.world().get::<NoAutoAabb>(entity).is_none());
        assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
    }
}

#[test]
fn failed_transition_drops_the_temporary_overrides_while_the_view_is_still() {
    #[cfg(not(target_arch = "wasm32"))]
    let _root = crate::mesh_source::tests::root_guard();
    let (mut app, entity, fine, _) = pending_transition();
    app.update();
    assert!(app.world().get::<NoAutoAabb>(entity).is_some());
    // Model the completion of a failed upstream request and a failed local
    // simplification, without moving the camera or changing the source asset.
    let mut cache = app.world_mut().resource_mut::<DisplayMeshes>();
    cache.loading.remove(&fine.id());
    cache.failed.insert(fine.id());
    cache.generate.push_back((fine.id(), Level::One));
    app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .get_mut_untracked(fine.id())
        .unwrap()
        .remove_attribute(Mesh::ATTRIBUTE_NORMAL);
    app.update();
    assert_eq!(shown(&app, entity), fine.id());
    assert!(app.world().get::<NoAutoAabb>(entity).is_none());
    assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
    assert!(!app.world().resource::<DisplayMeshes>().busy());
}

#[test]
fn a_ready_proxy_waits_for_upload_and_never_overwrites_a_late_edit() {
    #[cfg(not(target_arch = "wasm32"))]
    let _root = crate::mesh_source::tests::root_guard();
    let (mut app, entity, fine, coarse) = pending_transition();
    let table = app.world().entity(entity).location().table_id;
    app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .insert(coarse.id(), Mesh::from(Cuboid::default()))
        .unwrap();
    app.update();
    assert_eq!(shown(&app, entity), fine.id());
    assert_eq!(app.world().entity(entity).location().table_id, table);
    let replacement = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::default());
    app.world_mut()
        .entity_mut(entity)
        .insert(Mesh3d(replacement.clone()));
    app.world_mut()
        .resource_mut::<Uploads>()
        .prepared
        .insert(coarse.id());
    app.update();
    assert_eq!(shown(&app, entity), replacement.id());
    assert!(app.world().get::<NoAutoAabb>(entity).is_none());
    assert!(app.world().get::<SimplifiedMesh>(entity).is_none());
    assert!(!app.world().resource::<DisplayMeshes>().busy());
}
