//! PBS 树（plant3d-web 模型树「PBS」页签的移植；计划 `docs/plans/2026-11-26-pbs-tree-port-plannotator.md`，ADR-0037）：
//! gen-model 服务端建好的 PBS 树（项目 → 厂房 → … → 房间 → 专业 → … → 构件），逐层懒加载。
//!
//! 契约照 plant3d-web `src/api/genModelV1PbsApi.ts`，一字不增减；状态语义照 `src/composables/usePbsTree.ts`：点开才取一层、
//! 同一节点只取一次，取失败记在节点上、收起再点开就重试；搜索只按名字过滤已经取过的层（命中节点连同祖先留下、
//! 祖先自动展开）；服务端说 `rebuilding` 就整棵清掉。眼睛是唯一的偏差（计划 D4）：读 View3d 的实际可见性，
//! 不另记勾选表——问过 `refnos` 清单的节点按清单聚合，没问过的按它自己（构件）和已取到的子行聚合。
//!
//! 不做 IO：宿主按这里回的「还要取什么」去取数，取回来再喂进来；行的 eye 由宿主给的闭包按 refno 算。

use std::collections::{HashMap, HashSet};

use aios_core::RefU64;
use serde::Deserialize;

pub use crate::room_tree::LARGE_LOAD_CONFIRM_THRESHOLD;
use crate::room_tree::{EyeState, SelectModifiers, aggregate};
use crate::vm::{PbsTreeErrorVm, PbsTreeRowVm};

// ---------------------------------------------------------------- 契约

/// 节点种类：骨架（项目 / 厂房 / 层 / 专业…）、房间、构件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PbsNodeKind {
    Fixed,
    Room,
    Element,
    /// 服务端以后多出来的种类：按骨架节点画，不当构件。
    #[serde(other)]
    Other,
}

/// 一个节点（`roots` / `children` / `ancestors` 回包里同一种形状）。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PbsNodeDto {
    /// `pbs:<n>`；构件节点是 `pbs:<a_b>`。
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub noun: Option<String>,
    /// 构件与房间带 `a_b`，骨架节点为空。
    #[serde(default)]
    pub refno: Option<String>,
    #[serde(default)]
    pub children_cnt: u64,
    /// 这一层下面一共多少构件（不含节点自己）；旧版服务端没有这一格。
    #[serde(default)]
    pub element_cnt: Option<u64>,
    pub kind: PbsNodeKind,
}

/// `GET /api/v1/pbs/roots` 与 `GET /api/v1/pbs/children?parent=` 的回包。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct PbsNodesResponse {
    #[serde(default)]
    pub nodes: Vec<PbsNodeDto>,
    /// 重建进行中：树在清空重建，这一次的 `nodes` 不作数。
    #[serde(default)]
    pub rebuilding: bool,
}

/// `GET /api/v1/pbs/ancestors?refno=a_b`：根 → 这个构件的整条路；`complete = false` = 回不到根。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct PbsPathResponse {
    #[serde(default)]
    pub path: Vec<PbsNodeDto>,
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub rebuilding: bool,
}

/// `GET /api/v1/pbs/refnos?node=`：节点下全部构件的 refno（构件节点连它自己）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct PbsRefnosResponse {
    #[serde(default)]
    pub node: String,
    #[serde(default)]
    pub refnos: Vec<String>,
    /// 节点下顶层构件根的 refno（不再向其子构件展开），供 `ModelScopes` 按祖先查范围用；老服务端缺省为空时退回 `refnos`。
    #[serde(default)]
    pub root_refnos: Vec<String>,
    #[serde(default)]
    pub count: Option<u64>,
    #[serde(default)]
    pub rebuilding: bool,
}

/// `POST /api/v1/pbs/rebuild`（HTTP 202）的回包。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PbsRebuildAccepted {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub phase: Option<String>,
}

/// 单个目标 refno 在三维里的可见性快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PbsTargetEye {
    pub state: EyeState,
    /// 已查过范围但没有任何可画几何（例如 ATTA 或空容器）：父层还有别的几何构件时，不把它当「未加载」拖成半可见。
    pub empty_geometry: bool,
    /// 已装上屏且范围内没有任何「已隐藏」几何（即使个别网格缺文件呈 Partial）：再点眼睛应切换为隐藏。
    pub can_hide_directly: bool,
}

/// 节点身份：服务端的 `pbs:<n>` 原样。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PbsNodeId(pub String);

impl PbsNodeId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PbsNodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// `a_b` → refno；解不出或不合法回 `None`。
///
/// # Examples
///
/// ```
/// let refno = plant_ui::pbs_tree::parse_refno("24383_101197").unwrap();
/// assert_eq!(refno.to_slash_string(), "24383/101197");
/// assert!(plant_ui::pbs_tree::parse_refno("pbs:1").is_none());
/// ```
pub fn parse_refno(raw: &str) -> Option<RefU64> {
    raw.trim().parse::<RefU64>().ok().filter(RefU64::is_valid)
}

// ---------------------------------------------------------------- 节点

/// 树上的一个节点（回包里的 [`PbsNodeDto`] 解好之后）。
#[derive(Debug, Clone, PartialEq)]
pub struct PbsTreeNode {
    pub id: PbsNodeId,
    pub name: String,
    /// 类型（构件是 PDMS 的 noun，房间是 `FRMW`）；服务端没给为空串。
    pub noun: String,
    pub refno: Option<RefU64>,
    pub kind: PbsNodeKind,
    pub children_count: u64,
    pub element_count: Option<u64>,
}

impl PbsTreeNode {
    pub fn from_dto(dto: &PbsNodeDto) -> Self {
        Self {
            id: PbsNodeId(dto.id.clone()),
            name: dto.name.clone(),
            noun: dto.noun.clone().unwrap_or_default(),
            refno: dto.refno.as_deref().and_then(parse_refno),
            kind: dto.kind,
            children_count: dto.children_cnt,
            element_count: dto.element_cnt,
        }
    }

    pub fn has_children(&self) -> bool {
        self.children_count > 0
    }

    pub fn is_element(&self) -> bool {
        self.kind == PbsNodeKind::Element
    }

    /// 行上的名字（照 plant3d-web `ModelTreeRow` 的 displayName）：去掉开头的 `/`；构件行写「类型 名字」，
    /// 名字已经是「类型 …」（如 `CAP 1`）就不再重复；房间与骨架行只写名字；没名字（或名字就是 refno）退回 refno。
    pub fn label(&self) -> String {
        let name = self.name.trim().trim_start_matches('/');
        let refno_label = self.refno.map(|refno| refno.to_slash_string());
        if name.is_empty() {
            return refno_label.unwrap_or_else(|| self.id.to_string());
        }
        if let Some(refno) = self.refno
            && (name == refno.to_string() || name == refno.to_slash_string())
        {
            return refno.to_slash_string();
        }
        let noun = self.noun.trim();
        if !self.is_element() || noun.is_empty() || noun == "WORL" {
            return name.to_owned();
        }
        let name_upper = name.to_uppercase();
        let noun_upper = noun.to_uppercase();
        if name_upper == noun_upper {
            return match self.refno {
                Some(refno) => format!("{noun} {}", refno.to_slash_string()),
                None => noun.to_owned(),
            };
        }
        if name_upper.starts_with(&format!("{noun_upper} ")) {
            return name.to_owned();
        }
        format!("{noun} {name}")
    }

    /// 行尾：能展开的行写「构件 N」（这一层下面一共多少构件，空房间是 0），旧版服务端没给构件数就退回子节点数；
    /// 叶子不写（plant3d-web 同口径）。
    pub fn meta(&self) -> String {
        if !self.has_children() {
            return String::new();
        }
        match self.element_count {
            Some(count) => format!("构件 {count}"),
            None => self.children_count.to_string(),
        }
    }

    /// 节点下一共多少构件（构件节点连它自己），右键「加载模型（N 个构件）」用；服务端没给构件数时为 `None`。
    pub fn subtree_element_count(&self) -> Option<u64> {
        self.element_count
            .map(|count| count + u64::from(self.is_element()))
    }
}

// ---------------------------------------------------------------- 动作（绘制层 → 宿主）

/// 重建中多久再问一次根（plant3d-web `PBS_REBUILD_POLL_MS`）。
pub const REBUILD_POLL_MS: u64 = 5_000;

/// 「PBS 树」面板发出的动作，宿主取数、缓存、再转成既有的 [`crate::ModelAction`]。
#[derive(Debug, Clone, PartialEq)]
pub enum PbsTreeAction {
    /// 拉根：面板第一次画出来（`PbsTreeVm::Idle`）或失败 / 注释态上的「重试」。
    Load,
    /// 刷新钮：丢掉全部缓存（各层与 refno 清单）重拉。
    Refresh,
    /// 顶部搜索框：只按名字过滤已经取过的层。
    SetFilter(String),
    /// 顶部开关：隐藏「构件 0」的空房间与空专业 / 空骨架节点（同房间树「过滤空房间」）。
    SetHideEmpty(bool),
    /// 点箭头 / 双击行：第一次展开去取它的子层。
    ToggleExpand(PbsNodeId),
    /// 点行：树内选中，并把构件行的 refno 写进全局选择集。
    Select {
        id: PbsNodeId,
        modifiers: SelectModifiers,
    },
    /// 眼睛 / 右键「显示 / 隐藏」（单节点或多选整批）。显示超过阈值先确认，`confirmed` 是确认框按下来的那一回。
    SetVisible {
        ids: Vec<PbsNodeId>,
        visible: bool,
        confirmed: bool,
    },
    /// 右键「聚焦」：节点（或多选整批）下已加载几何的并集盒（`FocusGroup`）。
    Focus(Vec<PbsNodeId>),
    /// 右键「隔离」：节点（或多选整批）下的构件留实体，其余隐藏（`Isolate`）。
    Isolate(Vec<PbsNodeId>),
    /// 右键「加载模型」= 显示节点（或多选整批）下全部构件并取景；超过阈值先确认。
    LoadModels {
        ids: Vec<PbsNodeId>,
        confirmed: bool,
    },
    /// 确认框上的「取消」/ 关窗。
    CancelConfirm,
    /// 点顶栏或空态上的「重建 PBS 树」：先打开重建确认框。
    RequestRebuild,
    /// 在重建确认框里点「确认重建」：发 `POST /api/v1/pbs/rebuild`。
    ConfirmRebuild,
    /// 在重建确认框里点「取消」或关窗。
    CancelRebuild,
}

// ---------------------------------------------------------------- 状态机（不做 IO）

/// 根的状态。
#[derive(Debug, Clone, PartialEq, Default)]
pub enum PbsRootsStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    /// 服务端说 PBS 树正在重建：整棵清掉，宿主在面板前台时隔 [`REBUILD_POLL_MS`] 再问一次根。
    Rebuilding,
    /// 库供数 / 老服务端：整面板一句注释。
    Unavailable(String),
    Failed(String),
}

/// 一条取数回包嗂进状态机之后的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fed {
    Applied,
    /// 回包说服务端正在重建：整棵已经清掉，宿主该把挂着的动作一并作废。
    Rebuilding,
}

/// 外部选中联动的一步（计划 D6）：沿 `ancestors` 回来的路逐层取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevealStep {
    /// 路上这一层还没取：宿主去取它的子层，回来再走一步。
    NeedChildren(PbsNodeId),
    /// 那一层正在取（或根还没到）：等。
    Wait,
    /// 到了：祖先都展开了，目标单选；宿主拿它滚动。
    Done(PbsNodeId),
    /// 路对不上这棵树（重建过 / 根不在 / 取失败）：作废。
    Lost,
}

/// 展开层数上限：样例工程最深 12 层，挂一个上限只为服务端给出环时不至于无穷展平。
const MAX_DEPTH: u16 = 64;

/// 「PBS 树」的全部状态：根、各层取回的子节点、展开 / 在途 / 失败、过滤词、树内选中、节点下的 refno 清单。
#[derive(Debug, Default)]
pub struct PbsTreeModel {
    pub status: PbsRootsStatus,
    roots: Vec<PbsNodeId>,
    nodes: HashMap<PbsNodeId, PbsTreeNode>,
    /// 取过子层的节点 → 子节点（服务端给的顺序）。
    children: HashMap<PbsNodeId, Vec<PbsNodeId>>,
    pub expanded: HashSet<PbsNodeId>,
    /// 正在取子层的节点。
    pub loading: HashSet<PbsNodeId>,
    errors: Vec<(PbsNodeId, String)>,
    pub filter: String,
    pub hide_empty: bool,
    /// 树内选中的行（点选顺序）；最后一次单点 / Ctrl 点的那一行是锚（Shift 区间的另一端）。
    selected: Vec<PbsNodeId>,
    anchor: Option<PbsNodeId>,
    /// 问过 `refnos` 的节点 → 节点下全部构件。
    refnos: HashMap<PbsNodeId, Vec<RefU64>>,
    /// 问过 `refnos` 的节点 → 按祖先查模型范围时要用的顶层构件根。
    scope_roots: HashMap<PbsNodeId, Vec<RefU64>>,
    /// 正在问 `refnos` 的节点。
    pub refnos_loading: HashSet<PbsNodeId>,
}

#[derive(Debug, Clone, Copy, Default)]
struct PbsEyeSummary {
    state: EyeState,
    empty_geometry: bool,
    can_hide_directly: bool,
}

/// 展平一遍时共用的草稿：搜索命中与眼睛都按节点记一笔，同一个节点不算两次。
struct Walk<'a> {
    needle: &'a str,
    eye: &'a dyn Fn(RefU64) -> PbsTargetEye,
    hits: HashMap<PbsNodeId, bool>,
    eyes: HashMap<PbsNodeId, PbsEyeSummary>,
    rows: Vec<PbsTreeRowVm>,
}

impl PbsTreeModel {
    /// 全部清掉（刷新 / 换项目 / 重连）。过滤词与过滤开关留着：那是用户设的，不是数据。
    pub fn clear(&mut self) {
        let filter = std::mem::take(&mut self.filter);
        let hide_empty = self.hide_empty;
        *self = Self {
            filter,
            hide_empty,
            ..Self::default()
        };
    }

    pub fn begin_roots(&mut self) {
        self.status = PbsRootsStatus::Loading;
    }

    /// 根到了。`rebuilding` 时整棵清掉、转「重建中」。
    pub fn set_roots(&mut self, response: PbsNodesResponse) -> Fed {
        if response.rebuilding {
            self.enter_rebuilding();
            return Fed::Rebuilding;
        }
        self.roots = response
            .nodes
            .iter()
            .map(|dto| self.insert_node(dto))
            .collect();
        self.status = PbsRootsStatus::Ready;
        Fed::Applied
    }

    /// 服务端在重建：取过的一切都不作数（重建先清后建），只留过滤词。
    pub fn enter_rebuilding(&mut self) {
        self.clear();
        self.status = PbsRootsStatus::Rebuilding;
    }

    pub fn fail_roots(&mut self, reason: String) {
        self.status = PbsRootsStatus::Failed(reason);
    }

    pub fn set_unavailable(&mut self, reason: String) {
        self.status = PbsRootsStatus::Unavailable(reason);
    }

    pub fn is_ready(&self) -> bool {
        self.status == PbsRootsStatus::Ready
    }

    pub fn roots(&self) -> &[PbsNodeId] {
        &self.roots
    }

    pub fn node(&self, id: &PbsNodeId) -> Option<&PbsTreeNode> {
        self.nodes.get(id)
    }

    /// 行上的名字；节点不在树里就拿 id 充数（日志用）。
    pub fn label_of(&self, id: &PbsNodeId) -> String {
        self.nodes
            .get(id)
            .map(PbsTreeNode::label)
            .unwrap_or_else(|| id.to_string())
    }

    /// 根下一共多少构件（状态行用）；任一根没给构件数（旧版服务端）就不说。
    pub fn total_elements(&self) -> Option<u64> {
        self.roots
            .iter()
            .map(|id| self.nodes.get(id)?.subtree_element_count())
            .sum()
    }

    pub fn children_of(&self, id: &PbsNodeId) -> Option<&[PbsNodeId]> {
        self.children.get(id).map(Vec::as_slice)
    }

    pub fn is_fetched(&self, id: &PbsNodeId) -> bool {
        self.children.contains_key(id)
    }

    /// 这个节点的子层还要去取（有子节点、没取过、也不在途）。
    pub fn needs_children(&self, id: &PbsNodeId) -> bool {
        self.nodes.get(id).is_some_and(PbsTreeNode::has_children)
            && !self.children.contains_key(id)
            && !self.loading.contains(id)
    }

    /// 展开 / 折叠。展开时回「要去取子层的节点」；取失败过的节点收起再点开就重试。
    pub fn toggle_expand(&mut self, id: &PbsNodeId) -> Option<PbsNodeId> {
        if self.expanded.remove(id) {
            return None;
        }
        self.expanded.insert(id.clone());
        self.needs_children(id).then(|| id.clone())
    }

    /// 宿主发出取子层的请求了。
    pub fn begin_children(&mut self, id: &PbsNodeId) {
        self.loading.insert(id.clone());
        self.clear_error(id);
    }

    /// 一层子节点到了。
    pub fn set_children(&mut self, parent: &PbsNodeId, response: PbsNodesResponse) -> Fed {
        self.loading.remove(parent);
        if response.rebuilding {
            self.enter_rebuilding();
            return Fed::Rebuilding;
        }
        let ids = response
            .nodes
            .iter()
            .map(|dto| self.insert_node(dto))
            .collect();
        self.children.insert(parent.clone(), ids);
        self.clear_error(parent);
        Fed::Applied
    }

    pub fn fail_children(&mut self, parent: &PbsNodeId, message: String) {
        self.loading.remove(parent);
        self.set_error(parent.clone(), message);
    }

    fn insert_node(&mut self, dto: &PbsNodeDto) -> PbsNodeId {
        let node = PbsTreeNode::from_dto(dto);
        let id = node.id.clone();
        self.nodes.insert(id.clone(), node);
        id
    }

    /// 节点下全部构件的 refno：没有子节点的构件就是它自己（不必问服务端，plant3d-web `collectRefnos` 同法）；
    /// 其余看问过的清单，没问过回 `None`。
    pub fn refnos_of(&self, id: &PbsNodeId) -> Option<Vec<RefU64>> {
        let node = self.nodes.get(id)?;
        if node.is_element() && !node.has_children() {
            return Some(node.refno.into_iter().collect());
        }
        self.refnos.get(id).cloned()
    }

    /// 节点下用于查模型范围（`ModelScopes`）与聚合眼睛的顶层构件根：
    /// - 构件节点自身就是它的查询根（`/model/records` 按 PDMS 祖先回答整枝几何）；
    /// - 房间 / 骨架节点优先用服务端给的 `root_refnos`，老服务端未给时从 `refnos` 里剔除已知子构件。
    pub fn scope_roots_of(&self, id: &PbsNodeId) -> Option<Vec<RefU64>> {
        let node = self.nodes.get(id)?;
        if node.is_element() && !node.has_children() {
            return Some(node.refno.into_iter().collect());
        }
        self.scope_roots.get(id).cloned()
    }

    /// 这个节点还要去问 `refnos`（在树里、没问过、也不在途）。
    pub fn needs_refnos(&self, id: &PbsNodeId) -> bool {
        self.nodes.contains_key(id)
            && self.refnos_of(id).is_none()
            && !self.refnos_loading.contains(id)
    }

    pub fn begin_refnos(&mut self, id: &PbsNodeId) {
        self.refnos_loading.insert(id.clone());
        self.clear_error(id);
    }

    /// 一份 refno 清单到了。解不出的条目跳过（服务端只给 `a_b`）。
    pub fn set_refnos(&mut self, id: &PbsNodeId, response: PbsRefnosResponse) -> Fed {
        self.refnos_loading.remove(id);
        if response.rebuilding {
            self.enter_rebuilding();
            return Fed::Rebuilding;
        }
        let parse_dedup = |raws: &[String]| -> Vec<RefU64> {
            let mut seen = HashSet::new();
            raws.iter()
                .filter_map(|raw| parse_refno(raw))
                .filter(|refno| seen.insert(*refno))
                .collect()
        };
        let refnos = parse_dedup(&response.refnos);
        let parsed_roots = parse_dedup(&response.root_refnos);
        let roots = if !parsed_roots.is_empty() {
            parsed_roots
        } else if let Some(node) = self.nodes.get(id)
            && node.is_element()
            && !refnos.is_empty()
            && let Some(self_refno) = node.refno
        {
            vec![self_refno]
        } else {
            self.prune_descendant_elements(&refnos)
        };
        self.refnos.insert(id.clone(), refnos);
        self.scope_roots.insert(id.clone(), roots);
        self.clear_error(id);
        Fed::Applied
    }

    /// 老服务端未给 `root_refnos` 时的本地收敛：利用已取到的父子边剔除其祖先构件已在清单里的子构件。
    fn prune_descendant_elements(&self, refnos: &[RefU64]) -> Vec<RefU64> {
        if refnos.len() <= 1 {
            return refnos.to_vec();
        }
        let set: HashSet<RefU64> = refnos.iter().copied().collect();
        let mut parent_of: HashMap<&PbsNodeId, &PbsNodeId> = HashMap::new();
        for (parent, kids) in &self.children {
            for kid in kids {
                parent_of.insert(kid, parent);
            }
        }
        let mut refno_to_id: HashMap<RefU64, &PbsNodeId> = HashMap::new();
        for (id, node) in &self.nodes {
            if node.is_element()
                && let Some(refno) = node.refno
            {
                refno_to_id.insert(refno, id);
            }
        }
        refnos
            .iter()
            .copied()
            .filter(|refno| {
                let Some(mut cur) = refno_to_id.get(refno).copied() else {
                    return true;
                };
                let mut hops = 0usize;
                while let Some(parent) = parent_of.get(cur).copied() {
                    hops += 1;
                    if hops > usize::from(MAX_DEPTH) {
                        break;
                    }
                    if let Some(pnode) = self.nodes.get(parent)
                        && pnode.is_element()
                        && let Some(pref) = pnode.refno
                        && pref != *refno
                        && set.contains(&pref)
                    {
                        return false;
                    }
                    cur = parent;
                }
                true
            })
            .collect()
    }

    pub fn fail_refnos(&mut self, id: &PbsNodeId, message: String) {
        self.refnos_loading.remove(id);
        self.set_error(id.clone(), message);
    }

    pub fn set_error(&mut self, id: PbsNodeId, message: String) {
        self.clear_error(&id);
        self.errors.push((id, message));
    }

    pub fn clear_error(&mut self, id: &PbsNodeId) {
        self.errors.retain(|(other, _)| other != id);
    }

    pub fn error_of(&self, id: &PbsNodeId) -> Option<&str> {
        self.errors
            .iter()
            .find(|(other, _)| other == id)
            .map(|(_, message)| message.as_str())
    }

    /// 取子层 / 问清单失败的节点：一句原因列在树上方。
    pub fn errors_vm(&self) -> Vec<PbsTreeErrorVm> {
        self.errors
            .iter()
            .map(|(id, message)| PbsTreeErrorVm {
                id: id.clone(),
                label: self.label_of(id),
                message: message.clone(),
            })
            .collect()
    }

    /// 按展开状态与过滤词展平成行。`eye` 按 refno 给实际可见性；非构件行问过清单的按清单聚合，
    /// 没问过的按它自己与已取到的子行聚合（都没有就是未加载）。搜索时只看取过的层：命中节点连同祖先留下，
    /// 祖先自动展开。
    pub fn rows(&self, eye: &dyn Fn(RefU64) -> EyeState) -> Vec<PbsTreeRowVm> {
        self.rows_with(&|refno| {
            let state = eye(refno);
            PbsTargetEye {
                state,
                empty_geometry: false,
                can_hide_directly: state.visibility == crate::vm::RowVisibility::Shown,
            }
        })
    }

    /// 同 [`Self::rows`]，额外携带「已查空无几何」与「无隐藏可直接切隐藏」标记，避免无几何子件把房间行拖成死循环半可见。
    pub fn rows_with(&self, eye: &dyn Fn(RefU64) -> PbsTargetEye) -> Vec<PbsTreeRowVm> {
        let needle = self.filter.trim().to_lowercase();
        let mut walk = Walk {
            needle: &needle,
            eye,
            hits: HashMap::new(),
            eyes: HashMap::new(),
            rows: Vec::new(),
        };
        self.walk(&self.roots, 0, &mut walk);
        walk.rows
    }

    fn walk(&self, ids: &[PbsNodeId], depth: u16, walk: &mut Walk<'_>) {
        let searching = !walk.needle.is_empty();
        for id in ids {
            let Some(node) = self.nodes.get(id) else {
                continue;
            };
            if self.hide_empty && !node.is_element() && node.element_count == Some(0) {
                continue;
            }
            if searching && !self.subtree_hit(id, walk.needle, &mut walk.hits) {
                continue;
            }
            let fetched = self.children.get(id);
            let open = node.has_children()
                && (self.expanded.contains(id)
                    || (searching
                        && fetched.is_some_and(|kids| {
                            kids.iter()
                                .any(|kid| self.subtree_hit(kid, walk.needle, &mut walk.hits))
                        })));
            let summary = self.eye_of(id, walk.eye, &mut walk.eyes);
            let next_visible = summary.state.pending.map_or_else(
                || {
                    if summary.can_hide_directly {
                        false
                    } else {
                        summary.state.visibility.on_click()
                    }
                },
                |pending| !pending,
            );
            walk.rows.push(PbsTreeRowVm {
                id: id.clone(),
                kind: node.kind,
                depth,
                label: node.label(),
                meta: node.meta(),
                noun: node.noun.clone(),
                expandable: node.has_children().then_some(open),
                loading: self.loading.contains(id),
                visibility: Some(summary.state.visibility),
                next_visible,
                selected: self.selected.contains(id),
                primary: self.anchor.as_ref() == Some(id),
                refno: node.refno,
                count: node.subtree_element_count(),
                matched: searching && name_hits(node, walk.needle),
            });
            if open
                && depth < MAX_DEPTH
                && let Some(kids) = fetched
            {
                self.walk(kids, depth + 1, walk);
            }
        }
    }

    /// 这个节点或它已取过的后代里有没有名字命中的（不跨层深搜：没取过的层不算）。
    fn subtree_hit(
        &self,
        id: &PbsNodeId,
        needle: &str,
        memo: &mut HashMap<PbsNodeId, bool>,
    ) -> bool {
        if let Some(hit) = memo.get(id) {
            return *hit;
        }
        // 先记一笔「不命中」：服务端万一给出环，绕回来时就此打住。
        memo.insert(id.clone(), false);
        let hit = self
            .nodes
            .get(id)
            .is_some_and(|node| name_hits(node, needle))
            || self
                .children
                .get(id)
                .is_some_and(|kids| kids.iter().any(|kid| self.subtree_hit(kid, needle, memo)));
        memo.insert(id.clone(), hit);
        hit
    }

    fn eye_of(
        &self,
        id: &PbsNodeId,
        eye: &dyn Fn(RefU64) -> PbsTargetEye,
        memo: &mut HashMap<PbsNodeId, PbsEyeSummary>,
    ) -> PbsEyeSummary {
        if let Some(summary) = memo.get(id) {
            return *summary;
        }
        memo.insert(id.clone(), PbsEyeSummary::default());
        let summary = match self.scope_roots.get(id) {
            Some(roots) => {
                let root_set: HashSet<RefU64> = roots.iter().copied().collect();
                let mut items: Vec<PbsEyeSummary> = roots
                    .iter()
                    .map(|refno| summary_from_target(eye(*refno)))
                    .collect();
                // 若用户曾单独加载过该节点下的某个子构件（而未整根加载父容器），把已脱离 Unloaded 的子件也纳入聚合，
                // 让父节点准确显示「半可见」并允许继续点击加载整枝。
                if let Some(all) = self.refnos.get(id) {
                    for refno in all {
                        if !root_set.contains(refno) {
                            let target = eye(*refno);
                            if !target.empty_geometry
                                && target.state.visibility != crate::vm::RowVisibility::Unloaded
                            {
                                items.push(summary_from_target(target));
                            }
                        }
                    }
                }
                summarize_eyes(&items)
            }
            None => {
                let mut items = Vec::new();
                if let Some(node) = self.nodes.get(id)
                    && node.is_element()
                    && let Some(refno) = node.refno
                {
                    items.push(summary_from_target(eye(refno)));
                }
                if let Some(kids) = self.children.get(id) {
                    for kid in kids {
                        items.push(self.eye_of(kid, eye, memo));
                    }
                }
                summarize_eyes(&items)
            }
        };
        memo.insert(id.clone(), summary);
        summary
    }

    /// 行选中（单击 / Ctrl 多选 / Shift 连选，与模型树、房间树同手势；`order` 是此刻的可见行序）。
    /// 回这次选中里构件行的 refno，调用方拿它设全局选中；只选了骨架 / 房间行时回空，全局选中不动。
    pub fn select(
        &mut self,
        id: &PbsNodeId,
        modifiers: SelectModifiers,
        order: &[PbsNodeId],
    ) -> Vec<RefU64> {
        if modifiers.shift
            && let Some(anchor) = self.anchor.clone()
        {
            let a = order.iter().position(|row| row == &anchor);
            let b = order.iter().position(|row| row == id);
            match (a, b) {
                (Some(a), Some(b)) => {
                    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                    for row in &order[lo..=hi] {
                        if !self.selected.contains(row) {
                            self.selected.push(row.clone());
                        }
                    }
                }
                _ => {
                    self.selected = vec![id.clone()];
                    self.anchor = Some(id.clone());
                }
            }
        } else if modifiers.command {
            if let Some(pos) = self.selected.iter().position(|row| row == id) {
                self.selected.remove(pos);
            } else {
                self.selected.push(id.clone());
            }
            self.anchor = Some(id.clone());
        } else {
            self.selected = vec![id.clone()];
            self.anchor = Some(id.clone());
        }
        self.selected_refnos()
    }

    /// 树内选中里构件行的 refno（去重、选中顺序）。
    pub fn selected_refnos(&self) -> Vec<RefU64> {
        let mut seen = HashSet::new();
        self.selected
            .iter()
            .filter_map(|id| self.nodes.get(id))
            .filter(|node| node.is_element())
            .filter_map(|node| node.refno)
            .filter(|refno| seen.insert(*refno))
            .collect()
    }

    pub fn is_selected(&self, id: &PbsNodeId) -> bool {
        self.selected.contains(id)
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    pub fn selected_ids(&self) -> &[PbsNodeId] {
        &self.selected
    }

    /// 外部选中联动走一步（计划 D6）。`path` 是 `ancestors` 回来的根 → 目标。路上哪一层没取就回它（顺手标成
    /// 展开），取着就等；全在手了就展开祖先、单选目标，过滤词挡住它就清掉。
    pub fn reveal_step(&mut self, path: &[PbsNodeId]) -> RevealStep {
        let Some(target) = path.last().cloned() else {
            return RevealStep::Lost;
        };
        match self.status {
            PbsRootsStatus::Ready => {}
            PbsRootsStatus::Idle | PbsRootsStatus::Loading => return RevealStep::Wait,
            _ => return RevealStep::Lost,
        }
        if !self.roots.contains(&path[0]) {
            return RevealStep::Lost;
        }
        for pair in path.windows(2) {
            let (parent, child) = (&pair[0], &pair[1]);
            match self.children.get(parent) {
                Some(kids) if kids.contains(child) => {}
                Some(_) => return RevealStep::Lost,
                None if self.loading.contains(parent) => {
                    self.expanded.insert(parent.clone());
                    return RevealStep::Wait;
                }
                None if self.error_of(parent).is_some() => return RevealStep::Lost,
                None => {
                    self.expanded.insert(parent.clone());
                    return RevealStep::NeedChildren(parent.clone());
                }
            }
        }
        for ancestor in &path[..path.len() - 1] {
            self.expanded.insert(ancestor.clone());
        }
        let needle = self.filter.trim().to_lowercase();
        if !needle.is_empty() && !self.subtree_hit(&target, &needle, &mut HashMap::new()) {
            self.filter.clear();
        }
        if self.hide_empty
            && path.iter().any(|id| {
                self.nodes
                    .get(id)
                    .is_some_and(|n| !n.is_element() && n.element_count == Some(0))
            })
        {
            self.hide_empty = false;
        }
        self.selected = vec![target.clone()];
        self.anchor = Some(target.clone());
        RevealStep::Done(target)
    }
}

fn summary_from_target(target: PbsTargetEye) -> PbsEyeSummary {
    PbsEyeSummary {
        state: target.state,
        empty_geometry: target.empty_geometry,
        can_hide_directly: !target.empty_geometry && target.can_hide_directly,
    }
}

fn summarize_eyes(items: &[PbsEyeSummary]) -> PbsEyeSummary {
    if items.is_empty() {
        return PbsEyeSummary::default();
    }
    let active: Vec<&PbsEyeSummary> = items.iter().filter(|item| !item.empty_geometry).collect();
    if active.is_empty() {
        return PbsEyeSummary {
            state: EyeState::default(),
            empty_geometry: true,
            can_hide_directly: false,
        };
    }
    let states: Vec<EyeState> = active.iter().map(|item| item.state).collect();
    let state = aggregate(&states);
    let can_hide_directly = active.iter().all(|item| item.can_hide_directly);
    PbsEyeSummary {
        state,
        empty_geometry: false,
        can_hide_directly,
    }
}

fn name_hits(node: &PbsTreeNode, needle: &str) -> bool {
    node.name.to_lowercase().contains(needle)
        || node.label().to_lowercase().contains(needle)
        || node.refno.is_some_and(|refno| {
            refno.to_string().contains(needle) || refno.to_slash_string().contains(needle)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::RowVisibility;

    fn dto(id: &str, name: &str, kind: PbsNodeKind, children: u64, elements: u64) -> PbsNodeDto {
        PbsNodeDto {
            id: id.into(),
            name: name.into(),
            noun: None,
            refno: None,
            children_cnt: children,
            element_cnt: Some(elements),
            kind,
        }
    }

    fn element(refno: &str, noun: &str, name: &str, children: u64, elements: u64) -> PbsNodeDto {
        PbsNodeDto {
            id: format!("pbs:{refno}"),
            name: name.into(),
            noun: Some(noun.into()),
            refno: Some(refno.into()),
            children_cnt: children,
            element_cnt: Some(elements),
            kind: PbsNodeKind::Element,
        }
    }

    fn nodes(list: Vec<PbsNodeDto>) -> PbsNodesResponse {
        PbsNodesResponse {
            nodes: list,
            rebuilding: false,
        }
    }

    fn id(raw: &str) -> PbsNodeId {
        PbsNodeId(raw.into())
    }

    fn r(raw: &str) -> RefU64 {
        parse_refno(raw).unwrap()
    }

    fn unloaded(_: RefU64) -> EyeState {
        EyeState::default()
    }

    /// 样例工程那一支的缩影：根 → 5层 → R512（房间）→ 工艺支架 → BRAN → CAP；各层都已取回。
    fn sample() -> PbsTreeModel {
        let mut model = PbsTreeModel::default();
        model.set_roots(nodes(vec![dto(
            "pbs:1",
            "\"华龙一号\" 标准SSC结构",
            PbsNodeKind::Fixed,
            2,
            18361,
        )]));
        model.set_children(
            &id("pbs:1"),
            nodes(vec![
                dto("pbs:2", "5层", PbsNodeKind::Fixed, 1, 4482),
                dto("pbs:9", "6层", PbsNodeKind::Fixed, 3, 0),
            ]),
        );
        let mut room = dto("pbs:3", "R512", PbsNodeKind::Room, 1, 485);
        room.noun = Some("FRMW".into());
        room.refno = Some("24381_35842".into());
        model.set_children(&id("pbs:2"), nodes(vec![room]));
        model.set_children(
            &id("pbs:3"),
            nodes(vec![dto("pbs:4", "工艺支架", PbsNodeKind::Fixed, 1, 157)]),
        );
        model.set_children(
            &id("pbs:4"),
            nodes(vec![element(
                "24383_101196",
                "BRAN",
                "/Copy-of-1WCC1135/B1",
                1,
                1,
            )]),
        );
        model.set_children(
            &id("pbs:24383_101196"),
            nodes(vec![element("24383_101197", "CAP", "CAP 1", 0, 0)]),
        );
        model
    }

    fn expand_all(model: &mut PbsTreeModel) {
        for raw in ["pbs:1", "pbs:2", "pbs:3", "pbs:4", "pbs:24383_101196"] {
            model.expanded.insert(id(raw));
        }
    }

    #[test]
    fn the_wire_types_decode_a_server_shaped_payload() {
        let body = r#"{"nodes":[
            {"id":"pbs:14849382922785465957","name":"R512","noun":"FRMW","refno":"24381_35842","children_cnt":7,"element_cnt":485,"kind":"room"},
            {"id":"pbs:8655228033869665439","name":"1RX","noun":null,"refno":null,"children_cnt":2,"kind":"fixed"},
            {"id":"pbs:7","name":"将来","children_cnt":0,"element_cnt":0,"kind":"zone"}
        ],"rebuilding":false}"#;
        let response: PbsNodesResponse = serde_json::from_str(body).unwrap();
        assert_eq!(response.nodes.len(), 3);
        let room = PbsTreeNode::from_dto(&response.nodes[0]);
        assert_eq!(room.kind, PbsNodeKind::Room);
        assert_eq!(room.refno, Some(r("24381_35842")));
        assert_eq!(room.element_count, Some(485));
        let old = PbsTreeNode::from_dto(&response.nodes[1]);
        assert_eq!(old.element_count, None, "旧版服务端没有 element_cnt");
        assert_eq!(old.refno, None);
        assert_eq!(
            response.nodes[2].kind,
            PbsNodeKind::Other,
            "不认得的种类不该让整包解失败"
        );

        let path: PbsPathResponse =
            serde_json::from_str(r#"{"path":[],"complete":false}"#).unwrap();
        assert!(!path.complete && !path.rebuilding);
        let refnos: PbsRefnosResponse = serde_json::from_str(
            r#"{"node":"pbs:1","count":2,"refnos":["24383_101196","24383_101197"],"rebuilding":false}"#,
        )
        .unwrap();
        assert_eq!(refnos.count, Some(2));
    }

    #[test]
    fn labels_follow_the_source_wording() {
        let model = sample();
        assert_eq!(
            model.label_of(&id("pbs:24383_101196")),
            "BRAN Copy-of-1WCC1135/B1"
        );
        assert_eq!(
            model.label_of(&id("pbs:24383_101197")),
            "CAP 1",
            "名字已是「类型 …」就不重复"
        );
        assert_eq!(model.label_of(&id("pbs:3")), "R512", "房间行不带 FRMW");
        assert_eq!(model.label_of(&id("pbs:2")), "5层");
        let unnamed = PbsTreeNode::from_dto(&element("24383_5", "ELBO", "", 0, 0));
        assert_eq!(unnamed.label(), "24383/5", "没名字退回 refno");
        let named_by_refno = PbsTreeNode::from_dto(&element("24383_5", "ELBO", "24383/5", 0, 0));
        assert_eq!(named_by_refno.label(), "24383/5");
        let stru = PbsTreeNode::from_dto(&element("24383_69063", "STRU", "STRU", 1, 3));
        assert_eq!(
            stru.label(),
            "STRU 24383/69063",
            "支吊架 STRU/REST 名字等于 noun 时不重复成 STRU STRU，附 refno 区分"
        );
    }

    #[test]
    fn the_count_tail_is_on_expandable_rows_only() {
        let model = sample();
        let node = |raw: &str| model.node(&id(raw)).unwrap().clone();
        assert_eq!(node("pbs:1").meta(), "构件 18361");
        assert_eq!(node("pbs:3").meta(), "构件 485");
        assert_eq!(node("pbs:24383_101196").meta(), "构件 1");
        assert_eq!(node("pbs:24383_101197").meta(), "", "叶子不写");
        assert_eq!(
            node("pbs:24383_101196").subtree_element_count(),
            Some(2),
            "构件节点连它自己"
        );
        assert_eq!(node("pbs:3").subtree_element_count(), Some(485));
        let mut old = dto("pbs:8", "1RX", PbsNodeKind::Fixed, 2, 0);
        old.element_cnt = None;
        assert_eq!(
            PbsTreeNode::from_dto(&old).meta(),
            "2",
            "旧版服务端退回子节点数"
        );
        assert_eq!(model.total_elements(), Some(18361));
    }

    #[test]
    fn a_level_is_fetched_once_and_a_failed_level_retries_on_reexpand() {
        let mut model = PbsTreeModel::default();
        model.set_roots(nodes(vec![dto("pbs:1", "根", PbsNodeKind::Fixed, 2, 3)]));
        let root = id("pbs:1");
        assert_eq!(model.toggle_expand(&root), Some(root.clone()));
        model.begin_children(&root);
        assert_eq!(model.toggle_expand(&root), None, "收起");
        assert_eq!(model.toggle_expand(&root), None, "在途时再点开不重发");
        model.fail_children(&root, "够不着".into());
        assert_eq!(model.error_of(&root), Some("够不着"));
        assert_eq!(model.toggle_expand(&root), None, "收起");
        assert_eq!(
            model.toggle_expand(&root),
            Some(root.clone()),
            "取失败的层收起再点开就重试"
        );
        model.begin_children(&root);
        assert_eq!(model.error_of(&root), None);
        model.set_children(
            &root,
            nodes(vec![
                dto("pbs:2", "甲", PbsNodeKind::Fixed, 0, 0),
                element("24383_7", "EQUI", "P-1", 0, 0),
            ]),
        );
        assert!(model.is_fetched(&root));
        model.toggle_expand(&root);
        assert_eq!(model.toggle_expand(&root), None, "取过的层不再取");
        let labels: Vec<String> = model
            .rows(&unloaded)
            .into_iter()
            .map(|row| row.label)
            .collect();
        assert_eq!(labels, vec!["根", "甲", "EQUI P-1"], "子层按服务端给的顺序");
    }

    #[test]
    fn a_rebuilding_reply_drops_the_whole_tree_but_keeps_the_filter() {
        let mut model = sample();
        model.filter = "R512".into();
        model.select(&id("pbs:3"), SelectModifiers::default(), &[]);
        let fed = model.set_children(
            &id("pbs:9"),
            PbsNodesResponse {
                nodes: Vec::new(),
                rebuilding: true,
            },
        );
        assert_eq!(fed, Fed::Rebuilding);
        assert_eq!(model.status, PbsRootsStatus::Rebuilding);
        assert!(model.roots().is_empty() && model.node(&id("pbs:3")).is_none());
        assert!(!model.is_selected(&id("pbs:3")));
        assert_eq!(model.filter, "R512");
        assert!(model.rows(&unloaded).is_empty());
    }

    #[test]
    fn search_only_looks_at_fetched_levels_and_keeps_the_ancestors_open() {
        let mut model = sample();
        model.filter = "cap".into();
        let rows = model.rows(&unloaded);
        let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "\"华龙一号\" 标准SSC结构",
                "5层",
                "R512",
                "工艺支架",
                "BRAN Copy-of-1WCC1135/B1",
                "CAP 1"
            ],
            "命中节点连同祖先留下，祖先不必手动展开；没命中的「6层」不在"
        );
        assert!(rows.last().unwrap().matched && !rows[0].matched);
        assert!(rows.iter().take(5).all(|row| row.expandable == Some(true)));
        model.filter = "不存在的东西".into();
        assert!(model.rows(&unloaded).is_empty());
        // 「6层」的子层没取过：那里面就算有「R601」也搜不到（不跨层深搜）。
        model.filter = "R601".into();
        assert!(model.rows(&unloaded).is_empty());
    }

    #[test]
    fn eyes_read_refnos_for_elements_and_aggregate_lists_or_fetched_children() {
        let mut model = sample();
        expand_all(&mut model);
        let bran = r("24383_101196");
        let cap = r("24383_101197");
        let shown_bran_only = move |refno: RefU64| EyeState {
            visibility: if refno == bran {
                RowVisibility::Shown
            } else {
                RowVisibility::Unloaded
            },
            pending: None,
        };
        let rows = model.rows(&shown_bran_only);
        let vis = |label: &str| {
            rows.iter()
                .find(|row| row.label == label)
                .and_then(|row| row.visibility)
                .unwrap()
        };
        assert_eq!(vis("CAP 1"), RowVisibility::Unloaded);
        assert_eq!(
            vis("BRAN Copy-of-1WCC1135/B1"),
            RowVisibility::Partial,
            "BRAN 自己显示、CAP 没加载"
        );
        assert_eq!(
            vis("6层"),
            RowVisibility::Unloaded,
            "什么都不知道的骨架行是未加载"
        );
        assert!(
            rows.iter()
                .find(|row| row.label == "6层")
                .unwrap()
                .next_visible
        );

        // 问过清单的节点按清单聚合：根就算只取了一支，清单说了算。
        model.set_refnos(
            &id("pbs:1"),
            PbsRefnosResponse {
                node: "pbs:1".into(),
                refnos: vec!["24383_101196".into(), "24383_101197".into(), "bad".into()],
                root_refnos: Vec::new(),
                count: Some(3),
                rebuilding: false,
            },
        );
        assert_eq!(
            model.refnos_of(&id("pbs:1")),
            Some(vec![bran, cap]),
            "解不出的条目跳过"
        );
        let all_shown = |_: RefU64| EyeState {
            visibility: RowVisibility::Shown,
            pending: None,
        };
        let rows = model.rows(&all_shown);
        assert_eq!(rows[0].visibility, Some(RowVisibility::Shown));
        assert!(!rows[0].next_visible, "全显示时点眼睛是藏起来");
        let pending_hide = |_: RefU64| EyeState {
            visibility: RowVisibility::Shown,
            pending: Some(false),
        };
        assert!(
            model.rows(&pending_hide)[0].next_visible,
            "在途方向是隐藏，再点就是显示"
        );
    }

    #[test]
    fn a_leaf_element_is_its_own_refno_list_and_others_must_ask() {
        let mut model = sample();
        assert_eq!(
            model.refnos_of(&id("pbs:24383_101197")),
            Some(vec![r("24383_101197")]),
            "没有子节点的构件不必问服务端"
        );
        assert!(!model.needs_refnos(&id("pbs:24383_101197")));
        assert!(
            model.needs_refnos(&id("pbs:24383_101196")),
            "带子节点的构件要问"
        );
        assert!(model.needs_refnos(&id("pbs:3")));
        model.begin_refnos(&id("pbs:3"));
        assert!(!model.needs_refnos(&id("pbs:3")), "在途不重发");
        model.fail_refnos(&id("pbs:3"), "节点不在 PBS 树里".into());
        assert_eq!(model.errors_vm()[0].label, "R512");
        assert!(model.needs_refnos(&id("pbs:3")), "失败了可以再问");
        assert!(!model.needs_refnos(&id("pbs:不在树里")));
    }

    #[test]
    fn selection_writes_element_refnos_only_and_follows_the_tree_gestures() {
        let mut model = sample();
        expand_all(&mut model);
        let order: Vec<PbsNodeId> = model
            .rows(&unloaded)
            .into_iter()
            .map(|row| row.id)
            .collect();
        assert!(
            model
                .select(&id("pbs:3"), SelectModifiers::default(), &order)
                .is_empty(),
            "只选房间行：全局选中不动"
        );
        let ctrl = SelectModifiers {
            shift: false,
            command: true,
        };
        assert_eq!(
            model.select(&id("pbs:24383_101197"), ctrl, &order),
            vec![r("24383_101197")]
        );
        let shift = SelectModifiers {
            shift: true,
            command: false,
        };
        let refnos = model.select(&id("pbs:24383_101196"), shift, &order);
        assert_eq!(refnos, vec![r("24383_101197"), r("24383_101196")]);
        assert!(model.is_selected(&id("pbs:3")) && model.is_selected(&id("pbs:24383_101196")));
        let rows = model.rows(&unloaded);
        assert!(
            rows.iter()
                .find(|row| row.id == id("pbs:24383_101197"))
                .unwrap()
                .primary
        );
        assert_eq!(
            model.select(&id("pbs:24383_101197"), ctrl, &order),
            vec![r("24383_101196")],
            "Ctrl 再点一次是去掉"
        );
    }

    #[test]
    fn reveal_fetches_the_path_level_by_level_and_selects_the_target() {
        let mut model = PbsTreeModel::default();
        let path = [id("pbs:1"), id("pbs:2"), id("pbs:24383_7")];
        assert_eq!(model.reveal_step(&path), RevealStep::Wait, "根还没到");
        model.set_roots(nodes(vec![dto("pbs:1", "根", PbsNodeKind::Fixed, 1, 1)]));
        assert_eq!(
            model.reveal_step(&path),
            RevealStep::NeedChildren(id("pbs:1"))
        );
        model.begin_children(&id("pbs:1"));
        assert_eq!(model.reveal_step(&path), RevealStep::Wait);
        model.set_children(
            &id("pbs:1"),
            nodes(vec![dto("pbs:2", "层", PbsNodeKind::Fixed, 1, 1)]),
        );
        assert_eq!(
            model.reveal_step(&path),
            RevealStep::NeedChildren(id("pbs:2"))
        );
        model.begin_children(&id("pbs:2"));
        model.set_children(
            &id("pbs:2"),
            nodes(vec![element("24383_7", "EQUI", "P-1", 0, 0)]),
        );
        model.filter = "别的".into();
        assert_eq!(
            model.reveal_step(&path),
            RevealStep::Done(id("pbs:24383_7"))
        );
        assert!(model.filter.is_empty(), "过滤词挡住目标就清掉");
        assert!(model.expanded.contains(&id("pbs:1")) && model.expanded.contains(&id("pbs:2")));
        assert!(model.is_selected(&id("pbs:24383_7")));
        let rows = model.rows(&unloaded);
        assert_eq!(rows.last().unwrap().label, "EQUI P-1");

        let stale = [id("pbs:1"), id("pbs:另一层"), id("pbs:24383_7")];
        assert_eq!(
            model.reveal_step(&stale),
            RevealStep::Lost,
            "路对不上这棵树（重建过）"
        );
        assert_eq!(model.reveal_step(&[id("pbs:不是根")]), RevealStep::Lost);
    }

    #[test]
    fn empty_geometry_targets_do_not_trap_parent_eye_in_partial_show_loop() {
        let mut model = sample();
        expand_all(&mut model);
        let bran = r("24383_101196");
        let atta = r("24383_999999");
        model.set_refnos(
            &id("pbs:3"),
            PbsRefnosResponse {
                node: "pbs:3".into(),
                refnos: vec![
                    "24383_101196".into(),
                    "24383_101197".into(),
                    "24383_999999".into(),
                ],
                root_refnos: vec!["24383_101196".into(), "24383_999999".into()],
                count: Some(3),
                rebuilding: false,
            },
        );
        assert_eq!(
            model.scope_roots_of(&id("pbs:3")),
            Some(vec![bran, atta]),
            "优先用 root_refnos 收敛查询根，保留 refnos_of 的总构件数"
        );
        assert_eq!(model.refnos_of(&id("pbs:3")).unwrap().len(), 3);

        // BRAN 已全显示，ATTA 查空无几何：房间 R512 应为 Shown，且再点眼睛应为隐藏（false）。
        let rows = model.rows_with(&|refno| {
            if refno == atta {
                PbsTargetEye {
                    state: EyeState::default(),
                    empty_geometry: true,
                    can_hide_directly: false,
                }
            } else {
                PbsTargetEye {
                    state: EyeState {
                        visibility: RowVisibility::Shown,
                        pending: None,
                    },
                    empty_geometry: false,
                    can_hide_directly: true,
                }
            }
        });
        let room_row = rows.iter().find(|row| row.id == id("pbs:3")).unwrap();
        assert_eq!(room_row.visibility, Some(RowVisibility::Shown));
        assert!(!room_row.next_visible, "已显示的房间再点眼睛应是隐藏");

        // 即使因个别 .mesh 文件缺失导致 BRAN 呈 Partial（但无隐藏模型），再点眼睛也应隐藏而非死循环弹确认框。
        let partial_mesh_rows = model.rows_with(&|refno| {
            if refno == atta {
                PbsTargetEye {
                    state: EyeState::default(),
                    empty_geometry: true,
                    can_hide_directly: false,
                }
            } else {
                PbsTargetEye {
                    state: EyeState {
                        visibility: RowVisibility::Partial,
                        pending: None,
                    },
                    empty_geometry: false,
                    can_hide_directly: true,
                }
            }
        });
        let room_partial = partial_mesh_rows
            .iter()
            .find(|row| row.id == id("pbs:3"))
            .unwrap();
        assert_eq!(room_partial.visibility, Some(RowVisibility::Partial));
        assert!(
            !room_partial.next_visible,
            "全已装且无隐藏几何时，再点眼睛直接隐藏，不重复弹显示确认框"
        );
    }

    #[test]
    fn search_matches_displayed_label_and_refno() {
        let mut model = sample();
        model.filter = "bran copy".into();
        let rows = model.rows(&unloaded);
        assert!(
            rows.iter()
                .any(|row| row.id == id("pbs:24383_101196") && row.matched)
        );

        model.filter = "24383/101197".into();
        let rows = model.rows(&unloaded);
        assert!(
            rows.iter()
                .any(|row| row.id == id("pbs:24383_101197") && row.matched)
        );
    }

    #[test]
    fn hide_empty_filters_zero_element_rooms_and_skeleton_but_keeps_leaf_elements() {
        let mut model = sample();
        expand_all(&mut model);
        assert!(
            model
                .rows(&unloaded)
                .iter()
                .any(|row| row.id == id("pbs:9"))
        );
        model.hide_empty = true;
        let rows = model.rows(&unloaded);
        assert!(
            !rows.iter().any(|row| row.id == id("pbs:9")),
            "构件 0 的「6层」应被过滤掉"
        );
        assert!(
            rows.iter().any(|row| row.id == id("pbs:24383_101197")),
            "叶子构件 CAP 1 自身虽然 element_cnt=0，但它是构件，不能被过滤掉"
        );
    }
}
