//! 供数模式的读面（ADR-0026）：模型树 / 属性 / 搜索 / 三维实例 / 工程标识 / 构件的房间归属
//! 从哪儿读。
//!
//! 一个 enum、两个实现——**服务供数**（`Service`，经 gen-model HTTP，底下是 e3d-io 与
//! e3d-model）与**库供数**（`Store`，直连 SurrealDB；保留档，给已落盘的 rocksdb 部署、
//! 老版本模型服务与对拍用）。选择只在 `data::spawn` 与热切那一拍发生，`data.rs` 的读调用
//! 全部经它，数据线程内不许根据错误自行换面。
//!
//! 不在这里的两样：**房间的其余功能**（面板所属房间、房间详情、房间浏览器……）——只有库一条路，
//! 服务供数下经 `/health.mirror` 门控懒连（计划 D6）；构件的房间归属已经进来了（ADR-0035）；
//! **命令面**——生成（右键「重新生成模型」）/ 手动更新 / 队列 / 提资 / 命令查询
//! 永远走模型服务（计划 D3），所以 `model_instances` 只读、生成留在 `data.rs` 的命令臂。
//!
//! 为什么是 enum 不是 `dyn Trait`：恰好两个变体、穷尽匹配；`async fn` 直接写、不上
//! `async-trait`；原生端 future 要 `Send`、wasm 端不要（`data.rs` 已为此分了两套
//! `InflightQuery`），enum 让两端各自成立，`dyn` + `async fn` 做不到。

use std::sync::mpsc;

use plant_ui_data::{Attr, EleTreeNode, NameHit, RefU64};

use crate::data::{Evt, RoomsOutcome};
use crate::model_update_api::{ModelRecords, TreeLevel};
use crate::search_index::{Scope, SearchIndex, SubstringHits};

#[derive(Debug, Clone, PartialEq)]
pub struct SubtreeBounds {
    pub min_mm: [f32; 3],
    pub max_mm: [f32; 3],
    pub model_count: usize,
}

#[derive(Debug)]
pub struct NoRenderableGeometry;
impl std::fmt::Display for NoRenderableGeometry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NO_RENDERABLE_GEOMETRY")
    }
}
impl std::error::Error for NoRenderableGeometry {}
pub fn is_no_renderable_geometry(error: &anyhow::Error) -> bool {
    error.downcast_ref::<NoRenderableGeometry>().is_some()
        // 服务端 `QueryError` 里这个 code 是大写 `NO_RENDERABLE_GEOMETRY`，
        // `web_service::ApiError::from_query` 折成小写再发；老服务端或别的封装
        // 可能原样透出大写。按 code 大小写不敏感比较，别让「查空」掉进 ERROR。
        || crate::model_update_api::failure_of(error)
            .code
            .eq_ignore_ascii_case("no_renderable_geometry")
}

/// 对拍探针（计划 §5.4 / D14）：`plant-ui-app --read-face-parity`，无头子命令，两面并存
/// 只许在它里面。浏览器端没有命令行也没有库连接，不编进去。
#[cfg(not(target_arch = "wasm32"))]
pub mod parity;
mod service;
mod store;

/// 设置里那一格的值。类型住在绘制 crate（设置窗与接入点面板要画它），这里只是借用。
pub use plant_ui::settings::ReadFaceKind;
pub use service::ServiceReadFace;
pub use store::StoreReadFace;

/// 工程标识：启动序列里除 SITE 根层之外的那一半。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub project: String,
    /// 当前 MDB 名（带前导 `/`）。
    pub mdb: String,
    pub ns: String,
    /// 本期执行范围里的设计库。
    pub db_nums: Vec<u32>,
    /// `(dbnum, cache_epoch, cached_pe_rows)`，只有服务供数的读透形态给；其余为空。
    pub cache_versions: Vec<(u32, u64, u64)>,
}

/// 随请求带下来的服务身份四格。它们是宿主的设置项，数据线程不认识，所以由 `Req` 捎来；
/// 库供数不看它们。
#[derive(Debug, Clone, Copy)]
pub struct ServiceIdentity<'a> {
    pub base: &'a str,
    pub project: &'a str,
    pub mdb: &'a str,
    pub namespace: &'a str,
}

/// 候选预览的接收端，None 撤销未提交的快照。
pub type PreviewSink = dyn Fn(Option<plant_ui_view3d::ScenePreview>) + Sync;

/// 一次三维实例读取要的东西。两面要的根不一样，所以两份都带，各取各的；两面都是
/// **按祖先查已生成的产物**（ADR-0030 D1），从不生成：
///
/// - `roots`：调用方自己的根——取回工作重装是快照里的模型 refno，eye 显示是点下去的那个
///   树目标。**库供数只查它**（v0.1.9 原样：`inst_relate.anc CONTAINS $root` 一根一条）。
///   拿并集去跑的话，嵌套在 `roots` 底下的生成根会把同一批实例数两遍。
/// - `scope_roots`：**服务供数要问的祖先**，`/model/records` 对每一个按祖先回答（gen-model
///   ADR-086）——eye 显示 = 点下去的目标本身；重装 = 快照里点过眼睛的范围目标（一个 ZONE
///   一次往返），老快照没有范围记录时退到 `roots`。
/// - `split_sites`：`scope_roots` 里的**顶层 SITE**（调用方从树根层认出来的）。服务供数对它们先
///   `tree/children` 拿 ZONE，再按成员有界并发取（成员多时打包，计划 T1 / T2）；`tree/children`
///   失败或没有成员退回整根取法。不在这里的目标一个祖先一发，请求形状与从前逐字节相同。
///   库供数不看它。
#[derive(Clone, Copy)]
pub struct ModelInstancesReq<'a> {
    pub preview: Option<&'a PreviewSink>,
    pub roots: &'a [RefU64],
    pub scope_roots: &'a [RefU64],
    pub split_sites: &'a [RefU64],
    pub identity: ServiceIdentity<'a>,
}

/// 一次搜索的两路结果。前缀那一路会失败，子串那一路只有「没就绪」——合成一个
/// `Result` 会让前缀失败时把子串命中一起吞掉。
pub struct SearchOutcome {
    pub prefix: anyhow::Result<Vec<NameHit>>,
    pub substring: SubstringHits,
    /// 子串索引查询本身炸了（不是「没就绪」）。调用方要把它作为 `Evt::SearchIndex(Failed)`
    /// 说出去，否则界面只表现为「子串一条都没有」。服务供数没有本地索引，恒 `None`。
    pub index_failure: Option<String>,
}

/// 三维实例读取的进度回调 `(done, total)`。库供数按根报；服务供数只在把顶层 SITE 拆成成员取时
/// 按「收完几个成员 / 共几个」报（先报 `(0, n)`），整根取法一次整批回、不报。
pub type Progress<'a> = &'a mut (dyn FnMut(usize, usize) + Send);

pub enum ReadFace {
    Service(ServiceReadFace),
    Store(StoreReadFace),
}

impl ReadFace {
    pub(crate) async fn history(&self, client: &crate::history_api::Client, query: crate::history_api::Query) -> anyhow::Result<crate::history_api::Reply> {
        match self {
            Self::Service(_) => client.run(query).await,
            Self::Store(_) => anyhow::bail!("历史版本仅支持服务供数，请在设置中切换供数模式"),
        }
    }

    pub fn new(kind: ReadFaceKind) -> Self {
        match kind {
            ReadFaceKind::Service => Self::Service(ServiceReadFace),
            ReadFaceKind::Store => Self::Store(StoreReadFace),
        }
    }

    /// 接入点面板那一行「供数：服务 / 库」读它。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn kind(&self) -> ReadFaceKind {
        match self {
            Self::Service(_) => ReadFaceKind::Service,
            Self::Store(_) => ReadFaceKind::Store,
        }
    }

    /// 工程标识（项目 / MDB / ns / 设计库名单）。
    pub async fn identity(&self) -> anyhow::Result<Identity> {
        match self {
            Self::Service(face) => face.identity().await,
            Self::Store(face) => face.identity().await,
        }
    }

    /// SITE 根层（MDB 世界的下一层）。
    pub async fn sites(&self) -> anyhow::Result<Vec<EleTreeNode>> {
        match self {
            Self::Service(face) => face.sites().await,
            Self::Store(face) => face.sites().await,
        }
    }

    /// 根层每个 SITE 连同它所在的库号（`(库号, SITE 名)`）。模型更新面板的 SITE 列
    /// 靠它认库；库供数给不出库号，回空表。
    pub async fn site_dbs(&self) -> anyhow::Result<Vec<(u32, String)>> {
        match self {
            Self::Service(face) => face.site_dbs().await,
            Self::Store(face) => face.site_dbs().await,
        }
    }

    /// 某节点的直接子层，按成员表原序。
    pub async fn children(&self, refno: RefU64) -> anyhow::Result<Vec<EleTreeNode>> {
        match self {
            Self::Service(face) => face.children(refno).await,
            Self::Store(face) => face.children(refno).await,
        }
    }

    /// 模型树展开用的子层：分组父节点（GPWL / GPSET）的行换成解析出的成员。库供数没有
    /// 解析视图，回存储视图。[`Self::children`] 是两面对拍的那一份，不跟着换。
    pub async fn children_resolved(&self, refno: RefU64) -> anyhow::Result<TreeLevel> {
        match self {
            Self::Service(face) => face.children_resolved(refno).await,
            Self::Store(_) => self.children(refno).await.map(TreeLevel::from),
        }
    }

    /// 分组入口（WORLD 下的 GPWL）。库供数没有这一面，回空表。
    pub async fn group_roots(&self) -> anyhow::Result<Vec<EleTreeNode>> {
        match self {
            Self::Service(face) => face.group_roots().await,
            Self::Store(_) => Ok(Vec::new()),
        }
    }

    /// 「自己 -> 上级 -> …」到库顶的祖先链。
    pub async fn ancestors(&self, refno: RefU64) -> anyhow::Result<Vec<RefU64>> {
        match self {
            Self::Service(face) => face.ancestors(refno).await,
            Self::Store(face) => face.ancestors(refno).await,
        }
    }

    /// 选中元素的 UI 属性表。
    pub async fn props(&self, refno: RefU64, scope: &Scope) -> anyhow::Result<Vec<Attr>> {
        match self {
            Self::Service(face) => face.props(refno, scope).await,
            Self::Store(face) => face.props(refno).await,
        }
    }

    /// 构件的房间归属（右键「查看所属房间」与「房间」页签）。服务供数问 `/api/v1/element/rooms`，
    /// 口径由服务端定；库供数按同一口径（自身 + 全部后代）查 `room_relate`。两面都已分好型，
    /// 宿主照着画。
    ///
    /// `noun` 是宿主从模型树上知道的类型（不知道给 `None`）。只有库供数用它先拒层级容器：
    /// 服务端按自己模型树上的类型判，不听客户端的。
    pub async fn element_rooms(
        &self,
        refno: RefU64,
        noun: Option<&str>,
        scope: &Scope,
    ) -> RoomsOutcome {
        match self {
            Self::Service(face) => face.element_rooms(refno, scope).await,
            Self::Store(face) => face.element_rooms(refno, noun).await,
        }
    }

    /// 命令行按名称定位：精确匹配一个元素。
    pub async fn resolve_name(&self, name: &str) -> anyhow::Result<Option<RefU64>> {
        match self {
            Self::Service(face) => face.resolve_name(name).await,
            Self::Store(face) => face.resolve_name(name).await,
        }
    }

    /// 标题栏搜索框的一次查询。
    pub async fn search(&self, query: &str, limit: usize, index: &SearchIndex) -> SearchOutcome {
        match self {
            Self::Service(face) => face.search(query, limit).await,
            Self::Store(face) => face.search(query, limit, index).await,
        }
    }

    /// 校验 / 重建子串索引。状态经 `Evt::SearchIndex` 发出去；`force` = 跳过戳比对硬建。
    pub async fn refresh_search_index(
        &self,
        index: SearchIndex,
        scope: Scope,
        force: bool,
        evt_tx: mpsc::Sender<Evt>,
        ctx: egui::Context,
    ) {
        match self {
            Self::Service(face) => face.refresh_search_index(evt_tx, ctx).await,
            Self::Store(face) => {
                face.refresh_search_index(index, scope, force, evt_tx, ctx)
                    .await
            }
        }
    }

    /// 这些根下已经生成的几何实例。**只读**：生成是右键「重新生成模型」直接调
    /// `/model/generate` 的事（ADR-0030 D2），那是命令面，不在读面上；两面各取 `req` 里
    /// 自己要的那份根（见 [`ModelInstancesReq`]）。
    pub async fn model_instances(
        &self,
        req: &ModelInstancesReq<'_>,
        progress: Progress<'_>,
    ) -> anyhow::Result<ModelRecords> {
        match self {
            Self::Service(face) => face.model_instances(req, progress).await,
            Self::Store(face) => face.model_instances(req.roots, progress).await,
        }
    }

    pub async fn subtree_bounds(
        &self,
        root: RefU64,
        scope: &Scope,
    ) -> anyhow::Result<SubtreeBounds> {
        match self {
            Self::Service(face) => face.subtree_bounds(root, scope).await,
            Self::Store(face) => face.subtree_bounds(root).await,
        }
    }

    /// 丢掉这一面自己的查询缓存（取回工作 / 重连 / 换面前）。
    pub async fn invalidate(&self) {
        match self {
            Self::Service(face) => face.invalidate().await,
            Self::Store(face) => face.invalidate().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use plant_ui_data::RefU64;

    use super::{
        ModelInstancesReq, NoRenderableGeometry, ReadFace, ReadFaceKind, ServiceIdentity,
        is_no_renderable_geometry,
    };

    #[test]
    fn a_face_reports_the_kind_it_was_built_from() {
        assert_eq!(
            ReadFace::new(ReadFaceKind::Service).kind(),
            ReadFaceKind::Service
        );
        assert_eq!(
            ReadFace::new(ReadFaceKind::Store).kind(),
            ReadFaceKind::Store
        );
    }

    /// 两面要的根写在同一份请求里、由各自取，调用方不必知道哪一面在场：
    /// 服务供数拿 `scope_roots`（顶层 SITE 另列在 `split_sites`），库供数拿 `roots`。这里钉的是
    /// 三份各自独立、不会被谁悄悄合成一份。
    #[test]
    fn a_model_request_carries_both_root_sets() {
        let roots = [RefU64::from(20)];
        let scope_roots = [RefU64::from(7), RefU64::from(20), RefU64::from(42)];
        let split_sites = [RefU64::from(7)];
        let req = ModelInstancesReq {
            preview: None,
            roots: &roots,
            scope_roots: &scope_roots,
            split_sites: &split_sites,
            identity: ServiceIdentity {
                base: "http://127.0.0.1:8022",
                project: "SAM",
                mdb: "/MDB",
                namespace: "plant",
            },
        };
        assert_eq!(req.roots, &roots);
        assert_eq!(req.scope_roots, &scope_roots);
        assert_eq!(req.split_sites, &split_sites);
        assert_eq!(req.identity.base, "http://127.0.0.1:8022");
    }

    /// 「范围内没有已生成的模型」不是失败，是查空（ADR-0030 D1）。服务端 `QueryError`
    /// 里这个 code 大写，`ApiError::from_query` 折成小写才发；两种写法都要认，否则
    /// 服务面查空会掉进 ERROR「范围定位失败」，与 INFO 提示分道扬镳。
    #[test]
    fn an_empty_scope_code_is_recognised_in_either_case() {
        use crate::model_update_api::ApiError;
        use plant_ui::model_update::Failure;

        let api = |code: &str| {
            anyhow::Error::new(ApiError(Failure::new(
                code,
                "no published geometry for 24384/23264",
            )))
        };
        assert!(is_no_renderable_geometry(&api("no_renderable_geometry")));
        assert!(is_no_renderable_geometry(&api("NO_RENDERABLE_GEOMETRY")));
        assert!(is_no_renderable_geometry(&anyhow::Error::new(
            NoRenderableGeometry
        )));
        // 别的 code 不许冒充查空：message 里出现这个词不算，只看 code。
        assert!(!is_no_renderable_geometry(&api("internal")));
        assert!(!is_no_renderable_geometry(&anyhow::anyhow!(
            "NO_RENDERABLE_GEOMETRY: 24384/23264"
        )));
    }
}
