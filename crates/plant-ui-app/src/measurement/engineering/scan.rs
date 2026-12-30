use super::*;
fn branches_in_room(tree: &Value, room: &str) -> Result<(String, Vec<String>, bool), String> {
    let [one] = list(tree, "rooms")? else {
        return Err("房间查询必须只返回一个房间".into());
    };
    if name(one, "refno")? != room {
        return Err("房间范围与请求不一致".into());
    }
    let incomplete = tree["spatial_state"] != "ready"
        || tree["truncated_candidates"] != false
        || tree["tubes_truncated"] != false
        || tree["total_tube_count"].as_u64().is_none()
        || tree["room_status"]["unresolved"] != 0
        || tree["room_status"]["library_alignment_current"] != true;
    let mut branches = vec![];
    for spec in list(one, "specs")? {
        for group in list(spec, "unit_types")? {
            if group["noun"] != "BRAN" {
                continue;
            }
            for unit in list(group, "units")? {
                if unit["noun"] != "BRAN" {
                    return Err("房间的 BRAN 分组含其他类型".into());
                }
                branches.push(name(unit, "refno")?);
            }
        }
    }
    Ok((field(one, "room_num")?.to_string(), branches, incomplete))
}
fn ordered_pair(a: &str, b: &str) -> Option<(String, String)> {
    (a != b).then(|| {
        if a < b {
            (a.to_owned(), b.to_owned())
        } else {
            (b.to_owned(), a.to_owned())
        }
    })
}
pub(super) async fn local_scan(api: &Api<'_>, spec: &Spec) -> Result<Report, String> {
    let sources = eng::ids(&spec.source)?;
    if !(1..=32).contains(&sources.len())
        || !(1.0..=100000.).contains(&spec.reach)
        || !spec.limit.is_finite()
        || spec.limit < 0.
    {
        return Err("请选择 1 至 32 个来源，搜索半径为 1 至 100000 mm，参考限值不能为负数".into());
    }
    let mut report = Report::default();
    let mut partial = false;
    let mut room_names: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        Default::default();
    let mut mains = std::collections::BTreeSet::new();
    if spec.search == eng::Search::Rooms {
        for room in &sources {
            let tree = api
                .get(
                    &format!("spatial/rooms/{}/tree", room.replace('/', "_")),
                    &[("tubes", "1".into())],
                )
                .await?;
            let (room_num, found, truncated) = branches_in_room(&tree, room)?;
            if truncated {
                partial = true;
                report
                    .notes
                    .push(format!("房间 {room_num} 的模型匹配或管段覆盖不完整"))
            }
            for branch in &found {
                room_names
                    .entry(branch.clone())
                    .or_default()
                    .insert(room_num.clone());
            }
            if found.is_empty() {
                report
                    .notes
                    .push(format!("房间 {room} 没有可核实的支管，不参与检查"))
            }
            mains.extend(found);
        }
    } else {
        mains.extend(sources.iter().cloned())
    }
    if mains.is_empty() {
        return Err("范围内没有可核实的支管，未执行净空检查".into());
    }
    if mains.len() > 128 {
        return Err(format!(
            "共 {} 根支管，超过单次 128 根限制，请缩小范围",
            mains.len()
        ));
    }
    let mut pairs = std::collections::BTreeSet::new();
    for source in &mains {
        let mut total = None;
        let mut seen = HashSet::new();
        for page in 1..=20 {
            let reply = api
                .get(
                    "spatial/nearby/branches",
                    &[
                        ("refno", source.clone()),
                        ("radius", spec.reach.to_string()),
                        ("page", page.to_string()),
                        ("per_page", "100".into()),
                    ],
                )
                .await?;
            let count = reply["total_count"].as_u64().ok_or("缺少候选总数")?;
            if total.replace(count).is_some_and(|n| n != count) {
                return Err("支管分页期间候选总数变更，请重试".into());
            }
            if reply["coverage"] != "global-tree-bran-tube-index-and-current-projection"
                || reply["truncated_candidates"] != false
                || reply["warnings"].as_array().is_some_and(|r| !r.is_empty())
            {
                partial = true
            }
            let n = seen.len();
            for row in list(&reply, "results")? {
                let candidate = name(row, "refno")?;
                if row.get("noun").is_some_and(|n| n != "BRAN") {
                    return Err("附近查询返回了非支管对象".into());
                }
                seen.insert(candidate.clone());
                if let Some(pair) = ordered_pair(source, &candidate) {
                    pairs.insert(pair);
                }
                if pairs.len() > 500 {
                    return Err("超过 500 对候选，请缩小范围或半径。没有发布部分结果。".into());
                }
            }
            if reply["has_more"] == false {
                if seen.len() as u64 != count {
                    partial = true
                }
                break;
            }
            if reply["has_more"] != true || n == seen.len() || page == 20 {
                return Err("候选分页不完整或未前进，请缩小范围".into());
            }
        }
    }
    let mut failed = 0;
    let mut outside = 0;
    let mut evidence = vec![];
    let mut versions = HashMap::new();
    let q = Query {
        tool: Tool::Pipes,
        ..Default::default()
    };
    for (a, b) in &pairs {
        api.check()?;
        let attempt = async {
            let raw = api
                .get(
                    "spatial/surface-clearance",
                    &[
                        ("source_refno", a.clone()),
                        ("target_refno", b.clone()),
                        ("target_kind", "any".into()),
                        ("max_distance_mm", spec.reach.to_string()),
                    ],
                )
                .await?;
            let r = service::surface_result(
                &q,
                &raw,
                parse_id(a).ok_or("来源编号无效")?,
                parse_id(b).ok_or("目标编号无效")?,
                false,
            )?;
            Ok::<_, String>((r, raw))
        }
        .await;
        let (row, raw) = match attempt {
            Ok(v) => v,
            Err(e) => {
                api.check()?;
                failed += 1;
                partial = true;
                report.lines.push(Reading {
                    name: format!("{a} ↔ {b}"),
                    value: None,
                    points: None,
                    note: format!("精算失败：{e}"),
                    risk: true,
                });
                continue;
            }
        };
        let Some(row) = row else {
            outside += 1;
            continue;
        };
        for (id, k) in [(a, "source_sesno"), (b, "target_sesno")] {
            if let Some(s) = raw["model"][k].as_u64() {
                if versions.insert(id, s).is_some_and(|old| old != s) {
                    return Err("同一支管在扫描中切换了模型版本，未保留混合读数".into());
                }
            } else {
                partial = true
            }
        }
        let hit = row.method == Method::Intersection;
        let value = row.value;
        let mut note: String = if hit {
            "网格相交，标记不是接触点".into()
        } else if spec.limit > 0. {
            format!(
                "外表面净距，距参考限值 {:+.2} mm，不是规范判定",
                value - spec.limit
            )
        } else {
            "网格外表面净距，未设参考限值".into()
        };
        let rooms = room_names
            .get(a)
            .into_iter()
            .chain(room_names.get(b))
            .flatten()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        if !rooms.is_empty() {
            note.push_str(&format!(
                " · 来源房间 {}",
                rooms.into_iter().collect::<Vec<_>>().join("、")
            ))
        }
        report.lines.push(Reading {
            name: format!("{a} ↔ {b}"),
            value: Some(value),
            points: if hit {
                None
            } else {
                Some([row.points[0], row.points[1]])
            },
            note,
            risk: hit || value < spec.limit,
        });
        evidence.push(raw)
    }
    if partial {
        report
            .notes
            .push("候选、版本或网格覆盖不完整，不能据此排除风险".into())
    }
    report.lines.sort_by(|a, b| {
        b.risk.cmp(&a.risk).then_with(|| {
            a.value
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.value.unwrap_or(f64::INFINITY))
        })
    });
    report.notes.push(format!("局部试算，不写归档。来源 {} 根支管 · 去重 {} 对 · 超范围 {outside} 对 · 失败 {failed} 对。",mains.len(),pairs.len()));
    if report.lines.is_empty() {
        report
            .notes
            .push("范围内未取得有效读数，不代表符合规范。".into())
    }
    report.json=json!({"trial":true,"input":spec,"branches":mains,"rooms":room_names,"pairs":pairs,"failed":failed,"outside":outside,"partial":partial,"evidence":evidence}).to_string();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn room_scan_rejects_mismatched_rooms_and_discloses_truncation() {
        let tree = json!({"rooms":[{"refno":"7_10","room_num":"R","specs":[{"unit_types":[{"noun":"BRAN","units":[{"refno":"7_1","noun":"BRAN"}]}]}]}],"tubes_truncated":true});
        assert!(branches_in_room(&tree, "7/11").is_err());
        let (name, ids, partial) = branches_in_room(&tree, "7/10").unwrap();
        assert_eq!(name, "R");
        assert_eq!(ids, ["7/1"]);
        assert!(partial);
    }
    #[test]
    fn local_pair_identity_is_order_independent_and_has_no_self_pairs() {
        let mut pairs = std::collections::BTreeSet::new();
        let mut insert = |a: &str, b: &str| {
            if let Some(p) = ordered_pair(a, b) {
                pairs.insert(p);
            }
        };
        insert("7/1", "7/2");
        insert("7/2", "7/1");
        insert("7/1", "7/1");
        assert_eq!(pairs.len(), 1);
        assert_eq!(
            pairs.first().unwrap(),
            &("7/1".to_owned(), "7/2".to_owned())
        );
    }
    #[tokio::test]
    async fn branch_checks_use_selected_sources_and_deduplicate_pairs() {
        let (base, thread) = crate::measurement::http_tests::server(3, |req| {
            if req.contains("nearby/branches") {
                let id = if req.contains("7%2F1") || req.contains("7%2f1") {
                    "7_2"
                } else {
                    "7_1"
                };
                return json!({"total_count":1,"has_more":false,"truncated_candidates":false,"results":[{"refno":id,"noun":"BRAN"}]});
            }
            assert!(req.contains("surface-clearance"));
            json!({"success":true,"unit":"mm","method":"surface_to_surface","accuracy_class":"exact-surface","target_kind":"any","source":{"refno":"7/1"},"target":{"refno":"7/2"},"result":{"source_point":[0,0,0],"target_point":[0,120,0],"distance_mm":120,"intersects":false,"witness":"closest-points"}})
        });
        let id = Identity::default();
        let stop = AtomicBool::new(false);
        let api = Api {
            base: &base,
            id: &id,
            cancel: &stop,
        };
        let mut s = Spec::new(Task::Workbench);
        s.search = eng::Search::Branches;
        s.source = "7/1,7/2".into();
        s.reach = 500.;
        let report = local_scan(&api, &s).await.unwrap();
        thread.join().unwrap();
        assert_eq!(report.lines.len(), 1);
        assert_eq!(report.lines[0].value, Some(120.));
        assert!(report.snapshot.is_none());
        assert!(report.csv().contains("7/1"));
        s.source.clear();
        assert!(local_scan(&api, &s).await.is_err());
    }
}
