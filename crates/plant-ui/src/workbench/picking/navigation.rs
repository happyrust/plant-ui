//! Viewport commands share the workbench camera. Only the primary gesture is modal.
use super::super::{ribbon::Tool, view3d, viewcube};
use crate::{
    Cmd,
    settings::shortcuts::Action,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::WorkbenchVm,
};
use egui::{Align2, CursorIcon, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use egui_phosphor::regular as ph;

#[derive(Default, Debug, Clone, Copy, Eq, PartialEq)]
pub(in crate::workbench) enum Mode {
    #[default]
    Select,
    Orbit,
    Pan,
    Zoom,
}

impl Mode {
    pub(in crate::workbench) fn cursor(self, down: bool, shift: bool) -> CursorIcon {
        match self {
            Self::Select => CursorIcon::Default,
            Self::Orbit | Self::Pan if down => CursorIcon::Grabbing,
            Self::Orbit => CursorIcon::Grab,
            Self::Pan => CursorIcon::Move,
            Self::Zoom if shift => CursorIcon::ZoomOut,
            Self::Zoom => CursorIcon::ZoomIn,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Mode(Mode),
    Fit,
    Home,
    Standard,
    Measure,
    Settings,
    ExitIsolation,
    More,
}
const TOOLS: [Item; 8] = [
    Item::Mode(Mode::Orbit),
    Item::Mode(Mode::Pan),
    Item::Mode(Mode::Zoom),
    Item::Fit,
    Item::Home,
    Item::Standard,
    Item::Measure,
    Item::Settings,
];

impl Item {
    fn title(self) -> &'static str {
        match self {
            Self::Mode(Mode::Orbit) => "旋转",
            Self::Mode(Mode::Pan) => "平移",
            Self::Mode(Mode::Zoom) => "缩放",
            Self::Mode(Mode::Select) => "选择",
            Self::Fit => "适应全部",
            Self::Home => "初始视角",
            Self::Standard => "标准视角",
            Self::Measure => "测量",
            Self::Settings => "视图设置",
            Self::ExitIsolation => "退出隔离",
            Self::More => "更多视口操作",
        }
    }
    fn hint(self, vm: &WorkbenchVm) -> String {
        match self {
            Self::Mode(_) if vm.room_range.picking.is_some() => "请先结束空间拾取".into(),
            Self::Mode(Mode::Zoom) => {
                "缩放 · 上下拖动或单击放大，Shift 单击缩小，Esc 返回选择".into()
            }
            Self::Mode(mode) if mode != Mode::Select => {
                format!("{} · 左键拖动，Esc 返回选择", self.title())
            }
            Self::Fit => format!("适应全部  {}", vm.shortcuts.label(Action::Fit)),
            Self::Home => "初始视角并适应全部".into(),
            Self::Settings => "视图设置 · 投影、线框图层、渲染统计".into(),
            _ => self.title().to_owned(),
        }
    }
    fn enabled(self, vm: &WorkbenchVm) -> bool {
        !matches!(self, Self::Mode(_)) || vm.room_range.picking.is_none()
    }
    fn activate(self, mode: &mut Mode, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        match self {
            Self::Mode(next) => *mode = if *mode == next { Mode::Select } else { next },
            Self::Fit | Self::ExitIsolation => {
                let tool = if self == Self::Fit {
                    Tool::Fit
                } else {
                    Tool::Isolate
                };
                if let Ok(cmd) = tool.command(vm) {
                    cmds.push(cmd);
                }
            }
            Self::Home => cmds.push(viewcube::snap(None)),
            _ => {}
        }
    }
    fn glyph(self) -> &'static str {
        match self {
            Self::Fit => ph::CORNERS_OUT,
            Self::Home => ph::HOUSE,
            Self::Standard => ph::CUBE,
            Self::Measure => ph::RULER,
            Self::Settings => ph::SLIDERS_HORIZONTAL,
            Self::ExitIsolation => ph::CUBE_FOCUS,
            Self::More => ph::DOTS_THREE,
            Self::Mode(_) => ph::CURSOR,
        }
    }
}

fn standard_views(ui: &mut Ui, cmds: &mut Vec<Cmd>) {
    for (normal, label) in viewcube::FACES {
        if ui.button(format!("{label}视图")).clicked() {
            cmds.push(viewcube::snap(Some(viewcube::Region(normal))));
            ui.close();
        }
    }
    if ui.button("等轴测视图").clicked() {
        cmds.push(viewcube::snap(Some(viewcube::Region([1, -1, 1]))));
        ui.close();
    }
}

fn settings(ui: &mut Ui, vm: &WorkbenchVm, d: Density, cmds: &mut Vec<Cmd>) {
    for tool in [Tool::Projection, Tool::Stats] {
        let label = if tool == Tool::Stats && vm.view3d.as_ref().is_some_and(|v| v.stats.is_some())
        {
            "收起渲染统计"
        } else {
            tool.label(vm).1
        };
        if ui.button(label).clicked()
            && let Ok(cmd) = tool.command(vm)
        {
            cmds.push(cmd);
            ui.close();
        }
    }
    if let Some(view) = &vm.view3d {
        ui.separator();
        view3d::layer_controls(ui, d, view, cmds);
    }
    ui.separator();
    if ui.button("更多设置…").clicked() {
        cmds.push(Cmd::OpenSettings);
        ui.close();
    }
}

fn more(ui: &mut Ui, mode: &mut Mode, vm: &WorkbenchVm, d: Density, cmds: &mut Vec<Cmd>) {
    for item in TOOLS {
        match item {
            Item::Measure => { ui.menu_button("测量", |ui| super::super::measure_ui::menu(ui,vm,cmds)); }
            Item::Settings => {
                ui.menu_button(item.title(), |ui| settings(ui, vm, d, cmds));
            }
            Item::Standard => {
                ui.menu_button(item.title(), |ui| standard_views(ui, cmds));
            }
            _ => {
                let active = item == Item::Mode(*mode);
                let response = ui
                    .add_enabled(
                        item.enabled(vm),
                        egui::Button::new(item.title()).selected(active),
                    )
                    .on_hover_text(item.hint(vm))
                    .on_disabled_hover_text(item.hint(vm));
                if response.clicked() {
                    item.activate(mode, vm, cmds);
                    ui.close();
                }
            }
        }
    }
}

// Divide a horizontal strip at the actual occluding rectangles. The complete
// viewport remains the reference for texture UVs and all projected labels.
pub(in crate::workbench) fn clear_strip(
    view: Rect,
    strip: Rect,
    obstacles: &[Rect],
    gap: f32,
    preferred: f32,
    anchor: f32,
) -> Option<Rect> {
    if !view.is_positive() || !strip.is_positive() {
        return None;
    }
    let mut intervals: Vec<_> = obstacles
        .iter()
        .filter(|r| r.is_positive() && r.is_finite())
        .map(|r| r.expand(gap).intersect(strip))
        .filter(|r| r.is_positive())
        .collect();
    intervals.sort_by(|a, b| a.left().total_cmp(&b.left()));
    let mut left = view.left();
    let mut result = None;
    let mut best = (0., f32::INFINITY);
    for right in intervals
        .iter()
        .map(|r| (r.left(), r.right()))
        .chain([(view.right(), view.right())])
    {
        if right.0 > left {
            let size = (right.0 - left).min(preferred);
            let distance = (anchor.clamp(
                left + size * 0.5,
                (right.0 - size * 0.5).max(left + size * 0.5),
            ) - anchor)
                .abs();
            if size > best.0 || (size == best.0 && distance < best.1) {
                best = (size, distance);
                result = Some(Rect::from_min_max(
                    pos2(left, view.top()),
                    pos2(right.0, view.bottom()),
                ));
            }
        }
        left = left.max(right.1);
    }
    result
}

fn nav_band(view: Rect, d: Density, measuring: bool, avoid: &[Rect]) -> Option<Rect> {
    let margin = d.px(8.);
    let height = d.px(if view.height() < d.px(145.) { 34. } else { 40. });
    let bottom = view.bottom() - d.px(if view.height() < d.px(145.) { 8. } else { 18. });
    let min = d.px(if measuring { 92. } else { 68. });
    let ideal = d.px(332.);
    let mut fallback = None;
    for y in std::iter::once(bottom).chain(
        avoid
            .iter()
            .filter(|r| r.is_positive())
            .map(|r| r.top() - margin),
    ) {
        if y > bottom || y - height < view.top() + margin {
            continue;
        }
        let band = Rect::from_min_max(pos2(view.left(), y - height), pos2(view.right(), y));
        let Some(free) = clear_strip(
            view,
            band,
            avoid,
            margin,
            ideal + 2. * margin,
            view.center().x,
        ) else {
            continue;
        };
        let width = free.width() - 2. * margin;
        if width < min {
            continue;
        }
        let inner = Rect::from_min_max(
            pos2(free.left() + margin, band.top()),
            pos2(free.right() - margin, band.bottom()),
        );
        if width >= d.px(if measuring { 220. } else { 264. }) {
            return Some(inner);
        }
        if fallback.is_none_or(|r: Rect| r.width() < width) {
            fallback = Some(inner);
        }
    }
    fallback
}

pub(in crate::workbench) fn bounds(
    view: Rect,
    d: Density,
    measuring: bool,
    isolated: bool,
    avoid: &[Rect],
) -> Option<Rect> {
    let band = nav_band(view, d, measuring, avoid)?;
    let nominal = d.px(if measuring {
        292.
    } else if isolated {
        364.
    } else {
        332.
    });
    let width = if !measuring && band.width() < d.px(if isolated { 236. } else { 208. }) {
        d.px(if isolated { 82. } else { 46. }).min(band.width())
    } else {
        nominal.min(band.width())
    };
    let left =
        (view.center().x - width / 2.).clamp(band.left(), (band.right() - width).max(band.left()));
    Some(Rect::from_min_size(
        pos2(left, band.top()),
        vec2(width, band.height()),
    ))
}

fn glyph(ui: &Ui, item: Item, center: Pos2, d: Density, ink: egui::Color32) {
    let p = ui.painter();
    let u = d.scale();
    let at = |x, y| center + vec2(x, y) * u;
    let stroke = Stroke::new(1.55 * u, ink);
    let segment = |a, b| {
        p.line_segment([a, b], stroke);
    };
    match item {
        Item::Mode(Mode::Pan) => {
            for (x, y) in [(-1., 0.), (0., 1.), (1., 0.), (0., -1.)] {
                let edge = at(8. * x, 8. * y);
                segment(center, edge);
                segment(edge, at(5. * x - 3. * y, 5. * y + 3. * x));
                segment(edge, at(5. * x + 3. * y, 5. * y - 3. * x));
            }
        }
        Item::Mode(Mode::Orbit) => {
            p.circle_stroke(center, 6.5 * u, stroke);
            let path = (0..=20)
                .map(|n| {
                    let a = -1.1 + n as f32 * 0.26;
                    at(a.cos() * 9., a.sin() * 3.)
                })
                .collect();
            p.add(egui::Shape::line(path, stroke));
            segment(at(-5., -2.8), at(-8., -4.));
            segment(at(-5., -2.8), at(-6., 0.));
        }
        Item::Mode(Mode::Zoom) => {
            let lens = at(-1.6, -1.6);
            p.circle_stroke(lens, 5.9 * u, stroke);
            segment(at(2.7, 2.7), at(8., 8.));
            segment(at(-4.2, -1.6), at(1., -1.6));
            segment(at(-1.6, -4.2), at(-1.6, 1.));
        }
        _ => {
            p.text(
                center,
                Align2::CENTER_CENTER,
                item.glyph(),
                Font::icon(d, 19.),
                ink,
            );
        }
    }
}

pub(in crate::workbench) fn show(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    bar: Rect,
    viewport: Id,
    mode: &mut Mode,
    cmds: &mut Vec<Cmd>,
) {
    let exit = vm.isolated;
    let compact = bar.width() < d.px(if exit { 236. } else { 208. });
    let items: &[Item] = if compact { &[Item::More] } else { &TOOLS };
    let split = d.px(if compact { 0. } else { 8. });
    let pad = d.px(5.);
    let slot = (bar.width() - 2. * pad - 2. * split) / (items.len() + usize::from(exit)) as f32;
    let radius = d.px(7.) as u8;
    let mut shadow = ui.visuals().popup_shadow;
    shadow.offset = [0, 2];
    shadow.blur = d.px(8.) as u8;
    shadow.spread = 0;
    shadow.color = t
        .text_primary
        .gamma_multiply(if t.dark { 0.07 } else { 0.13 });
    ui.painter().add(shadow.as_shape(bar, radius));
    ui.painter().rect(
        bar,
        radius,
        t.bg_panel,
        Stroke::new(1., t.border),
        StrokeKind::Inside,
    );
    let mut x = bar.left() + pad;
    for &item in items
        .iter()
        .chain(exit.then_some(Item::ExitIsolation).iter())
    {
        if matches!(item, Item::Home | Item::Settings) {
            let middle = x + split / 2.;
            ui.painter().vline(
                middle,
                bar.y_range().shrink(d.px(10.)),
                Stroke::new(1., t.border),
            );
            x += split;
        }
        let rect = Rect::from_min_size(
            pos2(x, bar.top() + d.px(4.)),
            vec2(slot, bar.height() - 2. * d.px(4.)),
        );
        x += slot;
        let id = viewport.with(("navigation", item.title()));
        let enabled = item.enabled(vm);
        let response = ui.interact(
            rect,
            id,
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let menu = egui::Popup::menu(&response).align(egui::RectAlign::TOP);
        let active = item == Item::Mode(*mode) || item == Item::ExitIsolation || menu.is_open();
        let hover = response.hovered() && enabled;
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::Button,
                enabled && ui.is_enabled(),
                active,
                item.title(),
            )
        });
        if active || hover || response.has_focus() {
            ui.painter().rect(
                rect.shrink2(vec2(1., 0.)),
                d.px(4.),
                if active { t.accent_bg } else { t.bg_hover },
                if response.has_focus() {
                    Stroke::new(2., t.accent)
                } else {
                    Stroke::NONE
                },
                StrokeKind::Inside,
            );
        }
        let ink = if !enabled {
            t.text_muted
        } else if active || hover {
            t.accent
        } else {
            t.text_primary
        };
        let dropdown = matches!(item,Item::Standard|Item::Measure) && slot >= d.px(34.);
        glyph(
            ui,
            item,
            rect.center() - vec2(if dropdown { d.px(5.) } else { 0. }, 0.),
            d,
            ink,
        );
        if dropdown {
            ui.painter().text(
                rect.center() + vec2(d.px(10.), 0.),
                Align2::CENTER_CENTER,
                ph::CARET_DOWN,
                Font::meta(d),
                ink,
            );
        }
        if matches!(item, Item::Standard | Item::Measure | Item::Settings | Item::More) {
            menu.show(|ui| {
                ui.set_min_width(d.px(128.));
                egui::ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() - d.px(50.)).max(d.px(32.)))
                    .show(ui, |ui| match item {
                        Item::Measure => super::super::measure_ui::menu(ui,vm,cmds),
                        Item::Settings => settings(ui, vm, d, cmds),
                        Item::Standard => standard_views(ui, cmds),
                        _ => more(ui, mode, vm, d, cmds),
                    });
            });
        } else if response.clicked() && enabled {
            item.activate(mode, vm, cmds);
            ui.memory_mut(|m| m.request_focus(viewport));
        }
        response.on_hover_text(item.hint(vm));
    }
}
