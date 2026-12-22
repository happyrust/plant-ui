//! 显式指定 lod 时才在本地生成显示副本。原网格一直供拾取和编辑使用。
use bevy::platform::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::mesh::PrimitiveTopology;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Level {
    Full,
    One,
    Two,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Mode {
    Scene,
    Auto,
    Adaptive,
    Fixed(Level),
}

impl Default for Mode {
    fn default() -> Self {
        #[cfg(target_arch = "wasm32")]
        let raw = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .unwrap_or_default();
        #[cfg(not(target_arch = "wasm32"))]
        let raw = std::env::var("PLANT_UI_VIEW_OPTIONS").unwrap_or_default();
        Self::parse(&raw)
    }
}

impl Mode {
    pub(super) fn parse(raw: &str) -> Self {
        match raw
            .trim_start_matches('?')
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == "lod")
            .map(|(_, value)| value)
        {
            None => Self::Scene,
            Some("auto") => Self::Auto,
            Some("adaptive") => Self::Adaptive,
            Some("1") => Self::Fixed(Level::One),
            Some("2") => Self::Fixed(Level::Two),
            Some(_) => Self::Fixed(Level::Full),
        }
    }

    pub(super) fn enabled(self, scene: bool) -> bool {
        match self {
            Self::Scene => scene,
            // Adaptive waits for visible model instances before requesting a proxy.
            Self::Adaptive | Self::Fixed(Level::Full) => false,
            _ => true,
        }
    }

    pub(super) fn choose(self, pixels: f32, previous: Option<Level>) -> Level {
        use Level::*;
        if self == Self::Scene {
            return if super::level(previous == Some(One), pixels) {
                One
            } else {
                Full
            };
        }
        if !pixels.is_finite() || pixels <= 0. {
            return Full;
        }
        match self {
            Self::Fixed(level) => level,
            // 首帧按 120/30 个逻辑像素选档，随后在两个阈值两侧各保留 15%。
            _ => match previous {
                Some(Full) if pixels >= 102. => Full,
                Some(Two) if pixels <= 34.5 => Two,
                Some(One) if (25.5..=138.).contains(&pixels) => One,
                _ if pixels > 120. => Full,
                _ if pixels < 30. => Two,
                _ => One,
            },
        }
    }
}

// 每帧最多生成一份。限制源顶点和索引，避免大件在浏览器中长时间占用主线程。
const MAX_CORNERS: usize = 60_000;

pub(super) fn generate(mesh: &Mesh, level: Level) -> Option<Mesh> {
    if level == Level::Full {
        return None;
    }
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let VertexAttributeValues::Float32x3(points) =
        mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()?
    else {
        return None;
    };
    let VertexAttributeValues::Float32x3(normals) =
        mesh.try_attribute(Mesh::ATTRIBUTE_NORMAL).ok()?
    else {
        return None;
    };
    let indices = mesh.try_indices_option().ok()??;
    if points.len() > MAX_CORNERS
        || points.len() != normals.len()
        || !(super::MIN_TRIANGLES as usize * 3..=MAX_CORNERS).contains(&indices.len())
        || !indices.len().is_multiple_of(3)
        || indices.iter().any(|i| i >= points.len())
        || !points
            .iter()
            .chain(normals)
            .all(|p| Vec3::from_array(*p).is_finite())
    {
        return None;
    }
    let converted;
    let ids = match indices {
        Indices::U32(values) => values.as_slice(),
        Indices::U16(values) => {
            converted = values.iter().copied().map(u32::from).collect::<Vec<_>>();
            converted.as_slice()
        }
    };
    let (min, max) = points.iter().fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(a, b), &v| (a.min(Vec3::from_array(v)), b.max(Vec3::from_array(v))),
    );
    reduced(points, normals, ids, min, (max - min).max_element(), level)
}

// Collapse only edges in a closed fan. Position buckets used to erase detached
// features, move the rims of open pipes and join opposite sides of a bend.
#[derive(Clone, Copy)]
struct Face {
    vertices: [usize; 3],
    corners: [usize; 3],
    normal: Vec3,
}

fn face_normal(p: &[Vec3], [a, b, c]: [usize; 3]) -> Vec3 {
    (p[b] - p[a]).cross(p[c] - p[a]).normalize_or_zero()
}

// For each triangle around u, the two other vertices form a directed edge.
// Require a single cycle, without duplicate outgoing edges or disconnected fans.
fn closed_ring(u: usize, fan: &[usize], faces: &[Face], ring: &mut [usize]) -> bool {
    let mut ends = [0; MAX_FAN];
    for (j, &f) in fan.iter().enumerate() {
        let t = faces[f].vertices;
        let Some(i) = t.iter().position(|&x| x == u) else {
            return false;
        };
        let start = t[(i + 1) % 3];
        if ring[..j].contains(&start) {
            return false;
        }
        ring[j] = start;
        ends[j] = t[(i + 2) % 3];
    }
    let mut next = ring[0];
    for j in 0..fan.len() {
        let Some(i) = ring.iter().position(|&v| v == next) else {
            return false;
        };
        next = ends[i];
        if next == ring[0] {
            return j + 1 == fan.len();
        }
    }
    false
}

// Limit work on high-valence poles. A triangle fan of three or fewer faces
// can be the last tetrahedron of a component and is never collapsed.
const MAX_FAN: usize = 24;
const MAX_PASSES: usize = 16;
const MAX_VALENCE: usize = 32;

struct Surface {
    positions: Vec<Vec3>,
    faces: Vec<Face>,
    incident: Vec<Vec<usize>>,
    error: Vec<f32>,
}

impl Surface {
    // Keep the original face normal through all passes to bound accumulated
    // rotation. The cost is in fractions of the longest side of the source.
    fn candidate(&self, u: usize, ring: &[usize], limit: f32) -> Option<(usize, f32)> {
        let fan = &self.incident[u];
        let mut best = None;
        let mut score = limit;
        'edge: for &v in ring {
            let delta = self.positions[v] - self.positions[u];
            let mut error = self.error[u];
            for &f in fan {
                let face = self.faces[f];
                error = error.max(self.error[u] + face.normal.dot(delta).abs());
                if error > score {
                    continue 'edge;
                }
                if face.vertices.contains(&v) {
                    continue;
                }
                let new = face.vertices.map(|x| if x == u { v } else { x });
                if face_normal(&self.positions, new).dot(face.normal) < 0.75 {
                    continue 'edge;
                }
            }
            let cost = error + delta.length_squared() * 0.03;
            if cost >= score {
                continue;
            }
            // A third common neighbor would pinch two sheets together.
            for &f in &self.incident[v] {
                for w in self.faces[f].vertices {
                    if w != v
                        && ring.contains(&w)
                        && !fan.iter().any(|&k| {
                            self.faces[k].vertices.contains(&v)
                                && self.faces[k].vertices.contains(&w)
                        })
                    {
                        continue 'edge;
                    }
                }
            }
            score = cost;
            best = Some((v, error));
        }
        best
    }

    fn reduce(&mut self, normals: &[[f32; 3]], attributes: &[Vec<usize>], level: Level) {
        let (ratio, tolerance) = match level {
            // Screen tests on the frozen pipe fittings bound the cost of each
            // collapse. The ratios are targets, not guaranteed output sizes.
            Level::One => (0.5, 0.019),
            Level::Two => (0.15, 0.037),
            Level::Full => return,
        };
        let target = (self.faces.len() as f32 * ratio) as usize;
        let mut locked = vec![false; self.positions.len()];
        for pass in 0..MAX_PASSES {
            for fan in &mut self.incident {
                fan.clear();
            }
            locked.fill(false);
            for (i, face) in self.faces.iter().enumerate() {
                for v in face.vertices {
                    self.incident[v].push(i);
                }
            }
            let mut live = self.faces.len();
            let limit = tolerance * [0.05, 0.15, 0.4, 1.][pass.min(3)];
            for (u, fan) in self.incident.iter().enumerate() {
                if live <= target {
                    break;
                }
                if locked[u] || !(4..=MAX_FAN).contains(&fan.len()) {
                    continue;
                }
                let mut buffer = [0; MAX_FAN];
                let ring = &mut buffer[..fan.len()];
                if !closed_ring(u, fan, &self.faces, ring)
                    || ring
                        .iter()
                        .any(|&v| locked[v] || self.incident[v].len() > MAX_VALENCE)
                {
                    continue;
                }
                let Some((v, error)) = self.candidate(u, ring, limit) else {
                    continue;
                };
                self.error[v] = self.error[v].max(error);
                // Keep the fans disjoint until adjacency is rebuilt on the next pass.
                locked[u] = true;
                for &n in ring.iter() {
                    locked[n] = true;
                }
                for &f in fan {
                    let face = &mut self.faces[f];
                    if face.vertices.contains(&v) {
                        face.normal = Vec3::ZERO;
                        live -= 1;
                    } else {
                        let j = face
                            .vertices
                            .iter()
                            .position(|&x| x == u)
                            .expect("incident face contains its vertex");
                        face.vertices[j] = v;
                        // Preserve separate normals at a shared position. Reuse the
                        // source corner whose normal is closest to this side.
                        let n = Vec3::from_array(normals[face.corners[j]]);
                        let dot = |i: usize| Vec3::from_array(normals[i]).dot(n);
                        face.corners[j] = *attributes[v]
                            .iter()
                            .max_by(|&&a, &&b| dot(a).total_cmp(&dot(b)))
                            .expect("a referenced position has a source normal");
                    }
                }
            }
            let unchanged = live == self.faces.len();
            self.faces.retain(|f| f.normal != Vec3::ZERO);
            if live <= target || (pass >= 3 && unchanged) {
                break;
            }
        }
    }
}

fn reduced(
    points: &[[f32; 3]],
    normals: &[[f32; 3]],
    indices: &[u32],
    min: Vec3,
    span: f32,
    level: Level,
) -> Option<Mesh> {
    if span <= 0. || !span.is_finite() {
        return None;
    }
    let mut by_position = HashMap::with_capacity(points.len());
    let mut positions = Vec::new();
    let mut vertex = Vec::with_capacity(points.len());
    let mut attributes: Vec<Vec<usize>> = Vec::new();
    for &p in points {
        let key = p.map(|x| if x == 0. { 0 } else { x.to_bits() });
        let id = *by_position.entry(key).or_insert_with(|| {
            positions.push((Vec3::from_array(p) - min) / span);
            attributes.push(Vec::new());
            positions.len() - 1
        });
        vertex.push(id);
    }
    let mut faces = Vec::with_capacity(indices.len() / 3);
    for tri in indices.chunks_exact(3) {
        let corners = [tri[0], tri[1], tri[2]].map(|i| i as usize);
        let vertices = corners.map(|i| vertex[i]);
        let normal = face_normal(&positions, vertices);
        if normal != Vec3::ZERO {
            for i in corners {
                let attrs = &mut attributes[vertex[i]];
                if !attrs.iter().any(|&a| normals[a] == normals[i]) {
                    if attrs.len() >= MAX_VALENCE {
                        return None;
                    }
                    attrs.push(i);
                }
            }
            faces.push(Face {
                vertices,
                corners,
                normal,
            });
        }
    }
    let original = faces.len();
    if original < super::MIN_TRIANGLES as usize {
        return None;
    }
    let mut surface = Surface {
        incident: vec![Vec::new(); positions.len()],
        error: vec![0.; positions.len()],
        positions,
        faces,
    };
    surface.reduce(normals, &attributes, level);
    let faces = surface.faces;
    if faces.len() < 4 || faces.len() * 10 > original * 7 {
        return None;
    }
    let mut map = HashMap::new();
    let mut vertex = Vec::new();
    let mut normal = Vec::new();
    let mut compact = Vec::with_capacity(faces.len() * 3);
    for face in faces {
        for i in face.corners {
            let key = (points[i].map(f32::to_bits), normals[i].map(f32::to_bits));
            let id = map.entry(key).or_insert_with(|| {
                let id = vertex.len() as u32;
                vertex.push(points[i]);
                normal.push(normals[i]);
                id
            });
            compact.push(*id);
        }
    }
    Some(
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vertex)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normal)
        .with_inserted_indices(Indices::U32(compact)),
    )
}

#[cfg(test)]
mod tests {
    use super::super::triangle_count;
    use super::*;
    use Level::*;

    #[test]
    fn query_and_logical_pixel_thresholds() {
        assert_eq!(Mode::parse("?batch_stats=1"), Mode::Scene);
        assert_eq!(Mode::parse("lod=off"), Mode::Fixed(Full));
        assert_eq!(Mode::parse("?lod=adaptive"), Mode::Adaptive);
        assert_eq!(Mode::parse("lod=off&lod=adaptive"), Mode::Fixed(Full));
        assert!(!Mode::Adaptive.enabled(true));
        assert!(Mode::Auto.enabled(false));
        assert_eq!(Mode::parse("lod=0&lod=1"), Mode::Fixed(Full));
        assert_eq!(Mode::parse("?lod=1").choose(500., None), One);
        assert_eq!(Mode::parse("?lod=2").choose(500., None), Two);
        let auto = Mode::parse("?batch_stats=1&lod=auto");
        for (x, expected) in [
            (29., Two),
            (30., One),
            (120., One),
            (121., Full),
            (f32::NAN, Full),
        ] {
            assert_eq!(auto.choose(x, None), expected);
        }
        for (x, prior, expected) in [
            (102., Full, Full),
            (101., Full, One),
            (34.5, Two, Two),
            (35., Two, One),
            (25., One, Two),
            (25.5, One, One),
            (138., One, One),
            (139., One, Full),
        ] {
            assert_eq!(auto.choose(x, Some(prior)), expected);
        }
    }

    #[test]
    fn proxies_are_indexed_triangle_lists_and_reduce_detail() {
        let sphere = Sphere::new(1.).mesh().uv(32, 20);
        let one = generate(&sphere, One).unwrap();
        let two = generate(&sphere, Two).unwrap();
        assert!(triangle_count(&one) * 10 <= triangle_count(&sphere) * 7);
        assert!(triangle_count(&two) < triangle_count(&one));
        for proxy in [one, two] {
            assert!(triangle_count(&proxy) > 0);
            assert!(
                proxy
                    .indices()
                    .unwrap()
                    .iter()
                    .all(|i| i < proxy.count_vertices())
            );
        }
    }

    #[test]
    fn detached_detail_survives_even_when_smaller_than_a_grid_cell() {
        let mut source = Sphere::new(1.).mesh().uv(32, 20);
        let mut detail = Cuboid::new(0.01, 0.01, 0.01).mesh().build();
        detail.translate_by(Vec3::new(1.25, 0., 0.));
        source.merge(&detail).unwrap();
        for level in [One, Two] {
            let proxy = generate(&source, level).unwrap();
            let positions = proxy
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap();
            let mut corners = 0;
            for face in proxy
                .indices()
                .unwrap()
                .iter()
                .collect::<Vec<_>>()
                .chunks_exact(3)
            {
                let count = face.iter().filter(|&&i| positions[i][0] > 1.2).count();
                assert!(count == 0 || count == 3, "a face bridges separate parts");
                corners += count;
            }
            assert!(corners >= 12, "missing solid detail in {level:?}");
        }
    }

    #[test]
    fn unsafe_or_oversized_meshes_have_no_proxy() {
        let mut sphere = Sphere::new(1.).mesh().uv(32, 20);
        sphere.insert_indices(Indices::U32(vec![u32::MAX; 768]));
        assert!(generate(&sphere, One).is_none());
        sphere.insert_indices(Indices::U32(vec![0; MAX_CORNERS + 3]));
        assert!(generate(&sphere, Two).is_none());
    }

    #[test]
    fn open_boundaries_and_sharp_corner_attributes_survive() {
        let mut source = Sphere::new(1.).mesh().uv(32, 20);
        let mut detail = Cuboid::new(0.01, 0.01, 0.01).mesh().build();
        detail.translate_by(Vec3::new(1.25, 0., 0.));
        let indices = detail
            .indices()
            .unwrap()
            .iter()
            .skip(6)
            .map(|i| i as u32)
            .collect();
        detail.insert_indices(Indices::U32(indices));
        source.merge(&detail).unwrap();
        let corners = |m: &Mesh| {
            let attr = |a| m.attribute(a).unwrap().as_float3().unwrap();
            let (p, n) = (attr(Mesh::ATTRIBUTE_POSITION), attr(Mesh::ATTRIBUTE_NORMAL));
            m.indices()
                .unwrap()
                .iter()
                .filter(|&i| p[i][0] > 1.2)
                .map(|i| (p[i], n[i]))
                .collect::<Vec<_>>()
        };
        let expected = corners(&source);
        assert_eq!(expected.len(), 30);
        for level in [One, Two] {
            let proxy = generate(&source, level).unwrap();
            assert_eq!(corners(&proxy), expected);
        }
    }

    #[test]
    fn rejects_split_and_reversed_fans() {
        let ring = |arcs: [[usize; 2]; 4]| {
            let faces = arcs.map(|[a, b]| Face {
                vertices: [0, a, b],
                corners: [0, a, b],
                normal: Vec3::Z,
            });
            closed_ring(0, &[0, 1, 2, 3], &faces, &mut [0; 4])
        };
        assert!(ring([[1, 2], [3, 4], [2, 3], [4, 1]]));
        assert!(!ring([[1, 2], [2, 1], [3, 4], [4, 3]]));
        assert!(!ring([[1, 2], [3, 2], [3, 4], [4, 1]]));
        assert!(!ring([[1, 2], [2, 3], [3, 4], [4, 5]]));
    }

    #[test]
    fn zero_area_faces_do_not_count_as_simplification() {
        let mut cube = Mesh::from(Cuboid::default());
        let mut indices: Vec<_> = cube.indices().unwrap().iter().map(|i| i as u32).collect();
        indices.resize(900, 0);
        cube.insert_indices(Indices::U32(indices));
        assert!(generate(&cube, Two).is_none());
    }
}
