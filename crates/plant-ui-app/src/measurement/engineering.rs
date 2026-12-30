mod corridor;
mod opening;
mod placement;
pub(super) mod rules;
mod scan;
mod section;
mod trajectory;
use super::*;
use crate::{model_update_api as api, spatial_api::query_string};
use glam::DVec3 as V;
use plant_ui::measurement::engineering::{self as eng, Pose, Reading, Report, Spec, Task};
use plant_ui::room_range::parse_id;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

fn position(v: &Value) -> Result<P, String> {
    let a = if v.is_array() {
        v.clone()
    } else {
        json!([v["x"], v["y"], v["z"]])
    };
    serde_json::from_value::<P>(a)
        .ok()
        .filter(|p| valid(*p))
        .ok_or_else(|| "缺少有效工程坐标".into())
}
fn num(v: &Value) -> Result<f64, String> {
    v.as_f64()
        .filter(|d| d.is_finite())
        .ok_or_else(|| "数值无效或缺失".into())
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("缺少 {key}"))
}
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a [Value], String> {
    v[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("未返回 {key}"))
}
fn name(v: &Value, key: &str) -> Result<String, String> {
    Ok(parse_id(field(v, key)?)
        .ok_or("构件编号无效")?
        .to_slash_string())
}
struct Api<'a> {
    base: &'a str,
    id: &'a Identity,
    cancel: &'a AtomicBool,
}
impl Api<'_> {
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("已取消".into())
        } else {
            Ok(())
        }
    }
    async fn get(&self, path: &str, args: &[(&'static str, String)]) -> Result<Value, String> {
        self.check()?;
        let mut q = self.id.query();
        q.extend(args.iter().map(|(k, s)| (*k, api::urlencode(s))));
        let v = api::get_with_timeout(
            self.base,
            &format!("/api/v1/{path}{}", query_string(&q)),
            Duration::from_secs(65),
        )
        .await
        .map_err(|e| format!("查询失败 {path}：{e:#}"))?;
        self.check()?;
        Ok(v)
    }
    async fn post(&self, path: &str, mut body: Value) -> Result<Value, String> {
        self.check()?;
        for (key, s) in [
            ("project", &self.id.project),
            ("mdb", &self.id.mdb),
            ("namespace", &self.id.namespace),
        ] {
            if !s.is_empty() {
                body[key] = json!(s)
            }
        }
        let v = api::post(
            self.base,
            &format!("/api/v1/{path}"),
            body.to_string(),
            Duration::from_secs(95),
        )
        .await
        .map_err(|e| format!("计算失败 {path}：{e:#}"))?;
        self.check()?;
        Ok(v)
    }
}
fn envelope(
    raw: &Value,
    poses: Vec<Pose>,
    reach: f64,
    omit: &[String],
    bound: f64,
) -> Result<Report, String> {
    let mut out = Report {
        poses,
        ..Default::default()
    };
    let complete = raw["complete"].as_bool().ok_or("缺少覆盖声明")?;
    let count = raw["checked"].as_u64().ok_or("缺少覆盖计数")?;
    let skipped = raw["skipped"].as_u64().ok_or("缺少跳过数")?;
    let cut = raw["truncated"].as_bool().ok_or("缺少截断声明")?;
    let hits = list(raw, "hits")?;
    if raw["unit"] != "mm"
        || raw["method"] != "mesh-poses"
        || hits.len() as u64 > count
        || complete
            && (cut || skipped != 0 || raw["reasons"].as_array().is_some_and(|a| !a.is_empty()))
    {
        return Err("包络响应与请求不一致".into());
    }
    if raw.get("reasons").is_some_and(|v| !v.is_array()) {
        return Err("覆盖说明无效".into());
    }
    let covered = complete && raw["coverage"] == "tree-tubes-projection";
    if !covered {
        out.notes.push(format!(
            "覆盖不完整 · 已检查 {count}，跳过 {skipped}，截断 {cut}"
        ))
    }
    if let Some(reasons) = raw["reasons"].as_array() {
        for r in reasons {
            out.notes.push(r.as_str().ok_or("无效覆盖说明")?.into())
        }
    }
    if bound > 0. {
        out.notes.push(format!(
            "旋转采样间最大偏差 {bound:.2} mm，不能以采样代替连续复核"
        ))
    }
    let mut seen = HashSet::new();
    let mut pose_index = HashMap::new();
    for h in hits {
        let id = name(h, "refno")?;
        let pose =
            usize::try_from(h["pose"].as_u64().ok_or("缺少姿态")?).map_err(|_| "姿态编号超限")?;
        let hit = h["intersects"].as_bool().ok_or("缺少相交状态")?;
        let d = num(&h["distance_mm"])?;
        if !seen.insert(id.clone())
            || omit.contains(&id)
            || pose >= out.poses.len()
            || !(0.0..=reach + 0.01).contains(&d)
            || hit && d != 0.
            || complete && h["model_sesno"].as_u64().is_none()
        {
            return Err("姿态、对象、版本或距离不符".into());
        }
        let pair = if hit {
            None
        } else {
            let a = position(&h["source_point_mm"])?;
            let b = position(&h["target_point_mm"])?;
            if (distance(a, b) - d).abs() > 0.5 {
                return Err("净距与测点不符".into());
            }
            Some([a, b])
        };
        let label = format!("{} {id}", field(h, "noun")?);
        pose_index.insert(label.clone(), pose);
        out.lines.push(Reading {
            name: label,
            value: Some(d),
            points: pair,
            note: format!(
                "姿态 {} · {}",
                pose + 1,
                if hit { "可能侵入" } else { "网格试算" }
            ),
            risk: hit || d <= bound + 0.5 || !covered,
        });
    }
    out.lines.sort_by(|a, b| {
        a.value
            .partial_cmp(&b.value)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.focus = out
        .lines
        .iter()
        .map(|line| pose_index[&line.name])
        .collect();
    if hits.is_empty() {
        out.notes.push("未检出障碍，不等于符合规范".into())
    }
    Ok(out)
}

fn has_selected_ancestor(
    leaf: &str,
    chain: &Value,
    own: &[String],
    opposite: &[String],
) -> Result<bool, String> {
    if chain["source"] != "direct" {
        return Err("移位子件归属缺少设计树依据".into());
    }
    let ancestors = list(chain, "refnos")?
        .iter()
        .map(|id| {
            id.as_str()
                .and_then(parse_id)
                .map(|n| n.to_slash_string())
                .ok_or_else(|| "子件路径编号无效".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    if ancestors.first().map(String::as_str) != Some(leaf)
        || ancestors.iter().collect::<HashSet<_>>().len() != ancestors.len()
    {
        return Err("返回的设计树路径与移位零件不一致".into());
    }
    Ok(ancestors.iter().any(|id| own.contains(id))
        && !ancestors.iter().any(|id| opposite.contains(id)))
}

async fn motion_report(api: &Api<'_>, raw: &Value, spec: &Spec) -> Result<Report, String> {
    let mut moving = eng::ids(&spec.source)?;
    let mut fixed = eng::ids(&spec.target)?;
    let source_count = moving.len();
    let target_count = fixed.len();
    let mut paths = serde_json::Map::new();
    for pair in [
        &raw["before"],
        &raw["after"],
        &raw["path"]["minimum"],
        &raw["path"]["first_hit"],
    ] {
        if pair.is_null() {
            continue;
        }
        for key in ["source", "target"] {
            let leaf = name(pair, key)?;
            let (own, opposite, roots) = if key == "source" {
                (&mut moving, &fixed, source_count)
            } else {
                (&mut fixed, &moving, target_count)
            };
            if opposite.contains(&leaf) {
                return Err("移动组与固定组包含相同的计算零件".into());
            }
            if own.contains(&leaf) {
                continue;
            }
            let path = api
                .get(
                    "tree/ancestors",
                    &[
                        ("refno", leaf.replace('/', "_")),
                        ("source", "direct".into()),
                    ],
                )
                .await?;
            if !has_selected_ancestor(&leaf, &path, &own[..roots], opposite)? {
                return Err(format!("{leaf} 不属于本次移位选择的构件组"));
            }
            paths.insert(leaf.clone(), path["refnos"].clone());
            own.push(leaf);
        }
    }
    let mut report = motion(raw, spec, &moving, &fixed)?;
    if !paths.is_empty() {
        report
            .notes
            .push(format!("已按设计树核实 {} 个计算子件的归属。", paths.len()));
    }
    report.json = json!({"input":spec,"response":raw,"leaf_paths":paths}).to_string();
    Ok(report)
}

fn motion(
    raw: &Value,
    spec: &Spec,
    sources: &[String],
    targets: &[String],
) -> Result<Report, String> {
    if raw["trial"] != true
        || raw["unit"] != "mm"
        || distance(position(&raw["delta_mm"])?, spec.delta) > 0.15
    {
        return Err("响应不是本次毫米移位试算".into());
    }
    let path = &raw["path"];
    let nodes = list(path, "waypoints_mm")?;
    let expected = std::iter::once([0.; 3])
        .chain(eng::path_points(&spec.path)?)
        .chain([spec.delta])
        .collect::<Vec<_>>();
    if nodes.len() != expected.len()
        || nodes
            .iter()
            .zip(&expected)
            .any(|(v, p)| !position(v).is_ok_and(|a| distance(a, *p) <= 0.15))
    {
        return Err("试算途经点不匹配".into());
    }
    if spec.rotation {
        let expected = spec.motion()?;
        let got = &path["rotation"];
        if path["method"] != "mesh-rigid-bounds"
            || distance(
                position(&got["axis"])?,
                position(&expected["rotation"]["axis"])?,
            ) > 1e-7
            || distance(position(&got["pivot_mm"])?, spec.origin) > 1e-4
            || got["angles_deg"] != expected["rotation"]["angles_deg"]
        {
            return Err("试算旋转路径不匹配".into());
        }
    } else if !path["rotation"].is_null() {
        return Err("平移请求收到旋转路径".into());
    }
    let mut out = Report::default();
    trajectory::verify(raw, spec, &expected)?;
    let mut versions: HashMap<String, u64> = HashMap::new();
    let lower = num(&path["lower_mm"])?;
    let sampled = num(&path["minimum"]["remaining_mm"])?;
    if lower > sampled + 0.1 || path["samples"].as_u64().unwrap_or(0) == 0 {
        return Err("路径余量下界或采样数无效".into());
    }
    for (label, p) in [
        ("原位", &raw["before"]),
        ("终点", &raw["after"]),
        ("已测最小", &path["minimum"]),
        ("最早检出", &path["first_hit"]),
    ] {
        if label == "最早检出" && p.is_null() {
            continue;
        }
        let d = num(&p["distance_mm"])?;
        let left = num(&p["remaining_mm"])?;
        let hit = p["intersects"].as_bool().ok_or("缺少相交标记")?;
        let (a, b) = (name(p, "source")?, name(p, "target")?);
        if a == b
            || !sources.contains(&a)
            || !targets.contains(&b)
            || list(p, "sessions")?.len() != 2
            || !hit && list(p, "points_mm")?.len() != 2
            || d < 0.
            || (left + spec.layers.iter().sum::<f64>() - d).abs() > 0.1
            || hit && (d != 0. || !p["points_mm"].is_null())
        {
            return Err("移位实体或余量依据冲突".into());
        }
        for (i, id) in [&a, &b].iter().enumerate() {
            let v = p["sessions"][i].as_u64().ok_or("缺少移位模型会话")?;
            if versions.insert((*id).clone(), v).is_some_and(|x| x != v) {
                return Err("不同姿态使用了不同版本的模型".into());
            }
        }
        let points = if hit {
            None
        } else {
            let x = position(&p["points_mm"][0])?;
            let y = position(&p["points_mm"][1])?;
            if (distance(x, y) - d).abs() > 0.5 {
                return Err("移位测点与距离不一致".into());
            }
            Some([x, y])
        };
        let travel = p["travel_mm"]
            .as_f64()
            .map(|v| format!(" · 里程 {v:.2}"))
            .unwrap_or_default();
        out.lines.push(Reading {
            name: format!("{label} {a} ↔ {b}"),
            value: Some(left),
            points,
            note: format!("实体 {d:.2} mm{travel}{}", if hit { " · 相交" } else { "" }),
            risk: hit || left <= 0.,
        });
    }
    out.notes.push(format!(
        "全程余量下界 {:.2} mm · 已采最小 {:.2} mm · {} 姿态",
        (lower * 100.).floor() / 100.,
        sampled,
        path["samples"]
    ));
    out.notes.push(format!(
        "{} {:.2} mm · {} · 未决区间 {}",
        if spec.rotation {
            "点行程上界"
        } else {
            "平移里程"
        },
        num(&path["length_mm"])?,
        match path["status"].as_str() {
            Some("contact") => "发现接触",
            Some("separated") => "已核实分离",
            _ => "无法排除接触",
        },
        path["unresolved"]
    ));
    if let Some(d) = path["first_possible_mm"].as_f64() {
        out.notes.push(format!("从 {d:.2} mm 起无法排除接触"))
    }
    if path["unresolved"].as_u64().unwrap_or(1) > 0 || path["budget_exhausted"] != false {
        out.notes.push("区间未完全核实，不能确认安全".into())
    }
    Ok(out)
}
pub(super) fn opening(spec: &Spec) -> Result<Report, String> {
    opening::check(spec)
}
async fn support(api: &Api<'_>, spec: &Spec) -> Result<Report, String> {
    let a = eng::ids(&spec.source)?;
    let b = eng::ids(&spec.target)?;
    if a.len() != 1 || b.len() != 1 || a[0] == b[0] {
        return Err("请选择一根管道和一个不同的支架或零件".into());
    }
    let v = api
        .get(
            "spatial/surface-clearance",
            &[
                ("source_refno", a[0].clone()),
                ("target_refno", b[0].clone()),
                ("target_kind", "any".into()),
            ],
        )
        .await?;
    if !(0.0..=1000.).contains(&spec.extra) || !spec.limit.is_finite() || spec.limit < 0. {
        return Err("请检查支架保温厚度和跨度上限".into());
    }
    let q = Query {
        tool: Tool::Pipes,
        ..Default::default()
    };
    let row = service::surface_result(
        &q,
        &v,
        parse_id(&a[0]).unwrap(),
        parse_id(&b[0]).unwrap(),
        false,
    )?
    .ok_or("支架网格不可用")?;
    let mut out = Report::default();
    let hit = row.method == Method::Intersection;
    out.lines.push(Reading {
        name: format!("{} ↔ {}", a[0], b[0]),
        value: Some(row.value),
        points: if hit {
            None
        } else {
            Some([row.points[0], row.points[1]])
        },
        note: if hit {
            "已确认相交，定位点非接触点".into()
        } else if row.value <= 0.5 {
            "接触带内，承重关系待复核".into()
        } else {
            "整件最近点，非支承面判定".into()
        },
        risk: true,
    });
    if spec.extra > 0. && !hit {
        out.lines.push(Reading {
            name: "手填保温外扩".into(),
            value: Some(row.value - spec.extra),
            points: None,
            note: "余量试算，非支承结论".into(),
            risk: true,
        });
    }
    if !spec.path.trim().is_empty() {
        let mut points = eng::path_points(&spec.path)?;
        if points.len() < 2 || V::from(spec.axis).try_normalize().is_none() {
            return Err("请提供至少两个吊点和有效轴向".into());
        }
        points.sort_by(|a, b| {
            let n = V::from(spec.axis);
            V::from(*a).dot(n).total_cmp(&V::from(*b).dot(n))
        });
        for pair in points.windows(2) {
            let d = distance(pair[0], pair[1]);
            if (V::from(pair[1]) - V::from(pair[0]))
                .cross(V::from(spec.axis).normalize())
                .length()
                > 0.05
            {
                return Err("吊点不在同一直轴上，不能计算同段跨度".into());
            }
            if d < 1e-6 {
                return Err("支吊点不能重合".into());
            }
            let note = if spec.limit > 0. {
                format!("手填限值剩余 {:.2} mm", spec.limit - d)
            } else {
                "手填吊点，直段归属未核实".into()
            };
            out.lines.push(Reading {
                name: "吊点中心距试算".into(),
                value: Some(d),
                points: Some([pair[0], pair[1]]),
                note,
                risk: true,
            })
        }
    }
    out.json = v.to_string();
    Ok(out)
}
pub(super) async fn run(
    base: &str,
    id: &Identity,
    s: &Spec,
    cancel: &AtomicBool,
) -> Result<Report, String> {
    let api = Api { base, id, cancel };
    match s.task {
        Task::Opening if s.read_design => opening::extensions(&api, s).await,
        Task::Opening => opening(s),
        Task::Support if s.read_design => placement::stations(&api, s).await,
        Task::Support => support(&api, s).await,
        Task::Valve | Task::Equipment | Task::Path if s.read_design => {
            placement::anchor(&api, s).await
        }
        Task::Rules | Task::Workbench => rules::run(&api, s).await,
        task => {
            let caps = api
                .get("spatial/clearance-capabilities", &[])
                .await
                .map_err(|e| format!("服务能力未核实，未作精算。{e}"))?;
            if task == Task::Motion {
                let body = s.motion()?;
                if body["path_via_mm"]
                    .as_array()
                    .is_some_and(|via| via.len() as u64 > caps["max_via"].as_u64().unwrap_or(0))
                    || caps["preview"] != true
                    || caps["translation_path"] != true
                    || s.rotation && caps["rigid_path"] != true
                {
                    return Err("服务不支持所选全程复核".into());
                }
                let reply = api.post("spatial/clearance-preview", body).await?;
                return motion_report(&api, &reply, s).await;
            }
            let (poses, bound) = s.poses()?;
            let src = eng::ids(&s.source)?;
            let mut omit = eng::ids(&s.exclude)?;
            if src.len() > 1
                || poses.len() as u64 > caps["max_poses"].as_u64().unwrap_or(0)
                || omit.len() as u64 > caps["max_exclusions"].as_u64().unwrap_or(0)
            {
                return Err("来源只能选一项，姿态或排除数超过服务上限".into());
            }
            let reach = if bound > 0. {
                (s.reach + bound + 0.5).ceil()
            } else {
                s.reach
            };
            if reach > 10000. {
                return Err("加上旋转采样误差后搜索范围超过 10000 mm，请缩小搜索余量".into());
            }
            let reply=api.post("spatial/envelope-clearance",json!({"source_refno":src.first(),"exclude_refnos":omit,"poses":poses,"search_mm":reach})).await?;
            omit.extend(src);
            let mut out = envelope(&reply, poses, reach, &omit, bound)?;
            if bound > 0. {
                for (line, i) in out.lines.iter_mut().zip(&out.focus) {
                    let angle = s.start + s.sweep * (*i as f64) / (out.poses.len() - 1) as f64;
                    line.note.push_str(&format!(" · {angle:.3}°"));
                }
            }
            if task == Task::Path
                && let Err(e) = corridor::check(&api, &mut out, &reply, &omit, s).await
            {
                out.notes.push(format!("截面未核实：{e}"));
            }
            if !s.scope.is_empty() {
                out.notes.push(format!("用途 · {}", s.scope))
            }
            out.json = json!({"input":s,"poses":out.poses,"search_mm":reach,"sampling_bound_mm":bound,"response":reply}).to_string();
            Ok(out)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_wrong_witness() {
        let poses = Spec::default().poses().unwrap().0;
        let mut raw = json!({"complete":true,"coverage":"tree-tubes-projection","method":"mesh-poses","unit":"mm","checked":1,"skipped":0,"truncated":false,"hits":[{"refno":"7_2","noun":"PANE","model_sesno":3,"pose":0,"distance_mm":5,"intersects":false,"source_point_mm":[0,0,0],"target_point_mm":[3,4,0]}]});
        assert_eq!(
            envelope(&raw, poses.clone(), 50., &[], 0.).unwrap().lines[0].value,
            Some(5.)
        );
        raw["hits"][0]["distance_mm"] = json!(10);
        assert!(envelope(&raw, poses, 50., &[], 0.).is_err());
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[tokio::test]
#[ignore = "requires read-only AMS service with clearance capabilities"]
async fn engineering_live_ams() {
    let base = std::env::var("PLANT_SPATIAL_TEST_BASE").unwrap();
    let health = api::service_health(&base).await.unwrap();
    assert_eq!(health.project, "AvevaMarineSample");
    let id = Identity {
        project: health.project,
        mdb: health.mdb.unwrap(),
        namespace: health.namespace.unwrap(),
    };
    let stop = AtomicBool::new(false);
    let mut s = Spec::new(Task::Valve);
    s.origin = [7608.62, -1427.95, 2350.];
    s.size = [80., 150., 150.];
    s.reach = 250.;
    s.source = "24381/145121".into();
    let report = run(&base, &id, &s, &stop).await.unwrap();
    assert!(!report.lines.is_empty());
    println!("AMS valve {} hits {:?}", report.lines.len(), report.notes);
    let d = design::resolve(&base, &id, parse_id(&s.source).unwrap(), false, true)
        .await
        .unwrap();
    let r = d.features.iter().find_map(|f| {
        if let Geometry::Arc { center, rim, .. } = f.geom {
            Some(distance(center, rim))
        } else {
            None
        }
    });
    println!("ELBO 145121 radius {r:?} {}", d.note);
    assert!(r.is_some_and(|v| (v - 356.).abs() < 0.01));
    let r = run(&base, &id, &Spec::new(Task::Rules), &stop)
        .await
        .unwrap();
    assert!(!r.lines.is_empty());
    println!("AMS rules {} {:?}", r.lines.len(), r.notes);
    let mut motion_spec = Spec::new(Task::Motion);
    motion_spec.source = "24381/145018".into();
    motion_spec.target = "24381/67345".into();
    let report = run(&base, &id, &motion_spec, &stop).await.unwrap();
    assert!(report.lines.len() >= 3);
    println!("AMS motion {:?}", report.notes);
}
