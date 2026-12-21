//! Optional timing markers for the local WASM workbench replay.
//! Clock the browser and Rust boundaries on the same performance.now() timeline.
use super::*;
use wasm_bindgen::{JsCast, JsValue};

thread_local! {
    static SINK: Option<js_sys::Function> = js_sys::Reflect::get(
        &js_sys::global(), &"__plantCpuMark".into()
    ).ok().and_then(|f| f.dyn_into().ok());
}

pub(super) fn mark(name: &str) {
    SINK.with(|callback| {
        if let Some(f) = callback {
            let _ = f.call1(&JsValue::UNDEFINED, &JsValue::from_str(name));
        }
    });
}

pub(super) fn install(app: &mut App) {
    if !SINK.with(Option::is_some) {
        return;
    }
    app.add_systems(First, || mark("first"))
        .add_systems(PreUpdate, || mark("preUpdate"))
        .add_systems(Update, (|| mark("update")).before(load_models))
        .add_systems(
            Update,
            (|| mark("models"))
                .after(load_models)
                .before(update_mesh_progress),
        )
        .add_systems(
            Update,
            (|| mark("commands"))
                .after(apply_commands)
                .before(apply_materials),
        )
        .add_systems(Update, (|| mark("updated")).after(update_grid))
        .add_systems(
            PostUpdate,
            (|| mark("post")).before(TransformSystems::Propagate),
        )
        .add_systems(
            PostUpdate,
            (|| mark("visible")).after(stats::collect_view_stats),
        )
        .add_systems(
            PostUpdate,
            (|| mark("transformed"))
                .after(TransformSystems::Propagate)
                .before(VisibilitySystems::CalculateBounds)
                .before(VisibilitySystems::VisibilityPropagate),
        )
        .add_systems(
            PostUpdate,
            (|| mark("checkStart"))
                .after(render_gate::gate_viewport_render)
                .after(VisibilitySystems::CalculateBounds)
                .before(VisibilitySystems::CheckVisibility),
        )
        .add_systems(
            PostUpdate,
            (|| mark("checkEnd"))
                .after(VisibilitySystems::CheckVisibility)
                .before(VisibilitySystems::MarkNewlyHiddenEntitiesInvisible)
                .before(scene_batches::filter_draws),
        )
        .add_systems(Last, || mark("last"));
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .add_systems(
                Render,
                (|| mark("extractApplied"))
                    .after(RenderSystems::ExtractCommands)
                    .before(RenderSystems::PrepareAssets)
                    .before(RenderSystems::CreateViews),
            )
            .add_systems(
                Render,
                (|| mark("prepared"))
                    .after(RenderSystems::Prepare)
                    .before(RenderSystems::Render),
            );
    }
}
