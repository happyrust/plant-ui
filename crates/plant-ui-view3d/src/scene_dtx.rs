//! E3D 分页绘制。按空间和实际材质分页，页内相同网格共享局部几何。
//! 原始实体始终承担拾取和工程状态。只在主相机可见列表中替换已就绪的对象。
use super::*;
use bevy::ecs::{entity::EntityHashMap, system::SystemParam};
#[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
mod buffer;
#[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
use buffer::{BufferMaterial, GpuPageBuffer, PageBuffer};
mod compact;
mod geometry;
mod storage;
use geometry::{ADDRESS, PageBuilder, Part, plan};
use storage::{
    PageAssets, PageLayout, PageMaterial, PageResources, Selection, Storage, TRANSFORM_BYTES,
};

use crate::e3d_look::material::SglLookParams;
use bevy::{
    asset::{AssetPath, embedded_path},
    camera::visibility::{NoFrustumCulling, VisibleEntities},
    mesh::MeshVertexBufferLayoutRef,
    pbr::{Material, MaterialPipeline, MaterialPipelineKey},
    reflect::TypePath,
    render::render_resource::{
        AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError,
    },
    shader::ShaderRef,
};

const MIN_OBJECTS: usize = 4;
const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
struct DtxMaterial {
    #[uniform(0)]
    params: SglLookParams,
    #[texture(1, dimension = "cube")]
    #[sampler(2)]
    env: Option<Handle<Image>>,
    #[texture(3, filterable = false, visibility(vertex))]
    geometry: Handle<Image>,
    #[texture(4, filterable = false, visibility(vertex))]
    objects: Handle<Image>,
    #[texture(5, filterable = false, visibility(vertex))]
    mask: Handle<Image>,
}

impl Material for DtxMaterial {
    fn vertex_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("dtx.wesl")).with_source("embedded"),
        )
    }
    fn prepass_vertex_shader() -> ShaderRef {
        Self::vertex_shader()
    }
    fn fragment_shader() -> ShaderRef {
        SglLookMaterial::fragment_shader()
    }
    fn prepass_fragment_shader() -> ShaderRef {
        SglLookMaterial::prepass_fragment_shader()
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        specialize_page(descriptor, layout)
    }
}

fn specialize_page(
    descriptor: &mut RenderPipelineDescriptor,
    layout: &MeshVertexBufferLayoutRef,
) -> Result<(), SpecializedMeshPipelineError> {
    descriptor.vertex.buffers = vec![layout.0.get_layout(&[ADDRESS.at_shader_location(0)])?];
    descriptor.primitive.cull_mode = None;
    Ok(())
}

use bevy::pbr::{SpecializedMaterialPipelineCache, SpecializedPrepassMaterialPipelineCache};
use bevy::render::{
    extract_resource::{ExtractResource, ExtractResourcePlugin},
    render_asset::RenderAssets,
    render_resource::{CachedPipelineState, PipelineCache, TexelCopyBufferLayout},
    renderer::RenderQueue,
    sync_world::MainEntity,
    texture::GpuImage,
};
use std::any::TypeId;
use std::sync::Mutex;

#[derive(Resource, Clone, Default)]
struct Ready(Arc<Mutex<HashMap<(Entity, u64), Receipt>>>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Receipt {
    Uploaded,
    Pipelines,
    Failed(&'static str),
}

#[derive(Clone)]
struct Pending {
    generation: u64,
    entity: Entity,
    resources: PageResources,
    uploaded: bool,
}

/// 和本帧的相机名单一起提取，避免流水线绘制时主世界抢先写入下一帧的显隐。
#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(RenderApp)]
struct Updates {
    masks: Vec<(PageResources, Vec<u8>)>,
    compact: compact::Frame,
    pending: Vec<Pending>,
    normal_prepass: bool,
    timing: bool,
    generation: u64,
}

#[derive(Component)]
pub(super) struct Page {
    generation: u64,
    material: AssetId<SglLookMaterial>,
    resources: PageResources,
    uploaded: bool,
    sources: Vec<Entity>,
    triangles: usize,
    compact: Option<compact::Rows>,
    // 诊断和可见索引共用掩码行号。
    row_triangles: Vec<u32>,
    active: Vec<u8>,
    next: Vec<u8>,
    in_view: bool,
    ready: bool,
}

impl Page {
    pub(super) fn occlusion_rows(&self) -> (&[Entity], &[u8], usize) {
        (&self.sources, &self.active, self.triangles)
    }

    // 统计与着色器共用当前掩码。只展开本帧确实由该页绘制的来源。
    pub(super) fn visible_sources(&self) -> impl Iterator<Item = Entity> + '_ {
        self.sources
            .iter()
            .zip(&self.active)
            .filter_map(|(&entity, &mask)| (mask != 0).then_some(entity))
    }

    fn next_visible_triangles(&self) -> usize {
        self.row_triangles
            .iter()
            .zip(&self.next)
            .filter_map(|(&n, &mask)| (mask != 0).then_some(n as usize))
            .sum()
    }

    fn receive(&mut self, receipt: Receipt) -> bool {
        if self.ready || (receipt == Receipt::Uploaded && self.uploaded) {
            return false;
        }
        self.uploaded = true;
        self.ready = receipt == Receipt::Pipelines;
        true
    }
}

#[derive(Resource)]
struct PageSettings {
    threshold: usize,
    spatial: bool,
    compact: bool,
    auto: bool,
}

// Bevy 0.20 的网格特化会跳过缺少 RenderMesh 的实体。先上传资产，收到回执后
// 再挂 Mesh3d 和材质，保证第一次进入相机名单时网格已经存在。
struct StagedPage {
    entity: Entity,
    mesh: Handle<Mesh>,
    material: PageMaterial,
}

#[derive(Resource, Default)]
pub(super) struct Cache {
    // 新到的实体只追加尚未覆盖的部分。已有页在等候网络时继续绘制。
    planned: bool,
    suspended: bool,
    generation: u64,
    look: Option<ViewportLook>,
    colour_revision: u64,
    queue: VecDeque<Vec<Part>>,
    pages: HashSet<Entity>,
    staged: Vec<StagedPage>,
    mesh_ids: HashSet<AssetId<Mesh>>,
    inputs: HashMap<Entity, (AssetId<Mesh>, GlobalTransform)>,
    quiet_frames: u8,
    slots: EntityHashMap<(Entity, usize)>,
    bytes: usize,
    triangles: usize,
    spatial_pages: usize,
    compact_source_bytes: usize,
    planning_us: u128,
    last_report: Option<(usize, usize)>,
    ready_count: usize,
    warmup_frames: u8,
    building_since: Option<Instant>,
    oversized: usize,
    initial_totals: scene_upload::RenderTotals,
}

impl Cache {
    pub(super) fn settled(&self) -> bool {
        self.planned
            && !self.suspended
            && self.queue.is_empty()
            && self.pages.len() == self.ready_count
    }

    // 等待管线时保留有限的活动帧。上传回执到达后重新唤醒，长期失败时保留原件并允许空闲停画。
    fn needs_warmup(&mut self, progress: bool) -> bool {
        if self.suspended || self.ready_count + self.staged.len() == self.pages.len() {
            self.warmup_frames = 0;
            return false;
        }
        if progress {
            self.warmup_frames = 12;
        }
        let warm = self.warmup_frames > 0;
        self.warmup_frames = self.warmup_frames.saturating_sub(1);
        warm
    }
}

#[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
#[derive(Resource)]
struct DeviceSupport(Result<(), &'static str>);

/// 网页将已成功申请的 WebGPU 设备交给 Bevy 前，读取设备实际获准的限额。
#[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
pub fn configure_dtx_device(app: &mut App, device: &RenderDevice) {
    if !enabled() || !scene_hints::enabled("scene_dtx_buffer", false) {
        return;
    }
    let support = device
        .wgpu_device()
        .as_webgpu()
        .ok_or("backend")
        .and_then(|gpu| {
            // 兼容模式可另行限制顶点阶段。wgpu 30 的通用 Limits 尚未包含此字段。
            let limits = js_sys::Reflect::get(gpu.as_ref(), &"limits".into())
                .map_err(|_| "device_limits")?;
            let vertex = js_sys::Reflect::get(&limits, &"maxStorageBuffersInVertexStage".into())
                .map_err(|_| "device_limits")?
                .as_f64()
                .map(|v| v as u32);
            buffer::check_limits(&device.limits(), vertex)
        });
    app.insert_resource(DeviceSupport(support));
}

/// 网页的大型 E3D 场景自动使用 DTX。显式请求旧合批保留旧行为。
pub(super) fn enabled() -> bool {
    scene_hints::enabled(
        "scene_dtx",
        cfg!(target_arch = "wasm32") && !scene_hints::enabled("scene_batch", false),
    )
}

pub(super) fn install(app: &mut App) {
    if !enabled() {
        return;
    }
    embedded_asset!(app, "dtx.wesl");
    let requested = scene_hints::enabled("scene_dtx_buffer", false);
    #[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
    let support = app
        .world()
        .get_resource::<DeviceSupport>()
        .map_or(Err("device_unavailable"), |s| s.0);
    #[cfg(not(all(target_arch = "wasm32", feature = "dtx-buffer")))]
    let support = Err("backend");
    let selection = Selection::choose(requested, support);
    #[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
    if selection.active == Some(Storage::Buffer) {
        buffer::install(app);
    }
    app.insert_resource(selection);
    let compact = scene_hints::enabled("scene_dtx_compact", true);
    let ready = Ready::default();
    app.add_plugins(MaterialPlugin::<DtxMaterial>::default())
        .insert_resource(PageSettings {
            threshold: if scene_hints::enabled("scene_dtx", false) {
                MIN_OBJECTS
            } else {
                2048
            },
            spatial: scene_hints::enabled("scene_dtx_spatial", true),
            compact,
            auto: motion_quality::Settings::configured().is_some(),
        })
        .init_resource::<Cache>()
        .init_resource::<Updates>()
        .insert_resource(ready.clone())
        .add_plugins(ExtractResourcePlugin::<Updates>::default())
        .add_systems(
            PostUpdate,
            prepare
                .after(mesh_lod::select)
                .after(scene_batches::prepare)
                .before(render_gate::gate_viewport_render),
        )
        .add_systems(
            PostUpdate,
            filter_draws
                .after(scene_batches::filter_draws)
                .before(motion_quality::finish)
                .before(navigation::draw_batches)
                .before(stats::collect_view_stats)
                .before(scene_load::observe_visible),
        );
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        if compact {
            compact::install(render);
        }
        render
            .insert_resource(ready)
            .add_systems(
                Render,
                write_masks
                    .before(render_system)
                    .in_set(RenderSystems::Render),
            )
            .add_systems(
                Render,
                confirm.after(render_system).in_set(RenderSystems::Render),
            );
    }
}

#[derive(SystemParam)]
struct PageUploads<'w> {
    images: Res<'w, RenderAssets<GpuImage>>,
    #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
    buffers: Option<Res<'w, RenderAssets<GpuPageBuffer>>>,
}
impl PageUploads<'_> {
    fn uploaded(&self, resources: PageResources) -> Result<bool, &'static str> {
        match resources {
            PageResources::Texture(ids) => Ok(ids.iter().all(|id| self.images.get(*id).is_some())),
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            PageResources::Buffer(ids) => {
                let buffers = self.buffers.as_deref().ok_or("buffer_unavailable")?;
                let mut ready = true;
                for id in ids {
                    ready &= match buffers.get(id) {
                        Some(gpu) => gpu.validated()?,
                        None => false,
                    };
                }
                Ok(ready)
            }
        }
    }
}

fn write_masks(
    updates: Res<Updates>,
    assets: PageUploads,
    queue: Res<RenderQueue>,
    mut totals: Local<(u64, u64, u64)>,
) {
    if updates.masks.is_empty() {
        return;
    }
    if totals.0 != updates.generation {
        *totals = (updates.generation, 0, 0);
    }
    let first = totals.1 == 0;
    let before = totals.1;
    for (resources, mask) in &updates.masks {
        match resources {
            PageResources::Texture([_, _, id]) => {
                if let Some(gpu) = assets.images.get(*id) {
                    queue.write_texture(
                        gpu.texture.as_image_copy(),
                        mask,
                        TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(mask.len() as u32),
                            rows_per_image: Some(1),
                        },
                        gpu.texture_descriptor.size,
                    );
                } else {
                    continue;
                }
            }
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            PageResources::Buffer([_, _, id]) => {
                if let Some(gpu) = assets.buffers.as_deref().and_then(|b| b.get(*id)) {
                    queue.write_buffer(&gpu.data, 0, mask);
                } else {
                    continue;
                }
            }
        }
        totals.1 += 1;
        totals.2 += mask.len() as u64;
    }
    if updates.timing && totals.1 != before && (first || totals.1 / 1024 != before / 1024) {
        log(format!(
            r#"[plant-batch] {{"event":"mask","generation":{},"writes":{},"bytes":{}}}"#,
            totals.0, totals.1, totals.2
        ));
    }
}

fn pipeline_ready(state: &CachedPipelineState) -> Result<bool, &'static str> {
    use bevy::shader::ShaderCacheError;
    match state {
        CachedPipelineState::Ok(_) => Ok(true),
        CachedPipelineState::Err(
            ShaderCacheError::ProcessShaderError(_) | ShaderCacheError::CreateShaderModule(_),
        ) => Err("shader"),
        _ => Ok(false),
    }
}

/// 代理先用全零掩码进入渲染世界。两个管线都可用才允许主世界替换原件。
fn confirm(
    updates: Res<Updates>,
    ready: Res<Ready>,
    assets: PageUploads,
    pipelines: Res<PipelineCache>,
    forward: Res<SpecializedMaterialPipelineCache>,
    prepass: Res<SpecializedPrepassMaterialPipelineCache>,
) {
    if updates.pending.is_empty() {
        return;
    }
    let mut ready = ready.0.lock().unwrap_or_else(|e| e.into_inner());
    for waiting in &updates.pending {
        let id = (waiting.entity, waiting.generation);
        if !waiting.uploaded {
            match assets.uploaded(waiting.resources) {
                Ok(false) => continue,
                Err(reason) => {
                    ready.insert(id, Receipt::Failed(reason));
                    continue;
                }
                Ok(true) => {
                    // 数据上传可能晚于空闲停画，只在完成时唤醒一次。
                    ready.entry(id).or_insert(Receipt::Uploaded);
                }
            }
        }
        let key = MainEntity::from(waiting.entity);
        for (view, map) in forward.iter() {
            let Some(&p) = map.get(&key) else {
                continue;
            };
            let main = pipeline_ready(pipelines.get_render_pipeline_state(p));
            let depth = if updates.normal_prepass {
                prepass
                    .get(view)
                    .and_then(|m| m.get(&key))
                    .map_or(Ok(false), |(_, p, _)| {
                        pipeline_ready(pipelines.get_render_pipeline_state(*p))
                    })
            } else {
                Ok(true)
            };
            let receipt = match (main, depth) {
                (Err(reason), _) | (_, Err(reason)) => Receipt::Failed(reason),
                (Ok(true), Ok(true)) => Receipt::Pipelines,
                _ => continue,
            };
            ready.insert(id, receipt);
            break;
        }
    }
}

type Parts<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static ModelMesh,
        &'static GlobalTransform,
        &'static Mesh3d,
        &'static MeshMaterial3d<SglLookMaterial>,
        Has<RenderLayers>,
        &'static ModelPickTarget,
        Option<&'static bevy::camera::primitives::Aabb>,
    ),
>;

type ChangedParts<'w, 's> = Query<
    'w,
    's,
    (Entity, Ref<'static, Mesh3d>, Ref<'static, GlobalTransform>),
    (
        With<ModelMesh>,
        Or<(Changed<Mesh3d>, Changed<GlobalTransform>)>,
    ),
>;

#[derive(SystemParam)]
struct Changes<'w, 's> {
    events: MessageReader<'w, 's, AssetEvent<Mesh>>,
    mat_events: MessageReader<'w, 's, AssetEvent<SglLookMaterial>>,
    changed: ChangedParts<'w, 's>,
    removed: RemovedComponents<'w, 's, ModelMesh>,
}
impl Changes<'_, '_> {
    fn read(&mut self, cache: &Cache, pages: &Query<&mut Page>) -> (bool, bool, bool) {
        let mut source_changed = false;
        let mut appended = false;
        for (entity, mesh, world) in &self.changed {
            if let Some((id, original)) = cache.inputs.get(&entity) {
                source_changed |= *id != mesh.0.id() || *original != *world;
            } else if mesh.is_added() {
                appended = true;
            }
        }
        let retired = self
            .removed
            .read()
            .any(|entity| cache.inputs.contains_key(&entity));
        self.removed.clear();
        for event in self.events.read() {
            if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = event {
                source_changed |= cache.mesh_ids.contains(id);
            }
        }
        for event in self.mat_events.read() {
            if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = event {
                source_changed |= pages.iter().any(|page| page.material == *id)
                    || cache
                        .queue
                        .iter()
                        .any(|group| group.first().is_some_and(|p| p.material == *id));
            }
        }

        (source_changed, appended, retired)
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    mut commands: Commands,
    view: Res<View3d>,
    mut cache: ResMut<Cache>,
    parts: Parts,
    mut meshes: ResMut<Assets<Mesh>>,
    materials: Res<Assets<SglLookMaterial>>,
    mut assets: PageAssets,
    settings: Res<PageSettings>,
    uploads: Option<Res<scene_upload::Uploads>>,
    mut changes: Changes,
    clip: Res<room_clip::RoomClip>,
    holes: Res<virtual_hole::HolePreview>,
    mut spatial: ResMut<scene_batches::SpatialBatches>,
    ready: Res<Ready>,
    mut pages: Query<&mut Page>,
    lod: Option<Res<mesh_lod::DisplayMeshes>>,
) {
    let mut progress = false;
    let mut failed = false;
    {
        let mut receipts = ready.0.lock().unwrap_or_else(|e| e.into_inner());
        for ((id, generation), receipt) in receipts.drain() {
            let Ok(mut page) = pages.get_mut(id) else {
                continue;
            };
            if generation != page.generation || !cache.pages.contains(&id) {
                continue;
            }
            if let Receipt::Failed(reason) = receipt {
                assets.selection.fallback(reason);
                failed = true;
                break;
            }
            if page.receive(receipt) {
                if page.ready {
                    cache.ready_count += 1;
                    commands.entity(id).remove::<NoFrustumCulling>();
                }
                progress = true;
            }
        }
    }
    let supported = assets.selection.active.is_some()
        && !mesh_lod::owns_display(lod.as_deref(), &view);
    // 测量等暂时使用原始绘制。选中、悬停、隔离、X-Ray 根据实际材质和可见名单逐件回退。
    let suspend = mesh_lod::exact_required(&view, Some(&clip), Some(&holes))
        || !view.clearance_targets.is_empty();
    let pending = view.has_pending_scene();
    let (source_changed, appended, retired) = changes.read(&cache, &pages);
    let reset = failed
        || source_changed
        || retired
        || !supported
        || (cache.look.is_some() && cache.colour_revision != view.colours.revision)
        || cache.look.is_some_and(|look| look != view.look);
    if reset && (cache.planned || !cache.inputs.is_empty()) {
        if view.load_tracker.timing && !cache.pages.is_empty() {
            log(format!(
                r#"[plant-batch] {{"event":"reset","pages":{},"ready":{},"changed":{},"removed":{}}}"#,
                cache.pages.len(),
                cache.ready_count,
                source_changed,
                retired
            ));
        }
        for id in cache.pages.drain() {
            commands.entity(id).try_despawn();
        }
        let generation = cache.generation.wrapping_add(1);
        *cache = Cache {
            generation,
            colour_revision:view.colours.revision,
            ..default()
        };
        spatial.redraw = true;
    }
    let Some(storage) = assets.selection.active.filter(|_| supported) else {
        return;
    };
    let mut redraw = progress || cache.suspended != suspend;
    cache.suspended = suspend;
    if appended || pending {
        cache.planned = false;
        cache.quiet_frames = 0;
    }
    if !pending && !suspend && !cache.planned {
        cache.quiet_frames = cache.quiet_frames.saturating_add(1);
        if cache.quiet_frames >= 4 {
            cache.look = Some(view.look);
            cache.colour_revision=view.colours.revision;
            cache.planned = true;
            if parts.iter().len() >= settings.threshold && cache.bytes < MAX_BYTES {
                // 上轮仍有待构建的页时，保留原有预算优先级。
                let budget =
                    (settings.spatial && cache.queue.is_empty()).then_some(MAX_BYTES - cache.bytes);
                let started = view.load_tracker.timing.then(Instant::now);
                let (additional, spatial_pages) =
                    plan(&parts, &meshes, &materials, &cache.inputs, budget, storage);
                if let Some(started) = started {
                    cache.planning_us += started.elapsed().as_micros();
                }
                if !additional.is_empty() {
                    cache.generation = cache.generation.wrapping_add(1);
                    cache.last_report = None;
                    if view.load_tracker.timing && cache.building_since.is_none() {
                        cache.building_since = Some(Instant::now());
                        cache.initial_totals =
                            uploads.as_deref().map(|u| u.totals).unwrap_or_default();
                    }
                    for p in additional.iter().flatten() {
                        cache.mesh_ids.insert(p.mesh);
                        cache.inputs.insert(p.entity, (p.mesh, p.world));
                    }
                    cache.spatial_pages += spatial_pages;
                    cache.queue.extend(additional);
                }
            }
        }
    }
    let start = Instant::now();
    let mut uploaded = 0;
    while !suspend
        && !pending
        && let Some(mut group) = cache.queue.pop_front()
    {
        let id = group[0].material;
        let Some(mat) = materials.get(id) else {
            continue;
        };
        // 只改变已入选页内的顺序，保留页边界、共享几何及原件映射。
        // 把小件放在连续前缀，密集页可只缩短 draw 范围，无需上传索引。
        if settings.auto {
            group.sort_by_cached_key(|p| {
                let Ok((_, model, world, _, _, _, target, bounds)) = parts.get(p.entity) else {
                    return u32::MAX;
                };
                if model.room_shell || scene_batches::protected(&target.noun) {
                    return u32::MAX;
                }
                bounds
                    .and_then(|b| scene_blocks::Sphere::from_bounds(b, world))
                    .map_or(u32::MAX, |ball| ball.radius().to_bits())
            });
        }
        let mut builder = PageBuilder::default();
        let mut row_triangles = Vec::new();
        let record_rows = settings.compact || view.load_tracker.timing || settings.auto;
        if record_rows {
            row_triangles.reserve_exact(group.len());
        }
        for part in group {
            let Some(mesh) = meshes.get(part.mesh) else {
                continue;
            };
            let accepted = builder.push(&part, mesh);
            if accepted && record_rows {
                row_triangles.push(part.triangles());
            }
        }
        let layout = builder.layout(storage);
        let bytes = layout.bytes();
        if !builder.admitted(layout, cache.bytes) {
            if start.elapsed() >= Duration::from_millis(4) {
                break;
            }
            continue;
        }
        cache.bytes += bytes;
        if let Some(limit) = assets.budget.as_ref().and_then(|b| b.max_bytes) {
            cache.oversized += layout.oversized(limit);
        }
        uploaded += bytes;
        let triangles = builder.triangles();
        cache.triangles += triangles;
        let geometry::PackedPage {
            mesh,
            geometry,
            transforms,
            sources,
        } = builder.finish();
        let (material, resources) = assets.create(mat, geometry, transforms, sources.len());
        let count = sources.len();
        let entity = commands.spawn_empty().id();
        for (row, &source) in sources.iter().enumerate() {
            cache.slots.insert(source, (entity, row));
        }
        let page = Page {
            generation: cache.generation,
            material: id,
            resources,
            uploaded: false,
            sources,
            triangles,
            compact: if settings.compact {
                compact::Rows::new(&mesh, &mut cache.compact_source_bytes)
            } else {
                None
            },
            row_triangles,
            active: vec![0; count],
            next: vec![0; count],
            in_view: false,
            ready: false,
        };
        commands.entity(entity).insert(page);
        cache.staged.push(StagedPage {
            entity,
            mesh: meshes.add(mesh),
            material,
        });
        cache.pages.insert(entity);
        if uploaded >= 6 * 1024 * 1024 || start.elapsed() >= Duration::from_millis(5) {
            break;
        }
    }
    if let Some(uploads) = uploads.as_deref() {
        cache.staged.retain(|stage| {
            if !uploads.prepared(stage.mesh.id()) {
                return true;
            }
            let mut entity = commands.entity(stage.entity);
            stage.material.attach(&mut entity);
            entity.insert((
                Mesh3d(stage.mesh.clone()),
                Transform::IDENTITY,
                Visibility::Visible,
                // 预热阶段整张掩码为零，视野外的页也能完成特化。
                NoFrustumCulling,
                NotShadowCaster,
                NotShadowReceiver,
            ));
            redraw = true;
            false
        });
    }
    let warmup = cache.needs_warmup(redraw);
    if redraw || warmup {
        spatial.redraw = true;
    }
    if view.load_tracker.timing
        && cache.planned
        && !cache.pages.is_empty()
        && cache.queue.is_empty()
    {
        let mark = (cache.pages.len(), cache.ready_count);
        if cache.last_report != Some(mark) && (cache.last_report.is_none() || mark.0 == mark.1) {
            cache.last_report = Some(mark);
            let ready_ms = if mark.0 == mark.1 {
                cache
                    .building_since
                    .take()
                    .map_or(0, |t| t.elapsed().as_millis())
            } else {
                0
            };
            let totals = uploads.as_deref().map(|u| u.totals).unwrap_or_default();
            let msg = format!(
                r#"[plant-batch] {{"pages":{},"ready":{},"objects":{},"triangles":{},"bytes":{},"backlog":{},"oversized_assets":{},"ready_ms":{},"render_upload_bytes":{},"over_budget_frames":{},"storage":"{}","buffer_requested":{},"fallback_reason":"{}","generation":{},"spatial":{},"spatial_pages":{},"planning_us":{},"compact":{},"compact_source_bytes":{}}}"#,
                mark.0,
                mark.1,
                cache.slots.len(),
                cache.triangles,
                cache.bytes,
                mark.0.saturating_sub(mark.1),
                cache.oversized,
                ready_ms,
                totals.bytes.saturating_sub(cache.initial_totals.bytes),
                totals
                    .over_budget_frames
                    .saturating_sub(cache.initial_totals.over_budget_frames),
                storage.name(),
                assets.selection.requested,
                assets.selection.reason,
                cache.generation,
                settings.spatial,
                cache.spatial_pages,
                cache.planning_us,
                settings.compact,
                cache.compact_source_bytes
            );
            log(msg);
        }
    }
}

fn log(msg: String) {
    #[cfg(target_arch = "wasm32")]
    web_sys::console::info_1(&msg.into());
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{msg}");
}

#[derive(Clone, Copy)]
struct DrawCounts {
    generation: u64,
    total: usize,
    ready: usize,
    in_view: usize,
    submitted_pages: usize,
    submitted_triangles: usize,
    pending: usize,
    staging: usize,
    replaced: usize,
}
impl DrawCounts {
    fn changed(&self, prev: Self, objects: usize) -> bool {
        self.generation != prev.generation
            || self.total != prev.total
            || self.ready != prev.ready
            || self.in_view != prev.in_view
            || self.submitted_pages != prev.submitted_pages
            || self.submitted_triangles != prev.submitted_triangles
            || self.pending != prev.pending
            || self.staging != prev.staging
            // 全部进入或离开视野时必须发出准确回执，即使只有一个实例发生变化。
            || (self.replaced == objects) != (prev.replaced == objects)
            || (self.replaced == 0) != (prev.replaced == 0)
            || self.replaced.abs_diff(prev.replaced) > 512
    }
}

#[derive(SystemParam)]
struct MotionView<'w> {
    view: Option<Res<'w, View3d>>,
    quality: Option<ResMut<'w, motion_quality::Quality>>,
}

fn filter_draws(
    navigation: Option<Res<navigation::Navigation>>,
    cache: Res<Cache>,
    mut viewport: MotionView,
    mut last: Local<Option<DrawCounts>>,
    mut updates: ResMut<Updates>,
    mut cameras: Query<
        (Entity, &Camera, &mut VisibleEntities, Has<NormalPrepass>),
        With<ViewCamera>,
    >,
    mut pages: Query<&mut Page>,
    parts: Query<(&MeshMaterial3d<SglLookMaterial>, Has<RenderLayers>), With<ModelMesh>>,
) {
    updates.masks.clear();
    updates.compact.reset(cache.bytes);
    updates.timing = viewport
        .view
        .as_ref()
        .is_some_and(|v| v.load_tracker.timing);
    updates.generation = cache.generation;
    // 停画时仍须把上一次可见的待预热页交给渲染世界，直到数据上传完毕。
    if navigation.as_deref().is_some_and(|n| n.active()) {
        updates.pending.clear();
        *last = None;
        return;
    }
    if cache.pages.is_empty() || cache.suspended {
        updates.pending.clear();
    }
    if cache.pages.is_empty() {
        return;
    }
    for (camera_id, camera, mut visible, normal) in &mut cameras {
        if !camera.is_active {
            continue;
        }
        updates.pending.clear();
        updates.normal_prepass = normal;
        updates.compact.begin_view(camera_id);
        let list = visible.get_mut(TypeId::of::<Mesh3d>());
        if cache.suspended {
            list.retain(|entity| !cache.pages.contains(entity));
            *last = None;
            continue;
        }
        for mut p in &mut pages {
            p.next.fill(0);
            p.in_view = false;
        }
        // 可见列表中原件可能先于页出现，先标记本相机可用的页。
        let mut in_view = 0;
        for &entity in list.iter() {
            if let Ok(mut page) = pages.get_mut(entity) {
                if page.ready {
                    in_view += usize::from(!page.in_view);
                    page.in_view = true;
                } else {
                    updates.pending.push(Pending {
                        generation: page.generation,
                        entity,
                        resources: page.resources,
                        uploaded: page.uploaded,
                    });
                }
            }
        }
        let before = list.len();
        let mut motion = viewport.quality.as_deref_mut().filter(|q| q.visiting());
        let stage_start = (updates.timing && motion.is_some()).then(Instant::now);
        updates.compact.trim = motion.as_ref().is_some_and(|q| q.level() > 0);
        let mut omitted = 0;
        let mut visible_in_pages = 0u64;
        list.retain(|entity| {
            if let Some(q) = motion.as_deref_mut()
                && q.omit(*entity)
            {
                omitted += 1;
                return false;
            }
            let Some(&(page, row)) = cache.slots.get(entity) else {
                return true;
            };
            let Ok(mut p) = pages.get_mut(page) else {
                return true;
            };
            if !p.in_view
                || !matches!(parts.get(*entity), Ok((mat, false)) if mat.0.id() == p.material)
            {
                return true;
            }
            debug_assert_eq!(p.sources[row], *entity);
            if motion.is_some() {
                visible_in_pages += u64::from(p.row_triangles[row]);
            }
            p.next[row] = 255;
            false
        });
        let mut draw = DrawCounts {
            generation: cache.generation,
            total: cache.pages.len(),
            ready: cache.ready_count,
            in_view,
            submitted_pages: 0,
            submitted_triangles: 0,
            pending: updates.pending.len(),
            staging: cache.staged.len(),
            replaced: before - list.len() - omitted,
        };
        // 已就绪且没有可见来源的页不提交。未就绪的页以零掩码预热。
        list.retain(|entity| {
            if let Ok(mut page) = pages.get_mut(*entity)
                && page.ready
            {
                if !page.next.contains(&255) {
                    return false;
                }
                updates.compact.include(*entity, &mut page);
                if updates.timing || motion.is_some() {
                    draw.submitted_pages += 1;
                    draw.submitted_triangles += page.triangles;
                }
            }
            true
        });
        // 优先安排索引负载小的页，绘制名单本身不改变顺序。
        updates.compact.order();
        if let Some(q) = motion {
            q.account_pages(draw.submitted_triangles as u64, visible_in_pages);
            updates.compact.feedback = q.submission();
            if let Some(start) = stage_start {
                q.add_filter_time(start.elapsed());
            }
        }
        if updates.timing
            && cache.planned
            && cache.queue.is_empty()
            && last.is_none_or(|prev| draw.changed(prev, cache.slots.len()))
        {
            let visible_triangles: usize = pages.iter().map(Page::next_visible_triangles).sum();
            log(format!(
                r#"[plant-batch] {{"event":"draw","total":{},"ready":{},"in_view":{},"pending":{},"staging":{},"outside":{},"replaced":{},"draw_list":{},"submitted_pages":{},"submitted_triangles":{},"visible_triangles":{}}}"#,
                draw.total,
                draw.ready,
                draw.in_view,
                draw.pending,
                draw.staging,
                draw.total
                    .saturating_sub(draw.in_view + draw.pending + draw.staging),
                draw.replaced,
                list.len(),
                draw.submitted_pages,
                draw.submitted_triangles,
                visible_triangles
            ));
            *last = Some(draw);
        }
        for mut page in &mut pages {
            if page.active != page.next {
                updates
                    .masks
                    .push((page.resources, page.resources.mask(&page.next)));
                let page = &mut *page;
                std::mem::swap(&mut page.active, &mut page.next);
            }
        }
    }
}

#[cfg(test)]
mod tests;
