use aios_core::RefU64;

use crate::style::tokens::Status;
use crate::virtual_hole::VirtualHoleStatus;

/// 当前用户的详细信息（标题栏右侧用户徽章 + hover 详情卡）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserProfileVm {
    /// 登录账号（如 `KANGWP`）。
    pub user_name: String,
    /// 中文姓名（来自普华人员表 `pb_human.Name`，离线可能为空）。
    pub chinese_name: String,
    /// 所属专业（来自 `/forward` 或 `/get_user`）。
    pub user_major: String,
    /// 是否设计人员。
    pub b_designer: bool,
    /// 是否已通过服务端登录认证（`/forward` Bearer 或会话）。
    pub authenticated: bool,
    /// 认证来源说明（如 `普华跳转 (/forward)`、`服务会话 (/get_user)`、`未认证（匿名访问）`）。
    pub auth_source: String,
}

impl UserProfileVm {
    /// 标题栏右侧徽章展示名称：同时有中文名与账号且不同时展示 `中文名 (账号)`，
    /// 否则取非空中文名 / 账号 / 回退文案。
    pub fn badge_label(&self, fallback: &str) -> String {
        let user = self.user_name.trim();
        let chinese = self.chinese_name.trim();
        match (chinese.is_empty(), user.is_empty()) {
            (false, false) if chinese != user => format!("{chinese} ({user})"),
            (false, _) => chinese.to_owned(),
            (true, false) => user.to_owned(),
            (true, true) => {
                let fb = fallback.trim();
                if fb.is_empty() {
                    "user".to_owned()
                } else {
                    fb.to_owned()
                }
            }
        }
    }

    /// 头像圆圈中的单字符首字母（取中文名首字或账号首字符大写）。
    pub fn avatar_initial(&self, fallback: &str) -> String {
        let source = self
            .chinese_name
            .trim()
            .chars()
            .next()
            .or_else(|| self.user_name.trim().chars().next())
            .or_else(|| fallback.trim().chars().next())
            .unwrap_or('U');
        source.to_uppercase().collect()
    }

    pub fn role_label(&self) -> &'static str {
        if !self.authenticated {
            "—"
        } else if self.b_designer {
            "设计人员"
        } else {
            "普通用户"
        }
    }
}

/// 前端 / 模型后端（aios-database）/ 数据服务（rs-server）版本与构建摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceVersionsVm {
    pub loading: bool,
    pub backend_version: String,
    pub backend_build_id: String,
    pub backend_e3d_model_build_id: String,
    pub backend_e3d_io_build_id: String,
    pub backend_e3d_attlib_build_id: String,
    pub backend_read_mode: String,
    pub backend_data_face: String,
    pub backend_started_at: String,
    pub backend_error: Option<String>,
    pub data_service_version: String,
    pub data_service_error: Option<String>,
}

impl ServiceVersionsVm {
    /// 从 `/api/v1/health` 快照同步后端版本与构建标识，并清除上一次后端查询错误。
    pub fn apply_health(&mut self, health: &crate::task_queue::Health) {
        self.backend_version = health.version.trim().to_owned();
        self.backend_build_id = health.build_id.trim().to_owned();
        self.backend_e3d_model_build_id = health.e3d_model_build_id.trim().to_owned();
        self.backend_e3d_io_build_id = health.e3d_io_build_id.trim().to_owned();
        self.backend_e3d_attlib_build_id = health.e3d_attlib_build_id.trim().to_owned();
        self.backend_read_mode = health
            .data_read_mode
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned();
        self.backend_data_face = health.data_face.trim().to_owned();
        self.backend_started_at = health.started_at.trim().to_owned();
        self.backend_error = None;
    }

    /// 统一版本号显示格式（补齐前导 `v`，空串显示 `—`）。
    pub fn display_version(raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            "—".to_owned()
        } else if trimmed.starts_with('v') || trimmed.starts_with('V') {
            trimmed.to_owned()
        } else {
            format!("v{trimmed}")
        }
    }
}

/// 主工作台视图模型（外壳字段随 M1 各视图逐步补齐）。
///
/// 外壳原则：宁可少一格，也不摆一个永远是 0 的假数字。所以 gen-model 侧口径的
/// 已应用 sesno / 文件 sesno / 待更新批次 / 待重试单元不进这里，等 M4-4 定下
/// 两仓库的数据边界后再补。
#[derive(Debug, Clone, PartialEq)]
pub struct PickHit {
    /// 隐式直段共享 BRAN 编号，测点还需记住实际命中的段。
    pub segment: Option<crate::TubeSegment>,
    pub noun: String,
    pub refno: RefU64,
    pub point_mm: [f32; 3],
    pub distance_mm: f32,
    pub name: String,
}

/// The same id travels through the render queue and back to the requesting viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickRequest {
    pub id: u64,
    pub uv: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct PickResult {
    pub id: u64,
    pub hits: Vec<PickHit>,
}

#[derive(Debug, Clone)]
pub struct SelectionSummary {
    pub refno: RefU64,
    pub name: String,
    pub noun: String,
    pub dbnum: Option<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkbenchVm {
    pub shortcuts: crate::settings::shortcuts::Bindings,
    pub shortcuts_blocked: bool,
    /// 项目名（标题栏芯片 + 状态栏）。
    pub project: String,
    /// 项目代号（标题栏 + 状态栏），等宽渲染。
    pub project_code: String,
    /// 当前用户（标题栏右侧）。
    pub user: String,
    /// 当前用户的详细信息（标题栏右侧 user 徽章 hover 展示）。
    pub user_profile: UserProfileVm,
    pub account_loading: bool,
    pub account_failed: bool,
    pub account_epoch: u64,
    pub hole_import_error: Option<String>,
    pub hole_picking: bool,
    /// 数据源是否就绪（状态栏指示点）。
    pub data_source_ok: bool,
    /// 数据树、属性与三维都越过同一个增量刷新屏障后递增。自动化用它确认自己
    /// 观察的不是数据批次结束前的旧一帧。
    pub refresh_generation: u64,
    /// 有一次取回工作正在跑。菜单据此置灰，免得连点堆出几轮全量重载。
    pub get_work_busy: bool,
    pub background_monitoring: bool,
    /// 后台发现项目数据有变化、当前三维尚未取回时的详情（变化库号与原因）。`None` = 没有待取回的变化。
    /// 后台只提示不清场，三维要等用户点「取回工作」才更新。
    pub update_notice: Option<String>,
    /// 后台仍有未完成的工作：提示标「处理中」，不承诺新几何已就绪。
    pub update_processing: bool,
    /// 有一趟重新生成 / 清理模型正在跑（两件事共用这一位：都改模型库，服务端对重叠的根本来就
    /// 回 409）。它与取回工作互相置灰——两者都会大动三维，而重新生成 / 清理中途还会删库里的
    /// 产物，两条路交叉起来说不清谁踩了谁。eye 不受影响：显示 / 隐藏改的只是画面。
    pub regen_busy: bool,
    /// 本期执行范围内两枚水位（数据水位 / 模型水位）各落后文件多少；`None` = 还没取到过
    /// 队列快照，那一行整个不画。
    ///
    /// 摆在取回工作旁边，是为了把两个入口的分工说清楚：取回工作只取界面，
    /// 真要把水位推上去得走「模型更新」。它是提示不是判据——
    /// 数据来自 `/dbnums` 的上一拍轮询，只有那时那么新。界面上说「保存」不说
    /// 「会话」（ADR-0019），按水位说话、不说「待应用」（2026-09-08）。
    pub watermark_lag: Option<crate::task_queue::WatermarkLag>,
    /// 已加载元素计数（状态栏右侧）。
    pub element_count: usize,
    pub scene_empty: bool,
    /// 当前选择集（状态栏 + 属性视图跟随其 `primary`）。
    pub selection: Selection,
    /// 「把这个元素滚进模型树视野」的待办（M1-6 命令行定位、日志行回指）。
    ///
    /// 绘制层只读、消费不掉自己，由 App 在每帧 `show` 之后结算：目标那一行已经在
    /// `tree` 里就收掉，还不在就留到下一帧。**不是一次性的**——定位目标的祖先子层
    /// 是异步一层层回来的，只活一帧的话它会在行还不存在时被空手接走，树停在原地
    /// （ADR-0014）。
    pub tree_reveal: Option<RefU64>,
    /// 模型树（M1-2）。
    pub tree: TreeVm,
    /// Empty unless the user is filtering the already downloaded tree.
    pub tree_filter: String,
    pub suspended_tree_filter: Option<String>,
    pub tree_scope: crate::workbench::tree::TreeScope,
    pub tree_matches: Vec<RefU64>,
    pub isolated: bool,
    /// One frame of ordered, visible, distinct ray intersections. Some(empty)
    /// is a genuine background click, distinct from not receiving a reply.
    pub pick_result: Option<PickResult>,
    /// Changes when the camera, geometry or visibility invalidates a ray's ordered hits.
    pub pick_revision: u64,
    pub measuring: bool,
    pub measurement: crate::measurement::Session,
    /// Column-major world-to-clip transform of the current 3D texture.
    pub camera_pose: Option<crate::CameraPose>,
    pub hide_selection_toolbar: bool,
    pub selection_bounds_mm: Option<(RefU64, [[f32; 3]; 2])>,
    pub measurement_projection: Option<[[f32; 4]; 4]>,
    pub selection_summary: Vec<SelectionSummary>,
    /// 属性视图（M1-3）。
    pub props: PropsVm,
    /// 选中元素的房间归属（右键「查看所属房间」子菜单与「房间」页签共用），
    /// 随 `selection.primary` 与属性同拍预取。
    pub rooms: RoomVm,
    /// 房间归属编辑的异步预检与只读数据独立。键包括构件及可确认的原房间。
    pub room_edit_access: RoomEditAccess,
    /// 「房间」页签聚焦房间的详情，预览或进入房间后由宿主填。
    pub room_detail: RoomDetailVm,
    /// 「房间树」面板（plant3d-web「房间」页签移植）：在册房间平铺一层，展开一间房是服务端聚合的
    /// 房间 → 专业 → 最小交付单元类型 → 单元 → 构件。行由宿主按展开状态展平，绘制层逐帧只读。
    pub room_tree: RoomTreeVm,
    pub room_range: crate::room_range::Results,
    /// 「PBS 树」面板（plant3d-web「PBS」页签移植，ADR-0037）：gen-model 服务端建好的 PBS 树，逐层懒加载。
    /// 行由宿主按展开状态展平，绘制层逐帧只读。
    pub pbs_tree: PbsTreeVm,
    /// 「Spooling」面板（卷管 / 管段）：`SPLDRG` / `SPOOL` / `PSPOOL` / `HSPOOL` / `FIELD` / `PPIECE`
    /// 六类平铺。不挂在模型树下——spool 的 owner 链不经过 `SITE`，从 SITE 根出发的树
    /// 永远看不到它。数据面见 `plant_ui_data::spooling`。
    pub spooling: SpoolingVm,
    /// 尺寸标注层（计划 B2–B4）：视口此刻挂着哪条 BRAN 的尺寸标注、到了哪一步。
    /// 不跟选中走——右键「查看尺寸标注」才换，之后换选中它照样挂着。
    pub dimensions: DimensionsVm,
    /// 同一分支重新打开只唤起面板，刷新仍使用独立请求代次。
    pub dimensions_open: u64,
    pub dimensions_refreshing: bool,
    pub dimensions_refresh_error: Option<String>,
    /// 主选中能挂尺寸标注的 BRAN（自己是 BRAN，或所在 BRAN；计划 B2 / D3）。视口右键
    /// 菜单作用于主选中，而「它是不是管道元素」只有宿主对着已加载的树才答得出，所以随
    /// 选中与树的变化由宿主填。`None` = 主选中不是管道元素，或者它还不在已加载的树里。
    pub selection_branch: Option<RefU64>,
    /// 主选中的 PDMS 类型（`FRMW` 等）。视口右键菜单作用于主选中，而「这一行是不是
    /// 房间节点」只有树那侧知道；随选中由宿主填，`None` = 主选中不在已加载的树里。
    pub selection_noun: Option<String>,
    /// 全部在册房间的 refno 集合（`room_panel_relate` 的 `in` 侧去重）。右键菜单靠它
    /// 认出「这一行是房间」。
    ///
    /// 不能只看 `noun == "FRMW"`：全库 `FRMW` 有七千多行，里头既有房间也有结构框架
    /// （`/MDS/FT03H/3-FRMW1` 这类）。只有登记在 `room_panel_relate` 里的才是房间。
    /// 230 行级，宿主取一次就够，之后纯内存判定——右键菜单要当帧画出来。
    ///
    /// **集合里放的是房间，不是面板**：边表方向是 `in` = 房间、`out` = 面板（`PANE`），
    /// 树上的房间节点是 `in` 那一头。早期版本直接收集 `(out, in)` 元组成 map，键落到了
    /// 面板上，于是拿房间 refno 去 `contains_key` 恒不命中，菜单永远不出现。
    pub room_refnos: std::collections::HashSet<RefU64>,
    /// 主选中下一次点眼睛会让它出来吗。视口右键菜单靠它决定房间那一项出「查看」还是「隐藏」。
    ///
    /// 与 [`TreeRowVm::next_visible`] 同一条理由：含在途方向，不只是「三维此刻画成什么样」。
    /// 与 `selection_noun` 同源，都由宿主在 `sync_selection_branch` 里算好；无选中时默认
    /// `true`（出「查看」）。
    pub selection_next_visible: bool,
    /// 实际渲染回执的选集摘要，仅在选择或可见性变化时重算。
    pub display: SelectionDisplay,
    /// 当前项目已查询失败或明确查空的范围。消息只含安全的用户文案。
    pub display_issues: std::collections::HashMap<RefU64, DisplayIssue>,
    /// 命令交互视图。
    pub command: CommandVm,
    /// 标题栏搜索框的查询结果。
    pub search: SearchVm,
    /// 应用运行日志。
    pub logs: LogsVm,
    pub jobs: crate::workbench::jobs::History,
    /// 三维视口的画面（M1-5 是占位纹理，M3 换成 Bevy 的渲染目标）。
    /// `None` = 还没有可画的东西。
    pub view3d: Option<View3dVm>,
    /// 正在进行的房间视图（隔离 + 取景）。`Some` 时视口 HUD 挂房间徽章与
    /// 「退出」入口；退出隔离或重连时由宿主清掉。
    pub room_view: Option<RoomViewVm>,
    pub room_appearance: crate::room_space::RoomAppearance,
    pub room_label: Option<(String, [f32; 3])>,
    /// 「虚拟孔洞」页签（ADR-0031 阶段一 / 阶段二）。会话状态（孔洞、映射、布尔
    /// 结果）归宿主的 `VirtualHoleSession`；这里只放绘制层需要的只读投影。
    pub virtual_holes: VirtualHolesVm,
    /// eye 查询和增量 mesh 装载的短状态；完成/失败由宿主延时清除。
    pub model_load: Option<ModelLoadVm>,
    /// 任何目标还在查询或装载时可停止，和当前选集无关。
    pub scene_loading: bool,
    /// 任务队列在状态栏上的那一格。
    pub queue: QueueStatusVm,
    /// 当前项目接入点（状态栏那枚数据库芯片点开后的内容）。
    pub access_point: AccessPointVm,
    /// 导航历史在命令栏那两枚箭头上的只读投影。栈本身归宿主。
    pub nav: NavHistoryVm,
    /// 前端 / 模型后端 / 数据服务的版本与构建信息（「关于」弹窗与顶栏版本角标使用）。
    pub versions: ServiceVersionsVm,
}

/// 导航历史的只读投影：绘制层只需要「能不能退 / 进」、目标叫什么、右键列表画哪几条。
///
/// 栈与游标都在宿主手上（`Cmd::Navigate` 的处置方），这里是每次变化后同步过来的
/// 一份快照——不在这里做任何推进，按下去发命令就完了。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NavHistoryVm {
    /// 由旧到新。
    pub entries: Vec<NavEntryVm>,
    /// 此刻站在哪一条上。`None` = 栈空。
    pub cursor: Option<usize>,
}

/// 历史栈上的一条在界面上的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavEntryVm {
    /// 主选中的显示名（`noun name`；树上还没有它时退回 refno）。多选时带余量 `+N`。
    pub label: String,
    /// 主选中的 PDMS 类型，右键列表的行首图标按它取（`workbench::noun_icon`）。
    pub noun: String,
    /// 记录那一刻的激活页签；hover 文案与右键列表的右栏写它。
    pub pane: Option<crate::workbench::Pane>,
}

impl NavHistoryVm {
    /// 后退一步会落到哪一条；`None` = 没有可后退的位置。
    pub fn back_target(&self) -> Option<&NavEntryVm> {
        let cursor = self.cursor?;
        cursor.checked_sub(1).and_then(|i| self.entries.get(i))
    }

    /// 前进一步会落到哪一条；`None` = 没有可前进的位置。
    pub fn forward_target(&self) -> Option<&NavEntryVm> {
        let cursor = self.cursor?;
        self.entries.get(cursor + 1)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 一个项目接入点在界面上的样子：这一刻**实际生效**的那组地址与身份。
///
/// 全部由宿主从运行配置解出来填进来，不是任何一份配置文件的字面值——两者本来就
/// 可能不一样，而分辨它们正是这块面板存在的理由。口令不进这里，界面任何一处都
/// 不显示它。
#[derive(Debug, Clone, Default)]
pub struct AccessPointVm {
    /// 模型本体库的实际连接串。
    pub db_url: String,
    pub namespace: String,
    pub database: String,
    /// 当前 MDB 名（带前导 `/`）。配空时为空串，不摆一个谁都不是的 `/`。
    pub mdb: String,
    pub user: String,
    pub model_api_url: String,
    pub data_api_url: String,
    /// 这一刻实际生效的供数模式（ADR-0026）。设置里那一格可能被 `PLANT_READ_FACE`
    /// 压过，这里报的是真正在用的那一面，不是文件里写的。
    pub read_face: crate::settings::ReadFaceKind,
    /// 这组配置来自哪儿。`get_db_option()` 在没人注入配置时会**静默回落**去读工作
    /// 目录的 `DbOption.toml`——不把来源说出来，人就没法知道自己连到了哪儿。
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelLoadVm {
    Resolving(String),
    Loading {
        label: String,
        done: usize,
        total: usize,
    },
    Success(String),
    Empty(String),
    Failed(String),
}

impl ModelLoadVm {
    pub fn label(&self) -> &str {
        match self {
            Self::Resolving(label)
            | Self::Loading { label, .. }
            | Self::Success(label)
            | Self::Empty(label)
            | Self::Failed(label) => label,
        }
    }

    pub fn fraction(&self) -> Option<f32> {
        match self {
            Self::Resolving(_) => None,
            Self::Loading { done, total, .. } if *total > 0 => {
                Some((*done as f32 / *total as f32).clamp(0.0, 1.0))
            }
            Self::Loading { .. } => None,
            Self::Success(_) | Self::Empty(_) => Some(1.0),
            Self::Failed(_) => Some(1.0),
        }
    }
}

/// 状态栏上的队列计数。队列视图被折起时由它叫住人，**不重复面板上的明细**
/// ——同一组数字两处渲染就是两处维护。
#[derive(Debug, Clone, Default)]
pub struct QueueStatusVm {
    /// Last finished batch and newest incident from this project's filtered snapshot.
    pub latest: Option<(u32, crate::task_queue::Phase)>,
    pub project: String,
    pub recent_tasks: Vec<crate::task_queue::TaskNotice>,
    pub incident: Option<(u32, String)>,
    pub unavailable: bool,
    /// 还没干完的行数：运行中 + 排队中。
    pub active: usize,
    pub paused: bool,
    /// 快照里属于别的项目、因此没画上去的条目数。跨项目过滤不许无声——
    /// 不然人会对着一块空面板怀疑服务没连上。
    pub filtered_out: usize,
    /// 本项目的历史行里缺 dbnum、连行都拼不出来的条数。契约破损不许无声——
    /// 它与跨项目过滤是两回事，分开报。
    pub malformed: usize,
    /// 已达重试上限、自动路径永不再碰的交付单元数。**不并进 `active`**：
    /// 那一格是「还有活在干」，而死信恰恰是「不会再有人干它了」，非人工不动。
    pub dead_letters: usize,
    /// 是否读到过队列快照。没有快照时显示等待状态。
    pub known: bool,
}

/// 模型树的选择集。有序：批量动作的日志文案与将来的导出都要复现用户点选的先后。
///
/// 字段私有——`anchor`、`cursor` 与 `items` 的一致性只在这个文件里维护。三种落点
/// （普通点 / Ctrl 点 / Shift 点）由绘制层算出**结果**整体交出（`TreeCmd::SetSelection`），
/// App 侧不复原语义：区间要按可见行序算，那个序只有绘制层手上的 rows 才有。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    items: Vec<RefU64>,
    /// Shift 区间的支点。它不跟着最后一次点击走，而是停在最初那一下——
    /// 连着 Shift 点几下都该以最初那一下为准，Ctrl 点掉一个之后也不该漂。
    anchor: Option<RefU64>,
    /// 主选中：最后一次点中的那一个，属性视图与状态栏跟着它。
    ///
    /// 与 `anchor` 分成两个字段，是因为 Shift 区间之后两者必然分开：支点停在
    /// 起点，而用户刚点的是终点。合用一个字段的话，行表 `[1,2,3,4,5]` 上点行 4
    /// 再 Shift 点行 2，属性面板会去显示行 4。
    cursor: Option<RefU64>,
}

impl Selection {
    pub fn from_ordered(refnos: &[RefU64]) -> Self {
        let mut seen = std::collections::HashSet::new();
        let items: Vec<_> = refnos.iter().copied().filter(|r| seen.insert(*r)).collect();
        Self {
            anchor: items.first().copied(),
            cursor: items.last().copied(),
            items,
        }
    }

    pub fn append(&mut self, refno: RefU64) {
        if !self.contains(refno) {
            self.items.push(refno);
        }
        self.cursor = Some(refno);
        self.anchor = Some(refno);
    }

    pub fn single(refno: RefU64) -> Self {
        Self {
            items: vec![refno],
            anchor: Some(refno),
            cursor: Some(refno),
        }
    }

    /// Ctrl 点：加进来或去掉。点掉的若正好是支点或主选中，两者各自顺延到剩下的末位。
    pub fn toggle(&mut self, refno: RefU64) {
        if let Some(i) = self.items.iter().position(|r| *r == refno) {
            self.items.remove(i);
            if self.anchor == Some(refno) {
                self.anchor = self.items.last().copied();
            }
            if self.cursor == Some(refno) {
                self.cursor = self.items.last().copied();
            }
        } else {
            self.items.push(refno);
            self.anchor = Some(refno);
            self.cursor = Some(refno);
        }
    }

    /// Shift 点：从锚到落点，按 `order` 给的**可见行序**取闭区间，整体替换。
    ///
    /// 替换而不是并入，是 Shift 的常规语义；要在已有选择上追加一段是 Ctrl+Shift，
    /// 那一档本轮不做。锚在区间选择后不动：连着 Shift 点几下都该以最初那一下为准。
    ///
    /// 锚或落点不在可见行里（被折叠进去了）就退化成单选——选中一段用户看不见的行
    /// 比少选更糟。
    pub fn range(&mut self, order: &[RefU64], to: RefU64) {
        let Some(anchor) = self.anchor else {
            *self = Self::single(to);
            return;
        };
        let (Some(a), Some(b)) = (
            order.iter().position(|r| *r == anchor),
            order.iter().position(|r| *r == to),
        ) else {
            *self = Self::single(to);
            return;
        };
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.items = order[lo..=hi].to_vec();
        self.cursor = Some(to);
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.anchor = None;
        self.cursor = None;
    }

    pub fn contains(&self, refno: RefU64) -> bool {
        self.items.contains(&refno)
    }

    /// 查看集合中的成员时，保留原始顺序与 Shift 区间的锚点。
    pub fn set_primary(&mut self, refno: RefU64) {
        if self.contains(refno) {
            self.cursor = Some(refno);
        }
    }

    pub(crate) fn scope_label(&self, verb: &str) -> String {
        match (verb, self.len()) {
            ("定位", n) if n > 1 => "定位主项".into(),
            (_, n) if n > 1 => format!("{verb} {n} 项"),
            _ => verb.into(),
        }
    }

    pub fn primary(&self) -> Option<RefU64> {
        self.cursor.or_else(|| self.items.last().copied())
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = RefU64> + '_ {
        self.items.iter().copied()
    }

    pub fn to_vec(&self) -> Vec<RefU64> {
        self.items.clone()
    }
}

/// 三维视口对绘制层就是一张纹理。M1-5 里它是磁盘上的占位图，M3 接回 Bevy 后
/// 换成每帧更新的渲染目标，这一层不用改。
#[derive(Debug, Clone, PartialEq)]
pub struct View3dVm {
    pub texture: egui::TextureId,
    /// 纹理的像素尺寸。视口要按它等比裁切铺满，不然图会被拉变形。
    pub size: egui::Vec2,
    /// true = Bevy 相机实时渲染目标；false = 独立壳的静态占位图。
    /// 工具栏只在 true 时出现——没有渲染器的壳里那排按钮按下去什么都不会发生。
    pub live: bool,
    /// 距离测量是否正在进行。真值只有宿主知道（测量状态机在 Bevy 侧），
    /// 绘制层拿它点亮工具栏上的尺子，不自己维护开关。
    pub measurement_active: bool,
    /// 相机的世界旋转，三列依次是 right / up / back（宿主世界系单位向量）。
    /// ViewCube 是一枚跟着相机转的正交小部件，它要的只有姿态，不要投影矩阵，
    /// 所以只发布这 9 个数。独立壳没有相机，恒等旋转就是「正对北面」的静态立方体。
    pub camera_rot: [[f32; 3]; 3],
    /// X / Y / Z 轴端标签在渲染纹理上的归一化 UV；轴尖出画或在相机身后时为 None。
    /// 投影只有宿主的相机做得了，绘制层拿到的已经是算完的位置。
    pub axis_labels: [Option<[f32; 2]>; 3],
    /// 地面网格一格代表多长，单位**毫米**（模型的真实尺度，不是渲染的世界单位）。
    /// 宿主的网格换档就按这个数落档，HUD 把它原样念出来——两边同源，读数才不会
    /// 与眼睛看见的格子对不上。独立壳没有网格，给 0 表示「无读数」。
    pub grid_cell_mm: f32,
    /// 空间查询的净距与包围盒标签，锚点已投影到纹理 UV。
    pub dimension_labels: Vec<DimensionLabelVm>,
    /// 当前纹理对应的源空间投影及标注附近的可见构件。
    pub dimension_projection: Option<crate::mbd::Projection>,
    /// 虚拟孔洞层的文字（ADR-0031 阶段二）：选中孔洞的编号 + 尺寸 + 深度，同一套
    /// 投影机制。没选中孔洞时为空。
    pub hole_labels: Vec<DimensionLabelVm>,
    /// 视口底色（渐变上 / 下两色）的覆盖（E3D 外观移植计划）。渲染纹理的空白处是透明的，
    /// 底色由绘制层在纹理底下画：`None` = 跟主题（`viewport_top/bottom`），`Some` = 外观自己的配色
    /// （E3D 外观是 grey→白，渐变关是纯 grey），由宿主按此刻生效的外观算好填进来。
    pub background: Option<(egui::Color32, egui::Color32)>,
    /// 5 类 3D 线框图层显隐状态（轴网 / 辅助线 / 等高线 / 节点 / 中心线）。
    pub line_layers: crate::LineLayerVisibility,
    /// 渲染统计（[`crate::viewport_stats`]）。`Some` = HUD 上的「统计」开着，视口右上角画那块读数；刚打开、
    /// 宿主还没量满一个窗口时也是 `Some`，只是帧率与场景那几格还空着。`None` = 收着，或独立壳没有渲染器。
    pub stats: Option<crate::viewport_stats::ViewportStats>,
}

/// 一条投影好的尺寸标注文字。
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionLabelVm {
    /// 文字中心在渲染纹理上的归一化 UV。
    pub uv: [f32; 2],
    pub text: String,
}

/// 应用运行日志数据。
///
/// 旧壳的分级靠关键词猜（`PrintConsoleLine` 只带一个字符串），词表要照真实语料
/// 校准还是会错判。新链路里发日志的就是 App 自己，级别在发的那一刻就定死，
/// 不再有猜的环节。
#[derive(Debug, Clone, Default)]
pub struct LogsVm {
    /// 按时间先后排列的日志行（App 侧限长，最早的先丢）。
    pub lines: Vec<LogLineVm>,
    /// 分级计数。筛选芯片每帧都要显示它，App 侧增量维护，绘制层不逐帧扫全表。
    pub counts: LogCounts,
}

/// 命令行会话。输入框和上下键历史属于绘制状态，不进入 Vm。
#[derive(Debug, Clone, Default)]
pub struct CommandVm {
    pub lines: Vec<CommandLineVm>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandLineKind {
    Input,
    Output,
    Error,
}

/// 标题栏搜索框的查询**结果**。输入串与下拉高亮是绘制状态，不进 Vm。
///
/// `query` 与 `running` 分成两个字段，是因为结果总要晚一拍回来：那段时间里手上的
/// `hits` 仍是上一个查询串的结果，合用一个字段就分不出「这些命中是给谁的」，
/// 下拉会把旧结果挂在新输入下面。
#[derive(Debug, Clone, Default)]
pub struct SearchVm {
    /// `hits` 与 `sub_hits` 是**哪一个**输入串的结果（原样回显用户输入，
    /// 绘制层拿它对表）。
    pub query: String,
    /// 在途的那次查询；`None` = 没有。
    pub running: Option<SearchRunVm>,
    /// 名字**以输入开头**的命中。走库的名称索引，不限设计库，可能含树外元素。
    pub hits: Vec<SearchHitVm>,
    /// 名字**中间含输入**的命中。走本地 ngram 索引，范围是当前 MDB 的设计库。
    pub sub_hits: Vec<SearchHitVm>,
    /// 子串那一路此刻的状态。它决定下拉里该说哪句话，也决定该不该有子串这一节。
    pub sub_state: SubIndexVm,
    /// 任一路命中数触到上限，后面还有没显示出来的。
    pub truncated: bool,
    /// 前缀那一路失败的原因。子串那一路的失败在 `sub_state` 里——库断了子串
    /// 照样能搜，两件事不该合成一句话。
    pub error: Option<String>,
    /// 子串能搜的设计库个数（当前 MDB 声明的那些）。0 = 没有可搜的范围。
    pub scope_dbs: usize,
    /// 这两路命中是从哪一面搜出来的（ADR-0026）。下拉靠它说清两件事：
    ///
    /// - 库供数的两路索引都只认已经进了 `pe` 的元素，空结果与子串段首要把这个
    ///   范围标出来，否则「没有」听起来像是整个工程里没有；
    /// - [`SubIndexVm::Off`] 在两面的意思不一样。库供数下它是「这个构建没有本地
    ///   子串索引」；服务供数下本来就不建本地索引，前缀那一路吃的服务端快照索引
    ///   自己就含子串——那时候再说一句「按中间片段搜索仅桌面端提供」是假话。
    pub coverage: crate::settings::ReadFaceKind,
}

/// 子串索引这一刻的状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SubIndexVm {
    /// 索引就绪，子串那一节说话算数。
    Ready,
    /// 正在建（首次启动或数据变了）。这期间只有前缀那半。
    Building { done: usize, total: usize },
    /// 建不起来。带上原因，并告诉人 `reindex` 这个门。
    Failed(String),
    /// 这个构建不提供子串搜索（浏览器端），或者还没连上库。
    #[default]
    Off,
}

/// 在途的那次搜索。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRunVm {
    pub query: String,
}

/// 搜索命中的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHitVm {
    pub refno: RefU64,
    /// PDMS 全名，带前导 `/`。
    pub name: String,
    pub noun: String,
    /// 命中落在当前 MDB 的设计库里。false = 树外元素：选得中、看得到属性，
    /// 但模型树上没有它那一行，下拉里要提前说清楚。
    pub in_tree: bool,
    /// 命中所在的库编号。绘制层不画它——树外元素属性为空时，宿主要拿它去
    /// `/dbnums` 上查这个库是不是元件库，才说得出空表的由来（计划 §5.5）。
    /// 模型树只长设计库元素，所以这是元件库元素唯一的进门处。
    pub dbnum: u32,
}

#[derive(Debug, Clone)]
pub struct CommandLineVm {
    pub kind: CommandLineKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogCounts {
    pub info: usize,
    pub warn: usize,
    pub error: usize,
}

impl LogCounts {
    pub fn total(self) -> usize {
        self.info + self.warn + self.error
    }

    pub fn of(self, level: LogLevel) -> usize {
        match level {
            LogLevel::Info => self.info,
            LogLevel::Warn => self.warn,
            LogLevel::Error => self.error,
        }
    }
}

/// 日志的一行（C/LogRow：高 24、时间等宽 + 52pt 分级标签 + 正文）。
#[derive(Debug, Clone)]
pub struct LogLineVm {
    /// 稳定行号。处置入口拿它回指对应操作——缓冲限长会让 Vec 下标漂移。
    pub id: u64,
    /// 本地时钟 HH:MM:SS，等宽渲染。
    pub time: String,
    pub level: LogLevel,
    /// 这一行说的是哪个元素。Some 时正文前多一段可点的元素名，点它把模型树
    /// 和属性视图一起带过去（M1-6）。
    pub element: Option<LogElement>,
    /// 单行摘要，超出行宽截断。
    pub message: String,
    /// 完整信息（错误链等）；None = 摘要就是全部。
    pub detail: Option<String>,
    /// 该行对应的操作可以重来，行尾给「重试」。
    pub retryable: bool,
}

/// 日志行指向的元素。
///
/// 名字是**写这行日志那一刻**的名字，之后改名了也不回填——日志记的是当时发生了
/// 什么。回指用的是 refno，名字改了照样定位得到。
#[derive(Debug, Clone)]
pub struct LogElement {
    pub refno: RefU64,
    /// 形如 `EQUI /VESSEL-01`；缓存里查不到名字时退回 refno。
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub const ALL: [LogLevel; 3] = [LogLevel::Info, LogLevel::Warn, LogLevel::Error];

    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }

    /// 分级色沿用状态色，不另起一套。
    pub fn status(self) -> Status {
        match self {
            LogLevel::Info => Status::Info,
            LogLevel::Warn => Status::Warn,
            LogLevel::Error => Status::Error,
        }
    }
}

/// 模型树数据状态。
///
/// 连接与查询都是异步的，加载中 / 失败是客观存在的画面而非「四态规范」的
/// 提前设计；统一的加载 / 空 / 错误 / 未初始化四态视觉在 M1-7 收口。
#[derive(Debug, Clone, Default)]
pub enum TreeVm {
    /// 数据源连接或根层查询在途。
    #[default]
    Loading,
    /// 可见行（App 侧按展开状态展平；空 Vec = 当前库下没有 SITE）。
    Ready(Vec<TreeRowVm>),
    /// 连接或查询失败，附原因。
    Failed(String),
}

/// 一行在三维里的可见性。说的是**三维此刻真的画成什么样**，不是下过什么指令
/// （ADR-0016）。
///
/// 四态而不是 `bool`：三维里没有它的实体、全显示、全隐藏、以及只显示出一部分，
/// 是四件不同的事。二态在这里必然说谎，理由见 ADR-0010 与 ADR-0016。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowVisibility {
    /// 三维里压根没有它的实体：没显示过，或者显示了但一个网格都没画出来。
    #[default]
    Unloaded,
    Shown,
    Hidden,
    /// 半可见：后代有的显示有的隐藏，或者可见的模型只画出了一部分网格。
    Partial,
}

impl RowVisibility {
    /// 点这一行的眼睛之后，`SetVisible` 该带什么方向。
    /// 未加载、已隐藏与半可见都是「让它出来」，只有全显示才是「藏起来」。
    pub fn on_click(self) -> bool {
        self != Self::Shown
    }
}

/// 模型树的一个可见行。
///
/// 树的展平由 App 侧在结构变化（展开 / 折叠 / 子层到达）时做一次，
/// 绘制层逐帧只读——万行级列表每帧重建才是卡顿的来源。
#[derive(Debug, Clone)]
pub struct TreeRowVm {
    /// Full path identity, including repeated GPSET occurrences.
    pub path_id: u64,
    pub load_failed: bool,
    pub visibility_unknown: bool,
    pub refno: RefU64,
    /// 层级深度（SITE 为 0）。
    pub depth: u16,
    /// 这一行显示的名字。有名字的元素就是 NAME；无名元素由数据侧按 E3D 规则起名，
    /// 默认是短形态 `ZONE 4`，设置里开了「显示全称」就是 `full_name`。
    pub name: String,
    /// E3D 的默认全名（`FLNM`）：无名元素是 `ZONE 4 of SITE 2` 这种整条；有名字的与
    /// `name` 相同。与显示名不同时挂在行的悬停提示里。
    pub full_name: String,
    /// PDMS 类型（SITE / ZONE / PIPE / BRAN…），行尾 meta 显示。
    pub noun: String,
    /// None = 叶子；Some(open) = 可展开及其展开态。
    pub expandable: Option<bool>,
    /// 子层查询在途（行尾以「加载中…」提示）。
    pub loading: bool,
    /// 这一行在三维里的可见性。真值是三维回执上来的实际渲染结果，绘制层只读。
    ///
    /// 容器行（SITE / ZONE / PIPE）自己没有 mesh 实体，它这一格是把它那次显示
    /// 解析出来的那些模型聚合出来的：有显示有隐藏就是半可见。
    pub visibility: RowVisibility,
    /// 点这一行眼睛时 `SetVisible` 该带的方向。
    ///
    /// 不能由 `visibility` 现推：eye 现在跟的是实际渲染结果，而指令下出去到
    /// 画面变过来之间隔着查询与网格装载。那段时间里图标停在原样，再点一下要的是
    /// **反转上一次指令**，不是反转图标。
    pub next_visible: bool,
    /// 这一行能挂尺寸标注的 BRAN（计划 B2 / D3）：自己是 BRAN 就是自己，是 BRAN 的成员
    /// （ELBO / ATTA / TUBI…）就是所在 BRAN；PIPE / ZONE / EQUI 这些为 `None`，右键菜单里
    /// 不出「查看尺寸标注」。宿主展平时顺着父链算好，绘制层不必回头找父行。
    pub dimension_branch: Option<RefU64>,
    /// 这一行挂在哪一行底下（根层为 `None`）。分组成员既在主位置又在 GPSET 下，同一个
    /// refno 在树上可以有几行，行的身份要带上它。
    pub parent: Option<RefU64>,
    /// GPSET 解析视图里成员行与分组的关系；主链上的行为 `None`。
    pub group: Option<TreeGroupLink>,
    /// 这一行（分组父节点）底下有几个成员解析不到；其余行为 0。
    pub unresolved: usize,
    /// 这一行是 GPSET，展开时服务端却回了存储视图（老服务端不认 `resolved`）：底下还是
    /// GPITEM。行上挂「后端未支持分组解析」——是提示，不算错误。其余行为 `false`。
    pub group_view_unsupported: bool,
}

/// 分组成员行与所在分组的关系（服务端 `/tree/children?resolved=1` 的 `via` / `secondary` / `rule`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeGroupLink {
    /// 收录这个成员的 GPITEM。规则成员没有（`None`）。
    pub via: Option<RefU64>,
    /// 成员的主位置在别处，这一行只是引用：定位、显隐都跟主位置走。
    pub secondary: bool,
    /// 由分组规则（SCOSEL）命中，不是 GPITEM 显式收录。与 `secondary` 同时为真。
    pub rule: bool,
}

/// 属性视图数据状态（跟随 `WorkbenchVm::selected`）。
#[derive(Debug, Clone, Default)]
pub enum PropsVm {
    /// 尚未选中任何元素——是「还没轮到它」而不是「查完了没有」。
    #[default]
    Uninit,
    /// 选中元素的属性查询在途。切换元素时保留上一份完整属性数据供绘制，首次查询为 None。
    Loading(Option<PropsDataVm>),
    /// 属性到位，按设计稿分组展示。
    Ready(PropsDataVm),
    /// 查询成功但一条属性都没有，宿主替它说清为什么（ADR-0026 / 计划 §5.5）。
    ///
    /// 服务供数下属性表至少带 TYPE 与 NAME，选中了元素就不会一条都没有；库供数会——
    /// 元件库元素压根不入模型本体库，设计库元素也可能只同步了 `pe` 那一行。这两种
    /// 空表画成一张只剩 refno 的表，看着像「这个元素没有属性」，那是句谎话。
    /// 它不是失败态：没有可重试的操作，也不该画成红的。
    Verdict(String),
    /// 查询失败，附原因。
    Failed(String),
}

impl PropsVm {
    /// 开始查询下一份属性。已有数据继续显示到新结果完整到位，避免切换元素时
    /// 先把整张属性表换成加载提示、下一帧又换回来造成闪烁。
    pub fn begin_query(&mut self) {
        let previous = match std::mem::take(self) {
            Self::Ready(data) | Self::Loading(Some(data)) => Some(data),
            _ => None,
        };
        *self = Self::Loading(previous);
    }

    /// Apply an accepted scalar edit to the displayed snapshot.
    pub fn edit(&mut self, refno: RefU64, attr: &str, value: String) {
        let Self::Ready(data) = self else {
            return;
        };
        if data.refno != refno {
            return;
        }
        for row in data
            .common
            .iter_mut()
            .chain(&mut data.attrs)
            .chain(&mut data.udas)
        {
            if row.attr == attr {
                row.value = value.clone();
                row.muted = false;
                break;
            }
        }
        if attr == "NAME" {
            data.name = value;
        }
    }
}

/// 一个元素的属性面板内容。
///
/// 分组口径：通用属性 = 类型 / 名称 / OWNER / REFNO 四行定序；
/// UDA 属性 = 以 ':' 开头的用户自定义属性；其余全部进元件属性（字母序）。
/// 设计稿里的会话号 / 修改人 / 修改时间是版本数据，M4 接 his_pe 后再补——
/// 外壳原则：宁可少一行，不摆假数据。
#[derive(Debug, Clone, Default)]
pub struct PropsDataVm {
    pub refno: RefU64,
    /// 面板头：元素显示名 + noun。
    pub name: String,
    pub noun: String,
    pub common: Vec<PropRowVm>,
    pub attrs: Vec<PropRowVm>,
    pub udas: Vec<PropRowVm>,
}

/// 属性面板的一行（C/PropRow：键 88pt 次级色 + 值等宽填充）。
#[derive(Debug, Clone)]
pub struct PropRowVm {
    /// 显示用键名，通用组会译成中文（TYPE -> 类型）。
    pub key: String,
    /// 真实属性名，`Cmd::EditAttr` 用它回指，不能拿 `key` 顶替。
    pub attr: String,
    pub value: String,
    /// 值的可编辑形态，决定给什么控件。
    pub kind: PropKind,
    /// unset / 空值以弱化色渲染。
    pub muted: bool,
}

impl PropRowVm {
    pub fn restricted(&self) -> bool {
        let attr = self.attr.trim_start_matches(':').to_ascii_uppercase();
        [
            "PASSWORD",
            "PASSWD",
            "SECRET",
            "TOKEN",
            "CREDENTIAL",
            "API_KEY",
            "PRIVATE_KEY",
            "密码",
            "密钥",
        ]
        .iter()
        .any(|key| attr.contains(key) || self.key.to_ascii_uppercase().contains(key))
            || matches!(
                self.value.trim(),
                "无权限" | "无权查看" | "受限" | "权限不足" | "access denied" | "Access denied"
            )
    }

    pub fn can_edit(&self) -> bool {
        self.kind.editable() && !self.restricted()
    }
}

/// 值的可编辑形态（对应数据层的 `AttrKind`）。
///
/// 旧壳的属性行由 `reflect_att_map` 反射驱动，值是可编辑的；新链路没有 Bevy 反射，
/// 由数据层把 `NamedAttrValue` 的变体降成这个枚举，绘制层据此选控件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PropKind {
    /// 未设值，或引用 / 方位 / 数组这类要选择器才能改的值：只读。
    #[default]
    ReadOnly,
    Int,
    Real,
    Bool,
    Text,
}

impl PropKind {
    pub fn editable(self) -> bool {
        self != PropKind::ReadOnly
    }
}

/// 房间归属数据状态（跟随 `WorkbenchVm::selection` 的 primary），四态语义与
/// [`PropsVm`] 相同。有「空」态语义：`Ready` 且 `relations` 为空 = 查过了、
/// 该元素没有房间归属——这是常态，不是异常，界面上只作中性陈述。
#[derive(Debug, Clone, Default, PartialEq)]
pub enum RoomVm {
    /// 尚未选中任何元素。
    #[default]
    Uninit,
    /// 查询在途。切换元素时保留上一份数据供绘制，避免闪烁；首次查询为 None。
    Loading(Option<RoomsDataVm>),
    Ready(RoomsDataVm),
    /// 服务端说这份归属还没算完或判断不了（`settled` 不是 `true`），带原因。不是「没有归属」，
    /// 也不是故障：中性提示加「重试」，取回工作完成时宿主会自己重问。带 `refno` 是因为这是某个
    /// 构件的状态：右键落在多选集里非主选中的行上时，子菜单不拿它顶数。`partial` 是答复里已经
    /// 读到的行（可能不全或已过时）：照画并标明，但不是结论——不标主归属，属性面板不出房号芯片
    /// （spec 045 FR-110）。
    Pending {
        refno: RefU64,
        reason: String,
        partial: Vec<RoomRelationVm>,
    },
    /// 这一项此刻给不了：服务端没有这条查询或给的是会漏房间的早期答复、房间体制没就绪、
    /// 服务端还没有这个构件、选的是层级容器、库供数一条边都没读到。带一句说清怎么办的话，
    /// 界面给「重试」；带 `refno` 的缘故同 `Pending`——重试只对主选中有效，子菜单不该在别的行上
    /// 摆一个点了没反应的钮。
    Unavailable {
        refno: RefU64,
        reason: String,
    },
    Failed(String),
}

impl RoomVm {
    /// 开始查询下一份归属，防闪烁语义同 [`PropsVm::begin_query`]。`Pending` 带的行不留作占位：
    /// 占位按完整列表画，会把可能不全的列表画成结论。
    pub fn begin_query(&mut self) {
        let previous = match std::mem::take(self) {
            Self::Ready(data) | Self::Loading(Some(data)) => Some(data),
            _ => None,
        };
        *self = Self::Loading(previous);
    }
}

/// 「房间树」面板的数据状态。
///
/// 树是 gen-model 服务端聚合的（ADR 0068），只在服务供数下有：库供数 / 老服务端 / 房间体制未就绪
/// 都是 `Unavailable` 一句明白的注释（ADR-0026：缺的格要标出来，不许安静空着），不是失败。
#[derive(Debug, Clone, Default)]
pub enum RoomTreeVm {
    /// 还没拉过根清单：面板第一次成为活动页签才发 `RoomTreeAction::Load`。
    #[default]
    Idle,
    Unavailable(String),
    Loading,
    Ready(RoomTreeDataVm),
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct RoomTreeDataVm {
    /// 只改变同步按钮的图标与悬停提示，不挤占树的行高。
    pub locating: bool,
    pub locate_issue: Option<&'static str>,
    pub rows: Vec<RoomTreeRowVm>,
    /// 在册房间数。
    pub total: usize,
    /// 过滤后的根数。
    pub matched: usize,
    /// 宿主此刻的过滤词（绘制层的输入框跟它对齐：「在房间树查看」会把挡住目标的过滤词清掉）。
    pub filter: String,
    /// 是否过滤空房间（无边界面板或 0 构件）。
    pub hide_empty: bool,
    /// 厂房筛选（`None` 表示全部厂房）。
    pub building_filter: Option<String>,
    /// 楼层筛选（`None` 表示全部楼层）。
    pub floor_filter: Option<String>,
    /// 当前可筛选的厂房清单（自然序）。
    pub building_options: Vec<String>,
    /// 当前可筛选的楼层清单（随 `building_filter` 联动，自然序）。
    pub floor_options: Vec<String>,
    /// `degraded` 时服务端给的原因，跟在状态行后面。
    pub note: Option<String>,
    /// 取树 / 补叶子失败的节点，逐条列在树上方。
    pub errors: Vec<RoomTreeErrorVm>,
    /// 「把这一行滚进视野」的待办（外部选中联动 / 「在房间树查看」），由宿主在行出现后收掉，
    /// 与 [`WorkbenchVm::tree_reveal`] 同一条规矩。
    pub reveal: Option<crate::room_tree::RoomNodeId>,
    /// 「加载模型」超过阈值时开着的确认框。
    pub confirm: Option<RoomTreeConfirmVm>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoomTreeErrorVm {
    pub id: crate::room_tree::RoomNodeId,
    pub label: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoomTreeConfirmVm {
    pub id: crate::room_tree::RoomNodeId,
    pub label: String,
    pub count: usize,
}

/// 行尾的标签片（「跨 N 房」「无效」）。
#[derive(Debug, Clone, PartialEq)]
pub struct RoomTreeTagVm {
    pub text: String,
    pub tone: Status,
}

/// 房间树的一个可见行。展平由宿主在结构 / 可见性变化时做，绘制层逐帧只读。
#[derive(Debug, Clone)]
pub struct RoomTreeRowVm {
    pub id: crate::room_tree::RoomNodeId,
    pub kind: crate::room_tree::RoomNodeKind,
    pub depth: u16,
    pub label: String,
    /// 行尾：计数尾巴 / noun · 距离。
    pub meta: String,
    pub hover: String,
    /// 图标用的类型（房间 `ROOM`、直段 `TUBI`、分组为空）。
    pub noun: String,
    pub tags: Vec<RoomTreeTagVm>,
    pub expandable: Option<bool>,
    pub loading: bool,
    /// 读的是三维的实际可见性：构件按 refno、直段按（所属 BRAN，直段身份）逐段（ADR-0033 阶段四）、分组行按子行聚合；
    /// `None` = 这一行没有眼睛（眼下所有行都有，留作身份解不出场景键的兜底）。
    pub visibility: Option<RowVisibility>,
    /// 点眼睛时 `SetVisible` 该带的方向（与 [`TreeRowVm::next_visible`] 同一条理由）。
    pub next_visible: bool,
    pub selected: bool,
    pub primary: bool,
    /// 构件 / 单元行自己的 refno；直段行是所属 BRAN；分组行没有。右键「查看属性」「查看关联房间」
    /// 「复制 REFNO」对它。
    pub refno: Option<RefU64>,
    /// 节点下的构件数（右键「加载模型（N 个构件）」）；房间根在树取回前为 `None`。
    pub count: Option<usize>,
}

/// 「PBS 树」面板的数据状态（plant3d-web「PBS」页签移植，ADR-0037）。
///
/// 树是 gen-model 服务端建的，只在服务供数下有：库供数 / 老服务端都是 `Unavailable` 一句明白的注释
/// （ADR-0026）；服务端正在重建是 `Rebuilding`，宿主在面板前台时隔一会儿再问。
#[derive(Debug, Clone, Default)]
pub enum PbsTreeVm {
    /// 还没拉过根：面板第一次成为活动页签才发 `PbsTreeAction::Load`。
    #[default]
    Idle,
    Loading,
    Rebuilding {
        detail: Option<String>,
    },
    Unavailable(String),
    Ready(PbsTreeDataVm),
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct PbsTreeDataVm {
    pub rows: Vec<PbsTreeRowVm>,
    /// 根下一共多少构件（状态行）；旧版服务端没给构件数为 `None`。
    pub total_elements: Option<u64>,
    /// 宿主此刻的过滤词（外部选中联动会把挡住目标的过滤词清掉，输入框跟它对齐）。
    pub filter: String,
    /// 是否隐藏「构件 0」的空房间与空专业 / 空骨架分支。
    pub hide_empty: bool,
    /// 当前树内已选中的全部节点（多选时右键菜单整批作用于它们）。
    pub selected_ids: Vec<crate::pbs_tree::PbsNodeId>,
    /// 取子层 / 问清单失败的节点，逐条列在树上方。
    pub errors: Vec<PbsTreeErrorVm>,
    /// 「把这一行滚进视野」的待办（外部选中联动），由宿主在行出现后收掉。
    pub reveal: Option<crate::pbs_tree::PbsNodeId>,
    /// 显示 / 加载超过阈值时开着的确认框。
    pub confirm: Option<PbsTreeConfirmVm>,
    /// 树为空且无过滤词时的补充说明（例如最近一次重建失败停在哪一段）。
    pub empty_reason: Option<String>,
    /// 最近一次重建存在悬空边、未挂接构件或回执 `warnings` 时的顶部提示与完整悬停说明。
    pub health_note: Option<String>,
    pub health_hover: Option<String>,
    /// 「确认重建 PBS 树」弹窗是否打开。
    pub rebuild_confirm: bool,
    /// 触发重建被服务端拒绝时的原因（如缺少配置表、非持久化模式）。
    pub rebuild_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PbsTreeErrorVm {
    pub id: crate::pbs_tree::PbsNodeId,
    pub label: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PbsTreeConfirmVm {
    pub ids: Vec<crate::pbs_tree::PbsNodeId>,
    pub label: String,
    pub count: usize,
    /// `true` = 右键「加载模型」（装完取景），`false` = 眼睛 / 右键「显示」。
    pub load: bool,
}

/// PBS 树的一个可见行。展平由宿主在结构 / 可见性变化时做，绘制层逐帧只读。
#[derive(Debug, Clone)]
pub struct PbsTreeRowVm {
    pub id: crate::pbs_tree::PbsNodeId,
    pub kind: crate::pbs_tree::PbsNodeKind,
    pub depth: u16,
    /// 构件行「类型 名字」，房间 / 骨架行只写名字。
    pub label: String,
    /// 行尾：能展开的行是「构件 N」，叶子为空。
    pub meta: String,
    /// 图标用的类型（构件的 noun；房间是 `FRMW`；骨架多半为空）。
    pub noun: String,
    pub expandable: Option<bool>,
    pub loading: bool,
    /// 读的是三维的实际可见性（计划 D4）：构件按 refno，其余按 refno 清单或已取到的子行聚合。
    pub visibility: Option<RowVisibility>,
    /// 点眼睛时 `SetVisible` 该带的方向（与 [`TreeRowVm::next_visible`] 同一条理由）。
    pub next_visible: bool,
    pub selected: bool,
    pub primary: bool,
    /// 构件 / 房间行的 refno；骨架行没有。
    pub refno: Option<RefU64>,
    /// 节点下的构件数（构件节点连它自己；右键「加载模型（N 个构件）」）。
    pub count: Option<u64>,
    /// 搜索时名字命中的那几行（祖先是陪着留下的，不算）。
    pub matched: bool,
}

/// 「Spooling」面板的数据状态。
///
/// 与模型树 / 房间树都不同：spool 的 owner 链是 `SPOOL -> PSLIST -> PIPE -> ZONE`，
/// 不经过 `SITE`，所以它不在模型树里，只能自成一层。六类 noun 平铺，不分层。
///
/// 空态是**常态**而不是异常：AMS 的 `/ALL` MDB 声明里没有带 spool 的库
/// （`PSPOOL` 在 dbnum 251095、`HSPOOL` 在 251137，两者都不在 `CURD` 名单里），
/// 所以这里六类全 0。界面要如实说「这一层是通的，只是这个项目没有这类数据」。
#[derive(Debug, Clone, Default)]
pub enum SpoolingVm {
    /// 还没拉过：面板第一次成为活动页签才发 `SpoolingAction::Load`。
    #[default]
    Idle,
    /// 分组统计在途。
    Loading,
    /// 分组统计到手；`rows` 是当前选中分组的那一页。
    Ready(SpoolingDataVm),
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct SpoolingDataVm {
    /// 六个固定分组，缺的补 0（顺序即 `plant_ui_data::spooling::SPOOL_GROUPS`）。
    pub groups: Vec<SpoolingGroupVm>,
    /// 当前选中的分组 noun；`None` = 还没点过，按第一个非空分组显示。
    pub active: Option<String>,
    /// 当前分组在途。
    pub rows_loading: bool,
    /// 当前分组的行。
    pub rows: Vec<SpoolingRowVm>,
    /// 行被 `limit` 截断时带上来的总数，用于「仅显示前 N 条」那行提示。
    pub rows_truncated_at: Option<usize>,
    /// 取行失败的原因（分组统计成功、行查询失败是可能的）。
    pub rows_error: Option<String>,
    /// 点开的某一行的成员（结构边 + 引用属性两槛合起来的结果）。
    pub members: Option<SpoolingMembersVm>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpoolingGroupVm {
    pub noun: String,
    pub label: String,
    pub count: usize,
}

/// 一行 spool 的绘制快照。
///
/// 全是宿主填进来的值，Vm 自己不做任何推导：可见性只从 `TreeModel` 读，
/// 点击方向只从 `next_click_visible` 读。
#[derive(Debug, Clone, Default)]
pub struct SpoolingRowVm {
    pub refno: RefU64,
    pub noun: String,
    /// 显示名：有名用名，无名按 `noun + refno 低位` 补（见 `crate::spooling::row_label`）。
    pub label: String,
    /// 行尾元信息：`属主类型 · 库号 · 成员数`。
    pub meta: String,
    pub owner: Option<RefU64>,
    pub dbnum: Option<u32>,
    pub children_count: u32,
    /// 这一行在三维里的可见性，语义与 [`TreeRowVm::visibility`] 逐字一致：
    /// 真值是三维回执上来的实际渲染结果，绘制层只读。
    ///
    /// spool 自己通常没有 mesh 实体，它这一格是宿主把它名下那批几何 refno
    /// 交给 `TreeModel::visibility_for` 聚合出来的结果：有显示有隐藏就是半可见。
    /// 宿主还没算过它名下几何时保持 [`RowVisibility::Unloaded`]。
    pub visibility: RowVisibility,
    /// 点这一行眼睛时 `SetVisible` 该带的方向，语义与 [`TreeRowVm::next_visible`] 逐字一致。
    ///
    /// 不能由 `visibility` 现推：eye 跟的是实际渲染结果，而指令下出去到画面变过来
    /// 之间隔着查询与网格装载。那段时间里图标停在原样，再点一下要的是**反转上一次
    /// 指令**，不是反转图标。宿主从 `next_click_visible` 读出后填进来。
    pub next_visible: bool,
    /// 这一行名下几何 refno 的数量；几何还没查回来时为 0。
    ///
    /// 只用于界面说明「这只眼睛管多少个几何」，不参与显隐判定——判定只认
    /// [`Self::visibility`]。
    pub geo_count: usize,
    pub selected: bool,
    pub primary: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SpoolingMembersVm {
    /// 这一份成员属于哪个 spool。
    pub of: Option<RefU64>,
    pub loading: bool,
    pub rows: Vec<SpoolingMemberVm>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SpoolingMemberVm {
    pub refno: RefU64,
    pub noun: String,
    pub label: String,
    /// 这一条是怎么找出来的：结构边（`pe_owner`）还是引用属性（`SPLMEM` / `PSARFA` / …）。
    pub via: &'static str,
    /// 这一条在三维里的可见性，语义与 [`TreeRowVm::visibility`] 逐字一致。
    ///
    /// 成员是真实 pe 元素（BRAN / ELBO / FLAN…），宿主可以直接把它交给
    /// `TreeModel::visibility_for`；没有独立几何的件（GASK / SILE…）永远是
    /// [`RowVisibility::Unloaded`]。
    pub visibility: RowVisibility,
    /// 点这一条眼睛时 `SetVisible` 该带的方向，语义与 [`TreeRowVm::next_visible`] 逐字一致。
    /// 宿主从 `next_click_visible` 读出后填进来，绘制层不反推。
    pub next_visible: bool,
}

/// 一次房间视图的身份牌：HUD 徽章、「截断直段」芯片与退出入口的数据源。
#[derive(Debug, Clone, PartialEq)]
pub struct RoomViewVm {
    /// 房间 FRMW。
    pub room: RefU64,
    /// 房号（如 R301），HUD 徽章文案用。
    pub room_num: String,
    /// 去重后的成员总数。
    pub member_count: usize,
    /// 「截断直段」开关此刻的值（设置里那一格）。
    pub truncate: bool,
    /// 「只显示本房间」开关此刻的值（设置里那一格）。关着时同一装载范围里的其它模型照常显示。
    pub only_room: bool,
    /// 房间体与截断走到哪一步了。截断关着时也照样走，房间体照样画成半透明。
    pub truncation: TruncationVm,
}

/// 按实际模型实例计数，不把同一阀门的多个网格算成多件。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RouteClipStats {
    pub crossing: usize,
    pub stopped: usize,
    pub revealed: usize,
    pub unknown: usize,
    pub incomplete: bool,
}

impl RouteClipStats {
    pub fn summary(&self) -> String {
        let mut lines = Vec::new();
        if self.stopped > 0 {
            lines.push(format!("截止后隐藏 {} 件", self.stopped));
        }
        if self.crossing > 0 {
            lines.push(format!("跨墙保留 {} 件", self.crossing));
        }
        if self.revealed > 0 {
            lines.push(format!("补回相交管件 {} 件", self.revealed));
        }
        if self.unknown > 0 {
            lines.push(format!("网格无法判定 {} 件，保持原显示", self.unknown));
        }
        if self.incomplete {
            lines.push("分支清单不完整，部分房外管件可能仍可见".into());
        }
        lines.join(" · ")
    }
}

/// 房间视图里房间体与直段截断的进度（2026-09-29 直段截断计划 §4.6）。
#[derive(Debug, Clone, PartialEq)]
pub enum TruncationVm {
    /// 在取房间体：面板记录还在路上（`total == 0`），或面板网格在加载。
    Loading { done: usize, total: usize },
    /// 房间体就绪，直段在逐段截。
    Computing { done: usize, total: usize },
    /// 算完。截断关着时计数全零。
    Ready {
        /// 截断的段数（留下一截或几截，截断处有断口）。
        cut: usize,
        /// 整段在房间外、不画的段数。
        hidden: usize,
        /// 整段在房间内、原样画的段数。
        whole: usize,
        /// 判不出管轴又跨着墙、截不了的段数（原样画）。判不出管轴但整件在房间内 / 外的记进
        /// `whole` / `hidden`。
        skipped: usize,
        /// 截断候选：分支几根、直管件几件。
        carriers: usize,
        components: usize,
        /// 场景里找到的候选直段与直管件。截断开着而它为 0，就什么都没截到，HUD 说原因。
        found: usize,
        /// 整件在房间外的管件实例数。
        parts_hidden: usize,
        route: RouteClipStats,
    },
    /// 房间体取不全，这次不截断。带原因，HUD 与日志照原样说。
    Unavailable(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomEditAccess {
    pub checks: std::collections::BTreeMap<Vec<RefU64>, Option<Result<(), String>>>,
}
impl RoomEditAccess {
    pub fn allows(&self, scope: &[RefU64]) -> bool {
        matches!(self.checks.get(scope), Some(Some(Ok(()))))
    }
}

/// 一个元素的房间归属数据。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomsDataVm {
    pub refno: RefU64,
    /// 已按归属强度排好序（inside_count 降序 -> center_dist 升序 -> 房号升序，
    /// ADR-010 §5），首条即「主归属」。
    pub relations: Vec<RoomRelationVm>,
}

/// 一条房间归属（数据层 `room::RoomRelation` 的绘制层镜像，字段语义见彼处）。
#[derive(Debug, Clone, PartialEq)]
pub struct RoomRelationVm {
    /// 房间 FRMW；面板不在册（陈旧边）、或共用墙挑不出唯一一间时为 None，界面写「房间不明」。
    pub room: Option<RefU64>,
    pub room_num: String,
    /// 如 `1RX-R301`；算不出时不显示。
    pub room_code: Option<String>,
    /// 归属经由的面板。
    pub panel: Option<RefU64>,
    pub holder: Option<RefU64>,
    pub assignment_status: Option<String>,
    /// 0-8，越大归属越强。老边没有强度时为 None，显示为空、不显示 0。
    pub inside_count: Option<u8>,
    pub center_dist: Option<f32>,
    /// 归属来自某个后代而非元素自身（容器元素的聚合口径，ADR-0035 D5）。
    pub via_member: bool,
}

/// 「房间」页签聚焦房间的详情状态。四态语义同 [`PropsVm`]，但多一层含义：
/// `Uninit` 不是错，是「还没点过任何房间」——页签此时只画归属列表与提示。
/// 聚焦目标由宿主持有（`Cmd::FocusRoom` 设置），选中元素一换就归零。
#[derive(Debug, Clone, Default, PartialEq)]
pub enum RoomDetailVm {
    /// 还没聚焦任何房间。
    #[default]
    Uninit,
    /// 查询在途。切换房间时保留上一份撑住布局，避免闪烁。
    Loading(Option<RoomDetailDataVm>),
    Ready(RoomDetailDataVm),
    Failed(String),
}

impl RoomDetailVm {
    /// 开始查询下一间房，防闪烁语义同 [`PropsVm::begin_query`]。
    pub fn begin_query(&mut self) {
        let previous = match std::mem::take(self) {
            Self::Ready(data) | Self::Loading(Some(data)) => Some(data),
            _ => None,
        };
        *self = Self::Loading(previous);
    }
}

/// 一间房的详情（数据层 `room::RoomDetail` 的绘制层镜像）。
#[derive(Debug, Clone, PartialEq)]
pub struct RoomDetailDataVm {
    pub room: RefU64,
    /// 房间 FRMW 全名（如 `/1RX-RM03-R301`）。
    pub name: String,
    pub room_num: String,
    pub room_code: Option<String>,
    /// 在册面板。「缩放到房间」的取景目标集要面板参与——房间的空间范围
    /// 由墙面板围出来，光取成员会把相机贴到设备堆上。
    pub panels: Vec<RefU64>,
    /// 去重后的成员总数。
    pub member_count: usize,
    /// 全量成员 refno，按归属强度排序（隔离 / 取景用，预览截断后凑不齐）。
    pub member_refnos: Vec<RefU64>,
    /// 成员预览（前若干个）。
    pub members: Vec<RoomMemberVm>,
    /// 这间房是否在待重算队列里（S12 房间泳道同源）。
    pub pending_recalc: bool,
}

/// 房间成员预览行。
#[derive(Debug, Clone, PartialEq)]
pub struct RoomMemberVm {
    pub refno: RefU64,
    pub name: String,
    pub noun: String,
    /// 0-8，对这间房的归属强度；老边没有这一格时为 `None`（显示「—」，不补 0）。
    pub inside_count: Option<u8>,
}

/// 尺寸标注层的状态（计划 B2）。同时只挂一条 BRAN：再看另一条就把前一条换掉，
/// 「隐藏尺寸标注」回到 [`Self::Off`]。
///
/// 非空态都带 refno：右键菜单要认得出「落点这条 BRAN 就是挂着的那条」，才好把
/// 「查看」翻成「隐藏」。失败态**不算挂着**（[`Self::shows`]）——画面上什么都没有，
/// 菜单上那一项仍是「查看」，再点一次就是重试；错误本身由 B4 的状态入口呈现。
#[derive(Debug, Clone, Default, PartialEq)]
pub enum DimensionsVm {
    /// 没挂任何尺寸标注。
    #[default]
    Off,
    /// 取数在途（服务端每次请求新开 `DbSet` 跑求解，大 BRAN 要几秒）。
    Loading(RefU64),
    /// 求解已完成，等当前分支的网格实际可见后再绘制。
    WaitingForModel(DimensionsDataVm),
    /// 已通过整包校验，空包用空记录集和提示表达。
    Ready(DimensionsDataVm),
    /// 取数失败。`message` 是分好型的 `MbdError` 的人话（宿主拼好，绘制层不解析）。
    Failed { refno: RefU64, message: String },
}

impl DimensionsVm {
    /// 此刻占着这一层的那条 BRAN（在途 / 已上屏 / 失败），`Off` 时为 None。
    pub fn refno(&self) -> Option<RefU64> {
        match self {
            Self::Off => None,
            Self::Loading(refno) | Self::Failed { refno, .. } => Some(*refno),
            Self::WaitingForModel(data) | Self::Ready(data) => Some(data.refno),
        }
    }

    /// 这条 BRAN 的尺寸标注此刻算不算「显示着」——在途或已上屏都算，失败不算。
    /// 右键菜单据此在「查看」与「隐藏」之间切换。
    pub fn shows(&self, refno: RefU64) -> bool {
        match self {
            Self::Loading(shown) => *shown == refno,
            Self::WaitingForModel(data) | Self::Ready(data) => data.refno == refno,
            Self::Off | Self::Failed { .. } => false,
        }
    }
}

/// 「虚拟孔洞」页签的视图模型（ADR-0031 阶段一 / 阶段二）。
///
/// 孔洞列表、映射与布尔状态的真值归宿主的会话；这里是每帧同步过去的只读投影。
/// 布尔回执与切削体层都走视口，不进这份 Vm。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VirtualHolesVm {
    /// 会话里的孔洞行（导入顺序）。
    pub holes: Vec<VirtualHoleRowVm>,
    /// 逐行解析错误（行号从 1 开始，含表头行）。
    pub row_errors: Vec<(usize, String)>,
    /// 选中的孔洞 id（单选），`None` = 没选。
    pub selected: Option<String>,
    /// 「看原始网格」开关（阶段二「恢复」的反向操作）。
    pub show_original: bool,
    /// 孔洞预览 X-Ray 是否打开。
    pub xray: bool,
    /// 正在计算的孔洞数（> 0 时工具栏挂「计算中 n/m」）。
    pub calculating: usize,
    /// 已出布尔结果的孔洞数（Changed + NoIntersection + Failed）。
    pub done: usize,
}

/// 孔洞行在页签上的样子。
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualHoleRowVm {
    /// 记录的 `Code`（行上的主键；可能为空串——导入时没要求唯一）。
    pub id: String,
    /// 尺寸标签：圆孔 `Φ325`，矩形 `300×400`。
    pub size_label: String,
    /// 映射目标的四态（解析 / 确认中 / 已映射 / 不存在）。
    pub target: VirtualHoleTargetVm,
    /// 布尔状态。未进入布尔的行恒是 [`VirtualHoleStatus::Ready`]。
    pub status: VirtualHoleStatus,
}

/// 一条孔洞的映射目标在界面上的四态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualHoleTargetVm {
    /// `RelyItemREF` 没解析出参考号（格式不对）——只能手动映射。
    Unparsed,
    /// 参考号已解析，正在确认目标在不在库里。
    Resolving,
    /// 目标已确认在库里。
    Mapped(RefU64),
    /// 参考号解析出了，但库里没有这个元素——只能手动映射。
    Missing,
}

/// 一条 BRAN 的标注和简要诊断，筛选及相机变化不重新取数。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DimensionsDataVm {
    pub refno: RefU64,
    /// 图元数（尺寸线 / 引线 / 标记 / 弧…）。
    pub primitives: usize,
    /// 求解器给的提示数（抑制、降级、定位问题）。
    pub issues: usize,
    /// 求解器的布局模式（契约 `meta.layout_mode`，如 `isodim_main`）。
    pub layout_mode: Option<String>,
    pub drawing: std::sync::Arc<crate::mbd::Drawing>,
    pub diagnostics: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(n: u64) -> RefU64 {
        RefU64(n)
    }

    /// 菜单上「查看 / 隐藏」的切换只认在途与已上屏：失败了画面上什么都没有，
    /// 那一项得还是「查看」（= 重试），不能摆一个「隐藏」让人去藏一幅不存在的图。
    #[test]
    fn a_failed_dimension_layer_does_not_count_as_shown() {
        assert!(!DimensionsVm::Off.shows(r(7)));
        assert!(DimensionsVm::Loading(r(7)).shows(r(7)));
        assert!(!DimensionsVm::Loading(r(7)).shows(r(8)));
        let ready = DimensionsVm::Ready(DimensionsDataVm {
            refno: r(7),
            ..Default::default()
        });
        assert!(ready.shows(r(7)));
        assert!(!ready.shows(r(8)));
        let failed = DimensionsVm::Failed {
            refno: r(7),
            message: "x".into(),
        };
        assert!(!failed.shows(r(7)));
        // 但它仍占着这一层：宿主认帧、B4 报错都要知道失败的是哪一条。
        assert_eq!(failed.refno(), Some(r(7)));
        assert_eq!(DimensionsVm::Off.refno(), None);
    }

    /// 两枚箭头的启用态只看游标两侧有没有条目：站在栈顶前进灰、站在栈底后退灰、
    /// 栈空两枚都灰。目标就是相邻那一条——hover 文案要念它的名字。
    #[test]
    fn nav_targets_are_the_neighbours_of_the_cursor() {
        let entry = |label: &str| NavEntryVm {
            label: label.into(),
            noun: "EQUI".into(),
            pane: None,
        };
        let empty = NavHistoryVm::default();
        assert!(empty.back_target().is_none() && empty.forward_target().is_none());

        let nav = NavHistoryVm {
            entries: vec![entry("a"), entry("b"), entry("c")],
            cursor: Some(2),
        };
        assert_eq!(nav.back_target().map(|e| e.label.as_str()), Some("b"));
        assert!(nav.forward_target().is_none(), "站在栈顶没有前进");

        let nav = NavHistoryVm {
            cursor: Some(0),
            ..nav
        };
        assert!(nav.back_target().is_none(), "站在栈底没有后退");
        assert_eq!(nav.forward_target().map(|e| e.label.as_str()), Some("b"));
    }

    #[test]
    fn ctrl_click_toggles_and_keeps_order() {
        let mut s = Selection::single(r(1));
        s.toggle(r(3));
        s.toggle(r(2));
        assert_eq!(s.to_vec(), vec![r(1), r(3), r(2)]);
        s.toggle(r(3));
        assert_eq!(s.to_vec(), vec![r(1), r(2)]);
    }

    #[test]
    fn dropping_the_anchor_moves_it_to_the_last_survivor() {
        let mut s = Selection::single(r(1));
        s.toggle(r(2));
        assert_eq!(s.primary(), Some(r(2)));
        s.toggle(r(2));
        assert_eq!(s.primary(), Some(r(1)));
    }

    #[test]
    fn shift_range_follows_visible_row_order_in_both_directions() {
        let order = [r(1), r(2), r(3), r(4), r(5)];
        let mut s = Selection::single(r(4));
        s.range(&order, r(2));
        assert_eq!(s.to_vec(), vec![r(2), r(3), r(4)]);
        // 锚仍是 4，再 Shift 点一次以它为准而不是以上一段的端点为准。
        s.range(&order, r(5));
        assert_eq!(s.to_vec(), vec![r(4), r(5)]);
    }

    /// 支点停在起点、主选中跟到终点：属性视图与三维高亮跟的是用户刚点的那一行。
    #[test]
    fn shift_range_moves_the_primary_to_the_clicked_row() {
        let order = [r(1), r(2), r(3), r(4), r(5)];
        let mut s = Selection::single(r(4));
        s.range(&order, r(2));
        assert_eq!(s.primary(), Some(r(2)));
        // 支点没动，所以下一次 Shift 仍以行 4 为准；主选中跟到行 5。
        s.range(&order, r(5));
        assert_eq!(s.to_vec(), vec![r(4), r(5)]);
        assert_eq!(s.primary(), Some(r(5)));
    }

    #[test]
    fn props_query_keeps_the_previous_data_until_replacement_arrives() {
        let mut props = PropsVm::Ready(PropsDataVm {
            refno: r(1),
            name: "previous".into(),
            ..Default::default()
        });

        props.begin_query();

        assert!(matches!(
            props,
            PropsVm::Loading(Some(PropsDataVm { ref name, .. })) if name == "previous"
        ));

        props.begin_query();
        assert!(matches!(
            props,
            PropsVm::Loading(Some(PropsDataVm { ref name, .. })) if name == "previous"
        ));

        let mut first_query = PropsVm::Uninit;
        first_query.begin_query();
        assert!(matches!(first_query, PropsVm::Loading(None)));
    }

    /// 「还没算完」带的行可能不全（spec 045 FR-110）：重问期间不拿它当占位，占位是按完整列表画的。
    #[test]
    fn a_partial_room_answer_is_not_kept_as_the_loading_placeholder() {
        let row = RoomRelationVm {
            room: Some(r(9)),
            room_num: "R512".into(),
            room_code: None,
            panel: Some(r(8)), holder:None, assignment_status:None,
            inside_count: Some(8),
            center_dist: None,
            via_member: false,
        };
        let mut rooms = RoomVm::Pending {
            refno: r(1),
            reason: "房间归属还没算完".into(),
            partial: vec![row.clone()],
        };
        rooms.begin_query();
        assert_eq!(rooms, RoomVm::Loading(None));

        let mut rooms = RoomVm::Ready(RoomsDataVm {
            refno: r(1),
            relations: vec![row],
        });
        rooms.begin_query();
        assert!(matches!(rooms, RoomVm::Loading(Some(_))));
    }

    /// 未加载与已隐藏都是「让它出来」。把这两档合并成 `!visible` 是最容易写错的
    /// 一处：开机时整棵树都是未加载，那一版点下去会把元素**隐藏**掉。
    /// 半可见也归「让它出来」——点一个显示了一半的 ZONE，要的是显示全部。
    #[test]
    fn clicking_the_eye_shows_everything_that_is_not_already_shown() {
        assert!(RowVisibility::Unloaded.on_click());
        assert!(RowVisibility::Hidden.on_click());
        assert!(RowVisibility::Partial.on_click());
        assert!(!RowVisibility::Shown.on_click());
    }

    #[test]
    fn model_load_progress_uses_real_completed_counts() {
        let progress = ModelLoadVm::Loading {
            label: "加载模型网格".into(),
            done: 3,
            total: 4,
        };
        assert_eq!(progress.fraction(), Some(0.75));
        assert_eq!(
            ModelLoadVm::Resolving("解析模型范围".into()).fraction(),
            None
        );
    }

    #[test]
    fn shift_onto_a_collapsed_row_degrades_to_single() {
        let order = [r(1), r(2)];
        let mut s = Selection::single(r(1));
        s.range(&order, r(9));
        assert_eq!(s.to_vec(), vec![r(9)]);
    }

    /// 新建的 spool 行还没算过名下几何：可见性是未加载、方向是 `false`（占位，
    /// 真值由宿主按 `next_click_visible` 填）、几何数为 0。这三项就是宿主填值前的起点。
    #[test]
    fn spooling_row_vm_defaults_to_unloaded() {
        let row = SpoolingRowVm::default();
        assert_eq!(row.visibility, RowVisibility::Unloaded);
        assert!(!row.next_visible, "默认占位是 false，真值由宿主填");
        assert_eq!(row.geo_count, 0);
        assert_eq!(row.refno, RefU64(0));
        assert!(row.label.is_empty());
    }

    /// 快照字段原样保留宿主填进来的值：Vm 里没有任何推导，也不许有翻转。
    ///
    /// 注意**不要**在这里断言 `next_visible == visibility.on_click()`：指令下出去
    /// 到画面变过来之间隔着查询与网格装载，那段时间里 `visibility` 还停在旧态而
    /// `next_visible` 已经反过来了。两者相等只在静止态成立，写进测试会把在途态
    /// 判成错误。
    #[test]
    fn spooling_row_vm_carries_snapshot_fields_verbatim() {
        let row = SpoolingRowVm {
            refno: r(11),
            noun: "PSPOOL".into(),
            label: "/403_LOS-001-PS01".into(),
            visibility: RowVisibility::Partial,
            next_visible: true,
            geo_count: 10,
            ..SpoolingRowVm::default()
        };
        assert_eq!(row.visibility, RowVisibility::Partial);
        assert!(row.next_visible);
        assert_eq!(row.geo_count, 10);
    }

    /// 在途态也要能原样带住：刚点过「显示」，指令已下出去，回执还没回来，所以
    /// `visibility` 仍停在 Shown 之后的值而 `next_visible` 已经翻转。这一对组合
    /// `on_click()` 永远推不出来——它证明 Vm 只存宿主给的值，没有在本地翻转任何一位。
    #[test]
    fn spooling_row_vm_keeps_the_in_flight_direction_untouched() {
        let in_flight = SpoolingRowVm {
            visibility: RowVisibility::Shown,
            next_visible: true,
            geo_count: 10,
            ..SpoolingRowVm::default()
        };
        assert_eq!(in_flight.visibility, RowVisibility::Shown);
        assert!(in_flight.next_visible);
        assert_ne!(
            in_flight.next_visible,
            in_flight.visibility.on_click(),
            "在途方向与静止态反推值必须不同，否则说明 Vm 自己算过"
        );
    }

    /// 成员行与 spool 行同源同义：默认未加载、方向占位为 false。
    #[test]
    fn spooling_member_vm_defaults_match_the_row() {
        let member = SpoolingMemberVm::default();
        assert_eq!(member.visibility, RowVisibility::Unloaded);
        assert!(!member.next_visible);
        assert!(member.via.is_empty());
    }

    /// 没有独立几何的成员（GASK / SILE…）停在未加载，有几何的成员照样能带上真实回执。
    #[test]
    fn spooling_member_vm_keeps_snapshot_values() {
        let gask = SpoolingMemberVm {
            refno: r(21),
            noun: "GASK".into(),
            label: "GASK 21".into(),
            via: "断点引用",
            visibility: RowVisibility::Unloaded,
            next_visible: true,
        };
        assert_eq!(gask.visibility, RowVisibility::Unloaded);

        let bran = SpoolingMemberVm {
            refno: r(22),
            noun: "BRAN".into(),
            label: "BRAN 22".into(),
            via: "结构成员",
            visibility: RowVisibility::Shown,
            next_visible: false,
        };
        assert_eq!(bran.visibility, RowVisibility::Shown);
        assert!(!bran.next_visible);
    }
}

#[test]
fn inspecting_a_member_preserves_order_and_shift_anchor() {
    let ids = [RefU64(11), RefU64(22), RefU64(33), RefU64(44)];
    let mut s = Selection::from_ordered(&ids[..3]);
    s.set_primary(ids[1]);
    assert_eq!(s.to_vec(), &ids[..3]);
    assert_eq!(s.primary(), Some(ids[1]));
    s.set_primary(ids[3]);
    assert_eq!(s.primary(), Some(ids[1]));
    assert_eq!(s.scope_label("定位"), "定位主项");
    assert_eq!(s.scope_label("隔离"), "隔离 3 项");
    s.range(&ids, ids[3]);
    assert_eq!(s.to_vec(), ids);
    s.set_primary(ids[1]);
    s.toggle(ids[1]);
    assert_eq!(s.primary(), Some(ids[3]));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayIssue {
    Empty,
    Offline,
    Timeout,
    Unsupported,
    Denied,
    Missing,
    Query,
    Mesh,
}
impl DisplayIssue {
    pub fn message(self) -> &'static str {
        match self {
            Self::Empty => "此范围没有已生成的模型",
            Self::Offline => "查询通道已断开，请检查连接",
            Self::Timeout => "模型查询超时，请检查连接",
            Self::Unsupported => "当前服务不支持模型查询",
            Self::Denied => "没有读取此模型的权限",
            Self::Missing => "找不到此构件，请核对项目和版本",
            Self::Query => "模型查询失败，请查看日志",
            Self::Mesh => "模型网格未能完整加载",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Empty => "暂无模型",
            Self::Mesh => "网格异常",
            _ => "加载失败",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SelectionDisplay {
    pub shown: usize,
    pub hidden: usize,
    pub partial: usize,
    pub pending: usize,
    pub failed: usize,
    pub first_issue: Option<RefU64>,
}

impl WorkbenchVm {
    pub fn selected_issue(&self) -> Option<(RefU64, DisplayIssue)> {
        let id = self
            .selection
            .primary()
            .filter(|r| self.display_issues.contains_key(r))
            .or_else(|| {
                self.display
                    .first_issue
                    .filter(|r| self.selection.contains(*r))
            })?;
        self.display_issues.get(&id).map(|issue| (id, *issue))
    }
    pub fn selected_name(&self) -> String {
        let Some(id) = self.selection.primary() else {
            return String::new();
        };
        if let PropsVm::Ready(data) | PropsVm::Loading(Some(data)) = &self.props
            && data.refno == id
            && !data.name.is_empty()
        {
            return data.name.clone();
        }
        self.selection_summary
            .iter()
            .find(|item| item.refno == id)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| id.to_e3d_id())
    }
    /// 显隐操作只看实际渲染回执。选择状态、场景里有无其他物体都不能替代它。
    pub fn show_first(&self) -> bool {
        self.display.shown < self.selection.len()
    }

    pub fn selection_status(&self) -> String {
        let n = self.selection.len();
        if n == 0 {
            return "未选中".into();
        }
        if self.display.pending > 0 {
            return "正在加载模型…".into();
        }
        if let Some((_, issue)) = self.selected_issue() {
            return issue.message().into();
        }
        if self.display.shown == n {
            return "已显示".into();
        }
        if self.display.hidden == n {
            return "已隐藏".into();
        }
        if self.display.partial > 0 && n == 1 {
            return "部分可见".into();
        }
        if self.display.partial > 0 || self.display.shown > 0 || self.display.hidden > 0 {
            return format!("已完整显示 {} / {n} 项", self.display.shown);
        }
        "未加载".into()
    }

    pub fn retry_selection(&self) -> Option<crate::Cmd> {
        self.selected_issue()?;
        if !self.data_source_ok || self.display.pending > 0 {
            return None;
        }
        let targets = self
            .selection
            .iter()
            .filter(|r| self.display_issues.contains_key(r))
            .collect::<Vec<_>>();
        (!targets.is_empty()).then_some(crate::Cmd::RetrySelection(targets))
    }
}

#[cfg(test)]
mod selection_display_tests {
    use super::*;

    #[test]
    fn visibility_is_per_selection_even_with_an_existing_scene() {
        let mut vm = WorkbenchVm::default();
        assert!(!vm.show_first());
        vm.selection = Selection::single(RefU64(1));
        assert!(vm.show_first());
        assert_eq!(vm.selection_status(), "未加载");
        vm.display.partial = 1;
        assert_eq!(vm.selection_status(), "部分可见");
        vm.display = SelectionDisplay {
            hidden: 1,
            ..Default::default()
        };
        assert!(vm.show_first());
        assert_eq!(vm.selection_status(), "已隐藏");
        vm.display = SelectionDisplay {
            shown: 1,
            ..Default::default()
        };
        assert!(!vm.show_first());
        assert_eq!(vm.selection_status(), "已显示");
        vm.selection.append(RefU64(2));
        assert!(vm.show_first());
        assert_eq!(vm.selection_status(), "已完整显示 1 / 2 项");
        vm.display.shown = 2;
        assert!(!vm.show_first());
    }

    #[test]
    fn retry_uses_only_failed_selected_scopes_and_never_stale_targets() {
        let mut vm = WorkbenchVm {
            data_source_ok: true,
            ..Default::default()
        };
        let [a, b, c, d] = [1, 2, 3, 4].map(RefU64);
        vm.selection = Selection::from_ordered(&[a, b, c]);
        vm.display_issues.extend([
            (b, DisplayIssue::Mesh),
            (c, DisplayIssue::Empty),
            (d, DisplayIssue::Timeout),
        ]);
        vm.display.first_issue = Some(b);
        assert_eq!(vm.selected_issue(), Some((c, DisplayIssue::Empty)));
        assert!(matches!(vm.retry_selection(),Some(crate::Cmd::RetrySelection(ids)) if ids==[b,c]));
        vm.display.pending = 1;
        assert!(vm.retry_selection().is_none());
        assert_eq!(vm.selection_status(), "正在加载模型…");
        vm.display.pending = 0;
        vm.selection = Selection::single(a);
        assert!(vm.selected_issue().is_none() && vm.retry_selection().is_none());
        vm.selection = Selection::single(d);
        vm.data_source_ok = false;
        assert!(vm.retry_selection().is_none());
    }
}
