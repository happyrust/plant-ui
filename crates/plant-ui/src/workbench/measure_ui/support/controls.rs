use super::*;
use egui::{Align2, Sense, StrokeKind};

// C01 / C03 / C06 in Plant-UI-组件库. Use the component library palette,
// not the scene chrome override. Preserve an independent keyboard focus ring.
pub(super) fn option(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    label: &str,
    width: f32,
    selected: bool,
) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(width, d.input_h()), Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, label)
    });
    let (bg, fg) = if selected {
        (t.accent_bg, t.accent_strong)
    } else if r.hovered() {
        (t.bg_hover, t.text_primary)
    } else {
        (t.bg_panel, t.text_secondary)
    };
    ui.painter().rect_filled(rect, 4., bg);
    ui.painter().rect_stroke(
        rect,
        4.,
        Stroke::new(
            if r.has_focus() { 2. } else { 1. },
            if r.has_focus() || selected {
                t.accent
            } else {
                t.border
            },
        ),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        if selected {
            Font::meta_strong(d)
        } else {
            Font::meta(d)
        },
        fg,
    );
    r.clicked()
}

pub(super) fn action(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    label: &str,
    cmds: &mut Vec<Cmd>,
    op: Action,
) {
    if ui.add(kit::button(t, d, label)).clicked() {
        send(cmds, op);
    }
}

pub(super) fn row_ui(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    p: &SupportPart,
    selected: bool,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), d.btn_h()), Sense::click());
    let val = if p.value.is_some() {
        format!("{} mm", p.reading())
    } else {
        "—".into()
    };
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::RadioButton,
            ui.is_enabled(),
            selected,
            format!("{} {val} {}", p.label, p.status()),
        )
    });
    let paint = ui.painter();
    paint.rect_filled(
        rect,
        4.,
        if selected {
            t.accent_bg
        } else if r.hovered() {
            t.bg_hover
        } else {
            t.bg_panel
        },
    );
    if r.has_focus() {
        paint.rect_stroke(rect, 4., Stroke::new(1.5, t.accent), StrokeKind::Inside);
    }
    let fg = if selected {
        t.accent_strong
    } else {
        t.text_primary
    };
    let left = rect.left_center() + vec2(d.px(6.), 0.);
    paint.text(
        left,
        Align2::LEFT_CENTER,
        p.label.to_string(),
        Font::meta(d),
        t.text_secondary,
    );
    let tag = Rect::from_center_size(
        rect.right_center() - vec2(d.px(30.), 0.),
        vec2(d.px(54.), d.px(20.)),
    );
    let bg = if p.value.is_none() {
        t.bg_header
    } else if p.pending {
        t.warn_bg
    } else {
        t.success_bg
    };
    paint.rect_filled(tag, 3., bg);
    paint.text(
        tag.center(),
        Align2::CENTER_CENTER,
        p.status(),
        Font::meta(d),
        ink(t, p),
    );
    let div = rect.left() + d.px(65.);
    paint.vline(
        div,
        rect.shrink(d.px(4.)).y_range(),
        Stroke::new(1., t.border),
    );
    let mut f = Font::meta_strong(d);
    let room = (tag.left() - div - d.px(12.)).max(1.);
    let len = paint.layout_no_wrap(val.clone(), f.clone(), fg).size().x;
    f.size *= (room / len.max(1.)).min(1.);
    paint.text(
        tag.left_center() - vec2(d.px(7.), 0.),
        Align2::RIGHT_CENTER,
        val,
        f,
        fg,
    );
    r.on_hover_text(format!("{} · {}", p.label, p.reason))
}

pub(super) fn input(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    draft: &mut Draft,
    cmds: &mut Vec<Cmd>,
) {
    let s = &vm.measurement;
    let clamp = s.query.operation == 3;
    let label = if clamp {
        "管夹编号 · PCLA"
    } else {
        "支架编号 · SUPPO / STRU"
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(label)
                .font(Font::strong(d))
                .color(t.text_primary),
        );
        if let Some(a) = s.targets.first() {
            ui.label(
                RichText::new(&a.refno)
                    .color(t.accent_strong)
                    .font(Font::meta_strong(d)),
            );
        }
    });
    ui.horizontal(|ui| {
        let add = kit::button(t, d, "添加");
        let width = (ui.available_width() - add.desired_width(ui) - ui.spacing().item_spacing.x)
            .max(d.px(55.));
        let r = kit::text_input(
            ui,
            t,
            d,
            ui.scope_id().with("support-ref"),
            &mut draft.ids,
            "输入参考号",
            width,
        );
        if ui.add(add).clicked() || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
        {
            if let Some(id) = parse_id(draft.ids.trim()).filter(|id| id.get_0() > 0) {
                send(cmds, Action::ResetSelection);
                send(
                    cmds,
                    Action::Select(vec![Anchor::named(
                        id,
                        [0.; 3],
                        if clamp {
                            "PCLA".into()
                        } else {
                            "支架".into()
                        },
                    )]),
                );
                draft.ids.clear();
                draft.error.clear();
            } else {
                draft.error = "请输入一个有效编号，如 24383/86525。".into();
            }
        }
    });
    if !draft.error.is_empty() {
        ui.colored_label(t.warn, &draft.error);
    }
    if s.pick_list {
        ui.horizontal_wrapped(|ui| {
            action(ui, t, d, "确认  Enter", cmds, Action::Confirm);
            action(ui, t, d, "取消  Esc", cmds, Action::Cancel);
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            let selected = vm.selection.primary();
            if ui
                .add_enabled(selected.is_some(), kit::button(t, d, "读取选中"))
                .on_disabled_hover_text("请先在模型树或视口选中构件")
                .clicked()
                && let Some(id) = selected
            {
                draft.ids.clear();
                draft.error.clear();
                send(cmds, Action::ResetSelection);
                send(
                    cmds,
                    Action::Select(vec![Anchor::named(id, [0.; 3], "构件".into())]),
                );
            }
            if ui.add(kit::button(t, d, "点选")).clicked() {
                draft.ids.clear();
                draft.error.clear();
                send(cmds, Action::PickList(false));
            }
            if ui.add(kit::button(t, d, "重选")).clicked() {
                draft.ids.clear();
                draft.error.clear();
                send(cmds, Action::ResetSelection);
            }
        });
    }
}

pub(super) fn parameter(ui: &mut Ui, t: &Tokens, d: Density, q: &mut Query) {
    if q.operation == 0 && !q.s2 {
        return;
    }
    let (label, value, min) = if q.operation == 0 {
        ("搜索半径", &mut q.range, 1.)
    } else {
        ("匹配容差", &mut q.tolerance, 0.)
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .font(Font::meta(d))
                .color(t.text_secondary),
        );
        ui.add(egui::DragValue::new(value).range(min..=100000.).speed(1.));
        ui.label(
            RichText::new("mm")
                .font(Font::meta(d))
                .color(t.text_secondary),
        );
    });
    if q.operation == 0 {
        kit::text_input(
            ui,
            t,
            d,
            ui.scope_id().with("support-targets"),
            &mut q.nouns,
            "附加定位块，如 BOX,CYLI",
            ui.available_width(),
        );
    }
}
