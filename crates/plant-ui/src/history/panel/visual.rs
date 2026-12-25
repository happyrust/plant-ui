use super::*;
use crate::style::{theme_tokens::Font, tokens::Density};
use egui::{Align2, Rect, StrokeKind, pos2};
use egui_phosphor::regular as ph;

pub(super) fn density(s: &Studio) -> Density {
    s.inline.density.unwrap_or(Density::Standard)
}
pub(super) fn theme(ui: &Ui) -> Tokens {
    Tokens::of(ui.visuals().dark_mode).history()
}
pub(super) fn slot(r: Rect, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(r.min + vec2(x, y), vec2(w.max(0.), h.max(0.)))
}
pub(super) fn row(ui: &mut Ui, h: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width().max(1.), h), Sense::hover())
        .0
}
pub(super) fn text(
    ui: &Ui,
    rect: Rect,
    align: Align2,
    body: impl ToString,
    font: egui::FontId,
    ink: Color32,
) {
    if rect.width() < 2. || rect.height() < 2. || !ui.is_rect_visible(rect) {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(
        body.to_string().replace(['\n', '\r'], " "),
        font,
        ink,
    );
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let x = match align.x() {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - galley.size().x * 0.5,
        Align::Max => rect.right() - galley.size().x,
    };
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(rect))
        .galley(
            pos2(x, rect.center().y - galley.size().y * 0.5),
            galley,
            ink,
        );
}
// 字体的行框包含基线留白。对齐可见字形，避免图标在方形按钮中偏向一侧。
fn centered_origin(rect: Rect, ink: Rect) -> egui::Pos2 {
    rect.center() - ink.center().to_vec2()
}

fn centered_galley(ui: &Ui, rect: Rect, galley: std::sync::Arc<egui::Galley>, ink: Color32) {
    let bounds = galley.mesh_bounds;
    if bounds.is_positive() && rect.is_positive() {
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(rect))
            .galley(centered_origin(rect, bounds), galley, ink);
    }
}

pub(super) fn icon_sized(ui: &Ui, rect: Rect, glyph: &str, d: Density, size: f32, ink: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(glyph.to_owned(), Font::icon(d, size), ink);
    centered_galley(ui, rect, galley, ink);
}

pub(super) fn icon(ui: &Ui, rect: Rect, glyph: &str, d: Density, ink: Color32) {
    icon_sized(ui, rect, glyph, d, 16., ink);
}

fn caption_slots(rect: Rect, glyph: f32, gap: f32, caption: f32) -> (Rect, Rect) {
    let left = (rect.width() - glyph - gap - caption) * 0.5;
    (
        slot(rect, left, 0., glyph, rect.height()),
        slot(rect, left + glyph + gap, 0., caption, rect.height()),
    )
}

pub(super) fn icon_caption(
    ui: &Ui,
    rect: Rect,
    glyph: &str,
    label: &str,
    d: Density,
    ink: Color32,
) {
    let symbol = ui
        .painter()
        .layout_no_wrap(glyph.to_owned(), Font::icon(d, 16.), ink);
    let gap = d.px(6.);
    let glyph_width = symbol.mesh_bounds.width().max(0.);
    let max_width = rect.width() - glyph_width - gap - 6.;
    if max_width < d.px(12.) || label.is_empty() {
        centered_galley(ui, rect, symbol, ink);
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), Font::strong(d), ink);
    job.wrap.max_rows = 1;
    job.wrap.max_width = max_width;
    job.wrap.break_anywhere = true;
    let caption = ui.painter().layout_job(job);
    let (a, b) = caption_slots(rect, glyph_width, gap, caption.mesh_bounds.width().max(0.));
    // 留出像素取整余量，裁剪仍限制在原按钮范围内。
    centered_galley(ui, a.expand(1.).intersect(rect), symbol, ink);
    centered_galley(ui, b.expand(1.).intersect(rect), caption, ink);
}

pub(super) fn rule(ui: &Ui, rect: Rect, t: Tokens) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1., t.border),
    );
}
pub(super) fn hit(
    ui: &Ui,
    r: Rect,
    name: impl std::hash::Hash + std::fmt::Debug,
) -> egui::Response {
    ui.interact(r, ui.scope_id().with(name), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}
pub(super) fn tool(
    ui: &Ui,
    s: &mut Studio,
    r: Rect,
    key: &str,
    glyph: &str,
    title: &str,
    active: bool,
) -> bool {
    let t = theme(ui);
    let d = density(s);
    let response = hit(ui, r, key).on_hover_text(title);
    s.inline.mark(key, r);
    if response.hovered() || active || response.has_focus() {
        ui.painter()
            .rect_filled(r, 5., if active { t.accent_bg } else { t.bg_hover });
    }
    let ink = if active { t.accent } else { t.text_secondary };
    if r.width() >= 77. {
        icon_caption(ui, r, glyph, title, d, ink);
    } else {
        icon(ui, r, glyph, d, ink);
    }
    response.clicked()
}
pub(super) fn section(
    ui: &Ui,
    r: Rect,
    active: bool,
    caption: impl ToString,
    d: Density,
) -> egui::Response {
    let t = theme(ui);
    let label = caption.to_string();
    let response = hit(ui, r, &label);
    if response.hovered() {
        ui.painter().rect_filled(r, 3., t.bg_hover);
    }
    text(
        ui,
        r,
        Align2::CENTER_CENTER,
        label,
        if active {
            Font::title(d)
        } else {
            Font::label(d)
        },
        if active { t.accent } else { t.text_primary },
    );
    if active {
        ui.painter()
            .hline(r.x_range(), r.bottom() - 1., Stroke::new(2., t.accent));
    }
    response
}
pub(super) fn card(ui: &Ui, r: Rect, t: Tokens, round: u8) {
    ui.painter()
        .add(t.room_shadow().as_shape(r, egui::CornerRadius::same(round)));
    ui.painter().rect(
        r,
        round,
        t.bg_panel,
        Stroke::new(1., t.border_strong),
        StrokeKind::Inside,
    );
}
pub(crate) fn ribbon(ui: &mut Ui, r: Rect, s: &mut Studio) -> Vec<Action> {
    let t = theme(ui);
    let d = density(s);
    let mut actions = vec![];
    let narrow = r.width() < 1000.;
    if r.height() < 44. {
        return actions;
    }
    let bounds = Rect::from_min_max(
        pos2(
            r.left()
                + if r.width() < 680. {
                    d.px(44.)
                } else {
                    d.px(99.)
                },
            r.top(),
        ),
        r.max,
    );
    ui.painter().rect_filled(bounds, 0., t.bg_panel);
    rule(ui, bounds, t);
    let exit = slot(r, r.width() - 132., (r.height() - 32.) * 0.5, 116., 32.);
    let close = hit(ui, exit, "exit-history").on_hover_text("退出历史回放  Esc");
    ui.painter().rect(
        exit,
        5.,
        if close.hovered() {
            t.accent_bg
        } else {
            t.bg_panel
        },
        Stroke::new(1., t.border),
        StrokeKind::Inside,
    );
    icon_caption(ui, exit, ph::DOOR_OPEN, "退出回放", d, t.text_primary);
    if close.clicked() {
        actions.push(Action::Close);
    }
    let mut right = exit.left() - 12.;
    if r.width() >= 930. {
        let lock = Rect::from_min_size(pos2(right - 188., exit.top()), vec2(188., 32.));
        ui.painter().rect_filled(lock, 5., t.bg_header);
        icon_caption(
            ui,
            lock,
            ph::LOCK_SIMPLE,
            "历史回放期间只读",
            d,
            t.text_secondary,
        );
        right = lock.left() - 10.;
    }
    let mut x = bounds.left() + 9.;
    let space = right - x;
    for (key, glyph, title, w, limit) in [
        ("select", ph::CURSOR, "选择", 64., 710.),
        ("focus", ph::CROSSHAIR_SIMPLE, "定位", 64., 390.),
        ("reveal", ph::TREE_STRUCTURE, "在树中显示", 90., 800.),
        ("pan", ph::HAND, "平移", 64., 920.),
        ("fit", ph::CORNERS_OUT, "适合窗口", 78., 510.),
        ("projection", ph::CUBE, "投影", 64., 990.),
        ("highlight", ph::EYE, "高亮变化", 86., 640.),
        ("saves", ph::LIST, "保存记录", 84., 540.),
        ("tree", ph::TREE_STRUCTURE, HISTORY_TREE_TITLE, 90., 0.),
        ("history", ph::CLOCK_COUNTER_CLOCKWISE, "版本历史", 86., 0.),
        ("reset", ph::ARROW_COUNTER_CLOCKWISE, "复位", 78., 305.),
    ] {
        if space < limit || x + w > right {
            continue;
        }
        let rect = Rect::from_min_max(pos2(x, r.top() + 4.), pos2(x + w, r.bottom() - 5.));
        let active = match key {
            "select" => !s.inline.pan,
            "pan" => s.inline.pan,
            "history" => {
                !s.inline.panel_closed && !s.presentation.full && !narrow
                    || s.inline.drawer == Some(Side::B)
            }
            _ => false,
        };
        let enabled = !matches!(key, "focus" | "reveal") || s.view.selected.is_some();
        let response = hit(ui, rect, ("history-ribbon", key));
        if active || enabled && response.hovered() {
            ui.painter().rect_filled(rect, 5., t.accent_bg);
        }
        let ink = if active {
            t.accent
        } else if enabled {
            t.text_primary
        } else {
            t.text_muted
        };
        icon_sized(
            ui,
            slot(rect, 0., 0., w, rect.height() - 24.),
            glyph,
            d,
            19.,
            ink,
        );
        text(
            ui,
            slot(rect, 0., rect.height() - 24., w, 23.),
            Align2::CENTER_CENTER,
            title,
            Font::strong(d),
            ink,
        );
        if enabled && response.clicked() {
            match key {
                "select" => s.inline.pan = false,
                "pan" => s.inline.pan = true,
                "focus" => s.view.controls.focus = s.view.selected,
                "reveal" => {
                    s.presentation.full = false;
                    s.inline.tree_closed = false;
                    if narrow {
                        s.inline.drawer = Some(Side::A);
                    }
                    if let Some(id) = s.view.selected {
                        s.follow_change(id);
                    }
                }
                "fit" => s.view.controls.fit = true,
                "projection" => s.view.controls.toggle_projection = true,
                "highlight" => s.view.hide_changes = !s.view.hide_changes,
                "saves" => {
                    s.tab = Tab::Saves;
                    s.inline.scroll_save = true;
                    s.presentation.full = false;
                    s.inline.panel_closed = false;
                    if narrow {
                        s.inline.drawer = Some(Side::B);
                    }
                }
                "tree" => super::inline::toggle(s, narrow, Side::A),
                "history" => super::inline::toggle(s, narrow, Side::B),
                "reset" => {
                    s.view.controls.fit = true;
                    s.view.controls.direction = Some([0.65, 0.48]);
                }
                _ => {}
            }
        }
        x += w + 2.;
        if matches!(key, "reveal" | "highlight" | "saves") {
            ui.painter().vline(
                x + 3.,
                rect.top() + 5.0..=rect.bottom() - 5.,
                Stroke::new(1., t.border),
            );
            x += 8.;
        }
    }
    actions
}
pub(crate) fn footer(ui: &Ui, r: Rect, s: &Studio, online: bool) {
    let t = theme(ui);
    let d = density(s);
    ui.painter().rect_filled(r, 0., t.bg_panel);
    ui.painter()
        .hline(r.x_range(), r.top(), Stroke::new(1., t.border));
    ui.painter().circle_filled(
        pos2(r.left() + 14., r.center().y),
        3.5,
        if online { t.success } else { t.warn },
    );
    text(
        ui,
        slot(r, 24., 0., 61., r.height()),
        Align2::LEFT_CENTER,
        if online { "已连接" } else { "未连接" },
        Font::meta(d),
        t.text_secondary,
    );
    text(
        ui,
        slot(r, 89., 0., 68., r.height()),
        Align2::LEFT_CENTER,
        "历史只读",
        Font::meta_strong(d),
        t.text_primary,
    );
    let selected = s
        .view
        .selected
        .map_or_else(|| "未选中".to_owned(), |id| format!("已选中 {id}"));
    text(
        ui,
        slot(r, 165., 0., (r.width() - 172.).min(192.), r.height()),
        Align2::LEFT_CENTER,
        selected,
        Font::meta(d),
        t.text_secondary,
    );
    if r.width() > 690. {
        text(
            ui,
            slot(r, 358., 0., 182., r.height()),
            Align2::LEFT_CENTER,
            "保存时间  ·  UTC",
            Font::meta(d),
            t.text_muted,
        );
        text(
            ui,
            slot(r, r.width() - 336., 0., 320., r.height()),
            Align2::RIGHT_CENTER,
            format!(
                "{}       单位 mm       {}",
                if s.view.orthographic {
                    "正交投影"
                } else {
                    "透视投影"
                },
                s.pos.root
            ),
            Font::meta(d),
            t.text_secondary,
        );
    }
}

#[cfg(test)]
mod alignment_tests {
    use super::*;

    #[test]
    fn glyph_bearings_do_not_shift_the_button_content() {
        let button = Rect::from_min_size(pos2(60.5, 111.), vec2(36., 36.));
        for offset in [vec2(0., 0.), vec2(-2., 4.5), vec2(3., -1.)] {
            let mesh = Rect::from_min_size(offset.to_pos2(), vec2(13., 17.));
            let placed = mesh.translate(centered_origin(button, mesh).to_vec2());
            assert_eq!(placed.center(), button.center());
        }
    }

    #[test]
    fn short_and_long_button_captions_keep_equal_outer_padding() {
        for (width, caption) in [(84., 48.), (116., 54.), (163., 64.), (164.5, 51.)] {
            let button = Rect::from_min_size(pos2(31., 13.), vec2(width, 32.));
            let (symbol, label) = caption_slots(button, 14., 6., caption);
            assert_eq!(label.left() - symbol.right(), 6.);
            assert_eq!(
                symbol.left() - button.left(),
                button.right() - label.right()
            );
            assert_eq!(symbol.center().y, label.center().y);
            assert!(button.contains_rect(symbol.union(label)));
        }
    }
}
