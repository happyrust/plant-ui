//! Straight runs and common cross-sections. Diameter and insulation evidence
//! belong to the individual segment, never to a whole reducing branch.
use super::*;
use std::collections::HashSet;
#[derive(Clone, Debug)]
pub struct Run {
    pub id: RefU64,
    pub a: V,
    pub b: V,
    pub key: String,
    pub segment: Option<TubeSegment>,
    pub od: Option<f64>,
    pub estimated: bool,
    pub insulation: Option<f64>,
    pub version: Option<(u32, i64)>,
}
impl Run {
    pub fn direction(&self) -> V {
        (self.b - self.a).normalize_or_zero()
    }
    fn interval(&self, u: V) -> [f64; 2] {
        let (a, b) = (u.dot(self.a), u.dot(self.b));
        [a.min(b), a.max(b)]
    }
    fn at(&self, u: V, t: f64) -> V {
        self.a + self.direction() * ((t - self.a.dot(u)) / self.direction().dot(u))
    }
    fn collinear(&self, next: &Self) -> bool {
        let dir = self.direction();
        self.id == next.id
            && [next.a, next.b]
                .iter()
                .all(|p| (*p - self.a).cross(dir).length() <= 1.)
            && match (self.od, next.od) {
                (Some(a), Some(b)) => (a - b).abs() <= 0.001,
                (None, None) => true,
                _ => false,
            }
            && self.insulation == next.insulation
    }
    pub fn parallel(&self, other: &Self) -> bool {
        self.direction().cross(other.direction()).length() <= 0.5_f64.to_radians().sin() + 1e-12
    }
    fn anchor(&self, p: V) -> Anchor {
        let mut a = Anchor::named(self.id, p.into(), format!("直段 {}", self.key));
        a.segment = self.segment.clone();
        a.geom = Geometry::Line(self.a.into(), self.b.into());
        a
    }
    fn support(&self, normal: V) -> Option<V> {
        let n = normal - self.direction() * normal.dot(self.direction());
        Some(n.try_normalize()? * (self.od? / 2.))
    }
}
/// 用首段轴线判共线，用首尾点定合并后的轴线。指定直段时仍沿用整条轴线，
/// 只裁剪纵向范围，避免点选与整管计算产生不同的方向。
pub fn straight_runs(mut chain: &[Run], selected: &[TubeSegment], out: &mut Vec<Run>) {
    while let Some(first) = chain.first() {
        let mut count = 1;
        while count < chain.len()
            && chain[count - 1].b.distance(chain[count].a) <= 1.
            && first.collinear(&chain[count])
        {
            count += 1;
        }
        let (parts, tail) = chain.split_at(count);
        chain = tail;
        let axis = (parts[count - 1].b - first.a)
            .try_normalize()
            .unwrap_or_else(|| first.direction());
        let keep = |run: &Run| {
            selected.is_empty() || run.segment.as_ref().is_some_and(|s| selected.contains(s))
        };
        for span in parts.chunk_by(|a, b| keep(a) == keep(b)) {
            if !keep(&span[0]) {
                continue;
            }
            let mut run = span[0].clone();
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for part in span {
                for p in [part.a, part.b] {
                    let t = (p - first.a).dot(axis);
                    lo = lo.min(t);
                    hi = hi.max(t);
                }
                run.estimated |= part.estimated;
            }
            if hi - lo <= 1e-9 {
                continue;
            }
            run.a = first.a + lo * axis;
            run.b = first.a + hi * axis;
            if span.len() > 1 {
                run.segment = None;
            }
            out.push(run);
        }
    }
}

pub fn matching(a: &Run, b: &Run) -> Option<[P; 2]> {
    if a.id == b.id || !a.parallel(b) {
        return None;
    }
    let u = a.direction();
    let [a0, a1] = a.interval(u);
    let [b0, b1] = b.interval(u);
    let (l, r) = (a0.max(b0), a1.min(b1));
    if r - l < 1. {
        return None;
    }
    let p = a.at(u, (l + r) * 0.5);
    let foot = (p - b.a).dot(b.direction());
    if !(0.0..=b.a.distance(b.b)).contains(&foot) {
        return None;
    }
    let q = b.a + b.direction() * foot;
    Some([p.into(), q.into()])
}
fn row_record(
    q: &Query,
    a: &Run,
    b: &Run,
    pts: [P; 2],
    group: &str,
    gap: bool,
) -> Result<Record, String> {
    let d = distance(pts[0], pts[1]);
    let mut detail = format!("中心距 {d:.2} mm");
    let mut method = Method::Center;
    let mut value = d;
    if gap {
        let (left, right) = a.od.zip(b.od).ok_or("缺少直段外径，仅能标注中心距")?;
        value -= (left + right) / 2.;
        method = if a.estimated || b.estimated {
            Method::EstimatedGap
        } else {
            Method::Gap
        };
        detail.push_str(&format!("，外径 {left:.2} / {right:.2} mm"));
        if q.insulation != 0 {
            let t = match q.insulation {
                1 if a.estimated || b.estimated => {
                    return Err("管段外径未经目录核实，仅显示中心距".into());
                }
                1 => a.insulation.zip(b.insulation).ok_or(
                    "管排已识别，保温厚度尚未核实，仅显示中心距。可改用输入厚度试算".to_string(),
                )?,
                _ => (q.thickness[0], q.thickness[1]),
            };
            value -= t.0 + t.1;
            method = Method::Insulation;
            detail.push_str(&format!("，保温厚度 {:.2} / {:.2} mm", t.0, t.1));
        }
        if value < 0. {
            detail.push_str("，名义间隔为负，需核实外表面")
        }
    }
    let mut row = Record::new(
        q.tool,
        method,
        vec![a.anchor(pts[0].into()), b.anchor(pts[1].into())],
        pts.to_vec(),
        value,
    )?;
    row.detail = detail;
    row.group = group.to_owned();
    row.versions = [a.version, b.version].into_iter().flatten().collect();
    Ok(row)
}
pub fn centers(q: &Query, runs: &[Run], out: &mut Output) {
    for (i, a) in runs.iter().enumerate() {
        for b in &runs[i + 1..] {
            if let Some(pair) = matching(a, b)
                && let Ok(row) = row_record(q, a, b, pair, &out.group, false)
            {
                out.records.push(row)
            }
        }
    }
    if out.records.is_empty() {
        out.warnings
            .push("未找到轴向重叠至少 1 mm 的平行直段".into())
    }
}
/// Sweep each common longitudinal interval. A pipe ending halfway along a
/// row only separates its neighbours within that half.
pub fn rows(q: &Query, runs: &[Run], out: &mut Output) {
    let normal = match q.normal {
        1 => V::X,
        2 => V::Y,
        3 => V::NEG_X,
        4 => V::NEG_Y,
        _ => V::Z,
    };
    let min_shared = if q.segment_only { 1. } else { q.common };
    let mut warned = HashSet::new();
    let mut seen = HashSet::new();
    let mut parallel_groups: Vec<Vec<usize>> = vec![];
    for (i, r) in runs.iter().enumerate() {
        if let Some(g) = parallel_groups.iter_mut().find(|g| runs[g[0]].parallel(r)) {
            g.push(i)
        } else {
            parallel_groups.push(vec![i])
        }
    }
    for group in parallel_groups {
        if group.len() < 2 {
            continue;
        }
        let u = runs[group[0]].direction();
        let mut cuts: Vec<f64> = group.iter().flat_map(|&i| runs[i].interval(u)).collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let mut spans: Vec<(Vec<usize>, f64, f64)> = vec![];
        for window in cuts.windows(2) {
            let t = (window[0] + window[1]) * 0.5;
            let mut section = vec![];
            for &i in &group {
                let run = &runs[i];
                let [a, b] = run.interval(u);
                if t < a || t > b {
                    continue;
                }
                let mut p = run.at(u, t);
                if q.bottom {
                    let Some(offset) = run.support(normal) else {
                        warned.insert("管底对齐需要已知外径和有效支承法向".to_string());
                        continue;
                    };
                    p -= offset;
                }
                section.push((i, p));
            }
            let mut covered = HashSet::new();
            for (i, &(x, p)) in section.iter().enumerate() {
                for &(y, v) in &section[i + 1..] {
                    if covered.contains(&(x, y))
                        || runs[x].id == runs[y].id
                        || v.distance(p) > q.adjacent
                    {
                        continue;
                    }
                    let Some(dir) = (v - p).try_normalize() else {
                        continue;
                    };
                    let mut align: Vec<_> = section
                        .iter()
                        .filter(|(_, z)| (*z - p).cross(dir).length() <= 1.)
                        .copied()
                        .collect();
                    align.sort_by(|a, b| a.1.dot(dir).total_cmp(&b.1.dot(dir)));
                    for part in align.chunk_by(|a, b| a.1.distance(b.1) <= q.adjacent) {
                        if part.len() < 2 || !part.iter().any(|v| v.0 == x) {
                            continue;
                        }
                        let mut indices: Vec<_> = part.iter().map(|t| t.0).collect();
                        if indices.first() > indices.last() {
                            indices.reverse()
                        }
                        let mut ids = HashSet::new();
                        if !indices.iter().all(|&j| ids.insert(runs[j].id)) {
                            warned.insert("同一管道在该截面有多段，需指定直段".to_owned());
                            continue;
                        }
                        for a in 0..indices.len() {
                            for &b in &indices[a + 1..] {
                                covered.insert((indices[a].min(b), indices[a].max(b)));
                            }
                        }
                        if indices.len() < 3 && q.use_scene {
                            continue;
                        }
                        if !seen.insert((indices.clone(), window[0].to_bits())) {
                            continue;
                        }
                        if let Some(old) = spans
                            .iter_mut()
                            .rev()
                            .find(|p| p.0 == indices && p.2 == window[0])
                        {
                            old.2 = window[1]
                        } else {
                            spans.push((indices, window[0], window[1]))
                        }
                    }
                }
            }
        }
        for (ids, l, r) in spans {
            if r - l < min_shared {
                continue;
            }
            let row_id = format!(
                "{} · {:.2}–{:.2} mm",
                ids.iter()
                    .map(|i| runs[*i].id.to_slash_string())
                    .collect::<Vec<_>>()
                    .join(" / "),
                l,
                r
            );
            for pair in ids.windows(2) {
                let (a, b) = (&runs[pair[0]], &runs[pair[1]]);
                if !a.parallel(b) {
                    continue;
                }
                let t = (l + r) * 0.5;
                let pts = [a.at(u, t).into(), b.at(u, t).into()];
                let mut fallback = false;
                if q.row_metric != 1 {
                    match row_record(q, a, b, pts, &row_id, true) {
                        Ok(rec) => out.records.push(rec),
                        Err(e) => {
                            warned.insert(e);
                            fallback = true;
                        }
                    }
                }
                if (q.row_metric != 0 || fallback)
                    && let Ok(rec) = row_record(q, a, b, pts, &row_id, false)
                {
                    out.records.push(rec)
                }
            }
        }
    }
    let mut warnings = warned.into_iter().collect::<Vec<_>>();
    warnings.sort();
    out.warnings.extend(warnings);
    if out.records.is_empty() {
        out.warnings.push(
            if q.use_scene {
                "未找到满足条件的三管或多管排，双管请手动选取"
            } else {
                "未找到满足相邻上限和共同长度的管排"
            }
            .into(),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn run(i: u32, x: f64, y: f64) -> Run {
        Run {
            id: RefU64::from_two_nums(9, i),
            a: V::new(x, y, 0.),
            b: V::new(x + 1000., y, 0.),
            key: i.to_string(),
            segment: None,
            od: Some(100.),
            estimated: false,
            insulation: None,
            version: None,
        }
    }
    #[test]
    fn parallel_opposite_and_limits() {
        let a = run(1, 0., 0.);
        let mut b = run(2, 999., 75.);
        std::mem::swap(&mut b.a, &mut b.b);
        assert_eq!(matching(&a, &b).unwrap()[0], [999.5, 0., 0.]);
        assert!(matching(&a, &run(2, 999.01, 75.)).is_none());
        b.a = V::new(0., 75., 0.);
        b.b = V::new(1000., 75. + 1000. * 0.5_f64.to_radians().tan(), 0.);
        assert!(matching(&a, &b).is_some());
        b.b.y += 0.001;
        assert!(matching(&a, &b).is_none());
    }
    #[test]
    fn rows_only_measure_neighbors_and_retain_negative_gaps() {
        let a = run(1, 0., 0.);
        let b = run(2, 0., 80.);
        let mut c = run(3, 0., 250.);
        let mut out = Output::default();
        let q = Query {
            tool: Tool::Rows,
            use_scene: true,
            ..Default::default()
        };
        rows(&q, &[a.clone(), c.clone(), b.clone()], &mut out);
        assert_eq!(out.records.len(), 2);
        assert_eq!(out.records[0].value, -20.);
        assert_eq!(out.records[1].value, 70.);
        assert!(out.records.iter().all(|r| r.method == Method::Gap));
        c.od = None;
        let mut out = Output::default();
        rows(&q, &[a, b, c], &mut out);
        assert_eq!(out.records[1].method, Method::Center);
        assert!(!out.warnings.is_empty());
    }
    #[test]
    fn missing_insulation_keeps_centers_without_claiming_bare_pipe_or_missing_row() {
        let mut runs = [run(1, 0., 0.), run(2, 0., 200.), run(3, 0., 500.)];
        let mut q = Query {
            tool: Tool::Rows,
            mode: Mode::Row,
            use_scene: true,
            insulation: 1,
            ..Default::default()
        };
        for metric in [0, 2] {
            q.row_metric = metric;
            let mut out = Output::default();
            rows(&q, &runs, &mut out);
            assert_eq!(
                out.records
                    .iter()
                    .map(|r| (r.method, r.value))
                    .collect::<Vec<_>>(),
                [(Method::Center, 200.), (Method::Center, 300.)]
            );
            assert!(out.warnings.iter().any(|w| w.contains("厚度")));
            assert!(!out.warnings.iter().any(|w| w.contains("未找到")));
        }
        for (run, t) in runs.iter_mut().zip([0., 10., 15.]) {
            run.insulation = Some(t);
        }
        q.row_metric = 0;
        let mut out = Output::default();
        rows(&q, &runs, &mut out);
        assert_eq!(
            out.records
                .iter()
                .map(|r| (r.method, r.value))
                .collect::<Vec<_>>(),
            [(Method::Insulation, 90.), (Method::Insulation, 175.)]
        );
        let mut out = Output::default();
        rows(&q, &runs[1..], &mut out);
        assert!(out.records.is_empty());
    }
    #[test]
    fn merge_never_bridges_gap_or_diameter_change() {
        let a = run(1, 0., 0.);
        let mut b = run(1, 1000., 0.);
        b.od = Some(120.);
        let mut out = vec![];
        straight_runs(
            &[a.clone(), b, run(1, 2000., 0.), run(1, 3001.1, 0.)],
            &[],
            &mut out,
        );
        assert_eq!(out.len(), 4);
        out.clear();
        straight_runs(&[a, run(1, 1000., 0.)], &[], &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].b.x, 2000.);
    }
    #[test]
    fn merged_run_uses_endpoints_and_keeps_the_axis_when_trimmed() {
        let mut parts = [run(1, 0., 0.), run(1, 1000., 0.), run(1, 2000., 0.4)];
        parts[1].b.y = 0.4;
        parts[2].b.y = 0.9;
        for (i, part) in parts.iter_mut().enumerate() {
            part.segment = Some(TubeSegment {
                from: "9_1".into(),
                to: "9_2".into(),
                ordinal: i as u32,
            });
        }
        let mut out = vec![];
        straight_runs(&parts, &[], &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].b.distance(parts[2].b) < 1e-9);
        assert!(out[0].segment.is_none());
        let selected = [
            parts[0].segment.clone().unwrap(),
            parts[2].segment.clone().unwrap(),
        ];
        straight_runs(&parts, &selected, &mut out);
        assert_eq!(out.len(), 3);
        for (i, span) in out[1..].iter().enumerate() {
            assert_eq!(span.segment.as_ref(), Some(&selected[i]));
            assert!(span.direction().distance(out[0].direction()) < 1e-9);
        }
    }
    #[test]
    fn parallel_pair_rejects_foot_beyond_short_target() {
        let source = run(1, 0., 0.);
        let mut target = run(2, 999., 500.);
        target.b = V::new(1001., 500.01, 0.);
        assert!(source.parallel(&target));
        assert!(matching(&source, &target).is_none());
    }
}
