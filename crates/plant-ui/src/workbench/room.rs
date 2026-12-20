//! 「房间」页签（S13-B 稿）：选中元素的全部房间归属 + 聚焦房间的详情。
//!
//! 两层数据两种节奏：归属列表跟着选中预取（`vm.rooms`，与属性同拍），详情要
//! 用户点了某间房才去查（`vm.room_detail`，`Cmd::PreviewRoom` 触发）——详情带
//! 全量成员集，跟着选中自动查会把轻查询养成重查询。所以本页签的空态不是错：
//! 「还没点房间」就只画归属列表加一行提示。
//!
//! 设计稿里的视口压暗 + 亮框是二期（计划第八节）；「缩放到房间」「隔离成员」
//! 两枚动作按钮在独立壳（无实时渲染器）下不出现，与树行菜单的 live 门禁同一条
//! 规矩。归属数据本身不吃这个门禁。

use aios_core::RefU64;
use egui::{Align2, CursorIcon, RichText, ScrollArea, Sense, Ui, vec2};
use egui_phosphor::regular as ph;

use crate::style::room_controls as ctrl;
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Tokens, space};
use crate::style::widgets::{self, PaneNote, PaneState, PropRow, prop_row_ui};
use crate::vm::{RoomDetailDataVm, RoomDetailVm, RoomRelationVm, RoomVm, RoomsDataVm, WorkbenchVm};
use crate::{Cmd, IsolateMatching, ModelAction};

fn edit_scope(id: RefU64, rows: &[RoomRelationVm], is_selection: bool) -> Vec<RefU64> {
    let mut scope = vec![id];
    let own: std::collections::BTreeSet<_> = rows
        .iter()
        .filter(|r| r.holder.map_or(is_selection && !r.via_member, |h| h == id))
        .filter_map(|r| r.room)
        .collect();
    // 多房时实际移出范围要到编辑页才知道，保存前按最终差异复核。
    if own.len() == 1 {
        scope.extend(own);
    }
    scope
}

fn edit_button(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    cmds: &mut Vec<Cmd>,
    title: &str,
    scope: Vec<RefU64>,
    unavailable: Option<&str>,
    explain: bool,
    t: &Tokens,
    d: Density,
) -> Option<String> {
    let reason = unavailable.or_else(|| match vm.room_edit_access.checks.get(&scope) {
        None => {
            cmds.push(Cmd::CheckRoomEdit(scope.clone()));
            Some("正在检查 SITE 权限")
        }
        Some(None) => Some("正在检查 SITE 权限"),
        Some(Some(Err(message))) => Some(message.as_str()),
        Some(Some(Ok(()))) => None,
    });
    let button = ctrl::button(
        ui,
        t,
        d,
        title,
        ph::PENCIL_SIMPLE,
        explain,
        reason.is_none(),
    );
    if let Some(reason) = reason {
        button.on_disabled_hover_text(reason);
        Some(reason.to_owned())
    } else {
        if button
            .on_hover_text("编辑此构件的归属，保存前将再次校验 SITE 权限")
            .clicked()
        {
            cmds.push(Cmd::EditViewedRoom(scope));
        }
        None
    }
}

pub fn show(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let t = &t.room_form();
    if let Some(id) = vm.selection.primary() {
        let (relations, current) = match &vm.rooms {
            RoomVm::Ready(data) if data.refno == id => (data.relations.as_slice(), true),
            RoomVm::Pending { refno, partial, .. } if *refno == id => (partial.as_slice(), true),
            _ => (&[][..], false),
        };
        let scope = edit_scope(id, relations, true);
        let child_only = !relations.is_empty() && relations.iter().all(|r| r.via_member);
        let unavailable = if child_only {
            Some("请选择下方实际命中的成员")
        } else if !current {
            Some("等待构件归属，读取失败时请重试")
        } else {
            None
        };
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(d.px(12.) as i8, d.px(10.) as i8))
            .fill(t.bg_panel)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(d.px(8.), d.px(7.));
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(ph::CUBE)
                            .font(Font::icon(d, 17.))
                            .color(t.text_secondary),
                    );
                    ui.label(
                        RichText::new(id.to_slash_string())
                            .font(Font::strong(d))
                            .color(t.text_primary),
                    );
                    if let Some(noun) = vm.selection_noun.as_deref().filter(|v| !v.is_empty()) {
                        ui.label(
                            RichText::new(noun)
                                .font(Font::meta(d))
                                .color(t.text_secondary),
                        );
                    }
                });
                let mut blocked = None;
                ui.horizontal_wrapped(|ui| {
                    blocked =
                        edit_button(ui, vm, cmds, "编辑所属房间", scope, unavailable, true, t, d);
                    if ctrl::link(ui, t, d, "纠正记录", ph::CLOCK_COUNTER_CLOCKWISE).clicked() {
                        cmds.push(Cmd::RoomAssignmentHistory);
                    }
                });
                if let Some(msg) = blocked {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(ph::LOCK_SIMPLE)
                                .font(Font::icon(d, 14.))
                                .color(t.text_secondary),
                        );
                        ui.label(
                            RichText::new(msg)
                                .font(Font::body(d))
                                .color(t.text_secondary),
                        );
                    });
                }
            });
        ctrl::rule(ui, t);
    }
    match &vm.rooms {
        RoomVm::Uninit => {
            if matches!(vm.room_detail, RoomDetailVm::Uninit) {
                note(
                    ui,
                    t,
                    d,
                    PaneState::Uninit,
                    ph::CURSOR_CLICK,
                    "在模型树中选中元素查看房间归属",
                );
            } else {
                detail_only(ui, t, d, vm, cmds);
            }
        }
        RoomVm::Loading(None) => {
            if matches!(vm.room_detail, RoomDetailVm::Uninit) {
                note(ui, t, d, PaneState::Loading, ph::SPINNER, "归属加载中…");
            } else {
                detail_only(ui, t, d, vm, cmds);
            }
        }
        // 上一份数据撑住布局防闪烁；房间是全局对象，点击动作对着房间 refno 走，
        // 不会像属性编辑那样落错元素，所以命令不拦。
        RoomVm::Loading(Some(data)) | RoomVm::Ready(data) => ready(ui, t, d, vm, data, cmds),
        // 还没算完 / 此刻给不了都不是故障，但都可能过一会儿就好（生成跑完、升级或切了供数）：
        // 中性提示，给一枚「重试」。
        RoomVm::Pending {
            refno,
            reason,
            partial,
        } if partial.is_empty() => {
            if matches!(vm.room_detail, RoomDetailVm::Uninit) {
                if note_with_retry(ui, t, d, ph::HOURGLASS, reason) {
                    cmds.push(Cmd::RetryRooms(*refno));
                }
            } else {
                detail_only(ui, t, d, vm, cmds);
            }
        }
        RoomVm::Unavailable { refno, reason } => {
            if matches!(vm.room_detail, RoomDetailVm::Uninit) {
                if note_with_retry(ui, t, d, ph::INFO, reason) {
                    cmds.push(Cmd::RetryRooms(*refno));
                }
            } else {
                detail_only(ui, t, d, vm, cmds);
            }
        }
        // 还没算完但已经读到几行（spec 045 FR-110）：照画，顶上写明可能不全或已过时。
        RoomVm::Pending {
            refno,
            reason,
            partial,
        } => list(ui, t, d, vm, partial, Some((*refno, reason.as_str())), cmds),
        RoomVm::Failed(reason) => {
            if matches!(vm.room_detail, RoomDetailVm::Uninit) {
                if note(ui, t, d, PaneState::Error, ph::WARNING, reason)
                    && let Some(refno) = vm.selection.primary()
                {
                    cmds.push(Cmd::RetryRooms(refno));
                }
            } else {
                detail_only(ui, t, d, vm, cmds);
            }
        }
    }
}

fn ready(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    data: &RoomsDataVm,
    cmds: &mut Vec<Cmd>,
) {
    if data.relations.is_empty() {
        if !matches!(vm.room_detail, RoomDetailVm::Uninit) {
            detail_only(ui, t, d, vm, cmds);
            return;
        }
        // 无房间归属是常态（场地、支架、跨房间的管道都不在任何一间房里），
        // 所以这里只是一句中性陈述，不是告警也不是错误。
        note(
            ui,
            t,
            d,
            PaneState::Empty,
            ph::DOOR_OPEN,
            "该元素没有房间归属",
        );
        return;
    }
    list(ui, t, d, vm, &data.relations, None, cmds);
}

fn scroll_pane(ui: &mut Ui, t: &Tokens, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(t.bg_panel).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                body(ui);
            });
    });
}

fn detail_only(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let live = vm.view3d.as_ref().is_some_and(|v| v.live);
    scroll_pane(ui, t, |ui| {
        banner(ui, t, d, &vm.room_detail, cmds);
        summary(ui, t, d, &vm.room_detail, &[], live, cmds);
        if let Some(det) = detail_data(&vm.room_detail) {
            composition(ui, t, d, det);
            members(ui, t, d, det, cmds);
        }
    });
}

/// 归属列表连同聚焦房间的详情。`unsettled` 是「还没算完」时的构件号与原因：这时列表只是答复里
/// 已经读到的那部分，顶上写明可能不全或已过时并给「重试」，首行不标主归属（spec 045 FR-110）。
fn list(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    relations: &[RoomRelationVm],
    unsettled: Option<(RefU64, &str)>,
    cmds: &mut Vec<Cmd>,
) {
    let live = vm.view3d.as_ref().is_some_and(|v| v.live);
    let focused = detail_data(&vm.room_detail).map(|det| det.room);
    scroll_pane(ui, t, |ui| {
        if let Some((refno, reason)) = unsettled
            && unsettled_banner(ui, t, d, reason)
        {
            cmds.push(Cmd::RetryRooms(refno));
        }
        let mut shown = std::collections::BTreeSet::new();
        for row in relations.iter().filter(|r| r.via_member) {
            if let Some(id) = row.holder
                && shown.insert(id)
            {
                let current = match &vm.rooms {
                    RoomVm::Ready(data) => vm.selection.primary() == Some(data.refno),
                    RoomVm::Pending { refno, .. } => vm.selection.primary() == Some(*refno),
                    _ => false,
                };
                let _ = edit_button(
                    ui,
                    vm,
                    cmds,
                    &format!("编辑成员 {} 的所属房间", id.to_slash_string()),
                    edit_scope(id, relations, false),
                    (!current).then_some("构件已变化，请重新查看"),
                    false,
                    t,
                    d,
                );
            }
        }
        banner(ui, t, d, &vm.room_detail, cmds);
        summary(ui, t, d, &vm.room_detail, relations, live, cmds);
        let title = if unsettled.is_some() {
            "已查到的归属"
        } else {
            "全部归属"
        };
        section_header(ui, t, d, title, &relations.len().to_string());
        for (i, rel) in relations.iter().enumerate() {
            let strongest = i == 0 && unsettled.is_none();
            relation_row(ui, t, d, strongest, focused == rel.room, rel, cmds);
        }
        if let Some(det) = detail_data(&vm.room_detail) {
            composition(ui, t, d, det);
            members(ui, t, d, det, cmds);
        }
    });
}

/// 详情的当前可画数据（在途时是上一份，撑布局用）。
fn detail_data(detail: &RoomDetailVm) -> Option<&RoomDetailDataVm> {
    match detail {
        RoomDetailVm::Ready(data) | RoomDetailVm::Loading(Some(data)) => Some(data),
        _ => None,
    }
}

/// 「还没算完」横幅（spec 045 FR-110）：下面的列表只是答复里已经读到的那部分——有的生成单元还没生成，
/// 待重新生成的那部分挂的还是上一次的边。返回值是「重试」是否被点。
fn unsettled_banner(ui: &mut Ui, t: &Tokens, d: Density, reason: &str) -> bool {
    let mut retried = false;
    egui::Frame::new()
        .fill(t.warn_bg)
        .inner_margin(egui::Margin::same(d.px(space::S3) as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = space::S1;
            ui.label(
                RichText::new(format!("{}  下面的房间可能不全或已过时", ph::HOURGLASS))
                    .font(Font::meta(d))
                    .color(t.warn),
            );
            ui.label(
                RichText::new(reason)
                    .font(Font::micro(d))
                    .color(t.text_secondary),
            );
            retried = ui.add(widgets::chip(t, d, "重试", false)).clicked();
        });
    retried
}

/// 待重算横幅：这间房还在 gen-model 的房间重算队列里，归属数据可能过时。
/// 点击跳任务队列——S12 的房间泳道与它同源（计划目标 5）。
fn banner(ui: &mut Ui, t: &Tokens, d: Density, detail: &RoomDetailVm, cmds: &mut Vec<Cmd>) {
    let Some(det) = detail_data(detail) else {
        return;
    };
    if !det.pending_recalc {
        return;
    }
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), d.px(32.0)), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, 0, t.warn_bg);
        let pad = d.px(space::S3);
        p.text(
            rect.left_center() + vec2(pad, 0.0),
            Align2::LEFT_CENTER,
            ph::WARNING,
            Font::meta(d),
            t.warn,
        );
        p.text(
            rect.left_center() + vec2(pad + d.px(18.0), 0.0),
            Align2::LEFT_CENTER,
            format!("{} 在待重算队列中，归属可能过时", det.room_num),
            Font::meta(d),
            t.warn,
        );
        p.text(
            rect.right_center() - vec2(pad, 0.0),
            Align2::RIGHT_CENTER,
            "查看队列",
            Font::meta(d),
            t.warn,
        );
    }
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        cmds.push(Cmd::FocusPane(super::Pane::TaskQueue));
    }
}

/// 归属概要卡：聚焦房间的房间码、构成计数、强度与两枚模型动作。
/// 还没聚焦房间时只给一行提示——不摆空卡。
fn summary(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    detail: &RoomDetailVm,
    relations: &[RoomRelationVm],
    live: bool,
    cmds: &mut Vec<Cmd>,
) {
    match detail {
        RoomDetailVm::Uninit => hint_row(ui, t, d, "单击房间查看详情"),
        RoomDetailVm::Loading(None) => hint_row(ui, t, d, "房间详情加载中…"),
        RoomDetailVm::Failed(reason) => {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(
                    d.px(space::S3) as i8,
                    d.px(space::S2) as i8,
                ))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().max(0.0));
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{}  {reason}", ph::WARNING))
                                .font(Font::meta(d))
                                .color(t.danger),
                        )
                        .wrap(),
                    );
                });
        }
        RoomDetailVm::Ready(det) | RoomDetailVm::Loading(Some(det)) => {
            egui::Frame::new()
                .fill(t.bg_header)
                .inner_margin(egui::Margin::same(d.px(space::S3) as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = vec2(d.px(8.0), d.px(8.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(ph::DOOR_OPEN)
                                .font(Font::title(d))
                                .color(t.accent),
                        );
                        ui.label(
                            RichText::new(det.room_code.as_deref().unwrap_or(&det.room_num))
                                .font(Font::title(d))
                                .color(t.text_primary),
                        );
                        ui.label(
                            RichText::new(&det.name)
                                .font(Font::mono_meta(d))
                                .color(t.text_muted),
                        );
                    });
                    // 强度取自归属列表里这间房那条边；聚焦房间不在当前元素的
                    // 归属里（切换选中的过渡帧）、或那条老边没有强度，就不硬凑。
                    let strength = relations
                        .iter()
                        .find(|rel| rel.room == Some(det.room))
                        .and_then(|rel| rel.inside_count)
                        .map(|count| format!(" · 强度 {count}/8"))
                        .unwrap_or_default();
                    ui.label(
                        RichText::new(format!(
                            "面板 {} · 成员 {}{strength}",
                            det.panels.len(),
                            det.member_count,
                        ))
                        .font(Font::mono_meta(d))
                        .color(t.text_secondary),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if matches!(detail, RoomDetailVm::Loading(_)) {
                            ui.colored_label(t.text_muted, "正在获取新房间详情…");
                            return;
                        }
                        if live && ui.add(widgets::chip(t, d, "进入房间", true))
                            .on_hover_text("隔离房间并取景，退出可恢复可见性")
                            .clicked() {
                            cmds.push(Cmd::FocusRoom(det.room));
                        }
                        // 「在房间树查看」（plant3d-web 关联房间浮窗的同名入口）：切到房间树页签取这间房的
                        // 层级并展开。不吃 live 门禁——它是数据浏览，不是模型动作。
                        if ui
                            .add(widgets::chip(t, d, "在房间树查看", false))
                            .on_hover_text("切到「房间树」页签，取这间房的 专业 → 最小交付单元 → 构件 层级并展开")
                            .clicked()
                        {
                            cmds.push(Cmd::RevealRoomInTree(det.room));
                        }
                        if !live {
                            return;
                        }
                        // 取景要面板参与：房间的空间范围由墙面板围出来，
                        // 光取成员会把相机贴到设备堆上。与宿主 FocusRoom
                        // 展开的目标集同一口径。
                        let mut targets = det.panels.clone();
                        targets.extend(
                            det.member_refnos
                                .iter()
                                .filter(|refno| !det.panels.contains(refno)),
                        );
                        // 摆在最前：另两枚都只对**已经加载**的模型生效，而房间的
                        // 墙面板多半从没被加载过——先有这一枚把几何取回来，那两枚
                        // 才有东西可取景、可隔离。
                        if ui.add(widgets::chip(t, d, "显示房间模型", false)).clicked() {
                            cmds.push(Cmd::ShowRoomModel(det.room));
                        }
                        if ui.add(widgets::chip(t, d, "缩放到房间", false)).clicked() {
                            cmds.push(Cmd::Model(ModelAction::FocusGroup {
                                refnos: targets.clone(),
                            }));
                        }
                        if ui.add(widgets::chip(t, d, "隔离成员", false)).clicked() {
                            // 不是房间视图：没有房间体可截，按 owner 展开留下成员底下的件。
                            cmds.push(Cmd::Model(ModelAction::Isolate {
                                refnos: targets,
                                matching: IsolateMatching::RefnoOrOwner,
                            }));
                        }
                    });
                });
            super::chrome::hairline(ui, t);
        }
    }
}

/// 全部归属列表的一行（两行高）：房号 + 主归属 / 来自成员标记 + 房间码，
/// 右侧顶点数与距离。点击聚焦该房间。
fn relation_row(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    strongest: bool,
    focused: bool,
    rel: &RoomRelationVm,
    cmds: &mut Vec<Cmd>,
) {
    let clickable = rel.room.is_some();
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), d.px(44.0)),
        if clickable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if focused {
            p.rect_filled(rect, 0, t.accent_bg);
        } else if resp.hovered() && clickable {
            p.rect_filled(rect, 0, t.bg_hover);
        }
        let pad = d.px(space::S3);
        let icon_color = if focused { t.accent } else { t.text_muted };
        let top_right = p.layout_no_wrap(
            format!("顶点 {}", format_inside(rel.inside_count)),
            Font::mono_micro(d),
            t.text_secondary,
        );
        let bottom_right = p.layout_no_wrap(
            rel.center_dist
                .map_or_else(|| MISSING.to_owned(), format_dist),
            Font::mono_micro(d),
            t.text_muted,
        );
        let top_right_x = rect.right() - pad - top_right.size().x;
        let bottom_right_x = rect.right() - pad - bottom_right.size().x;
        let top_limit = (top_right_x - d.px(6.0)).max(rect.left() + pad + d.px(20.0));
        let bottom_limit = (bottom_right_x - d.px(6.0)).max(rect.left() + pad + d.px(20.0));

        p.galley(
            egui::pos2(
                top_right_x,
                rect.top() + d.px(14.0) - top_right.size().y / 2.0,
            ),
            top_right,
            t.text_secondary,
        );
        p.galley(
            egui::pos2(
                bottom_right_x,
                rect.top() + d.px(31.0) - bottom_right.size().y / 2.0,
            ),
            bottom_right,
            t.text_muted,
        );

        let top_p = p.with_clip_rect(
            egui::Rect::from_min_max(rect.min, egui::pos2(top_limit, rect.bottom()))
                .intersect(p.clip_rect()),
        );
        top_p.text(
            egui::pos2(rect.left() + pad, rect.top() + d.px(14.0)),
            Align2::LEFT_CENTER,
            ph::DOOR_OPEN,
            Font::meta(d),
            icon_color,
        );
        let mut x = rect.left() + pad + d.px(20.0);
        let title = match rel.assignment_status.as_deref() {
            Some("confirmed") => format!("{} · 人工", rel.room_num),
            Some("pending") => format!("{} · 待复核", rel.room_num),
            Some("invalid") => format!("{} · 目标失效", rel.room_num),
            _ => rel.room_num.clone(),
        };
        let title = top_p.layout_no_wrap(title, Font::strong(d), t.text_primary);
        top_p.galley(
            egui::pos2(x, rect.top() + d.px(14.0) - title.size().y / 2.0),
            title.clone(),
            t.text_primary,
        );
        x += title.size().x + d.px(6.0);
        if strongest {
            let g = top_p.layout_no_wrap("主归属".to_owned(), Font::micro(d), t.success);
            top_p.galley(
                egui::pos2(x, rect.top() + d.px(14.0) - g.size().y / 2.0),
                g.clone(),
                t.success,
            );
            x += g.size().x + d.px(6.0);
        }
        let mut via_moved_down = false;
        if rel.via_member {
            let g = top_p.layout_no_wrap("来自成员".to_owned(), Font::micro(d), t.text_muted);
            if x + g.size().x <= top_limit {
                top_p.galley(
                    egui::pos2(x, rect.top() + d.px(14.0) - g.size().y / 2.0),
                    g,
                    t.text_muted,
                );
            } else {
                via_moved_down = true;
            }
        }
        let code_text = match (rel.room_code.as_deref(), rel.room) {
            (Some(code), _) => code.to_owned(),
            (None, Some(_)) => "房间码算不出".to_owned(),
            (None, None) => "房间不明（面板不在册或共用墙）".to_owned(),
        };
        let bottom_text = if via_moved_down {
            format!("{code_text} · 来自成员")
        } else {
            code_text
        };
        let bottom_p = p.with_clip_rect(
            egui::Rect::from_min_max(rect.min, egui::pos2(bottom_limit, rect.bottom()))
                .intersect(p.clip_rect()),
        );
        bottom_p.text(
            egui::pos2(rect.left() + pad + d.px(20.0), rect.top() + d.px(31.0)),
            Align2::LEFT_CENTER,
            bottom_text,
            Font::mono_micro(d),
            t.text_muted,
        );
    }
    if clickable {
        let resp = resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("查看房间详情，保留当前视角");
        if resp.clicked()
            && let Some(room) = rel.room
        {
            cmds.push(Cmd::PreviewRoom(room));
        }
    }
}

/// 房间构成属性组（S13-B 的属性块，行样式与属性面板同款）。
fn composition(ui: &mut Ui, t: &Tokens, d: Density, det: &RoomDetailDataVm) {
    section_header(ui, t, d, "房间构成", "");
    let refno = det.room.to_string();
    let panels = det.panels.len().to_string();
    let members = det.member_count.to_string();
    let rows = [
        ("名称", det.name.as_str()),
        ("参考号", refno.as_str()),
        ("房号", det.room_num.as_str()),
        ("房间码", det.room_code.as_deref().unwrap_or("—")),
        ("面板数", panels.as_str()),
        ("成员数", members.as_str()),
    ];
    for (i, (key, value)) in rows.into_iter().enumerate() {
        prop_row_ui(
            ui,
            t,
            d,
            PropRow {
                key,
                value,
                mono: true,
                zebra: i % 2 == 0,
                muted: value == "—",
            },
        );
    }
}

/// 成员预览：按归属强度排序的前若干个，点击在树中定位（选中 + 展开 + 滚动到）。
fn members(ui: &mut Ui, t: &Tokens, d: Density, det: &RoomDetailDataVm, cmds: &mut Vec<Cmd>) {
    section_header(
        ui,
        t,
        d,
        "成员预览",
        &format!("{}/{}", det.members.len(), det.member_count),
    );
    for member in &det.members {
        let (rect, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), d.px(26.0)), Sense::click());
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(rect, 0, t.bg_hover);
            }
            let pad = d.px(space::S3);
            p.text(
                rect.left_center() + vec2(pad, 0.0),
                Align2::LEFT_CENTER,
                super::noun_icon(&member.noun),
                Font::meta(d),
                t.accent,
            );
            p.text(
                rect.left_center() + vec2(pad + d.px(20.0), 0.0),
                Align2::LEFT_CENTER,
                &member.name,
                Font::meta(d),
                t.text_primary,
            );
            p.text(
                rect.right_center() - vec2(pad, 0.0),
                Align2::RIGHT_CENTER,
                format!("{} · {}", member.noun, format_inside(member.inside_count)),
                Font::mono_micro(d),
                t.text_muted,
            );
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            cmds.push(Cmd::LocateElement(member.refno));
        }
    }
    if det.member_count > det.members.len() {
        hint_row(
            ui,
            t,
            d,
            &format!(
                "共 {} 个成员，此处预览最强 {} 个",
                det.member_count,
                det.members.len(),
            ),
        );
    }
}

/// 分组头，样式随属性面板（高 30，标题 11/600，右侧计数 10 等宽）；
/// 不做折叠——本页签内容量小，折叠是多余的一档状态。
fn section_header(ui: &mut Ui, t: &Tokens, d: Density, title: &str, count: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), d.px(30.0)), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let pad = d.px(space::S3);
    p.text(
        rect.left_center() + vec2(pad, 0.0),
        Align2::LEFT_CENTER,
        title,
        Font::meta_strong(d),
        t.text_secondary,
    );
    p.text(
        rect.right_center() - vec2(pad, 0.0),
        Align2::RIGHT_CENTER,
        count,
        Font::mono_micro(d),
        t.text_muted,
    );
}

/// 一行弱化提示（空态 / 截断说明用）。
fn hint_row(ui: &mut Ui, t: &Tokens, d: Density, text: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(
            d.px(space::S3) as i8,
            d.px(space::S2) as i8,
        ))
        .show(ui, |ui| {
            ui.set_width(ui.available_width().max(0.0));
            ui.add(
                egui::Label::new(RichText::new(text).font(Font::micro(d)).color(t.text_muted))
                    .wrap(),
            );
        });
}

/// 答不出的强度格显示成这个，不显示 0（老边没有 `inside_count` / `center_dist`）。
pub(super) const MISSING: &str = "—";

/// 顶点数显示：`8/8`；老边没有这一格时为 [`MISSING`]。
pub(super) fn format_inside(count: Option<u8>) -> String {
    count.map_or_else(|| MISSING.to_owned(), |count| format!("{count}/8"))
}

/// 距离显示：`room_relate.center_dist` 是 PDMS 毫米，米级以上换米报一位小数。
pub(super) fn format_dist(mm: f32) -> String {
    if mm >= 1000.0 {
        format!("{:.1} m", mm / 1000.0)
    } else {
        format!("{mm:.0} mm")
    }
}

/// 页签的四态提示。返回值是错误态那枚「重试」是否被点。
fn note(ui: &mut Ui, t: &Tokens, d: Density, state: PaneState, icon: &str, text: &str) -> bool {
    widgets::pane_note(
        ui,
        t,
        d,
        PaneNote {
            state,
            icon,
            text,
            detail: None,
            retry: state == PaneState::Error,
        },
    )
}

/// 中性提示加一枚「重试」（不是错误态，图标不变红）。返回值是「重试」是否被点。
fn note_with_retry(ui: &mut Ui, t: &Tokens, d: Density, icon: &str, text: &str) -> bool {
    widgets::pane_note(
        ui,
        t,
        d,
        PaneNote {
            state: PaneState::Uninit,
            icon,
            text,
            detail: None,
            retry: true,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 缺的强度显示为空，不显示 0（spec 045 US5）：老边没有 `inside_count` 时写 0/8 就是编了一个值。
    #[test]
    fn missing_strength_reads_as_blank_not_zero() {
        assert_eq!(format_inside(Some(8)), "8/8");
        assert_eq!(format_inside(Some(0)), "0/8");
        assert_eq!(format_inside(None), MISSING);
    }

    /// 毫米进位到米的门槛与格式都钉住：菜单 meta 与页签列表两处共用，
    /// 错一处就是两处一起骗人。
    #[test]
    fn distances_read_in_the_right_unit() {
        assert_eq!(format_dist(0.0), "0 mm");
        assert_eq!(format_dist(999.4), "999 mm");
        assert_eq!(format_dist(1000.0), "1.0 m");
        assert_eq!(format_dist(5640.0), "5.6 m");
    }

    fn relation(room: u64, room_num: &str, via_member: bool) -> RoomRelationVm {
        RoomRelationVm {
            room: Some(RefU64(room)),
            room_num: room_num.into(),
            room_code: None,
            panel: Some(RefU64(room + 1000)),
            holder: None,
            assignment_status: None,
            inside_count: Some(8),
            center_dist: Some(120.0),
            via_member,
        }
    }

    /// 把页签对着这份归属状态真画一遍，返回画出来的字。
    fn painted(rooms: RoomVm) -> String {
        let vm = WorkbenchVm {
            rooms,
            ..Default::default()
        };
        let t = crate::style::theme_tokens::current();
        super::super::painted_text(|ui| show(ui, &t, Density::Standard, &vm, &mut Vec::new()))
    }

    /// 还没算完但已读到几行（spec 045 FR-110）：照画，顶上写明可能不全或已过时、带原因与「重试」；
    /// 这不是结论，首行不标主归属。有结论时同一份行的首行照标——两种画法放在一起钉。
    #[test]
    fn a_partial_answer_is_drawn_under_its_caveat_without_a_primary() {
        let rows = vec![relation(1, "R512", false), relation(3, "R513", true)];
        let partial = painted(RoomVm::Pending {
            refno: RefU64(7),
            reason: "房间归属还没算完：生成根 24381_100700 还没按最新数据生成".into(),
            partial: rows.clone(),
        });
        for expected in [
            "下面的房间可能不全或已过时",
            "生成根 24381_100700 还没按最新数据生成",
            "重试",
            "已查到的归属",
            "R512",
            "R513",
            "来自成员",
        ] {
            assert!(partial.contains(expected), "缺「{expected}」：\n{partial}");
        }
        assert!(
            !partial.contains("主归属"),
            "还没算完不标主归属：\n{partial}"
        );

        let settled = painted(RoomVm::Ready(RoomsDataVm {
            refno: RefU64(7),
            relations: rows,
        }));
        assert!(settled.contains("主归属"), "{settled}");
        assert!(settled.contains("全部归属"), "{settled}");
        assert!(!settled.contains("可能不全"), "{settled}");
    }

    /// 还没算完、一行都没读到：只给原因与「重试」，不画空列表，更不说「没有房间归属」。
    #[test]
    fn an_empty_pending_answer_is_only_a_reason_and_a_retry() {
        let text = painted(RoomVm::Pending {
            refno: RefU64(7),
            reason: "房间归属还没算完：库 7997 欠一次房间重算".into(),
            partial: Vec::new(),
        });
        assert!(text.contains("库 7997 欠一次房间重算"), "{text}");
        assert!(text.contains("重试"), "{text}");
        for absent in ["已查到的归属", "可能不全", "没有房间归属"] {
            assert!(!text.contains(absent), "不该有「{absent}」：\n{text}");
        }
    }

    #[test]
    fn narrow_relation_row_avoids_overlapping_vertex_count() {
        let mut rel = relation(710, "R710", true);
        rel.room_code = Some("1RX-R710".into());
        rel.center_dist = Some(6600.0);

        let ctx = egui::Context::default();
        let t = crate::style::theme_tokens::current();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(220.0, 200.0));
        let mut boxes: Vec<(String, egui::Rect)> = Vec::new();

        fn collect_boxes(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(text) => {
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    out.push((text.galley.text().to_owned(), rect));
                }
                egui::Shape::Vec(shapes) => {
                    for s in shapes {
                        collect_boxes(s, out);
                    }
                }
                _ => {}
            }
        }

        for _ in 0..3 {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            });
            egui::Area::new(egui::Id::unique("narrow-relation-test"))
                .fixed_pos(screen.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(screen.size());
                    ui.set_max_size(screen.size());
                    relation_row(
                        ui,
                        &t,
                        Density::Standard,
                        true,
                        false,
                        &rel,
                        &mut Vec::new(),
                    );
                });
            let mut output = ctx.end_pass();
            boxes.clear();
            for clipped in &output.shapes {
                collect_boxes(&clipped.shape, &mut boxes);
            }
            output.textures_delta.clear();
        }

        let find = |needle: &str| {
            boxes
                .iter()
                .find(|(text, _)| text.contains(needle))
                .map(|(_, rect)| *rect)
                .unwrap_or_else(|| panic!("缺「{needle}」：{boxes:?}"))
        };
        let vertex_rect = find("顶点 8/8");
        let dist_rect = find("6.6 m");
        let room_rect = find("R710");
        let primary_rect = find("主归属");
        let member_rect = find("来自成员");
        let code_rect = find("1RX-R710");

        for left in [room_rect, primary_rect, member_rect] {
            assert!(
                !left.intersects(vertex_rect),
                "左侧标签与右侧顶点数重叠：{left:?} vs {vertex_rect:?}"
            );
        }
        assert!(
            !code_rect.intersects(dist_rect),
            "左侧房间码与距离重叠：{code_rect:?} vs {dist_rect:?}"
        );
    }

    #[test]
    fn empty_relations_with_room_detail_renders_detail_card() {
        let mut vm = WorkbenchVm {
            rooms: RoomVm::Ready(RoomsDataVm {
                refno: RefU64(5012),
                relations: Vec::new(),
            }),
            room_detail: RoomDetailVm::Ready(RoomDetailDataVm {
                room: RefU64(5012),
                name: "/1LR-RM05-L582".into(),
                room_num: "L582".into(),
                room_code: Some("1LR-L582".into()),
                panels: vec![RefU64(5014)],
                member_count: 3,
                member_refnos: vec![RefU64(15189)],
                members: Vec::new(),
                pending_recalc: false,
            }),
            ..Default::default()
        };
        vm.view3d = Some(crate::vm::View3dVm {
            texture: egui::TextureId::User(0),
            size: vec2(800.0, 600.0),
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
        });
        let t = crate::style::theme_tokens::current();
        let text =
            super::super::painted_text(|ui| show(ui, &t, Density::Standard, &vm, &mut Vec::new()));
        for expected in ["L582", "面板数", "成员数", "显示房间模型"] {
            assert!(text.contains(expected), "缺「{expected}」：\n{text}");
        }
        assert!(!text.contains("该元素没有房间归属"), "{text}");
    }

    #[test]
    fn unavailable_or_empty_pending_with_room_detail_renders_detail_card() {
        let detail = RoomDetailVm::Ready(RoomDetailDataVm {
            room: RefU64(5012),
            name: "/1LR-RM05-L582".into(),
            room_num: "L582".into(),
            room_code: Some("1LR-L582".into()),
            panels: vec![RefU64(5014)],
            member_count: 3,
            member_refnos: vec![RefU64(15189)],
            members: Vec::new(),
            pending_recalc: false,
        });
        let t = crate::style::theme_tokens::current();
        for rooms in [
            RoomVm::Uninit,
            RoomVm::Unavailable {
                refno: RefU64(5012),
                reason: "没查到房间边".into(),
            },
            RoomVm::Pending {
                refno: RefU64(5012),
                reason: "还没算完".into(),
                partial: Vec::new(),
            },
            RoomVm::Failed("归属查询失败".into()),
        ] {
            let vm = WorkbenchVm {
                rooms,
                room_detail: detail.clone(),
                ..Default::default()
            };
            let text = super::super::painted_text(|ui| {
                show(ui, &t, Density::Standard, &vm, &mut Vec::new())
            });
            for expected in ["L582", "面板数", "成员数"] {
                assert!(text.contains(expected), "缺「{expected}」：\n{text}");
            }
            for hidden in ["在模型树中选中元素查看房间归属", "重试"] {
                assert!(!text.contains(hidden), "不应被「{hidden}」遮蔽：\n{text}");
            }
        }

        let failed_vm = WorkbenchVm {
            rooms: RoomVm::Ready(RoomsDataVm {
                refno: RefU64(5012),
                relations: Vec::new(),
            }),
            room_detail: RoomDetailVm::Failed(
                "房间详情查询失败：很长一段用于验证折行的报错说明".into(),
            ),
            ..Default::default()
        };
        let failed_text = super::super::painted_text(|ui| {
            show(ui, &t, Density::Standard, &failed_vm, &mut Vec::new())
        });
        assert!(
            failed_text.contains("很长一段用于验证折行的报错说明"),
            "{failed_text}"
        );
    }
    #[test]
    fn access_does_not_hide_rooms_and_targets_each_member() {
        let id = RefU64(7);
        let mut member = relation(2, "R233", true);
        member.holder = Some(RefU64(8));
        let rows = vec![relation(1, "R232", false), member];
        let direct = edit_scope(id, &rows, true);
        assert_eq!(direct, vec![id, RefU64(1)]);
        assert_eq!(
            edit_scope(RefU64(8), &rows, false),
            vec![RefU64(8), RefU64(2)]
        );
        let mut vm = WorkbenchVm::default();
        vm.selection = crate::vm::Selection::single(id);
        vm.rooms = RoomVm::Ready(RoomsDataVm {
            refno: id,
            relations: rows,
        });
        let t = crate::style::theme_tokens::current();
        let paint = |vm: &WorkbenchVm| {
            let mut cmds = Vec::new();
            let txt =
                super::super::painted_text(|ui| show(ui, &t, Density::Standard, vm, &mut cmds));
            (txt, cmds)
        };
        let (_, cmds) = paint(&vm);
        assert!(
            cmds.iter()
                .any(|x| matches!(x,Cmd::CheckRoomEdit(v) if v==&direct))
        );
        vm.room_edit_access
            .checks
            .insert(direct.clone(), Some(Err("没有 SITE 写权限".into())));
        let (txt, cmds) = paint(&vm);
        for token in ["编辑所属房间", "没有 SITE 写权限", "R232", "纠正记录"] {
            assert!(txt.contains(token), "{txt}");
        }
        assert!(!cmds.iter().any(|x| matches!(x, Cmd::EditViewedRoom(_))));
        assert!(!vm.room_edit_access.allows(&direct));
        vm.room_edit_access
            .checks
            .insert(direct.clone(), Some(Ok(())));
        assert!(vm.room_edit_access.allows(&direct));
        assert!(!vm.room_edit_access.allows(&[RefU64(9)]));
        assert!(!paint(&vm).0.contains("没有 SITE 写权限"));
    }
}
