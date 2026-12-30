use super::*;
fn pin(p: P) -> Pin {
    Pin {
        snapshot: Some(p.map(|v| v / 1000.)),
        semantic_ref: None,
        accuracy: Accuracy::Exact,
    }
}
#[test]
fn editor_rejects_invalid_chains_and_preserves_other_authors() {
    let mut ed = actor();
    ed.command(Command::Start(Kind::Chain), &[], &Frame::default())
        .unwrap();
    for x in [0., 300., 500.] {
        ed.pick(&anchor([x, 0., 0.])).unwrap();
    }
    ed.command(Command::Finish, &[], &Frame::default()).unwrap();
    ed.command(Command::PlaceAt(0.25, -120.), &[], &Frame::default())
        .unwrap();
    let id = ed.selected.clone().unwrap();
    let row = &ed.local.document.records[0];
    assert!(row.label_pinned);
    assert_eq!(row.body.placement().unwrap().side, -1);
    assert_eq!(row.body.readings().unwrap(), [300., 200., 500.]);
    ed.command(Command::Overall(id.clone()), &[], &Frame::default())
        .unwrap();
    assert_eq!(
        ed.local.document.records[0].body.readings().unwrap(),
        [300., 200.]
    );
    ed.command(Command::Undo, &[], &Frame::default()).unwrap();
    assert_eq!(
        ed.local.document.records[0].body.readings().unwrap(),
        [300., 200., 500.]
    );
    ed.actor = "bob".into();
    assert!(ed.command(Command::Redo, &[], &Frame::default()).is_err());
    let mut invalid = serde_json::to_value(ed.local.document).unwrap();
    invalid["records"][0]["directions"] =
        serde_json::json!({"source":"explicit","schema":1,"dimensionDirection":[0,0,0]});
    assert!(Document::parse(invalid).is_err());
}
fn actor() -> Editor {
    let mut e = Editor::default();
    e.actor = "alice".into();
    e.local = Local::new("demo".into());
    e
}
fn anchor(p: P) -> Anchor {
    Anchor {
        p,
        source: Source::Connection,
        ..Default::default()
    }
}
#[test]
fn each_kind_has_real_units() {
    let a = pin([0.; 3]);
    let b = pin([300., 400., 0.]);
    let build =
        |kind, pins| Body::build(kind, pins, Some(AxisRef::DesignAxis { axis: Axis::X })).unwrap();
    let l = build(Kind::Linear, vec![a.clone(), b.clone()]);
    assert_eq!(l.readings().unwrap(), [500.]);
    let p = build(Kind::Projected, vec![b.clone(), a.clone()]);
    assert_eq!(p.readings().unwrap(), [300.]);
    let c = build(
        Kind::Chain,
        vec![a.clone(), pin([1000., 0., 0.]), pin([2500., 0., 0.])],
    );
    assert_eq!(c.readings().unwrap(), [1000., 1500., 2500.]);
    let mut d = build(Kind::Radial, vec![a.clone(), pin([0., 100., 0.])]);
    assert_eq!(d.readings().unwrap(), [100.]);
    if let Body::Radial { display, .. } = &mut d {
        *display = Display::Diameter
    }
    assert_eq!(d.readings().unwrap(), [200.]);
    let mut a = build(Kind::Angular, vec![a, pin([1., 0., 0.]), pin([0., 1., 0.])]);
    assert_eq!(a.readings().unwrap(), [90.]);
    if let Body::Angular { placement, .. } = &mut a {
        placement.arc_choice = ArcChoice::Major
    }
    assert_eq!(a.readings().unwrap(), [270.]);
}
#[test]
fn commands_are_atomic_and_recoverable() {
    let mut e = actor();
    let f = Frame::default();
    e.command(Command::Start(Kind::Linear), &[], &f).unwrap();
    e.pick(&anchor([0.; 3])).unwrap();
    assert!(e.pick(&anchor([0.; 3])).is_err());
    e.pick(&anchor([300., 400., 0.])).unwrap();
    assert!(e.local.document.records.is_empty());
    e.command(Command::Place, &[], &f).unwrap();
    let id = e.local.document.records[0].id.clone();
    e.command(Command::MoveLabel(id.clone(), 0.3, 100.), &[], &f)
        .unwrap();
    assert!(e.local.document.records[0].label_pinned);
    e.command(Command::Undo, &[], &f).unwrap();
    assert!(!e.local.document.records[0].label_pinned);
    e.command(Command::Redo, &[], &f).unwrap();
    let wire = serde_json::to_value(&e.local.document).unwrap();
    assert_eq!(wire["records"][0]["b"]["snapshot"][0], 0.3);
    assert_eq!(Document::parse(wire.clone()).unwrap(), e.local.document);
    let mut old = wire.clone();
    old["schemaVersion"] = 1.into();
    old["records"][0]
        .as_object_mut()
        .unwrap()
        .remove("labelPinned");
    assert!(!Document::parse(old).unwrap().records[0].label_pinned);
    let mut bad = wire;
    bad["schemaVersion"] = 77.into();
    assert!(Document::parse(bad).is_err());
    e.actor = "bob".into();
    assert!(e.command(Command::Delete(id.clone()), &[], &f).is_err());
    e.admin = true;
    e.command(Command::Delete(id), &[], &f).unwrap();
    assert!(e.local.document.records.is_empty());
}
#[test]
fn conversion_uses_witness_and_never_mutates_measurement() {
    let pins = [anchor([0., 0., 1500.]), anchor([300., 400., 1200.])];
    let mut r = calculate(Tool::Delta, &Settings::default(), &pins).unwrap();
    r.id = 8;
    let mut e = actor();
    let f = Frame::default();
    e.command(Command::Convert(8), std::slice::from_ref(&r), &f)
        .unwrap();
    e.command(Command::Place, &[], &f).unwrap();
    let d = &e.local.document.records[0];
    assert_eq!(d.body.readings().unwrap(), [300.]);
    assert_eq!(e.local.links[&d.id].signed_value, -300.);
    assert_eq!(r.value, -300.);
    r.tool = Tool::Pipes;
    r.method = Method::Insulation;
    r.value = 200.;
    assert!(Body::convert(&r, &f).is_err());
    r.method = Method::Intersection;
    r.value = 0.;
    assert!(Body::convert(&r, &f).is_err());
    r.status = Status::History;
    assert!(Body::convert(&r, &f).is_err());
}

#[test]
fn changed_anchors_must_be_rebound_individually_before_save() {
    let mut e = actor();
    let id = crate::room_range::parse_id("7/1").unwrap();
    let a = Anchor::named(id, [0.; 3], "p1".into());
    let b = Anchor::named(id, [500., 0., 0.], "p2".into());
    let f = Frame::default();
    e.command(Command::Start(Kind::Linear), &[], &f).unwrap();
    e.pick(&a).unwrap();
    e.pick(&b).unwrap();
    e.command(Command::Place, &[], &f).unwrap();
    let key = e.selected.clone().unwrap();
    e.invalidate(&std::collections::HashSet::from([id]), &Default::default());
    assert_eq!(e.local.document.records[0].validity, Validity::Invalid);
    e.command(Command::Rebind(key.clone(), 0), &[], &f).unwrap();
    e.pick(&a).unwrap();
    assert_eq!(e.local.document.records[0].validity, Validity::Invalid);
    let raw = serde_json::to_string(&e.local).unwrap();
    e.local = Local::read(&raw, "demo").unwrap();
    e.command(Command::Rebind(key, 1), &[], &f).unwrap();
    e.pick(&b).unwrap();
    assert_eq!(e.local.document.records[0].validity, Validity::Valid);
    e.command(Command::Undo, &[], &f).unwrap();
    assert_eq!(e.local.document.records[0].validity, Validity::Invalid);
    e.command(Command::Redo, &[], &f).unwrap();
    assert_eq!(e.local.document.records[0].validity, Validity::Valid);
}
