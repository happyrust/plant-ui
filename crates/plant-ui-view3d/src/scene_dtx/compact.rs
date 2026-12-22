//! 稀疏页只提交当前掩码选中的三角形。完整网格和掩码始终可用于回退。
use super::*;
use bevy::{
    app::SubApp,
    core_pipeline::{core_3d::Opaque3d, prepass::Opaque3dPrepass},
    ecs::{
        query::ROQueryItem,
        system::{SystemParamItem, lifetimeless::SRes},
    },
    material::labels::DrawFunctionLabel,
    mesh::Indices,
    pbr::{
        DrawMesh, MainPassOpaqueDrawFunction, PreparedMaterial, PrepassOpaqueDrawFunction,
        RenderMaterialInstances, SetMaterialBindGroup, SetMeshBindGroup, SetMeshViewBindGroup,
        SetMeshViewBindingArrayBindGroup, SetPrepassViewBindGroup, SetPrepassViewEmptyBindGroup,
    },
    render::{
        GpuResourceAppExt,
        erased_render_asset::ErasedRenderAssets,
        render_asset::RenderAssetBytesPerFrameLimiter,
        render_phase::{
            AddRenderCommand, DrawFunctions, PhaseItem, PhaseItemExtraIndex, RenderCommand,
            RenderCommandResult, SetItemPipeline, TrackedRenderPass,
        },
        render_resource::{Buffer, BufferDescriptor, BufferUsages, IndexFormat},
    },
};
use std::ops::Range;

const MAX_INDEX_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
// 多段可见时使用一个按需分配的索引缓冲，连续片段直接使用原始网格。
const MIN_SAVED_TRIANGLES: usize = 512;

pub(super) struct Rows {
    indices: Option<Arc<[u16]>>,
    selection: Option<Arc<SelectionPlan>>,
    trimmed: bool,
}

impl Rows {
    // 索引页需要保留一份源索引。限制 CPU 副本总量，超限页继续使用原掩码。
    pub(super) fn new(mesh: &Mesh, retained: &mut usize) -> Option<Self> {
        let indices = match mesh.indices() {
            Some(Indices::U16(v)) => {
                let bytes = v.len() * size_of::<u16>();
                if bytes > MAX_SOURCE_BYTES.saturating_sub(*retained) {
                    return None;
                }
                *retained += bytes;
                Some(Arc::from(v.as_slice()))
            }
            None => None,
            Some(Indices::U32(_)) => return None,
        };
        Some(Self {
            indices,
            selection: None,
            trimmed: false,
        })
    }
}

struct SelectionPlan {
    spans: Vec<Range<u32>>,
    count: u32,
    total: usize,
    source: Option<Arc<[u16]>>,
}

impl SelectionPlan {
    fn select(rows: &[u32], mask: &[u8], total: usize, source: Option<Arc<[u16]>>) -> Option<Self> {
        if rows.len() != mask.len() || total < MIN_SAVED_TRIANGLES || !mask.contains(&0) {
            return None;
        }
        let mut spans = Vec::new();
        let mut offset = 0;
        let mut count = 0;
        let mut start = None;
        for (&triangles, &active) in rows.iter().zip(mask) {
            if active != 0 {
                start.get_or_insert(offset);
                count += triangles * 3;
                // 可见量超过半页时保留原掩码，避免为密集页重写索引。
                if count as usize * 2 > total * 3 {
                    return None;
                }
            } else if let Some(first) = start.take() {
                spans.push(first..offset);
            }
            offset += triangles * 3;
        }
        if let Some(first) = start {
            spans.push(first..offset);
        }
        if count == 0
            || total.saturating_sub(count as usize / 3) < MIN_SAVED_TRIANGLES
            || offset as usize != total * 3
            || source.as_ref().is_some_and(|v| v.len() != offset as usize)
        {
            return None;
        }
        Some(Self {
            spans,
            count,
            total,
            source,
        })
    }

    // 稠密页保留中间的隐藏行交给原掩码，只有首尾完整的隐藏三角形可以省掉。
    fn trimmed(
        rows: &[u32],
        mask: &[u8],
        total: usize,
        source: Option<Arc<[u16]>>,
    ) -> Option<Self> {
        if mask.len() != rows.len()
            || total < MIN_SAVED_TRIANGLES
            || (mask.first() != Some(&0) && mask.last() != Some(&0))
        {
            return None;
        }
        let first = mask.iter().position(|&x| x != 0)?;
        let end = mask.iter().rposition(|&x| x != 0)? + 1;
        let prefix = rows[..first].iter().sum::<u32>() as usize;
        let suffix = rows[end..].iter().sum::<u32>() as usize;
        let saved = prefix + suffix;
        if saved < MIN_SAVED_TRIANGLES
            || saved >= total
            || source.as_ref().is_some_and(|v| v.len() != total * 3)
        {
            return None;
        }
        let span = (prefix * 3) as u32..((total - suffix) * 3) as u32;
        Some(Self {
            count: span.len() as u32,
            total,
            source,
            spans: std::iter::once(span).collect(),
        })
    }

    fn bytes(&self) -> usize {
        if self.spans.len() == 1 {
            0
        } else {
            self.count as usize * 4
        }
    }

    // 页的原始顶点和索引不变，只需写入可见序列发生变化的区间。
    // 后缀仅在新旧长度相同时位于相同位置。缩短到原前缀时无需写入。
    fn dirty(&self, previous: Option<&Self>) -> Range<u32> {
        let Some(old) = previous else {
            return 0..self.count;
        };
        let mut first = 0;
        for (a, b) in self.spans.iter().zip(&old.spans) {
            if a.start != b.start {
                break;
            }
            first += a.end.min(b.end) - a.start;
            if a.end != b.end {
                break;
            }
        }
        let mut end = self.count;
        if self.count == old.count && first < end {
            for (a, b) in self.spans.iter().rev().zip(old.spans.iter().rev()) {
                if a.end != b.end {
                    break;
                }
                end -= a.end - a.start.max(b.start);
                if a.start != b.start {
                    break;
                }
            }
        }
        first..end.max(first)
    }

    fn encode(&self, range: Range<u32>, out: &mut Vec<[u8; 4]>) {
        out.clear();
        out.reserve(range.len());
        let mut offset = 0;
        for span in &self.spans {
            let next = offset + span.end - span.start;
            if next > range.start && offset < range.end {
                let start = span.start + range.start.saturating_sub(offset);
                let end = span.end - next.saturating_sub(range.end);
                if let Some(source) = &self.source {
                    out.extend(
                        source[start as usize..end as usize]
                            .iter()
                            .map(|&i| u32::from(i).to_ne_bytes()),
                    );
                } else {
                    out.extend((start..end).map(u32::to_ne_bytes));
                }
            }
            offset = next;
            if offset >= range.end {
                break;
            }
        }
        debug_assert_eq!(out.len(), range.len());
    }
}

#[derive(Default, Clone)]
pub(super) struct Frame {
    plans: Vec<(MainEntity, Arc<SelectionPlan>)>,
    available: usize,
    camera: Option<MainEntity>,
    pub(super) trim: bool,
    pub(super) feedback: Option<(u64, u64)>,
}

impl Frame {
    pub(super) fn reset(&mut self, used: usize) {
        self.plans.clear();
        self.camera = None;
        self.trim = false;
        self.feedback = None;
        self.available = if used == 0 {
            0
        } else {
            MAX_INDEX_BYTES.min(MAX_BYTES.saturating_sub(used)) & !3
        };
    }

    pub(super) fn begin_view(&mut self, camera: Entity) {
        self.feedback = None;
        self.trim = false;
        self.plans.clear();
        self.camera = Some(camera.into());
    }

    pub(super) fn order(&mut self) {
        // 按索引字节分档，小页优先。候选的顺序不依赖相机名单。
        self.plans
            .sort_unstable_by_key(|(id, p)| (p.bytes() / 65536, id.id()));
    }

    pub(super) fn include(&mut self, id: Entity, page: &mut Page) {
        let Some(rows) = &mut page.compact else {
            return;
        };
        if page.active != page.next || rows.trimmed != self.trim {
            rows.trimmed = self.trim;
            rows.selection = SelectionPlan::select(
                &page.row_triangles,
                &page.next,
                page.triangles,
                rows.indices.clone(),
            )
            .or_else(|| {
                if !self.trim {
                    return None;
                }
                SelectionPlan::trimmed(
                    &page.row_triangles,
                    &page.next,
                    page.triangles,
                    rows.indices.clone(),
                )
            })
            .map(Arc::new);
        }
        if let Some(plan) = &rows.selection {
            self.plans.push((id.into(), plan.clone()));
        }
    }
}

type Main = (
    SetItemPipeline,
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    SetMeshBindGroup<2>,
    SetMaterialBindGroup<3>,
    DrawVisible,
);
type Depth = (
    SetItemPipeline,
    SetPrepassViewBindGroup<0>,
    SetPrepassViewEmptyBindGroup<1>,
    SetMeshBindGroup<2>,
    SetMaterialBindGroup<3>,
    DrawVisible,
);

pub(super) fn install(render: &mut SubApp) {
    render
        .init_gpu_resource::<GpuIndices>()
        .add_render_command::<Opaque3d, Main>()
        .add_render_command::<Opaque3dPrepass, Depth>()
        .add_systems(Render, route.in_set(RenderSystems::PrepareMeshes))
        .add_systems(
            Render,
            report_draws
                .after(render_system)
                .in_set(RenderSystems::Render),
        )
        .add_systems(
            Render,
            upload.before(render_system).in_set(RenderSystems::Render),
        );
}

// 仅在 DTX 材质首次特化之前选择绘制命令，保留其他类型材质的原有命令。
fn route(
    updates: Res<Updates>,
    instances: Res<RenderMaterialInstances>,
    mut materials: ResMut<ErasedRenderAssets<PreparedMaterial>>,
    main: Res<DrawFunctions<Opaque3d>>,
    depth: Res<DrawFunctions<Opaque3dPrepass>>,
) {
    if updates.pending.is_empty() {
        return;
    }
    let forward = MainPassOpaqueDrawFunction.intern();
    let prepass = PrepassOpaqueDrawFunction.intern();
    let main_id = main.read().id::<Main>();
    let depth_id = depth.read().id::<Depth>();
    for p in &updates.pending {
        let Some(instance) = instances.instances.get(&MainEntity::from(p.entity)) else {
            continue;
        };
        let ty = instance.asset_id.type_id();
        let is_dtx = ty == TypeId::of::<DtxMaterial>();
        #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
        let is_dtx = is_dtx || ty == TypeId::of::<BufferMaterial>();
        if !is_dtx {
            continue;
        }
        let Some(material) = materials.get_mut(instance.asset_id) else {
            continue;
        };
        let Some(props) = Arc::get_mut(&mut material.properties) else {
            continue;
        };
        for (label, id) in &mut props.draw_functions {
            if *label == forward {
                *id = main_id;
            } else if *label == prepass {
                *id = depth_id;
            }
        }
    }
}

#[derive(Resource, Default)]
struct GpuIndices {
    draws: HashMap<MainEntity, Prepared>,
    saved: AtomicU64,
    scratch: Vec<[u8; 4]>,
    buffer: Option<Buffer>,
    previous: HashMap<MainEntity, Prepared>,
    slots: Slots,
    camera: Option<MainEntity>,
}

struct Prepared {
    plan: Arc<SelectionPlan>,
    offset: usize,
}

fn charge(limit: &RenderAssetBytesPerFrameLimiter, bytes: usize) -> bool {
    let Some(max) = limit.max_bytes else {
        return true;
    };
    limit
        .bytes_written
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
            used.checked_add(bytes).filter(|&n| n <= max)
        })
        .is_ok()
}

// 以字节为单位预留旧位置。剩余请求使用空隙，碎片导致无法装入时按优先级重新排紧。
// 不写入 GPU，预算检查失败的页仍走 DrawMesh。
#[derive(Default)]
struct Slots {
    offsets: Vec<Option<usize>>,
    free: Vec<Range<usize>>,
}

impl Slots {
    fn take(&mut self, offset: usize, length: usize) -> bool {
        let end = offset + length;
        let Some(i) = self
            .free
            .iter()
            .position(|r| r.start <= offset && end <= r.end)
        else {
            return false;
        };
        let gap = self.free.remove(i);
        if gap.start < offset {
            self.free.push(gap.start..offset);
        }
        if end < gap.end {
            self.free.push(end..gap.end);
        }
        true
    }

    fn place(&mut self, frame: &Frame, previous: &HashMap<MainEntity, Prepared>) {
        self.free.clear();
        self.free.push(0..frame.available);
        self.offsets.clear();
        let mut left = frame.available;
        for (id, plan) in &frame.plans {
            let n = plan.bytes();
            if n == 0 {
                self.offsets.push(Some(0));
                continue;
            }
            if n > left {
                self.offsets.push(None);
                continue;
            }
            left -= n;
            // usize::MAX 在本轮内表示已获准、尚未分配位置。
            let slot = previous
                .get(id)
                .filter(|v| v.plan.bytes() != 0 && self.take(v.offset, n))
                .map_or(usize::MAX, |v| v.offset);
            self.offsets.push(Some(slot));
        }
        for (i, (_, plan)) in frame.plans.iter().enumerate() {
            if self.offsets[i] != Some(usize::MAX) {
                continue;
            }
            let n = plan.bytes();
            let Some(start) = self
                .free
                .iter()
                .filter(|r| r.len() >= n)
                .min_by_key(|r| r.len())
                .map(|r| r.start)
            else {
                let mut pos = 0;
                for (offset, (_, plan)) in self.offsets.iter_mut().zip(&frame.plans) {
                    if offset.is_some() {
                        *offset = Some(pos);
                        pos += plan.bytes();
                    }
                }
                return;
            };
            let reserved = self.take(start, n);
            debug_assert!(reserved);
            self.offsets[i] = Some(start);
        }
    }
}

// 偏移变化时必须重写整个区间。

fn update_range(plan: &SelectionPlan, old: Option<&Prepared>, offset: usize) -> Range<u32> {
    let Some(old) = old.filter(|old| old.offset == offset && old.plan.bytes() != 0) else {
        return 0..plan.count;
    };
    if std::ptr::eq(old.plan.as_ref(), plan) {
        return 0..0;
    }
    plan.dirty(Some(&old.plan))
}

#[derive(Default)]
struct Report {
    generation: u64,
    pages: usize,
    bytes: u64,
    frames: u64,
}

fn upload(
    updates: Res<Updates>,
    mut indices: ResMut<GpuIndices>,
    queue: Res<RenderQueue>,
    device: Res<RenderDevice>,
    limit: Res<RenderAssetBytesPerFrameLimiter>,
    mut report: Local<Report>,
) {
    let frame = &updates.compact;
    let GpuIndices {
        saved: saved_count,
        draws,
        previous,
        buffer,
        camera,
        slots,
        scratch,
    } = &mut *indices;
    saved_count.store(0, Ordering::Relaxed);
    *camera = frame.camera;
    std::mem::swap(draws, previous);
    draws.clear();
    if buffer
        .as_ref()
        .is_some_and(|b| b.size() as usize != frame.available)
    {
        *buffer = None;
        previous.clear();
    }
    slots.place(frame, previous);
    let mut used = 0;
    let mut written = 0;
    let mut saved = 0;
    for ((id, plan), &offset) in frame.plans.iter().zip(&slots.offsets) {
        let Some(cursor) = offset else { continue };
        let required = plan.bytes();
        if required != 0 {
            let range = update_range(plan, previous.get(id), cursor);
            let bytes = range.len() * 4;
            if bytes != 0 && !charge(&limit, bytes) {
                continue;
            }
            let dst = buffer.get_or_insert_with(|| {
                device.create_buffer(&BufferDescriptor {
                    label: Some("DTX visible indices"),
                    size: frame.available as u64,
                    usage: BufferUsages::INDEX | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            });
            if !range.is_empty() {
                let offset = cursor as u64 + u64::from(range.start) * 4;
                plan.encode(range, scratch);
                queue.write_buffer(dst, offset, scratch.as_flattened());
                written += bytes;
            }
        }
        draws.insert(
            *id,
            Prepared {
                plan: plan.clone(),
                offset: cursor,
            },
        );
        used += required;
        saved += plan.total - plan.count as usize / 3;
    }
    previous.clear();
    if updates.timing {
        if report.generation != updates.generation {
            *report = Report {
                generation: updates.generation,
                ..default()
            };
        }
        let changed = (report.pages == 0) != draws.is_empty();
        report.pages = draws.len();
        report.bytes += written as u64;
        report.frames += 1;
        if changed || (!draws.is_empty() && report.frames.is_multiple_of(120)) {
            log(format!(
                r#"[plant-batch] {{"event":"compact","generation":{},"pages_used":{},"saved_triangles":{},"index_bytes":{},"gpu_bytes":{},"written":{},"total_written":{},"fallback_pages":{}}}"#,
                report.generation,
                report.pages,
                saved,
                used,
                buffer.as_ref().map_or(0, |b| b.size()),
                written,
                report.bytes,
                frame.plans.len() - draws.len()
            ));
        }
    }
}

fn report_draws(
    updates: Res<Updates>,
    indices: Res<GpuIndices>,
    feedback: Option<Res<motion_quality::DrawFeedback>>,
) {
    if let Some(feedback) = feedback
        && let Some((epoch, gross)) = updates.compact.feedback
    {
        feedback.publish(
            epoch,
            gross.saturating_sub(indices.saved.load(Ordering::Acquire)),
        );
    }
}
struct DrawVisible;

impl<P: PhaseItem> RenderCommand<P> for DrawVisible {
    type Param = (<DrawMesh as RenderCommand<P>>::Param, SRes<GpuIndices>);
    type ViewQuery = (
        <DrawMesh as RenderCommand<P>>::ViewQuery,
        Option<&'static MainEntity>,
    );
    type ItemQuery = ();

    fn render<'w>(
        item: &P,
        (view, camera): ROQueryItem<'w, '_, Self::ViewQuery>,
        entity: Option<()>,
        (params, indices): SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let id = item.main_entity();
        let indices = indices.into_inner();
        let Some(draw) = indices.draws.get(&id).filter(|draw| {
            (draw.plan.bytes() == 0 || indices.buffer.is_some())
                && camera.is_some()
                && camera.copied() == indices.camera
                && matches!(
                    item.extra_index(),
                    PhaseItemExtraIndex::None | PhaseItemExtraIndex::DynamicOffset(_)
                )
                && item.batch_range().len() == 1
                && params.5.as_ref().is_none_or(|pipelines| {
                    view && pipelines
                        .direct_preprocess
                        .pipeline_id
                        .is_some_and(|id| params.3.get_compute_pipeline(id).is_some())
                })
        }) else {
            return DrawMesh::render(item, view, entity, params, pass);
        };
        let Some(mesh) = params.1.mesh_asset_id(id) else {
            return RenderCommandResult::Skip;
        };
        if params.0.get(mesh).is_none() {
            return RenderCommandResult::Skip;
        }
        let allocator = params.4.into_inner();
        let Some(vertices) = allocator.mesh_vertex_slice(&mesh) else {
            return RenderCommandResult::Skip;
        };
        let base = vertices.range.start;
        pass.set_vertex_buffer(0, vertices.buffer.slice(..));
        if draw.plan.bytes() != 0 {
            let Some(buffer) = &indices.buffer else {
                return RenderCommandResult::Skip;
            };
            let first = (draw.offset / 4) as u32;
            pass.set_index_buffer(buffer.slice(..), IndexFormat::Uint32);
            pass.draw_indexed(
                first..first + draw.plan.count,
                base as i32,
                item.batch_range().clone(),
            );
        } else {
            let range = draw.plan.spans[0].clone();
            if draw.plan.source.is_some() {
                let Some(source) = allocator.mesh_index_slice(&mesh) else {
                    return RenderCommandResult::Skip;
                };
                let start = source.range.start;
                pass.set_index_buffer(source.buffer.slice(..), IndexFormat::Uint16);
                pass.draw_indexed(
                    start + range.start..start + range.end,
                    base as i32,
                    item.batch_range().clone(),
                );
            } else {
                pass.draw(
                    base + range.start..base + range.end,
                    item.batch_range().clone(),
                );
            }
        }
        if TypeId::of::<P>() == TypeId::of::<Opaque3d>() {
            indices.saved.fetch_add(
                (draw.plan.total - draw.plan.count as usize / 3) as u64,
                Ordering::Relaxed,
            );
        }
        RenderCommandResult::Success
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(bits: u32) -> [u8; 6] {
        std::array::from_fn(|i| if bits & (1 << i) != 0 { 255 } else { 0 })
    }
    const ROWS: [u32; 6] = [513, 601, 720, 855, 960, 700];
    fn plan(bits: u32, source: Option<Arc<[u16]>>) -> Option<SelectionPlan> {
        SelectionPlan::select(
            &ROWS,
            &mask(bits),
            ROWS.iter().sum::<u32>() as usize,
            source,
        )
    }

    #[test]
    fn zero_dense_and_invalid_selections_keep_the_original_draw() {
        for bits in [0, 63, 62] {
            assert!(plan(bits, None).is_none());
        }
        assert!(SelectionPlan::select(&ROWS, &[255], 4349, None).is_none());
        assert!(SelectionPlan::select(&ROWS, &mask(1), 4000, None).is_none());
        assert!(plan(1, Some(Arc::from([0u16, 1, 2]))).is_none());
        assert!(plan(0b001110, None).is_none());
        let single = plan(0b000110, None).unwrap();
        assert_eq!(single.bytes(), 0);
        assert_eq!(single.spans.len(), 1);
        assert_eq!(single.spans[0], 1539..5502);
    }

    #[test]
    fn trimmed_dense_pages_preserve_masked_holes_and_need_no_index_upload() {
        let rows = [512, 900, 150, 1250, 500];
        for src in [None, Some(Arc::from(vec![0u16; 3312 * 3]))] {
            let dense = SelectionPlan::trimmed(&rows, &[0, 255, 0, 255, 0], 3312, src).unwrap();
            assert_eq!(dense.spans.len(), 1);
            assert_eq!(dense.spans[0], 1536..8436);
            assert_eq!(dense.count, 6900);
            assert_eq!(dense.bytes(), 0);
        }
        for mask in [[0; 5], [255; 5], [255, 0, 255, 255, 0]] {
            assert!(SelectionPlan::trimmed(&rows, &mask, 3312, None).is_none());
        }
    }

    #[test]
    fn sparse_threshold_is_measured_by_triangles() {
        let select = |rows: &[u32]| {
            SelectionPlan::select(
                rows,
                &[255, 0, 255],
                rows.iter().sum::<u32>() as usize,
                None,
            )
        };
        let exact = select(&[256, 512, 256]).unwrap();
        assert_eq!(exact.count, 512 * 3);
        assert_eq!(exact.spans, [0..768, 2304..3072]);
        assert!(select(&[256, 512, 257]).is_none());
        assert!(select(&[255, 511, 255]).is_none());
    }

    #[test]
    fn every_mask_transition_keeps_exact_vertex_order_and_reuses_only_unchanged_bytes() {
        let len = ROWS.iter().sum::<u32>() * 3;
        let original: Arc<[u16]> = (0..len).map(|v| ((v * 17) % 3021) as u16).collect();
        for src in [None, Some(original)] {
            let plans: Vec<_> = (0..64)
                .filter_map(|i| plan(i, src.clone()).map(|p| (i, p)))
                .collect();
            let mut last = Vec::new();
            let mut bytes = Vec::new();
            for (_, old) in &plans {
                old.encode(0..old.count, &mut last);
                for (bits, current) in &plans {
                    let changed = current.dirty(Some(old));
                    let mut actual = last.clone();
                    actual.resize(current.count as usize, [0; 4]);
                    current.encode(changed.clone(), &mut bytes);
                    actual[changed.start as usize..changed.end as usize].copy_from_slice(&bytes);
                    let mut offset = 0;
                    let mut expected = Vec::new();
                    for (row, active) in ROWS.iter().zip(mask(*bits)) {
                        let end = offset + 3 * row;
                        if active != 0 {
                            expected.extend((offset..end).map(|n| {
                                src.as_ref()
                                    .map_or(n, |s| s[n as usize] as u32)
                                    .to_ne_bytes()
                            }));
                        }
                        offset = end;
                    }
                    assert_eq!(actual, expected);
                }
            }
        }
    }

    #[test]
    fn no_budget_is_charged_on_fallback() {
        let mut limit = RenderAssetBytesPerFrameLimiter {
            max_bytes: Some(4096),
            ..default()
        };
        assert!(charge(&limit, 4092));
        assert!(!charge(&limit, 8));
        assert_eq!(limit.bytes_written.load(Ordering::Relaxed), 4092);
        assert!(charge(&limit, 4));
        assert!(!charge(&limit, 4));
        limit.reset();
        assert!(charge(&limit, 4096));
    }

    #[test]
    fn moved_or_newly_fragmented_pages_require_fresh_indices() {
        let visible = Arc::new(plan(0b100101, None).unwrap());
        let old = Prepared {
            plan: visible.clone(),
            offset: 128,
        };
        assert!(update_range(&visible, Some(&old), 128).is_empty());
        assert_eq!(update_range(&visible, Some(&old), 256), 0..visible.count);
        assert_eq!(update_range(&visible, None, 128), 0..visible.count);
        let contiguous = Prepared {
            plan: Arc::new(plan(1, None).unwrap()),
            offset: 128,
        };
        assert_eq!(
            update_range(&visible, Some(&contiguous), 128),
            0..visible.count
        );
    }

    #[test]
    fn index_arena_respects_static_cache_and_word_alignment() {
        let mut frame = Frame::default();
        for (used, available) in [
            (0, 0),
            (1, MAX_INDEX_BYTES),
            (MAX_BYTES - 11, 8),
            (MAX_BYTES, 0),
            (MAX_BYTES + 1, 0),
        ] {
            frame.reset(used);
            assert_eq!(frame.available, available);
        }
    }

    #[test]
    fn slots_reuse_unchanged_pages_and_never_overlap_on_growth_or_reorder() {
        let mut world = World::new();
        let ids: Vec<MainEntity> = (0..10).map(|_| world.spawn_empty().id().into()).collect();
        let mut previous = HashMap::new();
        let mut slots = Slots::default();
        let mut frame = Frame::default();
        let mut seed = 17019u32;
        for step in 0..250 {
            frame.reset(MAX_BYTES - 96 * 1024);
            for &id in &ids {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if let Some(p) = plan((seed >> 18) % 64, None) {
                    frame.plans.push((id, Arc::new(p)));
                }
            }
            if step % 2 == 0 {
                frame.plans.reverse();
            }
            slots.place(&frame, &previous);
            let mut next = HashMap::new();
            let mut ranges = Vec::new();
            let mut left = frame.available;
            for ((id, p), offset) in frame.plans.iter().zip(&slots.offsets) {
                assert_eq!(offset.is_some(), p.bytes() <= left);
                if let Some(start) = *offset {
                    left -= p.bytes();
                    assert!(start + p.bytes() <= frame.available);
                    assert_eq!(start % 4, 0);
                    if p.bytes() > 0 {
                        ranges.push(start..start + p.bytes());
                    }
                    next.insert(
                        *id,
                        Prepared {
                            plan: p.clone(),
                            offset: start,
                        },
                    );
                }
            }
            ranges.sort_by_key(|r| r.start);
            assert!(ranges.windows(2).all(|pair| pair[0].end <= pair[1].start));
            let saved = slots.offsets.clone();
            slots.place(&frame, &next);
            for ((_, p), (a, b)) in frame.plans.iter().zip(saved.iter().zip(&slots.offsets)) {
                if p.bytes() != 0 {
                    assert_eq!(a, b)
                }
            }
            previous = next;
        }
    }

    #[test]
    fn source_indices_stay_bounded_and_linear_pages_need_no_copy() {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        let mut retained = MAX_SOURCE_BYTES - 6;
        assert!(Rows::new(&mesh, &mut retained).unwrap().indices.is_none());
        mesh.insert_indices(Indices::U16(vec![2, 0, 1]));
        let rows = Rows::new(&mesh, &mut retained).unwrap();
        assert_eq!(rows.indices.as_deref(), Some(&[2, 0, 1][..]));
        assert_eq!(retained, MAX_SOURCE_BYTES);
        assert!(Rows::new(&mesh, &mut retained).is_none());
        mesh.insert_indices(Indices::U32(vec![1, 2, 0]));
        assert!(Rows::new(&mesh, &mut retained).is_none());
        assert_eq!(retained, MAX_SOURCE_BYTES);
    }

    #[test]
    fn changing_view_or_reset_cannot_reuse_a_stale_plan() {
        let mut world = World::new();
        let a = world.spawn_empty().id();
        let b = world.spawn_empty().id();
        let mut frame = Frame::default();
        frame.reset(12345);
        frame.begin_view(a);
        frame
            .plans
            .push((a.into(), Arc::new(plan(0b101, None).unwrap())));
        frame.begin_view(b);
        assert!(frame.plans.is_empty());
        assert_eq!(frame.camera, Some(MainEntity::from(b)));
        frame
            .plans
            .push((a.into(), Arc::new(plan(0b010, None).unwrap())));
        frame.reset(0);
        assert!(frame.plans.is_empty() && frame.camera.is_none());
        assert_eq!(frame.available, 0);
    }
}
