//! 模型树的行 id 必须只由 refno 决定，不能跟着行序走。
//!
//! egui 0.35 起，调试构建默认开 `Style::debug.warn_if_rect_changes_id`：一帧结束时它拿
//! 本帧与上一帧的控件矩形对表，同一块矩形换了 id、旧 id 又从这一层消失了，就给那块矩形
//! 描一圈 2px 纯红外边（还发一条 `Widget rect … changed id between passes` 的 warn）。
//!
//! 行 id 若混进了行序，展开一个节点会让**下方每一行**都换号，于是整屏红框闪一下。
//! 这里不看屏幕，直接从一帧的图元里数那种红框：测试跑在调试构建下，与用户看到的是同一条路径。

use aios_core::RefU64;
use egui::epaint::ClippedShape;
use egui::{Context, RawInput, Rect, Shape, pos2, vec2};
use plant_ui::style::tokens::{Density, Tokens};
use plant_ui::vm::{RowVisibility, TreeRowVm, TreeVm, WorkbenchVm};

/// 一帧里 `warn_if_rect_changes_id` 画出的红框。
fn red_boxes(shapes: &[ClippedShape]) -> Vec<String> {
    fn walk(shape: &Shape, out: &mut Vec<String>) {
        match shape {
            // 特征取死：2px、纯红、外描边、无圆角、不填充。别的红色描边不长这样。
            Shape::Rect(r)
                if r.stroke.width == 2.0
                    && r.stroke.color == egui::Color32::RED
                    && r.fill == egui::Color32::TRANSPARENT =>
            {
                out.push(format!("{:?}", r.rect));
            }
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for cs in shapes {
        walk(&cs.shape, &mut out);
    }
    out
}

fn row(refno: u64, depth: u16, name: &str, noun: &str, expandable: Option<bool>) -> TreeRowVm {
    TreeRowVm {
        refno: RefU64(refno),
        depth,
        name: name.to_owned(),
        full_name: name.to_owned(),
        noun: noun.to_owned(),
        expandable,
        loading: false,
        visibility: RowVisibility::Unloaded,
        next_visible: true,
        dimension_branch: None,
        parent: None,
        group: None,
        unresolved: 0,
        path_id: 0,
        load_failed: false,
        visibility_unknown: false,
        group_view_unsupported: false,
    }
}

/// 一棵**整个放得进视口**的小树：SITE + 一个可展开的 EQUI + 若干兄弟。
///
/// 放得进是这条用例的前提：展开只让下方的行往下挪、不把谁挤出虚拟滚动的窗口，
/// 于是「旧 id 全都还在」，egui 那条启发式就不该报。挤出视口的那几行是另一回事
/// ——它们本来就不画了，红框躲不掉，也不是这里要守的性质。
fn tree_rows(kids: Option<u64>) -> Vec<TreeRowVm> {
    let mut rows = vec![
        row(1, 0, "/1CUP-HVACHB", "SITE", Some(true)),
        row(2, 1, "/-RX-CUP-EQUI", "ZONE", Some(true)),
        row(3, 2, "/-RX-CUP-001FA", "EQUI", Some(kids.is_some())),
    ];
    if let Some(n) = kids {
        for k in 0..n {
            rows.push(row(900 + k, 3, &format!("BOX {k}"), "BOX", None));
        }
    }
    for i in 0..12u64 {
        rows.push(row(100 + i, 2, &format!("/-RX-CUP-{i:03}ZV"), "EQUI", None));
    }
    rows
}

fn vm_with(rows: Vec<TreeRowVm>) -> WorkbenchVm {
    WorkbenchVm {
        tree: TreeVm::Ready(rows),
        ..Default::default()
    }
}

/// 展开一个节点，下方的行只是挪位置——不该有任何一行换 id。
///
/// 只守展开这一侧。折叠是另一回事：被收掉的那些行**真的不画了**，它们的 id 必然从这一层
/// 消失，egui 照样会在它们原来的位置描红框；那不是 id 不稳，换什么方案都躲不掉。
#[test]
fn row_ids_survive_expanding_a_node() {
    let ctx = Context::default();
    // 900px / 26px 一行 ≈ 34 行；上面那棵树展开后 28 行，全在视口里。
    let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(360.0, 900.0));
    let collapsed = vm_with(tree_rows(None));
    let expanded = vm_with(tree_rows(Some(12)));

    let mut found: Vec<String> = Vec::new();
    // 前三帧让字体与滚动区状态铺开，之后切展开态。
    for (i, vm) in [
        &collapsed, &collapsed, &collapsed, &expanded, &expanded, &expanded,
    ]
    .into_iter()
    .enumerate()
    {
        let input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let mut cmds = Vec::new();
            plant_ui::workbench::tree::show(ui, &Tokens::light(), Density::Standard, vm, &mut cmds);
        });
        // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
        out.textures_delta.clear();
        let boxes = red_boxes(&out.shapes);
        if !boxes.is_empty() {
            found.push(format!("  第 {i} 帧：{} 行换了 id {boxes:?}", boxes.len()));
        }
    }

    assert!(
        found.is_empty(),
        "模型树展开时有行换了 id（egui 会逐行描红框）：\n{}",
        found.join("\n")
    );
}

/// 通过真实工作台按下、移动、松开，覆盖 ScrollArea 与 dock 的命中逻辑。
#[test]
fn node_drag_uses_the_source_row_and_only_drops_on_increment_targets() {
    use egui::{Event, Key, Modifiers, PointerButton};
    use plant_ui::Cmd;
    use plant_ui::vm::Selection;
    use plant_ui::workbench::{self, Pane, WorkbenchState};

    let site = RefU64::from_two_nums(24384, 103641);
    let other = RefU64::from_two_nums(24381, 22);
    let zone = RefU64::from_two_nums(24384, 101);
    let mut vm = vm_with(vec![
        row(other.0, 0, "/SAME", "SITE", Some(false)),
        row(site.0, 0, "/SAME", "SITE", Some(true)),
        row(zone.0, 1, "/ZONE", "ZONE", None),
    ]);
    vm.selection = Selection::from_ordered(&[site, other]);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };

    for target in [None, Some(Pane::Logs), Some(Pane::IncrementRecords)] {
        let mut state = WorkbenchState::default();
        if let Some(pane) = target {
            state.focus(pane);
        }
        let ctx = Context::default();
        let mut frame = |events| {
            let mut cmds = vec![];
            let mut out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1400., 900.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    cmds.extend(workbench::show(
                        ui,
                        &Tokens::light(),
                        Density::Standard,
                        &vm,
                        &Default::default(),
                        &mut state,
                    ));
                },
            );
            out.textures_delta.clear();
            let labels = out
                .shapes
                .into_iter()
                .filter_map(|item| match item.shape {
                    Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.galley.rect.translate(text.pos.to_vec2()).center(),
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>();
            (cmds, labels)
        };
        frame(vec![]);
        let (_, labels) = frame(vec![]);
        let source = labels
            .iter()
            .filter(|(s, _)| s == "/SAME")
            .nth(1)
            .expect("第二个同名 SITE")
            .1;
        let zone_pos = labels.iter().find(|(s, _)| s == "/ZONE").unwrap().1;
        let outside = pos2(720., 360.);
        let mut drag = |from, cancel| {
            let (mut sent, _) = frame(vec![Event::PointerMoved(from), button(from, true)]);
            let (cmds, labels) = frame(vec![Event::PointerMoved(outside)]);
            sent.extend(cmds);
            let to = match target {
                None => {
                    labels
                        .iter()
                        .find(|(s, _)| s.contains("拖至此处填入"))
                        .expect("临时放置区")
                        .1
                }
                Some(Pane::Logs) => {
                    labels
                        .iter()
                        .find(|(s, _)| s.ends_with("增量记录"))
                        .expect("增量记录页签")
                        .1
                }
                _ => {
                    labels
                        .iter()
                        .find(|(s, _)| s == "增量筛选")
                        .expect("面板")
                        .1
                }
            };
            sent.extend(frame(vec![Event::PointerMoved(to)]).0);
            if cancel {
                sent.extend(
                    frame(vec![Event::Key {
                        key: Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }])
                    .0,
                );
            }
            sent.extend(frame(vec![button(to, false)]).0);
            sent.extend(frame(vec![]).0);
            sent
        };
        assert_eq!(
            drag(source, false),
            [Cmd::ViewNodeChanges(site)],
            "{target:?}"
        );
        assert!(drag(source, true).is_empty());
        if target.is_some() {
            assert_eq!(drag(zone_pos, false), [Cmd::ViewNodeChanges(zone)]);
            assert!(drag(pos2(17., source.y), false).is_empty());
        }
        frame(vec![Event::PointerMoved(source), button(source, true)]);
        frame(vec![Event::PointerMoved(outside)]);
        assert!(frame(vec![button(outside, false)]).0.is_empty());
        frame(vec![Event::PointerMoved(source), button(source, true)]);
        assert_eq!(
            frame(vec![button(source, false)]).0,
            [Cmd::SetSelection(Selection::single(site))]
        );
    }
}
