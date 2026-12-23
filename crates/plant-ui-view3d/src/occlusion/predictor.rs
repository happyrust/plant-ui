//! Screen samples only decide whether to time Bevy's two-phase pass. They never hide geometry.
use super::*;
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::VisibleEntities;
use bevy::ecs::{
    entity::EntityHashMap, entity_disabling::Disabled, query::Allow, system::SystemParam,
};
use std::any::TypeId;

const WIDTH: usize = 64;
const HEIGHT: usize = 36;
const CELLS: usize = WIDTH * HEIGHT;
const MAX_DRAWS: usize = 4096;
const MAX_SOURCES: usize = 4096;
const CPU_BUDGET: Duration = Duration::from_micros(350);
const MAX_FACES: usize = 12;
const MAX_SURFACES: usize = 12;
const MAX_PROTOTYPES: usize = 2048;
const INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
struct Triangle([Vec3; 3]);

fn surface(mesh: &Mesh) -> Vec<Triangle> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return Vec::new();
    }
    let Some(pos) = mesh
        .try_attribute(Mesh::ATTRIBUTE_POSITION)
        .ok()
        .and_then(|p| p.as_float3())
    else {
        return Vec::new();
    };
    let Ok(idx) = mesh.try_indices_option() else {
        return Vec::new();
    };
    let count = idx.map_or(pos.len(), |i| i.len());
    if count == 0 || !count.is_multiple_of(3) || count > 3 * 65_536 {
        return Vec::new();
    }
    let mut largest = Vec::with_capacity(MAX_FACES + 1);
    let mut accept = |i: usize, j: usize, k: usize| {
        let (Some(a), Some(b), Some(c)) = (pos.get(i), pos.get(j), pos.get(k)) else {
            return;
        };
        let (a, b, c) = (
            Vec3::from_array(*a),
            Vec3::from_array(*b),
            Vec3::from_array(*c),
        );
        let area = (b - a).cross(c - a).length_squared();
        if !(area > 0. && area.is_finite()) {
            return;
        }
        let at = largest.partition_point(|(old, _): &(f32, Triangle)| *old >= area);
        if at < MAX_FACES {
            largest.insert(at, (area, Triangle([a, b, c])));
            largest.truncate(MAX_FACES);
        }
    };
    if let Some(index) = idx {
        let mut it = index.iter();
        while let (Some(i), Some(j), Some(k)) = (it.next(), it.next(), it.next()) {
            accept(i, j, k)
        }
    } else {
        for i in (0..count).step_by(3) {
            accept(i, i + 1, i + 2)
        }
    }
    largest.into_iter().map(|(_, t)| t).collect()
}

#[derive(Clone, Copy)]
struct Rect {
    lo: Vec2,
    hi: Vec2,
    nearest: f32,
}
impl Rect {
    fn project(clip: Mat4, bounds: &Aabb, transform: &GlobalTransform) -> Option<Self> {
        Self::from_matrix(clip * transform.to_matrix(), bounds)
    }
    fn from_matrix(m: Mat4, bounds: &Aabb) -> Option<Self> {
        let center = Vec3::from(bounds.center);
        let half = Vec3::from(bounds.half_extents);
        if !half.is_finite() || half.min_element() < 0. {
            return None;
        }
        let c = m * center.extend(1.);
        let h = m.x_axis.abs() * half.x + m.y_axis.abs() * half.y + m.z_axis.abs() * half.z;
        let near_w = c.w - h.w;
        if !c.is_finite() || !h.is_finite() || near_w <= 0. || c.z < h.z || c.z + h.z >= near_w {
            return None;
        }
        let far_w = c.w + h.w;
        let lower = c.truncate().truncate() - h.truncate().truncate();
        let upper = c.truncate().truncate() + h.truncate().truncate();
        let min = (lower / near_w).min(lower / far_w);
        let max = (upper / near_w).max(upper / far_w);
        let mut lo = Vec2::new(0.5 + 0.5 * min.x, 0.5 - 0.5 * max.y);
        let mut hi = Vec2::new(0.5 + 0.5 * max.x, 0.5 - 0.5 * min.y);
        let nearest = (c.z + h.z) / near_w;
        lo = lo.max(Vec2::ZERO);
        hi = hi.min(Vec2::ONE);
        (hi.cmpgt(lo).all()).then_some(Self { lo, hi, nearest })
    }
    fn area(self) -> f32 {
        let size = self.hi - self.lo;
        size.x * size.y
    }
    fn range(self) -> (usize, usize, usize, usize) {
        (
            (self.lo.x * WIDTH as f32) as usize,
            (self.hi.x * WIDTH as f32).ceil() as usize,
            (self.lo.y * HEIGHT as f32) as usize,
            (self.hi.y * HEIGHT as f32).ceil() as usize,
        )
    }
}

// Bevy uses reversed depth. A near-plane crossing cannot prove anything about the whole draw.
fn project(m: Mat4, v: Vec3) -> Option<Vec3> {
    let p = m * v.extend(1.);
    if !p.is_finite() || p.w <= 0. || p.z < 0. || p.z >= p.w {
        return None;
    }
    let q = p.truncate() / p.w;
    q.is_finite()
        .then_some(Vec3::new(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5, q.z))
}

struct Grid {
    depth: Vec<f32>,
    owner: Vec<usize>,
    filled: usize,
}
impl Default for Grid {
    fn default() -> Self {
        Self {
            depth: vec![0.; CELLS],
            owner: vec![usize::MAX; CELLS],
            filled: 0,
        }
    }
}
impl Grid {
    fn clear(&mut self) {
        self.depth.fill(0.);
        self.filled = 0;
    }
    fn raster(&mut self, draw: usize, clip: Mat4, tri: Triangle) {
        let [Some(a), Some(b), Some(c)] = tri.0.map(|v| project(clip, v)) else {
            return;
        };
        let lo = a.min(b).min(c).truncate().max(Vec2::ZERO);
        let hi = a.max(b).max(c).truncate().min(Vec2::ONE);
        if !hi.cmpgt(lo).all() {
            return;
        }
        let (ab, ac) = (b - a, c - a);
        let det = ab.truncate().perp_dot(ac.truncate());
        if !det.is_finite() || det.abs() < 0.5 / CELLS as f32 {
            return;
        }
        let (x0, x1, y0, y1) = Rect {
            lo,
            hi,
            nearest: 0.,
        }
        .range();
        let du = ac.y / (WIDTH as f32 * det);
        let dv = -ab.y / (WIDTH as f32 * det);
        for y in y0..y1 {
            let offset =
                Vec2::new(0.5 / WIDTH as f32, (y as f32 + 0.5) / HEIGHT as f32) - a.truncate();
            let left_u = offset.perp_dot(ac.truncate()) / det;
            let left_v = ab.truncate().perp_dot(offset) / det;
            for x in x0..x1 {
                let u = left_u + du * x as f32;
                let v = left_v + dv * x as f32;
                if u < -1e-6 || v < -1e-6 || u + v > 1.000001 {
                    continue;
                }
                let depth = a.z + u * ab.z + v * ac.z;
                let id = y * WIDTH + x;
                if depth > self.depth[id] {
                    self.filled += usize::from(self.depth[id] == 0.);
                    self.depth[id] = depth;
                    self.owner[id] = draw;
                }
            }
        }
    }
    fn behind(&self, draw: usize, r: Rect) -> bool {
        let (x0, x1, y0, y1) = r.range();
        if x1 <= x0 || y1 <= y0 {
            return false;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                let id = y * WIDTH + x;
                if self.depth[id] <= r.nearest * 1.001 + 1e-7 || self.owner[id] == draw {
                    return false;
                }
            }
        }
        true
    }
    fn mask(&self) -> String {
        self.depth
            .chunks_exact(4)
            .map(|chunk| {
                let value = chunk
                    .iter()
                    .enumerate()
                    .fold(0u32, |bits, (i, z)| bits | (((*z > 0.) as u32) << i));
                char::from_digit(value, 16).unwrap()
            })
            .collect()
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Score {
    pub coverage: f32,
    pub saving: f32,
    pub draws: usize,
    pub hidden: usize,
    pub triangles: u64,
    pub saved: u64,
}
impl Score {
    fn qualifies(self, already: bool) -> bool {
        self.hidden > 0
            && self.triangles > 0
            && self.coverage >= if already { 0.08 } else { 0.15 }
            && self.saving >= if already { 0.12 } else { 0.20 }
    }
}

#[derive(Default)]
struct Gate {
    hits: u8,
    open: bool,
}
impl Gate {
    fn observe(&mut self, score: Score) {
        if !score.qualifies(self.open) {
            *self = Self::default();
            return;
        }
        self.hits = self.hits.saturating_add(1);
        self.open = self.hits >= 3;
    }
}

#[derive(Resource, Default)]
pub(super) struct OccluderIndex {
    prototypes: HashMap<AssetId<Mesh>, Vec<Triangle>>,
    waiting: HashSet<AssetId<Mesh>>,
    epoch: Option<u64>,
    groups: EntityHashMap<Vec<(Entity, usize)>>,
    motion: EntityHashMap<Vec<Panel>>,
    revision: u64,
}

#[derive(Clone, Copy)]
struct Panel {
    matrix: Mat4,
    bounds: Aabb,
    mesh: AssetId<Mesh>,
}

type NewGroups<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<&'static scene_batches::PresentationBatch>,
        Option<&'static scene_dtx::Page>,
    ),
    Or<(
        Added<scene_batches::PresentationBatch>,
        Added<scene_dtx::Page>,
    )>,
>;
pub(super) fn maintain(
    mut index: ResMut<OccluderIndex>,
    groups: NewGroups,
    view: Option<Res<View3d>>,
    originals: Query<(), (With<Occluder>, Allow<Disabled>)>,
    panels: Query<(&GlobalTransform, &Aabb, &Mesh3d), (With<Occluder>, Allow<Disabled>)>,
    motion_batches: Query<(), With<navigation::MotionBatch>>,
    mut retired: RemovedComponents<scene_batches::PresentationBatch>,
    mut removed: RemovedComponents<scene_dtx::Page>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    meshes: Res<Assets<Mesh>>,
    added: Query<
        &Mesh3d,
        (
            With<Occluder>,
            Or<(Added<Occluder>, Changed<Mesh3d>)>,
            Allow<Disabled>,
        ),
    >,
) {
    if let Some(view) = view {
        let epoch = view.load_tracker.scene_epoch;
        if index.epoch != Some(epoch) {
            index.epoch = Some(epoch);
            index.waiting.clear();
            index.prototypes.clear();
            index.motion.clear();
            index.groups.clear();
            index.revision = index.revision.wrapping_add(1);
        }
    }
    for mesh in &added {
        let id = mesh.0.id();
        if index.prototypes.len() < MAX_PROTOTYPES && !index.prototypes.contains_key(&id) {
            if let Some(asset) = meshes.get(id) {
                index.prototypes.insert(id, surface(asset));
            } else {
                if index.waiting.len() < MAX_PROTOTYPES {
                    index.waiting.insert(id);
                }
            }
        }
    }
    for e in retired.read().chain(removed.read()) {
        index.groups.remove(&e);
        index.motion.remove(&e);
        index.revision = index.revision.wrapping_add(1);
    }
    for event in events.read() {
        match event {
            AssetEvent::Removed { id } => {
                index.waiting.remove(id);
                if index.prototypes.remove(id).is_some() {
                    index.revision = index.revision.wrapping_add(1)
                }
            }
            AssetEvent::Added { id }
            | AssetEvent::Modified { id }
            | AssetEvent::LoadedWithDependencies { id } => {
                if (index.waiting.contains(id)
                    || (matches!(event, AssetEvent::Modified { .. })
                        && index.prototypes.contains_key(id)))
                    && (index.prototypes.len() < MAX_PROTOTYPES
                        || index.prototypes.contains_key(id))
                    && let Some(asset) = meshes.get(*id)
                {
                    index.prototypes.insert(*id, surface(asset));
                    index.waiting.remove(id);
                    index.revision = index.revision.wrapping_add(1)
                }
            }
            _ => {}
        }
    }
    for (id, batch, page) in &groups {
        let mut entries = Vec::new();
        if let Some(batch) = batch {
            for (e, _) in &batch.sources {
                if originals.contains(*e) {
                    entries.push((*e, 0));
                }
            }
        } else if let Some(page) = page {
            for (row, e) in page.occlusion_rows().0.iter().enumerate() {
                if originals.contains(*e) {
                    entries.push((*e, row));
                }
            }
        }
        if motion_batches.contains(id) {
            let mut candidates = Vec::with_capacity(entries.len());
            for &(source, _) in &entries {
                if let Ok((world, bounds, mesh)) = panels.get(source) {
                    candidates.push(Panel {
                        matrix: world.to_matrix(),
                        bounds: *bounds,
                        mesh: mesh.0.id(),
                    });
                }
            }
            index.motion.insert(id, candidates);
        } else if !entries.is_empty() {
            index.groups.insert(id, entries);
        }
        index.revision = index.revision.wrapping_add(1);
    }
}

#[derive(Resource, Default)]
pub(super) struct OcclusionPredictor {
    grid: Grid,
    gate: Gate,
    last: Option<Instant>,
    pose: Option<CameraPose>,
    signature: Option<(u64, UVec2, u32, u8, u64)>,
    pub(super) generation: u64,
    last_score: Score,
    draws: Vec<(usize, Rect, u64)>,
    surfaces: Vec<(f32, usize, Mat4, AssetId<Mesh>)>,
    pub(super) observed: bool,
}
impl OcclusionPredictor {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn sampled_pose(&self) -> Option<CameraPose> {
        self.pose
    }

    fn consider(
        &mut self,
        index: &OccluderIndex,
        rect: Rect,
        slot: usize,
        clip: Mat4,
        id: AssetId<Mesh>,
    ) {
        let area = rect.area();
        if area < 0.01 || index.prototypes.get(&id).is_none_or(Vec::is_empty) {
            return;
        }
        let at = self.surfaces.partition_point(|s| s.0 >= area);
        if at < MAX_SURFACES {
            self.surfaces.insert(at, (area, slot, clip, id));
            self.surfaces.truncate(MAX_SURFACES);
        }
    }
    pub(super) fn reset(&mut self) {
        if self.last.is_some() || self.gate.open || self.observed {
            self.generation = self.generation.wrapping_add(1)
        }
        self.gate = default();
        self.last = None;
        self.pose = None;
        self.observed = false;

        self.last_score = default();
    }
    pub(super) fn ready(&mut self, view: &View3d, index: &OccluderIndex) -> bool {
        let signature = (
            view.geometry_epoch,
            view.size,
            view.rendering_scale(),
            view.motion_level,
            index.revision,
        );
        if self
            .last
            .is_some_and(|t| t.elapsed() > Duration::from_millis(350))
            || self.signature != Some(signature)
            || self.pose.is_some_and(|p| jump(p, view.camera_pose))
        {
            self.reset();
            self.signature = Some(signature);
        }
        self.gate.open
    }
}
fn jump(a: CameraPose, b: CameraPose) -> bool {
    let p = Vec3::from_array(a.position);
    let distance = p.distance(Vec3::from_array(a.focus)).max(0.1);
    p.distance(Vec3::from_array(b.position)) > distance * 0.25
        || Quat::from_array(a.rotation)
            .dot(Quat::from_array(b.rotation))
            .abs()
            < 0.985
        || match (a.ortho_height, b.ortho_height) {
            (Some(x), Some(y)) => y < x * 0.8 || y > x * 1.25,
            (None, None) => false,
            _ => true,
        }
}

#[derive(SystemParam)]
pub(super) struct Inputs<'w, 's> {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pilot: super::native_replay::Pilot<'w, 's>,
    draws: Query<
        'w,
        's,
        (
            &'static GlobalTransform,
            &'static Aabb,
            &'static Mesh3d,
            Option<&'static scene_batches::PresentationBatch>,
            Option<&'static scene_dtx::Page>,
            Has<ModelMesh>,
        ),
    >,
    candidates: Query<
        'w,
        's,
        (
            &'static GlobalTransform,
            &'static Aabb,
            &'static Mesh3d,
            &'static ModelMesh,
            &'static InheritedVisibility,
            Option<&'static MeshMaterial3d<SglLookMaterial>>,
            Has<RenderLayers>,
        ),
        (With<Occluder>, Allow<Disabled>),
    >,
    meshes: Res<'w, Assets<Mesh>>,
    materials: Res<'w, Assets<SglLookMaterial>>,
}

pub(super) fn capture(
    mut predictor: ResMut<OcclusionPredictor>,
    index: Res<OccluderIndex>,
    view: Res<View3d>,
    camera: Query<(&Camera, &VisibleEntities), With<ViewCamera>>,
    inputs: Inputs,
) {
    let p = &mut *predictor;
    if !p.observed {
        return;
    }
    let Ok((camera, visible)) = camera.single() else {
        p.reset();
        return;
    };
    if !camera.is_active || !view.interacting() {
        p.reset();
        return;
    }
    let now = Instant::now();
    if p.last
        .is_some_and(|last| now.saturating_duration_since(last) < INTERVAL)
    {
        return;
    }
    p.last = Some(now);

    p.pose = Some(view.camera_pose);
    let list = visible.get(TypeId::of::<Mesh3d>());
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let mut pilot = inputs.pilot;
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let list = pilot.selection(list, now);
    p.grid.clear();
    p.surfaces.clear();
    p.draws.clear();
    let mut score = Score::default();
    let clip = view.clip_from_world;
    let mut tested = 0usize;
    let mut exceeded = list.len() > MAX_DRAWS;
    if list.len() <= MAX_DRAWS && clip.is_finite() {
        for (slot, &id) in list.iter().enumerate() {
            if slot % 32 == 0 && now.elapsed() >= CPU_BUDGET {
                exceeded = true;
                break;
            }
            let Ok((world, bounds, mesh, batch, page, model)) = inputs.draws.get(id) else {
                continue;
            };
            let (cost, eligible) = if let Some(page) = page {
                let (_, mask, total) = page.occlusion_rows();
                (total as u64, !mask.contains(&0))
            } else if let Some(batch) = batch {
                (batch.sources.last().map_or(0, |s| s.1 as u64), true)
            } else if model {
                (
                    inputs.meshes.get(&mesh.0).map_or(0, stats::triangle_count),
                    true,
                )
            } else {
                continue;
            };
            score.triangles += cost;
            score.draws += 1;
            if eligible && let Some(rect) = Rect::project(clip, bounds, world) {
                p.draws.push((slot, rect, cost));
            }
            if let Some(panels) = index.motion.get(&id) {
                for panel in panels {
                    tested += 1;
                    if tested > MAX_SOURCES || (tested % 32 == 0 && now.elapsed() >= CPU_BUDGET) {
                        exceeded = true;
                        break;
                    }
                    let matrix = clip * panel.matrix;
                    if let Some(rect) = Rect::from_matrix(matrix, &panel.bounds) {
                        p.consider(&index, rect, slot, matrix, panel.mesh);
                    }
                }
                if exceeded {
                    break;
                }
                continue;
            }
            let mut add = |source: Entity| {
                if exceeded {
                    return;
                }
                tested += 1;
                if tested > MAX_SOURCES || (tested % 32 == 0 && now.elapsed() >= CPU_BUDGET) {
                    exceeded = true;
                    return;
                }
                let Ok((world, bounds, mesh, part, visible, material, masked)) =
                    inputs.candidates.get(source)
                else {
                    return;
                };
                if !visible.get()
                    || masked
                    || part.line
                    || part.colour[3] != 255
                    || material
                        .and_then(|m| inputs.materials.get(&m.0))
                        .is_none_or(|m| {
                            m.opacity() != 1. || m.params.flags.z != 0 || m.params.flags.w != 0
                        })
                {
                    return;
                }
                let Some(rect) = Rect::project(clip, bounds, world) else {
                    return;
                };
                p.consider(&index, rect, slot, clip * world.to_matrix(), mesh.0.id());
            };
            if model {
                add(id)
            }
            if let Some(rows) = index.groups.get(&id) {
                for &(source, row) in rows {
                    if page.is_none_or(|page| page.occlusion_rows().1.get(row) == Some(&255)) {
                        add(source);
                    }
                }
            }
        }

        for &(_, slot, m, key) in &p.surfaces {
            if exceeded || now.elapsed() >= CPU_BUDGET {
                exceeded = true;
                break;
            }
            let Some(faces) = index.prototypes.get(&key) else {
                continue;
            };
            for &face in faces {
                p.grid.raster(slot, m, face)
            }
        }
        score.coverage = p.grid.filled as f32 / CELLS as f32;
        if score.coverage >= 0.08 {
            for &(slot, rect, cost) in &p.draws {
                if slot % 16 == 0 && now.elapsed() >= CPU_BUDGET {
                    exceeded = true;
                    break;
                }
                if p.grid.behind(slot, rect) {
                    score.hidden += 1;
                    score.saved += cost;
                }
            }
        }
        score.saving = score.saved as f32 / score.triangles.max(1) as f32;
    }
    if now.elapsed() >= CPU_BUDGET {
        exceeded = true;
    }
    if exceeded || tested > MAX_SOURCES {
        score.saved = 0;
        score.hidden = 0;
        score.saving = 0.;
    }
    if score.triangles.abs_diff(p.last_score.triangles) > p.last_score.triangles / 3
        || score.draws.abs_diff(p.last_score.draws) > p.last_score.draws / 3
        || (score.coverage - p.last_score.coverage).abs() > 0.20
        || (score.saving - p.last_score.saving).abs() > 0.20
    {
        p.gate = default();
        p.generation = p.generation.wrapping_add(1);
    }
    p.gate.observe(score);
    p.last_score = score;
    if view.load_tracker.timing {
        let us = now.elapsed().as_micros();
        emit(&format!(
            r#"[plant-occlusion] {{"event":"forecast","candidates":{},"draws":{},"behind":{},"coverage":{:.5},"saving":{:.5},"triangles":{},"saved":{},"eligible":{},"us":{},"bounded":{},"mask":"{}"}}"#,
            p.surfaces.len(),
            score.draws,
            score.hidden,
            score.coverage,
            score.saving,
            score.triangles,
            score.saved,
            p.gate.open,
            us,
            exceeded || list.len() > MAX_DRAWS,
            p.grid.mask()
        ));
    }
}
pub(super) fn emit(line: &str) {
    #[cfg(target_arch = "wasm32")]
    web_sys::console::info_1(&line.into());
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{line}");
}

#[cfg(test)]
mod tests {
    use super::*;
    fn face(z: f32, x0: f32, x1: f32) -> [Triangle; 2] {
        let a = Vec3::new(x0, -1., z);
        let b = Vec3::new(x1, -1., z);
        let c = Vec3::new(x1, 1., z);
        let d = Vec3::new(x0, 1., z);
        [Triangle([a, b, c]), Triangle([a, c, d])]
    }
    fn rect(z: f32) -> Rect {
        Rect {
            lo: Vec2::splat(0.4),
            hi: Vec2::splat(0.6),
            nearest: z,
        }
    }
    #[test]
    fn solid_panel_predicts_only_the_fully_covered_batch() {
        let mut p = OcclusionPredictor::default();
        for t in face(0.8, -1., 1.) {
            p.grid.raster(0, Mat4::IDENTITY, t);
        }
        let tests = [
            (0, rect(0.1), 250),
            (1, rect(0.2), 500),
            (2, rect(0.9), 250),
        ];
        let mut score = Score {
            coverage: p.grid.filled as f32 / CELLS as f32,
            triangles: 1000,
            ..default()
        };
        for (id, r, n) in tests {
            if p.grid.behind(id, r) {
                score.saved += n;
                score.hidden += 1;
            }
        }
        score.saving = score.saved as f32 / score.triangles as f32;
        for _ in 0..3 {
            p.gate.observe(score)
        }
        assert_eq!(score.hidden, 1);
        assert!(p.gate.open);
        p.reset();
        assert!(!p.gate.open);
    }
    #[test]
    fn a_disabled_source_still_blocks_only_its_own_visible_motion_proxy() {
        use bevy::asset::AssetPlugin;
        use bevy::mesh::MeshPlugin;
        let mut app = App::new();
        let mut view = crate::blank_view();
        view.clip_from_world = Mat4::IDENTITY;
        view.interacting_until = Some(Instant::now() + Duration::from_secs(5));
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), MeshPlugin))
            .insert_resource(view)
            .init_resource::<OccluderIndex>()
            .init_resource::<OcclusionPredictor>()
            .init_resource::<Assets<SglLookMaterial>>()
            .add_systems(Update, (maintain, capture).chain());
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![
                [-1., -1., 0.8],
                [1., -1., 0.8],
                [1., 1., 0.8],
                [-1., -1., 0.8],
                [1., 1., 0.8],
                [-1., 1., 0.8],
            ],
        );
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let bounds = Aabb::from_min_max(Vec3::new(-1., -1., 0.8), Vec3::new(1., 1., 0.8));
        let source = app
            .world_mut()
            .spawn((
                Occluder,
                Disabled,
                Mesh3d(mesh.clone()),
                bounds,
                GlobalTransform::IDENTITY,
            ))
            .id();
        let front = app
            .world_mut()
            .spawn((
                navigation::MotionBatch,
                scene_batches::PresentationBatch {
                    sources: vec![(source, 2)],
                },
                Mesh3d(mesh.clone()),
                bounds,
                GlobalTransform::IDENTITY,
            ))
            .id();
        let behind = app
            .world_mut()
            .spawn((
                scene_batches::PresentationBatch {
                    sources: vec![(Entity::PLACEHOLDER, 2500)],
                },
                Mesh3d(mesh),
                Aabb::from_min_max(Vec3::new(-0.1, -0.1, 0.2), Vec3::new(0.1, 0.1, 0.3)),
                GlobalTransform::IDENTITY,
            ))
            .id();
        let mut visible = VisibleEntities::default();
        visible
            .get_mut(TypeId::of::<Mesh3d>())
            .extend([front, behind]);
        let camera = app
            .world_mut()
            .spawn((ViewCamera, Camera::default(), visible))
            .id();
        for _ in 0..3 {
            let mut predictor = app.world_mut().resource_mut::<OcclusionPredictor>();
            predictor.observed = true;
            predictor.last = None;
            app.update();
        }
        let predictor = app.world().resource::<OcclusionPredictor>();
        assert!(predictor.gate.open);
        assert_eq!(predictor.last_score.saved, 2500);
        app.world_mut()
            .get_mut::<VisibleEntities>(camera)
            .unwrap()
            .get_mut(TypeId::of::<Mesh3d>())
            .retain(|id| *id != front);
        app.world_mut().resource_mut::<OcclusionPredictor>().last = None;
        app.update();
        assert!(!app.world().resource::<OcclusionPredictor>().gate.open);
    }

    #[test]
    fn masked_originals_are_not_treated_as_neighboring_draws() {
        let mut g = Grid::default();
        for t in face(0.7, -1., 0.) {
            g.raster(1, Mat4::IDENTITY, t);
        }
        assert!(!g.behind(2, rect(0.1)));
        for t in face(0.75, 0., 1.) {
            g.raster(3, Mat4::IDENTITY, t);
        }
        assert!(g.behind(2, rect(0.1)));
        assert!(!g.behind(1, rect(0.1)));
        assert!(!g.behind(3, rect(0.1)));
        g.clear();
        assert!(!g.behind(2, rect(0.1)));
    }

    #[test]
    fn projection_rejects_a_surface_edge_on_to_camera() {
        let mut grid = Grid::default();
        let edge = Triangle([
            Vec3::new(0., -1., 0.3),
            Vec3::new(0., 1., 0.4),
            Vec3::new(0., 1., 0.6),
        ]);
        grid.raster(1, Mat4::IDENTITY, edge);
        assert_eq!(grid.filled, 0);
        for t in face(0.7, 2., 3.) {
            grid.raster(1, Mat4::IDENTITY, t)
        }
        assert_eq!(grid.filled, 0);
    }

    #[test]
    fn empty_geometry_and_lines_produce_no_coverage() {
        use bevy::mesh::Indices;
        let mesh = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0., 0., 0.], [1., 1., 0.]]);
        assert!(surface(&mesh).is_empty());
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        )
        .with_inserted_indices(Indices::U32(vec![0, 1, 2, 2, 0, 500]));
        assert_eq!(surface(&mesh).len(), 1);
    }

    #[test]
    fn a_doorway_is_not_a_solid_box() {
        let mut grid = Grid::default();
        for t in face(0.8, -1., -0.25).into_iter().chain(face(0.8, 0.25, 1.)) {
            grid.raster(1, Mat4::IDENTITY, t);
        }
        assert_eq!(grid.filled, CELLS * 3 / 4);
        assert!(!grid.behind(2, rect(0.1)));
        let panel = Rect {
            lo: Vec2::new(0.1, 0.1),
            hi: Vec2::new(0.25, 0.25),
            nearest: 0.2,
        };
        assert!(grid.behind(2, panel));
        assert!(!grid.behind(1, panel));
        assert!(!grid.behind(
            3,
            Rect {
                nearest: 0.81,
                ..panel
            }
        ));
        assert!(!grid.behind(
            3,
            Rect {
                nearest: 0.8,
                ..panel
            }
        ));
    }
    #[test]
    fn repeated_faces_count_once_and_near_crossings_do_not_count() {
        let mut grid = Grid::default();
        for _ in 0..2 {
            for t in face(0.8, -1., 1.) {
                grid.raster(1, Mat4::IDENTITY, t);
            }
        }
        assert_eq!(grid.filled, CELLS);
        assert!(grid.behind(2, rect(0.1)));
        assert_eq!(grid.mask(), "f".repeat(CELLS / 4));
        grid.clear();
        for z in [1., 1.2, -0.1, f32::NAN] {
            for t in face(z, -1., 1.) {
                grid.raster(1, Mat4::IDENTITY, t);
            }
        }
        assert_eq!(grid.filled, 0);
        let b = Aabb::from_min_max(Vec3::splat(-0.2), Vec3::splat(0.2));
        for p in [
            Vec3::new(0., 0., 0.9),
            Vec3::new(2., 0., 0.5),
            Vec3::new(0., 0., -0.1),
        ] {
            assert!(
                Rect::project(Mat4::IDENTITY, &b, &GlobalTransform::from_translation(p)).is_none()
            );
        }
    }
    #[test]
    fn large_surfaces_with_no_whole_draws_behind_never_start() {
        let mut g = Gate::default();
        let mut s = Score {
            triangles: 1000,
            coverage: 0.75,
            ..default()
        };
        for _ in 0..6 {
            g.observe(s);
        }
        assert!(!g.open);
        s.hidden = 1;
        s.saving = 0.25;
        for _ in 0..2 {
            g.observe(s);
            assert!(!g.open);
        }
        g.observe(s);
        assert!(g.open);
        s.coverage = 0.1;
        s.saving = 0.15;
        g.observe(s);
        assert!(g.open);
        s.coverage = 0.07;
        g.observe(s);
        assert!(!g.open);
        s.coverage = 0.15;
        s.saving = 0.19;
        for _ in 0..4 {
            g.observe(s);
        }
        assert!(!g.open);
    }
    #[test]
    fn candidates_are_marked_on_originals_even_after_parking() {
        let mut app = App::new();
        app.add_message::<AssetEvent<Mesh>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<OccluderIndex>()
            .add_systems(Update, maintain);
        let a = app.world_mut().spawn((Occluder, Disabled)).id();
        let b = app.world_mut().spawn_empty().id();
        let batch = app
            .world_mut()
            .spawn(scene_batches::PresentationBatch {
                sources: vec![(a, 12), (b, 22)],
            })
            .id();
        app.update();
        assert_eq!(
            app.world().resource::<OccluderIndex>().groups[&batch],
            vec![(a, 0)]
        );
        app.world_mut().entity_mut(batch).despawn();
        app.update();
        assert!(app.world().resource::<OccluderIndex>().groups.is_empty());
    }
    #[test]
    fn switching_projection_or_teleporting_discards_history() {
        let mut view = crate::blank_view();
        view.camera_pose.rotation = Quat::IDENTITY.to_array();
        view.camera_pose.position = [0., 0., 10.];
        let a = view.camera_pose;
        let mut b = a;
        b.position[0] = 0.2;
        assert!(!jump(a, b));
        b.position[0] = 7.;
        assert!(jump(a, b));
        b = a;
        b.ortho_height = Some(2.);
        assert!(jump(a, b));
        let mut p = OcclusionPredictor::default();
        let index = OccluderIndex::default();
        p.ready(&view, &index);
        p.gate.open = true;
        p.pose = Some(a);
        p.observed = true;
        assert!(p.ready(&view, &index));
        view.camera_pose = b;
        assert!(!p.ready(&view, &index));
        assert!(!p.observed);
    }
}
