//! 独立三维视口模块：模型装卸、离屏渲染、相机控制与拾取，以及视口显示基建
//! ——主题渐变背景、地面网格与原点三色轴、ViewCube 视角跳转动画。
//!
//! 立方体本体不在这儿：它是 egui 侧的正交小部件（`plant_ui::workbench::viewcube`），
//! 这一侧只负责把相机姿态逐帧发布出去、并执行它发回的 `SnapView`。曾有一版
//! 第二正交相机 + RenderLayer 的场景内立方体走到一半，被换掉的原因写在
//! viewcube 模块头上：中文面标、悬停高亮、26 区命中在 egui 里是二十行投影，
//! 在场景里是字体栅格化加射线拾取一整套。

use std::collections::{HashMap, HashSet, VecDeque};
use std::f32::consts::FRAC_PI_2;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use web_time::{Duration, Instant};

use std::str::FromStr;

use aios_core::RefU64;
use aios_core::pdms_types::PdmsGenericType;
use aios_core::shape::pdms_shape::PlantMesh;
use bevy::anti_alias::fxaa::Fxaa;
use bevy::asset::io::Reader;
use bevy::asset::{
    AssetLoader, AssetServer, Assets, LoadContext, LoadState, RenderAssetUsages, embedded_asset,
};
use bevy::camera::visibility::{RenderLayers, VisibilitySystems};
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::core_pipeline::prepass::NormalPrepass;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::mesh::PrimitiveTopology;
use bevy::render::render_resource::{
    Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::renderer::{RenderAdapter, RenderDevice};
use bevy::render::view::NoIndirectDrawing;
use bevy::render::{Render, RenderApp, RenderSystems, renderer::render_system};
use bevy::transform::TransformSystems;
use bevy_egui::{EguiTextureHandle, EguiUserTextures, egui};
use plant_ui::{
    AntiAlias, CameraGesture, CameraMotion, CameraPose, IsolateMatching, LookMode, ModelAction,
    ModelRecord, TubeSegment, ViewportLook,
};

pub mod e3d_look;
mod batch_stats;
pub mod history;
mod look_materials;
mod mesh_opt;
mod occlusion;
mod scene_load;
mod measurement;
pub mod scene_priority;
mod scene_preview;
pub use scene_preview::{PreviewBudget, ScenePreview};
mod scene_upload;
mod scene_batches;
mod scene_dtx;
#[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
pub use scene_dtx::configure_dtx_device;
mod scene_blocks;
mod motion_quality;
mod navigation;
pub use scene_load::Counters as SceneCounters;
pub mod scene_hints;
pub mod scene_decode;
mod mesh_lod;
mod mesh_lod_decode;
#[cfg(any(target_arch = "wasm32", test))]
mod webgl_order;
#[cfg(any(target_arch = "wasm32", test))]
mod pbr_path;
#[cfg(target_arch = "wasm32")]
mod mesh_worker;
pub mod model_lines;
pub use model_lines::ModelLinesOp;
#[cfg(any(target_arch = "wasm32", test))]
mod mesh_fetch;
pub mod mesh_source;
mod render_gate;
#[cfg(any(test, all(target_arch = "wasm32", feature = "viewport-bench")))]
mod replay_gate;
#[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
mod replay;
#[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
mod cpu_probe;
mod room_clip;
mod room_space;
mod selection_outline;
mod stats;
mod virtual_hole;

use e3d_look::env_cube::SglEnvCube;
use e3d_look::material::SglLookMaterial;
use e3d_look::post::{
    SglLookDebugView, SglLookPost, SglLookPostPlugin, blur_sharpness_for_depth_range,
    eye_depth_range,
};
use look_materials::{LookMaterials, MaterialAssets, SelectionPalette};

pub use room_clip::{RoomClipPhase, RoomClipStatus, RoomVolumeBatch, panel_bounds_mm};

const INITIAL_SIZE: UVec2 = UVec2::new(1200, 700);
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(120);
/// 拖动降画质的保持时长：最后一次手势之后这么久没有新手势，才恢复超采样与伪阴影。
/// 滚轮一格一格地来，太短会在两格之间来回重建离屏图。
const INTERACTION_QUALITY_HOLD: Duration = Duration::from_millis(200);
/// 没有渲染设备可问（单元测试）时当作纹理边长上限：wgpu 的 downlevel 缺省。
const DEFAULT_MAX_TEXTURE_DIM: u32 = 8192;
/// 模型单位（PDMS 毫米）到世界单位：1 mm = 0.01 世界单位，也就是
/// **1 世界单位 = 100 mm**。它只挂在 `SceneRoot` 上，所以场景里任何表示
/// 「多长」的数都要过这一层才有物理意义。
pub const MODEL_SCALE: f32 = 0.01;
/// 上一行的倒数。网格与三轴按真实长度反推世界尺寸走它，两个方向同源，
/// 改比例只动 `MODEL_SCALE` 一处。
const MM_PER_WORLD: f32 = 1.0 / MODEL_SCALE;
const HEADLIGHT_LIFT: f32 = 0.6;
const HEADLIGHT_SIDE: f32 = 0.35;

/// ViewCube 视角跳转的插值时长。Autodesk 规范里是 0.5s，S1-C 定 0.3s——
/// orbit 焦点不动，短一点更跟手。
const SNAP_SECS: f32 = 0.3;
/// 地面网格每侧线数与主线间隔：40×40 格、每 5 条一根主线（S1-C 规格）。
const GRID_HALF_LINES: i32 = 20;
const GRID_MAJOR_EVERY: i32 = 5;
/// 主 / 次网格线的线心不透明度；顶点色让线端渐隐到 0，充当「随距离淡出」。
const GRID_MAJOR_ALPHA: f32 = 0.5;
const GRID_MINOR_ALPHA: f32 = 0.22;
/// 视野里横着大致铺多少格；格距按它从相机距离反推。
const GRID_CELLS_ACROSS: f32 = 12.0;
/// 格距的上下限，用**真实长度**（毫米）表述：下界是模型自身的精度量级，
/// 上界够装下整个厂区。两端都取在档位上（1×10⁰ / 1×10⁶），所以夹过之后
/// 再落档不会又被推出界。
const GRID_MIN_MM: f32 = 1.0;
const GRID_MAX_MM: f32 = 1_000_000.0;
/// 开机档位：一格 1 世界单位。首帧 `update_grid` 就按相机距离改写它，这个值
/// 只决定「相机第一帧就位之前」那一瞬间的网格。
const INITIAL_GRID_LEVEL: f32 = 1.0;
/// 原点三轴长（单位：格）。整根轴挂在网格档位上等比缩放，取一格意味着它在
/// 屏幕上恒定占 `1 / GRID_CELLS_ACROSS` 的宽度，不随远近变大；单臂长度也正好
/// 等于 HUD 报的那句「一格 N m」，三轴顺带当比例尺。
const AXIS_CELLS: f32 = 1.0;
/// 轴端箭头高（同为格数）。箭头底面要严丝合缝接在杆末端、轴标签又要落在箭尖
/// 之外，两处位置都从它推，别再各写各的常数。
const AXIS_TIP_HEIGHT: f32 = 0.18;
/// X / Y / Z 轴的世界方向：PDMS 的 X、Y、Z 过了装载旋转就是这三条。
const AXIS_DIRS: [Vec3; 3] = [Vec3::X, Vec3::NEG_Z, Vec3::Y];
/// X 红 / Y 绿 / Z 蓝（S1-B 稿取值）。egui 侧轴标签用同一组色，两处要一致。
const AXIS_COLORS: [Color; 3] = [
    Color::srgb(0.851, 0.329, 0.302),
    Color::srgb(0.298, 0.686, 0.431),
    Color::srgb(0.294, 0.482, 0.898),
];
/// 模型 PBR 参数：管道厂里的构件多是漆过的金属与混凝土，低金属度、偏粗糙，
/// 高光收敛一点才不至于每根管子都糊成一片镜面。金属度全交给贴图时代之前，
/// 这一档定死是从 rs-plant3-d 的观感里对出来的。
const MODEL_METALLIC: f32 = 0.1;
const MODEL_ROUGHNESS: f32 = 0.7;
/// 选中色：PBR 外观下选中件的填色，也是两种外观下选中描边的颜色（缺省配色，见
/// `look_materials::SelectionPalette`）。与 rs-plant3-d outline 的 ORANGE_RED 同源。
const SELECT_COLOR: Color = Color::srgb(1.0, 0.27, 0.0);
/// 房间面板 X-Ray：淡蓝、约 25% 不透明度。
const XRAY_COLOR: Color = Color::srgba_u8(89, 169, 255, 64);
/// 无效 TUBI 诊断虚线的真实长度节距（模型数据单位为毫米）：`invalid_tubi_fallback_line_mesh` 按它切段，
/// 线段本身是 `ModelMesh { line: true }`，材质由 `LookMaterials` 给。
const INVALID_TUBI_DASH_MM: f32 = 100.0;
const INVALID_TUBI_GAP_MM: f32 = 80.0;
/// 尺寸标注层的线色（计划 B3）。不参与光照（`fallback_line_material`），免得随视角变暗；
/// 取近白而不取管道绿 / 结构蓝那几档类型色，标注得一眼分得出不是构件。
const DIMENSION_COLOR: Color = Color::srgb_u8(240, 240, 240);
/// 开机默认网格线色（深色主题的 viewport token #46586A）。首帧 App 就会按当前主题发
/// `SetViewportGrid` 盖掉，这里只求「主题命令到达前别闪一下别的颜色」。视口底色不归 Bevy 侧：
/// 主相机清成透明，PBR 外观下露出绘制层按主题画在纹理底下的渐变，E3D 外观下由后处理合成段画进离屏图。
const DEFAULT_GRID: Color = Color::srgb(0.275, 0.345, 0.416);

pub struct View3dPlugin;

/// World-origin axes are a diagnostic overlay, not model geometry. Keep one
/// resolved switch for both the Bevy meshes and the egui labels so disabled
/// mode cannot leave orphan X/Y/Z labels behind.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
struct WorldAxesEnabled(bool);

impl Default for WorldAxesEnabled {
    fn default() -> Self {
        Self(parse_world_axes_flag(
            std::env::var("PLANT_UI_WORLD_AXES").ok().as_deref(),
        ))
    }
}

fn parse_world_axes_flag(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// GPU 间接绘制（Bevy 的 GPU 预处理 + indirect multi-draw）的逃生口，缺省开；`PLANT_UI_INDIRECT_DRAW=0`
/// 关掉——主相机挂 `NoIndirectDrawing`，退到 `PreprocessingOnly`（变换仍在 GPU 上算，绘制改直接 draw）。
/// 2026-10-25 本机 RX 590 + Vulkan：间接路径下 prepass 整段不落笔（边线 / 伪阴影全无），直接绘制或
/// DX12 都正常；Bevy 0.16 的机器相关缺陷（bevy#18904 / #19000）。与 `PLANT_UI_WORLD_AXES` 同一类开关。
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
struct IndirectDrawing(bool);

impl Default for IndirectDrawing {
    fn default() -> Self {
        Self(parse_indirect_draw_flag(
            std::env::var("PLANT_UI_INDIRECT_DRAW").ok().as_deref(),
        ))
    }
}

fn parse_indirect_draw_flag(value: Option<&str>) -> bool {
    !value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    })
}

impl Plugin for View3dPlugin {
    fn build(&self, app: &mut bevy::prelude::App) {
        #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
        {
            replay::install(app);
            cpu_probe::install(app);
        }
        embedded_asset!(app, "e3d_look/sgl_look.wesl");
        scene_dtx::install(app);
        motion_quality::install(app);
        navigation::install(app);
        if scene_hints::enabled("scene_scheduling", true) {
            app.insert_resource(bevy::render::render_asset::RenderAssetBytesPerFrame::new(
                4 * 1024 * 1024,
            ));
        }
        history::install(app);
        let options = mesh_opt::Options::startup();
        occlusion::install(app, options);
        #[cfg(any(target_arch = "wasm32", test))]
        pbr_path::install(app, options);
        app.insert_resource(options)
            .init_resource::<mesh_opt::Inventory>()
            .init_resource::<ViewportResizeSync>()
            .init_resource::<WorldAxesEnabled>()
            .init_resource::<IndirectDrawing>()
            .init_resource::<render_gate::ViewportRenderGate>()
            .init_resource::<render_gate::PipelinesPending>()
            .init_resource::<room_clip::RoomClip>()
            // 选中配色启动时读一次环境变量（`PLANT_UI_SELECTION_PALETTE`），进程内不变。
            .insert_resource(
                LookMaterials::with_palette(SelectionPalette::from_env()).enable_reuse(options.batches),
            )
            // E3D 外观的实体材质（prepass 开、阴影关，见它的 `Material` 实现）。
            .add_plugins(MaterialPlugin::<SglLookMaterial>::default())
            // 边线 / 伪阴影后处理（阶段二）：只对挂了生效 `SglLookPost` 的视图跑。
            .add_plugins(SglLookPostPlugin)
            // 选中描边：`Core3d` 调度里排在 E3D 后处理之后（按系统集合排，与插件先后无关）。
            .add_plugins(selection_outline::SelectionOutlinePlugin)
            .add_plugins(ExtractResourcePlugin::<ViewportResizeSync>::default())
            .init_asset_loader::<MeshLoader>()
            .init_resource::<mesh_lod::DisplayMeshes>()
            .init_resource::<scene_batches::SpatialBatches>()
            .add_systems(PostUpdate, scene_priority::publish.after(publish_camera))
            .add_systems(
                PostUpdate,
                scene_load::observe_visible.after(scene_batches::filter_draws),
            )
            .add_systems(Update, scene_preview::display.before(load_models))
            .add_systems(
                PostUpdate,
                scene_batches::filter_draws
                    .after(VisibilitySystems::CheckVisibility)
                    .before(stats::collect_view_stats),
            )
            .add_systems(
                PostUpdate,
                scene_batches::prepare
                    .after(mesh_lod::select)
                    .before(render_gate::gate_viewport_render),
            )
            .add_systems(
                Update,
                mesh_lod::preview
                    .after(load_models)
                    .before(mesh_lod::restore_before_edits),
            )
            .add_systems(
                Update,
                mesh_lod::restore_before_edits
                    .after(track_tube_segments)
                    .before(room_clip::apply_room_clip_ops),
            )
            .add_systems(
                PostUpdate,
                mesh_lod::select
                    .after(publish_camera)
                    .after(VisibilitySystems::VisibilityPropagate)
                    .after(VisibilitySystems::CalculateBounds)
                    .before(render_gate::gate_viewport_render),
            )
            .add_systems(
                Startup,
                (
                    setup,
                    room_clip::setup_room_clip,
                    virtual_hole::setup_virtual_hole,
                    model_lines::setup_model_lines,
                ),
            )
            .add_systems(
                Update,
                (
                    load_models,
                    update_mesh_progress,
                    retry_meshes,
                    // 拖动降画质的到期与倍数回写。宿主下发手势时已续期，排在 apply_resize 之前，
                    // 同一帧就开始按新倍数重建离屏图。
                    update_interaction_quality,
                    apply_resize,
                    apply_commands,
                    model_lines::apply_model_lines_ops,
                    // 直段根的 Visibility 这一帧被谁改过都在这儿记一笔（逐段眼睛，ADR-0033 阶段四）。
                    track_tube_segments,
                    // 房间体与直段截断排在可见性 / 隔离落地之后、材质刷新之前：补出来的兄弟段
                    // 带着 `ModelMesh` 出生，材质由同帧的 apply_materials 按外观补上。
                    room_clip::apply_room_clip_ops,
                    (
                        room_clip::advance_room_clip,
                        room_clip::sync_room_roots,
                        room_clip::sync_room_lines,
                    )
                        .chain(),
                    // 虚拟孔洞（ADR-0031）：指令与布尔推进同样排在材质刷新之前；
                    // 被替换过网格的实体由 apply_hole_materials 在 apply_materials 之后接管材质。
                    virtual_hole::apply_virtual_hole_ops,
                    virtual_hole::advance_virtual_hole,
                    (room_space::classify, room_space::sync).chain(),
                    apply_materials,
                    virtual_hole::apply_hole_materials,
                    animate_snap,
                    update_grid,
                    // 选中描边的遮罩跟着本帧的离屏图尺寸与投影走：排在 apply_resize 与改投影的几个系统之后。
                    selection_outline::sync_selection_mask,
                )
                    .chain(),
            )
            .add_systems(
                PostUpdate,
                (
                    aim_headlight.before(TransformSystems::Propagate),
                    // 发布的是本帧真正用于渲染的姿态，所以要等传播完。
                    publish_camera.after(TransformSystems::Propagate),
                    room_space::project.after(publish_camera)
                        .after(VisibilitySystems::VisibilityPropagate)
                        .before(render_gate::gate_viewport_render),
                    // 后处理的深度范围同理用本帧的相机位姿。
                    sync_camera_look
                        .after(TransformSystems::Propagate)
                        .after(selection_outline::update_selection_outline),
                    // 空闲停画：相机姿态、显隐与外观件都定了之后才判；相机被唤醒的这一帧要赶上可见性检查。
                    render_gate::gate_viewport_render
                        .after(TransformSystems::Propagate)
                        .after(VisibilitySystems::VisibilityPropagate)
                        .after(sync_camera_look)
                        .before(VisibilitySystems::CheckVisibility),
                    render_gate::freeze_view_visibility_while_idle
                        .after(render_gate::gate_viewport_render)
                        .in_set(VisibilitySystems::CheckVisibility),
                    // 选中描边：有没有选中件 / 颜色 / 宽度在闸门之前定（变了要醒来画一帧），遮罩相机的开关跟在
                    // 闸门之后、可见性检查之前（刚打开的相机要赶上同一帧的检查）。
                    selection_outline::update_selection_outline
                        .before(render_gate::gate_viewport_render),
                    selection_outline::gate_selection_mask
                        .after(render_gate::gate_viewport_render)
                        .before(VisibilitySystems::CheckVisibility),
                    // 渲染统计（关着时进门就走）：排在可见性检查收口之后，数的是这一帧定下来的可见性；也排在闸门
                    // 之后，相机这一帧画不画已经定了。
                    batch_stats::collect.after(stats::collect_view_stats),
                    stats::collect_view_stats
                        .after(render_gate::gate_viewport_render)
                        .after(VisibilitySystems::MarkNewlyHiddenEntitiesInvisible),
                ),
            );
        // `--look-demo` / `?look_demo=1`（E3D 外观移植计划的演示厂）：宿主插了 `LookDemo` 资源才摆场景。
        // debug 构建总带着，release 构建要开 `look-demo` feature（浏览器端像素验收用）。
        #[cfg(any(debug_assertions, feature = "look-demo"))]
        app.add_systems(PostStartup, e3d_look::demo::spawn_look_demo)
            .add_systems(Update, e3d_look::demo::report_frame_time);
        let pipelines_pending = app
            .world()
            .resource::<render_gate::PipelinesPending>()
            .clone();
        scene_upload::install(app);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            #[cfg(any(target_arch = "wasm32", test))]
            webgl_order::install(render_app);
            render_app.insert_resource(pipelines_pending).add_systems(
                Render,
                (
                    acknowledge_viewport_render,
                    render_gate::publish_pending_pipelines,
                )
                    .after(render_system)
                    .in_set(RenderSystems::Render),
            );
        }
    }
}

/// 主世界把待切换代次提取到 Render world；Render world 只有在整张 render graph
/// 跑完之后才确认该代次。两个原子量由两边共享，不把“过了一次 Update”误当成
/// “离屏相机真的画完了一帧”。
#[derive(Resource, Clone, ExtractResource)]
#[extract_app(RenderApp)]
struct ViewportResizeSync {
    requested_generation: u64,
    rendered_generation: Arc<AtomicU64>,
    rendered_frames: Arc<AtomicU64>,
}

impl Default for ViewportResizeSync {
    fn default() -> Self {
        Self {
            requested_generation: 0,
            rendered_generation: Arc::new(AtomicU64::new(0)),
            rendered_frames: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl ViewportResizeSync {
    fn acknowledge_rendered(&self) {
        self.rendered_generation
            .store(self.requested_generation, Ordering::Release);
        self.rendered_frames.fetch_add(1, Ordering::Release);
    }

    fn generation_is_rendered(&self, generation: u64) -> bool {
        self.rendered_generation.load(Ordering::Acquire) >= generation
    }

    fn rendered_frames(&self) -> u64 {
        self.rendered_frames.load(Ordering::Acquire)
    }
}

fn acknowledge_viewport_render(sync: Res<ViewportResizeSync>) {
    sync.acknowledge_rendered();
}

#[derive(Resource)]
pub struct View3d {
    work_area: [f32; 4],
    pub texture: egui::TextureId,
    /// 视口的逻辑像素尺寸（绘制层要的那个）。离屏图的物理尺寸 = `size × render_scale`。
    pub size: UVec2,
    /// E3D 外观的整帧超采样倍数（E3D 外观移植计划阶段三）：离屏图按 `size × render_scale` 分配，egui 线性采样
    /// 缩回视口（2× 整数倍 = 4 像素盒式平均，就是 sglDx11 HLR 的 Σ/N 与 MSAA 解析的结构）。由 [`render_scale_for`] 按外观定。
    render_scale: u32,
    /// 正在展示的离屏图是按哪个倍数建的；与 `render_scale` 不等时 `apply_resize` 按同一套「新图渲染完才换」纪律重建。
    image_scale: u32,
    /// 这台设备能不能跑边线 / 伪阴影（E3D 外观移植计划阶段四）：门槛是浮点颜色附件——探测看 `Rgba16Float` 能否当
    /// 渲染附件（WebGL2 要 `EXT_color_buffer_float`，wgpu 按它判半浮点可渲染），ND 纹理实际用哪种格式另由
    /// `e3d_look::post::nd_texture_format` 定（能用 `Rgba32Float` 就用它）。不支持就不挂 prepass、不跑后处理、不超采样
    /// （留着 MSAA 4×，FXAA 也不挂），材质与背景照常；设置窗「边线 / 伪阴影 / 抗锯齿」几格由宿主按这个值灰掉。
    post_effects_supported: bool,
    /// 设备二维纹理的边长上限（`Limits::max_texture_dimension_2d`）。离屏图的物理尺寸 `size × render_scale`
    /// 夹在它之内：超采样时拖得很宽的窗（或启动头几帧的异常尺寸）不能让 wgpu 校验炸掉。
    max_texture_dim: u32,
    /// 相机世界旋转的三列：right / up / back。egui 侧 ViewCube 的全部输入。
    pub camera_rot: [[f32; 3]; 3],
    /// 相机此刻的完整位姿（位置 / 姿态 / 转心），与 `camera_rot` 同拍发布。
    /// 宿主的导航历史每次换选中都抄一份走，回放时原样经 [`Self::restore_camera`] 送回。
    pub camera_pose: CameraPose,
    /// World space (not model space) to homogeneous clip coordinates.
    pub clip_from_world: Mat4,
    /// X / Y / Z 轴端标签在渲染纹理上的归一化 UV；出画或在相机身后为 None。
    pub axis_labels: [Option<[f32; 2]>; 3],
    /// 当前地面网格的格距，**真实长度（毫米）**。HUD 的比例读数用它。
    /// 读数与网格必须是同一个数：另算一遍迟早与眼睛看见的格子对不上。
    pub grid_cell_mm: f32,
    image: Handle<Image>,
    commands: VecDeque<ViewCommand>,
    pending_models: VecDeque<ModelBatch>,
    loading_meshes: Vec<LoadingMesh>,
    load_tracker: scene_load::LoadTracker,
    /// 加载失败的网格，**一直留到重试成功为止**。
    ///
    /// 与 `loading_meshes` 那份「装完即清」的账不同：换过网格目录之后要重来的正是
    /// 这些，清掉就无从下手了。
    failed_meshes: Vec<LoadingMesh>,
    /// 已经重新发出、还没有结果的那些。
    retrying_meshes: Vec<RetryingMesh>,
    /// 宿主要求重试，以及重来哪些；`retry_meshes` 下一帧照办。
    retry_requested: Option<RetryScope>,
    // 选中范围的显式重试按文件归并，同一网格的所有实例共用一次请求和回执。
    retry_paths: HashSet<String>,
    /// 正在进行的这一轮重试的账。
    retry_round: RetryRound,
    /// 重试那条线上发生了什么，等宿主来取。
    mesh_retry_events: Vec<MeshRetryEvent>,
    mesh_progress: Option<MeshLoadProgress>,
    desired_visibility: HashMap<RefU64, bool>,
    /// 每个模型在场景里的**实际**渲染结果。与 `desired_visibility` 分开记：
    /// 那一份是收到的指令，这一份是指令真的落到实体和网格文件上之后的样子。
    render_states: HashMap<RefU64, RenderState>,
    /// 实际状态变过、还没被宿主取走的模型。
    render_dirty: HashSet<RefU64>,
    /// 直段的逐段实际可见性（ADR-0033 阶段四）：BRAN refno → 直段身份 → 这条直段的根此刻可见否。只有带
    /// [`TubeSegment`] 进场景的根才在账上；`track_tube_segments` 盯着根的 `Visibility` 变更回写，不问是哪条
    /// 指令改的，所以整根的显隐 / 隔离与逐段的 `SetTubeSegmentsVisible` 记的是同一张账。
    tube_states: HashMap<RefU64, HashMap<TubeSegment, bool>>,
    /// 逐段账变过、还没交给宿主的 BRAN。
    tube_dirty: HashSet<RefU64>,
    pending_resize: Option<(UVec2, Instant)>,
    /// 拖动降画质：最近一次相机手势续到的期限。`Some` = 正在交互，超采样倍数压到 1、伪阴影暂停（边线照画，
    /// prepass 不摘，免得管线重编）。由 [`update_interaction_quality`] 到期清掉。
    interacting_until: Option<Instant>,
    /// `PLANT_UI_DRAG_DOWNGRADE=0` 时为 false：交互期间也保持全画质。
    drag_downgrade: bool,
    motion_level: u8,
    /// 已经改给离屏相机、但还没交给 egui 的新目标。至少让相机完整画过一帧再切，
    /// 否则窗口相机会采到刚创建、内容尚空的 GPU 纹理。
    prepared_resize: Option<PreparedResize>,
    /// 已不再展示/写入、但上一帧的 egui paint job 或 render world 仍可能引用的目标。
    /// 再等一个确认完成的渲染帧才同时注销 TextureId 与 Image asset。
    retired_resize: VecDeque<RetiredResize>,
    survey: measurement::Survey,
    picked: Option<plant_ui::vm::PickResult>,
    pub pick_revision: u64,
    geometry_epoch: u64,
    selected: HashSet<RefU64>,
    /// 主选中 = 宿主 `Selection::primary()`（最后一次点中的那一个），E3D 口径的 CE：E3D 外观下
    /// 它染 CE yellow，其余选中染 highlight white；PBR 外观下两者同色。总在 `selected` 里。
    primary: Option<RefU64>,
    selection_dirty: bool,
    /// 悬停目标换了、还没刷进材质。与 `selection_dirty` 分开：选择集变了要全场重挑，悬停变了
    /// 只动「旧目标 + 新目标」那一两个实体，分开记才不用为一次鼠标移动付全场遍历。
    hover_dirty: bool,
    /// 鼠标此刻掠过的那一个（E3D 的 active）。宿主按指针位置下发；只对未选中件生效
    /// （选中件不被悬停色覆盖）。与 `picked` 分开：那个是「点中了」，这个是「指着」。
    hovered: Option<RefU64>,
    /// 上一帧已经刷进材质的悬停目标。悬停是连续动作，每换一件都全场重挑一遍材质太贵
    /// （整库五万网格），所以 `apply_materials` 只重挑「旧目标 + 新目标」命中的实体——这个字段
    /// 就是那个「旧目标」。其余实体的悬停态没变，句柄原样留着。
    hover_applied: Option<RefU64>,
    /// 当前完整的 X-Ray 目标集；同时匹配模型 refno 与 owner。
    xray: HashSet<RefU64>,
    clearance_targets: HashMap<RefU64, [u8; 4]>,
    material_dirty: bool,
    /// 每个模型（与它的 owner）的包围盒。只经 [`Self::extend_model_bounds`] / [`Self::remove_bounds`] /
    /// [`Self::clear_bounds`] 改，免得漏翻 `bounds_dirty`。
    bounds: HashMap<RefU64, (Vec3, Vec3)>,
    /// `bounds` 全体的并集缓存。E3D 外观每帧都要用它算模糊锐度，整库五万个盒子不能每帧现算。
    scene_aabb: Option<(Vec3, Vec3)>,
    /// `scene_aabb` 过期了（删过盒子，并集没法增量缩），下次读时重算。
    bounds_dirty: bool,
    /// 隔离前逐个模型根的可见性快照（同一 BRAN 的直段可以不同）。`Some` = 正处于隔离中。
    /// 只记第一次：连续隔离退出时回到隔离前的世界，而不是上一间房。
    isolate_restore: Option<HashMap<(RefU64, Entity), bool>>,
    room_isolation: Option<room_clip::RoomIsolation>,
    /// 仅在标注启用且场景发生变化时重建可见构件的障碍盒。
    dimension_obstacles: Option<(RefU64, [[f32; 3]; 2], Arc<Vec<[[f32; 3]; 2]>>)>,
    /// 尺寸标注层的文字（毫米锚点 + 文字），随 `Dimensions` 命令整层替换（计划 B3）。
    dimension_labels: Vec<DimensionLabel>,
    /// 上一帧把每条文字锚点投影到纹理上的结果，与 `dimension_labels` 同长同序；
    /// 出画或在相机身后为 None。由 `publish_camera` 在变换传播之后写。
    dimension_label_uvs: Vec<Option<[f32; 2]>>,
    /// 房间体图层的待办（直段截断计划 M2）：宿主经 `set_room_volume` 等交来，`room_clip` 按序执行。
    room_clip_ops: VecDeque<room_clip::RoomClipOp>,
    spaces: room_space::SpaceState,
    /// 房间体图层上一拍的回执；没有房间体时为 `None`。
    room_clip_status: Option<RoomClipStatus>,
    /// 房间视图里「视图适应」与 Home 对准的房间体包围盒（场景世界系）。没有房间体时为 `None`。
    room_frame_bounds: Option<(Vec3, Vec3)>,
    /// 虚拟孔洞图层的待办（ADR-0031）：宿主经 `virtual_hole_op` 交来，`virtual_hole` 按序执行。
    virtual_hole_ops: VecDeque<plant_ui::virtual_hole::VirtualHoleOp>,
    pub(crate) model_line_ops: VecDeque<ModelLinesOp>,
    /// 虚拟孔洞图层攒下的布尔回执，宿主每帧经 `take_virtual_hole_receipts` 取走。
    virtual_hole_receipts: Vec<plant_ui::virtual_hole::VirtualHoleReceipt>,
    /// 选中孔洞的标签（毫米锚点 + 文字），随选中整份替换（ADR-0031 阶段二）。
    hole_labels: Vec<DimensionLabel>,
    /// 上一帧把孔洞标签锚点投影到纹理上的结果，与 `hole_labels` 同长同序；
    /// 出画或在相机身后为 None。由 `publish_camera` 在变换传播之后写。
    hole_label_uvs: Vec<Option<[f32; 2]>>,
    /// 三维外观（E3D 外观移植计划）：设置下发的整份。换了就翻 `material_dirty`，材质全场重挑。
    /// 视口底色：E3D 外观下由后处理的合成段在字节域里画进离屏图、输出不透明；绘制层按外观画的那层渐变
    /// （宿主 `look_background`）只在 PBR 外观、设备跑不了后处理、或管线还没编好的头几帧露出来。
    /// Bevy 侧没有背景相机：主相机清成透明（`Color::NONE`），底下露的就是绘制层那层。
    look: ViewportLook,
    theme_background: Option<(Color, Color)>,
    /// 屏幕缩放（egui 的 `pixels_per_point`），宿主每帧经 [`Self::set_pixels_per_point`] 报。选中描边的宽度
    /// 按逻辑点定，乘它才是屏幕像素。
    pixels_per_point: f32,
    selection_appearance: plant_ui::settings::SelectionAppearance,
    /// 渲染统计量不量（设置里那一格，宿主每帧经 [`Self::set_stats_enabled`] 报）。关着时
    /// `stats::collect_view_stats` 进门就走，下面那份读数也是空的。
    stats_enabled: bool,
    /// 渲染统计此刻的读数（`stats` 模块每半秒结一次账），宿主经 [`Self::stats`] 取。
    stats: plant_ui::viewport_stats::ViewportStats,
    /// 渲染器跑在哪块卡、哪条后端上。进程内不变，`setup` 问一次；没有渲染设备（单元测试）时为 `None`。
    gpu: Option<plant_ui::viewport_stats::GpuInfo>,
}

mod framing;

impl View3d {
    fn reconcile_queued(&mut self) {
        self.load_tracker.reserved.clear();
        self.load_tracker.remaining_instances = 0;
        for batch in &self.pending_models {
            let mut reserve = |r: &ModelRecord| {
                *self
                    .load_tracker
                    .reserved
                    .entry(r.refno.refno())
                    .or_default() += 1;
                self.load_tracker.remaining_instances +=
                    r.insts.iter().filter(|i| !i.is_invalid_tubi).count();
            };
            match batch {
                ModelBatch::Continue(rows) => rows.iter().for_each(&mut reserve),
                ModelBatch::Ranked(queue) => queue.iter().for_each(&mut reserve),
                _ => {}
            }
        }
    }
    pub fn load(&mut self, models: Vec<ModelRecord>) {
        self.pending_models.clear();
        self.reconcile_queued();
        self.desired_visibility.clear();
        self.pending_models.push_back(ModelBatch::Replace(models));
    }

    /// 在当前场景上只追加新模型；调用方负责按 refno 去重。
    pub fn append(&mut self, models: Vec<ModelRecord>) {
        self.append_with_initial_frame(models, true);
    }

    /// 若调用方在网格就绪后自行取景，传 false，避免首批记录到达时抢走相机。
    pub fn append_with_initial_frame(&mut self, models: Vec<ModelRecord>, frame_if_empty: bool) {
        if models.is_empty() {
            return;
        }
        if let Some(ModelBatch::Append {
            models: pending,
            frame_if_empty: frame,
        }) = self.pending_models.back_mut()
        {
            pending.extend(models);
            *frame |= frame_if_empty;
        } else {
            self.pending_models.push_back(ModelBatch::Append {
                models,
                frame_if_empty,
            });
        }
    }

    /// 重算过的产物换掉场景里的旧几何：`stale` 名下的旧根与 `models` 在同一批里先卸后装。
    ///
    /// 不能拆成 `model(Unload)` 加 `append`：`Unload` 会把待装批里同 refno 的新模型一并滤掉；
    /// 反过来先卸后追加也不行，`apply_commands` 排在 `load_models` 之后，同一帧刚装上的
    /// 新实体会被它按 refno 一起卸掉。两种次序都是旧的卸了、新的没上。
    pub fn refresh(&mut self, stale: Vec<RefU64>, models: Vec<ModelRecord>) {
        let stale: HashSet<_> = stale.into_iter().collect();
        if stale.is_empty() {
            self.append(models);
            return;
        }
        for batch in &mut self.pending_models {
            batch.retain(|model| {
                !stale.contains(&model.refno.refno()) && !stale.contains(&model.owner.refno())
            });
        }
        self.desired_visibility
            .retain(|refno, _| !stale.contains(refno));
        self.reconcile_queued();
        self.pending_models
            .push_back(ModelBatch::Refresh { stale, models });
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        let wanted = UVec2::new(size[0].max(16), size[1].max(16));
        let prepared = self.prepared_resize.as_ref().map(|resize| resize.size);
        if (wanted == self.size && prepared.is_none()) || prepared == Some(wanted) {
            self.pending_resize = None;
        } else if self.pending_resize.map(|(size, _)| size) != Some(wanted) {
            self.pending_resize = Some((wanted, Instant::now()));
        }
    }

    pub fn camera(&mut self, gesture: CameraGesture) {
        // 松手不续期：保持期从最后一次真动作算起，到期由 `update_interaction_quality` 收。
        if self.drag_downgrade && !matches!(gesture, CameraGesture::End) {
            self.interacting_until = Some(Instant::now() + INTERACTION_QUALITY_HOLD);
        }
        self.commands.push_back(ViewCommand::Camera(gesture));
    }

    /// 正处在拖动降画质期间（手势进行中，或最后一次手势之后还没过保持期）。
    fn interacting(&self) -> bool {
        self.interacting_until.is_some()
    }

    /// 复用定位命令的世界包围盒，不逐帧遍历网格。
    pub fn model_bounds_mm(&self, refno: RefU64) -> Option<[[f32; 3]; 2]> {
        let &(min, max) = self.bounds.get(&refno)?;
        let bounds = [min, max].map(|p| p * MM_PER_WORLD);
        (min.cmple(max).all() && bounds.iter().all(|p| p.is_finite()))
            .then(|| bounds.map(|p| p.to_array()))
    }

    /// 把一个盒子并进构件的包围盒，缓存有效时同步更新场景范围。
    fn extend_model_bounds(&mut self, refno: RefU64, min: Vec3, max: Vec3) {
        self.dimension_obstacles = None;
        extend_bounds(&mut self.bounds, refno, min, max);
        if !self.bounds_dirty {
            self.scene_aabb = Some(match self.scene_aabb {
                Some((lo, hi)) => (lo.min(min), hi.max(max)),
                None => (min, max),
            });
        }
    }

    fn remove_bounds(&mut self, removed: &HashSet<RefU64>) {
        self.dimension_obstacles = None;
        let before = self.bounds.len();
        self.bounds.retain(|refno, _| !removed.contains(refno));
        if self.bounds.len() != before {
            self.bounds_dirty = true;
        }
    }

    fn clear_bounds(&mut self) {
        self.dimension_obstacles = None;
        self.bounds.clear();
        self.scene_aabb = None;
        self.bounds_dirty = false;
    }

    /// 所有已装模型包围盒的并集；没有模型为 `None`。
    fn scene_aabb(&mut self) -> Option<(Vec3, Vec3)> {
        if self.bounds_dirty {
            self.scene_aabb = union_of_bounds(&self.bounds);
            self.bounds_dirty = false;
        }
        self.scene_aabb
    }

    pub fn is_isolated(&self) -> bool {
        self.isolate_restore.is_some()
    }

    /// 沿线测量单独维护半透明材质，不替换房间或用户的 X-Ray。
    pub fn set_clearance_targets(&mut self, targets: HashMap<RefU64, [u8; 4]>) {
        if self.clearance_targets != targets {
            self.load_tracker.priority_epoch = self.load_tracker.priority_epoch.wrapping_add(1);
            self.clearance_targets = targets;
            self.material_dirty = true;
        }
    }

    pub fn model(&mut self, action: ModelAction) {
        if matches!(
            action,
            ModelAction::SetVisible { .. }
                | ModelAction::SetTubeSegmentsVisible { .. }
                | ModelAction::Unload { .. }
                | ModelAction::HideAll
                | ModelAction::ShowAll
                | ModelAction::Isolate { .. }
                | ModelAction::ExitIsolate
        ) {
            self.geometry_epoch = self.geometry_epoch.wrapping_add(1);
            self.pick_revision = self.pick_revision.wrapping_add(1);
        }
        if let ModelAction::Unload { refnos } = &action {
            let removed: HashSet<_> = refnos.iter().copied().collect();
            for batch in &mut self.pending_models {
                batch.retain(|model| {
                    !removed.contains(&model.refno.refno())
                        && !removed.contains(&model.owner.refno())
                });
            }
            self.reconcile_queued();
        }
        record_model_visibility(&action, &mut self.desired_visibility);
        self.load_tracker.priority_epoch = self.load_tracker.priority_epoch.wrapping_add(1);
        // 同帧同向的连续显隐只遍历一次场景。反向、隔离、取景等命令始终保留原来的顺序。
        if let ModelAction::SetVisible { refnos, visible } = &action
            && let Some(ViewCommand::Model(ModelAction::SetVisible {
                refnos: previous,
                visible: direction,
            })) = self.commands.back_mut()
            && *direction == *visible
        {
            previous.extend_from_slice(refnos);
            return;
        }
        self.commands.push_back(ViewCommand::Model(action));
    }

    pub fn pick(&mut self, uv: [f32; 2]) {
        self.request_pick(plant_ui::vm::PickRequest { id: 0, uv });
    }

    pub fn request_pick(&mut self, request: plant_ui::vm::PickRequest) {
        self.commands.push_back(ViewCommand::Pick(request));
    }

    /// 指针掠过视口（E3D 的 active 预选）。`None` = 指针离开视口或落在浮层上，撤掉悬停色。
    ///
    /// 与 [`Self::pick`] 分开：那个是「点中了」，这个是「指着」；绘制层自己节流（每次射线
    /// 都要走一遍 `MeshRayCast`，整库五万网格按 60 Hz 发不起），这里只保证「同一目标不重复翻脏标」。
    pub fn hover(&mut self, uv: Option<[f32; 2]>) {
        self.commands.push_back(ViewCommand::Hover(uv));
    }

    /// 下发当前选择集与主选中（宿主 `Selection::primary()`，最后一次点中的那一个 = E3D 口径的 CE）。
    /// 传空集即取消全部高亮。宿主每次选择变更都发一遍整集，视口无状态地照它重刷——不发
    /// 「加了谁减了谁」，跟树侧 `SetSelection` 同理。不在集内的主选中按没有算。
    pub fn set_selection(&mut self, refnos: Vec<RefU64>, primary: Option<RefU64>) {
        let selected: HashSet<_> = refnos.into_iter().collect();
        let primary = primary.filter(|refno| selected.contains(refno));
        if self.selected != selected || self.primary != primary {
            self.selected = selected;
            self.primary = primary;
            self.load_tracker.priority_epoch = self.load_tracker.priority_epoch.wrapping_add(1);
            self.selection_dirty = true;
        }
    }

    /// 只在样式变化时刷新材质。粗细是屏幕空间参数，只需唤醒描边通道。
    pub fn set_selection_appearance(
        &mut self,
        appearance: plant_ui::settings::SelectionAppearance,
    ) {
        if self.selection_appearance.style != appearance.style {
            self.material_dirty = true;
        }
        self.selection_appearance = appearance;
    }

    /// 宿主每帧报一次屏幕缩放（egui 的 `pixels_per_point`）：选中描边的宽度按逻辑点定，高分屏上乘它
    /// 才不至于细成一根发丝。非正数、非有限值不收。
    pub fn set_pixels_per_point(&mut self, pixels_per_point: f32) {
        if pixels_per_point.is_finite()
            && pixels_per_point > 0.0
            && self.pixels_per_point != pixels_per_point
        {
            self.pixels_per_point = pixels_per_point;
        }
    }

    /// 主题下发的地面网格线色：进网格重建。视口底色不经这里（见 `look` 字段的说明）。
    pub fn set_grid_color(&mut self, grid: egui::Color32) {
        self.commands.push_back(ViewCommand::GridColor(srgb(grid)));
    }

    /// 设置下发的三维外观（E3D 外观移植计划）：整份换，视口照它换背景与材质。
    pub fn set_look(&mut self, look: ViewportLook) {
        self.commands.push_back(ViewCommand::Look(look));
    }

    /// 此刻生效的外观。
    /// 同步工作台背景。清除覆盖后，E3D 合成恢复预设的灰色背景。
    pub fn set_theme_background(&mut self, colors: Option<(egui::Color32, egui::Color32)>) {
        self.theme_background = colors.map(|(top, bottom)| (srgb(top), srgb(bottom)));
    }

    pub fn look(&self) -> ViewportLook {
        self.look
    }

    /// 相机此刻真正画着的离屏图是按哪个倍数建的。换倍数的过渡期里新图在预热（相机已指过去、egui 还没换），
    /// 以它为准；平时就是 `image_scale`。合成的超采样倍数要跟它，不跟目标值 `render_scale`——否则切倍数那
    /// 一两帧会对旧图按新倍数做块平均，闪一下半分辨率。
    fn rendering_scale(&self) -> u32 {
        self.prepared_resize
            .as_ref()
            .map_or(self.image_scale, |prepared| prepared.scale)
    }

    /// 这台设备能不能跑 E3D 外观的边线 / 伪阴影（半浮点颜色附件）。不能时这两样在视口里恒关，
    /// 设置里的值照存照发。
    pub fn post_effects_supported(&self) -> bool {
        self.post_effects_supported
    }

    /// 渲染统计量不量（宿主每帧报设置里那一格）。开与关都从一份空读数起：关着时不留旧数，再打开时不闪一下
    /// 上一回的帧率与三角形数。值没变就什么都不做。
    pub fn set_stats_enabled(&mut self, enabled: bool) {
        if self.stats_enabled == enabled {
            return;
        }
        self.stats_enabled = enabled;
        self.stats = plant_ui::viewport_stats::ViewportStats {
            gpu: self.gpu.clone(),
            target: physical_size(self.size, self.image_scale, self.max_texture_dim).to_array(),
            target_scale: self.image_scale,
            ..Default::default()
        };
    }

    /// 渲染统计此刻的读数；关着时是 `None`。刚打开时只有显卡与渲染目标两样：场景要等这一帧的可见性检查
    /// 过后（下一帧就有），帧率要攒满半秒的窗口。
    pub fn stats(&self) -> Option<&plant_ui::viewport_stats::ViewportStats> {
        self.stats_enabled.then_some(&self.stats)
    }

    /// 导航历史回放：把相机送回一份记下的位姿。走 Snap 那条 0.3s 插值动画，
    /// 中途任何手势立即让位——与 ViewCube 跳视角同一条规矩。
    pub fn toggle_projection(&mut self) {
        self.commands.push_back(ViewCommand::ToggleProjection);
    }

    pub fn restore_camera(&mut self, pose: CameraPose) {
        self.commands.push_back(ViewCommand::Pose(pose));
    }

    /// ViewCube 的视角跳转。方向已是世界系（换算在 egui 侧的立方体模块）。
    pub fn snap(&mut self, forward: [f32; 3], up: [f32; 3], fit: bool) {
        self.commands.push_back(ViewCommand::Snap {
            forward: Vec3::from(forward).normalize_or(Vec3::NEG_Z),
            up: Vec3::from(up).normalize_or(Vec3::Y),
            fit,
        });
    }

    pub fn take_picked(&mut self) -> Option<RefU64> {
        self.take_pick_hits()?.first().map(|hit| hit.refno)
    }

    pub fn take_pick_hits(&mut self) -> Option<Vec<plant_ui::vm::PickHit>> {
        self.take_pick_result().map(|result| result.hits)
    }

    pub fn take_pick_result(&mut self) -> Option<plant_ui::vm::PickResult> {
        self.picked.take()
    }

    pub fn preview(&mut self, target: Option<RefU64>) {
        self.commands.push_back(ViewCommand::Preview(target));
    }

    pub fn anchor_viewport(&mut self, world_mm: [f32; 3], shift: f32) {
        self.commands.push_back(ViewCommand::Anchor(
            Vec3::from_array(world_mm) * MODEL_SCALE,
            shift,
        ));
    }

    /// 只将源毫米到裁剪空间的变换交给 egui，避免与测量点（已转轴）混用。
    pub fn dimension_projection(&mut self, branch: RefU64, area: [[f32; 3]; 2]) -> plant_ui::mbd::Projection {
        if self.dimension_obstacles.as_ref().is_none_or(|(id, bounds, _)| *id != branch || *bounds != area) {
            let [min, max] = area.map(Vec3::from);
            let margin = Vec3::splat(((max-min).max_element() * 0.25).max(500.));
            let mut boxes = Vec::new();
            for (&id, state) in &self.render_states {
                // BRAN 自身的包围盒包括所有成员，不能用它封死整条管路。
                if id == branch || !state.visible || state.mesh_loaded == 0 {
                    continue;
                }
                if let Some(bounds) = self.source_bounds_mm(id) {
                    if Vec3::from(bounds[0]).cmple(max + margin).all()
                        && Vec3::from(bounds[1]).cmpge(min - margin).all() {
                        boxes.push(bounds);
                    }
                }
            }
            self.dimension_obstacles = Some((branch, area, Arc::new(boxes)));
        }
        plant_ui::mbd::Projection {
            clip_from_mm: (self.clip_from_world * scene_transform().to_matrix()).to_cols_array_2d(),
            obstacles_mm: self.dimension_obstacles.as_ref().unwrap().2.clone(),
        }
    }

    /// 用户确认重试后，即使上次报文件缺失也重读这一组模型的失败网格。
    pub fn retry_model_meshes(&mut self, models: &[RefU64]) {
        if !self.failed_meshes.is_empty() {
            self.retry_meshes_for(&models.iter().copied().collect());
        }
    }

    /// 重试入队到实际成功之间，渲染回执仍带着上轮失败计数。
    pub fn retrying_model_meshes(&self, models: &[RefU64]) -> bool {
        self.retrying_meshes.iter().any(|entry| models.contains(&entry.mesh.refno))
            || self.failed_meshes.iter().any(|mesh| {
                (self.retry_requested == Some(RetryScope::All) || self.retry_paths.contains(&mesh.path))
                    && models.contains(&mesh.refno)
            })
    }

    /// 相机包围盒从世界毫米还原到模型源坐标。Z 轴翻转时必须交换极值。
    pub fn source_bounds_mm(&self, id: RefU64) -> Option<[[f32; 3]; 2]> {
        let [lo, hi] = self.model_bounds_mm(id)?;
        Some([[lo[0], -hi[2], lo[1]], [hi[0], -lo[2], hi[1]]])
    }

    pub fn has_model_bounds(&self) -> bool {
        !self.bounds.is_empty()
    }

    /// 空间查询的净距与包围盒共用这一批线段和文字。管道 MBD 由工作台独立排版。
    pub fn set_dimensions(&mut self, batch: DimensionBatch) {
        self.commands
            .push_back(ViewCommand::Dimensions(Some(batch)));
    }

    /// 撤掉尺寸标注层。没挂着时是无操作。
    pub fn clear_dimensions(&mut self) {
        self.commands.push_back(ViewCommand::Dimensions(None));
    }

    pub fn push_model_lines_op(&mut self, op: ModelLinesOp) {
        self.model_line_ops.push_back(op);
    }

    /// 本帧落在画内的尺寸标注文字：纹理 UV（文字中心）+ 文字。出画与相机身后的已筛掉；
    /// 命令刚下、还没过一帧变换传播时是空的——晚一帧出字，比拿旧相机投一帧错位置好。
    pub fn visible_dimension_labels(&self) -> impl Iterator<Item = ([f32; 2], &str)> + '_ {
        self.dimension_labels
            .iter()
            .zip(&self.dimension_label_uvs)
            .filter_map(|(label, uv)| uv.map(|uv| (uv, label.text.as_str())))
    }

    /// 加载失败、还没重试成功的网格数。
    pub fn failed_mesh_count(&self) -> usize {
        self.failed_meshes.len()
    }

    /// 重来一遍那些失败的网格。换过网格目录之后由宿主发起。
    ///
    /// 只碰失败的那些：网格文件名是内容哈希，已经加载成功的换个目录取到的还是同一份
    /// 内容，重来一遍只是白花时间。返回这一轮重发了几个。
    pub fn retry_failed_meshes(&mut self) -> usize {
        if self.failed_meshes.is_empty() {
            return 0;
        }
        self.retry_requested = Some(RetryScope::All);
        self.failed_meshes.len()
    }

    /// 仅显式重取指定模型用到的失败文件。其余模型不会触发额外请求。
    pub fn retry_meshes_for(&mut self, models: &HashSet<RefU64>) -> bool {
        let mut found = false;
        for mesh in &self.failed_meshes {
            if models.contains(&mesh.refno) {
                self.retry_paths.insert(mesh.path.clone());
                found = true;
            }
        }
        found || self.retrying_meshes.iter().any(|entry| models.contains(&entry.mesh.refno))
    }

    /// 重来一遍失败的网格里**再试可能就成**的那些：连接断了、服务报错、文件读坏了。
    /// 用户再点一次「显示」时由宿主发起。
    ///
    /// 「没有这个文件」的不在此列：再问还是没有，每点一次显示都去问一遍，只是给日志
    /// 添两行报错。换网格目录、显式重试指定模型或模型重新装载时才会再取。
    pub fn retry_recoverable_meshes(&mut self) {
        // 已经要「全部重来」了就不覆盖：那一个的范围更大。
        if !self.failed_meshes.is_empty() && self.retry_requested.is_none() {
            self.retry_requested = Some(RetryScope::Recoverable);
        }
    }

    /// 取走重试那条线上新发生的事，按先后排好；每件只交付一次。
    pub fn take_mesh_retry_events(&mut self) -> Vec<MeshRetryEvent> {
        std::mem::take(&mut self.mesh_retry_events)
    }

    /// 重发出去的都有了结果（或者连同模型一起被卸掉了）：把这一轮的账交出去。
    fn finish_retry_round(&mut self) {
        let round = std::mem::take(&mut self.retry_round);
        if !round.open {
            return;
        }
        let recovered = round.results.values().filter(|kept| kept.is_none()).count();
        let mut errors: Vec<String> = round.results.into_values().flatten().collect();
        // 账是散列表，不排一下的话同一批失败每次列出来的顺序都不一样。
        errors.sort();
        self.mesh_retry_events
            .push(MeshRetryEvent::Finished { recovered, errors });
    }

    pub fn precise_ready(&self, ids: &[RefU64]) -> bool {
        !ids.is_empty()
            && ids.iter().all(|id| {
                !self.load_tracker.reserved.contains_key(id)
                    && self
                        .render_states
                        .get(id)
                        .is_some_and(|s| s.settled() && s.mesh_failed == 0)
            })
    }

    /// 测量时保持精确模型和完整绘制列表。
    pub fn set_measuring(&mut self, measuring: bool) {
        self.load_tracker.measuring = measuring;
    }

    pub fn scene_counters(&self) -> SceneCounters {
        self.load_tracker.counters
    }

    /// 取消只移除尚未交付的根。已有可见几何继续留在场景中。
    pub fn stop_scene_load(&mut self) -> Vec<RefU64> {
        let mut cancelled = HashSet::new();
        for batch in self.pending_models.drain(..) {
            for item in batch.into_models() {
                cancelled.insert(item.refno.refno());
            }
        }
        cancelled.extend(self.load_tracker.pending_ids());
        cancelled.extend(self.loading_meshes.iter().map(|v| v.refno));
        self.loading_meshes.clear();
        self.load_tracker.reset();
        self.mesh_progress = None;
        self.retry_requested = None;
        self.retry_paths.clear();
        self.render_dirty.retain(|k| !cancelled.contains(k));
        // 只撤掉未完成的精确 RefNo。正式 Unload 还会匹配 owner，会误撤独立完成的成员。
        self.load_tracker.discard.extend(cancelled.iter().copied());
        cancelled.into_iter().collect()
    }

    pub fn has_pending_scene(&self) -> bool {
        !self.pending_models.is_empty()
            || self.mesh_progress.as_ref().is_some_and(|p| !p.finished())
    }

    /// 只交付一次终态。正在创建的记录也计入总数。
    pub fn take_mesh_progress(&mut self) -> Option<MeshLoadProgress> {
        let mut progress = self.mesh_progress.clone();
        if let Some(p) = &mut progress {
            p.total += self.load_tracker.remaining_instances;
            if !self.pending_models.is_empty()
                || !self.load_tracker.reserved.is_empty()
                || self.load_tracker.remaining_instances != 0
                || !self.loading_meshes.is_empty()
            {
                p.settled_at = None;
            }
        }
        if progress.as_ref().is_some_and(MeshLoadProgress::finished) {
            self.mesh_progress = None;
        }
        progress
    }

    /// 取走自上次以来实际渲染状态变过的模型。
    ///
    /// 装载途中的模型不在其中：它的网格还没画出来，这一刻把它算成「已显示」
    /// 就是抢在画面前面说话。它留在待回执里，等 mesh 全部有了结果再交付一次。
    pub fn take_render_states(&mut self) -> Vec<ModelRenderState> {
        if self.render_dirty.is_empty() {
            return Vec::new();
        }
        let Self {
            render_states,
            render_dirty,
            load_tracker,
            ..
        } = self;
        let mut settled = Vec::with_capacity(render_dirty.len());
        render_dirty.retain(|refno| {
            if load_tracker.reserved.contains_key(refno) {return true;}
            let Some(state) = render_states.get(refno) else {
                // 模型已经被整场替换掉了，这一条没有对应的实体，丢掉。
                return false;
            };
            if !state.settled() {
                return true;
            }
            settled.push(state.publish(*refno));
            false
        });
        if !settled.is_empty() {
            self.dimension_obstacles = None;
        }
        settled
    }

    /// 取走自上次以来逐段账变过的 BRAN，每根整份交付（ADR-0033 阶段四）。与 [`Self::take_render_states`]
    /// 同一条纪律：这根的网格还没全有结果就先留着，免得眼睛抢在画面前面说话；整场换掉了的直接丢。
    pub fn take_tube_render_states(&mut self) -> Vec<TubeRenderState> {
        if self.tube_dirty.is_empty() {
            return Vec::new();
        }
        let Self {
            tube_states,
            tube_dirty,
            render_states,
            ..
        } = self;
        let mut out = Vec::new();
        let reserved=&self.load_tracker.reserved;
        tube_dirty.retain(|bran| {
            if reserved.contains_key(bran){return true;}
            let Some(state) = render_states.get(bran) else {
                return false;
            };
            if !state.settled() {
                return true;
            }
            let mut segments: Vec<(TubeSegment, bool)> = tube_states
                .get(bran)
                .map(|segments| {
                    segments
                        .iter()
                        .map(|(segment, visible)| (segment.clone(), *visible))
                        .collect()
                })
                .unwrap_or_default();
            segments.sort_by(|a, b| {
                (a.0.ordinal, &a.0.from, &a.0.to).cmp(&(b.0.ordinal, &b.0.from, &b.0.to))
            });
            out.push(TubeRenderState {
                bran: *bran,
                segments,
            });
            false
        });
        out
    }
}

struct PreparedResize {
    /// 逻辑尺寸；图的物理尺寸 = `size × scale`。
    size: UVec2,
    scale: u32,
    image: Handle<Image>,
    texture: egui::TextureId,
    generation: u64,
}

struct RetiredResize {
    image: Handle<Image>,
    remove_after_rendered_frame: u64,
}

/// 一个模型此刻在三维场景里的**实际**渲染结果。
///
/// 与「下过的指令」相对：`visible` 是实体真的可见，两个 mesh 计数是网格文件
/// 真的加载成功 / 失败了几个。模型树的 eye 照它画，不照指令画。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelRenderState {
    pub refno: RefU64,
    pub visible: bool,
    /// 这个模型一共要加载几个网格文件。
    pub mesh_total: usize,
    pub mesh_loaded: usize,
    pub mesh_failed: usize,
}

/// 一根 BRAN 名下全部带身份直段此刻的实际可见性（ADR-0033 阶段四）：整份交付、宿主整份替换。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TubeRenderState {
    pub bran: RefU64,
    /// 按 (ordinal, from, to) 排好的（直段身份, 可见）。
    pub segments: Vec<(TubeSegment, bool)>,
}

/// 模型的实际渲染结果（视口内部账）。
struct RenderState {
    visible: bool,
    mesh_total: usize,
    /// 当场绑定共享内存网格的数量（无效 TUBI 的屏幕空间虚线带）。它们不走 `AssetServer`，
    /// 内存线段创建时即入账，后续外部文件到达只累加对应的实例。
    mesh_immediate: usize,
    mesh_loaded: usize,
    mesh_failed: usize,
}

impl RenderState {
    /// 每个网格文件都有了结果（成功或失败）。回执只在这之后发。
    fn settled(&self) -> bool {
        self.mesh_loaded + self.mesh_failed >= self.mesh_total
    }

    fn publish(&self, refno: RefU64) -> ModelRenderState {
        ModelRenderState {
            refno,
            visible: self.visible,
            mesh_total: self.mesh_total,
            mesh_loaded: self.mesh_loaded,
            mesh_failed: self.mesh_failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshLoadProgress {
    pub done: usize,
    pub total: usize,
    pub errors: Vec<String>,
    /// 这一批实体生成的时刻——[`load_models`] 把记录变成实体、网格开始取的那一拍。装载计时
    /// （计划 T0）的「首批实体生成」读它；整批有了结果之前每一拍都原样带着，宿主不必自己记。
    pub spawned_at: Option<Instant>,
    /// 网格全部落定（`done == total`）的那一拍；只有终态有。装载计时的「网格全部落定」读它。
    pub settled_at: Option<Instant>,
}

impl MeshLoadProgress {
    pub fn finished(&self) -> bool {
        self.done == self.total && self.settled_at.is_some()
    }
}

/// 重试那条线上的一件事，经 [`View3d::take_mesh_retry_events`] 交给宿主。
///
/// 数的都是网格文件——一个文件被多少个实例共用都只算一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeshRetryEvent {
    /// 刚有了结果的这一批里，有这么多个文件没取到、但再试可能就成：
    /// [`View3d::retry_recoverable_meshes`] 会重发它们。「没有这个文件」的不算在内。
    Retryable { files: usize },
    /// 一轮重试发出去了：重发了这么多个文件。
    Started { files: usize },
    /// 这一轮重发的都有了结果：取回来几个；还是没取到的，每个文件一条 `路径: 原因`。
    Finished {
        recovered: usize,
        errors: Vec<String>,
    },
}

/// 尺寸标注层的一批线段（计划 B3）。
///
/// 坐标是 **PDMS 毫米（契约 `source_mm`）**，与模型几何过同一个装载变换（[`scene_transform`]：
/// 0.01 缩放 + Z-up → Y-up 旋转），宿主不必自己换系、也不许吃契约里的 `source_to_design`
/// ——那是网页设计系的事。契约到线段的翻译（尺寸线 + 延长线 + 箭头、弧按框架采样、虚线
/// 切段）在宿主侧做完，这里只把线画出来；非有限的端点在建网格时丢弃。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DimensionBatch {
    pub lines: Vec<DimensionLine>,
    /// 文字（尺寸数值 / 位号 / 辅助文字）。字不进场景：视口逐帧把锚点投影成纹理 UV
    /// 发布出去（`visible_dimension_labels`，与轴标签同机制），egui 侧在锚点画字。
    pub labels: Vec<DimensionLabel>,
}

/// 尺寸标注层里的一条线段，两端毫米。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DimensionLine {
    pub from: [f32; 3],
    pub to: [f32; 3],
}

/// 尺寸标注层里的一条文字：`anchor` 是文字**中心**（毫米）。
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionLabel {
    pub anchor: [f32; 3],
    pub text: String,
}

struct LoadingMesh {
    /// 这个网格属于哪个模型。逐模型的成功 / 失败计数靠它归堆。
    refno: RefU64,
    path: String,
    handle: Handle<Mesh>,
}

/// 重发之后等结果的一个网格。
struct RetryingMesh {
    mesh: LoadingMesh,
    asked_at: Instant,
    /// 有没有亲眼见过它离开失败态。
    started: bool,
}

/// 重发之后多久，还没见它动过就认账。
///
/// 重发（`AssetServer::load`）当场就把失败态翻成加载中，正常用不到这个时限。留着是
/// 兜底：万一有一个压根没被重发出去，它不该永远挂在重试队列里，让界面上那个红点
/// 永远不落地。
const RETRY_GRACE: Duration = Duration::from_secs(3);

impl RetryingMesh {
    /// 这一刻的失败态算不算数。
    fn settling(&self) -> bool {
        self.started || self.asked_at.elapsed() >= RETRY_GRACE
    }
}

/// 一次重试重来哪些失败的网格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetryScope {
    /// 全部：网格目录换过了，原先没有的文件现在可能有了。
    All,
    /// 只要再试可能就成的：「没有这个文件」以外的那些。
    Recoverable,
}

impl RetryScope {
    /// 停在 `state` 的这个失败网格，这一次要不要重来。
    fn covers(self, state: Option<&LoadState>) -> bool {
        match self {
            Self::All => true,
            Self::Recoverable => !missing_file(state),
        }
    }
}

/// 这个加载状态是不是「没有这个文件」——再问一遍也还是没有的那种失败。
fn missing_file(state: Option<&LoadState>) -> bool {
    use bevy::asset::AssetLoadError;
    use bevy::asset::io::AssetReaderError;
    matches!(
        state,
        Some(LoadState::Failed(error))
            if matches!(
                error.as_ref(),
                AssetLoadError::AssetReaderError(AssetReaderError::NotFound(_))
            )
    )
}

/// 进行中的一轮重试的账。一轮从重发出去起，到重发的都有了结果为止；还没完的时候
/// 又来一次重发，并进同一轮。
#[derive(Default)]
struct RetryRound {
    open: bool,
    /// 每个网格文件在这一轮里的结果：取回来了记 `None`，没取到记 `路径: 原因`。
    /// 按文件记——同一个文件的下一个实例不再记。
    results: HashMap<String, Option<String>>,
}

impl RetryRound {
    /// `path` 重发出去了。这一轮里它已经有过结果的话划掉，以这一次为准。
    fn resent(&mut self, path: &str) {
        self.open = true;
        self.results.remove(path);
    }

    fn recovered(&mut self, path: &str) {
        self.results.entry(path.to_owned()).or_insert(None);
    }

    fn failed(&mut self, path: &str, error: &dyn std::fmt::Display) {
        self.results
            .entry(path.to_owned())
            .or_insert_with(|| Some(format!("{path}: {error}")));
    }
}

enum ModelBatch {
    Continue(VecDeque<ModelRecord>),
    Ranked(Box<scene_priority::Queue>),
    Replace(Vec<ModelRecord>),
    Append {
        models: Vec<ModelRecord>,
        frame_if_empty: bool,
    },
    /// 先卸场景里 `stale` 名下的根，再装 `models`，见 [`View3d::refresh`]。
    Refresh {
        stale: HashSet<RefU64>,
        models: Vec<ModelRecord>,
    },
}

impl ModelBatch {
    fn clears_scene(&self) -> bool {
        matches!(self, Self::Replace(_))
    }

    /// 装这一批之前要从场景里卸掉的根；只有 `Refresh` 有。
    fn take_stale(&mut self) -> HashSet<RefU64> {
        match self {
            Self::Refresh { stale, .. } => std::mem::take(stale),
            Self::Replace(_) | Self::Append { .. } | Self::Continue(_) | Self::Ranked(_) => {
                HashSet::new()
            }
        }
    }

    fn into_models(self) -> Vec<ModelRecord> {
        match self {
            Self::Continue(models) => models.into(),
            Self::Ranked(queue) => queue.into_models(),
            Self::Replace(models) | Self::Append { models, .. } | Self::Refresh { models, .. } => {
                models
            }
        }
    }

    fn retain(&mut self, keep: impl FnMut(&ModelRecord) -> bool) {
        match self {
            Self::Continue(models) => models.retain(keep),
            Self::Ranked(queue) => queue.retain(keep),
            Self::Replace(models) | Self::Append { models, .. } | Self::Refresh { models, .. } => {
                models.retain(keep)
            }
        }
    }
}

// The app has expanded container scopes. Match exact refnos, never their owners.
fn visibility_targets(targets: &[RefU64]) -> impl Fn(RefU64) -> bool + '_ {
    let indexed = (targets.len() > 8).then(|| targets.iter().copied().collect::<HashSet<_>>());
    move |refno| match &indexed {
        Some(set) => set.contains(&refno),
        None => targets.contains(&refno),
    }
}

fn initial_model_visibility(
    desired: &HashMap<RefU64, bool>,
    refno: RefU64,
    _owner: RefU64,
) -> bool {
    // A replay only lists hidden model ids; unlisted members are visible.
    // Their owner's own geometry can independently be hidden.
    desired.get(&refno).copied().unwrap_or(true)
}

#[cfg(test)]
mod exact_visibility_tests {
    use super::*;
    #[test]
    fn replay_hidden_branch_before_spawn_preserves_visible_member() {
        let branch = RefU64(26229);
        let visible_atta = RefU64(26233);
        let mut desired = HashMap::new();
        record_model_visibility(
            &ModelAction::SetVisible {
                refnos: vec![branch],
                visible: false,
            },
            &mut desired,
        );
        assert!(!initial_model_visibility(&desired, branch, branch));
        assert!(initial_model_visibility(&desired, visible_atta, branch));
    }
    #[test]
    fn hiding_branch_geometry_does_not_hide_a_visible_member() {
        let branch = RefU64(26229);
        let visible_atta = RefU64(26233);
        assert!(visibility_targets(&[branch])(branch));
        assert!(!visibility_targets(&[branch])(visible_atta));
        assert!(visibility_targets(&[visible_atta])(visible_atta));
        let group = vec![branch; 32];
        let matches = visibility_targets(&group);
        assert!(matches(branch));
        assert!(!matches(visible_atta));
    }
}

fn record_model_visibility(action: &ModelAction, desired: &mut HashMap<RefU64, bool>) {
    match action {
        ModelAction::SetVisible { refnos, visible } => {
            desired.extend(refnos.iter().copied().map(|refno| (refno, *visible)));
        }
        ModelAction::Unload { refnos } => {
            for refno in refnos {
                desired.remove(refno);
            }
        }
        ModelAction::HideAll => desired.values_mut().for_each(|visible| *visible = false),
        ModelAction::ShowAll => desired.values_mut().for_each(|visible| *visible = true),
        _ => {}
    }
}

/// 把一条刚刚**落到实体上**的可见性写进实际状态账，并给已经装完的模型排回执。
///
/// 还在装网格的模型只更新账不排回执：它的 eye 要等 mesh 有了结果才第一次动，
/// 那一刻交付的就是这里记下的最后一次方向——装载途中反向点击照样以最后一次为准。
fn record_applied_visibility(view: &mut View3d, applied: Vec<RefU64>, visible: bool) {
    for refno in applied {
        record_visibility(view, refno, visible);
    }
}

fn record_visibility(view: &mut View3d, refno: RefU64, visible: bool) {
    let Some(state) = view.render_states.get_mut(&refno) else {
        return;
    };
    state.visible = visible;
    if state.settled() {
        view.render_dirty.insert(refno);
    }
}

/// 直段的逐段实际账（ADR-0033 阶段四）：带身份的直段根 `Visibility` 一变就记一笔，不问是谁改的——
/// 整根的 `SetVisible` / `HideAll` / `ShowAll` / 隔离与逐段的 `SetTubeSegmentsVisible` 记的是同一张账，
/// 刚出生的根（`Added` 也算 `Changed`）同样在这里入账。排在 `apply_commands` 之后。
fn track_tube_segments(
    mut view: ResMut<View3d>,
    changed: Query<(&ModelRoot, &TubeSegmentRoot, &Visibility), Changed<Visibility>>,
) {
    for (root, segment, visibility) in &changed {
        view.tube_states
            .entry(root.refno)
            .or_default()
            .insert(segment.0.clone(), *visibility != Visibility::Hidden);
        view.tube_dirty.insert(root.refno);
    }
}

/// 只有落进空场景的那一批需要自动取景：首个模型进场时相机多半还停在出厂
/// 位置，不取景就是一屏空白。整场替换不再取景——取回工作的约定是回到取回
/// 前的样子，相机也算在内（docs/plans/get-work-clear-and-reload.md 决定 5）。
fn should_frame_batch(batch: &ModelBatch, scene_empty: bool) -> bool {
    scene_empty && !matches!(batch, ModelBatch::Append { frame_if_empty: false, .. })
}

fn srgb(c: egui::Color32) -> Color {
    Color::srgba_u8(c.r(), c.g(), c.b(), c.a())
}

// TODO(诊断): 拾取排查完删除。
fn diag(msg: String) {
    #[cfg(target_arch = "wasm32")]
    web_sys::console::warn_1(&msg.as_str().into());
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{msg}");
}

enum ViewCommand {
    MeasureObjects(u64, Vec<RefU64>, Option<[[f32;2];2]>),
    Camera(CameraGesture),
    Model(ModelAction),
    Pick(plant_ui::vm::PickRequest),
    Preview(Option<RefU64>),
    Anchor(Vec3, f32),
    /// 指针掠过视口：`Some(uv)` 按该位置求命中，`None` 撤掉悬停色。与 `Pick` 分开——
    /// 悬停是连续动作、拾取是一次性语义动作。
    Hover(Option<[f32; 2]>),
    GridColor(Color),
    Snap {
        forward: Vec3,
        up: Vec3,
        fit: bool,
    },
    /// 导航历史回放：相机回到这份位姿（位置 / 姿态 / 转心），0.3s 插值。
    Pose(CameraPose),
    ToggleProjection,
    /// 尺寸标注层整层替换：`Some` 换成这一批，`None` 撤掉（计划 B3）。
    Dimensions(Option<DimensionBatch>),
    /// 三维外观整份换（E3D 外观移植计划）。
    Look(ViewportLook),
}

#[derive(Component)]
struct ViewCamera;

#[derive(Component)]
struct Headlight;

#[derive(Component)]
struct SceneRoot;

/// 尺寸标注层的实体（计划 B3）。与 `SceneRoot` 平级而不挂在它底下：整场换模型
/// （`Replace`）把 `SceneRoot` 连根拔掉时它不跟着消失——清不清层由宿主说
/// （换场景 / 重连时宿主自己下 `clear_dimensions`），视口不替它猜。
#[derive(Component)]
struct DimensionLayer;

/// 尺寸标注线共用的一枚不参与光照的材质。
#[derive(Resource)]
struct DimensionMaterial(Handle<StandardMaterial>);

#[derive(Component, Clone, Copy)]
struct ModelRoot {
    refno: RefU64,
    owner: RefU64,
}

/// 直段根的身份（ADR-0033 阶段四）：与 [`ModelRoot`] 同挂在一条带身份的直段记录的根上，
/// `SetTubeSegmentsVisible` 按它点名；没带身份的老记录不挂。
#[derive(Component, Clone)]
struct TubeSegmentRoot(TubeSegment);

/// 模型网格的身份与颜色键。材质不存在这里：两种外观是两种组件类型，这一刻该挂哪枚由
/// `apply_materials` 按外观 × 配色方案 × 状态在 [`LookMaterials`] 里现挑（E3D 外观移植计划）。
#[derive(Component, Clone)]
struct ModelMesh {
    refno: RefU64,
    owner: RefU64,
    /// 按类型算出的 sRGB 字节（`type_color`，alpha = 半透明）。「按类型」配色与 PBR 外观直接用它，
    /// E3D 出厂配色只留 alpha。存字节而不存材质，换配色方案才不用重新走一遍类型解析。
    colour: [u8; 4],
    /// 无光照线（无效 TUBI 的 `LineList` 兜底）还是实体网格。线在两种外观下都是无光照
    /// `StandardMaterial`，实体在 E3D 外观下换 `SglLookMaterial`。
    line: bool,
    /// 房间壳（[`is_room_shell`]）：类型色不透明，选中 / 悬停时由 `LookMaterials` 压成半透明。
    room_shell: bool,
}

/// 拾取只依赖模型身份，不依赖它使用 StandardMaterial 还是专用虚线材质。
#[derive(Component, Clone)]
struct ModelPickTarget {
    refno: RefU64,
    segment: Option<Arc<TubeSegment>>,
    // 子网格和剖切断面共享同一份类型，树未展开时也能识别命中对象。
    noun: Arc<str>,
}

/// 房间面板共用的一枚半透明材质；换房间只替换目标集合。
#[derive(Resource)]
struct XRayMaterial(Handle<StandardMaterial>);

/// 原点三轴的挂点；网格换级时改它的 scale，轴跟着格距伸缩。
#[derive(Component)]
struct AxesRoot;

#[derive(Resource)]
struct GridMesh(Handle<Mesh>);

/// 网格现状：当前格距、线色，以及「配色变了、同级也要重建」的脏标记。
#[derive(Resource)]
struct GridState {
    level: f32,
    color: Color,
    rebuild: bool,
}

/// 一次进行中的视角跳转。`t` 走 [0,1]，smoothstep 缓动。
struct SnapAnim {
    from_pos: Vec3,
    from_rot: Quat,
    to_pos: Vec3,
    to_rot: Quat,
    t: f32,
}

#[derive(Resource, Default)]
struct OrbitCamera {
    focus: Vec3,
    motion: Option<CameraMotion>,
    /// 进行中的 Snap 动画。任何手势或即时取景立刻打断——人比动画大。
    anim: Option<SnapAnim>,
}

use mesh_opt::MeshLoader;

/// 离屏图的物理尺寸：逻辑尺寸 × 超采样倍数，再夹进设备的纹理边长上限（夹到了那一轴就不再是整数倍，
/// egui 照样拉伸铺满，只是超采样打了折）。
fn physical_size(size: UVec2, scale: u32, max_texture_dim: u32) -> UVec2 {
    (size * scale).min(UVec2::splat(max_texture_dim.max(16)))
}

/// 三维离屏图的格式。Bevy 0.19 起渲染到图像的相机，主纹理就用这张图的格式，后处理合成与选中描边的
/// 管线目标格式要与它一致（`e3d_look::post`、`selection_outline`）。
///
/// 只能是 `Rgba8UnormSrgb`：相机刚换到一张新建的离屏图（改视口大小）的那一帧，这张图在渲染世界里还没准备好，
/// Bevy 查不到它的格式，主纹理就退回 `Rgba8UnormSrgb`（`bevy_render` 的 `extract_cameras`）。图用别的格式的话，
/// 那一帧主纹理与这两条写死目标格式的管线对不上，wgpu 报校验错误，而 Bevy 0.20 遇到校验错误会直接退出程序。
pub(crate) const VIEWPORT_TEXTURE_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;

/// 不带初始数据：渲染目标第一帧就被整张画满。带数据的话 Bevy 会把一整块零字节传上 GPU（超采样时几十 MB）。
fn viewport_image(size: UVec2) -> Image {
    Image {
        texture_descriptor: TextureDescriptor {
            label: Some("plant-ui 3d viewport"),
            size: Extent3d {
                width: size.x,
                height: size.y,
                ..default()
            },
            dimension: TextureDimension::D2,
            format: VIEWPORT_TEXTURE_FORMAT,
            mip_level_count: 1,
            sample_count: 1,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        },
        data: None,
        ..default()
    }
}

/// 写入三维离屏目标的相机标记；`apply_resize` 换目标时按它找。背景不在 Bevy 里画，挂它的只有主相机。
#[derive(Component)]
struct ViewportRenderCamera;

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut egui_textures: ResMut<EguiUserTextures>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    world_axes: Res<WorldAxesEnabled>,
    indirect: Res<IndirectDrawing>,
    adapter: Option<Res<RenderAdapter>>,
    device: Option<Res<RenderDevice>>,
) {
    let look = ViewportLook::default();
    let max_texture_dim = device.as_deref().map_or(DEFAULT_MAX_TEXTURE_DIM, |device| {
        device.limits().max_texture_dimension_2d
    });
    let post_effects_supported = adapter
        .as_deref()
        .is_none_or(|adapter| e3d_look::post::float_targets_supported(adapter));
    if !post_effects_supported {
        diag("[E3D 外观] 这台设备没有半浮点颜色附件（WebGL2 缺 EXT_color_buffer_float），边线 / 伪阴影关闭，材质与背景照常".into());
    }
    let render_scale = render_scale_for(look, post_effects_supported);
    let image = images.add(viewport_image(physical_size(
        INITIAL_SIZE,
        render_scale,
        max_texture_dim,
    )));
    let texture = egui_textures.add_image(EguiTextureHandle::Strong(image.clone()));
    commands.insert_resource(View3d {
        work_area: framing::FULL,
        texture,
        size: INITIAL_SIZE,
        render_scale,
        image_scale: render_scale,
        post_effects_supported,
        max_texture_dim,
        camera_rot: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        camera_pose: CameraPose {
            ortho_height: None,
            position: [0.0; 3],
            rotation: Quat::IDENTITY.to_array(),
            focus: [0.0; 3],
        },
        axis_labels: [None; 3],
        grid_cell_mm: INITIAL_GRID_LEVEL * MM_PER_WORLD,
        image: image.clone(),
        commands: VecDeque::new(),
        pending_models: VecDeque::new(),
        loading_meshes: Vec::new(),
        load_tracker: scene_load::LoadTracker::configured(),
        failed_meshes: Vec::new(),
        retrying_meshes: Vec::new(),
        retry_requested: None,
        retry_paths: HashSet::new(),
        retry_round: RetryRound::default(),
        mesh_retry_events: Vec::new(),
        mesh_progress: None,
        desired_visibility: HashMap::new(),
        render_states: HashMap::new(),
        render_dirty: HashSet::new(),
        tube_states: HashMap::new(),
        tube_dirty: HashSet::new(),
        pending_resize: None,
        interacting_until: None,
        motion_level: 0,
        drag_downgrade: render_gate::parse_default_on_flag(
            std::env::var("PLANT_UI_DRAG_DOWNGRADE").ok().as_deref(),
        ),
        prepared_resize: None,
        retired_resize: VecDeque::new(),
        survey: Default::default(),
        picked: None,
        pick_revision: 0,
        geometry_epoch: 0,
        clip_from_world: Mat4::IDENTITY,
        selected: HashSet::new(),
        primary: None,
        selection_dirty: false,
        hover_dirty: false,
        hovered: None,
        hover_applied: None,
        xray: HashSet::new(),
        clearance_targets: HashMap::new(),
        material_dirty: false,
        bounds: HashMap::new(),
        scene_aabb: None,
        bounds_dirty: false,
        isolate_restore: None,
        room_isolation: None,
        dimension_obstacles: None,
        dimension_labels: Vec::new(),
        dimension_label_uvs: Vec::new(),
        room_clip_ops: VecDeque::new(),
        spaces: Default::default(),
        room_clip_status: None,
        room_frame_bounds: None,
        virtual_hole_ops: VecDeque::new(),
        model_line_ops: VecDeque::new(),
        virtual_hole_receipts: Vec::new(),
        hole_labels: Vec::new(),
        hole_label_uvs: Vec::new(),
        look,
        theme_background: None,
        pixels_per_point: 1.0,
        selection_appearance: plant_ui::settings::SelectionAppearance {
            style: plant_ui::settings::SelectionStyle::Classic,
            ..default()
        },
        stats_enabled: false,
        stats: Default::default(),
        gpu: adapter
            .as_deref()
            .map(|adapter| stats::gpu_info(&adapter.get_info())),
    });
    commands.insert_resource(OrbitCamera::default());
    // E3D 外观的环境立方体贴图：六张内嵌 PNG 解一次，所有 SglLookMaterial 共用。
    // 解不出来不致命——材质退到天地两段灰度兜底，日志说一句。
    let env_cube = match e3d_look::env_cube::build_env_cube_image() {
        Ok(image) => Some(images.add(image)),
        Err(error) => {
            diag(format!(
                "[E3D 外观] 环境贴图不可用，反射退回天地兜底：{error}"
            ));
            None
        }
    };
    commands.insert_resource(SglEnvCube(env_cube));

    // 主相机清成透明：视口底色不在 Bevy 里画——PBR 外观下是绘制层按主题画在这张纹理底下的渐变，
    // E3D 外观下由后处理合成段画进离屏图（见 `View3d::look`）。
    let mut view_camera = commands.spawn((
        Camera3d::default(),
        Camera {
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        RenderTarget::Image(image.into()),
        Transform::from_xyz(8.0, 6.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
        // 不要色调曲线，但要材质着色器里那一段（夹负值、曝光、去色带抖动）：Bevy 0.20 起 `None` 把这一段
        // 也关掉了，与升级前的 `None` 逐像素等价的是 `Linear`。
        Tonemapping::Linear,
        // E3D 外观的后处理开关（阶段二）：总在相机上，`sync_camera_look` 每帧按外观填；
        // prepass 组件与 Msaa 也由它按外观挂 / 摘。
        SglLookPost::off(),
        ViewCamera,
        ViewportRenderCamera,
    ));
    // GPU 间接绘制的逃生口（见 `IndirectDrawing`）：挂了 `NoIndirectDrawing` 这个视图就退到直接绘制。
    let force_direct = cfg!(all(target_arch = "wasm32", feature = "viewport-bench"))
        && scene_hints::enabled("force_direct", false);
    if !indirect.0 || force_direct {
        view_camera.insert(NoIndirectDrawing);
    }
    #[cfg(target_arch = "wasm32")]
    if adapter.as_deref().is_some_and(|gpu| {
        use bevy::render::settings::Backends;
        Backends::from(gpu.get_info().backend) == Backends::BROWSER_WEBGPU
    }) {
        view_camera.insert(pbr_path::WebGpuView);
    }
    // 选中描边的遮罩相机挂成主相机的子实体；它的两张图只跟视口的屏幕分辨率走，与主相机的超采样倍数无关。
    let view_camera = view_camera.id();
    selection_outline::spawn_selection_mask(
        &mut commands,
        &mut images,
        view_camera,
        INITIAL_SIZE,
        max_texture_dim,
        indirect.0,
    );
    // 启动时说一句跑在哪块卡 / 哪条后端上：后端相关的画面问题（如上）排查时第一句就要问这个。
    if let Some(adapter) = adapter.as_deref() {
        let info = adapter.get_info();
        diag(format!(
            "[渲染] 适配器 {} / {:?} / 驱动 {} {}；GPU 间接绘制 {}",
            info.name,
            info.backend,
            info.driver,
            info.driver_info,
            if indirect.0 {
                "开"
            } else {
                "关（PLANT_UI_INDIRECT_DRAW=0）"
            }
        ));
    }
    commands.spawn((
        DirectionalLight {
            illuminance: 1_600.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::XYZ, -0.8, -0.7, 0.0)),
        Headlight,
    ));
    // 环境光：PBR 下背光面若全黑，模型会看着像剪影。给一档柔和环境把暗部提起来，
    // 之前 unlit 时不需要它，这次开 PBR 才补上。
    commands.insert_resource(GlobalAmbientLight {
        color: Color::WHITE,
        brightness: 220.0,
        affects_lightmapped_meshes: false,
    });
    commands.insert_resource(XRayMaterial(materials.add(xray_material())));
    commands.insert_resource(DimensionMaterial(
        materials.add(fallback_line_material(DIMENSION_COLOR)),
    ));

    // 地面网格（PDMS Z=0，过装载旋转即世界 y=0 面）与原点三色轴。
    let grid_mesh = meshes.add(build_grid_mesh(INITIAL_GRID_LEVEL, DEFAULT_GRID));
    commands.insert_resource(GridMesh(grid_mesh.clone()));
    commands.insert_resource(GridState {
        level: INITIAL_GRID_LEVEL,
        color: DEFAULT_GRID,
        rebuild: false,
    });
    commands.spawn((
        Mesh3d(grid_mesh),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::WHITE,
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            ..default()
        })),
        Transform::IDENTITY,
    ));
    // 世界原点可能离当前模型很远；拟合模型时原点轴会落到相机近裁剪面附近，
    // 被透视放大成贯穿视口的红/蓝色条带。视角方向已有 ViewCube 表达，所以
    // 默认不创建轴 mesh；现场诊断时仍可通过环境变量显式开启。
    if world_axes.0 {
        // 杆径不跟着臂长等比走：臂长收到一格后按比例算出来的杆会细进亚像素，
        // 这里单独定在屏幕上约 3px 的粗细上。
        let rod_mesh = meshes.add(Cylinder::new(0.015, AXIS_CELLS));
        let tip_mesh = meshes.add(Cone {
            radius: 0.05,
            height: AXIS_TIP_HEIGHT,
        });
        // 把「+Y 朝向」的圆柱掰到各轴的世界方向上：X 红、Y(PDMS) 绿即 -Z、Z(PDMS) 蓝即 +Y。
        let axis_rotations = [
            Quat::from_rotation_z(-FRAC_PI_2),
            Quat::from_rotation_x(-FRAC_PI_2),
            Quat::IDENTITY,
        ];
        commands
            .spawn((Transform::IDENTITY, Visibility::Visible, AxesRoot))
            .with_children(|root| {
                for (axis, rotation) in axis_rotations.into_iter().enumerate() {
                    let material = materials.add(StandardMaterial {
                        base_color: AXIS_COLORS[axis],
                        unlit: true,
                        ..default()
                    });
                    root.spawn((Transform::from_rotation(rotation), Visibility::Visible))
                        .with_children(|arm| {
                            arm.spawn((
                                Mesh3d(rod_mesh.clone()),
                                MeshMaterial3d(material.clone()),
                                Transform::from_xyz(0.0, AXIS_CELLS / 2.0, 0.0),
                            ));
                            arm.spawn((
                                Mesh3d(tip_mesh.clone()),
                                MeshMaterial3d(material),
                                Transform::from_xyz(0.0, AXIS_CELLS + AXIS_TIP_HEIGHT / 2.0, 0.0),
                            ));
                        });
                }
            });
    }
}

/// 地面网格线网：LineList，每条线两段、线心实两端透——一份顶点色同时管
/// 主次线分级与「随距离淡出」，不烧任何着色器。
fn build_grid_mesh(cell: f32, color: Color) -> Mesh {
    let base = color.to_linear().to_f32_array();
    let extent = GRID_HALF_LINES as f32 * cell;
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut colors: Vec<[f32; 4]> = Vec::new();
    let mut push_line = |a: Vec3, mid: Vec3, b: Vec3, alpha: f32| {
        let solid = [base[0], base[1], base[2], alpha];
        let clear = [base[0], base[1], base[2], 0.0];
        positions.extend([a, mid, mid, b].map(|v| v.to_array()));
        colors.extend([clear, solid, solid, clear]);
    };
    for k in -GRID_HALF_LINES..=GRID_HALF_LINES {
        let off = k as f32 * cell;
        let alpha = if k % GRID_MAJOR_EVERY == 0 {
            GRID_MAJOR_ALPHA
        } else {
            GRID_MINOR_ALPHA
        };
        push_line(
            Vec3::new(-extent, 0.0, off),
            Vec3::new(0.0, 0.0, off),
            Vec3::new(extent, 0.0, off),
            alpha,
        );
        push_line(
            Vec3::new(off, 0.0, -extent),
            Vec3::new(off, 0.0, 0.0),
            Vec3::new(off, 0.0, extent),
            alpha,
        );
    }
    let mut mesh = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh
}

/// 相机离焦点多远，格距取多少**真实长度**（毫米）。
///
/// 换档判断全在毫米上做。在世界单位上取 10 的整幂得出的是「一格 100 mm」
/// 这种没人报得出口的数，而界面上又没有地方说明一格多长；落到
/// 1/2/5×10ⁿ 这套工程与地图通用的档位上，每一档都是能直接念出来的长度，
/// 相邻档之间也只差 2～2.5 倍，不像纯 10 次幂那样一跳就是十倍。
fn grid_cell_mm(dist: f32) -> f32 {
    // 先夹再落档：夹的是真实长度，且两端本身就在档位上，落档不会再推出界。
    // 夹在前面还顺带挡掉 `dist = 0` 时的退化对数。
    let wanted =
        ((dist.max(0.0) / GRID_CELLS_ACROSS) * MM_PER_WORLD).clamp(GRID_MIN_MM, GRID_MAX_MM);
    snap_grid_step(wanted)
}

/// 同上，换算成网格与三轴直接使用的世界单位。
fn grid_level(dist: f32) -> f32 {
    grid_cell_mm(dist) * MODEL_SCALE
}

/// 把一个真实长度落到最近的 1/2/5×10ⁿ 档。
///
/// 档位边界取相邻两档的**几何**中点：拉远与拉近的换档时机因此对称。用算术
/// 中点的话同一个格距在放大时和缩小时会在不同的距离上跳档，来回滚一次滚轮
/// 就能看出网格在同一位置上闪。
fn snap_grid_step(mm: f32) -> f32 {
    let decade = 10f32.powi(mm.max(f32::MIN_POSITIVE).log10().floor() as i32);
    match mm / decade {
        mantissa if mantissa < std::f32::consts::SQRT_2 => decade,
        // √10 与 √50：1↔2、2↔5、5↔10 三处交界。
        mantissa if mantissa < 3.162_277_7 => decade * 2.0,
        mantissa if mantissa < 7.071_068 => decade * 5.0,
        _ => decade * 10.0,
    }
}

fn headlight_aim(camera: &Transform) -> Option<Vec3> {
    (*camera.forward() + *camera.right() * HEADLIGHT_SIDE - Vec3::Y * HEADLIGHT_LIFT)
        .try_normalize()
}

fn aim_headlight(
    camera: Query<&Transform, (With<ViewCamera>, Without<Headlight>)>,
    mut lights: Query<&mut Transform, With<Headlight>>,
) {
    let Ok(camera) = camera.single() else {
        return;
    };
    let Some(aim) = headlight_aim(camera) else {
        return;
    };
    for mut light in &mut lights {
        let mut aimed = *light;
        aimed.look_to(aim, Vec3::Y);
        // 相机不动时朝向不变，不写就不触发变更检测；空闲停画靠它判断场景静止。
        light.set_if_neq(aimed);
    }
}

/// 把相机姿态与轴端标签位置发布给绘制层。ViewCube 与轴标签都长在 egui 里，
/// 它们要的「相机现在朝哪」只有这一侧有真值。
fn publish_camera(
    mut view: ResMut<View3d>,
    grid: Res<GridState>,
    world_axes: Res<WorldAxesEnabled>,
    orbit: Res<OrbitCamera>,
    camera: Query<(&Camera, &GlobalTransform), With<ViewCamera>>,
) {
    let Ok((camera, transform)) = camera.single() else {
        return;
    };
    let rotation = transform.rotation();
    let m = Mat3::from_quat(rotation);
    view.camera_rot = [
        m.x_axis.to_array(),
        m.y_axis.to_array(),
        m.z_axis.to_array(),
    ];
    // 导航历史抄走的就是这一份：位置与姿态取自全局变换、转心取自轨道相机——
    // 三者同一拍，回放时才不会「位置对了、第一下旋转绕错心」。
    let clip = camera.clip_from_view() * transform.to_matrix().inverse();
    if view.clip_from_world != clip {
        view.pick_revision = view.pick_revision.wrapping_add(1);
        view.clip_from_world = clip;
    }
    view.camera_pose = CameraPose {
        ortho_height: (camera.clip_from_view().w_axis.w == 1.)
            .then(|| 2. / camera.clip_from_view().y_axis.y.abs()),
        position: transform.translation().to_array(),
        rotation: rotation.to_array(),
        focus: orbit.focus.to_array(),
    };
    view.grid_cell_mm = grid.level * MM_PER_WORLD;
    // 尺寸标注文字的锚点：毫米 → 世界 → 纹理 UV，与轴标签同一条投影（计划 B3）。
    view.dimension_label_uvs = project_dimension_labels(&view.dimension_labels, |world| {
        camera
            .world_to_ndc(transform, world)
            .and_then(ndc_to_texture_uv)
    });
    // 虚拟孔洞选中行的标签：同一套投影（ADR-0031 阶段二）。
    view.hole_label_uvs = project_dimension_labels(&view.hole_labels, |world| {
        camera
            .world_to_ndc(transform, world)
            .and_then(ndc_to_texture_uv)
    });
    if !world_axes.0 {
        view.axis_labels = [None; 3];
        return;
    }
    // 标签落在箭尖再往外一个箭头高的位置，跟轴端留出一点空隙。
    let tip = (AXIS_CELLS + AXIS_TIP_HEIGHT * 2.0) * grid.level;
    for (axis, dir) in AXIS_DIRS.into_iter().enumerate() {
        view.axis_labels[axis] = camera
            .world_to_ndc(transform, dir * tip)
            .and_then(ndc_to_texture_uv);
    }
}

/// E3D 边线、伪阴影或选中遮挡判断需要法线纹理时挂 NormalPrepass。
/// 线性深度与选中标记共用它，无需额外的深度拷贝。WebGL2 不支持读多重采样纹理，E3D 两端均关闭 MSAA。
/// 并按设置与本帧场景深度范围填 `SglLookPost`（宿主插的 [`SglLookDebugView`] 也在这里带进去）；PBR 外观摘掉 prepass、
/// MSAA 回 4×、后处理关（不提取，节点不跑）。跑在变换传播之后，深度范围用的是本帧真正渲染的相机位姿。
fn sync_camera_look(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    debug_view: Res<SglLookDebugView>,
    mut cameras: Query<
        (
            Entity,
            &GlobalTransform,
            &Projection,
            &mut Msaa,
            &mut SglLookPost,
            Has<NormalPrepass>,
            Has<Fxaa>,
            Option<&selection_outline::SelectionOutline>,
        ),
        With<ViewCamera>,
    >,
) {
    let look = view.look;
    // 边线 / 伪阴影这条链只在 E3D 外观且设备有半浮点颜色附件时才挂；不支持的设备上 E3D 外观 = 材质 + 背景，
    // prepass / 后处理 / 超采样都不起，MSAA 照旧。
    let e3d = look.mode == LookMode::E3d && view.post_effects_supported;
    // FXAA 是 E3D 3.1 新增的可选后处理，与超采样互斥；PBR 外观维持今天的 MSAA 4×，不挂它。
    let fxaa = e3d && look.aa == AntiAlias::Fxaa;
    // 合成按相机此刻真正画着的那张图的倍数做块平均，不按目标值：切倍数那一两帧两者不等。
    let scale = view.rendering_scale();
    // 只在缓存过期时才可变借用：`ResMut` 一写就标脏，平时只读不碰。
    let scene_aabb = if view.bounds_dirty {
        view.scene_aabb()
    } else {
        view.scene_aabb
    };
    for (entity, transform, projection, mut msaa, mut post, has_prepass, has_fxaa, outline) in
        &mut cameras
    {
        let prepass = e3d
            && (!look.effects_off()
                || outline.is_some_and(selection_outline::SelectionOutline::needs_prepass));
        if prepass != has_prepass {
            if prepass {
                commands.entity(entity).insert(NormalPrepass);
            } else {
                commands.entity(entity).remove::<NormalPrepass>();
            }
        }
        if fxaa != has_fxaa {
            if fxaa {
                commands.entity(entity).insert(Fxaa::default());
            } else {
                commands.entity(entity).remove::<Fxaa>();
            }
        }
        let wanted_msaa = if e3d { Msaa::Off } else { Msaa::Sample4 };
        if *msaa != wanted_msaa {
            *msaa = wanted_msaa;
        }
        let wanted = if e3d {
            // E3D 3.1 每帧按场景深度范围算模糊锐度；算不出（空场景）沿用上一帧。
            let sharpness = scene_aabb
                .and_then(|(min, max)| scene_depth_range(min, max, transform, projection))
                .and_then(blur_sharpness_for_depth_range)
                .unwrap_or(post.ao2.w);
            // AO / 模糊按 1/倍数 分辨率跑：超采样时正好是屏幕分辨率（E3D 的 halfRes 关）。
            // 拖动期间暂停伪阴影（HBAO + 两遍模糊是后处理的大头）；边线照画，prepass 不摘，免得管线重编。
            SglLookPost::new(look.hlr, look.ao && !view.interacting(), sharpness, scale)
                .with_motion(view.motion_level, *debug_view)
                .with_background(
                    view.theme_background
                        .unwrap_or_else(|| e3d_look::presets::e3d_background(look.gradient)),
                )
                .with_debug(*debug_view)
        } else {
            SglLookPost::off()
        };
        if *post != wanted {
            *post = wanted;
        }
    }
}

/// 离屏图的超采样倍数：E3D 外观 + 「2×2 超采样」= 2，其余（PBR 外观 / FXAA / 关）= 1。SSAA 只服务 E3D 外观，
/// PBR 外观维持今天的 MSAA 4×；设备跑不了后处理时 E3D 外观也留着 MSAA，不超采样。
fn render_scale_for(look: ViewportLook, post_effects_supported: bool) -> u32 {
    match (look.mode, look.aa) {
        (LookMode::E3d, AntiAlias::Ssaa2x2) if post_effects_supported => 2,
        _ => 1,
    }
}

/// 交互期间（拖动降画质）倍数压到 1，其余照外观走 [`render_scale_for`]。
fn effective_render_scale(
    look: ViewportLook,
    post_effects_supported: bool,
    interacting: bool,
) -> u32 {
    if interacting {
        1
    } else {
        render_scale_for(look, post_effects_supported)
    }
}

/// 拖动降画质的收尾：按住不放（`orbit.motion` 还在）一直续期，否则过了保持期就清掉；再把倍数按此刻状态写回。
/// 恢复全画质时倍数变了，闸门按 `image_scale != render_scale` 算忙，会醒来补一帧完整画质再停。
fn update_interaction_quality(
    mut view: ResMut<View3d>,
    mut orbit: ResMut<OrbitCamera>,
    adaptive: Option<Res<motion_quality::Quality>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    if adaptive.is_some() {
        if windows.single().is_ok_and(|window| !window.focused) {
            view.interacting_until = None;
            orbit.motion = None;
        } else if view.drag_downgrade && orbit.anim.is_some() {
            view.interacting_until = Some(Instant::now() + INTERACTION_QUALITY_HOLD);
        }
    }
    if let Some(until) = view.interacting_until {
        let now = Instant::now();
        if adaptive.is_none() && orbit.motion.is_some() {
            view.interacting_until = Some(now + INTERACTION_QUALITY_HOLD);
        } else if now >= until {
            view.interacting_until = None;
        }
    }
    let wanted = effective_render_scale(view.look, view.post_effects_supported, view.interacting());
    if view.render_scale != wanted {
        view.render_scale = wanted;
    }
}

/// 包围盒的并集；空表为 `None`。
fn union_of_bounds(bounds: &HashMap<RefU64, (Vec3, Vec3)>) -> Option<(Vec3, Vec3)> {
    bounds
        .values()
        .copied()
        .reduce(|(min_a, max_a), (min_b, max_b)| (min_a.min(min_b), max_a.max(max_b)))
}

/// 场景并集盒（[`View3d::scene_aabb`]）在相机眼空间的线性深度范围（世界单位）。
fn scene_depth_range(
    min: Vec3,
    max: Vec3,
    camera: &GlobalTransform,
    projection: &Projection,
) -> Option<f32> {
    if !min.is_finite() || !max.is_finite() {
        return None;
    }
    let near = match projection {
        Projection::Perspective(perspective) => perspective.near,
        Projection::Orthographic(orthographic) => orthographic.near,
        _ => 0.0,
    };
    eye_depth_range(min, max, &camera.to_matrix().inverse(), near)
}

/// NDC → 渲染纹理上的归一化 UV（左上原点）；在相机身后或裁剪范围外回 None。
fn ndc_to_texture_uv(ndc: Vec3) -> Option<[f32; 2]> {
    (ndc.z > 0.0 && ndc.z < 1.0).then(|| [ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5])
}

/// 把每条尺寸标注文字的毫米锚点过装载变换，再交给 `project`（相机的世界点 → 纹理 UV）；
/// 锚点非有限直接 None。与 `dimension_labels` 同长同序，egui 侧按下标对回文字。
fn project_dimension_labels(
    labels: &[DimensionLabel],
    mut project: impl FnMut(Vec3) -> Option<[f32; 2]>,
) -> Vec<Option<[f32; 2]>> {
    let scene = scene_transform().to_matrix();
    labels
        .iter()
        .map(|label| {
            let anchor = Vec3::from_array(label.anchor);
            anchor
                .is_finite()
                .then(|| project(scene.transform_point3(anchor)))
                .flatten()
        })
        .collect()
}

/// 模型记录给出的是叶子类型（如 PCLA、HROD），其中有些不在 PdmsGenericType 里。
/// 与网页端 E3D 专业色共用 PDMS 色值。状态色和房间透明度由 LookMaterials 处理。
fn type_color(generic: &str) -> Color {
    let noun = generic.trim();
    // 规范记录已经大写，直接匹配，避免每个实例都分配字符串。
    let uppercase = noun
        .bytes()
        .any(|b| b.is_ascii_lowercase())
        .then(|| noun.to_ascii_uppercase());
    let noun = uppercase.as_deref().unwrap_or(noun);
    match noun {
        "PIPE" | "BRAN" | "TUBI" | "ELBO" | "BEND" | "TEE" | "CROS" | "REDU" | "CAP" | "COUP"
        | "OLET" | "WELD" | "PCOM" | "FTUB" | "CTRAY" | "TRAY" => Color::srgb_u8(0, 188, 0),
        "SCTN" | "GENSEC" | "SUPPO" | "SUPP" => Color::srgb_u8(188, 141, 125),
        "HROD" | "HELE" => Color::srgb_u8(0, 62, 255),
        "PCLA" => Color::srgb_u8(188, 0, 188),
        "PANE" | "PANEL" => Color::srgb_u8(170, 211, 255),
        "HANG" | "PFIT" => Color::srgb_u8(255, 126, 0),
        "STRU" => Color::srgb_u8(25, 184, 241),
        "EQUI" => Color::srgb_u8(255, 190, 0),
        "CE" => Color::srgba_u8(44, 84, 220, 200),
        "WALL" | "STWALL" | "GWALL" => Color::srgb_u8(150, 150, 150),
        _ => Color::srgb_u8(213, 191, 169),
    }
}

/// 房间壳：房间与它的面板（`ROOM` / `PANE`）。在册房间的面板就是 PANE，一块往往就是整间房的体积。
fn is_room_shell(generic: &str) -> bool {
    matches!(
        PdmsGenericType::from_str(generic).unwrap_or(PdmsGenericType::UNKOWN),
        PdmsGenericType::ROOM | PdmsGenericType::PANE
    )
}

/// 一个类型的 PBR 材质。双面 + 关背面剔除保留原壳
/// 「管壁两面都画」的行为——PDMS 网格法线不保证朝外，剔一面会漏。
fn model_material(color: Color) -> StandardMaterial {
    StandardMaterial {
        base_color: color,
        alpha_mode: if color.alpha() < 1.0 {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        metallic: MODEL_METALLIC,
        perceptual_roughness: MODEL_ROUGHNESS,
        double_sided: true,
        cull_mode: None,
        ..default()
    }
}

fn fallback_line_material(color: Color) -> StandardMaterial {
    StandardMaterial {
        unlit: true,
        ..model_material(color)
    }
}

/// 模型数据（PDMS 毫米、Z-up）到世界（Y-up、1 单位 = 100 mm）的装载变换。`SceneRoot`、
/// 包围盒换算与尺寸标注层三处用的必须是同一个——它们画的是同一个世界。
fn scene_transform() -> Transform {
    Transform::from_scale(Vec3::splat(MODEL_SCALE))
        * Transform::from_rotation(Quat::from_rotation_x(-FRAC_PI_2))
}

/// 尺寸标注层的 `LineList` 网格：一批线段合进一个 mesh（计划 R2：大 BRAN 数百图元，
/// 逐线段一个实体既费也断批）。端点非有限的线段丢掉；一条都不剩就不建。
fn dimension_line_mesh(batch: &DimensionBatch) -> Option<Mesh> {
    let positions: Vec<[f32; 3]> = batch
        .lines
        .iter()
        .filter(|line| {
            Vec3::from_array(line.from).is_finite() && Vec3::from_array(line.to).is_finite()
        })
        .flat_map(|line| [line.from, line.to])
        .collect();
    if positions.is_empty() {
        return None;
    }
    let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
    let mut mesh = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    Some(mesh)
}

/// 在局部 `+Z` 的 `[0, 1]` 范围内生成真实长度虚线。两端都落在线段端点，实例原点
/// 仍是连接起点；短于一个节距的错误管段退化为一条完整诊断线，不会彻底消失。
fn invalid_tubi_fallback_line_mesh(axis_length_mm: f32) -> Mesh {
    let length_mm = axis_length_mm.abs();
    let mut positions = Vec::new();
    if !length_mm.is_finite() || length_mm <= INVALID_TUBI_DASH_MM + INVALID_TUBI_GAP_MM {
        positions.extend([[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
    } else {
        let dash_count = ((length_mm + INVALID_TUBI_GAP_MM)
            / (INVALID_TUBI_DASH_MM + INVALID_TUBI_GAP_MM))
            .ceil()
            .max(2.0) as usize;
        let dash_mm =
            (length_mm - INVALID_TUBI_GAP_MM * (dash_count - 1) as f32) / dash_count as f32;
        for index in 0..dash_count {
            let start_mm = index as f32 * (dash_mm + INVALID_TUBI_GAP_MM);
            let end_mm = start_mm + dash_mm;
            positions.extend([
                [0.0, 0.0, start_mm / length_mm],
                [0.0, 0.0, end_mm / length_mm],
            ]);
        }
    }
    let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
    let mut mesh = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh
}

fn xray_material() -> StandardMaterial {
    StandardMaterial {
        base_color: XRAY_COLOR,
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        double_sided: true,
        cull_mode: None,
        ..default()
    }
}

/// 一块网格此刻的显示状态。E3D 外观下六态六色（常态 / 悬停预选橙 / highlight 白 / CE 黄 / X-Ray 蓝 /
/// X-Ray 叠选中黄），PBR 外观四色：常态类型色、悬停预选橙（实体另带一点自发光）、CE 与 Highlight 同一个
/// 选中色、X-Ray 两态同一枚半透明蓝（都由 `LookMaterials` 裁决）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MaterialState {
    Base,
    /// 鼠标掠过、还没选中（E3D 的 active）。只落在未选中件上——选中件不被悬停色覆盖。
    Hover,
    /// 选中但不是主选中。
    Highlight,
    /// 主选中（E3D 的 CE）。
    Ce,
    XRay,
    /// X-Ray 命中且同时在选中集里：穿透保留，颜色换成 CE 黄、alpha 抬到 160（房间壳是 96，与它不开
    /// X-Ray 时的选中同一档）——否则房间视图里点中什么都只是那片淡蓝，「点了谁」看不出来。
    XraySelected,
}

impl MaterialState {
    /// 这个状态描不描边：选中的都描（含 X-Ray 叠选中），悬停与常态不描——描边留给「选了谁」。
    fn outlined(self) -> bool {
        matches!(self, Self::Ce | Self::Highlight | Self::XraySelected)
    }
}

/// 普通实体与无效 TUBI 共用的唯一状态裁决：X-Ray > CE > Highlight > Hover > Base，且 refno / owner
/// 任一命中都生效。X-Ray 命中时再看它是不是选中：是就升成 `XraySelected`（穿透 + 黄），
/// 不是才是纯 X-Ray 蓝。悬停只给未选中件——「选中件不被悬停色覆盖」与 plant3d-web 的
/// `SelectionManager` 同口径。
fn material_state(
    selected: &HashSet<RefU64>,
    primary: Option<RefU64>,
    xray: &HashSet<RefU64>,
    hovered: Option<RefU64>,
    refno: RefU64,
    owner: RefU64,
) -> MaterialState {
    let selected_hit = selected.contains(&refno) || selected.contains(&owner);
    if xray.contains(&refno) || xray.contains(&owner) {
        if selected_hit {
            MaterialState::XraySelected
        } else {
            MaterialState::XRay
        }
    } else if primary == Some(refno) || primary == Some(owner) {
        MaterialState::Ce
    } else if selected_hit {
        MaterialState::Highlight
    } else if hovered.is_some_and(|hovered| hovered == refno || hovered == owner) {
        MaterialState::Hover
    } else {
        MaterialState::Base
    }
}

fn forget_model_state(view: &mut View3d, removed: &HashSet<RefU64>) {
    view.desired_visibility
        .retain(|refno, _| !removed.contains(refno));
    view.render_states
        .retain(|refno, _| !removed.contains(refno));
    view.render_dirty.retain(|refno| !removed.contains(refno));
    view.tube_states.retain(|refno, _| !removed.contains(refno));
    view.tube_dirty.retain(|refno| !removed.contains(refno));
    view.remove_bounds(removed);
    let cancelled = view.load_tracker.forget(removed)
        + view
            .loading_meshes
            .iter()
            .filter(|job| removed.contains(&job.refno))
            .count();
    if let Some(p) = &mut view.mesh_progress {
        p.total = p.total.saturating_sub(cancelled).max(p.done);
    }
    view.loading_meshes
        .retain(|mesh| !removed.contains(&mesh.refno));
    view.failed_meshes
        .retain(|mesh| !removed.contains(&mesh.refno));
    view.retrying_meshes
        .retain(|mesh| !removed.contains(&mesh.mesh.refno));
    view.selected.retain(|refno| !removed.contains(refno));
    if view.primary.is_some_and(|refno| removed.contains(&refno)) {
        view.primary = None;
    }
    view.xray.retain(|refno| !removed.contains(refno));
    // 悬停账：被卸掉的那个如果正是悬停目标，账要忘。留着的话，同 refno 的模型重新装回来时
    // 会立刻被涂成 active orange，而鼠标根本不在那儿——状态泄漏，不是缓存。
    // `hover_applied` 一起清：它指向的实体已经没了，留着只会让下一轮增量刷去重挑一个死 refno。
    // 只清 `hover_applied` 不翻脏标是安全的——那个实体已经 despawn，没有材质要刷。
    if view.hovered.is_some_and(|refno| removed.contains(&refno)) {
        view.hovered = None;
        view.hover_applied = None;
    } else if view
        .hover_applied
        .is_some_and(|refno| removed.contains(&refno))
    {
        view.hover_applied = None;
    }
    if let Some(snapshot) = &mut view.isolate_restore {
        snapshot.retain(|(refno, _), _| !removed.contains(refno));
    }
    view.selection_dirty = true;
    view.material_dirty = true;
}

#[allow(clippy::too_many_arguments)]
fn load_models(
    mut commands: Commands,
    options: Option<Res<mesh_opt::Options>>,
    mut view: ResMut<View3d>,
    mut orbit: ResMut<OrbitCamera>,
    mut camera: Query<(&mut Transform, &mut Projection), With<ViewCamera>>,
    roots: Query<Entity, With<SceneRoot>>,
    scene_models: Query<(Entity, &ModelRoot)>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    lod: Option<Res<mesh_lod::DisplayMeshes>>,
    clip: Option<Res<room_clip::RoomClip>>,
    holes: Option<Res<virtual_hole::HolePreview>>,
) {
    if !view.load_tracker.discard.is_empty() {
        let discarded = std::mem::take(&mut view.load_tracker.discard);
        for (entity, root) in &scene_models {
            if discarded.contains(&root.refno) {
                commands.entity(entity).try_despawn();
            }
        }
        forget_model_state(&mut view, &discarded);
        view.pick_revision = view.pick_revision.wrapping_add(1);
    }
    let tracker = &mut view.load_tracker;
    // 文件估算可能偏小。渲染队列按解码后的实际顶点和索引字节另设背压。
    if tracker.pending_bytes >= 64 * 1024 * 1024 || tracker.counters.upload_backlog >= 32*1024*1024 {
        tracker.throttled = true;
    }
    if tracker.pending_bytes <= 32 * 1024 * 1024 && tracker.counters.upload_backlog <= 16*1024*1024 {
        tracker.throttled = false;
    }
    if tracker.scheduling
        && tracker.throttled
        && matches!(
            view.pending_models.front(),
            Some(ModelBatch::Continue(_) | ModelBatch::Ranked(_) | ModelBatch::Append { .. })
        )
    {
        return;
    }
    let Some(mut batch) = view.pending_models.pop_front() else {
        return;
    };
    view.pick_revision = view.pick_revision.wrapping_add(1);
    view.geometry_epoch = view.geometry_epoch.wrapping_add(1);
    let replace = batch.clears_scene();
    let stale = batch.take_stale();
    if !stale.is_empty() {
        let mut removed = HashSet::new();
        for (entity, root) in &scene_models {
            if stale.contains(&root.refno) || stale.contains(&root.owner) {
                removed.insert(root.refno);
                commands.entity(entity).despawn();
            }
        }
        removed.extend(stale);
        forget_model_state(&mut view, &removed);
    }
    let continuation = matches!(batch, ModelBatch::Continue(_) | ModelBatch::Ranked(_));
    let mut ranked = None;
    let frame = !continuation && should_frame_batch(&batch, roots.is_empty());
    let mut models: VecDeque<_> = match batch {
        ModelBatch::Continue(q) => q,
        ModelBatch::Ranked(q) => {
            ranked = Some(q);
            VecDeque::new()
        }
        other => other.into_models().into(),
    };
    let slice_start = Instant::now();
    if replace {
        view.clear_bounds();
        view.loading_meshes.clear();
        view.load_tracker.replace_scene();
        view.failed_meshes.clear();
        view.retrying_meshes.clear();
        view.retry_paths.clear();
        view.mesh_progress = None;
        view.render_states.clear();
        view.render_dirty.clear();
        view.isolate_restore = None;
        view.tube_states.clear();
        view.tube_dirty.clear();
    }
    if !continuation {
        // Reserve all record identities before exposing partial slices. A BRAN can
        // contain many coincident straight segments with the same RefNo.
        for model in &models {
            *view
                .load_tracker
                .reserved
                .entry(model.refno.refno())
                .or_default() += 1;
        }
        view.load_tracker.remaining_instances += models
            .iter()
            .map(|r| r.insts.iter().filter(|i| !i.is_invalid_tubi).count())
            .sum::<usize>();
    }
    let use_priority = view.load_tracker.priority;
    if !continuation && !use_priority && view.load_tracker.spatial {
        scene_load::prioritize(models.make_contiguous(), &view);
    }
    let scene_transform = scene_transform();
    let mut lens = scene_priority::Lens::from_view(&view);
    let mut hints = Vec::new();
    if !continuation {
        if use_priority {
            hints.reserve(models.len());
        }
        for model in &models {
            let aabb = &model.world_aabb;
            let bounds = scene_bounds_from_mm(
                [aabb.mins.x, aabb.mins.y, aabb.mins.z],
                [aabb.maxs.x, aabb.maxs.y, aabb.maxs.z],
            );
            if use_priority {
                hints.push(scene_priority::Hint::new(
                    model.refno.refno(),
                    model.owner.refno(),
                    &model.generic,
                    bounds,
                ));
            }
            if let Some((min, max)) = bounds {
                view.extend_model_bounds(model.refno.refno(), min, max);
                view.extend_model_bounds(model.owner.refno(), min, max);
            }
        }
    }
    let track_occluders = options
        .as_deref()
        .is_some_and(|o| o.occlusion == occlusion::Mode::Auto && o.timestamps);
    if frame
        && let Some((all_min, all_max)) = view.scene_aabb()
        && all_min.is_finite()
        && all_max.is_finite()
        && let Ok((mut camera, mut projection)) = camera.single_mut()
    {
        frame_initial_scene_bounds(all_min, all_max, &mut orbit, &mut camera, &mut projection);
        view.fit_region(
            &mut orbit.focus,
            &mut camera,
            &mut projection,
            (all_max - all_min).length().max(0.1) * 0.5,
        );
        if use_priority {
            lens = scene_priority::Lens::framed(&view, &camera, &projection);
        }
    }
    if view
        .mesh_progress
        .as_ref()
        .is_none_or(MeshLoadProgress::finished)
    {
        view.load_tracker.issued_records = 0;
        view.load_tracker.counters.first_major_rank = None;
        view.load_tracker.counters.first_major_ready = None;
        view.load_tracker.major_assets.clear();
    }
    let mut slice_hints = Vec::new();
    let batch_limit = view.load_tracker.allowance(view.interacting());
    let models = if use_priority || ranked.is_some() {
        let mut queue =
            ranked.unwrap_or_else(|| Box::new(scene_priority::Queue::new(models, hints)));
        let (slice, sample) = queue.take(&view, lens, batch_limit);
        view.load_tracker.applied_priority(&sample);
        slice_hints = sample.hints;
        if !queue.is_empty() {
            view.pending_models.push_front(ModelBatch::Ranked(queue));
        }
        slice
    } else {
        let slice = scene_load::take_slice(&mut models, batch_limit);
        if !models.is_empty() {
            view.pending_models.push_front(ModelBatch::Continue(models));
        }
        slice
    };
    for model in &models {
        let key = model.refno.refno();
        if let Some(left) = view.load_tracker.reserved.get_mut(&key) {
            *left -= 1;
            if *left == 0 {
                view.load_tracker.reserved.remove(&key);
            }
        }
    }
    if replace {
        for entity in &roots {
            commands.entity(entity).despawn();
        }
    }
    let scene = if replace {
        commands
            .spawn((scene_transform, Visibility::Visible, SceneRoot))
            .id()
    } else {
        roots.iter().next().unwrap_or_else(|| {
            commands
                .spawn((scene_transform, Visibility::Visible, SceneRoot))
                .id()
        })
    };
    // 模型网格出生时不带材质：材质由同帧的 `apply_materials` 按外观 × 配色方案 × 状态从
    // `LookMaterials` 取（一色一枚），这里只记类型色字节。
    let mut fallback_line_mesh_cache: HashMap<u32, Handle<Mesh>> = HashMap::new();
    let desired_visibility = &view.desired_visibility;
    let coarse_first = view.load_tracker.spatial
        && mesh_lod::allow_preview(lod.as_deref(), &view)
        && !mesh_lod::exact_required(&view, clip.as_deref(), holes.as_deref());
    let mut previews = 0;
    let mut loading_meshes = Vec::new();
    let mut upload_hints = Vec::new();
    let rank_uploads = use_priority && view.load_tracker.upload_priority;
    let mut major_assets = Vec::new();
    let mut first_major_rank = None;
    let issued = view.load_tracker.issued_records;
    let record_count = models.len();
    let time_priority = view.load_tracker.timing;
    let record_visibility = view.load_tracker.timing
        && (view.load_tracker.counters.visible_ready_at.is_none()
            || view
                .mesh_progress
                .as_ref()
                .is_none_or(MeshLoadProgress::finished));
    let mut candidates = Vec::new();
    let mut spawned: Vec<(RefU64, bool, usize, usize)> = Vec::new();
    commands.entity(scene).with_children(|scene| {
        for (position, record) in models.into_iter().enumerate() {
            let candidate = track_occluders && occlusion::is_candidate(&record);
            let ModelRecord { model, tube } = record;
            let refno = model.refno.refno();
            let owner = model.owner.refno();
            let hint = if use_priority {
                slice_hints.get(position).copied()
            } else if time_priority {
                Some(scene_priority::Hint::new(
                    refno,
                    owner,
                    &model.generic,
                    None,
                ))
            } else {
                None
            };
            let colour = type_color(&model.generic).to_srgba().to_u8_array();
            let room_shell = is_room_shell(&model.generic);
            let visible = initial_model_visibility(desired_visibility, refno, owner);
            let visibility = if visible {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
            let mesh_total = model.insts.len();
            let mesh_immediate = model
                .insts
                .iter()
                .filter(|inst| inst.is_invalid_tubi)
                .count();
            spawned.push((refno, visible, mesh_total, mesh_immediate));
            // 整条记录就是一段直段（e3d-model 派生行 / 服务供数的 `generic = TUBI`）。旧的
            // `tubi_relate` 路径 generic 缺省成 PIPE，那一路靠实例上的 `is_tubi`。
            let pick = ModelPickTarget {
                refno,
                segment: tube.clone().map(Arc::new),
                noun: Arc::from(model.generic.trim()),
            };
            let tube_record = model.generic.eq_ignore_ascii_case("TUBI");
            let straight_component = room_clip::is_straight_component(&model.generic);
            let mut root = scene.spawn((model.world_trans, visibility, ModelRoot { refno, owner }));
            // 带身份的直段根挂上身份：房间树的逐段眼睛按它点名（ADR-0033 阶段四）。
            if let Some(segment) = tube {
                root.insert(TubeSegmentRoot(segment));
            }
            root.with_children(|element| {
                for inst in model.insts {
                    if inst.is_invalid_tubi {
                        // 这里使用 Bevy 原生 LineList，而不是自定义屏幕带。后者的材质
                        // bind group / 离屏管线一旦失配会整段不画；LineList 已在同一实库
                        // 场景验证过，且仍保留正确的起点、方向、深度遮挡和选择状态。
                        let axis_length_mm =
                            (model.world_trans.scale.z * inst.transform.scale.z).abs();
                        let mesh = fallback_line_mesh_cache
                            .entry(axis_length_mm.to_bits())
                            .or_insert_with(|| {
                                meshes.add(invalid_tubi_fallback_line_mesh(axis_length_mm))
                            })
                            .clone();
                        // 房间视图截断直段时从这里记下的原样出发（直段截断计划 M3）。
                        let tube = room_clip::TubeBody::invalid(
                            inst.transform,
                            model.world_trans,
                            mesh.clone(),
                        );
                        element.spawn((
                            Mesh3d(mesh),
                            inst.transform,
                            ModelMesh {
                                refno,
                                owner,
                                colour,
                                line: true,
                                room_shell,
                            },
                            pick.clone(),
                            NotShadowCaster,
                            NotShadowReceiver,
                            tube,
                        ));
                    } else {
                        let path = mesh_source::asset_path(&inst.geo_hash);
                        let preview = coarse_first
                            && !mesh_lod::selected(&view, refno, owner)
                            && scene_hints::get(&inst.geo_hash)
                                .is_some_and(|(_, available)| available)
                            && scene_load::small_for_preview(
                                [
                                    model.world_aabb.mins.x,
                                    model.world_aabb.mins.y,
                                    model.world_aabb.mins.z,
                                ],
                                [
                                    model.world_aabb.maxs.x,
                                    model.world_aabb.maxs.y,
                                    model.world_aabb.maxs.z,
                                ],
                                &view,
                            );
                        let coarse = preview
                            .then(|| assets.load::<Mesh>(mesh_source::coarse_path(&inst.geo_hash)));
                        let handle = assets.load::<Mesh>(path.clone());
                        let original_id = handle.id();
                        if let Some(hint) = hint {
                            if rank_uploads {
                                upload_hints.push((original_id, hint));
                            }
                            if time_priority && visible && hint.major {
                                first_major_rank.get_or_insert(issued + position + 1);
                                major_assets.push(original_id);
                            }
                        }
                        loading_meshes.push(LoadingMesh {
                            refno,
                            path,
                            handle: handle.clone(),
                        });
                        let mut mesh_entity = element.spawn((
                            mesh_lod::DisplayMesh::new(handle.clone()),
                            Mesh3d(handle),
                            inst.transform,
                            ModelMesh {
                                refno,
                                owner,
                                colour,
                                line: false,
                                room_shell,
                            },
                            pick.clone(),
                        ));
                        if candidate {
                            mesh_entity.insert(occlusion::Occluder);
                        }
                        if record_visibility {
                            candidates.push((mesh_entity.id(), original_id));
                        }
                        if let Some(coarse) = coarse {
                            previews += 1;
                            mesh_entity.insert(mesh_lod::Preview(coarse));
                        }
                        // 截断一直使用原始直段和管件。
                        if inst.is_tubi || tube_record {
                            mesh_entity.insert(room_clip::TubeBody::solid(
                                inst.transform,
                                model.world_trans,
                            ));
                        } else if straight_component {
                            mesh_entity.insert(room_clip::TubeBody::component(
                                inst.transform,
                                model.world_trans,
                            ));
                        }
                    }
                }
            });
        }
    });
    // 新模型先记账再等 mesh：`settled()` 在这一刻还是 false，所以宿主取不到它，
    // eye 停在原来的样子直到网格真的有了结果。零网格的那些当场就是终态。
    view.load_tracker.issued_records += record_count;
    for (id, hint) in upload_hints {
        view.load_tracker.dirty_uploads.insert(id);
        view.load_tracker
            .upload_hints
            .entry(id)
            .or_default()
            .push(hint);
    }
    if view.load_tracker.counters.first_major_rank.is_none() {
        view.load_tracker.counters.first_major_rank = first_major_rank;
    }
    view.load_tracker.major_assets.extend(major_assets);
    view.load_tracker.counters.lod_previews += previews;
    let spawned_count = spawned.iter().map(|entry| entry.2).sum::<usize>();
    for (refno, visible, mesh_total, mesh_immediate) in spawned {
        let state = view.render_states.entry(refno).or_insert(RenderState {
            visible,
            mesh_total: 0,
            mesh_immediate: 0,
            mesh_loaded: 0,
            mesh_failed: 0,
        });
        state.visible = visible;
        state.mesh_total += mesh_total;
        state.mesh_immediate += mesh_immediate;
        state.mesh_loaded += mesh_immediate;
        if state.settled() {
            view.render_dirty.insert(refno);
        }
    }
    let added = loading_meshes.len();
    view.loading_meshes.extend(loading_meshes);
    // Even an empty replacement is observable only after this system has cleared the old
    // scene. Reporting a terminal 0/0 batch here lets the host publish its refresh generation
    // on the following frame instead of doing so before `View3d::load` is consumed.
    view.load_tracker.remaining_instances =
        view.load_tracker.remaining_instances.saturating_sub(added);
    let busy = view.interacting();
    let elapsed = slice_start.elapsed();
    view.load_tracker.note_slice(elapsed, spawned_count, busy);
    view.load_tracker.counters.slices += 1;
    view.load_tracker.counters.created += spawned_count;
    view.load_tracker.counters.spawn_micros += elapsed.as_micros() as u64;

    if view
        .mesh_progress
        .as_ref()
        .is_none_or(MeshLoadProgress::finished)
    {
        view.load_tracker.start_progress();
        view.mesh_progress = Some(begin_mesh_progress(added));
    } else if let Some(progress) = &mut view.mesh_progress {
        progress.total += added;
    }
    if record_visibility && view.load_tracker.counters.visible_ready_at.is_none() {
        view.load_tracker.candidates.extend(candidates);
    }
    if !view.pending_models.is_empty()
        && let Some(progress) = &mut view.mesh_progress
    {
        progress.settled_at = None;
    }
}

fn begin_mesh_progress(total: usize) -> MeshLoadProgress {
    let now = Instant::now();
    MeshLoadProgress {
        done: 0,
        total,
        errors: Vec::new(),
        spawned_at: Some(now),
        // 零网格的批当场就是终态。
        settled_at: (total == 0).then_some(now),
    }
}

fn update_mesh_progress(
    mut view: ResMut<View3d>,
    assets: Res<AssetServer>,
    events: Option<Res<bevy::ecs::message::Messages<AssetEvent<Mesh>>>>,
    failures: Option<Res<bevy::ecs::message::Messages<bevy::asset::AssetLoadFailedEvent<Mesh>>>>,
    uploads: Option<Res<scene_upload::Uploads>>,
) {
    scene_load::advance(
        &mut view,
        &assets,
        events.as_deref(),
        failures.as_deref(),
        uploads.as_deref(),
    );
}

/// 重发上一轮失败的网格，并推进正在重试的那些。
///
/// 重试仅处理失败后被再次请求的实例，成功、失败仍按文件归并。
fn retry_meshes(
    mut view: ResMut<View3d>,
    assets: Res<AssetServer>,
    uploads: Option<Res<scene_upload::Uploads>>,
) {
    if view.retry_requested.is_some() || !view.retry_paths.is_empty() {
        let scope = view.retry_requested.take();
        let paths = std::mem::take(&mut view.retry_paths);
        let (again, left): (Vec<LoadingMesh>, Vec<LoadingMesh>) =
            std::mem::take(&mut view.failed_meshes)
                .into_iter()
                .partition(|mesh| {
                    paths.contains(&mesh.path)
                        || scope.is_some_and(|s| s.covers(assets.get_load_state(&mesh.handle).as_ref()))
                });
        view.failed_meshes = left;
        // 一个网格文件可以被许多实例共用，重发一次就够。
        let files: HashSet<String> = again.iter().map(|mesh| mesh.path.clone()).collect();
        for path in &files {
            // 用 `load` 不用 `reload`：对失败过的资产，`load` 当场把状态翻成加载中；
            // `reload` 要等读取器把文件交出来才翻，取不到的话干脆不翻。网页端的文件要
            // 排队、要走网络，交出来之前早过了 `RETRY_GRACE`，还在路上的那些会被当成
            // 又失败了一次。
            let _same: Handle<Mesh> = assets.load(path.clone());
            view.retry_round.resent(path);
        }
        if !files.is_empty() {
            view.mesh_retry_events
                .push(MeshRetryEvent::Started { files: files.len() });
        }
        let asked_at = Instant::now();
        view.retrying_meshes
            .extend(again.into_iter().map(|mesh| RetryingMesh {
                mesh,
                asked_at,
                started: false,
            }));
    }
    if view.retrying_meshes.is_empty() {
        // 没有在等的了，这一轮却还开着：等着的那些连同模型一起被卸掉了。先只读着判断——
        // 绝大多数帧走的是这条路，不该每帧都把 `View3d` 标成改过。
        if view.retry_round.open {
            view.finish_retry_round();
        }
        return;
    }
    let mut settled_now = Vec::new();
    let mut still_failed = Vec::new();
    let mut in_flight = Vec::new();
    for mut entry in std::mem::take(&mut view.retrying_meshes) {
        match assets.get_load_state(&entry.mesh.handle) {
            Some(LoadState::Loaded) if uploads.as_ref().is_none_or(|u| u.prepared(entry.mesh.handle.id())) => {
                if let Some(state) = view.render_states.get_mut(&entry.mesh.refno) {
                    state.mesh_loaded += 1;
                    state.mesh_failed = state.mesh_failed.saturating_sub(1);
                }
                view.retry_round.recovered(&entry.mesh.path);
                settled_now.push(entry.mesh.refno);
            }
            // 在亲眼见到它离开失败态之前，这个 `Failed` 说的还是上一轮的事，不是这次的
            // 结论（见 `RETRY_GRACE`）。
            Some(LoadState::Failed(error)) if entry.settling() => {
                view.retry_round.failed(&entry.mesh.path, &error);
                still_failed.push(entry.mesh);
            }
            Some(LoadState::Failed(_)) => in_flight.push(entry),
            _ => {
                entry.started = true;
                in_flight.push(entry);
            }
        }
    }
    view.retrying_meshes = in_flight;
    view.failed_meshes.extend(still_failed);
    view.render_dirty.extend(settled_now);
    if view.retrying_meshes.is_empty() {
        view.finish_retry_round();
    }
}

fn apply_resize(
    mut view: ResMut<View3d>,
    mut sync: ResMut<ViewportResizeSync>,
    mut images: ResMut<Assets<Image>>,
    mut egui_textures: ResMut<EguiUserTextures>,
    mut targets: Query<&mut RenderTarget, With<ViewportRenderCamera>>,
) {
    let rendered_frame = sync.rendered_frames();
    while view
        .retired_resize
        .front()
        .is_some_and(|retired| retired.remove_after_rendered_frame <= rendered_frame)
    {
        let retired = view.retired_resize.pop_front().expect("刚检查过队首");
        egui_textures.remove_image(&retired.image);
        images.remove(&retired.image);
    }

    if let Some(prepared) = view.prepared_resize.take() {
        // 在新目标预热这一帧里，dock 可能又被拖回当前尺寸。此时丢掉预热目标，
        // 相机重新指回仍完整保留的展示纹理，避免下一帧无意义地来回切换。
        if view.pending_resize.map(|(size, _)| size) == Some(view.size) {
            for mut target in &mut targets {
                *target = RenderTarget::Image(view.image.clone().into());
            }
            view.retired_resize.push_back(RetiredResize {
                image: prepared.image,
                remove_after_rendered_frame: rendered_frame + 1,
            });
            view.pending_resize = None;
            return;
        }

        if !sync.generation_is_rendered(prepared.generation) {
            view.prepared_resize = Some(prepared);
            return;
        }

        // Render world 已在完整 render graph 之后确认过这个代次。现在发布它不会露出
        // 未初始化/透明的一帧；旧目标再留一个渲染帧，等上一份 egui paint job 排空。
        let old_image = std::mem::replace(&mut view.image, prepared.image);
        view.texture = prepared.texture;
        view.size = prepared.size;
        view.image_scale = prepared.scale;
        view.retired_resize.push_back(RetiredResize {
            image: old_image,
            remove_after_rendered_frame: rendered_frame + 1,
        });
        if view.pending_resize.map(|(size, _)| size) == Some(view.size) {
            view.pending_resize = None;
        }
    }

    let (wanted, asked_at) = match view.pending_resize {
        Some(pending) => pending,
        // 外观换了超采样倍数：逻辑尺寸不变、物理尺寸要重建，走同一套纪律，不等防抖。
        None if view.image_scale != view.render_scale && view.prepared_resize.is_none() => {
            (view.size, Instant::now() - RESIZE_DEBOUNCE)
        }
        None => return,
    };
    if asked_at.elapsed() < RESIZE_DEBOUNCE {
        return;
    }
    view.pending_resize = None;
    let scale = view.render_scale;
    let image = images.add(viewport_image(physical_size(
        wanted,
        scale,
        view.max_texture_dim,
    )));
    let texture = egui_textures.add_image(EguiTextureHandle::Strong(image.clone()));
    sync.requested_generation += 1;
    for mut target in &mut targets {
        *target = RenderTarget::Image(image.clone().into());
    }
    view.prepared_resize = Some(PreparedResize {
        size: wanted,
        scale,
        image,
        texture,
        generation: sync.requested_generation,
    });
}

#[allow(clippy::too_many_arguments)]
fn apply_commands(
    navigation: Option<Res<navigation::Navigation>>,
    originals: navigation::Originals,
    mut commands: Commands,
    mut view: ResMut<View3d>,
    mut orbit: ResMut<OrbitCamera>,
    mut camera: Query<
        (&Camera, &GlobalTransform, &mut Transform, &mut Projection),
        With<ViewCamera>,
    >,
    mut roots: Query<(Entity, &ModelRoot, &mut Visibility)>,
    tube_roots: Query<&TubeSegmentRoot>,
    meshes: Query<&ModelPickTarget>,
    measure_instances: measurement::Instances,
    mut mesh_params: ParamSet<(MeshRayCast, ResMut<Assets<Mesh>>)>,
    mut grid: ResMut<GridState>,
    dimension_layers: Query<Entity, With<DimensionLayer>>,
    dimension_material: Res<DimensionMaterial>,
) {
    let Ok((camera_component, camera_global, mut camera_transform, mut projection)) =
        camera.single_mut()
    else {
        return;
    };
    // `commands` 是延后落地的：同一帧里来两条 `Dimensions` 时，上面那个 Query 既还看得见
    // 已经排队撤掉的旧层、又看不见刚 spawn 的新层。旧层只撤一遍，新层自己记着。
    let mut dimension_layers_cleared = false;
    let mut dimension_layer_spawned: Option<Entity> = None;
    let anchor_hit = |uv, cast: &mut MeshRayCast| {
        if let Some(nav) = navigation.as_deref().filter(|n| n.active()) {
            originals.hit(&nav.picks, camera_component, camera_global, uv, &cast.meshes)
        } else {
            surface_hit(uv, camera_component, camera_global, &meshes, cast, false)
        }
    };
    while let Some(command) = view.commands.pop_front() {
        match command {
            ViewCommand::Dimensions(batch) => {
                if !dimension_layers_cleared {
                    for entity in &dimension_layers {
                        commands.entity(entity).despawn();
                    }
                    dimension_layers_cleared = true;
                }
                if let Some(entity) = dimension_layer_spawned.take() {
                    commands.entity(entity).despawn();
                }
                // 文字随层整批换；投影等下一拍 `publish_camera`（要传播完的相机姿态）。
                view.dimension_labels = batch
                    .as_ref()
                    .map(|batch| batch.labels.clone())
                    .unwrap_or_default();
                view.dimension_label_uvs.clear();
                if let Some(mesh) = batch.as_ref().and_then(dimension_line_mesh) {
                    let handle = mesh_params.p1().add(mesh);
                    let entity = commands
                        .spawn((
                            Mesh3d(handle),
                            MeshMaterial3d(dimension_material.0.clone()),
                            scene_transform(),
                            Visibility::Visible,
                            DimensionLayer,
                            NotShadowCaster,
                            NotShadowReceiver,
                        ))
                        .id();
                    dimension_layer_spawned = Some(entity);
                }
            }
            ViewCommand::MeasureObjects(serial, ids, rect) => {
                let found = measurement::objects(&measure_instances,&mesh_params.p1(),view.clip_from_world,&ids,rect);
                view.survey.found=Some((serial,found));
            }
            ViewCommand::Pick(request) if view.survey.enabled() => {
                view.survey.click=measurement::cast(&view,request,camera_component,camera_global,&measure_instances,&mut mesh_params,false);
            }
            ViewCommand::Pick(request) => {
                view.picked = pick_hits(
                    request.uv,
                    camera_component,
                    camera_global,
                    &meshes,
                    &mut mesh_params.p0(),
                )
                .map(|hits| plant_ui::vm::PickResult {
                    id: request.id,
                    hits,
                });
            }
            ViewCommand::Preview(target) => {
                if view.hovered != target {
                    view.hovered = target;
                    view.hover_dirty = true;
                }
            }
            ViewCommand::Anchor(point, shift) => {
                if let Projection::Orthographic(p) = &*projection {
                    let height = p.area.height();
                    if shift.is_finite() && height.is_finite() {
                        let offset = camera_transform.rotation * Vec3::X * (height * shift);
                        orbit.focus += offset;
                        camera_transform.translation += offset;
                    }
                } else if let Projection::Perspective(perspective) = &*projection {
                    let depth = (point - camera_transform.translation)
                        .dot(camera_transform.rotation * Vec3::NEG_Z);
                    if depth > 0. && depth.is_finite() && shift.is_finite() {
                        let translation = camera_transform.rotation
                            * Vec3::X
                            * (2. * depth * (perspective.fov * 0.5).tan() * shift);
                        camera_transform.translation += translation;
                        orbit.focus += translation;
                    }
                }
            }
            ViewCommand::Hover(uv) if view.survey.enabled() => {
                let ray=uv.and_then(|uv|measurement::cast(&view,plant_ui::vm::PickRequest{id:0,uv},camera_component,camera_global,&measure_instances,&mut mesh_params,true));
                let hovered=ray.as_ref().and_then(|r|r.hits.first().map(|h|h.id));
                view.survey.hover=Some(ray);
                if hovered!=view.hovered{view.hovered=hovered;view.hover_dirty=true;}
            }
            ViewCommand::Hover(uv) => {
                // 静默拾取：悬停是连续动作，每移动一次打两行会把日志刷满。
                let hovered = uv.and_then(|uv| {
                    surface_hit(
                        uv,
                        camera_component,
                        camera_global,
                        &meshes,
                        &mut mesh_params.p0(),
                        true,
                    )
                    .map(|(refno, _)| refno)
                });
                // 只有目标真的换了才翻脏标：悬停只重挑被波及的那一两个实体（见 `apply_materials`）。
                if view.hovered != hovered {
                    view.hovered = hovered;
                    view.hover_dirty = true;
                }
            }
            ViewCommand::GridColor(grid_color) => {
                if grid.color != grid_color {
                    grid.color = grid_color;
                    grid.rebuild = true;
                }
            }
            ViewCommand::Look(look) => {
                if view.look != look {
                    view.look = look;
                    // 材质按外观全场重挑（`apply_materials`）；`LookMaterials` 见外观变了自己清表。
                    view.material_dirty = true;
                    // 超采样倍数变了由 `apply_resize` 重建离屏图；prepass / Msaa / FXAA 由 `sync_camera_look` 挂摘。
                    view.render_scale = effective_render_scale(
                        look,
                        view.post_effects_supported,
                        view.interacting(),
                    );
                }
            }
            ViewCommand::Snap { forward, up, fit } => {
                let mut focus = orbit.focus;
                let mut dist = camera_transform.translation.distance(focus).max(0.1);
                let mut fit_radius = None;
                if fit {
                    // Home 键的「拉回全景」：与 FitAll 同一套可见包围盒；房间视图里是房间体。
                    let mut min = Vec3::splat(f32::INFINITY);
                    let mut max = Vec3::splat(f32::NEG_INFINITY);
                    if let Some((room_min, room_max)) = view.room_frame_bounds {
                        min = room_min;
                        max = room_max;
                    } else {
                        for (_, root, visibility) in &roots {
                            if *visibility == Visibility::Hidden {
                                continue;
                            }
                            if let Some(&(model_min, model_max)) = view.bounds.get(&root.refno) {
                                min = min.min(model_min);
                                max = max.max(model_max);
                            }
                        }
                    }
                    if min.is_finite() && max.is_finite() {
                        focus = (min + max) * 0.5;
                        let radius = (max - min).length().max(0.1) * 0.5;
                        if let Projection::Perspective(projection) = &mut *projection {
                            projection.far = projection.far.max(radius * 4.0);
                        }
                        dist = radius * 2.8;
                        fit_radius = Some(radius);
                        frame_orthographic(&mut projection, radius);
                    }
                }
                orbit.focus = focus;
                let mut anim = snap_anim(&camera_transform, focus, forward, up, dist);
                if let Some(radius) = fit_radius {
                    let mut target = Transform::from_translation(anim.to_pos).with_rotation(anim.to_rot);
                    view.fit_region(&mut orbit.focus, &mut target, &mut projection, radius);
                    anim.to_pos = target.translation;
                }
                orbit.anim = Some(anim);
            }
            // 导航历史回放：终点就是记下的那份位姿，不再按焦点 / 距离重算——
            // 重算出来的是「朝着同一个转心的另一个机位」，不是人离开时看到的那一幅。
            ViewCommand::ToggleProjection => {
                let height = match &*projection {
                    Projection::Perspective(p) => Some(
                        2. * camera_transform.translation.distance(orbit.focus).max(0.1)
                            * (p.fov * 0.5).tan(),
                    ),
                    _ => None,
                };
                set_projection(&mut projection, height);
            }
            ViewCommand::Pose(pose) => {
                set_projection(&mut projection, pose.ortho_height);
                orbit.focus = Vec3::from_array(pose.focus);
                orbit.anim = Some(SnapAnim {
                    from_pos: camera_transform.translation,
                    from_rot: camera_transform.rotation,
                    to_pos: Vec3::from_array(pose.position),
                    to_rot: Quat::from_array(pose.rotation).normalize(),
                    t: 0.0,
                });
            }
            ViewCommand::Model(action) => match action {
                ModelAction::SetXRay { refnos } => {
                    let xray: HashSet<_> = refnos.into_iter().collect();
                    if view.xray != xray {
                        view.xray = xray;
                        view.material_dirty = true;
                    }
                }
                ModelAction::Unload { refnos } => {
                    let targets: HashSet<_> = refnos.into_iter().collect();
                    let mut removed = HashSet::new();
                    let mut entities = Vec::new();
                    for (entity, root, _) in &mut roots {
                        if targets.contains(&root.refno) || targets.contains(&root.owner) {
                            removed.insert(root.refno);
                            entities.push(entity);
                        }
                    }
                    for entity in entities {
                        commands.entity(entity).despawn();
                    }
                    removed.extend(targets);
                    forget_model_state(&mut view, &removed);
                }
                ModelAction::SetVisible { refnos, visible } => {
                    let selected = visibility_targets(&refnos);
                    let mut applied = Vec::new();
                    for (entity, root, mut visibility) in &mut roots {
                        if selected(root.refno) {
                            if let Some(filter) = &mut view.room_isolation {
                                filter.set_manual(entity, visible);
                            }
                            *visibility = if visible {
                                Visibility::Visible
                            } else {
                                Visibility::Hidden
                            };
                            applied.push(root.refno);
                        }
                    }
                    record_applied_visibility(&mut view, applied, visible);
                }
                ModelAction::SetTubeSegmentsVisible {
                    bran,
                    segments,
                    visible,
                } => {
                    // 只动点名的那几条直段根；逐段账由 `track_tube_segments` 按 `Visibility` 变更回写。
                    let wanted: HashSet<&TubeSegment> = segments.iter().collect();
                    let mut touched = false;
                    let mut any_visible = false;
                    for (entity, root, mut visibility) in &mut roots {
                        if root.refno != bran {
                            continue;
                        }
                        if let Ok(TubeSegmentRoot(segment)) = tube_roots.get(entity)
                            && wanted.contains(segment)
                        {
                            if let Some(filter) = &mut view.room_isolation {
                                filter.set_manual(entity, visible);
                            }
                            *visibility = if visible {
                                Visibility::Visible
                            } else {
                                Visibility::Hidden
                            };
                            touched = true;
                        }
                        any_visible |= *visibility != Visibility::Hidden;
                    }
                    // 整根的实际账 = 这根 refno 名下还有没有根可见：逐段藏光了，BRAN 的眼睛也该暗下去，
                    // 再点它就是整根显示回来。
                    if touched {
                        record_applied_visibility(&mut view, vec![bran], any_visible);
                    }
                }
                ModelAction::HideAll => {
                    let mut applied = Vec::new();
                    for (entity, root, mut visibility) in &mut roots {
                        if let Some(filter) = &mut view.room_isolation {
                            filter.set_manual(entity, false);
                        }
                        *visibility = Visibility::Hidden;
                        applied.push(root.refno);
                    }
                    record_applied_visibility(&mut view, applied, false);
                }
                ModelAction::ShowAll => {
                    let mut applied = Vec::new();
                    for (entity, root, mut visibility) in &mut roots {
                        if let Some(filter) = &mut view.room_isolation {
                            filter.set_manual(entity, true);
                        }
                        *visibility = Visibility::Visible;
                        applied.push(root.refno);
                    }
                    record_applied_visibility(&mut view, applied, true);
                }
                ModelAction::Focus(refno) => {
                    if let Some(&(min, max)) = view.bounds.get(&refno) {
                        orbit.anim = None;
                        view.frame_visible(min, max, &mut orbit, &mut camera_transform, &mut projection);
                    }
                }
                ModelAction::FocusBounds { min_mm, max_mm } => {
                    if let Some((min, max)) = scene_bounds_from_mm(min_mm, max_mm) {
                        orbit.anim = None;
                        view.frame_visible(min, max, &mut orbit, &mut camera_transform, &mut projection);
                    }
                }
                ModelAction::FocusGroup { refnos } => {
                    let mut min = Vec3::splat(f32::INFINITY);
                    let mut max = Vec3::splat(f32::NEG_INFINITY);
                    for refno in &refnos {
                        if let Some(&(group_min, group_max)) = view.bounds.get(refno) {
                            min = min.min(group_min);
                            max = max.max(group_max);
                        }
                    }
                    // 一个都没加载就不动相机：飞到原点比不动更糟。
                    if min.is_finite() && max.is_finite() {
                        orbit.anim = None;
                        view.frame_visible(min, max, &mut orbit, &mut camera_transform, &mut projection);
                    }
                }
                ModelAction::Isolate { refnos, matching } => {
                    let targets: HashSet<RefU64> = refnos.into_iter().collect();
                    let by_owner = matches!(
                        matching,
                        IsolateMatching::RefnoOrOwner | IsolateMatching::RoomScope
                    );
                    let room = matches!(
                        matching,
                        IsolateMatching::RoomScope | IsolateMatching::RoomExact
                    );
                    if view.isolate_restore.is_none() {
                        view.isolate_restore = Some(
                            roots
                                .iter()
                                .map(|(entity, root, visibility)| {
                                    ((root.refno, entity), *visibility != Visibility::Hidden)
                                })
                                .collect(),
                        );
                    }
                    let mut shown = Vec::new();
                    let mut hidden = Vec::new();
                    if !room {
                        view.room_isolation = None;
                    }
                    let mut filter = room.then(|| view.room_isolation.take().unwrap_or_default());
                    for (entity, root, mut visibility) in &mut roots {
                        let mut keep = targets.contains(&root.refno)
                            || (by_owner && targets.contains(&root.owner));
                        if let Some(filter) = filter.as_mut() {
                            filter.remember(entity, *visibility);
                            keep &= !filter.hidden(entity);
                        }
                        *visibility = if keep {
                            Visibility::Visible
                        } else {
                            Visibility::Hidden
                        };
                        if keep {
                            shown.push(root.refno);
                        } else {
                            hidden.push(root.refno);
                        }
                    }
                    if let Some(mut filter) = filter {
                        filter.reset(targets, by_owner);
                        view.room_isolation = Some(filter);
                    }
                    record_applied_visibility(&mut view, shown, true);
                    record_applied_visibility(&mut view, hidden, false);
                }
                ModelAction::ExitIsolate => {
                    let room = view.room_isolation.take();
                    if let Some(snapshot) = view.isolate_restore.take() {
                        // 逐根恢复，整支管的回执按仍有任一根可见聚合。
                        let mut restored = HashMap::<RefU64, bool>::new();
                        for (entity, root, mut visibility) in &mut roots {
                            let visible = room
                                .as_ref()
                                .and_then(|filter| filter.original(entity))
                                .or_else(|| snapshot.get(&(root.refno, entity)).copied())
                                .unwrap_or(true);
                            visibility.set_if_neq(if visible {
                                Visibility::Visible
                            } else {
                                Visibility::Hidden
                            });
                            *restored.entry(root.refno).or_default() |= visible;
                        }
                        for (id, visible) in restored {
                            record_visibility(&mut view, id, visible);
                        }
                    }
                }
                ModelAction::FitAll => {
                    // 房间视图里「视图适应」对准房间体（直段截断计划 R3），不是可见模型的并集：
                    // 截断关着时一根分支能伸出好几间房。
                    if let Some((min, max)) = view.room_frame_bounds {
                        orbit.anim = None;
                        view.frame_visible(min, max, &mut orbit, &mut camera_transform, &mut projection);
                        continue;
                    }
                    let mut min = Vec3::splat(f32::INFINITY);
                    let mut max = Vec3::splat(f32::NEG_INFINITY);
                    for (_, root, visibility) in &roots {
                        if *visibility == Visibility::Hidden {
                            continue;
                        }
                        if let Some(&(model_min, model_max)) = view.bounds.get(&root.refno) {
                            min = min.min(model_min);
                            max = max.max(model_max);
                        }
                    }
                    if min.is_finite() && max.is_finite() {
                        orbit.anim = None;
                        view.frame_visible(min, max, &mut orbit, &mut camera_transform, &mut projection);
                    }
                }
                ModelAction::ToggleMeasure => {}
            },
            ViewCommand::Camera(gesture) => {
                // 手一动，动画立刻让位；不半路抢方向盘。
                if !matches!(gesture, CameraGesture::End) {
                    orbit.anim = None;
                }
                match gesture {
                    CameraGesture::Begin { motion, anchor } => {
                        orbit.motion = Some(motion);
                        if let Some((_, point)) = anchor_hit(anchor, &mut mesh_params.p0()) {
                            orbit.focus = point;
                        }
                    }
                    CameraGesture::Drag([x, y]) => match orbit.motion {
                        Some(CameraMotion::Orbit) => {
                            orbit_camera(&mut camera_transform, orbit.focus, x, y);
                        }
                        Some(CameraMotion::Pan) => {
                            let distance = match &*projection {
                                Projection::Orthographic(p) => {
                                    p.area.height() / (0.0015 * view.size.y.max(1) as f32)
                                }
                                _ => camera_transform.translation.distance(orbit.focus),
                            };
                            let delta = (camera_transform.rotation * Vec3::X * -x
                                + camera_transform.rotation * Vec3::Y * y)
                                * distance
                                * 0.0015;
                            camera_transform.translation += delta;
                            orbit.focus += delta;
                        }
                        None => {}
                    },
                    CameraGesture::Zoom { amount, anchor } => {
                        if let Some((_, point)) = anchor_hit(anchor, &mut mesh_params.p0()) {
                            orbit.focus = point;
                        }
                        if let Projection::Orthographic(p) = &mut *projection {
                            let factor = (amount * -0.002).exp().clamp(0.2, 5.);
                            let next = (p.scale * factor).clamp(0.001, 1_000_000.);
                            let ratio = next / p.scale;
                            let screen_delta = Vec3::new(
                                (anchor[0] - 0.5) * p.area.width(),
                                (0.5 - anchor[1]) * p.area.height(),
                                0.,
                            );
                            let delta = camera_transform.rotation * screen_delta * (1. - ratio);
                            camera_transform.translation += delta;
                            p.scale = next;
                        } else {
                            zoom_camera(&mut camera_transform, orbit.focus, amount);
                        }
                    }
                    CameraGesture::End => orbit.motion = None,
                }
            }
        }
    }
}

fn set_projection(projection: &mut Projection, height: Option<f32>) {
    use bevy::camera::ScalingMode;
    if let Some(span) = height.filter(|v| v.is_finite() && *v > 0.) {
        *projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::FixedVertical {
                viewport_height: 1.,
            },
            scale: span.clamp(0.001, 1_000_000.),
            near: 0.01,
            far: 1_000_000.,
            ..OrthographicProjection::default_3d()
        });
    } else if !matches!(projection, Projection::Perspective(_)) {
        *projection = Projection::Perspective(PerspectiveProjection {
            far: 1_000_000.,
            ..default()
        });
    }
}

fn frame_orthographic(projection: &mut Projection, radius: f32) {
    if let Projection::Orthographic(p) = projection {
        let aspect = p.area.width() / p.area.height().max(0.001);
        p.scale = (2.3 * radius / aspect.clamp(0.1, 1.)).clamp(0.001, 1_000_000.);
    }
}

#[test]
fn projection_round_trip_and_portrait_framing() {
    let mut p = Projection::default();
    set_projection(&mut p, Some(12.));
    let Projection::Orthographic(ref mut ortho) = p else {
        panic!()
    };
    assert_eq!(ortho.scale, 12.);
    ortho.area = Rect::new(0., 0., 50., 100.);
    frame_orthographic(&mut p, 5.);
    assert!(matches!(&p,Projection::Orthographic(x) if x.scale>=20.));
    set_projection(&mut p, None);
    assert!(matches!(p, Projection::Perspective(_)));
}

fn zoom_camera(camera: &mut Transform, focus: Vec3, amount: f32) {
    let offset = camera.translation - focus;
    camera.translation = focus + offset * (amount * -0.002).exp().clamp(0.2, 5.0);
}

fn orbit_camera(camera: &mut Transform, focus: Vec3, x: f32, y: f32) {
    // 视图采用“拖动场景”的 CAD 手感：右键向右拖时，相机沿 -X 绕焦点运动；
    // 俯仰夹在 [-π/2, +π/2] 内，防止跨过 Z 极点把画面翻成倒立。
    let back = camera.back().as_vec3();
    let up = camera.up().as_vec3();
    let current_pitch = back.y.atan2(up.y);
    let raw_pitch_delta = -y * 0.005;
    let target_pitch = (current_pitch - raw_pitch_delta).clamp(-FRAC_PI_2, FRAC_PI_2);
    let pitch_delta = current_pitch - target_pitch;
    let yaw = Quat::from_rotation_y(-x * 0.005);
    let right = camera.rotation * Vec3::X;
    let pitch = Quat::from_axis_angle(right, pitch_delta);
    camera.rotate_around(focus, yaw * pitch);
    camera.rotation = camera.rotation.normalize();
}

/// 全场材质刷新：选择集 / X-Ray / 外观变了，或有新的 `ModelMesh` 出生（装模型、房间截断补的兄弟段），
/// 就按 `material_state` 各态从 [`LookMaterials`] 取句柄挂上。模型网格出生时不带材质，材质只在
/// 这里给——一个出处，两种外观才不会各漏一处。选中描边要的遮罩层（`selection_outline`）也跟着状态在这里
/// 挂 / 摘：选中的挂，其余摘。
///
/// 悬停是例外：它一帧能换好几件，而「指着谁」只影响被指的那一两个实体，全场遍历没必要。所以悬停
/// 目标变了只重挑「旧目标 + 新目标」命中的实体，其余实体的悬停态没变、句柄原样留着。要重挑谁由
/// `hover_applied` 记账，`hover_dirty` 只是「该算一次增量」的旗子。
#[allow(clippy::too_many_arguments)]
fn apply_materials(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    mut look_materials: ResMut<LookMaterials>,
    mut standard: ResMut<Assets<StandardMaterial>>,
    mut sgl: ResMut<Assets<SglLookMaterial>>,
    env: Res<SglEnvCube>,
    xray: Res<XRayMaterial>,
    born: Query<(Entity, &ModelMesh), Added<ModelMesh>>,
    mut retired: RemovedComponents<ModelMesh>,
    mut meshes: Query<(
        Entity,
        &ModelMesh,
        Option<&mut MeshMaterial3d<StandardMaterial>>,
        Option<&mut MeshMaterial3d<SglLookMaterial>>,
        Has<RenderLayers>,
        Has<selection_outline::ThroughOutline>,
    )>,
) {
    let mut changed = HashSet::new();
    let full = view.material_dirty;
    let selection = view.selection_dirty;
    let hover = view.hover_dirty;
    {
        let view = &mut *view;
        let index = &mut view.load_tracker.material_index;
        for entity in retired.read() {
            index.remove(entity);
        }
        for (entity, mesh) in &born {
            index.insert(entity, [mesh.refno, mesh.owner]);
            changed.insert(entity);
        }
        let mut add = |id: &RefU64| {
            if let Some(entries) = index.by_ref.get(id) {
                changed.extend(entries.iter().copied());
            }
        };
        if hover {
            for id in [view.hover_applied, view.hovered].into_iter().flatten() {
                add(&id);
            }
        }
        if selection || full {
            for id in index
                .selected
                .symmetric_difference(&view.selected)
                .chain(index.xray.symmetric_difference(&view.xray))
                .chain(index.primary.iter())
                .chain(view.primary.iter())
            {
                add(id);
            }
            index.selected.clone_from(&view.selected);
            index.xray.clone_from(&view.xray);
            index.primary = view.primary;
        }
    }
    if !full && changed.is_empty() && !hover && !selection {
        return;
    }
    if full {
        look_materials.set_selection_style(view.selection_appearance.style);
    }
    view.selection_dirty = false;
    view.material_dirty = false;
    view.hover_dirty = false;
    view.hover_applied = view.hovered;
    let look = view.look;
    let mut assets = MaterialAssets {
        standard: &mut standard,
        sgl: &mut sgl,
        env: env.0.clone(),
        xray: xray.0.clone(),
    };
    let mut update = |entity: Entity,
                      mesh: &ModelMesh,
                      pbr: Option<Mut<MeshMaterial3d<StandardMaterial>>>,
                      sgl_material: Option<Mut<MeshMaterial3d<SglLookMaterial>>>,
                      masked: bool, through: bool| {
        let state = material_state(
            &view.selected,
            view.primary,
            &view.xray,
            view.hovered,
            mesh.refno,
            mesh.owner,
        );
        // 保留网格身份和原材质，切段或退出后由同一套材质缓存自动复原。
        let mut tinted;
        let mesh = if let Some(&colour) = view.clearance_targets.get(&mesh.refno)
            .or_else(|| view.clearance_targets.get(&mesh.owner))
        {
            tinted = mesh.clone();
            tinted.colour = colour;
            &tinted
        } else {
            mesh
        };
        look_materials
            .resolve(look, mesh, state, &mut assets)
            .attach(entity, pbr, sgl_material, &mut commands);
        // 选中描边：选中件多挂一层给遮罩相机看，不再选中就摘掉。只在要变时动，免得白触发变更检测。
        let outlined = state.outlined();
        let needs_through = outlined
            && (mesh.line
                || mesh.room_shell
                || mesh.colour[3] != 255
                || state == MaterialState::XraySelected);
        if needs_through != through {
            if needs_through {
                commands
                    .entity(entity)
                    .insert(selection_outline::ThroughOutline);
            } else {
                commands
                    .entity(entity)
                    .remove::<selection_outline::ThroughOutline>();
            }
        }
        if outlined != masked {
            if outlined {
                commands
                    .entity(entity)
                    .insert(selection_outline::selected_layers());
            } else {
                commands.entity(entity).remove::<RenderLayers>();
            }
        }
    };
    if full {
        for (id, mesh, pbr, sgl, masked, through) in &mut meshes {
            update(id, mesh, pbr, sgl, masked, through);
        }
    } else {
        for entity in changed {
            if let Ok((id, mesh, pbr, sgl, masked, through)) = meshes.get_mut(entity) {
                update(id, mesh, pbr, sgl, masked, through);
            }
        }
    }
}

/// 从当前相机出发、绕住焦点、终点朝向 `forward` 的一次插值动画。
fn snap_anim(camera: &Transform, focus: Vec3, forward: Vec3, up: Vec3, dist: f32) -> SnapAnim {
    let to_pos = focus - forward * dist;
    let to_rot = Transform::from_translation(to_pos)
        .looking_at(focus, up)
        .rotation;
    SnapAnim {
        from_pos: camera.translation,
        from_rot: camera.rotation,
        to_pos,
        to_rot,
        t: 0.0,
    }
}

/// 推进 Snap 动画：位置 lerp、姿态 slerp，smoothstep 缓动，SNAP_SECS 内到位。
fn animate_snap(
    time: Res<Time>,
    mut orbit: ResMut<OrbitCamera>,
    mut camera: Query<&mut Transform, With<ViewCamera>>,
) {
    let Some(anim) = orbit.anim.as_mut() else {
        return;
    };
    let Ok(mut transform) = camera.single_mut() else {
        return;
    };
    anim.t = (anim.t + time.delta_secs() / SNAP_SECS).min(1.0);
    let s = anim.t * anim.t * (3.0 - 2.0 * anim.t);
    transform.translation = anim.from_pos.lerp(anim.to_pos, s);
    transform.rotation = anim.from_rot.slerp(anim.to_rot, s);
    if anim.t >= 1.0 {
        orbit.anim = None;
    }
}

/// 相机拉远拉近时让网格换档（10 的整幂），三轴跟着格距伸缩。
/// 换主题时（rebuild 脏标记）同级也重建一次，把新线色写进顶点。
fn update_grid(
    camera: Query<&Transform, With<ViewCamera>>,
    orbit: Res<OrbitCamera>,
    mut grid: ResMut<GridState>,
    grid_mesh: Res<GridMesh>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut axes: Query<&mut Transform, (With<AxesRoot>, Without<ViewCamera>)>,
) {
    let Ok(camera) = camera.single() else {
        return;
    };
    let level = grid_level(camera.translation.distance(orbit.focus));
    if level == grid.level && !grid.rebuild {
        return;
    }
    grid.level = level;
    grid.rebuild = false;
    if let Some(mut mesh) = meshes.get_mut(&grid_mesh.0) {
        *mesh = build_grid_mesh(level, grid.color);
    }
    for mut transform in &mut axes {
        transform.scale = Vec3::splat(level);
    }
}

fn extend_bounds(bounds: &mut HashMap<RefU64, (Vec3, Vec3)>, refno: RefU64, min: Vec3, max: Vec3) {
    bounds
        .entry(refno)
        .and_modify(|bounds| {
            bounds.0 = bounds.0.min(min);
            bounds.1 = bounds.1.max(max);
        })
        .or_insert((min, max));
}

/// Convert a world-space millimetre AABB using the same transform as loaded
/// model geometry. Rotating only the two extrema is incorrect for this
/// transform, so all eight corners are evaluated and re-bounded.
fn scene_bounds_from_mm(min_mm: [f32; 3], max_mm: [f32; 3]) -> Option<(Vec3, Vec3)> {
    let min = Vec3::from_array(min_mm);
    let max = Vec3::from_array(max_mm);
    if !min.is_finite() || !max.is_finite() || (min.cmpgt(max)).any() {
        return None;
    }
    let matrix = scene_transform().to_matrix();
    let mut out_min = Vec3::splat(f32::INFINITY);
    let mut out_max = Vec3::splat(f32::NEG_INFINITY);
    for x in [min.x, max.x] {
        for y in [min.y, max.y] {
            for z in [min.z, max.z] {
                let point = matrix.transform_point3(Vec3::new(x, y, z));
                out_min = out_min.min(point);
                out_max = out_max.max(point);
            }
        }
    }
    out_min.is_finite().then_some((out_min, out_max))
}

const DEFAULT_FRAME_DIRECTION: Vec3 = Vec3::new(0.6, 0.4, 0.7);

fn frame_initial_scene_bounds(
    min: Vec3,
    max: Vec3,
    orbit: &mut OrbitCamera,
    camera: &mut Transform,
    projection: &mut Projection,
) {
    if camera.back().y <= 0.0 {
        camera.look_to(-DEFAULT_FRAME_DIRECTION.normalize(), Vec3::Y);
    }
    frame_bounds(min, max, orbit, camera, projection);
}

fn frame_bounds(
    min: Vec3,
    max: Vec3,
    orbit: &mut OrbitCamera,
    camera: &mut Transform,
    projection: &mut Projection,
) {
    orbit.focus = (min + max) * 0.5;
    let radius = (max - min).length().max(0.1) * 0.5;
    frame_orthographic(projection, radius);
    if let Projection::Perspective(projection) = projection {
        projection.far = projection.far.max(radius * 4.0);
    }
    let direction = camera
        .back()
        .as_vec3()
        .normalize_or(DEFAULT_FRAME_DIRECTION);
    let up = if direction.y.abs() > 0.99 {
        let current_up = camera.up().as_vec3();
        (current_up - direction * current_up.dot(direction)).normalize_or(Vec3::NEG_Z)
    } else {
        Vec3::Y
    };
    camera.translation = orbit.focus + direction * radius * 2.8;
    camera.look_at(orbit.focus, up);
}

/// 拾取：屏幕上一点 → 命中的模型 refno 与落点。`quiet` = 不打诊断日志——悬停是连续动作，
/// 每次移动都打两行会把日志刷满；点击是一次性动作，日志留着排查。
fn unique_hits<'a>(
    hits: impl IntoIterator<Item = (&'a ModelPickTarget, Vec3, f32)>,
) -> Vec<plant_ui::vm::PickHit> {
    let mut seen = HashSet::new();
    hits.into_iter()
        .filter(|(target, p, distance)| {
            p.is_finite() && distance.is_finite() && seen.insert(target.refno)
        })
        .map(|(target, p, distance)| plant_ui::vm::PickHit {
            refno: target.refno,
            segment: target.segment.as_deref().cloned(),
            point_mm: (p * MM_PER_WORLD).to_array(),
            distance_mm: distance * MM_PER_WORLD,
            noun: target.noun.to_string(),
            name: String::new(),
        })
        .collect()
}

/// Bevy sorts by distance. Only deliberate picks traverse occluded meshes.
/// Use the same visibility and mesh filters as hover and camera navigation.
fn pick_hits(
    uv: [f32; 2],
    camera: &Camera,
    transform: &GlobalTransform,
    meshes: &Query<&ModelPickTarget>,
    cast: &mut MeshRayCast,
) -> Option<Vec<plant_ui::vm::PickHit>> {
    let size = camera.logical_viewport_size()?;
    let ray = camera
        .viewport_to_world(transform, Vec2::from_array(uv) * size)
        .ok()?;
    let is_model = |entity| meshes.contains(entity);
    let settings = MeshRayCastSettings::default()
        .with_visibility(RayCastVisibility::Visible)
        .with_filter(&is_model)
        .never_early_exit();
    Some(unique_hits(
        cast.cast_ray(ray, &settings)
            .iter()
            .filter_map(|(entity, hit)| {
                let target = meshes.get(*entity).ok()?;
                Some((target, hit.point, hit.distance))
            }),
    ))
}

fn surface_hit(
    uv: [f32; 2],
    camera: &Camera,
    camera_transform: &GlobalTransform,
    meshes: &Query<&ModelPickTarget>,
    ray_cast: &mut MeshRayCast,
    quiet: bool,
) -> Option<(RefU64, Vec3)> {
    // TODO(诊断): 拾取排查完把日志删掉、恢复 `?` 链。
    let Some(size) = camera.logical_viewport_size() else {
        if !quiet {
            diag("[诊断] 拾取失败：logical_viewport_size = None".into());
        }
        return None;
    };
    let ray = match camera
        .viewport_to_world(camera_transform, Vec2::new(uv[0] * size.x, uv[1] * size.y))
    {
        Ok(ray) => ray,
        Err(error) => {
            if !quiet {
                diag(format!(
                    "[诊断] 拾取失败：viewport_to_world {error:?}（size={size:?} uv={uv:?}）"
                ));
            }
            return None;
        }
    };
    let is_model = |entity| meshes.contains(entity);
    let settings = MeshRayCastSettings::default()
        .with_visibility(RayCastVisibility::Visible)
        .with_filter(&is_model);
    let hits = ray_cast.cast_ray(ray, &settings);
    if !quiet {
        diag(format!(
            "[诊断] 射线 origin={:?} dir={:?} size={size:?} 模型网格实体数={} 命中数={}",
            ray.origin,
            ray.direction,
            meshes.iter().count(),
            hits.len()
        ));
    }
    let (entity, hit) = hits.first()?;
    Some((meshes.get(*entity).ok()?.refno, hit.point))
}

/// 测试用的空视口状态：没有纹理、没有模型、没有待办。各模块的测试共用这一份，
/// 字段一加就只改这一处。
#[test]
fn select_other_deduplicates_submeshes_preserving_depth_and_units() {
    let segment = TubeSegment {
        ordinal: 1,
        from: "1_2".into(),
        to: "1_3".into(),
    };
    let target = |id, noun: &str, segment| ModelPickTarget {
        refno: RefU64(id),
        noun: noun.into(),
        segment,
    };
    let hits = unique_hits([
        (
            &target(8, "BRAN", Some(Arc::new(segment.clone()))),
            Vec3::X,
            1.,
        ),
        (&target(8, "TUBI", None), Vec3::Y, 2.),
        (&target(2, "ELBO", None), Vec3::Z, 3.),
    ]);
    assert_eq!(hits[0].segment.as_ref(), Some(&segment));
    assert!(hits[1].segment.is_none());
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].point_mm, [100., 0., 0.]);
    assert_eq!(hits[0].noun, "BRAN");
    assert_eq!(hits[1].noun, "ELBO");
    assert_eq!(hits[1].refno, RefU64(2));
    assert_eq!(hits[1].distance_mm, 300.);
}

#[cfg(test)]
pub(crate) fn blank_view() -> View3d {
    View3d {
        work_area: framing::FULL,
        texture: egui::TextureId::Managed(0),
        size: UVec2::new(16, 16),
        render_scale: 1,
        image_scale: 1,
        post_effects_supported: true,
        max_texture_dim: DEFAULT_MAX_TEXTURE_DIM,
        camera_rot: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        camera_pose: CameraPose {
            ortho_height: None,
            position: [0.0; 3],
            rotation: Quat::IDENTITY.to_array(),
            focus: [0.0; 3],
        },
        axis_labels: [None; 3],
        grid_cell_mm: INITIAL_GRID_LEVEL * MM_PER_WORLD,
        image: Handle::default(),
        commands: VecDeque::new(),
        pending_models: VecDeque::new(),
        model_line_ops: VecDeque::new(),
        loading_meshes: Vec::new(),
        load_tracker: scene_load::LoadTracker::configured(),
        failed_meshes: Vec::new(),
        retrying_meshes: Vec::new(),
        retry_requested: None,
        retry_paths: HashSet::new(),
        retry_round: RetryRound::default(),
        mesh_retry_events: Vec::new(),
        mesh_progress: None,
        desired_visibility: HashMap::new(),
        render_states: HashMap::new(),
        render_dirty: HashSet::new(),
        tube_states: HashMap::new(),
        tube_dirty: HashSet::new(),
        pending_resize: None,
        interacting_until: None,
        motion_level: 0,
        drag_downgrade: true,
        prepared_resize: None,
        retired_resize: VecDeque::new(),
        survey: Default::default(),
        picked: None,
        pick_revision: 0,
        geometry_epoch: 0,
        clip_from_world: Mat4::IDENTITY,
        selected: HashSet::new(),
        primary: None,
        selection_dirty: false,
        hover_dirty: false,
        hovered: None,
        hover_applied: None,
        xray: HashSet::new(),
        clearance_targets: HashMap::new(),
        material_dirty: false,
        bounds: HashMap::new(),
        scene_aabb: None,
        bounds_dirty: false,
        isolate_restore: None,
        room_isolation: None,
        dimension_obstacles: None,
        dimension_labels: Vec::new(),
        dimension_label_uvs: Vec::new(),
        room_clip_ops: VecDeque::new(),
        spaces: Default::default(),
        room_clip_status: None,
        room_frame_bounds: None,
        virtual_hole_ops: VecDeque::new(),
        virtual_hole_receipts: Vec::new(),
        hole_labels: Vec::new(),
        hole_label_uvs: Vec::new(),
        look: ViewportLook::default(),
        theme_background: None,
        pixels_per_point: 1.0,
        selection_appearance: plant_ui::settings::SelectionAppearance {
            style: plant_ui::settings::SelectionStyle::Classic,
            ..default()
        },
        stats_enabled: false,
        stats: Default::default(),
        gpu: None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn focus_bounds_rotates_all_corners_and_rejects_invalid_input() {
        let (min, max) =
            super::scene_bounds_from_mm([1000., 2000., 3000.], [4000., 6000., 8000.]).unwrap();
        let scale = super::MODEL_SCALE;
        assert!(min.abs_diff_eq(
            bevy::prelude::Vec3::new(1000., 3000., -6000.) * scale,
            0.001
        ));
        assert!(max.abs_diff_eq(
            bevy::prelude::Vec3::new(4000., 8000., -2000.) * scale,
            0.001
        ));
        assert!(super::scene_bounds_from_mm([f32::NAN; 3], [1.; 3]).is_none());
        assert!(super::scene_bounds_from_mm([2.; 3], [1.; 3]).is_none());
    }

    use super::*;
    use aios_core::GeomInstQuery;
    use bevy::asset::AssetPlugin;
    use bevy::render::mesh::VertexAttributeValues;

    #[test]
    fn world_axes_are_opt_in_with_explicit_true_values_only() {
        for enabled in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(parse_world_axes_flag(Some(enabled)), "{enabled}");
        }
        for disabled in ["", "0", "false", "off", "no", "unexpected"] {
            assert!(!parse_world_axes_flag(Some(disabled)), "{disabled}");
        }
        assert!(!parse_world_axes_flag(None));
    }

    /// GPU 间接绘制缺省开，只有明确的否定值才关；认不出的值不悔改缺省。
    #[test]
    fn indirect_drawing_is_on_unless_explicitly_switched_off() {
        for off in ["0", "false", "FALSE", " off ", "no"] {
            assert!(!parse_indirect_draw_flag(Some(off)), "{off}");
        }
        for on in ["", "1", "true", "on", "unexpected"] {
            assert!(parse_indirect_draw_flag(Some(on)), "{on}");
        }
        assert!(parse_indirect_draw_flag(None));
    }

    #[test]
    fn invalid_tubi_fallback_line_is_dashed_from_connection_to_endpoint() {
        let mesh = invalid_tubi_fallback_line_mesh(1_000.0);
        assert_eq!(mesh.primitive_topology(), PrimitiveTopology::LineList);
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("fallback line must contain Float32x3 positions");
        };
        assert!(positions.len() > 2);
        assert_eq!(positions.first().unwrap(), &[0.0, 0.0, 0.0]);
        assert!((positions.last().unwrap()[2] - 1.0).abs() < 1.0e-6);
        for pair in positions.chunks_exact(2).collect::<Vec<_>>().windows(2) {
            assert!(pair[1][0][2] > pair[0][1][2], "dashes need a visible gap");
        }
    }

    #[test]
    fn dimension_projection_uses_visible_members_and_excludes_the_aggregate() {
        let mut view = test_view();
        let branch = RefU64(1);
        assert!(!view.has_model_bounds());
        for id in [branch, RefU64(2), RefU64(3)] {
            view.extend_model_bounds(id, Vec3::new(1., 2., -4.), Vec3::new(3., 6., -1.));
            view.render_states.insert(id, RenderState {
                visible: id != RefU64(3), mesh_total: 1, mesh_immediate: 0, mesh_loaded: 1, mesh_failed: 0,
            });
        }
        let p = view.dimension_projection(branch, [[0.;3], [700.;3]]);
        assert_eq!(p.obstacles_mm.as_slice(), &[[[100., 100., 200.], [300., 400., 600.]]]);
        assert!(Arc::ptr_eq(&p.obstacles_mm, &view.dimension_projection(branch, [[0.;3], [700.;3]]).obstacles_mm));
        record_applied_visibility(&mut view, vec![RefU64(2)], false);
        view.take_render_states();
        assert!(view.dimension_projection(branch, [[0.;3], [700.;3]]).obstacles_mm.is_empty());
    }

    /// 尺寸标注层的一批线段合进一个 LineList：每条两顶点、按毫米原样落进网格（换系交给
    /// 挂在实体上的装载变换），端点非有限的那条丢掉，一条都不剩就不建网格。
    #[test]
    fn dimension_lines_share_one_line_list_in_millimetres() {
        let batch = DimensionBatch {
            lines: vec![
                DimensionLine {
                    from: [0.0, 0.0, 0.0],
                    to: [1_000.0, 0.0, 0.0],
                },
                DimensionLine {
                    from: [f32::NAN, 0.0, 0.0],
                    to: [0.0, 1.0, 0.0],
                },
                DimensionLine {
                    from: [0.0, 500.0, 0.0],
                    to: [0.0, 500.0, 250.0],
                },
            ],
            labels: Vec::new(),
        };
        let mesh = dimension_line_mesh(&batch).expect("两条有限线段");
        assert_eq!(mesh.primitive_topology(), PrimitiveTopology::LineList);
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("尺寸标注线要有 Float32x3 位置");
        };
        assert_eq!(
            positions,
            &vec![
                [0.0, 0.0, 0.0],
                [1_000.0, 0.0, 0.0],
                [0.0, 500.0, 0.0],
                [0.0, 500.0, 250.0]
            ]
        );
        assert!(dimension_line_mesh(&DimensionBatch::default()).is_none());
        assert!(
            dimension_line_mesh(&DimensionBatch {
                lines: vec![DimensionLine {
                    from: [0.0; 3],
                    to: [f32::INFINITY, 0.0, 0.0],
                }],
                ..Default::default()
            })
            .is_none()
        );
    }

    /// 文字锚点先过装载变换再交给相机投影，与 `dimension_labels` 同长同序；非有限的锚点
    /// 直接 None，不拿 NaN 去问相机。NDC → 纹理 UV 把相机身后与裁剪外的筛掉，左上为原点。
    #[test]
    fn dimension_label_anchors_are_projected_through_the_scene_transform() {
        let labels = vec![
            DimensionLabel {
                anchor: [1000.0, 2000.0, 3000.0],
                text: "1000".into(),
            },
            DimensionLabel {
                anchor: [f32::NAN, 0.0, 0.0],
                text: "bad".into(),
            },
            DimensionLabel {
                anchor: [0.0; 3],
                text: "origin".into(),
            },
        ];
        let mut asked = Vec::new();
        let uvs = project_dimension_labels(&labels, |world| {
            asked.push(world);
            Some([world.x, world.y])
        });
        assert_eq!(uvs.len(), 3);
        assert_eq!(uvs[1], None);
        assert_eq!(asked.len(), 2, "NaN 锚点不该问到相机");
        // PDMS (1000, 2000, 3000) mm → 世界 (10, 30, -20)：Z-up 转 Y-up、1 单位 = 100 mm。
        assert!(
            asked[0].abs_diff_eq(Vec3::new(10.0, 30.0, -20.0), 1e-4),
            "{}",
            asked[0]
        );
        let uv = uvs[0].expect("投影结果原样带回");
        assert!(
            (uv[0] - 10.0).abs() < 1e-4 && (uv[1] - 30.0).abs() < 1e-4,
            "{uv:?}"
        );
        assert_eq!(uvs[2], Some([0.0, 0.0]));

        assert_eq!(
            ndc_to_texture_uv(Vec3::new(0.0, 0.0, 0.5)),
            Some([0.5, 0.5])
        );
        assert_eq!(
            ndc_to_texture_uv(Vec3::new(-1.0, 1.0, 0.5)),
            Some([0.0, 0.0])
        );
        assert_eq!(ndc_to_texture_uv(Vec3::new(0.0, 0.0, 1.5)), None);
        assert_eq!(ndc_to_texture_uv(Vec3::new(0.0, 0.0, -0.1)), None);
    }

    /// 尺寸标注层与模型几何过同一个装载变换：契约给的是 PDMS 毫米 Z-up，画到世界里得
    /// 与管子落在同一处。这里对着包围盒换算（它也走 `scene_transform`）互证一次。
    #[test]
    fn the_dimension_layer_shares_the_scene_transform_with_model_geometry() {
        let matrix = scene_transform().to_matrix();
        let point = matrix.transform_point3(Vec3::new(1000., 2000., 3000.));
        assert!(point.abs_diff_eq(Vec3::new(1000., 3000., -2000.) * MODEL_SCALE, 0.001));
        let (min, max) = scene_bounds_from_mm([1000., 2000., 3000.], [1000., 2000., 3000.])
            .expect("退化包围盒也算");
        assert!(min.abs_diff_eq(point, 0.001) && max.abs_diff_eq(point, 0.001));
    }

    #[test]
    fn material_state_is_xray_then_ce_then_highlight_then_base_for_refno_or_owner() {
        let refno = RefU64::from(42);
        let owner = RefU64::from(7);
        let mut view = test_view();
        let state = |view: &View3d| {
            material_state(
                &view.selected,
                view.primary,
                &view.xray,
                view.hovered,
                refno,
                owner,
            )
        };

        assert_eq!(state(&view), MaterialState::Base);
        view.set_selection(vec![owner], None);
        assert_eq!(
            state(&view),
            MaterialState::Highlight,
            "选中但不是主选中 = highlight"
        );
        view.set_selection(vec![owner], Some(owner));
        assert_eq!(state(&view), MaterialState::Ce, "owner 是主选中 = CE");
        view.xray.insert(refno);
        assert_eq!(
            state(&view),
            MaterialState::XraySelected,
            "X-Ray 命中且选中 = 穿透 + 黄，不是纯 X-Ray 蓝"
        );
        view.xray.clear();
        assert_eq!(state(&view), MaterialState::Ce, "撤掉 X-Ray 回到 CE");
        view.set_selection(vec![refno], Some(refno));
        assert_eq!(state(&view), MaterialState::Ce);
        view.set_selection(vec![refno, owner], Some(owner));
        assert_eq!(
            state(&view),
            MaterialState::Ce,
            "refno 与 owner 任一是主选中都算 CE"
        );
        view.set_selection(vec![refno, owner], None);
        assert_eq!(state(&view), MaterialState::Highlight);
        view.xray.insert(owner);
        assert_eq!(
            state(&view),
            MaterialState::XraySelected,
            "X-Ray 命中（owner 侧）且选中"
        );
        view.set_selection(Vec::new(), None);
        assert_eq!(state(&view), MaterialState::XRay, "只 X-Ray 没选中才是纯蓝");
    }

    /// 悬停预选（阶段四）：只落在未选中件上——选中件不被悬停色覆盖（同 plant3d-web 的
    /// `SelectionManager`）；命中按 refno 或 owner，与选中 / X-Ray 同一套命中口径。
    #[test]
    fn hover_only_paints_unselected_elements_and_matches_refno_or_owner() {
        let refno = RefU64::from(42);
        let owner = RefU64::from(7);
        let mut view = test_view();
        let state = |view: &View3d| {
            material_state(
                &view.selected,
                view.primary,
                &view.xray,
                view.hovered,
                refno,
                owner,
            )
        };

        assert_eq!(state(&view), MaterialState::Base, "没指着谁");
        view.hovered = Some(refno);
        assert_eq!(state(&view), MaterialState::Hover, "指着 = active");
        view.hovered = Some(owner);
        assert_eq!(state(&view), MaterialState::Hover, "owner 侧命中同样算");

        view.set_selection(vec![owner], None);
        assert_eq!(
            state(&view),
            MaterialState::Highlight,
            "选中件不被悬停色覆盖"
        );
        view.set_selection(vec![owner], Some(owner));
        assert_eq!(state(&view), MaterialState::Ce, "主选中也不被覆盖");
        view.set_selection(Vec::new(), None);
        view.xray.insert(refno);
        assert_eq!(
            state(&view),
            MaterialState::XRay,
            "X-Ray 压过悬停（悬停不是选中）"
        );
    }

    #[test]
    fn horizontal_orbit_matches_cad_drag_direction() {
        let focus = Vec3::ZERO;
        let mut camera = Transform::from_xyz(0.0, 0.0, 10.0);

        orbit_camera(&mut camera, focus, 20.0, 0.0);

        assert!(
            camera.translation.x < 0.0,
            "dragging right should orbit the camera toward -X, got {:?}",
            camera.translation
        );
    }

    #[test]
    fn orbit_camera_clamps_pitch_at_z_poles_and_never_inverts_camera_up() {
        let focus = Vec3::ZERO;
        let mut camera = Transform::from_xyz(0.0, 0.0, 10.0).looking_at(focus, Vec3::Y);

        orbit_camera(&mut camera, focus, 0.0, 2000.0);
        assert!(
            camera.up().y >= -1e-5 && camera.back().y > 0.999,
            "dragging past top pole should clamp at +Y: up={:?}, back={:?}",
            camera.up(),
            camera.back()
        );

        orbit_camera(&mut camera, focus, 0.0, -4000.0);
        assert!(
            camera.up().y >= -1e-5 && camera.back().y < -0.999,
            "dragging past bottom pole should clamp at -Y: up={:?}, back={:?}",
            camera.up(),
            camera.back()
        );

        let mut top_cam = Transform::from_xyz(0.0, 10.0, 0.0).looking_at(focus, Vec3::NEG_Z);
        orbit_camera(&mut top_cam, focus, 0.0, 200.0);
        assert!(
            top_cam.up().y >= -1e-5,
            "dragging past top pole from top view inverted camera up: {:?}",
            top_cam.up()
        );

        let mut top_cam_away = Transform::from_xyz(0.0, 10.0, 0.0).looking_at(focus, Vec3::NEG_Z);
        orbit_camera(&mut top_cam_away, focus, 0.0, -100.0);
        assert!(
            top_cam_away.up().y > 0.1,
            "dragging away from top pole should tilt cleanly: {:?}",
            top_cam_away.up()
        );

        let mut bottom_cam = Transform::from_xyz(0.0, -10.0, 0.0).looking_at(focus, Vec3::NEG_Z);
        orbit_camera(&mut bottom_cam, focus, 0.0, -200.0);
        assert!(
            bottom_cam.up().y >= -1e-5,
            "dragging past bottom pole from bottom view inverted camera up: {:?}",
            bottom_cam.up()
        );

        let mut bottom_cam_away =
            Transform::from_xyz(0.0, -10.0, 0.0).looking_at(focus, Vec3::NEG_Z);
        orbit_camera(&mut bottom_cam_away, focus, 0.0, 100.0);
        assert!(
            bottom_cam_away.up().y > 0.1,
            "dragging away from bottom pole should tilt cleanly: {:?}",
            bottom_cam_away.up()
        );
    }

    fn test_view() -> View3d {
        super::blank_view()
    }

    /// egui 正在采样的离屏纹理不能原地改尺寸：`Image::resize` 会让 wgpu 重建 GPU
    /// 纹理并丢掉旧内容，而窗口相机与离屏相机没有显式的渲染图依赖，窗口可能先把
    /// 这张尚未重画的空纹理采样出来，表现就是 dock 拖动时闪一下底色。
    #[test]
    fn resize_keeps_the_displayed_texture_alive_until_replacement_is_rendered() {
        let old_size = UVec2::new(320, 180);
        let wanted = UVec2::new(640, 360);
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<EguiUserTextures>()
            .init_resource::<ViewportResizeSync>();

        let old_image = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(viewport_image(old_size));
        let old_texture = app
            .world_mut()
            .resource_mut::<EguiUserTextures>()
            .add_image(EguiTextureHandle::Strong(old_image.clone()));
        let mut view = test_view();
        view.image = old_image.clone();
        view.texture = old_texture;
        view.size = old_size;
        view.pending_resize = Some((wanted, Instant::now() - RESIZE_DEBOUNCE));
        app.insert_resource(view).add_systems(Update, apply_resize);
        for _ in 0..2 {
            app.world_mut().spawn((
                Camera::default(),
                RenderTarget::Image(old_image.clone().into()),
                ViewportRenderCamera,
            ));
        }

        app.update();

        let view = app.world().resource::<View3d>();
        assert_eq!(view.image, old_image, "展示中的纹理句柄被提前换掉了");
        assert_eq!(view.texture, old_texture, "egui 提前采样了新纹理");
        assert_eq!(view.size, old_size, "展示尺寸在替代纹理就绪前就发布了");
        assert_eq!(
            app.world()
                .resource::<Assets<Image>>()
                .get(&old_image)
                .expect("展示纹理仍应存在")
                .size(),
            old_size,
            "展示中的纹理被原地 resize，旧画面已经丢失"
        );
        let (prepared_image, prepared_texture) = {
            let prepared = view
                .prepared_resize
                .as_ref()
                .expect("新目标应该已经开始预热");
            assert_eq!(prepared.size, wanted);
            (prepared.image.clone(), prepared.texture)
        };
        let camera_targets = {
            let world = app.world_mut();
            let mut targets = world.query_filtered::<&RenderTarget, With<ViewportRenderCamera>>();
            targets
                .iter(world)
                .map(|target| match target {
                    RenderTarget::Image(target) => target.handle.clone(),
                    other => panic!("离屏相机被改到了非 Image 目标：{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(camera_targets, vec![prepared_image.clone(); 2]);

        // 只过 Update 没有任何资格冒充“已经渲染”：显式回执到达前一直展示旧目标。
        app.update();
        assert_eq!(app.world().resource::<View3d>().image, old_image);
        app.world()
            .resource::<ViewportResizeSync>()
            .acknowledge_rendered();

        // 收到 render_system 后的代次回执才切换；旧目标仍多活一个渲染帧，避免上一份
        // egui paint job 或 render world 还引用它时 TextureId 被复用。
        app.update();
        let view = app.world().resource::<View3d>();
        assert_eq!(view.image, prepared_image);
        assert_eq!(view.texture, prepared_texture);
        assert_eq!(view.size, wanted);
        assert!(
            app.world()
                .resource::<Assets<Image>>()
                .get(&old_image)
                .is_some(),
            "刚发布新目标就回收了旧目标"
        );

        app.world()
            .resource::<ViewportResizeSync>()
            .acknowledge_rendered();
        app.update();
        assert!(
            app.world()
                .resource::<Assets<Image>>()
                .get(&old_image)
                .is_none(),
            "下一帧已经排空，旧目标仍未回收"
        );
    }

    #[test]
    fn resize_reversal_retargets_cameras_before_retiring_the_prepared_image() {
        let old_size = UVec2::new(320, 180);
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<EguiUserTextures>()
            .init_resource::<ViewportResizeSync>();
        let old_image = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(viewport_image(old_size));
        let old_texture = app
            .world_mut()
            .resource_mut::<EguiUserTextures>()
            .add_image(EguiTextureHandle::Strong(old_image.clone()));
        let mut view = test_view();
        view.image = old_image.clone();
        view.texture = old_texture;
        view.size = old_size;
        view.pending_resize = Some((UVec2::new(640, 360), Instant::now() - RESIZE_DEBOUNCE));
        app.insert_resource(view).add_systems(Update, apply_resize);
        let camera = app
            .world_mut()
            .spawn((
                Camera::default(),
                RenderTarget::Image(old_image.clone().into()),
                ViewportRenderCamera,
            ))
            .id();

        app.update();
        let prepared_image = app
            .world()
            .resource::<View3d>()
            .prepared_resize
            .as_ref()
            .expect("应该已经开始预热")
            .image
            .clone();
        app.world_mut()
            .resource_mut::<View3d>()
            .resize(old_size.to_array());
        app.update();

        let view = app.world().resource::<View3d>();
        assert_eq!(view.image, old_image);
        assert!(view.prepared_resize.is_none());
        let target = app
            .world()
            .entity(camera)
            .get::<RenderTarget>()
            .expect("相机");
        assert!(
            matches!(target, RenderTarget::Image(target) if target.handle == old_image),
            "取消预热后相机没有回到当前展示目标"
        );
        assert!(
            app.world()
                .resource::<Assets<Image>>()
                .get(&prepared_image)
                .is_some(),
            "取消当帧就删除了 render world 仍可能引用的预热目标"
        );

        app.world()
            .resource::<ViewportResizeSync>()
            .acknowledge_rendered();
        app.update();
        assert!(
            app.world()
                .resource::<Assets<Image>>()
                .get(&prepared_image)
                .is_none(),
            "相机回切并完成一帧后，取消的预热目标仍未回收"
        );
    }

    /// 档位表：1/2/5×10ⁿ 毫米，夹在格距上下限之内。
    /// 超采样倍数的推导表：E3D + SSAA 2×2 → 2，其余全是 1（SSAA 只服务 E3D 外观）。
    #[test]
    fn render_scale_follows_mode_and_anti_alias() {
        let mut look = ViewportLook::default();
        assert_eq!(render_scale_for(look, true), 2, "出厂 = E3D + SSAA 2×2");
        assert_eq!(
            render_scale_for(look, false),
            1,
            "跑不了后处理的设备留着 MSAA，不超采样"
        );
        look.aa = AntiAlias::Fxaa;
        assert_eq!(render_scale_for(look, true), 1);
        look.aa = AntiAlias::Off;
        assert_eq!(render_scale_for(look, true), 1);
        look.aa = AntiAlias::Ssaa2x2;
        look.mode = LookMode::Pbr;
        assert_eq!(
            render_scale_for(look, true),
            1,
            "PBR 外观维持 MSAA，不超采样"
        );
    }

    /// 没有选中件时，只在 E3D 外观且边线 / 伪阴影至少开一样时挂 prepass。两样都关时合成照跑。
    /// PBR 摘掉、MSAA 回 4×、后处理不提取。合成的超采样倍数跟相机此刻正画的图（`rendering_scale`），不跟目标值。
    #[test]
    fn the_prepass_follows_the_effect_toggles_and_the_post_follows_the_rendering_scale() {
        let mut app = App::new();
        app.init_resource::<SglLookDebugView>();
        let mut view = test_view();
        view.look = ViewportLook::default();
        view.render_scale = 2;
        view.image_scale = 1;
        app.insert_resource(view)
            .add_systems(Update, sync_camera_look);
        let camera = app
            .world_mut()
            .spawn((
                ViewCamera,
                Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
                GlobalTransform::default(),
                Projection::default(),
                Msaa::Sample4,
                SglLookPost::off(),
            ))
            .id();

        app.update();
        let entity = app.world().entity(camera);
        assert!(
            entity.contains::<NormalPrepass>(),
            "出厂预设两样都开，挂 prepass"
        );
        assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);
        let post = entity.get::<SglLookPost>().unwrap();
        assert!(post.active() && post.hlr_on() && post.ao_on());
        assert_eq!(
            post.ao_scale(),
            1,
            "新图还没开始预热：合成按相机正画的 1× 旧图算，不按目标值 2"
        );

        let mut look = ViewportLook::default();
        look.hlr = false;
        look.ao = false;
        app.world_mut().resource_mut::<View3d>().look = look;
        app.update();
        let entity = app.world().entity(camera);
        assert!(
            !entity.contains::<NormalPrepass>(),
            "legacy 口径没人读法线纹理，不挂 prepass"
        );
        let post = entity.get::<SglLookPost>().unwrap();
        assert!(
            post.active() && post.effects_off(),
            "合成（背景、超采样平均）照跑"
        );
        assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);

        look.ao = true;
        app.world_mut().resource_mut::<View3d>().look = look;
        app.update();
        assert!(
            app.world().entity(camera).contains::<NormalPrepass>(),
            "只开一样也要挂回来"
        );

        look.mode = LookMode::Pbr;
        app.world_mut().resource_mut::<View3d>().look = look;
        app.update();
        let entity = app.world().entity(camera);
        assert!(!entity.contains::<NormalPrepass>());
        assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Sample4);
        assert!(
            !entity.get::<SglLookPost>().unwrap().active(),
            "PBR 不提取，节点不跑"
        );
    }

    /// 拖动降画质的测试台：倍数回写 + 相机外观件，出厂 E3D 外观（2×2 超采样、伪阴影开），起手全画质。
    fn interaction_app(look: ViewportLook) -> (App, Entity) {
        let mut app = App::new();
        app.init_resource::<SglLookDebugView>()
            .insert_resource(OrbitCamera::default());
        let mut view = test_view();
        view.look = look;
        view.render_scale = render_scale_for(look, true);
        view.image_scale = view.render_scale;
        app.insert_resource(view).add_systems(
            Update,
            (update_interaction_quality, sync_camera_look).chain(),
        );
        let camera = app
            .world_mut()
            .spawn((
                ViewCamera,
                Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
                GlobalTransform::default(),
                Projection::default(),
                Msaa::Off,
                SglLookPost::off(),
            ))
            .id();
        app.update();
        (app, camera)
    }

    #[test]
    fn selected_opaque_meshes_can_request_visibility_without_edges_or_ao() {
        use plant_ui::settings::HiddenEdges;
        use selection_outline::SelectionOutline;

        let (mut app, camera) = interaction_app(ViewportLook {
            hlr: false,
            ao: false,
            ..default()
        });
        assert!(!app.world().entity(camera).contains::<NormalPrepass>());
        for (active, hidden_edges, needs_visibility) in [
            (true, HiddenEdges::Hidden, true),
            (true, HiddenEdges::Full, false),
            (true, HiddenEdges::Faded, true),
            (false, HiddenEdges::Faded, false),
        ] {
            app.world_mut().entity_mut(camera).insert(SelectionOutline {
                mask: default(),
                coverage: default(),
                colour: Color::WHITE,
                rim: Color::NONE,
                width_px: 2.0,
                hidden_edges,
                active,
            });
            app.update();
            assert_eq!(
                app.world().entity(camera).contains::<NormalPrepass>(),
                needs_visibility
            );
            assert!(post_of(&app, camera).effects_off());
        }
    }

    #[test]
    fn viewport_post_tracks_theme_changes_and_can_restore_e3d_gray() {
        let (mut app, camera) = interaction_app(ViewportLook::default());
        let initial = post_of(&app, camera);
        for (top, bottom) in [
            (
                egui::Color32::from_rgb(35, 47, 58),
                egui::Color32::from_rgb(14, 19, 24),
            ),
            (
                egui::Color32::from_rgb(220, 231, 242),
                egui::Color32::from_rgb(244, 247, 250),
            ),
        ] {
            app.world_mut()
                .resource_mut::<View3d>()
                .set_theme_background(Some((top, bottom)));
            app.update();
            assert!(post_of(&app, camera) == initial.with_background((srgb(top), srgb(bottom))));
        }
        app.world_mut()
            .resource_mut::<View3d>()
            .set_theme_background(None);
        app.update();
        assert!(post_of(&app, camera) == initial);
    }

    fn post_of(app: &App, camera: Entity) -> SglLookPost {
        *app.world().entity(camera).get::<SglLookPost>().unwrap()
    }

    fn gesture(app: &mut App, gesture: CameraGesture) {
        app.world_mut().resource_mut::<View3d>().camera(gesture);
    }

    /// 让保持期立刻到期，不在测试里真等 200ms。
    fn expire_interaction(app: &mut App) {
        let mut view = app.world_mut().resource_mut::<View3d>();
        if view.interacting_until.is_some() {
            view.interacting_until = Some(Instant::now() - Duration::from_millis(1));
        }
    }

    const BEGIN: CameraGesture = CameraGesture::Begin {
        motion: CameraMotion::Orbit,
        anchor: [0.5, 0.5],
    };

    /// 手势一开始就降：倍数 1、伪阴影关，边线与 prepass 照旧（不触发管线重编）。
    #[test]
    fn a_gesture_drops_supersampling_and_ao_but_keeps_the_edges() {
        let (mut app, camera) = interaction_app(ViewportLook::default());
        assert_eq!(app.world().resource::<View3d>().render_scale, 2);
        assert!(post_of(&app, camera).ao_on());

        gesture(&mut app, BEGIN);
        app.update();
        assert_eq!(app.world().resource::<View3d>().render_scale, 1);
        let post = post_of(&app, camera);
        assert!(!post.ao_on(), "拖动中伪阴影该暂停");
        assert!(post.hlr_on(), "边线保留");
        assert!(app.world().entity(camera).contains::<NormalPrepass>());
    }

    /// 按住拖着不放：每帧的 Drag 都续期；就算两次 Drag 之间超过保持期，只要还按着（`orbit.motion`）也不恢复。
    #[test]
    fn a_held_drag_stays_downgraded() {
        let (mut app, camera) = interaction_app(ViewportLook::default());
        gesture(&mut app, BEGIN);
        app.world_mut().resource_mut::<OrbitCamera>().motion = Some(CameraMotion::Orbit);
        for _ in 0..5 {
            gesture(&mut app, CameraGesture::Drag([3.0, 1.0]));
            app.update();
            assert_eq!(app.world().resource::<View3d>().render_scale, 1);
            assert!(!post_of(&app, camera).ao_on());
        }
        expire_interaction(&mut app);
        app.update();
        assert_eq!(
            app.world().resource::<View3d>().render_scale,
            1,
            "还按着就续期，不因为手停了一下就恢复"
        );
    }

    /// 松手后保持期内仍降级；过了保持期恢复 2× 与伪阴影，状态清掉。
    #[test]
    fn releasing_restores_full_quality_after_the_hold() {
        let (mut app, camera) = interaction_app(ViewportLook::default());
        gesture(&mut app, BEGIN);
        app.update();
        gesture(&mut app, CameraGesture::End);
        app.update();
        assert_eq!(
            app.world().resource::<View3d>().render_scale,
            1,
            "保持期内不恢复"
        );
        assert!(!post_of(&app, camera).ao_on());

        expire_interaction(&mut app);
        app.update();
        let view = app.world().resource::<View3d>();
        assert_eq!(view.render_scale, 2);
        assert!(view.interacting_until.is_none());
        assert!(post_of(&app, camera).ao_on(), "恢复后伪阴影回来");
    }

    /// 滚轮也算交互；外观本来就是 1× 的（PBR、FXAA）不受影响，恢复后也还是 1。
    #[test]
    fn looks_without_supersampling_are_unaffected() {
        let mut fxaa = ViewportLook::default();
        fxaa.aa = AntiAlias::Fxaa;
        let mut pbr = ViewportLook::default();
        pbr.mode = LookMode::Pbr;
        for look in [fxaa, pbr] {
            let (mut app, _) = interaction_app(look);
            gesture(
                &mut app,
                CameraGesture::Zoom {
                    amount: 10.0,
                    anchor: [0.5, 0.5],
                },
            );
            app.update();
            assert_eq!(app.world().resource::<View3d>().render_scale, 1);
            expire_interaction(&mut app);
            app.update();
            assert_eq!(app.world().resource::<View3d>().render_scale, 1);
        }
        let factory = ViewportLook::default();
        assert_eq!(effective_render_scale(factory, true, true), 1);
        assert_eq!(effective_render_scale(factory, true, false), 2);
        assert_eq!(effective_render_scale(factory, false, false), 1);
    }

    /// `PLANT_UI_DRAG_DOWNGRADE=0`：交互期间也保持全画质。
    #[test]
    fn a_disabled_drag_downgrade_never_drops_quality() {
        let (mut app, camera) = interaction_app(ViewportLook::default());
        app.world_mut().resource_mut::<View3d>().drag_downgrade = false;
        gesture(&mut app, BEGIN);
        app.update();
        gesture(&mut app, CameraGesture::Drag([3.0, 1.0]));
        app.update();
        let view = app.world().resource::<View3d>();
        assert_eq!(view.render_scale, 2);
        assert!(view.interacting_until.is_none());
        assert!(post_of(&app, camera).ao_on());
    }

    /// 交互中改外观：倍数仍压在 1，到期后才按新外观走。
    #[test]
    fn a_look_change_while_interacting_waits_for_the_hold() {
        let (mut app, _) = interaction_app(ViewportLook::default());
        gesture(&mut app, BEGIN);
        app.update();
        let mut look = ViewportLook::default();
        look.gradient = !look.gradient;
        let interacting = app.world().resource::<View3d>().interacting();
        assert_eq!(effective_render_scale(look, true, interacting), 1);
        app.world_mut().resource_mut::<View3d>().look = look;
        expire_interaction(&mut app);
        app.update();
        assert_eq!(app.world().resource::<View3d>().render_scale, 2);
    }

    /// 离屏图的物理尺寸是逻辑尺寸 × 倍数，但不超过设备的纹理边长上限：超采样下跨三块屏的窗只是那一轴打折，不炸。
    /// 没带初始数据：渲染目标不该往 GPU 传一块零。格式钉在 Bevy 查不到目标格式时的退路上（见
    /// `VIEWPORT_TEXTURE_FORMAT`）。
    #[test]
    fn the_offscreen_image_is_clamped_to_the_device_limit_and_carries_no_data() {
        assert_eq!(
            physical_size(UVec2::new(1463, 767), 2, 16384),
            UVec2::new(2926, 1534)
        );
        assert_eq!(
            physical_size(UVec2::new(11520, 2160), 2, 16384),
            UVec2::new(16384, 4320)
        );
        assert_eq!(
            physical_size(UVec2::new(16, 16), 1, 0),
            UVec2::new(16, 16),
            "上限再小也留一块最小图"
        );
        let image = viewport_image(UVec2::new(64, 32));
        assert!(image.data.is_none());
        assert_eq!(
            image.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb,
            "换成别的格式，改视口大小的那一帧就是一次 wgpu 校验错误，程序直接退出"
        );
        assert_eq!(image.texture_descriptor.size.width, 64);
        assert_eq!(image.texture_descriptor.size.height, 32);
        assert!(
            image
                .texture_descriptor
                .usage
                .contains(TextureUsages::RENDER_ATTACHMENT)
        );
    }

    /// 超采样倍数变了：逻辑尺寸不变，离屏图按 2× 重建，仍走「新图渲染完才换」；换完不会反复重建。
    #[test]
    fn changing_the_render_scale_rebuilds_the_offscreen_image_at_twice_the_size() {
        let size = UVec2::new(320, 180);
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<EguiUserTextures>()
            .init_resource::<ViewportResizeSync>();
        let old_image = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(viewport_image(size));
        let old_texture = app
            .world_mut()
            .resource_mut::<EguiUserTextures>()
            .add_image(EguiTextureHandle::Strong(old_image.clone()));
        let mut view = test_view();
        view.image = old_image.clone();
        view.texture = old_texture;
        view.size = size;
        view.render_scale = 2;
        assert_eq!(
            view.rendering_scale(),
            1,
            "还没开始重建，相机画的仍是 1× 的旧图"
        );
        app.insert_resource(view).add_systems(Update, apply_resize);
        app.world_mut().spawn((
            Camera::default(),
            RenderTarget::Image(old_image.clone().into()),
            ViewportRenderCamera,
        ));

        app.update();
        let view = app.world().resource::<View3d>();
        assert_eq!(view.size, size);
        assert_eq!(view.image, old_image, "新图渲染完之前不换");
        let prepared = view.prepared_resize.as_ref().expect("该开始预热 2× 的新图");
        assert_eq!((prepared.size, prepared.scale), (size, 2));
        assert_eq!(
            (view.image_scale, view.rendering_scale()),
            (1, 2),
            "预热期相机已指向 2× 的新图：合成按 2 做块平均，展示的仍是 1× 的旧图"
        );
        let prepared_image = prepared.image.clone();
        assert_eq!(
            app.world()
                .resource::<Assets<Image>>()
                .get(&prepared_image)
                .unwrap()
                .size(),
            size * 2,
            "物理尺寸 = 逻辑尺寸 × 2"
        );

        app.world()
            .resource::<ViewportResizeSync>()
            .acknowledge_rendered();
        app.update();
        let view = app.world().resource::<View3d>();
        assert_eq!(view.image, prepared_image);
        assert_eq!(view.size, size, "逻辑尺寸不变，绘制层不知道超采样");
        assert_eq!(view.image_scale, 2);
        assert_eq!(view.rendering_scale(), 2);

        app.update();
        assert!(
            app.world().resource::<View3d>().prepared_resize.is_none(),
            "倍数已一致，不该再重建"
        );
    }

    fn ladder_mm() -> Vec<f32> {
        (0..=6)
            .flat_map(|exp| {
                let decade = 10f32.powi(exp);
                [1.0, 2.0, 5.0].map(move |step| step * decade)
            })
            .filter(|mm| (GRID_MIN_MM..=GRID_MAX_MM).contains(mm))
            .collect()
    }

    #[test]
    fn every_grid_cell_is_a_round_real_length() {
        let ladder = ladder_mm();
        for step in 0..=400 {
            let dist = 10f32.powf(-2.0 + step as f32 * 0.03);
            let mm = grid_cell_mm(dist);
            assert!(
                ladder.iter().any(|rung| (rung - mm).abs() <= rung * 1e-4),
                "相机距离 {dist} 处格距 {mm} mm 不在 1/2/5×10ⁿ 档上"
            );
        }
    }

    #[test]
    fn the_grid_stays_between_a_millimetre_and_a_kilometre() {
        // 相机贴到构件表面，以及 `dist` 退化成 0：都落到下界，不会算出 0 或负数
        // 格距——那会让 `build_grid_mesh` 画出一堆重合线，也会把三轴缩成一点。
        assert_eq!(grid_cell_mm(0.0), GRID_MIN_MM);
        assert_eq!(grid_cell_mm(1e-6), GRID_MIN_MM);
        assert_eq!(grid_cell_mm(f32::MAX), GRID_MAX_MM);
    }

    #[test]
    fn pulling_the_camera_back_never_shrinks_the_grid() {
        let mut previous = 0.0;
        for step in 0..=300 {
            let dist = 10f32.powf(-1.0 + step as f32 * 0.04);
            let mm = grid_cell_mm(dist);
            assert!(mm >= previous, "距离 {dist} 处格距回缩：{previous} -> {mm}");
            previous = mm;
        }
    }

    /// 世界单位与毫米之间只有 `MODEL_SCALE` 一处换算。谁把网格或三轴那一边
    /// 改成另写的常数，这条就红——两个尺度各自漂移是本次要根治的病。
    #[test]
    fn world_units_and_millimetres_meet_at_one_conversion() {
        assert_eq!(MM_PER_WORLD * MODEL_SCALE, 1.0);
        for dist in [0.5f32, 5.0, 50.0, 500.0, 5_000.0] {
            assert_eq!(grid_level(dist), grid_cell_mm(dist) * MODEL_SCALE);
        }
    }

    /// 换到 1/2/5 阶梯不能把密度带跑偏。落档最多偏到相邻两档的几何中点，
    /// 视野里的格数因此稳定在十来格——这是「格距跟着相机走」的全部意义。
    #[test]
    fn the_cell_keeps_about_a_dozen_cells_across_the_view() {
        for step in 0..=285 {
            let dist = 10f32.powf(-0.7 + step as f32 * 0.02);
            let cells = dist / grid_level(dist);
            assert!(
                (GRID_CELLS_ACROSS / 2.0..=GRID_CELLS_ACROSS * 2.0).contains(&cells),
                "距离 {dist} 处视野里 {cells} 格，离 {GRID_CELLS_ACROSS} 太远"
            );
        }
    }

    #[test]
    fn framing_centers_and_keeps_the_camera_outside_the_model() {
        let mut orbit = OrbitCamera::default();
        let mut camera = Transform::from_xyz(4.0, 3.0, 5.0);
        let mut projection = Projection::Perspective(PerspectiveProjection::default());
        frame_bounds(
            Vec3::new(-2_000.0, -1_000.0, -3_000.0),
            Vec3::new(2_000.0, 1_000.0, 3_000.0),
            &mut orbit,
            &mut camera,
            &mut projection,
        );
        assert_eq!(orbit.focus, Vec3::ZERO);
        let radius = Vec3::new(4_000.0, 2_000.0, 6_000.0).length() * 0.5;
        assert!(camera.translation.length() > radius);
        let Projection::Perspective(projection) = projection else {
            unreachable!()
        };
        assert!(projection.far >= radius * 4.0);
        assert!(
            camera
                .forward()
                .dot((orbit.focus - camera.translation).normalize())
                > 0.999
        );
    }

    #[test]
    fn frame_bounds_preserves_elevated_view_direction_instead_of_looking_from_underneath() {
        let mut orbit = OrbitCamera::default();
        let mut camera = Transform::from_xyz(8.0, 6.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y);
        let expected_dir = camera.back().as_vec3();
        let mut projection = Projection::Perspective(PerspectiveProjection::default());

        let (r420_min, r420_max) =
            scene_bounds_from_mm([1518.0, -23304.0, 3650.0], [23391.0, 13421.0, 6750.0]).unwrap();
        frame_bounds(r420_min, r420_max, &mut orbit, &mut camera, &mut projection);
        assert!(
            camera.translation.y > orbit.focus.y,
            "R420 camera placed below focus: cam={:?}, focus={:?}",
            camera.translation,
            orbit.focus
        );
        assert!(camera.up().y > 0.0, "camera up inverted: {:?}", camera.up());
        assert!(
            camera.back().dot(expected_dir) > 0.999,
            "view direction drifted: back={:?}, expected={:?}",
            camera.back(),
            expected_dir
        );

        let (l582_min, l582_max) =
            scene_bounds_from_mm([-2950.0, 44050.0, -12750.0], [-250.0, 51250.0, -8750.0]).unwrap();
        frame_bounds(l582_min, l582_max, &mut orbit, &mut camera, &mut projection);
        assert!(
            camera.translation.y > orbit.focus.y,
            "L582 camera placed below focus: cam={:?}, focus={:?}",
            camera.translation,
            orbit.focus
        );
        assert!(camera.up().y > 0.0);

        let (high_min, high_max) =
            scene_bounds_from_mm([0.0, 0.0, 15000.0], [10000.0, 10000.0, 25000.0]).unwrap();
        frame_bounds(high_min, high_max, &mut orbit, &mut camera, &mut projection);
        assert!(
            camera.translation.y > orbit.focus.y,
            "high floor camera placed below focus after low room: cam={:?}, focus={:?}",
            camera.translation,
            orbit.focus
        );
        assert!(camera.up().y > 0.0);
    }

    #[test]
    fn frame_bounds_from_top_view_stays_finite_and_preserves_north_up() {
        let mut orbit = OrbitCamera::default();
        let mut camera = Transform::from_xyz(0.0, 10.0, 0.0).looking_at(Vec3::ZERO, Vec3::NEG_Z);
        let mut projection = Projection::Perspective(PerspectiveProjection::default());

        frame_bounds(
            Vec3::new(100.0, 50.0, -40.0),
            Vec3::new(120.0, 70.0, -20.0),
            &mut orbit,
            &mut camera,
            &mut projection,
        );

        assert!(camera.translation.is_finite());
        assert!(camera.rotation.is_finite());
        assert!(
            camera.back().dot(Vec3::Y) > 0.999,
            "top view lost +Y back: {:?}",
            camera.back()
        );
        assert!(
            camera.up().dot(Vec3::NEG_Z) > 0.999,
            "top view lost north (-Z) up: {:?}",
            camera.up()
        );
        assert!(camera.translation.y > orbit.focus.y);
    }

    #[test]
    fn initial_scene_frame_resets_underside_camera_to_e3d_front_right_top() {
        let mut orbit = OrbitCamera::default();
        let mut camera = Transform::from_xyz(0.0, -10.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        assert!(camera.back().y < 0.0);
        let mut projection = Projection::Perspective(PerspectiveProjection::default());

        frame_initial_scene_bounds(
            Vec3::new(10.0, 40.0, -30.0),
            Vec3::new(50.0, 80.0, 10.0),
            &mut orbit,
            &mut camera,
            &mut projection,
        );

        assert!(camera.translation.y > orbit.focus.y);
        assert!(camera.up().y > 0.0);
    }

    /// 并集缓存与直接遍历 `bounds` 求的并一致：增量扩、删（含 owner 盒）、清空、清空后再装。
    #[test]
    fn the_cached_scene_aabb_matches_a_fresh_union() {
        let mut view = test_view();
        let check = |view: &mut View3d, what: &str| {
            let fresh = union_of_bounds(&view.bounds);
            assert_eq!(view.scene_aabb(), fresh, "{what}");
        };
        check(&mut view, "空场景");
        assert_eq!(view.scene_aabb(), None);

        let (a, b, owner) = (RefU64::from(1), RefU64::from(2), RefU64::from(9));
        view.extend_model_bounds(a, Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
        view.extend_model_bounds(owner, Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
        view.extend_model_bounds(b, Vec3::new(5.0, -3.0, 2.0), Vec3::new(8.0, 4.0, 3.0));
        view.extend_model_bounds(owner, Vec3::new(5.0, -3.0, 2.0), Vec3::new(8.0, 4.0, 3.0));
        assert!(!view.bounds_dirty, "只扩不删时缓存跟着扩，不用重算");
        check(&mut view, "增量扩");

        view.remove_bounds(&HashSet::from([b]));
        assert!(view.bounds_dirty);
        check(&mut view, "删了 b，owner 盒还在");
        view.remove_bounds(&HashSet::from([owner]));
        check(&mut view, "owner 也删了，并集缩回 a");
        assert_eq!(
            view.scene_aabb(),
            Some((Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0)))
        );
        view.remove_bounds(&HashSet::from([RefU64::from(77)]));
        assert!(!view.bounds_dirty, "删一个不在账上的不该让缓存过期");

        view.clear_bounds();
        check(&mut view, "清空");
        view.extend_model_bounds(b, Vec3::splat(2.0), Vec3::splat(3.0));
        check(&mut view, "清空后再装");

        // 脏着的时候再扩：不能只扩旧缓存（旧缓存里还有删掉的盒子），读时要整体重算。
        view.extend_model_bounds(a, Vec3::splat(-10.0), Vec3::splat(-9.0));
        view.remove_bounds(&HashSet::from([a]));
        view.extend_model_bounds(owner, Vec3::splat(0.0), Vec3::splat(1.0));
        check(&mut view, "脏着又扩");
    }

    /// 改成吃并集盒之后，深度范围与旧实现（逐盒求并再算角点）一致。
    #[test]
    fn scene_depth_range_of_the_union_matches_the_per_box_version() {
        let mut bounds = HashMap::new();
        let boxes = [
            (Vec3::new(-2.0, -1.0, -3.0), Vec3::new(1.0, 2.0, 0.5)),
            (Vec3::new(4.0, 0.0, -8.0), Vec3::new(6.0, 3.0, -5.0)),
            (Vec3::new(-1.0, -4.0, 1.0), Vec3::new(0.0, -2.0, 2.0)),
        ];
        for (index, aabb) in boxes.into_iter().enumerate() {
            bounds.insert(RefU64::from(index as u64 + 1), aabb);
        }
        let camera = GlobalTransform::from(
            Transform::from_xyz(3.0, 4.0, 12.0).looking_at(Vec3::ZERO, Vec3::Y),
        );
        let projection = Projection::default();
        // 旧实现原样留在测试里当参照。
        let old = |bounds: &HashMap<RefU64, (Vec3, Vec3)>| {
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for (lo, hi) in bounds.values() {
                min = min.min(*lo);
                max = max.max(*hi);
            }
            if !min.is_finite() || !max.is_finite() {
                return None;
            }
            let near = match &projection {
                Projection::Perspective(perspective) => perspective.near,
                Projection::Orthographic(orthographic) => orthographic.near,
                _ => 0.0,
            };
            eye_depth_range(min, max, &camera.to_matrix().inverse(), near)
        };
        let new = |bounds: &HashMap<RefU64, (Vec3, Vec3)>| {
            union_of_bounds(bounds)
                .and_then(|(min, max)| scene_depth_range(min, max, &camera, &projection))
        };
        assert!(old(&bounds).is_some());
        assert_eq!(new(&bounds), old(&bounds));
        let empty = HashMap::new();
        assert_eq!(new(&empty), None);
        assert_eq!(old(&empty), None);
    }

    #[test]
    fn owner_bounds_cover_all_child_models() {
        let owner = RefU64::from(42);
        let mut bounds = HashMap::new();
        extend_bounds(
            &mut bounds,
            owner,
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(4.0, 5.0, 6.0),
        );
        extend_bounds(
            &mut bounds,
            owner,
            Vec3::new(-2.0, 3.0, 2.0),
            Vec3::new(3.0, 8.0, 9.0),
        );
        assert_eq!(
            bounds[&owner],
            (Vec3::new(-2.0, 2.0, 2.0), Vec3::new(4.0, 8.0, 9.0))
        );
    }

    #[test]
    fn incremental_batches_keep_the_existing_scene_and_last_visibility_wins() {
        assert!(ModelBatch::Replace(Vec::new()).clears_scene());
        assert!(!ModelBatch::Append {
            models: Vec::new(),
            frame_if_empty: true,
        }
        .clears_scene());

        let target = RefU64::from(42);
        let mut desired = HashMap::new();
        record_model_visibility(
            &ModelAction::SetVisible {
                refnos: vec![target],
                visible: true,
            },
            &mut desired,
        );
        record_model_visibility(
            &ModelAction::SetVisible {
                refnos: vec![target],
                visible: false,
            },
            &mut desired,
        );
        assert_eq!(desired.get(&target), Some(&false));
    }

    #[test]
    fn unloading_a_model_forgets_its_render_and_interaction_state() {
        let removed = RefU64::from(42);
        let kept = RefU64::from(43);
        let mut view = test_view();
        for refno in [removed, kept] {
            view.desired_visibility.insert(refno, true);
            view.render_states.insert(
                refno,
                RenderState {
                    visible: true,
                    mesh_total: 1,
                    mesh_immediate: 0,
                    mesh_loaded: 1,
                    mesh_failed: 0,
                },
            );
            view.render_dirty.insert(refno);
            view.bounds.insert(refno, (Vec3::ZERO, Vec3::ONE));
            view.selected.insert(refno);
            view.xray.insert(refno);
        }
        // 悬停指向「要被卸掉的那一个」，与保留件分开：卸掉之后这两笔账都得忘干净。
        view.hovered = Some(removed);
        view.hover_applied = Some(removed);
        view.isolate_restore = Some(HashMap::from([
            ((removed, Entity::PLACEHOLDER), true),
            ((kept, Entity::PLACEHOLDER), false),
        ]));

        record_model_visibility(
            &ModelAction::Unload {
                refnos: vec![removed],
            },
            &mut view.desired_visibility,
        );
        forget_model_state(&mut view, &HashSet::from([removed]));

        assert!(!view.desired_visibility.contains_key(&removed));
        assert!(!view.render_states.contains_key(&removed));
        assert!(!view.render_dirty.contains(&removed));
        assert!(!view.bounds.contains_key(&removed));
        assert!(!view.selected.contains(&removed));
        assert!(!view.xray.contains(&removed));
        assert_eq!(view.hovered, None, "卸掉的构件不该还挂着悬停");
        assert_eq!(view.hover_applied, None, "增量刷的旧目标一起忘");
        assert!(
            !view
                .isolate_restore
                .as_ref()
                .unwrap()
                .contains_key(&(removed, Entity::PLACEHOLDER))
        );
        assert!(view.render_states.contains_key(&kept));
        assert!(view.selected.contains(&kept));
        assert!(view.selection_dirty);
        assert!(view.material_dirty);
    }

    #[test]
    fn only_a_batch_into_an_empty_scene_frames_the_camera() {
        let batch = ModelBatch::Replace(Vec::new());
        assert!(should_frame_batch(&batch, true));
        // 整场替换不取景：取回工作清场重装要回到取回前的样子，相机也算在内。
        assert!(!should_frame_batch(&batch, false));
    }

    #[test]
    fn a_deferred_append_preserves_the_camera_unless_a_normal_load_joins() {
        let mut view = test_view();
        let branch = RefU64(11);
        view.append_with_initial_frame(vec![test_model(branch, branch)], false);
        assert!(!should_frame_batch(view.pending_models.front().unwrap(), true));
        view.append(vec![test_model(RefU64(12), branch)]);
        assert_eq!(view.pending_models.len(), 1);
        let batch = view.pending_models.front().unwrap();
        assert!(should_frame_batch(batch, true));
        assert!(!should_frame_batch(batch, false));
    }

    fn test_model(refno: RefU64, owner: RefU64) -> ModelRecord {
        GeomInstQuery {
            refno: refno.into(),
            old_refno: None,
            owner: owner.into(),
            world_aabb: aios_core::basic::aabb::ParryAabb::default().0,
            world_trans: Transform::IDENTITY,
            insts: Vec::new(),
            has_neg: false,
            generic: "PIPE".into(),
            pts: None,
            date: None,
        }
        .into()
    }
    #[test]
    fn ranked_queue_survives_stop_and_refresh_with_repeated_tube_ids() {
        let mut view = test_view();
        let bran = RefU64(401);
        let other = RefU64(402);
        view.load_tracker.priority = true;
        view.load_tracker.scheduling = true;
        view.load((0..1001).map(|i| test_tube(bran,i)).collect());
        let mut app = load_models_app(view);
        app.add_systems(Update, update_mesh_progress.after(load_models));
        app.update();
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            assert!(!view.take_mesh_progress().unwrap().finished());
            assert!(!view.precise_ready(&[bran]));
            assert!(view.take_render_states().is_empty());
            view.refresh(vec![bran], vec![test_tube(other,7)]);
        }
        for _ in 0..4 { app.update(); }
        let world = app.world_mut();
        let segments: Vec<_> = world.query::<&TubeSegmentRoot>().iter(world)
            .map(|r|r.0.ordinal).collect();
        assert_eq!(segments, [7]);
        let mut view = world.resource_mut::<View3d>();
        assert!(view.precise_ready(&[other]));
        assert!(!view.precise_ready(&[bran]));
        view.append((0..1001).map(|i|test_tube(bran,i)).collect());
        app.update();
        let mut view = app.world_mut().resource_mut::<View3d>();
        assert_eq!(view.stop_scene_load(),[bran]);
        assert!(view.precise_ready(&[other]));
        assert!(view.pending_models.is_empty());
    }

    #[test]
    fn queue_keeps_coincident_tubes_and_prunes_only_unloaded_records() {
        let mut view = test_view();
        let a = RefU64(41);
        let b = RefU64(42);
        let mut q = VecDeque::from([test_tube(a, 1), test_tube(a, 2), test_tube(b, 3)]);
        let one = scene_load::take_slice(&mut q, 1);
        assert_eq!(one[0].tube.as_ref().unwrap().ordinal, 1);
        view.pending_models.push_back(ModelBatch::Continue(q));
        view.reconcile_queued();
        assert_eq!(view.load_tracker.reserved.len(), 2);
        view.model(ModelAction::Unload { refnos: vec![b] });
        assert_eq!(view.load_tracker.reserved.len(), 1);
        assert!(view.load_tracker.reserved.contains_key(&a));
        assert_eq!(
            view.pending_models.pop_front().unwrap().into_models()[0]
                .tube
                .as_ref()
                .unwrap()
                .ordinal,
            2
        );
    }

    #[test]
    fn visible_mark_requires_a_real_model_on_an_active_camera_and_a_render_receipt() {
        use bevy::camera::visibility::VisibleEntities;
        let mut app = App::new();
        let mut view = test_view();
        let id = RefU64(17);
        view.load_tracker.timing = true;
        view.mesh_progress = Some(begin_mesh_progress(1));
        view.render_dirty.insert(id);
        view.render_states.insert(
            id,
            RenderState {
                visible: true,
                mesh_total: 1,
                mesh_immediate: 0,
                mesh_loaded: 1,
                mesh_failed: 0,
            },
        );
        let handle = Handle::<Mesh>::default();
        let model = app
            .world_mut()
            .spawn((
                ModelMesh {
                    refno: id,
                    owner: id,
                    colour: [255; 4],
                    line: false,
                    room_shell: false,
                },
                Mesh3d(handle.clone()),
            ))
            .id();
        view.load_tracker.candidates.insert(model, handle.id());
        let mut visible = VisibleEntities::default();
        visible
            .get_mut(std::any::TypeId::of::<Mesh3d>())
            .push(model);
        let camera = app
            .world_mut()
            .spawn((ViewCamera, Camera::default(), visible))
            .id();
        app.insert_resource(view)
            .init_resource::<scene_upload::Uploads>()
            .add_systems(Update, scene_load::observe_visible);
        app.update();
        assert!(
            app.world()
                .resource::<View3d>()
                .scene_counters()
                .visible_ready_at
                .is_none()
        );
        app.world_mut()
            .resource_mut::<scene_upload::Uploads>()
            .prepared
            .insert(handle.id());
        app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = false;
        app.update();
        assert!(
            app.world()
                .resource::<View3d>()
                .scene_counters()
                .visible_ready_at
                .is_none()
        );
        app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = true;
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.mesh_progress = Some(begin_mesh_progress(0));
            assert_eq!(view.take_render_states().len(), 1);
            assert!(view.take_mesh_progress().unwrap().finished());
            assert!(view.mesh_progress.is_none());
        }
        app.update();
        let view = app.world().resource::<View3d>();
        assert!(view.scene_counters().visible_ready_at.is_some());
        assert!(view.load_tracker.candidates.is_empty());
    }

    #[test]
    fn integration_many_tube_segments_finish_once_across_frames() {
        let mut app = App::new();
        let mut view = test_view();
        view.load_tracker.scheduling = true;
        let bran = RefU64(17);
        view.load((0..1001).map(|n| test_tube(bran, n)).collect());
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Mesh>()
            .insert_resource(view)
            .insert_resource(OrbitCamera {
                focus: Vec3::ZERO,
                motion: None,
                anim: None,
            })
            .add_systems(Update, (load_models, update_mesh_progress).chain());
        let mut complete = 0;
        for _ in 0..1002 {
            app.update();
            let mut view = app.world_mut().resource_mut::<View3d>();
            let finished = view.take_mesh_progress().is_some_and(|p| p.finished());
            complete += usize::from(finished);
            if complete > 0 {
                break;
            }
            if complete == 0 {
                assert!(view.take_render_states().is_empty());
            }
        }
        let world = app.world_mut();
        assert_eq!(world.query::<&TubeSegmentRoot>().iter(world).count(), 1001);
        assert_eq!(complete, 1);
        assert_eq!(world.resource_mut::<View3d>().take_render_states().len(), 1);
    }

    #[test]
    fn scheduled_instances_drain_without_early_completion() {
        let mut view = test_view();
        let id = RefU64::from(17);
        view.load_tracker.reserved.insert(id, 1);
        view.load_tracker.remaining_instances = 1;
        view.mesh_progress = Some(begin_mesh_progress(0));
        view.render_states.insert(
            id,
            RenderState {
                visible: true,
                mesh_total: 1,
                mesh_immediate: 1,
                mesh_loaded: 1,
                mesh_failed: 0,
            },
        );
        view.render_dirty.insert(id);
        assert!(view.take_render_states().is_empty());
        assert!(!view.precise_ready(&[id]));
        assert!(!view.take_mesh_progress().unwrap().finished());
        view.load_tracker.reserved.clear();
        view.load_tracker.remaining_instances = 0;
        assert!(view.precise_ready(&[id]));
        assert_eq!(view.take_render_states().len(), 1);
        assert!(view.take_mesh_progress().unwrap().finished());
        assert!(view.take_mesh_progress().is_none());
    }

    #[test]
    fn stop_does_not_unload_an_already_completed_reference() {
        let mut view = test_view();
        let old = RefU64::from(71);
        let next = RefU64::from(72);
        view.render_states.insert(
            old,
            RenderState {
                visible: true,
                mesh_total: 1,
                mesh_immediate: 1,
                mesh_loaded: 1,
                mesh_failed: 0,
            },
        );
        view.append(vec![test_model(next, next)]);
        assert_eq!(view.stop_scene_load(), vec![next]);
        assert!(view.pending_models.is_empty());
        assert!(view.precise_ready(&[old]));
    }

    /// 一条带身份的直段记录（服务供数的 `generic = TUBI`，refno = 所属 BRAN）。
    fn test_tube(bran: RefU64, ordinal: u32) -> ModelRecord {
        let mut record = test_model(bran, bran);
        record.model.generic = "TUBI".into();
        record.tube = Some(TubeSegment {
            ordinal,
            from: "9001_1010".into(),
            to: "9001_1011".into(),
        });
        record
    }

    /// 逐段眼睛（ADR-0033 阶段四）：带身份的直段根出生就挂 [`TubeSegmentRoot`]，它的 `Visibility`
    /// 一变就进逐段账；回执按 BRAN 整份、按 (ordinal, from, to) 排，等这根的网格有了结果才发；没带
    /// 身份的记录不上账；卸掉这根就连账一起忘。
    #[test]
    fn tube_roots_carry_their_segment_and_report_per_segment_visibility() {
        let bran = RefU64::from(1010);
        let other = RefU64::from(1);
        let mut view = test_view();
        view.append(vec![
            test_tube(bran, 1),
            test_tube(bran, 0),
            test_model(other, other),
        ]);
        let mut app = load_models_app(view);
        app.add_systems(Update, track_tube_segments.after(load_models));
        app.world_mut()
            .spawn((Transform::default(), Visibility::Visible, SceneRoot));
        app.update();
        app.update();

        let tagged: Vec<(RefU64, u32)> = {
            let world = app.world_mut();
            world
                .query::<(&ModelRoot, &TubeSegmentRoot)>()
                .iter(world)
                .map(|(root, segment)| (root.refno, segment.0.ordinal))
                .collect()
        };
        assert_eq!(tagged.len(), 2, "只有带身份的两根挂身份：{tagged:?}");
        assert!(tagged.iter().all(|(refno, _)| *refno == bran));

        let mut view = app.world_mut().resource_mut::<View3d>();
        let states = view.take_tube_render_states();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].bran, bran);
        let ordinals: Vec<(u32, bool)> = states[0]
            .segments
            .iter()
            .map(|(segment, visible)| (segment.ordinal, *visible))
            .collect();
        assert_eq!(ordinals, vec![(0, true), (1, true)]);
        assert!(
            view.take_tube_render_states().is_empty(),
            "取过一次就不再重发"
        );
        assert!(!view.tube_states.contains_key(&other));

        // 还在装网格的根不先发：账改了也留到 settled 之后。
        view.tube_dirty.insert(bran);
        view.render_states.get_mut(&bran).unwrap().mesh_total += 1;
        assert!(view.take_tube_render_states().is_empty());
        assert!(view.tube_dirty.contains(&bran));
        view.render_states.get_mut(&bran).unwrap().mesh_total -= 1;
        assert_eq!(view.take_tube_render_states().len(), 1);

        // 整根卸掉：逐段账一起忘。
        view.tube_dirty.insert(bran);
        forget_model_state(&mut view, &HashSet::from([bran]));
        assert!(!view.tube_states.contains_key(&bran));
        assert!(view.take_tube_render_states().is_empty());
    }

    /// 逼真直段根的 Visibility 被改（不管是哪条指令改的），逐段账跟着翻。
    #[test]
    fn a_tube_root_visibility_change_lands_in_the_per_segment_account() {
        let bran = RefU64::from(1010);
        let mut view = test_view();
        view.append(vec![test_tube(bran, 0), test_tube(bran, 1)]);
        let mut app = load_models_app(view);
        app.add_systems(Update, track_tube_segments.after(load_models));
        app.world_mut()
            .spawn((Transform::default(), Visibility::Visible, SceneRoot));
        app.update();
        app.update();
        app.world_mut()
            .resource_mut::<View3d>()
            .take_tube_render_states();

        {
            let world = app.world_mut();
            let hidden: Vec<Entity> = world
                .query::<(Entity, &TubeSegmentRoot)>()
                .iter(world)
                .filter(|(_, segment)| segment.0.ordinal == 1)
                .map(|(entity, _)| entity)
                .collect();
            assert_eq!(hidden.len(), 1);
            *world.get_mut::<Visibility>(hidden[0]).unwrap() = Visibility::Hidden;
        }
        app.update();

        let states = app
            .world_mut()
            .resource_mut::<View3d>()
            .take_tube_render_states();
        let ordinals: Vec<(u32, bool)> = states[0]
            .segments
            .iter()
            .map(|(segment, visible)| (segment.ordinal, *visible))
            .collect();
        assert_eq!(ordinals, vec![(0, true), (1, false)]);
    }

    #[test]
    fn isolation_restores_each_straight_segment_and_the_branch_receipt() {
        let branch = RefU64::from(1010);
        let mut view = test_view();
        view.append(vec![test_tube(branch, 0), test_tube(branch, 1)]);
        let mut app = load_models_app(view);
        app.world_mut()
            .spawn((Transform::default(), Visibility::Visible, SceneRoot));
        app.update();
        let camera = app
            .world_mut()
            .query_filtered::<Entity, With<ViewCamera>>()
            .single(app.world())
            .unwrap();
        app.world_mut()
            .entity_mut(camera)
            .insert((Camera::default(), GlobalTransform::default()));
        app.insert_resource(GridState {
            level: 0.0,
            color: DEFAULT_GRID,
            rebuild: false,
        })
        .insert_resource(DimensionMaterial(Handle::default()))
        .add_systems(
            Update,
            (apply_commands, track_tube_segments)
                .chain()
                .after(load_models),
        );
        let segment = test_tube(branch, 1).tube.unwrap();
        let mut send = |action| {
            app.world_mut().resource_mut::<View3d>().model(action);
            app.update();
            let mut view = app.world_mut().resource_mut::<View3d>();
            let mut states = view.take_tube_render_states();
            assert_eq!(states.len(), 1);
            let segments = states.remove(0).segments;
            let visible = view.render_states.get(&branch).unwrap().visible;
            (
                visible,
                segments
                    .iter()
                    .map(|(s, v)| (s.ordinal, *v))
                    .collect::<Vec<_>>(),
            )
        };
        let partial = (true, vec![(0, true), (1, false)]);
        assert_eq!(
            send(ModelAction::SetTubeSegmentsVisible {
                bran: branch,
                segments: vec![segment],
                visible: false,
            }),
            partial
        );
        assert_eq!(
            send(ModelAction::Isolate {
                refnos: vec![RefU64(123)],
                matching: plant_ui::IsolateMatching::Exact,
            }),
            (false, vec![(0, false), (1, false)])
        );
        assert_eq!(send(ModelAction::ExitIsolate), partial);
        assert_eq!(
            send(ModelAction::HideAll),
            (false, vec![(0, false), (1, false)])
        );
        assert_eq!(
            send(ModelAction::ShowAll),
            (true, vec![(0, true), (1, true)])
        );
    }

    fn spawn_model_root(app: &mut App, refno: RefU64, owner: RefU64) -> Entity {
        app.world_mut()
            .spawn((
                Transform::default(),
                Visibility::Visible,
                ModelRoot { refno, owner },
            ))
            .id()
    }

    fn model_roots(app: &mut App, refno: RefU64) -> Vec<Entity> {
        let world = app.world_mut();
        world
            .query::<(Entity, &ModelRoot)>()
            .iter(world)
            .filter(|(_, root)| root.refno == refno)
            .map(|(entity, _)| entity)
            .collect()
    }

    #[test]
    fn a_refresh_drops_pending_copies_of_the_stale_roots() {
        let branch = RefU64::from(66459);
        let cap = RefU64::from(66460);
        let other = RefU64::from(1);
        let mut view = test_view();
        view.append(vec![test_model(cap, branch), test_model(other, other)]);
        view.refresh(vec![branch, cap], vec![test_model(cap, branch)]);

        let batches: Vec<Vec<RefU64>> = view
            .pending_models
            .drain(..)
            .map(|batch| {
                batch
                    .into_models()
                    .iter()
                    .map(|model| model.refno.refno())
                    .collect()
            })
            .collect();
        assert_eq!(batches, vec![vec![other], vec![cap]]);
    }

    /// 重新生成之后的换装：旧根卸掉、新根装上，不相干的根不动。拆成 `Unload` 加 `append`
    /// 时旧的卸了、新的没上，三维里整根 BRAN 消失（2026-10-10 本机验收）。
    #[test]
    fn a_refresh_swaps_the_stale_roots_for_the_new_models() {
        let branch = RefU64::from(66459);
        let cap = RefU64::from(66460);
        let other = RefU64::from(1);
        let mut view = test_view();
        view.refresh(
            vec![branch, cap],
            vec![test_model(branch, branch), test_model(cap, branch)],
        );
        let mut app = load_models_app(view);
        app.world_mut()
            .spawn((Transform::default(), Visibility::Visible, SceneRoot));
        let old_branch = spawn_model_root(&mut app, branch, branch);
        let old_cap = spawn_model_root(&mut app, cap, branch);
        let kept = spawn_model_root(&mut app, other, other);

        app.update();

        for (refno, old) in [(branch, old_branch), (cap, old_cap)] {
            let roots = model_roots(&mut app, refno);
            assert_eq!(roots.len(), 1, "{refno:?} 应只剩重算后的那一根：{roots:?}");
            assert_ne!(roots[0], old, "{refno:?} 的旧根应已卸掉");
        }
        assert_eq!(model_roots(&mut app, other), vec![kept]);
    }

    #[test]
    fn incremental_load_system_keeps_the_existing_scene_root() {
        let mut view = test_view();
        view.pending_models.push_back(ModelBatch::Append {
            models: Vec::new(),
            frame_if_empty: true,
        });
        let mut app = load_models_app(view);
        let existing = app
            .world_mut()
            .spawn((Transform::default(), Visibility::Visible, SceneRoot))
            .id();

        app.update();

        assert!(app.world().entity(existing).contains::<SceneRoot>());
    }

    /// 只挂 `load_models` 的最小应用，外加取景要用的那台相机。
    fn load_models_app(view: View3d) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .insert_resource(view)
            .insert_resource(OrbitCamera::default())
            .insert_resource(XRayMaterial(Handle::default()))
            .insert_resource(Assets::<StandardMaterial>::default())
            .add_systems(Update, load_models);
        app.world_mut().spawn((
            Transform::default(),
            Projection::Perspective(PerspectiveProjection::default()),
            ViewCamera,
        ));
        app
    }

    #[test]
    fn incremental_batches_and_cancel_preserve_the_lod_scene_epoch() {
        let mut app = load_models_app(test_view());
        let epoch = |app: &App| app.world().resource::<View3d>().load_tracker.scene_epoch;
        let row = |id| test_model(RefU64(id), RefU64(20));
        let initial = epoch(&app);
        app.world_mut().resource_mut::<View3d>().load(vec![row(21)]);
        app.update();
        let loaded = epoch(&app);
        assert_ne!(loaded, initial);
        app.world_mut().resource_mut::<View3d>().stop_scene_load();
        assert_eq!(epoch(&app), loaded);
        let progress = app.world().resource::<View3d>().scene_counters().generation;
        app.world_mut().resource_mut::<View3d>().append(vec![row(22)]);
        app.update();
        assert_eq!(epoch(&app), loaded);
        assert_ne!(
            app.world().resource::<View3d>().scene_counters().generation,
            progress
        );
        app.world_mut().resource_mut::<View3d>().load(vec![row(23)]);
        app.update();
        assert_ne!(epoch(&app), loaded);
    }

    #[test]
    fn adaptive_lod_survives_queued_append_refresh_and_cancel_but_not_replace() {
        #[cfg(not(target_arch = "wasm32"))]
        let _root = mesh_source::tests::root_guard();
        use bevy::picking::mesh_picking::ray_cast::SimplifiedMesh;

        let mut view = test_view();
        view.size = UVec2::splat(800);
        view.pixels_per_point = 1.;
        view.look.mode = LookMode::E3d;
        view.clip_from_world = bevy::math::proj::orthographic(-90., 90., -90., 90., 100., 0.01);
        let mut app = load_models_app(view);
        app.init_resource::<room_clip::RoomClip>()
            .init_resource::<virtual_hole::HolePreview>()
            .insert_resource(mesh_lod::DisplayMeshes::for_test("lod=adaptive"))
            .add_systems(PostUpdate, mesh_lod::select);
        let row = |id| test_model(RefU64(id), RefU64(id));
        app.world_mut().resource_mut::<View3d>().load(vec![row(21)]);
        app.update();
        let fine = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Sphere::new(1.).mesh().uv(32, 24));
        let current_root = |app: &mut App| {
            let world = app.world_mut();
            world
                .query_filtered::<Entity, With<SceneRoot>>()
                .single(world)
                .unwrap()
        };
        let populate = |app: &mut App, count: usize| {
            let root = current_root(app);
            (0..count)
                .map(|_| {
                    app.world_mut()
                        .spawn((
                            ChildOf(root),
                            mesh_lod::DisplayMesh::new(fine.clone()),
                            Mesh3d(fine.clone()),
                            GlobalTransform::from_translation(Vec3::new(0., 0., -15.)),
                            InheritedVisibility::VISIBLE,
                        ))
                        .id()
                })
                .collect::<Vec<_>>()
        };
        let root = current_root(&mut app);
        let entities = populate(&mut app, 8192);
        let shown = |app: &App, e| app.world().get::<Mesh3d>(e).unwrap().0.id();
        app.update();
        let first = entities[0];
        let proxy = shown(&app, first);
        assert_ne!(proxy, fine.id());
        app.world_mut()
            .entity_mut(entities[8191])
            .insert(InheritedVisibility::HIDDEN);
        app.update();
        assert_eq!(shown(&app, first), proxy);
        let camera = |app: &mut App| {
            let world = app.world_mut();
            *world
                .query_filtered::<&Transform, With<ViewCamera>>()
                .single(world)
                .unwrap()
        };
        let pose = camera(&mut app);
        app.world_mut().resource_mut::<View3d>().stop_scene_load();
        app.world_mut()
            .resource_mut::<View3d>()
            .append(vec![row(22)]);
        app.update();
        let old = model_roots(&mut app, RefU64(22));
        assert_eq!(old.len(), 1);
        assert_eq!(shown(&app, first), proxy);
        app.world_mut()
            .resource_mut::<View3d>()
            .refresh(vec![RefU64(22)], vec![row(22)]);
        app.update();
        assert_ne!(model_roots(&mut app, RefU64(22)), old);
        assert_eq!(current_root(&mut app), root);
        assert_eq!(camera(&mut app), pose);
        assert_eq!(shown(&app, first), proxy);
        app.world_mut()
            .resource_mut::<View3d>()
            .append(vec![row(23)]);
        assert!(
            app.world_mut()
                .resource_mut::<View3d>()
                .stop_scene_load()
                .contains(&RefU64(23))
        );
        app.update();
        assert!(model_roots(&mut app, RefU64(23)).is_empty());
        assert_eq!(shown(&app, first), proxy);
        assert_eq!(
            app.world().get::<SimplifiedMesh>(first).unwrap().0.id(),
            fine.id()
        );
        app.world_mut().resource_mut::<View3d>().load(vec![row(24)]);
        app.update();
        assert!(app.world().get_entity(first).is_err());
        assert_ne!(current_root(&mut app), root);
        let replacements = populate(&mut app, 8191);
        app.update();
        assert_eq!(shown(&app, replacements[0]), fine.id());
        assert!(app.world().get::<SimplifiedMesh>(replacements[0]).is_none());
    }

    #[test]
    fn adjacent_visibility_updates_coalesce_without_crossing_commands() {
        let mut view = test_view();
        let set = |id, visible| ModelAction::SetVisible {
            refnos: vec![RefU64(id)],
            visible,
        };
        view.model(set(1, true));
        view.model(set(2, true));
        view.model(set(1, false));
        view.model(ModelAction::HideAll);
        view.model(set(3, false));
        assert_eq!(view.commands.len(), 4);
        assert!(matches!(
            view.commands.front(),
            Some(ViewCommand::Model(ModelAction::SetVisible { refnos, visible: true }))
                if *refnos == [RefU64(1), RefU64(2)]
        ));
        assert!(view.desired_visibility.values().all(|visible| !*visible));
    }

    #[test]
    fn terminal_mesh_progress_is_delivered_once() {
        let mut view = test_view();
        view.mesh_progress = Some(MeshLoadProgress {
            done: 2,
            total: 2,
            errors: vec!["meshes/missing.mesh: not found".into()],
            spawned_at: None,
            settled_at: Some(Instant::now()),
        });

        assert_eq!(view.take_mesh_progress().unwrap().errors.len(), 1);
        assert!(view.take_mesh_progress().is_none());
    }

    #[test]
    fn an_empty_replacement_reports_terminal_progress_after_scene_consumption() {
        let progress = begin_mesh_progress(0);
        assert!(progress.finished());
        assert!(progress.errors.is_empty());
        // 零网格的批：生成即落定，两个时刻都在（装载计时读它们）。
        assert!(progress.spawned_at.is_some());
        assert_eq!(progress.settled_at, progress.spawned_at);
        // 还在等网格的批只有生成时刻。
        let pending = begin_mesh_progress(3);
        assert!(pending.spawned_at.is_some());
        assert!(pending.settled_at.is_none());
    }

    #[test]
    fn missing_mesh_file_finishes_with_a_visible_error() {
        let path = "meshes/__plant_ui_missing_test__.mesh";
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset_loader::<MeshLoader>()
            .insert_resource(test_view())
            .add_systems(Update, update_mesh_progress);
        let handle = app.world().resource::<AssetServer>().load(path);
        app.world_mut()
            .resource_mut::<View3d>()
            .loading_meshes
            .push(LoadingMesh {
                refno: RefU64::from(1),
                path: path.into(),
                handle,
            });

        for _ in 0..100 {
            app.update();
            if app
                .world()
                .resource::<View3d>()
                .mesh_progress
                .as_ref()
                .is_some_and(MeshLoadProgress::finished)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let view = app.world().resource::<View3d>();
        let progress = view.mesh_progress.as_ref().unwrap();
        assert_eq!((progress.done, progress.total), (1, 1));
        assert_eq!(progress.errors.len(), 1);
        assert!(progress.errors[0].contains(path));
        // 装完的那一批清掉了，但失败的这个要留着——换过网格目录之后要重来的就是它。
        assert!(view.loading_meshes.is_empty());
        assert_eq!(view.failed_mesh_count(), 1);
    }

    /// 同一个模型同时挂着内存虚线带和外部网格文件。外部那一半是每帧从头重算的，
    /// 重算时要把当场绑定的虚线带加回去——否则这个模型的账永远凑不齐，终态不来。
    #[test]
    fn an_invalid_tubi_line_mesh_survives_the_external_mesh_recount() {
        let refno = RefU64::from(11);
        let path = "meshes/__plant_ui_missing_mixed_test__.mesh";
        let mut view = test_view();
        view.render_states.insert(
            refno,
            RenderState {
                visible: true,
                mesh_total: 2,
                mesh_immediate: 1,
                mesh_loaded: 1,
                mesh_failed: 0,
            },
        );
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset_loader::<MeshLoader>()
            .insert_resource(view)
            .add_systems(Update, update_mesh_progress);
        let handle = app.world().resource::<AssetServer>().load(path);
        app.world_mut()
            .resource_mut::<View3d>()
            .loading_meshes
            .push(LoadingMesh {
                refno,
                path: path.into(),
                handle,
            });

        for _ in 0..100 {
            app.update();
            if app
                .world()
                .resource::<View3d>()
                .mesh_progress
                .as_ref()
                .is_some_and(MeshLoadProgress::finished)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let mut view = app.world_mut().resource_mut::<View3d>();
        let reported = view.take_render_states();
        assert_eq!(reported.len(), 1);
        assert_eq!(reported[0].refno, refno);
        assert_eq!((reported[0].mesh_loaded, reported[0].mesh_failed), (1, 1));
    }

    /// 在亲眼见到它离开失败态之前，那一刻的 `Failed` 说的还是上一轮的事——照单全收的话
    /// 重试会当场自我否定。
    #[test]
    fn a_stale_failure_does_not_settle_a_fresh_retry() {
        let mut entry = RetryingMesh {
            mesh: LoadingMesh {
                refno: RefU64::from(1),
                path: "meshes://a.mesh".into(),
                handle: Handle::default(),
            },
            asked_at: Instant::now(),
            started: false,
        };
        assert!(!entry.settling());
        entry.started = true;
        assert!(entry.settling());

        // 兜底：压根没被重发的那些不能永远挂着，宽限期一过就认账。
        let stale = RetryingMesh {
            asked_at: Instant::now() - RETRY_GRACE - Duration::from_millis(1),
            started: false,
            ..entry
        };
        assert!(stale.settling());
    }

    #[test]
    fn selected_mesh_retry_deduplicates_shared_files_and_leaves_other_failures_alone() {
        let mut view = test_view();
        for (id, name) in [(1, "a"), (2, "a"), (3, "b")] {
            view.failed_meshes.push(LoadingMesh {
                refno: RefU64(id),
                path: format!("meshes://{name}.mesh"),
                handle: Handle::default(),
            });
        }
        assert!(!view.retry_meshes_for(&HashSet::from([RefU64(4)])));
        assert!(view.retry_meshes_for(&HashSet::from([RefU64(1), RefU64(2)])));
        assert_eq!(view.retry_paths, HashSet::from(["meshes://a.mesh".to_owned()]));
        assert_eq!(view.retry_requested, None);
    }

    #[test]
    fn retrying_needs_something_to_retry() {
        let mut view = test_view();
        assert_eq!(view.retry_failed_meshes(), 0);
        view.retry_recoverable_meshes();
        assert_eq!(view.retry_requested, None);

        view.failed_meshes.push(LoadingMesh {
            refno: RefU64::from(1),
            path: "meshes://a.mesh".into(),
            handle: Handle::default(),
        });
        view.retry_recoverable_meshes();
        assert_eq!(view.retry_requested, Some(RetryScope::Recoverable));
        assert_eq!(view.retry_failed_meshes(), 1);
        assert_eq!(view.retry_requested, Some(RetryScope::All));
        // 「全部重来」已经在等了，范围小的那个不把它盖掉。
        view.retry_recoverable_meshes();
        assert_eq!(view.retry_requested, Some(RetryScope::All));
    }

    /// 一轮重试的账按文件记：同一轮里重发了第二次的，以后一次的结果为准；没取到的按路径排好。
    #[test]
    fn a_retry_round_keeps_the_latest_result_of_each_file() {
        let mut view = test_view();
        view.finish_retry_round();
        assert!(
            view.take_mesh_retry_events().is_empty(),
            "没开过的一轮不报结果"
        );

        for path in ["b.mesh", "d.mesh", "a.mesh", "c.mesh"] {
            view.retry_round.resent(path);
        }
        view.retry_round.failed("b.mesh", &"503");
        view.retry_round.failed("d.mesh", &"没有应答");
        view.retry_round.failed("a.mesh", &"503");
        view.retry_round.recovered("c.mesh");
        // 同一个文件的下一个实例不再记。
        view.retry_round.recovered("c.mesh");
        view.retry_round.failed("c.mesh", &"503");
        // b 又重发了一次，这回取到了。
        view.retry_round.resent("b.mesh");
        view.retry_round.recovered("b.mesh");
        view.finish_retry_round();

        assert_eq!(
            view.take_mesh_retry_events(),
            vec![MeshRetryEvent::Finished {
                recovered: 2,
                errors: vec!["a.mesh: 503".to_owned(), "d.mesh: 没有应答".to_owned()],
            }]
        );
        assert!(!view.retry_round.open, "报完结果这一轮就关了");
    }

    /// 转帧，把重试那条线上的事攒起来，直到一轮重试结束。
    fn retry_events(app: &mut App) -> Vec<MeshRetryEvent> {
        let mut events = Vec::new();
        for _ in 0..300 {
            app.update();
            events.extend(
                app.world_mut()
                    .resource_mut::<View3d>()
                    .take_mesh_retry_events(),
            );
            if matches!(events.last(), Some(MeshRetryEvent::Finished { .. })) {
                return events;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("重试一直没有结果：{events:?}");
    }

    /// 转帧直到有 `count` 个网格记成了失败。
    fn wait_for_failed_meshes(app: &mut App, count: usize) {
        for _ in 0..300 {
            app.update();
            if app.world().resource::<View3d>().failed_mesh_count() == count {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("等不到 {count} 个失败的网格");
    }

    /// 一个能被 [`MeshLoader`] 读出来的网格文件。
    fn a_mesh_file() -> Vec<u8> {
        PlantMesh {
            indices: vec![0, 1, 2],
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            normals: vec![Vec3::Z; 3],
            ..Default::default()
        }
        .ser_to_bytes()
    }

    /// 整条重试链走一遍：取不到 → 记失败 → 重试还是取不到 → 文件有了 → 重试取回来，
    /// 每一步的账都要对得上。
    ///
    /// 文件「先没有、后来有了」是桌面端换了网格目录的情形，走的是「全部重来」。
    #[test]
    fn a_failed_mesh_is_retried_until_it_comes_back() {
        let dir = std::env::temp_dir().join(format!(
            "plant-ui-mesh-retry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let refno = RefU64::from(7);
        let path = "late.mesh";
        let mut view = test_view();
        view.render_states.insert(
            refno,
            RenderState {
                visible: true,
                mesh_total: 2,
                mesh_immediate: 0,
                mesh_loaded: 0,
                mesh_failed: 0,
            },
        );
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: dir.to_string_lossy().into_owned(),
                ..Default::default()
            },
        ))
        .init_asset::<Mesh>()
        .init_asset_loader::<MeshLoader>()
        .insert_resource(view)
        .add_systems(Update, (update_mesh_progress, retry_meshes).chain());
        let handle: Handle<Mesh> = app.world().resource::<AssetServer>().load(path);
        // 同一个文件被两个实例用到：失败数按实例记，重试结果按文件记。
        for _ in 0..2 {
            app.world_mut()
                .resource_mut::<View3d>()
                .loading_meshes
                .push(LoadingMesh {
                    refno,
                    path: path.into(),
                    handle: handle.clone(),
                });
        }
        let counts = |app: &App| {
            let state = &app.world().resource::<View3d>().render_states[&refno];
            (state.mesh_loaded, state.mesh_failed)
        };
        let retry_all = |app: &mut App| {
            app.world_mut()
                .resource_mut::<View3d>()
                .retry_failed_meshes()
        };

        wait_for_failed_meshes(&mut app, 2);
        assert_eq!(counts(&app), (0, 2));
        assert!(
            app.world_mut()
                .resource_mut::<View3d>()
                .take_mesh_retry_events()
                .is_empty(),
            "缺文件的失败不提示重取；没重试过也就没有重试结果"
        );

        // 文件还是没有：重试一轮，如实报还是没取到。
        assert_eq!(retry_all(&mut app), 2);
        let events = retry_events(&mut app);
        let [
            MeshRetryEvent::Started { files: 1 },
            MeshRetryEvent::Finished {
                recovered: 0,
                errors,
            },
        ] = events.as_slice()
        else {
            panic!("两个实例用的是同一个文件，只重发一次：{events:?}");
        };
        assert_eq!(errors.len(), 1, "也只报一条");
        assert!(errors[0].contains(path));
        assert_eq!(app.world().resource::<View3d>().failed_mesh_count(), 2);
        assert_eq!(counts(&app), (0, 2));

        // 文件有了：再重试一轮就取回来，失败的账清零。
        std::fs::write(dir.join(path), a_mesh_file()).unwrap();
        assert_eq!(retry_all(&mut app), 2);
        assert_eq!(
            retry_events(&mut app),
            vec![
                MeshRetryEvent::Started { files: 1 },
                MeshRetryEvent::Finished {
                    recovered: 1,
                    errors: Vec::new(),
                },
            ]
        );
        let view = app.world().resource::<View3d>();
        assert_eq!(view.failed_mesh_count(), 0);
        assert!(view.retrying_meshes.is_empty());
        assert_eq!(counts(&app), (2, 0));

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 再点一次「显示」发起的那种重试只管再试可能就成的：服务报过错的文件重取，
    /// 「没有这个文件」的不去再问一遍——那一种要等「全部重来」。
    ///
    /// 「服务报错」用本地目录摆不出来，这里接一个由测试说了算的来源，照网页端读取器的
    /// 报法（`HttpError`）报。
    #[test]
    fn showing_again_retries_only_what_may_come_back() {
        use bevy::asset::io::{
            AssetReader, AssetReaderError, AssetSourceBuilder, PathStream, VecReader,
        };
        use std::path::Path;
        use std::sync::{Arc, Mutex};

        #[derive(Clone)]
        enum Served {
            File(Vec<u8>),
            Status(u16),
        }

        /// 没登记过的路径就是「没有这个文件」。
        #[derive(Clone, Default)]
        struct Scripted(Arc<Mutex<HashMap<String, Served>>>);

        impl Scripted {
            fn serve(&self, path: &str, served: Served) {
                self.0.lock().unwrap().insert(path.to_owned(), served);
            }
        }

        impl AssetReader for Scripted {
            async fn read<'a>(
                &'a self,
                path: &'a Path,
            ) -> Result<impl Reader + 'a, AssetReaderError> {
                let served = self
                    .0
                    .lock()
                    .unwrap()
                    .get(&*path.to_string_lossy())
                    .cloned();
                match served {
                    Some(Served::File(bytes)) => Ok(VecReader::new(bytes)),
                    Some(Served::Status(status)) => Err(AssetReaderError::HttpError(status)),
                    None => Err(AssetReaderError::NotFound(path.to_owned())),
                }
            }

            async fn read_meta<'a>(
                &'a self,
                path: &'a Path,
            ) -> Result<impl Reader + 'a, AssetReaderError> {
                Err::<VecReader, _>(AssetReaderError::NotFound(path.to_owned()))
            }

            async fn read_directory<'a>(
                &'a self,
                path: &'a Path,
            ) -> Result<Box<PathStream>, AssetReaderError> {
                Err(AssetReaderError::NotFound(path.to_owned()))
            }

            async fn is_directory<'a>(&'a self, _path: &'a Path) -> Result<bool, AssetReaderError> {
                Ok(false)
            }
        }

        let gone = RefU64::from(8);
        let flaky = RefU64::from(9);
        let meshes = Scripted::default();
        meshes.serve("flaky.mesh", Served::Status(503));
        let mut view = test_view();
        for refno in [gone, flaky] {
            view.render_states.insert(
                refno,
                RenderState {
                    visible: true,
                    mesh_total: 1,
                    mesh_immediate: 0,
                    mesh_loaded: 0,
                    mesh_failed: 0,
                },
            );
        }
        let source = meshes.clone();
        let mut app = App::new();
        app.register_asset_source(
            "scripted",
            AssetSourceBuilder::new(move || Box::new(source.clone())),
        )
        .add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset_loader::<MeshLoader>()
        .insert_resource(view)
        .add_systems(Update, (update_mesh_progress, retry_meshes).chain());
        for (refno, path) in [
            (gone, "scripted://gone.mesh"),
            (flaky, "scripted://flaky.mesh"),
        ] {
            let handle: Handle<Mesh> = app.world().resource::<AssetServer>().load(path);
            app.world_mut()
                .resource_mut::<View3d>()
                .loading_meshes
                .push(LoadingMesh {
                    refno,
                    path: path.into(),
                    handle,
                });
        }
        let counts = |app: &App, refno: RefU64| {
            let state = &app.world().resource::<View3d>().render_states[&refno];
            (state.mesh_loaded, state.mesh_failed)
        };
        let show_again = |app: &mut App| {
            app.world_mut()
                .resource_mut::<View3d>()
                .retry_recoverable_meshes();
        };
        let one_file_came_back = vec![
            MeshRetryEvent::Started { files: 1 },
            MeshRetryEvent::Finished {
                recovered: 1,
                errors: Vec::new(),
            },
        ];

        wait_for_failed_meshes(&mut app, 2);
        assert_eq!(
            app.world_mut()
                .resource_mut::<View3d>()
                .take_mesh_retry_events(),
            vec![MeshRetryEvent::Retryable { files: 1 }],
            "两个都没取到，再试可能就成的只有服务报错的那一个"
        );

        // 服务还在报错：重取一轮，如实报还是没取到；缺的那个文件没人去问。
        show_again(&mut app);
        let events = retry_events(&mut app);
        let [
            MeshRetryEvent::Started { files: 1 },
            MeshRetryEvent::Finished {
                recovered: 0,
                errors,
            },
        ] = events.as_slice()
        else {
            panic!("只该重发服务报错的那一个：{events:?}");
        };
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("flaky.mesh"), "{errors:?}");
        assert_eq!(app.world().resource::<View3d>().failed_mesh_count(), 2);

        // 两个文件现在都取得到了：再点一次显示，取回来的只有服务报过错的那个。
        meshes.serve("gone.mesh", Served::File(a_mesh_file()));
        meshes.serve("flaky.mesh", Served::File(a_mesh_file()));
        show_again(&mut app);
        assert_eq!(retry_events(&mut app), one_file_came_back);
        assert_eq!(counts(&app, flaky), (1, 0));
        assert_eq!(counts(&app, gone), (0, 1));
        assert_eq!(app.world().resource::<View3d>().failed_mesh_count(), 1);

        // 只剩「没有这个文件」的那个：再点显示不去问，也不往日志里添东西。
        show_again(&mut app);
        for _ in 0..5 {
            app.update();
        }
        let mut view = app.world_mut().resource_mut::<View3d>();
        assert!(view.take_mesh_retry_events().is_empty());
        assert_eq!(view.retry_requested, None, "请求收到了，只是没有可重发的");
        assert_eq!(view.failed_mesh_count(), 1);

        // 只重试指定模型的缺失文件。无关分支和重复请求都不能额外发起读取。
        view.retry_model_meshes(&[flaky]);
        assert!(!view.retrying_model_meshes(&[gone]));
        view.retry_model_meshes(&[gone]);
        view.retry_model_meshes(&[gone]);
        assert!(view.retrying_model_meshes(&[gone]));
        assert!(!view.retrying_model_meshes(&[flaky]));
        assert_eq!(retry_events(&mut app), one_file_came_back);
        assert_eq!(counts(&app, gone), (1, 0));
        assert!(!app.world().resource::<View3d>().retrying_model_meshes(&[gone]));
        assert_eq!(app.world().resource::<View3d>().failed_mesh_count(), 0);
    }

    /// 网格还在装的模型不回执：eye 不许抢在画面前面变成「已显示」。
    #[test]
    fn a_model_reports_its_state_only_after_its_meshes_settle() {
        let refno = RefU64::from(42);
        let mut view = test_view();
        view.render_states.insert(
            refno,
            RenderState {
                visible: true,
                mesh_total: 2,
                mesh_immediate: 0,
                mesh_loaded: 0,
                mesh_failed: 0,
            },
        );
        view.render_dirty.insert(refno);

        assert!(view.take_render_states().is_empty());

        let state = view.render_states.get_mut(&refno).unwrap();
        state.mesh_loaded = 1;
        state.mesh_failed = 1;

        let reported = view.take_render_states();
        assert_eq!(reported.len(), 1);
        assert_eq!(reported[0].refno, refno);
        assert_eq!((reported[0].mesh_loaded, reported[0].mesh_failed), (1, 1));
        // 终态只交付一次，之后没有新变化就不该再有回执。
        assert!(view.take_render_states().is_empty());
    }

    /// 零网格的模型当场就是终态——它没有可等的东西，回执不该被无限期扣着。
    #[test]
    fn a_model_without_meshes_settles_immediately() {
        let refno = RefU64::from(7);
        let mut view = test_view();
        view.render_states.insert(
            refno,
            RenderState {
                visible: true,
                mesh_total: 0,
                mesh_immediate: 0,
                mesh_loaded: 0,
                mesh_failed: 0,
            },
        );
        view.render_dirty.insert(refno);

        let reported = view.take_render_states();
        assert_eq!(reported.len(), 1);
        assert_eq!(reported[0].mesh_total, 0);
    }

    /// 装完的模型改可见性，命令一落到实体上就回执；装载途中的只记账不回执。
    #[test]
    fn applying_visibility_reports_settled_models_and_defers_loading_ones() {
        let [settled, loading] = [RefU64::from(1), RefU64::from(2)];
        let mut view = test_view();
        view.render_states.insert(
            settled,
            RenderState {
                visible: true,
                mesh_total: 1,
                mesh_immediate: 0,
                mesh_loaded: 1,
                mesh_failed: 0,
            },
        );
        view.render_states.insert(
            loading,
            RenderState {
                visible: true,
                mesh_total: 1,
                mesh_immediate: 0,
                mesh_loaded: 0,
                mesh_failed: 0,
            },
        );

        record_applied_visibility(&mut view, vec![settled, loading], false);

        let reported = view.take_render_states();
        assert_eq!(reported.len(), 1);
        assert_eq!(reported[0].refno, settled);
        assert!(!reported[0].visible);
        // 装载途中的那一个方向已经记下，等它装完再一并交付。
        assert!(!view.render_states[&loading].visible);
        let state = view.render_states.get_mut(&loading).unwrap();
        state.mesh_loaded = 1;
        view.render_dirty.insert(loading);
        let reported = view.take_render_states();
        assert_eq!(reported.len(), 1);
        assert!(!reported[0].visible);
    }

    /// 装载途中反向点击：账上留的是最后一次方向，装完按它回执。
    #[test]
    fn the_last_instruction_wins_while_a_model_is_still_loading() {
        let refno = RefU64::from(9);
        let mut view = test_view();
        view.render_states.insert(
            refno,
            RenderState {
                visible: true,
                mesh_total: 1,
                mesh_immediate: 0,
                mesh_loaded: 0,
                mesh_failed: 0,
            },
        );
        view.render_dirty.insert(refno);

        record_applied_visibility(&mut view, vec![refno], false);
        record_applied_visibility(&mut view, vec![refno], true);
        assert!(view.take_render_states().is_empty());

        view.render_states.get_mut(&refno).unwrap().mesh_loaded = 1;
        let reported = view.take_render_states();
        assert_eq!(reported.len(), 1);
        assert!(reported[0].visible);
    }

    #[test]
    fn repeated_resize_request_keeps_the_original_debounce_deadline() {
        let mut view = test_view();
        view.size = UVec2::new(1200, 700);
        let first_asked_at = Instant::now() - Duration::from_secs(1);
        view.pending_resize = Some((UVec2::new(1000, 600), first_asked_at));

        view.resize([1000, 600]);

        assert_eq!(
            view.pending_resize,
            Some((UVec2::new(1000, 600), first_asked_at)),
            "逐帧重复请求同一尺寸不应把防抖计时归零"
        );
    }

    /// 材质刷新的最小 App：`apply_materials` 要的资源齐备，没有渲染器。
    fn materials_app(view: View3d) -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .init_resource::<LookMaterials>()
            .insert_resource(Assets::<StandardMaterial>::default())
            .insert_resource(Assets::<SglLookMaterial>::default())
            .insert_resource(SglEnvCube(None))
            .insert_resource(XRayMaterial(Handle::default()))
            .add_systems(Update, apply_materials);
        app
    }

    fn pbr_view() -> View3d {
        let mut view = test_view();
        view.look.mode = plant_ui::LookMode::Pbr;
        view
    }

    /// 像 `load_models` 那样只挂 `ModelMesh`，不带材质。
    fn spawn_model_mesh(app: &mut App, refno: RefU64, owner: RefU64, generic: &str) -> Entity {
        app.world_mut()
            .spawn(ModelMesh {
                refno,
                owner,
                colour: type_color(generic).to_srgba().to_u8_array(),
                line: false,
                room_shell: is_room_shell(generic),
            })
            .id()
    }

    fn standard_material_of(app: &App, entity: Entity) -> Handle<StandardMaterial> {
        app.world()
            .entity(entity)
            .get::<MeshMaterial3d<StandardMaterial>>()
            .expect("该挂 StandardMaterial")
            .0
            .clone()
    }

    fn sgl_material_of(app: &App, entity: Entity) -> Handle<SglLookMaterial> {
        app.world()
            .entity(entity)
            .get::<MeshMaterial3d<SglLookMaterial>>()
            .expect("该挂 SglLookMaterial")
            .0
            .clone()
    }

    fn base_colour_of(app: &App, handle: &Handle<StandardMaterial>) -> [u8; 4] {
        app.world()
            .resource::<Assets<StandardMaterial>>()
            .get(handle)
            .unwrap()
            .base_color
            .to_srgba()
            .to_u8_array()
    }

    fn sgl_colour_of(app: &App, handle: &Handle<SglLookMaterial>) -> [u8; 3] {
        let colour = app
            .world()
            .resource::<Assets<SglLookMaterial>>()
            .get(handle)
            .unwrap()
            .params
            .colour;
        [
            (colour.x * 255.0).round() as u8,
            (colour.y * 255.0).round() as u8,
            (colour.z * 255.0).round() as u8,
        ]
    }

    fn sgl_material_value<'a>(
        app: &'a App,
        handle: &Handle<SglLookMaterial>,
    ) -> &'a SglLookMaterial {
        app.world()
            .resource::<Assets<SglLookMaterial>>()
            .get(handle)
            .unwrap()
    }

    /// PBR 外观：选中换成橙红填色并挂上遮罩层（选中描边），取消回到同一枚类型色材质、摘掉遮罩层。
    /// 网格出生不带材质，第一帧靠 `Added<ModelMesh>` 补上。
    #[test]
    fn only_selected_meshes_missing_from_the_prepass_force_full_outlines() {
        use selection_outline::ThroughOutline;
        let owner = RefU64::from(7);
        let mut view = test_view();
        view.set_selection(vec![owner], Some(owner));
        let mut app = materials_app(view);
        let solid = spawn_model_mesh(&mut app, RefU64::from(40), owner, "PIPE");
        let line = spawn_model_mesh(&mut app, RefU64::from(41), owner, "PIPE");
        let glass = spawn_model_mesh(&mut app, RefU64::from(42), owner, "PIPE");
        app.world_mut().get_mut::<ModelMesh>(line).unwrap().line = true;
        app.world_mut().get_mut::<ModelMesh>(glass).unwrap().colour[3] = 96;
        app.update();
        assert!(!app.world().entity(solid).contains::<ThroughOutline>());
        for part in [line, glass] {
            assert!(app.world().entity(part).contains::<ThroughOutline>());
        }
        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(vec![RefU64::from(40)], Some(RefU64::from(40)));
        app.update();
        for part in [line, glass] {
            let entity = app.world().entity(part);
            assert!(!entity.contains::<ThroughOutline>());
            assert!(!entity.contains::<RenderLayers>());
        }
        assert!(app.world().entity(solid).contains::<RenderLayers>());
    }

    #[test]
    fn model_record_types_match_the_pdms_palette() {
        use crate::e3d_look::colour_table::{pdms_colour_hex, rgb_bytes};

        for (colour, types) in [
            ("green", "PIPE BRAN TUBI ELBO BEND TEE CROS REDU CAP COUP OLET WELD PCOM FTUB CTRAY TRAY"),
            ("tan", "SCTN GENSEC SUPPO SUPP"),
            ("royalblue", "HELE HROD"),
            ("229", "PCLA"),
            ("lightblue", "PANE PANEL"),
            ("orangered", "HANG PFIT"),
        ] {
            let [r, g, b] = rgb_bytes(pdms_colour_hex(colour).unwrap());
            for noun in types.split_whitespace() {
                let rgba = type_color(noun).to_srgba().to_u8_array();
                assert_eq!(rgba, [r, g, b, 255], "{noun}");
            }
        }
        assert_eq!(type_color(" pCla "), type_color("PCLA"));
        assert_eq!(type_color("STRU").to_srgba().to_u8_array(), [25, 184, 241, 255]);
        assert_eq!(type_color("ROOM"), type_color("UNKNOWN"));
        assert_ne!(type_color("ROOM"), type_color("PANE"));
    }

    #[test]
    fn selection_highlight_replaces_and_restores_the_type_material() {
        let refno = RefU64::from(42);
        let owner = RefU64::from(7);
        assert_eq!(type_color("CE").to_srgba().to_u8_array()[3], 200);
        let mut app = materials_app(pbr_view());
        let entity = spawn_model_mesh(&mut app, refno, owner, "PIPE");

        app.update();
        let base = standard_material_of(&app, entity);
        assert_eq!(
            base_colour_of(&app, &base),
            type_color("PIPE").to_srgba().to_u8_array()
        );
        assert!(
            app.world()
                .entity(entity)
                .get::<MeshMaterial3d<SglLookMaterial>>()
                .is_none(),
            "PBR 外观下没有 SGL 组件"
        );
        assert!(
            app.world().entity(entity).get::<RenderLayers>().is_none(),
            "常态不挂遮罩层"
        );

        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(vec![owner], Some(owner));
        app.update();
        let highlight = standard_material_of(&app, entity);
        assert_ne!(highlight, base);
        assert_eq!(
            base_colour_of(&app, &highlight),
            SELECT_COLOR.to_srgba().to_u8_array()
        );
        assert_eq!(
            app.world().entity(entity).get::<RenderLayers>(),
            Some(&selection_outline::selected_layers()),
            "选中件多挂一层给遮罩相机看（选中描边）"
        );

        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(Vec::new(), None);
        app.update();
        assert_eq!(
            standard_material_of(&app, entity),
            base,
            "取消选中回到同一枚常态材质，不新建"
        );
        assert!(
            app.world().entity(entity).get::<RenderLayers>().is_none(),
            "取消选中摘掉遮罩层"
        );
    }

    /// E3D 外观：实体挂 `SglLookMaterial`、出厂配色一色 lightgrey；主选中 CE 黄、其它选中 highlight 白；
    /// 换「按类型」配色回到类型色；切回 PBR 整场换回 StandardMaterial。
    #[test]
    fn e3d_look_paints_lightgrey_ce_yellow_highlight_white_and_swaps_back_to_pbr() {
        let a = RefU64::from(1);
        let b = RefU64::from(2);
        let owner = RefU64::from(7);
        let mut app = materials_app(test_view());
        assert_eq!(
            app.world().resource::<View3d>().look.mode,
            plant_ui::LookMode::E3d
        );
        let ea = spawn_model_mesh(&mut app, a, owner, "PIPE");
        let eb = spawn_model_mesh(&mut app, b, owner, "EQUI");

        app.update();
        assert!(
            app.world()
                .entity(ea)
                .get::<MeshMaterial3d<StandardMaterial>>()
                .is_none(),
            "E3D 外观下没有 StandardMaterial 组件"
        );
        let grey = sgl_material_of(&app, ea);
        assert_eq!(
            grey,
            sgl_material_of(&app, eb),
            "出厂配色一色，不同类型共用一枚"
        );
        assert_eq!(sgl_colour_of(&app, &grey), [189, 189, 189]);

        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(vec![a, b], Some(b));
        app.update();
        let ce = sgl_material_of(&app, eb);
        assert_eq!(sgl_colour_of(&app, &ce), [255, 255, 0], "主选中 = CE 黄");
        let highlight = sgl_material_of(&app, ea);
        assert_eq!(
            sgl_colour_of(&app, &highlight),
            [255, 255, 255],
            "其它选中 = highlight 白"
        );
        // 选中态是染色（明暗照算、不加白）；不透明的元素选中后仍不透明、仍进 prepass（边线与伪阴影照有）。
        for handle in [&ce, &highlight] {
            let material = sgl_material_value(&app, handle);
            assert_eq!(
                material.params.flags.z,
                e3d_look::material::SHADING_TINT,
                "选中态染色"
            );
            assert_eq!(material.opacity(), 1.0, "不透明元素选中后仍不透明");
            assert_eq!(material.alpha_mode(), AlphaMode::Opaque, "仍进 prepass");
        }
        // 主选中与其它选中都描边：多挂一层给遮罩相机看。
        for entity in [ea, eb] {
            assert_eq!(
                app.world().entity(entity).get::<RenderLayers>(),
                Some(&selection_outline::selected_layers()),
                "选中件该挂遮罩层"
            );
        }

        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.set_selection(Vec::new(), None);
            view.look.colour_scheme = plant_ui::ColourScheme::ByType;
            view.material_dirty = true;
        }
        app.update();
        assert_eq!(
            sgl_colour_of(&app, &sgl_material_of(&app, ea)),
            [0, 188, 0],
            "按类型：PIPE 绿"
        );
        assert_eq!(
            sgl_colour_of(&app, &sgl_material_of(&app, eb)),
            [255, 190, 0],
            "按类型：EQUI 橙"
        );

        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.look.mode = plant_ui::LookMode::Pbr;
            view.material_dirty = true;
        }
        app.update();
        assert!(
            app.world()
                .entity(ea)
                .get::<MeshMaterial3d<SglLookMaterial>>()
                .is_none(),
            "切回 PBR 摘掉 SGL 组件"
        );
        assert_eq!(
            base_colour_of(&app, &standard_material_of(&app, ea)),
            type_color("PIPE").to_srgba().to_u8_array()
        );
    }

    /// 悬停是连续动作（一次拖动掠过几十上百个构件）：换目标只重挑「旧目标 + 新目标」命中的实体，
    /// 其余实体连碰都不碰。用「无关实体的材质被人为摘掉」区分两条路径——增量刷不补它，
    /// 全场刷（`material_dirty`）才补，这样断言能证明走的真是增量而不是恰好句柄相同。
    #[test]
    fn hover_change_repaints_only_the_affected_entities() {
        let a = RefU64::from(1);
        let b = RefU64::from(2);
        let c = RefU64::from(3);
        let mut app = materials_app(test_view());
        let ea = spawn_model_mesh(&mut app, a, RefU64::from(70), "PIPE");
        let eb = spawn_model_mesh(&mut app, b, RefU64::from(71), "EQUI");
        let ec = spawn_model_mesh(&mut app, c, RefU64::from(72), "CYLN");
        app.update();
        let base = sgl_material_of(&app, ea);
        assert_eq!(base, sgl_material_of(&app, eb), "出厂配色共用常态材质");

        // 无关实体被人为摘掉材质：只有全场刷会给它补回来。
        app.world_mut()
            .entity_mut(ea)
            .remove::<MeshMaterial3d<SglLookMaterial>>();

        app.world_mut().resource_mut::<View3d>().hovered = Some(b);
        app.world_mut().resource_mut::<View3d>().hover_dirty = true;
        app.update();
        let hover = sgl_material_of(&app, eb);
        assert_ne!(hover, base, "被指的换成 active orange");
        assert_eq!(sgl_colour_of(&app, &hover), [255, 190, 0]);
        assert!(
            app.world().entity(eb).get::<RenderLayers>().is_none(),
            "悬停只换颜色，不描边"
        );
        assert!(
            app.world()
                .entity(ea)
                .get::<MeshMaterial3d<SglLookMaterial>>()
                .is_none(),
            "悬停增量不碰无关实体"
        );
        assert_eq!(sgl_material_of(&app, ec), base, "无关实体句柄不动");
        assert_eq!(
            app.world().resource::<View3d>().hover_applied,
            Some(b),
            "记账跟着更新"
        );

        // 换目标：旧的回常态，新的上悬停色，第三个仍不碰。
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.hovered = Some(c);
            view.hover_dirty = true;
        }
        app.update();
        assert_eq!(sgl_material_of(&app, eb), base, "旧目标回常态");
        assert_eq!(
            sgl_colour_of(&app, &sgl_material_of(&app, ec)),
            [255, 190, 0],
            "新目标上悬停色"
        );
        assert!(
            app.world()
                .entity(ea)
                .get::<MeshMaterial3d<SglLookMaterial>>()
                .is_none(),
            "换目标也不碰无关实体"
        );

        // 全场刷（这里借 material_dirty）才把摘掉的材质补回来。
        app.world_mut().resource_mut::<View3d>().material_dirty = true;
        app.update();
        assert_eq!(sgl_material_of(&app, ea), base, "全场刷补回被摘掉的材质");

        // 离开视口：悬停色全撤。
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.hovered = None;
            view.hover_dirty = true;
        }
        app.update();
        assert_eq!(sgl_material_of(&app, ec), base, "离开视口撤掉悬停色");
    }

    /// PBR 外观同样有悬停预选：被指的未选中件换成悬停橙（半透明件的透明度不变）、不描边，指针移开回到
    /// 同一枚类型色材质；已选中件不被悬停色覆盖。
    #[test]
    fn pbr_look_tints_the_hovered_element_and_keeps_its_translucency() {
        let pipe = RefU64::from(1);
        let room = RefU64::from(2);
        let mut app = materials_app(pbr_view());
        let ep = spawn_model_mesh(&mut app, pipe, RefU64::from(70), "PIPE");
        let er = spawn_model_mesh(&mut app, room, RefU64::from(71), "CE");
        app.update();
        let pipe_base = standard_material_of(&app, ep);
        let room_base = standard_material_of(&app, er);
        assert_eq!(base_colour_of(&app, &room_base)[3], 200);

        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.hovered = Some(room);
            view.hover_dirty = true;
        }
        app.update();
        assert_eq!(
            base_colour_of(&app, &standard_material_of(&app, er)),
            [255, 190, 0, 200],
            "悬停橙，透明度还是元素自己的"
        );
        assert!(
            app.world().entity(er).get::<RenderLayers>().is_none(),
            "悬停只换颜色，不描边"
        );
        assert_eq!(
            standard_material_of(&app, ep),
            pipe_base,
            "没被指的那一个句柄不动"
        );

        // 选中另一件、指针还停在原处：被指的照旧是悬停橙。
        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(vec![pipe], Some(pipe));
        app.update();
        assert_eq!(
            base_colour_of(&app, &standard_material_of(&app, er)),
            [255, 190, 0, 200],
            "选中别的件不撤悬停"
        );

        // 指针移到已选中的件上：它还是选中色、照旧描边，原来被指的回到同一枚类型色材质。
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.hovered = Some(pipe);
            view.hover_dirty = true;
        }
        app.update();
        assert_eq!(
            base_colour_of(&app, &standard_material_of(&app, ep)),
            SELECT_COLOR.to_srgba().to_u8_array(),
            "选中件不被悬停色覆盖"
        );
        assert_eq!(
            app.world().entity(ep).get::<RenderLayers>(),
            Some(&selection_outline::selected_layers()),
            "选中件照旧描边"
        );
        assert_eq!(
            standard_material_of(&app, er),
            room_base,
            "指针移走回到同一枚类型色材质，不新建"
        );
    }

    /// `set_selection`：不在集内的主选中按没有算；集与主选中都没变就不翻脏标，只换主选中也要刷。
    #[test]
    fn set_selection_keeps_the_primary_inside_the_set_and_only_dirties_on_change() {
        let a = RefU64::from(1);
        let b = RefU64::from(2);
        let mut view = test_view();
        view.set_selection(vec![a, b], Some(b));
        assert!(view.selection_dirty);
        assert_eq!(view.primary, Some(b));
        view.selection_dirty = false;
        view.set_selection(vec![b, a], Some(b));
        assert!(!view.selection_dirty, "同集同主选中不翻脏标");
        view.set_selection(vec![a, b], Some(a));
        assert!(view.selection_dirty, "只换主选中也要刷：CE 黄要挪位置");
        view.set_selection(vec![a], Some(b));
        assert_eq!(view.primary, None, "主选中不在集内按没有算");
        assert_eq!(view.selected, HashSet::from([a]));
    }

    #[test]
    fn along_tint_distinguishes_slab_and_wall_and_leaves_room_xray_intact() {
        let wall = RefU64::from(42);
        let slab = RefU64::from(43);
        let pipe = RefU64::from(44);
        let mut view = pbr_view();
        view.xray.insert(RefU64::from(90));
        let mut app = materials_app(view);
        let a = spawn_model_mesh(&mut app, wall, wall, "WALL");
        let b = spawn_model_mesh(&mut app, slab, slab, "FLOOR");
        let c = spawn_model_mesh(&mut app, pipe, pipe, "PIPE");
        app.update();
        let original = [a, b, c].map(|e| standard_material_of(&app, e));
        app.world_mut().resource_mut::<View3d>().set_clearance_targets(HashMap::from([
            (wall, [48, 132, 194, 49]), (slab, [130, 153, 171, 23]),
        ]));
        app.update();
        assert_ne!(standard_material_of(&app, a), original[0]);
        assert_ne!(standard_material_of(&app, b), original[1]);
        assert_eq!(standard_material_of(&app, c), original[2]);
        app.world_mut().resource_mut::<View3d>().set_clearance_targets(HashMap::new());
        app.update();
        assert_eq!([a, b, c].map(|e| standard_material_of(&app, e)), original);
        assert!(app.world().resource::<View3d>().xray.contains(&RefU64::from(90)));
    }

    /// 房间 X-Ray 压过选中：PBR 外观下换成 `XRayMaterial` 那枚；撤掉 X-Ray 回到高亮，再取消回常态。
    #[test]
    fn room_xray_overrides_selection_and_restores_the_highlight() {
        let refno = RefU64::from(42);
        let owner = RefU64::from(7);
        let xray_material_value = xray_material();
        assert_eq!(
            xray_material_value.base_color.to_srgba().to_u8_array(),
            [89, 169, 255, 64]
        );
        assert_eq!(xray_material_value.alpha_mode, AlphaMode::Blend);
        assert!(xray_material_value.unlit);
        assert!(xray_material_value.double_sided);
        assert_eq!(xray_material_value.cull_mode, None);
        let mut view = pbr_view();
        view.set_selection(vec![owner], Some(owner));
        view.xray.insert(refno);
        let mut app = materials_app(view);
        let xray = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(xray_material_value);
        app.insert_resource(XRayMaterial(xray.clone()));
        let entity = spawn_model_mesh(&mut app, refno, owner, "PIPE");

        app.update();
        assert_eq!(standard_material_of(&app, entity), xray);
        assert_eq!(
            app.world().entity(entity).get::<RenderLayers>(),
            Some(&selection_outline::selected_layers()),
            "X-Ray 命中且选中：材质还是那枚半透明蓝，描边照有"
        );

        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.xray.clear();
            view.material_dirty = true;
        }
        app.update();
        let highlight = standard_material_of(&app, entity);
        assert_ne!(highlight, xray);
        assert_eq!(
            base_colour_of(&app, &highlight),
            SELECT_COLOR.to_srgba().to_u8_array()
        );

        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(Vec::new(), None);
        app.update();
        let base = standard_material_of(&app, entity);
        assert_ne!(base, highlight);
        assert!(app.world().entity(entity).get::<RenderLayers>().is_none());
        assert_eq!(
            base_colour_of(&app, &base),
            type_color("PIPE").to_srgba().to_u8_array()
        );
    }

    #[test]
    fn headlight_turns_with_the_camera_and_keeps_the_reference_illuminance() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_systems(
            PostUpdate,
            aim_headlight.before(TransformSystems::Propagate),
        );
        let camera = app
            .world_mut()
            .spawn((
                ViewCamera,
                Transform::from_xyz(0.0, 0.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
            ))
            .id();
        let light = app
            .world_mut()
            .spawn((
                DirectionalLight {
                    illuminance: 1_600.0,
                    ..default()
                },
                Transform::default(),
                Headlight,
            ))
            .id();

        app.update();
        let before = app
            .world()
            .entity(light)
            .get::<Transform>()
            .unwrap()
            .rotation;
        app.world_mut()
            .entity_mut(camera)
            .insert(Transform::from_xyz(5.0, 0.0, 0.0).looking_at(Vec3::ZERO, Vec3::Y));
        app.update();

        let light = app.world().entity(light);
        let after = light.get::<Transform>().unwrap();
        assert!(before.angle_between(after.rotation) > 0.5);
        assert!(after.forward().y < 0.0);
        assert_eq!(
            light.get::<DirectionalLight>().unwrap().illuminance,
            1_600.0
        );
    }

    #[test]
    fn orbit_keeps_an_off_center_anchor_stable() {
        let focus = Vec3::new(2.0, 0.0, 0.0);
        let mut camera = Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y);
        let anchor_angle = camera
            .forward()
            .angle_between((focus - camera.translation).normalize());

        orbit_camera(&mut camera, focus, 1.0, 0.0);

        let moved_anchor_angle = camera
            .forward()
            .angle_between((focus - camera.translation).normalize());
        assert!(
            (moved_anchor_angle - anchor_angle).abs() < 1e-4,
            "旋转起手把指针锚点瞬间拉到了画面中心"
        );
    }

    #[test]
    fn zoom_keeps_an_off_center_anchor_stable() {
        let focus = Vec3::new(2.0, 0.0, 0.0);
        let mut camera = Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y);
        let anchor_angle = camera
            .forward()
            .angle_between((focus - camera.translation).normalize());
        let distance = camera.translation.distance(focus);

        zoom_camera(&mut camera, focus, 100.0);

        let moved_anchor_angle = camera
            .forward()
            .angle_between((focus - camera.translation).normalize());
        assert!(
            camera.translation.distance(focus) < distance,
            "相机没有拉近"
        );
        assert!(
            (moved_anchor_angle - anchor_angle).abs() < 1e-4,
            "缩放把指针锚点拉到了画面中心"
        );
    }

    /// 换档表逐档钉死。它既是显示稳定性的根，也是 HUD 那句「一格 x」的唯一
    /// 出处——档位一改，用户读到的尺寸就跟着改，所以拿具体距离对具体读数。
    #[test]
    fn grid_cells_snap_to_the_one_two_five_ladder() {
        assert_eq!(grid_cell_mm(12.0), 100.0);
        assert_eq!(grid_cell_mm(30.0), 200.0);
        assert_eq!(grid_cell_mm(50.0), 500.0);
        assert_eq!(grid_cell_mm(100.0), 1_000.0);
        assert_eq!(grid_cell_mm(1_200.0), 10_000.0);
        // 相机贴到构件表面：停在 1 mm，模型自身的精度量级。
        assert_eq!(grid_cell_mm(0.0), GRID_MIN_MM);
        // 网格与三轴收到的是同一档过一次 `MODEL_SCALE` 的世界单位。
        assert_eq!(grid_level(12.0), 1.0);
        assert_eq!(grid_level(1_200.0), 100.0);
    }

    /// 主题送到三维侧的只有网格线色：视口底色由绘制层画在纹理底下，Bevy 侧没有背景面片可改。
    #[test]
    fn the_theme_hands_the_viewport_only_the_grid_colour() {
        let mut view = blank_view();
        let grid = egui::Color32::from_rgb(70, 88, 106);
        view.set_grid_color(grid);
        assert!(matches!(
            view.commands.back(),
            Some(ViewCommand::GridColor(colour)) if *colour == srgb(grid)
        ));
    }

    /// 设置下发的外观进 `View3d.look`，换了才翻 `material_dirty`；视口底色不归这边（绘制层按外观画）。
    #[test]
    fn set_look_records_the_look_and_flags_materials_dirty_only_on_change() {
        let mut view = blank_view();
        assert_eq!(view.look(), ViewportLook::default());
        let mut look = ViewportLook::default();
        look.mode = plant_ui::LookMode::Pbr;
        view.set_look(look);
        assert!(matches!(view.commands.back(), Some(ViewCommand::Look(l)) if *l == look));
    }

    /// Snap 动画在 0.3s 里把相机滑到目标位并对准焦点，走完自我了断。
    /// 时间手动推进：这条测的是插值终点与收尾，不是壁钟。
    #[test]
    fn snapping_glides_the_camera_to_the_target_and_finishes() {
        let mut app = App::new();
        app.init_resource::<Time>();
        app.insert_resource(OrbitCamera::default());
        app.add_systems(Update, animate_snap);
        let camera = app
            .world_mut()
            .spawn((
                ViewCamera,
                Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
            ))
            .id();
        let start = *app.world().entity(camera).get::<Transform>().unwrap();
        app.world_mut().resource_mut::<OrbitCamera>().anim =
            Some(snap_anim(&start, Vec3::ZERO, Vec3::NEG_X, Vec3::Y, 10.0));

        for _ in 0..10 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_millis(50));
            app.update();
        }

        let camera = app.world().entity(camera).get::<Transform>().unwrap();
        assert!(
            camera.translation.distance(Vec3::new(10.0, 0.0, 0.0)) < 1e-3,
            "终点位不对：{:?}",
            camera.translation
        );
        assert!(camera.forward().dot(Vec3::NEG_X) > 0.999, "没对准焦点");
        assert!(
            app.world().resource::<OrbitCamera>().anim.is_none(),
            "动画走完没有自我了断"
        );
    }
}
