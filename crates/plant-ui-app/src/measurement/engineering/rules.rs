use super::*;

fn incomplete(row: &Value) -> bool {
    let c = &row["coverage"];
    row["truncated"] != false
        || !matches!(
            row["verdict"].as_str(),
            Some("passed" | "violated" | "not_applicable")
        )
        || c["pending"] != 0
        || c["unchecked"] != 0
        || c["applicable"].as_u64().is_none()
        || c["checked"] != c["applicable"]
        || c["reasons"].as_object().is_none_or(|r| !r.is_empty())
        || row["verdict"] == "passed" && (c["checked"] == 0 || row["violation_total"] != 0)
}
fn comparison(run: &Value, items: &[Value]) -> Option<eng::Snapshot> {
    let summary = &run["summary"];
    let rows = summary["rule_results"].as_array()?;
    let mut marks = HashSet::new();
    if run["status"] != "completed"
        || run["readiness_status"] != "passed"
        || run["durable"] != true
        || run["rule_pack_checksum"].as_str()?.trim().is_empty()
        || run["rule_pack_revision"].as_u64().is_none()
        || run["watermarks"].as_array()?.is_empty()
        || run["watermarks"]
            .as_array()?
            .iter()
            .any(|w| !w["dbnum"].as_u64().is_some_and(|db| marks.insert(db)))
        || summary["total_findings"] != items.len()
        || summary["geometry_coverage_version"] != 1
        || summary["pending_count"] != 0
        || summary["details_complete"] != true
        || summary["degraded_reasons"].as_array()?.len() != 0
        || rows.is_empty()
        || summary["rules_run"] != rows.len()
        || rows.iter().any(incomplete)
        || rows
            .iter()
            .try_fold(0_u64, |n, r| n.checked_add(r["violation_total"].as_u64()?))?
            != items.len() as u64
        || run["engines"].as_array()?.is_empty()
        || run["precise"].as_bool().is_none()
        || run["respect_scope"].as_bool().is_none()
    {
        return None;
    }
    let mut fingerprints = std::collections::BTreeSet::new();
    for item in items {
        let key = item["fingerprint"].as_str()?;
        if item["kind"] != "violation"
            || key.len() != 27
            || !key
                .strip_prefix("v1:")?
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
            || !fingerprints.insert(key.to_owned())
        {
            return None;
        }
    }
    let mut criteria = json!({});
    for key in [
        "project",
        "namespace",
        "mdb",
        "scope",
        "rules",
        "engines",
        "bran_refno",
        "attr_refnos",
        "precise",
        "respect_scope",
        "rule_pack_checksum",
        "rule_pack_revision",
        "watermarks",
    ] {
        criteria[key] = run[key].clone();
    }
    criteria["applied"] = json!(
        rows.iter()
            .map(|r| (&r["engine"], &r["rule_id"], &r["effective_requirement"]))
            .collect::<Vec<_>>()
    );
    Some(eng::Snapshot {
        scope: criteria.to_string(),
        fingerprints,
    })
}
fn identity(api: &Api<'_>, run: &Value) -> Result<(), String> {
    for (key, expected) in [
        ("project", &api.id.project),
        ("mdb", &api.id.mdb),
        ("namespace", &api.id.namespace),
    ] {
        if !expected.is_empty() && run[key].as_str() != Some(expected.as_str()) {
            return Err("批次项目或数据范围不匹配".into());
        }
    }
    Ok(())
}
fn findings(run: &Value, items: &[Value]) -> Result<Report, String> {
    let mut out = Report::default();
    let mut seen = HashSet::new();
    let id = field(run, "run_id")?;
    for f in items {
        if f["run_id"] != id || !seen.insert(f["seq"].as_u64().ok_or("缺少问题序号")?) {
            return Err("重复或跨批次明细".into());
        }
        let kind = match field(f, "kind")? {
            "pending_review" => "待复核",
            "violation" => "违规",
            _ => return Err("未知问题类型".into()),
        };
        let value = if f["measured_mm"].is_null() {
            None
        } else {
            Some(num(&f["measured_mm"])?)
        };
        let w = &f["witness"];
        let points = if w["intersects"] == false {
            let a = position(&w["source_point"])?;
            let b = position(&w["target_point"])?;
            let d = f["exact_surface_mm"].as_f64().or(value);
            d.filter(|d| (distance(a, b) - *d).abs() <= 0.5)
                .map(|_| [a, b])
        } else {
            None
        };
        let source = field(f, "source_refno")?;
        let target = f["target_refno"].as_str().unwrap_or("");
        out.lines.push(Reading {
            name: format!("{} · {source} {target}", field(f, "rule_id")?),
            value,
            points,
            note: format!(
                "{kind} · {} · {} · {} {}",
                f["severity"].as_str().unwrap_or("未分级"),
                f["room_num"].as_str().unwrap_or(""),
                f["effective_requirement"].as_str().unwrap_or(""),
                f["detail"].as_str().unwrap_or("")
            ),
            risk: true,
        });
    }
    out.snapshot = comparison(run, items);
    out.notes.push(format!(
        "历史批次 {id} · 规则包 {} · {} 条归档明细，非当前模型实测。",
        run["rule_pack_revision"],
        items.len()
    ));
    if out.snapshot.is_none() {
        out.notes
            .push("覆盖、版本、水位或指纹不完整，禁止据此判断问题消除。".into())
    }
    out.json = json!({"run":run,"findings":items}).to_string();
    Ok(out)
}
async fn archive(api: &Api<'_>, s: &Spec) -> Result<Report, String> {
    let id = s.scope.trim();
    if id.is_empty() {
        let page = api
            .get(
                "rule-check/runs",
                &[("limit", "100".into()), ("offset", "0".into())],
            )
            .await?;
        let rows = list(&page, "items")?;
        let total = page["total"].as_u64().ok_or("缺少批次总数")?;
        if page["offset"] != 0 || total < rows.len() as u64 {
            return Err("批次分页不一致".into());
        }
        let mut seen = HashSet::new();
        let mut out = Report::default();
        for row in rows {
            identity(api, row)?;
            let id = field(row, "run_id")?;
            if !seen.insert(id) {
                return Err("批次编号重复".into());
            }
            out.lines.push(Reading {
                name: id.into(),
                value: None,
                points: None,
                note: format!(
                    "{} · 规则包 {} · 问题 {} · 待复核 {}",
                    field(row, "status")?,
                    row["rule_pack_revision"],
                    row["summary"]["total_findings"],
                    row["summary"]["pending_count"]
                ),
                risk: row["status"] != "completed"
                    || row["summary"]["verdict"] != "passed"
                    || row["summary"]["details_complete"] != true,
            });
        }
        if total > rows.len() as u64 {
            out.notes.push(format!(
                "仅显示最近 {} / {total} 个批次，可输入历史运行号查阅。",
                rows.len()
            ))
        }
        out.json = page.to_string();
        return Ok(out);
    }
    if id.len() > 180
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
    {
        return Err("运行号格式无效".into());
    }
    let path = format!("rule-check/runs/{}", api::urlencode(id));
    let run = api.get(&path, &[]).await?;
    identity(api, &run)?;
    if run["run_id"] == id
        && matches!(
            run["status"].as_str(),
            Some("queued" | "pending" | "running" | "cancelling" | "cancelled" | "failed")
        )
    {
        return Ok(Report {
            notes: vec![format!(
                "批次 {id} · {}，没有已完成结论",
                field(&run, "status")?
            )],
            json: json!({"run":run}).to_string(),
            ..Default::default()
        });
    }
    if run["run_id"] != id || !matches!(run["status"].as_str(), Some("completed" | "degraded")) {
        return Err("未取得该批次已完成的归档结果".into());
    }
    let mut items = vec![];
    let mut total = None;
    loop {
        let offset = items.len();
        let page = api
            .get(
                &format!("{path}/findings"),
                &[("offset", offset.to_string()), ("limit", "100".into())],
            )
            .await?;
        let n = page["total"].as_u64().ok_or("明细总数缺失")?;
        let rows = list(&page, "items")?;
        if page["run_id"] != id
            || page["offset"] != offset
            || total.is_some_and(|old| old != n)
            || rows.len() > 100
            || (offset + rows.len()) as u64 > n
            || (offset as u64) < n && rows.is_empty()
        {
            return Err("批次分页不一致".into());
        }
        total = Some(n);
        items.extend_from_slice(rows);
        if items.len() as u64 == n {
            break;
        }
    }
    findings(&run, &items)
}

pub(in crate::measurement) fn formal_body(spec: &Spec) -> Result<Value, String> {
    if spec.task != Task::Rules {
        return Err("只允许从规则页面创建批次".into());
    }
    let engine = if spec.scope.is_empty() {
        "spatial"
    } else {
        spec.scope.as_str()
    };
    let rules = spec
        .rules
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；'))
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    if rules.is_empty() || rules.iter().collect::<HashSet<_>>().len() != rules.len() {
        return Err("请明确选择不重复的规则".into());
    }
    if !spec.full_scope {
        return quick_body(engine, &rules, eng::ids(&spec.source)?);
    }
    if !spec.source.trim().is_empty() || !matches!(engine, "spatial" | "rooms" | "attrs" | "bran") {
        return Err("全项目不可混入局部构件或未知引擎".into());
    }
    Ok(
        json!({"engines":[engine],"rules":rules,"precise":true,"respect_scope":true,"allow_degraded":false,"allow_while_writing":false}),
    )
}
fn quick_body(engine: &str, rules: &[&str], ids: Vec<String>) -> Result<Value, String> {
    if ids.is_empty()
        || rules.is_empty()
        || rules.iter().collect::<HashSet<_>>().len() != rules.len()
    {
        return Err("请明确选择范围和不重复的规则，不能自动扩大为全项目".into());
    }
    let mut body = json!({"engines":[engine],"rules":rules,"precise":true,"respect_scope":true,"allow_degraded":false});
    match engine {
        "spatial" => body["scope"] = json!(ids),
        "bran" if ids.len() == 1 => body["bran_refno"] = json!(ids[0]),
        "attrs" => body["attr_refnos"] = json!(ids),
        "rooms" => return Err("房间引擎不支持局部范围，请查阅已有批次".into()),
        _ => return Err("支管规则须明确指定一根 BRAN".into()),
    }
    Ok(body)
}
fn quick_result(v: &Value, pack: &Value, engine: &str, rules: &[&str]) -> Result<Report, String> {
    if v["rule_pack_revision"] != pack["revision"] || v["rule_pack_checksum"] != pack["checksum"] {
        return Err("运行期间规则包已改变，请重新读取".into());
    }
    let summary = &v["summary"];
    let mut out = Report::default();
    let mut remaining = rules.iter().copied().collect::<HashSet<_>>();
    let mut count = 0_u64;
    let mut pending = 0_u64;
    for row in list(summary, "rule_results")? {
        let id = field(row, "rule_id")?;
        if row["engine"] != engine || !remaining.remove(id) {
            return Err("结果包含未请求、重复或跨引擎规则".into());
        }
        let n = row["violation_total"].as_u64().ok_or("缺少问题数量")?;
        count = count.checked_add(n).ok_or("问题数量越界")?;
        let c = &row["coverage"];
        pending = pending
            .checked_add(c["pending"].as_u64().ok_or("待复核数量缺失")?)
            .ok_or("待复核数量越界")?;
        let uncertain = incomplete(row)
            || summary["details_complete"] != true
            || summary["geometry_coverage_version"] != 1
            || v["readiness_status"] != "passed";
        let state = if n > 0 {
            "检出问题"
        } else if uncertain {
            "覆盖不全，待复核"
        } else if row["verdict"] == "not_applicable" {
            "不适用"
        } else {
            "本次未检出"
        };
        out.lines.push(Reading {
            name: id.into(),
            value: None,
            points: None,
            note: format!(
                "{state} · 问题 {n} · 核实 {}/{} · 待复核 {} · {}",
                c["checked"],
                c["applicable"],
                c["pending"],
                row["effective_requirement"].as_str().unwrap_or("")
            ),
            risk: n > 0 || uncertain,
        });
    }
    if !remaining.is_empty()
        || summary["total_findings"] != count
        || summary["pending_count"] != pending
    {
        return Err("规则覆盖或问题汇总不一致".into());
    }
    out.notes.push(format!(
        "快速检查，不留档 · 问题 {count} · 待复核 {pending} · 规则包 {}",
        pack["revision"]
    ));
    for w in list(v, "warnings")? {
        out.notes.push(w.as_str().ok_or("无效运行提示")?.to_owned())
    }
    Ok(out)
}

pub(super) async fn run(api: &Api<'_>, s: &Spec) -> Result<Report, String> {
    if s.task == Task::Workbench {
        return if s.search == eng::Search::Archive {
            archive(api, s).await
        } else {
            super::scan::local_scan(api, s).await
        };
    }
    let engine = if s.scope.is_empty() {
        "spatial"
    } else {
        s.scope.as_str()
    };
    let route = match engine {
        "spatial" => "rule-check/rules",
        "bran" => "rule-check/bran/rules",
        "rooms" => "rule-check/rooms/rules",
        "attrs" => "rule-check/attrs/rules",
        _ => return Err("未知规则引擎".into()),
    };
    let pack = api.get("rule-check/rule-pack", &[]).await?;
    if pack["active"] != true
        || pack["revision"].as_u64().is_none()
        || field(&pack, "checksum")?.trim().is_empty()
        || !pack["overrides"].is_object()
        || !api.id.project.is_empty() && pack["project"].as_str() != Some(api.id.project.as_str())
    {
        return Err("缺少本项目有效规则包或版本校验依据".into());
    }
    let rules = s
        .rules
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；'))
        .filter(|r| !r.is_empty())
        .collect::<Vec<_>>();
    if !rules.is_empty() {
        if rules
            .iter()
            .any(|k| pack["overrides"][*k]["enabled"] == false)
        {
            return Err("选择的规则已被项目禁用".into());
        }
        let body = quick_body(engine, &rules, eng::ids(&s.source)?)?;
        let v = api.post("rule-check/quick-run", body.clone()).await?;
        let mut out = quick_result(&v, &pack, engine, &rules)?;
        out.json = json!({"request":body,"response":v}).to_string();
        return Ok(out);
    }
    let catalogue = api.get(route, &[]).await?;
    let mut out = Report::default();
    let mut seen = HashSet::new();
    for row in catalogue.as_array().ok_or("规则目录不可用")? {
        let id = field(row, "id").or_else(|_| field(row, "rule_id"))?;
        if !seen.insert(id) {
            return Err("规则目录编号重复".into());
        }
        let ov = &pack["overrides"][id];
        let disabled = ov["enabled"] == false;
        let value = if engine == "spatial" && row["unit"] == "mm" {
            if ov.get("threshold_mm").is_some() {
                Some(num(&ov["threshold_mm"])?)
            } else {
                row["threshold_mm"].as_f64()
            }
        } else {
            None
        };
        let title = row["title"]
            .as_str()
            .or_else(|| row["name"].as_str())
            .unwrap_or("项目规则");
        out.lines.push(Reading {
            name: id.into(),
            value,
            points: None,
            note: format!(
                "{title} · {}{}",
                row["requirement"].as_str().unwrap_or(""),
                if disabled {
                    " · 已禁用"
                } else if ov.get("threshold_mm").is_some() {
                    " · 采用项目覆盖值"
                } else {
                    ""
                }
            ),
            risk: disabled,
        });
    }
    out.notes.push(format!(
        "规则包 {} · 仅供读数对照，等号及适用范围以规则正文为准。",
        pack["revision"]
    ));
    match api.get("rule-check/readiness-audit", &[]).await {
        Ok(audit) => out.notes.push(format!(
            "就绪度 · {} · 本引擎 {}",
            audit["status"], audit["engine_readiness"][engine]
        )),
        Err(e) => {
            api.check()?;
            out.notes.push(format!("就绪度未核实：{e}"))
        }
    }
    out.json=json!({"revision":pack["revision"],"checksum":pack["checksum"],"overrides":pack["overrides"],"catalogue":catalogue}).to_string();
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formal_scope_requires_opt_in_and_nonempty_rules() {
        let mut s = Spec::new(Task::Rules);
        s.rules = "R001".into();
        assert!(formal_body(&s).is_err());
        s.source = "1/2".into();
        assert_eq!(formal_body(&s).unwrap()["scope"], json!(["1/2"]));
        s.full_scope = true;
        assert!(formal_body(&s).is_err());
        s.source.clear();
        let req = formal_body(&s).unwrap();
        assert!(req.get("scope").is_none());
        assert_eq!(req["allow_degraded"], false);
        s.rules.clear();
        assert!(formal_body(&s).is_err());
    }
    #[test]
    fn scoped_request_never_expands() {
        assert!(quick_body("spatial", &["x"], vec![]).is_err());
        assert!(quick_body("rooms", &["x"], vec!["1/2".into()]).is_err());
        assert_eq!(
            quick_body("bran", &["x"], vec!["1/2".into()]).unwrap()["bran_refno"],
            "1/2"
        );
        assert_eq!(
            quick_body("attrs", &["x"], vec!["1/2".into()]).unwrap()["attr_refnos"],
            json!(["1/2"])
        );
    }
    #[test]
    fn integrated_coverage_is_flattened_and_bound_to_the_loaded_pack() {
        let pack = json!({"revision":0,"checksum":"a"});
        let mut v = json!({"rule_pack_revision":0,"rule_pack_checksum":"a","warnings":[],"readiness_status":"passed","summary":{"geometry_coverage_version":1,"details_complete":true,"total_findings":0,"pending_count":0,"rule_results":[{"engine":"spatial","rule_id":"x","verdict":"passed","violation_total":0,"truncated":false,"coverage":{"pending":0,"checked":1,"unchecked":0,"applicable":1,"reasons":{}}}]}});
        assert!(!quick_result(&v, &pack, "spatial", &["x"]).unwrap().lines[0].risk);
        v["summary"]["rule_results"][0]["coverage"]["unchecked"] = json!(1);
        assert!(quick_result(&v, &pack, "spatial", &["x"]).unwrap().lines[0].risk);
        v["rule_pack_revision"] = json!(1);
        assert!(quick_result(&v, &pack, "spatial", &["x"]).is_err());
    }
    #[test]
    fn reject_cross_run_and_repeated_sequences() {
        let run = json!({"run_id":"a"});
        let item = json!({"run_id":"a","seq":1,"kind":"pending_review","source_refno":"2/3","rule_id":"x"});
        assert!(findings(&run, &[item.clone(), item.clone()]).is_err());
        assert!(findings(&json!({"run_id":"b"}), &[item]).is_err());
    }
}
