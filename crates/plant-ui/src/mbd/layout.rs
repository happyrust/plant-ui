//! 在同一份视口快照上布置尺寸、文字和浮动标签。屏幕长度一律用 egui 逻辑点。
use super::{Drawing, Kind, Line, Options, Presentation, Projection, Record, Running, TagStyle};
use crate::style::{theme_tokens::Font, tokens::Tokens};
use egui::epaint::TextShape;
use egui::{Align2, Color32, Galley, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};
use glam::{Mat4, Vec3, Vec4};
use std::collections::HashMap;
use std::sync::Arc;

mod welds;

const MIN_HEIGHT: f32 = 13.0;
const DETAIL_HEIGHT: f32 = 18.0;
const MAX_HEIGHT: f32 = 28.0;

// 与 Web 共享近景规则。只调整分级判定，不改求解器字高、尺寸线或数值。
const LOD_MIN_MM: f32 = 2.;
const LOD_REFERENCE_MM: f32 = 6.;

fn distant(height_mm: f32, px_per_mm: f32) -> bool {
    height_mm.max(LOD_MIN_MM) * px_per_mm < DETAIL_HEIGHT
}

// 长引线的文字位置可能仍在远处，三维标签实际挂在管端。
// 细节标签和不足 2 mm 的源文字采用两处较大的投影比例，与 Web 一致。
fn label_scale(p: &Projector, record: &Record, at: Vec3, spatial: bool) -> Option<f32> {
    let scale = p.px_per_mm(at);
    if spatial
        && (record.detail || record.height_mm.is_some_and(|h| h > 0. && h < LOD_MIN_MM))
        && let Presentation::Tag {
            target: Some(end), ..
        } = record.presentation
        && let Some(target) = p.px_per_mm(end.into())
    {
        return Some(scale.map_or(target, |s| s.max(target)));
    }
    scale
}

fn short_line(length: f32, width: f32, secondary: bool, height: Option<f32>, scale: f32) -> bool {
    let factor = height
        .filter(|&mm| mm > 0. && mm < LOD_MIN_MM && !distant(mm, scale))
        .map_or(1., |mm| LOD_REFERENCE_MM / mm);
    length * factor < width * if secondary { 0.5 } else { 0.8 }
}

pub(super) struct Projector {
    clip: Mat4,
    view: Rect,
    scale: Vec2,
}

impl Projector {
    pub(super) fn new(projection: &Projection, view: Rect, uv: Rect) -> Self {
        Self {
            clip: Mat4::from_cols_array_2d(&projection.clip_from_mm),
            view,
            scale: vec2(view.width() / uv.width(), -view.height() / uv.height()) * 0.5,
        }
    }

    fn screen(&self, v: Vec4) -> Option<Pos2> {
        if !v.is_finite() || v.w <= 1e-7 || v.z < 0. || v.z > v.w {
            return None;
        }
        let p = self.view.center() + vec2(v.x / v.w * self.scale.x, v.y / v.w * self.scale.y);
        p.is_finite().then_some(p)
    }

    fn point(&self, p: Vec3) -> Option<Pos2> {
        self.screen(self.clip * p.extend(1.))
    }

    // 裁剪齐次线段，再做透视除法。相机后方的端点不能被翻到画面另一侧。
    fn segment(&self, a: Vec3, b: Vec3) -> Option<[Pos2; 2]> {
        let mut a = self.clip * a.extend(1.);
        let mut b = self.clip * b.extend(1.);
        if !a.is_finite() || !b.is_finite() {
            return None;
        }
        let half = self.view.size() * 0.5;
        let x = half.x / self.scale.x;
        let y = -half.y / self.scale.y;
        for plane in [
            Vec4::Z,
            Vec4::W - Vec4::Z,
            Vec4::new(1., 0., 0., x),
            Vec4::new(-1., 0., 0., x),
            Vec4::new(0., 1., 0., y),
            Vec4::new(0., -1., 0., y),
        ] {
            let da = a.dot(plane);
            let db = b.dot(plane);
            if da < 0. && db < 0. {
                return None;
            }
            if da < 0. || db < 0. {
                let edge = a.lerp(b, da / (da - db));
                if da < 0. {
                    a = edge;
                } else {
                    b = edge;
                }
            }
        }
        a.z = a.z.max(0.).min(a.w);
        b.z = b.z.max(0.).min(b.w);
        Some([self.screen(a)?, self.screen(b)?])
    }

    fn px_per_mm(&self, at: Vec3) -> Option<f32> {
        let w = (self.clip * at.extend(1.)).w;
        let px = self.clip.row(1).truncate().length() * self.scale.y.abs() / w;
        (px.is_finite() && px > 0.).then_some(px)
    }

    fn bounds(&self, [min, max]: [[f32; 3]; 2]) -> Option<Rect> {
        let mut rect = Rect::NOTHING;
        for x in [min[0], max[0]] {
            for y in [min[1], max[1]] {
                for z in [min[2], max[2]] {
                    if let Some(p) = self.point(Vec3::new(x, y, z)) {
                        rect.extend_with(p);
                    }
                }
            }
        }
        rect.intersects(self.view)
            .then(|| rect.intersect(self.view))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Visibility {
    Drawn,
    Offscreen,
    Filtered,
    Suppressed,
    Distant,
    Short,
    Conflict,
    MissingParent,
}

impl Visibility {
    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Drawn => "当前视图已显示",
            Self::Offscreen => "标注位于当前视野外",
            Self::Filtered => "已被类别筛选隐藏",
            Self::Suppressed => "已临时隐藏",
            Self::Distant => "距离较远，放大后可查看细节",
            Self::Short => "尺寸线在当前视角下过短",
            Self::Conflict => "文字与周围标注或视口边界冲突",
            Self::MissingParent => "关联的主尺寸文字未显示",
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Counts {
    pub drawn: usize,
    pub offscreen: usize,
    pub filtered: usize,
    pub suppressed: usize,
    pub distant: usize,
    pub short: usize,
    pub conflicts: usize,
    pub missing_parent: usize,
}

impl Counts {
    pub(super) fn hidden(&self) -> usize {
        self.filtered
            + self.suppressed
            + self.distant
            + self.short
            + self.conflicts
            + self.missing_parent
    }
}

#[derive(Default, Clone)]
pub(super) struct Output {
    pub(super) shapes: Vec<Shape>,
    // 按绘制顺序保存最终文字位置，点击重叠区域时最上层优先。
    targets: Vec<(usize, Footprint)>,
    // shapes 前段是线和符号，直接复用裁剪、排版后的几何，避免再做一次三维投影。
    geometry_owners: Vec<usize>,
    // 与源记录索引一致。优先排版和高亮重绘均只记一次。
    pub(super) visibility: Vec<Visibility>,
}

// 绘制和命中共用相同的顺序，选中的线最后画，交点等距时也最后画的优先。
#[derive(Default)]
struct Geometry {
    shapes: Vec<Shape>,
    owners: Vec<usize>,
}

impl Geometry {
    fn push(&mut self, index: usize, shape: Shape) {
        self.shapes.push(shape);
        self.owners.push(index);
    }
}

const PICK_RADIUS: f32 = 3.5;

fn segment_distance_sq(at: Pos2, [a, b]: [Pos2; 2]) -> f32 {
    let ab = b - a;
    let t = ((at - a).dot(ab) / ab.length_sq().max(f32::EPSILON)).clamp(0., 1.);
    at.distance_sq(a + ab * t)
}

fn distance_to_symbol_sq(at: Pos2, shape: &Shape) -> Option<f32> {
    match shape {
        Shape::LineSegment { points, .. } => {
            let [a, b] = *points;
            if !Rect::from_two_pos(a, b).expand(PICK_RADIUS).contains(at) {
                return None;
            }
            Some(segment_distance_sq(at, *points))
        }
        // 焊点圆环的内部也可点选。
        Shape::Circle(circle) => {
            let gap = (circle.center.distance(at) - circle.radius).max(0.);
            Some(gap * gap)
        }
        Shape::Path(path) => {
            let &[a, b, c] = path.points.as_slice() else {
                return None;
            };
            let edges = [[a, b], [b, c], [c, a]];
            let sides = edges.map(|[u, v]| (v - u).rot90().dot(at - u));
            if ((b - a).rot90().dot(c - a)).abs() > f32::EPSILON
                && (sides.iter().all(|&s| s >= 0.) || sides.iter().all(|&s| s <= 0.))
            {
                return Some(0.);
            }
            Some(
                edges
                    .into_iter()
                    .map(|e| segment_distance_sq(at, e))
                    .fold(f32::INFINITY, f32::min),
            )
        }
        _ => None,
    }
}

impl Output {
    pub(super) fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for status in &self.visibility {
            let n = match status {
                Visibility::Drawn => &mut counts.drawn,
                Visibility::Offscreen => &mut counts.offscreen,
                Visibility::Filtered => &mut counts.filtered,
                Visibility::Suppressed => &mut counts.suppressed,
                Visibility::Distant => &mut counts.distant,
                Visibility::Short => &mut counts.short,
                Visibility::Conflict => &mut counts.conflicts,
                Visibility::MissingParent => &mut counts.missing_parent,
            };
            *n += 1;
        }
        counts
    }

    pub(super) fn hit_at(&self, point: Pos2) -> Option<usize> {
        if let Some(index) = self.targets.iter().rev().find_map(|(index, face)| {
            let d = point - face.center;
            (d.dot(face.right).abs() <= face.half.x
                && d.dot(face.right.rot90()).abs() <= face.half.y)
                .then_some(*index)
        }) {
            return Some(index);
        }
        let mut best = None;
        let mut limit = PICK_RADIUS * PICK_RADIUS;
        for (&index, shape) in self.geometry_owners.iter().zip(&self.shapes).rev() {
            if let Some(d) = distance_to_symbol_sq(point, shape)
                && d <= limit
                && (best.is_none() || d < limit)
            {
                best = Some(index);
                limit = d;
                if d == 0. {
                    break;
                }
            }
        }
        best
    }

    fn caption(&mut self, t: &Tokens, index: usize, cap: Caption, selected: bool, halo: bool) {
        let face = cap.face;
        self.targets.push((index, face));
        if selected {
            let x = face.right * (face.half.x + 2.);
            let y = face.right.rot90() * (face.half.y + 2.);
            let c = face.center;
            self.shapes.push(Shape::convex_polygon(
                vec![c - x - y, c + x - y, c + x + y, c - x + y],
                t.accent_bg,
                Stroke::new(1.5, t.accent_strong),
            ));
        }
        cap.draw(t, &mut self.shapes, halo);
    }
}

#[derive(Clone, Copy)]
struct Footprint {
    center: Pos2,
    right: Vec2,
    half: Vec2,
}

impl Footprint {
    fn rect(rect: Rect) -> Self {
        Self {
            center: rect.center(),
            right: Vec2::X,
            half: rect.size() * 0.5,
        }
    }
    fn radius(self, along: Vec2) -> f32 {
        self.half.x * self.right.dot(along).abs()
            + self.half.y * self.right.rot90().dot(along).abs()
    }
    fn bounds(self) -> Rect {
        Rect::from_center_size(
            self.center,
            2. * vec2(self.radius(Vec2::X), self.radius(Vec2::Y)),
        )
    }
    fn crosses(self, line: [Pos2; 2]) -> bool {
        let local = line.map(|p| {
            let d = p - self.center;
            egui::pos2(d.dot(self.right), d.dot(self.right.rot90()))
        });
        stroke_hits(Rect::from_center_size(Pos2::ZERO, 2. * self.half), local)
    }
    fn overlaps(self, other: Self) -> bool {
        let d = other.center - self.center;
        [
            self.right,
            self.right.rot90(),
            other.right,
            other.right.rot90(),
        ]
        .into_iter()
        .all(|axis| d.dot(axis).abs() < self.radius(axis) + other.radius(axis))
    }
}

// 在屏幕上从左到右读，竖排从下往上。退化到端视时改为水平。
fn reading(mut axis: Vec2) -> Vec2 {
    if !axis.is_finite() || axis.length_sq() < 0.01 {
        return Vec2::X;
    }
    axis = axis.normalized();
    if axis.x < -0.001 || (axis.x.abs() <= 0.001 && axis.y > 0.) {
        -axis
    } else {
        axis
    }
}

struct Caption {
    galley: Arc<Galley>,
    face: Footprint,
    rows: Vec<Arc<Galley>>,
    step: Vec2,
}

impl Caption {
    fn new(painter: &Painter, text: &str, size: f32, center: Pos2, axis: Vec2) -> Self {
        let font = Font::annotation((size.clamp(11., 96.) * 2.).round() * 0.5);
        let galley = painter.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
        let face = Footprint {
            center,
            right: reading(axis),
            half: galley.size() * 0.5 + vec2(2., 1.),
        };
        Self {
            galley,
            face,
            rows: Vec::new(),
            step: Vec2::ZERO,
        }
    }

    // 原位模式按文字平面逐行排版。整块的中点固定在求解器锚点，翻转后首行仍在上方。
    fn block(
        painter: &Painter,
        text: &str,
        size: f32,
        center: Pos2,
        axis: Vec2,
        up: Option<Vec2>,
    ) -> Self {
        let mut lines = text.lines().filter(|s| !s.trim().is_empty());
        let mut cap = Self::new(painter, lines.next().unwrap_or(text), size, center, axis);
        let right = cap.face.right;
        let down = vec2(-right.y, right.x);
        let advance = 1.2 * size;
        cap.step = up
            .filter(|v| v.dot(down).abs() >= 0.35 * size)
            .map_or(down * advance, |v| v * (advance / v.dot(down)));
        for line in lines {
            let row = Self::new(painter, line, size, center, axis);
            cap.face.half = cap.face.half.max(row.face.half);
            cap.rows.push(row.galley);
        }
        cap.face.half += vec2(cap.step.dot(right).abs(), advance) * (cap.rows.len() as f32 * 0.5);
        cap
    }

    fn draw(self, t: &Tokens, shapes: &mut Vec<Shape>, halo: bool) {
        let mid = self.rows.len() as f32 * 0.5;
        for (i, galley) in std::iter::once(self.galley).chain(self.rows).enumerate() {
            let pos = self.face.center + self.step * (i as f32 - mid) - galley.size() * 0.5;
            let glyph = TextShape::new(pos, galley, t.text_primary)
                .with_angle_and_anchor(self.face.right.angle(), Align2::CENTER_CENTER);
            if halo {
                for v in [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y] {
                    let mut edge = glyph.clone().with_override_text_color(t.bg_elevated);
                    edge.pos += v * 1.4;
                    shapes.push(Shape::Text(edge));
                }
                // egui 的旋转字形会被纹理双线性采样，再叠一次墨色以保持细笔画的对比度。
                shapes.push(Shape::Text(
                    glyph.clone().with_override_text_color(t.text_primary),
                ));
            }
            shapes.push(Shape::Text(glyph));
        }
    }
}

/// 尺寸线和箭头保持原位，文字沿线滑动、换侧，外排时还可换到另一端。
struct LinearTrack {
    along: Vec2,
    low: f32,
    high: f32,
    flip: Vec2,
    other_end: Option<Vec2>,
}

impl LinearTrack {
    fn shifts(&self) -> impl Iterator<Item = Vec2> + '_ {
        let offsets = [
            0.,
            self.low / 3.,
            self.high / 3.,
            self.low * 2. / 3.,
            self.high * 2. / 3.,
            self.low,
            self.high,
        ];
        std::iter::once((Vec2::ZERO, 1.))
            .chain(self.other_end.map(|delta| (delta, -1.)))
            .flat_map(move |(end, sign)| {
                [Vec2::ZERO, self.flip].into_iter().flat_map(move |side| {
                    offsets
                        .into_iter()
                        .enumerate()
                        .filter(|&(i, d)| i == 0 || d != 0.)
                        .map(move |(_, d)| end + side + self.along * (sign * d))
                })
            })
    }
}

#[derive(Default)]
struct Item {
    lines: Vec<[Pos2; 2]>,
    symbols: Vec<Shape>,
    caption: Option<Caption>,
    rank: f32,
    lod: bool,
    track: Option<LinearTrack>,
    // 裁剪后的尺寸线。选中时可沿可见部分换侧放字，端点仍以真实测点为准。
    span: Option<[Pos2; 2]>,
}

impl Item {
    fn segment(&mut self, p: &Projector, a: Vec3, b: Vec3) {
        if let Some(s) = p.segment(a, b) {
            self.lines.push(s);
        }
    }
    fn arrow(&mut self, tip: Pos2, inward: Vec2, size: f32, outside: bool) {
        let direction = if outside { -inward } else { inward };
        let base = tip + direction * size;
        let wing = direction.rot90() * (size * 0.325);
        self.symbols.push(Shape::convex_polygon(
            vec![tip, base + wing, base - wing],
            Color32::PLACEHOLDER,
            Stroke::NONE,
        ));
        if outside {
            self.lines.push([tip, tip + direction * (size * 1.45)]);
        }
    }
}

fn spatial(
    p: &Projector,
    painter: &Painter,
    record: &Record,
    run: Running,
    secondary: bool,
    small: bool,
) -> Option<Item> {
    let [a, b] = run.roots.map(Vec3::from);
    let n = Vec3::from(run.direction);
    let scale = p.px_per_mm(a.lerp(b, 0.5))?;
    // 放大只限制字和箭头的屏幕尺寸，三维排距仍按源毫米计算。
    let h = record
        .height_mm
        .unwrap_or(run.height_mm)
        .max(MIN_HEIGHT / scale);
    let h_px = (h * scale).min(MAX_HEIGHT);
    let offset = run.offset(h);
    let (start, end) = (a + offset, b + offset);
    let mut item = Item::default();
    item.span = p.segment(start, end);
    item.lines.extend(item.span);
    for (root, point) in [(a, start), (b, end)] {
        item.segment(
            p,
            root + n * (run.surface_mm + 0.15 * h),
            point + n * (0.3 * h),
        );
    }
    // 深度裁剪时仍画可见部分。不能在裁剪端点补箭头，那里并非测点。
    let (Some(s), Some(e)) = (p.point(start), p.point(end)) else {
        return Some(item);
    };
    let length = s.distance(e);
    if !length.is_finite() || length < 0.1 {
        item.lod = true;
        return Some(item);
    }
    let axis = (e - s) / length;
    let arrow = 0.9 * h_px;
    let mut outside = small;
    if let Some(label) = &record.label {
        let baseline = if length < 0.35 * a.distance(b) * scale {
            Vec2::X
        } else {
            reading(axis)
        };
        // egui 以字体行高定字号，数字的实际字高略小于行高。
        let mut cap = Caption::new(painter, &label.text, h_px * 1.14, s.lerp(e, 0.5), baseline);
        let width = cap.galley.size().x;
        let lod_width = width * (DETAIL_HEIGHT / h_px).min(1.);
        item.lod = !small && short_line(length, lod_width, secondary, record.height_mm, scale);
        item.rank = if secondary { 0. } else { 1000. } + length / width.max(1.);
        outside |= length < width + 2. * arrow + 8.;
        let main = *record.lines.first()?;
        let from = Vec3::from(main.from);
        let span = Vec3::from(main.to) - from;
        let t = (Vec3::from(label.anchor) - from).dot(span) / span.length_squared().max(1e-9);
        let (along, low, high, other_end) = if outside {
            let distance = width * 0.5 + arrow * 1.45 + 4.;
            let left = s - axis * distance;
            let right = e + axis * distance;
            if small && t < 0.5 {
                (left, -width, 0., Some(right - left))
            } else {
                (right, 0., width, Some(left - right))
            }
        } else {
            let max_slide = ((length - width) * 0.5 - arrow - 2.).max(0.);
            (s.lerp(e, 0.5), -max_slide, max_slide, None)
        };
        let side = vec2(baseline.y, -baseline.x) * (cap.face.half.y + 0.3 * h_px);
        cap.face.center = along + side;
        item.track = Some(LinearTrack {
            along: axis,
            low,
            high,
            flip: -2. * side,
            other_end,
        });
        if item.span.is_some() || p.view.intersects(cap.face.bounds()) {
            item.caption = Some(cap);
        }
    }
    for (tip, dir) in [(s, axis), (e, -axis)] {
        if p.view.expand(arrow * 2.).contains(tip) {
            item.arrow(tip, dir, arrow, outside);
        }
    }
    Some(item)
}

fn original(p: &Projector, painter: &Painter, record: &Record, options: &Options) -> Item {
    let mut item = Item::default();
    // 三维流向箭翼随投影后的箭杆转向。保留真实端点，避免侧视时两翼投影重合。
    if options.spatial
        && let Presentation::Flow {
            shaft,
            wing: Some(left),
            ..
        } = record.presentation
        && let [line] = record.lines.as_slice()
    {
        let tip = line.from;
        let base = if tip == shaft.to {
            shaft.from
        } else {
            shaft.to
        };
        if let Some(tip) = p.point(tip.into())
            && p.view.expand(28.).contains(tip)
            && let Some([_, end]) = p.segment(line.from.into(), base.into())
        {
            let axis = end - tip;
            let length = axis.length();
            if length > 1. {
                let back = (length * 0.2).clamp(7., 22.).min(length * 0.45);
                let unit = axis / length;
                let side = if left { 0.6 } else { -0.6 };
                item.lines
                    .push([tip, tip + (unit + unit.rot90() * side) * back]);
            }
        }
        return item;
    }
    let mut arrow_count = 0;
    if let Presentation::Linear {
        running,
        arrow_count: count,
        small,
        secondary,
    } = record.presentation
    {
        if options.spatial
            && let Some(run) = running
            && let Some(r) = spatial(p, painter, record, run, secondary, small)
        {
            return r;
        }
        arrow_count = count;
        item.rank = if secondary { 1. } else { 1000. };
    }
    if let Presentation::Mark { position, field } = record.presentation {
        if let Some(center) = p
            .point(position.into())
            .filter(|v| p.view.expand(6.).contains(*v))
        {
            if record.kind == Kind::Weld {
                item.symbols.push(Shape::circle_stroke(
                    center,
                    5.,
                    Stroke::new(1.4, Color32::PLACEHOLDER),
                ));
            }
            if record.kind == Kind::Point || field {
                for dir in [Vec2::X, Vec2::Y] {
                    item.lines.push([center - dir * 4., center + dir * 4.]);
                }
            }
        }
        return item;
    }
    let mut lines = record.lines.as_slice();
    if let Presentation::Tag {
        target: Some(target),
        ..
    } = record.presentation
        && let Some(l) = &record.label
        && options.shows(Kind::Leader)
    {
        item.segment(p, l.anchor.into(), target.into());
    }
    if record.kind == Kind::Tag && !options.shows(Kind::Line) {
        lines = &[];
    }
    for (i, &Line { from, to }) in lines.iter().enumerate() {
        if let Some(mut seg) = p.segment(from.into(), to.into()) {
            if i >= lines.len() - arrow_count {
                let delta = seg[1] - seg[0];
                if delta.length() < 0.01 {
                    continue;
                }
                if delta.length() < 13. {
                    seg[1] = seg[0] + delta.normalized() * 13.;
                }
            }
            item.lines.push(seg);
        }
    }
    let segment = lines
        .first()
        .and_then(|l| Some([p.point(l.from.into())?, p.point(l.to.into())?]));
    if let Some([start, end]) = segment {
        let axis = (end - start).normalized();
        if record.kind == Kind::Slope && p.view.expand(20.).contains(end) {
            let size = (start.distance(end) * 0.08).clamp(8., 24.);
            for side in [-1., 1.] {
                item.lines
                    .push([end, end - axis * size + axis.rot90() * (side * size * 0.36)]);
            }
        }
        if let Presentation::Linear { small, .. } = record.presentation
            && arrow_count == 0
            && axis != Vec2::ZERO
        {
            for (tip, dir) in [(start, axis), (end, -axis)] {
                if p.view.expand(26.).contains(tip) {
                    item.arrow(tip, dir, 13., small);
                }
            }
        }
    }
    if let Some(label) = &record.label {
        let at = Vec3::from(label.anchor);
        let companion = options.spatial && record.companion_of.is_some();
        if let Some(center) = p
            .point(at)
            .filter(|c| companion || p.view.expand(100.).contains(*c))
        {
            let height = record
                .height_mm
                .zip(p.px_per_mm(at))
                .map(|(mm, scale)| mm * scale);
            let axis = if record.kind == Kind::Linear {
                segment.map(|[a, b]| b - a)
            } else if let Presentation::Angle { arc_segments, .. } = record.presentation
                && (options.spatial || record.text_dir.is_none())
            {
                // 对称取弧中点两侧的采样点，角边数量不影响切线方向。
                let left = lines.get(arc_segments.saturating_sub(1) / 2);
                let right = lines.get(arc_segments / 2);
                left.zip(right)
                    .and_then(|(a, b)| Some(p.point(b.to.into())? - p.point(a.from.into())?))
            } else {
                record
                    .text_dir
                    .and_then(|dir| p.point(at + Vec3::from(dir) * 10.))
                    .map(|q| q - center)
            };
            let size = height
                .unwrap_or(13.)
                .clamp(if options.spatial { MIN_HEIGHT } else { 11. }, 18.);
            let axis = axis.unwrap_or(Vec2::X);
            let mut cap = if label.text.contains('\n') {
                let up = record.text_up.and_then(|up| {
                    let v = Vec3::from(up).try_normalize()?;
                    Some(p.point(at + v * (size / p.px_per_mm(at)?))? - center)
                });
                Caption::block(painter, &label.text, size, center, axis, up)
            } else {
                Caption::new(painter, &label.text, size, center, axis)
            };
            if let Presentation::Linear {
                small, secondary, ..
            } = record.presentation
                && let Some([a, b]) = segment
            {
                let width = cap.galley.size().x;
                item.lod = !small
                    && short_line(
                        a.distance(b),
                        width,
                        secondary,
                        record.height_mm,
                        p.px_per_mm(at).unwrap_or_default(),
                    );
                item.rank += a.distance(b) / width.max(1.);
            } else if record.kind == Kind::Angle {
                item.rank = 500.;
                if options.spatial
                    && let Presentation::Angle { center, .. } = record.presentation
                    && let Some(origin) = p.point(center.into())
                {
                    // 字高有屏幕下限，小角弧没有。沿切线法向外移，给弧、角边和选中边框留空。
                    let mut outward = cap.face.right.rot90();
                    if (cap.face.center - origin).dot(outward) < 0. {
                        outward = -outward;
                    }
                    let clearance = cap.face.half.y + 6.;
                    let shift = item
                        .lines
                        .iter()
                        .flatten()
                        .map(|point| (*point - cap.face.center).dot(outward) + clearance)
                        .fold(0_f32, f32::max);
                    cap.face.center += outward * shift;
                }
            }
            if companion || p.view.intersects(cap.face.bounds()) {
                item.caption = Some(cap);
            }
        }
    }
    item
}

// 以文字的实际投影四边形判相交，斜向尺寸不靠过大的轴对齐外框争位置。
fn put_caption(
    cap: &mut Caption,
    obstacles: &Obstacles,
    view: Rect,
    options: &Options,
    item: &Item,
    priority: bool,
    angle_lines: &[[Pos2; 2]],
) -> bool {
    let anchor = cap.face.center;
    let axis = cap.face.right;
    let normal = vec2(axis.y, -axis.x);
    let step = cap.face.half.y * 2. + 4.;
    let clear = |face: Footprint| {
        let padded = Footprint {
            half: face.half + Vec2::splat(4.),
            ..face
        };
        !angle_lines.iter().any(|&line| padded.crosses(line))
    };
    let candidates = [
        Vec2::ZERO,
        axis * step,
        -axis * step,
        normal * step,
        normal * step + axis * step,
        normal * step - axis * step,
        axis * step * 2.,
        -axis * step * 2.,
    ];
    // 同一安装角有两条方向附注，源锚点可相距不足一行。优先向弧外再排一行，
    // 翻转视角或贴近边界时也能沿基线两侧退让。
    let extra = [
        normal * (step * 2.),
        -normal * step,
        -normal * (step * 2.),
        axis * (cap.face.half.x + step * 2.),
        -axis * (cap.face.half.x + step * 2.),
    ];
    let mut best = None;
    for shift in candidates
        .into_iter()
        .take(if !options.spatial {
            1
        } else if item.track.is_some() {
            0
        } else {
            8
        })
        .chain(item.track.iter().flat_map(LinearTrack::shifts))
        .chain(extra.into_iter().filter(|_| !angle_lines.is_empty()))
    {
        let face = Footprint {
            center: anchor + shift,
            ..cap.face
        };
        let inside = view.contains_rect(face.bounds());
        if !clear(face)
            || (!inside
                && (options.lod || priority && options.spatial || !view.intersects(face.bounds())))
        {
            continue;
        }
        let focused_angle = priority && !angle_lines.is_empty();
        let mut occupied = face;
        if focused_angle || priority && item.track.is_some() {
            occupied.half += Vec2::splat(3.);
        }
        let Some(mut collision) = obstacles.cost(occupied, options.lod || focused_angle) else {
            continue;
        };
        // 局部取景时管道包围盒可能覆盖整段角弧。正文和方向附注靠近角弧，
        // 不为避让模型而平移整组，控件、文字和角边仍留空。
        if !focused_angle {
            collision += obstacles.model_overlap(occupied);
        }
        let score = collision + shift.length() * 0.1 + if inside { 0. } else { 1000. };
        if best.is_none_or(|(prev, _)| score < prev) {
            best = Some((score, face.center));
        }
        if score == 0. {
            break;
        }
    }
    if let Some((_, center)) = best {
        cap.face.center = center;
        return true;
    }
    if !priority || !options.spatial {
        return false;
    }
    // 短尺寸的外侧或常规文字位被面板遮住时，优先贴近可见线段，尝试另一侧。
    let [a, b] = item.span.unwrap_or([anchor; 2]);
    let gap = normal * (cap.face.half.y + 6.);
    for t in [0.5, 0.25, 0.75, 0., 1.] {
        let center = a.lerp(b, t);
        for delta in [gap, -gap, gap + axis * step, -gap - axis * step] {
            let face = Footprint {
                center: center + delta,
                ..cap.face
            };
            if clear(face)
                && view.contains_rect(face.bounds().expand(3.))
                && obstacles.cost(face, true).is_some()
            {
                cap.face = face;
                return true;
            }
        }
        if a == b {
            break;
        }
    }
    false
}

fn stroke_hits(rect: Rect, [a, b]: [Pos2; 2]) -> bool {
    if !rect.intersects(Rect::from_two_pos(a, b)) {
        return false;
    }
    let axis = (b - a).rot90();
    let half = rect.size() * 0.5;
    (rect.center() - a).dot(axis).abs() <= half.x * axis.x.abs() + half.y * axis.y.abs()
}

// 共用测点的引线可以相接，只有两条线段的内部相交才需要换位。
fn leaders_cross([a, b]: [Pos2; 2], [c, d]: [Pos2; 2]) -> bool {
    let opposite = |p: Pos2, q: Pos2, u: Pos2, v: Pos2| {
        let n = (q - p).rot90();
        n.dot(u - p) * n.dot(v - p) < 0.
    };
    opposite(a, b, c, d) && opposite(c, d, a, b)
}

fn body_edge(rect: Rect, target: Pos2) -> Pos2 {
    let d = target - rect.center();
    let t = (d.x.abs() / rect.width()).max(d.y.abs() / rect.height()) * 2.;
    rect.center() + d / t.max(1.)
}

#[derive(Default)]
struct Obstacles {
    controls: Vec<Footprint>,
    text: Vec<Footprint>,
    models: Vec<Rect>,
    pipes: Vec<([Pos2; 2], f32)>,
    strokes: Vec<[Pos2; 2]>,
    leaders: Vec<[Pos2; 2]>,
}

impl Obstacles {
    // 视口控件始终留空。关闭分级后即使文字非常密集，仍选重叠最少的位置。
    fn cost(&self, body: Footprint, lod: bool) -> Option<f32> {
        if self.controls.iter().any(|b| body.overlaps(*b)) {
            return None;
        }
        let hit = body.bounds();
        let mut cost = 0.;
        for b in &self.text {
            if hit.intersects(b.bounds()) && body.overlaps(*b) {
                if lod {
                    return None;
                }
                cost += 1000. + 4. * hit.intersect(b.bounds()).area();
            }
        }
        for line in &self.strokes {
            if hit.intersects(Rect::from_two_pos(line[0], line[1])) && body.crosses(*line) {
                cost += 110.;
            }
        }
        Some(cost)
    }

    fn model_overlap(&self, body: Footprint) -> f32 {
        let hit = body.bounds();
        let pipe = self
            .pipes
            .iter()
            .any(|&(axis, radius)| stroke_hits(hit.expand(radius), axis));
        let pipe_cost = if pipe { 900. } else { 0. };
        pipe_cost
            + self
                .models
                .iter()
                .filter(|&&b| hit.intersects(b) && body.overlaps(Footprint::rect(b)))
                .map(|&b| hit.intersect(b).area())
                .sum::<f32>()
    }
}

#[allow(clippy::too_many_arguments)]
fn place_tag(
    t: &Tokens,
    p: &Projector,
    painter: &Painter,
    (index, record): (usize, &Record),
    obstacles: &mut Obstacles,
    geometry: &mut Geometry,
    output: &mut Output,
    options: &Options,
) -> Visibility {
    let Presentation::Tag {
        style,
        target,
        away,
        weld_point,
    } = record.presentation
    else {
        return Visibility::Offscreen;
    };
    let Some(label) = record.label.as_ref() else {
        return Visibility::Offscreen;
    };
    let target = target.or(weld_point);
    let Some(anchor) = p
        .point(target.unwrap_or(label.anchor).into())
        .filter(|a| p.view.contains(*a))
    else {
        return Visibility::Offscreen;
    };
    let original = p.point(label.anchor.into()).unwrap_or(anchor);
    let selected = options.selected == Some(index);
    let text = if options.lod
        && !selected
        && style == TagStyle::Pill
        && record
            .height_mm
            .zip(label_scale(p, record, label.anchor.into(), options.spatial))
            .is_some_and(|(h, s)| distant(h, s))
    {
        // 中远景只显示标高。仅含角度或半径的标签连同引线一起隐藏。
        let Some(pe) = label.text.lines().find(|line| {
            line.strip_prefix("PE").is_some_and(|rest| {
                !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
        }) else {
            return Visibility::Distant;
        };
        pe
    } else {
        &label.text
    };
    let cap = Caption::new(painter, text, 12., anchor, Vec2::X);
    let (gap, padding) = match style {
        TagStyle::Card => (96., vec2(7., 5.)),
        TagStyle::Frame => (64., vec2(6., 3.)),
        TagStyle::Pill => (34., vec2(5., 2.)),
    };
    let half = cap.galley.size() * 0.5 + padding;
    let area = p.view.shrink2(half + Vec2::splat(2.));
    if !area.is_positive() {
        return Visibility::Conflict;
    }
    let mut best = None;
    // 仅开放端有外向。视线平行管轴或探针被深度裁剪时，仍沿用求解器给的引线方向。
    let outward = away
        .zip(target)
        .and_then(|(dir, at)| {
            let at = Vec3::from(at);
            let probe = at + Vec3::from(dir) * (50. / p.px_per_mm(at)?);
            Some(p.point(probe)? - anchor)
        })
        .filter(|v| v.length_sq() > 0.1);
    let delta = outward.unwrap_or(original - anchor);
    let base = if delta.length_sq() > 0.1 {
        delta.angle()
    } else {
        -std::f32::consts::FRAC_PI_2
    };
    let angles = [0_f32, 30., -30., 60., -60., 90., -90., 135., -135., 180.];
    // 窄窗先尝试靠近目标，长引线很容易跨过整段管道。
    let compact = area.width() < 2. * gap * 3.4;
    let rings = if compact {
        [0.6, 1., 1.6, 2.4]
    } else {
        [1., 1.6, 2.4, 3.4]
    };
    let candidates = rings.into_iter().flat_map(|scale| {
        angles.into_iter().map(move |angle| {
            let dir = Vec2::angled(base + angle.to_radians());
            anchor + dir * (gap * scale + half.dot(dir.abs()))
        })
    });
    // 常规方向均有遮挡时，试一下间隙中的短引线。
    let extra = [0.6, 1.].into_iter().flat_map(|scale| {
        (0..12).map(move |i| {
            let dir = Vec2::angled(base + (15. + 30. * i as f32).to_radians());
            anchor + dir * (gap * scale + half.dot(dir.abs()))
        })
    });
    let preferred = outward.is_none().then_some(original);
    for center in preferred.into_iter().chain(candidates).chain(extra) {
        let center = area.clamp(center);
        let rect = Rect::from_center_size(center, half * 2.);
        if target.is_some() && rect.expand(4.).contains(anchor) {
            continue;
        }
        let body = Footprint::rect(rect.expand(2.));
        let Some(mut score) = obstacles.cost(body, options.lod) else {
            continue;
        };
        score += obstacles.model_overlap(body);
        if options.shows(Kind::Leader) && !rect.contains(anchor) {
            let line = [anchor, body_edge(rect, anchor)];
            for b in obstacles.text.iter().chain(&obstacles.controls) {
                if b.crosses(line) {
                    score += 1200.;
                }
            }
            for &other in &obstacles.leaders {
                if stroke_hits(rect, other) {
                    score += 1200.;
                }
                if leaders_cross(line, other) {
                    score += 240.;
                }
            }
            for &model in &obstacles.models {
                if !model.contains(anchor) && stroke_hits(model, line) {
                    score += 32.;
                }
            }
            for &stroke in &obstacles.strokes {
                if leaders_cross(line, stroke) {
                    score += 12.;
                }
            }
            // 保留短且干净的源引线，过长时允许就近重排。
            let excess = anchor.distance(line[1]) - gap * if compact { 0.9 } else { 1.4 };
            score += excess.max(0.) * 0.25;
        }
        let free = score == 0.;
        score += (center - anchor).length() * 0.05 + (center.y - anchor.y).max(0.) * 0.02;
        if best.is_none_or(|(prev, _)| score < prev) {
            best = Some((score, rect));
        }
        if free {
            break;
        }
    }
    let Some((_, rect)) = best else {
        return Visibility::Conflict;
    };
    let leader = (options.shows(Kind::Leader) && (target.is_some() || !rect.contains(anchor)))
        .then_some(anchor);
    paint_tag(
        t, index, style, cap, rect, leader, selected, obstacles, geometry, output,
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_tag(
    t: &Tokens,
    index: usize,
    style: TagStyle,
    mut cap: Caption,
    rect: Rect,
    anchor: Option<Pos2>,
    selected: bool,
    obstacles: &mut Obstacles,
    geometry: &mut Geometry,
    output: &mut Output,
) -> Visibility {
    let round = match style {
        TagStyle::Frame => 2,
        TagStyle::Pill => 8,
        TagStyle::Card => 4,
    };
    if let Some(anchor) = anchor {
        let line = [anchor, body_edge(rect, anchor)];
        geometry.push(
            index,
            Shape::line_segment(
                line,
                if selected {
                    Stroke::new(2., t.accent_strong)
                } else {
                    Stroke::new(1., t.text_secondary)
                },
            ),
        );
        if style == TagStyle::Card {
            geometry.push(index, Shape::circle_filled(anchor, 2.4, t.text_secondary));
        }
        obstacles.strokes.push(line);
        obstacles.leaders.push(line);
    }
    output
        .shapes
        .push(Shape::rect_filled(rect, round, t.bg_elevated));
    if style != TagStyle::Pill {
        let border = if style == TagStyle::Frame {
            t.text_primary
        } else {
            t.text_muted
        };
        output.shapes.push(Shape::rect_stroke(
            rect,
            round,
            Stroke::new(1., border),
            StrokeKind::Inside,
        ));
    }
    cap.face.center = rect.center();
    cap.face.half = rect.size() * 0.5;
    output.caption(t, index, cap, selected, false);
    obstacles.text.push(Footprint::rect(rect.expand(2.)));
    Visibility::Drawn
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    t: &Tokens,
    drawing: &Drawing,
    projection: &Projection,
    painter: &Painter,
    view: Rect,
    uv: Rect,
    avoid: &[Rect],
    options: Options,
) -> Output {
    let p = Projector::new(projection, view, uv);
    let mut out = Output {
        visibility: vec![Visibility::Offscreen; drawing.records.len()],
        ..Default::default()
    };
    let mut obstacles = Obstacles {
        text: vec![],
        controls: avoid
            .iter()
            .filter(|r| r.is_positive())
            .map(|r| Footprint::rect(r.expand(3.)))
            .collect(),
        models: projection
            .obstacles_mm
            .iter()
            .filter_map(|&b| p.bounds(b))
            .collect(),
        strokes: Vec::new(),
        leaders: Vec::new(),
        pipes: Vec::new(),
    };
    let mut tags = vec![];
    let mut other = vec![];
    // Drawing 对应一条 BRAN。仅当整包只有 ATTA 长度时，次尺寸才可代表这条管。
    let atta_only = !drawing.records.iter().any(|r| {
        matches!(
            r.presentation,
            Presentation::Linear {
                secondary: false,
                ..
            }
        )
    });
    let representative = |r: &Record| {
        matches!(r.presentation,
        Presentation::Linear { running: Some(_), secondary, .. } if !secondary || atta_only)
    };
    let mut short_rows = vec![];
    let selected_flow = options
        .selected
        .and_then(|i| drawing.records.get(i))
        .and_then(Record::flow_arrow);
    let parent = options.selected_parent(drawing);
    let angle = parent
        .or(options.selected)
        .and_then(|i| drawing.records.get(i))
        .filter(|r| options.spatial && r.kind == Kind::Angle);
    let priority = |i: usize| {
        options.selected == Some(i)
            || parent == Some(i)
            || angle.is_some_and(|r| drawing.records[i].companion_of.as_ref() == Some(&r.id))
    };
    // 所有线和端点都在卡片与文字下方。高亮仅在各自的图层内最后绘制。
    let mut geometry = Geometry::default();
    let mut selected_geometry = Geometry::default();
    let mut highlight = Output::default();
    for (index, r) in drawing.records.iter().enumerate() {
        let reveal = options.selected == Some(index) || parent == Some(index);
        if options.hidden.contains(&index) {
            out.visibility[index] = Visibility::Suppressed;
            continue;
        }
        if !options.shows(r.category) && !reveal {
            out.visibility[index] = Visibility::Filtered;
            continue;
        }
        let place = r
            .label
            .as_ref()
            .map(|label| label.anchor)
            .or_else(|| r.lines.first().map(|l| l.from));
        let selected = options.selected == Some(index);
        if options.lod
            && !priority(index)
            && r.detail
            && let Some(at) = place
            && let Some(s) = label_scale(&p, r, at.into(), options.spatial)
            && r.height_mm.is_some_and(|h| distant(h, s))
        {
            out.visibility[index] = Visibility::Distant;
            continue;
        }
        if options.spatial && r.kind == Kind::Tag {
            if selected {
                out.visibility[index] = place_tag(
                    t,
                    &p,
                    painter,
                    (index, r),
                    &mut obstacles,
                    &mut selected_geometry,
                    &mut highlight,
                    &options,
                );
            } else {
                tags.push((index, r));
            }
            continue;
        }
        let item = original(&p, painter, r, &options);
        if options.lod && !priority(index) && item.lod {
            out.visibility[index] = Visibility::Short;
            if options.spatial
                && representative(r)
                && item.caption.is_some()
                && let Some([a, b]) = item.span
            {
                let length = a.distance(b);
                if length > 0. {
                    short_rows.push((length, (index, r, item)));
                }
            }
            continue;
        }
        other.push((index, r, item));
    }
    other.sort_by(|(i, a, x), (j, b, y)| {
        priority(*j)
            .cmp(&priority(*i))
            .then_with(|| a.companion_of.is_some().cmp(&b.companion_of.is_some()))
            .then_with(|| (options.selected == Some(*j)).cmp(&(options.selected == Some(*i))))
            .then_with(|| y.rank.total_cmp(&x.rank))
            .then_with(|| a.id.cmp(&b.id))
    });
    // 主项先落位，再尝试恢复最长可见线段。附加小字随后沿主项的最终位移排版。
    let split = other.partition_point(|(i, r, _)| priority(*i) || r.companion_of.is_none());
    short_rows
        .sort_by(|(a, (_, x, _)), (b, (_, y, _))| b.total_cmp(a).then_with(|| x.id.cmp(&y.id)));
    let mut represented = false;
    let mut labels = vec![];
    // 附注随宿主文字的最终位移一起走，隐藏宿主也隐藏附注。
    let mut shifts: HashMap<&str, (Vec2, std::ops::Range<usize>)> = HashMap::new();
    let companions = other.split_off(split);
    for (index, r, mut item) in other
        .into_iter()
        .chain(short_rows.into_iter().map(|(_, row)| row))
        .chain(companions)
    {
        let recovering = out.visibility[index] == Visibility::Short;
        if recovering && represented {
            continue;
        }
        let selected = options.selected == Some(index)
            || selected_flow.is_some() && r.flow_arrow() == selected_flow;
        let mut shift = Vec2::ZERO;
        let mut angle_lines = if options.spatial && r.kind == Kind::Angle {
            item.lines.as_slice()
        } else {
            &[]
        };
        let mut visible = true;
        if options.spatial
            && let Some(parent) = &r.companion_of
        {
            let Some((movement, range)) = shifts.get(parent.as_str()) else {
                out.visibility[index] = Visibility::MissingParent;
                continue;
            };
            shift = *movement;
            angle_lines = &obstacles.strokes[range.clone()];
        }
        // 画外文字不参与普通避让，避免把穿过视口的可见尺寸线一起裁掉。
        if let Some(mut cap) = item
            .caption
            .take()
            .map(|mut cap| {
                cap.face.center += shift;
                cap
            })
            .filter(|cap| {
                view.intersects(cap.face.bounds())
                    || item.span.is_some()
                        && (priority(index)
                            || item
                                .track
                                .as_ref()
                                .is_some_and(|track| track.other_end.is_some()))
            })
        {
            let anchor = r
                .label
                .as_ref()
                .and_then(|label| p.point(label.anchor.into()))
                .unwrap_or(cap.face.center);
            if put_caption(
                &mut cap,
                &obstacles,
                view,
                &options,
                &item,
                priority(index),
                angle_lines,
            ) {
                represented |= representative(r);
                let start = obstacles.strokes.len();
                let count = if r.kind == Kind::Angle {
                    item.lines.len()
                } else {
                    0
                };
                shifts.insert(
                    r.id.as_str(),
                    (cap.face.center - anchor, start..start + count),
                );
                let mut face = cap.face;
                if selected {
                    face.half += Vec2::splat(3.);
                }
                obstacles.text.push(face);
                labels.push((index, cap));
            } else if view.intersects(cap.face.bounds()) || priority(index) {
                out.visibility[index] = Visibility::Conflict;
                if options.lod {
                    continue;
                }
                // 控件挡住文字时仍保留原线型，但不计作完整显示。
                visible = false;
            }
        } else if item.lines.is_empty() && item.symbols.is_empty() {
            continue;
        }
        let stroke = if selected {
            Stroke::new(2.4, t.accent_strong)
        } else {
            Stroke::new(
                1.2,
                if r.kind == Kind::Leader {
                    t.text_secondary
                } else {
                    t.danger
                },
            )
        };
        if selected && r.flow_arrow().is_some() {
            for &line in &item.lines {
                geometry.push(
                    index,
                    Shape::line_segment(line, Stroke::new(5., t.bg_elevated)),
                );
            }
        }
        let shapes = if selected {
            &mut selected_geometry
        } else {
            &mut geometry
        };
        for line in item.lines {
            obstacles.strokes.push(line);
            shapes.push(index, Shape::line_segment(line, stroke));
        }
        // 箭头与焊点在几何阶段只生成形状，落笔时再应用当前主题与高亮。
        for symbol in &mut item.symbols {
            match symbol {
                Shape::Path(path) => path.fill = stroke.color,
                Shape::Circle(circle) if selected => circle.stroke = stroke,
                Shape::Circle(circle) => circle.stroke.color = stroke.color,
                _ => {}
            }
        }
        for symbol in item.symbols {
            shapes.push(index, symbol);
        }
        if visible {
            out.visibility[index] = Visibility::Drawn;
        }
    }
    // 一条 BRAN 的所有直管共享参考号，模型障碍里只有管件。用尺寸界线的
    // 两个根点投影出管身，避免把斜管外接矩形里的空白也算成遮挡。
    if options.spatial && !tags.is_empty() {
        obstacles
            .pipes
            .extend(drawing.records.iter().filter_map(|r| {
                let Presentation::Linear {
                    running: Some(run), ..
                } = r.presentation
                else {
                    return None;
                };
                let [a, b] = run.roots.map(Vec3::from);
                let span = p.segment(a, b)?;
                let radius = (run.surface_mm * p.px_per_mm(a.lerp(b, 0.5))?).max(PICK_RADIUS);
                Some((span, radius))
            }));
    }
    tags.sort_by(|(_, a), (_, b)| {
        let rank = |r: &Record| match r.presentation {
            Presentation::Tag {
                style: TagStyle::Card,
                ..
            } => 0,
            Presentation::Tag {
                style: TagStyle::Frame,
                ..
            } => 1,
            _ => 2,
        };
        rank(a).cmp(&rank(b)).then_with(|| a.id.cmp(&b.id))
    });
    // 连接卡和位号先落位，随后给相邻焊点成组找空位。原位模式和无引线模式不分组。
    let mut welds = Vec::new();
    let mut pending = Vec::new();
    // 直段共用分支包围盒，投影里不一定有每个焊口的实体范围。
    // 先为所有可见焊点留出位置，早排的标签也能避开尚未处理的测点。
    if options.shows(Kind::Leader) {
        obstacles.models.extend(tags.iter().filter_map(|(_, r)| {
            let Presentation::Tag {
                weld_point: Some(at),
                ..
            } = r.presentation
            else {
                return None;
            };
            let point = p.point(at.into()).filter(|at| p.view.contains(*at))?;
            Some(Rect::from_center_size(point, Vec2::splat(18.)))
        }));
    }
    for (index, r) in tags {
        if options.shows(Kind::Leader)
            && let Presentation::Tag {
                style: TagStyle::Frame,
                weld_point: Some(at),
                target: None,
                ..
            } = r.presentation
            && let Some(at) = p.point(at.into()).filter(|at| p.view.contains(*at))
            && let Some(label) = &r.label
        {
            let caption = Caption::new(painter, &label.text, 12., at, Vec2::X);
            welds.push(welds::Weld { index, at, caption });
            continue;
        }
        out.visibility[index] = place_tag(
            t,
            &p,
            painter,
            (index, r),
            &mut obstacles,
            &mut geometry,
            &mut out,
            &options,
        );
    }
    for mut group in welds::groups(welds) {
        let slots = welds::arrange(&mut group, p.view, &obstacles);
        if slots.is_empty() {
            pending.extend(group.into_iter().map(|w| w.index));
            continue;
        }
        for (weld, slot) in group.into_iter().zip(slots) {
            let i = weld.index;
            debug_assert_eq!(slot.index, i);
            out.visibility[i] = paint_tag(
                t,
                i,
                TagStyle::Frame,
                weld.caption,
                slot.rect,
                Some(weld.at),
                false,
                &mut obstacles,
                &mut geometry,
                &mut out,
            );
        }
    }
    for index in pending {
        out.visibility[index] = place_tag(
            t,
            &p,
            painter,
            (index, &drawing.records[index]),
            &mut obstacles,
            &mut geometry,
            &mut out,
            &options,
        );
    }
    geometry.shapes.append(&mut selected_geometry.shapes);
    geometry.owners.append(&mut selected_geometry.owners);
    out.geometry_owners = geometry.owners;
    geometry.shapes.append(&mut out.shapes);
    out.shapes = geometry.shapes;
    for (index, cap) in labels {
        if options.selected == Some(index) {
            highlight.caption(t, index, cap, true, true);
        } else {
            out.caption(t, index, cap, false, true);
        }
    }
    // 优先排版、最后绘制，关闭分级时点击重叠文字仍命中高亮项。
    out.shapes.append(&mut highlight.shapes);
    out.targets.append(&mut highlight.targets);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mbd::Label;
    use egui::pos2;

    const THEME: Tokens = Tokens::light();

    fn with_context(draw: impl FnMut(&egui::Context)) {
        // 无渲染器的测试要显式消费字形纹理更新。
        egui::Context::default()
            .run_pass(egui::RawInput::default(), draw)
            .textures_delta
            .clear();
    }

    fn projection() -> Projection {
        Projection {
            clip_from_mm: Mat4::IDENTITY.to_cols_array_2d(),
            obstacles_mm: Arc::default(),
        }
    }

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(800., 600.))
    }
    fn uv() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::splat(1.))
    }

    #[test]
    fn clips_both_offscreen_endpoints_and_tracks_texture_crop() {
        let p = Projector::new(&projection(), screen(), uv());
        let [left, right] = p
            .segment(Vec3::new(-3., 0., 0.5), Vec3::new(3., 0., 0.5))
            .unwrap();
        assert!(left.distance(pos2(0., 300.)) < 0.01 && right.distance(pos2(800., 300.)) < 0.01);
        assert!(p.point(Vec3::new(0., 0., -1.)).is_none());
        assert!(p.point(Vec3::splat(f32::NAN)).is_none());
        let p = Projector::new(
            &projection(),
            screen(),
            Rect::from_min_max(pos2(0.25, 0.), pos2(0.75, 1.)),
        );
        assert_eq!(p.point(Vec3::new(0.5, 0., 0.4)), Some(pos2(800., 300.)));
        assert!(
            p.segment(Vec3::new(0.6, 0., 0.5), Vec3::new(0.7, 0., 0.6))
                .is_none()
        );
    }

    #[test]
    fn reading_is_upright_and_rotated_boxes_do_not_waste_corners() {
        assert_eq!(reading(-Vec2::X), Vec2::X);
        assert_eq!(reading(Vec2::Y), -Vec2::Y);
        let a = Footprint {
            center: pos2(0., 0.),
            right: vec2(1., 1.).normalized(),
            half: vec2(70., 7.),
        };
        let mut b = a;
        b.center += a.right.rot90() * 18.;
        assert!(a.bounds().intersects(b.bounds()));
        assert!(!a.overlaps(b));
        assert!(a.overlaps(a));
        let output = Output {
            targets: vec![(4, a), (8, b)],
            ..Default::default()
        };
        assert_eq!(output.hit_at(a.center), Some(4));
        assert_eq!(output.hit_at(b.center), Some(8));
        assert_eq!(output.hit_at(a.bounds().left_bottom()), None);
    }

    // 大部分投影测试用单位立方体，涉及字高门槛的用例换算成真实毫米。
    fn in_millimetres(mut r: Record) -> Record {
        let mm = |a: [f32; 3]| a.map(|v| v * 100.);
        for l in &mut r.lines {
            l.from = mm(l.from);
            l.to = mm(l.to);
        }
        if let Some(l) = &mut r.label {
            l.anchor = mm(l.anchor);
        }
        r.height_mm = r.height_mm.map(|h| h * 100.);
        if let Presentation::Linear {
            running: Some(run), ..
        } = &mut r.presentation
        {
            run.roots = run.roots.map(mm);
            run.height_mm *= 100.;
            run.surface_mm *= 100.;
        }
        r
    }
    fn mm_projection(zoom: f32) -> Projection {
        Projection {
            clip_from_mm: Mat4::from_scale(Vec3::new(zoom, zoom, 1.) * 0.01).to_cols_array_2d(),
            ..projection()
        }
    }

    fn dimension() -> Record {
        Record {
            id: "a".into(),
            kind: Kind::Linear,
            category: Kind::Linear,
            function: None,
            isoline: None,
            object: None,
            lines: vec![Line {
                from: [-0.5, 0.2, 0.5],
                to: [0.5, 0.2, 0.5],
            }],
            label: Some(Label {
                anchor: [0., 0.2, 0.5],
                text: "1000".to_owned(),
            }),
            height_mm: Some(0.02),
            text_dir: None,
            text_up: None,
            detail: false,
            companion_of: None,
            presentation: Presentation::Linear {
                running: Some(Running {
                    roots: [[-0.5, 0., 0.5], [0.5, 0., 0.5]],
                    direction: [0., 1., 0.],
                    surface_mm: 0.05,
                    row: 0.,
                    height_mm: 0.02,
                }),
                arrow_count: 0,
                small: false,
                secondary: false,
            },
        }
    }

    #[test]
    fn flow_selection_highlights_one_arrow_and_spreads_edge_on_wings_only_in_3d() {
        with_context(|ctx| {
            let shaft = Line {
                from: [-0.5, 0., 0.5],
                to: [0.5, 0., 0.5],
            };
            let part = |arrow, wing, line| Record {
                kind: Kind::Line,
                category: Kind::Line,
                presentation: Presentation::Flow { arrow, shaft, wing },
                lines: vec![line],
                label: None,
                ..dimension()
            };
            let side = |z| Line {
                from: shaft.to,
                to: [0.3, 0., z],
            };
            let drawing = Drawing {
                records: vec![
                    part(0, None, shaft),
                    part(0, Some(true), side(0.6)),
                    part(0, Some(false), side(0.4)),
                    part(3, None, shaft),
                ],
                ..Default::default()
            };
            let highlighted = |spatial, hidden: &[usize]| {
                let options = Options {
                    selected: Some(1),
                    spatial,
                    hidden: Arc::new(hidden.iter().copied().collect()),
                    ..Default::default()
                };
                let out = draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    options,
                );
                out.shapes
                    .into_iter()
                    .filter_map(|s| match s {
                        Shape::LineSegment { points, stroke }
                            if stroke.color == THEME.accent_strong =>
                        {
                            Some(points)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let lines = highlighted(true, &[]);
            assert_eq!(lines.len(), 3);
            assert!(lines.iter().any(|l| l[1].y > 305.));
            assert!(lines.iter().any(|l| l[1].y < 295.));
            assert_eq!(highlighted(true, &[2]).len(), 2);
            let flat = highlighted(false, &[]);
            assert_eq!(flat.len(), 3);
            assert!(flat.iter().all(|l| l[1].y == 300.));
        });
    }

    #[test]
    fn selected_detail_is_visible_but_respects_controls_and_temporary_hiding() {
        with_context(|ctx| {
            let mut record = dimension();
            record.detail = true;
            let drawing = Drawing {
                records: vec![in_millimetres(record)],
                ..Default::default()
            };
            let render = |opts: Options, avoid: &[Rect]| {
                draw(
                    &THEME,
                    &drawing,
                    &mm_projection(1.),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    avoid,
                    opts,
                )
            };
            let mut opts = Options::default();
            assert_eq!(render(opts.clone(), &[]).counts().hidden(), 1);
            opts.selected = Some(0);
            let selected = render(opts.clone(), &[]);
            assert_eq!(selected.counts().drawn, 1);
            assert!(selected.shapes.iter().any(
                |s| matches!(s, Shape::LineSegment { stroke, .. } if stroke.color == THEME.accent_strong)
            ));
            assert_eq!(selected.hit_at(selected.targets[0].1.center), Some(0));
            let blocked = render(opts.clone(), &[screen()]);
            assert_eq!((blocked.counts().drawn, blocked.counts().conflicts), (0, 1));
            opts.hidden = Arc::new([0].into());
            opts.kinds = Kind::Angle.bit();
            let hidden = render(opts, &[]);
            assert_eq!(
                (
                    hidden.counts().drawn,
                    hidden.counts().suppressed,
                    hidden.counts().filtered,
                    hidden.counts().hidden()
                ),
                (0, 1, 0, 1)
            );
            assert!(hidden.targets.is_empty() && hidden.shapes.is_empty());
        });
    }

    #[test]
    fn geometry_picking_prefers_nearest_visible_stroke_then_topmost_and_text() {
        with_context(|ctx| {
            let segment = |id: &str, from, to| Record {
                id: id.into(),
                kind: Kind::Line,
                category: Kind::Line,
                presentation: Presentation::Plain,
                label: None,
                lines: vec![Line { from, to }],
                ..dimension()
            };
            let horizontal = segment("a", [-0.5, 0., 0.5], [0.5, 0., 0.5]);
            let vertical = segment("b", [0., -0.5, 0.5], [0., 0.5, 0.5]);
            let mut drawing = Drawing {
                records: vec![horizontal, vertical],
                ..Default::default()
            };
            let render = |d: &Drawing, options: Options| {
                draw(
                    &THEME,
                    d,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    options,
                )
            };
            let out = render(&drawing, Options::default());
            assert_eq!(out.hit_at(pos2(400., 300.)), Some(1));
            assert_eq!(out.hit_at(pos2(403., 301.)), Some(0));
            assert_eq!(out.hit_at(pos2(401., 303.)), Some(1));
            assert_eq!(out.hit_at(pos2(198., 300.)), Some(0));
            assert_eq!(out.hit_at(pos2(193., 300.)), None);
            assert_eq!(out.hit_at(pos2(450., 305.)), None);
            let selected = render(
                &drawing,
                Options {
                    selected: Some(0),
                    ..Default::default()
                },
            );
            assert_eq!(selected.hit_at(pos2(400., 300.)), Some(0));
            let hidden = render(
                &drawing,
                Options {
                    hidden: Arc::new([1].into()),
                    ..Default::default()
                },
            );
            assert_eq!(hidden.hit_at(pos2(400., 300.)), Some(0));
            assert_eq!(hidden.hit_at(pos2(400., 250.)), None);
            let filtered = render(
                &drawing,
                Options {
                    kinds: Kind::Linear.bit(),
                    ..Default::default()
                },
            );
            assert_eq!(filtered.hit_at(pos2(400., 300.)), None);
            drawing.records.push(Record {
                id: "c".into(),
                kind: Kind::Text,
                category: Kind::Text,
                presentation: Presentation::Plain,
                lines: vec![],
                label: Some(Label {
                    anchor: [0., 0., 0.5],
                    text: "1000".into(),
                }),
                ..dimension()
            });
            let flat = render(
                &drawing,
                Options {
                    spatial: false,
                    ..Default::default()
                },
            );
            assert_eq!(flat.hit_at(screen().center()), Some(2));
        });
    }

    #[test]
    fn symbols_and_leaders_map_to_their_own_records_after_layout() {
        with_context(|ctx| {
            let mut dim = dimension();
            dim.height_mm = Some(0.09);
            let mark = Record {
                id: "weld".into(),
                kind: Kind::Weld,
                category: Kind::Weld,
                presentation: Presentation::Mark {
                    position: [0., -0.6, 0.5],
                    field: false,
                },
                label: None,
                lines: vec![],
                ..dimension()
            };
            let tag = Record {
                id: "tag".into(),
                kind: Kind::Tag,
                category: Kind::Tag,
                presentation: Presentation::Tag {
                    style: TagStyle::Card,
                    target: Some([0.4, -0.6, 0.5]),
                    away: None,
                    weld_point: None,
                },
                label: Some(Label {
                    anchor: [0.75, -0.6, 0.5],
                    text: "TAG".into(),
                }),
                lines: vec![],
                ..dimension()
            };
            let drawing = Drawing {
                records: vec![dim, mark, tag],
                ..Default::default()
            };
            let render = |options| {
                draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    options,
                )
            };
            let out = render(Options::default());
            let arrow = out
                .shapes
                .iter()
                .find_map(|shape| match shape {
                    Shape::Path(path) if path.points.len() == 3 => Some(&path.points),
                    _ => None,
                })
                .unwrap();
            let near_wing = arrow[1].lerp(arrow[2], 0.1).lerp(arrow[0], 0.1);
            assert!((near_wing.y - arrow[0].y).abs() > PICK_RADIUS);
            assert_eq!(out.hit_at(near_wing), Some(0));
            assert_eq!(out.hit_at(pos2(400., 480.)), Some(1));
            assert_eq!(out.hit_at(pos2(407., 480.)), Some(1));
            assert_eq!(out.hit_at(pos2(410., 480.)), None);
            assert_eq!(out.hit_at(pos2(560., 480.)), Some(2));
            assert_eq!(out.hit_at(pos2(616., 480.)), Some(2));
            let no_leaders = render(Options {
                kinds: super::super::ALL_KINDS & !Kind::Leader.bit(),
                ..Default::default()
            });
            assert_eq!(no_leaders.hit_at(pos2(616., 480.)), None);
            assert_eq!(no_leaders.hit_at(pos2(700., 480.)), Some(2));
        });
    }

    #[test]
    fn spatial_dimensions_use_other_side_and_other_end_without_moving_endpoints() {
        with_context(|ctx| {
            let render = |r, avoid: &[Rect], spatial| {
                draw(
                    &THEME,
                    &Drawing {
                        records: vec![r],
                        ..Default::default()
                    },
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    avoid,
                    Options {
                        spatial,
                        ..Default::default()
                    },
                )
            };
            let top = Rect::from_min_max(Pos2::ZERO, pos2(800., 264.));
            let out = render(dimension(), &[top], true);
            assert_eq!(out.visibility, [Visibility::Drawn]);
            assert!(out.targets[0].1.bounds().top() > 269.4);
            assert_eq!(out.hit_at(pos2(400., 269.4)), Some(0));
            let original = render(dimension(), &[top], false);
            assert_eq!(original.visibility, [Visibility::Conflict]);
            for (left, right, anchor, to_left) in
                [(0.75, 0.98, 0.4, true), (-0.98, -0.75, -0.4, false)]
            {
                let mut r = dimension();
                r.label.as_mut().unwrap().anchor[0] = anchor;
                if let Presentation::Linear {
                    running: Some(run),
                    small,
                    ..
                } = &mut r.presentation
                {
                    run.roots[0][0] = left;
                    run.roots[1][0] = right;
                    *small = true;
                }
                let out = render(r, &[], true);
                assert_eq!(out.visibility, [Visibility::Drawn]);
                let rect = out.targets[0].1.bounds();
                assert!(screen().contains_rect(rect));
                assert!(if to_left {
                    rect.right() < 400. * (1. + left)
                } else {
                    rect.left() > 400. * (1. + right)
                });
                for x in [left, right] {
                    assert_eq!(out.hit_at(pos2(400. * (1. + x), 269.4)), Some(0));
                }
            }
        });
    }

    #[test]
    fn focus_keeps_the_selected_value_on_the_visible_side_of_a_short_dimension() {
        with_context(|ctx| {
            let mut r = dimension();
            r.height_mm = Some(0.45);
            r.label.as_mut().unwrap().text = "1834.19".into();
            if let Presentation::Linear {
                running: Some(run),
                small,
                ..
            } = &mut r.presentation
            {
                run.roots = [[0.55, 0., 0.5], [0.82, 0., 0.5]];
                *small = true;
            }
            let drawing = Drawing {
                records: vec![r],
                ..Default::default()
            };
            let panel = Rect::from_min_max(Pos2::ZERO, pos2(800., 120.));
            let out = draw(
                &THEME,
                &drawing,
                &projection(),
                &ctx.debug_painter(),
                screen(),
                uv(),
                &[panel],
                Options {
                    selected: Some(0),
                    ..Default::default()
                },
            );
            assert_eq!((out.counts().drawn, out.counts().hidden()), (1, 0));
            let face = out.targets[0].1;
            assert!(screen().contains_rect(face.bounds()) && !panel.intersects(face.bounds()));
            assert!(face.half.y < MAX_HEIGHT);
            assert!(
                out.shapes
                    .iter()
                    .any(|s| matches!(s, Shape::Text(t) if t.galley.text() == "1834.19"))
            );
            assert!(
                out.shapes
                    .iter()
                    .any(|s| matches!(s, Shape::LineSegment {points, stroke}
                if stroke.color == THEME.accent_strong && points[0].distance(pos2(620.,123.)) < 0.01))
            );
        });
    }

    #[test]
    fn focused_angle_stays_by_its_arc_even_on_a_large_pipe() {
        with_context(|ctx| {
            let mut host = dimension();
            host.kind = Kind::Angle;
            host.category = Kind::Angle;
            host.presentation = Presentation::Angle {
                center: [0., 0., 0.5],
                arc_segments: 1,
            };
            host.lines = vec![Line {
                from: [-0.02, 0.03, 0.5],
                to: [0.02, 0.03, 0.5],
            }];
            host.label = Some(Label {
                text: "44.5°".into(),
                anchor: [0., 0.04, 0.5],
            });
            let drawing = Drawing {
                records: vec![host],
                ..Default::default()
            };
            let render = |obstacles_mm, avoid: &[Rect]| {
                draw(
                    &THEME,
                    &drawing,
                    &Projection {
                        obstacles_mm,
                        ..projection()
                    },
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    avoid,
                    Options {
                        selected: Some(0),
                        ..Default::default()
                    },
                )
                .targets[0]
                    .1
            };
            let unobstructed = render(Arc::default(), &[]);
            let pipe = Arc::new(vec![[[-0.6, -0.8, 0.1], [0.6, 0.2, 0.9]]]);
            let focused = render(pipe.clone(), &[]);
            assert_eq!(focused.center, unobstructed.center);
            let control = focused.bounds();
            assert!(!render(pipe, &[control]).bounds().intersects(control));
        });
    }

    #[test]
    fn small_angle_keeps_its_arc_clear_and_brings_both_direction_notes_into_focus() {
        with_context(|ctx| {
            let at = |x, y| [x, y, 50.];
            let mut host = dimension();
            host.kind = Kind::Angle;
            host.category = Kind::Angle;
            host.detail = true;
            host.height_mm = Some(4.);
            host.label = Some(Label {
                text: "44.5°".into(),
                anchor: at(0., 5.),
            });
            host.presentation = Presentation::Angle {
                center: at(0., 0.),
                arc_segments: 2,
            };
            host.lines = vec![
                Line {
                    from: at(-2., 3.),
                    to: at(0., 4.),
                },
                Line {
                    from: at(0., 4.),
                    to: at(2., 3.),
                },
                Line {
                    from: at(0., 0.),
                    to: at(-3., 5.),
                },
                Line {
                    from: at(0., 0.),
                    to: at(3., 5.),
                },
            ];
            let note = |text: &str, x| {
                let mut r = host.clone();
                r.id = text.into();
                r.kind = Kind::Text;
                r.companion_of = Some(host.id.clone());
                r.lines.clear();
                r.presentation = Presentation::Plain;
                r.label = Some(Label {
                    text: text.into(),
                    anchor: at(x, 6.),
                });
                r
            };
            let drawing = Drawing {
                records: vec![note("-X", -2.), note("-X 44.5° Y", 2.), host],
                ..Default::default()
            };
            let render = |opts| {
                draw(
                    &THEME,
                    &drawing,
                    &mm_projection(0.5),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    opts,
                )
            };
            for i in 0..3 {
                let out = render(Options {
                    selected: Some(i),
                    ..Default::default()
                });
                assert_eq!(out.visibility, [Visibility::Drawn; 3]);
                assert_eq!(out.targets.last().unwrap().0, i);
                for (index, mut face) in out.targets.iter().copied() {
                    if index == 2 {
                        assert_eq!(face.right, Vec2::X);
                    }
                    assert_eq!(out.hit_at(face.center), Some(index));
                    face.half += Vec2::splat(3.);
                    assert!(!out.shapes.iter().any(|shape|
                        matches!(shape, Shape::LineSegment {points, ..} if face.crosses(*points))));
                }
            }
            let hidden = render(Options {
                selected: Some(2),
                hidden: Arc::new([0].into()),
                ..Default::default()
            });
            assert_eq!(hidden.visibility[0], Visibility::Suppressed);
            let flat = render(Options {
                spatial: false,
                lod: false,
                selected: Some(2),
                ..Default::default()
            });
            assert_eq!(flat.targets.last().unwrap().1.center, pos2(400., 292.5));
        });
    }

    #[test]
    fn selected_note_promotes_its_parent_and_stays_on_top_when_lod_is_off() {
        with_context(|ctx| {
            let mut host = dimension();
            host.detail = true;
            let mut note = host.clone();
            note.kind = Kind::Text;
            note.category = Kind::Text;
            note.id = "note".into();
            note.companion_of = Some(host.id.clone());
            note.presentation = Presentation::Plain;
            note.lines.clear();
            note.label.as_mut().unwrap().anchor[0] = 0.3;
            let mut other = note.clone();
            other.id = "other".into();
            other.detail = false;
            other.companion_of = None;
            let drawing = Drawing {
                records: vec![note, other, host]
                    .into_iter()
                    .map(in_millimetres)
                    .collect(),
                ..Default::default()
            };
            let render = |spatial, lod| {
                draw(
                    &THEME,
                    &drawing,
                    &mm_projection(1.),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    Options {
                        selected: Some(0),
                        spatial,
                        lod,
                        ..Default::default()
                    },
                )
            };
            let out = render(true, true);
            assert!(out.targets.iter().any(|(i, _)| *i == 2));
            assert_eq!(out.targets.last().unwrap().0, 0);
            let flat = render(false, false);
            assert_eq!(flat.hit_at(pos2(520., 240.)), Some(0));
        });
    }

    #[test]
    fn true_3d_moves_the_line_and_flips_short_arrows_without_changing_the_value() {
        with_context(|ctx| {
            let painter = ctx.debug_painter();
            let p = Projector::new(&projection(), screen(), uv());
            let r = dimension();
            let item = original(&p, &painter, &r, &Options::default());
            let cap = item.caption.unwrap();
            assert_eq!(cap.galley.text(), "1000");
            assert_eq!(item.lines.len(), 3);
            assert_eq!(item.symbols.len(), 2);
            assert!((item.lines[0][0].y - 269.4).abs() < 0.02);
            assert!(cap.face.center.y < item.lines[0][0].y);
            let flat = original(
                &p,
                &painter,
                &r,
                &Options {
                    spatial: false,
                    ..Default::default()
                },
            );
            assert_eq!(flat.lines[0][0].y, 240.);
            assert_eq!(flat.caption.unwrap().face.center, pos2(400., 240.));
            let mut short = r.clone();
            if let Presentation::Linear {
                running: Some(run),
                small,
                ..
            } = &mut short.presentation
            {
                run.roots[1][0] = -0.47;
                *small = true;
            }
            let item = original(&p, &painter, &short, &Options::default());
            assert_eq!(item.lines.len(), 5);
            assert!(!item.lod);
            assert!(item.caption.unwrap().face.center.x > item.lines[0][1].x);
        });
    }

    #[test]
    fn tiny_source_text_near_gate_is_independent_of_drawn_size() {
        assert!(distant(0.4, 8.99));
        assert!(!distant(0.4, 9.));
        assert!(short_line(10., 32., false, Some(1.), 8.99));
        assert!(!short_line(10., 32., false, Some(1.), 9.));
        assert!(short_line(10., 32., false, Some(2.), 9.));
        assert!(short_line(10., 32., false, None, 9.));
    }

    #[test]
    fn offscreen_value_does_not_hide_visible_dimension_line_and_selection_recovers_it() {
        with_context(|ctx| {
            let mut r = dimension();
            if let Presentation::Linear {
                running: Some(run), ..
            } = &mut r.presentation
            {
                run.roots[0][0] = -8.;
            }
            let drawing = Drawing {
                records: vec![r],
                ..Default::default()
            };
            for selected in [None, Some(0)] {
                let out = draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    Options {
                        selected,
                        ..Default::default()
                    },
                );
                assert_eq!(out.visibility, [Visibility::Drawn]);
                assert_eq!(out.targets.len(), usize::from(selected.is_some()));
                assert!(out.shapes.iter().any(
                    |s| matches!(s, Shape::LineSegment { points, .. } if points[0].x.abs() < 0.01)
                ));
                assert_eq!(
                    out.shapes
                        .iter()
                        .filter(|s| matches!(s, Shape::Path(path) if path.points.len() == 3))
                        .count(),
                    1
                );
            }
        });
    }

    #[test]
    fn lod_recovers_short_dimensions_and_details_on_zoom() {
        with_context(|ctx| {
            let painter = ctx.debug_painter();
            let mut short = dimension();
            if let Presentation::Linear {
                running: Some(run), ..
            } = &mut short.presentation
            {
                run.roots = [[-0.02, 0., 0.5], [0.02, 0., 0.5]];
            }
            let mut text = dimension();
            text.kind = Kind::Text;
            text.category = Kind::Text;
            text.id = "detail".into();
            text.detail = true;
            text.presentation = Presentation::Plain;
            text.label.as_mut().unwrap().anchor = [0., -0.12, 0.5];
            text.lines.clear();
            let mut long = dimension();
            long.id = "long".into();
            if let Presentation::Linear {
                running: Some(run), ..
            } = &mut long.presentation
            {
                run.roots = [[-0.18, 0.16, 0.5], [0.18, 0.16, 0.5]];
            }
            let drawing = Drawing {
                records: vec![
                    in_millimetres(short),
                    in_millimetres(text),
                    in_millimetres(long),
                ],
                ..Default::default()
            };
            let render = |scale: f32, lod: bool| {
                let proj = mm_projection(scale);
                draw(
                    &THEME,
                    &drawing,
                    &proj,
                    &painter,
                    screen(),
                    uv(),
                    &[],
                    Options {
                        lod,
                        ..Default::default()
                    },
                )
            };
            assert_eq!(
                render(1., true).visibility,
                [Visibility::Short, Visibility::Distant, Visibility::Drawn]
            );
            assert_eq!(render(1., false).counts().drawn, 3);
            assert_eq!(render(4., true).counts().drawn, 3);
        });
    }

    #[test]
    fn branch_recovers_one_reading_without_overriding_visibility() {
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/lod.json")).unwrap();
        let row = &data["short"];
        let n = |key: &str| row[key].as_f64().unwrap() as f32;
        with_context(|ctx| {
            let view = Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.));
            let scale = 1. / (200. * n("mmPerPixel"));
            let proj = Projection {
                clip_from_mm: Mat4::from_scale(Vec3::new(scale, scale, 0.001)).to_cols_array_2d(),
                ..projection()
            };
            let make = |id: &str, length: f32, secondary: bool| {
                let mut r = dimension();
                r.height_mm = Some(n("heightMm"));
                r.id = id.into();
                r.label = Some(Label {
                    anchor: [0., 20., 10.],
                    text: row["text"].as_str().unwrap().into(),
                });
                r.lines = vec![Line {
                    from: [-length / 2., 20., 10.],
                    to: [length / 2., 20., 10.],
                }];
                r.presentation = Presentation::Linear {
                    running: Some(Running {
                        roots: [[-length / 2., 0., 10.], [length / 2., 0., 10.]],
                        direction: [0., 1., 0.],
                        surface_mm: 0.,
                        row: 0.,
                        height_mm: n("heightMm"),
                    }),
                    arrow_count: 0,
                    small: false,
                    secondary,
                };
                r
            };
            let render = |records, options, avoid: &[Rect]| {
                draw(
                    &THEME,
                    &Drawing {
                        records,
                        ..Default::default()
                    },
                    &proj,
                    &ctx.debug_painter(),
                    view,
                    uv(),
                    avoid,
                    options,
                )
            };
            let a = make("a", n("lengthMm"), false);
            let b = make("b", n("lengthMm"), false);
            let c = make("c", 25., false);
            let one = render(vec![a.clone()], Options::default(), &[]);
            assert_eq!(one.visibility, [Visibility::Drawn]);
            assert!(
                one.shapes
                    .iter()
                    .any(|s| matches!(s,Shape::Text(t) if t.galley.text() == "50"))
            );
            assert_eq!(
                render(vec![b.clone(), c, a.clone()], Options::default(), &[]).visibility,
                [Visibility::Short, Visibility::Short, Visibility::Drawn]
            );
            assert_eq!(
                render(vec![a.clone(), b], Options::default(), &[]).visibility,
                [Visibility::Drawn, Visibility::Short]
            );
            let atta = make("atta", 55., true);
            assert_eq!(
                render(vec![atta.clone()], Options::default(), &[]).visibility,
                [Visibility::Drawn]
            );
            let hidden = Options {
                hidden: Arc::new([0].into()),
                ..Default::default()
            };
            assert_eq!(
                render(vec![a.clone(), atta], hidden, &[]).visibility,
                [Visibility::Suppressed, Visibility::Short]
            );
            assert_eq!(
                render(vec![a], Options::default(), &[view]).counts().drawn,
                0
            );
        });
    }

    #[test]
    fn pipe_detail_uses_the_near_end_of_a_long_leader() {
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/lod.json")).unwrap();
        let row = &data["leader"];
        let n = |key: &str| row[key].as_f64().unwrap() as f32;
        with_context(|ctx| {
            let mut r = dimension();
            r.kind = Kind::Tag;
            r.category = Kind::Tag;
            r.id = "p:tag:branch-name".into();
            r.detail = true;
            r.height_mm = Some(n("heightMm"));
            r.label = Some(Label {
                anchor: [50., 0., 200. * n("mmPerPixel")],
                text: row["text"].as_str().unwrap().into(),
            });
            r.lines.clear();
            r.presentation = Presentation::Tag {
                style: TagStyle::Pill,
                target: Some([0., 0., 200. * n("targetMmPerPixel")]),
                away: None,
                weld_point: None,
            };
            let view = Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.));
            let proj = Projection {
                clip_from_mm: [
                    [1., 0., 0., 0.],
                    [0., 1., 0., 0.],
                    [0., 0., 0.5, 1.],
                    [0., 0., 0., 0.],
                ],
                ..projection()
            };
            let out = draw(
                &THEME,
                &Drawing {
                    records: vec![r],
                    ..Default::default()
                },
                &proj,
                &ctx.debug_painter(),
                view,
                uv(),
                &[],
                Options::default(),
            );
            assert_eq!(out.visibility, [Visibility::Drawn]);
            assert!(
                out.shapes
                    .iter()
                    .any(|s| matches!(s,Shape::Text(t) if t.galley.text()=="LV"))
            );
        });
    }

    #[test]
    fn blocked_leader_keeps_its_color_without_lod_and_counts_once() {
        with_context(|ctx| {
            let mut leader = dimension();
            leader.kind = Kind::Leader;
            leader.category = Kind::Leader;
            leader.presentation = Presentation::Plain;
            let drawing = Drawing {
                records: vec![leader],
                ..Default::default()
            };
            for lod in [false, true] {
                let result = draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[screen()],
                    Options {
                        lod,
                        ..Default::default()
                    },
                );
                assert_eq!(
                    (
                        result.counts().drawn,
                        result.counts().hidden(),
                        result.counts().conflicts
                    ),
                    (0, 1, 1)
                );
                if lod {
                    assert!(result.shapes.is_empty());
                } else {
                    assert!(
                        matches!(result.shapes.as_slice(), [Shape::LineSegment { stroke, .. }] if stroke.color == THEME.text_secondary)
                    );
                }
            }
        });
    }

    #[test]
    fn clipped_endpoints_do_not_receive_arrowheads_or_fall_back_to_original_geometry() {
        with_context(|ctx| {
            let mut r = dimension();
            if let Presentation::Linear {
                running: Some(run), ..
            } = &mut r.presentation
            {
                run.roots[0][2] = -0.5;
            }
            let p = Projector::new(&projection(), screen(), uv());
            let item = original(&p, &ctx.debug_painter(), &r, &Options::default());
            assert!(!item.lines.is_empty());
            assert!(item.symbols.is_empty());
            assert!(
                item.lines
                    .iter()
                    .flatten()
                    .all(|pt| pt.is_finite() && screen().contains(*pt))
            );
            assert!(item.lines[0][0].x >= 399.9);
        });
    }

    #[test]
    fn companions_are_removed_with_their_host_and_shift_with_its_value() {
        with_context(|ctx| {
            let host = dimension();
            let mut note = host.clone();
            note.kind = Kind::Text;
            note.category = Kind::Text;
            note.presentation = Presentation::Plain;
            note.id = "note".into();
            note.companion_of = Some("a".into());
            note.lines.clear();
            note.label = Some(Label {
                anchor: [0.3, 0.2, 0.5],
                text: "+50".into(),
            });
            let drawing = Drawing {
                records: vec![note, host],
                ..Default::default()
            };
            let render = |kinds| {
                draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    Options {
                        kinds,
                        ..Default::default()
                    },
                )
            };
            let only_note = render(Kind::Text.bit());
            assert_eq!(
                (
                    only_note.counts().drawn,
                    only_note.counts().hidden(),
                    only_note.counts().filtered
                ),
                (0, 2, 1)
            );
            let together = render(Kind::Text.bit() | Kind::Linear.bit());
            assert_eq!(together.counts().drawn, 2);
            let centers: Vec<_> = together
                .shapes
                .iter()
                .filter_map(|s| match s {
                    Shape::Text(t) if t.override_text_color.is_none() => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(centers.len(), 2);
            assert!((centers[1] - centers[0] - vec2(120., 0.)).length() < 0.05);
        });
    }

    #[test]
    fn elevation_pills_only_show_pe_at_distance_and_restore_details_on_selection_or_zoom() {
        with_context(|ctx| {
            let mut tag = in_millimetres(dimension());
            tag.kind = Kind::Tag;
            tag.category = Kind::Tag;
            tag.presentation = Presentation::Tag {
                style: TagStyle::Pill,
                target: Some([0., 0., 50.]),
                away: None,
                weld_point: None,
            };
            tag.lines.clear();
            let render = |text: &str, zoom, selected, lod| {
                let mut r = tag.clone();
                r.label.as_mut().unwrap().text = text.into();
                let drawing = Drawing {
                    records: vec![r],
                    ..Default::default()
                };
                let out = draw(
                    &THEME,
                    &drawing,
                    &mm_projection(zoom),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    Options {
                        selected,
                        lod,
                        ..Default::default()
                    },
                );
                let caption = out.shapes.iter().find_map(|shape| match shape {
                    Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                });
                (out.visibility[0], caption, out.shapes.len())
            };
            let text = "89.75°\nPE +13293";
            assert_eq!(render(text, 1., None, true).1.as_deref(), Some("PE +13293"));
            assert_eq!(
                render("89.75°", 1., None, true),
                (Visibility::Distant, None, 0)
            );
            assert_eq!(
                render("PEEK", 1., None, true),
                (Visibility::Distant, None, 0)
            );
            for (zoom, selected, lod) in [(1., Some(0), true), (1., None, false), (3.1, None, true)]
            {
                assert_eq!(render(text, zoom, selected, lod).1.as_deref(), Some(text));
                assert_eq!(render("89.75°", zoom, selected, lod).0, Visibility::Drawn);
            }
        });
    }

    #[test]
    fn flat_multiline_tag_stays_centered_at_the_solver_position() {
        with_context(|ctx| {
            let mut tag = dimension();
            tag.kind = Kind::Tag;
            tag.category = Kind::Tag;
            tag.presentation = Presentation::Tag {
                style: TagStyle::Card,
                target: None,
                away: None,
                weld_point: None,
            };
            tag.lines.clear();
            tag.text_up = Some([0., 1., 0.]);
            let label = tag.label.as_mut().unwrap();
            label.text = "X 1\nY 2\nPE 3".into();
            let p = Projector::new(&projection(), screen(), uv());
            let center = p.point(label.anchor.into()).unwrap();
            let options = Options {
                spatial: false,
                ..Default::default()
            };
            let item = original(&p, &ctx.debug_painter(), &tag, &options);
            let cap = item.caption.unwrap();
            assert_eq!(cap.face.center, center);
            assert_eq!(cap.rows.len(), 2);
            assert!(cap.step.y > 0. && cap.step.x.abs() < 0.01);
            let mut shapes = vec![];
            cap.draw(&THEME, &mut shapes, false);
            let positions: Vec<_> = shapes
                .iter()
                .filter_map(|s| match s {
                    Shape::Text(t) => Some(t.pos + t.galley.size() * 0.5),
                    _ => None,
                })
                .collect();
            assert_eq!(positions.len(), 3);
            assert!(positions[0].y < center.y && positions[2].y > center.y);
            assert!((positions[0].lerp(positions[2], 0.5) - center).length() < 0.01);
        });
    }

    #[test]
    fn flat_text_preserves_row_order_on_oblique_flipped_and_edge_on_planes() {
        with_context(|ctx| {
            for (up, step) in [
                (vec2(6., -12.), vec2(-7.2, 14.4)),
                (vec2(-6., 12.), vec2(-7.2, 14.4)),
                (vec2(12., 0.01), vec2(0., 14.4)),
            ] {
                let cap = Caption::block(
                    &ctx.debug_painter(),
                    "A\n\nB",
                    12.,
                    Pos2::ZERO,
                    -Vec2::X,
                    Some(up),
                );
                assert_eq!(cap.rows.len(), 1);
                assert!((cap.step - step).length() < 0.01);
                assert!(cap.face.half.x >= (cap.galley.size().x + step.x.abs()) * 0.5);
            }
        });
    }

    #[test]
    fn tag_leaders_avoid_crossings_and_long_detours_but_can_share_an_anchor() {
        let diagonal = [pos2(10., 10.), pos2(90., 90.)];
        assert!(leaders_cross(diagonal, [pos2(90., 10.), pos2(10., 90.)]));
        assert!(!leaders_cross(diagonal, [diagonal[0], pos2(10., 90.)]));
        assert!(!leaders_cross(diagonal, [pos2(95., 95.), pos2(100., 100.)]));
        with_context(|ctx| {
            let tag = |id: &str, x, label_x| Record {
                id: id.into(),
                kind: Kind::Tag,
                category: Kind::Tag,
                presentation: Presentation::Tag {
                    style: TagStyle::Frame,
                    target: Some([x, 0., 0.5]),
                    away: None,
                    weld_point: None,
                },
                label: Some(Label {
                    anchor: [label_x, 0.2, 0.5],
                    text: id.into(),
                }),
                lines: vec![],
                ..dimension()
            };
            let drawing = Drawing {
                records: vec![
                    tag("a", -0.06, 0.06),
                    tag("b", 0.06, -0.06),
                    tag("c", 0.6, -0.9),
                ],
                ..Default::default()
            };
            let out = draw(
                &THEME,
                &drawing,
                &projection(),
                &ctx.debug_painter(),
                screen(),
                uv(),
                &[],
                Options::default(),
            );
            let lines: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| match s {
                    Shape::LineSegment { points, .. } => Some(*points),
                    _ => None,
                })
                .collect();
            assert_eq!(lines.len(), 3);
            assert!(!leaders_cross(lines[0], lines[1]));
            assert!(lines[2][0].distance(lines[2][1]) < 110.);
            assert_eq!(out.hit_at(lines[2][0].lerp(lines[2][1], 0.5)), Some(2));
        });
    }

    #[test]
    fn a_weld_label_avoids_the_projected_pipe_without_blocking_its_entire_box() {
        let mut obstacles = Obstacles::default();
        obstacles
            .pipes
            .push(([pos2(40., 40.), pos2(220., 220.)], 6.));
        let label = |x, y| Footprint::rect(Rect::from_center_size(pos2(x, y), vec2(30., 18.)));
        assert!(obstacles.model_overlap(label(130., 130.)) > 0.);
        assert!(obstacles.model_overlap(label(130., 158.)) > 0.);
        assert_eq!(obstacles.model_overlap(label(70., 190.)), 0.);
        assert_eq!(obstacles.model_overlap(label(270., 270.)), 0.);
    }

    #[test]
    fn crowded_weld_numbers_keep_their_leaders_clear_and_pickable() {
        with_context(|ctx| {
            // 密排的焊点和阀门，右上是连接卡，左下是尺寸文字占用的区域。
            let points = [
                (390., 314.),
                (403., 306.),
                (411., 302.),
                (412., 293.),
                (425., 285.),
                (444., 284.),
                (450., 280.),
                (463., 277.),
                (472., 269.),
                (488., 260.),
                (496., 257.),
            ];
            let records = points
                .into_iter()
                .enumerate()
                .map(|(i, (x, y))| {
                    let at = [x / 400. - 1., 1. - y / 300., 0.5];
                    let mut tag = dimension();
                    tag.id = format!("weld-{i:02}");
                    tag.kind = Kind::Tag;
                    tag.category = Kind::Tag;
                    tag.presentation = Presentation::Tag {
                        style: TagStyle::Frame,
                        target: None,
                        away: None,
                        weld_point: Some(at),
                    };
                    tag.label = Some(Label {
                        text: format!("A{}", 11 + i),
                        anchor: at,
                    });
                    tag.lines.clear();
                    tag
                })
                .collect();
            let drawing = Drawing {
                records,
                ..Default::default()
            };
            let avoid = [
                Rect::from_min_max(pos2(434., 193.), pos2(595., 249.)),
                Rect::from_min_max(pos2(310., 320.), pos2(415., 360.)),
                Rect::from_min_max(pos2(389., 226.), pos2(418., 269.)),
            ];
            let render = |options| {
                draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &avoid,
                    options,
                )
            };
            let out = render(Options::default());
            assert_eq!(out.counts().drawn, points.len());
            let lines: Vec<_> = out
                .shapes
                .iter()
                .zip(&out.geometry_owners)
                .filter_map(|(shape, &id)| match shape {
                    Shape::LineSegment { points, .. } => Some((id, *points)),
                    _ => None,
                })
                .collect();
            assert_eq!(lines.len(), points.len());
            let mut crossings = 0;
            for (i, &(id, line)) in lines.iter().enumerate() {
                crossings += lines[..i]
                    .iter()
                    .filter(|(_, other)| leaders_cross(line, *other))
                    .count();
                let (x, y) = points[id];
                assert!(line[0].distance(pos2(x, y)) < 0.01);
                for &(owner, face) in &out.targets {
                    assert!(
                        !face.bounds().contains(line[0]),
                        "label {owner} covers weld {id}"
                    );
                    if owner != id {
                        assert!(!face.crosses(line), "label {owner} covers leader {id}");
                    }
                }
                assert!(
                    avoid.iter().all(|&b| !stroke_hits(b, line)),
                    "leader {id} crosses a control"
                );
                assert_eq!(
                    out.hit_at(line[0].lerp(line[1], 0.7)),
                    Some(id),
                    "{lines:?}"
                );
            }
            assert_eq!(crossings, 0, "{lines:?}");
            let hidden = render(Options {
                kinds: super::super::ALL_KINDS & !Kind::Leader.bit(),
                ..Default::default()
            });
            assert!(hidden.geometry_owners.is_empty());
            assert_eq!(hidden.counts().drawn, points.len());
        });
    }

    #[test]
    fn open_end_card_follows_the_pipe_unless_the_axis_is_end_on() {
        with_context(|ctx| {
            let mut card = dimension();
            card.kind = Kind::Tag;
            card.category = Kind::Tag;
            card.label.as_mut().unwrap().anchor = [0.5, 0., 0.5];
            for (away, left) in [([-1., 0., 0.], true), ([0., 0., 1.], false)] {
                card.presentation = Presentation::Tag {
                    style: TagStyle::Card,
                    target: Some([0., 0., 0.5]),
                    away: Some(away),
                    weld_point: None,
                };
                let drawing = Drawing {
                    records: vec![card.clone()],
                    ..Default::default()
                };
                let out = draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    Options::default(),
                );
                assert_eq!(out.targets[0].1.center.x < screen().center().x, left);
            }
        });
    }

    #[test]
    fn tag_leaders_and_dots_are_painted_before_all_cards_even_when_selected() {
        with_context(|ctx| {
            let mut drawing = Drawing::default();
            for (id, x) in [("a", -0.3), ("b", 0.3)] {
                let mut tag = dimension();
                tag.id = id.to_owned();
                tag.kind = Kind::Tag;
                tag.category = Kind::Tag;
                tag.presentation = Presentation::Tag {
                    style: TagStyle::Card,
                    target: Some([x, 0., 0.5]),
                    away: None,
                    weld_point: None,
                };
                tag.lines.clear();
                drawing.records.push(tag);
            }
            for selected in [None, Some(0), Some(1)] {
                let out = draw(
                    &THEME,
                    &drawing,
                    &projection(),
                    &ctx.debug_painter(),
                    screen(),
                    uv(),
                    &[],
                    Options {
                        selected,
                        ..Default::default()
                    },
                );
                assert_eq!(out.counts().drawn, 2);
                let mut leaders = 0;
                let mut dots = 0;
                for shape in out
                    .shapes
                    .iter()
                    .take_while(|s| !matches!(s, Shape::Rect(_)))
                {
                    match shape {
                        Shape::LineSegment { .. } => leaders += 1,
                        Shape::Circle(_) => dots += 1,
                        _ => {}
                    }
                }
                assert_eq!((leaders, dots), (2, 2), "selected = {selected:?}");
                if let Some(index) = selected {
                    assert_eq!(out.targets.last().unwrap().0, index);
                }
            }
        });
    }

    #[test]
    fn filters_are_local_and_competing_tags_move_with_their_leaders() {
        with_context(|ctx| {
            let painter = ctx.debug_painter();
            let mut drawing = Drawing::default();
            for id in ["b", "a"] {
                let mut tag = dimension();
                tag.id = id.to_owned();
                tag.kind = Kind::Tag;
                tag.category = Kind::Tag;
                tag.presentation = Presentation::Tag {
                    style: TagStyle::Frame,
                    target: Some([0., 0., 0.5]),
                    away: None,
                    weld_point: None,
                };
                tag.lines.clear();
                drawing.records.push(tag);
            }
            let result = draw(
                &THEME,
                &drawing,
                &projection(),
                &painter,
                screen(),
                uv(),
                &[],
                Options::default(),
            );
            assert_eq!(result.counts().drawn, 2);
            let bodies: Vec<_> = result
                .shapes
                .iter()
                .filter_map(|s| match s {
                    Shape::Rect(r) if r.fill == THEME.bg_elevated => Some(r.rect),
                    _ => None,
                })
                .collect();
            assert_eq!(bodies.len(), 2);
            assert!(!bodies[0].intersects(bodies[1]));
            let filtered = draw(
                &THEME,
                &drawing,
                &projection(),
                &painter,
                screen(),
                uv(),
                &[],
                Options {
                    kinds: Kind::Linear.bit(),
                    ..Default::default()
                },
            );
            assert_eq!(
                (filtered.counts().drawn, filtered.counts().filtered),
                (0, 2)
            );
            assert!(filtered.shapes.is_empty());
        });
    }
}
