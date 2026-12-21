//! Model inventory is intentionally separate from actual GPU submissions.
//! Bevy can split a group by phase, visibility or pipeline.
use super::*;
use plant_ui::viewport_stats::BatchStats;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default)]
struct Counts {
    instances: u64,
    triangles: u64,
    max_triangles: u64,
    bins: HashMap<(AssetId<Mesh>, Material), u64>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Material {
    Standard(AssetId<StandardMaterial>),
    Look(AssetId<SglLookMaterial>),
}
type Instances<'w, 's> = Query<
    'w,
    's,
    (
        &'static Mesh3d,
        &'static ModelPickTarget,
        Option<&'static MeshMaterial3d<StandardMaterial>>,
        Option<&'static MeshMaterial3d<SglLookMaterial>>,
    ),
    With<ModelMesh>,
>;

pub(super) fn collect(
    options: Res<mesh_opt::Options>,
    inventory: Res<mesh_opt::Inventory>,
    models: Instances,
    meshes: Res<Assets<Mesh>>,
    materials: Res<LookMaterials>,
    mut view: ResMut<View3d>,
    mut previous: Local<Option<(u64, usize, usize, usize)>>,
    mut tick: Local<u32>,
) {
    if !options.diagnostics || !view.loading_meshes.is_empty() || !view.pending_models.is_empty() {
        return;
    }
    *tick = tick.wrapping_add(1);
    let revision = (
        view.pick_revision,
        meshes.len(),
        materials.len(),
        view.failed_mesh_count(),
    );
    if *previous == Some(revision) && !tick.is_multiple_of(120) {
        return;
    }
    *previous = Some(revision);
    let mut stats = BatchStats::default();
    let mut types: BTreeMap<&str, Counts> = BTreeMap::new();
    let mut bins = HashMap::new();
    let mut ids = HashSet::new();
    let mut unique = HashSet::new();
    let mut fingerprints = HashSet::new();
    let mut faces = 0u64;
    for (handle, pick, standard, look) in &models {
        let Some(mesh) = meshes.get(handle.id()) else {
            continue;
        };
        let material = match (standard, look) {
            (Some(m), None) => Material::Standard(m.0.id()),
            (None, Some(m)) => Material::Look(m.0.id()),
            _ => continue,
        };
        let key = (handle.id(), material);
        ids.insert(material);
        *bins.entry(key).or_insert(0usize) += 1;
        let triangles = stats::triangle_count(mesh);
        faces += triangles;
        let row = types.entry(pick.noun.as_ref()).or_default();
        row.instances += 1;
        row.triangles += triangles;
        row.max_triangles = row.max_triangles.max(triangles);
        *row.bins.entry(key).or_default() += 1;
        if !unique.insert(handle.id()) {
            continue;
        }
        if let Some(info) = handle
            .0
            .path()
            .and_then(|p| inventory.lookup(&p.path().to_string_lossy()))
        {
            stats.source_vertices += info.before as u64;
            stats.vertices += info.after as u64;
            stats.indices += info.indices as u64;
            if !fingerprints.insert((info.fingerprint, info.after, info.indices)) {
                stats.duplicate_meshes += 1
            }
        } else {
            let count = mesh.count_vertices() as u64;
            stats.vertices += count;
            stats.source_vertices += count;
            stats.indices += mesh.indices().map_or(0, |v| v.len() as u64);
        }
    }
    stats.groups = bins.len() as u64;
    stats.singletons = bins.values().filter(|&&n| n == 1).count() as u64;
    stats.materials = ids.len() as u64;
    stats.duplicate_materials = materials.duplicate_count() as u64;
    let rows:Vec<_>=types.iter().map(|(name,c)|serde_json::json!({
        "type":name, "instances":c.instances,"triangles":c.triangles,"maxTriangles":c.max_triangles,
        "groups":c.bins.len(),"instancesPerGroup":c.instances as f64/c.bins.len().max(1) as f64,
        "triangleShare":c.triangles as f64/faces.max(1) as f64,
        "singletons": c.bins.values().filter(|&&n|n==1).count()
    })).collect();
    let json = serde_json::json!({
        "sourceVertices":stats.source_vertices,"vertices":stats.vertices,"indices":stats.indices,
        "materials":stats.materials,"meshes":unique.len(),"groups":stats.groups,
        "singletons":stats.singletons,"duplicateGeometryCandidates":stats.duplicate_meshes,
        "duplicateMaterialKeys":stats.duplicate_materials,"byType":rows,
        "instances":bins.values().sum::<usize>(),"triangles":faces
    });
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsValue;
        let global = js_sys::global();
        if let Ok(value) = js_sys::JSON::parse(&json.to_string()) {
            let _ = js_sys::Reflect::set(&global, &JsValue::from_str("__plantStats"), &value);
        }
        let number = |name: &str| js_sys::Reflect::get(&global, &name.into()).ok()?.as_f64();
        stats.main_draws = number("__plantMainDraws").map(|x| x as u32);
        stats.gpu_ms = number("__plantGpuMs").map(|x| x as f32);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if view.stats.batches.as_ref() != Some(&stats) {
        info!("viewport inventory {json}");
    }
    view.stats.batches = Some(stats);
}
