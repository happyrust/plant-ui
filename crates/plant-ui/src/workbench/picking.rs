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
use std::{sync::Arc, time::Duration};

mod measure;
pub(super) mod navigation;
use measure::Measurement;

impl PickHit {
    fn caption(&self) -> String {
        let name = self.name.trim();
        let noun = self.noun.trim();
        let label = if name.is_empty() {
            self.refno.to_e3d_id()
        } else {
            name.to_owned()
        };
        if noun.is_empty() {
            label
        } else {
            format!("{noun} {label}")
        }
    }

    fn separate_id(&self) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty() {
            return None;
        }
        let id = self.refno.to_e3d_id();
        (name != id).then_some(id)
    }
}

const TOLERANCE: f32 = 4.;
const HOLD: f64 = 0.5;
const PICK_TIMEOUT: f64 = 2.0;

fn next_pick_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A secondary click owns one ray. Never borrow a previous primary or a hover
/// hit, even while the renderer is busy. A menu action and “选择其他” must see
/// the same depth stack.
#[derive(Clone)]
struct ContextPick {
    id: u64,
    at: Pos2,
    started: f64,
    selection: Arc<Selection>,
    account: u64,
    generation: u64,
    hits: Option<Arc<[PickHit]>>,
}

impl ContextPick {
    fn start(at: Pos2, uv: [f32; 2], now: f64, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) -> Self {
        let id = next_pick_id();
        cmds.push(Cmd::PickViewport(crate::vm::PickRequest { id, uv }));
        Self {
            id,
            at,
            started: now,
            selection: Arc::new(vm.selection.clone()),
            account: vm.account_epoch,
            generation: vm.refresh_generation,
            hits: None,
        }
    }

    fn current(&self, vm: &WorkbenchVm) -> bool {
        self.account == vm.account_epoch
            && self.generation == vm.refresh_generation
            && *self.selection == vm.selection
    }

    fn resolve(&mut self, vm: &WorkbenchVm, now: f64, cmds: &mut Vec<Cmd>) {
        if self.hits.is_some() || now - self.started >= PICK_TIMEOUT || !self.current(vm) {
            return;
        }
        let Some(result) = vm.pick_result.as_ref().filter(|r| r.id == self.id) else {
            return;
        };
        self.hits = Some(result.hits.as_slice().into());
        if !vm.measuring
            && let Some(hit) = result.hits.first()
            && !self.selection.contains(hit.refno)
        {
            self.selection = Arc::new(Selection::single(hit.refno));
            cmds.push(Cmd::SelectElement(hit.refno));
        }
    }
}

#[derive(Clone)]
struct Pending {
    id: u64,
    at: Pos2,
    other: bool,
    append: bool,
}

#[derive(Clone)]
struct Choices {
    request: Pending,
    hits: Arc<[PickHit]>,
    cursor: usize,
    // None means a new pick. A replacement never advances the A/B sequence.
    replace: Option<usize>,
}

enum ChoiceAction {
    Preview,
    Confirm(usize),
    Cancel,
}

// A fast press and release can both arrive in the pass that opens an Area.
// Only an already visible popup can be dismissed by an outside press.
fn pressed_outside(ui: &Ui, popup: &egui::Response, opener: Option<Rect>) -> bool {
    ui.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !popup.rect.contains(p) && !opener.is_some_and(|r| r.contains(p)))
    }) && ui.memory(|m| m.areas().visible_last_frame(&popup.layer_id))
}

impl Choices {
    fn show(&mut self, ui: &Ui, id: Id, vm: &WorkbenchVm, t: &Tokens, d: Density) -> ChoiceAction {
        let active = !ui.ctx().text_edit_focused()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none());
        let n = self.hits.len();
        let mut selected = None;
        let mut scroll = false;
        if active && n > 0 {
            ui.input_mut(|input| {
                if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    self.cursor = (self.cursor + 1) % n;
                    scroll = true;
                }
                if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    self.cursor = (self.cursor + n - 1) % n;
                    scroll = true;
                }
                if input.consume_key(Modifiers::NONE, Key::Enter) {
                    selected = Some(self.cursor);
                }
            });
        }
        let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let screen = ui.ctx().content_rect().shrink(5.);
        let row_h = d.px(44.);
        let list_h = (n.clamp(1, 6) as f32 * row_h).min((screen.height() - d.px(83.)).max(row_h));
        let size = vec2(d.px(317.).min(screen.width()), d.px(83.) + list_h);
        let origin = egui::pos2(
            (self.request.at.x + 8.)
                .min(screen.right() - size.x)
                .max(screen.left()),
            (self.request.at.y + 7.)
                .min(screen.bottom() - size.y)
                .max(screen.top()),
        );
        let title = match self.replace {
            Some(0) => "A 点换层",
            Some(_) => "B 点换层",
            None if vm.measuring => "选择测量表面",
            None => "选择其他",
        };
        let popup = egui::Area::new(id.with("select-other-popup"))
            .fixed_pos(origin)
            .order(egui::Order::Foreground)
            .movable(false)
            .default_size(size)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(t.bg_elevated)
                    .show(ui, |ui| {
                        ui.set_width((size.x - d.px(18.)).max(1.));
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{title}  ·  {n} 项")).font(Font::strong(d)),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new("由近到远")
                                            .font(Font::meta(d))
                                            .color(t.text_secondary),
                                    );
                                },
                            );
                        });
                        ui.separator();
                        if n == 0 {
                            ui.label("此处没有可见构件");
                            return;
                        }
                        egui::ScrollArea::vertical()
                            .id_salt(self.request.id)
                            .max_height(list_h)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.;
                                for (i, hit) in self.hits.iter().enumerate() {
                                    let (rect, row) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), row_h),
                                        egui::Sense::click(),
                                    );
                                    if row.hovered() && moved && !scroll {
                                        self.cursor = i;
                                    }
                                    if i == self.cursor && scroll {
                                        row.scroll_to_me(None);
                                    }
                                    if row.clicked() {
                                        selected = Some(i);
                                    }
                                    let h = hit.caption();
                                    let distance = format!("距相机 {:.1} mm", hit.distance_mm);
                                    let detail = match hit.separate_id() {
                                        Some(id) => format!("{id}  ·  {distance}"),
                                        None => distance,
                                    };
                                    row.on_hover_text(format!("{h}\n{detail}"));
                                    if !ui.is_rect_visible(rect) {
                                        continue;
                                    }
                                    let p =
                                        ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
                                    let current = i == self.cursor;
                                    if current {
                                        p.rect_filled(rect.shrink(1.), 4., t.accent_bg);
                                        p.rect_stroke(
                                            rect.shrink(1.),
                                            4.,
                                            egui::Stroke::new(1., t.accent),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                    let fg = if current { t.accent } else { t.text_primary };
                                    let left = rect.left() + d.px(9.);
                                    p.text(
                                        egui::pos2(left, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        format!("{:02}", i + 1),
                                        Font::meta_strong(d),
                                        fg,
                                    );
                                    let x = left + d.px(28.);
                                    let end = rect.right() - d.px(22.);
                                    let label_painter = p.with_clip_rect(p.clip_rect().intersect(
                                        Rect::from_min_max(
                                            rect.min,
                                            egui::pos2(end, rect.bottom()),
                                        ),
                                    ));
                                    label_painter.text(
                                        egui::pos2(x, rect.top() + d.px(13.)),
                                        egui::Align2::LEFT_CENTER,
                                        &h,
                                        Font::strong(d),
                                        fg,
                                    );
                                    label_painter.text(
                                        egui::pos2(x, rect.top() + d.px(31.)),
                                        egui::Align2::LEFT_CENTER,
                                        detail,
                                        Font::meta(d),
                                        t.text_secondary,
                                    );
                                    if !vm.measuring && vm.selection.contains(hit.refno) {
                                        p.text(
                                            rect.right_center() - vec2(d.px(6.), 0.),
                                            egui::Align2::RIGHT_CENTER,
                                            ph::CHECK,
                                            Font::body(d),
                                            t.accent,
                                        );
                                    }
                                }
                            });
                        ui.separator();
                        ui.label(
                            RichText::new("↑ ↓ 预览     Enter 确认     Esc 取消")
                                .font(Font::meta(d))
                                .color(t.text_secondary),
                        );
                    });
            });
        if let Some(i) = selected {
            ChoiceAction::Confirm(i)
        } else if pressed_outside(ui, &popup.response, None) {
            ChoiceAction::Cancel
        } else {
            ChoiceAction::Preview
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct State {
    context: Option<ContextPick>,
    pub(super) mode: navigation::Mode,
    hold: Option<(Pos2, f64)>,
    suppress_release: bool,
    pending: Option<Pending>,
    requested_at: f64,
    cycle: Option<(Pos2, Vec<RefU64>, usize)>,
    choices: Option<Choices>,
    revision: u64,
    measuring: bool,
    measurement_generation:u64,
    spatial_pick: Option<bool>,
    view_rect: Option<Rect>,
    preview: Option<RefU64>,
    anchor: Option<(Pos2, Rect, [f32; 3])>,
    selected_point: Option<(crate::RefU64, [f32; 3])>,
    measure: Measurement,
    project: String,
}

fn append(mods: Modifiers) -> bool {
    mods.shift || mods.ctrl || mods.command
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
    } else if available >= d.px(378.) {
        d.px(416.).min(available)
    } else {
        d.px(194.).min(available)
    };
    let height = d.px(40.);
    let center = egui::pos2(
        rect.center().x.max(rect.left() + d.px(60.) + width / 2.),
        rect.bottom() - d.px(11.) - height / 2.,
    );
    Some(Rect::from_center_size(center, vec2(width, height)))
}

pub(super) fn project_point(matrix: &[[f32; 4]; 4], point: [f32; 3]) -> Option<[f32; 2]> {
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

// 在裁切前投影全部角点，避免缩放后八个角都在屏外却遗漏画布内的部分。
fn projected_bounds(
    matrix: &[[f32; 4]; 4],
    bounds: [[f32; 3]; 2],
    rect: Rect,
    uv: Rect,
) -> Option<Rect> {
    let mut projected = Rect::NOTHING;
    for mask in 0_usize..8 {
        let corner = std::array::from_fn(|axis| bounds[(mask >> axis) & 1][axis]);
        let [u, v] = project_point(matrix, corner)?;
        let p = rect.min + ((egui::pos2(u, v) - uv.min) / uv.size()) * rect.size();
        if !p.is_finite() {
            return None;
        }
        projected.extend_with(p);
    }
    let clipped = projected.intersect(rect);
    clipped.is_positive().then_some(clipped)
}

#[test]
fn projected_bounds_handles_cropped_texture_offscreen_and_invalid_depth() {
    let m = glam::Mat4::IDENTITY.to_cols_array_2d();
    let rect = Rect::from_min_max(egui::pos2(10., 10.), egui::pos2(210., 110.));
    let uv = Rect::from_min_max(egui::pos2(0.25, 0.), egui::pos2(0.75, 1.));
    let bounds = [[-0.75, -0.5, 0.1], [0.75, 0.5, 0.9]];
    assert_eq!(
        projected_bounds(&m, bounds, rect, uv),
        Some(Rect::from_min_max(
            egui::pos2(10., 35.),
            egui::pos2(210., 85.)
        ))
    );
    assert!(projected_bounds(&m, [[0.6, 0., 0.1], bounds[1]], rect, uv).is_none());
    assert!(projected_bounds(&m, [[0., 0., -0.1], bounds[1]], rect, uv).is_none());
}

impl State {
    // Preserve completed points when the camera moves. Their old depth stacks,
    // unanswered rays and hover previews are only valid in the original view.
    pub(super) fn sync_view(&mut self, vm: &WorkbenchVm, rect: Rect, cmds: &mut Vec<Cmd>) {
        let new_session = self.project != vm.project
            || self.measuring != vm.measuring
            || self.measurement_generation != vm.measurement.generation
            || self.spatial_pick != vm.room_range.picking;
        if new_session || self.selected_point.as_ref().map(|p| p.0) != vm.selection.primary() {
            self.selected_point = None;
        }
        if new_session || self.revision != vm.pick_revision || self.view_rect != Some(rect) {
            if self.preview.take().is_some() {
                cmds.push(Cmd::PreviewViewport(None));
            }
            self.pending = None;
            self.hold = None;
            self.choices = None;
            self.context = None;
            self.cycle = None;
            if new_session {
                self.mode = navigation::Mode::Select;
                self.project.clone_from(&vm.project);
                self.spatial_pick = vm.room_range.picking;
                self.measuring = vm.measuring;
                self.measurement_generation = vm.measurement.generation;
                self.measure = Measurement::default();
                self.anchor = None;
            } else {
                self.measure.invalidate_layers();
            }
            self.revision = vm.pick_revision;
            self.view_rect = Some(rect);
        }
        self.measure.sync_visibility(&vm.room_range.scene);
    }

    pub(super) fn context_menu(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        click: Option<(Pos2, [f32; 2])>,
        vm: &WorkbenchVm,
        t: &Tokens,
        d: Density,
        cmds: &mut Vec<Cmd>,
    ) {
        let popup = egui::Popup::context_menu(response);
        let id = popup.get_id();
        let now = ui.input(|i| i.time);
        if let Some((at, uv)) = click {
            self.pending = None;
            self.hold = None;
            self.context = Some(ContextPick::start(at, uv, now, vm, cmds));
        } else if !popup.is_open()
            || response.clicked()
            || (response.contains_pointer() && ui.input(|i| i.pointer.any_pressed()))
            || ui.input(|i| i.key_pressed(Key::Escape))
            || ui.memory(|m| m.top_modal_layer().is_some())
            || !self.context.as_ref().is_some_and(|c| c.current(vm))
        {
            self.context = None;
            if popup.is_open() {
                egui::Popup::close_id(ui.ctx(), id);
            }
            return;
        }
        let Some(context) = self.context.as_mut() else {
            return;
        };
        let mut choose = None;
        // 首帧只有拾取提示。提前确定宽度，防止 egui 把后续整张操作
        // 菜单挤进提示的宽度。矮屏依然能滚动到最后的复制项。
        let screen = ui.ctx().content_rect().shrink(d.px(12.));
        let width = d.px(238.).min(screen.width()).max(1.);
        let height = screen.height().max(1.);
        let mut items = |ui: &mut Ui| {
            context.resolve(vm, now, cmds);
            let Some(hits) = &context.hits else {
                let wait = PICK_TIMEOUT - (now - context.started);
                if wait > 0. {
                    ui.weak("正在拾取构件…");
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f64(wait));
                } else {
                    ui.weak("拾取超时，请重新右键选择");
                }
                return;
            };
            let Some(hit) = hits.first() else {
                ui.weak("此处没有可见构件");
                if ui
                    .button(format!("{}  适应全部", ph::CORNERS_OUT))
                    .clicked()
                {
                    cmds.push(Cmd::Model(ModelAction::FitAll));
                    ui.close();
                }
                return;
            };
            if ui.button(format!("{}  选择其他…", ph::STACK)).clicked() {
                choose = Some(Choices {
                    request: Pending {
                        id: context.id,
                        at: context.at,
                        other: true,
                        append: append(ui.input(|i| i.modifiers)),
                    },
                    hits: hits.clone(),
                    cursor: 0,
                    replace: None,
                });
                ui.close();
            }
            if vm.measuring {
                return;
            }
            ui.separator();
            let target = hit.refno;
            let primary = vm.selection.primary() == Some(target);
            let row = match &vm.tree {
                crate::vm::TreeVm::Ready(rows) if !primary => {
                    rows.iter().find(|r| r.refno == target)
                }
                _ => None,
            };
            let (noun, next_visible, branch) = if primary {
                (
                    vm.selection_noun.as_deref(),
                    vm.selection_next_visible,
                    vm.selection_branch,
                )
            } else if let Some(row) = row {
                (
                    Some(row.noun.as_str()),
                    row.next_visible,
                    row.dimension_branch,
                )
            } else {
                (None, false, None)
            };
            super::tree::element_menu(
                ui,
                vm,
                t,
                d,
                target,
                noun.or(Some(&hit.noun)),
                &vm.room_refnos,
                next_visible,
                &context.selection.to_vec(),
                &vm.rooms,
                super::tree::ElementDimensions {
                    branch,
                    layer: &vm.dimensions,
                },
                true,
                vm.regen_busy,
                cmds,
                false,
            );
        };
        popup.width(width).show(|ui| {
            ui.set_width(width);
            ui.set_max_height(height);
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .min_scrolled_height(1.)
                .max_height(height)
                .show(ui, &mut items);
        });
        if choose.is_some() {
            self.choices = choose;
            cmds.push(Cmd::HoverViewport(None));
        }
        if !egui::Popup::is_id_open(ui.ctx(), id) {
            self.context = None;
        }
    }

    pub(super) fn choosing(&self) -> bool {
        self.choices.is_some() || self.pending.as_ref().is_some_and(|p| p.other)
    }

    pub(super) fn selection_anchor(
        &self,
        vm: &WorkbenchVm,
        rect: Rect,
        uv: Rect,
    ) -> super::selection_toolbar::Anchor {
        let (Some(matrix), Some(primary)) =
            (vm.measurement_projection.as_ref(), vm.selection.primary())
        else {
            return Default::default();
        };
        let bounds = vm
            .selection_bounds_mm
            .filter(|(id, _)| *id == primary || vm.selection.contains(*id))
            .map(|(_, b)| b);
        let point = self
            .selected_point
            .filter(|(id, _)| *id == primary)
            .map(|(_, p)| p)
            .or_else(|| {
                bounds.map(|[lo, hi]| std::array::from_fn(|axis| lo[axis] * 0.5 + hi[axis] * 0.5))
            })
            .and_then(|p| project_point(matrix, p))
            .and_then(|p| super::view3d::texture_uv_to_view(rect, uv, p));
        let bounds = bounds.and_then(|b| projected_bounds(matrix, b, rect, uv));
        super::selection_toolbar::Anchor {
            point: point.or_else(|| bounds.map(|b| b.center())),
            bounds,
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
        let id = next_pick_id();
        self.requested_at = now;
        self.pending = Some(Pending {
            id,
            at,
            other,
            append: append(mods),
        });
        cmds.push(Cmd::PickViewport(crate::vm::PickRequest { id, uv }));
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
    fn select(
        &mut self,
        hit: &PickHit,
        request: &Pending,
        rect: Rect,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) {
        if vm.selection.is_empty() {
            self.anchor = Some((request.at, rect, hit.point_mm));
        }
        self.selected_point = Some((hit.refno, hit.point_mm));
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
        if vm.room_range.picking.is_some() {
            if let Some(hit) = hits.first() {
                cmds.push(Cmd::Spatial(crate::room_range::Action::Picked(
                    hit.refno,
                    hit.point_mm,
                )));
            }
            return;
        }
        if req.other {
            self.choices = Some(Choices {
                request: req,
                hits: hits.into(),
                cursor: 0,
                replace: None,
            });
            cmds.push(Cmd::HoverViewport(None));
        } else if hits.is_empty() {
            self.reset_cycle();
            if vm.measuring {
                self.measure.missed = true;
            } else if !req.append && !vm.selection.is_empty() {
                cmds.push(Cmd::SetSelection(Selection::default()));
            }
        } else if vm.measuring {
            self.measure.accept(hits.into(), 0, None);
            if vm.measurement.quick {self.measure.save(cmds,false)}
        } else {
            let i = self.cycle_index(req.at, hits);
            self.select(&hits[i], &req, rect, vm, cmds);
        }
    }

    fn poll_pick(
        &mut self,
        now: f64,
        rect: Rect,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) -> Option<Duration> {
        let wait = self.expire_pending(now)?;
        let pending = self.pending.as_ref()?;
        if vm.measurement.interactive() && let Some(ray)=vm.measurement.click.as_ref().filter(|ray|ray.id==pending.id && ray.revision==vm.pick_revision){
            let request=self.pending.take()?;
            super::measure_ui::pick(vm,ray.clone(),0,request.other,rect,cmds);
            return None;
        }
        if let Some(result) = vm.pick_result.as_ref().filter(|r| r.id == pending.id) {
            let request = self.pending.take()?;
            self.receive(request, &result.hits, rect, vm, cmds);
            return None;
        }
        Some(wait)
    }

    pub(super) fn reset_input(&mut self, cmds: &mut Vec<Cmd>) {
        self.hold = None;
        self.pending = None;
        self.choices = None;
        self.context = None;
        self.reset_cycle();
        if self.preview.take().is_some() {
            cmds.push(Cmd::PreviewViewport(None));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn navigation(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        t: &Tokens,
        d: Density,
        vm: &WorkbenchVm,
        viewport: Id,
        avoid: &[Rect],
        cmds: &mut Vec<Cmd>,
    ) -> Rect {
        let classic = super::current_layout(ui.ctx()).1;
        if super::take_selection_mode(ui.ctx())
            || classic
            || vm.measuring
            || vm.room_range.picking.is_some()
        {
            self.mode = navigation::Mode::Select;
        }
        let bounds = if classic {
            nav_bounds(rect, d, vm.measuring)
        } else {
            navigation::bounds(rect, d, vm.measuring, vm.isolated, avoid)
        };
        let Some(bar) = bounds else {
            self.mode = navigation::Mode::Select;
            return Rect::NOTHING;
        };
        if !classic && !vm.measuring {
            let old = self.mode;
            navigation::show(ui, t, d, vm, bar, viewport, &mut self.mode, cmds);
            if old != self.mode {
                self.reset_input(cmds);
            }
            return bar;
        }
        let wide = bar.width() >= d.px(378.);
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
            let compact = bar.width() < d.px(230.);
            let advanced=vm.measurement.interactive();
            let line = if advanced {vm.measurement.prompt()} else {self.measure.prompt(compact)};
            child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(d.px(5.));
                let exit = if bar.width() < d.px(135.) {
                    ph::X
                } else if bar.width() < d.px(230.) {
                    "结束"
                } else {
                    if advanced {"退出测量"}else{"结束测距"}
                };
                if ui.button(exit).on_hover_text("结束测距  Esc").clicked() {
                    cmds.push(Cmd::Model(ModelAction::ToggleMeasure));
                }
                if !advanced{self.detail_button(ui, d, compact)}
                if vm.measurement.active() && bar.width()>=d.px(112.) {
                    let panel=if vm.measurement.quick {crate::measurement::Panel::Tools}
                        else if vm.measurement.tool.is_some_and(crate::measurement::Tool::panel){crate::measurement::Panel::Special}
                        else{crate::measurement::Panel::Result};
                    if ui.button(if compact{ph::LIST}else{"测量面板"}).on_hover_text("工具、读数与历史记录").clicked(){
                        let action = if vm.measurement.support_active() {
                            crate::measurement::Action::OpenSupport
                        } else {
                            crate::measurement::Action::Panel((vm.measurement.panel!=Some(panel)).then_some(panel))
                        };
                        cmds.push(Cmd::Measure(action));
                    }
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
            let focus = vm.selection.scope_label("定位");
            let isolate = vm.selection.scope_label("隔离");
            let buttons = [
                (
                    ph::CORNERS_OUT,
                    "适应",
                    Some(Cmd::Model(ModelAction::FitAll)),
                ),
                (
                    ph::CROSSHAIR_SIMPLE,
                    focus.as_str(),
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
                        isolate.as_str()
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
            child.spacing_mut().button_padding.x = d.px(if wide { 4. } else { 2. });
            for (index, (icon, label, cmd)) in buttons.into_iter().enumerate() {
                if icon == ph::CUBE_FOCUS && wide {
                    child.separator();
                }
                let count = vm.selection.len();
                let text = if wide && label.chars().count() <= 7 {
                    format!("{icon} {label}")
                } else if count > 1 && index == 1 {
                    format!("{icon} 主")
                } else if count > 1 && index == 3 && !vm.isolated {
                    let n = if count > 99 {
                        "99+".to_owned()
                    } else {
                        count.to_string()
                    };
                    format!("{icon} {n}")
                } else {
                    icon.to_owned()
                };
                let width = if wide {
                    // Keep the group sizes proportional when the side panes resize.
                    [65., 84., 68., 90.][index] * bar.width() / 416.
                } else {
                    d.px(26.)
                };
                let r = child
                    .add_enabled(
                        cmd.is_some(),
                        egui::Button::new(RichText::new(text).font(Font::meta(d)))
                            .min_size(vec2(width, d.px(30.)))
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
        if let Some(wait) = self.poll_pick(now, rect, vm, cmds) {
            ui.ctx().request_repaint_after(wait);
        }
        let esc = !vm.shortcuts_blocked
            && !crate::settings::shortcuts::composing(ui.ctx())
            && !ui.ctx().text_edit_focused()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none())
            && ui.input(|i| i.key_pressed(Key::Escape));
        if esc && self.mode != navigation::Mode::Select && self.choices.is_none() {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            self.mode = navigation::Mode::Select;
            self.reset_input(cmds);
            self.suppress_release = down;
            return true;
        }
        if esc
            && (self.choices.is_some()
                || self.pending.is_some()
                || self.hold.is_some()
                || vm.measuring || vm.measurement.panel.is_some())
        {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if self.choices.is_none() && self.measure.popover.is_some() {
                self.measure.popover = None;
            } else if self.choices.is_none()
                && !self.pending.as_ref().is_some_and(|r| r.other)
                && (vm.measuring||vm.measurement.panel.is_some())
            {
                cmds.push(if vm.measurement.interactive()||!vm.measuring{Cmd::Measure(crate::measurement::Action::Cancel)}else{Cmd::Model(ModelAction::ToggleMeasure)});
            }
            self.pending = None;
            self.hold = None;
            self.choices = None;
            self.preview = None;
            self.suppress_release = down;
            cmds.push(Cmd::PreviewViewport(None));
            return true;
        }
        if vm.measurement.interactive() && !vm.shortcuts_blocked && !ui.ctx().text_edit_focused()
            && !crate::settings::shortcuts::composing(ui.ctx()) && ui.memory(|m|m.top_modal_layer().is_none()) {
            use crate::measurement::{Action as A,Change};
            if vm.measurement.dimensions.edit.is_some() {
                use crate::measurement::dimensions::{Command,Edit};
                if ui.input_mut(|i|i.consume_key(Modifiers::NONE,Key::Backspace)){
                    cmds.push(Cmd::Measure(A::Dimension(Command::Back)));
                }else if ui.input_mut(|i|i.consume_key(Modifiers::NONE,Key::Enter)){
                    let cmd=if matches!(vm.measurement.dimensions.edit,Some(Edit::Place{..})){Command::Place}else{Command::Finish};
                    cmds.push(Cmd::Measure(A::Dimension(cmd)));
                }
            }else if vm.measurement.pick_list||vm.measurement.tool==Some(crate::measurement::Tool::Wall) {
                if ui.input_mut(|i|i.consume_key(Modifiers::NONE,Key::Enter)){cmds.push(Cmd::Measure(A::Confirm))}
            }
            if vm.measurement.dimensions.edit.is_none() && !vm.measurement.engineering.picking && vm.measurement.tool==Some(crate::measurement::Tool::Distance)&&ui.input_mut(|i|i.consume_key(Modifiers::NONE,Key::Space)){cmds.push(Cmd::Measure(A::Repeat))}
            if vm.measurement.dimensions.edit.is_none() && !vm.measurement.engineering.picking && let Some(id)=vm.measurement.selected&&ui.input_mut(|i|i.consume_key(Modifiers::NONE,Key::Delete)||i.consume_key(Modifiers::NONE,Key::Backspace)){cmds.push(Cmd::Measure(A::Record(id,Change::Delete)))}
            if vm.measurement.box_pick{
                if let Some(origin)=ui.input(|i|i.pointer.press_origin()).filter(|p|free(*p))&&let Some(to)=pos{
                    let bounds=Rect::from_two_pos(origin,to).intersect(rect);
                    ui.painter().rect_stroke(bounds,0.,egui::Stroke::new(d.px(1.5),t.accent),egui::StrokeKind::Inside);
                    if released && bounds.width()>d.px(3.) && bounds.height()>d.px(3.){
                        cmds.push(Cmd::Measure(A::BoxPick([uv(bounds.min),uv(bounds.max)])))
                    }
                }
                return true;
            }
        }
        if let Some(mut choices) = self.choices.take() {
            let result = choices.show(ui, response.id, vm, t, d);
            let highlight = match result {
                ChoiceAction::Confirm(i) => {
                    if vm.measuring {
                        self.measure.accept(choices.hits, i, choices.replace);
                        if vm.measurement.quick {self.measure.save(cmds,choices.replace.is_some())}
                    } else {
                        choices.request.append |= append(mods);
                        self.select(&choices.hits[i], &choices.request, rect, vm, cmds);
                        self.cycle = Some((
                            choices.request.at,
                            choices.hits.iter().map(|h| h.refno).collect(),
                            i,
                        ));
                    }
                    self.suppress_release = down;
                    None
                }
                ChoiceAction::Cancel => {
                    self.suppress_release = down;
                    None
                }
                ChoiceAction::Preview => {
                    let current = choices.hits.get(choices.cursor).map(|h| h.refno);
                    self.choices = Some(choices);
                    current
                }
            };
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
        if self.measure.popover.is_some() {
            return true;
        }
        if self.mode != navigation::Mode::Select {
            self.hold = None;
            return false;
        }
        if pressed
            && !egui::Popup::is_any_open(ui.ctx())
            && response.contains_pointer()
            && let Some(p) = pos.filter(|p| free(*p))
        {
            self.hold = Some((p, now));
        }
        if let Some((p, start)) = self.hold {
            if !down || !free(p) || pos.is_none_or(|at| at.distance(p) > TOLERANCE || !free(at)) {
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
    fn quick_click_opens_popup_and_only_a_later_outside_press_dismisses_it() {
        let ctx = egui::Context::default();
        let toggle = Rect::from_center_size(egui::pos2(240., 300.), vec2(26., 24.));
        let press = |pos| {
            let events = [true, false].map(|pressed| egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            ctx.begin_pass(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(536., 328.))),
                events: events.into(),
                ..Default::default()
            });
            let popup = egui::Area::new(Id::unique("measurement-test"))
                .fixed_pos(egui::pos2(50., 40.))
                .order(egui::Order::Foreground)
                .movable(false)
                .show(&ctx, |ui| ui.set_min_size(vec2(210., 170.)));
            let dismissed = egui::Area::new(Id::unique("test-viewport"))
                .show(&ctx, |ui| {
                    (
                        pressed_outside(ui, &popup.response, None),
                        pressed_outside(ui, &popup.response, Some(toggle)),
                    )
                })
                .inner;
            ctx.end_pass().textures_delta.clear();
            dismissed
        };
        assert_eq!(press(toggle.center()), (false, false));
        assert_eq!(press(toggle.center()), (true, false));
        assert_eq!(press(egui::pos2(120., 130.)), (false, false));
        assert_eq!(press(egui::pos2(400., 80.)), (true, true));
    }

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
            segment: None,
            refno: RefU64(id),
            point_mm: [0.; 3],
            distance_mm: 0.,
            noun: String::new(),
            name: String::new(),
        }
    }
    #[test]
    fn right_click_uses_front_hit_for_focus_and_preserves_the_group_and_range_anchor() {
        let order = [RefU64(5), RefU64(7), RefU64(9)];
        let mut selection = Selection::from_ordered(&order[1..]);
        selection.set_primary(order[2]);
        let mut vm = WorkbenchVm {
            selection: selection.clone(),
            ..Default::default()
        };
        let mut cmds = Vec::new();
        let mut menu = ContextPick::start(Pos2::ZERO, [0.4, 0.3], 1., &vm, &mut cmds);
        assert!(matches!(&cmds[..], [Cmd::PickViewport(r)] if r.id == menu.id));
        cmds.clear();
        vm.pick_result = Some(crate::vm::PickResult {
            id: menu.id,
            hits: vec![hit(7), hit(9)],
        });
        menu.resolve(&vm, 1.1, &mut cmds);
        assert!(cmds.is_empty());
        assert_eq!(menu.hits.as_deref().unwrap()[0].refno, order[1]);
        assert_eq!(*menu.selection, selection);
        let mut extended = (*menu.selection).clone();
        extended.range(&order, order[0]);
        assert_eq!(extended.to_vec(), order[..2]);
        let mut other = ContextPick::start(Pos2::ZERO, [0.2, 0.5], 2., &vm, &mut cmds);
        cmds.clear();
        other.resolve(&vm, 2.1, &mut cmds);
        assert!(other.hits.is_none() && cmds.is_empty());
        vm.pick_result = Some(crate::vm::PickResult {
            id: other.id,
            hits: vec![hit(5), hit(7)],
        });
        other.resolve(&vm, 2.2, &mut cmds);
        other.resolve(&vm, 2.3, &mut cmds);
        assert_eq!(cmds, vec![Cmd::SelectElement(order[0])]);
        assert_eq!(*other.selection, Selection::single(order[0]));
        vm.selection = Selection::single(order[0]);
        assert!(other.current(&vm));
        assert!(!menu.current(&vm));
    }

    #[test]
    fn context_pick_ignores_stale_rays_misses_and_measurement_selection() {
        for case in [
            "empty",
            "late",
            "measurement",
            "account",
            "refresh",
            "primary",
            "project",
            "camera",
            "size",
        ] {
            let mut vm = WorkbenchVm {
                selection: Selection::from_ordered(&[RefU64(2), RefU64(3)]),
                measuring: case == "measurement",
                ..Default::default()
            };
            let mut state = State::default();
            let mut cmds = Vec::new();
            state.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
            let menu = ContextPick::start(Pos2::ZERO, [0.4, 0.3], 1., &vm, &mut cmds);
            vm.pick_result = Some(crate::vm::PickResult {
                id: menu.id,
                hits: if case == "empty" {
                    vec![]
                } else {
                    vec![hit(5)]
                },
            });
            state.context = Some(menu);
            cmds.clear();
            let mut rect = Rect::EVERYTHING;
            match case {
                "account" => vm.account_epoch += 1,
                "refresh" => vm.refresh_generation += 1,
                "primary" => vm.selection.set_primary(RefU64(2)),
                "project" => vm.project.push('B'),
                "camera" => vm.pick_revision += 1,
                "size" => rect = Rect::NOTHING,
                _ => {}
            }
            state.sync_view(&vm, rect, &mut cmds);
            if let Some(c) = &mut state.context {
                c.resolve(
                    &vm,
                    if case == "late" {
                        1. + PICK_TIMEOUT
                    } else {
                        1.3
                    },
                    &mut cmds,
                );
                assert_eq!(
                    c.hits.is_some(),
                    matches!(case, "empty" | "measurement"),
                    "{case}"
                );
            } else {
                assert!(matches!(case, "project" | "camera" | "size"));
            }
            assert!(cmds.is_empty(), "{case}: {cmds:?}");
        }
    }

    #[test]
    fn unnamed_hits_keep_model_type_and_only_one_reference() {
        let mut h = hit(9);
        let id = h.refno.to_e3d_id();
        assert_eq!(h.caption(), id);
        h.noun = "ELBO".into();
        assert_eq!(h.caption(), format!("ELBO {id}"));
        assert_eq!(h.separate_id(), None);
        h.name = id.clone();
        assert_eq!(h.separate_id(), None);
        h.name = "/RX-1".into();
        assert_eq!(h.caption(), "ELBO /RX-1");
        assert_eq!(h.separate_id(), Some(id));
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
        assert!(
            matches!(&out[..], [Cmd::PickViewport(request)] if request.uv == [0.5; 2] && request.id != 0)
        );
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
            id: 1,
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
    fn spatial_pick_uses_front_hit_and_does_not_change_selection() {
        let mut vm = WorkbenchVm::default();
        let mut state = State::default();
        let mut out = Vec::new();
        let req = Pending {
            id: 1,
            at: Pos2::ZERO,
            other: false,
            append: false,
        };
        for object in [false, true] {
            vm.room_range.picking = Some(object);
            let mut front = hit(2);
            front.point_mm = [1., -3., 4.];
            state.receive(req.clone(), &[], Rect::EVERYTHING, &vm, &mut out);
            state.receive(
                req.clone(),
                &[front, hit(3)],
                Rect::EVERYTHING,
                &vm,
                &mut out,
            );
            assert_eq!(
                out,
                vec![Cmd::Spatial(crate::room_range::Action::Picked(
                    RefU64(2),
                    [1., -3., 4.],
                ))]
            );
            out.clear();
        }
    }
    #[test]
    fn measuring_is_in_millimetres_and_does_not_select() {
        let mut state = State::default();
        let mut out = Vec::new();
        let vm = WorkbenchVm {
            measuring: true,
            ..Default::default()
        };
        let req = Pending {
            id: 1,
            at: Pos2::ZERO,
            other: false,
            append: false,
        };
        state.receive(req.clone(), &[hit(2)], Rect::EVERYTHING, &vm, &mut out);
        state.receive(req.clone(), &[], Rect::EVERYTHING, &vm, &mut out);
        assert!(state.measure.missed);
        assert_eq!(state.measure.points.len(), 1);
        let mut end = hit(3);
        end.point_mm = [0., 3., 4.];
        state.receive(req.clone(), &[end], Rect::EVERYTHING, &vm, &mut out);
        assert!(!state.measure.missed);
        state.receive(req, &[], Rect::EVERYTHING, &vm, &mut out);
        assert_eq!(state.measure.total(), Some(5.));
        assert!(out.is_empty());
    }
    #[test]
    fn repeat_click_at_a_crossing_only_cycles_in_normal_selection() {
        let mut state = State::default();
        let mut cmds = vec![];
        let mut vm = WorkbenchVm::default();
        let req = Pending {
            id: 10,
            at: Pos2::ZERO,
            other: false,
            append: false,
        };
        let mut hits = [hit(11), hit(22)];
        hits[1].point_mm = [0., 0., 2400.];
        for h in &hits {
            state.receive(req.clone(), &hits, Rect::EVERYTHING, &vm, &mut cmds);
            assert_eq!(
                cmds.pop(),
                Some(Cmd::ChooseViewport {
                    refno: h.refno,
                    append: false
                })
            );
        }
        vm.measuring = true;
        state.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
        for _ in 0..2 {
            state.receive(req.clone(), &hits, Rect::EVERYTHING, &vm, &mut cmds);
        }
        assert_eq!(state.measure.total(), Some(0.));
        assert!(cmds.is_empty() && state.cycle.is_none());
        state.receive(req.clone(), &[], Rect::EVERYTHING, &vm, &mut cmds);
        assert_eq!(state.measure.total(), Some(0.));
        vm.pick_revision += 1;
        state.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
        assert_eq!(state.measure.total(), Some(0.));
        vm.project = "next".into();
        state.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
        assert!(state.measure.points.is_empty());
    }

    #[test]
    fn expired_replaced_and_wrong_view_replies_are_ignored() {
        let mut state = State::default();
        let mut cmds = vec![];
        let mut vm = WorkbenchVm {
            measuring: true,
            ..Default::default()
        };
        state.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
        let send = |s: &mut State, time: f64| {
            s.request(
                Pos2::ZERO,
                [0.5; 2],
                false,
                Modifiers::NONE,
                time,
                &mut vec![],
            );
            s.pending.as_ref().unwrap().id
        };
        let first = send(&mut state, 1.);
        let next = send(&mut state, 1.2);
        assert_ne!(first, next);
        vm.pick_result = Some(crate::vm::PickResult {
            id: first,
            hits: vec![hit(22)],
        });
        state.poll_pick(1.4, Rect::EVERYTHING, &vm, &mut cmds);
        assert_eq!(state.pending.as_ref().unwrap().id, next);
        vm.pick_result.as_mut().unwrap().id = next;
        state.poll_pick(3.4, Rect::EVERYTHING, &vm, &mut cmds);
        assert!(state.measure.points.is_empty());
        vm.pick_result.as_mut().unwrap().id = send(&mut state, 4.);
        vm.pick_revision = 1;
        state.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
        state.poll_pick(4.1, Rect::EVERYTHING, &vm, &mut cmds);
        assert!(state.measure.points.is_empty());
        vm.pick_result.as_mut().unwrap().id = send(&mut state, 5.);
        state.poll_pick(5.1, Rect::EVERYTHING, &vm, &mut cmds);
        assert_eq!(state.measure.points.len(), 1);
        vm.measuring = false;
        state.sync_view(&vm, Rect::EVERYTHING, &mut cmds);
        assert!(state.measure.points.is_empty());
        assert!(cmds.is_empty());
    }

    #[test]
    fn inspector_compensates_for_the_new_optical_centre() {
        let before = Rect::from_min_size(Pos2::ZERO, vec2(1100., 500.));
        let after = Rect::from_min_size(Pos2::ZERO, vec2(800., 500.));
        assert!((anchor_shift(egui::pos2(600., 200.), before, after) + 0.3).abs() < 1e-6);
    }
}

#[test]
fn missing_primary_keeps_the_visible_member_clear_without_changing_the_selection() {
    let mut vm = WorkbenchVm::default();
    vm.measurement_projection = Some(glam::Mat4::IDENTITY.to_cols_array_2d());
    vm.selection = crate::vm::Selection::from_ordered(&[crate::RefU64(1), crate::RefU64(2)]);
    let bounds = [[-0.25, -0.25, 0.1], [0.25, 0.25, 0.9]];
    vm.selection_bounds_mm = Some((crate::RefU64(1), bounds));
    let state = State::default();
    let rect = Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(800., 600.));
    let anchor = state.selection_anchor(
        &vm,
        rect,
        Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
    );
    assert!(anchor.bounds.unwrap().contains(rect.center()));
    assert_eq!(vm.selection.primary(), Some(crate::RefU64(2)));
    vm.selection_bounds_mm = Some((crate::RefU64(3), bounds));
    assert!(state.selection_anchor(&vm, rect, rect).point.is_none());
}
