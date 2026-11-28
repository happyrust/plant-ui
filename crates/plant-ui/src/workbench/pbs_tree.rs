//! PBS 树视图（plant3d-web 模型树「PBS」页签的移植，ADR-0037）：顶部搜索框 + 刷新 + 状态行，
//! 取数失败的节点逐条列在树上方，下面是虚拟滚动的 `tree_row_ui` 行。
//!
//! 行的手势与模型树、房间树一致：点箭头展开 / 折叠、点眼睛只切可见性、点行选中（Ctrl / Shift）、双击展开、
//! 右键落在选择集外才重设选中。行的身份是服务端的 [`PbsNodeId`]：骨架行没有 refno，所以这里发的是
//! `Cmd::PbsTree(..)`，由宿主问到节点下的构件 refno 再转成既有的 `ModelAction`。
//!
//! 库供数 / 老服务端 / 重建中都是一句明白的注释态，不是灰页。

use egui::{Id, Margin, RichText, ScrollArea, TextEdit, Ui, UiBuilder};
use egui_phosphor::regular as ph;

use super::Pane;
use crate::pbs_tree::{LARGE_LOAD_CONFIRM_THRESHOLD, PbsNodeId, PbsNodeKind, PbsTreeAction};
use crate::room_tree::SelectModifiers;
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Status, Tokens, space};
use crate::style::widgets::{self, Eye, PaneNote, PaneState, RowIcon, RowTag, TreeRow};
use crate::vm::{PbsTreeDataVm, PbsTreeRowVm, PbsTreeVm, RowVisibility, WorkbenchVm};
use crate::{Cmd, ModelAction};

/// 搜索框的绘制状态（同房间树）：过滤词的真值在宿主，这里只是输入框里的草稿。
#[derive(Default)]
pub struct State {
    draft: String,
    synced: String,
}

pub fn show(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    state: &mut State,
    cmds: &mut Vec<Cmd>,
) {
    match &vm.pbs_tree {
        // 第一次画出来才拉根（plant3d-web：页签不在前台不拉数据）。
        PbsTreeVm::Idle => {
            cmds.push(Cmd::PbsTree(PbsTreeAction::Load));
            note(
                ui,
                t,
                d,
                PaneState::Loading,
                ph::SPINNER,
                "正在拉取 PBS 树…",
                None,
                false,
            );
        }
        PbsTreeVm::Loading => {
            note(
                ui,
                t,
                d,
                PaneState::Loading,
                ph::SPINNER,
                "正在拉取 PBS 树…",
                None,
                false,
            );
        }
        PbsTreeVm::Rebuilding { detail } => {
            if note(
                ui,
                t,
                d,
                PaneState::Loading,
                ph::SPINNER,
                "PBS 树正在重建",
                Some(
                    detail
                        .as_deref()
                        .unwrap_or("服务端先清后建，完成后自动取回；也可以点「重试」现在就问一次"),
                ),
                true,
            ) {
                cmds.push(Cmd::PbsTree(PbsTreeAction::Load));
            }
        }
        PbsTreeVm::Unavailable(reason) => {
            if note(ui, t, d, PaneState::Empty, ph::TREE, reason, None, true) {
                cmds.push(Cmd::PbsTree(PbsTreeAction::Load));
            }
        }
        PbsTreeVm::Failed(reason) => {
            if note(
                ui,
                t,
                d,
                PaneState::Error,
                ph::WARNING,
                "PBS 树取数失败",
                Some(reason),
                true,
            ) {
                cmds.push(Cmd::PbsTree(PbsTreeAction::Load));
            }
        }
        PbsTreeVm::Ready(data) => {
            egui::Frame::new().fill(t.bg_panel).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.spacing_mut().item_spacing.y = 0.0;
                header(ui, t, d, data, state, cmds);
                body(ui, t, d, vm, data, cmds);
            });
        }
    }
}

/// 搜索框 + 刷新 + 状态行 + 失败条。
fn header(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    data: &PbsTreeDataVm,
    state: &mut State,
    cmds: &mut Vec<Cmd>,
) {
    if data.filter != state.synced {
        state.draft = data.filter.clone();
        state.synced = data.filter.clone();
    }
    egui::Frame::new()
        .fill(t.bg_header)
        .inner_margin(Margin::symmetric(space::S2 as i8, space::S1 as i8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(d.px(4.0), space::S1);
            ui.horizontal(|ui| {
                let tool_w = d.px(26.0);
                let tools = if state.draft.is_empty() { 2.0 } else { 3.0 };
                let resp = ui.add(
                    TextEdit::singleline(&mut state.draft)
                        .id(Id::unique("pbs-tree-search"))
                        .desired_width((ui.available_width() - tool_w * tools).max(d.px(80.0)))
                        .font(Font::meta(d))
                        .background_color(t.bg_input)
                        .text_color(t.text_primary)
                        .hint_text(RichText::new("搜索已展开的节点名称").color(t.text_muted)),
                );
                if resp.changed() {
                    state.synced = state.draft.clone();
                    cmds.push(Cmd::PbsTree(PbsTreeAction::SetFilter(state.draft.clone())));
                }
                if !state.draft.is_empty()
                    && ui
                        .add(widgets::tool_btn(t, d, ph::X, false))
                        .on_hover_text("清空搜索")
                        .clicked()
                {
                    state.draft.clear();
                    state.synced.clear();
                    cmds.push(Cmd::PbsTree(PbsTreeAction::SetFilter(String::new())));
                }
                if ui
                    .add(widgets::tool_btn(t, d, ph::ARROWS_CLOCKWISE, false))
                    .on_hover_text("重新拉取 PBS 树（丢掉已取的各层）")
                    .clicked()
                {
                    cmds.push(Cmd::PbsTree(PbsTreeAction::Refresh));
                }
                if ui
                    .add(widgets::tool_btn(t, d, ph::TREE_STRUCTURE, false))
                    .on_hover_text("重建 PBS 树（先确认，再通知服务端整树重建）")
                    .clicked()
                {
                    cmds.push(Cmd::PbsTree(PbsTreeAction::RequestRebuild));
                }
            });
            let status = match data.total_elements {
                Some(total) => format!("根下构件 {total}"),
                None => "PBS 树".to_owned(),
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = d.px(4.0);
                ui.label(
                    RichText::new(status)
                        .font(Font::micro(d))
                        .color(t.text_muted),
                );
                ui.label(
                    RichText::new("· 点开才取一层，搜索只看已展开的层")
                        .font(Font::micro(d))
                        .color(t.text_muted),
                );
                let mut hide_empty = data.hide_empty;
                if ui
                    .checkbox(
                        &mut hide_empty,
                        RichText::new("过滤空节点")
                            .font(Font::micro(d))
                            .color(t.text_secondary),
                    )
                    .on_hover_text("隐藏「构件 0」的空房间与空专业分支")
                    .changed()
                {
                    cmds.push(Cmd::PbsTree(PbsTreeAction::SetHideEmpty(hide_empty)));
                }
            });
            if let Some(note_line) = data.health_note.as_deref() {
                let hover = data.health_hover.as_deref().unwrap_or(note_line);
                ui.add(
                    egui::Label::new(RichText::new(note_line).font(Font::micro(d)).color(t.warn))
                        .truncate(),
                )
                .on_hover_text(hover);
            }
            if let Some(rebuild_err) = data.rebuild_error.as_deref() {
                let line = format!("重建未启动：{rebuild_err}");
                ui.add(
                    egui::Label::new(RichText::new(&line).font(Font::micro(d)).color(t.danger))
                        .truncate(),
                )
                .on_hover_text(line);
            }
            for error in &data.errors {
                let line = format!("{}：{}", error.label, error.message);
                ui.add(
                    egui::Label::new(RichText::new(&line).font(Font::micro(d)).color(t.danger))
                        .truncate(),
                )
                .on_hover_text(line);
            }
        });
}

fn body(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    data: &PbsTreeDataVm,
    cmds: &mut Vec<Cmd>,
) {
    let rows = &data.rows;
    if rows.is_empty() {
        if !data.filter.trim().is_empty() {
            note(
                ui,
                t,
                d,
                PaneState::Empty,
                ph::TREE,
                "没有匹配的节点（搜索只看已展开的层）",
                None,
                false,
            );
        } else {
            ui.vertical_centered(|ui| {
                ui.add_space(d.px(24.0));
                if let Some(reason) = data.empty_reason.as_deref() {
                    ui.label(
                        RichText::new(format!("{}  PBS 树是空的", ph::WARNING))
                            .font(Font::meta_strong(d))
                            .color(t.danger),
                    );
                    ui.add_space(d.px(4.0));
                    ui.label(
                        RichText::new(reason)
                            .font(Font::micro(d))
                            .color(t.text_muted),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("{}  服务端还没有生成 PBS 树", ph::TREE))
                            .font(Font::meta_strong(d))
                            .color(t.text_secondary),
                    );
                    ui.add_space(d.px(4.0));
                    ui.label(
                        RichText::new("点下方按钮通知服务端按配置表建树，建完自动展示")
                            .font(Font::micro(d))
                            .color(t.text_muted),
                    );
                }
                ui.add_space(d.px(10.0));
                if ui
                    .add(
                        widgets::button(t, d, "重建 PBS 树")
                            .icon(ph::PLAY)
                            .primary(),
                    )
                    .clicked()
                {
                    cmds.push(Cmd::PbsTree(PbsTreeAction::RequestRebuild));
                }
            });
        }
        return;
    }
    egui::Frame::new()
        .fill(t.bg_panel)
        .inner_margin(Margin {
            left: space::S1 as i8,
            right: space::S1 as i8,
            top: space::S1 as i8,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            // 同模型树：`show_rows` 拿外层 ui 的 item_spacing.y 折算每行占位，设在闭包里就晚了。
            ui.spacing_mut().item_spacing.y = 0.0;
            let avail_w = ui.available_width();
            let row_w = min_content_width(d, rows).max(avail_w);
            let mut area = ScrollArea::both()
                .id_salt("pbs-tree-rows")
                .auto_shrink([false, false]);
            if let Some(y) = reveal_offset(ui, d, rows, data.reveal.as_ref()) {
                area = super::jump_scroll_to(ui, area, y);
            }
            // 模型动作要有真的渲染器才做得成，独立壳里不摆这几项（与模型树同一条房规）。
            let live = vm.view3d.as_ref().is_some_and(|v| v.live);
            area.show_rows(ui, d.row_h(), rows.len(), |ui, range| {
                ui.set_min_width(row_w);
                for row in &rows[range] {
                    ui.set_width(row_w);
                    row_ui(ui, t, d, row, &data.selected_ids, live, cmds);
                }
            });
        });
}

/// 按当前可见行的缩进与文字长度给足最小行宽（PBS 最深 12 层，窄面板下横向滚动，不把房号与分支名挤没）。
fn min_content_width(d: Density, rows: &[PbsTreeRowVm]) -> f32 {
    rows.iter()
        .map(|row| {
            let text_w: f32 = row
                .label
                .chars()
                .map(|c| if c.is_ascii() { d.px(7.2) } else { d.px(12.5) })
                .sum();
            let tag_w = if row.kind == PbsNodeKind::Room {
                d.px(48.0)
            } else {
                0.0
            };
            row.depth as f32 * d.px(13.0) + text_w + tag_w + d.px(145.0)
        })
        .fold(0.0_f32, f32::max)
}

fn row_icon(row: &PbsTreeRowVm) -> &'static str {
    match row.kind {
        PbsNodeKind::Room => ph::DOOR_OPEN,
        PbsNodeKind::Element => super::noun_icon(&row.noun),
        PbsNodeKind::Fixed | PbsNodeKind::Other => ph::FOLDER,
    }
}

fn row_ui(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row: &PbsTreeRowVm,
    selected_ids: &[PbsNodeId],
    live: bool,
    cmds: &mut Vec<Cmd>,
) {
    let meta = if row.loading {
        "加载中…"
    } else {
        row.meta.as_str()
    };
    let room_tag = [RowTag {
        icon: None,
        text: "房间",
        tone: Status::Info,
    }];
    let tags: &[RowTag<'_>] = if row.kind == PbsNodeKind::Room {
        &room_tag
    } else {
        &[]
    };
    // 行 id 按节点身份定死（理由同模型树：虚拟滚动下自动 id 是「第几行」，行序一变右键菜单就串行）。
    let id = Id::unique(("wb-pbs-tree-row", &row.id));
    let out = ui
        .scope_builder(UiBuilder::new().scope_id(id), |ui| {
            widgets::tree_row_ui(
                ui,
                t,
                d,
                TreeRow {
                    depth: row.depth as usize,
                    icon: RowIcon::Glyph(row_icon(row)),
                    label: &row.label,
                    meta,
                    selected: row.selected,
                    primary: row.primary,
                    expandable: row.expandable,
                    eye: if live {
                        row.visibility.map(eye_of)
                    } else {
                        None
                    },
                    tone: if row.matched {
                        Status::Info
                    } else {
                        Status::Neutral
                    },
                    tags,
                },
            )
        })
        .inner;
    if let Some(refno) = row.refno {
        out.response
            .clone()
            .on_hover_text(format!("{} · {}", row.label, refno.to_slash_string()));
    }
    let accessible_label = format!("pbs-tree {:?}; label={}", row.kind, row.label);
    ui.ctx().accesskit_node_builder(out.response.id, |node| {
        node.set_role(egui::accesskit::Role::TreeItem);
        node.set_label(accessible_label);
        if let Some(expanded) = row.expandable {
            node.set_expanded(expanded);
        }
    });
    let hit = |r: Option<egui::Rect>| {
        r.is_some_and(|r| {
            out.response
                .interact_pointer_pos()
                .is_some_and(|p| r.contains(p))
        })
    };
    let on_caret = hit(out.caret_rect);
    if hit(out.eye_rect) {
        if out.response.clicked() {
            cmds.push(Cmd::PbsTree(PbsTreeAction::SetVisible {
                ids: vec![row.id.clone()],
                visible: row.next_visible,
                confirmed: false,
            }));
        }
    } else if out.response.double_clicked() && row.expandable.is_some() && !on_caret {
        cmds.push(Cmd::PbsTree(PbsTreeAction::ToggleExpand(row.id.clone())));
    } else if out.response.clicked() {
        if on_caret && !out.response.double_clicked() {
            cmds.push(Cmd::PbsTree(PbsTreeAction::ToggleExpand(row.id.clone())));
        } else if !out.response.double_clicked() {
            let mods = ui.input(|i| i.modifiers);
            cmds.push(Cmd::PbsTree(PbsTreeAction::Select {
                id: row.id.clone(),
                modifiers: SelectModifiers {
                    shift: mods.shift,
                    command: mods.command,
                },
            }));
        }
    }
    // 右键落在选择集外才重设选中，落在集内保持整批（同模型树）。
    if out.response.secondary_clicked() && !row.selected {
        cmds.push(Cmd::PbsTree(PbsTreeAction::Select {
            id: row.id.clone(),
            modifiers: SelectModifiers::default(),
        }));
    }
    out.response
        .context_menu(|ui| row_menu(ui, d, row, selected_ids, live, cmds));
}

/// Vm 的四态可见性翻成组件层的画法（同 `tree::eye_of`）。
fn eye_of(vis: RowVisibility) -> Eye {
    match vis {
        RowVisibility::Unloaded => Eye::Unloaded,
        RowVisibility::Shown => Eye::Shown,
        RowVisibility::Hidden => Eye::Hidden,
        RowVisibility::Partial => Eye::Partial,
    }
}

/// 行的右键菜单（照 plant3d-web `PbsTreePanel.vue`，计划 D5）：聚焦 · 隔离 · 取消隔离 · 显示 / 隐藏 ·
/// 加载模型；多选集内右键时模型动作整批作用于已选节点；构件行多「查看关联房间」「查看属性」「复制 REFNO」，
/// 房间行多「在房间树查看」「聚焦房间」。
fn row_menu(
    ui: &mut Ui,
    d: Density,
    row: &PbsTreeRowVm,
    selected_ids: &[PbsNodeId],
    live: bool,
    cmds: &mut Vec<Cmd>,
) {
    ui.set_min_width(d.px(200.0));
    let id = row.id.clone();
    let targets: Vec<PbsNodeId> = if row.selected && selected_ids.len() > 1 {
        selected_ids.to_vec()
    } else {
        vec![id.clone()]
    };
    let batch_suffix = if targets.len() > 1 {
        format!("（已选 {} 项）", targets.len())
    } else {
        String::new()
    };
    let mut grouped = false;
    if let Some(open) = row.expandable {
        let (icon, label) = if open {
            (ph::CARET_DOWN, "折叠")
        } else {
            (ph::CARET_RIGHT, "展开")
        };
        if ui.button(format!("{icon}  {label}")).clicked() {
            cmds.push(Cmd::PbsTree(PbsTreeAction::ToggleExpand(id.clone())));
            ui.close();
        }
        grouped = true;
    }
    if live {
        if grouped {
            ui.separator();
        }
        if ui
            .button(format!("{}  聚焦{batch_suffix}", ph::CROSSHAIR_SIMPLE))
            .on_hover_text("对准已加载几何的并集盒；一个都没加载时相机不动，先「加载模型」")
            .clicked()
        {
            cmds.push(Cmd::PbsTree(PbsTreeAction::Focus(targets.clone())));
            ui.close();
        }
        if targets.len() == 1
            && row.kind == PbsNodeKind::Room
            && let Some(room) = row.refno
            && ui
                .button(format!("{}  聚焦房间（房间视图）", ph::DOOR_OPEN))
                .on_hover_text("隔离这间房的成员、半透明房间体、相机对准房间，详情进「房间」页签")
                .clicked()
        {
            cmds.push(Cmd::FocusRoom(room));
            ui.close();
        }
        if ui
            .button(format!("{}  隔离{batch_suffix}", ph::SELECTION))
            .on_hover_text("目标下的构件留实体，其余隐藏")
            .clicked()
        {
            cmds.push(Cmd::PbsTree(PbsTreeAction::Isolate(targets.clone())));
            ui.close();
        }
        if ui
            .button(format!("{}  取消隔离", ph::SELECTION_SLASH))
            .clicked()
        {
            cmds.push(Cmd::Model(ModelAction::ExitIsolate));
            ui.close();
        }
        ui.separator();
        if ui
            .button(format!("{}  显示{batch_suffix}", ph::EYE))
            .clicked()
        {
            cmds.push(Cmd::PbsTree(PbsTreeAction::SetVisible {
                ids: targets.clone(),
                visible: true,
                confirmed: false,
            }));
            ui.close();
        }
        if ui
            .button(format!("{}  隐藏{batch_suffix}", ph::EYE_SLASH))
            .clicked()
        {
            cmds.push(Cmd::PbsTree(PbsTreeAction::SetVisible {
                ids: targets.clone(),
                visible: false,
                confirmed: false,
            }));
            ui.close();
        }
        let load_suffix = if targets.len() > 1 {
            batch_suffix.clone()
        } else {
            row.count
                .map(|count| format!("（{count} 个构件）"))
                .unwrap_or_default()
        };
        if ui
            .button(format!("{}  加载模型{load_suffix}", ph::DOWNLOAD_SIMPLE))
            .on_hover_text(format!(
                "显示目标下全部构件的模型并取景；超过 {LARGE_LOAD_CONFIRM_THRESHOLD} 个先确认"
            ))
            .clicked()
        {
            cmds.push(Cmd::PbsTree(PbsTreeAction::LoadModels {
                ids: targets,
                confirmed: false,
            }));
            ui.close();
        }
        grouped = true;
    }
    let Some(refno) = row.refno else {
        return;
    };
    match row.kind {
        PbsNodeKind::Element => {
            if grouped {
                ui.separator();
            }
            if ui
                .button(format!("{}  查看关联房间", ph::DOOR_OPEN))
                .clicked()
            {
                cmds.push(Cmd::ShowRooms(refno));
                ui.close();
            }
            if ui
                .button(format!("{}  查看属性", ph::SLIDERS_HORIZONTAL))
                .clicked()
            {
                cmds.push(Cmd::SelectElement(refno));
                cmds.push(Cmd::FocusPane(Pane::Properties));
                ui.close();
            }
            if ui
                .button(format!("{}  复制 REFNO", ph::COPY_SIMPLE))
                .clicked()
            {
                ui.ctx().copy_text(refno.to_string());
                ui.close();
            }
        }
        PbsNodeKind::Room => {
            if grouped {
                ui.separator();
            }
            if ui
                .button(format!("{}  在房间树查看", ph::TREE_VIEW))
                .on_hover_text("切到「房间树」面板，取这间房的树、展开并滚到它")
                .clicked()
            {
                cmds.push(Cmd::RevealRoomInTree(refno));
                ui.close();
            }
        }
        PbsNodeKind::Fixed | PbsNodeKind::Other => {}
    }
}

/// 显示 / 加载超过阈值的确认框（与 plant3d-web、房间树同阈值）。窗口级：页签切走了它也在。
/// 关窗等于取消——右上角那个叉与「取消」必须是同一件事。
pub fn confirm_dialog(
    ctx: &egui::Context,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    cmds: &mut Vec<Cmd>,
) {
    let PbsTreeVm::Ready(data) = &vm.pbs_tree else {
        return;
    };
    if data.rebuild_confirm {
        let mut open = true;
        egui::Window::new("确认重建 PBS 树")
            .id(Id::unique("plant-pbs-rebuild-confirm"))
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "服务端将先清空现有 PBS 树，再按六段顺序重新构建（清理旧表 → 专业码 → 固定骨架 → 房间节点 → 房间专业 → 构件挂接）。确认开始吗？",
                    )
                    .color(t.text_primary),
                );
                ui.add_space(d.px(6.0));
                ui.label(
                    RichText::new(
                        "样例工程约需数分钟；重建期间 PBS 树暂不可读，面板会实时显示当前阶段并在完成后自动刷新。",
                    )
                    .small()
                    .color(t.text_muted),
                );
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            widgets::button(t, d, "确认重建")
                                .icon(ph::PLAY)
                                .primary(),
                        )
                        .clicked()
                    {
                        cmds.push(Cmd::PbsTree(PbsTreeAction::ConfirmRebuild));
                    }
                    if ui.add(widgets::button(t, d, "取消")).clicked() {
                        cmds.push(Cmd::PbsTree(PbsTreeAction::CancelRebuild));
                    }
                });
            });
        if !open {
            cmds.push(Cmd::PbsTree(PbsTreeAction::CancelRebuild));
        }
    }
    let Some(confirm) = &data.confirm else {
        return;
    };
    let mut open = true;
    let (verb, title) = if confirm.load {
        ("加载", "加载数量较多")
    } else {
        ("显示", "显示数量较多")
    };
    let accept_label = format!("{verb} {} 个", confirm.count);
    egui::Window::new(title)
        .id(Id::unique("plant-pbs-tree-confirm"))
        .collapsible(false)
        .resizable(false)
        .default_width(440.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(format!(
                    "「{}」下有 {} 个构件（超过 {} 个），{verb}可能要等一会儿。继续吗？",
                    confirm.label, confirm.count, LARGE_LOAD_CONFIRM_THRESHOLD
                ))
                .color(t.text_primary),
            );
            ui.add_space(d.px(6.0));
            let hint = if confirm.load {
                "进度在状态栏「加载模型网格」那一格；装完自动取景到这一支。"
            } else {
                "进度在状态栏「加载模型网格」那一格。"
            };
            ui.label(RichText::new(hint).small().color(t.text_muted));
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        widgets::button(t, d, &accept_label)
                            .icon(ph::DOWNLOAD_SIMPLE)
                            .primary(),
                    )
                    .clicked()
                {
                    let ids = confirm.ids.clone();
                    cmds.push(Cmd::PbsTree(if confirm.load {
                        PbsTreeAction::LoadModels {
                            ids,
                            confirmed: true,
                        }
                    } else {
                        PbsTreeAction::SetVisible {
                            ids,
                            visible: true,
                            confirmed: true,
                        }
                    }));
                }
                if ui.add(widgets::button(t, d, "取消")).clicked() {
                    cmds.push(Cmd::PbsTree(PbsTreeAction::CancelConfirm));
                }
            });
        });
    if !open {
        cmds.push(Cmd::PbsTree(PbsTreeAction::CancelConfirm));
    }
}

/// 把目标行摆到视野正中所需的滚动偏移（同 `tree::reveal_offset`，行按节点身份找）。
fn reveal_offset(
    ui: &Ui,
    d: Density,
    rows: &[PbsTreeRowVm],
    reveal: Option<&PbsNodeId>,
) -> Option<f32> {
    let id = reveal?;
    let idx = rows.iter().position(|r| &r.id == id)?;
    let row_h = d.row_h();
    let view_h = ui.available_height();
    let max = (rows.len() as f32 * row_h - view_h).max(0.0);
    Some((idx as f32 * row_h + row_h / 2.0 - view_h / 2.0).clamp(0.0, max))
}

#[allow(clippy::too_many_arguments)]
fn note(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    state: PaneState,
    icon: &str,
    text: &str,
    detail: Option<&str>,
    retry: bool,
) -> bool {
    widgets::pane_note(
        ui,
        t,
        d,
        PaneNote {
            state,
            icon,
            text,
            detail,
            retry,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pbs_tree::PbsNodeKind;
    use crate::vm::PbsTreeErrorVm;

    fn row(id: &str, kind: PbsNodeKind, label: &str, meta: &str, depth: u16) -> PbsTreeRowVm {
        PbsTreeRowVm {
            id: PbsNodeId(id.into()),
            kind,
            depth,
            label: label.into(),
            meta: meta.into(),
            noun: String::new(),
            expandable: (!meta.is_empty()).then_some(true),
            loading: false,
            visibility: Some(RowVisibility::Unloaded),
            next_visible: true,
            selected: false,
            primary: false,
            refno: None,
            count: None,
            matched: false,
        }
    }

    /// 真画一遍：行名、行尾「构件 N」、房间标签、状态行与失败条都画出来了。
    #[test]
    fn rows_tail_tags_status_and_errors_are_painted() {
        let t = crate::style::theme_tokens::current();
        let d = Density::Standard;
        let vm = WorkbenchVm {
            pbs_tree: PbsTreeVm::Ready(PbsTreeDataVm {
                rows: vec![
                    row(
                        "pbs:1",
                        PbsNodeKind::Fixed,
                        "\"华龙一号\" 标准SSC结构",
                        "构件 18361",
                        0,
                    ),
                    row("pbs:3", PbsNodeKind::Room, "R512", "构件 485", 1),
                    row("pbs:24383_101197", PbsNodeKind::Element, "CAP 1", "", 2),
                ],
                total_elements: Some(18361),
                filter: String::new(),
                hide_empty: false,
                selected_ids: Vec::new(),
                errors: vec![PbsTreeErrorVm {
                    id: PbsNodeId("pbs:9".into()),
                    label: "6层".into(),
                    message: "模型服务够不着".into(),
                }],
                reveal: None,
                confirm: None,
                empty_reason: None,
                health_note: None,
                health_hover: None,
                rebuild_confirm: false,
                rebuild_error: None,
            }),
            ..Default::default()
        };
        let mut state = State::default();
        let mut cmds = Vec::new();
        let text = super::super::painted_text(|ui| show(ui, &t, d, &vm, &mut state, &mut cmds));
        for needle in [
            "根下构件 18361",
            "\"华龙一号\" 标准SSC结构",
            "构件 18361",
            "R512",
            "房间",
            "构件 485",
            "CAP 1",
            "6层：模型服务够不着",
        ] {
            assert!(text.contains(needle), "没画出「{needle}」：\n{text}");
        }
        assert!(cmds.is_empty(), "画一遍不该发任何命令：{cmds:?}");
    }

    /// 面板第一次画出来才拉根；重建中与不可用都是一句注释。
    #[test]
    fn idle_asks_for_roots_and_notes_say_why() {
        let t = crate::style::theme_tokens::current();
        let d = Density::Standard;
        let mut cmds = Vec::new();
        let idle = WorkbenchVm::default();
        super::super::painted_text(|ui| show(ui, &t, d, &idle, &mut State::default(), &mut cmds));
        assert!(cmds.contains(&Cmd::PbsTree(PbsTreeAction::Load)));
        let rebuilding = WorkbenchVm {
            pbs_tree: PbsTreeVm::Rebuilding {
                detail: Some(
                    "当前阶段：构件挂接（第 6/6 段）\n已完成：专业码 +59 · 房间节点 +229".into(),
                ),
            },
            ..Default::default()
        };
        let text = super::super::painted_text(|ui| {
            show(
                ui,
                &t,
                d,
                &rebuilding,
                &mut State::default(),
                &mut Vec::new(),
            )
        });
        assert!(text.contains("PBS 树正在重建"), "{text}");
        assert!(text.contains("构件挂接（第 6/6 段）"), "{text}");
        let store = WorkbenchVm {
            pbs_tree: PbsTreeVm::Unavailable("PBS 树只在服务供数下有".into()),
            ..Default::default()
        };
        let text = super::super::painted_text(|ui| {
            show(ui, &t, d, &store, &mut State::default(), &mut Vec::new())
        });
        assert!(text.contains("PBS 树只在服务供数下有"), "{text}");

        let confirm_vm = WorkbenchVm {
            pbs_tree: PbsTreeVm::Ready(PbsTreeDataVm {
                rebuild_confirm: true,
                health_note: Some("上次重建告警 1 条".into()),
                health_hover: Some("• 在册房间读不到 FRMW 名字".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let modal_text = super::super::painted_text(|ui| {
            show(
                ui,
                &t,
                d,
                &confirm_vm,
                &mut State::default(),
                &mut Vec::new(),
            );
            confirm_dialog(ui.ctx(), &t, d, &confirm_vm, &mut Vec::new());
        });
        assert!(modal_text.contains("重建 PBS 树"), "{modal_text}");
        assert!(modal_text.contains("确认重建"), "{modal_text}");
        assert!(modal_text.contains("上次重建告警 1 条"), "{modal_text}");
    }
}
