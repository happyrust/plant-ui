use super::*;

fn pair(text: &str) -> Result<[P; 2], String> {
    eng::path_points(text)?
        .try_into()
        .map_err(|_| "每根穿墙管须提供两端坐标".into())
}

// The minimum on two finite segments lies at an interior stationary point or on a boundary.
fn closest(a: &eng::Opening, b: &eng::Opening) -> (V, V) {
    let (x, y) = (V::from(a.entry), V::from(b.entry));
    let (u, v) = (V::from(a.exit) - x, V::from(b.exit) - y);
    let project = |p: V, o: V, d: V| o + d * ((p - o).dot(d) / d.length_squared()).clamp(0., 1.);
    let mut best = (x, project(x, y, v));
    let mut update = |p: V, q: V| {
        if p.distance_squared(q) < best.0.distance_squared(best.1) {
            best = (p, q)
        }
    };
    update(x + u, project(x + u, y, v));
    for q in [y, y + v] {
        update(project(q, x, u), q)
    }
    let cross = u.cross(v);
    if cross.length_squared() > 0. {
        let s = (y - x).cross(v).dot(cross) / cross.length_squared();
        let t = (y - x).cross(u).dot(cross) / cross.length_squared();
        if (0.0..=1.).contains(&s) && (0.0..=1.).contains(&t) {
            update(x + s * u, y + t * v)
        }
    }
    best
}
pub(super) fn check(spec: &Spec) -> Result<Report, String> {
    let points = pair(&spec.path)?;
    let [thick, w, h] = spec.size;
    let round = spec.shape == eng::Shape::Cylinder;
    let sleeve = round && spec.sleeve > 0.;
    let radius = spec.travel / 2. + spec.layers[0];
    let reserve = spec.layers[1] + spec.extra;
    if !spec.travel.is_finite()
        || spec.travel <= 0.
        || spec.layers.iter().any(|t| !(0.0..=1000.).contains(t))
        || !spec.extra.is_finite()
        || spec.extra < 0.
        || !spec.sleeve.is_finite()
        || spec.sleeve < 0.
        || sleeve && spec.sleeve < thick
    {
        return Err("外径、预留量或套管长度无效，套管须覆盖墙厚".into());
    }
    let cut = |pipe: [P; 2], r: f64, length: f64, wall_radius: f64| {
        eng::wall_opening(
            pipe[0],
            pipe[1],
            spec.origin,
            spec.axis,
            length,
            r,
            [w, if round { w } else { h }],
            round,
            wall_radius,
        )
    };
    let p = cut(points, radius, thick, spec.wall_radius)?;
    let mid = (V::from(p.entry) + V::from(p.exit)) * 0.5;
    let mut out = Report::default();
    if spec.wall_radius > 0. {
        out.notes.push(
            "弧墙按竖直同心圆柱两面求交，孔轴沿中心法线，余量为孔平面名义估算，不证明实体无碰撞。"
                .into(),
        );
    }
    let mut add = |label: &str, value: Option<f64>, points: Option<[P; 2]>, note: String| {
        out.lines.push(Reading {
            name: label.into(),
            value,
            points,
            note,
            risk: true,
        });
    };
    add(
        "穿越长度",
        Some(distance(p.entry, p.exit)),
        Some([p.entry, p.exit]),
        format!("设计壁厚 {thick:.2} mm，穿墙中点 {:.3?}", mid.to_array()),
    );
    for (label, pt) in [
        ("入口", p.entry),
        ("穿墙中心", mid.to_array()),
        ("出口", p.exit),
    ] {
        add(label, None, Some([pt; 2]), format!("轴线 {:.3?}", pt));
    }
    let side = |q: &eng::Opening| {
        if round {
            "径向下界"
        } else {
            let index = q
                .clearances
                .iter()
                .position(|n| *n == q.minimum)
                .unwrap_or_default();
            ["宽正侧", "宽负侧", "高正侧", "高负侧"][index]
        }
    };
    add(
        "孔壁名义余量",
        Some(p.minimum),
        None,
        format!("限制侧 {} · 含保温，各侧 {:.2?}", side(&p), p.clearances),
    );
    add(
        "扣减预留后余量",
        Some(p.minimum - reserve),
        None,
        format!("封堵及安装公差共 {reserve:.2} mm，沿孔平面各扣一次"),
    );
    if sleeve {
        match cut(points, radius, spec.sleeve, 0.) {
            Ok(full) => add(
                "套管全长余量下界",
                Some(full.minimum - reserve),
                Some([full.entry, full.exit]),
                format!(
                    "居中套管，每侧外伸 {:.2} mm，直段名义值不含弯头和附件",
                    (spec.sleeve - thick) / 2.
                ),
            ),
            Err(_) => out
                .notes
                .push("管段未覆盖套管两端，仅检查墙内区间。".into()),
        }
    }
    if !spec.peer.trim().is_empty() {
        if !spec.peer_od.is_finite()
            || spec.peer_od <= 0.
            || !(0.0..=1000.).contains(&spec.peer_layer)
        {
            return Err("共孔管外径或保温厚度无效".into());
        }
        let other = pair(&spec.peer)?;
        let r = spec.peer_od / 2. + spec.peer_layer;
        let q = cut(other, r, thick, spec.wall_radius)?;
        let inside = |q: &eng::Opening| {
            let n = V::from(spec.axis).normalize();
            let u = if n.z.abs() < 0.999 { V::Z } else { V::X }
                .cross(n)
                .normalize();
            [q.entry, q.exit].iter().all(|p| {
                let d = V::from(*p) - V::from(spec.origin);
                if round {
                    d.cross(n).length() < w / 2. - 0.05
                } else {
                    d.dot(u).abs() < w / 2. - 0.05 && d.dot(n.cross(u)).abs() < h / 2. - 0.05
                }
            })
        };
        if !inside(&p) || !inside(&q) {
            return Err("两条轴线未同时穿过同一孔洞的有限两端".into());
        }
        let (x, y) = closest(&p, &q);
        let gap = x.distance(y) - radius - r;
        let witness = (y - x)
            .try_normalize()
            .map(|d| [(x + radius * d).into(), (y - r * d).into()]);
        add(
            "共孔管间余量",
            Some(gap),
            witness,
            "墙内有限轴段最近距扣两管外半径及保温，不含套管外伸段".into(),
        );
        add(
            "共孔管至孔壁",
            Some(q.minimum - reserve),
            Some([q.entry, q.exit]),
            format!("{} · 已扣封堵及安装公差", side(&q)),
        );
    }
    let n = V::from(spec.axis).normalize();
    let up = if n.z.abs() < 0.999 { V::Z } else { V::X };
    out.poses.push(Pose {
        center_mm: spec.origin,
        axis: n.into(),
        up: up.into(),
        size_mm: [
            if sleeve { spec.sleeve } else { thick },
            w,
            if round { w } else { h },
        ],
        shape: if round { "cylinder" } else { "box" }.into(),
    });
    out.notes
        .push("手填几何试算，负余量不等于证实碰撞。圆孔按最不利偏心与斜穿长半轴估算下界。".into());
    out.json=json!({"input":spec,"entry_mm":p.entry,"exit_mm":p.exit,"gaps_mm":p.clearances,"trial":true}).to_string();
    Ok(out)
}

fn mesh_reading(
    s: &Spec,
    raw: &Value,
    a: &str,
    b: &str,
    sessions: &HashMap<String, u64>,
    layers: [f64; 2],
    against_sleeve: bool,
) -> Result<Reading, String> {
    let row = service::surface_result(
        &Query {
            tool: Tool::Pipes,
            ..Default::default()
        },
        raw,
        parse_id(a).ok_or("支管编号无效")?,
        parse_id(b).ok_or("目标编号无效")?,
        false,
    )?
    .ok_or("未取得整件网格最近点")?;
    let from_session = *sessions.get(a).ok_or("缺少来源会话")?;
    let to_session = *sessions.get(b).ok_or("缺少目标会话")?;
    if raw["target_kind"] != "any"
        || raw["model"]["source_sesno"].as_u64() != Some(from_session)
        || raw["model"]["target_sesno"].as_u64() != Some(to_session)
        || (distance(row.points[0], row.points[1]) - row.value).abs() > 0.5
            && row.method != Method::Intersection
        || !list(raw, "warnings")?.is_empty()
        || !(0.0..=0.5).contains(&num(&raw["error_bound_mm"])?)
    {
        return Err("网格版本、覆盖或误差未核实".into());
    }
    if row.method == Method::Intersection {
        return Err("整件网格相交，无有效最近点，不能推算外伸段余量".into());
    }
    let left = name(&raw["result"], "source_leaf_refno")?;
    let right = name(&raw["result"], "target_leaf_refno")?;
    if left == right || against_sleeve && right != b {
        return Err("最近点未落在指定套管或落在同一零件".into());
    }
    let from = V::from(row.points[0]);
    let to = V::from(row.points[1]);
    let place = if against_sleeve {
        let depth = (to - V::from(s.origin)).dot(V::from(s.axis).normalize());
        if depth.abs() > s.sleeve / 2. + 0.5 {
            return Err("套管侧测点超出两端范围".into());
        }
        let zone = if depth < -s.size[0] / 2. - 0.5 {
            "负向外伸段"
        } else if depth > s.size[0] / 2. + 0.5 {
            "正向外伸段"
        } else {
            "墙内或墙面附近"
        };
        format!("{zone} · 轴向 {depth:.2} mm")
    } else {
        "整支管最近点可能位于共孔之外".into()
    };
    let gap = row.value - layers[0] - layers[1];
    let points = (to - from)
        .try_normalize()
        .map(|d| [(from + d * layers[0]).into(), (to - d * layers[1]).into()]);
    Ok(Reading {
        name: format!("{a} ↔ {b}"),
        value: Some(gap),
        points,
        note: format!(
            "{place} · {left} ↔ {right} · 整件网格 {:.2} mm，手填外扩 {:.2} / {:.2} mm，未扣封堵及安装公差",
            row.value, layers[0], layers[1]
        ),
        risk: true,
    })
}

pub(super) async fn extensions(api: &Api<'_>, s: &Spec) -> Result<Report, String> {
    let mut report = check(s)?;
    let branches = eng::ids(&s.source)?;
    let targets = eng::ids(&s.target)?;
    let [fit] = targets.as_slice() else {
        return Err("请指定一个 FITT 或 SBFI 套管零件".into());
    };
    if s.shape != eng::Shape::Cylinder || s.sleeve <= 0. || s.wall_radius != 0. {
        return Err("实体分区复核需要直墙和居中圆套管".into());
    }
    if branches.len() != if s.peer.trim().is_empty() { 1 } else { 2 } || branches.contains(fit) {
        return Err("按输入管段顺序指定不同的支管，不能与套管重复".into());
    }
    let mut sessions = HashMap::new();
    let mut versions = HashMap::new();
    for id in branches.iter().chain(&targets) {
        api.check()?;
        let body = design::body(
            api.base,
            api.id,
            parse_id(id).ok_or("编号无效")?,
            false,
            false,
        )
        .await?;
        api.check()?;
        let ver = placement::verified(&body, id)?;
        let noun = field(&body, "noun")?;
        let expected = if id == fit {
            matches!(noun, "FITT" | "SBFI")
        } else {
            noun == "BRAN"
        };
        if body["unit"] != "mm" || body["source"] != "e3d-model" || !expected {
            return Err(format!("{id} 的支管或零件身份不符"));
        }
        for db in list(ver, "databases")? {
            let key = db["dbnum"].as_u64().filter(|n| *n > 0).ok_or("缺少库号")?;
            let pair = (
                db["sesno"].as_u64().ok_or("缺少会话号")?,
                field(db, "db_type")?.to_owned(),
            );
            if versions
                .insert(key, pair.clone())
                .is_some_and(|old| old != pair)
            {
                return Err("支管和套管的设计库或目录版本不一致".into());
            }
        }
        sessions.insert(id.clone(), ver["sesno"].as_u64().ok_or("缺少设计会话")?);
    }
    let mut pairs = vec![(&branches[0], fit, [s.layers[0], 0.])];
    if let [first, second] = branches.as_slice() {
        pairs.push((second, fit, [s.peer_layer, 0.]));
        pairs.push((first, second, [s.layers[0], s.peer_layer]));
    }
    let mut readings = vec![];
    let mut evidence = vec![];
    for (a, b, layers) in pairs {
        let result = api
            .get(
                "spatial/surface-clearance",
                &[
                    ("source_refno", a.clone()),
                    ("target_refno", b.clone()),
                    ("target_kind", "any".into()),
                    ("perpendicular", "false".into()),
                    ("max_distance_mm", "1000000".into()),
                ],
            )
            .await;
        api.check()?;
        let reading = result
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|raw| mesh_reading(s, raw, a, b, &sessions, layers, b == fit))
            .unwrap_or_else(|note| Reading {
                name: format!("{a} ↔ {b}"),
                value: None,
                points: None,
                note: format!("未核实：{note}"),
                risk: true,
            });
        evidence.push(json!({"source":a,"target":b,"response":result.ok(),"gap_mm":reading.value,"points_mm":reading.points,"note":reading.note}));
        readings.push(reading);
    }
    readings.sort_by(|a, b| {
        a.value
            .unwrap_or(f64::INFINITY)
            .total_cmp(&b.value.unwrap_or(f64::INFINITY))
    });
    let failed = readings.iter().filter(|r| r.value.is_none()).count();
    report.notes.push(format!("整件网格含已建模弯头和附件 · {} 对，未核实 {failed} 对。按手填墙面和套管分区，外扩仅试算，不代表施工判定。",readings.len()));
    report.lines.extend(readings);
    let mut v: Value = serde_json::from_str(&report.json).map_err(|_| "名义余量证据无效")?;
    v["mesh"] = evidence.into();
    v["sessions"] = json!(sessions);
    v["databases"] = json!(versions);
    report.json = v.to_string();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peers_are_clipped_to_wall_and_sleeve_must_cover_wall() {
        let mut s = Spec::new(Task::Opening);
        s.shape = eng::Shape::Cylinder;
        s.size = [100., 300., 300.];
        s.travel = 40.;
        s.layers = [5., 3.];
        s.extra = 2.;
        s.path = "0 0 -100;0 0 100".into();
        s.peer = "60 0 -100;60 0 100".into();
        s.peer_od = 30.;
        s.sleeve = 140.;
        let r = check(&s).unwrap();
        assert_eq!(
            r.lines
                .iter()
                .find(|r| r.name == "共孔管间余量")
                .unwrap()
                .value,
            Some(20.)
        );
        assert_eq!(
            r.lines
                .iter()
                .find(|r| r.name == "套管全长余量下界")
                .unwrap()
                .value,
            Some(120.)
        );
        s.sleeve = 90.;
        assert!(check(&s).is_err());
        s.sleeve = 140.;
        s.peer = "60 0 0;60 0 200".into();
        assert!(check(&s).is_err());
    }

    #[tokio::test]
    async fn sleeve_mesh_verifies_all_three_pairs_and_rejects_wrong_witnesses() {
        let mut s = Spec::new(Task::Opening);
        s.shape = eng::Shape::Cylinder;
        s.size = [1300., 300., 300.];
        s.travel = 40.;
        s.layers = [10., 3.];
        s.extra = 2.;
        s.path = "0 0 -900;0 0 900".into();
        s.peer = "80 0 -900;80 0 900".into();
        s.peer_od = 30.;
        s.peer_layer = 10.;
        s.sleeve = 1600.;
        s.source = "7/1,7/2".into();
        s.target = "8/3".into();
        s.read_design = true;
        let (base, server) = crate::measurement::http_tests::server(6, |request| {
            let url = url::Url::parse(&format!(
                "http://localhost{}",
                request.split_whitespace().nth(1).unwrap()
            ))
            .unwrap();
            let q = url.query_pairs().collect::<HashMap<_, _>>();
            if url.path().ends_with("/element/ptset") {
                let body: Value =
                    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
                let id = body["refno"].as_str().unwrap().replace('_', "/");
                let (db, ses, noun) = if id == "8/3" {
                    (8, 722, "FITT")
                } else {
                    (7, 74, "BRAN")
                };
                return json!({"source":"e3d-model","refno":id,"noun":noun,"unit":"mm","dbnum":db,"source_version":{"dbnum":db,"sesno":ses,"databases":[{"dbnum":db,"sesno":ses,"db_type":"DESI"}]}});
            }
            assert!(url.path().ends_with("/surface-clearance"));
            let a = &q["source_refno"];
            let b = &q["target_refno"];
            let sleeve = b == "8/3";
            let z = if a == "7/1" { 780. } else { -780. };
            json!({"success":true,"unit":"mm","method":"surface_to_surface","accuracy_class":"exact-surface","target_kind":"any","error_bound_mm":0.05,"warnings":[],
            "source":{"refno":a},"target":{"refno":b},"model":{"source_sesno":74,"target_sesno":if sleeve{722}else{74}},
            "result":{"source_leaf_refno":if a=="7/1"{"7/10"}else{"7/20"},"target_leaf_refno":if sleeve{"8/3"}else{"7/20"},"source_point":[0,0,z],"target_point":[0,30,z],"distance_mm":30,"intersects":false,"witness":"closest-points"}})
        });
        let id = Identity::default();
        let stop = AtomicBool::new(false);
        let report = super::super::run(&base, &id, &s, &stop).await.unwrap();
        let mut rows: Vec<_> = report
            .lines
            .iter()
            .filter(|r| r.name.contains('↔'))
            .collect();
        rows.sort_by(|a, b| a.value.partial_cmp(&b.value).unwrap());
        assert_eq!(
            rows.iter().map(|r| r.value).collect::<Vec<_>>(),
            [Some(10.), Some(20.), Some(20.)]
        );
        server.join().unwrap();
        assert!(rows.iter().all(|r| r.risk));
        assert!(report.csv().contains("正向外伸段") && report.html("复核").contains("负向外伸段"));
        assert!(rows[0].note.contains("共孔之外"));
        assert_eq!(
            distance(rows[0].points.unwrap()[0], rows[0].points.unwrap()[1]),
            10.
        );
        let v: Value = serde_json::from_str(&report.json).unwrap();
        assert_eq!(v["mesh"].as_array().unwrap().len(), 3);
        let raw = &v["mesh"][0]["response"];
        let sessions = HashMap::from([("7/1".to_string(), 74), ("8/3".to_string(), 722)]);
        for (pointer, value) in [
            ("/model/target_sesno", json!(721)),
            ("/result/target_leaf_refno", json!("8/4")),
            ("/result/source_leaf_refno", json!("8/3")),
            ("/error_bound_mm", json!(0.51)),
            ("/warnings", json!(["truncated"])),
            ("/result/target_point", json!([0, 30, 840])),
            ("/result/intersects", json!(true)),
        ] {
            let mut wrong = raw.clone();
            *wrong.pointer_mut(pointer).unwrap() = value;
            if pointer == "/result/target_point" {
                wrong["result"]["source_point"] = json!([0, 0, 840]);
            }
            if pointer == "/result/intersects" {
                wrong["result"]["distance_mm"] = json!(0);
            }
            assert!(
                mesh_reading(&s, &wrong, "7/1", "8/3", &sessions, [10., 0.], true).is_err(),
                "{pointer}"
            );
        }
        s.target = "7/1".into();
        assert!(super::super::run(&base, &id, &s, &stop).await.is_err());
    }
}
