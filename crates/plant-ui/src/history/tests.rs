use super::*;
use std::collections::BTreeMap;

#[test]
fn references_are_canonical_and_never_treated_as_a_database_number() {
    let id = Id::parse("=24384/22399").unwrap();
    assert_eq!(id.to_string(), "24384_22399");
    assert_eq!(id.reference().get_0(), 24384);
    assert_eq!(id.wire(), "24384%2F22399");
    for invalid in ["", "0_0", "abc_2", "2_-1", "1_2/3", "4294967296_1", "1_"] {
        assert!(Id::parse(invalid).is_err(), "{invalid}");
    }
}
#[test]
fn branch_search_reveals_ancestors_and_rejects_inconsistent_repeats() {
    let mut tree = Tree::default();
    for i in 1..=5 {
        tree.add(Node {
            refno: Id(i),
            parent: (i != 1).then(|| Id(i - 1)),
            name: Some(format!("p-{i}")),
            noun: "BOX".into(),
            unit: None,
            has_children: i < 5,
            source_dbnum: None,
        })
        .unwrap();
    }
    assert_eq!(tree.rows(Id(1), &HashSet::new(), "").len(), 1);
    assert_eq!(tree.rows(Id(1), &HashSet::new(), "P-5").len(), 5);
    let mut row = tree.nodes[&Id(2)].clone();
    tree.add(row.clone()).unwrap();
    assert_eq!(tree.children[&Id(1)].len(), 1);
    row.parent = Some(Id(3));
    assert!(tree.add(row).is_err());
}
fn fixture(ids: &[(u64, u64, f32)]) -> Frame {
    let mut units = BTreeMap::new();
    for &(unit, id, x) in ids {
        let p = Primitive {
            id: Id(id),
            unit: Id(unit),
            mesh: "box".into(),
            world: glam::Mat4::from_translation(glam::Vec3::X * x).to_cols_array(),
            local: glam::Mat4::IDENTITY.to_cols_array(),
            bounds: [[0.; 3]; 2],
            invalid_tube: false,
            ancestors: vec![Id(1)],
        };
        let u = units.entry(Id(unit)).or_insert_with(|| {
            Arc::new(Unit {
                key: "k".into(),
                primitives: vec![],
            })
        });
        Arc::make_mut(u).primitives.push(p);
    }
    Frame {
        manifest: Arc::new(Manifest {
            root: Id(1),
            pin: Pin {
                archive_sesno: None,
                dbnum: 8000,
                sesno: 15,
                revision: "rev".into(),
            },
            sources: Default::default(),
            exists: true,
            units: vec![],
            threshold: 20,
        }),
        tree: Default::default(),
        units,
        scope: Scope::Subtree,
        metrics: Default::default(),
    }
}
#[test]
fn reparented_and_moved_components_are_counted_once_and_order_is_immaterial() {
    let a = fixture(&[(2, 7, 0.), (2, 8, 0.), (2, 9, 1.), (2, 9, 2.), (4, 11, 0.)]);
    let b = fixture(&[
        (3, 7, 0.),
        (2, 8, 3000.),
        (2, 9, 2.),
        (2, 9, 1.),
        (4, 12, 0.),
    ]);
    let delta = differences(&a, &b);
    assert_eq!(delta.len(), 5);
    assert_eq!(delta[&Id(7)], Difference::Modified);
    assert_eq!(delta[&Id(8)], Difference::Modified);
    assert_eq!(delta[&Id(9)], Difference::Same);
    assert_eq!(delta[&Id(11)], Difference::Deleted);
    assert_eq!(delta[&Id(12)], Difference::Added);
    assert_eq!(differences(&b, &a)[&Id(11)], Difference::Added);
}
#[test]
fn leaf_cannot_accidentally_show_another_member_of_its_owner() {
    let mut frame = fixture(&[(2, 7, 0.), (2, 8, 0.)]);
    frame.scope = Scope::Own;
    Arc::make_mut(&mut frame.manifest).root = Id(7);
    assert_eq!(frame.objects().map(|p| p.id).collect::<Vec<_>>(), [Id(7)]);
}
#[test]
fn filters_preserve_real_saves_and_combine_attribute_and_change_kind() {
    let save=serde_json::from_value::<Save>(serde_json::json!({"sesno":15,"impact":"noop","attribute_only":true,"change_keys":[{"refno":"24384_24776","name":"equipment","noun":"EQUI","kind":"metadata","attributes":["UDA:2902d6e2"]}]})).unwrap();
    let t = Timeline {
        root: Id(1),
        db: 8000,
        scope: Scope::Subtree,
        noun: "SITE".into(),
        unit: None,
        warnings: vec![],
        saves: vec![
            Save {
                sesno: 10,
                ..Default::default()
            },
            save,
        ],
    };
    let mut state = Studio {
        timeline: Some(Arc::new(t)),
        ..Default::default()
    };
    state.pos.kind = "metadata".into();
    state.pos.filter = "uda:2902".into();
    assert_eq!(
        state.matched().iter().map(|s| s.sesno).collect::<Vec<_>>(),
        [15]
    );
    state.pos.kind = "deleted".into();
    assert!(state.matched().is_empty());
    assert_eq!(state.timeline.as_ref().unwrap().saves.len(), 2);
}
#[test]
fn active_egui_layout_is_valid_for_both_narrow_and_wide_viewports() {
    for width in [390., 820., 1280., 1920.] {
        let ctx = egui::Context::default();
        let mut state = Studio::default();
        state.scene = Some(Arc::new(Scene::new(
            1,
            Some(Arc::new(fixture(&[(2, 7, 1.)]))),
            Arc::new(fixture(&[(2, 7, 2.)])),
        )));
        state.view.split = true;
        for idx in 0..3 {
            state.side_tab = idx;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 720.),
                    )),
                    ..Default::default()
                },
                |parent| {
                    let ctx = parent.ctx();
                    egui::Area::new(egui::Id::unique("history-test"))
                        .fixed_pos(egui::Pos2::ZERO)
                        .show(ctx, |ui| {
                            ui.set_max_size(egui::vec2(width, 700.));
                            let _ = show(ui, &mut state);
                        });
                },
            );
            output.textures_delta.clear();
        }
    }
}

#[test]
fn inline_history_keeps_transport_inside_scene_and_filters_out_of_playback() {
    let mut frame = fixture(&[(2, 7, 1.)]);
    Arc::make_mut(&mut frame.manifest).pin.sesno = 15;
    let tree = Arc::make_mut(&mut frame.tree);
    tree.previous = Some(14);
    tree.changes = (0..2500)
        .map(|i| Change {
            refno: Id(i + 100),
            name: Some(format!("pipe-{i}")),
            noun: "PIPE".into(),
            kind: if i % 2 == 0 { "added" } else { "metadata" }.into(),
            before_owner: None,
            after_owner: None,
            source_dbnum: None,
            attributes: vec![],
        })
        .collect();
    let mut s = Studio::default();
    s.timeline = Some(Arc::new(Timeline {
        root: Id(1),
        db: 8000,
        noun: "SITE".into(),
        unit: None,
        scope: Scope::Subtree,
        warnings: vec![],
        saves: [5, 10, 15, 221]
            .into_iter()
            .map(|sesno| Save {
                sesno,
                ..Default::default()
            })
            .collect(),
    }));
    s.tab = Tab::Changes;
    s.pos.cursor = Some(15);
    s.pos.range = Some((10, 221));
    s.pos.filter = "no-saves-match".into();
    s.set_scene(Arc::new(Scene::new(8, None, Arc::new(frame))));
    s.playback.read(Some(221));
    let ctx = egui::Context::default();
    for width in [1600., 1366., 1000., 780., 390.] {
        for collapsed in [false, true] {
            s.inline.panel_closed = collapsed;
            s.inline.change_kind = if collapsed { "metadata" } else { "" }.into();
            s.inline.drawer = if width < 1000. && !collapsed {
                Some(Side::B)
            } else {
                None
            };
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 750.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let _ = show(ui, &mut s);
                },
            );
            output.textures_delta.clear();
            let bounds = &s.inline.bounds;
            let rect = |k: &str| {
                let [x, y, w, h] = bounds[k];
                egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
            };
            assert!(rect("viewport").contains_rect(rect("transport")));
            assert!(rect("transport").contains_rect(rect("track")));
            assert_eq!(bounds.contains_key("historyPane"), !collapsed);
            if !collapsed {
                assert_eq!(s.inline.matched, 2500);
                assert!(bounds.keys().filter(|k| k.starts_with("change-")).count() < 30);
            }
            assert_eq!(s.saves().len(), 3);
            assert!(s.matched().is_empty());
            assert_eq!(s.pos.cursor, Some(15));
            assert_eq!(s.scene.as_ref().unwrap().b.sesno(), 15);
        }
    }
}

#[test]
fn history_panels_do_not_grow_to_match_long_text_and_can_be_collapsed() {
    let ctx = egui::Context::default();
    let mut s = Studio::default();
    s.input = "24384_22402".into();
    s.pos.root = s.input.clone();
    s.tree_input = "A very long model reference ".repeat(20);
    s.tab = Tab::Changes;
    let draw = |s: &mut Studio| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600., 848.),
                )),
                ..Default::default()
            },
            |ui| {
                let _ = show(ui, s);
            },
        );
        output.textures_delta.clear();
    };
    for _ in 0..5 {
        draw(&mut s);
    }
    let [left, _, width, _] = s.inline.bounds["viewport"];
    assert!((left - 254.).abs() <= 3., "left {left}");
    assert!((width - 974.).abs() <= 5., "width {width}");
    let [x, _, w, h] = s.inline.bounds["transport"];
    assert!((x - left - 20.).abs() <= 1. && (w - width + 40.).abs() <= 1.);
    assert_eq!(h, 145.);
    s.inline.panel_closed = true;
    draw(&mut s);
    assert!(s.inline.bounds["viewport"][2] > width + 360.);
    assert!(s.inline.bounds.contains_key("track"));
}

#[test]
fn dragging_compare_divider_preserves_camera_and_maps_picks_to_the_cropped_images() {
    use egui::{Event, Modifiers, PointerButton, Pos2};
    let ctx = egui::Context::default();
    let mut s = Studio::default();
    s.scene = Some(Arc::new(Scene::new(
        1,
        Some(Arc::new(fixture(&[(2, 7, 1.)]))),
        Arc::new(fixture(&[(2, 7, 2.)])),
    )));
    s.view.split = true;
    let draw = |s: &mut Studio, width, events: Vec<Event>| {
        s.view.controls = Controls::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(width, 744.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let _ = show(ui, s);
            },
        );
        output.textures_delta.clear();
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    let center = |s: &Studio, key: &str| {
        let [x, y, w, h] = s.inline.bounds[key];
        Pos2::new(x + w / 2., y + h / 2.)
    };
    for width in [1440., 390.] {
        s.inline.split_fraction = None;
        for _ in 0..3 {
            draw(&mut s, width, vec![]);
        }
        let [left, top, w, h] = s.inline.bounds["viewport"];
        let size = s.view.controls.size;
        let middle = center(&s, "divider");
        assert!((middle.x - left - w / 2.).abs() < 1.);
        let start = middle + egui::vec2(5., 0.);
        draw(
            &mut s,
            width,
            vec![Event::PointerMoved(start), button(start, true)],
        );
        assert!(s.inline.divider_grab.is_some());
        for x in [left - 20., left + w + 20.] {
            draw(
                &mut s,
                width,
                vec![Event::PointerMoved(Pos2::new(x, start.y))],
            );
            let min = (128. / w).clamp(0.1, 0.35) * w;
            let pane = if x < left { "viewA" } else { "viewB" };
            assert!((s.inline.bounds[pane][2] - min + 1.).abs() < 1.);
            assert_eq!(s.view.controls.drag, [0.; 2]);
            assert_eq!(s.view.controls.pan, [0.; 2]);
            assert!(s.view.controls.pick.is_none());
            assert_eq!(s.view.controls.size, size);
        }
        let end = start + egui::vec2(w * 0.1, 0.);
        draw(
            &mut s,
            width,
            vec![Event::PointerMoved(end), button(end, false)],
        );
        assert!(s.inline.divider_grab.is_none());
        assert!(s.view.controls.pick.is_none());
        assert!((center(&s, "divider").x - left - w * 0.6).abs() < 1.);
        assert!((s.view.controls.fit_aspect.unwrap() - (w * 0.4 - 1.) / h).abs() < 0.001);
        draw(&mut s, width, vec![]);
        for (side, key) in [(Side::A, "viewA"), (Side::B, "viewB")] {
            let point = center(&s, key) - egui::vec2(20., 0.);
            draw(
                &mut s,
                width,
                vec![Event::PointerMoved(point), button(point, true)],
            );
            draw(&mut s, width, vec![button(point, false)]);
            let (picked, [u, v]) = s.view.controls.pick.unwrap();
            assert_eq!(picked, side);
            assert!((u - (0.5 - 20. / w)).abs() < 0.001);
            assert!((v - (point.y - top) / h).abs() < 0.001);
        }
        s.view.split = false;
        draw(&mut s, width, vec![]);
        assert!(!s.inline.bounds.contains_key("divider"));
        assert_eq!(s.view.controls.fit_aspect, None);
        s.view.split = true;
        draw(&mut s, width, vec![]);
        assert!((center(&s, "divider").x - left - w * 0.6).abs() < 1.);
        s.confirm = Some(123);
        let point = center(&s, "divider");
        draw(
            &mut s,
            width,
            vec![Event::PointerMoved(point), button(point, true)],
        );
        draw(
            &mut s,
            width,
            vec![Event::PointerMoved(middle), button(middle, false)],
        );
        assert_eq!(center(&s, "divider"), point);
        s.confirm = None;
        draw(&mut s, width, vec![]);
        for _ in 0..2 {
            draw(&mut s, width, vec![Event::PointerMoved(point), button(point, true)]);
            draw(&mut s, width, vec![button(point, false)]);
        }
        assert!((center(&s, "divider").x - middle.x).abs() < 1.);
        assert!(s.view.controls.pick.is_none());
    }
}

#[test]
fn scrub_release_wins_over_an_intermediate_frame_swap() {
    use egui::{Event, Modifiers, PointerButton, Pos2};
    let ctx = egui::Context::default();
    let mut s = Studio::default();
    s.pos.cursor = Some(222);
    s.timeline = Some(Arc::new(Timeline {
        root: Id(1),
        db: 8000,
        noun: "BRAN".into(),
        unit: None,
        scope: Scope::Subtree,
        warnings: vec![],
        saves: [5, 10, 221, 222, 223, 224, 229, 230, 286, 287]
            .into_iter()
            .map(|sesno| Save {
                sesno,
                ..Default::default()
            })
            .collect(),
    }));
    let draw = |s: &mut Studio, events: Vec<Event>| {
        let mut actions = vec![];
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(1440., 744.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                actions = show(ui, s);
            },
        );
        output.textures_delta.clear();
        actions
    };
    draw(&mut s, vec![]);
    let [x, y, w, h] = s.inline.bounds["track"];
    let at = |fraction| Pos2::new(x + w * fraction, y + h * 0.5);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    draw(
        &mut s,
        vec![Event::PointerMoved(at(0.)), button(at(0.), true)],
    );
    assert!(s.inline.scrubbing);
    s.playback.read(Some(229));
    draw(&mut s, vec![Event::PointerMoved(at(0.67))]);
    s.playback.received();
    s.pos.cursor = Some(229);
    let actions = draw(
        &mut s,
        vec![Event::PointerMoved(at(1.)), button(at(1.), false)],
    );
    assert!(
        actions.iter().any(|a| matches!(a, Action::Seek(287))),
        "{actions:?}"
    );
    assert!(!s.inline.scrubbing);
    assert_eq!(s.view.controls.drag, [0.; 2]);
    assert!(s.view.controls.pick.is_none());
}

#[test]
fn a_branch_with_a_removed_implicit_tube_still_exists() {
    let first = fixture(&[(42, 42, 0.)]);
    let mut second = fixture(&[]);
    Arc::make_mut(&mut second.tree)
        .add(Node {
            refno: Id(42),
            parent: None,
            name: None,
            noun: "BRAN".into(),
            unit: Some(Id(42)),
            has_children: false,
            source_dbnum: None,
        })
        .unwrap();
    assert_eq!(differences(&first, &second)[&Id(42)], Difference::Modified);
    assert_eq!(differences(&second, &first)[&Id(42)], Difference::Modified);
}

#[test]
fn a_range_start_and_the_same_save_have_no_fictitious_previous_frame() {
    let mut studio = Studio::default();
    let make = |at: u32| {
        let mut f = fixture(&[(2, 7, 100.)]);
        Arc::make_mut(&mut f.manifest).pin.sesno = at;
        Arc::new(Scene::new(at as u64, None, Arc::new(f)))
    };
    studio.set_scene(make(5));
    studio.pos.range = Some((221, 224));
    studio.set_scene(make(221));
    assert_eq!(studio.changes_since, None);
    studio.set_scene(make(222));
    assert_eq!(studio.changes_since, Some(221));
    studio.set_scene(make(222));
    assert_eq!(studio.changes_since, None);
}

#[test]
fn geometry_reuse_does_not_reuse_the_attribute_session() {
    let mut first = fixture(&[(2, 7, 100.)]);
    let mut second = first.clone();
    Arc::make_mut(&mut first.manifest).pin.sesno = 10;
    Arc::make_mut(&mut second.manifest).pin.sesno = 15;
    assert!(Arc::ptr_eq(&first.units[&Id(2)], &second.units[&Id(2)]));
    let scene = Scene::new(123, Some(Arc::new(first)), Arc::new(second));
    assert_eq!(scene.diff[&Id(7)], Difference::Same);
    assert_eq!(scene.frame(Side::A).pin_for(Id(7)).unwrap().sesno, 10);
    assert_eq!(scene.frame(Side::B).pin_for(Id(7)).unwrap().sesno, 15);
}
#[test]
fn previous_geometry_requires_matching_scope_revision_membership_and_source() {
    let mut prior = fixture(&[(2, 7, 0.)]);
    Arc::make_mut(&mut prior.manifest).pin.sesno = 644;
    let mut current = fixture(&[]);
    Arc::make_mut(&mut current.manifest).pin.sesno = 645;
    let tree = Arc::make_mut(&mut current.tree);
    tree.previous = Some(644);
    tree.changes.push(Change {
        refno: Id(7),
        name: None,
        noun: "FTUB".to_owned(),
        kind: "left".to_owned(),
        before_owner: Some(Id(2)),
        after_owner: None,
        source_dbnum: None,
        attributes: vec![],
    });
    let resolve = |f: &Frame, prev: &Frame, id: Id| {
        OutlineState::resolve(
            &Scene::new(12, None, Arc::new(f.clone())),
            id,
            Arc::new(prev.clone()),
        )
    };
    assert_eq!(
        resolve(&current, &prior, Id(7))
            .ready()
            .unwrap()
            .objects()
            .count(),
        1
    );
    assert!(matches!(
        resolve(&current, &prior, Id(9)),
        OutlineState::None
    ));
    for kind in ["deleted", "tombstone", "left"] {
        Arc::make_mut(&mut current.tree).changes[0].kind = kind.into();
        assert!(resolve(&current, &prior, Id(7)).ready().is_some());
    }
    let mut wrong = prior.clone();
    Arc::make_mut(&mut wrong.manifest)
        .pin
        .revision
        .push_str("-other");
    assert!(matches!(
        resolve(&current, &wrong, Id(7)),
        OutlineState::Unavailable
    ));
    let mut wrong = prior.clone();
    wrong.scope = if prior.scope == Scope::Own {
        Scope::Subtree
    } else {
        Scope::Own
    };
    assert!(matches!(
        resolve(&current, &wrong, Id(7)),
        OutlineState::Unavailable
    ));
    let pin = Pin {
        archive_sesno: None,
        dbnum: 7998,
        sesno: 647,
        revision: "foreign".into(),
    };
    let tree = Arc::make_mut(&mut current.tree);
    tree.changes[0].source_dbnum = Some(7998);
    tree.previous_sources.insert(7998, pin.clone());
    assert!(matches!(
        resolve(&current, &prior, Id(7)),
        OutlineState::Unavailable
    ));
    Arc::make_mut(&mut prior.manifest).sources.insert(7998, pin);
    assert!(resolve(&current, &prior, Id(7)).ready().is_some());
    Arc::make_mut(&mut prior.manifest)
        .sources
        .get_mut(&7998)
        .unwrap()
        .sesno += 1;
    assert!(matches!(
        resolve(&current, &prior, Id(7)),
        OutlineState::Unavailable
    ));
}

#[test]
fn range_picker_has_two_endpoints_and_stays_inside_the_scene() {
    for width in [390., 1000., 1600.] {
        let ctx = egui::Context::default();
        let mut s = Studio::default();
        s.timeline = Some(Arc::new(Timeline {
            root: Id(1),
            noun: "SITE".into(),
            db: 8000,
            unit: None,
            scope: Scope::Subtree,
            warnings: vec![],
            saves: [1, 3, 5, 6, 10]
                .into_iter()
                .map(|sesno| Save {
                    sesno,
                    ..Default::default()
                })
                .collect(),
        }));
        s.range_picker = Some(RangePicker::new(
            s.timeline.as_deref().unwrap(),
            Some((3, 6)),
        ));
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 675.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let _ = show(ui, &mut s);
                },
            );
            output.textures_delta.clear();
        }
        let rect = |key: &str| {
            let [x, y, w, h] = s.inline.bounds[key];
            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
        };
        assert!(rect("viewport").contains_rect(rect("popover")));
        assert!(rect("popover").contains_rect(rect("applyRange")));
        assert!(!rect("firstSave").intersects(rect("lastSave")));
        assert!(rect("rangeStart").width() > 200.);
        assert_eq!(
            s.range_picker
                .as_ref()
                .unwrap()
                .resolve(s.timeline.as_deref().unwrap())
                .unwrap(),
            (3, 6)
        );
    }
}

#[test]
fn partial_tree_requires_membership_evidence_before_classifying_a_lost_tube() {
    let first = fixture(&[(42, 42, 0.)]);
    let mut later = fixture(&[]);
    let tree = Arc::make_mut(&mut later.tree);
    tree.partial = true;
    tree.total = 4097;
    for i in 1..=4096 {
        let id = if i == 1 { Id(1) } else { Id(10000 + i) };
        tree.add(Node {
            refno: id,
            name: None,
            noun: "BOX".into(),
            parent: (i > 1).then_some(Id(1)),
            unit: None,
            source_dbnum: None,
            has_children: i == 1,
        })
        .unwrap();
    }
    assert!(later.needs_membership_from(&first));
    assert_eq!(later.node_presence(Id(42)), NodePresence::Unread);
    assert!(!differences(&first, &later).contains_key(&Id(42)));
    assert!(!differences(&later, &first).contains_key(&Id(42)));
    let mut missing = later.clone();
    Arc::make_mut(&mut missing.tree).membership = Arc::new(Default::default());
    missing
        .tree
        .membership
        .set(
            missing
                .tree
                .nodes
                .keys()
                .copied()
                .chain([Id(9000)])
                .collect(),
        )
        .unwrap();
    assert_eq!(differences(&first, &missing)[&Id(42)], Difference::Deleted);
    assert_eq!(differences(&missing, &first)[&Id(42)], Difference::Added);
    later
        .tree
        .membership
        .set(later.tree.nodes.keys().copied().chain([Id(42)]).collect())
        .unwrap();
    assert!(!later.needs_membership_from(&first));
    assert_eq!(differences(&first, &later)[&Id(42)], Difference::Modified);
    assert_eq!(differences(&later, &first)[&Id(42)], Difference::Modified);
    let loaded = Arc::make_mut(&mut later.tree);
    loaded
        .add(Node {
            refno: Id(42),
            name: None,
            noun: "BRAN".into(),
            parent: Some(Id(1)),
            unit: Some(Id(42)),
            source_dbnum: None,
            has_children: false,
        })
        .unwrap();
    loaded.partial = false;
    assert_eq!(differences(&first, &later)[&Id(42)], Difference::Modified);
}

#[test]
fn paged_manifest_already_proves_delivery_root_presence() {
    let first = fixture(&[(42, 42, 0.)]);
    let mut later = fixture(&[]);
    Arc::make_mut(&mut later.tree).partial = true;
    Arc::make_mut(&mut later.manifest).units.push(Member {
        unit_refno: Id(42),
        noun: "BRAN".into(),
        owner: Some(Id(1)),
        reuse_base: false,
        source_dbnum: None,
    });
    assert!(!later.needs_membership_from(&first));
    assert_eq!(differences(&first, &later)[&Id(42)], Difference::Modified);
}

#[test]
fn review_counts_checked_units_not_estimates_or_primitives() {
    let mut a = fixture(&[(2, 7, 0.), (2, 8, 0.), (4, 9, 1.)]);
    let mut b = fixture(&[(2, 7, 0.), (2, 8, 0.), (4, 9, 1.)]);
    Arc::make_mut(&mut a.manifest).pin.sesno = 10;
    let mut summary = Summary {
        dbnum: 8000, refno: Id(1), a: 10, b: 15, scope: "subtree".into(),
        units: UnitCount { total: 2, changed: 2, complete: true },
        needs_confirm: false, stats: Default::default(), warnings: vec![], groups: vec![],
    };
    for id in [Id(2), Id(4)] {
        summary.groups.push(Group {
            unit_root: Some(id), unit_name: None, unit_noun: None, geometry_changed: true,
            rows: vec![], rows_truncated: 0, counts: Default::default(),
        });
        for f in [&mut a, &mut b] {
            Arc::make_mut(&mut f.manifest).units.push(Member {
                unit_refno: id, owner: None, noun: "EQUI".into(), reuse_base: false, source_dbnum: None,
            });
        }
    }
    let pair = |x: &Frame, y: &Frame| Scene::new(1, Some(Arc::new(x.clone())), Arc::new(y.clone()));
    assert_eq!(summary.review(&pair(&a,&b)), Some(GeometryReview { checked:2, changed:0, remaining:0 }));
    Arc::make_mut(b.units.get_mut(&Id(2)).unwrap()).primitives[0].world[12] = 5.;
    b.units.remove(&Id(4));
    assert_eq!(summary.review(&pair(&a,&b)), Some(GeometryReview { checked:1, changed:1, remaining:1 }));
    Arc::make_mut(&mut b.manifest).pin.revision = "other".into();
    assert!(summary.review(&pair(&a,&b)).is_none());
}
