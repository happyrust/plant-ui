use super::visual::{density, hit, icon, row, section, slot, text, theme};
use super::*;
use crate::style::theme_tokens::Font;
use egui::{Align2, StrokeKind, pos2};
use egui_phosphor::regular as ph;

pub(super) fn toggle(s: &mut Studio, out: &mut Vec<Action>) {
    let Some(t) = &s.timeline else {
        return;
    };
    if !t.saves.is_empty() && s.range_picker.take().is_none() {
        s.inline.more = false;
        s.inline.drawer = None;
        s.range_picker = Some(RangePicker::new(t, s.pos.range));
        out.push(Action::Stop);
    }
}

fn endpoint(save: &Save) -> String {
    let stamp = short_time(save.session_time.as_deref());
    format!("#{}   {}", save.sesno, stamp.get(..16).unwrap_or(&stamp))
}

fn track(ui: &mut Ui, s: &mut Inline, p: &mut RangePicker, saves: &[Save]) {
    let t = theme(ui);
    let last = saves.len() - 1;
    let r = row(ui, 32.).shrink2(vec2(10., 0.));
    let y = r.center().y;
    let x = |i: usize| {
        if last == 0 {
            r.center().x
        } else {
            r.left() + r.width() * i as f32 / last as f32
        }
    };
    let id = ui.scope_id().with("save-window");
    let response = ui
        .interact(r.expand2(vec2(9., 0.)), id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    s.mark("rangeStart", r);
    s.mark("rangeEnd", r);
    let start = x(p.first);
    let end = x(p.last);
    let painter = ui.painter();
    painter.hline(r.x_range(), y, Stroke::new(3., t.border));
    painter.hline(
        start.min(end)..=start.max(end),
        y,
        Stroke::new(3., if start <= end { t.accent } else { t.danger }),
    );
    let stride = ((saves.len() as f32 * 11. / r.width().max(1.)).ceil() as usize).max(1);
    for i in (0..=last).step_by(stride).chain([last]) {
        painter.circle_filled(
            pos2(x(i), y),
            3.,
            if (p.first..=p.last).contains(&i) {
                t.accent
            } else {
                t.border_strong
            },
        );
    }
    for n in [start, end] {
        painter.circle(pos2(n, y), 6.5, t.bg_panel, Stroke::new(3., t.accent));
    }
    if last > 0
        && let Some(pos) = response.interact_pointer_pos().or_else(|| {
            response
                .drag_stopped()
                .then(|| ui.input(|i| i.pointer.latest_pos()))
                .flatten()
        })
    {
        let which = id.with("start");
        let at =
            (((pos.x - r.left()) / r.width().max(1.)).clamp(0., 1.) * last as f32).round() as usize;
        let point = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
        let nearest = if start == end {
            pos.x < start
        } else {
            (point.x - start).abs() <= (point.x - end).abs()
        };
        if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(which, nearest));
        }
        if response.dragged() || response.clicked() || response.drag_stopped() {
            let first = if response.clicked() || start == end {
                nearest
            } else {
                ui.data(|d| d.get_temp::<bool>(which)).unwrap_or(nearest)
            };
            if first {
                p.first = at.min(p.last);
            } else {
                p.last = at.max(p.first);
            }
        }
        if response.drag_stopped() {
            ui.data_mut(|d| d.remove::<bool>(which));
        }
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    let t = theme(ui);
    let d = density(s);
    let (Some(p), Some(history)) = (&mut s.range_picker, &s.timeline) else {
        return;
    };
    let saves = &history.saves;
    if saves.is_empty() {
        return;
    }
    let narrow = ui.available_width() < 410.;
    let inner = if narrow { 5. } else { 11. };
    ui.spacing_mut().item_spacing = vec2(6., 5.);
    let header = row(ui, 32.);
    let width = header.width();
    icon(
        ui,
        slot(header, inner, 0., 20., 32.),
        ph::CALENDAR_BLANK,
        d,
        t.accent,
    );
    text(
        ui,
        slot(header, inner + 26., 0., 122., 32.),
        Align2::LEFT_CENTER,
        "播放时间范围",
        Font::title(d),
        t.text_primary,
    );
    let x = width - inner - 24.;
    let dismiss = slot(header, x, 3., 24., 26.);
    icon(ui, dismiss, ph::X, d, t.text_secondary);
    let mut close = hit(ui, dismiss, "dismiss").on_hover_text("取消").clicked();
    let dates = section(
        ui,
        slot(header, x - 61., 0., 56., 31.),
        p.by_date,
        "按日期",
        d,
    );
    s.inline.mark("dates", dates.rect);
    if dates.clicked() && !p.by_date {
        p.refresh_dates(history);
        p.by_date = true;
    }
    let points = section(
        ui,
        slot(header, x - 136., 0., 72., 31.),
        !p.by_date,
        "按保存点",
        d,
    );
    s.inline.mark("points", points.rect);
    if points.clicked() && p.by_date {
        if let Ok(range) = p.resolve(history) {
            *p = RangePicker::new(history, Some(range));
        }
        p.by_date = false;
    }
    let fields = row(ui, 64.);
    let fw = (width - 2. * inner - 20.) / 2.;
    for (i, name) in ["开始保存", "结束保存"].into_iter().enumerate() {
        let left = inner + i as f32 * (fw + 20.);
        text(
            ui,
            slot(fields, left, 2., fw, 20.),
            Align2::LEFT_CENTER,
            name,
            Font::label(d),
            t.text_secondary,
        );
        let r = slot(fields, left, 25., fw, 34.);
        let mut sub = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("range", i))
                .max_rect(r)
                .layout(Layout::left_to_right(Align::Center)),
        );
        sub.spacing_mut().button_padding = vec2(5., 6.);
        sub.visuals_mut().widgets.inactive.weak_bg_fill = t.bg_panel;
        if p.by_date {
            let value = if i == 0 { &mut p.start } else { &mut p.end };
            let edit = sub.add_sized(
                r.size(),
                egui::TextEdit::singleline(value)
                    .align(egui::Align2::CENTER_CENTER)
                    .desired_width((fw - 12.).max(50.))
                    .hint_text("YYYY-MM-DD"),
            );
            s.inline
                .mark(if i == 0 { "dateStart" } else { "dateEnd" }, edit.rect);
        } else {
            let index = if i == 0 { &mut p.first } else { &mut p.last };
            let popup = egui::ComboBox::from_id_salt("save")
                .width(fw)
                .selected_text(endpoint(&saves[*index]))
                .show_ui(&mut sub, |ui| {
                    ScrollArea::vertical()
                        .id_salt("range-saves")
                        .max_height(235.)
                        .show_rows(ui, 24., saves.len(), |ui, rows| {
                            for n in rows {
                                ui.selectable_value(index, n, endpoint(&saves[n]));
                            }
                        });
                });
            s.inline.mark(
                if i == 0 { "firstSave" } else { "lastSave" },
                popup.response.rect,
            );
        }
    }
    if !p.by_date {
        let strip = row(ui, 32.);
        let mut sub = ui.new_child(egui::UiBuilder::new().max_rect(strip.shrink2(vec2(inner, 0.))));
        track(&mut sub, &mut s.inline, p, saves);
    } else {
        let usage = row(ui, 32.);
        text(
            ui,
            usage,
            Align2::CENTER_CENTER,
            "UTC 时间，可只填日期，留空表示不限",
            Font::label(d),
            t.text_secondary,
        );
    }
    let result = p.resolve(history);
    let summary = row(ui, 31.);
    if let Ok(bounds) = &result {
        let span = history.window(Some(*bounds));
        let stamp = |row: &Save| {
            let value = short_time(row.session_time.as_deref());
            value
                .get(5..10)
                .map_or_else(|| format!("#{}", row.sesno), |day| day.replace('-', "/"))
        };
        text(
            ui,
            slot(summary, inner, 0., 56., 29.),
            Align2::LEFT_CENTER,
            stamp(&saves[0]),
            Font::meta(d),
            t.text_muted,
        );
        text(
            ui,
            slot(summary, width - inner - 56., 0., 56., 29.),
            Align2::RIGHT_CENTER,
            stamp(saves.last().unwrap()),
            Font::meta(d),
            t.text_muted,
        );
        text(
            ui,
            slot(summary, 62., 0., width - 124., 29.),
            Align2::CENTER_CENTER,
            format!("已选 {} 次保存  ·  含首尾", span.len()),
            Font::strong(d),
            t.accent,
        );
    } else if let Err(error) = &result {
        text(
            ui,
            summary,
            Align2::CENTER_CENTER,
            error,
            Font::label(d),
            t.danger,
        );
    }
    let footer = row(ui, 51.);
    ui.painter()
        .hline(footer.x_range(), footer.top(), Stroke::new(1., t.border));
    let apply = slot(footer, width - inner - 110., 11., 110., 34.);
    let cancel = slot(footer, width - inner - 193., 11., 72., 34.);
    let reset = slot(footer, inner, 11., 78., 34.);
    let ok = hit(ui, apply, "apply");
    s.inline.mark("applyRange", apply);
    ui.painter().rect_filled(
        apply,
        5.,
        if result.is_err() {
            t.border_strong
        } else if ok.hovered() {
            t.accent_strong
        } else {
            t.accent
        },
    );
    text(
        ui,
        apply,
        Align2::CENTER_CENTER,
        if s.presentation.enabled {
            "应用并播放"
        } else {
            "应用范围"
        },
        Font::strong(d),
        t.accent_ink,
    );
    if ok.clicked()
        && let Ok(range) = result
    {
        out.push(Action::ApplyRange(Some(range)));
        close = true;
    }
    let no = hit(ui, cancel, "cancel-range");
    ui.painter().rect(
        cancel,
        5.,
        if no.hovered() { t.bg_hover } else { t.bg_panel },
        Stroke::new(1., t.border),
        StrokeKind::Inside,
    );
    text(
        ui,
        cancel,
        Align2::CENTER_CENTER,
        "取消",
        Font::strong(d),
        t.text_primary,
    );
    if no.clicked() {
        close = true;
    }
    s.inline.mark("allTime", reset);
    text(
        ui,
        reset,
        Align2::CENTER_CENTER,
        "全部时间",
        Font::strong(d),
        t.accent,
    );
    if hit(ui, reset, "all-time").clicked() {
        out.push(Action::ApplyRange(None));
        close = true;
    }
    if close {
        s.range_picker = None;
    }
}
