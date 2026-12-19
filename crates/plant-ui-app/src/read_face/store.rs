//! 库供数：读面整条直连 SurrealDB——树走 `pe` / `pe_owner`、属性走 `ATT_*`、搜索走库里的
//! 名称索引加本地 ngram 子串索引（ADR-0022 / 0023）、三维实例走 `inst_relate.anc`。
//!
//! 这是**保留档**（计划 D1）：给已落盘的 rocksdb 部署、老版本模型服务与对拍用。九条读
//! 从 v0.1.9（`4ec446f5a:crates/plant-ui-app/src/data.rs`）**逐字**接回，不顺手「改进」——
//! 改了就没有对拍的参照。服务供数有而它缺的格由 M3 在界面上标出来，这里不猜。构件的房间归属
//! （ADR-0035）是后加的一条，不是从 v0.1.9 接回的：口径跟服务供数一致（自身 + 全部后代，
//! spec 045 FR-101）。
//!
//! 它不认识模型服务：这一面从头到尾没有一条打 HTTP 读接口的路，
//! `store_face_never_touches_the_service` 钉着。命令面（生成等）本来就不在读面里。

use std::sync::mpsc;

use plant_ui_data::room::ElementRooms;
use plant_ui_data::{Attr, EleTreeNode, RefU64};

use super::{Identity, Progress, SearchOutcome, SubtreeBounds};
use crate::data::{Evt, RoomsOutcome};
use crate::model_update_api::ModelRecords;
use crate::search_index::{Scope, SearchIndex, SubstringHits};

pub struct StoreReadFace;

impl StoreReadFace {
    pub async fn subtree_bounds(&self, root: RefU64) -> anyhow::Result<SubtreeBounds> {
        let records = plant_ui_data::model_instances_with_progress(&[root], |_, _| {}).await?;
        let mut min_mm = [f32::INFINITY; 3];
        let mut max_mm = [f32::NEG_INFINITY; 3];
        let mut count = 0;
        for record in records {
            let aabb = record.world_aabb;
            let mins = [aabb.mins.coords.x, aabb.mins.coords.y, aabb.mins.coords.z];
            let maxs = [aabb.maxs.coords.x, aabb.maxs.coords.y, aabb.maxs.coords.z];
            if record.insts.is_empty()
                || (0..3).any(|i| !mins[i].is_finite() || !maxs[i].is_finite() || mins[i] > maxs[i])
            {
                continue;
            }
            for axis in 0..3 {
                min_mm[axis] = min_mm[axis].min(mins[axis]);
                max_mm[axis] = max_mm[axis].max(maxs[axis]);
            }
            count += 1;
        }
        if count == 0 {
            return Err(super::NoRenderableGeometry.into());
        }
        Ok(SubtreeBounds {
            min_mm,
            max_mm,
            model_count: count,
        })
    }
    /// 启动序列：连库、抓工程标识（`MDB` / `CURD` / `WORL` 表）。两步任一失败都算没连上。
    /// 模型服务在不在场与这一步无关（计划 D12）：树、属性、三维照常，队列面板自己报离线。
    pub async fn identity(&self) -> anyhow::Result<Identity> {
        plant_ui_data::connect().await?;
        let (project, mdb, ns, db_nums) = plant_ui_data::project_identity().await?;
        Ok(Identity {
            project,
            mdb,
            ns,
            db_nums,
            // 只有服务供数的读透形态有缓存版本；库供数的子串索引拿库水位当戳。
            cache_versions: Vec::new(),
        })
    }

    /// 也先连库：`data::ready` 把 `identity()` 与 `sites()` 并发跑（v0.1.9 是先连库再
    /// 顺序取），这一条若不自己等连接就会在 `connect()` 还没落地时打 `SUL_DB`，报
    /// 「Connection uninitialised」。`connect()` 是 `OnceCell`，第二个调用者等第一个，不重连。
    pub async fn sites(&self) -> anyhow::Result<Vec<EleTreeNode>> {
        plant_ui_data::connect().await?;
        plant_ui_data::site_nodes().await
    }

    /// 库供数说不出「这个 SITE 属于哪个库」：`site_nodes()` 回的是 `EleTreeNode`，
    /// 上面没有库号那一格。空表 = 没有可说的，模型更新面板的 SITE 列在这一面不画
    /// ——不是「这些库一个 SITE 都没有」。
    pub async fn site_dbs(&self) -> anyhow::Result<Vec<(u32, String)>> {
        Ok(Vec::new())
    }

    pub async fn children(&self, refno: RefU64) -> anyhow::Result<Vec<EleTreeNode>> {
        plant_ui_data::child_nodes(refno.into()).await
    }

    pub async fn ancestors(&self, refno: RefU64) -> anyhow::Result<Vec<RefU64>> {
        plant_ui_data::ancestor_refnos(refno.into()).await
    }

    /// `pe` 一行加 `ATT_*`。元件库（CATA）元素不入模型本体库，这里回的是空表——
    /// 那一格的定论文案由界面给（M3），这一面不替服务端说话。
    pub async fn props(&self, refno: RefU64) -> anyhow::Result<Vec<Attr>> {
        plant_ui_data::element_props(refno.into()).await
    }

    /// `room_relate` 图查询。不过镜像门：那道门要问模型服务的 `/health`，而这一面启动时已经连上
    /// 库；模型服务不在场，库里的归属照样查得到。`noun` 是界面知道的类型，层级容器靠它先拒答。
    pub async fn element_rooms(&self, refno: RefU64, noun: Option<&str>) -> RoomsOutcome {
        let rooms = async {
            plant_ui_data::connect().await?;
            plant_ui_data::room::element_rooms(refno.into(), noun).await
        };
        store_rooms_outcome(rooms.await)
    }

    pub async fn resolve_name(&self, name: &str) -> anyhow::Result<Option<RefU64>> {
        plant_ui_data::resolve_name(name).await
    }

    /// 前缀先打库（15.8ms），回来之后再查索引——子串是同步的亚毫秒查询，
    /// 排在后面既不多花时间，还能用上这期间可能刚换代的新索引。
    pub async fn search(&self, query: &str, limit: usize, index: &SearchIndex) -> SearchOutcome {
        let prefix = plant_ui_data::search_names_by_prefix(query, limit).await;
        let (substring, index_failure) = match index.search(query, limit) {
            Ok(hits) => (hits, None),
            // 查询炸了要说出来，否则界面只表现为「子串一条都没有」。
            Err(error) => (
                SubstringHits::Unavailable,
                Some(crate::logs::error_chain(&error)),
            ),
        };
        SearchOutcome {
            prefix,
            substring,
            index_failure,
        }
    }

    /// 校验戳，该开的开、该建的建；`force` = 跳过戳比对硬建（命令行 `reindex`）。
    pub async fn refresh_search_index(
        &self,
        index: SearchIndex,
        scope: Scope,
        force: bool,
        evt_tx: mpsc::Sender<Evt>,
        ctx: egui::Context,
    ) {
        index.refresh(scope, force, evt_tx, ctx).await
    }

    /// `inst_relate.anc CONTAINS $root` 一根一条，逐根报进度。`sources` 留空：这一面
    /// 没有服务端来说每个库的模型来源，那一格在库行上整格不画（ADR-0025 的 `None` 语义）。
    pub async fn model_instances(
        &self,
        roots: &[RefU64],
        progress: Progress<'_>,
    ) -> anyhow::Result<ModelRecords> {
        let records = plant_ui_data::model_instances_with_progress(roots, |done, total| {
            progress(done, total)
        })
        .await?;
        Ok(ModelRecords {
            // 库供数没有直段身份（`tubi_relate` 行折成的 `GeomInstQuery` 里没这一格）：场景里只按 refno 认。
            records: records.into_iter().map(plant_ui::ModelRecord::from).collect(),
            sources: Vec::new(),
            requests: 0,
            bytes: 0,
            lines: Vec::new(),
        })
    }

    /// 丢本进程的查询缓存：根层与库编号那两条查询带 memoize，键里没有连接本身，
    /// 不丢就是从内存里读上一次的那份。
    pub async fn invalidate(&self) {
        plant_ui_data::invalidate_all().await
    }
}

/// 库供数一条房间边都没读到时的说法。库里没有生成凭证与房间欠账可查，空表分不清「算完了、不在
/// 任何房间」与「还没算」，所以不说成「没有房间归属」（spec 045 US4）。
pub const NO_EDGES: &str = "没查到房间边：库供数查不到这份归属算完没有，判断不了它在不在房间里";

/// 库供数这一次是不是一条边都没读到。对拍拿它当空集和服务供数比；对拍只编进原生目标，
/// wasm 上它没有调用点。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn found_no_edges(outcome: &RoomsOutcome) -> bool {
    matches!(outcome, RoomsOutcome::Unavailable(reason) if reason == NO_EDGES)
}

/// 库供数的答案 → [`RoomsOutcome`]。层级容器的说法与 gen-model 的 422 `container` 同一句。
fn store_rooms_outcome(answer: anyhow::Result<ElementRooms>) -> RoomsOutcome {
    match answer {
        Ok(ElementRooms::Edges(relations)) if relations.is_empty() => {
            RoomsOutcome::Unavailable(NO_EDGES.to_owned())
        }
        Ok(ElementRooms::Edges(relations)) => RoomsOutcome::Ready(relations),
        Ok(ElementRooms::Container(noun)) => RoomsOutcome::Unavailable(format!(
            "{noun} 是层级容器，范围太大，不答房间归属：请按房间查看，或选它下面的管道 / 设备"
        )),
        Err(error) => RoomsOutcome::Failed(crate::logs::error_chain(&error)),
    }
}

#[cfg(test)]
mod tests {
    /// 库供数一条边都没读到时说「判断不了」，不画成「没有房间归属」（spec 045 US4）；层级容器与
    /// 服务端同一句拒答；有边才画列表。
    #[test]
    fn store_rooms_never_turn_no_edges_into_no_rooms() {
        use super::{NO_EDGES, found_no_edges, store_rooms_outcome};
        use crate::data::RoomsOutcome;
        use plant_ui_data::room::{ElementRooms, RoomRelation};

        let empty = store_rooms_outcome(Ok(ElementRooms::Edges(Vec::new())));
        assert_eq!(empty, RoomsOutcome::Unavailable(NO_EDGES.into()));
        assert!(found_no_edges(&empty));

        let site = store_rooms_outcome(Ok(ElementRooms::Container("SITE".into())));
        assert!(
            matches!(&site, RoomsOutcome::Unavailable(text)
                if text.starts_with("SITE 是层级容器") && text.contains("按房间查看")),
            "{site:?}"
        );
        assert!(!found_no_edges(&site));

        let relation = RoomRelation {
            room: None,
            room_num: "R301".into(),
            room_code: None,
            panel: Some(plant_ui_data::RefU64(42)), holder:None, assignment_status:None,
            inside_count: Some(8),
            center_dist: Some(1.0),
            via_member: true,
        };
        let found = store_rooms_outcome(Ok(ElementRooms::Edges(vec![relation.clone()])));
        assert_eq!(found, RoomsOutcome::Ready(vec![relation]));
        assert!(!found_no_edges(&found));
        assert!(matches!(
            store_rooms_outcome(Err(anyhow::anyhow!("库断了"))),
            RoomsOutcome::Failed(text) if text.contains("库断了")
        ));
    }

    /// 库供数从头到尾不打模型服务的读接口：这一面若哪天悄悄读了 `/tree/*` 或
    /// `/search`，就是按读面混源（ADR-0026）。
    #[test]
    fn store_face_never_touches_the_service() {
        let source = include_str!("store.rs");
        let body = source
            .split_once("#[cfg(test)]")
            .map(|(body, _)| body)
            .unwrap_or(source);
        // `ModelRecords` 这个公共返回形状可以借用，打接口的函数一个都不许出现。
        for forbidden in [
            "model_update_api::tree_roots",
            "model_update_api::tree_children",
            "model_update_api::tree_ancestors",
            "model_update_api::search_names",
            "model_update_api::element_attributes",
            "model_update_api::model_records",
            "model_update_api::dbnum_report",
            "model_update_api::service_health",
            "model_update_api::generate_model",
            "model_update_api::element_rooms",
            "require_mirror_feature",
            "base_url(",
        ] {
            assert!(
                !body.contains(forbidden),
                "store.rs 打了模型服务的接口：{forbidden}"
            );
        }
        // 这几条读确实都在，不是把哪一条留给了别人（清点那两条——`generated_scope` /
        // `nouns_of`——随旧逐根流水退役，ADR-0030 D2）。
        for expected in [
            "plant_ui_data::connect()",
            "plant_ui_data::project_identity()",
            "plant_ui_data::site_nodes()",
            "plant_ui_data::child_nodes(",
            "plant_ui_data::ancestor_refnos(",
            "plant_ui_data::element_props(",
            "plant_ui_data::room::element_rooms(",
            "plant_ui_data::resolve_name(",
            "plant_ui_data::search_names_by_prefix(",
            "plant_ui_data::model_instances_with_progress(",
            "plant_ui_data::invalidate_all()",
        ] {
            assert!(body.contains(expected), "store.rs 少了库读调用：{expected}");
        }
    }

    /// 启动序列把 `identity()` 与 `sites()` 并发跑，两条都得自己把连接等到手——只在
    /// `identity()` 里连，`sites()` 就会抢在连接落地前打库（实机：`PLANT_READ_FACE=store`
    /// 启动报「Connection uninitialised」）。
    #[test]
    fn identity_and_sites_each_wait_for_the_connection() {
        let source = include_str!("store.rs");
        for method in ["pub async fn identity(", "pub async fn sites("] {
            let body = source
                .split_once(method)
                .expect(method)
                .1
                .split_once("\n    }\n")
                .expect("方法结尾")
                .0;
            assert!(
                body.contains("plant_ui_data::connect().await?"),
                "{method} 没有先等连接"
            );
        }
    }
}
