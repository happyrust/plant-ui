//! Lossless compaction happens once, before an asset is shared by model instances.
use super::*;
use anyhow::ensure;
use std::sync::Mutex;

#[derive(Clone, Copy, Resource, Default)]
pub(crate) struct Options {
    pub dedup: bool,
    pub occlusion: occlusion::Mode,
    pub timestamps: bool,
    pub batches: bool,
    pub diagnostics: bool,
}

impl Options {
    pub fn parse(search: &str) -> Self {
        let param = |key| {
            search
                .trim_start_matches('?')
                .split('&')
                .filter_map(|entry| entry.split_once('='))
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v)
        };
        Self {
            dedup: param("mesh_opt") == Some("dedup"),
            occlusion: occlusion::Mode::from_value(param("gpu_occlusion")),
            timestamps: param("gpu") != Some("0"),
            batches: param("batch_opt") == Some("1"),
            diagnostics: param("batch_stats") == Some("1"),
        }
    }
    // The replay needs the same decode stages for timed and diagnostic runs.
    #[cfg(any(test, target_arch = "wasm32"))]
    fn direct_geometry(self, replay: bool) -> bool {
        !replay && !self.dedup && !self.diagnostics
    }

    pub fn startup() -> Self {
        #[cfg(target_arch = "wasm32")]
        let raw = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .unwrap_or_default();
        #[cfg(not(target_arch = "wasm32"))]
        let raw = std::env::var("PLANT_UI_VIEW_OPTIONS").unwrap_or_default();
        Self::parse(&raw)
    }
}

#[derive(Clone, Resource, Default)]
pub(crate) struct Inventory(Arc<Mutex<HashMap<String, MeshInfo>>>);
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshInfo {
    pub before: usize,
    pub after: usize,
    pub indices: usize,
    pub fingerprint: u64,
}
impl Inventory {
    pub fn lookup(&self, key: &str) -> Option<MeshInfo> {
        self.0.lock().ok()?.get(key).copied()
    }
    fn note(&self, key: String, info: MeshInfo) {
        if let Ok(mut lock) = self.0.lock() {
            if lock.len() >= 131072 {
                lock.clear();
            }
            lock.insert(key, info);
        }
    }
}

#[derive(TypePath)]
pub(super) struct MeshLoader {
    options: Options,
    inventory: Inventory,
}
impl FromWorld for MeshLoader {
    fn from_world(world: &mut World) -> Self {
        Self {
            options: world.get_resource::<Options>().copied().unwrap_or_default(),
            inventory: world
                .get_resource::<Inventory>()
                .cloned()
                .unwrap_or_default(),
        }
    }
}

impl AssetLoader for MeshLoader {
    type Asset = Mesh;
    type Settings = ();
    type Error = anyhow::Error;
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        ctx: &mut LoadContext<'_>,
    ) -> Result<Mesh, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        #[cfg(target_arch = "wasm32")]
        if self.options.direct_geometry(cfg!(feature = "viewport-bench")) {
            // Queue only the main-thread work. Worker failure keeps the original bytes.
            let prepared = mesh_worker::prepare(&bytes).await;
            let coarse = ctx.path().path().parent() == Some(std::path::Path::new(mesh_source::LOD_DIR));
            return scene_decode::mesh(move || {
                if let Some(geometry) = prepared {
                    return Ok(geometry.into_mesh());
                }
                mesh_lod_decode::decode(&bytes).ok_or_else(|| {
                    if coarse {
                        anyhow::anyhow!("invalid display mesh")
                    } else {
                        anyhow::anyhow!("invalid PlantMesh geometry")
                    }
                })
            })
            .await;
        }
        let decode = || {
            if ctx.path().path().parent() == Some(std::path::Path::new(mesh_source::LOD_DIR)) {
                return mesh_lod_decode::decode(&bytes)
                    .ok_or_else(|| anyhow::anyhow!("invalid display mesh"));
            }
            ensure!(bytes.len() >= 60, "short PlantMesh archive");
            #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
            cpu_probe::mark("assetStart");
            let mut data = PlantMesh::des_from_bytes(&bytes)?;
            #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
            cpu_probe::mark("assetRead");
            let before = data.vertices.len();
            prepare(&mut data, self.options.dedup)?;
            #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
            cpu_probe::mark("assetPrepared");
            if self.options.diagnostics {
                use std::hash::{Hash, Hasher};
                let mut digest = std::collections::hash_map::DefaultHasher::new();
                for v in data.vertices.iter().chain(&data.normals) {
                    v.to_array().map(f32::to_bits).hash(&mut digest);
                }
                data.indices.hash(&mut digest);
                self.inventory.note(
                    ctx.path().path().to_string_lossy().into_owned(),
                    MeshInfo {
                        before,
                        after: data.vertices.len(),
                        indices: data.indices.len(),
                        fingerprint: digest.finish(),
                    },
                );
            }
            let mesh = data.gen_bevy_mesh();
            #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
            cpu_probe::mark("assetDone");
            Ok(mesh)
        };
        #[cfg(target_arch = "wasm32")]
        {
            scene_decode::mesh(decode).await
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            decode()
        }
    }
    fn extensions(&self) -> &[&str] {
        &["mesh"]
    }
}

// PlantMesh currently exposes precisely two render attributes. Only identical
// attribute tuples may share an index. No position-only welding at hard edges.
fn prepare(data: &mut PlantMesh, compact: bool) -> anyhow::Result<()> {
    let n = data.vertices.len();
    ensure!(data.indices.len().is_multiple_of(3), "incomplete triangle");
    ensure!(
        data.indices.iter().all(|&i| (i as usize) < n),
        "index outside vertex array"
    );
    ensure!(
        data.vertices
            .iter()
            .chain(&data.normals)
            .all(|v| v.is_finite()),
        "non-finite mesh attribute"
    );
    if !compact || n == 0 || data.normals.len() != n || data.indices.is_empty() {
        return Ok(());
    }
    ensure!(n <= u32::MAX as usize, "mesh exceeds u32 index range");
    let mut first = HashMap::with_capacity(n);
    let mut remap = Vec::with_capacity(n);
    let mut kept = 0usize;
    for i in 0..n {
        let key = (
            data.vertices[i].to_array().map(f32::to_bits),
            data.normals[i].to_array().map(f32::to_bits),
        );
        let idx = first.entry(key).or_insert_with(|| {
            data.vertices[kept] = data.vertices[i];
            data.normals[kept] = data.normals[i];
            kept += 1;
            (kept - 1) as u32
        });
        remap.push(*idx);
    }
    if kept != n {
        for i in &mut data.indices {
            *i = remap[*i as usize];
        }
        data.vertices.truncate(kept);
        data.normals.truncate(kept);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> PlantMesh {
        PlantMesh {
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ZERO, Vec3::X, Vec3::Y],
            normals: vec![Vec3::Z; 6],
            indices: vec![0, 1, 2, 5, 4, 3],
            ..default()
        }
    }
    fn expanded(m: &PlantMesh) -> Vec<([u32; 3], [u32; 3])> {
        m.indices
            .iter()
            .map(|&i| {
                (
                    m.vertices[i as usize].to_array().map(f32::to_bits),
                    m.normals[i as usize].to_array().map(f32::to_bits),
                )
            })
            .collect()
    }
    #[test]
    fn exact_corners_and_winding_survive() {
        let mut m = sample();
        let before = expanded(&m);
        prepare(&mut m, false).unwrap();
        assert_eq!(m.vertices.len(), 6);
        prepare(&mut m, true).unwrap();
        assert_eq!(m.indices, [0, 1, 2, 2, 1, 0]);
        assert_eq!(m.vertices.len(), 3);
        assert_eq!(expanded(&m), before);
        prepare(&mut m, true).unwrap();
        assert_eq!(expanded(&m), before);
        assert!(matches!(
            m.gen_bevy_mesh().indices(),
            Some(bevy::mesh::Indices::U32(_))
        ));
    }
    #[test]
    fn sharp_edges_signed_zero_and_unused_bounds_survive() {
        let mut m = sample();
        m.normals[3] = -Vec3::Z;
        m.vertices[4].z = -0.;
        m.vertices.push(Vec3::splat(90.));
        m.normals.push(Vec3::Z);
        let before = expanded(&m);
        prepare(&mut m, true).unwrap();
        assert_eq!(m.vertices.len(), 6);
        assert_eq!(expanded(&m), before);
        assert!(m.vertices.contains(&Vec3::splat(90.)));
    }
    #[test]
    fn invalid_geometry_is_rejected_before_remapping() {
        let mut m = sample();
        m.indices[3] = 77;
        assert!(prepare(&mut m, true).is_err());
        let mut m = sample();
        m.indices.pop();
        assert!(prepare(&mut m, false).is_err());
        let mut m = sample();
        m.vertices[2].y = f32::NAN;
        assert!(prepare(&mut m, true).is_err());
        let mut m = sample();
        m.normals.clear();
        prepare(&mut m, true).unwrap();
        assert_eq!(m.vertices.len(), 6);
    }
    #[test]
    fn worker_never_skips_compaction_or_profile_samples() {
        let ordinary = Options::parse("scene_worker=auto");
        assert!(ordinary.direct_geometry(false));
        assert!(!ordinary.direct_geometry(true));
        assert!(!Options::parse("mesh_opt=dedup").direct_geometry(false));
        assert!(!Options::parse("batch_stats=1").direct_geometry(false));
    }

    #[test]
    fn options_are_opt_in() {
        assert!(!Options::parse("").dedup);
        assert!(!Options::parse("?mesh_opt=off&mesh_opt=dedup").dedup);
        let cfg = Options::parse("?mesh_opt=dedup&batch_stats=1&batch_opt=1");
        assert!(cfg.dedup && cfg.diagnostics && cfg.batches);
    }
    #[test]
    fn real_meshes_when_fixture_root_is_available() {
        let Some(dir) = std::env::var_os("PLANT_UI_TEST_MESHES") else {
            return;
        };
        let root = std::path::PathBuf::from(dir);
        let rows: serde_json::Value = serde_json::from_str(include_str!(
            "../../plant-ui-app/src/fixtures/pipe26229-member-records.json"
        ))
        .unwrap();
        let mut counts = (0, 0);
        for g in rows.as_array().unwrap() {
            for row in g.as_array().unwrap() {
                let hash = row["insts"][0]["geo_hash"].as_str().unwrap();
                let b = std::fs::read(root.join(format!("{hash}.mesh"))).unwrap();
                let mut m = PlantMesh::des_from_bytes(&b).unwrap();
                let corners = expanded(&m);
                counts.0 += m.vertices.len();
                prepare(&mut m, true).unwrap();
                counts.1 += m.vertices.len();
                assert_eq!(expanded(&m), corners);
            }
        }
        println!("source vertex tuples {counts:?}");
        assert_eq!(counts.0, 13476);
        assert_eq!(counts.1, 5548);
    }
}
