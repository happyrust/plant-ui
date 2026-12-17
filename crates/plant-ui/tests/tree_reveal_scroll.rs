//! 定位要把目标行滚进视野，三棵树（模型树 / 房间树 / PBS 树）同一条：三维里点选、命令行定位、
//! 「在房间树查看」都走这条路。
//!
//! 目标行的祖先子层是一层层异步回来的，行出现的那一帧树的内容刚比上一帧长出一大截，宿主的滚动请求也只活到
//! 那一帧末尾。egui 0.37 起滚动区带一层物理——越过边界按橡皮筋弹回、之后带着速度滑行——而它定边界用的是
//! 上一帧的内容高度：这一帧直接设的偏移会被当成「拉过头」，弹回一步并留下一个往回的速度，之后几帧顺着它滑回
//! 半路或顶上。连真后端对照时看到的就是树展开了、却不滚到那一行；模拟数据的树整棵放得进视口，那层物理不
//! 生效，一直没露出来。
//!
//! 这里不看屏幕，直接数每一帧画出来的是哪几行。

use aios_core::RefU64;
use egui::epaint::ClippedShape;
use egui::{Context, RawInput, Rect, Shape, Ui, pos2, vec2};
use plant_ui::pbs_tree::{PbsNodeId, PbsNodeKind};
use plant_ui::room_tree::{RoomNodeId, RoomNodeKind};
use plant_ui::style::tokens::{Density, Tokens};
use plant_ui::vm::{
    PbsTreeDataVm, PbsTreeRowVm, PbsTreeVm, RoomTreeDataVm, RoomTreeRowVm, RoomTreeVm,
    RowVisibility, TreeRowVm, TreeVm, WorkbenchVm,
};
use plant_ui::workbench::{pbs_tree, room_tree, tree};

const SCREEN_W: f32 = 360.0;
const SCREEN_H: f32 = 900.0;

/// 定位之前的行数。要比视口长（900 / 26 ≈ 34 行）：内容比视口长，滚动区的橡皮筋才生效。
const ROWS_BEFORE: usize = 60;
/// 目标行所在的子层展开之后的行数。
const ROWS_AFTER: usize = 3_060;
/// 目标行：离两头都远，居中不会被边界夹住。
const TARGET: usize = 2_000;

/// 帧长两档：1/60 秒是正常刷新；0.1 秒是 egui 给滚动物理的步长封的顶，闲时停画之后醒来的第一帧、
/// 装载时的长帧都落在这一档。两档滑回去的距离不同（前者停在半路，后者回到顶上）。
const FRAME_SECONDS: [f32; 2] = [1.0 / 60.0, 0.1];

/// 行名。画出来的文字里只有行名长这样，按它认行号。
fn label(i: usize) -> String {
    format!("R{i:04}")
}

#[derive(Clone, Copy)]
enum Phase {
    /// 定位之前：树还短。
    Before,
    /// 目标行出现的那一帧：内容刚变长，带着滚动请求。
    Asked,
    /// 之后：请求已经被宿主收掉。
    After,
}

impl Phase {
    fn rows(self) -> usize {
        match self {
            Phase::Before => ROWS_BEFORE,
            Phase::Asked | Phase::After => ROWS_AFTER,
        }
    }

    fn asked(self) -> bool {
        matches!(self, Phase::Asked)
    }
}

/// 一帧里画出来的行：（行号，文字中线的 y），从上到下。
fn rows_on_screen(shapes: &[ClippedShape]) -> Vec<(usize, f32)> {
    fn walk(shape: &Shape, clip: Rect, out: &mut Vec<(usize, f32)>) {
        match shape {
            Shape::Text(text) => {
                let Some(i) = text
                    .galley
                    .text()
                    .strip_prefix('R')
                    .and_then(|digits| digits.parse::<usize>().ok())
                else {
                    return;
                };
                let y = text.pos.y + text.galley.size().y / 2.0;
                // 滚出视口的行也会送来图元，只是裁剪框套不住它：那不算画出来。
                if clip.y_range().contains(y) {
                    out.push((i, y));
                }
            }
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for cs in shapes {
        walk(&cs.shape, cs.clip_rect, &mut out);
    }
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

/// 走一遍定位，返回停稳之后最后一帧画出来的行。
fn reveal(dt: f32, mut draw: impl FnMut(&mut Ui, Phase)) -> Vec<(usize, f32)> {
    let ctx = Context::default();
    let mut time = 0.0_f64;
    let mut frame = |phase: Phase| {
        time += f64::from(dt);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(SCREEN_W, SCREEN_H),
            )),
            time: Some(time),
            predicted_dt: dt,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| draw(ui, phase));
        // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
        out.textures_delta.clear();
        rows_on_screen(&out.shapes)
    };

    // 前三帧让字体与滚动区状态铺开。
    let mut shown = Vec::new();
    for _ in 0..3 {
        shown = frame(Phase::Before);
    }
    assert_eq!(
        shown.first().map(|row| row.0),
        Some(0),
        "定位之前树停在顶上（也顺带确认行认得出来）：{shown:?}"
    );

    frame(Phase::Asked);
    // 滚动区的滑行按 0.5 秒的时间常数衰减：给 6 秒，足够停稳。
    for _ in 0..(6.0 / dt).ceil() as usize {
        shown = frame(Phase::After);
    }
    shown
}

fn assert_landed(tree: &str, dt: f32, shown: &[(usize, f32)]) {
    let range = match (shown.first(), shown.last()) {
        (Some(top), Some(bottom)) => format!("{} … {}", label(top.0), label(bottom.0)),
        _ => "（一行都没画）".to_owned(),
    };
    let Some(&(_, y)) = shown.iter().find(|row| row.0 == TARGET) else {
        panic!(
            "{tree}（帧长 {dt} 秒）：定位之后目标行 {} 不在画出来的行里，视野里是 {range}",
            label(TARGET)
        );
    };
    assert!(
        (SCREEN_H * 0.25..=SCREEN_H * 0.75).contains(&y),
        "{tree}（帧长 {dt} 秒）：目标行该在视野中段，实际 y = {y}，视野里是 {range}"
    );
}

fn model_vm(phase: Phase) -> WorkbenchVm {
    let rows = (0..phase.rows())
        .map(|i| TreeRowVm {
            refno: RefU64(i as u64 + 1),
            depth: 0,
            name: label(i),
            full_name: label(i),
            noun: "EQUI".to_owned(),
            expandable: None,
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
        })
        .collect();
    WorkbenchVm {
        tree: TreeVm::Ready(rows),
        tree_reveal: phase.asked().then_some(RefU64(TARGET as u64 + 1)),
        ..Default::default()
    }
}

fn room_vm(phase: Phase) -> WorkbenchVm {
    let id = |i: usize| RoomNodeId::Room(RefU64(i as u64 + 1));
    let rows: Vec<RoomTreeRowVm> = (0..phase.rows())
        .map(|i| RoomTreeRowVm {
            id: id(i),
            kind: RoomNodeKind::Room,
            depth: 0,
            label: label(i),
            meta: String::new(),
            hover: String::new(),
            noun: "ROOM".to_owned(),
            tags: Vec::new(),
            expandable: None,
            loading: false,
            visibility: None,
            next_visible: true,
            selected: false,
            primary: false,
            refno: None,
            count: None,
        })
        .collect();
    WorkbenchVm {
        room_tree: RoomTreeVm::Ready(RoomTreeDataVm {
            total: rows.len(),
            matched: rows.len(),
            rows,
            reveal: phase.asked().then(|| id(TARGET)),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn pbs_vm(phase: Phase) -> WorkbenchVm {
    let id = |i: usize| PbsNodeId(format!("pbs:{i}"));
    let rows = (0..phase.rows())
        .map(|i| PbsTreeRowVm {
            id: id(i),
            kind: PbsNodeKind::Element,
            depth: 0,
            label: label(i),
            meta: String::new(),
            noun: "EQUI".to_owned(),
            expandable: None,
            loading: false,
            visibility: None,
            next_visible: true,
            selected: false,
            primary: false,
            refno: None,
            count: None,
            matched: false,
        })
        .collect();
    WorkbenchVm {
        pbs_tree: PbsTreeVm::Ready(PbsTreeDataVm {
            rows,
            reveal: phase.asked().then(|| id(TARGET)),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// 三个阶段各造一份 Vm，逐帧只读（三千行的树不必每帧重造）。
struct Vms([WorkbenchVm; 3]);

impl Vms {
    fn new(make: fn(Phase) -> WorkbenchVm) -> Self {
        Self([make(Phase::Before), make(Phase::Asked), make(Phase::After)])
    }

    fn at(&self, phase: Phase) -> &WorkbenchVm {
        &self.0[phase as usize]
    }
}

#[test]
fn model_tree_reveal_lands_on_the_row() {
    let vms = Vms::new(model_vm);
    for dt in FRAME_SECONDS {
        let shown = reveal(dt, |ui, phase| {
            let mut cmds = Vec::new();
            tree::show(
                ui,
                &Tokens::light(),
                Density::Standard,
                vms.at(phase),
                &mut cmds,
            );
        });
        assert_landed("模型树", dt, &shown);
    }
}

#[test]
fn room_tree_reveal_lands_on_the_row() {
    let vms = Vms::new(room_vm);
    for dt in FRAME_SECONDS {
        let mut state = room_tree::State::default();
        let shown = reveal(dt, |ui, phase| {
            let mut cmds = Vec::new();
            room_tree::show(
                ui,
                &Tokens::light(),
                Density::Standard,
                vms.at(phase),
                &mut state,
                &mut cmds,
            );
        });
        assert_landed("房间树", dt, &shown);
    }
}

#[test]
fn pbs_tree_reveal_lands_on_the_row() {
    let vms = Vms::new(pbs_vm);
    for dt in FRAME_SECONDS {
        let mut state = pbs_tree::State::default();
        let shown = reveal(dt, |ui, phase| {
            let mut cmds = Vec::new();
            pbs_tree::show(
                ui,
                &Tokens::light(),
                Density::Standard,
                vms.at(phase),
                &mut state,
                &mut cmds,
            );
        });
        assert_landed("PBS 树", dt, &shown);
    }
}
