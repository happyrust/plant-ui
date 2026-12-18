//! 新工作台的模型行。绘制和点击共用同一组边界，滚动区只需提供行高。
use egui::{Align2, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use egui_phosphor::regular as ph;

use crate::style::{
    theme_tokens::Font,
    tokens::{Density, Tokens},
    widgets::{RowTag, TreeRowOut},
};
use crate::vm::{RowVisibility, TreeRowVm};

pub(super) fn height(d: Density) -> f32 {
    if d == Density::Compact {
        d.row_h()
    } else {
        d.px(32.)
    }
}

struct Regions {
    caret: Rect,
    icon: Rect,
    name: Rect,
    eye: Option<Rect>,
}

impl Regions {
    fn new(rect: Rect, d: Density, depth: u16, live: bool) -> Self {
        let right = rect.right();
        let eye = live.then(|| {
            Rect::from_x_y_ranges((right - d.px(32.)).max(rect.left())..=right, rect.y_range())
        });
        let end = eye.map_or(right - d.px(8.), |r| r.left());
        let limit = (end - rect.left() - d.px(120.)).max(0.);
        let indent = (d.px(6.) + f32::from(depth) * d.px(15.)).min(limit);
        let left = rect.left() + indent;
        let caret_end = (left + d.px(22.)).min(end);
        let icon_end = (caret_end + d.px(20.))
            .min(end - d.px(64.) - d.px(2.))
            .max(caret_end);
        Self {
            caret: Rect::from_x_y_ranges(left..=caret_end, rect.y_range()),
            icon: Rect::from_x_y_ranges(caret_end..=icon_end, rect.y_range()),
            name: Rect::from_x_y_ranges((icon_end + d.px(2.)).min(end)..=end, rect.y_range()),
            eye,
        }
    }
}

pub(super) fn name_start(rect: Rect, d: Density, depth: u16, live: bool) -> f32 {
    Regions::new(rect, d, depth, live).name.left()
}

fn visibility(ui: &Ui, t: &Tokens, d: Density, row: &TreeRowVm, rect: Rect, response: &Response) {
    let hover = response.hover_pos().is_some_and(|p| rect.contains(p));
    let ink = if hover {
        t.accent
    } else if row.visibility == RowVisibility::Shown {
        t.text_secondary
    } else {
        t.text_muted
    };
    let glyph = if row.visibility_unknown {
        ph::QUESTION
    } else {
        match row.visibility {
            RowVisibility::Hidden => ph::EYE_SLASH,
            RowVisibility::Shown => ph::EYE,
            RowVisibility::Partial => ph::EYE_CLOSED,
            RowVisibility::Unloaded => {
                let center = rect.center() - vec2(d.px(2.), 0.);
                ui.painter()
                    .text(center, Align2::CENTER_CENTER, ph::EYE, Font::title(d), ink);
                let badge = center + vec2(d.px(7.), d.px(5.));
                let r = d.px(3.);
                ui.painter().circle_filled(badge, r + 1., t.bg_panel);
                for v in [vec2(r, 0.), vec2(0., r)] {
                    ui.painter()
                        .line_segment([badge - v, badge + v], Stroke::new(1.5, t.accent));
                }
                return;
            }
        }
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        Font::title(d),
        ink,
    );
}

fn tag(ui: &Ui, t: &Tokens, d: Density, name: &mut Rect, tag: RowTag<'_>) {
    let (fg, bg) = t.status(tag.tone);
    let room = name.width() - d.px(46.);
    let full = tag.icon.map_or_else(
        || tag.text.to_owned(),
        |icon| format!("{icon} {}", tag.text),
    );
    let layout = |text| ui.painter().layout_no_wrap(text, Font::meta(d), fg);
    let mut galley = layout(full);
    let pad = d.px(5.);
    if galley.size().x + 2. * pad > room {
        let Some(icon) = tag.icon else { return };
        galley = layout(icon.into());
    }
    let w = galley.size().x + 2. * pad;
    if w > room {
        return;
    }
    let r = Rect::from_center_size(name.right_center() - vec2(w / 2., 0.), vec2(w, d.px(19.)));
    ui.painter().rect_filled(r, 4., bg);
    ui.painter()
        .galley(r.center() - galley.size() / 2., galley, fg);
    name.max.x = r.left() - d.px(4.);
}

pub(super) struct Row<'a> {
    pub data: &'a TreeRowVm,
    pub tags: &'a [RowTag<'a>],
    pub selected: bool,
    pub primary: bool,
    pub live: bool,
    pub issue: Option<crate::vm::DisplayIssue>,
}

pub(super) fn show(ui: &mut Ui, t: &Tokens, d: Density, item: Row<'_>) -> TreeRowOut {
    let row = item.data;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height(d)), Sense::click());
    let Regions {
        caret,
        icon,
        mut name,
        eye,
    } = Regions::new(rect, d, row.depth, item.live);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if item.selected || response.hovered() {
            p.rect_filled(
                rect,
                0.,
                if item.selected {
                    t.accent_bg
                } else {
                    t.bg_hover
                },
            );
        }
        if item.primary {
            let marker = Rect::from_min_size(rect.min, vec2(d.px(3.), rect.height()));
            p.rect_filled(marker, 0., t.accent);
        }
        if response.has_focus() {
            p.rect_stroke(rect, 0., Stroke::new(1., t.accent), StrokeKind::Inside);
        }
        if let Some(open) = row.expandable {
            p.text(
                caret.center(),
                Align2::CENTER_CENTER,
                if open {
                    ph::CARET_DOWN
                } else {
                    ph::CARET_RIGHT
                },
                Font::body(d),
                t.text_secondary,
            );
        }
        let (glyph, ink) = if row.loading {
            (ph::SPINNER, t.accent)
        } else if row.load_failed {
            (ph::WARNING, t.danger)
        } else {
            (
                super::super::noun_icon(&row.noun),
                if item.selected {
                    t.accent
                } else {
                    t.text_secondary
                },
            )
        };
        p.text(
            icon.center(),
            Align2::CENTER_CENTER,
            glyph,
            Font::title(d),
            ink,
        );
        if let Some(eye) = eye {
            visibility(ui, t, d, row, eye, &response);
        }
        for &badge in item.tags.iter().rev() {
            tag(ui, t, d, &mut name, badge);
        }
        let meta = if row.loading {
            "加载中…"
        } else if let Some(issue) = item.issue {
            issue.short()
        } else if row.load_failed {
            "加载失败"
        } else if row.visibility_unknown
            || (item.selected && row.visibility == RowVisibility::Unloaded)
        {
            "未加载"
        } else if row.name.starts_with(&format!("{} ", row.noun)) {
            ""
        } else {
            &row.noun
        };
        if !meta.is_empty() {
            let color = if row.load_failed
                || item
                    .issue
                    .is_some_and(|v| v != crate::vm::DisplayIssue::Empty)
            {
                t.danger
            } else if item.selected {
                t.accent
            } else {
                t.text_secondary
            };
            let g = p.layout_no_wrap(meta.into(), Font::meta(d), color);
            let w = g.size().x + d.px(6.);
            if name.width() >= w + d.px(52.) {
                p.galley(
                    pos2(name.left(), name.center().y - g.size().y / 2.),
                    g,
                    color,
                );
                name.min.x += w;
            }
        }
        let (font, color) = if item.selected {
            (Font::strong(d), t.accent_strong)
        } else if item.live && row.visibility == RowVisibility::Hidden {
            (Font::label(d), t.text_muted)
        } else {
            (Font::label(d), t.text_primary)
        };
        if name.is_positive() {
            let mut job = egui::text::LayoutJob::simple_singleline(row.name.clone(), font, color);
            job.wrap.max_width = name.width();
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let g = p.layout_job(job);
            p.with_clip_rect(name).galley(
                pos2(name.left(), name.center().y - g.size().y / 2.),
                g,
                color,
            );
        }
    }
    TreeRowOut {
        response,
        caret_rect: row.expandable.map(|_| caret),
        eye_rect: eye,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_rows_keep_control_targets_separate_at_all_densities() {
        for d in Density::ALL {
            for width in [160., 240., 272., 640.] {
                let rect = Rect::from_min_size(pos2(15., 24.), vec2(width, height(d)));
                let regions = Regions::new(rect, d, u16::MAX, true);
                let eye = regions.eye.unwrap();
                assert!(regions.name.width() >= d.px(64.));
                assert!(regions.caret.right() < regions.name.left());
                assert!(regions.name.right() <= eye.left());
                assert!(rect.contains_rect(eye));
                let offline = Regions::new(rect, d, u16::MAX, false);
                assert!(offline.eye.is_none());
            }
        }
        assert_eq!(height(Density::Standard), 32.);
        assert!(height(Density::Compact) < height(Density::Standard));
    }
}
