use super::*;
use glam::DMat4;

fn matrix(v: &Value) -> Result<DMat4, String> {
    let a: [f64; 16] =
        serde_json::from_value(v["world_transform"].clone()).map_err(|_| "缺少设计放置矩阵")?;
    let m = DMat4::from_cols_array(&a);
    let axes = [m.x_axis, m.y_axis, m.z_axis];
    if v["unit"] != "mm"
        || !m.is_finite()
        || m.w_axis.w != 1.
        || (m.determinant() - 1.).abs() > 1e-6
        || axes
            .iter()
            .any(|u| u.w != 0. || (u.length() - 1.).abs() > 1e-6)
        || (0..3).any(|i| axes[i].dot(axes[(i + 1) % 3]).abs() > 1e-6)
        || !valid(m.w_axis.truncate().into())
    {
        return Err("设计放置不是毫米刚体变换".into());
    }
    Ok(m)
}

pub(super) fn verified<'a>(v: &'a Value, id: &str) -> Result<&'a Value, String> {
    let ver = &v["source_version"];
    let mut dbs = HashSet::new();
    let rows = list(ver, "databases")?;
    if name(v, "refno")? != id
        || v["dbnum"] != ver["dbnum"]
        || ver["sesno"].as_u64().is_none()
        || rows.iter().any(|r| {
            r["sesno"].as_u64().is_none() || !r["dbnum"].as_u64().is_some_and(|db| dbs.insert(db))
        })
        || !rows.iter().any(|r| {
            r["db_type"] == "DESI" && r["dbnum"] == ver["dbnum"] && r["sesno"] == ver["sesno"]
        })
    {
        return Err("对象或模型库版本未核实".into());
    }
    Ok(ver)
}
fn consistent(v: &Value, w: &Value) -> Result<(), String> {
    if v["dbnum"] != w["dbnum"] || v["sesno"] != w["sesno"] {
        return Err("设计会话不一致".into());
    }
    let deps = list(w, "databases")?;
    if !list(v, "databases")?.iter().all(|db| {
        deps.iter().any(|d| {
            d["dbnum"] == db["dbnum"] && d["sesno"] == db["sesno"] && d["db_type"] == db["db_type"]
        })
    }) {
        return Err("目录依赖版本不一致".into());
    }
    Ok(())
}
async fn attrs(api: &Api<'_>, id: &str, noun: &str, ver: &Value) -> Result<Value, String> {
    let v = api.post("element/attributes", json!({"refno":id})).await?;
    if v["complete"] != true
        || name(&v, "refno")? != id
        || v["noun"] != noun
        || v["dbnum"] != ver["dbnum"]
        || v["sesno"] != ver["sesno"]
    {
        return Err(format!("{noun} {id} 属性不完整或版本不符"));
    }
    list(&v, "attributes")?;
    Ok(v)
}
fn attr<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    let mut rows = v["attributes"]
        .as_array()?
        .iter()
        .filter(|r| r["name"] == k);
    let first = rows.next()?;
    (rows.next().is_none() && first["is_unset"] != true).then_some(&first["value"])
}
fn reference(v: &Value, k: &str) -> Result<String, String> {
    attr(v, k)
        .and_then(Value::as_str)
        .and_then(parse_id)
        .map(|r| r.to_slash_string())
        .ok_or_else(|| format!("缺少唯一有效的 {k}"))
}
fn size(v: &Value, k: &str) -> Option<f64> {
    attr(v, k)?.as_f64().filter(|x| x.is_finite() && *x > 0.)
}

fn port(v: &Value, n: u64) -> Result<(V, V), String> {
    let mut points = list(v, "points")?.iter().filter(|p| p["number"] == n);
    let p = points.next().ok_or_else(|| format!("未找到 P{n}"))?;
    if points.next().is_some()
        || list(v, "unresolved")?.iter().any(|p| p["number"] == n)
        || p["noun"] != "PTAX"
    {
        return Err(format!("P{n} 并非唯一已解析的 PTAX"));
    }
    let dir = V::from(position(&p["dir"])?);
    if (dir.length() - 1.).abs() > 1e-6 {
        return Err(format!("P{n} 方向无效"));
    }
    let m = matrix(v)?;
    Ok((
        m.transform_point3(position(&p["pt"])?.into()),
        m.transform_vector3(dir).normalize(),
    ))
}
fn valve(v: &Value) -> Result<(P, P, Option<f64>), String> {
    if v["catalogue"]["point_set"]
        .as_str()
        .is_none_or(str::is_empty)
        || list(v, "points")?
            .iter()
            .any(|p| match p["number"].as_u64() {
                Some(1 | 2) => p["bore"].as_f64().is_none_or(|b| b <= 0.),
                Some(3) => {
                    !matches!(p.get("bore"), Some(Value::Null))
                        && !p["bore"].as_f64().is_some_and(|b| b.is_finite() && b > 0.)
                }
                _ => false,
            })
    {
        return Err("缺少目录点集、主通径或辅助 P3 依据".into());
    }
    let (a, x) = port(v, 1)?;
    let (b, y) = port(v, 2)?;
    let (p, r) = port(v, 3)?;
    let axis = (b - a).try_normalize().ok_or("阀门两端口重合")?;
    let t = (p - a).dot(axis);
    let delta = p - (a + t * axis);
    if t <= 1e-6
        || t >= a.distance(b) - 1e-6
        || axis.cross(x).length() > 1e-6
        || axis.cross(y).length() > 1e-6
        || x.dot(y) > -0.999999
        || axis.dot(y) < 0.999999
        || axis.dot(r).abs() > 1e-6
        || delta.cross(r).length() > 1e-6
        || delta.dot(r) <= 1e-6
    {
        return Err("不能核实直通阀 P3 与主管轴线的关系".into());
    }
    let bore = list(v, "points")?
        .iter()
        .find(|p| p["number"] == 3)
        .and_then(|p| p["bore"].as_f64());
    Ok((p.into(), r.into(), bore))
}
fn walkway(s: &mut Spec, m: DMat4, a: &Value) -> Result<(), String> {
    let (Some(dx), Some(dy), Some(h)) = (size(a, "XLEN"), size(a, "YLEN"), size(a, "ZLEN")) else {
        return Err("BOX 缺少长宽高".into());
    };
    if m.z_axis.z.abs() < 0.99999 {
        return Err("请选择直立的通道 BOX".into());
    }
    let along = if dx >= dy { m.x_axis } else { m.y_axis }.truncate();
    let center = m.w_axis.truncate() - V::Z * h / 2.;
    let offset = along * dx.max(dy) / 2.;
    s.path = [center - offset, center + offset]
        .map(|p| format!("{}, {}, {}", p.x, p.y, p.z))
        .join("\n");
    s.size = [dx.max(dy), dx.min(dy), h];
    Ok(())
}
pub(super) async fn anchor(api: &Api<'_>, s: &Spec) -> Result<Report, String> {
    let ids = eng::ids(&s.source)?;
    let [id] = ids.as_slice() else {
        return Err("请先指定一个来源构件".into());
    };
    let v = design::body(
        api.base,
        api.id,
        parse_id(id).ok_or("无效来源")?,
        false,
        false,
    )
    .await?;
    let ver = verified(&v, id)?;
    if v["source"] != "e3d-model" {
        return Err("缺少设计点集来源".into());
    }
    let m = matrix(&v)?;
    let noun = field(&v, "noun")?;
    let a = attrs(api, id, noun, ver).await?;
    let mut q = s.clone();
    q.read_design = false;
    let mut notes = vec![];
    let hint = match s.task {
        Task::Valve => {
            if noun != "VALV" {
                return Err("请选择直通阀 VALV".into());
            }
            let owner = reference(&a, "OWNER")?;
            let branch = design::body(
                api.base,
                api.id,
                parse_id(&owner).ok_or("无效支管")?,
                false,
                true,
            )
            .await?;
            api.check()?;
            consistent(ver, verified(&branch, &owner)?)?;
            if branch["noun"] != "BRAN" || branch["unit"] != "mm" || branch["source"] != "e3d-model"
            {
                return Err("未核实阀门所属支管".into());
            }
            let mut rows = list(&branch, "members")?
                .iter()
                .filter(|r| name(r, "refno").as_ref() == Ok(id));
            let part = rows.next().ok_or("支管未包含选中阀门")?;
            if rows.next().is_some()
                || part["noun"] != "VALV"
                || part["dbnum"] != ver["dbnum"]
                || matrix(part)? != m
            {
                return Err("阀门成员不唯一或放置不符".into());
            }
            let (origin, axis, bore) = valve(part)?;
            let (direct_origin, direct_axis, direct_bore) = valve(&v)?;
            if distance(origin, direct_origin) > 0.01
                || distance(axis, direct_axis) > 1e-6
                || direct_bore != bore
            {
                return Err("阀门与支管目录 P3 不一致，未采用基准".into());
            }
            q.origin = origin;
            q.axis = axis;
            if let Some(bore) = bore {
                notes.push(format!("P3 带通径 {bore} mm，可能是工艺接口。只显示候选位置，不能认定操作轴。请在模型核对后决定是否采用。"));
            }
            if s.shape == eng::Shape::Wheel
                && let Some(d) = size(&a, "HANDWHEEL_DIAMETER")
            {
                q.size[1] = d
            }
            if s.shape == eng::Shape::Stem
                && let Some(d) = size(&a, "STROKE")
            {
                q.travel = d
            }
            "已核实所属支管与点集位置。请核对手轮直径、行程和实际转轴，其余尺寸保留输入值。"
        }
        Task::Path => {
            if noun != "BOX" {
                return Err("通道基准仅支持直立 BOX".into());
            }
            walkway(&mut q, m, &a)?;
            "已取 BOX 地面中心线及净宽净高。应用后会替换路径。"
        }
        Task::Equipment => {
            q.origin = m.w_axis.truncate().into();
            q.axis = m.x_axis.truncate().into();
            if s.shape == eng::Shape::Lift {
                q.axis = V::Z.into();
                "设备原点，沿世界竖直向上拆卸。"
            } else if let Ok((o, d)) = port(&v, 80) {
                q.origin = o.into();
                q.axis = d.into();
                "已取目录 P80 及朝向。固定子件保留为障碍。"
            } else {
                "未核实 P80，采用构件原点和本地 X 轴。请核对操作面。"
            }
        }
        _ => return Err("该检查不支持自动基准".into()),
    };
    let poses = q.poses()?.0;
    notes.extend([
        format!("{noun} {id} · 会话 {} · {hint}", ver["sesno"]),
        format!(
            "基准 {:.3?} · 轴向 {:.4?} · 尺寸 {:.2?} · 行程 {:.2}",
            q.origin, q.axis, q.size, q.travel
        ),
    ]);
    Ok(Report {
        notes,
        poses,
        proposal: Some(Box::new(q)),
        ..Default::default()
    })
}

fn contains(a: V, b: V, p: V) -> bool {
    let Some(d) = (b - a).try_normalize() else {
        return false;
    };
    let t = (p - a).dot(d);
    t >= -0.05 && t <= a.distance(b) + 0.05 && (p - a).cross(d).length() <= 0.05
}
fn bottom(a: V, b: V, p: V, od: f64, layer: f64) -> Option<P> {
    let dir = (b - a).try_normalize()?;
    let horizontal = dir.x.hypot(dir.y);
    if horizontal <= 0.01 || od <= 0. || !od.is_finite() || !contains(a, b, p) {
        return None;
    }
    let foot = p - V::Z * (od / 2. + layer) / horizontal;
    let along = (foot - a).dot(dir);
    (along > 0. && along < a.distance(b)).then_some(foot.into())
}
pub(super) async fn stations(api: &Api<'_>, s: &Spec) -> Result<Report, String> {
    let ids = eng::ids(&s.source)?;
    let [branch] = ids.as_slice() else {
        return Err("请选择一根支管 BRAN".into());
    };
    let v = design::body(
        api.base,
        api.id,
        parse_id(branch).ok_or("无效支管")?,
        false,
        true,
    )
    .await?;
    let ver = verified(&v, branch)?;
    let line = api
        .get("spatial/centerline", &[("refno", branch.clone())])
        .await?;
    let segs = list(&line, "segments")?;
    if v["source"] != "e3d-model"
        || v["noun"] != "BRAN"
        || v["unit"] != "mm"
        || line["segment_count"] != segs.len()
        || !(0.0..=1000.).contains(&s.extra)
        || !valid(s.origin)
    {
        return Err("支管身份、轴线完整性或厚度无效".into());
    }
    let lv = verified(&line, branch)?;
    if lv["dbnum"] != ver["dbnum"]
        || lv["sesno"] != ver["sesno"]
        || list(lv, "databases")?.iter().any(|d| {
            ver["databases"].as_array().is_some_and(|rows| {
                rows.iter().any(|q| {
                    q["dbnum"] == d["dbnum"]
                        && (q["sesno"] != d["sesno"] || q["db_type"] != d["db_type"])
                })
            })
        })
    {
        return Err("管轴与设计点集版本不一致".into());
    }
    let mut members = HashMap::new();
    let mut points = vec![];
    let mut welds = vec![];
    for m in list(&v, "members")? {
        let id = name(m, "refno")?;
        if members.insert(id.clone(), field(m, "noun")?).is_some() {
            return Err("支管成员重复".into());
        }
        if !matches!(m["noun"].as_str(), Some("ATTA" | "WELD")) {
            continue;
        }
        if m["dbnum"] != ver["dbnum"] {
            return Err("附件库号不符".into());
        }
        let p = matrix(m)?.w_axis.truncate();
        if m["noun"] == "WELD" {
            welds.push((id, p));
            continue;
        }
        let a = attrs(api, &id, "ATTA", ver).await?;
        if reference(&a, "OWNER")? != *branch {
            return Err("附件支管归属不符".into());
        }
        if list(&a, "attributes")?
            .iter()
            .filter(|r| r["name"] == "CREF")
            .count()
            != 1
        {
            return Err("吊点缺少唯一的 CREF 属性".into());
        }
        if list(&a, "attributes")?
            .iter()
            .any(|r| r["name"] == "CREF" && (r["is_unset"] == true || r["value"] == "0/0"))
        {
            continue;
        }
        let hanger = reference(&a, "CREF")?;
        let h = attrs(api, &hanger, "HANG", ver).await?;
        if reference(&h, "HREF")? != id {
            return Err(format!("吊点 {id} 与吊架 {hanger} 未双向关联"));
        }
        points.push((id, hanger, p));
    }
    let mut out = Report::default();
    let mut assigned = HashSet::new();
    let selected = if s.support_part.is_some() {
        eng::ids(&s.target)?
    } else {
        vec![]
    };
    if s.support_part.is_some()
        && (selected.len() != 1 || !points.iter().any(|p| selected.contains(&p.0)))
    {
        return Err("核实指定零件前，请输入本支管唯一吊点 ATTA 编号".into());
    }
    for tube in segs
        .iter()
        .filter(|t| t["implicit"] == true && t["noun"] == "TUBI")
    {
        let a = V::from(position(&tube["start"])?);
        let b = V::from(position(&tube["end"])?);
        if a.distance(b) <= 0.05 || (a.distance(b) - num(&tube["length_mm"])?).abs() > 0.05 {
            return Err("直段长度与轴线不符".into());
        }
        let mut group = points
            .iter()
            .filter(|(_, _, p)| contains(a, b, *p))
            .collect::<Vec<_>>();
        group.sort_by(|x, y| x.2.distance(a).total_cmp(&y.2.distance(a)));
        let tube_id = field(tube, "refno")?;
        let diameter = &tube["diameter_evidence"];
        for &(id, hanger, p) in &group {
            if !assigned.insert(id) {
                return Err(format!("吊点 {id} 匹配多根有限直段，不能确认归属"));
            }
            out.lines.push(Reading {
                name: format!("吊点 {id} ↔ {hanger}"),
                value: None,
                points: Some([p.to_array(); 2]),
                note: format!("{tube_id} · ATTA 与 HANG 双向核实"),
                risk: false,
            });
            for (end, q) in tube_id.split('~').zip([a, b]) {
                let Some(key) = parse_id(end).map(|x| x.to_slash_string()) else {
                    continue;
                };
                if let Some(noun @ ("TEE" | "ELBO" | "BEND")) = members.get(&key).copied() {
                    out.lines.push(Reading {
                        name: format!("{id} 至 {noun} 接口 {key}"),
                        value: Some(p.distance(q)),
                        points: Some([p.to_array(), q.into()]),
                        note: tube_id.into(),
                        risk: false,
                    });
                }
            }
            for (w, q) in welds.iter().filter(|(_, q)| contains(a, b, *q)) {
                out.lines.push(Reading {
                    name: format!("{id} 至焊口 {w}"),
                    value: Some(p.distance(*q)),
                    points: Some([p.to_array(), q.to_array()]),
                    note: tube_id.into(),
                    risk: false,
                });
            }
            if s.support_part.is_some() && selected.contains(id) {
                if diameter["source"] != "catalogue"
                    || diameter["catalogue_od_mm"] != tube["outside_diameter_mm"]
                {
                    return Err("缺少吊点直管目录外径".into());
                }
                section::section(
                    api,
                    s,
                    a,
                    b,
                    *p,
                    num(&tube["outside_diameter_mm"])?,
                    &mut out,
                )
                .await?;
            }
            if s.manual_plane {
                if diameter["source"] == "catalogue"
                    && diameter["catalogue_od_mm"] == tube["outside_diameter_mm"]
                    && let Some(foot) =
                        bottom(a, b, *p, num(&tube["outside_diameter_mm"])?, s.extra)
                {
                    let gap = foot[2] - s.origin[2];
                    let state = if gap.abs() <= 0.5 {
                        "接触带内"
                    } else if gap < 0. {
                        "疑似干涉"
                    } else {
                        "有间隙"
                    };
                    out.lines.push(Reading {
                        name: format!("{id} 管底至手填支承面"),
                        value: Some(gap),
                        points: Some([foot, [foot[0], foot[1], s.origin[2]]]),
                        note: format!(
                            "{state} · 目录外径，保温 {:.2} mm，未核实有限支承面",
                            s.extra
                        ),
                        risk: true,
                    })
                } else {
                    out.notes
                        .push(format!("{id} 未核实目录外径或管底投影越界，未算标高差"))
                }
            }
        }
        for pair in group.windows(2) {
            let (x, y) = (pair[0], pair[1]);
            let d = x.2.distance(y.2);
            if d <= 0.05 {
                return Err("同一直段吊点重合".into());
            }
            let note = if s.limit > 0. {
                format!("{tube_id} · 手填上限剩余 {:.2} mm", s.limit - d)
            } else {
                tube_id.into()
            };
            out.lines.push(Reading {
                name: format!("同直段吊点中心距 {} ↔ {}", x.0, y.0),
                value: Some(d),
                points: Some([x.2.into(), y.2.into()]),
                note,
                risk: s.limit > 0. && d > s.limit,
            });
        }
    }
    if assigned.len() != points.len() {
        return Err("有吊点未匹配到唯一有限直段，已撤下跨度".into());
    }
    if points.is_empty() {
        return Err("未找到可核实的支吊点".into());
    }
    out.notes.push(format!(
        "支管 {branch} · 会话 {} · 仅同一 TUBI 内统计跨度，非整架承重判定。",
        ver["sesno"]
    ));
    out.json=json!({"branch":branch,"version":ver,"stations":points.iter().map(|(id,h,p)|json!({"atta":id,"hanger":h,"point_mm":p.to_array()})).collect::<Vec<_>>(),"centerline":line}).to_string();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rigid_upright_box_follows_long_side() {
        let mut s = Spec::new(Task::Path);
        let a = json!({"attributes":[{"name":"XLEN","value":1000.},{"name":"YLEN","value":2000.},{"name":"ZLEN","value":2200.}]});
        let m = DMat4::from_translation(V::new(0., 0., 1100.));
        walkway(&mut s, m, &a).unwrap();
        assert_eq!(
            eng::path_points(&s.path).unwrap(),
            vec![[0., -1000., 0.], [0., 1000., 0.]]
        );
        assert!(walkway(&mut s, DMat4::from_rotation_x(1.), &a).is_err());
    }
    #[test]
    fn inclined_pipe_has_vertical_thickness_and_finite_foot() {
        let b = V::new(300., 0., 400.);
        let p = bottom(V::ZERO, b, b * 0.5, 100., 10.).unwrap();
        assert!((p[2] - 100.).abs() < 1e-8);
        assert!(bottom(V::ZERO, b, b * 0.01, 100., 10.).is_none());
        assert!(bottom(V::ZERO, V::Z * 100., V::Z * 50., 10., 0.).is_none());
    }
    #[test]
    fn valve_rejects_ambiguous_or_skew_p3() {
        let mut v = json!({"unit":"mm","world_transform":DMat4::from_translation(V::new(35.,0.,0.)).to_cols_array(),"catalogue":{"point_set":"1/7"},"unresolved":[],"points":[
            {"noun":"PTAX","number":1,"bore":50,"pt":[-20,0,0],"dir":[-1,0,0]},
            {"noun":"PTAX","number":2,"bore":50,"pt":[20,0,0],"dir":[1,0,0]},
            {"noun":"PTAX","number":3,"bore":null,"pt":[0,0,50],"dir":[0,0,1]}]});
        assert_eq!(valve(&v).unwrap(), ([35., 0., 50.], V::Z.to_array(), None));
        v["points"][2]["bore"] = json!(15.);
        assert_eq!(valve(&v).unwrap().2, Some(15.));
        v["points"][2]["bore"] = json!(-20.);
        assert!(valve(&v).is_err());
        v["points"][2].as_object_mut().unwrap().remove("bore");
        assert!(valve(&v).is_err());
        v["points"][2]["bore"] = Value::Null;
        v["points"][2]["pt"] = json!([0, 10, 50]);
        assert!(valve(&v).is_err());
    }
}
