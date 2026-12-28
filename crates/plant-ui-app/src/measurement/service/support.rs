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
            "ambiguous_end" => "安装端不唯一",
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
    if d < 0. || (distance(a, b) - d).abs() > 0.1 {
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
    let mut result = SupportResult {
        source: id.to_slash_string(),
        partial: v["partial"] == true,
        versions: versions.clone(),
        groups: Vec::new(),
    };
    let name = SUPPORT.get(q.operation).ok_or("未知支吊架计算")?.1;
    let records_start = out.records.len();
    for key in ["results", "candidates"] {
        for r in list(v, key)? {
            let (method, basis) = evidence(r)?;
            if (method == Method::Support) != (key == "results") {
                return Err("支吊架复核分组与确认状态不一致".into());
            }
            let pending = method == Method::Review;
            let mut parts = Vec::new();
            let part = |row, label, value, points| SupportPart {
                row: Some(row),
                label,
                value: Some(value),
                pending,
                reason: basis.clone(),
                points,
            };
            let missing = |label, reason: &str| SupportPart {
                row: None,
                label,
                value: None,
                pending: false,
                reason: reason.into(),
                points: None,
            };
            let mut add = |other: RefU64,
                           pts: [P; 2],
                           d: f64,
                           status: Method,
                           detail: String,
                           relation: SupportRelation|
             -> Result<usize, String> {
                let mut row = pair_record(q, status, [id, other], pts, d, name)?;
                row.versions = versions.clone();
                row.group = name.into();
                row.detail = detail;
                row.support = Some(SupportEvidence {
                    relation,
                    partial: result.partial,
                    warnings: Vec::new(),
                });
                let index = out.records.len();
                out.records.push(row);
                Ok(index)
            };
            let (title, kind) = match q.operation {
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
                    let anchor_id = anchor.to_slash_string();
                    let group = if q.s2 {
                        for (i, key) in ["x", "y", "z"].iter().enumerate() {
                            let h = r["distances"].get(*key).ok_or("支架缺少轴向命中状态")?;
                            let axis = key.to_uppercase();
                            if h.is_null() {
                                out.warnings.push(format!("{anchor_id} {axis} 轴未命中"));
                                parts.push(missing(
                                    SupportLabel::Axis(i, 0),
                                    "搜索范围内无可用交点",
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
                            let target = reference(h, "refno")?;
                            let row = add(
                                target,
                                [p, b],
                                d,
                                status,
                                format!("{sign}{axis} · {kind} {anchor_id} · {reason}"),
                                SupportRelation::Axis {
                                    anchor: anchor_id.clone(),
                                    axis: i,
                                },
                            )?;
                            parts.push(SupportPart {
                                row: Some(row),
                                label: SupportLabel::Axis(i, dir[i] as i8),
                                value: Some(d),
                                pending: status == Method::Review,
                                reason: format!(
                                    "{} {} · {reason}",
                                    h["noun"].as_str().unwrap_or("目标"),
                                    target.to_slash_string()
                                ),
                                points: Some([p, b]),
                            });
                        }
                        (
                            format!("方钢起端 · {anchor_id}"),
                            SupportKind::Axes { point: p },
                        )
                    } else {
                        let fallback = r["anchor_kind"] == "beam.free_end";
                        if fallback && !pending {
                            return Err("横臂替代点不能作为已确认圆板".into());
                        }
                        let title = if fallback {
                            "横臂替代点"
                        } else if r["anchor_kind"] == "disc.center" {
                            "圆板中心"
                        } else {
                            "定位点"
                        };
                        (
                            format!("{title} · {anchor_id}"),
                            SupportKind::Anchor { point: p, fallback },
                        )
                    };
                    if parts.iter().all(|part| part.row.is_none()) {
                        let row = add(
                            anchor,
                            [p, p],
                            p[2],
                            method,
                            format!(
                                "{kind} E {:.2} N {:.2} U {:.2} mm · {basis}",
                                p[0], p[1], p[2]
                            ),
                            SupportRelation::Anchor { anchor: anchor_id },
                        )?;
                        out.records[row].inputs[0].label = "定位点标高".into();
                        parts.push(part(row, SupportLabel::Elevation, p[2], Some([p, p])));
                    }
                    group
                }
                1 | 2 => {
                    let panel = reference(r, "panel_refno")?;
                    let section = reference(r, "section_refno")?.to_slash_string();
                    let center = point(&r["panel_center"])?;
                    let gap = number(&r["contact_distance_mm"])?;
                    let intersects = r["intersects"].as_bool().ok_or("未提供埋板相交状态")?;
                    if gap < 0. {
                        return Err("埋板间隙不能为负".into());
                    }
                    if !intersects && gap > 1e-5 && method == Method::Support {
                        return Err("存在正间隙的埋板不能确认为接触".into());
                    }
                    let panel_name = r["name"].as_str().unwrap_or("埋板");
                    let label = format!(
                        "{panel_name} · {} / 型钢 {section}",
                        panel.to_slash_string()
                    );
                    let detail =
                        format!("{panel_name} · 型钢 {section} · 表面间隙 {gap:.3} mm · {basis}");
                    if q.operation == 1 {
                        let contact = if r["contact_point"].is_null() {
                            None
                        } else {
                            Some(point(&r["contact_point"])?)
                        };
                        // 板中心只能用于定位，不能与接触点连成间隙测线。
                        let row = add(
                            panel,
                            [contact.unwrap_or(center); 2],
                            gap,
                            method,
                            detail,
                            SupportRelation::Panel {
                                section,
                                center,
                                contact,
                            },
                        )?;
                        parts.push(part(row, SupportLabel::Gap, gap, contact.map(|p| [p; 2])));
                        (
                            label,
                            SupportKind::Plate {
                                center,
                                contact,
                                intersects,
                            },
                        )
                    } else {
                        let delta = point(&r["vector"])?;
                        let start = point(&r["anchor_point"])?;
                        let anchor = reference(r, "anchor_refno")?.to_slash_string();
                        if (0..3).any(|i| (center[i] - start[i] - delta[i]).abs() > 0.1) {
                            return Err("埋板偏移与连接点、板中心不一致".into());
                        }
                        let title = format!(
                            "{label} · 生根点 {anchor} {}",
                            r["anchor_kind"].as_str().unwrap_or("")
                        );
                        let row = add(
                            panel,
                            [start, center],
                            V::from(delta).length(),
                            method,
                            format!(
                                "ΔX {:.3} ΔY {:.3} ΔZ {:.3} mm · 生根点 {anchor} · {detail}",
                                delta[0], delta[1], delta[2]
                            ),
                            SupportRelation::Offset { section, anchor },
                        )?;
                        let mut a = start;
                        for i in 0..3 {
                            let mut b = a;
                            b[i] = center[i];
                            parts.push(part(row, SupportLabel::Delta(i), delta[i], Some([a, b])));
                            a = b;
                        }
                        (
                            title,
                            SupportKind::Offset {
                                start,
                                center,
                                delta,
                            },
                        )
                    }
                }
                3 => {
                    let a = point(&r["clamp_point"])?;
                    let b = point(&r["axis_point"])?;
                    let d = measured(a, b, r)?;
                    let segment = r["segment_refno"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("管夹缺少对应管段")?
                        .replace('_', "/");
                    let implicit = r["implicit"]
                        .as_bool()
                        .unwrap_or_else(|| segment.contains('~'));
                    let fit = &r["fit"];
                    let matched = fit["diameter_match"] == true;
                    let overlap = fit["axial_overlap"] == true;
                    if method == Method::Support && (!matched || !overlap) {
                        return Err("未核实管径匹配或轴向覆盖，不能确认夹持配合".into());
                    }
                    let mut detail = format!("管夹至轴线 · {segment} · {basis}");
                    let fit = if fit.is_null() {
                        None
                    } else {
                        let diameter = number(&fit["outside_diameter_mm"])?;
                        let opening = number(&fit["opening_mm"])?;
                        let ends = [point(&fit["segment_start"])?, point(&fit["segment_end"])?];
                        let coverage = if overlap { "覆盖" } else { "不足" };
                        detail.push_str(&format!(
                            " · 外径 {diameter:.2} mm，开口 {opening:.2} mm，轴向{coverage}"
                        ));
                        Some(SupportFit {
                            diameter,
                            opening,
                            ends,
                            matched,
                            overlap,
                        })
                    };
                    let branch = reference(r, "bran_refno")?;
                    let row = add(
                        branch,
                        [a, b],
                        d,
                        method,
                        detail,
                        SupportRelation::Clamp {
                            segment: segment.clone(),
                        },
                    )?;
                    parts.push(part(row, SupportLabel::Deviation, d, Some([a, b])));
                    if let Some(fit) = &fit {
                        parts.push(part(
                            row,
                            SupportLabel::Diameter,
                            fit.diameter,
                            Some(fit.ends),
                        ));
                        parts.push(part(
                            row,
                            SupportLabel::Opening,
                            fit.opening,
                            Some(fit.ends),
                        ));
                    }
                    let component = r["component_refno"]
                        .as_str()
                        .map(|v| format!(" · 关联构件 {}", v.replace('_', "/")))
                        .unwrap_or_default();
                    let label = if implicit {
                        "隐式直段"
                    } else {
                        "显式管件"
                    };
                    (
                        format!(
                            "BRAN {} · {label} {segment}{component}",
                            branch.to_slash_string()
                        ),
                        SupportKind::Clamp {
                            segment,
                            implicit,
                            fit,
                        },
                    )
                }
                4 => {
                    let a = point(&r["support_point"])?;
                    let branch = reference(r, "bran_refno")?.to_slash_string();
                    for (side, label, left) in [("left", "左", true), ("right", "右", false)] {
                        let hit = r.get(side).ok_or("托盘跨度缺少邻架状态")?;
                        if hit.is_null() {
                            out.warnings.push(format!("{branch} {label}侧无可用邻架"));
                            parts.push(missing(SupportLabel::Span(left), "此侧无可用邻架"));
                            continue;
                        }
                        let (status, reason) = evidence(hit)?;
                        if method == Method::Support && status == Method::Review {
                            return Err("已确认跨度含未核实的邻架".into());
                        }
                        let b = point(&hit["point"])?;
                        let d = measured(a, b, hit)?;
                        let neighbor = reference(hit, "support_refno")?;
                        let row = add(
                            neighbor,
                            [a, b],
                            d,
                            status,
                            format!("{label}侧跨度 · 分支 {branch} · {reason}"),
                            SupportRelation::Span {
                                branch: branch.clone(),
                                left,
                            },
                        )?;
                        parts.push(SupportPart {
                            row: Some(row),
                            label: SupportLabel::Span(left),
                            value: Some(d),
                            pending: status == Method::Review,
                            reason: format!("邻架 {} · {reason}", neighbor.to_slash_string()),
                            points: Some([a, b]),
                        });
                    }
                    (format!("BRAN {branch}"), SupportKind::Span { point: a })
                }
                _ => return Err("未知支吊架计算".into()),
            };
            result.groups.push(SupportGroup {
                title,
                basis,
                pending,
                kind,
                parts,
            });
        }
    }
    // 后续方向、邻架也可能产生覆盖警告，待全部解析后再归档。
    for row in &mut out.records[records_start..] {
        if let Some(evidence) = &mut row.support {
            evidence.warnings.clone_from(&out.warnings);
        }
    }
    if out.records.len() == records_start {
        out.warnings.push(
            if result.partial {
                "覆盖不完整，暂时无法判断"
            } else {
                "当前会话未匹配到可用对象"
            }
            .into(),
        );
    }
    out.support = Some(result);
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
        let parts = &out.support.as_ref().unwrap().groups[0].parts;
        assert_eq!(parts[0].row, None);
        assert_eq!(parts[1].row, Some(0));
        assert!(!parts[1].pending && parts[2].pending);
        assert!(matches!(parts[2].label, SupportLabel::Axis(2, -1)));
        assert!(
            matches!(&out.records[1].support.as_ref().unwrap().relation, SupportRelation::Axis { anchor, axis: 2 } if anchor == "7/3")
        );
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
        let out = read(&query(1), &v).unwrap();
        assert_eq!(out.records[0].value, 0.);
        assert_eq!(out.records[0].points, [[11., -12., 13.]; 2]);
        assert_eq!(out.support.unwrap().groups[0].parts[0].points, None);
        assert!(matches!(
            out.records[0].support.as_ref().unwrap().relation,
            SupportRelation::Panel { contact: None, .. }
        ));
        let out = read(&query(2), &v).unwrap();
        let parts = &out.support.as_ref().unwrap().groups[0].parts;
        assert_eq!(
            parts.iter().map(|p| p.reading()).collect::<Vec<_>>(),
            ["+10.000", "-14.000", "+10.000"]
        );
        assert!(parts.iter().all(|p| p.row == Some(0)));
        assert_eq!(parts[1].points, Some([[11., 2., 3.], [11., -12., 3.]]));
        let row = &out.records[0];
        assert!(
            matches!(&row.support.as_ref().unwrap().relation, SupportRelation::Offset {section,anchor} if section == "7/6" && anchor == "7/7")
        );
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
        let empty = out.support.unwrap();
        assert!(empty.groups.is_empty() && !empty.partial);
        assert_eq!(empty.versions, [(9, 88)]);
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
        let parts = &out.support.as_ref().unwrap().groups[0].parts;
        assert_eq!(parts[0].value, None);
        assert_eq!(parts[0].row, None);
        assert_eq!(parts[1].row, Some(0));
        assert_eq!(parts[1].value, Some(1600.));
        assert_eq!(
            out.records[0].support.as_ref().unwrap().warnings,
            out.warnings
        );
        assert!(out.warnings.iter().any(|s| s.contains("左侧")));
        v["results"][0]["right"]["distance_mm"] = json!(0);
        assert!(read(&query(4), &v).is_err());
    }
    #[test]
    fn s1_fallback_and_empty_s2_keep_elevation_without_inventing_hits() {
        let mut q = query(0);
        q.s2 = false;
        let mut item = json!({"confidence":"confirmed","reason_codes":[],"basis":"beam","suppo_type":"S1","anchor_refno":"7_3","anchor_kind":"beam.free_end","anchor_point":[1,2,-3],"distances":null});
        let mut v = response(item.clone(), false);
        v["applied"] = json!({"suppo_type":"S1"});
        assert!(read(&q, &v).is_err());
        item["confidence"] = json!("review");
        item["reason_codes"] = json!(["arm_fallback"]);
        v = response(item, true);
        v["applied"] = json!({"suppo_type":"S1"});
        let out = read(&q, &v).unwrap();
        assert_eq!(out.records[0].value, -3.);
        assert_eq!(out.records[0].method, Method::Review);
        assert!(matches!(
            out.support.unwrap().groups[0].kind,
            SupportKind::Anchor { fallback: true, .. }
        ));
        q.s2 = true;
        let mut v = response(
            json!({"confidence":"confirmed","reason_codes":[],"basis":"box","suppo_type":"S2","anchor_refno":"7_3","anchor_kind":"box.start","anchor_point":[1,2,-3],"distances":{"x":null,"y":null,"z":null}}),
            false,
        );
        v["applied"] = json!({"suppo_type":"S2","radius":5000,"target_nouns":["BOX","CYLI"]});
        let out = read(&q, &v).unwrap();
        let parts = &out.support.as_ref().unwrap().groups[0].parts;
        assert!(
            parts[..3]
                .iter()
                .all(|part| part.row.is_none() && part.value.is_none())
        );
        assert!(matches!(parts[3].label, SupportLabel::Elevation));
        assert_eq!(parts[3].row, Some(0));
        assert_eq!(out.records.len(), 1);
        assert_eq!(out.records[0].inputs[0].label, "定位点标高");
    }

    #[test]
    fn zero_gap_uses_only_contact_and_preserves_distinct_sections_after_reload() {
        let mut v = response(
            json!({"confidence":"confirmed","reason_codes":[],"basis":"mesh","panel_refno":"7_5","section_refno":"7_6","panel_center":[11,-12,13],"contact_point":[3,4,5],"contact_distance_mm":0,"intersects":true}),
            false,
        );
        let mut second = v["results"][0].clone();
        second["section_refno"] = json!("7_8");
        v["results"].as_array_mut().unwrap().push(second);
        v["warnings"] = json!(["范围外未检查", "索引已截断"]);
        v["partial"] = json!(true);
        let out = read(&query(1), &v).unwrap();
        let groups = &out.support.as_ref().unwrap().groups;
        let saved = serde_json::to_string(&out.records).unwrap();
        let rows: Vec<Record> = serde_json::from_str(&saved).unwrap();
        assert_eq!(rows.len(), 2);
        let contact = [3., 4., 5.];
        for (i, section) in ["7/6", "7/8"].into_iter().enumerate() {
            let part = &groups[i].parts[0];
            assert_eq!(part.row, Some(i));
            assert_eq!(part.points, Some([contact; 2]));
            assert_eq!(rows[i].points, [contact; 2]);
            assert_eq!(rows[i].value, 0.);
            let evidence = rows[i].support.as_ref().unwrap();
            assert!(evidence.partial);
            assert_eq!(evidence.warnings, out.warnings);
            assert!(evidence.warnings.iter().any(|w| w == "索引已截断"));
            assert!(
                matches!(&evidence.relation, SupportRelation::Panel {section: s, center, contact: Some(p)} if s == section && *p == contact && *center == [11.,-12.,13.])
            );
        }
    }

    #[test]
    fn span_confidence_and_reason_belong_to_the_individual_neighbor() {
        let mut item = json!({"confidence":"review","reason_codes":["possible_neighbor"],"basis":"group","bran_refno":"7_11","support_point":[20,0,0],
            "left":{"confidence":"review","reason_codes":["ambiguous_neighbor"],"basis":"left-hit","support_refno":"7/13","point":[20,0,-700],"distance_mm":700},
            "right":{"confidence":"confirmed","reason_codes":[],"basis":"right-hit","support_refno":"7/12","point":[20,0,1600],"distance_mm":1600}});
        let q = query(4);
        let out = read(&q, &response(item.clone(), true)).unwrap();
        let group = &out.support.as_ref().unwrap().groups[0];
        assert!(group.pending && group.basis.contains("相邻支架待复核"));
        let left = &group.parts[0];
        let right = &group.parts[1];
        assert!(left.pending && left.reason.contains("多个邻架"));
        assert!(!right.pending && right.reason.contains("right-hit"));
        let rows: Vec<Record> =
            serde_json::from_str(&serde_json::to_string(&out.records).unwrap()).unwrap();
        let left = &rows[left.row.unwrap()];
        let right = &rows[right.row.unwrap()];
        assert_eq!(left.method, Method::Review);
        assert!(left.detail.contains("多个邻架"));
        assert_eq!(right.method, Method::Support);
        assert_eq!(right.value, 1600.);
        assert!(right.detail.contains("right-hit"));
        assert!(!right.detail.contains("相邻支架待复核") && !right.detail.contains("多个邻架"));
        assert!(
            matches!(&right.support.as_ref().unwrap().relation, SupportRelation::Span {branch, left: false} if branch == "7/11")
        );
        item["confidence"] = json!("confirmed");
        item["reason_codes"] = json!([]);
        assert!(read(&q, &response(item, false)).is_err());
    }

    #[test]
    fn clamp_fit_is_not_a_second_or_third_distance_record() {
        let r = json!({"confidence":"review","reason_codes":["diameter_mismatch"],"basis":"axis","bran_refno":"1_2",
            "segment_refno":"1_3~1_4","implicit":true,"clamp_point":[0,0,0],"axis_point":[0,0,0],"distance_mm":0.0052,
            "fit":{"outside_diameter_mm":89,"opening_mm":93.5701,"diameter_match":false,"axial_overlap":true,
            "segment_start":[0,0,0],"segment_end":[0,0,100]}});
        let out = read(&query(3), &response(r, true)).unwrap();
        assert_eq!(out.records.len(), 1);
        let g = &out.support.as_ref().unwrap().groups[0];
        assert!(
            matches!(&out.records[0].support.as_ref().unwrap().relation, SupportRelation::Clamp {segment} if segment == "1/3~1/4")
        );
        assert_eq!(g.parts.len(), 3);
        assert!(g.parts.iter().all(|p| p.pending && p.row == Some(0)));
        assert_eq!(g.parts[0].reading(), "0.00520");
    }
}
