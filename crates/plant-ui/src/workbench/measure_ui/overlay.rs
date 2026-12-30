use super::*;
use crate::measurement::snap::Candidate;
use egui::{Color32, Painter};
use glam::DVec3 as V;
struct Overlay<'a> {
    painter: Painter,
    rect: Rect,
    uv: Rect,
    vm: &'a WorkbenchVm,
    t: &'a Tokens,
    d: Density,
    avoid: &'a [Rect],
    labels: &'a mut Vec<Rect>,
    hits: Vec<(Rect, u64)>,
}
impl Overlay<'_> {
    fn pos(&self, p: P) -> Option<Pos2> {
        screen(self.vm, self.rect, self.uv, p)
    }
    fn segment(&self, a: Pos2, b: Pos2, color: Color32, width: f32) {
        self.painter.line_segment(
            [a, b],
            Stroke::new(
                self.d.px(width + 1.7),
                self.t.bg_elevated.gamma_multiply(0.78),
            ),
        );
        self.painter
            .line_segment([a, b], Stroke::new(self.d.px(width), color));
    }
    fn line(&self, a: P, b: P, color: Color32) {
        if let (Some(a), Some(b)) = (self.pos(a), self.pos(b)) {
            self.segment(a, b, color, 1.6)
        }
    }
    fn dot(&self, p: P, c: Color32) {
        if let Some(at) = self.pos(p) {
            self.painter.circle(
                at,
                self.d.px(4.),
                self.t.bg_elevated,
                Stroke::new(self.d.px(2.), c),
            );
        }
    }
    fn text(&mut self, at: Pos2, text: String, color: Color32, id: u64) {
        let font = Font::meta_strong(self.d);
        let galley = self.painter.layout_no_wrap(text, font, color);
        let size = galley.size() + vec2(self.d.px(12.), self.d.px(6.));
        for off in [-1., 1., -2., 2., -3., 3.] {
            let mid = at + vec2(0., off * (size.y + 4.));
            let bounds = Rect::from_center_size(mid, size);
            if !self.rect.shrink(2.).contains_rect(bounds)
                || self
                    .avoid
                    .iter()
                    .chain(self.labels.iter())
                    .any(|r| r.is_positive() && r.expand(2.).intersects(bounds))
            {
                continue;
            }
            self.painter
                .line_segment([at, bounds.clamp(at)], Stroke::new(1., color));
            self.painter.rect_filled(bounds, 4., self.t.bg_elevated);
            self.painter.rect_stroke(
                bounds,
                4.,
                Stroke::new(1., color.gamma_multiply(0.8)),
                egui::StrokeKind::Inside,
            );
            self.painter
                .galley(mid - galley.size() * 0.5, galley, color);
            self.labels.push(bounds);
            if id != 0 {
                self.hits.push((bounds, id))
            }
            break;
        }
    }
    /// Only draw positions the service actually supplied. In particular a
    /// centroid is not a contact, and a segment length is not a pipe diameter.
    fn support_marks(&mut self, s: &Session) -> Vec<(Rect, usize)> {
        let sel = s.support_selection;
        let palette = Tokens::of(self.t.dark);
        let mut hits = Vec::new();
        let Some(g) = s.support_group() else {
            return hits;
        };
        for (i, p) in g.parts.iter().enumerate() {
            if matches!(&g.kind, SupportKind::Clamp { .. }) && i > 0 {
                if sel.part == Some(i)
                    && let Some([a, b]) = p.points
                    && let Some(row) = p.row.and_then(|n| s.preview.get(n))
                    && !row.hidden
                    && row.visible(&self.vm.room_range.scene)
                {
                    self.line(a, b, palette.accent);
                    self.dot(a, palette.accent);
                    self.dot(b, palette.accent);
                }
                continue;
            }
            let Some(row) = p.row.and_then(|n| s.preview.get(n)) else {
                continue;
            };
            if row.hidden || !row.visible(&self.vm.room_range.scene) {
                continue;
            }
            let Some([a, b]) = p.points else {
                continue;
            };
            let selected = sel.part == Some(i);
            let color = if p.pending {
                palette.warn
            } else {
                palette.success
            };
            let weight = if selected { 3. } else { 1.6 };
            self.dot(a, color);
            if a != b {
                self.dot(b, color);
                if let (Some(x), Some(y)) = (self.pos(a), self.pos(b)) {
                    if p.pending
                        && x.is_finite()
                        && y.is_finite()
                        && x.distance(y) < 4. * self.rect.size().length()
                    {
                        self.painter.extend(egui::Shape::dashed_line(
                            &[x, y],
                            Stroke::new(self.d.px(weight), color),
                            self.d.px(7.),
                            self.d.px(4.),
                        ));
                    } else {
                        self.segment(x, y, color, weight);
                    }
                }
            }
            let Some(at) = self
                .pos(V::from(a).midpoint(b.into()).into())
                .or_else(|| self.pos(a))
            else {
                continue;
            };
            let before = self.labels.len();
            let status = if p.pending { "!" } else { "✓" };
            let label = format!("{status} {} {} mm", p.label, p.reading());
            self.text(at, label, color, 0);
            if let Some(bounds) = self.labels.get(before).copied() {
                if selected {
                    self.painter.rect_stroke(
                        bounds.expand(1.),
                        4.,
                        Stroke::new(2., color),
                        egui::StrokeKind::Outside,
                    );
                }
                hits.push((bounds, i));
            }
        }
        hits
    }
    fn feature(&self, geom: Geometry, extent: Option<f64>, c: Color32) {
        match geom {
            Geometry::Line(a, b) => self.line(a, b, c),
            Geometry::Plane(o, n) if extent.is_some() => {
                let z = V::from(n).normalize_or_zero();
                let x = z.any_orthonormal_vector();
                let y = z.cross(x);
                let size = extent.unwrap_or_default() * 0.5;
                let corners =
                    [x + y, x - y, -x - y, y - x].map(|v| (V::from(o) + size * v).to_array());
                for i in 0..4 {
                    self.line(corners[i], corners[(i + 1) % 4], c)
                }
            }
            Geometry::Arc {
                center,
                rim,
                normal,
            } => {
                let a = V::from(rim) - V::from(center);
                let b = V::from(normal).cross(a);
                let p = |i| {
                    let theta = std::f64::consts::TAU * i as f64 / 48.;
                    (V::from(center) + a * theta.cos() + b * theta.sin()).into()
                };
                for i in 0..48 {
                    self.line(p(i), p(i + 1), c)
                }
            }
            _ => (),
        }
    }
    fn record(&mut self, row: &Record, active: bool) {
        if !row.visible(&self.vm.room_range.scene) {
            return;
        }
        let s = &self.vm.measurement;
        let prefs = &s.saved.settings;
        let c = if row.status != Status::Current {
            self.t.text_secondary
        } else if row.method.approximate() {
            self.t.warn
        } else if active {
            self.t.accent_strong
        } else {
            self.t.accent
        };
        let label = row.label(prefs, &s.frame);
        if let Some(location) = row.panel_location() {
            if let Some(p) = location
                && let Some(at) = self.pos(p)
            {
                if prefs.markers {
                    self.dot(p, c);
                }
                self.text(at, label, c, row.id);
            }
            return;
        }
        let a = row.points[0];
        let mut at = self.pos(a);
        if if row.tool == Tool::Angle {
            prefs.angle_markers
        } else {
            prefs.markers
        } {
            for &p in &row.points {
                self.dot(p, c)
            }
        }
        match row.tool {
            Tool::Elevation => {
                if prefs.elevation_leader
                    && let Some(origin) = at
                {
                    let end = origin + vec2(32., -26.);
                    self.segment(origin, end, c, 1.);
                    at = Some(end)
                }
            }
            Tool::Angle => {
                let (b, d) = (row.points[1], row.points[2]);
                self.line(a, b, c);
                self.line(a, d, c);
                let u = V::from(b) - V::from(a);
                let v = V::from(d) - V::from(a);
                let z = u.cross(v).normalize_or_zero();
                if z.length() > 0. {
                    let radius = 0.42 * u.length().min(v.length());
                    let x = u.normalize();
                    let y = z.cross(x);
                    let p = |i| {
                        let theta = row.value.to_radians() * i as f64 / 32.;
                        (V::from(a) + radius * (x * theta.cos() + y * theta.sin())).to_array()
                    };
                    for i in 0..32 {
                        self.line(p(i), p(i + 1), c)
                    }
                    at = self.pos(p(16)).or(at)
                }
            }
            Tool::Delta => {
                let b = row.points[1];
                let foot =
                    (V::from(a) + V::from(s.frame.axes[2]) * row.reading(&s.frame)).to_array();
                if prefs.guides {
                    self.line(a, foot, c);
                    self.line(foot, b, c)
                }
                if prefs.delta_ends {
                    for p in [a, b] {
                        if let Some(at) = self.pos(p) {
                            self.text(at, prefs.length(s.frame.point(p)[2]), c, row.id)
                        }
                    }
                }
                at = self.pos(V::from(a).midpoint(foot.into()).into()).or(at)
            }
            _ => {
                let b = row.points[1];
                if prefs.direct || !row.tool.design() {
                    self.line(a, b, c)
                }
                if active
                    && matches!(row.tool, Tool::Distance | Tool::Shortest)
                    && (if row.tool == Tool::Shortest {
                        prefs.shortest_axes
                    } else {
                        prefs.axes
                    })
                {
                    let mut from = V::from(a);
                    let delta = V::from(b) - from;
                    let world = Frame::default();
                    let frame = if row.method == Method::Perpendicular {
                        &world
                    } else {
                        &s.frame
                    };
                    for (i, axis) in frame.section.unwrap_or(frame.axes).into_iter().enumerate() {
                        let axis = V::from(axis);
                        let dist = delta.dot(axis);
                        let end = from + axis * dist;
                        if dist.abs() > 0.005 {
                            let tint = [self.t.warn, self.t.success, self.t.accent][i];
                            self.line(from.into(), end.into(), tint);
                            if let Some(mid) = self.pos(from.midpoint(end).into()) {
                                self.text(
                                    mid,
                                    format!(
                                        "{} {}",
                                        if frame.name == "世界坐标系" {
                                            ["X", "Y", "Z"][i]
                                        } else {
                                            ["U", "V", "W"][i]
                                        },
                                        prefs.distance_text(if frame.gensec {
                                            dist.abs()
                                        } else {
                                            dist
                                        })
                                    ),
                                    tint,
                                    0,
                                )
                            }
                        }
                        from = end;
                    }
                }
                at = self.pos(V::from(a).midpoint(b.into()).into()).or(at);
            }
        }
        if let Some(at) = at
            && (row.tool != Tool::Angle || prefs.angle_label)
            && (row.tool != Tool::Delta || prefs.delta_label)
        {
            self.text(at, label, c, row.id)
        }
    }
    fn preview(&mut self, candidates: &[Candidate]) {
        let s = &self.vm.measurement;
        let snaps = s.snaps();
        for f in &s.aids {
            if !f.hidden && snaps.show[Source::Aid as usize] {
                self.feature(f.geom, f.extent, self.t.text_secondary)
            }
        }
        for c in candidates.iter().take(24) {
            if snaps.show[c.anchor.source as usize] {
                self.dot(c.anchor.p, self.t.text_secondary)
            }
        }
        for a in s.inputs.iter().chain(s.cross.iter()) {
            if !a.hidden(&self.vm.room_range.scene) && s.tool != Some(Tool::Wall) {
                self.dot(a.p, self.t.accent);
                self.feature(a.geom, None, self.t.accent)
            }
        }
        if let Some(c) = candidates.first() {
            let a = &c.anchor;
            self.feature(a.geom, None, self.t.success);
            self.dot(a.p, self.t.success);
            if let Some(at) = self.pos(a.p) {
                self.text(at, a.label.clone(), self.t.success, 0)
            }
            if s.dimensions.edit.is_some() || s.engineering.picking {
                return;
            }
            if let Some(t) = s.tool.filter(|t| t.design())
                && s.inputs.len() + 1 == t.count(&s.saved.settings)
                && s.cross.is_empty()
                && snaps.method() != PickMethod::Intersect
            {
                let mut points = s.inputs.clone();
                points.push(a.clone());
                if let Ok(row) = calculate(t, &s.saved.settings, &points) {
                    self.record(&row, true)
                }
            } else if let Some(first) = s.inputs.first()
                && s.tool != Some(Tool::Wall)
            {
                self.line(first.p, a.p, self.t.accent)
            }
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub(in crate::workbench) fn overlay(
    ui: &mut Ui,
    response: &egui::Response,
    rect: Rect,
    uv: Rect,
    vm: &WorkbenchVm,
    t: &Tokens,
    d: Density,
    avoid: &[Rect],
    labels: &mut Vec<Rect>,
    cmds: &mut Vec<Cmd>,
) -> bool {
    let s = &vm.measurement;
    if !s.render() {
        return false;
    }
    if s.panel == Some(Panel::Engineering) {
        if super::engineering::paint(ui, vm, rect, uv, t, d, cmds) {
            return true;
        }
    }
    let dim_hit = super::drawing::paint(ui, response, vm, rect, uv, t, d, avoid, labels, cmds);
    let mut draw = Overlay {
        painter: ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())),
        rect,
        uv,
        vm,
        t,
        d,
        avoid,
        labels,
        hits: vec![],
    };
    if s.interactive() {
        let candidates = s
            .hover
            .as_ref()
            .filter(|r| r.revision == vm.pick_revision)
            .map(|r| projected(vm, r, 0, rect))
            .unwrap_or_default();
        if !s.busy {
            draw.preview(&candidates)
        }
    }
    let mut support_hits = vec![];
    if s.show_preview {
        if s.support.is_some() {
            support_hits = draw.support_marks(s);
        } else {
            for r in s.preview.iter().filter(|r| !r.hidden) {
                draw.record(r, false)
            }
        }
    }
    if !s.quick
        && let Some(row) = s.latest.as_ref().filter(|r| r.id == 0)
    {
        draw.record(row, true)
    }
    for row in s.saved.records.iter().rev().filter(|r| !r.hidden) {
        if s.quick && s.latest.as_ref().is_some_and(|x| x.id == row.id) {
            continue;
        }
        draw.record(row, s.selected == Some(row.id))
    }
    if dim_hit {
        return true;
    }
    let mut captured = false;
    if !s.pick_list && s.support_active() && !s.busy {
        for (bounds, i) in support_hits {
            let r = ui.interact(
                bounds,
                response.id.with(("support-reading", s.serial, i)),
                egui::Sense::click(),
            );
            if r.clicked() {
                cmds.push(Cmd::FocusPane(crate::workbench::Pane::SupportCalculation));
                support::activate(s, s.support_selection.group, i, cmds);
            }
            captured |= r.hovered() || r.clicked();
        }
        if captured {
            return true;
        }
    }
    // A normal left click belongs to the measurement even when its pixel
    // happens to be covered by an earlier result label.
    if s.active()
        && !ui.input(|i| i.pointer.secondary_down() || i.pointer.secondary_released())
        && !egui::Popup::is_any_open(ui.ctx())
    {
        return false;
    }
    if !s.inputs.is_empty() || s.quick || s.pick_list {
        return false;
    }
    for (bounds, id) in draw.hits {
        let r = ui.interact(
            bounds,
            response.id.with((
                "measure-label",
                id,
                bounds.min.x.to_bits(),
                bounds.min.y.to_bits(),
            )),
            egui::Sense::click(),
        );
        if !s.active() && r.clicked() {
            send(cmds, Action::Record(id, Change::Activate));
            send(cmds, Action::Panel(Some(Panel::History)))
        }
        if let Some(row) = s.saved.records.iter().find(|x| x.id == id) {
            let menu = r.context_menu(|ui| {
                ui.strong(row.tool.label());
                if ui.button("复制分量").clicked() {
                    copy(ui, row.components(&s.saved.settings, &s.frame));
                    ui.close();
                }
                if row.tool == Tool::Distance
                    && s.tool == Some(Tool::Distance)
                    && ui.button("从终点继续").clicked()
                {
                    send(cmds, Action::Record(id, Change::Activate));
                    send(cmds, Action::Repeat);
                    ui.close();
                }
                row_actions(ui, row, s, cmds)
            });
            captured |= r.hovered() || r.clicked() || r.secondary_clicked() || menu.is_some();
        }
    }
    captured
}
