//! 房间视图的房间体图层与直段截断（2026-09-29 直段截断计划 M2 / M3；ADR-0028 / ADR-0029）。
//!
//! 放在一处，是因为后一件完全依赖前一件：
//!
//! - **房间体图层**：宿主交来这间房在册面板的模型记录，这里把它们画成半透明的房间体：使用固定配色的
//!   正反两档淡蓝填充，加上特征边线（墙角、墙与地面 / 顶板的交线）。它不挂拾取、不进可见性账，
//!   与尺寸标注层一样挂在 `SceneRoot` 旁边，所以隔离、显示 / 隐藏、整场重装都碰不到它。面板网格
//!   全部就位后，用 `plant_room` 建出房间体（判定三角网）。
//! - **直段截断**（ADR-0028）：直段是共享单位原型按实例变换摆放的，截断就是把原型沿管轴的区间
//!   重映射到保留的那一截。直管件（FTUB / STRT）是整件烘焙的网格，管轴从网格读，同样只改变换。
//!   只动网格那一级子实体：保留段沿管轴重映射，整段在外的子实体隐藏，一段留下几截就补几个同原型的
//!   兄弟实体；每个截点盖一片同原型压成 2 mm 的断口，刷剖切色。模型根的变换、可见性与包围盒都不动，
//!   eye、隔离快照与 `view.bounds` 照旧。拾取是主世界三角形上的 CPU 射线，改了变换、藏了子实体，
//!   墙外那截自然点不中。
//!
//! 截断只动截断目标：宿主给的候选分支（BRAN / HANG）名下的直段，与宿主给的直管件。每帧限量处理，
//! 重装进来的自动补截。关掉、换房间、退出都先整批复原：变换还原、隐藏撤销、补出来的实体撤掉。
//!
//! 截断目标不只听宿主从类型上认出来的那一份（2026-12-08）：成员名下的直段与直管件也算，直段两端的构件
//! 有一头在册的分支也算。分支名下的其它元素（路由成员：管件、阀门、支架件）不截，按位置定去留：
//! 不论是否在册，整件落在房间体外的藏起来，跨着墙的整件留着。按模型根分组，不拆散一个阀门。
//!
//! 改变换只对棱柱成立。不是棱柱、又跨着墙的直段与直管件（带法兰的风管直段、带横档的桥架）真切网格：逐三角对两个
//! 半空间裁剪，第一截换掉子实体自己的网格，刀口的断口是截点的凸包；复原时把原来的网格换回去（[`slice`]）。

mod terminals;

use std::collections::{HashMap, HashSet, VecDeque};

use aios_core::{GeomInstQuery, RefU64};
use bevy::asset::{AssetId, AssetServer, Assets, LoadState, RenderAssetUsages};
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy::render::mesh::{PrimitiveTopology, VertexAttributeValues};
use bevy::render::render_resource::Face;
use plant_room::{RoomSolid, panel_tri_mesh, solid::PartPlacement};
use plant_ui::vm::RouteClipStats;

use super::{
    ModelMesh, ModelPickTarget, ModelRoot, TubeSegmentRoot, View3d, fallback_line_material,
    invalid_tubi_fallback_line_mesh, mesh_source, scene_bounds_from_mm, scene_transform,
};

/// 断口的厚度（mm）：薄到读作一个面，又厚到在任何观察距离上都不与墙面、管壁争深度。
const CAP_THICKNESS_MM: f32 = 2.0;
/// 断口的截面比管子放大一点，盖住原型自带的端面和截点附近那一小段管壁。
const CAP_SCALE: f32 = 1.02;
/// 剖切色：一档洋红，与选中的橙红、X-Ray 的淡蓝、标注的近白和管道 / 结构 / 设备各档类型色都分得开。
const SECTION_COLOR: Color = Color::srgb_u8(0xD9, 0x46, 0xEF);
/// 每帧最多截几段。一根主管可能穿过半个厂，候选上千段时分几帧做完，HUD 报进度。
const TUBES_PER_FRAME: usize = 256;
/// 「沿某根局部轴的棱柱」判据的相对容差：顶点离两个端面的距离不超过长度的这个比例。
const PRISM_TOL: f32 = 1e-4;
/// 直管件的管轴判据：网格沿几根轴都算棱柱时（实心方盒三根都算），最长的那根至少是次长的这么多倍
/// 才认它是管轴。短而粗的方盒判不出方向，宁可原样画，也不沿截面方向截错。
const COMPONENT_AXIS_RATIO: f32 = 2.0;
/// 虚拟空间浅青填充与正反两档不透明度。从房外看，朝向相机的近墙与顶板
/// 盖在房内设备上，只留一层薄纱；背向相机的远墙与地面在设备后面当底，浓一点把房间的形状托出来。
const ROOM_FILL_RGB: [u8; 3] = [67, 191, 197];
const ROOM_FRONT_ALPHA: u8 = 23;
const ROOM_BACK_ALPHA: u8 = 54;
/// 虚拟空间特征边线，使用与普通选中高亮不同的深青色。
const ROOM_EDGE_COLOR: Color = Color::srgb_u8(22, 125, 137);
/// 特征边的折角阈值：相邻两面的法线夹角超过它，公共边就画出来。墙角、墙与地面 / 顶板的交线是
/// 90°，同一面墙剖分出来的对角线是 0°。
const FEATURE_EDGE_DEG: f32 = 20.0;
/// 焊点的网格边长占网格包围盒最长边的比例。烘焙网格每个三角形各带一份顶点，同一个角上的几份
/// 坐标相同，落进同一格。
const WELD_REL: f64 = 1e-5;

/// 宿主交给视口的一次房间体（直段截断计划 §4.3）。
pub struct RoomVolumeBatch {
    /// 宿主这一次房间视图的帧号，原样回在 [`RoomClipStatus::generation`] 上，晚到的回执靠它认。
    pub generation: u64,
    /// 在册面板的模型记录（毫米、PDMS 世界系），与模型装载用的是同一种记录。
    pub panels: Vec<GeomInstQuery>,
    /// 截断候选：直段挂在它们名下的 BRAN / HANG。
    pub carriers: Vec<RefU64>,
    /// 截断候选里的直管件（FTUB / STRT / CTSTRA）：网格挂在它们自己名下。
    pub components: Vec<RefU64>,
    /// 这间房的全部成员。成员名下的直段与直管件也是截断目标：直段以所属分支的 refno 渲染，分支
    /// 自己在册就够认，不必等宿主从类型上认出它是分支。
    pub members: Vec<RefU64>,
    /// 路由成员：候选分支后代。归属和实际几何是否相交是两件事。
    pub route_members: Vec<RefU64>,
    pub route_paths: Vec<Vec<RefU64>>,
    pub routes_incomplete: bool,
    /// 「截断直段」开关此刻的值。
    pub truncate: bool,
    /// 宿主已经认定房间体不全时带上原因（例如有的在册面板没有模型）。照样画半透明，但不截断。
    pub unavailable: Option<String>,
}

/// 房间体与截断此刻走到哪一步。
#[derive(Debug, Clone, PartialEq)]
pub enum RoomClipPhase {
    /// 面板网格在加载（按网格数计）。
    Loading { done: usize, total: usize },
    /// 房间体就绪，直段在逐段截。
    Computing { done: usize, total: usize },
    /// 做完了；截断关着时计数全零。
    Ready,
    /// 房间体取不全，不截断。
    Unavailable(String),
}

/// 房间体图层上一拍的回执，宿主抄进 HUD 与日志。
#[derive(Debug, Clone, PartialEq)]
pub struct RoomClipStatus {
    pub generation: u64,
    pub truncate: bool,
    pub phase: RoomClipPhase,
    /// 截断的段数（留下一截或几截，截点有断口）。
    pub cut: usize,
    /// 整段在房间体外、不画的段数。
    pub hidden: usize,
    /// 整段在房间体内、原样画的段数。
    pub whole: usize,
    /// 判不出管轴（网格不是棱柱、方盒短而粗，或没加载成）又跨着房间体边界、截不了而原样画的段数。
    /// 判不出管轴但整件在房间体内 / 外的，照常记进 `whole` / `hidden`。
    pub skipped: usize,
    /// 宿主交来的截断候选（去重后）：分支几根、直管件几件。
    pub carriers: usize,
    pub components: usize,
    /// 场景里找到的、挂在候选名下的直段与直管件网格。截断开着、房间体就绪而它为 0，就是候选
    /// 一个都没装进场景（所在的 SITE / ZONE 没打开），什么都截不到。
    pub found: usize,
    /// 隐藏的房外管件实例数。
    pub parts_hidden: usize,
    pub route: RouteClipStats,
}

/// 宿主交来的房间体指令，由 [`apply_room_clip_ops`] 按序执行。
pub(crate) enum RoomClipOp {
    Set(RoomVolumeBatch),
    Truncate(bool),
    Clear,
}

impl View3d {
    /// 挂上一间房的房间体（整层替换）：上一间的直段先整批复原，房间体图层撤掉，再按这一间来。
    /// 房间视图里「视图适应」与 Home 从此对准这间房的房间体。
    pub fn set_room_volume(&mut self, batch: RoomVolumeBatch) {
        self.room_frame_bounds = panel_bounds_mm(&batch.panels)
            .and_then(|(min_mm, max_mm)| scene_bounds_from_mm(min_mm, max_mm));
        self.room_clip_ops.push_back(RoomClipOp::Set(batch));
    }

    /// 拨「截断直段」：关 = 直段整批复原，开 = 按房间体重新截。没有房间体时是无操作。
    pub fn set_room_truncation(&mut self, on: bool) {
        self.room_clip_ops.push_back(RoomClipOp::Truncate(on));
    }

    /// 撤掉房间体图层，直段整批复原。没挂着时是无操作。
    pub fn clear_room_volume(&mut self) {
        self.room_frame_bounds = None;
        self.room_clip_ops.push_back(RoomClipOp::Clear);
    }

    /// 房间体图层上一拍的回执；没有房间体时为 `None`。
    pub fn room_clip_status(&self) -> Option<RoomClipStatus> {
        self.room_clip_status.clone()
    }
}

/// 一组面板记录的世界包围盒并集（毫米、PDMS 世界系）。宿主拿它对房间体取景，视口拿它做「视图
/// 适应」。非有限或翻转的盒子跳过；一个都不剩时为 `None`。
pub fn panel_bounds_mm(panels: &[GeomInstQuery]) -> Option<([f32; 3], [f32; 3])> {
    let mut bounds: Option<(Vec3, Vec3)> = None;
    for record in panels {
        let aabb = &record.world_aabb;
        let min = Vec3::new(aabb.mins.x, aabb.mins.y, aabb.mins.z);
        let max = Vec3::new(aabb.maxs.x, aabb.maxs.y, aabb.maxs.z);
        if !min.is_finite() || !max.is_finite() || min.cmpgt(max).any() {
            continue;
        }
        bounds = Some(match bounds {
            Some((lo, hi)) => (lo.min(min), hi.max(max)),
            None => (min, max),
        });
    }
    bounds.map(|(min, max)| (min.to_array(), max.to_array()))
}

/// 截断对象是哪一种（`CONTEXT.md`「直段」「直管件」），决定管轴怎么认。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StraightKind {
    /// 直段：共享单位原型按实例变换摆放，管轴按构造就是原型的局部 Z。
    Segment,
    /// 直管件：整件烘焙、按毫米摆的网格，管轴落在哪根局部轴上从网格读。
    Component,
}

/// 直管件的类型名：FTUB（定长直管）、STRT（风管等的直段）与 CTSTRA（桥架直段）。
pub(crate) fn is_straight_component(generic: &str) -> bool {
    let generic = generic.trim();
    ["FTUB", "STRT", "CTSTRA"]
        .iter()
        .any(|straight| generic.eq_ignore_ascii_case(straight))
}

/// 一段直段或一件直管件的网格子实体（`load_models` 挂上）。截断与复原都从这里记下的原样出发。
#[derive(Component, Clone)]
pub(crate) struct TubeBody {
    kind: StraightKind,
    /// 子实体原本的局部变换（`inst.transform`）。
    base: Transform,
    /// 所属模型根的 `world_trans`（毫米、PDMS 世界系）。根的变换装进场景之后不再改。
    root: Transform,
    /// 无效直段的虚线网格原样。截断后按新长度换网格（保住 100 / 80 mm 的节距），复原时换回来。
    invalid_line: Option<Handle<Mesh>>,
}

impl TubeBody {
    pub(crate) fn solid(base: Transform, root: Transform) -> Self {
        Self {
            kind: StraightKind::Segment,
            base,
            root,
            invalid_line: None,
        }
    }

    pub(crate) fn invalid(base: Transform, root: Transform, line: Handle<Mesh>) -> Self {
        Self {
            kind: StraightKind::Segment,
            base,
            root,
            invalid_line: Some(line),
        }
    }

    pub(crate) fn component(base: Transform, root: Transform) -> Self {
        Self {
            kind: StraightKind::Component,
            base,
            root,
            invalid_line: None,
        }
    }
}

/// 截断时补出来的兄弟段与断口。复原时整批撤掉。
#[derive(Component)]
pub(crate) struct TubeExtra;

/// 房间体图层根。与 `SceneRoot` 平级，隔离、显示 / 隐藏、整场重装都碰不到它。
#[derive(Component)]
struct RoomVolumeLayer;

/// 全部断口共用的一枚材质。
#[derive(Resource)]
pub(crate) struct SectionMaterial(pub(crate) Handle<StandardMaterial>);

fn section_material() -> StandardMaterial {
    StandardMaterial {
        base_color: SECTION_COLOR,
        unlit: true,
        double_sided: true,
        cull_mode: None,
        ..default()
    }
}

/// 房间体图层的三枚材质：正面一档、背面一档填充与特征边线。
#[derive(Resource, Default)]
pub(crate) struct RoomVolumeMaterials {
    pub(super) front: Handle<StandardMaterial>,
    pub(super) back: Handle<StandardMaterial>,
    pub(super) edges: Handle<StandardMaterial>,
}

/// 房间体填充：无光照浅青色，按朝向分出深浅。`front` 只画朝向相机的面，否则只画
/// 背向相机的面。
fn room_fill_material(front: bool) -> StandardMaterial {
    let [r, g, b] = ROOM_FILL_RGB;
    let alpha = if front { ROOM_FRONT_ALPHA } else { ROOM_BACK_ALPHA };
    StandardMaterial {
        base_color: Color::srgba_u8(r, g, b, alpha),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        // 分开剔除正反面，避免每一档都重复绘制两面。
        double_sided: true,
        cull_mode: Some(if front { Face::Back } else { Face::Front }),
        // 两档挂在同一个位置上，排序距离相同：正面一档排后画，叠在背面一档上。小于 1 才不落成
        // 渲染管线里的深度偏移。
        depth_bias: if front { 0.5 } else { 0.0 },
        ..default()
    }
}

pub(crate) fn setup_room_clip(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.insert_resource(SectionMaterial(materials.add(section_material())));
    commands.insert_resource(RoomVolumeMaterials {
        front: materials.add(room_fill_material(true)),
        back: materials.add(room_fill_material(false)),
        edges: materials.add(fallback_line_material(ROOM_EDGE_COLOR)),
    });
}

/// 原型网格在自己局部系里的形状：沿某根局部轴的棱柱，两个端面在这根轴上的坐标与截面中心。
///
/// 圆管原型 `CylinderV3` 是 z ∈ [0, 1]，矩形风管原型 `BoxV1` 是居中的 z ∈ [-0.5, 0.5]，
/// 烘焙出来的管身各有各的范围，所以范围只从网格自己读，写死会把风管截偏半根。直管件的网格是整件
/// 烘焙的，管轴不一定在 Z 上：R220 的 FTUB 是 x ∈ [0, 1500] 的实心方盒。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Prism {
    /// 管轴是哪根局部轴：0 = X、1 = Y、2 = Z。
    axis: usize,
    /// 两个端面在管轴上的坐标。
    a0: f32,
    a1: f32,
    /// 截面中心；管轴那一维恒为 0。
    centre: Vec3,
}

impl Prism {
    /// 无效直段的虚线网格按构造就是局部 +Z 的 [0, 1]（`invalid_tubi_fallback_line_mesh`）。
    const UNIT_LINE: Prism = Prism {
        axis: 2,
        a0: 0.0,
        a1: 1.0,
        centre: Vec3::ZERO,
    };

    fn length(&self) -> f32 {
        self.a1 - self.a0
    }

    /// 管轴上坐标为 `a` 的截面中心。
    fn point(&self, a: f32) -> Vec3 {
        let mut point = self.centre;
        point[self.axis] = a;
        point
    }

    /// 三角网全部顶点都落在垂直于 `axis` 的两个端面上、两个端面的截面一样大，才算沿这根轴的棱柱。
    /// 锥（截面两头不一样大）、中间有顶点的（开孔、布尔过的、带法兰的）都不算，截了会走样。
    fn along(positions: &[[f32; 3]], min: Vec3, max: Vec3, axis: usize) -> Option<Prism> {
        let length = max[axis] - min[axis];
        if !length.is_finite() || !(length > 0.0) {
            return None;
        }
        let tol = length * PRISM_TOL;
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let empty = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        let (mut bottom, mut top) = (empty, empty);
        for p in positions {
            let section = Vec2::new(p[u], p[v]);
            let end = if (p[axis] - min[axis]).abs() <= tol {
                &mut bottom
            } else if (p[axis] - max[axis]).abs() <= tol {
                &mut top
            } else {
                return None;
            };
            end.0 = end.0.min(section);
            end.1 = end.1.max(section);
        }
        let span = Vec2::new(max[u] - min[u], max[v] - min[v])
            .max_element()
            .max(f32::EPSILON);
        let same = (bottom.0 - top.0).abs().max_element() <= span * 1e-3
            && (bottom.1 - top.1).abs().max_element() <= span * 1e-3;
        (same && bottom.0.is_finite() && top.0.is_finite()).then(|| {
            let mut centre = (min + max) * 0.5;
            centre[axis] = 0.0;
            Prism {
                axis,
                a0: min[axis],
                a1: max[axis],
                centre,
            }
        })
    }
}

/// 原型网格沿三根局部轴各算不算棱柱，按 X、Y、Z 排；`None` = 沿那根轴不算。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Prisms {
    along: [Option<Prism>; 3],
    end_axis: Option<usize>,
}

/// 烘焙风管的原点落在一个端面中心时，沿该面的法线截，不能沿碰墙的截面宽度截。
fn centred_end_axis(min: Vec3, max: Vec3) -> Option<usize> {
    let span = max - min;
    if !span.is_finite() || span.min_element() <= 0.0 {
        return None;
    }
    let tolerance = span * PRISM_TOL;
    let centred = |i: usize| ((min[i] + max[i]) * 0.5).abs() <= tolerance[i];
    (0..3).find(|&axis| {
        min[axis].abs().min(max[axis].abs()) <= tolerance[axis]
            && centred((axis + 1) % 3)
            && centred((axis + 2) % 3)
    })
}

impl Prisms {
    fn of(mesh: &Mesh) -> Prisms {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return Prisms::default();
        }
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            return Prisms::default();
        };
        let Some((min, max)) = local_bounds(positions) else {
            return Prisms::default();
        };
        Prisms {
            along: [0, 1, 2].map(|axis| Prism::along(positions, min, max, axis)),
            end_axis: centred_end_axis(min, max),
        }
    }

    /// 按截断对象挑管轴；`None` = 截不了。直段只认局部 Z：原型按构造沿 Z 摆，单位方盒三根轴
    /// 都算棱柱也只能是 Z。直管件优先认端面中心，其次才按长短判断。
    fn pick(&self, kind: StraightKind) -> Option<Prism> {
        match kind {
            StraightKind::Segment => self.along[2],
            StraightKind::Component => {
                if let Some(axis) = self.end_axis {
                    return self.along[axis];
                }
                let mut found: Vec<Prism> = self.along.iter().flatten().copied().collect();
                found.sort_by(|a, b| b.length().total_cmp(&a.length()));
                match found.as_slice() {
                    [] => None,
                    [only] => Some(*only),
                    [longest, next, ..] => {
                        let clear = longest.length() >= COMPONENT_AXIS_RATIO * next.length();
                        clear.then_some(*longest)
                    }
                }
            }
        }
    }
}

impl Prisms {
    /// 直管件短而粗、从长短上判不出管轴时，问房间体：哪根棱柱轴的中线被房间体截成了几截，就沿哪根截
    /// （2026-12-08）。方盒沿哪根轴都是棱柱，沿与墙相交的那根截，留下的就是房间体内的那一截；几根都
    /// 被截到取最长的。直段不走这一条：它的管轴按构造就是局部 Z。
    fn pick_by_room(&self, body: &TubeBody, solid: &RoomSolid) -> Option<Prism> {
        if body.kind != StraightKind::Component || self.end_axis.is_some() {
            return None;
        }
        self.along
            .iter()
            .flatten()
            .copied()
            .filter(|prism| {
                let (a, b) = axis_of(body, *prism);
                matches!(plan_of(solid.inside_intervals(a, b)), Plan::Cut(_))
            })
            .max_by(|a, b| a.length().total_cmp(&b.length()))
    }
}

/// 网格顶点在自己局部系里的包围盒；一个顶点都没有时为 `None`。
fn local_bounds(positions: &[[f32; 3]]) -> Option<(Vec3, Vec3)> {
    let mut min = Vec3::INFINITY;
    let mut max = Vec3::NEG_INFINITY;
    for p in positions {
        let p = Vec3::from_array(*p);
        min = min.min(p);
        max = max.max(p);
    }
    (min.is_finite() && max.is_finite()).then_some((min, max))
}

/// 管轴两端的世界坐标（毫米、PDMS 世界系）：原型两个端面的截面中心，过子实体变换再过模型根。
fn axis_of(body: &TubeBody, prism: Prism) -> (DVec3, DVec3) {
    let end = |a: f32| {
        body.root
            .transform_point(body.base.transform_point(prism.point(a)))
            .as_dvec3()
    };
    (end(prism.a0), end(prism.a1))
}

/// 保留 `[t0, t1]` 那一截的子实体局部变换：原型沿管轴的 [a0, a1] 映到这一截对应的那一段。
///
/// 重映射只沿管轴缩放、平移，没有旋转，所以 `base × 它` 仍是精确的 TRS（缩放两两对角相乘）。
fn piece_transform(base: &Transform, prism: Prism, t0: f64, t1: f64) -> Transform {
    let start = prism.a0 + t0 as f32 * prism.length();
    let k = (t1 - t0) as f32;
    let mut translation = Vec3::ZERO;
    translation[prism.axis] = start - prism.a0 * k;
    let mut scale = Vec3::ONE;
    scale[prism.axis] = k;
    *base
        * Transform {
            translation,
            rotation: Quat::IDENTITY,
            scale,
        }
}

/// 截点 `t` 处断口的局部变换：同一原型压成 [`CAP_THICKNESS_MM`] 厚、以截点为中心，截面绕管轴
/// 放大 [`CAP_SCALE`]。
fn cap_transform(base: &Transform, prism: Prism, t: f64, length_mm: f32) -> Transform {
    let k = CAP_THICKNESS_MM / length_mm.max(f32::EPSILON);
    let centre = prism.a0 + t as f32 * prism.length();
    let half = 0.5 * k * prism.length();
    let s = CAP_SCALE;
    let mut translation = (1.0 - s) * prism.centre;
    translation[prism.axis] = centre - half - prism.a0 * k;
    let mut scale = Vec3::splat(s);
    scale[prism.axis] = k;
    *base
        * Transform {
            translation,
            rotation: Quat::IDENTITY,
            scale,
        }
}

/// 一段直段的去向。
enum Plan {
    Whole,
    Hidden,
    Cut(Vec<[f64; 2]>),
}

fn plan_of(intervals: Vec<[f64; 2]>) -> Plan {
    match intervals.as_slice() {
        [] => Plan::Hidden,
        [[t0, t1]] if *t0 <= 0.0 && *t1 >= 1.0 => Plan::Whole,
        _ => Plan::Cut(intervals),
    }
}

/// 截断保留的是网格轴两端，不一定是路由的 from、to 顺序。
/// 例如 AMS 的隐式圆管常从 to 往 from 建模，不能写死为局部 +Z。
#[derive(Clone, Copy)]
struct CutEnds {
    axis: (DVec3, DVec3),
    kept: [bool; 2],
}

impl CutEnds {
    fn in_route_order(self, from: Option<DVec3>, to: Option<DVec3>) -> Option<[bool; 2]> {
        if self.kept[0] == self.kept[1] {
            return Some(self.kept);
        }
        let (a, b) = self.axis;
        // 比较正接与反接的距离平方和。缺一端时用另一端，不能用分支原点代替管件。
        let direction = match (from, to) {
            (Some(f), Some(t)) => t - f,
            (Some(f), None) => (a + b) * 0.5 - f,
            (None, Some(t)) => t - (a + b) * 0.5,
            (None, None) => return None,
        };
        let alignment = direction.dot(b - a);
        if !alignment.is_finite() || alignment.abs() <= f64::EPSILON {
            return None;
        }
        let [lo, hi] = self.kept;
        Some(if alignment > 0.0 { [lo, hi] } else { [hi, lo] })
    }
}

fn retained_ends(spans: &[[f64; 2]]) -> [bool; 2] {
    [
        spans.first().is_some_and(|span| span[0] <= 0.0),
        spans.last().is_some_and(|span| span[1] >= 1.0),
    ]
}

/// 一段直段处理之后的样子，复原时照它撤。
enum Outcome {
    Whole,
    Hidden,
    /// 补出来的兄弟段与断口。
    Cut(Vec<Entity>),
    /// 真切过网格的：原来的网格（复原时换回去），与补出来的兄弟段和断口。
    Sliced {
        original: Handle<Mesh>,
        extras: Vec<Entity>,
    },
    Skipped,
}

#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    cut: usize,
    hidden: usize,
    whole: usize,
    skipped: usize,
}

struct PanelMesh {
    handle: Handle<Mesh>,
    /// 网格局部 → 毫米世界：`world_trans × inst.transform`。
    matrix: Mat4,
    /// 这个网格实例在图层里的壳：两档填充与特征边线都挂在它下面。
    shell: Entity,
    /// 背面一档、正面一档两片填充。
    fills: [Entity; 2],
    /// 网格还没加载好，特征边线还没补。
    outline_pending: bool,
}

/// 一块面板网格的轮廓。
pub(super) struct PanelOutline {
    /// 特征边（折角超过阈值的棱、敞口的边）连成的 `LineList`；一条都没有为 `None`。
    pub(super) lines: Option<Mesh>,
    /// 闭合、绕向一致而且有向体积为负：三角形法线朝里，正反两档要对调着画。
    pub(super) inward: bool,
    pub(super) strokes: std::sync::Arc<[super::room_space::Segment]>,
}

/// 焊好之后的一条边。
struct WeldedEdge {
    adjacent: Vec3,
    /// 第一个面的法线。
    normal: Vec3,
    faces: u32,
    /// 有面与第一个面的折角超过阈值。PDMS 网格的绕向不保证一致，按法线夹角的绝对值判，
    /// 翻了面的三角形不会画出假棱。
    crease: bool,
    /// 各面沿这条边走的方向之和（顺 +1、逆 -1）：绕向一致的闭合网格上每条边一正一反。
    turn: i32,
}

impl PanelOutline {
    pub(super) fn of(mesh: &Mesh) -> Option<PanelOutline> {
        let (vertices, indices) = triangles_of(mesh)?;
        let (min, max) = vertices
            .iter()
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(min, max), v| {
                (min.min(*v), max.max(*v))
            });
        let cell = f64::from((max - min).max_element()) * WELD_REL;
        if !cell.is_finite() || cell <= 0.0 {
            return None;
        }
        let mut cells: HashMap<[i64; 3], u32> = HashMap::new();
        let mut points: Vec<Vec3> = Vec::new();
        let welded: Vec<u32> = vertices
            .iter()
            .map(|v| {
                let key = (v.as_dvec3() / cell).round().as_i64vec3().to_array();
                *cells.entry(key).or_insert_with(|| {
                    points.push(*v);
                    points.len() as u32 - 1
                })
            })
            .collect();
        let cos = FEATURE_EDGE_DEG.to_radians().cos();
        let mut edges: HashMap<(u32, u32), WeldedEdge> = HashMap::new();
        let mut volume = 0.0_f64;
        for tri in indices.chunks_exact(3) {
            let corner = |k: usize| welded.get(tri[k] as usize).copied();
            let (Some(a), Some(b), Some(c)) = (corner(0), corner(1), corner(2)) else {
                continue;
            };
            if a == b || b == c || a == c {
                continue;
            }
            let [pa, pb, pc] = [a, b, c].map(|i| points[i as usize]);
            let normal = (pb - pa).cross(pc - pa).normalize_or_zero();
            if normal == Vec3::ZERO {
                continue;
            }
            volume += pa.as_dvec3().dot(pb.as_dvec3().cross(pc.as_dvec3()));
            for (u, w) in [(a, b), (b, c), (c, a)] {
                let turn = if u < w { 1 } else { -1 };
                edges
                    .entry((u.min(w), u.max(w)))
                    .and_modify(|edge| {
                        edge.faces += 1;
                        edge.adjacent = normal;
                        edge.crease |= normal.dot(edge.normal).abs() < cos;
                        edge.turn += turn;
                    })
                    .or_insert(WeldedEdge {
                        normal,
                        adjacent: normal,
                        faces: 1,
                        crease: false,
                        turn,
                    });
            }
        }
        if edges.is_empty() {
            return None;
        }
        let closed = edges.values().all(|edge| edge.faces == 2 && edge.turn == 0);
        let mut feature: Vec<(u32, u32)> = edges
            .iter()
            .filter(|(_, edge)| edge.faces != 2 || edge.crease)
            .map(|(key, _)| *key)
            .collect();
        feature.sort_unstable();
        let lines = (!feature.is_empty()).then(|| {
            let positions: Vec<[f32; 3]> = feature
                .iter()
                .flat_map(|&(u, w)| [u, w])
                .map(|i| points[i as usize].to_array())
                .collect();
            let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
            Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default())
                .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
                .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        });
        let outward = if closed && volume < 0. { -1. } else { 1. };
        let strokes = feature.into_iter().map(|(a,b)| {
            let edge = &edges[&(a,b)];
            super::room_space::Segment {
                a:points[a as usize], b:points[b as usize],
                normals: [edge.normal * outward, edge.adjacent * outward],
            }
        }).collect();
        Some(PanelOutline {
            lines,
            strokes,
            inward: closed && volume < 0.0,
        })
    }
}

enum Solid {
    Loading { done: usize },
    Ready(RoomSolid),
    Unavailable(String),
}

/// 一次房间体的全部状态。
struct Active {
    generation: u64,
    layer: Entity,
    /// 截断目标：候选分支与直管件。直段以所属分支的 refno 渲染、直管件以自己的 refno 渲染，
    /// 所以一张表认两种。
    targets: HashSet<RefU64>,
    branches: HashSet<RefU64>,
    /// 去重后的候选分支数与直管件数，原样回在回执上。
    carriers: usize,
    components: usize,
    truncate: bool,
    panels: Vec<PanelMesh>,
    solid: Solid,
    /// 房间体刚就绪、或开关刚拨开：下一拍把候选直段整批排进来。
    enqueue_all: bool,
    queue: VecDeque<Entity>,
    /// 排过队或处理过的直段，同一段不排两次。
    known: HashSet<Entity>,
    done: HashMap<Entity, Outcome>,
    counts: Counts,
    /// 这间房的成员。直段两端的构件有一头在册，那根分支也算截断目标（[`Active::adopt_branch`]）。
    members: HashSet<RefU64>,
    route_parts: HashSet<RefU64>,
    route_paths: Vec<Vec<RefU64>>,
    tube_ends: HashMap<Entity, CutEnds>,
    stopped_parts: HashSet<Entity>,
    stopped_ids: HashSet<RefU64>,
    line_revision: u64,
    // Key by physical placement. One refno may be placed multiple times.
    part_queue: VecDeque<Entity>,
    part_pending: HashSet<Entity>,
    part_done: HashMap<Entity, PartPlacement>,
    outside_count: usize,
    parts_hidden: HashMap<Entity, Visibility>,
    route: RouteClipStats,
    visibility_dirty: bool,
}

/// An isolation can hide a root, but that is not a user's hide. Preserve the
/// latter per placement even when the room mask changes or a segment is reloaded.
#[derive(Default)]
pub(super) struct RoomIsolation {
    targets: HashSet<RefU64>,
    by_owner: bool,
    visible: HashMap<Entity, bool>,
    dirty: bool,
}

impl RoomIsolation {
    pub(super) fn remember(&mut self, entity: Entity, visibility: Visibility) {
        self.visible
            .entry(entity)
            .or_insert(visibility != Visibility::Hidden);
    }

    pub(super) fn reset(&mut self, targets: HashSet<RefU64>, by_owner: bool) {
        self.targets = targets;
        self.by_owner = by_owner;
        self.dirty = true;
    }

    pub(super) fn original(&self, entity: Entity) -> Option<bool> {
        self.visible.get(&entity).copied()
    }

    pub(super) fn hidden(&self, entity: Entity) -> bool {
        self.original(entity) == Some(false)
    }

    pub(super) fn set_manual(&mut self, entity: Entity, visible: bool) {
        self.visible.insert(entity, visible);
        self.dirty = true;
    }

    fn includes(&self, root: &ModelRoot) -> bool {
        self.targets.contains(&root.refno) || (self.by_owner && self.targets.contains(&root.owner))
    }
}

#[derive(Resource, Default)]
pub(crate) struct RoomClip {
    active: Option<Active>,
    /// 原型网格 → 沿三根轴的棱柱判定。网格文件名是内容哈希，同一个资产的判定不会变。
    prisms: HashMap<AssetId<Mesh>, Prisms>,
}

impl RoomClip {
    pub(super) fn needs_exact_meshes(&self) -> bool {
        self.active.as_ref().is_some_and(|room| room.truncate)
    }
}

/// 路由成员里不是直段的网格子实体（管件、阀门、支架件）：只读它在哪，只改它画不画。
type Parts<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static ModelMesh,
        &'static ChildOf,
        &'static Mesh3d,
        &'static Transform,
        &'static mut Visibility,
    ),
    (Without<TubeBody>, Without<TubeExtra>),
>;

/// 模型根的变换（`world_trans`，毫米、PDMS 世界系）：路由成员的网格靠它换算到世界系。
type PartRoots<'w, 's> = Query<
    'w,
    's,
    (&'static Transform, &'static Children),
    (With<ModelRoot>, Without<TubeBody>, Without<ModelMesh>),
>;

/// 直段网格子实体上截断要读写的那几样。
type Tubes<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static TubeBody,
        &'static ModelMesh,
        &'static ModelPickTarget,
        Option<&'static crate::colour_runtime::Input>,
        &'static ChildOf,
        &'static mut Mesh3d,
        &'static mut Transform,
        &'static mut Visibility,
    ),
>;

impl Active {
    fn new(
        generation: u64,
        layer: Entity,
        panels: Vec<PanelMesh>,
        carriers: impl IntoIterator<Item = RefU64>,
        components: impl IntoIterator<Item = RefU64>,
        truncate: bool,
        unavailable: Option<String>,
    ) -> Self {
        let solid = match unavailable {
            Some(reason) => Solid::Unavailable(reason),
            None if panels.is_empty() => Solid::Unavailable("在册面板没有可画的网格".into()),
            None => Solid::Loading { done: 0 },
        };
        let carriers: HashSet<RefU64> = carriers.into_iter().collect();
        let components: HashSet<RefU64> = components.into_iter().collect();
        Self {
            generation,
            layer,
            carriers: carriers.len(),
            components: components.len(),
            targets: carriers.iter().copied().chain(components).collect(),
            branches: carriers,
            truncate,
            panels,
            solid,
            enqueue_all: false,
            queue: VecDeque::new(),
            known: HashSet::new(),
            done: HashMap::new(),
            counts: Counts::default(),
            members: HashSet::new(),
            route_parts: HashSet::new(),
            route_paths: Vec::new(),
            tube_ends: HashMap::new(),
            stopped_parts: HashSet::new(),
            stopped_ids: HashSet::new(),
            line_revision: 0,
            part_queue: VecDeque::new(),
            part_pending: HashSet::new(),
            part_done: HashMap::new(),
            outside_count: 0,
            parts_hidden: HashMap::new(),
            route: RouteClipStats::default(),
            visibility_dirty: true,
        }
    }

    /// 仅相关分支参加空间判断。设备等非路由成员不参与。
    fn with_members(
        mut self,
        members: impl IntoIterator<Item = RefU64>,
        route_members: impl IntoIterator<Item = RefU64>,
    ) -> Self {
        self.members = members.into_iter().collect();
        self.targets.extend(self.members.iter().copied());
        self.route_parts = route_members.into_iter().collect();
        self
    }

    fn is_tube_target(&self, refno: RefU64) -> bool {
        self.targets.contains(&refno) || self.route_parts.contains(&refno)
    }

    /// 直段两端的构件有一头是这间房的成员：这根分支在这间房里有东西，它的直段也是截断目标。
    /// 宿主从类型上没认出来的分支（库里查不到它的类型）靠这一条补上。直段记录不带身份的老供数
    /// 没有这一条。
    fn adopt_branch(&mut self, root: &ModelRoot, segment: &TubeSegmentRoot) -> bool {
        if self.targets.contains(&root.refno) {
            self.branches.insert(root.refno);
            return false;
        }
        let touches_member = [&segment.0.from, &segment.0.to]
            .into_iter()
            .filter_map(|end| end.parse::<RefU64>().ok())
            .any(|end| self.members.contains(&end));
        if touches_member {
            self.branches.insert(root.refno);
            self.targets.insert(root.refno)
        } else {
            false
        }
    }

    /// 生成房间体图层：每块面板一个挂点，每个网格实例一个壳、壳下背面与正面两片填充。特征边线
    /// 等网格加载好再补（[`Active::outline_panels`]）。
    fn spawn(
        commands: &mut Commands,
        assets: &AssetServer,
        materials: &RoomVolumeMaterials,
        batch: RoomVolumeBatch,
    ) -> Self {
        let layer = commands
            .spawn((scene_transform(), Visibility::Visible, RoomVolumeLayer))
            .id();
        let mut panels = Vec::new();
        for record in &batch.panels {
            let panel = commands
                .spawn((record.world_trans, Visibility::Inherited, ChildOf(layer)))
                .id();
            for inst in &record.insts {
                let handle: Handle<Mesh> = assets.load(mesh_source::asset_path(&inst.geo_hash));
                let shell = commands
                    .spawn((inst.transform, Visibility::Inherited, ChildOf(panel)))
                    .id();
                let fills = [&materials.back, &materials.front].map(|material| {
                    commands
                        .spawn((
                            Mesh3d(handle.clone()),
                            MeshMaterial3d(material.clone()),
                            NotShadowCaster,
                            super::room_space::FocusPart(false),
                            NotShadowReceiver,
                            ChildOf(shell),
                        ))
                        .id()
                });
                panels.push(PanelMesh {
                    handle,
                    matrix: record.world_trans.to_matrix() * inst.transform.to_matrix(),
                    shell,
                    fills,
                    outline_pending: true,
                });
            }
        }
        let mut active = Self::new(
            batch.generation,
            layer,
            panels,
            batch.carriers,
            batch.components,
            batch.truncate,
            batch.unavailable,
        )
        .with_members(batch.members, batch.route_members);
        active.route_paths = batch.route_paths;
        active.route.incomplete = batch.routes_incomplete;
        active
    }

    fn status(&self) -> RoomClipStatus {
        let phase = match &self.solid {
            Solid::Loading { done } => RoomClipPhase::Loading {
                done: *done,
                total: self.panels.len(),
            },
            Solid::Unavailable(reason) => RoomClipPhase::Unavailable(reason.clone()),
            Solid::Ready(_)
                if self.truncate
                    && (self.enqueue_all
                        || !self.queue.is_empty()
                        || !self.part_queue.is_empty()) =>
            {
                RoomClipPhase::Computing {
                    done: self.done.len() + self.part_done.len(),
                    total: self.done.len()
                        + self.part_done.len()
                        + self.queue.len()
                        + self.part_queue.len(),
                }
            }
            Solid::Ready(_) => RoomClipPhase::Ready,
        };
        RoomClipStatus {
            generation: self.generation,
            truncate: self.truncate,
            phase,
            cut: self.counts.cut,
            hidden: self.counts.hidden,
            whole: self.counts.whole,
            skipped: self.counts.skipped,
            carriers: self.carriers,
            components: self.components,
            found: self.known.len(),
            parts_hidden: self.outside_count,
            route: if self.truncate {
                self.route
            } else {
                RouteClipStats::default()
            },
        }
    }

    /// 网格加载好的面板补上特征边线。三角形法线朝里的（或变换带镜像的）把两片填充的材质对调，
    /// 正面那一档始终是朝向相机的那一侧。加载失败的不再等。
    fn outline_panels(
        &mut self,
        commands: &mut Commands,
        assets: &AssetServer,
        meshes: &mut Assets<Mesh>,
        materials: &RoomVolumeMaterials,
    ) {
        for panel in self.panels.iter_mut().filter(|panel| panel.outline_pending) {
            let outline = match meshes.get(&panel.handle) {
                Some(mesh) => PanelOutline::of(mesh),
                None if matches!(
                    assets.get_load_state(&panel.handle),
                    Some(LoadState::Loading | LoadState::NotLoaded)
                ) =>
                {
                    continue;
                }
                None => None,
            };
            panel.outline_pending = false;
            let Some(outline) = outline else {
                continue;
            };
            if outline.inward != (panel.matrix.determinant() < 0.0) {
                let [back, front] = panel.fills;
                commands
                    .entity(back)
                    .insert(MeshMaterial3d(materials.front.clone()));
                commands
                    .entity(front)
                    .insert(MeshMaterial3d(materials.back.clone()));
            }
            if let Some(lines) = outline.lines {
                let simple = meshes.add(lines);
                commands.spawn((
                    super::room_space::Stroke::new(outline.strokes, simple.clone(), true),
                    Mesh3d(simple),
                    MeshMaterial3d(materials.edges.clone()),
                    NotShadowCaster,
                    super::room_space::FocusPart(true),
                    NotShadowReceiver,
                    ChildOf(panel.shell),
                ));
            }
        }
    }

    /// 面板网格全部有了结论就建房间体。缺一块就不截：宁可不截，也不按半个房间截。
    fn settle_solid(&mut self, assets: &AssetServer, meshes: &Assets<Mesh>) {
        if !matches!(self.solid, Solid::Loading { .. }) {
            return;
        }
        let mut done = 0;
        let mut failed = 0;
        for panel in &self.panels {
            if meshes.contains(&panel.handle) {
                done += 1;
            } else if !matches!(
                assets.get_load_state(&panel.handle),
                Some(LoadState::Loading | LoadState::NotLoaded)
            ) {
                done += 1;
                failed += 1;
            }
        }
        if done < self.panels.len() {
            self.solid = Solid::Loading { done };
            return;
        }
        if failed > 0 {
            self.solid = Solid::Unavailable(format!("房间体缺 {failed} 块面板网格"));
            return;
        }
        self.solid = match build_solid(&self.panels, meshes) {
            Some(solid) => {
                self.enqueue_all = self.truncate;
                Solid::Ready(solid)
            }
            None => Solid::Unavailable("在册面板的网格里没有可用的三角形".into()),
        };
    }

    /// 把处理过的直段整批复原：变换还原、隐藏撤销、补出来的实体撤掉。排着队的一并作废。
    fn restore_all(&mut self, commands: &mut Commands, tubes: &mut Tubes, parts: &mut Parts) {
        for (entity, previous) in self.parts_hidden.drain() {
            if let Ok((.., mut visibility)) = parts.get_mut(entity) {
                *visibility = previous;
            }
        }
        self.part_queue.clear();
        self.part_pending.clear();
        self.part_done.clear();
        self.tube_ends.clear();
        self.stopped_parts.clear();
        self.stopped_ids.clear();
        self.line_revision = self.line_revision.wrapping_add(1);
        self.outside_count = 0;
        self.route = RouteClipStats {
            incomplete: self.route.incomplete,
            ..Default::default()
        };
        self.visibility_dirty = true;
        for (entity, outcome) in self.done.drain() {
            match outcome {
                Outcome::Hidden => {
                    if let Ok((.., mut visibility)) = tubes.get_mut(entity) {
                        *visibility = Visibility::Inherited;
                    }
                }
                Outcome::Cut(extras) => {
                    if let Ok((_, body, _, _, _, _, mut mesh, mut transform, _)) =
                        tubes.get_mut(entity)
                    {
                        *transform = body.base;
                        if let Some(line) = &body.invalid_line {
                            mesh.0 = line.clone();
                        }
                    }
                    for extra in extras {
                        if let Ok(mut extra) = commands.get_entity(extra) {
                            extra.despawn();
                        }
                    }
                }
                Outcome::Sliced { original, extras } => {
                    if let Ok((.., mut mesh, _, _)) = tubes.get_mut(entity) {
                        mesh.0 = original;
                    }
                    for extra in extras {
                        if let Ok(mut extra) = commands.get_entity(extra) {
                            extra.despawn();
                        }
                    }
                }
                Outcome::Whole | Outcome::Skipped => {}
            }
        }
        self.queue.clear();
        self.known.clear();
        self.counts = Counts::default();
    }

    fn teardown(&mut self, commands: &mut Commands, tubes: &mut Tubes, parts: &mut Parts) {
        self.restore_all(commands, tubes, parts);
        if let Ok(mut layer) = commands.get_entity(self.layer) {
            layer.despawn();
        }
    }

    /// 截断目标名下直段两端的构件也算路由成员：数据层没给、或给不全路由成员时，至少挨着直段的管件
    /// 能按位置定去留。端点本身是分支头尾时，不把分支根当普通管件。
    fn enrol_tube_ends(&mut self, root: &ModelRoot, segment: &TubeSegmentRoot) -> bool {
        if !self.targets.contains(&root.refno) {
            return false;
        }
        let mut added = false;
        for end in [&segment.0.from, &segment.0.to] {
            if let Ok(end) = end.parse::<RefU64>()
                && end != root.refno
            {
                added |= self.route_parts.insert(end);
            }
        }
        added
    }

    fn queue_part(&mut self, root: Entity, refno: RefU64, changed: bool) {
        if self.route_parts.contains(&refno)
            && (changed || !self.part_done.contains_key(&root))
            && self.part_pending.insert(root)
        {
            self.visibility_dirty |= self.part_done.remove(&root).is_some();
            self.part_queue.push_back(root);
        }
    }

    /// 一次判一个模型根，所有可用子网格合并后再决定，不能只隐藏手轮或法兰。
    fn process_parts(
        &mut self,
        parts: &mut Parts,
        roots: &PartRoots,
        meshes: &Assets<Mesh>,
        assets: &AssetServer,
    ) {
        let Solid::Ready(solid) = &self.solid else {
            return;
        };
        let budget = TUBES_PER_FRAME.min(self.part_queue.len());
        for _ in 0..budget {
            let Some(parent) = self.part_queue.pop_front() else {
                break;
            };
            let Ok((root, children)) = roots.get(parent) else {
                self.part_pending.remove(&parent);
                continue;
            };
            let mut result: Option<PartPlacement> = None;
            let mut loading = false;
            for child in children.iter() {
                let Ok((_, _, _, mesh, base, _)) = parts.get(child) else {
                    continue;
                };
                let placement = match meshes.get(&mesh.0) {
                    Some(loaded) => fitting_placement(root, base, loaded, solid),
                    None if matches!(
                        assets.get_load_state(&mesh.0),
                        Some(LoadState::Loading | LoadState::NotLoaded)
                    ) =>
                    {
                        loading = true;
                        break;
                    }
                    None => PartPlacement::Unknown,
                };
                result = Some(result.map_or(placement, |p| p.combine(placement)));
                if result == Some(PartPlacement::Crossing) {
                    break;
                }
            }
            if loading {
                self.part_queue.push_back(parent);
                continue;
            }
            self.part_pending.remove(&parent);
            let Some(result) = result else { continue };
            self.part_done.insert(parent, result);
            self.visibility_dirty = true;
            for child in children.iter() {
                let Ok((.., mut visibility)) = parts.get_mut(child) else {
                    continue;
                };
                if result == PartPlacement::Outside {
                    self.parts_hidden.entry(child).or_insert(*visibility);
                    *visibility = Visibility::Hidden;
                } else if let Some(previous) = self.parts_hidden.remove(&child) {
                    *visibility = previous;
                }
            }
        }
    }

    /// 截这一拍配额内的直段。网格还没加载完的留到下一拍。
    fn process(
        &mut self,
        commands: &mut Commands,
        tubes: &mut Tubes,
        meshes: &mut Assets<Mesh>,
        assets: &AssetServer,
        prisms: &mut HashMap<AssetId<Mesh>, Prisms>,
        section: &Handle<StandardMaterial>,
    ) {
        let Solid::Ready(solid) = &self.solid else {
            return;
        };
        let budget = TUBES_PER_FRAME.min(self.queue.len());
        let mut waiting = Vec::new();
        for _ in 0..budget {
            let Some(entity) = self.queue.pop_front() else {
                break;
            };
            let Ok((_, body, model, pick, colour_input, child_of, mut mesh, mut transform, mut visibility)) =
                tubes.get_mut(entity)
            else {
                // 这段直段已经随模型卸掉了。
                self.known.remove(&entity);
                continue;
            };
            let prism = match &body.invalid_line {
                Some(_) => Some(Prism::UNIT_LINE),
                None => match prism_of(&mesh.0, meshes, assets, prisms) {
                    PrismLookup::Pending => {
                        waiting.push(entity);
                        continue;
                    }
                    PrismLookup::Found(found) => found
                        .pick(body.kind)
                        .or_else(|| found.pick_by_room(body, solid)),
                },
            };
            let Some(prism) = prism else {
                let outcome = match uncut_of(body, meshes.get(&mesh.0), solid) {
                    Uncut::Whole => {
                        self.counts.whole += 1;
                        Outcome::Whole
                    }
                    Uncut::Hidden => {
                        *visibility = Visibility::Hidden;
                        self.counts.hidden += 1;
                        Outcome::Hidden
                    }
                    // 不是棱柱、又跨着墙：能说出管轴的真切网格，说不出的才原样画、计进「未能截断」。
                    Uncut::Crossing => match run_of(body, meshes.get(&mesh.0), solid) {
                        Some((run, Plan::Cut(pieces))) => {
                            let ends = CutEnds {
                                axis: axis_of(body, run),
                                kept: retained_ends(&pieces),
                            };
                            let target = CutTarget {
                                body,
                                model,
                                pick,
                                colour_input,
                                parent: child_of.parent(),
                                mesh: &mut mesh,
                                transform: &mut transform,
                            };
                            match slice(commands, meshes, section, target, run, &pieces) {
                                Some((original, extras)) => {
                                    self.tube_ends.insert(entity, ends);
                                    self.counts.cut += 1;
                                    Outcome::Sliced { original, extras }
                                }
                                None => {
                                    self.counts.skipped += 1;
                                    Outcome::Skipped
                                }
                            }
                        }
                        Some((_, Plan::Hidden)) => {
                            *visibility = Visibility::Hidden;
                            self.counts.hidden += 1;
                            Outcome::Hidden
                        }
                        Some((_, Plan::Whole)) => {
                            self.counts.whole += 1;
                            Outcome::Whole
                        }
                        None => {
                            self.counts.skipped += 1;
                            Outcome::Skipped
                        }
                    },
                };
                self.done.insert(entity, outcome);
                continue;
            };
            let (a, b) = axis_of(body, prism);
            let length_mm = a.distance(b) as f32;
            let outcome = match plan_of(solid.inside_intervals(a, b)) {
                Plan::Whole => {
                    self.counts.whole += 1;
                    Outcome::Whole
                }
                Plan::Hidden => {
                    *visibility = Visibility::Hidden;
                    self.counts.hidden += 1;
                    Outcome::Hidden
                }
                Plan::Cut(pieces) => {
                    self.tube_ends.insert(
                        entity,
                        CutEnds {
                            axis: (a, b),
                            kept: retained_ends(&pieces),
                        },
                    );
                    let extras = cut(
                        commands,
                        meshes,
                        section,
                        CutTarget {
                            body,
                            model,
                            pick,
                            colour_input,
                            parent: child_of.parent(),
                            mesh: &mut mesh,
                            transform: &mut transform,
                        },
                        prism,
                        &pieces,
                        length_mm,
                    );
                    self.counts.cut += 1;
                    Outcome::Cut(extras)
                }
            };
            self.done.insert(entity, outcome);
        }
        self.queue.extend(waiting);
    }
}

enum PrismLookup {
    /// 网格还在加载。
    Pending,
    /// 有结论了；网格没加载成时三根轴都不算。
    Found(Prisms),
}

fn prism_of(
    handle: &Handle<Mesh>,
    meshes: &Assets<Mesh>,
    assets: &AssetServer,
    cache: &mut HashMap<AssetId<Mesh>, Prisms>,
) -> PrismLookup {
    if let Some(found) = cache.get(&handle.id()) {
        return PrismLookup::Found(*found);
    }
    match meshes.get(handle) {
        Some(mesh) => {
            let prisms = Prisms::of(mesh);
            cache.insert(handle.id(), prisms);
            PrismLookup::Found(prisms)
        }
        None => match assets.get_load_state(handle) {
            Some(LoadState::Loading | LoadState::NotLoaded) => PrismLookup::Pending,
            _ => PrismLookup::Found(Prisms::default()),
        },
    }
}

/// 判不出管轴、截不了的一段落在房间体哪一侧。
enum Uncut {
    Whole,
    Hidden,
    /// 跨着房间体的边界；网格没加载成、判不了的也算这一类。
    Crossing,
}

fn fitting_placement(
    root: &Transform,
    base: &Transform,
    mesh: &Mesh,
    solid: &RoomSolid,
) -> PartPlacement {
    if !root.is_finite()
        || !base.is_finite()
        || root.scale.cmpeq(Vec3::ZERO).any()
        || base.scale.cmpeq(Vec3::ZERO).any()
    {
        return PartPlacement::Unknown;
    }
    let Some((positions, indices)) = triangles_of(mesh) else {
        return PartPlacement::Unknown;
    };
    let points: Vec<_> = positions
        .into_iter()
        .map(|p| root.transform_point(base.transform_point(p)).as_dvec3())
        .collect();
    solid.part_placement(&points, &indices)
}

/// 8 个包围盒角点和轴线都在房间体内才算整段在内，直管件认不出端面中心时用最长边中线；
/// 角全在外、中线也整段在外，才算在外。中线补的是角看不出的那种：两头都在房外、中间穿过房间的
/// 长件。
fn uncut_of(body: &TubeBody, mesh: Option<&Mesh>, solid: &RoomSolid) -> Uncut {
    let (root, base) = (&body.root, &body.base);
    let bounds = mesh.and_then(|mesh| match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(positions)) => local_bounds(positions),
        _ => None,
    });
    let Some((min, max)) = bounds else {
        return Uncut::Crossing;
    };
    let world = |p: Vec3| root.transform_point(base.transform_point(p)).as_dvec3();
    let inside = (0..8_u32)
        .filter(|&corner| {
            let pick = |axis: usize| {
                if (corner >> axis) & 1 == 0 {
                    min[axis]
                } else {
                    max[axis]
                }
            };
            solid.contains_point(world(Vec3::new(pick(0), pick(1), pick(2))))
        })
        .count();
    let size = max - min;
    let axis = if body.kind == StraightKind::Component
        && let Some(axis) = centred_end_axis(min, max)
    {
        axis
    } else if size.x >= size.y && size.x >= size.z {
        0
    } else if size.y >= size.z {
        1
    } else {
        2
    };
    let centre = (min + max) * 0.5;
    let (mut a, mut b) = (centre, centre);
    a[axis] = min[axis];
    b[axis] = max[axis];
    match (inside, plan_of(solid.inside_intervals(world(a), world(b)))) {
        (8, Plan::Whole) => Uncut::Whole,
        (0, Plan::Hidden) => Uncut::Hidden,
        _ => Uncut::Crossing,
    }
}

/// 不是棱柱的直段 / 直管件沿哪根轴切、轴线被房间体截成什么样（2026-12-08）。管轴与两端从网格的局部包围盒读：
/// 直段的管轴按构造是局部 Z；直管件先认端面中心，再认明显最长的那根，判不出时取中线被房间体
/// 截到的那根，几根都截到取最长的。说不出管轴时为 `None`。
fn run_of(body: &TubeBody, mesh: Option<&Mesh>, solid: &RoomSolid) -> Option<(Prism, Plan)> {
    let mesh = mesh?;
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return None;
    };
    let (min, max) = local_bounds(positions)?;
    let size = max - min;
    let run = |axis: usize| {
        let mut centre = (min + max) * 0.5;
        centre[axis] = 0.0;
        Prism {
            axis,
            a0: min[axis],
            a1: max[axis],
            centre,
        }
    };
    let planned = |axis: usize| {
        let run = run(axis);
        let (a, b) = axis_of(body, run);
        (run, plan_of(solid.inside_intervals(a, b)))
    };
    match body.kind {
        StraightKind::Segment => (size.z > 0.0).then(|| planned(2)),
        StraightKind::Component => {
            if let Some(axis) = centred_end_axis(min, max) {
                return Some(planned(axis));
            }
            let mut order = [0_usize, 1, 2];
            order.sort_by(|a, b| size[*b].total_cmp(&size[*a]));
            let longest = size[order[0]];
            if longest.is_nan() || longest <= 0.0 {
                return None;
            }
            if longest >= COMPONENT_AXIS_RATIO * size[order[1]] {
                return Some(planned(order[0]));
            }
            // 短粗件没有唯一长轴。优先沿被截到的中线切；若所有候选中线
            // 都在房外，仅外壳碰到墙角，不让它成为断面外的整根露头。
            let mut all_outside = true;
            for axis in order {
                if size[axis] <= 0.0 {
                    continue;
                }
                let (run, plan) = planned(axis);
                match plan {
                    Plan::Cut(_) => return Some((run, plan)),
                    Plan::Whole => all_outside = false,
                    Plan::Hidden => {}
                }
            }
            all_outside.then(|| (run(order[0]), Plan::Hidden))
        }
    }
}

/// 一份三角网沿局部某根轴留下 `[lo, hi]` 那一截之后的样子。
struct Slice {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    /// 两头刀口上的截点（`lo` 一侧、`hi` 一侧），断口从它们来。
    cuts: [Vec<Vec3>; 2],
}

impl Slice {
    fn into_mesh(self) -> Mesh {
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
    }
}

/// 真切网格（ADR-0028 2026-12-08 修订）：逐个三角形对 `axis ≥ lo`、`axis ≤ hi` 两个半空间裁剪，法线沿边
/// 线性插值（网格没带法线就用面法线）。不是棱柱的直段只能这么截：改变换会把法兰、横档压扁。一片三角都
/// 没留下时为 `None`。
fn slice_mesh(mesh: &Mesh, axis: usize, lo: f32, hi: f32) -> Option<Slice> {
    let (points, indices) = triangles_of(mesh)?;
    let normals = match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        Some(VertexAttributeValues::Float32x3(normals)) if normals.len() == points.len() => {
            Some(normals)
        }
        _ => None,
    };
    let mut slice = Slice {
        positions: Vec::new(),
        normals: Vec::new(),
        cuts: [Vec::new(), Vec::new()],
    };
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|index| index as usize);
        let (Some(&pa), Some(&pb), Some(&pc)) = (points.get(a), points.get(b), points.get(c))
        else {
            continue;
        };
        let face = (pb - pa).cross(pc - pa).normalize_or_zero();
        let corner = |index: usize, point: Vec3| {
            let normal = normals.map_or(face, |normals| Vec3::from(normals[index]));
            (point, normal)
        };
        let initial = [corner(a, pa), corner(b, pb), corner(c, pc)];
        let clipped_lo;
        let clipped_hi;
        let after_lo: &[(Vec3, Vec3)] = if lo.is_finite() {
            clipped_lo = clip_polygon(&initial, axis, lo, true, &mut slice.cuts[0]);
            &clipped_lo
        } else {
            &initial
        };
        let polygon: &[(Vec3, Vec3)] = if hi.is_finite() {
            clipped_hi = clip_polygon(after_lo, axis, hi, false, &mut slice.cuts[1]);
            &clipped_hi
        } else {
            after_lo
        };
        for k in 1..polygon.len().saturating_sub(1) {
            for (point, normal) in [polygon[0], polygon[k], polygon[k + 1]] {
                slice.positions.push(point.to_array());
                slice.normals.push(normal.normalize_or_zero().to_array());
            }
        }
    }
    (!slice.positions.is_empty()).then_some(slice)
}

/// 一刀（Sutherland–Hodgman）：留下 `axis` 坐标在 `bound` 这一侧的部分，`keep_above` 留不小于它的那一侧。
/// 新生的交点记进 `cuts`。
fn clip_polygon(
    polygon: &[(Vec3, Vec3)],
    axis: usize,
    bound: f32,
    keep_above: bool,
    cuts: &mut Vec<Vec3>,
) -> Vec<(Vec3, Vec3)> {
    let inside = |point: Vec3| {
        if keep_above {
            point[axis] >= bound
        } else {
            point[axis] <= bound
        }
    };
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    for (index, &(point, normal)) in polygon.iter().enumerate() {
        let (next, next_normal) = polygon[(index + 1) % polygon.len()];
        if inside(point) {
            kept.push((point, normal));
        }
        if inside(point) != inside(next) {
            let t = (bound - point[axis]) / (next[axis] - point[axis]);
            let mut crossing = point.lerp(next, t);
            crossing[axis] = bound;
            cuts.push(crossing);
            kept.push((crossing, normal.lerp(next_normal, t)));
        }
    }
    kept
}

/// 刀口上的断口：截点在刀面上的凸包，按扇形三角化，正反两面都给。薄壁风管、带横档的桥架截面是空心的，
/// 断口照样盖满：它说的是「在这里被截断」，不是截面的形状。截点不足三个或共线时没有断口。
fn cap_mesh(points: &[Vec3], axis: usize) -> Option<Mesh> {
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let level = points.first()?[axis];
    let mut flat: Vec<(f32, f32)> = points.iter().map(|point| (point[u], point[v])).collect();
    flat.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    flat.dedup_by(|a, b| (a.0 - b.0).abs() <= 1e-4 && (a.1 - b.1).abs() <= 1e-4);
    if flat.len() < 3 {
        return None;
    }
    let turn = |o: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    };
    // 单调链：先下凸壳再上凸壳，每半条收尾时去掉与下半条重复的那个端点。
    let mut hull: Vec<(f32, f32)> = Vec::with_capacity(flat.len() + 1);
    for upper in [false, true] {
        let start = hull.len();
        let mut extend = |point: (f32, f32)| {
            while hull.len() >= start + 2
                && turn(hull[hull.len() - 2], hull[hull.len() - 1], point) <= 0.0
            {
                hull.pop();
            }
            hull.push(point);
        };
        if upper {
            flat.iter().rev().copied().for_each(&mut extend);
        } else {
            flat.iter().copied().for_each(&mut extend);
        }
        hull.pop();
    }
    if hull.len() < 3 {
        return None;
    }
    let lift = |(a, b): (f32, f32)| {
        let mut point = Vec3::ZERO;
        point[axis] = level;
        point[u] = a;
        point[v] = b;
        point.to_array()
    };
    let mut facing = Vec3::ZERO;
    facing[axis] = 1.0;
    let mut positions = Vec::with_capacity((hull.len() - 2) * 6);
    let mut normals = Vec::with_capacity(positions.capacity());
    for k in 1..hull.len() - 1 {
        for (corners, normal) in [([0, k, k + 1], facing), ([0, k + 1, k], -facing)] {
            for corner in corners {
                positions.push(lift(hull[corner]));
                normals.push(normal.to_array());
            }
        }
    }
    Some(
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals),
    )
}

/// 真切一件不是棱柱的直段 / 直管件：第一截换掉子实体自己的网格，其余每截补一个兄弟实体，每个落在管端之间的
/// 刀口盖一片断口。变换不动。交回原来的网格（复原时换回去）与补出来的实体；网格读不出来、或哪一截切不出
/// 东西时为 `None`，什么都不动。
fn slice(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    section: &Handle<StandardMaterial>,
    target: CutTarget<'_>,
    run: Prism,
    pieces: &[[f64; 2]],
) -> Option<(Handle<Mesh>, Vec<Entity>)> {
    let CutTarget {
        body,
        model,
        pick,
        colour_input,
        parent,
        mesh,
        transform: _,
    } = target;
    let original = mesh.0.clone();
    let source = meshes.get(&original)?;
    let mut built = Vec::with_capacity(pieces.len());
    for &[t0, t1] in pieces {
        let lo = if t0 <= 0.0 {
            f32::NEG_INFINITY
        } else {
            run.a0 + t0 as f32 * run.length()
        };
        let hi = if t1 >= 1.0 {
            f32::INFINITY
        } else {
            run.a0 + t1 as f32 * run.length()
        };
        let piece = slice_mesh(source, run.axis, lo, hi)?;
        let caps: Vec<Mesh> = [(t0, 0), (t1, 1)]
            .into_iter()
            .filter(|(t, _)| *t > 0.0 && *t < 1.0)
            .filter_map(|(_, side)| cap_mesh(&piece.cuts[side], run.axis))
            .collect();
        built.push((piece.into_mesh(), caps));
    }
    let mut extras = Vec::new();
    for (index, (piece, caps)) in built.into_iter().enumerate() {
        let piece = meshes.add(piece);
        if index == 0 {
            mesh.0 = piece;
        } else {
            let mut sibling = commands.spawn((
                Mesh3d(piece),
                body.base,
                model.clone(),
                pick.clone(),
                TubeExtra,
                ChildOf(parent),
            ));
            if let Some(input)=colour_input {sibling.insert(input.clone());}
            extras.push(sibling.id());
        }
        for cap in caps {
            let cap = commands.spawn((
                Mesh3d(meshes.add(cap)),
                MeshMaterial3d(section.clone()),
                body.base,
                pick.clone(),
                TubeExtra,
                NotShadowCaster,
                ChildOf(parent),
            ));
            extras.push(cap.id());
        }
    }
    Some((original, extras))
}

/// 一段要截的直段：子实体上截断要读写的那几样。
struct CutTarget<'a> {
    body: &'a TubeBody,
    model: &'a ModelMesh,
    pick: &'a ModelPickTarget,
    colour_input: Option<&'a crate::colour_runtime::Input>,
    parent: Entity,
    mesh: &'a mut Mesh3d,
    transform: &'a mut Transform,
}

/// 截一段：第一截改写子实体本身，其余每截补一个兄弟实体，每个截点（落在管端之间的）盖一片断口。
/// 交回补出来的实体。兄弟段只带 `ModelMesh` 出生、不抄材质：材质由同帧的 `apply_materials`
/// 按当前 E3D 配色补上。
fn cut(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    section: &Handle<StandardMaterial>,
    target: CutTarget<'_>,
    prism: Prism,
    pieces: &[[f64; 2]],
    length_mm: f32,
) -> Vec<Entity> {
    let CutTarget {
        body,
        model,
        pick,
        colour_input,
        parent,
        mesh,
        transform,
    } = target;
    let prototype = mesh.0.clone();
    let mut extras = Vec::new();
    for (index, &[t0, t1]) in pieces.iter().enumerate() {
        let piece = piece_transform(&body.base, prism, t0, t1);
        // 无效直段换一份截后长度的虚线；只压短原型的话，100 / 80 mm 的节距跟着变密。
        let piece_mesh = body.invalid_line.as_ref().map(|_| {
            meshes.add(invalid_tubi_fallback_line_mesh(
                length_mm * (t1 - t0) as f32,
            ))
        });
        if index == 0 {
            *transform = piece;
            if let Some(line) = piece_mesh {
                mesh.0 = line;
            }
        } else {
            let mut sibling = commands.spawn((
                Mesh3d(piece_mesh.unwrap_or_else(|| prototype.clone())),
                piece,
                model.clone(),
                pick.clone(),
                TubeExtra,
                ChildOf(parent),
            ));
            if body.invalid_line.is_some() {
                sibling.insert((NotShadowCaster, NotShadowReceiver));
            }
            if let Some(input)=colour_input {sibling.insert(input.clone());}
            extras.push(sibling.id());
        }
        // 断口只给实体管：虚线表示「画不出实体管」，没有截面可言。
        if body.invalid_line.is_none() {
            for t in [t0, t1] {
                if t > 0.0 && t < 1.0 {
                    let cap = commands.spawn((
                        Mesh3d(prototype.clone()),
                        MeshMaterial3d(section.clone()),
                        cap_transform(&body.base, prism, t, length_mm),
                        pick.clone(),
                        TubeExtra,
                        NotShadowCaster,
                        ChildOf(parent),
                    ));
                    extras.push(cap.id());
                }
            }
        }
    }
    extras
}

pub(crate) fn triangles_of(mesh: &Mesh) -> Option<(Vec<Vec3>, Vec<u32>)> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return None;
    };
    let vertices: Vec<Vec3> = positions.iter().map(|p| Vec3::from_array(*p)).collect();
    let indices = match mesh.indices() {
        Some(indices) => indices.iter().map(|index| index as u32).collect(),
        None => (0..vertices.len() as u32).collect(),
    };
    Some((vertices, indices))
}

/// 面板网格 → 房间体。一块面板的网格建不出三角网（全是退化三角）就跳过，与 gen-model 归属计算
/// 跳过它是同一个口径；一块都建不出来为 `None`。
fn build_solid(panels: &[PanelMesh], meshes: &Assets<Mesh>) -> Option<RoomSolid> {
    RoomSolid::new(panels.iter().filter_map(|panel| {
        let mesh = meshes.get(&panel.handle)?;
        let (vertices, indices) = triangles_of(mesh)?;
        panel_tri_mesh(&vertices, &indices, panel.matrix)
    }))
}

/// 执行宿主交来的房间体指令（挂上 / 拨开关 / 撤掉）。
pub(crate) fn apply_room_clip_ops(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    mut clip: ResMut<RoomClip>,
    assets: Res<AssetServer>,
    materials: Res<RoomVolumeMaterials>,
    mut tubes: Tubes,
    mut parts: Parts,
) {
    if view.room_clip_ops.is_empty() {
        return;
    }
    let ops: Vec<RoomClipOp> = view.room_clip_ops.drain(..).collect();
    for op in ops {
        match op {
            RoomClipOp::Set(batch) => {
                if let Some(mut old) = clip.active.take() {
                    old.teardown(&mut commands, &mut tubes, &mut parts);
                }
                clip.active = Some(Active::spawn(&mut commands, &assets, &materials, batch));
            }
            RoomClipOp::Truncate(on) => {
                if let Some(active) = clip.active.as_mut()
                    && active.truncate != on
                {
                    active.restore_all(&mut commands, &mut tubes, &mut parts);
                    active.truncate = on;
                    active.enqueue_all = on && matches!(active.solid, Solid::Ready(_));
                }
            }
            RoomClipOp::Clear => {
                if let Some(mut old) = clip.active.take() {
                    old.teardown(&mut commands, &mut tubes, &mut parts);
                }
            }
        }
    }
    view.room_clip_status = clip.active.as_ref().map(Active::status);
}

/// 每帧推进：面板网格到了就补特征边线，齐了就建房间体，把候选直段排进来，截这一拍的配额，
/// 发回执。
#[allow(clippy::too_many_arguments)]
pub(crate) fn advance_room_clip(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    mut clip: ResMut<RoomClip>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    section: Res<SectionMaterial>,
    materials: Res<RoomVolumeMaterials>,
    added: Query<Entity, Added<TubeBody>>,
    mut tubes: Tubes,
    added_parts: Query<
        Entity,
        (
            With<ModelMesh>,
            Without<TubeBody>,
            Without<TubeExtra>,
            Or<(
                Added<ModelMesh>,
                Changed<Mesh3d>,
                Changed<ChildOf>,
                Changed<Transform>,
            )>,
        ),
    >,
    mut parts: Parts,
    part_roots: PartRoots,
    segments: Query<(&ModelRoot, &TubeSegmentRoot)>,
    added_segments: Query<(&ModelRoot, &TubeSegmentRoot), Added<TubeSegmentRoot>>,
) {
    let RoomClip { active, prisms } = &mut *clip;
    let Some(active) = active.as_mut() else {
        return;
    };
    active.outline_panels(&mut commands, &assets, &mut meshes, &materials);
    active.settle_solid(&assets, &meshes);
    if active.truncate && matches!(active.solid, Solid::Ready(_)) {
        if std::mem::take(&mut active.enqueue_all) {
            for (root, segment) in &segments {
                active.adopt_branch(root, segment);
            }
            for (root, segment) in &segments {
                active.enrol_tube_ends(root, segment);
            }
            for (entity, _, model, ..) in &tubes {
                if active.is_tube_target(model.refno) && active.known.insert(entity) {
                    active.queue.push_back(entity);
                }
            }
            for (_, model, child_of, ..) in &parts {
                active.queue_part(child_of.parent(), model.refno, false);
            }
        } else {
            // 重画 / 取回工作之后新装进来的直段与管件：先收编分支再登端点，新收编的分支还要补扫
            // 更早帧已在场景里的直段与管件。
            let mut targets_grew = false;
            for (root, segment) in &added_segments {
                targets_grew |= active.adopt_branch(root, segment);
            }
            let mut parts_grew = false;
            for (root, segment) in &added_segments {
                parts_grew |= active.enrol_tube_ends(root, segment);
            }
            if targets_grew {
                for (root, segment) in &segments {
                    parts_grew |= active.enrol_tube_ends(root, segment);
                }
            }
            if targets_grew || parts_grew {
                for (entity, _, model, ..) in &tubes {
                    if active.is_tube_target(model.refno) && active.known.insert(entity) {
                        active.queue.push_back(entity);
                    }
                }
            } else {
                for entity in &added {
                    if let Ok((_, _, model, ..)) = tubes.get(entity)
                        && active.is_tube_target(model.refno)
                        && active.known.insert(entity)
                    {
                        active.queue.push_back(entity);
                    }
                }
            }
            if parts_grew {
                for (_, model, child_of, ..) in &parts {
                    active.queue_part(child_of.parent(), model.refno, false);
                }
            }
            for entity in &added_parts {
                if let Ok((_, model, child_of, ..)) = parts.get(entity) {
                    active.queue_part(child_of.parent(), model.refno, true);
                }
            }
        }
        let processed = active.done.len();
        active.process(
            &mut commands,
            &mut tubes,
            &mut meshes,
            &assets,
            prisms,
            &section.0,
        );
        active.visibility_dirty |= active.done.len() != processed;
        active.process_parts(&mut parts, &part_roots, &meshes, &assets);
    }
    view.room_clip_status = Some(active.status());
}

/// PML1 includes a generation root per group. Leave grids, terrain and all
/// unproven roots untouched. Restore the original asset, not reconstructed lines.
pub(super) fn sync_room_lines(
    clip: Res<RoomClip>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut layers: Query<(
        &super::model_lines::ModelLinesLayer,
        &mut super::model_lines::LineSources,
        &mut Mesh3d,
    )>,
) {
    use plant_ui::LineKind;
    let active = clip.active.as_ref().filter(|a| a.truncate);
    let ready = active.and_then(|a| match &a.solid {
        Solid::Ready(solid) => Some((a, solid)),
        _ => None,
    });
    for (layer, mut sources, mut mesh) in &mut layers {
        if matches!(layer.kind, LineKind::Grid | LineKind::Terrain) {
            continue;
        }
        let Some((a, solid)) = ready else {
            if sources.clipped.is_some() {
                sources.clipped = None;
                if mesh.0 != sources.original {
                    mesh.0 = sources.original.clone();
                }
            }
            continue;
        };
        let key = (
            a.generation,
            a.branches.len() + a.route_parts.len(),
            a.line_revision,
        );
        if sources.clipped == Some(key) {
            continue;
        }
        let target = |id: &RefU64| a.branches.contains(id) || a.route_parts.contains(id);
        if !sources.ranges.iter().any(|(id, _)| target(id)) {
            if mesh.0 != sources.original {
                mesh.0 = sources.original.clone();
            }
            sources.clipped = Some(key);
            continue;
        }
        let Some(VertexAttributeValues::Float32x3(vertices)) = meshes
            .get(&sources.original)
            .and_then(|m| m.attribute(Mesh::ATTRIBUTE_POSITION))
        else {
            continue;
        };
        let mut points = Vec::new();
        for (root, range) in &sources.ranges {
            let Some(group) = vertices.get(range.clone()) else {
                continue;
            };
            if a.stopped_ids.contains(root) {
                continue;
            }
            if !target(root) {
                points.extend_from_slice(group.as_flattened());
                continue;
            }
            for pair in group.chunks_exact(2) {
                let from = Vec3::from_array(pair[0]).as_dvec3();
                let to = Vec3::from_array(pair[1]).as_dvec3();
                for [t0, t1] in solid.inside_intervals(from, to) {
                    for t in [t0, t1] {
                        points.extend(from.lerp(to, t).as_vec3().to_array());
                    }
                }
            }
        }
        // No vertices left: an empty line list is not a visibility override.
        let clipped = super::model_lines::build_model_lines_mesh(&points).unwrap_or_else(|| {
            Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default())
                .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, Vec::<[f32; 3]>::new())
                .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, Vec::<[f32; 3]>::new())
        });
        mesh.0 = meshes.add(clipped);
        sources.clipped = Some(key);
    }
}

/// Reconcile isolation *after* geometry decisions, without adding route descendants to
/// the base isolation or expanding their owners. A failed room never reveals them.
pub(super) fn sync_room_roots(
    mut view: ResMut<View3d>,
    mut clip: ResMut<RoomClip>,
    mut roots: Query<(Entity, &ModelRoot, &mut Visibility, Option<&Children>)>,
    segments: Query<&TubeSegmentRoot>,
    placements: Query<(&ModelRoot, &Transform)>,
    mut part_visibility: Query<
        &mut Visibility,
        (
            With<ModelMesh>,
            Without<ModelRoot>,
            Without<TubeBody>,
            Without<TubeExtra>,
        ),
    >,
    added: Query<Entity, Added<ModelRoot>>,
    mut removed: RemovedComponents<ModelRoot>,
    mut removed_meshes: RemovedComponents<ModelMesh>,
) {
    let mut dirty = false;
    for e in removed.read() {
        if let Some(filter) = &mut view.room_isolation {
            filter.visible.remove(&e);
        }
        if let Some(active) = &mut clip.active {
            dirty |= active.part_done.remove(&e).is_some();
            active.stopped_parts.remove(&e);
        }
    }
    for e in removed_meshes.read() {
        if let Some(active) = &mut clip.active {
            active.parts_hidden.remove(&e);
            active.tube_ends.remove(&e);
            if active.known.remove(&e) {
                if let Some(outcome) = active.done.remove(&e) {
                    match outcome {
                        Outcome::Whole => active.counts.whole -= 1,
                        Outcome::Hidden => active.counts.hidden -= 1,
                        Outcome::Cut(_) | Outcome::Sliced { .. } => active.counts.cut -= 1,
                        Outcome::Skipped => active.counts.skipped -= 1,
                    }
                }
                dirty = true;
            }
        }
    }
    if let Some(active) = &mut clip.active {
        dirty |= std::mem::take(&mut active.visibility_dirty);
    }
    dirty |= view
        .room_isolation
        .as_mut()
        .is_some_and(|f| std::mem::take(&mut f.dirty));
    if !dirty && (view.room_isolation.is_none() || added.is_empty()) {
        return;
    }
    let active = clip
        .active
        .as_mut()
        .filter(|a| a.truncate && matches!(a.solid, Solid::Ready(_)));
    let mut shown = Vec::new();
    let mut hidden = Vec::new();
    // A straight's visible interval, not the order of visible meshes, determines
    // which adjacent fitting can be the last fitting on either side of a wall.
    let mut active = active;
    if let Some(a) = active.as_deref_mut() {
        let mut cuts = terminals::BranchCuts::default();
        let mut anchors = HashMap::new();
        for &entity in a.part_done.keys() {
            let Ok((model, transform)) = placements.get(entity) else {
                continue;
            };
            let point = transform.translation.as_dvec3();
            // 同一参考号有不同放置时，不拿任意一个副本推断端点。
            anchors
                .entry(model.refno)
                .and_modify(|p| {
                    if *p != Some(point) {
                        *p = None;
                    }
                })
                .or_insert(point.is_finite().then_some(point));
        }
        for (root, model, _, children) in &roots {
            if let Some(&placement) = a.part_done.get(&root) {
                cuts.part(model.refno, placement);
            }
            let Some(children) = children else { continue };
            let segment = segments.get(root).ok();
            for child in children.iter() {
                let ends = match a.done.get(&child) {
                    Some(Outcome::Hidden) => [false; 2],
                    Some(Outcome::Whole) => [true; 2],
                    Some(Outcome::Cut(_) | Outcome::Sliced { .. }) => {
                        let Some(&ends) = a.tube_ends.get(&child) else {
                            continue;
                        };
                        ends.kept
                    }
                    _ => continue,
                };
                if let Some(segment) = segment {
                    if let (Ok(from), Ok(to)) = (segment.0.from.parse(), segment.0.to.parse()) {
                        let anchor = |id| {
                            if id == model.refno {
                                return None;
                            }
                            anchors.get(&id).copied().flatten()
                        };
                        let ends = match a.tube_ends.get(&child) {
                            Some(cut) => {
                                let Some(ordered) = cut.in_route_order(anchor(from), anchor(to)) else {
                                    continue;
                                };
                                ordered
                            }
                            None => ends,
                        };
                        cuts.link(model.refno, from, to, ends);
                    }
                } else if a.route_parts.contains(&model.refno) && !a.branches.contains(&model.refno)
                {
                    if ends[0] != ends[1] {
                        cuts.cut_component(model.refno, a.tube_ends[&child]);
                    } else {
                        cuts.part(
                            model.refno,
                            if ends[0] { PartPlacement::Inside } else { PartPlacement::Outside },
                        );
                    }
                }
            }
        }
        cuts.orient_components(&a.route_paths, &anchors);
        let stopped = cuts.stopped(&a.route_paths);
        if stopped != a.stopped_ids {
            a.stopped_ids = stopped;
            a.line_revision = a.line_revision.wrapping_add(1);
        }
        for (root, model, _, children) in &roots {
            let Some(&placement) = a.part_done.get(&root) else {
                continue;
            };
            let stop = placement == PartPlacement::Crossing && a.stopped_ids.contains(&model.refno);
            let was_stopped = a.stopped_parts.remove(&root);
            if stop {
                a.stopped_parts.insert(root);
            }
            if !stop && !was_stopped {
                continue;
            }
            for child in children.into_iter().flat_map(|children| children.iter()) {
                let Ok(mut vis) = part_visibility.get_mut(child) else {
                    continue;
                };
                if stop {
                    a.parts_hidden.entry(child).or_insert(*vis);
                    *vis = Visibility::Hidden;
                } else if placement != PartPlacement::Outside {
                    if let Some(saved) = a.parts_hidden.remove(&child) {
                        *vis = saved;
                    }
                }
            }
        }
    }
    let mut revealed = 0;
    if let Some(filter) = view.room_isolation.as_mut() {
        for (e, model, mut visibility, children) in &mut roots {
            filter.remember(e, *visibility);
            let base = filter.includes(model);
            let supplement = !base
                && active
                    .as_ref()
                    .is_none_or(|a| !a.stopped_parts.contains(&e))
                && !filter.hidden(e)
                && active.as_ref().is_some_and(|a| {
                    matches!(
                        a.part_done.get(&e),
                        Some(PartPlacement::Inside | PartPlacement::Crossing)
                    ) || (a.is_tube_target(model.refno)
                        && children.is_some_and(|children| {
                            children.iter().any(|c| {
                                matches!(
                                    a.done.get(&c),
                                    Some(Outcome::Whole | Outcome::Cut(_) | Outcome::Sliced { .. })
                                )
                            })
                        }))
                });
            if supplement
                && active
                    .as_ref()
                    .is_some_and(|a| a.part_done.contains_key(&e))
            {
                revealed += 1;
            }
            let keep = (base || supplement) && !filter.hidden(e);
            let next = if keep {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
            if *visibility != next {
                *visibility = next;
                if keep {
                    shown.push(model.refno);
                } else {
                    hidden.push(model.refno);
                }
            }
        }
    }
    if let Some(active) = active {
        active.route.revealed = revealed;
        active.outside_count = active
            .part_done
            .values()
            .filter(|&&p| p == PartPlacement::Outside)
            .count();
        active.route.stopped = active.stopped_parts.len();
        active.route.crossing = active
            .part_done
            .values()
            .filter(|&&p| p == PartPlacement::Crossing)
            .count()
            .saturating_sub(active.route.stopped);
        active.route.unknown = active
            .part_done
            .values()
            .filter(|&&p| p == PartPlacement::Unknown)
            .count();
    }
    super::record_applied_visibility(&mut view, hidden, false);
    super::record_applied_visibility(&mut view, shown, true);
    view.room_clip_status = clip.active.as_ref().map(Active::status);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModelRoot;
    use bevy::asset::AssetPlugin;
    use bevy::render::mesh::Indices;

    /// 把一个简单多边形沿 z 拉成闭合棱柱网格。盖面按顶点 0 扇形三角化。
    fn prism_mesh(polygon: &[[f32; 2]], z0: f32, z1: f32) -> Mesh {
        let n = polygon.len() as u32;
        let mut positions: Vec<[f32; 3]> = polygon.iter().map(|[x, y]| [*x, *y, z0]).collect();
        positions.extend(polygon.iter().map(|[x, y]| [*x, *y, z1]));
        let mut indices = Vec::new();
        for i in 1..n - 1 {
            indices.extend([0, i + 1, i]);
            indices.extend([n, n + i, n + i + 1]);
        }
        for i in 0..n {
            let j = (i + 1) % n;
            indices.extend([i, j, n + j]);
            indices.extend([i, n + j, n + i]);
        }
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
            .with_inserted_indices(Indices::U32(indices))
    }

    /// `CylinderV3` 的形状：半径 1、z ∈ [0, 1]。
    fn cylinder_v3() -> Mesh {
        let ring: Vec<[f32; 2]> = (0..12)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 12.0;
                [a.cos(), a.sin()]
            })
            .collect();
        prism_mesh(&ring, 0.0, 1.0)
    }

    /// `BoxV1` 的形状：居中单位盒。
    fn box_v1() -> Mesh {
        prism_mesh(
            &[[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]],
            -0.5,
            0.5,
        )
    }

    fn room_box() -> Mesh {
        prism_mesh(
            &[[0.0, 0.0], [1000.0, 0.0], [1000.0, 1000.0], [0.0, 1000.0]],
            0.0,
            1000.0,
        )
    }

    fn l_room() -> Mesh {
        prism_mesh(
            &[
                [0.0, 0.0],
                [2000.0, 0.0],
                [2000.0, 1000.0],
                [1000.0, 1000.0],
                [1000.0, 2000.0],
                [0.0, 2000.0],
            ],
            0.0,
            1000.0,
        )
    }

    /// 一段从 `a` 到 `b`、半径 30 mm 的圆管的模型根变换（原型局部 +Z 对到管轴，长度进 scale.z）。
    fn tube_root(a: Vec3, b: Vec3) -> Transform {
        Transform {
            translation: a,
            rotation: Quat::from_rotation_arc(Vec3::Z, (b - a).normalize()),
            scale: Vec3::new(30.0, 30.0, a.distance(b)),
        }
    }

    /// FTUB 烘焙网格的形状（R220 实测）：实心方盒，x ∈ [0, length]、y ∈ [-50, 50]、z ∈ [0, 50]。
    fn ftub_box(length: f32) -> Mesh {
        turned(
            prism_mesh(
                &[[-50.0, 0.0], [50.0, 0.0], [50.0, 50.0], [-50.0, 50.0]],
                0.0,
                length,
            ),
            0,
        )
    }

    /// 把沿 z 拉出来的棱柱轮换成沿 `axis` 的（0 = X、1 = Y），轮换不改手性。
    fn turned(mut mesh: Mesh, axis: usize) -> Mesh {
        if let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        {
            for p in positions.iter_mut() {
                let [x, y, z] = *p;
                *p = match axis {
                    0 => [z, x, y],
                    1 => [y, z, x],
                    _ => [x, y, z],
                };
            }
        }
        mesh
    }

    fn segment(mesh: &Mesh) -> Option<Prism> {
        Prisms::of(mesh).pick(StraightKind::Segment)
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 0.01
    }

    #[test]
    fn translucent_room_faces_do_not_require_scene_lights() {
        use bevy::color::ColorToPacked;
        for (front, alpha, face) in [
            (true, ROOM_FRONT_ALPHA, Face::Back),
            (false, ROOM_BACK_ALPHA, Face::Front),
        ] {
            let material = room_fill_material(front);
            assert!(material.unlit);
            assert_eq!(material.alpha_mode, AlphaMode::Blend);
            assert_eq!(material.cull_mode, Some(face));
            assert_eq!(material.base_color.to_srgba().to_u8_array()[3], alpha);
        }
    }

    #[test]
    fn prototypes_are_read_as_prisms_along_local_z() {
        assert_eq!(
            segment(&cylinder_v3()),
            Some(Prism {
                axis: 2,
                a0: 0.0,
                a1: 1.0,
                centre: Vec3::ZERO
            })
        );
        // 风管原型居中：z 从 -0.5 起。写死 [0, 1] 就会截偏半根。
        assert_eq!(
            segment(&box_v1()),
            Some(Prism {
                axis: 2,
                a0: -0.5,
                a1: 0.5,
                centre: Vec3::ZERO
            })
        );
        // 锥：两头截面不一样大。
        let mut cone = cylinder_v3();
        if let Some(VertexAttributeValues::Float32x3(positions)) =
            cone.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        {
            for p in positions.iter_mut().filter(|p| p[2] > 0.5) {
                p[0] *= 0.5;
                p[1] *= 0.5;
            }
        }
        assert_eq!(segment(&cone), None);
        // 中间有顶点：开过孔、布尔过的管身。
        let mut holed = box_v1();
        if let Some(VertexAttributeValues::Float32x3(positions)) =
            holed.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        {
            positions.push([0.0, 0.0, 0.1]);
        }
        assert_eq!(segment(&holed), None);
    }

    /// 直管件按最长的棱柱轴认管轴：FTUB 那样的实心方盒三根轴都算棱柱，Z 只有 50 mm 高，管轴是 X；
    /// 沿 Y 的圆管只有 Y 一根算。短而粗的方盒判不出方向，带法兰的风管（STRT）哪根都不算——都不截。
    /// 直段照旧只认 Z。
    #[test]
    fn straight_components_take_the_longest_prism_axis() {
        let slab = Prisms::of(&ftub_box(1500.0));
        assert_eq!(
            slab.pick(StraightKind::Component),
            Some(Prism {
                axis: 0,
                a0: 0.0,
                a1: 1500.0,
                centre: Vec3::new(0.0, 0.0, 25.0)
            })
        );
        assert_eq!(slab.pick(StraightKind::Segment).map(|prism| prism.axis), Some(2));

        let pipe = Prisms::of(&turned(cylinder_v3(), 1));
        assert_eq!(pipe.pick(StraightKind::Component).map(|prism| prism.axis), Some(1));
        assert_eq!(pipe.pick(StraightKind::Segment), None);

        assert_eq!(
            Prisms::of(&ftub_box(150.0)).pick(StraightKind::Component),
            None,
            "150 mm 长不到截面 100 mm 的两倍"
        );
        assert_eq!(Prisms::of(&box_v1()).pick(StraightKind::Component), None);

        // 风管两端各一圈法兰：离端面 6 mm 处有顶点，截面比管身大。
        let mut flanged = ftub_box(1200.0);
        if let Some(VertexAttributeValues::Float32x3(positions)) =
            flanged.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        {
            positions.extend([[6.0, -60.0, -10.0], [1194.0, 60.0, 60.0]]);
        }
        assert_eq!(Prisms::of(&flanged), Prisms::default());
    }

    /// 截 [0.3, 0.7]：原型两个端面的截面中心过「模型根 × 截段变换」后，落在管轴的 0.3 与 0.7 处，
    /// 误差不到 0.01 mm。圆管与居中的风管原型都一样。
    #[test]
    fn a_piece_maps_the_prototype_ends_onto_the_kept_span() {
        let a = Vec3::new(1000.0, 2000.0, 3000.0);
        let b = Vec3::new(4000.0, 2500.0, 3200.0);
        let root = tube_root(a, b);
        let bases = [
            Transform::IDENTITY,
            Transform::from_translation(Vec3::new(0.0, 0.0, 0.25))
                .with_scale(Vec3::new(1.0, 1.0, 0.5)),
        ];
        for (mesh, base) in [(cylinder_v3(), bases[0]), (box_v1(), bases[0]), (cylinder_v3(), bases[1])] {
            let prism = segment(&mesh).unwrap();
            let body = TubeBody::solid(base, root);
            let (axis_a, axis_b) = axis_of(&body, prism);
            let (axis_a, axis_b) = (axis_a.as_vec3(), axis_b.as_vec3());
            let piece = piece_transform(&base, prism, 0.3, 0.7);
            let start = root.transform_point(piece.transform_point(prism.point(prism.a0)));
            let end = root.transform_point(piece.transform_point(prism.point(prism.a1)));
            assert!(close(start, axis_a.lerp(axis_b, 0.3)), "{start} vs {}", axis_a.lerp(axis_b, 0.3));
            assert!(close(end, axis_a.lerp(axis_b, 0.7)), "{end} vs {}", axis_a.lerp(axis_b, 0.7));
        }
    }

    /// 断口以截点为中心、2 mm 厚，截面比管子大 2%。
    #[test]
    fn a_cap_is_centred_on_the_cut_and_two_millimetres_thick() {
        let a = Vec3::ZERO;
        let b = Vec3::new(0.0, 0.0, 1000.0);
        let root = tube_root(a, b);
        let prism = segment(&cylinder_v3()).unwrap();
        let cap = cap_transform(&Transform::IDENTITY, prism, 0.5, 1000.0);
        let near = root.transform_point(cap.transform_point(Vec3::new(0.0, 0.0, 0.0)));
        let far = root.transform_point(cap.transform_point(Vec3::new(0.0, 0.0, 1.0)));
        assert!(close(near, Vec3::new(0.0, 0.0, 499.0)), "{near}");
        assert!(close(far, Vec3::new(0.0, 0.0, 501.0)), "{far}");
        let rim = root.transform_point(cap.transform_point(Vec3::new(1.0, 0.0, 0.5)));
        assert!((Vec2::new(rim.x, rim.y).length() - 30.6).abs() < 0.01, "{rim}");
    }

    /// 直管件沿局部 X 截（模型根只转了个方位角）：两个端面的截面中心过「模型根 × 截段变换」后
    /// 落在管轴的 0.3 与 0.7 处，截面不动；断口以截点为中心、沿管轴 2 mm 厚。
    #[test]
    fn a_component_piece_is_remapped_along_its_own_axis() {
        let root = Transform::from_translation(Vec3::new(1000.0, 2000.0, 3000.0))
            .with_rotation(Quat::from_rotation_z(0.7));
        let prism = Prisms::of(&ftub_box(1500.0))
            .pick(StraightKind::Component)
            .unwrap();
        let body = TubeBody::component(Transform::IDENTITY, root);
        let (axis_a, axis_b) = axis_of(&body, prism);
        let (axis_a, axis_b) = (axis_a.as_vec3(), axis_b.as_vec3());
        assert!((axis_a.distance(axis_b) - 1500.0).abs() < 0.01);

        let piece = piece_transform(&body.base, prism, 0.3, 0.7);
        let start = root.transform_point(piece.transform_point(prism.point(prism.a0)));
        let end = root.transform_point(piece.transform_point(prism.point(prism.a1)));
        assert!(close(start, axis_a.lerp(axis_b, 0.3)), "{start}");
        assert!(close(end, axis_a.lerp(axis_b, 0.7)), "{end}");
        assert_eq!((piece.scale.y, piece.scale.z), (1.0, 1.0), "截面不动");

        let cap = cap_transform(&body.base, prism, 0.5, 1500.0);
        let near = root.transform_point(cap.transform_point(prism.point(prism.a0)));
        let far = root.transform_point(cap.transform_point(prism.point(prism.a1)));
        assert!((near.distance(far) - CAP_THICKNESS_MM).abs() < 0.01, "{near} {far}");
        assert!(close((near + far) * 0.5, axis_a.lerp(axis_b, 0.5)));
    }

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            // Bevy 0.20 起 `Mesh3d` 自己只要 `Transform`，`Visibility` 是 `VisibilityPlugin` 补登记的必需组件。
            // 这里不起整条可见性链，只登记这一条：直段实体和真场景里一样带着 `Visibility`，截断才查得到它们。
            .register_required_components::<Mesh3d, Visibility>()
            .insert_resource(crate::blank_view())
            .init_resource::<RoomVolumeMaterials>()
            .insert_resource(SectionMaterial(Handle::default()))
            .init_resource::<RoomClip>()
            .add_systems(
                Update,
                (apply_room_clip_ops, advance_room_clip, sync_room_roots).chain(),
            );
        app
    }

    /// 装一间房：面板网格直接进 `Assets<Mesh>`（不经文件），面板局部系就是毫米世界系。
    fn activate(app: &mut App, rooms: Vec<Mesh>, carriers: &[RefU64], truncate: bool) {
        activate_with(app, rooms, carriers, &[], truncate);
    }

    fn activate_with(
        app: &mut App,
        rooms: Vec<Mesh>,
        carriers: &[RefU64],
        components: &[RefU64],
        truncate: bool,
    ) {
        let layer = app
            .world_mut()
            .spawn((Transform::IDENTITY, Visibility::Visible, RoomVolumeLayer))
            .id();
        let panels: Vec<PanelMesh> = rooms
            .into_iter()
            .map(|mesh| {
                let handle = add_mesh(app, mesh);
                panel_mesh(app, layer, handle)
            })
            .collect();
        app.world_mut().resource_mut::<RoomClip>().active = Some(Active::new(
            7,
            layer,
            panels,
            carriers.iter().copied(),
            components.iter().copied(),
            truncate,
            None,
        ));
    }

    fn add_mesh(app: &mut App, mesh: Mesh) -> Handle<Mesh> {
        app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh)
    }

    /// 一块面板网格在图层里的壳与两片填充，与 `Active::spawn` 挂的一样。
    fn panel_mesh(app: &mut App, layer: Entity, handle: Handle<Mesh>) -> PanelMesh {
        let materials = app.world().resource::<RoomVolumeMaterials>();
        let (back, front) = (materials.back.clone(), materials.front.clone());
        let world = app.world_mut();
        let shell = world
            .spawn((Transform::IDENTITY, Visibility::Inherited, ChildOf(layer)))
            .id();
        let fills = [back, front].map(|material| {
            world
                .spawn((Mesh3d(handle.clone()), MeshMaterial3d(material), ChildOf(shell)))
                .id()
        });
        PanelMesh {
            handle,
            matrix: Mat4::IDENTITY,
            shell,
            fills,
            outline_pending: true,
        }
    }

    /// 每个三角形各带一份顶点（烘焙网格的样子）；`flip` 顺带把绕向反过来。
    fn unshared(mesh: &Mesh, flip: bool) -> Mesh {
        let (vertices, indices) = triangles_of(mesh).unwrap();
        let positions: Vec<[f32; 3]> = indices
            .chunks_exact(3)
            .flat_map(|tri| {
                if flip {
                    [tri[0], tri[2], tri[1]]
                } else {
                    [tri[0], tri[1], tri[2]]
                }
            })
            .map(|i| vertices[i as usize].to_array())
            .collect();
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    }

    /// 特征边的条数与「法线朝里」的判定。
    fn outline(mesh: &Mesh) -> (usize, bool) {
        let outline = PanelOutline::of(mesh).expect("有三角形");
        let lines = outline.lines.expect("有特征边");
        assert_eq!(lines.primitive_topology(), PrimitiveTopology::LineList);
        (lines.count_vertices() / 2, outline.inward)
    }

    /// 在场景里放一段直段：模型根 + 一个挂着 `TubeBody` 的网格子实体。交回子实体。
    fn spawn_tube(app: &mut App, refno: RefU64, root: Transform, mesh: Handle<Mesh>, invalid: bool) -> Entity {
        let body = if invalid {
            TubeBody::invalid(Transform::IDENTITY, root, mesh.clone())
        } else {
            TubeBody::solid(Transform::IDENTITY, root)
        };
        spawn_body(app, refno, root, mesh, body)
    }

    fn spawn_body(app: &mut App, refno: RefU64, root: Transform, mesh: Handle<Mesh>, body: TubeBody) -> Entity {
        let line = body.invalid_line.is_some();
        let world = app.world_mut();
        let parent = world
            .spawn((root, Visibility::Visible, ModelRoot { refno, owner: refno }))
            .id();
        world
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d::<StandardMaterial>(Handle::default()),
                Transform::IDENTITY,
                ModelMesh {
                    edges: true,
                    refno,
                    owner: refno,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [0; 4],
                    line,
                    room_shell: false,
                },
                ModelPickTarget {
                    segment: None,
                    refno,
                    noun: Default::default(),
                },
                body,
                ChildOf(parent),
            ))
            .id()
    }

    fn extras(app: &mut App) -> (usize, usize) {
        let world = app.world_mut();
        let mut pieces = world.query_filtered::<(), (With<TubeExtra>, With<ModelMesh>)>();
        let pieces = pieces.iter(world).count();
        let mut all = world.query_filtered::<(), With<TubeExtra>>();
        (pieces, all.iter(world).count() - pieces)
    }

    fn status(app: &App) -> RoomClipStatus {
        app.world().resource::<View3d>().room_clip_status().expect("有房间体就有回执")
    }

    fn transform_of(app: &App, entity: Entity) -> Transform {
        *app.world().entity(entity).get::<Transform>().unwrap()
    }

    fn visibility_of(app: &App, entity: Entity) -> Visibility {
        *app.world().entity(entity).get::<Visibility>().unwrap()
    }

    /// 放一件直管件：模型根就在 `at`，网格子实体不另加变换。
    fn spawn_component(app: &mut App, refno: RefU64, at: Vec3, mesh: Handle<Mesh>) -> Entity {
        let root = Transform::from_translation(at);
        spawn_body(
            app,
            refno,
            root,
            mesh,
            TubeBody::component(Transform::IDENTITY, root),
        )
    }

    /// 穿一面墙：只留墙内那一截（子实体本身改写），墙上一片断口；根的可见性不动。整段在内的原样，
    /// 整段在外的藏起来，不是截断候选的不碰。
    #[test]
    fn crossing_tubes_are_cut_at_the_wall_and_outside_ones_hidden() {
        let (bran, other) = (RefU64::from(11), RefU64::from(12));
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        activate(&mut app, vec![room_box()], &[bran], true);
        let crossing = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder.clone(),
            false,
        );
        let inside = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(100.0, 300.0, 500.0), Vec3::new(900.0, 300.0, 500.0)),
            cylinder.clone(),
            false,
        );
        let outside = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(1500.0, 500.0, 500.0), Vec3::new(2500.0, 500.0, 500.0)),
            cylinder.clone(),
            false,
        );
        let foreign = spawn_tube(
            &mut app,
            other,
            tube_root(Vec3::new(500.0, 700.0, 500.0), Vec3::new(1500.0, 700.0, 500.0)),
            cylinder,
            false,
        );

        app.update();
        app.update();

        let kept = transform_of(&app, crossing);
        assert!((kept.scale.z - 0.5).abs() < 1e-6, "{kept:?}");
        assert_eq!(extras(&mut app), (0, 1), "一截、一片断口");
        assert_eq!(transform_of(&app, inside), Transform::IDENTITY);
        assert_eq!(
            app.world().entity(outside).get::<Visibility>(),
            Some(&Visibility::Hidden)
        );
        let outside_root = app.world().entity(outside).get::<ChildOf>().unwrap().parent();
        assert_eq!(
            app.world().entity(outside_root).get::<Visibility>(),
            Some(&Visibility::Visible),
            "根不动：eye 与隔离快照照旧"
        );
        assert_eq!(transform_of(&app, foreign), Transform::IDENTITY);
        let status = status(&app);
        assert_eq!(status.phase, RoomClipPhase::Ready);
        assert_eq!(
            (status.cut, status.hidden, status.whole, status.skipped),
            (1, 1, 1, 0)
        );
        assert_eq!(status.generation, 7);
    }

    /// L 形凹房：穿出缺角再穿回来，一段直段得两截——子实体改写一截、补一个兄弟段、两片断口。
    /// 关掉截断，全部复原。
    #[test]
    fn a_concave_room_gives_two_pieces_and_switching_off_restores_everything() {
        let bran = RefU64::from(11);
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        activate(&mut app, vec![l_room()], &[bran], true);
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(1800.0, 500.0, 500.0), Vec3::new(500.0, 1800.0, 500.0)),
            cylinder,
            false,
        );
        app.update();
        app.update();
        let first = transform_of(&app, tube);
        assert!((first.scale.z - 500.0 / 1300.0).abs() < 1e-4, "{first:?}");
        assert_eq!(extras(&mut app), (1, 2));

        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert!(!app.world().resource::<RoomClip>().needs_exact_meshes());
        assert_eq!(transform_of(&app, tube), Transform::IDENTITY);
        assert_eq!(extras(&mut app), (0, 0));
        let status = status(&app);
        assert!(!status.truncate);
        assert_eq!(status.phase, RoomClipPhase::Ready);
        assert_eq!(status.cut, 0);

        // 再拨开：照样截回来。
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(true);
        app.update();
        assert!(app.world().resource::<RoomClip>().needs_exact_meshes());
        app.update();
        assert_eq!(extras(&mut app), (1, 2));
    }

    /// 截断生效期间才装进来的直段（重画、取回工作）照样截。
    #[test]
    fn tubes_loaded_later_are_cut_too() {
        let bran = RefU64::from(11);
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        activate(&mut app, vec![room_box()], &[bran], true);
        app.update();
        assert_eq!(status(&app).phase, RoomClipPhase::Ready);
        let late = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(-500.0, 500.0, 500.0), Vec3::new(500.0, 500.0, 500.0)),
            cylinder,
            false,
        );
        app.update();
        app.update();
        let kept = transform_of(&app, late);
        assert!((kept.scale.z - 0.5).abs() < 1e-6, "{kept:?}");
        assert!((kept.translation.z - 0.5).abs() < 1e-6, "{kept:?}");
        assert_eq!(status(&app).cut, 1);
    }

    /// 无效直段换一份截后长度的虚线网格、不加断口；复原时换回原来那份。
    #[test]
    fn an_invalid_tube_gets_a_shorter_dash_mesh_and_no_cap() {
        let bran = RefU64::from(11);
        let mut app = test_app();
        let line = add_mesh(&mut app, invalid_tubi_fallback_line_mesh(1000.0));
        activate(&mut app, vec![room_box()], &[bran], true);
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            line.clone(),
            true,
        );
        app.update();
        app.update();
        let now = app.world().entity(tube).get::<Mesh3d>().unwrap().0.clone();
        assert_ne!(now, line);
        assert_eq!(extras(&mut app), (0, 0), "虚线没有断口");

        app.world_mut().resource_mut::<View3d>().clear_room_volume();
        app.update();
        assert_eq!(app.world().entity(tube).get::<Mesh3d>().unwrap().0, line);
        assert_eq!(transform_of(&app, tube), Transform::IDENTITY);
        assert_eq!(app.world().resource::<View3d>().room_clip_status(), None);
    }

    /// 网格不是沿局部 Z 的棱柱、又穿着墙：变换不动，真切网格，只留墙内那一截，刀口盖一片断口。
    /// 关掉截断，原来的网格换回来。
    #[test]
    fn a_non_prism_tube_is_cut_through_its_mesh() {
        let bran = RefU64::from(11);
        let mut app = test_app();
        let mut odd = cylinder_v3();
        if let Some(VertexAttributeValues::Float32x3(positions)) =
            odd.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        {
            positions.push([0.0, 0.0, 0.5]);
        }
        let odd = add_mesh(&mut app, odd);
        activate(&mut app, vec![room_box()], &[bran], true);
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            odd.clone(),
            false,
        );
        app.update();
        app.update();
        assert_eq!(transform_of(&app, tube), Transform::IDENTITY);
        let receipt = status(&app);
        assert_eq!((receipt.cut, receipt.skipped), (1, 0));
        let (_, max) = mesh_bounds(&app, tube);
        assert!((max.z - 0.5).abs() < 1e-5, "原型 z ∈ [0, 1]，墙在一半处：{max:?}");
        assert_eq!(extras(&mut app), (0, 1), "一截、一片断口");
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(app.world().entity(tube).get::<Mesh3d>().unwrap().0, odd);
        assert_eq!(extras(&mut app), (0, 0));
    }

    /// 从长短上判不出管轴的件（R220 的电缆桥架直段那样，800 × 500 × 75 的扁方盒）：整件在房里记整段
    /// 在内，整件在房外不画；穿着墙的问房间体，沿中线被墙截到的那根轴截断。关掉截断，藏起来的那件复原。
    #[test]
    fn a_stubby_straight_component_is_cut_along_the_axis_the_room_crosses() {
        let parts = [RefU64::from(31), RefU64::from(32), RefU64::from(33)];
        let mut app = test_app();
        let flat = prism_mesh(
            &[[-250.0, 0.0], [250.0, 0.0], [250.0, 75.0], [-250.0, 75.0]],
            0.0,
            800.0,
        );
        let tray = add_mesh(&mut app, turned(flat, 0));
        activate_with(&mut app, vec![room_box()], &[], &parts, true);
        let at = |x: f32| Vec3::new(x, 400.0, 400.0);
        let inside = spawn_component(&mut app, parts[0], at(100.0), tray.clone());
        let outside = spawn_component(&mut app, parts[1], at(1100.0), tray.clone());
        let crossing = spawn_component(&mut app, parts[2], at(500.0), tray);
        app.update();
        app.update();

        let status = status(&app);
        assert_eq!(
            (status.cut, status.hidden, status.whole, status.skipped),
            (1, 1, 1, 0)
        );
        assert_eq!(extras(&mut app), (0, 1), "一截、一片断口");
        assert_eq!(visibility_of(&app, outside), Visibility::Hidden);
        assert_ne!(visibility_of(&app, inside), Visibility::Hidden);
        assert_ne!(visibility_of(&app, crossing), Visibility::Hidden);
        // 盒子沿 X 长 800、从 500 摆到 1300，墙在 1000：留下 5/8。
        let kept = transform_of(&app, crossing);
        assert!((kept.scale.x - 0.625).abs() < 1e-6, "{kept:?}");

        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(visibility_of(&app, outside), Visibility::Inherited);
    }

    #[test]
    fn r124_end_centred_duct_never_cuts_through_its_side() {
        let square = |r: f32| [[-r, -r], [r, -r], [r, r], [-r, r]];
        let flanged = merged(
            prism_mesh(&square(50.), 0., 100.),
            prism_mesh(&square(70.), 0., 5.),
        );
        for mesh in [prism_mesh(&square(70.), 0., 100.), flanged] {
            let mut app = test_app();
            let duct = add_mesh(&mut app, mesh);
            let ids = [51, 52, 53].map(RefU64::from);
            activate_with(&mut app, vec![room_box()], &[], &ids, true);
            // 三件的横向中线都穿过侧墙，但只有最后一件的管轴穿过屋顶。
            let outside = spawn_component(&mut app, ids[0], Vec3::new(500., -25., 450.), duct.clone());
            let inside = spawn_component(&mut app, ids[1], Vec3::new(500., 25., 450.), duct.clone());
            let roof = spawn_component(&mut app, ids[2], Vec3::new(500., 25., 950.), duct.clone());
            app.update();
            app.update();

            assert_eq!(visibility_of(&app, outside), Visibility::Hidden);
            assert_ne!(visibility_of(&app, inside), Visibility::Hidden);
            assert_eq!(transform_of(&app, inside), Transform::IDENTITY);
            assert_eq!(app.world().get::<Mesh3d>(inside).unwrap().0, duct);
            assert_ne!(visibility_of(&app, roof), Visibility::Hidden);
            let (lo, hi) = mesh_bounds(&app, roof);
            let t = transform_of(&app, roof);
            assert!(close(t.transform_point(lo), Vec3::new(-70., -70., 0.)));
            assert!(close(t.transform_point(hi), Vec3::new(70., 70., 50.)));
            assert_eq!(extras(&mut app), (0, 1));

            app.world_mut().resource_mut::<View3d>().set_room_truncation(false);
            app.update();
            assert_eq!(visibility_of(&app, outside), Visibility::Inherited);
            assert_eq!(transform_of(&app, roof), Transform::IDENTITY);
            assert_eq!(app.world().get::<Mesh3d>(roof).unwrap().0, duct);
            assert_eq!(extras(&mut app), (0, 0));
        }
    }

    #[test]
    fn stubby_straight_grazing_a_room_corner_does_not_leave_a_stub() {
        // AMS R124 / R320：短粗风管只有外壳的一角进房，三条候选中线都在外。
        // 同一个带法兰原型移到真正穿墙的位置时仍须截断，而不是整件藏掉。
        let [grazing, crossing] = [51, 52].map(RefU64::from);
        let mut app = test_app();
        let duct = add_mesh(&mut app, flanged_duct(150.0));
        activate_with(&mut app, vec![room_box()], &[], &[grazing, crossing], true);
        let stub = spawn_component(&mut app, grazing, Vec3::new(-130.0, -30.0, 500.0), duct.clone());
        let cut = spawn_component(&mut app, crossing, Vec3::new(-130.0, 500.0, 500.0), duct);
        app.update();
        app.update();

        let report = status(&app);
        assert_eq!((report.hidden, report.cut, report.skipped), (1, 1, 0));
        assert_eq!(visibility_of(&app, stub), Visibility::Hidden);
        assert_ne!(visibility_of(&app, cut), Visibility::Hidden);
        assert_eq!(extras(&mut app), (0, 1));
        let (min, max) = mesh_bounds(&app, cut);
        assert!((min.x - 130.0).abs() < 1e-4 && (max.x - 150.0).abs() < 1e-4);
        app.world_mut().resource_mut::<View3d>().set_room_truncation(false);
        app.update();
        assert_eq!(visibility_of(&app, stub), Visibility::Inherited);
        assert_eq!(extras(&mut app), (0, 0));
    }

    /// 直管件（FTUB 那样的实心方盒，管轴在局部 X 上）按自己名下的 refno 认，沿管轴在墙上截断、
    /// 盖一片断口；截面方向（Y、Z）不动。所属分支不在候选里也照截。
    #[test]
    fn straight_components_are_cut_along_their_own_axis() {
        let ftub = RefU64::from(31);
        let mut app = test_app();
        let slab = add_mesh(&mut app, ftub_box(1000.0));
        activate_with(&mut app, vec![room_box()], &[], &[ftub], true);
        // 管轴转到世界 +Y：从 (500, 500) 到 (500, 1500)，墙在 y = 1000，留前一半。
        let root = Transform::from_translation(Vec3::new(500.0, 500.0, 400.0))
            .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        let part = spawn_body(
            &mut app,
            ftub,
            root,
            slab,
            TubeBody::component(Transform::IDENTITY, root),
        );
        app.update();
        app.update();

        let kept = transform_of(&app, part);
        assert!((kept.scale.x - 0.5).abs() < 1e-6, "{kept:?}");
        assert_eq!((kept.scale.y, kept.scale.z), (1.0, 1.0), "{kept:?}");
        assert_eq!(extras(&mut app), (0, 1), "一截、一片断口");
        let status = status(&app);
        assert_eq!(
            (status.cut, status.hidden, status.whole, status.skipped),
            (1, 0, 0, 0)
        );
        assert_eq!((status.carriers, status.components, status.found), (0, 1, 1));
    }

    /// 候选一个都没装进场景（所在的 SITE / ZONE 没打开）：截不到任何一段，回执照实说候选几根、
    /// 场景里找到 0 段，宿主据此说原因。装进来之后照样补截。
    #[test]
    fn the_receipt_counts_candidates_and_what_the_scene_has_of_them() {
        let (bran, ftub) = (RefU64::from(11), RefU64::from(31));
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        activate_with(&mut app, vec![room_box()], &[bran, bran], &[ftub], true);
        app.update();
        app.update();
        let empty = status(&app);
        assert_eq!(empty.phase, RoomClipPhase::Ready);
        assert_eq!(
            (empty.carriers, empty.components, empty.found, empty.cut),
            (1, 1, 0, 0),
            "候选去重；场景里一段都没有"
        );

        spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder,
            false,
        );
        app.update();
        app.update();
        let later = status(&app);
        assert_eq!((later.found, later.cut), (1, 1));
    }

    /// 截断关着进房间视图：房间体照样建，直段一段不碰。
    #[test]
    fn with_truncation_off_nothing_is_touched() {
        let bran = RefU64::from(11);
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        activate(&mut app, vec![room_box()], &[bran], false);
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder,
            false,
        );
        app.update();
        app.update();
        assert_eq!(transform_of(&app, tube), Transform::IDENTITY);
        let status = status(&app);
        assert_eq!((status.phase, status.truncate), (RoomClipPhase::Ready, false));
    }

    fn panel_record(min: [f32; 3], max: [f32; 3]) -> GeomInstQuery {
        use plant_room::parry3d::bounding_volume::Aabb;
        use plant_room::parry3d::math::Point;
        GeomInstQuery {
            refno: aios_core::RefnoEnum::Refno(RefU64::from(1)),
            old_refno: None,
            owner: aios_core::RefnoEnum::Refno(RefU64::from(1)),
            world_aabb: Aabb::new(
                Point::new(min[0], min[1], min[2]),
                Point::new(max[0], max[1], max[2]),
            ),
            world_trans: Transform::IDENTITY,
            insts: Vec::new(),
            has_neg: false,
            generic: "PANE".into(),
            pts: None,
            date: None,
        }
    }

    /// 取景用的房间体盒子是全部面板盒子的并集；坏盒子（NaN、翻转）跳过。挂上房间体之后，
    /// 「视图适应」对准的就是它（换算与模型包围盒同一条 `scene_bounds_from_mm`）。
    #[test]
    fn panel_bounds_union_every_usable_record() {
        assert_eq!(panel_bounds_mm(&[]), None);
        let records = vec![
            panel_record([0.0, 0.0, 0.0], [1000.0, 500.0, 3000.0]),
            panel_record([900.0, -200.0, 0.0], [2000.0, 400.0, 2500.0]),
            panel_record([f32::NAN; 3], [1.0; 3]),
            panel_record([5.0; 3], [1.0; 3]),
        ];
        let union = ([0.0, -200.0, 0.0], [2000.0, 500.0, 3000.0]);
        assert_eq!(panel_bounds_mm(&records), Some(union));

        let mut view = crate::blank_view();
        view.set_room_volume(RoomVolumeBatch {
            generation: 1,
            panels: records,
            carriers: Vec::new(),
            components: Vec::new(),
            members: Vec::new(),
            route_members: Vec::new(),
            route_paths: Vec::new(),
            routes_incomplete: false,
            truncate: true,
            unavailable: None,
        });
        assert_eq!(
            view.room_frame_bounds,
            scene_bounds_from_mm(union.0, union.1)
        );
        view.clear_room_volume();
        assert_eq!(view.room_frame_bounds, None);
    }

    /// 房间体图层（计划 M2 验收）：每个面板网格实例正反两片半透明填充，点不中（不挂
    /// `ModelPickTarget`）、不进选中与可见性账（不挂 `ModelMesh`）；撤掉时整层连子实体一起带走，
    /// 回执也跟着没了。
    #[test]
    fn the_room_volume_layer_is_unpickable_and_goes_away_whole() {
        let mut app = test_app();
        let mut record = panel_record([0.0; 3], [1000.0; 3]);
        record.insts = ["panel-a", "panel-b"]
            .into_iter()
            .map(|geo_hash| aios_core::ModelHashInst {
                geo_hash: geo_hash.into(),
                ..Default::default()
            })
            .collect();
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_volume(RoomVolumeBatch {
                generation: 3,
                panels: vec![record],
                carriers: Vec::new(),
                components: Vec::new(),
                members: Vec::new(),
                route_members: Vec::new(),
                route_paths: Vec::new(),
                routes_incomplete: false,
                truncate: true,
                unavailable: None,
            });
        app.update();

        let world = app.world_mut();
        let mut layers = world.query_filtered::<Entity, With<RoomVolumeLayer>>();
        assert_eq!(layers.iter(world).count(), 1);
        let mut shells = world.query_filtered::<Entity, With<Mesh3d>>();
        let shells: Vec<Entity> = shells.iter(world).collect();
        assert_eq!(shells.len(), 4, "两个网格实例各正反两片填充");
        for shell in shells {
            let shell = world.entity(shell);
            assert!(!shell.contains::<ModelPickTarget>(), "房间体点不中");
            assert!(!shell.contains::<ModelMesh>(), "房间体不进选中与可见性账");
            assert!(shell.contains::<NotShadowCaster>());
        }
        assert_eq!(status(&app).generation, 3);

        app.world_mut().resource_mut::<View3d>().clear_room_volume();
        app.update();
        let world = app.world_mut();
        let mut layers = world.query_filtered::<Entity, With<RoomVolumeLayer>>();
        assert_eq!(layers.iter(world).count(), 0);
        let mut shells = world.query_filtered::<Entity, With<Mesh3d>>();
        assert_eq!(shells.iter(world).count(), 0, "子实体随图层一起撤掉");
        assert_eq!(app.world().resource::<View3d>().room_clip_status(), None);
    }

    /// 特征边：方盒房间 12 条棱、L 形房间 18 条；同一面上剖分出来的对角线不画，敞口的边画。
    /// 烘焙网格每个三角形各带一份顶点，焊上之后画出一样的棱；法线朝里的闭合体认得出来。
    #[test]
    fn panel_outlines_are_creases_and_open_edges() {
        assert_eq!(outline(&room_box()), (12, false));
        assert_eq!(outline(&l_room()), (18, false));
        assert_eq!(outline(&unshared(&room_box(), false)), (12, false));
        assert_eq!(outline(&unshared(&l_room(), true)), (18, true));

        let quad = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            )
            .with_inserted_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3]));
        assert_eq!(outline(&quad), (4, false), "敞口的四条边画、对角线不画；不闭合就不论朝向");

        let segment = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0; 3], [1.0, 0.0, 0.0]]);
        assert!(PanelOutline::of(&segment).is_none(), "不是三角网的不认");
    }

    /// 房间体的面板网格到了就补特征边线，挂在那个网格实例的壳下，只补一次；法线朝里的那块把
    /// 两片填充的材质对调。
    #[test]
    fn the_room_volume_outlines_its_panels_once_they_load() {
        let mut app = test_app();
        app.init_asset::<StandardMaterial>();
        let mut assets = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
        let materials = RoomVolumeMaterials {
            front: assets.add(StandardMaterial::default()),
            back: assets.add(StandardMaterial::default()),
            edges: assets.add(StandardMaterial::default()),
        };
        let (front, back, edges) = (materials.front.id(), materials.back.id(), materials.edges.id());
        app.insert_resource(materials);
        activate(&mut app, vec![room_box(), unshared(&room_box(), true)], &[], false);
        app.update();
        app.update();

        let clip = app.world().resource::<RoomClip>();
        let panels: Vec<(Entity, [Entity; 2])> = clip
            .active
            .as_ref()
            .unwrap()
            .panels
            .iter()
            .map(|panel| (panel.shell, panel.fills))
            .collect();
        let world = app.world_mut();
        let mut drawn = world.query::<(&Mesh3d, &MeshMaterial3d<StandardMaterial>, &ChildOf)>();
        let lines: Vec<(Handle<Mesh>, Entity)> = drawn
            .iter(world)
            .filter(|(_, material, _)| material.0.id() == edges)
            .map(|(mesh, _, parent)| (mesh.0.clone(), parent.parent()))
            .collect();
        let mut shells: Vec<Entity> = lines.iter().map(|(_, shell)| *shell).collect();
        shells.sort();
        let mut expected: Vec<Entity> = panels.iter().map(|(shell, _)| *shell).collect();
        expected.sort();
        assert_eq!(shells, expected, "每块面板一份，只补一次");
        for (mesh, _) in &lines {
            let mesh = world.resource::<Assets<Mesh>>().get(mesh).unwrap();
            assert_eq!(mesh.primitive_topology(), PrimitiveTopology::LineList);
            assert_eq!(mesh.count_vertices(), 24, "方盒 12 条棱");
        }
        let material_of = |entity: Entity| {
            world.get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0.id()
        };
        assert_eq!(panels[0].1.map(material_of), [back, front], "法线朝外：两档各就各位");
        assert_eq!(panels[1].1.map(material_of), [front, back], "法线朝里：两档对调");
    }

    /// 面板网格有一块没加载成：房间体不全，宁可不截——回执说缺几块，直段一段不碰。
    #[test]
    fn a_missing_panel_mesh_makes_the_room_volume_unavailable() {
        let bran = RefU64::from(11);
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        let good = add_mesh(&mut app, room_box());
        // 不归 AssetServer 管、`Assets` 里也已经没有：就是一块加载失败的网格。
        let gone = add_mesh(&mut app, room_box());
        app.world_mut().resource_mut::<Assets<Mesh>>().remove(&gone);
        let layer = app
            .world_mut()
            .spawn((Transform::IDENTITY, Visibility::Visible, RoomVolumeLayer))
            .id();
        let panels = [good, gone]
            .into_iter()
            .map(|handle| panel_mesh(&mut app, layer, handle))
            .collect();
        app.world_mut().resource_mut::<RoomClip>().active =
            Some(Active::new(7, layer, panels, [bran], std::iter::empty(), true, None));
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder,
            false,
        );
        app.update();
        app.update();

        assert_eq!(
            status(&app).phase,
            RoomClipPhase::Unavailable("房间体缺 1 块面板网格".into())
        );
        assert_eq!(transform_of(&app, tube), Transform::IDENTITY);
        assert_eq!(extras(&mut app), (0, 0));
    }

    /// 选中所属分支（计划 M3 验收 9）：保留段与补出来的兄弟段一起变高亮；断口不挂 `ModelMesh`，
    /// 保持剖切色，但挂着 BRAN 的 `ModelPickTarget`——点断口选中的是这根分支。兄弟段出生时不带材质，
    /// 同帧的 `apply_materials` 补上与保留段同一枚。
    #[test]
    fn selecting_the_branch_highlights_every_piece_but_not_the_caps() {
        let bran = RefU64::from(11);
        let mut app = test_app();
        app.init_asset::<StandardMaterial>()
            .init_asset::<crate::e3d_look::material::SglLookMaterial>()
            .init_resource::<crate::look_materials::LookMaterials>()
            .insert_resource(crate::e3d_look::env_cube::SglEnvCube(None))
            .insert_resource(crate::XRayMaterial(Handle::default()))
            .add_systems(Update, crate::apply_materials.after(advance_room_clip));
        let section = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(section_material());
        app.insert_resource(SectionMaterial(section.clone()));
        let cylinder = add_mesh(&mut app, cylinder_v3());
        activate(&mut app, vec![l_room()], &[bran], true);
        let root = tube_root(Vec3::new(1800.0, 500.0, 500.0), Vec3::new(500.0, 1800.0, 500.0));
        let parent = app
            .world_mut()
            .spawn((root, Visibility::Visible, ModelRoot { refno: bran, owner: bran }))
            .id();
        let tube = app
            .world_mut()
            .spawn((
                Mesh3d(cylinder),
                Transform::IDENTITY,
                ModelMesh {
                    edges: true,
                    refno: bran,
                    owner: bran,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [250, 250, 30, 255],
                    line: false,
                    room_shell: false,
                },
                ModelPickTarget {
                    segment: None,
                    refno: bran,
                    noun: "BRAN".into(),
                },
                TubeBody::solid(Transform::IDENTITY, root),
                ChildOf(parent),
            ))
            .id();
        app.update();
        app.update();
        assert_eq!(extras(&mut app), (1, 2), "凹房里一段直段得两截、两片断口");
        let material_of = |world: &World, entity: Entity| {
            world
                .entity(entity)
                .get::<MeshMaterial3d<crate::e3d_look::material::SglLookMaterial>>()
                .unwrap()
                .0
                .clone()
        };
        let base = material_of(app.world(), tube);
        {
            let world = app.world_mut();
            let mut pieces = world.query_filtered::<Entity, (With<TubeExtra>, With<ModelMesh>)>();
            let pieces: Vec<Entity> = pieces.iter(world).collect();
            assert_eq!(pieces.len(), 1);
            assert_eq!(material_of(world, pieces[0]), base, "兄弟段出生就拿到与保留段同一枚常态材质");
        }

        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.set_selection(vec![bran], Some(bran));
        }
        app.update();

        let world = app.world_mut();
        let highlight = material_of(world, tube);
        assert_ne!(highlight, base, "选中换成高亮材质");
        let mut pieces = world.query_filtered::<Entity, (With<TubeExtra>, With<ModelMesh>)>();
        let pieces: Vec<Entity> = pieces.iter(world).collect();
        assert_eq!(pieces.len(), 1);
        assert_eq!(material_of(world, pieces[0]), highlight, "兄弟段跟着高亮");
        let mut caps = world.query_filtered::<Entity, (With<TubeExtra>, Without<ModelMesh>)>();
        let caps: Vec<Entity> = caps.iter(world).collect();
        assert_eq!(caps.len(), 2);
        for cap in caps {
            let cap_material = world.get::<MeshMaterial3d<StandardMaterial>>(cap).unwrap();
            assert_eq!(cap_material.0, section, "断口不跟着变色");
            assert!(!world.entity(cap).contains::<MeshMaterial3d<crate::e3d_look::material::SglLookMaterial>>());
            assert_eq!(
                world.entity(cap).get::<ModelPickTarget>().map(|pick| pick.refno),
                Some(bran),
                "点断口选中所属分支"
            );
        }
    }

    /// 一件 100 mm 见方的管件网格：不是直段，不挂 `TubeBody`。
    fn part_box() -> Mesh {
        prism_mesh(
            &[[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]],
            -50.0,
            50.0,
        )
    }

    /// 放一件管件：模型根在 `at`，网格子实体不另加变换。
    fn spawn_part(app: &mut App, refno: RefU64, at: Vec3, mesh: Handle<Mesh>) -> Entity {
        let world = app.world_mut();
        let parent = world
            .spawn((
                Transform::from_translation(at),
                Visibility::Visible,
                ModelRoot { refno, owner: refno },
            ))
            .id();
        world
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d::<StandardMaterial>(Handle::default()),
                Transform::IDENTITY,
                ModelMesh {
                    edges: true,
                    refno,
                    owner: refno,
                    engineering: crate::EngineeringRole::Inherit,
                    colour: [0; 4],
                    line: false,
                    room_shell: false,
                },
                ModelPickTarget {
                    segment: None,
                    refno,
                    noun: Default::default(),
                },
                ChildOf(parent),
            ))
            .id()
    }

    /// 给装好的这间房带上成员与路由成员（`activate` 之后调）。
    fn enrol(app: &mut App, members: &[RefU64], route_members: &[RefU64]) {
        let mut clip = app.world_mut().resource_mut::<RoomClip>();
        let active = clip.active.take().expect("先装房间");
        clip.active = Some(active.with_members(
            members.iter().copied(),
            route_members.iter().copied(),
        ));
    }

    /// 成员名下的直段与直管件就是截断目标，不必宿主另外点名：分支自己在册、直管件自己在册都算。
    #[test]
    fn straight_pieces_under_a_member_are_cut_without_being_listed() {
        let (bran, strt) = (RefU64::from(11), RefU64::from(51));
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        let duct = add_mesh(&mut app, ftub_box(1000.0));
        activate(&mut app, vec![room_box()], &[], true);
        enrol(&mut app, &[bran, strt], &[]);
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder,
            false,
        );
        spawn_component(&mut app, strt, Vec3::new(500.0, 300.0, 500.0), duct);
        app.update();
        app.update();
        let kept = transform_of(&app, tube);
        assert!((kept.scale.z - 0.5).abs() < 1e-6, "{kept:?}");
        let status = status(&app);
        assert_eq!((status.cut, status.hidden, status.whole, status.skipped), (2, 0, 0, 0));
    }

    /// 登记与否不影响分支管件的空间判断。房间外的隐藏，其他分支不碰。
    #[test]
    fn route_members_wholly_outside_the_room_are_hidden_and_come_back() {
        let bran = RefU64::from(11);
        let refnos = [21_u64, 22, 23, 24, 25].map(RefU64::from);
        let [inside, crossing, outside, member_outside, foreign] = refnos;
        let mut app = test_app();
        let fitting = add_mesh(&mut app, part_box());
        activate(&mut app, vec![room_box()], &[bran], true);
        enrol(
            &mut app,
            &[member_outside],
            &[inside, crossing, outside, member_outside],
        );
        let at = |x: f32, y: f32| Vec3::new(x, y, 500.0);
        let inside = spawn_part(&mut app, inside, at(500.0, 500.0), fitting.clone());
        let crossing = spawn_part(&mut app, crossing, at(1000.0, 500.0), fitting.clone());
        let outside = spawn_part(&mut app, outside, at(1500.0, 500.0), fitting.clone());
        let member_outside = spawn_part(&mut app, member_outside, at(1500.0, 300.0), fitting.clone());
        let foreign = spawn_part(&mut app, foreign, at(1500.0, 700.0), fitting);
        app.update();
        app.update();
        assert_eq!(visibility_of(&app, outside), Visibility::Hidden);
        assert_eq!(visibility_of(&app, member_outside), Visibility::Hidden);
        for kept in [inside, crossing, foreign] {
            assert_eq!(visibility_of(&app, kept), Visibility::Inherited);
        }
        let outside_root = app.world().entity(outside).get::<ChildOf>().unwrap().parent();
        assert_eq!(
            app.world().entity(outside_root).get::<Visibility>(),
            Some(&Visibility::Visible),
            "根不动：eye 与隔离快照照旧"
        );
        let receipt = status(&app);
        assert_eq!(receipt.phase, RoomClipPhase::Ready);
        assert_eq!(receipt.parts_hidden, 2);

        app.world_mut().resource_mut::<View3d>().set_room_truncation(false);
        app.update();
        assert_eq!(visibility_of(&app, outside), Visibility::Inherited);
        assert_eq!(status(&app).parts_hidden, 0);
    }

    #[test]
    fn r124_registered_outside_and_multi_mesh_crossing_follow_physical_instance() {
        let mut app = test_app();
        let fitting = add_mesh(&mut app, part_box());
        let [bran, valve, other] = [11, 21, 22].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[bran], true);
        enrol(&mut app, &[valve, other], &[valve]);
        let outside = spawn_part(
            &mut app,
            valve,
            Vec3::new(1600., 500., 500.),
            fitting.clone(),
        );
        let crossing = spawn_part(
            &mut app,
            valve,
            Vec3::new(990., 500., 500.),
            fitting.clone(),
        );
        let root = app.world().get::<ChildOf>(crossing).unwrap().parent();
        let handle = spawn_part(&mut app, valve, Vec3::ZERO, fitting.clone());
        app.world_mut()
            .entity_mut(handle)
            .insert((ChildOf(root), Transform::from_xyz(300., 0., 0.)));
        let foreign = spawn_part(&mut app, other, Vec3::new(1600., 500., 500.), fitting);
        app.update();
        app.update();
        assert_eq!(visibility_of(&app, outside), Visibility::Hidden);
        for kept in [crossing, handle, foreign] {
            assert_eq!(visibility_of(&app, kept), Visibility::Inherited);
        }
        assert_eq!(status(&app).parts_hidden, 1);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(visibility_of(&app, outside), Visibility::Inherited);
    }

    #[test]
    fn r124_exact_isolation_restores_only_intersections_and_respects_user_hides() {
        let mut app = test_app();
        let fitting = add_mesh(&mut app, part_box());
        let [bran, member, inner, wall, outer, manual, foreign] =
            [11, 21, 22, 23, 24, 25, 26].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[bran], true);
        enrol(&mut app, &[member], &[member, inner, wall, outer, manual]);
        let mut filter = RoomIsolation::default();
        filter.reset(HashSet::from([bran, member]), false);
        let roots = [
            (member, 500.),
            (inner, 300.),
            (wall, 990.),
            (outer, 1400.),
            (manual, 400.),
            (foreign, 600.),
        ]
        .map(|(id, x)| {
            let mesh = spawn_part(&mut app, id, Vec3::new(x, 500., 500.), fitting.clone());
            app.world().get::<ChildOf>(mesh).unwrap().parent()
        });
        filter.set_manual(roots[4], false);
        app.world_mut().resource_mut::<View3d>().room_isolation = Some(filter);
        app.update();
        app.update();
        let shown = |app: &App| roots.map(|e| visibility_of(app, e) == Visibility::Visible);
        assert_eq!(shown(&app), [true, true, true, false, false, false]);
        assert_eq!(status(&app).route.revealed, 2);
        assert_eq!(status(&app).route.crossing, 1);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(shown(&app), [true, false, false, false, false, false]);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(true);
        app.update();
        assert_eq!(shown(&app), [true, true, true, false, false, false]);
        let extra = spawn_part(&mut app, foreign, Vec3::splat(500.), fitting);
        app.update();
        let extra_root = app.world().get::<ChildOf>(extra).unwrap().parent();
        assert_eq!(visibility_of(&app, extra_root), Visibility::Hidden);
    }

    #[test]
    fn r124_concavity_reload_and_invalid_mesh_do_not_leak_or_hide_foreign_parts() {
        let mut app = test_app();
        let fitting = add_mesh(&mut app, part_box());
        let [bran, part, invalid] = [11, 21, 22].map(RefU64::from);
        activate(&mut app, vec![l_room()], &[bran], true);
        enrol(&mut app, &[part], &[part, invalid]);
        let gap = spawn_part(
            &mut app,
            part,
            Vec3::new(1500., 1500., 500.),
            fitting.clone(),
        );
        let unknown = spawn_part(&mut app, invalid, Vec3::splat(4000.), Handle::default());
        app.update();
        app.update();
        assert_eq!(visibility_of(&app, gap), Visibility::Hidden);
        assert_eq!(visibility_of(&app, unknown), Visibility::Inherited);
        assert_eq!(status(&app).route.unknown, 1);
        app.world_mut()
            .entity_mut(unknown)
            .insert(Mesh3d(fitting.clone()));
        app.update();
        assert_eq!(visibility_of(&app, unknown), Visibility::Hidden);
        assert_eq!(status(&app).route.unknown, 0);
        app.world_mut()
            .entity_mut(unknown)
            .insert(Transform::from_xyz(-3500., -3500., -3500.));
        app.update();
        assert_eq!(visibility_of(&app, unknown), Visibility::Inherited);
        let old = app.world().get::<ChildOf>(gap).unwrap().parent();
        app.world_mut().entity_mut(old).despawn();
        let inside = spawn_part(&mut app, part, Vec3::splat(500.), fitting);
        app.update();
        assert_eq!(visibility_of(&app, inside), Visibility::Inherited);
        assert_eq!(status(&app).parts_hidden, 0);
        app.world_mut().resource_mut::<View3d>().clear_room_volume();
        app.update();
        assert!(
            app.world()
                .resource::<View3d>()
                .room_clip_status()
                .is_none()
        );
    }

    #[test]
    fn r124_view_commands_cover_all_switch_combinations_and_exit() {
        use crate::{DimensionMaterial, GridState, OrbitCamera, ViewCamera, apply_commands};
        use plant_ui::{IsolateMatching, ModelAction};
        let mut app = test_app();
        app.init_resource::<OrbitCamera>()
            .insert_resource(GridState {
                level: 1.,
                color: Color::WHITE,
                rebuild: false,
            })
            .insert_resource(DimensionMaterial(Handle::default()))
            .add_systems(Update, apply_commands.before(apply_room_clip_ops));
        app.world_mut().spawn((
            ViewCamera,
            Camera::default(),
            Projection::default(),
            Transform::default(),
        ));
        let fitting = add_mesh(&mut app, part_box());
        let [bran, member, crossing, outside, neighbour, manual] =
            [11, 21, 22, 23, 24, 25].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[bran], false);
        enrol(
            &mut app,
            &[member, manual],
            &[member, crossing, outside, manual],
        );
        let meshes = [
            (member, 300.),
            (crossing, 995.),
            (outside, 2000.),
            (neighbour, 1800.),
            (manual, 200.),
        ]
        .map(|(id, x)| spawn_part(&mut app, id, Vec3::new(x, 500., 500.), fitting.clone()));
        let roots = meshes.map(|e| app.world().get::<ChildOf>(e).unwrap().parent());
        let visible = |app: &App| {
            std::array::from_fn::<_, 5, _>(|i| {
                visibility_of(app, roots[i]) != Visibility::Hidden
                    && visibility_of(app, meshes[i]) != Visibility::Hidden
            })
        };
        let show = |app: &mut App, action| {
            app.world_mut().resource_mut::<View3d>().model(action);
            app.update();
        };
        let scope = || ModelAction::Isolate {
            refnos: vec![bran, member, crossing, outside, neighbour, manual],
            matching: IsolateMatching::RoomScope,
        };
        let exact = || ModelAction::Isolate {
            refnos: vec![bran, member, manual],
            matching: IsolateMatching::RoomExact,
        };
        show(
            &mut app,
            ModelAction::SetVisible {
                refnos: vec![manual],
                visible: false,
            },
        );
        show(&mut app, scope());
        assert_eq!(visible(&app), [true, true, true, true, false]);
        show(&mut app, exact());
        assert_eq!(visible(&app), [true, false, false, false, false]);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(true);
        app.update();
        assert_eq!(visible(&app), [true, true, false, false, false]);
        show(&mut app, scope());
        assert_eq!(visible(&app), [true, true, false, true, false]);
        show(
            &mut app,
            ModelAction::SetVisible {
                refnos: vec![crossing],
                visible: false,
            },
        );
        show(&mut app, exact());
        assert_eq!(visible(&app), [true, false, false, false, false]);
        app.world_mut().resource_mut::<View3d>().clear_room_volume();
        show(&mut app, ModelAction::ExitIsolate);
        assert_eq!(visible(&app), [true, false, true, true, false]);
        assert!(app.world().resource::<View3d>().room_isolation.is_none());
    }

    #[test]
    fn r124_mixed_line_layer_clips_by_generation_root_and_restores_exact_handle() {
        use crate::model_lines::{LineSources, ModelLinesLayer, build_model_lines_mesh};
        let mut app = test_app();
        app.add_systems(Update, sync_room_lines.after(advance_room_clip));
        let [bran, foreign] = [11, 12].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[bran], true);
        let mesh = add_mesh(
            &mut app,
            build_model_lines_mesh(&[
                500., 500., 500., 1500., 500., 500., 1100., 300., 500., 1500., 300., 500., 1600.,
                200., 500., 1700., 200., 500.,
            ])
            .unwrap(),
        );
        let layer = app
            .world_mut()
            .spawn((
                Mesh3d(mesh.clone()),
                Visibility::Hidden,
                ModelLinesLayer {
                    scope: foreign,
                    kind: plant_ui::LineKind::Centreline,
                },
                LineSources {
                    original: mesh.clone(),
                    ranges: vec![(bran, 0..4), (foreign, 4..6)],
                    clipped: None,
                },
            ))
            .id();
        app.update();
        app.update();
        let current = app.world().get::<Mesh3d>(layer).unwrap().0.clone();
        let vertices = app
            .world()
            .resource::<Assets<Mesh>>()
            .get(&current)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap();
        let VertexAttributeValues::Float32x3(v) = vertices else {
            panic!()
        };
        assert_eq!(v.len(), 4);
        assert_eq!(v[1][0], 1000.);
        assert_eq!(v[2][0], 1600.);
        assert_eq!(visibility_of(&app, layer), Visibility::Hidden);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(app.world().get::<Mesh3d>(layer).unwrap().0.id(), mesh.id());
    }

    #[test]
    fn r124_real_visibility_rays_follow_clipping_and_restoration() {
        use bevy::camera::visibility::VisibilityPlugin;
        use bevy::ecs::system::SystemState;
        use bevy::picking::mesh_picking::ray_cast::{
            MeshRayCast, MeshRayCastSettings, RayCastVisibility,
        };
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            TransformPlugin,
            bevy::mesh::MeshPlugin,
            VisibilityPlugin,
        ))
        .insert_resource(crate::blank_view())
        .init_resource::<RoomVolumeMaterials>()
        .insert_resource(SectionMaterial(Handle::default()))
        .init_resource::<RoomClip>()
        .add_systems(
            Update,
            (apply_room_clip_ops, advance_room_clip, sync_room_roots).chain(),
        );
        let [bran, inner, outer] = [11, 21, 22].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[bran], false);
        enrol(&mut app, &[inner, outer], &[inner, outer]);
        let fitting = add_mesh(&mut app, part_box());
        let kept = spawn_part(
            &mut app,
            inner,
            Vec3::new(400., 500., 500.),
            fitting.clone(),
        );
        let hidden = spawn_part(&mut app, outer, Vec3::new(1400., 500., 500.), fitting);
        let tube = add_mesh(&mut app, cylinder_v3());
        let line = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500., 200., 500.), Vec3::new(1500., 200., 500.)),
            tube,
            false,
        );
        app.update();
        app.update();
        let hit = |app: &mut App, target, x, y| {
            let mut state = SystemState::<MeshRayCast>::new(app.world_mut());
            let mut cast = state.get_mut(app.world_mut()).unwrap();
            let filter = |e| e == target;
            let hits = cast.cast_ray(
                Ray3d::new(Vec3::new(x, y, 1800.), Dir3::NEG_Z),
                &MeshRayCastSettings::default()
                    .with_visibility(RayCastVisibility::Visible)
                    .with_filter(&filter),
            );
            hits.first().map(|(_, h)| h.point.z)
        };
        for on in [false, true, false, true] {
            app.world_mut()
                .resource_mut::<View3d>()
                .set_room_truncation(on);
            app.update();
            app.update();
            assert_eq!(hit(&mut app, hidden, 1400., 500.).is_some(), !on);
            assert!((hit(&mut app, kept, 400., 500.).unwrap() - 550.).abs() < 0.01);
            assert_eq!(hit(&mut app, line, 1300., 200.).is_some(), !on);
            assert!(hit(&mut app, line, 700., 200.).is_some());
        }
    }

    #[test]
    fn r124_purple_cut_prevents_a_protruding_fitting_even_with_a_registered_endpoint() {
        let mut app = test_app();
        let [bran, first, last] = [11, 21, 22].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[bran], true);
        enrol(&mut app, &[first, last], &[first, last]);
        let fitting = add_mesh(&mut app, part_box());
        let second = spawn_part(&mut app, last, Vec3::new(1010., 500., 500.), fitting);
        let cyl = add_mesh(&mut app, cylinder_v3());
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::splat(500.), Vec3::new(1010., 500., 500.)),
            cyl,
            false,
        );
        let root = app.world().get::<ChildOf>(tube).unwrap().parent();
        app.world_mut()
            .entity_mut(root)
            .insert(TubeSegmentRoot(plant_ui::TubeSegment {
                from: first.to_string(),
                to: last.to_string(),
                ordinal: 0,
            }));
        app.update();
        app.update();
        assert_eq!(status(&app).cut, 1);
        assert_eq!(status(&app).route.stopped, 1);
        assert_eq!(visibility_of(&app, second), Visibility::Hidden);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(visibility_of(&app, second), Visibility::Inherited);
    }

    #[test]
    fn r124_reversed_mesh_axis_keeps_the_connected_end_not_the_far_fitting() {
        // AMS 的 TUBI 可以从 to 向 from 建网格，不能把局部最小 Z 当成 from。
        for reversed in [false, true] {
            let mut app = test_app();
            let [bran, first, last] = [11, 21, 22].map(RefU64::from);
            activate(&mut app, vec![room_box()], &[bran], true);
            enrol(&mut app, &[first, last], &[first, last]);
            let fitting = add_mesh(&mut app, part_box());
            let a = Vec3::new(30., 500., 500.);
            let b = Vec3::new(1020., 500., 500.);
            let connected = spawn_part(&mut app, first, a, fitting.clone());
            let beyond = spawn_part(&mut app, last, b, fitting);
            let cyl = add_mesh(&mut app, cylinder_v3());
            let pose = if reversed { tube_root(b, a) } else { tube_root(a, b) };
            let tube = spawn_tube(&mut app, bran, pose, cyl, false);
            let root = app.world().get::<ChildOf>(tube).unwrap().parent();
            app.world_mut()
                .entity_mut(root)
                .insert(TubeSegmentRoot(plant_ui::TubeSegment {
                    from: first.to_string(),
                    to: last.to_string(),
                    ordinal: 0,
                }));
            app.update();
            app.update();
            assert_eq!(status(&app).cut, 1);
            assert_eq!(visibility_of(&app, beyond), Visibility::Hidden, "reverse={reversed}");
            assert_ne!(visibility_of(&app, connected), Visibility::Hidden);
            app.world_mut().resource_mut::<View3d>().set_room_truncation(false);
            app.update();
            assert_eq!(visibility_of(&app, beyond), Visibility::Inherited);
        }
    }

    /// 直管件上只有一个端点留在房内。沿同一条分支，只留接在该端的最后一件，
    /// 不把更远的擦墙件带回来。局部管轴可与成员顺序相反。
    #[test]
    fn r124_baked_cut_keeps_only_the_fitting_on_its_connected_side() {
        for reversed in [false, true] {
            let mut app = test_app();
            let [outside, grazing, connected, duct, spacer, beyond] =
                [1, 7, 3, 6, 5, 4].map(RefU64::from);
            let route = [outside, grazing, connected, duct, spacer, beyond];
            activate_with(&mut app, vec![room_box()], &[], &[duct], true);
            enrol(&mut app, &route, &route);
            app.world_mut()
                .resource_mut::<RoomClip>()
                .active
                .as_mut()
                .unwrap()
                .route_paths
                .push(route.to_vec());

            let fitting = add_mesh(&mut app, part_box());
            let mut place = |id, y, z| {
                spawn_part(&mut app, id, Vec3::new(500., y, z), fitting.clone())
            };
            place(outside, -100., 650.);
            let far = place(grazing, -20., 750.);
            let near = place(connected, 25., 850.);
            let past = place(beyond, 25., 1030.);
            let mesh = add_mesh(&mut app, prism_mesh(
                &[[-30., -30.], [30., -30.], [30., 30.], [-30., 30.]],
                0.,
                120.,
            ));
            let root = if reversed {
                Transform::from_xyz(500., 25., 1020.)
                    .with_rotation(Quat::from_rotation_x(std::f32::consts::PI))
            } else {
                Transform::from_xyz(500., 25., 900.)
            };
            spawn_body(&mut app, duct, root, mesh, TubeBody::component(Transform::IDENTITY, root));
            for on in [true, false, true] {
                app.world_mut().resource_mut::<View3d>().set_room_truncation(on);
                app.update();
                app.update();
                assert_ne!(visibility_of(&app, near), Visibility::Hidden, "reverse={reversed}");
                assert_eq!(visibility_of(&app, far) == Visibility::Hidden, on);
                assert_eq!(visibility_of(&app, past) == Visibility::Hidden, on);
                assert_eq!(extras(&mut app), (0, usize::from(on)));
            }
        }
    }

    #[test]
    fn r124_stop_at_first_contact_and_resume_only_after_reentering() {
        let mut app = test_app();
        let fitting = add_mesh(&mut app, part_box());
        let ids = [50, 10, 2, 80, 33, 1, 15].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[RefU64(11)], true);
        enrol(&mut app, &ids, &ids);
        app.world_mut()
            .resource_mut::<RoomClip>()
            .active
            .as_mut()
            .unwrap()
            .route_paths
            .push(ids.to_vec());
        let positions = [500., 992., 1048., 1500., 1049., 1001., 600.];
        let children = std::array::from_fn::<_, 7, _>(|i| {
            spawn_part(
                &mut app,
                ids[i],
                Vec3::new(positions[i], 100. + i as f32 * 100., 500.),
                fitting.clone(),
            )
        });
        app.update();
        app.update();
        let drawn = |app: &App| {
            children.map(|e| {
                let root = app.world().get::<ChildOf>(e).unwrap().parent();
                visibility_of(app, e) != Visibility::Hidden
                    && visibility_of(app, root) != Visibility::Hidden
            })
        };
        assert_eq!(drawn(&app), [true, true, false, false, false, true, true]);
        assert_eq!(
            (status(&app).route.crossing, status(&app).route.stopped),
            (2, 2)
        );
        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(drawn(&app), [true; 7]);
    }

    #[test]
    fn r124_valves_on_the_same_branch_straddle_the_ceiling_differently() {
        // A simplified reproduction of the two measured valve envelopes, not a model fixture.
        let mut app = test_app();
        let room = prism_mesh(
            &[[0., 7000.], [2000., 7000.], [2000., 9000.], [0., 9000.]],
            3080.,
            6400.,
        );
        let valve = add_mesh(
            &mut app,
            prism_mesh(
                &[[765., 7898.], [841., 7898.], [841., 8077.], [765., 8077.]],
                -43.1,
                43.1,
            ),
        );
        let [bran, lower, upper] =
            [104748, 104761, 104763].map(|n| RefU64::from_two_nums(24381, n));
        activate(&mut app, vec![room], &[bran], true);
        enrol(&mut app, &[upper], &[lower, upper]);
        let lower = spawn_part(&mut app, lower, Vec3::Z * 6432.85, valve.clone());
        let upper = spawn_part(&mut app, upper, Vec3::Z * 6632.85, valve);
        app.update();
        app.update();
        assert_eq!(visibility_of(&app, lower), Visibility::Inherited);
        assert_eq!(visibility_of(&app, upper), Visibility::Hidden);
        assert_eq!(
            (status(&app).route.crossing, status(&app).parts_hidden),
            (1, 1)
        );
    }


    #[test]
    fn r124_crossing_without_inside_box_corners_or_centre_line_is_kept() {
        let mut app = test_app();
        // The long X axis misses the room at y=1100; both ends span well beyond the walls.
        let fitting = add_mesh(
            &mut app,
            prism_mesh(
                &[
                    [-1600., -200.],
                    [1600., -200.],
                    [1600., 200.],
                    [-1600., 200.],
                ],
                -30.,
                30.,
            ),
        );
        let [bran, valve] = [11, 21].map(RefU64::from);
        activate(&mut app, vec![room_box()], &[bran], true);
        enrol(&mut app, &[], &[valve]);
        let crossing = spawn_part(&mut app, valve, Vec3::new(500., 1100., 500.), fitting);
        app.update();
        app.update();
        assert_eq!(visibility_of(&app, crossing), Visibility::Inherited);
    }

    /// 直段两端的构件有一头在册：这根分支没被点名、自己也不在册，它的直段照样截。两头都不在册的不碰。
    #[test]
    fn a_tube_touching_a_member_fitting_makes_its_branch_a_target() {
        let (bran, other, elbo) = (RefU64::from(11), RefU64::from(12), RefU64::from(21));
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        activate(&mut app, vec![room_box()], &[], true);
        enrol(&mut app, &[elbo], &[]);
        let identify = |app: &mut App, tube: Entity, from: RefU64, to: RefU64| {
            let root = app.world().entity(tube).get::<ChildOf>().unwrap().parent();
            app.world_mut()
                .entity_mut(root)
                .insert(TubeSegmentRoot(plant_ui::TubeSegment {
                    ordinal: 0,
                    from: from.to_string(),
                    to: to.to_string(),
                }));
        };
        let adopted = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder.clone(),
            false,
        );
        identify(&mut app, adopted, elbo, RefU64::from(31));
        let stranger = spawn_tube(
            &mut app,
            other,
            tube_root(Vec3::new(500.0, 700.0, 500.0), Vec3::new(1500.0, 700.0, 500.0)),
            cylinder,
            false,
        );
        identify(&mut app, stranger, RefU64::from(32), RefU64::from(33));
        app.update();
        app.update();
        let kept = transform_of(&app, adopted);
        assert!((kept.scale.z - 0.5).abs() < 1e-6, "{kept:?}");
        assert_eq!(transform_of(&app, stranger), Transform::IDENTITY);
        assert_eq!(status(&app).cut, 1);
    }

    /// 这个子实体此刻挂着的网格在自己局部系里的包围盒。
    fn mesh_bounds(app: &App, entity: Entity) -> (Vec3, Vec3) {
        let handle = &app.world().entity(entity).get::<Mesh3d>().unwrap().0;
        let mesh = app.world().resource::<Assets<Mesh>>().get(handle).unwrap();
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("网格没有顶点");
        };
        local_bounds(positions).unwrap()
    }

    /// 把两份三角网并成一份：顶点接在后面，索引顺移。
    fn merged(a: Mesh, b: Mesh) -> Mesh {
        let (mut points, mut indices) = triangles_of(&a).unwrap();
        let (more, more_indices) = triangles_of(&b).unwrap();
        let shift = points.len() as u32;
        points.extend(more);
        indices.extend(more_indices.into_iter().map(|index| index + shift));
        let positions: Vec<[f32; 3]> = points.into_iter().map(|point| point.to_array()).collect();
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
            .with_inserted_indices(Indices::U32(indices))
    }

    /// 带法兰的风管直段：管身 x ∈ [0, length]、100 见方，起点一圈 60 厚、140 见方的法兰。法兰的顶点落在
    /// x = 60 处，哪根轴都不是棱柱。
    fn flanged_duct(length: f32) -> Mesh {
        let square = |half: f32| [[-half, -half], [half, -half], [half, half], [-half, half]];
        merged(
            turned(prism_mesh(&square(50.0), 0.0, length), 0),
            turned(prism_mesh(&square(70.0), 0.0, 60.0), 0),
        )
    }

    /// 一刀留下的三角形都在区间里，刀口上的截点都在刀面上；区间盖住整份网格时一个截点都没有；区间在网格
    /// 之外时什么都不剩。
    #[test]
    fn slicing_keeps_what_lies_between_the_two_planes() {
        let duct = flanged_duct(1000.0);
        let slice = slice_mesh(&duct, 0, 30.0, 500.0).unwrap();
        assert!(slice.positions.len().is_multiple_of(3) && !slice.positions.is_empty());
        assert!(slice.positions.iter().all(|p| p[0] >= 30.0 - 1e-4 && p[0] <= 500.0 + 1e-4));
        assert_eq!(slice.positions.len(), slice.normals.len());
        assert!(!slice.cuts[0].is_empty() && slice.cuts[0].iter().all(|p| p.x == 30.0));
        assert!(!slice.cuts[1].is_empty() && slice.cuts[1].iter().all(|p| p.x == 500.0));
        // 下刀处还在法兰里：截点外沿是法兰的 70，不是管身的 50。
        let reach = slice.cuts[0].iter().map(|p| p.y.abs()).fold(0.0, f32::max);
        assert!((reach - 70.0).abs() < 1e-4, "{reach}");
        let whole = slice_mesh(&duct, 0, -1.0, 1001.0).unwrap();
        assert!(whole.cuts.iter().all(Vec::is_empty));
        assert!(slice_mesh(&duct, 0, 2000.0, 3000.0).is_none());
    }

    /// 断口是截点的凸包，正反两面：四个角点（外加重复点与边上的点）给两片三角×两面；共线的点没有断口。
    #[test]
    fn a_cap_is_the_convex_hull_of_the_cut_points() {
        let at = |y: f32, z: f32| Vec3::new(500.0, y, z);
        let points = [
            at(-50.0, -50.0),
            at(50.0, -50.0),
            at(50.0, 50.0),
            at(-50.0, 50.0),
            at(50.0, 50.0),
            at(0.0, -50.0),
        ];
        let cap = cap_mesh(&points, 0).unwrap();
        let Some(VertexAttributeValues::Float32x3(positions)) =
            cap.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("断口没有顶点");
        };
        assert_eq!(positions.len(), 12);
        assert!(positions.iter().all(|p| p[0] == 500.0));
        let (min, max) = local_bounds(positions).unwrap();
        assert_eq!((min.y, min.z, max.y, max.z), (-50.0, -50.0, 50.0, 50.0));
        assert!(cap_mesh(&[at(0.0, 0.0), at(1.0, 1.0), at(2.0, 2.0)], 0).is_none());
        assert!(cap_mesh(&[], 0).is_none());
    }

    /// 带法兰的风管直段穿墙：哪根轴都不是棱柱，按最长的那根真切网格。墙内那一截留着（法兰没被压扁），
    /// 刀口一片断口；关掉截断，原来的网格换回来。
    #[test]
    fn a_flanged_duct_is_cut_through_its_mesh_and_restored() {
        let strt = RefU64::from(51);
        let mut app = test_app();
        let duct = add_mesh(&mut app, flanged_duct(1000.0));
        activate_with(&mut app, vec![room_box()], &[], &[strt], true);
        let piece = spawn_component(&mut app, strt, Vec3::new(500.0, 300.0, 500.0), duct.clone());
        app.update();
        app.update();
        let receipt = status(&app);
        assert_eq!(
            (receipt.cut, receipt.hidden, receipt.whole, receipt.skipped),
            (1, 0, 0, 0)
        );
        assert_eq!(transform_of(&app, piece), Transform::IDENTITY, "变换不动，切的是网格");
        let (min, max) = mesh_bounds(&app, piece);
        assert!((max.x - 500.0).abs() < 1e-3, "墙在局部 x = 500 处：{max:?}");
        assert!((min.y + 70.0).abs() < 1e-3, "法兰还是 70 宽：{min:?}");
        assert_eq!(extras(&mut app), (0, 1), "一截、一片断口");

        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(app.world().entity(piece).get::<Mesh3d>().unwrap().0, duct);
        assert_eq!(extras(&mut app), (0, 0));
    }

    /// 数据层没给路由成员时，按端点补回，同样按位置定去留。
    #[test]
    fn the_fittings_at_a_target_tube_ends_are_placed_by_position() {
        let (bran, inner, outer) = (RefU64::from(11), RefU64::from(21), RefU64::from(22));
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        let fitting = add_mesh(&mut app, part_box());
        activate(&mut app, vec![room_box()], &[bran], true);
        enrol(&mut app, &[inner], &[]);
        let tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder,
            false,
        );
        let tube_root_entity = app.world().entity(tube).get::<ChildOf>().unwrap().parent();
        app.world_mut()
            .entity_mut(tube_root_entity)
            .insert(TubeSegmentRoot(plant_ui::TubeSegment {
                ordinal: 0,
                from: inner.to_string(),
                to: outer.to_string(),
            }));
        let inner = spawn_part(&mut app, inner, Vec3::new(450.0, 500.0, 500.0), fitting.clone());
        let outer = spawn_part(&mut app, outer, Vec3::new(1550.0, 500.0, 500.0), fitting);
        app.update();
        app.update();
        assert_eq!(visibility_of(&app, outer), Visibility::Hidden);
        assert_eq!(visibility_of(&app, inner), Visibility::Inherited);
        assert_eq!(status(&app).parts_hidden, 1);
    }

    #[test]
    fn out_of_room_straight_components_on_a_branch_are_hidden_and_restored() {
        let (bran, outer_ctstra) = (RefU64::from(11), RefU64::from(52));
        let mut app = test_app();
        let duct = add_mesh(&mut app, ftub_box(1000.0));
        activate(&mut app, vec![room_box()], &[bran], true);
        enrol(&mut app, &[], &[outer_ctstra]);
        let piece = spawn_component(&mut app, outer_ctstra, Vec3::new(1500.0, 500.0, 500.0), duct);
        app.update();
        app.update();
        assert_eq!(visibility_of(&app, piece), Visibility::Hidden);

        app.world_mut()
            .resource_mut::<View3d>()
            .set_room_truncation(false);
        app.update();
        assert_eq!(visibility_of(&app, piece), Visibility::Inherited);
    }

    #[test]
    fn incremental_segment_adopts_branch_and_hides_earlier_loaded_fitting_and_tube() {
        let (bran, member_end, outside_end) =
            (RefU64::from(11), RefU64::from(21), RefU64::from(22));
        let mut app = test_app();
        let cylinder = add_mesh(&mut app, cylinder_v3());
        let fitting = add_mesh(&mut app, part_box());
        activate(&mut app, vec![room_box()], &[], true);
        enrol(&mut app, &[member_end], &[]);
        app.update();
        app.update();

        let attach_ends = |app: &mut App, tube: Entity, from: RefU64, to: RefU64| {
            let root = app.world().entity(tube).get::<ChildOf>().unwrap().parent();
            app.world_mut()
                .entity_mut(root)
                .insert(TubeSegmentRoot(plant_ui::TubeSegment {
                    ordinal: 0,
                    from: from.to_string(),
                    to: to.to_string(),
                }));
        };
        let far_tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(500.0, 500.0, 500.0), Vec3::new(1500.0, 500.0, 500.0)),
            cylinder.clone(),
            false,
        );
        attach_ends(&mut app, far_tube, RefU64::from(31), outside_end);
        let outside_fitting =
            spawn_part(&mut app, outside_end, Vec3::new(1550.0, 500.0, 500.0), fitting);
        app.update();
        assert_eq!(transform_of(&app, far_tube), Transform::IDENTITY);
        assert_eq!(visibility_of(&app, outside_fitting), Visibility::Inherited);

        let touching_tube = spawn_tube(
            &mut app,
            bran,
            tube_root(Vec3::new(200.0, 500.0, 500.0), Vec3::new(400.0, 500.0, 500.0)),
            cylinder,
            false,
        );
        attach_ends(&mut app, touching_tube, member_end, RefU64::from(31));
        app.update();
        assert!((transform_of(&app, far_tube).scale.z - 0.5).abs() < 1e-6);
        assert_eq!(visibility_of(&app, outside_fitting), Visibility::Hidden);
    }

    #[test]
    fn slice_mesh_ignores_out_of_bounds_triangle_indices() {
        let mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [0.0, 100.0, 0.0]],
            )
            .with_inserted_indices(Indices::U32(vec![0, 1, 2, 0, 1, 99]));
        let slice = slice_mesh(&mesh, 0, 20.0, f32::INFINITY).unwrap();
        assert_eq!(slice.positions.len(), 3);
    }

    #[test]
    fn slice_preserves_uncut_end_face_under_f32_rounding() {
        let square = [[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]];
        let body = turned(prism_mesh(&square, -1000.3_f32, 0.1_f32), 0);
        let flange = turned(prism_mesh(&[[-70.0, -70.0], [70.0, -70.0], [70.0, 70.0], [-70.0, 70.0]], -1000.3_f32, -940.0_f32), 0);
        let combined = merged(body, flange);

        let mut app = test_app();
        let strt = RefU64::from(53);
        let handle = add_mesh(&mut app, combined);
        activate_with(&mut app, vec![room_box()], &[], &[strt], true);
        let piece = spawn_component(
            &mut app,
            strt,
            Vec3::new(500.0, 500.0, 500.0),
            handle.clone(),
        );
        app.update();
        app.update();
        assert_eq!(status(&app).cut, 1);
        assert_ne!(app.world().entity(piece).get::<Mesh3d>().unwrap().0, handle);
        let (_, max) = mesh_bounds(&app, piece);
        assert!(
            (max.x - 0.1_f32).abs() < 1e-6,
            "未截端面 x = 0.1 应完整保留，实际 {max:?}"
        );
    }
}
