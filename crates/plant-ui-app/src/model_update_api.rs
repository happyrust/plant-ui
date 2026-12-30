use anyhow::Context;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{PoisonError, RwLock};
use std::time::Duration;

#[path = "model_record_union.rs"]
mod model_record_union;
/// 服务供数取记录的形状（拆顶层 SITE、有界并发、批量形；计划 T1 / T2）。传输抽成可注入的
/// [`records_fetch::RecordsTransport`]，逻辑层单测用假应答跑。
#[path = "model_records_fetch.rs"]
mod records_fetch;
#[path = "scene_stream.rs"]
mod scene_stream;

pub(crate) use records_fetch::{FetchOptions, MAX_MODEL_RECORDS_ROOTS, ModelRecordsRequest};

use plant_ui::RefU64;
use plant_ui::model_update::{Enqueued, Failure, Preview};
use plant_ui::task_queue::{
    DbnumReport, Health, ModelSource, PendingUnits, Poll, QueueSnapshot, ResidentProgress,
    TaskChanges, TaskList,
};
use plant_ui::vm::TreeGroupLink;
use plant_ui_data::{Attr, AttrKind};

/// 服务端的统一错误包封 `{ code, message, detail }`（`web_service/mod.rs` 的 `ApiError`）。
///
/// 原样带上 `code` 交出去：界面按 `code` 分型给出路（S2-D），**不解析 message 字符串**。
/// 连不上与超时在客户端这一侧也归进 `timeout`——对用的人来说是同一件事，出路也一样。
#[derive(Debug)]
pub struct ApiError(pub Failure);

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}：{}", self.0.code, self.0.message)
    }
}

impl std::error::Error for ApiError {}

/// 「这台服务端没有这条路由」：404 / 405 且包体不是错误包封（路由层回的，处理器根本没跑）。
///
/// 带包封的 404 `not_found` 是处理器说「没有这个对象」，不是没有路由。两者按结构分，不按 message
/// 里的子串分——refno 里碰巧带 `405` 的错误不该被认成「服务端不支持」。
/// [`error_packet`] 在 message 里仍写 `HTTP {status}: …`，[`endpoint_missing`] 的结果不变。
pub const ROUTE_MISSING: &str = "route_missing";

/// 从 `anyhow` 链上把结构化失败取回来；取不到就归到 internal，
/// 界面那一类会把原始 message 收进「详情」默认折起。
pub fn failure_of(error: &anyhow::Error) -> Failure {
    error
        .chain()
        .find_map(|e| e.downcast_ref::<ApiError>())
        .map(|e| e.0.clone())
        .unwrap_or_else(|| Failure::new("internal", crate::logs::error_chain(error)))
}

/// 解析模型服务地址。优先级：S6 设置项 > 环境变量 > 出厂默认，
/// 这里负责后两级，设置项由 `settings::State::adopt` 之后的保存覆盖。
pub fn base_url() -> String {
    BASE_URL
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .or_else(|| std::env::var("PLANT_MODEL_API_URL").ok())
        .unwrap_or_else(|| plant_ui::settings::DEFAULT_MODEL_API_URL.into())
        .trim_end_matches('/')
        .to_owned()
}

static BASE_URL: RwLock<Option<String>> = RwLock::new(None);

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn set_base_url(base: String) -> anyhow::Result<()> {
    let mut slot = BASE_URL.write().unwrap_or_else(PoisonError::into_inner);
    if slot.is_some() {
        anyhow::bail!("模型服务地址已初始化，不能重复覆盖");
    }
    *slot = Some(base.trim_end_matches('/').to_owned());
    Ok(())
}

/// 设置窗修改了模型服务地址后同步更新全局读取地址，使数据线程上的直打路由（PBS / 房间树 / MBD / 服务读面）立即切过去。
pub fn update_base_url(base: String) {
    *BASE_URL.write().unwrap_or_else(PoisonError::into_inner) =
        Some(base.trim_end_matches('/').to_owned());
}

/// 预览。`mdb` 决定本期执行范围——服务端照它解出「当前 MDB 声明的 DESI 库号」
/// 作为扫描白名单。**由客户端给**：范围既然由 MDB 定，界面显示的范围与服务端
/// 真跑的范围就必须同源；让服务端读自己那份 `DbOption.toml`，两边配置一错开
/// 就是静默的。
pub async fn preview(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<Preview> {
    post(
        base,
        "/api/v1/update/preview",
        serde_json::json!({ "project": project, "mdb": mdb, "namespace": namespace }).to_string(),
        Duration::from_secs(600),
    )
    .await
}

/// 扫描 + 入队。合流之后它**一律入队**，回执是入队的批次数组而不是单个 task_id
/// ——进度去任务队列视图看（ADR-0011）。范围口径与 [`preview`] 同源。
///
/// `dbnums` 是勾选集折算的范围内子集（gen-model ADR-020）：`None` 不发该字段，
/// 服务端按全范围走（老服务端也认识这份请求体）；`Some` 时未勾选的库不入队、
/// 水位不动，范围外的号被服务端拒进回执 warnings。
pub async fn execute(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
    dbnums: Option<&[u32]>,
) -> anyhow::Result<Enqueued> {
    post(
        base,
        "/api/v1/update/execute",
        execute_body(project, mdb, namespace, dbnums),
        Duration::from_secs(60),
    )
    .await
}

/// `POST /api/v1/dbnums/{dbnum}/model/rebuild` 的 202 回执（gen-model spec §4.5.1；
/// `model_rebuild.rs::ModelRebuildReceipt`）。同库已有在飞重建时服务端回同一个 `task_id`。
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ModelRebuildReceipt {
    pub task_id: String,
    pub dbnum: u32,
    /// 应重算的生成根数——服务端开工时数出来的，比 `/dbnums` 四格拼的粗和准；界面上以它为准。
    #[serde(default)]
    pub expected_roots: usize,
    /// 开工时作废掉的陈旧增量行数（R6）。老服务端不给，缺省 0。
    #[serde(default)]
    pub discarded_pending: u64,
    #[serde(default)]
    pub state: String,
}

impl ModelRebuildReceipt {
    /// 日志那一行。
    pub fn summary(&self) -> String {
        let mut line = format!(
            "已提交重算模型（整库）db{}：任务 {}，应重算 {} 根",
            self.dbnum, self.task_id, self.expected_roots
        );
        if self.discarded_pending > 0 {
            line.push_str(&format!("，作废旧增量行 {} 条", self.discarded_pending));
        }
        line.push_str("；进度看任务队列里它那一行");
        line
    }
}

/// 整库模型重建：把该库全部权威生成根投进模型队列重算（2026-09-10 重新计算计划 R1）。
///
/// 不改数据水位、不预删旧模型；重建期间同库 `model/generate` 回 409。`watch_scope` 外 400；
/// 服务端 `model_full_rebuild_enabled=false` 时同样是一条失败包封（message 原文带那个键名，
/// 界面照 `code` 分型、原文进日志，不解析它）。两代并存：老服务端没这条路由 → 404，
/// 调用方按「这一档服务端没有」处理，不重试。
pub async fn model_rebuild(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
    dbnum: u32,
) -> anyhow::Result<ModelRebuildReceipt> {
    post(
        base,
        &format!("/api/v1/dbnums/{dbnum}/model/rebuild"),
        serde_json::json!({ "project": project, "mdb": mdb, "namespace": namespace }).to_string(),
        Duration::from_secs(60),
    )
    .await
}

/// `DELETE /api/v1/dbnums/{dbnum}/model` 的 200 回执（gen-model spec §4.5.1D）。
///
/// `ref0s` 缺席 = 老服务端没给这一格，不能据此卸载三维；空数组是「这个库没有 Ref0」。
/// `mesh_files_*` 三格与右键那一档同一口径（[`mesh_purge_note`]）：勾了「一并删除网格文件」
/// 才有，缺席 = 没勾 / 老服务端不认这一格。
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct DbnumModelCleanupReceipt {
    pub dbnum: u32,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub status: String,
    /// 回执给的是**字符串**（spec §4.5.1D 的例子就是 `["24381"]`——服务端那张表的主键是
    /// 字符串前缀），而 `/dbnums` 行上的同名字段是整数。两个形状都收，统一归一成 `u32`：
    /// 内部要的是 Ref0 的数值（`refno.get_0()`），形状是传输层的事。
    #[serde(default, deserialize_with = "ref0s_from_wire")]
    pub ref0s: Option<Vec<u32>>,
    #[serde(default)]
    pub range_statements: usize,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub model_source_after: Option<String>,
    #[serde(default)]
    pub mesh_files_removed: Option<usize>,
    #[serde(default)]
    pub mesh_files_absent: Option<usize>,
    #[serde(default)]
    pub mesh_files_failed: Option<usize>,
}

/// `ref0s` 的两种线形状：`["24381"]`（回执，spec §4.5.1D）与 `[24381]`（`/dbnums` 行）。
///
/// 认不出的那一项**整项丢掉**而不是编一个 0：这一格只用来决定「三维里卸哪些已加载叶子」，
/// 丢掉一项的后果是那一项留在场景里（下一次显示会换掉），编一个 0 却会去卸 `0/0` 那个
/// 不存在的范围。缺席（`None`）与空数组照旧是两句话，这里不合并。
fn ref0s_from_wire<'de, D>(deserializer: D) -> Result<Option<Vec<u32>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<Vec<Value>>::deserialize(deserializer)?;
    Ok(raw.map(|items| {
        items
            .into_iter()
            .filter_map(|item| match item {
                Value::Number(number) => number.as_u64().and_then(|n| u32::try_from(n).ok()),
                Value::String(text) => text.trim().parse::<u32>().ok(),
                _ => None,
            })
            .collect()
    }))
}

/// 整库模型清理：只删这个库的模型面，不重算（清理模型计划 C5）。
///
/// 复用 [`delete`]：无 body、超时 125 秒。`confirm` 填路径上的同一个 dbnum。
/// `purge_meshes` 是确认框上「一并删除网格文件」那一格：勾了服务端另把这个库引用过的
/// `.mesh` 从盘上删掉（老服务端不认这一格，静默忽略）。老服务端没有这条路由时是 404，
/// 调用方按 [`endpoint_missing`] 降级成一句 INFO。
pub async fn delete_dbnum_model(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
    dbnum: u32,
    purge_meshes: bool,
) -> anyhow::Result<DbnumModelCleanupReceipt> {
    let path = dbnum_model_path(dbnum, purge_meshes, project, mdb, namespace);
    delete(base, &path, Duration::from_secs(125)).await
}

fn dbnum_model_path(
    dbnum: u32,
    purge_meshes: bool,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> String {
    format!(
        "/api/v1/dbnums/{dbnum}/model?confirm={dbnum}&purge_meshes={purge_meshes}&project={}&mdb={}&namespace={}",
        urlencode(project),
        urlencode(mdb),
        urlencode(namespace)
    )
}

/// `GET /api/v1/dbnums/{dbnum}/model/roots` 的库级就绪快照（gen-model `dbnum_model_roots`）。
///
/// `ready` 的判据本身就要求回执按冻结时的当前源 `sesno` 生成（含必要的发布 ACK），所以「有根
/// 就绪」= 库里有现成且仍是最新的模型（「已生成」）。服务端为它记了两本账，这里各读一格，合起来
/// 才是结论（[`Self::has_model`]）。显示路径拿它做库级预检查：两本账都说没有时，不等 records 回空
/// 就直接默认重新生成。
#[derive(Debug, Default, Clone, Copy, Deserialize)]
pub struct DbnumModelRoots {
    /// 已就绪（按当前源生成）的根数——**服务进程自己的投影**（回包里的
    /// `ready_source = process_projection`）：服务一重启就从零记起，库里的模型一根没少它也是 0。
    #[serde(default)]
    pub ready_total: usize,
    /// 落盘的账（库级凭证 ∨ 进程账本）认可的就绪根数，服务重启不清零。没有这一格的老服务端读成
    /// `None`，不当成 0——「没说」与「说了没有」不是一回事。
    #[serde(default)]
    pub durable_ready_total: Option<usize>,
}

impl DbnumModelRoots {
    /// 这个库有没有按当前源生成的模型：两本账任一本说有就是有。
    ///
    /// 只看 `ready_total` 的话，服务重启之后每个库都会被说成「没有模型」，显示路径就会把库里
    /// 现成的模型再生成一遍。
    pub fn has_model(&self) -> bool {
        self.ready_total > 0 || self.durable_ready_total.is_some_and(|ready| ready > 0)
    }
}

/// 库级模型探针：问「这个库现在有没有按当前源生成的模型」。一次根枚举快照，大库秒级——
/// 调用方按库缓存结论，别逐节点问。
pub async fn dbnum_model_roots(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
    dbnum: u32,
) -> anyhow::Result<DbnumModelRoots> {
    let path = format!(
        "/api/v1/dbnums/{dbnum}/model/roots?project={}&mdb={}&namespace={}",
        urlencode(project),
        urlencode(mdb),
        urlencode(namespace)
    );
    get(base, &path).await
}

#[derive(Debug, Deserialize)]
pub struct QueryReply {
    pub tool: String,
    pub result: Value,
}

/// Execute one fixed read-only E3D/model query through the configured model service.
pub async fn query(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
    tool: &str,
    arguments: Value,
) -> anyhow::Result<QueryReply> {
    post(
        base,
        "/api/v1/query",
        serde_json::json!({
            "project": project,
            "mdb": mdb,
            "namespace": namespace,
            "tool": tool,
            "arguments": arguments,
        })
        .to_string(),
        Duration::from_secs(1220),
    )
    .await
}

#[derive(Debug, Deserialize)]
struct TreeNodesReply {
    source: String,
    nodes: Vec<aios_core::pdms_types::EleTreeNode>,
}

#[derive(Debug, Deserialize)]
struct TreeAncestorsReply {
    source: String,
    refnos: Vec<aios_core::RefnoEnum>,
}

/// `/tree/children?resolved=1` 的一行：节点本身，外加分组成员才带的 `via`（收录它的
/// GPITEM）、`secondary`（主位置在别处）与 `rule`（由分组规则 SCOSEL 命中）。
/// 主链上的子节点这三格都不出现（gen-model `handlers.rs::resolved_children_body`）。
#[derive(Debug, Deserialize)]
struct ResolvedTreeRow {
    #[serde(flatten)]
    node: aios_core::pdms_types::EleTreeNode,
    #[serde(default)]
    via: Option<aios_core::RefnoEnum>,
    #[serde(default)]
    secondary: bool,
    /// 分组规则（SCOSEL）命中的成员：主位置在别处，且没有经由的 GPITEM（`via` 为 `null`）。
    /// gen-model `handlers.rs::resolved_children_body` 对规则成员发 `rule: true`，
    /// 对 GPITEM 解析成员发 `rule: false`。默认 `false`：老服务端不带这一格。
    #[serde(default)]
    rule: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ResolvedTreeReply {
    source: String,
    nodes: Vec<ResolvedTreeRow>,
    /// 解析不到的槽（引用目标已删、不在本 MDB…），只在有坏槽时出现。树上只要条数。
    #[serde(default)]
    unresolved: Vec<serde::de::IgnoredAny>,
    /// 这一层按哪种视图回的：认 `resolved` 的服务端回 `"resolved"`；不认的老服务端不带
    /// 这一格（或回 `"stored"`），GPSET 下就还是 GPITEM。
    #[serde(default)]
    view: Option<String>,
}

static TREE_SOURCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// 设置模型树与搜索请求使用的数据源（仅服务供数下生效：`Direct` / `Db`）。
pub fn set_tree_source(kind: plant_ui::settings::TreeSourceKind) {
    let raw = match kind {
        plant_ui::settings::TreeSourceKind::Direct => 0,
        plant_ui::settings::TreeSourceKind::Db => 1,
    };
    TREE_SOURCE.store(raw, std::sync::atomic::Ordering::Relaxed);
}

/// 当前生效的模型树数据源。
pub fn tree_source() -> plant_ui::settings::TreeSourceKind {
    match TREE_SOURCE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => plant_ui::settings::TreeSourceKind::Db,
        _ => plant_ui::settings::TreeSourceKind::Direct,
    }
}

fn append_tree_source(path: &str, source: plant_ui::settings::TreeSourceKind) -> String {
    match source {
        plant_ui::settings::TreeSourceKind::Direct => path.to_owned(),
        plant_ui::settings::TreeSourceKind::Db => {
            let sep = if path.contains('?') { '&' } else { '?' };
            format!("{path}{sep}source=db")
        }
    }
}

/// 树上的一层子节点。`links` 与 `nodes` 一一对应：分组成员行带 [`TreeGroupLink`]，
/// 主链上的行为 `None`。
#[derive(Debug)]
pub struct TreeLevel {
    pub nodes: Vec<aios_core::pdms_types::EleTreeNode>,
    pub links: Vec<Option<TreeGroupLink>>,
    /// 这一层有几个分组成员解析不到。
    pub unresolved: usize,
    /// 服务端没按解析视图回（回执里没有 `view`，或是 `stored`）：GPSET 下还是 GPITEM，
    /// 宿主据此给 GPSET 行挂「后端未支持分组解析」（分组计划 §2.6）。库供数与剧本恒为 `false`。
    pub stored_view: bool,
}

impl From<Vec<aios_core::pdms_types::EleTreeNode>> for TreeLevel {
    /// 存储视图（库供数、剧本）：没有分组成员关系。
    fn from(nodes: Vec<aios_core::pdms_types::EleTreeNode>) -> Self {
        let links = vec![None; nodes.len()];
        Self {
            nodes,
            links,
            unresolved: 0,
            stored_view: false,
        }
    }
}

/// `/tree/roots` 的另一种读法：节点连同服务端外包的库号，见 [`tree_root_dbs`]。
#[derive(Debug, Deserialize)]
struct TreeRootDbReply {
    source: String,
    #[serde(default)]
    nodes: Vec<TreeRootDb>,
}

#[derive(Debug, Deserialize)]
struct TreeRootDb {
    /// 整个节点也要解出来：名字得先过 [`fill_legacy_default_names`]，那一道要 noun 与 owner。
    #[serde(flatten)]
    node: aios_core::pdms_types::EleTreeNode,
    /// 老服务端不注这一格；新服务端答不出库号时给 `null`（spec §4.10）。两种都是
    /// 「说不出它属于哪个库」，调用方按「没有」处理。
    #[serde(default)]
    dbnum: Option<u32>,
}

fn validate_tree_source(
    actual: &str,
    expected: plant_ui::settings::TreeSourceKind,
) -> anyhow::Result<()> {
    let expected_key = expected.key();
    anyhow::ensure!(
        actual == expected_key,
        "模型树接口返回了非 {expected_key} 数据源: {actual}"
    );
    Ok(())
}

/// 2026-09-20 之前的模型服务不给无名元素起名：节点的 `name` 回的是 noun 本身（`SITE`），
/// 也不带 `short_name`，树上那一行就只剩类型、没有名字（gen-model `web-service-api.md`
/// §4.10）。对着这一档服务端，客户端按 E3D 的规矩补短名 `<名词全词> <同名词序号>`
/// （`SITE 10`、`ZONE 4`、`ELBOW 1`）：序号沿同一属主的成员原序数，有名字的兄弟也占号
/// ——与新服务端（e3d-io `element_name`）、库供数（`aios_core::e3d_full_name`）同一套规则。
///
/// 只补得出短形态。整条 `FLNM` 要属主链上各级的名字，这一档 `/tree/*` 一个都不给，所以
/// `name` 也落短名：「显示全称」对着老服务端显示的就是短名，悬停不挂。根层不受这一限：
/// SITE 直接挂在 WORLD（库根，不进名字）下，短名就是全名。
///
/// `nodes` 必须是服务端回的整批——`/tree/children` 的整张成员表，或 `/tree/roots` 的整张
/// SITE 表（按 `owner` 分开数，一个 WORLD 一套序号）；少一个兄弟，后面的序号全错一位。
/// 带 `short_name` 的节点（新服务端）与有名字的节点原样不动。
fn fill_legacy_default_names(nodes: &mut [aios_core::pdms_types::EleTreeNode]) {
    let mut ordinals: HashMap<(aios_core::RefnoEnum, String), usize> = HashMap::new();
    for node in nodes {
        let ordinal = ordinals.entry((node.owner, node.noun.clone())).or_default();
        *ordinal += 1;
        let name = node.name.trim();
        let unnamed = name.is_empty() || name == node.noun.trim();
        if node.short_name.is_none() && unnamed {
            let short = aios_core::e3d_full_name::with_tail(&node.noun, *ordinal, "");
            node.name.clone_from(&short);
            node.short_name = Some(short);
        }
    }
}

pub async fn tree_roots(base: &str) -> anyhow::Result<Vec<aios_core::pdms_types::EleTreeNode>> {
    let source = tree_source();
    let path = append_tree_source("/api/v1/tree/roots", source);
    let mut reply: TreeNodesReply = get(base, &path).await?;
    validate_tree_source(&reply.source, source)?;
    fill_legacy_default_names(&mut reply.nodes);
    Ok(reply.nodes)
}

/// 根层每个 SITE 连同它所在的库号。
///
/// `EleTreeNode` 里没有库号那一格，而 `/tree/roots` 的每个节点上服务端另外注了一个
/// `dbnum`（gen-model `handlers.rs::tree_nodes_with_dbnum`）——[`tree_roots`] 按
/// `EleTreeNode` 反序列化，那一格就被丢掉了。模型更新面板要靠它认库，所以这里重解一遍
/// 同一份回执，最后只交出「库号 + SITE 名」两格。
pub async fn tree_root_dbs(base: &str) -> anyhow::Result<Vec<(u32, String)>> {
    let source = tree_source();
    let path = append_tree_source("/api/v1/tree/roots", source);
    let reply: TreeRootDbReply = get(base, &path).await?;
    validate_tree_source(&reply.source, source)?;
    Ok(root_dbs(reply.nodes))
}

/// [`tree_root_dbs`] 的纯函数那一半。名字与树上那一行过同一道补名，面板里的 SITE 名
/// 才与树上一字不差。
fn root_dbs(rows: Vec<TreeRootDb>) -> Vec<(u32, String)> {
    let (mut nodes, dbnums): (Vec<_>, Vec<_>) =
        rows.into_iter().map(|row| (row.node, row.dbnum)).unzip();
    fill_legacy_default_names(&mut nodes);
    nodes
        .into_iter()
        .zip(dbnums)
        .filter_map(|(node, dbnum)| match dbnum {
            Some(dbnum) if dbnum != 0 && !node.name.is_empty() => Some((dbnum, node.name)),
            _ => None,
        })
        .collect()
}

pub async fn tree_children(
    base: &str,
    refno: aios_core::RefU64,
) -> anyhow::Result<Vec<aios_core::pdms_types::EleTreeNode>> {
    let source = tree_source();
    let path = append_tree_source(
        &format!(
            "/api/v1/tree/children?refno={}",
            urlencode(&refno.to_slash_string())
        ),
        source,
    );
    let mut reply: TreeNodesReply = get(base, &path).await?;
    validate_tree_source(&reply.source, source)?;
    fill_legacy_default_names(&mut reply.nodes);
    Ok(reply.nodes)
}

/// 解析视图的一层子节点：分组父节点（GPWL / GPSET）的行换成解析出的成员，其余父节点
/// 与 [`tree_children`] 同一份。不认 `resolved` 的老服务端照旧回存储视图（GPSET 下是
/// GPITEM）：两种都画得出来，只把 [`TreeLevel::stored_view`] 记上，让 GPSET 行说一声。
pub async fn tree_children_resolved(
    base: &str,
    refno: aios_core::RefU64,
) -> anyhow::Result<TreeLevel> {
    let source = tree_source();
    let path = append_tree_source(
        &format!(
            "/api/v1/tree/children?refno={}&resolved=1",
            urlencode(&refno.to_slash_string())
        ),
        source,
    );
    let reply: ResolvedTreeReply = get(base, &path).await?;
    reply.into_level_for(source)
}

impl ResolvedTreeReply {
    /// 回执落成树上的一层。与取数分开：分组契约的用例直接喂 gen-model 形状的回执。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn into_level(self) -> anyhow::Result<TreeLevel> {
        self.into_level_for(plant_ui::settings::TreeSourceKind::Direct)
    }

    pub(crate) fn into_level_for(
        self,
        expected: plant_ui::settings::TreeSourceKind,
    ) -> anyhow::Result<TreeLevel> {
        validate_tree_source(&self.source, expected)?;
        let (mut nodes, links): (Vec<_>, Vec<_>) = self
            .nodes
            .into_iter()
            .map(|row| {
                // `|| row.rule` 单看是冗余的（规则成员的 `secondary` 也是 `true`），但把
                // 规则命中单独列出来：将来 `secondary` 的语义若变化，规则成员仍是一条成员行。
                let link =
                    (row.secondary || row.via.is_some() || row.rule).then(|| TreeGroupLink {
                        via: row.via.map(|via| via.refno()),
                        secondary: row.secondary,
                        rule: row.rule,
                    });
                (row.node, link)
            })
            .unzip();
        fill_legacy_default_names(&mut nodes);
        Ok(TreeLevel {
            nodes,
            links,
            unresolved: self.unresolved.len(),
            stored_view: self.view.as_deref() != Some("resolved"),
        })
    }
}

/// 分组入口：WORLD 下的 GPWL（`/tree/roots?nouns=GPWL`）。不认 `GPWL` 的服务端回
/// `bad_request`，更老的不认 `nouns`、照旧回 SITE——两种都按「没有分组」处理。
pub async fn tree_group_roots(
    base: &str,
) -> anyhow::Result<Vec<aios_core::pdms_types::EleTreeNode>> {
    let source = tree_source();
    let path = append_tree_source("/api/v1/tree/roots?nouns=GPWL", source);
    let mut reply: TreeNodesReply = match get(base, &path).await {
        Ok(reply) => reply,
        Err(error) if failure_of(&error).code == "bad_request" => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    validate_tree_source(&reply.source, source)?;
    reply
        .nodes
        .retain(|node| node.noun.eq_ignore_ascii_case("GPWL"));
    fill_legacy_default_names(&mut reply.nodes);
    Ok(reply.nodes)
}

pub async fn tree_ancestors(
    base: &str,
    refno: aios_core::RefU64,
) -> anyhow::Result<Vec<aios_core::RefU64>> {
    let source = tree_source();
    let path = append_tree_source(
        &format!(
            "/api/v1/tree/ancestors?refno={}",
            urlencode(&refno.to_slash_string())
        ),
        source,
    );
    let reply: TreeAncestorsReply = get(base, &path).await?;
    validate_tree_source(&reply.source, source)?;
    Ok(reply
        .refnos
        .into_iter()
        .map(|refno| refno.refno())
        .collect())
}

#[derive(Debug, Deserialize)]
struct SearchReply {
    #[serde(default)]
    items: Vec<SearchItem>,
}

#[derive(Debug, Deserialize)]
struct SearchItem {
    refno: String,
    name: String,
    #[serde(default)]
    noun: String,
    dbnum: u32,
}

pub async fn search_names(
    base: &str,
    query: &str,
    limit: usize,
) -> anyhow::Result<Vec<plant_ui_data::NameHit>> {
    let path = append_tree_source(
        &format!("/api/v1/search?query={}&limit={}", urlencode(query), limit),
        tree_source(),
    );
    let reply: SearchReply = get(base, &path).await?;
    reply
        .items
        .into_iter()
        .map(|item| {
            Ok(plant_ui_data::NameHit {
                refno: item
                    .refno
                    .parse()
                    .map_err(|_| anyhow::anyhow!("模型服务返回非法 refno {}", item.refno))?,
                name: item.name,
                noun: item.noun,
                dbnum: item.dbnum,
            })
        })
        .collect()
}

#[derive(Debug, Default, Deserialize)]
struct ElementAttributesReply {
    #[serde(default)]
    source: String,
    #[serde(default)]
    complete: bool,
    #[serde(default)]
    attributes: Vec<ElementAttribute>,
    #[serde(default)]
    diagnostics: ElementAttributeDiagnostics,
}

#[derive(Debug, Default, Deserialize)]
struct ElementAttribute {
    #[serde(default)]
    name: String,
    #[serde(default)]
    value_type: String,
    #[serde(default)]
    display: String,
    #[serde(default)]
    is_unset: bool,
    #[serde(default)]
    editable: bool,
    #[serde(default)]
    is_uda: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ElementAttributeDiagnostics {
    #[serde(default)]
    outside_schema: Vec<String>,
    #[serde(default)]
    shape_conflicts: Vec<Value>,
    #[serde(default)]
    undecoded: Vec<Value>,
    #[serde(default)]
    uda_issues: Vec<String>,
}

/// Complete file-side attributes.  There is intentionally no SurrealDB
/// fallback: an empty cache is a valid read-through state, not an empty
/// attribute set.
pub async fn element_attributes(
    base: &str,
    refno: aios_core::RefU64,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<Vec<Attr>> {
    let reply: ElementAttributesReply = post(
        base,
        "/api/v1/element/attributes",
        element_attributes_body(refno, project, mdb, namespace),
        Duration::from_secs(30),
    )
    .await
    .map_err(|error| {
        if failure_of(&error).code == ROUTE_MISSING {
            anyhow::anyhow!("gen-model 版本不支持文件侧属性，请升级 gen-model")
        } else {
            error
        }
    })?;
    render_element_attributes(reply)
}

fn render_element_attributes(reply: ElementAttributesReply) -> anyhow::Result<Vec<Attr>> {
    anyhow::ensure!(
        reply.source == "e3d-io",
        "属性接口返回了非 e3d-io 数据源: {}",
        reply.source
    );
    let mut rows = reply
        .attributes
        .into_iter()
        .map(|attribute| Attr {
            name: attribute.name,
            value: attribute.display,
            is_uda: attribute.is_uda,
            kind: if attribute.is_unset {
                AttrKind::Unset
            } else if !attribute.editable {
                AttrKind::Opaque
            } else {
                match attribute.value_type.as_str() {
                    "int" => AttrKind::Int,
                    "real" => AttrKind::Real,
                    "bool" => AttrKind::Bool,
                    "text" | "word" => AttrKind::Text,
                    _ => AttrKind::Opaque,
                }
            },
        })
        .collect::<Vec<_>>();
    if !reply.complete {
        let issue_count = reply.diagnostics.outside_schema.len()
            + reply.diagnostics.shape_conflicts.len()
            + reply.diagnostics.undecoded.len()
            + reply.diagnostics.uda_issues.len();
        rows.insert(
            0,
            Attr {
                name: "⚠ diagnostics".into(),
                value: format!("文件属性不完整（{issue_count} 项诊断），已显示可安全解码的值"),
                kind: AttrKind::Opaque,
                is_uda: false,
            },
        );
    }
    Ok(rows)
}

fn element_attributes_body(
    refno: aios_core::RefU64,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> String {
    serde_json::json!({
        "project": project,
        "mdb": mdb,
        "namespace": namespace,
        "refno": refno.to_slash_string(),
    })
    .to_string()
}

/// `GET /api/v1/element/rooms` 的一条归属（gen-model `room_membership_api::RoomMembership`，接口文档 §4.13.8）。
///
/// 服务端答不出的格是 `null`，这里照收 `None`，不补 0。`room_num` / `panel` 缺席也先收成 `None`，
/// 由 `data::classify_element_rooms` 整次判失败并点名那一行——在这里让反序列化报错，只得到一句不带行号的错。
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct ElementRoomMembership {
    #[serde(default)]
    pub assignment_status:Option<String>,
    #[serde(default)]
    pub holder:Option<String>,
    /// 房间 FRMW（`a_b`）；面板不在册、或共用墙按房号也挑不出唯一一间时为 `null`。
    #[serde(default)]
    pub room: Option<String>,
    #[serde(default)]
    pub room_num: Option<String>,
    /// `{前缀}-{归一化房号}`；算不出时为 `null`。
    #[serde(default)]
    pub room_code: Option<String>,
    #[serde(default)]
    pub panel: Option<String>,
    /// 老边没有强度时为 `null`。
    #[serde(default)]
    pub inside_count: Option<u8>,
    #[serde(default)]
    pub center_dist: Option<f32>,
    #[serde(default)]
    pub via_member: bool,
}

/// `GET /api/v1/element/rooms` 的答复（§4.13.8）。每一格都 `#[serde(default)]`：测试站点上跑过的草稿构建
/// 没有 `caliber` / `status` / `settled`，要能解出来再由分型认出它，而不是在这里报一句解析失败。
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct ElementRoomsReply {
    #[serde(default)]
    pub refno: String,
    /// 口径（`self_and_descendants`）。缺席 = 草稿构建，`self_and_direct_members` = 只到直接成员的旧构建，
    /// 两者的列表都会漏房间。
    #[serde(default)]
    pub caliber: Option<String>,
    /// `durable`（库上的 `room_relate` 边）/ `memory`（常驻房间模型现算）。
    #[serde(default)]
    pub source: Option<String>,
    /// 房间体制此刻的状态，与 `/spatial/rooms` 同一份词表。
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    /// 这份归属算完没有：`true` 算完；`false` 还没算完；`null` 判不了。
    #[serde(default)]
    pub settled: Option<bool>,
    #[serde(default)]
    pub settled_reason: Option<String>,
    #[serde(default)]
    pub memberships: Vec<ElementRoomMembership>,
}

/// 一个构件的全部房间归属，**由服务端算**（gen-model 接口文档 §4.13.8）。
///
/// 此前 plant-ui 直连库自己拼 `room_relate` 图查询，那套写法要求构件在库里有 `pe` 记录、子层有
/// `pe_owner` 边，平表化库里这两张表空或不全时恒返回空，于是同一个构件后端
/// `e3d.room.lookup` 答得出 R512、界面显示「无房间归属」。归属口径由服务端一处定义，
/// 客户端只负责把答案画出来。
///
/// 失败原样交出（带 [`ApiError`]）：「没有路由」「没有这个构件」与其它错误由 `data::classify_element_rooms`
/// 按 `code` 分型，这里不改写成一句话。
pub async fn element_rooms(
    base: &str,
    refno: aios_core::RefU64,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<ElementRoomsReply> {
    let query = element_rooms_query(refno, project, mdb, namespace);
    get(base, &format!("/api/v1/element/rooms?{query}")).await
}

/// 查询串。身份三格与 `refno` 一起走 URL（这条是 GET）。
fn element_rooms_query(
    refno: aios_core::RefU64,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> String {
    let mut out = Vec::new();
    for (key, value) in [
        ("project", project),
        ("mdb", mdb),
        ("namespace", namespace),
    ] {
        if !value.is_empty() {
            out.push(format!("{key}={}", urlencode(value)));
        }
    }
    out.push(format!("refno={}", urlencode(&refno.to_slash_string())));
    out.join("&")
}

/// `None` 必须**整个不发** `dbnums` 键——发 `null` 或空表都不行：老服务端的
/// 请求体解析没有这个字段，多出来的键无害，但语义上 `Some([])` 是「一个批次
/// 都不排」，与「全范围」是两个相反的东西，混了会把勾选门变成摆设。
fn execute_body(project: &str, mdb: &str, namespace: &str, dbnums: Option<&[u32]>) -> String {
    let mut body = serde_json::json!({ "project": project, "mdb": mdb, "namespace": namespace });
    if let Some(dbnums) = dbnums {
        body["dbnums"] = serde_json::json!(dbnums);
    }
    body.to_string()
}

/// 队列面板的一次轮询。
///
/// 四个只读接口打包成一次往返再一起交出去：分开更新会出现「队列已经空了、顶栏
/// 摘要还说有一条在跑」这种自相矛盾的中间态。
///
/// 分工是定死的——**排队与运行中的行以 `/queue` 为准**（那一份不封顶，287 行也全在），
/// `/tasks` 只补计时、单元计数与终态历史，它服务端那边 `limit` 钳到 200。
pub async fn poll_queue(base: &str, skip_pending: bool, include_status: bool) -> anyhow::Result<Poll> {
    let queue: QueueSnapshot = get(base, "/api/v1/queue").await?;
    // `/tasks` 之后的几份取不到都不该让整次轮询作废：队列行已经在手上了。
    // 任务表失败只退化计时与终态历史（沿用上一份快照，`Vm::adopt` 负责保留），
    // 一条解不动的 result 不许把整个面板冻在旧快照上。
    let tasks = get::<TaskList>(base, "/api/v1/tasks?limit=200").await;
    let (tasks, tasks_has_more, tasks_error) = match tasks {
        Ok(list) => (list.tasks, list.has_more, None),
        Err(error) => (Vec::new(), false, Some(crate::logs::error_chain(&error))),
    };
    let health = if include_status {
        service_health(base).await.ok()
    } else {
        None
    };
    // 欠账表有三种答案，不是两种。取到了是一种；**服务端没有这个端点**是另一种
    // ——那不是「暂时取不到」，是这一档在服务端已经不存在（gen-model 2026-09-08 起
    // 模型工作内联进 dbnum 任务，欠账表退役）。一旦探测到退役，后续对同一接入点的
    // 轮询由调用方传入 `skip_pending = true`，直接按「可信的空」处理并停止重复 404 请求。
    let (pending, pending_known, pending_unsupported) = if skip_pending {
        (Vec::new(), true, true)
    } else {
        let pending = get::<PendingUnits>(base, "/api/v1/update/pending-units").await;
        let pending_unsupported = pending.as_ref().err().is_some_and(pending_endpoint_retired);
        let pending_known = pending.is_ok() || pending_unsupported;
        let pending = pending.map(|p| p.units).unwrap_or_default();
        (pending, pending_known, pending_unsupported)
    };
    // `/dbnums` 要重扫项目目录，是这四个里最慢的一个；取不到就少画「本期不执行」
    // 那一格，不该拖垮整次轮询。
    let dbnums = if include_status {
        get::<DbnumReport>(base, "/api/v1/dbnums")
            .await
            .map(|r| r.dbnums)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(Poll {
        queue,
        tasks,
        tasks_has_more,
        tasks_error,
        health,
        pending,
        pending_known,
        pending_unsupported,
        dbnums,
    })
}

/// 增量记录页「加载更早」：以 `before`（入队时刻，RFC3339，不含）为上界再翻一页。
/// 服务端 2026-10-24 起把终态行落盘、翻到注册表里没有的就翻归档；老服务端不认 `before`、原样回最新一页，
/// 调用方按 id 去重后什么也不多，`has_more` 缺省 false，按钮随之收起。
pub async fn tasks_before(base: &str, before: &str) -> anyhow::Result<TaskList> {
    get(
        base,
        &format!("/api/v1/tasks?limit=160&before={}", urlencode(before)),
    )
    .await
}

/// 增量记录页「变化清单」：一批的元素级清单（gen-model 2026-10-24 W3）。一次取满服务端单页上限 1000 条；
/// 再多的有 `next_cursor`，界面只说「还有」不继续翻。404 = 这条任务没有清单（老服务端 / 回放 / 日志已清），原文就是解释。
pub async fn task_changes(base: &str, task_id: &str) -> anyhow::Result<TaskChanges> {
    get(
        base,
        &format!("/api/v1/tasks/{}/changes?limit=1000", urlencode(task_id)),
    )
    .await
}

/// 手动取回模式下只在筛选页查水位。任务可能含上万条模型明细，只在初查或水位推进时读取。
pub async fn increment_windows(
    base: &str,
    check: &plant_ui::increment_view::WindowCheck,
) -> anyhow::Result<plant_ui::increment_view::WindowUpdate> {
    let status = dbnum_report(base).await.context("读取增量入库进度失败")?;
    let applied = status
        .dbnums
        .iter()
        .find(|row| row.dbnum == check.dbnum)
        .and_then(|row| u32::try_from(row.applied_sesno).ok())
        .unwrap_or(0);
    let tasks = if check.known == Some(applied) {
        None
    } else {
        let page: TaskList = get(base, "/api/v1/tasks?kind=data_batch&limit=160")
            .await
            .context("读取已入库批次失败")?;
        Some(page.tasks)
    };
    Ok(check.update(applied, tasks))
}

fn increment_path(query: &plant_ui::increment_view::Query) -> String {
    use plant_ui::increment_view::Window;
    let mut path = format!(
        "/api/v1/increment-view?dbnum={}&by_name={}&by_unit={}&cursor={}&limit={}",
        query.dbnum,
        query.by_name,
        query.by_unit,
        query.cursor,
        plant_ui::increment_view::PAGE_SIZE,
    );
    if query.ignore_coordinate_roundoff {
        path.push_str("&ignore_coordinate_roundoff=true");
    }
    for (key, value) in [
        ("project", &query.project),
        ("mdb", &query.mdb),
        ("namespace", &query.namespace),
        ("site", &query.site),
    ] {
        if !value.is_empty() {
            path.push_str(&format!("&{key}={}", urlencode(value)));
        }
    }
    if let Some(root) = &query.root_refno {
        path.push_str(&format!("&root_refno={}", urlencode(root)));
    }
    if !query.name_contains.is_empty() {
        path.push_str(&format!(
            "&name_contains={}",
            urlencode(&query.name_contains)
        ));
    }
    if !query.noun.is_empty() {
        path.push_str(&format!("&noun={}", urlencode(&query.noun)));
    }
    if let Some(kind) = query.change_type {
        path.push_str(&format!("&change_type={}", kind.as_str()));
    }
    if query.view == plant_ui::increment_view::View::Saves {
        path.push_str("&view=saves");
    }
    if let Some(mark) = &query.continuation {
        path.push_str(&format!("&continuation={}", urlencode(mark)));
    }
    match &query.window {
        Window::All => path.push_str("&all_history=true"),
        Window::Batch(from, b) => path.push_str(&format!("&from={from}&b={b}")),
        Window::Pinned(a, b) => path.push_str(&format!("&a={a}&b={b}")),
        Window::Time { since, until } => {
            for (key, value) in [("since", since), ("until", until)] {
                if let Some(value) = value {
                    path.push_str(&format!("&{key}={}", urlencode(value)));
                }
            }
        }
    }
    path
}

pub async fn increment_view(
    base: &str,
    query: &plant_ui::increment_view::Query,
) -> anyhow::Result<plant_ui::increment_view::Report> {
    let mut req = ehttp::Request::get(format!("{base}{}", increment_path(query)));
    req.timeout = Some(Duration::from_secs(320));
    let response = crate::http::fetch(req)
        .await
        .map_err(transport)
        .context("读取历史增量失败")?;
    let report: plant_ui::increment_view::Report = request(response).map_err(|e| {
        if failure_of(&e).code == ROUTE_MISSING {
            anyhow::anyhow!("模型服务没有增量筛选接口，请升级后重试")
        } else {
            e
        }
    })?;
    if !query.matches(&report) {
        if query.ignore_coordinate_roundoff && !report.roundoff_applied() {
            anyhow::bail!("坐标尾差筛选未生效，请检查服务版本或取消勾选");
        }
        anyhow::bail!("模型服务未确认节点、名称、视图或时间范围，请检查服务版本并重新查询");
    }
    Ok(report)
}

/// 这次失败是不是「服务端没有这个端点」。
///
/// 只认 404 / 405 与 `not_found`：那说明这一档在服务端已经不存在，答案是**可信的空**。
/// 超时、500、连不上都不算——那些是「暂时看不见」，界面该沿用上一份快照。
/// 判据与 `element_attributes` 那条老服务端探测同一把尺子（本文件上方）。
fn pending_endpoint_retired(error: &anyhow::Error) -> bool {
    endpoint_missing(error)
}

/// 「这一档服务端没有这条路由」（404 / 405 / `not_found`）。两代服务端并存的通用判法
/// （ADR-0027）：欠账表退役、整库重建 / 房间重算 / 重新解析三条新口在老服务端上缺席，
/// 界面都按「服务端没给」整格降级，不重试、不当成故障。
pub fn endpoint_missing(error: &anyhow::Error) -> bool {
    let failure = failure_of(error);
    if failure.code == "not_found" && failure.detail.as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .is_some_and(|detail| detail["reason"] == "no_model_mesh")
    {
        return false;
    }
    failure.code == "not_found"
        || failure.message.contains("HTTP 404")
        || failure.message.contains("HTTP 405")
}

/// Current file/cache coverage.  The startup path uses this instead of the
/// SurrealDB project query in read-through mode, where an uncached DESI quite
/// deliberately has no `pe` rows yet.
pub async fn dbnum_report(base: &str) -> anyhow::Result<DbnumReport> {
    get(base, "/api/v1/dbnums").await
}

pub async fn service_health(base: &str) -> anyhow::Result<Health> {
    let health: Health = get(base, "/api/v1/health").await?;
    MODEL_CAPABILITIES.lock().unwrap_or_else(|e| e.into_inner())
        .insert(base.to_owned(), health.capabilities.clone());
    Ok(health)
}

/// `/health` 归一出的常驻房间参照模型状态——「重新生成模型」发出前的等待循环只认这三档。
/// 归一而不是透传：老服务端（没有 `room_build` 一格）与放行态在这里压成同一个答案，
/// 调用方不必自己分得清「没这门」和「已就绪」。
#[derive(Debug, Clone)]
pub enum ResidentStatus {
    /// 放行，可以照发：`ready` / `degraded`（带缺口也照算）/ `disabled` /
    /// `unsupported`（本进程没有房间体制）/ 老服务端根本没这一格。
    Ready,
    /// 还在建：界面画「等房间参照模型装载」档（可取消——生成请求还没发）。
    /// `progress` 缺 = 服务端比这一版老，只画 spinner 与阶段名。
    Building {
        phase: Option<String>,
        progress: Option<ResidentProgress>,
    },
    /// 建死了（`blocked`）：等也等不来。`reason` 取 `problems` 第一条点名。
    Blocked { reason: Option<String> },
}

/// 从一份 `/health` 快照归一（等待循环与测试共用同一处）。
pub fn resident_status_of(health: &Health) -> ResidentStatus {
    let Some(resident) = health
        .room_build
        .as_ref()
        .and_then(|build| build.resident.as_ref())
    else {
        // 老服务端 / 没装房间体制的服务端压根不报这一格 → 没有要等的东西。
        return ResidentStatus::Ready;
    };
    match resident.status.as_str() {
        "loading" => ResidentStatus::Building {
            phase: resident.phase.clone().or_else(|| {
                resident
                    .progress
                    .as_ref()
                    .map(|progress| progress.phase.clone())
                    .filter(|phase| !phase.is_empty())
            }),
            progress: resident.progress.clone(),
        },
        "blocked" => ResidentStatus::Blocked {
            reason: resident.problems.first().cloned(),
        },
        // ready / degraded / disabled / unsupported：放行——除了「重新生成房间」的
        // 第三段。换代装上之后生命周期就翻 ready，逐库房间边重算（`edge-recompute`）
        // 却在它之后跑；那段没跑完前都算 Building，不然进度屏会提前收摊。
        _ => match &resident.progress {
            Some(progress)
                if progress.phase == "edge-recompute"
                    && progress.dbnums_done < progress.dbnums_total =>
            {
                ResidentStatus::Building {
                    phase: Some(progress.phase.clone()),
                    progress: resident.progress.clone(),
                }
            }
            // 真不该放行的那半句由服务端 `ensure_ready` 自己兜底
            // （它会回 RESIDENT_MODEL_UPDATING → 409）。
            _ => ResidentStatus::Ready,
        },
    }
}

const ROOMS_REBUILD_PATH: &str = "/api/v1/rooms/rebuild";

/// 「重新生成房间」（全库）：`POST /api/v1/rooms/rebuild`。服务端 202 受理后后台清两张
/// 房间边表 → 换代重建常驻参照模型 → 逐库整库重算房间关系；进度读
/// `/health.room_build.resident.progress`。受理即 `Ok(())`；`409 updating`
/// （启动首建或上一趟重建还在跑）与其余失败按 `Failure` 原样上抛——由调用方把
/// updating 当「挂上已在跑的那趟」处理。
pub async fn rebuild_rooms(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<()> {
    let body = serde_json::json!({
        "project": project,
        "mdb": mdb,
        "namespace": namespace,
    })
    .to_string();
    let _: serde_json::Value = post(
        base,
        ROOMS_REBUILD_PATH,
        body,
        Duration::from_secs(30),
    )
    .await?;
    Ok(())
}

/// 拉一次 `/health` 并归一出常驻房间参照模型的状态。取不到（超时 / 500 / 连不上）
/// 按 `Err` 上浮，由调用方决定是再试还是放行——别在这里吞成 `Ready`：服务端够不着
/// 与「就绪」是两个相反的答案。
pub async fn resident_status(base: &str) -> anyhow::Result<ResidentStatus> {
    Ok(resident_status_of(&service_health(base).await?))
}

/// 这次失败是不是「房间参照模型还没装好」（服务端 ADR-067 的 `RESIDENT_MODEL_UPDATING`）：
/// 新服务端回 `409 / code = "updating"`，老服务端把这串字面埋在 503 `room_reference_unavailable`
/// 或 500 `internal` 的 message 里——两个都认，都按「还在建，可等」处置。
pub fn resident_building(error: &anyhow::Error) -> bool {
    let failure = failure_of(error);
    failure.code == "updating" || failure.message.contains("RESIDENT_MODEL_UPDATING")
}

/// 暂停 / 恢复出队。暂停**只挡出队**，正在跑的那一批会跑完为止。
pub async fn set_queue_paused(base: &str, paused: bool) -> anyhow::Result<()> {
    let path = if paused {
        "/api/v1/queue/pause"
    } else {
        "/api/v1/queue/resume"
    };
    let _: serde_json::Value = post(base, path, "{}".to_owned(), Duration::from_secs(15)).await?;
    Ok(())
}

/// 复活一行死信。自动路径到了重试上限就永不再碰它，这是唯一的出路。
///
/// 服务端只改那一行（`attempts` 清零、`revision` 加一、清 `last_error`）再叫醒
/// 调度器，**不排新的数据批次**——所以回执里没有 task_id 可跟，结果一律等下一拍
/// 轮询。行不存在回 404，那多半是它刚被别人复活并跑掉了。
pub async fn retry_pending_unit(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
    root_refno: &str,
) -> anyhow::Result<()> {
    let body = serde_json::json!({
        "target_refno": root_refno,
        "project": project,
        "mdb": mdb,
        "namespace": namespace,
    });
    let _: serde_json::Value = post(
        base,
        "/api/v1/update/pending-units/retry",
        body.to_string(),
        Duration::from_secs(15),
    )
    .await?;
    Ok(())
}

/// `POST /api/v1/model/generate` 的回执状态。
///
/// 三档对界面是三件不同的事，别压成一个布尔：`Generated` 是真做了一趟，
/// `AlreadyAvailable` 是凭证当前的根直接命中（右键 `force = true` 时不会出现），
/// `NoRenderableGeometry` 是这一片本来就没有可画的东西——它不是失败，重试一百遍
/// 还是同一个结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerateStatus {
    Generated,
    AlreadyAvailable,
    NoRenderableGeometry,
    /// 服务端换了新状态名。当成「做过了」计数，但要在日志里点名。
    Unknown,
}

#[derive(Debug, Clone)]
pub struct GenerateReply {
    pub status: GenerateStatus,
    /// 服务端解出来的生成根（请求的 refno 自己是生成根时就是它）。只进日志：客户端不拿
    /// 根清单去查显示——显示按祖先查（ADR-0030 D1），回执里的 `generation_roots[]` 不收。
    pub generation_root: String,
    pub model_available: bool,
    pub generation_root_count: usize,
    pub cached_root_count: usize,
    pub generated_root_count: usize,
    /// 范围内没跑出来的生成根数（2026-10-20 不全修复：服务端逐根记错续跑后点名）。
    /// 老服务端没有这一格 → 0（它本来就整片成败，部分失败无从表达）。
    pub failed_root_count: usize,
    /// 失败根点名。`retryable = true` 的在飞根靠下一轮 `force = false` 补；全 `false`
    /// 是这几根真没生成出来——再重发也是同一个答案，按现状交回让日志点名。
    pub failed_roots: Vec<FailedRoot>,
    /// 这批模型此刻在哪儿（spec §4.12）：`Memory` = 服务端没等初始化队列、直接从文件算进
    /// 进程内投影，活不过服务端重启，持久由初始化发布负责；`Database` = 已落 rocksdb。
    /// 老服务端不给这一格 → `None`，日志里不多说。
    pub model_source: Option<ModelSource>,
    /// `memory` 的理由（`initialization_publishing` / `data_watermark_unestablished` / `read-through`）。
    pub model_source_reason: Option<String>,
    /// 这一发是退回旧路径 `/api/v1/model/ensure` 才成的（服务端还没有 `/model/generate`，
    /// ADR-0030 后果 7）。日志据此点名一次「模型服务是旧版」。
    pub legacy_endpoint: bool,
    /// 这一发打在分组（GPWL / GPSET）上：分组回执带 `scope_kind = "group"`（分组计划 G2）。
    /// 普通节点与老服务端没有这一格 → `false`。
    pub group_scope: bool,
    /// 分组里解析不出主位置的成员数（分组回执的 `unresolved_count`）。非分组恒为 0。
    pub unresolved_count: usize,
}

/// 服务端 `OnDemandModelResult.failed_roots[]` 的单根记录（gen-model `ScopeRootFailure`）。
#[derive(Debug, Clone, Deserialize)]
pub struct FailedRoot {
    /// 没生成出来的生成根。
    #[serde(default)]
    pub generation_root: String,
    /// 首错摘要（`{error:#}` 形态），只进日志与详情。
    #[serde(default)]
    pub error: String,
    /// 服务端判定「等一等重发有意义」（根锁在飞 / 判据过期 / 初始化门没放行）。
    /// 缺席按 false：别为一个不报名的旧回执干等整段补齐窗口。
    #[serde(default)]
    pub retryable: bool,
}

impl GenerateReply {
    /// 日志里跟在计数后面的那半句。只有「内存」值得说：人得知道现在看到的是 API 现算的、
    /// 翻面后同一版会从 rocksdb 读出来；「数据库」是常态，不出声。
    pub fn source_note(&self) -> Option<String> {
        match self.model_source? {
            ModelSource::Database => None,
            ModelSource::Memory => Some(format!(
                "；{}，由 API 供数",
                ModelSource::Memory
                    .label(self.model_source_reason.as_deref())
                    .trim_start_matches("模型来源：")
            )),
        }
    }
}

#[derive(Deserialize)]
struct GenerateBody {
    #[serde(default)]
    status: String,
    #[serde(default)]
    generation_root: String,
    #[serde(default)]
    model_available: bool,
    #[serde(default)]
    generation_root_count: usize,
    #[serde(default)]
    cached_root_count: usize,
    #[serde(default)]
    generated_root_count: usize,
    #[serde(default)]
    failed_root_count: usize,
    #[serde(default)]
    failed_roots: Vec<FailedRoot>,
    #[serde(default)]
    model_source: Option<String>,
    #[serde(default)]
    model_source_reason: Option<String>,
    #[serde(default)]
    scope_kind: Option<String>,
    #[serde(default)]
    unresolved_count: usize,
}

impl GenerateBody {
    fn into_reply(self, legacy_endpoint: bool) -> GenerateReply {
        GenerateReply {
            status: generate_status(&self.status),
            generation_root: self.generation_root,
            model_available: self.model_available,
            generation_root_count: self.generation_root_count,
            cached_root_count: self.cached_root_count,
            generated_root_count: self.generated_root_count,
            failed_root_count: self.failed_root_count,
            failed_roots: self.failed_roots,
            model_source: self.model_source.as_deref().and_then(ModelSource::parse),
            model_source_reason: self.model_source_reason,
            legacy_endpoint,
            group_scope: self.scope_kind.as_deref() == Some("group"),
            unresolved_count: self.unresolved_count,
        }
    }
}

/// 生成接口的新名（gen-model ADR-086 D4）。老服务端只有旧名，404 时退回它（ADR-0030 后果 7）。
const GENERATE_PATH: &str = "/api/v1/model/generate";
/// 旧名。**只在 404 回退分支里出现**——源码钉 `no_ensure_left_outside_the_fallback`。
const LEGACY_GENERATE_PATH: &str = "/api/v1/model/ensure";

/// 对一个节点范围生成模型（`POST /api/v1/model/generate`，ADR-0030 D2）：服务端自己解根、
/// 删旧、重算，客户端只说「生成这个范围」。`force = true` 是右键「重新生成模型」——范围内
/// 已有的产物一律重算替换；`force = false` 时凭证当前的根直接回 `AlreadyAvailable`。
///
/// **显示路径不调它**（ADR-0030 D1）：眼睛 / 聚焦 / 房间模型 / 取回工作都只按祖先查
/// `/model/records`。生成只有这一个入口。
///
/// 新客户端对老服务端：`/model/generate` 还没有（404 / 405）就用同一个请求体退回
/// `/model/ensure`，回执带 `legacy_endpoint = true` 供日志点名一次。
///
/// 超时给到 125 秒，比服务端那道 120 秒稍长：让服务端的超时语义先生效
/// （它回 504 并说明后台继续跑），而不是客户端先把连接掐掉、什么都不知道。
pub async fn generate_model(
    base: &str,
    refno: &str,
    force: bool,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<GenerateReply> {
    let body = serde_json::json!({
        "refno": refno,
        "force": force,
        "project": project,
        "mdb": mdb,
        "namespace": namespace,
    })
    .to_string();
    let timeout = Duration::from_secs(125);
    let (reply, legacy_endpoint): (GenerateBody, bool) =
        match post(base, GENERATE_PATH, body.clone(), timeout).await {
            Ok(reply) => (reply, false),
            // 老服务端没有这条路由：同一请求体退回旧名（ADR-0030 后果 7）。
            Err(error) if endpoint_missing(&error) => {
                (post(base, LEGACY_GENERATE_PATH, body, timeout).await?, true)
            }
            Err(error) => return Err(error),
        };
    Ok(reply.into_reply(legacy_endpoint))
}

/// Spec 041：`GET /api/v1/node/model-status` 与 `POST /api/v1/node/data-ingest` 共用的单库结论。
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct NodeDataIngestLib {
    pub dbnum: u32,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub intent: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    /// 随这次带出或并入的前置系统库的库号。服务端给的是 `[{dbnum, task_id}]`（gen-model
    /// `node_generate_ingest::Prerequisite`），这里只用库号，见 [`prerequisite_dbnums`]。
    #[serde(default, deserialize_with = "prerequisite_dbnums")]
    pub prerequisites: Vec<u32>,
    #[serde(default)]
    pub message: String,
}

/// 前置系统库一格的宽容解法：服务端的形状是 `[{dbnum, task_id}]`，裸库号数组也认。按 `Vec<u32>` 直解的话，
/// 只要带出了系统库，整块「数据」就解不动、预检整个失败。
fn prerequisite_dbnums<'de, D>(deserializer: D) -> Result<Vec<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Item {
        Dbnum(u32),
        Row { dbnum: u32 },
    }
    Ok(Vec::<Item>::deserialize(deserializer)?
        .into_iter()
        .map(|item| match item {
            Item::Dbnum(dbnum) | Item::Row { dbnum } => dbnum,
        })
        .collect())
}

/// Spec 041：节点缺数据时要不要先解析保存的「数据」块。
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct NodeDataIngestBlock {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub libraries: Vec<NodeDataIngestLib>,
}

#[derive(Deserialize)]
struct NodeDataIngestEnvelope {
    #[serde(default)]
    data_ingest: Option<NodeDataIngestBlock>,
}

/// 只读预检 `GET /api/v1/node/model-status` 的 `data_ingest` 块（Spec 041）。
/// 老服务端没有该路由（404/405）或缺少 `data_ingest` 字段时返回 `Ok(None)`，不阻断原有生成路径。
pub async fn node_model_status_data_ingest(
    base: &str,
    refno: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<Option<NodeDataIngestBlock>> {
    let query = node_model_status_query(refno, project, mdb, namespace);
    match get::<NodeDataIngestEnvelope>(base, &query).await {
        Ok(env) => Ok(env.data_ingest),
        Err(error) if endpoint_missing(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// `GET /api/v1/node/model-status` 的请求行：一个节点 + 服务身份三件套（空着的那一格不带）。
fn node_model_status_query(refno: &str, project: &str, mdb: &str, namespace: &str) -> String {
    let mut query = format!(
        "/api/v1/node/model-status?refno={}",
        url_encode_param(refno)
    );
    for (key, value) in [("project", project), ("mdb", mdb), ("namespace", namespace)] {
        if !value.is_empty() {
            query.push_str(&format!("&{key}={}", url_encode_param(value)));
        }
    }
    query
}

/// 提资前检查用的整份 `GET /api/v1/node/model-status` 应答（gen-model 接口文档 §4.5.3）。只读。
///
/// 失败原样交出去，不像 [`node_model_status_data_ingest`] 那样把 404 吞成 `None`：没有这条路由、元素不存在、
/// 连不上是三种出路，由调用方按错误码分开处置（`data_handover::outcome_of`）。
pub async fn node_model_status(
    base: &str,
    refno: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<plant_ui::data_publish_check::NodeModelStatus> {
    get(
        base,
        &node_model_status_query(refno, project, mdb, namespace),
    )
    .await
}

/// 人确认「先解析保存」后调用 `POST /api/v1/node/data-ingest`（Spec 041）：把节点所在库（含前置系统库）排入入库队列。
pub async fn node_data_ingest(
    base: &str,
    refno: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<Option<NodeDataIngestBlock>> {
    let body = serde_json::json!({
        "refno": refno,
        "project": project,
        "mdb": mdb,
        "namespace": namespace,
    })
    .to_string();
    let env: NodeDataIngestEnvelope =
        post(base, "/api/v1/node/data-ingest", body, Duration::from_secs(30)).await?;
    Ok(env.data_ingest)
}

fn url_encode_param(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Deserialize)]
struct CleanupBody {
    #[serde(default)]
    scope: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    model_source: Option<String>,
    #[serde(default)]
    model_source_reason: Option<String>,
    /// 「一并删网格文件」那一格的三格账（服务端只在请求带了 `purge_meshes=true` 时给）：
    /// 真删掉几个、本来就不在盘上几个、删失败几个。老服务端 / 没勾那一格时全缺席。
    #[serde(default)]
    mesh_files_removed: Option<usize>,
    #[serde(default)]
    mesh_files_absent: Option<usize>,
    #[serde(default)]
    mesh_files_failed: Option<usize>,
}

/// `DELETE /api/v1/model/subtree` 的回执（gen-model spec §4.5.1）。`requested_refno` 不收：
/// 回执按请求顺序整批回来，目标是哪一个本端自己知道。
#[derive(Debug, Clone)]
pub struct CleanupReply {
    /// 服务端的删除口径，今天恒为 `exact_subtree`；只进日志。
    pub scope: String,
    /// 今天恒为 `deleted`；只进日志，认不出的要说出来。
    pub status: String,
    /// 清的是哪一面（spec §4.12 口径）：`Memory` = 只清了进程内投影（读透另进 spool 墓碑），
    /// `Database` = 库 + 投影 + 账本。老服务端不给 → `None`。
    pub model_source: Option<ModelSource>,
    pub model_source_reason: Option<String>,
    /// 勾了「一并删网格文件」时服务端那三格账。缺席 = 没勾 / 老服务端不认这一格。
    pub meshes_removed: Option<usize>,
    pub meshes_absent: Option<usize>,
    pub meshes_failed: Option<usize>,
}

impl CleanupReply {
    /// 成功那一行日志的服务端半句：口径 + 认不出的状态 + 内存供数 + 网格那一格。
    ///
    /// 清的是内存投影就要说出来——库里那一面（若有）没动，服务端重启后这次清理不复存在；
    /// 状态不是 `deleted` 也要说出来：按「删过了」计，但人得知道服务端换了说法。
    pub fn server_note(&self) -> String {
        let mut note = format!("服务端 {}", self.scope);
        if self.status != "deleted" {
            note.push_str(&format!(
                "，回了一个不认识的状态「{}」，按「删过了」计",
                self.status
            ));
        }
        if self.model_source == Some(ModelSource::Memory) {
            note.push_str(&format!(
                "；{}，清的是 API 内存里的投影",
                ModelSource::Memory
                    .label(self.model_source_reason.as_deref())
                    .trim_start_matches("模型来源：")
            ));
        }
        if let Some(removed) = self.meshes_removed {
            note.push_str(&mesh_purge_note(
                Some(removed),
                self.meshes_absent,
                self.meshes_failed,
            ));
        }
        note
    }
}

/// 「一并删除网格文件」那三格账的半句日志：两条清理路径（右键子树、库行整库）共用一份说法，
/// 人从哪一档清理看到的都是同一句话。`removed` 缺席 = 没勾这一格 / 老服务端不认它 → 空串
/// （调用方直接拼在后面，不留标点）。`absent` / `failed` 为 0 时不念。
pub fn mesh_purge_note(removed: Option<usize>, absent: Option<usize>, failed: Option<usize>) -> String {
    let Some(removed) = removed else {
        return String::new();
    };
    let mut note = format!("；一并删除网格文件 {removed} 个");
    if absent.unwrap_or_default() > 0 {
        note.push_str(&format!("（另 {} 个本来就不在盘上）", absent.unwrap_or_default()));
    }
    if failed.unwrap_or_default() > 0 {
        note.push_str(&format!("，{} 个删失败", failed.unwrap_or_default()));
    }
    note
}

const CLEANUP_PATH: &str = "/api/v1/model/subtree";

/// 对一个节点范围清理已生成的模型产物（`DELETE /api/v1/model/subtree?refno&confirm`，spec §4.5.1）：
/// 服务端按子树删产物行——不删设计元素、不重算；与右键重新生成里的「先删」是
/// 服务端同一份实现。`confirm` 必须与 `refno` 原文一致，这里替调用方填同一个值：确认在界面上
/// 已经做过了（确认框），不在这里再问一遍。
///
/// `purge_meshes` = 确认框上「一并删除网格文件」那一格：服务端在产物删完之后，把这片范围
/// 引用过的内容寻址 `.mesh` 也从磁盘删掉。网格可能被其他范围复用（界面上那一格就是这么写的），
/// 所以这个值由人勾，不在这里替他决定。
///
/// 右键「清理模型」是唯一调用方。显示路径不调它（ADR-0030 D1），重新生成也不调它（服务端在
/// `force = true` 里自己清）。
///
/// 超时给到 125 秒：服务端这条没有 120 s 预算包装，大范围同步删到底（勾了删网格那一格时还多
/// 一遍磁盘删除）；客户端超时时服务端可能已删一部分，日志要把这一点说出来，让人点眼睛重查。
pub async fn delete_model_subtree(
    base: &str,
    refno: &str,
    purge_meshes: bool,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<CleanupReply> {
    let path = cleanup_path(refno, purge_meshes, project, mdb, namespace);
    let reply: CleanupBody = delete(base, &path, Duration::from_secs(125)).await?;
    Ok(reply.into_reply())
}

impl CleanupBody {
    fn into_reply(self) -> CleanupReply {
        CleanupReply {
            scope: self.scope,
            status: self.status,
            model_source: self.model_source.as_deref().and_then(ModelSource::parse),
            model_source_reason: self.model_source_reason,
            meshes_removed: self.mesh_files_removed,
            meshes_absent: self.mesh_files_absent,
            meshes_failed: self.mesh_files_failed,
        }
    }
}

/// `DELETE /model/subtree` 的请求行。抽出来是为了让测试不必起网络就能钉住三件事：
/// `confirm` 与 `refno` 是同一个值、斜杠形 refno 编码过、「一并删网格文件」那一格随行。
fn cleanup_path(
    refno: &str,
    purge_meshes: bool,
    project: &str,
    mdb: &str,
    namespace: &str,
) -> String {
    let refno = urlencode(refno);
    format!(
        "{CLEANUP_PATH}?refno={refno}&confirm={refno}&purge_meshes={purge_meshes}&project={}&mdb={}&namespace={}",
        urlencode(project),
        urlencode(mdb),
        urlencode(namespace)
    )
}

#[derive(Debug, Deserialize)]
struct ModelRecordsPage {
    #[serde(default)]
    model_sessions: std::collections::BTreeMap<u32,u32>,

    /// 每条 = `GeomInstQuery` 原样 + 直段记录才有的 `tube{ordinal,from,to}`（房间树逐段眼睛的身份，ADR-0033 阶段四）。
    #[serde(default)]
    items: Vec<plant_ui::ModelRecord>,
    next_cursor: Option<usize>,
    /// 还有下一页。与 `next_cursor` 同进退：`truncated = true` 却没有 `next_cursor` 是服务端的矛盾
    /// 回执，这根按「分页未完成」报错，不许当成读完（plant3d-web `modelRecords.test.ts` 同一条）。
    #[serde(default)]
    truncated: bool,
    /// `model-memory` / `model-database`——这一页是从哪儿读的（老字段）。
    #[serde(default)]
    source: String,
    /// 这根所属的库（spec §4.12 新加）。老服务端不给。
    #[serde(default)]
    dbnum: Option<u32>,
}

impl ModelRecordsPage {
    fn scope(&self) -> model_record_union::RecordScope {
        model_record_union::RecordScope {
            dbnum: self.dbnum,
            source: ModelSource::from_records_label(&self.source),
        }
    }
}

/// 一次装载的回执：记录之外还带上每个库认下的取数源，日志据此说出「哪几个库此刻
/// 还在吃内存投影」。
#[derive(Debug, Default)]
pub struct ModelRecords {
    pub records: Vec<plant_ui::ModelRecord>,
    /// dbnum 升序；老服务端没给 dbnum 的那一桶键为 `None`。
    pub sources: Vec<(Option<u32>, ModelSource)>,
    /// 这次装载发了几发 `model/records`（单根分页每页一发、批量形每发一发；不含 `tree/children`
    /// 与 `/health`）。装载计时（计划 T0）与测速记录读它；库供数与剧本恒 0。
    pub requests: usize,
    /// 这些 `model/records` 回执的响应体字节数之和。
    pub bytes: usize,
    /// 并行取回的独立 3D 线框批（老后端不支持 `capabilities.model_lines` 时为空）。
    pub lines: Vec<plant_ui::ModelLineBatch>,
}

impl ModelRecords {
    /// 还在吃内存投影的库号。空 = 全部以 rocksdb 为准（或服务端根本没说）。
    pub fn memory_dbnums(&self) -> Vec<u32> {
        self.sources
            .iter()
            .filter_map(|(dbnum, source)| {
                (*source == ModelSource::Memory).then_some(*dbnum).flatten()
            })
            .collect()
    }

    /// 日志里跟在「N 个元素、M 个网格实例」后面的那半句：哪几个库的模型此刻是 API
    /// 现算的。全部以 rocksdb 为准（或服务端没说）时什么都不说——那是常态，不值得占一句。
    pub fn memory_note(&self) -> Option<String> {
        let memory = self.memory_dbnums();
        if memory.is_empty() {
            // 老服务端不给 dbnum 时整次装载是一个桶：那一桶若是内存也得说出来。
            return self
                .sources
                .iter()
                .any(|(dbnum, source)| dbnum.is_none() && *source == ModelSource::Memory)
                .then(|| {
                    "；由 API 从内存供数（初始化收口后自动改读 rocksdb，不必重载）".to_owned()
                });
        }
        Some(format!(
            "；其中 {} 由 API 从内存供数（初始化收口后自动改读 rocksdb，不必重载）",
            memory
                .iter()
                .map(|dbnum| format!("db{dbnum}"))
                .collect::<Vec<_>>()
                .join("、")
        ))
    }
}

/// Read generated geometry through gen-model's records endpoint.  Which store a
/// root is read from is the **server's** call, per dbnum (spec §4.12): an
/// initialized dbnum answers from rocksdb, one still initializing answers from the
/// process projection.  There is intentionally no SurrealDB fallback here, and a
/// single dbnum is never assembled from two sources: mixing the two epochs would
/// make a single viewport load internally inconsistent.
///
/// 取法（计划 T1 / T2，照 plant3d-web）：`scope_roots` 里列在 `split_sites` 的顶层 SITE 先
/// `tree/children` 拿成员（ZONE），成员以 6 路有界并发各发单根 `model/records`，成员多于 64 个且
/// 后端声明了批量形时几个一发；其余目标照旧一个祖先一发、按页翻完。`tree/children` 失败或 SITE
/// 没有成员时退回整根取法。回执按 dbnum 分桶、一桶一源（ADR-0025）。`progress` 只在拆成员时按
/// 「收完几个成员 / 共几个」回报。
pub async fn model_records(
    base: &str,
    req: &ModelRecordsRequest<'_>,
    progress: &mut (dyn FnMut(usize, usize) + Send),
    preview: Option<&crate::read_face::PreviewSink>,
) -> anyhow::Result<ModelRecords> {
    if req.scope_roots.len() == 1
        && req.split_sites.contains(&req.scope_roots[0])
        && model_capabilities(base).scene_manifest_version == Some(1)
        && plant_ui_view3d::scene_hints::enabled("scene_stream", false)
    {
        match scene_stream::collect(base, req, progress, preview).await {
            Ok(records) => return Ok(records),
            Err(error) => {
                if let Some(send) = preview {
                    send(None);
                }
                #[cfg(target_arch = "wasm32")]
                web_sys::console::warn_1(&format!("[scene] {error}，改用分根读取").into());
                #[cfg(not(target_arch = "wasm32"))]
                eprintln!("[scene] {error}，改用分根读取");
            }
        }
    }
    let transport = records_fetch::HttpRecordsTransport::new(base);
    records_fetch::collect(&transport, req, &FetchOptions::from_env(), progress).await
}

pub(crate) async fn model_records_by_scope(
    base: &str,
    req: &ModelRecordsRequest<'_>,
    progress: &mut (dyn FnMut(usize, usize) + Send),
) -> Vec<anyhow::Result<ModelRecords>> {
    let transport = records_fetch::HttpRecordsTransport::new(base);
    records_fetch::independent_scopes(&transport, req, &FetchOptions::from_env(), progress).await
}

const PML1_MAGIC: &[u8; 4] = b"PML1";
const PMLE_MAGIC: &[u8; 4] = b"PMLE";
const PML1_VERSION: u16 = 1;
const PML1_HEADER_BYTES: usize = 16;
const PML1_GROUP_HEADER_BYTES: usize = 40;
const PML1_TRAILER_BYTES: usize = 8;

const fn ceil8(len: usize) -> usize {
    (len + 7) & !7
}

fn parse_pdms_refno(raw: &str) -> Option<RefU64> {
    let trimmed = raw.trim();
    let (a, b) = trimmed
        .split_once('/')
        .or_else(|| trimmed.split_once('_'))?;
    let w0: u32 = a.trim().parse().ok()?;
    let w1: u32 = b.trim().parse().ok()?;
    Some(RefU64::from_two_nums(w0, w1))
}

/// 解码 gen-model `POST /api/v1/model/lines` 返回的 8 字节对齐 `PML1` 二进制流。
pub fn decode_pml1_lines(bytes: &[u8]) -> anyhow::Result<Vec<plant_ui::ModelLineBatch>> {
    anyhow::ensure!(
        bytes.len() >= PML1_HEADER_BYTES + PML1_TRAILER_BYTES,
        "PML1 流过短（仅 {} 字节）",
        bytes.len()
    );
    anyhow::ensure!(&bytes[0..4] == PML1_MAGIC, "PML1 流头魔数不合法");
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    anyhow::ensure!(version == PML1_VERSION, "不支持的 PML1 版本 {version}");
    let group_count = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
    let header_total_segs = u32::from_le_bytes(bytes[12..16].try_into()?);

    let mut pos = PML1_HEADER_BYTES;
    let mut out = Vec::with_capacity(group_count);
    let mut seen_segs = 0u32;

    for _ in 0..group_count {
        anyhow::ensure!(
            pos + PML1_GROUP_HEADER_BYTES <= bytes.len(),
            "PML1 组头在偏移 {pos} 处截断"
        );
        let kind = plant_ui::LineKind::from_code(bytes[pos])
            .ok_or_else(|| anyhow::anyhow!("PML1 未知 LineKind 码 {}", bytes[pos]))?;
        let root_len = bytes[pos + 1] as usize;
        let entry_count = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into()?);
        let segment_count = u32::from_le_bytes(bytes[pos + 8..pos + 12].try_into()?);
        let dbnum = u32::from_le_bytes(bytes[pos + 12..pos + 16].try_into()?);
        let mut b = [0.0f32; 6];
        for (idx, slot) in b.iter_mut().enumerate() {
            let off = pos + 16 + idx * 4;
            *slot = f32::from_bits(u32::from_le_bytes(bytes[off..off + 4].try_into()?));
        }
        pos += PML1_GROUP_HEADER_BYTES;
        let padded_root = ceil8(root_len);
        anyhow::ensure!(
            pos + padded_root <= bytes.len(),
            "PML1 根名在偏移 {pos} 处截断"
        );
        let root_str = std::str::from_utf8(&bytes[pos..pos + root_len])?;
        let root = parse_pdms_refno(root_str).unwrap_or(RefU64(0));
        pos += padded_root;
        anyhow::ensure!(pos % 8 == 0, "PML1 端点载荷未按 8 字节对齐（offset={pos}）");
        let payload_bytes = (segment_count as usize)
            .checked_mul(24)
            .ok_or_else(|| anyhow::anyhow!("PML1 载荷长度溢出"))?;
        anyhow::ensure!(
            pos + payload_bytes <= bytes.len(),
            "PML1 端点载荷在偏移 {pos} 处截断"
        );
        let mut points = Vec::with_capacity(segment_count as usize * 6);
        for chunk in bytes[pos..pos + payload_bytes].chunks_exact(4) {
            points.push(f32::from_bits(u32::from_le_bytes([
                chunk[0], chunk[1], chunk[2], chunk[3],
            ])));
        }
        pos += payload_bytes;
        seen_segs = seen_segs
            .checked_add(segment_count)
            .ok_or_else(|| anyhow::anyhow!("PML1 总段数溢出"))?;
        out.push(plant_ui::ModelLineBatch {
            root,
            dbnum,
            kind,
            entry_count,
            segment_count,
            world_bounds: [[b[0], b[1], b[2]], [b[3], b[4], b[5]]],
            points,
        });
    }

    anyhow::ensure!(
        pos + PML1_TRAILER_BYTES == bytes.len(),
        "PML1 尾部长度不符：pos={pos} len={}",
        bytes.len()
    );
    anyhow::ensure!(&bytes[pos..pos + 4] == PMLE_MAGIC, "PML1 流尾魔数不合法");
    let trailer_groups = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into()?) as usize;
    anyhow::ensure!(
        trailer_groups == group_count,
        "PML1 流尾组数 {trailer_groups} 与头 {group_count} 不一致"
    );
    anyhow::ensure!(
        seen_segs == header_total_segs,
        "PML1 实际段数 {seen_segs} 与头 {header_total_segs} 不一致"
    );
    Ok(out)
}

// 只复用启动或监控时已取得的能力，不为手动取回再请求一次服务状态。
static MODEL_CAPABILITIES: std::sync::LazyLock<
    std::sync::Mutex<HashMap<String, plant_ui::task_queue::HealthCapabilities>>,
> = std::sync::LazyLock::new(Default::default);

pub(crate) fn model_capabilities(base: &str) -> plant_ui::task_queue::HealthCapabilities {
    MODEL_CAPABILITIES.lock().unwrap_or_else(|e| e.into_inner())
        .get(base).cloned().unwrap_or_default()
}

async fn backend_supports_model_lines(base: &str) -> bool {
    model_capabilities(base).model_lines.unwrap_or(false)
}

/// 并行拉取一组范围根名下的独立 3D 线框（`POST /api/v1/model/lines` `PML1` 二进制流）。
/// 老后端未在 `/health.capabilities.model_lines` 宣告支持或回 404/405 时静默降级为空集。
pub async fn model_lines(
    base: &str,
    scope_roots: &[RefU64],
    project: &str,
    mdb: &str,
    namespace: &str,
) -> anyhow::Result<Vec<plant_ui::ModelLineBatch>> {
    if scope_roots.is_empty() || !backend_supports_model_lines(base).await {
        return Ok(Vec::new());
    }
    let mut all = Vec::new();
    for chunk in scope_roots.chunks(records_fetch::MAX_MODEL_RECORDS_ROOTS) {
        let mut body = serde_json::Map::new();
        if !project.trim().is_empty() {
            body.insert("project".into(), serde_json::json!(project));
        }
        if !mdb.trim().is_empty() {
            body.insert("mdb".into(), serde_json::json!(mdb));
        }
        if !namespace.trim().is_empty() {
            body.insert("namespace".into(), serde_json::json!(namespace));
        }
        body.insert("format".into(), serde_json::json!("bin"));
        if chunk.len() == 1 {
            let r = chunk[0];
            body.insert(
                "generation_root".into(),
                serde_json::json!(format!("{}/{}", r.get_0(), r.get_1())),
            );
        } else {
            let roots: Vec<String> = chunk
                .iter()
                .map(|r| format!("{}/{}", r.get_0(), r.get_1()))
                .collect();
            body.insert("generation_roots".into(), serde_json::json!(roots));
        }
        let body_str = serde_json::Value::Object(body).to_string();
        match post_bytes(base, "/api/v1/model/lines", body_str, Duration::from_secs(30)).await {
            Ok(bytes) => {
                all.extend(decode_pml1_lines(&bytes)?);
            }
            Err(error) => {
                let code = failure_of(&error).code;
                if code == "not_found" || code == "method_not_allowed" {
                    return Ok(Vec::new());
                }
                return Err(error);
            }
        }
    }
    Ok(all)
}

fn generate_status(raw: &str) -> GenerateStatus {
    match raw {
        "generated" | "Generated" => GenerateStatus::Generated,
        "already_available" | "AlreadyAvailable" => GenerateStatus::AlreadyAvailable,
        "no_renderable_geometry" | "NoRenderableGeometry" => GenerateStatus::NoRenderableGeometry,
        _ => GenerateStatus::Unknown,
    }
}

/// query 串里的 refno 带 `/`，项目名与 MDB 带 `/` 也带空格。
/// 只做百分号转义，不引第三方依赖——这几个字段的字符集很窄。
pub(crate) fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// 无 body 的 GET。`spatial_api` 的两条房间树路由也走它（同一台服务、同一套超时与错误包封）。
pub(crate) async fn get<T: DeserializeOwned>(base: &str, path: &str) -> anyhow::Result<T> {
    get_with_timeout(base, path, Duration::from_secs(15)).await
}

pub(crate) async fn get_with_timeout<T: DeserializeOwned>(
    base: &str,
    path: &str,
    timeout: Duration,
) -> anyhow::Result<T> {
    let mut req = ehttp::Request::get(format!("{base}{path}"));
    req.timeout = Some(timeout);
    let response = crate::http::fetch(req)
        .await
        .map_err(transport)
        .context("请求模型服务失败")?;
    request(response)
}

pub(crate) async fn post<T: DeserializeOwned>(
    base: &str,
    path: &str,
    body: String,
    timeout: Duration,
) -> anyhow::Result<T> {
    let text = post_text(base, path, body, timeout).await?;
    serde_json::from_str(&text).context("解析模型更新服务响应失败")
}

/// [`post`] 的前半：发出去、收回响应体原文（非 2xx 已包成 [`ApiError`]），不解析。取记录那一路要先量
/// 字节数再解析（`records_fetch`），所以分成两半；别处仍用 [`post`]。
async fn post_text(base: &str, path: &str, body: String, timeout: Duration) -> anyhow::Result<String> {
    let mut req = ehttp::Request::post(format!("{base}{path}"), body.into_bytes());
    // ehttp 的 `post()` 默认带 `Content-Type: text/plain`，而 `Headers::insert`
    // 是**追加**不是替换（同名键允许重复）——insert 会造出两个 Content-Type，
    // axum 只看第一个，Json 提取器直接 415。整体覆盖 headers 才是替换。
    req.headers = ehttp::Headers::new(&[
        ("Accept", "*/*"),
        ("Content-Type", "application/json; charset=utf-8"),
    ]);
    crate::site_access::attach(base, path, &mut req).await?;
    req.timeout = Some(timeout);
    let response = crate::http::fetch(req)
        .await
        .map_err(transport)
        .context("请求模型更新服务失败")?;
    request_text(response)
}

pub(crate) async fn post_bytes(base: &str, path: &str, body: String, timeout: Duration) -> anyhow::Result<Vec<u8>> {
    let mut req = ehttp::Request::post(format!("{base}{path}"), body.into_bytes());
    req.headers = ehttp::Headers::new(&[
        ("Accept", "application/octet-stream"),
        ("Content-Type", "application/json; charset=utf-8"),
    ]);
    req.timeout = Some(timeout);
    let response = crate::http::fetch(req)
        .await
        .map_err(transport)
        .context("请求模型二进制数据失败")?;
    let status = response.status;
    if !response.ok {
        let text = response.text().unwrap_or("");
        return Err(anyhow::Error::new(ApiError(error_packet(status, text))));
    }
    Ok(response.bytes)
}

/// 无 body 的 DELETE。`ehttp` 没有现成的构造器，拿 `get()` 的壳换方法名——其余
/// （url、无 body、默认头）与 GET 完全一样。
async fn delete<T: DeserializeOwned>(
    base: &str,
    path: &str,
    timeout: Duration,
) -> anyhow::Result<T> {
    let mut req = ehttp::Request::get(format!("{base}{path}"));
    req.method = ehttp::Method::DELETE;
    crate::site_access::attach(base, path, &mut req).await?;
    req.timeout = Some(timeout);
    let response = crate::http::fetch(req)
        .await
        .map_err(transport)
        .context("请求模型服务失败")?;
    request(response)
}

/// 传输层失败：连不上、超时、握手不成。对用的人来说这些是同一件事——服务够不着，
/// 没有任何数据被改动，直接重试即可，所以统一归 `timeout`。
fn transport(error: String) -> anyhow::Error {
    anyhow::Error::new(ApiError(Failure::new("timeout", error.to_string())))
}

fn request<T: DeserializeOwned>(response: ehttp::Response) -> anyhow::Result<T> {
    let status = response.status;
    let body = response.text().context("模型更新服务响应不是 UTF-8")?;
    if !response.ok {
        return Err(anyhow::Error::new(ApiError(error_packet(status, body))));
    }
    serde_json::from_str(&body).context("解析模型更新服务响应失败")
}

/// 响应体原文：非 2xx 解成 [`ApiError`]（与 [`request`] 同一套包封），2xx 原样交出、不解析。
/// 只给取记录那一路用——它要先量字节数、再按单根 / 批量两种形状各自解析。
fn request_text(response: ehttp::Response) -> anyhow::Result<String> {
    let status = response.status;
    if !response.ok {
        let body = response.text().context("模型更新服务响应不是 UTF-8")?;
        return Err(anyhow::Error::new(ApiError(error_packet(status, body))));
    }
    // 直接接管响应缓冲，不复制：一页 5000 条记录有几 MB。
    String::from_utf8(response.bytes).context("模型更新服务响应不是 UTF-8")
}

/// 解错误包封。`code` 缺失时按状态码兜底——404 / 405 是「这台服务端没有这条路由」（[`ROUTE_MISSING`]）、
/// 422 是前置条件不满足、409 是任务冲突、504 是超时，其余一律 internal。
fn error_packet(status: u16, body: &str) -> Failure {
    let packet = serde_json::from_str::<ErrorResponse>(body).unwrap_or_default();
    let code = packet.code.unwrap_or_else(|| {
        match status {
            404 | 405 => ROUTE_MISSING,
            422 => "precondition",
            409 => "conflict",
            504 => "timeout",
            _ => "internal",
        }
        .to_owned()
    });
    Failure {
        code,
        message: packet
            .message
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| format!("HTTP {status}: {body}")),
        detail: packet.detail.map(|v| match v {
            Value::String(s) => s,
            other => other.to_string(),
        }),
    }
}

#[derive(Default, serde::Deserialize)]
struct ErrorResponse {
    code: Option<String>,
    message: Option<String>,
    detail: Option<Value>,
}

#[derive(serde::Deserialize)]
struct BatchReply {
    items: Vec<BatchItem>,
}
#[derive(serde::Deserialize)]
struct BatchItem {
    ok: bool,
    #[serde(default)]
    status: u16,
    body: serde_json::Value,
}
impl BatchItem {
    fn decode<T: DeserializeOwned>(self) -> anyhow::Result<T> {
        if self.ok {
            return serde_json::from_value(self.body).context("批量回执格式有误");
        }
        Err(anyhow::Error::new(ApiError(error_packet(
            self.status,
            &self.body.to_string(),
        ))))
    }
}
async fn model_batch<T: DeserializeOwned>(
    base: &str,
    refs: &[aios_core::RefU64],
    action: &str,
    force: bool,
    purge: bool,
    identity: (&str, &str, &str),
) -> std::collections::VecDeque<anyhow::Result<T>> {
    let body = serde_json::json!({"action":action, "refnos":refs.iter().map(|r|r.to_slash_string()).collect::<Vec<_>>(),
        "force":force,"purge_meshes":purge,"project":identity.0,"mdb":identity.1,"namespace":identity.2});
    let reply = post::<BatchReply>(
        base,
        "/api/v1/model/write-batch",
        body.to_string(),
        Duration::from_secs(60 + 135 * refs.len() as u64),
    )
    .await;
    match reply {
        Ok(r) if r.items.len() == refs.len() => {
            r.items.into_iter().map(BatchItem::decode).collect()
        }
        Ok(_) => refs
            .iter()
            .map(|_| Err(anyhow::anyhow!("批量操作回执不完整，请检查任务状态")))
            .collect(),
        Err(e) => refs.iter().map(|_| Err(anyhow::anyhow!("{e:#}"))).collect(),
    }
}
pub(crate) async fn update_batch(
    base: &str,
    identity: (&str, &str, &str),
    lagging: &[u32],
    needs_init: &[u32],
) -> (anyhow::Result<Enqueued>, Option<anyhow::Result<Enqueued>>) {
    let body = serde_json::json!({"lagging":lagging,"needs_init":needs_init,"project":identity.0,"mdb":identity.1,"namespace":identity.2});
    let reply = post::<BatchReply>(
        base,
        "/api/v1/update/execute-batch",
        body.to_string(),
        Duration::from_secs(160),
    )
    .await;
    match reply {
        Ok(r) => {
            let mut entries = r.items.into_iter();
            let first = entries
                .next()
                .ok_or_else(|| anyhow::anyhow!("更新回执不完整"))
                .and_then(BatchItem::decode);
            let second = if first.is_ok() {
                Some(
                    entries
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("缺少初始化回执"))
                        .and_then(BatchItem::decode),
                )
            } else {
                None
            };
            (first, second)
        }
        Err(e) => (Err(e), None),
    }
}

pub(crate) async fn generate_batch(
    base: &str,
    refs: &[aios_core::RefU64],
    force: bool,
    identity: (&str, &str, &str),
) -> std::collections::VecDeque<anyhow::Result<GenerateReply>> {
    model_batch::<GenerateBody>(base, refs, "generate", force, false, identity)
        .await
        .into_iter()
        .map(|result| result.map(|body| body.into_reply(false)))
        .collect()
}
pub(crate) async fn cleanup_batch(
    base: &str,
    refs: &[aios_core::RefU64],
    purge: bool,
    identity: (&str, &str, &str),
) -> std::collections::VecDeque<anyhow::Result<CleanupReply>> {
    model_batch::<CleanupBody>(base, refs, "cleanup", false, purge, identity)
        .await
        .into_iter()
        .map(|result| result.map(CleanupBody::into_reply))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use plant_ui::model_update::FailForm;

    // 直连隔离模型服务，逐页比对独立采集的 HTTP 报告，覆盖时间换算、切换口径和会话固定。
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "需要 AIOS_DATABASE_URL 和 PLANT_UI_INCREMENT_CASES 指向只读验收现场及对照文件"]
    fn live_increment_view_matches_captured_pages() -> anyhow::Result<()> {
        use plant_ui::increment_view::{Query, Report, Window};
        #[derive(Deserialize)]
        struct Case {
            dbnum: u32,
            site: String,
            since: String,
            until: String,
            project: String,
            mdb: String,
            namespace: String,
            a: u32,
            b: u32,
            pages: std::collections::BTreeMap<String, Report>,
        }
        let base = std::env::var("AIOS_DATABASE_URL")?;
        let case: Case = serde_json::from_reader(std::fs::File::open(std::env::var(
            "PLANT_UI_INCREMENT_CASES",
        )?)?)?;
        let base = base.trim_end_matches('/').trim_end_matches("/api/v1");
        let verify_roundoff = case.pages.keys().any(|k| k.starts_with("roundoff-"));
        for (by_name, by_unit) in [(false, false), (true, false), (true, true), (false, true)] {
            for cursor in [0, plant_ui::increment_view::PAGE_SIZE] {
                let key = format!("{}{}-{cursor}", u8::from(by_name), u8::from(by_unit));
                let expected = case.pages.get(&key).context("缺少对应的验收页")?;
                let window = if !by_name && !by_unit && cursor == 0 {
                    Window::Time {
                        since: Some(case.since.clone()),
                        until: Some(case.until.clone()),
                    }
                } else {
                    Window::Pinned(case.a, case.b)
                };
                let query = Query {
                    id: 1,
                    dbnum: case.dbnum,
                    project: case.project.clone(),
                    mdb: case.mdb.clone(),
                    namespace: case.namespace.clone(),
                    site: case.site.clone(),
                    view: Default::default(),
                    root_refno: None,
                    name_contains: String::new(),
                    noun: String::new(),
                    change_type: None,
                    continuation: None,
                    window,
                    by_name,
                    by_unit,
                    ignore_coordinate_roundoff: false,
                    cursor,
                };
                let actual = futures::executor::block_on(increment_view(base, &query))?;
                anyhow::ensure!(actual == *expected, "增量查看与对照页 {key} 不符");
                if verify_roundoff && by_name {
                    let filtered = Query { ignore_coordinate_roundoff: true, ..query };
                    let key = format!("roundoff-{key}");
                    let expected = case.pages.get(&key).context("缺少尾差筛选验收页")?;
                    let actual = futures::executor::block_on(increment_view(base, &filtered))?;
                    anyhow::ensure!(actual == *expected, "尾差筛选与对照页 {key} 不符");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn increment_view_encodes_identity_scope_and_pinned_window() {
        use plant_ui::increment_view::{Query, Window};
        let mut query = Query {
            id: 7,
            dbnum: 8000,
            project: "A&B".into(),
            mdb: "/ALL".into(),
            namespace: "project".into(),
            site: "/S 1".into(),
            view: Default::default(),
            root_refno: None,
            name_contains: String::new(),
            noun: String::new(),
            change_type: None,
            continuation: None,
            by_name: true,
            by_unit: false,
            ignore_coordinate_roundoff: false,
            cursor: 100,
            window: Window::Pinned(2, 6),
        };
        assert_eq!(
            increment_path(&query),
            "/api/v1/increment-view?dbnum=8000&by_name=true&by_unit=false&cursor=100&limit=100&project=A%26B&mdb=%2FALL&namespace=project&site=%2FS%201&a=2&b=6"
        );
        query.ignore_coordinate_roundoff = true;
        assert!(increment_path(&query).contains("&ignore_coordinate_roundoff=true&"));
        query.window = Window::Batch(3, 6);
        assert!(increment_path(&query).ends_with("&from=3&b=6"));
        query.window = Window::Time {
            since: Some("2026-12-01T10:00:00+08:00".into()),
            until: None,
        };
        assert!(increment_path(&query).ends_with("&since=2026-12-01T10%3A00%3A00%2B08%3A00"));
        query.site.clear();
        query.root_refno = Some("24384/10".into());
        query.name_contains = "/A &B".into();
        query.noun = "EQUI".to_owned();
        query.change_type = Some(plant_ui::increment_view::ChangeType::Deleted);
        query.view = plant_ui::increment_view::View::Saves;
        query.cursor = 0;
        query.window = Window::All;
        assert!(increment_path(&query).ends_with("&root_refno=24384%2F10&name_contains=%2FA%20%26B&noun=EQUI&change_type=deleted&view=saves&all_history=true"));
        query.window = Window::Pinned(3, 13);
        query.continuation = Some("next+mark".into());
        assert!(increment_path(&query).ends_with("&continuation=next%2Bmark&a=3&b=13"));
    }

    #[test]
    fn element_attribute_request_carries_the_full_service_identity() {
        let refno = aios_core::RefU64::from(42);
        let body: serde_json::Value = serde_json::from_str(&element_attributes_body(
            refno,
            "AvevaMarineSample",
            "/ALL",
            "ams",
        ))
        .unwrap();
        assert_eq!(body["project"], "AvevaMarineSample");
        assert_eq!(body["mdb"], "/ALL");
        assert_eq!(body["namespace"], "ams");
        assert_eq!(body["refno"], refno.to_slash_string());
    }

    #[test]
    fn file_side_uda_marker_survives_the_http_mapping() {
        let reply: ElementAttributesReply = serde_json::from_str(
            r#"{
                "source":"e3d-io",
                "complete":true,
                "attributes":[{
                    "name":"MYUDA",
                    "value_type":"text",
                    "display":"value",
                    "is_uda":true,
                    "is_unset":false,
                    "editable":true
                }]
            }"#,
        )
        .unwrap();
        let rows = render_element_attributes(reply).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "MYUDA");
        assert!(rows[0].is_uda);
        assert_eq!(rows[0].kind, AttrKind::Text);
    }

    /// ADR-020 勾选子集的客户端半边：`None` 整个不发键（老服务端兼容 + 全范围），
    /// `Some` 原样上送——**包括空表**，那是「全不勾」而不是「没选择」。
    #[test]
    fn the_execute_body_only_carries_dbnums_when_a_subset_was_chosen() {
        let full: serde_json::Value =
            serde_json::from_str(&execute_body("ProjAMS", "/ALL", "hd", None)).unwrap();
        assert!(full.get("dbnums").is_none(), "None = 不发键，不是 null");
        assert_eq!(full["project"], "ProjAMS");

        let subset: serde_json::Value =
            serde_json::from_str(&execute_body("ProjAMS", "/ALL", "hd", Some(&[8000, 8021])))
                .unwrap();
        assert_eq!(subset["dbnums"], serde_json::json!([8000, 8021]));

        let none_checked: serde_json::Value =
            serde_json::from_str(&execute_body("ProjAMS", "/ALL", "hd", Some(&[]))).unwrap();
        assert_eq!(none_checked["dbnums"], serde_json::json!([]));
    }

    /// 错误包封按 `code` 分型；`code` 缺席时才按状态码兜底。
    ///
    /// 422 的兜底给的是已退役的 `precondition`，它落到 `Internal`——**这是有意的**。
    /// 别把它「顺手修」成 `identity_mismatch`：一个说不清来路的拒绝，把原始 message
    /// 摊进详情比替它编一个「范围对不上」诚实（S2-D），后者会让人去查一处并不存在
    /// 的配置错位。真的范围不符时服务端是带着 code 来的，走的是上面第一条。
    #[test]
    fn structured_missing_mesh_does_not_masquerade_as_missing_route() {
        let reply = error_packet(
            404,
            r#"{"code":"not_found","message":"no mesh for selected element","detail":{"reason":"no_model_mesh","refno":"7/3"}}"#,
        );
        assert_eq!(reply.code, "not_found");
        assert_eq!(reply.message, "no mesh for selected element");
        let detail: Value = serde_json::from_str(reply.detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["reason"], "no_model_mesh");
        assert!(!endpoint_missing(&anyhow::Error::new(ApiError(reply))));
        assert!(endpoint_missing(&anyhow::Error::new(ApiError(error_packet(404, "route absent")))));
        assert_eq!(error_packet(409, r#"{"code":"conflict","detail":"stale"}"#).detail.as_deref(), Some("stale"));
    }
    #[test]
    fn error_packets_fall_back_by_status_only_when_the_code_is_missing() {
        let tagged = error_packet(
            422,
            r#"{"code":"identity_mismatch","message":"mdb=/SAMPLE 与服务 mdb=/ALL 不一致"}"#,
        );
        assert_eq!(tagged.form(), FailForm::IdentityMismatch);

        assert_eq!(error_packet(504, "{}").form(), FailForm::Timeout);
        assert_eq!(error_packet(422, "{}").form(), FailForm::Internal);

        // 解不动的响应体不许把详情页留成一片空白：状态码与原文都要带上。
        let bare = error_packet(500, "not json at all");
        assert_eq!(bare.form(), FailForm::Internal);
        assert!(
            bare.message.contains("500") && bare.message.contains("not json at all"),
            "{}",
            bare.message
        );
    }

    /// query 串里的 refno 带 `/`、MDB 带 `/`，百分号转义要对——服务端按原文比对。
    #[test]
    fn urlencode_escapes_slashes_and_keeps_plain_names() {
        assert_eq!(urlencode("24381/100677"), "24381%2F100677");
        assert_eq!(urlencode("/ALL"), "%2FALL");
        assert_eq!(urlencode("ProjAMS"), "ProjAMS");
    }

    /// 清理一发的请求行（spec §4.5.1）：`confirm` 必须与 `refno` 原文一致——确认在界面上做过了，
    /// 这里替调用方填同一个值；斜杠形 refno 与 MDB 都要转义；身份三件套随行；「一并删除网格文件」
    /// 那一格随行（勾没勾是两个不同的请求行，不许省略）。
    #[test]
    fn cleanup_request_confirms_the_same_refno_and_encodes_it() {
        assert_eq!(
            cleanup_path("24381/100677", true, "ProjAMS", "/ALL", "aios"),
            "/api/v1/model/subtree?refno=24381%2F100677&confirm=24381%2F100677&purge_meshes=true&project=ProjAMS&mdb=%2FALL&namespace=aios"
        );
        assert_eq!(
            cleanup_path("24381/100677", false, "ProjAMS", "/ALL", "aios"),
            "/api/v1/model/subtree?refno=24381%2F100677&confirm=24381%2F100677&purge_meshes=false&project=ProjAMS&mdb=%2FALL&namespace=aios"
        );
        // 清理只有这一条路由，不像 generate 还有旧名可退：字符串常量只许出现一次。
        // 文档注释可以点名同一条路径，不计入。
        let source = include_str!("model_update_api.rs")
            .split_once("#[cfg(test)]")
            .expect("tests follow")
            .0;
        assert_eq!(
            source.matches("\"/api/v1/model/subtree\"").count(),
            1,
            "{source}"
        );
    }

    /// 整库清理的请求行：`confirm` 等于路径 dbnum，身份三件套转义，「一并删除网格文件」
    /// 那一格随行（勾没勾是两个不同的请求行，不许省略）。`ref0s` 缺席与空数组不是一回事。
    #[test]
    fn dbnum_model_cleanup_confirms_the_path_dbnum_and_keeps_absent_ref0s() {
        assert_eq!(
            dbnum_model_path(8000, true, "ProjAMS", "/ALL", "aios"),
            "/api/v1/dbnums/8000/model?confirm=8000&purge_meshes=true&project=ProjAMS&mdb=%2FALL&namespace=aios"
        );
        assert_eq!(
            dbnum_model_path(8000, false, "ProjAMS", "/ALL", "aios"),
            "/api/v1/dbnums/8000/model?confirm=8000&purge_meshes=false&project=ProjAMS&mdb=%2FALL&namespace=aios"
        );
        let absent: DbnumModelCleanupReceipt = serde_json::from_str(
            r#"{"dbnum":8000,"scope":"model_face","status":"deleted","range_statements":3,"elapsed_ms":12}"#,
        )
        .unwrap();
        assert!(absent.ref0s.is_none(), "缺席不能当成空数组");
        assert!(
            absent.mesh_files_removed.is_none(),
            "没勾那一格时服务端不给网格账，不能当成「删了 0 个」"
        );
        let present: DbnumModelCleanupReceipt =
            serde_json::from_str(r#"{"dbnum":8000,"ref0s":[24381,31909]}"#).unwrap();
        assert_eq!(present.ref0s, Some(vec![24381, 31909]));
        // 回执给的其实是字符串（spec §4.5.1D 的例子就是 `["24381"]`，服务端那张表的主键
        // 是字符串前缀），而 `/dbnums` 行上的同名字段是整数。两个形状都要收下——此前这里
        // 只认整数，整库清理的回执一到就整条解析失败（`invalid type: string "15544",
        // expected u32`），而按钮一直是灰的，所以从没被撞见过。
        let wire: DbnumModelCleanupReceipt =
            serde_json::from_str(r#"{"dbnum":7352,"ref0s":["15544","23736"]}"#).unwrap();
        assert_eq!(wire.ref0s, Some(vec![15544, 23736]), "回执的字符串形状");
        // 认不出的那一项整项丢掉，不编一个 0——编 0 会去卸 `0/0` 那个不存在的范围。
        let mixed: DbnumModelCleanupReceipt =
            serde_json::from_str(r#"{"dbnum":8000,"ref0s":["24381","",null,"x",31909]}"#).unwrap();
        assert_eq!(mixed.ref0s, Some(vec![24381, 31909]));
        let empty: DbnumModelCleanupReceipt =
            serde_json::from_str(r#"{"dbnum":8000,"ref0s":[]}"#).unwrap();
        assert_eq!(empty.ref0s, Some(vec![]));
        let purged: DbnumModelCleanupReceipt = serde_json::from_str(
            r#"{"dbnum":8000,"ref0s":[],"mesh_files_removed":389,"mesh_files_absent":0,"mesh_files_failed":0}"#,
        )
        .unwrap();
        assert_eq!(purged.mesh_files_removed, Some(389));
        assert_eq!(
            mesh_purge_note(
                purged.mesh_files_removed,
                purged.mesh_files_absent,
                purged.mesh_files_failed
            ),
            "；一并删除网格文件 389 个",
            "两条清理路径共用同一句网格账"
        );
        assert_eq!(
            mesh_purge_note(Some(3), Some(2), Some(1)),
            "；一并删除网格文件 3 个（另 2 个本来就不在盘上），1 个删失败"
        );
        assert_eq!(
            mesh_purge_note(None, None, None),
            "",
            "没勾这一格时不留标点"
        );
    }

    /// 库级预检查要两本账合起来看：服务重启之后进程那本从零记起（`ready_total = 0`），模型其实都在，
    /// 落盘那本（`durable_ready_total`）说得清。只读前一格就会把现成的模型当成没生成过。
    #[test]
    fn a_restarted_service_still_reports_the_models_it_has_on_disk() {
        let roots = |body: &str| serde_json::from_str::<DbnumModelRoots>(body).unwrap();
        // 接口文档 §4.5.1C 的例子：刚重启过的服务，进程投影是空的，落盘的账说 2720 根都在。
        let restarted = roots(
            r#"{"source":"direct","task_id":null,"dbnum":7997,"source_sesno":264,"total":2720,
                "ready_total":0,"ready_source":"process_projection","durable_ready_total":2720,
                "only_ready":false,"roots":[]}"#,
        );
        assert_eq!(
            (restarted.ready_total, restarted.durable_ready_total),
            (0, Some(2720))
        );
        assert!(restarted.has_model(), "重启不等于没有模型");

        assert!(
            !roots(r#"{"total":12,"ready_total":0,"durable_ready_total":0}"#).has_model(),
            "两本账都说没有，才是真没有"
        );
        assert!(roots(r#"{"ready_total":3,"durable_ready_total":0}"#).has_model());

        // 没有落盘那一格的回包（老服务端不给；带 `task_id` 的任务快照给的是 null）：只能按进程那本认。
        let old = roots(r#"{"total":12,"ready_total":0}"#);
        assert_eq!(old.durable_ready_total, None, "没说不能读成 0");
        assert!(!old.has_model());
        let task = roots(r#"{"ready_total":5,"durable_ready_total":null}"#);
        assert_eq!(task.durable_ready_total, None);
        assert!(task.has_model());
    }

    /// generate 的四档状态对界面是四件不同的事，压成布尔就分不出「重做过了」与
    /// 「凭证当前直接命中」。
    #[test]
    fn generate_status_keeps_the_four_outcomes_apart() {
        assert_eq!(generate_status("generated"), GenerateStatus::Generated);
        assert_eq!(
            generate_status("already_available"),
            GenerateStatus::AlreadyAvailable
        );
        assert_eq!(
            generate_status("no_renderable_geometry"),
            GenerateStatus::NoRenderableGeometry
        );
        // 服务端换名字不许静默当成成功的那一档：它要能在日志里被点名。
        assert_eq!(generate_status("brand_new_state"), GenerateStatus::Unknown);
    }

    /// 分组的生成回执（分组计划 G2）带 `scope_kind = "group"` 与 `unresolved_count`：记成分组
    /// 范围、原样收下解析不出的成员数，界面据此说「分组为空或成员不可解析」。普通节点与
    /// 老服务端没有这两格——反序列化不许因此失败，缺席就是非分组、0。
    #[test]
    fn a_group_generate_reply_is_marked_with_its_unresolved_members() {
        let group: GenerateBody = serde_json::from_str(
            r#"{
                "requested_refno": "24381/200001",
                "generation_root": "24381/200001",
                "generation_root_noun": "GPSET",
                "status": "no_renderable_geometry",
                "model_available": false,
                "generation_root_count": 0,
                "generation_roots": [],
                "cached_root_count": 0,
                "generated_root_count": 0,
                "failed_root_count": 0,
                "failed_roots": [],
                "dbnum": null,
                "model_source": null,
                "model_source_reason": null,
                "durable": false,
                "scope_kind": "group",
                "scope_refnos": [],
                "unresolved_count": 2,
                "routes": [],
                "publication_status": "empty"
            }"#,
        )
        .unwrap();
        let reply = group.into_reply(false);
        assert_eq!(reply.status, GenerateStatus::NoRenderableGeometry);
        assert!(reply.group_scope);
        assert_eq!(reply.unresolved_count, 2);
        assert_eq!(reply.generation_root_count, 0);
        assert!(reply.model_source.is_none());

        let plain: GenerateBody = serde_json::from_str(
            r#"{"status": "generated", "generation_root": "24381/100677", "generation_root_count": 3}"#,
        )
        .unwrap();
        let reply = plain.into_reply(true);
        assert!(!reply.group_scope);
        assert_eq!(reply.unresolved_count, 0);
        assert!(reply.legacy_endpoint);
    }

    /// 解析视图的回执带 `view: "resolved"`；老服务端不认 `resolved`，回执里没有这一格
    /// （分组计划 §2.6）——反序列化不许因此失败，缺席就是 `None`。
    #[test]
    fn resolved_tree_reply_reads_the_view_and_tolerates_its_absence() {
        let new: ResolvedTreeReply = serde_json::from_value(serde_json::json!({
            "source": "direct", "view": "resolved", "nodes": [],
        }))
        .unwrap();
        assert_eq!(new.view.as_deref(), Some("resolved"));
        let old: ResolvedTreeReply =
            serde_json::from_value(serde_json::json!({"source": "direct", "nodes": []})).unwrap();
        assert_eq!(old.view, None);
    }

    /// `/tree/children?resolved=1` 的规则成员行：`via: null`、`secondary: true`、`rule: true`。
    /// 与 GPITEM 解析成员（`via` 有值、`rule: false`）必须能区分——这是分组规则 G3 的契约形状
    /// （gen-model `handlers.rs::resolved_children_body`）。回执形状取自 gen-model 契约快照
    /// `tests/fixtures/group-contract/tree-children-resolved-gpset-rules.json` 的规则成员行。
    ///
    /// `mod_cnt` 与 `status_code` 必须显式给 `null`：`EleTreeNode` 这两格没有 `#[serde(default)]`，
    /// 缺失会报 `missing field`。
    #[test]
    fn a_rule_member_row_carries_rule_without_via() {
        let reply: ResolvedTreeReply = serde_json::from_value(serde_json::json!({
            "source": "direct",
            "parent": "2/11",
            "view": "resolved",
            "nodes": [{
                "refno": "1_3", "noun": "ZONE", "name": "/ZONE-PIPING-AREA01",
                "owner": "1_2", "order": 0, "children_count": 0,
                "op": 0,
                "mod_cnt": null,
                "children_updated": null,
                "status_code": null,
                "dbnum": 7001,
                "via": null, "secondary": true, "rule": true
            }]
        }))
        .unwrap();
        let level = reply.into_level().unwrap();
        let link = level.links[0].expect("规则成员也是一条二级成员");
        assert!(link.rule, "rule 必须从回执传到 TreeGroupLink");
        assert!(link.secondary, "规则成员同时是二级成员");
        assert_eq!(link.via, None, "规则成员没有经由的 GPITEM");
        assert!(!level.stored_view);
    }

    /// GPITEM 解析成员行：`via` 有值、`secondary: true`、`rule: false`。不能因为本次改动被
    /// 误判成规则成员。
    #[test]
    fn a_gpref_member_row_stays_a_plain_secondary_link() {
        let reply: ResolvedTreeReply = serde_json::from_value(serde_json::json!({
            "source": "direct",
            "parent": "2/11",
            "view": "resolved",
            "nodes": [{
                "refno": "1_4", "noun": "BRAN", "name": "/PIPE-100/B1",
                "owner": "1_3", "order": 0, "children_count": 1,
                "op": 0,
                "mod_cnt": null,
                "children_updated": null,
                "status_code": null,
                "dbnum": 7001,
                "via": "1_9", "secondary": true, "rule": false
            }]
        }))
        .unwrap();
        let level = reply.into_level().unwrap();
        let link = level.links[0].expect("GPITEM 成员是一条二级成员");
        assert!(!link.rule, "`rule: false` 不能被当成规则成员");
        assert!(link.secondary);
        assert_eq!(link.via, Some(aios_core::RefU64((1 << 32) | 9)));
    }

    /// 老服务端（分组解析之前的那一档）行里没有 `rule`：缺席就是 `false`，不报错。
    #[test]
    fn a_row_without_rule_defaults_to_a_plain_member() {
        let reply: ResolvedTreeReply = serde_json::from_value(serde_json::json!({
            "source": "direct",
            "parent": "2/11",
            "view": "resolved",
            "nodes": [{
                "refno": "1_4", "noun": "BRAN", "name": "/PIPE-100/B1",
                "owner": "1_3", "order": 0, "children_count": 1,
                "op": 0,
                "mod_cnt": null,
                "children_updated": null,
                "status_code": null,
                "dbnum": 7001,
                "via": "1_9", "secondary": true
            }]
        }))
        .unwrap();
        let link = reply.into_level().unwrap().links[0].expect("成员行");
        assert!(!link.rule);
    }

    /// 分组的记录由服务端按成员展开（分组计划 D4-a）：跨库时 `source` 是 `mixed`、`dbnum`
    /// 为空，外加 `expanded_from_group` / `scope_refnos` / `unresolved_count` / `routes`。
    /// 这一页照样解得出、落进「没给 dbnum」那一桶、不参与混源判定——客户端不必认分组。
    #[test]
    fn a_group_records_page_is_read_like_any_other_page() {
        let page: ModelRecordsPage = serde_json::from_value(serde_json::json!({
            "source": "mixed",
            "dbnum": null,
            "model_source": null,
            "items": [],
            "total": 0,
            "truncated": false,
            "next_cursor": null,
            "generation_root": "9304/1",
            "expanded_from_group": true,
            "scope_refnos": ["7997/5", "8001/3"],
            "unresolved_count": 1,
            "routes": [
                {"dbnum": 7997, "source": "model-database"},
                {"dbnum": 8001, "source": "model-memory"}
            ],
        }))
        .unwrap();
        assert_eq!(page.scope(), model_record_union::RecordScope::legacy());
        let mut union = model_record_union::ModelRecordUnion::default();
        union
            .extend_scope(
                model_record_union::RecordScope {
                    dbnum: Some(7997),
                    source: ModelSource::from_records_label("model-database"),
                },
                Vec::new(),
            )
            .unwrap();
        union.extend_scope(page.scope(), page.items).unwrap();
    }

    /// gen-model 分组契约快照里的字段名，照抄自 `gen-model/tests/fixtures/group-contract/` 下的
    /// `tree-children-resolved-gpset.json`、`tree-ancestors-secondary-parents.json`、
    /// `model-generate-gpset.json`、`model-records-gpset.json`（不跨仓读文件）。gen-model 改了回执字段
    /// 会连基准一起重写，这几张清单跟着改。
    mod gen_model_group_contract {
        pub const CHILDREN_RESOLVED: &[&str] = &["source", "parent", "view", "nodes", "unresolved"];
        pub const CHILDREN_RESOLVED_ROW: &[&str] = &[
            "refno",
            "noun",
            "name",
            "owner",
            "order",
            "children_count",
            "op",
            "mod_cnt",
            "children_updated",
            "status_code",
            "dbnum",
            "via",
            "secondary",
            "rule",
        ];
        pub const ANCESTORS: &[&str] = &["source", "refnos", "secondary_parents"];
        pub const GENERATE: &[&str] = &[
            "requested_refno",
            "generation_root",
            "generation_root_noun",
            "status",
            "model_available",
            "model_instance_count",
            "generated_instance_count",
            "generation_root_count",
            "generation_roots",
            "cached_root_count",
            "generated_root_count",
            "failed_root_count",
            "failed_roots",
            "dbnum",
            "model_source",
            "model_source_reason",
            "durable",
            "scope_kind",
            "scope_refnos",
            "unresolved_count",
            "routes",
            "publication_status",
        ];
        pub const RECORDS: &[&str] = &[
            "source",
            "dbnum",
            "model_source",
            "model_source_reason",
            "durable",
            "complete",
            "incomplete_roots",
            "durable_fallback_roots",
            "snapshot_epoch",
            "session_vector",
            "items",
            "total",
            "truncated",
            "next_cursor",
            "generation_root",
            "expanded_from_group",
            "scope_refnos",
            "unresolved_count",
            "routes",
        ];
    }

    /// DTO 去回执里找的键：serde 反序列化结构体时交给 Deserializer 的字段表（derive 生成的
    /// `FIELDS`）。带 `#[serde(flatten)]` 的结构体走 map、不报字段表。
    fn dto_fields<T: serde::de::DeserializeOwned>() -> Vec<&'static str> {
        use serde::de::{Error as _, Visitor, value::Error};

        struct Probe(Vec<&'static str>);
        impl<'de> serde::Deserializer<'de> for &mut Probe {
            type Error = Error;
            fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
                Err(Error::custom("不是结构体"))
            }
            fn deserialize_struct<V: Visitor<'de>>(
                self,
                _: &'static str,
                fields: &'static [&'static str],
                _: V,
            ) -> Result<V::Value, Error> {
                self.0.extend_from_slice(fields);
                Err(Error::custom("只要字段表"))
            }
            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf
                option unit unit_struct newtype_struct seq tuple tuple_struct map enum
                identifier ignored_any
            }
        }
        let mut probe = Probe(Vec::new());
        let _ = T::deserialize(&mut probe);
        let name = std::any::type_name::<T>();
        assert!(!probe.0.is_empty(), "{name} 没报字段表");
        probe.0
    }

    /// 分组契约：plant-ui 的分组 DTO 去回执里找的键都得在 gen-model 的基准里——不在，就是后端改了名
    /// 或删了、这边静默落成默认值。前端不读的字段不管。`absent` 是读了、gen-model 这一版却不发的键，
    /// 它们一旦出现在基准里就该从 `absent` 拿掉。
    #[test]
    fn group_dtos_read_only_fields_the_gen_model_snapshots_carry() {
        use self::gen_model_group_contract as gen_model;

        fn assert_reads(what: &str, reads: &[&str], sent: &[&str], absent: &[&str]) {
            for key in absent {
                assert!(!sent.contains(key), "{what}：gen-model 已经发 `{key}` 了");
            }
            let stray: Vec<&str> = reads
                .iter()
                .copied()
                .filter(|key| !sent.contains(key) && !absent.contains(key))
                .collect();
            assert!(
                stray.is_empty(),
                "{what}：plant-ui 读的 {stray:?} 不在 gen-model 的基准里"
            );
        }

        assert_reads(
            "/tree/children?resolved=1",
            &dto_fields::<ResolvedTreeReply>(),
            gen_model::CHILDREN_RESOLVED,
            &[],
        );
        // 行 = flatten 进来的 EleTreeNode + 分组成员才带的 via / secondary / rule。ResolvedTreeRow 走 map、
        // 拿不到字段表，这几格由 main.rs 的坏槽链路用例按 gen-model 的形状读实。`short_name`：
        // gen-model 这一版的树节点不发（old-aios-core 的 EleTreeNode 没有这一格），无名元素的短名由
        // `fill_legacy_default_names` 补。
        //
        // `rule` 必须列在这里：它在 `CHILDREN_RESOLVED_ROW` 里（gen-model 已经发了），但
        // `assert_reads` 的两条检查都不覆盖「发了、没人读」这一格——漏读它不报错，将来后端删掉
        // 这个键也不会红。列进来之后，`rule` 若从基准里消失，第 ② 条会报「读了不存在的键」。
        let mut row = dto_fields::<aios_core::pdms_types::EleTreeNode>();
        row.extend(["via", "secondary", "rule"]);
        assert_reads(
            "/tree/children?resolved=1 的行",
            &row,
            gen_model::CHILDREN_RESOLVED_ROW,
            &["short_name"],
        );
        assert_reads(
            "/tree/ancestors",
            &dto_fields::<TreeAncestorsReply>(),
            gen_model::ANCESTORS,
            &[],
        );
        assert_reads(
            "/model/generate",
            &dto_fields::<GenerateBody>(),
            gen_model::GENERATE,
            &[],
        );
        assert_reads(
            "/model/records",
            &dto_fields::<ModelRecordsPage>(),
            gen_model::RECORDS,
            &["model_sessions"],
        );
    }

    /// ADR-0030 实施约束 6：源码里不再有 ensure——`ensure_model` / `EnsureReply` / `EnsureStatus` 一个不留，
    /// `/api/v1/model/ensure` 只允许出现在 [`generate_model`] 的 404 回退分支（那一个常量）里。
    /// 新名 `/api/v1/model/generate` 也只有那一个常量在打，显示路径（`data.rs` / `main.rs`）谁都不打。
    #[test]
    fn no_ensure_left_outside_the_fallback() {
        // 只看非测试部分：测试自己要写这些字面值当禁单。第一处 `mod tests {` 就是测试模块的头
        // （`rfind` 会撞上本测试里的这个字面值）。
        fn non_test(source: &str) -> &str {
            source
                .find("mod tests {")
                .map_or(source, |at| &source[..at])
        }
        let api_body = non_test(include_str!("model_update_api.rs"));
        assert_eq!(
            api_body.matches("\"/api/v1/model/ensure\"").count(),
            1,
            "旧路径只许在 LEGACY_GENERATE_PATH 那一个常量里出现"
        );
        assert_eq!(api_body.matches("\"/api/v1/model/generate\"").count(), 1);
        let fallback = api_body
            .split_once("match post(base, GENERATE_PATH, body.clone(), timeout).await {")
            .expect("先打新名")
            .1;
        assert!(
            fallback.contains("Err(error) if endpoint_missing(&error) =>")
                && fallback.contains("LEGACY_GENERATE_PATH"),
            "404 / 405 才退回旧名，同一请求体"
        );
        for (name, source) in [
            ("model_update_api.rs", api_body),
            ("data.rs", non_test(include_str!("data.rs"))),
            ("main.rs", non_test(include_str!("main.rs"))),
            ("sim.rs", non_test(include_str!("sim.rs"))),
            (
                "read_face/mod.rs",
                non_test(include_str!("read_face/mod.rs")),
            ),
            (
                "read_face/service.rs",
                non_test(include_str!("read_face/service.rs")),
            ),
            (
                "read_face/store.rs",
                non_test(include_str!("read_face/store.rs")),
            ),
        ] {
            for forbidden in [
                "ensure_model",
                "EnsureReply",
                "EnsureStatus",
                "ensure_status",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "{name} 还在说 ensure：{forbidden}"
                );
            }
            if name != "model_update_api.rs" {
                assert!(
                    !source.contains("/api/v1/model/ensure")
                        && !source.contains("/api/v1/model/generate"),
                    "{name} 不许直接打生成接口的路径"
                );
            }
        }
    }

    /// 欠账端点的三种答案要分得开：取到了、**服务端没有这一档**、暂时取不到。
    ///
    /// 只有 404 / 405 / `not_found` 算第二种——那是 gen-model 2026-09-08 起模型工作
    /// 内联进 dbnum 任务、欠账表退役之后的常态，答案是可信的空，界面整段不画。
    /// 超时与 500 是第三种：沿用上一份快照，不许冒充「欠账清零」。
    #[test]
    fn only_a_missing_endpoint_counts_as_the_owed_table_being_gone() {
        let api =
            |code: &str, message: &str| anyhow::Error::new(ApiError(Failure::new(code, message)));
        assert!(pending_endpoint_retired(&api("not_found", "no such route")));
        assert!(pending_endpoint_retired(&api(
            "internal",
            "HTTP 404: unknown path"
        )));
        assert!(pending_endpoint_retired(&api(
            "internal",
            "HTTP 405: method not allowed"
        )));
        assert!(!pending_endpoint_retired(&api(
            "timeout",
            "io: Connection refused"
        )));
        assert!(!pending_endpoint_retired(&api(
            "internal",
            "HTTP 500: boom"
        )));
        assert!(!pending_endpoint_retired(&anyhow::anyhow!("解析响应失败")));
    }

    /// 「没有路由」按结构判（spec 045 FR-104）：404 / 405 且包体不是错误包封 → `route_missing`；带包封的
    /// 404 仍是 `not_found`（处理器说没有这个对象）。两者在 [`endpoint_missing`] 眼里的结果都不变。
    #[test]
    fn a_missing_route_is_told_apart_from_a_missing_element() {
        let bare = error_packet(404, "");
        assert_eq!(bare.code, ROUTE_MISSING);
        assert!(bare.message.starts_with("HTTP 404"), "{}", bare.message);
        assert_eq!(error_packet(405, "Method Not Allowed").code, ROUTE_MISSING);

        let enveloped = error_packet(
            404,
            r#"{"code":"not_found","message":"元素 24381/140525 不存在"}"#,
        );
        assert_eq!(enveloped.code, "not_found");

        let wrap = |failure: Failure| anyhow::Error::new(ApiError(failure));
        assert!(endpoint_missing(&wrap(error_packet(404, ""))));
        assert!(endpoint_missing(&wrap(error_packet(405, ""))));
        assert!(endpoint_missing(&wrap(enveloped)));
        assert!(!endpoint_missing(&wrap(error_packet(500, ""))));
    }

    /// 子串判法不许回来：refno 里碰巧带 `405` 的错误（如 24381/140525）不该被认成「服务端不支持」。
    #[test]
    fn route_detection_never_matches_message_substrings() {
        let source = include_str!("model_update_api.rs");
        let api = &source[..source.find("mod tests {").expect("测试模块")];
        assert!(
            !api.contains(".contains(\"405\")"),
            "按 code 判，不按 message 子串判"
        );
    }

    /// Spec 041 的前置系统库一格：服务端给 `[{dbnum, task_id}]`，按库号数组直解会让整块「数据」解不动
    /// ——带出系统库的那一次预检就整个失败。两种形状都要认，缺席照旧是空。
    #[test]
    fn data_ingest_prerequisites_parse_in_the_server_shape() {
        let block: NodeDataIngestBlock = serde_json::from_str(
            r#"{"enabled": true, "libraries": [{
                "dbnum": 7997, "action": "would_enqueue", "intent": "first_import", "task_id": null,
                "prerequisites": [{"dbnum": 7001, "task_id": "t-1"}, {"dbnum": 7002, "task_id": "t-2"}],
                "message": "可以先解析保存"}]}"#,
        )
        .unwrap();
        assert_eq!(block.libraries[0].prerequisites, vec![7001, 7002]);
        let bare: NodeDataIngestLib =
            serde_json::from_str(r#"{"dbnum": 1, "prerequisites": [3, 4]}"#).unwrap();
        assert_eq!(bare.prerequisites, vec![3, 4]);
        let absent: NodeDataIngestLib = serde_json::from_str(r#"{"dbnum": 1}"#).unwrap();
        assert!(absent.prerequisites.is_empty());
    }

    /// 提资前检查与生成预检打的是同一条请求行：节点转义，身份三件套只带非空的。
    #[test]
    fn node_model_status_query_escapes_the_refno_and_skips_empty_identity() {
        assert_eq!(
            node_model_status_query("24381/535", "ProjAMS", "/ALL", "aios"),
            "/api/v1/node/model-status?refno=24381%2F535&project=ProjAMS&mdb=%2FALL&namespace=aios"
        );
        assert_eq!(
            node_model_status_query("24381_535", "", "", ""),
            "/api/v1/node/model-status?refno=24381_535"
        );
    }

    /// 连不上、超时、握手不成对用的人是同一件事：服务够不着，没有任何数据被改动，
    /// 直接重试即可。统一归 `timeout`，界面才给得出「可以直接重试」那句话。
    #[test]
    fn transport_failures_are_all_timeouts() {
        let failure = failure_of(&transport("Connection refused (os error 10061)".into()));
        assert_eq!(failure.form(), FailForm::Timeout);
        assert!(
            failure.message.contains("Connection refused"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn decodes_preview_payload_and_enqueue_receipt() {
        let preview: Preview = serde_json::from_str(
            r#"{
                "project":"ProjAMS",
                "mdb":"/ALL",
                "dbnums":[{
                    "dbnum":7997,
                    "db_type":"DESI",
                    "file_name":"des000.db",
                    "file_path":"C:/project/des000.db",
                    "applied_sesno":41,
                    "file_latest_sesno":42,
                    "sessions":[{"sesno":42,"added":1,"modified":2,"deleted":0}],
                    "net_added":1,
                    "net_modified":2,
                    "net_deleted":0,
                    "model_affecting":3,
                    "units":[],
                    "zones":[{"zone_refno":"24384/1","name":"/ZONE","units":[{
                        "root_refno":"24384/12","noun":"BRAN","name":"/PIPE"
                    }]}],
                    "no_generation":0,
                    "blocked":false,
                    "anomaly":null,
                    "initialization_required":false
                },{
                    "dbnum":7015,
                    "db_type":"DESI",
                    "file_name":"",
                    "file_path":"",
                    "applied_sesno":0,
                    "file_latest_sesno":0,
                    "sessions":[],
                    "net_added":0,
                    "net_modified":0,
                    "net_deleted":0,
                    "model_affecting":0,
                    "units":[],
                    "no_generation":0,
                    "blocked":false,
                    "anomaly":null,
                    "initialization_required":true,
                    "not_in_project":true
                }],
                "pending_model_retries":[],
                "warnings":[],
                "up_to_date":false
            }"#,
        )
        .unwrap();
        assert_eq!(preview.dbnums[0].zones[0].units[0].noun, "BRAN");
        // 范围口径那两个字段：它们都带 `serde(default)`，服务端换个名字不会报错、
        // 只会静默给假值，所以这里断的是「真解出来了」而不是「解得动」。
        assert_eq!(preview.mdb, "/ALL");
        assert!(preview.dbnums[1].not_in_project);
        // 够不着的库带着 `initialization_required`——`not_in_project` 一旦没解出来，
        // 它立刻变成一个「需初始化 · 会执行」的批次。这条断言守的就是那一步。
        assert!(!preview.dbnums[1].will_run());

        assert!(serde_json::from_str::<Preview>("{}").is_err());
        // 入队回执与预览不同：**空回执是合法的**——一次扫描完全可能一行都不用排
        // （都并进了既有排队行，或者水位本来就最新），那不是契约缺字段。
        let idle = serde_json::from_str::<Enqueued>("{}").expect("空回执合法");
        assert!(idle.enqueued.is_empty());
    }

    /// 2026-09-20 之前的模型服务给无名元素的 `name` 是 noun 本身、不带 `short_name`，
    /// 树上那一行就只剩一个 `SITE`。客户端照 E3D 的规矩补短名：序号按属主分开数、只数
    /// 同名词、有名字的兄弟也占号；名词印全词（`ELBO` → `ELBOW`）。
    #[test]
    fn a_legacy_service_gets_e3d_short_names_for_unnamed_nodes() {
        let mut roots: TreeNodesReply = serde_json::from_str(
            r#"{"source":"direct","nodes":[
                {"refno":"24381_2","noun":"SITE","name":"/1RB-CIVI","owner":"24381_1","children_count":3,"dbnum":7997},
                {"refno":"24381_5","noun":"SITE","name":"SITE","owner":"24381_1","children_count":1,"dbnum":7997},
                {"refno":"14195_2","noun":"SITE","name":"SITE","owner":"14195_1","children_count":1,"dbnum":6003},
                {"refno":"24381_9","noun":"SITE","name":"SITE","owner":"24381_1","children_count":0,"dbnum":7997}
            ]}"#,
        )
        .unwrap();
        fill_legacy_default_names(&mut roots.nodes);
        let names: Vec<(&str, Option<&str>)> = roots
            .nodes
            .iter()
            .map(|node| (node.name.as_str(), node.short_name.as_deref()))
            .collect();
        // 一个 WORLD 一套序号：6003 那只是它自己 WORLD 下的第一个，不接着 7997 往下数。
        // 根层短名就是全名（WORLD 不进名字），两格相同。
        assert_eq!(
            names,
            [
                ("/1RB-CIVI", None),
                ("SITE 2", Some("SITE 2")),
                ("SITE 1", Some("SITE 1")),
                ("SITE 3", Some("SITE 3")),
            ]
        );

        let mut children: TreeNodesReply = serde_json::from_str(
            r#"{"source":"direct","parent":"24383_73930","nodes":[
                {"refno":"24383_73931","noun":"ATTA","name":"/1RCV-ATTA-1","owner":"24383_73930","children_count":0},
                {"refno":"24383_73932","noun":"ELBO","name":"ELBO","owner":"24383_73930","children_count":0},
                {"refno":"24383_73933","noun":"ATTA","name":"ATTA","owner":"24383_73930","children_count":0},
                {"refno":"24383_73934","noun":"WELD","name":"","owner":"24383_73930","children_count":0},
                {"refno":"24383_73935","noun":"ELBO","name":"ELBO","owner":"24383_73930","children_count":0}
            ]}"#,
        )
        .unwrap();
        fill_legacy_default_names(&mut children.nodes);
        let names: Vec<&str> = children
            .nodes
            .iter()
            .map(|node| node.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "/1RCV-ATTA-1",
                "ELBOW 1",
                "ATTACHMENT 2",
                "WELD 1",
                "ELBOW 2"
            ]
        );
    }

    /// 新服务端每个节点都带 `short_name`（有名的与 `name` 相同）：一格都不动，
    /// 整条 `FLNM` 原样留给「显示全称」和悬停。
    #[test]
    fn a_current_service_keeps_its_own_names() {
        let mut reply: TreeNodesReply = serde_json::from_str(
            r#"{"source":"direct","nodes":[
                {"refno":"24381_7","noun":"ZONE","name":"ZONE 4 of SITE 2","short_name":"ZONE 4","stored_name":null,"owner":"24381_5","children_count":2,"dbnum":7997},
                {"refno":"24381_8","noun":"ZONE","name":"/Z-A","short_name":"/Z-A","stored_name":"/Z-A","owner":"24381_5","children_count":0,"dbnum":7997}
            ]}"#,
        )
        .unwrap();
        fill_legacy_default_names(&mut reply.nodes);
        assert_eq!(reply.nodes[0].name, "ZONE 4 of SITE 2");
        assert_eq!(reply.nodes[0].short_name.as_deref(), Some("ZONE 4"));
        assert_eq!(reply.nodes[1].name, "/Z-A");
        assert_eq!(reply.nodes[1].short_name.as_deref(), Some("/Z-A"));
    }

    /// 模型更新面板的 SITE 名与树上那一行过同一道补名。说不出库号的（老服务端不注、
    /// 新服务端给 `null`）只是那一行不收——`null` 不许让整份根层回执解不动。
    #[test]
    fn root_dbs_share_the_tree_names_and_skip_unknown_databases() {
        let reply: TreeRootDbReply = serde_json::from_str(
            r#"{"source":"direct","nodes":[
                {"refno":"24381_2","noun":"SITE","name":"/1RB-CIVI","owner":"24381_1","children_count":3,"dbnum":7997},
                {"refno":"24381_5","noun":"SITE","name":"SITE","owner":"24381_1","children_count":1,"dbnum":7997},
                {"refno":"9304_2","noun":"SITE","name":"/1RS-CIVI","owner":"9304_1","children_count":1,"dbnum":null},
                {"refno":"15201_535","noun":"SITE","name":"SITE","owner":"15201_1","children_count":1}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            root_dbs(reply.nodes),
            [
                (7997, "/1RB-CIVI".to_string()),
                (7997, "SITE 2".to_string())
            ]
        );
    }

    #[test]
    fn append_and_validate_tree_source_match_direct_and_db() {
        use plant_ui::settings::TreeSourceKind;

        assert_eq!(
            append_tree_source("/api/v1/tree/roots", TreeSourceKind::Direct),
            "/api/v1/tree/roots"
        );
        assert_eq!(
            append_tree_source("/api/v1/tree/roots", TreeSourceKind::Db),
            "/api/v1/tree/roots?source=db"
        );
        assert_eq!(
            append_tree_source("/api/v1/tree/children?refno=1/2", TreeSourceKind::Db),
            "/api/v1/tree/children?refno=1/2&source=db"
        );
        assert!(validate_tree_source("direct", TreeSourceKind::Direct).is_ok());
        assert!(validate_tree_source("db", TreeSourceKind::Db).is_ok());
        assert!(validate_tree_source("direct", TreeSourceKind::Db).is_err());
        assert!(validate_tree_source("db", TreeSourceKind::Direct).is_err());
    }

    #[test]
    fn decode_pml1_lines_parses_8_byte_aligned_stream_and_rejects_corruption() {
        let root_str = "251007/12";
        let root_bytes = root_str.as_bytes();
        let padded_root = ceil8(root_bytes.len());
        let pts = [0.0f32, 1.0, 2.0, 100.0, 200.0, 300.0];
        let mut buf = Vec::new();
        buf.extend_from_slice(b"PML1");
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        // group header (40B)
        buf.push(plant_ui::LineKind::Grid.code());
        buf.push(root_bytes.len() as u8);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&31618u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&251007u32.to_le_bytes());
        for v in [0.0f32, 1.0, 2.0, 100.0, 200.0, 300.0] {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        buf.extend_from_slice(root_bytes);
        buf.resize(buf.len() + (padded_root - root_bytes.len()), 0);
        for v in pts {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        buf.extend_from_slice(b"PMLE");
        buf.extend_from_slice(&1u32.to_le_bytes());

        let batches = decode_pml1_lines(&buf).expect("valid PML1");
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].root, RefU64::from_two_nums(251007, 12));
        assert_eq!(batches[0].dbnum, 251007);
        assert_eq!(batches[0].kind, plant_ui::LineKind::Grid);
        assert_eq!(batches[0].entry_count, 31618);
        assert_eq!(batches[0].segment_count, 1);
        assert_eq!(batches[0].points, pts);

        assert!(decode_pml1_lines(b"BAD1").is_err());
        assert!(decode_pml1_lines(&buf[..buf.len() - 4]).is_err());
    }

    #[test]
    #[ignore = "live E2E gate: requires running gen-model AMS (:18122) and APS (:18123) servers"]
    fn live_model_lines_e2e_ams251007_aps250212_ams8000() {
        let ams_url = std::env::var("PLANT_UI_LIVE_AMS_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:18122".into());
        let aps_url = std::env::var("PLANT_UI_LIVE_APS_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:18123".into());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");

        rt.block_on(async {
            // 与应用启动一致，先读取各服务声明的能力，线框取回只查缓存。
            for base in [&ams_url, &aps_url] {
                let health = service_health(base)
                    .await
                    .unwrap_or_else(|err| panic!("读取 {base} 的服务能力失败: {err}"));
                assert_eq!(
                    health.capabilities.model_lines,
                    Some(true),
                    "{base} 未声明支持 model_lines"
                );
            }

            // 1. ams251007 (31,618 REFGLN grid lines)
            let grid_root = RefU64::from_two_nums(2013287551, 1);
            let grid_batches = model_lines(&ams_url, &[grid_root], "", "", "")
                .await
                .expect("live ams251007 model_lines");
            let grid_entries: u32 = grid_batches.iter().map(|b| b.entry_count).sum();
            let grid_segs: u32 = grid_batches.iter().map(|b| b.segment_count).sum();
            assert_eq!(grid_entries, 31618);
            assert_eq!(grid_segs, 31618);
            let grid_merged = plant_ui_view3d::model_lines::merge_batches_by_kind(&grid_batches);
            assert_eq!(grid_merged.len(), 1);
            let grid_mesh = plant_ui_view3d::model_lines::build_model_lines_mesh(
                &grid_merged[&plant_ui::LineKind::Grid],
            )
            .expect("grid LineList mesh");
            assert_eq!(grid_mesh.count_vertices(), 31618 * 2);

            // 2. aps250212 (53 TRNCUR / 4,752 terrain contour segments)
            let trn_root = RefU64::from_two_nums(2013286756, 1);
            let trn_batches = model_lines(&aps_url, &[trn_root], "", "", "")
                .await
                .expect("live aps250212 model_lines");
            let trn_entries: u32 = trn_batches.iter().map(|b| b.entry_count).sum();
            let trn_segs: u32 = trn_batches.iter().map(|b| b.segment_count).sum();
            assert_eq!(trn_entries, 53);
            assert_eq!(trn_segs, 4752);
            let trn_merged = plant_ui_view3d::model_lines::merge_batches_by_kind(&trn_batches);
            assert_eq!(trn_merged.len(), 1);
            let trn_mesh = plant_ui_view3d::model_lines::build_model_lines_mesh(
                &trn_merged[&plant_ui::LineKind::Terrain],
            )
            .expect("terrain LineList mesh");
            assert_eq!(trn_mesh.count_vertices(), 4752 * 2);

            // 3. ams8000 /1RX03-PIPEBJ (889 entries / 1,667 segments across Node + Centreline)
            let pipe_root = RefU64::from_two_nums(24384, 46);
            let pipe_batches = model_lines(&ams_url, &[pipe_root], "", "", "")
                .await
                .expect("live ams8000 model_lines");
            let pipe_entries: u32 = pipe_batches.iter().map(|b| b.entry_count).sum();
            let pipe_segs: u32 = pipe_batches.iter().map(|b| b.segment_count).sum();
            assert_eq!(pipe_entries, 889);
            assert_eq!(pipe_segs, 1667);
            let pipe_merged = plant_ui_view3d::model_lines::merge_batches_by_kind(&pipe_batches);
            assert_eq!(pipe_merged.len(), 2);
            let total_pipe_verts: usize = pipe_merged
                .values()
                .map(|pts| {
                    plant_ui_view3d::model_lines::build_model_lines_mesh(pts)
                        .expect("pipe LineList mesh")
                        .count_vertices()
                })
                .sum();
            assert_eq!(total_pipe_verts, 1667 * 2);

            eprintln!(
                "[plant-ui live e2e] PASS: ams251007=31618 segs (1 LineList mesh, {} verts), aps250212=53/4752 segs (1 LineList mesh, {} verts), ams8000=889/1667 segs (2 LineList meshes, {} verts)",
                grid_mesh.count_vertices(),
                trn_mesh.count_vertices(),
                total_pipe_verts
            );
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn poll_queue_stops_requesting_retired_pending_units_when_skipped() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = format!("http://{}", listener.local_addr().expect("local addr"));
        let pending_hits = Arc::new(AtomicUsize::new(0));
        let hits = Arc::clone(&pending_hits);
        let status_hits = Arc::new(AtomicUsize::new(0));
        let status_count = Arc::clone(&status_hits);

        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("");
                if matches!(path, "/api/v1/health" | "/api/v1/dbnums") {
                    status_count.fetch_add(1, Ordering::SeqCst);
                }
                let (status, body) = if path.starts_with("/api/v1/update/pending-units") {
                    hits.fetch_add(1, Ordering::SeqCst);
                    ("404 Not Found", r#"{"error":"retired"}"#)
                } else if path.starts_with("/api/v1/queue") {
                    ("200 OK", r#"{"rows":[],"paused":false}"#)
                } else if path.starts_with("/api/v1/tasks") {
                    ("200 OK", r#"{"tasks":[],"has_more":false}"#)
                } else if path.starts_with("/api/v1/dbnums") {
                    ("200 OK", r#"{"dbnums":[]}"#)
                } else {
                    ("404 Not Found", r#"{}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt");
        rt.block_on(async {
            let first = poll_queue(&addr, false, true).await.expect("first poll");
            assert!(first.pending_known);
            assert!(first.pending_unsupported);
            assert_eq!(pending_hits.load(Ordering::SeqCst), 1);

            let second = poll_queue(&addr, true, true).await.expect("second poll");
            assert!(second.pending_known);
            assert!(second.pending_unsupported);
            assert!(second.pending.is_empty());
            assert_eq!(pending_hits.load(Ordering::SeqCst), 1);
            assert_eq!(status_hits.load(Ordering::SeqCst), 4);
            let short = poll_queue(&addr, true, false).await.expect("queue only");
            assert!(short.tasks_error.is_none());
            assert_eq!(status_hits.load(Ordering::SeqCst), 4);
            assert_eq!(pending_hits.load(Ordering::SeqCst), 1);
        });
    }
}

#[derive(serde::Deserialize)]
struct ColourResponse {
    source: String,
    #[serde(default)]
    sessions: std::collections::BTreeMap<u32, u32>,
    items: Vec<ColourItem>,
}
#[derive(serde::Deserialize)]
struct ColourItem {
    refno: String,
    noun: String,
    #[serde(default)]
    dbnum: Option<u32>,
    facts: plant_ui::colours::Facts,
}

pub(crate) type ColourReply = plant_ui::colours::Reply;

fn checked_colour_response(
    reply: ColourResponse,
    requested: &[RefU64],
) -> anyhow::Result<ColourReply> {
    use plant_ui::colours::Inheritance;
    anyhow::ensure!(reply.source == "e3d-io", "未知配色数据源");
    anyhow::ensure!(
        reply.sessions.iter().all(|(db, v)| *db > 0 && *v > 0),
        "无效配色保存版本"
    );
    let mut allowed: std::collections::HashSet<_> = requested.iter().copied().collect();
    let mut items = Vec::new();
    for row in reply.items {
        let target = parse_pdms_refno(row.refno.trim_start_matches('=')).context("无效配色编号")?;
        anyhow::ensure!(allowed.remove(&target), "配色批次包含重复或未请求的构件");
        anyhow::ensure!(
            row.dbnum != Some(0) && !row.noun.trim().is_empty(),
            "无效配色来源"
        );
        if let Inheritance::Confirmed { refno, noun, .. } = &row.facts.inheritance {
            let parent =
                parse_pdms_refno(refno.trim_start_matches('=')).context("无效可绘制父项编号")?;
            anyhow::ensure!(
                parent.0 != 0 && !noun.trim().is_empty() && (parent != target || noun == "BRAN"),
                "无效可绘制父项"
            );
        }
        items.push((target, row.noun, row.dbnum, row.facts));
    }
    Ok(ColourReply {
        sessions: reply.sessions,
        items,
    })
}

pub(crate) async fn colour_facts(
    base: &str,
    project: &str,
    mdb: &str,
    namespace: &str,
    ids: &[RefU64],
    expected: Option<&std::collections::BTreeMap<u32, u32>>,
) -> anyhow::Result<ColourReply> {
    let refs: Vec<_> = ids.iter().map(|id| id.to_slash_string()).collect();
    let mut data =
        serde_json::json!({"project":project,"mdb":mdb,"namespace":namespace,"refnos":refs});
    if let Some(versions) = expected {
        data["expected_sessions"] = serde_json::to_value(versions)?;
    }
    let reply = post(
        base,
        "/api/v1/model/colour-facts",
        data.to_string(),
        Duration::from_secs(20),
    )
    .await?;
    checked_colour_response(reply, ids)
}
#[cfg(test)]
mod colour_tests {
    use super::*;
    #[test]
    fn response_scope_and_duplicate_keys_are_checked() {
        let id = RefU64::from_two_nums(3, 7);
        let entry = || ColourItem {
            refno: "3/7".into(),
            noun: "PANE".into(),
            dbnum: Some(7),
            facts: Default::default(),
        };
        let batch = |items| ColourResponse {
            source: "e3d-io".into(),
            items,
            sessions: [(7, 34)].into(),
        };
        assert_eq!(
            checked_colour_response(batch(vec![entry()]), &[id])
                .unwrap()
                .sessions[&7],
            34
        );
        assert!(checked_colour_response(batch(vec![entry(), entry()]), &[id]).is_err());
        assert!(checked_colour_response(batch(vec![entry()]), &[]).is_err());
        let mut invalid = batch(vec![entry()]);
        invalid.sessions.insert(7, 0);
        assert!(checked_colour_response(invalid, &[id]).is_err());
    }
}
