//! 首批空间块只在空视口短暂显示。独立图层不登记业务实体、测量目标或模型树回执。
use super::*;

const MAX_PARTS: usize = 1024;
const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Default)]
pub struct PreviewBudget {
    keys: HashSet<String>,
    parts: usize,
    bytes: u64,
}

pub struct ScenePreview {
    bounds: [f64; 6],
    pieces: Vec<Piece>,
}

struct Piece {
    parent: Transform,
    local: Transform,
    key: String,
    coarse: bool,
}
impl PreviewBudget {
    pub fn stage<'a>(
        &mut self,
        bounds: [f64; 6],
        rows: impl Iterator<Item = &'a ModelRecord>,
    ) -> Option<ScenePreview> {
        let mut pieces = Vec::new();
        for row in rows {
            if self.parts >= MAX_PARTS {
                break;
            }
            for inst in &row.insts {
                if self.parts >= MAX_PARTS {
                    break;
                }
                let key = &inst.geo_hash;
                if inst.is_invalid_tubi
                    || key.is_empty()
                    || key.len() > 128
                    || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    continue;
                }
                let (size, coarse) = scene_hints::get(key).unwrap_or((32 * 1024, false));
                if !self.keys.contains(key) {
                    if self.bytes.saturating_add(size) > MAX_BYTES {
                        continue;
                    }
                    self.bytes += size;
                    self.keys.insert(key.clone());
                }
                self.parts += 1;
                pieces.push(Piece {
                    parent: scene_transform() * row.world_trans,
                    local: inst.transform,
                    key: key.clone(),
                    coarse,
                });
            }
        }
        (!pieces.is_empty()).then_some(ScenePreview { bounds, pieces })
    }
}

#[derive(Default)]
pub(super) struct Layer {
    requested: Option<RefU64>,
    current: Option<RefU64>,
    pub(super) framed: bool,
    bounds: Option<[f64; 6]>,
    pending: VecDeque<Piece>,
    roots: Vec<Entity>,
    material: Option<Handle<StandardMaterial>>,
}
impl Layer {
    pub(super) fn clear(&mut self) {
        self.framed = false;
        self.requested = None;
        self.pending.clear();
        self.bounds = None;
    }
}
impl View3d {
    pub fn preview_tiles(&mut self, target: Option<RefU64>, tiles: Vec<ScenePreview>) {
        let layer = &mut self.load_tracker.preview;
        if target != layer.requested {
            layer.clear();
            layer.requested = target;
        }
        if target.is_some() {
            for tile in tiles {
                layer.bounds = Some(tile.bounds);
                layer.pending.extend(tile.pieces);
            }
        }
    }
}

#[derive(Component)]
pub(super) struct PreviewPart;

#[allow(clippy::too_many_arguments)]
pub(super) fn display(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    assets: Res<AssetServer>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut orbit: ResMut<OrbitCamera>,
    mut camera: Query<(&mut Transform, &mut Projection), With<ViewCamera>>,
    roots: Query<(), With<SceneRoot>>,
    clip: Res<room_clip::RoomClip>,
    holes: Res<virtual_hole::HolePreview>,
    display_meshes: Option<Res<mesh_lod::DisplayMeshes>>,
) {
    if view.load_tracker.preview.requested.is_none() && view.load_tracker.preview.current.is_none()
    {
        return;
    }
    let active = !mesh_lod::exact_required(&view, Some(&clip), Some(&holes))
        && roots.is_empty()
        && view.pending_models.is_empty()
        && !view.is_isolated();
    let lod = mesh_lod::allow_preview(display_meshes.as_deref(), &view);
    let layer = &mut view.load_tracker.preview;
    if !active {
        layer.clear();
    }
    if layer.current != layer.requested {
        for root in layer.roots.drain(..) {
            commands.entity(root).try_despawn();
        }
        layer.current = layer.requested;
        layer.framed = false;
        if let Some([x, y, z, u, v, w]) = layer.bounds
            && let Some((min, max)) = scene_bounds_from_mm(
                [x as f32, y as f32, z as f32],
                [u as f32, v as f32, w as f32],
            )
            && let Ok((mut transform, mut projection)) = camera.single_mut()
        {
            frame_initial_scene_bounds(min, max, &mut orbit, &mut transform, &mut projection);
            layer.framed = true;
        }
    }
    if layer.pending.is_empty() {
        return;
    }
    let material = layer
        .material
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::srgb(0.58, 0.64, 0.68),
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            })
        })
        .clone();
    let started = Instant::now();
    for _ in 0..128 {
        let Some(piece) = layer.pending.pop_front() else {
            break;
        };
        let path = if lod && piece.coarse {
            mesh_source::coarse_path(&piece.key)
        } else {
            mesh_source::asset_path(&piece.key)
        };
        let mesh = assets.load::<Mesh>(path);
        let root = commands
            .spawn((piece.parent, Visibility::Visible))
            .with_children(|c| {
                c.spawn((
                    PreviewPart,
                    Mesh3d(mesh),
                    MeshMaterial3d(material.clone()),
                    piece.local,
                    NotShadowCaster,
                    NotShadowReceiver,
                ));
            })
            .id();
        layer.roots.push(root);
        if started.elapsed() >= Duration::from_millis(2) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_preview_respects_explicit_lod_and_does_not_publish_a_receipt() {
        use crate::mesh_lod::DisplayMeshes;
        use bevy::asset::{AssetApp, AssetPlugin};
        #[cfg(not(target_arch = "wasm32"))]
        let _root = crate::mesh_source::tests::root_guard();
        for (mode, legacy, coarse) in [
            ("", false, false),
            ("", true, true),
            ("lod=off", true, false),
            ("lod=adaptive", true, false),
            ("lod=auto", false, true),
        ] {
            let mut app = App::new();
            let mut view = crate::blank_view();
            view.look.mesh_lod = legacy;
            let tile = ScenePreview {
                bounds: [0.; 6],
                pieces: vec![Piece {
                    parent: Transform::IDENTITY,
                    local: Transform::IDENTITY,
                    key: "preview_sample".into(),
                    coarse: true,
                }],
            };
            view.preview_tiles(Some(plant_ui::RefU64(4)), vec![tile]);
            app.add_plugins((MinimalPlugins, AssetPlugin::default()))
                .init_asset::<Mesh>()
                .insert_resource(Assets::<StandardMaterial>::default())
                .insert_resource(view)
                .insert_resource(OrbitCamera::default())
                .init_resource::<room_clip::RoomClip>()
                .init_resource::<virtual_hole::HolePreview>()
                .insert_resource(DisplayMeshes::for_test(mode))
                .add_systems(Update, crate::scene_preview::display);
            app.update();
            let world = app.world_mut();
            let mut query = world.query_filtered::<&Mesh3d, With<PreviewPart>>();
            let actual = query.single(world).unwrap().0.path().unwrap().to_string();
            let expected = if coarse {
                mesh_source::coarse_path("preview_sample")
            } else {
                mesh_source::asset_path("preview_sample")
            };
            assert_eq!(
                actual,
                expected.to_string(),
                "mode {mode:?}, legacy={legacy}"
            );
            assert!(world.resource::<View3d>().render_states.is_empty());
            world.resource_mut::<View3d>().set_measuring(true);
            app.update();
            assert!(query.iter(app.world()).next().is_none());
        }
    }

    #[test]
    fn stop_releases_preview_without_publishing_model_receipts() {
        let mut view = blank_view();
        let part = Piece {
            parent: Transform::IDENTITY,
            local: Transform::IDENTITY,
            key: "preview_sample".into(),
            coarse: false,
        };
        let tile = ScenePreview {
            bounds: [0.; 6],
            pieces: vec![part],
        };
        view.preview_tiles(Some(RefU64(4)), vec![tile]);
        assert_eq!(view.load_tracker.preview.pending.len(), 1);
        assert!(view.render_states.is_empty());
        assert!(view.stop_scene_load().is_empty());
        assert!(view.load_tracker.preview.pending.is_empty());
        assert!(view.load_tracker.preview.requested.is_none());
    }
}
