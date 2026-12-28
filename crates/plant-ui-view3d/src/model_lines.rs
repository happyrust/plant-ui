//! E3D 3D 线框图层（2026-11-27 全链路线框计划 Phase 4 Task 4.2）。
//!
//! 按 `(scope, LineKind)` 合批生成单个 `PrimitiveTopology::LineList` `Mesh`，挂在世界原点经
//! `scene_transform()`（0.01 缩放 + Z-up → Y-up）与实体几何严格对齐：
//! - 31,618 条轴网线仅 1 个 Draw Call；
//! - 复用无光照 `StandardMaterial`（PBR 与 E3D 外观一致），`NotShadowCaster` + `NotShadowReceiver`；
//! - 不挂 `ModelPickTarget`（天然不参与射线拾取、框选或高亮）；
//! - 显隐由 `LineLayerVisibility.is_visible(kind) && !hidden_scopes.contains(&scope)` 决定，
//!   与模型树眼睛与清理生命周期同步。

use std::collections::{BTreeMap, HashMap, HashSet};

use aios_core::RefU64;
use bevy::asset::RenderAssetUsages;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::render::mesh::PrimitiveTopology;
use plant_ui::{LineKind, LineLayerVisibility, ModelLineBatch};

use crate::{View3d, fallback_line_material, scene_transform};

/// 一条交付给三维视口的 3D 线框图层指令。
#[derive(Debug, Clone)]
pub enum ModelLinesOp {
    /// 替换单个树范围（`scope`）下的全部 3D 线框批（空列表 = 撤掉该范围的线框）。
    SetScope {
        scope: RefU64,
        batches: Vec<ModelLineBatch>,
    },
    /// 整场重装（`Replace` / 取回工作）：清空全部旧线框层并替换为新一批。
    ReplaceAll(Vec<(RefU64, Vec<ModelLineBatch>)>),
    /// 同步树范围的显隐方向（点眼睛 / `HideAll` / `ShowAll`）。
    SetScopesVisible { scopes: Vec<RefU64>, visible: bool },
    /// 全局隐藏或恢复所有已加载范围的线框（随 `HideAll` / `ShowAll`）。
    SetAllScopesVisible(bool),
    /// 卸载指定树范围的线框实体（随清理模型 / 节点消失）。
    ClearScopes(Vec<RefU64>),
    /// 切换某一语义图层分类的全局显隐开关（轴网 / 辅助线 / 等高线 / 节点 / 中心线）。
    SetKindVisible { kind: LineKind, visible: bool },
}

#[derive(Component, Clone, Copy)]
pub(crate) struct ModelLinesLayer {
    pub(crate) scope: RefU64,
    pub(crate) kind: LineKind,
}

/// Immutable PML1 group boundaries within the merged mesh. The display scope
/// is not necessarily the generation root; never clip all lines in a mixed scope.
#[derive(Component)]
pub(super) struct LineSources {
    pub original: Handle<Mesh>,
    pub ranges: Vec<(RefU64, std::ops::Range<usize>)>,
    pub clipped: Option<(u64, usize, u64)>,
}

#[derive(Resource)]
pub(crate) struct ModelLinesMaterials {
    by_kind: [Handle<StandardMaterial>; 5],
}

impl ModelLinesMaterials {
    fn handle(&self, kind: LineKind) -> Handle<StandardMaterial> {
        self.by_kind[kind.code() as usize].clone()
    }
}

#[derive(Resource, Default)]
pub(crate) struct ModelLinesState {
    pub(crate) visibility: LineLayerVisibility,
    pub(crate) hidden_scopes: HashSet<RefU64>,
}

impl ModelLinesState {
    fn entity_visibility(&self, scope: RefU64, kind: LineKind) -> Visibility {
        if self.visibility.is_visible(kind) && !self.hidden_scopes.contains(&scope) {
            Visibility::Visible
        } else {
            Visibility::Hidden
        }
    }
}

pub(crate) fn setup_model_lines(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let by_kind = LineKind::ALL.map(|kind| {
        let [r, g, b, _] = kind.rgba();
        materials.add(fallback_line_material(Color::srgb_u8(r, g, b)))
    });
    commands.insert_resource(ModelLinesMaterials { by_kind });
    commands.init_resource::<ModelLinesState>();
}

/// 将扁平世界系毫米线段端点（`[x0, y0, z0, x1, y1, z1, ...]`）合批成单个 `LineList` `Mesh`。
/// 非有限坐标线段会被安全滤除；没有任何有效线段时返回 `None`。
pub fn build_model_lines_mesh(points: &[f32]) -> Option<Mesh> {
    if points.len() < 6 {
        return None;
    }
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity((points.len() / 6) * 2);
    for seg in points.as_chunks::<6>().0 {
        if !seg.iter().all(|v| v.is_finite()) {
            continue;
        }
        positions.push([seg[0], seg[1], seg[2]]);
        positions.push([seg[3], seg[4], seg[5]]);
    }
    if positions.is_empty() {
        return None;
    }
    let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
    let mut mesh = Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    Some(mesh)
}

/// 按 `LineKind` 聚合同一范围下的多组 `ModelLineBatch`，保证每 `(scope, kind)` 最多 1 个 Draw Call。
pub fn merge_batches_by_kind(batches: &[ModelLineBatch]) -> BTreeMap<LineKind, Vec<f32>> {
    let mut merged: BTreeMap<LineKind, Vec<f32>> = BTreeMap::new();
    for batch in batches {
        if batch.points.len() < 6 {
            continue;
        }
        merged
            .entry(batch.kind)
            .or_default()
            .extend_from_slice(&batch.points[..batch.points.len() / 6 * 6]);
    }
    merged
}

pub(crate) fn apply_model_lines_ops(
    mut commands: Commands,
    mut view: ResMut<View3d>,
    mut meshes: ResMut<Assets<Mesh>>,
    materials: Res<ModelLinesMaterials>,
    mut state: ResMut<ModelLinesState>,
    mut layers: Query<(Entity, &ModelLinesLayer, &mut Visibility)>,
) {
    if view.model_line_ops.is_empty() {
        return;
    }
    let mut existing: HashMap<(RefU64, LineKind), Entity> = HashMap::new();
    for (entity, layer, _) in &layers {
        existing.insert((layer.scope, layer.kind), entity);
    }

    let despawn_scope = |commands: &mut Commands,
                         existing: &mut HashMap<(RefU64, LineKind), Entity>,
                         scope: RefU64| {
        for kind in LineKind::ALL {
            if let Some(entity) = existing.remove(&(scope, kind)) {
                commands.entity(entity).despawn();
            }
        }
    };

    let spawn_scope = |commands: &mut Commands,
                       meshes: &mut Assets<Mesh>,
                       materials: &ModelLinesMaterials,
                       state: &ModelLinesState,
                       existing: &mut HashMap<(RefU64, LineKind), Entity>,
                       scope: RefU64,
                       batches: &[ModelLineBatch]| {
        despawn_scope(commands, existing, scope);
        for (kind, points) in merge_batches_by_kind(batches) {
            let Some(mesh) = build_model_lines_mesh(&points) else {
                continue;
            };
            let handle = meshes.add(mesh);
            let mut cursor = 0;
            let ranges = batches
                .iter()
                .filter(|b| b.kind == kind)
                .filter_map(|b| {
                    let count = b
                        .points
                        .chunks_exact(6)
                        .filter(|s| s.iter().all(|v| v.is_finite()))
                        .count()
                        * 2;
                    let start = cursor;
                    cursor += count;
                    (count != 0).then_some((b.root, start..cursor))
                })
                .collect();
            let vis = state.entity_visibility(scope, kind);
            let entity = commands
                .spawn((
                    Mesh3d(handle.clone()),
                    LineSources {
                        original: handle,
                        ranges,
                        clipped: None,
                    },
                    MeshMaterial3d(materials.handle(kind)),
                    scene_transform(),
                    vis,
                    ModelLinesLayer { scope, kind },
                    NotShadowCaster,
                    NotShadowReceiver,
                ))
                .id();
            existing.insert((scope, kind), entity);
        }
    };

    let mut visibility_dirty = false;
    while let Some(op) = view.model_line_ops.pop_front() {
        match op {
            ModelLinesOp::SetScope { scope, batches } => {
                spawn_scope(
                    &mut commands,
                    &mut meshes,
                    &materials,
                    &state,
                    &mut existing,
                    scope,
                    &batches,
                );
            }
            ModelLinesOp::ReplaceAll(entries) => {
                for (_, entity) in existing.drain() {
                    commands.entity(entity).despawn();
                }
                state.hidden_scopes.clear();
                for (scope, batches) in entries {
                    spawn_scope(
                        &mut commands,
                        &mut meshes,
                        &materials,
                        &state,
                        &mut existing,
                        scope,
                        &batches,
                    );
                }
            }
            ModelLinesOp::SetScopesVisible { scopes, visible } => {
                for scope in scopes {
                    if visible {
                        state.hidden_scopes.remove(&scope);
                    } else {
                        state.hidden_scopes.insert(scope);
                    }
                }
                visibility_dirty = true;
            }
            ModelLinesOp::SetAllScopesVisible(visible) => {
                if visible {
                    state.hidden_scopes.clear();
                } else {
                    for (scope, _) in existing.keys() {
                        state.hidden_scopes.insert(*scope);
                    }
                }
                visibility_dirty = true;
            }
            ModelLinesOp::ClearScopes(scopes) => {
                for scope in scopes {
                    state.hidden_scopes.remove(&scope);
                    despawn_scope(&mut commands, &mut existing, scope);
                }
            }
            ModelLinesOp::SetKindVisible { kind, visible } => {
                state.visibility.set_visible(kind, visible);
                visibility_dirty = true;
            }
        }
    }

    if visibility_dirty {
        for (entity, layer, mut vis) in &mut layers {
            if existing.get(&(layer.scope, layer.kind)) == Some(&entity) {
                *vis = state.entity_visibility(layer.scope, layer.kind);
            }
        }
        // 同一帧新 spawn 的实体不在 `layers` Query 里，用命令补设最终可见性。
        for (&(scope, kind), &entity) in &existing {
            commands
                .entity(entity)
                .insert(state.entity_visibility(scope, kind));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::mesh::VertexAttributeValues;

    #[test]
    fn model_lines_merge_by_kind_and_build_single_line_list_mesh() {
        let b1 = ModelLineBatch {
            root: RefU64(1),
            dbnum: 251007,
            kind: LineKind::Grid,
            entry_count: 1,
            segment_count: 1,
            world_bounds: [[0.0; 3], [1000.0, 0.0, 0.0]],
            points: vec![0.0, 0.0, 0.0, 1000.0, 0.0, 0.0],
        };
        let b2 = ModelLineBatch {
            root: RefU64(2),
            dbnum: 251007,
            kind: LineKind::Grid,
            entry_count: 1,
            segment_count: 2,
            world_bounds: [[0.0; 3], [0.0, 500.0, 0.0]],
            points: vec![
                0.0,
                0.0,
                0.0,
                0.0,
                500.0,
                0.0,
                f32::NAN,
                0.0,
                0.0,
                1.0,
                1.0,
                1.0,
            ],
        };
        let merged = merge_batches_by_kind(&[b1, b2]);
        assert_eq!(merged.len(), 1);
        let mesh = build_model_lines_mesh(&merged[&LineKind::Grid]).expect("valid LineList mesh");
        assert_eq!(mesh.primitive_topology(), PrimitiveTopology::LineList);
        let Some(VertexAttributeValues::Float32x3(pos)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing Float32x3 positions");
        };
        assert_eq!(pos.len(), 4, "非有限段应被剔除，保留 2 段 4 顶点");
        assert_eq!(pos[0], [0.0, 0.0, 0.0]);
        assert_eq!(pos[1], [1000.0, 0.0, 0.0]);
        assert_eq!(pos[2], [0.0, 0.0, 0.0]);
        assert_eq!(pos[3], [0.0, 500.0, 0.0]);
        assert!(build_model_lines_mesh(&[]).is_none());
    }

    #[test]
    fn line_layer_state_combines_kind_toggle_and_scope_visibility() {
        let mut state = ModelLinesState::default();
        let scope = RefU64(42);
        assert_eq!(
            state.entity_visibility(scope, LineKind::Grid),
            Visibility::Visible
        );
        assert_eq!(
            state.entity_visibility(scope, LineKind::Centreline),
            Visibility::Hidden
        );
        state.hidden_scopes.insert(scope);
        assert_eq!(
            state.entity_visibility(scope, LineKind::Grid),
            Visibility::Hidden
        );
        state.hidden_scopes.remove(&scope);
        state.visibility.set_visible(LineKind::Centreline, true);
        assert_eq!(
            state.entity_visibility(scope, LineKind::Centreline),
            Visibility::Visible
        );
    }

    /// 只挂线框层两个系统的最小应用。
    fn lines_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .insert_resource(Assets::<StandardMaterial>::default())
            .insert_resource(crate::blank_view())
            .add_systems(Startup, setup_model_lines)
            .add_systems(Update, apply_model_lines_ops);
        app
    }

    /// `scope` 名下一批 `kind` 类的线，一段。
    fn batch(scope: RefU64, kind: LineKind) -> ModelLineBatch {
        ModelLineBatch {
            root: scope,
            dbnum: 251007,
            kind,
            entry_count: 1,
            segment_count: 1,
            world_bounds: [[0.0; 3], [1000.0, 0.0, 0.0]],
            points: vec![0.0, 0.0, 0.0, 1000.0, 0.0, 0.0],
        }
    }

    /// 眼下有哪些线框实体：`(范围, 分类, 显隐, 网格的顶点数)`，按范围、分类排好。
    fn layers(app: &mut App) -> Vec<(u64, LineKind, Visibility, usize)> {
        let mut query = app
            .world_mut()
            .query::<(&ModelLinesLayer, &Visibility, &Mesh3d)>();
        let world = app.world();
        let meshes = world.resource::<Assets<Mesh>>();
        let mut found: Vec<_> = query
            .iter(world)
            .map(|(layer, visibility, mesh)| {
                let vertices = meshes.get(&mesh.0).map_or(0, Mesh::count_vertices);
                (layer.scope.0, layer.kind, *visibility, vertices)
            })
            .collect();
        found.sort_by_key(|&(scope, kind, ..)| (scope, kind));
        found
    }

    /// 把一条指令交给视口，再跑一帧。
    fn run(app: &mut App, op: ModelLinesOp) {
        app.world_mut()
            .resource_mut::<View3d>()
            .push_model_lines_op(op);
        app.update();
    }

    /// 两个系统在应用里真跑一遍：每个 `(范围, 分类)` 一个实体，同类的批合进一张网格；分类开关与范围显隐
    /// 落到 `Visibility` 上，同一帧里刚生成的实体也算；撤掉范围，实体跟着没。
    #[test]
    fn ops_run_as_systems_keep_one_layer_per_scope_and_kind() {
        use LineKind::{Centreline, Grid, Terrain};
        use Visibility::{Hidden, Visible};
        let (a, b) = (RefU64(7), RefU64(9));
        let mut app = lines_app();

        // 整场装入：a 有两批轴网（合成一张 4 个顶点的网格）和一批中心线（这一类默认关），b 有一批等高线。
        run(
            &mut app,
            ModelLinesOp::ReplaceAll(vec![
                (
                    a,
                    vec![batch(a, Grid), batch(a, Grid), batch(a, Centreline)],
                ),
                (b, vec![batch(b, Terrain)]),
            ]),
        );
        assert_eq!(
            layers(&mut app),
            vec![
                (7, Grid, Visible, 4),
                (7, Centreline, Hidden, 2),
                (9, Terrain, Visible, 2)
            ]
        );

        // 打开中心线这一类。
        run(
            &mut app,
            ModelLinesOp::SetKindVisible {
                kind: Centreline,
                visible: true,
            },
        );
        assert_eq!(layers(&mut app)[1], (7, Centreline, Visible, 2));

        // 藏起 a 这个范围：它的两层都藏，b 不动。
        run(
            &mut app,
            ModelLinesOp::SetScopesVisible {
                scopes: vec![a],
                visible: false,
            },
        );
        let shown = |app: &mut App| -> Vec<Visibility> {
            layers(app).into_iter().map(|layer| layer.2).collect()
        };
        assert_eq!(shown(&mut app), vec![Hidden, Hidden, Visible]);

        // 全部隐藏，再全部显示。
        run(&mut app, ModelLinesOp::SetAllScopesVisible(false));
        assert_eq!(shown(&mut app), vec![Hidden; 3]);
        run(&mut app, ModelLinesOp::SetAllScopesVisible(true));
        assert_eq!(shown(&mut app), vec![Visible; 3]);

        // 同一帧里先换掉 b 的线、再关掉等高线这一类：刚生成的那个实体也得是藏着的。
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.push_model_lines_op(ModelLinesOp::SetScope {
                scope: b,
                batches: vec![batch(b, Terrain), batch(b, Terrain)],
            });
            view.push_model_lines_op(ModelLinesOp::SetKindVisible {
                kind: Terrain,
                visible: false,
            });
        }
        app.update();
        assert_eq!(layers(&mut app)[2], (9, Terrain, Hidden, 4));

        // 撤掉 a；b 换成空的一批也等于撤掉。
        run(&mut app, ModelLinesOp::ClearScopes(vec![a]));
        assert_eq!(layers(&mut app).len(), 1);
        run(
            &mut app,
            ModelLinesOp::SetScope {
                scope: b,
                batches: Vec::new(),
            },
        );
        assert!(layers(&mut app).is_empty());
    }
}
