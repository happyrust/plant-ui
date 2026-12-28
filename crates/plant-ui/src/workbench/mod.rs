//! 主工作台 S1：外壳（标题栏 / 命令栏 / 状态栏）+ 四个 dock 常驻视图。
//!
//! 纯绘制：输入 &WorkbenchVm 与外壳状态，输出 Vec<Cmd>；
//! 不认识数据库、不认识 Bevy。三维视口对本层只是一个 TextureId（M1-5 前用占位）。

pub mod chrome;
pub mod command_line;
mod display_guide;
pub mod jobs;
pub mod logs;
pub mod panes;
pub mod pbs_tree;
mod picking;
mod measure_ui;
mod placement;
pub mod props;
pub mod ribbon;
pub mod room;
mod room_range;
pub mod room_tree;
pub mod search;
mod selection_toolbar;
pub mod spooling;
pub mod tree;
pub mod view3d;
pub mod viewcube;
mod workspace;
pub use placement::{LayoutAction, LayoutPreset, view_region};
use placement::{
    current_layout, floating_pane, layout_action, panel_dragging, panel_obstacles,
    publish_view_region, take_selection_mode,
};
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
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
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
        Pane::ModelTree | Pane::SpatialQuery | Pane::RoomTree | Pane::PbsTree | Pane::Spooling => {
            Some(DockSide::Left)
        }
        // 虚拟孔洞与属性 / 房间同一格页签：都是「选中一条记录看详情」的右侧面板。
        Pane::Properties | Pane::Room | Pane::VirtualHoles | Pane::SupportCalculation => Some(DockSide::Right),
        Pane::CommandLine | Pane::Logs | Pane::TaskQueue | Pane::Jobs | Pane::IncrementRecords | Pane::History => {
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
    initial_focus: Option<Pane>,
    panels: Option<placement::Panels>,
    panel_session: placement::Session,
    classic: bool,
    dock: DockState<Pane>,
    // Narrow windows and focus mode draw a temporary layout. The normal tree keeps
    // its split ratios, dragged tabs and floating windows throughout the round trip.
    transient: Option<(DockVisibility, DockState<Pane>, egui::Vec2)>,
    narrow_side: DockSide,
    short_panel: Option<DockSide>,
    short_focus: Option<Pane>,
    follow_queue: bool,
    manual_splits: [Option<f32>; 3],
    vis: DockVisibility,
    auto_properties: bool,
    last_selection: Option<aios_core::RefU64>,
    split_command: bool,
    expanded_queue: bool,
    // 仅增量筛选临时放大，离开该页签时恢复原始底栏。
    auto_expanded_records: bool,
    // Window size at the time of the last deliberate layout change.
    dock_size: egui::Vec2,
    command: command_line::State,
    room_tree: room_tree::State,
    spatial: room_range::Form,
    pbs_tree: pbs_tree::State,
    queue: crate::task_queue::State,
    records: crate::increment_records::State,
    search: search::State,
    tree_filter: tree::Filter,
    saved_filter: Option<tree::Filter>,
    ribbon: ribbon::State,
    profile: workspace::Profile,
}

impl Default for WorkbenchState {
    fn default() -> Self {
        let vis = DockVisibility::default();
        Self {
            initial_focus: None,
            panels: None,
            panel_session: placement::Session::default(),
            classic: false,
            dock: build_dock(vis, false, false, egui::vec2(1366., 660.)),
            transient: None,
            narrow_side: DockSide::Left,
            short_panel: None,
            short_focus: None,
            follow_queue: true,
            manual_splits: [None; 3],
            auto_properties: false,
            last_selection: None,
            split_command: false,
            expanded_queue: false,
            auto_expanded_records: false,
            dock_size: egui::Vec2::ZERO,
            vis,
            command: command_line::State::default(),
            room_tree: room_tree::State::default(),
            spatial: room_range::Form::default(),
            pbs_tree: pbs_tree::State::default(),
            queue: crate::task_queue::State::new(crate::task_queue::Filter::All),
            records: crate::increment_records::State::default(),
            search: search::State::default(),
            tree_filter: tree::Filter::default(),
            saved_filter: None,
            ribbon: Default::default(),
            profile: Default::default(),
        }
    }
}

/// Split below the entire workbench first. The queue keeps its width when the
/// inspector appears and offers three 30-point rows at standard density.
/// Tab strip + controls + column labels + three 30-point rows, including dividers.
const TREE_WIDTH: f32 = 248.0;
fn tree_fraction(width: f32) -> f32 {
    (TREE_WIDTH / width.max(1.)).clamp(0.14, 0.48)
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
            Pane::History,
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
                Pane::SpatialQuery,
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
    vec![Pane::Properties, Pane::Room, Pane::VirtualHoles, Pane::SupportCalculation]
}

fn inspector_fraction(width: f32) -> f32 {
    1.0 - (286. / width.max(1.)).clamp(0.16, 0.52)
}

fn tab_active(dock: &DockState<Pane>, pane: Pane) -> bool {
    let Some(path) = dock.find_tab(&pane) else {
        return false;
    };
    dock.get_surface(path.surface)
        .and_then(|surface| surface[path.node].get_leaf())
        .is_some_and(|leaf| leaf.active == path.tab)
}

fn sync_tabs(from: &DockState<Pane>, to: &mut DockState<Pane>) {
    for (_, &pane) in from.iter_all_tabs() {
        if tab_active(from, pane)
            && let Some(path) = to.find_tab(&pane)
        {
            let _ = to.set_active_tab(path);
        }
    }
}

fn resize_layout(
    dock: &mut DockState<Pane>,
    vis: DockVisibility,
    previous: egui::Vec2,
    size: egui::Vec2,
    expanded: bool,
) {
    if (previous.y - size.y).abs() > 0.5
        && vis.bottom
        && let egui_dock::Node::Vertical(split) = &mut dock.main_surface_mut()[NodeIndex::root()]
        && (split.fraction - queue_fraction(previous.y, expanded)).abs() < 0.003
    {
        split.fraction = queue_fraction(size.y, expanded);
    }
    if (previous.x - size.x).abs() <= 0.5 {
        return;
    }
    let (mut old_width, mut width) = (previous.x, size.x);
    let top = if vis.bottom {
        NodeIndex::root().left()
    } else {
        NodeIndex::root()
    };
    if vis.left {
        if !matches!(dock.find_main_surface_tab(&Pane::ModelTree), Some((node, _)) if node == top.left())
        {
            return;
        }
        let egui_dock::Node::Horizontal(split) = &mut dock.main_surface_mut()[top] else {
            return;
        };
        old_width *= 1. - split.fraction;
        if (split.fraction - tree_fraction(previous.x)).abs() < 0.003 {
            split.fraction = tree_fraction(size.x);
        }
        width *= 1. - split.fraction;
    }
    let center = if vis.left { top.right() } else { top };
    if vis.right
        && let Some((node, _)) = dock.find_main_surface_tab(&Pane::Properties)
        && node == center.right()
        && let egui_dock::Node::Horizontal(split) = &mut dock.main_surface_mut()[center]
        && (split.fraction - inspector_fraction(old_width)).abs() < 0.003
    {
        split.fraction = inspector_fraction(width);
    }
}

// Only inspect a split if it is still in the standard position. A rearranged
// dock may use these nodes for completely different panes.
fn normal_splits(
    dock: &mut DockState<Pane>,
    vis: DockVisibility,
    mut visit: impl FnMut(usize, &mut f32),
) {
    use egui_dock::Node;
    let root = NodeIndex::root();
    let top = if vis.bottom {
        if let Node::Vertical(split) = &mut dock.main_surface_mut()[root] {
            visit(2, &mut split.fraction);
        } else {
            return;
        }
        root.left()
    } else {
        root
    };
    let center = if vis.left {
        if !matches!(dock.find_main_surface_tab(&Pane::ModelTree), Some((node, _)) if node == top.left())
        {
            return;
        }
        if let Node::Horizontal(split) = &mut dock.main_surface_mut()[top] {
            visit(0, &mut split.fraction);
        } else {
            return;
        }
        top.right()
    } else {
        top
    };
    if vis.right
        && matches!(dock.find_main_surface_tab(&Pane::Properties), Some((node, _)) if node == center.right())
        && let Node::Horizontal(split) = &mut dock.main_surface_mut()[center]
    {
        visit(1, &mut split.fraction);
    }
}

impl WorkbenchVm {
    fn selected_increment_node(&self) -> Option<aios_core::RefU64> {
        if self.selection.len() == 1
            && self.selection_noun.as_deref().is_some_and(|n| !n.trim().is_empty())
        {
            self.selection.primary().filter(|r| r.is_valid())
        } else {
            None
        }
    }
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
    fn visible(&self) -> DockVisibility {
        self.transient.as_ref().map_or(self.vis, |(vis, _, _)| *vis)
    }

    fn displayed_dock(&self) -> &DockState<Pane> {
        self.transient
            .as_ref()
            .map_or(&self.dock, |(_, dock, _)| dock)
    }

    fn fit_window(&mut self, size: egui::Vec2) {
        let short = size.y < 390. && size.x < 900.;
        if self.ribbon.short() != short {
            self.short_panel = None;
            self.short_focus = None;
            self.transient = None;
            self.ribbon.fit_height(short);
        }
    }

    fn prepare_layout(&mut self, size: egui::Vec2) {
        let mut visible = self.vis;
        let narrow = size.x < 900.;
        if self.ribbon.short() {
            let panel = self.short_panel.filter(|_| !self.ribbon.focused());
            visible = DockVisibility {
                left: panel == Some(DockSide::Left),
                right: panel == Some(DockSide::Right),
                bottom: panel == Some(DockSide::Bottom),
            };
        } else if narrow && self.ribbon.focused() {
            visible.left = false;
            visible.right = false;
        } else if narrow && visible.left && visible.right {
            visible.left = self.narrow_side == DockSide::Left;
            visible.right = !visible.left;
        }
        if self.panels.is_some() {
            visible.left = false;
            visible.right = false;
        }
        if self.ribbon.focused() || (!self.ribbon.short() && size.y < 390. && self.follow_queue) {
            visible.bottom = false;
        }
        if visible == self.vis && !narrow && size.y >= 390. {
            self.transient = None;
            return;
        }
        if let Some((previous, dock, old_size)) = &mut self.transient
            && *previous == visible
            && (old_size.x < 900.) == narrow
        {
            resize_layout(dock, visible, *old_size, size, self.expanded_queue);
            *old_size = size;
            return;
        }
        let mut dock = if narrow {
            build_dock(visible, self.split_command, self.expanded_queue, size)
        } else {
            let mut dock = self.dock.clone();
            if !visible.bottom {
                for pane in [
                    Pane::TaskQueue,
                    Pane::Jobs,
                    Pane::Logs,
                    Pane::IncrementRecords,
                    Pane::History,
                    Pane::CommandLine,
                ] {
                    if let Some(path) = dock.find_tab(&pane) {
                        dock.remove_tab(path);
                    }
                }
            }
            dock
        };
        sync_tabs(&self.dock, &mut dock);
        if let Some(pane) = self.short_focus
            && let Some(path) = dock.find_tab(&pane)
        {
            let _ = dock.set_active_tab(path);
        }
        self.transient = Some((visible, dock, size));
    }

    fn resize_dock(&mut self, size: egui::Vec2) {
        let previous = std::mem::replace(&mut self.dock_size, size);
        if previous == egui::Vec2::ZERO {
            self.rebuild();
            return;
        }
        resize_layout(
            &mut self.dock,
            self.vis,
            previous,
            size,
            self.expanded_queue,
        );
    }

    fn sync_properties(&mut self, primary: Option<aios_core::RefU64>) {
        if self.panels.is_some() || self.last_selection == primary {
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
                    self.manual_splits[1].unwrap_or_else(|| inspector_fraction(width)),
                    inspector_tabs(),
                );
                self.transient = None;
                self.vis.right = true;
                self.auto_properties = true;
            }
        } else if primary.is_none() && self.auto_properties {
            if tab_active(&self.dock, Pane::Properties) {
                for pane in inspector_tabs() {
                    if let Some(path) = self.dock.find_tab(&pane) {
                        self.dock.remove_tab(path);
                    }
                }
                self.transient = None;
                self.vis.right = false;
            }
            self.auto_properties = false;
        }
    }

    fn rebuild(&mut self) {
        self.transient = None;
        let mut dock = build_dock(
            self.vis,
            self.split_command,
            self.expanded_queue,
            self.dock_size,
        );
        normal_splits(&mut dock, self.vis, |index, fraction| {
            if let Some(saved) = self.manual_splits[index] {
                *fraction = saved;
            }
        });
        sync_tabs(&self.dock, &mut dock);
        self.dock = dock;
    }

    pub fn reset_layout(&mut self) {
        if self.panels.is_some() {
            self.use_preset(LayoutPreset::default(), true);
            return;
        }
        self.vis = DockVisibility {
            right: self.last_selection.is_some(),
            ..Default::default()
        };
        self.auto_properties = self.vis.right;
        self.narrow_side = DockSide::Left;
        self.short_panel = None;
        self.short_focus = None;
        self.manual_splits = [None; 3];
        self.split_command = false;
        self.expanded_queue = false;
        self.auto_expanded_records = false;
        self.follow_queue = true;
        self.ribbon.set_focused(false);
        self.transient = None;
        self.dock = build_dock(self.vis, false, false, self.dock_size);
    }

    pub fn toggle_focus(&mut self) {
        self.ribbon.set_focused(!self.ribbon.focused());
        self.transient = None;
    }

    pub fn suspend_tree_filter(&mut self) {
        if self.saved_filter.is_none() {
            self.saved_filter = Some(self.tree_filter.suspend());
        }
    }

    pub fn finish_tree_location(&mut self, restore: bool) {
        if let Some(saved) = self.saved_filter.take() && restore {
            self.tree_filter = saved;
            self.focus(Pane::ModelTree);
        }
    }

    pub fn release_filter_isolation(&mut self) {
        self.tree_filter.release_isolation();
        if let Some(saved) = &mut self.saved_filter {
            saved.release_isolation();
        }
    }

    pub fn end_tree_filter(&mut self) {
        self.tree_filter = tree::Filter::default();
    }

    /// 显式打开筛选才切换底栏。普通点选不抢走当前页签。
    pub fn view_node_changes(&mut self, refno: aios_core::RefU64, noun: &str, name: &str, dbnum: Option<u32>) {
        self.focus(Pane::IncrementRecords);
        self.records.open_node(refno, noun, name, dbnum);
    }

    pub fn reset_increment_records(&mut self) {
        self.records = Default::default();
    }

    pub fn reveal_task(&mut self, task_id: String) {
        self.focus(Pane::TaskQueue);
        self.queue.reveal(task_id);
    }

    pub fn toggle_command_split(&mut self) {
        self.follow_queue = false;
        self.split_command = !self.split_command;
        self.vis.bottom = true;
        self.rebuild();
        self.focus(Pane::TaskQueue);
    }

    // 只调整标准位置的底栏。保留手动分隔条、浮动记录窗口和任务队列的展开选择。
    fn fit_record_list(&mut self, has_rows: bool) {
        if self.manual_splits[2].is_some() {
            self.auto_expanded_records = false;
            return;
        }
        let bottom = NodeIndex::root().right();
        let records_node = if self.split_command {
            bottom.right()
        } else {
            bottom
        };
        let fit = has_rows
            && self.vis.bottom
            && tab_active(&self.dock, Pane::IncrementRecords)
            && matches!(self.dock.find_main_surface_tab(&Pane::IncrementRecords), Some((node, _)) if node == records_node);
        if fit == self.expanded_queue || (self.expanded_queue && !self.auto_expanded_records) {
            return;
        }
        self.set_queue_height(fit);
        self.auto_expanded_records = fit;
    }

    pub fn toggle_queue_height(&mut self) {
        self.auto_expanded_records = false;
        self.set_queue_height(!self.expanded_queue);
    }

    fn set_queue_height(&mut self, expanded: bool) {
        self.transient = None;
        self.manual_splits[2] = None;
        self.follow_queue = false;
        self.expanded_queue = expanded;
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
        if !self.profile.initialized() {
            self.initial_focus = Some(pane);
        }
        if self.focus_panel(pane) {
            return;
        }
        self.panel_session.clear_focus();
        if self.ribbon.short() {
            self.ribbon.set_focused(false);
            self.short_panel = dock_side_of(pane);
            self.short_focus = Some(pane);
            self.transient = None;
            return;
        }
        if dock_side_of(pane) == Some(DockSide::Right) {
            self.auto_properties = false;
        }
        // 目标所在的 dock 被收起时先展开它：否则「确认后跳到任务队列」这类跳转
        // 在收起态下会静默落空（find_tab 找不到那一页）。
        if let Some(side) = dock_side_of(pane) {
            self.reveal_side(side);
            if !self.vis.get(side) {
                self.set_dock_visible(side, true);
            }
        }
        if let Some(path) = self.dock.find_tab(&pane) {
            let _ = self.dock.set_active_tab(path);
        }
        if let Some((_, dock, _)) = &mut self.transient
            && let Some(path) = dock.find_tab(&pane)
        {
            let _ = dock.set_active_tab(path);
        }
    }

    /// 此刻有焦点的那一格里激活的页签——导航历史记的「界面」就是它。
    ///
    /// 没有任何一格拿过焦点（刚启动、还没点过 dock）时为 `None`；回放时 `None`
    /// 就不动页签。
    pub fn active_pane(&mut self) -> Option<Pane> {
        if let Some(pane) = self.focused_panel() {
            return Some(pane);
        }
        let dock = self
            .transient
            .as_mut()
            .map_or(&mut self.dock, |(_, dock, _)| dock);
        dock.find_active_focused().map(|(_, pane)| *pane)
    }

    pub fn is_pane_active(&self, pane: Pane) -> bool {
        self.panel_active(pane)
            .unwrap_or_else(|| tab_active(self.displayed_dock(), pane))
    }

    fn reveal_side(&mut self, side: DockSide) {
        if side == DockSide::Bottom {
            self.follow_queue = false;
            self.ribbon.set_focused(false);
        } else {
            self.narrow_side = side;
            // An explicit side-panel request (including Ctrl+F) leaves narrow focus.
            if self
                .transient
                .as_ref()
                .is_some_and(|(_, _, size)| size.x < 900.)
            {
                self.ribbon.set_focused(false);
            }
        }
        if !self.visible().get(side) {
            self.transient = None;
        }
    }

    pub fn toggle_dock(&mut self, side: DockSide) {
        if self.toggle_panel(side) {
            return;
        }
        let on = !self.visible().get(side);
        if self.ribbon.short() {
            self.ribbon.set_focused(false);
            self.short_panel = on.then_some(side);
            self.short_focus = None;
            self.transient = None;
            return;
        }
        if on {
            self.reveal_side(side);
        } else if side == DockSide::Bottom {
            self.follow_queue = false;
        }
        if side == DockSide::Right {
            self.auto_properties = false;
        }
        self.set_dock_visible(side, on);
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
    state.restore_workspace(ui, vm);
    state.fit_window(ui.available_size() / d.scale());
    state.prepare_panels(ui.ctx(), ui.available_width() / d.scale(), vm);
    if let Some(pane) = state.initial_focus.take() {
        state.focus(pane);
    }
    state.ribbon.sync_layout(ui.ctx());
    let palette = if state.classic {
        *t
    } else {
        chrome::workbench_tokens(t)
    };
    let t = &palette;
    if ui.data(|m| {
        m.get_temp::<bool>(egui::Id::unique("wb-select"))
            .unwrap_or(false)
    }) {
        if vm.measuring {
            cmds.push(Cmd::Model(crate::ModelAction::ToggleMeasure));
        }
        if vm.room_range.picking.is_some() {
            cmds.push(Cmd::Spatial(crate::room_range::Action::Pick(None)));
        }
    }
    use crate::settings::shortcuts::{Action, composing};
    let keys = &vm.shortcuts;
    let shortcuts = ui.is_enabled()
        && !vm.shortcuts_blocked
        && !composing(ui.ctx())
        && ui.memory(|m| m.top_modal_layer().is_none())
        && !egui::Popup::is_any_open(ui.ctx());
    if shortcuts {
        state.ribbon.shortcuts(ui, keys);
        if !ui.ctx().text_edit_focused() && keys.consume(ui.ctx(), Action::FocusMode) {
            state.toggle_focus();
        }
    }
    if state.follow_queue {
        if state.vis.bottom && !tab_active(&state.dock, Pane::TaskQueue) {
            state.follow_queue = false;
        } else {
            state.set_dock_visible(
                DockSide::Bottom,
                vm.data_source_ok
                    && vm.background_monitoring
                    && vm.queue.known
                    && !vm.queue.unavailable
                    && vm.queue.active > 0,
            );
        }
    }
    let area = ui.available_size()
        - egui::vec2(
            0.,
            d.title_bar_h() + state.ribbon.height(d) + d.status_bar_h() + 3.,
        );
    let size = (area / d.scale()).max(egui::vec2(1., 1.));
    state.resize_dock(size.max(egui::vec2(900., 390.)));
    state.sync_properties(vm.selection.primary());
    state.fit_record_list(state.records.wants_list_space(queue));
    state
        .queue
        .set_dock(state.split_command, state.expanded_queue);
    state
        .records
        .set_dock(vm.selected_increment_node(), state.expanded_queue);
    let editing = ui.ctx().text_edit_focused();
    let from_tree = state.tree_filter.project_query(ui);
    if shortcuts
        && (state.tree_filter.search_project
            || (!editing || from_tree.is_some() && keys.key(Action::Search).modifiers.command)
                && keys.consume(ui.ctx(), Action::Search))
    {
        state.search.summon(from_tree);
        state.tree_filter.search_project = false;
    }
    let open_tree = ui
        .ctx()
        .data_mut(|data| data.remove_temp::<bool>(egui::Id::unique("guide-tree")))
        .unwrap_or_default();
    if shortcuts && !editing && (open_tree || keys.consume(ui.ctx(), Action::Filter)) {
        state.focus(Pane::ModelTree);
        state.tree_filter.summon();
    }
    state.prepare_layout(size);
    // The dock may focus the auto-opened properties pane after a tree click.
    // Remember the input source until the next pointer action or tab switch.
    if !state.is_pane_active(Pane::ModelTree)
        || ui.input(|i| i.pointer.any_pressed() || i.key_pressed(egui::Key::Tab) || !i.focused)
    {
        ui.data_mut(|data| data.remove::<bool>(tree::selection_keys_id()));
    }
    if state.panels.is_none() && state.tree_filter.open && !state.is_pane_active(Pane::ModelTree) {
        state.end_tree_filter();
        cmds.push(Cmd::FilterTree(String::new(), tree::TreeScope::All));
    }
    let vis = state.visible();
    workbench_chrome(ui, t, d, vm, queue, state, &mut cmds, None);
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            let style = panes::dock_style(ui, t, d);
            let WorkbenchState {
                dock,
                transient,
                manual_splits,
                command,
                room_tree: room_tree_state,
                spatial,
                tree_filter,
                pbs_tree: pbs_tree_state,
                queue: queue_state,
                records: records_state,
                ..
            } = state;
            let modern = state.panels.is_some();
            let mut viewer = panes::Viewer {
                panels: &mut state.panels,
                panel_session: &mut state.panel_session,
                focus_mode: state.ribbon.focused(),
                t,
                d,
                vm,
                queue,
                command,
                room_tree: room_tree_state,
                spatial,
                tree_filter,
                pbs_tree: pbs_tree_state,
                queue_state,
                records_state,
                cmds: &mut cmds,
            };
            let temporary = transient.is_some();
            let shown = transient.as_mut().map_or(&mut *dock, |(_, dock, _)| dock);
            let mut before = [0.; 3];
            normal_splits(shown, vis, |i, fraction| before[i] = *fraction);
            if modern {
                for (_, leaf) in shown.iter_leaves_mut() {
                    leaf.tab_bar_hidden = leaf.tabs.as_slice() == [Pane::View3d];
                }
            }
            DockArea::new(shown)
                .hidable_tab_bars(modern)
                .draggable_tabs(!temporary)
                .style(style)
                .show_close_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut viewer);
            if !vis.bottom && ui.is_enabled() {
                viewer.hidden_records_target(ui);
            }
            if let Some((_, shown, _)) = transient {
                if !state.ribbon.short() {
                    sync_tabs(shown, dock);
                }
            } else {
                normal_splits(dock, vis, |i, fraction| {
                    if (before[i] - *fraction).abs() > f32::EPSILON {
                        manual_splits[i] = Some(*fraction);
                        if i == 2 {
                            state.follow_queue = false;
                        }
                    }
                });
            }
        });
    // 房间树「加载模型」超过阈值的确认框是窗口级的：页签切走了它也得在，不能跟着面板画。
    ui.data_mut(|m| m.remove::<bool>(egui::Id::unique("wb-select")));
    state.save_workspace(ui, vm);
    state.ribbon.palette(ui, t, d, vm, &mut cmds);
    state.tree_filter.other_editor =
        ui.ctx().text_edit_focused() && state.tree_filter.project_query(ui).is_none();
    room_tree::confirm_dialog(ui.ctx(), t, d, vm, &mut cmds);
    room_range::confirm(ui.ctx(), vm, &mut cmds);
    pbs_tree::confirm_dialog(ui.ctx(), t, d, vm, &mut cmds);

    cmds
}

/// Both work areas share the shell. History never mutates or persists the user's dock.
#[allow(clippy::too_many_arguments)]
fn workbench_chrome(
    ui: &mut egui::Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    queue: &crate::task_queue::Vm,
    state: &mut WorkbenchState,
    cmds: &mut Vec<Cmd>,
    mut history: Option<&mut crate::history::Studio>,
) -> Vec<crate::history::Action> {
    let mut actions = Vec::new();
    let chrome_vis = state.chrome_visibility();
    // 外壳高度都 +1，给栏边的 1px hairline 留位。
    egui::Panel::top("wb-title")
        .exact_size(d.title_bar_h() + 1.0)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            if history.is_some() {
                ui.disable();
                ui.set_opacity(1.);
            }
            chrome::title_bar(
                ui,
                t,
                d,
                vm,
                chrome_vis,
                state.ribbon.focused(),
                &mut state.search,
                queue,
                &mut state.queue,
                cmds,
            )
        });
    egui::Panel::top("wb-command")
        .exact_size(if history.is_some() {
            d.px(90.)
        } else {
            state.ribbon.height(d) + 1.0
        })
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            if let Some(studio) = history.as_deref_mut() {
                let r = ui.available_rect_before_wrap();
                let mut top = ui.new_child(egui::UiBuilder::new().max_rect(r));
                top.set_clip_rect(r.intersect(ui.clip_rect()));
                top.disable();
                top.set_opacity(1.);
                chrome::command_bar(&mut top, t, d, vm, &mut state.ribbon, cmds);
                let row =
                    egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - d.px(59.)), r.max);
                actions.extend(crate::history::ribbon(ui, row, studio));
            } else {
                chrome::command_bar(ui, t, d, vm, &mut state.ribbon, cmds)
            }
        });
    egui::Panel::bottom("wb-status")
        .exact_size(d.status_bar_h() + 1.0)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            if let Some(studio) = history.as_deref() {
                crate::history::footer(
                    ui,
                    ui.available_rect_before_wrap(),
                    studio,
                    vm.data_source_ok,
                );
            } else {
                chrome::status_bar(ui, t, d, vm, cmds);
            }
        });
    actions
}

/// The history pane, historical tree and viewport share one transient workspace.
/// History commands never reach the live workspace dispatcher.
pub fn show_history(
    ui: &mut egui::Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    queue: &crate::task_queue::Vm,
    state: &mut WorkbenchState,
    studio: &mut crate::history::Studio,
) -> Vec<crate::history::Action> {
    let palette = if state.classic {
        *t
    } else {
        chrome::workbench_tokens(t)
    };
    studio.inline.density = Some(d);
    studio.view.camera_seed = vm.camera_pose.filter(|_| !vm.scene_empty);
    let mut actions = workbench_chrome(
        ui,
        &palette,
        d,
        vm,
        queue,
        state,
        &mut Vec::new(),
        Some(studio),
    );
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| actions.extend(crate::history::show(ui, studio)));
    actions
}

#[test]
fn picking_a_new_element_keeps_the_narrow_split_while_the_inspector_is_open() {
    let mut state = WorkbenchState::default();
    state.resize_dock(egui::vec2(1366., 580.));
    state.sync_properties(Some(1_u64.into()));
    state.prepare_layout(egui::vec2(600., 410.));
    let (_, dock, _) = state.transient.as_mut().unwrap();
    let egui_dock::Node::Horizontal(split) = &mut dock.main_surface_mut()[NodeIndex::root().left()]
    else {
        panic!()
    };
    split.fraction = 0.32;
    state.sync_properties(Some(2_u64.into()));
    state.prepare_layout(egui::vec2(600., 410.));
    let egui_dock::Node::Horizontal(split) =
        &state.displayed_dock().main_surface()[NodeIndex::root().left()]
    else {
        panic!()
    };
    assert_eq!(split.fraction, 0.32);
}

#[test]
fn opening_node_changes_reveals_records_in_a_collapsed_dock() {
    let mut state = WorkbenchState::default();
    let size = egui::vec2(820., 410.);
    state.resize_dock(egui::vec2(900., 410.));
    state.set_dock_visible(DockSide::Bottom, false);
    state.toggle_focus();
    state.prepare_layout(size);
    state.view_node_changes(
        aios_core::RefU64::from_two_nums(24384, 103641),
        "SITE", "/A",
        Some(8000),
    );
    state.prepare_layout(size);
    assert!(state.is_pane_active(Pane::IncrementRecords));
    assert!(state.visible().bottom && !state.ribbon.focused() && !state.follow_queue);
    for expanded in [true, false] {
        state.toggle_queue_height();
        state.prepare_layout(size);
        assert_eq!(state.expanded_queue, expanded);
        assert!(state.is_pane_active(Pane::IncrementRecords));
        let egui_dock::Node::Vertical(split) =
            &state.displayed_dock().main_surface()[NodeIndex::root()]
        else {
            panic!("缺少增量记录底栏");
        };
        assert_eq!(split.fraction, queue_fraction(size.y, expanded));
    }
}

#[test]
fn fitting_changes_is_scoped_to_the_records_tab_and_respects_dragged_heights() {
    let mut state = WorkbenchState::default();
    state.resize_dock(egui::vec2(1366., 660.));
    state.focus(Pane::IncrementRecords);
    state.fit_record_list(false);
    assert!(!state.expanded_queue);
    for split in [false, true] {
        if split {
            state.toggle_command_split();
            state.focus(Pane::IncrementRecords);
        }
        state.fit_record_list(true);
        assert!(state.expanded_queue && state.auto_expanded_records);
        state.focus(Pane::TaskQueue);
        state.fit_record_list(true);
        assert!(!state.expanded_queue && !state.auto_expanded_records);
        state.focus(Pane::IncrementRecords);
    }
    state.manual_splits[2] = Some(0.65);
    state.rebuild();
    state.fit_record_list(true);
    assert_eq!(state.manual_splits[2], Some(0.65));
    assert!(!state.expanded_queue);
    state.toggle_queue_height();
    state.fit_record_list(false);
    assert!(state.expanded_queue && !state.auto_expanded_records);
}

#[test]
fn short_windows_show_one_requested_panel_and_restore_the_full_canvas_layout() {
    let mut state = WorkbenchState::default();
    let wide = egui::vec2(1366., 580.);
    state.resize_dock(wide);
    state.sync_properties(Some(1_u64.into()));
    let saved = state.vis;
    let small = egui::vec2(536., 328.);
    state.fit_window(small);
    state.prepare_layout(small);
    assert!(!state.visible().left && !state.visible().right && !state.visible().bottom);
    for (side, pane) in [
        (DockSide::Right, Pane::Properties),
        (DockSide::Bottom, Pane::TaskQueue),
        (DockSide::Left, Pane::ModelTree),
    ] {
        state.toggle_dock(side);
        state.prepare_layout(small);
        let v = state.visible();
        assert_eq!(
            [v.left, v.right, v.bottom]
                .into_iter()
                .filter(|v| *v)
                .count(),
            1
        );
        assert!(state.is_pane_active(pane));
    }
    state.toggle_dock(DockSide::Left);
    state.prepare_layout(small);
    assert!(!state.visible().left);
    state.focus(Pane::ModelTree);
    state.prepare_layout(small);
    assert!(state.visible().left);
    state.focus(Pane::Logs);
    state.prepare_layout(small);
    assert!(state.is_pane_active(Pane::Logs));
    state.fit_window(wide);
    state.prepare_layout(wide);
    assert_eq!(state.visible(), saved);
    assert!(!state.is_pane_active(Pane::Logs));
    assert!(state.transient.is_none());
}

#[test]
fn requesting_a_side_panel_reveals_it_even_in_narrow_focus() {
    let mut state = WorkbenchState::default();
    let size = egui::vec2(536., 410.);
    state.resize_dock(egui::vec2(900., 410.));
    state.toggle_focus();
    state.prepare_layout(size);
    state.focus(Pane::ModelTree);
    state.prepare_layout(size);
    assert!(state.is_pane_active(Pane::ModelTree));
    assert!(!state.ribbon.focused());
}

#[test]
fn narrow_layout_switches_one_side_and_restores_the_original_tabs_and_splits() {
    let mut state = WorkbenchState::default();
    state.vis.right = true;
    let initial = egui::vec2(1366., 583.);
    state.resize_dock(initial);
    state.focus(Pane::Room);
    state.focus(Pane::PbsTree);
    state.focus(Pane::Logs);
    let splits = [0.235, 0.69, 0.63];
    normal_splits(&mut state.dock, state.vis, |i, f| *f = splits[i]);
    for width in [768., 680., 640., 600., 536.] {
        let size = egui::vec2(width, 410.);
        state.resize_dock(size.max(egui::vec2(900., 390.)));
        state.prepare_layout(size);
        assert!(state.is_pane_active(Pane::PbsTree));
        assert!(!state.is_pane_active(Pane::Room));
    }
    state.toggle_dock(DockSide::Right);
    state.prepare_layout(egui::vec2(536., 410.));
    assert!(state.is_pane_active(Pane::Room));
    assert!(!state.is_pane_active(Pane::PbsTree));
    state.toggle_focus();
    state.prepare_layout(egui::vec2(536., 410.));
    assert!(state.is_pane_active(Pane::View3d));
    assert!(!state.visible().left && !state.visible().right && !state.visible().bottom);
    state.toggle_focus();
    state.prepare_layout(egui::vec2(536., 410.));
    assert!(state.is_pane_active(Pane::Room));
    state.toggle_focus();
    state.prepare_layout(initial);
    assert!(!state.visible().bottom);
    state.toggle_focus();
    state.resize_dock(initial);
    state.prepare_layout(initial);
    assert!(state.is_pane_active(Pane::PbsTree));
    assert!(state.is_pane_active(Pane::Room));
    assert!(state.is_pane_active(Pane::Logs));
    let mut restored = [0.; 3];
    normal_splits(&mut state.dock, state.vis, |i, f| restored[i] = *f);
    assert_eq!(splits, restored);
    state.reset_layout();
    assert!(state.is_pane_active(Pane::ModelTree));
    assert!(!state.visible().right);
    assert!(state.follow_queue);
}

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

/// 绘制多帧并按顺序收集文字，用于无头渲染测试。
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
