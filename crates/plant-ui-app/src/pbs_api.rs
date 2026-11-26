//! PBS 树取数（plant3d-web「PBS」页签移植，ADR-0037；计划 `docs/plans/2026-11-26-pbs-tree-port-plannotator.md`
//! 阶段一）：gen-model `GET /api/v1/pbs/roots`、`/children?parent=`、`/ancestors?refno=`、`/refnos?node=`。
//!
//! 契约类型在 [`plant_ui::pbs_tree`]——状态机要拿它展平成行；这里只做取数、路径拼接与错误分型，走与
//! `spatial_api` 同一套 `model_update_api` 包封、同一台服务（设置窗那一格「模型服务」）。
//!
//! 不走读面：PBS 树是 gen-model 建的（`pbs` / `pbs_owner` 两张表 + 构件数缓存），库供数没有第二条路
//! （计划 D2）；库供数下宿主根本不调这里，面板显一句注释。

use std::time::Duration;

use aios_core::RefU64;
use plant_ui::pbs_tree::{
    PbsNodeId, PbsNodesResponse, PbsPathResponse, PbsRebuildAccepted, PbsRefnosResponse,
};

use crate::model_update_api;

/// 一次取数失败的分型。界面按型给出路，不解析 message 字符串。
#[derive(Debug, Clone, PartialEq)]
pub enum PbsError {
    /// 连不上、超时：服务够不着，直接重试即可。
    Unreachable(String),
    /// 老服务端没有这条 PBS 路由（裸 404 / 405 `route_missing`，或 `roots` 404）：提示升级服务端。
    Unsupported(String),
    /// 节点不在 PBS 树里（`children` / `refnos` / `ancestors` 404）：树多半刚重建过。
    NodeNotFound(String),
    /// 其余服务端错误，`code` 原样带出。
    Service { code: String, message: String },
}

impl std::fmt::Display for PbsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(message) => write!(f, "模型服务够不着（可直接重试）：{message}"),
            Self::Unsupported(_) => {
                f.write_str("当前服务端缺少该 PBS 接口（请升级 gen-model 至 ≥ 0.1.55 最新版）")
            }
            Self::NodeNotFound(_) => f.write_str("这个节点已不在 PBS 树里（树可能重建过，点刷新）"),
            Self::Service { code, message } => write!(f, "{code}：{message}"),
        }
    }
}

impl std::error::Error for PbsError {}

pub fn roots_path() -> String {
    "/api/v1/pbs/roots".to_owned()
}

pub fn rebuild_path() -> String {
    "/api/v1/pbs/rebuild".to_owned()
}

pub fn children_path(parent: &PbsNodeId) -> String {
    format!(
        "/api/v1/pbs/children?parent={}",
        model_update_api::urlencode(parent.as_str())
    )
}

/// refno 用 `a_b`（下划线形态，URL 安全）。
pub fn ancestors_path(refno: RefU64) -> String {
    format!("/api/v1/pbs/ancestors?refno={refno}")
}

pub fn refnos_path(node: &PbsNodeId) -> String {
    format!(
        "/api/v1/pbs/refnos?node={}",
        model_update_api::urlencode(node.as_str())
    )
}

pub async fn roots(base: &str) -> Result<PbsNodesResponse, PbsError> {
    model_update_api::get::<PbsNodesResponse>(base, &roots_path())
        .await
        .map_err(|error| classify(&error, true))
}

pub async fn children(base: &str, parent: &PbsNodeId) -> Result<PbsNodesResponse, PbsError> {
    model_update_api::get::<PbsNodesResponse>(base, &children_path(parent))
        .await
        .map_err(|error| classify(&error, false))
}

pub async fn ancestors(base: &str, refno: RefU64) -> Result<PbsPathResponse, PbsError> {
    model_update_api::get::<PbsPathResponse>(base, &ancestors_path(refno))
        .await
        .map_err(|error| classify(&error, false))
}

pub async fn refnos(base: &str, node: &PbsNodeId) -> Result<PbsRefnosResponse, PbsError> {
    model_update_api::get::<PbsRefnosResponse>(base, &refnos_path(node))
        .await
        .map_err(|error| classify(&error, false))
}

pub async fn rebuild(base: &str) -> Result<PbsRebuildAccepted, PbsError> {
    model_update_api::post::<PbsRebuildAccepted>(
        base,
        &rebuild_path(),
        "{}".to_owned(),
        Duration::from_secs(15),
    )
    .await
    .map_err(|error| classify(&error, true))
}

/// 把 `model_update_api` 的包封分型：
/// - 裸 404 / 405（`ROUTE_MISSING`）一律是服务端没有挂这条路由（含老服务端缺 `/pbs/roots`，或 r1~r3 缺 `/pbs/refnos`）；
/// - 带错误包封的 404（`not_found`）在非 `roots` 路由上是业务级「节点 / 构件不在 PBS 树里」。
fn classify(error: &anyhow::Error, listing: bool) -> PbsError {
    let failure = model_update_api::failure_of(error);
    if failure.code == "timeout" {
        return PbsError::Unreachable(failure.message);
    }
    if failure.code == model_update_api::ROUTE_MISSING {
        return PbsError::Unsupported(failure.message);
    }
    if model_update_api::endpoint_missing(error) {
        return if listing {
            PbsError::Unsupported(failure.message)
        } else {
            PbsError::NodeNotFound(failure.message)
        };
    }
    PbsError::Service {
        code: failure.code,
        message: failure.message,
    }
}

/// 独立壳（`PLANT_UI_SIM=1`）里的一棵小 PBS 树，供截图与自测：项目 → 厂房 → 层 → 房间 → 专业 → BRAN → 构件；
/// 另有一个 230 个构件的节点（显示 / 加载过 200 的确认框）与一个取子层一定失败的节点（失败条）。
pub mod sim {
    use aios_core::RefU64;
    use plant_ui::pbs_tree::{
        PbsNodeDto, PbsNodeId, PbsNodeKind, PbsNodesResponse, PbsPathResponse, PbsRebuildAccepted,
        PbsRefnosResponse,
    };

    use super::PbsError;

    /// 大节点下的构件数：过 [`plant_ui::pbs_tree::LARGE_LOAD_CONFIRM_THRESHOLD`]。
    const BULK: u32 = 230;

    struct Node {
        id: String,
        name: String,
        noun: Option<&'static str>,
        refno: Option<String>,
        kind: PbsNodeKind,
        children: Vec<Node>,
    }

    fn fixed(id: &str, name: &str, children: Vec<Node>) -> Node {
        Node {
            id: format!("pbs:{id}"),
            name: name.to_owned(),
            noun: None,
            refno: None,
            kind: PbsNodeKind::Fixed,
            children,
        }
    }

    fn element(refno: &str, noun: &'static str, name: &str, children: Vec<Node>) -> Node {
        Node {
            id: format!("pbs:{refno}"),
            name: name.to_owned(),
            noun: Some(noun),
            refno: Some(refno.to_owned()),
            kind: PbsNodeKind::Element,
            children,
        }
    }

    fn tree() -> Node {
        let room = Node {
            id: "pbs:1000".into(),
            name: "R101".into(),
            noun: Some("FRMW"),
            refno: Some("9001_501".into()),
            kind: PbsNodeKind::Room,
            children: vec![fixed(
                "10000",
                "工艺布置专业",
                vec![
                    element(
                        "9001_1010",
                        "BRAN",
                        "/P-101/B1",
                        vec![
                            element("9001_1011", "ELBO", "ELBO 1", Vec::new()),
                            element("9001_1012", "VALV", "VALV 1", Vec::new()),
                        ],
                    ),
                    element("9001_1020", "EQUI", "/P-101", Vec::new()),
                ],
            )],
        };
        let bulk = (0..BULK)
            .map(|i| {
                element(
                    &format!("9001_{}", 2000 + i),
                    "SCTN",
                    &format!("/B-{i:03}"),
                    Vec::new(),
                )
            })
            .collect();
        fixed(
            "1",
            "演示项目 SSC 结构",
            vec![
                fixed(
                    "10",
                    "1 号厂房",
                    vec![
                        fixed("100", "1层", vec![room]),
                        fixed("101", "2层", vec![fixed("1010", "钢结构（批量）", bulk)]),
                    ],
                ),
                fixed(
                    "11",
                    "取数失败的厂房",
                    vec![fixed("110", "不会画出来", Vec::new())],
                ),
            ],
        )
    }

    fn element_count(node: &Node) -> u64 {
        node.children
            .iter()
            .map(|child| u64::from(child.kind == PbsNodeKind::Element) + element_count(child))
            .sum()
    }

    fn dto(node: &Node) -> PbsNodeDto {
        PbsNodeDto {
            id: node.id.clone(),
            name: node.name.clone(),
            noun: node.noun.map(str::to_owned),
            refno: node.refno.clone(),
            children_cnt: node.children.len() as u64,
            element_cnt: Some(element_count(node)),
            kind: node.kind,
        }
    }

    fn find<'a>(node: &'a Node, id: &str) -> Option<&'a Node> {
        if node.id == id {
            return Some(node);
        }
        node.children.iter().find_map(|child| find(child, id))
    }

    fn path_to<'a>(node: &'a Node, refno: &str, trail: &mut Vec<&'a Node>) -> bool {
        trail.push(node);
        if node.refno.as_deref() == Some(refno) && node.kind == PbsNodeKind::Element {
            return true;
        }
        if node
            .children
            .iter()
            .any(|child| path_to(child, refno, trail))
        {
            return true;
        }
        trail.pop();
        false
    }

    fn collect(node: &Node, out: &mut Vec<String>) {
        if node.kind == PbsNodeKind::Element
            && let Some(refno) = &node.refno
        {
            out.push(refno.clone());
        }
        for child in &node.children {
            collect(child, out);
        }
    }

    fn collect_roots(node: &Node, out: &mut Vec<String>) {
        if node.kind == PbsNodeKind::Element {
            if let Some(refno) = &node.refno {
                out.push(refno.clone());
            }
            return;
        }
        for child in &node.children {
            collect_roots(child, out);
        }
    }

    pub fn roots() -> PbsNodesResponse {
        PbsNodesResponse {
            nodes: vec![dto(&tree())],
            rebuilding: false,
        }
    }

    pub fn children(parent: &PbsNodeId) -> Result<PbsNodesResponse, PbsError> {
        if parent.as_str() == "pbs:11" {
            return Err(PbsError::Service {
                code: "sim".to_owned(),
                message: "演示：这一层取数失败".to_owned(),
            });
        }
        let tree = tree();
        let node = find(&tree, parent.as_str())
            .ok_or_else(|| PbsError::NodeNotFound(parent.to_string()))?;
        Ok(PbsNodesResponse {
            nodes: node.children.iter().map(dto).collect(),
            rebuilding: false,
        })
    }

    pub fn ancestors(refno: RefU64) -> Result<PbsPathResponse, PbsError> {
        let tree = tree();
        let mut trail = Vec::new();
        let raw = refno.to_string();
        if !path_to(&tree, &raw, &mut trail) {
            return Err(PbsError::NodeNotFound(format!("构件 {raw} 不在 PBS 树里")));
        }
        Ok(PbsPathResponse {
            path: trail.into_iter().map(dto).collect(),
            complete: true,
            rebuilding: false,
        })
    }

    pub fn refnos(node: &PbsNodeId) -> Result<PbsRefnosResponse, PbsError> {
        let tree = tree();
        let found =
            find(&tree, node.as_str()).ok_or_else(|| PbsError::NodeNotFound(node.to_string()))?;
        let mut refnos = Vec::new();
        collect(found, &mut refnos);
        let mut root_refnos = Vec::new();
        collect_roots(found, &mut root_refnos);
        Ok(PbsRefnosResponse {
            node: node.to_string(),
            count: Some(refnos.len() as u64),
            refnos,
            root_refnos,
            rebuilding: false,
        })
    }

    pub fn rebuild() -> Result<PbsRebuildAccepted, PbsError> {
        Ok(PbsRebuildAccepted {
            status: "accepted".into(),
            phase: Some("clear".into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plant_ui::model_update::Failure;

    fn failure(code: &str, message: &str) -> anyhow::Error {
        anyhow::Error::new(model_update_api::ApiError(Failure::new(code, message)))
    }

    #[test]
    fn the_paths_encode_node_ids_and_use_underscore_refnos() {
        assert_eq!(roots_path(), "/api/v1/pbs/roots");
        assert_eq!(rebuild_path(), "/api/v1/pbs/rebuild");
        let node = PbsNodeId("pbs:6476594494353329609".into());
        assert_eq!(
            children_path(&node),
            "/api/v1/pbs/children?parent=pbs%3A6476594494353329609"
        );
        assert_eq!(
            refnos_path(&node),
            "/api/v1/pbs/refnos?node=pbs%3A6476594494353329609"
        );
        assert_eq!(
            ancestors_path(RefU64::from_two_nums(24383, 101197)),
            "/api/v1/pbs/ancestors?refno=24383_101197"
        );
    }

    #[test]
    fn a_missing_roots_route_is_unsupported_but_a_missing_node_is_not() {
        let route_missing = failure(model_update_api::ROUTE_MISSING, "HTTP 404: ");
        assert!(matches!(
            classify(&route_missing, true),
            PbsError::Unsupported(_)
        ));
        assert!(
            matches!(classify(&route_missing, false), PbsError::Unsupported(_)),
            "r1~r3 老服务端缺 /pbs/refnos 回裸 404 时应识别为缺少接口，不谎报节点丢失"
        );
        let not_found = failure("not_found", "节点不在 PBS 树里");
        assert!(matches!(
            classify(&not_found, false),
            PbsError::NodeNotFound(_)
        ));
        assert!(matches!(
            classify(&failure("timeout", "connection refused"), false),
            PbsError::Unreachable(_)
        ));
        assert_eq!(
            classify(&failure("internal", "boom"), true),
            PbsError::Service {
                code: "internal".into(),
                message: "boom".into()
            }
        );
    }

    /// 独立壳的剧本自洽：根的构件数等于 refno 清单长度，大节点过阈值，沿路能从根走到构件。
    #[test]
    fn the_sim_tree_is_self_consistent() {
        let roots = sim::roots();
        let root = &roots.nodes[0];
        let all = sim::refnos(&PbsNodeId(root.id.clone())).unwrap();
        assert_eq!(root.element_cnt, Some(all.refnos.len() as u64));
        assert!(all.root_refnos.len() < all.refnos.len());
        let bulk = sim::refnos(&PbsNodeId("pbs:1010".into())).unwrap();
        assert!(bulk.refnos.len() > plant_ui::pbs_tree::LARGE_LOAD_CONFIRM_THRESHOLD);
        assert!(sim::children(&PbsNodeId("pbs:11".into())).is_err());
        let path = sim::ancestors(RefU64::from_two_nums(9001, 1012)).unwrap();
        assert!(path.complete);
        let names: Vec<&str> = path.path.iter().map(|node| node.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "演示项目 SSC 结构",
                "1 号厂房",
                "1层",
                "R101",
                "工艺布置专业",
                "/P-101/B1",
                "VALV 1"
            ]
        );
        assert!(matches!(
            sim::ancestors(RefU64::from_two_nums(9001, 9999)),
            Err(PbsError::NodeNotFound(_))
        ));
    }
}
