//! Read-only design geometry. PTSET positions are local. PLINE, SPINE and
//! tube endpoints already use engineering coordinates.
use super::*;
use crate::{model_update_api as api, spatial_api::Identity};
use glam::{DMat4, DVec3 as V};
use plant_ui::measurement::{DesignData, Feature, Frame, Geometry, P, Source, distance, valid};
use serde_json::{Value, json};
use std::time::Duration;

fn triple(v: &Value) -> Option<P> {
    let p = if v.is_array() {
        [v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?]
    } else {
        [v["x"].as_f64()?, v["y"].as_f64()?, v["z"].as_f64()?]
    };
    valid(p).then_some(p)
}
fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn id_of(v: &Value) -> Option<RefU64> {
    parse_id(v["refno"].as_str()?)
}
fn matrix(v: &Value) -> Option<DMat4> {
    let a: [f64; 16] = serde_json::from_value(v["world_transform"].clone()).ok()?;
    let m = DMat4::from_cols_array(&a);
    (m.is_finite() && m.w_axis.w == 1. && m.determinant().abs() > 1e-12).then_some(m)
}
fn version(data: &mut DesignData, body: &Value) {
    let v = &body["source_version"];
    for item in std::iter::once(v).chain(list(v, "databases")) {
        if let (Some(db), Some(no)) = (item["dbnum"].as_u64(), item["sesno"].as_i64()) {
            let pair = (db as u32, no);
            if !data.versions.contains(&pair) {
                data.versions.push(pair)
            }
        }
    }
}

fn element_arc(
    noun: &str,
    corner: P,
    ends: [Option<P>; 3],
    radius: Option<f64>,
) -> Option<Geometry> {
    let [a, b, h] = ends;
    let (a, b, o) = (V::from(a?), V::from(b?), V::from(corner));
    let (center, rim, normal) = match noun {
        "CTOR" | "RTOR" | "CTORUS" | "RTORUS" => {
            let (x, y) = (V::from(h?) - a, b - a);
            let n = x.cross(y);
            if n.length() <= 1e-6 * x.length() * y.length() {
                return None;
            }
            let delta = (y.cross(n) * x.length_squared() + n.cross(x) * y.length_squared())
                / (2. * n.length_squared());
            (a + delta, a, n.try_normalize()?)
        }
        "ELBO" | "ELBOW" | "BEND" => {
            let r = radius.filter(|r| r.is_finite() && *r > 0.)?;
            let (x, y) = ((a - o).try_normalize()?, (b - o).try_normalize()?);
            let cross = x.cross(y);
            let sin = cross.length();
            if sin <= 1e-6 {
                return None;
            }
            let t = r / (sin.atan2(x.dot(y)) * 0.5).tan();
            (o + (x + y) * (r / sin), o + x * t, cross / sin)
        }
        _ => return None,
    };
    let arc = Geometry::Arc {
        center: center.into(),
        rim: rim.into(),
        normal: normal.into(),
    };
    arc.valid().then_some(arc)
}
async fn bend_radius(base: &str, identity: &Identity, id: RefU64, noun: &str) -> Option<f64> {
    async fn attr(base: &str, identity: &Identity, id: RefU64, name: &str) -> Option<String> {
        let rows = api::element_attributes(
            base,
            id,
            &identity.project,
            &identity.mdb,
            &identity.namespace,
        )
        .await
        .ok()?;
        let mut values = rows
            .into_iter()
            .filter(|r| r.name.eq_ignore_ascii_case(name));
        let value = values.next()?.value;
        values.next().is_none().then_some(value)
    }
    fn reference(s: &str) -> Option<RefU64> {
        parse_id(s.trim().trim_start_matches("pe:").trim_start_matches('='))
    }
    let radius = match noun {
        "BEND" => attr(base, identity, id, "RADI")
            .await?
            .trim()
            .trim_end_matches("mm")
            .trim()
            .parse::<f64>()
            .ok()?,
        "ELBO" | "ELBOW" => {
            let spec = reference(&attr(base, identity, id, "SPRE").await?)?;
            let cat = reference(&attr(base, identity, spec, "CATR").await?)?;
            let raw = attr(base, identity, cat, "PARA").await?;
            let text = raw.trim().trim_matches(['[', ']', '(', ')']);
            let value = if text.contains(',') {
                text.split(',').nth(1)?
            } else {
                text.split_whitespace().nth(1)?
            };
            value.trim().parse::<f64>().ok()?
        }
        _ => return None,
    };
    (radius.is_finite() && radius > 0.).then_some(radius)
}

fn catalogue(
    v: &Value,
    data: &mut DesignData,
    primary: bool,
    radius: Option<f64>,
) -> Result<(), String> {
    let id = id_of(v).ok_or("连接点缺少构件号")?;
    if v["unit"] != "mm" {
        return Err("连接点坐标单位错误".into());
    }
    let m = matrix(v).ok_or("构件缺少有效的放置矩阵")?;
    let noun = v["noun"].as_str().unwrap_or("");
    let origin = m.w_axis.truncate().to_array();
    if primary {
        data.frame = Frame::from_matrix(
            format!("{noun} {}", id.to_slash_string()),
            &m.to_cols_array(),
            noun == "GENSEC",
        )
        .ok();
        if noun == "BRAN" {
            data.branch = Some(id)
        }
    }
    let mut ends = [None; 3];
    for p in list(v, "points") {
        let (Some(pt), Some(number)) = (triple(&p["pt"]), p["number"].as_i64()) else {
            continue;
        };
        let world = m.transform_point3(pt.into()).to_array();
        if !valid(world) {
            continue;
        }
        if (1..=3).contains(&number) {
            ends[(number - 1) as usize] = Some(world)
        }
        data.features.push(Feature {
            owner: Some(id),
            source: Source::Connection,
            p: world,
            direction: triple(&p["dir"])
                .and_then(|d| m.transform_vector3(d.into()).try_normalize())
                .map(Into::into),
            label: format!("{noun} 连接点 P{number}"),
            ..Default::default()
        })
    }
    if primary {
        let mut geom = Geometry::Point;
        if let [Some(a), Some(b), _] = ends
            && distance(a, b) > 1e-9
        {
            if matches!(
                noun,
                "CYLI"
                    | "NCYL"
                    | "SLCY"
                    | "NSLC"
                    | "DISH"
                    | "NDIS"
                    | "CONE"
                    | "NCON"
                    | "SNOU"
                    | "NSNO"
                    | "NOZZ"
                    | "PYRA"
                    | "NPYR"
            ) {
                geom = Geometry::Line(a, b)
            }
            if let Some(arc) = element_arc(noun, origin, ends, radius) {
                geom = arc;
            }
        }
        data.features.push(Feature {
            owner: Some(id),
            source: Source::Origin,
            p: origin,
            geom,
            label: format!("{noun} 原点"),
            ..Default::default()
        });
    }
    Ok(())
}
fn parse_ptset(id: RefU64, v: &Value, radius: Option<f64>) -> Result<DesignData, String> {
    if id_of(v) != Some(id) {
        return Err("连接点响应与所选构件不符".into());
    }
    let mut data = DesignData::default();
    version(&mut data, v);
    catalogue(v, &mut data, true, radius)?;
    for member in list(v, "members") {
        if catalogue(member, &mut data, false, None).is_err() {
            data.note = "部分成员缺少连接点或变换矩阵".into()
        }
    }
    let tubes = &v["tubi_endpoints"];
    data.branch = tubes["branch_refno"]
        .as_str()
        .and_then(parse_id)
        .or(data.branch);
    let mut axes: std::collections::BTreeMap<&str, [Option<P>; 2]> = Default::default();
    let mut duplicate = HashSet::new();
    for end in list(tubes, "endpoints") {
        if let Some((segment, slot)) = end["point_id"].as_str().and_then(|s| s.rsplit_once(':'))
            && segment.contains('~')
            && matches!(slot, "LEAVE" | "ARRIVE")
        {
            let segment = segment.strip_prefix("TUBI:").unwrap_or(segment);
            let point = &mut axes.entry(segment).or_default()[usize::from(slot == "LEAVE")];
            if point.is_some()
                || end["instance_refno"]
                    .as_str()
                    .is_some_and(|name| name != segment)
            {
                duplicate.insert(segment);
            }
            *point = triple(&end["position"]);
        }
        if let Some(p) = triple(&end["position"]) {
            data.features.push(Feature {
                source: Source::Key,
                p,
                label: end["point_id"].as_str().unwrap_or("直段端点").to_owned(),
                direction: triple(&end["direction"]),
                ..Default::default()
            });
        }
    }
    for (name, pair) in axes {
        if let [Some(a), Some(b)] = pair
            && !duplicate.contains(name)
            && distance(a, b) > 0.001
        {
            data.features.push(Feature::line(
                Source::Axis,
                format!("设计直段轴线 {name}"),
                a,
                b,
            ));
        }
    }
    Ok(data)
}
fn plines(id: RefU64, v: &Value, data: &mut DesignData) -> Result<(), String> {
    if id_of(v) != Some(id) || v["unit"] != "mm" {
        return Err("型材线的单位或构件身份不匹配".into());
    }
    version(data, v);
    let splits: Vec<_> = list(v, "snap_points")
        .iter()
        .filter_map(|p| {
            Some((
                match p["kind"].as_str()? {
                    "fitting" => 0,
                    "joint" => 1,
                    "node" => 2,
                    _ => return None,
                },
                triple(&p["position"])?,
            ))
        })
        .collect();
    let mut samples = vec![];
    for line in list(v, "plines") {
        let (Some(a), Some(b)) = (triple(&line["start"]), triple(&line["end"])) else {
            continue;
        };
        let mut f = Feature::line(
            Source::Pline,
            format!("型材线 {}", line["key"].as_str().unwrap_or("")),
            a,
            b,
        );
        f.splits = splits.clone();
        f.cut = Some([
            triple(&line["start_cut"]).unwrap_or(a),
            triple(&line["end_cut"]).unwrap_or(b),
        ]);
        data.features.push(f);
        if let (Some(x), Some(y), Some(dir)) = (
            line["offset"][0].as_f64(),
            line["offset"][1].as_f64(),
            triple(&line["dir"]),
        ) {
            samples.push(([x, y], a, dir))
        }
    }
    if let Some(frame) = &mut data.frame
        && frame.gensec
    {
        frame.fit_section(&samples)
    }
    for vertex in list(&v["spine"], "vertices") {
        if let Some(p) = triple(&vertex["position"]) {
            data.features.push(Feature {
                source: Source::Key,
                p,
                label: "路径拐点".into(),
                ..Default::default()
            })
        }
    }
    for arc in list(&v["spine"], "arcs") {
        if let (Some(center), Some(rim), Some(normal)) = (
            triple(&arc["center"]),
            triple(&arc["rim"]),
            triple(&arc["normal"]),
        ) {
            data.features.push(Feature {
                source: Source::Key,
                p: rim,
                label: "路径圆弧".into(),
                geom: Geometry::Arc {
                    center,
                    rim,
                    normal,
                },
                ..Default::default()
            })
        }
    }
    Ok(())
}
fn parse_pos(s: &str) -> Option<P> {
    let mut t = s
        .to_ascii_uppercase()
        .replace("MM", " ")
        .replace([',', '(', ')', '[', ']'], " ");
    for ch in ['N', 'S', 'W', 'U', 'D'] {
        t = t.replace(ch, &format!(" {ch} "))
    }
    let mut p = [0.; 3];
    let mut used = [false; 3];
    let mut axis = None;
    let mut pos = 0;
    let mut consume = |token: &str, dir: Option<char>| -> Option<()> {
        let value = token.parse::<f64>().ok()?;
        let (i, sign) = match dir {
            Some('E') => (0, 1.),
            Some('W') => (0, -1.),
            Some('N') => (1, 1.),
            Some('S') => (1, -1.),
            Some('U') => (2, 1.),
            Some('D') => (2, -1.),
            _ => (pos, 1.),
        };
        if i > 2 || used[i] || !value.is_finite() {
            return None;
        }
        used[i] = true;
        p[i] = value * sign;
        pos += 1;
        Some(())
    };
    for token in t.split_whitespace() {
        if token.len() == 1 && "ENUSWD".contains(token) {
            axis = token.chars().next();
            continue;
        }
        if let Some(v) = token.strip_prefix('E') {
            consume(v, Some('E'))?
        } else {
            consume(token, axis.take())?
        }
    }
    (used == [true; 3]).then_some(p)
}
pub(super) async fn body(
    base: &str,
    identity: &Identity,
    id: RefU64,
    pline: bool,
    members: bool,
) -> Result<Value, String> {
    let mut req = json!({"refno":id.to_slash_string()});
    if !pline {
        req["include_members"] = json!(members);
        req["include_tubi_endpoints"] = json!(true)
    }
    for (k, v) in [
        ("project", &identity.project),
        ("mdb", &identity.mdb),
        ("namespace", &identity.namespace),
    ] {
        if !v.is_empty() {
            req[k] = json!(v)
        }
    }
    let path = if pline {
        "/api/v1/element/plines"
    } else {
        "/api/v1/element/ptset"
    };
    api::post(base, path, req.to_string(), Duration::from_secs(20))
        .await
        .map_err(|e| format!("设计捕捉读取失败，请核对模型服务版本或切换自由表面。{e:#}"))
}
async fn design_points(
    base: &str,
    identity: &Identity,
    host: RefU64,
    m: Option<DMat4>,
    out: &mut Vec<Feature>,
) -> anyhow::Result<()> {
    let children = api::tree_children(base, host).await?;
    for dpse in children.into_iter().filter(|n| n.noun == "DPSE") {
        let m = match m {
            Some(m) => m,
            None => matrix(
                &body(base, identity, host, false, false)
                    .await
                    .map_err(anyhow::Error::msg)?,
            )
            .ok_or_else(|| anyhow::anyhow!("缺少设计点变换"))?,
        };
        for item in api::tree_children(base, dpse.refno.refno())
            .await?
            .into_iter()
            .filter(|n| matches!(n.noun.as_str(), "DPCA" | "DPCY"))
        {
            let attrs = api::element_attributes(
                base,
                item.refno.refno(),
                &identity.project,
                &identity.mdb,
                &identity.namespace,
            )
            .await?;
            let attr = |name: &str| {
                attrs
                    .iter()
                    .find(|v| v.name.eq_ignore_ascii_case(name))
                    .map(|v| v.value.as_str())
            };
            let (Some(number), Some(pos)) = (attr("NUMB"), attr("POS").and_then(parse_pos)) else {
                continue;
            };
            let [x, y, z] = attr("ORI")
                .and_then(parse_pos)
                .unwrap_or([0.; 3])
                .map(f64::to_radians);
            let dir = glam::DQuat::from_euler(glam::EulerRot::ZYX, z, y, x) * V::Z;
            out.push(Feature {
                source: Source::Design,
                owner: Some(host),
                label: format!("设计点 D{number}"),
                p: m.transform_point3(pos.into()).into(),
                direction: m.transform_vector3(dir).try_normalize().map(Into::into),
                ..Default::default()
            })
        }
    }
    Ok(())
}
pub(super) async fn resolve(
    base: &str,
    identity: &Identity,
    id: RefU64,
    owner: bool,
    with_points: bool,
) -> Result<DesignData, String> {
    let ancestors = if owner || with_points {
        api::tree_ancestors(base, id).await.unwrap_or_default()
    } else {
        vec![]
    };
    let parent = ancestors
        .iter()
        .copied()
        .filter(|&r| r != id)
        .collect::<Vec<_>>();
    let requested = if owner {
        parent.first().copied().ok_or("未找到上级构件")?
    } else {
        id
    };
    let raw = body(base, identity, requested, false, with_points).await?;
    let noun = raw["noun"].as_str().unwrap_or("");
    let radius = if with_points {
        bend_radius(base, identity, requested, noun).await
    } else {
        None
    };
    let mut data = parse_ptset(requested, &raw, radius)?;
    if with_points
        && matches!(
            noun,
            "ELBO" | "ELBOW" | "BEND" | "RTOR" | "CTOR" | "RTORUS" | "CTORUS"
        )
        && !data
            .features
            .iter()
            .any(|f| matches!(f.geom, Geometry::Arc { .. }))
    {
        data.note = "缺少可核实的弧半径或连接点，不能用元素弧求交".into();
    }
    data.owner = parent.first().copied();
    if matches!(raw["noun"].as_str(), Some("SCTN" | "GENSEC")) {
        if let Err(e) = body(base, identity, requested, true, false)
            .await
            .and_then(|v| plines(requested, &v, &mut data))
        {
            data.note = e;
        }
    }
    if with_points {
        if design_points(base, identity, requested, matrix(&raw), &mut data.features)
            .await
            .is_err()
        {
            data.note.push_str(" 部分设计点不可用")
        }
        for host in parent {
            let Ok(v) = body(base, identity, host, false, false).await else {
                continue;
            };
            if matches!(
                v["noun"].as_str(),
                Some(
                    "ZONE"
                        | "SITE"
                        | "WORL"
                        | "TPWL"
                        | "TMAR"
                        | "GPWL"
                        | "GPSET"
                        | "REGI"
                        | "REGION"
                        | "DB"
                )
            ) {
                break;
            }
            if v["noun"] == "BRAN" {
                data.branch = Some(host)
            }
            if design_points(base, identity, host, matrix(&v), &mut data.features)
                .await
                .is_err()
            {
                data.note.push_str(" 上级设计点不可用")
            }
        }
    }
    Ok(data)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn element_arc_requires_catalogue_radius_or_three_torus_points() {
        let points = [Some([10., 0., 0.]), Some([0., 12., 0.]), None];
        assert!(element_arc("ELBO", [0.; 3], points, None).is_none());
        let Geometry::Arc { center, rim, .. } =
            element_arc("ELBO", [0.; 3], points, Some(4.)).unwrap()
        else {
            panic!()
        };
        assert!(distance(center, [4., 4., 0.]) < 1e-9);
        assert!(distance(rim, [4., 0., 0.]) < 1e-9);
        let Geometry::Arc { center, rim, .. } = element_arc(
            "RTOR",
            [9.; 3],
            [Some([2., 0., 0.]), Some([-2., 0., 0.]), Some([0., 2., 0.])],
            None,
        )
        .unwrap() else {
            panic!()
        };
        assert!(distance(center, [0.; 3]) < 1e-9);
        assert!((distance(center, rim) - 2.).abs() < 1e-9);
        assert!(element_arc("CTOR", [0.; 3], points, None).is_none());
    }

    #[test]
    fn ptset_uses_world_transform_once_and_plines_are_world() {
        let id = RefU64::from_two_nums(2, 3);
        let v = json!({"refno":"2/3","noun":"GENSEC","unit":"mm","world_transform":[0,1,0,0,-1,0,0,0,0,0,1,0,10,20,30,1],"points":[{"pt":[1,2,3],"dir":[1,0,0],"number":1}],
            "tubi_endpoints":{"endpoints":[{"position":[2,3,4],"direction":[0,0,1]}]}});
        let mut data = parse_ptset(id, &v, None).unwrap();
        assert_eq!(data.features[0].p, [8., 21., 33.]);
        assert_eq!(data.features[0].direction, Some([0., 1., 0.]));
        assert_eq!(data.features.last().unwrap().p, [2., 3., 4.]);
        let v = json!({"refno":"2_3","unit":"mm","plines":[{"start":[1,1,0],"end":[1,1,100],"key":"NA","start_cut":[1,1,3]}]});
        plines(id, &v, &mut data).unwrap();
        assert_eq!(data.features.last().unwrap().cut.unwrap()[0], [1., 1., 3.]);
        assert!(plines(RefU64(1), &v, &mut data).is_err());
    }
    #[test]
    fn positions_accept_axes_and_numeric_storage() {
        assert_eq!(parse_pos("W 20mm S 3mm U 12mm"), Some([-20., -3., 12.]));
        assert_eq!(parse_pos("1.1, 2, -1e-5"), Some([1.1, 2., -1e-5]));
        assert!(parse_pos("E 2 W 1 U 3").is_none());
    }

    #[test]
    fn tubi_endpoints_match_real_segment_without_borrowing_an_adjacent_axis() {
        let id = parse_id("7/1").unwrap();
        let v = json!({"refno":"7/1","noun":"BRAN","unit":"mm","world_transform":DMat4::IDENTITY.to_cols_array(),"points":[],
        "tubi_endpoints":{"branch_refno":"7/1","endpoints":[
            {"point_id":"TUBI:Head~7_2:ARRIVE","instance_refno":"Head~7_2","position":[0,0,0]},
            {"point_id":"TUBI:Head~7_2:LEAVE","instance_refno":"Head~7_2","position":[500,0,0]},
            {"point_id":"TUBI:7_2~Tail:LEAVE","instance_refno":"7_2~Tail","position":[500,500,0]}
        ]}});
        let data = parse_ptset(id, &v, None).unwrap();
        let mut ray = Ray {
            origin: [250., 0., 20.],
            direction: [0., 0., -1.],
            hits: vec![Hit {
                id,
                segment: Some(plant_ui::TubeSegment {
                    from: "Head".into(),
                    to: "7_2".into(),
                    ordinal: 0,
                }),
                p: [250., 0., 0.],
                ..Default::default()
            }],
            ..Default::default()
        };
        let cache = HashMap::from([(id, data)]);
        let mut snaps = SnapSettings::default();
        snaps.enabled.fill(false);
        snaps.enabled[Source::Axis as usize] = true;
        snaps.method = PickMethod::Midpoint;
        let picked = ray.candidates(&snaps, &cache, &[], 0, |_| Some(0.));
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].anchor.p, [250., 0., 0.]);
        ray.hits[0].segment.as_mut().unwrap().to = "7_3".into();
        assert!(
            ray.candidates(&snaps, &cache, &[], 0, |_| Some(0.))
                .is_empty()
        );
    }
}
