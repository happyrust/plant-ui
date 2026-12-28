//! 三维视口：独立壳显示占位纹理，Bevy 宿主显示实时渲染目标。
//!
//! 底是 `viewport-top` -> `viewport-bottom` 的竖直渐变，上面按 S1 那块「模型场景」
//! 矩形等比裁切铺一张占位纹理（0.92 不透明）。等比裁切而不是拉伸：视口的宽高比
//! 跟着 dock 分隔条走，拉伸的话管子会随手一拖就变成椭圆。
//!
//! 视口里的浮层：左上角 HUD、底部导航、经典模式左侧工具栏、右上角视图立方体
//! （[`super::viewcube`]，S1-B 稿）、立方体下面的渲染统计（[`crate::viewport_stats`]，HUD 上的「统计」
//! 拨开才有），以及三根世界轴的轴端标签。HUD 末尾带一段
//! 格距读数——网格与三轴是视口里唯一的长度参照，不把一格多长说出来，它们就
//! 只是一组看得见疏密、读不出尺寸的线。光标处的坐标读数仍留白，那是另一类
//! 信息件（要逐帧的射线命中），另轮再说。
//!
//! 鼠标：左键点击拾取、左键 / 中键拖拽平移、右键拖拽旋转、滚轮缩放。

use egui::{
    Align, Align2, Color32, Id, Layout, Margin, Mesh, Rect, RichText, ScrollArea, Sense, Shape,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};
use egui_phosphor::regular as ph;

use super::picking::navigation::{Mode, clear_strip};
use super::viewcube;
use crate::settings::shortcuts::Action;
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Tokens, radius};
use crate::style::widgets;
use crate::viewport_stats::ViewportStats;
use crate::vm::{DimensionLabelVm, RoomViewVm, Selection, TruncationVm, View3dVm, WorkbenchVm};
use crate::{CameraGesture, CameraMotion, Cmd, ModelAction, RefU64};

/// 占位纹理的不透明度，取自 S1 的「模型场景」矩形。压这么一点让渐变底透上来，
/// 图与视口连成一片，不像贴上去的一张照片。
const PLACEHOLDER_ALPHA: u8 = 235;

/// 视口工具栏上的一枚按钮。
///
/// 图标、hover 文案、快捷键、命令收在一处：摊到绘制点和快捷键分支里，
/// 改一个键位就得记着改两处，迟早对不上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Show,
    Hide,
    HideAll,
    ShowAll,
    Focus,
    Fit,
}

impl Tool {
    /// 按显示顺序排。
    ///
    /// 距离测量不在这里：它得宿主给出精确的表面命中才算数，拿世界 AABB 的交点
    /// 冒充就是假测量。等那条链路接通再进这张表，不先摆一枚按不动的尺子。
    const BAR: [Tool; 6] = [
        Tool::Show,
        Tool::Hide,
        Tool::HideAll,
        Tool::ShowAll,
        Tool::Focus,
        Tool::Fit,
    ];

    fn icon(self) -> &'static str {
        match self {
            Tool::Show => ph::EYE,
            Tool::Hide => ph::EYE_SLASH,
            Tool::HideAll => ph::EYE_CLOSED,
            // 复数的眼睛对闭着的眼睛：这一对读作「全部」，与上面单数那一对分开。
            Tool::ShowAll => ph::EYES,
            Tool::Focus => ph::CROSSHAIR_SIMPLE,
            Tool::Fit => ph::CORNERS_OUT,
        }
    }

    /// hover 文案带上快捷键——按钮上只有一个图标，说不出自己是谁。
    fn binding(self) -> Action {
        match self {
            Tool::Show => Action::Show,
            Tool::Hide => Action::Hide,
            Tool::HideAll => Action::HideAll,
            Tool::ShowAll => Action::ShowAll,
            Tool::Focus => Action::Focus,
            Tool::Fit => Action::Fit,
        }
    }

    fn action(self, selection: &Selection) -> Option<ModelAction> {
        Some(match self {
            Tool::Show => ModelAction::SetVisible {
                refnos: non_empty(selection)?,
                visible: true,
            },
            Tool::Hide => ModelAction::SetVisible {
                refnos: non_empty(selection)?,
                visible: false,
            },
            Tool::HideAll => ModelAction::HideAll,
            // 不按「有没有东西被藏着」置灰：绘制层手上没有这个数，Vm 里也没有，
            // 为一枚按钮的启用态往 Vm 上加一个全局标志不划算。按下去无事发生，
            // 与 `HideAll` 在空场景里按下去是同一种无害。
            Tool::ShowAll => ModelAction::ShowAll,
            Tool::Focus => ModelAction::Focus(selection.primary()?),
            Tool::Fit => ModelAction::FitAll,
        })
    }
}

fn non_empty(selection: &Selection) -> Option<Vec<RefU64>> {
    (!selection.is_empty()).then(|| selection.to_vec())
}

pub fn show(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let panels = super::panel_obstacles(ui.ctx());
    show_with_panels(ui, t, d, vm, cmds, panels);
}

fn show_with_panels(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    cmds: &mut Vec<Cmd>,
    mut occupied: Vec<Rect>,
) {
    let classic = super::current_layout(ui.ctx()).1;
    let dragging = super::panel_dragging(ui.ctx());
    let popup_was_open = egui::Popup::is_any_open(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    // 底色：渲染纹理的空白处是透明的，这层渐变就是视口的背景。E3D 外观有自己的配色（grey→白），
    // 宿主算好放在 `background` 里；没有就跟主题。
    let (top, bottom) = vm
        .view3d
        .as_ref()
        .and_then(|view| view.background)
        .unwrap_or((t.viewport_top, t.viewport_bottom));
    ui.painter().add(gradient(rect, top, bottom));

    let Some(view) = vm.view3d.as_ref() else {
        note(ui, t, d, rect);
        return;
    };

    let uv = cover_uv(rect.size(), view.size);
    ui.painter().image(
        view.texture,
        rect,
        uv,
        if view.live {
            Color32::WHITE
        } else {
            Color32::from_white_alpha(PLACEHOLDER_ALPHA)
        },
    );
    // 给标注留在模型纹理与所有 HUD 之间的绘制槽。控件排完版后再填，避让用同一帧的位置。
    let mark_slot = ui
        .painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .add(Shape::Noop);
    occupied.retain(|r| r.is_finite() && r.is_positive() && r.intersects(rect));
    let top = clear_strip(
        rect,
        Rect::from_min_size(rect.min, vec2(rect.width(), viewcube::reserved_bottom(d))),
        &occupied,
        d.px(4.),
        rect.width(),
        rect.right(),
    )
    .unwrap_or(Rect::NOTHING);
    let compact = view.live
        && (top.width() < d.px(520.)
            || rect.height() < d.px(300.)
            || (vm.measuring && vm.room_view.is_some() && top.width() < d.px(960.)));
    let cube_visible = top.is_positive()
        && (!compact || (top.width() >= d.px(420.) && rect.height() >= d.px(245.)));
    let short_guide = view.live
        && !classic
        && !dragging
        && ui.is_enabled()
        && rect.height() < d.px(192.)
        && vm.dimensions.refno().is_none()
        && super::display_guide::needed(vm);
    let hud = if short_guide
        || !top.is_positive()
        || compact && vm.measuring && vm.room_view.is_none() && rect.height() < d.px(150.)
    {
        [Rect::NOTHING; 2]
    } else if compact || (!classic && !occupied.is_empty() && vm.room_view.is_none()) {
        [
            compact_hud(ui, t, d, top, vm, cube_visible, cmds),
            Rect::NOTHING,
        ]
    } else {
        hud(ui, t, d, top, view, vm.room_view.as_ref(), cmds)
    };
    if !view.live {
        return;
    }
    // 渲染目标跟着视口走。宿主换纹理是异步的（还带防抖），在它换过来之前上面那句
    // `cover_uv` 照旧按当前纹理裁切——那几帧宁可少看见一圈，也不要把管子拉成椭圆。
    // 头几帧 egui 可能还没拿到真窗口尺寸（浏览器里 bevy_egui 的相机还没算好，egui 按 10000×10000 的缺省布局），
    // 这里要出去的尺寸就是虚的；绘制层分不出来，由宿主按「视口不可能比窗口大」挡掉（见 `show_app` 的分发）。
    let wanted = wanted_texture_size(rect.size(), ui.ctx().pixels_per_point());
    if !dragging && wanted != [view.size.x as u32, view.size.y as u32] {
        cmds.push(Cmd::ResizeViewport(wanted));
    }

    let mut pick = super::picking::State::load(ui, response.id);
    pick.sync_view(vm, rect, cmds);
    axis_labels(ui, t, d, rect, view);
    // 净距与虚拟孔洞保留各自的投影锚点；管道文字避开它们。
    let mut label_bounds = Vec::new();
    // 浮层先画完再判拾取：工具栏、立方体、HUD、底部导航、渲染统计盖住的这几片是控件与读数，不是模型。
    let hud_bottom = if hud[1].is_positive() {
        hud[1].bottom()
    } else if hud[0].is_positive() {
        hud[0].bottom()
    } else {
        rect.top()
    };
    let mut tools_rect = rect;
    if vm.measuring && rect.width() < d.px(245.) {
        tools_rect.max.y -= d.px(45.);
    }
    let bar = if !classic || rect.width() < d.px(165.) {
        Rect::NOTHING
    } else {
        toolbar(ui, t, d, tools_rect, hud_bottom, vm, response.id, cmds)
    };

    let cube = if cube_visible {
        viewcube::show(ui, t, d, view, top, response.id, cmds)
    } else {
        Rect::NOTHING
    };
    let control_area = if !occupied.is_empty() && vm.dimensions.refno().is_some() {
        clear_strip(rect, rect, &occupied, d.px(4.), rect.width(), rect.left())
            .unwrap_or(Rect::NOTHING)
    } else {
        rect
    };
    occupied.extend([bar, cube, hud[0], hud[1]]);
    let nav = if short_guide && rect.height() < d.px(106.) {
        Rect::NOTHING
    } else {
        pick.navigation(ui, rect, t, d, vm, response.id, &occupied, cmds)
    };
    occupied.push(nav);
    // 渲染统计贴在立方体下面，所以排在它后面画；放不下就整块不画（`Rect::NOTHING`，谁也挡不住）。
    let stats = view.stats.as_ref().map_or(Rect::NOTHING, |stats| {
        stats_panel(ui, t, d, rect, stats, cube, &occupied)
    });
    occupied.push(stats);
    let fixed = [bar, cube, hud[0], hud[1], stats, nav];
    let panel = crate::mbd::panel(ui, &response, control_area, vm, fixed, d);
    occupied.push(panel.as_ref().map_or(Rect::NOTHING, |p| p.bounds));
    let measurement_ui = super::measure_ui::panel(ui, rect, vm, t, d, cmds, &occupied);
    occupied.push(measurement_ui);
    let card = if vm.measuring && !vm.measurement.interactive() {
        let points = pick.paint_measure(ui, rect, uv, vm, t, d, &occupied);
        pick.measure_card(ui, rect, t, d, &occupied, points)
    } else {
        Rect::NOTHING
    };
    occupied.push(card);
    let guide = if panel.is_none() && !dragging && pick.mode == Mode::Select && !pick.choosing() {
        super::display_guide::show(ui, rect, &occupied, vm, t, d, cmds)
    } else {
        Rect::NOTHING
    };
    occupied.push(guide);
    let anchor = pick.selection_anchor(vm, rect, uv);
    let selection_bar = super::selection_toolbar::show(
        ui,
        t,
        d,
        rect,
        vm,
        &occupied,
        anchor,
        &response,
        pick.choosing() || pick.mode != Mode::Select || vm.room_range.picking.is_some() || dragging,
        cmds,
    );
    occupied.push(selection_bar.bounds);
    occupied.retain(|r| r.is_positive());
    // The guide disappears as the model becomes visible. It blocks gestures
    // but is not a permanent obstruction for the initial camera fit.
    if guide.is_positive() {
        let persistent: Vec<_> = occupied.iter().copied().filter(|r| *r != guide).collect();
        super::publish_view_region(ui.ctx(), rect, &persistent);
    } else {
        super::publish_view_region(ui.ctx(), rect, &occupied);
    }
    if let (Some((name,point)),Some(projection))=(&vm.room_label,&vm.measurement_projection)
        && let Some([x,y])=super::picking::project_point(projection,*point)
    {
        let p=rect.min+((pos2(x,y)-uv.min)/uv.size())*rect.size();
        if rect.contains(p) {
            let label=format!("{name} · 虚拟空间");
            let ink=t.text_primary;
            let painter=ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            let galley=painter.layout_no_wrap(label,Font::meta(d),ink);
            let size=galley.size()+vec2(d.px(16.), d.px(8.));
            for offset in [vec2(0.,-32.),vec2(0.,32.),vec2(-90.,-12.),vec2(90.,-12.)] {
                let tag=Rect::from_center_size(p+offset,size);
                if rect.shrink(5.).contains_rect(tag) && !occupied.iter().any(|r|r.intersects(tag.expand(3.))) {
                    let stroke=Stroke::new(1.,t.accent_strong);
                    painter.line_segment([p,tag.center()],stroke);
                    painter.circle_filled(p,2.,ink);
                    painter.rect(tag,5.,t.bg_panel,stroke,StrokeKind::Inside);
                    painter.galley(tag.center()-galley.size()*0.5,galley.clone(),ink);
                    break;
                }
            }
        }
    }
    let free = |p: egui::Pos2| rect.contains(p) && !occupied.iter().any(|r| r.contains(p));
    dimension_labels(ui,t,d,rect,view,&view.hole_labels,&mut label_bounds);
    route_labels(ui,t,d,rect,view,&vm.room_range,&occupied,&mut label_bounds);
    let over_measurement=super::measure_ui::overlay(ui,&response,rect,uv,vm,t,d,&occupied,&mut label_bounds,cmds);
    let over_annotation = panel.is_some_and(|panel| {
        label_bounds.extend_from_slice(&occupied);
        crate::mbd::overlay(
            ui,
            &response,
            vm.measuring
                || over_measurement
                || selection_bar.captured
                || pick.choosing()
                || dragging
                || pick.mode != Mode::Select
                || vm.room_range.picking.is_some()
                || popup_was_open,
            mark_slot,
            rect,
            uv,
            view.dimension_projection.as_ref(),
            vm,
            panel,
            &label_bounds,
            t,
            d,
            cmds,
        )
    });
    let pickable = |pos| !over_annotation && !over_measurement && free(pos);
    let to_uv = |pos: egui::Pos2| pointer_texture_uv(rect.size(), view.size, pos - rect.min);
    // Press ownership outlives the surface that was pressed, even if the panel
    // moves, folds, or disappears before the release.
    let capture = response.id.with("overlay-press");
    let (start, down, released) = ui.input(|i| {
        let p = &i.pointer;
        let start = p.any_pressed()
            && p.press_origin()
                .or_else(|| p.interact_pos())
                .is_some_and(|at| !free(at));
        (start, p.any_down(), p.any_released())
    });
    let modal = ui.memory(|m| m.top_modal_layer().is_some());
    let busy = dragging || !ui.is_enabled() || modal;
    let captured = ui.data_mut(|memory| {
        let held = memory.get_temp::<bool>(capture).unwrap_or(false);
        let now = held || start || busy || selection_bar.captured || popup_was_open;
        if !down {
            memory.remove::<bool>(capture);
        } else if now {
            memory.insert_temp(capture, true);
        }
        now && (down || released)
    });
    if dragging {
        pick.reset_input(cmds);
    }
    let blocked = busy
        || captured
        || selection_bar.captured
        || popup_was_open
        || egui::Popup::is_any_open(ui.ctx())
        || pick.interact(ui, &response, rect, vm, t, d, &pickable, &to_uv, cmds);
    let zooming = ui.input(|i| i.smooth_scroll_delta.y) != 0.0
        && response.hovered()
        && ui.ctx().pointer_hover_pos().is_some_and(free);
    hover_pick(
        ui,
        &response,
        rect,
        view,
        &occupied,
        blocked || over_annotation || zooming || pick.mode != Mode::Select,
        cmds,
    );
    if !blocked {
        if pick.mode != Mode::Select
            && response.hovered()
            && ui.ctx().pointer_hover_pos().is_some_and(free)
        {
            ui.ctx()
                .set_cursor_icon(pick.mode.cursor(down, ui.input(|i| i.modifiers.shift)));
        }
        camera(ui, rect, view.size, &occupied, &response, pick.mode, cmds);
        if zooming || response.dragged() {
            pick.reset_cycle();
        }
    } else if ui
        .data_mut(|m| m.remove_temp::<ActiveDrag>(response.id.with("camera-drag")))
        .is_some_and(|drag| drag != ActiveDrag::Zoom)
    {
        cmds.push(Cmd::Camera(CameraGesture::End));
    }
    let context_click = (!blocked && response.secondary_clicked())
        .then(|| response.interact_pointer_pos().filter(|p| free(*p)))
        .flatten()
        .map(|p| (p, to_uv(p)));
    if !over_measurement && !vm.measurement.interactive(){pick.context_menu(ui, &response, context_click, vm, t, d, cmds);}
    let navigation_active = pick.mode != Mode::Select;
    ui.data_mut(|memory| {
        memory.insert_temp(egui::Id::unique("wb-navigation-active"), navigation_active)
    });
    pick.store(ui, response.id);
    if !blocked
        && ui.is_enabled()
        && !vm.shortcuts_blocked
        && !crate::settings::shortcuts::composing(ui.ctx())
        && !ui.ctx().text_edit_focused()
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.memory(|memory| memory.top_modal_layer().is_none())
    {
        let from_tree = !vm.selection.is_empty()
            && ui.data(|data| {
                data.get_temp::<bool>(super::tree::selection_keys_id()).unwrap_or(false)
            });
        for tool in Tool::BAR {
            let selection_key = from_tree && matches!(tool, Tool::Show | Tool::Hide | Tool::Focus);
            if (response.has_focus() || selection_key)
                && vm.shortcuts.consume(ui.ctx(), tool.binding())
                && let Some(action) = tool.action(&vm.selection)
            {
                cmds.push(super::tree::model_cmd(action));
            }
        }
    }
}

/// 相机手势用哪个键。左键未越过拖拽门槛时仍由拾取处理。
const CAMERA_BUTTONS: [(egui::PointerButton, CameraMotion); 3] = [
    (egui::PointerButton::Primary, CameraMotion::Pan),
    (egui::PointerButton::Middle, CameraMotion::Pan),
    (egui::PointerButton::Secondary, CameraMotion::Orbit),
];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ActiveDrag {
    #[default]
    Camera,
    Zoom,
}

/// 把 egui 的拖拽与滚轮翻成相机手势：左键 / 中键平移、右键旋转、滚轮缩放。
/// 左键未越过 egui 的拖拽门槛时仍是一次普通拾取。
///
/// 起手落在工具栏上的不算。`tool_btn` 只 `Sense::click()`，从按钮上按下再拖会
/// 穿到底下这块背景来——那是一次按废了的按键，不该顺势把相机拽走。反过来，
/// 已经转起来之后划过工具栏照常继续：一次手势在按下时定性，中途不改主意。
fn camera(
    ui: &Ui,
    view: Rect,
    texture: Vec2,
    blocked: &[Rect],
    response: &egui::Response,
    mode: Mode,
    cmds: &mut Vec<Cmd>,
) {
    let uv = |pointer: egui::Pos2| pointer_texture_uv(view.size(), texture, pointer - view.min);
    let on_overlay = |pointer: egui::Pos2| blocked.iter().any(|r| r.contains(pointer));

    // egui 的拖拽不分按键，是 `drag_started_by` 回头看哪个键按着。两个键一起
    // 按下时两支都会报，所以取头一个就收手，别发出两次开始。
    let started = CAMERA_BUTTONS
        .into_iter()
        .find(|(button, _)| response.drag_started_by(*button));
    let drag_id = response.id.with("camera-drag");
    if let Some((button, motion)) = started
        && let Some(pointer) = ui.input(|i| i.pointer.press_origin())
        && !on_overlay(pointer)
    {
        ui.memory_mut(|m| m.request_focus(response.id));
        let primary = button == egui::PointerButton::Primary;
        let drag = if primary && mode == Mode::Zoom {
            ActiveDrag::Zoom
        } else {
            cmds.push(Cmd::Camera(CameraGesture::Begin {
                motion: if primary && mode == Mode::Orbit {
                    CameraMotion::Orbit
                } else {
                    motion
                },
                anchor: uv(pointer),
            }));
            ActiveDrag::Camera
        };
        ui.data_mut(|m| m.insert_temp(drag_id, drag));
    }

    if let Some(active) = ui.data(|m| m.get_temp::<ActiveDrag>(drag_id)) {
        let drag = response.drag_delta();
        if response.dragged() && drag != Vec2::ZERO {
            match active {
                ActiveDrag::Camera => cmds.push(Cmd::Camera(CameraGesture::Drag(texture_delta(
                    view.size(),
                    texture,
                    drag,
                )))),
                ActiveDrag::Zoom => {
                    if drag.y != 0.
                        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
                    {
                        cmds.push(Cmd::Camera(CameraGesture::Zoom {
                            amount: -drag.y * 2.,
                            anchor: uv(origin),
                        }));
                    }
                }
            }
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            ui.data_mut(|m| m.remove::<ActiveDrag>(drag_id));
            if active == ActiveDrag::Camera {
                cmds.push(Cmd::Camera(CameraGesture::End));
            }
        }
    }
    if mode == Mode::Zoom
        && response.clicked_by(egui::PointerButton::Primary)
        && let Some(at) = response.interact_pointer_pos().filter(|p| !on_overlay(*p))
    {
        let amount = if ui.input(|i| i.modifiers.shift) {
            -100.
        } else {
            100.
        };
        cmds.push(Cmd::Camera(CameraGesture::Zoom {
            amount,
            anchor: uv(at),
        }));
    }

    // `smooth_scroll_delta` 是 egui 给自定义滚动控件留的那个口子：滚动区读它、
    // 消费掉就清零，所以底下的工具栏滚起来时这里自然收不到。0.35 已经不再单独
    // 提供未平滑的那份，宿主的相机自己还有一档缩放平滑，两层叠着会略钝，
    // 真机上要是发黏，调的是宿主那档。
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    if scroll != 0.0
        && response.hovered()
        && let Some(pointer) = ui.input(|i| i.pointer.hover_pos())
        && !on_overlay(pointer)
    {
        // 这一份已经拿去缩放了，清掉，别让别的容器再消费一次。
        ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
        cmds.push(Cmd::Camera(CameraGesture::Zoom {
            amount: scroll,
            anchor: uv(pointer),
        }));
    }
}

/// 三根世界轴的轴端标签（X 红 / Y 绿 / Z 蓝，S1-B 稿）。
///
/// 位置是宿主投影好的**纹理 UV**——世界点到屏幕要过相机，只有宿主算得了；
/// 这里只补「纹理 UV → 视口点」那一步等比裁切换算，与拾取的换算互为反函数，
/// truth 都压在 [`cover_uv`] 一处。轴尖被裁掉或在相机身后时宿主给 None，不画。
fn axis_labels(ui: &mut Ui, t: &Tokens, d: Density, view: Rect, vm3d: &View3dVm) {
    let uv_rect = cover_uv(view.size(), vm3d.size);
    for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
        let Some(center) =
            vm3d.axis_labels[axis].and_then(|uv| texture_uv_to_view(view, uv_rect, uv))
        else {
            continue;
        };
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            label,
            Font::mono_meta(d),
            viewcube::axis_color(t, axis),
        );
    }
}

mod route_layout;
use route_layout::route_labels;

/// 空间净距与虚拟孔洞的投影文字，记录实际绘制的区域，供 MBD 排版避让。
fn dimension_labels(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    view: Rect,
    vm3d: &View3dVm,
    labels: &[DimensionLabelVm],
    label_bounds: &mut Vec<Rect>,
) {
    if labels.is_empty() {
        return;
    }
    let uv_rect = cover_uv(view.size(), vm3d.size);
    let pad = vec2(d.px(3.0), d.px(1.0));
    for label in labels {
        let Some(center) = texture_uv_to_view(view, uv_rect, label.uv) else {
            continue;
        };
        let color = if label.text.starts_with("▶ ") {
            t.accent
        } else if label.text.contains("相交") {
            t.danger
        } else if label.text.contains("待核实") {
            t.warn
        } else {
            t.text_primary
        };
        let galley = ui
            .painter()
            .layout_no_wrap(label.text.clone(), Font::mono_micro(d), color);
        let text_rect = Align2::CENTER_CENTER.anchor_size(center, galley.size());
        label_bounds.push(text_rect.expand2(pad));
        ui.painter().rect_filled(
            text_rect.expand2(pad),
            radius::SM,
            t.bg_elevated.gamma_multiply(0.85),
        );
        ui.painter().galley(text_rect.min, galley, color);
    }
}

/// 宿主投影出来的纹理 UV 落到视口上的哪一点；被等比裁切裁掉的部分回 None。
/// 与拾取的换算（[`pointer_texture_uv`]）互为反函数，truth 都压在 [`cover_uv`] 一处。
pub(super) fn texture_uv_to_view(
    view: Rect,
    uv_rect: Rect,
    [u, v]: [f32; 2],
) -> Option<egui::Pos2> {
    let rel = vec2(
        (u - uv_rect.min.x) / uv_rect.width(),
        (v - uv_rect.min.y) / uv_rect.height(),
    );
    ((0.0..=1.0).contains(&rel.x) && (0.0..=1.0).contains(&rel.y))
        .then(|| view.min + rel * view.size())
}

/// 视口左侧的竖向工具栏，返回它占住的矩形（调用点拿它把点击挡在拾取之外）。
///
/// 竖直居中，但上沿不越过左上角 HUD：两块浮层都贴着左边，视口一矮就叠上了。
fn toolbar(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    view: Rect,
    hud_bottom: f32,
    vm: &WorkbenchVm,
    viewport: Id,
    cmds: &mut Vec<Cmd>,
) -> Rect {
    let btn = d.px(30.0);
    let pad = d.px(4.0);
    let gap = d.px(4.0);
    let top = hud_bottom + d.px(HUD_INSET);
    let bottom = view.bottom() - d.px(12.0);
    let n = Tool::BAR.len() as f32;

    let room = (bottom - top - pad * 2.0).max(0.0);
    // 先收间距，再滚动。按钮宁可滚，也不画到视口外面去。
    let gap = if n * btn + (n - 1.0) * gap <= room {
        gap
    } else {
        0.0
    };
    let wanted = n * btn + (n - 1.0) * gap;
    let content = wanted.min(room);
    if content < btn {
        return Rect::NOTHING;
    }

    let size = vec2(btn + pad * 2.0, content + pad * 2.0);
    let center_y = ((top + bottom) / 2.0).clamp(top + size.y / 2.0, bottom - size.y / 2.0);
    let rect = Rect::from_center_size(
        pos2(view.left() + d.px(12.0) + size.x / 2.0, center_y),
        size,
    );

    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Center)),
    );
    egui::Frame::new()
        .fill(t.bg_elevated)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(radius::LG)
        .inner_margin(Margin::same(pad as i8))
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, gap);
            ui.set_width(btn);
            ui.set_height(content);
            if content < wanted {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| tool_buttons(ui, t, d, vm, viewport, cmds));
            } else {
                tool_buttons(ui, t, d, vm, viewport, cmds);
            }
        });
    rect
}

fn tool_buttons(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    viewport: Id,
    cmds: &mut Vec<Cmd>,
) {
    for tool in Tool::BAR {
        let action = tool.action(&vm.selection);
        let name = match tool {
            Tool::Show => vm.selection.scope_label("显示"),
            Tool::Hide => vm.selection.scope_label("隐藏"),
            Tool::Focus => vm.selection.scope_label("定位"),
            Tool::HideAll => "隐藏全部".to_owned(),
            Tool::ShowAll => "显示全部".to_owned(),
            Tool::Fit => "视图适应".to_owned(),
        };
        let hint = format!("{name} ({})", vm.shortcuts.label(tool.binding()));
        let resp = ui
            .add_enabled(
                action.is_some(),
                widgets::tool_btn(t, d, tool.icon(), false),
            )
            .on_hover_text(hint)
            .on_disabled_hover_text("请先选择对象");
        if resp.clicked() {
            // 按过工具栏也算「在视口里操作」，键盘跟着回到视口。
            ui.memory_mut(|m| m.request_focus(viewport));
            if let Some(action) = action {
                cmds.push(super::tree::model_cmd(action));
            }
        }
    }
}

/// A single anchored menu keeps all five layers accessible on narrow viewports.
pub(super) fn layer_menu(
    ui: &mut Ui,
    d: Density,
    view: &View3dVm,
    wide: bool,
    cmds: &mut Vec<Cmd>,
) {
    let label = if wide {
        format!("{}  图层", ph::STACK)
    } else {
        ph::STACK.to_owned()
    };
    ui.menu_button(RichText::new(label).font(Font::meta(d)), |ui| {
        layer_controls(ui, d, view, cmds);
    })
    .response
    .on_hover_text("轴网、辅助线、等高线、节点和中心线");
}

pub(super) fn layer_controls(ui: &mut Ui, d: Density, view: &View3dVm, cmds: &mut Vec<Cmd>) {
    ui.set_min_width(d.px(138.));
    ui.label(RichText::new("线框图层").font(Font::meta_strong(d)));
    ui.separator();
    for kind in crate::LineKind::ALL {
        let mut active = view.line_layers.is_visible(kind);
        ui.horizontal(|ui| {
            ui.colored_label(Tokens::layer_swatch(kind), "●");
            if ui.checkbox(&mut active, kind.label()).changed() {
                cmds.push(Cmd::SetLineKindVisible {
                    kind,
                    visible: active,
                });
            }
        });
    }
}

const STATS_MAX_W: f32 = 340.0;
/// 读数那一栏至少留这么宽。再窄就只剩一串省略号，不如不画。
const STATS_MIN_VALUE_W: f32 = 96.0;

/// 渲染统计（[`crate::viewport_stats`]）：视口右上角、视图立方体下面的一块读数，一行一项、左名右数。
///
/// 返回它占住的矩形：与工具栏、立方体、HUD 同一条规矩，点在它上面不穿成拾取，从它上面起手的拖拽不带走相机。
///
/// 位置贴着立方体的下沿与视口的右内缩线；立方体没画出来（视口太小）时贴上内缩线。先量字再定框，框随读数
/// 的长短变宽窄、右沿不动。**放不下就整块不画**（回 `Rect::NOTHING`）：出了视口的内缩线、会压到 `avoid` 里哪一块
/// 浮层（HUD、工具栏、底部导航），或者读数那一栏窄得只剩省略号——它是读数，让给控件。
fn stats_panel(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    view: Rect,
    stats: &ViewportStats,
    cube: Rect,
    avoid: &[Rect],
) -> Rect {
    if view.height() < d.px(245.) || view.width() < d.px(280.) {
        return Rect::NOTHING;
    }
    let rows = stats.rows();
    let font = Font::mono_meta(d);
    let inset = d.px(HUD_INSET);
    let (pad_x, pad_y) = (d.px(10.0), d.px(7.0));
    let (col_gap, row_gap) = (d.px(10.0), d.px(3.0));

    let measure = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), t.text_primary)
            .size()
    };
    let (mut label_w, mut value_w, mut row_h) = (0.0_f32, 0.0_f32, 0.0_f32);
    for row in &rows {
        let (label, value) = (measure(row.label), measure(&row.value));
        label_w = label_w.max(label.x);
        value_w = value_w.max(value.x);
        row_h = row_h.max(label.y).max(value.y);
    }
    let (label_w, row_h) = (label_w.ceil(), row_h.ceil());
    // 整块封顶：读数那一栏放不下的截断，全文在悬停里。
    let max_w = d.px(STATS_MAX_W).min(view.width() - inset * 2.0);
    let value_w = value_w.ceil().min(max_w - pad_x * 2.0 - label_w - col_gap);
    if value_w < d.px(STATS_MIN_VALUE_W) {
        return Rect::NOTHING;
    }
    let n = rows.len() as f32;
    let size = vec2(
        pad_x * 2.0 + label_w + col_gap + value_w,
        pad_y * 2.0 + n * row_h + (n - 1.0) * row_gap,
    );
    let top = if cube.is_positive() {
        cube.bottom() + d.px(8.0)
    } else {
        view.top() + inset
    };
    let bounds = view.shrink(inset);
    let strip = Rect::from_min_size(pos2(bounds.left(), top), vec2(bounds.width(), size.y));
    let Some(free) = clear_strip(bounds, strip, avoid, d.px(8.), size.x, bounds.right()) else {
        return Rect::NOTHING;
    };
    let rect = Rect::from_min_size(pos2(free.right() - size.x, top), size);
    if !free.contains_rect(rect) {
        return Rect::NOTHING;
    }

    ui.painter()
        .rect_filled(rect, radius::MD, t.bg_elevated.gamma_multiply(0.92));
    ui.painter().rect_stroke(
        rect,
        radius::MD,
        Stroke::new(1.0, t.border),
        StrokeKind::Inside,
    );
    for (i, row) in rows.iter().enumerate() {
        let y = rect.top() + pad_y + i as f32 * (row_h + row_gap);
        let label_rect = Rect::from_min_size(pos2(rect.left() + pad_x, y), vec2(label_w, row_h));
        let value_rect =
            Rect::from_min_size(pos2(label_rect.right() + col_gap, y), vec2(value_w, row_h));
        stat_cell(ui, label_rect).add(
            egui::Label::new(
                RichText::new(row.label)
                    .font(font.clone())
                    .color(t.text_muted),
            )
            .selectable(false),
        );
        stat_cell(ui, value_rect)
            .add(
                egui::Label::new(
                    RichText::new(&row.value)
                        .font(font.clone())
                        .color(t.text_secondary),
                )
                .truncate()
                .selectable(false),
            )
            .on_hover_text(row.hint.as_str());
    }
    rect
}

/// 渲染统计里的一格：在给定矩形里靠左、竖直居中地摆一枚文字。手工排版，不动父 Ui 的游标。
fn stat_cell(ui: &mut Ui, rect: Rect) -> Ui {
    ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    )
}

const MIN_TEXTURE_PX: f32 = 16.0;

/// 渲染目标的上限，取 wgpu 默认的 `max_texture_dimension_2d`。
/// 超了不是画糊一点，是创建纹理直接失败。
const MAX_TEXTURE_PX: f32 = 8192.0;

/// 视口这块矩形占多少物理像素——渲染目标就该开这么大。
fn wanted_texture_size(view: Vec2, pixels_per_point: f32) -> [u32; 2] {
    let px = |points: f32| {
        (points * pixels_per_point)
            .round()
            .clamp(MIN_TEXTURE_PX, MAX_TEXTURE_PX) as u32
    };
    [px(view.x), px(view.y)]
}

fn pointer_texture_uv(viewport: Vec2, texture: Vec2, pointer: Vec2) -> [f32; 2] {
    let uv = cover_uv(viewport, texture);
    let texture_uv = uv.min + pointer / viewport * uv.size();
    [texture_uv.x, texture_uv.y]
}

/// 悬停预选的最小位移（屏幕点）。小于它就不发新的一发——射线一趟要遍历整库网格，
/// 逐帧发是白烧。5 pt 在 100% 缩放下约等于「换了一根管子」，够灵敏也不抖。
const HOVER_STEP_PX: f32 = 5.0;

/// 纹理 UV 位移折算成屏幕点数。**两个轴要分别折**：UV 的 x / y 各铺满纹理的一整条边，
/// 而视口的宽高比与纹理不同，用视口宽统一归一的话，扁视口里竖直方向的阈值会缩到一两像素
/// （1600×500 的视口、竖直 5 pt 就折成 0.01 个 UV，而阈值是 5/1600 = 0.003），鼠标轻轻一抖
/// 就换一发。这里的折算与 [`pointer_texture_uv`] 的映射严格互逆。
fn hover_step_in_points(rect: Rect, texture: Vec2, delta: Vec2) -> f32 {
    let crop = cover_uv(rect.size(), texture);
    let dx = delta.x * rect.width() / crop.width().max(f32::EPSILON);
    let dy = delta.y * rect.height() / crop.height().max(f32::EPSILON);
    (dx * dx + dy * dy).sqrt()
}

/// 指针掠过视口的悬停预选（E3D 的 active）。四件事：
/// 1. 指针不在视口里 / 落在浮层上 / 正在拖拽（旋转平移）/ 正在滚轮缩放 → 发 `None` 撤色；
/// 2. 位移不足 [`HOVER_STEP_PX`] 就不发（节流）；
/// 3. 同一位置只发一次（egui 每帧都会调 `show`，`hover_pos` 不变时不该重复发）；
/// 4. 上一发的位置记在 egui 的临时数据里，按 `response.id` 分开——将来多视口时互不干扰。
///
/// `camera_busy` 是滚轮缩放：那时指针不动、相机在动，底下的元素一直在换。不撤的话悬停色会
/// 停在缩放前指着的那个元素上，直到鼠标再动——那是错的反馈，比没有更糟。
fn hover_pick(
    ui: &Ui,
    response: &egui::Response,
    rect: Rect,
    view: &View3dVm,
    overlays: &[Rect],
    camera_busy: bool,
    cmds: &mut Vec<Cmd>,
) {
    let id = response.id.with(("hover_pick",view.measurement_active));
    let last: Option<[f32; 2]> = ui.data(|d| d.get_temp(id)).flatten();
    // 拖拽中不悬停：旋转 / 平移时指针底下的东西一直在换，闪成一片。
    // 判「有按键按着」而不是「指针被 egui 占用」——后者在正常悬停时就为真。
    let dragging = ui.ctx().input(|i| i.pointer.any_down());
    let pointer = ui
        .ctx()
        .pointer_hover_pos()
        .filter(|pointer| rect.contains(*pointer))
        .filter(|_| !dragging && !camera_busy && !egui::Popup::is_any_open(ui.ctx()))
        .filter(|p| {
            ui.ctx()
                .layer_id_at(*p)
                .is_none_or(|layer| layer.order <= response.layer_id.order)
        })
        .filter(|pointer| !overlays.iter().any(|overlay| overlay.contains(*pointer)));
    let Some(pointer) = pointer else {
        // 离开视口 / 落在浮层上 / 开始拖拽 / 正在缩放：撤一次就够。
        if last.is_some() {
            ui.data_mut(|d| d.insert_temp(id, None::<[f32; 2]>));
            cmds.push(Cmd::HoverViewport(None));
        }
        return;
    };
    let uv = pointer_texture_uv(rect.size(), view.size, pointer - rect.min);
    if last.is_some_and(|last| {
        let delta = vec2(uv[0] - last[0], uv[1] - last[1]);
        hover_step_in_points(rect, view.size, delta) < HOVER_STEP_PX
    }) {
        return;
    }
    ui.data_mut(|d| d.insert_temp(id, Some(uv)));
    cmds.push(Cmd::HoverViewport(Some(uv)));
}

/// 竖直渐变。egui 没有渐变笔刷，四个顶点各自带色的三角网格就是标准做法。
fn gradient(rect: Rect, top: Color32, bottom: Color32) -> Shape {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    Shape::mesh(mesh)
}

/// 等比裁切铺满时纹理被放大的倍数（屏幕点数 / 纹理像素）。
/// 铺图与拖拽增量折算都要它，所以只算这一处。
fn cover_scale(view: egui::Vec2, texture: egui::Vec2) -> Option<f32> {
    (texture.x > 0.0 && texture.y > 0.0 && view.x > 0.0 && view.y > 0.0)
        .then(|| (view.x / texture.x).max(view.y / texture.y))
}

/// 等比裁切铺满（CSS 的 `object-fit: cover`）：算出该取纹理中间多大一块。
/// 两个方向上取到的比例都 ≤ 1，其中一个正好等于 1。
pub(super) fn cover_uv(view: egui::Vec2, texture: egui::Vec2) -> Rect {
    let Some(scale) = cover_scale(view, texture) else {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    };
    let visible = vec2(view.x / (texture.x * scale), view.y / (texture.y * scale));
    Rect::from_center_size(pos2(0.5, 0.5), visible)
}

/// 屏幕上拖过的点数 -> 渲染纹理上走过的像素。
///
/// 相机要的是渲染目标自己那套像素，而屏幕上一点只对应纹理上 `1/scale` 个像素。
/// 不折算的话，同一段手势在拉宽的视口里转得多、在压窄的视口里转得少——手感
/// 会跟着 dock 分隔条变。
fn texture_delta(view: egui::Vec2, texture: egui::Vec2, delta: Vec2) -> [f32; 2] {
    let scale = cover_scale(view, texture).unwrap_or(1.0);
    [delta.x / scale, delta.y / scale]
}

/// HUD 距视口边的距离（S1 的「HUD状态」规格）。工具栏要按它算自己的上界，
/// 所以从 `hud` 里提出来，不让两处各写一个 14。
const HUD_INSET: f32 = 14.0;

fn hud_h(d: Density) -> f32 {
    d.px(26.0)
}

/// 格距读数：真实长度换成人念得出的单位。
///
/// 宿主的档位是 1/2/5×10ⁿ 毫米，永远落在整数上，所以不留小数位——「1 m」比
/// 「1.0 m」更像一句话。独立壳没有网格（`live` 为假、读数为 0），返回 None
/// 让这一段连同它的分隔线一起消失，而不是显示一个「一格 0 mm」。
fn grid_cell(vm3d: &View3dVm) -> Option<String> {
    let mm = vm3d.grid_cell_mm;
    if !vm3d.live || !mm.is_finite() || mm <= 0.0 {
        return None;
    }
    Some(if mm >= 1_000_000.0 {
        format!("{} km", (mm / 1_000_000.0).round() as i64)
    } else if mm >= 1_000.0 {
        format!("{} m", (mm / 1_000.0).round() as i64)
    } else {
        format!("{} mm", mm.round() as i64)
    })
}

const ROOM_HUD_SINGLE_ROW_MIN_W: f32 = 860.0;

fn hud_base_controls(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm3d: &View3dVm,
    include_room: Option<&RoomViewVm>,
    cmds: &mut Vec<Cmd>,
) {
    let live = vm3d.live;
    let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(d.px(6.0)), Sense::hover());
    ui.painter().circle_filled(
        dot.center(),
        d.px(3.0),
        if live { t.success } else { t.text_muted },
    );
    ui.label(
        RichText::new(if live {
            "实时模型"
        } else {
            "占位纹理 · 未接渲染器"
        })
        .font(Font::mono_meta(d))
        .color(t.text_secondary),
    );
    let (div, _) = ui.allocate_exact_size(vec2(1.0, d.px(12.0)), Sense::hover());
    ui.painter().rect_filled(div, 0, t.border);
    ui.label(
        RichText::new(if live {
            "相机渲染目标"
        } else {
            "实时视口尚未接入"
        })
        .font(Font::mono_meta(d))
        .color(t.text_muted),
    );
    // 比例读数：地面网格一格多长。没有它，网格与三轴只是一组好看的
    // 线——看得见疏密，读不出尺寸，而它们恰恰是视口里唯一的长度参照。
    if let Some(cell) = grid_cell(vm3d) {
        let (div, _) = ui.allocate_exact_size(vec2(1.0, d.px(12.0)), Sense::hover());
        ui.painter().rect_filled(div, 0, t.border);
        ui.label(
            RichText::new(format!("一格 {cell}"))
                .font(Font::mono_meta(d))
                .color(t.text_muted),
        )
        .on_hover_text("地面网格的格距，随相机远近换档");
    }
    // 渲染统计的开关。接着渲染器才有：独立壳没有东西可量。状态跟着 Vm 走（宿主记在设置里），
    // 这里不自己记。
    if live {
        let shown = vm3d.stats.is_some();
        if ui
            .add(widgets::chip(t, d, "统计", shown))
            .on_hover_text(if shown {
                "收起渲染统计"
            } else {
                "渲染统计：显卡、帧率、三角形与网格实例的数量"
            })
            .clicked()
        {
            cmds.push(Cmd::SetViewportStats(!shown));
        }
    }
    if let Some(room) = include_room {
        let (div, _) = ui.allocate_exact_size(vec2(1.0, d.px(12.0)), Sense::hover());
        ui.painter().rect_filled(div, 0, t.border);
        hud_room_controls(ui, t, d, room, cmds);
    }
}

fn hud_room_controls(ui: &mut Ui, t: &Tokens, d: Density, room: &RoomViewVm, cmds: &mut Vec<Cmd>) {
    ui.label(
        RichText::new(format!(
            "{} 房间视图 · {} · 成员 {}",
            ph::DOOR_OPEN,
            room.room_num,
            room.member_count
        ))
        .font(Font::mono_meta(d))
        .color(t.accent_strong),
    );
    let chip = truncation_chip(room);
    if ui
        .add(widgets::chip(t, d, &chip.label, chip.active))
        .on_hover_text(chip.hint)
        .clicked()
    {
        cmds.push(Cmd::SetTubeTruncation(!room.truncate));
    }
    let (scope_label, scope_hint) = room_scope_chip(room.only_room);
    if ui
        .add(widgets::chip(t, d, scope_label, room.only_room))
        .on_hover_text(scope_hint)
        .clicked()
    {
        cmds.push(Cmd::SetRoomViewOnlyRoom(!room.only_room));
    }
    if ui
        .add(widgets::chip(t, d, "退出", false))
        .on_hover_text("退出房间，恢复进入前的视角和可见性")
        .clicked()
    {
        cmds.push(Cmd::Model(ModelAction::ExitIsolate));
    }
}

/// 左上角的 HUD（S1 的「HUD状态」位置与规格：距边 14、高 26、bg-elevated + 1px 边）。
///
/// 房间视图进行中时多出一段徽章（S13-B 稿的「房间视图 · R301」）和「退出」
/// 按钮。返回占住的矩形：HUD 从此有了交互，从它上面起手的点击 / 拖拽不该
/// 穿到拾取与相机上——与工具栏、立方体同一条规矩。
///
/// 接着渲染器时，格距读数后面还有一枚「统计」芯片：拨渲染统计（[`stats_panel`]）展开 / 收起。
fn compact_hud(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    view: Rect,
    vm: &WorkbenchVm,
    cube: bool,
    cmds: &mut Vec<Cmd>,
) -> Rect {
    let inset = d.px(8.);
    let reserve = if cube {
        viewcube::reserved_right(d)
    } else {
        inset
    };
    let width = (view.width() - inset - reserve).min(d.px(if vm.room_view.is_some() {
        328.
    } else {
        192.
    }));
    if width < d.px(82.) || view.height() < d.px(52.) {
        return Rect::NOTHING;
    }
    let rect = Rect::from_min_size(view.min + vec2(inset, inset), vec2(width, d.px(32.)));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("compact-view-info")
            .max_rect(rect.shrink2(vec2(d.px(5.), 0.)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    row.set_clip_rect(ui.clip_rect().intersect(rect));
    row.painter().rect_filled(rect, radius::MD, t.bg_elevated);
    row.painter().rect_stroke(
        rect,
        radius::MD,
        Stroke::new(1., t.border),
        egui::StrokeKind::Inside,
    );
    row.spacing_mut().item_spacing.x = d.px(4.);
    if let Some(room) = &vm.room_view {
        if row
            .add(widgets::chip(
                t,
                d,
                if width < d.px(150.) { ph::X } else { "退出" },
                false,
            ))
            .on_hover_text("退出房间，恢复视角和可见性")
            .clicked()
        {
            cmds.push(Cmd::Model(ModelAction::ExitIsolate));
        }
        if width >= d.px(170.) {
            row.menu_button(ph::DOTS_THREE, |ui| {
                ui.label(format!("{}  ·  成员 {}", room.room_num, room.member_count));
                let chip = truncation_chip(room);
                if ui
                    .selectable_label(chip.active, chip.label)
                    .on_hover_text(chip.hint)
                    .clicked()
                {
                    cmds.push(Cmd::SetTubeTruncation(!room.truncate));
                    ui.close();
                }
                let (scope, hint) = room_scope_chip(room.only_room);
                if ui
                    .selectable_label(room.only_room, scope)
                    .on_hover_text(hint)
                    .clicked()
                {
                    cmds.push(Cmd::SetRoomViewOnlyRoom(!room.only_room));
                    ui.close();
                }
            })
            .response
            .on_hover_text("房间范围与直段截断");
        }
        row.add(
            egui::Label::new(
                RichText::new(&room.room_num)
                    .font(Font::meta_strong(d))
                    .color(t.accent_strong),
            )
            .truncate(),
        )
        .on_hover_text(format!(
            "房间视图 · {} · 成员 {}",
            room.room_num, room.member_count
        ));
    } else if let Some(view) = &vm.view3d {
        if row
            .add(widgets::chip(t, d, "统计", view.stats.is_some()))
            .clicked()
        {
            cmds.push(Cmd::SetViewportStats(view.stats.is_none()));
        }
        let info =
            grid_cell(view).map_or_else(|| "实时模型".to_owned(), |cell| format!("一格 {cell}"));
        row.add(
            egui::Label::new(
                RichText::new(info)
                    .font(Font::meta(d))
                    .color(t.text_secondary),
            )
            .truncate(),
        );
    }
    rect
}

fn hud(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    view: Rect,
    vm3d: &View3dVm,
    room: Option<&RoomViewVm>,
    cmds: &mut Vec<Cmd>,
) -> [Rect; 2] {
    let live = vm3d.live;
    let inset = d.px(HUD_INSET);
    let min_span = viewcube::min_view_span(d);
    let cube_visible = live && view.width() >= min_span && view.height() >= min_span;
    let row1_max_right = if cube_visible {
        (view.right() - viewcube::reserved_right(d)).max(view.left() + inset)
    } else {
        (view.right() - inset).max(view.left() + inset)
    };
    let avail_w = (row1_max_right - (view.left() + inset)).max(0.0);
    // 立方体占去右上角后左侧不足 100px 时，整条 HUD 让位（与立方体、统计面板同一规矩）。
    if cube_visible && avail_w < d.px(100.0) {
        return [Rect::NOTHING, Rect::NOTHING];
    }
    let split_room_row = room.is_some() && avail_w < d.px(ROOM_HUD_SINGLE_ROW_MIN_W);
    let wrap_row1 = avail_w < d.px(if live { 340.0 } else { 380.0 });
    let pad_x = d.px(10.0);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                view.min + vec2(inset, inset),
                pos2(row1_max_right, view.max.y - inset),
            ))
            .layout(if wrap_row1 {
                egui::Layout::top_down(egui::Align::Min)
            } else {
                egui::Layout::left_to_right(egui::Align::Min)
            }),
    );
    let frame = egui::Frame::new()
        .fill(t.bg_elevated)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(radius::MD)
        .inner_margin(egui::Margin::symmetric(
            pad_x as i8,
            if wrap_row1 { d.px(4.0) as i8 } else { 0 },
        ))
        .show(&mut child, |ui| {
            let inline_room = if !split_room_row { room } else { None };
            if wrap_row1 {
                ui.set_max_width((avail_w - pad_x * 2.0).max(0.0));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(d.px(8.0), d.px(4.0));
                    hud_base_controls(ui, t, d, vm3d, inline_room, cmds);
                });
            } else {
                ui.set_height(hud_h(d));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = d.px(10.0);
                    hud_base_controls(ui, t, d, vm3d, inline_room, cmds);
                });
            }
        });
    let row1_rect = frame.response.rect;
    let row2_rect = if split_room_row && let Some(room) = room {
        let drop_below_cube = cube_visible && avail_w < d.px(180.0);
        let row2_top = if drop_below_cube {
            row1_rect
                .bottom()
                .max(view.top() + viewcube::reserved_bottom(d))
                + d.px(6.0)
        } else {
            row1_rect.bottom() + d.px(6.0)
        };
        let row2_max_right = if drop_below_cube {
            (view.right() - inset).max(view.left() + inset)
        } else {
            row1_max_right
        };
        let row2_avail_w = (row2_max_right - (view.left() + inset)).max(0.0);
        let mut child2 = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    pos2(view.left() + inset, row2_top),
                    pos2(row2_max_right, view.max.y - inset),
                ))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let frame2 = egui::Frame::new()
            .fill(t.bg_elevated)
            .stroke(Stroke::new(1.0, t.border))
            .corner_radius(radius::MD)
            .inner_margin(egui::Margin::symmetric(pad_x as i8, d.px(4.0) as i8))
            .show(&mut child2, |ui| {
                ui.set_max_width((row2_avail_w - pad_x * 2.0).max(0.0));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(d.px(8.0), d.px(4.0));
                    hud_room_controls(ui, t, d, room, cmds);
                });
            });
        frame2.response.rect
    } else {
        Rect::NOTHING
    };
    [row1_rect, row2_rect]
}

/// 房间视图 HUD 上那枚「只显示本房间」芯片的字与悬停说明。状态写在字上，点一下拨到另一边。
fn room_scope_chip(only_room: bool) -> (&'static str, &'static str) {
    if only_room {
        (
            "只显示本房间 开",
            "只留这间房的成员与分支。截断开启时也保留同分支在房内或跨墙的管件。\n点击关闭：同一装载范围里的其它模型照常显示。",
        )
    } else {
        (
            "只显示本房间 关",
            "同一装载范围里不属于这间房的模型照常显示，只有这间房的分支在墙上截断。\n点击开启：只留这间房的模型。",
        )
    }
}

/// 房间视图 HUD 上那枚「截断直段」芯片：字、激活态与悬停说明（2026-09-29 直段截断计划 §4.6）。
struct TruncationChip {
    label: String,
    active: bool,
    hint: String,
}

/// 状态写在字上，不只靠颜色：开 / 算着 / 关 / 不可用四态一眼分得出，悬停说清这一刻的段数与原因。
/// 点一下总是把开关拨到另一边；不可用时也照拨，下一次进房间视图生效。
fn truncation_chip(room: &RoomViewVm) -> TruncationChip {
    let (label, active, hint) = match (&room.truncation, room.truncate) {
        (TruncationVm::Unavailable(reason), on) => (
            "截断直段 不可用".to_owned(),
            false,
            format!(
                "{reason}，这次房间视图不截断直段。\n开关记为「{}」，点击切换。",
                if on { "开" } else { "关" }
            ),
        ),
        (_, false) => (
            "截断直段 关".to_owned(),
            false,
            "当前不截断。\n点击开启：管线到断面或边界管件为止，重新进入房间后再显示。".to_owned(),
        ),
        (TruncationVm::Loading { done, total }, true) => (
            "截断直段 开 …".to_owned(),
            true,
            if *total == 0 {
                "正在取房间体。".to_owned()
            } else {
                format!("正在装载房间体（{done} / {total}）。")
            },
        ),
        (TruncationVm::Computing { done, total }, true) => (
            "截断直段 开 …".to_owned(),
            true,
            format!("正在截断直段（{done} / {total}）。"),
        ),
        (
            TruncationVm::Ready {
                cut,
                hidden,
                whole,
                skipped,
                carriers,
                components,
                found,
                parts_hidden,
                route,
            },
            true,
        ) => {
            let state = if *carriers == 0 && *components == 0 && *found == 0 && *parts_hidden == 0 {
                "这间房的成员里既没有挂直段的分支，也没有直管件，没有可截的直段。".to_owned()
            } else if *found == 0 && *parts_hidden > 0 {
                format!(
                    "房间外管件 {parts_hidden} 件不画；场景里没有找到直段或直管件。\n\
                     候选分支 {carriers} 根、直管件 {components} 件。"
                )
            } else if *found == 0 {
                format!(
                    "候选分支 {carriers} 根、直管件 {components} 件，场景里一段都没找到：\
                     所在的 SITE / ZONE 没打开，或者这些分支没有直段。"
                )
            } else {
                let skipped = if *skipped > 0 {
                    format!(" · 未能截断 {skipped} 段")
                } else {
                    String::new()
                };
                let parts = if *parts_hidden > 0 {
                    format!(" · 房间外管件 {parts_hidden} 件不画")
                } else {
                    String::new()
                };
                format!(
                    "只画直段与直管件在房间体内的那一截；管线到断面或边界管件为止，重新进入房间后再显示。\n\
                     截断 {cut} 段 · 房间外 {hidden} 段不画 · 整段在内 {whole} 段{skipped}{parts}。\n\
                     候选分支 {carriers} 根、直管件 {components} 件。"
                )
            };
            let route = route.summary();
            let state = if route.is_empty() {
                state
            } else {
                format!("{state}\n{route}")
            };
            (
                "截断直段 开".to_owned(),
                true,
                format!("{state}\n点击关闭：恢复截断前的显示。"),
            )
        }
    };
    TruncationChip {
        label,
        active,
        hint,
    }
}

/// 没有纹理时的错误态。
///
/// 三维视图只有这一态：占位图是 App 启动时同步载入的，没有「加载中」，
/// 也没有「未初始化」——`vm.view3d` 为 None 只可能是载入失败。M3 接回 Bevy 后
/// 相机还没给出渲染目标的那一段才会有真正的未初始化，到时候再加。
///
/// 底色不铺：渐变已经画在下面了，`pane_note` 的 bg-panel 会把它盖掉，所以这里
/// 用一个背景透明的子 Ui 套住它。
fn note(ui: &mut Ui, t: &Tokens, d: Density, view: Rect) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(view));
    let transparent = Tokens {
        bg_panel: Color32::TRANSPARENT,
        ..*t
    };
    widgets::pane_note(
        &mut child,
        &transparent,
        d,
        widgets::PaneNote {
            state: widgets::PaneState::Error,
            icon: ph::IMAGE_BROKEN,
            text: "占位纹理未能载入",
            detail: Some("assets/textures 下的图缺了或读不了"),
            retry: false,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::View3dVm;
    use egui::Modifiers;

    /// 在一个真的 `egui::Context` 上跑视口，把合成输入喂进去、收命令出来。
    ///
    /// 先空跑一帧再送事件：egui 的命中判定用的是**上一帧**登记的控件矩形，
    /// 头一帧视口这块矩形还不存在，点在哪儿都不算数。
    fn viewport_cmds(frames: Vec<Vec<egui::Event>>) -> Vec<Cmd> {
        viewport_cmds_with(vec2(1600.0, 900.0), frames)
    }

    /// 同上，纹理尺寸可选——「渲染目标跟着视口走」那条要拿它和视口尺寸对照。
    fn viewport_cmds_with(texture: Vec2, frames: Vec<Vec<egui::Event>>) -> Vec<Cmd> {
        viewport_cmds_on(live_vm(texture), frames)
    }

    /// 一个接着实时渲染器的工作台 Vm，测试要改别的字段（如 `room_view`）就在
    /// 返回值上继续摆。
    fn live_vm(texture: Vec2) -> WorkbenchVm {
        WorkbenchVm {
            view3d: Some(View3dVm {
                texture: egui::TextureId::User(0),
                size: texture,
                live: true,
                measurement_active: false,
                camera_rot: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                axis_labels: [None; 3],
                grid_cell_mm: 1_000.0,
                dimension_labels: Vec::new(),
                dimension_projection: None,
                hole_labels: Vec::new(),
                background: None,
                line_layers: crate::LineLayerVisibility::default(),
                stats: None,
            }),
            ..Default::default()
        }
    }

    /// 一份各格都有数的渲染统计。
    fn sample_stats() -> ViewportStats {
        use crate::viewport_stats::{FrameStats, GpuInfo, GpuKind, SceneStats};
        ViewportStats {
            gpu: Some(GpuInfo {
                name: "AMD Radeon RX 590 Series".into(),
                backend: "Vulkan".into(),
                kind: GpuKind::Discrete,
                driver: "AMD proprietary driver".into(),
                driver_info: "24.9.1".into(),
            }),
            gpu_memory_bytes: Some(812 << 20),
            frames: Some(FrameStats {
                fps: 59.8,
                frame_ms: 16.7,
                longest_ms: 21.3,
                p95_ms: 21.3,
                viewport_fps: 59.8,
            }),
            scene: Some(SceneStats {
                instances: 24_381,
                instances_drawn: 5_012,
                triangles: 8_765_432,
                triangles_drawn: 1_234_567,
                meshes: 1_024,
            }),
            target: [2448, 1532],
            target_scale: 2,
            batches: None,
        }
    }

    /// 视口里某一点点下去，发出几条拾取命令。`screen` 是视口（整块屏幕）的大小。
    fn picks_at(screen: Vec2, stats: Option<ViewportStats>, spot: egui::Pos2) -> usize {
        let mut vm = live_vm(vec2(1600.0, 900.0));
        vm.view3d.as_mut().expect("实时视口").stats = stats;
        viewport_cmds_sized(screen, vm, click_at(spot))
            .iter()
            .filter(|cmd| matches!(cmd, Cmd::PickViewport(_)))
            .count()
    }

    /// 沿 HUD 那一行扫一遍，收下点出来的「统计」开关命令（HUD 各段的宽度随字体走，所以是扫而不是写死坐标）。
    fn stats_toggles(vm: &dyn Fn() -> WorkbenchVm) -> Vec<bool> {
        (20..1100)
            .step_by(8)
            .flat_map(|x| viewport_cmds_on(vm(), click_at(pos2(x as f32, 27.0))))
            .filter_map(|cmd| match cmd {
                Cmd::SetViewportStats(on) => Some(on),
                _ => None,
            })
            .collect()
    }

    /// HUD 上的「统计」是把渲染统计拨到另一边：收着时点它发「开」，开着时点它发「关」。开关的状态跟着 Vm 走，
    /// 绘制层不自己记——记了就会与设置里那一格各说各的。
    #[test]
    fn the_hud_stats_chip_flips_the_stats_panel() {
        let off = stats_toggles(&|| live_vm(vec2(1600.0, 900.0)));
        assert!(!off.is_empty(), "HUD 那一行上没有一处点得到「统计」");
        assert!(off.iter().all(|on| *on), "收着时点它该发「开」：{off:?}");

        let on = stats_toggles(&|| {
            let mut vm = live_vm(vec2(1600.0, 900.0));
            vm.view3d.as_mut().expect("实时视口").stats = Some(sample_stats());
            vm
        });
        assert!(!on.is_empty(), "开着时 HUD 上找不到「统计」");
        assert!(on.iter().all(|on| !*on), "开着时点它该发「关」：{on:?}");
    }

    /// 独立壳没有渲染器，没有东西可量：HUD 上不摆这枚开关，摆了也只是一枚按下去什么都不会发生的按钮。
    #[test]
    fn the_stats_chip_needs_a_live_renderer() {
        let toggles = stats_toggles(&|| {
            let mut vm = live_vm(vec2(1600.0, 900.0));
            vm.view3d.as_mut().expect("视口").live = false;
            vm
        });
        assert!(toggles.is_empty(), "独立壳里不该有「统计」：{toggles:?}");
    }

    /// 渲染统计盖住的那一片是读数，不是模型：点在上面不穿成拾取（与工具栏、立方体、HUD 同一条规矩）；
    /// 收着时同一处照常是视口。
    #[test]
    fn clicking_the_stats_panel_does_not_pick_through_it() {
        // 屏幕 1200×700：立方体距右 14、占 y 14..102，面板贴着它的下沿与视口右内缩线往下排。
        let screen = vec2(1200.0, 700.0);
        let spot = pos2(1100.0, 150.0);
        assert_eq!(picks_at(screen, None, spot), 1, "收着时这里就是视口");
        assert_eq!(
            picks_at(screen, Some(sample_stats()), spot),
            0,
            "点在渲染统计上却穿成了拾取"
        );
    }

    /// 滚轮落在渲染统计上不缩放相机——指着一行读数滚一下，模型不该跳走；旁边的空处照常缩放。
    /// 拾取、悬停预选与相机手势挡的是同一块矩形，这一条与上一条一起把它钉住。
    #[test]
    fn scrolling_over_the_stats_panel_does_not_zoom_the_camera() {
        let zooms = |spot: egui::Pos2| {
            let mut vm = live_vm(vec2(1600.0, 900.0));
            vm.view3d.as_mut().expect("实时视口").stats = Some(sample_stats());
            let wheel = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 40.0),
                modifiers: Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            };
            viewport_cmds_on(
                vm,
                vec![
                    vec![egui::Event::PointerMoved(spot)],
                    vec![egui::Event::PointerMoved(spot), wheel],
                ],
            )
            .iter()
            .filter(|cmd| matches!(cmd, Cmd::Camera(CameraGesture::Zoom { .. })))
            .count()
        };
        assert_eq!(
            zooms(pos2(1100.0, 150.0)),
            0,
            "滚轮落在渲染统计上却缩放了相机"
        );
        assert!(zooms(pos2(600.0, 350.0)) > 0, "空处的滚轮该照常缩放");
    }

    fn vm_with_pipe_caption() -> WorkbenchVm {
        use crate::mbd::{Drawing, Kind, Label, Presentation, Projection, Record};
        use crate::vm::{DimensionsDataVm, DimensionsVm};
        let mut vm = live_vm(vec2(1200., 700.));
        vm.view3d.as_mut().unwrap().dimension_projection = Some(Projection {
            clip_from_mm: glam::Mat4::IDENTITY.to_cols_array_2d(),
            obstacles_mm: Default::default(),
        });
        let record = Record {
            id: "caption".into(),
            label: Some(Label {
                anchor: [0., 0., 0.5],
                text: "1000".into(),
            }),
            kind: Kind::Text,
            category: Kind::Text,
            presentation: Presentation::Plain,
            lines: vec![],
            detail: false,
            companion_of: None,
            function: None,
            isoline: None,
            object: None,
            height_mm: None,
            text_dir: None,
            text_up: None,
        };
        vm.dimensions = DimensionsVm::Ready(DimensionsDataVm {
            refno: RefU64(42),
            drawing: Drawing {
                records: vec![record],
                ..Default::default()
            }
            .into(),
            ..Default::default()
        });
        vm
    }

    #[test]
    fn mbd_caption_consumes_a_click_except_when_measuring() {
        let mut vm = vm_with_pipe_caption();
        let at = pos2(600., 350.);
        let normal = viewport_cmds_on(vm.clone(), click_at(at));
        assert!(
            !normal
                .iter()
                .any(|c| matches!(c, Cmd::PickViewport(_) | Cmd::HoverViewport(Some(_)))),
            "{normal:?}"
        );
        vm.measuring = true;
        let measuring = viewport_cmds_on(vm, click_at(at));
        assert!(
            measuring.iter().any(|c| matches!(c, Cmd::PickViewport(_))),
            "{measuring:?}"
        );
    }

    #[test]
    fn pipe_stroke_reserves_only_plain_clicks_and_allows_measurement_and_zoom() {
        let mut vm = vm_with_pipe_caption();
        let crate::vm::DimensionsVm::Ready(data) = &mut vm.dimensions else { unreachable!() };
        let record = &mut std::sync::Arc::make_mut(&mut data.drawing).records[0];
        record.kind = crate::mbd::Kind::Line;
        record.category = record.kind;
        record.label = None;
        record.lines.push(crate::mbd::Line { from: [-0.3, 0., 0.5], to: [0.3, 0., 0.5] });
        let at = pos2(600., 352.);
        let picks = |vm, events| viewport_cmds_on(vm, events).iter().any(|cmd| matches!(cmd, Cmd::PickViewport(_)));
        assert!(!picks(vm.clone(), click_at(at)));
        assert!(picks(vm.clone(), click_at(pos2(600., 362.))));
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., 40.),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        };
        let zoom = viewport_cmds_on(
            vm.clone(),
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![egui::Event::PointerMoved(at), wheel],
            ],
        );
        assert!(
            zoom.iter().any(|cmd| matches!(cmd, Cmd::Camera(CameraGesture::Zoom { .. }))),
            "{zoom:?}"
        );
        vm.measuring = true;
        assert!(picks(vm, click_at(at)));
    }

    #[test]
    fn pipe_overlay_tracks_theme_and_keeps_spatial_labels_when_closed() {
        fn texts(shape: &Shape, out: &mut Vec<(String, Color32)>) {
            match shape {
                Shape::Text(text) if text.override_text_color.is_none() => {
                    out.push((text.galley.text().to_owned(), text.fallback_color));
                }
                Shape::Vec(children) => {
                    for child in children {
                        texts(child, out);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(1200., 700.));
        let paint = |vm: &WorkbenchVm, t: Tokens| {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            });
            egui::Area::new(egui::Id::unique("mbd-spatial-viewport"))
                .fade_in(false)
                .fixed_pos(rect.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(rect.size());
                    ui.set_max_size(rect.size());
                    show(ui, &t, Density::Standard, vm, &mut Vec::new());
                });
            let mut frame = ctx.end_pass();
            let mut labels = Vec::new();
            for clipped in &frame.shapes {
                texts(&clipped.shape, &mut labels);
            }
            frame.textures_delta.clear();
            labels
        };
        let mut vm = vm_with_pipe_caption();
        vm.view3d
            .as_mut()
            .unwrap()
            .dimension_labels
            .push(DimensionLabelVm {
                uv: [0.75, 0.5],
                text: "91.24 mm".into(),
            });
        paint(&vm, Tokens::light());
        for t in [Tokens::light(), Tokens::dark()] {
            let labels = paint(&vm, t);
            assert!(
                labels.iter().any(|(text, _)| text == "91.24 mm"),
                "{labels:?}"
            );
            assert!(
                labels.contains(&("1000".into(), t.text_primary)),
                "{labels:?}"
            );
        }
        vm.dimensions = crate::vm::DimensionsVm::Off;
        let labels = paint(&vm, Tokens::dark());
        assert!(labels.iter().any(|(text, _)| text == "91.24 mm"));
        assert!(!labels.iter().any(|(text, _)| text == "1000"));
    }

    #[test]
    fn dimensions_and_navigation_do_not_pick_through_floating_panels() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(1200., 700.));
        let tree = Rect::from_min_size(pos2(12., 12.), vec2(272., 480.));
        let props = Rect::from_min_size(pos2(908., 114.), vec2(280., 380.));
        let mut vm = live_vm(rect.size());
        vm.dimensions = crate::vm::DimensionsVm::Loading(RefU64(1));
        let mut frame = |events| {
            let mut cmds = Vec::new();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show_with_panels(
                        ui,
                        &Tokens::light(),
                        Density::Standard,
                        &vm,
                        &mut cmds,
                        vec![tree, props],
                    );
                },
            );
            out.textures_delta.clear();
            cmds
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        for point in [tree.center(), props.center(), pos2(330., 60.)] {
            let commands: Vec<_> = click_at(point).into_iter().flat_map(&mut frame).collect();
            assert!(
                !commands
                    .iter()
                    .any(|c| matches!(c, Cmd::PickViewport(_) | Cmd::Camera(_))),
                "{point:?}: {commands:?}"
            );
        }
        let commands: Vec<_> = click_at(pos2(697., 390.))
            .into_iter()
            .flat_map(&mut frame)
            .collect();
        assert!(commands.iter().any(|c| matches!(c, Cmd::PickViewport(_))));
    }

    #[test]
    fn navigation_returns_to_selection_without_picking_on_release() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(1200., 700.));
        let vm = live_vm(rect.size());
        let frame = |events| {
            let mut cmds = Vec::new();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show(ui, &Tokens::light(), Density::Standard, &vm, &mut cmds);
                },
            );
            out.textures_delta.clear();
            assert!(
                !cmds.iter().any(|c| matches!(c, Cmd::PickViewport(_))),
                "{cmds:?}"
            );
        };
        frame(vec![]);
        for events in click_at(pos2(480., 662.)) {
            frame(events);
        }
        let active = || {
            ctx.data(|m| m.get_temp::<bool>(egui::Id::unique("wb-navigation-active")))
                .unwrap_or_default()
        };
        assert!(active());
        ctx.data_mut(|m| m.insert_temp(egui::Id::unique("wb-select"), true));
        frame(vec![]);
        assert!(!active());
    }

    #[test]
    fn pipe_controls_consume_pointer_and_wheel_inside_the_panel() {
        let mut vm = live_vm(vec2(1200.0, 700.0));
        vm.dimensions = crate::vm::DimensionsVm::Loading(RefU64(123));
        let spot = pos2(124., 70.);
        let mut events = click_at(spot);
        events.push(vec![
            egui::Event::PointerMoved(spot),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., 40.),
                modifiers: Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ]);
        let cmds = viewport_cmds_on(vm, events);
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                Cmd::PickViewport(_) | Cmd::Camera(_) | Cmd::HoverViewport(Some(_))
            )),
            "{cmds:?}"
        );
    }

    /// 放不下就整块不画，不压到别的浮层上：视口矮到面板会伸出底边（或压上底部导航）时，那一片照常是视口，
    /// 点得到模型。窄到读数那一栏只剩省略号时同理。
    #[test]
    fn the_stats_panel_gives_way_when_it_does_not_fit() {
        // 200 高：立方体照画（占到 y 102），面板从 110 起要一百多点高，放不下。
        assert_eq!(
            picks_at(
                vec2(1200.0, 200.0),
                Some(sample_stats()),
                pos2(1100.0, 150.0)
            ),
            1,
            "视口太矮时渲染统计该让位"
        );
        // 150 宽：去掉内缩与名字那一栏，读数只剩几十点宽。点在工具栏右边、立方体下面的空处。
        assert_eq!(
            picks_at(vec2(150.0, 700.0), Some(sample_stats()), pos2(100.0, 150.0)),
            1,
            "视口太窄时渲染统计该让位"
        );
    }

    /// 纹理 UV → 视口点：等比裁切裁掉的那一圈回 None，其余落在视口矩形内；与拾取那一路
    /// （`pointer_texture_uv`）互为反函数。尺寸标注文字与轴标签都走它。
    #[test]
    fn texture_uv_maps_back_onto_the_viewport_and_drops_the_cropped_band() {
        // 视口 2:1，纹理 1:1：上下各裁掉四分之一。
        let view = Rect::from_min_size(pos2(10.0, 20.0), vec2(200.0, 100.0));
        let texture = vec2(400.0, 400.0);
        let uv_rect = cover_uv(view.size(), texture);
        assert_eq!(
            texture_uv_to_view(view, uv_rect, [0.5, 0.5]),
            Some(pos2(110.0, 70.0))
        );
        assert_eq!(
            texture_uv_to_view(view, uv_rect, [0.5, 0.1]),
            None,
            "裁掉的上带"
        );
        let pointer = vec2(50.0, 25.0);
        let uv = pointer_texture_uv(view.size(), texture, pointer);
        let back = texture_uv_to_view(view, uv_rect, uv).expect("在画内");
        assert!((back - (view.min + pointer)).length() < 1e-3);
    }

    #[test]
    fn the_hud_reads_the_cell_out_in_human_units() {
        let mut vm3d = live_vm(vec2(1600.0, 900.0)).view3d.expect("实时视口");
        // 宿主的档位是 1/2/5×10ⁿ 毫米，所以这几个就是读数会遇到的全部形状。
        for (mm, text) in [
            (1.0, "1 mm"),
            (20.0, "20 mm"),
            (500.0, "500 mm"),
            (1_000.0, "1 m"),
            (2_000.0, "2 m"),
            (200_000.0, "200 m"),
            (1_000_000.0, "1 km"),
        ] {
            vm3d.grid_cell_mm = mm;
            assert_eq!(grid_cell(&vm3d).as_deref(), Some(text), "{mm} mm 的读数");
        }
        // 独立壳没有网格，这一段连同它的分隔线一起消失，而不是显示「一格 0 mm」。
        vm3d.live = false;
        assert_eq!(grid_cell(&vm3d), None);
        vm3d.live = true;
        vm3d.grid_cell_mm = 0.0;
        assert_eq!(grid_cell(&vm3d), None);
    }

    /// 同上，工作台 Vm 由调用方给。
    fn viewport_cmds_on(vm: WorkbenchVm, frames: Vec<Vec<egui::Event>>) -> Vec<Cmd> {
        viewport_cmds_sized(vec2(1200.0, 700.0), vm, frames)
    }

    /// 同上，视口（整块屏幕）的大小也由调用方给——浮层放不下时让不让位，要拿小视口试。
    fn viewport_cmds_sized(
        screen: Vec2,
        vm: WorkbenchVm,
        frames: Vec<Vec<egui::Event>>,
    ) -> Vec<Cmd> {
        let ctx = egui::Context::default();
        let t = crate::style::theme_tokens::current();
        let d = Density::Standard;
        let screen = Rect::from_min_size(pos2(0.0, 0.0), screen);

        let mut frame = |events: Vec<egui::Event>| {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            });
            let mut cmds = Vec::new();
            // 用 Area 而不是 CentralPanel：宿主装配工作台时用的就是 Area，
            // 让这里的取尺寸方式和真机一致。
            egui::Area::new(egui::Id::unique("test-viewport"))
                .fixed_pos(screen.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(screen.size());
                    ui.set_max_size(screen.size());
                    show(ui, &t, d, &vm, &mut cmds);
                });
            // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
            ctx.end_pass().textures_delta.clear();
            cmds
        };
        // 空跑一帧登记控件矩形，之后每一批事件一帧。
        frame(Vec::new());
        frames.into_iter().flat_map(&mut frame).collect()
    }

    /// 一次点击摊成三帧：移过去、按下、抬起。真机上按下与抬起本来就跨帧，
    /// 挤进一帧 egui 判不出这是一次点击。
    fn click_at(pointer: egui::Pos2) -> Vec<Vec<egui::Event>> {
        let button = |pressed| {
            vec![egui::Event::PointerButton {
                pos: pointer,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]
        };
        vec![
            vec![egui::Event::PointerMoved(pointer)],
            button(true),
            button(false),
        ]
    }

    #[test]
    fn secondary_click_requests_one_ray_without_using_the_previous_primary() {
        let mut vm = live_vm(vec2(1600., 900.));
        vm.selection = Selection::single(RefU64(42));
        let mut frames = click_at(pos2(524., 367.));
        for e in frames.iter_mut().flatten() {
            if let egui::Event::PointerButton { button, .. } = e {
                *button = egui::PointerButton::Secondary;
            }
        }
        frames.push(vec![]);
        let cmds = viewport_cmds_on(vm, frames);
        assert_eq!(
            cmds.iter()
                .filter(|c| matches!(c, Cmd::PickViewport(_)))
                .count(),
            1
        );
        assert!(!cmds.iter().any(|c| matches!(
            c,
            Cmd::SelectElement(_)
                | Cmd::SetSelection(_)
                | Cmd::ChooseViewport { .. }
                | Cmd::Model(_)
        )));
    }

    /// 悬停预选：指针在视口里移动会发 `HoverViewport(Some(uv))`，离开视口发 `None`。
    /// 悬停是「指着」而不是「点中了」，与 `PickViewport` 分开——两者混在一起会让一次悬停变成一次选中。
    #[test]
    fn hovering_the_viewport_emits_a_hover_and_leaving_clears_it() {
        let hovers = |cmds: &[Cmd]| -> Vec<Option<[f32; 2]>> {
            cmds.iter()
                .filter_map(|cmd| match cmd {
                    Cmd::HoverViewport(uv) => Some(*uv),
                    _ => None,
                })
                .collect()
        };
        // 移到视口中央：至少一发 Some，且 UV 落在纹理里。
        let inside = viewport_cmds(vec![vec![egui::Event::PointerMoved(pos2(600.0, 350.0))]]);
        let sent = hovers(&inside);
        let uv = sent.last().copied().flatten().expect("视口里应当发悬停");
        assert!(
            (0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]),
            "悬停 UV 落到纹理外面去了：{uv:?}"
        );
        assert!(
            !inside.iter().any(|cmd| matches!(cmd, Cmd::PickViewport(_))),
            "悬停不该变成拾取：{inside:?}"
        );

        // 移出视口：撤一次（`None`），不会重复撤。
        let mut frames = vec![vec![egui::Event::PointerMoved(pos2(600.0, 350.0))]];
        frames.push(vec![egui::Event::PointerMoved(pos2(5000.0, 5000.0))]);
        let outside = hovers(&viewport_cmds(frames));
        assert!(
            outside.contains(&None),
            "指针离开视口要撤掉悬停色：{outside:?}"
        );
        assert_eq!(
            outside.iter().filter(|uv| uv.is_none()).count(),
            1,
            "撤色只该发一次：{outside:?}"
        );
    }

    /// 节流：同一位置连着报两帧只发一次；位移超过 `HOVER_STEP_PX` 才发第二发。
    #[test]
    fn hover_is_throttled_by_pointer_movement() {
        let hovers = |cmds: &[Cmd]| -> usize {
            cmds.iter()
                .filter(|cmd| matches!(cmd, Cmd::HoverViewport(_)))
                .count()
        };
        let same_spot = viewport_cmds(vec![
            vec![egui::Event::PointerMoved(pos2(600.0, 350.0))],
            vec![egui::Event::PointerMoved(pos2(600.0, 350.0))],
        ]);
        assert_eq!(hovers(&same_spot), 1, "同一位置不该重复发：{same_spot:?}");

        // 1 pt 位移小于阈值，不发。
        let tiny = viewport_cmds(vec![
            vec![egui::Event::PointerMoved(pos2(600.0, 350.0))],
            vec![egui::Event::PointerMoved(pos2(601.0, 350.0))],
        ]);
        assert_eq!(hovers(&tiny), 1, "1 pt 位移不该发：{tiny:?}");

        // 40 pt 位移超过阈值，发第二发。
        let moved = viewport_cmds(vec![
            vec![egui::Event::PointerMoved(pos2(600.0, 350.0))],
            vec![egui::Event::PointerMoved(pos2(640.0, 350.0))],
        ]);
        assert_eq!(hovers(&moved), 2, "40 pt 位移要发：{moved:?}");
    }

    /// 节流阈值按屏幕点数算，**两个轴各自折算**。用视口宽度统一归一的话，扁视口里竖直方向的
    /// 阈值会被压到一两像素——鼠标竖着轻轻一抖就换一发射线，正对着「别白烧」的反面。
    #[test]
    fn hover_throttle_holds_on_the_vertical_axis_in_a_wide_viewport() {
        let hovers = |cmds: &[Cmd]| -> usize {
            cmds.iter()
                .filter(|cmd| matches!(cmd, Cmd::HoverViewport(_)))
                .count()
        };
        // 折算本身：1200×700 的视口、纹理同尺寸，竖直 3 pt 应折回 3 pt（不是 3×700/1200）。
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 700.0));
        let delta = vec2(0.0, 3.0 / 700.0);
        assert!(
            (hover_step_in_points(rect, vec2(1200.0, 700.0), delta) - 3.0).abs() < 1e-3,
            "竖直位移要按高度折回点数"
        );
        // 竖直 3 pt：低于阈值，不该发第二发。
        let vertical_tiny = viewport_cmds(vec![
            vec![egui::Event::PointerMoved(pos2(600.0, 350.0))],
            vec![egui::Event::PointerMoved(pos2(600.0, 353.0))],
        ]);
        assert_eq!(
            hovers(&vertical_tiny),
            1,
            "竖直 3 pt 不该发：{vertical_tiny:?}"
        );
        // 竖直 40 pt：超过阈值，要发。
        let vertical = viewport_cmds(vec![
            vec![egui::Event::PointerMoved(pos2(600.0, 300.0))],
            vec![egui::Event::PointerMoved(pos2(600.0, 340.0))],
        ]);
        assert_eq!(hovers(&vertical), 2, "竖直 40 pt 要发：{vertical:?}");
    }

    /// 滚轮缩放时指针不动、相机在动，底下的元素一直在换：悬停色必须撤掉，否则会停在
    /// 缩放前指着的那个元素上，直到鼠标再动一次——那是错的反馈。
    #[test]
    fn zooming_clears_the_hover_instead_of_leaving_it_on_a_stale_element() {
        let hovers = |cmds: &[Cmd]| -> Vec<Option<[f32; 2]>> {
            cmds.iter()
                .filter_map(|cmd| match cmd {
                    Cmd::HoverViewport(uv) => Some(*uv),
                    _ => None,
                })
                .collect()
        };
        // 先移进视口指着某处，再在同一位置滚一格滚轮。
        let frames = vec![
            vec![egui::Event::PointerMoved(pos2(600.0, 350.0))],
            vec![
                egui::Event::PointerMoved(pos2(600.0, 350.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, 40.0),
                    modifiers: Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                },
            ],
        ];
        let sent = hovers(&viewport_cmds(frames));
        assert!(sent.contains(&None), "滚轮缩放要撤掉悬停色：{sent:?}");
        // 撤了之后不该在同一帧又发一发 Some 把它盖回去。
        let last = sent.last().copied().flatten();
        assert_eq!(last, None, "缩放这一帧末态应是无悬停：{sent:?}");
    }

    /// 在视口里点一下，得发得出拾取命令。
    ///
    /// 这一半只有真机上有人拿鼠标点才走得到，坏了看到的只是「点了没反应」，
    /// 分不清是命令没发出来、还是宿主没接住。钉在这儿，下回能分得清。
    #[test]
    fn clicking_the_viewport_emits_a_pick() {
        let cmds = viewport_cmds(click_at(pos2(600.0, 350.0)));
        let picks: Vec<_> = cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::PickViewport(request) => Some(request.uv),
                _ => None,
            })
            .collect();
        assert_eq!(picks.len(), 1, "视口里点一下没发出拾取命令：{cmds:?}");
        let [u, v] = picks[0];
        assert!(
            (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v),
            "拾取 UV 落到纹理外面去了：{:?}",
            picks[0]
        );
    }

    /// 左键 / 中键拖 = 平移，右键拖 = 旋转。
    #[test]
    fn left_and_middle_pan_while_right_orbits() {
        let motion_of = |button| {
            let from = pos2(600.0, 350.0);
            let to = pos2(640.0, 350.0);
            let press = |pos, pressed| {
                vec![egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]
            };
            viewport_cmds(vec![
                vec![egui::Event::PointerMoved(from)],
                press(from, true),
                vec![egui::Event::PointerMoved(to)],
                press(to, false),
            ])
            .into_iter()
            .find_map(|cmd| match cmd {
                Cmd::Camera(CameraGesture::Begin { motion, .. }) => Some(motion),
                _ => None,
            })
        };

        assert_eq!(
            motion_of(egui::PointerButton::Primary),
            Some(CameraMotion::Pan)
        );
        assert_eq!(
            motion_of(egui::PointerButton::Middle),
            Some(CameraMotion::Pan)
        );
        assert_eq!(
            motion_of(egui::PointerButton::Secondary),
            Some(CameraMotion::Orbit)
        );
    }

    /// 点在工具栏上不该穿成一次拾取——「按显示按钮的同时选中了背后的管子」。
    #[test]
    fn clicking_the_toolbar_does_not_pick_through_it() {
        // 新版底部居中导航的适应按钮既要发出命令，也必须挡住同一位置的拾取。
        let cmds = viewport_cmds(click_at(pos2(592.0, 662.0)));
        assert_eq!(
            cmds.iter()
                .filter(|c| matches!(c, Cmd::Model(crate::ModelAction::FitAll)))
                .count(),
            1,
            "{cmds:?}"
        );
        assert!(
            !cmds.iter().any(|cmd| matches!(cmd, Cmd::PickViewport(_))),
            "点在工具栏上却穿成了拾取：{cmds:?}"
        );
    }

    /// 显示按钮只能触发一次显示，不能把点击传给模型。
    #[test]
    fn click_on_show_guide_emits_one_display_action_without_picking() {
        let mut vm = live_vm(vec2(1200., 700.));
        vm.data_source_ok = true;
        vm.scene_empty = true;
        vm.selection = Selection::single(RefU64(1));
        let p = pos2(600., 380.);
        let actions = viewport_cmds_on(vm.clone(), click_at(p));
        assert_eq!(actions.iter().filter(|a| matches!(a, Cmd::Model(ModelAction::SetVisible {refnos,visible:true}) if refnos == &[RefU64(1)])).count(),1,"{actions:?}");
        assert!(
            !actions
                .iter()
                .any(|a| matches!(a, Cmd::PickViewport(_) | Cmd::Camera(_)))
        );
        vm.display.pending = 1;
        let actions = viewport_cmds_on(vm, click_at(p));
        assert!(!actions.iter().any(|a| matches!(
            a,
            Cmd::Model(ModelAction::SetVisible { .. }) | Cmd::PickViewport(_)
        )));
    }

    #[test]
    fn small_empty_view_keeps_the_display_button_above_navigation() {
        for (height, y) in [(115., 35.), (160., 62.), (84., 42.)] {
            let size = vec2(350., height);
            let mut vm = live_vm(size);
            vm.data_source_ok = true;
            vm.scene_empty = true;
            vm.selection = Selection::single(RefU64(8));
            let actions = viewport_cmds_sized(size, vm, click_at(pos2(175., y)));
            assert!(
                actions.iter().any(|a| matches!(
                    a,
                    Cmd::Model(ModelAction::SetVisible { visible: true, .. })
                )),
                "{height}: {actions:?}"
            );
            assert!(
                !actions
                    .iter()
                    .any(|a| matches!(a, Cmd::PickViewport(_) | Cmd::Camera(_)))
            );
        }
    }

    #[test]
    fn selection_toolbar_uses_primary_and_consumes_quick_press_drag_and_wheel() {
        let mut vm = live_vm(vec2(1200., 700.));
        vm.display.shown = 2;
        vm.selection = Selection::from_ordered(&[RefU64(1), RefU64(2)]);
        vm.measurement_projection = Some(glam::Mat4::IDENTITY.to_cols_array_2d());
        vm.selection_bounds_mm = Some((RefU64(2), [[0., 0., 0.5]; 2]));
        let position = pos2(633., 320.);
        let mut frames = click_at(position);
        frames.push(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., 120.),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        }]);
        let cmds = viewport_cmds_on(vm.clone(), frames);
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, Cmd::PickViewport(_) | Cmd::Camera(_))),
            "{cmds:?}"
        );
        let mut frames = click_at(position);
        frames.insert(2, vec![egui::Event::PointerMoved(pos2(520., 410.))]);
        let cmds = viewport_cmds_on(vm.clone(), frames);
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, Cmd::PickViewport(_) | Cmd::Camera(_))),
            "{cmds:?}"
        );
        vm.hide_selection_toolbar = true;
        assert!(
            viewport_cmds_on(vm, click_at(position))
                .iter()
                .any(|c| matches!(c, Cmd::PickViewport(_)))
        );
    }

    fn room_view(truncate: bool, truncation: TruncationVm) -> RoomViewVm {
        RoomViewVm {
            room: RefU64(7),
            room_num: "R301".into(),
            member_count: 128,
            truncate,
            only_room: false,
            truncation,
        }
    }

    fn ready(cut: usize, hidden: usize, whole: usize, skipped: usize) -> TruncationVm {
        TruncationVm::Ready {
            cut,
            hidden,
            whole,
            skipped,
            carriers: 2,
            components: 1,
            found: cut + hidden + whole + skipped,
            parts_hidden: 0,
            route: Default::default(),
        }
    }

    /// 候选有几根，场景里却一段都没找到。
    fn found_none(carriers: usize, components: usize) -> TruncationVm {
        TruncationVm::Ready {
            cut: 0,
            hidden: 0,
            whole: 0,
            skipped: 0,
            carriers,
            components,
            found: 0,
            parts_hidden: 0,
            route: Default::default(),
        }
    }

    #[test]
    fn r124_summary_exposes_partial_coverage_without_losing_other_counts() {
        let mut vm = ready(1, 2, 3, 0);
        if let TruncationVm::Ready { route, .. } = &mut vm {
            *route = crate::vm::RouteClipStats {
                crossing: 3,
                stopped: 2,
                revealed: 2,
                unknown: 1,
                incomplete: true,
            };
        }
        let hint = truncation_chip(&room_view(true, vm)).hint;
        for expected in [
            "截止后隐藏 2 件",
            "跨墙保留 3 件",
            "补回相交管件 2 件",
            "网格无法判定 1 件",
            "分支清单不完整",
        ] {
            assert!(hint.contains(expected), "{hint}");
        }
    }

    /// 「截断直段」四态写在字上：开 / 算着 / 关 / 不可用，悬停说清这一刻的段数与原因。
    #[test]
    fn the_truncation_chip_says_its_state_in_words() {
        let on = truncation_chip(&room_view(true, ready(3, 5, 7, 0)));
        assert_eq!((on.label.as_str(), on.active), ("截断直段 开", true));
        assert!(
            on.hint
                .contains("截断 3 段 · 房间外 5 段不画 · 整段在内 7 段"),
            "{}",
            on.hint
        );
        assert!(!on.hint.contains("未能截断"), "{}", on.hint);
        assert!(
            on.hint.contains("候选分支 2 根、直管件 1 件"),
            "{}",
            on.hint
        );
        let skipped = truncation_chip(&room_view(true, ready(1, 0, 0, 2)));
        assert!(skipped.hint.contains("未能截断 2 段"), "{}", skipped.hint);

        // 一段都没截到：不报一串零，说候选几根、为什么没截到。
        let missing = truncation_chip(&room_view(true, found_none(4, 2)));
        assert_eq!(missing.label, "截断直段 开");
        assert!(
            missing
                .hint
                .contains("候选分支 4 根、直管件 2 件，场景里一段都没找到"),
            "{}",
            missing.hint
        );
        assert!(missing.hint.contains("SITE / ZONE"), "{}", missing.hint);
        assert!(!missing.hint.contains("截断 0 段"), "{}", missing.hint);
        let none = truncation_chip(&room_view(true, found_none(0, 0)));
        assert!(none.hint.contains("没有可截的直段"), "{}", none.hint);

        let busy = truncation_chip(&room_view(
            true,
            TruncationVm::Computing {
                done: 40,
                total: 120,
            },
        ));
        assert_eq!((busy.label.as_str(), busy.active), ("截断直段 开 …", true));
        assert!(busy.hint.contains("40 / 120"), "{}", busy.hint);
        let loading = truncation_chip(&room_view(
            true,
            TruncationVm::Loading { done: 0, total: 0 },
        ));
        assert_eq!(loading.label, "截断直段 开 …");

        let off = truncation_chip(&room_view(false, ready(0, 0, 0, 0)));
        assert_eq!((off.label.as_str(), off.active), ("截断直段 关", false));

        let broken = truncation_chip(&room_view(
            true,
            TruncationVm::Unavailable("房间体缺 2 块面板网格".into()),
        ));
        assert_eq!(
            (broken.label.as_str(), broken.active),
            ("截断直段 不可用", false)
        );
        assert!(
            broken.hint.contains("房间体缺 2 块面板网格"),
            "{}",
            broken.hint
        );
        assert!(broken.hint.contains("「开」"), "{}", broken.hint);
    }

    /// 点「截断直段」芯片是把开关拨到另一边：开着时点出来的是「关」，不是拾取，也不是退出。
    /// HUD 里各段的宽度随字体走，所以沿着 HUD 那一行扫一遍，看有没有一处点得到它。
    #[test]
    fn clicking_the_truncation_chip_flips_the_switch() {
        let clicks: Vec<Vec<Cmd>> = (20..1100)
            .step_by(16)
            .map(|x| {
                let mut vm = live_vm(vec2(1600.0, 900.0));
                vm.room_view = Some(room_view(true, ready(1, 1, 1, 0)));
                viewport_cmds_on(vm, click_at(pos2(x as f32, 27.0)))
            })
            .collect();
        assert!(
            clicks
                .iter()
                .any(|cmds| cmds.contains(&Cmd::SetTubeTruncation(false))),
            "HUD 那一行上没有一处点得到「截断直段」"
        );
        assert!(
            clicks
                .iter()
                .all(|cmds| !cmds.contains(&Cmd::SetTubeTruncation(true))),
            "开着时点它不该发「开」"
        );
    }

    #[test]
    fn clicking_the_hud_does_not_pick_through_it() {
        let mut vm = live_vm(vec2(1600.0, 900.0));
        vm.room_view = Some(room_view(true, ready(0, 0, 0, 0)));
        // HUD 距边 14、高 26，(20, 27) 落在它的框里。
        let cmds = viewport_cmds_on(vm, click_at(pos2(20.0, 27.0)));
        assert!(
            !cmds.iter().any(|cmd| matches!(cmd, Cmd::PickViewport(_))),
            "点在 HUD 上却穿成了拾取：{cmds:?}"
        );
    }

    /// 点在视图立方体上发出的是视角跳转，不是模型拾取。恒等姿态下立方体只露
    /// 「前」面，点它的中心格 = 请求北向正视（世界系 forward -Z、up +Y）。
    /// 方向错半个符号，立方体会把人带到背面去，所以连数值一起钉死。
    #[test]
    fn clicking_the_viewcube_snaps_the_view_instead_of_picking() {
        // 立方体占位：距右 14、边长 88，屏幕 1200 宽 → 中心 (1142, 58)。
        let cmds = viewport_cmds(click_at(pos2(1142.0, 58.0)));
        assert!(
            !cmds.iter().any(|cmd| matches!(cmd, Cmd::PickViewport(_))),
            "点在立方体上却穿成了拾取：{cmds:?}"
        );
        let snap = cmds.iter().find_map(|cmd| match cmd {
            Cmd::SnapView { forward, up, fit } => Some((*forward, *up, *fit)),
            _ => None,
        });
        assert_eq!(
            snap,
            Some(([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], false)),
            "点「前」面中心该请求北向视角：{cmds:?}"
        );
    }

    /// Home 键在立方体左上角：点它要求「回等距初始视角 + 拉到全景」，fit 必须为真
    /// ——这正是它与普通面点击的分别，丢了 fit 它就退化成一枚普通角区。
    #[test]
    fn the_home_button_snaps_and_fits() {
        let cmds = viewport_cmds(click_at(pos2(1106.0, 22.0)));
        let fit = cmds.iter().find_map(|cmd| match cmd {
            Cmd::SnapView { fit, .. } => Some(*fit),
            _ => None,
        });
        assert_eq!(fit, Some(true), "Home 键没有带上 fit：{cmds:?}");
    }

    /// 报的是物理像素：150% 缩放下要的纹理比点数大一半，不然铺到屏幕上又是一次
    /// 放大插值。上下限两头都夹住——零宽的视口开不出纹理，越过 wgpu 上限是创建
    /// 当场失败，不是画糊一点。
    #[test]
    fn texture_size_follows_dpi_and_stays_within_limits() {
        assert_eq!(wanted_texture_size(vec2(800.0, 450.0), 1.5), [1200, 675]);
        assert_eq!(wanted_texture_size(vec2(0.0, 700.0), 1.0), [16, 700]);
        assert_eq!(wanted_texture_size(vec2(9000.0, 700.0), 1.0), [8192, 700]);
    }

    /// 视口按自己占的物理像素要纹理，要到了就不再吭声。
    ///
    /// 少了前一半，渲染目标永远停在开机写死的那个尺寸，面板一换形状画面就被裁掉
    /// 一圈；少了后一半，这条命令每帧都在发，宿主那道防抖窗口永远够不着。
    #[test]
    fn the_viewport_asks_for_a_render_target_its_own_size() {
        let asked = |texture: Vec2| {
            viewport_cmds_with(texture, vec![Vec::new()])
                .into_iter()
                .find_map(|cmd| match cmd {
                    Cmd::ResizeViewport(size) => Some(size),
                    _ => None,
                })
        };
        // 测试上下文是 1 点 = 1 像素，视口占满 1200×700 的屏幕。
        assert_eq!(asked(vec2(1600.0, 900.0)), Some([1200, 700]));
        assert_eq!(asked(vec2(1200.0, 700.0)), None, "尺寸已经对上了还在要");
    }

    #[test]
    fn pointer_uv_includes_cover_crop() {
        assert_eq!(
            pointer_texture_uv(vec2(200.0, 100.0), vec2(100.0, 100.0), Vec2::ZERO),
            [0.0, 0.25]
        );
    }

    /// 拖拽增量按同一个裁切倍数折回纹理像素：视口是纹理的两倍宽时，
    /// 屏幕上划 20 点等于纹理上走 10 像素。同一段手势换个视口大小
    /// 转过的角度得一样，这条就是钉这件事的。
    #[test]
    fn drag_delta_is_measured_in_texture_pixels() {
        assert_eq!(
            texture_delta(vec2(200.0, 200.0), vec2(100.0, 100.0), vec2(20.0, -6.0)),
            [10.0, -3.0]
        );
        // 纹理尺寸还没到手时不该把增量算成 NaN 或者零，原样交出去。
        assert_eq!(
            texture_delta(vec2(200.0, 200.0), Vec2::ZERO, vec2(20.0, -6.0)),
            [20.0, -6.0]
        );
    }

    /// 工具栏与树菜单发的是同一批命令，映射错了两处一起错，所以钉住它。
    #[test]
    fn tools_map_to_model_actions() {
        let refno = RefU64(42);
        let mapped = Tool::BAR.map(|tool| tool.action(&Selection::single(refno)));
        assert_eq!(
            mapped,
            [
                Some(ModelAction::SetVisible {
                    refnos: vec![refno],
                    visible: true
                }),
                Some(ModelAction::SetVisible {
                    refnos: vec![refno],
                    visible: false
                }),
                Some(ModelAction::HideAll),
                Some(ModelAction::ShowAll),
                Some(ModelAction::Focus(refno)),
                Some(ModelAction::FitAll),
            ]
        );
    }

    /// 多选下显示 / 隐藏收整批，定位只带相机去主选中那一个。
    /// 这两种作用域的分别正是 `ModelAction` 上那段注释说的事，用例把它钉死。
    #[test]
    fn visibility_takes_the_batch_while_focus_takes_the_primary() {
        let mut selection = Selection::single(RefU64(1));
        selection.toggle(RefU64(2));
        assert_eq!(
            Tool::Hide.action(&selection),
            Some(ModelAction::SetVisible {
                refnos: vec![RefU64(1), RefU64(2)],
                visible: false
            })
        );
        assert_eq!(
            Tool::Focus.action(&selection),
            Some(ModelAction::Focus(RefU64(2)))
        );
    }

    /// 空选择集时，依赖选中的三件事必须自己说「做不了」——
    /// 按钮的禁用态就是照这个来的，两边不能各判各的。
    ///
    /// 反过来，`HideAll` / `ShowAll` / `FitAll` 三个全局动作在空选择集下照样成立：
    /// 它们作用于整个场景，跟选中什么没关系。
    #[test]
    fn per_element_tools_need_a_selection() {
        assert_eq!(
            Tool::BAR.map(|tool| tool.action(&Selection::default())),
            [
                None,
                None,
                Some(ModelAction::HideAll),
                Some(ModelAction::ShowAll),
                None,
                Some(ModelAction::FitAll),
            ]
        );
    }

    /// 所选与全部只差一个 Shift，键位表里必须是两两互不相等的记录。
    ///
    /// 按整表查而不是只查那一对：撞键的后果是按下去两条命令一起发，而 egui 的
    /// `consume_shortcut` 谁先问谁得手，光看键位表看不出来。加第七枚工具时这条
    /// 会替你发现撞车。
    #[test]
    fn every_tool_has_its_own_shortcut() {
        for (i, a) in Tool::BAR.iter().enumerate() {
            for b in &Tool::BAR[i + 1..] {
                assert_ne!(
                    a.binding().default_key(),
                    b.binding().default_key(),
                    "{a:?} 与 {b:?} 撞键了"
                );
            }
        }
        assert!(Tool::HideAll.binding().default_key().modifiers.shift);
        assert!(!Tool::Hide.binding().default_key().modifiers.shift);
        assert!(Tool::ShowAll.binding().default_key().modifiers.shift);
        assert!(!Tool::Show.binding().default_key().modifiers.shift);
    }

    /// 工具栏 / 快捷键的「定位」必须和树右键菜单走同一条命令：`FocusTreeScope`
    /// 由服务端按子树范围算包围盒，任意层级都成立；直接发 `ModelAction::Focus`
    /// 只认已加载记录的包围盒，SITE / ZONE / PIPE 取不到就静默不动。
    #[test]
    fn the_focus_tool_goes_through_the_tree_scope_like_the_menu() {
        let refno = RefU64(42);
        assert_eq!(
            super::super::tree::model_cmd(Tool::Focus.action(&Selection::single(refno)).unwrap()),
            Cmd::FocusTreeScope(refno)
        );
        // 其余五枚仍原样转发给宿主，不经过范围查询。
        for tool in [
            Tool::Show,
            Tool::Hide,
            Tool::HideAll,
            Tool::ShowAll,
            Tool::Fit,
        ] {
            let action = tool.action(&Selection::single(refno)).unwrap();
            assert_eq!(
                super::super::tree::model_cmd(action.clone()),
                Cmd::Model(action),
                "{tool:?}"
            );
        }
    }

    /// 上一条只钉了映射函数本身：把 :227 或 :467 改回 `Cmd::Model(action)`，它照样是绿的。
    /// 这里钉两个**调用点**——快捷键与工具栏按钮都必须经过 `model_cmd`，且正文里不许再
    /// 直接推 `Cmd::Model(action)`（那样容器层级的定位又会静默失效）。
    #[test]
    fn both_tool_entry_points_go_through_model_cmd() {
        let source = include_str!("view3d.rs");
        let body = source.split_once("#[cfg(test)]").expect("正文").0;
        assert_eq!(
            body.matches("super::tree::model_cmd(action)").count(),
            2,
            "快捷键与工具栏按钮各一处，都该走 model_cmd"
        );
        assert!(
            !body.contains("cmds.push(Cmd::Model(action))"),
            "工具栏 / 快捷键不许绕过 model_cmd 直推 ModelAction"
        );
    }

    /// 「只显示本房间」两态写在字上，悬停说清这一态留下什么、点一下变成什么。
    #[test]
    fn the_room_scope_chip_says_its_state_in_words() {
        let (off, off_hint) = room_scope_chip(false);
        assert_eq!(off, "只显示本房间 关");
        assert!(
            off_hint.contains("不属于这间房的模型照常显示"),
            "{off_hint}"
        );
        let (on, on_hint) = room_scope_chip(true);
        assert_eq!(on, "只显示本房间 开");
        assert!(on_hint.contains("只留这间房的成员"), "{on_hint}");
    }

    /// 分支出了房间之后不画的管件，芯片的悬停说明里有数；一件都没有时不提。
    #[test]
    fn the_truncation_chip_counts_the_parts_hidden_outside_the_room() {
        let quiet = truncation_chip(&room_view(true, ready(3, 5, 7, 0)));
        assert!(!quiet.hint.contains("房间外管件"), "{}", quiet.hint);
        let TruncationVm::Ready {
            cut,
            hidden,
            whole,
            skipped,
            carriers,
            components,
            found,
            ..
        } = ready(3, 5, 7, 0)
        else {
            unreachable!()
        };
        let counted = truncation_chip(&room_view(
            true,
            TruncationVm::Ready {
                cut,
                hidden,
                whole,
                skipped,
                carriers,
                components,
                found,
                parts_hidden: 4,
                route: Default::default(),
            },
        ));
        assert!(
            counted.hint.contains("整段在内 7 段 · 房间外管件 4 件不画"),
            "{}",
            counted.hint
        );
        let parts_only = truncation_chip(&room_view(
            true,
            TruncationVm::Ready {
                cut: 0,
                hidden: 0,
                whole: 0,
                skipped: 0,
                carriers: 2,
                components: 1,
                found: 0,
                parts_hidden: 3,
                route: Default::default(),
            },
        ));
        assert!(
            parts_only
                .hint
                .contains("房间外管件 3 件不画；场景里没有找到直段或直管件"),
            "{}",
            parts_only.hint
        );
    }

    #[test]
    fn narrow_viewport_splits_room_hud_without_overlapping_viewcube() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 700.0));
        let mut vm = live_vm(screen.size());
        vm.room_view = Some(room_view(true, ready(2, 4, 6, 0)));

        let ctx = egui::Context::default();
        let t = crate::style::theme_tokens::current();
        let d = Density::Standard;
        let mut hud_rects = [Rect::NOTHING; 2];
        let mut cube_rect = Rect::NOTHING;

        for _ in 0..2 {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            });
            egui::Area::new(egui::Id::unique("test-narrow-hud"))
                .fixed_pos(screen.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(screen.size());
                    ui.set_max_size(screen.size());
                    let mut cmds = Vec::new();
                    let v3 = vm.view3d.as_ref().unwrap();
                    hud_rects = hud(ui, &t, d, screen, v3, vm.room_view.as_ref(), &mut cmds);
                    cube_rect =
                        viewcube::show(ui, &t, d, v3, screen, egui::Id::unique("vp"), &mut cmds);
                });
            ctx.end_pass().textures_delta.clear();
        }

        assert!(hud_rects[0].is_positive() && hud_rects[1].is_positive());
        assert!(cube_rect.is_positive());
        for rect in hud_rects {
            assert!(rect.right() <= screen.right(), "HUD 超出视口右缘：{rect:?}");
            assert!(
                !rect.intersects(cube_rect),
                "HUD 与立方体重叠：{rect:?} vs {cube_rect:?}"
            );
        }

        let mut hit_truncation = false;
        let mut hit_exit = false;
        let y_mid = hud_rects[1].center().y;
        let mut x = hud_rects[1].left() + 8.0;
        while x <= hud_rects[1].right() - 8.0 {
            let mut test_vm = live_vm(screen.size());
            test_vm.room_view = Some(room_view(true, ready(2, 4, 6, 0)));
            let cmds = viewport_cmds_sized(screen.size(), test_vm, click_at(pos2(x, y_mid)));
            assert!(
                !cmds.iter().any(|cmd| matches!(cmd, Cmd::PickViewport(_))),
                "点击第二行房间 HUD ({x}, {y_mid}) 穿透成了拾取：{cmds:?}"
            );
            if cmds.contains(&Cmd::SetTubeTruncation(false)) {
                hit_truncation = true;
            }
            if cmds.contains(&Cmd::Model(ModelAction::ExitIsolate)) {
                hit_exit = true;
            }
            x += 12.0;
        }
        assert!(hit_truncation, "窄视口第二行点不到「截断直段」");
        assert!(hit_exit, "窄视口第二行点不到「退出」");
    }

    #[test]
    fn room_hud_and_toolbar_stay_clear_across_short_critical_and_ultra_narrow_viewports() {
        let measure = |width: f32, height: f32, room_num: &str, trunc: TruncationVm| {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height));
            let mut vm = live_vm(screen.size());
            let mut rv = room_view(true, trunc);
            rv.room_num = room_num.into();
            rv.member_count = 1548;
            vm.room_view = Some(rv);

            let ctx = egui::Context::default();
            let t = crate::style::theme_tokens::current();
            let d = Density::Standard;
            let mut hud_rects = [Rect::NOTHING; 2];
            let mut cube_rect = Rect::NOTHING;
            let mut bar_rect = Rect::NOTHING;

            for _ in 0..2 {
                ctx.begin_pass(egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                });
                egui::Area::new(egui::Id::unique("test-hud-boundaries"))
                    .fixed_pos(screen.min)
                    .show(&ctx, |ui| {
                        ui.set_min_size(screen.size());
                        ui.set_max_size(screen.size());
                        let mut cmds = Vec::new();
                        let v3 = vm.view3d.as_ref().unwrap();
                        hud_rects = hud(ui, &t, d, screen, v3, vm.room_view.as_ref(), &mut cmds);
                        let hud_bottom = if hud_rects[1].is_positive() {
                            hud_rects[1].bottom()
                        } else {
                            hud_rects[0].bottom()
                        };
                        bar_rect = toolbar(
                            ui,
                            &t,
                            d,
                            screen,
                            hud_bottom,
                            &vm,
                            egui::Id::unique("tb"),
                            &mut cmds,
                        );
                        cube_rect = viewcube::show(
                            ui,
                            &t,
                            d,
                            v3,
                            screen,
                            egui::Id::unique("vc"),
                            &mut cmds,
                        );
                    });
                ctx.end_pass().textures_delta.clear();
            }
            (screen, hud_rects, bar_rect, cube_rect)
        };

        // 1. 矮视口：toolbar 不得压到第二行 HUD。
        let (_, short_hud, short_bar, _) = measure(600.0, 310.0, "R420", ready(2, 4, 6, 0));
        assert!(short_hud[1].is_positive());
        if short_bar.is_positive() {
            for r in short_hud {
                assert!(
                    !short_bar.intersects(r),
                    "矮视口 toolbar 与 HUD 重叠：{short_bar:?} vs {r:?}"
                );
            }
        }

        // 2. 临界宽视口（920px，长房号 + Unavailable）：必须拆两行，不碰 ViewCube。
        let (crit_screen, crit_hud, _, crit_cube) = measure(
            920.0,
            700.0,
            "R1024",
            TruncationVm::Unavailable("房间体缺 2 块面板网格".into()),
        );
        assert!(crit_hud[1].is_positive(), "临界宽视口应自动拆行");
        for r in crit_hud {
            assert!(r.right() <= crit_screen.right());
            assert!(
                !r.intersects(crit_cube),
                "临界宽视口 HUD 撞到 ViewCube：{r:?} vs {crit_cube:?}"
            );
        }

        // 3. 极窄视口：260x500 两枚 HUD 均不碰 ViewCube 且不越出视口右缘；180x500（不足 100px 净宽）整体让位不撞 ViewCube。
        let (ultra_screen, ultra_hud, _, ultra_cube) =
            measure(260.0, 500.0, "R420", ready(2, 4, 6, 0));
        assert!(ultra_hud[0].is_positive() && ultra_hud[1].is_positive());
        for r in ultra_hud {
            assert!(
                r.right() <= ultra_screen.right(),
                "极窄视口 260 HUD 超出右缘：{r:?}"
            );
            assert!(
                !r.intersects(ultra_cube),
                "极窄视口 260 HUD 撞到 ViewCube：{r:?} vs {ultra_cube:?}"
            );
        }
        let (_, tiny_hud, _, tiny_cube) = measure(180.0, 500.0, "R420", ready(2, 4, 6, 0));
        assert!(tiny_cube.is_positive());
        for r in tiny_hud {
            assert!(!r.is_positive(), "极窄 180 视口下 HUD 应让位：{r:?}");
            assert!(!r.intersects(tiny_cube));
        }
    }
}
