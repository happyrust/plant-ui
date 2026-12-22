//! A ray can hit many visible components. Its nearest point is always the default.
//! The normal selection cycle must never advance a measurement behind that point.
use super::{Choices, Pending, State, project_point};
use crate::{
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::{PickHit, WorkbenchVm},
};
use egui::{Align, Align2, Layout, Pos2, Rect, RichText, Stroke, Ui, vec2};
use egui_phosphor::regular as ph;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Endpoint {
    hit: PickHit,
    index: usize,
    count: usize,
    layers: Option<Arc<[PickHit]>>,
}

impl Endpoint {
    fn description(&self) -> String {
        let h = &self.hit;
        let name = h.caption();
        let title = match h.separate_id() {
            Some(id) => format!("{name}  {id}"),
            None => name,
        };
        format!("{title}  ·  第 {} 层，共 {} 层", self.index + 1, self.count)
    }
}

/// Rendering maps PDMS to (x, z, -y). Only the readout uses the inverse map.
/// Keep the world coordinates for projecting the endpoint labels.
fn offsets(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    let delta = |i: usize| f64::from(b[i]) - f64::from(a[i]);
    [delta(0), -delta(2), delta(1)].map(|v| if v.abs() < 0.005 { 0. } else { v })
}
fn distance(a: [f32; 3], b: [f32; 3]) -> f64 {
    a.into_iter()
        .zip(b)
        .map(|(a, b)| (f64::from(b) - f64::from(a)).powi(2))
        .sum::<f64>()
        .sqrt()
}
fn axis_text(a: [f32; 3], b: [f32; 3]) -> String {
    let [x, y, z] = offsets(a, b);
    format!("ΔX {x:+.2}   ΔY {y:+.2}   ΔZ {z:+.2} mm")
}

#[derive(Clone, Default)]
pub(super) struct Measurement {
    pub(super) points: Vec<Endpoint>,
    pub(super) missed: bool,
    obscured: bool,
    previous: Option<Arc<str>>,
    editing:bool,
    expanded: bool,
    folded: bool,
    inline_available: bool,
    // The opener toggles the panel. Pressing it must not dismiss and reopen it.
    pub(super) popover: Option<Rect>,
    copied_until: f64,
}

impl Measurement {
    pub(super) fn sync_visibility(&mut self, scene: &crate::room_range::Scene) {
        self.obscured = self
            .points
            .iter()
            .any(|p| scene.hit_hidden(p.hit.refno, p.hit.segment.as_ref()));
        if self.obscured {
            self.popover = None;
        }
    }

    pub(super) fn invalidate_layers(&mut self) {
        for point in &mut self.points {
            point.layers = None;
        }
    }

    pub(super) fn accept(&mut self, hits: Arc<[PickHit]>, index: usize, replace: Option<usize>) {
        let Some(hit) = hits.get(index) else { return };
        // 隐藏期间重新点取应从 A 开始，不能与已看不见的半组测点拼接。
        if self.obscured {
            if replace.is_some() {
                return;
            }
            self.obscured = false;
            self.editing=false;
            if self.points.len() == 1 {
                self.points.clear();
            }
        }
        let point = Endpoint {
            hit: hit.clone(),
            index,
            count: hits.len(),
            layers: (hits.len() > 1).then_some(hits),
        };
        if let Some(slot) = replace {
            let Some(target) = self.points.get_mut(slot) else {
                return;
            };
            *target = point;
        } else {
            if let Some(report) = self.report() {
                self.previous = Some(report.into());
                self.points.clear();
            }
            self.points.push(point);
        }
        self.missed = false;
        self.copied_until = 0.;
    }

    pub(super) fn save(&mut self,cmds:&mut Vec<crate::Cmd>,update:bool){
        use crate::measurement::{self as m,Anchor,Action,Tool};
        if self.points.len()!=2{return}
        let inputs=self.points.iter().map(|pt|{
            let mut a=Anchor::named(pt.hit.refno,m::design(pt.hit.point_mm),pt.description());
            a.segment=pt.hit.segment.clone();a
        }).collect::<Vec<_>>();
        if let Ok(row)=m::calculate(Tool::Distance,&Default::default(),&inputs){
            let replacing=std::mem::take(&mut self.editing)||update;
            cmds.push(crate::Cmd::Measure(Action::Legacy(Box::new(row),replacing)))
        }
    }
    fn reselect_b(&mut self) {
        self.editing=self.points.len()==2;
        self.points.truncate(1);
        self.missed = false;
        self.copied_until = 0.;
    }
    pub(super) fn total(&self) -> Option<f64> {
        let [a, b] = &self.points[..] else {
            return None;
        };
        Some(distance(a.hit.point_mm, b.hit.point_mm))
    }
    fn report(&self) -> Option<String> {
        let [a, b] = &self.points[..] else {
            return None;
        };
        Some(format!(
            "距离 {:.2} mm\nA  {}\nB  {}\n{}",
            self.total()?,
            a.description(),
            b.description(),
            axis_text(a.hit.point_mm, b.hit.point_mm)
        ))
    }
    pub(super) fn prompt(&self, compact: bool) -> String {
        if self.obscured {
            return if compact {
                "测点已隐藏"
            } else {
                "关联构件已隐藏，点选可开始新测量"
            }
            .into();
        }
        match self.points.len() {
            0 if self.missed => "重选第一点".into(),
            0 if compact => "选第一点".into(),
            0 => "请选择第一个表面点".into(),
            1 if self.missed => "重选第二点".into(),
            1 if compact => "选第二点".into(),
            1 => "请选择第二个表面点".into(),
            _ if compact || self.folded || !self.inline_available => {
                format!("{:.2} mm", self.total().unwrap_or_default())
            }
            _ => "点击表面开始下一组".into(),
        }
    }
    fn copy(&mut self, ui: &Ui, text: String) {
        ui.ctx().copy_text(text);
        self.copied_until = ui.input(|i| i.time) + 1.4;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(1420));
    }
    fn height(&self, d: Density) -> f32 {
        let full = self.points.len() == 2;
        let rows = self.points.len() + usize::from(full && self.expanded) * 3;
        d.px(48.
            + rows as f32 * 28.
            + if full || self.previous.is_some() {
                32.
            } else {
                0.
            })
    }
}

fn label_position(
    at: Pos2,
    other: Option<Pos2>,
    occupied: Option<Pos2>,
    bounds: Rect,
    d: Density,
    avoid: &[Rect],
    second: bool,
) -> Option<Pos2> {
    let safe = bounds.shrink(d.px(11.));
    if !safe.is_positive() {
        return None;
    }
    let candidates = [
        (1., -1.),
        (-1., 1.),
        (-1., -1.),
        (1., 1.),
        (0., -1.35),
        (0., 1.35),
        (1.35, 0.),
        (-1.35, 0.),
        // 靠边时多组偏移会被钳到同一点，沿边为第二个标签保留空间。
        (2.5, 0.),
        (0., 2.5),
        (-2.5, 0.),
        (0., -2.5),
    ];
    let sign = if second { -1. } else { 1. };
    let clear = |p: Pos2| {
        p.distance(at) >= d.px(13.)
            && occupied.is_none_or(|q| q.distance(p) >= d.px(22.))
            && other.is_none_or(|q| q.distance(p) >= d.px(14.))
            && avoid
                .iter()
                .all(|r| !r.is_positive() || !r.expand(d.px(10.)).contains(p))
    };
    let offsets = candidates
        .into_iter()
        .map(|(x, y)| safe.clamp(at + vec2(x, y) * (sign * d.px(16.))));
    // 在很矮的分栏中，沿工具栏和房间控件的边缘寻找空位。
    // 如果连圆标都放不下，保留端点和读数，不盖住操作按钮。
    offsets.clone().find(|&p| clear(p)).or_else(|| {
        avoid
            .iter()
            .filter(|r| r.is_positive())
            .flat_map(|r| {
                let edge = r.expand(d.px(11.5));
                offsets.clone().flat_map(move |p| {
                    [
                        safe.clamp(egui::pos2(p.x, edge.top())),
                        safe.clamp(egui::pos2(p.x, edge.bottom())),
                        safe.clamp(egui::pos2(edge.left(), p.y)),
                        safe.clamp(egui::pos2(edge.right(), p.y)),
                    ]
                })
            })
            .filter(|&p| clear(p))
            .min_by(|p, q| p.distance_sq(at).total_cmp(&q.distance_sq(at)))
    })
}

impl State {
    pub(in crate::workbench) fn paint_measure(
        &self,
        ui: &Ui,
        rect: Rect,
        uv: Rect,
        vm: &WorkbenchVm,
        t: &Tokens,
        d: Density,
        avoid: &[Rect],
    ) -> [Option<Pos2>; 2] {
        if self.measure.obscured {
            return [None; 2];
        }
        let Some(matrix) = vm.measurement_projection.as_ref() else {
            return [None; 2];
        };
        let point = |index: usize| {
            let p = project_point(matrix, self.measure.points.get(index)?.hit.point_mm)?;
            super::super::view3d::texture_uv_to_view(rect, uv, p)
        };
        let endpoints = [point(0), point(1)];
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if let [Some(start), Some(end)] = endpoints {
            painter.line_segment([start, end], Stroke::new(d.px(4.), t.bg_elevated));
            painter.line_segment([start, end], Stroke::new(d.px(2.), t.accent));
        }
        let mut last = None;
        for (i, endpoint) in endpoints.into_iter().enumerate() {
            let Some(at) = endpoint else { continue };
            let label = label_position(at, endpoints[1 - i], last, rect, d, avoid, i == 1);
            if let Some(label) = label {
                last = Some(label);
                painter.line_segment([at, label], Stroke::new(d.px(2.5), t.bg_elevated));
                painter.line_segment([at, label], Stroke::new(d.px(1.), t.accent));
            }
            painter.circle_filled(at, d.px(5.), t.bg_elevated);
            painter.circle_stroke(at, d.px(4.), Stroke::new(d.px(2.), t.accent));
            let Some(label) = label else { continue };
            painter.circle_filled(label, d.px(9.), t.bg_elevated);
            painter.circle_stroke(label, d.px(9.), Stroke::new(d.px(1.), t.accent));
            painter.text(
                label,
                Align2::CENTER_CENTER,
                if i == 0 { "A" } else { "B" },
                Font::meta_strong(d),
                t.accent,
            );
        }
        endpoints
    }

    // Reserve the entire card, including padding, against viewport gestures.
    pub(in crate::workbench) fn measure_card(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        t: &Tokens,
        d: Density,
        avoid: &[Rect],
        points: [Option<Pos2>; 2],
    ) -> Rect {
        if self.measure.obscured || self.measure.points.is_empty() {
            return Rect::NOTHING;
        }
        let width = d.px(286.).min(rect.width() - d.px(74.));
        let height = self.measure.height(d);
        let bottom = rect.bottom() - d.px(56.);
        let mut place = None;
        if width >= d.px(240.) && height <= rect.height() - d.px(106.) {
            for x in [rect.right() - d.px(12.) - width, rect.left() + d.px(60.)] {
                let r = Rect::from_min_size(egui::pos2(x, bottom - height), vec2(width, height));
                if avoid
                    .iter()
                    .any(|v| v.is_positive() && r.expand(d.px(4.)).intersects(*v))
                    || points
                        .iter()
                        .flatten()
                        .any(|p| r.expand(d.px(28.)).contains(*p))
                {
                    continue;
                }
                place = Some(r);
                break;
            }
        }
        self.measure.inline_available = place.is_some();
        if let Some(r) = place
            && !self.measure.folded
            && self.measure.popover.is_none()
        {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("measurement-card")
                    .max_rect(r)
                    .layout(Layout::top_down(Align::Min)),
            );
            child.set_clip_rect(r.intersect(ui.clip_rect()));
            child.painter().rect_filled(r, 7., t.bg_elevated);
            child.painter().rect_stroke(
                r,
                7.,
                Stroke::new(1., t.border_strong),
                egui::StrokeKind::Inside,
            );
            let mut inner = child.new_child(egui::UiBuilder::new().max_rect(r.shrink(d.px(8.))));
            self.card_body(&mut inner, t, d, false);
            return r;
        }
        if self.measure.popover.is_none() {
            return Rect::NOTHING;
        }
        let screen = ui.ctx().content_rect().shrink(d.px(6.));
        let size = vec2(d.px(296.).min(screen.width()), height.min(screen.height()));
        let at = egui::pos2(
            (rect.right() - size.x - d.px(6.)).max(screen.left()),
            (bottom - size.y).max(screen.top()),
        );
        let popup = egui::Area::new(ui.scope_id().with("measure-details"))
            .fixed_pos(at)
            .order(egui::Order::Foreground)
            .movable(false)
            .default_size(size)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(t.bg_elevated)
                    .show(ui, |ui| {
                        ui.set_width((size.x - d.px(18.)).max(1.));
                        egui::ScrollArea::vertical()
                            .max_height((screen.height() - d.px(18.)).max(1.))
                            .show(ui, |ui| self.card_body(ui, t, d, true));
                    });
            });
        if self.choices.is_none()
            && super::pressed_outside(ui, &popup.response, self.measure.popover)
        {
            self.measure.popover = None;
            self.suppress_release = true;
        }
        popup.response.rect
    }

    pub(super) fn detail_button(&mut self, ui: &mut Ui, d: Density, compact: bool) {
        if self.measure.obscured
            || self.measure.points.is_empty()
            || (self.measure.inline_available
                && !self.measure.folded
                && self.measure.popover.is_none())
        {
            return;
        }
        let label = if compact { ph::LIST } else { "读数" };
        let toggle = ui
            .button(RichText::new(label).font(Font::meta(d)))
            .on_hover_text("查看测量结果、换层或复制");
        if toggle.clicked() {
            self.measure.popover = (!self.measure.inline_available
                && self.measure.popover.is_none())
            .then_some(toggle.rect);
            self.measure.folded = false;
        }
    }

    fn card_body(&mut self, ui: &mut Ui, t: &Tokens, d: Density, popup: bool) {
        ui.spacing_mut().item_spacing = vec2(d.px(4.), 0.);
        ui.spacing_mut().button_padding = vec2(d.px(4.), d.px(3.));
        let total = self.measure.total();
        let copied = ui.input(|i| i.time) < self.measure.copied_until;
        ui.horizontal(|ui| {
            ui.set_height(d.px(32.));
            let title = total.map_or_else(|| "两点测距".to_owned(), |v| format!("{v:.2} mm"));
            let width =
                (ui.available_width() - d.px(if total.is_some() { 95. } else { 36. })).max(1.);
            let value = ui
                .allocate_ui_with_layout(
                    vec2(width, d.px(30.)),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let label = egui::Label::new(
                            RichText::new(&title).font(Font::title(d)).color(t.accent),
                        )
                        .truncate()
                        .selectable(false);
                        ui.add(if total.is_some() {
                            label.sense(egui::Sense::click())
                        } else {
                            label
                        })
                    },
                )
                .inner;
            if let Some(mm) = total
                && value
                    .on_hover_text(format!("{title}  ·  复制距离数值"))
                    .clicked()
            {
                self.measure.copy(ui, format!("{mm:.2}"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let icon = if popup { ph::X } else { ph::MINUS };
                if ui.button(icon).on_hover_text("收起读数").clicked() {
                    self.measure.popover = None;
                    self.measure.folded = !popup;
                }
                if total.is_some() {
                    if ui
                        .button(if copied { ph::CHECK } else { ph::COPY_SIMPLE })
                        .on_hover_text("复制完整结果，含端点和工程分轴")
                        .clicked()
                        && let Some(report) = self.measure.report()
                    {
                        self.measure.copy(ui, report);
                    }
                    if ui
                        .button(if self.measure.expanded {
                            ph::CARET_UP
                        } else {
                            ph::CARET_DOWN
                        })
                        .on_hover_text("展开或收起工程分轴（B − A）")
                        .clicked()
                    {
                        self.measure.expanded = !self.measure.expanded;
                    }
                }
            });
        });
        if self.measure.expanded
            && let [a, b] = &self.measure.points[..]
        {
            let values = offsets(a.hit.point_mm, b.hit.point_mm);
            for (axis, v) in ["ΔX", "ΔY", "ΔZ"].into_iter().zip(values) {
                ui.horizontal(|ui| {
                    ui.set_height(d.px(28.));
                    ui.label(
                        RichText::new(axis)
                            .font(Font::meta_strong(d))
                            .color(t.text_secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{v:+.2} mm"))
                                .monospace()
                                .color(t.text_primary),
                        );
                    });
                });
            }
        }
        for (i, pt) in self.measure.points.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.set_height(d.px(28.));
                ui.label(
                    RichText::new(if i == 0 { "A" } else { "B" })
                        .font(Font::strong(d))
                        .color(t.accent),
                );
                let many = pt.count > 1;
                let width = (ui.available_width() - d.px(if many { 91. } else { 2. })).max(1.);
                ui.add_sized(
                    [width, d.px(24.)],
                    egui::Label::new(RichText::new(pt.hit.caption()).font(Font::meta(d)))
                        .halign(Align::Min)
                        .truncate(),
                )
                .on_hover_text(pt.description());
                if many {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let btn = ui
                            .add_enabled(
                                pt.layers.is_some(),
                                egui::Button::new(
                                    RichText::new(format!("{}/{} 换层", pt.index + 1, pt.count))
                                        .font(Font::meta(d)),
                                ),
                            )
                            .on_hover_text(pt.description())
                            .on_disabled_hover_text("视图已变化，请重新拾取表面");
                        if btn.clicked()
                            && let Some(hits) = &pt.layers
                        {
                            self.pending = None;
                            self.choices = Some(Choices {
                                request: Pending {
                                    id: 0,
                                    at: btn.rect.left_top(),
                                    other: true,
                                    append: false,
                                },
                                hits: hits.clone(),
                                cursor: pt.index,
                                replace: Some(i),
                            });
                        }
                    });
                }
            });
        }
        if total.is_some() || self.measure.previous.is_some() {
            ui.horizontal(|ui| {
                ui.set_height(d.px(32.));
                if total.is_some()
                    && ui
                        .button(RichText::new("重选 B").font(Font::meta(d)))
                        .clicked()
                {
                    self.measure.reselect_b();
                    self.pending = None;
                    self.choices = None;
                    self.measure.popover = None;
                }
                if let Some(prev) = self.measure.previous.clone()
                    && ui
                        .button(RichText::new("复制上一组").font(Font::meta(d)))
                        .on_hover_text(&*prev)
                        .clicked()
                {
                    self.measure.copy(ui, prev.to_string());
                }
                if copied {
                    ui.label(RichText::new("已复制").font(Font::meta(d)).color(t.success));
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RefU64;

    fn stack() -> Arc<[PickHit]> {
        [([0., 0., 0.], 11), ([3., 0., -4.], 22)]
            .into_iter()
            .map(|(point_mm, id)| PickHit {
                segment: None,
                refno: RefU64(id),
                point_mm,
                distance_mm: id as f32,
                name: format!("/RX-{id}"),
                noun: "PIPE".into(),
            })
            .collect::<Vec<_>>()
            .into()
    }

    #[test]
    fn blank_click_and_view_change_preserve_results_until_project_or_mode_changes() {
        let mut s = State::default();
        let mut vm = WorkbenchVm {
            project: "project-a".into(),
            measuring: true,
            ..Default::default()
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(640., 260.));
        let mut cmds = vec![];
        s.sync_view(&vm, rect, &mut cmds);
        s.measure.accept(stack(), 0, None);
        s.measure.accept(stack(), 1, None);
        let saved = s.measure.report().unwrap();
        let req = Pending {
            id: 1,
            at: Pos2::ZERO,
            other: false,
            append: false,
        };
        s.receive(req, &[], rect, &vm, &mut cmds);
        assert_eq!(s.measure.report().as_ref(), Some(&saved));
        vm.pick_revision += 1;
        s.sync_view(&vm, rect, &mut cmds);
        assert_eq!(s.measure.report().as_ref(), Some(&saved));
        assert!(s.measure.points.iter().all(|p| p.layers.is_none()));
        s.measure.accept(stack(), 0, None);
        assert_eq!(s.measure.previous.as_deref(), Some(saved.as_str()));
        vm.project = "project-b".into();
        s.sync_view(&vm, rect, &mut cmds);
        assert!(s.measure.points.is_empty() && s.measure.previous.is_none());
        assert!(cmds.is_empty());
    }

    #[test]
    fn hiding_either_endpoint_suspends_the_entire_measurement_without_losing_the_readout() {
        let mut s = State::default();
        let mut vm = WorkbenchVm {
            measuring: true,
            ..Default::default()
        };
        let mut cmds = vec![];
        s.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
        s.measure.accept(stack(), 0, None);
        s.measure.accept(stack(), 1, None);
        s.measure.expanded = true;
        s.measure.folded = true;
        s.measure.popover = Some(Rect::EVERYTHING);
        let saved = s.measure.report().unwrap();
        for (id, visible, hidden) in [
            (33, false, false),
            (22, false, true),
            (11, false, true),
            (22, true, true),
            (11, true, false),
        ] {
            vm.room_range.scene.models.insert(RefU64(id), visible);
            s.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
            assert_eq!(s.measure.obscured, hidden);
            assert_eq!(s.measure.prompt(true).contains("mm"), !hidden);
            assert_eq!(s.measure.report().as_ref(), Some(&saved));
            assert!(s.measure.expanded && s.measure.folded);
        }
        assert!(s.measure.popover.is_none());
        assert!(cmds.is_empty());
    }

    #[test]
    fn hidden_first_point_is_never_paired_with_a_new_pick() {
        let mut m = Measurement::default();
        let mut scene = crate::room_range::Scene::default();
        let segment = crate::TubeSegment {
            from: "1_1".into(),
            to: "1_2".into(),
            ordinal: 0,
        };
        let mut hits = stack();
        Arc::make_mut(&mut hits)[0].segment = Some(segment.clone());
        m.accept(hits, 0, None);
        scene.models.insert(RefU64(11), true);
        scene.tubes.entry(RefU64(11)).or_default().insert(
            crate::TubeSegment {
                ordinal: 1,
                ..segment.clone()
            },
            false,
        );
        m.sync_visibility(&scene);
        assert!(!m.obscured);
        scene
            .tubes
            .get_mut(&RefU64(11))
            .unwrap()
            .insert(segment, false);
        m.sync_visibility(&scene);
        assert!(m.obscured);
        m.accept(stack(), 1, None);
        assert_eq!(m.points.len(), 1);
        assert_eq!(m.points[0].hit.refno, RefU64(22));
        assert!(!m.obscured);
        assert_eq!(m.total(), None);
    }

    #[test]
    fn engineering_axes_are_signed_b_minus_a_and_preserve_length() {
        assert_eq!(offsets([12., 15., 26.], [15., 19., 26.]), [3., 0., 4.]);
        assert_eq!(offsets([15., 19., 26.], [12., 15., 29.]), [-3., -3., -4.]);
        assert_eq!(distance([12., 15., 26.], [15., 19., 26.]), 5.);
        assert_eq!(
            axis_text([0.; 3], [0.; 3]),
            "ΔX +0.00   ΔY +0.00   ΔZ +0.00 mm"
        );
        assert!(!axis_text([0.; 3], [0.; 3]).contains("-0.00"));
        assert_eq!(distance([0.; 3], [0.001, 0., 0.]) as f32, 0.001);
    }

    #[test]
    fn switching_a_layer_replaces_just_one_endpoint_and_never_creates_history() {
        let mut m = Measurement::default();
        m.accept(stack(), 0, None);
        m.accept(stack(), 0, None);
        assert_eq!(m.total(), Some(0.));
        m.accept(stack(), 1, Some(1));
        assert_eq!(m.total(), Some(5.));
        assert_eq!(m.points[0].hit.refno, RefU64(11));
        assert!(m.previous.is_none());
        let text = m.report().unwrap();
        for section in [
            "距离 5.00 mm",
            "PIPE /RX-11",
            "PIPE /RX-22",
            "第 2 层，共 2 层",
            "ΔX +3.00",
            "ΔY +4.00",
            "ΔZ +0.00",
        ] {
            assert!(text.contains(section), "{text}");
        }
        m.invalidate_layers();
        assert!(m.points.iter().all(|p| p.layers.is_none()));
        assert_eq!(m.report(), Some(text));
        m.reselect_b();
        assert_eq!(m.points.len(), 1);
        assert!(m.previous.is_none());
        assert!(m.total().is_none());
        m.accept(stack(), 1, None);
        assert_eq!(m.total(), Some(5.));
    }
    #[test]
    fn third_valid_point_preserves_exactly_one_previous_report() {
        let mut m = Measurement::default();
        m.accept(stack(), 0, None);
        m.accept(stack(), 1, None);
        let first = m.report().unwrap();
        m.accept(stack(), 2, None);
        assert!(m.previous.is_none());
        m.accept(stack(), 0, None);
        assert_eq!(m.previous.as_deref(), Some(first.as_str()));
        assert_eq!(m.points.len(), 1);
        m.accept(stack(), 0, None);
        let second = m.report().unwrap();
        assert_ne!(first, second);
        assert_eq!(m.previous.as_deref(), Some(first.as_str()));
        m.accept(stack(), 1, None);
        assert_eq!(m.previous.as_deref(), Some(second.as_str()));
    }
    #[test]
    fn coincident_labels_fit_between_room_strip_and_navigation_on_short_views() {
        for d in Density::ALL {
            let rect = |x, y, w, h| {
                Rect::from_min_size(egui::pos2(d.px(x), d.px(y)), vec2(d.px(w), d.px(h)))
            };
            let bounds = rect(0., 0., 287., 114.);
            let at = egui::pos2(d.px(154.), d.px(50.));
            let nav = super::super::nav_bounds(bounds, d, true).unwrap();
            let tools = rect(12., 52., 38., 50.);
            for top in [Rect::NOTHING, rect(8., 8., 268., 32.)] {
                let avoid = [top, nav, tools];
                let a = label_position(at, Some(at), None, bounds, d, &avoid, false).unwrap();
                let b = label_position(at, Some(at), Some(a), bounds, d, &avoid, true).unwrap();
                assert!(a.distance(b) >= d.px(22.));
                for p in [a, b] {
                    assert!(bounds.shrink(d.px(10.)).contains(p));
                    assert!(avoid.iter().all(|r| !r.expand(d.px(10.)).contains(p)));
                }
            }
            assert!(label_position(at, Some(at), None, bounds, d, &[bounds], false).is_none());
        }
    }

    #[test]
    fn coincident_labels_separate_even_near_viewport_corners() {
        for d in Density::ALL {
            let bounds = Rect::from_min_size(Pos2::ZERO, vec2(d.px(180.), d.px(105.)));
            for at in [
                bounds.center(),
                bounds.min,
                bounds.max,
                bounds.left_bottom(),
                bounds.right_top(),
            ] {
                let a = label_position(at, Some(at), None, bounds, d, &[], false).unwrap();
                let b = label_position(at, Some(at), Some(a), bounds, d, &[], true).unwrap();
                assert!(bounds.contains(a) && bounds.contains(b));
                assert!(a.distance(b) >= d.px(18.), "at={at:?}, labels={a:?},{b:?}");
            }
        }
    }
}
