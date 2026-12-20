//! 房间检查器和归属对话框共用的表单控件。
use super::theme_tokens::Font;
use super::tokens::{Density, Tokens, radius};
use egui::{Align, Align2, Button, Layout, Margin, Response, RichText, Sense, Stroke, Ui, vec2};
use egui_phosphor::regular as ph;

pub fn rule(ui: &mut Ui, t: &Tokens) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(0.), 1.), Sense::hover());
    ui.painter().rect_filled(r, 0, t.border);
}
pub fn section(ui: &mut Ui, t: &Tokens, d: Density, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = d.px(9.);
        ui.label(
            RichText::new(title)
                .font(Font::meta_strong(d))
                .color(t.text_secondary),
        );
        rule(ui, t);
    });
}
pub fn badge(ui: &mut Ui, t: &Tokens, d: Density, text: &str, warn: bool) {
    let (ink, bg) = if warn {
        (t.warn, t.warn_bg)
    } else {
        (t.accent_strong, t.accent_bg)
    };
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(radius::SM)
        .inner_margin(Margin::symmetric(d.px(7.) as i8, d.px(3.) as i8))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(Font::meta_strong(d)).color(ink));
        });
}
pub fn button(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    label: &str,
    icon: &str,
    primary: bool,
    enabled: bool,
) -> Response {
    let title = if icon.is_empty() {
        label.to_owned()
    } else {
        format!("{icon}  {label}")
    };
    let ink = if !enabled {
        t.text_secondary
    } else if primary {
        t.accent_ink
    } else {
        t.text_primary
    };
    let bg = if !enabled {
        t.bg_header
    } else if primary {
        t.accent
    } else {
        t.bg_input
    };
    let text = RichText::new(title)
        .font(if primary {
            Font::strong(d)
        } else {
            Font::label(d)
        })
        .color(ink);
    let width = ui.available_width().max(0.);
    let visual = Button::new(text)
        .min_size(vec2(d.px(64.).min(width), d.px(30.)))
        .fill(bg)
        .stroke(Stroke::new(
            1.,
            if primary && enabled {
                t.accent
            } else {
                t.border_strong
            },
        ))
        .corner_radius(radius::MD)
        .truncate();
    let r = ui.add_enabled(enabled, visual);
    if enabled && (r.hovered() || r.has_focus()) {
        ui.painter().rect_stroke(
            r.rect.expand(1.),
            radius::MD,
            Stroke::new(1., t.accent),
            egui::StrokeKind::Outside,
        );
    }
    r
}
pub fn link(ui: &mut Ui, t: &Tokens, d: Density, label: &str, icon: &str) -> Response {
    ui.add(
        Button::new(
            RichText::new(format!("{icon}  {label}"))
                .font(Font::label(d))
                .color(t.accent_strong),
        )
        .frame(false)
        .min_size(vec2(0., d.px(28.)))
        .truncate(),
    )
}
pub fn message(ui: &mut Ui, t: &Tokens, d: Density, label: &str, warning: bool) {
    let (ink, bg, icon) = if warning {
        (t.warn, t.warn_bg, ph::WARNING)
    } else {
        (t.text_secondary, t.bg_header, ph::INFO)
    };
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(radius::MD)
        .inner_margin(Margin::symmetric(d.px(10.) as i8, d.px(7.) as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(icon).font(Font::icon(d, 16.)).color(ink));
                ui.add(
                    egui::Label::new(RichText::new(label).font(Font::body(d)).color(ink)).wrap(),
                );
            });
        });
}
pub fn segment(ui: &mut Ui, t: &Tokens, d: Density, active: &mut usize, options: &[&str]) -> bool {
    let before = *active;
    let h = d.px(30.);
    let w = ui.available_width().max(1.);
    let each = w / options.len() as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    ui.painter().rect_filled(rect, radius::MD, t.bg_input);
    for (i, label) in options.iter().enumerate() {
        let r = egui::Rect::from_min_size(rect.min + vec2(i as f32 * each, 0.), vec2(each, h));
        let response = ui.interact(r, ui.scope_id().with(("room-mode", i)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, *active == i, *label)
        });
        if response.clicked() {
            *active = i;
        }
        let selected = *active == i;
        if selected || response.hovered() {
            ui.painter().rect_filled(
                r.shrink(1.),
                radius::SM,
                if selected { t.accent_bg } else { t.bg_hover },
            );
        }
        if i > 0 {
            ui.painter()
                .vline(r.left(), r.y_range(), Stroke::new(1., t.border));
        }
        let font = if selected {
            Font::strong(d)
        } else {
            Font::label(d)
        };
        ui.painter()
            .with_clip_rect(r.intersect(ui.clip_rect()))
            .text(
                r.center(),
                Align2::CENTER_CENTER,
                *label,
                font,
                if selected {
                    t.accent_strong
                } else {
                    t.text_secondary
                },
            );
        if response.has_focus() {
            ui.painter().rect_stroke(
                r.shrink(1.),
                radius::SM,
                Stroke::new(1., t.accent),
                egui::StrokeKind::Inside,
            );
        }
    }
    ui.painter().rect_stroke(
        rect,
        radius::MD,
        Stroke::new(1., t.border_strong),
        egui::StrokeKind::Inside,
    );
    before != *active
}
pub fn band(ui: &mut Ui, t: &Tokens, d: Density, footer: bool, f: impl FnOnce(&mut Ui)) {
    let h = d.px(if footer { 50. } else { 44. });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(0.), h), Sense::hover());
    if footer {
        ui.painter().rect_filled(
            r,
            egui::CornerRadius {
                sw: radius::LG,
                se: radius::LG,
                nw: 0,
                ne: 0,
            },
            t.bg_header,
        );
    }
    ui.painter().hline(
        r.x_range(),
        if footer { r.top() } else { r.bottom() },
        Stroke::new(1., t.border),
    );
    let inner = r.shrink2(vec2(d.px(12.), (h - d.px(30.)) * 0.5));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    row.spacing_mut().item_spacing = vec2(d.px(8.), 0.);
    f(&mut row);
}

pub fn composing(ctx: &egui::Context) -> bool {
    crate::settings::shortcuts::composing(ctx)
}
