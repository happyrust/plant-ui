//! Isolated WebGPU probe. Only the camera's prepass and occlusion flags differ.
use bevy::{
    asset::RenderAssetUsages,
    core_pipeline::{
        prepass::{DepthPrepass, NormalPrepass},
        tonemapping::Tonemapping,
    },
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::{
        RenderApp, RenderStartup,
        batching::gpu_preprocessing::GpuPreprocessingSupport,
        occlusion_culling::OcclusionCulling,
        render_resource::TinyU32Immediates,
        renderer::{RenderAdapterInfo, RenderDevice},
    },
    window::WindowResolution,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = benchFrame)]
    fn frame_tick(frame: u32, phase: u32);
    #[wasm_bindgen(js_name = benchDevice)]
    fn device_info(backend: &str, culling: bool, uniform: bool, buffers: u32, textures: u32);
    #[wasm_bindgen(js_name = benchScene)]
    fn scene_info(objects: u32, triangles: u32);
}

#[derive(Resource)]
struct Config {
    packed: Vec<u8>,
    panel: Vec<u8>,
    scene: String,
    mode: String,
    profile: String,
    layers: u32,
    warmup: u32,
    count: u32,
    side: u32,
}

#[wasm_bindgen]
pub fn launch(
    packed: Vec<u8>,
    panel: Vec<u8>,
    scene: String,
    mode: String,
    profile: String,
    layers: u32,
    side: u32,
    warmup: u32,
    count: u32,
) {
    assert!(matches!(
        scene.as_str(),
        "open" | "dense" | "wall" | "panel" | "single"
    ));
    assert!(matches!(mode.as_str(), "off" | "depth" | "on"));
    assert!((1..=32).contains(&layers) && (1..=20).contains(&side));
    assert!(matches!(profile.as_str(), "plain" | "normal" | "msaa"));
    assert!(count >= 30 && warmup >= 20);
    let mut app = App::new();
    app.insert_resource(Config {
        packed,
        panel,
        scene,
        mode,
        profile,
        layers,
        side,
        warmup,
        count,
    })
    .insert_resource(ClearColor(Color::srgb_u8(22, 35, 50)))
    .add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            canvas: Some("#viewport".into()),
            resolution: WindowResolution::new(960, 540).with_scale_factor_override(1.),
            fit_canvas_to_parent: false,
            prevent_default_event_handling: false,
            ..default()
        }),
        ..default()
    }))
    .add_systems(Startup, setup)
    .add_systems(Update, step);
    app.sub_app_mut(RenderApp)
        .add_systems(RenderStartup, inspect_gpu);
    app.run();
}

fn inspect_gpu(
    info: Res<RenderAdapterInfo>,
    gpu: Res<GpuPreprocessingSupport>,
    device: Res<RenderDevice>,
) {
    device_info(
        &format!("{:?}", info.backend),
        gpu.is_culling_supported(),
        !TinyU32Immediates::immediates_available(&device),
        device.limits().max_storage_buffers_per_shader_stage,
        device.limits().max_storage_textures_per_shader_stage,
    );
}

// The Python adapter writes counted, little-endian triples and indexed triangles.
fn unpack(bytes: &[u8], expected: u32) -> Vec<(Mesh, u32)> {
    assert_eq!(bytes.len() % 4, 0);
    let mut words = bytes
        .chunks_exact(4)
        .map(|v| u32::from_le_bytes(v.try_into().unwrap()));
    let mut next = || words.next().expect("truncated fixture");
    let parts = next();
    assert_eq!(parts, expected);
    let mut result = Vec::new();
    for _ in 0..parts {
        let (nv, ni) = (next(), next());
        assert!(nv > 0 && ni > 0 && ni % 3 == 0 && nv <= 100_000 && ni <= 300_000);
        let (mut pos, mut normals) = (Vec::new(), Vec::new());
        for _ in 0..nv {
            let mut vec3 = || {
                [
                    f32::from_bits(next()),
                    f32::from_bits(next()),
                    f32::from_bits(next()),
                ]
            };
            pos.push(vec3());
            normals.push(vec3());
        }
        let indices: Vec<u32> = (0..ni).map(|_| next()).collect();
        assert!(indices.iter().all(|i| *i < nv));
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_indices(Indices::U32(indices));
        result.push((mesh, ni / 3));
    }
    assert!(words.next().is_none());
    result
}

fn setup(
    mut commands: Commands,
    mut cfg: ResMut<Config>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let parts = unpack(&std::mem::take(&mut cfg.packed), 11);
    let colors = [
        (85, 189, 195),
        (224, 162, 79),
        (212, 221, 226),
        (123, 170, 212),
    ];
    let surfaces: Vec<_> = colors
        .into_iter()
        .map(|(r, g, b)| {
            materials.add(StandardMaterial {
                base_color: Color::srgb_u8(r, g, b),
                perceptual_roughness: 0.65,
                ..default()
            })
        })
        .collect();
    let mut triangles = 0;
    let mut objects = 0;
    let side = cfg.side;
    let layers = cfg.layers;
    for (i, (mesh, tris)) in parts.into_iter().enumerate() {
        let handle = meshes.add(mesh);
        for z in 0..layers {
            for row in 0..side {
                for col in 0..side {
                    let center = |n, total| n as f32 - (total as f32 - 1.) * 0.5;
                    let offset = Vec3::new(
                        center(col, side) * 6.15 + (z % 3) as f32 * 0.25,
                        center(row, side) * 2.85 + (z % 2) as f32 * 0.35,
                        center(z, layers) * 2.2,
                    );
                    commands.spawn((
                        Mesh3d(handle.clone()),
                        MeshMaterial3d(surfaces[(i + z as usize) % surfaces.len()].clone()),
                        Transform::from_translation(offset),
                    ));
                    objects += 1;
                    triangles += tris;
                }
            }
        }
    }
    if cfg.scene == "wall" {
        let span = side as f32 * 6.15;
        let wall = meshes.add(Cuboid::new(span * 0.42, span * 0.56, 0.4));
        let material = materials.add(Color::srgb_u8(86, 109, 130));
        for sign in [-1., 1.] {
            commands.spawn((
                Mesh3d(wall.clone()),
                MeshMaterial3d(material.clone()),
                Transform::from_xyz(sign * span * 0.29, 0., layers as f32 * 1.1 + 2.0),
            ));
            objects += 1;
            triangles += 12;
        }
    }
    if cfg.scene == "panel" {
        // Face the real panel towards the camera and keep its aspect ratio.
        // Placement in front of the repeated pipe assemblies is synthetic.
        let (panel, tris) = unpack(&std::mem::take(&mut cfg.panel), 1).pop().unwrap();
        let scale = side as f32 * 6.15 / 35.00223;
        let z = layers as f32 * 1.1 + 1.76 * scale + 0.65;
        commands.spawn((
            Mesh3d(meshes.add(panel)),
            MeshMaterial3d(materials.add(Color::srgb_u8(87, 115, 136))),
            Transform::from_xyz(0., 0., z)
                .with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2))
                .with_scale(Vec3::splat(scale)),
        ));
        objects += 1;
        triangles += tris;
    }
    scene_info(objects, triangles);
    commands.spawn((
        DirectionalLight {
            illuminance: 16_000.,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(4., 7., 5.).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    let mut camera = commands.spawn((
        Camera3d::default(),
        if cfg.profile == "msaa" {
            Msaa::Sample4
        } else {
            Msaa::Off
        },
        Tonemapping::None,
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: 4.15 * side as f32,
            },
            near: 0.1,
            far: 550.,
            ..OrthographicProjection::default_3d()
        }),
        pose(&cfg, 0),
    ));
    if cfg.profile == "normal" {
        camera.insert(NormalPrepass);
    }
    if cfg.mode != "off" {
        camera.insert(DepthPrepass);
    }
    if cfg.mode == "on" {
        camera.insert(OcclusionCulling);
    }
}

fn pose(cfg: &Config, phase: u32) -> Transform {
    let t = std::f32::consts::TAU * phase as f32 / cfg.count as f32;
    let angle = if cfg.scene == "single" { 0.42 } else { 0.18 };
    Transform::from_translation(
        Vec3::new(angle * t.sin(), 0.085 + 0.065 * t.cos(), 1.).normalize() * 125.,
    )
    .looking_at(Vec3::ZERO, Vec3::Y)
}

fn step(
    cfg: Res<Config>,
    mut frame: Local<u32>,
    mut camera: Single<&mut Transform, With<Camera3d>>,
) {
    let phase = (*frame + cfg.count - cfg.warmup % cfg.count) % cfg.count;
    **camera = pose(&cfg, phase);
    frame_tick(*frame, phase);
    *frame += 1;
}
