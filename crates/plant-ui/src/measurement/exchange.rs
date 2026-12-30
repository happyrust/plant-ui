//! Plant 3D Web snapshots use design world metres. Never infer an engineering
//! clearance or a model binding from a formatted label or a historical point.
use super::*;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Default, Clone, Debug)]
pub struct State {
    pub task: String,
    pub imported: Option<Value>,
    pub linked: bool,
    pub evidence: Vec<Value>,
    pub summary: String,
    pub snapshot: Option<Value>,
    pub remote: Option<dimensions::Document>,
    pub revision: Option<String>,
    pub version: u64,
    pub form: String,
    pub node: String,
    pub can_save: bool,
    pub pending: Option<u64>,
    pub conflict: bool,
    pub favorites: Vec<Value>,
    pub favorite_version: Option<u64>,
    pub message: String,
    pub run: Option<String>,
    pub handoff: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Load(String),
    RestoreImport,
    Confirm,
    Restore,
    Backup,
    Import(String),
    ImportHistory(String),
    Export,
    Favorites,
    AddFavorite(String),
    UseFavorite(usize),
    Issue(u64, String),
    Formal(Box<engineering::Spec>),
    CancelRun(String),
    Handoff(String, u64, String),
}

// Web and the model service may serialize an integral coordinate as 0 instead of 0.0.
// Only compare across number representations inside the exact JS integer range.
pub fn same_wire(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(l, r)| same_wire(l, r))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| same_wire(v, w)))
        }
        (Value::Number(x), Value::Number(y)) if x.is_f64() != y.is_f64() => x
            .as_f64()
            .zip(y.as_f64())
            .is_some_and(|(x, y)| x == y && x.abs() <= 9_007_199_254_740_991.),
        _ => a == b,
    }
}
pub fn scope(project: &str, mdb: &str, ns: &str) -> Value {
    json!([project, mdb, ns])
}
fn point(p: P, a: &Anchor) -> Value {
    json!({"worldPos":p.map(|n|n/1000.),"entityId":a.refno.replace('/',"_")})
}
pub fn measurement(r: &Record, s: &Settings) -> Result<Value, String> {
    if !r.valid() || r.status != Status::Current {
        return Err("仅当前有效读数可以加入校审".into());
    }
    let mut m = json!({"id":format!("plant-ui-{}",r.id),"source":"xeokit","visible":!r.hidden,"approximate":r.method.approximate(),"plantUI":{"tool":r.tool,"method":r.method,"value":r.value,"units":if r.tool==Tool::Angle{"deg"}else{"mm"},"inputs":r.inputs.iter().map(Anchor::caption).collect::<Vec<_>>(),"versions":r.versions,"detail":r.detail}});
    let p = &r.points;
    let a = &r.inputs;
    match r.tool {
        Tool::Angle => {
            m["kind"] = "angle".into();
            m["corner"] = point(p[0], &a[0]);
            m["origin"] = point(p[1], &a[usize::from(r.method != Method::LineAngle)]);
            m["target"] = point(p[2], a.last().unwrap());
        }
        Tool::Elevation => {
            m["kind"] = "elevation_point".into();
            m["point"] = point(p[0], &a[0]);
            m["absoluteElevation"] = (p[0][2] / 1000.).into();
            m["datumElevation"] = (s.datum / 1000.).into();
            m["relativeElevation"] = ((p[0][2] - s.datum) / 1000.).into();
        }
        Tool::Delta => {
            m["kind"] = "elevation_delta".into();
            m["origin"] = point(p[0], &a[0]);
            m["target"] = point(p[1], &a[1]);
            m["originElevation"] = (p[0][2] / 1000.).into();
            m["targetElevation"] = (p[1][2] / 1000.).into();
            m["deltaElevation"] = ((p[1][2] - p[0][2]) / 1000.).into();
            m["datumElevation"] = (s.datum / 1000.).into();
        }
        _ => {
            let i = usize::from(r.method == Method::Perpendicular);
            if (distance(p[0], p[1]) - r.value).abs() > 0.01 || r.method == Method::Review {
                m["kind"] = "plant_ui_clearance".into();
            } else {
                m["kind"] = "distance".into()
            }
            m["origin"] = point(p[i], &a[0]);
            m["target"] = point(p[1 - i], &a[1]);
            if i == 1 {
                let kind = match a[1].operand(snap::OperandUse::Perpendicular).0 {
                    Geometry::Line(..) => "line",
                    Geometry::Plane(..) => "plane",
                    _ => "point",
                };
                m["perpendicular"] = json!({"targetKind":kind,"targetLabel":a[1].caption()});
            }
        }
    }
    Ok(m)
}

pub fn records(raw: &Value) -> Result<Vec<Record>, String> {
    let rows = raw.as_array().ok_or("缺少测量数组")?;
    if rows.len() > 10_000 {
        return Err("一次最多导入 10000 条测量".into());
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let key = row["id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("测量缺少编号")?;
        if !seen.insert(key) {
            return Err(format!("测量编号重复：{key}"));
        }
        let is_extra = row["kind"] == "plant_ui_clearance";
        let own = row.get("plantUI").filter(|v| v.is_object());
        let (kind, fields): (Tool, &[&str]) = match row["kind"].as_str() {
            Some("angle") => (Tool::Angle, &["corner", "origin", "target"]),
            Some("elevation_point") => (Tool::Elevation, &["point"]),
            Some("elevation_delta") => (Tool::Delta, &["origin", "target"]),
            Some("distance") | Some("plant_ui_clearance") => {
                (Tool::Distance, &["origin", "target"])
            }
            _ => continue,
        };
        let mut anchors = vec![];
        for &k in fields {
            let v = &row[k];
            let design = v
                .get("designWorldPos")
                .filter(|p| !p.is_null())
                .unwrap_or(&v["worldPos"]);
            let pos: P = serde_json::from_value(design.clone())
                .map_err(|_| format!("{key} 缺少有效世界坐标"))?;
            let entity = v["entityId"].as_str().unwrap_or_default();
            let refno = crate::room_range::parse_id(entity)
                .map(|n| n.to_slash_string())
                .unwrap_or_default();
            anchors.push(Anchor {
                refno,
                p: pos.map(|n| n * 1000.),
                label: format!("Web {entity}"),
                ..Default::default()
            });
        }
        let mut r = if let Some(meta) = own.filter(|_| kind == Tool::Distance) {
            let tool: Tool = serde_json::from_value(meta["tool"].clone())
                .map_err(|_| format!("{key} 的来源工具无效"))?;
            let method: Method = serde_json::from_value(meta["method"].clone())
                .map_err(|_| format!("{key} 的计算方法无效"))?;
            let value = meta["value"].as_f64().ok_or("快照缺少原始毫米读数")?;
            let mut points = anchors.iter().map(|a| a.p).collect::<Vec<_>>();
            if method == Method::Perpendicular {
                points.reverse()
            }
            if !matches!(
                tool,
                Tool::Distance
                    | Tool::Shortest
                    | Tool::Surface
                    | Tool::Objects
                    | Tool::Rows
                    | Tool::Structure
                    | Tool::PipeWall
                    | Tool::Pipes
                    | Tool::Centers
                    | Tool::Wall
            ) || matches!(method, Method::Angle | Method::LineAngle)
                || meta["units"] != "mm"
                || (!is_extra && (distance(points[0], points[1]) - value).abs() > 0.01)
                || (is_extra && !tool.clearance() && method != Method::Review)
            {
                return Err(format!("{key} 的读数与单位或测点不符"));
            }
            let mut record = Record::new(tool, method, anchors, points, value)?;
            if let Some(v) = meta.get("versions") {
                record.versions = serde_json::from_value(v.clone()).map_err(|_| "无效的库会话")?
            }
            record
        } else if is_extra {
            return Err(format!("{key} 缺少净距原值，不能从测点推断"));
        } else {
            let mut record = calculate(kind, &Settings::default(), &anchors)?;
            if row["approximate"] == true {
                record.method = Method::Sample
            }
            record
        };
        r.hidden = true;
        r.status = Status::History;
        r.detail = format!("Web 快照 {key} · 仅作定位，请按当前模型重测");
        if let Some(id) = row["sourceAnnotationId"].as_str() {
            r.detail.push_str(&format!(" · 批注 {id}"))
        }
        if !r.valid() {
            return Err(format!("{key} 测点与读数不匹配"));
        }
        if let Some(note) = own
            .and_then(|v| v["detail"].as_str())
            .filter(|t| !t.is_empty())
        {
            r.detail.push_str(" · ");
            r.detail.push_str(note);
        }
        out.push(r)
    }
    Ok(out)
}
pub fn validate_snapshot(raw: &Value, expected: &Value) -> Result<Vec<Record>, String> {
    import_records(raw, expected, false)
}

pub fn import_records(
    raw: &Value,
    expected: &Value,
    confirm_unscoped: bool,
) -> Result<Vec<Record>, String> {
    if !raw.is_object()
        || !expected.as_array().is_some_and(|v| {
            v.len() == 3
                && v.iter()
                    .all(|s| s.as_str().is_some_and(|t| !t.trim().is_empty()))
        })
    {
        return Err("缺少当前工程、MDB 或命名空间".into());
    }
    let web = match raw.get("version") {
        Some(v) if matches!(v.as_u64(), Some(1..=7)) => true,
        Some(_) => return Err("不支持的 Web 工具文件版本".into()),
        None => false,
    };
    for scope in [raw, &raw["modelContext"]] {
        for (index, k) in ["project", "mdb", "namespace"].into_iter().enumerate() {
            if scope.get(k).is_some_and(|v| v != &expected[index]) {
                return Err("快照声明的工程、MDB 或命名空间不匹配".into());
            }
        }
        if scope.get("plantScope").is_some_and(|v| v != expected) {
            return Err("快照与项目、MDB 或命名空间不匹配".into());
        }
    }
    if raw.get("plantScope").is_none() && !(web && confirm_unscoped) {
        return Err("Web 文件未声明工程范围，请先核对来源再确认导入为历史".into());
    }
    for k in [
        "annotations",
        "cloudAnnotations",
        "rectAnnotations",
        "obbAnnotations",
    ] {
        if raw
            .get(k)
            .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_object)))
        {
            return Err(format!("{k} 不是有效的批注数组"));
        }
    }
    if !web {
        return records(&raw["measurements"]);
    }
    for key in ["dimensions", "legacyMeasurements"] {
        if raw.get(key).is_some_and(|v| !v.is_array()) {
            return Err(format!("{key} 不是数组"));
        }
    }
    let mut items = vec![];
    for (key, kind) in [
        ("measurements", ""),
        ("xeokitDistanceMeasurements", "distance"),
        ("xeokitAngleMeasurements", "angle"),
        ("xeokitElevationPointMeasurements", "elevation_point"),
        ("xeokitElevationDeltaMeasurements", "elevation_delta"),
    ] {
        if let Some(v) = raw.get(key) {
            let array = v.as_array().ok_or_else(|| format!("{key} 不是数组"))?;
            if array.len() + items.len() > 10000 {
                return Err("一次最多导入 10000 条测量".into());
            }
            for record in array {
                if !record.is_object() {
                    return Err("测量条目格式无效".into());
                }
                let mut m = record.clone();
                if !kind.is_empty() {
                    if m.get("kind").is_some_and(|v| v != kind) {
                        return Err(format!("{key} 内的测量类型不一致"));
                    }
                    m["kind"] = kind.into()
                }
                items.push(m)
            }
        }
    }
    if let Some(old) = raw["legacyMeasurements"].as_array() {
        for item in old
            .iter()
            .filter(|r| r["kind"] == "plant_ui_clearance" && r["plantUI"].is_object())
        {
            if items.len() >= 10000 {
                return Err("一次最多导入 10000 条测量".into());
            }
            items.push(item.clone())
        }
    }
    if items.is_empty()
        && ![
            "annotations",
            "cloudAnnotations",
            "rectAnnotations",
            "obbAnnotations",
            "legacyMeasurements",
            "dimensions",
        ]
        .iter()
        .any(|k| raw[*k].as_array().is_some_and(|a| !a.is_empty()))
    {
        return Err("文件不包含测量或批注".into());
    }
    records(&Value::Array(items))
}
fn web_row(m: &mut Value, key: &str, exported_at: i64) -> bool {
    let fields: &[&str] = match m["kind"].as_str() {
        Some("distance" | "elevation_delta") => &["origin", "target"],
        Some("angle") => &["origin", "corner", "target"],
        Some("elevation_point") => &["point"],
        _ => {
            return false;
        }
    };
    if fields
        .iter()
        .any(|k| !m[*k].is_object() || !m[*k]["worldPos"].is_array())
    {
        return false;
    }
    for &field in fields {
        if !m[field]["entityId"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        {
            m[field]["entityId"] = format!("unbound:{key}:{field}").into()
        }
    }
    if !m["createdAt"].is_number() {
        m["createdAt"] = exported_at.into()
    }
    if !m["visible"].is_boolean() {
        m["visible"] = true.into()
    }
    if !matches!(m["source"].as_str(), Some("classic" | "xeokit" | "replay")) {
        m["source"] = "replay".into()
    }
    let own = m["plantUI"].is_object();
    if !m["provenance"].is_object() {
        let (method, class, approximate) = match m["plantUI"]["method"].as_str() {
            Some("Mesh") => ("point-to-triangle-mesh", "exact-surface", false),
            Some("Surface") => ("surface-to-surface", "exact-surface", false),
            Some("Center") => ("parallel-centerline", "exact-centerline", false),
            Some("Bounds") => ("centerline-to-aabb", "approximate-bounds", true),
            Some("Sample") => ("sampled-object", "approximate-sampled", true),
            Some("Direct" | "Angle" | "Shortest" | "Perpendicular" | "LineAngle")
                if m["approximate"] == false =>
            {
                ("semantic-point-pair", "exact-semantic", false)
            }
            _ => ("legacy-unknown", "legacy-unknown", true),
        };
        m["approximate"] = approximate.into();
        let start = fields[0];
        let end = fields[fields.len() - 1];
        let space = if own || fields.iter().all(|k| m[*k]["designWorldPos"].is_array()) {
            "design-world"
        } else {
            "scene-world"
        };
        m["provenance"] = json!({"method":method,"accuracyClass":class,"coordinateSpace":space,"lengthUnit":"m","sourceModelVersion":null,
                "source":{"entityId":m[start]["entityId"]},"target":{"entityId":m[end]["entityId"]},"warnings":[],"errorBoundM":null});
    }
    if !m["approximate"].is_boolean() {
        m["approximate"] = true.into()
    }

    true
}

pub fn export(s: &Session, scope: Value) -> Result<Value, String> {
    snapshot(s, scope, false)
}

fn snapshot(s: &Session, scope: Value, web: bool) -> Result<Value, String> {
    let mut v=s.exchange.snapshot.clone().unwrap_or_else(||json!({"type":"batch","annotations":[],"cloudAnnotations":[],"rectAnnotations":[],"obbAnnotations":[],"measurements":[]}));
    let imported = s
        .exchange
        .imported
        .as_ref()
        .filter(|_| web && s.exchange.snapshot.is_none());
    if let Some(raw) = imported {
        import_records(raw, &scope, true)?;
        v = raw.clone();
    }
    if !v.is_object() {
        return Err("导入内容无效，未替换原始文件".into());
    }
    if v.get("measurements").is_none() {
        v["measurements"] = json!([]);
    }
    // Re-exporting history must not certify a scope or replace an unrestored drawing.
    if imported.is_none() || v.get("plantScope").is_some() {
        v["plantScope"] = scope;
        let doc = serde_json::to_value(&s.dimensions.local.document).map_err(|e| e.to_string())?;
        if imported.is_some()
            && v.get("dimensionDocument")
                .is_some_and(|d| !d.is_null() && !same_wire(d, &doc))
            && !v["dimensionDocument"]["records"]
                .as_array()
                .is_some_and(Vec::is_empty)
        {
            if !s.dimensions.local.document.records.is_empty() {
                if v.get("importedDimensionDocument").is_some() {
                    return Err("已有未合并的导入尺寸，请复制原文并备份本机".into());
                }
                let original = v["dimensionDocument"].take();
                v["importedDimensionDocument"] = original;
                v["dimensionDocument"] = doc;
            }
        } else {
            v["dimensionDocument"] = doc;
        }
    }
    if web && v.get("legacyMeasurements").is_some() {
        let mut keep = Vec::new();
        let old = v["legacyMeasurements"].take();
        for extra in old.as_array().ok_or("旧记录字段不是数组")? {
            if extra["kind"] == "plant_ui_clearance" && extra["plantUI"].is_object() {
                v["measurements"]
                    .as_array_mut()
                    .ok_or("快照格式无效")?
                    .push(extra.clone());
            } else {
                keep.push(extra.clone())
            }
        }
        v["legacyMeasurements"] = keep.into();
    }
    let values = v["measurements"].as_array_mut().ok_or("快照格式无效")?;
    let mut by_id = std::collections::HashMap::new();
    for (i, v) in values.iter().enumerate() {
        let id = v["id"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or("原快照含无编号测量，请先核对")?;
        if by_id.insert(id.to_owned(), i).is_some() {
            return Err("原快照含重复编号，未写入".into());
        }
    }
    for row in s
        .saved
        .records
        .iter()
        .filter(|r| r.status == Status::Current)
    {
        let mut item = measurement(row, &s.saved.settings)?;
        if let Some(&i) = by_id.get(item["id"].as_str().unwrap()) {
            let old = &values[i];
            let mut existing = old.clone();
            if let Some(map) = existing.as_object_mut() {
                map.remove("sourceAnnotationId");
                map.remove("sourceAnnotationType");
            }
            if web
                && !same_wire(&existing, &item)
                && let Some(t) = existing["createdAt"].as_i64()
            {
                let key = existing["id"].as_str().ok_or("原快照缺少编号")?;
                web_row(&mut item, key, t);
            }
            if !same_wire(&existing, &item) {
                return Err(format!(
                    "测量 #{} 与快照同号但内容不同，请先备份后处理",
                    row.id
                ));
            }
        } else {
            values.push(item)
        }
    }
    Ok(v)
}

// A Web tools file is separate from the server's compare-and-swap snapshot.
pub fn web_export(s: &Session, ctx: Value, exported_at: i64) -> Result<Value, String> {
    let mut v = snapshot(s, ctx, true)?;
    let mut active = Vec::new();
    let mut legacy = match v.get("legacyMeasurements") {
        Some(a) => a.as_array().ok_or("旧记录字段不是数组")?.clone(),
        None => vec![],
    };
    for key in [
        "annotations",
        "cloudAnnotations",
        "rectAnnotations",
        "obbAnnotations",
    ] {
        if v.get(key).is_none() {
            v[key] = json!([])
        }
    }
    let mut rows = v["measurements"]
        .take()
        .as_array()
        .ok_or("测量数组缺失")?
        .clone();
    for (field, kind) in [
        ("xeokitDistanceMeasurements", "distance"),
        ("xeokitAngleMeasurements", "angle"),
        ("xeokitElevationPointMeasurements", "elevation_point"),
        ("xeokitElevationDeltaMeasurements", "elevation_delta"),
    ] {
        if let Some(group) = v.as_object_mut().ok_or("文件内容无效")?.remove(field) {
            for value in group
                .as_array()
                .ok_or_else(|| format!("{field} 不是数组"))?
            {
                let mut m = value.clone();
                if !m.is_object() {
                    return Err("测量条目格式错误".into());
                }
                m["kind"] = kind.into();
                rows.push(m)
            }
        }
    }
    let mut seen = HashSet::new();
    for mut m in rows {
        let key = m["id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("测量编号缺失")?
            .to_owned();
        if !seen.insert(key.clone()) {
            return Err(format!("测量编号重复：{key}"));
        }
        if web_row(&mut m, &key, exported_at) {
            active.push(m)
        } else {
            legacy.push(m)
        }
    }
    v["measurements"] = active.into();
    v["legacyMeasurements"] = legacy.into();
    v["version"] = 7.into();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn web_roundtrip_reexport_and_legacy_scope() {
        let ctx = scope("DEMO", "/ALL", "plant");
        let mut s = Session::default();
        let a = Anchor {
            p: [0., 0., 0.],
            ..Default::default()
        };
        let b = Anchor {
            p: [500., 0., 0.],
            ..Default::default()
        };
        let row = calculate(Tool::Distance, &Settings::default(), &[a, b]).unwrap();
        s.retain(row);
        let first = web_export(&s, ctx.clone(), 300).unwrap();
        assert_eq!(validate_snapshot(&first, &ctx).unwrap().len(), 1);
        s.exchange.imported = Some(first.clone());
        let second = web_export(&s, ctx.clone(), 400).unwrap();
        assert_eq!(second["measurements"], first["measurements"]);
        let mut bad = first.clone();
        bad["measurements"][0]["target"]["worldPos"][0] = json!(0.9);
        s.exchange.imported = Some(bad);
        assert!(web_export(&s, ctx.clone(), 500).is_err());
    }

    #[test]
    fn unknown_scope_cannot_be_upgraded_by_export() {
        let ctx = scope("DEMO", "/ALL", "plant");
        let unscoped = json!({"version":7,"measurements":[{"id":"old","kind":"distance","origin":{"worldPos":[0,0,0]},"target":{"worldPos":[0,0,1]}}],"dimensionDocument":{"documentId":"other"}});
        assert!(import_records(&unscoped, &ctx, true).is_ok());
        let mut s = Session::default();
        s.exchange.imported = Some(unscoped);
        let doc = web_export(&s, ctx.clone(), 500).unwrap();
        assert!(doc.get("plantScope").is_none());
        assert_eq!(doc["dimensionDocument"]["documentId"], "other");
        assert!(validate_snapshot(&doc, &ctx).is_err());
        assert_eq!(import_records(&doc, &ctx, true).unwrap().len(), 1);
        assert_eq!(export(&s, ctx.clone()).unwrap()["measurements"], json!([]));
        s.exchange.imported.as_mut().unwrap()["plantScope"] = json!(["Other", "/ALL", "plant"]);
        assert!(web_export(&s, ctx, 500).is_err());
    }
    #[test]
    fn snapshots_round_trip_signed_z_and_preserve_extensions() {
        let a = |z| Anchor {
            p: [100., 20., z],
            ..Default::default()
        };
        let mut source =
            calculate(Tool::Delta, &Settings::default(), &[a(1500.), a(1200.)]).unwrap();
        source.id = 9;
        let m = measurement(&source, &Settings::default()).unwrap();
        assert_eq!(m["origin"]["worldPos"], json!([0.1, 0.02, 1.5]));
        let scope = scope("AMS", "/ALL", "1516");
        let raw = json!({"measurements":[m,{"id":"extension","kind":"new","extra":42}],"plantScope":scope,"annotations":[{"text":"keep"}]});
        let result = validate_snapshot(&raw, &scope).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].value, -300.);
        assert_eq!(result[0].status, Status::History);
        assert!(validate_snapshot(&raw, &json!(["other"])).is_err());
        assert!(records(&json!([m, m])).is_err());
        let mut s = Session::default();
        s.exchange.snapshot = Some(raw.clone());
        s.saved.records = result;
        let out = export(&s, scope).unwrap();
        assert_eq!(out["measurements"], raw["measurements"]);
        assert_eq!(out["annotations"], raw["annotations"]);
    }

    #[test]
    fn wire_numbers_preserve_integral_coordinates_without_weakening_revisions() {
        let mut s = Session::default();
        let row = Record::new(
            Tool::Distance,
            Method::Direct,
            vec![
                Anchor::default(),
                Anchor {
                    p: [500., 0., 0.],
                    ..Default::default()
                },
            ],
            vec![[0.; 3], [500., 0., 0.]],
            500.,
        )
        .unwrap();
        let id = s.retain(row);
        let mut raw = export(&s, scope("DEMO", "/ALL", "1516")).unwrap();
        raw["measurements"][0]["origin"]["worldPos"] = json!([0, 0, 0]);
        raw["measurements"][0]["plantUI"]["value"] = json!(500);
        s.exchange.snapshot = Some(raw);
        assert!(
            export(&s, scope("DEMO", "/ALL", "1516")).is_ok(),
            "Web JSON integer and double forms of zero must agree"
        );
        s.saved
            .records
            .iter_mut()
            .find(|r| r.id == id)
            .unwrap()
            .points[0][0] = 1.;
        assert!(export(&s, scope("DEMO", "/ALL", "1516")).is_err());
        assert!(!same_wire(
            &json!(9007199254740993_u64),
            &json!(9007199254740992_f64)
        ));
        assert!(!same_wire(&json!({"foo":null}), &json!({})));
        assert!(!same_wire(&json!(100.01), &json!(100.02)));
        assert!(!same_wire(&json!(100.01), &json!(100.0100001)));
    }

    #[test]
    fn imported_approximate_angles_remain_readable_after_restart() {
        let m = json!([{"id":"turn","kind":"angle","approximate":true,"corner":{"worldPos":[0,0,0]},"origin":{"worldPos":[1,0,0]},"target":{"worldPos":[0,1,0]}}]);
        let mut s = Session::default();
        for row in records(&m).unwrap() {
            s.retain(row);
        }
        let raw = serde_json::to_string(&s.saved).unwrap();
        let history = Saved::restore(&raw).unwrap();
        assert_eq!(history.records.len(), 1);
        assert_eq!(history.records[0].value, 90.);
        assert!(history.records[0].method.approximate());
    }
    #[test]
    fn design_coordinates_and_non_distance_readings_survive_exchange() {
        let m = json!([{"id":"local","kind":"distance","origin":{"worldPos":[10,10,10],"designWorldPos":[1,0,0]},"target":{"worldPos":[10,20,10],"designWorldPos":[1,0.5,0]}}]);
        let rows = records(&m).unwrap();
        assert_eq!(rows[0].points[0], [1000., 0., 0.]);
        assert_eq!(rows[0].value, 500.);
        let mut pipe = Record::new(
            Tool::Rows,
            Method::Gap,
            vec![
                Anchor::default(),
                Anchor {
                    p: [0., 500., 0.],
                    ..Default::default()
                },
            ],
            vec![[0.; 3], [0., 500., 0.]],
            140.,
        )
        .unwrap();
        pipe.id = 42;
        let out = measurement(&pipe, &Settings::default()).unwrap();
        let back = records(&json!([out])).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].tool, Tool::Rows);
        assert_eq!(back[0].method, Method::Gap);
        assert_eq!(back[0].value, 140.);
        assert_eq!(back[0].status, Status::History);
    }

    #[test]
    fn web_tool_files_require_scope_confirmation_and_preserve_opaque_fields() {
        let ctx = scope("DEMO", "/ALL", "1516");
        let m = json!({"id":"web-5","kind":"distance","origin":{"worldPos":[1,0,0],"entityId":"7_1"},"target":{"worldPos":[1.5,0,0],"entityId":"7_2"}});
        let mut v = json!({"version":7,"annotations":[{"id":"x"}],"legacyMeasurements":[{"future":1}],"measurements":[m.clone()]});
        assert!(validate_snapshot(&v, &ctx).is_err());
        let rows = import_records(&v, &ctx, true).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].value, 500.);
        assert_eq!(rows[0].status, Status::History);
        v["plantScope"] = json!(["NO", "/ALL", "1516"]);
        assert!(import_records(&v, &ctx, true).is_err());
        v["plantScope"] = ctx.clone();
        v["version"] = json!(88);
        assert!(import_records(&v, &ctx, true).is_err());
        v["version"] = json!(6);
        v["measurements"] = json!([]);
        v["xeokitDistanceMeasurements"] = json!([m.clone()]);
        assert_eq!(validate_snapshot(&v, &ctx).unwrap()[0].value, 500.);
        v["measurements"] = json!([m.clone()]);
        assert!(validate_snapshot(&v, &ctx).is_err());
        v["xeokitDistanceMeasurements"] = json!([]);
        v["modelContext"] = json!({"project":"OTHER"});
        assert!(import_records(&v, &ctx, true).is_err());
    }

    #[test]
    fn export_web_v7_has_durable_evidence_and_does_not_relabel_nominal_gaps() {
        let mut s = Session::default();
        let a = Anchor::named(
            crate::room_range::parse_id("7/1").unwrap(),
            [0.; 3],
            "A".into(),
        );
        let b = Anchor::named(
            crate::room_range::parse_id("7/2").unwrap(),
            [500., 0., 0.],
            "B".into(),
        );
        let c = Anchor::named(
            crate::room_range::parse_id("7/3").unwrap(),
            [0., 500., 0.],
            "C".into(),
        );
        for (kind, anchors) in [
            (Tool::Distance, vec![a.clone(), b.clone()]),
            (Tool::Angle, vec![a.clone(), b.clone(), c]),
            (Tool::Elevation, vec![a.clone()]),
            (Tool::Delta, vec![a.clone(), b.clone()]),
        ] {
            s.retain(calculate(kind, &Settings::default(), &anchors).unwrap());
        }
        s.retain(
            Record::new(
                Tool::Rows,
                Method::Gap,
                vec![a, b],
                vec![[0.; 3], [500., 0., 0.]],
                140.,
            )
            .unwrap(),
        );
        let ctx = scope("DEMO", "/ALL", "1516");
        let v = web_export(&s, ctx.clone(), 123456).unwrap();
        assert_eq!(v["version"], 7);
        let items = v["measurements"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        assert!(
            items
                .iter()
                .all(|m| m["createdAt"] == 123456 && m["provenance"]["lengthUnit"] == "m")
        );
        assert_eq!(v["legacyMeasurements"][0]["plantUI"]["value"], 140.);
        s.exchange.imported = Some(v.clone());
        let roundtrip = web_export(&s, ctx.clone(), 234567).unwrap();
        assert_eq!(roundtrip, v);
        let back = validate_snapshot(&roundtrip, &ctx).unwrap();
        assert_eq!(back.len(), 5);
        assert_eq!(back[4].value, 140.);
        assert!(s.exchange.snapshot.is_none());
        if let Ok(path) = std::env::var("PLANT_V7_TEST_OUTPUT") {
            let dest = std::path::Path::new(&path);
            assert_eq!(dest.parent(), Some(std::env::temp_dir().as_path()));
            assert_eq!(dest.file_name().unwrap(), "web-v7-fixture.json");
            let mut f = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(dest)
                .unwrap();
            serde_json::to_writer(&mut f, &v).unwrap();
        }
    }
}
