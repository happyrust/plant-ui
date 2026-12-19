//! 服务模式先发布在册房间，再合并与清单同版本的计数。库模式保留历史查询。
use super::{data, spatial_api};
use plant_ui::room_tree::{RoomListItem, TreeLeaf, TreeResponse};
use plant_ui::{
    RefU64,
    room_browser::{List, Row, Vm},
    room_tree::{self, RoomsResponse},
};
use plant_ui_data::room::{Lineage, RoomDetail, RoomMemberPreview};
use plant_ui_data::room::{RoomOverviewRow, room_code_of, valid_room_num};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::Sender,
};

pub(crate) struct Listing {
    list: List,
    version: Option<String>,
}

#[derive(Default)]
pub(crate) struct Requests {
    epoch: u64,
    version: Option<String>,
}

impl Requests {
    pub fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.version = None;
    }
    pub fn begin(&mut self, vm: &mut Vm, tx: &Sender<data::Req>) {
        self.reset();
        vm.begin_query();
        if tx
            .send(data::Req::RoomsOverview { epoch: self.epoch })
            .is_err()
        {
            vm.fail("数据连接已断开，请重新连接项目。".into());
        }
    }
    pub fn stamp(&self) -> (u64, Option<String>) {
        (self.epoch, self.version.clone())
    }
    pub fn accepts(&self, epoch: u64) -> bool {
        self.epoch == epoch
    }
    pub fn publish(&mut self, vm: &mut Vm, listing: Listing) {
        self.version = listing.version;
        *vm = Vm::Ready(listing.list);
    }
    pub fn counts(&mut self, epoch: u64, vm: &mut Vm, response: Option<RoomsResponse>) {
        if !self.accepts(epoch) {
            return;
        }
        let Vm::Ready(list) = vm else { return };
        if !list.counting {
            return;
        }
        list.counting = false;
        let Some(response) = response else {
            list.error = Some("成员统计失败，请刷新重试".into());
            return;
        };
        if self.version.as_deref().map(|v|v.split('@').next().unwrap_or(v))!=response.definition_version.as_deref() {
            list.error = Some("房间清单已变更，请刷新重试".into());
            return;
        }
        if response.status != room_tree::STATUS_READY {
            list.error = Some("成员统计不完整，请刷新重试".into());
            return;
        }
        let status = response.member_counts.as_ref().map(|c| c.status.as_str());
        match status {
            Some("unknown") => return,
            Some("ready") | None => {}
            Some(_) => {
                list.error = Some("成员统计失败，请刷新重试".into());
                return;
            }
        }
        let mut counts = HashMap::new();
        for item in &response.rooms {
            let Some(id) = parse(&item.refno) else {
                list.error = Some("统计返回的房间参考号无效，请刷新重试".into());
                return;
            };
            if counts.insert(id, item).is_some() {
                list.error = Some("统计返回的房间重复，请刷新重试".into());
                return;
            }
        }
        // 完整校对后再合并。命名不合规的候选房间可能不在登记集中。
        let count_for = |row: &Row| {
            let item = counts.get(&row.room)?;
            (item.room_num == row.room_num
                && item.panel_count == row.panel_count
                && (self.version.is_some()
                    || item.name.as_deref().unwrap_or_default() == row.name))
                .then_some(())?;
            usize::try_from(item.member_count?).ok()
        };
        if list.rows.iter().any(|row| {
            row.valid_name
                && row.panel_count > 0
                && row.member_count.is_none()
                && count_for(row).is_none()
        }) {
            list.error = Some("成员统计不完整，请刷新重试".into());
            return;
        }
        for row in &mut list.rows {
            if let Some(count) = count_for(row) {
                row.member_count = Some(count);
            }
        }
    }
}

pub(crate) fn parse(raw: &str) -> Option<RefU64> {
    let raw = raw.trim().trim_start_matches('=');
    let (hi, lo) = raw.split_once('_').or_else(|| raw.split_once('/'))?;
    let value = RefU64::from_two_nums(hi.parse().ok()?, lo.parse().ok()?);
    (value != RefU64(0)).then_some(value)
}

#[derive(serde::Deserialize)]
pub(crate) struct Overview {
    #[serde(default)]
    pub assignment_revision:Option<String>,
    #[serde(flatten)]
    pub registry: RoomsResponse,
    #[serde(default)]
    pub details: HashMap<String, OverviewDetail>,
}
#[derive(serde::Deserialize, Default)]
pub(crate) struct OverviewDetail {
    site_refno: Option<String>,
    site_name: Option<String>,
    valid_name: Option<bool>,
    pending_recalc: Option<bool>,
}
#[cfg(test)]
fn listing(data: RoomsResponse) -> anyhow::Result<Listing> {
    overview(Overview {
        assignment_revision:None,
        registry: data,
        details: Default::default(),
    })
}
pub(crate) fn overview(response: Overview) -> anyhow::Result<Listing> {
    let mut data = response.registry;
    // 缺任意候选的明确归属结果都不能冒充完整的 SITE 列表。
    let legacy = data
        .rooms
        .iter()
        .any(|r| !response.details.contains_key(&r.refno));
    anyhow::ensure!(
        matches!(
            data.status.as_str(),
            room_tree::STATUS_READY | room_tree::STATUS_DEGRADED
        ),
        "房间清单暂不可用"
    );
    data.rooms.sort_by(room_tree::compare_rooms);
    let mut rows = Vec::with_capacity(data.rooms.len());
    let mut seen = HashSet::new();
    for item in data.rooms {
        let room = parse(&item.refno).ok_or_else(|| anyhow::anyhow!("服务返回的房间参考号无效"))?;
        anyhow::ensure!(seen.insert(room), "房间参考号重复");
        let name = item.name.unwrap_or_default();
        let room_num = item.room_num;
        let detail = response.details.get(&item.refno);
        rows.push(Row {
            room,
            dbnum: item.dbnum,
            site: detail.and_then(|d| d.site_refno.as_deref()).and_then(parse),
            site_name: detail.and_then(|d| d.site_name.clone()).unwrap_or_default(),
            valid_name: detail
                .and_then(|d| d.valid_name)
                .unwrap_or_else(|| valid_room_num(&room_num)),
            room_code: room_code_of(&name, &room_num),
            room_num,
            name,
            member_count: item.member_count.and_then(|v| usize::try_from(v).ok()),
            panel_count: item.panel_count,
            pending_recalc: detail.and_then(|d| d.pending_recalc).unwrap_or(false),
        });
    }
    let initial_status = data.member_counts.as_ref().map(|c| c.status.as_str());
    let counting = initial_status.is_none()
        && rows
            .iter()
            .any(|row| row.panel_count > 0 && row.member_count.is_none());
    let error = match initial_status {
        None | Some("unknown") => None,
        Some("ready")
            if rows.iter().all(|row| {
                !row.valid_name || row.panel_count == 0 || row.member_count.is_some()
            }) =>
        {
            None
        }
        _ => Some("成员统计失败，请刷新重试".into()),
    };
    Ok(Listing {
        version: match (data.definition_version,response.assignment_revision) {
            (Some(v),Some(rev))=>Some(format!("{v}@{rev}")),
            (v,_)=>v,
        },
        list: List {
            rows,
            counting,
            error,
            service: true,
            legacy,
            degraded: data.status == room_tree::STATUS_DEGRADED,
        },
    })
}
pub(crate) fn from_store(rows: Vec<RoomOverviewRow>) -> Listing {
    let rows = rows
        .into_iter()
        .map(|r| Row {
            room: r.room,
            site: r.site,
            site_name: r.site_name,
            dbnum: r.dbnum,
            name: r.name,
            room_num: r.room_num,
            room_code: r.room_code,
            valid_name: r.valid_name,
            member_count: Some(r.member_count),
            panel_count: r.panel_count,
            pending_recalc: r.pending_recalc,
        })
        .collect();
    Listing {
        list: List {
            rows,
            ..Default::default()
        },
        version: None,
    }
}
pub(crate) fn failure(error: &anyhow::Error) -> String {
    use spatial_api::SpatialError;
    match error.downcast_ref::<SpatialError>() {
        Some(SpatialError::Unsupported(_)) => "当前模型服务未提供房间清单，请检查服务版本。",
        Some(SpatialError::Unreachable(_)) => "暂时无法连接模型服务，请检查连接后重试。",
        Some(SpatialError::Service { code, .. }) if code == "identity_mismatch" => {
            "项目与模型服务不一致，请核对当前接入点。"
        }
        Some(SpatialError::Service { code, .. })
            if matches!(code.as_str(), "forbidden" | "unauthorized") =>
        {
            "当前账号无权查看房间，请核对项目权限。"
        }
        _ => "无法读取房间清单，请检查项目连接或查看日志。",
    }
    .to_owned()
}

#[derive(serde::Deserialize)]
struct DetailPage {
    #[serde(default)]
    leaf_pages: Option<usize>,
    #[serde(default)]
    truncated_candidates: bool,
    #[serde(default)]
    room_status: Option<DetailStatus>,
    #[serde(flatten)]
    tree: TreeResponse,
}

#[derive(serde::Deserialize)]
struct DetailStatus {
    #[serde(default)]
    definition_version: Option<String>,
}

fn room_members(
    room: RefU64,
    item: &RoomListItem,
    tree: &TreeResponse,
) -> anyhow::Result<RoomDetail> {
    use plant_ui_data::room::{is_countable_room_member, straight_components_of, tube_carriers_of};
    let Some(source) = tree.rooms.iter().find(|r| parse(&r.refno) == Some(room)) else {
        anyhow::bail!("服务未返回目标房间，请刷新房间清单");
    };
    anyhow::ensure!(
        parse(&item.refno) == Some(room) && item.room_num == source.room_num,
        "房间定义发生变化，请刷新清单"
    );
    let panels = item
        .panel_refnos
        .iter()
        .map(|p| parse(p).ok_or_else(|| anyhow::anyhow!("面板参考号无效")))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let set = panels.iter().copied().collect::<HashSet<_>>();
    anyhow::ensure!(
        set.len() == item.panel_count,
        "房间面板清单不完整，请刷新或更新模型服务"
    );
    let mut lineage = HashMap::new();
    let mut carriers = Vec::new();
    let mut seen = HashSet::new();
    let mut members = Vec::new();
    let mut preview = Vec::new();
    let mut collect = |leaves: &Option<Vec<TreeLeaf>>, total: usize| -> anyhow::Result<()> {
        if total == 0 && leaves.is_none() {
            return Ok(());
        }
        let Some(leaves) = leaves else {
            anyhow::bail!("构件清单尚未取齐，请重试")
        };
        anyhow::ensure!(leaves.len() == total, "构件批次不完整，请重试");
        for leaf in leaves {
            let id = parse(&leaf.refno).ok_or_else(|| anyhow::anyhow!("构件参考号无效"))?;
            if seen.insert(id) && is_countable_room_member(id, Some(&leaf.noun), &set) {
                members.push(id);
                lineage.insert(
                    id,
                    Lineage {
                        noun: Some(leaf.noun.clone()),
                        ..Default::default()
                    },
                );
                if preview.len() < 8 {
                    preview.push(RoomMemberPreview {
                        refno: id,
                        name: id.to_e3d_id(),
                        noun: leaf.noun.clone(),
                        inside_count: None,
                    });
                }
            }
        }
        Ok(())
    };
    for spec in &source.specs {
        for unit in spec.unit_types.iter().flat_map(|g| &g.units) {
            if matches!(unit.noun.as_str(), "BRAN" | "HANG" | "CWBRAN") {
                let id = parse(&unit.refno).ok_or_else(|| anyhow::anyhow!("单元参考号无效"))?;
                carriers.push(id);
            }
            collect(&unit.elements, unit.count)?;
        }
        for group in &spec.others.by_noun {
            collect(&group.elements, group.count)?;
        }
    }
    anyhow::ensure!(seen.len() == source.count, "房间明细未取齐，请刷新清单");
    carriers.extend(tube_carriers_of(&members, &lineage));
    let mut used = HashSet::new();
    carriers.retain(|v| used.insert(*v));
    let name = item
        .name
        .clone()
        .or_else(|| source.name.clone())
        .unwrap_or_else(|| item.room_num.clone());
    Ok(RoomDetail {
        room,
        room_num: item.room_num.clone(),
        room_code: room_code_of(&name, &item.room_num),
        name,
        panels,
        member_count: members.len(),
        members: preview,
        straight_components: straight_components_of(&members, &lineage),
        member_refnos: members,
        pending_recalc: false,
        tube_carriers: carriers,
        route_members: Vec::new(),
        route_members_error: None,
    })
}

/// 服务供数使用与房间树一致的在册面板与分页明细，不要求本机镜像连接。
pub(crate) async fn detail(
    base: &str,
    identity: &spatial_api::Identity,
    room: RefU64,
) -> anyhow::Result<Option<RoomDetail>> {
    let registry = spatial_api::rooms(base, identity).await?;
    anyhow::ensure!(
        matches!(
            registry.status.as_str(),
            room_tree::STATUS_READY | room_tree::STATUS_DEGRADED
        ),
        "房间清单暂不可用，请稍后重试"
    );
    let Some(item) = registry
        .rooms
        .iter()
        .find(|r| parse(&r.refno) == Some(room))
    else {
        return Ok(None);
    };
    let path = spatial_api::room_tree_path(identity, room, None);
    let tree = fetch_pages(base, &path, registry.definition_version.as_deref()).await?;
    Ok(Some(room_members(room, item, &tree)?))
}

pub(crate) fn split_version(token:&str)->(&str,Option<&str>){
    match token.rsplit_once('@'){Some((v,r))=>(v,Some(r)),None=>(token,None)}
}
pub(crate) async fn fetch_pages(
    base: &str,
    path: &str,
    version: Option<&str>,
) -> anyhow::Result<TreeResponse> {
    let fetch = |page: usize| {
        let url = format!("{path}&leaf_page={page}");
        async move {
            let data: DetailPage = super::model_update_api::get_with_timeout(
                base,
                &url,
                std::time::Duration::from_secs(30),
            )
            .await
            .map_err(|_| anyhow::anyhow!("未能读取房间明细，请检查模型服务后重试"))?;
            anyhow::ensure!(
                !data.truncated_candidates,
                "房间构件范围被截断，请在房间树分组查看"
            );
            Ok::<_, anyhow::Error>(data)
        }
    };
    let mut first = fetch(1).await?;
    if let (Some(expected), Some(actual)) = (
        version,
        first
            .room_status
            .as_ref()
            .and_then(|s| s.definition_version.as_ref()),
    ) {
        let (definition,assignment)=split_version(expected);
        anyhow::ensure!(definition==actual,"房间清单已更新，请刷新");
        if let Some(rev)=assignment{anyhow::ensure!(first.tree.tree_revision.as_deref().and_then(|v|split_version(v).1)==Some(rev),"人工归属已变更，请刷新");}
    }
    let pages = first.leaf_pages.unwrap_or(1);
    anyhow::ensure!(
        pages > 0 && (first.tree.leaves_inline || first.leaf_pages.is_some()),
        "模型服务未提供完整分页"
    );
    if pages > 1 {
        anyhow::ensure!(
            first.tree.inlined.as_deref() == Some("leaf_page:1"),
            "明细首页标记不一致"
        );
    }
    anyhow::ensure!(pages <= first.tree.leaf_count.max(1), "房间明细页数异常");
    for page in 2..=pages {
        let part = fetch(page).await?;
        anyhow::ensure!(
            first.tree.tree_revision.is_some()
                && part.tree.tree_revision == first.tree.tree_revision
                && part.tree.match_revision == first.tree.match_revision
                && part.leaf_pages == first.leaf_pages
                && part.tree.total_count == first.tree.total_count
                && part.tree.leaf_count == first.tree.leaf_count
                && part.tree.inlined == Some(format!("leaf_page:{page}"))
                && part
                    .room_status
                    .as_ref()
                    .and_then(|s| s.definition_version.as_ref())
                    == first
                        .room_status
                        .as_ref()
                        .and_then(|s| s.definition_version.as_ref()),
            "房间明细已更新，请重试"
        );
        first.tree = room_tree::merge_tree_leaves(&first.tree, &part.tree);
    }
    Ok(first.tree)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample(version: &str, count: Option<usize>) -> RoomsResponse {
        serde_json::from_value(serde_json::json!({"status":"ready","definition_version":version,"rooms":[{"refno":"24381_5062","name":"/1LR-RM05-L505","room_num":"L505","panel_count":1,"member_count":count}]})).unwrap()
    }
    #[test]
    fn overview_maps_exact_sites_and_preserves_rejected_candidates() {
        let input:Overview=serde_json::from_value(serde_json::json!({
            "status":"ready","definition_version":"rev1",
            "rooms":[{"refno":"24381_3","name":"/S1-RM-A001","room_num":"A001","panel_count":1,"dbnum":7997},
                     {"refno":"24381_4","name":"/S2-RM-A001","room_num":"A001","panel_count":0}],
            "details":{"24381_3":{"site_refno":"24381_1","site_name":"/S1","valid_name":true,"pending_recalc":true},
                       "24381_4":{"valid_name":false}}
        })).unwrap();
        let list = overview(input).unwrap().list;
        assert_eq!(list.rows.len(), 2);
        let row = list
            .rows
            .iter()
            .find(|r| r.room == parse("24381_3").unwrap())
            .unwrap();
        assert_eq!(row.site, parse("24381_1"));
        assert_eq!(row.dbnum, Some(7997));
        assert_eq!(row.status_label(), "待重算");
        let other = list.rows.iter().find(|r| r.room != row.room).unwrap();
        assert_eq!(other.status_label(), "命名不合规");
        assert_eq!(other.site_label(), "未知 SITE");
    }
    #[test]
    fn optional_counts_must_match_both_request_and_definition() {
        let mut req = Requests::default();
        let mut vm = Vm::Idle;
        req.reset();
        req.publish(&mut vm, listing(sample("a", None)).unwrap());
        req.counts(0, &mut vm, Some(sample("a", Some(2))));
        assert!(matches!(&vm,Vm::Ready(l) if l.counting && l.rows[0].member_count.is_none()));
        req.counts(1, &mut vm, Some(sample("b", Some(4))));
        assert!(matches!(&vm,Vm::Ready(l) if !l.counting && l.rows[0].member_count.is_none()));
        req.publish(&mut vm, listing(sample("a", None)).unwrap());
        req.counts(1, &mut vm, Some(sample("a", Some(0))));
        assert!(
            matches!(&vm,Vm::Ready(l) if l.rows[0].member_count==Some(0) && l.rows[0].room_code.as_deref()==Some("1LR-L505"))
        );
    }
    #[test]
    fn count_timeout_keeps_rooms_and_refresh_failure_keeps_last_list() {
        let mut req = Requests::default();
        let mut vm = Vm::Idle;
        req.publish(&mut vm, listing(sample("a", None)).unwrap());
        req.counts(0, &mut vm, None);
        vm.begin_query();
        vm.fail("刷新失败".into());
        assert!(matches!(vm,Vm::Ready(l) if l.rows.len()==1 && l.error.is_some() && !l.counting));
    }
    #[test]
    fn failed_counts_block_export_but_read_through_unknown_is_allowed() {
        let mut req = Requests::default();
        let mut vm = Vm::Idle;
        for (state, blocked) in [("failed", true), ("unknown", false), ("ready", true)] {
            req.publish(&mut vm, listing(sample("a", None)).unwrap());
            let mut reply = sample("a", None);
            reply.member_counts = Some(room_tree::MemberCountsStatus {
                status: state.into(),
            });
            req.counts(0, &mut vm, Some(reply));
            assert!(
                matches!(&vm, Vm::Ready(l) if !l.counting && l.error.is_some()==blocked && l.rows[0].member_count.is_none())
            );
        }
        req.publish(&mut vm, listing(sample("a", None)).unwrap());
        req.counts(0, &mut vm, None);
        assert!(matches!(&vm,Vm::Ready(l) if l.error.is_some()));
        req.publish(&mut vm, listing(sample("a", None)).unwrap());
        req.counts(0, &mut vm, Some(sample("a", Some(7))));
        assert!(matches!(&vm,Vm::Ready(l) if l.error.is_none() && l.rows[0].member_count==Some(7)));
    }
    #[test]
    fn invalid_count_batches_do_not_partially_update_rooms() {
        let mut req = Requests::default();
        let mut vm = Vm::Idle;
        for kind in ["version", "duplicate", "degraded", "wrong-room"] {
            let mut reply = sample("a", Some(3));
            match kind {
                "version" => reply.definition_version = Some("b".into()),
                "duplicate" => reply.rooms.push(reply.rooms[0].clone()),
                "degraded" => reply.status = "degraded".into(),
                _ => reply.rooms[0].panel_count = 2,
            }
            req.publish(&mut vm, listing(sample("a", None)).unwrap());
            req.counts(0, &mut vm, Some(reply));
            assert!(
                matches!(&vm,Vm::Ready(l) if l.error.is_some() && l.rows[0].member_count.is_none()),
                "{kind}"
            );
        }
    }
    #[test]
    fn detached_query_never_waits_forever() {
        let (tx, rx) = std::sync::mpsc::channel();
        drop(rx);
        let mut vm = Vm::Idle;
        Requests::default().begin(&mut vm, &tx);
        assert!(matches!(vm, Vm::Failed(_)));
    }

    #[test]
    fn service_detail_requires_a_complete_matching_room_and_preserves_unknown_strength() {
        let mut item = sample("a", None).rooms.remove(0);
        item.panel_refnos.push("24381_5064".into());
        let mut tree: TreeResponse = serde_json::from_value(serde_json::json!({
            "rooms":[{"room_num":"L505","refno":"24381_5062","count":2,
            "specs":[{"spec_value":0,"count":2,"others":{"count":2,"by_noun":[
                {"noun":"PANE","count":2,"min_distance":0.0,"elements":[
                {"refno":"24381_5064","noun":"PANE","distance":0.0},
                {"refno":"24381_5542","noun":"PANE","distance":0.0}]}]}}]}],
            "total_count":2,"leaves_inline":true,"leaf_count":2,"leaf_cap":3
        }))
        .unwrap();
        let id = parse(&item.refno).unwrap();
        let detail = room_members(id, &item, &tree).unwrap();
        assert_eq!(detail.member_count, 1);
        assert_eq!(detail.members[0].inside_count, None);
        assert!(room_members(RefU64(99), &item, &tree).is_err());
        tree.rooms[0].specs[0].others.by_noun[0].elements = None;
        assert!(room_members(id, &item, &tree).is_err());
    }
    #[test]
    #[ignore = "需要指定真实 AMS 房间清单和房间明细目录"]
    fn check_local_ams_capture_when_provided() {
        let dir = std::env::var_os("PLANT_ROOM_CAPTURE").expect("需要指定 AMS 房间回包");
        let base = std::path::Path::new(&dir);
        let list: RoomsResponse =
            serde_json::from_slice(&std::fs::read(base.join("list.json")).unwrap()).unwrap();
        let page: DetailPage =
            serde_json::from_slice(&std::fs::read(base.join("tree.json")).unwrap()).unwrap();
        let id = parse(&page.tree.rooms[0].refno).unwrap();
        let item = list
            .rooms
            .iter()
            .find(|r| parse(&r.refno) == Some(id))
            .unwrap();
        let d = room_members(id, item, &page.tree).unwrap();
        assert!(!d.panels.is_empty());
        assert_eq!(d.member_refnos.len(), d.member_count);
        eprintln!(
            "真实清单 {} 间，{} 面板 {}，归属构件 {}",
            list.rooms.len(),
            d.room_num,
            d.panels.len(),
            d.member_count
        );
    }
}
