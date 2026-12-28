//! 工作台的停靠区、浮窗和窄屏抽屉共享同一份面板内容。
use super::{DockSide, Pane, WorkbenchState, panes};
use crate::style::{theme_tokens::Font, tokens::Density};
use egui::{Align2, Context, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use egui_phosphor::regular as ph;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum LayoutPreset {
    Floating,
    Hybrid,
    #[default]
    Docked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutAction {
    Apply(LayoutPreset),
    Reset,
    ToggleClassic,
    Select,
}

pub(super) fn layout_action(ctx: &Context, action: LayoutAction) {
    ctx.data_mut(|m| m.insert_temp(Id::unique("wb-layout-action"), Some(action)));
    ctx.request_repaint();
}

pub(super) fn current_layout(ctx: &Context) -> (LayoutPreset, bool) {
    ctx.data(|m| m.get_temp(Id::unique("wb-layout-mode")))
        .unwrap_or_default()
}

pub(super) fn floating_pane(ctx: &Context, pane: Pane) -> bool {
    ctx.data(|m| {
        m.get_temp::<Vec<Pane>>(Id::unique("wb-floating"))
            .is_some_and(|v| v.contains(&pane))
    })
}

pub(super) fn panel_obstacles(ctx: &Context) -> Vec<Rect> {
    ctx.data(|m| m.get_temp(Id::unique("wb-obstacles")))
        .unwrap_or_default()
}

pub(super) fn panel_dragging(ctx: &Context) -> bool {
    ctx.data(|m| m.get_temp(Id::unique("wb-dragging")))
        .unwrap_or(false)
}

pub(super) fn take_selection_mode(ctx: &Context) -> bool {
    ctx.data_mut(|m| m.remove_temp(Id::unique("wb-select")))
        .unwrap_or(false)
}

/// Normalized [left, top, right, bottom] in viewport space, independent of DPI.
pub fn view_region(ctx: &Context) -> [f32; 4] {
    ctx.data(|m| m.get_temp(Id::unique("wb-view-region")))
        .unwrap_or([0., 0., 1., 1.])
}

pub(super) fn publish_view_region(ctx: &Context, view: Rect, obstacles: &[Rect]) {
    let region = if current_layout(ctx).1 || !view.is_positive() {
        [0., 0., 1., 1.]
    } else {
        let safe = free_region(view, obstacles);
        let a = (safe.min - view.min) / view.size();
        let b = (safe.max - view.min) / view.size();
        [a.x, a.y, b.x, b.y]
    };
    ctx.data_mut(|m| m.insert_temp(Id::unique("wb-view-region"), region));
}

// 对遮挡的左右边缘做扫描，每个候选横向区间取垂直方向可用间隙。
// 视口内的控件很少，不按像素遍历。没有可用空隙时保留原始取景。
fn free_region(view: Rect, obstacles: &[Rect]) -> Rect {
    let bounds = view.shrink(12.);
    if !bounds.is_positive() {
        return view;
    }
    let mut edges = vec![bounds.left(), bounds.right()];
    let mut blocked = Vec::new();
    for r in obstacles
        .iter()
        .filter(|r| r.is_positive() && r.intersects(view))
    {
        let b = r.expand(12.).intersect(bounds);
        if b.is_positive() {
            edges.extend([b.left(), b.right()]);
            blocked.push(b);
        }
    }
    blocked.sort_unstable_by(|a, b| a.top().total_cmp(&b.top()));
    edges.sort_unstable_by(f32::total_cmp);
    edges.dedup();
    let mut result = view;
    let mut best = 0.;
    for (i, &x) in edges.iter().enumerate() {
        for &right in &edges[i + 1..] {
            let mut y = bounds.top();
            let mut gap = |top: f32, bottom: f32| {
                let rect = Rect::from_min_max(pos2(x, top), pos2(right, bottom));
                let score = (rect.width() / view.width()).min(rect.height() / view.height())
                    + 0.1 * rect.area() / view.area();
                if rect.is_positive() && score > best {
                    result = rect;
                    best = score;
                }
            };
            for b in blocked.iter().filter(|b| b.left() < right && b.right() > x) {
                gap(y, b.top());
                y = y.max(b.bottom());
            }
            gap(y, bounds.bottom());
        }
    }
    result
}

const BROWSER: usize = 0;
const PROPS: usize = 1;
const TOOLS: usize = 2;
const TREES: [Pane; 4] = [
    Pane::ModelTree,
    Pane::RoomTree,
    Pane::PbsTree,
    Pane::Spooling,
];
const ANALYSIS: [Pane; 4] = [Pane::SpatialQuery, Pane::Room, Pane::VirtualHoles, Pane::SupportCalculation];
fn slot(pane: Pane) -> Option<usize> {
    if TREES.contains(&pane) {
        Some(BROWSER)
    } else if pane == Pane::Properties {
        Some(PROPS)
    } else if ANALYSIS.contains(&pane) {
        Some(TOOLS)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
enum Place {
    Float,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Panel {
    pane: Pane,
    place: Place,
    open: bool,
    folded: bool,
    // Logical points relative to the canvas. Negative x is anchored at the right.
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Panels {
    preset: LayoutPreset,
    items: [Panel; 3],
    // Last selected group in a shared dock.
    active: [usize; 2],
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            preset: LayoutPreset::default(),
            items: [
                Panel {
                    pane: Pane::ModelTree,
                    place: Place::Left,
                    open: true,
                    folded: false,
                    x: 12,
                    y: 12,
                    width: 272,
                    height: 480,
                },
                Panel {
                    pane: Pane::Properties,
                    place: Place::Right,
                    open: true,
                    folded: false,
                    x: -12,
                    y: 114,
                    width: 280,
                    height: 380,
                },
                Panel {
                    pane: Pane::SpatialQuery,
                    place: Place::Right,
                    open: false,
                    folded: false,
                    x: -12,
                    y: 12,
                    width: 356,
                    height: 548,
                },
            ],
            active: [BROWSER, PROPS],
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    index: usize,
    origin: Pos2,
    rect: Rect,
    resize: bool,
    edge: Place,
}

#[derive(Default)]
pub(super) struct Session {
    drag: Option<Drag>,
    drawer: Option<usize>,
    temporary: Option<Pane>,
    last: Option<usize>,
    width: Option<u8>,
    manual_props: bool,
    yielding: bool,
    focused: Option<Pane>,
}

impl Panels {
    pub(super) fn checked(mut self) -> Option<Self> {
        for (i, p) in self.items.iter_mut().enumerate() {
            if slot(p.pane) != Some(i) {
                return None;
            }
            p.width = p.width.clamp(if i == TOOLS { 320 } else { 224 }, 2000);
            p.height = p.height.clamp(136, 2000);
            p.x = p.x.clamp(-32000, 32000);
            p.y = p.y.clamp(0, 32000);
        }
        if self.active.iter().any(|n| *n >= self.items.len()) {
            return None;
        }
        Some(self)
    }

    fn apply(&mut self, preset: LayoutPreset, reset: bool) {
        self.preset = preset;
        if reset {
            let defaults = Self::default();
            self.items[..2].copy_from_slice(&defaults.items[..2]);
        }
        self.items[BROWSER].place = if preset == LayoutPreset::Docked {
            Place::Left
        } else {
            Place::Float
        };
        self.items[PROPS].place = if preset == LayoutPreset::Floating {
            Place::Float
        } else {
            Place::Right
        };
        for p in &mut self.items[..2] {
            p.open = true;
            p.folded = false;
        }
        self.active = [BROWSER, if self.items[TOOLS].open { TOOLS } else { PROPS }];
    }
}

impl WorkbenchState {
    pub(super) fn prepare_panels(
        &mut self,
        ctx: &Context,
        width: f32,
        vm: &crate::vm::WorkbenchVm,
    ) {
        let action = ctx
            .data_mut(|m| m.remove_temp::<Option<LayoutAction>>(Id::unique("wb-layout-action")))
            .flatten();
        match action {
            Some(LayoutAction::ToggleClassic) => {
                self.switch_mode(ctx);
                self.restore_layout(vm, ctx.content_rect().size());
            }
            Some(LayoutAction::Apply(preset)) => {
                if self.classic {
                    self.switch_mode(ctx);
                    self.restore_layout(vm, ctx.content_rect().size());
                }
                self.use_preset(preset, false);
            }
            Some(LayoutAction::Reset) if self.classic => self.reset_layout(),
            Some(LayoutAction::Reset) => self.use_preset(LayoutPreset::default(), true),
            Some(LayoutAction::Select) => {
                ctx.data_mut(|m| m.insert_temp(Id::unique("wb-select"), true));
            }
            None => {}
        }
        let preset = self
            .panels
            .as_ref()
            .map_or(LayoutPreset::Docked, |p| p.preset);
        ctx.data_mut(|m| {
            m.insert_temp(Id::unique("wb-layout-mode"), (preset, self.classic));
            m.insert_temp(Id::unique("wb-floating"), Vec::<Pane>::new());
            m.insert_temp(Id::unique("wb-obstacles"), Vec::<Rect>::new());
            m.insert_temp(Id::unique("wb-dragging"), false);
            m.insert_temp(Id::unique("wb-view-region"), [0.0_f32, 0., 1., 1.]);
        });
        let Some(p) = &self.panels else {
            return;
        };
        let s = &mut self.panel_session;
        let mode = if self.ribbon.short() || width < 700. {
            0
        } else if width < 1050. {
            1
        } else {
            2
        };
        if s.width != Some(mode) {
            s.drawer = (mode == 1 && p.items[BROWSER].open).then_some(BROWSER);
            s.width = Some(mode);
            s.temporary = None;
            s.drag = None;
        }
        let yielding = vm.measuring
            || (p.items[TOOLS].open
                && !p.items[TOOLS].folded
                && p.items[TOOLS].place == Place::Right);
        if yielding != s.yielding {
            s.manual_props = false;
            s.yielding = yielding;
        }
        if s.drag.is_some()
            && (!ctx.input(|i| i.focused && i.pointer.interact_pos().is_some())
                || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                || ctx.memory(|m| m.top_modal_layer().is_some()))
        {
            s.drag = None;
            ctx.request_repaint();
        }
    }

    pub(super) fn use_preset(&mut self, preset: LayoutPreset, reset: bool) {
        self.classic = false;
        if self.panels.is_none() {
            let mut p = Panels::default();
            for pane in TREES.into_iter().chain(ANALYSIS) {
                if super::tab_active(&self.dock, pane) {
                    let i = slot(pane).unwrap();
                    p.items[i].pane = pane;
                    p.items[i].open = true;
                }
            }
            for pane in TREES.into_iter().chain(ANALYSIS).chain([Pane::Properties]) {
                if let Some(path) = self.dock.find_tab(&pane) {
                    self.dock.remove_tab(path);
                }
            }
            self.panels = Some(p);
            self.vis.left = false;
            self.vis.right = false;
            self.manual_splits[..2].fill(None);
            self.auto_properties = false;
            self.transient = None;
        }
        self.panels.as_mut().unwrap().apply(preset, reset);
        self.panel_session = Session::default();
        self.ribbon.set_focused(false);
    }

    pub(super) fn focus_panel(&mut self, pane: Pane) -> bool {
        let (Some(i), Some(p)) = (slot(pane), self.panels.as_mut()) else {
            return false;
        };
        self.ribbon.set_focused(false);
        let panel = &mut p.items[i];
        if self.panel_session.width.is_some_and(|w| w < 2) {
            self.panel_session.drawer = Some(i);
            self.panel_session.focused = Some(pane);
            self.panel_session.temporary = Some(pane);
            self.short_panel = None;
            self.transient = None;
            return true;
        }
        panel.pane = pane;
        panel.open = true;
        panel.folded = false;
        if panel.place != Place::Float {
            p.active[(panel.place == Place::Right) as usize] = i;
        }
        let s = &mut self.panel_session;
        if i == PROPS {
            s.manual_props = true;
        }
        s.last = Some(i);
        s.drawer = Some(i);
        s.focused = Some(pane);
        if self.ribbon.short() {
            self.short_panel = None;
            self.transient = None;
        }
        true
    }

    pub(super) fn toggle_panel(&mut self, side: DockSide) -> bool {
        if side == DockSide::Bottom || self.panels.is_none() {
            return false;
        }
        let i = if side == DockSide::Left {
            BROWSER
        } else {
            PROPS
        };
        let panels = self.panels.as_mut().unwrap();
        let s = &mut self.panel_session;
        if self.ribbon.focused()
            || !s.shown(&panels.items[i], i)
            || s.folded(&panels.items[i], i)
            || !panels.foreground(s, i)
        {
            let target = panels.items[i].pane;
            return self.focus_panel(target);
        }
        if s.width.is_some_and(|v| v < 2) {
            s.drawer = None;
        } else {
            panels.items[i].open = false;
        }
        if i == PROPS {
            s.manual_props = true;
        }
        s.focused = None;
        true
    }

    pub(super) fn panel_active(&self, pane: Pane) -> Option<bool> {
        let p = self.panels.as_ref()?;
        let i = slot(pane)?;
        let s = &self.panel_session;
        Some(
            !self.ribbon.focused()
                && s.temporary
                    .filter(|p| slot(*p) == Some(i))
                    .unwrap_or(p.items[i].pane)
                    == pane
                && s.shown(&p.items[i], i)
                && !s.folded(&p.items[i], i)
                && p.foreground(s, i),
        )
    }

    pub(super) fn focused_panel(&self) -> Option<Pane> {
        self.panel_session
            .focused
            .filter(|p| self.panel_active(*p) == Some(true))
    }

    pub(super) fn chrome_visibility(&self) -> super::DockVisibility {
        let mut vis = self.visible();
        if self.panels.is_some() {
            vis.left = TREES.iter().any(|pane| self.is_pane_active(*pane));
            vis.right = self.is_pane_active(Pane::Properties);
        }
        vis
    }
}

impl Session {
    fn shown(&self, p: &Panel, i: usize) -> bool {
        if self.width.is_some_and(|w| w < 2) {
            self.drawer == Some(i)
        } else {
            p.open
        }
    }
    fn folded(&self, p: &Panel, i: usize) -> bool {
        self.width == Some(2)
            && (p.folded
                || (i == PROPS && p.place == Place::Float && self.yielding && !self.manual_props))
    }
    fn place(&self, p: &Panel) -> Place {
        if self.width.is_some_and(|w| w < 2) {
            Place::Float
        } else {
            p.place
        }
    }
}

impl Panels {
    fn dock_members(&self, s: &Session, place: Place) -> Vec<usize> {
        (0..3)
            .filter(|&i| s.shown(&self.items[i], i) && s.place(&self.items[i]) == place)
            .collect()
    }
    fn foreground(&self, s: &Session, i: usize) -> bool {
        let side = s.place(&self.items[i]);
        if side == Place::Float {
            return true;
        }
        let members = self.dock_members(s, side);
        let active = self.active[(side == Place::Right) as usize];
        if members.contains(&active) {
            active == i
        } else {
            members.first() == Some(&i)
        }
    }

    fn rects(&self, s: &Session, area: Rect, d: Density) -> (Rect, [Rect; 3]) {
        let mut canvas = area;
        let mut rects = [Rect::NOTHING; 3];
        let scale = d.scale();
        for side in [Place::Left, Place::Right] {
            let members = self.dock_members(s, side);
            let Some(&i) = members.iter().find(|&&i| self.foreground(s, i)) else {
                continue;
            };
            let panel = self.items[i];
            let w = (panel.width as f32 * scale)
                .max(if members.contains(&TOOLS) {
                    d.px(320.)
                } else {
                    d.px(224.)
                })
                .min(area.width() * 0.39);
            let mut r = area;
            if side == Place::Left {
                r.max.x += w - area.width();
                canvas.min.x = r.max.x + 1.;
            } else {
                r.min.x = r.max.x - w;
                canvas.max.x = r.min.x - 1.;
            }
            if s.folded(&panel, i) {
                r.max.y = r.min.y + d.px(36.);
                if side == Place::Left {
                    canvas.min.x = area.min.x;
                } else {
                    canvas.max.x = area.max.x;
                }
            }
            rects[i] = r;
        }
        let safe = canvas.shrink(d.px(12.).min(canvas.height() / 8.).min(canvas.width() / 8.));
        for i in self.dock_members(s, Place::Float) {
            let p = self.items[i];
            let drawer = s.width == Some(0);
            let mut size = if drawer {
                vec2(safe.width().min(d.px(390.)), safe.height())
            } else {
                vec2(p.width as f32, p.height as f32) * scale
            };
            if s.folded(&p, i) {
                size.y = d.px(36.);
            }
            let offset = if i == PROPS && p.y == 114 && safe.height() > d.px(252.) {
                d.px(102.)
            } else {
                0.
            };
            size = size.min(vec2(
                safe.width(),
                safe.height() - if drawer { 0. } else { offset },
            ));
            let x = if p.x >= 0 {
                canvas.left() + p.x as f32 * scale
            } else {
                canvas.right() + p.x as f32 * scale - size.x
            };
            let y = canvas.top() + p.y as f32 * scale;
            let pos = if drawer {
                pos2(
                    if i == BROWSER {
                        safe.left()
                    } else {
                        safe.right() - size.x
                    },
                    safe.top(),
                )
            } else {
                pos2(x, y).min(safe.max - size).max(safe.min)
            };
            rects[i] = Rect::from_min_size(pos, size);
        }
        (canvas, rects)
    }
}

fn child(ui: &mut Ui, id: Id, rect: Rect) -> Ui {
    let mut body = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(id)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    body.set_clip_rect(rect.intersect(ui.clip_rect()));
    body
}

fn tabs(
    ui: &mut Ui,
    rect: Rect,
    group: &str,
    list: &[(usize, Pane)],
    selected: Pane,
    viewer: &panes::Viewer<'_>,
) -> Option<(usize, Pane)> {
    let (t, d) = (viewer.t, viewer.d);
    let width = rect.width() / list.len() as f32;
    let mut choice = None;
    let painter = ui.painter();
    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1., t.border),
    );
    for (n, &(i, pane)) in list.iter().enumerate() {
        let r = Rect::from_min_size(
            rect.min + vec2(n as f32 * width, 0.),
            vec2(width, rect.height()),
        );
        let label = match pane {
            Pane::ModelTree => "模型",
            Pane::RoomTree => "房间",
            Pane::PbsTree => "PBS",
            Pane::SupportCalculation if r.width() < d.px(80.) => "支吊架",
            _ => pane.title().1,
        };
        let button = ui.interact(r, ui.scope_id().with(("switch", group, n)), Sense::click());
        button.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::RadioButton,
                ui.is_enabled(),
                pane == selected,
                label,
            )
        });
        if button.clicked() {
            choice = Some((i, pane));
        }
        if button.hovered() || button.has_focus() {
            painter.rect_filled(r.shrink(2.), 4., t.bg_hover);
        }
        let active = pane == selected;
        if active {
            painter.hline(
                r.shrink(6.).x_range(),
                r.bottom() - 1.,
                Stroke::new(2., t.accent),
            );
        }
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            label,
            Font::label(d),
            if active { t.accent } else { t.text_secondary },
        );
    }
    choice
}

impl Panels {
    fn change(&mut self, s: &mut Session, i: usize, place: Place) {
        let p = &mut self.items[i];
        p.place = place;
        p.folded = false;
        p.open = true;
        if i == PROPS {
            s.manual_props = true;
        }
        if place != Place::Float {
            self.active[(place == Place::Right) as usize] = i;
        }
        s.last = Some(i);
        s.drawer = Some(i);
        s.focused = Some(p.pane);
        self.preset = match (self.items[BROWSER].place, self.items[PROPS].place) {
            (Place::Float, Place::Float) => LayoutPreset::Floating,
            (Place::Float, _) => LayoutPreset::Hybrid,
            _ => LayoutPreset::Docked,
        };
    }

    fn panel(
        &mut self,
        s: &mut Session,
        i: usize,
        ui: &mut Ui,
        r: Rect,
        viewer: &mut panes::Viewer<'_>,
    ) {
        use egui_dock::TabViewer;
        let (t, d) = (viewer.t, viewer.d);
        let p = self.items[i];
        let place = s.place(&p);
        let floating = place == Place::Float;
        let folded = s.folded(&p, i);
        let radius = if floating { 8 } else { 0 };
        let h = d.px(36.).min(r.height());
        let header = Rect::from_min_size(r.min, vec2(r.width(), h));
        let painter = ui.painter().clone();
        if floating {
            let mut shadow = ui.visuals().window_shadow;
            shadow.blur = 12;
            shadow.spread = 0;
            shadow.offset = [0, 3];
            shadow.color = t
                .text_primary
                .gamma_multiply(if t.dark { 0.07 } else { 0.15 });
            painter.add(shadow.as_shape(r, radius));
        }
        painter.rect_filled(r, radius, t.bg_panel);
        painter.rect_stroke(r, radius, Stroke::new(1., t.border), StrokeKind::Inside);
        let w = d.px(27.).min(r.width() / 5.);
        let start = header.right() - 3. * w - d.px(5.);
        let drag_region = Rect::from_min_max(header.min, pos2(start, header.bottom()));
        let dragging = s.width == Some(2);
        if ui.input(|input| input.pointer.any_pressed()) && ui.rect_contains_pointer(r) {
            s.last = Some(i);
            s.focused = Some(p.pane);
        }
        if dragging {
            let grip = ui
                .interact(
                    drag_region,
                    ui.scope_id().with("grip"),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::Grab);
            if grip.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                s.drag = Some(Drag {
                    index: i,
                    origin,
                    rect: r,
                    resize: false,
                    edge: place,
                });
            }
            for dx in [10., 14.] {
                for dy in [-4., 0., 4.] {
                    painter.circle_filled(
                        pos2(header.left() + d.px(dx), header.center().y + d.px(dy)),
                        1.15,
                        t.text_muted,
                    );
                }
            }
        }
        let label = if i == BROWSER {
            "模型树"
        } else {
            p.pane.title().1
        };
        painter.with_clip_rect(drag_region).text(
            header.left_center() + vec2(d.px(if dragging { 25. } else { 10. }), 0.),
            Align2::LEFT_CENTER,
            label,
            Font::strong(d),
            t.text_primary,
        );
        let mut op = |n: usize, icon: &str, tooltip: &str| {
            let rect = Rect::from_center_size(
                pos2(start + (n as f32 + 0.5) * w, header.center().y),
                Vec2::splat(w.min(h)),
            );
            let response = ui
                .place(
                    rect,
                    egui::Button::new(
                        egui::RichText::new(icon)
                            .font(Font::title(d))
                            .color(t.text_secondary),
                    )
                    .frame(false),
                )
                .on_hover_text(tooltip);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    ui.is_enabled(),
                    format!("{label} · {tooltip}"),
                )
            });
            response
        };
        let menu = op(
            0,
            if floating {
                ph::SIDEBAR_SIMPLE
            } else {
                ph::BROWSERS
            },
            "面板位置",
        );
        let fold = op(
            1,
            if folded { ph::CARET_DOWN } else { ph::CARET_UP },
            if folded {
                "展开面板"
            } else {
                "折叠面板"
            },
        );
        let close = op(2, ph::X, "关闭面板");
        egui::Popup::menu(&menu).show(|ui| {
            for (value, title) in [
                (Place::Float, "悬浮"),
                (Place::Left, "停靠到左侧"),
                (Place::Right, "停靠到右侧"),
            ] {
                if ui.selectable_label(p.place == value, title).clicked() {
                    self.change(s, i, value);
                    ui.close();
                }
            }
        });
        if fold.clicked() || close.clicked() {
            if s.width != Some(2) {
                s.drawer = None;
            } else if close.clicked() {
                self.items[i].open = false;
            } else {
                self.items[i].folded = !folded;
            }
            if i == PROPS {
                s.manual_props = true;
            }
            if close.clicked() {
                if p.pane == Pane::SupportCalculation && viewer.vm.measurement.support_active() {
                    viewer.cmds.push(crate::Cmd::Measure(crate::measurement::Action::Exit));
                }
                s.focused = None;
            }
        }
        if folded {
            return;
        }
        painter.hline(header.x_range(), header.bottom(), Stroke::new(1., t.border));
        let mut body = r.shrink(1.);
        body.min.y = header.bottom() + 1.;
        let mut entries = Vec::new();
        if !floating {
            let members = self.dock_members(s, place);
            if members.len() > 1 {
                for j in members {
                    entries.push((j, self.items[j].pane));
                }
            }
        }
        if i == TOOLS && entries.is_empty() {
            entries.extend(ANALYSIS.map(|pane| (TOOLS, pane)));
        }
        if !entries.is_empty() {
            let line = Rect::from_min_size(body.min, vec2(body.width(), d.px(30.)));
            if let Some((j, next)) = tabs(ui, line, "dock", &entries, p.pane, viewer) {
                if next == Pane::SupportCalculation {
                    viewer.cmds.push(crate::Cmd::Measure(crate::measurement::Action::OpenSupport));
                } else if p.pane == Pane::SupportCalculation && viewer.vm.measurement.support_active() {
                    viewer.cmds.push(crate::Cmd::Measure(crate::measurement::Action::Exit));
                }
                self.items[j].pane = next;
                self.change(s, j, self.items[j].place);
            }
            body.min.y = line.bottom();
        }
        if i == BROWSER {
            let line = Rect::from_min_size(body.min, vec2(body.width(), d.px(34.)));
            if let Some((_, next)) = tabs(
                ui,
                line,
                "trees",
                &TREES.map(|pane| (i, pane)),
                p.pane,
                viewer,
            ) {
                self.items[i].pane = next;
                s.focused = Some(next);
            }
            body.min.y = line.bottom();
        }
        if body.is_positive() {
            let pane = self.items[i].pane;
            let mut content = child(ui, Id::unique("wb-body").with(pane as usize), body);
            viewer.ui(&mut content, &mut self.items[i].pane);
        }
        if !dragging {
            return;
        }
        let edge = match place {
            Place::Float => Rect::from_min_size(r.max - Vec2::splat(15.), Vec2::splat(15.)),
            Place::Left => Rect::from_center_size(r.right_center(), vec2(7., r.height())),
            Place::Right => Rect::from_center_size(r.left_center(), vec2(7., r.height())),
        };
        let resize = ui
            .interact(edge, ui.scope_id().with("resize"), Sense::drag())
            .on_hover_cursor(if floating {
                egui::CursorIcon::ResizeNwSe
            } else {
                egui::CursorIcon::ResizeHorizontal
            });
        let stroke = Stroke::new(
            1.,
            if resize.hovered() || resize.dragged() {
                t.accent
            } else {
                t.border_strong
            },
        );
        if floating {
            for length in [4., 8.] {
                painter.line_segment(
                    [r.max - vec2(length + 4., 4.), r.max - vec2(4., length + 4.)],
                    stroke,
                );
            }
        } else if resize.hovered() {
            painter.vline(edge.center().x, r.y_range(), stroke);
        }
        if resize.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            s.drag = Some(Drag {
                index: i,
                origin,
                rect: r,
                resize: true,
                edge: place,
            });
        }
    }

    fn track_drag(
        &mut self,
        s: &mut Session,
        ui: &Ui,
        area: Rect,
        canvas: Rect,
        viewer: &panes::Viewer<'_>,
    ) {
        let Some(drag) = s.drag else {
            return;
        };
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            s.drag = None;
            return;
        };
        let (d, t) = (viewer.d, viewer.t);
        let i = drag.index;
        let p = self.items[i];
        let delta = pos - drag.origin;
        let scale = d.scale();
        let released = ui.input(|i| i.pointer.primary_released());
        if !ui.is_enabled() || (!released && !ui.input(|i| i.pointer.primary_down())) {
            s.drag = None;
            return;
        }
        if released {
            s.drag = None;
        }
        if !drag.resize && delta.length() < d.px(6.) {
            return;
        }
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::unique("wb-snap"),
        ));
        let w = area.width();
        let min_w = d.px(if i == TOOLS { 320. } else { 224. });
        if drag.resize {
            let new_w = (drag.rect.width()
                + if drag.edge == Place::Right {
                    -delta.x
                } else {
                    delta.x
                })
            .max(min_w)
            .min(
                w * if drag.edge == Place::Float {
                    0.90
                } else {
                    0.39
                },
            );
            let new_h = (drag.rect.height() + delta.y)
                .max(d.px(136.))
                .min(area.height());
            let mut preview = drag.rect;
            if drag.edge == Place::Right {
                preview.min.x = preview.max.x - new_w;
            } else {
                preview.max.x = preview.min.x + new_w;
            }
            if drag.edge == Place::Float {
                preview.max.y = preview.min.y + new_h;
            }
            painter.rect_stroke(
                preview.intersect(area),
                4.,
                Stroke::new(2., t.accent),
                StrokeKind::Inside,
            );
            if released {
                if i == PROPS {
                    s.manual_props = true;
                }
                let current = &mut self.items[i];
                current.width = (new_w / scale).round() as i32;
                if drag.edge == Place::Float {
                    current.height = (new_h / scale).round() as i32;
                    current.x = ((preview.left() - canvas.left()) / scale).round() as i32;
                }
            }
            return;
        }
        let next = if pos.x <= area.left() + d.px(32.) {
            Place::Left
        } else if pos.x >= area.right() - d.px(32.) {
            Place::Right
        } else {
            Place::Float
        };
        let width = (p.width as f32 * scale).min(w * 0.39);
        if next != Place::Float {
            let x = if next == Place::Left {
                area.left()
            } else {
                area.right() - width
            };
            let target = Rect::from_min_size(pos2(x, area.top()), vec2(width, area.height()));
            painter.rect_filled(target, 0., t.accent_bg.gamma_multiply(0.77));
            painter.rect_stroke(target, 0., Stroke::new(2., t.accent), StrokeKind::Inside);
            painter.text(
                target.center(),
                Align2::CENTER_CENTER,
                if next == Place::Left {
                    "松开后停靠到左侧"
                } else {
                    "松开后停靠到右侧"
                },
                Font::strong(d),
                t.accent,
            );
            painter.text(
                target.center() + vec2(0., d.px(25.)),
                Align2::CENTER_CENTER,
                "Esc  取消",
                Font::body(d),
                t.text_secondary,
            );
        }
        let head_size = vec2(width, d.px(36.).min(area.height()));
        let header = Rect::from_min_size(
            (drag.rect.min + delta)
                .min(area.max - head_size)
                .max(area.min),
            head_size,
        );
        painter.rect_filled(header, 7., t.bg_panel);
        painter.rect_stroke(header, 7., Stroke::new(1., t.accent), StrokeKind::Inside);
        painter.text(
            header.left_center() + vec2(d.px(12.), 0.),
            Align2::LEFT_CENTER,
            p.pane.title().1,
            Font::strong(d),
            t.text_primary,
        );
        if released {
            if next == Place::Float {
                let origin = (header.min
                    - if drag.edge == Place::Left {
                        area.min
                    } else {
                        canvas.min
                    })
                    / scale;
                self.items[i].x = origin.x.max(0.).round() as i32;
                self.items[i].y = origin.y.max(0.).round() as i32;
            }
            self.change(s, i, next);
        }
    }
}

impl panes::Viewer<'_> {
    pub(super) fn work_area(&mut self, ui: &mut Ui) {
        let Some(mut panels) = self.panels.take() else {
            super::view3d::show(ui, self.t, self.d, self.vm, self.cmds);
            return;
        };
        let mut session = std::mem::take(self.panel_session);
        let temporary = session.width.is_some_and(|w| w < 2).then(|| panels.clone());
        if let Some(pane) = session.temporary
            && let Some(idx) = slot(pane)
        {
            panels.items[idx].pane = pane;
        }
        let area = ui.available_rect_before_wrap();
        let (canvas, rects) = panels.rects(&session, area, self.d);
        let mut floats = Vec::new();
        let mut avoid = Vec::new();
        for (i, r) in rects
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, r)| r.is_positive())
        {
            if r.intersects(canvas) {
                avoid.push(r);
            }
            if session.place(&panels.items[i]) == Place::Float {
                floats.push(panels.items[i].pane);
            }
        }
        let drag = session.drag.is_some();
        if ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| canvas.contains(p) && !avoid.iter().any(|r| r.contains(p)))
        }) {
            session.focused = None;
        }
        if !self.focus_mode {
            ui.data_mut(|m| {
                m.insert_temp(Id::unique("wb-floating"), floats);
                m.insert_temp(Id::unique("wb-obstacles"), avoid);
                m.insert_temp(Id::unique("wb-dragging"), drag);
            });
        }
        let canvas = if self.focus_mode { area } else { canvas };
        if canvas.is_positive() {
            let mut viewport = child(ui, Id::unique("wb-scene"), canvas);
            super::view3d::show(&mut viewport, self.t, self.d, self.vm, self.cmds);
        }
        if !self.focus_mode {
            let mut order = [BROWSER, PROPS, TOOLS];
            order.sort_by_key(|i| session.last == Some(*i));
            for i in order {
                let r = rects[i];
                if !r.is_positive() {
                    continue;
                }
                let before = self.cmds.len();
                let id = Id::unique("wb-panel").with(i);
                if session.place(&panels.items[i]) == Place::Float {
                    egui::Area::new(id)
                        .order(egui::Order::Middle)
                        .fixed_pos(r.min)
                        .default_size(r.size())
                        .movable(false)
                        .constrain(false)
                        .fade_in(false)
                        .enabled(ui.is_enabled())
                        .show(ui.ctx(), |panel| {
                            panel.set_min_size(r.size());
                            panel.set_max_size(r.size());
                            panels.panel(&mut session, i, panel, r, self);
                        });
                } else {
                    let mut panel = child(ui, id, r);
                    panels.panel(&mut session, i, &mut panel, r, self);
                }
                // 仅收起本次点行的窄屏浏览抽屉。展开分支、其他位置的选中变化均不影响它。
                if i == BROWSER
                    && session.width == Some(0)
                    && self.cmds[before..].iter().any(|cmd| match cmd {
                        crate::Cmd::SelectElement(_) => true,
                        crate::Cmd::SetSelection(selected) => !selected.is_empty(),
                        _ => false,
                    })
                {
                    session.drawer = None;
                    session.temporary = None;
                    ui.ctx().request_repaint();
                }
            }
            panels.track_drag(&mut session, ui, area, canvas, self);
        }
        if let Some(original) = temporary {
            if let Some(i) = session.drawer {
                session.temporary = Some(panels.items[i].pane);
            }
            panels = original;
        }
        *self.panels = Some(panels);
        *self.panel_session = session;
    }
}

impl Session {
    pub(super) fn clear_focus(&mut self) {
        self.focused = None;
        if self.width == Some(0) {
            self.drawer = None;
            self.temporary = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::tokens::Tokens;
    use crate::{Cmd, vm::WorkbenchVm};
    use egui::{Event, Modifiers, PointerButton, RawInput};

    fn frame(
        ctx: &Context,
        state: &mut WorkbenchState,
        vm: &WorkbenchVm,
        size: Vec2,
        events: Vec<Event>,
    ) -> Vec<Cmd> {
        let mut cmds = Vec::new();
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                focused: true,
                ..Default::default()
            },
            |ui| {
                cmds.extend(super::super::show(
                    ui,
                    &Tokens::light(),
                    Density::Standard,
                    vm,
                    &Default::default(),
                    state,
                ));
            },
        );
        output.textures_delta.clear();
        cmds
    }
    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn new_and_reset_workspaces_dock_the_browser_and_properties() {
        let ctx = Context::default();
        let vm = WorkbenchVm::default();
        let size = vec2(1440., 900.);
        let mut state = WorkbenchState::default();
        let check_docked = |state: &WorkbenchState| {
            assert_eq!(current_layout(&ctx), (LayoutPreset::Docked, false));
            let panels = state.panels.as_ref().unwrap();
            assert_eq!(panels.items[BROWSER].place, Place::Left);
            assert_eq!(panels.items[PROPS].place, Place::Right);
            assert!(state.is_pane_active(Pane::ModelTree));
            assert!(state.is_pane_active(Pane::Properties));
            assert!(panel_obstacles(&ctx).is_empty());
        };
        frame(&ctx, &mut state, &vm, size, vec![]);
        check_docked(&state);

        layout_action(&ctx, LayoutAction::Apply(LayoutPreset::Floating));
        frame(&ctx, &mut state, &vm, size, vec![]);
        let mut loaded = WorkbenchState::with_tools(state.ribbon.prefs.clone());
        frame(&ctx, &mut loaded, &vm, size, vec![]);
        assert_eq!(current_layout(&ctx), (LayoutPreset::Floating, false));
        assert_eq!(panel_obstacles(&ctx).len(), 2);

        layout_action(&ctx, LayoutAction::Reset);
        frame(&ctx, &mut loaded, &vm, size, vec![]);
        check_docked(&loaded);
        state.reset_layout();
        frame(&ctx, &mut state, &vm, size, vec![]);
        check_docked(&state);
    }

    #[test]
    fn presets_keep_the_same_scene_and_the_user_selected_browser() {
        let mut vm = WorkbenchVm::default();
        let ctx = Context::default();
        let mut state = WorkbenchState::default();
        let size = vec2(1440., 900.);
        frame(&ctx, &mut state, &vm, size, vec![]);
        state.focus(Pane::PbsTree);
        let first = frame(&ctx, &mut state, &vm, size, vec![]);
        assert!(
            first
                .iter()
                .any(|cmd| matches!(cmd, Cmd::PbsTree(crate::pbs_tree::PbsTreeAction::Load)))
        );
        vm.pbs_tree = crate::vm::PbsTreeVm::Loading;
        state.focus(Pane::Logs);
        for i in 0..20 {
            let preset = [
                LayoutPreset::Floating,
                LayoutPreset::Hybrid,
                LayoutPreset::Docked,
            ][i % 3];
            layout_action(&ctx, LayoutAction::Apply(preset));
            let cmds = frame(&ctx, &mut state, &vm, size, vec![]);
            assert!(
                cmds.iter().all(|cmd| matches!(cmd, Cmd::SaveTools(_))),
                "{cmds:?}"
            );
            assert_eq!(current_layout(&ctx), (preset, false));
            assert!(state.is_pane_active(Pane::PbsTree));
            assert!(state.is_pane_active(Pane::Properties));
            assert!(state.is_pane_active(Pane::Logs));
            assert_eq!(
                state
                    .dock
                    .iter_all_tabs()
                    .filter(|(_, p)| **p == Pane::View3d)
                    .count(),
                1
            );
            assert_eq!(panel_obstacles(&ctx).len(), [2, 1, 0][i % 3]);
        }
    }

    #[test]
    fn floating_drag_uses_preview_and_esc_then_commits_on_release() {
        let vm = WorkbenchVm::default();
        let ctx = Context::default();
        let mut state = WorkbenchState::default();
        let size = vec2(1440., 900.);
        layout_action(&ctx, LayoutAction::Apply(LayoutPreset::Floating));
        for _ in 0..3 {
            frame(&ctx, &mut state, &vm, size, vec![]);
        }
        let before = state.panels.clone();
        let source = panel_obstacles(&ctx)[PROPS].min + vec2(55., 17.);
        let destination = pos2(size.x - 7., source.y + 40.);
        for cancel in [true, false] {
            for events in [
                vec![Event::PointerMoved(source)],
                vec![button(source, true)],
                vec![Event::PointerMoved(destination)],
                vec![],
            ] {
                frame(&ctx, &mut state, &vm, size, events);
            }
            assert!(state.panel_session.drag.is_some());
            assert_eq!(state.panels, before);
            if cancel {
                let key = Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                };
                frame(&ctx, &mut state, &vm, size, vec![key]);
            }
            frame(
                &ctx,
                &mut state,
                &vm,
                size,
                vec![button(destination, false)],
            );
            frame(&ctx, &mut state, &vm, size, vec![]);
            assert!(state.panel_session.drag.is_none());
            if cancel {
                assert_eq!(state.panels, before);
            } else {
                assert_eq!(current_layout(&ctx), (LayoutPreset::Hybrid, false));
            }
        }
    }

    #[test]
    fn the_right_tool_and_measurement_only_yield_the_inspector_temporarily() {
        let mut vm = WorkbenchVm::default();
        let ctx = Context::default();
        let mut state = WorkbenchState::default();
        state.restore_layout(&vm, vec2(1440., 900.));
        state.use_preset(LayoutPreset::Floating, false);
        state.prepare_panels(&ctx, 1440., &vm);
        state.focus(Pane::SpatialQuery);
        state.prepare_panels(&ctx, 1440., &vm);
        assert!(!state.is_pane_active(Pane::Properties));
        assert!(state.is_pane_active(Pane::ModelTree));
        assert!(state.is_pane_active(Pane::SpatialQuery));
        vm.measuring = true;
        state.panels.as_mut().unwrap().items[TOOLS].open = false;
        state.prepare_panels(&ctx, 1440., &vm);
        assert!(!state.is_pane_active(Pane::Properties));
        vm.measuring = false;
        state.prepare_panels(&ctx, 1440., &vm);
        assert!(state.is_pane_active(Pane::Properties));
        state.focus(Pane::VirtualHoles);
        state.prepare_panels(&ctx, 1440., &vm);
        state.focus(Pane::Properties);
        state.prepare_panels(&ctx, 1440., &vm);
        assert!(state.is_pane_active(Pane::Properties));
        state.toggle_dock(DockSide::Right);
        state.panels.as_mut().unwrap().items[TOOLS].open = false;
        state.prepare_panels(&ctx, 1440., &vm);
        assert!(!state.is_pane_active(Pane::Properties));
    }

    #[test]
    fn narrow_drawers_do_not_persist_over_desktop_tabs_or_placement() {
        let ctx = Context::default();
        let vm = WorkbenchVm::default();
        let mut state = WorkbenchState::default();
        let desktop = vec2(1440., 900.);
        layout_action(&ctx, LayoutAction::Apply(LayoutPreset::Floating));
        frame(&ctx, &mut state, &vm, desktop, vec![]);
        state.focus(Pane::RoomTree);
        frame(&ctx, &mut state, &vm, desktop, vec![]);
        let before = state.panels.clone();
        for (w, h, n) in [
            (1050., 768., 2),
            (1049., 768., 1),
            (700., 768., 1),
            (699., 610., 0),
            (536., 328., 0),
            (390., 844., 0),
        ] {
            frame(&ctx, &mut state, &vm, desktop, vec![]);
            let size = vec2(w, h);
            frame(&ctx, &mut state, &vm, size, vec![]);
            assert_eq!(panel_obstacles(&ctx).len(), n, "{size:?}");
            if n < 2 {
                state.focus(Pane::SpatialQuery);
                frame(&ctx, &mut state, &vm, size, vec![]);
                assert_eq!(panel_obstacles(&ctx).len(), 1);
                assert!(state.is_pane_active(Pane::SpatialQuery));
                state.focus(Pane::Properties);
                frame(&ctx, &mut state, &vm, size, vec![]);
                assert!(state.is_pane_active(Pane::Properties));
                assert!(!state.is_pane_active(Pane::SpatialQuery));
            }
            assert_eq!(state.panels, before);
        }
        frame(&ctx, &mut state, &vm, desktop, vec![]);
        assert!(state.is_pane_active(Pane::RoomTree));
        assert_eq!(state.panels, before);
    }

    #[test]
    fn visible_region_respects_panels_navigation_and_nonzero_origin() {
        let view = Rect::from_min_size(pos2(49., 164.), vec2(1230., 650.));
        let blocked = [
            Rect::from_min_size(view.min, vec2(272., 480.)),
            Rect::from_min_size(view.right_top() - vec2(280., 0.), vec2(280., 510.)),
            Rect::from_min_size(view.center_bottom() - vec2(140., 54.), vec2(280., 40.)),
            Rect::NOTHING,
        ];
        let clear = free_region(view, &blocked);
        assert!(clear.width() > 600. && clear.height() > 530.);
        for r in &blocked[..3] {
            assert!(!clear.intersects(r.expand(11.9)));
        }
        assert_eq!(free_region(view, &[view]), view);
        assert_eq!(free_region(view, &[]), view.shrink(12.));
    }

    #[test]
    fn clipped_panels_always_keep_accessible_headers() {
        let mut panels = Panels::default();
        panels.apply(LayoutPreset::Floating, false);
        panels.items[PROPS].x = -25000;
        panels.items[BROWSER].y = 30000;
        panels.items[PROPS].width = 30000;
        panels.items[BROWSER].height = -10;
        let panels = panels.checked().unwrap();
        let s = Session {
            width: Some(2),
            ..Default::default()
        };
        for d in Density::ALL {
            let area = Rect::from_min_size(pos2(0., 154.), vec2(1200., 380.));
            let (_, r) = panels.rects(&s, area, d);
            assert!(
                r[..2]
                    .iter()
                    .all(|rect| area.contains_rect(*rect) && rect.height() >= d.px(36.))
            );
        }
        let mut malformed = panels;
        malformed.items[PROPS].pane = Pane::ModelTree;
        assert!(malformed.checked().is_none());
    }
}
