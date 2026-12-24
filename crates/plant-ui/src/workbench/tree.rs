//! 模型树视图（M1-2）：虚拟化滚动 + 懒加载展开。
//!
//! 万行级靠两层配合：App 侧只在结构变化时展平可见行（Vm 逐帧只读），
//! 这里用 `show_rows` 只画视口内的行；行内文字裁剪由 `tree_row_ui` 保证，
//! 长 PDMS 名不会撑破行。

mod row;

use egui::text::{LayoutJob, TextFormat};
use egui::{Id, ScrollArea, Ui, UiBuilder};
use egui_phosphor::regular as ph;

use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Status, Tokens, space};
use crate::style::widgets::{self, Eye, PaneNote, PaneState, RowIcon, RowTag, TreeRow};
use crate::vm::{DimensionsVm, RoomVm, RowVisibility, Selection, TreeRowVm, TreeVm, WorkbenchVm};
use crate::{Cmd, ModelAction};

fn matches_query(row: &TreeRowVm, needle: &str) -> bool {
    row.name.to_lowercase().contains(needle)
        || row.full_name.to_lowercase().contains(needle)
        || row.noun.to_lowercase().contains(needle)
        || row.refno.to_string().contains(needle)
        || row.refno.to_e3d_id().contains(needle)
}

/// Group references can appear under more than one parent. A reverse pass
/// retains the relevant ancestor paths of each matching occurrence.
pub fn filtered_rows(
    rows: Vec<TreeRowVm>,
    query: &str,
) -> (Vec<TreeRowVm>, Vec<aios_core::RefU64>) {
    scoped_rows(
        rows,
        query,
        TreeScope::All,
        &crate::vm::Selection::default(),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TreeScope {
    #[default]
    All,
    Selected,
    Visible,
    Issues,
}

pub fn scoped_rows(
    mut rows: Vec<TreeRowVm>,
    query: &str,
    scope: TreeScope,
    selection: &Selection,
) -> (Vec<TreeRowVm>, Vec<aios_core::RefU64>) {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() && scope == TreeScope::All {
        return (rows, Vec::new());
    }
    let selected = (scope == TreeScope::Selected).then(|| {
        selection
            .to_vec()
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
    });
    let mut seen = std::collections::HashSet::new();
    let mut matches = Vec::new();
    let mut keep = vec![false; rows.len()];
    let mut needed_parent = None;
    for (i, row) in rows.iter_mut().enumerate().rev() {
        let hit = match scope {
            TreeScope::All => true,
            TreeScope::Selected => selected.as_ref().is_some_and(|s| s.contains(&row.refno)),
            TreeScope::Visible => matches!(
                row.visibility,
                RowVisibility::Shown | RowVisibility::Partial
            ),
            TreeScope::Issues => {
                row.load_failed || row.unresolved > 0 || row.group_view_unsupported
            }
        } && (needle.is_empty() || matches_query(row, &needle));
        let ancestor = needed_parent == Some(row.depth);
        if hit || ancestor {
            keep[i] = true;
            row.expandable = ancestor.then_some(true);
            needed_parent = row.depth.checked_sub(1);
            if hit {
                matches.push(row.refno);
            }
        }
    }
    matches.reverse();
    matches.retain(|r| seen.insert(*r));
    let mut keep = keep.into_iter();
    rows.retain(|_| keep.next().unwrap_or(false));
    (rows, matches)
}

#[derive(Default)]
pub(super) struct Filter {
    pub(super) open: bool,
    focus: bool,
    text: String,
    before_preedit: Option<String>,
    undo: Option<Selection>,
    isolated_by_filter: bool,
    pub(super) search_project: bool,
    pub(super) other_editor: bool,
    offset: f32,
    restore_offset: bool,
}

pub(super) fn selection_keys_id() -> Id {
    Id::unique("model-tree-keys")
}

impl Filter {
    pub(super) fn suspend(&mut self) -> Self {
        let mut saved = std::mem::take(self);
        saved.restore_offset = true;
        saved.focus = false;
        saved.search_project = false;
        saved.other_editor = false;
        saved
    }

    pub(super) fn release_isolation(&mut self) {
        self.isolated_by_filter = false;
    }

    pub(super) fn project_query(&self, ui: &Ui) -> Option<&str> {
        let id = Id::unique("workbench-tree-filter");
        (self.open && (self.search_project || ui.memory(|m| m.has_focus(id)))).then_some(&self.text)
    }

    pub(super) fn summon(&mut self) {
        self.open = true;
        self.focus = true;
    }

    fn bar(&mut self, ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        use crate::settings::shortcuts::Action;
        let filter_key = vm.shortcuts.label(Action::Filter);
        let classic = super::current_layout(ui.ctx()).1;
        let id = Id::unique("workbench-tree-filter");
        // egui 可以在本帧绘制前因 Esc 释放编辑焦点，所以保留组合开始前的查询。
        let can_cancel = ui.is_enabled()
            && self.open
            && !vm.shortcuts_blocked
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none());
        let cancel_preedit = can_cancel
            && self.before_preedit.is_some()
            && (!self.other_editor || ui.memory(|m| m.had_focus_last_frame(id)))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if cancel_preedit {
            self.text = self.before_preedit.take().unwrap_or_default();
            self.focus = true;
        }
        let mut close = can_cancel
            && !cancel_preedit
            && !crate::settings::shortcuts::composing(ui.ctx())
            && (!self.other_editor || ui.memory(|m| m.had_focus_last_frame(id)))
            && (!ui.ctx().text_edit_focused() || ui.memory(|m| m.has_focus(id)))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        egui::Frame::new()
            .fill(t.bg_panel)
            .inner_margin(if classic {
                egui::Margin::symmetric(6, 3)
            } else {
                egui::Margin::symmetric(d.px(9.) as i8, d.px(8.) as i8)
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = egui::vec2(d.px(4.), d.px(2.));
                ui.horizontal(|ui| {
                    if classic && !self.open {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{}  筛选模型树",
                                        ph::MAGNIFYING_GLASS
                                    ))
                                    .color(t.text_muted),
                                )
                                .frame(false),
                            )
                            .on_hover_text(format!("筛选已加载的节点  {filter_key}"))
                            .clicked()
                        {
                            self.summon();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(&filter_key)
                                    .font(Font::micro(d))
                                    .color(t.text_muted),
                            );
                        });
                    } else {
                        if std::mem::take(&mut self.focus) {
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                        let mut commit = false;
                        let mut end_preedit = false;
                        if ui.memory(|m| m.has_focus(id)) && !cancel_preedit {
                            ui.input(|i| {
                                for event in &i.events {
                                    match event {
                                        egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                                            end_preedit = text.is_empty();
                                            if !end_preedit && self.before_preedit.is_none() {
                                                self.before_preedit = Some(self.text.clone());
                                            }
                                        }
                                        egui::Event::Ime(egui::ImeEvent::Commit(_)) => commit = true,
                                        _ => {}
                                    }
                                }
                            });
                        }
                        let input = if classic {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.text)
                                    .id(id)
                                    .desired_width((ui.available_width() - d.px(36.)).max(24.))
                                    .hint_text("名称、类型或参考号"),
                            )
                        } else {
                            let w = (ui.available_width() - d.input_h() - ui.spacing().item_spacing.x)
                                .max(d.px(50.));
                            let hint = format!("{}  名称、类型或参考号", ph::MAGNIFYING_GLASS);
                            widgets::text_input(ui, t, d, id, &mut self.text, &hint, w)
                                .on_hover_text(format!(
                                    "筛选已加载节点  {filter_key}\n项目搜索  {}",
                                    vm.shortcuts.label(Action::Search)
                                ))
                        };
                        // 暂停筛选或切换工程后，常驻输入框可能仍持有上帧焦点。
                        // 等用户重新点入或编辑再展开，不能仅靠旧焦点重开。
                        if input.gained_focus() || input.clicked() || input.changed() {
                            self.open = true;
                        }
                        if commit {
                            self.before_preedit = None;
                        } else if (end_preedit || !input.has_focus())
                            && let Some(original) = self.before_preedit.take()
                        {
                            self.text = original;
                        }
                        if (input.changed() || commit)
                            && self.before_preedit.is_none()
                            && !cancel_preedit
                            && self.text != vm.tree_filter
                        {
                            cmds.push(Cmd::FilterTree(self.text.clone(), vm.tree_scope));
                        }
                        if classic {
                            close |= ui.button(ph::X).on_hover_text("退出筛选  Esc").clicked();
                        } else if self.open {
                            close |= ui
                                .add_sized([d.input_h(); 2], egui::Button::new(ph::X).frame(false))
                                .on_hover_text("清除并退出筛选  Esc")
                                .clicked();
                        } else if ui
                            .add_sized([d.input_h(); 2], egui::Button::new(ph::FUNNEL).frame(false))
                            .on_hover_text("按选择、可见性或异常筛选")
                            .clicked()
                        {
                            self.summon();
                        }
                    }
                });
                if self.open {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = d.px(2.);
                        ui.spacing_mut().button_padding.x = d.px(5.);
                        for (scope, label) in [
                            (TreeScope::All, "全部"),
                            (TreeScope::Selected, "已选"),
                            (TreeScope::Visible, "可见"),
                            (TreeScope::Issues, "异常"),
                        ] {
                            if ui.selectable_label(vm.tree_scope == scope, label).clicked() {
                                cmds.push(Cmd::FilterTree(self.text.clone(), scope));
                            }
                        }
                        ui.label(
                            egui::RichText::new("仅已加载")
                                .font(Font::micro(d))
                                .color(t.text_muted),
                        )
                        .on_hover_text("筛选范围仅限模型树中已经加载的节点");
                    });
                }
                if let Some(saved) = &vm.suspended_tree_filter {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(egui::Button::new(format!("恢复筛选「{saved}」")).truncate())
                            .on_hover_text(saved).clicked() {
                            cmds.push(Cmd::RestoreTreeFilter);
                        }
                        if ui.small_button("继续浏览").clicked() {
                            cmds.push(Cmd::KeepTreeLocation);
                        }
                    });
                }
                if !vm.isolated {
                    self.isolated_by_filter = false;
                }
                if (self.undo.is_some() || self.isolated_by_filter) && ui.button("撤销").clicked() {
                    if let Some(old) = self.undo.take() {
                        cmds.push(Cmd::SetSelection(old));
                    }
                    if std::mem::take(&mut self.isolated_by_filter) && vm.isolated {
                        cmds.push(Cmd::Model(ModelAction::ExitIsolate));
                    }
                }
                if self.open && (!self.text.trim().is_empty() || vm.tree_scope != TreeScope::All) {
                    let ready = vm.tree_filter == self.text && !vm.tree_matches.is_empty();
                    if vm.tree_filter == self.text
                        && vm.tree_matches.is_empty()
                        && matches!(&vm.tree, TreeVm::Ready(_))
                    {
                        if self.text.trim().is_empty() {
                            return;
                        }
                        let label = format!("在项目中搜索「{}」", self.text.trim());
                        if ui
                            .add_sized(
                                [ui.available_width(), d.px(26.)],
                                egui::Button::new(egui::RichText::new(&label).color(t.accent))
                                    .truncate(),
                            )
                            .on_hover_text(format!(
                                "{label}  {}",
                                vm.shortcuts.label(Action::Search)
                            ))
                            .clicked()
                        {
                            self.search_project = true;
                            ui.ctx().request_repaint();
                        }
                        return;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{} 项", vm.tree_matches.len()))
                                .color(t.accent),
                        );
                        if ui.add_enabled(ready, egui::Button::new("全选")).clicked() {
                            self.undo.get_or_insert_with(|| vm.selection.clone());
                            cmds.push(Cmd::SetSelection(Selection::from_ordered(&vm.tree_matches)));
                        }
                        if ui
                            .add_enabled(
                                ready
                                    && vm.view3d.as_ref().is_some_and(|v| v.live)
                                    && (!vm.isolated || self.isolated_by_filter),
                                egui::Button::new("隐藏其他"),
                            )
                            .on_disabled_hover_text("需启动三维视口并退出已有隔离")
                            .clicked()
                        {
                            self.isolated_by_filter = true;
                            cmds.push(Cmd::IsolateTreeMatches(vm.tree_matches.clone()));
                        }
                    });
                }
            });
        if !classic {
            super::chrome::hairline(ui, t);
        }
        if close {
            ui.memory_mut(|m| m.surrender_focus(id));
            *self = Self::default();
            cmds.push(Cmd::FilterTree(String::new(), TreeScope::All));
        }
    }
}

pub fn show(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    rows_ui(ui, t, d, vm, cmds, None);
}

pub(super) fn show_filtered(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    filter: &mut Filter,
    cmds: &mut Vec<Cmd>,
) {
    ui.spacing_mut().item_spacing.y = 0.;
    filter.bar(ui, t, d, vm, cmds);
    rows_ui(ui, t, d, vm, cmds, Some(filter));
}

/// 只携带拖动起点。松开后由宿主从当前模型树重新核对类型、名称和库号。
pub(super) struct IncrementDrag(pub aios_core::RefU64);

fn increment_drag_source(out: &widgets::TreeRowOut, row: &TreeRowVm, d: Density, classic: bool) {
    if !row.refno.is_valid() || row.noun.trim().is_empty() {
        return;
    }
    let response = out.response.interact(egui::Sense::drag());
    let on_control = |pos: egui::Pos2| {
        let left = if classic {
            out.caret_rect.map_or(response.rect.left(), |r| r.right())
        } else {
            row::name_start(response.rect, d, row.depth, out.eye_rect.is_some())
        };
        pos.x < left
            || [out.caret_rect, out.eye_rect]
                .into_iter()
                .flatten()
                .any(|r| r.contains(pos))
    };
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(origin) = response.ctx.input(|i| i.pointer.press_origin())
        && !on_control(origin)
    {
        response.dnd_set_drag_payload(IncrementDrag(row.refno));
    }
    if response.hovered() && response.hover_pos().is_some_and(|pos| !on_control(pos)) {
        response.on_hover_text("拖到「增量记录」页签或面板，快速填入节点和 DB 号");
    }
}

fn rows_ui(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>, mut filter: Option<&mut Filter>) {
    match &vm.tree {
        TreeVm::Loading => {
            note(ui, t, d, PaneState::Loading, ph::SPINNER, "正在连接数据源…");
        }
        // 树上的失败只有一种来源：连接或根层查询没成。重试就是重连，
        // 不必让用户跑去命令行找那一行的「重试」。
        TreeVm::Failed(reason) => {
            if note(ui, t, d, PaneState::Error, ph::WARNING, reason) {
                cmds.push(Cmd::Reconnect);
            }
        }
        TreeVm::Ready(rows) if rows.is_empty() => {
            note(
                ui,
                t,
                d,
                PaneState::Empty,
                ph::TREE_STRUCTURE,
                if vm.tree_filter.trim().is_empty() && vm.tree_scope == TreeScope::All {
                    "当前库下没有 SITE"
                } else {
                    "已加载节点中没有匹配项"
                },
            );
        }
        TreeVm::Ready(rows) => {
            let classic = super::current_layout(ui.ctx()).1;
            let row_h = if classic { d.row_h() } else { row::height(d) };
            let inset = if classic { space::S1 as i8 } else { 0 };
            egui::Frame::new()
                .fill(t.bg_panel)
                .inner_margin(egui::Margin {
                    left: inset,
                    right: inset,
                    top: space::S1 as i8,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    // show_rows 是拿**外层** ui 的 item_spacing.y 去折算每行占位的，
                    // 设在闭包里就晚了：行按 26 画、位子却按 26+6 留，滚动条会比
                    // 内容长出近四分之一，能一路滚进底下的空白里。
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let filtering =
                        !vm.tree_filter.trim().is_empty() || vm.tree_scope != TreeScope::All;
                    let mut area = ScrollArea::vertical()
                        .id_salt(("tree-scroll", &vm.project, filtering))
                        .auto_shrink([false, false]);
                    if let Some(state) = filter.as_deref_mut() && std::mem::take(&mut state.restore_offset) {
                        area = super::jump_scroll_to(ui, area, state.offset);
                    } else if let Some(y) = reveal_offset(ui, row_h, rows, vm.tree_reveal) {
                        area = super::jump_scroll_to(ui, area, y);
                    }
                    // 模型动作要有真的渲染器才做得成，独立壳里不摆这几项。
                    let live = vm.view3d.as_ref().is_some_and(|v| v.live);
                    let primary = vm.selection.primary();
                    let visible = area.show_rows(ui, row_h, rows.len(), |ui, range| {
                        let needle = vm.tree_filter.trim().to_lowercase();
                        for row in &rows[range] {
                            let mut tone = *t;
                            if !needle.is_empty() && !matches_query(row, &needle) {
                                tone.text_primary = t.text_muted;
                            }
                            let meta = if row.loading {
                                "加载中…"
                            } else if row.load_failed {
                                tone.text_muted = t.danger;
                                "加载失败"
                            } else if row.visibility_unknown {
                                "状态未知"
                            } else {
                                row.noun.as_str()
                            };
                            // 行 id 按 refno 定死：虚拟滚动下自动 id 是「第几行」，
                            // 行序一变同一个 id 就落到另一个元素上，右键菜单会跟着串行。
                            //
                            // 这里要的是 `UiBuilder::id` 而不是 `push_id`：`push_id` 只
                            // 定住子 Ui 的 `id`，它内部控件仍从 `unique_id` 取号，而
                            // `unique_id = id.with(父 Ui 的自动计数)` 又把行序混了回来。
                            // 展开 / 折叠会让下方每一行都换号，egui 的
                            // `warn_if_rect_changes_id` 逐行描红框（调试构建默认开）。
                            //
                            // 分组让同一个元素能在树上出现几次（主位置一行、每个收录它的 GPSET
                            // 下各一行），所以 refno 之外还要带上挂在谁底下、经哪个 GPITEM。
                            let id = row_id(row);
                            let unresolved = unresolved_hint(row);
                            let tags = row_tags(row, unresolved.as_deref().unwrap_or_default());
                            let out = ui
                                .scope_builder(UiBuilder::new().scope_id(id), |ui| {
                                    if !classic {
                                        return row::show(
                                            ui,
                                            &tone,
                                            d,
                                            row::Row {
                                                issue: vm.display_issues.get(&row.refno).copied(),
                                                data: row,
                                                tags: &tags,
                                                selected: vm.selection.contains(row.refno),
                                                primary: primary == Some(row.refno),
                                                live,
                                            },
                                        );
                                    }
                                    widgets::tree_row_ui(
                                        ui,
                                        &tone,
                                        d,
                                        TreeRow {
                                            depth: row.depth as usize,
                                            icon: RowIcon::Glyph(super::noun_icon(&row.noun)),
                                            label: &row.name,
                                            meta,
                                            selected: vm.selection.contains(row.refno),
                                            primary: primary == Some(row.refno),
                                            expandable: row.expandable,
                                            // 没有实时渲染器时整列不出现，同右键菜单里那几项。
                                            eye: live.then(|| eye_of(row.visibility)),
                                            tone: Status::Neutral,
                                            tags: &tags,
                                        },
                                    )
                                })
                                .inner;
                            increment_drag_source(&out, row, d, classic);
                            // 无名元素默认只显示短名（`ZONE 4`）；整条 E3D 全名
                            // （`ZONE 4 of SITE 2`）挂在悬停上，不另占一列。有名字的两者相同，
                            // 不挂——`on_hover_text` 会让每一行都多一次布局。
                            // 成员行的悬停交代它从哪来：规则命中，还是经哪个 GPITEM 收录。
                            let reference = row.group.and_then(|link| {
                                if link.rule {
                                    Some(
                                        "分组规则命中：主位置在别处（右键「定位到原位置」）"
                                            .to_owned(),
                                    )
                                } else if link.secondary {
                                    let via = link
                                        .via
                                        .map(|via| format!("经 GPITEM {} ", via.to_e3d_id()))
                                        .unwrap_or_default();
                                    Some(format!(
                                        "分组引用：{via}收录，主位置在别处（右键「定位到原位置」）"
                                    ))
                                } else {
                                    None
                                }
                            });
                            if let Some(reference) = reference {
                                let text = if row.full_name != row.name {
                                    format!("{}\n{reference}", row.full_name)
                                } else {
                                    reference
                                };
                                out.response.clone().on_hover_text(text);
                            } else if row.full_name != row.name {
                                out.response.clone().on_hover_text(&row.full_name);
                            }
                            // 自动化只认真正的树行：AccessKit 角色负责排除命令历史、
                            // 属性面板和状态栏，标签里的 refno 则提供跨重命名稳定身份。
                            // 当前名称仍随数据刷新，便于同时断言 rename 的新旧语义。
                            if out.response.hovered() {
                                let status = if row.loading {
                                    "加载中"
                                } else if let Some(issue) = vm.display_issues.get(&row.refno) {
                                    issue.message()
                                } else if row.load_failed {
                                    "加载失败，请重新展开或显示"
                                } else if row.visibility_unknown {
                                    "未加载"
                                } else {
                                    match row.visibility {
                                        RowVisibility::Shown => "可见",
                                        RowVisibility::Hidden => "已隐藏",
                                        RowVisibility::Unloaded => "未加载",
                                        RowVisibility::Partial => "部分可见",
                                    }
                                };
                                let mut tip =
                                    format!("{} · {} · {status}", row.noun, row.refno.to_e3d_id());
                                if row.name == row.full_name {
                                    tip.push_str(&format!("\n{}", row.name));
                                }
                                for tag in &tags {
                                    tip.push_str(&format!("\n{}", tag.text));
                                }
                                if out.eye_rect.is_some_and(|rect| {
                                    out.response.hover_pos().is_some_and(|p| rect.contains(p))
                                }) {
                                    tip.push_str(if row.next_visible {
                                        "\n点击显示此项"
                                    } else {
                                        "\n点击隐藏此项"
                                    });
                                }
                                out.response.clone().on_hover_text(tip);
                            }
                            if row.noun.eq_ignore_ascii_case("SITE") {
                                let area = out.response.rect.intersect(ui.clip_rect());
                                crate::history::targets::mark(ui.ctx(), || format!("row-{}", crate::history::Id(row.refno.0)), area);
                                if vm.selection.primary() == Some(row.refno) {
                                    crate::history::targets::mark(ui.ctx(), || format!("selected-{}", crate::history::Id(row.refno.0)), area);
                                }
                                if let Some(eye) = out.eye_rect {
                                    crate::history::targets::mark(ui.ctx(), || format!("eye-{}", crate::history::Id(row.refno.0)), eye.intersect(ui.clip_rect()));
                                }
                            }
                            let accessible_label =
                                tree_item_accessible_label(row.refno, row.name.as_str());
                            ui.ctx().accesskit_node_builder(out.response.id, |node| {
                                node.set_role(egui::accesskit::Role::TreeItem);
                                node.set_label(accessible_label);
                                node.set_selected(vm.selection.contains(row.refno));
                                if let Some(expanded) = row.expandable {
                                    node.set_expanded(expanded);
                                }
                            });
                            // 点箭头只折叠 / 展开；点眼睛只切可见性；点行其他区域选中；
                            // 双击整行也展开。`clicked` / `double_clicked` 都只认主键，
                            // 右键落不进这几支——右键在下面单独处理。
                            let hit = |r: Option<egui::Rect>| {
                                r.is_some_and(|r| {
                                    out.response
                                        .interact_pointer_pos()
                                        .is_some_and(|p| r.contains(p))
                                })
                            };
                            if out.response.clicked() || out.response.secondary_clicked() {
                                ui.data_mut(|data| data.insert_temp(selection_keys_id(), true));
                            }
                            let on_caret = hit(out.caret_rect);
                            if hit(out.eye_rect) {
                                // 眼睛这一格只切可见性：不选中也不展开，双击不例外
                                // （连点两下就是切两次，开关本来就该这样）。
                                // 只作用于这一行——整批走右键菜单与视口的 S / H。
                                if out.response.clicked() {
                                    // 方向由宿主算好挂在行上：图标跟的是实际渲染
                                    // 结果，指令还在路上时它不动，这里不能拿它反推。
                                    cmds.push(Cmd::Model(ModelAction::SetVisible {
                                        refnos: vec![row.refno],
                                        visible: row.next_visible,
                                    }));
                                }
                            } else if out.response.double_clicked()
                                && row.expandable.is_some()
                                && (vm.tree_filter.trim().is_empty()
                                    && vm.tree_scope == TreeScope::All)
                                && !on_caret
                            {
                                cmds.push(Cmd::ToggleExpand(row.refno));
                            } else if out.response.clicked() {
                                if on_caret
                                    && !out.response.double_clicked()
                                    && (vm.tree_filter.trim().is_empty()
                                        && vm.tree_scope == TreeScope::All)
                                {
                                    cmds.push(Cmd::ToggleExpand(row.refno));
                                } else if !on_caret && !out.response.double_clicked() {
                                    let mods = ui.input(|i| i.modifiers);
                                    cmds.push(click_selection(
                                        &vm.selection,
                                        rows,
                                        row.refno,
                                        mods,
                                    ));
                                }
                            }
                            // 右键落在选择集**外**才重设选中；落在集内保持整批，
                            // 否则「选中三个再右键其中一个」会把批量选择打散，
                            // 菜单上那句「隐藏所选 3 项」也就无从谈起。
                            if out.response.secondary_clicked() && !vm.selection.contains(row.refno)
                            {
                                cmds.push(Cmd::SelectElement(row.refno));
                            }
                            out.response.context_menu(|ui| {
                                row_menu(
                                    ui,
                                    t,
                                    d,
                                    row,
                                    vm.tree_filter.trim().is_empty()
                                        && vm.tree_scope == TreeScope::All,
                                    vm,
                                    &vm.selection,
                                    &vm.rooms,
                                    &vm.room_refnos,
                                    &vm.dimensions,
                                    live,
                                    vm.regen_busy,
                                    cmds,
                                )
                            });
                        }
                    });
                    if let Some(state) = filter {
                        state.offset = visible.state.clamped_offset().y;
                    }
                });
        }
    }
}

/// 树行的 egui id：refno 之外带上父行与经由的 GPITEM，不能混进行序（见 `show` 里的说明）。
fn row_id(row: &TreeRowVm) -> Id {
    Id::unique((
        "wb-tree-row",
        row.path_id,
        row.parent,
        row.refno,
        row.group.and_then(|link| link.via),
    ))
}

fn tree_item_accessible_label(refno: aios_core::RefU64, name: &str) -> String {
    // E3D 形式自带等号，前缀里就不再补一个，否则读屏念出来是「refno 等于 等于」。
    format!("refno {}; name={name}", refno.to_e3d_id())
}

/// Vm 的四态可见性翻成组件层的画法。两个枚举是同一件事在两层的说法——
/// 组件层不认识 `vm`，见 `widgets::Eye`。
fn eye_of(vis: RowVisibility) -> Eye {
    match vis {
        RowVisibility::Unloaded => Eye::Unloaded,
        RowVisibility::Shown => Eye::Shown,
        RowVisibility::Hidden => Eye::Hidden,
        RowVisibility::Partial => Eye::Partial,
    }
}

/// 一次左键点击落到什么选择集上。
///
/// 修饰键在绘制层判、结果整体交出：Shift 区间要按**可见行序**取，那个序只有这里
/// 手上的 `rows` 才有；宿主拿到一个 refno 是复原不出用户跨过了哪几行的。
///
/// Ctrl+Shift（在已有选择上追加一段）不做，落到 Shift 一支：多一档语义就得多一个
/// 锚，而这一档在模型树上少见到不值得为它养第二个锚。
fn click_selection(
    current: &Selection,
    rows: &[TreeRowVm],
    refno: aios_core::RefU64,
    mods: egui::Modifiers,
) -> Cmd {
    let mut next = current.clone();
    if mods.shift {
        let order: Vec<_> = rows.iter().map(|r| r.refno).collect();
        next.range(&order, refno);
    } else if mods.command {
        next.toggle(refno);
    } else {
        next = Selection::single(refno);
    }
    Cmd::SetSelection(next)
}

/// 行的右键菜单。
///
/// 作用对象在这里就地算死，不回头读 `vm.selection`：右键落在选择集外时，重设选中的
/// `Cmd` 要下一帧才被宿主处理，而菜单这一帧就画出来了——读 Vm 会让首帧的菜单作用到
/// 上一批元素上。
///
/// 「隐藏全部」是全局动作，只在工具栏出现：每个节点的菜单里重复一遍，看着像
/// 「隐藏这一支的全部」，其实不是。
#[allow(clippy::too_many_arguments)]
fn row_menu(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row: &TreeRowVm,
    allow_expand: bool,
    vm: &WorkbenchVm,
    selection: &Selection,
    rooms: &RoomVm,
    room_refnos: &std::collections::HashSet<aios_core::RefU64>,
    dimensions: &DimensionsVm,
    live: bool,
    regen_busy: bool,
    cmds: &mut Vec<Cmd>,
) {
    // 右键落在集内 = 对整批操作；落在集外 = 只对这一行。
    let targets: Vec<_> = if selection.contains(row.refno) {
        selection.to_vec()
    } else {
        vec![row.refno]
    };

    let mut grouped = false;
    if allow_expand && let Some(open) = row.expandable {
        let (icon, label) = if open {
            (ph::CARET_DOWN, "折叠")
        } else {
            (ph::CARET_RIGHT, "展开")
        };
        if ui.button(format!("{icon}  {label}")).clicked() {
            cmds.push(Cmd::ToggleExpand(row.refno));
            ui.close();
        }
        grouped = true;
    }
    // 引用行的主位置在别处：回去走与命令行定位同一条路（选中、展开祖先、滚进视野）。
    if row.group.is_some_and(|link| link.secondary) {
        if ui
            .button(format!("{}  定位到原位置", ph::CROSSHAIR))
            .clicked()
        {
            cmds.push(Cmd::RevealTree(row.refno));
            ui.close();
        }
        grouped = true;
    }
    element_menu(
        ui,
        vm,
        t,
        d,
        row.refno,
        Some(&row.noun),
        room_refnos,
        row.next_visible,
        &targets,
        rooms,
        ElementDimensions {
            branch: row.dimension_branch,
            layer: dimensions,
        },
        live,
        regen_busy,
        cmds,
        grouped,
    );
}

/// 右键落点是不是房间节点。
///
/// 两条都要满足：类型是 `FRMW`，且这个 refno 登记在册（`room_refnos` 里有它）。
/// 只看类型名会把结构框架（`/MDS/FT03H/3-FRMW1` 这类，全库七千多行里的绝大多数）
/// 也当成房间——点上去什么也取不回来。登记表是唯一权威判据：只有 `room_panel_relate`
/// 里有的才是房间。表在宿主手上取一次，这里纯内存判定，右键菜单不必等往返。
pub(super) fn is_room_node(
    noun: Option<&str>,
    refno: aios_core::RefU64,
    room_refnos: &std::collections::HashSet<aios_core::RefU64>,
) -> bool {
    noun.is_some_and(|noun| noun.eq_ignore_ascii_case("FRMW")) && room_refnos.contains(&refno)
}

/// 房间那一项出哪一态。抽出来是为了让测试不必起 egui。
///
/// 与眼睛同一个口径：吃的是「点下去会让它出来吗」（`next_click_visible`），不是
/// 「三维此刻画成什么样」。差一层在途方向——点了「隐藏」到回执落地前，眼睛已经
/// 翻成「让它出来」，菜单得跟着翻，否则再右键还是「隐藏」，与图标打架。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoomItem {
    Show,
    Hide,
}

fn room_menu_action(next_visible: bool) -> RoomItem {
    if next_visible {
        RoomItem::Show
    } else {
        RoomItem::Hide
    }
}

/// 右键落点与尺寸标注层的关系，菜单据此决定「查看尺寸标注」出不出、出成哪一句。
///
/// `branch` 是落点能挂尺寸标注的 BRAN——落点自己是 BRAN 就是它，是成员就是所在 BRAN，
/// 不是管道元素就 None（计划 B2 / D3：其余元素不出现该项）。归属那一步由宿主对着已
/// 加载的树算好挂在 `TreeRowVm` / `WorkbenchVm` 上，两个入口各取各的，这里不回头找。
#[derive(Clone, Copy)]
pub(super) struct ElementDimensions<'a> {
    pub branch: Option<aios_core::RefU64>,
    pub layer: &'a DimensionsVm,
}

/// 模型动作 → 命令。菜单、视口工具栏与快捷键共用的唯一映射。
///
/// 「定位」走 [`Cmd::FocusTreeScope`]：由服务端按子树范围算包围盒，任意层级
/// （SITE / ZONE / 单元 / BRAN / 元件）都成立。直接发 [`ModelAction::Focus`]
/// 只认**已加载**记录的包围盒，容器层级取不到就静默不动——两个入口的语义必须
/// 一致，所以这里只留一条路。
pub(super) fn model_cmd(action: ModelAction) -> Cmd {
    match action {
        ModelAction::Focus(target) => Cmd::FocusTreeScope(target),
        action => Cmd::Model(action),
    }
}

/// 分组节点（GPWL / GPSET）：自己没有几何，成员的主位置在别处。「重新生成 / 清理」对它
/// 不成立——服务端对分组的强制重生成与清理回 422 `group_scope`（分组计划 D6），菜单里
/// 干脆不摆这两项；成员要重算就在它的主位置上右键。菜单只看被右键的那一行，多选里的
/// 其余行由宿主开框前用同一个判定挑掉。
pub fn is_group_node(noun: Option<&str>) -> bool {
    let noun = noun.unwrap_or_default();
    noun.eq_ignore_ascii_case("GPWL") || noun.eq_ignore_ascii_case("GPSET")
}

/// 分组父行上的坏槽提示：服务端解析视图里解析不到的成员条数（`unresolved`），没有就不出声。
pub fn unresolved_hint(row: &TreeRowVm) -> Option<String> {
    (row.unresolved > 0).then(|| format!("{} 个成员不可解析", row.unresolved))
}

/// 一行的角标。
///
/// `unresolved` 的文本由调用方持有（[`unresolved_hint`] 返回 `String`），这里只借它的
/// `&str`：在函数内部临时造一个 `String` 再返回 `RowTag`，返回值会借到已经析构的局部量。
///
/// 规则成员（`rule`）与 GPITEM 引用成员（`secondary`）是两件事：前者由分组规则命中、
/// 没有经由的 GPITEM；后者是 GPITEM 显式收录。两者都挂角标，但文案与图标不同。
pub fn row_tags<'a>(row: &TreeRowVm, unresolved: &'a str) -> Vec<RowTag<'a>> {
    let mut tags = Vec::new();
    if let Some(link) = row.group {
        if link.rule {
            tags.push(RowTag {
                icon: Some(ph::FUNNEL),
                text: "规则",
                tone: Status::Info,
            });
        } else if link.secondary {
            tags.push(RowTag {
                icon: Some(ph::LINK_SIMPLE),
                text: "引用",
                tone: Status::Info,
            });
        }
    }
    if !unresolved.is_empty() {
        tags.push(RowTag {
            icon: Some(ph::WARNING),
            text: unresolved,
            tone: Status::Warn,
        });
    }
    if row.group_view_unsupported {
        tags.push(RowTag {
            icon: Some(ph::INFO),
            text: "后端未支持分组解析",
            tone: Status::Info,
        });
    }
    tags
}

/// 元素菜单的公共部分：模型动作 + 房间归属 + 尺寸标注 + 复制 REFNO。模型树的行
/// 菜单与三维视口的右键菜单是同一件事的两个入口，内容必须一致，所以收在一处。
///
/// `refno` 是右键落点那一个元素（定位与房间归属对它），`targets` 是批量动作的
/// 作用集（显示 / 隐藏 / 复制对它们）。`noun` 与 `room_refnos` 一起判「落点是房间」：
/// 房间节点自己就是一间房，多一项「查看 / 隐藏房间内模型」；`next_visible` 决定出哪一态。
#[allow(clippy::too_many_arguments)]
pub(super) fn element_menu(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    t: &Tokens,
    d: Density,
    refno: aios_core::RefU64,
    noun: Option<&str>,
    room_refnos: &std::collections::HashSet<aios_core::RefU64>,
    next_visible: bool,
    targets: &[aios_core::RefU64],
    rooms: &RoomVm,
    dimensions: ElementDimensions<'_>,
    live: bool,
    regen_busy: bool,
    cmds: &mut Vec<Cmd>,
    mut grouped: bool,
) {
    // 「1 项」是废话，只有真成批时才报数。
    let count = (targets.len() > 1).then(|| format!(" {} 项", targets.len()));
    let suffix = count.as_deref().unwrap_or_default();

    if live {
        if grouped {
            ui.separator();
        }
        ui.weak(if targets.len() > 1 {
            format!("已选 {} 项 · 定位 {}", targets.len(), refno.to_e3d_id())
        } else {
            format!("当前对象 · {}", refno.to_e3d_id())
        });
        use super::ribbon::Tool;
        let selection = Selection::from_ordered(targets);
        for tool in [Tool::Show, Tool::Hide, Tool::Focus, Tool::Isolate] {
            let label = if tool == Tool::Focus && targets.len() > 1 {
                "定位当前对象".into()
            } else if selection.len() != vm.selection.len() {
                tool.label(vm).1.to_owned()
            } else {
                tool.display_name(vm)
            };
            let command = tool.for_target(vm, Some(refno), &selection);
            let mut button = egui::Button::new(format!("{}  {label}", tool.label(vm).0));
            if let Some(action) = tool.binding()
                && vm.selection.iter().eq(selection.iter())
                && (tool != Tool::Focus || vm.selection.primary() == Some(refno))
            {
                button = button.shortcut_text(vm.shortcuts.label(action));
            }
            let response = ui.add_enabled(command.is_ok(), button);
            match command {
                Ok(cmd) if response.clicked() => {
                    cmds.push(cmd);
                    ui.close();
                }
                Err(reason) => {
                    response.on_disabled_hover_text(reason);
                }
                _ => {}
            }
        }
        grouped = true;
    }
    // 房间节点自己就是一间房：这一行没有「归属」，它本身就是归属的落点。
    // 摆在这里而不是塞进「查看所属房间」子菜单——子菜单答的是「这个构件在哪」，
    // 对房间节点只会说「无房间归属」，而它要的是「这间房装了些什么」。
    //
    // 一项两态，与「查看尺寸标注」同一条理由：显示着就只剩「隐藏」可做，没显示
    // 就只剩「查看」——两项并排总有一项是废的。
    if is_room_node(noun, refno, room_refnos) {
        if grouped {
            ui.separator();
        }
        // 与眼睛同一个口径：吃「下一次该往哪」，含在途方向（宿主用
        // `next_click_visible` 把待执行方向与当前态合成这一个布尔）。
        let (label, hint, cmd) = match room_menu_action(next_visible) {
            RoomItem::Hide => (
                "隐藏房间内模型",
                "把这间房的墙面板藏起来；几何留在场景里，再点一次就回来",
                Cmd::HideRoomModel(refno),
            ),
            RoomItem::Show => (
                "查看房间内模型",
                "把这间房自己的墙面板几何取回来显示，再取景到它",
                Cmd::ShowRoomModel(refno),
            ),
        };
        if ui
            .add_enabled(live, egui::Button::new(format!("{}  {label}", ph::CUBE)))
            .on_hover_text(hint)
            .on_disabled_hover_text("没有三维渲染器，取回来也没有地方显示")
            .clicked()
        {
            cmds.push(cmd);
            ui.close();
        }
        grouped = true;
    }
    // 房间归属是数据查询，不吃 live 门禁——独立壳里照样能看（计划目标 7）；
    // 点击后的隔离 / 取景由宿主按 live 自行降级。
    if grouped {
        ui.separator();
    }
    if refno.is_valid() && noun.is_some_and(|n| !n.trim().is_empty())
        && ui
            .button(format!("{}  查看增量变化", ph::GIT_COMMIT))
            .on_hover_text(format!(
                "按保存时间查询节点 {} 及全部后代的变化",
                refno.to_e3d_id()
            ))
            .clicked()
    {
        cmds.push(Cmd::ViewNodeChanges(refno));
        ui.close();
    }
    if refno.is_valid() {
        let history = ui
            .add_enabled(
                vm.access_point.read_face == crate::settings::ReadFaceKind::Service,
                egui::Button::new(format!("{}  查看历史版本", ph::CLOCK)),
            )
            .on_hover_text("打开此节点及其子节点的全部历史记录")
            .on_disabled_hover_text("请在设置中切换到服务供数");
        crate::history::targets::mark(ui.ctx(),||"tree-history".into(),history.rect);
        if history.clicked() {
            cmds.push(Cmd::OpenHistory(refno, true));
            ui.close();
        }
        let versions=ui.menu_button(format!("{}  版本管理", ph::CLOCK), |ui| {
            crate::history::version_menu(ui, vm, Some(refno), cmds);
        });
        crate::history::targets::mark(ui.ctx(),||"tree-versions".into(),versions.response.rect);
    }
    room_menu_section(ui, t, d, refno, rooms, live, cmds);
    // 尺寸标注（计划 B2）：与房间归属同组——都是「看这个元素的一份数据」。只对管道
    // 元素出现（`branch` 有值），其余元素连灰项都不摆：一个永远点不了的项只会让人
    // 去猜为什么。吃 `live` 门禁：线画在三维视口里，没有渲染器就没有地方显示它。
    if live && let Some(branch) = dimensions.branch {
        dimension_menu_item(ui, refno, branch, dimensions.layer, cmds);
    }
    // 自成一组。上面那几项改的是「我看不看得见」，这两项改的是模型库里的产物
    // ——删掉的几何只能重新算回来。挤进同一组里，手滑的代价差得太远。
    //
    // 吃 `live` 门禁：跑完要把结果显示出来（重新生成）/ 卸掉（清理），没有渲染器的壳里
    // 点了只能改库、看不见结果，而现有约定是「不接线就不显示」，不摆灰色占位。
    //
    // 「清理模型」紧挨「重新生成模型」正下方（2026-10-10 清理模型计划 D1）：只删产物、不重算，
    // 给「算错了要清掉再看」「只想清掉不想立刻重算」这类特殊情况用。两项共用一个忙碌位：
    // 都改模型库，服务端对重叠的根本来就回 409，没必要让人先点出一个 409 来。
    //
    // 分组节点（GPWL / GPSET）不摆这两项（分组计划 D6），见 [`is_group_node`]。
    if live && !is_group_node(noun) {
        ui.separator();
        ui.label(
            egui::RichText::new(format!("模型维护  ·  {} 项", targets.len()))
                .font(Font::meta_strong(d))
                .color(t.text_muted),
        );
        let busy_hint = "已经有一趟重新生成 / 清理在跑了";
        let label = format!("{}  重新生成模型{suffix}", ph::ARROWS_CLOCKWISE);
        if ui
            .add_enabled(!regen_busy, egui::Button::new(label))
            .on_disabled_hover_text(busy_hint)
            .clicked()
        {
            cmds.push(Cmd::RegenerateModels {
                targets: targets.to_vec(),
            });
            ui.close();
        }
        let label = format!("{}  清理模型{suffix}", ph::BROOM);
        if ui
            .add_enabled(!regen_busy, egui::Button::new(label))
            .on_disabled_hover_text(busy_hint)
            .on_hover_text("仅删除所选范围的模型产物，保留源数据。需要时可重新生成")
            .clicked()
        {
            cmds.push(Cmd::CleanupModels {
                targets: targets.to_vec(),
            });
            ui.close();
        }
    }
    ui.separator();
    if ui
        .button(format!("{}  复制 REFNO{suffix}", ph::COPY_SIMPLE))
        .clicked()
    {
        // 一行一个，方便直接贴进命令行的 `=<参考号>`；`RefU64` 的 FromStr
        // 认 `_` 也认 `/`，还会剃掉前导 `=`，所以贴回来一定认得。
        let text = targets
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        ui.ctx().copy_text(text);
        ui.close();
    }
}

/// 「查看尺寸标注」/「隐藏尺寸标注」那一项（计划 B2）。
///
/// 一项两态而不是两项：同时只挂一条 BRAN，落点这条正显示着（在途也算）就只剩
/// 「隐藏」可做，没显示就只剩「查看」——两项并排总有一项是废的。失败态算没显示：
/// 再点一次就是重试（`DimensionsVm::shows`）。落点是成员时在悬停里说清作用的是
/// 整条 BRAN，免得人以为只会标这一个弯头。
fn dimension_menu_item(
    ui: &mut Ui,
    refno: aios_core::RefU64,
    branch: aios_core::RefU64,
    layer: &DimensionsVm,
    cmds: &mut Vec<Cmd>,
) {
    let (label, cmd) = dimension_menu_action(branch, layer);
    let resp = ui.button(format!("{}  {label}", ph::RULER));
    if resp.clicked() {
        cmds.push(cmd);
        ui.close();
    }
    if branch != refno {
        resp.on_hover_text(format!("作用于所在的整条 BRAN（{branch}）"));
    }
}

/// 落点这条 BRAN 在菜单上该出哪一句、点了发什么。抽出来是为了让测试不必起 egui。
fn dimension_menu_action(branch: aios_core::RefU64, layer: &DimensionsVm) -> (&'static str, Cmd) {
    if layer.shows(branch) {
        ("隐藏尺寸标注", Cmd::ClearPipeDimensions)
    } else {
        ("查看尺寸标注", Cmd::ShowPipeDimensions(branch))
    }
}

/// 「查看所属房间 ▸」子菜单（S13 稿）。
///
/// 归属数据随选中预取（计划决定 5），这里只读现成的 `vm.rooms`；数据还没
/// 追上这一行时（右键刚把选中切过来、或右键落在多选集里非主选中的行上）
/// 老老实实说「查询中…」，不拿别的元素的归属顶数。
fn room_menu_section(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    refno: aios_core::RefU64,
    rooms: &RoomVm,
    live: bool,
    cmds: &mut Vec<Cmd>,
) {
    ui.menu_button(format!("{}  查看所属房间", ph::DOOR_OPEN), |ui| {
        ui.set_min_width(d.px(220.0));
        room_menu_items(ui, t, d, refno, rooms, live, cmds);
        ui.separator();
        // 浏览器看的是全部房间，不依赖这个元素的归属，所以哪个分支里都有它。
        if ui
            .button(format!("{}  打开房间浏览器…", ph::LAYOUT))
            .clicked()
        {
            cmds.push(Cmd::OpenRoomBrowser);
            ui.close();
        }
    });
}

/// 子菜单里随元素归属而变的那部分（房间行 + 显示房间模型 + 页签入口 / 三种占位态）。
fn room_menu_items(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    refno: aios_core::RefU64,
    rooms: &RoomVm,
    live: bool,
    cmds: &mut Vec<Cmd>,
) {
    // `conclusive` 为假：还没算完时已经读到的几行（spec 045 FR-110），照列但不标主归属。
    let (relations, conclusive) = match rooms {
        RoomVm::Ready(data) | RoomVm::Loading(Some(data)) if data.refno == refno => {
            (data.relations.as_slice(), true)
        }
        // 还没有结论、此刻查不了都不是「无房间归属」：说清楚，点它重问一次。只在问的那一行上说。
        RoomVm::Pending {
            refno: pending,
            reason,
            partial,
        } if *pending == refno => {
            let label = if partial.is_empty() {
                "房间归属还没有结论，点此重试"
            } else {
                "房间归属还没有结论，下面可能不全或已过时，点此重试"
            };
            if ui
                .button(format!("{}  {label}", ph::HOURGLASS))
                .on_hover_text(reason)
                .clicked()
            {
                cmds.push(Cmd::RetryRooms(refno));
                ui.close();
            }
            if partial.is_empty() {
                return;
            }
            (partial.as_slice(), false)
        }
        RoomVm::Unavailable {
            refno: unavailable,
            reason,
        } if *unavailable == refno => {
            if ui
                .button(format!("{}  此刻查不了房间归属，点此重试", ph::INFO))
                .on_hover_text(reason)
                .clicked()
            {
                cmds.push(Cmd::RetryRooms(refno));
                ui.close();
            }
            return;
        }
        RoomVm::Failed(_) => {
            ui.add_enabled(false, egui::Button::new("归属查询失败，详见日志"));
            return;
        }
        _ => {
            ui.add_enabled(false, egui::Button::new("查询中…"));
            return;
        }
    };
    if relations.is_empty() {
        // 没有房间归属是常态，不是错误；按钮照旧禁用，只说事实。
        ui.add_enabled(false, egui::Button::new("无房间归属"));
        return;
    }
    for (i, rel) in relations.iter().enumerate() {
        let mut job = LayoutJob::default();
        job.append(
            &rel.room_num,
            0.0,
            TextFormat {
                font_id: Font::strong(d),
                color: t.text_primary,
                ..Default::default()
            },
        );
        // 首条即最强（数据层已按 ADR-010 §5 排好），只有它标「主归属」。
        if i == 0 && conclusive {
            job.append(
                "  主归属",
                0.0,
                TextFormat {
                    font_id: Font::meta(d),
                    color: t.success,
                    ..Default::default()
                },
            );
        }
        if rel.via_member {
            job.append(
                "  来自成员",
                0.0,
                TextFormat {
                    font_id: Font::meta(d),
                    color: t.text_muted,
                    ..Default::default()
                },
            );
        }
        job.append(
            &format!(
                "\n{} · 顶点 {} · 距中心 {}",
                rel.room_code.as_deref().unwrap_or(super::room::MISSING),
                super::room::format_inside(rel.inside_count),
                rel.center_dist
                    .map_or_else(|| super::room::MISSING.to_owned(), super::room::format_dist),
            ),
            0.0,
            TextFormat {
                font_id: Font::mono_micro(d),
                color: t.text_muted,
                ..Default::default()
            },
        );
        let room = rel.room;
        let resp = ui.add_enabled(room.is_some(), egui::Button::new(job));
        if resp.clicked()
            && let Some(room) = room
        {
            cmds.push(Cmd::FocusRoom(room));
            cmds.push(Cmd::ShowRooms(refno));
            ui.close();
        }
        resp.on_disabled_hover_text("房间不明（面板不在册或共用墙），无法聚焦");
    }
    ui.separator();
    // 只给主归属那一间：右键菜单答的是「这个构件在哪」，一键直达最强那间房就够了。
    // 跨房构件要看第二间，去「房间」页签点中它再按同名芯片——那里本来就摆着
    // 全部归属，不必把这份列表在菜单里再展开一遍。还没有结论时主归属说不准，不给。
    if live
        && conclusive
        && let Some(primary) = relations.first()
    {
        let resp = ui.add_enabled(
            primary.room.is_some(),
            egui::Button::new(format!(
                "{}  显示房间模型（{}）",
                ph::CUBE,
                primary.room_num
            )),
        );
        if resp.clicked()
            && let Some(room) = primary.room
        {
            cmds.push(Cmd::ShowRoomModel(room));
            ui.close();
        }
        resp.on_disabled_hover_text("房间不明（面板不在册或共用墙），取不到房间模型");
    }
    if ui
        .button(format!("{}  在「房间」页签中查看", ph::SIDEBAR_SIMPLE))
        .clicked()
    {
        cmds.push(Cmd::ShowRooms(refno));
        ui.close();
    }
}

/// 命令行定位过来时，把目标行摆到视野正中所需的滚动偏移。
///
/// 一律居中，不做「已经看得见就不动」：`show_rows` 只创建视野内的行，目标行多半
/// 还不存在，`scroll_to_rect` 无从谈起；要判断在不在视野里就得先把上一帧的滚动
/// 位置捞出来，两帧一来一回的复杂度换一次「不跳」不值。定位本来就是「带我过去」，
/// 每次都停在正中反而好预期。
fn reveal_offset(
    ui: &Ui,
    row_h: f32,
    rows: &[TreeRowVm],
    reveal: Option<aios_core::RefU64>,
) -> Option<f32> {
    let refno = reveal?;
    let idx = rows
        .iter()
        .position(|r| r.refno == refno && r.group.is_none())?;
    let view_h = ui.available_height();
    let max = (rows.len() as f32 * row_h - view_h).max(0.0);
    Some((idx as f32 * row_h + row_h / 2.0 - view_h / 2.0).clamp(0.0, max))
}

/// 树区的四态提示（连接中 / 空库 / 失败）。返回值是错误态那枚「重试」是否被点。
///
/// 树没有「未初始化」态：应用一启动就发连接请求，`TreeVm` 的默认值直接是
/// `Loading`，没有中间那一帧。造一个永远不出现的态就是摆假状态。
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

#[cfg(test)]
mod tests {
    use super::{
        RoomItem, dimension_menu_action, is_group_node, is_room_node, room_menu_action,
        room_menu_items, row_id, row_tags, tree_item_accessible_label, unresolved_hint,
    };
    use crate::Cmd;
    use crate::style::tokens::Density;
    use crate::vm::{
        DimensionsDataVm, DimensionsVm, RoomRelationVm, RoomVm, RoomsDataVm, RowVisibility,
        TreeGroupLink, TreeRowVm,
    };
    use aios_core::RefU64;

    #[test]
    fn entity_nodes_offer_increment_changes_and_history_without_3d() {
        let t = crate::style::theme_tokens::current();
        let menu = |id: RefU64, noun: &str| {
            super::super::painted_text(|ui| {
                super::element_menu(
                    ui,
                    &Default::default(),
                    &t,
                    Density::Standard,
                    id,
                    Some(noun),
                    &Default::default(),
                    true,
                    &[RefU64::from_two_nums(24384,1), id],
                    &RoomVm::Uninit,
                    super::ElementDimensions {
                        branch: None,
                        layer: &DimensionsVm::default(),
                    },
                    false,
                    false,
                    &mut vec![],
                    false,
                );
            })
        };
        let id = RefU64::from_two_nums(24384, 101);
        for noun in ["SITE", "ZONE", "VALV"] {
            let actions = menu(id, noun);
            assert!(actions.contains("查看增量变化"));
            assert!(actions.contains("查看历史版本"));
            assert!(actions.contains("版本管理"));
        }
        assert!(!menu(RefU64(0), "SITE").contains("查看增量变化"));
        assert!(!menu(RefU64(0), "SITE").contains("查看历史版本"));
        assert!(!menu(id, "").contains("查看增量变化"));
    }

    /// 右键子菜单对「还没算完但已读到几行」照列这些房间（spec 045 FR-110）：顶上那枚「重试」说明
    /// 可能不全，行上不标主归属，也不给「显示房间模型」——那一项只给主归属那间。
    #[test]
    fn the_room_menu_lists_a_partial_answer_without_a_primary() {
        let refno = RefU64(7);
        let row = RoomRelationVm {
            room: Some(RefU64(1)),
            room_num: "R512".into(),
            room_code: None,
            panel: Some(RefU64(2)), holder:None, assignment_status:None,
            inside_count: Some(8),
            center_dist: None,
            via_member: false,
        };
        let t = crate::style::theme_tokens::current();
        let menu = |rooms: &RoomVm| {
            super::super::painted_text(|ui| {
                room_menu_items(
                    ui,
                    &t,
                    Density::Standard,
                    refno,
                    rooms,
                    true,
                    &mut Vec::new(),
                )
            })
        };

        let partial = menu(&RoomVm::Pending {
            refno,
            reason: "房间归属还没算完".into(),
            partial: vec![row.clone()],
        });
        assert!(partial.contains("下面可能不全或已过时"), "{partial}");
        assert!(partial.contains("R512"), "{partial}");
        assert!(!partial.contains("主归属"), "{partial}");
        assert!(!partial.contains("显示房间模型"), "{partial}");

        let settled = menu(&RoomVm::Ready(RoomsDataVm {
            refno,
            relations: vec![row],
        }));
        assert!(settled.contains("主归属"), "{settled}");
        assert!(settled.contains("显示房间模型"), "{settled}");
        assert!(!settled.contains("可能不全"), "{settled}");
    }

    /// 房间节点要两条都满足：类型是 `FRMW`，且登记在册。
    ///
    /// 只看类型名会把结构框架也当成房间——全库 `FRMW` 七千多行里绝大多数是
    /// `/MDS/FT03H/3-FRMW1` 那种结构框架，点「查看房间内模型」什么也取不回来。
    #[test]
    fn a_room_node_needs_both_the_frmw_type_and_a_registration() {
        use std::collections::HashSet;
        let parse = |s: &str| s.parse::<RefU64>().expect("refno");
        let room = parse("24381_1008");
        let frame = parse("15516_101");
        let mut rooms = HashSet::new();
        rooms.insert(room);

        assert!(is_room_node(Some("FRMW"), room, &rooms), "在册的房间");
        // E3D 的类型名大小写来自 attlib，不保证全大写。
        assert!(is_room_node(Some("frmw"), room, &rooms), "大小写不敏感");
        assert!(
            !is_room_node(Some("FRMW"), frame, &rooms),
            "结构框架也是 FRMW，但不在册"
        );
        assert!(
            !is_room_node(Some("BRAN"), room, &rooms),
            "类型不对就不是房间"
        );
        // 不在已加载的树里就不知道它是什么：宁可不摆，也不摆错。
        assert!(!is_room_node(None, room, &rooms));
        // 登记表还没取回来：一律不摆。
        assert!(!is_room_node(Some("FRMW"), room, &HashSet::new()));
    }

    /// 登记集合里装的必须是房间（`room_panel_relate` 的 `in`），不是面板（`out`）。
    ///
    /// 边表方向是 `in` = 房间 `FRMW`、`out` = 墙面板 `PANE`。早先把 `(out, in)` 元组
    /// 直接收成 map，键落在面板上，于是拿房间 refno 去查恒不命中——菜单永远不出现。
    /// 这条用真实一行边（`pe:24381_1008` 是房间、`pe:24381_1010` 是它的面板）钉住方向。
    #[test]
    fn the_registration_set_holds_rooms_not_panels() {
        use std::collections::HashSet;
        let parse = |s: &str| s.parse::<RefU64>().expect("refno");
        let room = parse("24381_1008");
        let panel = parse("24381_1010");
        let rows = vec![(panel, room)];

        let rooms: HashSet<RefU64> = rows.into_iter().map(|(_, room)| room).collect();
        assert!(rooms.contains(&room), "房间那一头要在集合里");
        assert!(!rooms.contains(&panel), "面板那一头不能进集合");
        assert!(is_room_node(Some("FRMW"), room, &rooms));
        // 面板是 PANE，类型这一关就过不去；即便类型对，也不该在册。
        assert!(!is_room_node(Some("PANE"), panel, &rooms));
    }

    /// 房间那一项是一项两态，与「查看尺寸标注」同一条理由：显示着就只剩「隐藏」
    /// 可做，没显示就只剩「查看」——两项并排总有一项是废的。
    ///
    /// 判据是「下一次点眼睛会让它出来吗」，不是当前四态：在途方向要算进去，
    /// 否则点了「隐藏」到回执落地前菜单还停在「隐藏」，与已经翻面的图标打架。
    #[test]
    fn the_room_item_flips_between_show_and_hide() {
        assert_eq!(room_menu_action(true), RoomItem::Show);
        assert_eq!(room_menu_action(false), RoomItem::Hide);
    }

    /// 一项两态：落点这条 BRAN 正显示着（在途也算）→「隐藏」；没显示、或显示着的是
    /// 别的 BRAN →「查看」并带上落点那条。失败态是「查看」= 重试，不是「隐藏」。
    #[test]
    fn the_dimension_item_flips_between_show_and_hide_per_branch() {
        let bran = RefU64(7);
        let other = RefU64(8);
        assert_eq!(
            dimension_menu_action(bran, &DimensionsVm::Off),
            ("查看尺寸标注", Cmd::ShowPipeDimensions(bran))
        );
        assert_eq!(
            dimension_menu_action(bran, &DimensionsVm::Loading(bran)),
            ("隐藏尺寸标注", Cmd::ClearPipeDimensions)
        );
        let ready = DimensionsVm::Ready(DimensionsDataVm {
            refno: bran,
            ..Default::default()
        });
        assert_eq!(
            dimension_menu_action(bran, &ready),
            ("隐藏尺寸标注", Cmd::ClearPipeDimensions)
        );
        // 挂着的是另一条：对这条只能「查看」，点了就是换过去。
        assert_eq!(
            dimension_menu_action(other, &ready),
            ("查看尺寸标注", Cmd::ShowPipeDimensions(other))
        );
        let failed = DimensionsVm::Failed {
            refno: bran,
            message: "服务够不着".into(),
        };
        assert_eq!(
            dimension_menu_action(bran, &failed),
            ("查看尺寸标注", Cmd::ShowPipeDimensions(bran))
        );
    }

    /// 「查看尺寸标注」只对管道元素出现，且吃 live 门禁（线画在视口里）；不是管道
    /// 元素时连灰项都不摆。钉源码：这一段挪到门禁外面，独立壳里就会多出一个点了
    /// 没有任何反应的项。
    #[test]
    fn the_dimension_item_is_gated_on_a_pipe_target_and_a_live_viewport() {
        let source = include_str!("tree.rs");
        let body = source.split_once("#[cfg(test)]").expect("正文").0;
        let menu = body
            .split_once("pub(super) fn element_menu(")
            .expect("element_menu")
            .1
            .split_once("fn dimension_menu_item(")
            .expect("下一个函数")
            .0;
        assert!(
            menu.contains("if live && let Some(branch) = dimensions.branch {"),
            "尺寸标注项要同时吃 live 门禁与管道靶子：{menu}"
        );
        assert_eq!(
            menu.matches("dimension_menu_item(").count(),
            1,
            "菜单里只该有一处画这一项"
        );
    }

    /// 「清理模型」紧挨「重新生成模型」正下方、同一组、同一 live 门禁、同一个忙碌位
    /// （2026-10-10 清理模型计划 D1）；两项各推自己的 `Cmd`，都不进 `ModelAction`。
    #[test]
    fn the_cleanup_item_sits_right_below_regenerate_in_the_same_group() {
        let source = include_str!("tree.rs");
        let body = source.split_once("#[cfg(test)]").expect("正文").0;
        let menu = body
            .split_once("pub(super) fn element_menu(")
            .expect("element_menu")
            .1
            .split_once("fn dimension_menu_item(")
            .expect("下一个函数")
            .0;
        let regenerate = menu.find("重新生成模型{suffix}").expect("重新生成项");
        let cleanup = menu.find("清理模型{suffix}").expect("清理项");
        let copy = menu.find("复制 REFNO{suffix}").expect("复制项");
        assert!(
            regenerate < cleanup && cleanup < copy,
            "清理在重新生成之下、复制之上：{menu}"
        );
        assert!(
            !menu[regenerate..cleanup].contains("ui.separator()"),
            "两项同一组，中间不许再隔一条线：{}",
            &menu[regenerate..cleanup]
        );
        let group = &menu[regenerate..copy];
        assert_eq!(
            group.matches("add_enabled(!regen_busy,").count(),
            2,
            "两项共用同一个忙碌位：{group}"
        );
        assert!(
            group.contains("Cmd::RegenerateModels {") && group.contains("Cmd::CleanupModels {")
        );
        assert!(
            !group.contains("Cmd::Model("),
            "改模型库的动作不走 ModelAction：{group}"
        );
    }

    /// 分组节点（GPWL / GPSET）不摆「重新生成 / 清理」（分组计划 D6）：服务端对分组的强制
    /// 重生成与清理回 422 `group_scope`。钉源码：两项都在带分组判定的同一道门里。
    #[test]
    fn group_nodes_get_no_regenerate_or_cleanup_item() {
        assert!(is_group_node(Some("GPWL")) && is_group_node(Some("gpset")));
        assert!(!is_group_node(Some("GPITEM")) && !is_group_node(Some("EQUI")));
        assert!(!is_group_node(None), "不知道类型时照旧出这两项");
        let source = include_str!("tree.rs");
        let body = source.split_once("#[cfg(test)]").expect("正文").0;
        let menu = body
            .split_once("pub(super) fn element_menu(")
            .expect("element_menu")
            .1
            .split_once("fn dimension_menu_item(")
            .expect("下一个函数")
            .0;
        let gate = menu
            .find("if live && !is_group_node(noun) {")
            .expect("分组门");
        let regenerate = menu.find("重新生成模型{suffix}").expect("重新生成项");
        let cleanup = menu.find("清理模型{suffix}").expect("清理项");
        assert!(gate < regenerate && regenerate < cleanup, "{menu}");
        assert_eq!(
            menu.matches("is_group_node(noun)").count(),
            1,
            "分组判定只在这一道门上"
        );
    }

    #[test]
    fn accessible_tree_identity_survives_rename_without_name_matching() {
        let refno = RefU64(0x1234);
        let before = tree_item_accessible_label(refno, "OLD-EQUI");
        let after = tree_item_accessible_label(refno, "NEW-EQUI");
        assert!(before.contains("refno =0/4660"));
        assert!(after.contains("refno =0/4660"));
        assert!(!after.contains("0_4660"));
        assert!(!after.contains("OLD-EQUI"));
        assert!(after.contains("name=NEW-EQUI"));
    }

    /// 分组成员既在主位置又在 GPSET 下：同一个 refno 两行，行 id 不能撞——撞了 egui 会把
    /// 两行的交互混成一个，右键菜单也跟着串。同一行在帧与帧之间的 id 则必须不变。
    #[test]
    fn filtering_reveals_only_matching_paths_without_mutating_collapse_or_selection() {
        let row = |n: u64, depth: usize, name: &str| TreeRowVm {
            refno: RefU64(n),
            depth: depth as _,
            name: name.to_owned(),
            full_name: name.to_owned(),
            noun: "EQUI".into(),
            expandable: Some(false),
            loading: false,
            visibility: RowVisibility::Unloaded,
            next_visible: true,
            dimension_branch: None,
            parent: None,
            group: None,
            unresolved: 0,
            path_id: 0,
            load_failed: false,
            visibility_unknown: false,
            group_view_unsupported: false,
        };
        let rows = vec![
            row(1, 0, "ROOT"),
            row(2, 1, "A"),
            row(3, 2, "PUMP"),
            row(4, 1, "B"),
            row(5, 2, "SPARE"),
            row(6, 0, "GROUP"),
            row(3, 1, "PUMP"),
        ];
        let mut fixture = rows.clone();
        fixture[2].visibility = RowVisibility::Partial;
        fixture[4].unresolved = 1;
        let (visible, hits) = super::scoped_rows(
            fixture.clone(),
            "pump",
            super::TreeScope::Visible,
            &crate::vm::Selection::default(),
        );
        assert_eq!(visible.len(), 3);
        assert_eq!(hits, vec![RefU64(3)]);
        assert!(
            super::scoped_rows(
                fixture.clone(),
                "pump",
                super::TreeScope::Issues,
                &crate::vm::Selection::default()
            )
            .0
            .is_empty()
        );
        assert_eq!(
            super::scoped_rows(
                fixture,
                "",
                super::TreeScope::Issues,
                &crate::vm::Selection::default()
            )
            .1,
            vec![RefU64(5)]
        );
        let selected = crate::vm::Selection::single(RefU64(3));
        let (paths, ids) =
            super::scoped_rows(rows.clone(), "pump", super::TreeScope::Selected, &selected);
        assert_eq!(ids, vec![RefU64(3)]);
        assert_eq!(paths.len(), 5);
        let flat: Vec<_> = (0..10000)
            .map(|i| {
                row(
                    i + 1,
                    (i % 10) as usize,
                    if i % 10 == 9 {
                        "管线-测试-PUMP"
                    } else {
                        "单元"
                    },
                )
            })
            .collect();
        for _ in 0..3 {
            let input = flat.clone();
            let start = std::time::Instant::now();
            let (filtered, ids) = super::filtered_rows(input, "pump");
            eprintln!(
                "10k loaded nodes, 10 levels, 1000 matches: {:?}",
                start.elapsed()
            );
            assert_eq!((filtered.len(), ids.len()), (10000, 1000));
        }
        let (shown, matches) = super::filtered_rows(rows.clone(), " pump ");
        assert_eq!(matches, vec![RefU64(3)]);
        assert_eq!(
            shown.iter().map(|r| r.refno.0).collect::<Vec<_>>(),
            vec![1, 2, 3, 6, 3]
        );
        assert_eq!(shown[0].expandable, Some(true));
        assert_eq!(shown[2].expandable, None);
        assert!(super::filtered_rows(rows.clone(), "unknown").0.is_empty());
        let restored = super::filtered_rows(rows, "  ").0;
        assert_eq!(restored.len(), 7);
        assert!(restored.iter().all(|r| r.expandable == Some(false)));
    }

    #[test]
    fn a_member_listed_under_a_group_keeps_its_own_row_id() {
        let primary = TreeRowVm {
            refno: RefU64(0x1234),
            depth: 2,
            name: "/E-01".to_owned(),
            full_name: "/E-01".to_owned(),
            noun: "EQUI".to_owned(),
            expandable: None,
            loading: false,
            visibility: RowVisibility::Unloaded,
            next_visible: true,
            dimension_branch: None,
            parent: Some(RefU64(0x1000)),
            group: None,
            unresolved: 0,
            path_id: 0,
            load_failed: false,
            visibility_unknown: false,
            group_view_unsupported: false,
        };
        let member = TreeRowVm {
            parent: Some(RefU64(0x2000)),
            group: Some(TreeGroupLink {
                via: Some(RefU64(0x2001)),
                secondary: true,
                rule: false,
            }),
            ..primary.clone()
        };
        assert_ne!(row_id(&primary), row_id(&member));
        assert_eq!(row_id(&primary), row_id(&primary.clone()));
    }

    /// 规则成员行（`rule: true`，`via` 为 `None`）挂「规则」角标，不挂「引用」角标：
    /// 它由分组规则 SCOSEL 命中，不是 GPITEM 显式收录。两者在回执里只差 `rule` 一格。
    #[test]
    fn a_rule_member_row_is_tagged_as_a_rule_not_as_a_reference() {
        let row = TreeRowVm {
            refno: RefU64(0x3001),
            depth: 2,
            name: "/ZONE-PIPING-AREA01".to_owned(),
            full_name: "/ZONE-PIPING-AREA01".to_owned(),
            noun: "ZONE".to_owned(),
            expandable: Some(false),
            loading: false,
            visibility: RowVisibility::Unloaded,
            next_visible: true,
            dimension_branch: None,
            parent: Some(RefU64(0x3000)),
            group: Some(TreeGroupLink {
                via: None,
                secondary: true,
                rule: true,
            }),
            unresolved: 0,
            path_id: 0,
            load_failed: false,
            visibility_unknown: false,
            group_view_unsupported: false,
        };
        let tags = row_tags(&row, "");
        let texts: Vec<&str> = tags.iter().map(|tag| tag.text).collect();
        assert!(
            texts.contains(&"规则"),
            "规则成员要挂「规则」角标：{texts:?}"
        );
        assert!(
            !texts.contains(&"引用"),
            "规则成员不是 GPITEM 引用，不该挂「引用」：{texts:?}"
        );
        assert_eq!(
            texts.len(),
            1,
            "没有坏槽、不是老服务端，只该有一个角标：{texts:?}"
        );
    }

    /// GPITEM 解析成员行（`secondary: true`、`rule: false`）仍是「引用」角标——本次改动
    /// 不能把既有行为翻成「规则」。
    #[test]
    fn a_gpref_member_row_keeps_the_reference_tag() {
        let row = TreeRowVm {
            refno: RefU64(0x4001),
            depth: 2,
            name: "/E-01".to_owned(),
            full_name: "/E-01".to_owned(),
            noun: "EQUI".to_owned(),
            expandable: None,
            loading: false,
            visibility: RowVisibility::Unloaded,
            next_visible: true,
            dimension_branch: None,
            parent: Some(RefU64(0x4000)),
            group: Some(TreeGroupLink {
                via: Some(RefU64(0x4002)),
                secondary: true,
                rule: false,
            }),
            unresolved: 0,
            path_id: 0,
            load_failed: false,
            visibility_unknown: false,
            group_view_unsupported: false,
        };
        let tags = row_tags(&row, "");
        let texts: Vec<&str> = tags.iter().map(|tag| tag.text).collect();
        assert!(
            texts.contains(&"引用"),
            "GPITEM 成员仍挂「引用」：{texts:?}"
        );
        assert!(
            !texts.contains(&"规则"),
            "`rule: false` 不能被误判成规则成员：{texts:?}"
        );
    }

    /// 主链行（`group: None`）两个角标都不挂；坏槽与老服务端提示照旧。
    #[test]
    fn a_plain_row_has_no_membership_tag_but_keeps_its_hints() {
        let row = TreeRowVm {
            refno: RefU64(0x5001),
            depth: 1,
            name: "/SITE-1".to_owned(),
            full_name: "/SITE-1".to_owned(),
            noun: "SITE".to_owned(),
            expandable: Some(true),
            loading: false,
            visibility: RowVisibility::Unloaded,
            next_visible: true,
            dimension_branch: None,
            parent: None,
            group: None,
            unresolved: 2,
            path_id: 0,
            load_failed: false,
            visibility_unknown: false,
            group_view_unsupported: true,
        };
        let hint = unresolved_hint(&row).expect("两个坏槽要出声");
        let tags = row_tags(&row, &hint);
        let texts: Vec<&str> = tags.iter().map(|tag| tag.text).collect();
        assert_eq!(
            texts,
            [hint.as_str(), "后端未支持分组解析"],
            "主链行只有坏槽与老服务端提示：{texts:?}"
        );
    }
}
