//! Logical coordinates 360 × 192; the same hit regions serve dock and enlarged view.
use super::*;
use egui::{Align2, Painter, Sense, Shape};

struct Diagram<'a> {
    painter: Painter,
    rect: Rect,
    scale: f32,
    t: &'a Tokens,
    group: Option<&'a SupportGroup>,
    selected: Option<usize>,
}

impl Diagram<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        self.rect.min + vec2(x, y) * self.scale
    }
    fn line(&self, a: [f32; 2], b: [f32; 2], color: Color32, width: f32) {
        self.painter.line_segment(
            [self.pt(a[0], a[1]), self.pt(b[0], b[1])],
            Stroke::new((width * self.scale).max(1.), color),
        );
    }
    fn shape(&self, points: &[[f32; 2]], color: Color32) {
        self.painter.add(Shape::convex_polygon(
            points.iter().map(|p| self.pt(p[0], p[1])).collect(),
            color,
            Stroke::new(self.scale, self.t.border_strong),
        ));
    }
    fn beam(&self, x: f32, y: f32, w: f32, h: f32, z: f32, col: Color32) {
        let dark = col.gamma_multiply(0.75);
        self.shape(
            &[
                [x, y],
                [x + z, y - z * 0.5],
                [x + w + z, y - z * 0.5],
                [x + w, y],
            ],
            col.lerp_to_gamma(self.t.bg_elevated, 0.35),
        );
        self.shape(
            &[
                [x + w, y],
                [x + w + z, y - z * 0.5],
                [x + w + z, y + h - z * 0.5],
                [x + w, y + h],
            ],
            dark,
        );
        self.shape(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]], col);
    }
    fn text(&self, x: f32, y: f32, text: &str, color: Color32) {
        self.painter.text(
            self.pt(x, y),
            Align2::CENTER_CENTER,
            text,
            Font::annotation((12. * self.scale).clamp(10., 22.)),
            color,
        );
    }
    fn dot(&self, x: f32, y: f32, color: Color32) {
        self.painter.circle(
            self.pt(x, y),
            4.2 * self.scale,
            color,
            Stroke::new(1.5 * self.scale, self.t.bg_elevated),
        );
    }
    fn part(&self, i: usize) -> Option<&SupportPart> {
        self.group?.parts.get(i)
    }
    fn axis(&self, i: usize, a: [f32; 2], b: [f32; 2]) {
        let part = self.part(i);
        let color = part.map_or(self.t.text_secondary, |p| ink(self.t, p));
        let width = if self.selected == Some(i) { 3.3 } else { 1.8 };
        let (start, end) = (self.pt(a[0], a[1]), self.pt(b[0], b[1]));
        let v = end - start;
        if part.is_some_and(|p| p.pending || p.value.is_none()) {
            self.painter.extend(Shape::dashed_line(
                &[start, end],
                Stroke::new(width * self.scale, color),
                5. * self.scale,
                3. * self.scale,
            ));
        } else {
            self.line(a, b, color, width)
        }
        if part.is_some_and(|p| p.value.is_none()) {
            return;
        }
        let tip = v.normalized() * 6. * self.scale;
        for sign in [-1., 1.] {
            self.painter.line_segment(
                [end, end - tip + tip.rot90() * sign * 0.56],
                Stroke::new(1.8 * self.scale, color),
            );
        }
        self.dot(a[0], a[1], color);
    }
    fn tag(&self, ui: &mut Ui, i: usize, x: f32, y: f32, width: f32, name: &str) -> Option<usize> {
        let p = self.part(i);
        let bounds = Rect::from_center_size(self.pt(x, y), vec2(width, 34.) * self.scale);
        let color = p.map_or(self.t.text_secondary, |p| ink(self.t, p));
        let active = self.selected == Some(i) && p.is_some();
        let response = ui.interact(
            bounds,
            ui.scope_id().with(("guide", i)),
            if p.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, p.is_some(), format!("图解 · {name}"))
        });
        self.painter.rect_filled(
            bounds,
            4.,
            if active || response.hovered() {
                self.t.accent_bg
            } else {
                self.t.bg_elevated
            },
        );
        self.painter.rect_stroke(
            bounds,
            4.,
            Stroke::new(
                if active || response.has_focus() {
                    2.
                } else {
                    1.
                },
                color,
            ),
            egui::StrokeKind::Inside,
        );
        if let Some(p) = p {
            let prefix = if p.value.is_none() {
                ""
            } else if p.pending {
                "!"
            } else {
                "✓"
            };
            self.text(x, y - 7.5, &format!("{prefix} {}", p.label), color);
            let val = if p.value.is_none() {
                if matches!(self.group.map(|g| &g.kind), Some(SupportKind::Span { .. })) {
                    "无邻架".to_owned()
                } else {
                    "未命中".to_owned()
                }
            } else {
                p.reading()
            };
            let fs = (12. * self.scale)
                .min((bounds.width() - 6.) / (0.64 * val.len() as f32))
                .clamp(8., 23.);
            self.painter.text(
                self.pt(x, y + 7.5),
                Align2::CENTER_CENTER,
                val,
                if p.value.is_none() {
                    Font::annotation(fs)
                } else {
                    {
                        let mut face = Font::mono_meta(Density::Standard);
                        face.size = fs;
                        face
                    }
                },
                color,
            );
            let clicked = response
                .on_hover_text(format!("{} · {}\n{}", p.label, p.status(), p.reason))
                .clicked();
            if clicked {
                return Some(i);
            }
        } else {
            self.text(x, y, name, color);
        }
        None
    }
}

pub(super) fn paint(
    ui: &mut Ui,
    t: &Tokens,
    q: &Query,
    group: Option<&SupportGroup>,
    selected: Option<usize>,
    large: bool,
) -> Option<usize> {
    let width = ui.available_width().max(1.);
    let scale = width / 360.;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 192. * scale), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let d = Diagram {
        painter: ui.painter_at(rect),
        rect,
        scale,
        t,
        group,
        selected,
    };
    d.painter.rect_filled(rect, 6., t.bg_input);
    let steel = t.text_muted;
    let blue = t.accent;
    let ink = t.text_primary;
    let faint = t.border_strong;
    let mut tags = Vec::new();
    match (q.operation, q.s2) {
        (0, false) => {
            let fallback = matches!(
                group.map(|g| &g.kind),
                Some(SupportKind::Anchor { fallback: true, .. })
            );
            d.beam(62., 165., 68., 8., 17., steel);
            d.beam(86., 35., 19., 127., 12., blue);
            for y in [65., 124.] {
                d.beam(105., y, 112., 12., 10., blue);
                if !fallback {
                    d.painter.add(Shape::ellipse_filled(
                        d.pt(216., y - 5.),
                        vec2(22., 8.) * scale,
                        steel,
                    ));
                    d.painter.add(Shape::ellipse_stroke(
                        d.pt(216., y - 5.),
                        vec2(22., 8.) * scale,
                        Stroke::new(1.5 * scale, ink),
                    ));
                }
            }
            let y = if fallback { 65. } else { 60. };
            d.line([216., y], [254., 38.], ink, 1.);
            d.dot(216., y, blue);
            d.text(
                206.,
                92.,
                if fallback {
                    "横臂自由端 · 替代"
                } else {
                    "最高圆板中心"
                },
                ink,
            );
            d.line([34., 154.], [34., 47.], faint, 1.4);
            d.text(34., 34., "Z ↑", ink);
            tags.push((0, 290., 29., 110., "中心标高 Z"));
        }
        (0, true) => {
            d.beam(16., 161., 258., 8., 23., steel);
            d.beam(299., 33., 13., 122., 22., steel);
            d.beam(135., 23., 22., 65., 12., blue);
            d.beam(117., 24., 59., 8., 14., blue);
            d.text(202., 22., "方钢", blue);
            d.text(318., 20., "墙面", ink);
            d.text(254., 181., "楼板", ink);
            d.axis(0, [151., 91.], [52., 139.]);
            d.axis(1, [151., 91.], [298., 91.]);
            d.axis(2, [151., 91.], [151., 158.]);
            d.dot(151., 91., blue);
            d.text(97., 81., "起端", blue);
            tags.extend([
                (0, 54., 52., 91., "X 轴"),
                (1, 244., 61., 91., "Y 轴"),
                (2, 216., 131., 91., "Z 轴"),
            ]);
            if d.part(3).is_some() {
                tags.push((3, 61., 161., 100., "标高 Z"));
            }
        }
        (1, _) => {
            let near = d.part(0).and_then(|p| p.value).is_some_and(|v| v > 1e-5);
            d.beam(20., 143., 181., 25., 43., steel);
            d.beam(45., 130., 151., 10., 37., t.accent_bg);
            d.beam(97., 43., 35., if near { 60. } else { 77. }, 22., blue);
            d.text(115., 25., "支架型钢", blue);
            d.text(112., 155., "土建结构", t.bg_panel);
            d.text(180., 111., "埋板", ink);
            d.line([134., 120.], [244., 66.], ink, 1.);
            if !matches!(
                group.map(|g| &g.kind),
                Some(SupportKind::Plate { contact: None, .. })
            ) {
                d.dot(134., 120., if near { t.warn } else { blue });
            }
            tags.push((0, 275., 44., 120., "板面间隙"));
            d.beam(264., 88., 22., 27., 5., steel);
            d.beam(249., 125., 49., 5., 7., steel);
            d.line([302., 115.], [302., 125.], t.warn, 2.);
            d.text(293., 156., "间隙 ≠ 接触", t.warn);
        }
        (2, _) => {
            d.beam(128., 65., 103., 8., 46., steel);
            d.beam(29., 152., 51., 7., 11., steel);
            d.beam(48., 110., 16., 42., 8., blue);
            d.text(60., 89., "A 生根点", blue);
            d.text(202., 21., "B 板中心", ink);
            d.axis(0, [58., 109.], [159., 109.]);
            d.axis(1, [159., 109.], [217., 82.]);
            d.axis(2, [217., 82.], [217., 51.]);
            d.dot(58., 109., blue);
            d.dot(217., 51., ink);
            tags.extend([
                (0, 121., 147., 100., "ΔX"),
                (1, 275., 118., 100., "ΔY"),
                (2, 295., 49., 100., "ΔZ"),
            ]);
            d.text(192., 180., "B − A  ·  按世界轴分解", ink);
        }
        (3, _) => {
            d.beam(15., 88., 139., 30., 10., steel);
            d.line([10., 101.], [174., 101.], ink, 1.2);
            d.beam(58., 63., 15., 68., 9., blue);
            d.dot(70., 93., blue);
            d.axis(0, [70., 93.], [70., 101.]);
            d.line([70., 85.], [85., 53.], blue, 1.3);
            d.text(86., 145., "夹点与管轴", ink);
            d.text(86., 164., "侧视", t.text_secondary);
            let center = d.pt(264., 94.);
            d.painter.circle(
                center,
                29. * scale,
                t.bg_elevated,
                Stroke::new(5. * scale, steel),
            );
            d.painter
                .circle_stroke(center, 40. * scale, Stroke::new(5. * scale, blue));
            d.axis(1, [235., 94.], [293., 94.]);
            d.line([224., 141.], [304., 141.], blue, 1.);
            d.line([224., 96.], [224., 147.], blue, 1.);
            d.line([304., 96.], [304., 147.], blue, 1.);
            d.text(188., 111., "截面", ink);
            tags.extend([
                (0, 82., 31., 121., "轴线偏差"),
                (1, 264., 28., 116., "管外径"),
                (2, 264., 168., 116., "夹具开口"),
            ]);
        }
        _ => {
            for k in 0..16 {
                let x = 20. + k as f32 * 19.;
                d.beam(x, 105., 5., 5., 26., steel);
            }
            d.beam(34., 90., 297., 9., 5., steel);
            d.beam(12., 106., 297., 10., 5., steel);
            for (i, x) in [(0, 47.), (2, 155.), (1, 296.)] {
                let main = i == 2;
                let col = if main { blue } else { steel };
                if !main && d.part(i).is_some_and(|p| p.value.is_none()) {
                    d.text(x, 144., "无邻架", t.text_secondary);
                    continue;
                }
                d.beam(x - 9., 119., 11., 31., 8., col);
                d.beam(x - 21., 150., 30., 5., 12., col);
                d.line([x, 57.], [x, 110.], faint, 1.);
                d.dot(x, 106., col);
            }
            if d.part(0).is_none_or(|p| p.value.is_some()) {
                d.axis(0, [155., 58.], [47., 58.]);
            }
            if d.part(1).is_none_or(|p| p.value.is_some()) {
                d.axis(1, [155., 58.], [296., 58.]);
            }
            d.text(48., 174., "← Head", ink);
            d.text(155., 174., "当前支架", blue);
            d.text(297., 174., "Tail →", ink);
            tags.extend([
                (0, 100., 28., 111., "左侧跨度"),
                (1, 229., 28., 112., "右侧跨度"),
            ]);
        }
    }
    let mut hit = None;
    ui.push_id(("support-tags", large), |ui| {
        for (i, x, y, w, label) in tags {
            if let Some(j) = d.tag(ui, i, x, y, w, label) {
                hit = Some(j)
            }
        }
    });
    hit
}
