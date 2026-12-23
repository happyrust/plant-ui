//! Optional, WebGPU-only two-pass occlusion on the main 3D camera.
use super::*;
mod predictor;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod native_replay;
use bevy::core_pipeline::prepass::{DeferredPrepass, DepthPrepass};
use bevy::render::{
    RenderStartup, batching::gpu_preprocessing::GpuPreprocessingSupport,
    occlusion_culling::OcclusionCulling, renderer::RenderAdapterInfo, settings::WgpuFeatures,
};
use predictor::{OccluderIndex, OcclusionPredictor};
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(module = "/src/gpu_probe.js")]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name=installPlantGpuProbe)]
    fn install_probe(timing: bool);
    #[wasm_bindgen::prelude::wasm_bindgen(js_name=pollPlantGpuProbe)]
    fn poll(reset: bool) -> f64;
    #[wasm_bindgen::prelude::wasm_bindgen(js_name=plantAutoStatus)]
    fn status(value: &str);
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    #[default]
    Off,
    On,
    Auto,
}
impl Mode {
    pub fn from_value(value: Option<&str>) -> Self {
        match value {
            Some("on") => Self::On,
            Some("auto") => Self::Auto,
            _ => Self::Off,
        }
    }
}

// Only standard materials actually assigned to solid PBR models can
// participate in depth-only occlusion passes. Keep auxiliary lines out.
type DepthSet =
    std::sync::Arc<std::sync::RwLock<std::collections::HashSet<bevy::asset::UntypedAssetId>>>;
#[derive(Clone, Default, Resource)]
pub(crate) struct ModelDepthMaterials(pub(crate) DepthSet);

fn publish_depth_materials(
    options: Res<mesh_opt::Options>,
    materials: Res<LookMaterials>,
    table: Res<ModelDepthMaterials>,
) {
    if options.occlusion == Mode::Off || !materials.is_changed() {
        return;
    }
    if let Ok(mut ids) = table.0.write() {
        ids.clear();
        materials.depth_ids(&mut ids);
    }
}

#[derive(Resource, Default, Clone)]
struct Support(Arc<AtomicU8>);
fn check(
    support: Res<Support>,
    gpu: Res<GpuPreprocessingSupport>,
    device: Res<RenderDevice>,
    adapter: Res<RenderAdapterInfo>,
) {
    let web = cfg!(target_arch = "wasm32")
        && bevy::render::settings::Backends::from(adapter.backend)
            == bevy::render::settings::Backends::BROWSER_WEBGPU;
    let available = web
        && gpu.is_culling_supported()
        && device.limits().max_storage_buffers_per_shader_stage >= 10
        && device
            .features()
            .contains(WgpuFeatures::INDIRECT_FIRST_INSTANCE);
    let timed = device.features().contains(WgpuFeatures::TIMESTAMP_QUERY);
    if scene_hints::enabled("load_timing", false) {
        predictor::emit(&format!(
            r#"[plant-occlusion] {{"event":"device","backend":"{:?}","webgpu":{},"gpu":{},"culling":{},"indirect":{},"slots":{},"timed":{},"immediates":{},"storage_textures":{}}}"#,
            adapter.backend,
            web,
            gpu.is_available(),
            gpu.is_culling_supported(),
            device
                .features()
                .contains(WgpuFeatures::INDIRECT_FIRST_INSTANCE),
            device.limits().max_storage_buffers_per_shader_stage,
            timed,
            device.features().contains(WgpuFeatures::IMMEDIATES),
            device.limits().max_storage_textures_per_shader_stage
        ));
    }
    support.0.store(
        if !available {
            if web && timed { 3 } else { 0 }
        } else if timed {
            2
        } else {
            1
        },
        Ordering::Relaxed,
    );
}
fn can_observe(caps: u8, diagnostics: bool) -> bool {
    caps == 2 || (caps == 3 && diagnostics)
}
fn can_enable(caps: u8) -> bool {
    matches!(caps, 1 | 2)
}
fn index_enabled(support: Res<Support>, view: Res<View3d>) -> bool {
    can_observe(support.0.load(Ordering::Relaxed), view.load_tracker.timing)
}

pub(super) fn install(app: &mut App, options: mesh_opt::Options) {
    if !cfg!(target_arch = "wasm32")
        || (options.occlusion == Mode::Off
            && !options.diagnostics
            && !scene_hints::enabled("load_timing", false))
    {
        return;
    }
    let depth_ids = ModelDepthMaterials::default();
    app.insert_resource(depth_ids.clone())
        .add_systems(PostUpdate, publish_depth_materials);
    let caps = Support::default();
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .insert_resource(depth_ids)
            .insert_resource(caps.clone())
            .add_systems(RenderStartup, check);
    }
    #[cfg(target_arch = "wasm32")]
    app.init_resource::<Tuner>();
    app.init_resource::<OcclusionPredictor>()
        .init_resource::<OccluderIndex>();
    if options.occlusion == Mode::Auto && options.timestamps {
        app.add_systems(
            PostUpdate,
            predictor::maintain.before(update).run_if(index_enabled),
        )
        .add_systems(
            PostUpdate,
            predictor::capture
                .after(motion_quality::finish)
                .after(navigation::draw_batches),
        );
    }
    app.insert_resource(caps).add_systems(
        PostUpdate,
        update
            .after(VisibilitySystems::VisibilityPropagate)
            .after(sync_camera_look)
            .after(publish_camera)
            .before(render_gate::gate_viewport_render),
    );
}
#[cfg(any(target_arch = "wasm32", test))]
const WINDOW: usize = 16;
#[cfg(any(target_arch = "wasm32", test))]
const SETTLE: usize = 12;
#[cfg(any(target_arch = "wasm32", test))]
const COOLDOWN: usize = 360;
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Reference,
    Trial,
    Enabled,
    Cooling,
}
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default, Resource)]
struct Tuner {
    stage: Stage,
    reference: f64,
    wins: u8,
    discard: usize,
    wait: usize,
    samples: Vec<f64>,
    revision: Option<(u64, UVec2, bool, u64)>,
    #[cfg(target_arch = "wasm32")]
    no_data: usize,
    reference_windows: usize,
}
#[cfg(any(target_arch = "wasm32", test))]
impl Tuner {
    fn active(&self) -> bool {
        matches!(self.stage, Stage::Trial | Stage::Enabled)
    }
    fn reset(&mut self) {
        *self = Self {
            discard: SETTLE,
            revision: self.revision,
            ..default()
        }
    }
    fn cool(&mut self) {
        self.stage = Stage::Cooling;
        self.wait = COOLDOWN;
        self.samples.clear();
        self.wins = 0;
        self.discard = SETTLE;
    }
    fn advance_cooldown(&mut self) {
        self.wait = self.wait.saturating_sub(1);
        if self.wait == 0 {
            self.reset();
        }
    }
    fn ingest(&mut self, ms: f64) {
        if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 {
            self.cool();
            return;
        }
        if self.stage == Stage::Cooling {
            self.advance_cooldown();
            return;
        }
        if self.discard != 0 {
            self.discard -= 1;
            return;
        }
        self.samples.push(ms);
        if self.samples.len() < WINDOW {
            return;
        }
        self.samples.sort_by(f64::total_cmp);
        let mid = (self.samples[WINDOW / 2 - 1] + self.samples[WINDOW / 2]) * 0.5;
        self.samples.clear();
        match self.stage {
            Stage::Reference => {
                if mid < 1.0 {
                    self.cool();
                    return;
                }
                // Reject a slow first warm-up window. Compare against the
                // faster of two consecutive reference medians.
                if self.reference_windows == 0 {
                    self.reference = mid;
                    self.reference_windows = 1;
                    return;
                }
                self.reference = self.reference.min(mid);
                self.stage = Stage::Trial;
                self.discard = SETTLE;
            }
            Stage::Trial => {
                if mid > self.reference * 0.9 {
                    self.cool();
                    return;
                }
                self.wins += 1;
                if self.wins >= 2 {
                    self.stage = Stage::Enabled;
                    self.wait = COOLDOWN
                }
            }
            Stage::Enabled => {
                if mid > self.reference * 1.05 {
                    self.cool();
                    return;
                }
                self.wait = self.wait.saturating_sub(WINDOW);
                if self.wait == 0 {
                    self.reset();
                }
            }
            Stage::Cooling => {}
        }
    }
}
#[derive(Component)]
struct Owned {
    depth: bool,
}
type MainView<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Camera,
        Has<NoIndirectDrawing>,
        Has<DeferredPrepass>,
        Has<DepthPrepass>,
        Has<OcclusionCulling>,
        Option<&'static Owned>,
    ),
    With<ViewCamera>,
>;
#[derive(Component)]
pub(super) struct Occluder;

pub(super) fn is_candidate(record: &ModelRecord) -> bool {
    let a = &record.world_aabb;
    let mut dimensions = [
        (a.maxs.x - a.mins.x).abs(),
        (a.maxs.y - a.mins.y).abs(),
        (a.maxs.z - a.mins.z).abs(),
    ];
    dimensions.sort_by(f32::total_cmp);
    dimensions.iter().all(|v| v.is_finite())
        && dimensions[1] >= 2000.
        && matches!(
            record.generic.trim(),
            "WALL"
                | "GWALL"
                | "PANE"
                | "BOX"
                | "FLOOR"
                | "STRU"
                | "STWALL"
                | "EXTR"
                | "SCTN"
                | "EQUI"
                | "ROOF"
        )
}

fn update(
    mut commands: Commands,
    #[cfg(target_arch = "wasm32")] mut tuner: ResMut<Tuner>,
    support: Res<Support>,
    options: Res<mesh_opt::Options>,
    view: Res<View3d>,
    camera: MainView,
    mut prediction: ResMut<OcclusionPredictor>,
    index: Res<OccluderIndex>,
    clip: Res<room_clip::RoomClip>,
    holes: Res<virtual_hole::HolePreview>,
    mut gate: ResMut<render_gate::ViewportRenderGate>,
    #[cfg(target_arch = "wasm32")] mut probe_active: Local<bool>,
    #[cfg(target_arch = "wasm32")] mut reported: Local<Option<(Stage, bool, u8, u8, f64)>>,
) {
    let Ok((entity, cam, direct, deferred, depth, occlusion, own)) = camera.single() else {
        return;
    };
    let caps = support.0.load(Ordering::Relaxed);
    let safe_view = !direct
        && !deferred
        && !view.has_pending_scene()
        && view.failed_mesh_count() == 0
        && !view.load_tracker.measuring
        && view.xray.is_empty()
        && view.clearance_targets.is_empty()
        && !view.is_isolated()
        && !clip.needs_exact_meshes()
        && !holes.needs_exact_meshes();
    let supported = can_enable(caps) && safe_view;
    let observe = options.occlusion == Mode::Auto
        && view.look.mode == LookMode::E3d
        && view.interacting()
        && view.drag_downgrade
        && safe_view
        && view.pending_resize.is_none()
        && view.prepared_resize.is_none()
        && options.timestamps
        && can_observe(caps, view.load_tracker.timing);
    let automatic = if observe {
        let eligible = prediction.ready(&view, &index);
        prediction.observed = true;
        eligible && supported && caps == 2
    } else {
        prediction.reset();
        false
    };
    #[cfg(target_arch = "wasm32")]
    let timing = (automatic && tuner.stage != Stage::Cooling)
        || (can_observe(caps, view.load_tracker.timing)
            && view.load_tracker.timing
            && options.timestamps
            && view.interacting());
    #[cfg(target_arch = "wasm32")]
    if timing != *probe_active {
        install_probe(timing);
        *probe_active = timing;
        poll(true);
    }
    let signature = (
        view.geometry_epoch,
        view.size,
        view.look.mode == LookMode::Pbr,
        prediction.generation,
    );
    #[cfg(target_arch = "wasm32")]
    let enabled = match options.occlusion {
        Mode::On => supported,
        Mode::Auto if automatic => {
            if tuner.revision != Some(signature) {
                tuner.revision = Some(signature);
                tuner.reset();
                poll(true);
            }
            let old = tuner.active();
            let was_cooling = tuner.stage == Stage::Cooling;
            if cam.is_active {
                if tuner.stage == Stage::Cooling {
                    tuner.advance_cooldown();
                } else {
                    let sample = poll(false);
                    if sample > 0. {
                        tuner.no_data = 0;
                        tuner.ingest(sample);
                    } else if sample < 0. || tuner.no_data >= 60 {
                        tuner.cool();
                    } else {
                        tuner.no_data += 1;
                    }
                }
            }
            if old != tuner.active() || (was_cooling && tuner.stage != Stage::Cooling) {
                poll(true);
            }
            tuner.active()
        }
        _ => {
            if tuner.revision.take().is_some() {
                tuner.reset();
                poll(true);
            }
            false
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let enabled = {
        let _ = (cam, supported, signature, options, automatic);
        false
    };
    #[cfg(target_arch = "wasm32")]
    if options.diagnostics || view.load_tracker.timing || cfg!(feature = "viewport-bench") {
        let current = (tuner.stage, enabled, caps, tuner.wins, tuner.reference);
        if *reported != Some(current) {
            *reported = Some(current);
            if view.load_tracker.timing {
                predictor::emit(&format!(
                    r#"[plant-occlusion] {{"event":"state","stage":"{:?}","enabled":{},"caps":{},"wins":{},"baseline_ms":{:.3}}}"#,
                    tuner.stage, enabled, caps, tuner.wins, tuner.reference
                ));
            }
            status(&format!(
                "{:?} enabled={} caps={} wins={} baseline_ms={:.3}",
                tuner.stage, enabled, caps, tuner.wins, tuner.reference
            ));
        }
    }
    if enabled && !occlusion {
        let mut entity = commands.entity(entity);
        entity.insert((OcclusionCulling, Owned { depth: !depth }));
        if !depth {
            entity.insert(DepthPrepass);
        }
        gate.settle_frames_left = render_gate::SETTLE_FRAMES;
    } else if !enabled && let Some(owned) = own {
        let mut entity = commands.entity(entity);
        entity.remove::<(OcclusionCulling, Owned)>();
        if owned.depth {
            entity.remove::<DepthPrepass>();
        }
        gate.settle_frames_left = render_gate::SETTLE_FRAMES;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn feed(t: &mut Tuner, v: f64) {
        for _ in 0..WINDOW + t.discard {
            t.ingest(v)
        }
    }

    #[test]
    fn timestamp_only_diagnostics_never_force_culling() {
        assert!(!can_enable(0));
        assert!(!can_enable(3));
        assert!(can_enable(1) && can_enable(2));
        assert!(can_observe(3, true));
        assert!(!can_observe(3, false));
        assert!(!can_observe(1, true));
        assert!(!can_observe(0, true));
        assert!(can_observe(2, false));
    }

    #[test]
    fn two_good_windows_then_reject_regression() {
        let mut t = Tuner::default();
        feed(&mut t, 10.);
        feed(&mut t, 10.);
        assert_eq!(t.stage, Stage::Trial);
        feed(&mut t, 9.);
        assert_eq!(t.stage, Stage::Trial);
        feed(&mut t, 8.);
        assert_eq!(t.stage, Stage::Enabled);
        feed(&mut t, 10.5);
        assert!(t.active());
        feed(&mut t, 10.6);
        assert_eq!(t.stage, Stage::Cooling);
        for _ in 0..COOLDOWN {
            t.ingest(1.0)
        }
        assert_eq!(t.stage, Stage::Reference);
    }
    #[test]
    fn dropped_queries_do_not_keep_the_trial_active_forever() {
        let mut t = Tuner::default();
        feed(&mut t, 8.);
        feed(&mut t, 8.);
        assert!(t.active());
        t.cool();
        for _ in 0..COOLDOWN - 1 {
            t.advance_cooldown();
        }
        assert_eq!(t.stage, Stage::Cooling);
        t.advance_cooldown();
        assert_eq!(t.stage, Stage::Reference);
        assert!(!t.active());
    }

    #[test]
    fn no_wins_without_valid_samples() {
        let mut t = Tuner::default();
        feed(&mut t, 10.);
        feed(&mut t, 10.);
        feed(&mut t, 8.);
        feed(&mut t, 9.01);
        assert!(!t.active());
        t.reset();
        feed(&mut t, 10.);
        feed(&mut t, 10.);
        t.ingest(f64::NAN);
        assert!(!t.active());
        assert_eq!(Mode::from_value(None), Mode::Off);
        assert_eq!(Mode::from_value(Some("auto")), Mode::Auto);
    }
}
