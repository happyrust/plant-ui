//! 三维视口的空闲停画：场景这一帧没变，就把离屏相机关掉（`Camera::is_active = false`），整条渲染链
//! （prepass、主通道、E3D 后处理）都不跑；离屏图保留上一帧的内容，egui 照常把它铺到视口上。
//!
//! 不走 winit 的被动刷新：数据桥的轮询按 Bevy 帧数计时，主循环一降频，它们就会拖长、后台结果也唤不醒
//! 主循环。这里只停三维这一路，Update 与 UI 仍按原帧率走。
//!
//! 「变了」的判据都在 [`SceneChanges`] 与 [`gate_viewport_render`] 里，任一项成立就画，之后再补画
//! [`SETTLE_FRAMES`] 帧，用来盖住异步编译的管线、GPU 资产上传和流水线渲染慢一拍的滞后。
//! `PLANT_UI_IDLE_RENDER=0` 关掉闸门（永远画），排查画面问题时用。

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bevy::anti_alias::fxaa::Fxaa;
use bevy::camera::visibility::{RenderLayers, SetViewVisibility};
use bevy::core_pipeline::prepass::NormalPrepass;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::render_resource::PipelineCache;

use crate::e3d_look::material::SglLookMaterial;
use crate::e3d_look::post::SglLookPost;
use crate::selection_outline::SelectionOutline;
use crate::{OrbitCamera, View3d, ViewCamera, ViewportRenderCamera};

/// 最后一次变化之后再画几帧。管线编完、资产传上 GPU 的那一帧画面才完整；流水线渲染下 render world
/// 回报的「还有管线没编完」又比主世界晚一帧，三帧把这几处滞后都盖住。
pub(crate) const SETTLE_FRAMES: u32 = 3;

#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewportRenderGate {
    /// 不再有变化时还要补画的帧数。开机就从满额起算：首帧前几拍没有任何「变化」可依，也得先画出来。
    pub(crate) settle_frames_left: u32,
    /// 闸门开着才会停画；`PLANT_UI_IDLE_RENDER=0` 时为 false，相机永远活跃。
    pub(crate) enabled: bool,
}

impl Default for ViewportRenderGate {
    fn default() -> Self {
        Self {
            settle_frames_left: SETTLE_FRAMES,
            enabled: parse_default_on_flag(std::env::var("PLANT_UI_IDLE_RENDER").ok().as_deref()),
        }
    }
}

/// 缺省开，只有明确的否定值才关；与 `PLANT_UI_INDIRECT_DRAW` 同一套口径（`PLANT_UI_DRAG_DOWNGRADE` 也用它）。
pub(crate) fn parse_default_on_flag(value: Option<&str>) -> bool {
    !value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    })
}

/// render world 的 `PipelineCache` 里还有没编完的管线。主世界与 render world 共用同一个原子量：
/// 着色器是异步编译的，编完之前停画会把缺了网格或后处理的那一帧定格在视口上。
#[derive(Resource, Clone, Default)]
pub(crate) struct PipelinesPending(Arc<AtomicBool>);

impl PipelinesPending {
    pub(crate) fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn set(&self, pending: bool) {
        self.0.store(pending, Ordering::Release);
    }
}

/// render world 一侧：每帧渲染完回报一次队列是否清空。排在 `render_system` 之后，本帧新排进来的管线
/// 这时已经在编译中，算作未完成。
pub(crate) fn publish_pending_pipelines(cache: Res<PipelineCache>, pending: Res<PipelinesPending>) {
    pending.set(cache.waiting_pipelines().next().is_some());
}

type EntityChanged = Or<(
    Changed<GlobalTransform>,
    Changed<Visibility>,
    Changed<InheritedVisibility>,
    Changed<Mesh3d>,
    Changed<MeshMaterial3d<StandardMaterial>>,
    Changed<MeshMaterial3d<SglLookMaterial>>,
    Changed<DirectionalLight>,
    // 选中描边的遮罩层：PBR 外观下 X-Ray 与 X-Ray 叠选中是同一枚材质，选中 / 取消时只有这一层在变。
    Changed<RenderLayers>,
)>;

/// 主相机上影响画面的组件。不查 `Changed<Camera>`：闸门自己写 `is_active`，查了就会把自己唤醒。
type CameraChanged = Or<(
    Added<ViewCamera>,
    Changed<Projection>,
    Changed<Msaa>,
    Changed<SglLookPost>,
    // 选中描边的有无、颜色、宽度（`update_selection_outline` 只在真变了的时候写）。
    Changed<SelectionOutline>,
    Added<NormalPrepass>,
    Added<Fxaa>,
)>;

/// 会让离屏画面变样的实体、组件与资产变化。消息读取器与移除记录每帧都读空，免得旧事件拖到下一帧。
#[derive(SystemParam)]
pub(crate) struct SceneChanges<'w, 's> {
    entities: Query<'w, 's, (), EntityChanged>,
    cameras: Query<'w, 's, (), (With<ViewCamera>, CameraChanged)>,
    removed_meshes: RemovedComponents<'w, 's, Mesh3d>,
    removed_pbr: RemovedComponents<'w, 's, MeshMaterial3d<StandardMaterial>>,
    removed_sgl: RemovedComponents<'w, 's, MeshMaterial3d<SglLookMaterial>>,
    removed_layers: RemovedComponents<'w, 's, RenderLayers>,
    removed_prepass: RemovedComponents<'w, 's, NormalPrepass>,
    removed_fxaa: RemovedComponents<'w, 's, Fxaa>,
    mesh_events: MessageReader<'w, 's, AssetEvent<Mesh>>,
    standard_events: MessageReader<'w, 's, AssetEvent<StandardMaterial>>,
    sgl_events: MessageReader<'w, 's, AssetEvent<SglLookMaterial>>,
    image_events: MessageReader<'w, 's, AssetEvent<Image>>,
    ambient: Option<Res<'w, GlobalAmbientLight>>,
    uploads: Option<Res<'w, crate::scene_upload::Uploads>>,
    batches: Option<Res<'w, crate::scene_batches::SpatialBatches>>,
}

impl SceneChanges<'_, '_> {
    fn any(&mut self) -> bool {
        // 全部求值、不短路：读取器都要读空。
        let mut changed = !self.cameras.is_empty() || !self.entities.is_empty();
        changed |= self.uploads.as_ref().is_some_and(|u| !u.arrived.is_empty());
        // 最后一帧交互可能早于降级期结束。强制重画以恢复暂缓的细小构件。
        changed |= self.batches.as_ref().is_some_and(|b| b.redraw);
        changed |= drain_removed(&mut self.removed_meshes);
        changed |= drain_removed(&mut self.removed_pbr);
        changed |= drain_removed(&mut self.removed_sgl);
        changed |= drain_removed(&mut self.removed_layers);
        changed |= drain_removed(&mut self.removed_prepass);
        changed |= drain_removed(&mut self.removed_fxaa);
        changed |= drain_assets(&mut self.mesh_events);
        changed |= drain_assets(&mut self.standard_events);
        changed |= drain_assets(&mut self.sgl_events);
        changed |= drain_assets(&mut self.image_events);
        changed |= self
            .ambient
            .as_ref()
            .is_some_and(|ambient| ambient.is_changed());
        changed
    }
}

fn drain_removed<T: Component>(removed: &mut RemovedComponents<T>) -> bool {
    let any = !removed.is_empty();
    removed.clear();
    any
}

/// `Unused` 只是句柄掉光了的通知，资产本身还没动，不算变化。
fn drain_assets<A: Asset>(events: &mut MessageReader<AssetEvent<A>>) -> bool {
    events.read().fold(false, |any, event| {
        any | !matches!(event, AssetEvent::Unused { .. })
    })
}

/// 视口自己还有没走完的活：装模型、换离屏图、房间体与孔洞的待办。
///
/// `prepared_resize` 尤其不能停：`ViewportResizeSync` 的回执跟着 render world 的每一帧走、不问相机画没画，
/// 新图预热期间相机一停，回执照样到达，egui 就会换上一张从没画过的空图。
fn view_busy(view: &View3d) -> bool {
    // Waiting on I/O alone does not change a pixel. Asset and entity changes wake the camera.
    view.pending_resize.is_some()
        || view.prepared_resize.is_some()
        || view.image_scale != view.render_scale
        || !view.room_clip_ops.is_empty()
        || !view.virtual_hole_ops.is_empty()
}

/// 跑在变换与继承可见性传播之后、`CheckVisibility` 之前：本帧的相机移动和显隐都看得见，而相机一旦被
/// 重新激活，同一帧的可见性检查就会为它收集可见实体（不活跃的相机会被 `check_visibility` 跳过）。
pub(crate) fn gate_viewport_render(
    mut gate: ResMut<ViewportRenderGate>,
    navigation: Option<Res<crate::navigation::Navigation>>,
    mut changes: SceneChanges,
    view: Res<View3d>,
    orbit: Res<OrbitCamera>,
    pending: Res<PipelinesPending>,
    mut cameras: Query<&mut Camera, With<ViewportRenderCamera>>,
) {
    let changed = changes.any() | view_busy(&view) | orbit.anim.is_some() | pending.get()
        | navigation.as_ref().is_some_and(|n| n.redraw());
    let active = if changed {
        gate.settle_frames_left = SETTLE_FRAMES;
        true
    } else if gate.settle_frames_left > 0 {
        gate.settle_frames_left -= 1;
        true
    } else {
        false
    };
    let active = if let Some(nav) = navigation.as_ref().filter(|n| n.active()) {
        !nav.still()
    } else {
        active || !gate.enabled
    };
    for mut camera in &mut cameras {
        // 只在真要切换时写：写了就是 `Changed<Camera>`，渲染侧白白多一次重提取。
        if camera.is_active != active {
            camera.is_active = active;
        }
    }
}

/// 停画期间冻结 `ViewVisibility`。不活跃的相机被可见性检查跳过，没人再把网格标成可见，
/// `mark_newly_hidden_entities_invisible` 就会把上一帧可见的全部改成不可见，醒来再全部改回去。每改一次，
/// render world 都要把整库网格重提取一遍。「上一帧可见」记在各实体的 `ViewVisibility` 里：停画时把上一帧可见、
/// 本帧还没有视图标过的照旧标成可见（`set_visible` 对上一帧可见的不触发变更检测），可见性原样留着；
/// 停画期间场景本来就没变（一变就会醒），冻住的结果不会过时。须排在重置之后、
/// `MarkNewlyHiddenEntitiesInvisible` 之前（放进 `CheckVisibility` 集合就是）。
pub(crate) fn freeze_view_visibility_while_idle(
    cameras: Query<&Camera, With<ViewportRenderCamera>>,
    mut visibilities: Query<&mut ViewVisibility>,
) {
    if cameras.is_empty() || cameras.iter().any(|camera| camera.is_active) {
        return;
    }
    visibilities.par_iter_mut().for_each(|mut visibility| {
        if *visibility != ViewVisibility::HIDDEN && !visibility.get() {
            visibility.set_visible();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Headlight, aim_headlight, blank_view};
    use bevy::asset::AssetPlugin;
    use bevy::camera::visibility::{VisibilityPlugin, VisibilitySystems};
    use bevy::mesh::MeshPlugin;
    use bevy::transform::{TransformPlugin, TransformSystems};

    fn gate_app() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<SglLookMaterial>()
            .init_asset::<Image>()
            .insert_resource(blank_view())
            .insert_resource(OrbitCamera::default())
            .insert_resource(ViewportRenderGate {
                settle_frames_left: SETTLE_FRAMES,
                enabled: true,
            })
            .init_resource::<PipelinesPending>()
            .add_systems(
                PostUpdate,
                gate_viewport_render.after(TransformSystems::Propagate),
            );
        let camera = app
            .world_mut()
            .spawn((
                Camera::default(),
                Projection::Perspective(PerspectiveProjection::default()),
                Msaa::Off,
                SglLookPost::off(),
                Transform::from_xyz(0.0, 0.0, 10.0),
                ViewCamera,
                ViewportRenderCamera,
            ))
            .id();
        (app, camera)
    }

    fn is_active(app: &App, camera: Entity) -> bool {
        app.world()
            .entity(camera)
            .get::<Camera>()
            .unwrap()
            .is_active
    }

    /// 什么都不动，跑到补帧用完为止，返回此时相机是否已停。
    fn settle(app: &mut App, camera: Entity) -> bool {
        for _ in 0..(SETTLE_FRAMES + 3) {
            app.update();
        }
        !is_active(app, camera)
    }

    #[test]
    fn idle_render_is_on_unless_explicitly_switched_off() {
        for off in ["0", "false", "OFF", " no "] {
            assert!(!parse_default_on_flag(Some(off)), "{off}");
        }
        for on in ["", "1", "true", "unexpected"] {
            assert!(parse_default_on_flag(Some(on)), "{on}");
        }
        assert!(parse_default_on_flag(None));
    }

    #[test]
    fn a_still_scene_stops_rendering_after_the_settle_frames() {
        let (mut app, camera) = gate_app();
        app.update();
        assert!(is_active(&app, camera), "开机头几帧必须画");
        assert!(settle(&mut app, camera), "静止场景没有停画");
        // 停下之后保持停着：闸门自己写 is_active 不能把自己唤醒。
        for _ in 0..5 {
            app.update();
            assert!(!is_active(&app, camera));
        }
    }

    #[test]
    fn the_last_change_is_followed_by_exactly_the_settle_frames() {
        let (mut app, camera) = gate_app();
        assert!(settle(&mut app, camera));
        app.world_mut()
            .entity_mut(camera)
            .get_mut::<Transform>()
            .unwrap()
            .translation
            .x += 1.0;
        app.update();
        assert!(is_active(&app, camera));
        for frame in 0..SETTLE_FRAMES {
            app.update();
            assert!(is_active(&app, camera), "补画第 {frame} 帧就停了");
        }
        app.update();
        assert!(!is_active(&app, camera));
    }

    #[test]
    fn scene_changes_wake_the_camera() {
        type Poke = fn(&mut App, Entity, Entity);
        let pokes: [(&str, Poke); 6] = [
            ("移动相机", |app, camera, _| {
                app.world_mut()
                    .entity_mut(camera)
                    .get_mut::<Transform>()
                    .unwrap()
                    .rotate_y(0.1);
            }),
            ("切换可见性", |app, _, model| {
                app.world_mut().entity_mut(model).insert(Visibility::Hidden);
            }),
            ("换材质", |app, _, model| {
                let handle = app
                    .world_mut()
                    .resource_mut::<Assets<StandardMaterial>>()
                    .add(StandardMaterial::default());
                app.world_mut()
                    .entity_mut(model)
                    .insert(MeshMaterial3d(handle));
            }),
            ("发起 resize", |app, _, _| {
                app.world_mut().resource_mut::<View3d>().pending_resize =
                    Some((UVec2::new(64, 64), web_time::Instant::now()));
            }),
            ("视角跳转动画", |app, camera, _| {
                let start = *app.world().entity(camera).get::<Transform>().unwrap();
                app.world_mut().resource_mut::<OrbitCamera>().anim = Some(crate::snap_anim(
                    &start,
                    Vec3::ZERO,
                    Vec3::NEG_X,
                    Vec3::Y,
                    10.0,
                ));
            }),
            ("后处理参数变了", |app, camera, _| {
                app.world_mut()
                    .entity_mut(camera)
                    .insert(SglLookPost::new(true, true, 1.0, 1));
            }),
        ];
        for (what, poke) in pokes {
            let (mut app, camera) = gate_app();
            let model = app
                .world_mut()
                .spawn((Transform::default(), Visibility::Visible))
                .id();
            assert!(settle(&mut app, camera), "{what}：前置静止没有停画");
            poke(&mut app, camera, model);
            app.update();
            assert!(is_active(&app, camera), "{what} 没有唤醒相机");
        }
    }

    #[test]
    fn mesh_spawn_and_despawn_wake_the_camera() {
        let (mut app, camera) = gate_app();
        assert!(settle(&mut app, camera));
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::default()));
        let entity = app.world_mut().spawn(Mesh3d(mesh)).id();
        app.update();
        assert!(is_active(&app, camera), "新网格没有唤醒相机");

        assert!(settle(&mut app, camera));
        app.world_mut().despawn(entity);
        app.update();
        assert!(is_active(&app, camera), "删网格没有唤醒相机");
    }

    /// 选中描边的三种变化都得唤醒相机：选中件挂上 / 摘掉遮罩层（PBR 外观下 X-Ray 件选中前后材质不换，
    /// 只有这一层在变），以及相机上的描边设置变了。
    #[test]
    fn selection_outline_changes_wake_the_camera() {
        let (mut app, camera) = gate_app();
        let model = app
            .world_mut()
            .spawn((Transform::default(), Visibility::Visible))
            .id();
        assert!(settle(&mut app, camera));
        app.world_mut()
            .entity_mut(model)
            .insert(crate::selection_outline::selected_layers());
        app.update();
        assert!(is_active(&app, camera), "挂上遮罩层没有唤醒相机");

        assert!(settle(&mut app, camera));
        app.world_mut().entity_mut(model).remove::<RenderLayers>();
        app.update();
        assert!(is_active(&app, camera), "摘掉遮罩层没有唤醒相机");

        assert!(settle(&mut app, camera));
        app.world_mut().entity_mut(camera).insert(SelectionOutline {
            mask: Handle::default(),
            coverage: Handle::default(),
            colour: Color::WHITE,
            rim: Color::NONE,
            width_px: 2.0,
            hidden_edges: Default::default(),
            active: true,
        });
        app.update();
        assert!(is_active(&app, camera), "描边设置变了没有唤醒相机");
        assert!(settle(&mut app, camera), "描边设置不再变就该停下");
    }

    #[test]
    fn pending_pipelines_keep_the_camera_rendering() {
        let (mut app, camera) = gate_app();
        app.world().resource::<PipelinesPending>().set(true);
        for _ in 0..(SETTLE_FRAMES * 4) {
            app.update();
            assert!(is_active(&app, camera), "管线没编完就停画了");
        }
        app.world().resource::<PipelinesPending>().set(false);
        assert!(settle(&mut app, camera));
    }

    #[test]
    fn a_disabled_gate_never_stops_rendering() {
        let (mut app, camera) = gate_app();
        app.world_mut().resource_mut::<ViewportRenderGate>().enabled = false;
        for _ in 0..(SETTLE_FRAMES * 4) {
            app.update();
            assert!(is_active(&app, camera));
        }
    }

    /// 拖动降画质的恢复：保持期到了倍数回 2，与正展示的 1× 图不等，闸门醒来；新图换上之后重新停画。
    #[test]
    fn restoring_full_quality_after_a_drag_wakes_and_then_settles() {
        let (mut app, camera) = gate_app();
        app.add_systems(Update, crate::update_interaction_quality);
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.render_scale = 2;
            view.image_scale = 2;
        }
        assert!(settle(&mut app, camera));

        app.world_mut()
            .resource_mut::<View3d>()
            .camera(plant_ui::CameraGesture::Drag([1.0, 0.0]));
        app.update();
        assert_eq!(app.world().resource::<View3d>().render_scale, 1);
        assert!(is_active(&app, camera), "降画质要重建离屏图，闸门得醒着");
        // apply_resize 换上 1× 的图之后（这里直接写结果），没有别的变化就照常停画。
        app.world_mut().resource_mut::<View3d>().image_scale = 1;
        assert!(settle(&mut app, camera), "交互态本身不该让视口一直画");

        app.world_mut().resource_mut::<View3d>().interacting_until =
            Some(web_time::Instant::now() - std::time::Duration::from_millis(1));
        app.update();
        assert_eq!(app.world().resource::<View3d>().render_scale, 2);
        assert!(is_active(&app, camera), "恢复全画质要醒来补一帧");
        app.world_mut().resource_mut::<View3d>().image_scale = 2;
        assert!(settle(&mut app, camera), "换上 2× 的图之后重新停画");
    }

    /// 接上 Bevy 自己的可见性链（重置 → 检查 → 标记新隐藏的）：相机活跃时不插手，停画时可见性原样留着、
    /// 也不触发变更检测。`MeshPlugin` 是 `VisibilityPlugin` 算包围盒那两个系统要的（网格与蒙皮逆绑定姿态两种资产）。
    #[test]
    fn view_visibility_is_frozen_only_while_the_viewport_is_idle() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            MeshPlugin,
            TransformPlugin,
            VisibilityPlugin,
        ))
        .add_systems(
            PostUpdate,
            freeze_view_visibility_while_idle.in_set(VisibilitySystems::CheckVisibility),
        );
        let camera = app
            .world_mut()
            .spawn((Camera::default(), ViewportRenderCamera))
            .id();
        // 没有包围盒就不做视锥剔除：相机一活跃，它就是可见的。
        let model = app
            .world_mut()
            .spawn((Transform::default(), Visibility::Visible))
            .id();
        let view_visibility = |app: &App| {
            let visibility = app
                .world()
                .entity(model)
                .get_ref::<ViewVisibility>()
                .unwrap();
            (visibility.get(), visibility.last_changed())
        };

        app.update();
        app.update();
        let (visible, marked_at) = view_visibility(&app);
        assert!(visible, "相机活跃时网格应当可见");

        app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = false;
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(
            view_visibility(&app),
            (true, marked_at),
            "停画时可见性要原样留着，也不能触发变更检测（否则 render world 会重提取整库网格）"
        );

        app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = true;
        app.world_mut().entity_mut(model).insert(Visibility::Hidden);
        app.update();
        assert!(!view_visibility(&app).0, "相机活跃时可见性照常更新");
    }

    #[test]
    fn the_headlight_is_not_rewritten_while_the_camera_is_still() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_systems(
            PostUpdate,
            aim_headlight.before(TransformSystems::Propagate),
        );
        app.world_mut().spawn((
            ViewCamera,
            Transform::from_xyz(0.0, 0.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        let light = app
            .world_mut()
            .spawn((Transform::default(), Headlight))
            .id();
        app.update();
        let aimed = app
            .world()
            .entity(light)
            .get_ref::<Transform>()
            .unwrap()
            .last_changed();
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(
            app.world()
                .entity(light)
                .get_ref::<Transform>()
                .unwrap()
                .last_changed(),
            aimed,
            "相机没动，头灯的 Transform 却每帧都被标记为已改"
        );
    }
}
