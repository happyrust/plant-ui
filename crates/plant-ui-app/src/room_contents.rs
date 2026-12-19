//! 明细页和导出均读取房间树的完整叶子。每个房间独立核对，跨房构件不能全局去重。
use super::{room_catalog, spatial_api};
use anyhow::{Result, ensure};
use plant_ui::{
    RefU64,
    room_browser::{Contents, Member, Row, Unit},
    room_tree::{TreeLeaf, TreeResponse},
};
use std::collections::HashSet;

fn id(raw: &str) -> Result<RefU64> {
    room_catalog::parse(raw).ok_or_else(|| anyhow::anyhow!("无效的参考号，请刷新后重试"))
}

pub(crate) fn from_tree(row: &Row, tree: &TreeResponse) -> Result<Contents> {
    ensure!(tree.rooms.len() == 1, "房间范围不一致");
    let r = &tree.rooms[0];
    ensure!(
        id(&r.refno)? == row.room && r.room_num == row.room_num,
        "房间已变化，请刷新清单"
    );
    let mut seen = HashSet::new();
    let mut out = Contents::default();
    let mut units = HashSet::new();
    let mut collect = |leaves: &Option<Vec<TreeLeaf>>, total: usize| -> Result<Vec<Member>> {
        let leaves = leaves.as_deref().unwrap_or_default();
        ensure!(leaves.len() == total, "房间明细缺页，请重试");
        leaves
            .iter()
            .map(|leaf| {
                let key = id(&leaf.refno)?;
                ensure!(
                    !leaf.noun.trim().is_empty() && seen.insert(key),
                    "房间明细重复或构件类型缺失，请刷新"
                );
                Ok(Member {
                    id: key,
                    noun: leaf.noun.clone(),
                    name: String::new(),
                })
            })
            .collect()
    };
    for s in &r.specs {
        let mut sum = 0;
        for group in &s.unit_types {
            for unit in &group.units {
                if unit.count == 0 && unit.elements.as_ref().is_none_or(Vec::is_empty) {
                    continue;
                }
                let key = id(&unit.refno)?;
                ensure!(
                    units.insert((s.spec_value, key)),
                    "房间专业内的交付单元重复"
                );
                ensure!(unit.noun == group.noun, "交付单元类型不一致");
                let members = collect(&unit.elements, unit.count)?;
                sum += members.len();
                out.units.push(Unit {
                    id: Some(key),
                    noun: unit.noun.clone(),
                    name: unit.name.clone().unwrap_or_default(),
                    spec: Some(s.spec_value),
                    members,
                });
            }
        }
        for group in &s.others.by_noun {
            let members = collect(&group.elements, group.count)?;
            ensure!(
                members.iter().all(|m| m.noun == group.noun),
                "非最小交付单元构件类型不一致"
            );
            sum += members.len();
            if !members.is_empty() {
                out.units.push(Unit {
                    id: None,
                    noun: group.noun.clone(),
                    name: String::new(),
                    spec: Some(s.spec_value),
                    members,
                });
            }
        }
        ensure!(sum == s.count, "专业下的构件清单不完整");
    }
    ensure!(
        seen.len() == r.count && tree.total_count == r.count && tree.leaf_count == r.count,
        "构件清单不完整，请刷新"
    );
    verify(row, &out)?;
    Ok(out)
}

fn verify(row: &Row, out: &Contents) -> Result<()> {
    if let Some(n) = row.member_count {
        ensure!(
            n == out.members(),
            "清单为 {n} 件，明细为 {} 件，请刷新后重试",
            out.members()
        );
    }
    Ok(())
}

pub(crate) async fn fetch(
    row: &Row,
    base: &str,
    identity: &spatial_api::Identity,
    version: Option<&str>,
    service: bool,
) -> Result<Contents> {
    if row.panel_count == 0 || !row.valid_name {
        let empty = Contents::default();
        verify(row, &empty)?;
        return Ok(empty);
    }
    if !service {
        let units = plant_ui_data::room::browser_groups(row.room).await?;
        let out = Contents {
            units: units
                .into_iter()
                .map(|g| Unit {
                    id: g.unit,
                    noun: g.kind,
                    name: g.name,
                    spec: g.spec,
                    members: g
                        .items
                        .into_iter()
                        .map(|(id, noun, name)| Member { id, noun, name })
                        .collect(),
                })
                .collect(),
            ..Default::default()
        };
        verify(row, &out)?;
        return Ok(out);
    }
    let path = spatial_api::member_tree_path(identity, row.room);
    let tree = room_catalog::fetch_pages(base, &path, version).await?;
    let mut result=from_tree(row,&tree)?;
    if let Some(revision)=version.and_then(|v|room_catalog::split_version(v).1){
        crate::room_assignment::enrich(&mut result,row.room,identity,revision).await?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Row {
        Row {
            room: RefU64::from_two_nums(1, 2),
            site: None,
            site_name: String::new(),
            dbnum: Some(1),
            name: "/A-RM-R001".into(),
            room_num: "R001".into(),
            room_code: None,
            valid_name: true,
            panel_count: 1,
            member_count: Some(2),
            pending_recalc: false,
        }
    }
    fn sample() -> TreeResponse {
        serde_json::from_value(serde_json::json!({"total_count":2,"leaf_count":2,"rooms":[{"refno":"1_2","room_num":"R001","count":2,"specs":[
    {"spec_value":1,"count":1,"unit_types":[{"noun":"BRAN","count":1,"units":[{"refno":"1_11","noun":"BRAN","name":"/BR1","count":1,"min_distance":0.0,"elements":[{"refno":"1_12","noun":"VALV","distance":0.0}]}]}]},
    {"spec_value":5,"count":1,"others":{"count":1,"by_noun":[{"noun":"PANE","count":1,"min_distance":0.0,"elements":[{"refno":"1_13","noun":"PANE","distance":0.0}]}]}}
    ]}]})).unwrap()
    }
    #[test]
    fn mixed_units_keep_both_disciplines() {
        let r = from_tree(&row(), &sample()).unwrap();
        assert_eq!((r.members(), r.unit_count(), r.unassigned()), (2, 1, 1));
        assert_eq!(r.units[0].name, "/BR1");
        assert_eq!(r.units[1].discipline(), "土建系统");
        assert_eq!(r.units[1].id, None);
    }
    #[test]
    fn incomplete_mismatched_and_duplicate_details_fail_closed() {
        let mut bad = sample();
        bad.rooms[0].specs[0].unit_types[0].units[0].elements = None;
        assert!(from_tree(&row(), &bad).is_err());
        let mut bad = sample();
        bad.rooms[0].specs[1].others.by_noun[0]
            .elements
            .as_mut()
            .unwrap()[0]
            .refno = "1_12".into();
        assert!(from_tree(&row(), &bad).is_err());
        let mut bad = sample();
        bad.rooms[0].refno = "1_3".into();
        assert!(from_tree(&row(), &bad).is_err());
        let mut r = row();
        r.member_count = Some(3);
        assert!(from_tree(&r, &sample()).is_err());
    }
}
