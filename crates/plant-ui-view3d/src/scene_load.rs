//! Bounded scene creation and one completion per asset, fanned out to its instances.
use super::*;
use bevy::asset::AssetLoadFailedEvent;
use bevy::ecs::message::{MessageCursor, Messages};

#[derive(Default)]
pub(super) struct LoadTracker {
    // Only a full replacement starts a new scene. Progress also restarts for
    // an append or a cancellation, both of which retain existing geometry.
    pub(super) scene_epoch: u64,
    pending: HashMap<AssetId<Mesh>, Vec<LoadingMesh>>,
    changed: MessageCursor<AssetEvent<Mesh>>,
    failed: MessageCursor<AssetLoadFailedEvent<Mesh>>,
    checks: HashSet<AssetId<Mesh>>,
    retryable: HashSet<String>,
    errors: HashSet<String>,
    // 同一原型可能在多个创建帧中被再次命中。只在本轮首次准备成功时累计资产数。
    completed: HashSet<AssetId<Mesh>>,
    costs: HashMap<AssetId<Mesh>, u64>,
    slice: usize,
    tick: u32,
    pub(super) reserved: HashMap<RefU64, usize>,
    pub(super) discard: HashSet<RefU64>,
    pub(super) remaining_instances: usize,
    pub(super) material_index: MaterialIndex,
    pub(super) counters: Counters,
    pub(super) pending_bytes: u64,
    pub(super) throttled: bool,
    pub(super) scheduling: bool,
    large_scene: bool,
    pub(super) interaction_cull: bool,
    pub(super) block_cull: bool,
    pub(super) measuring: bool,
    pub(super) spatial: bool,
    pub(super) priority: bool,
    pub(super) upload_priority: bool,
    pub(super) dirty_uploads: HashSet<AssetId<Mesh>>,
    pub(super) priority_epoch: u64,
    pub(super) upload_hints: HashMap<AssetId<Mesh>, Vec<scene_priority::Hint>>,
    pub(super) major_assets: HashSet<AssetId<Mesh>>,
    pub(super) issued_records: usize,
    pub(super) static_batch: bool,
    pub(super) timing: bool,
    // 以实体区分同一资产的不同实例，预览和既有模型不能代替本批的首次可见。
    pub(super) candidates: HashMap<Entity, AssetId<Mesh>>,
    pub(super) preview: scene_preview::Layer,
}

impl LoadTracker {
    pub(super) fn configured() -> Self {
        Self {
            scheduling: scene_hints::enabled("scene_scheduling", true),
            large_scene: navigation::configured(),
            spatial: scene_hints::enabled("scene_stream", false),
            priority: scene_hints::enabled("scene_priority", false),
            upload_priority: scene_hints::enabled("scene_upload", false),
            interaction_cull: scene_hints::enabled("scene_cull", false),
            block_cull: scene_hints::enabled("scene_blocks", true),
            static_batch: scene_hints::enabled("scene_batch", false)
                && !scene_dtx::enabled()
                && scene_hints::value("scene_cull").as_deref() != Some("auto"),
            timing: scene_hints::enabled("load_timing", false),

            ..default()
        }
    }
    fn bulk_loading(&self) -> bool {
        self.large_scene
            && self.remaining_instances.saturating_add(self.counters.created) >= navigation::MIN_OBJECTS
    }

    pub(super) fn allowance(&self, moving: bool) -> usize {
        if !self.scheduling {
            return usize::MAX;
        }
        let n = if self.slice == 0 { 500 } else { self.slice };
        if moving { n.min(250) } else { n }
    }

    pub(super) fn note_slice(&mut self, elapsed: std::time::Duration, count: usize, moving: bool) {
        if !self.scheduling || count == 0 {
            return;
        }
        let micros = elapsed.as_micros().max(1) as usize;
        let (target, cap) = if moving {
            (2_000, 250)
        } else if self.bulk_loading() {
            (10_000, 3_072)
        } else {
            (4_000, 500)
        };
        let old = self.allowance(moving);
        let next = (count.saturating_mul(target) / micros).clamp(1, cap);
        self.slice = if next < old {
            next
        } else {
            (old + (old / 4).max(1)).min(next)
        };
    }

    pub(super) fn replace_scene(&mut self) {
        self.scene_epoch = self.scene_epoch.wrapping_add(1);
        self.reset();
    }

    pub(super) fn reset(&mut self) {
        self.preview.clear();
        self.reserved.clear();
        self.pending_bytes = 0;
        self.slice = 0;
        self.throttled = false;
        self.remaining_instances = 0;
        let generation = self.counters.generation;
        self.counters = Counters {
            generation,
            ..default()
        };
        self.pending.clear();
        self.upload_hints.clear();
        self.dirty_uploads.clear();
        self.priority_epoch = self.priority_epoch.wrapping_add(1);
        self.major_assets.clear();
        self.issued_records = 0;
        self.checks.clear();
        self.costs.clear();
        self.start_progress();
    }

    pub(super) fn start_progress(&mut self) {
        self.candidates.clear();
        self.counters.generation = self.counters.generation.wrapping_add(1);
        self.counters.visible_ready_at = None;
        self.retryable.clear();
        self.errors.clear();
        self.completed.clear();
    }

    pub(super) fn pending_ids(&self) -> impl Iterator<Item = RefU64> + '_ {
        self.pending.values().flatten().map(|job| job.refno)
    }

    pub(super) fn forget(&mut self, removed: &HashSet<RefU64>) -> usize {
        let before = self.pending.values().map(Vec::len).sum::<usize>();
        self.reserved.retain(|r, _| !removed.contains(r));
        self.pending.retain(|_, list| {
            list.retain(|m| !removed.contains(&m.refno));
            !list.is_empty()
        });
        self.costs.retain(|id, _| self.pending.contains_key(id));
        self.priority_epoch = self.priority_epoch.wrapping_add(1);
        self.upload_hints.retain(|id, hints| {
            hints.retain(|h| !removed.contains(&h.id));
            self.pending.contains_key(id) && !hints.is_empty()
        });
        self.major_assets.retain(|id| self.pending.contains_key(id));
        self.pending_bytes = self.costs.values().sum();
        before - self.pending.values().map(Vec::len).sum::<usize>()
    }
}

/// 只扫描当前帧要创建的前缀。保留管段记录的原子性，单条大记录也能前进。
pub(super) fn take_slice(q: &mut VecDeque<ModelRecord>, limit: usize) -> Vec<ModelRecord> {
    let mut budget = SliceBudget::new(limit);
    let n = q.iter().take_while(|r| budget.accept(r)).count();
    q.drain(..n).collect()
}

/// 普通与相机队列共享同一套软预算。同一帧同一网格只计一次。
pub(super) struct SliceBudget<'a> {
    limit: usize,
    count: usize,
    bytes: u64,
    keys: HashSet<&'a str>,
}
impl<'a> SliceBudget<'a> {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            count: 0,
            bytes: 0,
            keys: HashSet::new(),
        }
    }
    pub(super) fn accept(&mut self, record: &'a ModelRecord) -> bool {
        if self.limit == usize::MAX {
            return true;
        }
        let size = record.insts.len().max(1);
        if self.count > 0 && self.count.saturating_add(size) > self.limit {
            return false;
        }
        for inst in &record.insts {
            if !inst.is_invalid_tubi && self.keys.insert(inst.geo_hash.as_str()) {
                self.bytes = self.bytes.saturating_add(estimate(&inst.geo_hash));
            }
        }
        if self.count > 0 && self.bytes > 4 * 1024 * 1024 {
            return false;
        }
        self.count += size;
        true
    }
}

fn estimate(key: &str) -> u64 {
    scene_hints::get(key).map_or(8192, |x| x.0.min(64 * 1024 * 1024))
}

pub(super) fn advance(
    view: &mut View3d,
    assets: &AssetServer,
    events: Option<&Messages<AssetEvent<Mesh>>>,
    failures: Option<&Messages<AssetLoadFailedEvent<Mesh>>>,
    uploads: Option<&scene_upload::Uploads>,
) {
    let tracker = &mut view.load_tracker;
    #[cfg(target_arch = "wasm32")]
    {
        let copy = mesh_source::payload::snapshot();
        tracker.counters.batch_payload_bytes = copy.batch_bytes;
        tracker.counters.shared_payload_bytes = copy.shared_bytes;
        tracker.counters.reader_copy_bytes = copy.copied_bytes;
        tracker.counters.moved_payload_bytes = copy.moved_bytes;
    }
    if let Some(uploads) = uploads {
        let stats = uploads.stats;
        let c = &mut tracker.counters;
        c.upload_frames = stats.frames;
        c.upload_bytes = stats.bytes;
        c.upload_meshes = stats.meshes;
        c.upload_peak = stats.peak;
        c.upload_backlog = stats.backlog;
        c.upload_peak_backlog = stats.peak_backlog;
        c.upload_oversized = stats.oversized;
        c.upload_discarded = stats.discarded;
        tracker.checks.extend(
            uploads
                .arrived
                .iter()
                .filter(|id| tracker.pending.contains_key(*id))
                .copied(),
        );
        tracker.counters.peak_render_asset_bytes = tracker
            .counters
            .peak_render_asset_bytes
            .max(uploads.last_bytes);
    }
    if let Some(events) = events {
        for evt in tracker.changed.read(events) {
            if let AssetEvent::Added { id }
            | AssetEvent::LoadedWithDependencies { id }
            | AssetEvent::Modified { id } = evt
                && tracker.pending.contains_key(id)
            {
                tracker.checks.insert(*id);
            }
        }
    }
    if let Some(failures) = failures {
        for evt in tracker.failed.read(failures) {
            if tracker.pending.contains_key(&evt.id) {
                tracker.checks.insert(evt.id);
            }
        }
    }
    if !view.loading_meshes.is_empty() && view.mesh_progress.is_none() {
        view.mesh_progress = Some(begin_mesh_progress(view.loading_meshes.len()));
    }
    for job in view.loading_meshes.drain(..) {
        let id = job.handle.id();
        tracker.checks.insert(id);
        let list = tracker.pending.entry(id).or_default();
        if list.is_empty() {
            let bytes = cost(&job);
            tracker.costs.insert(id, bytes);
            tracker.pending_bytes = tracker.pending_bytes.saturating_add(bytes);
        }
        list.push(job);
    }
    tracker.counters.peak_pending_bytes = tracker
        .counters
        .peak_pending_bytes
        .max(tracker.pending_bytes);
    let Some(progress) = view.mesh_progress.as_mut() else {
        return;
    };
    if progress.finished() && tracker.pending.is_empty() {
        return;
    }
    tracker.tick = tracker.tick.wrapping_add(1);
    // Reconcile rare dropped events and backends without an asset event reader.
    if tracker.tick.is_multiple_of(60) || events.is_none() || failures.is_none() {
        tracker.checks.extend(tracker.pending.keys().copied());
    }
    let mut changed = false;
    for id in tracker.checks.drain() {
        let error = match assets.get_load_state(id) {
            Some(LoadState::Loaded) if uploads.is_none_or(|u| u.prepared(id)) => None,
            Some(LoadState::Loaded) => continue,
            Some(LoadState::Failed(e)) => Some(e),
            _ => continue,
        };
        let Some(list) = tracker.pending.remove(&id) else {
            continue;
        };
        if tracker.upload_hints.remove(&id).is_some() {
            tracker.dirty_uploads.insert(id);
        }
        if tracker.major_assets.remove(&id) && error.is_none() {
            tracker
                .counters
                .first_major_ready
                .get_or_insert_with(Instant::now);
        }
        if let Some(bytes) = tracker.costs.remove(&id) {
            tracker.pending_bytes = tracker.pending_bytes.saturating_sub(bytes);
            if error.is_none() && tracker.completed.insert(id) {
                tracker.counters.assets += 1;
            }
        }
        if let (Some(first), Some(e)) = (list.first(), &error)
            && tracker.errors.insert(first.path.clone())
        {
            progress.errors.push(format!("{}: {e}", first.path));
            if RetryScope::Recoverable.covers(Some(&LoadState::Failed(e.clone()))) {
                tracker.retryable.insert(first.path.clone());
            }
        }
        progress.done += list.len();
        for job in list {
            if let Some(s) = view.render_states.get_mut(&job.refno) {
                if error.is_some() {
                    s.mesh_failed += 1;
                } else {
                    s.mesh_loaded += 1;
                }
                if s.settled() {
                    view.render_dirty.insert(job.refno);
                    changed = true;
                }
            }
            if error.is_some() {
                view.failed_meshes.push(job)
            }
        }
    }
    if changed {
        view.pick_revision = view.pick_revision.wrapping_add(1);
    }
    if tracker.pending.is_empty()
        && view.pending_models.is_empty()
        && tracker.reserved.is_empty()
        && tracker.remaining_instances == 0
        && progress.done == progress.total
    {
        progress.settled_at.get_or_insert_with(Instant::now);
        if !tracker.retryable.is_empty() {
            view.mesh_retry_events.push(MeshRetryEvent::Retryable {
                files: tracker.retryable.len(),
            });
            tracker.retryable.clear();
        }
    }
}

fn cost(job: &LoadingMesh) -> u64 {
    let key = job
        .path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches(".mesh");
    estimate(key)
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Counters {
    pub created: usize,
    pub priority_passes: usize,
    pub upload_priority_passes: usize,
    pub upload_priority_assets: usize,
    pub foreground_records: usize,
    pub background_records: usize,
    pub fair_records: usize,
    pub first_major_rank: Option<usize>,
    pub first_major_ready: Option<Instant>,
    pub assets: usize,
    pub slices: usize,
    pub spawn_micros: u64,
    pub peak_pending_bytes: u64,
    pub peak_render_asset_bytes: usize,
    pub batch_payload_bytes: u64,
    pub shared_payload_bytes: u64,
    pub reader_copy_bytes: u64,
    pub moved_payload_bytes: u64,
    pub upload_frames: u64,
    pub upload_bytes: u64,
    pub upload_meshes: u64,
    pub upload_peak: usize,
    pub upload_backlog: usize,
    pub upload_peak_backlog: usize,
    pub upload_oversized: u64,
    pub upload_discarded: u64,
    pub visible_ready_at: Option<Instant>,
    pub generation: u64,
    pub culled: usize,
    pub merged: usize,
    pub batches: usize,
    pub lod_previews: usize,
}

#[derive(Default)]
pub(super) struct MaterialIndex {
    pub by_ref: HashMap<RefU64, HashSet<Entity>>,
    pub by_entity: HashMap<Entity, [RefU64; 2]>,
    pub selected: HashSet<RefU64>,
    pub primary: Option<RefU64>,
    pub xray: HashSet<RefU64>,
}
impl MaterialIndex {
    pub fn insert(&mut self, entity: Entity, ids: [RefU64; 2]) {
        self.remove(entity);
        self.by_entity.insert(entity, ids);
        for id in ids {
            self.by_ref.entry(id).or_default().insert(entity);
        }
    }
    pub fn remove(&mut self, entity: Entity) {
        if let Some(ids) = self.by_entity.remove(&entity) {
            for id in ids {
                if let Some(s) = self.by_ref.get_mut(&id) {
                    s.remove(&entity);
                    if s.is_empty() {
                        self.by_ref.remove(&id);
                    }
                }
            }
        }
    }
}

fn projected(min: [f32; 3], max: [f32; 3], view: &View3d) -> Option<f32> {
    let (a, b) = scene_bounds_from_mm(min, max)?;
    let center = (a + b) * 0.5;
    let clip = view.clip_from_world;
    let p = clip * center.extend(1.);
    let radius = (b - a).length() * 0.5;
    if p.w <= radius || !p.is_finite() {
        return None;
    }
    let extent = clip.row(1).truncate().length() * radius;
    let padding = extent + radius * clip.row(3).truncate().length();
    if p.x.abs() > p.w + padding || p.y.abs() > p.w + padding {
        return None;
    }
    Some(view.size.y as f32 * extent / (p.w * view.pixels_per_point.max(1.)))
}
pub(super) fn small_for_preview(a: [f32; 3], b: [f32; 3], view: &View3d) -> bool {
    projected(a, b, view).is_some_and(|d| d < 48.)
}
pub(super) fn prioritize(records: &mut [ModelRecord], view: &View3d) {
    records.sort_by_cached_key(|model| {
        let b = &model.world_aabb;
        let p = projected(
            [b.mins.x, b.mins.y, b.mins.z],
            [b.maxs.x, b.maxs.y, b.maxs.z],
            view,
        );
        if view.selected.contains(&model.refno.refno())
            || view.selected.contains(&model.owner.refno())
        {
            0
        } else if p.is_some_and(|v| v >= 48.)
            || matches!(
                model.generic.as_str(),
                "BRAN" | "TUBI" | "SCTN" | "WALL" | "PANE" | "FLOOR" | "EQUI"
            )
        {
            1
        } else if p.is_some() {
            2
        } else {
            3
        }
    });
}

/// 等当前帧的可见性传播和代理过滤都结束后再取样。
/// 诊断独立于 UI 消费的回执，同帧完成的缓存命中也能得到相机可见名单。
pub(super) fn observe_visible(
    mut view: ResMut<View3d>,
    cameras: Query<(&Camera, &bevy::camera::visibility::VisibleEntities), With<ViewCamera>>,
    models: Query<&Mesh3d, With<ModelMesh>>,
    uploads: Option<Res<scene_upload::Uploads>>,
) {
    if !view.load_tracker.timing || view.load_tracker.candidates.is_empty() {
        return;
    }
    let Some(uploads) = uploads else { return };
    let found = cameras.iter().any(|(camera, list)| {
        camera.is_active
            && list.get(std::any::TypeId::of::<Mesh3d>()).iter().any(|id| {
                view.load_tracker
                    .candidates
                    .get(id)
                    .is_some_and(|&original| {
                        uploads.prepared(original)
                            && models.get(*id).is_ok_and(|mesh| mesh.0.id() == original)
                    })
            })
    });
    if found {
        view.load_tracker
            .counters
            .visible_ready_at
            .get_or_insert_with(Instant::now);
    }
    if found || view.mesh_progress.is_none() && view.pending_models.is_empty() {
        view.load_tracker.candidates.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_budget_shrinks_under_load_and_never_stops() {
        let mut tracker = LoadTracker {
            scheduling: true,
            ..default()
        };
        assert_eq!(tracker.allowance(false), 500);
        assert_eq!(tracker.allowance(true), 250);
        tracker.note_slice(Duration::from_millis(12), 300, false);
        assert_eq!(tracker.allowance(false), 100);
        tracker.note_slice(Duration::from_secs(5), 1, false);
        assert_eq!(tracker.allowance(false), 1);
    }
    #[test]
    fn large_idle_load_expands_only_while_cpu_time_allows() {
        let mut tracker = LoadTracker {
            scheduling: true,
            large_scene: true,
            remaining_instances: navigation::MIN_OBJECTS,
            ..default()
        };
        for _ in 0..12 {
            tracker.note_slice(Duration::from_millis(1), tracker.allowance(false), false);
        }
        assert_eq!(tracker.allowance(false), 3072);
        assert_eq!(tracker.allowance(true), 250);
        tracker.note_slice(Duration::from_millis(20), 500, false);
        assert_eq!(tracker.allowance(false), 250);
        tracker.note_slice(Duration::from_millis(4), 250, true);
        assert_eq!(tracker.allowance(true), 125);
    }
    #[test]
    fn material_index_preserves_multiple_instances_and_owner() {
        let (a, b) = (RefU64::from(23), RefU64::from(45));
        let mut index = MaterialIndex::default();
        let mut world = World::new();
        let x = world.spawn_empty().id();
        let y = world.spawn_empty().id();
        index.insert(x, [a, b]);
        index.insert(y, [a, a]);
        index.remove(x);
        assert_eq!(index.by_ref[&a].len(), 1);
        assert!(!index.by_ref.contains_key(&b));
        index.remove(y);
        assert!(index.by_ref.is_empty());
    }
    #[test]
    fn zero_remaining_is_not_terminal_until_queue_drains() {
        let mut p = begin_mesh_progress(0);
        p.settled_at = None;
        assert!(!p.finished());
        p.settled_at = Some(Instant::now());
        assert!(p.finished());
    }

    #[test]
    fn repeated_asset_is_unique_until_next_load() {
        let mut tracker = LoadTracker::default();
        let id = AssetId::<Mesh>::default();
        tracker.start_progress();
        assert!(tracker.completed.insert(id));
        assert!(!tracker.completed.insert(id));
        tracker.start_progress();
        assert!(tracker.completed.insert(id));
        tracker.reset();
        assert!(tracker.completed.is_empty());
    }
}
