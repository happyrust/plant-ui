use super::*;
#[derive(Clone, Debug)]
pub struct Block {
    pub id: String,
    pub lo: P,
    pub hi: P,
}

pub(super) fn bottlenecks(poses: &[Pose], obstacles: &[Block]) -> Vec<Reading> {
    let mut rows = Vec::new();
    for (index, pose) in poses.iter().enumerate().filter(|(_, p)| p.shape == "box") {
        let [axis, side, _] = pose.basis();
        let horizontal = axis.x.hypot(axis.y);
        if horizontal < 1e-8 {
            continue;
        }
        let height = pose.size_mm[2] / horizontal;
        let length = pose.size_mm[0] - axis.z.abs() * height;
        let w = pose.size_mm[1];
        let center = V::from(pose.center_mm);
        let coords = glam::DMat3::from_cols(axis, side, V::Z).inverse();
        let mut cuts = vec![-length / 2., length / 2.];
        let mut blocks = vec![];
        for b in obstacles {
            let c = coords * ((V::from(b.lo) + V::from(b.hi)) * 0.5 - center);
            let r = coords.abs() * ((V::from(b.hi) - V::from(b.lo)) * 0.5);
            let (lo, hi) = (c - r, c + r);
            if lo.x >= length / 2.
                || hi.x <= -length / 2.
                || lo.y >= w / 2.
                || hi.y <= -w / 2.
                || lo.z >= height / 2.
                || hi.z <= -height / 2.
            {
                continue;
            }
            cuts.extend([lo.x.max(-length / 2.), hi.x.min(length / 2.)]);
            blocks.push((lo, hi, b.id.as_str()));
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        blocks.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        let world = |x: f64, y: f64, z: f64| -> P {
            (center + axis * x + side * y + V::Z * (z - height / 2.)).into()
        };
        let mut narrow = (w, 0., -w / 2., String::new());
        let mut head = (height, 0., "");
        let mut reachable = vec![(-w / 2., w / 2.)];
        for ends in cuts.windows(2) {
            let x = (ends[0] + ends[1]) / 2.;
            let mut left = -w / 2.;
            let mut gaps = Vec::new();
            let mut ids = vec![];
            for &(lo, hi, id) in blocks.iter().filter(|(lo, hi, _)| lo.x < x && x < hi.x) {
                ids.push(id);
                let space = (lo.z + height / 2.).max(0.);
                if lo.y <= 0. && hi.y >= 0. && space < head.0 {
                    head = (space, x, id)
                }
                if lo.y > left {
                    gaps.push((left, lo.y))
                }
                left = left.max(hi.y)
            }
            if left < w / 2. {
                gaps.push((left, w / 2.))
            }
            let widest = gaps
                .iter()
                .max_by(|(a, b), (c, d)| (b - a).total_cmp(&(d - c)))
                .copied()
                .unwrap_or((0., 0.));
            if widest.1 - widest.0 < narrow.0 {
                narrow = (widest.1 - widest.0, x, widest.0, ids.join("、"))
            }
            reachable = gaps
                .into_iter()
                .filter(|(lo, hi)| reachable.iter().any(|(a, b)| a < hi && lo < b))
                .collect();
        }
        let (width, x, y, ids) = narrow;
        rows.push(Reading {
            name: format!("通道姿态 {} · 最窄净宽", index + 1),
            value: Some(width),
            points: Some([world(x, y, 0.), world(x, y + width, 0.)]),
            note: format!(
                "截面估算 {ids}{}",
                if reachable.is_empty() {
                    " · 全高间隙不贯通"
                } else {
                    ""
                }
            ),
            risk: true,
        });
        let (h, x, id) = head;
        rows.push(Reading {
            name: format!("通道姿态 {} · 中心线净高", index + 1),
            value: Some(h),
            points: Some([world(x, 0., 0.), world(x, 0., h)]),
            note: format!("截面估算 {id}"),
            risk: true,
        });
    }
    rows
}
pub(super) async fn check(
    api: &Api<'_>,
    out: &mut Report,
    raw: &Value,
    omit: &[String],
    spec: &Spec,
) -> Result<(), String> {
    let mut lo = V::splat(f64::INFINITY);
    let mut hi = -lo;
    for p in out.poses.iter().flat_map(Pose::corners) {
        lo = lo.min(p.into());
        hi = hi.max(p.into());
    }
    let c = (lo + hi) * 0.5;
    let r = lo.distance(hi) * 0.5 + 1.;
    if r > 100000. {
        return Err("通道范围过大，请分段检查".into());
    }
    let candidates = api
        .get(
            "spatial/nearby",
            &[
                ("x", c.x.to_string()),
                ("y", c.y.to_string()),
                ("z", c.z.to_string()),
                ("radius", r.to_string()),
                ("per_page", "1000".into()),
            ],
        )
        .await?;
    if candidates["spatial_state"] != "ready" || candidates["coverage"] != "global-tree" {
        return Err("通道索引未就绪".into());
    }
    let items = list(&candidates, "results")?;
    if candidates["truncated_candidates"] == true
        || candidates["has_more"] == true
        || items.len() as u64 != candidates["total_count"].as_u64().unwrap_or(u64::MAX)
    {
        out.notes.push("通道截面候选不完整，请分段复核".into());
    }
    if candidates
        .get("truncated_candidates")
        .is_none_or(|x| !x.is_boolean())
        || candidates.get("has_more").is_none_or(|x| !x.is_boolean())
    {
        out.notes.push("截面服务缺少候选覆盖声明".into());
    }
    let mut blocks = Vec::new();
    for (item, tree) in items
        .iter()
        .map(|v| (v, true))
        .chain(list(raw, "tube_bounds")?.iter().map(|v| (v, false)))
    {
        let id = name(item, "refno")?;
        if !tree && omit.contains(&id) {
            return Err("直管范围包含已排除项".into());
        }
        if omit.contains(&id) {
            continue;
        }
        let bounds = if tree { &item["aabb"] } else { item };
        let lo = position(&bounds["min"])?;
        let hi = position(&bounds["max"])?;
        if lo.iter().zip(hi).any(|(a, b)| *a > b) {
            return Err("通道障碍范围无效".into());
        }
        blocks.push(Block { id, lo, hi });
    }
    let mut nominal = spec.clone();
    nominal.extra = 0.;
    out.lines.extend(bottlenecks(&nominal.poses()?.0, &blocks));
    out.notes
        .push("截面按名义通道与障碍包围盒估算，不含操作余量，折角以实体检查为准。".into());
    Ok(())
}
#[test]
fn separated_gaps_are_not_added() {
    let mut s = Spec::new(Task::Path);
    s.path = "0 0 0;1000 0 0".into();
    s.size[1] = 1000.;
    let rows = bottlenecks(
        &s.poses().unwrap().0,
        &[Block {
            id: "1/2".into(),
            lo: [100., -100., 1500.],
            hi: [900., 100., 3000.],
        }],
    );
    assert_eq!(rows[0].value, Some(400.));
    assert_eq!(rows[1].value, Some(1500.));
}
