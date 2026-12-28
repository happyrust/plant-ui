//! Single support inspector shared by the analysis dock and the floating layout.
use super::*;
use crate::room_range::{self as range, Op};
use egui::Color32;

use crate::style::{
    tokens::{Status as Tone, space},
    widgets as kit,
};
mod controls;
use controls::*;
mod diagram;

#[derive(Clone, Default)]
struct Draft {
    ids: String,
    error: String,
    expanded: bool,
    filter: String,
    pending: bool,
}

fn guide(q: &Query) -> (&'static str, &'static str) {
    match (q.operation, q.s2) {
        (0, false) => (
            "哪块圆板最高？",
            "选支架，比较圆板中心的世界 Z。没有圆板时，横臂自由端只能作参考。",
        ),
        (0, true) => (
            "方钢到墙面有多远？",
            "选支架，从每根方钢起端沿三轴正反向找最近表面。Z 轴也查楼板。",
        ),
        (1, _) => (
            "哪块埋板与型钢接触？",
            "选支架，检查型钢与预埋板的表面间隙。容差内的近邻不一定接触。",
        ),
        (2, _) => (
            "从生根点怎样移到板中心？",
            "选支架，从安装节点 A 到板中心 B。偏移 = B − A，按世界轴保留正负号。",
        ),
        (3, _) => (
            "管夹夹住哪一段？",
            "选 HANG 下的 PCLA。先看夹点与管轴，再比管外径、夹具开口和轴向覆盖。",
        ),
        _ => (
            "同一桥架的左右跨度是多少？",
            "选当前支架，沿同一 BRAN 找邻架。左朝 Head，右朝 Tail，量支撑点之间的直线距离。",
        ),
    }
}

fn ink(t: &Tokens, part: &SupportPart) -> Color32 {
    if part.value.is_none() {
        t.text_secondary
    } else if part.pending {
        t.warn
    } else {
        t.success
    }
}

pub(super) fn activate(s: &Session, group: usize, i: usize, cmds: &mut Vec<Cmd>) {
    let Some(g) = s.support.as_ref().and_then(|r| r.groups.get(group)) else {
        return;
    };
    let Some(p) = g.parts.get(i) else { return };
    send(
        cmds,
        Action::SupportFocus(SupportSelection {
            group,
            part: Some(i),
        }),
    );
    if let Some(row) = p.row.and_then(|n| s.preview.get(n)) {
        if let Some(pts) = p.points {
            let mut target = row.clone();
            target.points = pts.to_vec();
            focus(&target, cmds);
        } else {
            focus(row, cmds);
        }
    }
}
fn xyz(p: P) -> String {
    format!("[{:.3}, {:.3}, {:.3}]", p[0], p[1], p[2])
}

fn details(ui: &mut Ui, g: &SupportGroup, t: &Tokens) {
    match &g.kind {
        SupportKind::Anchor { point, fallback } => {
            ui.label(format!("定位点 {}", xyz(*point)));
            if *fallback {
                ui.colored_label(t.warn, "仅供定位：未识别到标准圆板");
            }
        }
        SupportKind::Axes { point } => {
            ui.label(format!("方钢起端 {}", xyz(*point)));
        }
        SupportKind::Plate {
            center,
            contact,
            intersects,
        } => {
            ui.label(format!(
                "板中心 {} · {}",
                xyz(*center),
                if *intersects { "相交" } else { "未相交" }
            ));
            if let Some(p) = contact {
                ui.label(format!("板面测点 {}", xyz(*p)));
            } else {
                ui.weak("无板面测点，仅定位板件；板中心不是接触点。");
            }
        }
        SupportKind::Offset { start, center, .. } => {
            ui.label(format!(
                "A  生根点 {}\nB  板中心 {}",
                xyz(*start),
                xyz(*center)
            ));
        }
        SupportKind::Clamp { fit, implicit, .. } => {
            if *implicit {
                ui.weak("隐式直段的起始构件号不是显式 FTUB。");
            }
            if let Some(f) = fit {
                ui.label(format!(
                    "直径差 {:.3} mm · {} · 轴向{}",
                    (f.opening - f.diameter).abs(),
                    if f.matched {
                        "尺寸匹配"
                    } else {
                        "尺寸不匹配"
                    },
                    if f.overlap { "覆盖" } else { "覆盖不足" }
                ));
            } else {
                ui.colored_label(t.warn, "缺少尺寸证据，不能确认夹持配合");
            }
        }
        SupportKind::Span { point } => {
            ui.label(format!("支撑点 {}", xyz(*point)));
        }
    }
    ui.weak(&g.basis);
}

fn show_results(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    s: &Session,
    draft: &mut Draft,
    cmds: &mut Vec<Cmd>,
) {
    let Some(data) = &s.support else { return };
    let sel = s.support_selection;
    kit::section_header(ui, t, d, "测量结果", "mm");
    if data.partial {
        kit::notice(
            ui,
            t,
            d,
            Tone::Warn,
            "覆盖不完整，可能存在遗漏",
            "请核对数据与覆盖提示。",
        );
    }
    ui.collapsing("查询依据与版本", |ui| {
        ui.label(format!("输入 {} · 世界坐标 / mm", data.source));
        for (db, v) in &data.versions {
            ui.weak(format!("设计库 {db} · 会话 {v}"));
        }
    });
    if data.groups.is_empty() {
        ui.label(if data.partial {
            "数据不足，暂时无法判断"
        } else {
            "当前会话未匹配到对象，未产生读数"
        });
        return;
    }
    let review = data.groups.iter().filter(|g| g.pending).count();
    ui.horizontal_wrapped(|ui| {
        ui.add(kit::status_tag(
            t,
            d,
            &format!("已确认 {}", data.groups.len() - review),
            Tone::Success,
        ));
        ui.add(kit::status_tag(
            t,
            d,
            &format!("待复核 {review}"),
            Tone::Warn,
        ));
        ui.checkbox(&mut draft.pending, "仅待复核");
    });
    ui.horizontal_wrapped(|ui| {
        action(
            ui,
            t,
            d,
            if s.show_preview {
                "隐藏预览"
            } else {
                "显示预览"
            },
            cmds,
            Action::TogglePreview,
        );
        if !s.preview.is_empty() {
            action(ui, t, d, "保留可见结果", cmds, Action::KeepPreview);
        }
        action(
            ui,
            t,
            d,
            "清空结果",
            cmds,
            Action::SetQuery(Box::new(s.query.clone())),
        );
    });
    kit::text_input(
        ui,
        t,
        d,
        ui.scope_id().with("support-filter"),
        &mut draft.filter,
        "筛选编号、类型或数值",
        ui.available_width(),
    );
    let search = draft.filter.trim().to_lowercase();
    let mut shown = 0;
    for (index, g) in data.groups.iter().enumerate() {
        if draft.pending && !g.pending && !g.parts.iter().any(|p| p.pending) {
            continue;
        }
        if !search.is_empty()
            && !format!("{} {} {}", data.source, g.title, g.basis)
                .to_lowercase()
                .contains(&search)
            && !g.parts.iter().any(|p| {
                format!("{} {} {}", p.label, p.reading(), p.reason)
                    .to_lowercase()
                    .contains(&search)
            })
        {
            continue;
        }
        shown += 1;
        ui.push_id(index, |ui| {
            ui.separator();
            let current = index == sel.group;
            let title = format!("{} {}", if g.pending { "!" } else { "✓" }, g.title);
            if ui
                .selectable_label(
                    current,
                    RichText::new(title)
                        .strong()
                        .color(if g.pending { t.warn } else { t.success }),
                )
                .clicked()
            {
                send(
                    cmds,
                    Action::SupportFocus(SupportSelection {
                        group: index,
                        part: None,
                    }),
                );
            }
            if !current && data.groups.len() > 1 {
                return;
            }
            details(ui, g, t);
            for (i, p) in g.parts.iter().enumerate() {
                let selected = current && sel.part == Some(i);
                let response = row_ui(ui, t, d, p, selected);
                if response.clicked() {
                    activate(s, index, i, cmds)
                }

                if p.reason != g.basis {
                    ui.weak(&p.reason);
                }
            }
            let p = sel
                .part
                .and_then(|i| g.parts.get(i))
                .or_else(|| g.parts.iter().find(|p| p.row.is_some()));
            if let Some((idx, row)) = p
                .and_then(|p| p.row)
                .and_then(|n| s.preview.get(n).map(|row| (n, row)))
            {
                let ids: Vec<_> = row.inputs.iter().filter_map(Anchor::id).collect();
                ui.horizontal_wrapped(|ui| {
                    action(
                        ui,
                        t,
                        d,
                        if row.hidden { "显示" } else { "隐藏" },
                        cmds,
                        Action::HidePreview(idx),
                    );
                    if ui.add(kit::button(t, d, "定位")).clicked() {
                        activate(
                            s,
                            index,
                            sel.part.unwrap_or_else(|| {
                                g.parts.iter().position(|p| p.row.is_some()).unwrap_or(0)
                            }),
                            cmds,
                        )
                    }
                    if ui.add(kit::button(t, d, "显示构件")).clicked() {
                        special::scene(cmds, Op::Show, ids.clone())
                    }
                    if ui.add(kit::button(t, d, "隔离")).clicked() {
                        special::scene(cmds, Op::Isolate, ids)
                    }
                    if ui.add(kit::button(t, d, "复制")).clicked() {
                        let readings = g
                            .parts
                            .iter()
                            .map(|p| {
                                format!(
                                    "{} {} · {} · {}",
                                    p.label,
                                    p.reading(),
                                    p.status(),
                                    p.reason
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        copy(
                            ui,
                            format!(
                                "{} {} · {} · 世界坐标 mm\n{readings}\n{}\n{}",
                                SUPPORT[s.query.operation].1,
                                data.source,
                                g.title,
                                g.basis,
                                s.warning
                            ),
                        );
                    }
                });
            }
        });
    }
    if shown == 0 {
        ui.weak("没有符合筛选条件的结果。");
    }
}

pub(in crate::workbench) fn show(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    cmds: &mut Vec<Cmd>,
) {
    let palette = Tokens::of(t.dark);
    let t = &palette;
    ui.painter()
        .rect_filled(ui.available_rect_before_wrap(), 0., t.bg_panel);
    let s = &vm.measurement;
    if !s.support_active() {
        ui.label("支架定位、对应埋板、埋板偏移、管夹和跨度");
        action(ui, t, d, "打开支吊架计算", cmds, Action::OpenSupport);
        return;
    }
    let key = egui::Id::unique("support-dock-form").with((
        s.generation,
        &vm.project,
        vm.refresh_generation,
    ));
    let mut draft = ui
        .data_mut(|data| data.get_temp::<Draft>(key))
        .unwrap_or_default();
    ui.add_space(d.px(6.));
    let mut q = s.query.clone();
    let sel = s.support_selection;
    let group = s.support.as_ref().and_then(|r| r.groups.get(sel.group));
    let panel = egui::Frame::new().inner_margin(egui::Margin::symmetric(
        d.px(space::S3) as i8,
        d.px(space::S1) as i8,
    ));
    panel.show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("support-panel")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(d.px(space::S2), d.px(space::S2));
                kit::section_header(ui, t, d, "计算项目", "");
                let cols = if ui.available_width() >= d.px(264.) {
                    3
                } else {
                    2
                };
                for (line, items) in SUPPORT.chunks(cols).enumerate() {
                    let count = if items.len() == 1 { cols } else { items.len() };
                    let width = ((ui.available_width()
                        - ui.spacing().item_spacing.x * (count - 1) as f32)
                        / count as f32)
                        .floor();
                    ui.horizontal(|ui| {
                        for (col, (_, name)) in items.iter().enumerate() {
                            let i = line * cols + col;
                            if option(ui, t, d, name, width, i == q.operation) {
                                q.operation = i;
                            }
                        }
                    });
                }
                if q.operation == 0 {
                    let short = ui.available_width() < d.px(245.);
                    let entries = if short {
                        [(false, "S1 圆板"), (true, "S2 方钢")]
                    } else {
                        [(false, "S1 圆板中心"), (true, "S2 方钢与墙距")]
                    };
                    kit::segmented(ui, t, d, &mut q.s2, &entries);
                }
                let (heading, note) = guide(&q);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(heading)
                            .font(Font::strong(d))
                            .color(t.text_primary),
                    );
                    if ui.add(kit::button(t, d, "放大图解")).clicked() {
                        draft.expanded = true;
                    }
                });
                let visible = if q == s.query { group } else { None };
                if let Some(i) = diagram::paint(ui, t, &q, visible, sel.part, false) {
                    activate(s, sel.group, i, cmds)
                }
                ui.label(
                    RichText::new(note)
                        .font(Font::meta(d))
                        .color(t.text_secondary),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.weak(if visible.is_some() {
                        "示意非等比例 · mm"
                    } else {
                        "原理示意 · 非等比例"
                    });
                    ui.colored_label(t.accent, "● 输入");
                    ui.colored_label(t.success, "━ 已确认");
                    ui.colored_label(t.warn, "┄ 待复核");
                });
                if let Some(g) = visible {
                    ui.weak(&g.title);
                    if let Some(p) = sel.part.and_then(|i| g.parts.get(i)) {
                        ui.colored_label(
                            ink(t, p),
                            format!("{} · {} · {}", p.label, p.status(), p.reason),
                        );
                    }
                }
                ui.separator();
                parameter(ui, t, d, &mut q);
                if s.query != q {
                    draft.pending = false;
                    draft.filter.clear();
                    if (s.query.operation == 3) != (q.operation == 3) {
                        draft.ids.clear();
                        draft.error.clear();
                    }
                    send(cmds, Action::SetQuery(Box::new(q.clone())));
                    ui.weak("条件已更改，请重新计算。");
                    return;
                }
                let before = draft.ids.clone();
                input(ui, t, d, vm, &mut draft, cmds);
                if before != draft.ids && (s.support.is_some() || s.busy) {
                    send(cmds, Action::SetQuery(Box::new(q.clone())));
                    return;
                }
                let pending_input = !draft.ids.trim().is_empty();
                if pending_input {
                    ui.weak("按 Enter 或「添加」确认新编号。");
                }
                if !s.choices.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (i, c) in s.choices.iter().enumerate() {
                            button(ui, &c.anchor.caption(), cmds, Action::SelectCandidate(i));
                        }
                        button(ui, "取消", cmds, Action::Cancel);
                    });
                }
                let online = vm.access_point.read_face != ReadFaceKind::Store;
                if !online {
                    ui.colored_label(t.warn, "当前仅查看图解，请切换到模型服务供数后计算。");
                }
                if s.busy {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled(false, kit::button(t, d, "计算中").loading(true));
                        action(ui, t, d, "停止计算", cmds, Action::Stop);
                    });
                } else {
                    let ready = online && !pending_input && s.targets.len() == 1 && !s.pick_list;
                    let caption = if s.support.is_some() {
                        "重新计算"
                    } else {
                        "开始计算"
                    };
                    if ui
                        .add_enabled(ready, kit::button(t, d, caption).primary().full_width())
                        .on_disabled_hover_text(if !online {
                            "请切换到模型服务"
                        } else if s.pick_list {
                            "请先确认点选"
                        } else {
                            "请先添加一个有效构件"
                        })
                        .clicked()
                    {
                        let mut job = q.clone();
                        job.targets = s.targets.clone();
                        draft.pending = false;
                        draft.filter.clear();
                        send(cmds, Action::Query(Box::new(job)));
                    }
                }
                if vm.room_range.restore && ui.add(kit::button(t, d, "恢复场景")).clicked() {
                    cmds.push(Cmd::Spatial(range::Action::Restore));
                }
                if !s.error.is_empty() {
                    kit::notice(ui, t, d, Tone::Error, "计算未完成", &s.error);
                }
                if !s.info.is_empty() && (!s.info.starts_with("共 ") || s.support.is_none()) {
                    ui.weak(&s.info);
                }
                if !s.warning.is_empty() {
                    ui.collapsing("数据与覆盖提示", |ui| {
                        ui.colored_label(t.warn, &s.warning);
                    });
                }
                show_results(ui, t, d, s, &mut draft, cmds);
            });
    });
    if draft.expanded {
        let modal = egui::Modal::new(key.with("diagram"))
            .frame(kit::form_frame(t, d))
            .show(ui.ctx(), |ui| {
                let size = ui.ctx().content_rect().size();
                ui.set_width((size.x - 56.).min((size.y - 165.) * 1.84).clamp(210., 920.));
                ui.horizontal_wrapped(|ui| {
                    ui.heading(guide(&s.query).0);
                    if ui.add(kit::button(t, d, "关闭  Esc")).clicked() {
                        draft.expanded = false
                    }
                });
                if let Some(i) = diagram::paint(ui, t, &s.query, group, sel.part, true) {
                    activate(s, sel.group, i, cmds)
                }
                ui.label(guide(&s.query).1);
                if let Some(g) = group {
                    ui.label(&g.title);
                    ui.weak(&g.basis);
                }
                ui.weak("原理示意 · 非等比例 · 世界坐标 / mm");
            });
        if modal.should_close() {
            draft.expanded = false;
        }
    }
    ui.data_mut(|data| data.insert_temp(key, draft));
}

#[cfg(test)]
mod tests;
