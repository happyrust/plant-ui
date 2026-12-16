//! 主工作台 S1：外壳（标题栏 / 命令栏 / 状态栏）+ 四个 dock 常驻视图。
//!
//! 纯绘制：输入 &WorkbenchVm 与外壳状态，输出 Vec<Cmd>；
//! 不认识数据库、不认识 Bevy。三维视口对本层只是一个 TextureId（M1-5 前用占位）。

pub mod chrome;
pub mod command_line;
pub mod jobs;
pub mod logs;
pub mod panes;
pub mod pbs_tree;
mod picking;
pub mod props;
pub mod ribbon;
pub mod room;
pub mod room_tree;
pub mod search;
pub mod spooling;
pub mod tree;
pub mod view3d;
pub mod viewcube;
pub mod virtual_holes;

pub use panes::Pane;

/// 工作台四周可收起的 dock 分区。中央三维视图恒在，不在此列。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockSide {
    Left,
    Bottom,
    Right,
}

/// 三侧 dock 的收 / 展状态。属于界面本身而非数据，所以不进 Vm。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DockVisibility {
    pub left: bool,
    pub bottom: bool,
    pub right: bool,
}

impl Default for DockVisibility {
    fn default() -> Self {
        Self {
            left: true,
            bottom: true,
            right: false,
        }
    }
}

impl DockVisibility {
    fn get(self, side: DockSide) -> bool {
        match side {
            DockSide::Left => self.left,
            DockSide::Bottom => self.bottom,
            DockSide::Right => self.right,
        }
    }

    fn set(&mut self, side: DockSide, on: bool) {
        match side {
            DockSide::Left => self.left = on,
            DockSide::Bottom => self.bottom = on,
            DockSide::Right => self.right = on,
        }
    }
}

/// 常驻视图归在哪一侧 dock；三维视图在中央，不归任何一侧。
fn dock_side_of(pane: Pane) -> Option<DockSide> {
    match pane {
        Pane::ModelTree | Pane::RoomTree | Pane::PbsTree | Pane::Spooling => Some(DockSide::Left),
        // 虚拟孔洞与属性 / 房间同一格页签：都是「选中一条记录看详情」的右侧面板。
        Pane::Properties | Pane::Room | Pane::VirtualHoles => Some(DockSide::Right),
        Pane::CommandLine | Pane::Logs | Pane::TaskQueue | Pane::Jobs | Pane::IncrementRecords => {
            Some(DockSide::Bottom)
        }
        Pane::View3d => None,
    }
}

use egui_dock::{DockArea, DockState, NodeIndex};
use egui_phosphor::regular as ph;

use crate::Cmd;
use crate::style::tokens::{Density, Tokens};
use crate::vm::WorkbenchVm;

/// PDMS 类型 -> 图标。模型树行首与属性面板头共用一套，同一个元素在两处
/// 不能是两个形状。挑常见层级给可辨识的形状，其余统一立方体。
///
/// spool 一族单独给形状：`SPLDRG`（卷管图）是容器、`SPOOL` / `PSPOOL` / `HSPOOL`
/// 是成品管段、`FIELD` 是现场段、`PPIECE` 是管段内的制造件。它们在树上会同时
/// 出现（E3D 3.1 的 pipe fabrication 与老 spooler 并存），混成同一个立方体就分不出
/// 「这是图、这是段、这是件」。
pub fn noun_icon(noun: &str) -> &'static str {
    match noun {
        "SITE" => ph::FACTORY,
        "ZONE" => ph::BOUNDING_BOX,
        "PIPE" => ph::PIPE,
        "BRAN" => ph::GIT_BRANCH,
        "EQUI" => ph::ENGINE,
        "NOZZ" => ph::PLUGS_CONNECTED,
        "STRU" | "FRMW" => ph::WALL,
        "HANG" | "SUPPO" => ph::ANCHOR,
        // 卷管图与两个列表层：装 spool 的容器。
        "SPLDRG" | "PSLIST" | "HSLIST" => ph::STACK,
        // 成品管段：车间段与现场段分开，制造件再分一层。
        "SPOOL" | "PSPOOL" => ph::PACKAGE,
        "HSPOOL" => ph::FAN,
        "FIELD" => ph::TRUCK,
        "PPIECE" => ph::SCISSORS,
        // 分组：GPWL 是分组目录，GPSET 是一组引用成员。
        "GPWL" => ph::FOLDERS,
        "GPSET" => ph::SQUARES_FOUR,
        _ => ph::CUBE,
    }
}

/// 把滚动区这一帧直接摆到纵向偏移 `y`，不让滚动区的物理插手。三棵树（模型树 / 房间树 / PBS 树）的定位用。
///
/// egui 0.37 起 `ScrollArea` 带一层物理：越过边界的偏移按橡皮筋弹回，之后带着速度滑行。它定边界用的是
/// **上一帧**的内容高度，而定位恰好落在内容刚变长的那一帧——目标行所在的子层这一帧才展开出来。直接
/// `vertical_scroll_offset(y)` 的话，`y` 越过旧边界被当成「拉过头」：弹回一步、留下一个往回的速度，之后
/// 几帧顺着它滑回半路或顶上，树展开了却不滚到那一行（egui 0.35 没有这层物理；多设一帧偏移也没用，
/// 速度还在）。
///
/// 所以设偏移的这一帧把物理关掉：不回弹，也不滑行——正滑着的速度一并清零，定位就是「带我过去」。偏移由
/// 滚动区在帧末按本帧的内容高度夹一次。样式只改在这一帧的这个 `ui` 上，下一帧起物理照常。
///
/// 整棵树放得进视口时那层物理本来就不生效，模拟数据的小树看不出这一条；`tests/tree_reveal_scroll.rs`
/// 用比视口长的树钉住它。
pub(crate) fn jump_scroll_to(
    ui: &mut egui::Ui,
    area: egui::ScrollArea,
    y: f32,
) -> egui::ScrollArea {
    let kinetic = &mut ui.spacing_mut().scroll.kinetic;
    kinetic.rubber_band = false;
    kinetic.decay_time = 0.0;
    area.vertical_scroll_offset(y)
}

/// 外壳持久状态（dock 布局 + 各视图自己的绘制状态）。属于界面本身而非数据，
/// 所以不进 Vm。
pub struct WorkbenchState {
    dock: DockState<Pane>,
    vis: DockVisibility,
    auto_properties: bool,
    last_selection: Option<aios_core::RefU64>,
    split_command: bool,
    expanded_queue: bool,
    // Window size at the time of the last deliberate layout change.
    dock_size: egui::Vec2,
    command: command_line::State,
    room_tree: room_tree::State,
    pbs_tree: pbs_tree::State,
    queue: crate::task_queue::State,
    records: crate::increment_records::State,
    search: search::State,
    tree_filter: tree::Filter,
    ribbon: ribbon::State,
}

impl Default for WorkbenchState {
    fn default() -> Self {
        let vis = DockVisibility::default();
        Self {
            dock: build_dock(vis, false, false, egui::vec2(1366., 660.)),
            auto_properties: false,
            last_selection: None,
            split_command: false,
            expanded_queue: false,
            dock_size: egui::Vec2::ZERO,
            vis,
            command: command_line::State::default(),
            room_tree: room_tree::State::default(),
            pbs_tree: pbs_tree::State::default(),
            queue: crate::task_queue::State::new(crate::task_queue::Filter::All),
            records: crate::increment_records::State::default(),
            search: search::State::default(),
            tree_filter: tree::Filter::default(),
            ribbon: Default::default(),
        }
    }
}

/// Split below the entire workbench first. The queue keeps its width when the
/// inspector appears and offers three 30-point rows at standard density.
/// Tab strip + controls + column labels + three 30-point rows, including dividers.
const TREE_WIDTH: f32 = 248.0;
fn tree_fraction(width: f32) -> f32 {
    (TREE_WIDTH / width.max(1.)).clamp(0.14, 0.34)
}

fn queue_fraction(height: f32, expanded: bool) -> f32 {
    if expanded {
        0.38
    } else {
        1.0 - (192.0 / height.max(1.0)).clamp(0.16, 0.48)
    }
}

fn build_dock(
    vis: DockVisibility,
    split: bool,
    expanded: bool,
    size: egui::Vec2,
) -> DockState<Pane> {
    let mut dock = DockState::new(vec![Pane::View3d]);
    let surface = dock.main_surface_mut();
    let mut center = NodeIndex::root();
    if vis.bottom {
        let mut tabs = vec![
            Pane::TaskQueue,
            Pane::Jobs,
            Pane::Logs,
            Pane::IncrementRecords,
        ];
        if !split {
            tabs.push(Pane::CommandLine);
        }
        let fraction = queue_fraction(size.y, expanded);
        let [top, bottom] = surface.split_below(center, fraction, tabs);
        center = top;
        if split {
            surface.split_left(bottom, 0.34, vec![Pane::CommandLine]);
        }
    }
    let mut width = size.x.max(1.);
    if vis.left {
        let fraction = tree_fraction(width);
        center = surface.split_left(
            center,
            fraction,
            vec![
                Pane::ModelTree,
                Pane::RoomTree,
                Pane::PbsTree,
                Pane::Spooling,
            ],
        )[0];
        width *= 1.0 - fraction;
    }
    if vis.right {
        surface.split_right(center, inspector_fraction(width), inspector_tabs());
    }
    dock
}

fn inspector_tabs() -> Vec<Pane> {
    vec![Pane::Properties, Pane::Room, Pane::VirtualHoles]
}

fn inspector_fraction(width: f32) -> f32 {
    1.0 - (286. / width.max(1.)).clamp(0.16, 0.40)
}

impl WorkbenchState {
    pub fn with_tools(prefs: ribbon::Preferences) -> Self {
        Self {
            ribbon: ribbon::State::new(prefs),
            ..Default::default()
        }
    }

    /// Automatic selection changes must not reset a dragged separator, the
    /// current browser tab, a detached pane or the command line split.
    // 只调整仍处于默认位置的分隔条。独立窗口、拖过的分隔条和用户重排的页签保留原位。
    fn resize_dock(&mut self, size: egui::Vec2) {
        let previous = std::mem::replace(&mut self.dock_size, size);
        if previous == egui::Vec2::ZERO {
            self.rebuild();
            return;
        }
        if (previous.y - size.y).abs() > 0.5
            && self.vis.bottom
            && let egui_dock::Node::Vertical(split) =
                &mut self.dock.main_surface_mut()[NodeIndex::root()]
            && (split.fraction - queue_fraction(previous.y, self.expanded_queue)).abs() < 0.003
        {
            split.fraction = queue_fraction(size.y, self.expanded_queue);
        }
        if (previous.x - size.x).abs() <= 0.5 {
            return;
        }
        let (mut old_width, mut width) = (previous.x, size.x);
        let top = if self.vis.bottom {
            NodeIndex::root().left()
        } else {
            NodeIndex::root()
        };
        if self.vis.left {
            if !matches!(self.dock.find_main_surface_tab(&Pane::ModelTree), Some((node, _)) if node == top.left())
            {
                return;
            }
            let egui_dock::Node::Horizontal(split) = &mut self.dock.main_surface_mut()[top] else {
                return;
            };
            old_width *= 1. - split.fraction;
            if (split.fraction - tree_fraction(previous.x)).abs() < 0.003 {
                split.fraction = tree_fraction(size.x);
            }
            width *= 1. - split.fraction;
        }
        let center = if self.vis.left { top.right() } else { top };
        if self.vis.right
            && let Some((node, _)) = self.dock.find_main_surface_tab(&Pane::Properties)
            && node == center.right()
            && let egui_dock::Node::Horizontal(split) = &mut self.dock.main_surface_mut()[center]
            && (split.fraction - inspector_fraction(old_width)).abs() < 0.003
        {
            split.fraction = inspector_fraction(width);
        }
    }

    fn sync_properties(&mut self, primary: Option<aios_core::RefU64>) {
        if self.last_selection == primary {
            return;
        }
        self.last_selection = primary;
        if primary.is_some() && !self.vis.right {
            if let Some((node, _)) = self.dock.find_main_surface_tab(&Pane::View3d) {
                let mut width = self.dock_size.x;
                if let Some(parent) = node.parent()
                    && let egui_dock::Node::Horizontal(split) = &self.dock.main_surface()[parent]
                {
                    width *= if node.is_left() {
                        split.fraction
                    } else {
                        1. - split.fraction
                    };
                }
                self.dock.main_surface_mut().split_right(
                    node,
                    inspector_fraction(width),
                    inspector_tabs(),
                );
                self.vis.right = true;
                self.auto_properties = true;
            }
        } else if primary.is_none() && self.auto_properties {
            if self.is_pane_active(Pane::Properties) {
                for pane in inspector_tabs() {
                    if let Some(path) = self.dock.find_tab(&pane) {
                        self.dock.remove_tab(path);
                    }
                }
                self.vis.right = false;
            }
            self.auto_properties = false;
        }
    }

    fn rebuild(&mut self) {
        let active: Vec<_> = self
            .dock
            .iter_all_tabs()
            .filter_map(|(_, pane)| self.is_pane_active(*pane).then_some(*pane))
            .collect();
        self.dock = build_dock(
            self.vis,
            self.split_command,
            self.expanded_queue,
            self.dock_size,
        );
        for pane in active {
            if let Some(path) = self.dock.find_tab(&pane) {
                let _ = self.dock.set_active_tab(path);
            }
        }
    }

    pub fn end_tree_filter(&mut self) {
        self.tree_filter = tree::Filter::default();
    }

    pub fn reveal_task(&mut self, task_id: String) {
        self.focus(Pane::TaskQueue);
        self.queue.reveal(task_id);
    }

    pub fn toggle_command_split(&mut self) {
        self.split_command = !self.split_command;
        self.vis.bottom = true;
        self.rebuild();
        self.focus(Pane::TaskQueue);
    }

    pub fn toggle_queue_height(&mut self) {
        self.expanded_queue = !self.expanded_queue;
        if let egui_dock::Node::Vertical(split) =
            &mut self.dock.main_surface_mut()[NodeIndex::root()]
        {
            split.fraction = queue_fraction(self.dock_size.y, self.expanded_queue);
        }
    }

    /// 把某个常驻视图切到前台。
    ///
    /// 「确认执行」按下之后要能自己跳到任务队列——按完一个不可撤销的按钮还得自己
    /// 去找页签，等于没说清进度在哪看（ADR-0011）。找不到那个视图就什么也不做：
    /// 用户可以把页签拖走，那是他的布局。
    pub fn focus(&mut self, pane: Pane) {
        if dock_side_of(pane) == Some(DockSide::Right) {
            self.auto_properties = false;
        }
        // 目标所在的 dock 被收起时先展开它：否则「确认后跳到任务队列」这类跳转
        // 在收起态下会静默落空（find_tab 找不到那一页）。
        if let Some(side) = dock_side_of(pane) {
            if !self.vis.get(side) {
                self.set_dock_visible(side, true);
            }
        }
        if let Some(path) = self.dock.find_tab(&pane) {
            let _ = self.dock.set_active_tab(path);
        }
    }

    /// 此刻有焦点的那一格里激活的页签——导航历史记的「界面」就是它。
    ///
    /// 没有任何一格拿过焦点（刚启动、还没点过 dock）时为 `None`；回放时 `None`
    /// 就不动页签。
    pub fn active_pane(&mut self) -> Option<Pane> {
        self.dock.find_active_focused().map(|(_, pane)| *pane)
    }

    /// 这个视图此刻是不是它所在那一格里激活的页签（画在前台）。与 [`Self::active_pane`] 不同：
    /// 那个说的是整个 dock 里拿焦点的那一格，这个问的是某一格里谁在前。房间树的外部选中联动只在
    /// 它在前台时做（plant3d-web 同口径：页签不在前台不拉数据、不动树）。页签被拖走了就是 `false`。
    pub fn is_pane_active(&self, pane: Pane) -> bool {
        let Some(path) = self.dock.find_tab(&pane) else {
            return false;
        };
        self.dock
            .get_surface(path.surface)
            .and_then(|surface| surface[path.node].get_leaf())
            .is_some_and(|leaf| leaf.active == path.tab)
    }

    /// 收 / 展某一侧 dock。dock 布局属于界面自身，宿主收到 `Cmd::ToggleDock` 后
    /// 转手到这里（与 `focus` 同一路）。
    pub fn toggle_dock(&mut self, side: DockSide) {
        self.set_dock_visible(side, !self.vis.get(side));
    }

    fn set_dock_visible(&mut self, side: DockSide, on: bool) {
        if self.vis.get(side) == on {
            return;
        }
        self.vis.set(side, on);
        if side == DockSide::Right {
            self.auto_properties = false;
        }
        self.rebuild();
    }

    /// 复活死信的请求没发出去。成功那一半队列面板自己按快照收口，只有失败要宿主
    /// 说一声——否则那枚按钮会一直灰着等一个永远不会来的变化。
    pub fn queue_retry_failed(&mut self, root_refno: &str) {
        self.queue.retry_failed(root_refno);
    }
}

/// 画一帧主工作台。用嵌套面板而不是手算高度：dock 会把分配给它的空间吃满，
/// 手算的话状态栏会被挤没。
pub fn show(
    ui: &mut egui::Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    queue: &crate::task_queue::Vm,
    state: &mut WorkbenchState,
) -> Vec<Cmd> {
    let mut cmds = Vec::new();
    let area = ui.available_size()
        - egui::vec2(
            0.,
            d.title_bar_h() + state.ribbon.height(d) + d.status_bar_h() + 3.,
        );
    state.resize_dock(area / d.scale());
    state.sync_properties(vm.selection.primary());
    state
        .queue
        .set_dock(state.split_command, state.expanded_queue);
    state.ribbon.shortcuts(ui);
    if !egui::Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.top_modal_layer().is_none())
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
    {
        state.focus(Pane::ModelTree);
        state.tree_filter.summon();
    }
    if state.tree_filter.open && !state.is_pane_active(Pane::ModelTree) {
        state.end_tree_filter();
        cmds.push(Cmd::FilterTree(String::new()));
    }
    let vis = state.vis;

    // 外壳高度都 +1，给栏边的 1px hairline 留位。
    egui::Panel::top("wb-title")
        .exact_size(d.title_bar_h() + 1.0)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            chrome::title_bar(ui, t, d, vm, vis, &mut state.search, &mut cmds)
        });
    egui::Panel::top("wb-command")
        .exact_size(state.ribbon.height(d) + 1.0)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            chrome::command_bar(ui, t, d, vm, &mut state.ribbon, &mut cmds)
        });
    egui::Panel::bottom("wb-status")
        .exact_size(d.status_bar_h() + 1.0)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| chrome::status_bar(ui, t, d, vm));
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            let style = panes::dock_style(ui, t, d);
            let WorkbenchState {
                dock,
                vis: _,
                command,
                room_tree: room_tree_state,
                tree_filter,
                pbs_tree: pbs_tree_state,
                queue: queue_state,
                records: records_state,
                ..
            } = state;
            let mut viewer = panes::Viewer {
                t,
                d,
                vm,
                queue,
                command,
                room_tree: room_tree_state,
                tree_filter,
                pbs_tree: pbs_tree_state,
                queue_state,
                records_state,
                cmds: &mut cmds,
            };
            DockArea::new(dock)
                .style(style)
                .show_close_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut viewer);
        });
    // 房间树「加载模型」超过阈值的确认框是窗口级的：页签切走了它也得在，不能跟着面板画。
    state.ribbon.palette(ui, t, d, vm, &mut cmds);
    room_tree::confirm_dialog(ui.ctx(), t, d, vm, &mut cmds);
    pbs_tree::confirm_dialog(ui.ctx(), t, d, vm, &mut cmds);

    cmds
}

/// 无头渲染测试用：把 `draw` 真画几帧，按绘制顺序收出画了哪些字——行上标没标什么、顶上写没写提示，
/// 只有画一遍才验得了。
#[test]
fn resizing_keeps_default_sidebars_readable_and_preserves_manual_splits() {
    let mut state = WorkbenchState::default();
    state.vis.right = true;
    state.resize_dock(egui::vec2(1600., 700.));
    state.resize_dock(egui::vec2(1366., 660.));
    let top = NodeIndex::root().left();
    let egui_dock::Node::Horizontal(tree) = &state.dock.main_surface()[top] else {
        panic!()
    };
    assert!((1366. * tree.fraction - TREE_WIDTH).abs() < 0.1);
    let egui_dock::Node::Horizontal(right) = &state.dock.main_surface()[top.right()] else {
        panic!()
    };
    assert!(((1366. - TREE_WIDTH) * (1. - right.fraction) - 286.).abs() < 0.1);
    for (node, fraction) in [(top, 0.25), (top.right(), 0.66)] {
        let egui_dock::Node::Horizontal(split) = &mut state.dock.main_surface_mut()[node] else {
            panic!()
        };
        split.fraction = fraction;
    }
    state.resize_dock(egui::vec2(1280., 570.));
    for (node, fraction) in [(top, 0.25), (top.right(), 0.66)] {
        let egui_dock::Node::Horizontal(split) = &state.dock.main_surface()[node] else {
            panic!()
        };
        assert_eq!(split.fraction, fraction);
    }
}

#[cfg(test)]
fn painted_text(mut draw: impl FnMut(&mut egui::Ui)) -> String {
    fn collect(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(text) => {
                out.push_str(text.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, out);
                }
            }
            _ => {}
        }
    }

    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 900.0));
    let mut text = String::new();
    // 头一帧字体还没加载，`ui.label` 落成空 galley；多跑几帧再取文字。
    for _ in 0..3 {
        ctx.begin_pass(egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        });
        egui::Area::new(egui::Id::unique("workbench-paint-test"))
            .fixed_pos(screen.min)
            .show(&ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.set_max_size(screen.size());
                draw(ui);
            });
        let mut output = ctx.end_pass();
        // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
        output.textures_delta.clear();
        text.clear();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut text);
        }
    }
    text
}
