//! 服务供数：读面整条经 gen-model 的 HTTP 接口——树走 `/tree/*`（e3d-io 直读 + 内存骨架）、
//! 属性走 `/element/attributes`（e3d-io）、搜索走 `/search`（服务端快照 NAME 索引）、
//! 三维实例走 `/model/records`（按 dbnum 分桶、一桶一源，ADR-0025）、构件的房间归属走
//! `/element/rooms`（ADR-0035）。
//!
//! 它不认识 SurrealDB：这一面从头到尾没有一条打库的路，`service_face_never_touches_the_store`
//! 钉着。地址每次调用时取 `model_update_api::base_url()`，与设置窗那一格同步。

use std::collections::HashMap;
use std::sync::mpsc;

use futures::future::join_all;
use plant_ui::ModelLineBatch;

use plant_ui::task_queue::DbnumReport;
use plant_ui_data::{Attr, EleTreeNode, RefU64};

use super::{Identity, ModelInstancesReq, Progress, SearchOutcome, ServiceIdentity, SubtreeBounds};
use crate::data::{Evt, RoomsOutcome, SEARCH_LIMIT};
use crate::model_update_api::{self, ModelRecords, ModelRecordsRequest};
use crate::search_index::{Scope, SearchIndexState, SubstringHits};

pub struct ServiceReadFace;

async fn load_lines(
    roots: &[RefU64],
    identity: ServiceIdentity<'_>,
) -> anyhow::Result<Vec<ModelLineBatch>> {
    model_update_api::model_lines(
        identity.base,
        roots,
        identity.project,
        identity.mdb,
        identity.namespace,
    )
    .await
}

// 线框最多三组在途，按请求顺序归位。避免把有借用的异步闭包保留在跨线程的模型任务里。
async fn load_scope_lines(
    roots: &[RefU64],
    identity: ServiceIdentity<'_>,
) -> Vec<Vec<ModelLineBatch>> {
    const LIMIT: usize = model_update_api::MAX_MODEL_RECORDS_ROOTS;
    let mut scopes = Vec::with_capacity(roots.len());
    for window in roots.chunks(3 * LIMIT) {
        let chunks = window.chunks(LIMIT);
        let results = join_all(chunks.clone().map(|chunk| load_lines(chunk, identity))).await;
        for (chunk, result) in chunks.zip(results) {
            if let Some(lines) = result.ok().and_then(|lines| split_scope_lines(chunk, lines)) {
                scopes.extend(lines);
                continue;
            }
            // PML1 只带生成根。祖先查到子根或批量失败时只补查该组，仍允许实体单独显示。
            for group in chunk.chunks(6) {
                let retries = group.chunks(1).map(|single| load_lines(single, identity));
                scopes.extend(join_all(retries).await.into_iter().map(Result::unwrap_or_default));
            }
        }
    }
    scopes
}

fn split_scope_lines(
    roots: &[RefU64],
    lines: Vec<ModelLineBatch>,
) -> Option<Vec<Vec<ModelLineBatch>>> {
    let indices: HashMap<_, _> = roots.iter().enumerate().map(|(i, r)| (*r, i)).collect();
    if indices.len() != roots.len() {
        return None;
    }
    let mut scopes = vec![Vec::new(); roots.len()];
    for batch in lines {
        scopes[*indices.get(&batch.root)?].push(batch);
    }
    Some(scopes)
}

impl ServiceReadFace {
    pub async fn subtree_bounds(
        &self,
        root: RefU64,
        scope: &Scope,
    ) -> anyhow::Result<SubtreeBounds> {
        let reply = model_update_api::query(
            &self.base(),
            &scope.project,
            &scope.mdb,
            &scope.ns,
            "model.spatial.bounds",
            serde_json::json!({"refno": root.to_string().replace('_', "/"), "scope": "subtree"}),
        )
        .await?;
        let value = reply.result;
        let min_mm = serde_json::from_value(
            value
                .get("min_mm")
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("missing min_mm"))?,
        )?;
        let max_mm = serde_json::from_value(
            value
                .get("max_mm")
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("missing max_mm"))?,
        )?;
        anyhow::ensure!(
            value.get("scope").and_then(|v| v.as_str()) == Some("subtree"),
            "服务未返回子树范围，请更新模型服务"
        );
        let model_count = value
            .get("model_count")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| anyhow::anyhow!("missing model_count"))?
            as usize;
        if model_count == 0 {
            return Err(super::NoRenderableGeometry.into());
        }
        let min_mm: [f32; 3] = min_mm;
        let max_mm: [f32; 3] = max_mm;
        anyhow::ensure!(
            (0..3)
                .all(|i| min_mm[i].is_finite() && max_mm[i].is_finite() && min_mm[i] <= max_mm[i]),
            "invalid subtree bounds"
        );
        Ok(SubtreeBounds {
            min_mm,
            max_mm,
            model_count,
        })
    }
    fn base(&self) -> String {
        model_update_api::base_url()
    }

    /// 启动序列只依赖 gen-model 核心 API（`/health` + `/dbnums`）；镜像离线不阻断树、属性与三维。
    pub async fn identity(&self) -> anyhow::Result<Identity> {
        let base = self.base();
        let (health, report) = futures::try_join!(
            model_update_api::service_health(&base),
            model_update_api::dbnum_report(&base),
        )?;
        let (db_nums, cache_versions) = desi_dbnums(&report);
        Ok(Identity {
            project: health.project,
            mdb: health.mdb.unwrap_or_else(|| "/ALL".into()),
            ns: health.namespace.unwrap_or_default(),
            db_nums,
            cache_versions,
        })
    }

    pub async fn sites(&self) -> anyhow::Result<Vec<EleTreeNode>> {
        model_update_api::tree_roots(&self.base()).await
    }

    pub async fn site_dbs(&self) -> anyhow::Result<Vec<(u32, String)>> {
        model_update_api::tree_root_dbs(&self.base()).await
    }

    pub async fn children(&self, refno: RefU64) -> anyhow::Result<Vec<EleTreeNode>> {
        model_update_api::tree_children(&self.base(), refno).await
    }

    pub async fn children_resolved(
        &self,
        refno: RefU64,
    ) -> anyhow::Result<model_update_api::TreeLevel> {
        model_update_api::tree_children_resolved(&self.base(), refno).await
    }

    pub async fn group_roots(&self) -> anyhow::Result<Vec<EleTreeNode>> {
        model_update_api::tree_group_roots(&self.base()).await
    }

    pub async fn ancestors(&self, refno: RefU64) -> anyhow::Result<Vec<RefU64>> {
        match model_update_api::tree_ancestors(&self.base(), refno).await {
            Ok(chain) => Ok(chain),
            // 业务级 `not_found` 表示该参考号不在当前索引中（不存在或已在最新保存中删除），
            // 与库供数返回空链同口径收口；真正的路由缺失（HTTP 404 纯文本）、5xx 或超时仍按 Err 上报（#23）。
            Err(error) if is_ancestor_target_not_found(&error) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub async fn props(&self, refno: RefU64, scope: &Scope) -> anyhow::Result<Vec<Attr>> {
        model_update_api::element_attributes(
            &self.base(),
            refno,
            &scope.project,
            &scope.mdb,
            &scope.ns,
        )
        .await
    }

    /// 归属口径（自身加全部后代、强度排序、面板在册与否）由服务端一处定义，这里只问、只分型。
    pub async fn element_rooms(&self, refno: RefU64, scope: &Scope) -> RoomsOutcome {
        let reply = model_update_api::element_rooms(
            &self.base(),
            refno,
            &scope.project,
            &scope.mdb,
            &scope.ns,
        )
        .await;
        crate::data::classify_element_rooms(
            reply.map_err(|error| model_update_api::failure_of(&error)),
        )
    }

    /// 服务端没有单独的「按名取一个」接口：搜一页再挑出大小写不敏感的精确命中。
    pub async fn resolve_name(&self, name: &str) -> anyhow::Result<Option<RefU64>> {
        model_update_api::search_names(&self.base(), name, SEARCH_LIMIT)
            .await
            .map(|hits| {
                hits.into_iter()
                    .find(|hit| hit.name.eq_ignore_ascii_case(name.trim()))
                    .map(|hit| hit.refno)
            })
    }

    /// gen-model 的快照 NAME 索引已经是子串索引，前缀那一路直接吃它；不再从库构建
    /// 第二份本地时点，子串那一路恒「不提供」。
    pub async fn search(&self, query: &str, limit: usize) -> SearchOutcome {
        SearchOutcome {
            prefix: model_update_api::search_names(&self.base(), query, limit).await,
            substring: SubstringHits::Unavailable,
            index_failure: None,
        }
    }

    /// 这一面没有本地子串索引可开可建：搜索由服务端的 epoch 钉住的 NAME 索引供给。
    pub async fn refresh_search_index(&self, evt_tx: mpsc::Sender<Evt>, ctx: egui::Context) {
        let _ = evt_tx.send(Evt::SearchIndex(SearchIndexState::Off));
        ctx.request_repaint();
    }

    /// 以 `scope_roots` 里的每一个为祖先问 `/model/records`（服务端按祖先回答子树里已生成
    /// 的全部实例，gen-model ADR-086；没生成过是 200 空）。列在 `split_sites` 的顶层 SITE 先
    /// `tree/children` 拆成 ZONE、按成员有界并发取（成员多时打包，计划 T1 / T2），进度按成员报；
    /// 其余目标整批一次回、不报进度。
    pub async fn model_instances(
        &self,
        req: &ModelInstancesReq<'_>,
        progress: Progress<'_>,
    ) -> anyhow::Result<ModelRecords> {
        let identity = req.identity;
        let mut records = model_update_api::model_records(
            identity.base,
            &ModelRecordsRequest {
                scope_roots: req.scope_roots,
                split_sites: req.split_sites,
                project: identity.project,
                mdb: identity.mdb,
                namespace: identity.namespace,
            },
            progress,
            req.preview,
        )
        .await?;
        // 能力探测门控的 3D 线框拉取：老后端静默跳过，失败不阻塞实体显示。
        if let Ok(lines) = model_update_api::model_lines(
            identity.base,
            req.scope_roots,
            identity.project,
            identity.mdb,
            identity.namespace,
        )
        .await
        {
            records.lines = lines;
        }
        Ok(records)
    }

    /// 房间/多选的范围彼此独立，同时取实体和线框。先按根拆包，不能把并集缓存给每个眼睛。
    pub async fn model_scopes(
        &self,
        roots: &[RefU64],
        identity: ServiceIdentity<'_>,
        progress: Progress<'_>,
    ) -> Vec<anyhow::Result<ModelRecords>> {
        let req = ModelRecordsRequest {
            scope_roots: roots,
            split_sites: &[],
            project: identity.project,
            mdb: identity.mdb,
            namespace: identity.namespace,
        };
        let (mut records, lines) = futures::join!(
            model_update_api::model_records_by_scope(identity.base, &req, progress),
            load_scope_lines(roots, identity),
        );
        for (result, batches) in records.iter_mut().zip(lines) {
            if let Ok(loaded) = result {
                loaded.lines = batches;
            }
        }
        records
    }

    /// 这一面没有进程内缓存：每次读都是一次往返。
    pub async fn invalidate(&self) {}
}

/// `/dbnums` 里本期执行范围的设计库，以及读透形态下它们的缓存版本。
///
/// 读透形态（`data_face = read-through`）连 ISOD 一起算，并带回 `(dbnum, cache_epoch,
/// cached_pe_rows)` 给子串索引当戳；摄入形态只收 DESI、版本表为空。两种形态都不收
/// `not_in_project` 的行——MDB 声明了、项目目录里却没有的库，本期够不着。
fn desi_dbnums(report: &DbnumReport) -> (Vec<u32>, Vec<(u32, u64, u64)>) {
    let read_through = report.data_face.eq_ignore_ascii_case("read-through");
    let db_nums: Vec<u32> = report
        .dbnums
        .iter()
        .filter(|row| !row.not_in_project)
        .filter(|row| {
            row.db_type.eq_ignore_ascii_case("DESI")
                || (read_through && row.db_type.eq_ignore_ascii_case("ISOD"))
        })
        .map(|row| row.dbnum)
        .collect();
    let cache_versions = if read_through {
        report
            .dbnums
            .iter()
            .filter(|row| db_nums.contains(&row.dbnum))
            .map(|row| (row.dbnum, row.cache_epoch, row.cached_pe_rows))
            .collect()
    } else {
        Vec::new()
    };
    (db_nums, cache_versions)
}

fn is_ancestor_target_not_found(error: &anyhow::Error) -> bool {
    model_update_api::failure_of(error).code == "not_found"
}

#[cfg(test)]
mod tests {
    use plant_ui::task_queue::{DbnumReport, DbnumStatus};

    use super::{desi_dbnums, split_scope_lines};
    use plant_ui::{LineKind, ModelLineBatch};
    use plant_ui_data::RefU64;

    #[test]
    fn grouped_lines_keep_all_kinds_and_refuse_ambiguous_descendants() {
        let roots = [RefU64(1), RefU64(2), RefU64(3)];
        let line = |root, kind| ModelLineBatch {
            root,
            dbnum: 1,
            kind,
            entry_count: 1,
            segment_count: 1,
            world_bounds: [[0.0; 3]; 2],
            points: vec![0.0; 6],
        };
        let lines = vec![
            line(roots[2], LineKind::Terrain),
            line(roots[0], LineKind::Node),
            line(roots[2], LineKind::Centreline),
        ];
        let split = split_scope_lines(&roots, lines.clone()).unwrap();
        assert_eq!(split[0], [lines[1].clone()]);
        assert!(split[1].is_empty());
        assert_eq!(split[2], [lines[0].clone(), lines[2].clone()]);
        assert!(split_scope_lines(&roots[..2], lines).is_none());
        assert!(split_scope_lines(&[roots[0], roots[0]], Vec::new()).is_none());
    }

    fn row(dbnum: u32, db_type: &str, epoch: u64, rows: u64, not_in_project: bool) -> DbnumStatus {
        DbnumStatus {
            dbnum,
            db_type: db_type.to_owned(),
            cache_epoch: epoch,
            cached_pe_rows: rows,
            not_in_project,
            ..Default::default()
        }
    }

    #[test]
    fn read_through_counts_isod_and_carries_cache_versions() {
        let report = DbnumReport {
            data_face: "read-through".into(),
            dbnums: vec![
                row(7997, "DESI", 3, 400, false),
                row(7999, "ISOD", 1, 12, false),
                row(5052, "CATA", 9, 99, false),
                row(8004, "DESI", 2, 7, true),
            ],
        };
        let (db_nums, cache_versions) = desi_dbnums(&report);
        assert_eq!(db_nums, vec![7997, 7999]);
        assert_eq!(cache_versions, vec![(7997, 3, 400), (7999, 1, 12)]);
    }

    #[test]
    fn ingest_keeps_only_desi_and_no_cache_versions() {
        let report = DbnumReport {
            data_face: "ingest".into(),
            dbnums: vec![
                row(7997, "DESI", 3, 400, false),
                row(7999, "ISOD", 1, 12, false),
                row(8004, "DESI", 2, 7, true),
            ],
        };
        let (db_nums, cache_versions) = desi_dbnums(&report);
        assert_eq!(db_nums, vec![7997]);
        assert!(cache_versions.is_empty());
    }

    /// 服务供数从头到尾不打库：这一面若哪天悄悄读了 SurrealDB，就是按读面混源（ADR-0026）。
    #[test]
    fn service_face_never_touches_the_store() {
        let source = include_str!("service.rs");
        let body = source
            .split_once("#[cfg(test)]")
            .map(|(body, _)| body)
            .unwrap_or(source);
        for forbidden in [
            "plant_ui_data::site_nodes",
            "plant_ui_data::child_nodes",
            "plant_ui_data::ancestor_refnos",
            "plant_ui_data::element_props",
            "plant_ui_data::resolve_name",
            "plant_ui_data::search_names_by_prefix",
            "plant_ui_data::model_instances",
            "plant_ui_data::generated_scope",
            "plant_ui_data::nouns_of",
            "plant_ui_data::project_identity",
            "plant_ui_data::connect",
            "plant_ui_data::invalidate_all",
        ] {
            assert!(!body.contains(forbidden), "service.rs 打了库：{forbidden}");
        }
    }

    /// 业务级 `not_found`（元素不存在或已删除）按空链收口；缺路由（`route_missing`）与 5xx 仍作故障上报（#23）。
    #[test]
    fn ancestor_not_found_distinguishes_missing_element_from_missing_route_or_fault() {
        use crate::model_update_api::{ApiError, ROUTE_MISSING};
        use plant_ui::model_update::Failure;

        let missing_el = anyhow::Error::new(ApiError(Failure::new(
            "not_found",
            "dbnum 8000 的索引里没有 24384/999999",
        )));
        assert!(super::is_ancestor_target_not_found(&missing_el));

        let missing_route =
            anyhow::Error::new(ApiError(Failure::new(ROUTE_MISSING, "HTTP 404: Not Found")));
        assert!(!super::is_ancestor_target_not_found(&missing_route));

        let timeout = anyhow::Error::new(ApiError(Failure::new("timeout", "请求超时")));
        assert!(!super::is_ancestor_target_not_found(&timeout));
    }
}
