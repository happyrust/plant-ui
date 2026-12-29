//! Opt-in native hardware validation. No changes to the desktop or browser renderer.
use super::*;
use bevy::{
    diagnostic::DiagnosticsStore,
    render::{
        RenderPlugin,
        diagnostic::RenderDiagnosticsPlugin,
        gpu_readback::{Readback, ReadbackComplete},
        render_resource::{PollType, TextureUsages},
        settings::{Backends, RenderCreation, WgpuSettings},
    },
    window::{ExitCondition, WindowPlugin},
    winit::WinitPlugin,
};
use serde_json::{Value, json};
use std::{env, fs, path::Path, sync::Mutex};

const WIDTH: u32 = 1440;
const HEIGHT: u32 = 900;
const FRAMES: usize = 96;
const CHECKS: [usize; 8] = [0, 24, 48, 72, 17, 65, 8, 80];
const MAIN: &str = "render/main_opaque_pass_3d/elapsed_gpu";
const LATE: &str = "render/late_mesh_preprocessing/compute_shader_invocations";
const PYRAMID: &str = "render/mip_generation::early_downsample_depth/elapsed_gpu";

fn setup() -> App {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                    backends: Some(Backends::VULKAN),
                    ..default()
                })),
                synchronous_pipeline_compilation: true,
                ..default()
            })
            .disable::<WinitPlugin>(),
    );
    app.world()
        .resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>()
        .insert_asset(
            default(),
            &Path::new(env!("CARGO_CRATE_NAME")).join("e3d_look/sgl_look.wesl"),
            include_bytes!("../e3d_look/sgl_look.wesl").as_slice(),
        );
    app.add_plugins((
        MaterialPlugin::<SglLookMaterial>::default(),
        SglLookPostPlugin,
    ));
    app.init_resource::<OccluderIndex>()
        .init_resource::<OcclusionPredictor>()
        .insert_resource(crate::blank_view())
        .add_systems(PostUpdate, predictor::maintain)
        .add_systems(
            PostUpdate,
            (observe, predictor::capture)
                .chain()
                .after(VisibilitySystems::CheckVisibility)
                .after(predictor::maintain)
                .run_if(|view: Res<View3d>| view.interacting()),
        );
    if !app.is_plugin_added::<RenderDiagnosticsPlugin>() {
        app.add_plugins(RenderDiagnosticsPlugin);
    }
    while app.plugins_state() == bevy::app::PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    app
}

fn material(app: &mut App, color: u32) -> MeshMaterial3d<SglLookMaterial> {
    let surface = SglLookMaterial::new(
        color,
        1.,
        &e3d_look::presets::SGL_DEFAULT_LIGHT,
        None,
        e3d_look::material::EFFECT_ALL,
    );
    MeshMaterial3d(
        app.world_mut()
            .resource_mut::<Assets<SglLookMaterial>>()
            .add(surface),
    )
}

fn model(id: u64) -> ModelMesh {
    ModelMesh {
        edges: true,
        refno: RefU64(id),
        owner: RefU64(id),
        engineering: crate::EngineeringRole::Inherit,
        colour: [255; 4],
        line: false,
        room_shell: false,
    }
}

struct Scene {
    fast: bool,
    focus: Vec3,
    radius: f32,
    instances: usize,
    triangles: usize,
    synthetic: bool,
}

fn snapshot(app: &mut App, dir: &Path, name: &str) -> Scene {
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join(format!("{name}.manifest.json"))).unwrap())
            .unwrap();
    let records: Vec<ModelRecord> =
        serde_json::from_slice(&fs::read(dir.join(format!("{name}.json"))).unwrap()).unwrap();
    let mut meshes = HashMap::new();
    let color = material(app, 0x20acd9);
    let wall = material(app, 0xf27019);
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    let mut instances = 0;
    let mut triangles = 0;
    for record in records {
        let candidate = is_candidate(&record);
        let a = &record.world_aabb;
        let (min, max) = scene_bounds_from_mm(
            [a.mins.x, a.mins.y, a.mins.z],
            [a.maxs.x, a.maxs.y, a.maxs.z],
        )
        .unwrap();
        // Use the same pipe bounds whether or not the foreground structure is present.
        if record.generic != "STRU" {
            lo = lo.min(min);
            hi = hi.max(max);
        }
        let parent = app
            .world_mut()
            .spawn((scene_transform() * record.world_trans, Visibility::Visible))
            .id();
        for inst in &record.insts {
            assert!(!inst.is_invalid_tubi);
            let key = &inst.geo_hash;
            assert!(
                !key.is_empty()
                    && key.len() <= 128
                    && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            );
            let (handle, count) = meshes.entry(key.to_owned()).or_insert_with(|| {
                let bytes =
                    fs::read(dir.join("assets/meshes").join(format!("{key}.mesh"))).unwrap();
                let mesh = mesh_lod_decode::decode(&bytes).expect("invalid mesh");
                let count = mesh.indices().unwrap().len() / 3;
                (
                    app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh),
                    count,
                )
            });
            let mat = if candidate {
                wall.clone()
            } else {
                color.clone()
            };
            let mut entity = app.world_mut().spawn((
                Mesh3d(handle.clone()),
                mat,
                inst.transform,
                ChildOf(parent),
                ModelMesh {
                    refno: record.refno.refno(),
                    owner: record.owner.refno(),
                    ..model(0)
                },
                NotShadowCaster,
                NotShadowReceiver,
            ));
            if candidate {
                entity.insert(Occluder);
            }
            instances += 1;
            triangles += *count;
        }
    }
    assert!(lo.is_finite() && hi.is_finite() && hi != lo);
    assert_eq!(
        manifest["summary"]["instances"].as_u64(),
        Some(instances as u64)
    );
    assert_eq!(
        manifest["summary"]["triangles"].as_u64(),
        Some(triangles as u64)
    );
    Scene {
        fast: false,
        focus: (lo + hi) * 0.5,
        radius: (hi - lo).length() * 0.5,
        instances,
        triangles,
        synthetic: manifest["synthetic"].as_bool().unwrap(),
    }
}

// Only the grouping order changes between these two fixtures. Use the
// production motion geometry builder and account for both indices and vertices.
fn pack(app: &mut App, local: bool) -> (usize, usize) {
    let world = app.world_mut();
    let mut query = world.query_filtered::<(
        Entity,
        &Mesh3d,
        &MeshMaterial3d<SglLookMaterial>,
        &Transform,
        &ModelMesh,
    ), Without<Occluder>>();
    let mut entries: Vec<_> = query
        .iter(world)
        .map(|(e, m, mat, t, part)| (e, m.clone(), mat.clone(), *t, part.refno))
        .collect();
    entries.sort_by_key(|(_, _, _, tr, id)| {
        let cell = if local {
            (tr.translation.xy() / 10.).floor().as_ivec2()
        } else {
            IVec2::ZERO
        };
        (cell.x, cell.y, *id)
    });
    let mut bytes = 0;
    let mut packed = 0;
    let mut geometry = scene_batches::Geometry::default();
    let mut cell = None;
    let mat = entries[0].2.clone();
    let mut flush = |world: &mut World, mut geometry: scene_batches::Geometry| {
        if geometry.spans.is_empty() {
            return;
        }
        let sources = std::mem::take(&mut geometry.spans);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(geometry.finish());
        world.spawn((
            navigation::MotionBatch,
            scene_batches::PresentationBatch { sources },
            Mesh3d(mesh),
            mat.clone(),
            Transform::IDENTITY,
            Visibility::Visible,
            NotShadowCaster,
            NotShadowReceiver,
        ));
        packed += 1;
    };
    for (e, m, _, tr, _) in entries {
        let key = (tr.translation.xy() / 10.).floor().as_ivec2();
        let mesh = world.resource::<Assets<Mesh>>().get(&m.0).unwrap();
        let vertices = mesh.count_vertices();
        bytes += vertices * 32 + mesh.indices().unwrap().len() * 4;
        if geometry.len() + vertices > 65535 || (local && cell != Some(key)) {
            flush(world, std::mem::take(&mut geometry));
        }
        let mesh = world.resource::<Assets<Mesh>>().get(&m.0).unwrap();
        assert!(geometry.add_major(e, mesh, &GlobalTransform::from(tr)));
        world
            .entity_mut(e)
            .insert(bevy::ecs::entity_disabling::Disabled);
        cell = Some(key);
    }
    flush(world, geometry);
    assert!(bytes <= 64 * 1024 * 1024);
    (packed, bytes)
}

fn control(app: &mut App, name: &str) -> Scene {
    let batch = name.starts_with("batch-");
    let (sectors, stacks) = if batch { (80, 60) } else { (160, 128) };
    let mesh = Sphere::new(1.2).mesh().uv(sectors, stacks);
    let count = mesh.indices().unwrap().len() / 3;
    let h = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    let mat = material(app, 0x20acd9);
    for i in 0..240 {
        let x = (i % 20) as f32 - 9.5;
        let y = (i / 20) as f32 - 5.5;
        app.world_mut().spawn((
            Mesh3d(h.clone()),
            mat.clone(),
            Transform::from_xyz(3. * x, 3. * y, 0.),
            model(i + 1),
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }
    let panels: &[(f32, f32)] = match name {
        "open" => &[],
        "wall" | "wall-fast" | "batch-wide" | "batch-local" | "transparent" => &[(0., 13.)],
        "gap" => &[(-4.5, 5.), (4.5, 5.)],
        "rear" => &[(0., 13.)],
        _ => unreachable!(),
    };
    let mat = material(app, 0xf27019);
    if name == "transparent" {
        app.world_mut()
            .resource_mut::<Assets<SglLookMaterial>>()
            .get_mut(&mat.0)
            .unwrap()
            .params
            .shading
            .y = 0.4;
    }
    for &(x, w) in panels {
        let h = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(3. * w, 30., 0.75));
        app.world_mut().spawn((
            Mesh3d(h),
            mat.clone(),
            Transform::from_xyz(x * 3., 0., if name == "rear" { -18. } else { 18. }),
            Occluder,
            model(241 + u64::from(x > 0.)),
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }
    if batch {
        let (batches, bytes) = pack(app, name == "batch-local");
        println!("OCC_PACK {}", json!({"batches":batches,"bytes":bytes}));
    }
    Scene {
        fast: name == "wall-fast",
        focus: Vec3::ZERO,
        radius: 30.,
        instances: 240 + panels.len(),
        triangles: count * 240 + 12 * panels.len(),
        synthetic: true,
    }
}

fn pose(scene: &Scene, frame: usize) -> Transform {
    let t = std::f32::consts::TAU * (frame % FRAMES) as f32 / FRAMES as f32;
    let angle = if scene.fast { 0.18 } else { 0.09 };
    let dir = Vec3::new(angle * t.sin(), angle * 0.39 * (2. * t).sin(), 1.).normalize();
    Transform::from_translation(scene.focus + dir * scene.radius * 2.30)
        .looking_at(scene.focus, Vec3::Y)
}

fn readback(app: &mut App, device: &RenderDevice, target: &Handle<Image>) -> Vec<u8> {
    let pixels = Arc::new(Mutex::new(None));
    let writer = pixels.clone();
    let reader = app
        .world_mut()
        .spawn(Readback::texture(target.clone()))
        .observe(move |event: On<ReadbackComplete>| {
            writer
                .lock()
                .unwrap()
                .get_or_insert_with(|| event.data.clone());
        })
        .id();
    for _ in 0..32 {
        app.update();
        device
            .poll(PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(30)),
            })
            .unwrap();
        if pixels.lock().unwrap().is_some() {
            break;
        }
    }
    app.world_mut().entity_mut(reader).despawn();
    let bytes = pixels.lock().unwrap().take().expect("no readback");
    let stride = (WIDTH * 4).next_multiple_of(256) as usize;
    assert_eq!(bytes.len(), stride * HEIGHT as usize);
    let bytes: Vec<_> = bytes
        .chunks_exact(stride)
        .flat_map(|row| row[..(WIDTH * 4) as usize].iter().copied())
        .collect();
    assert!(
        bytes.chunks_exact(4).any(|p| p != &bytes[..4]),
        "empty frame"
    );
    bytes
}

// Bevy syncs all paths in one receipt with the same timestamp. Old paths
// remain in the store after a camera stops using them.
#[derive(Default, Clone, Copy)]
struct Sample {
    gpu_spans_ms: f64,
    main_ms: f64,
    prepass_ms: f64,
    vertices: f64,
    triangles: f64,
    late: bool,
    pyramid: bool,
}

impl Sample {
    fn json(self) -> Value {
        json!({"gpu_spans_ms":self.gpu_spans_ms,"main_ms":self.main_ms,"prepass_ms":self.prepass_ms,
        "vertices":self.vertices,"triangles":self.triangles,"late":self.late,"pyramid":self.pyramid})
    }
}

#[derive(Default)]
struct Receipts(Option<bevy::platform::time::Instant>);
impl Receipts {
    fn next(&mut self, store: &DiagnosticsStore) -> Option<Sample> {
        let latest = store
            .iter()
            .find(|d| d.path().as_str() == MAIN)?
            .measurement()?;
        if self.0.is_some_and(|stamp| stamp >= latest.time) {
            return None;
        }
        self.0 = Some(latest.time);
        let mut s = Sample {
            main_ms: latest.value,
            ..default()
        };
        for d in store.iter() {
            let Some(sample) = d.measurement().filter(|m| m.time == latest.time) else {
                continue;
            };
            let key = d.path().as_str();
            if key.starts_with("render/")
                && key.ends_with("/elapsed_gpu")
                && key.matches('/').count() == 2
            {
                s.gpu_spans_ms += sample.value;
            }
            match key {
                "render/main_opaque_pass_3d/vertex_shader_invocations" => s.vertices = sample.value,
                "render/main_opaque_pass_3d/clipper_invocations" => s.triangles = sample.value,
                "render/early prepass/elapsed_gpu" | "render/late prepass/elapsed_gpu" => {
                    s.prepass_ms += sample.value
                }
                LATE => s.late = sample.value > 0.,
                PYRAMID => s.pyramid = true,
                _ => {}
            }
        }
        Some(s)
    }
}

fn observe(
    mut view: ResMut<View3d>,
    camera: Single<(&Camera, &GlobalTransform), With<ViewCamera>>,
    mut prediction: ResMut<OcclusionPredictor>,
    index: Res<OccluderIndex>,
) {
    let (camera, tr) = *camera;
    view.clip_from_world = camera.clip_from_view() * tr.to_matrix().inverse();
    view.camera_pose.position = tr.translation().to_array();
    view.camera_pose.rotation = tr.rotation().to_array();
    prediction.ready(&view, &index);
    prediction.observed = true;
}

fn toggle(app: &mut App, camera: Entity, on: bool) {
    let mut camera = app.world_mut().entity_mut(camera);
    if on {
        camera.insert((OcclusionCulling, DepthPrepass));
    } else {
        camera.remove::<(OcclusionCulling, DepthPrepass)>();
    }
    assert!(camera.contains::<NormalPrepass>());
}

struct Replay {
    app: App,
    scene: Scene,
    camera: Entity,
    device: RenderDevice,
    target: Handle<Image>,
    exact: Vec<Vec<u8>>,
    name: String,
}

impl Replay {
    fn draw(&mut self, i: usize) {
        *self
            .app
            .world_mut()
            .get_mut::<Transform>(self.camera)
            .unwrap() = pose(&self.scene, i);
        self.app.update();
    }
    fn drain(&self) {
        self.device
            .poll(PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(30)),
            })
            .unwrap();
    }
    fn check_pixels(&mut self, pair: usize, mode: Mode) -> Vec<usize> {
        let mut changed = vec![];
        for (idx, step) in CHECKS.into_iter().enumerate() {
            // The last four readbacks start on the first frame after a pose jump.
            if idx < 4 {
                for _ in 0..4 {
                    self.draw(step);
                }
            }
            *self
                .app
                .world_mut()
                .get_mut::<Transform>(self.camera)
                .unwrap() = pose(&self.scene, step);
            let frame = readback(&mut self.app, &self.device, &self.target);
            if pair == 0 && mode == Mode::Off {
                self.exact.push(frame.clone());
                if let Some(dir) = env::var_os("PLANT_OCCLUSION_OUTPUT") {
                    let dir = fs::canonicalize(dir).unwrap();
                    #[cfg(windows)]
                    assert!(
                        matches!(dir.components().next(),Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),std::path::Prefix::VerbatimDisk(d) | std::path::Prefix::Disk(d) if !d.eq_ignore_ascii_case(&b'C'))),
                        "use a dedicated non-C output directory"
                    );
                    let path = dir.join(format!("{}-{step}.rgba", self.name));
                    use std::io::Write;
                    fs::File::create_new(path)
                        .unwrap()
                        .write_all(&frame)
                        .unwrap();
                }
            }
            let count = frame
                .chunks_exact(4)
                .zip(self.exact[idx].chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            changed.push(count);
        }
        assert!(
            self.exact[0] != self.exact[1],
            "camera motion produced identical frames"
        );
        changed
    }
    fn lap(&mut self, pair: usize, mode: Mode) {
        let auto = mode == Mode::Auto;
        let mut on = mode == Mode::On;
        toggle(&mut self.app, self.camera, on);
        for i in FRAMES - 36..FRAMES {
            self.draw(i);
        }
        self.drain();
        let mut tuner = Tuner::default();
        let mut receipts = Receipts::default();
        let mut transitions = vec![];
        let mut active = 0;
        let mut eligible = 0;
        let mut missing = 0;
        let mut times = Vec::with_capacity(FRAMES);
        let mut ramp_times = Vec::new();
        if auto {
            let mut view = self.app.world_mut().resource_mut::<View3d>();
            view.size = UVec2::new(WIDTH, HEIGHT);
            view.camera_pose.focus = self.scene.focus.to_array();
            view.interacting_until = Some(Instant::now() + Duration::from_secs(120));
            view.load_tracker.timing = true;
        }
        let ramp = FRAMES * 2;
        let queue = self
            .app
            .sub_app(RenderApp)
            .world()
            .resource::<bevy::render::renderer::RenderQueue>()
            .clone();
        let mut pending = None;
        let mut live = Vec::with_capacity(FRAMES);
        let mut live_samples = 0usize;
        let mut live_late = 0usize;
        let mut ramp_active = 0usize;
        let mut last_pose: Option<CameraPose> = None;
        let mut last_update = Instant::now();
        let started = Instant::now();
        let mut start = started;
        for i in 0..ramp + FRAMES {
            if i == ramp {
                self.drain();
                pending = None;
                start = Instant::now();
            }
            let now = Instant::now();
            self.draw(i);
            // A headless camera has no swapchain backpressure. Fence only the
            // prior frame so the CPU and GPU can overlap without a deep queue.
            if let Some(previous) = pending.replace(queue.submit([])) {
                self.device
                    .poll(PollType::Wait {
                        submission_index: Some(previous),
                        timeout: Some(Duration::from_secs(15)),
                    })
                    .unwrap();
            }
            if i >= ramp {
                active += usize::from(on);
            } else {
                ramp_active += usize::from(on);
            }
            let sample = receipts.next(self.app.world().resource::<DiagnosticsStore>());
            if let Some(s) = sample
                && i >= ramp
            {
                assert!(s.triangles > 0. && s.vertices > 0. && s.late == s.pyramid);
                live.push(s);
                live_samples += 1;
                live_late += usize::from(s.late);
            }
            if auto {
                let world = self.app.world_mut();
                let (ready, generation) =
                    world.resource_scope(|world, mut p: Mut<OcclusionPredictor>| {
                        (
                            p.ready(
                                world.resource::<View3d>(),
                                world.resource::<OccluderIndex>(),
                            ),
                            p.generation,
                        )
                    });

                let current = world.resource::<View3d>().camera_pose;
                let pose = world.resource::<OcclusionPredictor>().sampled_pose();
                let shift = last_pose.map_or(0., |prior: CameraPose| {
                    let p = Vec3::from_array(prior.position);
                    p.distance(Vec3::from_array(current.position))
                        / p.distance(Vec3::from_array(prior.focus)).max(0.1)
                });
                let age_ms = last_update.elapsed().as_secs_f64() * 1000.;
                if pose.map(|p| p.position) != last_pose.map(|p| p.position) {
                    last_update = Instant::now();
                    last_pose = pose;
                }
                let old = tuner.stage;
                if ready {
                    eligible += 1;
                    let revision = (0, UVec2::new(WIDTH, HEIGHT), generation);
                    if tuner.revision != Some(revision) {
                        tuner.revision = Some(revision);
                        tuner.reset();
                        missing = 0;
                    }
                    if tuner.stage == Stage::Cooling {
                        tuner.advance_cooldown();
                    } else if let Some(s) = sample
                        && s.late == on
                        && s.pyramid == on
                        && s.triangles > 0.
                    {
                        tuner.ingest(s.gpu_spans_ms);
                        missing = 0;
                    } else {
                        missing += 1;
                        if missing > 60 {
                            tuner.cool();
                            missing = 0;
                        }
                    }
                } else if tuner.revision.take().is_some() {
                    tuner.reset();
                }
                if tuner.stage != old {
                    transitions.push(json!({"frame":i+1,"ms":started.elapsed().as_secs_f64()*1000.,"shift":shift,"previous_age_ms":age_ms,"stage":format!("{:?}",tuner.stage)}));
                }
                if on != tuner.active() {
                    on = tuner.active();
                    toggle(&mut self.app, self.camera, on);
                }
            }
            let cost = now.elapsed().as_secs_f64() * 1000.;
            if i >= ramp {
                times.push(cost);
            } else {
                ramp_times.push(cost);
            }
        }
        self.drain();
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        if auto {
            let mut view = self.app.world_mut().resource_mut::<View3d>();
            view.interacting_until = None;
            view.load_tracker.timing = false;
            self.app
                .world_mut()
                .resource_mut::<OcclusionPredictor>()
                .reset();
        }

        // Freeze the final decision and serialize diagnostics separately. A
        // per-frame wait here must never enter the throughput measurement.
        let mut observations = Vec::with_capacity(FRAMES);
        for i in 0..FRAMES * 3 + 8 {
            self.draw(i + FRAMES - 8);
            self.drain();
            if let Some(s) = receipts.next(self.app.world().resource::<DiagnosticsStore>()) {
                if i < 8 {
                    continue;
                }
                assert_eq!(s.late, on, "late stage at {i}");
                assert_eq!(s.pyramid, on, "pyramid at {i}");
                assert!(s.triangles > 0. && s.vertices > 0. && s.gpu_spans_ms > 0.);
                observations.push(s.json());
                if observations.len() == FRAMES {
                    break;
                }
            }
        }
        assert_eq!(observations.len(), FRAMES, "missing fresh diagnostics");
        assert!(
            live_samples >= FRAMES * 3 / 4,
            "only {live_samples} distinct live GPU receipts"
        );
        // GPU receipts trail requests by several frames, even across a drain.
        if mode == Mode::On {
            assert_eq!(live_late, live_samples);
        }
        if mode == Mode::Off {
            assert_eq!(live_late, 0);
        }
        let raw_oversized = matches!(self.name.as_str(), "wall-array" | "panel")
            && !self.app.world().contains_resource::<Sampling>();
        if auto
            && (raw_oversized
                || matches!(
                    self.name.as_str(),
                    "open" | "rear" | "transparent" | "ams-pipe" | "large" | "dense"
                ))
        {
            assert_eq!(
                active + ramp_active,
                0,
                "ineligible view triggered the trial"
            );
        }
        let mut deltas = self.check_pixels(pair, mode);
        // Check the first rendered frame after changing the camera components.
        // Check restoration after both crossovers without a settle frame.
        for enabled in [!on, on] {
            toggle(&mut self.app, self.camera, enabled);
            *self
                .app
                .world_mut()
                .get_mut::<Transform>(self.camera)
                .unwrap() = pose(&self.scene, 0);
            let frame = readback(&mut self.app, &self.device, &self.target);
            deltas.push(
                frame
                    .chunks_exact(4)
                    .zip(self.exact[0].chunks_exact(4))
                    .filter(|(a, b)| a != b)
                    .count(),
            );
        }
        println!(
            "OCC_LAP {}",
            json!({"pair":pair,"mode":format!("{mode:?}"),"on":on,"active":active,
            "eligible":eligible,"ramp_active":ramp_active,"live_samples":live_samples,"live_late":live_late,"stage":format!("{:?}",tuner.stage),"transitions":transitions,
            "frame_ms":elapsed/FRAMES as f64,"ramp_ms":start.duration_since(started).as_secs_f64()*1000.,
            "live":live.into_iter().map(Sample::json).collect::<Vec<_>>(),"ramp_times":ramp_times,"deltas":deltas,"times":times,"samples":observations})
        );
        assert!(
            deltas.iter().all(|&pixels| pixels == 0),
            "pixel differences {deltas:?}"
        );
    }
}

#[test]
#[ignore = "Requires native Vulkan hardware and GPU timestamps"]
fn hardware_replay() {
    if env::var("PLANT_OCCLUSION_HARDWARE").as_deref() != Ok("1") {
        eprintln!("SKIP: Set PLANT_OCCLUSION_HARDWARE=1 to run the GPU replay");
        return;
    }
    let name = env::var("PLANT_OCCLUSION_SCENE").unwrap_or_else(|_| "gap".into());
    let mut app = setup();
    let sampled = env::var("PLANT_OCCLUSION_SAMPLE").as_deref() == Ok("1");
    if sampled {
        assert!(
            matches!(name.as_str(), "wall-array" | "large" | "panel" | "dense"),
            "sampling pilot needs an unbatched archive fixture"
        );
        app.init_resource::<Sampling>();
    }
    let scene = match name.as_str() {
        "open" | "wall" | "gap" | "rear" | "transparent" | "wall-fast" | "batch-wide"
        | "batch-local" => control(&mut app, &name),
        "ams-pipe" | "large" | "panel" | "dense" | "wall-array" => {
            let dir = env::var_os("PLANT_OCCLUSION_SNAPSHOT").expect("snapshot directory");
            snapshot(
                &mut app,
                Path::new(&dir),
                if name == "wall-array" { "wall" } else { &name },
            )
        }
        _ => panic!("unknown scene"),
    };
    let mut image = Image::new_target_texture(WIDTH, HEIGHT, TextureFormat::Rgba8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let target = app.world_mut().resource_mut::<Assets<Image>>().add(image);
    let camera = app
        .world_mut()
        .spawn((
            Camera3d::default(),
            ViewCamera,
            RenderTarget::Image(target.clone().into()),
            Msaa::Off,
            Tonemapping::None,
            bevy::core_pipeline::tonemapping::DebandDither::Disabled,
            NormalPrepass,
            SglLookPost::new(true, false, 1., 1),
            pose(&scene, 0),
        ))
        .id();
    app.update();
    let renderer = app.sub_app(RenderApp).world();
    let adapter = renderer.resource::<RenderAdapterInfo>();
    let device = renderer.resource::<RenderDevice>().clone();
    let support = renderer.resource::<GpuPreprocessingSupport>();
    let features = device.features();
    println!(
        "OCC_DEVICE {}",
        json!({"sampled":sampled,"gpu":adapter.name,"backend":format!("{:?}",adapter.backend),"culling":support.is_culling_supported(),"immediates":features.contains(WgpuFeatures::IMMEDIATES),"storage_textures_ge_12":device.limits().max_storage_textures_per_shader_stage>=12,"storage_buffers_ge_10":device.limits().max_storage_buffers_per_shader_stage>=10,"indirect":features.contains(WgpuFeatures::INDIRECT_FIRST_INSTANCE),"timestamp":features.contains(WgpuFeatures::TIMESTAMP_QUERY),"pipeline_stats":features.contains(WgpuFeatures::PIPELINE_STATISTICS_QUERY),"scene":name,"instances":scene.instances,"triangles":scene.triangles,"synthetic":scene.synthetic,"width":WIDTH,"height":HEIGHT})
    );
    assert!(
        features.contains(WgpuFeatures::INDIRECT_FIRST_INSTANCE | WgpuFeatures::IMMEDIATES)
            && device.limits().max_storage_buffers_per_shader_stage >= 10
            && device.limits().max_storage_textures_per_shader_stage >= 12
    );
    assert!(
        support.is_culling_supported()
            && features
                .contains(WgpuFeatures::TIMESTAMP_QUERY | WgpuFeatures::PIPELINE_STATISTICS_QUERY)
    );
    let mut replay = Replay {
        app,
        scene,
        camera,
        device,
        target,
        exact: Vec::new(),
        name,
    };
    let pairs = env::var("PLANT_OCCLUSION_PAIRS")
        .map(|v| v.parse::<usize>().unwrap())
        .unwrap_or(6);
    assert!((1..=20).contains(&pairs));
    for pair in 0..pairs {
        let mut modes = [Mode::Off, Mode::On, Mode::Auto];
        modes.rotate_left((pair / 2) % 3);
        if pair % 2 == 1 {
            modes.reverse();
        }
        for mode in modes {
            replay.lap(pair, mode);
        }
    }
}

#[test]
fn diagnostics_ignore_retained_paths_and_duplicate_receipts() {
    use bevy::diagnostic::{Diagnostic, DiagnosticMeasurement, DiagnosticPath};
    use bevy::platform::time::Instant as Stamp;

    let mut store = DiagnosticsStore::default();
    let mut receipts = Receipts::default();
    let time = Stamp::now();
    let mut add = |name: &'static str, value: f64, time: Stamp| {
        let mut diagnostic = Diagnostic::new(DiagnosticPath::new(name));
        diagnostic.add_measurement(DiagnosticMeasurement { time, value });
        store.add(diagnostic);
    };
    add(MAIN, 6., time);
    add(LATE, 120., time);
    add(PYRAMID, 0.25, time);
    add("render/early prepass/elapsed_gpu", 1., time);
    add("render/early prepass/nested/elapsed_gpu", 0.8, time);
    let first = receipts.next(&store).unwrap();
    assert!(first.late && first.pyramid);
    assert_eq!(first.gpu_spans_ms, 7.25);
    assert!(receipts.next(&store).is_none());

    let current = time + Duration::from_millis(1);
    store
        .get_mut(&DiagnosticPath::new(MAIN))
        .unwrap()
        .add_measurement(DiagnosticMeasurement {
            time: current,
            value: 5.,
        });
    let second = receipts.next(&store).unwrap();
    assert!(!second.late && !second.pyramid);
    assert_eq!(second.gpu_spans_ms, 5.);
    assert_eq!(second.prepass_ms, 0.);
    assert!(receipts.next(&store).is_none());
}

// Optional bounded experiment for large, unbatched fixtures. It supplies a
// separate slice only to the predictor. It never edits VisibleEntities or
// overrides camera visibility and cannot be compiled into either application.
#[derive(Resource, Default)]
struct Sampling {
    selected: Vec<Entity>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Pilot<'w, 's> {
    state: Option<ResMut<'w, Sampling>>,
    panels: Query<'w, 's, Entity, (With<Occluder>, With<ModelMesh>)>,
}

impl Pilot<'_, '_> {
    pub(super) fn selection<'a>(&'a mut self, list: &'a [Entity], now: Instant) -> &'a [Entity] {
        let Some(state) = self.state.as_deref_mut() else {
            return list;
        };
        if !(4097..=32_768).contains(&list.len()) {
            return list;
        }
        let selected = &mut state.selected;
        selected.clear();
        // Do not miss a rare front wall. A wall must occur in this camera's list.
        // Let the standard guard reject the view if we cannot bound the search.
        for (n, entity) in self.panels.iter().enumerate() {
            if n >= 12 || now.elapsed() >= Duration::from_micros(100) {
                return list;
            }
            if list.contains(&entity) {
                selected.push(entity);
            }
        }
        if selected.is_empty() {
            return list;
        }
        // A different sample every 100 ms can look like a workload change.
        // Use a stable seed while the same list of visible draws is in use.
        stratify(list, selected, 0x5123468);
        selected
    }
}

const STRATA: usize = 128;
fn stratify(list: &[Entity], selected: &mut Vec<Entity>, mut seed: u64) {
    let sources = selected.len();
    // One entry per non-overlapping stratum. Jitter within each stratum to avoid
    // repeatedly sampling the same part of a regularly spaced assembly.
    for i in 0..STRATA {
        let lo = i * list.len() / STRATA;
        let hi = (i + 1) * list.len() / STRATA;
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let id = list[lo + ((seed >> 32) as usize) % (hi - lo)];
        if !selected[..sources].contains(&id) {
            selected.push(id);
        }
    }
}

#[test]
fn stratified_estimate_keeps_rare_sources_without_duplicate_cost() {
    let mut world = World::new();
    let list: Vec<_> = (0..25_346).map(|_| world.spawn_empty().id()).collect();
    let mut choices = Vec::new();
    stratify(&list, &mut choices, 1);
    let panels = [choices[1], list[25_345]];
    let mut sample = panels.to_vec();
    stratify(&list, &mut sample, 1);
    assert!(sample.starts_with(&panels));
    assert_eq!(
        sample.len(),
        sample.iter().copied().collect::<HashSet<_>>().len()
    );
    assert!((STRATA..=STRATA + 1).contains(&sample.len()));
    let mut different = panels.to_vec();
    stratify(&list, &mut different, 2);
    assert_ne!(different, sample);
    assert!(different.iter().all(|item| list.contains(item)));
}
