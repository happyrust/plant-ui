//! 从渲染世界确认网格已准备好。只传递变化的资产 ID，不逐帧遍历整场。
use super::*;
use bevy::render::{
    mesh::RenderMesh,
    render_asset::{RenderAssetBytesPerFrameLimiter, RenderAssets},
};
use std::sync::{Arc, Mutex, atomic::Ordering};

#[derive(Default)]
struct Exchange {
    waiting: HashSet<AssetId<Mesh>>,
    arrived: Vec<AssetId<Mesh>>,
    bytes: usize,
    totals: RenderTotals,
    limit: Allowance,
    ranks: Option<Arc<HashMap<AssetId<Mesh>, u8>>>,
    stats: UploadStats,
}

#[derive(Resource, Default, Clone)]
struct Mailbox(Arc<Mutex<Exchange>>);

// 包含整个渲染世界中提供 byte_len 的资产，不能再加上 DTX 逻辑载荷。
#[derive(Default, Clone, Copy)]
pub(super) struct RenderTotals {
    pub bytes: u64,
    pub over_budget_frames: u64,
}

#[derive(Resource, Default)]
pub(super) struct Uploads {
    pub(super) prepared: HashSet<AssetId<Mesh>>,
    pub(super) arrived: Vec<AssetId<Mesh>>,
    pub(super) last_bytes: usize,
    pub(super) totals: RenderTotals,
    pub(super) stats: UploadStats,
}
impl Uploads {
    pub(super) fn prepared(&self, id: AssetId<Mesh>) -> bool {
        self.prepared.contains(&id)
    }
}

pub(super) fn install(app: &mut App) {
    let mailbox = Mailbox::default();
    let server = app.world().get_resource::<AssetServer>().cloned();
    let enabled = scene_hints::enabled("scene_upload", false);
    let priority = scene_hints::enabled("scene_priority", false);
    let timed = scene_hints::enabled("load_timing", false);
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    if let Some(server) = server
        && (enabled || timed)
    {
        render
            .insert_resource(Admission {
                server,
                enabled,
                queue: Queue::default(),
            })
            .add_systems(
                Render,
                schedule_uploads
                    .in_set(RenderSystems::PrepareAssets)
                    .before(allocate_and_free_meshes),
            );
    }
    render.insert_resource(mailbox.clone()).add_systems(
        Render,
        publish.after(render_system).in_set(RenderSystems::Render),
    );
    app.insert_resource(mailbox)
        .init_resource::<Uploads>()
        .add_systems(Update, receive.before(load_models));
    if enabled {
        app.add_systems(PostUpdate, update_limit.after(publish_camera));
        if priority {
            app.add_systems(PostUpdate, update_ranks.after(publish_camera));
        }
    }
}

fn publish(
    meshes: Res<RenderAssets<RenderMesh>>,
    budget: Res<RenderAssetBytesPerFrameLimiter>,
    mailbox: Res<Mailbox>,
) {
    let mut exchange = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
    exchange.bytes = budget.bytes_written.load(Ordering::Relaxed);
    exchange.totals.bytes += exchange.bytes as u64;
    if budget.max_bytes.is_some_and(|limit| exchange.bytes > limit) {
        exchange.totals.over_budget_frames += 1;
    }
    let Exchange {
        waiting, arrived, ..
    } = &mut *exchange;
    waiting.retain(|id| {
        if meshes.get(*id).is_some() {
            arrived.push(*id);
            false
        } else {
            true
        }
    });
}

fn receive(
    mut events: MessageReader<AssetEvent<Mesh>>,
    mailbox: Res<Mailbox>,
    mut uploads: ResMut<Uploads>,
) {
    let mut exchange = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
    uploads.last_bytes = exchange.bytes;
    uploads.totals = exchange.totals;
    uploads.stats = exchange.stats;
    let Uploads {
        prepared, arrived, ..
    } = &mut *uploads;
    arrived.clear();
    std::mem::swap(arrived, &mut exchange.arrived);
    #[cfg(all(target_arch = "wasm32", feature = "viewport-bench"))]
    if !arrived.is_empty() {
        cpu_probe::mark("uploadReceipt");
    }
    prepared.extend(arrived.iter().copied());
    for event in events.read() {
        match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                prepared.remove(id);
                exchange.waiting.insert(*id);
            }
            AssetEvent::Removed { id } => {
                prepared.remove(id);
                exchange.waiting.remove(id);
            }
            _ => {}
        }
    }
}

// 在 Bevy 分配网格缓冲之前控制准入。RenderAssetBytesPerFrame 仍管理整个渲染世界，
// 但其检查发生在网格分配之后，不能单独限制每帧实际进入分配器的几何量。
use bevy::render::{
    mesh::allocator::allocate_and_free_meshes,
    render_asset::{ExtractedAssets, RenderAsset},
};

const MIB: usize = 1024 * 1024;

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct UploadStats {
    pub frames: u64,
    pub bytes: u64,
    pub meshes: u64,
    pub peak: usize,
    pub backlog: usize,
    pub peak_backlog: usize,
    pub oversized: u64,
    pub discarded: u64,
}

#[derive(Clone, Copy)]
struct Allowance {
    bytes: usize,
    count: usize,
}
impl Default for Allowance {
    fn default() -> Self {
        Self {
            bytes: 4 * MIB,
            count: 128,
        }
    }
}
impl Allowance {
    fn for_view(moving: bool, slow: bool) -> Self {
        if moving {
            Self {
                bytes: MIB,
                count: 48,
            }
        } else if slow {
            Self {
                bytes: 2 * MIB,
                count: 80,
            }
        } else {
            Self::default()
        }
    }
}
struct Job {
    arrival: u64,
    rank: u8,
    id: AssetId<Mesh>,
    mesh: Mesh,
    bytes: usize,
}
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    arrival: u64,
    scratch: Vec<(AssetId<Mesh>, Mesh)>,
    bytes: usize,
    stats: UploadStats,
}
impl Queue {
    fn prioritize(&mut self, ranks: &HashMap<AssetId<Mesh>, u8>) {
        // 每件只查表一次，维持原序的队列无需搬动 Mesh。
        for job in &mut self.jobs {
            job.rank = ranks.get(&job.id).copied().unwrap_or(scene_priority::OTHER);
        }
        let order = |job: &Job| (job.rank, job.arrival);
        if !self.jobs.iter().is_sorted_by_key(order) {
            self.jobs.make_contiguous().sort_unstable_by_key(order);
        }
        // 每八个有提交的帧让最早的待上传网格先行，也适用于超过预算的整件。
        if (self.stats.frames + 1).is_multiple_of(8)
            && let Some((index, _)) = self
                .jobs
                .iter()
                .enumerate()
                .min_by_key(|(_, job)| job.arrival)
            && index > 0
            && let Some(job) = self.jobs.remove(index)
        {
            self.jobs.push_front(job);
        }
    }

    fn admit(
        &mut self,
        assets: &mut ExtractedAssets<RenderMesh>,
        allowance: Allowance,
        managed: impl Fn(AssetId<Mesh>) -> bool,
        enabled: bool,
        ranks: Option<&HashMap<AssetId<Mesh>, u8>>,
    ) {
        if self.jobs.is_empty() && assets.extracted.is_empty() {
            return;
        }
        // 新版本使排队中的旧版失效。已驻留网格的修改、卸载、辅助图元仍交给 Bevy 原路径。
        if !self.jobs.is_empty()
            && (!assets.removed.is_empty()
                || !assets.added.is_empty()
                || !assets.modified.is_empty())
        {
            self.jobs.retain(|job| {
                if assets.removed.contains(&job.id)
                    || assets.added.contains(&job.id)
                    || assets.modified.contains(&job.id)
                {
                    self.bytes -= job.bytes;
                    self.stats.discarded += 1;
                    false
                } else {
                    true
                }
            });
        }
        // 关闭准入时仅观测，不重排、重建或复制 Bevy 的待上传集合。
        if !enabled && self.jobs.is_empty() {
            let mut bytes = 0usize;
            let mut count = 0u64;
            for (id, mesh) in &assets.extracted {
                if managed(*id) && !assets.modified.contains(id) && !assets.removed.contains(id) {
                    let size = RenderMesh::byte_len(mesh).unwrap_or_default();
                    bytes += size;
                    count += 1;
                    self.stats.oversized += u64::from(size > allowance.bytes);
                }
            }
            if count > 0 {
                self.stats.bytes += bytes as u64;
                self.stats.meshes += count;
                self.stats.frames += 1;
                self.stats.peak = self.stats.peak.max(bytes);
            }
            return;
        }
        std::mem::swap(&mut self.scratch, &mut assets.extracted);
        for (id, mesh) in self.scratch.drain(..) {
            if !managed(id) || assets.modified.contains(&id) || assets.removed.contains(&id) {
                assets.extracted.push((id, mesh));
                continue;
            }
            let bytes = RenderMesh::byte_len(&mesh).unwrap_or(0);
            assets.added.remove(&id);
            self.bytes += bytes;
            self.arrival = self.arrival.wrapping_add(1);
            self.jobs.push_back(Job {
                id,
                mesh,
                bytes,
                arrival: self.arrival,
                rank: scene_priority::OTHER,
            });
        }
        if let Some(ranks) = ranks
            && !self.jobs.is_empty()
        {
            self.prioritize(ranks);
        }
        let mut sent = 0usize;
        let mut count = 0usize;
        while let Some(job) = self.jobs.front() {
            if enabled
                && count > 0
                && (sent.saturating_add(job.bytes) > allowance.bytes || count >= allowance.count)
            {
                break;
            }
            let Some(job) = self.jobs.pop_front() else {
                break;
            };
            if job.bytes > allowance.bytes {
                self.stats.oversized += 1;
            }
            sent += job.bytes;
            self.bytes -= job.bytes;
            count += 1;
            assets.added.insert(job.id);
            assets.extracted.push((job.id, job.mesh));
        }
        if count > 0 {
            self.stats.frames += 1;
            self.stats.bytes += sent as u64;
            self.stats.meshes += count as u64;
            self.stats.peak = self.stats.peak.max(sent);
        }
        self.stats.backlog = self.bytes;
        self.stats.peak_backlog = self.stats.peak_backlog.max(self.bytes);
    }
}

#[derive(Resource)]
struct Admission {
    server: AssetServer,
    enabled: bool,
    queue: Queue,
}

fn schedule_uploads(
    mut admission: ResMut<Admission>,
    mut assets: ResMut<ExtractedAssets<RenderMesh>>,
    prepared: Res<RenderAssets<RenderMesh>>,
    mailbox: Res<Mailbox>,
) {
    if assets.extracted.is_empty() && admission.queue.jobs.is_empty() {
        return;
    }
    let (limit, ranks) = {
        let state = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        (state.limit, state.ranks.clone())
    };
    let Admission {
        server,
        enabled,
        queue,
    } = &mut *admission;
    queue.admit(
        &mut assets,
        limit,
        |id| {
            if prepared.get(id).is_some() {
                return false;
            }
            server
                .get_path(id)
                .is_some_and(|p| p.source().as_str() == Some(mesh_source::SOURCE_NAME))
        },
        *enabled,
        ranks.as_deref(),
    );
    mailbox.0.lock().unwrap_or_else(|e| e.into_inner()).stats = queue.stats;
}

#[derive(Default)]
struct Pressure {
    last: Option<Instant>,
    slow: u8,
}
impl Pressure {
    fn sample(&mut self, now: Instant, moving: bool) -> Allowance {
        if let Some(previous) = self.last.replace(now) {
            let dt = now.saturating_duration_since(previous);
            if dt >= Duration::from_millis(28) {
                self.slow = 4;
            } else if dt <= Duration::from_millis(20) {
                self.slow = self.slow.saturating_sub(1);
            }
        }
        Allowance::for_view(moving, self.slow != 0)
    }
}

fn update_limit(view: Res<View3d>, mailbox: Res<Mailbox>, mut pressure: Local<Pressure>) {
    let limit = pressure.sample(Instant::now(), view.interacting());
    mailbox.0.lock().unwrap_or_else(|e| e.into_inner()).limit = limit;
}

/// 同一资产的任一实例进入视野即可提升它的优先级。
fn best_rank(uses: &[scene_priority::Hint], lens: scene_priority::Lens, view: &View3d) -> u8 {
    let mut best = 5;
    for hint in uses {
        best = best.min(hint.rank(lens, view));
        if best == 0 {
            break;
        }
    }
    best
}

/// 镜头、选择或显隐变化时才重算所有待上传网格。普通新增与完成回执只更新相关 ID。
fn update_ranks(
    mut view: ResMut<View3d>,
    mailbox: Res<Mailbox>,
    mut last: Local<Option<scene_priority::Revision>>,
) {
    if view.load_tracker.upload_hints.is_empty() {
        view.load_tracker.dirty_uploads.clear();
        if last.take().is_some() {
            mailbox.0.lock().unwrap_or_else(|e| e.into_inner()).ranks = None;
        }
        return;
    }
    let lens = scene_priority::Lens::from_view(&view);
    let full = last.get_or_insert_default().refresh(lens, &view);
    if !full && view.load_tracker.dirty_uploads.is_empty() {
        return;
    }
    let mut dirty = std::mem::take(&mut view.load_tracker.dirty_uploads);
    let pending = &view.load_tracker.upload_hints;
    let scored = if full {
        let ranks: HashMap<_, _> = pending
            .iter()
            .map(|(&id, uses)| (id, best_rank(uses, lens, &view)))
            .collect();
        let count = ranks.len();
        mailbox.0.lock().unwrap_or_else(|e| e.into_inner()).ranks = Some(Arc::new(ranks));
        dirty.clear();
        count
    } else {
        // 投影在锁外计算。渲染端只在本帧准入期间持有快照，通常可原地更新。
        let mut count = 0;
        let updates: Vec<_> = dirty
            .drain()
            .map(|id| {
                let rank = pending.get(&id).map(|uses| {
                    count += 1;
                    best_rank(uses, lens, &view)
                });
                (id, rank)
            })
            .collect();
        let mut state = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        let table = Arc::make_mut(state.ranks.get_or_insert_default());
        for (id, rank) in updates {
            if let Some(rank) = rank {
                table.insert(id, rank);
            } else {
                table.remove(&id);
            }
        }
        count
    };
    let tracker = &mut view.load_tracker;
    tracker.dirty_uploads = dirty;
    tracker.counters.upload_priority_passes += usize::from(full);
    tracker.counters.upload_priority_assets += scored;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_receipts_wake_once_and_expire_when_modified_or_removed() {
        let id = AssetId::<Mesh>::default();
        let mut app = App::new();
        app.add_message::<AssetEvent<Mesh>>()
            .init_resource::<Mailbox>()
            .init_resource::<Uploads>()
            .add_systems(Update, receive);
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Added { id });
        app.update();
        assert!(!app.world().resource::<Uploads>().prepared(id));
        let mailbox = app.world().resource::<Mailbox>().clone();
        {
            let mut x = mailbox.0.lock().unwrap();
            assert!(x.waiting.remove(&id));
            x.arrived.push(id);
        }
        app.update();
        assert_eq!(app.world().resource::<Uploads>().arrived, vec![id]);
        app.update();
        assert!(app.world().resource::<Uploads>().arrived.is_empty());
        assert!(app.world().resource::<Uploads>().prepared(id));
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Modified { id });
        app.update();
        assert!(!app.world().resource::<Uploads>().prepared(id));
        app.world_mut()
            .write_message(AssetEvent::<Mesh>::Removed { id });
        app.update();
        assert!(mailbox.0.lock().unwrap().waiting.is_empty());
    }

    fn fixture(count: usize) -> (Vec<Handle<Mesh>>, ExtractedAssets<RenderMesh>) {
        let mut source = Assets::<Mesh>::default();
        let mut extracted = ExtractedAssets::<RenderMesh>::default();
        let mut handles = vec![];
        for _ in 0..count {
            let mesh = Mesh::from(Cuboid::from_size(Vec3::ONE));
            let h = source.add(mesh.clone());
            extracted.added.insert(h.id());
            extracted.extracted.push((h.id(), mesh));
            handles.push(h);
        }
        (handles, extracted)
    }

    #[test]
    fn upload_budget_limits_before_allocation_and_a_large_mesh_progresses() {
        let (ids, mut incoming) = fixture(5);
        let cost = RenderMesh::byte_len(&incoming.extracted[0].1).unwrap();
        let mut q = Queue::default();
        q.admit(
            &mut incoming,
            Allowance {
                bytes: cost * 2,
                count: 5,
            },
            |_| true,
            true,
            None,
        );
        assert_eq!(incoming.extracted.len(), 2);
        assert_eq!(incoming.added.len(), 2);
        assert_eq!(q.stats.backlog, 3 * cost);
        assert_eq!(q.stats.peak, cost * 2);
        let mut batch = ExtractedAssets::default();
        q.admit(
            &mut batch,
            Allowance { bytes: 1, count: 1 },
            |_| true,
            true,
            None,
        );
        assert_eq!(batch.extracted[0].0, ids[2].id());
        assert_eq!(q.stats.oversized, 1);
        let mut batch = ExtractedAssets::default();
        q.admit(&mut batch, Allowance::default(), |_| true, true, None);
        assert_eq!(batch.extracted.len(), 2);
        assert_eq!(q.stats.bytes, 5 * cost as u64);
        assert_eq!(q.stats.backlog, 0);
    }

    #[test]
    fn stale_assets_leave_the_queue_and_unmanaged_meshes_bypass_it() {
        let (ids, mut incoming) = fixture(6);
        let mut q = Queue::default();
        q.admit(
            &mut incoming,
            Allowance {
                bytes: MIB,
                count: 1,
            },
            |id| id != ids[5].id(),
            true,
            None,
        );
        assert_eq!(incoming.extracted.len(), 2);
        assert!(incoming.added.contains(&ids[5].id()));
        let mut batch = ExtractedAssets::default();
        batch.removed.insert(ids[1].id());
        batch.modified.insert(ids[2].id());
        batch.added.insert(ids[2].id());
        batch
            .extracted
            .push((ids[2].id(), Mesh::from(Cuboid::from_size(Vec3::splat(2.)))));
        q.admit(
            &mut batch,
            Allowance {
                bytes: MIB,
                count: 1,
            },
            |_| true,
            true,
            None,
        );
        assert_eq!(q.stats.discarded, 2);
        assert_eq!(batch.extracted.len(), 2);
        assert_eq!(batch.extracted[0].0, ids[2].id());
        assert_eq!(batch.extracted[1].0, ids[3].id());
        assert!(batch.removed.contains(&ids[1].id()));
        let mut batch = ExtractedAssets::default();
        batch.removed.insert(ids[4].id());
        q.admit(&mut batch, Allowance::default(), |_| true, true, None);
        assert!(batch.extracted.is_empty());
        assert_eq!(q.stats.backlog, 0);
    }
    #[test]
    fn upload_budget_trims_during_motion_and_recovers_after_four_short_frames() {
        let mut pressure = Pressure::default();
        let t = Instant::now();
        assert_eq!(pressure.sample(t, false).bytes, 4 * MIB);
        assert_eq!(
            pressure.sample(t + Duration::from_millis(32), false).bytes,
            2 * MIB
        );
        assert_eq!(
            pressure.sample(t + Duration::from_millis(48), true).bytes,
            MIB
        );
        for i in 4..=5 {
            assert_eq!(
                pressure
                    .sample(t + Duration::from_millis(i * 16), false)
                    .bytes,
                2 * MIB
            );
        }
        assert_eq!(
            pressure.sample(t + Duration::from_millis(96), false).bytes,
            4 * MIB
        );
    }

    #[test]
    fn observe_only_preserves_order_and_does_not_queue_meshes() {
        let (ids, mut stream) = fixture(4);
        let mut q = Queue::default();
        let ptr = stream.extracted.as_ptr();
        q.admit(
            &mut stream,
            Allowance { bytes: 1, count: 1 },
            |_| true,
            false,
            None,
        );
        assert_eq!(stream.extracted.as_ptr(), ptr);
        assert_eq!(q.stats.meshes, 4);
        assert_eq!(q.stats.backlog, 0);
        assert!(q.jobs.is_empty());
        assert_eq!(
            stream.extracted.iter().map(|v| v.0).collect::<Vec<_>>(),
            ids.iter().map(|h| h.id()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn upload_priorities_change_without_dropping_or_starving_old_assets() {
        let (ids, mut incoming) = fixture(12);
        let mut q = Queue::default();
        let mut ranks = HashMap::new();
        for h in &ids {
            ranks.insert(h.id(), 2);
        }
        ranks.insert(ids[0].id(), 5);
        ranks.insert(ids[10].id(), 0);
        let mut delivered = Vec::new();
        for step in 0..12 {
            if step == 1 {
                ranks.insert(ids[11].id(), 0);
            }
            q.admit(
                &mut incoming,
                Allowance {
                    bytes: MIB,
                    count: 1,
                },
                |_| true,
                true,
                Some(&ranks),
            );
            assert_eq!(incoming.extracted.len(), 1);
            delivered.push(incoming.extracted[0].0);
            incoming = ExtractedAssets::default();
        }
        assert_eq!(delivered[0], ids[10].id());
        assert_eq!(delivered[1], ids[11].id());
        assert_eq!(delivered[7], ids[0].id());
        assert_eq!(delivered.into_iter().collect::<HashSet<_>>().len(), 12);
        assert_eq!(q.stats.backlog, 0);
    }

    #[test]
    fn shared_asset_priority_updates_incrementally_and_releases_the_snapshot() {
        let mut app = App::new();
        let (handles, _) = fixture(4);
        let ids: Vec<_> = handles.iter().map(Handle::id).collect();
        let hint = |id| scene_priority::Hint::new(RefU64(id), RefU64(90), "BOX", None);
        let mut view = blank_view();
        view.set_selection(vec![RefU64(7)], Some(RefU64(7)));
        for (i, &id) in ids.iter().enumerate() {
            view.load_tracker
                .upload_hints
                .insert(id, vec![hint(i as u64)]);
        }
        app.insert_resource(view)
            .init_resource::<Mailbox>()
            .add_systems(Update, update_ranks);
        let mailbox = app.world().resource::<Mailbox>().clone();
        let snapshot = || mailbox.0.lock().unwrap().ranks.clone().unwrap();
        let scored = |app: &App| {
            app.world()
                .resource::<View3d>()
                .load_tracker
                .counters
                .upload_priority_assets
        };
        app.update();
        let original = snapshot();
        assert_eq!(scored(&app), 4);
        app.update();
        assert_eq!(scored(&app), 4);
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            let tracker = &mut view.load_tracker;
            tracker.upload_hints.get_mut(&ids[0]).unwrap().push(hint(7));
            tracker.upload_hints.remove(&ids[1]);
            tracker.dirty_uploads.extend([ids[0], ids[1]]);
        }
        app.update();
        assert_eq!(scored(&app), 5);
        assert_eq!(original[&ids[0]], scene_priority::OTHER);
        assert_eq!(snapshot()[&ids[0]], 0);
        assert!(!snapshot().contains_key(&ids[1]));
        app.world_mut()
            .resource_mut::<View3d>()
            .set_selection(vec![RefU64(2)], None);
        app.update();
        assert_eq!(scored(&app), 8);
        assert_eq!(snapshot()[&ids[0]], scene_priority::OTHER);
        assert_eq!(snapshot()[&ids[2]], 0);
        app.world_mut()
            .resource_mut::<View3d>()
            .load_tracker
            .reset();
        app.update();
        assert!(mailbox.0.lock().unwrap().ranks.is_none());
    }
}
