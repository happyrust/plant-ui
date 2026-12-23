use super::*;

pub(super) fn button(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    let Some(t) = &s.timeline else { return };
    if t.saves.is_empty() {
        return;
    }
    let label = match s.pos.range {
        Some((a, b)) => format!("时间范围  #{a} – #{b}"),
        None => "时间范围 · 全部".to_owned(),
    };
    let label = if ui.available_width() < 204. {
        "时间范围".to_owned()
    } else {
        label
    };
    let response = ui
        .selectable_label(s.range_picker.is_some(), label)
        .on_hover_text("选择开始和结束保存，或按日期限定历史记录");
    s.inline.mark("range", response.rect);
    if response.clicked() {
        if s.range_picker.take().is_none() {
            s.range_picker = Some(RangePicker::new(t, s.pos.range));
            out.push(Action::Stop);
        }
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    let (Some(p), Some(t)) = (&mut s.range_picker, &s.timeline) else {
        return;
    };
    if t.saves.is_empty() {
        return;
    }
    let mut close = false;
    let mut reset = false;
    let last = t.saves.len() - 1;
    let narrow = ui.available_width() < 680.;
    egui::Frame::group(ui.style())
        .inner_margin(7.)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("播放与浏览范围");
                if ui.selectable_label(!p.by_date, "按保存点").clicked() && p.by_date {
                    if let Ok(range) = p.resolve(t) {
                        *p = RangePicker::new(t, Some(range));
                    }
                    p.by_date = false;
                }
                let dates = ui.selectable_label(p.by_date, "按日期");
                s.inline.mark("dates", dates.rect);
                if dates.clicked() && !p.by_date {
                    p.refresh_dates(t);
                    p.by_date = true;
                }
                ui.weak("时间为 UTC，包含起止两端");
            });
            let w = if narrow {
                ui.available_width().min(365.)
            } else {
                ((ui.available_width() - 14.) / 2.).min(560.)
            };
            ui.horizontal_wrapped(|ui| {
                if p.by_date {
                    for (name, value) in [("开始", &mut p.start), ("结束", &mut p.end)] {
                        ui.push_id(name, |ui| {
                            ui.label(name);
                            let edit = ui.add(
                                egui::TextEdit::singleline(value)
                                    .desired_width(180.)
                                    .hint_text("YYYY-MM-DD HH:mm:ss"),
                            );
                            s.inline.mark(
                                if name == "开始" {
                                    "dateStart"
                                } else {
                                    "dateEnd"
                                },
                                edit.rect,
                            );
                        });
                    }
                    ui.weak("可只填日期，留空表示不限");
                } else {
                    for (name, index) in [("开始", &mut p.first), ("结束", &mut p.last)] {
                        ui.allocate_ui_with_layout(
                            vec2(w, 28.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.push_id(name, |ui| {
                                    ui.label(name);
                                    ui.spacing_mut().slider_width = (w - 245.).clamp(50., 285.);
                                    let slider = ui
                                        .add(egui::Slider::new(index, 0..=last).show_value(false));
                                    s.inline.mark(
                                        if name == "开始" {
                                            "rangeStart"
                                        } else {
                                            "rangeEnd"
                                        },
                                        slider.rect,
                                    );
                                    egui::ComboBox::from_id_salt("save")
                                        .width((w - 96.).clamp(100., 196.))
                                        .selected_text(slot(&t.saves[*index]))
                                        .show_ui(ui, |ui| {
                                            ScrollArea::vertical()
                                                .id_salt("range-saves")
                                                .max_height(220.)
                                                .show_rows(ui, 22., t.saves.len(), |ui, rows| {
                                                    for i in rows {
                                                        ui.selectable_value(
                                                            index,
                                                            i,
                                                            slot(&t.saves[i]),
                                                        );
                                                    }
                                                });
                                        });
                                });
                            },
                        );
                    }
                }
            });
            let value = p.resolve(t);
            ui.horizontal_wrapped(|ui| {
                let apply = ui.add_enabled(
                    value.is_ok(),
                    egui::Button::new(if s.presentation.enabled {
                        "应用并播放"
                    } else {
                        "应用范围"
                    }),
                );
                s.inline.mark("applyRange", apply.rect);
                if apply.clicked()
                    && let Ok(range) = value
                {
                    out.push(Action::ApplyRange(Some(range)));
                    close = true;
                }
                let all = ui.button("全部时间");
                s.inline.mark("allTime", all.rect);
                if all.clicked() {
                    reset = true;
                    close = true;
                }
                if ui.button("取消").clicked() {
                    close = true;
                }
                match value {
                    Ok(bounds) => {
                        ui.strong(format!(
                            "选中 {} / {} 次保存",
                            t.window(Some(bounds)).len(),
                            t.saves.len()
                        ));
                    }
                    Err(err) => {
                        ui.colored_label(ui.visuals().error_fg_color, err);
                    }
                }
            });
        });
    if close {
        s.range_picker = None
    }
    if reset {
        out.push(Action::ApplyRange(None))
    }
}
fn slot(save: &Save) -> String {
    format!(
        "#{}  {}",
        save.sesno,
        short_time(save.session_time.as_deref())
    )
}
