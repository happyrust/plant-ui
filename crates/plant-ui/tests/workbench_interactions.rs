use egui::{
    Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, TextureId, pos2,
    vec2,
};
use plant_ui::{
    Cmd, RefU64,
    mbd::*,
    style::tokens::{Density, Tokens},
    vm::*,
    workbench,
};

#[allow(clippy::field_reassign_with_default)]
fn make_vm() -> WorkbenchVm {
    let mut vm = WorkbenchVm::default();
    vm.project = "演示工程".into();
    vm.project_code = "SIM".into();
    vm.user = "检查员".into();
    vm.data_source_ok = true;
    vm.element_count = 8;
    let mut rows = Vec::new();
    for (j, (name, noun, depth, expand)) in [
        ("/PLANT-A", "SITE", 0, Some(true)),
        ("/PIPING", "ZONE", 1, Some(true)),
        ("/PL-101", "PIPE", 2, Some(true)),
        ("/PL-101/B1", "BRAN", 3, Some(true)),
        ("A15", "ELBO", 4, None),
        ("A16", "VALV", 4, None),
        ("/PL-101/B2", "BRAN", 3, Some(false)),
        ("/PUMP-201", "EQUI", 1, None),
    ]
    .into_iter()
    .enumerate()
    {
        let id = RefU64((24381u64 << 32) + 145015 + j as u64);
        rows.push(TreeRowVm {
            path_id: j as u64 + 1,
            refno: id,
            name: name.into(),
            full_name: name.into(),
            noun: noun.into(),
            depth,
            expandable: expand,
            dimension_branch: if (3..=5).contains(&j) {
                Some(RefU64((24381u64 << 32) + 145018))
            } else {
                None
            },
            loading: false,
            visibility: RowVisibility::Shown,
            next_visible: false,
            parent: None,
            group: None,
            unresolved: 0,
            load_failed: false,
            visibility_unknown: false,
            group_view_unsupported: false,
        });
    }
    vm.tree = TreeVm::Ready(rows);
    vm.view3d = Some(View3dVm {
        texture: TextureId::User(0),
        size: vec2(1200., 700.),
        live: true,
        measurement_active: false,
        camera_rot: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        axis_labels: [None; 3],
        grid_cell_mm: 1000.,
        dimension_labels: vec![],
        dimension_projection: Some(Projection {
            clip_from_mm: [
                [1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
                [0., 0., 0., 1.],
            ],
            obstacles_mm: Default::default(),
        }),
        hole_labels: vec![],
        background: None,
        line_layers: Default::default(),
        stats: None,
    });
    vm
}
fn data() -> DimensionsVm {
    let records = [
        (Kind::Linear, "1200", 0.0, 0.0),
        (Kind::Tag, "A15", 0.36, 0.28),
        (Kind::Tag, "A16", 0.38, -0.24),
        (Kind::Weld, "W01", 0.65, 0.05),
        (Kind::Linear, "850", 0.25, -0.46),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (kind, text, x, y))| Record {
        id: format!("sample-{i}"),
        label: Some(Label {
            anchor: [x, y, 0.5],
            text: text.into(),
        }),
        kind,
        category: kind,
        presentation: Presentation::Plain,
        lines: vec![],
        detail: false,
        companion_of: None,
        function: None,
        isoline: Some(if i < 3 { 1 } else { 2 }),
        object: Some(RefU64((24381u64 << 32) + 145018 + i as u64)),
        height_mm: None,
        text_dir: None,
        text_up: None,
    })
    .collect();
    DimensionsVm::Ready(DimensionsDataVm {
        refno: RefU64((24381u64 << 32) + 145018),
        primitives: 5,
        drawing: Drawing {
            records,
            bounds_mm: Some([[-1., -1., 0.], [1., 1., 1.]]),
            ..Default::default()
        }
        .into(),
        ..Default::default()
    })
}
struct Scene {
    ctx: Context,
    vm: WorkbenchVm,
    wb: workbench::WorkbenchState,
    queue: plant_ui::task_queue::Vm,
    sz: egui::Vec2,
    view: bool,
    tm: f64,
    items: Vec<(String, Rect, Rect)>,
    commands: Vec<Cmd>,
    copies: Vec<String>,
}
fn collect(s: &Shape, clip: Rect, items: &mut Vec<(String, Rect, Rect)>) {
    match s {
        Shape::Text(t) => {
            let r = Rect::from_min_size(t.pos, t.galley.size());
            if clip.intersects(r) {
                items.push((t.galley.text().to_string(), r, clip));
            }
        }
        Shape::Vec(v) => {
            for a in v {
                collect(a, clip, items)
            }
        }
        _ => (),
    }
}
impl Scene {
    fn new(view: bool, w: f32, h: f32) -> Self {
        let ctx = Context::default();
        let (fonts, _) = plant_ui::fonts::definitions();
        ctx.set_fonts(fonts);
        plant_ui::style::theme_tokens::set_weight_families_ready(true);
        plant_ui::style::theme_tokens::apply(&ctx, &Tokens::light(), Density::Standard);
        let mut vm = make_vm();
        if view {
            vm.dimensions = data();
        }
        Self {
            ctx,
            vm,
            wb: Default::default(),
            queue: Default::default(),
            sz: vec2(w, h),
            view,
            tm: 0.,
            items: vec![],
            commands: vec![],
            copies: vec![],
        }
    }
    fn frame(&mut self, events: Vec<Event>, m: Modifiers, _name: &str) -> Vec<Cmd> {
        self.tm += 0.05;
        let mut events = events;
        events.insert(0, Event::ModifiersChanged(m));
        let ri = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), self.sz)),
            time: Some(self.tm),
            predicted_dt: 0.05,
            events,
            focused: true,
            ..Default::default()
        };
        let t = Tokens::light();
        let d = Density::Standard;
        let mut cmds = vec![];
        let mut out = self.ctx.run_ui(ri, |ui| {
            if self.view {
                workbench::view3d::show(ui, &t, d, &self.vm, &mut cmds)
            } else {
                cmds.extend(workbench::show(
                    ui,
                    &t,
                    d,
                    &self.vm,
                    &self.queue,
                    &mut self.wb,
                ));
            }
        });
        self.items.clear();
        for cs in &out.shapes {
            collect(&cs.shape, cs.clip_rect, &mut self.items);
        }
        for o in &out.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = o {
                self.copies.push(text.clone())
            }
        }
        self.commands.extend(cmds.iter().cloned());
        out.textures_delta.clear();
        cmds
    }
    fn wait(&mut self, frames: u32) {
        for _ in 0..frames {
            self.frame(vec![], Modifiers::NONE, "");
        }
    }

    fn locate(&self, s: &str) -> Option<Pos2> {
        self.items
            .iter()
            .find(|(v, r, c)| v == s && c.contains(r.center()))
            .map(|(_, r, _)| r.center())
            .or_else(|| {
                self.items
                    .iter()
                    .find(|(v, r, c)| v.contains(s) && c.contains(r.center()))
                    .map(|(_, r, _)| r.center())
            })
    }
    fn click(&mut self, p: Pos2, m: Modifiers, b: PointerButton) {
        self.frame(vec![Event::PointerMoved(p)], m, "");
        for pressed in [true, false] {
            self.frame(
                vec![Event::PointerButton {
                    pos: p,
                    button: b,
                    pressed,
                    modifiers: m,
                }],
                m,
                "",
            );
        }
        self.wait(3);
    }
    fn tap(&mut self, s: &str) {
        if let Some(p) = self.locate(s) {
            self.click(p, Modifiers::NONE, PointerButton::Primary)
        } else {
            panic!("not found {s}")
        }
    }
    fn key(&mut self, key: Key, m: Modifiers) {
        for pressed in [true, false] {
            self.frame(
                vec![Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: m,
                }],
                m,
                "",
            );
        }
        self.wait(2);
    }
    fn input(&mut self, s: &str) {
        self.frame(vec![Event::Text(s.into())], Modifiers::NONE, "");
        self.wait(4)
    }
}

fn spatial() -> Scene {
    use plant_ui::{
        room_range::{Origin, Query},
        room_tree::{RoomNodeId, RoomTreeNode, TreeResponse},
    };
    let mut s = Scene::new(false, 1600., 1000.);
    let a = RefU64((24381u64 << 32) + 145019);
    let b = RefU64((24381u64 << 32) + 145020);
    let r = &mut s.vm.room_range;
    r.query = Some(Query::default());
    r.input = Some((1, Origin::Point([0.; 3])));
    r.serial = 1;
    r.data.all = vec![a, b];
    r.scene_ids = vec![a, b];
    r.summary = "2 房间 · 2 构件".into();
    r.data.tree = Some(TreeResponse {
        tree_revision: None,
        match_revision: None,
        room_intersections: None,
        total_count: 2,
        total_tube_count: None,
        tubes_truncated: false,
        leaves_inline: true,
        leaf_cap: 100,
        leaf_count: 2,
        inlined: None,
        delivery_unit_types: vec![],
        rooms: vec![],
        warnings: vec![],
    });
    for (i, title) in ["A101", "B202"].into_iter().enumerate() {
        let room = RefU64((24381u64 << 32) + 144000 + i as u64);
        let elem = if i == 0 { a } else { b };
        let mut row = RoomTreeNode {
            id: RoomNodeId::Room(room),
            label: title.into(),
            meta: "1 个构件".into(),
            hover: format!("房间 {title}"),
            noun: "ROOM".into(),
            refno: None,
            count: Some(1),
            tube_count: None,
            leaves_inline: true,
            leaf_selector: None,
            children: vec![],
            distance: None,
            shared_rooms: None,
            tags: vec![],
            tube: None,
        };
        let mut leaf = row.clone();
        leaf.id = RoomNodeId::Element { room, refno: elem };
        leaf.label = format!("PL-{}", 101 + i);
        leaf.noun = "ELBO".into();
        leaf.refno = Some(elem);
        leaf.hover = leaf.label.clone();
        leaf.meta = "ELBO".into();
        row.children.push(leaf);
        r.nodes.push(row);
    }
    s.wait(6);
    s.wb.focus(workbench::Pane::SpatialQuery);
    s.wait(5);
    s.tap("收起查询条件");
    s.tap("查找房间号");
    s
}

fn ctrl() -> Modifiers {
    Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    }
}
fn selected() -> Scene {
    let mut s = Scene::new(false, 1600., 1000.);
    s.wait(6);
    s.tap("A15");
    let selection = s
        .commands
        .iter()
        .find_map(|cmd| {
            if let Cmd::SetSelection(v) = cmd {
                Some(v.clone())
            } else {
                None
            }
        })
        .unwrap();
    s.vm.selection = selection;
    s.wait(5);
    s.commands.clear();
    s
}

#[test]
fn tree_keys_keep_the_model_target_after_properties_open() {
    let mut s = selected();
    for key in [Key::F, Key::H, Key::V] {
        s.key(key, Modifiers::NONE);
    }
    let id = s.vm.selection.primary().unwrap();
    let relevant: Vec<_> = s
        .commands
        .into_iter()
        .filter(|c| matches!(c, Cmd::FocusTreeScope(_) | Cmd::Model(_)))
        .collect();
    assert_eq!(
        relevant,
        [
            Cmd::FocusTreeScope(id),
            Cmd::Model(plant_ui::ModelAction::SetVisible {
                refnos: vec![id],
                visible: false
            }),
            Cmd::Model(plant_ui::ModelAction::SetVisible {
                refnos: vec![id],
                visible: true
            })
        ]
    );
}
#[test]
fn tab_navigation_leaves_the_tree_shortcut_context() {
    let mut s = selected();
    s.key(Key::Tab, Modifiers::NONE);
    for key in [Key::H, Key::V, Key::F] {
        s.key(key, Modifiers::NONE);
    }
    assert!(
        !s.commands
            .iter()
            .any(|cmd| matches!(cmd, Cmd::FocusTreeScope(_) | Cmd::Model(_)))
    );
}

#[test]
fn escape_with_a_host_dialog_does_not_close_the_tree_filter() {
    let mut s = selected();
    s.key(Key::F, ctrl());
    s.input("PUMP");
    s.vm.shortcuts_blocked = true;
    s.commands.clear();
    s.key(Key::Escape, Modifiers::NONE);
    assert!(!s.commands.iter().any(|cmd| matches!(
        cmd, Cmd::FilterTree(query, _) if query.is_empty()
    )));
    assert!(s.locate("PUMP").is_some());
}

#[test]
fn an_in_flight_ime_preedit_holds_the_tree_filter_open_on_escape() {
    let mut s = selected();
    s.key(Key::F, ctrl());
    s.wait(3);
    s.commands.clear();
    s.frame(
        vec![Event::Ime(egui::ImeEvent::Preedit {
            text: "泵".into(),
            active_range_chars: None,
        })],
        Modifiers::NONE,
        "",
    );
    assert!(
        !s.commands
            .iter()
            .any(|cmd| matches!(cmd, Cmd::FilterTree(..)))
    );
    s.key(Key::Escape, Modifiers::NONE);
    assert!(s.locate("仅已加载").is_some());
    assert!(
        !s.commands
            .iter()
            .any(|cmd| matches!(cmd, Cmd::FilterTree(..)))
    );
    s.key(Key::Escape, Modifiers::NONE);
    assert!(s.locate("仅已加载").is_none());
}

#[test]
fn tree_filter_only_dispatches_committed_ime_text() {
    let mut s = selected();
    s.key(Key::F, ctrl());
    s.input("P");
    s.commands.clear();
    for event in [
        egui::ImeEvent::Preedit {
            text: "beng".into(),
            active_range_chars: None,
        },
        egui::ImeEvent::Commit("泵".into()),
    ] {
        s.frame(vec![Event::Ime(event)], Modifiers::NONE, "");
        s.wait(2);
    }
    let terms: Vec<_> = s
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            Cmd::FilterTree(query, _) => Some(query.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(terms, ["P泵"]);
}

#[test]
fn restoring_after_reconnect_does_not_recover_a_previous_project_filter() {
    let mut s = selected();
    s.key(Key::F, ctrl());
    s.input("PUMP");
    s.wb.suspend_tree_filter();
    s.wb.finish_tree_location(false);
    s.wb.end_tree_filter();
    s.vm = make_vm();
    s.vm.project = "其他工程".into();
    s.wb.finish_tree_location(true);
    s.wait(5);
    assert!(s.locate("名称、类型或参考号").is_some());
    assert!(!s.items.iter().any(|(text, _, _)| text == "PUMP"));
    assert!(s.locate("仅已加载").is_none());
    assert!(s.locate("恢复筛选").is_none());
}

#[test]
fn another_panel_taking_isolation_preserves_only_selection_undo() {
    let mut s = selected();
    let original = s.vm.selection.clone();
    s.key(Key::F, ctrl());
    s.input("PL-101");
    let TreeVm::Ready(rows) = make_vm().tree else {
        panic!()
    };
    let (rows, ids) = workbench::tree::filtered_rows(rows, "PL-101");
    s.vm.tree = TreeVm::Ready(rows);
    s.vm.tree_filter = "PL-101".into();
    s.vm.tree_matches = ids.clone();
    s.wait(3);
    s.tap("全选");
    s.vm.selection = Selection::from_ordered(&ids);
    s.wait(3);
    s.tap("隐藏其他");
    assert!(s.commands.contains(&Cmd::IsolateTreeMatches(ids)));
    s.vm.isolated = true;
    s.wb.suspend_tree_filter();
    s.wb.release_filter_isolation();
    s.wb.finish_tree_location(true);
    s.wait(4);
    s.commands.clear();
    s.tap("撤销");
    assert!(s.commands.contains(&Cmd::SetSelection(original)));
    assert!(
        !s.commands
            .contains(&Cmd::Model(plant_ui::ModelAction::ExitIsolate))
    );
}

#[test]
fn a_new_origin_clears_explicit_all_even_before_the_new_query_runs() {
    let mut s = spatial();
    s.input("A101");
    s.tap("全部结果 2");
    s.vm.room_range
        .input(plant_ui::room_range::Origin::Point([1., 2., 3.]));
    s.wait(5);
    assert!(s.locate("复制全部结果编号 2").is_none());
    assert!(s.locate("复制筛选结果编号 1").is_some());
}

#[test]
fn incomplete_identifier_does_not_target_every_room() {
    let mut s = spatial();
    s.input("=");
    s.tap("复制筛选结果编号 0");
    s.tap("仅显示 0");
    assert!(s.copies.is_empty());
    assert!(
        !s.commands
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Spatial(plant_ui::room_range::Action::Scene(_))))
    );
}

#[test]
fn no_drawable_room_does_not_implicitly_select_all_ids() {
    let mut s = spatial();
    s.vm.room_range.nodes.clear();
    s.vm.room_range.revision += 1;
    s.wait(4);
    s.tap("隐藏 0");
    s.tap("复制筛选结果编号 0");
    assert!(s.copies.is_empty());
    assert!(s.locate("全部结果 2").is_some());
}

#[test]
fn editor_does_not_forward_selection_keys() {
    let mut s = selected();
    s.key(Key::F, ctrl());
    s.wait(3);
    for key in [Key::H, Key::V, Key::F] {
        s.key(key, Modifiers::NONE)
    }
    assert!(
        !s.commands
            .iter()
            .any(|c| matches!(c, Cmd::FocusTreeScope(_) | Cmd::Model(_)))
    );
}
#[test]
fn blocked_keys_do_not_change_selection() {
    let mut s = selected();
    s.vm.shortcuts_blocked = true;
    s.wait(2);
    for k in [Key::F, Key::H, Key::V] {
        s.key(k, Modifiers::NONE)
    }
    assert!(
        !s.commands
            .iter()
            .any(|c| matches!(c, Cmd::FocusTreeScope(_) | Cmd::Model(_)))
    );
}
#[test]
fn single_room_keeps_one_model_and_one_identifier() {
    let mut s = spatial();
    s.input("A101");
    s.tap("仅显示 1");
    s.tap("复制筛选结果编号 1");
    assert_eq!(s.copies, ["24381/145019"]);
    assert!(s.commands.iter().any(|c|matches!(c,Cmd::Spatial(plant_ui::room_range::Action::Scene(t)) if t.ids==[s.vm.room_range.data.all[0]] && t.op==plant_ui::room_range::Op::Only)));
}
#[test]
fn zero_results_are_inert_until_explicit_all() {
    let mut s = spatial();
    s.input("ZZZ");
    s.tap("隐藏 0");
    s.tap("复制筛选结果编号 0");
    assert!(s.copies.is_empty());
    assert!(
        !s.commands
            .iter()
            .any(|c| matches!(c, Cmd::Spatial(plant_ui::room_range::Action::Scene(_))))
    );
    s.tap("全部结果 2");
    s.tap("复制全部结果编号 2");
    assert_eq!(s.copies, ["24381/145019\n24381/145020"]);
}
#[test]
fn changing_search_cancels_the_all_results_override() {
    let mut s = spatial();
    s.input("A101");
    s.tap("全部结果 2");
    s.tap("A101");
    s.key(Key::A, ctrl());
    s.input("B202");
    s.tap("复制筛选结果编号 1");
    assert_eq!(s.copies, ["24381/145020"]);
}
#[test]
fn collapsed_rooms_keep_the_same_targets() {
    let mut s = spatial();
    s.input("B202");
    s.tap("收起房间");
    s.tap("复制筛选结果编号 1");
    assert_eq!(s.copies, ["24381/145020"]);
}
#[test]
fn missing_room_details_never_fall_back_to_all() {
    let mut s = spatial();
    s.vm.room_range.nodes[0].leaves_inline = false;
    s.input("A101");
    assert!(s.locate("仅显示").is_none());
    s.tap("补齐明细");
    assert!(
        s.commands
            .contains(&Cmd::Spatial(plant_ui::room_range::Action::Complete))
    );
    assert!(s.copies.is_empty());
}
#[test]
fn filtered_duplicates_are_copied_in_first_seen_order() {
    let mut s = spatial();
    let r = &mut s.vm.room_range;
    let cross = r.nodes[0].children[0].clone();
    r.nodes[1].children.push(cross);
    s.input("房间");
    s.tap("复制筛选结果编号 2");
    assert_eq!(s.copies, ["24381/145019\n24381/145020"]);
}
fn open_short(w: f32, h: f32) -> Scene {
    let mut s = Scene::new(false, w, h);
    s.vm.dimensions = data();
    s.queue.loaded = true;
    s.vm.background_monitoring = true;
    s.vm.queue.known = true;
    s.wait(6);
    s.wb.focus(workbench::Pane::TaskQueue);
    s.wait(4);
    s.wb.toggle_queue_height();
    s.wait(6);
    s.tap("+ 管道标注");
    s.wait(5);
    s.tap("标注明细");
    s.wait(4);
    s.tap("搜索尺寸");
    s.input("1200");
    s
}
fn check_short(w: f32, h: f32) {
    let mut s = open_short(w, h);
    assert!(s.locate("匹配 1 条").is_some());
    assert!(s.locate("长度尺寸  1200").is_some());
    s.tap("整管取景");
    assert!(
        s.commands
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Model(plant_ui::ModelAction::FocusBounds { .. })))
    );
    assert!(
        !s.commands
            .iter()
            .any(|c| matches!(c, Cmd::PickViewport(_) | Cmd::ToggleQueueHeight))
    );
    // 取景让出视口后重新打开，原来的查询与结果必须还在。
    s.tap("+ 管道标注");
    assert!(s.locate("匹配 1 条").is_some());
    assert!(s.locate("长度尺寸  1200").is_some());
    s.wb.toggle_queue_height();
    s.wait(6);
    assert!(s.locate("长度尺寸  1200").is_some());
}
#[test]
fn laptop_details_remain_reachable() {
    check_short(1366., 768.)
}
#[test]
fn short_details_remain_reachable() {
    check_short(1024., 620.)
}
#[test]
fn popup_close_does_not_remove_annotations() {
    let mut s = open_short(1366., 768.);
    let pos = s
        .items
        .iter()
        .filter(|(v, r, _)| v == "×" && r.left() > 250. && r.left() < 700.)
        .min_by(|a, b| a.1.top().total_cmp(&b.1.top()))
        .unwrap()
        .1
        .center();
    s.click(pos, Modifiers::NONE, PointerButton::Primary);
    s.wait(4);
    assert!(s.locate("+ 管道标注").is_some());
    assert!(!s.commands.contains(&Cmd::ClearPipeDimensions));
}
#[test]
fn popup_does_not_pass_wheel_to_camera() {
    let mut s = open_short(1366., 768.);
    s.commands.clear();
    let p = s.locate("长度尺寸  1200").unwrap();
    s.frame(
        vec![
            Event::PointerMoved(p),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -90.),
                modifiers: Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ],
        Modifiers::NONE,
        "",
    );
    s.wait(4);
    assert!(!s.commands.iter().any(|c| matches!(c, Cmd::Camera(_))));
}
#[test]
fn matching_caption_keeps_the_existing_search() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(6);
    s.tap("标注明细");
    s.tap("搜索尺寸");
    s.input("1200");
    s.click(pos2(600., 350.), Modifiers::NONE, PointerButton::Primary);
    assert!(s.locate("匹配 1 条").is_some());
    assert!(s.locate("取消高亮").is_some());
}
#[test]
fn jumping_outside_search_recovers_old_match() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(6);
    s.tap("标注明细");
    s.tap("搜索尺寸");
    s.input("A15");
    s.click(pos2(600., 350.), Modifiers::NONE, PointerButton::Primary);
    s.tap("返回筛选结果");
    assert!(s.locate("匹配 1 条").is_some());
    assert!(s.locate("位号与标高  A15").is_some());
}
#[test]
fn filtered_highlight_is_transient() {
    let mut s = Scene::new(true, 1200., 700.);
    if let DimensionsVm::Ready(data) = &mut s.vm.dimensions {
        for r in &mut std::sync::Arc::make_mut(&mut data.drawing).records {
            if r.kind == Kind::Tag {
                r.kind = Kind::Text;
                r.category = Kind::Text;
            }
        }
    }
    s.wait(6);
    s.tap("只看长度");
    s.tap("标注明细");
    s.tap("辅助文字  A15");
    assert!(s.locate("显示 3  隐藏 2").is_some());
    s.tap("取消高亮");
    assert!(s.locate("显示 2  隐藏 3").is_some());
}
#[test]
fn explicit_refresh_emits_only_refresh() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(6);
    s.tap("刷新");
    let id = s.vm.dimensions.refno().unwrap();
    assert!(s.commands.contains(&Cmd::RefreshPipeDimensions(id)));
    assert!(!s.commands.contains(&Cmd::ShowPipeDimensions(id)));
}
#[test]
fn same_branch_can_be_reopened_without_losing_search() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(6);
    s.tap("标注明细");
    s.tap("搜索尺寸");
    s.input("1200");
    s.tap("− 管道标注");
    s.vm.dimensions_open += 1;
    s.wait(4);
    assert!(s.locate("匹配 1 条").is_some());
}
#[test]
fn switching_to_empty_tree_results_retains_undo() {
    let mut s = Scene::new(false, 1600., 1000.);
    s.wait(5);
    s.key(Key::F, ctrl());
    s.input("PL-101");
    let TreeVm::Ready(rows) = make_vm().tree else {
        panic!()
    };
    let (visible, ids) = workbench::tree::filtered_rows(rows, "PL-101");
    s.vm.tree = TreeVm::Ready(visible);
    s.vm.tree_filter = "PL-101".into();
    s.vm.tree_matches = ids;
    s.wait(4);
    s.tap("全选");
    s.vm.selection = Selection::from_ordered(&s.vm.tree_matches);
    s.tap("PL-101");
    s.key(Key::A, ctrl());
    s.input("ZZZ");
    s.vm.tree_filter = "ZZZ".into();
    s.vm.tree_matches.clear();
    s.vm.tree = TreeVm::Ready(vec![]);
    s.wait(5);
    s.tap("撤销");
    assert!(
        s.commands
            .contains(&Cmd::SetSelection(Selection::default()))
    );
}

#[test]
fn closing_details_via_escape_keeps_the_drawing() {
    let mut s = open_short(1366., 768.);
    s.key(Key::Escape, Modifiers::NONE);
    if s.locate("+ 管道标注").is_none() {
        s.key(Key::Escape, Modifiers::NONE);
    }
    assert!(s.locate("+ 管道标注").is_some());
    assert!(!s.commands.contains(&Cmd::ClearPipeDimensions));
}

#[test]
fn busy_refresh_does_not_issue_another_request() {
    let mut s = Scene::new(true, 1200., 700.);
    s.vm.dimensions_refreshing = true;
    s.wait(6);
    s.tap("刷新");
    assert!(s.locate("暂时显示上次结果").is_some());
    assert!(
        !s.commands
            .iter()
            .any(|c| matches!(c, Cmd::RefreshPipeDimensions(_)))
    );
}

#[test]
fn failed_refresh_keeps_previous_search_and_retries_explicitly() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(5);
    s.tap("标注明细");
    s.tap("搜索尺寸");
    s.input("1200");
    s.vm.dimensions_refresh_error = Some("服务暂时不可达".into());
    s.wait(4);
    assert!(s.locate("匹配 1 条").is_some());
    s.tap("重试刷新");
    assert!(s.commands.contains(&Cmd::RefreshPipeDimensions(
        s.vm.dimensions.refno().unwrap()
    )));
}

#[test]
fn search_headers_cannot_collapse_the_result() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(6);
    s.tap("标注明细");
    s.tap("搜索尺寸");
    s.input("1200");
    s.tap("直段 1");
    assert!(s.locate("长度尺寸  1200").is_some());
}

#[test]
fn clearing_selection_does_not_toggle_the_other_category() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(6);
    s.tap("只看长度");
    s.tap("标注明细");
    s.tap("位号与标高  A15");
    s.tap("取消高亮");
    assert!(
        !s.items
            .iter()
            .any(|(t, r, _)| t == "A16" && r.left() > 400.)
    );
}

#[test]
fn selection_keys_ignore_an_open_command_palette() {
    let mut s = selected();
    s.key(Key::S, Modifiers::NONE);
    s.key(Key::H, Modifiers::NONE);
    assert!(!s.commands.iter().any(|cmd| matches!(cmd, Cmd::Model(_))));
}

#[test]
fn first_failure_retry_uses_the_original_branch() {
    let mut s = Scene::new(true, 1200., 700.);
    let refno = s.vm.dimensions.refno().unwrap();
    s.vm.dimensions = DimensionsVm::Failed {
        refno,
        message: "暂时无法连接".into(),
    };
    s.wait(6);
    s.tap("重试");
    assert_eq!(
        s.commands
            .iter()
            .filter(|c| **c == Cmd::ShowPipeDimensions(refno))
            .count(),
        1
    );
}

#[test]
fn hidden_entries_remain_hidden_when_a_different_row_is_chosen() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(6);
    s.tap("标注明细");
    let p = s.locate("长度尺寸  1200").unwrap();
    let eye = s.items.iter()
        .filter(|(text, rect, clip)| {
            !text.trim().is_empty() && rect.center().x < p.x
                && (rect.center().y - p.y).abs() < 5. && clip.contains(rect.center())
        })
        .map(|(_, rect, _)| rect.center())
        .max_by(|a,b| a.x.total_cmp(&b.x))
        .expect("visibility button left of dimension");
    s.click(eye, Modifiers::NONE, PointerButton::Primary);
    assert!(s.locate("恢复 1 条").is_some());
    s.tap("长度尺寸  850");
    assert!(s.locate("恢复 1 条").is_some());
}

#[test]
fn restore_filter_wakes_the_same_scope() {
    let mut s = Scene::new(false, 1600., 1000.);
    s.wait(6);
    s.key(Key::F, ctrl());
    s.input("PUMP");
    s.wb.suspend_tree_filter();
    s.vm.suspended_tree_filter = Some("PUMP".into());
    s.wait(4);
    s.tap("恢复筛选");
    assert!(s.commands.contains(&Cmd::RestoreTreeFilter));
    s.wb.finish_tree_location(true);
    s.vm.suspended_tree_filter = None;
    s.wait(4);
    assert!(s.locate("PUMP").is_some());
}

#[test]
fn renewed_data_removes_previous_all_scope() {
    let mut s = spatial();
    s.input("A101");
    s.tap("全部结果 2");
    s.vm.room_range.revision += 1;
    s.wait(4);
    s.tap("复制筛选结果编号 1");
    assert_eq!(s.copies, ["24381/145019"]);
}

#[test]
fn explicit_all_means_all_even_if_one_room_is_open() {
    let mut s = spatial();
    s.input("A101");
    s.tap("全部结果 2");
    s.tap("仅显示 2");
    assert!(s.commands.iter().any(|c|matches!(c,Cmd::Spatial(plant_ui::room_range::Action::Scene(t)) if t.ids==s.vm.room_range.data.all)));
}

fn spatial_ids(count: u32) -> plant_ui::room_range::Targets {
    plant_ui::room_range::Targets {
        op: plant_ui::room_range::Op::Only,
        ids: (1..=count)
            .map(|n| RefU64::from_two_nums(24381, n))
            .collect(),
        focus: None,
    }
}

#[test]
fn two_hundred_and_one_requires_confirmation() {
    assert!(spatial_ids(201).needs_confirmation());
}
#[test]
fn two_hundred_is_within_threshold() {
    assert!(!spatial_ids(200).needs_confirmation());
}
#[test]
fn below_threshold_is_direct() {
    assert!(!spatial_ids(199).needs_confirmation());
}
#[test]
fn duplicate_201st_target_does_not_expand_scope() {
    let mut t = spatial_ids(200);
    t.ids.push(t.ids[0]);
    assert!(t.prepare(None));
    assert!(!t.needs_confirmation());
}
#[test]
fn read_only_clipboard_excludes_extra_pipe_root() {
    use plant_ui::room_tree::RoomNodeId;
    let mut s = spatial();
    let r = &mut s.vm.room_range;
    let room = RefU64::from_two_nums(24381, 140000);
    let unit = RefU64::from_two_nums(24381, 145018);
    let mut branch = r.nodes[0].clone();
    branch.id = RoomNodeId::Unit { room, unit };
    branch.refno = Some(unit);
    branch.noun = "BRAN".into();
    r.nodes[0].children = vec![branch];
    s.input("A101");
    s.tap("复制筛选结果编号 1");
    s.tap("仅显示 2");
    assert_eq!(s.copies, ["24381/145019"]);
    assert!(s.commands.iter().any(|cmd| matches!(cmd,Cmd::Spatial(plant_ui::room_range::Action::Scene(t)) if t.ids==[s.vm.room_range.data.all[0],unit])));
}

#[test]
fn refresh_clears_old_record_indices_but_retains_category_preferences() {
    let mut s = Scene::new(true, 1200., 700.);
    s.wait(5);
    s.tap("只看长度");
    s.tap("标注明细");
    s.tap("长度尺寸  1200");
    s.vm.dimensions = data();
    s.wait(6);
    assert!(s.locate("显示 2  隐藏 3").is_some());
    assert!(s.locate("取消高亮").is_none());
}

#[test]
fn busy_refresh_preserves_a_visible_drawing() {
    let mut s = Scene::new(true, 1200., 700.);
    s.vm.dimensions_refreshing = true;
    s.wait(5);
    assert!(s.locate("1200").is_some());
    assert!(s.locate("正在刷新").is_some());
}

#[test]
fn abandoning_a_location_does_not_resurrect_the_previous_query() {
    let mut s = Scene::new(false, 1600., 1000.);
    s.wait(5);
    s.key(Key::F, ctrl());
    s.input("PUMP");
    s.wb.suspend_tree_filter();
    s.wb.finish_tree_location(false);
    s.wb.finish_tree_location(true);
    s.wait(4);
    assert!(s.locate("名称、类型或参考号").is_some());
    assert!(!s.items.iter().any(|(text, _, _)| text == "PUMP"));
    assert!(s.locate("仅已加载").is_none());
}
