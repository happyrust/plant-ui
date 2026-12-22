//! The WebGPU PBR view keeps 4x MSAA. Indirect draws produced different
//! edge pixels even on repeated full-detail frames. Direct instanced draws
//! retain GPU transforms. E3D and explicit occlusion trials stay indirect.
use super::*;
use bevy::core_pipeline::core_3d::Transparent3d;
use bevy::core_pipeline::{
    core_3d::{AlphaMask3d, Opaque3d, extract_camera_prepass_phase, extract_core_3d_camera_phases},
    prepass::{AlphaMask3dPrepass, Opaque3dPrepass},
};
use bevy::ecs::system::SystemParam;
use bevy::pbr::Transmissive3d;
use bevy::pbr::{MeshInputUniform, MeshUniform};
use bevy::render::batching::gpu_preprocessing::{
    BatchedInstanceBuffers, PhaseBatchedInstanceBuffers,
};
use bevy::render::{
    Extract, ExtractSchedule, render_phase::ViewBinnedRenderPhases, view::RetainedViewEntity,
};

/// Set at camera creation, only on the browser WebGPU main view.
#[derive(Component)]
pub(super) struct WebGpuView;

#[derive(Component)]
struct PbrDirect;

pub(super) fn install(app: &mut App, options: mesh_opt::Options) {
    if options.occlusion != occlusion::Mode::Off
        || (cfg!(feature = "viewport-bench") && scene_hints::enabled("pbr_indirect", false))
    {
        return;
    }
    app.add_systems(
        PostUpdate,
        sync.after(sync_camera_look)
            .before(render_gate::gate_viewport_render),
    );
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render.add_systems(
            ExtractSchedule,
            reset_draw_mode
                .before(extract_core_3d_camera_phases)
                .before(extract_camera_prepass_phase),
        );
    }
}

fn sync(
    mut commands: Commands,
    view: Res<View3d>,
    cameras: Query<(Entity, Has<NoIndirectDrawing>, Has<PbrDirect>), With<WebGpuView>>,
) {
    let direct = view.look.mode == LookMode::Pbr;
    for (entity, already_direct, ours) in &cameras {
        if direct && !already_direct {
            commands
                .entity(entity)
                .insert((NoIndirectDrawing, PbrDirect));
        } else if !direct && ours {
            commands
                .entity(entity)
                .remove::<(NoIndirectDrawing, PbrDirect)>();
        }
    }
}

// Bevy 0.20 fixes a phase's GPU preprocessing mode on creation. Rebuild
// only the viewport's bins on a switch, before the new phase is extracted.
#[derive(SystemParam)]
struct DrawBuffers<'w> {
    collected: Option<ResMut<'w, BatchedInstanceBuffers<MeshUniform, MeshInputUniform>>>,
    opaque: Option<ResMut<'w, PhaseBatchedInstanceBuffers<Opaque3d, MeshUniform>>>,
    mask: Option<ResMut<'w, PhaseBatchedInstanceBuffers<AlphaMask3d, MeshUniform>>>,
    prepass: Option<ResMut<'w, PhaseBatchedInstanceBuffers<Opaque3dPrepass, MeshUniform>>>,
    mask_prepass: Option<ResMut<'w, PhaseBatchedInstanceBuffers<AlphaMask3dPrepass, MeshUniform>>>,
    transparent: Option<ResMut<'w, PhaseBatchedInstanceBuffers<Transparent3d, MeshUniform>>>,
    transmissive: Option<ResMut<'w, PhaseBatchedInstanceBuffers<Transmissive3d, MeshUniform>>>,
}

fn reset_draw_mode(
    camera: Extract<Query<(Entity, Has<NoIndirectDrawing>), With<WebGpuView>>>,
    mut previous: Local<Option<(Entity, bool)>>,
    mut buffers: DrawBuffers,
    mut opaque: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
    mut mask: ResMut<ViewBinnedRenderPhases<AlphaMask3d>>,
    mut prepass: ResMut<ViewBinnedRenderPhases<Opaque3dPrepass>>,
    mut mask_prepass: ResMut<ViewBinnedRenderPhases<AlphaMask3dPrepass>>,
) {
    let Ok((entity, direct)) = camera.single() else {
        return;
    };
    let Some((old_entity, old_direct)) = previous.replace((entity, direct)) else {
        return;
    };
    if old_entity != entity || old_direct == direct {
        return;
    }
    let id = RetainedViewEntity::new(entity.into(), None, 0);
    if let Some(mut buffers) = buffers.collected {
        for phase in buffers.phase_instance_buffers.values_mut() {
            phase.work_item_buffers.remove(&id);
        }
    }
    // collect_buffers_for_phase swaps these per-phase allocations with
    // the global map each frame. Both may still have the previous layout.
    for phase in [
        buffers.opaque.as_deref_mut().map(|v| &mut v.buffers),
        buffers.mask.as_deref_mut().map(|v| &mut v.buffers),
        buffers.prepass.as_deref_mut().map(|v| &mut v.buffers),
        buffers.mask_prepass.as_deref_mut().map(|v| &mut v.buffers),
        buffers.transparent.as_deref_mut().map(|v| &mut v.buffers),
        buffers.transmissive.as_deref_mut().map(|v| &mut v.buffers),
    ]
    .into_iter()
    .flatten()
    {
        phase.work_item_buffers.remove(&id);
    }
    opaque.remove(&id);
    mask.remove(&id);
    prepass.remove(&id);
    mask_prepass.remove(&id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_webgpu_pbr_owns_the_temporary_direct_draw_override() {
        for mode in [
            occlusion::Mode::Off,
            occlusion::Mode::Auto,
            occlusion::Mode::On,
        ] {
            let mut app = App::new();
            app.insert_resource(blank_view());
            install(
                &mut app,
                mesh_opt::Options {
                    occlusion: mode,
                    ..default()
                },
            );
            let main = app.world_mut().spawn((ViewCamera, WebGpuView)).id();
            let forced = app
                .world_mut()
                .spawn((ViewCamera, WebGpuView, NoIndirectDrawing))
                .id();
            let other = app.world_mut().spawn(ViewCamera).id();
            for look in [
                LookMode::E3d,
                LookMode::Pbr,
                LookMode::Pbr,
                LookMode::E3d,
                LookMode::Pbr,
                LookMode::E3d,
            ] {
                app.world_mut().resource_mut::<View3d>().look.mode = look;
                app.update();
                let wanted = mode == occlusion::Mode::Off && look == LookMode::Pbr;
                assert_eq!(
                    app.world().entity(main).contains::<NoIndirectDrawing>(),
                    wanted
                );
                assert_eq!(app.world().entity(main).contains::<PbrDirect>(), wanted);
                assert!(app.world().entity(forced).contains::<NoIndirectDrawing>());
                assert!(!app.world().entity(forced).contains::<PbrDirect>());
                assert!(!app.world().entity(other).contains::<NoIndirectDrawing>());
            }
        }
    }
}
