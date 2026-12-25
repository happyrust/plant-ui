//! UI 线程与数据线程（tokio）之间的桥。
//!
//! eframe 的绘制是同步的，而读面全是 async：这里起一个常驻数据线程，
//! 请求经 channel 进、结果经 channel 出，UI 每帧非阻塞地收。每个结果落地后
//! `request_repaint`，免得空闲中的 UI 睡过结果。
//!
//! 读面（树 / 属性 / 搜索 / 三维实例 / 工程标识 / 构件的房间归属）一律经 [`ReadFace`]（ADR-0026、
//! ADR-0035）：这个文件里不直接打 HTTP 读接口，也不直接查库——`data_rs_reads_only_through_read_face`
//! 钉着。留在这里直接调的只有命令面（生成 / 更新 / 队列 / 提资）、房间其余功能的镜像门，
//! 与 MBD 尺寸标注（只有模型服务这一条路，`pipe_dimensions_go_straight_to_the_model_service`）。
//!
//! 显示与生成分家（ADR-0030）：模型通道上的两臂（`ModelLoad::Scopes` / `Replace`）**只查**
//! 已生成的产物——以点下去的节点为祖先问 `/model/records`——从不调生成接口
//! （`display_never_generates` / `get_work_reloads_without_generating` 钉着）。

use std::future::Future;
use std::sync::Arc;
use std::sync::mpsc;

use futures::stream::{FuturesUnordered, StreamExt};
use plant_ui::data_publish::PublishRequest;
use plant_ui::manual_data_publish::RoomCodePublishRequest;
use plant_ui::model_update::{Enqueued, Preview, ProgressEvent};
use plant_ui::task_queue::Poll as QueuePoll;
use plant_ui_data::{EleTreeNode, RefU64};

use crate::model_update_api::TreeLevel;
use crate::read_face::{ModelInstancesReq, ReadFace, ReadFaceKind, ServiceIdentity};
use crate::search_index::{Scope, SearchIndex, SearchIndexState, SubstringHits};

/// 搜索一次最多带回多少条。下拉本来就只列得下十几行，多取的部分只是让包含匹配
/// 那条慢路多扫一会儿。取满这个数就等于「后面还有」，界面据此提示缩小范围。
pub const SEARCH_LIMIT: usize = 20;

/// Spooling 面板一次最多列多少条。
///
/// 一整套 AMS 的 `PPIECE` 是万级，全画出来既滚不动也没人看。500 条够定位到目标，
/// 超出时面板上会说「仅显示前 N 条」——不是静默截断。
pub const SPOOL_ROW_LIMIT: usize = 500;

/// Expected transport capability, not a failed query or an empty result.
#[derive(Debug)]
pub(crate) struct MirrorFeatureUnavailable(pub String);

impl std::fmt::Display for MirrorFeatureUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for MirrorFeatureUnavailable {}

fn require_direct_mirror_endpoint(
    health: &plant_ui::task_queue::Health,
    feature: &str,
) -> anyhow::Result<()> {
    if health.mirror.endpoint.as_deref() == Some("embedded:mem") {
        return Err(MirrorFeatureUnavailable(format!(
            "镜像不可直连：{feature} 仍使用 SurrealDB 兼容读面，而当前 gen-model 是 \
             store_mode=mem（库在服务进程里，无数据库端口）。请使用服务供数功能，或把 \
             gen-model 的 store_mode 改为 rocksdb 并连一台在跑的 SurrealDB。"
        ))
        .into());
    }
    if !health.mirror.status.eq_ignore_ascii_case("ready") {
        // 光说「状态 degraded」等于让人自己去翻 /health。把 gen-model 探活失败时记下的
        // 端点与最后一条错误一并带出来：出问题的几乎总是库没起（或端口换了），
        // 这两个字段就是那句「连不上 localhost:8009」。
        let endpoint = health
            .mirror
            .endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let last_error = health
            .mirror
            .last_error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut detail = String::new();
        if let Some(endpoint) = endpoint {
            detail.push_str(&format!("，端点 {endpoint}"));
        }
        if let Some(last_error) = last_error {
            detail.push_str(&format!("，最后错误：{last_error}"));
        }
        anyhow::bail!(
            "镜像不可用：{feature} 依赖 SurrealDB（当前状态 {}{detail}）",
            if health.mirror.status.is_empty() {
                "unknown"
            } else {
                &health.mirror.status
            }
        );
    }
    Ok(())
}

/// 镜像门最近一次失败的记账（门卫短路）。
///
/// 面板所属房间是随选中发的：镜像不通时，每选中一块面板就再走一遍「查 /health + 探活
/// 2 s 超时」，几十次点选就是几十次白等。10 秒内已经确认过不通，就直接按上一次的
/// 结论回答，不再问第二遍；冷却过后放一次真请求，通了就清账。
struct MirrorGateFail {
    at: web_time::Instant,
    message: String,
}

static MIRROR_GATE_FAIL: std::sync::OnceLock<std::sync::Mutex<Option<MirrorGateFail>>> =
    std::sync::OnceLock::new();

/// 门卫短路的冷却时长。取 10 s：足够吃掉一轮连续点选，又不至于让「库起来了」这件事
/// 被压太久——房间里没有任何重试钮，用户唯一的动作就是再点一下。
const MIRROR_GATE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(10);

fn mirror_gate_slot() -> &'static std::sync::Mutex<Option<MirrorGateFail>> {
    MIRROR_GATE_FAIL.get_or_init(|| std::sync::Mutex::new(None))
}

/// 冷却期内的短路答案；`None` = 该真问一次。
fn mirror_gate_recent_failure() -> Option<String> {
    let guard = mirror_gate_slot().lock().unwrap_or_else(|e| e.into_inner());
    let fail = guard.as_ref()?;
    (fail.at.elapsed() < MIRROR_GATE_COOLDOWN).then(|| fail.message.clone())
}

fn mirror_gate_record_failure(message: &str) {
    let mut guard = mirror_gate_slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(MirrorGateFail {
        at: web_time::Instant::now(),
        message: message.to_string(),
    });
}

fn mirror_gate_clear() {
    let mut guard = mirror_gate_slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

async fn require_mirror_feature(feature: &str) -> anyhow::Result<()> {
    if let Some(message) = mirror_gate_recent_failure() {
        anyhow::bail!("{message}");
    }
    match require_mirror_feature_uncached(feature).await {
        Ok(()) => {
            mirror_gate_clear();
            Ok(())
        }
        Err(error) => {
            // 只把「镜像这一侧不通」记进冷却：`MirrorFeatureUnavailable` 是能力态
            // （store_mode=mem），不会因为等 10 秒就变好，也不该被短路成普通失败。
            if error
                .downcast_ref::<MirrorFeatureUnavailable>()
                .is_none()
            {
                mirror_gate_record_failure(&crate::logs::error_chain(&error));
            }
            Err(error)
        }
    }
}

async fn require_mirror_feature_uncached(feature: &str) -> anyhow::Result<()> {
    let health =
        crate::model_update_api::service_health(&crate::model_update_api::base_url()).await?;
    require_direct_mirror_endpoint(&health, feature)?;
    // Core startup deliberately does not connect plant-ui to SurrealDB.  The
    // compatibility pages attach lazily only after gen-model reports it ready.
    plant_ui_data::connect().await
}

pub enum Req {
    History(Box<crate::history_api::Job>),
    HistoryCatalog(u64, String),
    WritePreview(u64, crate::write_preview::Targets),
    Pair(u64, String, crate::site_access::PairAction),
    /// 树范围聚焦（`Cmd::FocusTreeScope`）要的子树包围盒。只查：范围内没有已生成的模型
    /// 就是没有，相机不动、不悄悄生成（ADR-0030 D1）。
    SubtreeBounds { epoch: u64, target: RefU64 },
    /// 懒加载某节点的直接子层。
    Children(RefU64),
    /// 选中元素的 UI 属性表。
    Props(RefU64, u64),
    /// 选中元素的房间归属（右键「查看所属房间」子菜单与「房间」页签共用），
    /// 与 `Props` 同拍预取。经读面（ADR-0035）；`seq` 由宿主递增，原样带回 `Evt::ElementRooms`。
    /// `noun` 是模型树上已知的类型，库供数靠它拒层级容器（平表化库里 `pe` 常缺这一行）。
    ElementRooms {
        refno: RefU64,
        noun: Option<String>,
        seq: u64,
    },
    /// 选中对象若是一块在册 PANEL，返回它直属的房间；普通元素返回 None。
    PanelRoom(RefU64),
    /// X-Ray 专用轻量拓扑：一间房直属的全部 PANEL。
    RoomPanels(RefU64),
    /// 一间房的详情。`Cmd::FocusRoom` 的展开靠它拿全量成员集。
    RoomDetail {
        id: u64,
        room: RefU64,
    },
    /// 房间视图的房间体（2026-09-29 直段截断计划 M1）：这间房在册面板的模型记录。
    ///
    /// 与眼睛同一条路：先 `ensure` 房间 FRMW，再经读面取实例，只留 `panels` 里那些面板的记录。
    /// `epoch` 原样带回：连点两间房时，晚到的旧房间体靠它认出来丢掉。
    RoomVolume {
        epoch: u64,
        room: RefU64,
        panels: Vec<RefU64>,
    },
    /// 清单先交付，计数慢或不可用时仍可使用检索与定位。
    RoomsOverview { epoch: u64 },
    RoomEditAccess(u64, Vec<RefU64>),
    Assignment(crate::room_assignment::Job),
    BrowserContents {
        epoch: u64,
        row: plant_ui::room_browser::Row,
        version: Option<String>,
    },
    BrowserReport {
        epoch: u64,
        rows: Vec<plant_ui::room_browser::Row>,
        version: Option<String>,
    },
    /// 全部在册 PANEL → 所属房间（230 行级，轻）。右键菜单靠它认出「这一行是房间」，
    /// 一次取回放进 Vm，之后纯内存判定。
    PanelRooms,
    /// Spooling 面板的六类分组统计（`pe` 上按 noun 分组计数，轻）。
    ///
    /// 与模型树同一个数据面，但入口不同：spool 的 owner 链不经过 `SITE`，
    /// 从 SITE 根出发的树永远走不到它（见 `plant_ui_data::spooling`）。
    SpoolingOverview,
    /// 某一类 spool 元素的列表。`noun` 必须是 `SPOOL_GROUPS` 里的一个。
    SpoolRows(String),
    /// 一个 spool 元素的成员：`pe_owner` 结构边 + spool 自己的引用属性
    /// （`SPLMEM` / `PSARFA` / `AELRFA` …）两路合并。
    SpoolMembers(RefU64),
    /// 一个 spool 元素名下的几何 refno 列表。
    ///
    /// spool 节点自己没有几何（`PSPOOL:…_1000` 在 `inst_relate` 里命中 0 行），
    /// 翻译规则见 `plant_ui_data::spooling::spool_geometry`。眼睛要显隐 spool，
    /// 就得先经这一臂把它换成真正能 `SetVisible` 的几何。
    SpoolGeometry(RefU64),
    /// 取回工作的三维重装：**只重查**已生成的产物，不先生成（ADR-0030 D3）。
    ///
    /// `roots` 是快照里的模型 refno（库供数按它一根一条 `anc CONTAINS` 查）；`scope_targets`
    /// 是清场前点过眼睛的树目标——服务供数以它们为祖先问 `/model/records`（一个 ZONE 一次往返，
    /// 不必逐叶子问）。`scope_targets` 为空 = 老快照没有范围记录，服务供数退到按 `roots` 逐个查。
    /// `split_sites` 是 `scope_targets` 里的顶层 SITE（宿主从树根层认出来的）：服务供数对它们
    /// 先拆成 ZONE 再按成员取（计划 T1 / T2）。
    Models {
        roots: Vec<RefU64>,
        scope_targets: Vec<RefU64>,
        split_sites: Vec<RefU64>,
        /// 这次重装是不是在清偿「数据已应用、三维欠着」那笔账（`Evt::Models` 原样带回）。
        debt_reload: bool,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// eye 显示路径：以点下去的每个目标为祖先查已生成的模型（ADR-0030 D1）。查询这一臂
    /// 本身只查不生；查空 / 库无模型时**默认重新生成**的兜底在宿主（`Evt::ModelScope`
    /// 回包与 `Evt::DbnumModelProbe` 会合后由 [`Req::GenerateModels`] 发出）。
    /// `split_sites` 是 `targets` 里的顶层 SITE（宿主从树根层认出来的）：服务供数对它们先拆成
    /// ZONE 再按成员有界并发取（计划 T1 / T2）；其余目标一个祖先一发，形状不变。
    ModelScopes {
        epoch: u64,
        targets: Vec<RefU64>,
        split_sites: Vec<RefU64>,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// 库级模型预检查：`GET /dbnums/{dbnum}/model/roots` 的就绪根快照（有根就绪即「这个库有
    /// 按当前源生成且仍最新的模型」，判据见 `DbnumModelRoots::has_model`）。与 `ModelScopes`
    /// 同帧同发——结果显示路径用它抢在 records 回空之前认账；它是枚举级重查询，按库单飞，宿主去重。
    DbnumModelProbe {
        epoch: u64,
        dbnum: u32,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// 命令行按名称定位元素。
    ResolveName(String),
    /// 标题栏搜索框的一次查询。前缀走库的名称索引（全库范围，毫秒级），子串走
    /// 本地 ngram 索引（当前 MDB 范围，亚毫秒），一条 Evt 把两路一起带回去。
    ///
    /// 不带搜索范围：子串那一路的范围是**建索引时**定下的，跟着索引走；前缀路
    /// 本来就不限库。
    SearchElements { epoch: u64, query: String },
    /// 校验子串索引的陈旧戳，该建就建。单飞，重复发不会叠加。
    CheckSearchIndex,
    /// 强制重建子串索引（命令行 `reindex`）：跳过戳比对。
    ///
    /// 它是「戳看不见的改动」唯一的门——没有水位的库里发生纯改名，行数与水位
    /// 都不动，自动校验永远发现不了。
    RebuildSearchIndex,
    /// 右键「重新生成模型」（ADR-0030 D2）：对选中的每个目标**各一发**
    /// `POST /model/generate { refno, force: true }`，服务端自己解根、删旧、重算。
    /// 客户端不清点、不解根、不删产物；一条请求里顺序跑完整批，回执整批回
    /// （`Evt::ModelsGenerated`），宿主再对成功的目标发显示。显示路径的默认生成
    /// （`begin_auto_generate`）走同一条通道，但 `force = false`。
    ///
    /// 房间参照模型不在这一趟的操心范围：服务端启动时就建好它，生成路径上的房间
    /// 计算照常被 `ensure_ready` 把关——真撞上还在建 / 建死，那一发如实 409 回来。
    GenerateModels {
        epoch: u64,
        refnos: Vec<RefU64>,
        /// 右键 `true`（先删后生成）；显示路径的默认生成 `false`：显示补齐不许先删（gen-model
        /// spec §4.5）——「查空」误判时 `force = true` 会把库里已有的模型删掉，而范围真没有模型时
        /// `force = false` 一样整根生成。
        force: bool,
        /// 本端放弃等待：取回工作 / 换面要先排干在途请求，宿主先置位，补齐循环就不再轮询、
        /// 还没发出的目标不再发；已发出的生成服务端照跑（「后台继续」）。
        cancel: Arc<std::sync::atomic::AtomicBool>,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// Spec 041：显示 / 重新生成模型前的只读预检，查看目标节点所在库是否缺入库数据。
    NodeDataIngestPreflight {
        epoch: u64,
        refno: RefU64,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// Spec 041：用户确认「先解析保存」后，将节点所在库（含前置系统库）排入后台入库队列。
    NodeDataIngestEnqueue {
        epoch: u64,
        refno: RefU64,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// 右键「清理模型」（2026-10-10 清理模型计划）：对选中的每个目标**各一发**
    /// `DELETE /model/subtree?refno&confirm`，服务端按子树删产物行、不重算。与生成同形：
    /// 顺序跑完整批，回执整批回（`Evt::ModelsCleaned`），宿主再把成功目标名下的模型卸掉。
    CleanupModels {
        epoch: u64,
        refnos: Vec<RefU64>,
        /// 确认框上「一并删除网格文件」那一格（2026-10-23）：`true` 时请求带
        /// `purge_meshes=true`，服务端把这片范围引用过的内容寻址 `.mesh` 也从磁盘删掉。
        /// 网格是可能被其他范围复用的东西，所以这个值只在人勾着的时候才是 `true`。
        purge_meshes: bool,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// 树定位目标的祖先链。目标不在已加载的树里时才发，见 ADR-0014。
    Ancestors(RefU64),
    /// 虚拟孔洞（ADR-0031 阶段一）的映射确认：这一批参考号在不在库里。
    ///
    /// 顺序一条一条查祖先链（`face.ancestors`），链首就是自己才算存在——
    /// 与树定位同一份语义，查不动（`Err`）按不存在算：映射失败只影响这一条
    /// 记录，不该让整趟导入陪葬。`epoch` 原样带回，宿主靠它丢弃过期回包。
    VirtualHoleTargets { epoch: u64, refnos: Vec<RefU64> },
    /// 丢查询缓存并重跑启动序列。连库失败后命令行上的「重试」走这条，结果仍走
    /// `Evt::Ready`。
    Reconnect,
    /// 换供数模式（ADR-0026 热切）：排干在途 → 丢缓存 → **两条通道同拍换面** → 重跑
    /// 启动序列，结果仍走 `Evt::Ready`。宿主在发它之前已经清场并拍好快照，`Ready` 之后
    /// 按取回工作那条路重装（计划 §5.3）。这是数据线程里换面的**唯一**入口——数据线程
    /// 自己不许根据错误换面。
    SwitchReadFace(ReadFaceKind),
    ModelUpdatePreview {
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    ModelUpdateExecute {
        base: String,
        project: String,
        mdb: String,
        namespace: String,
        /// 勾选集折算的 dbnum 子集（ADR-020）。`None` = 全范围。
        dbnums: Option<Vec<u32>>,
        /// `true` 只表示模型更新向导的确认按钮；队列里的即时扫描为 `false`。
        from_wizard: bool,
    },
    /// 库行「重算模型（整库）」：`POST /api/v1/dbnums/{dbnum}/model/rebuild`
    /// （2026-09-10 重新计算计划 R1）。回执一个 task_id，进度看任务队列。
    ModelRebuild {
        base: String,
        project: String,
        mdb: String,
        namespace: String,
        dbnum: u32,
    },
    /// 「重新生成房间」（全库）：`POST /api/v1/rooms/rebuild`——服务端清掉两张房间
    /// 边表、换代重建常驻参照模型、逐库整库重算房间关系。202 受理之后本端轮询
    /// `/health` 画进度（`Evt::ResidentWait`），全部段落走完回 `Evt::RoomsRebuilt`。
    ///
    /// `cancel` 是「后台继续」：重建一旦发出服务端收不回，置位只是让本端停止轮询、
    /// 摘掉进度屏——服务端照跑到底。
    RebuildRooms {
        epoch: u64,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// 库行「清理模型（整库）」：`DELETE /api/v1/dbnums/{dbnum}/model?confirm={dbnum}`。
    /// `epoch` 认帧，与右键清理同一套：晚到的回执对不上就丢掉。
    ///
    /// `purge_meshes` = 确认框上「一并删除网格文件」那一格：勾了服务端另把这个库引用过的
    /// `.mesh` 从盘上删掉（老服务端不认这一格，静默忽略）。
    CleanupDbnumModel {
        epoch: u64,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
        dbnum: u32,
        purge_meshes: bool,
    },
    /// 取回工作：丢缓存，重查 SITE 根层与这些已展开分支的子层。
    ///
    /// 分支由 App 侧算好交下来。数据线程不认识展开状态，也不该认识——它只是
    /// 「照这张单子重查一遍」。
    GetWork {
        branches: Vec<RefU64>,
        /// 数据已应用但模型仍在后台生成时为 false：刷新树与属性，保留当前三维。
        reload_models: bool,
    },
    /// 队列面板的一次轮询（队列快照 + 任务表 + health + 持久欠账）。
    QueuePoll {
        id: u64,
        base: String,
        skip_pending: bool,
        include_status: bool,
    },
    /// 增量记录页「加载更早」：`GET /tasks?before=<created_at>`，只要终态历史。
    OlderTasks { base: String, before: String },
    /// 增量记录页「变化清单」：`GET /tasks/{id}/changes`。
    TaskChanges { base: String, task_id: String },
    IncrementWindows { base: String, check: plant_ui::increment_view::WindowCheck },
    IncrementView { base: String, query: plant_ui::increment_view::Query },
    /// 暂停 / 恢复出队。
    QueueSetPaused { base: String, paused: bool },
    /// 复活一行死信。它不排新的数据批次，结果一律等下一拍轮询。
    RetryPendingUnit {
        base: String,
        project: String,
        mdb: String,
        namespace: String,
        root_refno: String,
    },
    DataPublish {
        base: String,
        request: PublishRequest,
    },
    PreviewDataPublish {
        epoch: u64,
        base: String,
        request: PublishRequest,
    },
    /// 向数据中心（rs-server）查询当前已登录用户（`/get_user`）。
    FetchCurrentUser {
        epoch: u64,
        base: String,
    },
    /// 并发查询模型后端 (`/api/v1/health`) 与数据服务 (`/api/metadata/meta`) 的版本号。
    FetchServiceVersions {
        model_base: String,
        data_base: String,
    },
    LookupDataPublishDeletions {
        base: String,
        request: PublishRequest,
    },
    RoomCodePublish {
        base: String,
        request: RoomCodePublishRequest,
    },
    /// 新入口「三维数据提资」的请求（提资前检查、更新到最新、预览、查待删除、提交），见 `data_handover`。
    /// 旧入口「三维数据接口」照旧走上面那几条。
    DataHandover(crate::data_handover::Req),
    CommandQuery {
        epoch: u64,
        label: String,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
        tool: String,
        arguments: serde_json::Value,
    },
    /// 一条 BRAN 的 MBD 尺寸标注（优先按对象判型，旧服务回退管道端点）。
    /// 不走读面：尺寸标注只有模型服务这一条路（计划边界「MBD 永远走模型服务，与命令面
    /// 同口径」）——求解器要的成员结点视图只有服务端会拼，库供数下也一样。
    /// `epoch` 认帧：右键换了别的 BRAN、或者已经点了隐藏，晚到的旧结果不许再贴回来。
    PipeDimensions { epoch: u64, refno: RefU64 },
    /// 房间树的在册房间清单（`GET /api/v1/spatial/rooms`，plant3d-web「房间」页签移植）。
    ///
    /// 不走读面：树是 gen-model 服务端聚合的（ADR 0068：单元根派生、跨房去重、直段补全），库供数没有
    /// 第二条路（计划 D2）——库供数下宿主不发这条，面板显一句注释。`epoch` 认帧：刷新 / 重连之后晚到的旧清单丢。
    SpatialRooms { epoch: u64 },
    /// 范围查询及其按需明细，查询快照独立于在册房间树。
    SpatialRange {
        serial: u64,
        job: Box<plant_ui::room_range::Search>,
    },
    Survey(crate::measurement::Request),
    SpatialAlong { epoch: u64, job: plant_ui::branch_structure::Job },
    SpatialMeasure {
        epoch: u64,
        source: RefU64,
        target: RefU64,
    },
    /// 部署向导只读预览，不覆盖工作台的完整房间树。
    DeploymentRoom { room: RefU64, dbnums: String },
    /// 一间房的层级树，或按 `only` 补一组叶子（`GET /api/v1/spatial/rooms/{a_b}/tree?tubes=1[&unit=|&other_noun=]`）。
    SpatialRoomTree {
        epoch: u64,
        room: RefU64,
        only: Option<plant_ui::room_tree::LeafSelector>,
    },
    /// PBS 树的根（`GET /api/v1/pbs/roots`，plant3d-web「PBS」页签移植，ADR-0037）。
    ///
    /// 不走读面：PBS 树是 gen-model 服务端建的，库供数没有第二条路（计划 D2）。`epoch` 认帧：刷新 / 重连之后晚到的旧回包丢。
    PbsRoots { epoch: u64 },
    /// 一层子节点（`GET /api/v1/pbs/children?parent=`）。
    PbsChildren {
        epoch: u64,
        parent: plant_ui::pbs_tree::PbsNodeId,
    },
    /// 根 → 构件的整条路（`GET /api/v1/pbs/ancestors?refno=`），外部选中联动用。
    PbsAncestors { epoch: u64, refno: RefU64 },
    PbsRebuild { epoch: u64 },
    /// 节点下全部构件的 refno（`GET /api/v1/pbs/refnos?node=`），眼睛 / 隔离 / 聚焦 / 加载用。
    PbsRefnos {
        epoch: u64,
        node: plant_ui::pbs_tree::PbsNodeId,
    },
}

/// 一次取回工作重新查回来的那部分树。
pub struct GetWork {
    pub sites: Vec<EleTreeNode>,
    /// 分组入口（GPWL）。读不到只是这一段保持原样，原因随附，不让整次取回作废。
    pub group_roots: Result<Vec<EleTreeNode>, String>,
    pub reload_models: bool,
    /// 重查成功的分支及其新的直接子层（解析视图）。
    pub branches: Vec<(RefU64, TreeLevel)>,
    /// 服务端明确确认不存在的分支；与暂时查询失败分开处理。
    pub missing: Vec<RefU64>,
    /// 重查失败的分支及原因。一个分支查不动不该让整次取回作废，
    /// 它那一层就保持原样，失败单独进日志。
    pub failed: Vec<(RefU64, String)>,
}

/// 启动序列（连接 + 工程标识 + SITE 根层）的合并产物。
pub struct ReadyInfo {
    pub project: String,
    /// 当前 MDB 名（带前导 `/`）。模型更新用它定本期执行范围。
    pub mdb: String,
    pub ns: String,
    pub db_nums: Vec<u32>,
    pub cache_versions: Vec<(u32, u64, u64)>,
    /// 开始读取根层的时刻。首次队列快照只补这之后完成的批次，避免启动期间漏刷新。
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub sites: Vec<EleTreeNode>,
    /// 分组入口（GPWL）。读不到只是树上少了分组那一段，不让连接作废；原因随附进日志。
    pub group_roots: Result<Vec<EleTreeNode>, String>,
    /// 根层每个 SITE 属于哪个库（`(库号, SITE 名)`）。模型更新面板的 SITE 列用它认库；
    /// 库供数给不出库号，那一面恒空。
    pub site_dbs: Vec<(u32, String)>,
}

impl From<&ReadyInfo> for Scope {
    fn from(info: &ReadyInfo) -> Self {
        Self {
            project: info.project.clone(),
            ns: info.ns.clone(),
            mdb: info.mdb.clone(),
            dbnums: info.db_nums.clone(),
            cache_versions: info.cache_versions.clone(),
        }
    }
}

pub enum Evt {
    History(u64, anyhow::Result<Box<crate::history_api::Reply>>),
    HistoryCatalog(u64, anyhow::Result<crate::history_archive::Catalog>),
    WritePreview(u64, anyhow::Result<()>),
    Pair(u64, anyhow::Result<crate::site_access::PairReply>),
    SubtreeBounds {
        epoch: u64,
        target: RefU64,
        result: anyhow::Result<crate::read_face::SubtreeBounds>,
    },
    Ready(anyhow::Result<ReadyInfo>),
    Children(RefU64, anyhow::Result<TreeLevel>),
    Props(RefU64, u64, anyhow::Result<Vec<plant_ui_data::Attr>>),
    /// 构件的房间归属，已分型。`refno` / `seq` 原样带回：宿主只采纳「仍是主选中、且是最后一次问的」
    /// 那一份，重试前发出的旧问题晚到也盖不掉新答案。
    ElementRooms {
        refno: RefU64,
        seq: u64,
        outcome: RoomsOutcome,
    },
    PanelRoom(RefU64, anyhow::Result<Option<RefU64>>),
    RoomPanels(RefU64, anyhow::Result<Vec<RefU64>>),
    /// 房间详情。`Ok(None)` = 这个 refno 在库里查不到（不是查询失败）。
    RoomDetail {
        id: u64,
        room: RefU64,
        result: anyhow::Result<Option<plant_ui_data::room::RoomDetail>>,
    },
    /// 房间体的面板记录，只含在册面板。`Err` = 读面没走通；空表 = 在册面板都还没有模型。
    RoomVolume {
        epoch: u64,
        room: RefU64,
        result: anyhow::Result<Vec<aios_core::GeomInstQuery>>,
    },
    RoomsOverview {
        epoch: u64,
        result: anyhow::Result<crate::room_catalog::Listing>,
    },
    RoomEditAccess(u64, Vec<RefU64>, Result<(), String>),
    Assignment(u64, Result<serde_json::Value,String>),
    BrowserContents {
        epoch: u64,
        room: RefU64,
        result: anyhow::Result<plant_ui::room_browser::Contents>,
    },
    BrowserProgress {
        epoch: u64,
        done: usize,
        total: usize,
    },
    BrowserReport {
        epoch: u64,
        result: Result<crate::room_export::Report, (String, anyhow::Error)>,
    },
    RoomOverviewCounts {
        epoch: u64,
        response: Option<plant_ui::room_tree::RoomsResponse>,
    },
    /// 全部在册 PANEL → 所属房间。
    PanelRooms(anyhow::Result<(std::collections::HashSet<RefU64>, Vec<(RefU64, RefU64)>)>),
    /// Spooling 六类分组统计。
    SpoolingOverview(anyhow::Result<Vec<plant_ui_data::spooling::SpoolGroup>>),
    /// 某一类 spool 元素的行。`noun` 原样带回，晚到的旧分组结果要认得出来才好丢。
    SpoolRows(
        String,
        anyhow::Result<Vec<plant_ui_data::spooling::SpoolRow>>,
    ),
    /// 一个 spool 元素的成员。`of` 原样带回，理由同上。
    SpoolMembers(
        RefU64,
        anyhow::Result<Vec<plant_ui_data::spooling::SpoolMember>>,
    ),
    /// 一个 spool 元素名下的几何 refno。`refno` 原样带回，理由同上：晚到的旧结果
    /// 要认得出来才好丢。
    SpoolGeometry(RefU64, anyhow::Result<Vec<RefU64>>),
    /// 取回工作重装的整批模型记录，连同每个库认下的取数源（spec §4.12）：日志据此
    /// 说出哪几个库此刻由 API 从内存供数。
    Models(bool, anyhow::Result<crate::model_update_api::ModelRecords>),
    /// 取回工作重查模型的进度（库供数每根一步；服务供数整批一次回，只有收尾那一拍）。
    ReloadProgress {
        done: usize,
        total: usize,
    },
    /// 一个窗口的结果一起交付，避免原生端在发送过程中只拿一部分目标取景。
    ModelScopeBatch(
        u64,
        Vec<(RefU64, anyhow::Result<crate::model_update_api::ModelRecords>)>,
    ),
    /// 提前显示的首批空间块，撤销时传 None。只有 ModelScope 能提交正式记录。
    SceneTile(u64, RefU64, Option<plant_ui_view3d::ScenePreview>),
    /// 范围查询进度。多目标服务查询按协议批次汇报，组装完毕再交付模型。
    ModelScopeProgress {
        epoch: u64,
        target: RefU64,
        done: usize,
        total: usize,
    },
    /// 以 `target` 为祖先查到的已生成模型。`Ok` 且为空 = 范围内没有已生成的模型
    /// （不是失败，ADR-0030 D1）；老服务端对没生成过的范围回 409 `not_generated`，
    /// 宿主把它当同一件事（ADR-0030 后果 6）。
    ModelScope(
        u64,
        RefU64,
        anyhow::Result<crate::model_update_api::ModelRecords>,
    ),
    /// 库级模型预检查的回包（`Req::DbnumModelProbe`）。`Ok` 且 `has_model()` 为假 =
    /// 这个库没有按当前源生成的模型——宿主据此默认重新生成；`Err` 按「不知道」放行。
    DbnumModelProbe {
        epoch: u64,
        dbnum: u32,
        result: anyhow::Result<crate::model_update_api::DbnumModelRoots>,
    },
    ResolvedName(String, anyhow::Result<Option<RefU64>>),
    /// 一次搜索的结果。搜索框每敲一下就发一条，晚到的旧结果靠 `epoch` 认出来丢掉；
    /// `query` 原样带回，绘制层拿它确认手上这份命中是不是当前输入的。
    ///
    /// 两路分开报：前缀那一路打库，会失败；子串那一路查本地索引，「没就绪」
    /// 不是失败。合成一个 `Result` 就会让库断线时连本地索引的命中一起消失。
    SearchElements {
        epoch: u64,
        query: String,
        prefix: anyhow::Result<Vec<plant_ui_data::NameHit>>,
        substring: SubstringHits,
    },
    /// 子串索引的状态变化：启动打开、后台重建的每一格进度、失败各一条。
    SearchIndex(SearchIndexState),
    /// 右键「重新生成模型」整批回执：每个目标各一份成败，按请求顺序。`epoch` 认帧——
    /// 确认那一刻钉住的号，对不上的是上一趟的尾巴，丢弃。
    ModelsGenerated {
        epoch: u64,
        outcomes: Vec<(
            RefU64,
            anyhow::Result<crate::model_update_api::GenerateReply>,
        )>,
    },
    /// 「等房间参照模型装载 / 重建」的进度：只在 `RebuildRooms` 那一趟里发——
    /// `Building` 每拍一条，`Ready` 翻篇一条。`epoch` 认帧，与 `ModelsGenerated` 同一套。
    ResidentWait {
        epoch: u64,
        status: crate::model_update_api::ResidentStatus,
    },
    /// 「重新生成房间」的收摊回执：重建 + 逐库重算全部走完是 `Ok(())`；
    /// 建死 / 等超时是 `Err`。「后台继续」之后这条被帧号丢掉，不再发。
    RoomsRebuilt {
        epoch: u64,
        result: anyhow::Result<()>,
    },
    /// 右键「清理模型」整批回执：每个目标各一份成败，按请求顺序。`epoch` 认帧，与生成同一套。
    ModelsCleaned {
        epoch: u64,
        outcomes: Vec<(
            RefU64,
            anyhow::Result<crate::model_update_api::CleanupReply>,
        )>,
    },
    /// Spec 041：节点所在库入库预检回执。
    NodeDataIngestPreflight {
        epoch: u64,
        result: anyhow::Result<Option<crate::model_update_api::NodeDataIngestBlock>>,
    },
    /// Spec 041：节点确认「先解析保存」后的入队回执。
    NodeDataIngestEnqueue {
        epoch: u64,
        result: anyhow::Result<Option<crate::model_update_api::NodeDataIngestBlock>>,
    },
    /// 目标的祖先链，「自己 -> 上级 -> …」序。带上请求时的那个 refno：
    /// 连续定位只算最后一次，晚到的旧链要认得出来才好丢。
    Ancestors(RefU64, anyhow::Result<Vec<RefU64>>),
    /// 虚拟孔洞映射确认的回包：每个参考号在不在库里，按请求顺序。
    /// `epoch` 对不上当前帧的整包宿主丢弃。
    VirtualHoleTargets {
        epoch: u64,
        results: Vec<(RefU64, bool)>,
    },
    ModelUpdatePreview(anyhow::Result<Preview>),
    /// 「扫描 + 入队」的回执。合流之后它不再是单个 task_id。
    ModelUpdateExecute {
        from_wizard: bool,
        result: anyhow::Result<Enqueued>,
    },
    /// 「重算模型（整库）」的回执，带上是哪个库。真值等下一拍队列轮询。
    ModelRebuild {
        dbnum: u32,
        result: anyhow::Result<crate::model_update_api::ModelRebuildReceipt>,
    },
    /// 「清理模型（整库）」的回执。成功之后宿主按 `ref0s` 卸三维；缺席则只记日志。
    /// `epoch` 对不上当前确认框的那一帧就丢掉。
    DbnumModelCleaned {
        epoch: u64,
        dbnum: u32,
        result: anyhow::Result<crate::model_update_api::DbnumModelCleanupReceipt>,
    },
    /// 取回工作的整批结果。根层查不动就是整次失败——根层没了树无从谈起。
    GetWork(anyhow::Result<GetWork>),
    /// 队列面板的一次轮询结果。四份数据一起换代，不留自相矛盾的中间态。
    QueuePoll(u64, anyhow::Result<QueuePoll>),
    /// 「加载更早」的一页终态任务（含 `has_more`）。
    OlderTasks(anyhow::Result<plant_ui::task_queue::TaskList>),
    /// 一条任务的元素级变化清单（带 task_id，失败也要知道是谁的）。
    TaskChanges(String, anyhow::Result<plant_ui::task_queue::TaskChanges>),
    IncrementWindows(u64, anyhow::Result<plant_ui::increment_view::WindowUpdate>),
    IncrementView(u64, anyhow::Result<plant_ui::increment_view::Report>),
    /// 暂停 / 恢复的回执。真值仍以下一次轮询的快照为准，这里只负责把失败说出来。
    QueueSetPaused(bool, anyhow::Result<()>),
    /// 复活死信的回执，带上是哪一个根。真值同样等下一拍快照。
    RetryPendingUnit(String, anyhow::Result<()>),
    DataPublish(
        PublishRequest,
        anyhow::Result<crate::data_publish_api::SubmitResult>,
    ),
    DataPublishPreview(
        u64,
        anyhow::Result<plant_ui::data_publish::PublishPreviewData>,
    ),
    DataPublishDeletions(anyhow::Result<Vec<plant_ui::data_publish::DeletionCandidate>>),
    RoomCodePublish(anyhow::Result<crate::data_publish_api::SubmitResult>),
    /// 新入口「三维数据提资」的回包，见 `data_handover`。
    DataHandover(crate::data_handover::Evt),
    CurrentUser(u64, anyhow::Result<Option<crate::startup::AuthUser>>),
    ServiceVersions {
        backend_health: Result<plant_ui::task_queue::Health, String>,
        data_service: Result<crate::data_publish_api::DataServiceMeta, String>,
    },
    CommandQuery {
        epoch: u64,
        label: String,
        result: anyhow::Result<crate::model_update_api::QueryReply>,
    },
    /// 一条 BRAN 的尺寸标注回包。`epoch` / `refno` 原样带回：帧号对不上的旧结果丢弃。
    /// 错误是分好型的 [`crate::mbd_api::MbdError`]，界面按型给出路，不解析字符串。
    PipeDimensions {
        epoch: u64,
        refno: RefU64,
        result: Result<plant_mbd::MbdV2PipeData, crate::mbd_api::MbdError>,
    },
    /// 房间树的在册房间清单回包。错误是分好型的 [`crate::spatial_api::SpatialError`]。
    SpatialRooms {
        epoch: u64,
        result: Result<plant_ui::room_tree::RoomsResponse, crate::spatial_api::SpatialError>,
    },
    /// 可选的在册构件数。只补计数，不能覆盖已经展开的树。
    SpatialRoomCounts {
        epoch: u64,
        response: plant_ui::room_tree::RoomsResponse,
    },
    /// 范围查询回包，通过序号丢弃切换项目后晚到的结果。
    SpatialRange {
        serial: u64,
        result: Result<plant_ui::room_range::Response, String>,
    },
    Survey(crate::measurement::Reply),
    SpatialAlong { epoch: u64, result: Result<plant_ui::branch_structure::Page, String> },
    SpatialMeasure {
        epoch: u64,
        result: Result<plant_ui::room_range::Measurement, String>,
    },
    DeploymentRoom {
        room: RefU64,
        result: Result<Vec<RefU64>, String>,
    },
    /// 一间房的树 / 一组叶子回包。`room` / `only` 原样带回：宿主按它们找到是哪个节点在等。
    SpatialRoomTree {
        epoch: u64,
        room: RefU64,
        only: Option<plant_ui::room_tree::LeafSelector>,
        result: Result<plant_ui::room_tree::TreeResponse, crate::spatial_api::SpatialError>,
    },
    /// PBS 树的根回包。错误是分好型的 [`crate::pbs_api::PbsError`]。
    PbsRoots {
        epoch: u64,
        result: Result<plant_ui::pbs_tree::PbsNodesResponse, crate::pbs_api::PbsError>,
    },
    /// 一层子节点回包。`parent` 原样带回：宿主按它找到是哪个节点在等。
    PbsChildren {
        epoch: u64,
        parent: plant_ui::pbs_tree::PbsNodeId,
        result: Result<plant_ui::pbs_tree::PbsNodesResponse, crate::pbs_api::PbsError>,
    },
    /// 根 → 构件的路回包；`refno` 原样带回：只认最近一次外部选中的那一个。
    PbsAncestors {
        epoch: u64,
        refno: RefU64,
        result: Result<plant_ui::pbs_tree::PbsPathResponse, crate::pbs_api::PbsError>,
    },
    PbsRebuild {
        epoch: u64,
        result: Result<plant_ui::pbs_tree::PbsRebuildAccepted, crate::pbs_api::PbsError>,
    },
    /// 节点下全部构件的 refno 回包。
    PbsRefnos {
        epoch: u64,
        node: plant_ui::pbs_tree::PbsNodeId,
        result: Result<plant_ui::pbs_tree::PbsRefnosResponse, crate::pbs_api::PbsError>,
    },
    /// 队列视图的逐单元明细，带发生在哪个任务上。
    ///
    /// 这三个只有原生端的 WebSocket 构造（`model_update_ws`）；wasm 的 Feed 是
    /// 轮询兜底的桩，只发 `QueueFeedDown`，所以 wasm 目标上它们没有构造点。
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    QueueProgress(String, ProgressEvent),
    /// 有任务起讫。只当醒钟用：叫轮询早一拍去取，不拿它改行状态。
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    QueueTaskChanged,
    /// 某个库的模型取数源翻面了（WS `model_source_changed`，spec §4.12 / §5.3）：
    /// 初始化发布收口 → 数据库；回退重建清库 → 内存。**只改库行那一格、不重载场景**
    /// ——内存投影与刚发布的行是同一版文件算出来的，下一次范围重载自然读到 rocksdb。
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    ModelSourceChanged {
        dbnum: u32,
        source: plant_ui::task_queue::ModelSource,
    },
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    QueueFeedLive,
    /// 这个构建压根不订阅逐单元明细（wasm 端）。与 `QueueFeedDown` 分开：
    /// 断线是连过又掉了、可以重连、中间那段确实漏了；这一种从来没连过。
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    QueueFeedUnsubscribed(String),
    QueueFeedDown(String),
}

pub struct Bridge {
    pub scene_stop: SceneStop,
    pub req: mpsc::Sender<Req>,
    pub evt: mpsc::Receiver<Evt>,
    /// 给数据线程之外的生产者用（现在只有那条 WebSocket）。UI 每帧只认一个收端，
    /// 长连接自己另开一条 channel 的话就得在 `pump_events` 里再轮询一次。
    pub evt_tx: mpsc::Sender<Evt>,
}

/// 停止当前代次的显示读取，不影响后台更新任务或之后的显示。
#[derive(Default, Clone)]
pub struct SceneStop(std::sync::Arc<std::sync::Mutex<StopState>>);
#[derive(Default)]
struct StopState {
    before: u64,
    active: Option<(u64, futures::future::AbortHandle)>,
}
impl SceneStop {
    pub fn cancel_before(&self, next: u64) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.before = next;
        if state
            .active
            .as_ref()
            .is_some_and(|(epoch, _)| *epoch < next)
            && let Some((_, handle)) = state.active.take()
        {
            handle.abort();
        }
    }
    fn register(&self, epoch: u64) -> Option<futures::future::AbortRegistration> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if epoch < state.before {
            return None;
        }
        let (handle, registration) = futures::future::AbortHandle::new_pair();
        state.active = Some((epoch, handle));
        Some(registration)
    }
}

enum ModelLoad {
    Replace {
        roots: Vec<RefU64>,
        scope_targets: Vec<RefU64>,
        split_sites: Vec<RefU64>,
        debt_reload: bool,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    Scopes {
        epoch: u64,
        targets: Vec<RefU64>,
        split_sites: Vec<RefU64>,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    /// 换面。模型通道是串行的：排在它前面的那条在途装载做完才换，其后排队的全是新面
    /// ——与交互通道「排干在途再换」是同一个意思。只由 worker 在处理
    /// `Req::SwitchReadFace` 时转发，不经 [`route_model_load`]。
    Switch(ReadFaceKind),
}

fn route_model_load(req: Req, tx: &mpsc::Sender<ModelLoad>) -> Result<Option<Req>, ModelLoad> {
    match req {
        Req::Models {
            roots,
            scope_targets,
            split_sites,
            debt_reload,
            base,
            project,
            mdb,
            namespace,
        } => tx
            .send(ModelLoad::Replace {
                roots,
                scope_targets,
                split_sites,
                debt_reload,
                base,
                project,
                mdb,
                namespace,
            })
            .map(|_| None)
            .map_err(|error| error.0),
        Req::ModelScopes {
            epoch,
            targets,
            split_sites,
            base,
            project,
            mdb,
            namespace,
        } => tx
            .send(ModelLoad::Scopes {
                epoch,
                targets,
                split_sites,
                base,
                project,
                mdb,
                namespace,
            })
            .map(|_| None)
            .map_err(|error| error.0),
        req => Ok(Some(req)),
    }
}

/// 取回工作：先丢本进程的查询缓存，再把根层与这些分支重查一遍。
///
/// 缓存必须先丢。重查 SITE 根层走的是带 memoize 的那条查询，缓存还在的话它会
/// 原样把旧的那份还回来，界面看着刷新过了、内容一个字没变。房间那条镜像连接的
/// 缓存不归读面管（D6），所以两份都丢。
async fn get_work(
    face: &ReadFace,
    branches: &[RefU64],
    reload_models: bool,
) -> anyhow::Result<GetWork> {
    plant_ui_data::invalidate_all().await;
    face.invalidate().await;
    let sites = face.sites().await?;
    let group_roots = face
        .group_roots()
        .await
        .map_err(|error| crate::logs::error_chain(&error));
    let mut loaded = Vec::with_capacity(branches.len());
    let mut failed = Vec::new();
    let mut missing = Vec::new();
    for refno in branches {
        match face.children_resolved(*refno).await {
            Ok(kids) => loaded.push((*refno, kids)),
            Err(error) if crate::model_update_api::failure_of(&error).code == "not_found" => {
                missing.push(*refno);
            }
            Err(error) => failed.push((*refno, crate::logs::error_chain(&error))),
        }
    }
    Ok(GetWork {
        sites,
        group_roots,
        reload_models,
        branches: loaded,
        missing,
        failed,
    })
}

/// 新连接必须使用独立的索引句柄。即使新库为空、离线或建索引失败，也不能命中旧库。
async fn publish_connection(
    face: &ReadFace,
    result: anyhow::Result<ReadyInfo>,
    evt_tx: &mpsc::Sender<Evt>,
    ctx: &egui::Context,
) -> (Scope, SearchIndex) {
    let scope = result.as_ref().map(Scope::from).unwrap_or_default();
    let index = SearchIndex::default();
    let _ = evt_tx.send(Evt::Ready(result));
    ctx.request_repaint();
    if !scope.project.is_empty() {
        face.refresh_search_index(
            index.clone(),
            scope.clone(),
            false,
            evt_tx.clone(),
            ctx.clone(),
        )
        .await;
    }
    (scope, index)
}

/// 启动序列只依赖当前供数模式的读面（工程标识 + SITE 根层并发取）；镜像离线不阻断
/// 树、属性与三维。
async fn ready(face: &ReadFace) -> anyhow::Result<ReadyInfo> {
    // 分组入口与之并发，但不进 try_join：读不到只是树上少一段，不能把启动判死。
    let (core, group_roots) = futures::join!(
        async { futures::try_join!(face.identity(), face.sites(), face.site_dbs()) },
        face.group_roots(),
    );
    let (identity, sites, site_dbs) = core?;
    anyhow::ensure!(
        !identity.project.trim().is_empty(),
        "数据源未返回项目名称，请重新连接"
    );
    let observed_at = chrono::Utc::now();
    Ok(ReadyInfo {
        project: identity.project,
        mdb: identity.mdb,
        ns: identity.ns,
        db_nums: identity.db_nums,
        cache_versions: identity.cache_versions,
        observed_at,
        sites,
        group_roots: group_roots.map_err(|error| crate::logs::error_chain(&error)),
        site_dbs,
    })
}

/// 一次在途的交互读查询（[`handle_read`] 的装箱形态）。
/// 原生端 worker 由 tokio 驱动，future 必须 Send；浏览器端是 spawn_local
/// 单线程，SurrealDB 的 wasm future 本来也不是 Send，各给各的皮。
#[cfg(not(target_arch = "wasm32"))]
type InflightQuery = futures::future::BoxFuture<'static, ()>;
#[cfg(target_arch = "wasm32")]
type InflightQuery = futures::future::LocalBoxFuture<'static, ()>;

#[cfg(not(target_arch = "wasm32"))]
fn boxed_query(fut: impl Future<Output = ()> + Send + 'static) -> InflightQuery {
    Box::pin(fut)
}
#[cfg(target_arch = "wasm32")]
fn boxed_query(fut: impl Future<Output = ()> + 'static) -> InflightQuery {
    Box::pin(fut)
}

/// 服务供数下从模型服务 `GET /api/v1/spatial/rooms` 取得在册房间与房间面板登记表（不依赖直连 SurrealDB）。
async fn service_room_registry(
    scope: &Scope,
) -> anyhow::Result<(std::collections::HashSet<RefU64>, Vec<(RefU64, RefU64)>)> {
    let identity = crate::spatial_api::Identity {
        project: scope.project.clone(),
        mdb: scope.mdb.clone(),
        namespace: scope.ns.clone(),
    };
    let response =
        crate::spatial_api::rooms(&crate::model_update_api::base_url(), &identity)
            .await
            .map_err(anyhow::Error::new)?;
    if !matches!(
        response.status.as_str(),
        plant_ui::room_tree::STATUS_READY | plant_ui::room_tree::STATUS_DEGRADED
    ) {
        anyhow::bail!(
            "房间模型尚未就绪（status={}）",
            response.status
        );
    }
    Ok(plant_ui::room_tree::panel_room_registry(&response))
}

/// 房间体的取材与眼睛显示同一条只读路径（ADR-0030）：查询房间范围内已生成的几何，
/// 只留在册面板的记录。生成仍由右键发起。
async fn room_volume_records(
    face: &ReadFace,
    scope: &Scope,
    room: RefU64,
    panels: &[RefU64],
) -> anyhow::Result<Vec<aios_core::GeomInstQuery>> {
    let base = crate::model_update_api::base_url();
    let mut progress = |_: usize, _: usize| {};
    let loaded = face
        .model_instances(
            &ModelInstancesReq {
                preview: None,
                roots: &[room],
                scope_roots: &[room],
                split_sites: &[],
                identity: ServiceIdentity {
                    base: &base,
                    project: &scope.project,
                    mdb: &scope.mdb,
                    namespace: &scope.ns,
                },
            },
            &mut progress,
        )
        .await?;
    Ok(panel_records(loaded.records, panels))
}

/// 只留在册面板的记录。房间 FRMW 底下未必只有面板，不在册的面板也不参与归属计算。
/// 房间体只要几何，直段身份那一格在这儿用不上。
fn panel_records(
    records: Vec<plant_ui::ModelRecord>,
    panels: &[RefU64],
) -> Vec<aios_core::GeomInstQuery> {
    let wanted: std::collections::HashSet<RefU64> = panels.iter().copied().collect();
    records
        .into_iter()
        .filter(|record| wanted.contains(&record.refno.refno()))
        .map(|record| record.model)
        .collect()
}

/// 「查看所属房间」一次取数的结论（spec 045 FR-103）。读面两面各自给出，宿主照着画：
/// 数据线程与宿主都不再拿错误文本去猜它属于哪一种。
#[derive(Debug, Clone, PartialEq)]
pub enum RoomsOutcome {
    /// 有结论，已按归属强度排序。空表 = 算完了、确实不属于任何房间。
    Ready(Vec<plant_ui_data::room::RoomRelation>),
    /// 服务端说这份归属还没算完或判断不了（`settled` 不是 `true`），带原因。`partial` 是答复里
    /// 已经读到的行，可能不全或已过时：可以先画，但不是结论（spec 045 FR-110）。
    Pending {
        reason: String,
        partial: Vec<plant_ui_data::room::RoomRelation>,
    },
    /// 此刻答不了，但不是故障：服务端版本或口径不对、房间体制没就绪、服务端还没有这个构件、
    /// 选的是层级容器、库供数一条边都没读到（判断不了算完没有）。
    Unavailable(String),
    /// 故障，带原文。
    Failed(String),
}

/// 服务端没有这条查询（老版本），或有但答复不带口径（测试站点上跑过的草稿构建）时的出路。
const ROOMS_NEED_UPGRADE: &str =
    "当前 gen-model 不提供构件房间归属查询，请升级；或在设置里把供数切到库";

/// 只认这一个口径：自身 + 全部后代（gen-model `room_membership_api::CALIBER_SELF_AND_DESCENDANTS`）。
pub const ELEMENT_ROOMS_CALIBER: &str = "self_and_descendants";

/// 只到直接成员的旧口径，只在测试站点上跑过：BRAN 自己没有实例行，选 PIPE 时一间房都拿不到。
const LEGACY_DIRECT_MEMBERS_CALIBER: &str = "self_and_direct_members";

/// 服务供数的答复 → [`RoomsOutcome`]（FR-103）。
///
/// 按结构分型，不看 message：没有路由（`route_missing`）、带包封的 `not_found` / `container`、其它失败；
/// 成功时再依次看口径、房间体制状态、各行、`settled`。归属口径（自身加全部后代、强度排序、
/// 面板在册与否）由服务端一处定义，这里只搬字段；有一行解不出就整次判失败并点名那一行
/// ——丢掉坏行再画，等于把「漏了」画成「没有」。`settled` 不是 `true` 时行照样带出（FR-110）。
pub fn classify_element_rooms(
    reply: Result<crate::model_update_api::ElementRoomsReply, plant_ui::model_update::Failure>,
) -> RoomsOutcome {
    let reply = match reply {
        Ok(reply) => reply,
        Err(failure) if failure.code == crate::model_update_api::ROUTE_MISSING => {
            return RoomsOutcome::Unavailable(ROOMS_NEED_UPGRADE.to_owned());
        }
        Err(failure) if failure.code == "not_found" => {
            return RoomsOutcome::Unavailable("服务端还没有这个构件（可能尚未同步）".to_owned());
        }
        Err(failure) if failure.code == "container" => {
            return RoomsOutcome::Unavailable(failure.message);
        }
        Err(failure) => {
            return RoomsOutcome::Failed(format!("{}：{}", failure.code, failure.message));
        }
    };
    match reply.caliber.as_deref() {
        Some(ELEMENT_ROOMS_CALIBER) => {}
        None => {
            return RoomsOutcome::Unavailable(format!(
                "{ROOMS_NEED_UPGRADE}。这一版的答复不带口径、会漏房间，列表不画"
            ));
        }
        Some(LEGACY_DIRECT_MEMBERS_CALIBER) => {
            return RoomsOutcome::Unavailable(format!(
                "{ROOMS_NEED_UPGRADE}。这一版只算到直接成员，选管道时会漏房间，列表不画"
            ));
        }
        Some(other) => {
            return RoomsOutcome::Unavailable(format!(
                "服务端答复的口径「{other}」本界面不认识，列表不画；请把界面与 gen-model 升到同一版本"
            ));
        }
    }
    let status = reply.status.as_deref().unwrap_or_default();
    if !(status.eq_ignore_ascii_case("ready") || status.eq_ignore_ascii_case("degraded")) {
        let status = if status.is_empty() { "未知" } else { status };
        return RoomsOutcome::Unavailable(match non_blank(reply.reason.as_deref()) {
            Some(reason) => format!("房间体制未就绪（{status}）：{reason}"),
            None => format!("房间体制未就绪（{status}）"),
        });
    }
    let mut relations = Vec::with_capacity(reply.memberships.len());
    for (i, row) in reply.memberships.iter().enumerate() {
        match membership_row(row) {
            Ok(relation) => relations.push(relation),
            Err(why) => {
                return RoomsOutcome::Failed(format!(
                    "服务端的房间归属答复 memberships[{i}] 解不出：{why}"
                ));
            }
        }
    }
    let head = match reply.settled {
        Some(true) => return RoomsOutcome::Ready(relations),
        Some(false) => "房间归属还没算完",
        None => "房间归属暂时判断不了",
    };
    RoomsOutcome::Pending {
        reason: match non_blank(reply.settled_reason.as_deref()) {
            Some(reason) => format!("{head}：{reason}"),
            None => head.to_owned(),
        },
        partial: relations,
    }
}

fn non_blank(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

fn membership_row(
    row: &crate::model_update_api::ElementRoomMembership,
) -> Result<plant_ui_data::room::RoomRelation, String> {
    use std::str::FromStr;
    let parse_refno = |field: &str, raw: &str| {
        RefU64::from_str(raw).map_err(|_| format!("{field} `{raw}` 不是 refno"))
    };
    let panel=match row.panel.as_deref(){
        Some(s)=>Some(parse_refno("panel",s)?),
        None if matches!(row.assignment_status.as_deref(),Some("confirmed"|"pending"|"invalid")) && row.room.is_some()=>None,
        _=>return Err("缺 panel".into()),
    };
    let room = row
        .room
        .as_deref()
        .map(|raw| parse_refno("room", raw))
        .transpose()?;
    let room_num = row.room_num.clone().ok_or("缺 room_num")?;
    Ok(plant_ui_data::room::RoomRelation {
        assignment_status:row.assignment_status.clone(),
        holder:row.holder.as_deref().map(|s|parse_refno("holder",s)).transpose()?,
        room,
        room_num,
        room_code: row.room_code.clone(),
        panel,
        inside_count: row.inside_count,
        center_dist: row.center_dist,
        via_member: row.via_member,
    })
}

/// 并发通道里的一次交互读：查询、回执、叫醒 UI，整段自包含。
///
/// 这里只放**互相独立**的读与 HTTP 往返——它们在 [`FuturesUnordered`] 里并发
/// 推进，树的子层查询不再排在属性 / 归属 / 队列轮询后面（双击展开时第一击
/// 触发的两条选中查询曾把 Children 压在队尾）。晚到回包由 UI 侧的陈旧门
/// 丢弃，完成顺序无所谓。全局手术（Reconnect / GetWork）不进这条道：它们
/// 要独占（见 worker 循环），并发会让晚到的读把刚失效的缓存填回旧数据。
async fn handle_read(
    req: Req,
    face: Arc<ReadFace>,
    index: SearchIndex,
    scope: Scope,
    evt_tx: mpsc::Sender<Evt>,
    ctx: egui::Context,
    mut task_ctx: bevy_wasm_tasks::TaskContext,
) {
    match req {
        Req::HistoryCatalog(token,base) => {
            let _ = evt_tx.send(Evt::HistoryCatalog(token,crate::history_archive::fetch(&base).await));
        }
        Req::History(job) => {
            let crate::history_api::Job {token,client,query,cancel}=*job;
            if let Ok(reply)=futures::future::Abortable::new(face.history(&client,query),cancel).await {
                let _=evt_tx.send(Evt::History(token,reply.map(Box::new)));
            }
        }
        Req::SubtreeBounds { epoch, target } => {
            let r = face.subtree_bounds(target, &scope).await;
            let _ = evt_tx.send(Evt::SubtreeBounds {
                epoch,
                target,
                result: r,
            });
        }
        Req::Children(refno) => {
            let r = face.children_resolved(refno).await;
            let _ = evt_tx.send(Evt::Children(refno, r));
        }
        Req::Props(refno, sequence) => {
            let r = face.props(refno, &scope).await;
            let _ = evt_tx.send(Evt::Props(refno, sequence, r));
        }
        Req::ElementRooms { refno, noun, seq } => {
            let outcome = face.element_rooms(refno, noun.as_deref(), &scope).await;
            let _ = evt_tx.send(Evt::ElementRooms {
                refno,
                seq,
                outcome,
            });
        }
        Req::PanelRoom(refno) => {
            let r = if face.kind() == plant_ui::settings::ReadFaceKind::Service {
                service_room_registry(&scope).await.map(|(_, panels)| {
                    panels
                        .into_iter()
                        .find_map(|(p, room)| (p == refno).then_some(room))
                })
            } else {
                match require_mirror_feature("房间").await {
                    Ok(()) => plant_ui_data::room::panel_room(refno.into()).await,
                    Err(error) => Err(error),
                }
            };
            let _ = evt_tx.send(Evt::PanelRoom(refno, r));
        }
        Req::RoomPanels(refno) => {
            let r = if face.kind() == plant_ui::settings::ReadFaceKind::Service {
                service_room_registry(&scope).await.map(|(_, panels)| {
                    panels
                        .into_iter()
                        .filter_map(|(panel, room)| (room == refno).then_some(panel))
                        .collect()
                })
            } else {
                match require_mirror_feature("房间").await {
                    Ok(()) => plant_ui_data::room::room_panels(refno.into()).await,
                    Err(error) => Err(error),
                }
            };
            let _ = evt_tx.send(Evt::RoomPanels(refno, r));
        }
        Req::RoomDetail { id, room: refno } => {
            let r = if face.kind() == ReadFaceKind::Service {
                let identity = crate::spatial_api::Identity {
                    project: scope.project.clone(),
                    mdb: scope.mdb.clone(),
                    namespace: scope.ns.clone(),
                };
                crate::room_catalog::detail(&crate::model_update_api::base_url(), &identity, refno).await
            } else {
                plant_ui_data::room::room_detail(refno.into(), 8).await
            };
            let _ = evt_tx.send(Evt::RoomDetail {
                id,
                room: refno,
                result: r,
            });
        }
        Req::RoomVolume {
            epoch,
            room,
            panels,
        } => {
            let result = room_volume_records(&face, &scope, room, &panels).await;
            let _ = evt_tx.send(Evt::RoomVolume {
                epoch,
                room,
                result,
            });
        }
        Req::RoomEditAccess(epoch, ids) => {
            let result=if face.kind()==ReadFaceKind::Service && !ids.is_empty() {
                let identity=crate::spatial_api::Identity{project:scope.project,mdb:scope.mdb,namespace:scope.ns};
                crate::site_access::check_room_edit(&ids,&identity).await.map_err(|e|e.to_string())
            }else{Err("请连接支持房间纠正的模型服务".into())};
            let _=evt_tx.send(Evt::RoomEditAccess(epoch,ids,result));
        }
        Req::Assignment(job) => {
            let seq=job.seq;
            let result=if face.kind()!=ReadFaceKind::Service {
                Err("直连库仅提供自动计算归属。请连接启用人工纠正的模型服务。".to_owned())
            } else {
                crate::room_assignment::send(job,crate::spatial_api::Identity{project:scope.project,mdb:scope.mdb,namespace:scope.ns}).await.map_err(|e|format!("{e:#}"))
            };
            let _=evt_tx.send(Evt::Assignment(seq,result));
        }
        Req::BrowserContents {
            epoch,
            row,
            version,
        } => {
            let identity = crate::spatial_api::Identity {
                project: scope.project,
                mdb: scope.mdb,
                namespace: scope.ns,
            };
            let base = crate::model_update_api::base_url();
            let result = crate::room_contents::fetch(
                &row,
                &base,
                &identity,
                version.as_deref(),
                face.kind() == ReadFaceKind::Service,
            )
            .await;
            let _ = evt_tx.send(Evt::BrowserContents {
                epoch,
                room: row.room,
                result,
            });
        }
        Req::BrowserReport {
            epoch,
            rows,
            version,
        } => {
            let identity = crate::spatial_api::Identity {
                project: scope.project,
                mdb: scope.mdb,
                namespace: scope.ns,
            };
            let base = crate::model_update_api::base_url();
            let total = rows.len();
            let service = face.kind() == ReadFaceKind::Service;
            let mut loaded = Vec::with_capacity(total);
            let (export_base,export_identity,export_version)=(base.clone(),identity.clone(),version.clone());
            let tasks = rows.clone();
            let mut jobs = futures::stream::iter(tasks.into_iter().map(move |row| {
                let base = export_base.clone();
                let identity = export_identity.clone();
                let version = export_version.clone();
                async move {
                    crate::room_contents::fetch(&row, &base, &identity, version.as_deref(), service)
                        .await
                }
            }))
            .buffered(4);
            let mut failed = None;
            while let Some(value) = jobs.next().await {
                match value {
                    Ok(value) => loaded.push(value),
                    Err(error) => {
                        let r = &rows[loaded.len()];
                        failed = Some((format!("{} {}", r.room_num, r.room.to_e3d_id()), error));
                        break;
                    }
                }
                let _ = evt_tx.send(Evt::BrowserProgress {
                    epoch,
                    done: loaded.len(),
                    total,
                });
                ctx.request_repaint();
            }
            if failed.is_none() && let Some(rev)=version.as_deref().and_then(|v|crate::room_catalog::split_version(v).1)
                && let Err(error)=crate::room_assignment::verify_revision(identity,rev).await{
                failed=Some(("归属版本已变化".into(),error));
            }
            drop(jobs);
            let result = match failed {
                Some(e) => Err(e),
                None => Ok(crate::room_export::Report { rows, loaded }),
            };
            let _ = evt_tx.send(Evt::BrowserReport { epoch, result });
        }
        Req::RoomsOverview { epoch } => {
            if face.kind() == ReadFaceKind::Service {
                let identity = crate::spatial_api::Identity {
                    project: scope.project.clone(),
                    mdb: scope.mdb.clone(),
                    namespace: scope.ns.clone(),
                };
                let base = crate::model_update_api::base_url();
                let publish = |list: Result<_, crate::spatial_api::SpatialError>| {
                    let result = list
                        .map_err(anyhow::Error::new)
                        .and_then(crate::room_catalog::overview);
                    let sent = evt_tx.send(Evt::RoomsOverview { epoch, result }).is_ok();
                    ctx.request_repaint();
                    sent
                };
                let response =
                    crate::spatial_api::overview_then_count(&base, &identity, publish).await;
                let _ = evt_tx.send(Evt::RoomOverviewCounts { epoch, response });
            } else {
                let result = plant_ui_data::room::rooms_overview().await.map(crate::room_catalog::from_store);
                let _ = evt_tx.send(Evt::RoomsOverview { epoch, result });
            }
        }
        Req::PanelRooms => {
            let r = if face.kind() == plant_ui::settings::ReadFaceKind::Service {
                service_room_registry(&scope).await
            } else {
                match require_mirror_feature("房间").await {
                    Ok(()) => plant_ui_data::room::all_panel_rooms().await.map(|rows| {
                        let rooms = rows.iter().map(|&(_, room)| room).collect();
                        (rooms, rows)
                    }),
                    Err(error) => Err(error),
                }
            };
            let _ = evt_tx.send(Evt::PanelRooms(r));
        }
        Req::SpoolingOverview => {
            // 走同一条镜像就绪闸：没连上库时给的是「镜像这一侧不通」那句注释，
            // 而不是一条 SurrealQL 报错。
            let r = match require_mirror_feature("管段").await {
                Ok(()) => plant_ui_data::spooling::spooling_overview().await,
                Err(error) => Err(error),
            };
            let _ = evt_tx.send(Evt::SpoolingOverview(r));
        }
        Req::SpoolRows(noun) => {
            let r = match require_mirror_feature("管段").await {
                Ok(()) => {
                    plant_ui_data::spooling::spool_rows(&noun, SPOOL_ROW_LIMIT).await
                }
                Err(error) => Err(error),
            };
            let _ = evt_tx.send(Evt::SpoolRows(noun, r));
        }
        Req::SpoolMembers(refno) => {
            let r = match require_mirror_feature("管段").await {
                Ok(()) => plant_ui_data::spooling::spool_members(refno.into()).await,
                Err(error) => Err(error),
            };
            let _ = evt_tx.send(Evt::SpoolMembers(refno, r));
        }
        Req::SpoolGeometry(refno) => {
            // 与上面三臂同一个镜像就绪闸：没连上库时给的是「镜像这一侧不通」那句
            // 注释，而不是一条 SurrealQL 报错。
            let r = match require_mirror_feature("管段").await {
                Ok(()) => plant_ui_data::spooling::spool_geometry(refno.into()).await,
                Err(error) => Err(error),
            };
            let _ = evt_tx.send(Evt::SpoolGeometry(refno, r));
        }
        Req::ResolveName(name) => {
            let result = face.resolve_name(&name).await;
            let _ = evt_tx.send(Evt::ResolvedName(name, result));
        }
        Req::SearchElements { epoch, query } => {
            let outcome = face.search(&query, SEARCH_LIMIT, &index).await;
            // 子串索引查炸了要说出来，否则界面只表现为「子串一条都没有」。
            if let Some(failure) = outcome.index_failure {
                let _ = evt_tx.send(Evt::SearchIndex(SearchIndexState::Failed(failure)));
            }
            let _ = evt_tx.send(Evt::SearchElements {
                epoch,
                query,
                prefix: outcome.prefix,
                substring: outcome.substring,
            });
        }
        Req::NodeDataIngestPreflight {
            epoch,
            refno,
            base,
            project,
            mdb,
            namespace,
        } => {
            let ref_str = refno.to_string();
            let result = crate::model_update_api::node_model_status_data_ingest(
                &base,
                &ref_str,
                &project,
                &mdb,
                &namespace,
            )
            .await;
            let _ = evt_tx.send(Evt::NodeDataIngestPreflight { epoch, result });
        }
        Req::NodeDataIngestEnqueue {
            epoch,
            refno,
            base,
            project,
            mdb,
            namespace,
        } => {
            let ref_str = refno.to_string();
            let result = crate::model_update_api::node_data_ingest(
                &base,
                &ref_str,
                &project,
                &mdb,
                &namespace,
            )
            .await;
            let _ = evt_tx.send(Evt::NodeDataIngestEnqueue { epoch, result });
        }
        Req::GenerateModels {
            epoch,
            refnos,
            force,
            cancel,
            base,
            project,
            mdb,
            namespace,
        } => {
            // 生成只有这一个入口（ADR-0030 D2）。右键 `force = true`：范围内已有的产物一律重算替换，
            // 解根 / 删旧 / 重算都在服务端；显示路径的默认生成 `force = false`：只补缺口、不删。
            // 顺序做：一个目标可能就是整个 ZONE，并发只会让服务端的 per-dbnum 锁互相撞。
            // 线上一律斜杠形（`24381/100677`）。
            // 没收敛（服务端 120 s 预算内没做完 / 回执里还有可重试的失败根 / 忙线 409）就进
            // `await_scope_generated`：以 force = false 逐轮补齐——凭证当前的根直接命中，
            // 只有缺口根真跑。这堵的是「服务端后台任务被重启 / 单根失败中断整片」留下的
            // 半截生成（2026-10-20 不全修复）。
            let mut batch =
                if refnos.len() > 1 && !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    Some(
                        crate::model_update_api::generate_batch(
                            &base,
                            &refnos,
                            force,
                            (&project, &mdb, &namespace),
                        )
                        .await,
                    )
                } else {
                    None
                };
            let mut outcomes = Vec::with_capacity(refnos.len());
            for refno in refnos {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    outcomes.push((
                        refno,
                        Err(anyhow::anyhow!(
                            "已放弃等待（取回工作 / 换面），已受理的作业仍可能完成"
                        )),
                    ));
                    continue;
                }
                let slash = refno.to_slash_string();
                let mut result = if let Some(items) = &mut batch {
                    items
                        .pop_front()
                        .ok_or_else(|| anyhow::anyhow!("缺少目标回执"))
                        .and_then(|result| result)
                } else {
                    crate::model_update_api::generate_model(
                        &base, &slash, force, &project, &mdb, &namespace,
                    )
                    .await
                };
                if scope_generation_unsettled(&result) {
                    result = await_scope_generated(
                        result,
                        ScopeFill {
                            base: &base,
                            refno: &slash,
                            project: &project,
                            mdb: &mdb,
                            namespace: &namespace,
                            cancel: &cancel,
                        },
                        &mut task_ctx,
                    )
                    .await;
                }
                outcomes.push((refno, result));
            }
            let _ = evt_tx.send(Evt::ModelsGenerated { epoch, outcomes });
        }
        Req::RebuildRooms {
            epoch,
            cancel,
            base,
            project,
            mdb,
            namespace,
        } => {
            // 「重新生成房间」：受理（202）之后把「还在建 / 逐库重算」等过去，每拍发
            // `Evt::ResidentWait` 画进度；「后台继续」置位了就不发收摊回执——那一帧
            // 已被宿主作废。409 updating = 启动首建或上一趟重建还在跑：不算失败，
            // 直接挂上同一趟的进度等它翻篇（再点一次这项就是重新观战）。
            let mut task_ctx = task_ctx;
            let accepted = crate::model_update_api::rebuild_rooms(
                &base, &project, &mdb, &namespace,
            )
            .await;
            let result = match accepted {
                Err(error) if !crate::model_update_api::resident_building(&error) => {
                    Some(Err(error))
                }
                _ => match wait_resident_ready(&base, epoch, &cancel, &evt_tx, &mut task_ctx)
                    .await
                {
                    ResidentWaitOutcome::Ready => Some(Ok(())),
                    ResidentWaitOutcome::Failed(error) => Some(Err(error)),
                    ResidentWaitOutcome::Cancelled => None,
                },
            };
            if let Some(result) = result {
                let _ = evt_tx.send(Evt::RoomsRebuilt { epoch, result });
            }
        }
        Req::CleanupModels {
            epoch,
            refnos,
            purge_meshes,
            base,
            project,
            mdb,
            namespace,
        } => {
            // 清理只有这一个入口。顺序做，理由同生成：一个目标可能就是整个 ZONE，并发只会让
            // 服务端的 per-dbnum 锁互相撞。线上一律斜杠形。
            let mut batch = if refnos.len() > 1 {
                Some(
                    crate::model_update_api::cleanup_batch(
                        &base,
                        &refnos,
                        purge_meshes,
                        (&project, &mdb, &namespace),
                    )
                    .await,
                )
            } else {
                None
            };
            let mut outcomes = Vec::with_capacity(refnos.len());
            for refno in refnos {
                let result = if let Some(items) = &mut batch {
                    items
                        .pop_front()
                        .ok_or_else(|| anyhow::anyhow!("缺少目标回执"))
                        .and_then(|result| result)
                } else {
                    crate::model_update_api::delete_model_subtree(
                        &base,
                        &refno.to_slash_string(),
                        purge_meshes,
                        &project,
                        &mdb,
                        &namespace,
                    )
                    .await
                };
                outcomes.push((refno, result));
            }
            let _ = evt_tx.send(Evt::ModelsCleaned { epoch, outcomes });
        }
        Req::CheckSearchIndex => {
            face.refresh_search_index(index, scope, false, evt_tx.clone(), ctx.clone())
                .await;
        }
        Req::RebuildSearchIndex => {
            face.refresh_search_index(index, scope, true, evt_tx.clone(), ctx.clone())
                .await;
        }
        Req::Ancestors(refno) => {
            let result = face.ancestors(refno).await;
            let _ = evt_tx.send(Evt::Ancestors(refno, result));
        }
        Req::VirtualHoleTargets { epoch, refnos } => {
            // 顺序查：一条孔洞的映射确认是轻查询，但一张表几百条时并发也没必要——
            // 数据线程本来就是串行消费，留着以后真要快了再开并发。
            let mut results = Vec::with_capacity(refnos.len());
            for refno in refnos {
                // 链首是自己才算存在；查不动按不存在算（fail-soft，见 Req 注释）。
                let exists = match face.ancestors(refno).await {
                    Ok(chain) => chain.first() == Some(&refno),
                    Err(_) => false,
                };
                results.push((refno, exists));
            }
            let _ = evt_tx.send(Evt::VirtualHoleTargets { epoch, results });
        }
        Req::ModelUpdatePreview {
            base,
            project,
            mdb,
            namespace,
        } => {
            let result = crate::model_update_api::preview(&base, &project, &mdb, &namespace).await;
            let _ = evt_tx.send(Evt::ModelUpdatePreview(result));
        }
        Req::ModelUpdateExecute {
            base,
            project,
            mdb,
            namespace,
            dbnums,
            from_wizard,
        } => {
            let result = crate::model_update_api::execute(
                &base,
                &project,
                &mdb,
                &namespace,
                dbnums.as_deref(),
            )
            .await;
            let _ = evt_tx.send(Evt::ModelUpdateExecute {
                from_wizard,
                result,
            });
        }
        Req::DbnumModelProbe {
            epoch,
            dbnum,
            base,
            project,
            mdb,
            namespace,
        } => {
            let result = crate::model_update_api::dbnum_model_roots(
                &base, &project, &mdb, &namespace, dbnum,
            )
            .await;
            let _ = evt_tx.send(Evt::DbnumModelProbe {
                epoch,
                dbnum,
                result,
            });
        }
        Req::ModelRebuild {
            base,
            project,
            mdb,
            namespace,
            dbnum,
        } => {
            let result =
                crate::model_update_api::model_rebuild(&base, &project, &mdb, &namespace, dbnum)
                    .await;
            let _ = evt_tx.send(Evt::ModelRebuild { dbnum, result });
        }
        Req::CleanupDbnumModel {
            epoch,
            base,
            project,
            mdb,
            namespace,
            dbnum,
            purge_meshes,
        } => {
            let result = crate::model_update_api::delete_dbnum_model(
                &base,
                &project,
                &mdb,
                &namespace,
                dbnum,
                purge_meshes,
            )
            .await;
            let _ = evt_tx.send(Evt::DbnumModelCleaned {
                epoch,
                dbnum,
                result,
            });
        }
        Req::QueuePoll {
            id,
            base,
            skip_pending,
            include_status,
        } => {
            let result = crate::model_update_api::poll_queue(&base, skip_pending, include_status).await;
            let _ = evt_tx.send(Evt::QueuePoll(id, result));
        }
        Req::OlderTasks { base, before } => {
            let result = crate::model_update_api::tasks_before(&base, &before).await;
            let _ = evt_tx.send(Evt::OlderTasks(result));
        }
        Req::IncrementWindows { base, check } => {
            let result = crate::model_update_api::increment_windows(&base, &check).await;
            let _ = evt_tx.send(Evt::IncrementWindows(check.id, result));
        }
        Req::IncrementView { base, query } => {
            let result = crate::model_update_api::increment_view(&base, &query).await;
            let _ = evt_tx.send(Evt::IncrementView(query.id, result));
        }
        Req::TaskChanges { base, task_id } => {
            let result = crate::model_update_api::task_changes(&base, &task_id).await;
            let _ = evt_tx.send(Evt::TaskChanges(task_id, result));
        }
        Req::QueueSetPaused { base, paused } => {
            let result = crate::model_update_api::set_queue_paused(&base, paused).await;
            let _ = evt_tx.send(Evt::QueueSetPaused(paused, result));
        }
        Req::RetryPendingUnit {
            base,
            project,
            mdb,
            namespace,
            root_refno,
        } => {
            let result = crate::model_update_api::retry_pending_unit(
                &base,
                &project,
                &mdb,
                &namespace,
                &root_refno,
            )
            .await;
            let _ = evt_tx.send(Evt::RetryPendingUnit(root_refno, result));
        }
        Req::LookupDataPublishDeletions { base, request } => {
            let result = crate::data_publish_api::lookup_deletions(&base, &request).await;
            let _ = evt_tx.send(Evt::DataPublishDeletions(result));
        }
        Req::RoomCodePublish { base, request } => {
            let result = crate::data_publish_api::submit_room_codes(&base, &request).await;
            let _ = evt_tx.send(Evt::RoomCodePublish(result));
        }
        Req::DataPublish { base, request } => {
            let result = crate::data_publish_api::submit(&base, &request).await;
            let _ = evt_tx.send(Evt::DataPublish(request, result));
        }
        Req::PreviewDataPublish {
            epoch,
            base,
            request,
        } => {
            let result = crate::data_publish_api::preview(&base, &request).await;
            let _ = evt_tx.send(Evt::DataPublishPreview(epoch, result));
        }
        Req::DataHandover(req) => {
            // 检查是一批批问的，问到一半的进度从这里回；被窗口作废的那一次不回包。
            let report = |evt| {
                let _ = evt_tx.send(Evt::DataHandover(evt));
                ctx.request_repaint();
            };
            if let Some(evt) = crate::data_handover::handle(req, report).await {
                let _ = evt_tx.send(Evt::DataHandover(evt));
            }
        }
        Req::WritePreview(epoch, targets) => {
            let _ = evt_tx.send(Evt::WritePreview(epoch, targets.check().await));
        }
        Req::Pair(epoch, base, action) => {
            let result = crate::site_access::pair(&base, action).await;
            let _ = evt_tx.send(Evt::Pair(epoch, result));
        }
        Req::FetchCurrentUser { base, epoch } => {
            let result = crate::data_publish_api::fetch_current_user(&base).await;
            let _ = evt_tx.send(Evt::CurrentUser(epoch, result));
        }
        Req::FetchServiceVersions {
            model_base,
            data_base,
        } => {
            let (backend_res, data_res) = futures::join!(
                crate::model_update_api::service_health(&model_base),
                crate::data_publish_api::fetch_meta(&data_base),
            );
            let _ = evt_tx.send(Evt::ServiceVersions {
                backend_health: backend_res.map_err(|err| crate::logs::error_chain(&err)),
                data_service: data_res.map_err(|err| crate::logs::error_chain(&err)),
            });
        }
        Req::CommandQuery {
            epoch,
            label,
            base,
            project,
            mdb,
            namespace,
            tool,
            arguments,
        } => {
            let result =
                crate::model_update_api::query(&base, &project, &mdb, &namespace, &tool, arguments)
                    .await;
            let _ = evt_tx.send(Evt::CommandQuery {
                epoch,
                label,
                result,
            });
        }
        Req::PipeDimensions { epoch, refno } => {
            // 服务地址与命令面同源：设置窗那一格「模型服务」，MBD 端点就在
            // 同一进程同一端口上（服务端 `web_service/mbd.rs`），不另起一格配置。
            let result =
                crate::mbd_api::pipe_dimensions(&crate::model_update_api::base_url(), refno).await;
            let _ = evt_tx.send(Evt::PipeDimensions {
                epoch,
                refno,
                result,
            });
        }
        // 房间树的两条路由与尺寸标注同一条纪律：直打模型服务，不进读面（树是服务端聚合的）。
        // 身份三格用这条连接的 `scope`：服务端按它校对自己是不是同一套项目 / MDB。
        Req::SpatialRooms { epoch } => {
            let identity = crate::spatial_api::Identity {
                project: scope.project.clone(),
                mdb: scope.mdb.clone(),
                namespace: scope.ns.clone(),
            };
            let base = crate::model_update_api::base_url();
            let publish = |result| evt_tx.send(Evt::SpatialRooms { epoch, result }).is_ok();
            if let Some(response) =
                crate::spatial_api::list_then_count(&base, &identity, publish).await
            {
                let _ = evt_tx.send(Evt::SpatialRoomCounts { epoch, response });
            }
        }
        Req::DeploymentRoom { room, dbnums } => {
            let identity = crate::spatial_api::Identity {
                project: scope.project.clone(),
                mdb: scope.mdb.clone(),
                namespace: scope.ns.clone(),
            };
            let result = crate::deployment_preview::members(
                &crate::model_update_api::base_url(),
                &identity,
                room,
                &dbnums,
            )
            .await;
            let _ = evt_tx.send(Evt::DeploymentRoom { room, result });
        }
        Req::Survey(request) => {
            let identity=crate::spatial_api::Identity{project:scope.project,mdb:scope.mdb,namespace:scope.ns};
            let reply=crate::measurement::run(&crate::model_update_api::base_url(),&identity,request,|msg|{
                let _=evt_tx.send(Evt::Survey(msg));
                ctx.request_repaint();
            }).await;
            let _=evt_tx.send(Evt::Survey(reply));
        }
        Req::SpatialAlong { epoch, job } => {
            let identity = crate::spatial_api::Identity { project:scope.project, mdb:scope.mdb, namespace:scope.ns };
            let result = crate::spatial_api::along(&crate::model_update_api::base_url(), &identity, job).await;
            let _ = evt_tx.send(Evt::SpatialAlong { epoch, result });
        }
        Req::SpatialMeasure { epoch, source, target } => {
            let identity = crate::spatial_api::Identity {
                project: scope.project,
                mdb: scope.mdb,
                namespace: scope.ns,
            };
            let result = crate::spatial_api::clearance(
                &crate::model_update_api::base_url(),
                &identity,
                source,
                target,
            ).await;
            let _ = evt_tx.send(Evt::SpatialMeasure { epoch, result });
        }
        Req::SpatialRange { serial, mut job } => {
            use plant_ui::room_range::Origin;
            // 选中项没有可用子树盒时保留编号，交给空间索引解析中心。
            if let Origin::Selected(r) = job.query.origin
                && let Ok(bounds) = face.subtree_bounds(r, &scope).await
            {
                job.query.origin = Origin::Point(std::array::from_fn(|i| {
                    (f64::from(bounds.min_mm[i]) + f64::from(bounds.max_mm[i])) * 0.5
                }));
            }
            let identity = crate::spatial_api::Identity {
                project: scope.project.clone(),
                mdb: scope.mdb.clone(),
                namespace: scope.ns.clone(),
            };
            let result = crate::spatial_api::search(
                &crate::model_update_api::base_url(),
                &identity,
                &job,
            )
            .await;
            let _ = evt_tx.send(Evt::SpatialRange { serial, result });
        }
        Req::SpatialRoomTree { epoch, room, only } => {
            let identity = crate::spatial_api::Identity {
                project: scope.project.clone(),
                mdb: scope.mdb.clone(),
                namespace: scope.ns.clone(),
            };
            let result = crate::spatial_api::room_tree(
                &crate::model_update_api::base_url(),
                &identity,
                room,
                only.as_ref(),
            )
            .await;
            let _ = evt_tx.send(Evt::SpatialRoomTree {
                epoch,
                room,
                only,
                result,
            });
        }
        // PBS 树的四条路由与房间树同一条纪律：直打模型服务，不进读面（树是服务端建的，ADR-0037）。
        Req::PbsRoots { epoch } => {
            let result = crate::pbs_api::roots(&crate::model_update_api::base_url()).await;
            let _ = evt_tx.send(Evt::PbsRoots { epoch, result });
        }
        Req::PbsChildren { epoch, parent } => {
            let result =
                crate::pbs_api::children(&crate::model_update_api::base_url(), &parent).await;
            let _ = evt_tx.send(Evt::PbsChildren {
                epoch,
                parent,
                result,
            });
        }
        Req::PbsAncestors { epoch, refno } => {
            let result =
                crate::pbs_api::ancestors(&crate::model_update_api::base_url(), refno).await;
            let _ = evt_tx.send(Evt::PbsAncestors {
                epoch,
                refno,
                result,
            });
        }
        Req::PbsRebuild { epoch } => {
            let result = crate::pbs_api::rebuild(&crate::model_update_api::base_url()).await;
            let _ = evt_tx.send(Evt::PbsRebuild { epoch, result });
        }
        Req::PbsRefnos { epoch, node } => {
            let result = crate::pbs_api::refnos(&crate::model_update_api::base_url(), &node).await;
            let _ = evt_tx.send(Evt::PbsRefnos {
                epoch,
                node,
                result,
            });
        }
        Req::Reconnect | Req::SwitchReadFace(_) | Req::GetWork { .. } => {
            unreachable!("全局手术在 worker 循环里独占处理")
        }
        Req::Models { .. } | Req::ModelScopes { .. } => {
            unreachable!("模型请求已路由到专用任务")
        }
    }
    ctx.request_repaint();
}

/// 宿主还在不在。两条 worker 每睡完一拍都要问一次，没了就收工。
///
/// Bevy 退出（原生关窗、浏览器刷新 / 关页 / 跳转时 winit 收到 `pagehide`）会走
/// `exiting()` → `World::clear_all()`，把 `bevy-wasm-tasks` 的 `UpdateTicks` 连同它手上
/// 唯一那份 watch `Sender` 一起 drop。此后 `sleep_updates` 不再挂起而是**立刻返回**——
/// 不问这一句，`loop` 就成了一个没有任何 await 真正让出的死循环。原生端它跑在 tokio
/// 线程上、进程随即退出，没人看见；浏览器里它与页面共用主线程，那个微任务永不结束，
/// `pagehide` 之后的卸载流程整个被堵死，刷新就是「页面无响应」（2026-09-18 实机：
/// 刷新 180 s 不回来，渲染进程一颗核 100%）。
fn host_alive(task_ctx: &bevy_wasm_tasks::TaskContext) -> bool {
    // `has_changed` 只在所有 Sender 都没了时回 `Err`——正是「宿主已退出」那一刻。
    task_ctx.tick_rx.has_changed().is_ok()
}

/// 「等房间参照模型装载 / 重建」的轮询节奏与总上限：120 拍 ≈ 2 秒（60 fps），
/// 上限 300 秒——`「重新生成房间」`一趟可能跑几分钟（建拓扑 + 预热网格 + 逐库重算边）。
const RESIDENT_POLL_UPDATES: usize = 120;
const RESIDENT_WAIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

/// 「补齐生成」的轮询节奏与总上限：与等房间同一拍（≈2 秒）；上限 30 分钟——SITE 级
/// 重算可能跑十几分钟，范围内每根在飞锁都会把那一轮照成「部分失败」，得等它走完。
/// 真到上限也兜得住：按 timeout 交回，宿主那一层照旧是「后台继续，人再点眼睛」。
const SCOPE_FILL_POLL_UPDATES: usize = 120;
const SCOPE_FILL_WAIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(1800);

/// 一发范围生成收没收口：504 超时（服务端后台继续）、忙线 409 之类、回执里还有可重试的失败根，
/// 都是「还没做完」——进 [`await_scope_generated`] 续跑补齐。只剩不可重试的失败根就是收口了：
/// 再重发也是同一个答案，只会白跑一轮必然失败的生成。
fn scope_generation_unsettled(
    result: &anyhow::Result<crate::model_update_api::GenerateReply>,
) -> bool {
    match result {
        Ok(reply) => reply.failed_roots.iter().any(|root| root.retryable),
        Err(error) => scope_generation_retryable(error),
    }
}

/// 「等一等重发有意义」的那几类失败：连不上 / 超时（服务端后台在跑）、409（根锁、库级
/// 任务、初始化门、参照模型在装载——撞着它的那一发等它翻篇就好）、503（库 / 直读源
/// 暂不可得；服务端带 `Retry-After` 的写后台不收、依赖库在入库 / 读不开）。其余（422 前置、
/// `container`、internal）按终局失败原样上抛。
fn scope_generation_retryable(error: &anyhow::Error) -> bool {
    let failure = crate::model_update_api::failure_of(error);
    failure.form() == plant_ui::model_update::FailForm::Timeout
        || matches!(
            failure.code.as_str(),
            "conflict"
                | "updating"
                | "initialization_not_ready"
                | "room_bootstrap_in_progress"
                | "db_unavailable"
                | "source_unavailable"
                | "overlay_rejected"
                | "dependency_db_initializing"
                | "dependency_db_unreadable"
        )
}

/// 补齐循环要的那一份身份与开关：同一个目标、同一个服务，一轮一轮重发。
struct ScopeFill<'a> {
    base: &'a str,
    refno: &'a str,
    project: &'a str,
    mdb: &'a str,
    namespace: &'a str,
    /// 宿主放弃等待（取回工作 / 换面）。
    cancel: &'a std::sync::atomic::AtomicBool,
}

/// 范围生成没收口之后的补齐循环：等一拍再以 `force = false` 重发同一范围——凭证当前的根
/// 直接命中不返工，只有缺口根（先删未重生 / 在飞锁没抢上 / 瞬时失败）真跑生成。服务端
/// 重启过也一样收：凭证缺口还在，补齐照常。`first` 是触发补齐的那一发回执，还没重发就被
/// 叫停时交回的就是它。
///
/// 三种收口：无失败根的完成回执；不可重试的真失败（原样上抛）；只剩终局失败根的回执
/// （点名交回——再重发也是同一个答案）。超时上限、宿主退出与宿主放弃等待三处兜底：手里
/// 有最近一份部分回执就交它（缺哪几根都在点名里），否则回最后那次错误。
async fn await_scope_generated(
    first: anyhow::Result<crate::model_update_api::GenerateReply>,
    fill: ScopeFill<'_>,
    task_ctx: &mut bevy_wasm_tasks::TaskContext,
) -> anyhow::Result<crate::model_update_api::GenerateReply> {
    use std::sync::atomic::Ordering;
    // 浏览器端（wasm）标准库的 `Instant::now()` 会直接 panic，计时走 `web_time`。
    let started = web_time::Instant::now();
    let (mut partial, mut last_error) = match first {
        Ok(reply) => (Some(reply), None),
        Err(error) => (None, Some(error)),
    };
    loop {
        if started.elapsed() >= SCOPE_FILL_WAIT_LIMIT || fill.cancel.load(Ordering::Relaxed) || {
            task_ctx.sleep_updates(SCOPE_FILL_POLL_UPDATES).await;
            !host_alive(task_ctx) || fill.cancel.load(Ordering::Relaxed)
        } {
            return match partial {
                Some(reply) => Ok(reply),
                None => Err(last_error.unwrap_or_else(|| {
                    anyhow::anyhow!(
                        "范围生成补齐等待超过 {} 秒，服务端后台仍在跑",
                        SCOPE_FILL_WAIT_LIMIT.as_secs()
                    )
                })),
            };
        }
        let result = crate::model_update_api::generate_model(
            fill.base,
            fill.refno,
            false,
            fill.project,
            fill.mdb,
            fill.namespace,
        )
        .await;
        match result {
            Ok(reply) if !reply.failed_roots.iter().any(|root| root.retryable) => {
                return Ok(reply);
            }
            Ok(reply) => partial = Some(reply),
            Err(error) if !scope_generation_retryable(&error) => return Err(error),
            Err(error) => last_error = Some(error),
        }
    }
}

/// [`wait_resident_ready`] 的三种结局。
enum ResidentWaitOutcome {
    /// 放行了——就绪 / 这一格不存在 / 健康拉不到（后两种按「没什么可等」收摊）。
    Ready,
    /// 「后台继续」：用户把进度屏摘了（重建那发服务端照跑到底，这里只是停止轮询）。
    Cancelled,
    /// 等不到：建死（`blocked`）或超上限。携带可直接当回执用的错误。
    Failed(anyhow::Error),
}

/// 把「房间参照模型还在建 / 逐库重算没跑完」这一段等过去：就绪一次往返即回；
/// `Building` 每拍一条 `Evt::ResidentWait` 给界面画进度；建死 / 超上限回 `Failed`。
///
/// 只为 `RebuildRooms` 服务：常驻模型的换代（startup 首建、`rooms/rebuild`）都把
/// `loading` 期与 `edge-recompute` 段算进 `Building`。`/health` 拉不到按放行处置——
/// 那不是「还在建」。
async fn wait_resident_ready(
    base: &str,
    epoch: u64,
    cancel: &std::sync::atomic::AtomicBool,
    evt_tx: &mpsc::Sender<Evt>,
    task_ctx: &mut bevy_wasm_tasks::TaskContext,
) -> ResidentWaitOutcome {
    use std::sync::atomic::Ordering;
    // 浏览器端（wasm）标准库的 `Instant::now()` 会直接 panic，计时走 `web_time`。
    let started = web_time::Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return ResidentWaitOutcome::Cancelled;
        }
        match crate::model_update_api::resident_status(base).await {
            Ok(crate::model_update_api::ResidentStatus::Ready) => {
                let _ = evt_tx.send(Evt::ResidentWait {
                    epoch,
                    status: crate::model_update_api::ResidentStatus::Ready,
                });
                return ResidentWaitOutcome::Ready;
            }
            Ok(crate::model_update_api::ResidentStatus::Blocked { reason }) => {
                return ResidentWaitOutcome::Failed(anyhow::anyhow!(
                    "服务端房间参照模型初始化失败（{}）；原因见服务端 /health.room_build.resident",
                    reason.unwrap_or_else(|| "未给出".into())
                ));
            }
            Ok(status @ crate::model_update_api::ResidentStatus::Building { .. }) => {
                let _ = evt_tx.send(Evt::ResidentWait { epoch, status });
            }
            Err(_) => return ResidentWaitOutcome::Ready,
        }
        if started.elapsed() >= RESIDENT_WAIT_LIMIT {
            return ResidentWaitOutcome::Failed(anyhow::anyhow!(
                "等房间参照模型初始化超过 {} 秒还没就绪",
                RESIDENT_WAIT_LIMIT.as_secs()
            ));
        }
        task_ctx.sleep_updates(RESIDENT_POLL_UPDATES).await;
        // 宿主没了（关窗 / 刷新页面）睡眠立刻返回——不问这一句就是死循环。
        if !host_alive(task_ctx) {
            return ResidentWaitOutcome::Cancelled;
        }
    }
}

/// 起数据线程：按供数模式造读面、抓工程标识与 SITE 根层，然后循环处理懒加载请求。
///
/// 交互通道与模型通道各持一份读面句柄，`spawn` 里一起造——两条通道必须永远是同一面，
/// 树是库、三维是服务就是按读面混源（ADR-0026）。
pub fn spawn(ctx: egui::Context, tasks: &bevy_wasm_tasks::Tasks<'_>, kind: ReadFaceKind) -> Bridge {
    let (req_tx, req_rx) = mpsc::channel();
    let (model_tx, model_rx) = mpsc::channel::<ModelLoad>();
    let (evt_tx, evt_rx) = mpsc::channel();
    let evt_tx_out = evt_tx.clone();
    let face = Arc::new(ReadFace::new(kind));
    let model_face = Arc::clone(&face);
    let scene_stop = SceneStop::default();
    let stop = scene_stop.clone();
    let model_evt_tx = evt_tx.clone();
    let model_ctx = ctx.clone();
    let model_worker = move |mut task_ctx: bevy_wasm_tasks::TaskContext| async move {
        let mut model_face = model_face;
        loop {
            while let Ok(load) = model_rx.try_recv() {
                match load {
                    ModelLoad::Switch(kind) => {
                        // 串行通道：走到这儿说明前面排着的装载都已做完，换了就是新面。
                        model_face = Arc::new(ReadFace::new(kind));
                    }
                    ModelLoad::Replace {
                        roots,
                        scope_targets,
                        split_sites,
                        debt_reload,
                        base,
                        project,
                        mdb,
                        namespace,
                    } => {
                        // sim 模式没有 SurrealDB 也没有网格文件：模型通道短路成
                        // 空结果，三维视口保持空场景，树与队列照常演。
                        let result = if crate::sim::enabled() {
                            Ok(crate::model_update_api::ModelRecords::default())
                        } else {
                            // 只重查，不先生成（ADR-0030 D3）：取回工作重装的是「上次显示过
                            // 的那片已生成产物」，SAVEWORK 之后三维不自己追新，追新只有右键
                            // 「重新生成模型」。服务供数以清场前点过眼睛的范围目标为祖先问
                            // `/model/records`（服务端按祖先回答，ADR-086）；老快照没有范围
                            // 记录就退到按快照里的模型 refno 逐个问。库供数仍只查快照根
                            // （两份都进 `ModelInstancesReq`，各取各的）。
                            let scope_roots = if scope_targets.is_empty() {
                                roots.clone()
                            } else {
                                scope_targets
                            };
                            let progress_tx = model_evt_tx.clone();
                            let progress_ctx = model_ctx.clone();
                            let result = model_face
                                .model_instances(
                                    &ModelInstancesReq {
                                        preview: None,
                                        roots: &roots,
                                        scope_roots: &scope_roots,
                                        split_sites: &split_sites,
                                        identity: ServiceIdentity {
                                            base: &base,
                                            project: &project,
                                            mdb: &mdb,
                                            namespace: &namespace,
                                        },
                                    },
                                    &mut move |done, total| {
                                        let _ =
                                            progress_tx.send(Evt::ReloadProgress { done, total });
                                        progress_ctx.request_repaint();
                                    },
                                )
                                .await;
                            let _ = model_evt_tx.send(Evt::ReloadProgress {
                                done: roots.len(),
                                total: roots.len(),
                            });
                            result
                        };
                        let _ = model_evt_tx.send(Evt::Models(debt_reload, result));
                        model_ctx.request_repaint();
                    }
                    ModelLoad::Scopes {
                        epoch,
                        targets,
                        split_sites,
                        base,
                        project,
                        mdb,
                        namespace,
                    } => {
                        // 普通房间一次交付完整包围盒。超大房间分窗，限制同时保留的范围结果。
                        if targets.len() > 1
                            && split_sites.is_empty()
                            && !crate::sim::enabled()
                            && let ReadFace::Service(service) = model_face.as_ref()
                        {
                            let identity = ServiceIdentity {
                                base: &base,
                                project: &project,
                                mdb: &mdb,
                                namespace: &namespace,
                            };
                            const WINDOW: usize = 1024;
                            for (index, chunk) in targets.chunks(WINDOW).enumerate() {
                                let mut progress = |done: usize, total: usize| {
                                    if done > 0
                                        && done < total
                                        && done.is_multiple_of(crate::model_update_api::MAX_MODEL_RECORDS_ROOTS)
                                    {
                                        let _ = model_evt_tx.send(Evt::ModelScopeProgress {
                                            epoch,
                                            target: chunk[0],
                                            done: index * WINDOW + done,
                                            total: targets.len(),
                                        });
                                        model_ctx.request_repaint();
                                    }
                                };
                                let Some(registration) = stop.register(epoch) else {
                                    break;
                                };
                                let Ok(results) = futures::future::Abortable::new(
                                    service.model_scopes(chunk, identity, &mut progress),
                                    registration,
                                )
                                .await
                                else {
                                    break;
                                };
                                let batch = chunk.iter().copied().zip(results).collect();
                                if model_evt_tx.send(Evt::ModelScopeBatch(epoch, batch)).is_err() {
                                    return;
                                }
                                model_ctx.request_repaint();
                            }
                            continue;
                        }
                        for target in targets {
                            // 顶层 SITE 拆成 ZONE 取（计划 T1）：只对宿主点名的那几个；其余目标
                            // 仍是一个祖先一发。
                            let split: &[RefU64] = if split_sites.contains(&target) {
                                std::slice::from_ref(&target)
                            } else {
                                &[]
                            };
                            if crate::sim::enabled() {
                                // 剧本里只有房间树那根 BRAN 有几条零文件就能画的直段（逐段眼睛的演示料），
                                // 其余目标照旧空结果。
                                let _ = model_evt_tx.send(Evt::ModelScope(
                                    epoch,
                                    target,
                                    Ok(crate::sim::model_scope_fixture(target)),
                                ));
                                model_ctx.request_repaint();
                                continue;
                            }
                            // 点下去的节点就是查询范围（ADR-0030 D1）：两面都以它为祖先查
                            // 已生成的实例——库供数 `anc CONTAINS`，服务供数 `/model/records`
                            // 按祖先回答（ADR-086）。不持锁、不写模型库；查空就是空。
                            let progress_tx = model_evt_tx.clone();
                            let progress_ctx = model_ctx.clone();
                            let Some(registration) = stop.register(epoch) else {
                                break;
                            };
                            let tx = model_evt_tx.clone();
                            let ctx = model_ctx.clone();
                            let publish = move |tile| {
                                let _ = tx.send(Evt::SceneTile(epoch, target, tile));
                                ctx.request_repaint();
                            };
                            let Ok(result) = futures::future::Abortable::new(
                                model_face.model_instances(
                                    &ModelInstancesReq {
                                        preview: Some(&publish),
                                        roots: &[target],
                                        scope_roots: &[target],
                                        split_sites: split,
                                        identity: ServiceIdentity {
                                            base: &base,
                                            project: &project,
                                            mdb: &mdb,
                                            namespace: &namespace,
                                        },
                                    },
                                    &mut move |done, total| {
                                        let _ = progress_tx.send(Evt::ModelScopeProgress {
                                            epoch,
                                            target,
                                            done,
                                            total,
                                        });
                                        progress_ctx.request_repaint();
                                    },
                                ),
                                registration,
                            )
                            .await
                            else {
                                break;
                            };
                            let _ = model_evt_tx.send(Evt::ModelScopeProgress {
                                epoch,
                                target,
                                done: 1,
                                total: 1,
                            });
                            let _ = model_evt_tx.send(Evt::ModelScope(epoch, target, result));
                            model_ctx.request_repaint();
                        }
                    }
                }
            }
            task_ctx.sleep_updates(1).await;
            if !host_alive(&task_ctx) {
                return;
            }
        }
    };
    let worker = move |mut task_ctx: bevy_wasm_tasks::TaskContext| async move {
        // 交互通道手上的那一面。只在下面 `Req::SwitchReadFace` 那一臂整体替换，别处不动。
        let mut face = face;
        // sim 模式：整个数据线程改由进程内引擎供数——假身份直接 Ready，
        // 后续请求全部路由到剧本状态机，WS 同形明细由 pump 推送。
        let offline = crate::history_archive::offline();
        let mut sim_engine = if offline { None } else { crate::sim::Engine::from_env() };
        let (mut scope, mut index) = if offline {
            (Scope::default(), SearchIndex::default())
        } else {
            let started = match sim_engine.as_ref() {
                Some(engine) => Ok(engine.ready_info()),
                None => ready(&face).await,
            };
            publish_connection(&face, started, &evt_tx, &ctx).await
        };

        // 在途的交互读。FuturesUnordered 让它们在同一个任务里**并发**推进：
        // 不需要按请求 spawn（wasm 上也没有 tokio::spawn 可用），一条慢查询
        // 也不再把整条桥堵成串行（模型加载在此之前就已单独分道）。
        let mut inflight: FuturesUnordered<InflightQuery> = FuturesUnordered::new();
        loop {
            while let Ok(req) = req_rx.try_recv() {
                if offline && !matches!(&req, Req::HistoryCatalog(..) | Req::History(..)) {
                    continue;
                }
                // 模型实例冷加载在大库上可达 88 秒，且 Replace / Scopes 之间有
                // 先后语义，PC 与 Web 都送到专用串行任务；交互读走下面的并发道，
                // 不与它同席。
                let req = match route_model_load(req, &model_tx) {
                    Ok(Some(req)) => req,
                    Ok(None) => continue,
                    Err(ModelLoad::Replace { debt_reload, .. }) => {
                        let _ = evt_tx.send(Evt::Models(
                            debt_reload,
                            Err(anyhow::anyhow!("模型查询任务已停止")),
                        ));
                        ctx.request_repaint();
                        continue;
                    }
                    Err(ModelLoad::Scopes { epoch, targets, .. }) => {
                        for target in targets {
                            let _ = evt_tx.send(Evt::ModelScope(
                                epoch,
                                target,
                                Err(anyhow::anyhow!("模型查询任务已停止")),
                            ));
                        }
                        ctx.request_repaint();
                        continue;
                    }
                    Err(ModelLoad::Switch(_)) => {
                        unreachable!("换面由 worker 自己转发到模型通道，不经 route_model_load")
                    }
                };
                if let Some(engine) = sim_engine.as_mut() {
                    crate::sim::handle(engine, req, &evt_tx);
                    ctx.request_repaint();
                    continue;
                }
                match req {
                    // 全局手术要独占：先让在途查询全部落地再动手，否则一条晚到
                    // 的读会把 invalidate_all 刚丢掉的缓存又填回旧数据（重连同理，
                    // 旧连接上的回包不该落在新会话后面）。
                    Req::Reconnect => {
                        while inflight.next().await.is_some() {}
                        // 缓存先丢，理由与 `get_work` 同一条：根层与库编号那两条查询
                        // 带 memoize，键里只有 MDB 与库类型，没有连接本身，重连也不
                        // 会把它们冲掉。留着它，重连就是从内存里读上一次的那份——
                        // 界面看着重连过了，这中间新增的 SITE 一个都不在。
                        plant_ui_data::invalidate_all().await;
                        face.invalidate().await;
                        let reconnected = ready(&face).await;
                        (scope, index) =
                            publish_connection(&face, reconnected, &evt_tx, &ctx).await;
                    }
                    // 热切（ADR-0026）：与重连同一副骨架，多两步——换掉手上的面、
                    // 叫模型通道同拍换。排干在途的理由同上：旧面上晚到的回包不该落在
                    // 新面后面，而且它们要的缓存刚被丢掉。
                    Req::SwitchReadFace(kind) => {
                        while inflight.next().await.is_some() {}
                        plant_ui_data::invalidate_all().await;
                        face.invalidate().await;
                        face = Arc::new(ReadFace::new(kind));
                        // 两条通道必须永远是同一面：树是库、三维是服务就是按读面混源。
                        // 模型通道停了就没有三维可言，那条路上的失败由后续装载自己报。
                        let _ = model_tx.send(ModelLoad::Switch(kind));
                        let switched = ready(&face).await;
                        (scope, index) = publish_connection(&face, switched, &evt_tx, &ctx).await;
                    }
                    Req::GetWork {
                        branches,
                        reload_models,
                    } => {
                        while inflight.next().await.is_some() {}
                        let result = get_work(&face, &branches, reload_models).await;
                        let _ = evt_tx.send(Evt::GetWork(result));
                        ctx.request_repaint();
                    }
                    // 其余都是互相独立的交互读 / HTTP 往返，进并发道。树的子层
                    // 查询从此不再排在属性 / 归属 / 队列轮询后面。
                    req => inflight.push(boxed_query(handle_read(
                        req,
                        Arc::clone(&face),
                        index.clone(),
                        scope.clone(),
                        evt_tx.clone(),
                        ctx.clone(),
                        task_ctx.clone(),
                    ))),
                }
            }
            if let Some(engine) = sim_engine.as_mut() {
                let events = engine.pump();
                if !events.is_empty() {
                    for evt in events {
                        let _ = evt_tx.send(evt);
                    }
                    ctx.request_repaint();
                }
            }
            if inflight.is_empty() {
                task_ctx.sleep_updates(1).await;
            } else {
                // 有在途查询：FuturesUnordered 把它们并发推进，同时每拍醒一次
                // 去收新请求——新点击不用等上一条查询做完才被看见。
                let tick = std::pin::pin!(task_ctx.sleep_updates(1));
                let _ = futures::future::select(inflight.select_next_some(), tick).await;
            }
            // 宿主没了就结束自己，在途查询随之丢掉——页面 / 进程本来就在退出。
            if !host_alive(&task_ctx) {
                return;
            }
        }
    };
    #[cfg(target_arch = "wasm32")]
    {
        tasks.spawn_wasm(model_worker);
        tasks.spawn_wasm(worker);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        tasks.spawn_tokio(model_worker);
        tasks.spawn_tokio(worker);
    }
    Bridge {
        scene_stop,
        req: req_tx,
        evt: evt_rx,
        evt_tx: evt_tx_out,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ModelLoad, Req, mirror_gate_clear, mirror_gate_recent_failure,
        mirror_gate_record_failure, panel_records, require_direct_mirror_endpoint, route_model_load,
    };
    use plant_ui::RefU64;
    use std::sync::mpsc;

    /// 房间体只留在册面板的记录：房间 FRMW 底下别的几何（与不在册的面板）不进房间体。
    #[test]
    fn a_room_volume_keeps_only_registered_panels() {
        let page: serde_json::Value = serde_json::from_str(include_str!(
            "fixtures/pipe26229-deleted-records.json"
        ))
        .unwrap();
        let records: Vec<plant_ui::ModelRecord> =
            serde_json::from_value(page["items"].clone()).unwrap();
        let first = records[0].refno.refno();
        let expected = records
            .iter()
            .filter(|record| record.refno.refno() == first)
            .count();
        assert!(expected > 0 && expected < records.len(), "夹具里要有别的元素");

        let kept = panel_records(records, &[first]);
        assert_eq!(kept.len(), expected);
        assert!(kept.iter().all(|record| record.refno.refno() == first));
        assert!(panel_records(Vec::new(), &[first]).is_empty());
    }

    /// 房间体的读面：只经 `face.model_instances(`，与眼睛同一条路；房间体这一臂不绕开读面。
    #[test]
    fn the_room_volume_reads_through_the_read_face() {
        let helper = body()
            .split_once("async fn room_volume_records(")
            .expect("房间体取材")
            .1
            .split_once("fn panel_records(")
            .expect("取材之后是过滤")
            .0;
        assert!(helper.contains(".model_instances("), "{helper}");
        assert!(!helper.contains("ensure_model("), "{helper}");
        assert!(!helper.contains("generate_model("), "{helper}");
        assert!(helper.contains("scope_roots: &[room]"), "{helper}");
        assert!(!helper.contains("plant_ui_data::"), "{helper}");
    }

    /// 本文件的非测试部分。源码钉都只看这一半，免得禁单里的字面值被测试自己撞上。
    fn body() -> &'static str {
        let source = include_str!("data.rs");
        source
            .split_once("#[cfg(test)]")
            .map(|(body, _)| body)
            .unwrap_or(source)
    }

    /// 非 ready 的拒绝必须自己说清「连的是哪、最后错在哪」：日志里只有「当前状态 degraded」
    /// 等于让人再去翻一遍 /health，而现场最常见的成因（库没起、端口换了）恰好就记在这两格。
    #[test]
    fn a_degraded_mirror_says_which_endpoint_failed_and_why() {
        let mut health = plant_ui::task_queue::Health::default();
        health.mirror.status = "degraded".into();
        health.mirror.endpoint = Some("localhost:8009".into());
        health.mirror.last_error = Some("/health 探活 transport failed: 超过 2 秒未响应".into());
        let error = require_direct_mirror_endpoint(&health, "房间")
            .unwrap_err()
            .to_string();
        assert!(error.contains("degraded"), "{error}");
        assert!(error.contains("localhost:8009"), "{error}");
        assert!(error.contains("超过 2 秒未响应"), "{error}");
    }

    /// 两格都空（老服务或字段被裁掉）时不能吐出「端点 ，最后错误：」这种断句。
    #[test]
    fn a_degraded_mirror_without_details_stays_a_single_clause() {
        let mut health = plant_ui::task_queue::Health::default();
        health.mirror.status = "degraded".into();
        health.mirror.endpoint = Some("   ".into());
        health.mirror.last_error = None;
        let error = require_direct_mirror_endpoint(&health, "房间")
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            "镜像不可用：房间 依赖 SurrealDB（当前状态 degraded）"
        );
    }

    /// 门卫短路：记一次失败之后，冷却期内不再问第二遍；清账之后照旧真问。
    /// （全局 static，所以这一段必须自己收尾，别把状态漏给后面的用例。）
    #[test]
    fn the_mirror_gate_short_circuits_for_the_cooldown_window() {
        mirror_gate_clear();
        assert!(mirror_gate_recent_failure().is_none());
        mirror_gate_record_failure("镜像不可用：房间 依赖 SurrealDB（当前状态 degraded）");
        let cached = mirror_gate_recent_failure().expect("冷却期内应命中");
        assert!(cached.contains("degraded"), "{cached}");
        mirror_gate_clear();
        assert!(mirror_gate_recent_failure().is_none());
    }

    #[test]
    fn only_embedded_transport_absence_is_a_capability_state() {
        let mut health = plant_ui::task_queue::Health::default();
        health.mirror.status = "ready".into();
        health.mirror.endpoint = Some("embedded:mem".into());
        let error = require_direct_mirror_endpoint(&health, "房间").unwrap_err();
        assert!(
            error
                .downcast_ref::<super::MirrorFeatureUnavailable>()
                .is_some()
        );
        health.mirror.endpoint = Some("ws://127.0.0.1:8000".into());
        health.mirror.status = "failed".into();
        let error = require_direct_mirror_endpoint(&health, "房间").unwrap_err();
        assert!(
            error
                .downcast_ref::<super::MirrorFeatureUnavailable>()
                .is_none()
        );
        health.mirror.status = "ready".into();
        assert!(require_direct_mirror_endpoint(&health, "房间").is_ok());
    }

    #[test]
    fn embedded_mirror_never_falls_through_to_a_configured_tcp_store() {
        let mut health = plant_ui::task_queue::Health::default();
        health.mirror.status = "ready".into();
        health.mirror.endpoint = Some("embedded:mem".into());
        let error = require_direct_mirror_endpoint(&health, "房间")
            .unwrap_err()
            .to_string();
        assert!(error.contains("store_mode=mem"), "{error}");
        assert!(error.contains("无数据库端口"), "{error}");
        // 建议的出路必须是现行的两档之一，不能把人引向已退役的 spawned-* 写法。
        assert!(error.contains("rocksdb"), "{error}");
        assert!(!error.contains("spawned"), "{error}");
    }

    /// 属性面板只经读面：不直接打 HTTP 读接口，也不回退到库（ADR-0026）。
    #[test]
    fn property_requests_go_through_the_read_face() {
        let branch = body()
            .split_once("Req::Props(refno, sequence) =>")
            .expect("property request branch")
            .1
            .split_once("Req::ElementRooms")
            .expect("next request branch")
            .0;
        assert!(branch.contains("face.props("));
        assert!(!branch.contains("model_update_api::element_attributes"));
        assert!(!body().contains("plant_ui_data::element_props"));
    }

    /// 房间归属只经读面（ADR-0035）：这一臂不自己过镜像门、不自己问接口。镜像门放在这里，
    /// 服务供数会因为库不通而答不了一个不靠库的问题。
    #[test]
    fn element_rooms_go_through_the_read_face_only() {
        let branch = body()
            .split_once("Req::ElementRooms { refno, noun, seq } =>")
            .expect("房间归属那一臂")
            .1
            .split_once("Req::PanelRoom(")
            .expect("下一臂")
            .0;
        assert!(
            branch.contains("face.element_rooms(refno, noun.as_deref(), &scope)"),
            "{branch}"
        );
        assert!(!branch.contains("require_mirror_feature"), "{branch}");
        assert!(!branch.contains("model_update_api"), "{branch}");
        assert!(!branch.contains("plant_ui_data::"), "{branch}");
        assert!(branch.contains("seq,"), "序号要原样带回：{branch}");
    }

    /// 「查看所属房间」的结论按结构分（FR-103）。每一格都是一条踩过的坑：老后端没有路由曾被
    /// 画成「无房间归属」，没算完的空表也曾被画成「无房间归属」，解不出的行曾被悄悄丢掉。
    #[test]
    fn element_room_replies_are_classified_by_structure() {
        use std::str::FromStr;

        use super::{
            ELEMENT_ROOMS_CALIBER, ROOMS_NEED_UPGRADE, RoomsOutcome, classify_element_rooms,
        };
        use crate::model_update_api::{ElementRoomMembership, ElementRoomsReply, ROUTE_MISSING};
        use plant_ui::model_update::Failure;

        fn row() -> ElementRoomMembership {
            ElementRoomMembership {
                assignment_status:None,holder:None,
                room: Some("24381_1001".into()),
                room_num: Some("R512".into()),
                room_code: Some("1RX-R512".into()),
                panel: Some("24381_2002".into()),
                inside_count: Some(8),
                center_dist: Some(120.0),
                via_member: false,
            }
        }
        fn answer(edit: impl FnOnce(&mut ElementRoomsReply)) -> RoomsOutcome {
            let mut reply = ElementRoomsReply {
                refno: "24381_100677".into(),
                caliber: Some(ELEMENT_ROOMS_CALIBER.into()),
                source: Some("durable".into()),
                status: Some("ready".into()),
                settled: Some(true),
                memberships: vec![row()],
                ..Default::default()
            };
            edit(&mut reply);
            classify_element_rooms(Ok(reply))
        }
        let refused =
            |code: &str, message: &str| classify_element_rooms(Err(Failure::new(code, message)));
        let relation = |row: ElementRoomMembership| plant_ui_data::room::RoomRelation {
            room: row.room.map(|room| RefU64::from_str(&room).unwrap()),
            room_num: row.room_num.unwrap(),
            room_code: row.room_code,
            panel: Some(RefU64::from_str(&row.panel.unwrap()).unwrap()), holder:None, assignment_status:None,
            inside_count: row.inside_count,
            center_dist: row.center_dist,
            via_member: row.via_member,
        };

        let cases = [
            (
                "没有路由：老后端，给升级出路",
                refused(ROUTE_MISSING, "HTTP 404: "),
                RoomsOutcome::Unavailable(ROOMS_NEED_UPGRADE.into()),
            ),
            (
                "没有口径：草稿构建，它的列表会漏房间，不画",
                answer(|reply| reply.caliber = None),
                RoomsOutcome::Unavailable(format!(
                    "{ROOMS_NEED_UPGRADE}。这一版的答复不带口径、会漏房间，列表不画"
                )),
            ),
            (
                "只到直接成员的旧口径：选 PIPE 一间房都拿不到，不画",
                answer(|reply| reply.caliber = Some("self_and_direct_members".into())),
                RoomsOutcome::Unavailable(format!(
                    "{ROOMS_NEED_UPGRADE}。这一版只算到直接成员，选管道时会漏房间，列表不画"
                )),
            ),
            (
                "不认识的口径：不知道它算了哪些，不画",
                answer(|reply| reply.caliber = Some("self_only".into())),
                RoomsOutcome::Unavailable(
                    "服务端答复的口径「self_only」本界面不认识，列表不画；请把界面与 gen-model 升到同一版本"
                        .into(),
                ),
            ),
            (
                "层级容器：服务端拒答的原话，不是故障",
                refused(
                    "container",
                    "SITE 是层级容器，范围太大，不答房间归属：请按房间查看，或选它下面的管道 / 设备",
                ),
                RoomsOutcome::Unavailable(
                    "SITE 是层级容器，范围太大，不答房间归属：请按房间查看，或选它下面的管道 / 设备".into(),
                ),
            ),
            (
                "房间体制没就绪：带服务端的原因",
                answer(|reply| {
                    reply.status = Some("building".into());
                    reply.reason = Some("房间模型正在重建".into());
                }),
                RoomsOutcome::Unavailable("房间体制未就绪（building）：房间模型正在重建".into()),
            ),
            (
                "没有状态也算没就绪",
                answer(|reply| reply.status = None),
                RoomsOutcome::Unavailable("房间体制未就绪（未知）".into()),
            ),
            (
                "还没算完：空表不是「无房间归属」",
                answer(|reply| {
                    reply.settled = Some(false);
                    reply.settled_reason = Some("库 7997 欠一次房间重算".into());
                    reply.memberships.clear();
                }),
                RoomsOutcome::Pending {
                    reason: "房间归属还没算完：库 7997 欠一次房间重算".into(),
                    partial: Vec::new(),
                },
            ),
            (
                "还没算完但已有行（PIPE 下一条 BRAN 先生成了）：行一并带出，仍不是结论",
                answer(|reply| {
                    reply.settled = Some(false);
                    reply.settled_reason = Some("生成根 24381_100700 还没按最新数据生成".into());
                    reply.memberships.push(ElementRoomMembership {
                        room: Some("24381_1003".into()),
                        room_num: Some("R513".into()),
                        inside_count: Some(3),
                        via_member: true,
                        ..row()
                    });
                }),
                RoomsOutcome::Pending {
                    reason: "房间归属还没算完：生成根 24381_100700 还没按最新数据生成".into(),
                    partial: vec![
                        relation(row()),
                        relation(ElementRoomMembership {
                            room: Some("24381_1003".into()),
                            room_num: Some("R513".into()),
                            inside_count: Some(3),
                            via_member: true,
                            ..row()
                        }),
                    ],
                },
            ),
            (
                "判断不了：与「还没算完」分开说，已有的行同样带出",
                answer(|reply| {
                    reply.settled = None;
                    reply.settled_reason = Some("这个构件还没有算过房间".into());
                }),
                RoomsOutcome::Pending {
                    reason: "房间归属暂时判断不了：这个构件还没有算过房间".into(),
                    partial: vec![relation(row())],
                },
            ),
            (
                "带包封的 not_found：服务端还没有这个构件，message 里的 405 不算没有路由",
                refused("not_found", "元素 24381/405 不存在"),
                RoomsOutcome::Unavailable("服务端还没有这个构件（可能尚未同步）".into()),
            ),
            (
                "其它失败：原文交出，message 里的 HTTP 405 也不算没有路由",
                refused("internal", "HTTP 405: upstream"),
                RoomsOutcome::Failed("internal：HTTP 405: upstream".into()),
            ),
            (
                "成功：字段照搬，强度缺席就是缺席",
                answer(|reply| {
                    reply.memberships[0].inside_count = None;
                    reply.memberships[0].center_dist = None;
                }),
                RoomsOutcome::Ready(vec![relation(ElementRoomMembership {
                    inside_count: None,
                    center_dist: None,
                    ..row()
                })]),
            ),
            (
                "成功的空表才是「无房间归属」",
                answer(|reply| reply.memberships.clear()),
                RoomsOutcome::Ready(Vec::new()),
            ),
            (
                "degraded 照样给答案",
                answer(|reply| reply.status = Some("degraded".into())),
                RoomsOutcome::Ready(vec![relation(row())]),
            ),
            (
                "面板不在册：房间为空，行照样画",
                answer(|reply| reply.memberships[0].room = None),
                RoomsOutcome::Ready(vec![relation(ElementRoomMembership {
                    room: None,
                    ..row()
                })]),
            ),
        ];
        for (name, got, expected) in cases {
            assert_eq!(got, expected, "{name}");
        }

        // 有一行解不出：整次判失败并点名那一行，不丢行再画。
        let bad_panel = answer(|reply| {
            reply.memberships.push(ElementRoomMembership {
                panel: Some("garbage".into()),
                ..row()
            })
        });
        assert!(
            matches!(&bad_panel, RoomsOutcome::Failed(text)
                if text.contains("memberships[1]") && text.contains("panel `garbage`")),
            "{bad_panel:?}"
        );
        // 还没算完时也一样：带出来的行是要画的，坏行不能悄悄丢。
        let bad_pending = answer(|reply| {
            reply.settled = Some(false);
            reply.memberships[0].panel = Some("garbage".into());
        });
        assert!(
            matches!(&bad_pending, RoomsOutcome::Failed(text)
                if text.contains("memberships[0]") && text.contains("panel `garbage`")),
            "{bad_pending:?}"
        );
        let no_room_num = answer(|reply| reply.memberships[0].room_num = None);
        assert!(
            matches!(&no_room_num, RoomsOutcome::Failed(text)
                if text.contains("memberships[0]") && text.contains("缺 room_num")),
            "{no_room_num:?}"
        );
        let no_panel = answer(|reply| reply.memberships[0].panel = None);
        assert!(
            matches!(&no_panel, RoomsOutcome::Failed(text) if text.contains("缺 panel")),
            "{no_panel:?}"
        );
    }

    /// 读面（树 / 属性 / 搜索 / 三维实例 / 工程标识 / 构件的房间归属）在这个文件里只有一条路：
    /// `ReadFace`。直接打 HTTP 读接口或直接查库都是绕过供数模式——树是服务、三维是库就是从这儿漏的。
    /// 命令面（生成 / 更新 / 队列）与房间其余功能的镜像门（`service_health`）不在禁单里。
    #[test]
    fn data_rs_reads_only_through_read_face() {
        let body = body();
        for forbidden in [
            "model_update_api::element_rooms(",
            "plant_ui_data::room::element_rooms(",
            "model_update_api::tree_roots(",
            "model_update_api::tree_children(",
            "model_update_api::tree_ancestors(",
            "model_update_api::tree_children_resolved(",
            "model_update_api::tree_group_roots(",
            "model_update_api::search_names(",
            "model_update_api::element_attributes(",
            "model_update_api::model_records(",
            "model_update_api::dbnum_report(",
            "plant_ui_data::site_nodes(",
            "plant_ui_data::child_nodes(",
            "plant_ui_data::ancestor_refnos(",
            "plant_ui_data::element_props(",
            "plant_ui_data::resolve_name(",
            "plant_ui_data::search_names_by_prefix(",
            "plant_ui_data::model_instances",
            "plant_ui_data::generated_scope(",
            "plant_ui_data::nouns_of(",
            "plant_ui_data::project_identity(",
        ] {
            assert!(
                !body.contains(forbidden),
                "data.rs 绕过了 ReadFace：{forbidden}"
            );
        }
        // 读面确实在用，不是把调用整个删了。
        for expected in [
            "face.identity()",
            "face.sites()",
            "face.group_roots()",
            "face.children_resolved(",
            "face.ancestors(",
            "face.props(",
            "face.element_rooms(",
            "face.resolve_name(",
            "face.search(",
            "face.refresh_search_index(",
            ".model_instances(",
        ] {
            assert!(body.contains(expected), "data.rs 少了读面调用：{expected}");
        }
    }

    /// 尺寸标注不进读面（计划边界：MBD 永远走模型服务，与命令面同口径）：求解器要的
    /// 成员结点视图只有服务端会拼，库供数下也没有第二条路。这一臂直接打 `mbd_api`，
    /// 地址与命令面同源；哪天有人把它「顺手」搬进 `ReadFace`，这里先红。
    #[test]
    fn pipe_dimensions_go_straight_to_the_model_service() {
        let arm = body()
            .split_once("Req::PipeDimensions { epoch, refno } =>")
            .expect("尺寸标注那一臂")
            .1
            .split_once("Req::SpatialRooms { epoch } =>")
            .expect("下一臂")
            .0;
        assert!(arm.contains("crate::mbd_api::pipe_dimensions("));
        assert!(arm.contains("crate::model_update_api::base_url()"));
        assert!(!arm.contains("face."), "尺寸标注不该经读面：{arm}");
        assert!(arm.contains("Evt::PipeDimensions"));
    }

    /// 库供数的启动序列不等模型服务（D12 / 计划 §5.5 T4）。
    ///
    /// `ready()` 只并发跑当前读面的工程标识与 SITE 根层：库供数下这两条都直连库，
    /// gen-model 不在场照样连得上、树照常展开。`/health` 与 `/dbnums` 只喂队列面板，
    /// 它们失败只让那块面板说「模型服务离线」，不该把启动整个判死——把任何一条搬进
    /// 这个函数，库供数就又被模型服务绑住了。
    #[test]
    fn a_missing_model_service_in_store_mode_does_not_block_ready() {
        let ready = body()
            .split_once("async fn ready(face: &ReadFace)")
            .expect("启动序列")
            .1
            // 顶格的右花括号 = 函数收尾。不写 `\n}\n`：CRLF 检出时那个形状对不上。
            .split_once("\n}")
            .expect("函数体")
            .0;
        assert!(ready.contains("face.identity()"));
        assert!(ready.contains("face.sites()"));
        for forbidden in ["health", "dbnum", "mirror"] {
            assert!(
                !ready.contains(forbidden),
                "启动序列被模型服务绑住了：{forbidden}"
            );
        }
    }

    /// worker 循环里处理 `Req::SwitchReadFace` 的那一臂。
    fn switch_arm() -> &'static str {
        body()
            .split_once("Req::SwitchReadFace(kind) => {")
            .expect("热切那一臂")
            .1
            .split_once("Req::GetWork {")
            .expect("下一臂")
            .0
    }

    /// 热切与重连同席：先排干在途、丢掉旧面的缓存，然后才换面——否则旧面上晚到的
    /// 回包会落在新面后面，而且刚丢掉的缓存会被它填回旧数据。
    #[test]
    fn a_switch_drains_inflight_before_swapping() {
        let arm = switch_arm();
        let drain = arm
            .find("while inflight.next().await.is_some() {}")
            .expect("排干在途");
        let invalidate = arm.find("face.invalidate().await").expect("丢旧面缓存");
        let swap = arm
            .find("face = Arc::new(ReadFace::new(kind))")
            .expect("换面");
        let ready = arm.find("ready(&face).await").expect("新面重跑启动序列");
        assert!(drain < invalidate && invalidate < swap && swap < ready);
    }

    /// 两条通道同拍换面（ADR-0026）：交互通道换了自己那份，还要叫模型通道换它那份，
    /// 而模型通道那头确实接了——漏一条就是「树是库、三维是服务」。
    #[test]
    fn a_switch_swaps_both_lanes() {
        assert!(switch_arm().contains("model_tx.send(ModelLoad::Switch(kind))"));
        let lane = body()
            .split_once("ModelLoad::Switch(kind) => {")
            .expect("模型通道的换面臂")
            .1
            .split_once("ModelLoad::Replace {")
            .expect("下一臂")
            .0;
        assert!(lane.contains("model_face = Arc::new(ReadFace::new(kind))"));
    }

    /// 面只在三处造：`spawn` 造第一份，热切时两条通道各换一份。数据线程别处——尤其
    /// `handle_read`——不许根据错误自行换面（计划默认清单 ⑤）。
    #[test]
    fn a_face_is_only_chosen_at_spawn_or_switch() {
        let body = body();
        assert_eq!(body.matches("ReadFace::new(").count(), 3);
        let handle_read = body
            .split_once("async fn handle_read(")
            .expect("handle_read")
            .1
            .split_once("pub fn spawn(")
            .expect("spawn")
            .0;
        assert!(!handle_read.contains("ReadFace::new("));
    }

    /// 两条 worker 每睡完一拍都得问一句宿主还在不在（`host_alive`），没了就 `return`。
    /// Bevy 退出时 `World::clear_all()` 把 `UpdateTicks` 连同 watch Sender 一起 drop，
    /// `sleep_updates` 从此立刻返回；少一处检查，浏览器里刷新就是一个永不结束的微任务
    /// ——页面无响应（2026-09-18 实机复现）。
    #[test]
    fn every_worker_sleep_is_followed_by_a_host_check() {
        let spawn = body().split_once("pub fn spawn(").expect("spawn").1;
        let (model_lane, worker_lane) = spawn
            .split_once("let worker = move |")
            .expect("交互通道 worker");
        for (lane, name) in [(model_lane, "模型通道"), (worker_lane, "交互通道")] {
            let sleep = lane
                .rfind("task_ctx.sleep_updates(1)")
                .unwrap_or_else(|| panic!("{name}要睡拍"));
            let check = lane
                .rfind("if !host_alive(&task_ctx)")
                .unwrap_or_else(|| panic!("{name}睡完要问宿主"));
            assert!(sleep < check, "{name}：宿主检查要紧跟在睡拍之后");
            let tail = &lane[check..];
            assert!(
                tail.split_once('}')
                    .is_some_and(|(block, _)| block.contains("return;")),
                "{name}：宿主没了就 return，不许接着 loop"
            );
        }
        assert!(
            body().contains("task_ctx.tick_rx.has_changed().is_ok()"),
            "宿主判据只认 watch 通道是否关闭"
        );
    }

    /// 模型通道里取回工作重装那一臂的正文（`ModelLoad::Replace` 的处理，不是枚举定义也不是路由）。
    fn replace_lane() -> &'static str {
        body()
            .split_once("ModelLoad::Switch(kind) => {")
            .expect("模型通道的换面臂")
            .1
            .split_once("ModelLoad::Replace {")
            .expect("Replace 臂")
            .1
            .split_once("let _ = model_evt_tx.send(Evt::Models(debt_reload, result));")
            .expect("Replace 臂收尾")
            .0
    }

    /// 模型通道里眼睛那一臂的正文（`ModelLoad::Scopes` 的处理，不是枚举定义也不是路由）：
    /// 从 `Replace` 臂收尾那一行到模型通道循环的睡眠之间。
    fn scopes_lane() -> &'static str {
        body()
            .split_once("let _ = model_evt_tx.send(Evt::Models(debt_reload, result));")
            .expect("Replace 臂收尾")
            .1
            .split_once("task_ctx.sleep_updates(1).await;")
            .expect("模型通道循环收尾")
            .0
    }

    /// 显示 = 按祖先查已生成的产物，所有显示入口都不调生成接口（ADR-0030 D1，实施约束 1）。
    /// 眼睛那一臂只有一处实例查询、以点下去的目标为祖先，`generate_model` / `ensure_model`
    /// 一个字都不许出现——查空就是空，要生成走右键。交互通道里也没有「为聚焦先生成」
    /// 那一臂（`FocusTreeScope` 同样只查包围盒）。
    #[test]
    fn display_never_generates() {
        let lane = scopes_lane();
        for forbidden in ["generate_model(", "ensure_model(", "/api/v1/model/"] {
            assert!(!lane.contains(forbidden), "眼睛这一臂在生成：{forbidden}");
        }
        assert_eq!(
            lane.matches(".model_instances(").count(),
            1,
            "实例查询在这一臂只该有一处"
        );
        assert!(
            lane.contains("roots: &[target],") && lane.contains("scope_roots: &[target],"),
            "两面都以点下去的目标为祖先查：{lane}"
        );
        assert!(
            !body().contains("EnsureForFocus"),
            "聚焦不许为显示先生成一次"
        );
        let bounds = body()
            .split_once("Req::SubtreeBounds { epoch, target } =>")
            .expect("聚焦查包围盒那一臂")
            .1
            .split_once("Req::Children(refno) =>")
            .expect("下一臂")
            .0;
        assert!(bounds.contains("face.subtree_bounds("));
        for forbidden in ["generate_model(", "ensure_model("] {
            assert!(!bounds.contains(forbidden), "聚焦在生成：{forbidden}");
        }
    }

    /// 分组（GPWL / GPSET）走同一条显示路径（分组计划 D4-a）：records 直接传点下去的分组，
    /// 成员由服务端按 GPITEM 展开。眼睛这一臂不认类型、不先取解析成员再逐个查——那是
    /// D4-b，要改 ADR-0030 D1。
    #[test]
    fn a_group_target_rides_the_same_ancestor_query() {
        let lane = scopes_lane();
        for forbidden in ["GPSET", "GPWL", "children_resolved(", "expanded_from_group"] {
            assert!(!lane.contains(forbidden), "眼睛这一臂在客户端展开分组：{forbidden}");
        }
        assert!(
            lane.contains("scope_roots: &[target],"),
            "分组也以点下去的目标为祖先查：{lane}"
        );
    }

    /// 取回工作重装只重查、不先生成（ADR-0030 D3，实施约束 4）：服务供数以快照里的范围目标
    /// 为祖先问 records（一个 ZONE 一次往返），老快照没有范围记录就退到按模型 refno 问；
    /// 库供数照旧只查 `roots`。
    #[test]
    fn get_work_reloads_without_generating() {
        let lane = replace_lane();
        for forbidden in [
            "generate_model(",
            "ensure_model(",
            "/api/v1/model/",
            "Evt::ReloadEnsured",
        ] {
            assert!(!lane.contains(forbidden), "重装在生成：{forbidden}");
        }
        assert_eq!(lane.matches(".model_instances(").count(), 1);
        assert!(lane.contains("let scope_roots = if scope_targets.is_empty() {"));
        assert!(lane.contains("roots: &roots,") && lane.contains("scope_roots: &scope_roots,"));
    }

    fn reload(roots: Vec<RefU64>, scope_targets: Vec<RefU64>, debt_reload: bool) -> Req {
        Req::Models {
            roots,
            scope_targets,
            split_sites: Vec::new(),
            debt_reload,
            base: "http://127.0.0.1:8022".into(),
            project: "SAM".into(),
            mdb: "/MDB".into(),
            namespace: "plant".into(),
        }
    }

    #[test]
    fn model_load_uses_dedicated_lane() {
        let (model_tx, model_rx) = mpsc::channel();
        assert!(matches!(
            route_model_load(
                reload(vec![RefU64::default()], Vec::new(), false),
                &model_tx
            ),
            Ok(None)
        ));
        assert!(matches!(
            model_rx.try_recv(),
            Ok(ModelLoad::Replace { roots, scope_targets, debt_reload: false, .. })
                if roots == vec![RefU64::default()] && scope_targets.is_empty()
        ));
        let target = RefU64::from(42);
        assert!(matches!(
            route_model_load(
                Req::ModelScopes {
                    epoch: 7,
                    targets: vec![target],
                    split_sites: vec![target],
                    base: "http://127.0.0.1:8022".into(),
                    project: "SAM".into(),
                    mdb: "/MDB".into(),
                    namespace: "plant".into(),
                },
                &model_tx
            ),
            Ok(None)
        ));
        assert!(matches!(
            model_rx.try_recv(),
            Ok(ModelLoad::Scopes { epoch: 7, targets, split_sites, base, project, mdb, namespace })
                if targets == vec![target]
                    && split_sites == vec![target]
                    && base == "http://127.0.0.1:8022"
                    && project == "SAM"
                    && mdb == "/MDB"
                    && namespace == "plant"
        ));
        assert!(matches!(
            route_model_load(Req::Props(RefU64::default(), 1), &model_tx),
            Ok(Some(Req::Props(..)))
        ));
        assert!(matches!(
            route_model_load(Req::Children(RefU64::default()), &model_tx),
            Ok(Some(Req::Children(_)))
        ));

        drop(model_rx);
        assert!(matches!(
            route_model_load(
                Req::ModelScopes {
                    epoch: 8,
                    targets: vec![target],
                    split_sites: Vec::new(),
                    base: "http://127.0.0.1:8022".into(),
                    project: "SAM".into(),
                    mdb: "/MDB".into(),
                    namespace: "plant".into(),
                },
                &model_tx
            ),
            Err(ModelLoad::Scopes { epoch: 8, targets, .. }) if targets == vec![target]
        ));
    }

    /// 取回工作的重装请求要把范围目标与服务身份一起带到模型通道上（ADR-0030 D3）：
    /// records 在数据线程里发，它不认识宿主的设置项，四个字段缺一个就打不出请求。
    /// 通道停了也要把 `debt_reload` 原样报回去——欠账恢复靠它。
    #[test]
    fn a_reload_carries_its_scope_targets_and_identity_to_the_model_lane() {
        let (model_tx, model_rx) = mpsc::channel();
        let zone = RefU64::from(20);
        let bran = RefU64::from(7);
        assert!(matches!(
            route_model_load(
                reload(vec![RefU64::from(1)], vec![bran, zone], true),
                &model_tx
            ),
            Ok(None)
        ));
        assert!(matches!(
            model_rx.try_recv(),
            Ok(ModelLoad::Replace { roots, scope_targets, split_sites, debt_reload: true, base, project, mdb, namespace })
                if roots == vec![RefU64::from(1)]
                    && scope_targets == vec![bran, zone]
                    && split_sites.is_empty()
                    && base == "http://127.0.0.1:8022"
                    && project == "SAM"
                    && mdb == "/MDB"
                    && namespace == "plant"
        ));

        drop(model_rx);
        assert!(matches!(
            route_model_load(reload(vec![RefU64::from(1)], vec![zone], true), &model_tx),
            Err(ModelLoad::Replace {
                debt_reload: true,
                ..
            })
        ));
    }

    fn reply_with(failed: &[bool]) -> crate::model_update_api::GenerateReply {
        crate::model_update_api::GenerateReply {
            status: crate::model_update_api::GenerateStatus::Generated,
            generation_root: "24381/1".into(),
            model_available: true,
            generation_root_count: failed.len() + 1,
            cached_root_count: 0,
            generated_root_count: 1,
            failed_root_count: failed.len(),
            failed_roots: failed
                .iter()
                .enumerate()
                .map(|(index, retryable)| crate::model_update_api::FailedRoot {
                    generation_root: format!("24381/{}", index + 2),
                    error: "boom".into(),
                    retryable: *retryable,
                })
                .collect(),
            model_source: None,
            model_source_reason: None,
            legacy_endpoint: false,
            group_scope: false,
            unresolved_count: 0,
        }
    }

    fn api_error(code: &str) -> anyhow::Error {
        anyhow::Error::new(crate::model_update_api::ApiError(
            plant_ui::model_update::Failure::new(code, "x"),
        ))
        .context("POST /api/v1/model/generate")
    }

    /// 补齐只追「等一等就能好」的缺口：回执里只剩不可重试的失败根就是收口了，再重发只会白跑
    /// 一轮必然失败的生成。
    #[test]
    fn only_retryable_leftovers_keep_a_scope_generation_unsettled() {
        assert!(!super::scope_generation_unsettled(&Ok(reply_with(&[]))));
        assert!(!super::scope_generation_unsettled(&Ok(reply_with(&[
            false, false
        ]))));
        assert!(super::scope_generation_unsettled(&Ok(reply_with(&[
            false, true
        ]))));
        assert!(super::scope_generation_unsettled(&Err(api_error(
            "timeout"
        ))));
        assert!(!super::scope_generation_unsettled(&Err(api_error(
            "precondition"
        ))));
    }

    /// 409 冲突与服务端带 `Retry-After` 的 503 都值得等；422 / 404 / internal 是终局。
    #[test]
    fn retryable_generation_failures_follow_the_server_retry_codes() {
        for code in [
            "timeout",
            "conflict",
            "updating",
            "initialization_not_ready",
            "overlay_rejected",
            "dependency_db_initializing",
            "dependency_db_unreadable",
        ] {
            assert!(
                super::scope_generation_retryable(&api_error(code)),
                "{code}"
            );
        }
        for code in ["precondition", "container", "not_found", "internal"] {
            assert!(
                !super::scope_generation_retryable(&api_error(code)),
                "{code}"
            );
        }
        assert!(!super::scope_generation_retryable(&anyhow::anyhow!(
            "plain"
        )));
    }

    /// 取回工作 / 换面要先排干在途请求：补齐循环每一拍都看宿主的放弃开关，开关置位后还没发出的
    /// 目标不再发——不然那两个操作要陪它等到补齐上限。
    #[test]
    fn the_fill_loop_and_the_batch_honour_the_cancel_switch() {
        let source = include_str!("data.rs");
        let fill = source
            .split_once("async fn await_scope_generated(")
            .expect("补齐循环")
            .1
            .split_once("enum ResidentWaitOutcome {")
            .expect("下一项")
            .0;
        assert_eq!(
            fill.matches("fill.cancel.load(Ordering::Relaxed)").count(),
            2,
            "重发之前、睡醒之后各看一次：{fill}"
        );
        let lane = source
            .split_once("Req::GenerateModels {")
            .expect("生成那一臂")
            .1
            .split_once("Req::CleanupModels {")
            .expect("清理那一臂紧随其后")
            .0;
        let skip = lane
            .find("if cancel.load(std::sync::atomic::Ordering::Relaxed) {")
            .expect("放弃之后不再发");
        let send = lane.find("generate_model(").expect("发生成");
        assert!(skip < send, "{lane}");
    }

    /// 数据线程在浏览器端也跑（bevy-wasm-tasks），而 wasm 上标准库的 `Instant::now()` 直接 panic：
    /// 计时一律走 `web_time`（与 main.rs 同一口径）。
    #[test]
    fn the_data_thread_never_times_itself_with_the_std_instant() {
        let production = include_str!("data.rs")
            .split_once("#[cfg(test)]")
            .expect("测试在生产代码之后")
            .0;
        assert!(
            !production.contains("std::time::Instant"),
            "数据线程的计时要用 web_time::Instant"
        );
    }

    /// spool → 几何那一臂必须与 `SpoolMembers` 同构：同一个镜像就绪闸、同一个
    /// 「refno 原样带回」的回包形状。
    ///
    /// 这条钉住三件事：闸门用的是 `"管段"`（不是别的特性名），查询走的是
    /// `spool_geometry`（不是 `spool_members`），回包把请求里的 refno 原样带回
    /// ——晚到的旧结果要靠它认出来才好丢。
    #[test]
    fn the_spool_geometry_lane_mirrors_spool_members() {
        let arm = body()
            .split_once("Req::SpoolGeometry(refno) => {")
            .expect("spool → 几何那一臂")
            .1
            .split_once("Req::ResolveName(name) => {")
            .expect("下一臂")
            .0;
        assert!(
            arm.contains("require_mirror_feature(\"管段\")"),
            "必须走「管段」这条镜像就绪闸：{arm}"
        );
        assert!(
            arm.contains("plant_ui_data::spooling::spool_geometry(refno.into())"),
            "必须查 spool_geometry：{arm}"
        );
        assert!(
            arm.contains("Evt::SpoolGeometry(refno, r)"),
            "refno 要原样带回：{arm}"
        );
        // 镜像不通时回的是那句注释，不是一条 SurrealQL 报错：这一臂不许自己造错误。
        assert!(
            !arm.contains("anyhow::anyhow!") && !arm.contains("bail!"),
            "这一臂不该自己拼错误，闸门已经给了人话：{arm}"
        );
    }

    /// 通道两头的形状：`Req::SpoolGeometry(RefU64)` 与
    /// `Evt::SpoolGeometry(RefU64, Result<Vec<RefU64>>)`，与 `SpoolMembers` 逐字同构。
    #[test]
    fn the_spool_geometry_ipc_pair_keeps_the_refno() {
        let production = body();
        assert!(
            production.contains("SpoolGeometry(RefU64),"),
            "Req 变体必须是单参数的 refno"
        );
        assert!(
            production.contains("SpoolGeometry(RefU64, anyhow::Result<Vec<RefU64>>),"),
            "Evt 变体必须是「refno + 几何集结果」"
        );
    }
}

#[cfg(test)]
mod scene_stop_tests {
    #[test]
    fn cancels_only_old_reads_and_rejects_stale_jobs() {
        let stop = super::SceneStop::default();
        let reg = stop.register(7).unwrap();
        stop.cancel_before(8);
        let job = futures::future::Abortable::new(std::future::pending::<()>(), reg);
        use futures::FutureExt;
        assert!(job.now_or_never().unwrap().is_err());
        assert!(stop.register(7).is_none());
        assert!(stop.register(8).is_some());
    }
}
