//! 渲染统计的宿主这一半：量帧率、数场景里的模型网格实例与三角形、问显卡与显存，结成一份
//! [`plant_ui::viewport_stats::ViewportStats`] 放在 [`View3d`] 上，绘制层照它画视口右上角那块读数
//! （`plant_ui::workbench::view3d`）。
//!
//! 开关在宿主手里（[`View3d::set_stats_enabled`]，设置里那一格）。**关着时 [`collect_view_stats`] 进门就走**：
//! 不取时钟、不扫实体。开着时三本账：
//!
//! - 帧：每帧记一笔（取一次时钟、几个加法），半秒结一次，报帧率、平均帧时间、最长一帧，以及这半秒里三维离屏
//!   相机真画了几帧——空闲停画（`render_gate`）会把相机停下来，那几帧界面照走、三维不画，只报帧率会把一个
//!   很重的场景说成很轻。
//! - 场景：帧账结账时顺带数一遍（[`count_scene`]）：全部模型网格实例过一遍数「场景」，三维离屏相机自己的可见名单
//!   过一遍数「画出」，三角形数每份网格只数一次。**上一遍之后三维重画过才数**——没重画就是场景没变（闸门的判据，
//!   一变就会画），上一遍的数还是对的，所以三维闲着时这本账不花时间。
//! - 显存：每两秒问一次。分配器报账要加锁、把每一笔分配列一遍，这个数变得也慢，不必跟着每半秒问。
//!
//! 数一遍场景多久（本文件的测试 `scene_count_timing`，2026-11-29，Ryzen 9 7950X；网格份数是实例数的 1/25 到
//! 1/50，打散着用，三分之二的实例在相机的名单里）：本 crate 按发行版的优化级别编，5 万个实例 1.6 ms、20 万个
//! 7.5 ms、100 万个 50 ms；调试构建（本 crate 不优化）是 12 / 50 / 320 ms。手上最大的真模型（整库 7997）是 5 万多个
//! 实例。这一遍落在结账的那一帧上：转动视角时每半秒有一帧多出这么一段，「最长一帧」的读数里含着它。
//!
//! 「画出」认的是三维离屏相机自己的可见名单（它的 `VisibleEntities`），不认实体上的 `ViewVisibility`。后者说的是
//! 「有没有哪一台相机看得见」，而界面那台二维相机（宿主的 `setup_ui_camera`）与模型同在缺省渲染层，它的正交视锥
//! 罩着世界原点四周一大块（窗口那么宽、那么高，前后各一千个单位）：落在里面的模型，三维相机朝哪儿看它都是
//! `true`。演示厂整个落在里面——照它数的话，把整座厂平移出视口「画出」也一件不减（2026-11-29 实机验收查出来的）。
//!
//! 排在 `PostUpdate`、可见性检查之后：名单是这一帧刚定的。停画期间 Bevy 跳过停着的相机、不动它的名单，名单就停在
//! 最后画的那一帧上；相机的 `is_active` 也是闸门这一帧刚写的。
//!
//! 哪些算「画出」、哪些不数，口径写在 `plant_ui::viewport_stats` 的模块头上，两边对着同一段话。

use std::any::TypeId;

use bevy::asset::AssetId;
use bevy::camera::visibility::VisibleEntities;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::mesh::PrimitiveTopology;
use bevy::render::render_resource::WgpuAdapterInfo;
use bevy::render::renderer::RenderDevice;
use plant_ui::viewport_stats::{FrameStats, GpuInfo, GpuKind, SceneStats};
use web_time::{Duration, Instant};

use crate::{ModelMesh, View3d, ViewportRenderCamera, physical_size};

/// 帧账多久结一次。短了读数跳得看不清，长了转动视角那一下的掉帧要等半天才看得到。
const WINDOW: Duration = Duration::from_millis(500);
/// 显存每几个窗口问一次（4 个 = 两秒）。
const MEMORY_EVERY: u32 = 4;

/// 帧账：一个窗口里过了几帧、其中三维画了几帧、最长的一帧多久。时刻由调用方给，测试才能用假钟。
#[derive(Debug, Default)]
pub(crate) struct FrameMeter {
    window_start: Option<Instant>,
    last_frame: Option<Instant>,
    frames: u32,
    drawn: u32,
    longest: Duration,
    intervals: Vec<Duration>,
}

impl FrameMeter {
    /// 每帧一次。`viewport_drawn` = 这一帧三维离屏相机画不画。攒满一个窗口就结账，返回这一窗的读数，
    /// 下一窗从这一刻起算。
    ///
    /// 窗口按帧收口，不按钟：一帧卡了三秒，这一窗就是三秒、一帧，帧率照实报 0.3——不把它摊进下一窗里抗成一个
    /// 看着还行的平均数。
    pub(crate) fn tick(&mut self, now: Instant, viewport_drawn: bool) -> Option<FrameStats> {
        let (Some(start), Some(last)) = (self.window_start, self.last_frame) else {
            // 头一帧只立起点：没有上一帧，量不出间隔。
            self.window_start = Some(now);
            self.last_frame = Some(now);
            return None;
        };
        self.intervals.push(now.saturating_duration_since(last));
        self.frames += 1;
        self.drawn += u32::from(viewport_drawn);
        self.longest = self.longest.max(now.saturating_duration_since(last));
        self.last_frame = Some(now);
        let elapsed = now.saturating_duration_since(start);
        if elapsed < WINDOW {
            return None;
        }
        let secs = elapsed.as_secs_f32();
        self.intervals.sort_unstable();
        let p95_ms=self.intervals[(self.intervals.len()*95).div_ceil(100)-1].as_secs_f32()*1000.;
        self.intervals.clear();
        let stats = FrameStats {
            p95_ms,
            fps: self.frames as f32 / secs,
            frame_ms: secs * 1000.0 / self.frames as f32,
            longest_ms: self.longest.as_secs_f32() * 1000.0,
            viewport_fps: self.drawn as f32 / secs,
        };
        self.window_start = Some(now);
        self.frames = 0;
        self.drawn = 0;
        self.longest = Duration::ZERO;
        Some(stats)
    }

    /// 记过帧没有。关掉统计时拿它判要不要清账。
    fn started(&self) -> bool {
        self.window_start.is_some()
    }
}

/// 一份网格有多少个三角形。线与点（无效 TUBI 的 `LineList` 兜底）不算三角形；数据已经搬去渲染世界、主世界
/// 读不到的按 0 算——本库的模型网格不会这样（它们要留在主世界给拾取用），但读数这条路不该因为一份
/// 网格 panic。
pub(crate) fn triangle_count(mesh: &Mesh) -> u64 {
    let corners = match mesh.try_indices_option() {
        Ok(Some(indices)) => indices.len(),
        // 没有索引：顶点按顺序三个一组（布尔预览的结果网格就是这样展平的）。
        Ok(None) => mesh
            .try_attribute(Mesh::ATTRIBUTE_POSITION)
            .map_or(0, |positions| positions.len()),
        Err(_) => 0,
    };
    let triangles = match mesh.primitive_topology() {
        PrimitiveTopology::TriangleList => corners / 3,
        PrimitiveTopology::TriangleStrip => corners.saturating_sub(2),
        _ => 0,
    };
    triangles as u64
}

/// 数一遍场景。`instances` 是全部模型网格实例各自的网格，`drawn` 是其中三维相机此刻画着的那些实例各自的网格
/// （调用方保证它是前者的子集）；`memo` 记这一遍里每份网格的三角形数（还没到的记 `None`），由调用方留着复用，
/// 免得每一遍重新要内存。
///
/// 每个实例每一遍只查一次 `memo`，网格本身每份只看一次：实例数通常是网格份数的几十倍，逐个实例去 `Assets` 里取
/// 网格再数索引，是把同一件事重做几十遍。`memo` 用 Bevy 的定种子哈希而不是标准库的 SipHash：键是进程内的
/// 资产号，不用防着谁来撞；量过（「画出」还没单独过一遍名单的那一版），换成 SipHash 要多花一倍上下的时间。
///
/// 网格还没到（或取失败了）的实例只进「场景」的实例数：它在场景里，但没有三角形可数，显卡也没有东西可画。
fn count_scene(
    instances: impl Iterator<Item = AssetId<Mesh>>,
    drawn: impl Iterator<Item = AssetId<Mesh>>,
    meshes: &Assets<Mesh>,
    memo: &mut HashMap<AssetId<Mesh>, Option<u64>>,
) -> SceneStats {
    memo.clear();
    let mut triangles_of = |id: AssetId<Mesh>| match memo.get(&id) {
        Some(known) => *known,
        None => {
            let counted = meshes.get(id).map(triangle_count);
            memo.insert(id, counted);
            counted
        }
    };
    let mut scene = SceneStats::default();
    for id in instances {
        scene.instances += 1;
        if let Some(triangles) = triangles_of(id) {
            scene.triangles += triangles;
        }
    }
    for id in drawn {
        if let Some(triangles) = triangles_of(id) {
            scene.instances_drawn += 1;
            scene.triangles_drawn += triangles;
        }
    }
    scene.meshes = memo.values().filter(|known| known.is_some()).count() as u64;
    scene
}

/// 适配器报的那几格换成面板上的显卡信息。
pub(crate) fn gpu_info(info: &WgpuAdapterInfo) -> GpuInfo {
    describe_gpu(
        &info.name,
        info.backend.to_str(),
        &format!("{:?}", info.device_type),
        &info.driver,
        &info.driver_info,
        cfg!(target_arch = "wasm32"),
    )
}

/// [`gpu_info`] 的纯函数那一半。`backend` 是 wgpu 的小写后端名（`Backend::to_str`），`device_type` 是设备
/// 类型枚举的 `Debug` 字面。
///
/// 按字面认而不按类型匹配：Bevy 只转出了 `AdapterInfo` 本身，里面这两个枚举的路径要直接依赖 wgpu 才写得出来，
/// 为一行读数给这个 crate 添一个依赖不划算。认不出的字面不编：后端原样报，类型当不知道（面板上就不说）。
fn describe_gpu(
    name: &str,
    backend: &str,
    device_type: &str,
    driver: &str,
    driver_info: &str,
    browser: bool,
) -> GpuInfo {
    let backend = match backend {
        "vulkan" => "Vulkan",
        "dx12" => "DX12",
        "metal" => "Metal",
        // 同一条 GL 后端：浏览器里是 WebGL2，桌面上是 OpenGL / GLES。
        "gl" if browser => "WebGL2",
        "gl" => "OpenGL",
        "webgpu" => "WebGPU",
        other => other,
    };
    let kind = match device_type {
        "DiscreteGpu" => GpuKind::Discrete,
        "IntegratedGpu" => GpuKind::Integrated,
        "VirtualGpu" => GpuKind::Virtual,
        "Cpu" => GpuKind::Software,
        _ => GpuKind::Unknown,
    };
    GpuInfo {
        name: name.trim().to_owned(),
        backend: backend.to_owned(),
        kind,
        driver: driver.trim().to_owned(),
        driver_info: driver_info.trim().to_owned(),
    }
}

/// 渲染器的显存分配器此刻分给本程序的字节数。后端不报（OpenGL / WebGL2）就是 `None`。
fn gpu_memory_bytes(device: &RenderDevice) -> Option<u64> {
    device
        .wgpu_device()
        .generate_allocator_report()
        .map(|report| report.total_allocated_bytes)
}

/// [`collect_view_stats`] 跨帧留着的东西。
#[derive(Default)]
pub(crate) struct StatsScratch {
    meter: FrameMeter,
    /// 结过几窗了：显存按它隔几窗问一次。
    windows: u32,
    /// 上一遍场景数完之后，三维又画过没有。没画过就不用再数（见模块头）。
    redrawn: bool,
    memo: HashMap<AssetId<Mesh>, Option<u64>>,
}

type BatchSources<'w, 's> = (
    Query<'w, 's, &'static super::scene_batches::PresentationBatch>,
    Query<'w, 's, &'static super::scene_dtx::Page>,
);

/// 每帧一次：记帧账，到点了连场景一起结（三维重画过才重数），写进 `View3d` 的读数。统计关着时进门就走。
pub(crate) fn collect_view_stats(
    mut view: ResMut<View3d>,
    mut scratch: Local<StatsScratch>,
    navigation: Option<Res<crate::navigation::Navigation>>,
    cameras: Query<(&Camera, &VisibleEntities), With<ViewportRenderCamera>>,
    instances: Query<&Mesh3d, (With<ModelMesh>, Without<crate::room_space::Boundary>)>,
    (proxies, dtx_pages): BatchSources,
    meshes: Res<Assets<Mesh>>,
    device: Option<Res<RenderDevice>>,
) {
    if !view.stats_enabled {
        // 关掉之前的那半窗不留：留着的话，再打开的头一帧会把关着的那一整段当成「一帧」算进最长帧里。
        if scratch.meter.started() {
            *scratch = StatsScratch::default();
        }
        return;
    }
    let viewport_drawn = cameras.iter().any(|(camera, _)| camera.is_active);
    let frames = scratch.meter.tick(Instant::now(), viewport_drawn);
    scratch.redrawn |= viewport_drawn;

    // 渲染目标每帧对一下：拖动降画质、改视口大小时它当帧就变。值没变不写。
    let target = physical_size(view.size, view.image_scale, view.max_texture_dim).to_array();
    if view.stats.target != target || view.stats.target_scale != view.image_scale {
        view.stats.target = target;
        view.stats.target_scale = view.image_scale;
    }

    // 帧账到点了才往下走。刚打开的那一帧例外：先数一遍场景，不让三角形与实例两行空等半秒。
    let first = view.stats.scene.is_none();
    if frames.is_none() && !first {
        return;
    }
    if frames.is_some() {
        view.stats.frames = frames;
        scratch.windows += 1;
    }
    // 上一遍之后三维没重画过，就是场景没变，不再数。
    if first || scratch.redrawn {
        scratch.redrawn = false;
        // 「画出」：三维相机的可见名单里带 `ModelMesh` 的那些。名单里还有地面网格、三轴、标注这些辅助几何，
        // 它们对不上查询的筛选，`iter_many` 给的是 `Err`，`flatten` 把它们滤掉。视口只有一台离屏相机。
        let in_view: &[Entity] = cameras
            .iter()
            .next()
            .map_or(&[], |(_, visible)| visible.get(TypeId::of::<Mesh3d>()));
        // 展开代理的来源，保持屏幕统计与工程实例数同一口径。
        let originals = in_view.iter().flat_map(|id| {
            proxies
                .get(*id)
                .ok()
                .into_iter()
                .flat_map(|p| p.sources.iter().map(|v| v.0))
                .chain(
                    dtx_pages
                        .get(*id)
                        .ok()
                        .into_iter()
                        .flat_map(|p| p.visible_sources()),
                )
        });
        let mut scene = count_scene(
            instances.iter().map(|mesh| mesh.0.id()),
            instances
                .iter_many(in_view.iter().copied().chain(originals))
                .flatten()
                .map(|mesh| mesh.0.id()),
            &meshes,
            &mut scratch.memo,
        );
        if let Some(nav) = navigation.as_deref() {
            nav.update_stats(&mut scene);
        }
        view.stats.scene = Some(scene);
    }
    if first || scratch.windows.is_multiple_of(MEMORY_EVERY) {
        view.stats.gpu_memory_bytes = device.as_deref().and_then(gpu_memory_bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blank_view;
    use aios_core::RefU64;
    use bevy::asset::{AssetPlugin, RenderAssetUsages};
    use bevy::camera::CameraProjection;
    use bevy::camera::visibility::{VisibilityPlugin, VisibilitySystems};
    use bevy::ecs::system::SystemState;
    use bevy::mesh::MeshPlugin;
    use bevy::render::mesh::Indices;
    use bevy::transform::TransformPlugin;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-3 * b.abs().max(1.0)
    }

    /// 帧账按窗口结：帧率 = 帧数 / 窗口实际跨过的时间，最长一帧单报，三维画了几帧另数；结完清零，上一窗的
    /// 最长帧不带进下一窗。
    #[test]
    fn the_frame_meter_settles_each_window_on_its_own_frames() {
        let t0 = Instant::now();
        let mut meter = FrameMeter::default();
        assert_eq!(meter.tick(t0, true), None, "头一帧只立起点");

        // 16 ms 一帧，第 7 帧拖到 60 ms；三维只画了前 10 帧。第 29 帧落在 508 ms，首次跨过半秒。
        let mut now = 0;
        let mut first = None;
        for frame in 1..=40 {
            now += if frame == 7 { 60 } else { 16 };
            if let Some(stats) = meter.tick(at(t0, now), frame <= 10) {
                first = Some((frame, now, stats));
                break;
            }
        }
        let (frame, closed_at, stats) = first.expect("半秒之内该结一次");
        assert_eq!((frame, closed_at), (29, 508));
        assert!(close(stats.fps, 29.0 / 0.508), "{stats:?}");
        assert!(close(stats.frame_ms, 508.0 / 29.0), "{stats:?}");
        assert!(close(stats.longest_ms, 60.0), "{stats:?}");
        assert!(close(stats.viewport_fps, 10.0 / 0.508), "{stats:?}");

        // 下一窗从 508 ms 起算：匀速 16 ms、三维一帧没画，第 32 帧（512 ms）收口。
        let mut second = None;
        for frame in 1..=40 {
            now += 16;
            if let Some(stats) = meter.tick(at(t0, now), false) {
                second = Some((frame, stats));
                break;
            }
        }
        let (frame, stats) = second.expect("第二窗");
        assert_eq!(frame, 32);
        assert!(close(stats.fps, 62.5), "{stats:?}");
        assert!(
            close(stats.longest_ms, 16.0),
            "上一窗的 60 ms 不该带过来：{stats:?}"
        );
        assert_eq!(stats.viewport_fps, 0.0, "三维这一窗没画");
    }

    /// 一帧卡了三秒：这一窗就是三秒、一帧，帧率照实报，不摊进下一窗。
    #[test]
    fn a_stalled_frame_is_reported_as_it_was() {
        let t0 = Instant::now();
        let mut meter = FrameMeter::default();
        meter.tick(t0, true);
        let stats = meter.tick(at(t0, 3_000), true).expect("一帧就跨过了窗口");
        assert!(close(stats.fps, 1.0 / 3.0), "{stats:?}");
        assert!(close(stats.frame_ms, 3_000.0), "{stats:?}");
        assert!(close(stats.longest_ms, 3_000.0), "{stats:?}");
        // 下一窗干净地起：没到半秒不结。
        assert_eq!(meter.tick(at(t0, 3_016), true), None);
    }

    fn triangle_list(vertices: usize, indices: Option<Vec<u32>>) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0_f32; 3]; vertices]);
        if let Some(indices) = indices {
            mesh.insert_indices(Indices::U32(indices));
        }
        mesh
    }

    fn line_list() -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0_f32; 3]; 4]);
        mesh
    }

    /// 有索引按索引数，没索引按顶点三个一组数；线不是三角形。
    #[test]
    fn triangles_are_counted_from_indices_or_from_vertices() {
        // 4 个顶点、6 个索引：两个三角形（按顶点数会数成一个）。
        assert_eq!(
            triangle_count(&triangle_list(4, Some(vec![0, 1, 2, 0, 2, 3]))),
            2
        );
        assert_eq!(triangle_count(&triangle_list(9, None)), 3);
        assert_eq!(triangle_count(&triangle_list(0, None)), 0);
        assert_eq!(triangle_count(&line_list()), 0);
        let mut strip = Mesh::new(
            PrimitiveTopology::TriangleStrip,
            RenderAssetUsages::default(),
        );
        strip.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0_f32; 3]; 5]);
        assert_eq!(triangle_count(&strip), 3);
    }

    /// 后端与设备类型按 wgpu 的字面认；认不出的不编。同一条 GL 后端，浏览器里叫 WebGL2。
    #[test]
    fn the_adapter_is_described_in_the_words_the_panel_uses() {
        let gpu = describe_gpu(
            " AMD Radeon RX 590 Series ",
            "vulkan",
            "DiscreteGpu",
            "AMD proprietary driver",
            "24.9.1",
            false,
        );
        assert_eq!(gpu.name, "AMD Radeon RX 590 Series");
        assert_eq!(gpu.backend, "Vulkan");
        assert_eq!(gpu.kind, GpuKind::Discrete);
        assert_eq!(
            gpu.driver_text().as_deref(),
            Some("AMD proprietary driver 24.9.1")
        );

        let backend = |raw: &str, browser: bool| describe_gpu("", raw, "Other", "", "", browser);
        assert_eq!(backend("dx12", false).backend, "DX12");
        assert_eq!(backend("metal", false).backend, "Metal");
        assert_eq!(backend("gl", false).backend, "OpenGL");
        assert_eq!(backend("gl", true).backend, "WebGL2");
        assert_eq!(backend("webgpu", true).backend, "WebGPU");
        assert_eq!(backend("noop", false).backend, "noop", "认不出的后端原样报");
        assert_eq!(backend("gl", true).kind, GpuKind::Unknown);

        let kind = |raw: &str| describe_gpu("", "vulkan", raw, "", "", false).kind;
        assert_eq!(kind("IntegratedGpu"), GpuKind::Integrated);
        assert_eq!(kind("VirtualGpu"), GpuKind::Virtual);
        assert_eq!(kind("Cpu"), GpuKind::Software);
        assert_eq!(kind("SomethingNew"), GpuKind::Unknown);
    }

    /// 只挂统计系统的最小应用：一台三维离屏相机，没有渲染设备。
    fn stats_app() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .insert_resource(blank_view())
            .add_systems(PostUpdate, collect_view_stats);
        let camera = app
            .world_mut()
            .spawn((Camera::default(), ViewportRenderCamera))
            .id();
        (app, camera)
    }

    fn spawn_instance(app: &mut App, mesh: Handle<Mesh>) -> Entity {
        app.world_mut()
            .spawn((
                Mesh3d(mesh),
                ModelMesh {
                    edges: true,
                    refno: RefU64(1),
                    owner: RefU64(1),
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [0; 4],
                    line: false,
                    room_shell: false,
                },
            ))
            .id()
    }

    /// 三维相机这一帧画着哪些：直接写它的可见名单，顶替真程序里的可见性检查。
    fn set_in_view(app: &mut App, camera: Entity, entities: &[Entity]) {
        let mut visible = app
            .world_mut()
            .get_mut::<VisibleEntities>(camera)
            .expect("相机自带可见名单");
        let list = visible.get_mut(TypeId::of::<Mesh3d>());
        list.clear();
        list.extend_from_slice(entities);
    }

    fn enable(app: &mut App, on: bool) {
        app.world_mut()
            .resource_mut::<View3d>()
            .set_stats_enabled(on);
    }

    fn reading(app: &App) -> Option<plant_ui::viewport_stats::ViewportStats> {
        app.world().resource::<View3d>().stats().cloned()
    }

    /// 系统在应用里真跑一遍：打开的那一帧就有场景读数。同一份网格摆两处算两份三角形、一种网格；藏着的
    /// （或视野外的）只进场景不进画出；网格还没到的只算一个实例；线算实例不算三角形；不带 `ModelMesh`
    /// 的辅助几何（地面网格、三轴这一类）不数。
    #[test]
    fn the_scene_is_counted_the_frame_the_stats_are_switched_on() {
        let (mut app, camera) = stats_app();
        let (cube, line) = {
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            // 8 个顶点、36 个索引：一个盒子，12 个三角形。
            let cube = meshes.add(triangle_list(8, Some((0..36).map(|i| i % 8).collect())));
            (cube, meshes.add(line_list()))
        };
        let shown = spawn_instance(&mut app, cube.clone());
        // 藏着的（或视野外的）：在场景里，不在相机的名单里。
        spawn_instance(&mut app, cube.clone());
        let wire = spawn_instance(&mut app, line);
        // 网格文件还在路上：句柄有了，资产还没到。
        let pending = spawn_instance(&mut app, Handle::default());
        // 辅助几何：有网格、相机也画着，但不是模型。
        let aid = app.world_mut().spawn(Mesh3d(cube)).id();
        set_in_view(&mut app, camera, &[shown, wire, pending, aid]);

        app.update();
        assert_eq!(reading(&app), None, "没打开就没有读数");
        assert!(
            app.world().resource::<View3d>().stats.scene.is_none(),
            "关着时不该去数场景"
        );

        enable(&mut app, true);
        app.update();
        let stats = reading(&app).expect("打开了");
        assert_eq!(
            stats.scene,
            Some(SceneStats {
                instances: 4,
                instances_drawn: 2,
                triangles: 24,
                triangles_drawn: 12,
                meshes: 2,
            })
        );
        assert_eq!(stats.frames, None, "帧率要等攒满半秒");
        assert_eq!(stats.gpu, None, "测试里没有渲染设备");
        assert_eq!(stats.gpu_memory_bytes, None);
        assert_eq!((stats.target, stats.target_scale), ([16, 16], 1));

        // 关掉：读数收回，留在 `View3d` 上的那份也清空，再打开不闪上一回的数。
        enable(&mut app, false);
        app.update();
        assert_eq!(reading(&app), None);
        assert!(app.world().resource::<View3d>().stats.scene.is_none());
    }

    /// 帧账在应用里结出来：相机画着时三维有帧，相机停下之后界面照样有帧、三维是 0。场景只在三维重画过之后
    /// 再数：画着时新摆的实例，下一次结账就数进去；停画之后摆的不数。真程序里摆一个实例闸门就会把相机叫醒，
    /// 这里没有闸门、相机是手工停的，正好看出停画期间这本账不动。
    /// 走的是真钟（每窗半秒），所以帧率只判有无，不判具体的数。
    #[test]
    fn frames_are_settled_and_the_scene_is_recounted_only_after_a_redraw() {
        let (mut app, camera) = stats_app();
        let cube = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(triangle_list(8, Some((0..36).map(|i| i % 8).collect())));
        enable(&mut app, true);
        let next_window = |app: &mut App| {
            let before = reading(app).and_then(|stats| stats.frames);
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                app.update();
                let frames = reading(app).and_then(|stats| stats.frames);
                if let Some(settled) = frames
                    && frames != before
                {
                    return settled;
                }
                assert!(Instant::now() < deadline, "二十秒还没结出一窗帧账");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let counted = |app: &App| {
            reading(app)
                .and_then(|stats| stats.scene)
                .map(|scene| scene.instances)
        };

        app.update();
        assert_eq!(counted(&app), Some(0), "打开的那一帧先数一遍：场景还是空的");
        spawn_instance(&mut app, cube.clone());
        let active = next_window(&mut app);
        assert!(active.fps > 0.0 && active.frame_ms > 0.0, "{active:?}");
        assert!(active.viewport_fps > 0.0, "相机画着：{active:?}");
        assert!(active.longest_ms >= active.frame_ms * 0.99, "{active:?}");
        assert_eq!(counted(&app), Some(1), "三维画着：结账时重数");

        // 上一窗刚结完就停相机：下一窗从头到尾都是停着的。
        app.world_mut()
            .entity_mut(camera)
            .get_mut::<Camera>()
            .expect("相机")
            .is_active = false;
        spawn_instance(&mut app, cube);
        let idle = next_window(&mut app);
        assert!(idle.fps > 0.0, "界面照常走：{idle:?}");
        assert_eq!(idle.viewport_fps, 0.0, "相机停着：{idle:?}");
        assert_eq!(counted(&app), Some(1), "三维没重画：不重数");
    }

    /// 接上 Bevy 自己的可见性链，摆成真程序的样子：界面那台相机与模型同在缺省层，它的正交视锥把两件模型都罩着；
    /// 三维相机只看得见面前那一件。实体上的 `ViewVisibility` 两件都是 `true`——有相机看得见——「画出」只认三维相机
    /// 自己的名单。照 `ViewVisibility` 数的话，背后那一件也算画出：实机上把整座厂平移出视口，读数一件不减，就是这么
    /// 查出来的。`MeshPlugin` 是算包围盒那两个系统要的；没有相机插件来算视锥，两台相机的视锥手工给。
    #[test]
    fn an_instance_only_the_interface_camera_sees_is_not_counted_as_drawn() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            MeshPlugin,
            TransformPlugin,
            VisibilityPlugin,
        ))
        .insert_resource(blank_view())
        .add_systems(
            PostUpdate,
            collect_view_stats.after(VisibilitySystems::MarkNewlyHiddenEntitiesInvisible),
        );
        // 三维相机在原点朝 -Z 看。
        let viewport = PerspectiveProjection::default().compute_frustum(&GlobalTransform::IDENTITY);
        // 界面相机：窗口那么大的正交视锥，前后各一千个单位（`Camera2d` 的缺省值）。
        let interface = OrthographicProjection {
            area: Rect::new(-800.0, -500.0, 800.0, 500.0),
            ..OrthographicProjection::default_2d()
        }
        .compute_frustum(&GlobalTransform::IDENTITY);
        app.world_mut()
            .spawn((Camera::default(), ViewportRenderCamera, viewport));
        app.world_mut().spawn((Camera::default(), interface));
        let cube = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::default());
        let ahead = spawn_instance(&mut app, cube.clone());
        let behind = spawn_instance(&mut app, cube);
        app.world_mut()
            .entity_mut(ahead)
            .insert(Transform::from_xyz(0.0, 0.0, -10.0));
        app.world_mut()
            .entity_mut(behind)
            .insert(Transform::from_xyz(0.0, 0.0, 10.0));
        // 先空跑两帧：包围盒、世界变换与两台相机的名单都落定了再打开统计。
        app.update();
        app.update();
        enable(&mut app, true);
        app.update();

        for (entity, which) in [(ahead, "面前那件"), (behind, "背后那件")] {
            assert!(
                app.world()
                    .get::<ViewVisibility>(entity)
                    .expect("模型实例带着可见性")
                    .get(),
                "{which}：界面相机看得见它，`ViewVisibility` 该是 true"
            );
        }
        assert_eq!(
            reading(&app).and_then(|stats| stats.scene),
            Some(SceneStats {
                instances: 2,
                instances_drawn: 1,
                triangles: 24,
                triangles_drawn: 12,
                meshes: 1,
            }),
            "背后那件只有界面相机看得见，不该算画出"
        );
    }

    /// 数一遍场景要多久——模块头上那几个数的出处。同一份场景数 11 遍取中位数；实例打散着用网格（相邻的实体
    /// 不用相邻的网格），三分之一不在相机的可见名单里。只打印，不判对错：耗时跟机器走。
    ///
    /// `cargo test -p plant-ui-view3d --lib scene_count_timing -- --ignored --nocapture`
    ///
    /// 这样跑是调试构建（本 crate 不优化）；再加 `--config profile.dev.package.plant-ui-view3d.opt-level=3`
    /// 是发行版的优化级别。
    #[test]
    #[ignore = "手动实测：只打印数一遍场景的耗时，用 --ignored --nocapture 显式跑"]
    fn scene_count_timing() {
        for (instances, distinct) in [
            (50_000_u64, 2_000_u64),
            (200_000, 5_000),
            (1_000_000, 20_000),
        ] {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, AssetPlugin::default()))
                .init_asset::<Mesh>();
            let handles: Vec<Handle<Mesh>> = {
                let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
                (0..distinct)
                    .map(|_| meshes.add(triangle_list(8, Some((0..36).map(|i| i % 8).collect()))))
                    .collect()
            };
            let mut in_view = Vec::with_capacity(instances as usize);
            for i in 0..instances {
                let mesh = handles[(i.wrapping_mul(2_654_435_761) % distinct) as usize].clone();
                let entity = spawn_instance(&mut app, mesh);
                // 每三个里有一个不进名单（藏着的、视野外的）。
                if i % 3 != 0 {
                    in_view.push(entity);
                }
            }
            // Bevy 交出来的名单是按实体号排过的。
            in_view.sort_unstable();
            let world = app.world_mut();
            let mut state = SystemState::<Query<&Mesh3d, With<ModelMesh>>>::new(world);
            let world = &*world;
            let query = state.get(world).expect("只读查询取得到");
            let meshes = world.resource::<Assets<Mesh>>();
            let mut memo = HashMap::default();
            let mut scene = SceneStats::default();
            let mut times: Vec<Duration> = (0..11)
                .map(|_| {
                    let start = Instant::now();
                    scene = count_scene(
                        query.iter().map(|mesh| mesh.0.id()),
                        query
                            .iter_many(&in_view)
                            .flatten()
                            .map(|mesh| mesh.0.id()),
                        meshes,
                        &mut memo,
                    );
                    start.elapsed()
                })
                .collect();
            times.sort();
            eprintln!(
                "{instances} 个实例 / {distinct} 份网格：中位 {:?}（{:?} – {:?}），{scene:?}",
                times[5], times[0], times[10]
            );
        }
    }
}
