use super::*;

fn first_face(mesh: &[[P; 3]], p: V, dir: V) -> Option<(V, V)> {
    let mut best = f64::INFINITY;
    let mut result = None;
    for tri in mesh {
        let [a, b, c] = tri.map(V::from);
        let (e, f) = (b - a, c - a);
        let h = dir.cross(f);
        let det = e.dot(h);
        if det.abs() < 1e-10 {
            continue;
        }
        let d = p - a;
        let u = d.dot(h) / det;
        let q = d.cross(e);
        let v = dir.dot(q) / det;
        let t = f.dot(q) / det;
        if u >= -1e-9 && v >= -1e-9 && u + v <= 1. + 1e-9 && t > 1e-7 && t < best {
            best = t;
            result = Some((p + dir * t, e.cross(f).try_normalize()?));
        }
    }
    result
}

async fn confirm(api: &Api<'_>, id: &str, pt: P) -> Result<u64, String> {
    let reply = api
        .get(
            "spatial/point-to-surface",
            &[
                ("target_refno", id.into()),
                ("x", pt[0].to_string()),
                ("y", pt[1].to_string()),
                ("z", pt[2].to_string()),
            ],
        )
        .await?;
    let hit = &reply["result"];
    if reply["success"] != true
        || reply["unit"] != "mm"
        || reply["method"] != "point_to_surface"
        || reply["accuracy_class"] != "exact-surface"
        || name(&reply["target"], "refno")? != id
        || name(hit, "target_leaf_refno")? != id
        || !(0.0..=0.5).contains(&num(&reply["error_bound_mm"])?)
        || !(0.0..=0.5).contains(&num(&hit["distance_mm"])?)
        || distance(position(&reply["query_point"])?, pt) > 0.5
        || distance(position(&hit["target_point"])?, pt) > 0.5
    {
        return Err("支承候选面与服务网格不一致，请重选零件".into());
    }
    reply["model"]["target_sesno"]
        .as_u64()
        .ok_or_else(|| "缺少支承面模型会话".into())
}

pub(super) async fn section(
    api: &Api<'_>,
    s: &Spec,
    a: V,
    b: V,
    p: V,
    od: f64,
    out: &mut Report,
) -> Result<(), String> {
    let Some(part) = &s.support_part else {
        return Ok(());
    };
    let id = part.id().ok_or("缺少支架零件编号")?.to_slash_string();
    if part.mesh.is_empty()
        || part.mesh.len() > 250000
        || eng::ids(&s.source)?.contains(&id)
        || part.segment.is_some()
        || !od.is_finite()
        || od <= 0.
    {
        return Err("请选择不同的支架零件，单件最多 25 万个三角形，并核实目录外径".into());
    }
    let axis = (b - a).normalize();
    let side = axis.cross(V::Z);
    let dirs = if side.length() > 0.01 {
        [
            ("管底", -V::Z),
            ("管顶", V::Z),
            ("侧向一", side.normalize()),
            ("侧向二", -side.normalize()),
        ]
    } else {
        [
            ("东向", V::X),
            ("西向", -V::X),
            ("北向", V::Y),
            ("南向", -V::Y),
        ]
    };
    let mut version = None;
    let mut count = 0;
    for (label, dir) in dirs {
        let Some((target, normal)) = first_face(&part.mesh, p, dir) else {
            continue;
        };
        if normal.dot(dir).abs() < 0.5 {
            continue;
        }
        let length = (od / 2. + s.extra) / axis.cross(dir).length();
        let pipe = p + dir * length;
        let t = (pipe - a).dot(axis);
        if t <= 0. || t >= a.distance(b) {
            continue;
        }
        let session = confirm(api, &id, target.into()).await?;
        if version.replace(session).is_some_and(|x| x != session) {
            return Err("支承面复核期间模型已更新".into());
        }
        let value = p.distance(target) - length;
        let band = if value.abs() <= 0.5 {
            "接触带内"
        } else if value < 0. {
            "疑似干涉"
        } else {
            "有间隙"
        };
        let face = if normal.z.abs() > 0.99999 {
            "水平面"
        } else {
            "非水平面"
        };
        out.lines.push(Reading {
            name: format!("指定零件 {id} · {label}"),
            value: Some(value),
            points: Some([pipe.into(), target.into()]),
            note: format!(
                "{band} · {face} · 网格点会话 {session} · 目录管径和手填保温试算，非承重判定"
            ),
            risk: true,
        });
        count += 1;
    }
    if count < 4 {
        out.notes.push(format!(
            "{id} 仅核实 {count}/4 个方向，缺失面未按零距处理。"
        ))
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finite_face_never_extends_to_infinite_plane() {
        let mesh = [[[0., 0., 0.], [20., 0., 0.], [0., 20., 0.]]];
        let (p, n) = first_face(&mesh, V::new(5., 5., 15.), -V::Z).unwrap();
        assert_eq!(p, V::new(5., 5., 0.));
        assert_eq!(n, V::Z);
        assert!(first_face(&mesh, V::new(15., 15., 15.), -V::Z).is_none());
    }
}
