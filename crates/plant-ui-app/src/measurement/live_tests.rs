//! 只读联调。仅手动指定 AMS 服务时运行，无需生成、重建或清理模型。
use super::*;
use serde_json::Value;
use std::time::Duration;

fn target(id: &str, noun: &str) -> Anchor {
    Anchor::named(parse_id(id).unwrap(), [0.; 3], noun.into())
}

async fn compute(base: &str, identity: &Identity, q: Query) -> Output {
    let out = service::compute(base, identity, q, &AtomicBool::new(false), |_, _| {})
        .await
        .unwrap();
    assert!(!out.records.is_empty(), "{:?}", out.warnings);
    out
}

#[tokio::test]
#[ignore = "requires PLANT_SPATIAL_TEST_BASE and AvevaMarineSample"]
async fn measurement_live_ams() {
    let (base, identity) = ams().await;
    let base = base.as_str();
    let source = target("24381/145018", "BRAN");
    let branch = source.id().unwrap();
    let design = design::resolve(base, &identity, branch, false, true)
        .await
        .unwrap();
    assert_eq!(design.branch, Some(branch));
    let elbow = parse_id("24381/145019").unwrap();
    for (number, name) in [
        (1, "Head~24381_145019:LEAVE"),
        (2, "24381_145019~24381_145021:ARRIVE"),
    ] {
        let point = design
            .features
            .iter()
            .find(|f| {
                f.source == Source::Connection
                    && f.owner == Some(elbow)
                    && f.label.ends_with(&format!("P{number}"))
            })
            .unwrap();
        let end = design
            .features
            .iter()
            .find(|f| f.source == Source::Key && f.label.ends_with(name))
            .unwrap();
        assert!(distance(point.p, end.p) < 0.01, "{point:?} {end:?}");
    }
    let section = design::resolve(base, &identity, parse_id("23406/14").unwrap(), false, false)
        .await
        .unwrap();
    let frame = section.frame.unwrap();
    assert!(frame.gensec && frame.section.is_some());
    let lines: Vec<_> = section
        .features
        .iter()
        .filter(|f| f.source == Source::Pline)
        .collect();
    assert!(!lines.is_empty(), "{}", section.note);
    for f in &lines {
        let Geometry::Line(a, b) = f.geom else {
            panic!("型材线缺失")
        };
        let [x, y, z] = frame.offsets(a, b);
        assert!(x < 0.01 && y < 0.01 && (z - distance(a, b)).abs() < 0.01);
    }
    let other = target("24381/144924", "BRAN");
    let mut picked = vec![source.clone(), other.clone()];
    picked[0].segment = Some(plant_ui::TubeSegment {
        from: "24381_145018".into(),
        to: "24381_145019".into(),
        ordinal: 0,
    });
    picked[1].segment = Some(plant_ui::TubeSegment {
        from: "24381_144925".into(),
        to: "24381_144928".into(),
        ordinal: 0,
    });
    let centers = compute(
        base,
        &identity,
        Query {
            tool: Tool::Centers,
            targets: picked,
            ..Default::default()
        },
    )
    .await;
    for r in &centers.records {
        assert_eq!(r.method, Method::Center);
        assert!(r.versions.iter().all(|&(db, _)| db == 7997));
        assert!((r.value - distance(r.points[0], r.points[1])).abs() < 0.001);
        assert_eq!(r.inputs[0].id(), source.id());
        assert_eq!(r.inputs[1].id(), other.id());
        for (anchor, p) in r.inputs.iter().zip(&r.points) {
            let Geometry::Line(a, b) = anchor.geom else {
                panic!("中心距缺少轴线")
            };
            assert!((distance(a, *p) + distance(*p, b) - distance(a, b)).abs() < 0.001);
        }
    }
    let values: Vec<_> = centers.records.iter().map(|r| r.value).collect();
    println!("AMS PLINE={} centers={values:?}", lines.len());
    // 同一版本下与 PLANT3D WEB 的 buildStraightRuns / findParallelRunPairs 对拍。
    if centers
        .records
        .iter()
        .all(|r| r.versions == [(7997, 74), (7997, 74)])
    {
        let expected = [
            1583.69755, 1919.70102, 1920.01072, 1979.72759, 2718.96288, 6829.22754,
        ];
        assert_eq!(values.len(), expected.len());
        for (d, web) in values.iter().zip(expected) {
            assert!((d - web).abs() < 0.01, "中心距 {d} 与参考端 {web} 不一致");
        }
    }
    let pipe = compute(
        base,
        &identity,
        Query {
            tool: Tool::Pipes,
            targets: vec![source.clone(), other],
            range: 5000.,
            ..Default::default()
        },
    )
    .await;
    let wall = compute(
        base,
        &identity,
        Query {
            tool: Tool::Wall,
            targets: vec![source.clone(), target("17496/106430", "STWALL")],
            ..Default::default()
        },
    )
    .await;
    let wall = &wall.records[0];
    assert!(wall.versions.iter().any(|&(db, _)| db == 7997));
    assert!(wall.versions.iter().any(|&(db, _)| db == 1112));
    if wall.versions == [(7997, 74), (1112, 722)] {
        assert_eq!(wall.method, Method::Intersection);
        assert_eq!(wall.value, 0.);
    }
    let structure = Query {
        tool: Tool::Structure,
        mode: Mode::Whole,
        targets: vec![source],
        range: 5000.,
        category: "column".into(),
        ..Default::default()
    };
    let candidates = compute(base, &identity, structure.clone()).await;
    let candidate = candidates
        .records
        .iter()
        .find(|r| r.inputs[1].id() == parse_id("24381/67345"))
        .expect("未找到 AMS 样本柱");
    assert_eq!(candidate.method, Method::Bounds);
    let refined = compute(
        base,
        &identity,
        Query {
            refine: vec![candidate.clone()],
            ..structure.clone()
        },
    )
    .await;
    let exact = &refined.records[0];
    for r in [&pipe.records[0], exact] {
        assert_eq!(r.method, Method::Surface, "{:?}", refined.warnings);
        assert!(r.value > 0.);
        assert!((r.value - distance(r.points[0], r.points[1])).abs() < 0.01);
        for p in &r.inputs {
            let [x, y, z] = p.p;
            let url = format!(
                "/api/v1/spatial/point-to-surface{}&target_refno={}&x={x}&y={y}&z={z}",
                crate::spatial_api::query_string(&identity.query()),
                model_update_api::urlencode(&p.refno)
            );
            let check: Value =
                model_update_api::get_with_timeout(base, &url, Duration::from_secs(30))
                    .await
                    .unwrap();
            assert_eq!(check["success"], true);
            assert_eq!(check["unit"], "mm");
            assert_eq!(check["target"]["refno"].as_str().and_then(parse_id), p.id());
            assert!((0.0..0.01).contains(&check["result"]["distance_mm"].as_f64().unwrap()));
        }
    }
    let review = compute(
        base,
        &identity,
        Query {
            refine: vec![candidate.clone()],
            insulation: 2,
            thickness: [12., 0.],
            ..structure
        },
    )
    .await;
    assert_eq!(
        review.records[0].method,
        Method::Insulation,
        "{:?}",
        review.warnings
    );
    assert!((review.records[0].value + 12. - exact.value).abs() < 0.01);
    println!(
        "AMS pipe={} wall={:?}/{} column={} -> {} review={}",
        pipe.records[0].value,
        wall.method,
        wall.value,
        candidate.value,
        exact.value,
        review.records[0].value
    );
}

async fn scene_branches(base: &str, identity: &Identity, ids: &[&str]) -> Vec<Anchor> {
    let mut inputs = Vec::new();
    for id in ids {
        let body = serde_json::json!({"project":identity.project,"namespace":identity.namespace,"mdb":identity.mdb,"generation_root":id,"limit":1000});
        let m: Value = model_update_api::post(
            base,
            "/api/v1/model/records",
            body.to_string(),
            Duration::from_secs(30),
        )
        .await
        .unwrap();
        assert_eq!(m["complete"], true);
        assert_eq!(m["truncated"], false);
        let before = inputs.len();
        for item in m["items"].as_array().unwrap() {
            if let Some(t) = item.get("tube").filter(|t| t.is_object()) {
                let mut anchor = target(id, "BRAN");
                anchor.segment = Some(plant_ui::TubeSegment {
                    from: t["from"].as_str().unwrap().into(),
                    to: t["to"].as_str().unwrap().into(),
                    ordinal: u32::try_from(t["ordinal"].as_u64().unwrap()).unwrap(),
                });
                inputs.push(anchor);
            }
        }
        assert!(inputs.len() > before, "{id} 未加载到直管段");
    }
    inputs
}

async fn ams() -> (String, Identity) {
    let base = std::env::var("PLANT_SPATIAL_TEST_BASE").unwrap();
    let base = base.trim_end_matches('/').to_owned();
    let h = model_update_api::service_health(&base).await.unwrap();
    assert_eq!(h.project, "AvevaMarineSample");
    (
        base,
        Identity {
            project: h.project,
            mdb: h.mdb.unwrap(),
            namespace: h.namespace.unwrap(),
        },
    )
}

#[tokio::test]
#[ignore = "需要 PLANT_SPATIAL_TEST_BASE 指向已生成排管样本的 AMS 项目"]
async fn measurement_rows_live_ams() {
    let (base, identity) = ams().await;
    let groups = [
        (
            &["24383/66551", "24383/66735", "24383/66741", "24383/66534"][..],
            (7999, 88),
            &[286., 303., 190.][..],
        ),
        (
            &["24381/106191", "24381/106285", "24381/106326"][..],
            (7997, 74),
            &[80.47627, 806.30092][..],
        ),
        (
            &["24381/146830", "24381/146810"][..],
            (7997, 74),
            &[187.04012, 185.81587, 184.49447][..],
        ),
    ];
    for (ids, version, expected) in groups {
        let scene = ids.len() > 2;
        let targets = if scene {
            scene_branches(&base, &identity, ids).await
        } else {
            ids.iter().map(|id| target(id, "BRAN")).collect()
        };
        let q = Query {
            tool: Tool::Rows,
            mode: Mode::Row,
            targets,
            use_scene: scene,
            row_metric: 2,
            ..Default::default()
        };
        let out = compute(&base, &identity, q.clone()).await;
        assert_eq!(out.records.len() % 2, 0);
        let same_version = out.records.iter().all(|r| r.versions == [version, version]);
        if same_version {
            assert_eq!(out.records.len(), expected.len() * 2);
        }
        for (i, pair) in out.records.chunks_exact(2).enumerate() {
            let (gap, center) = (&pair[0], &pair[1]);
            assert_eq!(gap.method, Method::Gap);
            assert_eq!(center.method, Method::Center);
            assert_eq!(gap.points, center.points);
            assert_eq!(gap.group, center.group);
            assert!(center.value > gap.value);
            assert!((center.value - distance(center.points[0], center.points[1])).abs() < 0.001);
            if same_version {
                assert!((gap.value - expected[i]).abs() < 0.01);
                assert_eq!(gap.inputs[0].refno, ids[if scene { i } else { 0 }]);
                assert_eq!(gap.inputs[1].refno, ids[if scene { i + 1 } else { 1 }]);
            }
            println!(
                "AMS {}  中心距 {:.5}  名义间隔 {:.5}",
                gap.group, center.value, gap.value
            );
        }
        if ids.len() == 3 {
            let mut hidden = q.clone();
            hidden.targets.retain(|a| a.refno != ids[0]);
            let remaining =
                service::compute(&base, &identity, hidden, &AtomicBool::new(false), |_, _| {})
                    .await
                    .unwrap();
            assert!(remaining.records.is_empty(), "自动检查不得只用两管");
        }
        if ids.len() != 4 {
            continue;
        }
        let manual = compute(
            &base,
            &identity,
            Query {
                insulation: 2,
                thickness: [10., 15.],
                row_metric: 0,
                ..q.clone()
            },
        )
        .await;
        assert_eq!(manual.records.len() * 2, out.records.len());
        for (r, pair) in manual.records.iter().zip(out.records.chunks_exact(2)) {
            assert_eq!(r.method, Method::Insulation);
            assert!((r.value + 25. - pair[0].value).abs() < 0.001);
        }
        let auto = compute(
            &base,
            &identity,
            Query {
                insulation: 1,
                row_metric: 0,
                ..q
            },
        )
        .await;
        println!(
            "AMS 读取厚度 {:?} {:?}",
            auto.records
                .iter()
                .map(|r| (r.method, r.value))
                .collect::<Vec<_>>(),
            auto.warnings
        );
        assert!(
            auto.records
                .iter()
                .all(|r| matches!(r.method, Method::Insulation | Method::Center))
        );
        if auto.warnings.iter().any(|s| s.contains("未返回逐段保温")) {
            assert!(auto.records.iter().all(|r| r.method == Method::Center));
            assert!(!auto.warnings.iter().any(|s| s.contains("未找到满足")));
        }
        for pair in ids.windows(2) {
            let job = Query {
                tool: Tool::Pipes,
                targets: pair.iter().map(|id| target(id, "BRAN")).collect(),
                range: 1000.,
                ignore_connected: false,
                ..Default::default()
            };
            let bare = compute(&base, &identity, job.clone()).await;
            let trial = compute(
                &base,
                &identity,
                Query {
                    insulation: 2,
                    thickness: [10., 15.],
                    ..job
                },
            )
            .await;
            let (a, b) = (&bare.records[0], &trial.records[0]);
            println!(
                "AMS 实体 {:?} {:?} {:.3} → {:?} {:.3}",
                pair, a.method, a.value, b.method, b.value
            );
            if a.method == Method::Intersection {
                assert_eq!(b.method, Method::Intersection);
                assert_eq!(b.value, 0.);
            } else {
                assert_eq!(b.method, Method::Insulation);
                assert!((a.value - b.value - 25.).abs() < 0.001);
            }
        }
    }
}

#[tokio::test]
#[ignore = "需要已提供支吊架复核接口的 AMS 服务"]
async fn measurement_support_live_ams() {
    let (base, identity) = ams().await;
    for (operation, source, s2, radius) in [
        (0, "24383/90540", false, 5000.),
        (0, "24383/86739", true, 5000.),
        (0, "24383/86739", true, 100.),
        (1, "24383/89904", false, 5000.),
        (2, "24383/88342", false, 5000.),
        (3, "24383/69029", false, 5000.),
        (4, "24383/86525", false, 5000.),
    ] {
        let q = Query {
            tool: Tool::Structure,
            mode: Mode::Support,
            operation,
            targets: vec![target(source, if operation == 3 { "PCLA" } else { "STRU" })],
            s2,
            range: radius,
            nouns: String::new(),
            ..Default::default()
        };
        let out = service::compute(&base, &identity, q, &AtomicBool::new(false), |_, _| {})
            .await
            .unwrap();
        println!(
            "AMS {} {} {} mm {:?}",
            SUPPORT[operation].1,
            source,
            radius,
            out.records
                .iter()
                .map(|r| (r.method, r.value))
                .collect::<Vec<_>>()
        );
        let result = out.support.as_ref().expect("支吊架结构化图解");
        assert_eq!(result.source, source);
        assert!(!result.versions.is_empty());
        for g in &result.groups {
            for p in &g.parts {
                if let Some(i) = p.row {
                    assert!(i < out.records.len() && p.value.is_some());
                } else {
                    assert!(p.value.is_none() && p.points.is_none());
                }
            }
        }
        if out.records.is_empty() {
            assert!(matches!(operation, 1 | 2) && !out.warnings.is_empty());
            continue;
        }
        for row in &out.records {
            assert!(matches!(row.method, Method::Review | Method::Support));
            assert_eq!(row.inputs[0].refno, source);
            assert!(!row.versions.is_empty());
        }
        if out.records[0].versions.contains(&(7999, 88)) {
            let first = &out.records[0];
            match operation {
                0 if !s2 => {
                    assert_eq!(first.method, Method::Review);
                    assert!((first.value + 2992.).abs() < 0.1);
                }
                0 if radius == 100. => {
                    assert_eq!(out.records.len(), 1);
                    assert_eq!(first.points[0], first.points[1]);
                }
                0 if first.versions.contains(&(1112, 721)) => {
                    assert_eq!(out.records.len(), 2);
                    assert_eq!(first.method, Method::Support);
                    assert_eq!(out.records[1].method, Method::Review);
                    assert!(
                        (first.value - 512.756).abs() < 0.1
                            && (out.records[1].value - 858.).abs() < 0.1
                    );
                }
                1 if first.versions.contains(&(1112, 721)) => {
                    assert_eq!(first.inputs[1].refno, "17496/120666")
                }
                2 if first.versions.contains(&(1112, 721)) => {
                    assert!((first.points[1][2] - first.points[0][2] - 122.).abs() < 0.1)
                }
                3 => {
                    assert_eq!(first.method, Method::Review);
                    assert_eq!(first.inputs[1].refno, "24383/68351");
                }
                4 => {
                    assert_eq!(out.records.len(), 2);
                    assert!(
                        (first.value - 1100.).abs() < 0.1
                            && (out.records[1].value - 1600.).abs() < 0.1
                    );
                }
                _ => (),
            }
        }
    }
}

/// Dedicated replay gate: the 722 capture contains only a subset of the 721 requests.
#[tokio::test]
#[ignore = "需要固定 AMS 7999@88 与 1112@722 的埋板回放，不能用其他会话替代"]
async fn measurement_support_deleted_panels_ams() {
    let (base, identity) = ams().await;
    for (operation, source) in [(1, "24383/89904"), (2, "24383/88342")] {
        let q = Query {
            tool: Tool::Structure,
            mode: Mode::Support,
            operation,
            targets: vec![target(source, "STRU")],
            nouns: String::new(),
            ..Default::default()
        };
        let out = service::compute(&base, &identity, q, &AtomicBool::new(false), |_, _| {})
            .await
            .unwrap();
        let result = out.support.expect("即使没有匹配也必须保留来源和会话");
        assert_eq!(result.source, source);
        assert!(result.versions.contains(&(7999, 88)) && result.versions.contains(&(1112, 722)));
        assert!(!result.partial, "缺少覆盖不能推定删除");
        assert!(result.groups.is_empty() && out.records.is_empty());
        assert!(out.warnings.iter().any(|w| w.contains("未匹配")));
    }
}

// Current AMS read-only acceptance is independent of the archived four-tube layout.
#[tokio::test]
#[ignore = "requires current AMS with current room and pipe geometry"]
async fn measurement_current_ams() {
    let (base, identity) = ams().await;
    let first = target("24381/145018", "BRAN");
    let wall = compute(
        &base,
        &identity,
        Query {
            tool: Tool::Wall,
            targets: vec![first.clone(), target("24381/35798", "PANE")],
            ..Default::default()
        },
    )
    .await;
    let w = &wall.records[0];
    assert!(
        w.method == Method::Intersection && w.value == 0.
            || w.method == Method::Surface
                && (w.value - distance(w.points[0], w.points[1])).abs() < 0.01
    );
    println!(
        "current AMS wall {:?} distance {} versions {:?}",
        w.method, w.value, w.versions
    );
    let scene = scene_branches(
        &base,
        &identity,
        &["24381/106191", "24381/106285", "24381/106326"],
    )
    .await;
    let job = Query {
        tool: Tool::Rows,
        mode: Mode::Row,
        targets: scene,
        row_metric: 2,
        use_scene: true,
        ..Default::default()
    };
    let rows = compute(&base, &identity, job.clone()).await;
    assert!(rows.records.len() >= 4 && rows.records.len() % 2 == 0);
    for pair in rows.records.chunks_exact(2) {
        assert_eq!(pair[0].method, Method::Gap);
        assert_eq!(pair[1].method, Method::Center);
        assert_eq!(pair[0].points, pair[1].points);
        assert!((pair[1].value - distance(pair[1].points[0], pair[1].points[1])).abs() < 0.01);
        assert!(pair[0].value < pair[1].value);
        println!(
            "current AMS pair {} centers={} gap={}",
            pair[1].group, pair[1].value, pair[0].value
        );
    }
    let mut reduced = job;
    reduced
        .targets
        .retain(|r| r.id() != parse_id("24381/106191"));
    assert!(
        service::compute(
            &base,
            &identity,
            reduced,
            &AtomicBool::new(false),
            |_, _| {}
        )
        .await
        .unwrap()
        .records
        .is_empty()
    );
    let column = compute(
        &base,
        &identity,
        Query {
            tool: Tool::Pipes,
            targets: vec![first.clone(), target("24381/144924", "BRAN")],
            range: 5000.,
            ignore_connected: false,
            ..Default::default()
        },
    )
    .await;
    let value = &column.records[0];
    assert_eq!(value.method, Method::Surface);
    assert!((value.value - distance(value.points[0], value.points[1])).abs() < 0.01);
    println!("current AMS surface {} {:?}", value.value, value.versions);
    let insulation = compute(
        &base,
        &identity,
        Query {
            tool: Tool::Rows,
            mode: Mode::Row,
            targets: vec![first, target("24381/144924", "BRAN")],
            insulation: 1,
            adjacent: 2000.,
            ..Default::default()
        },
    )
    .await;
    println!(
        "current AMS insulation {:?} {:?}",
        insulation
            .records
            .iter()
            .map(|r| (r.method, r.value))
            .collect::<Vec<_>>(),
        insulation.warnings
    );
    assert!(
        insulation
            .records
            .iter()
            .any(|r| r.method == Method::Insulation && (r.value - 1269.40).abs() < 0.01)
    );
}

#[tokio::test]
#[ignore = "read-only current AMS: valve, corridor, equipment and rigid motion"]
async fn measurement_clearance_scenarios_current_ams() {
    use plant_ui::measurement::engineering::{Shape, Spec, Task};
    let (base, identity) = ams().await;
    let stop = AtomicBool::new(false);
    let mut valve = Spec::new(Task::Valve);
    valve.source = "24381/145035".into();
    valve.read_design = true;
    let proposal = engineering::run(&base, &identity, &valve, &stop).await;
    println!(
        "AMS P3 {:?}",
        proposal
            .as_ref()
            .map(|v| v.proposal.as_ref().map(|q| (q.origin, q.axis)))
    );
    let mut support = Spec::new(Task::Support);
    support.read_design = true;
    support.source = "24381/145018".into();
    let supports = engineering::run(&base, &identity, &support, &stop).await;
    match supports {
        Ok(r) => {
            assert!(!r.lines.is_empty());
            println!("AMS verified stations {}", r.lines.len());
        }
        Err(e) => {
            assert!(e.contains("未找到可核实的支吊点"), "{e}");
            println!("AMS missing CREF: no verified hanger; no fictitious span");
        }
    }
    let mut path = Spec::new(Task::Path);
    path.path = "7350,-1400,1500;7750,-1400,1500;7750,-1100,1500".into();
    path.size = [900., 700., 2000.];
    path.reach = 100.;
    let corridor = engineering::run(&base, &identity, &path, &stop).await;
    println!(
        "AMS walk {:?}",
        corridor.as_ref().map(|v| (
            v.lines.len(),
            &v.notes,
            v.lines
                .iter()
                .filter(|r| r.name.contains("通道"))
                .map(|r| (&r.name, r.value))
                .collect::<Vec<_>>()
        ))
    );
    let mut equipment = Spec::new(Task::Equipment);
    equipment.origin = [7608.62, -1427.95, 2350.];
    equipment.reach = 200.;
    equipment.shape = Shape::Extract;
    let extract = engineering::run(&base, &identity, &equipment, &stop).await;
    println!(
        "AMS extract {:?}",
        extract.as_ref().map(|v| (v.lines.len(), &v.notes))
    );
    let mut move_job = Spec::new(Task::Motion);
    move_job.source = "24381/145018".into();
    move_job.target = "24381/67345".into();
    move_job.path = "20,0,0".into();
    move_job.delta = [40., 0., 0.];
    move_job.origin = equipment.origin;
    move_job.rotation = true;
    move_job.angles = "0.1,0.2".into();
    let moved = engineering::run(&base, &identity, &move_job, &stop).await;
    println!("AMS rigid {:?}", moved.as_ref().map(|v| &v.notes));
    let proposal = proposal.unwrap();
    assert!(proposal.lines.is_empty());
    assert!(
        proposal
            .notes
            .iter()
            .any(|s| s.contains("15 mm") && s.contains("候选"))
    );
    let v = *proposal.proposal.unwrap();
    assert!(!v.read_design);
    assert!(valid(v.origin));
    let checked = engineering::run(&base, &identity, &v, &stop).await.unwrap();
    assert!(!checked.poses.is_empty());
    assert!(
        checked
            .poses
            .iter()
            .any(|p| distance(v.origin, p.center_mm) < 0.01)
    );
    let result = corridor.unwrap();
    assert_eq!(result.poses.len(), 3);
    assert_eq!(
        result
            .lines
            .iter()
            .filter(|r| r.name.contains("通道") && r.points.is_some())
            .count(),
        4
    );
    assert!(!extract.unwrap().lines.is_empty());
    assert!(moved.unwrap().lines.len() >= 3);
}

#[tokio::test]
#[ignore = "read-only AMS local workbench"]
async fn measurement_workbench_current_ams() {
    use plant_ui::measurement::engineering::{Search, Spec, Task};
    let (base, id) = ams().await;
    let stop = AtomicBool::new(false);
    let mut s = Spec::new(Task::Workbench);
    s.search = Search::Branches;
    s.source = "24381/145018".into();
    s.reach = 1000.;
    s.limit = 200.;
    let r = engineering::run(&base, &id, &s, &stop).await.unwrap();
    let mut names = HashSet::new();
    assert!(r.lines.iter().all(|v| names.insert(&v.name)));
    assert!(r.lines.iter().any(|v| v.value.is_some()));
    assert!(r.snapshot.is_none());
    println!("AMS scan {} {:?}", r.lines.len(), r.notes);

    s.search = Search::Rooms;
    s.source = "24381/5112".into();
    s.reach = 500.;
    let rooms = engineering::run(&base, &id, &s, &stop).await.unwrap();
    let source: Value = serde_json::from_str(&rooms.json).unwrap();
    assert!(source["branches"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(
        source["rooms"]
            .as_object()
            .unwrap()
            .values()
            .all(|names| names[0] == "L509")
    );
    println!("AMS L509 {} {:?}", rooms.lines.len(), rooms.notes);
}
