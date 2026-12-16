//! Keep preview, committed selection, measurement and camera gestures separate.
//! State belongs to the viewport widget. No model actions are sent on preview.
use crate::{
    Cmd, IsolateMatching, ModelAction, RefU64,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::{PickHit, Selection, WorkbenchVm},
};
use egui::{Id, Key, Modifiers, PointerButton, Pos2, Rect, RichText, Ui, vec2};
use egui_phosphor::regular as ph;
use std::time::Duration;

const TOLERANCE: f32 = 4.;
const HOLD: f64 = 0.5;
const PICK_TIMEOUT: f64 = 2.0;

#[derive(Clone)]
struct Pending {
    at: Pos2,
    other: bool,
    append: bool,
}

#[derive(Clone, Default)]
pub(super) struct State {
    pub context_point: Option<Pos2>,
    hold: Option<(Pos2, f64)>,
    suppress_release: bool,
    pending: Option<Pending>,
    requested_at: f64,
    cycle: Option<(Pos2, Vec<RefU64>, usize)>,
    choices: Option<(Pending, Vec<PickHit>)>,
    preview: Option<RefU64>,
    anchor: Option<(Pos2, Rect, [f32; 3])>,
    points: Vec<[f32; 3]>,
    missed_surface: bool,
    project: String,
}

fn append(mods: Modifiers) -> bool {
    mods.shift || mods.ctrl || mods.command
}
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| (x - y) * (x - y))
        .sum::<f32>()
        .sqrt()
}
fn anchor_shift(at: Pos2, old: Rect, new: Rect) -> f32 {
    // The camera's perspective projection is parameterised by vertical FOV.
    let safe = at.x.min(new.right() - 16.).max(new.left() + 16.);
    (new.center().x - old.center().x + at.x - safe) / new.height().max(1.)
}

// Leave the left camera toolbar and the title HUD clear even in a split pane.
fn nav_bounds(rect: Rect, d: Density, measuring: bool) -> Option<Rect> {
    if measuring
        && rect.width() < d.px(245.)
        && rect.width() >= d.px(108.)
        && rect.height() >= d.px(94.)
    {
        let width = if rect.width() >= d.px(230.) {
            rect.width() - d.px(76.)
        } else {
            rect.width() - d.px(16.)
        };
        return Some(Rect::from_min_size(
            egui::pos2(
                rect.right() - width - d.px(if rect.width() >= d.px(230.) { 16. } else { 8. }),
                rect.bottom() - d.px(42.),
            ),
            vec2(width, d.px(34.)),
        ));
    }
    if rect.width() < d.px(245.) || rect.height() < d.px(112.) {
        return None;
    }
    let available = rect.width() - d.px(76.);
    let width = if measuring {
        d.px(292.).min(available)
    } else if available >= d.px(330.) {
        d.px(330.)
    } else {
        d.px(166.)
    };
    let height = d.px(36.);
    let center = egui::pos2(
        rect.center().x.max(rect.left() + d.px(60.) + width / 2.),
        rect.bottom() - d.px(11.) - height / 2.,
    );
    Some(Rect::from_center_size(center, vec2(width, height)))
}

fn project_point(matrix: &[[f32; 4]; 4], point: [f32; 3]) -> Option<[f32; 2]> {
    let axis = |row: usize| {
        matrix[3][row]
            + point
                .iter()
                .enumerate()
                .map(|(col, x)| matrix[col][row] * x)
                .sum::<f32>()
    };
    let w = axis(3);
    let z = axis(2);
    if !w.is_finite() || !(z > 0. && z < w) {
        return None;
    }
    let uv = [0.5 + 0.5 * axis(0) / w, 0.5 - 0.5 * axis(1) / w];
    uv.iter().all(|x| x.is_finite()).then_some(uv)
}

impl State {
    pub fn paint_measure(
        &self,
        ui: &Ui,
        rect: Rect,
        uv: Rect,
        vm: &WorkbenchVm,
        t: &Tokens,
        d: Density,
    ) {
        if !vm.measuring || self.project != vm.project || self.points.is_empty() {
            return;
        }
        let Some(matrix) = vm.measurement_projection.as_ref() else {
            return;
        };
        let point = |index: usize| {
            let p = project_point(matrix, *self.points.get(index)?)?;
            super::view3d::texture_uv_to_view(rect, uv, p)
        };
        let endpoints = [point(0), point(1)];
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if let [Some(start), Some(end)] = endpoints {
            painter.line_segment([start, end], egui::Stroke::new(d.px(4.), t.bg_elevated));
            painter.line_segment([start, end], egui::Stroke::new(d.px(2.), t.accent));
        }
        for (i, endpoint) in endpoints.into_iter().enumerate() {
            let Some(at) = endpoint else {
                continue;
            };
            painter.circle_filled(at, d.px(5.), t.bg_elevated);
            painter.circle_stroke(at, d.px(4.), egui::Stroke::new(d.px(2.), t.accent));
            let label = at + vec2(d.px(10.), -d.px(13.));
            painter.circle_filled(label, d.px(8.), t.bg_elevated);
            painter.text(
                label,
                egui::Align2::CENTER_CENTER,
                if i == 0 { "A" } else { "B" },
                Font::meta_strong(d),
                t.accent,
            );
        }
    }

    pub fn load(ui: &Ui, id: Id) -> Self {
        ui.data(|d| d.get_temp(id.with("select-other")))
            .unwrap_or_default()
    }
    pub fn store(self, ui: &Ui, id: Id) {
        ui.data_mut(|d| d.insert_temp(id.with("select-other"), self));
    }
    pub fn reset_cycle(&mut self) {
        self.cycle = None;
        self.anchor = None;
    }
    pub fn request(
        &mut self,
        at: Pos2,
        uv: [f32; 2],
        other: bool,
        mods: Modifiers,
        now: f64,
        cmds: &mut Vec<Cmd>,
    ) {
        self.requested_at = now;
        self.pending = Some(Pending {
            at,
            other,
            append: append(mods),
        });
        cmds.push(Cmd::PickViewport(uv));
    }
    // During startup or a viewport resize the camera may not have a ray.
    // A missing reply is not an empty hit and must not deselect the model.
    fn expire_pending(&mut self, now: f64) -> Option<Duration> {
        self.pending.as_ref()?;
        let remaining = PICK_TIMEOUT - (now - self.requested_at);
        if remaining <= 0. {
            self.pending = None;
            None
        } else {
            Some(Duration::from_secs_f64(remaining))
        }
    }
    fn cycle_index(&mut self, at: Pos2, hits: &[PickHit]) -> usize {
        let ids: Vec<_> = hits.iter().map(|h| h.refno).collect();
        let next = match &self.cycle {
            Some((p, previous, i))
                if p.distance(at) <= TOLERANCE && previous == &ids && !ids.is_empty() =>
            {
                (i + 1) % ids.len()
            }
            _ => 0,
        };
        self.cycle = Some((at, ids, next));
        next
    }
    fn confirm(
        &mut self,
        hit: &PickHit,
        request: &Pending,
        rect: Rect,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        if vm.measuring {
            if self.points.len() >= 2 {
                self.points.clear();
            }
            self.missed_surface = false;
            self.points.push(hit.point_mm);
            return;
        }
        if vm.selection.is_empty() {
            self.anchor = Some((request.at, rect, hit.point_mm));
        }
        cmds.push(Cmd::ChooseViewport {
            refno: hit.refno,
            append: request.append,
        });
    }
    fn receive(
        &mut self,
        req: Pending,
        hits: &[PickHit],
        rect: Rect,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        if req.other {
            self.choices = Some((req, hits.to_vec()));
            cmds.push(Cmd::HoverViewport(None));
        } else if hits.is_empty() {
            self.reset_cycle();
            if !req.append && !vm.measuring && !vm.selection.is_empty() {
                cmds.push(Cmd::SetSelection(Selection::default()));
            }
            if vm.measuring {
                // A miss on a thin pipe should not discard the first point or the result.
                self.missed_surface = true;
            }
        } else {
            let i = self.cycle_index(req.at, hits);
            self.confirm(&hits[i], &req, rect, vm, cmds);
        }
    }
    pub fn navigation(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        t: &Tokens,
        d: Density,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) -> Rect {
        if self.project != vm.project {
            *self = Self {
                project: vm.project.clone(),
                ..Default::default()
            };
        }
        if !vm.measuring {
            self.missed_surface = false;
            self.points.clear();
        }
        let Some(bar) = nav_bounds(rect, d, vm.measuring) else {
            return Rect::NOTHING;
        };
        let wide = bar.width() >= d.px(302.);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("viewport-navigation")
                .max_rect(bar)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.set_clip_rect(rect.intersect(bar));
        child.painter().rect_filled(bar, 6., t.bg_elevated);
        child.painter().rect_stroke(
            bar,
            6.,
            egui::Stroke::new(1., t.border_strong),
            egui::StrokeKind::Inside,
        );
        child.spacing_mut().item_spacing.x = d.px(if wide { 5. } else { 2. });
        child.spacing_mut().button_padding.x = d.px(if wide { 6. } else { 4. });
        child.add_space(d.px(7.));
        if vm.measuring {
            let compact = bar.width() < d.px(210.);
            let line = match self.points.as_slice() {
                [a, b] if compact => format!("{:.2} mm", distance(*a, *b)),
                [_] if self.missed_surface => "重选第二点".to_owned(),
                [] if self.missed_surface => "重选第一点".to_owned(),
                [_] if compact => "选第二点".to_owned(),
                [] if compact => "选第一点".to_owned(),
                [a, b] => format!("距离  {:.2} mm", distance(*a, *b)),
                [_] => "请选择第二个表面点".to_owned(),
                _ => "请选择第一个表面点".to_owned(),
            };
            child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(d.px(5.));
                let exit = if bar.width() < d.px(135.) {
                    ph::X
                } else if bar.width() < d.px(230.) {
                    "结束"
                } else {
                    "结束测距"
                };
                if ui.button(exit).on_hover_text("结束测距  Esc").clicked() {
                    cmds.push(Cmd::Model(ModelAction::ToggleMeasure));
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(&line)
                            .font(Font::meta_strong(d))
                            .color(t.accent),
                    )
                    .truncate(),
                )
                .on_hover_text(line);
            });
        } else {
            let buttons = [
                (
                    ph::CORNERS_OUT,
                    "适应",
                    Some(Cmd::Model(ModelAction::FitAll)),
                ),
                (
                    ph::CROSSHAIR_SIMPLE,
                    "定位",
                    vm.selection.primary().map(Cmd::FocusTreeScope),
                ),
                (
                    ph::RULER,
                    "测距",
                    Some(Cmd::Model(ModelAction::ToggleMeasure)),
                ),
                (
                    ph::CUBE_FOCUS,
                    if vm.isolated {
                        "退出隔离"
                    } else {
                        "隔离"
                    },
                    if vm.isolated {
                        Some(Cmd::Model(ModelAction::ExitIsolate))
                    } else if vm.selection.is_empty() {
                        None
                    } else {
                        Some(Cmd::Model(ModelAction::Isolate {
                            refnos: vm.selection.to_vec(),
                            matching: IsolateMatching::RefnoOrOwner,
                        }))
                    },
                ),
            ];
            for (icon, label, cmd) in buttons {
                let text = if wide {
                    format!("{icon} {label}")
                } else {
                    icon.to_owned()
                };
                let r = child
                    .add_enabled(
                        cmd.is_some(),
                        egui::Button::new(RichText::new(text).font(Font::meta(d)))
                            .selected(label == "退出隔离")
                            .frame(false),
                    )
                    .on_hover_text(label)
                    .on_disabled_hover_text("请先选择对象");
                if r.clicked()
                    && let Some(cmd) = cmd
                {
                    cmds.push(cmd);
                }
            }
            if let Some(view) = &vm.view3d {
                child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(d.px(5.));
                    super::view3d::layer_menu(ui, d, view, wide, cmds);
                    if wide {
                        ui.separator();
                    }
                });
            }
        }
        bar
    }

    #[allow(clippy::too_many_arguments)]
    pub fn interact(
        &mut self,
        ui: &mut Ui,
        response: &egui::Response,
        rect: Rect,
        vm: &WorkbenchVm,
        t: &Tokens,
        d: Density,
        free: &impl Fn(Pos2) -> bool,
        uv: &impl Fn(Pos2) -> [f32; 2],
        cmds: &mut Vec<Cmd>,
    ) -> bool {
        if let Some((at, old, world_mm)) = self.anchor.take()
            && rect.width() + 1. < old.width()
            && (rect.height() - old.height()).abs() < 2.
        {
            cmds.push(Cmd::AnchorViewport {
                world_mm,
                shift: anchor_shift(at, old, rect),
            });
        }
        let (pos, pressed, down, released, now, mods) = ui.input(|i| {
            let p = &i.pointer;
            (
                p.interact_pos(),
                p.button_pressed(PointerButton::Primary),
                p.button_down(PointerButton::Primary),
                p.button_released(PointerButton::Primary),
                i.time,
                i.modifiers,
            )
        });
        if let Some(hits) = vm.pick_result.as_deref()
            && let Some(request) = self.pending.take()
        {
            self.receive(request, hits, rect, vm, cmds);
        } else if let Some(wait) = self.expire_pending(now) {
            ui.ctx().request_repaint_after(wait);
        }
        let esc = !ui.ctx().text_edit_focused()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none())
            && ui.input(|i| i.key_pressed(Key::Escape));
        if esc
            && (self.choices.is_some()
                || self.pending.is_some()
                || self.hold.is_some()
                || vm.measuring)
        {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if self.choices.is_none() && vm.measuring {
                cmds.push(Cmd::Model(ModelAction::ToggleMeasure));
            }
            self.pending = None;
            self.hold = None;
            self.choices = None;
            self.preview = None;
            self.suppress_release = down;
            cmds.push(Cmd::PreviewViewport(None));
            return true;
        }
        if let Some((mut request, hits)) = self.choices.take() {
            let mut selected = None;
            let mut highlight = None;
            let size = vec2(
                d.px(304.),
                d.px(56. + 28. * (hits.len().clamp(1, 8) as f32)),
            );
            let screen = ui.ctx().content_rect().shrink(5.);
            let origin = egui::pos2(
                (request.at.x + 8.)
                    .min(screen.right() - size.x)
                    .max(screen.left()),
                (request.at.y + 7.)
                    .min(screen.bottom() - size.y)
                    .max(screen.top()),
            );
            let popup = egui::Area::new(response.id.with("select-other-popup"))
                .fixed_pos(origin)
                .order(egui::Order::Foreground)
                .movable(false)
                .default_size(size)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(t.bg_elevated)
                        .show(ui, |ui| {
                            ui.set_width(d.px(288.));
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("选择其他   ·   {} 项", hits.len()))
                                        .font(Font::strong(d)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new("由近到远")
                                                .font(Font::micro(d))
                                                .color(t.text_muted),
                                        );
                                    },
                                );
                            });
                            ui.separator();
                            if hits.is_empty() {
                                ui.label("此处没有可见构件");
                            }
                            egui::ScrollArea::vertical()
                                .max_height(d.px(224.))
                                .show(ui, |ui| {
                                    for (i, hit) in hits.iter().enumerate() {
                                        let label = if hit.name.is_empty() {
                                            hit.refno.to_string()
                                        } else {
                                            hit.name.clone()
                                        };
                                        let r = ui
                                            .add_sized(
                                                [ui.available_width(), d.px(25.)],
                                                egui::Button::new(format!("{}   {}", i + 1, label))
                                                    .selected(vm.selection.contains(hit.refno))
                                                    .truncate(),
                                            )
                                            .on_hover_text(format!(
                                                "{}  ·  距相机 {:.1} mm",
                                                hit.refno.to_e3d_id(),
                                                hit.distance_mm
                                            ));
                                        if r.hovered() {
                                            highlight = Some(hit.refno);
                                        }
                                        if r.clicked() {
                                            selected = Some(i);
                                        }
                                    }
                                });
                        });
                });
            if let Some(i) = selected {
                request.append |= append(mods);
                self.confirm(&hits[i], &request, rect, vm, cmds);
                self.cycle = Some((request.at, hits.iter().map(|h| h.refno).collect(), i));
                highlight = None;
            } else if !(ui.input(|i| i.pointer.any_pressed())
                && pos.is_some_and(|p| !popup.response.rect.contains(p)))
            {
                self.choices = Some((request, hits));
            } else {
                self.suppress_release = down;
                highlight = None;
            }
            if highlight != self.preview || self.choices.is_none() {
                self.preview = highlight;
                cmds.push(Cmd::PreviewViewport(highlight));
            }
            if released {
                self.suppress_release = false;
            }
            return true;
        }
        if self.suppress_release {
            if !down {
                self.suppress_release = false;
            }
            return true;
        }
        if pressed
            && !egui::Popup::is_any_open(ui.ctx())
            && response.contains_pointer()
            && let Some(p) = pos.filter(|p| free(*p))
        {
            self.hold = Some((p, now));
        }
        if let Some((p, start)) = self.hold {
            if !down || pos.is_none_or(|at| at.distance(p) > TOLERANCE) {
                self.hold = None;
            } else if now - start >= HOLD {
                self.hold = None;
                self.request(p, uv(p), true, mods, now, cmds);
                self.suppress_release = true;
                return true;
            } else {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(HOLD - (now - start)));
            }
        }
        if response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos().filter(|p| free(*p))
        {
            ui.memory_mut(|m| m.request_focus(response.id));
            self.request(p, uv(p), false, mods, now, cmds);
        }
        self.pending.as_ref().is_some_and(|p| p.other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_fits_split_panes_and_clears_camera_tools() {
        for d in Density::ALL {
            for width in [240., 245., 320., 400., 430., 650., 1118.] {
                let view =
                    Rect::from_min_size(egui::pos2(200., 105.), vec2(d.px(width), d.px(118.)));
                for measure in [true, false] {
                    let Some(bar) = nav_bounds(view, d, measure) else {
                        assert!(width < 245.);
                        continue;
                    };
                    assert!(view.contains_rect(bar));
                    assert!(bar.left() >= view.left() + d.px(59.));
                    assert!(bar.top() > view.top() + d.px(52.));
                }
            }
        }
    }
    #[test]
    fn tiny_measurement_still_has_a_step_and_an_exit_below_the_room_strip() {
        for d in Density::ALL {
            for width in [125., 180., 229., 231., 244.] {
                let view = Rect::from_min_size(egui::pos2(60., 30.), vec2(d.px(width), d.px(104.)));
                let bar = nav_bounds(view, d, true).unwrap();
                assert!(view.contains_rect(bar));
                assert!(bar.top() > view.top() + d.px(40.));
                assert!(nav_bounds(view, d, false).is_none());
            }
        }
    }

    #[test]
    fn projected_measurement_stays_on_the_surface_after_camera_pan() {
        let mut matrix = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        assert_eq!(project_point(&matrix, [0., 0., 0.5]), Some([0.5, 0.5]));
        matrix[3][0] = 0.5;
        assert_eq!(project_point(&matrix, [0., 0.5, 0.5]), Some([0.75, 0.25]));
        assert_eq!(project_point(&matrix, [0., 0., -1.]), None);
        assert_eq!(project_point(&matrix, [f32::NAN, 0., 0.5]), None);
    }
    fn hit(id: u64) -> PickHit {
        PickHit {
            refno: RefU64(id),
            point_mm: [0.; 3],
            distance_mm: 0.,
            name: String::new(),
        }
    }
    #[test]
    fn repeat_clicks_cycle_only_within_four_points_and_same_stack() {
        let mut state = State::default();
        let hits = [hit(9), hit(2)];
        assert_eq!(state.cycle_index(Pos2::ZERO, &hits), 0);
        assert_eq!(state.cycle_index(egui::pos2(4., 0.), &hits), 1);
        assert_eq!(state.cycle_index(egui::pos2(4., 0.), &hits), 0);
        assert_eq!(state.cycle_index(egui::pos2(9., 0.), &hits), 0);
        assert_eq!(state.cycle_index(egui::pos2(9., 0.), &[hit(1), hit(2)]), 0);
    }
    #[test]
    fn missing_ray_expires_without_changing_selection() {
        let mut state = State::default();
        let mut out = Vec::new();
        state.request(Pos2::ZERO, [0.5; 2], true, Modifiers::NONE, 10., &mut out);
        assert_eq!(state.expire_pending(11.), Some(Duration::from_secs(1)));
        assert_eq!(state.expire_pending(12.), None);
        assert!(state.pending.is_none() && state.choices.is_none());
        assert_eq!(out, vec![Cmd::PickViewport([0.5; 2])]);
    }
    #[test]
    fn preview_and_blank_click_never_exit_isolation() {
        let mut state = State::default();
        let mut out = Vec::new();
        let vm = WorkbenchVm {
            isolated: true,
            selection: Selection::single(RefU64(1)),
            ..Default::default()
        };
        let mut req = Pending {
            at: Pos2::ZERO,
            other: true,
            append: false,
        };
        state.receive(
            req.clone(),
            &[hit(1), hit(2)],
            Rect::EVERYTHING,
            &vm,
            &mut out,
        );
        assert_eq!(out, vec![Cmd::HoverViewport(None)]);
        req.other = false;
        state.receive(req, &[], Rect::EVERYTHING, &vm, &mut out);
        assert_eq!(out.last(), Some(&Cmd::SetSelection(Selection::default())));
    }
    #[test]
    fn measuring_is_in_millimetres_and_does_not_select() {
        assert_eq!(distance([0., 3., 4.], [0., 0., 0.]), 5.);
        let mut state = State::default();
        let mut out = Vec::new();
        let vm = WorkbenchVm {
            measuring: true,
            ..Default::default()
        };
        let req = Pending {
            at: Pos2::ZERO,
            other: false,
            append: false,
        };
        state.receive(req.clone(), &[hit(2)], Rect::EVERYTHING, &vm, &mut out);
        state.receive(req.clone(), &[], Rect::EVERYTHING, &vm, &mut out);
        assert!(state.missed_surface);
        assert_eq!(state.points, [[0.; 3]]);
        let mut end = hit(3);
        end.point_mm = [0., 3., 4.];
        state.receive(req.clone(), &[end], Rect::EVERYTHING, &vm, &mut out);
        assert!(!state.missed_surface);
        state.receive(req, &[], Rect::EVERYTHING, &vm, &mut out);
        assert_eq!(distance(state.points[0], state.points[1]), 5.);
        assert!(out.is_empty());
    }
    #[test]
    fn inspector_compensates_for_the_new_optical_centre() {
        let before = Rect::from_min_size(Pos2::ZERO, vec2(1100., 500.));
        let after = Rect::from_min_size(Pos2::ZERO, vec2(800., 500.));
        assert!((anchor_shift(egui::pos2(600., 200.), before, after) + 0.3).abs() < 1e-6);
    }
}
