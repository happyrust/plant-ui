use super::*;

pub(super) fn verify(raw: &Value, spec: &Spec, nodes: &[P]) -> Result<(), String> {
    let p = &raw["path"];
    let n = nodes.len();
    let mut angles = vec![0_f64; n];
    let radius = if spec.rotation {
        let r = num(&p["radius_bound_mm"])?;
        if r <= 0. || p["travel_metric"] != "point-travel-upper-bound" {
            return Err("缺少旋转行程上界证据".into());
        }
        for (i, a) in list(&p["rotation"], "angles_deg")?.iter().enumerate() {
            *angles.get_mut(i + 1).ok_or("角度数量不符")? = num(a)?;
        }
        r
    } else {
        if p["method"] != "mesh-translation-bounds" {
            return Err("服务未核实平移全程".into());
        }
        0.
    };
    let mut at = vec![0.; n];
    let mut translation = 0.;
    for i in 1..n {
        let d = distance(nodes[i - 1], nodes[i]);
        translation += d;
        at[i] = at[i - 1] + d + radius * (angles[i] - angles[i - 1]).to_radians().abs();
    }
    let length = num(&p["length_mm"])?;
    let slack = 0.15 * n as f64;
    let lower = num(&p["lower_mm"])?;
    let min = num(&p["minimum"]["remaining_mm"])?;
    let first = &p["first_hit"];
    let possible = match p.get("first_possible_mm") {
        Some(Value::Null) => None,
        Some(x) => Some(num(x)?),
        None => return Err("缺少首次可能接触声明".into()),
    };
    let unresolved = p["unresolved"].as_u64().ok_or("缺少未决区间数")?;
    let exhausted = p["budget_exhausted"].as_bool().ok_or("缺少预算声明")?;
    let before = num(&raw["before"]["remaining_mm"])?;
    let after = num(&raw["after"]["remaining_mm"])?;
    if length <= 0.
        || (length - at[n - 1]).abs() > slack
        || spec.rotation && (num(&p["translation_mm"])? - translation).abs() > slack
        || !(n as u64..=257).contains(&p["samples"].as_u64().unwrap_or_default())
        || num(&p["tolerance_mm"])? < 0.
        || lower > min + 0.001
        || min > before.min(after) + 0.5
        || possible.is_some_and(|d| d < 0. || d > length)
    {
        return Err("行程、下界、采样预算或最小余量不一致".into());
    }
    let contact = p["status"] == "contact";
    if !contact && (!first.is_null() || before.min(after).min(min) <= 0.) {
        return Err("移位接触状态与实测值冲突".into());
    }
    let ok = match p["status"].as_str() {
        Some("contact") => {
            min <= 0.
                && !first.is_null()
                && num(&first["remaining_mm"])? <= 0.
                && min <= num(&first["remaining_mm"])? + 0.0001
                && possible.is_some_and(|v| first["travel_mm"].as_f64().is_some_and(|d| v <= d))
        }
        Some("separated") => lower > 0. && !exhausted && unresolved == 0 && possible.is_none(),
        Some("unresolved") => exhausted || unresolved > 0 && possible.is_some() && lower <= 0.,
        _ => false,
    };
    if !ok {
        return Err("接触区间与覆盖证据冲突".into());
    }
    for row in [&p["minimum"], first].into_iter().filter(|r| !r.is_null()) {
        let i = row["segment"]
            .as_u64()
            .filter(|i| *i < (n - 1) as u64)
            .ok_or("里程段超出路径")? as usize;
        let f = num(&row["fraction"])?;
        let offset = V::from(nodes[i]).lerp(nodes[i + 1].into(), f);
        let expected = at[i] + (at[i + 1] - at[i]) * f;
        let deg = angles[i] + (angles[i + 1] - angles[i]) * f;
        let angle = if spec.rotation || !row["angle_deg"].is_null() {
            num(&row["angle_deg"])?
        } else {
            0.
        };
        if !(0.0..=1.).contains(&f)
            || (angle - deg).abs() > 1e-6
            || (num(&row["travel_mm"])? - expected).abs() > slack
            || distance(position(&row["delta_mm"])?, offset.into()) > 0.15
        {
            return Err("限制位置的位移、角度或里程不在请求路径上".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_direct_descendants_are_accepted() {
        let src = vec!["7/1".to_string()];
        let dst = vec!["7/2".to_string()];
        let raw = json!({"source":"direct","refnos":["7_3","7_1","7_10"]});
        assert!(has_selected_ancestor("7/3", &raw, &src, &dst).unwrap());
        assert!(!has_selected_ancestor("7/3", &raw, &dst, &src).unwrap());
        assert!(has_selected_ancestor("7/4", &raw, &src, &dst).is_err());
        let cycle = json!({"source":"direct","refnos":["7_3","7_1","7_3"]});
        assert!(has_selected_ancestor("7/3", &cycle, &src, &dst).is_err());
        let mixed = json!({"source":"direct","refnos":["7_3","7_1","7_2"]});
        assert!(!has_selected_ancestor("7/3", &mixed, &src, &dst).unwrap());
    }
    #[test]
    fn endpoint_separation_does_not_clear_intermediate_contact() {
        let mut s = Spec::new(Task::Motion);
        s.source = "1/2".into();
        s.target = "1/3".into();
        let end = json!({"source":"1_2","target":"1_3","sessions":[1,2],"distance_mm":10.,"remaining_mm":10.,"intersects":false,"points_mm":[[0,0,0],[0,0,10]]});
        let mid = json!({"source":"1_2","target":"1_3","sessions":[1,2],"distance_mm":0.,"remaining_mm":0.,"intersects":true,"points_mm":null,"delta_mm":[50,0,0],"segment":0,"fraction":0.5,"travel_mm":50.});
        let mut v = json!({"trial":true,"unit":"mm","delta_mm":[100,0,0],"before":end,"after":end,"path":{"method":"mesh-translation-bounds","waypoints_mm":[[0,0,0],[100,0,0]],"status":"contact","length_mm":100.,"minimum":mid,"first_hit":mid,"samples":3,"unresolved":0,"budget_exhausted":false,"tolerance_mm":0.1,"lower_mm":-0.1,"first_possible_mm":49.}});
        let check = |raw: &Value| {
            motion(
                raw,
                &s,
                std::slice::from_ref(&s.source),
                std::slice::from_ref(&s.target),
            )
        };
        assert_eq!(check(&v).unwrap().lines[2].value, Some(0.));
        let mut other = v.clone();
        other["path"]["minimum"]["source"] = json!("1_20");
        assert!(check(&other).is_err());
        v["path"]["first_hit"]["travel_mm"] = json!(23.);
        assert!(check(&v).is_err());
        v["path"]["first_hit"] = mid;
        v["path"]["status"] = json!("separated");
        assert!(check(&v).is_err());
    }
}
