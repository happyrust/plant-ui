//! Workspaces share the command catalogue. Tabs, order, size and visibility
//! are independent. Previewing a command never changes the stored tab.
use super::Pane;
use crate::{
    Cmd, IsolateMatching, ModelAction,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::WorkbenchVm,
};
use egui::{Align, Button, Key, Layout, Modifiers, RichText, Sense, Ui, vec2};
use egui_phosphor::regular as ph;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Tool {
    Browse,
    RoomTree,
    Pbs,
    Spool,
    Show,
    Hide,
    Focus,
    Properties,
    Isolate,
    Fit,
    All,
    HideAll,
    Stats,
    Distance,
    Dimensions,
    ClearDimensions,
    Rooms,
    Holes,
    Import,
    Refresh,
    Update,
    Tasks,
    Jobs,
    Records,
    Publish,
    Check,
    Manual,
    Project,
    Monitor,
    Console,
    Logs,
    Settings,
    Theme,
    Help,
}

const TABS: [&str; 6] = ["模型", "视图", "测量", "数据", "提资", "管理"];
const SPACES: [&str; 3] = ["三维设计", "模型审查", "数据管理"];
const GROUPS: [&[Tool]; 6] = {
    use Tool::*;
    [
        &[Browse, RoomTree, Pbs, Spool, Show, Hide, Focus, Properties],
        &[Fit, Isolate, All, HideAll, Stats],
        &[Distance, Dimensions, ClearDimensions, Rooms],
        &[Refresh, Update, Tasks, Jobs, Records, Holes, Import],
        &[Publish, Check, Manual],
        &[Project, Monitor, Console, Logs, Settings, Theme, Help],
    ]
};

impl Tool {
    fn group(self) -> usize {
        GROUPS
            .iter()
            .position(|items| items.contains(&self))
            .unwrap_or(0)
    }
    fn label(self, vm: &WorkbenchVm) -> (&'static str, &'static str) {
        use Tool::*;
        match self {
            Browse => (ph::TREE_STRUCTURE, "模型树"),
            RoomTree => (ph::TREE_VIEW, "房间树"),
            Pbs => (ph::TREE, "PBS 树"),
            Spool => (ph::PACKAGE, "管段"),
            Show => (ph::EYE, "显示所选"),
            Hide => (ph::EYE_SLASH, "隐藏所选"),
            Focus => (ph::CROSSHAIR_SIMPLE, "定位"),
            Properties => (ph::SLIDERS_HORIZONTAL, "属性"),
            Isolate => (
                ph::CUBE_FOCUS,
                if vm.isolated {
                    "退出隔离"
                } else {
                    "隔离"
                },
            ),
            Fit => (ph::CORNERS_OUT, "适应窗口"),
            All => (ph::EYES, "显示全部"),
            HideAll => (ph::EYE_CLOSED, "隐藏全部"),
            Stats => (ph::CHART_BAR, "渲染统计"),
            Distance => (
                ph::RULER,
                if vm.measuring {
                    "结束测距"
                } else {
                    "两点测距"
                },
            ),
            Dimensions => (ph::RULER, "管道尺寸"),
            ClearDimensions => (ph::ERASER, "清除尺寸"),
            Rooms => (ph::DOOR_OPEN, "房间浏览"),
            Holes => (ph::CIRCLE_DASHED, "虚拟孔洞"),
            Import => (ph::FOLDER_OPEN, "导入孔洞"),
            Refresh => (ph::ARROW_CLOCKWISE, "取回工作"),
            Update => (ph::ARROWS_CLOCKWISE, "模型更新"),
            Tasks => (ph::LIST_CHECKS, "任务队列"),
            Jobs => (ph::STACK, "作业跟踪"),
            Records => (ph::GIT_COMMIT, "增量记录"),
            Publish => (ph::SHARE_NETWORK, "普通提资"),
            Check => (ph::SHIELD_CHECK, "先检查再提资"),
            Manual => (ph::HAND_POINTING, "手动提资"),
            Project => (ph::FOLDER_OPEN, "打开项目"),
            Monitor => (
                ph::PLUGS,
                if vm.background_monitoring {
                    "手动取回"
                } else {
                    "后台监控"
                },
            ),
            Console => (ph::TERMINAL_WINDOW, "命令行"),
            Logs => (ph::LIST_DASHES, "日志"),
            Settings => (ph::GEAR, "设置"),
            Theme => (ph::PALETTE, "切换主题"),
            Help => (ph::QUESTION, "使用指引"),
        }
    }
    fn command(self, vm: &WorkbenchVm) -> Result<Cmd, &'static str> {
        use Tool::*;
        let selection = &vm.selection;
        let live = vm.view3d.as_ref().is_some_and(|v| v.live);
        if matches!(
            self,
            Show | Hide | Focus | Fit | All | HideAll | Isolate | Stats | Distance | Dimensions
        ) && !live
        {
            return Err("需要可用的三维视口");
        }
        if matches!(self, Show | Hide | Focus) && selection.is_empty() {
            return Err("请先选择对象");
        }
        if matches!(self, Import | Refresh | Update) && !vm.data_source_ok {
            return Err("请先连接数据源");
        }
        Ok(match self {
            Browse => Cmd::FocusPane(Pane::ModelTree),
            RoomTree => Cmd::FocusPane(Pane::RoomTree),
            Pbs => Cmd::FocusPane(Pane::PbsTree),
            Spool => Cmd::FocusPane(Pane::Spooling),
            Show | Hide => Cmd::Model(ModelAction::SetVisible {
                refnos: selection.to_vec(),
                visible: self == Show,
            }),
            Focus => Cmd::FocusTreeScope(selection.primary().ok_or("请先选择对象")?),
            Properties => Cmd::FocusPane(Pane::Properties),
            Isolate if vm.isolated => Cmd::Model(ModelAction::ExitIsolate),
            Isolate if selection.is_empty() => return Err("请先选择要隔离的对象"),
            Isolate => Cmd::Model(ModelAction::Isolate {
                refnos: selection.to_vec(),
                matching: IsolateMatching::RefnoOrOwner,
            }),
            Fit => Cmd::Model(ModelAction::FitAll),
            All => Cmd::Model(ModelAction::ShowAll),
            HideAll => Cmd::Model(ModelAction::HideAll),
            Stats => Cmd::SetViewportStats(!vm.view3d.as_ref().is_some_and(|v| v.stats.is_some())),
            Distance => Cmd::Model(ModelAction::ToggleMeasure),
            Dimensions => {
                Cmd::ShowPipeDimensions(vm.selection_branch.ok_or("请先选择管道分支或其构件")?)
            }
            ClearDimensions if vm.dimensions.refno().is_none() => return Err("没有可清除的尺寸"),
            ClearDimensions => Cmd::ClearPipeDimensions,
            Rooms => Cmd::OpenRoomBrowser,
            Holes => Cmd::FocusPane(Pane::VirtualHoles),
            Import => Cmd::ImportVirtualHoles,
            Refresh if vm.get_work_busy || vm.regen_busy => {
                return Err("正在取回或更新模型，请稍候");
            }
            Refresh => Cmd::GetWork,
            Update => Cmd::OpenModelUpdate,
            Tasks => Cmd::FocusPane(Pane::TaskQueue),
            Jobs => Cmd::FocusPane(Pane::Jobs),
            Records => Cmd::FocusPane(Pane::IncrementRecords),
            Publish => Cmd::OpenDataPublish,
            Check => Cmd::DataHandover(crate::data_handover::Action::OpenChecked),
            Manual => Cmd::OpenManualDataPublish,
            Project => Cmd::OpenProjectPicker,
            Monitor => Cmd::SetBackgroundMonitoring(!vm.background_monitoring),
            Console => Cmd::FocusPane(Pane::CommandLine),
            Logs => Cmd::FocusPane(Pane::Logs),
            Settings => Cmd::OpenSettings,
            Theme => Cmd::ToggleTheme,
            Help => Cmd::OpenHelp,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct Tab {
    order: Option<Vec<Tool>>,
    large: bool,
}
impl Tab {
    fn items(&self, group: usize) -> &[Tool] {
        self.order.as_deref().unwrap_or(GROUPS[group])
    }
    fn reorder(&mut self, group: usize, from: Tool, to: Tool) {
        let mut v = self.items(group).to_vec();
        if let (Some(i), Some(j)) = (
            v.iter().position(|&x| x == from),
            v.iter().position(|&x| x == to),
        ) {
            v.remove(i);
            v.insert(j, from);
            self.order = Some(v);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    workspace: usize,
    tabs: [usize; 3],
    groups: [[Tab; 6]; 3],
    favorites: Vec<Tool>,
    recent: Vec<Tool>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            workspace: 0,
            tabs: [0, 1, 3],
            groups: Default::default(),
            favorites: vec![
                Tool::Fit,
                Tool::Isolate,
                Tool::Properties,
                Tool::Tasks,
                Tool::Check,
            ],
            recent: Vec::new(),
        }
    }
}
impl Preferences {
    fn record(&mut self, tool: Tool) {
        self.recent.retain(|&x| x != tool);
        self.recent.insert(0, tool);
        self.recent.truncate(12);
    }
    fn favorite(&mut self, tool: Tool) {
        if self.favorites.contains(&tool) {
            self.favorites.retain(|&x| x != tool);
        } else {
            self.favorites.push(tool);
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    prefs: Preferences,
    open: bool,
    anchor: egui::Pos2,
    preview: Option<Tool>,
    filter: String,
    focus: bool,
    changed: bool,
}
impl State {
    pub(super) fn new(mut prefs: Preferences) -> Self {
        prefs.workspace = prefs.workspace.min(SPACES.len() - 1);
        for tab in &mut prefs.tabs {
            *tab = (*tab).min(TABS.len() - 1);
        }
        prefs.recent.truncate(12);
        Self {
            prefs,
            ..Default::default()
        }
    }
    fn active(&self) -> usize {
        self.preview
            .map(Tool::group)
            .unwrap_or(self.prefs.tabs[self.prefs.workspace])
    }
    fn summon(&mut self, anchor: egui::Pos2) {
        self.anchor = anchor;
        self.open = true;
        self.filter.clear();
        self.focus = true;
    }
    fn input_id() -> egui::Id {
        egui::Id::unique("workbench-command-filter")
    }
    pub(super) fn shortcuts(&mut self, ui: &Ui) {
        // Route navigation before drawing any text fields. A fast Esc, Ctrl+F can
        // arrive in the same frame as a palette edit, especially with WebGL.
        if self.open {
            let cancel=ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)
                || i.events.iter().any(|event| matches!(event,
                    egui::Event::Key {key:Key::F | Key::K, pressed:true, modifiers,..} if modifiers.command)));
            if cancel {
                self.open = false;
                self.focus = false;
                self.preview = None;
                ui.memory_mut(|m| m.surrender_focus(Self::input_id()));
            }
            return;
        }
        if ui.ctx().text_edit_focused()
            || ui.memory(|m| m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ui.ctx())
        {
            return;
        }
        if ui.input_mut(|i| {
            if !i.modifiers.any() && i.consume_key(Modifiers::NONE, Key::S) {
                if let Some(index) = i
                    .events
                    .iter()
                    .position(|e| matches!(e,egui::Event::Text(s) if s.eq_ignore_ascii_case("s")))
                {
                    i.events.remove(index);
                }
                true
            } else {
                false
            }
        }) {
            self.summon(
                ui.ctx()
                    .pointer_hover_pos()
                    .unwrap_or_else(|| ui.ctx().content_rect().center()),
            );
        }
    }
    pub(super) fn tabs(&mut self, ui: &mut Ui, t: &Tokens, d: Density, _cmds: &mut Vec<Cmd>) {
        let space = self.prefs.workspace;
        let narrow = ui.available_width() < d.px(485.);
        ui.spacing_mut().item_spacing.x = d.px(if narrow { 3. } else { 5. });
        ui.menu_button(if narrow { ph::CUBE } else { SPACES[space] }, |ui| {
            for (i, title) in SPACES.iter().enumerate() {
                if ui.selectable_label(space == i, *title).clicked() {
                    self.prefs.workspace = i;
                    self.changed = true;
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("切换工作空间");
        let space = self.prefs.workspace;
        if ui.available_width() > d.px(if narrow { 300. } else { 428. }) {
            for (i, title) in TABS.iter().enumerate() {
                let on = self.active() == i;
                let btn = ui.add(
                    Button::new(
                        RichText::new(*title)
                            .font(Font::meta_strong(d))
                            .color(if on { t.accent } else { t.text_secondary }),
                    )
                    .min_size(vec2(d.px(if narrow { 34. } else { 50. }), d.px(24.)))
                    .frame(false)
                    .selected(on),
                );
                if on {
                    ui.painter().hline(
                        btn.rect.x_range(),
                        btn.rect.bottom() + 1.,
                        egui::Stroke::new(2., t.accent),
                    );
                }
                if btn.clicked() {
                    self.prefs.tabs[space] = i;
                    self.changed = true;
                }
            }
        } else {
            ui.menu_button(TABS[self.active()], |ui| {
                for (i, title) in TABS.iter().enumerate() {
                    if ui.selectable_label(self.active() == i, *title).clicked() {
                        self.prefs.tabs[space] = i;
                        self.changed = true;
                        ui.close();
                    }
                }
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let r = ui
                .button(if ui.available_width() > d.px(86.) {
                    "命令   S"
                } else {
                    "S"
                })
                .on_hover_text("收藏与最近命令  S");
            if r.clicked() {
                self.summon(r.rect.left_bottom());
            }
        });
    }
    fn invoke(&mut self, tool: Tool, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        if let Ok(cmd) = tool.command(vm) {
            cmds.push(cmd);
            self.prefs.record(tool);
            self.changed = true;
            self.open = false;
            self.preview = None;
        }
    }
    pub(super) fn tools(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        d: Density,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        let group = self.active();
        let space = self.prefs.workspace;
        let items = self.prefs.groups[space][group].items(group).to_vec();
        let large = self.prefs.groups[space][group].large;
        ui.spacing_mut().item_spacing.x = d.px(5.);
        let width = ui.available_width();
        let compact = width < d.px(820.);
        for (i, &tool) in items.iter().enumerate() {
            let (icon, name) = tool.label(vm);
            let command = tool.command(vm);
            let hot = self.preview == Some(tool) || (tool == Tool::Isolate && vm.isolated);
            let color = if hot {
                t.accent
            } else if command.is_err() {
                t.text_muted
            } else {
                t.text_primary
            };
            let icon = RichText::new(icon)
                .size(d.px(if large { 21. } else { 16. }))
                .color(if command.is_ok() { t.accent } else { color });
            let label = RichText::new(name).font(Font::meta(d)).color(color);
            let button = if compact {
                Button::new(icon)
            } else {
                Button::new((icon, label))
            };
            let button = button
                .sense(Sense::click_and_drag())
                .min_size(vec2(d.px(if compact { 31. } else { 74. }), d.px(28.)))
                .stroke(egui::Stroke::NONE)
                .fill(if hot {
                    t.accent_bg
                } else {
                    egui::Color32::TRANSPARENT
                });
            let response = ui.add(button).on_hover_text(command.err().unwrap_or(name));
            if response.clicked() {
                self.invoke(tool, vm, cmds);
            }
            response.dnd_set_drag_payload(tool);
            if let Some(src) = response.dnd_release_payload::<Tool>() {
                self.prefs.groups[space][group].reorder(group, *src, tool);
                self.changed = true;
            }
            response.context_menu(|ui| {
                let fav = self.prefs.favorites.contains(&tool);
                if ui
                    .button(if fav {
                        "取消收藏"
                    } else {
                        "添加到收藏"
                    })
                    .clicked()
                {
                    self.prefs.favorite(tool);
                    self.changed = true;
                    ui.close();
                }
                let tab = &mut self.prefs.groups[space][group];
                if ui.button("从工具栏移除").clicked() {
                    tab.order = Some(items.iter().copied().filter(|&x| x != tool).collect());
                    self.changed = true;
                    ui.close();
                }
                for (label, neighbor) in [
                    ("左移", i.checked_sub(1)),
                    ("右移", (i + 1 < items.len()).then_some(i + 1)),
                ] {
                    if ui
                        .add_enabled(neighbor.is_some(), Button::new(label))
                        .clicked()
                        && let Some(j) = neighbor
                    {
                        tab.reorder(group, tool, items[j]);
                        self.changed = true;
                        ui.close();
                    }
                }
                if ui.checkbox(&mut tab.large, "大图标").changed() {
                    self.changed = true;
                }
                if ui.button("恢复本页默认值").clicked() {
                    *tab = Tab::default();
                    self.changed = true;
                    ui.close();
                }
            });
            if matches!(
                tool,
                Tool::Spool | Tool::Hide | Tool::HideAll | Tool::Records | Tool::Monitor
            ) {
                super::chrome::divider(ui, t, d);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.menu_button(ph::SLIDERS_HORIZONTAL, |ui| {
                ui.label(RichText::new(format!("{} · {}", SPACES[space], TABS[group])).strong());
                ui.label("拖动工具排序，右键可收藏");
                let tab = &mut self.prefs.groups[space][group];
                for &tool in GROUPS[group] {
                    let mut visible = items.contains(&tool);
                    if ui.checkbox(&mut visible, tool.label(vm).1).changed() {
                        let mut order = items.clone();
                        if visible {
                            order.push(tool);
                        } else {
                            order.retain(|&x| x != tool);
                        }
                        tab.order = Some(order);
                        self.changed = true;
                    }
                }
                if ui.checkbox(&mut tab.large, "大图标").changed() {
                    self.changed = true;
                }
                if ui.button("恢复本页默认值").clicked() {
                    *tab = Tab::default();
                    self.changed = true;
                    ui.close();
                }
            })
            .response
            .on_hover_text("自定义工具栏");
            if group != 3
                && ui.available_width() > d.px(120.)
                && ui
                    .add_enabled(
                        vm.data_source_ok,
                        Button::new(format!("{}  模型更新", ph::ARROWS_CLOCKWISE)),
                    )
                    .clicked()
            {
                self.invoke(Tool::Update, vm, cmds);
            }
        });
    }
    pub(super) fn palette(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        d: Density,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        let old = self.preview.take();
        if self.open {
            let mut open = true;
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            let esc = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            egui::Popup::new(
                egui::Id::unique("workbench-commands"),
                ui.ctx().clone(),
                self.anchor,
                ui.layer_id(),
            )
            .width(d.px(330.))
            .open_bool(&mut open)
            .show(|ui| {
                ui.set_width(d.px(320.));
                ui.spacing_mut().item_spacing.y = d.px(4.);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .id(Self::input_id())
                        .desired_width(f32::INFINITY)
                        .hint_text("查找命令  ·  输入名称"),
                );
                if std::mem::take(&mut self.focus) {
                    r.request_focus();
                }
                let needle = self.filter.trim().to_lowercase();
                let results: Vec<_> = GROUPS
                    .iter()
                    .flat_map(|g| g.iter().copied())
                    .filter(|tool| tool.label(vm).1.to_lowercase().contains(&needle))
                    .collect();
                let groups = if needle.is_empty() {
                    vec![
                        ("收藏", self.prefs.favorites.clone()),
                        ("最近使用", self.prefs.recent.clone()),
                    ]
                } else {
                    vec![("搜索结果", results)]
                };
                let mut first = true;
                egui::ScrollArea::vertical()
                    .max_height(d.px(430.).min(ui.ctx().content_rect().height() * 0.65))
                    .show(ui, |ui| {
                        for (section, items) in groups {
                            ui.label(
                                RichText::new(section)
                                    .font(Font::meta_strong(d))
                                    .color(t.text_muted),
                            );
                            if items.is_empty() {
                                ui.label(RichText::new("暂无命令").color(t.text_muted));
                            }
                            for tool in items {
                                ui.horizontal(|ui| {
                                    let (icon, name) = tool.label(vm);
                                    let fav = self.prefs.favorites.contains(&tool);
                                    let enabled = tool.command(vm);
                                    let r = ui.add_sized(
                                        [d.px(208.), d.px(25.)],
                                        Button::new(
                                            RichText::new(format!("{icon}   {name}")).color(
                                                if enabled.is_ok() {
                                                    t.text_primary
                                                } else {
                                                    t.text_muted
                                                },
                                            ),
                                        )
                                        .frame(false),
                                    );
                                    if r.hovered() {
                                        self.preview = Some(tool);
                                    }
                                    if enabled.is_ok() {
                                        if r.clicked() || (enter && first) {
                                            self.invoke(tool, vm, cmds);
                                        }
                                        first = false;
                                    } else if let Err(reason) = enabled {
                                        r.on_hover_text(reason);
                                    }
                                    ui.label(
                                        RichText::new(TABS[tool.group()])
                                            .font(Font::micro(d))
                                            .color(t.text_muted),
                                    );
                                    if ui
                                        .button(RichText::new(ph::STAR).color(if fav {
                                            t.warn
                                        } else {
                                            t.text_muted
                                        }))
                                        .on_hover_text(if fav { "取消收藏" } else { "收藏" })
                                        .clicked()
                                    {
                                        self.prefs.favorite(tool);
                                        self.changed = true;
                                    }
                                });
                            }
                        }
                    });
            });
            self.open &= open && !esc;
            if !self.open {
                self.preview = None;
                ui.memory_mut(|m| m.surrender_focus(Self::input_id()));
            }
        }
        if old != self.preview {
            ui.ctx().request_repaint();
        }
        if std::mem::take(&mut self.changed) {
            cmds.push(Cmd::SaveTools(Box::new(self.prefs.clone())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_is_bounded_unique_and_preview_does_not_change_tabs() {
        let mut state = State::default();
        for &tool in GROUPS.iter().flat_map(|g| g.iter()) {
            state.prefs.record(tool);
        }
        state.prefs.record(Tool::Help);
        assert_eq!(state.prefs.recent.len(), 12);
        assert_eq!(state.prefs.recent[0], Tool::Help);
        assert_eq!(
            state
                .prefs
                .recent
                .iter()
                .filter(|t| **t == Tool::Help)
                .count(),
            1
        );
        state.preview = Some(Tool::Check);
        assert_eq!(state.active(), 4);
        state.preview = None;
        assert_eq!(state.active(), 0);
    }
    #[test]
    fn tab_customization_is_local_and_resettable() {
        let mut p = Preferences::default();
        p.groups[0][0].reorder(0, Tool::RoomTree, Tool::Browse);
        assert_eq!(p.groups[0][0].items(0)[0], Tool::RoomTree);
        assert_eq!(p.groups[1][0].items(0)[0], Tool::Browse);
        p.groups[0][0] = Tab::default();
        assert_eq!(p.groups[0][0].items(0), GROUPS[0]);
    }
}
