//! Local replay of frozen model records through the normal application.
use super::*;
use wasm_bindgen::JsValue;
fn get(k: &str) -> JsValue {
    js_sys::Reflect::get(&js_sys::global(), &k.into()).unwrap_or(JsValue::UNDEFINED)
}
fn publish(k: &str, v: impl Into<JsValue>) {
    let _ = js_sys::Reflect::set(&js_sys::global(), &k.into(), &v.into());
}
#[derive(Resource, Default)]
struct Replay {
    loaded: bool,
    active: bool,
    tick: u32,
    warm: u32,
    frames: u32,
    still: u32,
    total: u32,
    expected: Vec<RefU64>,
    interact: bool,
    switch_look: bool,
    gate: replay_gate::Readiness,
}
pub(super) fn install(app: &mut App) {
    if get("__plantRecords").is_string() {
        app.init_resource::<Replay>()
            .add_systems(PreUpdate, begin)
            // Set projection and pose in Update. PostUpdate computes the camera
            // matrix, frustum, headlight and visibility from this same pose.
            .add_systems(Update, drive.after(animate_snap).before(update_grid))
            .add_systems(PostUpdate, check_display.after(mesh_lod::select))
            .add_systems(PostUpdate, observe_view.after(scene_batches::filter_draws));
    }
}
// The initial camera can settle before a closer view requests another proxy.
// Refuse to time that first visit, including a pending upload on the last sample.
fn check_display(s: Res<Replay>, display: Res<mesh_lod::DisplayMeshes>) {
    // drive advances the counter before transform propagation and LOD selection.
    if s.active && s.tick > s.warm && s.tick <= s.warm + s.frames && display.busy() {
        publish(
            "__plantError",
            format!("LOD pending at measured frame {}", s.tick - s.warm - 1),
        );
    }
}

// Count only the 3D camera list. The UI camera can see model entities too.
fn observe_view(
    s: Res<Replay>,
    camera: Query<(&Camera, &bevy::camera::visibility::VisibleEntities), With<ViewCamera>>,
    mut samples: Local<Vec<u32>>,
) {
    if !s.active || s.tick <= s.warm || s.tick > s.warm + s.frames {
        return;
    }
    let Ok((camera, visible)) = camera.single() else {
        publish("__plantError", "missing replay camera");
        return;
    };
    let count = visible.get(std::any::TypeId::of::<Mesh3d>()).len();
    if !camera.is_active {
        publish("__plantError", "inactive replay camera");
        return;
    }
    samples.push(count as u32);
    if s.tick == s.warm + s.frames {
        publish(
            "__plantVisible",
            js_sys::Uint32Array::from(samples.as_slice()),
        );
    }
}

fn begin(mut s: ResMut<Replay>, mut v: ResMut<View3d>) {
    if s.loaded {
        return;
    }
    s.loaded = true;
    if scene_dtx::enabled() {
        publish("__plantError", "ordinary replay requires scene_dtx=0");
        return;
    }
    let Some(json) = get("__plantRecords").as_string() else {
        return;
    };
    publish("__plantRecords", JsValue::NULL);
    cpu_probe::mark("recordsStart");
    let rows: Vec<ModelRecord> = match serde_json::from_str(&json) {
        Ok(v) => v,
        Err(e) => {
            publish("__plantError", format!("decode: {e}"));
            return;
        }
    };
    cpu_probe::mark("recordsDecoded");
    s.total = rows.iter().map(|r| r.model.insts.len() as u32).sum();
    if s.total == 0 {
        publish("__plantError", "empty snapshot");
        return;
    }
    s.warm = get("__plantWarm").as_f64().unwrap_or(90.) as u32;
    s.frames = (get("__plantCount").as_f64().unwrap_or(240.) as u32).max(12);
    s.still = get("__plantStill").as_f64().unwrap_or(40.) as u32;
    s.expected = rows
        .iter()
        .map(|r| r.model.refno.refno())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    s.interact = get("__plantInteract").as_bool().unwrap_or(false);
    s.switch_look = get("__plantSwitch").as_bool() == Some(true);
    v.load(rows);
    cpu_probe::mark("recordsQueued");
    publish("__plantExpected", s.total);
}
fn drive(
    mut s: ResMut<Replay>,
    mut v: ResMut<View3d>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<ViewCamera>>,
    pending: Res<render_gate::PipelinesPending>,
    display: Res<mesh_lod::DisplayMeshes>,
) {
    if !s.loaded || s.total == 0 {
        return;
    }
    if v.has_pending_scene() {
        s.gate.observe(false);
        cpu_probe::mark(if !v.pending_models.is_empty() {
            "waitScene"
        } else {
            "waitMeshes"
        });
        return;
    }
    if v.failed_mesh_count() > 0 {
        publish("__plantError", format!("missing {}", v.failed_mesh_count()));
        return;
    }
    let Some((min, max)) = v.scene_aabb else {
        s.gate.observe(false);
        cpu_probe::mark("waitScene");
        return;
    };
    let Ok((mut tr, mut proj)) = cameras.single_mut() else {
        s.gate.observe(false);
        cpu_probe::mark("waitCamera");
        return;
    };
    if !s.active {
        // Readiness includes the renderer's L0 upload receipt for every source.
        let blocked = if pending.get() {
            Some("waitPipelines")
        } else if display.busy() {
            Some("waitDisplay")
        } else if !v.precise_ready(&s.expected) {
            Some("waitPrecise")
        } else {
            None
        };
        cpu_probe::mark(blocked.unwrap_or("settling"));
        if !s.gate.observe(blocked.is_none()) {
            return;
        }
        s.active = true;
        publish("__plantLoaded", true);
    }
    let i = s.tick;
    // Diagnostic pages can exercise both drawing paths on the same camera.
    // Never change the look during the sampled lap.
    if s.switch_look && i < s.warm && i.is_multiple_of(90) {
        let mut look = v.look();
        look.mode = if i.is_multiple_of(180) {
            LookMode::Pbr
        } else {
            LookMode::E3d
        };
        v.set_look(look);
    }
    let n = s.frames;
    let end = s.warm + n;
    if i > end + s.still + 8 {
        return;
    }
    let moving = i < end || i >= end + s.still;
    if s.interact {
        // Direct camera transforms alone do not activate interaction-only systems.
        v.interacting_until = moving.then(|| Instant::now() + INTERACTION_QUALITY_HOLD);
    }
    if i == end {
        let counters = v.scene_counters();
        publish("__plantMerged", counters.merged as f64);
        publish("__plantCulled", counters.culled as f64);
        publish("__plantSlices", counters.slices as f64);
    }
    if moving {
        let phase = if i < end {
            (i + n - s.warm % n) % n
        } else {
            (i - end - s.still + 1) % n
        };
        let t = std::f32::consts::TAU * phase as f32 / n as f32;
        let radius = (max - min).length().max(0.1) * 0.5;
        let dir = Vec3::new(0.45 * t.sin(), 0.14 + 0.12 * t.cos(), 1.).normalize();
        let target = (min + max) * 0.5 + Vec3::X * (radius * 0.11 * (2. * t).sin());
        let travel = ((t - std::f32::consts::PI).cos().max(0.)).powi(4);
        *tr = Transform::from_translation(target + dir * radius * (2.35 - 2.27 * travel))
            .looking_at(target, Vec3::Y);
        set_projection(
            &mut proj,
            Some(radius * (1.56 + 0.35 * t.cos() - 0.66 * travel)),
        );
    }
    publish("__plantTick", i);
    s.tick += 1;
}
