//! 相机感知的加载顺序。只改变尚未交付的顺序，保留每条原始记录与原有显隐语义。
use super::*;
use std::sync::RwLock;

const LEVELS: usize = 6;
const FAIR_INTERVAL: usize = 8;
const RESCORE_AFTER: u8 = 4;
pub(super) const OTHER: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    clip: Mat4,
    height: f32,
}
static CAMERA: RwLock<Option<Lens>> = RwLock::new(None);

/// 读面只取一次不可变快照，不在请求或排序时持锁。
pub fn current() -> Option<Lens> {
    *CAMERA.read().unwrap_or_else(|e| e.into_inner())
}
pub(super) fn clear() {
    *CAMERA.write().unwrap_or_else(|e| e.into_inner()) = None;
}
pub(super) fn publish(view: Res<View3d>) {
    if !view.load_tracker.priority {
        return;
    }
    // 首个空间包已按整根边界取景时，后续包也可响应缩放。空视口不沿用上一工程的镜头。
    let lens = (view.has_model_bounds() || view.load_tracker.preview.framed)
        .then(|| Lens::from_view(&view));
    let mut last = CAMERA.write().unwrap_or_else(|e| e.into_inner());
    if *last != lens {
        *last = lens;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    center: Vec3,
    half: Vec3,
}

impl Bounds {
    /// 清单的毫米坐标只在接收时转换一次。非法范围作为未知边界保留。
    pub fn from_mm(bounds: [f64; 6]) -> Option<Self> {
        let [x, y, z, u, v, w] = bounds.map(|a| a as f32);
        scene_bounds_from_mm([x, y, z], [u, v, w]).map(Self::new)
    }

    pub(super) fn new((min, max): (Vec3, Vec3)) -> Self {
        Self {
            center: min * 0.5 + max * 0.5,
            half: max * 0.5 - min * 0.5,
        }
    }
}

impl Lens {
    /// 由调用方提供 Bevy 的列主序裁剪变换。用于空间清单的视锥判断。
    pub fn from_clip(columns: [f32; 16]) -> Self {
        Self {
            clip: Mat4::from_cols_array(&columns),
            height: 1.,
        }
    }

    pub(super) fn from_view(view: &View3d) -> Self {
        Self {
            clip: view.clip_from_world,
            height: view.size.y as f32 / view.pixels_per_point.max(1.),
        }
    }
    pub(super) fn framed(view: &View3d, camera: &Transform, projection: &Projection) -> Self {
        let mut p = projection.clone();
        p.update(view.size.x.max(1) as f32, view.size.y.max(1) as f32);
        Self {
            clip: p.get_clip_from_view() * camera.to_matrix().inverse(),
            ..Self::from_view(view)
        }
    }

    /// 使用齐次裁剪面做保守相交。正交相机下 w 恒定，不能拿世界半径和 w 直接比较。
    fn project(self, b: Bounds) -> Option<(bool, f32)> {
        let p = self.clip * b.center.extend(1.);
        if !p.is_finite() || !b.half.is_finite() || self.height <= 0. || !self.clip.is_finite() {
            return None;
        }
        let extent = |axis| self.clip.row(axis).truncate().abs().dot(b.half);
        let w = extent(3);
        let far = p.w + w;
        if far <= 0.
            || p.x.abs() > far + extent(0)
            || p.y.abs() > far + extent(1)
            || p.z < -extent(2)
            || p.z > far + extent(2)
        {
            return Some((false, 0.));
        }
        let size = if p.w <= w {
            f32::INFINITY
        } else {
            self.height * self.clip.row(1).truncate().length() * b.half.length() / p.w
        };
        Some((true, size))
    }

    /// 作为既有清单面积/字节排序的第一关键字，只调整尚未提交的叶。
    pub fn tile_rank(self, bounds: Option<Bounds>) -> u8 {
        match bounds.and_then(|b| self.project(b)) {
            Some((true, _)) => 0,
            None => 1,
            Some((false, _)) => 2,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Hint {
    pub id: RefU64,
    owner: RefU64,
    pub(super) major: bool,
    bounds: Option<Bounds>,
}
impl Hint {
    pub(super) fn new(id: RefU64, owner: RefU64, noun: &str, bounds: Option<(Vec3, Vec3)>) -> Self {
        Self {
            id,
            owner,
            major: scene_batches::protected(noun),
            bounds: bounds.map(Bounds::new),
        }
    }
    pub(super) fn rank(self, lens: Lens, view: &View3d) -> u8 {
        if view.desired_visibility.get(&self.id) == Some(&false) {
            return 5;
        }
        if view.selected.contains(&self.id)
            || view.selected.contains(&self.owner)
            || view.primary == Some(self.id)
            || view.primary == Some(self.owner)
            || view.clearance_targets.contains_key(&self.id)
            || view.clearance_targets.contains_key(&self.owner)
        {
            return 0;
        }
        match self.bounds.and_then(|b| lens.project(b)) {
            Some((true, size)) if self.major || size >= 48. => 1,
            Some((true, _)) => 2,
            None => OTHER,
            Some((false, _)) => 4,
        }
    }
}

#[derive(Default)]
pub(super) struct Revision {
    lens: Option<Lens>,
    changes: u64,
    frames: u8,
}
impl Revision {
    pub(super) fn refresh(&mut self, lens: Lens, view: &View3d) -> bool {
        self.frames = self.frames.saturating_add(1);
        let force = self.lens.is_none() || self.changes != view.load_tracker.priority_epoch;
        let moved = self.lens != Some(lens);
        if !force && (!moved || (view.interacting() && self.frames < RESCORE_AFTER)) {
            return false;
        }
        self.lens = Some(lens);
        self.changes = view.load_tracker.priority_epoch;
        self.frames = 0;
        true
    }
}

/// 模型不参与排序。队列里只放原始序号，已发出的槽位不再参与重新分级。
pub(super) struct Queue {
    rows: Vec<Option<ModelRecord>>,
    hints: Vec<Hint>,
    bands: [VecDeque<usize>; LEVELS],
    revision: Revision,
    left: usize,
    sent: usize,
}
#[derive(Default, Debug)]
pub(super) struct Sample {
    pub rescored: bool,
    pub foreground: usize,
    pub background: usize,
    pub fair: usize,
    pub hints: Vec<Hint>,
}
impl Queue {
    pub(super) fn new(rows: VecDeque<ModelRecord>, hints: Vec<Hint>) -> Self {
        debug_assert_eq!(rows.len(), hints.len());
        Self {
            left: rows.len(),
            rows: rows.into_iter().map(Some).collect(),
            hints,
            bands: default(),
            revision: default(),
            sent: 0,
        }
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = &ModelRecord> {
        self.rows.iter().flatten()
    }
    pub(super) fn into_models(self) -> Vec<ModelRecord> {
        self.rows.into_iter().flatten().collect()
    }
    pub(super) fn retain(&mut self, mut keep: impl FnMut(&ModelRecord) -> bool) {
        for slot in &mut self.rows {
            if slot.as_ref().is_some_and(|r| !keep(r)) {
                *slot = None;
                self.left -= 1;
            }
        }
        self.revision = default();
    }
    pub(super) fn is_empty(&self) -> bool {
        self.left == 0
    }
    fn next(&self) -> Option<(usize, bool)> {
        // 每八条优先给最早的后台项一个名额，单帧预算为一条时仍然前进。
        if (self.sent + 1).is_multiple_of(FAIR_INTERVAL)
            && let Some((level, _)) = self
                .bands
                .iter()
                .enumerate()
                .skip(OTHER as usize)
                .filter_map(|(level, band)| band.front().map(|i| (level, *i)))
                .min_by_key(|(_, i)| *i)
        {
            return Some((level, true));
        }
        self.bands
            .iter()
            .position(|b| !b.is_empty())
            .map(|level| (level, false))
    }
    pub(super) fn take(
        &mut self,
        view: &View3d,
        lens: Lens,
        limit: usize,
    ) -> (Vec<ModelRecord>, Sample) {
        let mut sample = Sample::default();
        if self.revision.refresh(lens, view) {
            for b in &mut self.bands {
                b.clear();
            }
            for (index, hint) in self.hints.iter().enumerate() {
                if self.rows[index].is_some() {
                    self.bands[hint.rank(lens, view) as usize].push_back(index);
                }
            }
            sample.rescored = true;
        }
        let mut budget = scene_load::SliceBudget::new(limit);
        let mut ids = Vec::new();
        while let Some((level, fair)) = self.next() {
            let index = self.bands[level][0];
            let Some(row) = self.rows[index].as_ref() else {
                unreachable!("已消费的模型不能再次入队")
            };
            if !budget.accept(row) {
                break;
            }
            self.bands[level].pop_front();
            if level < OTHER as usize {
                sample.foreground += 1;
            } else {
                sample.background += 1;
            }
            if fair {
                sample.fair += 1;
            }
            self.sent += 1;
            self.left -= 1;
            ids.push(index);
            sample.hints.push(self.hints[index]);
        }
        let rows = ids
            .into_iter()
            .map(|idx| self.rows[idx].take().expect("每个索引只交付一次"))
            .collect();
        (rows, sample)
    }
}

impl scene_load::LoadTracker {
    pub(super) fn applied_priority(&mut self, s: &Sample) {
        let c = &mut self.counters;
        c.priority_passes += usize::from(s.rescored);
        c.foreground_records += s.foreground;
        c.background_records += s.background;
        c.fair_records += s.fair;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lens(offset: f32) -> Lens {
        Lens {
            clip: Mat4::from_translation(Vec3::new(-offset, 0., 0.)),
            height: 800.,
        }
    }
    fn bounds(x: f32) -> (Vec3, Vec3) {
        (
            Vec3::new(x - 0.01, -0.01, 0.4),
            Vec3::new(x + 0.01, 0.01, 0.6),
        )
    }
    fn hint(n: u64, x: f32, kind: &str) -> Hint {
        let (lo, hi) = bounds(x);
        Hint::new(
            RefU64(n),
            RefU64(100 + n),
            kind,
            Some((lo, hi.min(lo + Vec3::splat(0.02)))),
        )
    }
    fn queue(hints: Vec<Hint>) -> Queue {
        let rows = hints
            .iter()
            .map(|h| {
                plant_ui::ModelRecord::from(aios_core::GeomInstQuery {
                    refno: h.id.into(),
                    owner: h.owner.into(),
                    old_refno: None,
                    world_aabb: aios_core::basic::aabb::ParryAabb::default().0,
                    world_trans: Transform::IDENTITY,
                    insts: vec![],
                    has_neg: false,
                    generic: "BOX".into(),
                    pts: None,
                    date: None,
                })
            })
            .collect();
        Queue::new(rows, hints)
    }
    fn ids(rows: Vec<ModelRecord>) -> Vec<RefU64> {
        rows.into_iter().map(|r| r.refno.refno()).collect()
    }
    #[test]
    fn camera_change_promotes_new_visible_parts_without_repeating_previous_work() {
        let view = blank_view();
        let mut q = queue(vec![
            hint(1, 4., "EQUI"),
            hint(2, 0., "BOX"),
            hint(3, 0., "PIPE"),
            hint(4, 4., "WALL"),
        ]);
        assert_eq!(ids(q.take(&view, lens(0.), 1).0), [RefU64(3)]);
        assert_eq!(ids(q.take(&view, lens(4.), 2).0), [RefU64(1), RefU64(4)]);
        assert_eq!(ids(q.take(&view, lens(4.), 1).0), [RefU64(2)]);
        assert!(q.is_empty());
    }
    #[test]
    fn owner_selection_overrides_camera_but_hidden_and_unloaded_rows_stay_out_of_front() {
        let mut view = blank_view();
        view.selected.insert(RefU64(101));
        view.desired_visibility.insert(RefU64(3), false);
        let mut q = queue(vec![
            hint(3, 0., "WALL"),
            hint(2, 0., "PIPE"),
            hint(1, 8., "BOX"),
            hint(4, 0., "EQUI"),
        ]);
        assert_eq!(ids(q.take(&view, lens(0.), 1).0), [RefU64(1)]);
        q.retain(|r| r.refno.refno() != RefU64(2));
        assert_eq!(ids(q.take(&view, lens(0.), 4).0), [RefU64(4), RefU64(3)]);
    }
    #[test]
    fn fairness_survives_tiny_frame_budgets_and_coincident_rows() {
        let view = blank_view();
        let mut hints = vec![hint(900, 4., "BOX"), hint(900, 4., "BOX")];
        hints.extend((1..=32).map(|id| hint(id, 0., "SCTN")));
        let mut q = queue(hints);
        let mut out = vec![];
        while !q.is_empty() {
            out.extend(ids(q.take(&view, lens(0.), 1).0));
        }
        assert_eq!(out.len(), 34);
        assert_eq!(out[7], RefU64(900));
        assert_eq!(out[15], RefU64(900));
        assert_eq!(out.iter().filter(|&&v| v == RefU64(900)).count(), 2);
    }
    #[test]
    fn perspective_depth_and_invalid_bounds_do_not_lose_records() {
        use bevy::camera::CameraProjection;
        let p = PerspectiveProjection::default();
        let l = Lens {
            clip: p.get_clip_from_view(),
            height: 700.,
        };
        let center = |z| Bounds {
            center: Vec3::new(0., 0., z),
            half: Vec3::splat(0.1),
        };
        assert!(l.project(center(-5.)).unwrap().0);
        assert!(!l.project(center(5.)).unwrap().0);
        assert_eq!(l.tile_rank(Bounds::from_mm([f64::NAN; 6])), 1);
        assert!(lens(0.).project(Bounds::new(bounds(1.005))).unwrap().0);
        let mut q = queue(vec![Hint::new(RefU64(12), RefU64(1), "BOX", None)]);
        assert_eq!(ids(q.take(&blank_view(), l, 1).0), [RefU64(12)]);
    }

    #[test]
    fn continuous_motion_is_throttled_but_picking_is_immediate() {
        let mut view = blank_view();
        let mut state = Revision::default();
        view.interacting_until = Some(Instant::now() + Duration::from_secs(2));
        assert!(state.refresh(lens(0.), &view));
        for i in 1..RESCORE_AFTER {
            assert!(!state.refresh(lens(i as f32), &view));
        }
        assert!(state.refresh(lens(4.), &view));
        view.set_selection(vec![RefU64(51)], Some(RefU64(51)));
        assert!(state.refresh(lens(4.), &view));
        assert!(!state.refresh(lens(4.), &view));
        view.interacting_until = None;
        assert!(state.refresh(lens(5.), &view));
    }

    #[test]
    fn repeated_turns_keep_every_record_and_reproduce_static_ties() {
        let mut view = blank_view();
        let mut q = queue(
            (1..=4097)
                .map(|i| {
                    hint(
                        i,
                        ((i % 12) as f32) * 3.,
                        if i % 3 == 0 { "BRAN" } else { "BOX" },
                    )
                })
                .collect(),
        );
        let mut out = Vec::new();
        view.interacting_until = Some(Instant::now() + Duration::from_secs(4));
        let mut passes = 0;
        while !q.is_empty() {
            let (rows, s) = q.take(&view, lens(((out.len() % 12) as f32) * 3.), 37);
            assert!(!rows.is_empty() && rows.len() <= 37);
            passes += usize::from(s.rescored);
            out.extend(ids(rows));
        }
        assert!(passes > 1 && passes < 40);
        out.sort_unstable_by_key(|id| id.0);
        assert_eq!(out, (1..=4097).map(RefU64).collect::<Vec<_>>());
    }

    #[test]
    fn exhausted_budget_retains_order_and_background_work() {
        let mut view = blank_view();
        let mut q = queue(vec![
            hint(1, 0., "BOX"),
            hint(2, 0., "EQUI"),
            hint(3, 0., "PIPE"),
            hint(4, 3., "BOX"),
        ]);
        assert_eq!(ids(q.take(&view, lens(0.), 1).0), [RefU64(2)]);
        view.model(ModelAction::SetVisible {
            refnos: vec![RefU64(3)],
            visible: false,
        });
        assert_eq!(ids(q.take(&view, lens(0.), 1).0), [RefU64(1)]);
        assert_eq!(ids(q.take(&view, lens(0.), 1).0), [RefU64(4)]);
        assert_eq!(ids(q.take(&view, lens(0.), 1).0), [RefU64(3)]);
        assert!(q.is_empty());
    }
}
