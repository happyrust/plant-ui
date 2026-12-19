//! 直连库模式按构件自己的主 OWNER 链分组，房间所在的 SITE 仅用于房间筛选。
use super::{LINEAGE_CHUNK, MemberEdgeRow, is_countable_room_member, room_detail_sql};
use aios_core::{RefU64, RefnoEnum, SUL_DB};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct BrowserGroup {
    pub unit: Option<RefU64>,
    pub name: String,
    pub kind: String,
    pub spec: Option<i64>,
    pub items: Vec<(RefU64, String, String)>,
}
struct Node {
    noun: String,
    name: String,
    owner: Option<RefU64>,
}
fn discipline(name: &str) -> i64 {
    let s = name.to_uppercase();
    for (v, words) in [
        (1, &["PIPE"][..]),
        (2, &["ELEC", "DIANQI", "电气"]),
        (3, &["INST", "INSTR"]),
        (4, &["HVAC"]),
        (5, &["CIVI", "CIVIL", "ARCH"]),
        (6, &["STRU", "STRUCT"]),
    ] {
        if words.iter().any(|word| s.contains(word)) {
            return v;
        }
    }
    0
}
fn classify(id: RefU64, nodes: &HashMap<RefU64, Node>) -> Result<(i64, Option<RefU64>)> {
    let mut unit = None;
    let mut cursor = Some(id);
    let mut coarse = false;
    let mut seen = HashSet::new();
    while let Some(key) = cursor {
        ensure!(seen.insert(key) && seen.len() <= 4096, "构件属主链异常");
        let Some(n) = nodes.get(&key) else { break };
        match n.noun.as_str() {
            "SITE" => return Ok((discipline(&n.name), unit)),
            "WORL" | "WORLD" => break,
            "ZONE" => coarse = true,
            "BRAN" | "HANG" | "SUPPO" | "EQUI" if !coarse && unit.is_none() => unit = Some(key),
            _ => {}
        }
        cursor = n.owner;
    }
    Ok((0, unit))
}
type DbNode = (RefnoEnum, Option<String>, Option<String>, Option<RefnoEnum>);

pub async fn browser_groups(room: RefU64) -> Result<Vec<BrowserGroup>> {
    let mut response = SUL_DB
        .query(room_detail_sql(&room.to_pe_key()))
        .await?
        .check()?;
    let panels: Vec<RefnoEnum> = response.take(2)?;
    let panels: HashSet<_> = panels.into_iter().map(|r| r.refno()).collect();
    let edges: Vec<MemberEdgeRow> = response.take(3)?;
    let members = super::rank_members(edges)
        .into_iter()
        .map(|x| x.0)
        .collect::<Vec<_>>();
    let mut nodes = HashMap::new();
    let mut queue = members.clone();
    let mut asked = HashSet::new();
    for _ in 0..4096 {
        queue.retain(|id| id.0 != 0 && asked.insert(*id));
        if queue.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for chunk in queue.chunks(LINEAGE_CHUNK) {
            let keys = chunk
                .iter()
                .map(|r| r.to_pe_key())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!("SELECT VALUE [id,noun,name,owner] FROM {keys};");
            let mut reply = SUL_DB.query(sql).await?.check()?;
            let data: Vec<DbNode> = reply.take(0)?;
            for (r, noun, name, owner) in data {
                let owner = owner.map(|p| p.refno());
                let noun = noun.unwrap_or_default().trim().to_ascii_uppercase();
                if !matches!(noun.as_str(), "SITE" | "WORL" | "WORLD") {
                    next.extend(owner);
                }
                nodes.insert(
                    r.refno(),
                    Node {
                        noun,
                        name: name.unwrap_or_default(),
                        owner,
                    },
                );
            }
        }
        queue = next;
    }
    let mut groups = BTreeMap::new();
    for id in members {
        let Some(node) = nodes.get(&id) else { continue };
        if !is_countable_room_member(id, Some(&node.noun), &panels) {
            continue;
        }
        let (spec, unit) = classify(id, &nodes)?;
        let root = unit.and_then(|u| nodes.get(&u));
        let noun = root.unwrap_or(node).noun.clone();
        let key = (spec, unit.is_none(), noun.clone(), unit);
        groups
            .entry(key)
            .or_insert_with(|| BrowserGroup {
                unit,
                name: root.map(|r| r.name.clone()).unwrap_or_default(),
                kind: noun,
                spec: Some(spec),
                items: Vec::new(),
            })
            .items
            .push((id, node.noun.clone(), node.name.clone()));
    }
    Ok(groups.into_values().collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_unit_and_member_site_are_independent() {
        let nodes = HashMap::from([
            (
                RefU64(1),
                Node {
                    noun: "VALV".into(),
                    owner: Some(RefU64(2)),
                    name: "".into(),
                },
            ),
            (
                RefU64(2),
                Node {
                    noun: "BRAN".into(),
                    owner: Some(RefU64(3)),
                    name: "".into(),
                },
            ),
            (
                RefU64(3),
                Node {
                    noun: "EQUI".into(),
                    owner: Some(RefU64(4)),
                    name: "".into(),
                },
            ),
            (
                RefU64(4),
                Node {
                    noun: "SITE".into(),
                    owner: None,
                    name: "/1RX-pipe".into(),
                },
            ),
            (
                RefU64(5),
                Node {
                    noun: "BOX".into(),
                    owner: Some(RefU64(4)),
                    name: "".into(),
                },
            ),
        ]);
        assert_eq!(classify(RefU64(1), &nodes).unwrap(), (1, Some(RefU64(2))));
        assert_eq!(classify(RefU64(5), &nodes).unwrap(), (1, None));
    }
}
