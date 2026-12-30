//! Run the real HTTP client, data adapters and calculations against a
//! loopback-only model service. No project or external credentials required.
use super::*;
use plant_ui::measurement::*;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

pub(super) fn server(
    count: usize,
    respond: impl Fn(&str) -> Value + Send + 'static,
) -> (String, thread::JoinHandle<()>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let thread = thread::spawn(move || {
        socket.set_nonblocking(true).unwrap();
        let start = std::time::Instant::now();
        let mut n = 0;
        while n < count {
            if start.elapsed() > std::time::Duration::from_secs(20) {
                panic!("仅收到 {n}/{count} 次测量请求")
            }
            let Ok((mut stream, _)) = socket.accept() else {
                thread::sleep(std::time::Duration::from_millis(3));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut req = vec![];
            let mut bytes = [0; 4096];
            loop {
                let len = stream.read(&mut bytes).unwrap();
                if len == 0 {
                    break;
                }
                req.extend_from_slice(&bytes[..len]);
                if let Some(end) = req.windows(4).position(|v| v == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&req[..end]).to_ascii_lowercase();
                    let body = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .map(|s| s.trim().parse::<usize>().unwrap())
                        .unwrap_or(0);
                    if req.len() >= end + 4 + body {
                        break;
                    }
                }
            }
            let r = String::from_utf8(req).unwrap();
            let body = respond(&r).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            n += 1;
        }
    });
    (url, thread)
}
fn ptset() -> Value {
    json!({"unit":"mm","refno":"7/1","noun":"SCTN","points":[{"number":1,"pt":[10.,0.,0.],"dir":[1.,0.,0.]}],
        "world_transform":[1,0,0,0,0,1,0,0,0,0,1,0,100,200,300,1]})
}
fn target(n: u32) -> Anchor {
    Anchor::named(RefU64::from_two_nums(7, n), [0.; 3], "BRAN".into())
}
fn line(i: u32) -> Value {
    let y = i * 200;
    json!({"refno":format!("7_{i}"),"segment_count":1,"source_version":{"dbnum":7,"sesno":123},"segments":[
        {"refno":"Head~Tail","noun":"TUBI","order":0,"outside_diameter_mm":100,"diameter_evidence":{"source":"catalogue"},"start":{"x":0,"y":y,"z":0},"end":{"x":2000,"y":y,"z":0}}
    ]})
}
fn surface(kind: &str) -> Value {
    json!({"success":true,"unit":"mm","target_kind":kind,"accuracy_class":"exact-surface","method":"surface_to_surface",
        "source":{"refno":"7/1"},"target":{"refno":"7/2"},
        "result":{"source_point":[0,250,0],"target_point":[0,350,0],"intersects":false,"distance_mm":100,"witness":"closest-points"}})
}
fn read(req: &str) -> Value {
    let url = url::Url::parse(&format!(
        "http://localhost{}",
        req.split_whitespace().nth(1).unwrap()
    ))
    .unwrap();
    let query = url.query_pairs().collect::<HashMap<_, _>>();
    match url.path() {
        "/api/v1/tree/ancestors" => json!({"source":"direct","refnos":["7_1"]}),
        "/api/v1/tree/children" => json!({"source":"direct","nodes":[]}),
        "/api/v1/element/ptset" => {
            assert!(req.starts_with("POST "));
            assert!(req.contains("include_tubi_endpoints"));
            ptset()
        }
        "/api/v1/element/plines" => {
            json!({"refno":"7_1","unit":"mm","plines":[{"key":"NA","start":[3,0,0],"end":[3,4,0]}]})
        }
        "/api/v1/spatial/point-to-surface" => {
            json!({"success":true,"unit":"mm","method":"point_to_surface","accuracy_class":"exact-surface","target":{"refno":"7/2"},"query_point":[0,350,0],"result":{"target_point":[0,350,0]}})
        }
        "/api/v1/spatial/centerline" => {
            line(query["refno"].split('/').nth(1).unwrap().parse().unwrap())
        }
        "/api/v1/spatial/nearby/branches" => {
            json!({"total_count":1,"has_more":false,"results":[{"refno":"7/2"}]})
        }
        "/api/v1/spatial/surface-clearance" => {
            assert_eq!(query["source_refno"], "7/1");
            assert_eq!(query["target_refno"], "7/2");
            surface(&query["target_kind"])
        }
        "/api/v1/spatial/nearest-clearance" => {
            json!({"unit":"mm","source":{"refno":"7_1"},"nearest_by_group":[{"group":"wall","candidates":[
                {"noun":"WALL","refno":"7_2","distance_mm":90,"annotation":{"start_point":[0,250,0],"end_point":[0,340,0]}}
            ]}]})
        }
        "/api/v1/spatial/support-position" => {
            json!({"unit":"mm","source_refno":"7_1","source":{"noun":"STRU"},"result_mode":"review",
            "source_version":{"dbnum":7,"sesno":123,"databases":[{"dbnum":7,"sesno":123,"db_type":"DESI"}]},
            "applied":{"suppo_type":"S1"},"partial":false,"warnings":[],
            "results":[{"confidence":"confirmed","reason_codes":[],"basis":"disc.center","suppo_type":"S1","distances":null,"anchor_point":[1,2,3],"anchor_refno":"7_3"}],"candidates":[]})
        }
        _ => panic!("unexpected request {url}"),
    }
}
async fn check(count: usize, q: Query) -> Output {
    let (base, thread) = server(count, read);
    let result = service::compute(
        &base,
        &Identity {
            project: "DEMO".into(),
            mdb: "/ALL".into(),
            namespace: "test".into(),
        },
        q,
        &AtomicBool::new(false),
        |_, _| {},
    )
    .await
    .unwrap();
    thread.join().unwrap();
    result
}
#[tokio::test]
async fn semantics_have_world_coordinates_and_correct_placement() {
    let (base, thread) = server(4, read);
    let data = design::resolve(
        &base,
        &Identity::default(),
        target(1).id().unwrap(),
        false,
        true,
    )
    .await
    .unwrap();
    thread.join().unwrap();
    assert_eq!(data.features[0].p, [110., 200., 300.]);
    assert!(
        data.features
            .iter()
            .any(|p| p.source == Source::Pline && p.p == [3., 0., 0.])
    );
}
#[tokio::test]
async fn pairs_and_rows_use_true_centerlines() {
    let q = Query {
        tool: Tool::Centers,
        targets: vec![target(1), target(2)],
        ..Default::default()
    };
    let out = check(2, q.clone()).await;
    assert_eq!(out.records[0].value, 200.);
    assert_eq!(out.records[0].method, Method::Center);
    let rows = check(
        3,
        Query {
            tool: Tool::Rows,
            mode: Mode::Row,
            targets: vec![target(1), target(2), target(3)],
            ..q
        },
    )
    .await;
    assert_eq!(rows.records.len(), 2);
    assert!(
        rows.records
            .iter()
            .all(|r| r.value == 100. && r.method == Method::Gap)
    )
}
#[tokio::test]
async fn explicit_wall_nearby_pipes_and_structure_refinement() {
    let q = Query {
        tool: Tool::Wall,
        targets: vec![target(1), target(2)],
        ..Default::default()
    };
    assert_eq!(check(1, q.clone()).await.records[0].method, Method::Surface);
    let q = Query {
        tool: Tool::Pipes,
        targets: vec![target(1)],
        ..q
    };
    assert_eq!(check(4, q.clone()).await.records[0].value, 100.);
    assert_eq!(
        check(
            1,
            Query {
                tool: Tool::PipeWall,
                ..q.clone()
            }
        )
        .await
        .candidates,
        [target(2).id().unwrap()]
    );
    let q = Query {
        tool: Tool::Structure,
        mode: Mode::Whole,
        ..q
    };
    let out = check(1, q.clone()).await;
    assert_eq!(out.records[0].method, Method::Bounds);
    let insulated = check(
        2,
        Query {
            insulation: 2,
            thickness: [12., 0.],
            refine: out.records.clone(),
            ..q.clone()
        },
    )
    .await;
    assert_eq!(insulated.records[0].method, Method::Insulation);
    assert_eq!(insulated.records[0].value, 88.);
    assert_eq!(
        check(
            1,
            Query {
                refine: out.records,
                ..q.clone()
            }
        )
        .await
        .records[0]
            .value,
        100.
    );
    assert_eq!(
        check(
            1,
            Query {
                mode: Mode::Support,
                ..q
            }
        )
        .await
        .records[0]
            .method,
        Method::Support
    );
}
#[tokio::test]
async fn cancelled_query_never_requests_another_page() {
    let q = Query {
        tool: Tool::Pipes,
        targets: vec![target(1)],
        ..Default::default()
    };
    let out = service::compute(
        "",
        &Identity::default(),
        q,
        &AtomicBool::new(true),
        |_, _| {},
    )
    .await;
    assert_eq!(out.unwrap_err(), "已停止计算");
}

#[tokio::test]
async fn centers_use_entire_branches_but_selected_rows_stay_on_the_picked_segments() {
    let mut targets = vec![target(1), target(2)];
    for anchor in &mut targets {
        let key = anchor.refno.replace('/', "_");
        anchor.segment = Some(plant_ui::TubeSegment {
            from: key.clone(),
            to: key,
            ordinal: 0,
        });
    }
    for (tool, mode, segment_only, count) in [
        (Tool::Centers, Mode::Pairs, false, 4),
        (Tool::Rows, Mode::Row, true, 1),
        (Tool::Rows, Mode::Row, false, 2),
    ] {
        let (base, worker) = server(2, |req| {
            let mut v = read(req);
            let mut extra = v["segments"][0].clone();
            extra["order"] = json!(1);
            extra["start"]["z"] = json!(2000);
            extra["end"]["z"] = json!(2000);
            v["segments"].as_array_mut().unwrap().push(extra);
            v["segment_count"] = json!(2);
            v
        });
        let q = Query {
            tool,
            mode,
            targets: targets.clone(),
            segment_only,
            ..Default::default()
        };
        let out = service::compute(
            &base,
            &Identity::default(),
            q,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .await
        .unwrap();
        worker.join().unwrap();
        assert_eq!(out.records.len(), count, "{tool:?} {segment_only}");
    }
}

#[tokio::test]
async fn surface_versions_follow_the_database_mapping_once_per_batch() {
    let (base, worker) = server(3, |req| {
        if req.starts_with("GET /api/v1/dbnums ") {
            return json!({"dbnums":[{"dbnum":93,"ref0s":[7,17]},{"dbnum":94,"ref0s":[8]}]});
        }
        let mut v = read(req);
        v["model"] = json!({"source_sesno":10,"target_sesno":10});
        v
    });
    let anchors = vec![target(1), target(2)];
    let rec = Record::new(
        Tool::Structure,
        Method::Bounds,
        anchors.clone(),
        vec![[0.; 3], [0., 90., 0.]],
        90.,
    )
    .unwrap();
    let q = Query {
        tool: Tool::Structure,
        targets: anchors,
        refine: vec![rec.clone(), rec],
        ..Default::default()
    };
    let out = service::compute(
        &base,
        &Identity::default(),
        q,
        &AtomicBool::new(false),
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(out.records.len(), 2);
    for rec in out.records {
        assert_eq!(rec.method, Method::Surface);
        assert_eq!(rec.versions, [(93, 10)]);
    }
    worker.join().unwrap();
}

#[tokio::test]
async fn explicit_and_missing_database_numbers_never_fall_back_to_ref0() {
    for explicit in [true, false] {
        let (base, worker) = server(if explicit { 1 } else { 2 }, move |req| {
            if req.starts_with("GET /api/v1/dbnums ") {
                assert!(!explicit);
                return json!({"dbnums":[{"dbnum":7,"ref0s":[]}]});
            }
            let mut response = read(req);
            response["model"] = json!({"source_sesno":10,"target_sesno":20});
            if explicit {
                response["source"]["dbnum"] = json!(93);
                response["target"]["dbnum"] = json!(94);
            }
            response
        });
        let q = Query {
            tool: Tool::Wall,
            targets: vec![target(1), target(2)],
            ..Default::default()
        };
        let result = service::compute(
            &base,
            &Identity::default(),
            q,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .await
        .unwrap();
        worker.join().unwrap();
        assert_eq!(result.records.len(), 1);
        let row = &result.records[0];
        assert_eq!(row.value, 100.);
        if explicit {
            assert_eq!(row.versions, [(93, 10), (94, 20)]);
            assert!(result.warnings.is_empty());
        } else {
            assert!(row.versions.is_empty());
            assert_eq!(result.warnings.len(), 1);
            assert!(result.warnings[0].contains("库号"));
        }
    }
}

#[tokio::test]
async fn valid_thickness_and_conflicting_sessions() {
    for (cata, expected) in [(77, Method::Insulation), (78, Method::Center)] {
        let (base, worker) = server(2, move |req| {
            assert!(req.contains("include_insulation=true"));
            let mut r = read(req);
            let second = r["refno"] == "7_2";
            r["dbnum"] = json!(7);
            r["source_version"]["databases"] = json!([{"dbnum":7,"sesno":123,"db_type":"DESI"},{"dbnum":8,"sesno":if second {cata} else {77},"db_type":"CATA"}]);
            let s = &mut r["segments"][0];
            s["implicit"] = json!(true);
            s["diameter_evidence"]["catalogue_od_mm"] = json!(100);
            s["insulation"] = if second {
                json!({"source":"ISPE","kind":"catalogue","thickness_mm":25})
            } else {
                json!({"source":"INSU","kind":"attribute","thickness_mm":10})
            };
            r
        });
        let q = Query {
            tool: Tool::Rows,
            mode: Mode::Row,
            targets: vec![target(1), target(2)],
            insulation: 1,
            ..Default::default()
        };
        let out = service::compute(
            &base,
            &Identity::default(),
            q,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .await
        .unwrap();
        worker.join().unwrap();
        assert_eq!(out.records.len(), 1);
        assert_eq!(out.records[0].method, expected);
        assert_eq!(out.records[0].value, if cata == 77 { 65. } else { 200. });
        if cata != 77 {
            assert!(out.warnings.iter().any(|w| w.contains("版本")));
        }
    }
}

#[tokio::test]
async fn automatic_pipe_allowance_checks_straight_surface_and_version() {
    for (session, leaf, expected) in [
        (123, false, Method::Insulation),
        (122, false, Method::Surface),
        (123, true, Method::Surface),
    ] {
        let (base, worker) = server(3, move |req| {
            let mut v = read(req);
            if v.get("segments").is_some() {
                assert!(req.contains("include_insulation=true"));
                v["dbnum"] = json!(7);
                v["source_version"]["databases"] = json!([{"dbnum":7,"sesno":123,"db_type":"DESI"},{"dbnum":8,"sesno":10,"db_type":"CATA"}]);
                let seg = &mut v["segments"][0];
                seg["implicit"] = json!(true);
                seg["diameter_evidence"]["catalogue_od_mm"] = json!(100);
                seg["insulation"] = json!({"source":"ISPE","kind":"catalogue","thickness_mm":25});
            } else {
                v["model"] = json!({"source_sesno":session,"target_sesno":session});
                v["source"]["dbnum"] = json!(7);
                v["target"]["dbnum"] = json!(7);
                v["result"]["source_point"] = json!([500, 250, 0]);
                v["result"]["target_point"] = json!([500, 350, 0]);
                if leaf {
                    v["result"]["target_leaf_refno"] = json!("7/10");
                }
            }
            v
        });
        let query = Query {
            tool: Tool::Pipes,
            targets: vec![target(1), target(2)],
            insulation: 1,
            ..Default::default()
        };
        let out = service::compute(
            &base,
            &Identity::default(),
            query,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .await
        .unwrap();
        worker.join().unwrap();
        assert_eq!(out.records.len(), 1);
        assert_eq!(out.records[0].method, expected);
        if expected == Method::Insulation {
            assert_eq!(out.records[0].value, 50.);
        } else {
            assert_eq!(out.records[0].value, 100.);
            assert!(out.warnings.iter().any(|s| s.contains("保留原净距")));
        }
    }
}

#[tokio::test]
async fn mixed_refinement_preserves_each_failure_and_retries_only_that_pair() {
    let (base, thread) = server(2, |req| {
        if req.contains("7%2F3") || req.contains("7%2f3") {
            return json!({"success":false,"message":"missing geometry"});
        }
        surface("any")
    });
    let make = |n| {
        Record::new(
            Tool::Structure,
            Method::Bounds,
            vec![target(1), target(n)],
            vec![[0., 0., 0.], [0., 50., 0.]],
            50.,
        )
        .unwrap()
    };
    let mut job = Query {
        tool: Tool::Structure,
        mode: Mode::Whole,
        targets: vec![target(1), target(2)],
        refine: vec![make(2), make(3)],
        ..Default::default()
    };
    let out = service::compute(
        &base,
        &Identity::default(),
        job.clone(),
        &AtomicBool::new(false),
        |_, _| {},
    )
    .await
    .unwrap();
    thread.join().unwrap();
    assert_eq!(out.records.len(), 2);
    assert_eq!(out.records[0].method, Method::Surface);
    assert_eq!(out.records[0].value, 100.);
    assert_eq!(out.records[1].value, 50.);
    assert_eq!(out.records[1].method, Method::Bounds);
    assert_eq!(out.failed.len(), 1);
    assert_eq!(out.failed[0].0, 1);
    let mut session = Session::default();
    session.preview = out.records;
    session.refine_errors = out.failed.into_iter().collect();
    job.refine = session.failed_refinements();
    assert_eq!(job.refine.len(), 1);
    assert_eq!(job.refine[0].inputs[1].id(), target(3).id());
    session.clear_preview();
    assert!(session.failed_refinements().is_empty());
}
