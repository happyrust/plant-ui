//! 交互期间按世界坐标分块，先判断整块，只有尺寸混合的块才逐件投影。
//! 本索引只筛选三维相机的显示列表。源实体、拾取、模型树继续使用精确几何。
use super::*;
use bevy::camera::primitives::Aabb;

pub(super) const CELL: f32 = 100.; // 1 世界单位 = 100 mm
const HIDE: f32 = 1.;
const RESTORE: f32 = 1.5;

#[derive(Clone, Copy)]
pub(super) struct Sphere {
    pub(super) center: Vec3,
    radius: f32,
}

impl Sphere {
    pub(super) fn radius(self) -> f32 {
        self.radius
    }

    pub(super) fn from_bounds(bounds: &Aabb, world: &GlobalTransform) -> Option<Self> {
        let center = world.transform_point(bounds.center.into());
        let m = world.affine().matrix3;
        let h = bounds.half_extents;
        if !h.is_finite() || h.min_element() < 0. {
            return None;
        }
        let radius = (m.x_axis.abs() * h.x + m.y_axis.abs() * h.y + m.z_axis.abs() * h.z).length();
        (center.is_finite() && radius.is_finite()).then_some(Self { center, radius })
    }
}

#[derive(Clone, Copy)]
pub(super) struct ProjectionTest {
    clip: Mat4,
    scale: f32,
    depth_scale: f32,
    valid: bool,
    thresholds: (f32, f32),
    near: Option<Vec4>,
}

impl ProjectionTest {
    pub(super) fn new(clip: Mat4, height: f32) -> Self {
        let scale = clip.row(1).truncate().length() * height;
        let depth_scale = clip.row(3).truncate().length();
        Self {
            clip,
            thresholds: (HIDE, RESTORE),
            near: None,
            scale,
            depth_scale,
            valid: clip.is_finite() && scale.is_finite() && scale > 0. && depth_scale.is_finite(),
        }
    }
    pub(super) fn adaptive(clip: Mat4, height: f32, thresholds: (f32, f32)) -> Self {
        // Bevy 的反向深度近面为 z = w。相交或位于近面之前时一律保留。
        let near = clip.row(3) - clip.row(2);
        Self {
            thresholds,
            near: Some(near),
            ..Self::new(clip, height)
        }
    }

    pub(super) fn hide(self, was_visible: bool, sphere: Sphere) -> bool {
        let (hide, restore) = self.thresholds;
        self.diameter(sphere)
            .is_some_and(|v| v < if was_visible { hide } else { restore })
    }

    pub(super) fn diameter(self, sphere: Sphere) -> Option<f32> {
        if !self.valid {
            return None;
        }
        if let Some(near) = self.near {
            let margin =
                near.dot(sphere.center.extend(1.)) - near.truncate().length() * sphere.radius;
            if !margin.is_finite() || margin <= 0. || sphere.radius <= 0. {
                return None;
            }
        }
        let p = self.clip * sphere.center.extend(1.);
        let w = p.w - self.depth_scale * sphere.radius;
        if !p.is_finite() || !w.is_finite() || w <= 0. {
            return None;
        }
        let size = sphere.radius * self.scale / w;
        size.is_finite().then_some(size)
    }
}

pub(super) fn omit(visible_before: bool, size: Option<f32>) -> bool {
    size.is_some_and(|v| v < if visible_before { HIDE } else { RESTORE })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Decision {
    #[default]
    Show,
    Tiny,
    Outside,
    Mixed,
}

struct Member {
    sphere: Sphere,
    hidden: bool,
}

struct Block {
    min: Vec3,
    max: Vec3,
    min_radius: f32,
    max_radius: f32,
    parts: Vec<Member>,
    decision: Decision,
}

impl Default for Block {
    fn default() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
            min_radius: f32::INFINITY,
            max_radius: 0.,
            parts: Vec::new(),
            decision: Decision::Show,
        }
    }
}

impl Block {
    fn insert(&mut self, s: Sphere) -> usize {
        // 用完整世界包围球扩展范围，中心在相邻块的物件也不会被错裁。
        self.min = self.min.min(s.center - Vec3::splat(s.radius));
        self.max = self.max.max(s.center + Vec3::splat(s.radius));
        self.min_radius = self.min_radius.min(s.radius);
        self.max_radius = self.max_radius.max(s.radius);
        let slot = self.parts.len();
        self.parts.push(Member {
            sphere: s,
            hidden: false,
        });
        slot
    }

    fn classify(&self, p: ProjectionTest) -> Decision {
        if !p.valid {
            return Decision::Show;
        }
        let center = self.min * 0.5 + self.max * 0.5;
        let half = self.max * 0.5 - self.min * 0.5;
        let clip = p.clip;
        let position = clip * center.extend(1.);
        if !half.is_finite() || !position.is_finite() {
            return Decision::Mixed;
        }
        // 只用左右上下四面。近远面继续由 Bevy 按相机投影约定处理。
        // 大坐标下平移和旋转会相消，误差按点积各项的绝对值估算。
        let extent = |axis: usize| {
            let r = clip.row(axis).abs();
            let margin = 32. * f32::EPSILON * (r.dot((center.abs() + half).extend(1.)) + 1.);
            r.truncate().dot(half) + margin
        };
        let dw = extent(3);
        let w_min = position.w - dw;
        let w_max = position.w + dw;
        if !w_max.is_finite() || !w_min.is_finite() || w_min <= 0. {
            return Decision::Mixed;
        }
        if position.x.abs() > w_max + extent(0) || position.y.abs() > w_max + extent(1) {
            return Decision::Outside;
        }
        // w_min 不大于每件包围球最近点的 w，w_max 不小于最远点的 w。
        // 两个界都使用严格的滞回阈值，临界处由逐件路径裁决。
        let upper = self.max_radius * p.scale / w_min;
        let lower = self.min_radius * p.scale / w_max;
        if !upper.is_finite() || !lower.is_finite() {
            return Decision::Mixed;
        }
        if upper < p.thresholds.0 - 1e-5 {
            if let Some(near) = p.near {
                let margin = near.dot(center.extend(1.)) - near.truncate().abs().dot(half);
                if !margin.is_finite() || margin <= 0. || self.min_radius <= 0. {
                    return Decision::Mixed;
                }
            }
            Decision::Tiny
        } else if lower > p.thresholds.1 + 1e-5 {
            Decision::Show
        } else {
            Decision::Mixed
        }
    }

    fn test(&mut self, p: ProjectionTest, stats: &mut Work) {
        let previous = self.decision;
        self.decision = self.classify(p);
        let count = self.parts.len();
        match self.decision {
            Decision::Outside => {
                stats.outside += count;
                stats.hidden += count;
            }
            Decision::Tiny => {
                stats.tiny += count;
                stats.hidden += count;
            }
            Decision::Show => stats.shown += count,
            Decision::Mixed => {
                stats.tested += count;
                for part in &mut self.parts {
                    // 从屏外回到视锥时宁可先保留，不能沿用屏外剔除状态。
                    let was_hidden = match previous {
                        Decision::Tiny => true,
                        Decision::Mixed => part.hidden,
                        Decision::Show | Decision::Outside => false,
                    };
                    part.hidden = p.hide(!was_hidden, part.sphere);
                    stats.hidden += usize::from(part.hidden);
                }
            }
        }
    }

    fn hidden(&self, slot: usize) -> bool {
        match self.decision {
            Decision::Mixed => self.parts[slot].hidden,
            Decision::Show => false,
            Decision::Tiny | Decision::Outside => true,
        }
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Work {
    pub blocks: usize,
    pub protected: usize,
    pub hovered: usize,
    pub outside: usize,
    pub tiny: usize,
    pub shown: usize,
    pub tested: usize,
    pub hidden: usize,
}

#[derive(Default)]
pub(super) struct Index {
    blocks: Vec<Block>,
    // 反向表只在相机名单过滤时读，整块可判定时无需逐件改标志。
    slots: HashMap<Entity, (usize, usize)>,
    pub work: Work,
}

impl Index {
    pub(super) fn rebuild(&mut self, candidates: impl IntoIterator<Item = (Entity, Sphere)>) {
        self.clear();
        let mut cells = HashMap::new();
        for (entity, sphere) in candidates {
            let cell = (sphere.center / CELL).floor().as_ivec3();
            let block = *cells.entry(cell).or_insert_with(|| {
                self.blocks.push(Block::default());
                self.blocks.len() - 1
            });
            let slot = self.blocks[block].insert(sphere);
            self.slots.insert(entity, (block, slot));
        }
    }
    pub(super) fn clear(&mut self) {
        self.blocks.clear();
        self.slots.clear();
        self.work = Work::default();
    }
    pub(super) fn update(&mut self, projection: ProjectionTest) -> Work {
        let mut work = Work {
            blocks: self.blocks.len(),
            protected: self.work.protected,
            hovered: self.work.hovered,
            ..default()
        };
        for b in &mut self.blocks {
            b.test(projection, &mut work);
        }
        debug_assert_eq!(
            work.outside + work.tiny + work.shown + work.tested,
            self.slots.len()
        );
        self.work = work;
        work
    }
    pub(super) fn slot(&self, id: &Entity) -> Option<(usize, usize)> {
        self.slots.get(id).copied()
    }
    pub(super) fn hidden_at(&self, (block, slot): (usize, usize)) -> bool {
        self.blocks[block].hidden(slot)
    }
    pub(super) fn reset_history(&mut self) {
        for b in &mut self.blocks {
            b.decision = Decision::Show;
        }
        self.work.hidden = 0;
    }
    pub(super) fn hidden(&self, id: &Entity) -> bool {
        self.work.hidden > 0
            && self
                .slots
                .get(id)
                .is_some_and(|&(block, slot)| self.blocks[block].hidden(slot))
    }
}

/// 每次连续交互只输出一条汇总，避免逐帧日志扰动采样。
#[derive(Default)]
pub(super) struct Metrics {
    frames: u64,
    rebuilds: u64,
    blocks: u64,
    outside: u64,
    tiny: u64,
    shown: u64,
    tested: u64,
    protected: u64,
    hovered: u64,
    hidden: u64,
    build: Duration,
    steady: Duration,
    filter: Duration,
    filters: u64,
}

impl Metrics {
    pub(super) fn sample(&mut self, work: Work, first: bool, started: Option<Instant>) {
        let Some(t) = started else { return };
        let elapsed = t.elapsed();
        self.frames += 1;
        self.blocks += work.blocks as u64;
        self.outside += work.outside as u64;
        self.tiny += work.tiny as u64;
        self.shown += work.shown as u64;
        self.tested += work.tested as u64;
        self.protected += work.protected as u64;
        self.hovered += work.hovered as u64;
        self.hidden += work.hidden as u64;
        if first {
            self.rebuilds += 1;
            self.build += elapsed;
        } else {
            self.steady += elapsed;
        }
    }
    pub(super) fn filtering(&mut self, t: Instant) {
        self.filters += 1;
        self.filter += t.elapsed();
    }
    pub(super) fn finish(&mut self) {
        if self.frames == 0 {
            return;
        }
        let m = std::mem::take(self);
        let line = format!(
            concat!(
                "[plant-cull] {{\"frames\":{},\"rebuilds\":{},\"blocks\":{},",
                "\"outside\":{},\"tiny\":{},\"shown\":{},\"tested\":{},",
                "\"protected\":{},\"hovered\":{},\"hidden\":{},",
                "\"build_us\":{},\"steady_us\":{},\"filter_us\":{},\"filters\":{}}}"
            ),
            m.frames,
            m.rebuilds,
            m.blocks,
            m.outside,
            m.tiny,
            m.shown,
            m.tested,
            m.protected,
            m.hovered,
            m.hidden,
            m.build.as_micros(),
            m.steady.as_micros(),
            m.filter.as_micros(),
            m.filters,
        );
        #[cfg(target_arch = "wasm32")]
        web_sys::console::info_1(&line.into());
        #[cfg(not(target_arch = "wasm32"))]
        eprintln!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ball(x: f32, r: f32) -> Sphere {
        Sphere {
            center: Vec3::new(x, 2., 0.),
            radius: r,
        }
    }
    fn ortho(h: f32) -> ProjectionTest {
        ProjectionTest::new(Mat4::from_scale(Vec3::splat(0.01)), h)
    }
    #[test]
    fn mixed_blocks_and_size_bands_match_scalar_reference() {
        let mut world = World::new();
        let members: Vec<_> = (0..120)
            .map(|i| {
                (
                    world.spawn_empty().id(),
                    ball(0.25 + i as f32 * 0.3, 0.01 + (i % 9) as f32 * 0.13),
                )
            })
            .collect();
        let mut index = Index::default();
        index.rebuild(members.iter().copied());
        let mut hidden = HashSet::new();
        for height in [50., 110., 130., 150., 250., 20000., 250., 100., 50.] {
            let p = ortho(height);
            let work = index.update(p);
            assert_eq!(work.blocks, 1);
            for &(id, b) in &members {
                let expected = omit(!hidden.contains(&id), p.diameter(b));
                if expected {
                    hidden.insert(id);
                } else {
                    hidden.remove(&id);
                }
                assert_eq!(index.hidden(&id), expected);
            }
            assert_eq!(work.hidden, hidden.len());
        }
    }
    #[test]
    fn offscreen_reentry_boundary_and_large_coordinates_are_conservative() {
        let mut world = World::new();
        let [off, edge, near, far] = std::array::from_fn(|_| world.spawn_empty().id());
        let mut index = Index::default();
        index.rebuild([
            (off, ball(-300., 0.12)),
            (edge, ball(110., 11.)),
            (near, ball(5., 0.5)),
            (far, ball(1000000., 1.)),
        ]);
        let w = index.update(ortho(1000.));
        assert_eq!(w.outside, 2);
        assert!(!index.hidden(&edge));
        assert!(index.hidden(&off));
        let mut p = ortho(1000.);
        p.clip.w_axis.x = 3.;
        index.update(p);
        assert!(!index.hidden(&off));
        p.clip.w_axis.x = -10000.;
        index.update(p);
        assert!(!index.hidden(&far));
        index.update(ProjectionTest::new(Mat4::NAN, 1000.));
        assert_eq!(index.work.hidden, 0);
    }
    #[test]
    fn sphere_crossing_camera_and_bad_bounds_are_kept() {
        let mut world = World::new();
        let id = world.spawn_empty().id();
        let mut index = Index::default();
        index.rebuild([(
            id,
            Sphere {
                center: Vec3::new(0., 0., -0.1),
                radius: 1.,
            },
        )]);
        index.update(ProjectionTest::new(
            Mat4::perspective_infinite_reverse_rh(1., 1., 0.01),
            800.,
        ));
        assert!(!index.hidden(&id));
        let b = Aabb::from_min_max(Vec3::splat(-1.), Vec3::ONE);
        let pose = GlobalTransform::from(Transform::from_scale(Vec3::new(-2., 3., 0.5)));
        assert!((Sphere::from_bounds(&b, &pose).unwrap().radius - 13.25_f32.sqrt()).abs() < 1e-5);
        assert!(Sphere::from_bounds(&b, &GlobalTransform::from_translation(Vec3::NAN)).is_none());
    }
    #[test]
    fn homogeneous_blocks_skip_all_individual_projections() {
        let mut world = World::new();
        let mut index = Index::default();
        index.rebuild((0..1024).map(|i| {
            let x = match i % 4 {
                0 => -250.,
                1 => -50.,
                2 => 20.,
                _ => 350.,
            };
            (
                world.spawn_empty().id(),
                ball(x, if i % 4 == 1 { 0.01 } else { 1. }),
            )
        }));
        let work = index.update(ortho(1000.));
        assert_eq!(
            (
                work.blocks,
                work.tiny,
                work.shown,
                work.outside,
                work.tested
            ),
            (4, 256, 256, 512, 0)
        );
        assert_eq!(work.hidden, 768);
    }

    #[test]
    fn uniform_bounds_are_conservative_for_rotated_perspective_views() {
        let mut world = World::new();
        let members: Vec<_> = (0..512)
            .map(|i| {
                let x = ((i * 37) % 173) as f32 - 86.;
                let y = ((i * 61) % 173) as f32 - 86.;
                let z = -240. - ((i * 97) % 337) as f32;
                let radius = if z < -400. {
                    0.01
                } else if x < 0. {
                    2.
                } else {
                    (i % 11) as f32 * 0.08
                };
                (
                    world.spawn_empty().id(),
                    Sphere {
                        center: Vec3::new(x, y, z),
                        radius,
                    },
                )
            })
            .collect();
        let mut idx = Index::default();
        idx.rebuild(members.iter().copied());
        let mut hidden = HashSet::new();
        for step in -6..=6 {
            let clip = Mat4::perspective_rh(1.25, 1.5, 0.1, 3000.)
                * Mat4::from_rotation_y(step as f32 * 0.025);
            let p = ProjectionTest::new(clip, 720.);
            let work = idx.update(p);
            assert!(work.tested < members.len());
            assert_eq!(work.outside, 0);
            for &(id, b) in &members {
                let expected = omit(!hidden.contains(&id), p.diameter(b));
                if expected {
                    hidden.insert(id);
                } else {
                    hidden.remove(&id);
                }
                assert_eq!(idx.hidden(&id), expected, "step {step}, {id:?}");
            }
        }
    }
}
