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
    let base = std::env::var("PLANT_SPATIAL_TEST_BASE").unwrap();
    let base = base.trim_end_matches('/');
    let health = model_update_api::service_health(base).await.unwrap();
    assert_eq!(health.project, "AvevaMarineSample");
    let identity = Identity {
        project: health.project,
        mdb: health.mdb.unwrap(),
        namespace: health.namespace.unwrap(),
    };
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
    println!(
        "AMS {} PLINE={} centers={values:?}",
        health.build_id,
        lines.len()
    );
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
