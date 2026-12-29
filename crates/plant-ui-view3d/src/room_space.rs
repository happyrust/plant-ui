//! Virtual rooms are a presentation of registered boundaries, not all PANE records.
//! Normal rooms follow ModelRoot visibility. Focus owns its separate clipping geometry.
use super::room_clip::{PanelOutline, RoomVolumeMaterials};
use super::{ModelMesh, ModelPickTarget, ModelRoot, View3d, fallback_line_material, mesh_lod};
use aios_core::RefU64;
use bevy::{
    light::{NotShadowCaster, NotShadowReceiver},
    prelude::*,
};
use plant_ui::room_space::{RoomAppearance, RoomSpaceRegistry};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Default)]
pub(super) struct SpaceState {
    registry: Arc<RoomSpaceRegistry>,
    preferred: Option<RefU64>,
    focus: Option<(RefU64, String)>,
    style: RoomAppearance,
    dirty: bool,
    label: Option<(String, [f32; 3])>,
    current_name: Option<String>,
    selected_room: Option<RefU64>,
}

impl View3d {
    pub fn sync_room_spaces(
        &mut self,
        registry: &Arc<RoomSpaceRegistry>,
        preferred: Option<RefU64>,
        focus: Option<(RefU64, String)>,
        style: RoomAppearance,
    ) {
        let s = &mut self.spaces;
        if !Arc::ptr_eq(&s.registry, registry) {
            s.registry = registry.clone();
            s.dirty = true;
            self.pick_revision = self.pick_revision.wrapping_add(1);
        }
        s.preferred = preferred;
        s.focus = focus;
        s.style = style.normalized();
    }

    pub(super) fn room_style(&self) -> RoomAppearance {
        self.spaces.style
    }

    pub fn room_space_label(&self) -> Option<(String, [f32; 3])> {
        self.spaces.label.clone()
    }
}

// Drawing options for the separate, non-pickable focus layer; never turn off its solid.
#[derive(Component)]
pub(super) struct FocusPart(pub bool);

#[derive(Component)]
pub(super) struct Boundary {
    panel: RefU64,
    parent: Entity,
    node: Entity,
    pick: ModelPickTarget,
    visibility: Visibility,
    original: Handle<Mesh>,
    mirror: bool,
    faces: [Entity; 2],
    edge: Option<Entity>,
    pending: bool,
    applied: Option<(bool, bool, bool)>,
}

#[derive(Default)]
pub(super) struct State {
    style: Option<RoomAppearance>,
    inactive: Handle<StandardMaterial>,
    outlines: HashMap<AssetId<Mesh>, (Option<Handle<Mesh>>, bool, Arc<[Segment]>)>,
}

fn current(visible: &HashSet<RefU64>, preferred: Option<RefU64>) -> Option<RefU64> {
    preferred.filter(|id| visible.contains(id)).or_else(|| {
        if visible.len() == 1 {
            visible.iter().next().copied()
        } else {
            None
        }
    })
}

fn visible(v: bool) -> Visibility {
    if v {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

fn refresh_materials(
    style: RoomAppearance,
    handles: &RoomVolumeMaterials,
    assets: &mut Assets<StandardMaterial>,
) {
    for (h, amount) in [(&handles.front, style.front), (&handles.back, style.back)] {
        if let Some(mut mat) = assets.get_mut(h) {
            mat.base_color =
                Color::srgba_u8(67, 191, 197, ((u16::from(amount) * 255 + 50) / 100) as u8);
        }
    }
}

/// Only inspect newly spawned geometry, except on a registry replacement.
pub(super) fn classify(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    materials: Res<RoomVolumeMaterials>,
    candidates: Query<
        (
            Entity,
            &ModelMesh,
            &ModelPickTarget,
            &ChildOf,
            &Transform,
            &Visibility,
            &mesh_lod::DisplayMesh,
        ),
        Without<Boundary>,
    >,
    added: Query<Entity, Added<ModelMesh>>,
    roots: Query<&Transform, With<ModelRoot>>,
    present: Query<(Entity, &Boundary)>,
) {
    let dirty = view.spaces.dirty;
    if dirty {
        view.spaces.dirty = false;
    }
    let registry = &view.spaces.registry;
    if dirty {
        for (id, b) in &present {
            if !registry.rooms.contains_key(&b.panel) {
                commands.entity(b.node).try_despawn();
                commands
                    .entity(id)
                    .remove::<Boundary>()
                    .insert((b.pick.clone(), b.visibility));
            }
        }
    }
    if registry.rooms.is_empty() {
        return;
    }
    let mut attach = |(id, model, pick, parent, tr, old, source): (
        Entity,
        &ModelMesh,
        &ModelPickTarget,
        &ChildOf,
        &Transform,
        &Visibility,
        &mesh_lod::DisplayMesh,
    )| {
        if !registry.rooms.contains_key(&model.refno) {
            return;
        }
        let Ok(root) = roots.get(parent.parent()) else {
            return;
        };
        let node = commands
            .spawn((*tr, Visibility::Inherited, ChildOf(parent.parent())))
            .id();
        let faces = [&materials.back, &materials.front].map(|material| {
            commands
                .spawn((
                    Mesh3d(source.original.clone()),
                    MeshMaterial3d(material.clone()),
                    NotShadowCaster,
                    NotShadowReceiver,
                    Visibility::Hidden,
                    ChildOf(node),
                ))
                .id()
        });
        commands.entity(id).remove::<ModelPickTarget>().insert((
            Visibility::Hidden,
            Boundary {
                panel: model.refno,
                parent: parent.parent(),
                node,
                pick: pick.clone(),
                visibility: *old,
                original: source.original.clone(),
                mirror: (root.scale * tr.scale).element_product() < 0.,
                faces,
                edge: None,
                pending: true,
                applied: None,
            },
        ));
    };
    if dirty {
        for item in &candidates {
            attach(item);
        }
    } else {
        for id in &added {
            if let Ok(item) = candidates.get(id) {
                attach(item);
            }
        }
    }
}

pub(super) fn sync(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    mut state: Local<State>,
    materials: Res<RoomVolumeMaterials>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
    roots: Query<&Visibility, With<ModelRoot>>,
    mut parts: Query<(&FocusPart, &mut Visibility), Without<ModelRoot>>,
    mut boundaries: Query<&mut Boundary>,
) {
    let style = view.spaces.style;
    if state.style != Some(style) {
        refresh_materials(style, &materials, &mut mats);
        if state.style.is_none() {
            let mut m = fallback_line_material(Color::srgba_u8(80, 154, 161, 115));
            m.alpha_mode = AlphaMode::Blend;
            state.inactive = mats.add(m);
        }
        state.style = Some(style);
    }
    for (part, mut vis) in &mut parts {
        let desired = visible(if part.0 {
            style.edges
        } else {
            style.front != 0 || style.back != 0
        });
        if *vis != desired {
            *vis = desired;
        }
    }
    if boundaries.is_empty() && view.spaces.focus.is_none() {
        state.outlines.clear();
        if view.spaces.current_name.is_some() || view.spaces.label.is_some() {
            view.spaces.label = None;
            view.spaces.current_name = None;
            view.spaces.selected_room = None;
        }
        return;
    }
    let reg = &view.spaces.registry;
    let focus = view
        .spaces
        .focus
        .as_ref()
        .filter(|_| view.room_frame_bounds.is_some());
    let mut shown = HashSet::new();
    let mut live = HashSet::new();
    for b in boundaries.iter() {
        live.insert(b.original.id());
        if roots.get(b.parent).is_ok_and(|v| *v != Visibility::Hidden)
            && let Some(owners) = reg.rooms.get(&b.panel)
        {
            shown.extend(owners.iter().copied());
        }
    }
    state.outlines.retain(|k, _| live.contains(k));
    let active = focus
        .map(|p| p.0)
        .or_else(|| current(&shown, view.spaces.preferred));
    for mut b in &mut boundaries {
        let owners = reg.rooms.get(&b.panel);
        let highlight = active.is_some_and(|r| owners.is_some_and(|ids| ids.contains(&r)));
        let duplicate = focus.is_some() && highlight;
        let enabled = roots.get(b.parent).is_ok_and(|v| *v != Visibility::Hidden) && !duplicate;
        if b.pending
            && enabled
            && let Some(mesh) = meshes.get(&b.original)
        {
            let key = b.original.id();
            let (edge, inward, segments) = if let Some(found) = state.outlines.get(&key) {
                found.clone()
            } else {
                let item = PanelOutline::of(mesh)
                    .map(|o| (o.lines.map(|m| meshes.add(m)), o.inward, o.strokes))
                    .unwrap_or_default();
                state.outlines.insert(key, item.clone());
                item
            };
            b.pending = false;
            if inward != b.mirror {
                commands
                    .entity(b.faces[0])
                    .insert(MeshMaterial3d(materials.front.clone()));
                commands
                    .entity(b.faces[1])
                    .insert(MeshMaterial3d(materials.back.clone()));
            }
            if let Some(edge) = edge {
                b.edge = Some(
                    commands
                        .spawn((
                            Stroke::new(segments, edge.clone(), highlight),
                            Mesh3d(edge),
                            NotShadowCaster,
                            NotShadowReceiver,
                            ChildOf(b.node),
                        ))
                        .id(),
                );
            }
            b.applied = None;
        }
        let fill = enabled && highlight && (style.front != 0 || style.back != 0);
        let edges = enabled && style.edges;
        let desired = (fill, edges, highlight);
        if b.applied != Some(desired) {
            for id in b.faces {
                commands.entity(id).insert(visible(fill));
            }
            if let Some(edge) = b.edge {
                let handle = if highlight {
                    &materials.edges
                } else {
                    &state.inactive
                };
                commands.entity(edge).insert((
                    visible(edges),
                    MeshMaterial3d(handle.clone()),
                    ActiveEdge(highlight && enabled),
                ));
            }
            b.applied = Some(desired);
        }
    }
    let name = active.map(|r| focus.map(|(_, n)| n.clone()).unwrap_or_else(|| reg.name(r)));
    let selected = active.filter(|&r| {
        view.primary
            .is_some_and(|id| reg.room_for(id, Some(r)) == Some(r))
    });
    if view.spaces.current_name != name || view.spaces.selected_room != selected {
        view.spaces.current_name = name;
        view.spaces.selected_room = selected;
    }
}

// Only the foreground room gets screen-width ribbons. All other rooms share cached line lists.
// Geometry remains in the scene depth buffer's coordinate system, not an egui overlay.
#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub a: Vec3,
    pub b: Vec3,
    pub normals: [Vec3; 2],
}

#[derive(Component)]
pub(super) struct ActiveEdge(bool);

#[derive(Component)]
pub(super) struct Stroke {
    lines: Arc<[Segment]>,
    simple: Handle<Mesh>,
    ribbon: Option<Handle<Mesh>>,
    last: Option<(Mat4, UVec2, bool)>,
    anchor: Option<(f32, Vec3)>,
    focused: bool,
}
impl Stroke {
    pub(super) fn new(lines: Arc<[Segment]>, simple: Handle<Mesh>, focused: bool) -> Self {
        Self {
            lines,
            simple,
            ribbon: None,
            last: None,
            anchor: None,
            focused,
        }
    }
}

// Clip homogeneous endpoints before the perspective divide, including segments crossing the eye.
fn clip_line(mut a: Vec4, mut b: Vec4) -> Option<(Vec3, Vec3)> {
    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    for plane in [
        Vec4::W - Vec4::X,
        Vec4::W + Vec4::X,
        Vec4::W - Vec4::Y,
        Vec4::W + Vec4::Y,
        Vec4::Z,
        Vec4::W - Vec4::Z,
    ] {
        let (u, v) = (a.dot(plane), b.dot(plane));
        if u < 0. && v < 0. {
            return None;
        }
        if u < 0. {
            a = a.lerp(b, u / (u - v));
        } else if v < 0. {
            b = b.lerp(a, v / (v - u));
        }
    }
    (a.w > 1e-6 && b.w > 1e-6).then(|| (a.truncate() / a.w, b.truncate() / b.w))
}

fn make_ribbons(
    lines: &[Segment],
    clip: Mat4,
    size: UVec2,
    selected: bool,
) -> (Mesh, Option<(f32, Vec3)>) {
    let mut pos = Vec::<[f32; 3]>::new();
    let mut colors = Vec::<[f32; 4]>::new();
    let inv = clip.inverse();
    let pixels = size.as_vec2().max(Vec2::ONE) * 0.5;
    let mut anchor: Option<(f32, Vec3)> = None;
    let near = if selected {
        Color::srgb_u8(2, 173, 187)
    } else {
        Color::srgb_u8(22, 125, 137)
    };
    let far = Color::srgba_u8(64, 143, 154, 176);
    for e in lines {
        let Some((a, b)) = clip_line(clip * e.a.extend(1.), clip * e.b.extend(1.)) else {
            continue;
        };
        let delta = (b - a).truncate() * pixels;
        let len = delta.length();
        if len < 0.4 {
            continue;
        }
        // Reverse Z: increasing projected depth points towards the observer.
        let mid = (a + b) * 0.5;
        let local_mid = inv.project_point3(mid);
        let toward = inv.project_point3(mid + Vec3::Z * (mid.z * 0.1).max(1e-7)) - local_mid;
        let rear = e.normals.iter().all(|n| n.dot(toward) < 0.);
        let score =
            mid.truncate().distance_squared(Vec2::new(0.42, -0.18)) + if rear { 1. } else { 0. };
        if local_mid.is_finite() && anchor.as_ref().is_none_or(|(s, _)| score < *s) {
            anchor = Some((score, local_mid));
        }
        let width = if rear {
            1.1
        } else if selected {
            2.3
        } else {
            1.5
        };
        let offset = (delta.perp() / len * width * 0.5 / pixels).extend(0.);
        let color = if rear { far } else { near }.to_linear().to_f32_array();
        let mut start = 0.;
        while start < len {
            let finish = if rear {
                (start + 5.0_f32).min(len)
            } else {
                len
            };
            let (p, q) = (a.lerp(b, start / len), a.lerp(b, finish / len));
            let corners = [
                p - offset,
                p + offset,
                q + offset,
                p - offset,
                q + offset,
                q - offset,
            ]
            .map(|x| inv.project_point3(x));
            if corners.iter().all(|v| v.is_finite()) {
                pos.extend(corners.map(|v| v.to_array()));
                colors.extend([color; 6]);
            }
            if !rear {
                break;
            }
            start += 9.;
        }
    }
    let normals = vec![[0., 1., 0.]; pos.len()];
    let mesh = Mesh::new(
        super::PrimitiveTopology::TriangleList,
        super::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    (mesh, anchor)
}

pub(super) fn project(
    mut view: ResMut<View3d>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut line_mat: Local<Option<Handle<StandardMaterial>>>,
    mut strokes: Query<(
        &mut Stroke,
        &GlobalTransform,
        Option<&ActiveEdge>,
        &mut Mesh3d,
        &mut MeshMaterial3d<StandardMaterial>,
    )>,
) {
    if strokes.is_empty() {
        if view.spaces.label.is_some() {
            view.spaces.label = None;
        }
        return;
    }
    let mut best: Option<(f32, Vec3)> = None;
    for (mut stroke, world, active, mut handle, mut material) in &mut strokes {
        if !active.map_or(stroke.focused, |a| a.0)
            || (!view.spaces.style.edges && !view.spaces.style.label)
        {
            if stroke.last.take().is_some() {
                handle.0 = stroke.simple.clone();
                stroke.ribbon = None;
                stroke.anchor = None;
            }
            continue;
        }
        let transform = world.to_matrix();
        let clip = view.clip_from_world * transform;
        if !clip.is_finite() || clip.determinant() == 0. {
            continue;
        }
        let key = (clip, view.size, view.spaces.selected_room.is_some());
        if stroke.last != Some(key) {
            let (mesh, anchor) = make_ribbons(&stroke.lines, key.0, key.1, key.2);
            stroke.anchor = anchor.map(|(score, p)| (score, transform.transform_point3(p)));
            stroke.last = Some(key);
            if mesh.count_vertices() > 0 {
                if let Some(existing) = &stroke.ribbon {
                    if let Some(mut target) = meshes.get_mut(existing) {
                        *target = mesh;
                    }
                } else {
                    stroke.ribbon = Some(meshes.add(mesh));
                }
            } else {
                stroke.ribbon = None;
                handle.0 = stroke.simple.clone();
            }
        }
        if let Some(ribbon) = &stroke.ribbon {
            if handle.0 != *ribbon {
                handle.0 = ribbon.clone();
            }
            let m = line_mat.get_or_insert_with(|| {
                mats.add(StandardMaterial {
                    unlit: true,
                    cull_mode: None,
                    alpha_mode: AlphaMode::Blend,
                    depth_bias: 0.7,
                    ..default()
                })
            });
            if material.0 != *m {
                material.0 = m.clone();
            }
        }
        if let Some((score, p)) = stroke.anchor
            && best.as_ref().is_none_or(|(s, _)| score < *s)
        {
            best = Some((score, p));
        }
    }
    let label = if view.spaces.style.label {
        view.spaces
            .current_name
            .as_ref()
            .zip(best)
            .map(|(name, (_, p))| (name.clone(), (p * super::MM_PER_WORLD).to_array()))
    } else {
        None
    };
    if view.spaces.label != label {
        view.spaces.label = label;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ribbons_keep_screen_width_dash_rear_edges_and_clip() {
        let line = Segment {
            a: Vec3::new(-0.5, 0., 0.5),
            b: Vec3::new(0.5, 0., 0.5),
            normals: [Vec3::Z; 2],
        };
        let (solid, anchor) = make_ribbons(&[line], Mat4::IDENTITY, UVec2::new(800, 600), false);
        assert_eq!(solid.count_vertices(), 6);
        assert!(anchor.unwrap().1.distance(Vec3::new(0., 0., 0.5)) < 0.001);
        let (dashes, _) = make_ribbons(
            &[Segment {
                normals: [-Vec3::Z; 2],
                ..line
            }],
            Mat4::IDENTITY,
            UVec2::new(800, 600),
            false,
        );
        assert!(dashes.count_vertices() > 6);
        assert!(clip_line(Vec4::new(3., 0., 0.5, 1.), Vec4::new(2., 0., 0.5, 1.)).is_none());
    }

    #[test]
    fn registration_arrives_late_and_restores_original_picking_without_touching_members() {
        use bevy::asset::AssetPlugin;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(crate::blank_view())
            .add_systems(Startup, super::super::room_clip::setup_room_clip)
            .add_systems(Update, (classify, sync).chain());
        let room = RefU64(500);
        let panel = RefU64(501);
        let spawn = |app: &mut App, refno| {
            let w = app.world_mut();
            let handle = w
                .resource_mut::<Assets<Mesh>>()
                .add(Mesh::from(Cuboid::from_size(Vec3::ONE)));
            let root = w
                .spawn((
                    ModelRoot { refno, owner: room },
                    Visibility::Visible,
                    Transform::IDENTITY,
                ))
                .id();
            w.spawn((
                ModelMesh {
                    edges: true,
                    refno,
                    owner: room,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [255; 4],
                    line: false,
                    room_shell: true,
                },
                ModelPickTarget {
                    refno,
                    noun: Arc::from("PANE"),
                    segment: None,
                },
                Mesh3d(handle.clone()),
                mesh_lod::DisplayMesh::new(handle),
                Visibility::Inherited,
                ChildOf(root),
                Transform::IDENTITY,
            ))
            .id()
        };
        let registered = spawn(&mut app, panel);
        let physical = spawn(&mut app, RefU64(502));
        app.update();
        let reg = Arc::new(RoomSpaceRegistry::new(
            HashSet::from([room]),
            vec![(panel, room)],
            HashMap::new(),
        ));
        app.world_mut().resource_mut::<View3d>().sync_room_spaces(
            &reg,
            None,
            None,
            RoomAppearance::default(),
        );
        app.update();
        let e = app.world().entity(registered);
        assert!(!e.contains::<ModelPickTarget>());
        assert_eq!(e.get::<Visibility>(), Some(&Visibility::Hidden));
        assert!(app.world().entity(physical).contains::<ModelPickTarget>());
        let node = e.get::<Boundary>().unwrap().node;
        let faces = e.get::<Boundary>().unwrap().faces;
        // The same drawing must not be emitted twice in focused room mode.
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.room_frame_bounds = Some((Vec3::ZERO, Vec3::ONE));
            view.sync_room_spaces(
                &reg,
                Some(room),
                Some((room, "R-test".into())),
                RoomAppearance::default(),
            );
        }
        app.update();
        assert_eq!(
            app.world().entity(faces[0]).get::<Visibility>(),
            Some(&Visibility::Hidden)
        );
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.room_frame_bounds = None;
            view.sync_room_spaces(&reg, Some(room), None, RoomAppearance::default());
        }
        app.update();
        assert_eq!(
            app.world().entity(faces[0]).get::<Visibility>(),
            Some(&Visibility::Inherited)
        );
        let count = app.world().entities().len();
        for style in [
            RoomAppearance::OUTLINE,
            RoomAppearance::HIDDEN,
            RoomAppearance::RECOMMENDED,
        ] {
            app.world_mut()
                .resource_mut::<View3d>()
                .sync_room_spaces(&reg, None, None, style);
            app.update();
            assert_eq!(app.world().entities().len(), count);
            assert_eq!(
                app.world().entity(faces[0]).get::<Visibility>(),
                Some(&visible(style.front != 0))
            );
        }
        app.world_mut().resource_mut::<View3d>().sync_room_spaces(
            &Default::default(),
            None,
            None,
            RoomAppearance::default(),
        );
        app.update();
        assert!(app.world().entity(registered).contains::<ModelPickTarget>());
        assert!(!app.world().entities().contains(node));
    }

    #[test]
    fn labels_follow_crease_midpoints_after_camera_motion() {
        let cut = Segment {
            a: Vec3::new(-0.7, -0.3, 0.3),
            b: Vec3::new(-0.2, -0.3, 0.3),
            normals: [Vec3::Z; 2],
        };
        for shift in [-0.15, 0., 0.2] {
            let (_, anchor) = make_ribbons(
                &[cut],
                Mat4::from_translation(Vec3::X * shift),
                UVec2::new(900, 600),
                false,
            );
            assert!(anchor.unwrap().1.distance((cut.a + cut.b) * 0.5) < 1e-5);
        }
    }

    #[test]
    fn one_current_space_and_no_arbitrary_fill_when_loading_a_site() {
        let (a, b) = (RefU64(1), RefU64(2));
        assert_eq!(current(&HashSet::from([a, b]), None), None);
        assert_eq!(current(&HashSet::from([a, b]), Some(b)), Some(b));
        assert_eq!(current(&HashSet::from([a]), Some(b)), Some(a));
        assert_eq!(current(&HashSet::new(), Some(a)), None);
    }
}
