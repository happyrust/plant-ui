use super::*;

fn frame(
    ctx: &egui::Context,
    vm: &WorkbenchVm,
    t: &Tokens,
    d: Density,
    width: f32,
    events: Vec<egui::Event>,
) -> (Vec<Cmd>, Vec<String>) {
    let mut actions = vec![];
    let mut texts = vec![];
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 1100.));
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        },
        |root| {
            egui::CentralPanel::default().show(root, |ui| {
                show(ui, t, d, vm, &mut actions);
            });
        },
    );
    output.textures_delta.clear();
    for shape in output.shapes {
        if let egui::Shape::Text(text) = shape.shape {
            assert!(text.pos.is_finite());
            texts.push(text.galley.text().to_owned());
        }
    }
    (actions, texts)
}

fn sample() -> WorkbenchVm {
    let mut vm = WorkbenchVm::default();
    let s = &mut vm.measurement;
    s.enter(Some(Tool::Structure), false, false);
    s.query.mode = Mode::Support;
    s.query.operation = 4;
    s.panel = None;
    vm
}

#[test]
fn all_six_guides_are_visible_before_computing_in_both_themes() {
    for dark in [false, true] {
        for density in Density::ALL {
            for width in [272., 356., 440.] {
                let mut vm = sample();
                let ctx = egui::Context::default();
                ctx.set_fonts(crate::fonts::definitions().0);
                for (operation, s2, label) in [
                    (0, false, "最高圆板中心"),
                    (0, true, "方钢"),
                    (1, false, "土建结构"),
                    (2, false, "A 生根点"),
                    (3, false, "夹点与管轴"),
                    (4, false, "当前支架"),
                ] {
                    vm.measurement.query.operation = operation;
                    vm.measurement.query.s2 = s2;
                    let (actions, entries) =
                        frame(&ctx, &vm, &Tokens::of(dark), density, width, vec![]);
                    assert!(actions.is_empty());
                    assert!(
                        entries.iter().any(|s| s.contains(label)),
                        "{operation} {width}: {entries:?}"
                    );
                    assert!(
                        !entries
                            .iter()
                            .any(|s| s.contains("1100.00") || s.contains("501.061"))
                    );
                }
            }
        }
    }
}

#[test]
fn clicking_a_dimension_focuses_its_own_measurement_and_empty_side_has_no_focus() {
    let mut vm = sample();
    let s = &mut vm.measurement;
    let pts = [[0., 0., 0.], [1100., 0., 0.]];
    s.preview.push(
        Record::new(
            Tool::Structure,
            Method::Support,
            vec![
                Anchor::named(RefU64::from_two_nums(7, 1), pts[0], "支架".into()),
                Anchor::named(RefU64::from_two_nums(7, 2), pts[1], "左邻架".into()),
            ],
            pts.to_vec(),
            1100.,
        )
        .unwrap(),
    );
    s.support = Some(SupportResult {
        source: "7/1".into(),
        partial: false,
        versions: vec![(7, 1)],
        groups: vec![SupportGroup {
            title: "BRAN 7/3".into(),
            basis: "atta".into(),
            pending: false,
            kind: SupportKind::Span { point: pts[0] },
            parts: vec![
                SupportPart {
                    row: Some(0),
                    label: "左跨".into(),
                    value: Some(1100.),
                    pending: false,
                    reason: "附件".into(),
                    points: Some(pts),
                },
                SupportPart {
                    row: None,
                    label: "右跨".into(),
                    value: None,
                    pending: false,
                    reason: "此侧无可用邻架".into(),
                    points: None,
                },
            ],
        }],
    });
    let mut cmds = vec![];
    activate(s, 0, 0, &mut cmds);
    assert!(matches!(
        cmds.as_slice(),
        [
            Cmd::Measure(Action::SupportFocus(_)),
            Cmd::Model(ModelAction::FocusBounds { .. })
        ]
    ));
    cmds.clear();
    activate(s, 0, 1, &mut cmds);
    assert!(matches!(
        cmds.as_slice(),
        [Cmd::Measure(Action::SupportFocus(_))]
    ));
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::fonts::definitions().0);
    let (_, texts) = frame(&ctx, &vm, &Tokens::light(), Density::Standard, 356., vec![]);
    assert!(texts.iter().any(|s| s.contains("1100.000")));
    vm.measurement.clear_preview();
    assert!(vm.measurement.support.is_none() && vm.measurement.preview.is_empty());
}

#[test]
fn clicking_diagram_tag_via_egui_returns_only_the_requested_part() {
    let q = Query {
        operation: 4,
        ..Default::default()
    };
    let t = Tokens::light();
    let g = SupportGroup {
        title: "BRAN".into(),
        basis: "atta".into(),
        pending: false,
        kind: SupportKind::Span { point: [0.; 3] },
        parts: ["左跨", "右跨"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| SupportPart {
                row: Some(i),
                label: name.into(),
                value: Some(100. + i as f64),
                pending: false,
                reason: String::new(),
                points: None,
            })
            .collect(),
    };
    for scale in [1., 1.25, 1.5] {
        for large in [false, true] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(scale);
            let mut at = Pos2::ZERO;
            for down in [None, None, Some(true), Some(false)] {
                let events = down
                    .map(|pressed| {
                        vec![
                            egui::Event::PointerMoved(at),
                            egui::Event::PointerButton {
                                pos: at,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: Default::default(),
                            },
                        ]
                    })
                    .unwrap_or_else(|| vec![egui::Event::PointerMoved(at)]);
                let mut hit = None;
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        vec2(if large { 850. } else { 290. }, 620.),
                    )),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(raw, |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        let area = ui.available_rect_before_wrap();
                        at = area.min + vec2(229., 28.) * (area.width() / 360.);
                        hit = diagram::paint(ui, &t, &q, Some(&g), None, large);
                    });
                });
                output.textures_delta.clear();
                if down == Some(false) {
                    assert_eq!(hit, Some(1), "scale={scale} large={large}");
                }
            }
        }
    }
}
