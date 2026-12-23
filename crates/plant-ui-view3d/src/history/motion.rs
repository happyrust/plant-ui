//! Playback-only entity reconciliation. Save IDs do not advance during a reveal or a tween.
use super::*;
use plant_ui::history::{
    Frame, MovieInput, MovieOutput, Phase, Primitive, Spot, reveal_order, speed, spots,
};
use std::collections::BTreeMap;

#[derive(Clone)]
struct Part {
    entity: Entity,
    id: Id,
    unit: Id,
    key: String,
    shape: [f32; 16],
    world: [f32; 16],
    pose: Transform,
    bounds: [[f32; 3]; 2],
    invalid: bool,
}
#[derive(Clone, Copy)]
enum Effect {
    Reveal(f32),
    Added,
    Deleted,
    Enter,
    Leave,
    Move(Transform, Vec3),
    Mark(bool),
}
struct Track {
    part: Part,
    kind: Effect,
}
#[derive(Default)]
pub(super) struct Animation {
    pub input: MovieInput,
    pub output: MovieOutput,
    pub id: Option<u64>,
    parts: BTreeMap<Id, Vec<Part>>,
    tracks: Vec<Track>,
    old: Vec<Part>,
    groups: Option<usize>,
    elapsed: f32,
    last: Option<Instant>,
    touched: HashSet<Id>,
    start_camera: Option<(Vec3, f32)>,
    target_camera: Option<(Vec3, f32)>,
    pub(super) detail: Orbit,
    detail_size: UVec2,
    pub(super) center: Option<Vec3>,
    fading: Vec<Handle<StandardMaterial>>,
    pub(super) done: bool,
}
impl Part {
    fn same(&self, p: &Primitive) -> bool {
        self.key == p.mesh
            && self.invalid == p.invalid_tube
            && self.shape == p.local
            && self.world == p.world
            && self.unit == p.unit
    }
    fn can_move(&self, p: &Primitive) -> bool {
        !p.invalid_tube
            && !self.invalid
            && self.key == p.mesh
            && self.unit == p.unit
            && self.shape == p.local
            && self.world[..12] == p.world[..12]
            && self.world[15] == p.world[15]
            && self.world[12..15] != p.world[12..15]
    }
    fn matches(&self, spot: &Spot) -> bool {
        self.id == spot.focus
            || self.unit == spot.focus
            || self.unit == spot.unit
            || spot.nodes.contains(&self.id)
    }
}

fn birth(p: &Primitive, screen: &mut Commands, meshes: &mut Assets<Mesh>, r: &Renderer) -> Part {
    let world = Mat4::from_cols_array(&p.world);
    let local = Mat4::from_cols_array(&p.local);
    let pose = Transform::from_matrix(scene_transform().to_matrix() * world * local);
    let mesh = if p.invalid_tube {
        meshes.add(invalid_tubi_fallback_line_mesh(
            (world * local).z_axis.truncate().length(),
        ))
    } else {
        // When returning from A/B the removed part is only in A's loaded mesh set.
        r.staging
            .assets
            .get(&p.mesh)
            .unwrap_or_else(|| &r.meshes[&p.mesh])
            .clone()
    };
    let entity = screen
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(r.palette[0].clone()),
            pose,
            Visibility::Hidden,
            Object {
                side: Side::B,
                id: p.id,
                diff: Difference::Same,
            },
            RenderLayers::layer(RIGHT),
            NotShadowCaster,
            NotShadowReceiver,
        ))
        .id();
    Part {
        entity,
        id: p.id,
        unit: p.unit,
        key: p.mesh.clone(),
        shape: p.local,
        world: p.world,
        pose,
        bounds: p.bounds,
        invalid: p.invalid_tube,
    }
}
fn fit_change(orbit: &Orbit, frame: &Frame, aspect: f32) -> Option<(Vec3, f32)> {
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for p in frame.objects() {
        lo = lo.min(p.bounds[0].into());
        hi = hi.max(p.bounds[1].into());
    }
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    let center = scene_transform().transform_point((lo + hi) * 0.5);
    let rad = (hi - lo).length() * MODEL_SCALE * 0.5;
    let needed = (center.distance(orbit.focus) + rad) * 2.86 / aspect.clamp(0.15, 1.);
    (needed > orbit.distance * 1.04).then_some((orbit.focus, needed))
}
fn paint_materials(r: &mut Renderer, materials: &mut Assets<StandardMaterial>) {
    if !r.anim.fading.is_empty() {
        return;
    }
    for rgb in [
        [16, 210, 145],
        [250, 67, 94],
        [250, 164, 44],
        [83, 174, 252],
    ] {
        let c = Color::srgb_u8(rgb[0], rgb[1], rgb[2]);
        for n in 0..=24 {
            let a = n as f32 / 24.;
            r.anim.fading.push(materials.add(StandardMaterial {
                base_color: c.with_alpha(a),
                alpha_mode: if n == 24 {
                    AlphaMode::Opaque
                } else {
                    AlphaMode::Blend
                },
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            }));
        }
    }
}
fn is_intro(input: MovieInput) -> bool {
    input.intro && !input.paused_seek
}
pub(super) fn begin(
    r: &mut Renderer,
    scene: Arc<Scene>,
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    existing: &Query<Entity, Or<(With<Object>, With<Surrounding>)>>,
) {
    paint_materials(r, materials);
    let intro = is_intro(r.anim.input);
    let old_scene = r.live.clone().filter(|s| {
        !intro
            && s.a.is_none()
            && s.b.manifest.root == scene.b.manifest.root
            && s.b.manifest.pin.revision == scene.b.manifest.pin.revision
    });
    let manual = r.anim.input.paused_seek;
    let saved_orbit = r.movie_orbit.take().filter(|(root, at, _)| {
        manual && !intro && *root == scene.b.manifest.root && *at == scene.b.sesno()
    });
    // Restoring a comparison must not substitute the latest model or a remote
    // visible tick for the physical predecessor. Both sides are already loaded.
    let predecessor = saved_orbit
        .and_then(|_| r.live.as_ref()?.a.clone())
        .filter(|a| {
            scene.b.tree.previous == Some(a.sesno())
                && scene.b.manifest.root == a.manifest.root
                && scene.b.manifest.pin.dbnum == a.manifest.pin.dbnum
                && scene.b.manifest.pin.revision == a.manifest.pin.revision
        });
    let incremental = r.anim.done
        && r.anim.id == old_scene.as_ref().map(|v| v.id)
        && r.anim.id.is_some()
        && !intro;
    if incremental {
        for id in r.anim.touched.drain() {
            if let Some(parts) = r.anim.parts.get(&id) {
                for p in parts {
                    commands.entity(p.entity).insert(RenderLayers::layer(RIGHT));
                }
            }
        }
        for deleted in r.anim.old.drain(..) {
            commands.entity(deleted.entity).despawn();
        }
    } else {
        for entity in existing {
            commands.entity(entity).despawn();
        }
        r.anim.parts.clear();
        r.anim.old.clear();
    }
    r.anim.tracks.clear();
    r.anim.groups = None;
    r.anim.center = None;
    r.anim.id = Some(scene.id);
    r.anim.elapsed = 0.;
    r.anim.last = None;
    r.anim.done = false;
    r.anim.touched.clear();
    let first = intro || old_scene.is_none();
    let aspect = r.size.x as f32 / r.size.y.max(1) as f32;
    r.anim.start_camera = None;
    r.anim.target_camera = None;
    if let Some((_, _, orbit)) = saved_orbit {
        r.orbit = orbit;
    } else if first
        || old_scene
            .as_ref()
            .is_some_and(|s| s.b.objects().next().is_none())
    {
        if let Some(seed) = r.seed.filter(|_| r.live.is_none()) {
            r.orbit = seed;
        } else {
            if r.live.is_none() {
                r.orbit = Orbit {
                    yaw: 0.62,
                    pitch: 0.57,
                    distance: 12.,
                    ..default()
                };
            }
            r.orbit.fit(&scene, None, aspect);
        }
    } else if !manual {
        if r.orbit.ortho.is_none()
            && r.seed.is_none()
            && let Some(target) = fit_change(&r.orbit, &scene.b, aspect)
        {
            r.anim.start_camera = Some((r.orbit.focus, r.orbit.distance));
            r.anim.target_camera = Some(target);
        }
    }
    let mut previous = std::mem::take(&mut r.anim.parts);
    if let Some(a) = &predecessor {
        for p in a.objects() {
            previous
                .entry(p.id)
                .or_default()
                .push(birth(p, commands, meshes, r));
        }
        // A reconstructed unchanged part must be visible even though it needs no track.
        for p in previous.values().flatten() {
            commands.entity(p.entity).insert(Visibility::Visible);
        }
    }
    let mut current: BTreeMap<Id, Vec<&Primitive>> = BTreeMap::new();
    for p in scene.b.objects() {
        current.entry(p.id).or_default().push(p);
    }
    let ranks = if intro {
        reveal_order(&scene.b)
    } else {
        HashMap::new()
    };
    let initial_group_count = ranks.len();
    let mut output = MovieOutput {
        phase: if intro {
            Phase::Empty
        } else {
            Phase::Transition
        },
        ..default()
    };
    let mut groups = if intro {
        Vec::new()
    } else {
        spots(
            predecessor
                .as_deref()
                .or_else(|| old_scene.as_ref().map(|v| v.b.as_ref())),
            &scene.b,
        )
    };
    let touched: HashMap<_, _> = scene
        .b
        .tree
        .changes
        .iter()
        .map(|c| (c.refno, c.kind == "metadata"))
        .collect();
    let total: usize = current.values().map(Vec::len).sum();
    let mut changed = HashSet::new();
    let mut appeared = 0usize;
    for (id, prims) in current {
        let mut olds = previous.remove(&id).unwrap_or_default();
        let unique = prims.len() == 1 && olds.len() == 1;
        let was = !olds.is_empty();
        let mut prepared = vec![];
        for p in prims {
            let exact = olds.iter().position(|o| o.same(p));
            let motion = if unique && olds.first().is_some_and(|o| o.can_move(p)) {
                Some(0)
            } else {
                None
            };
            let mut kind = None;
            let part = if let Some(index) = exact.or(motion) {
                let mut old = olds.swap_remove(index);
                if motion.is_some() {
                    let target = Transform::from_matrix(
                        scene_transform().to_matrix()
                            * Mat4::from_cols_array(&p.world)
                            * Mat4::from_cols_array(&p.local),
                    );
                    let before = (Vec3::from(old.bounds[0]) + Vec3::from(old.bounds[1])) * 0.5;
                    kind = Some(Effect::Move(old.pose, before));
                    old.pose = target;
                    old.world = p.world;
                    old.bounds = p.bounds;
                    output.moved += 1;
                    changed.insert(id);
                } else {
                    output.retained += 1;
                    if let Some(&metadata) = touched.get(&p.id).or_else(|| touched.get(&p.unit)) {
                        kind = Some(Effect::Mark(metadata))
                    }
                }
                old
            } else {
                let part = birth(p, commands, meshes, r);
                if intro {
                    let rank = *ranks.get(&p.unit).unwrap_or(&0);
                    let start = if initial_group_count > 1 {
                        rank as f32 / initial_group_count as f32
                    } else {
                        appeared as f32 / total.max(1) as f32
                    };
                    kind = Some(Effect::Reveal(start));
                    appeared += 1;
                } else {
                    kind = Some(if was { Effect::Enter } else { Effect::Added });
                    changed.insert(id);
                    output.faded += 1;
                }
                part
            };
            if let Some(effect) = kind {
                r.anim.tracks.push(Track {
                    part: part.clone(),
                    kind: effect,
                });
            }
            prepared.push(part);
        }
        for gone in olds {
            output.faded += 1;
            r.anim.tracks.push(Track {
                part: gone.clone(),
                kind: Effect::Leave,
            });
            r.anim.old.push(gone);
        }
        r.anim.parts.insert(id, prepared);
    }
    for gone in previous.into_values().flatten() {
        changed.insert(gone.id);
        output.faded += 1;
        r.anim.tracks.push(Track {
            part: gone.clone(),
            kind: Effect::Deleted,
        });
        r.anim.old.push(gone);
    }
    output.total = total;
    if !intro {
        groups.sort_by_key(|s| !s.nodes.iter().any(|n| changed.contains(n)));
        if !groups.is_empty() {
            let mut candidates = HashSet::new();
            for part in r.anim.parts.values().flatten().chain(r.anim.old.iter()) {
                candidates.insert(part.id);
                candidates.insert(part.unit);
            }
            if let Some(n) = groups
                .iter()
                .position(|g| candidates.contains(&g.focus) || candidates.contains(&g.unit))
            {
                groups.swap(0, n);
            }
        }
    }
    if manual || (!intro && first) {
        r.anim.elapsed = 0.35;
    }
    output.groups = groups.into();
    r.anim.output = output;
    r.meshes = std::mem::take(&mut r.staging.assets);
    r.staging = Staging::default();
    r.live = Some(scene);
    r.dirty = false;
}
fn set_detail(r: &mut Renderer, commands: &mut Commands, group: usize) {
    let Some(spot) = r.anim.output.groups.get(group) else {
        return;
    };
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let exact =
        r.anim.parts.contains_key(&spot.focus) || r.anim.old.iter().any(|p| p.id == spot.focus);
    let wants = |p: &Part| {
        if exact {
            p.id == spot.focus
        } else {
            p.matches(spot)
        }
    };
    let mut shown = 0;
    r.anim.output.position = None;
    if r.anim.groups.is_some_and(|prior| prior != group) {
        r.anim.output.start = None;
    }
    for p in r.anim.parts.values().flatten() {
        let hit = wants(p);
        if hit || r.anim.touched.contains(&p.id) {
            commands.entity(p.entity).insert(if hit {
                RenderLayers::from_layers(&[RIGHT, LEFT])
            } else {
                RenderLayers::layer(RIGHT)
            });
        }
        if hit {
            r.anim.touched.insert(p.id);
            lo = lo.min(p.bounds[0].into());
            hi = hi.max(p.bounds[1].into());
            shown += 1
        }
    }
    for p in &r.anim.old {
        let hit = wants(p) && !r.anim.parts.contains_key(&p.id);
        if hit {
            lo = lo.min(p.bounds[0].into());
            hi = hi.max(p.bounds[1].into());
            shown += 1;
        }
        if r.anim.done {
            commands.entity(p.entity).insert((
                RenderLayers::layer(LEFT),
                if hit {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                },
                MeshMaterial3d(r.palette[2].clone()),
            ));
        } else {
            commands.entity(p.entity).insert(if hit {
                RenderLayers::from_layers(&[RIGHT, LEFT])
            } else {
                RenderLayers::layer(RIGHT)
            });
        }
    }
    if shown == 1 && exact {
        r.anim.output.position = Some(((lo + hi) * 0.5).to_array());
        // Keep the entire path in the close-up. The overview marker follows the
        // actual interpolated position, never the destination ahead of time.
        if let Some(before) = r.anim.tracks.iter().find_map(|tr| match tr.kind {
            Effect::Move(_, before) if tr.part.id == spot.focus => Some(before),
            _ => None,
        }) {
            r.anim.output.start = Some(before.to_array());
        }
    }
    r.anim.detail_size = r.size;
    r.anim.output.detail = shown > 0;
    r.anim.groups = Some(group);
    r.anim.output.group = group;
    r.anim.center = None;
    if shown > 0 {
        r.anim.center = Some(scene_transform().transform_point((lo + hi) * 0.5));
        if let Some(start) = r.anim.output.start {
            let shift = Vec3::from(start) - (lo + hi) * 0.5;
            lo = lo.min(lo + shift);
            hi = hi.max(hi + shift);
        }
        let aspect = r.size.x as f32 / r.size.y.max(1) as f32;
        r.anim.detail = Orbit {
            yaw: 0.61,
            pitch: 0.46,
            ortho: None,
            distance: ((hi - lo).length() * MODEL_SCALE * 1.45 / aspect.clamp(0.15, 1.)).max(0.12),
            focus: scene_transform().transform_point((lo + hi) * 0.5),
        };
    }
}
fn smooth(x: f32) -> f32 {
    let v = x.clamp(0., 1.);
    v * v * (3. - 2. * v)
}
pub(super) fn animate(mut state: ResMut<Renderer>, mut commands: Commands) {
    let r = &mut *state;
    if !r.anim.input.enabled || r.anim.id.is_none() || r.anim.id != r.live.as_ref().map(|s| s.id) {
        return;
    }
    let group = r
        .anim
        .input
        .group
        .min(r.anim.output.groups.len().saturating_sub(1));
    if r.anim.done {
        if (r.anim.groups != Some(group) || r.anim.detail_size != r.size)
            && !r.anim.output.groups.is_empty()
        {
            set_detail(r, &mut commands, group);
        }
        return;
    }
    let now = Instant::now();
    let delta = now
        .saturating_duration_since(r.anim.last.replace(now).unwrap_or(now))
        .as_secs_f32()
        .min(0.125);
    let intro = matches!(r.anim.output.phase, Phase::Empty | Phase::Reveal);
    if r.anim.input.paused_seek && !intro {
        r.anim.elapsed = 0.35;
    } else if r.anim.input.playing {
        r.anim.elapsed += delta * speed(r.anim.input.speed);
    } else if !r.anim.input.skip && !r.anim.input.paused_seek && r.anim.elapsed > 0. {
        return;
    }
    let elapsed = r.anim.elapsed;
    let prev_t = r.anim.output.progress;
    let t = if intro {
        if r.anim.input.skip {
            1.
        } else {
            let duration = match r.anim.output.total {
                0 => 0.35,
                1 => 1.2,
                _ => 10.,
            };
            ((elapsed - 0.60) / duration).clamp(0., 1.)
        }
    } else {
        (elapsed / 0.35).clamp(0., 1.)
    };
    r.anim.output.progress = t;
    if intro {
        r.anim.output.phase = if elapsed < 0.6 {
            Phase::Empty
        } else {
            Phase::Reveal
        }
    }
    let done = t >= 1.;
    if let (Some((a, da)), Some((b, db))) = (r.anim.start_camera, r.anim.target_camera) {
        r.orbit.focus = a.lerp(b, smooth(t));
        r.orbit.distance = da + (db - da) * smooth(t);
    }
    let mut visible = if intro { 0 } else { r.anim.output.total };
    let mut latest = -1.0f32;
    let mut moving = None;
    let focus = r.anim.output.groups.get(group).map(|g| g.focus);

    for tr in &r.anim.tracks {
        let p = &tr.part;
        let mut transform = p.pose;
        let old = matches!(tr.kind, Effect::Leave | Effect::Deleted);
        let (index, alpha) = match tr.kind {
            Effect::Reveal(start) => {
                let width = if r.anim.output.total == 1 {
                    1.
                } else {
                    0.06f32
                        .min(1. / r.anim.output.total.max(1) as f32)
                        .max(0.012)
                };
                let end = if done {
                    1.
                } else {
                    smooth((t - start) / width)
                };
                (0, end)
            }
            Effect::Added => (0, smooth(t)),
            Effect::Deleted => (1, 1. - smooth(t)),
            Effect::Enter => (2, smooth(t)),
            Effect::Leave => (2, 1. - smooth(t)),
            Effect::Mark(metadata) => (if metadata { 3 } else { 2 }, 1.),
            Effect::Move(start, before) => {
                transform.translation = start.translation.lerp(p.pose.translation, smooth(t));
                if focus == Some(p.id) {
                    let target = (Vec3::from(p.bounds[0]) + Vec3::from(p.bounds[1])) * 0.5;
                    moving = Some((before, before.lerp(target, smooth(t))));
                }
                (2, 1.)
            }
        };
        let mut item = commands.entity(p.entity);
        if intro && alpha > 0. {
            visible += 1;
            if let Effect::Reveal(start) = tr.kind
                && start > latest
            {
                latest = start;
                r.anim.output.seed = Some(p.unit);
            }
        }
        if intro && alpha <= 0. {
            continue;
        }
        if let Effect::Reveal(start) = tr.kind
            && prev_t >= start + 0.061
            && r.anim.output.total > 1
        {
            continue;
        }
        if done && old {
            item.insert((Visibility::Hidden, RenderLayers::layer(LEFT)));
            continue;
        }
        let normal = done || (intro && alpha >= 1.);
        let mat = if normal {
            r.palette[if r.selection == Some((Side::B, p.id)) {
                4
            } else {
                0
            }]
            .clone()
        } else {
            let step = (alpha * 24.).round() as usize;
            r.anim.fading[index * 25 + step.min(24)].clone()
        };
        item.insert((
            if alpha > 0. {
                Visibility::Visible
            } else {
                Visibility::Hidden
            },
            MeshMaterial3d(mat),
            transform,
        ));
    }
    r.anim.output.visible = visible;
    if done {
        r.anim.output.seed = None;
        r.anim.done = true;
        r.anim.output.phase = Phase::Holding;
        r.anim.output.progress = 1.;
        r.displayed = r.anim.id;
        r.dirty = true;
        r.anim.tracks.clear();
        r.anim.groups = None;
        for p in r.anim.old.iter() {
            commands.entity(p.entity).remove::<Object>();
        }
        r.anim.old.retain(|p| {
            if r.anim.parts.contains_key(&p.id) {
                commands.entity(p.entity).despawn();
                false
            } else {
                commands.entity(p.entity).insert(Surrounding);
                true
            }
        });
    }
    if r.anim.groups != Some(group) && !r.anim.output.groups.is_empty() {
        set_detail(r, &mut commands, group);
    }
    if let Some((before, position)) = moving {
        r.anim.output.start = Some(before.to_array());
        r.anim.output.position = Some(position.to_array());
        r.anim.center = Some(scene_transform().transform_point(position));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use plant_ui::history::{Change, Manifest, Node, Pin, Scope, Tree, Unit};
    fn fake(id: Id, x: f32) -> Primitive {
        Primitive {
            id,
            unit: id,
            world: Mat4::from_translation(Vec3::X * x).to_cols_array(),
            local: Mat4::IDENTITY.to_cols_array(),
            bounds: [[x, 0., 0.], [x + 50., 50., 50.]],
            mesh: "item".into(),
            ancestors: vec![Id(1)],
            invalid_tube: true,
        }
    }
    fn frame(at: u32, ids: &[u64]) -> Arc<Scene> {
        let mut tree = Tree::default();
        let root = Id(1);
        tree.add(Node {
            refno: root,
            name: None,
            noun: "SITE".into(),
            unit: None,
            parent: None,
            source_dbnum: None,
            has_children: true,
        })
        .unwrap();
        for &n in ids {
            let id = Id(n);
            tree.add(Node {
                refno: id,
                name: None,
                noun: "EQUI".into(),
                unit: Some(id),
                parent: Some(root),
                source_dbnum: None,
                has_children: false,
            })
            .unwrap();
        }
        if at == 15 {
            tree.changes.push(Change {
                refno: Id(3),
                name: None,
                noun: "EQUI".into(),
                kind: "deleted".into(),
                before_owner: Some(root),
                after_owner: None,
                source_dbnum: None,
                attributes: vec![],
            });
        }
        let f = Frame {
            manifest: Arc::new(Manifest {
                root,
                pin: Pin {
                    dbnum: 8000,
                    sesno: at,
                    revision: "r".into(),
                },
                sources: default(),
                exists: true,
                units: vec![],
                threshold: 20,
            }),
            scope: Scope::Subtree,
            tree: Arc::new(tree),
            metrics: default(),
            units: ids
                .iter()
                .map(|&n| {
                    (
                        Id(n),
                        Arc::new(Unit {
                            key: "item".into(),
                            primitives: vec![fake(Id(n), n as f32 * 100.)],
                        }),
                    )
                })
                .collect(),
        };
        Arc::new(Scene::new(at as u64, None, Arc::new(f)))
    }
    fn world() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()));
        app.init_asset::<Image>()
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_resource::<Renderer>()
            .init_resource::<EguiUserTextures>()
            .add_systems(Update, (prepare, paint, animate).chain());
        app
    }
    fn submit(app: &mut App, src: Arc<Scene>, intro: bool) {
        let mut view = View::default();
        view.controls.size = [720, 540];
        view.motion = MovieInput {
            enabled: true,
            intro,
            playing: true,
            ..default()
        };
        app.world_mut()
            .resource_mut::<Renderer>()
            .submit(Some(src), &mut view, false);
        app.update()
    }
    fn advance(app: &mut App, t: f32) {
        let mut r = app.world_mut().resource_mut::<Renderer>();
        r.anim.elapsed = t;
        r.anim.last = None;
        drop(r);
        app.update();
    }
    #[test]
    fn empty_reveal_and_hold_are_one_real_save() {
        let mut app = world();
        submit(&mut app, frame(5, &[3, 2, 4, 5]), true);
        let r = app.world().resource::<Renderer>();
        assert_eq!(r.displayed, None);
        assert_eq!(r.anim.output.visible, 0);
        assert_eq!(r.anim.output.phase, Phase::Empty);
        advance(&mut app, 5.6);
        let r = app.world().resource::<Renderer>();
        assert_eq!(r.anim.output.visible, 2);
        assert_eq!(r.displayed, None);
        let id3 = r.anim.parts[&Id(3)][0].entity;
        assert_eq!(
            app.world().get::<Visibility>(id3),
            Some(&Visibility::Visible)
        );
        advance(&mut app, 10.7);
        let r = app.world().resource::<Renderer>();
        assert_eq!(r.displayed, Some(5));
        assert_eq!(r.anim.output.visible, 4);
        assert_eq!(r.anim.output.phase, Phase::Holding);
    }
    #[test]
    fn unchanged_entities_survive_and_deleted_geometry_is_only_on_the_detail_layer() {
        let mut app = world();
        submit(&mut app, frame(10, &[2, 3, 4]), true);
        advance(&mut app, 11.);
        let r = app.world().resource::<Renderer>();
        let old = r.anim.parts[&Id(3)][0].entity;
        let same = r.anim.parts[&Id(4)][0].entity;
        submit(&mut app, frame(15, &[2, 4, 5]), false);
        advance(&mut app, 0.16);
        let r = app.world().resource::<Renderer>();
        assert_eq!(r.displayed, Some(10));
        assert_eq!(r.anim.output.phase, Phase::Transition);
        assert_eq!(r.anim.output.retained, 2);
        assert_eq!(r.anim.parts[&Id(4)][0].entity, same);
        assert!(
            app.world()
                .get::<RenderLayers>(old)
                .unwrap()
                .intersects(&RenderLayers::layer(RIGHT))
        );
        advance(&mut app, 0.4);
        let r = app.world().resource::<Renderer>();
        assert_eq!(r.displayed, Some(15));
        assert!(r.anim.output.detail);
        assert_eq!(
            app.world().get::<RenderLayers>(old),
            Some(&RenderLayers::layer(LEFT))
        );
        assert_eq!(
            app.world().get::<Visibility>(old),
            Some(&Visibility::Visible)
        );
        submit(&mut app, frame(16, &[2, 4, 5]), false);
        advance(&mut app, 0.4);
        assert!(app.world().get_entity(old).is_err());
        app.world_mut().resource_mut::<Renderer>().close();
        for _ in 0..5 {
            app.update();
        }
        let w = app.world_mut();
        assert_eq!(w.query::<&Object>().iter(w).count(), 0);
        assert_eq!(w.query::<&Lens>().iter(w).count(), 0);
        assert!(w.resource::<Renderer>().anim.parts.is_empty());
    }
    #[test]
    fn only_identity_preserving_pose_changes_may_interpolate() {
        let mut a = fake(Id(2), 498500.);
        a.invalid_tube = false;
        let part = Part {
            entity: Entity::PLACEHOLDER,
            id: a.id,
            unit: a.unit,
            key: a.mesh.clone(),
            shape: a.local,
            world: a.world,
            pose: default(),
            bounds: a.bounds,
            invalid: false,
        };
        let mut b = a.clone();
        b.world[12] += 3000.;
        assert!(part.can_move(&b));
        b.mesh = "changed".into();
        assert!(!part.can_move(&b));
        b.mesh = a.mesh.clone();
        b.unit = Id(42);
        assert!(!part.can_move(&b));
        b.unit = a.unit;
        b.local[0] = 1.5;
        assert!(!part.can_move(&b));
        assert_eq!(smooth(0.), 0.);
        assert_eq!(smooth(0.5), 0.5);
        assert_eq!(smooth(1.), 1.);
    }
    #[test]
    fn a_manual_seek_interrupts_a_reveal_and_keeps_only_the_requested_model() {
        let mut app = world();
        submit(&mut app, frame(5, &[2, 3, 4, 5]), true);
        advance(&mut app, 3.);
        let mut view = View::default();
        view.motion = MovieInput {
            enabled: true,
            paused_seek: true,
            ..default()
        };
        app.world_mut().resource_mut::<Renderer>().submit(
            Some(frame(16, &[2, 4])),
            &mut view,
            false,
        );
        app.update();
        let w = app.world_mut();
        assert_eq!(w.resource::<Renderer>().displayed, Some(16));
        assert_eq!(w.resource::<Renderer>().anim.output.visible, 2);
        assert_eq!(w.query::<&Object>().iter(w).count(), 2);
    }

    #[test]
    fn starting_again_shows_empty_then_restores_all_parts_without_entity_growth() {
        let mut app = world();
        for i in 1..=5 {
            submit(&mut app, frame(i * 2, &[2, 3, 4]), true);
            let w = app.world_mut();
            assert_eq!(w.resource::<Renderer>().anim.output.visible, 0);
            assert_eq!(w.query::<&Object>().iter(w).count(), 3);
            assert_eq!(w.query::<&Lens>().iter(w).count(), 2);
            w.resource_mut::<Renderer>().anim.input.skip = true;
            app.update();
            assert_eq!(app.world().resource::<Renderer>().anim.output.visible, 3);
            submit(&mut app, frame(i * 2 + 1, &[2, 3]), false);
            advance(&mut app, 0.4);
        }
        let w = app.world_mut();
        assert_eq!(w.query::<&Object>().iter(w).count(), 2);
        assert_eq!(w.query::<&Surrounding>().iter(w).count(), 1);
        assert_eq!(w.resource::<Renderer>().anim.fading.len(), 100);
    }

    #[test]
    fn restoring_removal_rebuilds_the_close_up_and_reuses_the_overview_pose() {
        let mut app = world();
        let before = frame(14, &[2, 3, 4]);
        let mut after = frame(15, &[2, 4]);
        let b = Arc::make_mut(&mut Arc::make_mut(&mut after).b);
        Arc::make_mut(&mut b.tree).previous = Some(14);
        submit(&mut app, before.clone(), true);
        advance(&mut app, 11.);
        submit(&mut app, after.clone(), false);
        advance(&mut app, 0.4);
        app.world_mut().resource_mut::<Renderer>().orbit.distance = 21.;
        let pair = Arc::new(Scene::new(20, Some(before.b.clone()), after.b.clone()));
        let mut ordinary = View::default();
        app.world_mut()
            .resource_mut::<Renderer>()
            .submit(Some(pair), &mut ordinary, false);
        app.update();
        let mut replay = View::default();
        replay.motion = MovieInput {
            enabled: true,
            paused_seek: true,
            ..default()
        };
        let back = Arc::new(Scene::new(21, None, after.b.clone()));
        app.world_mut()
            .resource_mut::<Renderer>()
            .submit(Some(back), &mut replay, false);
        app.update();
        let w = app.world_mut();
        let r = w.resource::<Renderer>();
        assert_eq!(r.orbit.distance, 21.);
        assert_eq!(r.anim.output.groups[0].focus, Id(3));
        assert!(r.anim.output.detail);
        assert_eq!(r.anim.output.visible, 2);
        assert_eq!(r.anim.old.len(), 1);
        for p in r.anim.parts.values().flatten() {
            assert_eq!(w.get::<Visibility>(p.entity), Some(&Visibility::Visible));
        }
        assert_eq!(
            w.get::<RenderLayers>(r.anim.old[0].entity),
            Some(&RenderLayers::layer(LEFT))
        );
        assert_eq!(w.query::<&Object>().iter(w).count(), 2);
    }

    #[test]
    fn seeking_the_target_of_a_paused_transition_finishes_it_once() {
        let mut app = world();
        submit(&mut app, frame(10, &[2, 3]), true);
        advance(&mut app, 12.);
        submit(&mut app, frame(15, &[2, 4]), false);
        advance(&mut app, 0.1);
        app.world_mut()
            .resource_mut::<Renderer>()
            .anim
            .input
            .playing = false;
        app.update();
        assert_eq!(app.world().resource::<Renderer>().displayed, Some(10));
        app.world_mut()
            .resource_mut::<Renderer>()
            .anim
            .input
            .paused_seek = true;
        app.update();
        app.update();
        let r = app.world().resource::<Renderer>();
        assert_eq!(r.displayed, Some(15));
        assert_eq!(r.anim.output.phase, Phase::Holding);
        assert_eq!(r.anim.output.visible, 2);
        assert!(r.anim.tracks.is_empty());
    }
    #[test]
    fn hold_time_does_not_run_while_paused() {
        use plant_ui::history::Presentation;
        let mut p = Presentation::default();
        let t = Instant::now();
        p.committed(t);
        assert!(!p.tick(t + Duration::from_secs(60), 0, false));
        assert_eq!(p.hold_left, 1.);
        assert!(!p.tick(t + Duration::from_millis(60100), 4, true));
        assert!(p.tick(t + Duration::from_millis(60130), 4, true));
    }
}
