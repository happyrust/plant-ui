//! 房间树取数（plant3d-web「房间」页签移植，ADR 0068；计划 `docs/plans/2026-10-25-room-tree-port-plannotator.md`
//! 阶段一）：gen-model `GET /api/v1/spatial/rooms` 与 `GET /api/v1/spatial/rooms/{a_b}/tree?tubes=1`。
//!
//! 契约类型在 [`plant_ui::room_tree`]——绘制层要拿它展平成行，所以契约放那边；这里只做取数与错误分型。
//! 服务就是设置窗那一格「模型服务」（`model_update_api::base_url()`），身份三格随 query 带上（与
//! `dbnum_model_roots` 同法，服务端按 `resolve_identity` 校对）；`tubes=1` 恒带，老服务端不认就没有
//! `total_tube_count`，绘制层按响应里有没有那些键画。
//!
//! 不走读面：树是服务端聚合的（单元根派生、跨房去重、直段补全），库供数没有第二条路（计划 D2）；
//! 库供数下宿主根本不调这里，面板显一句注释。

use aios_core::RefU64;
use plant_ui::room_tree::{LeafSelector, RoomsResponse, TreeResponse};

use crate::model_update_api;

// 同一聚合路由服务于树、补叶和聚焦。AMS R320 聚合 5 千余候选在本地约 25 秒，
// 不能让树在普通 GET 的 15 秒处先于明细超时。其它 API 仍用各自的时限。
pub(crate) const ROOM_TREE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// 一次取数失败的分型。界面按型给出路，不解析 message 字符串（S2-D）。
#[derive(Debug, Clone, PartialEq)]
pub enum SpatialError {
    /// 连不上、超时、504：服务够不着，直接重试即可。
    Unreachable(String),
    /// 老服务端没有这条路由（404 / 405）：整面板注释「当前服务端没有房间接口」，不重试。
    Unsupported(String),
    /// 这间房从没生成过面板模型（树路由 404）。
    RoomNotFound(String),
    /// 其余服务端错误，`code` 原样带出（400 refno 写法 / 不在册、422 房间体制未就绪、500…）。
    Service { code: String, message: String },
}

impl std::fmt::Display for SpatialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(message) => write!(f, "模型服务够不着（可直接重试）：{message}"),
            Self::Unsupported(_) => f.write_str("当前服务端没有房间接口（/api/v1/spatial/rooms）"),
            Self::RoomNotFound(_) => f.write_str("这间房还没生成过面板模型，答不出它的树"),
            Self::Service { code, message } => write!(f, "{code}：{message}"),
        }
    }
}

impl std::error::Error for SpatialError {}

/// 服务身份三格，随 query 带上。空串不发（服务端按 `Option` 收，没给就不校）。
#[derive(Debug, Clone, Default)]
pub struct Identity {
    pub project: String,
    pub mdb: String,
    pub namespace: String,
}

impl Identity {
    pub(super) fn query(&self) -> Vec<(&'static str, String)> {
        [
            ("project", &self.project),
            ("mdb", &self.mdb),
            ("namespace", &self.namespace),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| (key, model_update_api::urlencode(value)))
        .collect()
    }
}

pub(super) fn query_string(pairs: &[(&str, String)]) -> String {
    let body = pairs
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    if body.is_empty() {
        String::new()
    } else {
        format!("?{body}")
    }
}

/// 面板登记和首次展开只要清单，不能让可选的归属统计卡住整棵树。
fn rooms_path(identity: &Identity) -> String {
    format!("/api/v1/spatial/rooms{}", query_string(&identity.query()))
}

fn counts_path(identity: &Identity) -> String {
    let mut pairs = identity.query();
    pairs.push(("member_counts", "1".to_owned()));
    format!("/api/v1/spatial/rooms{}", query_string(&pairs))
}

/// `GET /api/v1/spatial/rooms/{a_b}/tree?tubes=1[&unit=a_b | &other_noun=NOUN]` 的路径。
/// 路径里的房间 refno 用 `a_b`（下划线形态，URL 安全），选择器里的单元 refno 同。
pub fn room_tree_path(identity: &Identity, room: RefU64, only: Option<&LeafSelector>) -> String {
    tree_path(identity, room, only, true)
}

/// 房间浏览器仅列可独立定位的构件。隐式管段没有独立参考号，仍由房间树展示。
pub(crate) fn member_tree_path(identity: &Identity, room: RefU64) -> String {
    tree_path(identity, room, None, false)
}

fn tree_path(
    identity: &Identity,
    room: RefU64,
    only: Option<&LeafSelector>,
    tubes: bool,
) -> String {
    let mut pairs = identity.query();
    pairs.push(("tubes", if tubes { "1" } else { "0" }.to_owned()));
    match only {
        Some(LeafSelector::Unit(unit)) => pairs.push(("unit", unit.to_string())),
        Some(LeafSelector::OtherNoun(noun)) => {
            pairs.push(("other_noun", model_update_api::urlencode(noun)))
        }
        None => {}
    }
    format!(
        "/api/v1/spatial/rooms/{}/tree{}",
        room,
        query_string(&pairs)
    )
}
/// 在册房间清单 + 房间体制状态。
pub async fn rooms(base: &str, identity: &Identity) -> Result<RoomsResponse, SpatialError> {
    model_update_api::get::<RoomsResponse>(base, &rooms_path(identity))
        .await
        .map_err(|error| classify(&error, true))
}

/// 先交付在册清单。计数是同一项目、同一版房间定义的可选补充，失败不撤回清单。
pub async fn list_then_count(
    base: &str,
    identity: &Identity,
    publish: impl FnOnce(Result<RoomsResponse, SpatialError>) -> bool,
) -> Option<RoomsResponse> {
    let list = rooms(base, identity).await;
    let wants_counts = list.as_ref().is_ok_and(|response| {
        matches!(
            response.status.as_str(),
            plant_ui::room_tree::STATUS_READY | plant_ui::room_tree::STATUS_DEGRADED
        ) && response
            .rooms
            .iter()
            .any(|room| room.panel_count > 0 && room.member_count.is_none())
    });
    if !publish(list) || !wants_counts {
        return None;
    }
    // 服务端最多统计 15 秒。为传输和序列化留余量，常规查询的超时不变。
    model_update_api::get_with_timeout(
        base,
        &counts_path(identity),
        std::time::Duration::from_secs(20),
    )
    .await
    .ok()
}

pub async fn overview_then_count(
    base: &str,
    identity: &Identity,
    publish: impl FnOnce(Result<crate::room_catalog::Overview, SpatialError>) -> bool,
) -> Option<RoomsResponse> {
    use crate::room_catalog::Overview;
    let path = format!("/api/v1/rooms/overview{}", query_string(&identity.query()));
    let list = model_update_api::get_with_timeout::<Overview>(
        base,
        &path,
        std::time::Duration::from_secs(60),
    )
    .await
    .map_err(|e| classify(&e, true));
    if matches!(&list, Err(SpatialError::Unsupported(_))) {
        return list_then_count(base, identity, |r| {
            publish(r.map(|registry| Overview {
                assignment_revision:None,
                registry,
                details: Default::default(),
            }))
        })
        .await;
    }
    let count = list.as_ref().is_ok_and(|r| {
        r.registry
            .rooms
            .iter()
            .any(|item| item.panel_count > 0 && item.member_count.is_none())
    });
    if !publish(list) || !count {
        return None;
    }
    model_update_api::get_with_timeout(
        base,
        &counts_path(identity),
        std::time::Duration::from_secs(20),
    )
    .await
    .ok()
}

/// 一间房的层级树；`only` 给了就是补一组叶子（响应同形，`inlined` 说是哪组）。
pub async fn room_tree(
    base: &str,
    identity: &Identity,
    room: RefU64,
    only: Option<&LeafSelector>,
) -> Result<TreeResponse, SpatialError> {
    model_update_api::get_with_timeout(base, &room_tree_path(identity, room, only), ROOM_TREE_TIMEOUT)
        .await
        .map_err(|error| classify(&error, false))
}

/// 把 `model_update_api` 的包封分型。`listing` = 是清单那条路由：它的 404 是「老服务端没有这条路由」，
/// 而树路由的 404 是「这间房没生成过面板模型」（路由在、房间不在）。
fn classify(error: &anyhow::Error, listing: bool) -> SpatialError {
    let failure = model_update_api::failure_of(error);
    if failure.code == "timeout" {
        return SpatialError::Unreachable(failure.message);
    }
    if model_update_api::endpoint_missing(error) {
        return if listing {
            SpatialError::Unsupported(failure.message)
        } else {
            SpatialError::RoomNotFound(failure.message)
        };
    }
    SpatialError::Service {
        code: failure.code,
        message: failure.message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plant_ui::model_update::Failure;

    fn identity() -> Identity {
        Identity {
            project: "AMS".into(),
            mdb: "/ALL".into(),
            namespace: "ams".into(),
        }
    }

    fn failure(code: &str, message: &str) -> anyhow::Error {
        anyhow::Error::new(model_update_api::ApiError(Failure::new(code, message)))
    }

    #[test]
    fn the_registry_and_first_room_list_do_not_wait_for_member_counts() {
        assert_eq!(rooms_path(&Identity::default()), "/api/v1/spatial/rooms");
        assert_eq!(
            rooms_path(&identity()),
            "/api/v1/spatial/rooms?project=AMS&mdb=%2FALL&namespace=ams"
        );
    }

    #[test]
    fn the_paths_carry_identity_and_always_ask_for_tubes() {
        assert_eq!(
            counts_path(&identity()),
            "/api/v1/spatial/rooms?project=AMS&mdb=%2FALL&namespace=ams&member_counts=1"
        );
        let room = RefU64::from_two_nums(24384, 12);
        assert_eq!(
            room_tree_path(&identity(), room, None),
            "/api/v1/spatial/rooms/24384_12/tree?project=AMS&mdb=%2FALL&namespace=ams&tubes=1"
        );
        assert_eq!(
            room_tree_path(
                &Identity::default(),
                room,
                Some(&LeafSelector::Unit(RefU64::from_two_nums(24384, 99)))
            ),
            "/api/v1/spatial/rooms/24384_12/tree?tubes=1&unit=24384_99"
        );
        assert_eq!(
            room_tree_path(
                &Identity::default(),
                room,
                Some(&LeafSelector::OtherNoun("PANE".into()))
            ),
            "/api/v1/spatial/rooms/24384_12/tree?tubes=1&other_noun=PANE"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn list_is_published_before_the_optional_count_request_can_fail() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (sent, published) = mpsc::channel();
        let (observed, requests) = mpsc::channel();
        std::thread::spawn(move || {
            for counts in [false, true] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut lines = BufReader::new(&socket).lines();
                let path = lines.next().unwrap().unwrap();
                assert_eq!(path.contains("member_counts=1"), counts);
                assert!(path.contains("project=AMS&mdb=%2FALL&namespace=ams"));
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let (status, body) = if counts {
                    assert_eq!(published.try_recv().unwrap(), 1);
                    ("504 Gateway Timeout", "{}")
                } else {
                    (
                        "200 OK",
                        r#"{"status":"ready","rooms":[{"refno":"1_1","room_num":"R1","panel_count":1}]}"#,
                    )
                };
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                observed.send(counts).unwrap();
            }
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let counts = rt.block_on(list_then_count(&base, &identity(), |reply| {
            sent.send(reply.unwrap().rooms.len()).unwrap();
            true
        }));
        assert!(counts.is_none());
        assert!(!requests.recv_timeout(Duration::from_secs(3)).unwrap());
        assert!(requests.recv_timeout(Duration::from_secs(3)).unwrap());
    }

    #[test]
    fn the_two_kinds_of_404_stay_apart_and_timeouts_are_unreachable() {
        let missing = failure("not_found", "no such route");
        assert!(matches!(
            classify(&missing, true),
            SpatialError::Unsupported(_)
        ));
        assert!(matches!(
            classify(&missing, false),
            SpatialError::RoomNotFound(_)
        ));
        let timeout = failure("timeout", "connection refused");
        assert!(matches!(
            classify(&timeout, false),
            SpatialError::Unreachable(_)
        ));
        let precondition = failure("precondition", "rooms unavailable");
        assert_eq!(
            classify(&precondition, false),
            SpatialError::Service {
                code: "precondition".into(),
                message: "rooms unavailable".into()
            }
        );
        assert_eq!(
            SpatialError::RoomNotFound(String::new()).to_string(),
            "这间房还没生成过面板模型，答不出它的树"
        );
    }
}

use plant_ui::room_range::{
    self as range, Ids, Measurement, Origin, Page, Query, Response, Search, Sort, parse_id,
};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct TreePage {
    #[serde(flatten)]
    tree: TreeResponse,
    leaf_pages: Option<usize>,
    #[serde(default)]
    truncated_candidates: bool,
}
#[derive(Clone, Copy)]
enum Route<'a> {
    List,
    Ids,
    Tree(Option<&'a LeafSelector>),
    Batch(usize),
}
fn path(identity: &Identity, q: &Query, route: Route<'_>) -> String {
    let mut pairs = identity.query();
    pairs.push(("radius", (q.metres * 1000.).round().to_string()));
    pairs.push(("shape", if q.cube { "cube" } else { "sphere" }.into()));
    match q.origin {
        Origin::Point(p) => {
            for (k, v) in ["x", "y", "z"].into_iter().zip(p) {
                pairs.push((k, v.to_string()))
            }
        }
        Origin::Object(r, _) | Origin::Selected(r) => {
            pairs.push(("refno", r.to_string()));
            pairs.push(("include_self", "false".into()));
            if matches!(q.origin, Origin::Object(_, true)) {
                pairs.push(("source_mode", "bran_centerline".into()))
            }
        }
    }
    let rooms = q
        .rooms
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let specs = q
        .specs
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    for (k, v) in [
        ("rooms", rooms.trim()),
        ("spec_values", specs.trim()),
        ("nouns", q.nouns.trim()),
        ("keyword", q.keyword.trim()),
    ] {
        if !v.is_empty() {
            pairs.push((k, model_update_api::urlencode(v)))
        }
    }
    if q.negative {
        pairs.push(("include_negative", "true".into()))
    }
    let suffix = match route {
        Route::List | Route::Ids => {
            pairs.push(("dedup_refno", "true".into()));
            if matches!(route, Route::Ids) {
                "/refnos"
            } else {
                pairs.push((
                    "sort",
                    match q.sort {
                        Sort::Spec => "spec_distance",
                        Sort::Name => "name",
                        Sort::Distance => "distance",
                    }
                    .into(),
                ));
                pairs.push(("page", q.page.to_string()));
                pairs.push(("per_page", if q.list { q.size } else { 1 }.to_string()));
                ""
            }
        }
        _ => {
            pairs.push(("tubes", "1".into()));
            if q.intersections && !q.list {
                pairs.push(("include_intersecting_rooms", "1".into()))
            }
            match route {
                Route::Tree(Some(LeafSelector::Unit(r))) => pairs.push(("unit", r.to_string())),
                Route::Tree(Some(LeafSelector::OtherNoun(n))) => {
                    pairs.push(("other_noun", model_update_api::urlencode(n)))
                }
                Route::Batch(p) => pairs.push(("leaf_page", p.to_string())),
                _ => (),
            }
            "/tree"
        }
    };
    format!("/api/v1/spatial/nearby{suffix}{}", query_string(&pairs))
}
#[derive(Debug)]
enum Failure {
    Changed,
    Invalid(String),
}
impl From<String> for Failure {
    fn from(e: String) -> Self {
        Self::Invalid(e)
    }
}
async fn read<T: serde::de::DeserializeOwned>(base: &str, url: &str) -> Result<T, String> {
    model_update_api::get_with_timeout(base, url, std::time::Duration::from_secs(30))
        .await
        .map_err(|e| {
            let f = model_update_api::failure_of(&e);
            let hint = match f.code.as_str() {
                model_update_api::ROUTE_MISSING => "服务版本不支持此查询，请更新模型服务",
                "not_found" => "请检查构件编号、模型包围盒和网格",
                "spatial_not_ready" => "空间索引尚未就绪，请稍后重试",
                "timeout" => "查询超时或服务不可达，请缩小半径后重试",
                "precondition" => "请检查房间体系、所选房间或构件条件",
                _ => "空间查询失败",
            };
            format!("{hint}（{}）{}", f.code, f.message)
        })
}
struct Client<'a> {
    base: &'a str,
    identity: &'a Identity,
    job: &'a Search,
}
impl Client<'_> {
    async fn get<T: serde::de::DeserializeOwned>(&self, r: Route<'_>) -> Result<T, Failure> {
        Ok(read(self.base, &path(self.identity, &self.job.query, r)).await?)
    }
    async fn load(&self, retry: bool) -> Result<Response, Failure> {
        let job = self.job;
        let q = &job.query;
        let mut out = Response {
            resolved: Some(q.origin.clone()),
            ..Default::default()
        };
        let mut tree = if q.list {
            None
        } else {
            let tree: TreePage = self.get(Route::Tree(job.only.as_ref())).await?;
            if tree.truncated_candidates {
                out.notes.push("候选达到上限，请缩小半径".into());
            }
            if !retry && job.previous.tree.is_some() && job.previous.tree != tree.tree.tree_revision
            {
                return Err(Failure::Changed);
            }
            if job.complete
                && !retry
                && (job.previous.hits != tree.tree.match_revision
                    || job.previous.tree != tree.tree.tree_revision)
            {
                return Err(Failure::Changed);
            }
            if job.only.is_some() && !retry {
                if job.previous.hits != tree.tree.match_revision {
                    return Err(Failure::Changed);
                }
                if tree.tree.tree_revision.is_none() || tree.tree.match_revision.is_none() {
                    return Err(Failure::Invalid(
                        "旧服务缺少明细版本，请更新或缩小范围".into(),
                    ));
                }
                let expected = job.only.as_ref().map(|sel| match sel {
                    LeafSelector::Unit(id) => format!("unit:{id}"),
                    LeafSelector::OtherNoun(noun) => format!("other_noun:{noun}"),
                });
                if tree.tree.inlined != expected && !tree.tree.leaves_inline {
                    return Err(Failure::Invalid("该组明细未返回，请重试".into()));
                }
                if !tree.tree.leaves_inline {
                    out.tree = Some(tree.tree);
                    return Ok(out);
                }
            }
            Some(tree.tree)
        };
        let mut page: Page = self.get(Route::List).await?;
        if matches!(q.origin, Origin::Selected(_)) {
            out.notes
                .push("子树包围盒不可用，已按编号从空间索引解析中心".into());
        }
        if let Some(t) = &tree
            && t.total_tube_count.is_none()
        {
            out.notes.push("当前服务未提供直管信息".into());
        }
        if page.truncated_candidates {
            out.notes.push("候选结果已截断，请缩小范围".into());
        }
        if !retry && job.previous.hits.is_some() && job.previous.hits != page.match_revision {
            return Err(Failure::Changed);
        }
        if let Some(t) = &tree
            && (t.match_revision != page.match_revision || t.total_count != page.total_count)
        {
            return Err(Failure::Changed);
        }
        let mut ids: Ids = if page.match_revision.is_none() {
            out.notes
                .push("旧服务缺少版本信息，批量操作仅限已返回的构件".into());
            let mut ids = Ids::default();
            ids.refnos = if let Some(t) = &tree {
                // 无版本的服务以房间树内联明细为准，跨房构件按第一次出现的次序去重。
                ordered_tree_ids(t)
            } else {
                page.results.iter().map(|i| i.refno.clone()).collect()
            };
            ids.total_count = page.total_count;
            ids.truncated_results = ids.refnos.len() != page.total_count;
            ids
        } else {
            let ids: Ids = self.get(Route::Ids).await?;
            if ids.total_count != page.total_count || ids.match_revision != page.match_revision {
                return Err(Failure::Changed);
            }
            ids
        };
        let mut set = HashSet::new();
        for id in &ids.refnos {
            let Some(id) = parse_id(id) else {
                return Err(Failure::Invalid("服务端返回了无效构件编号".into()));
            };
            if set.insert(id) {
                out.all.push(id)
            }
        }
        if ids.truncated_results {
            out.notes.push(format!(
                "只取得 {} / {} 个编号，批量操作仅作用于已取得项",
                out.all.len(),
                ids.total_count
            ))
        } else if set.len() != ids.total_count
            || page
                .results
                .iter()
                .any(|item| !parse_id(&item.refno).is_some_and(|id| set.contains(&id)))
        {
            return Err(Failure::Changed);
        }
        let keep =
            |id: &str| parse_id(id).is_some_and(|r| set.contains(&r) && job.scene.keep(q, r));
        if let Some(t) = &mut tree {
            if job.complete && !t.leaves_inline {
                if t.match_revision.is_none() || t.tree_revision.is_none() {
                    return Err(Failure::Invalid(
                        "服务缺少明细版本，请缩小范围或更新服务".into(),
                    ));
                }
                self.complete(t).await?;
            }
            if q.visible || q.loaded {
                if !t.leaves_inline && (!job.scene.models.is_empty() || !job.scene.tubes.is_empty())
                {
                    self.complete(t).await?;
                }
                let filtered = range::filter_tree(t, q, &job.scene);
                out.all.retain(|r| filtered.contains(r));
            }
            if !ids.truncated_results && !tree_ids(t).is_subset(&set) {
                return Err(Failure::Changed);
            }
        } else {
            if q.visible || q.loaded {
                page.results.retain(|i| keep(&i.refno));
                out.notes
                    .push("可见性按场景筛选，本页显示过滤后条目，总数为服务端命中数".into());
            }
            if !page.results.is_empty() {
                match self.page_rooms(&page, &mut out).await {
                    Err(Failure::Invalid(e)) => out.notes.push(format!("本页房间归属不可用。{e}")),
                    Err(Failure::Changed) => return Err(Failure::Changed),
                    Ok(()) => (),
                }
            }
            if q.sort == Sort::Name {
                out.notes
                    .push("跨页按类型和编号近似排序，本页补齐名称".into())
            }
        }
        out.all.retain(|id| job.scene.keep(q, *id));
        for group in ids
            .by_dbnum
            .values_mut()
            .chain(ids.by_spec_value.values_mut())
        {
            group.retain(|id| keep(id));
        }
        out.tree = tree;
        out.ids = ids;
        out.page = page;
        out.refreshed = retry;
        Ok(out)
    }
    // 只由用户打开本页归属时请求。按完整单元批次取回，避免逐构件反查。
    async fn page_rooms(&self, page: &Page, out: &mut Response) -> Result<(), Failure> {
        if !self.job.query.show_rooms {
            return Ok(());
        }
        let mut tree = self.get::<TreePage>(Route::Tree(None)).await?.tree;
        if tree.match_revision.is_some()
            && (tree.match_revision != page.match_revision || tree.total_count != page.total_count)
        {
            return Err(Failure::Changed);
        }
        if tree.match_revision.is_none() {
            return Err(Failure::Invalid("无法核对房间归属版本，请重新查询".into()));
        }
        if !tree.leaves_inline {
            self.complete(&mut tree).await?;
        }
        let wanted: HashSet<_> = page
            .results
            .iter()
            .filter_map(|v| parse_id(&v.refno))
            .collect();
        for room in &tree.rooms {
            let matches: Vec<_> = room_ids(room).intersection(&wanted).copied().collect();
            if matches.is_empty() {
                continue;
            }
            let name = if room.refno == "unassigned" {
                "未归属房间".to_owned()
            } else if room.room_num.is_empty() {
                room.refno.clone()
            } else {
                room.room_num.clone()
            };
            if let Some(id) = parse_id(&room.refno) {
                out.room_names.push((id, name.clone(), matches.len()));
            }
            for id in matches {
                out.memberships.entry(id).or_default().push(name.clone());
            }
        }
        Ok(())
    }
    async fn complete(&self, t: &mut TreeResponse) -> Result<(), Failure> {
        use plant_ui::room_tree::merge_tree_leaves;
        if t.tree_revision.is_none() {
            return Err(Failure::Invalid(
                "旧服务缺少房间明细版本，无法合并，请缩小范围".into(),
            ));
        }
        let mut batch = 1;
        let mut previous_pages = None;
        loop {
            let part: TreePage = self.get(Route::Batch(batch)).await?;
            if t.tree_revision.is_none()
                || part.tree.tree_revision != t.tree_revision
                || part.tree.match_revision != t.match_revision
            {
                return Err(Failure::Changed);
            }
            let Some(pages) = part.leaf_pages else {
                return Err(Failure::Invalid(
                    "服务未返回完整批次，请缩小范围或更新服务".into(),
                ));
            };
            if pages == 0
                || pages > t.leaf_count.max(1)
                || previous_pages.is_some_and(|n| n != pages)
            {
                return Err(Failure::Invalid(
                    "服务返回的明细批数异常，请重新查询".into(),
                ));
            }
            previous_pages = Some(pages);
            *t = merge_tree_leaves(t, &part.tree);
            if batch >= pages {
                break;
            }
            batch += 1;
        }
        if tree_ids(t).len() != t.total_count
            || t.rooms.iter().flat_map(|r| &r.specs).any(|s| {
                s.unit_types
                    .iter()
                    .flat_map(|g| &g.units)
                    .any(|u| u.elements.is_none())
                    || s.others.by_noun.iter().any(|g| g.elements.is_none())
            })
        {
            return Err(Failure::Changed);
        }
        t.leaves_inline = true;
        Ok(())
    }
}
fn ordered_tree_ids(t: &TreeResponse) -> Vec<String> {
    let mut seen = HashSet::new();
    t.rooms
        .iter()
        .flat_map(room_members)
        .filter(|r| seen.insert(*r))
        .map(|r| r.to_string())
        .collect()
}

fn tree_ids(t: &TreeResponse) -> HashSet<RefU64> {
    t.rooms.iter().flat_map(room_members).collect()
}
fn room_ids(r: &plant_ui::room_tree::TreeRoom) -> HashSet<RefU64> {
    room_members(r).collect()
}

fn room_members(r: &plant_ui::room_tree::TreeRoom) -> impl Iterator<Item = RefU64> {
    r.specs
        .iter()
        .flat_map(|s| {
            s.unit_types
                .iter()
                .flat_map(|g| &g.units)
                .flat_map(|u| u.elements.iter().flatten())
                .chain(
                    s.others
                        .by_noun
                        .iter()
                        .flat_map(|g| g.elements.iter().flatten()),
                )
        })
        .filter_map(|l| parse_id(&l.refno))
}
pub async fn search(base: &str, identity: &Identity, job: &Search) -> Result<Response, String> {
    job.query.validate()?;
    let client = Client {
        base,
        identity,
        job,
    };
    for retry in [false, true] {
        match client.load(retry).await {
            Ok(data) => return Ok(data),
            Err(Failure::Invalid(e)) => return Err(e),
            Err(Failure::Changed) => continue,
        }
    }
    Err("结果版本连续变化，已停止合并，请重新查询".into())
}
pub async fn clearance(
    base: &str,
    identity: &Identity,
    source: RefU64,
    target: RefU64,
) -> Result<Measurement, String> {
    if !source.is_valid() || !target.is_valid() || source == target {
        return Err("请选择两个不同的构件".into());
    }
    let mut pairs = identity.query();
    pairs.extend([
        ("source_refno", source.to_slash_string()),
        ("target_refno", target.to_slash_string()),
        ("target_kind", "any".into()),
    ]);
    #[derive(Deserialize)]
    struct Reply {
        success: bool,
        unit: String,
        result: Option<Measurement>,
    }
    let reply: Reply = read(
        base,
        &format!("/api/v1/spatial/surface-clearance{}", query_string(&pairs)),
    )
    .await?;
    reply
        .result
        .filter(|m| reply.success && reply.unit == "mm" && m.valid())
        .ok_or_else(|| "没有可用的毫米净距结果".into())
}

#[cfg(test)]
mod range_tests {
    use super::*;
    #[test]
    fn unversioned_room_ids_keep_first_seen_order_across_rooms() {
        let room = |number: &str, ids: &[&str]| {
            let items = ids
                .iter()
                .map(|id| {
                    serde_json::json!({
                        "refno": id, "noun": "BOX", "distance": 1.0
                    })
                })
                .collect::<Vec<_>>();
            serde_json::json!({
                "refno": number, "room_num": number, "count": items.len(),
                "specs": [{"spec_value": 1, "count": items.len(), "unit_types": [],
                    "others": {"count": items.len(), "by_noun": [{
                        "noun": "BOX", "count": items.len(), "min_distance": 1.0, "elements": items
                    }]}}]
            })
        };
        let tree: TreeResponse = serde_json::from_value(serde_json::json!({
            "total_count": 3, "leaves_inline": true, "leaf_count": 4, "rooms": [
                room("24381_10", &["24381_3", "24381_1"]),
                room("24381_11", &["24381_1", "24381_2"])
            ]
        }))
        .unwrap();
        assert_eq!(ordered_tree_ids(&tree), ["24381_3", "24381_1", "24381_2"]);
        assert_eq!(tree_ids(&tree).len(), 3);
    }

    #[test]
    fn spatial_routes_keep_filters_and_separate_selector_and_page() {
        let id = Identity::default();
        let r = parse_id("24381_145018").unwrap();
        let q = Query {
            origin: Origin::Object(r, true),
            metres: 0.125,
            rooms: vec![r],
            specs: vec![1],
            intersections: true,
            negative: true,
            nouns: "VALV".into(),
            keyword: "a&b".into(),
            page: 3,
            size: 10,
            list: true,
            ..Default::default()
        };
        for route in [Route::List, Route::Ids, Route::Batch(1)] {
            let url = path(&id, &q, route);
            assert!(
                url.contains("source_mode=bran_centerline")
                    && url.contains("radius=125")
                    && url.contains("include_self=false")
            );
            assert!(
                url.contains("spec_values=1")
                    && url.contains("rooms=24381_145018")
                    && url.contains("keyword=a%26b")
                    && url.contains("include_negative=true")
            );
            assert_eq!(url.contains("per_page"), matches!(route, Route::List));
            assert!(!url.contains("include_intersecting_rooms"));
        }
        let url = path(
            &id,
            &Query { list: false, ..q },
            Route::Tree(Some(&LeafSelector::Unit(r))),
        );
        assert!(
            url.contains("tubes=1")
                && url.contains("include_intersecting_rooms=1")
                && url.contains("unit=")
                && !url.contains("leaf_page")
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires PLANT_SPATIAL_TEST_BASE and AvevaMarineSample"]
    fn spatial_live_ams() {
        let base = std::env::var("PLANT_SPATIAL_TEST_BASE").unwrap();
        let id = Identity::default();
        let source = parse_id("24381_145018").unwrap();
        let q = Query {
            origin: Origin::Object(source, false),
            nearby: true,
            intersections: true,
            ..Default::default()
        };
        let mut job = Search {
            complete: false,
            query: q.clone(),
            only: None,
            previous: Default::default(),
            scene: Default::default(),
        };
        let run = |job: &Search| futures::executor::block_on(search(&base, &id, job)).unwrap();
        let tree = run(&job);
        assert!(!tree.all.is_empty());
        assert!(!tree.all.contains(&source));
        assert_eq!(tree.tree.as_ref().unwrap().total_count, tree.all.len());
        assert!(tree.tree.as_ref().unwrap().room_intersections.is_some());
        if !tree.tree.as_ref().unwrap().leaves_inline {
            job.previous = tree.version();
            job.only = Some(LeafSelector::OtherNoun("STWALL".into()));
            let detail = run(&job);
            assert_eq!(
                detail.tree.unwrap().inlined.as_deref(),
                Some("other_noun:STWALL")
            );
            job.only = None;
            job.previous = Default::default();
        }
        let mut selected = tree.all.iter().take(5).copied().collect::<Vec<_>>();
        for r in &selected {
            job.scene.models.insert(*r, true);
        }
        job.query.visible = true;
        let filtered = run(&job);
        let mut actual = filtered.all;
        selected.sort();
        actual.sort();
        assert_eq!(actual, selected);
        job.query = q.clone();
        job.query.list = true;
        job.query.size = 10;
        let page = run(&job);
        assert_eq!(page.all, tree.all);
        assert_eq!(page.page.results.len(), 10);
        job.previous = page.version();
        job.query.show_rooms = true;
        let with_rooms = run(&job);
        assert!(!with_rooms.memberships.is_empty() && !with_rooms.room_names.is_empty());
        assert!(
            with_rooms.memberships.keys().all(|r| page
                .page
                .results
                .iter()
                .any(|v| parse_id(&v.refno) == Some(*r)))
        );
        job.query.show_rooms = false;
        job.query.page = 2;
        let second = run(&job);
        assert_eq!(second.all, page.all);
        assert!(
            page.page.results.iter().all(|i| second
                .page
                .results
                .iter()
                .all(|v| i.refno != v.refno))
        );
        job.query = Query {
            origin: Origin::Object(source, true),
            metres: 1.,
            nearby: true,
            ..Default::default()
        };
        job.previous = Default::default();
        let line = run(&job);
        assert!(!line.all.is_empty());
        let m = futures::executor::block_on(clearance(
            &base,
            &id,
            source,
            parse_id("17496_106430").unwrap(),
        ))
        .unwrap();
        assert!(m.valid());
        eprintln!(
            "AMS total={} visible={} line={} clearance={}",
            page.all.len(),
            actual.len(),
            line.all.len(),
            m.distance_mm
        );
    }
}

pub async fn along(
    base: &str,
    identity: &Identity,
    job: plant_ui::branch_structure::Job,
) -> Result<plant_ui::branch_structure::Page, String> {
    if job.snapshot.is_none()
        && model_update_api::model_capabilities(base).branch_structure_clearance != Some(true)
    {
        let health = model_update_api::service_health(base)
            .await
            .map_err(|e| format!("无法核对模型服务能力。{e:#}"))?;
        if health.capabilities.branch_structure_clearance != Some(true) {
            return Err("当前服务不支持沿线自动测量，请升级后端".into());
        }
    }
    let mut body = serde_json::json!({
        "measure_kinds":job.scope.measure_kinds,"disciplines":job.scope.disciplines,
        "source_refno":job.source.to_slash_string(),"radius_mm":job.radius,"angle_deg":job.angle,
        "phase":if job.snapshot.is_some(){"exact"}else{"preview"},"snapshot":job.snapshot,"offset":job.offset
    });
    for (key, value) in [
        ("mdb", &identity.mdb),
        ("project", &identity.project),
        ("namespace", &identity.namespace),
    ] {
        if !value.is_empty() {
            body[key] = serde_json::Value::String(value.clone());
        }
    }
    model_update_api::post(
        base,
        "/api/v1/spatial/branch-structure-clearance",
        body.to_string(),
        std::time::Duration::from_secs(90),
    )
    .await
    .map_err(|e| format!("沿线测量失败，请确认模型服务支持该功能。{e:#}"))
}
