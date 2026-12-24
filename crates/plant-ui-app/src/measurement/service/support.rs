//! 支吊架复核接口会分别判定每个轴向命中和左右邻架。
use super::*;
use serde_json::json;

pub(super) fn nouns(input: &str) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    if !input.trim().is_empty() {
        for item in input.split([',', '，']) {
            let name = item.trim().to_ascii_uppercase();
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
            {
                return Err("附加类型请用逗号分隔，例如 BOX,CYLI".into());
            }
            if !result.contains(&name) {
                result.push(name);
            }
        }
    }
    Ok(result)
}
fn parameters(v: &Value, q: &Query) -> Result<(), String> {
    let applied = &v["applied"];
    let expected = match (q.operation, q.s2) {
        (0, false) => json!({"suppo_type":"S1"}),
        (0, true) => json!({"suppo_type":"S2","radius":q.range,"target_nouns":nouns(&q.nouns)?}),
        _ => json!({"tolerance":q.tolerance}),
    };
    if !applied.is_object()
        || applied["suppo_type"] != expected["suppo_type"]
        || ["radius", "tolerance"]
            .iter()
            .any(|&k| applied[k].as_f64() != expected[k].as_f64())
        || applied["target_nouns"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            != expected["target_nouns"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
        || (!applied["target_nouns"].is_null() && !applied["target_nouns"].is_array())
    {
        return Err("服务返回的支吊架计算条件与本次请求不一致".into());
    }
    Ok(())
}
fn reference(v: &Value, key: &str) -> Result<RefU64, String> {
    v[key]
        .as_str()
        .and_then(parse_id)
        .filter(|id| id.get_0() > 0)
        .ok_or_else(|| format!("支吊架结果缺少有效的 {key}"))
}
fn evidence(item: &Value) -> Result<(Method, String), String> {
    let codes = list(item, "reason_codes")?;
    let method = match (item["confidence"].as_str(), codes.is_empty()) {
        (Some("confirmed"), true) => Method::Support,
        (Some("review"), false) => Method::Review,
        _ => return Err("支吊架判定与复核原因不匹配".into()),
    };
    let mut detail = item["basis"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("支吊架缺少计算依据")?
        .to_string();
    for code in codes {
        let reason = match code
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("支吊架复核原因无效")?
        {
            "positive_gap" => "存在正间隙，仅为近邻",
            "endpoint_fallback" => "使用型钢端点代替连接节点",
            "geometry_incomplete" => "网格或开孔不完整",
            "arm_fallback" => "采用横臂自由端代替圆板",
            "index_incomplete" => "空间索引不完整",
            "diameter_mismatch" => "估算开口与外径不一致",
            "unverified_fit" => "夹持配合缺少尺寸依据",
            "insufficient_overlap" => "夹持范围超出管段",
            "ambiguous_segment" => "夹点对应多个管段",
            "unverified_attachment" => "附件归属未核实",
            "possible_neighbor" => "相邻支架待复核",
            "incomplete_neighbors" => "可能遗漏更近的支架",
            "ambiguous_neighbor" => "同一位置存在多个邻架",
            "off_center_clamp" => "夹点偏离轴线超过 1 mm",
            "approximate_station" => "支撑位置为估算值",
            s => s,
        };
        detail.push_str(" · ");
        detail.push_str(reason);
    }
    Ok((method, detail))
}
fn measured(a: P, b: P, r: &Value) -> Result<f64, String> {
    let d = number(&r["distance_mm"])?;
    if (distance(a, b) - d).abs() > 0.1 {
        return Err("支吊架距离与测点坐标不相符".into());
    }
    Ok(d)
}
pub(super) fn decode(q: &Query, id: RefU64, v: &Value, out: &mut Output) -> Result<(), String> {
    if v["unit"] != "mm" || v["result_mode"] != "review" {
        return Err("支吊架接口未返回毫米制复核结果，请核对模型服务版本".into());
    }
    check_id(&v["source_refno"], id)?;
    parameters(v, q)?;
    if v["source"]["noun"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
        || !v["partial"].is_boolean()
        || list(v, "warnings")?.iter().any(|w| !w.is_string())
    {
        return Err("支吊架返回的构件或覆盖信息不完整".into());
    }
    let mut versions: Vec<_> = sessions(&v["source_version"])?
        .into_iter()
        .map(|(db, (n, _))| (db, n))
        .collect();
    versions.sort_unstable();
    warnings(v, out);
    let name = SUPPORT[q.operation].1;
    for key in ["results", "candidates"] {
        for r in list(v, key)? {
            let (method, basis) = evidence(r)?;
            if (method == Method::Support) != (key == "results") {
                return Err("支吊架复核分组与确认状态不一致".into());
            }
            let mut add = |other: RefU64,
                           pts: [P; 2],
                           d: f64,
                           status: Method,
                           detail: String|
             -> Result<(), String> {
                let mut row = pair_record(q, status, [id, other], pts, d, name)?;
                row.versions = versions.clone();
                row.group = name.into();
                row.detail = detail;
                out.records.push(row);
                Ok(())
            };
            match q.operation {
                0 => {
                    let p = point(&r["anchor_point"])?;
                    let anchor = reference(r, "anchor_refno")?;
                    if r["suppo_type"] != if q.s2 { "S2" } else { "S1" }
                        || (q.s2 && !r["distances"].is_object())
                        || (!q.s2 && r.get("distances") != Some(&Value::Null))
                    {
                        return Err("支架定位类型或轴向结果不匹配".into());
                    }
                    let kind = match r["anchor_kind"].as_str() {
                        Some("beam.free_end") => "横臂自由端",
                        Some("box.start") => "方钢起端",
                        Some("disc.center") => "圆板中心",
                        _ => "定位点",
                    };
                    let mut hits = 0;
                    if q.s2 {
                        for (i, key) in ["x", "y", "z"].iter().enumerate() {
                            let h = r["distances"].get(*key).ok_or("支架缺少轴向命中状态")?;
                            if h.is_null() {
                                out.warnings.push(format!(
                                    "{} {} 轴未命中",
                                    anchor.to_slash_string(),
                                    key.to_uppercase()
                                ));
                                continue;
                            }
                            let (status, reason) = evidence(h)?;
                            let b = point(&h["hit_point"])?;
                            let dir = point(&h["direction"])?;
                            let d = measured(p, b, h)?;
                            if dir[i].abs() != 1.
                                || d > q.range + 0.001
                                || (0..3).any(|j| {
                                    (j != i && dir[j] != 0.)
                                        || (b[j] - p[j] - d * dir[j]).abs() > 0.1
                                })
                            {
                                return Err("S2 命中与搜索方向或半径不符".into());
                            }
                            let sign = if dir[i] < 0. { "−" } else { "+" };
                            add(
                                reference(h, "refno")?,
                                [p, b],
                                d,
                                status,
                                format!(
                                    "{sign}{} · {kind} {} · {reason}",
                                    key.to_uppercase(),
                                    anchor.to_slash_string()
                                ),
                            )?;
                            hits += 1;
                        }
                    }
                    if hits == 0 {
                        add(
                            anchor,
                            [p, p],
                            p[2],
                            method,
                            format!(
                                "{kind} E {:.2} N {:.2} U {:.2} mm · {basis}",
                                p[0], p[1], p[2]
                            ),
                        )?;
                        if let Some(row) = out.records.last_mut() {
                            row.inputs[0].label = "定位点标高".into();
                        }
                    }
                }
                1 | 2 => {
                    let panel = reference(r, "panel_refno")?;
                    let section = reference(r, "section_refno")?;
                    let center = point(&r["panel_center"])?;
                    let gap = number(&r["contact_distance_mm"])?;
                    let intersects = r["intersects"].as_bool().ok_or("未提供埋板相交状态")?;
                    if !intersects && gap > 1e-5 && method == Method::Support {
                        return Err("存在正间隙的埋板不能确认为接触".into());
                    }
                    let detail = format!(
                        "{} · 型钢 {} · 表面间隙 {gap:.3} mm · {basis}",
                        r["name"].as_str().unwrap_or("埋板"),
                        section.to_slash_string()
                    );
                    if q.operation == 1 {
                        let contact = if r["contact_point"].is_null() {
                            center
                        } else {
                            point(&r["contact_point"])?
                        };
                        add(panel, [center, contact], gap, method, detail)?;
                    } else {
                        let delta = point(&r["vector"])?;
                        let a = point(&r["anchor_point"])?;
                        let anchor = reference(r, "anchor_refno")?;
                        if (0..3).any(|i| (center[i] - a[i] - delta[i]).abs() > 0.1) {
                            return Err("埋板偏移与连接点、板中心不一致".into());
                        }
                        add(
                            panel,
                            [a, center],
                            V::from(delta).length(),
                            method,
                            format!(
                                "ΔX {:.3} ΔY {:.3} ΔZ {:.3} mm · 生根点 {} · {detail}",
                                delta[0],
                                delta[1],
                                delta[2],
                                anchor.to_slash_string()
                            ),
                        )?;
                    }
                }
                3 => {
                    let a = point(&r["clamp_point"])?;
                    let b = point(&r["axis_point"])?;
                    let d = measured(a, b, r)?;
                    let segment = r["segment_refno"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("管夹缺少对应管段")?;
                    let fit = &r["fit"];
                    if method == Method::Support
                        && (fit["diameter_match"] != true || fit["axial_overlap"] != true)
                    {
                        return Err("未核实管径匹配或轴向覆盖，不能确认夹持配合".into());
                    }
                    let mut detail = format!("管夹至轴线 · {segment} · {basis}");
                    if !fit.is_null() {
                        let od = number(&fit["outside_diameter_mm"])?;
                        let opening = number(&fit["opening_mm"])?;
                        point(&fit["segment_start"])?;
                        point(&fit["segment_end"])?;
                        let overlap = if fit["axial_overlap"] == true {
                            "覆盖"
                        } else {
                            "不足"
                        };
                        detail.push_str(&format!(
                            " · 外径 {od:.2} mm，开口 {opening:.2} mm，轴向{overlap}"
                        ));
                    }
                    add(reference(r, "bran_refno")?, [a, b], d, method, detail)?;
                }
                _ => {
                    let a = point(&r["support_point"])?;
                    let branch = reference(r, "bran_refno")?;
                    for (side, label) in [("left", "左"), ("right", "右")] {
                        let hit = r.get(side).ok_or("托盘跨度缺少邻架状态")?;
                        if hit.is_null() {
                            out.warnings
                                .push(format!("{} {label}侧无可用邻架", branch.to_slash_string()));
                            continue;
                        }
                        let (status, reason) = evidence(hit)?;
                        if method == Method::Support && status == Method::Review {
                            return Err("已确认跨度含未核实的邻架".into());
                        }
                        let b = point(&hit["point"])?;
                        let d = measured(a, b, hit)?;
                        add(
                            reference(hit, "support_refno")?,
                            [a, b],
                            d,
                            if method == Method::Review {
                                method
                            } else {
                                status
                            },
                            format!(
                                "{label}侧跨度 · 分支 {} · {basis} · {reason}",
                                branch.to_slash_string()
                            ),
                        )?;
                    }
                }
            }
        }
    }
    if out.records.is_empty() {
        out.warnings.push(
            if v["partial"] == true {
                "覆盖不完整，暂时无法判断"
            } else {
                "当前会话未匹配到可用对象"
            }
            .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn query(operation: usize) -> Query {
        Query {
            tool: Tool::Structure,
            mode: Mode::Support,
            operation,
            range: 5000.,
            s2: true,
            nouns: "box， CYLI,BOX".into(),
            ..Default::default()
        }
    }
    fn response(row: Value, review: bool) -> Value {
        let mut v = json!({"unit":"mm","source_refno":"7_1","source":{"noun":"STRU"},"result_mode":"review",
            "source_version":{"dbnum":9,"sesno":88,"databases":[{"dbnum":9,"sesno":88,"db_type":"DESI"}]},
            "applied":{"tolerance":1},"partial":false,"warnings":[],"results":[],"candidates":[]});
        v[if review { "candidates" } else { "results" }] = json!([row]);
        v
    }
    fn read(q: &Query, v: &Value) -> Result<Output, String> {
        let mut out = Output::default();
        decode(q, RefU64::from_two_nums(7, 1), v, &mut out)?;
        Ok(out)
    }
    #[test]
    fn s2_preserves_axis_evidence_and_rejects_wrong_parameters_or_points() {
        let q = query(0);
        let mut v = response(
            json!({"confidence":"review","reason_codes":["geometry_incomplete"],"basis":"box.start","suppo_type":"S2","anchor_point":[0,0,0],"anchor_refno":"7/3","anchor_kind":"box.start","distances":{
                "x":null,
                "y":{"confidence":"confirmed","reason_codes":[],"basis":"mesh_ray","refno":"8_3","noun":"WALL","direction":[0,1,0],"distance_mm":512.756,"hit_point":[0,512.756,0]},
                "z":{"confidence":"review","reason_codes":["geometry_incomplete"],"basis":"mesh_ray","refno":"8_4","noun":"FLOOR","direction":[0,0,-1],"distance_mm":858,"hit_point":[0,0,-858]}
            }}),
            true,
        );
        v["applied"] = json!({"suppo_type":"S2","radius":5000,"target_nouns":["BOX","CYLI"]});
        let out = read(&q, &v).unwrap();
        assert_eq!(out.records.len(), 2);
        assert_eq!(out.records[0].method, Method::Support);
        assert_eq!(out.records[1].method, Method::Review);
        assert_eq!(out.records[1].versions, [(9, 88)]);
        assert!(out.records[1].detail.contains("开孔"));
        assert!(out.warnings[0].contains("X 轴未命中"));
        assert!(nouns("BOX,,CYLI").is_err());
        for (pointer, bad) in [
            ("/applied/radius", json!(100)),
            ("/source_version/sesno", json!(87)),
            (
                "/candidates/0/distances/y/hit_point",
                json!([512.756, 0, 0]),
            ),
            ("/candidates/0/distances/z/direction", json!([0, 0, 1])),
            ("/candidates/0/distances/y/refno", json!("")),
            ("/candidates/0/reason_codes", json!([])),
        ] {
            let mut wrong = v.clone();
            *wrong.pointer_mut(pointer).unwrap() = bad;
            assert!(read(&q, &wrong).is_err(), "{pointer}");
        }
    }
    #[test]
    fn panel_gap_and_offset_are_independent() {
        let mut v = response(
            json!({"confidence":"confirmed","reason_codes":[],"basis":"mesh","panel_refno":"7/5","section_refno":"7/6","panel_center":[11,-12,13],"contact_distance_mm":0,"intersects":true,"anchor_point":[1,2,3],"anchor_refno":"7/7","vector":[10,-14,10]}),
            false,
        );
        assert_eq!(read(&query(1), &v).unwrap().records[0].value, 0.);
        let row = read(&query(2), &v).unwrap().records.remove(0);
        assert!((row.value - 396_f64.sqrt()).abs() < 1e-9);
        assert!(row.detail.contains("ΔY -14.000"));
        v["results"][0]["vector"][1] = json!(14);
        assert!(read(&query(2), &v).is_err());
        v["results"][0]["intersects"] = json!(false);
        v["results"][0]["contact_distance_mm"] = json!(0.05);
        assert!(read(&query(1), &v).is_err());
        v["results"] = json!([]);
        let out = read(&query(1), &v).unwrap();
        assert!(out.records.is_empty() && out.warnings[0].contains("未匹配"));
    }
    #[test]
    fn clamp_fit_and_span_endpoints_are_checked() {
        let mut v = response(
            json!({"confidence":"confirmed","reason_codes":[],"basis":"projection","bran_refno":"7/8","segment_refno":"7_9~7_10","implicit":true,"component_refno":"7_9","clamp_point":[1,0,0],"axis_point":[1,0,0],"distance_mm":0,
          "fit":{"diameter_match":false,"axial_overlap":true,"segment_start":[0,0,0],"segment_end":[2,0,0],"opening_mm":89.1,"outside_diameter_mm":89}}),
            false,
        );
        assert!(read(&query(3), &v).is_err());
        v["results"][0]["fit"]["diameter_match"] = json!(true);
        assert_eq!(
            read(&query(3), &v).unwrap().records[0].method,
            Method::Support
        );
        let mut v = response(
            json!({"confidence":"confirmed","reason_codes":[],"basis":"atta","bran_refno":"7/11","support_point":[20,0,0],"left":null,"right":{"confidence":"confirmed","reason_codes":[],"basis":"atta","support_refno":"7/12","point":[20,0,1600],"distance_mm":1600}}),
            false,
        );
        let out = read(&query(4), &v).unwrap();
        assert_eq!(out.records.len(), 1);
        assert_eq!(out.records[0].value, 1600.);
        assert!(out.warnings.iter().any(|s| s.contains("左侧")));
        v["results"][0]["right"]["distance_mm"] = json!(0);
        assert!(read(&query(4), &v).is_err());
    }
}
