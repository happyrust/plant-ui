//! Separate offscreen cameras for historical geometry. Keep the live camera, selection,
//! visibility ledger and model roots intact. Never translate A or B to make them fit.
use super::*;
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
use plant_ui::history::{Controls, Difference, Id, Scene, Side, View};
mod motion;

const LEFT: usize = 2;
const RIGHT: usize = 3;
#[derive(Component)]
struct Lens(Side);
#[derive(Component)]
struct Object {
    side: Side,
    id: Id,
    diff: Difference,
}
#[derive(Component)]
struct Surrounding;
#[derive(Component)]
struct PreviousGeometry;
#[derive(Default, Clone, Copy)]
struct Orbit {
    yaw: f32,
    pitch: f32,
    distance: f32,
    focus: Vec3,
    ortho: Option<f32>,
}
impl Orbit {
    fn from_pose(seed: CameraPose) -> Option<Self> {
        let rotation = Quat::from_array(seed.rotation);
        let focus = Vec3::from_array(seed.focus);
        let distance = Vec3::from_array(seed.position).distance(focus);
        if !rotation.is_finite()
            || !rotation.is_normalized()
            || !distance.is_finite()
            || distance < 0.025
        {
            return None;
        }
        let back = rotation * Vec3::Z;
        Some(Self {
            yaw: back.x.atan2(back.z),
            pitch: back.y.clamp(-1., 1.).asin(),
            distance,
            focus,
            ortho: seed.ortho_height.filter(|h| h.is_finite() && *h > 0.),
        })
    }
    fn frame_bounds(&mut self, lo: Vec3, hi: Vec3, aspect: f32) {
        if !lo.is_finite() || !hi.is_finite() {
            return;
        }
        self.focus = scene_transform().transform_point((lo + hi) * 0.5);
        self.distance = ((hi - lo).length() * MODEL_SCALE * 1.5 / aspect.clamp(0.15, 1.)).max(0.2);
        if self.ortho.is_some() {
            self.ortho = Some(self.distance * 0.85);
        }
    }
    fn fit(&mut self, scene: &Scene, focus: Option<Id>, aspect: f32) {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for frame in scene.a.iter().chain(std::iter::once(&scene.b)) {
            for p in frame.objects() {
                if focus.is_some_and(|id| id != p.id && id != p.unit && !p.ancestors.contains(&id))
                {
                    continue;
                }
                lo = lo.min(Vec3::from_array(p.bounds[0]));
                hi = hi.max(Vec3::from_array(p.bounds[1]));
            }
        }
        self.frame_bounds(lo, hi, aspect);
    }
    fn apply(&mut self, c: Controls, h: f32) -> Transform {
        if let Some([yaw, pitch]) = c.direction {
            self.yaw = yaw;
            self.pitch = pitch;
        }
        if c.toggle_projection {
            let scale = 2. * std::f32::consts::FRAC_PI_8.tan();
            if let Some(span) = self.ortho.take() {
                self.distance = span / scale;
            } else {
                self.ortho = Some(self.distance * scale);
            }
        }
        self.yaw -= c.drag[0] * 0.009;
        self.pitch = (self.pitch + c.drag[1] * 0.009)
            .clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
        let zoom = (-c.zoom * 0.0025).exp();
        if let Some(span) = &mut self.ortho {
            *span = (*span * zoom).clamp(0.001, 1e6);
        } else {
            self.distance = (self.distance * zoom).clamp(0.025, 1e8);
        }
        let rotation = Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(-self.pitch);
        self.focus += rotation
            * Vec3::new(-c.pan[0], c.pan[1], 0.)
            * self.ortho.unwrap_or(self.distance * 0.85)
            / h.max(1.);
        Transform::from_translation(self.focus + rotation * Vec3::Z * self.distance)
            .with_rotation(rotation)
    }
}
#[derive(Default)]
struct Staging {
    assets: HashMap<String, Handle<Mesh>>,
    id: u64,
}
struct Surface {
    camera: Entity,
    image: Handle<Image>,
    texture: egui::TextureId,
}
#[derive(Resource, Default)]
pub struct Renderer {
    anim: motion::Animation,
    desired: Option<Arc<Scene>>,
    live: Option<Arc<Scene>>,
    pub displayed: Option<u64>,
    pub picked: Option<(u64, Side, Id)>,
    pub failed: Option<(u64, String)>,
    staging: Staging,
    targets: Vec<Surface>,
    size: UVec2,
    retired: VecDeque<(u8, Handle<Image>)>,
    meshes: HashMap<String, Handle<Mesh>>,
    palette: Vec<Handle<StandardMaterial>>,
    orbit: Orbit,
    seed: Option<Orbit>,
    hide_changes: bool,
    highlights: HashMap<Id, usize>,
    previous: Option<plant_ui::history::PreviousOutline>,
    ghost_key: Option<(u64, Id, u32)>,
    ghost_count: usize,
    label_center: Option<Vec3>,
    label_key: Option<(u64, Side, Id)>,
    selected_uv: Option<[f32; 2]>,
    ghost_bounds: Option<(Vec3, Vec3)>,
    ghost_meshes: HashMap<String, Handle<Mesh>>,
    // Preserve the user's overview while inspecting the save before a removal.
    movie_orbit: Option<(Id, u32, Orbit)>,
    controls: Controls,
    progress: (usize, usize),
    selection: Option<(Side, Id)>,
    diff_only: bool,
    dirty: bool,
    refresh: bool,
    visible: [bool; 2],
    environment: Vec<(Id, Id, Handle<Mesh>, Transform)>,
}
impl Renderer {
    fn fit_aspect(&self) -> f32 {
        self.controls
            .fit_aspect
            .unwrap_or_else(|| self.size.x.max(1) as f32 / self.size.y.max(1) as f32)
    }
    pub fn movie_status(&self) -> &plant_ui::history::MovieOutput {
        &self.anim.output
    }
    pub fn submit(&mut self, scene: Option<Arc<Scene>>, view: &mut View, refresh: bool) {
        self.anim.input = view.motion;
        self.seed = view.camera_seed.and_then(Orbit::from_pose);
        view.orthographic = self.orbit.ortho.is_some();
        view.camera_rot = Mat3::from_quat(
            Quat::from_rotation_y(self.orbit.yaw) * Quat::from_rotation_x(-self.orbit.pitch),
        )
        .to_cols_array_2d();
        self.dirty |= self.hide_changes != view.hide_changes;
        self.hide_changes = view.hide_changes;
        self.previous = view.outline.ready().cloned();
        view.ghost_count = self.ghost_count;
        view.selected_uv = self
            .label_key
            .filter(|(id, side, selected)| {
                scene.as_ref().is_some_and(|sc| sc.id == *id)
                    && *side == view.side
                    && Some(*selected) == view.selected
            })
            .and(self.selected_uv);
        view.status = self.anim.output.clone();
        self.desired = scene;
        self.refresh |= refresh;
        let select = view.selected.map(|id| (view.side, id));
        self.dirty |= self.selection != select || self.diff_only != view.diff_only;
        self.selection = select;
        self.diff_only = view.diff_only;
        self.visible = [
            view.split || view.side == Side::A,
            view.split || view.side == Side::B,
        ];
        self.controls = std::mem::take(&mut view.controls);
        view.progress = self.progress;
        view.textures = std::array::from_fn(|i| self.targets.get(i).map(|t| t.texture));
    }
    pub fn close(&mut self) {
        self.desired = None;
        self.previous = None;
        self.seed = None;
        self.controls = Controls::default();
        self.picked = None;
        self.failed = None;
    }
}
/// Headless acceptance path runs the same mesh preparation and material systems as the desktop.
/// It does not install a window or a GPU device.
#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[doc(hidden)]
pub fn install_test_renderer(app: &mut App) {
    app.init_asset_loader::<super::MeshLoader>()
        .init_resource::<Renderer>()
        .add_systems(
            Update,
            (prepare, paint, motion::animate, previous_geometry).chain(),
        );
}
pub(super) fn install(app: &mut App) {
    app.init_resource::<Renderer>().add_systems(
        Update,
        (prepare, paint, motion::animate, previous_geometry, interact).chain(),
    );
}
fn retire(r: &mut Renderer, commands: &mut Commands) {
    for t in r.targets.drain(..) {
        commands.entity(t.camera).despawn();
        r.retired.push_back((3, t.image));
    }
}
fn historical_boundary(frame: &plant_ui::history::Frame, id: Id) -> bool {
    frame.tree.room_panels.get(&id).is_some_and(|owners| !owners.is_empty())
}

fn material_index(diff: Difference, selected: bool) -> usize {
    if selected {
        return 4;
    }
    match diff {
        Difference::Same => 0,
        Difference::Added => 1,
        Difference::Deleted => 2,
        Difference::Modified => 3,
    }
}
fn prepare(
    mut commands: Commands,
    mut state: ResMut<Renderer>,
    server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut textures: ResMut<EguiUserTextures>,
    objects: Query<Entity, Or<(With<Object>, With<Surrounding>)>>,
    context: Query<
        (&ModelMesh, &Mesh3d, &GlobalTransform, &InheritedVisibility),
        (Without<Object>, bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>),
    >,
    device: Option<Res<RenderDevice>>,
    volumes: Option<Res<room_clip::RoomVolumeMaterials>>,
    viewer: Option<Res<View3d>>,
) {
    let r = &mut *state;
    for t in &mut r.retired {
        t.0 = t.0.saturating_sub(1)
    }
    while r.retired.front().is_some_and(|v| v.0 == 0) {
        if let Some((_, img)) = r.retired.pop_front() {
            textures.remove_image(&img);
        }
    }
    let Some(scene) = r.desired.clone() else {
        if r.live.is_some() || r.staging.id != 0 || !r.targets.is_empty() {
            for entity in &objects {
                commands.entity(entity).despawn();
            }
            retire(r, &mut commands);
            r.anim = motion::Animation::default();
            r.movie_orbit = None;
            r.live = None;
            r.displayed = None;
            r.staging = Staging::default();
            r.environment.clear();
            r.meshes.clear();
            r.palette.clear();
            r.highlights.clear();
            r.progress = (0, 0);
            r.selection = None;
            r.refresh = false;
        }
        return;
    };
    let max_dim = device
        .as_deref()
        .map_or(4096, |d| d.limits().max_texture_dimension_2d.min(4096));
    let [width, height] = r.controls.size;
    let size = if width > 1 && height > 1 {
        let scale = (max_dim as f32 / width.max(height) as f32).min(1.);
        (Vec2::new(width as f32, height as f32) * scale)
            .round()
            .as_uvec2()
            .max(UVec2::ONE)
    } else if r.targets.is_empty() {
        UVec2::new(720, 540)
    } else {
        r.size
    };
    if r.targets.is_empty() || size != r.size {
        retire(r, &mut commands);
        r.size = size;
        for side in [Side::A, Side::B] {
            let image = images.add(viewport_image(size));
            let texture = textures.add_image(EguiTextureHandle::Strong(image.clone()));
            let camera = commands
                .spawn((
                    Camera3d::default(),
                    Camera {
                        clear_color: ClearColorConfig::Custom(Color::srgb(0.108, 0.157, 0.22)),
                        ..default()
                    },
                    RenderTarget::Image(image.clone().into()),
                    Tonemapping::Linear,
                    Msaa::Off,
                    Projection::Perspective(PerspectiveProjection {
                        far: 1e9,
                        near: 0.005,
                        ..default()
                    }),
                    Transform::default(),
                    Lens(side),
                    RenderLayers::layer(LEFT + side.index()),
                ))
                .id();
            r.targets.push(Surface {
                camera,
                image,
                texture,
            });
        }
    }
    let animate = r.anim.input.enabled && scene.a.is_none();
    if ((r.displayed == Some(scene.id) && r.live.as_ref().is_some_and(|v| v.id == scene.id))
        || animate && r.anim.id == Some(scene.id))
        && !r.refresh
        && (!animate || r.anim.id == Some(scene.id))
    {
        if r.staging.id != scene.id {
            r.staging = Staging::default();
        }
        return;
    }
    if r.staging.id != scene.id {
        r.staging = Staging {
            id: scene.id,
            ..default()
        };
        for f in scene.a.iter().chain(std::iter::once(&scene.b)) {
            for p in f.objects() {
                if p.invalid_tube {
                    continue;
                }
                r.staging.assets.entry(p.mesh.clone()).or_insert_with(|| {
                    r.meshes
                        .get(&p.mesh)
                        .cloned()
                        .unwrap_or_else(|| server.load::<Mesh>(mesh_source::asset_path(&p.mesh)))
                });
            }
        }
    }
    let mut ready = 0;
    for (key, mesh) in &r.staging.assets {
        match server.load_state(mesh.id()) {
            LoadState::Loaded => ready += 1,
            LoadState::Failed(err) => {
                r.failed = Some((
                    scene.id,
                    format!("历史网格 {key} 加载失败，已保留上一帧。{err}"),
                ));
                return;
            }
            _ => {}
        }
    }
    r.progress = (ready, r.staging.assets.len());
    if ready != r.staging.assets.len() {
        return;
    }
    if r.palette.is_empty() {
        for [a, b, c] in [
            [135, 173, 201],
            [16, 185, 129],
            [244, 63, 94],
            [245, 158, 11],
            [255, 170, 46],
            [87, 111, 133],
        ] {
            r.palette.push(materials.add(StandardMaterial {
                base_color: Color::srgb_u8(a, b, c),
                perceptual_roughness: 0.65,
                emissive: Color::srgb_u8(a, b, c).to_linear() * 0.38,
                cull_mode: None,
                double_sided: true,
                ..default()
            }));
        }
    }
    r.highlights.clear();
    if scene.a.is_none() {
        for c in &scene.b.tree.changes {
            let slot = match c.kind.as_str() {
                "added" | "created" | "entered" => 1,
                "metadata" => 7,
                "deleted" | "left" | "tombstone" => continue,
                _ => 3,
            };
            r.highlights.insert(c.refno, slot);
        }
    }
    if r.palette.len() == 6 {
        for (color, alpha) in [
            (Color::srgb_u8(224, 52, 68), 0.43),
            (Color::srgb_u8(45, 139, 239), 1.),
        ] {
            r.palette.push(materials.add(StandardMaterial {
                base_color: color.with_alpha(alpha),
                alpha_mode: if alpha < 1. {
                    AlphaMode::Blend
                } else {
                    AlphaMode::Opaque
                },
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            }));
        }
    }
    if animate {
        motion::begin(
            r,
            scene,
            &mut commands,
            &mut meshes,
            &mut materials,
            &objects,
        );
        return;
    }
    if scene.a.is_some()
        && let Some(previous) = r.live.as_ref().filter(|v| v.a.is_none())
    {
        r.movie_orbit = Some((previous.b.manifest.root, previous.b.sesno(), r.orbit));
    }
    let restore = if scene.a.is_none() {
        r.movie_orbit
            .take()
            .filter(|(id, at, _)| *id == scene.b.manifest.root && *at == scene.b.sesno())
    } else {
        None
    };
    r.anim = motion::Animation::default();
    if let Some((_, _, pose)) = restore {
        r.orbit = pose;
    } else if r.live.is_none() {
        r.orbit = r.seed.unwrap_or(Orbit {
            yaw: 0.65,
            pitch: 0.48,
            distance: 12.,
            ..default()
        });
        if r.seed.is_none() {
            r.orbit.fit(&scene, None, r.fit_aspect());
        }
    } else if r.live.as_ref().is_some_and(|s| {
        s.b.objects().next().is_none() || s.b.manifest.root != scene.b.manifest.root
    }) {
        r.orbit.fit(&scene, None, r.fit_aspect());
    }
    if scene.a.is_some() && (r.refresh || r.live.as_ref().is_none_or(|s| s.a.is_none())) {
        r.environment = context
            .iter()
            .filter(|(_, _, _, v)| v.get())
            .map(|(model, m, tr, _)| {
                (
                    Id(model.refno.0),
                    Id(model.owner.0),
                    m.0.clone(),
                    tr.compute_transform(),
                )
            })
            .collect();
    }
    if scene.a.is_none() {
        r.environment.clear()
    }
    r.refresh = false;
    for entity in &objects {
        commands.entity(entity).despawn();
    }
    if let Some(a) = &scene.a {
        let excluded: HashSet<_> = a
            .units
            .keys()
            .chain(scene.b.units.keys())
            .copied()
            .chain([a.manifest.root, scene.b.manifest.root])
            .collect();
        for (id, owner, mesh, tr) in &r.environment {
            if excluded.contains(id) || excluded.contains(owner) || scene.diff.contains_key(id) {
                continue;
            }
            commands.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(r.palette[5].clone()),
                *tr,
                Surrounding,
                if r.diff_only {
                    Visibility::Hidden
                } else {
                    Visibility::Visible
                },
                RenderLayers::from_layers(&[LEFT, RIGHT]),
                NotShadowCaster,
                NotShadowReceiver,
            ));
        }
    }
    for side in [Side::A, Side::B] {
        if side == Side::A && scene.a.is_none() {
            continue;
        }
        let f = scene.frame(side);
        for p in f.objects() {
            let diff = scene.diff.get(&p.id).copied().unwrap_or_default();
            let world = Mat4::from_cols_array(&p.world);
            let local = Mat4::from_cols_array(&p.local);
            let transform = Transform::from_matrix(scene_transform().to_matrix() * world * local);
            let mesh = if p.invalid_tube {
                meshes.add(invalid_tubi_fallback_line_mesh(
                    (world * local).z_axis.truncate().length(),
                ))
            } else {
                r.staging.assets[&p.mesh].clone()
            };
            if !p.invalid_tube && let Some(materials) = volumes.as_deref()
                && historical_boundary(f, p.id)
            {
                let style = viewer.as_ref().map(|v| v.room_style()).unwrap_or_default();
                let root = commands.spawn((
                    transform, Visibility::Visible,
                    Object {side,id:p.id,diff},
                    MeshMaterial3d(r.palette[0].clone()),
                )).id();
                let outline = meshes.get(&mesh).and_then(room_clip::PanelOutline::of);
                if style.front != 0 || style.back != 0 {
                    for mat in [&materials.back,&materials.front] {
                        commands.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(mat.clone()), ChildOf(root),
                            RenderLayers::layer(LEFT+side.index()), NotShadowCaster, NotShadowReceiver));
                    }
                }
                if style.edges && let Some(lines)=outline.and_then(|o|o.lines) {
                    commands.spawn((Mesh3d(meshes.add(lines)),MeshMaterial3d(materials.edges.clone()),
                        ChildOf(root),RenderLayers::layer(LEFT+side.index()), NotShadowCaster,NotShadowReceiver));
                }
                continue;
            }
            commands.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(
                    r.palette[material_index(diff, r.selection == Some((side, p.id)))].clone(),
                ),
                transform,
                if r.diff_only
                    && scene.a.is_some()
                    && diff == Difference::Same
                    && r.selection != Some((side, p.id))
                {
                    Visibility::Hidden
                } else {
                    Visibility::Visible
                },
                Object {
                    side,
                    id: p.id,
                    diff,
                },
                RenderLayers::layer(LEFT + side.index()),
                NotShadowCaster,
                NotShadowReceiver,
            ));
        }
    }
    r.meshes = std::mem::take(&mut r.staging.assets);
    r.staging = Staging::default();
    r.displayed = Some(scene.id);
    r.live = Some(scene);
    r.dirty = true;
}
fn paint(
    mut state: ResMut<Renderer>,
    mut models: Query<(
        &Object,
        &mut Visibility,
        &mut MeshMaterial3d<StandardMaterial>,
    )>,
    mut surroundings: Query<&mut Visibility, (With<Surrounding>, Without<Object>)>,
) {
    let r = &mut *state;
    if r.anim.input.enabled && !r.anim.done {
        return;
    }
    if !r.dirty || r.palette.is_empty() {
        return;
    }
    let only = r.diff_only && r.live.as_ref().is_some_and(|v| v.a.is_some());
    for (obj, mut vis, mut mat) in &mut models {
        let selected = r.selection == Some((obj.side, obj.id));
        *vis = if only && obj.diff == Difference::Same && !selected {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
        let index = if !r.hide_changes && !selected && obj.diff == Difference::Same {
            r.highlights.get(&obj.id).copied().unwrap_or_default()
        } else {
            material_index(obj.diff, selected)
        };
        mat.0 = r.palette[index].clone();
    }
    if !r.anim.input.enabled {
        for mut vis in &mut surroundings {
            *vis = if only {
                Visibility::Hidden
            } else {
                Visibility::Visible
            }
        }
    }
    r.dirty = false;
}
/// Ghost meshes never carry Object or ModelMesh. Their lifetime is restricted to
/// a single selected deletion on one committed snapshot, even across a late read.
fn previous_geometry(
    mut commands: Commands,
    mut state: ResMut<Renderer>,
    server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    old: Query<Entity, With<PreviousGeometry>>,
) {
    let r = &mut *state;
    let request = r
        .previous
        .as_ref()
        .filter(|o| {
            let (scene, selected, _) = o.key();
            r.selection == Some((Side::B, selected))
                && r.displayed == Some(scene)
                && r.live.as_ref().is_some_and(|s| s.id == scene)
                && r.desired.as_ref().is_some_and(|s| s.id == scene)
        })
        .cloned();
    let key = request.as_ref().map(|o| o.key());
    if r.ghost_key == key {
        return;
    }
    for e in &old {
        commands.entity(e).despawn();
    }
    r.ghost_key = key;
    r.ghost_meshes.clear();
    r.ghost_count = 0;
    r.ghost_bounds = None;
    let Some(outline) = request else {
        return;
    };
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for p in outline.objects() {
        let mat = Mat4::from_cols_array(&p.world) * Mat4::from_cols_array(&p.local);
        let mesh = if p.invalid_tube {
            meshes.add(invalid_tubi_fallback_line_mesh(
                mat.z_axis.truncate().length(),
            ))
        } else {
            r.ghost_meshes
                .entry(p.mesh.clone())
                .or_insert_with(|| server.load::<Mesh>(mesh_source::asset_path(&p.mesh)))
                .clone()
        };
        commands.spawn((
            PreviousGeometry,
            Mesh3d(mesh),
            MeshMaterial3d(r.palette[6].clone()),
            Transform::from_matrix(scene_transform().to_matrix() * mat),
            Visibility::Visible,
            RenderLayers::layer(RIGHT),
            NotShadowCaster,
            NotShadowReceiver,
        ));
        lo = lo.min(p.bounds[0].into());
        hi = hi.max(p.bounds[1].into());
        r.ghost_count += 1;
    }
    if r.ghost_count > 0 {
        r.ghost_bounds = Some((lo, hi));
    }
}

fn interact(
    mut state: ResMut<Renderer>,
    mut lenses: Query<(
        &Lens,
        &mut Camera,
        &mut Transform,
        &GlobalTransform,
        &mut Projection,
    )>,
    objects: Query<&Object>,
    mut cast: MeshRayCast,
) {
    let r = &mut *state;
    let Some(scene) = r.live.clone() else { return };
    let aspect = r.fit_aspect();
    let c = std::mem::take(&mut r.controls);
    if c.focus.is_some()
        && let Some((lo, hi)) = r.ghost_bounds
    {
        r.orbit.frame_bounds(lo, hi, aspect);
    } else if c.focus.is_some() || c.fit {
        r.orbit.fit(&scene, c.focus, aspect);
    }
    let pose = r.orbit.apply(c, r.size.y as f32);
    // The two cameras share the same field of view. Project the focus centre into the overview.
    let key = r.selection.map(|(side, id)| (scene.id, side, id));
    if key != r.label_key {
        r.label_key = key;
        r.label_center = r.selection.and_then(|(side, id)| {
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for p in scene
                .frame(side)
                .objects()
                .filter(|p| p.id == id || p.unit == id || p.ancestors.contains(&id))
            {
                lo = lo.min(p.bounds[0].into());
                hi = hi.max(p.bounds[1].into());
            }
            (lo.is_finite() && hi.is_finite())
                .then(|| scene_transform().transform_point((lo + hi) * 0.5))
        });
    }
    let project = |center: Vec3| {
        let offset = pose.rotation.inverse() * (center - pose.translation);
        let h = r.orbit.ortho.map_or_else(
            || -offset.z * std::f32::consts::FRAC_PI_8.tan(),
            |span| span * 0.5,
        );
        if h <= 0.0001 || offset.z >= 0. {
            return None;
        }
        let aspect = r.size.x.max(1) as f32 / r.size.y.max(1) as f32;
        let uv = [
            0.5 + offset.x / (2. * h * aspect),
            0.5 - offset.y / (2. * h),
        ];
        uv.iter().all(|v| (0.0..=1.).contains(v)).then_some(uv)
    };
    r.anim.output.center = r.anim.center.and_then(project);
    r.selected_uv = r
        .label_center
        .or_else(|| {
            r.ghost_bounds
                .map(|(lo, hi)| scene_transform().transform_point((lo + hi) * 0.5))
        })
        .and_then(project);
    for (lens, mut camera, mut tr, global, mut projection) in &mut lenses {
        camera.clear_color = ClearColorConfig::Custom(Color::srgba(0., 0., 0., 0.));
        if let (Projection::Orthographic(p), Some(span)) = (&mut *projection, r.orbit.ortho) {
            p.scale = span;
        } else {
            set_projection(&mut projection, r.orbit.ortho);
        }
        camera.is_active = r.visible[lens.0.index()] && (lens.0 == Side::B || scene.a.is_some());
        *tr = pose;
        if let Some((side, uv)) = c.pick
            && side == lens.0
            && camera.is_active
            && let Some(size) = camera.logical_viewport_size()
            && let Ok(ray) = camera.viewport_to_world(global, Vec2::from_array(uv) * size)
        {
            let matches = |entity| objects.get(entity).is_ok_and(|o| o.side == side);
            let settings = MeshRayCastSettings::default()
                .with_visibility(RayCastVisibility::Visible)
                .with_filter(&matches);
            if let Some((entity, _)) = cast.cast_ray(ray, &settings).first()
                && let Ok(o) = objects.get(*entity)
            {
                r.picked = Some((scene.id, side, o.id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plant_ui::history::{Frame, Manifest, Pin, Primitive, Scope, Unit};
    fn frame(sesno: u32, shift: f32) -> Arc<Frame> {
        let id = Id(42);
        Arc::new(Frame {
            manifest: Arc::new(Manifest {
                root: id,
                pin: Pin {
                    archive_sesno: None,
                    dbnum: 8000,
                    sesno,
                    revision: "local".into(),
                },
                sources: default(),
                exists: true,
                units: vec![],
                threshold: 20,
            }),
            tree: default(),
            scope: Scope::Own,
            metrics: default(),
            units: [(
                id,
                Arc::new(Unit {
                    key: format!("{sesno}"),
                    primitives: vec![Primitive {
                        id,
                        unit: id,
                        mesh: "test".into(),
                        world: Mat4::from_translation(Vec3::X * shift).to_cols_array(),
                        local: Mat4::IDENTITY.to_cols_array(),
                        bounds: [[shift, 0., 0.], [shift + 100., 100., 100.]],
                        invalid_tube: true,
                        ancestors: vec![],
                    }],
                }),
            )]
            .into(),
        })
    }
    #[test]
    fn historical_boundaries_are_local_to_the_pinned_side() {
        let mut a = frame(1217, 0.);
        let b = frame(1219, 1.);
        let tree = Arc::make_mut(&mut Arc::make_mut(&mut a).tree);
        tree.room_panels.insert(Id(42), vec![Id(11)]);
        assert!(historical_boundary(&a,Id(42)));
        assert!(!historical_boundary(&b,Id(42)));
        assert!(!historical_boundary(&a,Id(43)));
    }

    #[test]
    fn valid_live_camera_keeps_projection_and_zoom_while_invalid_seeds_fall_back() {
        let seed = CameraPose {
            position: [0., 0., 12.],
            focus: [0.; 3],
            rotation: Quat::IDENTITY.to_array(),
            ortho_height: Some(5.),
        };
        let mut orbit = Orbit::from_pose(seed).unwrap();
        assert_eq!(
            orbit
                .apply(Controls::default(), 600.)
                .translation
                .to_array(),
            seed.position
        );
        orbit.apply(
            Controls {
                zoom: 120.,
                ..default()
            },
            600.,
        );
        assert!(orbit.ortho.unwrap() < 5.);
        assert_eq!(orbit.distance, 12.);
        orbit.apply(
            Controls {
                toggle_projection: true,
                ..default()
            },
            600.,
        );
        assert!(orbit.ortho.is_none());
        assert!(
            Orbit::from_pose(CameraPose {
                position: [f32::NAN; 3],
                ..seed
            })
            .is_none()
        );
    }

    #[test]
    fn selected_removal_uses_only_its_physical_predecessor_and_is_not_pickable() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()));
        app.init_asset::<Image>()
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_resource::<EguiUserTextures>()
            .init_resource::<Renderer>()
            .add_systems(
                Update,
                (prepare, paint, motion::animate, previous_geometry).chain(),
            );
        let mut current = frame(645, 0.);
        let f = Arc::make_mut(&mut current);
        f.units.clear();
        let tree = Arc::make_mut(&mut f.tree);
        tree.previous = Some(644);
        tree.changes.push(plant_ui::history::Change {
            refno: Id(42),
            name: None,
            noun: "BRAN".into(),
            kind: "deleted".into(),
            before_owner: None,
            after_owner: None,
            attributes: vec![],
            source_dbnum: None,
        });
        let scene = Arc::new(Scene::new(10, None, current));
        let mut v = View {
            selected: Some(Id(42)),
            ..default()
        };
        for (at, count) in [(643, 0), (644, 1), (643, 0)] {
            v.outline = plant_ui::history::OutlineState::resolve(&scene, Id(42), frame(at, 200.));
            app.world_mut()
                .resource_mut::<Renderer>()
                .submit(Some(scene.clone()), &mut v, false);
            app.update();
            let w = app.world_mut();
            assert_eq!(w.resource::<Renderer>().ghost_count, count);
            assert_eq!(w.query::<&Object>().iter(w).count(), 0);
            assert_eq!(w.query::<&PreviousGeometry>().iter(w).count(), count);
        }
    }

    #[test]
    fn split_uses_shared_design_space_and_distinct_layers() {
        let scene = Scene::new(1, Some(frame(1217, 498500.)), frame(1219, 501500.));
        let mut camera = Orbit::default();
        camera.fit(&scene, None, 1.0);
        assert!((camera.focus.x - 5000.5).abs() < 0.01);
        assert!(camera.distance > 30.);
        let pose = camera.apply(
            Controls {
                drag: [11., 21.],
                zoom: 4.,
                ..default()
            },
            600.,
        );
        assert!(pose.translation.is_finite());
        assert_eq!(scene.frame(Side::A).sesno(), 1217);
        assert_eq!(scene.frame(Side::B).sesno(), 1219);
        assert!(!RenderLayers::layer(LEFT).intersects(&RenderLayers::layer(RIGHT)));
        assert!(!RenderLayers::layer(LEFT).intersects(&selection_outline::selected_layers()));
    }
    #[test]
    fn desktop_scene_commit_switch_and_exit_do_not_replace_live_roots() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()));
        app.init_asset::<Image>()
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_resource::<EguiUserTextures>()
            .init_resource::<Renderer>()
            .add_systems(Update, (prepare, paint, motion::animate).chain());
        let live = app.world_mut().spawn(SceneRoot).id();
        for (id, visibility) in [(81, InheritedVisibility::VISIBLE), (82, InheritedVisibility::HIDDEN)] {
            app.world_mut().spawn((
                ModelMesh {
                    edges: true,
                    refno: RefU64(id),
                    owner: RefU64(80),
                    line: false,
                    room_shell: false,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [255; 4],
                },
                Mesh3d::default(),
                GlobalTransform::IDENTITY,
                visibility,
                bevy::ecs::entity_disabling::Disabled,
            ));
        }
        let scene = Arc::new(Scene::new(1, Some(frame(221, 0.)), frame(222, 3000.)));
        let mut view = View {
            split: true,
            side: Side::B,
            selected: Some(Id(42)),
            ..default()
        };
        view.controls.size = [480, 360];
        app.world_mut()
            .resource_mut::<Renderer>()
            .submit(Some(scene.clone()), &mut view, false);
        app.update();
        let world = app.world_mut();
        assert_eq!(world.resource::<Renderer>().displayed, Some(1));
        let background = &world.resource::<Renderer>().environment;
        assert_eq!(background.len(), 1);
        assert_eq!(background[0].0, Id(81));
        assert_eq!(world.query::<&Lens>().iter(world).count(), 2);
        let mut query = world.query::<(
            &Object,
            &Transform,
            &RenderLayers,
            &MeshMaterial3d<StandardMaterial>,
        )>();
        let mut found = 0;
        for (object, tr, layers, mat) in query.iter(world) {
            let b = object.side == Side::B;
            assert!((tr.translation.x - if b { 30. } else { 0. }).abs() < 0.001);
            assert_eq!(layers, &RenderLayers::layer(if b { RIGHT } else { LEFT }));
            assert_eq!(
                mat.0,
                world.resource::<Renderer>().palette[if b { 4 } else { 3 }]
            );
            found += 1;
        }
        assert_eq!(found, 2);
        view.split = false;
        app.world_mut().resource_mut::<Renderer>().submit(
            Some(Arc::new(Scene::new(2, None, scene.b.clone()))),
            &mut view,
            false,
        );
        app.update();
        let world = app.world_mut();
        assert_eq!(world.query::<&Object>().iter(world).count(), 1);
        world.resource_mut::<Renderer>().close();
        for _ in 0..5 {
            app.update();
        }
        let world = app.world_mut();
        assert!(world.get::<SceneRoot>(live).is_some());
        assert_eq!(world.query::<&Object>().iter(world).count(), 0);
        assert_eq!(world.query::<&Lens>().iter(world).count(), 0);
        let renderer = world.resource::<Renderer>();
        assert!(
            renderer.retired.is_empty() && renderer.targets.is_empty() && renderer.live.is_none()
        );
    }
}
