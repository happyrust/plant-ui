//! 功能区主图标使用 24 点坐标系，轮廓与辅助色跟随工作台主题。
use super::Tool;
use crate::style::{
    theme_tokens::Font,
    tokens::{Density, Tokens},
};
use egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

pub(super) fn paint(
    painter: &Painter,
    tool: Tool,
    glyph: &str,
    at: Pos2,
    d: Density,
    size: f32,
    t: &Tokens,
    enabled: bool,
    hot: bool,
) {
    use Tool::*;
    let scale = d.px(size) / 24.;
    let pos = |x: f32, y: f32| at + vec2(x - 12., y - 12.) * scale;
    let ink = if !enabled {
        t.text_muted
    } else if hot {
        t.accent_strong
    } else {
        t.text_primary
    };
    let blue = if enabled { t.accent } else { t.text_muted };
    let fill = if enabled { t.accent_bg } else { t.bg_header };
    let line = Stroke::new(1.7 * scale, ink);
    let accent = Stroke::new(1.8 * scale, blue);
    let path = |points: &[(f32, f32)], stroke| {
        painter.add(Shape::line(
            points.iter().map(|&(x, y)| pos(x, y)).collect(),
            stroke,
        ));
    };
    let box_at = |x, y, w, h, bg, stroke: Stroke| {
        painter.rect(
            Rect::from_min_size(pos(x, y), vec2(w, h) * scale),
            1.5,
            bg,
            stroke,
            StrokeKind::Inside,
        );
    };
    let cube = |x: f32, y: f32, w: f32| {
        let p = |a: f32, b: f32| pos(x + a * w, y + b * w);
        painter.add(Shape::convex_polygon(
            vec![
                p(0., -1.),
                p(0.88, -0.5),
                p(0.88, 0.5),
                p(0., 1.),
                p(-0.88, 0.5),
                p(-0.88, -0.5),
            ],
            fill,
            line,
        ));
        painter.add(Shape::line(
            vec![p(-0.88, -0.5), p(0., 0.), p(0.88, -0.5)],
            line,
        ));
        painter.line_segment([p(0., 0.), p(0., 1.)], accent);
    };
    match tool {
        Select => {
            painter.add(Shape::convex_polygon(
                vec![pos(4., 2.), pos(20., 13.), pos(10., 14.)],
                fill,
                Stroke::NONE,
            ));
            path(
                &[(4., 2.), (20., 13.), (13., 13.), (9., 19.), (4., 2.)],
                line,
            );
            path(&[(13., 13.), (19., 22.)], accent);
        }
        Focus | Isolate => {
            cube(12., 12., if tool == Focus { 6.2 } else { 9.8 });
            if tool == Focus {
                for x in [-1., 1.] {
                    for y in [-1., 1.] {
                        path(
                            &[
                                (12. + x * 5., 12. + y * 10.),
                                (12. + x * 10., 12. + y * 10.),
                                (12. + x * 10., 12. + y * 5.),
                            ],
                            accent,
                        );
                    }
                }
            }
        }
        Show | Hide | All | HideAll => {
            painter.add(Shape::convex_polygon(
                vec![
                    pos(1.5, 12.),
                    pos(5., 8.),
                    pos(8., 6.2),
                    pos(12., 5.5),
                    pos(16., 6.2),
                    pos(19., 8.),
                    pos(22.5, 12.),
                    pos(19., 16.),
                    pos(16., 17.8),
                    pos(12., 18.5),
                    pos(8., 17.8),
                    pos(5., 16.),
                ],
                fill,
                line,
            ));
            painter.circle(pos(12., 12.), 3.4 * scale, blue, line);
            if matches!(tool, Hide | HideAll) {
                path(&[(3., 2.), (21., 22.)], Stroke::new(4. * scale, t.bg_panel));
                path(&[(3., 2.), (21., 22.)], line);
            }
            if matches!(tool, All | HideAll) {
                path(&[(7., 3.), (12., 1.6), (17., 3.)], accent);
                path(&[(7., 21.), (12., 22.4), (17., 21.)], accent);
            }
        }
        Distance => {
            painter.add(Shape::convex_polygon(
                vec![pos(2., 16.), pos(16., 2.), pos(22., 8.), pos(8., 22.)],
                fill,
                line,
            ));
            for n in [5., 8., 11., 14.] {
                let h = if n == 8. || n == 14. { 3.5 } else { 2. };
                path(&[(n, 18. - n), (n + h, 18. - n + h)], accent);
            }
        }
        SupportCalculation => {
            box_at(3., 10., 18., 3., fill, line);
            for x in [6., 18.] {
                path(&[(x, 13.), (x, 21.)], line);
                path(&[(x-3., 21.), (x+3., 21.)], line);
                path(&[(x, 3.), (x, 8.)], accent);
            }
            path(&[(6., 5.), (18., 5.)], accent);
        }
        SpatialQuery => {
            box_at(2., 3., 15., 13., fill, line);
            painter.circle(pos(14., 13.), 5.4 * scale, t.bg_panel, accent);
            path(&[(18., 17.), (22., 21.)], line);
        }
        Dimensions => {
            box_at(4., 3., 16., 9., fill, line);
            for x in [3., 21.] {
                path(&[(x, 14.), (x, 22.)], line);
            }
            path(&[(3., 18.), (21., 18.)], accent);
            path(&[(7., 15.), (3., 18.), (7., 21.)], accent);
            path(&[(17., 15.), (21., 18.), (17., 21.)], accent);
        }
        Browse | Reveal => {
            path(&[(5., 6.), (5., 19.), (11., 19.)], line);
            path(&[(5., 11.), (11., 11.)], line);
            box_at(2., 1., 9., 6., fill, line);
            box_at(10., 8., 11., 6., fill, line);
            if tool == Browse {
                box_at(10., 16., 11., 6., fill, accent);
            } else {
                path(&[(10., 19.), (22., 19.)], accent);
                path(&[(18., 15.), (22., 19.), (18., 23.)], accent);
            }
        }
        Properties => {
            box_at(4., 2., 16., 20., fill, line);
            box_at(8., 1., 8., 5., t.bg_panel, accent);
            for y in [10., 14., 18.] {
                path(&[(8., y), (16., y)], accent);
            }
        }
        MorePanels => {
            for (x, y) in [(2., 2.), (14., 2.), (2., 14.)] {
                box_at(x, y, 8., 8., fill, line);
            }
            path(&[(18., 13.), (18., 23.)], accent);
            path(&[(13., 18.), (23., 18.)], accent);
        }
        Floating | Docked | Hybrid => {
            box_at(1., 3., 22., 18., Color32::TRANSPARENT, line);
            if tool == Floating {
                box_at(4., 6., 8., 10., fill, accent);
                box_at(13., 10., 7., 8., fill, accent);
            } else {
                box_at(16., 4., 6., 16., fill, accent);
                if tool == Docked {
                    box_at(2., 4., 6., 16., fill, accent);
                }
            }
        }
        Reset => {
            let points = (0..=28)
                .map(|i| {
                    let angle = -2.55 + i as f32 * 0.19;
                    pos(12. + 9. * angle.cos(), 12. + 9. * angle.sin())
                })
                .collect();
            painter.add(Shape::line(points, line));
            path(&[(3., 1.), (3., 8.), (10., 8.)], accent);
        }
        _ => {
            painter.text(
                at,
                Align2::CENTER_CENTER,
                glyph,
                Font::icon(d, size),
                if enabled && !hot { tool.ink(t) } else { blue },
            );
        }
    }
}
