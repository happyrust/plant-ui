//! Coincident pipe ends can pass an equal-depth test in either order.
//! On WebGL2, order opaque bins by mesh before Bevy assigns dynamic offsets.
//! Use the same order in the depth and color passes of the E3D viewport.
use super::SglLookPost;
use bevy::core_pipeline::{core_3d::Opaque3d, prepass::Opaque3dPrepass};
use bevy::prelude::*;
use bevy::render::{
    Render, RenderSystems,
    render_phase::{BinnedPhaseItem, BinnedRenderPhase, ViewBinnedRenderPhases},
    renderer::RenderAdapterInfo,
    settings::Backends,
    view::ExtractedView,
};

pub(super) fn install(app: &mut SubApp) {
    app.add_systems(
        Render,
        order_opaque
            .after(RenderSystems::PhaseSort)
            .before(RenderSystems::PrepareResources),
    );
}

fn order_opaque(
    info: Res<RenderAdapterInfo>,
    views: Query<&ExtractedView, With<SglLookPost>>,
    mut main: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
    mut prepass: ResMut<ViewBinnedRenderPhases<Opaque3dPrepass>>,
) {
    if Backends::from(info.backend) != Backends::GL {
        return;
    }
    for view in &views {
        let id = &view.retained_view_entity;
        if let Some(phase) = main.get_mut(id) {
            order_bins(phase);
        }
        if let Some(phase) = prepass.get_mut(id) {
            order_bins(phase);
        }
    }
}

fn order_bins<P: BinnedPhaseItem>(phase: &mut BinnedRenderPhase<P>) {
    let bins = &mut phase.batchable_meshes;
    if !bins.keys().map(|(_, mesh)| mesh).is_sorted() {
        // Preserve Bevy's ordering between materials that share a mesh.
        bins.sort_by(|(_, a), _, (_, b), _| a.cmp(b));
    }
}
