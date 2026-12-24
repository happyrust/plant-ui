use super::*;
use crate::branch_structure::{Event, Job, KINDS};
use crate::branch_structure::{Mark, Mode, folded_key};
use crate::route_settings::LabelRange;
use crate::route_settings::{GROUPS, Library, PRESETS, Settings};

#[derive(Clone)]
pub(in crate::workbench) struct Panel {
    pub(in crate::workbench) active: bool,
    editing: bool,
    name: String,
    message: String,
    follow: bool,
    source: String,
    angle: f32,
    radius: f32,
    previous: Option<RefU64>,
    due: Option<f64>,
    tab: usize,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            active: false,
            editing: false,
            name: String::new(),
            message: String::new(),
            follow: true,
            source: String::new(),
            angle: 5.,
            radius: 5000.,
            previous: None,
            due: None,
            tab: 0,
        }
    }
}
fn send(cmds: &mut Vec<Cmd>, e: Event) {
    dispatch(cmds, Action::Along(e))
}
impl Panel {
    fn settings(&mut self, ui: &mut Ui, lib: &mut Library, t: &Tokens) {
        ui.horizontal_wrapped(|ui| {
            ui.label("测量方案");
            egui::ComboBox::from_id_salt("clearance-config")
                .selected_text(lib.label())
                .width(125.)
                .show_ui(ui, |ui| {
                    for (i, label) in PRESETS.iter().enumerate() {
                        ui.selectable_value(&mut lib.current, Settings::preset(i), *label);
                    }
                    for (name, saved) in &lib.saved {
                        ui.selectable_value(&mut lib.current, saved.clone(), name);
                    }
                });
            if button(ui, "另存为") {
                self.editing = !self.editing;
                self.message.clear();
            }
            if button(ui, "恢复默认") {
                lib.current = Settings::default();
                self.message.clear();
            }
        });
        ui.horizontal(|ui| {
            ui.label("标注范围");
            egui::ComboBox::from_id_salt("clearance-label-range")
                .selected_text(lib.current.label_range.title())
                .width(155.)
                .show_ui(ui, |ui| {
                    for range in [LabelRange::Nearest, LabelRange::PerKind, LabelRange::All] {
                        ui.selectable_value(&mut lib.current.label_range, range, range.title());
                    }
                });
        });
        if self.editing {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.name)
                        .desired_width(145.)
                        .char_limit(32)
                        .hint_text("输入方案名称"),
                );
                if button(ui, "保存方案") {
                    match lib.save(&self.name) {
                        Ok(()) => {
                            self.message = format!("已保存方案「{}」", self.name.trim());
                            self.editing = false;
                            self.name.clear();
                        }
                        Err(e) => self.message = e.into(),
                    }
                }
            });
        }
        if let Some(i) = lib.saved.iter().position(|(_, s)| *s == lib.current)
            && button(ui, "移除当前方案")
        {
            lib.saved.remove(i);
            self.message.clear();
        }
        if !self.message.is_empty() {
            ui.weak(&self.message);
        }
        let c = &mut lib.current;
        egui::CollapsingHeader::new("专业与构件")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (on, name) in c.disciplines.iter_mut().zip(GROUPS) {
                        ui.checkbox(on, name);
                    }
                });
                egui::Grid::new("clearance-settings")
                    .striped(true)
                    .min_col_width(44.)
                    .spacing([9., 3.])
                    .show(ui, |ui| {
                        for heading in ["构件类型", "测量", "模型", "标注"] {
                            ui.strong(heading);
                        }
                        ui.end_row();
                        for (rule, (_, name)) in c.rules.iter_mut().zip(KINDS) {
                            ui.label(name);
                            for (field, mut on) in [rule.measure, rule.model, rule.label]
                                .into_iter()
                                .enumerate()
                            {
                                if ui
                                    .checkbox(&mut on, "")
                                    .on_hover_text(format!(
                                        "{name} · {}",
                                        ["测量", "模型", "标注"][field]
                                    ))
                                    .changed()
                                {
                                    rule.change(field, on);
                                }
                            }
                            ui.end_row();
                        }
                    });
                ui.weak("标注会开启测量和模型。只选模型时仅作参照。");
            });
        ui.collapsing("三维显示与风险", |ui| {
            ui.add(
                egui::Slider::new(&mut c.transparency, 30..=95)
                    .suffix("%")
                    .text("结构透明度"),
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut c.highlight, "高亮当前目标");
                ui.checkbox(&mut c.merge, "合并连续标注");
                ui.checkbox(&mut c.intersections, "只看相交");
                ui.checkbox(&mut c.warn, "提示已发现相交");
            });
        });
        if !c.disciplines.iter().any(|v| *v) {
            ui.colored_label(t.warn, "请至少选择一个专业范围");
        }
        if !c.rules.iter().any(|v| v.measure) {
            ui.weak("未选择测量类别，仅展示已勾选的参照模型。");
        }
    }

    pub(in crate::workbench) fn show(
        &mut self,
        ui: &mut Ui,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
        t: &Tokens,
    ) -> bool {
        let a = &vm.room_range.along;
        if ui.checkbox(&mut self.active, "沿线自动测量").changed() {
            self.previous = None;
            self.due = None;
            send(cmds, Event::Clear);
        }
        if !self.active {
            return false;
        }
        let now = ui.input(|i| i.time);
        let selected = vm.selection.primary();
        if ui
            .checkbox(&mut self.follow, "跟随选中的管道或管件")
            .changed()
        {
            self.previous = None;
            self.due = None;
        }
        if self.follow && selected != self.previous {
            self.previous = selected;
            if selected.is_none() {
                self.due = None;
                send(cmds, Event::Clear);
            }
            if let Some(id) = selected
                && !a.report.as_ref().is_some_and(|p| {
                    p.segments
                        .iter()
                        .any(|s| s.readings.iter().any(|r| parse_id(&r.target) == Some(id)))
                })
            {
                self.source = id.to_string();
                self.due = Some(now + 0.35);
                send(cmds, Event::Clear);
            }
        }
        let mut changed = ui.text_edit_singleline(&mut self.source).changed();
        ui.horizontal_wrapped(|ui| {
            ui.label("搜索半径");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut self.radius)
                        .range(1.0..=100000.0)
                        .suffix(" mm"),
                )
                .changed();
            ui.label("梁柱容差");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut self.angle)
                        .range(0.0..=45.0)
                        .suffix("°"),
                )
                .changed();
        });
        if changed {
            self.due = None;
            send(cmds, Event::Clear);
        }
        let mut run = self.due.is_some_and(|d| now >= d);
        if self.due.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        ui.horizontal_wrapped(|ui| {
            run |= button(ui, "重新计算");
            if button(ui, "停止") {
                self.due = None;
                run = false;
                send(cmds, Event::Stop);
            }
            if button(ui, "清除") {
                self.due = None;
                run = false;
                send(cmds, Event::Clear);
            }
        });
        if run {
            self.due = None;
            if !a.library.current.disciplines.iter().any(|v| *v) {
                run = false;
            }
        }
        if run {
            if let Some(source) = parse_id(&self.source) {
                send(
                    cmds,
                    Event::Run(Job {
                        source,
                        scope: a.library.current.scope(),
                        radius: self.radius,
                        angle: self.angle,
                        snapshot: None,
                        offset: 0,
                    }),
                );
            }
        }
        if parse_id(&self.source).is_none() {
            ui.weak("选择管道或填写构件编号");
        }
        if let Some(m) = &a.error {
            ui.colored_label(t.warn, m);
        }
        if a.job.is_some() {
            ui.spinner();
        }
        let mut mode = a.mode;
        ui.horizontal_wrapped(|ui| {
            for (value, name) in [
                (Mode::Smart, "智能显示"),
                (Mode::All, "全部显示"),
                (Mode::Current, "当前管段"),
            ] {
                ui.selectable_value(&mut mode, value, name);
            }
        });
        let mut library = a.library.clone();
        library.current.mode = mode;
        self.settings(ui, &mut library, t);
        if library != a.library {
            if library.current.scope() != a.library.current.scope() {
                self.due = if parse_id(&self.source).is_some()
                    && library.current.disciplines.iter().any(|x| *x)
                {
                    Some(now + 0.30)
                } else {
                    None
                };
                ui.ctx().request_repaint();
            }
            send(cmds, Event::Configure(Box::new(library)));
        }
        if let Some(error) = &a.config_error {
            ui.colored_label(t.warn, error);
        }
        if a.library.current.label_range == LabelRange::Nearest
            && let Some(&(i, j, r)) = a.marks().first()
        {
            let caption = if a.job.is_some() || a.report.as_ref().is_some_and(|p| a.done < p.total)
            {
                "当前最小"
            } else {
                "最近"
            };
            if button(ui, &format!("{caption} · 第 {} 段    {}", i + 1, r.label())) {
                send(cmds, Event::Focus(Mark(i, j)));
                let min = std::array::from_fn(|k| f64::from(r.from[k].min(r.to[k])) - 500.);
                let max = std::array::from_fn(|k| f64::from(r.from[k].max(r.to[k])) + 500.);
                if let (Some(target), Some(branch)) = (
                    parse_id(&r.target),
                    a.report.as_ref().and_then(|p| parse_id(&p.branch)),
                ) {
                    scene(
                        cmds,
                        Op::Locate,
                        vec![target, branch],
                        Some(Aabb { min, max }),
                    );
                }
            }
        }
        if a.library.current.warn && !a.risks.is_empty() {
            ui.collapsing(
                format!("本分支已发现 {} 条相交记录（含已筛除项）", a.risks.len()),
                |ui| {
                    for ((index, target, _), label) in &a.risks {
                        ui.colored_label(
                            t.danger,
                            format!("第 {} 段 · {label} · {target}", index + 1),
                        );
                    }
                },
            );
        }
        let Some(p) = &a.report else { return true };
        ui.label(format!(
            "{} · 已精算 {}/{} 段 · ≈ 估算",
            p.branch, a.done, p.total
        ));
        if p.truncated || p.segments.iter().any(|s| !s.warnings.is_empty()) {
            ui.colored_label(t.warn, "覆盖不完整，请查看计算异常");
        }
        ui.weak(format!(
            "已排除范围外专业 {} 项次（按段累计）",
            p.segments.iter().map(|s| s.excluded).sum::<usize>()
        ));
        if mode == Mode::Current {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(a.current > 0, egui::Button::new("上一段"))
                    .clicked()
                {
                    send(cmds, Event::Current(a.current.saturating_sub(1)))
                }
                ui.label(format!("第 {} 段", a.current + 1));
                if ui
                    .add_enabled(a.current + 1 < p.total, egui::Button::new("下一段"))
                    .clicked()
                {
                    send(cmds, Event::Current(a.current + 1))
                }
            });
        }
        if mode != Mode::All {
            let folded = ui
                .data(|d| d.get_temp::<Vec<Mark>>(folded_key()))
                .unwrap_or_default();
            let rows = folded
                .into_iter()
                .filter_map(|m| Some((m, p.segments.get(m.0)?.readings.get(m.1)?)))
                .filter(|(m, r)| a.annotated(r) && (mode != Mode::Current || m.0 == a.current))
                .collect::<Vec<_>>();
            if !rows.is_empty() {
                let risks = rows.iter().filter(|(_, r)| r.intersects).count();
                ui.collapsing(
                    format!("另有 {} 项 · 含 {risks} 处相交", rows.len()),
                    |ui| {
                        for (m, r) in rows {
                            if button(
                                ui,
                                &format!("第 {} 段 · {} {}", m.0 + 1, r.label(), r.target),
                            ) {
                                send(cmds, Event::Focus(m));
                                if let (Some(target), Some(br)) =
                                    (parse_id(&r.target), parse_id(&p.branch))
                                {
                                    let min = std::array::from_fn(|i| {
                                        f64::from(r.from[i].min(r.to[i])) - 500.
                                    });
                                    let max = std::array::from_fn(|i| {
                                        f64::from(r.from[i].max(r.to[i])) + 500.
                                    });
                                    scene(
                                        cmds,
                                        Op::Locate,
                                        vec![target, br],
                                        Some(Aabb { min, max }),
                                    );
                                }
                            }
                        }
                    },
                );
            }
        }
        if let Some(m) = a.focus
            && let Some(row) = p.segments.get(m.0).and_then(|s| s.readings.get(m.1))
        {
            ui.weak(row.detail());
        }
        let mut ids: Vec<_> = a.scene_targets().into_iter().collect();
        let Some(branch) = parse_id(&p.branch) else {
            return true;
        };
        ids.push(branch);
        ui.horizontal_wrapped(|ui| {
            if button(ui, "仅显示") {
                scene(cmds, Op::Only, ids.clone(), None);
            }
            if button(ui, "淡化其他") {
                scene(cmds, Op::Isolate, ids, None);
            }
            if button(ui, "恢复") {
                dispatch(cmds, Action::Restore);
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (i, name) in ["正式结果", "待核实项", "计算异常", "已跳过成员"]
                .iter()
                .enumerate()
            {
                ui.selectable_value(&mut self.tab, i, *name);
            }
        });
        let mut hover = None;
        let skipped = |w: &String| p.skipped_members.contains(w) || w.contains("零长度");
        if self.tab == 3 {
            let mut shown = 0;
            for w in p.warnings.iter().filter(|w| skipped(w)) {
                ui.label(w);
                shown += 1;
            }
            if shown == 0 {
                ui.weak("无跳过成员");
            }
            if a.hover.is_some() {
                send(cmds, Event::Hover(None));
            }
            return true;
        }
        if self.tab == 2 {
            for w in p.warnings.iter().filter(|w| !skipped(w)) {
                ui.label(w);
            }
            if p.truncated {
                ui.label("搜索已截断，请缩小半径。");
            }
        }
        for (i, s) in p.segments.iter().enumerate() {
            if self.tab == 2 && s.warnings.is_empty() {
                continue;
            }
            ui.separator();
            ui.strong(format!("第 {} 段 · {} {}", i + 1, s.noun, s.key));
            if self.tab == 2 {
                for w in &s.warnings {
                    ui.label(w);
                }
                continue;
            }
            if p.truncated || !s.warnings.is_empty() {
                ui.colored_label(t.warn, "本段覆盖不全，距离仅供核查");
            }
            let mut any = false;
            for (j, r) in s.readings.iter().enumerate() {
                if r.pending != (self.tab == 1) || !a.visible(r) {
                    continue;
                }
                any = true;
                let color = if r.intersects {
                    t.danger
                } else if r.pending {
                    t.warn
                } else {
                    t.text_primary
                };
                let resp = ui.selectable_label(
                    false,
                    RichText::new(format!("{}  {}", r.label(), r.target)).color(color),
                );
                let resp = resp.on_hover_text(r.detail());
                if resp.hovered() {
                    hover = Some((i, j));
                }
                if resp.clicked()
                    && let Some(target) = parse_id(&r.target)
                {
                    send(cmds, Event::Focus(Mark(i, j)));
                    let min = std::array::from_fn(|k| f64::from(r.from[k].min(r.to[k])) - 500.);
                    let max = std::array::from_fn(|k| f64::from(r.from[k].max(r.to[k])) + 500.);
                    scene(
                        cmds,
                        Op::Locate,
                        vec![target, branch],
                        Some(Aabb { min, max }),
                    );
                }
            }
            if !any {
                ui.weak(if p.truncated || !s.warnings.is_empty() {
                    "未完整核实"
                } else if i >= a.done {
                    "等待精算"
                } else {
                    if a.library.current.intersections {
                        "当前筛选无相交记录"
                    } else {
                        "所选类型范围内无匹配"
                    }
                });
            }
        }
        if a.hover != hover {
            send(cmds, Event::Hover(hover));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(
        ctx: &egui::Context,
        panel: &mut Panel,
        lib: &mut Library,
        events: Vec<egui::Event>,
        now: f64,
    ) -> Vec<(String, egui::Rect)> {
        fn collect(shape: &egui::Shape, boxes: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(text) => boxes.push((
                    text.galley.text().to_owned(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                )),
                egui::Shape::Vec(parts) => {
                    for child in parts {
                        collect(child, boxes);
                    }
                }
                _ => {}
            }
        }
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(275., 850.));
        let input = egui::RawInput {
            screen_rect: Some(bounds),
            events,
            time: Some(now),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            ui.set_width(245.);
            panel.settings(ui, lib, &crate::style::theme_tokens::current());
        });
        let mut boxes = Vec::new();
        for shape in &out.shapes {
            collect(&shape.shape, &mut boxes);
        }
        out.textures_delta.clear();
        boxes
    }

    #[test]
    fn settings_panel_switches_the_actual_range() {
        let ctx = egui::Context::default();
        let mut panel = Panel::default();
        let mut lib = Library::default();
        let mut t = 0.;
        let mut paint = |events| {
            t += 0.25;
            frame(&ctx, &mut panel, &mut lib, events, t)
        };
        paint(Vec::new());
        let mut boxes = paint(Vec::new());
        let mut click = |target: &str, boxes: &[(String, egui::Rect)]| {
            let pos = boxes
                .iter()
                .find(|(text, _)| text == target)
                .unwrap_or_else(|| {
                    panic!(
                        "未绘制 {target}，面板中有 {:?}",
                        boxes.iter().map(|(t, _)| t).collect::<Vec<_>>()
                    )
                })
                .1
                .center();
            paint(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                paint(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::default(),
                    },
                ]);
            }
            paint(Vec::new())
        };
        for (current, next) in [
            ("仅标最近距离", "各类最近"),
            ("各类最近", "沿线全部"),
            ("沿线全部", "仅标最近距离"),
        ] {
            boxes = click(current, &boxes);
            boxes = click(next, &boxes);
            assert!(boxes.iter().any(|(t, _)| t == next));
        }
        boxes = click("综合土建净距", &boxes);
        boxes = click("楼板净距", &boxes);
        assert!(boxes.iter().any(|(text, _)| text == "楼板净距"));
        assert_eq!(lib.current.scope().measure_kinds, ["above", "below"]);
        assert_eq!(lib.current.label_range, LabelRange::Nearest);
    }
}
