//! 同一个带操作栏的窗口负责编辑、确认、回执和复核。只有确认按钮可以提交。
use super::*;
use egui::{Align, Label, Layout, Margin, RichText, ScrollArea, TextEdit, Ui, vec2};
use egui_phosphor::regular as ph;
use plant_ui::style::{
    room_controls as ctrl,
    theme_tokens::Font,
    tokens::{Density, Tokens},
    widgets,
};

fn field(ui: &mut Ui, t: &Tokens, d: Density, caption: &str, body: impl FnOnce(&mut Ui)) {
    let narrow = ui.available_width() < d.px(360.);
    if narrow {
        ui.label(
            RichText::new(caption)
                .font(Font::meta_strong(d))
                .color(t.text_secondary),
        );
        body(ui);
    } else {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(d.px(86.), d.input_h()),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new(caption)
                            .font(Font::label(d))
                            .color(t.text_secondary),
                    );
                },
            );
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                body(ui);
            });
        });
    }
}

fn clean(s: &str) -> String {
    s.trim().replace('_', "/").to_lowercase()
}
fn room_ids(value: &Value) -> BTreeSet<String> {
    ids(value).map(str::to_owned).collect()
}
fn room_numbers(rooms: &Value, keys: &Value) -> String {
    let ns = ids(keys)
        .map(|k| rooms[k]["room_num"].as_str().unwrap_or(k))
        .collect::<Vec<_>>()
        .join("、");
    if ns.is_empty() {
        "无归属".into()
    } else {
        ns
    }
}
fn assignment_summary(ui: &mut Ui, t: &Tokens, d: Density, rooms: &Value, v: &Value) {
    if ids(v).next().is_none() {
        ui.label(RichText::new("无归属").color(t.text_secondary));
        return;
    }
    for id in ids(v) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = d.px(9.);
            ui.label(
                RichText::new(rooms[id]["room_num"].as_str().unwrap_or("房间失效"))
                    .font(Font::strong(d))
                    .color(t.text_primary),
            );
            ui.label(
                RichText::new(rooms[id]["site_name"].as_str().unwrap_or_default())
                    .font(Font::meta(d))
                    .color(t.text_secondary),
            );
            ui.label(
                RichText::new(id.replace('_', "/"))
                    .font(Font::mono_meta(d))
                    .color(t.text_secondary),
            );
        });
    }
}
fn picker(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    caption: &str,
    value: &mut String,
    query: &mut String,
    rooms: &Value,
    limit: Option<&BTreeSet<String>>,
) -> bool {
    let mut changed = false;
    field(ui, t, d, caption, |ui| {
        let w = ui.available_width().max(d.px(95.));
        let display = if value.is_empty() {
            format!("选择{caption}")
        } else {
            label(rooms, value)
        };
        let resp = egui::ComboBox::from_id_salt(("assignment-picker", caption))
            .width(w)
            .height(d.px(308.))
            .truncate()
            .selected_text(RichText::new(&display).font(Font::label(d)).color(
                if value.is_empty() {
                    t.text_muted
                } else {
                    t.text_primary
                },
            ))
            .show_ui(ui, |ui| {
                ui.set_width((w - d.px(22.)).max(d.px(80.)));
                ui.spacing_mut().item_spacing.y = d.px(4.);
                let input = ui.add(
                    TextEdit::singleline(query)
                        .hint_text("搜索房号、SITE、名称或参考号")
                        .desired_width(f32::INFINITY),
                );
                let first = ui.scope_id().with(("first", caption));
                if ui
                    .data_mut(|m| m.get_temp::<u64>(first))
                    .is_none_or(|prev| prev + 1 < ui.ctx().cumulative_frame_nr())
                {
                    input.request_focus();
                }
                let frame = ui.ctx().cumulative_frame_nr();
                ui.data_mut(|m| m.insert_temp(first, frame));
                let needle = clean(query);
                let mut options: Vec<_> = match limit {
                    Some(keys) => keys.iter().map(String::as_str).collect(),
                    None => rooms
                        .as_object()
                        .into_iter()
                        .flat_map(|m| m.keys().map(String::as_str))
                        .collect(),
                };
                options.retain(|id| {
                    needle.is_empty()
                        || clean(&format!(
                            "{} {}",
                            label(rooms, id),
                            rooms[*id]["name"].as_str().unwrap_or_default()
                        ))
                        .contains(&needle)
                });
                options
                    .sort_by_key(|id| (rooms[*id]["room_num"].as_str().unwrap_or_default(), *id));
                if options.is_empty() {
                    ui.label("没有匹配房间，请修改搜索条件");
                }
                let enter = options.len() == 1
                    && input.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                for id in options {
                    let text = label(rooms, id);
                    let item = ui
                        .selectable_label(
                            id == value.as_str(),
                            RichText::new(&text).font(Font::label(d)),
                        )
                        .on_hover_text(format!(
                            "{}\n{}",
                            text,
                            rooms[id]["name"].as_str().unwrap_or_default()
                        ));
                    if item.clicked() || enter {
                        *value = id.to_owned();
                        query.clear();
                        changed = true;
                        ui.close();
                        break;
                    }
                }
            });
        resp.response.on_hover_text(display);
    });
    changed
}

#[derive(Default, Debug)]
struct Choices {
    from: BTreeSet<String>,
    primary: BTreeSet<String>,
    multiple: bool,
    empty: bool,
    manual: bool,
    pending: bool,
    invalid: Option<&'static str>,
}
impl Editor {
    fn choices(&self) -> Choices {
        let mut result = Choices {
            manual: true,
            pending: true,
            ..Default::default()
        };
        let mut seen = 0;
        for row in self.info["rows"].as_array().into_iter().flatten() {
            if !self.ids.contains(row["refno"].as_str().unwrap_or_default()) {
                continue;
            }
            let mut set = if row["correction"].is_null() {
                room_ids(&row["effective"])
            } else {
                room_ids(&row["correction"]["rooms"])
            };
            result.manual &= !row["correction"].is_null();
            result.pending &= row["status"] == "pending";
            if seen == 0 {
                result.from = set.clone();
            } else {
                result.from.retain(|k| set.contains(k));
            }
            if matches!(self.action, 0 | 2) && !self.from.is_empty() && !set.remove(&self.from) {
                result.invalid = Some("所选构件的移出房间不一致");
            }
            if matches!(self.action, 0 | 1) && !self.to.is_empty() {
                if self.action == 1 && set.contains(&self.to) {
                    result.invalid = Some("所选构件中已有该房间");
                }
                set.insert(self.to.clone());
            }
            if seen == 0 {
                result.primary = set.clone()
            } else {
                result.primary.retain(|k| set.contains(k));
            }
            result.multiple |= set.len() > 1;
            result.empty |= set.is_empty();
            seen += 1;
        }
        if seen == 0 || seen != self.ids.len() {
            result.invalid = Some("构件信息不完整，请重新读取");
        }
        result
    }
    fn blocked(&self, c: &Choices) -> Option<&'static str> {
        if self.undo.is_none() {
            if let Some(s) = c.invalid {
                return Some(s);
            }
            if matches!(self.action, 0 | 2) && self.from.is_empty() {
                return Some("请选择移出房间");
            }
            if matches!(self.action, 0 | 1 | 3) && self.to.is_empty() {
                return Some("请选择目标房间");
            }
            if self.action == 0 && self.from == self.to {
                return Some("目标与移出房间相同");
            }
            if self.action == 3 && !c.from.contains(&self.to) {
                return Some("请选择已有的房间");
            }
            if self.action < 3 && c.multiple {
                if c.primary.is_empty() {
                    return Some("没有共同主房间，请分批处理");
                }
                if !c.primary.contains(&self.primary) {
                    return Some("请指定主房间");
                }
            }
            if self.action == 2 && c.empty && !self.allow_empty {
                return Some("请确认移除最后一个房间");
            }
            if self.action == 4 && !c.manual {
                return Some("请仅选择人工指定的构件");
            }
            if self.action == 5 && !c.pending {
                return Some("请仅选择待复核构件");
            }
        }
        if self.reason.trim().is_empty() {
            return Some("请填写修改原因");
        }
        None
    }
    fn set_mode(&mut self, mode: usize) {
        if mode != self.action {
            self.action = mode;
            self.primary.clear();
            self.to.clear();
            self.allow_empty = false;
            self.search = Default::default();
            self.notice.clear();
        }
    }
    fn inspect(&mut self, ui: &mut Ui, t: &Tokens, d: Density, tx: &Sender<Req>) {
        let rooms = &self.info["rooms"];
        let rows = self.info["rows"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut jump = None;
        if self.ids.len() == 1
            && let Some(row) = rows
                .iter()
                .find(|r| self.ids.contains(r["refno"].as_str().unwrap_or("")))
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(row["noun"].as_str().unwrap_or("构件"))
                        .font(Font::title(d))
                        .color(t.text_primary),
                );
                ui.label(
                    RichText::new(row["refno"].as_str().unwrap_or("").replace('_', "/"))
                        .font(Font::mono(d))
                        .color(t.text_primary),
                );
                ctrl::badge(
                    ui,
                    t,
                    d,
                    status(&row["status"]),
                    matches!(row["status"].as_str(), Some("pending" | "invalid")),
                );
            });
            if let Some(name) = row["name"].as_str().filter(|v| !v.is_empty()) {
                ui.add(
                    Label::new(
                        RichText::new(name)
                            .font(Font::meta(d))
                            .color(t.text_secondary),
                    )
                    .truncate(),
                )
                .on_hover_text(name);
            }
            if !row["correction"].is_null() {
                field(ui, t, d, "自动计算", |ui| {
                    assignment_summary(ui, t, d, rooms, &row["automatic"])
                });
                if row["status"] == "invalid" {
                    field(ui, t, d, "人工指定", |ui| {
                        assignment_summary(ui, t, d, rooms, &row["correction"]["rooms"])
                    });
                }
            }
            field(ui, t, d, "当前生效", |ui| {
                assignment_summary(ui, t, d, rooms, &row["effective"])
            });
            if ids(&row["effective"]).count() > 1
                && let Some(k) = row["primary"].as_str()
            {
                field(ui, t, d, "主房间", |ui| {
                    ui.label(label(rooms, k));
                });
            }
            if rows.len() > 1 {
                ui.collapsing("查看关联成员", |ui| {
                    for v in rows {
                        let id = v["refno"].as_str().unwrap_or_default();
                        if !self.ids.contains(id)
                            && ctrl::link(
                                ui,
                                t,
                                d,
                                &format!("编辑成员 {}", id.replace('_', "/")),
                                ph::PENCIL_SIMPLE,
                            )
                            .clicked()
                        {
                            jump = crate::room_catalog::parse(id);
                        }
                    }
                });
            }
        } else {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("已选 {} 个构件", self.ids.len())).font(Font::title(d)),
                );
                ctrl::badge(ui, t, d, "批量调整", false);
            });
            ui.collapsing("核对所选构件与当前房间", |ui| {
                ScrollArea::vertical()
                    .id_salt("assignment-selection")
                    .max_height(d.px(145.))
                    .show_rows(ui, d.row_h(), rows.len(), |ui, range| {
                        for i in range {
                            let v = &rows[i];
                            ui.add(
                                Label::new(format!(
                                    "{}    {}    {}    {}",
                                    v["noun"].as_str().unwrap_or(""),
                                    v["refno"].as_str().unwrap_or("").replace('_', "/"),
                                    room_numbers(rooms, &v["effective"]),
                                    status(&v["status"])
                                ))
                                .truncate(),
                            );
                        }
                    });
            });
        }
        if let Some(id) = jump {
            self.open(vec![id], None, tx);
        }
    }
    fn form(&mut self, ui: &mut Ui, t: &Tokens, d: Density, tx: &Sender<Req>) {
        if let Some(b) = &self.undo {
            ctrl::message(
                ui,
                t,
                d,
                "将撤销此批次中的所有构件。若已有后续修改，系统会停止撤销。",
                true,
            );
            ui.label(RichText::new(b).font(Font::mono_meta(d)));
        } else {
            self.inspect(ui, t, d, tx);
            if self.busy {
                return;
            }
            ui.add_space(d.px(4.));
            ctrl::section(ui, t, d, "归属调整");
            let choices = self.choices();
            if self.action < 4 {
                let mut mode = self.action;
                if ctrl::segment(
                    ui,
                    t,
                    d,
                    &mut mode,
                    if ui.available_width() < d.px(422.) {
                        &["替换", "新增", "移除", "设主房"]
                    } else {
                        &["替换归属", "新增归属", "移除归属", "设置主房间"]
                    },
                ) {
                    self.set_mode(mode);
                }
                let mut changed = false;
                let rooms = &self.info["rooms"];
                if matches!(self.action, 0 | 2) {
                    changed |= picker(
                        ui,
                        t,
                        d,
                        "移出房间",
                        &mut self.from,
                        &mut self.search[0],
                        rooms,
                        Some(&choices.from),
                    );
                }
                if matches!(self.action, 0 | 1 | 3) {
                    let main = self.action == 3;
                    changed |= picker(
                        ui,
                        t,
                        d,
                        if main { "主房间" } else { "目标房间" },
                        &mut self.to,
                        &mut self.search[1],
                        rooms,
                        main.then_some(&choices.from),
                    );
                }
                if changed {
                    self.primary.clear();
                    self.allow_empty = false;
                    self.notice.clear();
                }
                let c = self.choices();
                if self.action != 3 && c.multiple && (!self.to.is_empty() || self.action == 2) {
                    picker(
                        ui,
                        t,
                        d,
                        "主房间",
                        &mut self.primary,
                        &mut self.search[2],
                        &self.info["rooms"],
                        Some(&c.primary),
                    );
                }
                if self.action == 2 && c.empty && !self.from.is_empty() {
                    ui.checkbox(
                        &mut self.allow_empty,
                        "确认移除最后一个房间，相关提资将暂停",
                    );
                }
                if choices.manual {
                    ui.horizontal_wrapped(|ui| {
                        if ctrl::link(ui, t, d, "恢复自动计算", ph::ARROW_COUNTER_CLOCKWISE)
                            .clicked()
                        {
                            self.set_mode(4)
                        }
                        if choices.pending
                            && ctrl::link(ui, t, d, "确认保留人工结果", ph::CHECK).clicked()
                        {
                            self.set_mode(5)
                        }
                    });
                }
            } else {
                let reset = self.action == 4;
                ctrl::message(
                    ui,
                    t,
                    d,
                    if reset {
                        "恢复自动计算将撤回人工指定，采用最新计算结果。修改记录仍会保留。"
                    } else {
                        "保留当前人工归属，并将最新计算结果作为下次复核的依据。"
                    },
                    reset,
                );
                if ctrl::link(ui, t, d, "返回归属调整", ph::ARROW_LEFT).clicked() {
                    self.set_mode(0)
                }
            }
        }
        field(ui, t, d, "修改原因", |ui| {
            ui.add(
                TextEdit::singleline(&mut self.reason)
                    .char_limit(500)
                    .hint_text("必填，填写图纸号或核对依据")
                    .desired_width(f32::INFINITY)
                    .min_size(vec2(0., d.input_h())),
            );
        });
    }
    fn preview_view(&self, ui: &mut Ui, t: &Tokens, d: Density) {
        let data = &self.preview;
        let rooms = &data["rooms"];
        let changes = data["changes"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ctrl::badge(ui, t, d, "SITE 权限已通过", false);
            ui.label(RichText::new(format!("{} 个构件", changes.len())).font(Font::strong(d)));
        });
        let sites = data["sites"]
            .as_object()
            .into_iter()
            .flat_map(|v| v.iter())
            .map(|(k, v)| {
                format!(
                    "{}  {}",
                    v.as_str().unwrap_or_default(),
                    k.replace('_', "/")
                )
            })
            .collect::<Vec<_>>();
        field(ui, t, d, "已校验 SITE", |ui| {
            ui.label(
                RichText::new(sites.join("、"))
                    .font(Font::body(d))
                    .color(t.text_secondary),
            );
        });
        field(ui, t, d, "修改原因", |ui| {
            ui.add(Label::new(&self.reason).wrap());
        });
        ctrl::section(ui, t, d, "变更明细");
        if let [change] = changes {
            let after = &change["after"];
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(after["refno"].as_str().unwrap_or("").replace('_', "/"))
                        .font(Font::mono(d)),
                );
                ctrl::badge(ui, t, d, status(&after["status"]), false);
            });
            field(ui, t, d, "变更前", |ui| {
                assignment_summary(ui, t, d, rooms, &change["before"]["effective"])
            });
            field(ui, t, d, "变更后", |ui| {
                assignment_summary(ui, t, d, rooms, &after["effective"])
            });
            if let Some(k) = after["primary"].as_str() {
                field(ui, t, d, "主房间", |ui| {
                    ui.label(
                        RichText::new(label(rooms, k))
                            .font(Font::strong(d))
                            .color(t.accent_strong),
                    );
                });
            }
        } else {
            ScrollArea::vertical()
                .id_salt("review-rows")
                .max_height(d.px(258.))
                .show_rows(ui, d.px(46.), changes.len(), |ui, range| {
                    for i in range {
                        let c = &changes[i];
                        let a = &c["after"];
                        let id = a["refno"].as_str().unwrap_or_default().replace('_', "/");
                        let from = room_numbers(rooms, &c["before"]["effective"]);
                        let to = room_numbers(rooms, &a["effective"]);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = d.px(2.);
                            ui.add(
                                Label::new(
                                    RichText::new(format!("{id}    {from}  →  {to}"))
                                        .font(Font::strong(d)),
                                )
                                .truncate(),
                            )
                            .on_hover_text(format!(
                                "{}\n{}",
                                group(rooms, &c["before"]["effective"]),
                                group(rooms, &a["effective"])
                            ));
                            let main = a["primary"]
                                .as_str()
                                .map(|k| label(rooms, k))
                                .unwrap_or_else(|| "无".into());
                            ui.add(
                                Label::new(
                                    RichText::new(format!(
                                        "主房间  {main}    {}",
                                        status(&a["status"])
                                    ))
                                    .color(t.text_secondary)
                                    .font(Font::meta(d)),
                                )
                                .truncate(),
                            );
                            ctrl::rule(ui, t);
                        });
                    }
                });
        }
    }
    fn records(&mut self, ui: &mut Ui, t: &Tokens, d: Density, tx: &Sender<Req>) {
        let mut action = None;
        let mut undo = None;
        let Some(history) = &self.history else { return };
        let rooms = &self.info["rooms"];
        let pending = self.info["rows"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let entries = history["rows"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut tab = self.records_tab;
        ctrl::segment(ui, t, d, &mut tab, &["当前人工归属", "历史批次"]);
        if tab != self.records_tab {
            self.records_tab = tab;
            self.filter.clear();
            self.selected.clear();
        }
        if ui
            .add(
                TextEdit::singleline(&mut self.filter)
                    .desired_width(f32::INFINITY)
                    .min_size(vec2(0., d.input_h()))
                    .hint_text(if tab == 0 {
                        "按房间、专业、参考号或状态筛选"
                    } else {
                        "按批次、房间、操作人或原因筛选本页"
                    }),
            )
            .changed()
        {
            self.selected.clear();
        }
        let needle = clean(&self.filter);
        let mut found = 0;
        if tab == 0 {
            for row in pending {
                let id = row["refno"].as_str().unwrap_or("");
                let spec = row["spec"]
                    .as_i64()
                    .map(plant_ui::room_tree::spec_name)
                    .unwrap_or_default();
                let desc = group(rooms, &row["correction"]["rooms"]);
                let state = status(&row["status"]);
                if !needle.is_empty()
                    && !clean(&format!("{id} {spec} {desc} {state}")).contains(&needle)
                {
                    continue;
                }
                found += 1;
                ui.push_id(id, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let mut checked = self.selected.contains(id);
                        if ui.checkbox(&mut checked, id.replace('_', "/")).changed() {
                            if checked {
                                self.selected.insert(id.into());
                            } else {
                                self.selected.remove(id);
                            }
                        }
                        ctrl::badge(
                            ui,
                            t,
                            d,
                            state,
                            matches!(row["status"].as_str(), Some("pending" | "invalid")),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ctrl::link(ui, t, d, "查看 / 复核", ph::CARET_RIGHT).clicked() {
                                action = crate::room_catalog::parse(id).map(|v| vec![v]);
                            }
                        });
                    });
                    ui.add(
                        Label::new(
                            RichText::new(format!("{spec}    {desc}"))
                                .font(Font::meta(d))
                                .color(t.text_secondary),
                        )
                        .wrap(),
                    );
                    ctrl::rule(ui, t);
                });
            }
        } else {
            for row in entries {
                let b = row["batch"].as_str().unwrap_or("");
                let time = row["time"]
                    .as_str()
                    .unwrap_or("")
                    .get(..19)
                    .unwrap_or_default()
                    .replace('T', " ");
                let actor = row["actor"].as_str().unwrap_or("");
                let reason = row["reason"].as_str().unwrap_or("");
                let changes = row["changes"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if !needle.is_empty()
                    && !clean(&format!("{b} {actor} {reason} {time}")).contains(&needle)
                    && !changes.iter().any(|c| {
                        clean(&format!(
                            "{} {} {}",
                            c["before"]["refno"],
                            group(rooms, &c["before"]["effective"]),
                            group(rooms, &c["after"]["effective"])
                        ))
                        .contains(&needle)
                    })
                {
                    continue;
                }
                found += 1;
                ui.push_id(b, |ui| {
                    egui::CollapsingHeader::new(
                        RichText::new(format!("{time} UTC    {actor}    {} 件", changes.len()))
                            .font(Font::strong(d)),
                    )
                    .id_salt(b)
                    .default_open(found == 1)
                    .show(ui, |ui| {
                        ui.label(RichText::new(reason).color(t.text_primary));
                        ui.label(
                            RichText::new(b)
                                .font(Font::mono_meta(d))
                                .color(t.text_secondary),
                        );
                        ScrollArea::vertical()
                            .id_salt("batch")
                            .max_height(d.px(158.))
                            .show_rows(ui, d.row_h(), changes.len(), |ui, range| {
                                for i in range {
                                    let c = &changes[i];
                                    let text = format!(
                                        "{}    {}  →  {}",
                                        c["before"]["refno"]
                                            .as_str()
                                            .unwrap_or("")
                                            .replace('_', "/"),
                                        room_numbers(rooms, &c["before"]["effective"]),
                                        room_numbers(rooms, &c["after"]["effective"])
                                    );
                                    ui.add(
                                        Label::new(RichText::new(text).font(Font::label(d)))
                                            .truncate(),
                                    )
                                    .on_hover_text(format!(
                                        "{}\n{}",
                                        group(rooms, &c["before"]["effective"]),
                                        group(rooms, &c["after"]["effective"])
                                    ));
                                }
                            });
                        if ctrl::link(ui, t, d, "撤销整批", ph::ARROW_COUNTER_CLOCKWISE).clicked()
                        {
                            undo = Some(b.to_string());
                        }
                    });
                    ctrl::rule(ui, t);
                });
            }
        }
        if found == 0 {
            let msg = if !needle.is_empty() {
                "未找到匹配项，请更改筛选条件"
            } else if tab == 0 {
                "暂无人工指定的构件"
            } else {
                "暂无历史批次"
            };
            ctrl::message(ui, t, d, msg, false);
        }
        if let Some(b) = undo {
            self.history = None;
            self.undo = Some(b);
        }
        if let Some(items) = action {
            self.open(items, None, tx);
        }
    }
    fn enter_history(&mut self, tx: &Sender<Req>) {
        let back = std::mem::take(self);
        self.seq = back.seq;
        self.history(0, tx);
        self.records_tab = usize::from(back.success);
        if !back.success {
            self.return_to = Some(Box::new(back));
        }
    }
    fn close_or_back(&mut self) {
        if self.busy {
            return;
        }
        if !self.preview.is_null() {
            self.preview = Value::Null;
            self.notice.clear();
        } else if let Some(back) = self.return_to.take() {
            let seq = self.seq;
            *self = *back;
            self.seq = seq;
        } else {
            self.invalidate();
        }
    }
    fn footer(&mut self, ui: &mut Ui, t: &Tokens, d: Density, tx: &Sender<Req>) {
        let small = ui.available_width() < d.px(460.);
        if self.busy {
            ui.spinner();
            ui.label(if matches!(self.op, "apply" | "review" | "revert") {
                "正在保存，请稍候…"
            } else {
                "正在读取…"
            });
            return;
        }
        if self.success {
            if ctrl::link(ui, t, d, "查看记录", ph::CLOCK_COUNTER_CLOCKWISE).clicked() {
                self.enter_history(tx);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ctrl::button(ui, t, d, "完成", "", true, true).clicked() {
                    self.invalidate()
                }
            });
            return;
        }
        if self.info.is_null() || self.history.as_ref().is_some_and(Value::is_null) {
            if ctrl::button(ui, t, d, "重新读取", "", true, true).clicked() {
                self.notice.clear();
                self.dispatch("resolve",json!({"refnos":self.ids,"all_corrections":self.history.is_some(),"descendants":self.ids.len()==1}),tx);
            }
            return;
        }
        if let Some(data) = &self.history {
            let mut page = None;
            if self.records_tab == 1 {
                if ctrl::button(ui, t, d, "上一页", "", false, self.start > 0).clicked() {
                    page = Some(self.start.saturating_sub(15));
                }
                ui.label(format!("第 {} 页", self.start / 15 + 1));
                if ctrl::button(ui, t, d, "下一页", "", false, data["more"] == true).clicked() {
                    page = Some(self.start + 15);
                }
            } else if !self.selected.is_empty()
                && ctrl::button(
                    ui,
                    t,
                    d,
                    &format!("批量复核 ({})", self.selected.len()),
                    "",
                    true,
                    true,
                )
                .clicked()
            {
                let targets = self
                    .selected
                    .iter()
                    .filter_map(|v| crate::room_catalog::parse(v))
                    .collect();
                self.open(targets, None, tx);
                return;
            }
            if let Some(page) = page {
                self.start = page;
                self.dispatch("history", Value::Null, tx);
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ctrl::button(
                    ui,
                    t,
                    d,
                    if self.return_to.is_some() {
                        "返回"
                    } else {
                        "关闭"
                    },
                    "",
                    false,
                    true,
                )
                .clicked()
                {
                    self.close_or_back()
                }
            });
            return;
        }
        if !self.preview.is_null() {
            let count = self.preview["changes"].as_array().map_or(0, Vec::len);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let submit = if count == 1 {
                    "确认保存"
                } else if small {
                    "保存整批"
                } else {
                    "确认保存整批变更"
                };
                if ctrl::button(ui, t, d, submit, "", true, count > 0).clicked() {
                    let op = match self.request["edit"]["action"].as_str() {
                        Some("undo" | "reset") => "revert",
                        Some("confirm") => "review",
                        _ => "apply",
                    };
                    self.dispatch(op, self.request.clone(), tx);
                } else if ctrl::button(ui, t, d, "返回修改", "", false, true).clicked() {
                    self.close_or_back()
                }
            });
            return;
        }
        if self.undo.is_none()
            && ctrl::link(
                ui,
                t,
                d,
                if small { "记录" } else { "纠正记录" },
                ph::CLOCK_COUNTER_CLOCKWISE,
            )
            .clicked()
        {
            self.enter_history(tx);
            return;
        }
        let block = self.blocked(&self.choices());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let r = ctrl::button(
                ui,
                t,
                d,
                if small {
                    "预览变更"
                } else {
                    "预览变更并校验权限"
                },
                "",
                true,
                block.is_none(),
            );
            if let Some(reason) = block {
                r.on_disabled_hover_text(reason);
            } else if r.clicked() {
                self.stage(tx);
            }
            if ctrl::button(ui, t, d, "取消", "", false, true).clicked() {
                self.close_or_back();
            }
        });
    }
    pub fn show(&mut self, ctx: &egui::Context, t: &Tokens, d: Density, tx: &Sender<Req>) {
        if !self.visible {
            return;
        }
        if self.history.as_ref().is_some_and(Value::is_null)
            && self.op == "resolve"
            && !self.busy
            && !self.info.is_null()
        {
            self.dispatch("history", Value::Null, tx);
        }
        let title = if self.success {
            "房间归属已保存"
        } else if self.history.is_some() {
            "房间归属纠正记录"
        } else if !self.preview.is_null() {
            "变更预览"
        } else if self.undo.is_some() {
            "撤销历史批次"
        } else {
            "修改所属房间"
        };
        let width = (ctx.content_rect().width() - d.px(24.)).clamp(
            d.px(238.),
            d.px(if self.history.is_some() { 670. } else { 584. }),
        );
        let height = (ctx.content_rect().height() - d.px(134.)).max(d.px(86.));
        let dismiss = !self.busy
            && !egui::Popup::is_any_open(ctx)
            && !ctx.text_edit_focused()
            && !ctrl::composing(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if dismiss {
            self.close_or_back();
            return;
        }
        let mut close = false;
        egui::Modal::new(egui::Id::unique("assignment-editor"))
            .frame(
                widgets::panel_frame(t)
                    .inner_margin(0)
                    .shadow(t.room_shadow()),
            )
            .backdrop_color(t.room_backdrop())
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                ctrl::band(ui, t, d, false, |ui| {
                    ui.label(
                        RichText::new(if self.history.is_some() {
                            ph::CLOCK_COUNTER_CLOCKWISE
                        } else {
                            ph::DOOR_OPEN
                        })
                        .font(Font::icon(d, 18.))
                        .color(t.accent_strong),
                    );
                    ui.label(
                        RichText::new(title)
                            .font(Font::title(d))
                            .color(t.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.busy, widgets::tool_btn(t, d, ph::X, false))
                            .on_hover_text(if !self.preview.is_null() || self.return_to.is_some() {
                                "返回  Esc"
                            } else {
                                "关闭  Esc"
                            })
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                ScrollArea::vertical()
                    .id_salt(("room-body", title, self.seq))
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let pad = if width < d.px(420.) { 12. } else { 18. };
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(d.px(pad) as i8, d.px(15.) as i8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing = vec2(d.px(9.), d.px(9.));
                                ui.spacing_mut().interact_size.y = d.input_h();
                                if self.success {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(ph::CHECK_CIRCLE)
                                                .font(Font::icon(d, 24.))
                                                .color(t.success),
                                        );
                                        ui.label(
                                            RichText::new("已保存，房间归属已更新")
                                                .font(Font::strong(d))
                                                .color(t.success),
                                        );
                                    });
                                    field(ui, t, d, "批次号", |ui| {
                                        ui.label(
                                            RichText::new(
                                                self.request["batch"].as_str().unwrap_or_default(),
                                            )
                                            .font(Font::mono_meta(d)),
                                        );
                                    });
                                } else if self.busy {
                                    ui.label(if self.op == "preview" {
                                        "正在校验受影响的 SITE 和构件…"
                                    } else if matches!(self.op, "apply" | "review" | "revert") {
                                        "正在提交房间变更…"
                                    } else {
                                        "正在核对房间归属…"
                                    });
                                } else {
                                    if !self.notice.is_empty() {
                                        ctrl::message(ui, t, d, &self.notice, true);
                                    }
                                    if self.history.is_some() {
                                        if !self.history.as_ref().is_some_and(Value::is_null) {
                                            self.records(ui, t, d, tx);
                                        }
                                    } else if !self.preview.is_null() {
                                        self.preview_view(ui, t, d);
                                    } else if !self.info.is_null() {
                                        self.form(ui, t, d, tx);
                                    }
                                }
                            });
                    });
                ctrl::band(ui, t, d, true, |ui| self.footer(ui, t, d, tx));
            });
        if close {
            self.close_or_back()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Editor {
        Editor {
            ids: ["1_2".into()].into(),
            from: "a".into(),
            info: json!({"rows":[{"refno":"1_2","effective":["a"],"status":"automatic"}]}),
            ..Default::default()
        }
    }
    #[test]
    fn no_duplicate_or_implicit_multi_room_submission() {
        let mut e = sample();
        assert!(e.blocked(&e.choices()).is_some());
        e.reason = "图纸复核".into();
        e.to = "a".into();
        assert!(e.blocked(&e.choices()).is_some());
        e.to = "b".into();
        assert!(e.blocked(&e.choices()).is_none());
        e.set_mode(1);
        e.to = "b".into();
        assert!(e.blocked(&e.choices()).is_some());
        e.primary = "b".into();
        assert!(e.blocked(&e.choices()).is_none());
        e.set_mode(2);
        assert!(e.blocked(&e.choices()).is_some());
        e.allow_empty = true;
        assert!(e.blocked(&e.choices()).is_none());
    }
    #[test]
    fn draft_survives_history_and_preview() {
        let mut e = sample();
        e.reason = "test".into();
        e.to = "b".into();
        let (tx, _) = std::sync::mpsc::channel();
        e.enter_history(&tx);
        e.busy = false;
        e.close_or_back();
        assert_eq!(e.reason, "test");
        assert_eq!(e.to, "b");
        e.preview = json!({"changes":[]});
        e.close_or_back();
        assert!(e.preview.is_null());
        assert_eq!(e.to, "b");
    }
}
