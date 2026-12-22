//! Measurement rays preserve the actual instance. Ordinary selection keeps
//! deduplicating by refno. Mesh snapshots only live during a geometric query.
use super::*;
use plant_ui::measurement::{
    self as m, Anchor, Feature, Geometry, Hit, Ray, Source, Tool, Triangle,
};
pub(super) type Instances<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Mesh3d,
        &'static GlobalTransform,
        &'static InheritedVisibility,
        &'static ModelPickTarget,
    ),
>;
#[derive(Default)]
pub(super) struct Survey {
    tool: Option<Tool>,
    graphics: bool,
    pub(super) click: Option<Arc<Ray>>,
    pub(super) hover: Option<Option<Arc<Ray>>>,
    pub(super) found: Option<(u64, Vec<Anchor>)>,
}
impl Survey {
    pub(super) fn enabled(&self) -> bool {
        self.tool.is_some()
    }
}
impl View3d {
    pub fn measurement_mode(&mut self, tool: Option<Tool>, graphics: bool) {
        if self.survey.tool != tool || self.survey.graphics != graphics {
            self.survey = Survey {
                tool,
                graphics,
                ..Default::default()
            };
        }
    }
    pub fn take_measure_rays(&mut self) -> (Option<Arc<Ray>>, Option<Option<Arc<Ray>>>) {
        (self.survey.click.take(), self.survey.hover.take())
    }
    pub fn measure_objects(
        &mut self,
        serial: u64,
        targets: Vec<RefU64>,
        rect: Option<[[f32; 2]; 2]>,
    ) {
        self.commands
            .push_back(ViewCommand::MeasureObjects(serial, targets, rect))
    }
    pub fn take_measure_objects(&mut self) -> Option<(u64, Vec<Anchor>)> {
        self.survey.found.take()
    }
}
fn pdms(p: Vec3) -> m::P {
    m::design((p * MM_PER_WORLD).to_array())
}
fn triangles(mesh: &Mesh, matrix: Mat4) -> Arc<[Triangle]> {
    let Ok(triangles) = mesh.triangles() else {
        return Arc::default();
    };
    triangles
        .map(|t| t.vertices.map(|p| pdms(matrix.transform_point3(p))))
        .filter(|t| t.iter().copied().all(m::valid))
        .collect()
}
fn edge_key(a: m::P, b: m::P) -> [[i64; 3]; 2] {
    let mut pair = [a, b].map(|p| p.map(|n| (n * 10000.).round() as i64));
    pair.sort_unstable();
    pair
}
fn edges(mesh: &[Triangle], face: Triangle, at: m::P) -> Vec<Feature> {
    use bevy::math::DVec3 as V;
    let [a, b, c] = face.map(V::from);
    let Some(n) = (b - a).cross(c - a).try_normalize() else {
        return vec![];
    };
    let mut result = vec![Feature {
        source: Source::Face,
        p: at,
        geom: Geometry::Plane(at, n.into()),
        label: "网格面".into(),
        ..Default::default()
    }];
    let mut boundary = HashMap::new();
    for &[p, q, r] in mesh {
        if [p, q, r]
            .iter()
            .all(|&v| (V::from(v) - a).dot(n).abs() <= 0.02)
        {
            for (u, v) in [(p, q), (q, r), (r, p)] {
                let k = edge_key(u, v);
                if boundary.remove(&k).is_none() {
                    boundary.insert(k, (u, v));
                }
            }
        }
    }
    let mut pairs: Vec<_> = boundary.into_iter().collect();
    pairs.sort_by_key(|(key, _)| *key);
    for (_, (u, v)) in pairs {
        result.push(Feature::line(Source::Edge, "网格边".into(), u, v))
    }
    result
}
fn axis(mesh: &Mesh, matrix: Mat4) -> Option<Feature> {
    let verts = mesh
        .try_attribute(Mesh::ATTRIBUTE_POSITION)
        .ok()?
        .as_float3()?;
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for v in verts {
        lo = lo.min(Vec3::from(*v));
        hi = hi.max(Vec3::from(*v))
    }
    let center = (lo + hi) * 0.5;
    let p = |z| pdms(matrix.transform_point3(center.with_z(z)));
    let (a, b) = (p(lo.z), p(hi.z));
    (m::valid(a) && m::valid(b) && m::distance(a, b) > 0.001)
        .then(|| Feature::line(Source::Axis, "直段轴线".into(), a, b))
}
pub(super) fn cast(
    view: &View3d,
    request: plant_ui::vm::PickRequest,
    camera: &Camera,
    transform: &GlobalTransform,
    instances: &Instances,
    params: &mut ParamSet<(MeshRayCast, ResMut<Assets<Mesh>>)>,
    hover: bool,
) -> Option<Arc<Ray>> {
    let ray = camera
        .viewport_to_world(
            transform,
            Vec2::from_array(request.uv) * camera.logical_viewport_size()?,
        )
        .ok()?;
    let accept = |e| instances.contains(e);
    let settings = MeshRayCastSettings::default()
        .with_visibility(RayCastVisibility::Visible)
        .with_filter(&accept);
    let settings = if hover {
        settings
    } else {
        settings.never_early_exit()
    };
    let hits: Vec<_> = params
        .p0()
        .cast_ray(ray, &settings)
        .iter()
        .map(|(e, h)| (*e, h.point, h.triangle))
        .collect();
    let assets = params.p1();
    let mut result = Ray {
        id: request.id,
        revision: view.pick_revision,
        origin: pdms(ray.origin),
        direction: pdms(ray.direction.as_vec3()),
        uv: request.uv,
        hits: vec![],
    };
    let need_mesh = !hover
        && matches!(
            view.survey.tool,
            Some(Tool::Surface | Tool::Objects | Tool::PipeWall)
        );
    for (entity, point, tri) in hits {
        let Ok((_, handle, global, _, target)) = instances.get(entity) else {
            continue;
        };
        let Some(mesh) = assets.get(&handle.0) else {
            continue;
        };
        let p = pdms(point);
        if !m::valid(p) {
            continue;
        }
        let matrix = global.to_matrix();
        let mut h = Hit {
            id: target.refno,
            segment: target.segment.as_deref().cloned(),
            noun: target.noun.to_string(),
            p,
            instance: entity.to_bits(),
            ..Default::default()
        };
        if target.segment.is_some() || target.noun.eq_ignore_ascii_case("TUBI") {
            if let Some(line) = axis(mesh, matrix) {
                h.features.push(line)
            }
        }
        if need_mesh || view.survey.graphics {
            let tris = triangles(mesh, matrix);
            if view.survey.graphics
                && let Some(face) = tri
            {
                h.features.extend(edges(&tris, face.map(pdms), p));
            }
            if need_mesh {
                h.mesh = tris
            }
        }
        result.hits.push(h);
        if hover {
            break;
        }
    }
    Some(Arc::new(result))
}
/// Project each visible instance for an explicit rectangle selection. A box
/// only selects objects. Its corners are never used as measurement points.
pub(super) fn objects(
    instances: &Instances,
    assets: &Assets<Mesh>,
    clip: Mat4,
    ids: &[RefU64],
    rect: Option<[[f32; 2]; 2]>,
) -> Vec<Anchor> {
    let ids: HashSet<_> = ids.iter().copied().collect();
    let mut result = vec![];
    for (entity, handle, transform, visible, target) in instances {
        if !visible.get() || rect.is_none() && !ids.contains(&target.refno) {
            continue;
        }
        let Some(mesh) = assets.get(&handle.0) else {
            continue;
        };
        let world = transform.to_matrix();
        let mut a = Anchor::named(
            target.refno,
            pdms(transform.translation()),
            target.noun.to_string(),
        );
        a.instance = entity.to_bits();
        a.segment = target.segment.as_deref().cloned();
        if let Some([min, max]) = rect {
            let Ok(verts) = mesh.try_attribute(Mesh::ATTRIBUTE_POSITION) else {
                continue;
            };
            let Some(verts) = verts.as_float3() else {
                continue;
            };
            let m = clip * world;
            let mut lo = Vec2::splat(f32::INFINITY);
            let mut hi = -lo;
            for p in verts {
                let v = m * Vec3::from(*p).extend(1.);
                if v.w <= 0. || v.z <= 0. || v.z > v.w {
                    continue;
                }
                let uv = Vec2::new(v.x, -v.y) * (0.5 / v.w) + Vec2::splat(0.5);
                lo = lo.min(uv);
                hi = hi.max(uv);
            }
            if !lo.cmple(max.into()).all() || !hi.cmpge(min.into()).all() {
                continue;
            }
        } else {
            a.mesh = triangles(mesh, world);
            if a.mesh.is_empty() {
                continue;
            }
        }
        result.push(a)
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graphics_discards_coplanar_diagonal() {
        let a = [0., 0., 0.];
        let b = [1., 0., 0.];
        let c = [1., 1., 0.];
        let d = [0., 1., 0.];
        let f = edges(&[[a, b, c], [a, c, d]], [a, b, c], a);
        assert_eq!(f.len(), 5);
        assert!(
            !f.iter()
                .any(|x| matches!(x.geom,Geometry::Line(p,q) if [p,q]==[a,c]||[p,q]==[c,a]))
        );
    }
    #[test]
    fn scaled_axis_is_converted_back_to_pdms_once() {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, Default::default());
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[-1., -1., 0.], [1., 1., 1.], [0., 0., 0.]],
        );
        let f = axis(
            &mesh,
            scene_transform().to_matrix() * Mat4::from_scale(Vec3::new(5., 5., 200.)),
        )
        .unwrap();
        let Geometry::Line(a, b) = f.geom else {
            panic!()
        };
        assert!(m::distance(a, [0.; 3]) < 0.01 && m::distance(b, [0., 0., 200.]) < 0.01)
    }
}
