//! Workspaces share the command catalogue. Tabs, order, size and visibility
//! are independent. Previewing a command never changes the stored tab.
mod icons;
mod layout;
use crate::measurement::Tool as M;
use super::{LayoutAction, LayoutPreset, Pane, current_layout, layout_action};
use crate::settings::shortcuts::{Action, Bindings};
use crate::{
    Cmd, IsolateMatching, ModelAction,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::WorkbenchVm,
};
use egui::{
    Align, Align2, Button, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};
use egui_phosphor::regular as ph;
use layout::{Mode, Plan};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum Tool {
    Select,
    Reveal,
    MorePanels,
    Floating,
    Docked,
    Hybrid,
    Classic,
    Reset,
    Browse,
    RoomTree,
    SpatialQuery,
    SupportCalculation,
    Pbs,
    Spool,
    Show,
    Hide,
    Focus,
    Properties,
    Isolate,
    Fit,
    Projection,
    All,
    HideAll,
    Stats,
    Distance,
    Measure(crate::measurement::Tool),
    MeasureHistory,
    Drawing,
    Access(crate::measurement::engineering::Task),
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

// 已持久化的页签下标与顺序不变。视图页是跨页工具的组合。
const VIEW: usize = 1;
const VIEW_MENU: &[Tool] = &[Tool::Fit, Tool::Projection, Tool::Stats, Tool::Classic];
const TABS: [&str; 7] = ["模型", "视图", "测量", "数据", "提资", "管理", "工程净空"];
const SPACES: [&str; 3] = ["三维设计", "模型审查", "数据管理"];
const GROUPS: [&[Tool]; 7] = {
    use Tool::*;
    use crate::measurement::engineering::Task as E;
    [
        &[Browse, RoomTree, Pbs, Spool, Show, Hide, Focus, Properties],
        &[
            Select,
            Focus,
            Reveal,
            Show,
            Hide,
            Isolate,
            All,
            HideAll,
            Distance,
            SpatialQuery,
            Dimensions,
            Browse,
            Properties,
            MorePanels,
            Floating,
            Hybrid,
            Docked,
            Reset,
        ],
        &[
            Measure(M::Distance),Measure(M::Elevation),Measure(M::Delta),Measure(M::Angle),
            Measure(M::Shortest),Measure(M::Surface),Measure(M::Objects),
            Measure(M::PipeWall),Measure(M::Centers),Measure(M::Wall),
            Measure(M::Rows),Measure(M::Pipes),Measure(M::Structure), SupportCalculation,
            MeasureHistory, Distance, Dimensions, ClearDimensions, Drawing, Rooms,
        ],
        &[Refresh, Update, Tasks, Jobs, Records, Holes, Import],
        &[Publish, Check, Manual],
        &[Project, Monitor, Console, Logs, Settings, Theme, Help],
        &[Access(E::Support),Access(E::Opening),Access(E::Valve),Access(E::Equipment),Access(E::Path),Access(E::Motion),Access(E::Workbench),Access(E::Rules)],
    ]
};

enum Intent {
    App(Cmd),
    Layout(LayoutAction),
    MorePanels,
}

fn catalogue() -> impl Iterator<Item = Tool> {
    GROUPS
        .iter()
        .enumerate()
        .flat_map(|(group, tools)| {
            tools
                .iter()
                .copied()
                .filter(move |tool| *tool != Tool::MorePanels && tool.group() == group)
        })
        .chain(VIEW_MENU.iter().copied())
}

impl Tool {
    fn intent(self, vm: &WorkbenchVm) -> Result<Intent, &'static str> {
        let action = match self {
            Self::Select => LayoutAction::Select,
            Self::Floating => LayoutAction::Apply(LayoutPreset::Floating),
            Self::Hybrid => LayoutAction::Apply(LayoutPreset::Hybrid),
            Self::Docked => LayoutAction::Apply(LayoutPreset::Docked),
            Self::Reset => LayoutAction::Reset,
            Self::Classic => LayoutAction::ToggleClassic,
            Self::MorePanels => return Ok(Intent::MorePanels),
            _ => return self.command(vm).map(Intent::App),
        };
        Ok(Intent::Layout(action))
    }

    fn matches_query(self, vm: &WorkbenchVm, query: &str) -> bool {
        use Tool::*;
        let aliases = match self {
            Select => "select 普通选择 结束测距",
            Reveal => "reveal tree 树定位",
            MorePanels => "panels 工具",
            Floating => "floating 布局 双悬浮",
            Docked => "dock 布局 紧凑双停靠",
            Hybrid => "hybrid 布局 混合",
            Classic => "经典 旧版 新版 工作台 经典布局 返回新版 切换 classic legacy",
            Reset => "reset 布局 恢复默认",
            Browse => "tree browser 浏览器",
            RoomTree => "room 房间",
            SupportCalculation => "support 支架定位 支吊架计算 对应埋板 埋板偏移 管夹管件 托盘跨度",
            SpatialQuery => "spatial nearby 空间查询 范围 周边物项 相交房间 净距",
            Pbs => "pbs",
            Spool => "spool",
            Show => "show 显示",
            Hide => "hide 隐藏",
            Focus => "focus zoom 定位主项",
            Properties => "props properties 属性",
            Fit => "fit 全景 缩放",
            Projection => "投影 透视 正交 perspective orthographic",
            Isolate => "isolate 单独显示",
            All => "show all 全部显示 恢复",
            HideAll => "hide all 全部隐藏",
            Stats => "stats fps 性能",
            Measure(m) => m.hint(),
            MeasureHistory => "history 已保留 测量记录 清空净距",
            Access(task)=>task.title(),
            Drawing => "尺寸标注 线性 投影 角度 半径 直径 链式 编辑 SVG",
            Distance => "measure distance 测距 两点 距离 标尺",
            Dimensions => "dimension 标注",
            ClearDimensions => "clear 清除标注",
            Rooms => "room",
            Holes => "hole",
            Import => "import",
            Refresh => "refresh",
            Update => "update",
            Tasks => "tasks queue 队列",
            Jobs => "jobs history 任务记录",
            Records => "records site node 节点 增量变化 增量筛选 按名称 逐次保存",
            Publish => "publish",
            Check => "check",
            Manual => "manual",
            Project => "project",
            Monitor => "monitor",
            Console => "console",
            Logs => "log",
            Settings => "settings preferences 偏好 配置",
            Theme => "theme dark light 深色 亮色 暗色 外观",
            Help => "help",
        };
        let terms = format!(
            "{} {} {} {}",
            self.label(vm).1,
            self.display_name(vm),
            TABS[self.group()],
            aliases
        )
        .to_lowercase();
        query.split_whitespace().all(|word| terms.contains(word))
    }

    fn group(self) -> usize {
        match self {
            Self::Distance | Self::Dimensions | Self::Drawing => 2,
            _ => GROUPS
                .iter()
                .position(|items| items.contains(&self))
                .unwrap_or(VIEW),
        }
    }
    pub(super) fn label(self, vm: &WorkbenchVm) -> (&'static str, &'static str) {
        use Tool::*;
        match self {
            Select => (ph::CURSOR, "选择"),
            Reveal => (ph::TREE_VIEW, "在树中显示"),
            MorePanels => (ph::SQUARES_FOUR, "更多"),
            Floating => (ph::LAYOUT, "悬浮"),
            Hybrid => (ph::SIDEBAR_SIMPLE, "混合"),
            Classic => (ph::LAYOUT, "经典布局"),
            Docked => (ph::SPLIT_VERTICAL, "停靠"),
            Reset => (ph::ARROW_COUNTER_CLOCKWISE, "重置"),
            Browse => (ph::TREE_STRUCTURE, "模型树"),
            RoomTree => (ph::TREE_VIEW, "房间树"),
            SupportCalculation => (ph::RULER, "支吊架计算"),
            SpatialQuery => (ph::BOUNDING_BOX, "空间查询"),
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
            Projection => (
                ph::CUBE,
                if vm.camera_pose.is_some_and(|p| p.ortho_height.is_some()) {
                    "转为透视"
                } else {
                    "转为正交"
                },
            ),
            All => (ph::EYES, "显示全部"),
            HideAll => (ph::EYE_CLOSED, "隐藏全部"),
            Stats => (ph::CHART_BAR, "渲染统计"),
            Measure(m) => (match m{
                M::Angle=>ph::ANGLE,
                M::Elevation|M::Delta=>ph::ARROWS_VERTICAL,
                M::Rows|M::Pipes|M::Centers=>ph::ARROWS_HORIZONTAL,
                M::Surface|M::Wall|M::Structure|M::PipeWall=>ph::BOUNDING_BOX,
                M::Shortest|M::Objects=>ph::CROSSHAIR_SIMPLE,
                M::Distance=>ph::RULER,
            },m.label()),
            MeasureHistory => (ph::LIST_DASHES,"测量记录"),
            Distance => (
                ph::RULER,
                if vm.measuring {
                    "结束测距"
                } else {
                    "两点测距"
                },
            ),
            Access(task)=>(ph::BOUNDING_BOX,task.title()),
            Drawing => (ph::RULER,"尺寸标注"),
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
            Check => (ph::SHIELD_CHECK, "检查提资"),
            Manual => (ph::HAND_POINTING, "手动提资"),
            Project => (ph::FOLDER_OPEN, "当前项目"),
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
    pub(super) fn display_name(self, vm: &WorkbenchVm) -> String {
        if vm.selection.len() > 1 {
            match self {
                Self::Show => return vm.selection.scope_label("显示"),
                Self::Hide => return vm.selection.scope_label("隐藏"),
                Self::Focus => return vm.selection.scope_label("定位"),
                Self::Isolate if !vm.isolated => return vm.selection.scope_label("隔离"),
                _ => {}
            }
        }
        self.label(vm).1.to_owned()
    }
    fn action_label(self, vm: &WorkbenchVm, ctx: &egui::Context) -> String {
        match self {
            Self::Classic if current_layout(ctx).1 => "返回新版布局".into(),
            Self::Classic => "切换到经典布局".into(),
            Self::Hybrid => "混合布局".into(),
            _ => self.display_name(vm),
        }
    }

    fn pressed(self, vm: &WorkbenchVm, ctx: &egui::Context) -> bool {
        let (layout, classic) = current_layout(ctx);
        match self {
            Self::Select => {
                !vm.measuring
                    && !vm.hole_picking
                    && vm.room_range.picking.is_none()
                    && !ctx
                        .data(|m| m.get_temp::<bool>(egui::Id::unique("wb-navigation-active")))
                        .unwrap_or_default()
            }
            Self::Floating => !classic && layout == LayoutPreset::Floating,
            Self::Hybrid => !classic && layout == LayoutPreset::Hybrid,
            Self::Classic => classic,
            Self::Docked => !classic && layout == LayoutPreset::Docked,
            Self::Isolate => vm.isolated,
            Self::SupportCalculation => vm.measurement.support_active(),
            Self::Measure(m) => !vm.measurement.support_active() && !vm.measurement.quick && vm.measurement.tool==Some(m),
            Self::Access(task)=>vm.measurement.panel==Some(crate::measurement::Panel::Engineering)&&vm.measurement.engineering.spec.task==task,
            Self::Drawing=>vm.measurement.panel==Some(crate::measurement::Panel::Dimensions),
            Self::MeasureHistory => vm.measurement.panel==Some(crate::measurement::Panel::History),
            Self::Distance => vm.measuring && vm.measurement.quick,
            Self::Stats => vm.view3d.as_ref().is_some_and(|v| v.stats.is_some()),
            Self::Monitor => vm.background_monitoring,
            _ => false,
        }
    }
    fn ink(self, t: &Tokens) -> egui::Color32 {
        use Tool::*;
        match self {
            Show | All | Check | Refresh => t.success,
            Hide | HideAll | ClearDimensions => t.text_secondary,
            Spool | Holes | Rooms | Project | Distance => t.warn,
            _ => t.accent,
        }
    }
    pub(super) fn binding(self) -> Option<Action> {
        match self {
            Self::Show => Some(Action::Show),
            Self::Hide => Some(Action::Hide),
            Self::Focus => Some(Action::Focus),
            Self::All => Some(Action::ShowAll),
            Self::HideAll => Some(Action::HideAll),
            Self::Fit => Some(Action::Fit),
            _ => None,
        }
    }

    fn hint(self) -> &'static str {
        use Tool::*;
        match self {
            Select => "回到普通选择模式",
            Reveal => "展开主选对象的祖先并滚动到目标，保留当前镜头",
            MorePanels => "打开浏览、测量或任务面板",
            Floating => "模型树与属性在画布上悬浮",
            Docked => "左右停靠模型树与属性，显示紧凑功能区",
            Hybrid => "左侧模型树悬浮，右侧属性停靠",
            Classic => "按工作空间分别保存新版和经典布局，保留顶部功能区",
            Reset => "恢复当前工作空间的默认布局",
            Browse => "切换到模型树，可筛选已加载节点",
            RoomTree => "按房间浏览构件与空间",
            SupportCalculation => "图解支架定位、埋板、管夹和托盘跨度",
            SpatialQuery => "按坐标、构件或管道中心线查询周边物项",
            Pbs => "按 PBS 层级浏览",
            Spool => "按管段浏览",
            Show => "显示选中对象的模型",
            Hide => "隐藏所有选中的构件",
            Focus => "调整相机，定位主选对象",
            Properties => "查看选中对象的属性",
            Isolate => "切换隔离状态，Esc 不会退出隔离",
            Fit => "调整相机以容纳当前模型",
            Projection => "切换正交与透视投影，保留当前观察方向",
            All => "显示所有已加载构件",
            HideAll => "隐藏所有已加载构件",
            Stats => "切换视口渲染统计",
            Measure(m) => m.hint(),
            Access(task)=>task.title(),
            Drawing => "创建与编辑尺寸，导出当前视图 SVG",
            MeasureHistory => "定位、复制、重测、显隐和清空记录",
            Distance => "拾取两点查看三维距离，Esc 结束",
            Dimensions => "显示选中管道分支的尺寸",
            ClearDimensions => "移除当前管道尺寸标注",
            Rooms => "打开房间浏览器",
            Holes => "查看虚拟孔洞",
            Import => "从文件中导入虚拟孔洞",
            Refresh => "从服务端取回最新工作",
            Update => "查看模型更新及设计库状态",
            Tasks => "查看设计库任务与进度",
            Jobs => "查看已跟踪的任务与会话回执",
            Records => "单选模型树节点时查看自身及后代的变化，其他情况打开增量记录",
            Publish => "使用普通提资流程",
            Check => "检查模型和房间归属，提交前再次复核",
            Manual => "手动创建提资任务",
            Project => "查看当前项目和数据源信息",
            Monitor => "切换后台监控与手动取回",
            Console => "打开命令行",
            Logs => "查看应用日志",
            Settings => "设置主题、选中高亮、渲染和数据源",
            Theme => "在亮色与深色之间切换",
            Help => "查看操作说明和快捷键",
        }
    }
    pub(super) fn command(self, vm: &WorkbenchVm) -> Result<Cmd, &'static str> {
        self.for_target(vm, vm.selection.primary(), &vm.selection)
    }

    pub(super) fn for_target(
        self,
        vm: &WorkbenchVm,
        target: Option<crate::RefU64>,
        selection: &crate::vm::Selection,
    ) -> Result<Cmd, &'static str> {
        use Tool::*;
        let live = vm.view3d.as_ref().is_some_and(|v| v.live);
        if matches!(
            self,
            Show | Hide
                | Focus
                | Fit
                | Projection
                | All
                | HideAll
                | Isolate
                | Stats
                | Distance
                | Measure(_) | MeasureHistory | Drawing | Access(_)
                | Dimensions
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
            Reveal => Cmd::RevealTree(target.ok_or("请先选择对象")?),
            Select | MorePanels | Floating | Docked | Hybrid | Classic | Reset => {
                return Err("请从工作台执行");
            }
            Browse => Cmd::FocusPane(Pane::ModelTree),
            RoomTree => Cmd::FocusPane(Pane::RoomTree),
            SupportCalculation => Cmd::Measure(crate::measurement::Action::OpenSupport),
            SpatialQuery => Cmd::FocusPane(Pane::SpatialQuery),
            Pbs => Cmd::FocusPane(Pane::PbsTree),
            Spool => Cmd::FocusPane(Pane::Spooling),
            Show | Hide => Cmd::Model(ModelAction::SetVisible {
                refnos: selection.to_vec(),
                visible: self == Show,
            }),
            Focus => Cmd::FocusTreeScope(target.ok_or("请先选择对象")?),
            Properties => Cmd::FocusPane(Pane::Properties),
            Isolate if vm.isolated => Cmd::Model(ModelAction::ExitIsolate),
            Isolate if selection.is_empty() => return Err("请先选择要隔离的对象"),
            Isolate => Cmd::Model(ModelAction::Isolate {
                refnos: selection.to_vec(),
                matching: IsolateMatching::RefnoOrOwner,
            }),
            Fit => Cmd::Model(ModelAction::FitAll),
            Projection => Cmd::ToggleProjection,
            All => Cmd::Model(ModelAction::ShowAll),
            HideAll => Cmd::Model(ModelAction::HideAll),
            Stats => Cmd::SetViewportStats(!vm.view3d.as_ref().is_some_and(|v| v.stats.is_some())),
            Measure(m) if m.service() && vm.access_point.read_face == crate::settings::ReadFaceKind::Store => return Err("需切换到模型服务供数"),
            Measure(m) => Cmd::Measure(crate::measurement::Action::Start(m)),
            Access(task)=>Cmd::Measure(crate::measurement::Action::Engineering(crate::measurement::engineering::Command::Open(task))),
            Drawing=>Cmd::Measure(crate::measurement::Action::Dimension(crate::measurement::dimensions::Command::Open)),
            MeasureHistory => Cmd::Measure(crate::measurement::Action::Panel(Some(crate::measurement::Panel::History))),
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
            Records => vm
                .selected_increment_node()
                .map(Cmd::ViewNodeChanges)
                .unwrap_or(Cmd::FocusPane(Pane::IncrementRecords)),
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
    mode: Mode,
    expanded_mode: Mode,
    pub(super) workspace: usize,
    tabs: [usize; 3],
    groups: [[Tab; 6]; 3],
    #[serde(default)]
    engineering_tabs: [Tab; 3],
    favorites: Vec<Tool>,
    recent: Vec<Tool>,
    // Versioned payloads are decoded individually, preserving unknown workspace versions.
    pub(super) layouts: std::collections::BTreeMap<String, String>,
    pub(super) inspectors: std::collections::BTreeMap<String, String>,
    views: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: Mode::Expanded,
            expanded_mode: Mode::Expanded,
            workspace: 0,
            tabs: [VIEW; 3],
            groups: Default::default(),
            engineering_tabs:Default::default(),
            favorites: vec![
                Tool::Fit,
                Tool::Isolate,
                Tool::Properties,
                Tool::Tasks,
                Tool::Check,
            ],
            recent: Vec::new(),
            layouts: Default::default(),
            inspectors: Default::default(),
            views: Default::default(),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextTab {
    Pipe,
    Equipment,
    Room,
    Measuring,
    Multiple,
}

impl ContextTab {
    fn available(vm: &WorkbenchVm) -> Option<Self> {
        if !vm.view3d.as_ref().is_some_and(|v| v.live) {
            return None;
        }
        if vm.measuring {
            return Some(Self::Measuring);
        }
        if vm.selection.len() > 1 {
            return Some(Self::Multiple);
        }
        if vm.room_view.is_some() {
            return Some(Self::Room);
        }
        let r = vm.selection.primary()?;
        if vm.room_refnos.contains(&r) {
            return Some(Self::Room);
        }
        if vm.selection_branch.is_some() {
            return Some(Self::Pipe);
        }
        match vm.selection_noun.as_deref() {
            Some("PIPE" | "BRAN" | "TUBI") => Some(Self::Pipe),
            Some("EQUI" | "SUBE" | "NOZZ") => Some(Self::Equipment),
            _ => None,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Pipe => "管道",
            Self::Equipment => "设备",
            Self::Room => "房间",
            Self::Measuring => "测距",
            Self::Multiple => "多选",
        }
    }

    fn tools(self, vm: &WorkbenchVm) -> Vec<Tool> {
        use Tool::*;
        let candidates: &[Tool] = match self {
            Self::Pipe => &[
                Show,
                Hide,
                Focus,
                Properties,
                Isolate,
                Distance,
                Dimensions,
                ClearDimensions,
            ],
            Self::Multiple | Self::Equipment => &[Show, Hide, Focus, Properties, Isolate, Distance],
            Self::Room => &[Rooms, RoomTree, Focus, Properties, Isolate, Fit],
            Self::Measuring => &[MeasureHistory,Distance, Fit, Stats],
        };
        candidates
            .iter()
            .copied()
            .filter(|t| t.command(vm).is_ok())
            .collect()
    }
}

#[derive(Default)]
pub(super) struct State {
    context_tab: Option<ContextTab>,
    pub(super) prefs: Preferences,
    view_name: String,
    delete_view: Option<String>,
    views_shown: bool,
    // F8 changes only the live presentation, even when other preferences are saved.
    focus_mode: Option<Mode>,
    docked: bool,
    // Temporary overrides never replace the saved desktop Ribbon mode.
    short_mode: Option<Mode>,
    open: bool,
    selection_at_open: Option<crate::vm::Selection>,
    anchor: egui::Pos2,
    preview: Option<Tool>,
    cursor: usize,
    filter: String,
    focus: bool,
    pub(super) changed: bool,
}
fn decode_pose(json: &str) -> Option<crate::CameraPose> {
    let pose: crate::CameraPose = serde_json::from_str(json).ok()?;
    let norm = pose.rotation.iter().map(|v| v * v).sum::<f32>();
    (pose
        .position
        .iter()
        .chain(&pose.focus)
        .all(|v| v.is_finite() && v.abs() < 1e10)
        && (0.99..=1.01).contains(&norm)
        && pose
            .ortho_height
            .is_none_or(|h| (0.001..=1_000_000.).contains(&h)))
    .then_some(pose)
}

fn panel_width_fits(p: &egui::Painter, label: &str, width: f32, d: Density) -> bool {
    p.layout_no_wrap(label.to_owned(), Font::body(d), egui::Color32::WHITE)
        .size()
        .x
        <= width
}

impl State {
    pub(super) fn new(mut prefs: Preferences) -> Self {
        prefs.workspace = prefs.workspace.min(SPACES.len() - 1);
        for tab in &mut prefs.tabs {
            *tab = (*tab).min(TABS.len() - 1);
        }
        if prefs.expanded_mode == Mode::Tabs {
            prefs.expanded_mode = Mode::Expanded;
        }
        for space in 0..SPACES.len() {
            for i in 0..TABS.len() {
                let tab=prefs.tab_pref_mut(space,i);
                if let Some(order) = tab.order.as_mut() {
                    let mut seen = Vec::new();
                    order.retain(|tool| {
                        if !(GROUPS[i].contains(tool) || i == VIEW && VIEW_MENU.contains(tool))
                            || seen.contains(tool)
                        {
                            return false;
                        }
                        seen.push(*tool);
                        true
                    });
                }
            }
        }
        prefs.recent.truncate(12);
        Self {
            prefs,
            ..Default::default()
        }
    }
    fn named_views(&mut self, ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        // A menu can offer the whole viewport during its sizing pass. Pin both
        // the empty and populated states so saving cannot move the input.
        let width = 248_f32.min(ui.ctx().content_rect().width() * 0.75);
        ui.set_width(width);
        ui.add(
            egui::Label::new(egui::RichText::new(format!("{} · 命名视图", vm.project)).strong())
                .truncate(),
        )
        .on_hover_text(&vm.project);
        let key = super::workspace::project_key(vm);
        let views = self.prefs.views.entry(key).or_default();
        // 编辑器在两处菜单中复用，重新打开时不沿用上次的删除确认。
        self.views_shown = true;
        ui.horizontal(|ui| {
            let name_input = ui.add(
                egui::TextEdit::singleline(&mut self.view_name)
                    .hint_text("视图名称")
                    .char_limit(40)
                    .desired_width((width - 94.).clamp(32., 154.)),
            );
            let name = self.view_name.trim();
            let disabled = if name.is_empty() {
                Some("请输入视图名称")
            } else if views.contains_key(name) {
                Some("当前项目已有同名视图")
            } else if views.len() >= 64 {
                Some("每个项目最多保存 64 个视图")
            } else if vm.camera_pose.is_none() {
                Some("请等待三维视口就绪")
            } else {
                None
            };
            let save = ui
                .add_enabled(disabled.is_none(), egui::Button::new("保存"))
                .on_disabled_hover_text(disabled.unwrap_or_default());
            let enter = name_input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if disabled.is_none()
                && (save.clicked() || enter)
                && let Some(pose) = vm.camera_pose
                && let Ok(encoded) = serde_json::to_string(&pose)
                && decode_pose(&encoded).is_some()
            {
                views.insert(name.to_owned(), encoded);
                self.view_name.clear();
                self.delete_view = None;
                self.changed = true;
            }
        });
        if views.is_empty() {
            ui.weak("当前项目还没有命名视图");
        }
        let mut remove = None;
        egui::ScrollArea::vertical()
            .max_width(width)
            .max_height(220.)
            .show(ui, |ui| {
                let row_width = ui.available_width().min(width);
                for (name, encoded) in views.iter() {
                    ui.push_id(name, |ui| {
                        ui.horizontal(|ui| {
                            let pose = decode_pose(encoded);
                            let confirming = self.delete_view.as_ref() == Some(name);
                            let reserved = if confirming { 130. } else { 38. };
                            let width = (row_width - reserved).max(24.);
                            let height = ui.spacing().interact_size.y;
                            if ui
                                .add_enabled_ui(pose.is_some(), |ui| {
                                    ui.add_sized(
                                        [width, height],
                                        egui::Button::new(name).truncate().frame(false),
                                    )
                                })
                                .inner
                                .on_hover_text(name)
                                .on_disabled_hover_text("视图记录损坏")
                                .clicked()
                                && let Some(camera) = pose
                            {
                                cmds.push(Cmd::RestoreCamera(camera));
                                ui.close();
                            }
                            if confirming {
                                if ui.small_button("确认删除").clicked() {
                                    remove = Some(name.clone());
                                }
                                if ui.small_button("取消").clicked() {
                                    self.delete_view = None;
                                }
                            } else if ui.small_button(ph::X).on_hover_text("删除此视图").clicked()
                            {
                                self.delete_view = Some(name.to_owned());
                            }
                        })
                    });
                }
            });
        if let Some(key) = remove {
            views.remove(&key);
            self.changed = true;
            self.delete_view = None;
        }
    }

    pub(super) fn user_changed(&mut self) {
        self.view_name.clear();
        self.delete_view = None;
        self.context_tab = None;
        self.open = false;
        self.preview = None;
    }

    fn active(&self) -> usize {
        self.preview
            .map(Tool::group)
            .unwrap_or(self.prefs.tabs[self.prefs.workspace])
    }
    fn summon(&mut self, anchor: egui::Pos2) {
        self.anchor = anchor;
        self.selection_at_open = None;
        self.open = true;
        self.filter.clear();
        self.cursor = 0;
        self.focus = true;
    }
    fn input_id() -> egui::Id {
        egui::Id::unique("workbench-command-filter")
    }
    pub(super) fn shortcuts(&mut self, ui: &Ui, keys: &Bindings) {
        // Route navigation before drawing any text fields. A fast Esc, Ctrl+F can
        // arrive in the same frame as a palette edit, especially with WebGL.
        if self.open {
            let cancel = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
                || [Action::Filter, Action::Search]
                    .into_iter()
                    .any(|a| keys.key(a).modifiers.command && keys.pressed(ui, a));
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
        if keys.consume(ui.ctx(), Action::Fold) {
            self.toggle_fold();
            return;
        }
        if keys.consume(ui.ctx(), Action::Commands) {
            self.summon(
                ui.ctx()
                    .pointer_hover_pos()
                    .unwrap_or_else(|| ui.ctx().content_rect().center()),
            );
        }
    }
    pub(super) fn sync_layout(&mut self, ctx: &egui::Context) {
        let (preset, classic) = current_layout(ctx);
        self.docked = !classic && preset == LayoutPreset::Docked;
    }

    pub(super) fn height(&self, d: Density) -> f32 {
        let total = match self.mode() {
            Mode::Tabs => 30.,
            Mode::Compact => 76.,
            Mode::Expanded if self.docked => 92.,
            Mode::Expanded => 118.,
        };
        d.px(total) - 1.
    }

    pub(super) fn inset(&self, d: Density) -> f32 {
        if self.mode() == Mode::Expanded && !self.docked {
            d.px(6.)
        } else {
            0.
        }
    }

    pub(super) fn focused(&self) -> bool {
        self.focus_mode.is_some()
    }

    pub(super) fn set_focused(&mut self, on: bool) {
        self.focus_mode = on.then_some(Mode::Tabs);
    }

    pub(super) fn short(&self) -> bool {
        self.short_mode.is_some()
    }

    pub(super) fn fit_height(&mut self, short: bool) {
        if short != self.short() {
            self.short_mode = short.then_some(Mode::Tabs);
        }
    }

    fn mode(&self) -> Mode {
        self.focus_mode
            .or(self.short_mode)
            .unwrap_or(self.prefs.mode)
    }

    fn set_mode(&mut self, mode: Mode) {
        if self.focused() {
            self.focus_mode = Some(mode);
            return;
        }
        if self.short() {
            self.short_mode = Some(mode);
            return;
        }
        if self.prefs.mode != mode {
            self.prefs.mode = mode;
            if mode != Mode::Tabs {
                self.prefs.expanded_mode = mode;
            }
            self.changed = true;
        }
    }
    fn toggle_fold(&mut self) {
        self.set_mode(if self.mode() == Mode::Tabs && self.short() {
            Mode::Compact
        } else if self.mode() == Mode::Tabs {
            self.prefs.expanded_mode
        } else {
            Mode::Tabs
        });
    }

    fn toggle_context(&mut self, tab: ContextTab) {
        self.context_tab = (self.context_tab != Some(tab)).then_some(tab);
        if self.mode() == Mode::Tabs {
            self.toggle_fold();
        }
    }

    fn switch_tab(&mut self, tab: usize) {
        self.context_tab = None;
        self.prefs.tabs[self.prefs.workspace] = tab;
        if self.mode() == Mode::Tabs {
            self.toggle_fold();
        }
        self.changed = true;
    }

    pub(super) fn workspace_button(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        t: &Tokens,
        d: Density,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        let current = self.prefs.workspace;
        let resp = ui.interact(rect, ui.scope_id().with("workspace"), Sense::click());
        let menu = egui::Popup::menu(&resp);
        let hover = resp.hovered() || menu.is_open();
        let tall = rect.height() > d.px(60.);
        let named = rect.width() > d.px(75.);
        let p = ui.painter();
        let radius = if self.inset(d) > 0. { 8. } else { 0. };
        p.rect(
            rect,
            radius,
            if hover { t.bg_hover } else { t.bg_panel },
            Stroke::new(1., if resp.has_focus() { t.accent } else { t.border }),
            StrokeKind::Inside,
        );
        if tall {
            p.rect_filled(
                Rect::from_min_size(
                    rect.left_top() + vec2(d.px(9.), 1.),
                    vec2(rect.width() - 2. * d.px(9.), d.px(3.)),
                ),
                2.,
                t.accent,
            );
            icons::paint(
                p,
                Tool::Isolate,
                ph::CUBE,
                rect.center() - vec2(0., if named { d.px(13.) } else { 0. }),
                d,
                if named { 31. } else { 22. },
                t,
                true,
                false,
            );
        }
        if named || !tall {
            let label = if named {
                format!("{} {}", SPACES[current], ph::CARET_DOWN)
            } else {
                ph::CUBE.to_owned()
            };
            p.text(
                rect.center() + vec2(0., if tall { d.px(19.) } else { 0. }),
                Align2::CENTER_CENTER,
                label,
                Font::strong(d),
                t.text_primary,
            );
        }
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                ui.is_enabled(),
                format!("{} · 工作空间与布局", SPACES[current]),
            )
        });
        resp.on_hover_text(format!("{} · 工作空间、命名视图与布局", SPACES[current]));
        menu.show(|ui| {
            for (i, title) in SPACES.iter().enumerate() {
                if ui.selectable_label(current == i, *title).clicked() {
                    self.context_tab = None;
                    self.prefs.workspace = i;
                    self.changed = true;
                    ui.close();
                }
            }
            ui.separator();
            egui::containers::menu::SubMenuButton::new("命名视图")
                .config(
                    egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                )
                .ui(ui, |ui| self.named_views(ui, vm, cmds));
            self.layout_menu(ui, vm, cmds);
        });
    }

    fn layout_menu(&mut self, ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        ui.separator();
        self.section_menu(
            ui,
            &[Tool::Floating, Tool::Hybrid, Tool::Docked, Tool::Reset],
            vm,
            cmds,
        );
        ui.separator();
        self.section_menu(ui, &[Tool::Classic], vm, cmds);
    }

    fn compact_menu(&mut self, ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        use Tool::*;
        ui.set_min_width(140.);
        ui.spacing_mut().interact_size.y = 32.;
        self.section_menu(ui, &[Browse, Properties, Distance, SpatialQuery], vm, cmds);
        ui.separator();
        for (name, tools) in [
            (
                "对象与可见性",
                &[Select, Focus, Reveal, Show, Hide, Isolate, All, HideAll][..],
            ),
            ("浏览与空间", &[RoomTree, Pbs, Spool, Rooms, Holes][..]),
            (
                "视图与尺寸",
                &[Fit, Projection, Stats, Dimensions, ClearDimensions][..],
            ),
            ("任务与诊断", &[Tasks, Jobs, Records, Console, Logs][..]),
        ] {
            ui.menu_button(name, |ui| self.section_menu(ui, tools, vm, cmds));
        }
        ui.menu_button("布局", |ui| self.layout_menu(ui, vm, cmds));
    }

    fn more_panels(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        d: Density,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        use Tool::*;
        let groups: &[(&str, &[Tool])] = &[
            (
                "浏览与空间",
                &[RoomTree, Pbs, Spool, Rooms, SpatialQuery, Holes],
            ),
            (
                "视图与尺寸",
                &[Fit, Projection, Stats, Dimensions, ClearDimensions],
            ),
            ("任务与诊断", &[Tasks, Jobs, Records, Console, Logs]),
        ];
        ui.set_min_width(d.px(178.));
        egui::ScrollArea::vertical()
            .max_height(
                (ui.ctx().content_rect().height() - d.px(48.)).clamp(d.px(104.), d.px(560.)),
            )
            .show(ui, |ui| {
                for (i, &(label, tools)) in groups.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    ui.label(
                        RichText::new(label)
                            .font(Font::meta_strong(d))
                            .color(t.text_secondary),
                    );
                    self.section_menu(ui, tools, vm, cmds);
                }
            });
    }

    pub(super) fn tabs(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        d: Density,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        if !std::mem::take(&mut self.views_shown) {
            self.delete_view = None;
        }
        let contextual = ContextTab::available(vm).filter(|tab| !tab.tools(vm).is_empty());
        if self.context_tab != contextual {
            self.context_tab = None;
        }
        let narrow = ui.available_width() < d.px(590.);
        ui.spacing_mut().item_spacing.x = d.px(3.);
        let tab_w = d.px(if narrow { 39. } else { 56. });
        if ui.available_width()
            >= TABS.len() as f32 * (tab_w + d.px(3.)) + d.px(if contextual.is_some() { 256. } else { 192. })
        {
            for i in [VIEW, 0, 2, 3, 4, 5, 6] {
                let title = TABS[i];
                let on = self.active() == i && self.context_tab.is_none();
                let (rect, resp) = ui.allocate_exact_size(vec2(tab_w, d.px(28.)), Sense::click());
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, title)
                });
                let painter = ui.painter();
                if on || resp.hovered() {
                    painter.rect_filled(
                        rect.shrink2(vec2(0., 1.)),
                        4.,
                        if on { t.accent_bg } else { t.bg_hover },
                    );
                }
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    title,
                    if on { Font::strong(d) } else { Font::label(d) },
                    if on { t.accent } else { t.text_secondary },
                );
                if on {
                    painter.hline(
                        rect.x_range().shrink(4.),
                        rect.bottom() - 1.,
                        Stroke::new(2., t.accent),
                    );
                }
                if resp.double_clicked() {
                    self.toggle_fold();
                } else if resp.clicked() {
                    self.switch_tab(i);
                }
                resp.on_hover_text("单击切换工具，双击折叠或展开功能区");
                if i == 2
                    && ui
                        .add_sized(
                            [d.px(80.), d.px(26.)],
                            Button::new(
                                RichText::new("空间查询")
                                    .font(Font::label(d))
                                    .color(t.text_secondary),
                            )
                            .frame(false),
                        )
                        .on_hover_text("打开空间查询面板")
                        .clicked()
                {
                    self.invoke(ui.ctx(), Tool::SpatialQuery, vm, cmds);
                }
            }
        } else {
            let title = self
                .context_tab
                .map_or(TABS[self.active()], ContextTab::title);
            ui.menu_button(title, |ui| {
                if let Some(tab) = contextual {
                    if ui
                        .selectable_label(self.context_tab == Some(tab), tab.title())
                        .clicked()
                    {
                        self.toggle_context(tab);
                        ui.close();
                    }
                    ui.separator();
                }
                self.section_menu(ui, &[Tool::SpatialQuery], vm, cmds);
                ui.separator();
                for (i, title) in TABS.iter().enumerate() {
                    if ui
                        .selectable_label(self.context_tab.is_none() && self.active() == i, *title)
                        .clicked()
                    {
                        self.switch_tab(i);
                        ui.close();
                    }
                }
            });
        }
        if let Some(tab) = contextual
            && ui.available_width() > d.px(167.)
        {
            let label = RichText::new(tab.title())
                .font(Font::strong(d))
                .color(t.accent);
            if ui
                .selectable_label(self.context_tab == Some(tab), label)
                .on_hover_text("显示与当前操作相关的工具")
                .clicked()
            {
                self.toggle_context(tab);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let folded = self.mode() == Mode::Tabs;
            if ui
                .add(Button::new(if folded { ph::CARET_DOWN } else { ph::CARET_UP }).frame(false))
                .on_hover_text(format!(
                    "{}功能区  {}",
                    if folded { "展开" } else { "折叠" },
                    vm.shortcuts.label(Action::Fold)
                ))
                .clicked()
            {
                self.toggle_fold();
            }
            let hint = vm.shortcuts.label(Action::Commands);
            let button = if ui.available_width() > d.px(166.) {
                Button::new(
                    RichText::new(format!("{}   搜索命令", ph::MAGNIFYING_GLASS))
                        .color(t.text_secondary)
                        .font(Font::body(d)),
                )
                .shortcut_text(&hint)
                .fill(t.bg_input)
                .stroke(Stroke::new(1., t.border))
                .min_size(vec2(d.px(154.), d.px(23.)))
            } else if ui.available_width() > d.px(55.) {
                Button::new("命令").frame(false)
            } else {
                Button::new(ph::MAGNIFYING_GLASS).frame(false)
            };
            let r = ui
                .add(button)
                .on_hover_text(format!("收藏与最近命令  {hint}"));
            if r.clicked() {
                self.summon(r.rect.left_bottom());
            }
        });
    }

    fn invoke(&mut self, ctx: &egui::Context, tool: Tool, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        if let Ok(intent) = tool.intent(vm) {
            match intent {
                Intent::App(cmd) => cmds.push(cmd),
                Intent::Layout(action) => layout_action(ctx, action),
                Intent::MorePanels => return,
            }
            self.prefs.record(tool);
            self.changed = true;
            self.open = false;
            self.preview = None;
        }
    }

    fn section_menu(&mut self, ui: &mut Ui, tools: &[Tool], vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        for &tool in tools {
            if tool == Tool::MorePanels {
                self.section_menu(
                    ui,
                    &[
                        Tool::RoomTree,
                        Tool::Pbs,
                        Tool::Spool,
                        Tool::Rooms,
                        Tool::Holes,
                        Tool::Tasks,
                        Tool::Jobs,
                        Tool::Records,
                        Tool::Console,
                        Tool::Logs,
                    ],
                    vm,
                    cmds,
                );
                continue;
            }
            let icon = tool.label(vm).0;
            let label = tool.action_label(vm, ui.ctx());
            let check = tool.intent(vm);
            let mut btn =
                Button::new(format!("{icon}   {label}")).selected(tool.pressed(vm, ui.ctx()));
            if let Some(key) = tool.binding() {
                btn = btn.shortcut_text(vm.shortcuts.label(key));
            }
            let resp = ui.add_enabled(check.is_ok(), btn);
            if resp.clicked() {
                self.invoke(ui.ctx(), tool, vm, cmds);
                ui.close();
            }
            if let Err(reason) = check {
                resp.on_disabled_hover_text(reason);
            } else {
                resp.on_hover_text(tool.hint());
            }
        }
    }

    fn customize(&mut self, ui: &mut Ui, group: usize, vm: &WorkbenchVm) {
        let space = self.prefs.workspace;
        ui.label(RichText::new(format!("{} · {}", SPACES[space], TABS[group])).strong());
        for (mode, label) in [
            (Mode::Expanded, "图标与名称"),
            (Mode::Compact, "紧凑图标"),
            (Mode::Tabs, "仅显示页签"),
        ] {
            if ui.selectable_label(self.mode() == mode, label).clicked() {
                self.set_mode(mode);
                ui.close();
            }
        }
        ui.separator();
        ui.label("拖动排序，右键收藏");
        let tab = self.prefs.tab_pref_mut(space,group);
        for &tool in GROUPS[group]
            .iter()
            .chain(if group == VIEW { VIEW_MENU } else { &[] })
        {
            let mut visible = tab.items(group).contains(&tool);
            if ui.checkbox(&mut visible, tool.label(vm).1).changed() {
                let mut order = tab.items(group).to_vec();
                if visible {
                    order.push(tool);
                } else {
                    order.retain(|&x| x != tool);
                }
                tab.order = Some(order);
                self.changed = true;
            }
        }
        ui.separator();
        self.changed |= ui.checkbox(&mut tab.large, "大图标").changed();
        if ui.button("恢复本页默认值").clicked() {
            *tab = Tab::default();
            self.changed = true;
            ui.close();
        }
    }

    fn context(&mut self, ui: &mut Ui, group: usize, tool: Tool) {
        let fav = self.prefs.favorites.contains(&tool);
        if tool != Tool::MorePanels
            && ui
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
        let tab = self.prefs.tab_pref_mut(self.prefs.workspace,group);
        let items = tab.items(group).to_vec();
        let Some(i) = items.iter().position(|x| *x == tool) else {
            return;
        };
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
        self.changed |= ui.checkbox(&mut tab.large, "大图标").changed();
        if ui.button("恢复本页默认值").clicked() {
            *tab = Tab::default();
            self.changed = true;
            ui.close();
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
        let tab = self.prefs.tab_pref(self.prefs.workspace,group);
        let contextual = self.context_tab.filter(|_| self.preview.is_none());
        let items = contextual.map_or_else(|| tab.items(group).to_vec(), |c| c.tools(vm));
        let large = tab.large;
        let mode = self.mode();
        let compact = mode == Mode::Compact;
        let size = ui.available_size();
        let (row, _) = ui.allocate_exact_size(size, Sense::hover());
        let p = ui.painter().clone();
        let scale = d.scale();
        let available = (row.width() / scale - 48.).max(0.);
        let plan = Plan::fit(
            &items,
            contextual.is_none() && group == VIEW,
            available,
            mode,
            large,
        );
        let mut left = row.left();
        let gap = layout::GAP * scale;
        let button_h = row.height() - d.px(if compact { 10. } else { 22. });
        let top = row.top() + d.px(if compact { 5. } else { 3. });
        let hot = self.preview;
        for (ix, panel) in plan.panels[..plan.shown].iter().enumerate() {
            let width = panel.width(plan.button_width) * scale;
            if ix != 0 {
                p.vline(
                    left - gap / 2.,
                    row.y_range().shrink(d.px(8.)),
                    Stroke::new(1., t.border),
                );
            }
            let bounds = Rect::from_min_size(pos2(left, top), vec2(width, button_h));
            if !panel.folded {
                for (n, &tool) in panel.tools.iter().enumerate() {
                    let w = plan.button_width * scale;
                    let rect =
                        Rect::from_min_size(pos2(left + n as f32 * w, top), vec2(w, button_h))
                            .shrink2(vec2(1., 0.));
                    let resp = ui.interact(
                        rect,
                        ui.scope_id().with(("ribbon-tool", group, tool)),
                        Sense::click_and_drag(),
                    );
                    let cmd = tool.intent(vm);
                    let icon = tool.label(vm).0;
                    let name = tool.action_label(vm, ui.ctx());
                    let active = hot == Some(tool) || tool.pressed(vm, ui.ctx());
                    if let Some(name) = match tool {
                        Tool::Floating => Some("layout-floating"),
                        Tool::Hybrid => Some("layout-hybrid"),
                        Tool::Docked => Some("layout-docked"),
                        _ => None,
                    } {
                        crate::history::targets::mark(ui.ctx(), || name.into(), rect);
                        if tool.pressed(vm, ui.ctx()) {
                            crate::history::targets::mark(ui.ctx(), || format!("active-{name}"), rect);
                        }
                    }
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::Button,
                            ui.is_enabled() && cmd.is_ok(),
                            active,
                            &name,
                        )
                    });
                    let hover = resp.hovered() && cmd.is_ok();
                    let fg = if cmd.is_err() {
                        t.text_muted
                    } else if active || hover {
                        t.accent
                    } else {
                        t.text_primary
                    };
                    if active
                        || hover
                        || resp.is_pointer_button_down_on()
                        || resp.context_menu_opened()
                    {
                        p.rect_filled(
                            rect,
                            5.,
                            if active || resp.is_pointer_button_down_on() {
                                t.accent_bg
                            } else {
                                t.bg_hover
                            },
                        );
                    }
                    if active || resp.has_focus() {
                        p.rect_stroke(rect, 5., Stroke::new(1., t.accent), StrokeKind::Inside);
                    }
                    let compact = compact || rect.width() < d.px(53.);
                    let icon_at = if compact {
                        rect.center()
                    } else {
                        pos2(rect.center().x, rect.top() + rect.height() * 0.32)
                    };
                    let icon_size = if compact || self.docked {
                        if large { 23. } else { 20. }
                    } else if large {
                        28.
                    } else {
                        24.
                    };
                    icons::paint(
                        &p,
                        tool,
                        icon,
                        icon_at,
                        d,
                        icon_size,
                        t,
                        cmd.is_ok(),
                        active || hover,
                    );
                    if !compact {
                        let full = panel_width_fits(&p, &name, rect.width() - 4., d);
                        let label = if tool == Tool::Classic && current_layout(ui.ctx()).1 {
                            "返回新版"
                        } else if tool == Tool::Distance && !vm.measuring {
                            "测量"
                        } else if matches!(tool, Tool::Show | Tool::Hide) && vm.selection.len() <= 1
                        {
                            tool.short_label(tool.label(vm).1)
                        } else if full {
                            &name
                        } else {
                            tool.short_label(tool.label(vm).1)
                        };
                        let label_painter = p.with_clip_rect(rect.intersect(p.clip_rect()));
                        label_painter.text(
                            pos2(
                                rect.center().x,
                                rect.bottom() - d.px(if self.docked { 9. } else { 11. }),
                            ),
                            Align2::CENTER_CENTER,
                            label,
                            Font::body(d),
                            fg,
                        );
                    }
                    if (compact || !panel_width_fits(&p, &name, rect.width() - 4., d))
                        && vm.selection.len() > 1
                        && matches!(tool, Tool::Show | Tool::Hide | Tool::Focus | Tool::Isolate)
                        && !(tool == Tool::Isolate && vm.isolated)
                    {
                        let count = vm.selection.len();
                        let tag = if tool == Tool::Focus {
                            "主".into()
                        } else if count > 99 {
                            "99+".into()
                        } else {
                            count.to_string()
                        };
                        let badge = Rect::from_min_size(
                            rect.min + vec2(1., 1.),
                            vec2(d.px(if tag.len() >= 3 { 22. } else { 17. }), d.px(14.)),
                        );
                        p.rect_filled(badge, 4., t.accent_bg);
                        p.text(
                            badge.center(),
                            Align2::CENTER_CENTER,
                            tag,
                            Font::micro(d),
                            t.accent,
                        );
                    }
                    if self.prefs.favorites.contains(&tool) && !compact {
                        p.text(
                            rect.right_top() + vec2(-3., 3.),
                            Align2::RIGHT_TOP,
                            ph::STAR,
                            Font::icon(d, 10.),
                            t.text_secondary,
                        );
                    }
                    if tool == Tool::MorePanels {
                        egui::Popup::menu(&resp).show(|ui| self.more_panels(ui, t, d, vm, cmds));
                    } else if resp.clicked() && cmd.is_ok() {
                        self.invoke(ui.ctx(), tool, vm, cmds);
                    }
                    if contextual.is_none() {
                        resp.dnd_set_drag_payload(tool);
                        if resp
                            .dnd_hover_payload::<Tool>()
                            .is_some_and(|src| *src != tool && items.contains(src.as_ref()))
                        {
                            p.vline(rect.left(), rect.y_range(), Stroke::new(2., t.accent));
                        }
                        if let Some(src) = resp.dnd_release_payload::<Tool>()
                            && *src != tool
                            && items.contains(src.as_ref())
                        {
                            self.prefs.tab_pref_mut(self.prefs.workspace,group)
                                .reorder(group, *src, tool);
                            self.changed = true;
                        }
                        resp.context_menu(|ui| self.context(ui, group, tool));
                    } else {
                        resp.context_menu(|ui| {
                            if ui
                                .button(if self.prefs.favorites.contains(&tool) {
                                    "从收藏移除"
                                } else {
                                    "添加到收藏"
                                })
                                .clicked()
                            {
                                self.prefs.favorite(tool);
                                self.changed = true;
                                ui.close();
                            }
                        });
                    }
                    resp.on_hover_ui(|ui| {
                        let title = tool.binding().map_or_else(
                            || name.clone(),
                            |a| format!("{}   {}", name, vm.shortcuts.label(a)),
                        );
                        ui.label(RichText::new(title).font(Font::strong(d)));
                        ui.label(
                            RichText::new(cmd.err().unwrap_or_else(|| tool.hint()))
                                .font(Font::body(d))
                                .color(t.text_secondary),
                        );
                    });
                }
            }
            if !compact || panel.folded {
                let label_rect = if panel.folded {
                    bounds
                } else {
                    Rect::from_min_max(
                        pos2(left, bounds.bottom() + 1.),
                        pos2(left + width, row.bottom() - 2.),
                    )
                };
                let resp = ui.interact(
                    label_rect,
                    ui.scope_id().with(("ribbon-panel", group, ix)),
                    Sense::click(),
                );
                let popup = egui::Popup::menu(&resp);
                if resp.hovered()
                    || popup.is_open()
                    || panel.folded && panel.tools.iter().any(|x| Some(*x) == hot)
                {
                    p.rect_filled(label_rect, 4., t.bg_hover);
                }
                let stacked = panel.folded && !compact && bounds.height() >= d.px(48.);
                if stacked {
                    p.text(
                        pos2(bounds.center().x, bounds.top() + d.px(19.)),
                        Align2::CENTER_CENTER,
                        panel.tools[0].label(vm).0,
                        Font::icon(d, 23.),
                        t.accent,
                    );
                }
                let y = if stacked {
                    bounds.bottom() - d.px(12.)
                } else {
                    label_rect.center().y
                };
                let title = if panel.title == "布局" {
                    match (current_layout(ui.ctx()), width < d.px(90.)) {
                        ((_, true), _) => "经典布局",
                        ((LayoutPreset::Floating, _), true) => "悬浮布局",
                        ((LayoutPreset::Docked, _), true) => "停靠布局",
                        ((LayoutPreset::Hybrid, _), true) => "混合布局",
                        ((LayoutPreset::Floating, _), _) => "布局 · 悬浮",
                        ((LayoutPreset::Docked, _), _) => "布局 · 停靠",
                        ((LayoutPreset::Hybrid, _), _) => "布局 · 混合",
                    }
                } else {
                    panel.title
                };
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title)
                });
                let show_arrow = width > d.px(11. * title.chars().count() as f32 + 19.);
                p.text(
                    pos2(
                        label_rect.center().x - if show_arrow { d.px(6.) } else { 0. },
                        y,
                    ),
                    Align2::CENTER_CENTER,
                    title,
                    Font::meta(d),
                    t.text_secondary,
                );
                if show_arrow {
                    let half = d.px(5.5 * title.chars().count() as f32);
                    p.text(
                        pos2(label_rect.center().x + half + d.px(2.), y),
                        Align2::CENTER_CENTER,
                        ph::CARET_DOWN,
                        Font::icon(d, 10.),
                        t.text_secondary,
                    );
                }
                popup.show(|ui| match panel.title {
                    "布局" => self.layout_menu(ui, vm, cmds),
                    "分析" => self.section_menu(
                        ui,
                        &[
                            Tool::Distance,
                            Tool::SpatialQuery,
                            Tool::Dimensions,
                            Tool::ClearDimensions,
                        ],
                        vm,
                        cmds,
                    ),
                    "对象" => self.section_menu(
                        ui,
                        &[Tool::Select, Tool::Focus, Tool::Reveal, Tool::Fit],
                        vm,
                        cmds,
                    ),
                    "面板" => {
                        self.section_menu(ui, &[Tool::Browse, Tool::Properties], vm, cmds);
                        self.more_panels(ui, t, d, vm, cmds);
                    }
                    _ => self.section_menu(ui, panel.tools, vm, cmds),
                });
            }
            left += width + gap;
        }
        if plan.shown < plan.panels.len() {
            let rect = Rect::from_min_size(
                pos2(left - if plan.shown > 0 { gap / 2. } else { 0. }, top),
                vec2(d.px(36.), button_h),
            );
            let response = ui
                .put(
                    rect,
                    Button::new(RichText::new("更多").font(Font::label(d))).frame(false),
                )
                .on_hover_text("更多工具组");
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "更多工具组")
            });
            let compact_view = group == VIEW && contextual.is_none() && row.width() < d.px(590.);
            egui::Popup::menu(&response).show(|ui| {
                if compact_view {
                    self.compact_menu(ui, vm, cmds);
                    return;
                }
                for panel in &plan.panels[plan.shown..] {
                    ui.label(RichText::new(panel.title).color(t.text_secondary));
                    if panel.title == "布局" {
                        self.layout_menu(ui, vm, cmds);
                    } else {
                        self.section_menu(ui, panel.tools, vm, cmds);
                    }
                }
            });
            left += layout::MORE * scale;
        }
        let customize = Rect::from_center_size(
            pos2(row.right() - d.px(19.), row.center().y),
            vec2(d.px(34.), d.px(33.)),
        );
        if contextual.is_some() {
            if ui
                .put(customize, Button::new(ph::X).frame(false))
                .on_hover_text("返回常规功能区")
                .clicked()
            {
                self.context_tab = None;
            }
            return;
        }
        let button = ui
            .put(
                customize,
                Button::new(RichText::new(ph::SLIDERS_HORIZONTAL).font(Font::icon(d, 18.)))
                    .frame(false),
            )
            .on_hover_text("自定义功能区");
        egui::Popup::menu(&button).show(|ui| self.customize(ui, group, vm));
        if items.is_empty() {
            p.text(
                row.left_center() + vec2(10., 0.),
                Align2::LEFT_CENTER,
                "本页工具已隐藏，可从右侧自定义菜单恢复",
                Font::body(d),
                t.text_secondary,
            );
        } else if group == 1 && customize.left() - left > d.px(118.) {
            let r = Rect::from_center_size(
                customize.left_center() - vec2(d.px(57.), 0.),
                vec2(d.px(104.), d.px(30.)),
            );
            let button = ui.put(r, Button::new("命名视图"));
            egui::Popup::menu(&button)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.named_views(ui, vm, cmds));
        } else if group != 3 && customize.left() - left > d.px(145.) {
            let update = Rect::from_center_size(
                customize.left_center() - vec2(d.px(68.), 0.),
                vec2(d.px(112.), d.px(30.)),
            );
            let mut slot = ui.new_child(egui::UiBuilder::new().max_rect(update));
            if slot
                .add_enabled(
                    vm.data_source_ok,
                    Button::new(format!("{}  模型更新", ph::ARROWS_CLOCKWISE))
                        .min_size(update.size()),
                )
                .clicked()
            {
                self.invoke(ui.ctx(), Tool::Update, vm, cmds);
            }
        }
    }

    fn selection_changed(&mut self, selection: &crate::vm::Selection) -> bool {
        self.selection_at_open
            .get_or_insert_with(|| selection.clone())
            != selection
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
        if self.open && self.selection_changed(&vm.selection) {
            self.open = false;
            self.focus = false;
            ui.memory_mut(|m| m.surrender_focus(Self::input_id()));
        }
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
                        .hint_text("查找命令 · 名称、关键词或英文"),
                );
                if std::mem::take(&mut self.focus) {
                    r.request_focus();
                }
                let needle = self.filter.trim().to_lowercase();
                let results: Vec<_> = catalogue()
                    .filter(|tool| tool.matches_query(vm, &needle))
                    .collect();
                let mut groups = if needle.is_empty() {
                    vec![
                        ("收藏", self.prefs.favorites.clone()),
                        ("最近使用", self.prefs.recent.clone()),
                    ]
                } else {
                    vec![("搜索结果", results)]
                };
                let selected = format!("当前选择  ·  {} 项", vm.selection.len());
                if needle.is_empty() && !vm.selection.is_empty() {
                    groups.insert(
                        0,
                        (
                            selected.as_str(),
                            vec![
                                Tool::Focus,
                                Tool::Properties,
                                Tool::Show,
                                Tool::Hide,
                                Tool::Isolate,
                            ],
                        ),
                    );
                }
                let available: Vec<_> = groups
                    .iter()
                    .flat_map(|(_, tools)| tools.iter().copied())
                    .filter(|tool| tool.intent(vm).is_ok())
                    .collect();
                let len = available.len();
                let step = ui.input_mut(|i| {
                    if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                        1
                    } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                        -1
                    } else {
                        0
                    }
                });
                let edited = r.changed();
                if edited || self.cursor >= len {
                    self.cursor = 0;
                }
                if len > 0 {
                    self.cursor = (self.cursor as isize + step).rem_euclid(len as isize) as usize;
                    self.preview = Some(available[self.cursor]);
                }
                ui.label(
                    RichText::new("↑ ↓ 选择    Enter 执行    Esc 关闭")
                        .font(Font::micro(d))
                        .color(t.text_muted),
                );
                let mut index = 0;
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
                                ui.label(
                                    RichText::new(if needle.is_empty() {
                                        "暂无命令"
                                    } else {
                                        "未找到命令，试试「测距」或「fit」"
                                    })
                                    .color(t.text_muted),
                                );
                            }
                            for tool in items {
                                ui.horizontal(|ui| {
                                    let icon = tool.label(vm).0;
                                    let name = tool.action_label(vm, ui.ctx());
                                    let fav = self.prefs.favorites.contains(&tool);
                                    let enabled = tool.intent(vm);
                                    let active = enabled.is_ok() && self.cursor == index;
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
                                        .selected(active)
                                        .frame(active),
                                    );
                                    if r.hovered()
                                        && enabled.is_ok()
                                        && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO)
                                        && step == 0
                                        && !enter
                                    {
                                        self.preview = Some(tool);
                                        self.cursor = index;
                                    }
                                    if active && (step != 0 || edited) {
                                        r.scroll_to_me(None);
                                    }
                                    if enabled.is_ok() {
                                        if r.clicked() || (enter && active) {
                                            self.invoke(ui.ctx(), tool, vm, cmds);
                                        }
                                        index += 1;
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
        if !self.open {
            self.selection_at_open = None;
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
    fn increment_records_uses_only_a_single_selected_increment_node() {
        let mut vm = WorkbenchVm::default();
        let site = crate::RefU64::from_two_nums(24384, 103641);
        vm.selection = crate::vm::Selection::single(site);
        vm.selection_noun = Some("site".into());
        assert!(matches!(Tool::Records.command(&vm), Ok(Cmd::ViewNodeChanges(id)) if id == site));
        vm.selection = crate::vm::Selection::from_ordered(&[site, 2.into()]);
        assert!(matches!(
            Tool::Records.command(&vm),
            Ok(Cmd::FocusPane(Pane::IncrementRecords))
        ));
        vm.selection = crate::vm::Selection::single(site);
        vm.selection_noun = Some("ZONE".into());
        assert!(matches!(Tool::Records.command(&vm), Ok(Cmd::ViewNodeChanges(id)) if id == site));
        vm.selection = Default::default();
        assert!(matches!(
            Tool::Records.command(&vm),
            Ok(Cmd::FocusPane(Pane::IncrementRecords))
        ));
    }

    #[test]
    fn named_views_keep_the_same_width_after_saving_and_confirming_delete() {
        let ctx = egui::Context::default();
        let vm = WorkbenchVm {
            project: "long-project-".repeat(12),
            ..Default::default()
        };
        let key = super::super::workspace::project_key(&vm);
        let name = "long-view-".repeat(4);
        let mut state = State::default();
        let mut commands = Vec::new();
        for count in [0, 1, 2, 64] {
            for i in 0..count {
                let label = if i == 0 {
                    name.clone()
                } else {
                    format!("V{i}")
                };
                state
                    .prefs
                    .views
                    .entry(key.clone())
                    .or_default()
                    .insert(label, "broken".into());
            }
            state.delete_view = (count == 2).then_some(name.clone());
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1366., 768.),
                )),
                ..Default::default()
            });
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("named-tests"),
                egui::UiBuilder::new().max_rect(ctx.content_rect()),
            );
            state.named_views(&mut ui, &vm, &mut commands);
            assert!(
                (ui.min_rect().width() - 248.).abs() < 1.,
                "count {count}: {:?}",
                ui.min_rect()
            );
            ctx.end_pass().textures_delta.clear();
        }
        assert!(commands.is_empty());
    }

    #[test]
    fn invalid_named_views_do_not_reach_the_camera() {
        let mut pose = crate::CameraPose {
            position: [1., 2., 3.],
            rotation: [0., 0., 0., 1.],
            focus: [0.; 3],
            ortho_height: Some(80.),
        };
        assert_eq!(
            decode_pose(&serde_json::to_string(&pose).unwrap()),
            Some(pose)
        );
        pose.rotation = [0.; 4];
        assert!(decode_pose(&serde_json::to_string(&pose).unwrap()).is_none());
        assert!(decode_pose("bad").is_none());
    }
    #[test]
    fn quick_commands_expire_even_when_the_new_selection_has_the_same_length() {
        let mut state = State::default();
        let single = |n: u64| crate::vm::Selection::from_ordered(&[n.into()]);
        state.summon(egui::Pos2::ZERO);
        assert!(!state.selection_changed(&single(1)));
        assert!(!state.selection_changed(&single(1)));
        assert!(state.selection_changed(&single(2)));
        state.summon(egui::Pos2::ZERO);
        assert!(!state.selection_changed(&single(2)));
        assert!(state.selection_changed(&Default::default()));
    }

    #[test]
    fn short_windows_allow_reopening_tools_without_affecting_the_normal_layout() {
        let mut state = State::default();
        state.fit_height(true);
        assert_eq!(state.mode(), Mode::Tabs);
        state.switch_tab(1);
        state.fit_height(true);
        assert_eq!(state.mode(), Mode::Compact);
        state.set_focused(true);
        assert_eq!(state.mode(), Mode::Tabs);
        state.set_focused(false);
        assert_eq!(state.mode(), Mode::Compact);
        state.fit_height(false);
        assert_eq!(state.mode(), Mode::Expanded);
    }

    #[test]
    fn focus_view_never_persists_an_incidental_fold() {
        let mut state = State::default();
        state.set_mode(Mode::Compact);
        let saved = state.prefs.clone();
        state.set_focused(true);
        assert_eq!(state.mode(), Mode::Tabs);
        state.switch_tab(2);
        assert_eq!(state.mode(), Mode::Compact);
        state.toggle_fold();
        assert_eq!(state.prefs.mode, saved.mode);
        state.set_focused(false);
        assert_eq!(state.mode(), Mode::Compact);
        assert_eq!(state.active(), 2);
    }

    #[test]
    fn ribbon_mode_round_trips_and_folded_tabs_reopen_in_the_previous_mode() {
        let mut s = State::new(Preferences::default());
        let d = Density::Standard;
        assert_eq!(d.title_bar_h() + s.height(d) + 2., 154.);
        s.set_mode(Mode::Compact);
        assert_eq!(s.height(d) + 1., 76.);
        s.toggle_fold();
        assert_eq!(d.title_bar_h() + s.height(d) + 2., 66.);
        let mut loaded = State::new(s.prefs);
        loaded.switch_tab(1);
        assert_eq!(loaded.active(), 1);
        assert_eq!(loaded.prefs.mode, Mode::Compact);
        assert!(loaded.changed);
    }

    #[test]
    fn old_layout_opens_new_engineering_tab_without_changing_existing_order(){
        let mut initial=serde_json::to_value(Preferences::default()).unwrap();
        initial.as_object_mut().unwrap().remove("engineering_tabs");
        let mut saved:Preferences=serde_json::from_value(initial).unwrap();
        let last=TABS.len()-1;
        assert_eq!(saved.tab_pref(0,last).items(last).len(),8);
        let first=GROUPS[last][0];let second=GROUPS[last][1];
        saved.tab_pref_mut(0,last).reorder(last,first,second);
        let restored=State::new(serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap());
        assert_eq!(restored.prefs.tab_pref(0,last).items(last)[0],second);
        assert_eq!(restored.prefs.tab_pref(0,0).items(0),GROUPS[0]);
    }
    #[test]
    fn bad_saved_orders_cannot_duplicate_commands_or_mix_tabs() {
        let mut p = Preferences::default();
        p.workspace = 100;
        p.tab_pref_mut(0,0).order = Some(vec![Tool::Browse, Tool::Check, Tool::Browse, Tool::Spool]);
        p.expanded_mode = Mode::Tabs;
        let s = State::new(p);
        assert_eq!(s.prefs.workspace, 2);
        assert_eq!(s.prefs.tab_pref(0,0).items(0), [Tool::Browse, Tool::Spool]);
        assert_eq!(s.prefs.expanded_mode, Mode::Expanded);
    }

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
        assert_eq!(state.active(), VIEW);
    }
    #[test]
    fn tab_customization_is_local_and_resettable() {
        let mut p = Preferences::default();
        p.tab_pref_mut(0,0).reorder(0, Tool::RoomTree, Tool::Browse);
        assert_eq!(p.tab_pref(0,0).items(0)[0], Tool::RoomTree);
        assert_eq!(p.tab_pref(1,0).items(0)[0], Tool::Browse);
        *p.tab_pref_mut(0,0) = Tab::default();
        assert_eq!(p.tab_pref(0,0).items(0), GROUPS[0]);
    }
}

#[test]
fn command_keywords_match_across_languages() {
    let vm = WorkbenchVm::default();
    assert!(Tool::Distance.matches_query(&vm, "测量 distance"));
    assert!(Tool::Theme.matches_query(&vm, "亮色"));
    assert!(!Tool::Hide.matches_query(&vm, "隐藏 all"));
}

#[test]
fn layout_switch_is_searchable_in_both_directions_and_presets_are_unique() {
    let ctx = egui::Context::default();
    let vm = WorkbenchVm::default();
    for word in ["经典", "旧版", "新版", "classic"] {
        assert!(catalogue().any(|t| t == Tool::Classic && t.matches_query(&vm, word)));
    }
    assert_eq!(Tool::Classic.action_label(&vm, &ctx), "切换到经典布局");
    ctx.data_mut(|m| {
        m.insert_temp(
            egui::Id::unique("wb-layout-mode"),
            (LayoutPreset::Docked, true),
        )
    });
    assert_eq!(Tool::Classic.action_label(&vm, &ctx), "返回新版布局");
    for tool in [Tool::Hybrid, Tool::Floating, Tool::Docked, Tool::Classic] {
        assert_eq!(catalogue().filter(|t| *t == tool).count(), 1);
    }
}

impl Preferences {
    fn tab_pref(&self,space:usize,group:usize)->&Tab{
        if group==6{&self.engineering_tabs[space]}else{&self.groups[space][group]}
    }
    fn tab_pref_mut(&mut self,space:usize,group:usize)->&mut Tab{
        if group==6{&mut self.engineering_tabs[space]}else{&mut self.groups[space][group]}
    }
}
