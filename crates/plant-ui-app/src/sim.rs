//! 进程内模拟引擎（方案 A）：`PLANT_UI_SIM=1` 时整个数据线程改由这里供数，
//! 不碰网络、不碰 SurrealDB、不要求 gen-model 在场。
//!
//! 引擎产出的就是现有契约结构体（`task_queue::Poll` / `model_update::Preview` /
//! `Enqueued` / `ProgressEvent`），UI 层一行不改——它分不出自己面对的是真服务
//! 还是剧本。逐单元明细本来走 WebSocket，这里由 [`Engine::pump`] 定时经
//! `evt_tx` 推同形的 `Evt::QueueProgress`，通道状态恒为 Live。
//!
//! 内置剧本对齐 S2 / S12 的主要状态：
//! - db7001：两个会话待应用，2 个交付单元 + 1 个纯位姿目标，全部成功；
//!   两个单元分处两个 SITE，S2-G 的同库联动勾选与「与 … 同库联动」详情行有得看；
//! - db7002：一个会话待应用，3 个单元中 PANE 生成失败 → partial → 死信，
//!   可在队列面板人工复活（复活后约 2.5 秒自愈消失）；
//!   排队期间还会被「新到会话」并入一次（merged_sesnos 展示吸收扩窗）；
//!   它还带一个跨 SITE 挪动的单元（两个桶里各出现一次）与一个「SITE 归属未知」桶；
//! - db7003：已是最新；db7004：文件回退 → 阻断不入队；
//! - db7005：MDB 声明但不在当前项目目录（够不着）；db7006：首次导入（需初始化），
//!   契约不为它解 SITE 桶，S2-G 走文件身份行的优雅降级分支；
//! - db8001：CATA，非 DESI 不进本期执行范围；
//! - 数据批次跑空后收一轮房间归属重算（泳道 Converging → Converged）。
//!
//! 另有一档服务形态开关 `PLANT_UI_SIM_SERVICE=direct-no-worker | read-through`（见 [`ServiceMode`]）：
//! 演 gen-model 以 direct 形态运行、没起 worker——预览照常、执行入口该灰、入了队的
//! 批次永远排队。
//!
//! 时间一律用 `chrono`（wasm 上 `std::time::Instant` 不可用；虽然浏览器端读不到
//! 环境变量、引擎永远不会被构造，但这个模块要在两个目标上都编译过）。

use std::collections::HashMap;
use std::sync::OnceLock;

use chrono::{DateTime, Duration, SecondsFormat, Utc};

use plant_ui::model_update::{
    BatchResult, BatchStatus, BlockedDbnum, CredentialAdvance, DbPreview, Enqueued, EnqueuedBatch,
    FileAnomaly, Outcome, PendingModelUnit, Preview, ProgressEvent, RunStatus, SessionPreview,
    ShadowedCandidate, SitePreview, TransformTargetPreview, UnitKind, UnitPreview, UnitResult,
    UnitStatus, ZonePreview,
};
use plant_ui::task_queue::{
    CatalogueReconcile, DataProgress, DbnumStatus, Health, KIND_DATA_BATCH, KIND_ROOM_RECALC,
    ModelSource, Poll, QueueRow, QueueSnapshot, RoomCounts, TaskEntry, TaskStep,
};
use plant_ui_data::{Attr, AttrKind, EleTreeNode, RefU64};

use crate::data::{Evt, GetWork, ReadyInfo};

/// 模拟身份。三个值同时喂给 `ready()` 与 `/health`，身份校验（S12 的
/// `identity_status`）走的是与真服务同一条比对路径。
const PROJECT: &str = "SIMPRJ";
const MDB: &str = "/SIM-ALL";
const NAMESPACE: &str = "sim";

/// 数据应用阶段（出队冻结 → 第一个单元开始）的时长。
const APPLY_MS: i64 = 3_000;
/// 每个交付单元的生成时长。
const UNIT_MS: i64 = 2_000;
/// 人工复活死信后到自愈消失的时长。
const RETRY_MS: i64 = 2_500;
/// 房间轮每收敛一个目标的间隔。
const ROOM_STEP_MS: i64 = 600;

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("PLANT_UI_SIM")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false)
    })
}

/// 剧本演的是哪一种服务形态。`PLANT_UI_SIM_SERVICE=direct-no-worker` 演「gen-model 以
/// direct 形态运行、没起数据批次 worker」：`/health` 报 `data_read_mode = "direct"`、
/// `worker_alive = null`（与真服务 `handlers.rs` 逐字相同），入队的批次**永远排队**——
/// 这正是 M1 要让界面拦下来的形状。缺省演有 worker 的老形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceMode {
    Legacy,
    DirectNoWorker,
    /// `PLANT_UI_SIM_SERVICE=read-through`：gen-model 的出厂默认形态（d-581）。`/health`
    /// 报 `data_face = "read-through"`、worker 在；`/update/preview` 回空表 + `up_to_date`
    /// + `data_face`（与 `handlers.rs:1168` 同形），`/update/execute` 回
    /// `status = "model_refresh_queued"`、不排任何数据批次；`/dbnums` 每行 `applied_sesno = 0`、
    /// 模型来源「内存（读透）」、判决 `not_judged / read-through`。
    ReadThrough,
}

impl ServiceMode {
    fn from_env() -> Self {
        Self::parse(std::env::var("PLANT_UI_SIM_SERVICE").ok().as_deref())
    }

    fn parse(raw: Option<&str>) -> Self {
        match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("direct-no-worker") | Some("direct_no_worker") => Self::DirectNoWorker,
            Some("read-through") | Some("read_through") => Self::ReadThrough,
            _ => Self::Legacy,
        }
    }

    fn data_read_mode(self) -> &'static str {
        match self {
            Self::Legacy => "db",
            Self::DirectNoWorker | Self::ReadThrough => "direct",
        }
    }

    fn data_face(self) -> &'static str {
        match self {
            Self::Legacy | Self::DirectNoWorker => "ingest",
            Self::ReadThrough => "read-through",
        }
    }

    fn worker_alive(self) -> Option<bool> {
        match self {
            Self::Legacy | Self::ReadThrough => Some(true),
            Self::DirectNoWorker => None,
        }
    }

    fn read_through(self) -> bool {
        self == Self::ReadThrough
    }
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

// ================================================================ 剧本世界

/// 一个 SITE 桶的身份（ADR-020 `SiteSummary`）。`refno` 空串 = 「SITE 归属未知」，
/// §2-G 里它无勾选框、排在同库 SITE 行之后。
#[derive(Clone, Copy)]
struct SimSite {
    refno: &'static str,
    name: &'static str,
}

const fn site(refno: &'static str, name: &'static str) -> SimSite {
    SimSite { refno, name }
}

/// 剧本里的两个 SITE，与模型树的根层同名，看起来是一个世界。
const SITE_A: SimSite = site("9001/1", "/SIM-SITE-A");
const SITE_B: SimSite = site("9002/1", "/SIM-SITE-B");

/// 一个交付单元的脚本：失败消息为 `Some` 时按 partial 剧本走。
#[derive(Clone)]
struct SimUnit {
    root_refno: &'static str,
    noun: &'static str,
    name: &'static str,
    /// post 状态下它归哪个 SITE。`None` = 契约没为它解 SITE 桶——首次导入的库
    /// 没有 pre/post 窗口，就是这一种。
    site: Option<SimSite>,
    /// pre 状态下它归哪个 SITE——只有跨 SITE 挪过的单元才有。
    moved_from: Option<SimSite>,
    fail: Option<&'static str>,
    /// 这一根走刚体前移便宜路（ADR-066：只动方位、网格未重算）。映射到回执的
    /// `UnitResult.kind = Transform`；`false` = 整根重算（默认 `Regen`）。
    transform: bool,
}

/// 一个库的脚本状态。`applied` 会随批次完成推进，是引擎里唯一的「水位」。
struct SimDb {
    dbnum: u32,
    db_type: &'static str,
    file_name: &'static str,
    applied: i32,
    latest: i32,
    /// `applied` / `latest` 那两个会话在 **E3D 里被写入的时刻**（ADR-020），记成
    /// 「距剧本纪元几小时前」。`None` = 从未应用或读不到会话页，界面文案「从未应用」。
    applied_at_ago_h: Option<i64>,
    latest_at_ago_h: Option<i64>,
    /// **第一条待应用保存**（窗口左端）的写入时刻，同样记成「几小时前」。
    ///
    /// 与 `applied_at_ago_h` 不是一回事（ADR-0019 Q3）：那个是「上次应用的是哪一条」，
    /// 这个是「这批要应用的第一条」，两者之间的空档正是上次应用之后隔了多久才又存盘。
    /// 没有待应用窗口（已追平 / 阻断 / 需初始化 / 够不着）时为 `None`。
    first_pending_at_ago_h: Option<i64>,
    /// 待应用窗口内的会话（sesno > applied 的那部分）。
    sessions: Vec<SessionPreview>,
    zone_refno: &'static str,
    zone_name: &'static str,
    units: Vec<SimUnit>,
    /// 「SITE 归属未知」桶的净变化（added / modified / deleted）：解析不出 SITE
    /// 祖先的那些改动。全 0 = 不出这一行。
    unknown_site: (u32, u32, u32),
    transform_targets: Vec<TransformTargetPreview>,
    net: (u32, u32, u32, u32, u32), // added / modified / deleted / model_affecting / no_generation
    changed_elements: u64,
    anomaly: Option<FileAnomaly>,
    blocked: bool,
    not_in_project: bool,
    initialization_required: bool,
    /// 这一库的数据批次回执里那格凭证前移（gen-model `DataBatchResult.credential_advance`）。
    /// 剧本里三档各摆一个库：`Some(正常前移)` / `Some(退化)` / `None`（缺席），
    /// 正好演示终态明细那三形态——缺席就是老服务端 / CATA / SYST 窗口的样子。
    credential_advance: Option<CredentialAdvance>,
    /// 这一库的模型判决夹具（`/dbnums` 的 `model_*` 那一组）。`None` = 老服务端不给，
    /// 判决整格不画；读透形态下服务端一律判「不判」，剧本的那一份也不生效。
    verdict: Option<SimVerdict>,
}

/// 一个库的模型判决夹具：判决三态 + 理由 + 水位时刻 + 两枚根数。
///
/// 与 gen-model `dbnum_consistency` 同形——判决只在服务端一处算，剧本只抄结果。
/// 两枚根数（`caught_up` / `lazy`）就是判决明细里「已追平 N 根」「N 根尚未生成」
/// 那两句的材料；`None` = 服务端不给，那半句整句不画（ADR-0027）。
#[derive(Clone, Copy)]
struct SimVerdict {
    /// `in_sync` / `lagging` / `not_judged`。
    verdict: &'static str,
    /// `not_judged` 的理由（`no_generation_roots` 等）。
    reason: Option<&'static str>,
    /// 模型水位那次保存的写入时刻，记成「距剧本纪元几小时前」。
    at_ago_h: Option<i64>,
    caught_up: Option<u32>,
    lazy: Option<u32>,
}

/// 找到（或新建）一个 SITE 桶，返回下标。
fn bucket_of(buckets: &mut Vec<SitePreview>, site: SimSite) -> usize {
    if let Some(i) = buckets.iter().position(|b| b.site_refno == site.refno) {
        return i;
    }
    buckets.push(SitePreview {
        site_refno: site.refno.into(),
        name: site.name.into(),
        ..Default::default()
    });
    buckets.len() - 1
}

fn accumulate(bucket: &mut SitePreview, unit: &UnitPreview) {
    bucket.added += unit.added;
    bucket.modified += unit.modified;
    bucket.deleted += unit.deleted;
    bucket.model_affecting += unit.model_affecting;
    bucket.units.push(unit.clone());
}

impl SimDb {
    fn file_path(&self) -> String {
        if self.file_name.is_empty() {
            String::new()
        } else {
            format!("D:/sim-project/desdb/{}", self.file_name)
        }
    }

    /// 把本库的交付单元按最近 SITE 祖先分桶（ADR-020 `SiteSummary`）。
    ///
    /// 与 gen-model `build_report_rollup` 同口径：挪动的单元在 pre/post 两侧各解
    /// 一次，于是它在两个桶里**各出现一次、计数两边都记**，只有 `moved_out` /
    /// `moved_in` 分左右。所以按桶相加会虚高，去重口径要看 `DbPreview::units`
    /// ——S2-G 的勾选折算正是这么算的。
    fn site_buckets(&self, previews: &[UnitPreview]) -> Vec<SitePreview> {
        let mut buckets: Vec<SitePreview> = Vec::new();
        for (unit, preview) in self.units.iter().zip(previews) {
            // 解不出 SITE 的单元一个桶都不进：整库都是这样时 S2-G 退回文件身份行。
            let Some(site) = unit.site else { continue };
            let post = bucket_of(&mut buckets, site);
            accumulate(&mut buckets[post], preview);
            let Some(from) = unit.moved_from else {
                continue;
            };
            buckets[post].moved_in += 1;
            let pre = bucket_of(&mut buckets, from);
            accumulate(&mut buckets[pre], preview);
            buckets[pre].moved_out += 1;
        }
        buckets.sort_by(|a, b| a.site_refno.cmp(&b.site_refno));
        let (added, modified, deleted) = self.unknown_site;
        if added + modified + deleted > 0 {
            buckets.push(SitePreview {
                added,
                modified,
                deleted,
                ..Default::default()
            });
        }
        buckets
    }

    /// 本期扫描能拿它排批次吗（在项目里、没阻断、还有活）。
    fn runnable(&self) -> bool {
        self.db_type == "DESI"
            && !self.not_in_project
            && !self.blocked
            && (self.latest > self.applied || (self.initialization_required && self.applied == 0))
    }

    /// 已是最新（在范围内、能够到、没活干）。
    fn up_to_date(&self) -> bool {
        self.db_type == "DESI" && !self.not_in_project && !self.blocked && !self.runnable()
    }
}

#[derive(PartialEq)]
enum Stage {
    Queued,
    Applying { until: DateTime<Utc> },
    Generating { unit: usize, until: DateTime<Utc> },
    Finished,
}

struct SimBatch {
    task_id: String,
    dbnum: u32,
    start_sesno: i32,
    end_sesno: i32,
    /// 窗口两端那两条保存的写入时刻（「几小时前」），**入队时就冻在行上**。
    ///
    /// 不在渲染时回查那个库：批次跑完之后水位会前移，回查出来的是推进后的状态，
    /// 而任务行说的应该是它自己应用过的那个窗口。右端在并入推高时跟着刷新，
    /// 与服务端「序号与时刻同生共死」的口径一致（ADR-0019）。
    start_at_ago_h: Option<i64>,
    end_at_ago_h: Option<i64>,
    units: Vec<SimUnit>,
    merged_sesnos: Vec<u32>,
    /// 与 `merged_sesnos` 严格等长的写入时刻（「几小时前」）。契约要求逐条对应，
    /// 界面按下标配对，所以这里也只能一起 push。
    merged_at_ago_h: Vec<Option<i64>>,
    changed_elements: u64,
    /// 这一批回执里那格凭证前移（`DataBatchResult.credential_advance`）。入队时从库上抄一份，
    /// 与真服务「批次自己的回执」同口径——跑完之后库的水位变了，回执不该跟着变。
    credential_advance: Option<CredentialAdvance>,
    /// 增 / 删 / 改三数（`BatchResult` 的分解字段）。取自 SimDb 的 `net`——与
    /// `changed_elements` 同源、三数之和等于它；`net` 全 0 的库（需初始化 / 无分解）
    /// 天然落进「分解缺席」分支，终态明细只报总数、不画 0 / 0 / 0。
    added: u64,
    modified: u64,
    deleted: u64,
    stage: Stage,
    state: &'static str, // 终态串："succeeded" | "partial"
    units_done: u32,
    events_seen: u64,
    created_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

impl SimBatch {
    fn active(&self) -> bool {
        !matches!(self.stage, Stage::Finished)
    }

    fn running(&self) -> bool {
        matches!(
            self.stage,
            Stage::Applying { .. } | Stage::Generating { .. }
        )
    }
}

struct SimRoom {
    task_id: String,
    done: u32,
    total: u32,
    next_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
}

impl SimRoom {
    /// 目标先收面板后收构件，与真实房间轮的分项口径同形。
    fn counts(&self) -> RoomCounts {
        let left = (self.total - self.done) as usize;
        RoomCounts {
            panels: left.min(2),
            elements: left.saturating_sub(2),
            dead_letters: 0,
        }
    }
}

/// 模拟模型树：两个 SITE，下面挂 ZONE / PIPE / BRAN / EQUI / PANE。
struct SimTree {
    sites: Vec<EleTreeNode>,
    children: HashMap<RefU64, Vec<EleTreeNode>>,
    parents: HashMap<RefU64, RefU64>,
    names: HashMap<String, RefU64>,
    nodes: HashMap<RefU64, EleTreeNode>,
}

impl SimTree {
    fn build() -> Self {
        let mut tree = SimTree {
            sites: Vec::new(),
            children: HashMap::new(),
            parents: HashMap::new(),
            names: HashMap::new(),
            nodes: HashMap::new(),
        };
        let node =
            |id: u64, noun: &str, name: &str, owner: u64, order: u16, kids: u16| EleTreeNode {
                refno: RefU64::from(id).into(),
                noun: noun.into(),
                name: name.into(),
                owner: RefU64::from(owner).into(),
                order,
                children_count: kids,
                ..Default::default()
            };
        let mut register = |n: &EleTreeNode| {
            let refno = n.refno.refno();
            tree.names.insert(n.name.clone(), refno);
            tree.nodes.insert(refno, n.clone());
        };

        let site_a = node(9001, "SITE", "/SIM-SITE-A", 9000, 1, 2);
        let site_b = node(9002, "SITE", "/SIM-SITE-B", 9000, 2, 0);
        let z1 = node(9101, "ZONE", "/SIM-Z1", 9001, 1, 2);
        let z2 = node(9102, "ZONE", "/SIM-Z2", 9001, 2, 2);
        let pipe101 = node(9201, "PIPE", "/SIM-PIPE-101", 9101, 1, 1);
        let eq201 = node(9202, "EQUI", "/SIM-EQ-201", 9101, 2, 0);
        let bran101 = node(9301, "BRAN", "/SIM-PIPE-101/B1", 9201, 1, 0);
        let pane7 = node(9203, "PANE", "/SIM-PANEL-7", 9102, 1, 0);
        let eq305 = node(9204, "EQUI", "/SIM-EQ-305", 9102, 2, 0);

        for n in [
            &site_a, &site_b, &z1, &z2, &pipe101, &eq201, &bran101, &pane7, &eq305,
        ] {
            register(n);
        }
        let link = |tree: &mut SimTree, owner: &EleTreeNode, kids: Vec<EleTreeNode>| {
            let owner_refno = owner.refno.refno();
            for kid in &kids {
                tree.parents.insert(kid.refno.refno(), owner_refno);
            }
            tree.children.insert(owner_refno, kids);
        };
        link(&mut tree, &site_a, vec![z1.clone(), z2.clone()]);
        link(&mut tree, &site_b, Vec::new());
        link(&mut tree, &z1, vec![pipe101.clone(), eq201]);
        link(&mut tree, &z2, vec![pane7, eq305]);
        link(&mut tree, &pipe101, vec![bran101]);
        tree.sites = vec![site_a, site_b];
        tree
    }
}

// ================================================================ 引擎

pub struct Engine {
    /// 对外声称的服务启动时刻。**故意报成十分钟前**：`rebuilt()` 会把
    /// 「启动后两分钟内建的队列行」判成重建残留并挂横幅，全新演示不该顶着它。
    service_started_at: DateTime<Utc>,
    /// 会话写入时刻的锚点（ADR-020 两个时间戳都相对它算）。固定在构造那一刻，
    /// 而不是每次预览取 `now`——否则同一份剧本每查一次时间都在漂。
    epoch: DateTime<Utc>,
    dbs: Vec<SimDb>,
    batches: Vec<SimBatch>,
    room: Option<SimRoom>,
    room_owed: bool,
    /// 哪些库欠一次房间重算（批次跑完、带了交付单元的那些），以及正在跑的这一轮房间重算要还的那几个。
    /// 只给提资前检查的「房间归属算完没有」用：欠着或正在还的库答「还没算完」，那一轮收敛才算完。
    rooms_owed_dbs: Vec<u32>,
    rooms_in_round: Vec<u32>,
    paused: bool,
    pending: Vec<PendingModelUnit>,
    /// 已复活、等着自愈消失的死信：(root_refno, 到期时刻)。
    retries_due: Vec<(String, DateTime<Utc>)>,
    /// db7002 排队期间「新到会话并入」的一次性剧本还没演过。
    absorb_pending: bool,
    /// 第一轮房间收敛后「db7001 / db7002 又各存了一次盘」的一次性剧本还没演过。
    /// 它是库行「提前执行」Ready 态在剧本里唯一的入口（09-08 计划 §七.1 的起点）：
    /// 不演这一幕，跑空之后每一行都追平，可点的按钮与粗版气泡就永远摆不出来。
    late_save_pending: bool,
    /// 晚到保存那一刻「服务端判出模型落后」的线：(dbnum, 根数)。`/dbnums` 的
    /// `model_chasing_roots` 只在这里有值——粗版气泡的模型段「落后约 N 根（服务端判）」
    /// 吃它；那个库的任务一跑完就清（模型追上了）。
    late_chasing: Option<(u32, u32)>,
    announced_feed: bool,
    last_activity: DateTime<Utc>,
    seq: u32,
    tree: SimTree,
    service: ServiceMode,
}

impl Engine {
    pub fn from_env() -> Option<Self> {
        enabled().then(|| Self::new(ServiceMode::from_env()))
    }

    fn new(service: ServiceMode) -> Self {
        let now = Utc::now();
        Engine {
            service,
            service_started_at: now - Duration::minutes(10),
            epoch: now,
            dbs: script(),
            batches: Vec::new(),
            room: None,
            room_owed: false,
            rooms_owed_dbs: Vec::new(),
            rooms_in_round: Vec::new(),
            paused: false,
            pending: Vec::new(),
            retries_due: Vec::new(),
            absorb_pending: true,
            late_save_pending: true,
            late_chasing: None,
            announced_feed: false,
            last_activity: now,
            seq: 0,
            tree: SimTree::build(),
        }
    }

    // ------------------------------------------------ 启动序列与模型树

    pub fn ready_info(&self) -> ReadyInfo {
        ReadyInfo {
            project: PROJECT.into(),
            mdb: MDB.into(),
            ns: NAMESPACE.into(),
            db_nums: self
                .dbs
                .iter()
                .filter(|db| db.db_type == "DESI")
                .map(|db| db.dbnum)
                .collect(),
            cache_versions: Vec::new(),
            observed_at: Utc::now(),
            sites: self.tree.sites.clone(),
            group_roots: Ok(Vec::new()),
            // 剧本里的 SITE 不挂库号（`SimTree` 只长树），模型更新面板的 SITE 列
            // 在演示模式下不画。
            site_dbs: Vec::new(),
        }
    }

    pub fn children(&self, refno: RefU64) -> Vec<EleTreeNode> {
        self.tree.children.get(&refno).cloned().unwrap_or_default()
    }

    pub fn props(&self, refno: RefU64) -> Vec<Attr> {
        let attr = |name: &str, value: String, kind: AttrKind| Attr {
            name: name.into(),
            value,
            kind,
            is_uda: name.starts_with(':'),
        };
        let Some(node) = self.tree.nodes.get(&refno) else {
            return vec![attr("REFNO", refno.to_string(), AttrKind::Opaque)];
        };
        vec![
            attr("NAME", node.name.clone(), AttrKind::Text),
            attr("TYPE", node.noun.clone(), AttrKind::Opaque),
            attr("REFNO", refno.to_string(), AttrKind::Opaque),
            attr("OWNER", node.owner.refno().to_string(), AttrKind::Opaque),
            attr("LOCK", "false".into(), AttrKind::Bool),
            attr(
                "DESC",
                "模拟元素（PLANT_UI_SIM 剧本）".into(),
                AttrKind::Text,
            ),
        ]
    }

    /// 剧本里的名称搜索：一次回两路（前缀 / 子串），与真链路同形。
    ///
    /// 两路在这里是同一段内存过滤，只按「开头 / 中间」分拣——几十个节点，分不出
    /// 快慢，也就没有真链路上那条「前缀打库、子串查本地索引」的分界可演。分拣
    /// 口径必须一致：一条既开头又中间含的名字只算前缀那一路，不许在下拉里出现两次。
    pub fn search(
        &self,
        query: &str,
        limit: usize,
    ) -> (Vec<plant_ui_data::NameHit>, Vec<plant_ui_data::NameHit>) {
        let needle = query.trim().to_uppercase();
        let bare = needle.trim_start_matches('/');
        let dbnum = self
            .dbs
            .iter()
            .find(|db| db.db_type == "DESI")
            .map_or(0, |db| db.dbnum);
        let (mut prefix, mut substring) = (Vec::new(), Vec::new());
        for node in self.tree.nodes.values() {
            let name = node.name.to_uppercase();
            let starts = name.starts_with(&needle) || name.starts_with(&format!("/{needle}"));
            if !starts && !name.contains(bare) {
                continue;
            }
            let hit = plant_ui_data::NameHit {
                refno: node.refno.refno(),
                name: node.name.clone(),
                noun: node.noun.clone(),
                dbnum,
            };
            if starts { &mut prefix } else { &mut substring }.push(hit);
        }
        for lane in [&mut prefix, &mut substring] {
            lane.sort_by(|a, b| a.name.cmp(&b.name));
            lane.truncate(limit);
        }
        (prefix, substring)
    }

    /// 剧本里「索引」的规模。子串那一路永远就绪，日志照真链路的句式说这个数。
    pub fn name_count(&self) -> u64 {
        self.tree.nodes.len() as u64
    }

    pub fn resolve_name(&self, name: &str) -> Option<RefU64> {
        let name = name.trim();
        self.tree
            .names
            .get(name)
            .or_else(|| {
                self.tree
                    .names
                    .get(&format!("/{}", name.trim_start_matches('/')))
            })
            .copied()
    }

    pub fn ancestors(&self, refno: RefU64) -> Vec<RefU64> {
        let mut chain = vec![refno];
        let mut cur = refno;
        while let Some(owner) = self.tree.parents.get(&cur) {
            chain.push(*owner);
            cur = *owner;
        }
        chain
    }

    pub fn get_work(&self, branches: &[RefU64], reload_models: bool) -> GetWork {
        GetWork {
            sites: self.tree.sites.clone(),
            group_roots: Ok(Vec::new()),
            reload_models,
            branches: branches
                .iter()
                .map(|refno| (*refno, self.children(*refno).into()))
                .collect(),
            failed: Vec::new(),
            missing: Vec::new(),
        }
    }

    // ------------------------------------------------ 预览与执行

    /// 一个会话写入时刻的 RFC3339 表示（ADR-020）。
    fn e3d_stamp(&self, ago_h: Option<i64>) -> Option<String> {
        ago_h.map(|h| stamp(self.epoch - Duration::hours(h)))
    }

    pub fn preview(&self) -> Preview {
        // 读透形态的预览与真服务同形（`handlers.rs:1168`）：空表 + `up_to_date`——向导
        // 靠 `data_face` 把它与「已是最新」分开，这里要演的正是那一格。
        if self.service.read_through() {
            return Preview {
                project: PROJECT.into(),
                mdb: MDB.into(),
                data_face: "read-through".into(),
                warnings: vec![
                    "模拟模式（PLANT_UI_SIM=1）：以下数据由内置剧本生成，仅用于界面演示".into(),
                    "read-through 模式不生成数据摄入预览；执行只复核模型与缓存".into(),
                ],
                message: "read-through preview only schedules model/cache refresh; applied_sesno is unchanged".into(),
                up_to_date: true,
                ..Default::default()
            };
        }
        let dbnums = self
            .dbs
            .iter()
            .map(|db| {
                let pending_units = db.latest > db.applied && !db.blocked;
                let units: Vec<UnitPreview> = if pending_units {
                    db.units
                        .iter()
                        .enumerate()
                        .map(|(i, unit)| UnitPreview {
                            root_refno: unit.root_refno.into(),
                            noun: unit.noun.into(),
                            name: unit.name.into(),
                            added: u32::from(i == 0),
                            modified: 1 + u32::from(i == 1),
                            deleted: 0,
                            moved_in: u32::from(unit.moved_from.is_some()),
                            moved_out: 0,
                            model_affecting: 2,
                            will_generate: true,
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let zones = if units.is_empty() {
                    Vec::new()
                } else {
                    vec![ZonePreview {
                        zone_refno: db.zone_refno.into(),
                        name: db.zone_name.into(),
                        added: db.net.0,
                        modified: db.net.1,
                        deleted: db.net.2,
                        model_affecting: db.net.3,
                        units: units.clone(),
                    }]
                };
                DbPreview {
                    dbnum: db.dbnum,
                    db_type: db.db_type.into(),
                    file_name: db.file_name.into(),
                    file_path: db.file_path(),
                    applied_sesno: db.applied,
                    file_latest_sesno: db.latest,
                    applied_sesno_time: self.e3d_stamp(db.applied_at_ago_h),
                    file_latest_sesno_time: self.e3d_stamp(db.latest_at_ago_h),
                    // 窗口左端 = 这批的第一条保存：剧本里取「上次应用」之后一小时那一存，
                    // 与右端同一把尺子；没有待应用窗口的库给不出左端（与真服务同口径）。
                    first_pending_sesno_time: if pending_units {
                        self.e3d_stamp(db.applied_at_ago_h.map(|h| (h - 1).max(0)))
                    } else {
                        None
                    },
                    sites: if pending_units {
                        db.site_buckets(&units)
                    } else {
                        Vec::new()
                    },
                    sessions: if pending_units {
                        db.sessions
                            .iter()
                            .filter(|s| s.sesno as i32 > db.applied)
                            .cloned()
                            .collect()
                    } else {
                        Vec::new()
                    },
                    net_added: if pending_units { db.net.0 } else { 0 },
                    net_modified: if pending_units { db.net.1 } else { 0 },
                    net_deleted: if pending_units { db.net.2 } else { 0 },
                    model_affecting: if pending_units { db.net.3 } else { 0 },
                    units,
                    zones,
                    transform_targets: if pending_units {
                        db.transform_targets.clone()
                    } else {
                        Vec::new()
                    },
                    no_generation: if pending_units { db.net.4 } else { 0 },
                    blocked: db.blocked,
                    anomaly: db.anomaly.clone(),
                    initialization_required: db.initialization_required,
                    not_in_project: db.not_in_project,
                }
            })
            .collect();
        Preview {
            project: PROJECT.into(),
            mdb: MDB.into(),
            dbnums,
            pending_model_retries: self.pending.clone(),
            warnings: vec![
                "模拟模式（PLANT_UI_SIM=1）：以下数据由内置剧本生成，仅用于界面演示".into(),
            ],
            // 剧本里 db8191（CATA）在另一个项目目录下还有一份同号文件，被显式项目
            // 优先级盖住。它不进五桶、也不计进 `scanned`——演的就是「不单独说就没人提」。
            shadowed: vec![ShadowedCandidate {
                project: "AvevaMarineSample".into(),
                dbnum: 8191,
                file_path: "D:/proj/marine/cata/ams8191_0001".into(),
                selected_project: PROJECT.into(),
            }],
            up_to_date: !self.dbs.iter().any(SimDb::runnable),
            data_face: self.service.data_face().into(),
            message: String::new(),
        }
    }

    /// `dbnums` 是勾选集折算的范围内子集（ADR-020 第 3 项）：`None` = 全范围；
    /// `Some` 时未勾选的库不扫描、不入队、水位不动，只进回执的 `unselected`。
    /// **`Some(&[])` 是「一个都不勾」而不是「没选择」**，两者在这里也不许混。
    pub fn execute(&mut self, dbnums: Option<&[u32]>) -> Enqueued {
        // 读透形态：不排数据批次，回执只有一句 `status`（`handlers.rs:1215`）。
        if self.service.read_through() {
            self.last_activity = Utc::now();
            return Enqueued {
                project: PROJECT.into(),
                data_face: "read-through".into(),
                status: "model_refresh_queued".into(),
                ..Default::default()
            };
        }
        let now = Utc::now();
        let mut receipt = Enqueued {
            project: PROJECT.into(),
            ..Default::default()
        };
        // 候选 = 范围内（DESI）且本项目目录里够得着的库；含已最新与被阻断的。
        receipt.scanned = self
            .dbs
            .iter()
            .filter(|db| db.db_type == "DESI" && !db.not_in_project)
            .count();

        let runnable: Vec<u32> = self
            .dbs
            .iter()
            .filter(|db| db.runnable())
            .map(|db| db.dbnum)
            .collect();
        for dbnum in runnable {
            if dbnums.is_some_and(|selected| !selected.contains(&dbnum)) {
                receipt.unselected.push(dbnum);
                continue;
            }
            // 同库已有活动批次：这个静态世界里窗口不会长，按「已被排队行覆盖」计。
            if self.batches.iter().any(|b| b.dbnum == dbnum && b.active()) {
                receipt.already_covered.push(dbnum);
                continue;
            }
            let db = self.dbs.iter().find(|db| db.dbnum == dbnum).unwrap();
            self.seq += 1;
            let task_id = format!("sim-db{}-{}", db.dbnum, self.seq);
            let start_sesno = if db.initialization_required && db.applied == 0 {
                1
            } else {
                db.applied + 1
            };
            let batch = SimBatch {
                task_id: task_id.clone(),
                dbnum: db.dbnum,
                start_sesno,
                end_sesno: db.latest,
                start_at_ago_h: db.first_pending_at_ago_h,
                end_at_ago_h: db.latest_at_ago_h,
                units: db.units.clone(),
                merged_sesnos: Vec::new(),
                merged_at_ago_h: Vec::new(),
                changed_elements: db.changed_elements,
                credential_advance: db.credential_advance.clone(),
                added: db.net.0 as u64,
                modified: db.net.1 as u64,
                deleted: db.net.2 as u64,
                stage: Stage::Queued,
                state: "succeeded",
                units_done: 0,
                events_seen: 0,
                created_at: now,
                started_at: None,
                finished_at: None,
            };
            let position = self
                .batches
                .iter()
                .filter(|b| matches!(b.stage, Stage::Queued))
                .count()
                + 1;
            receipt.enqueued.push(EnqueuedBatch {
                task_id,
                dbnum: db.dbnum,
                db_type: "DESI".into(),
                position,
                start_sesno,
                end_sesno: db.latest,
                // sim 里的回退库是阻断形状（`blocked: true`），不入队，所以这里永远是普通窗口。
                intent: "apply_window".into(),
            });
            self.batches.push(batch);
        }
        for db in &self.dbs {
            if db.db_type != "DESI" || db.not_in_project {
                continue;
            }
            if db.blocked {
                receipt.blocked.push(BlockedDbnum {
                    dbnum: db.dbnum,
                    reason: db
                        .anomaly
                        .as_ref()
                        .map(|a| a.to_string())
                        .unwrap_or_else(|| "文件异常".into()),
                });
            } else if db.up_to_date()
                && !receipt.already_covered.contains(&db.dbnum)
                && !self
                    .batches
                    .iter()
                    .any(|b| b.dbnum == db.dbnum && b.active())
            {
                receipt.up_to_date += 1;
            }
        }
        self.last_activity = now;
        receipt
    }

    // ------------------------------------------------ 队列面板

    pub fn poll(&self) -> Poll {
        let now = Utc::now();
        let rows = self
            .batches
            .iter()
            .filter(|b| b.active())
            .map(|b| QueueRow {
                task_id: b.task_id.clone(),
                dbnum: b.dbnum,
                db_type: "DESI".into(),
                state: if b.running() { "running" } else { "queued" }.into(),
                start_sesno: b.start_sesno,
                end_sesno: b.end_sesno,
            })
            .collect();

        let mut tasks: Vec<TaskEntry> = self.batches.iter().map(|b| self.batch_entry(b)).collect();
        if let Some(room) = &self.room {
            tasks.push(self.room_entry(room));
        }
        tasks.sort_by(|a, b| b.created_at.cmp(&a.created_at));

        Poll {
            queue: QueueSnapshot {
                paused: self.paused,
                rows,
            },
            tasks,
            tasks_has_more: false,
            tasks_error: None,
            health: Some(Health {
                project: PROJECT.into(),
                mdb: Some(MDB.into()),
                namespace: Some(NAMESPACE.into()),
                sync_live: true,
                data_face: self.service.data_face().into(),
                read_through: Default::default(),
                core: Default::default(),
                mirror: Default::default(),
                features: Default::default(),
                started_at: stamp(self.service_started_at),
                room_incremental: true,
                room_build: None,
                queue_paused: self.paused,
                worker_alive: self.service.worker_alive(),
                worker_idle_secs: Some((now - self.last_activity).num_seconds().max(0) as u64),
                data_read_mode: Some(self.service.data_read_mode().into()),
                delivery_unit_types: ["BRAN", "HANG", "SUPPO", "EQUI"]
                    .map(str::to_owned)
                    .to_vec(),
                // 剧本里 db8191（CATA）前移过、且反查退化——那条横幅只有在这一档才画得出来。
                catalogue_reconcile: Some(CatalogueReconcile {
                    trigger: "periodic".into(),
                    at: stamp(self.service_started_at),
                    catalogue_cascade_degraded: true,
                    stale_catalogue_dbnums: vec![8191],
                    unreadable_catalogue_dbnums: 0,
                }),
                // 剧本里的服务端不声明能力块：和没有这一块的老服务端同一档（取记录不打包）。
                capabilities: Default::default(),
                ..Default::default()
            }),
            pending: self.pending.clone(),
            pending_known: true,
            pending_unsupported: false,
            dbnums: self
                .dbs
                .iter()
                .map(|db| {
                    let read_through = self.service.read_through();
                    // 读透形态每行 `applied_sesno` 恒 0、不算「已登记」，模型来源恒内存（读透），
                    // 判决恒「不判」（`handlers.rs::append_cold_read_through_dbnums`）。
                    let applied = if read_through { 0 } else { db.applied };
                    let verdict = db.verdict;
                    DbnumStatus {
                        dbnum: db.dbnum,
                        db_type: db.db_type.into(),
                        file_name: db.file_name.into(),
                        cache_epoch: 0,
                        cached_pe_rows: 0,
                        // 与真服务同口径：登记过 = 有权威水位（applied > 0）。取回工作旁那行
                        // 「数据水位落后 N 次保存」从这两端算。
                        applied_sesno: applied,
                        file_latest_sesno: db.latest,
                        initialized: applied > 0,
                        anomaly: if read_through {
                            None
                        } else {
                            db.anomaly.clone()
                        },
                        blocked: !read_through && db.blocked,
                        excluded: db.db_type != "DESI",
                        not_in_project: db.not_in_project,
                        // 与真服务同一条判据的剧本版（spec §4.12）：有权威水位的库 rocksdb 为准；
                        // 从未导入的库由 API 从内存供数。剧本里没有初始化发布 run，所以只有这两档。
                        model_source: Some(if applied > 0 {
                            ModelSource::Database
                        } else {
                            ModelSource::Memory
                        }),
                        model_source_reason: if read_through {
                            Some("read-through".to_owned())
                        } else {
                            (applied <= 0).then(|| "data_watermark_unestablished".to_owned())
                        },
                        model_sesno: None,
                        model_sesno_time: verdict.and_then(|v| self.e3d_stamp(v.at_ago_h)),
                        model_verdict: if read_through {
                            Some("not_judged".to_owned())
                        } else {
                            verdict.map(|v| v.verdict.to_owned())
                        },
                        model_verdict_reason: if read_through {
                            Some("read-through".to_owned())
                        } else {
                            verdict.and_then(|v| v.reason).map(str::to_owned)
                        },
                        model_chasing_roots: self
                            .late_chasing
                            .and_then(|(n, roots)| (n == db.dbnum).then_some(roots)),
                        // 判决明细的两枚根数（`/dbnums` 的 `RootQuadrants`）：剧本按库静态给出，
                        // 读透形态下服务端不给判决，根数一并缺席。
                        model_caught_up_roots: verdict.and_then(|v| v.caught_up),
                        model_lazy_roots: verdict.and_then(|v| v.lazy),
                        model_dead_roots: None,
                    }
                })
                .collect(),
        }
    }

    fn batch_entry(&self, batch: &SimBatch) -> TaskEntry {
        let state = match batch.stage {
            Stage::Queued => "queued",
            Stage::Applying { .. } | Stage::Generating { .. } => "running",
            Stage::Finished => batch.state,
        };
        // 「应用中 / 生成中」的轮询侧分界：worker 交给单元循环那一刻才写 total_units。
        let generating = matches!(batch.stage, Stage::Generating { .. } | Stage::Finished);
        let result = matches!(batch.stage, Stage::Finished).then(|| Outcome {
            project: PROJECT.into(),
            status: if batch.state == "succeeded" {
                RunStatus::Success
            } else {
                RunStatus::Partial
            },
            absorbed: false,
            batch: Some(BatchResult {
                dbnum: batch.dbnum,
                db_type: "DESI".into(),
                file_path: self
                    .dbs
                    .iter()
                    .find(|db| db.dbnum == batch.dbnum)
                    .map(SimDb::file_path)
                    .unwrap_or_default(),
                start_sesno: batch.start_sesno,
                end_sesno: batch.end_sesno,
                start_sesno_time: self.e3d_stamp(batch.start_at_ago_h),
                end_sesno_time: self.e3d_stamp(batch.end_at_ago_h),
                status: BatchStatus::Applied,
                message: None,
                merged_sesnos: batch.merged_sesnos.clone(),
                merged_sesno_times: batch
                    .merged_at_ago_h
                    .iter()
                    .map(|ago| self.e3d_stamp(*ago))
                    .collect(),
                changed_elements: batch.changed_elements,
                added_elements: batch.added,
                modified_elements: batch.modified,
                deleted_elements: batch.deleted,
                // 凭证前移这一格：剧本按库给三形态（正常前移 / 退化 / 缺席）。缺席即整行
                // 不画，正是老服务端与 CATA / SYST 窗口的形状（ADR-0027）。
                credential_advance: batch.credential_advance.clone(),
            }),
            units: batch
                .units
                .iter()
                .map(|unit| UnitResult {
                    dbnum: batch.dbnum,
                    root_refno: unit.root_refno.into(),
                    noun: unit.noun.into(),
                    status: if unit.fail.is_some() {
                        UnitStatus::Failed
                    } else {
                        UnitStatus::Generated
                    },
                    attempts: if unit.fail.is_some() { 3 } else { 1 },
                    message: unit.fail.map(Into::into),
                    old_owner: None,
                    new_owner: None,
                    kind: if unit.transform {
                        UnitKind::Transform
                    } else {
                        UnitKind::Regen
                    },
                    rooms_before: None,
                    rooms_after: None,
                    geometry_before: None,
                    geometry_after: None,
                    geometry_diff: None,
                })
                .collect(),
            warnings: Vec::new(),
            detail: None,
            stamped: None,
            trigger: None,
        });
        TaskEntry {
            task_id: batch.task_id.clone(),
            kind: KIND_DATA_BATCH.into(),
            state: state.into(),
            project: PROJECT.into(),
            created_at: stamp(batch.created_at),
            started_at: batch.started_at.map(stamp),
            finished_at: batch.finished_at.map(stamp),
            dbnum: Some(batch.dbnum),
            db_type: Some("DESI".into()),
            start_sesno: Some(batch.start_sesno),
            end_sesno: Some(batch.end_sesno),
            start_sesno_time: self.e3d_stamp(batch.start_at_ago_h),
            end_sesno_time: self.e3d_stamp(batch.end_at_ago_h),
            units_done: generating.then_some(batch.units_done),
            total_units: generating.then_some(batch.units.len() as u32),
            data_progress: self.data_progress(batch),
            events_seen: batch.events_seen,
            detail: None,
            result,
            steps: batch.finished_at.map(|_| sim_steps(state)),
            superseded_by: None,
            supersedes: Vec::new(),
            changes_total: None,
        }
    }

    fn room_entry(&self, room: &SimRoom) -> TaskEntry {
        TaskEntry {
            task_id: room.task_id.clone(),
            kind: KIND_ROOM_RECALC.into(),
            state: if room.finished_at.is_some() {
                "succeeded"
            } else {
                "running"
            }
            .into(),
            project: PROJECT.into(),
            created_at: stamp(room.created_at),
            started_at: Some(stamp(room.created_at)),
            finished_at: room.finished_at.map(stamp),
            dbnum: None,
            db_type: None,
            start_sesno: None,
            end_sesno: None,
            start_sesno_time: None,
            end_sesno_time: None,
            units_done: Some(room.done),
            total_units: Some(room.total),
            data_progress: None,
            events_seen: 0,
            detail: Some(room.counts()),
            result: None,
            steps: None,
            superseded_by: None,
            supersedes: Vec::new(),
            changes_total: None,
        }
    }

    // ------------------------------------------------ 提资前检查（新入口「三维数据提资」）

    /// 首次导入那一批在「应用中」阶段的解析保存进度（gen-model Spec 041 FR-060 的剧本版）：分母取一个
    /// 定数，分子按这一阶段走过的时间比例算。增量批次没有这一格。
    fn data_progress(&self, batch: &SimBatch) -> Option<DataProgress> {
        const TOTAL: u64 = 250_000;
        let Stage::Applying { until } = batch.stage else {
            return None;
        };
        let first_import = self
            .dbs
            .iter()
            .any(|db| db.dbnum == batch.dbnum && db.initialization_required);
        if !first_import {
            return None;
        }
        let left = (until - Utc::now()).num_milliseconds().clamp(0, APPLY_MS);
        Some(DataProgress {
            done: TOTAL * (APPLY_MS - left) as u64 / APPLY_MS as u64,
            total: Some(TOTAL),
        })
    }

    /// `GET /api/v1/node/model-status` 的剧本版，只答提资前检查用得上的那几格：节点挂在哪个库上（见
    /// [`sim_check_dbnum`]）、库的两枚水位、此刻有没有它的批次在跑。读透形态不入库，整次检查不适用。
    /// 数据追平的库顺带答房间归属算完没有（`GET /api/v1/element/rooms` 的 `settled` 的剧本版）：这个库
    /// 欠着一轮房间重算、或那一轮还没收敛，就是「还没算完」。
    pub fn publish_check(&self, refnos: &[RefU64]) -> plant_ui::data_publish_check::Outcome {
        use plant_ui::data_publish_check::{
            ElementCheck, ElementFact, NodeIngestBlock, NodeIngestLib, NodeLibrary,
            NodeModelStatus, RoomsFact, rooms_matter, settle,
        };
        let elements = refnos
            .iter()
            .map(|refno| {
                let db = sim_check_dbnum(*refno)
                    .and_then(|dbnum| self.dbs.iter().find(|db| db.dbnum == dbnum));
                let fact = match db {
                    None => ElementFact::Gone,
                    Some(db) => {
                        let running = self
                            .batches
                            .iter()
                            .any(|batch| batch.dbnum == db.dbnum && batch.running());
                        let initialized = db.applied > 0;
                        let verdict = if running {
                            "updating"
                        } else if initialized {
                            "latest"
                        } else {
                            "not_generated"
                        };
                        let mut status = NodeModelStatus {
                            dbnum: db.dbnum,
                            verdict: verdict.to_owned(),
                            library: NodeLibrary {
                                file_latest_sesno: db.latest.into(),
                                file_latest_time: self.e3d_stamp(db.latest_at_ago_h),
                                applied_sesno: db.applied.into(),
                                initialized,
                                model_verdict: Some(
                                    if initialized { "in_sync" } else { "not_judged" }.to_owned(),
                                ),
                                data_batch_running: running,
                                ..Default::default()
                            },
                            data_ingest: self.service.read_through().then(|| NodeIngestBlock {
                                enabled: true,
                                libraries: vec![NodeIngestLib {
                                    dbnum: db.dbnum,
                                    verdict: "not_applicable".into(),
                                    action: "none".into(),
                                    ..Default::default()
                                }],
                            }),
                            ..Default::default()
                        };
                        // 与宿主的问法一致：数据追平了才答房间。
                        if rooms_matter(&status) {
                            let owed = self.rooms_owed_dbs.contains(&db.dbnum)
                                || self.rooms_in_round.contains(&db.dbnum);
                            status.rooms = if owed {
                                RoomsFact::Pending(format!("库 {} 欠一次房间重算", db.dbnum))
                            } else {
                                RoomsFact::Settled
                            };
                        }
                        ElementFact::Checked(Box::new(status))
                    }
                };
                ElementCheck {
                    refno: *refno,
                    fact,
                }
            })
            .collect();
        settle(elements, crate::data_handover::clock())
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn retry_pending_unit(&mut self, root_refno: &str) -> anyhow::Result<()> {
        let Some(unit) = self
            .pending
            .iter_mut()
            .find(|unit| unit.root_refno == root_refno)
        else {
            anyhow::bail!("待重试行不存在，可能刚被复活并跑掉了（模拟 404）");
        };
        unit.attempts = 0;
        unit.dead = false;
        self.retries_due.push((
            root_refno.to_owned(),
            Utc::now() + Duration::milliseconds(RETRY_MS),
        ));
        Ok(())
    }

    // ------------------------------------------------ 推演

    /// 每帧推演一步，返回要经 `evt_tx` 发出的事件（WS 同形明细 + 醒钟）。
    pub fn pump(&mut self) -> Vec<Evt> {
        let now = Utc::now();
        let mut out = Vec::new();

        if !self.announced_feed {
            self.announced_feed = true;
            out.push(Evt::QueueFeedLive);
        }

        // 复活的死信到点自愈：从持久表消失，下一拍轮询看得见。
        let mut healed = false;
        self.retries_due.retain(|(root, due)| {
            if now < *due {
                return true;
            }
            self.pending.retain(|unit| unit.root_refno != *root);
            healed = true;
            false
        });
        if healed {
            self.last_activity = now;
            out.push(Evt::QueueTaskChanged);
        }

        self.step_worker(now, &mut out);
        self.step_room(now, &mut out);
        out
    }

    fn step_worker(&mut self, now: DateTime<Utc>, out: &mut Vec<Evt>) {
        // direct 形态没有 worker：入了队的批次谁也不出队，永远「排队中」。
        // 界面上该拦的是入口（M1），不是把这里演成会跑。
        if self.service == ServiceMode::DirectNoWorker {
            return;
        }
        // 推进正在跑的批次。
        if let Some(idx) = self.batches.iter().position(SimBatch::running) {
            let batch = &mut self.batches[idx];
            match batch.stage {
                Stage::Applying { until } if now >= until => {
                    if batch.units.is_empty() {
                        Self::finish_batch(batch, now, out);
                        self.after_batch_finished(idx, now);
                    } else {
                        batch.stage = Stage::Generating {
                            unit: 0,
                            until: now + Duration::milliseconds(UNIT_MS),
                        };
                        let unit = &batch.units[0];
                        batch.events_seen += 1;
                        out.push(Evt::QueueProgress(
                            batch.task_id.clone(),
                            ProgressEvent::ModelUnitStarted {
                                dbnum: batch.dbnum,
                                root_refno: unit.root_refno.into(),
                                noun: unit.noun.into(),
                            },
                        ));
                        // db7001 进入生成段的同时演一次「新会话并入排队行」：
                        // db7002 的排队窗口右端被推高，结果摘要的 merged_sesnos 有据可查。
                        if self.absorb_pending {
                            self.absorb_pending = false;
                            self.absorb_new_session(out);
                        }
                    }
                }
                Stage::Generating { unit, until } if now >= until => {
                    let (done_msg, task_id, dbnum);
                    {
                        let batch = &mut self.batches[idx];
                        let sim_unit = batch.units[unit].clone();
                        batch.units_done += 1;
                        batch.events_seen += 1;
                        task_id = batch.task_id.clone();
                        dbnum = batch.dbnum;
                        done_msg = Evt::QueueProgress(
                            task_id.clone(),
                            ProgressEvent::ModelUnitFinished {
                                dbnum,
                                root_refno: sim_unit.root_refno.into(),
                                success: sim_unit.fail.is_none(),
                                message: sim_unit.fail.map(Into::into),
                            },
                        );
                        if let Some(error) = sim_unit.fail {
                            batch.state = "partial";
                            self.pending.push(PendingModelUnit {
                                dbnum,
                                root_refno: sim_unit.root_refno.into(),
                                noun: sim_unit.noun.into(),
                                source_end_sesno: batch.end_sesno,
                                source_end_sesno_time: Some(stamp(now)),
                                attempts: 3,
                                last_error: Some(error.into()),
                                dead: true,
                            });
                        }
                    }
                    out.push(done_msg);
                    let batch = &mut self.batches[idx];
                    if unit + 1 < batch.units.len() {
                        let next = &batch.units[unit + 1];
                        batch.events_seen += 1;
                        out.push(Evt::QueueProgress(
                            batch.task_id.clone(),
                            ProgressEvent::ModelUnitStarted {
                                dbnum: batch.dbnum,
                                root_refno: next.root_refno.into(),
                                noun: next.noun.into(),
                            },
                        ));
                        batch.stage = Stage::Generating {
                            unit: unit + 1,
                            until: now + Duration::milliseconds(UNIT_MS),
                        };
                    } else {
                        Self::finish_batch(batch, now, out);
                        self.after_batch_finished(idx, now);
                    }
                }
                _ => {}
            }
            return;
        }

        // 没有运行行：暂停只挡出队，这里就是那道闸。
        if self.paused {
            return;
        }
        if let Some(batch) = self
            .batches
            .iter_mut()
            .filter(|b| matches!(b.stage, Stage::Queued))
            .min_by_key(|b| b.created_at)
        {
            batch.stage = Stage::Applying {
                until: now + Duration::milliseconds(APPLY_MS),
            };
            batch.started_at = Some(now);
            batch.events_seen += 1;
            out.push(Evt::QueueProgress(
                batch.task_id.clone(),
                ProgressEvent::DataBatchStarted {
                    dbnum: batch.dbnum,
                    start_sesno: batch.start_sesno,
                    end_sesno: batch.end_sesno,
                },
            ));
            out.push(Evt::QueueTaskChanged);
            self.last_activity = now;
        }
    }

    fn finish_batch(batch: &mut SimBatch, now: DateTime<Utc>, out: &mut Vec<Evt>) {
        batch.stage = Stage::Finished;
        batch.finished_at = Some(now);
        batch.events_seen += 1;
        out.push(Evt::QueueProgress(
            batch.task_id.clone(),
            ProgressEvent::DataBatchFinished {
                dbnum: batch.dbnum,
                success: true,
                message: None,
            },
        ));
        out.push(Evt::QueueTaskChanged);
    }

    /// 批次终态后的世界推进：水位前移、需初始化落位、房间轮欠账。
    fn after_batch_finished(&mut self, idx: usize, now: DateTime<Utc>) {
        let (dbnum, end, had_units) = {
            let b = &self.batches[idx];
            (b.dbnum, b.end_sesno, !b.units.is_empty())
        };
        if let Some(db) = self.dbs.iter_mut().find(|db| db.dbnum == dbnum) {
            db.applied = end;
            db.latest = db.latest.max(end);
            // 水位追平文件之后，「上次应用」就是最新那个会话的写入时刻。
            db.applied_at_ago_h = db.latest_at_ago_h;
            db.initialization_required = false;
        }
        if had_units {
            self.room_owed = true;
            if !self.rooms_owed_dbs.contains(&dbnum) {
                self.rooms_owed_dbs.push(dbnum);
            }
        }
        // 晚到保存排的那一次任务跑完 = 模型追上了：那根「落后约 N 根」的线随之收掉。
        if self.late_chasing.is_some_and(|(n, _)| n == dbnum) {
            self.late_chasing = None;
        }
        self.last_activity = now;
    }

    /// 一次性剧本：db7001 开始生成时，db7002 的排队行并入新到的会话 57。
    fn absorb_new_session(&mut self, out: &mut Vec<Evt>) {
        let Some(batch) = self
            .batches
            .iter_mut()
            .find(|b| b.dbnum == 7002 && matches!(b.stage, Stage::Queued))
        else {
            return;
        };
        batch.end_sesno += 1;
        batch.merged_sesnos.push(batch.end_sesno as u32);
        // 并入推高了右端，右端时刻必须跟着走——不刷的话队列上那一格会停在入队
        // 观察到的那一刻，并入越多越骗人（ADR-0019）。刚存进去的保存就是此刻。
        batch.merged_at_ago_h.push(Some(0));
        batch.end_at_ago_h = Some(0);
        if let Some(db) = self.dbs.iter_mut().find(|db| db.dbnum == 7002) {
            db.latest = batch.end_sesno;
            // 刚刚才写进文件的会话：时间戳就是此刻。
            db.latest_at_ago_h = Some(0);
            db.sessions.push(SessionPreview {
                sesno: batch.end_sesno as u32,
                added: 0,
                modified: 1,
                deleted: 0,
            });
        }
        out.push(Evt::QueueTaskChanged);
    }

    /// 一次性剧本：跑空之后 db7001 / db7002 又各存了一次盘。db7001 还让服务端判出
    /// 12 根模型落后——它的「提前执行」气泡数据段 / 模型段两行都有得看；db7002 那枚
    /// 只有数据段（`model_chasing_roots` 没给就整行不画），两种形状正好都摆出来。
    fn late_saves(&mut self, out: &mut Vec<Evt>) {
        for dbnum in [7001u32, 7002] {
            if let Some(db) = self.dbs.iter_mut().find(|db| db.dbnum == dbnum) {
                db.latest += 1;
                // 刚写进文件的保存：右端与窗口左端都是此刻（ADR-0019 按写入时刻说话）。
                db.latest_at_ago_h = Some(0);
                db.first_pending_at_ago_h = Some(0);
                db.sessions.push(SessionPreview {
                    sesno: db.latest as u32,
                    added: 1,
                    modified: 2,
                    deleted: 0,
                });
            }
        }
        self.late_chasing = Some((7001, 12));
        out.push(Evt::QueueTaskChanged);
    }

    fn step_room(&mut self, now: DateTime<Utc>, out: &mut Vec<Evt>) {
        let mut converged_now = false;
        if let Some(room) = &mut self.room {
            if room.finished_at.is_none() {
                while now >= room.next_at && room.done < room.total {
                    room.done += 1;
                    room.next_at += Duration::milliseconds(ROOM_STEP_MS);
                }
                if room.done >= room.total {
                    room.finished_at = Some(now);
                    self.last_activity = now;
                    out.push(Evt::QueueTaskChanged);
                    converged_now = true;
                }
                if !converged_now {
                    return;
                }
            }
        }
        // 一次性剧本：第一轮房间收敛的同一拍，db7001 / db7002 又各来一次新保存
        // ——跑空刚追平的两条历史行，「提前执行」这才有亮起来（Ready）的那一刻。
        if converged_now {
            // 这一轮要还的库，房间归属从这一拍起算完了。
            self.rooms_in_round.clear();
            if self.late_save_pending {
                self.late_save_pending = false;
                self.late_saves(out);
            }
            return;
        }
        // 队列收空、且这一轮欠着房间账 → 开一轮房间归属重算。
        if self.room_owed && !self.batches.iter().any(SimBatch::active) {
            self.room_owed = false;
            self.rooms_in_round.append(&mut self.rooms_owed_dbs);
            self.seq += 1;
            self.room = Some(SimRoom {
                task_id: format!("sim-room-{}", self.seq),
                done: 0,
                total: 16,
                next_at: now + Duration::milliseconds(ROOM_STEP_MS),
                created_at: now,
                finished_at: None,
            });
            self.last_activity = now;
            out.push(Evt::QueueTaskChanged);
        }
    }
}

/// 内置剧本的初始世界。
fn script() -> Vec<SimDb> {
    let session = |sesno: u32, added: u32, modified: u32, deleted: u32| SessionPreview {
        sesno,
        added,
        modified,
        deleted,
    };
    vec![
        // 两个单元分处两个 SITE：S2-G 顶层出两行、勾任一行同库联动，展开的详情行
        // 里「与 … 同库联动」那句才有东西可说。
        SimDb {
            dbnum: 7001,
            db_type: "DESI",
            file_name: "des001.db",
            applied: 41,
            latest: 43,
            applied_at_ago_h: Some(72),
            latest_at_ago_h: Some(4),
            // 41 之后隔了两天才又存盘，42 就是这批的第一条。
            first_pending_at_ago_h: Some(30),
            sessions: vec![session(42, 3, 2, 0), session(43, 0, 1, 1)],
            zone_refno: "9101/1",
            zone_name: "/SIM-Z1",
            units: vec![
                SimUnit {
                    root_refno: "24384/101",
                    noun: "BRAN",
                    name: "/SIM-PIPE-101/B1",
                    site: Some(SITE_A),
                    moved_from: None,
                    fail: None,
                    transform: false,
                },
                SimUnit {
                    root_refno: "24384/201",
                    noun: "EQUI",
                    name: "/SIM-EQ-201",
                    site: Some(SITE_B),
                    moved_from: None,
                    fail: None,
                    // 只挪了方位：走刚体前移便宜路，网格未重算（ADR-066）。
                    transform: true,
                },
            ],
            unknown_site: (0, 0, 0),
            transform_targets: vec![TransformTargetPreview {
                refno: "24384/301".into(),
                noun: "PIPE".into(),
                name: "/SIM-PIPE-103".into(),
                container: true,
            }],
            net: (3, 3, 1, 4, 1),
            changed_elements: 7,
            anomaly: None,
            blocked: false,
            not_in_project: false,
            initialization_required: false,
            // 凭证前移 · 正常形态（VAL-SIM-002）：名单上的 12 根全部由任务收尾盖到 T 的
            // `model_sesno` 承诺，一根都不用重生成。终态明细画
            // 「凭证前移 12/12 根（免了重生成）」。
            credential_advance: Some(CredentialAdvance {
                requested: 12,
                advanced: 12,
                degraded: None,
            }),
            // 判决 · 落后 + 已追平根数（VAL-SIM-001）：模型水位停在上次应用那次保存，
            // 8 根已追平。明细里说「模型水位在 … 那次保存 · 已追平 8 根」。
            verdict: Some(SimVerdict {
                verdict: "lagging",
                reason: None,
                at_ago_h: Some(72),
                caught_up: Some(8),
                lazy: None,
            }),
        },
        // 跨 SITE 挪动 + 归属未知桶都在这一库：`/SIM-EQ-305` 从 A 挪到 B，两个桶里
        // 各出现一次（A 记 moved_out、B 记 moved_in）；`unknown_site` 那一笔就是
        // `no_generation` 那个解不出 SITE 祖先的改动。
        SimDb {
            dbnum: 7002,
            db_type: "DESI",
            file_name: "des002.db",
            applied: 55,
            latest: 56,
            applied_at_ago_h: Some(192),
            latest_at_ago_h: Some(26),
            // 只有 56 一条待应用，窗口两端是同一条保存。
            first_pending_at_ago_h: Some(26),
            sessions: vec![session(56, 0, 4, 0)],
            zone_refno: "9102/1",
            zone_name: "/SIM-Z2",
            units: vec![
                SimUnit {
                    root_refno: "24385/11",
                    noun: "BRAN",
                    name: "/SIM-PIPE-102/B1",
                    site: Some(SITE_A),
                    moved_from: None,
                    fail: None,
                    transform: false,
                },
                SimUnit {
                    root_refno: "24385/77",
                    noun: "PANE",
                    name: "/SIM-PANEL-7",
                    site: Some(SITE_A),
                    moved_from: None,
                    fail: Some("OCC 布尔运算失败：负体面片退化（剧本注入的失败）"),
                    transform: false,
                },
                SimUnit {
                    root_refno: "24385/305",
                    noun: "EQUI",
                    name: "/SIM-EQ-305",
                    site: Some(SITE_B),
                    moved_from: Some(SITE_A),
                    fail: None,
                    transform: false,
                },
            ],
            unknown_site: (0, 1, 0),
            transform_targets: Vec::new(),
            net: (0, 4, 0, 3, 1),
            changed_elements: 4,
            anomaly: None,
            blocked: false,
            not_in_project: false,
            initialization_required: false,
            // 凭证前移 · 退化形态（VAL-SIM-002）：规划器不信这次的闭包，一个根都没省，
            // 全部按过期重算。终态明细只画退化句，正常形态那句不出现——
            // 「凭证前移退化：candidates_ratio_above_threshold（全部根按过期重算）」。
            credential_advance: Some(CredentialAdvance {
                requested: 0,
                advanced: 0,
                degraded: Some("candidates_ratio_above_threshold".to_owned()),
            }),
            // 判决 · 不判 + 尚未生成根数（VAL-SIM-001 的另一半）：中性态不是落后，
            // 明细里说「3 根尚未生成」，label 仍是「模型水位不判（没有生成根）」。
            verdict: Some(SimVerdict {
                verdict: "not_judged",
                reason: Some("no_generation_roots"),
                at_ago_h: None,
                caught_up: None,
                lazy: Some(3),
            }),
        },
        SimDb {
            dbnum: 7003,
            db_type: "DESI",
            file_name: "des003.db",
            applied: 88,
            latest: 88,
            applied_at_ago_h: Some(48),
            latest_at_ago_h: Some(48),
            // 已追平，没有待应用窗口。
            first_pending_at_ago_h: None,
            sessions: Vec::new(),
            zone_refno: "",
            zone_name: "",
            units: Vec::new(),
            unknown_site: (0, 0, 0),
            transform_targets: Vec::new(),
            net: (0, 0, 0, 0, 0),
            changed_elements: 0,
            anomaly: None,
            blocked: false,
            not_in_project: false,
            initialization_required: false,
            // 已追平的库不入队，没有终态行；判决照实说「追平」。
            credential_advance: None,
            verdict: Some(SimVerdict {
                verdict: "in_sync",
                reason: None,
                at_ago_h: Some(48),
                caught_up: None,
                lazy: None,
            }),
        },
        SimDb {
            dbnum: 7004,
            db_type: "DESI",
            file_name: "des004.db",
            applied: 70,
            latest: 66,
            // 回退的库两个时间也是倒着的：文件最新那个会话比已应用的还老。
            applied_at_ago_h: Some(120),
            latest_at_ago_h: Some(288),
            // 阻断的库不解窗口。
            first_pending_at_ago_h: None,
            sessions: Vec::new(),
            zone_refno: "",
            zone_name: "",
            units: Vec::new(),
            unknown_site: (0, 0, 0),
            transform_targets: Vec::new(),
            net: (0, 0, 0, 0, 0),
            changed_elements: 0,
            anomaly: Some(FileAnomaly::Rollback {
                file_latest_sesno: 66,
                applied_sesno: 70,
                file_latest_sesno_time: None,
                applied_sesno_time: None,
            }),
            blocked: true,
            not_in_project: false,
            initialization_required: false,
            // 阻断的库不跑批次：既没有回执，也没有判决。
            credential_advance: None,
            verdict: None,
        },
        // MDB 声明、当前项目目录里没有它的文件：本期够不着，不阻断也不执行。
        SimDb {
            dbnum: 7005,
            db_type: "DESI",
            file_name: "",
            applied: 0,
            latest: 0,
            // 够不着的库连文件都没有，读不到任何会话页。
            applied_at_ago_h: None,
            latest_at_ago_h: None,
            first_pending_at_ago_h: None,
            sessions: Vec::new(),
            zone_refno: "",
            zone_name: "",
            units: Vec::new(),
            unknown_site: (0, 0, 0),
            transform_targets: Vec::new(),
            net: (0, 0, 0, 0, 0),
            changed_elements: 0,
            anomaly: None,
            blocked: false,
            not_in_project: true,
            initialization_required: true,
            credential_advance: None,
            verdict: None,
        },
        // 首次导入：契约不为它解会话区间，net 全 0，也没有 pre/post 窗口可分 SITE
        // 桶（`site: None`），但它确实会跑。S2-G 上它退回文件身份行——优雅降级
        // 那条分支的现成样本，别顺手给它编个 SITE。
        SimDb {
            dbnum: 7006,
            db_type: "DESI",
            file_name: "des006.db",
            applied: 0,
            latest: 12,
            // 从未应用：界面文案「从未应用 → 文件最新 …」。
            applied_at_ago_h: None,
            latest_at_ago_h: Some(6),
            // 需初始化：契约不为它解窗口。
            first_pending_at_ago_h: None,
            sessions: Vec::new(),
            zone_refno: "",
            zone_name: "",
            units: vec![
                SimUnit {
                    root_refno: "24390/1",
                    noun: "EQUI",
                    name: "/SIM-NEW-EQ-1",
                    site: None,
                    moved_from: None,
                    fail: None,
                    transform: false,
                },
                SimUnit {
                    root_refno: "24390/2",
                    noun: "BRAN",
                    name: "/SIM-NEW-PIPE-1/B1",
                    site: None,
                    moved_from: None,
                    fail: None,
                    transform: false,
                },
            ],
            unknown_site: (0, 0, 0),
            transform_targets: Vec::new(),
            net: (0, 0, 0, 0, 0),
            changed_elements: 260,
            anomaly: None,
            blocked: false,
            not_in_project: false,
            initialization_required: true,
            // 首次导入（缺席形态的候选之一）：服务端在这一档不解凭证前移那一格，
            // 回执里整键没有——终态明细不画「凭证前移」任何字样（VAL-SIM-002 的第三种）。
            credential_advance: None,
            // 首次导入前数据水位还没建立：判决是中性态，没有可比的两端。
            verdict: Some(SimVerdict {
                verdict: "not_judged",
                reason: Some("data_watermark_unestablished"),
                at_ago_h: None,
                caught_up: None,
                lazy: None,
            }),
        },
        SimDb {
            dbnum: 8001,
            db_type: "CATA",
            file_name: "cata001.db",
            applied: 30,
            latest: 30,
            applied_at_ago_h: Some(720),
            latest_at_ago_h: Some(720),
            first_pending_at_ago_h: None,
            sessions: Vec::new(),
            zone_refno: "",
            zone_name: "",
            units: Vec::new(),
            unknown_site: (0, 0, 0),
            transform_targets: Vec::new(),
            net: (0, 0, 0, 0, 0),
            changed_elements: 0,
            anomaly: None,
            blocked: false,
            not_in_project: false,
            initialization_required: false,
            // CATA 不在本期执行范围（`excluded`），既不跑批次也没有判决。
            credential_advance: None,
            verdict: None,
        },
    ]
}

// ================================================================ 请求分发

fn query_fixture(tool: &str, arguments: &serde_json::Value) -> crate::model_update_api::QueryReply {
    let refno = arguments
        .get("refno")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("24381/100819");
    let result = match tool {
        "e3d.element.identity" => serde_json::json!({
            "refno": refno, "ce": "/PUMP-101", "noun": "EQUI", "name": "/PUMP-101"
        }),
        "e3d.element.owner_chain" => serde_json::json!({
            "refno": refno,
            "nodes": [
                {"refno": refno, "noun": "EQUI", "name": "/PUMP-101"},
                {"refno": "24381/100", "noun": "ZONE", "name": "/PROCESS"}
            ],
            "complete": true,
            "truncated": false
        }),
        "e3d.element.attributes" => serde_json::json!({
            "refno": refno, "name": "/PUMP-101", "noun": "EQUI",
            "owner": "24381/100", "position_mm": [1200.0, 3400.0, 800.0],
            "unsupported_fields": []
        }),
        "e3d.element.members" => serde_json::json!({
            "refno": refno, "offset": arguments["offset"], "limit": arguments["limit"],
            "total": 2, "truncated": false,
            "items": [
                {"index": 1, "refno": "24381/100820", "noun": "NOZZ", "value": "/N1"},
                {"index": 2, "refno": "24381/100821", "noun": "NOZZ", "value": "/N2"}
            ]
        }),
        "e3d.element.transform" => serde_json::json!({
            "refno": refno, "position_mm": [1200.0, 3400.0, 800.0],
            "orientation": "Y is N and Z is U", "unsupported_fields": []
        }),
        "e3d.geometry.parameters" => serde_json::json!({
            "refno": refno, "noun": "CYLI", "values": {"diameter_mm": 600.0, "height_mm": 1200.0},
            "unsupported_fields": []
        }),
        "e3d.catalog.references" => serde_json::json!({
            "refno": refno,
            "references": [{"kind": "spref", "value": "24380/42"}],
            "unsupported_fields": []
        }),
        "e3d.room.lookup" => serde_json::json!({
            "refno": refno,
            "memberships": [{"room_num": "A-101", "room_refno": "24381/900", "panel_refno": "24381/901"}]
        }),
        "model.generation_root" => serde_json::json!({
            "refno": refno, "root": refno, "noun": "EQUI", "name": "/PUMP-101", "kind": "delivery_unit"
        }),
        "model.change_impact" => serde_json::json!({
            "attribute": arguments["attribute"], "effect": "transform", "affects_model": true,
            "action": "transform"
        }),
        "model.pending_units" => serde_json::json!({
            "offset": arguments["offset"], "limit": arguments["limit"], "total": 1,
            "truncated": false, "dead_count": 0,
            "units": [{"dbnum": 24381, "root_refno": "24381/100819", "noun": "EQUI", "attempts": 0, "dead": false, "last_error": null}]
        }),
        "model.spatial.bounds" => serde_json::json!({
            "refno": refno, "min_mm": [900.0, 3100.0, 200.0], "max_mm": [1500.0, 3700.0, 1400.0], "source": "inst_relate"
        }),
        _ => serde_json::json!({}),
    };
    crate::model_update_api::QueryReply {
        tool: tool.into(),
        result,
    }
}

/// sim 模式下数据线程的请求处理：与真实分支一一对应，回的都是同一批 `Evt`。
///
/// `Models` / `ModelScopes` 不会到这里——它们在桥上就被送去专用模型通道，
/// 模型通道自己按 [`enabled`] 短路成空结果。
pub fn handle(engine: &mut Engine, req: crate::data::Req, evt_tx: &std::sync::mpsc::Sender<Evt>) {
    use crate::data::Req;
    let evt = match req {
        Req::HistoryCatalog(token, _) => Evt::HistoryCatalog(token, Err(anyhow::anyhow!("模拟工程不提供历史归档"))),
        Req::History(job) => Evt::History(job.token, Err(anyhow::anyhow!("模拟模式没有工程保存历史"))),
        // 剧本引擎不分供数模式：换面与重连一样，回一份同样的假身份。
        Req::Reconnect | Req::SwitchReadFace(_) => Evt::Ready(Ok(engine.ready_info())),
        Req::Children(refno) => Evt::Children(refno, Ok(engine.children(refno).into())),
        Req::Props(refno, sequence) => Evt::Props(refno, sequence, Ok(engine.props(refno))),
        // 范围定位：与真服务同口径地算子树包围盒。剧本里确实有几何的目标
        // （那根 BRAN 及其 SITE / ZONE / PIPE 祖先）照样能飞过去；子树里一条
        // 已生成记录都没有时回 typed 的查空，宿主记 INFO 提示（ADR-0030 D1）。
        Req::SubtreeBounds { epoch, target } => Evt::SubtreeBounds {
            epoch,
            target,
            result: match subtree_bounds(engine, target) {
                Some(bounds) => Ok(bounds),
                None => Err(anyhow::Error::new(crate::read_face::NoRenderableGeometry)),
            },
        },
        // 剧本里没有房间数据：空归属即「无房间归属」，界面照常走 Ready 空态。
        Req::ElementRooms { refno, seq, .. } => Evt::ElementRooms {
            refno,
            seq,
            outcome: crate::data::RoomsOutcome::Ready(Vec::new()),
        },
        // 同上：没有在册面板，右键菜单就不摆「查看房间内模型」。
        Req::PanelRooms => Evt::PanelRooms(Ok((std::collections::HashSet::new(), Vec::new()))),
        // 剧本里没有管段：六类分组照常量给全，计数全 0。界面据此说「这一层是通的、
        // 只是没有这类数据」——比回一个空 Vec 好：空 Vec 会让面板连分组芯片都不画。
        Req::SpoolingOverview => Evt::SpoolingOverview(Ok(
            plant_ui_data::spooling::SPOOL_GROUPS
                .iter()
                .map(|(noun, label)| plant_ui_data::spooling::SpoolGroup {
                    noun: (*noun).to_string(),
                    label: (*label).to_string(),
                    count: 0,
                })
                .collect(),
        )),
        Req::SpoolRows(noun) => Evt::SpoolRows(noun, Ok(Vec::new())),
        Req::SpoolMembers(of) => Evt::SpoolMembers(of, Ok(Vec::new())),
        // 剧本里没有 spool 一族的数据（上面两臂回空），这一臂照样要给出**非空**的
        // 确定性几何集：回空 Vec 会让仿真模式下的眼睛永远停在 `Unloaded`，点了看不出
        // 任何变化，整条显隐链路在演示模式下就测不出来。
        Req::SpoolGeometry(refno) => Evt::SpoolGeometry(refno, Ok(sim_spool_geometry())),
        Req::PanelRoom(refno) => Evt::PanelRoom(refno, Ok(None)),
        Req::RoomPanels(refno) => Evt::RoomPanels(refno, Ok(Vec::new())),
        // 同理，任何房间在剧本里都查不到。
        Req::RoomDetail { id, room } => Evt::RoomDetail {
            id,
            room,
            result: Ok(None),
        },
        // 剧本里没有房间，也就没有房间体。回空表：宿主据此说「不可用」，不装作截断过。
        Req::RoomVolume { epoch, room, .. } => Evt::RoomVolume {
            epoch,
            room,
            result: Ok(Vec::new()),
        },
        // 剧本里没有房间：浏览器打开就是一张空表。
        Req::RoomEditAccess(e,ids) => Evt::RoomEditAccess(e,ids,Err("演示数据只读".into())),
        Req::Assignment(j)=>Evt::Assignment(j.seq,Err("演示数据仅供查看".into())),
        Req::BrowserContents { epoch, row, .. } => Evt::BrowserContents {
            epoch,
            room: row.room,
            result: Err(anyhow::anyhow!("模拟数据没有房间明细")),
        },
        Req::BrowserReport { epoch, .. } => Evt::BrowserReport {
            epoch,
            result: Err(("模拟房间".into(), anyhow::anyhow!("模拟数据没有房间明细"))),
        },
        Req::RoomsOverview { epoch } => Evt::RoomsOverview { epoch, result: Ok(crate::room_catalog::from_store(Vec::new())) },
        Req::ResolveName(name) => {
            let result = engine.resolve_name(&name);
            Evt::ResolvedName(name, Ok(result))
        }
        Req::SearchElements { epoch, query } => {
            let (prefix, substring) = engine.search(&query, crate::data::SEARCH_LIMIT);
            Evt::SearchElements {
                epoch,
                query,
                prefix: Ok(prefix),
                substring: crate::search_index::SubstringHits::Hits(substring),
            }
        }
        // 剧本里索引永远就绪：语料就在内存里，没有建与开这回事。
        Req::CheckSearchIndex | Req::RebuildSearchIndex => Evt::SearchIndex(
            crate::search_index::SearchIndexState::Ready(engine.name_count()),
        ),
        Req::Ancestors(refno) => Evt::Ancestors(refno, Ok(engine.ancestors(refno))),
        // 剧本里的树就是全量元素表：在 nodes 里就是存在。不在就回 false，
        // 宿主那头按「目标不存在」处理，演示时能手动映射救回来。
        Req::VirtualHoleTargets { epoch, refnos } => Evt::VirtualHoleTargets {
            epoch,
            results: refnos
                .into_iter()
                .map(|refno| (refno, engine.tree.nodes.contains_key(&refno)))
                .collect(),
        },
        // 剧本里没有模型服务，生成不了。每个目标各回一句失败而不是装作做过了：
        // 那会让人以为演示模式动过库。
        Req::GenerateModels { epoch, refnos, .. } => Evt::ModelsGenerated {
            epoch,
            outcomes: refnos
                .into_iter()
                .map(|refno| {
                    (
                        refno,
                        Err(anyhow::anyhow!("演示模式没有模型服务，生成不了模型")),
                    )
                })
                .collect(),
        },
        // 同理，清理也清不了：没有模型服务就没有产物可删，照实回失败（清理模型计划 C1）。
        Req::CleanupModels { epoch, refnos, .. } => Evt::ModelsCleaned {
            epoch,
            outcomes: refnos
                .into_iter()
                .map(|refno| {
                    (
                        refno,
                        Err(anyhow::anyhow!("演示模式没有模型服务，清理不了模型产物")),
                    )
                })
                .collect(),
        },
        Req::ModelUpdatePreview { .. } => Evt::ModelUpdatePreview(Ok(engine.preview())),
        Req::ModelUpdateExecute {
            dbnums,
            from_wizard,
            ..
        } => Evt::ModelUpdateExecute {
            from_wizard,
            result: Ok(engine.execute(dbnums.as_deref())),
        },
        // 演示模式没有模型服务，库级探针也一样答不出——如实回失败，宿主按
        // 「不知道」放行，records 那一路照常裁决。
        Req::DbnumModelProbe { epoch, dbnum, .. } => Evt::DbnumModelProbe {
            epoch,
            dbnum,
            result: Err(anyhow::anyhow!(
                "演示模式没有模型服务，探不了 db{dbnum} 的模型"
            )),
        },
        // 演示剧本里还没有整库重建那一幕（重新计算计划 R5 补）：先如实说没有，
        // 别造一个假 task_id 让队列面板等一行永远不出现的任务。
        Req::ModelRebuild { dbnum, .. } => Evt::ModelRebuild {
            dbnum,
            result: Err(anyhow::anyhow!(
                "演示模式没有模型服务，重算不了 db{dbnum} 的模型"
            )),
        },
        Req::CleanupDbnumModel { epoch, dbnum, .. } => Evt::DbnumModelCleaned {
            epoch,
            dbnum,
            result: Err(anyhow::anyhow!(
                "演示模式没有模型服务，清理不了 db{dbnum} 的模型"
            )),
        },
        // 演示模式没有常驻房间模型可重建：如实回失败，不造一段假进度。
        Req::RebuildRooms { epoch, .. } => Evt::RoomsRebuilt {
            epoch,
            result: Err(anyhow::anyhow!("演示模式没有模型服务，重建不了房间")),
        },
        Req::GetWork {
            branches,
            reload_models,
        } => Evt::GetWork(Ok(engine.get_work(&branches, reload_models))),
        Req::QueuePoll { id, .. } => Evt::QueuePoll(id, Ok(engine.poll())),
        // 剧本没有历史可翻：空页、没有更早的。
        Req::OlderTasks { .. } => Evt::OlderTasks(Ok(plant_ui::task_queue::TaskList::default())),
        Req::IncrementWindows { check, .. } => Evt::IncrementWindows(
            check.id,
            Err(anyhow::anyhow!("模拟模式没有可比较的增量批次")),
        ),
        Req::IncrementView { query, .. } => Evt::IncrementView(
            query.id,
            Err(anyhow::anyhow!("模拟模式没有可比较的历史保存数据")),
        ),
        // 剧本没有元素级清单：空表。
        Req::TaskChanges { task_id, .. } => {
            Evt::TaskChanges(task_id, Ok(plant_ui::task_queue::TaskChanges::default()))
        }
        Req::QueueSetPaused { paused, .. } => {
            engine.set_paused(paused);
            Evt::QueueSetPaused(paused, Ok(()))
        }
        Req::RetryPendingUnit { root_refno, .. } => {
            let result = engine.retry_pending_unit(&root_refno);
            Evt::RetryPendingUnit(root_refno, result)
        }
        Req::DataPublish { request, .. } => Evt::DataPublish(
            request,
            Ok(crate::data_publish_api::SubmitResult {
                message: "模拟模式：已受理（未真正提交）".into(),
                login_url: None,
            }),
        ),
        Req::LookupDataPublishDeletions { .. } => Evt::DataPublishDeletions(Ok(Vec::new())),
        Req::PreviewDataPublish { epoch, .. } => Evt::DataPublishPreview(
            epoch,
            Ok(plant_ui::data_publish::PublishPreviewData::default()),
        ),
        Req::RoomCodePublish { .. } => {
            Evt::RoomCodePublish(Ok(crate::data_publish_api::SubmitResult {
                message: "模拟模式：已受理（未真正提交）".into(),
                login_url: None,
            }))
        }
        // 新入口「三维数据提资」：检查照剧本答，更新走同一个 execute（先落后的库、再需初始化的库），
        // 预览 / 查待删除 / 提交与旧入口一样是空结果与「未真正提交」。
        Req::DataHandover(req) => {
            use crate::data_handover::{Evt as Handover, Req as Ask};
            Evt::DataHandover(match req {
                Ask::Check { epoch, refnos, .. } => Handover::Check {
                    epoch,
                    outcome: engine.publish_check(&refnos),
                },
                Ask::Update {
                    epoch,
                    lagging,
                    needs_init,
                    ..
                } => {
                    let first = (!lagging.is_empty()).then(|| Ok(engine.execute(Some(&lagging))));
                    let second =
                        (!needs_init.is_empty()).then(|| Ok(engine.execute(Some(&needs_init))));
                    Handover::Update {
                        epoch,
                        lagging: first.map(|result| Box::new((lagging, result))),
                        needs_init: second.map(|result| Box::new((needs_init, result))),
                    }
                }
                Ask::Preview { epoch, .. } => Handover::Preview(
                    epoch,
                    Ok(plant_ui::data_publish::PublishPreviewData::default()),
                ),
                Ask::LookupDeletions { epoch, .. } => Handover::Deletions(epoch, Ok(Vec::new())),
                Ask::Publish { request, .. } => Handover::Published(
                    request,
                    Ok(crate::data_publish_api::SubmitResult {
                        message: "模拟模式：已受理（未真正提交）".into(),
                        login_url: None,
                    }),
                ),
            })
        }
        Req::CommandQuery {
            epoch,
            label,
            tool,
            arguments,
            ..
        } => Evt::CommandQuery {
            epoch,
            label,
            result: Ok(query_fixture(&tool, &arguments)),
        },
        // 剧本里没有模型服务，尺寸标注无从求解。说清楚是演示模式，不归「够不着、
        // 可重试」那一型——重试多少次都不会有。
        Req::PipeDimensions { epoch, refno } => Evt::PipeDimensions {
            epoch,
            refno,
            result: Err(crate::mbd_api::MbdError::Service {
                code: "sim".to_owned(),
                message: "演示模式没有模型服务，取不到尺寸标注".to_owned(),
            }),
        },
        // 房间树（plant3d-web「房间」页签移植）：剧本里摆一份小树供独立壳截图——两间有树的房 + 一间空房壳，
        // 两个专业，BRAN 单元带直段，一个单元与一组 noun 的叶子超上限未内联（展开时按 `unit=` / `other_noun=` 补）。
        Req::SpatialRooms { epoch } => Evt::SpatialRooms {
            epoch,
            result: Ok(spatial_rooms_fixture()),
        },
        Req::SpatialAlong { epoch, .. } => Evt::SpatialAlong { epoch, result:Err("演示数据不支持沿线自动测量".into()) },
        Req::Survey(request) => Evt::Survey(request.unavailable()),
        Req::SpatialMeasure { epoch, .. } => Evt::SpatialMeasure {
            epoch, result: Err("演示数据不支持净距精算，请连接模型服务".into()),
        },
        Req::SpatialRange { serial, .. } => Evt::SpatialRange {
            serial,
            result: Err("演示数据不支持空间查询，请连接模型服务".into()),
        },
        Req::DeploymentRoom { room, .. } => Evt::DeploymentRoom {
            room,
            result: Err("演示模式没有项目设计库，无法预览部署结果".into()),
        },
        Req::SpatialRoomTree { epoch, room, only } => {
            let result = spatial_room_tree_fixture(room, only.as_ref());
            Evt::SpatialRoomTree {
                epoch,
                room,
                only,
                result,
            }
        }
        // PBS 树（plant3d-web「PBS」页签移植，ADR-0037）：剧本里摆一棵小树（`pbs_api::sim`）供独立壳截图——
        // 逐层展开到构件、一个过 200 的大节点、一个取子层必失败的节点。
        Req::PbsRoots { epoch } => Evt::PbsRoots {
            epoch,
            result: Ok(crate::pbs_api::sim::roots()),
        },
        Req::PbsChildren { epoch, parent } => {
            let result = crate::pbs_api::sim::children(&parent);
            Evt::PbsChildren {
                epoch,
                parent,
                result,
            }
        }
        Req::PbsAncestors { epoch, refno } => Evt::PbsAncestors {
            epoch,
            refno,
            result: crate::pbs_api::sim::ancestors(refno),
        },
        Req::PbsRefnos { epoch, node } => {
            let result = crate::pbs_api::sim::refnos(&node);
            Evt::PbsRefnos {
                epoch,
                node,
                result,
            }
        }
        Req::PbsRebuild { epoch } => Evt::PbsRebuild {
            epoch,
            result: crate::pbs_api::sim::rebuild(),
        },
        Req::NodeDataIngestPreflight { epoch, .. } => Evt::NodeDataIngestPreflight {
            epoch,
            result: Ok(None),
        },
        Req::NodeDataIngestEnqueue { epoch, .. } => Evt::NodeDataIngestEnqueue {
            epoch,
            result: Ok(None),
        },
        Req::WritePreview(epoch, _) => Evt::WritePreview(epoch, Ok(())),
        Req::Pair(epoch, _, _) => Evt::Pair(epoch, Err(anyhow::anyhow!("演示环境不支持登录"))),
        Req::FetchCurrentUser { epoch, .. } => Evt::CurrentUser(epoch, Ok(None)),
        Req::FetchServiceVersions { .. } => Evt::ServiceVersions {
            backend_health: Ok(Health {
                version: "0.1.55".into(),
                build_id: "0.1.55+sim".into(),
                ..Default::default()
            }),
            data_service: Ok(crate::data_publish_api::DataServiceMeta {
                version: "0.2".into(),
            }),
        },
        Req::Models { .. } | Req::ModelScopes { .. } => {
            unreachable!("模型请求已在桥上路由到专用通道")
        }
    };
    let _ = evt_tx.send(evt);
}

/// 提资前检查的剧本：树上的节点各挂在一个剧本库上，凑齐「落后 / 已是最新 / 需初始化 / 已阻断」四种行：
/// `/SIM-SITE-A` 与 Z1 一支（含那根 BRAN）在 db7001，`/SIM-Z2` 在 db7002（都落后），`/SIM-PANEL-7` 在
/// db7003（已是最新），`/SIM-EQ-305` 在 db7006（需初始化），`/SIM-SITE-B` 在 db7004（文件回退）。不在表里的
/// 节点按「文件里已经没有这个元素」答。
fn sim_check_dbnum(refno: RefU64) -> Option<u32> {
    [
        (9001u64, 7001u32),
        (9101, 7001),
        (9201, 7001),
        (9301, 7001),
        (9202, 7001),
        (9102, 7002),
        (9203, 7003),
        (9204, 7006),
        (9002, 7004),
    ]
    .into_iter()
    .find(|(node, _)| RefU64::from(*node) == refno)
    .map(|(_, dbnum)| dbnum)
}

/// 剧本里的在册房间：两间有树、一间空房壳（`panel_count == 0`，树恒答不出）。清单故意乱序，
/// 界面按房间号自然序排（R12 < R101 < R102）。
fn spatial_rooms_fixture() -> plant_ui::room_tree::RoomsResponse {
    use plant_ui::room_tree::{RoomListItem, RoomsResponse};
    let room = |refno: &str, num: &str, name: Option<&str>, panels: usize| RoomListItem {
        refno: refno.into(),
        room_num: num.into(),
        name: name.map(str::to_owned),
        dbnum: Some(9001),
        panel_count: panels,
        panel_refnos: (0..panels).map(|i| format!("9001_{}", 700 + i)).collect(),
        member_count: None,
    };
    RoomsResponse {
        member_counts: None,
        status: "ready".into(),
        reason: None,
        definition_version: Some("sim-1".into()),
        rooms: vec![
            room("9001_502", "R102", Some("泵房"), 4),
            room("9001_503", "R12", Some("空房壳"), 0),
            room("9001_501", "R101", Some("控制室"), 6),
        ],
    }
}

/// 剧本里一间房的树；`only` 给了就只内联那一组的叶子（与服务端 `unit=` / `other_noun=` 同形）。
/// 不在剧本里的房回「没生成过面板模型」——跟服务端的 404 同一型。
fn spatial_room_tree_fixture(
    room: RefU64,
    only: Option<&plant_ui::room_tree::LeafSelector>,
) -> Result<plant_ui::room_tree::TreeResponse, crate::spatial_api::SpatialError> {
    use plant_ui::room_tree::{
        Aabb, LeafSelector, TreeLeaf, TreeOtherNoun, TreeOthers, TreeResponse, TreeRoom, TreeSpec,
        TreeTube, TreeUnit, TreeUnitType,
    };
    let leaf = |refno: &str, noun: &str, distance: f64| TreeLeaf {
        refno: refno.into(),
        noun: noun.into(),
        distance,
        shared_rooms: None,
    };
    let tube = |ordinal: u32,
                from: &str,
                to: &str,
                from_noun: &str,
                to_noun: &str,
                length: f64,
                invalid: bool| {
        TreeTube {
            ordinal,
            from: from.into(),
            to: to.into(),
            from_noun: from_noun.into(),
            to_noun: to_noun.into(),
            distance: 80.0 + ordinal as f64 * 10.0,
            length,
            aabb: Aabb {
                min: [0.0, 0.0, 0.0],
                max: [length, 100.0, 100.0],
            },
            invalid,
            shared_rooms: None,
        }
    };
    let wants_unit =
        |refno: &str| matches!(only, Some(LeafSelector::Unit(unit)) if unit.to_string() == refno);
    let wants_noun = |noun: &str| matches!(only, Some(LeafSelector::OtherNoun(n)) if n == noun);
    let full = only.is_none();
    let (refno, room_num, name, specs) = match room.to_string().as_str() {
        "9001_501" => {
            let b1_elements = vec![
                leaf("9001_1011", "ELBO", 250.0),
                leaf("9001_1012", "VALV", 1000.0),
                TreeLeaf {
                    shared_rooms: Some(2),
                    ..leaf("9001_1013", "FLAN", 1800.0)
                },
            ];
            let b1_tubes = vec![
                tube(0, "9001_1010", "9001_1011", "BRAN", "ELBO", 141.0, false),
                tube(1, "9001_1011", "9001_1012", "ELBO", "VALV", 2500.0, false),
                tube(2, "9001_1012", "9001_1013", "VALV", "FLAN", 320.0, true),
            ];
            // 第二条 BRAN 的叶子故意不内联：展开它时走 `unit=` 补叶子那条路。
            let b2_inline = full || wants_unit("9001_1020");
            let b2_elements = vec![
                leaf("9001_1021", "TEE", 90.0),
                leaf("9001_1022", "REDU", 640.0),
            ];
            let b2_tubes = vec![tube(
                0,
                "9001_1021",
                "9001_1022",
                "TEE",
                "REDU",
                870.0,
                false,
            )];
            // 面板故意给得多：单组就超过「加载模型」的 200 个确认阈值，演示确认框那条路。
            const PANE_COUNT: usize = 230;
            let pane_inline = wants_noun("PANE");
            let pane_elements: Vec<TreeLeaf> = (0..PANE_COUNT)
                .map(|i| leaf(&format!("9001_{}", 3000 + i), "PANE", 30.0 * (i + 1) as f64))
                .collect();
            (
                "9001_501",
                "R101",
                Some("控制室"),
                vec![
                    TreeSpec {
                        spec_value: 1,
                        count: 7,
                        tube_count: Some(4),
                        unit_types: vec![
                            TreeUnitType {
                                noun: "BRAN".into(),
                                count: 5,
                                tube_count: Some(4),
                                units: vec![
                                    TreeUnit {
                                        refno: "9001_1010".into(),
                                        noun: "BRAN".into(),
                                        name: Some("/SIM-P1/B1".into()),
                                        count: 3,
                                        tube_count: Some(3),
                                        min_distance: 250.0,
                                        elements: (full || wants_unit("9001_1010"))
                                            .then(|| b1_elements.clone()),
                                        tubes: (full || wants_unit("9001_1010"))
                                            .then(|| b1_tubes.clone()),
                                    },
                                    TreeUnit {
                                        refno: "9001_1020".into(),
                                        noun: "BRAN".into(),
                                        name: Some("/SIM-P1/B2".into()),
                                        count: 2,
                                        tube_count: Some(1),
                                        min_distance: 90.0,
                                        elements: b2_inline.then(|| b2_elements.clone()),
                                        tubes: b2_inline.then(|| b2_tubes.clone()),
                                    },
                                ],
                            },
                            TreeUnitType {
                                noun: "EQUI".into(),
                                count: 2,
                                tube_count: None,
                                units: vec![TreeUnit {
                                    refno: "9001_1030".into(),
                                    noun: "EQUI".into(),
                                    name: Some("/SIM-E1".into()),
                                    count: 2,
                                    tube_count: None,
                                    min_distance: 0.0,
                                    elements: full.then(|| {
                                        vec![
                                            leaf("9001_1031", "NOZZ", 0.0),
                                            leaf("9001_1032", "NOZZ", 120.0),
                                        ]
                                    }),
                                    tubes: None,
                                }],
                            },
                        ],
                        others: TreeOthers::default(),
                    },
                    TreeSpec {
                        spec_value: 6,
                        count: 3 + PANE_COUNT,
                        tube_count: None,
                        unit_types: Vec::new(),
                        others: TreeOthers {
                            count: 3 + PANE_COUNT,
                            by_noun: vec![
                                TreeOtherNoun {
                                    noun: "SCTN".into(),
                                    count: 3,
                                    min_distance: 410.0,
                                    elements: full.then(|| {
                                        vec![
                                            leaf("9001_1201", "SCTN", 410.0),
                                            leaf("9001_1202", "SCTN", 1500.0),
                                            leaf("9001_1203", "SCTN", 2000.0),
                                        ]
                                    }),
                                },
                                TreeOtherNoun {
                                    noun: "PANE".into(),
                                    count: PANE_COUNT,
                                    min_distance: 30.0,
                                    elements: pane_inline.then(|| pane_elements.clone()),
                                },
                            ],
                        },
                    },
                ],
            )
        }
        "9001_502" => {
            // 同一个 noun（PANE）在两个专业的「其他构件」下都未内联（2026-10-26 审核修正 ②）：展开任一组只该发一条
            // `other_noun=PANE`，回包里两组一起内联（与服务端同形），两行都要从「加载中…」回来。
            let pane_inline = wants_noun("PANE");
            let pane_group = |first: u32| TreeOtherNoun {
                noun: "PANE".into(),
                count: 2,
                min_distance: 40.0,
                elements: pane_inline.then(|| {
                    vec![
                        leaf(&format!("9001_{first}"), "PANE", 40.0),
                        leaf(&format!("9001_{}", first + 1), "PANE", 90.0),
                    ]
                }),
            };
            (
                "9001_502",
                "R102",
                Some("泵房"),
                vec![
                    TreeSpec {
                        spec_value: 1,
                        count: 1,
                        tube_count: Some(1),
                        unit_types: vec![TreeUnitType {
                            noun: "BRAN".into(),
                            count: 1,
                            tube_count: Some(1),
                            units: vec![TreeUnit {
                                refno: "9001_2010".into(),
                                noun: "BRAN".into(),
                                name: Some("/SIM-P2/B1".into()),
                                count: 1,
                                tube_count: Some(1),
                                min_distance: 60.0,
                                elements: Some(vec![leaf("9001_2011", "GASK", 60.0)]),
                                tubes: Some(vec![tube(
                                    0,
                                    "9001_2010",
                                    "9001_2011",
                                    "BRAN",
                                    "GASK",
                                    1200.0,
                                    false,
                                )]),
                            }],
                        }],
                        others: TreeOthers::default(),
                    },
                    TreeSpec {
                        spec_value: 5,
                        count: 2,
                        tube_count: None,
                        unit_types: Vec::new(),
                        others: TreeOthers {
                            count: 2,
                            by_noun: vec![pane_group(2501)],
                        },
                    },
                    TreeSpec {
                        spec_value: 6,
                        count: 2,
                        tube_count: None,
                        unit_types: Vec::new(),
                        others: TreeOthers {
                            count: 2,
                            by_noun: vec![pane_group(2601)],
                        },
                    },
                ],
            )
        }
        _ => {
            return Err(crate::spatial_api::SpatialError::RoomNotFound(format!(
                "剧本里没有 {room} 的面板模型"
            )));
        }
    };
    let leaf_count: usize = specs.iter().map(|spec| spec.count).sum();
    let inlined = match only {
        Some(LeafSelector::Unit(unit)) => Some(format!("unit:{unit}")),
        Some(LeafSelector::OtherNoun(noun)) => Some(format!("other_noun:{noun}")),
        None => None,
    };
    Ok(TreeResponse {
        tree_revision: None,
        match_revision: None,
        room_intersections: None,
        total_count: leaf_count,
        total_tube_count: Some(specs.iter().filter_map(|spec| spec.tube_count).sum()),
        tubes_truncated: false,
        // 剧本里的上限故意定得小：演示「叶子超上限、按组补取」那条路。
        leaves_inline: false,
        leaf_cap: 10,
        leaf_count,
        inlined,
        delivery_unit_types: vec!["BRAN".into(), "EQUI".into()],
        rooms: vec![TreeRoom {
            intersects_range: false,
            refno: refno.into(),
            room_num: room_num.into(),
            name: name.map(str::to_owned),
            count: leaf_count,
            tube_count: Some(specs.iter().filter_map(|spec| spec.tube_count).sum()),
            specs,
        }],
        warnings: Vec::new(),
    })
}

/// 房间树那根 BRAN `/SIM-P1/B1` 的 refno：它是剧本里唯一有三维记录的目标。
const SIM_TUBE_BRAN: &str = "9001_1010";

/// 剧本元素树里那根 BRAN（`/SIM-PIPE-101/B1`）的 refno 数值。
///
/// 与 [`SIM_TUBE_BRAN`] 不是同一个号：树是 `/SIM-SITE-A` 那套 `0_9xxx`，几何记录挂在
/// `9001_1010` 上。范围定位要把两者对上（见 `subtree_bounds`）。
const SIM_TREE_BRAN_ID: u64 = 9301;

/// 眼睛 / 范围查询（`ModelLoad::Scopes`）在剧本里的回答：只有房间树那根 BRAN `/SIM-P1/B1`（[`SIM_TUBE_BRAN`]）
/// 名下有三条直段记录——按 gen-model `/model/records` 的形状给（`generic = TUBI`、refno = BRAN、带 `tube` 身份，
/// 身份与 [`spatial_room_tree_fixture`] 的直段行一一对应），都标成「无效直段」好让视口零网格文件就画出虚线
/// 中心线；它的三个构件各回一条零实例记录（查过、没几何可画，眼睛停「未加载」而不走默认重新生成）。
/// 别的目标照旧空结果。记录用 JSON 写再经契约类型解——走的是与真服务同一条解析路。
pub fn model_scope_fixture(target: RefU64) -> crate::model_update_api::ModelRecords {
    // 直段沿世界 +X 铺：根的局部 Z 是管轴（绕 Y 转 90°），缩放 = (口径, 口径, 长度)，与真 TUBI 记录同形。
    let tube = |ordinal: u32, from: &str, to: &str, x: f64, length: f64| {
        serde_json::json!({
            "refno": SIM_TUBE_BRAN,
            "old_refno": null,
            "owner": SIM_TUBE_BRAN,
            "world_aabb": {"mins": [x, -30.0, -30.0], "maxs": [x + length, 30.0, 30.0]},
            "world_trans": {
                "translation": [x, 0.0, 0.0],
                "rotation": [
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2
                ],
                "scale": [60.0, 60.0, length]
            },
            "insts": [{"geo_hash": "", "is_tubi": true, "is_invalid_tubi": true}],
            "has_neg": false,
            "generic": "TUBI",
            "pts": null,
            "date": null,
            "tube": {"ordinal": ordinal, "from": from, "to": to}
        })
    };
    let element = |refno: &str, generic: &str, x: f64| {
        serde_json::json!({
            "refno": refno,
            "old_refno": null,
            "owner": SIM_TUBE_BRAN,
            "world_aabb": {"mins": [x - 100.0, -100.0, -100.0], "maxs": [x + 100.0, 100.0, 100.0]},
            "world_trans": {
                "translation": [x, 0.0, 0.0],
                "rotation": [0.0, 0.0, 0.0, 1.0],
                "scale": [1.0, 1.0, 1.0]
            },
            "insts": [],
            "has_neg": false,
            "generic": generic,
            "pts": null,
            "date": null
        })
    };
    let records: Vec<serde_json::Value> = match target.to_string().as_str() {
        // 三段首尾之间留着弯头 / 阀门的位置；长度与房间树直段行的 141 / 2500 / 320 mm 一致。
        SIM_TUBE_BRAN => vec![
            tube(0, "9001_1010", "9001_1011", 0.0, 141.0),
            tube(1, "9001_1011", "9001_1012", 400.0, 2500.0),
            tube(2, "9001_1012", "9001_1013", 3200.0, 320.0),
        ],
        "9001_1011" => vec![element("9001_1011", "ELBO", 270.0)],
        "9001_1012" => vec![element("9001_1012", "VALV", 3050.0)],
        "9001_1013" => vec![element("9001_1013", "FLAN", 3600.0)],
        _ => Vec::new(),
    };
    crate::model_update_api::ModelRecords {
        records: records
            .into_iter()
            .map(|value| {
                serde_json::from_value::<plant_ui::ModelRecord>(value)
                    .expect("剧本里的模型记录与 `/model/records` 的契约同形")
            })
            .collect(),
        sources: Vec::new(),
        requests: 0,
        bytes: 0,
        lines: Vec::new(),
    }
}

/// 剧本里一个 spool 名下的几何：**确定性、非空**，且刻意选房间树那根 BRAN 与它的三个
/// 构件（`9001_1010` / `1011` / `1012` / `1013`）——它们在 [`model_scope_fixture`] 里
/// 都有记录，所以仿真模式下点 spool 行的眼睛，三维里真的会跟着变。
///
/// 不回空 Vec：空集会让眼睛永远停在 `Unloaded`，点下去什么都不会发生，
/// 整条「翻译 → 登记 → 显隐 → 回执 → 重算」的链路在演示模式下就测不出来。
fn sim_spool_geometry() -> Vec<RefU64> {
    vec![
        RefU64::from_two_nums(9001, 1010),
        RefU64::from_two_nums(9001, 1011),
        RefU64::from_two_nums(9001, 1012),
        RefU64::from_two_nums(9001, 1013),
    ]
}

/// 范围定位在剧本里的答案：`target` 子树下已生成几何的并集盒。
///
/// 口径与真服务一致——自身 ∪ 后代，按 `model_scope_fixture` 给的 `world_aabb` 求并。
/// 剧本里只有那根 BRAN 名下有几何，所以它的 SITE / ZONE / PIPE 祖先也能定位；
/// 子树里一条记录都没有时返回 `None`，由调用方回 typed 查空（ADR-0030 D1：只查不生）。
fn subtree_bounds(engine: &Engine, target: RefU64) -> Option<crate::read_face::SubtreeBounds> {
    let mut under = vec![target];
    let mut cursor = 0;
    // 剧本树是有限深度的树，广度优先收齐后代即可。
    while cursor < under.len() {
        let node = under[cursor];
        cursor += 1;
        under.extend(
            engine
                .children(node)
                .into_iter()
                .map(|child| child.refno.refno()),
        );
    }
    let mut min_mm = [f32::INFINITY; 3];
    let mut max_mm = [f32::NEG_INFINITY; 3];
    let mut model_count = 0;
    for node in under {
        // 剧本里模型树与几何是两套 refno：树里唯一那根 BRAN（`0_9301`，`/SIM-PIPE-101/B1`）
        // 名下挂着 [`SIM_TUBE_BRAN`] 的三段直段。真实项目里两者是同一个 refno，这里补一层
        // 映射，免得演示模式下对着画面上明明有的管子报查空。按 refno 认而不是按 noun 认：
        // 将来剧本再加一根 BRAN，按 noun 认会把这三段直段算两遍、新 BRAN 也会拿到这根管子。
        let geometry_target = match engine.tree.nodes.get(&node) {
            Some(tree_node)
                if tree_node.noun == "BRAN" && node == RefU64::from(SIM_TREE_BRAN_ID) =>
            {
                SIM_TUBE_BRAN.parse().unwrap_or(node)
            }
            _ => node,
        };
        for record in model_scope_fixture(geometry_target).records {
            // 零实例的记录在真服务里也不算「可渲染几何」，与 `store.rs` 的过滤同口径。
            if record.insts.is_empty() {
                continue;
            }
            let aabb = record.world_aabb;
            let mins = [aabb.mins.x, aabb.mins.y, aabb.mins.z];
            let maxs = [aabb.maxs.x, aabb.maxs.y, aabb.maxs.z];
            if (0..3).any(|i| !mins[i].is_finite() || !maxs[i].is_finite() || mins[i] > maxs[i]) {
                continue;
            }
            for axis in 0..3 {
                min_mm[axis] = min_mm[axis].min(mins[axis]);
                max_mm[axis] = max_mm[axis].max(maxs[axis]);
            }
            model_count += 1;
        }
    }
    (model_count > 0).then_some(crate::read_face::SubtreeBounds {
        min_mm,
        max_mm,
        model_count,
    })
}

/// 收口批次的分步账（与 gen-model `task_registry` 的 steps[] 同形）：段名与比例照抄 2026-10-23
/// 实测的一条 654→655 批次，失败批次的收尾段 `ok = false`。只为增量记录页的阶段耗时条有东西可画。
fn sim_steps(state: &str) -> Vec<TaskStep> {
    let step = |name: &str, ms: u64, ok: bool| TaskStep {
        name: name.into(),
        at: None,
        ms,
        ok,
    };
    let failed = state == "failed";
    let mut steps = vec![
        step("data_parse", 24, true),
        step("write_marker", 16, true),
        step("identity_check", 16, true),
        step("resolve_window", 36, true),
        step("collect_window", 202, true),
        step("stage_apply", 806, true),
        step("dependency_index", 40, true),
        step("dependency_closure", 648, true),
    ];
    if !failed {
        steps.push(step("model_generate", 395, true));
        steps.push(step("ref0_snapshot", 3, true));
    }
    steps.push(step("durable_pending", 0, true));
    steps.push(step("task_end", 35, !failed));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把一帧里画出来的所有文字按绘制顺序收成一串（与 `task_queue` 的取证测试同一做法）。
    fn collect_text(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(text) => {
                out.push_str(text.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text(shape, out);
                }
            }
            _ => {}
        }
    }

    /// 剧本推进到「某一库的批次已终态」，再把队列面板真画一帧，返回画出来的全部文字。
    ///
    /// 不用 `pump` 等真时间：`APPLY_MS` + 每个单元 `UNIT_MS` 加起来十秒，测试里没必要
    /// 等。批次状态是本模块的私有字段，测试直接把它摆到 `Finished`——渲染层看到的东西
    /// 与跑完之后一模一样。
    ///
    /// 一帧只摆目标库那一行：三种凭证形态的断言里有「不含某字样」，混在一起就分不清
    /// 是谁没画。
    fn painted_terminal(dbnum: u32) -> String {
        let mut engine = Engine::new(ServiceMode::Legacy);
        engine.execute(None);
        engine.batches.retain(|batch| batch.dbnum == dbnum);
        assert_eq!(engine.batches.len(), 1, "db{dbnum} 应当入队");

        let now = Utc::now();
        for batch in &mut engine.batches {
            batch.started_at = Some(now - Duration::seconds(30));
            batch.finished_at = Some(now);
            batch.units_done = batch.units.len() as u32;
            // 有失败单元的库（db7002）照实走 partial——终态行说的是它自己的结局。
            batch.state = if batch.units.iter().any(|unit| unit.fail.is_some()) {
                "partial"
            } else {
                "succeeded"
            };
            batch.stage = Stage::Finished;
        }
        let task_id = engine.batches[0].task_id.clone();
        let poll = engine.poll();
        let info = engine.ready_info();

        let mut vm = plant_ui::task_queue::Vm::new(plant_ui::settings::ReadFaceKind::Service);
        vm.project = info.project.clone();
        vm.mdb = info.mdb.clone();
        vm.namespace = info.ns.clone();
        vm.queue = poll.queue;
        vm.tasks = poll.tasks;
        vm.health = poll.health;
        vm.dbnums = poll.dbnums;
        vm.pending = poll.pending;
        vm.loaded = true;

        // 默认筛选只留有活的行、终态行默认收起——两条都得先摆平才验得到明细。
        let mut state = plant_ui::task_queue::State::new(plant_ui::task_queue::Filter::All);
        state.toggle(&task_id);

        let ctx = egui::Context::default();
        let t = plant_ui::style::theme_tokens::current();
        let d = plant_ui::style::tokens::Density::Standard;
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1600.0, 1000.0));
        let mut cmds = Vec::new();
        let mut text = String::new();
        // 头一帧字体还没加载，`ui.label` 落成空 galley；连跑三帧再取文字。
        for _ in 0..3 {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            });
            egui::Area::new(egui::Id::unique("sim-queue-render"))
                .fixed_pos(screen.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(screen.size());
                    ui.set_max_size(screen.size());
                    plant_ui::task_queue::show(ui, &t, d, &vm, &mut state, false, &mut cmds);
                });
            let mut output = ctx.end_pass();
            // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
            output.textures_delta.clear();
            text.clear();
            for clipped in &output.shapes {
                collect_text(&clipped.shape, &mut text);
            }
        }
        text
    }

    /// 剧本自己得先满足契约（VAL-SIM-002 的前置）：三种凭证形态各一个库、两枚根数各
    /// 有一个非零值。这条不依赖渲染，先把夹具钉住。
    #[test]
    fn the_script_offers_three_credential_shapes_and_two_root_counts() {
        let dbs = script();
        let normal: Vec<_> = dbs
            .iter()
            .filter(|db| {
                db.credential_advance.as_ref().is_some_and(|a| {
                    a.requested > 0 && a.advanced == a.requested && a.degraded.is_none()
                })
            })
            .map(|db| db.dbnum)
            .collect();
        assert_eq!(normal, vec![7001], "正常前移只该有一个库");

        let degraded: Vec<_> = dbs
            .iter()
            .filter(|db| {
                db.credential_advance
                    .as_ref()
                    .is_some_and(|a| a.degraded.is_some() && a.advanced == 0)
            })
            .map(|db| db.dbnum)
            .collect();
        assert_eq!(degraded, vec![7002], "退化只该有一个库");

        // 缺席：得有个真的会跑出终态行、又不给这一格的库（首次导入 db7006）。
        let absent: Vec<_> = dbs
            .iter()
            .filter(|db| db.credential_advance.is_none() && db.runnable())
            .map(|db| db.dbnum)
            .collect();
        assert!(absent.contains(&7006), "缺席形态要有会跑的库：{absent:?}");

        assert!(
            dbs.iter()
                .any(|db| db.verdict.and_then(|v| v.caught_up).is_some_and(|n| n > 0)),
            "至少要有一个库给出非零的已追平根数"
        );
        assert!(
            dbs.iter()
                .any(|db| db.verdict.and_then(|v| v.lazy).is_some_and(|n| n > 0)),
            "至少要有一个库给出非零的尚未生成根数"
        );
    }

    /// 三种凭证形态在真画出来的帧里逐字成立（VAL-SIM-001 / 002 的渲染取证）：
    /// db7001 画正常前移、db7002 只画退化句、db7006 一个「凭证前移」字样都没有。
    #[test]
    fn sim_paints_the_three_credential_advance_shapes() {
        let normal = painted_terminal(7001);
        assert!(
            normal.contains("凭证前移 12/12 根（免了重生成）"),
            "正常前移那一行没画出来：{normal}"
        );
        assert!(!normal.contains("凭证前移退化"), "退化句不该出现：{normal}");
        assert!(normal.contains("已应用"), "批次终态行照常：{normal}");

        let degraded = painted_terminal(7002);
        assert!(
            degraded.contains("凭证前移退化：candidates_ratio_above_threshold（全部根按过期重算）"),
            "退化那一行没画出来：{degraded}"
        );
        assert!(!degraded.contains("免了重生成"), "正常句不许出现：{degraded}");
        assert!(!degraded.contains("凭证前移 0/0"), "不许画成 0/0 根：{degraded}");

        let absent = painted_terminal(7006);
        assert!(
            !absent.contains("凭证前移"),
            "缺席时不许出现这行：{absent}"
        );
        // 其余明细段落照常——缺席只丢这一格，不许把整块明细连坐掉。
        assert!(
            absent.contains("2 / 2 个交付单元已生成"),
            "单元计数照常：{absent}"
        );
    }

    /// 判决明细的两枚根数在真画出来的帧里逐字成立（VAL-SIM-001）：db7001 的
    /// 「已追平 8 根」在「模型水位在 … 那次保存」之后；db7002 的「3 根尚未生成」
    /// 出现且不把它画成落后。
    #[test]
    fn sim_paints_the_caught_up_and_lazy_root_counts() {
        let lagging = painted_terminal(7001);
        assert!(lagging.contains("已追平 8 根"), "追平那句没画：{lagging}");
        let at = lagging.find("模型水位在").expect("水位时刻那一句");
        let caught = lagging.find("已追平 8 根").expect("追平那一句");
        assert!(at < caught, "分句顺序错了：{lagging}");

        let neutral = painted_terminal(7002);
        assert!(
            neutral.contains("3 根尚未生成"),
            "未生成那句没画：{neutral}"
        );
        assert!(
            neutral.contains("模型水位不判"),
            "不判仍是中性态：{neutral}"
        );
        assert!(!neutral.contains("已追平"), "这一库没给追平根数：{neutral}");
    }

    /// 剧本里的范围定位按真服务同口径算子树：那根 BRAN 有几何，它的 SITE / ZONE /
    /// PIPE 祖先因此也能定位——不能因为「剧本没写生成」就一律回查空，那样演示模式
    /// 下 F 键会对着画面上明明有的模型说「范围内没有已生成的模型」。
    #[test]
    fn sim_subtree_bounds_cover_the_ancestors_of_the_only_geometric_branch() {
        let mut engine = Engine::new(ServiceMode::Legacy);
        let (tx, rx) = std::sync::mpsc::channel();

        // 四层级各问一次：SITE 根、它下面的 ZONE、ZONE 下的 PIPE、以及那根 BRAN。
        for (epoch, target) in [
            (7, RefU64::from(9001)),
            (8, RefU64::from(9101)),
            (9, RefU64::from(9201)),
            (10, RefU64::from(SIM_TREE_BRAN_ID)),
        ] {
            handle(
                &mut engine,
                crate::data::Req::SubtreeBounds { epoch, target },
                &tx,
            );
            match rx.try_recv() {
                Ok(Evt::SubtreeBounds {
                    epoch: echoed,
                    target: echoed_target,
                    result: Ok(bounds),
                }) => {
                    assert_eq!((echoed, echoed_target), (epoch, target));
                    assert_eq!(bounds.model_count, 3, "BRAN 名下三段直段：{target}");
                    assert_eq!(bounds.min_mm, [0.0, -30.0, -30.0], "{target}");
                    assert_eq!(bounds.max_mm, [3520.0, 30.0, 30.0], "{target}");
                }
                Ok(Evt::SubtreeBounds { result, .. }) => {
                    panic!("{target} 应能定位到那三段直段，实际 {result:?}")
                }
                Ok(_) => panic!("{target}：期望 SubtreeBounds 回包，实际是别的 Evt"),
                Err(error) => panic!("{target}：没收到回包：{error}"),
            }
        }
    }

    /// 剧本模式下「范围内没有已生成的模型」是查空，不是失败：宿主用
    /// [`crate::read_face::is_no_renderable_geometry`] 分流，落 INFO 提示而不是
    /// ERROR「范围定位失败」（ADR-0030 D1）。用 anyhow 拼字符串时 code 会是
    /// internal，这条分流就走不到，所以这里钉住 typed 回包。
    #[test]
    fn sim_subtree_bounds_is_a_typed_empty_scope() {
        let mut engine = Engine::new(ServiceMode::Legacy);
        let (tx, rx) = std::sync::mpsc::channel();
        // 第二个 SITE 底下一条几何都没有。
        let target = RefU64::from(9002);

        handle(
            &mut engine,
            crate::data::Req::SubtreeBounds { epoch: 7, target },
            &tx,
        );

        match rx.try_recv() {
            Ok(Evt::SubtreeBounds {
                epoch,
                target: echoed,
                result: Err(error),
            }) => {
                assert_eq!((epoch, echoed), (7, target));
                assert!(
                    crate::read_face::is_no_renderable_geometry(&error),
                    "剧本查空必须是 typed 的 NoRenderableGeometry，实际 {error:#}"
                );
            }
            Ok(Evt::SubtreeBounds { .. }) => {
                panic!("SubtreeBounds 回了 Ok，空 SITE 下不该有几何")
            }
            Ok(_) => panic!("期望 SubtreeBounds 回包，实际是别的 Evt"),
            Err(error) => panic!("没收到回包：{error}"),
        }
    }

    /// 剧本里的直段记录与房间树的直段行是同一套身份：逐段眼睛靠它们对上。构件回零实例记录，别的目标空。
    #[test]
    fn sim_tube_records_match_the_room_tree_tubes() {
        use plant_ui::room_tree::TreeResponse;

        let bran = RefU64::from_two_nums(9001, 1010);
        let loaded = model_scope_fixture(bran);
        assert_eq!(loaded.records.len(), 3);
        assert!(loaded.records.iter().all(|record| {
            record.generic == "TUBI"
                && record.refno.refno() == bran
                && record.insts.len() == 1
                && record.insts[0].is_invalid_tubi
        }));
        let scene_keys: Vec<(u32, String, String)> = loaded
            .records
            .iter()
            .map(|record| {
                let tube = record.tube.as_ref().unwrap();
                (tube.ordinal, tube.from.clone(), tube.to.clone())
            })
            .collect();

        let tree: TreeResponse =
            spatial_room_tree_fixture(RefU64::from_two_nums(9001, 501), None).unwrap();
        let tree_keys: Vec<(u32, String, String)> = tree.rooms[0].specs[0].unit_types[0].units[0]
            .tubes
            .as_ref()
            .unwrap()
            .iter()
            .map(|tube| (tube.ordinal, tube.from.clone(), tube.to.clone()))
            .collect();
        assert_eq!(scene_keys, tree_keys);

        let elbo = model_scope_fixture(RefU64::from_two_nums(9001, 1011));
        assert_eq!(elbo.records.len(), 1);
        assert!(elbo.records[0].insts.is_empty() && elbo.records[0].tube.is_none());
        assert!(
            model_scope_fixture(RefU64::from_two_nums(9001, 501))
                .records
                .is_empty()
        );
    }

    /// `PLANT_UI_SIM=1` 下 spool → 几何必须有剧本：回**非空**的确定性几何集，
    /// 且 refno 原样带回。回空 Vec 会让仿真模式下的眼睛永远停在 `Unloaded`，
    /// 点下去什么都不会发生，整条显隐链路就测不出来了（VAL-IPC-001 / VAL-IPC-002）。
    #[test]
    fn sim_spool_geometry_is_non_empty_and_echoes_the_refno() {
        let mut engine = Engine::new(ServiceMode::Legacy);
        let (tx, rx) = std::sync::mpsc::channel();
        let spool = RefU64::from_two_nums(2013287639, 1000);

        handle(&mut engine, crate::data::Req::SpoolGeometry(spool), &tx);

        match rx.try_recv() {
            Ok(Evt::SpoolGeometry(echoed, Ok(geos))) => {
                assert_eq!(echoed, spool, "refno 必须原样带回，晚到的旧结果才认得出来");
                assert!(!geos.is_empty(), "仿真剧本不能回空几何集：{geos:?}");
                assert_eq!(geos, sim_spool_geometry(), "同一请求要给同一份确定性结果");
                // 这些 refno 在剧本的模型记录里都有东西：眼睛点下去三维真的会动。
                assert!(
                    geos.iter()
                        .all(|geo| !model_scope_fixture(*geo).records.is_empty()),
                    "剧本几何必须在模型记录里有落点：{geos:?}"
                );
            }
            Ok(_) => panic!("期望 SpoolGeometry 回包，实际是别的 Evt"),
            Err(error) => panic!("没收到回包：{error}"),
        }
    }
}
