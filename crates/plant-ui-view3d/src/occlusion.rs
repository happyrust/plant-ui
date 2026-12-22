//! Optional, WebGPU-only two-pass occlusion on the main 3D camera.
use super::*;
use bevy::core_pipeline::prepass::{DeferredPrepass, DepthPrepass};
use bevy::render::{
    RenderStartup, batching::gpu_preprocessing::GpuPreprocessingSupport,
    occlusion_culling::OcclusionCulling, renderer::RenderAdapterInfo, settings::WgpuFeatures,
};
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
    let web = cfg!(target_arch = "wasm32") && format!("{:?}", adapter.backend) == "BrowserWebGpu";
    let available = web
        && gpu.is_culling_supported()
        && device.limits().max_storage_buffers_per_shader_stage >= 10
        && device
            .features()
            .contains(WgpuFeatures::INDIRECT_FIRST_INSTANCE);
    let timed = device.features().contains(WgpuFeatures::TIMESTAMP_QUERY);
    support.0.store(
        if !available {
            0
        } else if timed {
            2
        } else {
            1
        },
        Ordering::Relaxed,
    );
}
pub(super) fn install(app: &mut App, options: mesh_opt::Options) {
    if !cfg!(target_arch = "wasm32") || (options.occlusion == Mode::Off && !options.diagnostics) {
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
    app.insert_resource(caps).add_systems(
        PostUpdate,
        update
            .after(VisibilitySystems::VisibilityPropagate)
            .after(sync_camera_look)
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
    revision: Option<(u64, UVec2, bool)>,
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
    fn ingest(&mut self, ms: f64) {
        if !ms.is_finite() || ms <= 0.0 || ms > 1000.0 {
            self.cool();
            return;
        }
        if self.stage == Stage::Cooling {
            self.wait = self.wait.saturating_sub(1);
            if self.wait == 0 {
                self.reset();
            }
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

#[cfg(any(target_arch = "wasm32", test))]
fn has_visible_occluder(candidates: &Query<&InheritedVisibility, With<Occluder>>) -> bool {
    candidates.iter().any(|visible| visible.get())
}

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
            record.generic.as_str(),
            "WALL" | "GWALL" | "PANE" | "BOX" | "FLOOR" | "STRU" | "STWALL" | "EXTR" | "SCTN"
        )
}

fn update(
    mut commands: Commands,
    #[cfg(target_arch = "wasm32")] mut tuner: ResMut<Tuner>,
    support: Res<Support>,
    options: Res<mesh_opt::Options>,
    view: Res<View3d>,
    camera: MainView,
    candidates: Query<&InheritedVisibility, With<Occluder>>,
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
    let supported = caps != 0
        && !direct
        && !deferred
        && !view.has_pending_scene()
        && view.failed_mesh_count() == 0
        && !view.load_tracker.measuring
        && view.xray.is_empty()
        && view.clearance_targets.is_empty()
        && !view.is_isolated()
        && !clip.needs_exact_meshes()
        && !holes.needs_exact_meshes();
    #[cfg(target_arch = "wasm32")]
    let automatic = options.occlusion == Mode::Auto
        && supported
        && caps == 2
        && options.timestamps
        && has_visible_occluder(&candidates);
    #[cfg(target_arch = "wasm32")]
    if automatic != *probe_active {
        install_probe(automatic);
        *probe_active = automatic;
    }
    let signature = (
        view.geometry_epoch,
        view.size,
        view.look.mode == LookMode::Pbr,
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
            if cam.is_active {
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
            if old != tuner.active() {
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
        let _ = (cam, supported, signature, options, candidates);
        false
    };
    #[cfg(target_arch = "wasm32")]
    if options.diagnostics || cfg!(feature = "viewport-bench") {
        let current = (tuner.stage, enabled, caps, tuner.wins, tuner.reference);
        if *reported != Some(current) {
            *reported = Some(current);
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
    fn hidden_or_unloaded_walls_cannot_trigger_a_trial() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let visible = |q: Query<&InheritedVisibility, With<Occluder>>| has_visible_occluder(&q);
        world.spawn(InheritedVisibility::VISIBLE);
        let wall = world.spawn((Occluder, InheritedVisibility::VISIBLE)).id();
        assert!(world.run_system_once(visible).unwrap());
        world.entity_mut(wall).insert(InheritedVisibility::HIDDEN);
        assert!(!world.run_system_once(visible).unwrap());
        world.entity_mut(wall).insert(InheritedVisibility::VISIBLE);
        assert!(world.run_system_once(visible).unwrap());
        world.despawn(wall);
        assert!(!world.run_system_once(visible).unwrap());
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
