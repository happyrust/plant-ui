//! Coincident pipe ends can pass an equal-depth test in either order.
//! On GL, stabilize both E3D passes before Bevy assigns dynamic uniform offsets.
use super::{SglLookPost, mesh_source};
use bevy::asset::{AssetPath, UntypedAssetId};
use bevy::core_pipeline::{core_3d::Opaque3d, prepass::Opaque3dPrepass};
use bevy::math::Affine3Ext;
use bevy::pbr::{MeshUniform, RenderMeshInstances};
use bevy::prelude::*;
use bevy::render::{
    GpuResourceAppExt, Render, RenderSystems,
    batching::no_gpu_preprocessing::BatchedInstanceBuffer,
    mesh::RenderMesh,
    render_asset::RenderAssets,
    render_phase::{
        BinnedPhaseItem, BinnedRenderPhase, BinnedRenderPhaseType, ViewBinnedRenderPhases,
    },
    render_resource::BindingResource,
    renderer::{RenderAdapterInfo, RenderDevice},
    settings::Backends,
    sync_world::MainEntity,
    view::ExtractedView,
};
use std::{cmp::Reverse, collections::HashMap, path::Path};

pub(super) fn install(app: &mut SubApp) {
    app.init_gpu_resource::<FullSceneUniforms>();
    app.add_systems(
        Render,
        shrink_after_load
            .after(RenderSystems::ExtractCommands)
            .before(RenderSystems::Queue),
    );
    app.add_systems(
        Render,
        order_opaque
            .after(RenderSystems::PhaseSort)
            .before(RenderSystems::PrepareResources),
    );
}

// Bevy clears the CPU scratch length after rendering, but keeps the GPU buffer at
// the largest size ever written. Avoid streaming tiny motion updates into that
// full-scene allocation. RenderStartup resets the spare on device recovery.
#[derive(Resource, Default)]
struct FullSceneUniforms(Option<BatchedInstanceBuffer<MeshUniform>>);

fn shrink_after_load(
    mut meshes: ResMut<RenderMeshInstances>,
    info: Res<RenderAdapterInfo>,
    device: Res<RenderDevice>,
    uniforms: Option<ResMut<BatchedInstanceBuffer<MeshUniform>>>,
    mut full: ResMut<FullSceneUniforms>,
) {
    let RenderMeshInstances::CpuBuilding(instances) = meshes.bypass_change_detection() else {
        return;
    };
    let small = instances.len() < 8192;
    if small && instances.capacity() > 131_072 {
        instances.shrink_to(8192);
    }
    if Backends::from(info.backend) != Backends::GL {
        return;
    }
    let Some(mut uniforms) = uniforms else {
        return;
    };
    // This runs after extraction and before any phase assigns dynamic offsets.
    // Both slots have already been cleared by the previous frame's Cleanup.
    if !small {
        if let Some(saved) = full.0.take() {
            *uniforms = saved;
        }
    } else if full.0.is_none()
        && let Some(BindingResource::Buffer(binding)) = uniforms.instance_data_binding()
        && binding.buffer.size() >= 16 * 1024 * 1024
    {
        let compact = BatchedInstanceBuffer::new(&device.limits());
        full.0 = Some(std::mem::replace(&mut *uniforms, compact));
    }
}

#[derive(Default)]
struct MeshOrder(HashMap<UntypedAssetId, Option<AssetPath<'static>>>);

impl MeshOrder {
    fn remember(&mut self, id: UntypedAssetId, assets: &AssetServer) {
        self.0.entry(id).or_insert_with(|| {
            id.try_typed::<Mesh>().ok()?;
            let path = assets.get_path(id)?;
            (path.source().as_str() == Some(mesh_source::SOURCE_NAME)).then(|| path.into_owned())
        });
    }

    // Descending geometry keys draw baked fittings before numeric straight
    // pipes, preserving the original joint appearance. Leave pathless meshes
    // in their previous AssetId order and preserve material ties.
    fn key(&self, id: UntypedAssetId) -> (Reverse<Option<&Path>>, UntypedAssetId) {
        (Reverse(self.0[&id].as_ref().map(AssetPath::path)), id)
    }
}

#[allow(clippy::too_many_arguments)]
fn order_opaque(
    info: Res<RenderAdapterInfo>,
    assets: Res<AssetServer>,
    instances: Res<RenderMeshInstances>,
    meshes: Res<RenderAssets<RenderMesh>>,
    mut order: Local<MeshOrder>,
    views: Query<&ExtractedView, With<SglLookPost>>,
    mut main: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
    mut prepass: ResMut<ViewBinnedRenderPhases<Opaque3dPrepass>>,
) {
    if Backends::from(info.backend) != Backends::GL {
        return;
    }
    let RenderMeshInstances::CpuBuilding(cpu) = &*instances else {
        return;
    };
    if meshes.is_changed() {
        order.0.retain(|id, _| {
            id.try_typed::<Mesh>()
                .is_ok_and(|id| meshes.get(id).is_some())
        });
    }
    // Only identical mesh/material instances share a bin. Compare the packed
    // world transforms by bits for a total order, including signed zero.
    let transform = |e: &MainEntity| {
        cpu.get(e).map(|m| {
            let [a, b, c] = m.transforms.world_from_local.to_transpose();
            [a.w, b.w, c.w, a.x, a.y, a.z, b.x, b.y, b.z, c.x, c.y, c.z].map(f32::to_bits)
        })
    };
    for view in &views {
        let id = &view.retained_view_entity;
        if let Some(phase) = main.get_mut(id) {
            order_bins(phase, &assets, &mut order, |key| key.asset_id, transform);
        }
        if let Some(phase) = prepass.get_mut(id) {
            order_bins(phase, &assets, &mut order, |key| key.asset_id, transform);
        }
    }
}

fn order_bins<P: BinnedPhaseItem>(
    phase: &mut BinnedRenderPhase<P>,
    assets: &AssetServer,
    order: &mut MeshOrder,
    id: impl Fn(&P::BinKey) -> UntypedAssetId,
    transform: impl Fn(&MainEntity) -> Option<[u32; 12]> + Copy,
) {
    for (_, bin) in phase
        .batchable_meshes
        .keys()
        .chain(phase.unbatchable_meshes.keys())
    {
        order.remember(id(bin), assets);
    }
    let count = phase.batchable_meshes.len();
    for i in 0..count {
        let ((set, bin), entries) = phase.batchable_meshes.get_index(i).unwrap();
        let entries = entries.entities();
        if entries.len() < 2
            || order.0[&id(bin)].is_none()
            || entries.keys().map(transform).is_sorted()
        {
            continue;
        }
        // RenderBin exposes only an immutable entity map. Reinsert a changed
        // bin through Bevy's cache-aware API, then put it back in its slot.
        // BatchableMesh stores only the main entity and input uniform index.
        let mut sorted: Vec<_> = entries.iter().map(|(&e, &index)| (e, index)).collect();
        sorted.sort_by_cached_key(|(e, _)| transform(e));
        let (set, bin) = (set.clone(), bin.clone());
        phase.batchable_meshes.swap_remove_index(i);
        for (entity, index) in sorted {
            phase.add(
                set.clone(),
                bin.clone(),
                (Entity::PLACEHOLDER, entity),
                index,
                BinnedRenderPhaseType::BatchableMesh,
            );
        }
        phase.batchable_meshes.swap_indices(i, count - 1);
    }
    let key = |(_, bin): &(P::BatchSetKey, P::BinKey)| order.key(id(bin));
    if !phase.batchable_meshes.keys().map(key).is_sorted() {
        phase
            .batchable_meshes
            .sort_by(|a, _, b, _| key(a).cmp(&key(b)));
    }
    if !phase.unbatchable_meshes.keys().map(key).is_sorted() {
        phase
            .unbatchable_meshes
            .sort_by(|a, _, b, _| key(a).cmp(&key(b)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetPlugin};
    use bevy::core_pipeline::core_3d::{Opaque3dBatchSetKey, Opaque3dBinKey};
    use bevy::render::{
        batching::gpu_preprocessing::GpuPreprocessingMode,
        render_phase::{DrawFunctionId, InputUniformIndex},
        render_resource::CachedRenderPipelineId,
        view::RetainedViewEntity,
    };

    #[test]
    fn stable_model_bins_keep_materials_uniforms_and_removals_intact() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>();
        let assets = app.world().resource::<AssetServer>();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let pipes = [
            meshes.reserve_handle(),
            meshes.reserve_handle(),
            meshes.reserve_handle(),
        ];
        let [pipe, fitting, helper] = pipes.each_ref().map(|mesh| mesh.id().untyped());
        let mut order = MeshOrder::default();
        order
            .0
            .insert(pipe, Some(AssetPath::parse("meshes://100.mesh")));
        order.0.insert(
            fitting,
            Some(AssetPath::parse("meshes://e3d_baked_v2_xyz.mesh")),
        );
        order.0.insert(helper, None);
        let view = RetainedViewEntity::new(Entity::PLACEHOLDER.into(), None, 0);
        let mut phases = ViewBinnedRenderPhases::<Opaque3d>::default();
        phases.prepare_for_new_frame(view, GpuPreprocessingMode::None);
        let phase = phases.get_mut(&view).unwrap();
        let entity = |n| MainEntity::from(Entity::from_raw_u32(n).unwrap());
        let mut add = |asset_id, material, n, kind| {
            let key = Opaque3dBatchSetKey {
                pipeline: CachedRenderPipelineId::INVALID,
                draw_function: DrawFunctionId(0),
                material_bind_group_index: Some(material),
                slabs: default(),
                lightmap_slab: None,
            };
            phase.add(
                key,
                Opaque3dBinKey { asset_id },
                (Entity::PLACEHOLDER, entity(n)),
                InputUniformIndex(n * 10),
                kind,
            );
        };
        use BinnedRenderPhaseType::{BatchableMesh, UnbatchableMesh};
        for n in [3, 1, 2] {
            add(pipe, 2, n, BatchableMesh)
        }
        add(pipe, 1, 4, BatchableMesh);
        add(fitting, 1, 5, BatchableMesh);
        for n in [7, 6] {
            add(helper, 1, n, BatchableMesh)
        }
        add(pipe, 3, 8, UnbatchableMesh);
        add(fitting, 3, 9, UnbatchableMesh);
        for _ in 0..2 {
            order_bins(
                phase,
                assets,
                &mut order,
                |k| k.asset_id,
                |e| {
                    let n = (1..=9).find(|n| entity(*n) == *e)?;
                    Some([n; 12])
                },
            );
            let bins = &phase.batchable_meshes;
            assert_eq!(
                bins.keys()
                    .map(|(s, b)| (b.asset_id, s.material_bind_group_index))
                    .collect::<Vec<_>>(),
                [
                    (fitting, Some(1)),
                    (pipe, Some(2)),
                    (pipe, Some(1)),
                    (helper, Some(1))
                ]
            );
            let values = |i| {
                bins.get_index(i)
                    .unwrap()
                    .1
                    .entities()
                    .iter()
                    .map(|(&e, v)| (e, v.0))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                values(1),
                [(entity(1), 10), (entity(2), 20), (entity(3), 30)]
            );
            assert_eq!(values(3), [(entity(7), 70), (entity(6), 60)]);
            assert_eq!(
                phase
                    .unbatchable_meshes
                    .keys()
                    .map(|(_, b)| b.asset_id)
                    .collect::<Vec<_>>(),
                [fitting, pipe]
            );
        }
        phase.remove(entity(2));
        let bin = phase.batchable_meshes.get_index(1).unwrap().1;
        assert_eq!(bin.entities().len(), 2);
        assert!(!bin.entities().contains_key(&entity(2)));
    }
}
