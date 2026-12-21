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
            Some("1") => Self::Fixed(Level::One),
            Some("2") => Self::Fixed(Level::Two),
            Some(_) => Self::Fixed(Level::Full),
        }
    }

    pub(super) fn enabled(self, scene: bool) -> bool {
        match self {
            Self::Scene => scene,
            Self::Fixed(Level::Full) => false,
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

// 每帧最多生成一份。限制源顶点和索引，避免大件在浏览器主线程上反复分桶。
const MAX_CORNERS: usize = 60_000;

pub(super) fn generate(mesh: &Mesh, level: Level) -> Option<Mesh> {
    let ratio = match level {
        Level::One => 0.5,
        Level::Two => 0.15,
        Level::Full => return None,
    };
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
    reduced(points, normals, ids, min, (max - min).max_element(), ratio)
}

// 仅合并显示网格的顶点。保留朝向和逐角法线，丢弃坍缩的面。
fn reduced(
    points: &[[f32; 3]],
    normals: &[[f32; 3]],
    indices: &[u32],
    min: Vec3,
    span: f32,
    ratio: f32,
) -> Option<Mesh> {
    if span <= 0. || !span.is_finite() {
        return None;
    }
    let target = (indices.len() as f32 * ratio) as usize;
    let mut best = None;
    let mut distance = usize::MAX;
    for grid in [128., 80., 52., 36., 24., 18., 14., 10., 8., 6., 4.] {
        let mut cells = HashMap::new();
        let mut remap = Vec::with_capacity(points.len());
        for &p in points {
            let cell = ((Vec3::from_array(p) - min) * (grid / span))
                .round()
                .as_ivec3();
            let next = cells.len();
            let id = cells.entry(cell).or_insert((next, Vec3::ZERO, 0u32));
            id.1 += Vec3::from_array(p);
            id.2 += 1;
            remap.push(id.0);
        }
        let mut centers = vec![Vec3::ZERO; cells.len()];
        for (_, (i, sum, n)) in cells {
            centers[i] = sum / n as f32;
        }
        // 先排除无法达到最低简化比例的网格，避免为每一档重复复制法线和顶点。
        let distinct_faces = indices
            .chunks_exact(3)
            .filter(|face| {
                let [a, b, c] = [face[0], face[1], face[2]].map(|x| remap[x as usize]);
                a != b && b != c && a != c
            })
            .count();
        if distinct_faces * 30 > indices.len() * 7 && grid > 6. {
            continue;
        }
        let mut compact = Vec::with_capacity(distinct_faces * 3);
        let mut vertex = Vec::new();
        let mut normal = Vec::new();
        let mut seen = HashMap::new();
        for face in indices.chunks_exact(3) {
            let [a, b, c] = [face[0], face[1], face[2]].map(|x| remap[x as usize]);
            if a == b || b == c || a == c {
                continue;
            }
            let area = (centers[b] - centers[a]).cross(centers[c] - centers[a]);
            if !area.is_finite() || area.length_squared() <= f32::EPSILON * f32::EPSILON {
                continue;
            }
            for &i in face {
                let cell = remap[i as usize];
                let n = normals[i as usize];
                let key = (cell, n.map(f32::to_bits));
                let index = seen.entry(key).or_insert_with(|| {
                    let id = vertex.len() as u32;
                    vertex.push(centers[cell].to_array());
                    normal.push(n);
                    id
                });
                compact.push(*index);
            }
        }
        let n = compact.len();
        if n >= 12 && n * 10 <= indices.len() * 7 && n.abs_diff(target) < distance {
            distance = n.abs_diff(target);
            best = Some((vertex, normal, compact));
        }
        if n <= target || grid <= 6. && n == indices.len() {
            break;
        }
    }
    let (v, n, i) = best?;
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, v);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, n);
    mesh.insert_indices(Indices::U32(i));
    Some(mesh)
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
    fn unsafe_or_oversized_meshes_have_no_proxy() {
        let mut sphere = Sphere::new(1.).mesh().uv(32, 20);
        sphere.insert_indices(Indices::U32(vec![u32::MAX; 768]));
        assert!(generate(&sphere, One).is_none());
        sphere.insert_indices(Indices::U32(vec![0; MAX_CORNERS + 3]));
        assert!(generate(&sphere, Two).is_none());
    }
}
