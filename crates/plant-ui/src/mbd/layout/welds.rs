//! 屏幕上挤在一起的焊号按焊点顺序外排。每次只尝试一个小组，
//! 找不到整组都能看清的位置时，仍由普通标签布局逐条处理。
use super::*;

pub(super) struct Weld {
    pub index: usize,
    pub at: Pos2,
    pub caption: Caption,
}

#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub index: usize,
    pub rect: Rect,
    line: [Pos2; 2],
}

impl Slot {
    fn conflicts(&self, other: &Self) -> bool {
        self.rect.expand(4.).intersects(other.rect)
            || stroke_hits(self.rect.expand(1.), other.line)
            || stroke_hits(other.rect.expand(1.), self.line)
            || leaders_cross(self.line, other.line)
    }
}

pub(super) fn groups(mut welds: Vec<Weld>) -> Vec<Vec<Weld>> {
    // 36 点约为三字符焊号的宽度。限制组大小，避免长管转成端视图时搜索范围过大。
    let mut result = Vec::new();
    welds.reverse();
    while let Some(seed) = welds.pop() {
        let mut group = vec![seed];
        let mut i = 0;
        while i < group.len() && group.len() < 12 {
            let mut j = welds.len();
            while j > 0 && group.len() < 12 {
                j -= 1;
                if group[i].at.distance_sq(welds[j].at) <= 36. * 36. {
                    group.push(welds.remove(j));
                }
            }
            i += 1;
        }
        result.push(group);
    }
    result
}

fn row(
    welds: &[Weld],
    size: Vec2,
    view: Rect,
    obstacles: &Obstacles,
    taken: &[Slot],
) -> Option<(f32, Vec<Slot>)> {
    let mut bounds = Rect::NOTHING;
    for w in welds {
        bounds.extend_with(w.at);
    }
    let mid = (welds.len() - 1) as f32 * 0.5;
    let mut order: Vec<_> = welds.iter().collect();
    let mut best = f32::INFINITY;
    let mut result = Vec::new();
    let mut candidate = Vec::with_capacity(order.len());
    for (axis, normal) in [(Vec2::X, Vec2::Y), (Vec2::Y, Vec2::X)] {
        order.sort_by(|a, b| {
            a.at.to_vec2()
                .dot(axis)
                .total_cmp(&b.at.to_vec2().dot(axis))
        });
        let stride = size.dot(axis) + 6.;
        let span = (bounds.size() + size).dot(normal) * 0.5;
        for side in [-1., 1.] {
            for distance in [44., 74., 110.] {
                let center = bounds.center() + normal * (side * (span + distance));
                'shift: for shift in [0., -1., 1., -2., 2., -3., 3.] {
                    let mut score = 0.;
                    candidate.clear();
                    for (i, w) in order.iter().enumerate() {
                        let pos = center + axis * ((i as f32 - mid + shift) * stride);
                        let rect = Rect::from_center_size(pos, size);
                        if !view.contains_rect(rect.expand(2.)) {
                            continue 'shift;
                        }
                        let line = [w.at, body_edge(rect, w.at)];
                        let slot = Slot {
                            index: w.index,
                            rect,
                            line,
                        };
                        if candidate
                            .iter()
                            .chain(taken)
                            .any(|prev| slot.conflicts(prev))
                        {
                            continue 'shift;
                        }
                        let body = Footprint::rect(rect.expand(2.));
                        if obstacles
                            .controls
                            .iter()
                            .chain(&obstacles.text)
                            .any(|b| b.overlaps(body) || b.crosses(line))
                            || obstacles.leaders.iter().any(|&other| {
                                stroke_hits(rect, other) || leaders_cross(line, other)
                            })
                        {
                            continue 'shift;
                        }
                        score += w.at.distance(line[1])
                            + obstacles
                                .strokes
                                .iter()
                                .filter(|&&s| stroke_hits(rect, s))
                                .count() as f32
                                * 110.
                            + 3. * obstacles.model_overlap(body)
                            + obstacles
                                .strokes
                                .iter()
                                .filter(|&&s| leaders_cross(line, s))
                                .count() as f32
                                * 14.;
                        if score >= best {
                            continue 'shift;
                        }
                        candidate.push(slot);
                    }
                    best = score;
                    std::mem::swap(&mut result, &mut candidate);
                }
            }
        }
    }
    best.is_finite().then_some((best, result))
}

pub(super) fn arrange(welds: &mut [Weld], view: Rect, obstacles: &Obstacles) -> Vec<Slot> {
    if welds.len() < 3 {
        return vec![];
    }
    let mut bounds = Rect::NOTHING;
    let mut size = Vec2::ZERO;
    for weld in welds.iter() {
        bounds.extend_with(weld.at);
        size = size.max(weld.caption.galley.size() + vec2(12., 6.));
    }
    let horizontal = bounds.width() >= bounds.height();
    let coord = |w: &Weld| if horizontal { w.at.x } else { w.at.y };
    welds.sort_by(|a, b| coord(a).total_cmp(&coord(b)));
    let (mut cost, mut result) =
        row(welds, size, view, obstacles, &[]).unwrap_or((f32::INFINITY, vec![]));
    // 单排过长或通道被挡住时，沿跨度较大的方向拆成两排。
    for split in 2..welds.len() - 1 {
        let (left, right) = welds.split_at(split);
        if let Some((a, mut first)) = row(left, size, view, obstacles, &[])
            && a < cost
            && let Some((b, second)) = row(right, size, view, obstacles, &first)
            && a + b < cost
        {
            cost = a + b;
            first.extend(second);
            result = first;
        }
    }
    // 外排按行列方向排序，绘制与点选仍按同一个焊号匹配。
    result.sort_by_key(|slot| slot.index);
    welds.sort_by_key(|w| w.index);
    result
}
