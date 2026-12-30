use super::*;
use crate::{
    model_update_api as api,
    spatial_api::{Identity, query_string},
};
use glam::DVec3 as V;
use plant_ui::measurement::{
    pipes::{self, Run},
    *,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

mod support;

struct Client<'a> {
    base: &'a str,
    identity: &'a Identity,
    cancel: &'a AtomicBool,
    databases: Option<HashMap<u32, u32>>,
}
fn dbnum(v: &Value) -> Option<u32> {
    u32::try_from(v["dbnum"].as_u64()?)
        .ok()
        .filter(|&db| db != 0)
}
type Sessions = HashMap<u32, (i64, String)>;

fn sessions(v: &Value) -> Result<Sessions, String> {
    let (db, no) = dbnum(v)
        .zip(v["sesno"].as_i64())
        .ok_or("未返回设计库版本")?;
    let mut versions = Sessions::new();
    for d in list(v, "databases")? {
        let id = dbnum(d).ok_or("库号无效")?;
        let n = d["sesno"]
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or("库版本无效")?;
        let kind = d["db_type"]
            .as_str()
            .filter(|k| !k.trim().is_empty())
            .ok_or("缺少数据库类型")?;
        if versions.insert(id, (n, kind.into())).is_some() {
            return Err("数据库版本重复".into());
        }
    }
    if !versions
        .get(&db)
        .is_some_and(|(n, kind)| *n == no && kind == "DESI")
    {
        return Err("设计库会话不匹配".into());
    }
    Ok(versions)
}
fn insulation_mm(segment: &Value, versions: &Sessions) -> Option<f64> {
    if segment["implicit"] != true
        || segment["noun"] != "TUBI"
        || segment["diameter_evidence"]["source"] != "catalogue"
        || segment["diameter_evidence"]["catalogue_od_mm"].as_f64()?
            != segment["outside_diameter_mm"].as_f64()?
    {
        return None;
    }
    let data = &segment["insulation"];
    if data["source"].as_str()?.trim().is_empty() {
        return None;
    }
    let mm = data["thickness_mm"].as_f64()?;
    match data["kind"].as_str()? {
        "bare" if mm == 0. => Some(0.),
        "catalogue" if !versions.values().any(|(_, kind)| kind == "CATA") => None,
        "attribute" | "catalogue" if mm > 0. && mm <= 1000. => Some(mm),
        _ => None,
    }
}
fn database_map(report: &Value) -> HashMap<u32, u32> {
    let mut map = HashMap::new();
    for item in report["dbnums"].as_array().into_iter().flatten() {
        let Some(db) = dbnum(item) else { continue };
        for key in item["ref0s"].as_array().into_iter().flatten() {
            let Some(prefix) = key
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .or_else(|| key.as_str()?.parse().ok())
            else {
                continue;
            };
            map.entry(prefix)
                .and_modify(|old| {
                    if *old != db {
                        *old = 0;
                    }
                })
                .or_insert(db);
        }
    }
    map.retain(|_, db| *db != 0);
    map
}
fn check_id(v: &Value, id: RefU64) -> Result<(), String> {
    if v.as_str().and_then(parse_id) != Some(id) {
        return Err("返回的构件与请求不匹配".into());
    }
    Ok(())
}
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a [Value], String> {
    v[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("模型服务响应缺少 {key}"))
}
fn point(v: &Value) -> Result<P, String> {
    let raw = if v.is_array() {
        v.clone()
    } else {
        serde_json::json!([v["x"], v["y"], v["z"]])
    };
    serde_json::from_value::<P>(raw)
        .ok()
        .filter(|p| valid(*p))
        .ok_or_else(|| "缺少有效工程坐标".into())
}
fn number(v: &Value) -> Result<f64, String> {
    v.as_f64()
        .filter(|n| n.is_finite() && *n >= 0.)
        .ok_or_else(|| "缺少有效毫米读数".into())
}
fn warnings(v: &Value, out: &mut Output) {
    if let Some(items) = v["warnings"].as_array() {
        for msg in items {
            let text = msg
                .as_str()
                .or_else(|| msg["message"].as_str())
                .unwrap_or("模型服务报告数据不完整");
            if !out.warnings.iter().any(|x| x == text) {
                out.warnings.push(text.into())
            }
        }
    }
    if v["partial"] == true || v["truncated_candidates"] == true {
        out.warnings.push("候选覆盖不全，结果仅供核查".into())
    }
}
fn pair_record(
    q: &Query,
    method: Method,
    ids: [RefU64; 2],
    ends: [P; 2],
    value: f64,
    label: &str,
) -> Result<Record, String> {
    let anchors = ids
        .into_iter()
        .zip(ends)
        .map(|(id, p)| Anchor::named(id, p, label.into()))
        .collect();
    Record::new(q.tool, method, anchors, ends.to_vec(), value)
}
fn pair_key(a: RefU64, b: RefU64) -> String {
    let mut ids = [a.to_slash_string(), b.to_slash_string()];
    ids.sort();
    ids.join(" ↔ ")
}
pub(super) fn surface_result(
    q: &Query,
    v: &Value,
    a: RefU64,
    b: RefU64,
    vertical: bool,
) -> Result<Option<Record>, String> {
    if v["success"] != true
        || v["unit"] != "mm"
        || v["method"] != "surface_to_surface"
        || v["accuracy_class"] != "exact-surface"
    {
        return Err("模型服务未返回外表面精算结果".into());
    }
    check_id(&v["source"]["refno"], a)?;
    check_id(&v["target"]["refno"], b)?;
    if q.tool == Tool::Wall && v["target_kind"] != "wall" {
        return Err("目标未确认为墙体".into());
    }
    let r = v.get("result").ok_or("净距响应缺少结果")?;
    if r.is_null() {
        return Ok(None);
    }
    let d = number(&r["distance_mm"])?;
    let hit = r["intersects"].as_bool().ok_or("缺少相交状态")?;
    let p = point(&r["source_point"])?;
    let t = point(&r["target_point"])?;
    let witness = r["witness"].as_str().ok_or("缺少计算依据")?;
    if hit && d > 0.0001 || vertical != (r["vertical"] == true) {
        return Err("相交状态或垂直口径不匹配".into());
    }
    let method = match (vertical, witness) {
        (true, "vertical-aabb" | "vertical-ray-miss") => Method::VerticalEstimate,
        (true, "vertical-ray") => Method::Vertical,
        (false, "aabb-overlap-center") if hit => Method::Intersection,
        (false, "closest-points") if hit => Method::Intersection,
        (false, "closest-points") => Method::Surface,
        _ => return Err(format!("无法确认精算依据 {witness}")),
    };
    if !hit && !method.approximate() && (distance(p, t) - d).abs() > 0.1_f64.max(d * 1e-5) {
        return Err("净距和最近点坐标不一致".into());
    }
    let mut row = pair_record(
        q,
        method,
        [a, b],
        [p, t],
        d,
        if vertical { "垂直距" } else { "外表面" },
    )?;
    for (i, k) in ["source_leaf_refno", "target_leaf_refno"]
        .iter()
        .enumerate()
    {
        if let Some(id) = r[*k].as_str().and_then(parse_id)
            && Some(id) != row.inputs[i].id()
        {
            row.inputs[i].refs.push(id.to_slash_string())
        }
    }
    row.group = pair_key(a, b);
    row.detail = match witness {
        "aabb-overlap-center" => "相交，零净距。标记位置仅用于定位",
        "vertical-ray" => "沿竖直方向命中实际网格",
        "vertical-ray-miss" | "vertical-aabb" => "射线未命中，按目标包围盒标高估算",
        _ => "两侧三角网格最近点",
    }
    .into();
    if let Some(face) = r["target_face"]["kind"].as_str() {
        row.detail.push_str(&format!(" · 墙面 {face}"))
    }
    if let Some(perp) = r["perpendicular"]["distance_mm"].as_f64() {
        row.detail.push_str(&format!(" · 法向垂距 {perp:.2} mm"))
    }
    if let Some(bound) = v["error_bound_mm"].as_f64() {
        row.detail.push_str(&format!(" · 弦高容差 {bound:.2} mm"))
    }
    Ok(Some(row))
}

#[derive(Default)]
struct Line {
    runs: Vec<Run>,
    tubes: Vec<Run>,
    sessions: Option<Sessions>,
    raw: Vec<(P, P, String, Option<f64>)>,
    ends: Option<[P; 2]>,
}
fn decode_line(
    v: &Value,
    id: RefU64,
    targets: &[Anchor],
    out: &mut Output,
) -> Result<Line, String> {
    check_id(&v["refno"], id)?;
    if v.get("unit").is_some() && v["unit"] != "mm" {
        return Err("中心线单位错误".into());
    }
    let mut segments = list(v, "segments")?.iter().collect::<Vec<_>>();
    if v["segment_count"].as_u64() != Some(segments.len() as u64) {
        return Err("中心线段数不匹配".into());
    }
    segments.sort_by_key(|s| s["order"].as_u64());
    let version = dbnum(&v["source_version"])
        .zip(v["source_version"]["sesno"].as_i64())
        .filter(|(_, n)| *n >= 0);
    let sessions = sessions(&v["source_version"])
        .ok()
        .filter(|_| dbnum(v) == version.map(|v| v.0));
    let mut line = Line {
        sessions,
        ..Default::default()
    };
    let selected: Vec<_> = targets
        .iter()
        .filter(|a| a.id() == Some(id))
        .filter_map(|a| a.segment.clone())
        .collect();
    let mut ordinals = HashMap::<String, u32>::new();
    let mut chain = Vec::new();
    for seg in segments {
        let p = point(&seg["start"])?;
        let t = point(&seg["end"])?;
        if distance(p, t) < 0.001 {
            continue;
        }
        let noun = seg["noun"].as_str().unwrap_or_default();
        let od = seg["outside_diameter_mm"].as_f64().filter(|n| *n > 0.);
        let estimated = seg["diameter_evidence"]["source"] != "catalogue";
        let insulation = line
            .sessions
            .as_ref()
            .and_then(|versions| insulation_mm(seg, versions));
        line.raw.push((p, t, noun.to_string(), od));
        if matches!(noun, "BEND" | "ELBO") {
            pipes::straight_runs(&chain, &selected, &mut line.runs);
            chain.clear();
            continue;
        }
        let key = seg["refno"]
            .as_str()
            .ok_or("直段缺少身份")?
            .replace('/', "_");
        let segment = key.split_once('~').map(|(from, to)| {
            let ordinal = ordinals.entry(key.clone()).or_default();
            let tube = plant_ui::TubeSegment {
                from: if from.eq_ignore_ascii_case("head") {
                    id.to_slash_string().replace('/', "_")
                } else {
                    from.into()
                },
                to: if to.eq_ignore_ascii_case("tail") {
                    id.to_slash_string().replace('/', "_")
                } else {
                    to.into()
                },
                ordinal: *ordinal,
            };
            *ordinal += 1;
            tube
        });
        let run = Run {
            id,
            a: p.into(),
            b: t.into(),
            key,
            segment,
            od,
            estimated,
            insulation,
            version,
        };
        if seg["implicit"] == true && noun == "TUBI" && run.segment.is_some() {
            line.tubes.push(run.clone());
        }
        chain.push(run);
    }
    pipes::straight_runs(&chain, &selected, &mut line.runs);
    if let (Some(first), Some(last)) = (line.raw.first(), line.raw.last()) {
        line.ends = Some([first.0, last.1])
    }
    if !selected.is_empty() && line.runs.is_empty() {
        out.warnings
            .push(format!("{} 所选直段已失效，需重选", id.to_slash_string()))
    }
    warnings(v, out);
    Ok(line)
}
fn connected(a: &Line, b: &Line) -> (bool, bool) {
    let (Some(left), Some(right)) = (a.ends, b.ends) else {
        return (false, false);
    };
    let end_match = left
        .iter()
        .any(|&p| right.iter().any(|&q| distance(p, q) <= 1.));
    let reaches = |ends: [P; 2], other: &Line| {
        ends.into_iter().any(|p| {
            other.raw.iter().any(|(a, b, noun, od)| {
                let od = od.unwrap_or(0.);
                let d = V::from(*b) - V::from(*a);
                let u = (V::from(p) - V::from(*a)).dot(d) / d.length_squared();
                let r = if matches!(noun.as_str(), "TEE" | "OLET" | "CROS") {
                    d.length().max(2. * od)
                } else {
                    2. * od
                };
                distance(p, (V::from(*a) + d * u.clamp(0., 1.)).into()) <= r + 25.
            })
        })
    };
    (end_match, reaches(left, b) || reaches(right, a))
}
impl Client<'_> {
    fn active(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("已停止计算".into())
        } else {
            Ok(())
        }
    }
    async fn get(&self, path: &str, args: Vec<(&str, String)>) -> Result<Value, String> {
        self.active()?;
        let pairs = self.identity.query();
        let escaped = args
            .iter()
            .map(|(k, v)| (*k, api::urlencode(v)))
            .collect::<Vec<_>>();
        let mut query = query_string(&pairs);
        if !escaped.is_empty() {
            if query.is_empty() {
                query = query_string(&escaped)
            } else {
                query.push('&');
                query.push_str(query_string(&escaped).trim_start_matches('?'))
            }
        }
        let url = format!("/api/v1/spatial/{path}{query}");
        let v = api::get_with_timeout(self.base, &url, Duration::from_secs(90))
            .await
            .map_err(|e| {
                let failure=api::failure_of(&e);
                if let Some(detail)=failure.detail.as_deref().and_then(|s|serde_json::from_str::<Value>(s).ok())
                    && detail["reason"]=="no_model_mesh"{
                    let id=detail["refno"].as_str().and_then(parse_id).map(|r|r.to_slash_string()).unwrap_or_else(||"所选构件".into());
                    return format!("{id} 缺少模型网格，请检查所属库的初始化状态或换用有网格的构件。未计算净距。")
                }
                if failure.code == api::ROUTE_MISSING
                    && let Some((_, name)) = SUPPORT.iter().find(|(route, _)| *route == path)
                {
                    return format!(
                        "当前模型服务未提供「{name}」接口，请连接支持支吊架复核的服务后重算"
                    );
                }
                format!("无法读取 {path}，请核对模型服务和空间索引。{e:#}")
            })?;
        self.active()?;
        Ok(v)
    }
    async fn line(&self, id: RefU64, q: &Query, out: &mut Output) -> Result<Line, String> {
        let mut args = vec![("refno", id.to_slash_string())];
        if q.insulation == 1 {
            args.push(("include_insulation", "true".into()))
        }
        let v = self.get("centerline", args).await?;
        if q.insulation == 1 {
            let message = if !list(&v, "segments")?
                .iter()
                .any(|s| s["insulation"].is_object())
            {
                Some("模型服务未返回逐段保温数据，未按零厚度计算。可改用输入厚度试算")
            } else if sessions(&v["source_version"]).is_err()
                || dbnum(&v) != dbnum(&v["source_version"])
            {
                Some("保温来源的数据库版本未核实")
            } else {
                None
            };
            if let Some(msg) = message
                && !out.warnings.iter().any(|w| w == msg)
            {
                out.warnings.push(msg.into())
            }
        }
        // 管身拾取也带有直段身份。仅指定直段或场景排管按该身份裁剪。
        let targets = if q.mode == Mode::Row && (q.segment_only || q.use_scene) {
            q.targets.as_slice()
        } else {
            &[]
        };
        decode_line(&v, id, targets, out)
    }
    async fn surface(
        &mut self,
        q: &Query,
        source: RefU64,
        target: RefU64,
        vertical: bool,
        limited: bool,
        out: &mut Output,
    ) -> Result<Option<Record>, String> {
        if source == target {
            return Err("请选择两个不同的构件".into());
        }
        let mut args = vec![
            ("source_refno", source.to_slash_string()),
            ("target_refno", target.to_slash_string()),
            (
                "target_kind",
                if q.tool == Tool::Wall { "wall" } else { "any" }.into(),
            ),
        ];
        if q.tool == Tool::Wall {
            args.push(("perpendicular", "true".into()))
        }
        if vertical {
            args.push(("vertical", "true".into()))
        }
        if limited {
            args.push(("max_distance_mm", q.range.to_string()))
        }
        let v = self.get("surface-clearance", args).await?;
        warnings(&v, out);
        let Some(mut row) = surface_result(q, &v, source, target, vertical)? else {
            return Ok(None);
        };
        // 外表面接口只给两侧会话号，Ref0 与库号并不相同。每批最多读取一次映射。
        for (id, side, key) in [
            (source, "source", "source_sesno"),
            (target, "target", "target_sesno"),
        ] {
            let Some(no) = v["model"][key].as_i64() else {
                continue;
            };
            let db = if let Some(n) = dbnum(&v[side]) {
                Some(n)
            } else {
                if self.databases.is_none() {
                    self.active()?;
                    let report = api::get_with_timeout::<Value>(
                        self.base,
                        "/api/v1/dbnums",
                        Duration::from_secs(5),
                    )
                    .await;
                    self.active()?;
                    self.databases = Some(report.as_ref().map(database_map).unwrap_or_default());
                }
                self.databases
                    .as_ref()
                    .and_then(|map| map.get(&id.get_0()))
                    .copied()
            };
            if let Some(db) = db {
                if !row.versions.contains(&(db, no)) {
                    row.versions.push((db, no))
                }
            } else {
                let message = "部分模型缺少库号映射，无法核对其版本";
                if !out.warnings.iter().any(|s| s == message) {
                    out.warnings.push(message.into())
                }
            }
        }
        Ok(Some(row))
    }
    async fn verify_surface(&self, target: RefU64, point_mm: P) -> Result<(), String> {
        let [x, y, z] = point_mm;
        let v = self
            .get(
                "point-to-surface",
                vec![
                    ("target_refno", target.to_slash_string()),
                    ("x", x.to_string()),
                    ("y", y.to_string()),
                    ("z", z.to_string()),
                ],
            )
            .await?;
        check_id(&v["target"]["refno"], target)?;
        if v["success"] != true
            || v["unit"] != "mm"
            || v["method"] != "point_to_surface"
            || v["accuracy_class"] != "exact-surface"
            || distance(point(&v["query_point"])?, point_mm) > 0.01
            || distance(point(&v["result"]["target_point"])?, point_mm) > 0.5
        {
            return Err("结构表面测点未核实，保留原净距".into());
        }
        Ok(())
    }
    async fn nearby(
        &self,
        source: RefU64,
        range: f64,
        out: &mut Output,
    ) -> Result<Vec<RefU64>, String> {
        let mut ids = vec![];
        let mut seen = HashSet::from([source]);
        let mut total = None;
        for page in 1.. {
            let v = self
                .get(
                    "nearby/branches",
                    vec![
                        ("refno", source.to_slash_string()),
                        ("radius", range.to_string()),
                        ("page", page.to_string()),
                        ("per_page", "1000".into()),
                    ],
                )
                .await?;
            warnings(&v, out);
            let count = v["total_count"].as_u64().ok_or("未返回周边分支总数")?;
            if total.is_some_and(|n| n != count) {
                return Err("分页期间周边分支发生变化，请重试".into());
            }
            total = Some(count);
            let before = ids.len();
            for item in list(&v, "results")? {
                let id = item["refno"]
                    .as_str()
                    .and_then(parse_id)
                    .ok_or("周边分支编号无效")?;
                if seen.insert(id) {
                    ids.push(id)
                }
            }
            if v["has_more"] == false {
                if (ids.len() as u64) < count
                    && !v["truncated_candidates"].as_bool().unwrap_or(false)
                {
                    out.warnings.push("周边分支返回数量不完整".into())
                }
                break;
            }
            if ids.len() == before || ids.len() as u64 >= count {
                return Err("周边查询分页未前进".into());
            }
        }
        Ok(ids)
    }
    async fn structure(&self, q: &Query, id: RefU64, out: &mut Output) -> Result<(), String> {
        let pipe = q.tool == Tool::PipeWall;
        let preset = pipe || matches!(q.category.as_str(), "wall" | "column");
        let mut args = vec![
            ("source_refno", id.to_slash_string()),
            ("source_mode", "bran_centerline".into()),
            (
                "group_by",
                if preset { "target_groups" } else { "noun" }.into(),
            ),
            ("scope", "all_loaded".into()),
            (
                "max_per_group",
                if pipe {
                    "20".into()
                } else {
                    q.limit.clamp(1, 100).to_string()
                },
            ),
            (
                "radius",
                if pipe {
                    "5000".into()
                } else {
                    q.range.to_string()
                },
            ),
            ("structural_angle_deg", q.axis_tolerance.to_string()),
            ("surface", "true".into()),
        ];
        if preset {
            args.push((
                "target_groups",
                if pipe {
                    "wall,column".into()
                } else {
                    q.category.clone()
                },
            ))
        } else {
            let nouns = match q.category.as_str() {
                "beam" => "SCTN,GENSEC,BEAM",
                "slab" => "FLOOR,SLAB",
                _ => q.nouns.trim(),
            };
            if !nouns.is_empty() {
                args.push(("target_nouns", nouns.to_owned()))
            }
        }
        if !pipe {
            if !q.vertical.is_empty() {
                args.push(("vertical_nouns", q.vertical.clone()))
            }
            if !q.exclude.is_empty() {
                args.push(("exclude_nouns", q.exclude.clone()))
            }
            if q.insulation == 2 {
                args.push(("source_insulation_mm", q.thickness[0].to_string()))
            }
        }
        let v = self.get("nearest-clearance", args).await?;
        if v.get("unit").is_some() && v["unit"] != "mm" {
            return Err("候选单位错误".into());
        }
        check_id(&v["source"]["refno"], id)?;
        warnings(&v, out);
        let mut candidates = vec![];
        for group in list(&v, "nearest_by_group")? {
            let entries = list(group, "candidates")?;
            if entries.len() >= q.limit && !pipe {
                out.warnings.push(format!(
                    "{} 已达每类 {} 项，可能仍有并列候选",
                    group["group"].as_str().unwrap_or("该类"),
                    q.limit
                ))
            }
            for c in entries {
                let target = c["refno"]
                    .as_str()
                    .and_then(parse_id)
                    .ok_or("净距候选缺少编号")?;
                if target == id {
                    continue;
                }
                let noun = c["noun"].as_str().unwrap_or("构件");
                if pipe
                    && !matches!(
                        noun,
                        "WALL"
                            | "PANE"
                            | "GWALL"
                            | "STWALL"
                            | "CWALL"
                            | "COLU"
                            | "SCTN"
                            | "GENSEC"
                            | "COLUMN"
                    )
                {
                    continue;
                }
                if q.category == "beam"
                    && c["structural_class"]
                        .as_str()
                        .is_some_and(|kind| kind != "beam")
                {
                    continue;
                }
                let d = number(&c["distance_mm"])?;
                if pipe {
                    candidates.push((target, d));
                    continue;
                }
                let anno = &c["annotation"];
                let (a, b) = (point(&anno["start_point"])?, point(&anno["end_point"])?);
                let vertical = c["vertical"] == true;
                let mut rec = pair_record(
                    q,
                    if vertical {
                        Method::VerticalEstimate
                    } else {
                        Method::Bounds
                    },
                    [id, target],
                    [a, b],
                    d,
                    noun,
                )?;
                rec.group = match group["group"].as_str().unwrap_or(noun) {
                    "wall" => "墙",
                    "column" => "柱",
                    "beam" => "梁",
                    "slab" => "板",
                    v => v,
                }
                .into();
                if let Some(pair) =
                    dbnum(&v["model_version"]).zip(v["model_version"]["sesno"].as_i64())
                {
                    rec.versions.push(pair);
                }
                rec.detail = noun.into();
                if let Some(key) = c["nearest"]["source_segment_refno"].as_str() {
                    rec.detail.push_str(&format!(" · {key}"))
                }
                if d == 0. {
                    rec.detail.push_str(" · 可能相交，需精算")
                }
                out.records.push(rec);
            }
        }
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
        out.candidates = candidates.into_iter().map(|x| x.0).take(5).collect();
        Ok(())
    }
    async fn support(&self, q: &Query, id: RefU64, out: &mut Output) -> Result<(), String> {
        let op = SUPPORT.get(q.operation).ok_or("未知支吊架计算")?;
        let mut args = vec![
            ("refno", id.to_slash_string()),
            ("result_mode", "review".into()),
        ];
        if q.operation == 0 {
            args.push(("suppo_type", if q.s2 { "S2" } else { "S1" }.into()));
            if q.s2 {
                args.push(("radius", q.range.to_string()));
                let names = support::nouns(&q.nouns)?;
                if !names.is_empty() {
                    args.push(("target_nouns", names.join(",")))
                }
            }
        } else {
            args.push(("tolerance", q.tolerance.to_string()))
        }
        let v = self.get(op.0, args).await?;
        support::decode(q, id, &v, out)
    }
}

async fn to_branch(c: &Client<'_>, a: &Anchor) -> Result<RefU64, String> {
    let id = a.id().ok_or("管道编号无效")?;
    if a.segment.is_some() || matches!(a.label.as_str(), "BRAN" | "TUBI" | "直段" | "管道") {
        return Ok(id);
    }
    c.active()?;
    // Owner in model/records is the requested scope and may point at a SITE.
    // Use the actual design tree and stop at the first BRAN.
    let ancestors = api::tree_ancestors(c.base, id).await.unwrap_or_default();
    for r in std::iter::once(id).chain(ancestors.into_iter().filter(|&r| r != id)) {
        c.active()?;
        let Ok(item) = super::design::body(c.base, c.identity, r, false, false).await else {
            continue;
        };
        if item["noun"] == "BRAN" {
            return Ok(r);
        }
        if let Some(branch) = item["tubi_endpoints"]["branch_refno"]
            .as_str()
            .and_then(parse_id)
        {
            return Ok(branch);
        }
        if matches!(
            item["noun"].as_str(),
            Some("PIPE" | "ZONE" | "SITE" | "WORL")
        ) {
            break;
        }
    }
    Ok(id)
}
fn same_sessions<'a>(lines: impl Iterator<Item = &'a Line>) -> bool {
    let mut seen = HashMap::new();
    for line in lines {
        let Some(sessions) = &line.sessions else {
            return false;
        };
        for (db, state) in sessions {
            if seen.insert(*db, state).is_some_and(|old| old != state) {
                return false;
            }
        }
    }
    true
}
fn apply_insulation(
    q: &Query,
    lines: &HashMap<RefU64, Line>,
    row: &mut Record,
) -> Result<(), String> {
    if q.insulation == 0 || q.insulation == 3 {
        return Ok(());
    }
    if row.method == Method::Intersection || row.method.approximate() {
        return Err("该测点缺少精确表面依据，保留原净距".into());
    }
    let mut thickness = q.thickness;
    if q.insulation == 1 {
        let sources = if q.tool == Tool::Structure { 1 } else { 2 };
        if !same_sessions(
            row.inputs
                .iter()
                .take(sources)
                .filter_map(|a| lines.get(&a.id()?)),
        ) {
            return Err("管段保温依据的版本缺失或不一致，保留原净距".into());
        }
        for (i, a) in row.inputs.iter().enumerate().take(2) {
            if i == 1 && q.tool == Tool::Structure {
                thickness[i] = 0.;
                break;
            }
            let line = lines
                .get(&a.id().ok_or("管道编号无效")?)
                .ok_or("缺少保温复核的中心线")?;
            if !a.refs.is_empty() {
                return Err("最近点落在管件上，无法按直管保温厚度外扩，保留原净距".into());
            }
            let p = V::from(a.p);
            let mut evidence = vec![];
            for r in &line.tubes {
                let d = r.direction();
                let t = (p - r.a).dot(d);
                if t <= 0.5 || t >= r.a.distance(r.b) - 0.5 {
                    continue;
                }
                if let Some(od) = r.od
                    && !r.estimated
                    && ((p - r.a).cross(d).length() - od * 0.5).abs() <= 1.
                {
                    evidence.push(r);
                }
            }
            let [tube] = evidence.as_slice() else {
                return Err("最近点无法唯一对应直管内部，保留原净距".into());
            };
            let Some(version) = tube.version.filter(|v| row.versions.contains(v)) else {
                return Err("管段与表面模型的版本未核实，保留原净距".into());
            };
            if row
                .versions
                .iter()
                .any(|v| v.0 == version.0 && *v != version)
            {
                return Err("同一数据库的模型版本不一致，保留原净距".into());
            }
            thickness[i] = tube.insulation.ok_or("管段保温厚度尚未核实，保留原净距")?;
        }
    }
    if q.tool == Tool::Structure {
        thickness[1] = 0.
    }
    row.detail.push_str(&format!(
        " · 裸面 {:.2} mm，径向外扩 {:.2} + {:.2} mm，仅供试算",
        row.value, thickness[0], thickness[1]
    ));
    row.method = Method::Insulation;
    row.value -= thickness[0] + thickness[1];
    Ok(())
}
pub(super) async fn compute(
    base: &str,
    identity: &Identity,
    q: Query,
    cancel: &AtomicBool,
    progress: impl Fn(usize, usize),
) -> Result<Output, String> {
    q.validate()?;
    let mut c = Client {
        base,
        identity,
        cancel,
        databases: None,
    };
    let mut out = Output::default();
    let mut ids = vec![];
    if !q.refine.is_empty() {
        let total = q.refine.len();
        let mut lines = HashMap::new();
        for (i, old) in q.refine.iter().enumerate() {
            c.active()?;
            progress(i, total);
            let (Some(a), Some(b)) = (
                old.inputs.first().and_then(Anchor::id),
                old.inputs.get(1).and_then(Anchor::id),
            ) else {
                return Err("精算缺少目标".into());
            };
            let vertical = matches!(old.method, Method::VerticalEstimate | Method::Vertical);
            match c.surface(&q, a, b, vertical, false, &mut out).await {
                Ok(Some(mut rec)) => {
                    if q.insulation == 1
                        && !lines.contains_key(&a)
                        && let Ok(line) = c.line(a, &q, &mut out).await
                    {
                        lines.insert(a, line);
                    }
                    if q.insulation != 0 && q.tool == Tool::Structure {
                        if rec.method.approximate() || rec.method == Method::Intersection {
                            out.warnings
                                .push("该测点缺少精确表面依据，保留原净距".into());
                        } else if let Err(e) = c.verify_surface(b, rec.points[1]).await {
                            out.warnings.push(e)
                        } else if let Err(e) = apply_insulation(&q, &lines, &mut rec) {
                            out.warnings.push(e)
                        }
                    }
                    if matches!(rec.method, Method::Bounds | Method::VerticalEstimate)
                        && matches!(
                            old.method,
                            Method::Surface | Method::Vertical | Method::Intersection
                        )
                    {
                        let msg = "精算未命中，保留此前的精算记录".to_owned();
                        out.failed.push((i, msg.clone()));
                        out.warnings.push(msg);
                        out.records.push(old.clone());
                        continue;
                    }
                    rec.id = old.id;
                    rec.group = old.group.clone();
                    rec.hidden = old.hidden;
                    out.records.push(rec);
                }
                other => {
                    c.active()?;
                    let why = other
                        .err()
                        .unwrap_or_else(|| "无有效网格，保留原结果".into());
                    out.failed.push((i, why.clone()));
                    out.records.push(old.clone());
                    out.warnings.push(format!(
                        "{} → {}：{why}",
                        a.to_slash_string(),
                        b.to_slash_string()
                    ));
                }
            }
        }
        return Ok(out);
    }
    if q.tool == Tool::Wall || q.insulation >= 3 {
        if q.targets.len() != 2 {
            return Err("请选择两个实体".into());
        }
        let (a, b) = (q.targets[0].id().unwrap(), q.targets[1].id().unwrap());
        let mut r = c
            .surface(&q, a, b, false, false, &mut out)
            .await?
            .ok_or("没有有效的外表面净距")?;
        if q.insulation == 4 {
            if r.method == Method::Intersection {
                out.warnings.push("已确认相交，停止外扩试算".into());
            } else {
                apply_insulation(&q, &Default::default(), &mut r)?
            }
        }
        out.records.push(r);
        return Ok(out);
    }
    if q.mode == Mode::Support {
        c.support(&q, q.targets[0].id().unwrap(), &mut out).await?;
        return Ok(out);
    }
    let mut seen = HashSet::new();
    for item in &q.targets {
        let id = to_branch(&c, item).await?;
        if seen.insert(id) {
            ids.push(id)
        }
    }
    if q.tool == Tool::Structure || q.tool == Tool::PipeWall {
        c.structure(&q, ids[0], &mut out).await?;
        return Ok(out);
    }
    let nearby = ids.len() == 1 && q.tool == Tool::Pipes && q.mode == Mode::Pairs;
    if nearby {
        let found = c.nearby(ids[0], q.range, &mut out).await?;
        ids.extend(found)
    }
    if ids.len() < 2 {
        return Err(if nearby {
            "范围内没有其他管道"
        } else {
            "需要两个不同的管道分支"
        }
        .into());
    }
    let mut lines = HashMap::new();
    let mut runs = vec![];
    for (i, &id) in ids.iter().enumerate() {
        c.active()?;
        progress(i, ids.len());
        match c.line(id, &q, &mut out).await {
            Ok(line) => {
                runs.extend(line.runs.iter().cloned());
                lines.insert(id, line);
            }
            Err(e) if q.tool == Tool::Centers => return Err(e),
            Err(e) => out
                .warnings
                .push(format!("{} 中心线未核实。{e}", id.to_slash_string())),
        }
    }
    if q.tool == Tool::Centers {
        out.group = pair_key(ids[0], ids[1]);
        pipes::centers(&q, &runs, &mut out);
    } else if q.mode == Mode::Row {
        if lines.len() != ids.len() {
            return Err("部分中心线缺失，无法可靠判断相邻关系。请缩小选管范围后重试".into());
        }
        if q.insulation == 1 && !same_sessions(lines.values()) {
            out.warnings
                .push("管段保温依据的版本缺失或不一致，仅显示中心距".into());
            for run in &mut runs {
                run.insulation = None;
            }
        }
        pipes::rows(&q, &runs, &mut out);
    } else {
        let mut total = 0;
        let mut skipped = 0;
        let mut failed = 0;
        let count = if nearby {
            ids.len() - 1
        } else {
            ids.len().saturating_mul(ids.len() - 1) / 2
        };
        for (i, &a) in ids.iter().enumerate() {
            if nearby && i > 0 {
                break;
            }
            for &b in &ids[i + 1..] {
                c.active()?;
                progress(total, count);
                total += 1;
                let (ends, branch) = lines
                    .get(&a)
                    .zip(lines.get(&b))
                    .map(|(a, b)| connected(a, b))
                    .unwrap_or_default();
                if q.ignore_connected && ends {
                    skipped += 1;
                    continue;
                }
                match c.surface(&q, a, b, false, true, &mut out).await {
                    Ok(Some(mut row)) => {
                        if q.ignore_connected && branch && row.value <= 1. {
                            skipped += 1;
                            continue;
                        }
                        if let Err(e) = apply_insulation(&q, &lines, &mut row) {
                            out.warnings.push(e)
                        }
                        out.records.push(row)
                    }
                    Ok(None) => (),
                    Err(e) => {
                        failed += 1;
                        if failed <= 5 {
                            out.warnings.push(format!("{} · {e}", pair_key(a, b)))
                        }
                    }
                }
            }
        }
        if skipped > 0 || failed > 0 {
            out.warnings.push(format!(
                "已检查 {total} 对，排除 {skipped} 对相连管道，{failed} 对失败"
            ))
        }
        if failed > 0 && failed + skipped == count {
            return Err(out.warnings.join("\n"));
        }
    }
    c.active()?;
    if q.mode != Mode::Row {
        out.records.sort_by(|a, b| a.value.total_cmp(&b.value))
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn conflicting_catalogue_sessions_cannot_be_combined() {
        let line = |n| Line {
            sessions: Some(HashMap::from([
                (7, (88, "DESI".into())),
                (9, (n, "CATA".into())),
            ])),
            ..Default::default()
        };
        assert!(same_sessions([line(10), line(10)].iter()));
        assert!(!same_sessions([line(10), line(11)].iter()));
        assert!(!same_sessions([line(10), Line::default()].iter()));
    }
    #[test]
    fn insulation_requires_explicit_consistent_evidence() {
        let mut v =
            json!({"dbnum":7,"sesno":12,"databases":[{"dbnum":7,"sesno":12,"db_type":"DESI"}]});
        let mut segment = json!({"noun":"TUBI","implicit":true,"outside_diameter_mm":114.,"diameter_evidence":{"catalogue_od_mm":114.,"source":"catalogue"}});
        let design = sessions(&v).unwrap();
        for (kind, mm, source, expected) in [
            ("bare", 0., "明确无保温", Some(0.)),
            ("bare", 4., "矛盾", None),
            ("unknown", 0., "无依据", None),
            ("attribute", 20., "", None),
            ("attribute", 20., "INSU", Some(20.)),
            ("attribute", 0., "INSU", None),
            ("catalogue", 20., "ISPE", None),
            ("attribute", 1001., "INSU", None),
        ] {
            segment["insulation"] = json!({"kind":kind,"source":source,"thickness_mm":mm});
            assert_eq!(insulation_mm(&segment, &design), expected);
        }
        v["databases"]
            .as_array_mut()
            .unwrap()
            .push(json!({"dbnum":8,"sesno":1,"db_type":"CATA"}));
        segment["insulation"] = json!({"kind":"catalogue","source":"ISPE","thickness_mm":25.});
        assert_eq!(insulation_mm(&segment, &sessions(&v).unwrap()), Some(25.));
        segment["outside_diameter_mm"] = json!(100.);
        assert_eq!(insulation_mm(&segment, &sessions(&v).unwrap()), None);
        v["sesno"] = json!(13);
        assert!(sessions(&v).is_err());
    }
    #[test]
    fn ref0_requires_an_unambiguous_database() {
        let report = json!({"dbnums":[
            {"dbnum":7997, "ref0s":[24381,"16189",11]},
            {"dbnum":1112, "ref0s":[17496,11]},
            {"dbnum":0, "ref0s":[789]},
            {"dbnum":7}
        ]});
        assert_eq!(
            database_map(&report),
            HashMap::from([(24381, 7997), (16189, 7997), (17496, 1112)])
        );
    }
    #[test]
    fn precision_is_checked_before_marking_intersection() {
        let q = Query {
            tool: Tool::Wall,
            ..Default::default()
        };
        let mut v = json!({"success":true,"unit":"mm","method":"surface_to_surface","accuracy_class":"exact-surface","target_kind":"wall",
            "source":{"refno":"1/2"},"target":{"refno":"1/3"},"result":{"source_point":{"x":0,"y":0,"z":1},"target_point":[3,4,1],"distance_mm":5,"witness":"closest-points","intersects":false}});
        let read = |v: &Value| {
            surface_result(
                &q,
                v,
                parse_id("1/2").unwrap(),
                parse_id("1/3").unwrap(),
                false,
            )
        };
        assert_eq!(read(&v).unwrap().unwrap().value, 5.);
        v["result"]["intersects"] = json!(true);
        assert!(read(&v).is_err());
        v["result"]["distance_mm"] = json!(0);
        v["result"]["witness"] = json!("aabb-overlap-center");
        assert_eq!(read(&v).unwrap().unwrap().method, Method::Intersection);
        v["unit"] = json!("m");
        assert!(read(&v).is_err());
    }
    #[test]
    fn implicit_head_and_bend_break() {
        let id = parse_id("1/2").unwrap();
        let v = json!({"refno":"1_2","segment_count":3,"segments":[
            {"order":1,"refno":"Head~1_4","noun":"TUBI","start":[0,0,0],"end":[100,0,0]},
            {"order":2,"refno":"1_4","noun":"BEND","start":[100,0,0],"end":[110,0,0]},
            {"order":3,"refno":"1_4~Tail","noun":"TUBI","start":[110,0,0],"end":[200,0,0]}]});
        let line = decode_line(&v, id, &[], &mut Output::default()).unwrap();
        assert_eq!(line.runs.len(), 2);
        assert_eq!(line.runs[0].segment.as_ref().unwrap().from, "1_2");
        assert_eq!(line.runs[1].segment.as_ref().unwrap().to, "1_2");
    }
}
