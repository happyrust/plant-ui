//! 任务队列 dock 视图（画板 S12 常态 / S12-B 暂停·重建·断线，行由组件 `C/QueueRow` 铺）。
//!
//! 一行是一个数据批次。手动与自动两条来源合流于同一条队列、先进先出，执行进度
//! 整体从模型更新向导的第三步迁到这里（`docs/adr/0011`）：向导是人主动发起、用完
//! 就关，队列是一直在跑、你希望余光能扫到的东西。
//!
//! **界面上每个数字都要指得到契约字段或本地算得出的量，指不到就不摆。**
//! 逐项出处见 `design/QUEUE-FIELD-MAP.md`，那张表是本视图的验收基准。
//!
//! 本模块放在顶层而不是 `workbench/` 下，与 `model_update` 同源：那一层按模块注释
//! 是「输入 &WorkbenchVm、输出 Vec<Cmd>」的纯绘制，而这里要连契约类型一起管。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Local};
use egui::{
    Align, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Ui, pos2, vec2,
};
use egui_phosphor::regular as ph;
use serde::Deserialize;

use crate::Cmd;
use crate::model_update::{
    BatchStatus, ChangeBreakdown, Enqueued, Feed, FileAnomaly, PendingModelUnit, Preview,
    ProgressEvent, RowState, UnitResult, UnitStatus,
};
use crate::settings::ReadFaceKind;
use crate::style::group_number as group;
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Status, Tokens, radius};
use crate::style::widgets;

/// 数据批次任务。`manual_update` 那个 kind 随心脏改造退役，不再产生新行。
pub const KIND_DATA_BATCH: &str = "data_batch";
/// 数据阶段之后的持久模型工作消费者。它会因新数据让位，`yielded` 是终态而不是失败。
pub const KIND_MODEL_DRAIN: &str = "model_drain";
/// 房间归属重算轮。它与 dbnum 列表平级，不挂在任何 dbnum 行下（ADR-0011）。
pub const KIND_ROOM_RECALC: &str = "room_recalc";
/// 人工触发的指定 dbnum 整库模型重建（gen-model `task_registry.rs` `TASK_KIND_MODEL_REBUILD`，
/// `POST /api/v1/dbnums/{dbnum}/model/rebuild` 排出来的那一行）。创建即 `running`，没有 `queued`；
/// 同库重复请求回同一个 `task_id`。2026-09-10 重新计算计划 R1。
pub const KIND_MODEL_REBUILD: &str = "model_rebuild";
/// 整库房间重算（gen-model 2026-10-24：启动对齐 / 「重新生成房间」逐库那一轮，每库一行）。
/// 不是退役的 `room_recalc`：那是随批走的房间轮，这是一次性整库重写；队列泳道不认它，增量记录页认。
pub const KIND_ROOM_REBUILD: &str = "room_rebuild";

// ================================================================ 契约

/// `GET /api/v1/queue`。行按队列序返回、运行中在前——FIFO 意味着**列表按入队序
/// 返回就够了**，「排在第几位」不需要新字段。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct QueueSnapshot {
    pub paused: bool,
    #[serde(default)]
    pub rows: Vec<QueueRow>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct QueueRow {
    pub task_id: String,
    pub dbnum: u32,
    #[serde(default)]
    pub db_type: String,
    /// `queued` | `running`。终态行不在队列里，它们从任务表来。
    pub state: String,
    pub start_sesno: i32,
    pub end_sesno: i32,
}

/// `GET /api/v1/tasks`。服务端按创建时间倒序给最近若干条，且**有上限**
/// （`limit` 钳到 200），所以它只当「计时与历史」的来源；排队行以队列快照为准，
/// 那一份不封顶。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TaskList {
    #[serde(default)]
    pub tasks: Vec<TaskEntry>,
    /// 这一页之后还有更早的（gen-model 2026-10-24：终态行落盘，`?before=` 往回翻）。老服务端不给 = false。
    #[serde(default)]
    pub has_more: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TaskEntry {
    pub task_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub project: String,
    /// **入队时刻**，不是开跑时刻——「已排」与「已用」是两个起点。
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub dbnum: Option<u32>,
    #[serde(default)]
    pub db_type: Option<String>,
    #[serde(default)]
    pub start_sesno: Option<i32>,
    #[serde(default)]
    pub end_sesno: Option<i32>,
    /// 保存窗口两端那两条保存在 E3D 里的**写入时刻**（RFC3339）。
    ///
    /// 「保存窗口」列显示的是这一对，序号只留作执行边界（ADR-0019）。服务端保证
    /// 它与 `end_sesno` 同生共死——并入推高右端时一起刷新、冻结点重扫时一起改写，
    /// 端点对不上时干脆不贴。所以拿到 `None` 是**正常态**：整格留空，
    /// **不许回落成 sesno**。
    #[serde(default)]
    pub start_sesno_time: Option<String>,
    #[serde(default)]
    pub end_sesno_time: Option<String>,
    #[serde(default)]
    pub units_done: Option<u32>,
    #[serde(default)]
    pub total_units: Option<u32>,
    /// 数据段的入库进度（gen-model Spec 041 FR-060）：只有整库解析保存那一路写。老服务端没有这一格，
    /// 缺席就整格不画。
    #[serde(default, deserialize_with = "lenient")]
    pub data_progress: Option<DataProgress>,
    #[serde(default)]
    pub events_seen: u64,
    /// 房间轮的 `{panels, elements, dead_letters}`；数据批次没有这一格。
    #[serde(default, deserialize_with = "lenient")]
    pub detail: Option<RoomCounts>,
    /// 终态结果；queued / running 时缺席。
    #[serde(default, deserialize_with = "lenient")]
    pub result: Option<crate::model_update::Outcome>,
    /// 有界分步账（gen-model `task_registry` ISSUE-025）：每次阶段切换结算上一步、收尾结算最后
    /// 一步。老服务端不发；新服务端账为空时也不发（`skip_serializing_if`），所以缺席是常态，
    /// 整格不画——不许画成「0 ms」。
    #[serde(default, deserialize_with = "lenient")]
    pub steps: Option<Vec<TaskStep>>,
    /// 补排链（gen-model 2026-10-24）：本行是没收口的失败批次时，重新覆盖了它的窗口的后继数据批次。
    /// 服务端只在自己排出后继时写；老服务端没有这格，增量记录页那时才按窗口推。
    #[serde(default)]
    pub superseded_by: Option<String>,
    /// 反向：本行入队 / 扩窗时覆盖掉的失败批次。
    #[serde(default)]
    pub supersedes: Vec<String>,
    /// 元素级变化清单的条数（gen-model 2026-10-24 W3）：有就画「变化清单（N）」入口，清单本身按需取
    /// `GET /tasks/{id}/changes`。老服务端 / 非数据批次没有这格，不画。
    #[serde(default)]
    pub changes_total: Option<u32>,
}

/// 数据段的入库进度：已确认写进库的元素数 / 冻结点那一刻要写的元素数（与 gen-model
/// `task_registry::DataProgress` 同形）。`total` 缺席 = 分母还没有（索引没读完），界面只写已存多少、
/// 不画进度条。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct DataProgress {
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub total: Option<u64>,
}

/// 一批的元素级变化清单（`GET /tasks/{id}/changes`，gen-model 2026-10-24 W3）。字段全宽容：服务端只给事实，
/// 缺席的格这边不补。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TaskChanges {
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub dbnum: Option<u32>,
    /// 账本上的不同元素数；`items` 被服务端封顶截过时 `truncated`。
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub next_cursor: Option<usize>,
    #[serde(default)]
    pub items: Vec<ElementChange>,
}

/// 清单里的一条：一个元素这一窗怎么了。`op` 是服务端的稳定英文值（added / deleted / type_changed / reparented /
/// members_changed / modified / opaque / unresolved），认不出的原样显示。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ElementChange {
    #[serde(default)]
    pub refno: String,
    #[serde(default)]
    pub noun: String,
    #[serde(default)]
    pub op: String,
    #[serde(default)]
    pub attrs: Vec<String>,
    /// 折进了哪个生成根；服务端折不到就缺席。
    #[serde(default)]
    pub root_refno: Option<String>,
    /// `rolled_up` / `no_model` / `unresolved`。
    #[serde(default)]
    pub disposition: Option<String>,
    /// `metadata_only` / `unread_attribute` / `cache_stamp`。
    #[serde(default)]
    pub no_model_reason: Option<String>,
    #[serde(default)]
    pub details: Vec<String>,
    #[serde(default)]
    pub placement_only: bool,
}

/// 一条任务的变化清单在界面里的状态（按需取，取回来就留着）。
#[derive(Debug, Clone)]
pub enum ChangesState {
    Loading,
    Loaded(TaskChanges),
    Failed(String),
}

/// 分步账的一行（与 gen-model `task_registry::TaskStep` 同形）：阶段的稳定英文值、进入时刻
/// （RFC3339）、占用毫秒、是否正常走完。终态结算那一步的 `ok` 按终态定，失败批次最后一步为 false。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TaskStep {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub ok: bool,
}

/// `result` / `detail` 按 kind 承载不同形状（数据批次的终态摘要、房间轮的
/// `{done,total}`、absorbed 收口……），这两格解不动只丢**这一格**，不许把整条
/// `/tasks` 响应连坐掉——一条毒行冻住整个队列面板，比少一格明细贵得多。
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

impl TaskEntry {
    pub fn terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "succeeded" | "partial" | "failed" | "yielded"
        )
    }

    /// 本批次里没能生成出来的交付单元。终态摘要给得出，不必等持久表。
    fn failed_units(&self) -> Vec<&crate::model_update::UnitResult> {
        self.result
            .iter()
            .flat_map(|o| o.units.iter())
            .filter(|u| u.status == UnitStatus::Failed)
            .collect()
    }
}

/// 房间轮任务详情。按 action 分开计数，死信是已达重试上限、自动路径不会再碰的那些。
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct RoomCounts {
    #[serde(default)]
    pub panels: usize,
    #[serde(default)]
    pub elements: usize,
    #[serde(default)]
    pub dead_letters: usize,
}

/// 数据批次的终态摘要就是 [`crate::model_update::Outcome`]：那个类型改成单数
/// `batch` 之后，两边已经是同一个形状，没有理由维护两份。

/// `GET /api/v1/health`。三个字段各撑一句界面上的话：`started_at` 撑「队列是重建的」，
/// `room_incremental` 撑「房间增量没开」，`queue_paused` 是暂停横幅的兜底来源。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Health {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub build_id: String,
    #[serde(default)]
    pub e3d_model_build_id: String,
    #[serde(default)]
    pub e3d_io_build_id: String,
    #[serde(default)]
    pub e3d_attlib_build_id: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub mdb: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub sync_live: bool,
    /// `read-through` means watermarks are intentionally not advanced and the
    /// database is only a compatibility cache.
    #[serde(default)]
    pub data_face: String,
    #[serde(default)]
    pub read_through: ReadThroughHealth,
    #[serde(default)]
    pub core: ServiceSectionHealth,
    #[serde(default)]
    pub mirror: ServiceSectionHealth,
    #[serde(default)]
    pub features: FeatureHealth,
    #[serde(default)]
    pub started_at: String,
    /// 房间增量开不开（gen-model `/health.room_incremental`）。它只管增量链，
    /// 启动全量重建与人工重建不看它。
    ///
    /// 它接替 2026-08-07 退役的 `gen_spatial_tree`——那个键 `/health` 从此不发，
    /// 继续读它就是永远读到 serde 默认 false，泳道会对着正在跑的房间轮说「没开」。
    /// **缺键按 true**：老服务端不给这个键，而它在服务端的默认值本来就是开。
    #[serde(default = "yes")]
    pub room_incremental: bool,
    #[serde(default)]
    pub queue_paused: bool,
    /// `None` 有两种来路，界面上必须分得开：老服务端压根不给这个键；或者服务端以
    /// direct 形态运行、根本没起 worker（gen-model `handlers.rs` 在 direct 下回 `null`）。
    /// 靠 [`Health::data_read_mode`] 区分。
    #[serde(default)]
    pub worker_alive: Option<bool>,
    #[serde(default)]
    pub worker_idle_secs: Option<u64>,
    /// `"direct"` = gen-model 以 e3d-io 直读形态运行（gen-model ADR-053）：树与模型
    /// 从库文件按需读，旧增量 watcher / worker 默认**不启动**——预览照常可用，
    /// 执行请求会入队却没人出队。老服务端不给这个键 → `None`，视同 `"db"`。
    #[serde(default)]
    pub data_read_mode: Option<String>,
    /// 本项目此刻生效的最小交付单元名词表（默认 `[BRAN, HANG, SUPPO, EQUI]`，
    /// 项目配置可整体替换或扩充）。只作展示：客户端不再按它归根（ADR-0030 D2 起
    /// 解根全在服务端）。老服务端不给这个键，解出来是空表。
    #[serde(default)]
    pub delivery_unit_types: Vec<String>,
    /// 目录版本核对的最近一次结果（gen-model `/health.catalogue_reconcile`）。老服务端
    /// 不给这个键 → `None`，整条横幅不画。
    #[serde(default)]
    pub catalogue_reconcile: Option<CatalogueReconcile>,
    /// gen-model `/health.room_build`：常驻房间参照模型的生命周期与构建进度
    /// （`resident`）。老服务端没这一格 → `None` → 「等房间参照模型」只画 spinner。
    #[serde(default)]
    pub room_build: Option<RoomBuildHealth>,
    /// gen-model `/health.capabilities`：只加不改的能力协商块（spec §4.1）。老服务端没有整块
    /// → 每格 `None`，按「没声明」处理。
    #[serde(default)]
    pub capabilities: HealthCapabilities,
    /// gen-model `/health.pbs`：PBS 树的重建状态与最近一次回执（ADR-0037）。老服务端没有整块 → `None`。
    #[serde(default, deserialize_with = "lenient")]
    pub pbs: Option<PbsHealth>,
}

/// `/health.pbs`：PBS 树当前是否在重建，以及最近一次重建回执的抬头（用于跨端感知重建、缓存版本失效与空树原因说明）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PbsHealth {
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "lenient")]
    pub reinit: Option<PbsReinitHealth>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PbsTableCounts {
    #[serde(default)]
    pub pbs: Option<u64>,
    #[serde(default)]
    pub edges: Option<u64>,
    #[serde(default)]
    pub major: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PbsStageCount {
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub added: PbsTableCounts,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PbsReinitHealth {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub counts: Option<PbsTableCounts>,
    #[serde(default)]
    pub stage_counts: Vec<PbsStageCount>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub failed_stage: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub integrity: Option<PbsIntegrityHealth>,
}

impl PbsReinitHealth {
    pub fn stage_label(stage: &str) -> &str {
        match stage {
            "clear" => "清理旧表",
            "major-code" => "专业码",
            "fixed-node" => "固定骨架",
            "room-node" => "房间节点",
            "room-major-node" => "房间专业",
            "element-node" => "构件挂接",
            "done" => "完成",
            other => other,
        }
    }

    pub fn stage_ordinal(stage: &str) -> Option<(u8, u8)> {
        match stage {
            "clear" => Some((1, 6)),
            "major-code" => Some((2, 6)),
            "fixed-node" => Some((3, 6)),
            "room-node" => Some((4, 6)),
            "room-major-node" => Some((5, 6)),
            "element-node" => Some((6, 6)),
            _ => None,
        }
    }

    /// 重建进行中的实时阶段与已落定段计数摘要。
    pub fn running_progress_detail(&self) -> String {
        let mut lines = Vec::new();
        let stage = self.stage.trim();
        if !stage.is_empty() {
            let label = Self::stage_label(stage);
            match Self::stage_ordinal(stage) {
                Some((idx, total)) => {
                    lines.push(format!("当前阶段：{label}（第 {idx}/{total} 段）"))
                }
                None => lines.push(format!("当前阶段：{label}")),
            }
        }
        let settled: Vec<String> = self
            .stage_counts
            .iter()
            .filter_map(|sc| {
                let label = Self::stage_label(&sc.stage);
                let count = if sc.stage == "major-code" {
                    sc.added.major
                } else {
                    sc.added.pbs
                };
                count.map(|n| format!("{label} +{n}"))
            })
            .collect();
        if !settled.is_empty() {
            lines.push(format!("已完成：{}", settled.join(" · ")));
        }
        lines.push("服务端先清后建，完成后自动取回；也可以点「重试」现在就问一次".to_owned());
        lines.join("\n")
    }

    /// 就绪态顶部的回执告警摘要与完整悬停说明（整树核对异常 + 重建回执 `warnings`）。
    pub fn health_banner(&self) -> Option<(String, String)> {
        let mut headlines = Vec::new();
        let mut details = Vec::new();
        if let Some(integrity) = &self.integrity {
            let unreachable = integrity.elements.saturating_sub(integrity.reachable);
            if unreachable > 0 || integrity.dangling_edges > 0 {
                let msg = format!(
                    "整树核对：{unreachable} 个构件未挂到根，悬空边 {} 条",
                    integrity.dangling_edges
                );
                headlines.push(msg.clone());
                details.push(msg);
            }
        }
        if !self.warnings.is_empty() {
            headlines.push(format!("上次重建告警 {} 条", self.warnings.len()));
            for warning in &self.warnings {
                details.push(format!("• {warning}"));
            }
        }
        if headlines.is_empty() {
            return None;
        }
        if let Some(nodes) = self.counts.as_ref().and_then(|c| c.pbs) {
            details.insert(0, format!("最近一次重建回执：共 {nodes} 个节点"));
        }
        Some((headlines.join(" · "), details.join("\n")))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PbsIntegrityHealth {
    #[serde(default)]
    pub elements: u64,
    #[serde(default)]
    pub reachable: u64,
    #[serde(default)]
    pub dangling_edges: u64,
}

/// 前端使用的服务能力，未声明或格式不符时退回兼容路径。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct HealthCapabilities {
    #[serde(default, deserialize_with = "lenient_bool")]
    pub branch_structure_clearance: Option<bool>,
    /// 批量形 `model/records` 一发最多带几个根（spec §4.5.2）。没声明、`null`、不是整数
    /// → `None` = 这个后端不打包。字面值宽松：一个声明格写坏了不该让整份 `/health` 解析失败。
    #[serde(default, deserialize_with = "lenient_u64")]
    pub model_records_batch_max_roots: Option<u64>,
    #[serde(default, deserialize_with = "lenient_u64")]
    pub colour_facts_max_keys: Option<u64>,
    #[serde(default)]
    pub colour_facts_version: Option<u32>,
    /// PMB1 网格批读的键数上限。旧服务没有这一项。
    #[serde(default, deserialize_with = "lenient_u64")]
    pub mesh_batch_max_keys: Option<u64>,
    #[serde(default)]
    pub mesh_batch_lod_version: Option<u32>,
    #[serde(default)]
    pub scene_manifest_version: Option<u32>,
    /// 独立 3D 线框端点 `POST /api/v1/model/lines` 是否可用（2026-11-27 全链路线框计划 D2/D3）。
    /// 老后端缺此格或非布尔 → `None`（客户端自动跳过，不报错）。
    #[serde(default, deserialize_with = "lenient_bool")]
    pub model_lines: Option<bool>,
}

/// 只认布尔；别的（字符串、数字、`null`、对象）一律 `None`，不报错。
fn lenient_bool<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Bool(bool),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Raw::deserialize(deserializer)? {
        Raw::Bool(flag) => Some(flag),
        Raw::Other(_) => None,
    })
}

/// 只认非负整数；别的（字符串、小数、`null`、对象）一律 `None`，不报错。
fn lenient_u64<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Number(u64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Raw::deserialize(deserializer)? {
        Raw::Number(n) => Some(n),
        Raw::Other(_) => None,
    })
}

/// `/health.room_build`：房间面的一格。界面只读 `resident`（常驻参照模型）；
/// `bootstrap` / `parked` 的用例不在这条路上，不进类型。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RoomBuildHealth {
    #[serde(default)]
    pub resident: Option<ResidentHealth>,
}

/// `/health.room_build.resident`：`status` 是 `ResidentLifecycle` 的 serde tag
/// （`disabled` / `unsupported` / `loading` / `ready` / `degraded` / `blocked`），
/// `progress` 是构建进度——`loading` 期间实时前进，翻篇后留最后一帧。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ResidentHealth {
    #[serde(default)]
    pub status: String,
    /// `loading` 期间的阶段字面（`spatial-tree` / `source-snapshot` / `mesh-warm`）。
    #[serde(default)]
    pub phase: Option<String>,
    /// `blocked` 的原因清单；界面展开「为什么建死」用第一条。
    #[serde(default)]
    pub problems: Vec<String>,
    /// 构建进度快照。本次加载之前的版本没这个键 → `None`。
    #[serde(default)]
    pub progress: Option<ResidentProgress>,
}

/// `/health.room_build.resident.progress`：三段各一对 done/total——
/// `source-snapshot` 数 MDB 设计库文件，`mesh-warm` 数唯一网格键，
/// `edge-recompute` 数「重新生成房间」收尾段里重算完房间边的库数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ResidentProgress {
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub files_done: usize,
    #[serde(default)]
    pub files_total: usize,
    #[serde(default)]
    pub meshes_done: usize,
    #[serde(default)]
    pub meshes_total: usize,
    #[serde(default)]
    pub meshes_failed: usize,
    #[serde(default)]
    pub dbnums_done: usize,
    #[serde(default)]
    pub dbnums_total: usize,
}

/// [`Health::room_incremental`] 的缺省方向。`#[serde(default)]` 的 bool 是 false，
/// 而这个键缺席只说明「服务端没提」——它的服务端默认值是开，缺键按关会把整条
/// 泳道错杀成「没开」。
fn yes() -> bool {
    true
}

/// `/health.catalogue_reconcile`：CATA 库文件前移之后，哪些已发布的根还落在旧目录上。
///
/// 目录库不进数据批次，队列里永远没有它们的行——目录改了之后模型为什么在重算，
/// 这一格是界面上唯一说得出来的地方。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CatalogueReconcile {
    /// `startup` / `periodic` / `sweep` / `requested`。
    #[serde(default)]
    pub trigger: String,
    #[serde(default)]
    pub at: String,
    /// 目录确实前移了，但反查没跑成（该目录库没有引用表、表读不了、或超了安全阈）：
    /// 服务端按「宁多算不漏算」把该库的**全部**依赖根判过期（gen-model d-635 / d-665）。
    #[serde(default)]
    pub catalogue_cascade_degraded: bool,
    /// 已前移、且有已发布的根还落在旧目录上的 CATA 库。与上一格是两件事：
    /// 精确反查成功的库也在这里。
    #[serde(default)]
    pub stale_catalogue_dbnums: Vec<u32>,
    /// 记在案、却在当前 MDB 里读不到最新会话的 CATA 库数。这是**不知道**，不是「已确认过期」。
    #[serde(default)]
    pub unreadable_catalogue_dbnums: usize,
}

impl CatalogueReconcile {
    /// 退化那一句。只在 `catalogue_cascade_degraded` 为真时说得出口——精确命中时
    /// 目录前移是常态，不值得占一条横幅。
    pub fn degraded_line(&self) -> Option<String> {
        if !self.catalogue_cascade_degraded {
            return None;
        }
        let which = if self.stale_catalogue_dbnums.is_empty() {
            String::new()
        } else {
            format!(
                "（{}）",
                self.stale_catalogue_dbnums
                    .iter()
                    .map(|dbnum| format!("db{dbnum}"))
                    .collect::<Vec<_>>()
                    .join("、")
            )
        };
        Some(format!(
            "目录库已前移，但反查没能点名受影响的根{which}：服务端按「宁多算不漏算」\
             把这些目录库的全部依赖根判过期重算。不是错误——这一轮的模型工作会比精确命中时多。"
        ))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServiceSectionHealth {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub last_error: Option<String>,
    /// 只有 mirror 段使用：真实 Surreal 地址，或 gen-model `store_mode=mem` 时的 `embedded:mem`。
    #[serde(default)]
    pub endpoint: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FeatureHealth {
    #[serde(default)]
    pub room: ServiceSectionHealth,
    #[serde(default)]
    pub history: ServiceSectionHealth,
    #[serde(default)]
    pub operations: ServiceSectionHealth,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReadThroughHealth {
    #[serde(default)]
    pub queue_depth: usize,
    #[serde(default)]
    pub succeeded: u64,
    #[serde(default)]
    pub failed: u64,
    #[serde(default)]
    pub degraded_reason: Option<String>,
}

/// `GET /api/v1/update/pending-units`。走持久表，**不依赖任务历史**——一个库
/// 欠着几个单元这件事，跨重启也答得出来。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PendingUnits {
    #[serde(default)]
    pub units: Vec<PendingModelUnit>,
}

/// `GET /api/v1/dbnums` 的一行。
///
/// 阻断与排除的库**压根不入队**，队列里没有它们的行——而阻断恰恰是「这个库的水位
/// 为什么一直不动」的唯一解释。自动同步常开时更要命：人可能从不点预览，一个库
/// 可以默默阻断好几周。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DbnumStatus {
    pub dbnum: u32,
    #[serde(default)]
    pub db_type: String,
    /// 库文件名（`ams7997_0001`）。没有 SITE 可说的行（读透形态的范围行）用它当身份。
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub cache_epoch: u64,
    #[serde(default)]
    pub cached_pe_rows: u64,
    /// 数据水位：该库已应用到的会话号（`0` = 从未导入，需初始化）。服务端一直给，
    /// 取回工作旁那行「数据水位落后 N 次保存」从这里算（原先直读 SurrealDB 水位表，
    /// 零解析库那张表是空的）。界面上一律说「保存」不说会话号（ADR-0019）。
    #[serde(default)]
    pub applied_sesno: i32,
    /// 文件此刻自报的最新会话号。与 `applied_sesno` 的差就是数据水位落后文件的保存次数。
    #[serde(default)]
    pub file_latest_sesno: i32,
    /// 服务端的登记判定：登记过且有权威水位。与 `applied_sesno > 0` 同义，取这一份。
    #[serde(default)]
    pub initialized: bool,
    #[serde(default)]
    pub anomaly: Option<FileAnomaly>,
    /// 不入队、不应用，水位不动。五种异常里**只有路径迁移不阻断**。
    #[serde(default)]
    pub blocked: bool,
    /// 压根不在本期执行范围：类型不对，或者不在当前 MDB 声明的 DESI 名单里
    /// （ADR-0013 之后范围由 MDB 定，`manual_db_nums` 那份手写名单已经退役）。
    /// 与阻断**不是一回事**，界面上不许合成一行：混起来会把「出事了」讲成「本来就不跑」。
    #[serde(default)]
    pub excluded: bool,
    /// 当前 MDB **声明了**这个库，但当前项目目录里没有它的文件。
    ///
    /// 与 `excluded` 恰好相反的意思，所以第三档必须单独有。缺省 false 是有意的：
    /// 老服务端只给两档，那时候这些库压根不出现在 `/dbnums` 里——少一行比顶着
    /// 一句反话出现好。
    #[serde(default)]
    pub not_in_project: bool,
    /// 这个库的模型现在该从哪儿读（gen-model spec §4.12）：`database` = rocksdb 为准；
    /// `memory` = 初始化中 / 读透 / 水位未建立，由 API 从进程内投影供数。
    ///
    /// 老服务端不给这一格，认不出的字面值也归 `None`：**整格不画**，不许猜成「数据库」——
    /// 那句话的意思是「重启后还在」，猜错了人会以为一批只活在内存里的模型已经落库。
    #[serde(default, deserialize_with = "lenient")]
    pub model_source: Option<ModelSource>,
    /// `memory` 的理由（`initialization_publishing` / `data_watermark_unestablished` /
    /// `read-through`）；`database` 时为空。只用来把「内存」那两个字说得更具体。
    #[serde(default)]
    pub model_source_reason: Option<String>,
    /// 模型水位（gen-model ADR-060 / C2 判决列）：该库模型已算到的会话号。老服务端不给 → `None`。
    #[serde(default)]
    pub model_sesno: Option<i32>,
    #[serde(default)]
    pub model_sesno_time: Option<String>,
    /// 三态判决 `in_sync | lagging | not_judged`（gen-model `dbnum_consistency`）。判据只在
    /// 服务端一处，客户端只消费；`not_judged` 是**中性态**（读透形态 / 水位未建立 / 没有生成根），
    /// 不许画成落后（d-594 Q4）。老服务端不给 → `None`，整格不画。
    #[serde(default)]
    pub model_verdict: Option<String>,
    #[serde(default)]
    pub model_verdict_reason: Option<String>,
    /// 正在追赶的生成根数（`RootQuadrants.chasing`）。`verdict_label()` 用它说
    /// 「追赶中 N 根」——**那一句不进明细**，明细只补下面两枚。
    #[serde(default)]
    pub model_chasing_roots: Option<u32>,
    /// 已追平的生成根数（`RootQuadrants.caught_up`）：这批根已经跟上了数据水位。
    /// 明细里说「已追平 N 根」。老服务端不给 → `None`，那半句整句不画。
    #[serde(default)]
    pub model_caught_up_roots: Option<u32>,
    /// 尚未生成的生成根数（`RootQuadrants.lazy`，契约里可为 `null`）：它们还排着，
    /// 模型水位越过不去。明细里说「N 根尚未生成」。缺席 → 整句不画。
    #[serde(default)]
    pub model_lazy_roots: Option<u32>,
    #[serde(default)]
    pub model_dead_roots: Option<u32>,
}

/// 库一致性判决三态（gen-model ADR-060 / C2 `dbnum_consistency`）：模型水位对数据水位。
/// 判据只在服务端一处，客户端只认字面、不拿 `model_sesno` / `applied_sesno` 自己比。
/// `NotJudged` 是**中性态**（读透形态 / 数据水位未建立 / 没有生成根），不是落后、不是告警
/// （d-594 Q4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    InSync,
    Lagging,
    NotJudged,
}

impl Verdict {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "in_sync" => Some(Self::InSync),
            "lagging" => Some(Self::Lagging),
            "not_judged" => Some(Self::NotJudged),
            _ => None,
        }
    }
}

impl DbnumStatus {
    /// 服务端给的判决；认不出的字面值与缺席都是 `None`，整格不画。
    pub fn verdict(&self) -> Option<Verdict> {
        self.model_verdict.as_deref().and_then(Verdict::parse)
    }

    /// 判决那一格给人看的一句，按两枚水位说话（CONTEXT.md「水位」）：模型水位对数据水位。
    /// `None` = 服务端没给，整格不画。`not_judged` 说「不判」并带理由，不说「落后」。
    pub fn verdict_label(&self) -> Option<String> {
        let verdict = self.model_verdict.as_deref()?.trim();
        Some(match verdict {
            "in_sync" => "模型水位已追平数据水位".to_owned(),
            "lagging" => match self.model_chasing_roots {
                Some(n) if n > 0 => format!("模型水位落后于数据水位 · 追赶中 {n} 根"),
                _ => "模型水位落后于数据水位".to_owned(),
            },
            "not_judged" => format!(
                "模型水位不判（{}）",
                match self.model_verdict_reason.as_deref() {
                    Some("read-through") => "读透形态，数据水位不建立、没有可比的两端",
                    Some("data_watermark_unestablished") => "数据水位尚未建立",
                    Some("no_generation_roots") => "没有生成根",
                    Some(other) if !other.is_empty() => other,
                    _ => "原因未给",
                }
            ),
            other => format!("模型水位：{other}"),
        })
    }

    /// 明细里跟在判决后面的那半句：模型水位停在哪一次保存（E3D 写入时刻，ADR-0019），
    /// 几根已追平、几根尚未生成、几根已放弃。说得出哪格就说哪格，都说不出就 `None`。
    ///
    /// 分句顺序固定（architecture §4）：水位时刻 → 已追平 → 尚未生成 → 已放弃，用 ` · `
    /// 连接。「追赶中 N 根」**不在这里**——它已经在 `verdict_label()` 里，重复一遍等于同一件事
    /// 在两处各说一次。每枚根数都是 `Option`：老服务端不给就整句不画，绝不把缺省的 0 画成
    /// 「已追平 0 根」（ADR-0027）。
    pub fn verdict_note(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(at) = self.model_sesno_time.as_deref().map(e3d_time) {
            parts.push(format!("模型水位在 {at} 那次保存"));
        }
        // 追平与未生成都是服务端判出来的根数，客户端只消费字面值（不拿两枚 sesno 自己比）。
        // 为 0 时不画：0 根已追平不是一条消息，服务端真判 0 也不该占半句。
        if let Some(caught_up) = self.model_caught_up_roots.filter(|n| *n > 0) {
            parts.push(format!("已追平 {caught_up} 根"));
        }
        if let Some(lazy) = self.model_lazy_roots.filter(|n| *n > 0) {
            parts.push(format!("{lazy} 根尚未生成"));
        }
        // 只说事实，不指路：重试这件事将来不再由队列面板提供（gen-model 2026-09-08
        // 起失败根只留痕、不排队），而「模型水位越不过它们」在两种服务端上都成立。
        if let Some(dead) = self.model_dead_roots.filter(|n| *n > 0) {
            parts.push(format!("{dead} 根已放弃，模型水位不会越过它们"));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// 库行「提前执行」此刻该长什么样（09-08 计划 D1 A / 5.1，2026-09-09 D2–D8 拍板后 U2）。
///
/// 判据与文案在**按下之前**就说完——今天这几句都要等回执才知道。六档互斥，
/// 顺序即优先级：范围（排除 / 够不着）→ 阻断 → 队列里已有它的活 → 两枚水位。
#[derive(Debug, Clone, PartialEq)]
pub enum EarlyRun {
    /// 排除 / 够不着：它本来就不在本期执行范围里，这一格不画（D1 表末行）。
    Hidden,
    /// 阻断：按钮灰，悬停给阻断原因原文（含出路，与 S2-E 同一段文案）。
    Blocked(String),
    /// 该库已有任务排着：按钮灰，「已在队列第 N 位，提前执行不会插队」。
    InQueue(Option<usize>),
    /// 该库的任务正在跑：按钮灰，「正在执行中」。
    Running,
    /// `applied == file_latest`：按钮灰，「文件没有新保存，无可执行」。
    UpToDate,
    /// 其余：可点。粗版气泡的材料随判据一起备好（5.1：粗版说得出的每一格
    /// 都有出处，说不出的整格不画——房间段就属于说不出的）。
    Ready(EarlyRunPlan),
}

/// 粗版气泡的材料：只用 `/dbnums` 已有的字段，不走全范围预览那条重查询。
#[derive(Debug, Clone, PartialEq)]
pub struct EarlyRunPlan {
    pub dbnum: u32,
    pub applied: i32,
    pub latest: i32,
    /// 落后的保存次数（`latest − applied`）。首次导入时没有「落后几次」可数，恒 0。
    pub saves: i32,
    /// 尚无数据水位（`initialized == false`）：这一下排的是首次导入，整库建立基线。
    /// 「落后 N 次保存」在它身上是整库会话数，不许那么说（CONTEXT.md「需初始化」）。
    pub first_import: bool,
    /// 模型段那一行「落后约 M 根」的 M（服务端判的 `model_chasing_roots`）。
    /// 没有或为 0 就整行不画——粗版不猜。
    pub chasing_roots: Option<u32>,
}

impl EarlyRunPlan {
    /// 气泡数据段那一行。首次导入不说「落后 N 次保存」，说它真正要干的事。
    pub fn data_line(&self) -> String {
        if self.first_import {
            "数据 · 尚无数据水位——首次导入，整库建立基线".to_owned()
        } else {
            format!(
                "数据 · 已应用 {} → 文件最新 {}（{} 次保存）",
                group(self.applied as i64),
                group(self.latest as i64),
                self.saves
            )
        }
    }

    /// 气泡模型段那一行；说不出就 `None`，整行不画。
    pub fn model_line(&self) -> Option<String> {
        self.chasing_roots
            .map(|n| format!("模型 · 落后约 {n} 根（服务端判）"))
    }
}

/// 这个库此刻在队列里的活。由绘制层从行表收一份索引传进来——判据只看
/// 「这个库有没有活」，不看「这一行是什么」：终态历史行旁边那枚按钮也要
/// 认得出同库还排着一条新的。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActiveTask {
    Running,
    /// 排队中（含断线的 `Unknown`：不知道它开没开始，就当它还占着队列，
    /// 绝不能因为断线就把「再排一次」放行成重复入队）。
    Queued(Option<usize>),
}

/// 「提前执行」的判据（09-08 计划 5.1 那张表，逐行对应）。
pub fn early_run(db: &DbnumStatus, active: Option<ActiveTask>) -> EarlyRun {
    if db.excluded || db.not_in_project {
        return EarlyRun::Hidden;
    }
    if db.blocked {
        return EarlyRun::Blocked(
            db.anomaly
                .as_ref()
                .map(|anomaly| anomaly.to_string())
                .unwrap_or_else(|| "阻断，原因未随契约给出".to_owned()),
        );
    }
    match active {
        Some(ActiveTask::Running) => return EarlyRun::Running,
        Some(ActiveTask::Queued(position)) => return EarlyRun::InQueue(position),
        None => {}
    }
    if !db.initialized {
        return EarlyRun::Ready(EarlyRunPlan {
            dbnum: db.dbnum,
            applied: db.applied_sesno,
            latest: db.file_latest_sesno,
            saves: 0,
            first_import: true,
            chasing_roots: db.model_chasing_roots.filter(|n| *n > 0),
        });
    }
    let saves = db.file_latest_sesno - db.applied_sesno;
    if saves <= 0 {
        return EarlyRun::UpToDate;
    }
    EarlyRun::Ready(EarlyRunPlan {
        dbnum: db.dbnum,
        applied: db.applied_sesno,
        latest: db.file_latest_sesno,
        saves,
        first_import: false,
        chasing_roots: db.model_chasing_roots.filter(|n| *n > 0),
    })
}

/// 库行「重算模型（整库）」的七态判据（2026-09-10 重新计算计划 D3）。
///
/// 与 [`early_run`] 吃同一份材料（`/dbnums` 的一行），差在三格：**文件没有新保存不灰**——
/// 它正是为「数据没变、模型要重算」而设，与「提前执行」互补；**排着的数据任务不灰**——
/// rebuild 与数据 Task 是两个 Task，服务端同库串行；**同库在飞的 rebuild 才灰**——再排只会
/// 回同一个 `task_id`，不重复排。
#[derive(Debug, Clone, PartialEq)]
pub enum ModelRebuild {
    /// 排除 / 够不着：不在本期执行范围，这一格不画。
    Hidden,
    /// 阻断：灰，悬停给阻断原因原文。文件回退那种交给数据面的重建批次，模型不单独重算。
    Blocked(String),
    /// 尚无数据水位：没有数据就没有模型可重算，先在手动更新向导里首次导入——重算不替初始化。
    NeedsInit,
    /// 同库已有在飞的整库重建：灰，「回同一个 Task，不重复排」。
    Rebuilding { task_id: String },
    /// 其余：可点。悬停气泡的材料随判据备好，说不出的整行不画。
    Ready(ModelRebuildPlan),
}

/// 「重算模型（整库）」悬停气泡的材料：只用 `/dbnums` 已有的字段，不预估根数——
/// 应重算根数以回执 `expected_roots` 为准（服务端开工时才数得出）。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRebuildPlan {
    pub dbnum: u32,
    pub applied: i32,
    /// 「还在赶」的根（服务端判）。有就说一句：这次重算会把它们也包进去。
    pub chasing_roots: Option<u32>,
    /// 「已放弃」的根（服务端判）。有就说一句：重算会再试它们一次。
    pub dead_roots: Option<u32>,
}

impl ModelRebuildPlan {
    /// 气泡正文，逐行。第一行永远有；后两行说不出就不画。
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "把该库全部生成根投进模型队列重算（数据水位 {} 不动，模型水位随收尾前移）",
            group(self.applied as i64)
        )];
        if let Some(n) = self.chasing_roots {
            lines.push(format!("{n} 根还在赶，这次重算会把它们也包进去"));
        }
        if let Some(n) = self.dead_roots {
            lines.push(format!("{n} 根已放弃，重算会再试它们一次"));
        }
        lines.push(
            "重建期间该库的按需生成回 409，三维视图会等它跑完 · 不插队、不改本期执行范围"
                .to_owned(),
        );
        lines
    }
}

/// 「重算模型（整库）」的判据（重新计算计划 §四 D3 前半）。`active_rebuild` 是同库此刻
/// 在飞的 `model_rebuild` 任务号（[`Vm::active_model_rebuild`]）。
pub fn model_rebuild(db: &DbnumStatus, active_rebuild: Option<&str>) -> ModelRebuild {
    if db.excluded || db.not_in_project {
        return ModelRebuild::Hidden;
    }
    if db.blocked {
        return ModelRebuild::Blocked(
            db.anomaly
                .as_ref()
                .map(|anomaly| anomaly.to_string())
                .unwrap_or_else(|| "阻断，原因未随契约给出".to_owned()),
        );
    }
    if let Some(task_id) = active_rebuild {
        return ModelRebuild::Rebuilding {
            task_id: task_id.to_owned(),
        };
    }
    if !db.initialized {
        return ModelRebuild::NeedsInit;
    }
    ModelRebuild::Ready(ModelRebuildPlan {
        dbnum: db.dbnum,
        applied: db.applied_sesno,
        chasing_roots: db.model_chasing_roots.filter(|n| *n > 0),
        dead_roots: db.model_dead_roots.filter(|n| *n > 0),
    })
}

/// 库行「清理模型（整库）」的五档（2026-10-10 清理模型计划 E1）。
///
/// 材料只吃 `/dbnums` 一行，加上同库在飞的整库重建、同库排队或运行中的数据任务。
/// 破坏性，所以可点之后还要过确认框，这里只决定这一枚画不画、灰不灰。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelCleanup {
    /// 排除 / 够不着：不画。
    Hidden,
    /// 阻断：灰，悬停给原因原文。
    Blocked(String),
    /// 尚未初始化：没有模型可清。
    NeedsInit,
    /// 同库有整库重建或数据任务在跑：灰，「等它跑完」。
    Busy { task_id: String },
    /// 本机已经有一趟重新生成或清理在跑。灰，悬停与宿主那句 INFO 同一句。
    LocalBusy,
    /// 可点。按下只打开确认框。
    Ready(u32),
}

/// `active_rebuild` / `active_data_task` 是同库此刻在飞的任务号（[`Vm::active_model_rebuild`] /
/// [`Vm::active_data_task`]）。未初始化先于「在忙」：没有数据就没有模型可清。
pub fn model_cleanup(
    db: &DbnumStatus,
    active_rebuild: Option<&str>,
    active_data_task: Option<&str>,
    client_busy: bool,
) -> ModelCleanup {
    if db.excluded || db.not_in_project {
        return ModelCleanup::Hidden;
    }
    if db.blocked {
        return ModelCleanup::Blocked(
            db.anomaly
                .as_ref()
                .map(|anomaly| anomaly.to_string())
                .unwrap_or_else(|| "阻断，原因未随契约给出".to_owned()),
        );
    }
    if !db.initialized {
        return ModelCleanup::NeedsInit;
    }
    if let Some(task_id) = active_rebuild.or(active_data_task) {
        return ModelCleanup::Busy {
            task_id: task_id.to_owned(),
        };
    }
    if client_busy {
        return ModelCleanup::LocalBusy;
    }
    ModelCleanup::Ready(db.dbnum)
}

/// RFC3339 → 「MM-DD HH:MM」（本地时区），与 `model_update::e3d_time` 同一口径：
/// 语义是 E3D 会话写入时刻，解不动就原样返回。
fn e3d_time(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| rfc3339.to_owned())
}

/// 一个库的模型取数源（gen-model spec §4.12 `model_source`）。判据只在服务端一处
/// （`model_read_route`），客户端**只消费**：不拿 `applied_sesno` / `initialized` 自己拼——
/// 那会把「谁初始化过」的判断复制到第二处，两处一旦不一致，同一个库两页记录就混了源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelSource {
    /// 进程内投影：初始化发布 run 还在飞、基线没落、或读透形态。活不过服务端重启。
    Memory,
    /// rocksdb 为准。
    Database,
}

impl ModelSource {
    /// `/model/records` 回执里 `source` 那一格的字面值（老字段，两个值一直没变）。
    pub fn from_records_label(label: &str) -> Option<Self> {
        match label {
            "model-memory" => Some(Self::Memory),
            "model-database" => Some(Self::Database),
            _ => None,
        }
    }

    /// WS `model_source_changed` 与 `/dbnums` 用的字面值。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "memory" => Some(Self::Memory),
            "database" => Some(Self::Database),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Database => "database",
        }
    }

    /// 库行上并排那一格的文字。`memory` 按理由再说一层：「初始化中」是人最关心的那一种
    /// ——它意味着现在看到的模型是 API 现算的，翻面之后同一版会从 rocksdb 读出来。
    pub fn label(self, reason: Option<&str>) -> String {
        match self {
            Self::Database => "模型来源：数据库".to_owned(),
            Self::Memory => match reason {
                Some("initialization_publishing") => "模型来源：内存（初始化中）".to_owned(),
                Some("data_watermark_unestablished") => "模型来源：内存（未初始化）".to_owned(),
                Some("read-through") => "模型来源：内存（读透）".to_owned(),
                _ => "模型来源：内存".to_owned(),
            },
        }
    }

    /// 行内紧凑标记用的两个字，完整句子在悬停与明细里。
    pub fn short(self) -> &'static str {
        match self {
            Self::Memory => "内存",
            Self::Database => "数据库",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DbnumReport {
    #[serde(default)]
    pub data_face: String,
    #[serde(default)]
    pub dbnums: Vec<DbnumStatus>,
}

/// 取回工作旁那行提示的材料：本期执行范围内**两枚水位**各落后文件多少（CONTEXT.md「水位」：
/// 数据水位 = `applied_sesno`，模型水位 = gen-model ADR-060 的 `model_sesno`，都以文件最新那次
/// 保存为基准；界面按水位说话，不说「待应用 / pending」——2026-09-08 用户口径）。
///
/// 三个数分开给，不许相加：「需初始化」的库尚无数据水位，`file_latest − applied` 在它身上是
/// 整库的会话数而不是「落后的保存」，加进去数字就是假的；而它又确实会跑，绝不能显示成
/// 「无变化」（CONTEXT.md「需初始化」）。模型水位那一枚由服务端判，不拿两个会话号自己比。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WatermarkLag {
    /// 已建立数据水位的 DESI 库里，文件比数据水位多出来的保存次数之和。
    pub data_behind: u32,
    /// 范围内尚无数据水位（从未导入）的 DESI 库数。
    pub data_unestablished: usize,
    /// 范围内服务端判「模型水位落后于数据水位」（`model_verdict = lagging`）的库数
    /// （gen-model ADR-060 / C2）。**只数 `lagging`**：`not_judged` 是中性态、`in_sync` 无事，
    /// 老服务端不给判决时恒 0。
    pub model_lagging: usize,
}

impl WatermarkLag {
    /// 有没有值得提示的东西。三个数都是 0 那一行整个不画。
    pub fn is_empty(self) -> bool {
        self.data_behind == 0 && self.data_unestablished == 0 && self.model_lagging == 0
    }
}

/// 一次轮询取回来的全部四份。四个请求打包成一次事件，免得界面上四份数据各更新各的、
/// 中间态互相矛盾。
#[derive(Debug, Clone, Default)]
pub struct Poll {
    pub queue: QueueSnapshot,
    pub tasks: Vec<TaskEntry>,
    /// `/tasks` 这一页之后服务端还有更早的（`TaskList::has_more`）。
    pub tasks_has_more: bool,
    /// `/tasks` 没取到（或没解动）时的原因。它失败不作废整次轮询：队列行、health、
    /// 欠账、dbnums 照常换代，计时与终态历史沿用上一份快照，界面要把这句说出来。
    pub tasks_error: Option<String>,
    pub health: Option<Health>,
    pub pending: Vec<PendingModelUnit>,
    /// 欠账那一格的答案可不可信。真取不到（超时 / 500）时为 `false`，不能冒充
    /// “欠账清零”，否则会过早替换旧三维；端点压根不在时反而是**可信的空**，见下。
    pub pending_known: bool,
    /// 服务端没有欠账端点（404 / 405）。这不是失败，是这一档已经不存在
    /// （gen-model 2026-09-08 起模型工作内联进 dbnum 任务）：界面把欠账段整段不画，
    /// 而不是把上一份快照冻在那儿当实况。
    pub pending_unsupported: bool,
    pub dbnums: Vec<DbnumStatus>,
}

// ================================================================ 视图模型

/// 某个数据批次的逐单元明细。**行数只用来铺行，不当分母**——权威计数在任务行的
/// `units_done` / `total_units` 上（ADR-0007）。
#[derive(Debug, Clone, Default)]
pub struct Detail {
    pub units: Vec<UnitLine>,
    /// 本端实际收到的事件条数。与任务行的 `events_seen` 相减就是断线期间落后的条数。
    pub received: u64,
}

#[derive(Debug, Clone)]
pub struct UnitLine {
    pub root_refno: String,
    pub noun: String,
    pub state: RowState,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Vm {
    pub monitoring_off: bool,
    /// 当前项目。快照里 `project` 与它不一致的条目直接不显示，**但过滤要出声**。
    pub project: String,
    /// 当前 MDB 名。空 = 还没连上数据源，取不到本期执行范围的口径。
    ///
    /// 队列面板只靠 HTTP 服务活着，数据源断着它照样能显示队列；但「立刻扫一遍」
    /// 打的是 execute，那个请求要带 MDB。没有 MDB 就发出去，服务端解不出范围会
    /// 一律报错（ADR-0013），人只能在日志里看到一条说不清缘由的失败。
    pub mdb: String,
    /// 当前数据源的 Surreal namespace。与项目、MDB 一起构成 gen-model 固定服务范围。
    pub namespace: String,
    pub queue: QueueSnapshot,
    pub tasks: Vec<TaskEntry>,
    /// 轮询那一页之后服务端还有更早的（最近一拍的 `has_more`）。
    pub tasks_has_more: bool,
    /// 「加载更早」翻回来的终态行（`/tasks?before=`），轮询不覆盖它们；与 `tasks` 同 id 的以 `tasks` 为准。
    pub archived: Vec<TaskEntry>,
    /// 最近一次「加载更早」之后还有没有；`None` = 还没翻过。
    pub archive_has_more: Option<bool>,
    /// 一次「加载更早」在飞。
    pub archive_loading: bool,
    /// 按需取回的元素级变化清单，按 task_id（`Cmd::LoadTaskChanges`）。
    pub changes: HashMap<String, ChangesState>,
    /// 项目接入时取得的设计库。手动取回时没有队列轮询，仍可按库查询增量。
    pub design_dbnums: Vec<u32>,
    pub increment: crate::increment_view::Response,
    pub increment_windows: crate::increment_view::WindowList,
    pub health: Option<Health>,
    pub pending: Vec<PendingModelUnit>,
    /// 服务端没有欠账端点（`Poll::pending_unsupported`）。为真时 `pending` 恒空、
    /// 欠账那一段整段不画——不是「欠账清零」，是这一档不存在了；缺省 `false`，
    /// 老服务端一切照旧。
    pub pending_unsupported: bool,
    /// A failed refresh retains the previous read-only list but must not permit a stale retry.
    pub pending_stale: bool,
    /// 已登记的库及其异常 / 阻断 / 排除标志。队列里没有这些行，它们进「本期不执行」。
    pub dbnums: Vec<DbnumStatus>,
    /// 逐单元明细，按 task_id 分桶。
    pub details: HashMap<String, Detail>,
    /// 明细长连接的状态。它与队列状态是两件事：连接断了队列照跑。
    pub feed: Feed,
    /// 轮询失败的原因。进度与行都停在上一份快照上，界面要说出来。
    pub error: Option<String>,
    /// 任务表单独失败的原因（队列行照常换代）。计时、进度分母与终态历史
    /// 停在上一份快照上，横幅要把降级范围说清楚。
    pub tasks_error: Option<String>,
    /// 有没有成功取到过一次快照。没有的话画「还没连上」而不是画一个空队列。
    pub loaded: bool,
    /// 本客户端此刻从哪一面读（宿主随 `data::spawn` 与热切填）。队列本身与它无关——命令面
    /// 永远走模型服务；它只决定两句话怎么说：库供数下库行「模型来源」整格不画（那一格说的是
    /// 服务端自己从哪儿取数，本客户端的实例根本不经它；ADR-0026 / 计划 §5.5），轮询失败时
    /// 标题是「模型服务离线」而不是「读不到任务队列」——树 / 属性 / 已生成模型这时候照常。
    pub read_face: ReadFaceKind,
    /// 只有手动向导能给出的比较基线；按 execute 回执里的 task_id 精确关联。
    preview_changes: HashMap<String, u64>,
    /// 本会话已经消费过刷新线索的终态任务。
    refreshed: HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityStatus {
    Match,
    Legacy,
    Mismatch,
}

impl Vm {
    pub fn remember_manual_preview(&mut self, preview: &Preview, receipt: &Enqueued) {
        let changes: HashMap<u32, u64> = preview
            .dbnums
            .iter()
            .map(|db| (db.dbnum, u64::from(db.changes())))
            .collect();
        for batch in receipt.enqueued.iter().chain(&receipt.merged) {
            if let Some(changed) = changes.get(&batch.dbnum) {
                self.preview_changes.insert(batch.task_id.clone(), *changed);
            }
        }
    }

    pub fn mark_refreshed(&mut self, task_id: &str) {
        self.refreshed.insert(task_id.to_owned());
    }

    /// WS `model_source_changed` 到了：**只改这个库那一格**，别的都不动（plan 2026-09-06
    /// §8 R5）。不重载场景——内存投影与刚发布的行是同一版文件算出来的，下一次范围重载
    /// 自然读到 rocksdb。理由一并清掉：翻面事件不带理由，留着旧的（「初始化中」）就是
    /// 一句反话；下一拍 `/dbnums` 会把新理由带回来。
    ///
    /// 回 `false` = 这个库不在手上那份 `/dbnums` 里（还没轮询到、或不在范围内），
    /// 调用点据此决定要不要提前一拍去取快照。
    pub fn set_model_source(&mut self, dbnum: u32, source: ModelSource) -> bool {
        let mut hit = false;
        for db in self.dbnums.iter_mut().filter(|db| db.dbnum == dbnum) {
            db.model_source = Some(source);
            db.model_source_reason = None;
            hit = true;
        }
        hit
    }

    /// 某个库此刻的模型取数源（连同理由），给行与明细并排显示用。
    /// 库供数下恒 `None`：见 [`Self::paints_model_source`]。
    pub fn model_source_of(&self, dbnum: u32) -> Option<(ModelSource, Option<&str>)> {
        if !self.paints_model_source() {
            return None;
        }
        self.dbnums
            .iter()
            .find(|db| db.dbnum == dbnum)
            .and_then(|db| {
                db.model_source
                    .map(|source| (source, db.model_source_reason.as_deref()))
            })
    }

    /// 开机就交底本客户端从哪一面读。`Default` 那一份是服务供数，库供数下拿它开机
    /// 会先画一帧库行「模型来源」——那一帧就是句谎话（见 [`Self::paints_model_source`]）。
    pub fn new(read_face: ReadFaceKind) -> Self {
        Self {
            read_face,
            ..Self::default()
        }
    }

    /// 一次快照都没取到时，这块面板的标题。
    ///
    /// 服务供数下模型服务不在场就是整个客户端读不到数据，「读不到任务队列」说的是眼前
    /// 这块面板；库供数下它只是命令面歇了，树 / 属性 / 三维照常，所以点名说是**谁**离线
    /// ——把这一句留成「读不到任务队列」，人会以为整个客户端断了（计划 §5.5）。
    pub fn offline_title(&self) -> &'static str {
        match self.read_face {
            ReadFaceKind::Store => "模型服务离线",
            ReadFaceKind::Service => "读不到任务队列",
        }
    }

    /// 库供数下再补一句：什么还照常、什么得等它回来。`None` = 服务供数，那一面没什么
    /// 照常可言。
    pub fn offline_reassurance(&self) -> Option<&'static str> {
        (self.read_face == ReadFaceKind::Store)
            .then_some("库供数下树 / 属性 / 已生成模型照常；生成、更新、房间要等它回来")
    }

    /// 库行「模型来源」这一格画不画。`/dbnums` 的 `model_source` 说的是**服务端**此刻从
    /// 内存还是 rocksdb 取模型；服务供数下客户端的实例正是经它来的，服务端给什么画什么
    /// （ADR-0025）。库供数下实例直读 `inst_relate`，不经服务端——这一格无论画「数据库」
    /// 还是「内存」都是替服务端说本客户端的事，整格不画（计划 §5.5「不猜『数据库』」）。
    pub fn paints_model_source(&self) -> bool {
        self.read_face != ReadFaceKind::Store
    }

    /// 「加载更早」的上界：手上最老一条（轮询页 ∪ 已翻回来的）的入队时刻。一条都没有就没有上界。
    pub fn oldest_created_at(&self) -> Option<String> {
        self.tasks
            .iter()
            .chain(self.archived.iter())
            .map(|task| task.created_at.as_str())
            .filter(|at| !at.is_empty())
            .min()
            .map(str::to_owned)
    }

    /// 收一页「加载更早」的回包：只收手上没有的 id，记下还有没有。
    pub fn adopt_older(&mut self, page: TaskList) {
        self.archive_loading = false;
        self.archive_has_more = Some(page.has_more);
        for task in page.tasks {
            let known = self
                .tasks
                .iter()
                .chain(self.archived.iter())
                .any(|t| t.task_id == task.task_id);
            if !known {
                self.archived.push(task);
            }
        }
    }

    pub fn adopt(&mut self, poll: Poll) {
        self.queue = poll.queue;
        // 任务表取不到时保留上一份：一条 result 解不动不许把计时与终态历史
        // 整个清空——排队与运行中的行以 `/queue` 为准，本来就不靠它。
        if poll.tasks_error.is_none() {
            self.tasks = poll.tasks;
            self.tasks_has_more = poll.tasks_has_more;
        }
        self.tasks_error = poll.tasks_error;
        self.health = poll.health;
        // 端点不在 = 这一档服务端已经没有了：清空并记下来，欠账段整段不画。
        // 真取不到才沿用上一份快照（那是「暂时看不见」，不是「没有」）。
        self.pending_stale = !poll.pending_known || poll.pending_unsupported;
        self.pending_unsupported = poll.pending_unsupported;
        if self.pending_unsupported {
            self.pending.clear();
        } else if poll.pending_known {
            self.pending = poll.pending;
        }
        self.dbnums = poll.dbnums;
        self.error = None;
        self.loaded = true;
        // 数据源还没连上时本端不知道项目名，退回服务端说的那个：它是 `resolve_project`
        // 的缺省，与队列里这些条目同源，比拿空串把所有条目都当成本项目要准。
        if self.project.is_empty()
            && let Some(health) = &self.health
        {
            self.project = health.project.clone();
        }
        // 已经不在队列、也不在任务窗口里的明细留着只会越积越多。判据以 `/queue`
        // 为准：那一份不封顶，而 `/tasks` 钳到 200——一个排了几百行的批次还没轮到
        // 进任务窗口，它的明细不该被当成垃圾收掉。
        self.details.retain(|task_id, _| {
            self.queue.rows.iter().any(|r| &r.task_id == task_id)
                || self.tasks.iter().any(|t| &t.task_id == task_id)
        });
        self.preview_changes.retain(|task_id, _| {
            self.queue.rows.iter().any(|r| &r.task_id == task_id)
                || self.tasks.iter().any(|t| &t.task_id == task_id)
        });
        self.refreshed.retain(|task_id| {
            self.queue.rows.iter().any(|r| &r.task_id == task_id)
                || self.tasks.iter().any(|t| &t.task_id == task_id)
        });
    }

    pub fn apply(&mut self, task_id: &str, event: ProgressEvent) {
        let detail = self.details.entry(task_id.to_owned()).or_default();
        detail.received += 1;
        match event {
            ProgressEvent::ModelUnitStarted {
                root_refno, noun, ..
            } => detail.units.push(UnitLine {
                root_refno,
                noun,
                state: RowState::Running,
                message: None,
            }),
            ProgressEvent::ModelUnitFinished {
                root_refno,
                success,
                message,
                ..
            } => {
                if let Some(line) = detail
                    .units
                    .iter_mut()
                    .rev()
                    .find(|u| u.root_refno == root_refno)
                {
                    line.state = if success {
                        RowState::Done
                    } else {
                        RowState::Failed
                    };
                    line.message = message;
                }
            }
            // 阶段一的起讫由任务行的 state 自己说得清，明细区不重复铺一遍。
            ProgressEvent::DataBatchStarted { .. } | ProgressEvent::DataBatchFinished { .. } => {}
        }
    }

    /// 断线时把还没收到收尾事件的明细行降级。它们可能已经做完了，只是消息没到，
    /// 继续显示「生成中」是在撒谎。
    pub fn mark_unknown(&mut self) {
        for detail in self.details.values_mut() {
            for line in &mut detail.units {
                if line.state == RowState::Running {
                    line.state = RowState::Unknown;
                }
            }
        }
    }

    /// 队列是不是暂停。快照与 `/health` 说的是同一件事，取快照那一份。
    pub fn paused(&self) -> bool {
        self.queue.paused
    }

    pub fn identity_status(&self) -> IdentityStatus {
        let Some(health) = &self.health else {
            return IdentityStatus::Legacy;
        };
        let (Some(service_mdb), Some(service_namespace)) =
            (health.mdb.as_deref(), health.namespace.as_deref())
        else {
            return IdentityStatus::Legacy;
        };
        if self.project.trim().is_empty()
            || self.mdb.trim().is_empty()
            || self.namespace.trim().is_empty()
        {
            return IdentityStatus::Legacy;
        }
        if (!health.project.is_empty() && health.project.trim() != self.project.trim())
            || normalize_mdb(service_mdb) != normalize_mdb(&self.mdb)
            || service_namespace.trim() != self.namespace.trim()
        {
            IdentityStatus::Mismatch
        } else {
            IdentityStatus::Match
        }
    }

    pub fn can_mutate(&self) -> bool {
        !self.project.trim().is_empty()
            && !self.mdb.trim().is_empty()
            && !self.namespace.trim().is_empty()
            && self.identity_status() != IdentityStatus::Mismatch
    }

    /// 库供数下两边身份对不上的那一句（计划 D12 后半）。`None` = 不说。
    ///
    /// 库供数的工程标识来自库（`project_identity()` 读 `MDB` / `CURD` / `WORL`），命令面
    /// 照旧发往模型服务（计划 D3）——两边接的不是同一个项目 / MDB / ns 时，眼前的树与
    /// 属性来自这边，右键的生成与更新落到那边。上面那条红横幅只在队列页说得出来，
    /// 撞上这件事的人多半正对着树，所以再说一句到命令行与日志。
    ///
    /// 服务供数不进这条路：那一面的身份与 `/health` 同源（`ServiceReadFace::identity()`
    /// 读的就是它），对不上是服务端自己前后矛盾，不是两套数据源撞在一起。一边缺身份
    /// （老服务端、或还没连上）是 [`IdentityStatus::Legacy`]，同样不说——「两边都在场」
    /// 是 D12 给这句话定的前提。
    pub fn identity_mismatch_line(&self) -> Option<String> {
        if self.read_face != ReadFaceKind::Store
            || self.identity_status() != IdentityStatus::Mismatch
        {
            return None;
        }
        let service = self.health.as_ref()?;
        Some(format!(
            "库与模型服务不是同一套身份——库：{} {} {}；模型服务：{} {} {}。\
             树 / 属性 / 三维读的是库，生成、更新与队列发往服务；写操作已禁用",
            self.project,
            normalize_mdb(&self.mdb),
            self.namespace,
            service.project,
            normalize_mdb(service.mdb.as_deref().unwrap_or_default()),
            service.namespace.as_deref().unwrap_or_default()
        ))
    }

    /// 执行类写操作（开始更新 / 立刻扫一遍 / 立刻重试）此刻为什么会白点；
    /// `None` = 服务会消化。
    ///
    /// `can_mutate` 管的是**身份**对不对；这一档管的是**服务会不会消化**：
    /// 执行请求一律 202 入队，服务端不会替界面说「不行」，没人出队就是永远排队。
    /// 两种形状：worker 明说自己死了（`Some(false)`），或者服务以 direct 形态运行、
    /// 压根没起 worker（`data_read_mode == "direct"` 且 `worker_alive` 为空——
    /// direct 下 gen-model 就是这么报的）。老服务端两个键都不给 → 不拦，与今天一致。
    ///
    /// 暂停 / 恢复队列**不受它管**：那两个只改调度器旗标，不需要 worker 在场。
    pub fn execution_blocked_reason(&self) -> Option<&'static str> {
        let health = self.health.as_ref()?;
        match (health.worker_alive, health.data_read_mode.as_deref()) {
            (Some(false), _) => Some("增量 worker 未存活：新批次不会被处理"),
            (None, Some(mode)) if mode.trim().eq_ignore_ascii_case("direct") => {
                Some("模型服务以 direct 形态运行，未启动数据批次 worker：预览可用，执行不可用")
            }
            _ => None,
        }
    }

    /// 身份对得上，且服务会消化。执行类按钮都看它；暂停 / 恢复看 [`Self::can_mutate`]。
    pub fn can_execute(&self) -> bool {
        self.can_mutate() && self.execution_blocked_reason().is_none()
    }

    /// 本期执行范围内两枚水位各落后文件多少（取回工作旁那行提示的材料）。
    ///
    /// 只数**会执行**的 DESI 库：排除、阻断、够不着的都不算——阻断的库水位本来就不会动，
    /// 把它的差额算进「落后」等于许诺一件不会发生的事。`/dbnums` 取不到时
    /// `dbnums` 是空表，算出来三个 0，那一行整个不画，与此前「查不动就不显示」一致。
    /// 读透形态整个不算：那一形态数据水位**按设计**不建立（`applied_sesno` 恒 0），不是落后。
    pub fn watermark_lag(&self) -> WatermarkLag {
        if self
            .health
            .as_ref()
            .is_some_and(|health| health.data_face == "read-through")
        {
            return WatermarkLag::default();
        }
        let mut lag = WatermarkLag::default();
        for db in &self.dbnums {
            if !db.db_type.trim().eq_ignore_ascii_case("DESI")
                || db.excluded
                || db.blocked
                || db.not_in_project
            {
                continue;
            }
            if !db.initialized || db.applied_sesno <= 0 {
                lag.data_unestablished += 1;
                continue;
            }
            lag.data_behind += (db.file_latest_sesno - db.applied_sesno).max(0) as u32;
            // 模型水位那一枚由服务端判（三态）；这里只数 `lagging`，不拿两个会话号自己比。
            lag.model_lagging += usize::from(db.verdict() == Some(Verdict::Lagging));
        }
        lag
    }

    /// 此刻正在应用的数据批次数（本项目、`state == "running"` 的队列行）。
    ///
    /// 合流删掉单飞预检之后预览与批次可以并发，正在被应用的会话会被算进
    /// 「待应用」——预览页拿这个数标注「N 个库正在应用，数字可能偏大」
    /// （ADR-0011）。单 worker 下它是 0 或 1，这里不写死这个假设。
    pub fn applying(&self) -> usize {
        let tasks = index_tasks(self);
        self.queue
            .rows
            .iter()
            .filter(|row| row.state == "running" && mine(&tasks, &self.project, &row.task_id))
            .count()
    }

    /// 房间轮：最近那条 `room_recalc` 任务。泳道本身是客户端第 4 项，这里只取
    /// 顶栏摘要要用的那个数。
    fn room_task(&self) -> Option<&TaskEntry> {
        self.tasks.iter().find(|t| t.kind == KIND_ROOM_RECALC)
    }

    /// 顶栏那格「房间待收敛 N」。`None` = 这一格整个不画。
    ///
    /// 房间增量没开（`room_incremental = false`）时一个字都不提：增量链一条房间
    /// 目标都不排，画出来必然是个永远不动的 0，比不画更糟。
    pub fn rooms_pending(&self) -> Option<usize> {
        if !self.health.as_ref().is_some_and(|h| h.room_incremental) {
            return None;
        }
        let task = self.room_task()?;
        match task.detail {
            Some(counts) => Some(counts.panels + counts.elements),
            // 详情缺席时退回任务自己的分母，它至少是这一轮的目标数。
            None => task.total_units.map(|t| t as usize),
        }
    }

    fn task(&self, task_id: &str) -> Option<&TaskEntry> {
        self.tasks.iter().find(|t| t.task_id == task_id)
    }

    /// 这个库此刻在飞的整库模型重建（`kind = model_rebuild`、非终态）的任务号。
    /// 「重算模型（整库）」按钮据它判灰（[`model_rebuild`]）：再排只会回同一个 Task。
    pub fn active_model_rebuild(&self, dbnum: u32) -> Option<&str> {
        self.tasks
            .iter()
            .find(|t| {
                t.kind == KIND_MODEL_REBUILD
                    && t.dbnum == Some(dbnum)
                    && matches!(t.state.as_str(), "running" | "queued")
            })
            .map(|t| t.task_id.as_str())
    }

    /// 这个库此刻排队或运行中的数据批次任务号。「清理模型（整库）」据它判灰：
    /// 服务端同库有任务在跑会回 409，不让人先点出一个拒绝来。
    pub fn active_data_task(&self, dbnum: u32) -> Option<&str> {
        self.tasks
            .iter()
            .find(|t| {
                t.kind == KIND_DATA_BATCH
                    && t.dbnum == Some(dbnum)
                    && matches!(t.state.as_str(), "running" | "queued")
            })
            .map(|t| t.task_id.as_str())
    }
}

fn normalize_mdb(mdb: &str) -> String {
    let mdb = mdb.trim();
    if mdb.is_empty() || mdb.starts_with('/') {
        mdb.to_owned()
    } else {
        format!("/{mdb}")
    }
}

/// 一行的进行状态。取值来自契约 `state` 加两阶段事件，`Unknown` 专给断线
/// ——**不许拿「排队中」当兜底文案**，那现在是一个有契约来源的真实状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Queued,
    /// 出队冻结之后、第一个交付单元开始生成之前。
    Applying,
    Generating,
    Succeeded,
    Partial,
    Failed,
    Unknown,
}

impl Phase {
    pub(crate) fn tone(self, t: &Tokens) -> Color32 {
        match self {
            Self::Queued => t.text_muted,
            Self::Applying | Self::Generating => t.accent,
            Self::Succeeded => t.success,
            Self::Partial => t.warn,
            Self::Failed => t.danger,
            Self::Unknown => t.text_muted,
        }
    }

    fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Applying | Self::Generating)
    }

    fn running(self) -> bool {
        matches!(self, Self::Applying | Self::Generating)
    }

    fn terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Partial | Self::Failed)
    }
}

/// 计时那一列。三种起点互不相通：排队从入队时刻起算、运行从开跑时刻起算、
/// 终态摆的是结束的钟点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Timer {
    Queued(Option<Duration>),
    Running(Option<Duration>),
    Finished(Option<String>),
}

/// 铺一行要的全部东西。由 [`rows`] 从快照 + 任务表 + 持久表算出来，绘制层只读。
#[derive(Debug, Clone)]
pub struct RowVm {
    pub task_id: String,
    pub dbnum: u32,
    pub db_type: String,
    pub phase: Phase,
    pub window: String,
    /// 排队第几位。只有排队行有，且**数的是队列里还排着几个库**，不掺历史行。
    pub position: Option<usize>,
    pub units_done: Option<u32>,
    pub total_units: Option<u32>,
    pub timer: Timer,
    /// 「进度 / 说明」那一列的文字。有进度条可画时它让位给条。
    pub note: String,
    pub note_tone: Status,
    /// 同一个 dbnum 的上一批已经冻结，这一行是之后新存的会话。
    pub behind_frozen: bool,
    /// 这个 dbnum 在持久表上欠着的交付单元数。
    pub owed: usize,
    /// 明细缺了多少条（服务端已发 − 本端已收）。
    pub behind_events: u64,
    /// 这个库的模型此刻从哪儿读（`/dbnums` 那一行的 `model_source`，WS 翻面事件原地改）。
    /// 服务端没给就 `None`，行上整格不画。
    pub model_source: Option<ModelSource>,
    /// `memory` 的理由，只用来把标签说具体。
    pub model_source_reason: Option<String>,
    /// 这个库的一致性判决（`/dbnums` 那一行的 `model_verdict`，gen-model ADR-060 / C2）：
    /// 模型那一枚凭证对数据那一枚。服务端没给就 `None`，行上整格不画。
    pub verdict: Option<Verdict>,
    /// 判决整句（`DbnumStatus::verdict_label`）与明细里的那半句（`verdict_note`）。
    pub verdict_label: Option<String>,
    pub verdict_note: Option<String>,
}

impl RowVm {
    /// 「模型来源：…」整句；没有来源就没有这一句。
    fn model_source_label(&self) -> Option<String> {
        self.model_source
            .map(|source| source.label(self.model_source_reason.as_deref()))
    }

    /// 说明列空着时摆的那一句：模型来源 + 判决，有哪句摆哪句。都没有就 `None`。
    fn status_line(&self) -> Option<String> {
        let parts: Vec<String> = self
            .model_source_label()
            .into_iter()
            .chain(self.verdict_label.clone())
            .collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    /// 「有变化」= 还有活没干完：运行中、排队中，以及水位虽已推进、但仍欠着
    /// 交付单元的部分完成行。纯粹已完成的收起来。
    fn has_work(&self) -> bool {
        self.phase.active() || self.owed > 0 || self.phase == Phase::Failed
    }

    pub(crate) fn state_text(&self, paused: bool) -> String {
        match self.phase {
            Phase::Queued => {
                let head = if paused { "已暂停" } else { "排队中" };
                match self.position {
                    Some(n) => format!("{head} · 第 {n} 位"),
                    None => head.to_owned(),
                }
            }
            Phase::Applying => "应用中".to_owned(),
            Phase::Generating => match (self.units_done, self.total_units) {
                (Some(done), Some(total)) => format!("生成中 · {done} / {total} 个单元"),
                // 分母缺席时只报已完成数，绝不拿别处的数字凑一个（ADR-0007）。
                (Some(done), None) => format!("生成中 · 已完成 {done} 个单元"),
                _ => "生成中".to_owned(),
            },
            Phase::Succeeded => "已完成".to_owned(),
            Phase::Partial => match self.owed {
                0 => "部分完成".to_owned(),
                n => format!("部分完成 · 欠 {n} 个单元"),
            },
            Phase::Failed => "失败".to_owned(),
            Phase::Unknown => "状态未知".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// 默认只看有变化的库。287 行是积压态不是稳态，但面板得扛得住那一天。
    #[default]
    Changed,
    All,
    Running,
    Failed,
}

impl Filter {
    const ALL: [Filter; 4] = [
        Filter::Changed,
        Filter::All,
        Filter::Running,
        Filter::Failed,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Changed => "有变化",
            Self::All => "全部",
            Self::Running => "运行中",
            Self::Failed => "失败",
        }
    }

    fn keeps(self, row: &RowVm) -> bool {
        match self {
            Self::Changed => row.has_work(),
            Self::All => true,
            Self::Running => row.phase.running(),
            Self::Failed => matches!(row.phase, Phase::Failed | Phase::Partial),
        }
    }
}

/// 任务表按 task_id 建的索引。[`rows`] / [`filtered_out`] / [`Vm::applying`] /
/// [`rebuilt`] 每帧都跑（面板一次、状态栏一次），积压态下逐行 `iter().find`
/// 就是每帧几万次字符串比较（287 行 × 200 条任务），旁边还挂着实时三维视口。
fn index_tasks(vm: &Vm) -> HashMap<&str, &TaskEntry> {
    vm.tasks
        .iter()
        .map(|entry| (entry.task_id.as_str(), entry))
        .collect()
}

/// 「属于本项目吗」的索引版：任务行没进 `/tasks` 那 200 条窗口时项目未知，
/// **未知按显示处理**——一个 gen-model 进程只服务一个项目，把一条说不清出身的
/// 活动行藏掉比混排更糟。
fn mine(indexed: &HashMap<&str, &TaskEntry>, project: &str, task_id: &str) -> bool {
    match indexed.get(task_id) {
        Some(entry) if !entry.project.is_empty() && !project.is_empty() => entry.project == project,
        _ => true,
    }
}

/// 把快照、任务表与持久表拼成界面上的行。
///
/// 两个来源分工固定：**排队与运行中的行以队列快照为准**（那一份不封顶，287 行也全在），
/// 任务表只补计时、单元计数与终态历史。同一个 dbnum 至多两行——一行运行中、一行排队中，
/// 下面那行要说清自己是「上一批冻结之后新存的会话」，不能让人以为是重复项。
pub fn rows(vm: &Vm) -> Vec<RowVm> {
    rows_with_index(vm, &index_tasks(vm))
}

fn rows_with_index(vm: &Vm, tasks: &HashMap<&str, &TaskEntry>) -> Vec<RowVm> {
    // 欠账与「上一批在跑」也先收成索引：逐行扫 `pending` / `queue.rows` 同样是
    // 积压态的平方项。
    let mut owed: HashMap<u32, usize> = HashMap::new();
    for unit in &vm.pending {
        *owed.entry(unit.dbnum).or_default() += 1;
    }
    let running: std::collections::HashSet<u32> = vm
        .queue
        .rows
        .iter()
        .filter(|row| row.state == "running")
        .map(|row| row.dbnum)
        .collect();
    let owed = |dbnum: u32| owed.get(&dbnum).copied().unwrap_or_default();
    // 模型取数源也先收成索引：`/dbnums` 在积压态有两三百行，逐行 `find` 同样是平方项。
    // 库供数下索引留空——每一行的 `model_source` 都是 `None`，三处绘制随之整格不画。
    let sources: HashMap<u32, (ModelSource, Option<String>)> = if vm.paints_model_source() {
        vm.dbnums
            .iter()
            .filter_map(|db| {
                db.model_source
                    .map(|source| (db.dbnum, (source, db.model_source_reason.clone())))
            })
            .collect()
    } else {
        HashMap::new()
    };
    let source_of = |dbnum: u32| sources.get(&dbnum).cloned();
    // 判决同样先收成索引。它与模型来源不同，**两种供数模式都画**：说的是服务端模型水位
    // 对数据水位，库供数读的 `inst_relate` 正是那份模型，判决对它同样成立。
    let verdicts: HashMap<u32, (Verdict, String, Option<String>)> = vm
        .dbnums
        .iter()
        .filter_map(|db| {
            let verdict = db.verdict()?;
            let label = db.verdict_label()?;
            Some((db.dbnum, (verdict, label, db.verdict_note())))
        })
        .collect();
    let verdict_of = |dbnum: u32| verdicts.get(&dbnum).cloned();

    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut position = 0usize;

    for row in &vm.queue.rows {
        if !mine(tasks, &vm.project, &row.task_id) {
            continue;
        }
        let entry = tasks.get(row.task_id.as_str()).copied();
        let detail = vm.details.get(&row.task_id);
        let units = detail.map(|d| d.units.as_slice()).unwrap_or_default();
        let total_units = entry.and_then(|e| e.total_units);
        // 认不出的 state 串归「状态未知」。**不许兜底成「排队中」**——那现在是一个
        // 有契约来源的真实状态（`state == queued`），拿它当兜底会把两件事说成一件。
        //
        // 「应用中」与「生成中」的分界：画板口径是收到第一条 `ModelUnitStarted`，
        // 轮询侧的等价观测是 `total_units` 出现（worker 交给单元循环那一刻才写它）。
        // 两条通道都在时口径一致，不会一个说应用中一个说生成中。
        let phase = match row.state.as_str() {
            "queued" => Phase::Queued,
            "running" if total_units.is_some() || !units.is_empty() => Phase::Generating,
            "running" => Phase::Applying,
            _ => Phase::Unknown,
        };
        let queued = phase == Phase::Queued;
        if queued {
            position += 1;
        }
        let behind_frozen = queued && running.contains(&row.dbnum);
        seen.insert(row.task_id.as_str());
        out.push(RowVm {
            task_id: row.task_id.clone(),
            dbnum: row.dbnum,
            db_type: row.db_type.clone(),
            phase,
            // 队列快照只给序号，时刻在任务行上（服务端把它挂在 `TaskEntry` 上，
            // 与 `end_sesno` 同生共死）。配不到任务行的活动行就整格留空——那种行
            // 是被 `/tasks` 那 200 条窗口挤出去的，宁可少一格也不摆回 sesno。
            window: save_window(
                entry.and_then(|e| e.start_sesno_time.as_deref()),
                entry.and_then(|e| e.end_sesno_time.as_deref()),
            ),
            position: queued.then_some(position),
            units_done: entry.and_then(|e| e.units_done),
            total_units,
            timer: if queued {
                Timer::Queued(entry.and_then(|e| since(&e.created_at)))
            } else {
                Timer::Running(entry.and_then(|e| e.started_at.as_deref()).and_then(since))
            },
            note: if behind_frozen {
                "上一批已冻结，这是之后新存的会话".to_owned()
            } else {
                String::new()
            },
            note_tone: Status::Neutral,
            behind_frozen,
            owed: owed(row.dbnum),
            behind_events: entry
                .map(|e| e.events_seen)
                .unwrap_or_default()
                .saturating_sub(detail.map(|d| d.received).unwrap_or_default()),
            model_source: source_of(row.dbnum).map(|(source, _)| source),
            model_source_reason: source_of(row.dbnum).and_then(|(_, reason)| reason),
            verdict: verdict_of(row.dbnum).map(|(verdict, _, _)| verdict),
            verdict_label: verdict_of(row.dbnum).map(|(_, label, _)| label),
            verdict_note: verdict_of(row.dbnum).and_then(|(_, _, note)| note),
        });
    }

    for entry in &vm.tasks {
        if entry.kind != KIND_DATA_BATCH
            || !entry.terminal()
            || seen.contains(entry.task_id.as_str())
        {
            continue;
        }
        if !entry.project.is_empty() && !vm.project.is_empty() && entry.project != vm.project {
            continue;
        }
        let Some(dbnum) = entry.dbnum else {
            continue;
        };
        // 同上：只认契约里有的那三个终态串，认不出的不许猜成「失败」。
        let phase = match entry.state.as_str() {
            "succeeded" => Phase::Succeeded,
            "partial" => Phase::Partial,
            "failed" => Phase::Failed,
            _ => Phase::Unknown,
        };
        let failed = entry.failed_units();
        let absorbed = entry.result.as_ref().is_some_and(|o| o.is_absorbed());
        let note = if phase == Phase::Succeeded {
            if absorbed {
                // ADR-011 §5 的 absorbed 收口：这一行没跑，工作在运行中那一批里。
                // 不说这句的话，一条「已完成」却没有任何单元计数的行解释不了自己。
                "入队后被运行中批次覆盖，未单独执行".to_owned()
            } else {
                match (entry.units_done, entry.total_units) {
                    (Some(done), Some(total)) if done == total => {
                        format!("{total} 个交付单元全部生成")
                    }
                    _ => String::new(),
                }
            }
        } else {
            match failed.first() {
                Some(unit) if unit.attempts > 0 => format!(
                    "{} {} 第 {} 次尝试失败",
                    unit.noun, unit.root_refno, unit.attempts
                ),
                Some(unit) => format!("{} {} 未能生成", unit.noun, unit.root_refno),
                None => entry
                    .result
                    .as_ref()
                    .and_then(|o| o.batch.as_ref())
                    .and_then(|b| b.message.clone())
                    .unwrap_or_default(),
            }
        };
        out.push(RowVm {
            task_id: entry.task_id.clone(),
            dbnum,
            db_type: entry.db_type.clone().unwrap_or_default(),
            phase,
            // 契约把这两个字段给成 `Option` 就是因为它们可能缺席，缺了就整格空着
            // ——摆一个指不到任何契约字段的数（旧写法的「sesno 0 → 0」）更糟。
            window: save_window(
                entry.start_sesno_time.as_deref(),
                entry.end_sesno_time.as_deref(),
            ),
            position: None,
            units_done: entry.units_done,
            total_units: entry.total_units,
            timer: Timer::Finished(entry.finished_at.as_deref().and_then(hhmm)),
            note,
            note_tone: if phase == Phase::Succeeded {
                Status::Neutral
            } else {
                Status::Warn
            },
            behind_frozen: false,
            owed: owed(dbnum),
            behind_events: 0,
            model_source: source_of(dbnum).map(|(source, _)| source),
            model_source_reason: source_of(dbnum).and_then(|(_, reason)| reason),
            verdict: verdict_of(dbnum).map(|(verdict, _, _)| verdict),
            verdict_label: verdict_of(dbnum).map(|(_, label, _)| label),
            verdict_note: verdict_of(dbnum).and_then(|(_, _, note)| note),
        });
    }

    out
}

/// 本项目的历史行里缺 dbnum、因此连行都拼不出来的条数。终态数据批次按契约
/// 必带 dbnum，缺了就是契约破损——**丢弃不许无声**，但它与「别的项目」是两回事，
/// 各数各的。
pub fn malformed(vm: &Vm) -> usize {
    vm.tasks
        .iter()
        .filter(|t| {
            t.kind == KIND_DATA_BATCH
                && t.terminal()
                && t.dbnum.is_none()
                && (t.project.is_empty() || vm.project.is_empty() || t.project == vm.project)
        })
        .count()
}

/// 快照里属于别的项目、因此没有画上去的条目数。**过滤不许无声**——不然人会
/// 对着一块空面板怀疑服务没连上。
pub fn filtered_out(vm: &Vm) -> usize {
    let tasks = index_tasks(vm);
    let active = vm
        .queue
        .rows
        .iter()
        .filter(|row| !mine(&tasks, &vm.project, &row.task_id))
        .count();
    let history = vm
        .tasks
        .iter()
        .filter(|t| {
            t.kind == KIND_DATA_BATCH
                && t.terminal()
                && !t.project.is_empty()
                && !vm.project.is_empty()
                && t.project != vm.project
        })
        .count();
    active + history
}

/// 已达重试上限、自动路径永不再碰的交付单元数。
///
/// 它与「欠着」是两回事，摆在一起会把「等着自愈」和「不会自愈」讲成一件事。
/// 房间轮早就有同名的分项计数（`RoomCounts.dead_letters`），regen_root 这一侧
/// 一直没有——于是一个根永久停在旧几何这件事，界面上一个数都指不出来。
pub fn dead_letters(vm: &Vm) -> usize {
    vm.pending.iter().filter(|unit| unit.dead).count()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskNotice {
    pub task_id: String,
    pub dbnum: u32,
    pub phase: Phase,
    pub note: String,
    pub finished: Option<String>,
}

impl TaskNotice {
    pub fn issue(&self) -> bool {
        matches!(self.phase, Phase::Failed | Phase::Partial)
    }
    fn from_row(row: &RowVm, entry: Option<&TaskEntry>) -> Self {
        let outcome = entry.and_then(|e| e.result.as_ref());
        let issue = matches!(row.phase, Phase::Failed | Phase::Partial);
        let detail = outcome
            .and_then(|o| {
                o.units
                    .iter()
                    .filter(|u| u.status == UnitStatus::Failed)
                    .find_map(|u| u.message.as_deref().filter(|m| !m.trim().is_empty()))
            })
            .or_else(|| {
                outcome
                    .and_then(|o| o.batch.as_ref()?.message.as_deref())
                    .filter(|m| !m.trim().is_empty())
            })
            .or_else(|| {
                outcome
                    .and_then(|o| o.detail.as_deref())
                    .filter(|m| !m.trim().is_empty())
            });
        let note = if issue {
            detail.filter(|v| !v.trim().is_empty())
        } else {
            None
        }
        .or_else(|| (!row.note.trim().is_empty()).then_some(row.note.as_str()))
        .or(row.verdict_note.as_deref())
        .unwrap_or(if issue {
            "服务未返回失败原因，可查看任务日志"
        } else {
            ""
        });
        Self {
            task_id: row.task_id.clone(),
            dbnum: row.dbnum,
            phase: row.phase,
            note: note.trim().chars().take(768).collect(),
            finished: entry.and_then(|e| e.finished_at.as_deref()).and_then(hhmm),
        }
    }
}

impl Vm {
    pub fn retry_current(&self, dbnum: u32, root: &str) -> bool {
        self.loaded
            && !self.monitoring_off
            && !self.pending_stale
            && !self.pending_unsupported
            && self.error.is_none()
            && self.tasks_error.is_none()
            && self.can_execute()
            && !root.trim().is_empty()
            && self
                .pending
                .iter()
                .any(|u| u.dbnum == dbnum && u.root_refno == root)
    }

    pub(crate) fn notification_targets(&self, notice: &TaskNotice) -> Vec<&PendingModelUnit> {
        if !notice.issue()
            || !self.loaded
            || self.monitoring_off
            || self.pending_stale
            || self.pending_unsupported
            || self.error.is_some()
            || self.tasks_error.is_some()
        {
            return Vec::new();
        }
        let Some(entry) = self.task(&notice.task_id).filter(|e| {
            e.dbnum == Some(notice.dbnum)
                && !self.project.trim().is_empty()
                && e.project == self.project
                && matches!(e.state.as_str(), "partial" | "failed")
        }) else {
            return Vec::new();
        };
        let Some(outcome) = entry
            .result
            .as_ref()
            .filter(|o| !o.is_absorbed() && (o.project.is_empty() || o.project == self.project))
        else {
            return Vec::new();
        };
        let Some(batch) = outcome
            .batch
            .as_ref()
            .filter(|b| b.dbnum == notice.dbnum && b.status != BatchStatus::Failed)
        else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        outcome
            .units
            .iter()
            .filter(|unit| {
                unit.status == UnitStatus::Failed
                    && unit.dbnum == notice.dbnum
                    && !unit.root_refno.trim().is_empty()
                    && seen.insert(unit.root_refno.as_str())
            })
            .filter_map(|unit| pending_for_task(&self.pending, notice.dbnum, batch.end_sesno, unit))
            .collect()
    }
}

/// 状态栏那一格要的几个数。与面板共用同一份行推导——同一组数字两处各数各的，
/// 迟早会对不上。
pub fn status(vm: &Vm) -> crate::vm::QueueStatusVm {
    let tasks = index_tasks(vm);
    let all = rows_with_index(vm, &tasks);
    let current = vm.loaded && !vm.monitoring_off && vm.error.is_none() && vm.tasks_error.is_none();
    // The API can paginate by creation time. Compare actual completion times,
    // falling back to the original order on ties and missing dates.
    let done = all
        .iter()
        .filter(|r| current && r.phase.terminal())
        .rev()
        .map(|row| {
            let at = tasks
                .get(row.task_id.as_str())
                .and_then(|entry| entry.finished_at.as_deref())
                .and_then(parse);
            (at, row)
        });
    let latest = done
        .clone()
        .max_by_key(|(at, _)| *at)
        .map(|(_, r)| (r.dbnum, r.phase));
    let mut recent: Vec<_> = done
        .clone()
        .filter(|(_, r)| !r.task_id.trim().is_empty())
        .collect();
    recent.reverse();
    recent.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let mut recent_tasks = Vec::new();
    let mut ids = HashSet::new();
    for (_, row) in recent {
        if ids.insert(row.task_id.as_str()) {
            let entry = tasks.get(row.task_id.as_str()).copied();
            if entry.is_some_and(|e| !e.project.is_empty() && e.project != vm.project) {
                continue;
            }
            recent_tasks.push(TaskNotice::from_row(row, entry));
            if recent_tasks.len() == 20 {
                break;
            }
        }
    }
    let incident = done
        .filter(|(_, r)| {
            matches!(r.phase, Phase::Failed | Phase::Partial) && !r.task_id.trim().is_empty()
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, r)| (r.dbnum, r.task_id.clone()));
    crate::vm::QueueStatusVm {
        latest,
        project: vm.project.clone(),
        recent_tasks,
        incident,
        unavailable: vm.error.is_some() || vm.tasks_error.is_some(),
        active: all.iter().filter(|row| row.phase.active()).count(),
        paused: vm.paused(),
        filtered_out: filtered_out(vm),
        malformed: malformed(vm),
        dead_letters: dead_letters(vm),
        known: vm.loaded,
    }
}

// ================================================================ 房间泳道

/// 房间归属重算泳道的形态。它与 dbnum 列表**平级**，不挂在任何 dbnum 行下——
/// 房间任务的行 id 刻意不带 dbnum，那个字段是「最后一次触发来源」而非归属。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneState {
    /// `room_incremental` 关着。**只说这一句**，不摆一条永远是 0 的空泳道。
    Off,
    Converging,
    Waiting,
    Converged,
}

/// 等这么久还排不上就算饿着了。画板上 14 分钟是常态、47 分钟是饥饿态，
/// 阈值取在两者之间——它是一条界面提示线，不是服务端的什么承诺。
const STARVING_AFTER: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone)]
pub struct Lane {
    pub state: LaneState,
    /// 有没有过房间轮记录。没有的话下面那几个计数**一个都不许摆**——
    /// 「0 块面板待重算」和「从来没收过一轮」是两回事，前者是个没有出处的 0。
    pub seen: bool,
    pub panels: usize,
    pub elements: usize,
    pub dead_letters: usize,
    pub done: Option<u32>,
    pub total: Option<u32>,
    /// 现在 − 上一轮 `room_recalc` 的 `finished_at`。持久表没有时间戳，
    /// 「已等待多久」只能这么算。
    pub waited: Option<Duration>,
    pub starving: bool,
}

/// 房间泳道。`None` = 还没读到 `/health`，说不出开没开，那就一个字不提。
pub fn lane(vm: &Vm) -> Option<Lane> {
    let health = vm.health.as_ref()?;
    if !health.room_incremental {
        return Some(Lane {
            state: LaneState::Off,
            seen: false,
            panels: 0,
            elements: 0,
            dead_letters: 0,
            done: None,
            total: None,
            waited: None,
            starving: false,
        });
    }
    let task = vm.room_task();
    let counts = task.and_then(|t| t.detail).unwrap_or_default();
    let running = task.is_some_and(|t| t.state == "running");
    let waited = task.and_then(|t| t.finished_at.as_deref()).and_then(since);
    let live = counts.panels + counts.elements;
    let state = if running {
        LaneState::Converging
    } else if live > 0 {
        LaneState::Waiting
    } else {
        LaneState::Converged
    };
    Some(Lane {
        state,
        seen: task.is_some(),
        panels: counts.panels,
        elements: counts.elements,
        dead_letters: counts.dead_letters,
        done: task.and_then(|t| t.units_done),
        total: task.and_then(|t| t.total_units),
        // 饥饿只在「有活却排不上」时成立：已经收敛干净的泳道等再久也不算饿着。
        starving: state == LaneState::Waiting
            && waited.is_some_and(|elapsed| elapsed >= STARVING_AFTER),
        waited,
    })
}

/// 「本期不执行」那一格：阻断与排除的库。两者**不许合成一行**——阻断是出事了、
/// 排除是本来就不跑，混起来会把前者讲成后者。阻断排在前面。
pub fn not_running(vm: &Vm) -> Vec<&DbnumStatus> {
    let mut rows: Vec<&DbnumStatus> = vm
        .dbnums
        .iter()
        .filter(|db| db.blocked || db.excluded || db.not_in_project)
        .collect();
    rows.sort_by_key(|db| (!db.blocked, db.dbnum));
    rows
}

/// 「本期不执行」按三个理由分开数。**不许合成一个总数**——三档的出路完全不同：
/// 阻断要人去处理文件、够不着多半在别的项目目录里、排除本来就不在范围内。
/// 一个两三行高的框里滚着两百多行而标题只说「本期不执行」，等于没说（施工单 Q3）。
pub fn not_running_tally(rows: &[&DbnumStatus]) -> String {
    let blocked = rows.iter().filter(|db| db.blocked).count();
    let unreachable = rows
        .iter()
        .filter(|db| !db.blocked && db.not_in_project)
        .count();
    let excluded = rows.len() - blocked - unreachable;
    let mut parts = Vec::new();
    if blocked > 0 {
        parts.push(format!("{blocked} 个阻断"));
    }
    if unreachable > 0 {
        parts.push(format!("{unreachable} 个够不着"));
    }
    if excluded > 0 {
        parts.push(format!("{excluded} 个不在范围内"));
    }
    parts.join(" · ")
}

/// 筛选与搜索。**搜索时不受筛选芯片限制**——搜一个已完成的库却搜不到，
/// 会让人以为它不在队列里。
pub fn visible(all: &[RowVm], filter: Filter, search: &str) -> Vec<usize> {
    let needle = search.trim();
    let mut hits: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            if needle.is_empty() {
                filter.keeps(row)
            } else {
                row.dbnum.to_string().contains(needle)
            }
        })
        .map(|(i, _)| i)
        .collect();
    // 运行中置顶：队列再长也要一眼看得见现在在跑什么。
    hits.sort_by_key(|i| !all[*i].phase.running());
    hits
}

/// 每个库此刻在队列里的活（「提前执行」判据的材料，09-08 计划 D1 A）：按「这个库
/// 有没有活」收一份索引，不看「这一行是什么」——终态历史行旁边那枚按钮也要认得出
/// 同库还排着一条新的。运行中压过排队中；断线的 `Unknown` 也算占着队列：不知道它
/// 开没开始，就不许放行「再排一次」。
pub fn active_of(all: &[RowVm]) -> HashMap<u32, ActiveTask> {
    let mut active: HashMap<u32, ActiveTask> = HashMap::new();
    for r in all {
        if r.phase.running() {
            active.insert(r.dbnum, ActiveTask::Running);
        } else if matches!(r.phase, Phase::Queued | Phase::Unknown) {
            active
                .entry(r.dbnum)
                .or_insert(ActiveTask::Queued(r.position));
        }
    }
    active
}

/// [`active_of`] 从视图模型直接算的那一版。队列面板自己已经有行表，走 `active_of`；
/// 别处（模型更新窗的「库状态」页）没有行表，用这一条。
pub fn active_tasks(vm: &Vm) -> HashMap<u32, ActiveTask> {
    active_of(&rows(vm))
}

// ================================================================ 绘制状态

#[derive(Default)]
pub struct State {
    pub filter: Filter,
    pub search: String,
    reveal_task: Option<String>,
    // None for stand-alone inspectors. The workbench supplies its current dock controls.
    dock: Option<(bool, bool)>,
    /// 显式点过的展开箭头。默认展开与否按行的形态定，这里只记「与默认相反」的那些。
    toggled: std::collections::HashSet<String>,
    /// 已经按下重试、还没在快照里看到结果的单元（root_refno → 提交前 attempts）。
    ///
    /// 复活是一次写请求，回执 202 只表示「行改好了」，不表示生成跑完了——真值要等
    /// 下一拍轮询。中间这一拍按钮必须置灰：不灰的话人会连按，每按一次都是一次
    /// `revision + 1`，而界面上一点变化都没有。
    in_flight: HashMap<String, u32>,
}

impl State {
    /// 指定筛选芯片的一副新状态。宿主的「按失败筛选」入口与渲染取证测试都用它——
    /// `toggled` / `in_flight` 是私有的，外部拼不出结构体字面量。
    pub(crate) fn reveal(&mut self, task_id: String) {
        self.filter = Filter::All;
        self.search.clear();
        self.toggled.insert(task_id.clone());
        self.reveal_task = Some(task_id);
    }
    pub(crate) fn set_dock(&mut self, split: bool, expanded: bool) {
        self.dock = Some((split, expanded));
    }

    pub fn new(filter: Filter) -> Self {
        Self {
            filter,
            ..Self::default()
        }
    }

    /// 复活请求压根没发出去。成功那一半由快照自己收口（见 [`show`]），只有失败
    /// 需要宿主说一声——不然那枚按钮会一直灰着等一个永远不会来的变化。
    pub fn retry_failed(&mut self, root_refno: &str) {
        self.in_flight.remove(root_refno);
    }

    pub(crate) fn is_retrying(&self, root: &str) -> bool {
        self.in_flight.contains_key(root)
    }

    pub(crate) fn retry_notice(&mut self, vm: &Vm, notice: &TaskNotice, root: &str) -> Option<Cmd> {
        if self.is_retrying(root) || !vm.retry_current(notice.dbnum, root) {
            return None;
        }
        let unit = vm
            .notification_targets(notice)
            .into_iter()
            .find(|u| u.root_refno == root)?;
        self.in_flight.insert(root.into(), unit.attempts);
        Some(Cmd::RetryPendingUnit {
            dbnum: unit.dbnum,
            root_refno: root.to_owned(),
        })
    }

    pub(crate) fn settle_retries(&mut self, pending: &[PendingModelUnit]) {
        self.in_flight.retain(|root, attempts| {
            pending
                .iter()
                .any(|unit| &unit.root_refno == root && unit.attempts == *attempts)
        });
    }
}

impl State {
    /// 行内明细默认折叠，只有运行中那一行默认展开——与变化树已有的口径一致
    /// （会跑的摊开、不跑的收起）；队列是常驻视图，全部展开会把命令行和日志挤没。
    fn open(&self, row: &RowVm) -> bool {
        self.toggled.contains(&row.task_id) != row.phase.running()
    }

    /// 展开 / 收起一行——与点行首那枚箭头是同一件事。
    ///
    /// 公开给宿主与渲染取证测试：终态行默认收起，要验它展开后画了什么，只能先程序化
    /// 展开一次（`library/ui-render-verification.md` 第三个坑）。
    pub fn toggle(&mut self, task_id: &str) {
        if !self.toggled.remove(task_id) {
            self.toggled.insert(task_id.to_owned());
        }
    }
}

// ================================================================ 视图

pub fn show(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &Vm,
    state: &mut State,
    regen_busy: bool,
    cmds: &mut Vec<Cmd>,
) {
    egui::Frame::new().fill(t.bg_panel).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;

        if vm.monitoring_off {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.5 - d.px(32.0)).max(0.0));
                ui.label("手动取回模式不监控任务。");
                ui.add_space(d.px(6.0));
                if ui
                    .add(widgets::button(t, d, "开启后台监控").icon(ph::PLAY))
                    .clicked()
                {
                    cmds.push(Cmd::SetBackgroundMonitoring(true));
                }
            });
            return;
        }
        if !vm.loaded {
            return not_connected(ui, t, d, vm);
        }

        // 成功会清零 attempts；活跃欠账与死信都靠下一份快照的这个变化收口。
        state.settle_retries(&vm.pending);

        let all = rows(vm);
        let compact = state.dock.is_some() && ui.available_height() < d.px(310.0);
        if state.dock.is_some() {
            dock_controls(ui, t, d, vm, &all, state, cmds);
        }
        if !compact {
            queue_notices(ui, t, d, vm, cmds);
            summary_bar(ui, t, d, vm, &all, cmds);
            feed_banner(ui, t, d, vm, &all, cmds);
            if state.dock.is_none() {
                toolbar(ui, t, d, &all, state);
            }
        }
        let hits = visible(&all, state.filter, &state.search);
        let reveal = state.reveal_task.take();
        // 队列里有行要看的时候，贴底那两格放不下就让地方，列表至少留得下表头和一行（GitHub #30）。
        // 没有行就不用让，那两格照原样。
        let list_min = if hits.is_empty() {
            0.0
        } else {
            d.px(LIST_MIN)
        };
        // 泳道与「本期不执行」贴底：它们与 dbnum 列表平级，不该跟着列表一起滚走
        // ——一个库默默阻断好几周的时候，滚出视野就等于没说。
        let footer_top = if compact {
            None
        } else {
            footer(ui, t, d, vm, list_min)
        };
        // 列表区到贴底那一格为止还剩多高，以那一格实际开始画的地方为准，不问 `available_height`：
        // 那一格放不下的时候，egui 按「底边不动」把它的矩形截短，而这条底边是内容溢出之后的底，
        // 截完顶沿就比它实际开始画的地方低，溢出多少、剩余高度就多报多少（GitHub #29）。
        let room = |ui: &Ui| match footer_top {
            Some(top) => top - ui.cursor().top(),
            None => ui.available_height(),
        };
        // 「提前执行」的判据材料（09-08 计划 D1 A）：`/dbnums` 按库、行表按「这个库
        // 有没有活」各收一份索引。空表 = 老服务端没给判据，操作列整列不画（D7）。
        let actions = !vm.dbnums.is_empty();
        let dbs: HashMap<u32, &DbnumStatus> =
            vm.dbnums.iter().map(|db| (db.dbnum, db)).collect();
        let active = active_of(&all);
        // 面板矮到连表头都放不下的时候不画它：硬画会盖住贴底的那一格（GitHub #29）。
        // 有行的时候地方先给行：表头和一行都放得下才画表头（GitHub #30）。
        let header_needs = if hits.is_empty() {
            d.px(HEADER_H)
        } else {
            d.px(LIST_MIN)
        };
        if room(ui) >= header_needs {
            header(ui, t, d, actions);
        }

        if hits.is_empty() {
            // 空的时候不进滚动区：滚动区再矮也要占一截高度，面板矮了它会把这句话画到贴底的那一格上（GitHub #29）。
            return empty_note(ui, t, d, vm, state, room(ui));
        }
        ScrollArea::vertical()
            .id_salt("task-queue-rows")
            .auto_shrink([false, false])
            // 面板矮的时候列表缩到剩下的高度里滚，不压到贴底的那一格上。
            .min_scrolled_height(0.0)
            .max_height(room(ui).max(0.0))
            .show(ui, |ui| {
                for i in hits {
                    let row = &all[i];
                    let open = if state.dock.is_some() {
                        state.toggled.contains(&row.task_id)
                    } else {
                        state.open(row)
                    };
                    let gate = dbs
                        .get(&row.dbnum)
                        .map(|db| early_run(db, active.get(&row.dbnum).copied()))
                        .unwrap_or(EarlyRun::Hidden);
                    let rebuild = dbs
                        .get(&row.dbnum)
                        .map(|db| model_rebuild(db, vm.active_model_rebuild(row.dbnum)))
                        .unwrap_or(ModelRebuild::Hidden);
                    let cleanup = dbs
                        .get(&row.dbnum)
                        .map(|db| {
                            model_cleanup(
                                db,
                                vm.active_model_rebuild(row.dbnum),
                                vm.active_data_task(row.dbnum),
                                regen_busy,
                            )
                        })
                        .unwrap_or(ModelCleanup::Hidden);
                    let (resp, note_fits) = queue_row(
                        ui,
                        t,
                        d,
                        row,
                        vm.paused(),
                        open,
                        actions,
                        &gate,
                        &rebuild,
                        &cleanup,
                        vm,
                        cmds,
                    );
                    if reveal.as_deref() == Some(row.task_id.as_str()) {
                        resp.scroll_to_me(Some(Align::Min));
                    }
                    resp.context_menu(|ui| {
                        if !row.task_id.is_empty() && ui.button("跟踪此任务").clicked() {
                            cmds.push(Cmd::TrackTask {
                                task_id: row.task_id.clone(),
                                dbnum: row.dbnum,
                            });
                            ui.close();
                        }
                    });
                    if resp.clicked() {
                        state.toggle(&row.task_id);
                    }
                    if !note_fits && compact && !open {
                        resp.on_hover_text(&row.note);
                    } else if !note_fits {
                        sub_line(ui, t, d, &row.note, row.note_tone == Status::Error);
                    }
                    if open {
                        // 明细里的控件也按 task_id 定号，理由同 `row_id`：那枚「重试」
                        // 按错行不是显示问题，服务端会真的去重跑一遍生成。

                        if state.dock.is_some() && !row.task_id.is_empty() {
                            ui.horizontal(|ui| {
                                ui.add_space(d.px(12.));
                                if ui.button(format!("{}  跟踪此任务", ph::STACK)).clicked() {
                                    cmds.push(Cmd::TrackTask {
                                        task_id: row.task_id.clone(),
                                        dbnum: row.dbnum,
                                    });
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&row.task_id)
                                            .font(Font::mono_micro(d))
                                            .color(t.text_muted),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&row.task_id);
                            });
                        }
                        let in_flight = &mut state.in_flight;
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .scope_id(egui::Id::unique(("task-queue-detail", row.task_id.as_str()))),
                            |ui| row_detail(ui, t, d, vm, row, in_flight, cmds),
                        );
                    }
                }
                ui.add_space(d.px(8.0));
            });
    });
}

fn service_status_banners(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm) {
    match vm.identity_status() {
        IdentityStatus::Match => {}
        IdentityStatus::Legacy => hint_banner(
            ui,
            t,
            d,
            Status::Warn,
            ph::WARNING,
            "当前数据源或模型服务未返回完整身份，无法校验固定服务范围；旧服务仍按兼容模式运行。",
        ),
        IdentityStatus::Mismatch => {
            let service = vm.health.as_ref().unwrap();
            hint_banner(
                ui,
                t,
                d,
                Status::Error,
                ph::X_CIRCLE,
                &format!(
                    "模型服务范围不匹配，写操作已禁用。本地：{} {} {}；服务：{} {} {}。",
                    vm.project,
                    normalize_mdb(&vm.mdb),
                    vm.namespace,
                    service.project,
                    normalize_mdb(service.mdb.as_deref().unwrap_or_default()),
                    service.namespace.as_deref().unwrap_or_default()
                ),
            );
        }
    }
    if let Some(health) = vm
        .health
        .as_ref()
        .filter(|health| health.worker_alive == Some(false))
    {
        let idle = health
            .worker_idle_secs
            .map(|seconds| format!("，最后心跳距今 {seconds} 秒"))
            .unwrap_or_default();
        hint_banner(
            ui,
            t,
            d,
            Status::Error,
            ph::X_CIRCLE,
            &format!("增量 worker 未存活{idle}：队列可以查看，但新批次不会被处理。"),
        );
    } else if vm.execution_blocked_reason().is_some() {
        // worker 没死，是压根没起：服务以 direct 形态运行。预览照常，执行入队后
        // 没人出队——不出声的话人只会看见一行永远「排队中」。
        hint_banner(
            ui,
            t,
            d,
            Status::Warn,
            ph::WARNING,
            "模型服务以 direct 形态运行、未启动数据批次 worker：预览可用，执行不可用（入队的批次不会被处理）。",
        );
    }
    // 目录库不进数据批次，队列里没有它们的行：目录改了之后模型凭什么在重算、
    // 又为什么重算得比预期多，只有这一句说得出来。
    if let Some(line) = vm
        .health
        .as_ref()
        .and_then(|health| health.catalogue_reconcile.as_ref())
        .and_then(CatalogueReconcile::degraded_line)
    {
        hint_banner(ui, t, d, Status::Warn, ph::WARNING, &line);
    }
}

/// 还没取到过一次快照。**不画一个空队列**——空队列和连不上服务是两件事。
fn not_connected(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() / 2.0 - d.px(48.0)).max(d.px(32.0)));
        ui.spacing_mut().item_spacing.y = d.px(8.0);
        match vm.error.as_deref() {
            Some(error) => {
                ui.label(
                    RichText::new(ph::PLUGS)
                        .font(FontId::new(d.px(24.0), FontFamily::Proportional))
                        .color(t.warn),
                );
                ui.label(
                    RichText::new(vm.offline_title())
                        .font(Font::strong(d))
                        .color(t.text_secondary),
                );
                ui.label(RichText::new(error).font(Font::meta(d)).color(t.text_muted));
                if let Some(line) = vm.offline_reassurance() {
                    ui.label(RichText::new(line).font(Font::meta(d)).color(t.text_muted));
                }
            }
            None => {
                ui.add(egui::Spinner::new().size(d.px(22.0)).color(t.accent));
                ui.label(
                    RichText::new("正在读取任务队列…")
                        .font(Font::strong(d))
                        .color(t.text_secondary),
                );
            }
        }
    });
}

/// 列表里一行都没有的时候说一句。`room` 是到贴底那一格为止还剩的高度。
fn empty_note(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm, state: &State, room: f32) {
    let text = if !state.search.trim().is_empty() {
        format!("没有 dbnum 含「{}」的批次。", state.search.trim())
    } else if state.filter == Filter::Changed && !vm.queue.rows.is_empty() {
        "本项目没有还没干完的批次。切到「全部」看历史。".to_owned()
    } else {
        "队列是空的：没有待应用的会话，也没有排队中的数据批次。".to_owned()
    };
    // 面板矮的时候上面的留白让出来；连一行字都放不下就不画，免得压到贴底的那一格上。
    let line = layout(ui, &text, Font::meta(d)).size().y;
    if room < line {
        return;
    }
    ui.add_space(d.px(24.0).min((room - line) / 2.0));
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).font(Font::meta(d)).color(t.text_muted));
    });
}

/// 暂停横幅。**文案只能说「不再出队」**——正在跑的那条停不了，服务端没有中止接口。
fn paused_banner(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm, cmds: &mut Vec<Cmd>) {
    let (fg, bg) = t.status(Status::Warn);
    let rect = strip_rect(ui, t, d.px(40.0), bg);
    let mut ui = child(ui, rect.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
    ui.spacing_mut().item_spacing.x = d.px(8.0);
    let (mark, _) = ui.allocate_exact_size(vec2(d.px(15.0), d.px(15.0)), Sense::hover());
    glyph(&ui, mark.center(), ph::PAUSE_CIRCLE, d.px(15.0), fg);
    // 面板窄的时候这句话让着右边的按钮：放不下的部分截掉、进悬停，不画到按钮上面去（GitHub #29）。
    let resume = widgets::button(t, d, "恢复队列").icon(ph::PLAY);
    let room = (ui.available_width() - resume.desired_width(&ui) - d.px(12.0)).max(0.0);
    ui.allocate_ui_with_layout(
        vec2(room, rect.height()),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "队列已暂停 · 不再出队。正在跑的这一批会跑完为止——服务端没有中止接口。",
                    )
                    .font(Font::strong(d))
                    .color(fg),
                )
                .truncate(),
            );
        },
    );
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui.add_enabled(vm.can_mutate(), resume).clicked() {
            cmds.push(Cmd::SetQueuePaused(false));
        }
    });
}

/// 服务重启过、这条队列是按水位重建的。
///
/// 判据：最早那条活动行的入队时刻落在进程启动之后 2 分钟内——那批行是启动扫描
/// 按水位重新发现出来的，不是运行期间新存的会话。
fn rebuilt(vm: &Vm) -> bool {
    let Some(health) = vm.health.as_ref() else {
        return false;
    };
    let Some(started) = parse(&health.started_at) else {
        return false;
    };
    let tasks = index_tasks(vm);
    vm.queue.rows.iter().any(|row| {
        tasks
            .get(row.task_id.as_str())
            .and_then(|entry| parse(&entry.created_at))
            .is_some_and(|at| {
                let gap = at.signed_duration_since(started);
                gap.num_seconds() >= 0 && gap.num_seconds() <= 120
            })
    })
}

fn rebuilt_banner(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm) {
    let at = vm
        .health
        .as_ref()
        .and_then(|h| hhmm(&h.started_at))
        .unwrap_or_else(|| "不明时刻".into());
    // 后半句不许省：省了就等于把重建的队列装成一直在那儿。
    hint_banner(
        ui,
        t,
        d,
        Status::Neutral,
        ph::ARROW_COUNTER_CLOCKWISE,
        &format!(
            "服务 {at} 重启过，这条队列是按水位重建的；排队时长从重启起算，重启前排了多久已无从得知。"
        ),
    );
}

/// 执行类按钮灰着时的悬停说明：先说服务不会消化（那是真正的原因），再说身份。
fn execution_disabled_hint(vm: &Vm) -> &'static str {
    vm.execution_blocked_reason()
        .unwrap_or("当前数据源身份未就绪，或与模型服务固定范围不一致")
}

fn hint_banner(ui: &mut Ui, t: &Tokens, d: Density, tone: Status, icon: &str, text: &str) {
    let (fg, _) = t.status(tone);
    let rect = strip_rect(ui, t, d.px(28.0), t.bg_header);
    let mut ui = child(ui, rect.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
    ui.spacing_mut().item_spacing.x = d.px(8.0);
    let (mark, _) = ui.allocate_exact_size(vec2(d.px(13.0), d.px(13.0)), Sense::hover());
    glyph(&ui, mark.center(), icon, d.px(13.0), fg);
    ui.label(
        RichText::new(text)
            .font(Font::meta(d))
            .color(t.text_secondary),
    );
}

/// 顶栏：左边几个计数，右边几枚控制按钮。明细通道断开时的那一句不在这一行，见 [`feed_banner`]。
///
/// 一行放不下时不许叠着画（GitHub #29）：先让按钮只留图标、名字进悬停；还放不下，按钮另起一行。
fn summary_bar(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm, all: &[RowVm], cmds: &mut Vec<Cmd>) {
    let running = all.iter().filter(|r| r.phase.running()).count();
    let queued = all.iter().filter(|r| r.phase == Phase::Queued).count();
    let rect = strip_rect(ui, t, d.px(38.0), t.bg_panel);
    let mut row = child(ui, rect.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
    row.spacing_mut().item_spacing.x = d.px(6.0);

    count_dot(&mut row, t, d, t.accent, &format!("运行 {running}"));
    row.add_space(d.px(8.0));
    let (queued_color, queued_label) = if vm.paused() {
        (t.warn, format!("已暂停 {queued}"))
    } else {
        (t.text_muted, format!("排队 {queued}"))
    };
    count_dot(&mut row, t, d, queued_color, &queued_label);
    if let Some(health) = &vm.health {
        let (color, label) = if health.sync_live {
            (t.success, "自动监听中")
        } else {
            (t.warn, "仅手动扫描")
        };
        row.add_space(d.px(8.0));
        count_dot(&mut row, t, d, color, label);
    }
    if let Some(rooms) = vm.rooms_pending() {
        row.add_space(d.px(8.0));
        count_dot(&mut row, t, d, t.warn, &format!("房间待收敛 {rooms}"));
    }
    // 死信不与「排队」并列：那一格是「等着轮到」，这一格是「不会再轮到了」。
    let dead = dead_letters(vm);
    if dead > 0 {
        row.add_space(d.px(8.0));
        count_dot(&mut row, t, d, t.danger, &format!("已放弃 {dead}"));
    }
    // 浏览器端本来就不收逐单元明细：常驻说一句，原因进悬停。它不是故障，不另占一条提示。
    if let Feed::NotSubscribed(reason) = &vm.feed {
        row.add_space(d.px(8.0));
        count_dot(&mut row, t, d, t.text_muted, "不订阅逐单元明细").on_hover_text(reason.as_str());
    }

    let buttons = bar_buttons(vm);
    let labeled = buttons_width(&row, t, d, &buttons, true);
    let icons = buttons_width(&row, t, d, &buttons, false);
    // 计数画完之后这一行还剩多宽；留一个空当，别让两边贴上。
    let room = row.available_width() - d.px(10.0);
    match buttons_placement(room, labeled, icons) {
        ButtonsPlacement::SameRow { labels } => {
            row.with_layout(Layout::right_to_left(Align::Center), |ui| {
                paint_bar_buttons(ui, t, d, buttons, labels, cmds);
            });
        }
        ButtonsPlacement::NextRow => {
            let rect = strip_rect(ui, t, d.px(38.0), t.bg_panel);
            let mut row = child(ui, rect.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
            row.spacing_mut().item_spacing.x = d.px(6.0);
            let labels = labeled <= row.available_width();
            row.with_layout(Layout::right_to_left(Align::Center), |ui| {
                paint_bar_buttons(ui, t, d, buttons, labels, cmds);
            });
        }
    }
}

/// 顶栏右边的一枚按钮：名字、图标、点了发什么，悬停时说什么。
struct BarButton {
    label: &'static str,
    icon: &'static str,
    enabled: bool,
    hint: Option<&'static str>,
    disabled_hint: Option<&'static str>,
    cmd: Cmd,
}

/// 顶栏的按钮，按从右往左的顺序。
fn bar_buttons(vm: &Vm) -> Vec<BarButton> {
    let pause = if vm.paused() {
        BarButton {
            label: "恢复队列",
            icon: ph::PLAY,
            enabled: vm.can_mutate(),
            hint: None,
            disabled_hint: None,
            cmd: Cmd::SetQueuePaused(false),
        }
    } else {
        BarButton {
            label: "暂停队列",
            icon: ph::PAUSE,
            enabled: vm.can_mutate(),
            hint: Some("只挡出队；正在跑的那一批会跑完为止"),
            disabled_hint: None,
            cmd: Cmd::SetQueuePaused(true),
        }
    };
    vec![
        pause,
        BarButton {
            label: "立刻扫一遍",
            icon: ph::ARROWS_CLOCKWISE,
            enabled: vm.can_execute(),
            hint: Some("不插队，只是别等下一个 30 秒轮询"),
            disabled_hint: Some(execution_disabled_hint(vm)),
            cmd: Cmd::ScanNow,
        },
        BarButton {
            label: "重新生成房间",
            icon: ph::HOUSE,
            enabled: vm.can_execute(),
            hint: Some(
                "清空全库房间归属，重建房间参照模型并逐库重算房间关系；重建期间的生成请求会被拒绝",
            ),
            disabled_hint: Some(execution_disabled_hint(vm)),
            cmd: Cmd::RebuildRooms,
        },
    ]
}

fn bar_button<'a>(t: &'a Tokens, d: Density, button: &BarButton, labels: bool) -> widgets::Btn<'a> {
    widgets::button(t, d, if labels { button.label } else { "" }).icon(button.icon)
}

/// 这几枚按钮排成一行要多宽；`labels` = 带不带文字。
fn buttons_width(ui: &Ui, t: &Tokens, d: Density, buttons: &[BarButton], labels: bool) -> f32 {
    let each: f32 = buttons
        .iter()
        .map(|button| bar_button(t, d, button, labels).desired_width(ui))
        .sum();
    each + ui.spacing().item_spacing.x * buttons.len().saturating_sub(1) as f32
}

/// 顶栏右边那几枚按钮放哪儿。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonsPlacement {
    /// 与计数同一行；`labels` = 带不带文字。
    SameRow { labels: bool },
    /// 只留图标也放不下：另起一行。
    NextRow,
}

/// `room` 是画完计数之后这一行还剩的宽度，`labeled` / `icons` 是按钮带文字、只留图标时各要多宽。
fn buttons_placement(room: f32, labeled: f32, icons: f32) -> ButtonsPlacement {
    if labeled <= room {
        ButtonsPlacement::SameRow { labels: true }
    } else if icons <= room {
        ButtonsPlacement::SameRow { labels: false }
    } else {
        ButtonsPlacement::NextRow
    }
}

/// 画顶栏的按钮。只留图标时把名字垫在悬停那句话前面，不然光看图标认不出是哪一枚。
fn paint_bar_buttons(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    buttons: Vec<BarButton>,
    labels: bool,
    cmds: &mut Vec<Cmd>,
) {
    for button in buttons {
        let label = button.label;
        let named = |text: Option<&str>| match (labels, text) {
            (true, text) => text.map(str::to_owned),
            (false, Some(text)) => Some(format!("{label}：{text}")),
            (false, None) => Some(label.to_owned()),
        };
        let mut resp = ui.add_enabled(button.enabled, bar_button(t, d, &button, labels));
        if let Some(text) = named(button.hint) {
            resp = resp.on_hover_text(text);
        }
        if let Some(text) = named(button.disabled_hint) {
            resp = resp.on_disabled_hover_text(text);
        }
        if resp.clicked() {
            cmds.push(button.cmd);
        }
    }
}

/// 明细通道断开时顶栏下面的一条：说断开了、缺多少条，右边是重连。
///
/// 断线降级的是明细区，不是进度：计数走轮询，连接断了照样准（ADR-0007）。
/// 这一句自己占一行，不挤在顶栏里：顶栏放不下的时候，它正是不能看不清的那一句（GitHub #29）。
fn feed_banner(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm, all: &[RowVm], cmds: &mut Vec<Cmd>) {
    let Feed::Down(reason) = &vm.feed else {
        return;
    };
    let behind: u64 = all.iter().map(|r| r.behind_events).sum();
    let rect = strip_rect(ui, t, d.px(38.0), t.bg_header);
    let mut row = child(ui, rect.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
    row.spacing_mut().item_spacing.x = d.px(8.0);
    let (mark, _) = row.allocate_exact_size(vec2(d.px(13.0), d.px(13.0)), Sense::hover());
    glyph(&row, mark.center(), ph::WARNING, d.px(13.0), t.warn);
    // 面板再窄，这句话也让着右边的按钮：放不下的部分截掉、进悬停。
    let reconnect = widgets::button(t, d, "重连明细").icon(ph::PLUGS);
    let room = (row.available_width() - reconnect.desired_width(&row) - d.px(12.0)).max(0.0);
    row.allocate_ui_with_layout(
        vec2(room, rect.height()),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(format!("实时通道断开 · 本端落后 {behind} 条明细"))
                        .font(Font::meta(d))
                        .color(t.warn),
                )
                .truncate(),
            );
        },
    );
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui.add(reconnect).on_hover_text(reason.as_str()).clicked() {
            cmds.push(Cmd::ReconnectQueueFeed);
        }
    });
}

fn count_dot(ui: &mut Ui, t: &Tokens, d: Density, color: Color32, text: &str) -> egui::Response {
    let (mark, _) = ui.allocate_exact_size(vec2(d.px(8.0), d.px(8.0)), Sense::hover());
    ui.painter().circle_filled(mark.center(), d.px(3.5), color);
    ui.label(
        RichText::new(text)
            .font(Font::meta(d))
            .color(t.text_secondary),
    )
}

/// 工具行：搜索框 + 筛选芯片 + 右侧「显示 N / 共 M」。
fn queue_notices(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm, cmds: &mut Vec<Cmd>) {
    service_status_banners(ui, t, d, vm);
    if vm.paused() {
        paused_banner(ui, t, d, vm, cmds);
    }
    if rebuilt(vm) {
        rebuilt_banner(ui, t, d, vm);
    }
    if let Some(error) = vm.error.as_deref() {
        hint_banner(
            ui,
            t,
            d,
            Status::Warn,
            ph::WARNING,
            &format!("队列状态查询暂时失败：{error}。下面这份是上一次取到的快照。"),
        );
    }
    if let Some(error) = vm.tasks_error.as_deref() {
        hint_banner(
            ui,
            t,
            d,
            Status::Warn,
            ph::WARNING,
            &format!(
                "任务表暂时读不到：{error}。队列行是新的；计时、进度分母与终态历史沿用上一份快照。"
            ),
        );
    }
}

// Keep all controls reachable without taking a row from the task list.
fn compact_status(vm: &Vm) -> &'static str {
    if vm.identity_status() == IdentityStatus::Mismatch {
        return "范围不符";
    }
    if vm
        .health
        .as_ref()
        .is_some_and(|h| h.worker_alive == Some(false))
    {
        return "服务离线";
    }
    if vm.execution_blocked_reason().is_some() {
        return "只读预览";
    }
    if vm.error.is_some() || vm.tasks_error.is_some() {
        return "快照过期";
    }
    if vm.paused() {
        return "已暂停";
    }
    if matches!(vm.feed, Feed::Down(_)) {
        return "明细断开";
    }
    if vm
        .health
        .as_ref()
        .and_then(|h| h.catalogue_reconcile.as_ref())
        .and_then(CatalogueReconcile::degraded_line)
        .is_some()
    {
        return "目录异常";
    }
    if dead_letters(vm) > 0 {
        return "有失败";
    }
    if rebuilt(vm) {
        return "队列已重建";
    }
    if vm.identity_status() == IdentityStatus::Legacy {
        return "兼容模式";
    }
    ""
}

fn dock_controls(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &Vm,
    all: &[RowVm],
    state: &mut State,
    cmds: &mut Vec<Cmd>,
) {
    let (split, expanded) = state.dock.unwrap_or_default();
    let strip = strip_rect(ui, t, d.px(34.), t.bg_panel);
    let mut row = child(ui, strip.shrink2(vec2(d.px(8.), 0.)), Align::Center);
    row.spacing_mut().item_spacing.x = d.px(5.);
    let n = all.iter().filter(|r| r.phase.running()).count();
    let pending = all.iter().filter(|r| r.phase == Phase::Queued).count();
    let status = compact_status(vm);
    let width = row.available_width() / d.scale();
    if width > 420. {
        row.add(
            egui::TextEdit::singleline(&mut state.search)
                .desired_width(d.px(if width < 740. { 100. } else { 145. }))
                .font(Font::mono_meta(d))
                .hint_text("搜索设计库号"),
        );
    }
    if width > 695. {
        for filter in Filter::ALL {
            if row
                .add(widgets::chip(
                    t,
                    d,
                    filter.label(),
                    state.filter == filter && state.search.trim().is_empty(),
                ))
                .clicked()
            {
                state.filter = filter;
                state.search.clear();
            }
        }
    } else if width > 420. {
        row.menu_button(state.filter.label(), |ui| {
            for filter in Filter::ALL {
                if ui
                    .selectable_label(filter == state.filter, filter.label())
                    .clicked()
                {
                    state.filter = filter;
                    state.search.clear();
                    ui.close();
                }
            }
        });
    }
    if width > 935. {
        row.add_space(d.px(8.));
        count_dot(&mut row, t, d, t.accent, &format!("运行 {n}"));
        count_dot(&mut row, t, d, t.text_muted, &format!("排队 {pending}"));
    }
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .add(widgets::tool_btn(
                t,
                d,
                if expanded {
                    ph::ARROWS_IN_SIMPLE
                } else {
                    ph::ARROWS_OUT_SIMPLE
                },
                expanded,
            ))
            .on_hover_text(if expanded {
                "还原队列"
            } else {
                "展开队列"
            })
            .clicked()
        {
            cmds.push(Cmd::ToggleQueueHeight);
        }
        let label = if status.is_empty() {
            RichText::new(format!("更多  {}", ph::CARET_DOWN)).color(t.text_secondary)
        } else {
            RichText::new(format!("{status}  {}", ph::CARET_DOWN)).color(t.warn)
        };
        ui.menu_button(label, |ui| {
            ui.set_min_width(d.px(218.));
            ui.spacing_mut().item_spacing.y = d.px(3.);
            if !status.is_empty() {
                ui.set_max_width(d.px(335.));
                service_status_banners(ui, t, d, vm);
                if rebuilt(vm) {
                    rebuilt_banner(ui, t, d, vm);
                }
            }
            if ui
                .button(if split {
                    "合并命令行"
                } else {
                    "并排显示命令行"
                })
                .clicked()
            {
                cmds.push(Cmd::ToggleCommandSplit);
                ui.close();
            }
            if ui.button("作业跟踪").clicked() {
                cmds.push(Cmd::FocusPane(crate::workbench::Pane::Jobs));
                ui.close();
            }
            if ui.button("查看日志").clicked() {
                cmds.push(Cmd::FocusPane(crate::workbench::Pane::Logs));
                ui.close();
            }
            if ui
                .button("切换为手动取回")
                .on_hover_text("关闭后台监控，仍可手动取回工作")
                .clicked()
            {
                cmds.push(Cmd::SetBackgroundMonitoring(false));
                ui.close();
            }
            ui.separator();
            for b in bar_buttons(vm) {
                let resp = ui
                    .add_enabled(
                        b.enabled,
                        egui::Button::new(format!("{}  {}", b.icon, b.label)),
                    )
                    .on_hover_text(b.hint.unwrap_or(b.label))
                    .on_disabled_hover_text(b.disabled_hint.unwrap_or("当前服务不可操作"));
                if resp.clicked() {
                    cmds.push(b.cmd);
                    ui.close();
                }
            }
            if let Feed::Down(reason) = &vm.feed
                && ui.button("重连明细").on_hover_text(reason).clicked()
            {
                cmds.push(Cmd::ReconnectQueueFeed);
                ui.close();
            }
            ui.separator();
            for msg in [vm.error.as_deref(), vm.tasks_error.as_deref()]
                .into_iter()
                .flatten()
            {
                ui.add(egui::Label::new(RichText::new(msg).color(t.warn)).wrap());
            }
            let excluded = not_running(vm);
            if !excluded.is_empty() {
                ui.menu_button(format!("本期不执行 · {}", excluded.len()), |ui| {
                    ui.label(not_running_tally(&excluded));
                    ScrollArea::vertical()
                        .max_height(d.px(250.))
                        .show(ui, |ui| {
                            ui.set_min_width(d.px(335.));
                            for db in &excluded {
                                excluded_row(ui, t, d, db);
                            }
                        });
                });
            }
            if let Some(lane) = lane(vm) {
                ui.menu_button("房间归属重算", |ui| {
                    ui.set_min_width(d.px(345.));
                    room_lane(ui, t, d, &lane, true);
                });
            }
            if width <= 420. {
                toolbar(ui, t, d, all, state);
            }
            ui.label(format!("运行 {n} · 排队 {pending} · 共 {} 条", all.len()));
            if vm.pending_unsupported {
                ui.label(
                    RichText::new("当前服务不提供待更新单元明细")
                        .font(Font::micro(d))
                        .color(t.text_muted),
                );
            }
        });
        if ui.available_width() > d.px(40.)
            && ui
                .add(widgets::tool_btn(t, d, ph::SPLIT_VERTICAL, split))
                .on_hover_text(if split {
                    "合并命令行"
                } else {
                    "并排显示命令行"
                })
                .clicked()
        {
            cmds.push(Cmd::ToggleCommandSplit);
        }
        if ui.available_width() > d.px(175.) {
            let buttons = bar_buttons(vm).into_iter().take(2).collect();
            paint_bar_buttons(ui, t, d, buttons, ui.available_width() >= d.px(226.), cmds);
        }
    });
}

fn toolbar(ui: &mut Ui, t: &Tokens, d: Density, all: &[RowVm], state: &mut State) {
    let rect = strip_rect(ui, t, d.px(34.0), t.bg_panel);
    let mut ui = child(ui, rect.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
    ui.spacing_mut().item_spacing.x = d.px(4.0);

    ui.add(
        egui::TextEdit::singleline(&mut state.search)
            .desired_width(d.px(190.0))
            .font(Font::mono_meta(d))
            .hint_text("搜 dbnum"),
    );
    ui.add_space(d.px(6.0));
    for filter in Filter::ALL {
        if ui
            .add(widgets::chip(
                t,
                d,
                filter.label(),
                state.filter == filter && state.search.trim().is_empty(),
            ))
            .clicked()
        {
            state.filter = filter;
            state.search.clear();
        }
    }

    let shown = visible(all, state.filter, &state.search).len();
    // 右边这句放不下就说短的，短的也放不下就不说：不许画到左边的筛选上面去（GitHub #29）。
    let full = format!("显示 {shown} / 队列与历史共 {} 条", all.len());
    let short = format!("{shown} / {}", all.len());
    let room = ui.available_width() - d.px(8.0);
    let fits = |text: &str| layout(&ui, text, Font::mono_micro(d)).size().x <= room;
    let said = if fits(&full) {
        Some(full.clone())
    } else if fits(&short) {
        Some(short)
    } else {
        None
    };
    if let Some(said) = said {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let resp = ui.label(
                RichText::new(said.as_str())
                    .font(Font::mono_micro(d))
                    .color(t.text_muted),
            );
            if said != full {
                resp.on_hover_text(full);
            }
        });
    }
}

/// 列表里表头与一行的高度（逻辑像素）。
const HEADER_H: f32 = 26.0;
const ROW_H: f32 = 30.0;
/// 队列里有行时列表至少留这么高：表头加一行。
const LIST_MIN: f32 = HEADER_H + ROW_H;
/// 贴底那两格的尺寸：房间那一格的标题行与它下面的一格；「本期不执行」的标题行、一行、列表框。
const LANE_HEAD: f32 = 26.0;
const LANE_BODY: f32 = 48.0;
const EXCLUDED_HEAD: f32 = 24.0;
const EXCLUDED_ROW: f32 = 24.0;
/// 列表框照一直以来画出来的高度定。原先写的是「84 封顶」，可滚动区按贴底那一格上一帧的高度取，从来取不到 84，
/// 画出来的一直是它的默认下限 64。面板够高、队列是空的时候要与原先看上去一样（GitHub #30），就是这个数。
const EXCLUDED_LIST: f32 = 64.0;

/// 贴底那两格这一帧各画成什么样。
#[derive(Debug, Clone, Copy, PartialEq)]
struct FooterShape {
    /// 房间那一格带不带标题行下面的计数与说明。
    lane_body: bool,
    /// 「本期不执行」的列表框多高；0 = 只留标题行。
    excluded_list: f32,
}

/// 贴底那两格让不让地方。`avail` 是它们上面几条画完之后面板还剩的高度，`list_min` 是要给列表留的
/// 高度（队列里没有行就是 0：没有东西要看，两格照原样）。
///
/// 放得下就照原样。放不下按这个顺序让：先缩「本期不执行」的列表，至少留一行；再把房间那一格收成
/// 标题行；还不够，列表框也收起来。两格的标题行不让——有库被阻断这件事不能看不见（GitHub #30）。
fn footer_shape(d: Density, avail: f32, list_min: f32, lane: bool, excluded: usize) -> FooterShape {
    let has_excluded = excluded > 0;
    let lane_head = if lane { d.px(LANE_HEAD) } else { 0.0 };
    let lane_body = if lane { d.px(LANE_BODY) } else { 0.0 };
    let excluded_head = if has_excluded {
        d.px(EXCLUDED_HEAD)
    } else {
        0.0
    };
    let full = if has_excluded {
        d.px(EXCLUDED_LIST)
    } else {
        0.0
    };
    let one = if has_excluded {
        d.px(EXCLUDED_ROW)
    } else {
        0.0
    };
    let heads = lane_head + excluded_head;
    let budget = avail - list_min;
    if list_min <= 0.0 || heads + lane_body + full <= budget {
        return FooterShape {
            lane_body: lane,
            excluded_list: full,
        };
    }
    // 列表框的高度取整到像素。
    let list = (budget - heads - lane_body).floor().clamp(one, full);
    if heads + lane_body + list <= budget {
        return FooterShape {
            lane_body: lane,
            excluded_list: list,
        };
    }
    let list = (budget - heads).floor().clamp(one, full);
    if heads + list <= budget {
        return FooterShape {
            lane_body: false,
            excluded_list: list,
        };
    }
    FooterShape {
        lane_body: false,
        excluded_list: 0.0,
    }
}

/// 贴底的两格：房间归属重算泳道 + 本期不执行。都与 dbnum 列表平级。
///
/// `list_min` 是要给列表留的高度，放不下时这两格怎么让见 [`footer_shape`]。
/// 回它实际画到的最上沿；没有这两格就是 `None`。列表区按这个数留地方。
fn footer(ui: &mut Ui, t: &Tokens, d: Density, vm: &Vm, list_min: f32) -> Option<f32> {
    let lane = lane(vm);
    let excluded = not_running(vm);
    if lane.is_none() && excluded.is_empty() {
        return None;
    }
    let shape = footer_shape(
        d,
        ui.available_height(),
        list_min,
        lane.is_some(),
        excluded.len(),
    );
    // egui 照上一帧记下的高度摆这一格。这个高度记在面板自己的 id 底下：所在 `Ui` 的作用域 id 加上面板的名字。
    const NAME: &str = "task-queue-footer";
    let placed =
        egui::PanelState::load(ui.ctx(), ui.scope_id().with(NAME)).map(|state| state.size().y);
    let shown = egui::Panel::bottom(NAME)
        .frame(egui::Frame::new().fill(t.bg_panel))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            if let Some(lane) = lane {
                room_lane(ui, t, d, &lane, shape.lane_body);
            }
            if !excluded.is_empty() {
                excluded_block(ui, t, d, &excluded, shape.excluded_list);
            }
            ui.min_rect().top()
        });
    // 这一格的高度变了（列表里刚有行、刚空了，或者面板被拉高拉矮）：这一帧它还摆在照旧高度算的位置上，
    // 下一帧才归位。催一帧，不然要等到下一次有事才动，这期间它与列表之间不是空着一截就是压着。
    if placed.is_none_or(|height| (height - shown.response.rect.height()).abs() > 0.5) {
        ui.ctx().request_repaint();
    }
    Some(shown.inner)
}

const LANE_OFF: &str = "房间增量没开（room_incremental = false），本项目当前不做增量房间归属重算。";
const LANE_UNSEEN: &str = "房间增量开着，但还没有过房间轮记录——待重算的数量随第一轮任务带出来。";
const LANE_STARVING: &str =
    "队列一直不空，房间收敛排不上。这段窗口里材料表读到的房间号可能是旧的，且不会有任何报错。";
const LANE_BUSY: &str = "队列跑空时才收一轮。队列持续繁忙，材料表的房间号可能滞后。";

/// 房间那一格的三个计数：面板、构件、到了重试上限的（没有就不说）。
fn lane_counts(lane: &Lane) -> (String, String, Option<String>) {
    (
        format!("{} 块面板待重算", lane.panels),
        format!("{} 个构件待重算", lane.elements),
        (lane.dead_letters > 0).then(|| format!("{} 个已达重试上限", lane.dead_letters)),
    )
}

/// 房间那一格标题行下面的那几句，连成一段。那一格收成标题行时放进悬停。
fn lane_summary(lane: &Lane) -> String {
    if lane.state == LaneState::Off {
        return LANE_OFF.to_owned();
    }
    if !lane.seen {
        return LANE_UNSEEN.to_owned();
    }
    let (panels, elements, dead) = lane_counts(lane);
    let counts: Vec<String> = [Some(panels), Some(elements), dead]
        .into_iter()
        .flatten()
        .collect();
    let note = if lane.starving {
        LANE_STARVING
    } else {
        LANE_BUSY
    };
    format!("{}\n{note}", counts.join(" · "))
}

/// 房间归属重算那一格。`with_body` = 画不画标题行下面的计数与说明：面板矮、又有行要看的时候
/// 只留标题行（GitHub #30），收起来的那几句放进标题行的悬停。
fn room_lane(ui: &mut Ui, t: &Tokens, d: Density, lane: &Lane, with_body: bool) {
    let fill = if lane.starving {
        t.danger_bg
    } else {
        t.bg_header
    };
    let head = strip_rect(ui, t, d.px(LANE_HEAD), fill);
    let mut row = child(ui, head.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
    row.spacing_mut().item_spacing.x = d.px(8.0);
    let (mark, _) = row.allocate_exact_size(vec2(d.px(13.0), d.px(13.0)), Sense::hover());
    glyph(
        &row,
        mark.center(),
        ph::SELECTION_ALL,
        d.px(13.0),
        t.text_muted,
    );
    row.label(
        RichText::new("房间归属重算")
            .font(Font::strong(d))
            .color(t.text_primary),
    );
    // 行 id 不带 dbnum 是刻意的：拿「最后一次触发来源」当归属会误导。
    row.label(
        RichText::new("跨库 · 不属于任何 dbnum")
            .font(Font::micro(d))
            .color(t.text_muted),
    );
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if let Some(waited) = lane.waited {
            ui.label(
                RichText::new(format!("已等待 {}", minutes(waited)))
                    .font(Font::mono_meta(d))
                    .color(if lane.starving {
                        t.danger
                    } else {
                        t.text_muted
                    }),
            );
        }
        if let (Some(done), Some(total)) = (lane.done, lane.total)
            && lane.state == LaneState::Converging
        {
            ui.label(
                RichText::new(format!("{done} / {total}"))
                    .font(Font::mono_meta(d))
                    .color(t.accent),
            );
        }
    });

    if !with_body {
        ui.interact(head, ui.scope_id().with("room-lane-head"), Sense::hover())
            .on_hover_text(lane_summary(lane));
        return;
    }
    let body = strip_rect(ui, t, d.px(LANE_BODY), fill);
    let mut ui = child(ui, body.shrink2(vec2(d.px(14.0), d.px(5.0))), Align::Min);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = d.px(4.0);
        if lane.state == LaneState::Off {
            // 房间增量没开时**只说这一句**：增量链一条房间目标都不排，错过的变更
            // 靠下次启动全量重建回补（gen-model `room_incremental` 的口径）——
            // 画一条永远 0 的泳道比不画更糟。
            ui.label(
                RichText::new(LANE_OFF)
                    .font(Font::meta(d))
                    .color(t.text_muted),
            );
            return;
        }
        if !lane.seen {
            ui.label(
                RichText::new(LANE_UNSEEN)
                    .font(Font::meta(d))
                    .color(t.text_muted),
            );
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = d.px(14.0);
            let (panels, elements, dead) = lane_counts(lane);
            ui.label(
                RichText::new(panels)
                    .font(Font::meta(d))
                    .color(t.text_secondary),
            );
            ui.label(
                RichText::new(elements)
                    .font(Font::meta(d))
                    .color(t.text_secondary),
            );
            // 死信到顶之后自动路径不会再碰它们，界面是唯一能把它们暴露出来的地方。
            if let Some(dead) = dead {
                ui.label(RichText::new(dead).font(Font::meta(d)).color(t.danger));
            }
        });
        let (text, color) = if lane.starving {
            (LANE_STARVING, t.danger)
        } else {
            (LANE_BUSY, t.text_muted)
        };
        ui.label(RichText::new(text).font(Font::micro(d)).color(color));
    });
}

/// 「本期不执行」那一格。`list` 是列表框的高度；0 = 面板矮、又有行要看，只留标题行（GitHub #30），
/// 逐个库的原因放进标题行的悬停。
fn excluded_block(ui: &mut Ui, t: &Tokens, d: Density, rows: &[&DbnumStatus], list: f32) {
    let head = strip_rect(ui, t, d.px(EXCLUDED_HEAD), t.bg_panel);
    let mut row = child(ui, head.shrink2(vec2(d.px(14.0), 0.0)), Align::Center);
    row.spacing_mut().item_spacing.x = d.px(8.0);
    row.label(
        RichText::new("本期不执行")
            .font(Font::strong(d))
            .color(t.text_primary),
    );
    row.label(
        RichText::new(not_running_tally(rows))
            .font(Font::micro(d))
            .color(t.text_muted),
    );
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.label(
            RichText::new("这些库不入队，水位不动")
                .font(Font::micro(d))
                .color(t.text_muted),
        );
    });

    if list <= 0.0 {
        ui.interact(head, ui.scope_id().with("excluded-head"), Sense::hover())
            .on_hover_text(excluded_summary(rows));
        return;
    }
    ScrollArea::vertical()
        .id_salt("task-queue-excluded")
        // 框就是 `list` 这么高，上下限都钉在它上面。只给上限的话，滚动区按「此刻还剩多高」取：贴底这一格的高度是
        // egui 照上一帧记的，上一帧没有这个框，这一帧就一点不剩，框是 0，这一格也就永远长不出它来。
        // 下限留着默认的 64 也不行：框缩不到 `list` 那么矮，多占的地方还是从列表那边扣。
        .min_scrolled_height(list)
        .max_height(list)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for db in rows {
                excluded_row(ui, t, d, db);
            }
        });
}

/// 「本期不执行」逐个库的一句话，连成一段；库太多只列前几个。列表框收起来时放进悬停。
fn excluded_summary(rows: &[&DbnumStatus]) -> String {
    const SHOWN: usize = 12;
    let mut lines: Vec<String> = rows
        .iter()
        .take(SHOWN)
        .map(|db| format!("db{} {}", db.dbnum, not_running_reason(db)))
        .collect();
    if rows.len() > SHOWN {
        lines.push(format!(
            "……还有 {} 个，把面板拉高可以逐个看到",
            rows.len() - SHOWN
        ));
    }
    lines.join("\n")
}

fn excluded_row(ui: &mut Ui, t: &Tokens, d: Density, db: &DbnumStatus) {
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), d.px(EXCLUDED_ROW)),
        Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, t.bg_hover);
    }
    let blocked = db.blocked;
    let tone = if blocked { t.danger } else { t.text_muted };
    let mid = rect.center().y;
    let x = rect.left() + d.px(14.0);
    ui.painter().circle_filled(pos2(x, mid), d.px(4.0), tone);
    text_at(
        ui,
        pos2(rect.left() + d.px(28.0), mid),
        &format!("db{}", db.dbnum),
        Font::mono(d),
        t.text_primary,
    );
    let reason = not_running_reason(db);
    text_at(
        ui,
        pos2(rect.left() + d.px(108.0), mid),
        &reason,
        Font::meta(d),
        if blocked { t.danger } else { t.text_muted },
    );
    // 三个词分开摆：阻断是出事了、排除是本来就不在范围里、够不着是范围里但这次
    // 碰不到它。合成两档的时候「够不着」只能借「排除」那个词，而它俩意思相反。
    let tag = if blocked {
        "阻断"
    } else if db.not_in_project {
        "够不着"
    } else {
        "排除"
    };
    let g = layout(ui, tag, Font::mono_micro(d));
    let pad = d.px(6.0);
    let box_rect = Rect::from_min_size(
        pos2(
            rect.right() - d.px(14.0) - g.size().x - pad * 2.0,
            mid - d.px(9.0),
        ),
        vec2(g.size().x + pad * 2.0, d.px(18.0)),
    );
    let (fg, bg) = t.status(if blocked {
        Status::Error
    } else {
        Status::Neutral
    });
    ui.painter()
        .rect_filled(box_rect, CornerRadius::same(radius::SM), bg);
    ui.painter()
        .galley(pos2(box_rect.left() + pad, mid - g.size().y / 2.0), g, fg);
    // 阻断行也有「提前执行」那一格，但它永远灰着、悬停给阻断原因原文（09-08 计划
    // 5.1：判据在按下之前就说完）；排除 / 够不着的行不画这一格——它们本来就不在
    // 本期执行范围里。
    if let EarlyRun::Blocked(reason) = early_run(db, None) {
        let zone = Rect::from_min_max(
            pos2(box_rect.left() - d.px(84.0), mid - d.px(10.0)),
            pos2(box_rect.left() - d.px(10.0), mid + d.px(10.0)),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(zone)
                .scope_id(egui::Id::unique(("early-run-blocked", db.dbnum))),
            |ui| {
                ui.add_enabled(false, widgets::button(t, d, "提前执行"))
                    .on_disabled_hover_text(reason);
            },
        );
    }
    // 出路（同号重复要列出 paths[] 交给人挑、文件缺失是补回文件或注销登记）
    // 与预览那边 S2-E 用的是同一段文案，两处不许各说各话。
    if let Some(anomaly) = &db.anomaly {
        resp.on_hover_text(anomaly.to_string());
    }
}

/// 「本期不执行」那一行的理由。**三档，不是两档。**
///
/// 「排除」与「够不着」的意思恰好相反：前者是当前 MDB 没声明它，后者是声明了、
/// 当前项目目录里没有它的文件。契约只有 `excluded` 的那阵子，够不着的库只能借
/// 「不在当前 MDB 声明的名单里」那句话出现，读起来正好是反的（施工单 Q5）。
pub(crate) fn not_running_reason(db: &DbnumStatus) -> String {
    match (&db.anomaly, db.blocked) {
        (Some(anomaly), _) => anomaly_brief(anomaly),
        (None, true) => "阻断，原因未随契约给出".to_owned(),
        (None, false) if db.not_in_project => "MDB 声明了它，当前项目目录里没有这个文件".to_owned(),
        (None, false) if db.db_type != "DESI" => {
            format!("非 DESI（{}），不在本期范围", db.db_type)
        }
        (None, false) => "DESI，但不在当前 MDB 声明的名单里".to_owned(),
    }
}

/// 阻断原因的短说明。完整的出路在悬停里，与 S2-E 同一段文案。
fn anomaly_brief(anomaly: &FileAnomaly) -> String {
    match anomaly {
        FileAnomaly::Rollback {
            file_latest_sesno,
            applied_sesno,
            ..
        } => format!(
            "文件回退 {} < 已应用 {}",
            group(*file_latest_sesno as i64),
            group(*applied_sesno as i64)
        ),
        FileAnomaly::TypeChanged {
            stored_db_type,
            observed_db_type,
        } => format!("类型变化 {stored_db_type} → {observed_db_type}"),
        FileAnomaly::Duplicate { paths } => format!("同号重复 · {} 个同号文件", paths.len()),
        FileAnomaly::Missing { .. } => "文件缺失".to_owned(),
        // 五种异常里只有它照常入队，所以只会出现在排除行上（如果真出现的话）。
        FileAnomaly::PathMigrated { .. } => "路径迁移".to_owned(),
    }
}

/// 表头。列位与 [`queue_row`] 共用 [`cols`] 算出来的那一组 x，两处不许各排各的。
fn header(ui: &mut Ui, t: &Tokens, d: Density, actions: bool) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), d.px(HEADER_H)), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, t.bg_panel);
    hairline(ui.painter(), rect, t.border);
    let c = cols(rect, d, actions);
    let timer = layout(ui, "计时 / 结果", Font::micro(d));
    let timer_left = c.timer_right - timer.size().x;
    for (x, name) in [
        (c.db, "设计库"),
        (c.ty, "类型"),
        (c.window, if c.compact { "" } else { "保存窗口" }),
        (c.state, "状态"),
        (c.note, "进度 / 说明"),
    ] {
        let g = layout(ui, name, Font::micro(d));
        // 面板窄的时候靠右的列会被挤没（行里的说明另起一行）：放不下的表头不画，不压到「计时 / 结果」上（GitHub #29）。
        if name.is_empty() || x + g.size().x + d.px(6.0) > timer_left {
            continue;
        }
        ui.painter()
            .galley(pos2(x, rect.center().y - g.size().y / 2.0), g, t.text_muted);
    }
    ui.painter().galley(
        pos2(timer_left, rect.center().y - timer.size().y / 2.0),
        timer,
        t.text_muted,
    );
    if actions && !c.actions_below {
        let g = layout(ui, "操作", Font::micro(d));
        ui.painter().galley(
            pos2(c.action, rect.center().y - g.size().y / 2.0),
            g,
            t.text_muted,
        );
    }
}

struct Cols {
    compact: bool,
    actions_below: bool,
    dot: f32,
    db: f32,
    ty: f32,
    window: f32,
    state: f32,
    note: f32,
    /// 「进度 / 说明」写到哪为止；再往右是计时那一列的保留位。
    note_end: f32,
    /// 计时那一列右对齐到这里。没有操作列时它就是 `right`。
    timer_right: f32,
    /// 「操作」列（库行「提前执行」，09-08 计划 D1 A）的左缘；`action_right` 是它的右缘。
    /// `/dbnums` 一行都没有时不留这一列（老服务端不给就整列不画，D7）。
    action: f32,
    action_right: f32,
    /// 「操作」列里第二枚：「重算模型（整库）」图标按钮的左缘（2026-09-10 重新计算计划 D1 ②）。
    /// 与「提前执行」互补：一个管「数据变了」，一个管「模型要重算」。
    rebuild: f32,
    /// 第三枚：「清理模型（整库）」左缘。`right` 是它的右缘。
    cleanup: f32,
    right: f32,
}

/// 宽面板单行。窄面板把保存窗口和计时并排放在第二行，状态独占首行的剩余空间。
/// 连这两行也放不下时，操作按钮下移，给文字留出整行宽度。
fn cols(rect: Rect, d: Density, actions: bool) -> Cols {
    let pad = d.px(14.0);
    let right = rect.right() - pad;
    // 类型标签后面还有模型来源、判决两枚图标。
    let window = rect.left() + d.px(190.0);
    // 操作列只在 `/dbnums` 给了行的时候存在：判据全部来自那张表，没有它
    // 按钮一颗都画不出来，留一列空白只会让人以为坏了。三枚按钮：「提前执行」
    // 74 点 + 「重算模型（整库）」44 点 + 「清理模型（整库）」44 点（`Btn` 空标签 =
    // 两侧内边距 + 图标），中间各 4 点。
    let cleanup = if actions { right - d.px(44.0) } else { right };
    let rebuild = if actions {
        cleanup - d.px(4.0) - d.px(44.0)
    } else {
        right
    };
    let action_right = if actions { rebuild - d.px(4.0) } else { right };
    let action = if actions {
        action_right - d.px(74.0)
    } else {
        right
    };
    // 留足 28 点缩进、186 点保存窗口和 104 点长计时。
    let actions_below = actions && action - rect.left() < d.px(28.0 + 186.0 + 104.0 + 10.0);
    let timer_right = if actions && !actions_below {
        action - d.px(10.0)
    } else {
        right
    };
    let after_window = window + d.px(186.0);
    let compact = timer_right - after_window < d.px(168.0 + 104.0);
    let state = if compact { window } else { after_window };
    let note_end = if compact {
        timer_right
    } else {
        timer_right - d.px(104.0)
    };
    Cols {
        compact,
        actions_below,
        dot: rect.left() + pad,
        db: rect.left() + d.px(28.0),
        ty: rect.left() + d.px(108.0),
        window,
        state,
        note: (state + d.px(168.0)).min(note_end),
        note_end,
        timer_right,
        action,
        action_right,
        rebuild,
        cleanup,
        right,
    }
}

/// 行的交互 id：**只由 task_id 决定，不许跟着行序走**。
///
/// 这个列表会重排——运行中置顶、行随批次进出、每 2 秒一份新快照。而 egui 的点击是
/// 「按下那一帧记 id、松开那一帧按 id 兑现」：用自动号（等于「第几行」）的话，按与松
/// 之间夹进的那次重排会把这一下交给**另一行**。展开错行只是烦，行内那枚「重试」按错
/// 是服务端真的去重跑一遍生成。
///
/// 与 `workbench/tree.rs` 同一条教训，也同一个写法：要 `Ui::interact` / `UiBuilder::id`
/// 这种直接定死 id 的路子，`push_id` 不行——它只定住子 Ui 的 `id`，内部控件仍从
/// `unique_id = id.with(父 Ui 的自动计数)` 取号，行序又被混了回来。
fn row_id(task_id: &str) -> egui::Id {
    egui::Id::unique(("task-queue-row", task_id))
}

/// 组件 `C/QueueRow`：状态点 / 设计库 / 类型 / 保存窗口 / 状态 / 进度与说明 / 计时 / 操作。
/// 返回行的响应，以及「进度 / 说明」那一格有没有装下——装不下的由调用点
/// 在行下面补一行，不许截没。
///
/// `actions` = 面板这一帧画不画操作列（`/dbnums` 空表就整列不画，D7）；`gate` 是这个库
/// 「提前执行」的判据（[`early_run`]），`rebuild` 是「重算模型（整库）」的判据
/// （[`model_rebuild`]），`cleanup` 是「清理模型（整库）」的判据（[`model_cleanup`]）。
/// `Hidden` 与「没这一行」都不画按钮。按下分别推 [`Cmd::RunDbnumNow`] /
/// [`Cmd::RebuildDbnumModel`] / [`Cmd::CleanupDbnumModel`]。
#[allow(clippy::too_many_arguments)]
fn queue_row(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row: &RowVm,
    paused: bool,
    open: bool,
    actions: bool,
    gate: &EarlyRun,
    rebuild: &ModelRebuild,
    cleanup: &ModelCleanup,
    vm: &Vm,
    cmds: &mut Vec<Cmd>,
) -> (egui::Response, bool) {
    let c = cols(ui.available_rect_before_wrap(), d, actions);
    let row_h = d.px(if c.compact { 38.0 } else { ROW_H });
    let height = if c.actions_below { 2.0 * row_h } else { row_h };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let resp = ui.interact(rect, row_id(&row.task_id), Sense::click());
    if !ui.is_rect_visible(rect) {
        return (resp, true);
    }
    let tone = row.phase.tone(t);
    if row.phase.running() {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, t.bg_header);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, t.bg_hover);
    }
    let top = rect.top();
    let timer_text = match &row.timer {
        Timer::Queued(Some(elapsed)) => format!("已排 {}", clock(*elapsed)),
        Timer::Running(Some(elapsed)) => format!("已用 {}", clock(*elapsed)),
        Timer::Finished(Some(at)) => format!("{at} 结束"),
        // 计时缺席就整格不画：一个从 0 开始爬的秒表比没有秒表更能骗人。
        _ => String::new(),
    };
    let split = c.compact && (!row.window.is_empty() || !timer_text.is_empty());
    let mid = top + row_h * if split { 0.25 } else { 0.5 };
    let time_y = if split { top + row_h * 0.75 } else { mid };
    let buttons = Rect::from_min_max(
        pos2(rect.left(), rect.bottom() - row_h),
        rect.right_bottom(),
    );
    if actions && *gate != EarlyRun::Hidden {
        early_run_button(ui, t, d, buttons, &c, row.task_id.as_str(), gate, vm, cmds);
    }
    if actions && *rebuild != ModelRebuild::Hidden {
        model_rebuild_button(ui, t, d, buttons, &c, row.task_id.as_str(), rebuild, vm, cmds);
    }
    if actions && *cleanup != ModelCleanup::Hidden {
        model_cleanup_button(ui, t, d, buttons, &c, row.task_id.as_str(), cleanup, vm, cmds);
    }

    ui.painter()
        .circle_filled(pos2(c.dot, mid), d.px(4.0), tone);
    // 每一行都能展开：终态行摊开来看的是并入会话与欠着的单元，不比运行中那行少。
    let caret = if open {
        ph::CARET_DOWN
    } else {
        ph::CARET_RIGHT
    };
    glyph(
        ui,
        pos2(c.dot - d.px(10.0), mid),
        caret,
        d.px(11.0),
        t.text_muted,
    );

    text_at(
        ui,
        pos2(c.db, mid),
        &format!("db{}", row.dbnum),
        Font::mono(d),
        t.text_primary,
    );
    if !row.db_type.is_empty() {
        let g = layout(ui, &row.db_type, Font::mono_micro(d));
        let tag = Rect::from_min_size(
            pos2(c.ty, mid - d.px(9.0)),
            vec2(g.size().x + d.px(12.0), d.px(18.0)),
        );
        ui.painter()
            .rect_filled(tag, CornerRadius::same(radius::SM), t.bg_input);
        ui.painter().galley(
            pos2(tag.left() + d.px(6.0), mid - g.size().y / 2.0),
            g,
            t.text_secondary,
        );
        // 模型取数源紧挨着类型：一个字形，整句在悬停与明细里（plan 2026-09-06 §8.3 U1）。
        // 「内存」用提醒色——这批模型活不过服务端重启，是人该知道的事；「数据库」不出声。
        let mut next_x = tag.right() + d.px(10.0);
        if let Some(source) = row.model_source {
            let (icon, color) = model_source_glyph(t, source);
            let at = pos2(next_x, mid);
            glyph(ui, at, icon, d.px(12.0), color);
            // 字形自己没有 Response，给它一块只感知悬停的热区（不吃行的点击）。
            let hit = Rect::from_center_size(at, vec2(d.px(16.0), d.px(16.0)));
            if let Some(label) = row.model_source_label() {
                ui.interact(
                    hit,
                    row_id(&row.task_id).with("model-source"),
                    Sense::hover(),
                )
                .on_hover_ui(|ui| {
                    ui.label(label);
                    ui.label(
                        RichText::new(model_source_note(source))
                            .font(Font::micro(d))
                            .color(t.text_muted),
                    );
                });
            }
            next_x += d.px(18.0);
        }
        // 判决字形再靠右一格：模型那一枚凭证对数据那一枚（ADR-060 / C2）。「落后」用提醒色，
        // 「追平」与「不判」都是灰的——不判是中性态，不许画成落后（d-594 Q4）。
        if let (Some(verdict), Some(label)) = (row.verdict, row.verdict_label.as_deref()) {
            let (icon, color) = verdict_glyph(t, verdict);
            let at = pos2(next_x, mid);
            glyph(ui, at, icon, d.px(12.0), color);
            let hit = Rect::from_center_size(at, vec2(d.px(16.0), d.px(16.0)));
            ui.interact(hit, row_id(&row.task_id).with("verdict"), Sense::hover())
                .on_hover_ui(|ui| {
                    ui.label(label);
                    if let Some(note) = row.verdict_note.as_deref() {
                        ui.label(RichText::new(note).font(Font::micro(d)).color(t.text_muted));
                    }
                });
        }
    }
    text_at(
        ui,
        pos2(if c.compact { c.db } else { c.window }, time_y),
        &row.window,
        Font::mono_meta(d),
        t.text_muted,
    );
    {
        let g = layout(ui, &row.state_text(paused), Font::body(d));
        ui.painter()
            .with_clip_rect(Rect::from_min_max(
                pos2(c.state, rect.top()),
                pos2(c.note.max(c.state), rect.bottom()),
            ))
            .galley(pos2(c.state, mid - g.size().y / 2.0), g, tone);
    }

    if !timer_text.is_empty() {
        let color = match &row.timer {
            Timer::Running(_) => t.text_secondary,
            _ => t.text_muted,
        };
        let g = layout(ui, &timer_text, Font::mono_meta(d));
        ui.painter().galley(
            pos2(c.timer_right - g.size().x, time_y - g.size().y / 2.0),
            g,
            color,
        );
    }

    let note_w = (c.note_end - c.note).max(0.0);
    if row.phase == Phase::Generating
        && let (Some(done), Some(total)) = (row.units_done, row.total_units)
        && total > 0
        && note_w > d.px(40.0)
    {
        let h = d.px(8.0);
        let bar = Rect::from_min_size(pos2(c.note, mid - h / 2.0), vec2(note_w, h));
        let cr = CornerRadius::same((h / 2.0) as u8);
        ui.painter().rect_filled(bar, cr, t.bg_input);
        let ratio = (done as f32 / total as f32).clamp(0.0, 1.0);
        if ratio > 0.0 {
            ui.painter().rect_filled(
                Rect::from_min_size(bar.left_top(), vec2(bar.width() * ratio, h)),
                cr,
                t.accent,
            );
        }
        return (resp, true);
    }
    if row.note.is_empty() {
        // 说明列空着时把「模型来源：… · 判决」整句摆进来（U1「库行上并排显示」）。整句装不下
        // 就退到只摆来源那半句；还装不下就只剩类型旁那两个字形——这些话不值得为它另起
        // 一行，字形 + 悬停已经把话说全了。
        let candidates = [row.status_line(), row.model_source_label()];
        for label in candidates.into_iter().flatten() {
            let g = layout(ui, &label, Font::meta(d));
            if g.size().x <= note_w {
                let color = match (row.model_source, row.verdict) {
                    (Some(ModelSource::Memory), _) | (_, Some(Verdict::Lagging)) => {
                        t.text_secondary
                    }
                    _ => t.text_muted,
                };
                ui.painter()
                    .galley(pos2(c.note, mid - g.size().y / 2.0), g, color);
                break;
            }
        }
        return (resp, true);
    }
    // 装不下就交回给调用点，让它在行下面另起一行——**宁可多占一行，也不许把
    // 「上一批已冻结」截没**：截掉之后同一个 dbnum 那两行看着就是重复项。
    let g = layout(ui, &row.note, Font::meta(d));
    if g.size().x > note_w {
        return (resp, false);
    }
    let (fg, _) = t.status(row.note_tone);
    let color = if row.note_tone == Status::Neutral {
        t.text_muted
    } else {
        fg
    };
    ui.painter()
        .galley(pos2(c.note, mid - g.size().y / 2.0), g, color);
    (resp, true)
}

/// 库行上的「提前执行」（09-08 计划 D1 A / 5.1；D2–D8 2026-09-09 拍板后 U2）。
///
/// 六档判据在 [`early_run`]；这里只管把它画出来：可点的带粗版气泡，灰的把
/// 「为什么按不下去」放在悬停里——判据与文案在**按下之前**就说完，不等回执。
/// 服务不消化执行请求时（direct 形态 / 身份不一致）与「立刻扫一遍」同样置灰。
#[allow(clippy::too_many_arguments)]
fn early_run_button(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row_rect: Rect,
    c: &Cols,
    task_id: &str,
    gate: &EarlyRun,
    vm: &Vm,
    cmds: &mut Vec<Cmd>,
) {
    let zone = Rect::from_min_max(
        pos2(c.action, row_rect.center().y - d.px(12.0)),
        pos2(c.action_right, row_rect.center().y + d.px(12.0)),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(zone)
            .scope_id(egui::Id::unique(("early-run", task_id))),
        |ui| match gate {
            EarlyRun::Hidden => {}
            EarlyRun::Blocked(reason) => {
                ui.add_enabled(false, widgets::button(t, d, "提前执行"))
                    .on_disabled_hover_text(reason);
            }
            EarlyRun::InQueue(position) => {
                let hint = match position {
                    Some(n) => format!("已在队列第 {n} 位，提前执行不会插队"),
                    None => "已在队列，提前执行不会插队".to_owned(),
                };
                ui.add_enabled(false, widgets::button(t, d, "提前执行"))
                    .on_disabled_hover_text(hint);
            }
            EarlyRun::Running => {
                ui.add_enabled(false, widgets::button(t, d, "提前执行"))
                    .on_disabled_hover_text("正在执行中");
            }
            EarlyRun::UpToDate => {
                ui.add_enabled(false, widgets::button(t, d, "提前执行"))
                    .on_disabled_hover_text("文件没有新保存，无可执行");
            }
            EarlyRun::Ready(plan) => {
                let resp = ui
                    .add_enabled(vm.can_execute(), widgets::button(t, d, "提前执行"))
                    .on_disabled_hover_text(execution_disabled_hint(vm));
                let resp = resp.on_hover_ui(|ui| {
                    ui.set_max_width(d.px(340.0));
                    ui.label(
                        RichText::new(format!("提前执行 db{}：现在排上这个库的任务", plan.dbnum))
                            .font(Font::strong(d))
                            .color(t.text_primary),
                    );
                    ui.label(
                        RichText::new(plan.data_line())
                            .font(Font::meta(d))
                            .color(t.text_secondary),
                    );
                    if let Some(model) = plan.model_line() {
                        ui.label(
                            RichText::new(model)
                                .font(Font::meta(d))
                                .color(t.text_secondary),
                        );
                    }
                    // 房间段整格不画：粗版只有 `/dbnums` 的字段，房间没有出处（5.1）。
                    ui.label(
                        RichText::new("不插队、不改本期执行范围；与自动发现排出的是同一种任务")
                            .font(Font::micro(d))
                            .color(t.text_muted),
                    );
                });
                if resp.clicked() {
                    cmds.push(Cmd::RunDbnumNow { dbnum: plan.dbnum });
                }
            }
        },
    );
}

/// 库行上的「重算模型（整库）」（2026-09-10 重新计算计划 D1 ② / R1）。
///
/// 图标按钮，挤在「提前执行」右边；判据在 [`model_rebuild`]，这里只管画：可点的带悬停气泡，
/// 灰的把「为什么按不下去」放在悬停里——与「提前执行」同一条纪律，在按下之前就说完。
/// 与模型树右键那条「重新生成」（对选中范围直接调服务端 generate）不是一回事：这一枚是服务端整库重建
/// （`POST /dbnums/{dbnum}/model/rebuild`），进任务队列一行，不改数据水位。
#[allow(clippy::too_many_arguments)]
fn model_rebuild_button(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row_rect: Rect,
    c: &Cols,
    task_id: &str,
    gate: &ModelRebuild,
    vm: &Vm,
    cmds: &mut Vec<Cmd>,
) {
    let zone = Rect::from_min_max(
        pos2(c.rebuild, row_rect.center().y - d.px(12.0)),
        pos2(c.right, row_rect.center().y + d.px(12.0)),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(zone)
            .scope_id(egui::Id::unique(("model-rebuild", task_id))),
        |ui| {
            let button = || widgets::button(t, d, "").icon(ph::ARROWS_CLOCKWISE);
            match gate {
                ModelRebuild::Hidden => {}
                ModelRebuild::Blocked(reason) => {
                    ui.add_enabled(false, button())
                        .on_disabled_hover_text(format!("重算模型（整库）：{reason}"));
                }
                ModelRebuild::NeedsInit => {
                    ui.add_enabled(false, button()).on_disabled_hover_text(
                        "重算模型（整库）：这个库尚未初始化，没有数据就没有模型可重算——先在手动更新向导里首次导入",
                    );
                }
                ModelRebuild::Rebuilding { task_id } => {
                    ui.add_enabled(false, button()).on_disabled_hover_text(format!(
                        "重算模型（整库）：已在重建（{task_id}），再排只会回同一个任务；进度看它那一行"
                    ));
                }
                ModelRebuild::Ready(plan) => {
                    let resp = ui
                        .add_enabled(vm.can_execute(), button())
                        .on_disabled_hover_text(execution_disabled_hint(vm));
                    let resp = resp.on_hover_ui(|ui| {
                        ui.set_max_width(d.px(360.0));
                        ui.label(
                            RichText::new(format!(
                                "重算模型（整库）db{}：重新生成该库全部模型",
                                plan.dbnum
                            ))
                            .font(Font::strong(d))
                            .color(t.text_primary),
                        );
                        let lines = plan.lines();
                        for (i, line) in lines.iter().enumerate() {
                            let last = i + 1 == lines.len();
                            ui.label(
                                RichText::new(line)
                                    .font(if last { Font::micro(d) } else { Font::meta(d) })
                                    .color(if last { t.text_muted } else { t.text_secondary }),
                            );
                        }
                    });
                    if resp.clicked() {
                        cmds.push(Cmd::RebuildDbnumModel { dbnum: plan.dbnum });
                    }
                }
            }
        },
    );
}

/// 库行第三枚：「清理模型（整库）」，紧挨「重算模型（整库）」右侧（清理模型计划 E1）。
///
/// 按下只推 [`Cmd::CleanupDbnumModel`]，确认框在宿主那边。灰的把原因放在悬停里。
#[allow(clippy::too_many_arguments)]
fn model_cleanup_button(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row_rect: Rect,
    c: &Cols,
    task_id: &str,
    gate: &ModelCleanup,
    vm: &Vm,
    cmds: &mut Vec<Cmd>,
) {
    let zone = Rect::from_min_max(
        pos2(c.cleanup, row_rect.center().y - d.px(12.0)),
        pos2(c.right, row_rect.center().y + d.px(12.0)),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(zone)
            .scope_id(egui::Id::unique(("model-cleanup", task_id))),
        |ui| {
            let button = || widgets::button(t, d, "").icon(ph::BROOM);
            match gate {
                ModelCleanup::Hidden => {}
                ModelCleanup::Blocked(reason) => {
                    ui.add_enabled(false, button())
                        .on_disabled_hover_text(format!("清理模型（整库）：{reason}"));
                }
                ModelCleanup::NeedsInit => {
                    ui.add_enabled(false, button())
                        .on_disabled_hover_text("清理模型（整库）：没有模型可清");
                }
                ModelCleanup::Busy { task_id } => {
                    ui.add_enabled(false, button()).on_disabled_hover_text(format!(
                        "清理模型（整库）：等它跑完（{task_id}）"
                    ));
                }
                ModelCleanup::LocalBusy => {
                    ui.add_enabled(false, button())
                        .on_disabled_hover_text("已经有一趟重新生成 / 清理在进行");
                }
                ModelCleanup::Ready(dbnum) => {
                    let resp = ui
                        .add_enabled(vm.can_execute(), button())
                        .on_disabled_hover_text(execution_disabled_hint(vm))
                        .on_hover_text(format!(
                            "清理模型（整库）db{dbnum}：删掉该库全部已生成的模型产物并把模型水位归零；\
                             不自动重算，确认框里可勾选一并删掉盘上的网格文件"
                        ));
                    if resp.clicked() {
                        cmds.push(Cmd::CleanupDbnumModel { dbnum: *dbnum });
                    }
                }
            }
        },
    );
}

/// 模型取数源的字形与颜色。「内存」用提醒色不用危险色：它不是出事，是「这批模型此刻
/// 活在进程里、重启后要由初始化发布落库」，值得看见、不值得惊动。
fn model_source_glyph(t: &Tokens, source: ModelSource) -> (&'static str, Color32) {
    match source {
        ModelSource::Database => (ph::DATABASE, t.text_muted),
        ModelSource::Memory => (ph::CPU, t.warn),
    }
}

/// 判决的字形与颜色。「落后」用提醒色（模型还没追上数据，看到的几何可能是旧的）；
/// 「追平」不出声；「不判」是中性态，同样不出声——它不是告警。
fn verdict_glyph(t: &Tokens, verdict: Verdict) -> (&'static str, Color32) {
    match verdict {
        Verdict::InSync => (ph::CHECK_CIRCLE, t.text_muted),
        Verdict::Lagging => (ph::HOURGLASS_MEDIUM, t.warn),
        Verdict::NotJudged => (ph::MINUS_CIRCLE, t.text_muted),
    }
}

/// 悬停与明细里跟在「模型来源：…」后面的那半句：这个来源对人意味着什么。
fn model_source_note(source: ModelSource) -> &'static str {
    match source {
        ModelSource::Database => "rocksdb 为准，重启后仍在",
        ModelSource::Memory => {
            "由 API 现算供数、活不过服务端重启；初始化发布收口后自动改读 rocksdb，同一版文件，不必重载"
        }
    }
}

/// 行内明细：逐单元事件、并入会话、欠着的单元、断线时缺了多少条。
fn row_detail(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &Vm,
    row: &RowVm,
    in_flight: &mut HashMap<String, u32>,
    cmds: &mut Vec<Cmd>,
) {
    let indent = d.px(28.0);
    egui::Frame::new()
        .inner_margin(Margin {
            left: indent as i8,
            right: d.px(14.0) as i8,
            top: d.px(2.0) as i8,
            bottom: d.px(8.0) as i8,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = d.px(2.0);

            // 模型取数源整句放明细第一行：行上那个字形挤不下文字时，这里总说得全。
            if let (Some(source), Some(label)) = (row.model_source, row.model_source_label()) {
                let (icon, icon_color) = model_source_glyph(t, source);
                detail_line(
                    ui,
                    t,
                    d,
                    DetailLine {
                        icon,
                        icon_color,
                        label: &label,
                        note: model_source_note(source),
                        note_color: t.text_muted,
                    },
                );
            }
            // 判决整句第二行：模型水位停在哪次保存、几根在追、几根已放弃。
            if let (Some(verdict), Some(label)) = (row.verdict, row.verdict_label.as_deref()) {
                let (icon, icon_color) = verdict_glyph(t, verdict);
                detail_line(
                    ui,
                    t,
                    d,
                    DetailLine {
                        icon,
                        icon_color,
                        label,
                        note: row.verdict_note.as_deref().unwrap_or_default(),
                        note_color: t.text_muted,
                    },
                );
            }

            if row.phase.terminal() {
                egui::Frame::new()
                    .fill(t.bg_header)
                    .corner_radius(CornerRadius::same(radius::MD))
                    .inner_margin(Margin::same(d.px(10.0) as i8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        terminal_detail(ui, t, d, vm, row, in_flight, cmds);
                    });
                return;
            }

            if let Some(entry) = vm.task(&row.task_id)
                && let Some(batch) = entry.result.as_ref().and_then(|o| o.batch.as_ref())
                && !batch.merged_sesnos.is_empty()
            {
                // 时刻读不到就只说条数：这一行的用处是「本批不止预览时看到的那些」，
                // 说得出几条就已经成立，没必要为此把会话号摆回来。
                let label = match batch.merged_save_times().as_deref().and_then(save_list) {
                    Some(listed) => format!("{listed} 已并入"),
                    None => format!("{} 次保存已并入", batch.merged_sesnos.len()),
                };
                detail_line(
                    ui,
                    t,
                    d,
                    DetailLine {
                        icon: ph::GIT_MERGE,
                        icon_color: t.accent,
                        label: &label,
                        note: "预览之后新存的保存",
                        note_color: t.text_muted,
                    },
                );
            }

            let detail = vm.details.get(&row.task_id);
            if let Some(notice) = feed_notice(&vm.feed, row.phase.running(), row.behind_events) {
                let color = if notice.warn { t.warn } else { t.text_muted };
                detail_line(
                    ui,
                    t,
                    d,
                    DetailLine {
                        icon: notice.icon,
                        icon_color: color,
                        label: notice.label,
                        note: &notice.note,
                        note_color: color,
                    },
                );
            }
            for unit in detail.map(|x| x.units.as_slice()).unwrap_or_default() {
                let (icon, color, note) = match unit.state {
                    RowState::Done => (ph::CHECK_CIRCLE, t.success, "生成成功"),
                    RowState::Failed => (ph::X_CIRCLE, t.danger, "生成失败 · 待重试"),
                    RowState::Unknown => (ph::CIRCLE, t.text_muted, "状态未知"),
                    RowState::Running => (ph::ARROWS_CLOCKWISE, t.accent, "生成中"),
                };
                detail_line(
                    ui,
                    t,
                    d,
                    DetailLine {
                        icon,
                        icon_color: color,
                        label: &format!("{} {}", unit.noun, unit.root_refno),
                        note,
                        note_color: color,
                    },
                );
                if let Some(message) = unit.message.as_deref() {
                    sub_line(ui, t, d, message, unit.state == RowState::Failed);
                }
            }

            // 欠着的单元走持久表，跨重启仍在；它与上面那批本次事件不是一回事。
            let owed: Vec<&PendingModelUnit> =
                vm.pending.iter().filter(|u| u.dbnum == row.dbnum).collect();
            for unit in &owed {
                pending_line(ui, t, d, vm, unit, in_flight, cmds);
            }

            if detail.is_none_or(|x| x.units.is_empty()) && owed.is_empty() {
                let text = match row.phase {
                    Phase::Queued => "还没开始：出队冻结之后才会有逐单元明细。",
                    Phase::Applying => "正在写数据，模型生成还没开始。",
                    _ => "本批次没有逐单元明细。",
                };
                ui.label(RichText::new(text).font(Font::micro(d)).color(t.text_muted));
            }
        });
}

/// 终态只读 `/tasks` 与持久欠账；WS 明细跨重连不可靠，也会与结果重复。
fn terminal_detail(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &Vm,
    row: &RowVm,
    in_flight: &mut HashMap<String, u32>,
    cmds: &mut Vec<Cmd>,
) {
    let Some(entry) = vm.task(&row.task_id) else {
        return;
    };
    let outcome = entry.result.as_ref();
    let batch = outcome.and_then(|result| result.batch.as_ref());

    if outcome.is_some_and(|result| result.is_absorbed()) {
        detail_line(
            ui,
            t,
            d,
            DetailLine {
                icon: ph::GIT_MERGE,
                icon_color: t.accent,
                label: "已被运行中批次吸收",
                note: "",
                note_color: t.text_muted,
            },
        );
        sub_line(
            ui,
            t,
            d,
            "冻结重扫把这一窗口并进了运行中的批次，这一行无需单独执行",
            false,
        );
    }

    if let Some(batch) = batch {
        // 窗口与水位都说时刻（ADR-0019 Q3 / Q8）。水位那一段与右端重复是**刻意的**：
        // partial 行里只有它在说「数据侧已全部写入、水位已推进、不会重扫」。
        // 时刻缺席就把对应的段整段去掉，剩下的话照说——绝不回落成 sesno。
        let saved = save_window(
            batch.start_sesno_time.as_deref(),
            batch.end_sesno_time.as_deref(),
        );
        let advanced = batch
            .end_sesno_time
            .as_deref()
            .and_then(|at| Some(parse(at)?.format("%m-%d %H:%M").to_string()));
        let (icon, color, label) = match batch.status {
            BatchStatus::Applied => (
                ph::CHECK_CIRCLE,
                t.success,
                match advanced {
                    Some(at) => segments(&[&saved, "已应用", &format!("水位推进至 {at}")]),
                    None => segments(&[&saved, "已应用"]),
                },
            ),
            BatchStatus::Failed => (
                ph::X_CIRCLE,
                t.danger,
                segments(&[&saved, "批次失败", "水位不变"]),
            ),
            BatchStatus::Skipped => (ph::PROHIBIT, t.text_muted, segments(&[&saved, "已跳过"])),
        };
        detail_line(
            ui,
            t,
            d,
            DetailLine {
                icon,
                icon_color: color,
                label: &label,
                note: "",
                note_color: color,
            },
        );

        if !batch.merged_sesnos.is_empty() {
            detail_line(
                ui,
                t,
                d,
                DetailLine {
                    icon: ph::GIT_MERGE,
                    icon_color: t.accent,
                    label: &format!("预览后并入 {} 次保存", batch.merged_sesnos.len()),
                    note: "",
                    note_color: t.text_muted,
                },
            );
            // 逐条列出的是时刻（ADR-0019 Q5）。有一条读不到就只报条数——列一半却
            // 顶着「并入 3 次」的标题，会让人以为列出来的就是全部。
            if let Some(listed) = batch.merged_save_times().as_deref().and_then(save_list) {
                sub_line(ui, t, d, &listed, false);
            }
        }

        // 凭证前移（计划 §五 V1 / QUEUE-FIELD-MAP §1.5）：名单上的根由任务收尾盖到 T 的
        // `model_sesno` 承诺，省掉了整根重生成。三形态——正常前移、退化（规划器不信闭包，
        // 全部根按过期重算）、整格缺席（老服务端 / CATA / SYST 窗口）。数字原样取回执。
        if let Some((line, danger)) = batch.credential_advance_line() {
            sub_line(ui, t, d, &line, danger);
        }

        // 增删改三数 + 分布条（计划 §2 / QUEUE-FIELD-MAP §1.5）：拆得出分解就画三数与条，
        // 拆不出（老服务端缺字段）退回一句总数——绝不把缺省的 0/0/0 画成「无变化」。真零时
        // 总数也是 0，`change_breakdown` 同样给 None，整个变化区本来就不画。
        let previewed = vm.preview_changes.get(&row.task_id).copied();
        match batch.change_breakdown() {
            Some(breakdown) => {
                let total = change_total(batch.changed_elements, previewed, true);
                change_block(ui, t, d, breakdown, &total)
            }
            None if batch.changed_elements > 0 => {
                let fallback = change_total(batch.changed_elements, previewed, false);
                sub_line(ui, t, d, &fallback, false)
            }
            None => {}
        }

        if batch.status == BatchStatus::Failed {
            if let Some(message) = batch.message.as_deref() {
                sub_line(ui, t, d, message, true);
            }
            sub_line(
                ui,
                t,
                d,
                "模型生成未开始——数据未落库，不产生待重试单元",
                false,
            );
            sub_line(
                ui,
                t,
                d,
                "不用手动重排：队列按水位派生，下一轮扫描会照原区间重新入队",
                false,
            );
        }
    }

    if batch.is_none_or(|batch| batch.status != BatchStatus::Failed) {
        let units = outcome
            .map(|result| result.units.as_slice())
            .unwrap_or_default();
        let generated = entry
            .units_done
            .map(|done| done as usize)
            .unwrap_or_else(|| {
                units
                    .iter()
                    .filter(|unit| unit.status == UnitStatus::Generated)
                    .count()
            });
        let failed: Vec<_> = units
            .iter()
            .filter(|unit| unit.status == UnitStatus::Failed)
            .collect();
        if let Some(total) = entry.total_units {
            let label = if failed.is_empty() {
                format!("{generated} / {total} 个交付单元已生成")
            } else {
                format!("{generated} 成功 · {} 失败 · 共 {total}", failed.len())
            };
            sub_line(ui, t, d, &label, false);
        }

        // 刚体前移便宜路交付的根（gen-model ADR-066，计划 §五 V2）：只动方位、网格未重算。
        // 契约已有 `kind`，旧回执缺省 Regen → 计数 0 → 整句不画（元数据门那半句等 §3 字段）。
        let transformed = outcome.map_or(0, |o| o.transform_roots());
        if transformed > 0 {
            sub_line(
                ui,
                t,
                d,
                &format!(
                    "刚体前移 {} 根（只动方位，网格未重算）",
                    group(transformed as i64)
                ),
                false,
            );
        }

        for unit in failed {
            if let Some(pending) = batch
                .and_then(|batch| pending_for_task(&vm.pending, row.dbnum, batch.end_sesno, unit))
            {
                pending_line(ui, t, d, vm, pending, in_flight, cmds);
            } else {
                detail_line(
                    ui,
                    t,
                    d,
                    DetailLine {
                        icon: ph::X_CIRCLE,
                        icon_color: t.danger,
                        label: &format!("{} {}", unit.noun, unit.root_refno),
                        note: "生成失败",
                        note_color: t.danger,
                    },
                );
                if let Some(message) = unit.message.as_deref() {
                    sub_line(ui, t, d, message, true);
                }
            }
        }

        if vm.refreshed.contains(&row.task_id) {
            sub_line(ui, t, d, "模型树已就地刷新", false);
        }
    }

    if let Some(times) = terminal_times(entry) {
        sub_line(ui, t, d, &times, false);
    }
}

fn pending_for_task<'a>(
    pending: &'a [PendingModelUnit],
    dbnum: u32,
    end_sesno: i32,
    unit: &UnitResult,
) -> Option<&'a PendingModelUnit> {
    pending.iter().find(|pending| {
        pending.dbnum == dbnum
            && pending.root_refno == unit.root_refno
            && pending.source_end_sesno == end_sesno
    })
}

/// 运行中的行在明细区上方那句降级提示。`None` = 不画。
struct FeedNotice {
    icon: &'static str,
    label: &'static str,
    note: String,
    warn: bool,
}

/// 明细通道的状态怎么说给人听。**断线与从未订阅必须分开**，这个函数存在的
/// 唯一理由就是钉住这件事。
///
/// 断线是「连过、掉了、中间那段确实漏了」，所以报得出缺多少条，也值得警示色；
/// 从未订阅（wasm 构建）是「本来就不收」——说断线是在指控一次不存在的故障，
/// 而它的 `behind_events` 恰好等于服务端发过的**全部**，摆成「明细缺 N 条」
/// 会让人以为丢了一大批东西。
fn feed_notice(feed: &Feed, running: bool, behind: u64) -> Option<FeedNotice> {
    if !running {
        return None;
    }
    match feed {
        Feed::Down(_) => Some(FeedNotice {
            icon: ph::PLUGS,
            label: "断线期间没收到事件，不知道它开没开始",
            note: format!("明细缺 {behind} 条"),
            warn: true,
        }),
        Feed::NotSubscribed(_) => Some(FeedNotice {
            icon: ph::PULSE,
            label: "这个构建不收逐单元明细，进度按轮询走",
            note: String::new(),
            warn: false,
        }),
        Feed::Connecting | Feed::Live => None,
    }
}

/// 明细区的一条行。图标色与行尾说明色分开取：同一条行上「这是什么」与
/// 「它怎么了」未必是一个语气。
struct DetailLine<'a> {
    icon: &'a str,
    icon_color: Color32,
    label: &'a str,
    note: &'a str,
    note_color: Color32,
}

fn detail_line(ui: &mut Ui, t: &Tokens, d: Density, line: DetailLine<'_>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), d.px(22.0)), Sense::hover());
    let mut ui = child(ui, rect, Align::Center);
    ui.spacing_mut().item_spacing.x = d.px(8.0);
    let (mark, _) = ui.allocate_exact_size(vec2(d.px(13.0), d.px(13.0)), Sense::hover());
    glyph(&ui, mark.center(), line.icon, d.px(12.0), line.icon_color);
    ui.label(
        RichText::new(line.label)
            .font(Font::mono_meta(d))
            .color(t.text_secondary),
    );
    if !line.note.is_empty() {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(line.note)
                    .font(Font::micro(d))
                    .color(line.note_color),
            );
        });
    }
}

/// 欠着的交付单元。**两种形态必须分开说**：还在自动重试的那些等着就行，已经
/// 到重试上限的那些自动路径永不再碰——对它们说「后台自动重试」是字面错误，
/// 模型会一直停在旧几何而没人知道。
///
/// 死信那一行是本视图唯一的出路，所以按钮就摆在这里；它走的是复活端点，不排新批次。
fn pending_line(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &Vm,
    unit: &PendingModelUnit,
    in_flight: &mut HashMap<String, u32>,
    cmds: &mut Vec<Cmd>,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), d.px(30.0)), Sense::hover());
    let tone = if unit.dead { t.danger } else { t.warn };
    let mut line = child(ui, rect, Align::Center);
    line.spacing_mut().item_spacing.x = d.px(8.0);
    let (mark, _) = line.allocate_exact_size(vec2(d.px(13.0), d.px(13.0)), Sense::hover());
    let icon = if unit.dead {
        ph::X_CIRCLE
    } else {
        ph::ARROW_COUNTER_CLOCKWISE
    };
    glyph(&line, mark.center(), icon, d.px(12.0), tone);
    line.label(
        RichText::new(format!("{} {}", unit.noun, unit.root_refno))
            .font(Font::mono_meta(d))
            .color(t.text_secondary),
    );
    let mut state = if unit.dead {
        format!("已尝试 {} 次 · 已放弃重试", unit.attempts)
    } else {
        format!("第 {} 次尝试失败", unit.attempts)
    };
    // 这一根欠的是**哪一次保存**的模型（QUEUE-FIELD-MAP §1.5）。不说来源，一条欠账行
    // 就分不清是刚才那一窗留下的、还是几天前那一窗一直没补上的。老服务端给不出
    // 时刻就整段不摆——不回落成会话号（ADR-0019）。
    if let Some(at) = unit.source_end_sesno_time.as_deref() {
        state.push_str(&format!(" · 来源保存 {}", e3d_time(at)));
    }
    line.label(RichText::new(state).font(Font::micro(d)).color(tone));

    let submitted = in_flight.contains_key(&unit.root_refno);
    line.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if submitted {
            ui.label(
                RichText::new("已提交 · 等下一拍")
                    .font(Font::micro(d))
                    .color(t.text_muted),
            );
            return;
        }
        if ui
            .add_enabled(
                vm.retry_current(unit.dbnum, &unit.root_refno),
                widgets::button(t, d, "立刻重试").icon(ph::ARROW_COUNTER_CLOCKWISE),
            )
            .on_hover_text("清零重试次数并叫醒调度器；不排新的数据批次，结果等下一拍轮询")
            .on_disabled_hover_text(
                if vm.pending_stale || vm.error.is_some() || vm.tasks_error.is_some() {
                    "记录尚未刷新，请稍后重试"
                } else {
                    execution_disabled_hint(vm)
                },
            )
            .clicked()
        {
            in_flight.insert(unit.root_refno.clone(), unit.attempts);
            cmds.push(Cmd::RetryPendingUnit {
                dbnum: unit.dbnum,
                root_refno: unit.root_refno.clone(),
            });
        }
        if !unit.dead {
            ui.label(
                RichText::new("后台仍会自动重试")
                    .font(Font::micro(d))
                    .color(t.text_muted),
            );
        }
    });

    if unit.dead {
        sub_line(ui, t, d, "不再自动重试，也不并入手动更新", true);
    }

    // 「为什么失败」只在这里说得出口：WS 明细活在进程内存里，重连即失；
    // 持久表这一份跨重启仍在，不画就等于没有。
    if let Some(error) = unit.last_error.as_deref() {
        sub_line(ui, t, d, error, unit.dead);
    }
}

/// 终态数据段的增删改三数 + 分布条（计划 §2 / QUEUE-FIELD-MAP §1.5）。
///
/// 只在 [`crate::model_update::BatchResult::change_breakdown`] 拆得出分解时才调——缺席
/// 由调用点退回一句总数。三数配色与预览页 S2「三个大数 + 分布条」对齐：新增 `success`、
/// 修改 `warn`、删除 `danger`，两处认得出是同一组数；分布条与进度条共用 `ratio_bar`
/// 那一个零件。总数句原样接在三数后面（`· 共 N 项变化 · 预览时 M`）。
fn change_block(ui: &mut Ui, t: &Tokens, d: Density, breakdown: ChangeBreakdown, total: &str) {
    ui.horizontal(|ui| {
        ui.add_space(d.px(21.0));
        ui.spacing_mut().item_spacing.x = d.px(4.0);
        for (i, (value, sign, label, color)) in [
            (breakdown.added, "+", "新增", t.success),
            (breakdown.modified, "~", "修改", t.warn),
            (breakdown.deleted, "−", "删除", t.danger),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                ui.add_space(d.px(12.0));
            }
            ui.label(
                RichText::new(format!("{sign}{}", group(value as i64)))
                    .font(Font::mono(d))
                    .color(color),
            );
            ui.label(
                RichText::new(label)
                    .font(Font::micro(d))
                    .color(t.text_muted),
            );
        }
        ui.add_space(d.px(8.0));
        ui.label(
            RichText::new(format!("· {total}"))
                .font(Font::micro(d))
                .color(t.text_muted),
        );
    });
    ui.horizontal(|ui| {
        ui.add_space(d.px(21.0));
        ui.allocate_ui(vec2(d.px(300.0), d.px(8.0)), |ui| {
            crate::model_update::ratio_bar(
                ui,
                t,
                d,
                &[
                    (breakdown.added as u32, t.success),
                    (breakdown.modified as u32, t.warn),
                    (breakdown.deleted as u32, t.danger),
                ],
            );
        });
    });
    ui.add_space(d.px(2.0));
}

/// 终态数据段的总数句（QUEUE-FIELD-MAP §1.5，两种形态一字不差）。
///
/// 三数在场（`after_breakdown`）时它挂在三数尾巴上：带「共」、用 `·` 接预览值
/// （`共 85 项变化 · 预览时 82`）。分解缺席的降级句独立成行，回到 V1 之前的原句：
/// 不带「共」、预览值进括号（`85 项变化（预览时 82）`）——段形态表拿这一字之差当
/// 「降级 = 退回旧观感」的记号，别顺手抹平。
fn change_total(changed_elements: u64, previewed: Option<u64>, after_breakdown: bool) -> String {
    let total = group(changed_elements as i64);
    match (after_breakdown, previewed) {
        (true, Some(p)) => format!("共 {total} 项变化 · 预览时 {}", group(p as i64)),
        (true, None) => format!("共 {total} 项变化"),
        (false, Some(p)) => format!("{total} 项变化（预览时 {}）", group(p as i64)),
        (false, None) => format!("{total} 项变化"),
    }
}

fn sub_line(ui: &mut Ui, t: &Tokens, d: Density, text: &str, danger: bool) {
    ui.horizontal(|ui| {
        ui.add_space(d.px(21.0));
        ui.add(
            egui::Label::new(RichText::new(text).font(Font::micro(d)).color(if danger {
                t.danger
            } else {
                t.text_muted
            }))
            .wrap(),
        );
    });
}

// ---------------------------------------------------------------- 绘制小工具

fn strip_rect(ui: &mut Ui, t: &Tokens, h: f32, fill: Color32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    hairline(ui.painter(), rect, t.border);
    rect
}

fn hairline(painter: &egui::Painter, rect: Rect, color: Color32) {
    painter.rect_filled(
        Rect::from_min_size(
            pos2(rect.left(), rect.bottom() - 1.0),
            vec2(rect.width(), 1.0),
        ),
        CornerRadius::ZERO,
        color,
    );
}

fn child(ui: &mut Ui, rect: Rect, align: Align) -> Ui {
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(align)),
    )
}

fn layout(ui: &Ui, text: &str, font: FontId) -> std::sync::Arc<egui::Galley> {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
}

fn glyph(ui: &Ui, center: egui::Pos2, text: &str, size: f32, color: Color32) {
    let g = layout(ui, text, FontId::new(size, FontFamily::Proportional));
    ui.painter().galley(center - g.size() / 2.0, g, color);
}

/// 左对齐、垂直居中地写一段文字。
fn text_at(ui: &Ui, at: egui::Pos2, text: &str, font: FontId, color: Color32) {
    let g = layout(ui, text, font);
    ui.painter()
        .galley(pos2(at.x, at.y - g.size().y / 2.0), g, color);
}

// ---------------------------------------------------------------- 数与时间

/// 保存窗口：两端那两条保存的**写入时刻**（`08-01 09:12 → 08-07 14:33`，ADR-0019）。
///
/// 两端缺任何一端都整格不画。**不许回落成 sesno，也不许只摆一端**——半个窗口比
/// 空着更容易被读成「从这一刻起全都应用了」。跨天靠日期本身说清，不另加标注。
fn save_window(start: Option<&str>, end: Option<&str>) -> String {
    let stamp = |at: Option<&str>| Some(parse(at?)?.format("%m-%d %H:%M").to_string());
    match (stamp(start), stamp(end)) {
        (Some(start), Some(end)) => format!("{start} → {end}"),
        _ => String::new(),
    }
}

/// 并入的那几条保存，列成 `08-07 14:21 / 14:27 / 14:33`（ADR-0019 Q5）。
///
/// 同一天的只在第一条带日期，跨天每条各带自己的；同一分钟内出现重复时**整列补到秒**
/// ——只给撞上的那两条补秒，一列里就出现两种精度，比统一补秒更难读。
///
/// 有一条解不出来就整列不给（`None`），由调用点只报条数：列一半却顶着「并入 N 次」
/// 的标题，会让人以为列出来的就是全部。
fn save_list(times: &[&str]) -> Option<String> {
    let parsed = times
        .iter()
        .map(|at| parse(at))
        .collect::<Option<Vec<_>>>()?;
    if parsed.is_empty() {
        return None;
    }
    let mut minutes = HashSet::new();
    let to_seconds = !parsed
        .iter()
        .all(|at| minutes.insert(at.format("%m-%d %H:%M").to_string()));
    let clock = if to_seconds { "%H:%M:%S" } else { "%H:%M" };
    let same_day = parsed
        .windows(2)
        .all(|pair| pair[0].date_naive() == pair[1].date_naive());
    let listed = parsed
        .iter()
        .enumerate()
        .map(|(i, at)| {
            if same_day && i > 0 {
                at.format(clock).to_string()
            } else {
                at.format(&format!("%m-%d {clock}")).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" / ");
    Some(listed)
}

/// 用 ` · ` 串起一行里的几段，**空段整段丢掉**。
///
/// 时刻缺席时那一段本来就不该出现，直接拼会留下一个孤零零的前导分隔符。
fn segments(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn clock(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s < 3600 {
        format!("{:02}:{:02}", s / 60, s % 60)
    } else {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    }
}

fn parse(stamp: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(stamp)
        .ok()
        .map(|at| at.with_timezone(&Local))
}

/// 服务端时刻到此刻的时长。解不出来、或者时钟倒着走时给 `None`——宁可少一格计时，
/// 也不摆一个从 0 开始爬的假秒表。
fn since(stamp: &str) -> Option<Duration> {
    Local::now()
        .signed_duration_since(parse(stamp)?)
        .to_std()
        .ok()
}

fn hhmm(stamp: &str) -> Option<String> {
    Some(parse(stamp)?.format("%H:%M").to_string())
}

fn terminal_times(entry: &TaskEntry) -> Option<String> {
    let started = entry.started_at.as_deref()?;
    let finished = entry.finished_at.as_deref()?;
    let elapsed = parse(finished)?
        .signed_duration_since(parse(started)?)
        .to_std()
        .ok()?;
    Some(format!(
        "开跑 {} · 结束 {} · 用时 {}",
        hhmm(started)?,
        hhmm(finished)?,
        clock(elapsed)
    ))
}

/// 房间泳道的「已等待」按分钟报。秒级精度在这里没有意义——它衡量的是
/// 「队列忙了多久没腾出空来」。
fn minutes(elapsed: Duration) -> String {
    let m = elapsed.as_secs() / 60;
    if m < 60 {
        format!("{m} 分钟")
    } else {
        format!("{} 小时 {} 分钟", m / 60, m % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued(task_id: &str, dbnum: u32, start: i32, end: i32) -> QueueRow {
        QueueRow {
            task_id: task_id.into(),
            dbnum,
            db_type: "DESI".into(),
            state: "queued".into(),
            start_sesno: start,
            end_sesno: end,
        }
    }

    #[test]
    fn notices_share_retry_locks_and_match_project_batch_and_unit() {
        use crate::model_update::{Outcome, BatchResult};
        let mut task = entry("task-a", 6, "partial");
        task.result = Some(Outcome {
            batch: Some(BatchResult {
                dbnum: 6,
                end_sesno: 22,
                status: BatchStatus::Applied,
                ..Default::default()
            }),
            units: vec![UnitResult {
                dbnum: 6,
                root_refno: "6/2".into(),
                status: UnitStatus::Failed,
                message: Some("网格生成超时".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut model = vm(vec![], vec![task]);
        let mut state = State::default();
        model.pending.push(PendingModelUnit {
            dbnum: 6,
            root_refno: "6/2".into(),
            source_end_sesno: 21,
            attempts: 3,
            ..Default::default()
        });
        let notice = status(&model).recent_tasks.remove(0);
        assert_eq!(notice.note, "网格生成超时");
        assert!(model.notification_targets(&notice).is_empty());
        model.pending[0].source_end_sesno = 22;
        assert_eq!(model.notification_targets(&notice).len(), 1);
        assert!(matches!(
            state.retry_notice(&model, &notice, "6/2"),
            Some(Cmd::RetryPendingUnit { dbnum: 6, .. })
        ));
        assert!(state.retry_notice(&model, &notice, "6/2").is_none());
        state.retry_failed("6/2");
        model.pending_stale = true;
        assert!(state.retry_notice(&model, &notice, "6/2").is_none());
        model.pending_stale = false;
        model.project = "another".into();
        assert!(status(&model).recent_tasks.is_empty());
        assert!(state.retry_notice(&model, &notice, "6/2").is_none());
        model.project = "ProjAMS".into();
        model.tasks_error = Some("offline".into());
        assert!(status(&model).recent_tasks.is_empty());
        assert!(state.retry_notice(&model, &notice, "6/2").is_none());
    }

    #[test]
    fn status_uses_finished_time_across_offsets_and_never_guesses_a_missing_task_id() {
        let timed = |id, db, phase, stamp: &str| {
            let mut task = entry(id, db, phase);
            task.finished_at = Some(stamp.to_owned());
            task
        };
        let mut state = vm(
            vec![],
            vec![
                timed("first", 3, "failed", "2026-07-30T14:40:00+08:00"),
                timed("later", 5, "partial", "2026-07-30T07:10:00Z"),
                timed("last", 6, "succeeded", "2026-07-30T15:45:00+08:00"),
            ],
        );
        assert_eq!(status(&state).latest, Some((6, Phase::Succeeded)));
        assert_eq!(
            status(&state)
                .recent_tasks
                .iter()
                .map(|t| t.task_id.as_str())
                .collect::<Vec<_>>(),
            ["last", "later", "first"]
        );
        assert_eq!(status(&state).incident, Some((5, "later".to_owned())));
        state.tasks = vec![timed(" ", 7, "failed", "2026-07-30T18:15:00+08:00")];
        assert!(status(&state).incident.is_none());
        assert!(status(&state).recent_tasks.is_empty());
    }

    #[test]
    fn status_incident_is_scoped_and_disappears_for_a_stale_snapshot() {
        let mut other = entry("unrelated", 91, "failed");
        other.project = "Other".into();
        let mut state = vm(
            vec![],
            vec![
                other,
                entry("ok", 42, "succeeded"),
                entry("bad", 31, "partial"),
            ],
        );
        state.loaded = true;
        let bar = status(&state);
        assert_eq!(bar.latest, Some((42, Phase::Succeeded)));
        assert_eq!(bar.incident, Some((31, "bad".to_owned())));
        assert_eq!(bar.active, 0);
        state.tasks_error = Some("offline".into());
        assert!(status(&state).incident.is_none());
        state.tasks_error = None;
        state.monitoring_off = true;
        assert!(status(&state).latest.is_none());
    }

    fn entry(task_id: &str, dbnum: u32, state: &str) -> TaskEntry {
        TaskEntry {
            task_id: task_id.into(),
            kind: KIND_DATA_BATCH.into(),
            state: state.into(),
            project: "ProjAMS".into(),
            dbnum: Some(dbnum),
            db_type: Some("DESI".into()),
            ..Default::default()
        }
    }

    fn vm(queue: Vec<QueueRow>, tasks: Vec<TaskEntry>) -> Vm {
        Vm {
            project: "ProjAMS".into(),
            mdb: "/ALL".into(),
            namespace: "plant".into(),
            queue: QueueSnapshot {
                paused: false,
                rows: queue,
            },
            tasks,
            loaded: true,
            ..Default::default()
        }
    }

    // ------------------------------------------------ 终态明细的渲染取证

    /// 把一帧里画出来的所有文字按绘制顺序收成一串——终态明细是 `ui.label` 画出来的，
    /// 只有真画一遍才验得了「画了没有 / 顺序对不对」。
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

    /// 把队列面板真画一帧（连画三帧等字体加载），把画出来的文字按绘制顺序收成一串。
    /// `opened` 里的 task_id 显式展开——终态行默认收起，不展开就验不到明细。
    fn painted(model: &Vm, opened: &[&str]) -> String {
        // 默认筛选只留有活的行，终态成功行会被筛掉——这里按「全部」看。
        let mut state = State {
            filter: Filter::All,
            ..Default::default()
        };
        for task_id in opened {
            // 与点箭头是同一件事。
            state.toggle(task_id);
        }

        let ctx = egui::Context::default();
        let t = crate::style::theme_tokens::current();
        let d = Density::Standard;
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 1000.0));
        let mut cmds = Vec::new();
        let mut text = String::new();
        // 头一帧字体还没加载，`ui.label` 落成空 galley（Noop）；多跑几帧再取文字。
        for _ in 0..3 {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            });
            egui::Area::new(egui::Id::unique("task-queue-test"))
                .fixed_pos(screen.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(screen.size());
                    ui.set_max_size(screen.size());
                    show(ui, &t, d, model, &mut state, false, &mut cmds);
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

    /// 一条终态数据批次行展开之后，明细区实际画出来的全部文字。
    fn terminal_text(batch: crate::model_update::BatchResult) -> String {
        let mut task = entry("db-8000-1", 8000, "succeeded");
        task.start_sesno_time = Some("2026-08-07T09:26:00+08:00".into());
        task.end_sesno_time = Some("2026-08-07T14:10:00+08:00".into());
        task.units_done = Some(2);
        task.total_units = Some(2);
        task.result = Some(crate::model_update::Outcome {
            status: crate::model_update::RunStatus::Success,
            batch: Some(batch),
            ..Default::default()
        });
        let model = vm(Vec::new(), vec![task]);
        painted(&model, &["db-8000-1"])
    }

    /// 已经配好 `dbnums` / `read_face` 的 `Vm` 画一帧，返回画出来的文字。
    fn verdict_text_for(model: &Vm) -> String {
        painted(model, &["db-8000-1"])
    }

    /// 一条已完成的终态数据批次行（判决明细就画在它的第二行）。
    fn terminal_row() -> TaskEntry {
        let mut task = entry("db-8000-1", 8000, "succeeded");
        task.start_sesno_time = Some("2026-08-07T09:26:00+08:00".into());
        task.end_sesno_time = Some("2026-08-07T14:10:00+08:00".into());
        task.result = Some(crate::model_update::Outcome {
            status: crate::model_update::RunStatus::Success,
            batch: Some(batch_with_advance(None)),
            ..Default::default()
        });
        task
    }

    fn batch_with_advance(
        advance: Option<crate::model_update::CredentialAdvance>,
    ) -> crate::model_update::BatchResult {
        crate::model_update::BatchResult {
            dbnum: 8000,
            db_type: "DESI".into(),
            start_sesno: 41,
            end_sesno: 48,
            status: BatchStatus::Applied,
            changed_elements: 85,
            added_elements: 18,
            modified_elements: 64,
            deleted_elements: 3,
            credential_advance: advance,
            ..Default::default()
        }
    }

    /// 正常前移：终态明细里真画出一行「凭证前移 12/12 根（免了重生成）」，
    /// 位置在「并入保存」之后、增删改三数之前（VAL-ADV-001）。
    #[test]
    fn the_normal_credential_advance_line_is_painted_after_the_save_window() {
        let text = terminal_text(batch_with_advance(Some(
            crate::model_update::CredentialAdvance {
                requested: 12,
                advanced: 12,
                degraded: None,
            },
        )));
        assert!(
            text.contains("凭证前移 12/12 根（免了重生成）"),
            "正常前移那一行没画出来：{text}"
        );
        assert!(!text.contains("凭证前移退化"), "退化句不该出现：{text}");
        let applied = text.find("已应用").expect("批次终态行");
        let advance = text.find("凭证前移 12/12").expect("凭证前移行");
        let changes = text.find("共 85 项变化").expect("增删改三数句");
        assert!(
            applied < advance && advance < changes,
            "凭证前移行必须夹在终态行与增删改三数之间：{text}"
        );
    }

    /// 退化：只说原因、说全部根按过期重算，正常形态句不出现（VAL-ADV-002）。
    #[test]
    fn the_degraded_credential_advance_line_replaces_the_normal_one() {
        let text = terminal_text(batch_with_advance(Some(
            crate::model_update::CredentialAdvance {
                requested: 0,
                advanced: 0,
                degraded: Some("candidates_ratio_above_threshold".into()),
            },
        )));
        assert!(
            text.contains("凭证前移退化：candidates_ratio_above_threshold（全部根按过期重算）"),
            "退化那一行没画出来：{text}"
        );
        assert!(!text.contains("免了重生成"), "正常形态句不许出现：{text}");
        assert!(!text.contains("凭证前移 0/0"), "不许画成 0/0 根：{text}");
        // 其余段落照常。
        assert!(text.contains("共 85 项变化"), "{text}");
        assert!(text.contains("2 / 2 个交付单元已生成"), "{text}");
    }

    /// 整格缺席：渲染结果里没有任何「凭证前移」字样，其余明细段落照旧（VAL-ADV-003）。
    #[test]
    fn a_missing_credential_advance_paints_no_such_line() {
        let text = terminal_text(batch_with_advance(None));
        assert!(!text.contains("凭证前移"), "缺席时不许出现这行：{text}");
        assert!(text.contains("已应用"), "批次终态行照常：{text}");
        assert!(text.contains("共 85 项变化"), "增删改三数照常：{text}");
        assert!(
            text.contains("2 / 2 个交付单元已生成"),
            "单元计数照常：{text}"
        );
    }

    /// 落后时补「已追平 N 根」：顺序在「模型水位在 <时刻> 那次保存」之后（VAL-VERDICT-001）。
    /// 「追赶中 N 根」不重复进明细——它在 `verdict_label()` 里。
    #[test]
    fn verdict_note_reports_caught_up_roots_after_the_watermark_time() {
        let db = DbnumStatus {
            dbnum: 8000,
            model_verdict: Some("lagging".into()),
            model_chasing_roots: Some(4),
            model_caught_up_roots: Some(8),
            model_dead_roots: Some(1),
            model_sesno_time: Some("2026-08-07T14:10:00+08:00".into()),
            ..Default::default()
        };
        let note = db.verdict_note().expect("三格都有，note 不该是 None");
        assert!(note.contains("已追平 8 根"), "{note}");
        let at = note.find("模型水位在").expect("水位时刻那一句");
        let caught = note.find("已追平 8 根").expect("追平那一句");
        let dead = note.find("1 根已放弃").expect("已放弃那一句");
        assert!(at < caught && caught < dead, "分句顺序错了：{note}");
        assert!(
            !note.contains("追赶中"),
            "追赶中在 label 里，不进 note：{note}"
        );

        // label 照旧说「追赶中 4 根」，与 note 各说各的半边，不重复。
        let label = db.verdict_label().unwrap();
        assert!(label.contains("落后") && label.contains("4 根"), "{label}");
    }

    /// 不判时补「N 根尚未生成」：不判仍是中性态，label 保持原话（VAL-VERDICT-002）。
    #[test]
    fn verdict_note_reports_lazy_roots_without_calling_it_lagging() {
        let db = DbnumStatus {
            dbnum: 8000,
            model_verdict: Some("not_judged".into()),
            model_verdict_reason: Some("no_generation_roots".into()),
            model_lazy_roots: Some(3),
            ..Default::default()
        };
        let note = db.verdict_note().expect("lazy 有值就该有一句");
        assert!(note.contains("3 根尚未生成"), "{note}");
        assert_eq!(note, "3 根尚未生成", "没有水位时刻就只这一句");
        assert_eq!(
            db.verdict_label().as_deref(),
            Some("模型水位不判（没有生成根）"),
            "不判仍是中性态"
        );
    }

    /// 两枚根数都缺席（老服务端）：两句都不画，原有分句照旧（VAL-VERDICT-003）。
    #[test]
    fn verdict_note_omits_root_counts_when_the_server_is_silent() {
        let db = DbnumStatus {
            dbnum: 8000,
            model_verdict: Some("lagging".into()),
            model_sesno_time: Some("2026-08-07T14:10:00+08:00".into()),
            ..Default::default()
        };
        let note = db.verdict_note().unwrap();
        assert!(!note.contains("已追平"), "缺席不许画成 0 根：{note}");
        assert!(!note.contains("尚未生成"), "缺席不许画成 0 根：{note}");
        assert!(note.starts_with("模型水位在 "), "{note}");
        assert!(!note.contains(" · "), "只剩一句就没有分隔符：{note}");

        // 真给 0 也不画——0 根已追平不是一条消息。
        let zero = DbnumStatus {
            model_caught_up_roots: Some(0),
            model_lazy_roots: Some(0),
            ..Default::default()
        };
        assert_eq!(zero.verdict_note(), None, "全空就整句不画");
    }

    /// 契约解码：两枚根数要真解出来，`model_lazy_roots: null` 解成 `None` 而不是 0。
    #[test]
    fn dbnum_status_decodes_the_caught_up_and_lazy_roots() {
        let db: DbnumStatus = serde_json::from_str(
            r#"{"dbnum":8000,"db_type":"DESI","model_verdict":"lagging",
                "model_caught_up_roots":8,"model_lazy_roots":null}"#,
        )
        .unwrap();
        assert_eq!(db.model_caught_up_roots, Some(8));
        assert_eq!(db.model_lazy_roots, None);

        let legacy: DbnumStatus =
            serde_json::from_str(r#"{"dbnum":8000,"db_type":"DESI"}"#).unwrap();
        assert_eq!(legacy.model_caught_up_roots, None);
        assert_eq!(legacy.model_lazy_roots, None);
    }

    /// 悬停与行内明细第二行消费的是同一份 `verdict_note()` 结果：渲染路径上只有一个
    /// 调用点（VAL-VERDICT-004）。两处各算一遍就会各说各话。
    #[test]
    fn verdict_note_is_computed_once_for_both_consumers() {
        let source = include_str!("task_queue.rs").replace("\r\n", "\n");
        let body = source.split_once("mod tests {").expect("正文").0;
        assert_eq!(
            body.matches("verdict_note()").count(),
            1,
            "verdict_note() 只该在 rows() 的判决索引里算一次"
        );
        // 那一处把结果塞进 RowVm，悬停与明细都读同一个字段。
        assert!(body.contains("db.verdict_note()"), "调用点应在判决索引里");
        assert!(
            body.contains("pub verdict_note: Option<String>"),
            "RowVm 带着它"
        );
        let hover = body
            .split_once("fn queue_row(")
            .expect("行")
            .1
            .split_once("fn early_run_button(")
            .expect("下一个函数")
            .0;
        assert!(
            hover.contains("row.verdict_note.as_deref()"),
            "悬停读 RowVm"
        );
        let detail = body
            .split_once("fn row_detail(")
            .expect("明细")
            .1
            .split_once("fn terminal_detail(")
            .expect("下一个函数")
            .0;
        assert!(
            detail.contains("row.verdict_note.as_deref()"),
            "行内明细第二行读同一个字段"
        );
    }

    /// 判决明细的两枚根数在**两种供数模式**下都真画出来（VAL-VERDICT-004 后半句）：
    /// 判决说的是服务端模型水位对数据水位，库供数读的 `inst_relate` 正是那份模型。
    #[test]
    fn the_caught_up_line_is_painted_in_both_read_faces() {
        for face in [ReadFaceKind::Service, ReadFaceKind::Store] {
            let db = DbnumStatus {
                dbnum: 8000,
                db_type: "DESI".into(),
                model_verdict: Some("lagging".into()),
                model_chasing_roots: Some(4),
                model_caught_up_roots: Some(8),
                model_lazy_roots: Some(3),
                model_sesno_time: Some("2026-08-07T14:10:00+08:00".into()),
                ..Default::default()
            };
            let mut model = vm(Vec::new(), vec![terminal_row()]);
            model.dbnums = vec![db];
            model.read_face = face;
            let text = verdict_text_for(&model);
            assert!(
                text.contains("已追平 8 根"),
                "{face:?} 下追平那句没画出来：{text}"
            );
            assert!(
                text.contains("3 根尚未生成"),
                "{face:?} 下未生成那句没画出来：{text}"
            );
            let at = text.find("模型水位在").expect("水位时刻");
            let caught = text.find("已追平 8 根").expect("追平");
            assert!(at < caught, "{face:?} 下顺序错了：{text}");
            // 两句是同一份 note 用 ` · ` 拼出来的，中间不该被别的分句插队。
            assert!(
                text.contains("已追平 8 根 · 3 根尚未生成"),
                "{face:?} 下两句没连成一句：{text}"
            );
        }
    }

    #[test]
    fn service_identity_distinguishes_match_legacy_and_each_mismatch() {
        let mut model = vm(Vec::new(), Vec::new());
        model.health = Some(Health {
            project: "ProjAMS".into(),
            mdb: Some("ALL".into()),
            namespace: Some("plant".into()),
            ..Default::default()
        });
        assert_eq!(model.identity_status(), IdentityStatus::Match);
        assert!(model.can_mutate());

        model.health.as_mut().unwrap().mdb = None;
        model.health.as_mut().unwrap().namespace = None;
        assert_eq!(model.identity_status(), IdentityStatus::Legacy);
        assert!(model.can_mutate(), "老服务缺少身份字段时保持兼容");

        model.health.as_mut().unwrap().mdb = Some(String::new());
        model.health.as_mut().unwrap().namespace = Some(String::new());
        assert_eq!(
            model.identity_status(),
            IdentityStatus::Mismatch,
            "新服务显式返回空身份不是旧服务兼容场景"
        );

        for (project, mdb, namespace) in [
            ("Other", "/ALL", "plant"),
            ("ProjAMS", "/OTHER", "plant"),
            ("ProjAMS", "/ALL", "other"),
        ] {
            model.health = Some(Health {
                project: project.into(),
                mdb: Some(mdb.into()),
                namespace: Some(namespace.into()),
                ..Default::default()
            });
            assert_eq!(model.identity_status(), IdentityStatus::Mismatch);
            assert!(!model.can_mutate());
        }
    }

    /// 库供数下两边身份对不上要另说一句（计划 D12 后半）。三个前提缺一不说：这一面是
    /// 库供数、两边身份都在场、且真的对不上。服务供数不进这条路——那一面的身份与
    /// `/health` 同源，比的是服务端和它自己。
    #[test]
    fn only_store_mode_says_the_two_sides_are_different_projects() {
        let mut model = vm(Vec::new(), Vec::new());
        model.read_face = ReadFaceKind::Store;
        model.health = Some(Health {
            project: "Other".into(),
            mdb: Some("/OTHER".into()),
            namespace: Some("other".into()),
            ..Default::default()
        });

        let line = model
            .identity_mismatch_line()
            .expect("库供数 + 两边都在场 + 对不上 = 要说");
        // 两边各自的三格都要写出来，人才知道该改哪一头。
        for expected in ["ProjAMS", "/ALL", "plant", "Other", "/OTHER", "other"] {
            assert!(line.contains(expected), "{line}");
        }

        model.read_face = ReadFaceKind::Service;
        assert_eq!(
            model.identity_mismatch_line(),
            None,
            "服务供数下身份与 /health 同源，不是两套数据源撞了"
        );

        model.read_face = ReadFaceKind::Store;
        model.health.as_mut().unwrap().namespace = None;
        assert_eq!(
            model.identity_mismatch_line(),
            None,
            "老服务端不给身份字段是 Legacy，不许当成对不上"
        );

        model.health = None;
        assert_eq!(model.identity_mismatch_line(), None, "还没取到 /health");

        model.health = Some(Health {
            project: "ProjAMS".into(),
            mdb: Some("ALL".into()),
            namespace: Some("plant".into()),
            ..Default::default()
        });
        assert_eq!(model.identity_mismatch_line(), None, "对得上就不说");
    }

    /// direct 形态下 gen-model 不起 worker，`/health` 把 `worker_alive` 报成 `null`、
    /// 另给 `data_read_mode: "direct"`。执行请求会入队却没人出队——这一档必须把
    /// 执行类按钮灰掉，但暂停 / 恢复（只改调度器旗标）与预览不受影响。
    #[test]
    fn direct_mode_without_a_worker_blocks_execution_but_not_pause() {
        let mut model = vm(Vec::new(), Vec::new());
        model.health = Some(Health {
            project: "ProjAMS".into(),
            mdb: Some("ALL".into()),
            namespace: Some("plant".into()),
            data_read_mode: Some("direct".into()),
            worker_alive: None,
            ..Default::default()
        });
        assert!(model.can_mutate(), "身份对得上，暂停 / 恢复照常");
        assert!(!model.can_execute());
        let reason = model.execution_blocked_reason().expect("必须说出原因");
        assert!(
            reason.contains("direct") && reason.contains("worker"),
            "{reason}"
        );

        // 服务端换了大小写或带空格，判定不许因此失守。
        model.health.as_mut().unwrap().data_read_mode = Some(" Direct ".into());
        assert!(!model.can_execute());
    }

    /// 老服务端两个键都不给：不是 direct，也没说 worker 死了——行为与今天逐字节一致。
    /// `data_read_mode: "db"` 同理。
    #[test]
    fn old_servers_without_data_read_mode_stay_executable() {
        let mut model = vm(Vec::new(), Vec::new());
        model.health = Some(Health {
            project: "ProjAMS".into(),
            mdb: Some("ALL".into()),
            namespace: Some("plant".into()),
            ..Default::default()
        });
        assert_eq!(model.execution_blocked_reason(), None);
        assert!(model.can_execute());

        model.health.as_mut().unwrap().data_read_mode = Some("db".into());
        assert!(model.can_execute());

        // direct 形态但 worker 已起（gen-model G1 落地后）：不再拦。
        model.health.as_mut().unwrap().data_read_mode = Some("direct".into());
        model.health.as_mut().unwrap().worker_alive = Some(true);
        assert!(model.can_execute());

        // 还没取到过 /health：不知道就不拦，与今天一致。
        model.health = None;
        assert!(model.can_execute());
    }

    /// worker 明说自己死了，比「direct 没起」更要紧，理由要说前者；身份不对时
    /// `can_execute` 与 `can_mutate` 一起为假。
    #[test]
    fn a_dead_worker_outranks_direct_mode_in_the_reason() {
        let mut model = vm(Vec::new(), Vec::new());
        model.health = Some(Health {
            project: "ProjAMS".into(),
            mdb: Some("ALL".into()),
            namespace: Some("plant".into()),
            data_read_mode: Some("direct".into()),
            worker_alive: Some(false),
            ..Default::default()
        });
        let reason = model.execution_blocked_reason().expect("必须说出原因");
        assert!(reason.contains("未存活"), "{reason}");
        assert!(!model.can_execute());

        model.health.as_mut().unwrap().worker_alive = Some(true);
        model.health.as_mut().unwrap().mdb = Some("/OTHER".into());
        assert!(!model.can_mutate());
        assert!(!model.can_execute());
        assert_eq!(
            model.execution_blocked_reason(),
            None,
            "身份不对是 can_mutate 的账，不在这一档里重复报"
        );
    }

    /// 取回工作旁那行提示只数会执行的 DESI：排除 / 阻断 / 够不着的不算，尚无数据水位的
    /// 单独数——它的 `file_latest − applied` 是整库会话数，不是「落后的保存」。
    #[test]
    fn watermark_lag_counts_only_in_scope_desi_and_splits_unestablished() {
        let db = |dbnum, db_type: &str, applied, latest| DbnumStatus {
            dbnum,
            db_type: db_type.into(),
            applied_sesno: applied,
            file_latest_sesno: latest,
            initialized: applied > 0,
            ..Default::default()
        };
        let mut model = vm(Vec::new(), Vec::new());
        model.dbnums = vec![
            db(7997, "DESI", 41, 49),
            db(8000, "desi", 100, 100),
            db(8021, "DESI", 0, 66),
            db(8003, "CATA", 5, 9),
            DbnumStatus {
                blocked: true,
                ..db(8004, "DESI", 20, 30)
            },
            DbnumStatus {
                excluded: true,
                ..db(8005, "DESI", 20, 30)
            },
            DbnumStatus {
                not_in_project: true,
                ..db(8006, "DESI", 0, 30)
            },
            // 文件回退到水位之下：差额为负，按 0 计，不许变成 u32 回绕。
            db(8007, "DESI", 50, 40),
        ];
        assert_eq!(
            model.watermark_lag(),
            WatermarkLag {
                data_behind: 8,
                data_unestablished: 1,
                model_lagging: 0,
            }
        );

        // 模型水位那一枚只认服务端的三态判决：`lagging` 数进去；`not_judged` 是中性态、
        // `in_sync` 无事、认不出的字面值与缺席都不算；范围之外的库（阻断 / 排除 / 够不着）
        // 即便 lagging 也不数——它们本来就不在「会执行」那一边。
        let judged = |dbnum, verdict: &str| DbnumStatus {
            model_verdict: Some(verdict.into()),
            ..db(dbnum, "DESI", 10, 12)
        };
        model.dbnums = vec![
            judged(7997, "lagging"),
            judged(8000, "in_sync"),
            judged(8001, "not_judged"),
            judged(8002, "brand_new_word"),
            DbnumStatus {
                blocked: true,
                ..judged(8004, "lagging")
            },
            DbnumStatus {
                model_verdict: Some("lagging".into()),
                ..db(8021, "DESI", 0, 66)
            },
        ];
        let lag = model.watermark_lag();
        assert_eq!(lag.model_lagging, 1, "{lag:?}");
        assert_eq!(lag.data_unestablished, 1);
        assert!(!lag.is_empty());

        model.dbnums.clear();
        assert!(
            model.watermark_lag().is_empty(),
            "取不到 /dbnums 时那一行不画"
        );
    }

    /// `/dbnums` 早就带着水位两端，plant-ui 只是没解——解出来才算真接上。
    #[test]
    fn dbnum_status_decodes_the_watermark_pair() {
        let report: DbnumReport = serde_json::from_str(
            r#"{"dbnums":[{"dbnum":7997,"db_type":"DESI","file_name":"ams7997_0001",
                "file_path":"C:/p/ams7997_0001","file_size":1,"file_latest_sesno":49,
                "applied_sesno":41,"initialized":true,"blocked":false,"excluded":false}]}"#,
        )
        .unwrap();
        let db = &report.dbnums[0];
        assert_eq!((db.applied_sesno, db.file_latest_sesno), (41, 49));
        assert!(db.initialized);

        let legacy: DbnumStatus = serde_json::from_str(r#"{"dbnum":1,"db_type":"DESI"}"#).unwrap();
        assert_eq!((legacy.applied_sesno, legacy.file_latest_sesno), (0, 0));
        assert!(!legacy.initialized);
    }

    /// `/dbnums` 的判决列（gen-model ADR-060 / C2）要真解出来；三态里 `not_judged` 是
    /// 中性态，文案说「不判」带理由、不说「落后」（d-594 Q4）；老服务端不给整格 `None`。
    #[test]
    fn dbnum_status_decodes_the_verdict_columns_and_keeps_not_judged_neutral() {
        let report: DbnumReport = serde_json::from_str(
            r#"{"data_face":"read-through","dbnums":[
                {"dbnum":7997,"db_type":"DESI","applied_sesno":0,"initialized":false,
                 "model_sesno":0,"model_sesno_time":null,"model_verdict":"not_judged",
                 "model_verdict_reason":"read-through","model_caught_up_roots":0,
                 "model_chasing_roots":0,"model_dead_roots":0,"model_lazy_roots":null,
                 "model_source":"memory","model_source_reason":"read-through"},
                {"dbnum":8000,"db_type":"DESI","applied_sesno":49,"initialized":true,
                 "model_sesno":47,"model_verdict":"lagging","model_chasing_roots":3},
                {"dbnum":8021,"db_type":"DESI","applied_sesno":66,"initialized":true,
                 "model_sesno":66,"model_verdict":"in_sync"},
                {"dbnum":8003,"db_type":"DESI","applied_sesno":41,"initialized":true}]}"#,
        )
        .unwrap();
        let [cold, lagging, in_sync, legacy] = report.dbnums.as_slice() else {
            panic!("四行");
        };
        let cold_label = cold.verdict_label().unwrap();
        assert!(
            cold_label.contains("不判") && cold_label.contains("读透"),
            "{cold_label}"
        );
        assert!(!cold_label.contains("落后"), "{cold_label}");
        assert_eq!(cold.model_sesno, Some(0));

        let lagging_label = lagging.verdict_label().unwrap();
        assert!(
            lagging_label.contains("落后") && lagging_label.contains("3 根"),
            "{lagging_label}"
        );
        assert_eq!(lagging.model_sesno, Some(47));

        assert_eq!(
            in_sync.verdict_label().as_deref(),
            Some("模型水位已追平数据水位")
        );

        assert_eq!(legacy.model_verdict, None);
        assert_eq!(legacy.verdict_label(), None, "老服务端不给判决，整格不画");
        assert_eq!(legacy.model_sesno, None);
    }

    /// `/health` 多出来的 `data_read_mode` 键要真解出来，而不是被 `serde(default)`
    /// 静默吞成 None——那样 direct 判定永远不会亮。
    #[test]
    fn health_decodes_data_read_mode() {
        let health: Health = serde_json::from_str(
            r#"{"project":"ProjAMS","mdb":"/ALL","namespace":"plant",
                "data_read_mode":"direct","worker_alive":null,"worker_idle_secs":null}"#,
        )
        .unwrap();
        assert_eq!(health.data_read_mode.as_deref(), Some("direct"));
        assert_eq!(health.worker_alive, None);

        let legacy: Health = serde_json::from_str(r#"{"project":"ProjAMS"}"#).unwrap();
        assert_eq!(legacy.data_read_mode, None);
    }

    /// `/health.capabilities`（spec §4.1）：批量形上限真解出来；老服务端没有整块、块里没这一格、
    /// 格写成字符串 / 小数 / null 都是「没声明」，整份 `/health` 照常解析、老字段不受影响。
    #[test]
    fn health_capabilities_read_the_batch_limit_and_tolerate_absence() {
        let declared: Health = serde_json::from_str(
            r#"{"project":"ProjAMS","data_read_mode":"direct",
                "capabilities":{"dbnum_model_ensure":true,"model_lines":true,"model_records_batch_max_roots":64,
                                "mesh_batch_max_keys":1024,"mesh_formats":["mesh","glb"]}}"#,
        )
        .unwrap();
        assert_eq!(
            declared.capabilities.model_records_batch_max_roots,
            Some(64)
        );
        assert_eq!(declared.capabilities.mesh_batch_max_keys, Some(1024));
        assert_eq!(declared.capabilities.model_lines, Some(true));
        assert_eq!(declared.data_read_mode.as_deref(), Some("direct"));

        let legacy: Health = serde_json::from_str(r#"{"project":"ProjAMS"}"#).unwrap();
        assert_eq!(legacy.capabilities, HealthCapabilities::default());
        assert_eq!(legacy.capabilities.model_records_batch_max_roots, None);
        assert_eq!(legacy.capabilities.mesh_batch_max_keys, None);
        assert_eq!(legacy.capabilities.model_lines, None);

        for odd in [r#""64""#, "64.5", "null", "-1", r#"{"max":64}"#] {
            let health: Health = serde_json::from_str(&format!(
                r#"{{"project":"ProjAMS","capabilities":{{"model_records_batch_max_roots":{odd}}}}}"#
            ))
            .unwrap_or_else(|error| panic!("{odd}：{error}"));
            assert_eq!(
                health.capabilities.model_records_batch_max_roots, None,
                "{odd} 不是非负整数，按没声明"
            );
            assert_eq!(health.project, "ProjAMS");
        }
    }

    #[test]
    fn health_decodes_pbs_section_and_tolerates_absence() {
        let health: Health = serde_json::from_str(
            r#"{"project":"ProjAMS","pbs":{"status":"done","reinit":{
                "status":"done","stage":"done","started_at":"2026-11-26T11:40:02+08:00",
                "finished_at":"2026-11-26T11:43:54+08:00","failed_stage":null,"error":null
            }}}"#,
        )
        .unwrap();
        let pbs = health.pbs.expect("pbs section");
        assert_eq!(pbs.status, "done");
        assert_eq!(
            pbs.reinit.as_ref().and_then(|r| r.finished_at.as_deref()),
            Some("2026-11-26T11:43:54+08:00")
        );

        let legacy: Health = serde_json::from_str(r#"{"project":"ProjAMS"}"#).unwrap();
        assert_eq!(legacy.pbs, None);
    }

    /// 契约形状对不上是最贵的一类错：终态摘要的 `batch` 是**单数**，
    /// 解成数组的话会静默空掉，界面上看不出任何异样。
    #[test]
    fn terminal_result_decodes_the_singular_batch() {
        let list: TaskList = serde_json::from_str(
            r#"{"tasks":[{
                "task_id":"db-7997-1","kind":"data_batch","state":"partial","project":"ProjAMS",
                "created_at":"2026-07-27T10:00:00+08:00","started_at":"2026-07-27T10:00:05+08:00",
                "finished_at":"2026-07-27T10:04:00+08:00","dbnum":7997,"db_type":"DESI",
                "start_sesno":1024,"end_sesno":1038,"units_done":22,"total_units":24,
                "events_seen":48,
                "result":{"project":"ProjAMS","status":"partial",
                    "batch":{"dbnum":7997,"db_type":"DESI","file_path":"d.db",
                             "start_sesno":1024,"end_sesno":1038,"status":"applied",
                             "merged_sesnos":[1032,1034],"changed_elements":512},
                    "units":[{"dbnum":7997,"root_refno":"24384/12","noun":"EQUI",
                              "status":"failed","attempts":3}],
                    "warnings":[]}
            }]}"#,
        )
        .expect("终态任务行应当能解出来");
        let task = &list.tasks[0];
        let batch = task.result.as_ref().unwrap().batch.as_ref().unwrap();
        assert_eq!(batch.merged_sesnos, vec![1032, 1034]);
        assert_eq!(task.failed_units()[0].attempts, 3);
    }

    #[test]
    fn a_manual_preview_is_attached_only_to_the_tasks_named_by_the_receipt() {
        let preview = Preview {
            dbnums: vec![crate::model_update::DbPreview {
                dbnum: 8000,
                net_added: 10,
                net_modified: 20,
                net_deleted: 3,
                ..Default::default()
            }],
            ..Default::default()
        };
        let batch = |task_id: &str| crate::model_update::EnqueuedBatch {
            task_id: task_id.into(),
            dbnum: 8000,
            ..Default::default()
        };
        let receipt = Enqueued {
            enqueued: vec![batch("new")],
            merged: vec![batch("merged")],
            already_covered: vec![8000],
            ..Default::default()
        };
        let mut model = Vm::default();

        model.remember_manual_preview(&preview, &receipt);

        assert_eq!(model.preview_changes.get("new"), Some(&33));
        assert_eq!(model.preview_changes.get("merged"), Some(&33));
        assert_eq!(
            model.preview_changes.len(),
            2,
            "没有 task_id 的覆盖项不许猜"
        );
    }

    /// 目录库不进数据批次，队列里永远没有它们的行——目录改了之后模型为什么在重算、
    /// 又为什么算得比预期多，`/health.catalogue_reconcile` 是界面上唯一说得出的地方。
    /// 精确命中时不出声（目录前移是常态，出声就是刷屏），只有退化那一档占横幅。
    #[test]
    fn a_degraded_catalogue_cascade_gets_a_banner_and_a_precise_one_stays_quiet() {
        let health: Health = serde_json::from_str(
            r#"{"catalogue_reconcile":{"origin":"startup","trigger":"requested",
                 "at":"2026-09-08T13:20:00+08:00","catalogue_cascade_degraded":true,
                 "stale_catalogue_dbnums":[7355,7356],"unreadable_catalogue_dbnums":1}}"#,
        )
        .unwrap();
        let reconcile = health.catalogue_reconcile.as_ref().expect("这一格解得出");
        assert_eq!(reconcile.stale_catalogue_dbnums, vec![7355, 7356]);
        assert_eq!(reconcile.unreadable_catalogue_dbnums, 1);
        let line = reconcile.degraded_line().expect("退化要出声");
        assert!(line.contains("db7355") && line.contains("db7356"), "{line}");
        assert!(
            line.contains("不是错误"),
            "宁多算不漏算是设计裁决，不是故障：{line}"
        );

        // 前移了、但反查精确命中：这一档不画横幅。
        let precise: Health = serde_json::from_str(
            r#"{"catalogue_reconcile":{"catalogue_cascade_degraded":false,
                 "stale_catalogue_dbnums":[7355]}}"#,
        )
        .unwrap();
        assert!(
            precise
                .catalogue_reconcile
                .expect("解得出")
                .degraded_line()
                .is_none()
        );

        // 老服务端不给这个键：整块不画，不是「没退化」。
        let old: Health = serde_json::from_str("{}").unwrap();
        assert!(old.catalogue_reconcile.is_none());
    }

    /// 欠账那一格有三种答案，不是两种。真取不到（超时 / 500）沿用上一份快照——那是
    /// 「暂时看不见」。**端点压根不在**是另一回事：gen-model 2026-09-08 起模型工作内联
    /// 进 dbnum 任务、欠账表退役，那时候还把上一份冻在界面上，人看到的是一份越来越旧、
    /// 而且永远不会自己消失的欠账清单。
    #[test]
    fn a_retired_pending_endpoint_clears_the_owed_section_instead_of_freezing_it() {
        let unit = PendingModelUnit {
            dbnum: 8000,
            root_refno: "24384/1".into(),
            source_end_sesno: 20,
            dead: true,
            ..Default::default()
        };
        let mut model = Vm::default();
        model.adopt(Poll {
            pending: vec![unit],
            pending_known: true,
            ..Default::default()
        });
        assert_eq!(model.pending.len(), 1);
        assert!(!model.pending_unsupported);
        assert_eq!(dead_letters(&model), 1);

        // 真取不到：沿用上一份，不冒充「欠账清零」。
        model.adopt(Poll {
            pending_known: false,
            ..Default::default()
        });
        assert_eq!(model.pending.len(), 1);
        assert!(!model.pending_unsupported);

        // 端点不在：整段清空并记下来，派生计数跟着归零。
        model.adopt(Poll {
            pending_known: true,
            pending_unsupported: true,
            ..Default::default()
        });
        assert!(model.pending.is_empty());
        assert!(model.pending_unsupported);
        assert_eq!(dead_letters(&model), 0);
    }

    /// 欠账行说得出自己欠的是**哪一次保存**的模型（QUEUE-FIELD-MAP §1.5）。不说来源，
    /// 一条欠账分不清是刚才那一窗留下的、还是几天前那一窗一直没补上的。
    /// 时刻缺席就整段不摆——不回落成会话号（ADR-0019）。
    #[test]
    fn an_owed_unit_names_the_save_it_owes() {
        // 这棵树 CRLF / LF 混用，`include_str!` 原样带回来；探针按 LF 写，先归一。
        let source = include_str!("task_queue.rs").replace("\r\n", "\n");
        let body = source.split_once("fn pending_line(").expect("欠账行存在").1;
        let body = &body[..body.find("\n}\n").expect("函数体收尾")];
        assert!(body.contains("unit.source_end_sesno_time"), "{body}");
        assert!(
            body.contains("来源保存") && body.contains("e3d_time(at)"),
            "时刻走 e3d_time，不摆 RFC3339 原文：{body}"
        );
    }

    #[test]
    fn an_active_retry_stays_disabled_until_the_snapshot_changes() {
        let mut state = State::default();
        state.in_flight.insert("1/2".into(), 3);
        let mut unit = PendingModelUnit {
            root_refno: "1/2".into(),
            attempts: 3,
            ..Default::default()
        };

        state.settle_retries(std::slice::from_ref(&unit));
        assert!(state.in_flight.contains_key("1/2"));
        unit.attempts = 0;
        state.settle_retries(&[unit]);
        assert!(!state.in_flight.contains_key("1/2"));
    }

    #[test]
    fn an_old_task_does_not_borrow_a_newer_failure_of_the_same_unit() {
        let unit = UnitResult {
            root_refno: "1/2".into(),
            status: UnitStatus::Failed,
            ..Default::default()
        };
        let pending = vec![PendingModelUnit {
            dbnum: 8000,
            root_refno: "1/2".into(),
            source_end_sesno: 20,
            attempts: 4,
            ..Default::default()
        }];

        assert!(pending_for_task(&pending, 8000, 10, &unit).is_none());
        assert_eq!(
            pending_for_task(&pending, 8000, 20, &unit).map(|unit| unit.attempts),
            Some(4)
        );
    }

    #[test]
    fn terminal_timing_needs_both_valid_timestamps() {
        let mut task = entry("db-8000-1", 8000, "succeeded");
        task.started_at = Some("2026-07-27T10:07:22+08:00".into());
        task.finished_at = Some("2026-07-27T10:12:00+08:00".into());
        assert_eq!(
            terminal_times(&task).as_deref(),
            Some("开跑 10:07 · 结束 10:12 · 用时 04:38")
        );
        task.finished_at = Some("bad".into());
        assert!(terminal_times(&task).is_none());
    }

    /// 房间轮的 `detail` 与数据批次的 `result` 是两种形状，不能互相踩。
    #[test]
    fn room_round_detail_feeds_the_summary_count() {
        let list: TaskList = serde_json::from_str(
            r#"{"tasks":[{"task_id":"room-1","kind":"room_recalc","state":"running",
                "project":"ProjAMS","created_at":"2026-07-27T10:00:00+08:00",
                "events_seen":0,"units_done":18,"total_units":30,
                "detail":{"panels":3,"elements":27,"dead_letters":2}}]}"#,
        )
        .expect("房间轮任务行应当能解出来");
        let mut model = vm(Vec::new(), list.tasks);
        model.health = Some(Health {
            room_incremental: true,
            ..Default::default()
        });
        assert_eq!(model.rooms_pending(), Some(30));
        model.tasks[0].detail = None;
        // 详情缺席就退回任务分母，而不是把这一格算成 0。
        assert_eq!(model.rooms_pending(), Some(30));
    }

    /// 同一个 dbnum 至多两行：一行运行中、一行排队中。下面那行必须说清自己是
    /// 冻结之后新存的会话，否则看着就是重复项。
    #[test]
    fn a_second_row_for_the_same_dbnum_explains_itself() {
        let mut running = queued("db-7997-1", 7997, 1024, 1038);
        running.state = "running".into();
        let model = vm(
            vec![running, queued("db-7997-2", 7997, 1039, 1041)],
            vec![
                entry("db-7997-1", 7997, "running"),
                entry("db-7997-2", 7997, "queued"),
            ],
        );
        let out = rows(&model);
        assert_eq!(out.len(), 2);
        assert!(!out[0].behind_frozen);
        assert!(out[1].behind_frozen);
        assert_eq!(out[1].note, "上一批已冻结，这是之后新存的会话");
    }

    /// 库供数下库行「模型来源」整格不画：`/dbnums` 说的是服务端自己从哪儿取模型，本客户端
    /// 的实例直读 `inst_relate`、不经它——画「数据库」或「内存」都是替服务端说本客户端的事
    /// （计划 §5.5）。行与明细三处绘制都只认 `RowVm.model_source`，这里钉它的来源。
    #[test]
    fn store_mode_never_paints_a_model_source() {
        let mut model = vm(
            vec![queued("db-7997", 7997, 1024, 1038)],
            vec![entry("db-7997", 7997, "queued")],
        );
        model.dbnums = vec![DbnumStatus {
            dbnum: 7997,
            db_type: "DESI".into(),
            model_source: Some(ModelSource::Memory),
            model_source_reason: Some("初始化中".into()),
            ..Default::default()
        }];

        model.read_face = ReadFaceKind::Service;
        assert!(model.paints_model_source());
        assert_eq!(rows(&model)[0].model_source, Some(ModelSource::Memory));
        assert!(rows(&model)[0].model_source_label().is_some());
        assert!(model.model_source_of(7997).is_some());

        model.read_face = ReadFaceKind::Store;
        assert!(!model.paints_model_source());
        assert_eq!(rows(&model)[0].model_source, None);
        assert_eq!(rows(&model)[0].model_source_label(), None);
        assert_eq!(model.model_source_of(7997), None);
        // 数据本身还在：切回服务供数那一格立刻回来，不用等下一拍 `/dbnums`。
        model.read_face = ReadFaceKind::Service;
        assert_eq!(rows(&model)[0].model_source, Some(ModelSource::Memory));
    }

    /// 库行的判决那一格来自 `/dbnums` 的 `model_verdict`（gen-model ADR-060 / C2），
    /// **两种供数模式都画**——它说的是服务端模型水位对数据水位，库供数读的 `inst_relate`
    /// 正是那份模型。`not_judged` 照画，但字面是「不判」不是落后；服务端没给整格 `None`。
    #[test]
    fn a_row_carries_the_servers_verdict_in_both_read_faces() {
        let mut model = vm(
            vec![queued("db-7997", 7997, 1024, 1038)],
            vec![entry("db-7997", 7997, "queued")],
        );
        model.dbnums = vec![DbnumStatus {
            dbnum: 7997,
            db_type: "DESI".into(),
            model_verdict: Some("lagging".into()),
            model_chasing_roots: Some(4),
            model_dead_roots: Some(1),
            model_sesno_time: Some("2026-08-07T14:10:00+08:00".into()),
            ..Default::default()
        }];
        for face in [ReadFaceKind::Service, ReadFaceKind::Store] {
            model.read_face = face;
            let row = &rows(&model)[0];
            assert_eq!(row.verdict, Some(Verdict::Lagging));
            let label = row.verdict_label.as_deref().unwrap();
            assert!(label.contains("落后") && label.contains("4 根"), "{label}");
            let note = row.verdict_note.as_deref().unwrap();
            assert!(
                note.contains("模型水位在") && note.contains("1 根已放弃"),
                "{note}"
            );
            assert!(row.status_line().unwrap().contains("落后"));
        }

        model.dbnums[0].model_verdict = Some("not_judged".into());
        model.dbnums[0].model_verdict_reason = Some("data_watermark_unestablished".into());
        let row = &rows(&model)[0];
        assert_eq!(row.verdict, Some(Verdict::NotJudged));
        let label = row.verdict_label.as_deref().unwrap();
        assert!(label.contains("不判") && !label.contains("落后"), "{label}");

        model.dbnums[0].model_verdict = None;
        let row = &rows(&model)[0];
        assert_eq!(row.verdict, None);
        assert_eq!(row.verdict_label, None);
        assert_eq!(row.status_line(), None, "来源与判决都没有就没有这一句");
    }

    /// 模型服务不在场时，库供数点名说是**谁**离线，并交代什么还照常。
    ///
    /// 两面同一句「读不到任务队列」会把「命令面歇了」讲成「整个客户端断了」——
    /// 库供数下树 / 属性 / 已生成模型这时候一切照旧（计划 §5.5，D12）。
    #[test]
    fn a_missing_model_service_in_store_mode_says_which_half_is_down() {
        let mut model = Vm::new(ReadFaceKind::Service);
        assert_eq!(model.offline_title(), "读不到任务队列");
        assert_eq!(model.offline_reassurance(), None);

        model = Vm::new(ReadFaceKind::Store);
        assert_eq!(model.offline_title(), "模型服务离线");
        assert_eq!(
            model.offline_reassurance(),
            Some("库供数下树 / 属性 / 已生成模型照常；生成、更新、房间要等它回来")
        );
        // 构造函数交底的就是这一面：`Default` 那一份是服务供数，库供数拿它开机
        // 会先画一帧库行「模型来源」。
        assert!(!model.paints_model_source());
    }

    /// 「排在第几位」数的是队列里还排着几个库——运行中的行不占位置。
    #[test]
    fn positions_count_queued_rows_only() {
        let mut running = queued("db-1", 1, 0, 5);
        running.state = "running".into();
        let model = vm(
            vec![running, queued("db-2", 2, 0, 5), queued("db-3", 3, 0, 5)],
            vec![
                entry("db-1", 1, "running"),
                entry("db-2", 2, "queued"),
                entry("db-3", 3, "queued"),
            ],
        );
        let out = rows(&model);
        assert_eq!(out[0].position, None);
        assert_eq!(out[1].position, Some(1));
        assert_eq!(out[2].position, Some(2));
    }

    /// 预览页的「N 个库正在应用」只数本项目 `running` 的队列行：排队中的不算
    /// （它们的会话本来就该算进「待应用」，不是重复计数），别的项目的也不算。
    #[test]
    fn applying_counts_only_this_projects_running_rows() {
        let mut running = queued("db-7997-1", 7997, 1024, 1038);
        running.state = "running".into();
        let mut theirs_row = queued("db-5-1", 5, 0, 5);
        theirs_row.state = "running".into();
        let mut theirs = entry("db-5-1", 5, "running");
        theirs.project = "OtherProj".into();
        let model = vm(
            vec![running, theirs_row, queued("db-2", 2, 0, 5)],
            vec![
                entry("db-7997-1", 7997, "running"),
                theirs,
                entry("db-2", 2, "queued"),
            ],
        );
        assert_eq!(model.applying(), 1);
    }

    /// 「应用中」与「生成中」的分界由两阶段给：有了单元分母或收到第一条单元事件
    /// 才算进入阶段二。
    #[test]
    fn phase_two_starts_at_the_first_unit_not_at_dequeue() {
        let mut running = queued("db-7997-1", 7997, 1024, 1038);
        running.state = "running".into();
        let mut model = vm(vec![running], vec![entry("db-7997-1", 7997, "running")]);
        assert_eq!(rows(&model)[0].phase, Phase::Applying);

        model.apply(
            "db-7997-1",
            serde_json::from_str(
                r#"{"kind":"model_unit_started","dbnum":7997,"root_refno":"24384/1","noun":"BRAN"}"#,
            )
            .unwrap(),
        );
        assert_eq!(rows(&model)[0].phase, Phase::Generating);
    }

    /// 搜索不受筛选芯片限制：默认视图收起了已完成行，但搜一个已完成的库要搜得到。
    #[test]
    fn search_reaches_rows_the_filter_hides() {
        let mut done = entry("db-8004-9", 8004, "succeeded");
        done.finished_at = Some("2026-07-27T10:04:00+08:00".into());
        let model = vm(vec![queued("db-7997-1", 7997, 1024, 1038)], vec![done]);
        let all = rows(&model);
        assert_eq!(visible(&all, Filter::Changed, "").len(), 1);
        assert_eq!(visible(&all, Filter::Changed, "8004").len(), 1);
    }

    /// 运行中置顶：队列再长也要一眼看得见现在在跑什么。
    #[test]
    fn the_running_row_floats_to_the_top() {
        let mut running = queued("db-9-1", 9, 0, 5);
        running.state = "running".into();
        let model = vm(
            vec![queued("db-2", 2, 0, 5), queued("db-3", 3, 0, 5), running],
            vec![
                entry("db-2", 2, "queued"),
                entry("db-3", 3, "queued"),
                entry("db-9-1", 9, "running"),
            ],
        );
        let all = rows(&model);
        let order = visible(&all, Filter::All, "");
        assert_eq!(all[order[0]].dbnum, 9);
    }

    /// 「够不着」与「排除」意思相反，不许共用一句话。
    ///
    /// 契约只有 `excluded` 的那阵子，MDB 声明了、项目目录里却没文件的库只能借
    /// 「不在当前 MDB 声明的名单里」那句话出现——读起来正好是反的（施工单 Q5）。
    /// 标题那格也得按三个理由分开数：一个两三行高的框里滚两百多行而只说「本期不执行」
    /// 等于没说（Q3）。
    #[test]
    fn unreachable_and_excluded_never_share_a_sentence() {
        let unreachable = DbnumStatus {
            dbnum: 7015,
            db_type: "DESI".into(),
            not_in_project: true,
            ..Default::default()
        };
        let excluded = DbnumStatus {
            dbnum: 8191,
            db_type: "CATA".into(),
            excluded: true,
            ..Default::default()
        };
        let out_of_mdb = DbnumStatus {
            dbnum: 8200,
            db_type: "DESI".into(),
            excluded: true,
            ..Default::default()
        };
        let blocked = DbnumStatus {
            dbnum: 8003,
            db_type: "DESI".into(),
            blocked: true,
            anomaly: Some(FileAnomaly::Missing { path: "a".into() }),
            ..Default::default()
        };

        assert_eq!(
            not_running_reason(&unreachable),
            "MDB 声明了它，当前项目目录里没有这个文件"
        );
        assert_eq!(
            not_running_reason(&out_of_mdb),
            "DESI，但不在当前 MDB 声明的名单里"
        );
        assert!(not_running_reason(&excluded).contains("非 DESI"));
        assert!(not_running_reason(&blocked).contains("文件缺失"));

        let mut model = vm(Vec::new(), Vec::new());
        model.dbnums = vec![
            unreachable,
            excluded,
            out_of_mdb,
            blocked,
            // 正常待更新的库不进这一格。
            DbnumStatus {
                dbnum: 7997,
                db_type: "DESI".into(),
                ..Default::default()
            },
        ];
        let rows = not_running(&model);
        assert_eq!(rows.len(), 4, "正常库不该混进「本期不执行」");
        assert!(rows[0].blocked, "阻断排在前面");
        assert_eq!(
            not_running_tally(&rows),
            "1 个阻断 · 1 个够不着 · 2 个不在范围内"
        );
    }

    /// 「从来没订过」不许被讲成「断线」。
    ///
    /// wasm 构建的 Feed 是个桩，开局就报一次状态。它若混进 `Down`，每一条运行中的
    /// 行都会挂上「断线期间没收到事件」——从来没连过，何来断线；而那句「明细缺 N 条」
    /// 里的 N 恰好等于服务端发过的全部，把「本来就不收」讲成了「丢了一大批」。
    #[test]
    fn a_build_that_never_subscribes_is_not_reported_as_a_dropped_connection() {
        let down = feed_notice(&Feed::Down("socket closed".into()), true, 47)
            .expect("断线且在跑，要说出来");
        assert!(down.warn);
        assert!(down.label.contains("断线"));
        assert_eq!(down.note, "明细缺 47 条");

        let never = feed_notice(&Feed::NotSubscribed("走轮询".into()), true, 47)
            .expect("没订阅也要说一句，不能默不作声");
        assert!(!never.warn, "本来就不收，不是故障");
        assert!(!never.label.contains("断线"), "{}", never.label);
        assert!(
            never.note.is_empty(),
            "没订过就没有「缺了多少条」：{}",
            never.note
        );

        // 没在跑的行与通道好着的时候都不画。
        assert!(feed_notice(&Feed::NotSubscribed("走轮询".into()), false, 47).is_none());
        assert!(feed_notice(&Feed::Live, true, 0).is_none());
        assert!(feed_notice(&Feed::Connecting, true, 0).is_none());
    }

    /// 死信自己一格，不并进「还有活没干完」。
    ///
    /// `active` 数的是「还会被干掉的活」，而死信恰恰是「不会再有人干它了」。混起来
    /// 的后果是队列跑空、状态栏显示「队列 0」，而几个根永远停在旧几何——最容易
    /// 以为都干完了的那一刻，恰恰是最需要这个数在的时候。
    #[test]
    fn dead_letters_are_counted_apart_from_the_work_that_still_moves() {
        let mut model = vm(Vec::new(), Vec::new());
        model.loaded = true;
        model.pending.push(PendingModelUnit {
            dbnum: 7997,
            root_refno: "24381/1".into(),
            attempts: 2,
            ..Default::default()
        });
        model.pending.push(PendingModelUnit {
            dbnum: 7997,
            root_refno: "24381/2".into(),
            attempts: 5,
            dead: true,
            ..Default::default()
        });

        assert_eq!(dead_letters(&model), 1);
        let bar = status(&model);
        assert_eq!(bar.dead_letters, 1);
        assert_eq!(bar.active, 0, "死信不是「还有活没干完」");
    }

    /// 只画当前项目，且**过滤要出声**：别的项目那几条不显示，但计数说得出来。
    #[test]
    fn other_projects_are_dropped_but_counted() {
        let mut theirs = entry("db-5-1", 5, "queued");
        theirs.project = "OtherProj".into();
        let model = vm(
            vec![queued("db-2", 2, 0, 5), queued("db-5-1", 5, 0, 5)],
            vec![entry("db-2", 2, "queued"), theirs],
        );
        assert_eq!(rows(&model).len(), 1);
        assert_eq!(filtered_out(&model), 1);
    }

    /// 「有变化」= 还有活没干完。已完成且不欠单元的收起来，欠着单元的部分完成留下。
    #[test]
    fn changed_keeps_partial_rows_that_still_owe_units() {
        let mut ok = entry("db-1-9", 1, "succeeded");
        ok.finished_at = Some("2026-07-27T10:04:00+08:00".into());
        let mut partial = entry("db-2-9", 2, "partial");
        partial.finished_at = Some("2026-07-27T10:05:00+08:00".into());
        let mut model = vm(Vec::new(), vec![ok, partial]);
        model.pending.push(PendingModelUnit {
            dbnum: 2,
            root_refno: "24384/12".into(),
            noun: "EQUI".into(),
            attempts: 3,
            ..Default::default()
        });
        let all = rows(&model);
        let shown = visible(&all, Filter::Changed, "");
        assert_eq!(shown.len(), 1);
        assert_eq!(all[shown[0]].dbnum, 2);
        assert_eq!(all[shown[0]].state_text(false), "部分完成 · 欠 1 个单元");
    }

    /// 断线时明细行降级成「状态未知」，而落后条数只用来解释缺了多少，
    /// **不许拿它反推进度**。
    #[test]
    fn a_dropped_feed_degrades_rows_and_reports_the_gap() {
        let mut running = queued("db-7997-1", 7997, 1024, 1038);
        running.state = "running".into();
        let mut task = entry("db-7997-1", 7997, "running");
        task.events_seen = 31;
        let mut model = vm(vec![running], vec![task]);
        model.apply(
            "db-7997-1",
            serde_json::from_str(
                r#"{"kind":"model_unit_started","dbnum":7997,"root_refno":"24384/1","noun":"BRAN"}"#,
            )
            .unwrap(),
        );
        model.mark_unknown();
        assert_eq!(model.details["db-7997-1"].units[0].state, RowState::Unknown);
        assert_eq!(rows(&model)[0].behind_events, 30);
    }

    /// 认不出的 `state` 串归「状态未知」。**不许兜底成「排队中」**——那是一个有
    /// 契约来源的真实状态，拿它当兜底会把「没排上」和「不知道」说成同一件事。
    #[test]
    fn an_unknown_state_string_never_degrades_to_queued() {
        let mut odd = queued("db-7-1", 7, 0, 5);
        odd.state = "paused_forever".into();
        let model = vm(vec![odd], vec![entry("db-7-1", 7, "paused_forever")]);
        let out = rows(&model);
        assert_eq!(out[0].phase, Phase::Unknown);
        assert_eq!(out[0].state_text(false), "状态未知");
        // 认不出的行也不该占掉一个排队位置。
        assert_eq!(out[0].position, None);
    }

    /// 房间增量没开时顶栏那一格整个不画——画出来必然是个永远不动的 0。
    #[test]
    fn the_room_count_stays_hidden_while_the_feature_is_off() {
        let mut model = vm(
            Vec::new(),
            vec![TaskEntry {
                task_id: "room-1".into(),
                kind: KIND_ROOM_RECALC.into(),
                state: "running".into(),
                total_units: Some(30),
                ..Default::default()
            }],
        );
        model.health = Some(Health {
            room_incremental: false,
            ..Default::default()
        });
        assert_eq!(model.rooms_pending(), None);
        model.health = Some(Health {
            room_incremental: true,
            ..Default::default()
        });
        assert_eq!(model.rooms_pending(), Some(30));
    }

    fn room(state: &str, counts: RoomCounts, finished_at: Option<&str>) -> TaskEntry {
        TaskEntry {
            task_id: "room-1".into(),
            kind: KIND_ROOM_RECALC.into(),
            state: state.into(),
            detail: Some(counts),
            finished_at: finished_at.map(str::to_owned),
            ..Default::default()
        }
    }

    fn health(room_incremental: bool) -> Health {
        Health {
            room_incremental,
            ..Default::default()
        }
    }

    /// `/health` 缺 `room_incremental` 键按「开」算：老服务端不发这个键，而它在
    /// 服务端的默认值就是 true。这条护栏钉死一段历史：前任字段 `gen_spatial_tree`
    /// 2026-08-07 从 `/health` 退役后，客户端继续按 serde 默认 false 读它，泳道对着
    /// 正在跑的房间轮说了一个月「没开」——缺键的默认方向不能再错第二次。
    #[test]
    fn a_missing_room_incremental_key_means_the_feature_is_on() {
        let bare: Health = serde_json::from_str("{}").expect("空 /health 也解得出来");
        assert!(bare.room_incremental);
        let off: Health =
            serde_json::from_str(r#"{"room_incremental":false}"#).expect("显式 false 解得出来");
        assert!(!off.room_incremental);
    }

    /// 房间增量没开时泳道只说「没开」这一句。增量链一条房间目标都不排，
    /// 画一条永远是 0 的泳道比不画更糟。
    #[test]
    fn the_lane_says_only_that_the_feature_is_off() {
        let mut model = vm(
            Vec::new(),
            vec![room(
                "running",
                RoomCounts {
                    panels: 3,
                    elements: 27,
                    dead_letters: 2,
                },
                None,
            )],
        );
        model.health = Some(health(false));
        let off = lane(&model).expect("读到 health 就说得出开没开");
        assert_eq!(off.state, LaneState::Off);
        assert_eq!((off.panels, off.elements, off.dead_letters), (0, 0, 0));

        // 连 health 都没读到就一个字不提——说不出开没开的时候不许猜。
        model.health = None;
        assert!(lane(&model).is_none());

        // 开着、但一轮都没收过：那几个计数一个都不许摆，「0 块面板待重算」
        // 与「从来没收过一轮」是两回事。
        let mut fresh = vm(Vec::new(), Vec::new());
        fresh.health = Some(health(true));
        let never = lane(&fresh).unwrap();
        assert!(!never.seen);
        assert_eq!(never.state, LaneState::Converged);
    }

    /// 饥饿只在「有活却排不上」时成立：已经收敛干净的泳道等再久也不算饿着，
    /// 那条 `$danger-bg` 的横幅不该为它亮起来。
    #[test]
    fn only_a_lane_with_work_left_can_starve() {
        let long_ago = (Local::now() - chrono::Duration::minutes(47)).to_rfc3339();
        let mut model = vm(
            Vec::new(),
            vec![room(
                "succeeded",
                RoomCounts {
                    panels: 5,
                    elements: 63,
                    dead_letters: 2,
                },
                Some(&long_ago),
            )],
        );
        model.health = Some(health(true));
        let waiting = lane(&model).unwrap();
        assert_eq!(waiting.state, LaneState::Waiting);
        assert!(waiting.starving);

        model.tasks[0].detail = Some(RoomCounts::default());
        let converged = lane(&model).unwrap();
        assert_eq!(converged.state, LaneState::Converged);
        assert!(!converged.starving, "没活可干的泳道等再久也不是饿着");
    }

    /// 阻断与排除**不许合成一行**：一个是出事了、一个是本来就不跑，出路完全不同。
    /// 阻断排在前面——它才是「这个库的水位为什么一直不动」的答案。
    #[test]
    fn blocked_and_excluded_stay_two_different_things() {
        let mut model = vm(Vec::new(), Vec::new());
        model.dbnums = vec![
            DbnumStatus {
                dbnum: 7995,
                db_type: "CATA".into(),
                excluded: true,
                ..Default::default()
            },
            DbnumStatus {
                dbnum: 8003,
                db_type: "DESI".into(),
                blocked: true,
                anomaly: Some(FileAnomaly::Rollback {
                    file_latest_sesno: 812,
                    applied_sesno: 1005,
                    file_latest_sesno_time: None,
                    applied_sesno_time: None,
                }),
                ..Default::default()
            },
            // 正常入队的库不进这一格。
            DbnumStatus {
                dbnum: 7997,
                db_type: "DESI".into(),
                ..Default::default()
            },
        ];
        let rows = not_running(&model);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].dbnum, 8003, "阻断排在前面");
        assert!(rows[0].blocked && !rows[0].excluded);
        assert!(rows[1].excluded && !rows[1].blocked);
        assert_eq!(
            anomaly_brief(rows[0].anomaly.as_ref().unwrap()),
            "文件回退 812 < 已应用 1 005"
        );
    }

    /// 计时解不出来就整格不画，绝不从 0 起算。
    #[test]
    fn an_unparseable_timestamp_yields_no_stopwatch() {
        assert!(since("").is_none());
        assert!(hhmm("not-a-time").is_none());
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
    }

    /// 保存窗口只认时刻（ADR-0019）：两端缺任何一端就整格不画。
    ///
    /// **序号还在也照样不画**——那正是这条规则的要害：回落成 `sesno 1 024 → 1 038`
    /// 等于把「时刻拿不到」说成「这批从 1 024 到 1 038」，两句话不是一回事。
    #[test]
    fn a_row_without_both_save_times_shows_no_window() {
        let mut bare = entry("db-7997-9", 7997, "succeeded");
        bare.finished_at = Some("2026-07-27T10:04:00+08:00".into());
        bare.start_sesno = Some(1024);
        bare.end_sesno = Some(1038);

        let mut half = entry("db-7998-9", 7998, "succeeded");
        half.finished_at = Some("2026-07-27T10:04:30+08:00".into());
        half.start_sesno_time = Some("2026-08-01T09:12:00+08:00".into());

        let mut full = entry("db-8000-9", 8000, "succeeded");
        full.finished_at = Some("2026-07-27T10:05:00+08:00".into());
        full.start_sesno_time = Some("2026-08-01T09:12:00+08:00".into());
        full.end_sesno_time = Some("2026-08-07T14:33:00+08:00".into());

        let all = rows(&vm(Vec::new(), vec![bare, half, full]));
        assert_eq!(all[0].window, "", "只有序号没有时刻时不许回落成 sesno");
        assert_eq!(all[1].window, "", "半个窗口比空着更容易被误读");
        assert_eq!(all[2].window, "08-01 09:12 → 08-07 14:33");
    }

    /// 活动行的序号来自 `/queue`，时刻来自配对的任务行——配不上就留空。
    ///
    /// 被 `/tasks` 那 200 条窗口挤出去的排队行会走到这一档：它照旧显示、照旧计位，
    /// 只是那一格空着。
    #[test]
    fn an_active_row_takes_its_save_window_from_the_paired_task_row() {
        let mut timed = entry("db-7997-1", 7997, "running");
        timed.start_sesno_time = Some("2026-08-01T09:12:00+08:00".into());
        timed.end_sesno_time = Some("2026-08-07T14:33:00+08:00".into());

        let all = rows(&vm(
            vec![
                queued("db-7997-1", 7997, 1024, 1038),
                queued("db-8000-1", 8000, 1024, 1031),
            ],
            vec![timed],
        ));
        assert_eq!(all[0].window, "08-01 09:12 → 08-07 14:33");
        assert_eq!(
            all[1].window, "",
            "配不到任务行就空着，队列快照那两个序号不是退路"
        );
    }

    /// 并入逐条：同一天只在第一条带日期，跨天每条各带（ADR-0019 Q5）。
    #[test]
    fn a_merged_save_list_carries_the_date_where_it_is_needed() {
        assert_eq!(
            save_list(&[
                "2026-08-07T14:21:00+08:00",
                "2026-08-07T14:27:00+08:00",
                "2026-08-07T14:33:00+08:00",
            ])
            .unwrap(),
            "08-07 14:21 / 14:27 / 14:33"
        );
        assert_eq!(
            save_list(&["2026-08-06T23:58:00+08:00", "2026-08-07T00:04:00+08:00"]).unwrap(),
            "08-06 23:58 / 08-07 00:04",
            "跨天每条都得带自己的日期"
        );
    }

    /// 同一分钟内重复的那条补到秒——**整列一起补**，一列两种精度更难读。
    #[test]
    fn saves_within_the_same_minute_are_listed_to_the_second() {
        assert_eq!(
            save_list(&[
                "2026-08-07T14:21:05+08:00",
                "2026-08-07T14:21:47+08:00",
                "2026-08-07T14:33:00+08:00",
            ])
            .unwrap(),
            "08-07 14:21:05 / 14:21:47 / 14:33:00"
        );
    }

    /// 有一条读不到就整列不给，由调用点只报条数：列一半却顶着「并入 3 次」的标题，
    /// 会让人以为列出来的就是全部。
    #[test]
    fn one_unreadable_save_time_drops_the_whole_list() {
        assert!(save_list(&["2026-08-07T14:21:00+08:00", "not-a-time"]).is_none());
        assert!(save_list(&[]).is_none());

        // 契约层的守卫：老服务端不给这个字段，两个数组长度对不上就不许配对。
        let mut batch = crate::model_update::BatchResult {
            merged_sesnos: vec![1032, 1033],
            ..Default::default()
        };
        assert!(batch.merged_save_times().is_none(), "长度对不上不许配对");
        batch.merged_sesno_times = vec![Some("2026-08-07T14:21:00+08:00".into()), None];
        assert!(batch.merged_save_times().is_none(), "缺一条就整列不给");
        batch.merged_sesno_times = vec![
            Some("2026-08-07T14:21:00+08:00".into()),
            Some("2026-08-07T14:33:00+08:00".into()),
        ];
        assert_eq!(batch.merged_save_times().unwrap().len(), 2);
    }

    /// 时刻缺席时那一段整段丢掉，不留孤零零的前导分隔符。
    #[test]
    fn an_absent_segment_takes_its_separator_with_it() {
        assert_eq!(
            segments(&[
                "08-01 09:12 → 08-07 14:33",
                "已应用",
                "水位推进至 08-07 14:33"
            ]),
            "08-01 09:12 → 08-07 14:33 · 已应用 · 水位推进至 08-07 14:33"
        );
        assert_eq!(segments(&["", "已应用"]), "已应用");
        assert_eq!(
            segments(&["", "批次失败", "水位不变"]),
            "批次失败 · 水位不变"
        );
    }

    /// 总数句两种形态一字不差（QUEUE-FIELD-MAP §1.5）：三数在场时带「共」、用 `·` 接
    /// 预览值；分解缺席的降级句不带「共」、预览值进括号——正是 V1 之前的原句，段形态表
    /// 拿这一字之差当「降级 = 退回旧观感」的记号。
    #[test]
    fn the_total_sentence_has_two_exact_forms() {
        assert_eq!(change_total(85, Some(82), true), "共 85 项变化 · 预览时 82");
        assert_eq!(change_total(85, None, true), "共 85 项变化");
        assert_eq!(change_total(85, Some(82), false), "85 项变化（预览时 82）");
        assert_eq!(change_total(85, None, false), "85 项变化");
    }

    /// 「提前执行」的判据（09-08 计划 5.1 那张表）：排除与够不着**不画这一格**
    /// ——它们本来就不在本期执行范围里，画个灰按钮等于暗示「哪天能点」。
    #[test]
    fn early_run_is_hidden_for_excluded_and_unreachable_dbs() {
        let excluded = DbnumStatus {
            dbnum: 7999,
            excluded: true,
            ..Default::default()
        };
        let unreachable = DbnumStatus {
            dbnum: 1112,
            not_in_project: true,
            ..Default::default()
        };
        assert_eq!(early_run(&excluded, None), EarlyRun::Hidden);
        assert_eq!(early_run(&unreachable, None), EarlyRun::Hidden);
    }

    /// 阻断：按钮灰，悬停给阻断原因**原文**（含出路，与 S2-E 同一段文案）；
    /// 契约没给 anomaly 时也要有一句，不许空着。
    #[test]
    fn early_run_is_blocked_with_the_anomaly_text() {
        let db = DbnumStatus {
            dbnum: 6003,
            blocked: true,
            anomaly: Some(FileAnomaly::Rollback {
                file_latest_sesno: 44,
                applied_sesno: 46,
                file_latest_sesno_time: None,
                applied_sesno_time: None,
            }),
            initialized: true,
            ..Default::default()
        };
        match early_run(&db, None) {
            // 原因原文 = FileAnomaly 的整句：证据 + 后果 + 出路（与 S2-E 同一段文案）。
            EarlyRun::Blocked(reason) => assert!(
                reason.contains("已应用") && reason.contains("出路"),
                "{reason}"
            ),
            other => panic!("阻断库该是 Blocked，得到 {other:?}"),
        }
        let bare = DbnumStatus {
            dbnum: 6004,
            blocked: true,
            initialized: true,
            ..Default::default()
        };
        assert_eq!(
            early_run(&bare, None),
            EarlyRun::Blocked("阻断，原因未随契约给出".to_owned())
        );
    }

    /// 已在队列：灰 + 第几位。位置数的是队列里还排着几个库（RowVm.position 的口径）。
    #[test]
    fn early_run_yields_to_a_queued_task() {
        let db = lagging_db(7999, 88, 90);
        assert_eq!(
            early_run(&db, Some(ActiveTask::Queued(Some(2)))),
            EarlyRun::InQueue(Some(2))
        );
    }

    /// 正在执行：灰。「再排一次」是 U4 失败留痕那两个按钮的事，不归这一格。
    #[test]
    fn early_run_yields_to_a_running_task() {
        let db = lagging_db(8000, 379, 379);
        assert_eq!(early_run(&db, Some(ActiveTask::Running)), EarlyRun::Running);
    }

    /// 文件没有新保存：灰。**按不下去**，而不是按下去回一句「已是最新」（验收 §7.2）。
    #[test]
    fn early_run_is_grey_when_the_file_has_no_new_saves() {
        let db = lagging_db(7998, 300, 300);
        assert_eq!(early_run(&db, None), EarlyRun::UpToDate);
    }

    /// 其余：可点，粗版气泡的材料随判据备好——数据段准（两枚水位差 = N 次保存），
    /// 模型段只在服务端判了追赶根数时才有，房间段压根不在材料里（粗版不猜）。
    #[test]
    fn early_run_is_ready_with_the_coarse_bubble_material() {
        let mut db = lagging_db(7321, 412, 415);
        db.model_chasing_roots = Some(12);
        match early_run(&db, None) {
            EarlyRun::Ready(plan) => {
                assert_eq!(plan.saves, 3);
                assert_eq!(
                    plan.data_line(),
                    "数据 · 已应用 412 → 文件最新 415（3 次保存）"
                );
                assert_eq!(
                    plan.model_line().as_deref(),
                    Some("模型 · 落后约 12 根（服务端判）")
                );
            }
            other => panic!("落后库该可点，得到 {other:?}"),
        }
        // 服务端没判追赶根数（老服务端 / 追平后未再判）：模型段整行不画。
        let plain = lagging_db(7321, 412, 415);
        match early_run(&plain, None) {
            EarlyRun::Ready(plan) => assert_eq!(plan.model_line(), None),
            other => panic!("{other:?}"),
        }
    }

    /// 尚无数据水位（需初始化）的库也可点——这一下排的是首次导入。数据段不许说
    /// 「落后 N 次保存」：那个差在它身上是整库会话数（CONTEXT.md「需初始化」）。
    #[test]
    fn early_run_on_an_uninitialized_db_is_a_first_import() {
        let db = DbnumStatus {
            dbnum: 7355,
            db_type: "DESI".to_owned(),
            applied_sesno: 0,
            file_latest_sesno: 812,
            initialized: false,
            ..Default::default()
        };
        match early_run(&db, None) {
            EarlyRun::Ready(plan) => {
                assert!(plan.first_import);
                assert_eq!(
                    plan.data_line(),
                    "数据 · 尚无数据水位——首次导入，整库建立基线"
                );
                assert!(!plan.data_line().contains("次保存"));
            }
            other => panic!("需初始化的库该可点（首次导入），得到 {other:?}"),
        }
    }

    /// `early_run` 测试用的落后库底座。
    fn lagging_db(dbnum: u32, applied: i32, latest: i32) -> DbnumStatus {
        DbnumStatus {
            dbnum,
            db_type: "DESI".to_owned(),
            applied_sesno: applied,
            file_latest_sesno: latest,
            initialized: true,
            ..Default::default()
        }
    }

    /// 「重算模型（整库）」的判据（2026-09-10 重新计算计划 D3）：排除 / 够不着不画；阻断灰 + 原文。
    /// 与「提前执行」共这两格。
    #[test]
    fn model_rebuild_is_hidden_or_blocked_exactly_like_early_run() {
        let excluded = DbnumStatus {
            dbnum: 7999,
            excluded: true,
            ..Default::default()
        };
        let unreachable = DbnumStatus {
            dbnum: 1112,
            not_in_project: true,
            ..Default::default()
        };
        assert_eq!(model_rebuild(&excluded, None), ModelRebuild::Hidden);
        assert_eq!(model_rebuild(&unreachable, None), ModelRebuild::Hidden);
        let blocked = DbnumStatus {
            dbnum: 6004,
            blocked: true,
            initialized: true,
            ..Default::default()
        };
        assert_eq!(
            model_rebuild(&blocked, None),
            ModelRebuild::Blocked("阻断，原因未随契约给出".to_owned())
        );
    }

    /// 与「提前执行」**不同**的那一格：文件没有新保存**不灰**——重算正是为「数据没变、
    /// 模型要重算」而设（验收 §7.7 两枚按钮的互补关系）。
    #[test]
    fn model_rebuild_stays_ready_when_the_file_has_no_new_saves() {
        let db = lagging_db(7998, 300, 300);
        assert_eq!(early_run(&db, None), EarlyRun::UpToDate);
        match model_rebuild(&db, None) {
            ModelRebuild::Ready(plan) => {
                assert_eq!(plan.dbnum, 7998);
                assert_eq!(plan.applied, 300);
                assert_eq!(plan.chasing_roots, None);
                assert_eq!(plan.dead_roots, None);
            }
            other => panic!("追平的库也该可重算，得到 {other:?}"),
        }
    }

    /// 「清理模型（整库）」五档（E1）：排除不画、阻断灰原文、未初始化灰、同库有任务灰、其余可点。
    #[test]
    fn model_cleanup_has_five_states() {
        let excluded = DbnumStatus {
            dbnum: 1,
            excluded: true,
            ..Default::default()
        };
        assert_eq!(
            model_cleanup(&excluded, None, None, false),
            ModelCleanup::Hidden
        );
        let blocked = DbnumStatus {
            dbnum: 2,
            blocked: true,
            initialized: true,
            ..Default::default()
        };
        assert_eq!(
            model_cleanup(&blocked, None, None, false),
            ModelCleanup::Blocked("阻断，原因未随契约给出".to_owned())
        );
        let fresh = DbnumStatus {
            dbnum: 3,
            initialized: false,
            ..Default::default()
        };
        assert_eq!(
            model_cleanup(&fresh, None, None, false),
            ModelCleanup::NeedsInit
        );
        let ready = lagging_db(8000, 4, 4);
        assert_eq!(
            model_cleanup(&ready, Some("model-rebuild-8000-1"), None, false),
            ModelCleanup::Busy {
                task_id: "model-rebuild-8000-1".into()
            }
        );
        assert_eq!(
            model_cleanup(&ready, None, Some("data-8000-1"), false),
            ModelCleanup::Busy {
                task_id: "data-8000-1".into()
            }
        );
        assert_eq!(
            model_cleanup(&ready, None, None, true),
            ModelCleanup::LocalBusy
        );
        assert_eq!(
            model_cleanup(&ready, None, None, false),
            ModelCleanup::Ready(8000)
        );
    }

    /// 第三枚在「重算模型（整库）」右侧：列位从右往左是清理 44、间隙 4、重算 44。
    #[test]
    fn the_cleanup_button_sits_to_the_right_of_rebuild() {
        let source = include_str!("task_queue.rs");
        let body = source.split_once("mod tests {").expect("正文").0;
        let cols = body
            .split_once("fn cols(")
            .expect("cols")
            .1
            .split_once("fn row_id(")
            .expect("下一个函数")
            .0;
        let cleanup = cols.find("let cleanup = ").expect("cleanup 列");
        let rebuild = cols.find("let rebuild = ").expect("rebuild 列");
        assert!(
            cleanup < rebuild,
            "先从右缘留出清理，再往左留出重算：{cols}"
        );
        assert!(cols.contains("cleanup - d.px(4.0) - d.px(44.0)"));
        let button = body
            .split_once("fn model_cleanup_button(")
            .expect("按钮")
            .1
            .split_once("fn model_source_glyph(")
            .expect("下一个函数")
            .0;
        assert!(button.contains("ph::BROOM"), "{button}");
        assert!(button.contains("Cmd::CleanupDbnumModel {"));
        assert!(button.contains("c.cleanup"));
        assert!(button.contains("c.right"));
        let row = body
            .split_once("fn queue_row(")
            .expect("行")
            .1
            .split_once("fn early_run_button(")
            .expect("下一个函数")
            .0;
        let rebuild_at = row.find("model_rebuild_button(").expect("重算按钮");
        let cleanup_at = row.find("model_cleanup_button(").expect("清理按钮");
        assert!(rebuild_at < cleanup_at, "清理画在重算之后（更靠右）");
    }

    /// 尚无数据水位：灰。没有数据就没有模型可重算，重算不替初始化（D3；与「提前执行」
    /// 在这一格相反——那边是首次导入可点）。
    #[test]
    fn model_rebuild_waits_for_initialization() {
        let db = DbnumStatus {
            dbnum: 7355,
            db_type: "DESI".to_owned(),
            applied_sesno: 0,
            file_latest_sesno: 812,
            initialized: false,
            ..Default::default()
        };
        assert!(matches!(early_run(&db, None), EarlyRun::Ready(_)));
        assert_eq!(model_rebuild(&db, None), ModelRebuild::NeedsInit);
    }

    /// 同库在飞的整库重建才灰（回同一个 Task，不重复排）；排着 / 跑着的**数据**任务不灰——
    /// 两个 Task，服务端同库串行。判据只吃传进来的任务号，不看数据任务。
    #[test]
    fn model_rebuild_yields_only_to_an_active_rebuild_of_the_same_db() {
        let db = lagging_db(8000, 26, 26);
        assert_eq!(
            model_rebuild(&db, Some("model-rebuild-8000-1")),
            ModelRebuild::Rebuilding {
                task_id: "model-rebuild-8000-1".to_owned()
            }
        );
        assert!(matches!(model_rebuild(&db, None), ModelRebuild::Ready(_)));
    }

    /// `Vm::active_model_rebuild` 只认 `kind = model_rebuild`、同库、非终态的行。
    #[test]
    fn active_model_rebuild_ignores_other_kinds_dbs_and_terminal_rows() {
        let mut vm = Vm::default();
        let row = |task_id: &str, kind: &str, dbnum: u32, state: &str| TaskEntry {
            task_id: task_id.to_owned(),
            kind: kind.to_owned(),
            dbnum: Some(dbnum),
            state: state.to_owned(),
            ..Default::default()
        };
        vm.tasks = vec![
            row("db-1", KIND_DATA_BATCH, 8000, "running"),
            row(
                "model-rebuild-8000-old",
                KIND_MODEL_REBUILD,
                8000,
                "succeeded",
            ),
            row("model-rebuild-7997-1", KIND_MODEL_REBUILD, 7997, "running"),
        ];
        assert_eq!(
            vm.active_model_rebuild(8000),
            None,
            "数据任务与终态重建都不算"
        );
        assert_eq!(vm.active_model_rebuild(7997), Some("model-rebuild-7997-1"));
        vm.tasks.push(row(
            "model-rebuild-8000-2",
            KIND_MODEL_REBUILD,
            8000,
            "running",
        ));
        assert_eq!(vm.active_model_rebuild(8000), Some("model-rebuild-8000-2"));
    }

    /// 气泡正文：第一行永远有（数据水位不动、模型水位随收尾前移）；追赶 / 已放弃两行
    /// 只在服务端判了数才有；末行是 409 与不插队那句。不预估根数——那是回执 `expected_roots` 的事。
    #[test]
    fn model_rebuild_plan_lines_only_say_what_the_server_said() {
        let bare = ModelRebuildPlan {
            dbnum: 7997,
            applied: 415,
            chasing_roots: None,
            dead_roots: None,
        };
        let lines = bare.lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("数据水位 415 不动"));
        assert!(lines[1].contains("409"));
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("根还在赶") || l.contains("根已放弃"))
        );

        let full = ModelRebuildPlan {
            chasing_roots: Some(12),
            dead_roots: Some(2),
            ..bare
        };
        let lines = full.lines();
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[1].contains("12 根还在赶"));
        assert!(lines[2].contains("2 根已放弃"));
    }

    /// 跨天靠日期本身说清，同一天也照样带日期——两端各自完整，不做「省略同一天」
    /// 那种聪明省略：省了之后 `09:12 → 14:33` 读不出这是哪一天的事。
    #[test]
    fn a_save_window_always_carries_both_dates() {
        assert_eq!(
            save_window(
                Some("2026-08-07T09:26:00+08:00"),
                Some("2026-08-07T14:10:00+08:00")
            ),
            "08-07 09:26 → 08-07 14:10"
        );
        assert_eq!(save_window(None, Some("2026-08-07T14:10:00+08:00")), "");
        assert_eq!(save_window(Some("not-a-time"), Some("also-not")), "");
    }

    /// 明细的存活判据以 `/queue` 为准：一个还排着、却被挤到 `/tasks` 那 200 条
    /// 窗口之外的批次，它的逐单元明细不许被当成垃圾收掉——它还等着被画出来。
    #[test]
    fn details_of_a_queued_row_survive_outside_the_task_window() {
        let mut model = vm(vec![queued("db-2-1", 2, 0, 5)], Vec::new());
        model.apply(
            "db-2-1",
            serde_json::from_str(
                r#"{"kind":"model_unit_started","dbnum":2,"root_refno":"24384/1","noun":"BRAN"}"#,
            )
            .unwrap(),
        );
        model.adopt(Poll {
            queue: QueueSnapshot {
                paused: false,
                rows: vec![queued("db-2-1", 2, 0, 5)],
            },
            ..Default::default()
        });
        assert!(
            model.details.contains_key("db-2-1"),
            "还在排队的行不在任务窗口里，明细也得留着"
        );

        // 队列与任务窗口里都没有了，才轮到回收。
        model.adopt(Poll::default());
        assert!(model.details.is_empty());
    }

    /// 终态历史行缺 dbnum 是契约破损：拼不出行，但**丢弃不许无声**。
    /// 它与「别的项目」分开数——混进 `filtered_out` 会把破损讲成跨项目。
    #[test]
    fn a_history_row_without_dbnum_is_dropped_but_counted() {
        let mut broken = entry("db-x-1", 0, "succeeded");
        broken.dbnum = None;
        let model = vm(Vec::new(), vec![entry("db-2-9", 2, "succeeded"), broken]);
        assert_eq!(rows(&model).len(), 1);
        assert_eq!(malformed(&model), 1);
        assert_eq!(filtered_out(&model), 0, "缺号不是跨项目，不许混进那个计数");

        // 别的项目的缺号行只进 `filtered_out`，不两边都数。
        let mut theirs = entry("db-x-2", 0, "succeeded");
        theirs.dbnum = None;
        theirs.project = "OtherProj".into();
        let model = vm(Vec::new(), vec![theirs]);
        assert_eq!(malformed(&model), 0);
        assert_eq!(filtered_out(&model), 1);
    }

    #[test]
    fn pbs_reinit_health_formats_running_stages_and_warning_banner() {
        let running: PbsReinitHealth = serde_json::from_str(
            r#"{
                "status": "running",
                "stage": "element-node",
                "started_at": "2026-11-26T21:00:00+08:00",
                "stage_counts": [
                    {"stage": "major-code", "added": {"pbs": 0, "edges": 0, "major": 59}, "duration_ms": 120},
                    {"stage": "room-node", "added": {"pbs": 229, "edges": 229, "major": 0}, "duration_ms": 450}
                ]
            }"#,
        )
        .unwrap();
        let progress = running.running_progress_detail();
        assert!(
            progress.contains("当前阶段：构件挂接（第 6/6 段）"),
            "{progress}"
        );
        assert!(
            progress.contains("专业码 +59 · 房间节点 +229"),
            "{progress}"
        );

        let done: PbsReinitHealth = serde_json::from_str(
            r#"{
                "status": "done",
                "stage": "done",
                "started_at": "2026-11-26T21:00:00+08:00",
                "finished_at": "2026-11-26T21:03:52+08:00",
                "counts": {"pbs": 26168, "edges": 26167, "major": 59},
                "warnings": ["在册房间 1 间在库里读不到 FRMW 名字：24384_26248"]
            }"#,
        )
        .unwrap();
        let (headline, hover) = done.health_banner().expect("有 warning 时给出提示");
        assert_eq!(headline, "上次重建告警 1 条");
        assert!(hover.contains("共 26168 个节点"), "{hover}");
        assert!(hover.contains("24384_26248"), "{hover}");
    }

    // ------------------------------------------------ 排版取证：面板窄、矮的时候字不许叠在一起（GitHub #29）

    /// 一帧里画出来的每一段字，与它实际露在外面的那一块。
    fn collect_text_rects(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                // 右对齐、居中的字，`pos` 是锚点不是左上角：以排好的那一块为准。
                let rect = text
                    .galley
                    .rect
                    .translate(text.pos.to_vec2())
                    .intersect(clip);
                if rect.is_positive() && !text.galley.text().trim().is_empty() {
                    out.push((text.galley.text().to_owned(), rect));
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text_rects(shape, clip, out);
                }
            }
            _ => {}
        }
    }

    /// 排版测试里面板摆在屏幕上的位置。不贴着屏幕左上角，画出面板的字才看得见。
    fn panel_rect(size: egui::Vec2) -> Rect {
        Rect::from_min_size(pos2(200.0, 100.0), size)
    }

    /// 把队列面板按给定的大小真画出来（连画三帧等字体加载），收下每一段字和它占的位置。
    fn painted_rects(model: &Vm, size: egui::Vec2) -> Vec<(String, Rect)> {
        let mut state = State::default();
        let ctx = egui::Context::default();
        let mut texts = Vec::new();
        for _ in 0..3 {
            texts = painted_frame(&ctx, &mut state, model, size);
        }
        texts
    }

    /// 在同一个界面上下文里画一帧：egui 上一帧记下的东西（贴底那一格的高度）都还在。
    fn painted_frame(
        ctx: &egui::Context,
        state: &mut State,
        model: &Vm,
        size: egui::Vec2,
    ) -> Vec<(String, Rect)> {
        let t = crate::style::theme_tokens::current();
        let panel = panel_rect(size);
        let mut cmds = Vec::new();
        painted_in(ctx, "task-queue-layout-test", panel, |ui| {
            show(ui, &t, Density::Standard, model, state, false, &mut cmds);
        })
    }

    /// 在 `panel` 这一块里画一帧，收下这一帧画出来的每一段字和它占的位置。
    fn painted_in(
        ctx: &egui::Context,
        area: &'static str,
        panel: Rect,
        add_contents: impl FnOnce(&mut Ui),
    ) -> Vec<(String, Rect)> {
        ctx.begin_pass(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 1000.0))),
            ..Default::default()
        });
        egui::Area::new(egui::Id::unique(area))
            .fixed_pos(panel.min)
            .show(ctx, |ui| {
                ui.set_min_size(panel.size());
                ui.set_max_size(panel.size());
                add_contents(ui);
            });
        let mut output = ctx.end_pass();
        // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_text_rects(&clipped.shape, clipped.clip_rect, &mut texts);
        }
        texts
    }

    /// 只把贴底那两格画出来（连画三帧）：上面什么都没有，这一块的高度就是 [`footer_shape`] 的 `avail`。
    /// 回画出来的每一段字，与这两格实际占的高度（它画到的最上沿离这一块的底多远）。
    fn painted_footer(model: &Vm, avail: f32, list_min: f32) -> (Vec<(String, Rect)>, f32) {
        let ctx = egui::Context::default();
        let t = crate::style::theme_tokens::current();
        let panel = panel_rect(vec2(550.0, avail));
        let mut texts = Vec::new();
        let mut height = 0.0;
        for _ in 0..3 {
            texts = painted_in(&ctx, "task-queue-footer-test", panel, |ui| {
                let top =
                    footer(ui, &t, Density::Standard, model, list_min).expect("贴底那两格该画出来");
                height = panel.bottom() - top;
            });
        }
        (texts, height)
    }

    /// 哪两段字叠在一起了、哪一段画到面板外面去了。一条都没有才算看得清。
    fn illegible(texts: &[(String, Rect)], panel: Rect) -> Vec<String> {
        let mut found = Vec::new();
        for (i, (a, at)) in texts.iter().enumerate() {
            // 字形的包围盒比看得见的笔画大一圈，贴边的图标会多出一两个像素，不算。
            if !panel.expand(4.0).contains_rect(*at) {
                found.push(format!("「{a}」画到面板外面去了：{at:?}，面板 {panel:?}"));
            }
            for (b, bt) in &texts[i + 1..] {
                let shared = at.intersect(*bt);
                if shared.width() > 0.5 && shared.height() > 0.5 {
                    found.push(format!("「{a}」与「{b}」叠在一起：{at:?} / {bt:?}"));
                }
            }
        }
        found
    }

    /// 计数项多的那种队列：有排队的、房间待收敛、已放弃。
    fn crowded() -> Vm {
        let mut room = entry("room-1", 0, "queued");
        room.kind = KIND_ROOM_RECALC.into();
        room.total_units = Some(128);
        let mut model = vm(
            vec![queued("db-7001-1", 7001, 1, 2)],
            vec![entry("db-7001-1", 7001, "queued"), room],
        );
        model.health = Some(Health {
            room_incremental: true,
            ..Default::default()
        });
        model.pending = vec![PendingModelUnit {
            dead: true,
            ..Default::default()
        }];
        model
    }

    /// 同一种队列，另有三个进「本期不执行」的库：阻断、够不着、排除各一个（阻断的排在最前）。
    fn crowded_with_not_running() -> Vm {
        let mut model = crowded();
        model.feed = Feed::Live;
        model.dbnums = vec![
            DbnumStatus {
                dbnum: 6003,
                blocked: true,
                ..Default::default()
            },
            DbnumStatus {
                dbnum: 7009,
                not_in_project: true,
                ..Default::default()
            },
            DbnumStatus {
                dbnum: 7011,
                excluded: true,
                ..Default::default()
            },
        ];
        model
    }

    #[test]
    fn compact_dock_shows_three_complete_rows_at_both_workstation_sizes() {
        let mut model = vm(
            (1..=4)
                .map(|i| queued(&format!("job-{i}"), 7000 + i, 1, 2))
                .collect(),
            Vec::new(),
        );
        model.health = Some(Health {
            room_incremental: true,
            ..Default::default()
        });
        model.dbnums = (1..=4)
            .map(|i| DbnumStatus {
                dbnum: 7000 + i,
                ..Default::default()
            })
            .collect();
        for width in [1024., 1366.] {
            let ctx = egui::Context::default();
            let mut state = State::new(Filter::All);
            state.set_dock(false, false);
            let size = vec2(width, 155.);
            let mut texts = Vec::new();
            for _ in 0..3 {
                texts = painted_frame(&ctx, &mut state, &model, size);
            }
            let visible = texts
                .iter()
                .filter(|(text, r)| text.starts_with("db700") && panel_rect(size).contains_rect(*r))
                .count();
            assert!(visible >= 3, "{width} {visible} {texts:?}");
        }
    }

    #[test]
    fn web_queue_keeps_both_timestamps_clear_of_icons_and_elapsed_time() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::fonts::web_definitions(None));
        let t = crate::style::theme_tokens::current();
        let model = crowded();
        let mut row = rows(&model).remove(0);
        row.model_source = Some(ModelSource::Database);
        row.verdict = Some(Verdict::Lagging);
        row.verdict_label = Some("落后".into());
        row.window = "08-01 09:12 → 08-07 14:33".into();
        row.timer = Timer::Running(Some(Duration::from_secs(366_123)));
        row.phase = Phase::Generating;
        row.units_done = Some(127);
        row.total_units = Some(512);
        for d in Density::ALL {
            for width in [380.0, 480.0, 550.0, 640.0, 820.0, 1024.0] {
                for actions in [true, false] {
                    let panel = panel_rect(vec2(width, 160.0));
                    let mut texts = Vec::new();
                    for _ in 0..2 {
                        texts = painted_in(&ctx, "queue-web-fonts", panel, |ui| {
                            header(ui, &t, d, actions);
                            queue_row(
                                ui,
                                &t,
                                d,
                                &row,
                                false,
                                false,
                                actions,
                                &EarlyRun::Running,
                                &ModelRebuild::NeedsInit,
                                &ModelCleanup::NeedsInit,
                                &model,
                                &mut Vec::new(),
                            );
                        });
                    }
                    for label in [
                        row.window.as_str(),
                        "已用 101:42:03",
                        "DESI",
                        &row.state_text(false),
                    ] {
                        assert!(
                            texts.iter().any(|(text, _)| text == label),
                            "{label}: {texts:?}"
                        );
                    }
                    let found = illegible(&texts, panel);
                    assert!(found.is_empty(), "{d:?} {width} {actions}: {found:#?}");
                }
            }
        }
    }

    /// 面板窄的时候不许叠字，也不许画到面板外面：通道正常、断开、不订阅三种，计数少的与多的各来一遍。
    #[test]
    fn a_narrow_panel_never_paints_text_on_top_of_text() {
        let size = vec2(550.0, 480.0);
        let feeds = [
            Feed::Live,
            Feed::Down("握手等了 15 秒还没有回音，仍在等".into()),
            Feed::NotSubscribed("浏览器端进度走轮询，不建实时连接".into()),
        ];
        for feed in feeds {
            let mut paused = crowded();
            paused.queue.paused = true;
            for mut model in [vm(Vec::new(), Vec::new()), crowded(), paused] {
                if model.health.is_none() {
                    model.health = Some(Health::default());
                }
                model.feed = feed.clone();
                let texts = painted_rects(&model, size);
                let says = |needle: &str| texts.iter().any(|(text, _)| text.contains(needle));
                assert!(says("运行 "), "顶栏没画出来：{texts:?}");
                // 队列里有行，行就得真的画出来：列表区要是缩没了，下面「字不相交」会白白通过。
                assert_eq!(
                    says("db7001"),
                    !model.queue.rows.is_empty(),
                    "行没画对：{texts:?}"
                );
                // 这条测试量的是字占的地方：字体要是没给汉字留宽度，它什么都量不出来。
                let lane = texts
                    .iter()
                    .find(|(text, _)| text == "房间归属重算")
                    .expect("房间那一格该画出来");
                assert!(lane.1.width() > 30.0, "汉字没有宽度：{lane:?}");
                assert_eq!(
                    says("实时通道断开"),
                    matches!(feed, Feed::Down(_)),
                    "{feed:?}"
                );
                assert_eq!(says("重连明细"), matches!(feed, Feed::Down(_)), "{feed:?}");
                assert_eq!(
                    says("不订阅逐单元明细"),
                    matches!(feed, Feed::NotSubscribed(_)),
                    "{feed:?}"
                );
                let found = illegible(&texts, panel_rect(size));
                assert!(
                    found.is_empty(),
                    "{feed:?}，任务 {} 条：{found:#?}",
                    model.tasks.len()
                );
            }
        }
    }

    /// 面板矮的时候，表头、列表里的行、「队列是空的」那一句都不许画到贴底的房间那一格上；放得下的时候那一句得在。
    #[test]
    fn a_short_panel_paints_nothing_on_top_of_the_room_lane() {
        fn empty() -> Vm {
            let mut model = vm(Vec::new(), Vec::new());
            model.health = Some(Health {
                project: "ProjAMS".into(),
                mdb: Some("/ALL".into()),
                namespace: Some("plant".into()),
                room_incremental: true,
                ..Default::default()
            });
            model
        }
        /// 贴底那一格最上面的一句从哪儿起。
        fn lane_top(texts: &[(String, Rect)]) -> Option<f32> {
            texts
                .iter()
                .find(|(text, _)| text == "房间归属重算")
                .map(|(_, at)| at.top())
        }
        let feeds = [
            Feed::Live,
            Feed::Down("握手等了 15 秒还没有回音，仍在等".into()),
        ];
        for feed in feeds {
            for make in [empty as fn() -> Vm, crowded] {
                let painted = |height: f32| {
                    let mut model = make();
                    model.feed = feed.clone();
                    painted_rects(&model, vec2(550.0, height))
                };
                // 面板够高的时候，房间那一句所在的一行和它下面的字，都是贴底那一格自己的。
                let tall = painted(480.0);
                let lane = lane_top(&tall).expect("房间那一格该画出来");
                // 有行的队列，面板够高的时候行得在，理由同上一条测试。
                assert_eq!(
                    tall.iter().any(|(text, _)| text == "db7001"),
                    !make().queue.rows.is_empty(),
                    "行没画对：{tall:?}"
                );
                let pinned: Vec<&str> = tall
                    .iter()
                    .filter(|(_, at)| at.bottom() > lane)
                    .map(|(text, _)| text.as_str())
                    .collect();
                // 面板矮到固定的几条都放不全的时候，多出来的那截由外层裁掉：纵向出不出界不在这里管，只看左右。
                let bounds = panel_rect(vec2(550.0, 480.0));
                // 从「固定的几条都放不全」到「绰绰有余」，一档 10 像素：那一格被挤掉多少的情形都过一遍。
                for height in (12..=26).map(|step| step as f32 * 10.0) {
                    let texts = painted(height);
                    let found = illegible(&texts, bounds);
                    assert!(found.is_empty(), "{feed:?}，高 {height}：{found:#?}");
                    let Some(lane) = lane_top(&texts) else {
                        // 固定的几条把面板占满的时候，那一格一点都露不出来，没有可压的。
                        assert!(height < 260.0, "高 {height}：房间那一格没画：{texts:?}");
                        continue;
                    };
                    for (text, at) in &texts {
                        assert!(
                            pinned.contains(&text.as_str()) || at.bottom() <= lane + 0.5,
                            "{feed:?}，高 {height}：「{text}」画到房间那一格上了：{at:?}，那一格的字从 {lane} 起"
                        );
                    }
                }
            }
        }
        let mut model = empty();
        model.feed = Feed::Live;
        let texts = painted_rects(&model, vec2(550.0, 480.0));
        assert!(
            texts.iter().any(|(text, _)| text.starts_with("队列是空的")),
            "{texts:?}"
        );
    }

    /// 面板很窄的时候，两条横幅里的那句话让着右边的按钮：不画到按钮上，也不把按钮挤出面板。
    #[test]
    fn a_banner_sentence_gives_way_to_the_button_beside_it() {
        let size = vec2(260.0, 480.0);
        let mut down = vm(Vec::new(), Vec::new());
        down.health = Some(Health::default());
        down.feed = Feed::Down("握手等了 15 秒还没有回音，仍在等".into());
        let mut paused = vm(Vec::new(), Vec::new());
        paused.health = Some(Health::default());
        paused.queue.paused = true;
        for (model, sentence, button) in [
            (down, "实时通道断开", "重连明细"),
            (paused, "队列已暂停", "恢复队列"),
        ] {
            let texts = painted_rects(&model, size);
            let find = |needle: &str| {
                texts
                    .iter()
                    .find(|(text, _)| text.starts_with(needle))
                    .unwrap_or_else(|| panic!("「{needle}」没画：{texts:?}"))
                    .1
            };
            let (sentence_at, button_at) = (find(sentence), find(button));
            assert!(
                panel_rect(size).expand(4.0).contains_rect(button_at),
                "「{button}」被挤出面板了：{button_at:?}"
            );
            // 按钮的图标也是一段字：那句话和别的任何一段字都不许相交。
            for (other, at) in &texts {
                let shared = sentence_at.intersect(*at);
                assert!(
                    other.starts_with(sentence) || shared.width() <= 0.5 || shared.height() <= 0.5,
                    "「{sentence}」那一句画到「{other}」上了：{sentence_at:?} / {at:?}"
                );
            }
        }
    }

    /// 贴底那两格让不让地方、按什么顺序让（GitHub #30）。高度都是这两格上面几条画完之后面板还剩的。
    #[test]
    fn the_footer_gives_way_to_the_list_in_a_fixed_order() {
        let d = Density::Standard;
        let shape = |lane_body, excluded_list| FooterShape {
            lane_body,
            excluded_list,
        };
        // 队列里没有行：再矮也照原样。
        assert_eq!(footer_shape(d, 100.0, 0.0, true, 3), shape(true, 64.0));
        // 两格合起来 162，再给列表留 60：222 放得下，照原样。
        assert_eq!(footer_shape(d, 222.0, 60.0, true, 3), shape(true, 64.0));
        // 差一点：先缩「本期不执行」的列表，最少留一行。
        assert_eq!(footer_shape(d, 221.0, 60.0, true, 3), shape(true, 63.0));
        assert_eq!(footer_shape(d, 182.0, 60.0, true, 3), shape(true, 24.0));
        // 列表缩到一行还不够：房间那一格收成标题行，省下的地方先还给列表。
        assert_eq!(footer_shape(d, 181.0, 60.0, true, 3), shape(false, 64.0));
        assert_eq!(footer_shape(d, 170.0, 60.0, true, 3), shape(false, 60.0));
        // 桌面版默认大小的面板里就是这一档。
        assert_eq!(footer_shape(d, 163.0, 60.0, true, 3), shape(false, 53.0));
        assert_eq!(footer_shape(d, 134.0, 60.0, true, 3), shape(false, 24.0));
        // 一行也留不下：列表框收起来，只剩两行标题。
        assert_eq!(footer_shape(d, 133.0, 60.0, true, 3), shape(false, 0.0));
        // 没有不执行的库：只有房间那一格，放不下就收成标题行。
        assert_eq!(footer_shape(d, 134.0, 60.0, true, 0), shape(true, 0.0));
        assert_eq!(footer_shape(d, 133.0, 60.0, true, 0), shape(false, 0.0));
        // 还没读到健康状态、没有房间那一格：只缩列表。
        assert_eq!(footer_shape(d, 148.0, 60.0, false, 3), shape(false, 64.0));
        assert_eq!(footer_shape(d, 120.0, 60.0, false, 3), shape(false, 36.0));
    }

    /// 队列里有行、贴底那两格又高的时候：行要看得到，两格的标题行要在，字不叠（GitHub #30）。
    #[test]
    fn rows_stay_visible_when_the_footer_is_tall() {
        let model = crowded_with_not_running();
        // 纵向出不出界不在这里管（外层会裁），只看左右，理由同矮面板那一条。
        let bounds = panel_rect(vec2(550.0, 480.0));
        for height in (23..=48).map(|step| step as f32 * 10.0) {
            let texts = painted_rects(&model, vec2(550.0, height));
            let says = |needle: &str| texts.iter().any(|(text, _)| text == needle);
            assert!(says("db7001"), "高 {height}：行没画出来：{texts:?}");
            // 表头和一行都放得下的时候表头得在：固定的几条 138，贴底最少 50，再加表头与一行 60。
            if height >= 250.0 {
                assert!(says("设计库"), "高 {height}：表头没画出来：{texts:?}");
            }
            assert!(
                says("房间归属重算") && says("本期不执行"),
                "高 {height}：贴底那两格的标题行不全：{texts:?}"
            );
            let found = illegible(&texts, bounds);
            assert!(found.is_empty(), "高 {height}：{found:#?}");
        }
    }

    /// 贴底那两格算出来是什么样，画出来就得是什么样，占的高度也对得上（GitHub #30）。
    ///
    /// 「本期不执行」的列表框曾经一行都画不出来：只给了滚动区上限，它按「此刻还剩多高」取，而这一格的高度是
    /// egui 照上一帧记的——上一帧没有这个框，这一帧就一点不剩。算得对、画不出，只量算法的测试看不见。
    #[test]
    fn the_footer_is_painted_the_way_it_was_shaped() {
        let model = crowded_with_not_running();
        let says = |texts: &[(String, Rect)], needle: &str| {
            texts.iter().any(|(text, _)| text.starts_with(needle))
        };
        // 每一档：这两格上面还剩多高、给列表留多高；房间那一格带不带说明、看得到哪几个库、看不到哪几个库、两格一共占多高。
        type Case = (
            f32,
            f32,
            bool,
            &'static [&'static str],
            &'static [&'static str],
            f32,
        );
        let cases: [Case; 6] = [
            // 队列里没有行：照原样。列表框 64，两行多一点，第三个库露出上半。
            (
                300.0,
                0.0,
                true,
                &["db6003", "db7009", "db7011"],
                &[],
                162.0,
            ),
            // 有行、放得下：照原样。
            (
                222.0,
                60.0,
                true,
                &["db6003", "db7009", "db7011"],
                &[],
                162.0,
            ),
            // 列表框缩到一行：只剩排在最前的阻断库。
            (182.0, 60.0, true, &["db6003"], &["db7009", "db7011"], 122.0),
            // 房间那一格收成标题行，列表框正好两行。
            (158.0, 60.0, false, &["db6003", "db7009"], &["db7011"], 98.0),
            // 桌面版默认大小的面板里就是这一档：列表框 53，两行多一点。
            (163.0, 60.0, false, &["db6003", "db7009"], &[], 103.0),
            // 一行也留不下：只剩两行标题。
            (
                133.0,
                60.0,
                false,
                &[],
                &["db6003", "db7009", "db7011"],
                50.0,
            ),
        ];
        for (avail, list_min, lane_body, shown, hidden, height) in cases {
            let (texts, painted) = painted_footer(&model, avail, list_min);
            assert!(
                says(&texts, "房间归属重算") && says(&texts, "本期不执行"),
                "还剩 {avail}：两格的标题行不全：{texts:?}"
            );
            assert_eq!(
                says(&texts, LANE_BUSY),
                lane_body,
                "还剩 {avail}：房间那一格的说明：{texts:?}"
            );
            for db in shown {
                assert!(says(&texts, db), "还剩 {avail}：{db} 没画出来：{texts:?}");
            }
            for db in hidden {
                assert!(
                    !says(&texts, db),
                    "还剩 {avail}：{db} 不该看得到：{texts:?}"
                );
            }
            assert!(
                (painted - height).abs() < 0.5,
                "还剩 {avail}：两格占了 {painted}，该是 {height}"
            );
        }
    }

    /// 列表里刚有行、刚空了的时候，贴底那两格跟着换样子，换完仍旧贴着面板的底：不在原地留一截空，也不压着列表
    /// （GitHub #30）。同一个界面上下文里来回换：高度是 egui 照上一帧记的，每次都从头画的测试量不到这一步。
    #[test]
    fn the_footer_follows_the_list_filling_up_and_emptying() {
        // 固定的几条 100 上下，再留 196：没有行时两格照原样（162）放得下；有行时列表框缩到一行多，第三个库看不到。
        // （照 egui 0.35 写的时候那几条是 138、面板高 334。测试里没有中文字体，字宽是缺省字体给的；0.37 下顶栏三枚按钮
        // 带着字也排得进计数那一行，不另起一行，少 38。面板高跟着减，留给贴底两格与列表的仍是 196。）
        let size = vec2(550.0, 296.0);
        let panel = panel_rect(size);
        let busy = crowded_with_not_running();
        let mut idle = busy.clone();
        idle.queue.rows.clear();
        idle.tasks.retain(|task| task.kind == KIND_ROOM_RECALC);
        let ctx = egui::Context::default();
        let mut state = State::default();
        for (round, model) in [&idle, &busy, &idle, &busy].into_iter().enumerate() {
            let mut texts = Vec::new();
            for _ in 0..3 {
                texts = painted_frame(&ctx, &mut state, model, size);
            }
            let says = |needle: &str| texts.iter().any(|(text, _)| text.starts_with(needle));
            let has_rows = !model.queue.rows.is_empty();
            assert_eq!(says("db7001"), has_rows, "第 {round} 轮：行：{texts:?}");
            // 有行的时候表头与一行都得放得下。
            assert!(
                !has_rows || says("设计库"),
                "第 {round} 轮：表头没画出来：{texts:?}"
            );
            assert!(
                says("房间归属重算") && says("本期不执行") && says("db6003"),
                "第 {round} 轮：贴底那两格不全：{texts:?}"
            );
            assert_eq!(
                says("db7011"),
                !has_rows,
                "第 {round} 轮：列表框没跟着变：{texts:?}"
            );
            // 贴着底：最靠下的一段字离面板的底不到一行。两格变矮了还摆在旧位置上的话，底下会空出一截。
            let lowest = texts
                .iter()
                .map(|(_, at)| at.bottom())
                .fold(f32::MIN, f32::max);
            assert!(
                panel.bottom() - lowest < Density::Standard.px(EXCLUDED_ROW),
                "第 {round} 轮：贴底那两格没贴着底，最靠下的字到 {lowest}，面板的底在 {}",
                panel.bottom()
            );
            let found = illegible(&texts, panel);
            assert!(found.is_empty(), "第 {round} 轮：{found:#?}");
        }
    }

    /// 贴底那两格的高度稳下来之后就不再催重画。它每帧拿 egui 上一帧给这一格记下的高度与这一帧的比，不一样才催一帧；
    /// 读高度用的 id 要是与面板自己存状态用的对不上，就永远读不到，每一帧都当成高度变了，界面闲着也一直重画
    /// （egui 0.37 起面板的 id 由所在 `Ui` 的作用域 id 与面板的名字合成）。画出来的东西两种情况下一样，只有这里量得到。
    #[test]
    fn a_settled_footer_stops_asking_for_repaints() {
        let model = crowded_with_not_running();
        let ctx = egui::Context::default();
        let t = crate::style::theme_tokens::current();
        let panel = panel_rect(vec2(550.0, 480.0));
        let mut delays = Vec::new();
        // 60 帧约一秒（没给时刻时 egui 每帧按 1/60 秒走）：浮层淡入、滚动条浮现这些十分之一秒上下的动画早走完了。
        for _ in 0..60 {
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 1000.0))),
                ..Default::default()
            });
            egui::Area::new(egui::Id::unique("task-queue-footer-repaint-test"))
                .fixed_pos(panel.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(panel.size());
                    ui.set_max_size(panel.size());
                    footer(ui, &t, Density::Standard, &model, 0.0).expect("贴底那两格该画出来");
                });
            let mut output = ctx.end_pass();
            // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
            output.textures_delta.clear();
            delays.push(output.viewport_output[&egui::ViewportId::ROOT].repaint_delay);
        }
        // 头几帧在量高度、在归位，动画也在走，催是应该的；之后高度没变，一帧都不该再催。
        assert!(
            delays[30..].iter().all(|delay| !delay.is_zero()),
            "高度没变还在催重画，各帧要求的重画间隔：{delays:?}"
        );
    }

    /// 顶栏三枚按钮各发各的命令：收成一张表再画之后，名字和命令不许串。
    #[test]
    fn each_bar_button_sends_its_own_command() {
        let sends = |model: &Vm| -> Vec<(&'static str, Cmd)> {
            bar_buttons(model)
                .into_iter()
                .map(|button| (button.label, button.cmd))
                .collect()
        };
        let mut model = vm(Vec::new(), Vec::new());
        assert_eq!(
            sends(&model),
            vec![
                ("暂停队列", Cmd::SetQueuePaused(true)),
                ("立刻扫一遍", Cmd::ScanNow),
                ("重新生成房间", Cmd::RebuildRooms),
            ]
        );
        model.queue.paused = true;
        assert_eq!(sends(&model)[0], ("恢复队列", Cmd::SetQueuePaused(false)));
    }

    /// 顶栏的按钮：放得下就带文字，放不下先只留图标，再放不下另起一行。
    #[test]
    fn bar_buttons_shed_their_labels_before_they_move_to_a_second_row() {
        let (labeled, icons) = (340.0, 140.0);
        for (room, expected) in [
            (400.0, ButtonsPlacement::SameRow { labels: true }),
            (340.0, ButtonsPlacement::SameRow { labels: true }),
            (339.0, ButtonsPlacement::SameRow { labels: false }),
            (140.0, ButtonsPlacement::SameRow { labels: false }),
            (139.0, ButtonsPlacement::NextRow),
        ] {
            assert_eq!(
                buttons_placement(room, labeled, icons),
                expected,
                "剩 {room}"
            );
        }
    }
}
