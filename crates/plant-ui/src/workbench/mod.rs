//! 主工作台 S1：外壳（标题栏 / 命令栏 / 状态栏）+ 四个 dock 常驻视图。
//!
//! 纯绘制：输入 &WorkbenchVm 与外壳状态，输出 Vec<Cmd>；
//! 不认识数据库、不认识 Bevy。三维视口对本层只是一个 TextureId（M1-5 前用占位）。

pub mod chrome;
pub mod command_line;
pub mod logs;
pub mod panes;
pub mod pbs_tree;
pub mod props;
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
            right: true,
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
        Pane::CommandLine | Pane::Logs | Pane::TaskQueue | Pane::IncrementRecords => {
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
    command: command_line::State,
    room_tree: room_tree::State,
    pbs_tree: pbs_tree::State,
    queue: crate::task_queue::State,
    records: crate::increment_records::State,
    search: search::State,
}

impl Default for WorkbenchState {
    fn default() -> Self {
        let vis = DockVisibility::default();
        Self {
            dock: build_dock(vis),
            vis,
            command: command_line::State::default(),
            room_tree: room_tree::State::default(),
            pbs_tree: pbs_tree::State::default(),
            queue: crate::task_queue::State::default(),
            records: crate::increment_records::State::default(),
            search: search::State::default(),
        }
    }
}

/// 按三侧可见性搭出 dock 布局。全可见时与设计稿一致：中央三维视图，左 19% 模型树，
/// 右侧属性 / 房间，底部命令行 40% + 日志 / 任务队列 60%（画板 S12 的页签分组）。
///
/// 收起某侧就是跳过那一刀，其余各刀比例不变——**收 / 展一次会回到这套默认比例，
/// 不保留用户手动拖过的分隔条**：egui_dock 0.20 没有「藏起整棵子树再原样放回」的
/// 原语，硬存硬恢复比重建更容易在层级里出错，这里选了可预期的重建。
fn build_dock(vis: DockVisibility) -> DockState<Pane> {
    let mut dock = DockState::new(vec![Pane::View3d]);
    {
        let surface = dock.main_surface_mut();
        let mut center = NodeIndex::root();
        if vis.left {
            // 房间树跟在模型树后面同一组：都是「浏览库里有什么」的左侧导航，与 plant3d-web
            // 把它做成模型树里的子页签是同一个位置感。Spooling 也归这一组——它同样在回答
            // 「库里有哪几段管」，只是走另一条层级（不经过 SITE）。
            let [c, _left] = surface.split_left(
                center,
                0.19,
                vec![
                    Pane::ModelTree,
                    Pane::RoomTree,
                    Pane::PbsTree,
                    Pane::Spooling,
                ],
            );
            center = c;
        }
        if vis.right {
            // 房间与属性同一格页签（S13-B 的右侧面板分组）；虚拟孔洞是同一类
            // 「记录列表 + 详情」面板，并进这一格。
            let [c, _right] = surface.split_right(
                center,
                0.76,
                vec![Pane::Properties, Pane::Room, Pane::VirtualHoles],
            );
            center = c;
        }
        if vis.bottom {
            // 任务队列与日志同一排页签：两者都是「余光扫一眼」的监控面，而命令行要
            // 和它们同时看得见，所以不并进同一格。
            let [_center, bottom] = surface.split_below(center, 0.7, vec![Pane::CommandLine]);
            let [_command, _logs] = surface.split_right(
                bottom,
                0.4,
                vec![Pane::Logs, Pane::TaskQueue, Pane::IncrementRecords],
            );
        }
    }
    dock
}

impl WorkbenchState {
    /// 把某个常驻视图切到前台。
    ///
    /// 「确认执行」按下之后要能自己跳到任务队列——按完一个不可撤销的按钮还得自己
    /// 去找页签，等于没说清进度在哪看（ADR-0011）。找不到那个视图就什么也不做：
    /// 用户可以把页签拖走，那是他的布局。
    pub fn focus(&mut self, pane: Pane) {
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
        self.dock = build_dock(self.vis);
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
        .exact_size(d.command_bar_h() + 1.0)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| chrome::command_bar(ui, t, d, vm, &mut cmds));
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
                pbs_tree: pbs_tree_state,
                queue: queue_state,
                records: records_state,
                search: _,
            } = state;
            let mut viewer = panes::Viewer {
                t,
                d,
                vm,
                queue,
                command,
                room_tree: room_tree_state,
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
    room_tree::confirm_dialog(ui.ctx(), t, d, vm, &mut cmds);
    pbs_tree::confirm_dialog(ui.ctx(), t, d, vm, &mut cmds);

    cmds
}

/// 无头渲染测试用：把 `draw` 真画几帧，按绘制顺序收出画了哪些字——行上标没标什么、顶上写没写提示，
/// 只有画一遍才验得了。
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
