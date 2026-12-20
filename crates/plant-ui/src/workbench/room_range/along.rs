use super::*;
use crate::branch_structure::{Event, Job, KINDS};
use crate::branch_structure::{Mark, Mode, folded_key};

pub(super) struct Panel {
    active: bool,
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
    pub(super) fn show(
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
            if let Some(source) = parse_id(&self.source) {
                send(
                    cmds,
                    Event::Run(Job {
                        source,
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
        if mode != a.mode {
            send(cmds, Event::Display(mode));
        }
        let mut f = a.filters;
        let mut merge = a.merge;
        ui.horizontal_wrapped(|ui| {
            for (i, (_, name)) in KINDS.iter().enumerate() {
                ui.checkbox(&mut f[i], *name);
            }
        });
        if mode == Mode::Smart {
            ui.checkbox(&mut merge, "合并连续重复标注");
        }
        if f != a.filters || merge != a.merge {
            send(cmds, Event::Filter(f, merge));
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
            "已排除其他专业 {} 项次（按段累计）",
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
                .filter(|(_, r)| a.visible(r))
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
        let mut ids: Vec<_> = p
            .segments
            .iter()
            .flat_map(|s| s.readings.iter())
            .filter(|r| a.visible(r))
            .filter_map(|r| parse_id(&r.target))
            .collect();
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
                    "所选类型范围内无匹配"
                });
            }
        }
        if a.hover != hover {
            send(cmds, Event::Hover(hover));
        }
        true
    }
}
