use super::*;
use crate::branch_structure::{Mark, Mode, folded_key};
use std::collections::HashMap;
fn choose(
    view: Rect,
    desired: Rect,
    taken: &[Rect],
    prior: Option<egui::Vec2>,
    priority: u8,
) -> Option<Rect> {
    let valid = |r: Rect| {
        view.shrink(4.).contains_rect(r) && !taken.iter().any(|t| t.expand(2.).intersects(r))
    };
    if let Some(offset) = prior
        && valid(desired.translate(offset))
    {
        return Some(desired.translate(offset));
    }
    if valid(desired) {
        return Some(desired);
    }
    for n in 1..=if priority <= 1 { 14 } else { 5 } {
        let step = n as f32 * (desired.height() + 5.);
        for (x, y) in [
            (0., -1.),
            (0., 1.),
            (-1., 0.),
            (1., 0.),
            (-1., -1.),
            (1., 1.),
            (-1., 1.),
            (1., -1.),
        ] {
            let r = desired.translate(vec2(x * step, y * step));
            if valid(r) {
                return Some(r);
            }
        }
    }
    if priority == 0 {
        let mut y = view.top() + 5.;
        while y + desired.height() < view.bottom() {
            let mut x = view.left() + 5.;
            while x + desired.width() < view.right() {
                let r = Rect::from_min_size(pos2(x, y), desired.size());
                if valid(r) {
                    return Some(r);
                }
                x += 25.;
            }
            y += desired.height() + 3.;
        }
    }
    None
}
pub(super) fn route_labels(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    rect: Rect,
    view: &View3dVm,
    results: &crate::room_range::Results,
    occupied: &[Rect],
    label_bounds: &mut Vec<Rect>,
) {
    let along = &results.along;
    let cache_id = ui.scope_id().with("along-label-positions");
    let mut offsets = ui
        .data(|data| data.get_temp::<HashMap<String, egui::Vec2>>(cache_id))
        .unwrap_or_default();
    let mut next = HashMap::new();
    let mut folded = vec![];
    if along.mode == Mode::All || along.library.current.label_range == crate::route_settings::LabelRange::Nearest || along.report.is_none() {
        dimension_labels(ui, t, d, rect, view, &view.dimension_labels, label_bounds);
    } else {
        let marks = along.visible_marks(&results.scene);
        let mut minima = HashMap::new();
        for (i, _, r) in &marks {
            if !r.pending && *i < along.done {
                let v = minima.entry(&r.kind).or_insert(f32::INFINITY);
                *v = v.min(r.distance_mm);
            }
        }
        let mut map = HashMap::new();
        for (i, j, r) in marks {
            let priority = if along.hover == Some((i, j)) || along.focus == Some(Mark(i, j)) {
                0
            } else if r.intersects
                || along
                    .report
                    .as_ref()
                    .is_some_and(|p| p.truncated || !p.segments[i].warnings.is_empty())
            {
                1
            } else if i >= along.done {
                5
            } else if r.pending {
                4
            } else if minima.get(&r.kind) == Some(&r.distance_mm) {
                2
            } else {
                3
            };
            map.entry(along.text(i, j, r))
                .or_insert_with(Vec::new)
                .push((priority, i, j, r.distance_mm));
        }
        let mut plan = vec![];
        for l in &view.dimension_labels {
            if let Some((priority, i, j, gap)) = map.get_mut(&l.text).and_then(|q| q.pop()) {
                plan.push((priority, gap, Mark(i, j), l));
            } else {
                dimension_labels(ui, t, d, rect, view, std::slice::from_ref(l), label_bounds);
            }
        }
        let uv = cover_uv(rect.size(), view.size);
        let pad = vec2(d.px(3.), d.px(1.));
        let mut taken = occupied.to_vec();
        taken.extend_from_slice(label_bounds);
        plan.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.0.cmp(&b.2.0))
        });
        for (priority, _, mark, l) in plan {
            let Some(at) = texture_uv_to_view(rect, uv, l.uv) else {
                continue;
            };
            let color = if priority == 0 {
                t.accent
            } else if l.text.contains("相交") {
                t.danger
            } else if l.text.contains("待核实") {
                t.warn
            } else {
                t.text_primary
            };
            let galley = ui
                .painter()
                .layout_no_wrap(l.text.clone(), Font::mono_micro(d), color);
            let desired = Align2::CENTER_CENTER
                .anchor_size(at, galley.size())
                .expand2(pad);
            let key = l.text.trim_start_matches("▶ ").to_owned();
            if let Some(r) = choose(rect, desired, &taken, offsets.remove(&key), priority) {
                taken.push(r);
                label_bounds.push(r);
                next.insert(key, r.center() - at);
                if !r.contains(at) {
                    ui.painter()
                        .line_segment([at, r.center()], Stroke::new(1., color.gamma_multiply(0.8)));
                }
                ui.painter()
                    .rect_filled(r, radius::SM, t.bg_elevated.gamma_multiply(0.94));
                ui.painter().galley(r.min + pad, galley, color);
            } else {
                folded.push(mark)
            }
        }
    }
    ui.data_mut(|data| {
        data.insert_temp(folded_key(), folded);
        data.insert_temp(cache_id, next);
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_routes_do_not_cover_hud_or_other_labels() {
        for (width, height) in [(300., 225.), (800., 510.), (1420., 930.)] {
            let frame = Rect::from_min_size(pos2(0., 0.), vec2(width, height));
            let mut taken = vec![Rect::from_min_size(pos2(0., 0.), vec2(130., 80.))];
            let mut hidden = 0;
            for i in 0..500 {
                let rect = Rect::from_center_size(frame.center(), vec2(126., 18.));
                match choose(frame, rect, &taken, None, if i == 0 { 0 } else { 3 }) {
                    Some(x) => {
                        assert!(frame.contains_rect(x));
                        assert!(taken.iter().all(|r| !x.intersects(*r)));
                        taken.push(x);
                    }
                    None => hidden += 1,
                }
            }
            assert!(hidden > 0);
            assert_eq!(taken.len() + hidden, 501);
        }
    }
}
