use super::*;
use bevy::ecs::query::Allow;
use bevy::ecs::system::SystemParam;
use bevy::mesh::Indices;
use bevy::picking::mesh_picking::ray_cast::{Backfaces, ray_mesh_intersection};

#[derive(Default)]
pub(crate) struct PickIndex {
    cells: HashMap<IVec3, Cell>,
}

#[derive(Default)]
struct Cell {
    parts: Vec<(Entity, Sphere)>,
    radius: f32,
}

impl PickIndex {
    pub(super) fn insert(&mut self, id: Entity, sphere: Sphere) {
        let key = (sphere.center / scene_blocks::CELL).floor().as_ivec3();
        let cell = self.cells.entry(key).or_default();
        cell.parts.push((id, sphere));
        cell.radius = cell.radius.max(sphere.radius());
    }
}

fn intersects(ray: Ray3d, center: Vec3, radius: f32, limit: f32) -> bool {
    let offset = center - ray.origin;
    let depth = offset.dot(*ray.direction).clamp(0., limit);
    let margin = (center.abs() + ray.origin.abs()).max_element() * (32. * f32::EPSILON);
    (offset - *ray.direction * depth).length_squared() <= (radius + margin).powi(2)
}

#[derive(SystemParam)]
pub(crate) struct Originals<'w, 's> {
    parts: Query<
        'w,
        's,
        (
            &'static ModelPickTarget,
            &'static GlobalTransform,
            &'static Mesh3d,
        ),
        Allow<Disabled>,
    >,
}

impl Originals<'_, '_> {
    pub(crate) fn hit(
        &self,
        index: &PickIndex,
        camera: &Camera,
        transform: &GlobalTransform,
        uv: [f32; 2],
        meshes: &Assets<Mesh>,
    ) -> Option<(RefU64, Vec3)> {
        let size = camera.logical_viewport_size()?;
        let ray = camera
            .viewport_to_world(transform, Vec2::from_array(uv) * size)
            .ok()?;
        self.cast(index, ray, meshes)
    }

    fn cast(&self, index: &PickIndex, ray: Ray3d, meshes: &Assets<Mesh>) -> Option<(RefU64, Vec3)> {
        let mut best = f32::INFINITY;
        let mut result = None;
        for (key, cell) in &index.cells {
            let center = (key.as_vec3() + Vec3::splat(0.5)) * scene_blocks::CELL;
            if !intersects(ray, center, cell.radius + scene_blocks::CELL, best) {
                continue;
            }
            for &(id, sphere) in &cell.parts {
                if !intersects(ray, sphere.center, sphere.radius(), best) {
                    continue;
                }
                let Ok((target, world, handle)) = self.parts.get(id) else {
                    continue;
                };
                let Some(mesh) = meshes.get(&handle.0) else {
                    continue;
                };
                if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
                    continue;
                }
                let Some(positions) = mesh
                    .try_attribute(Mesh::ATTRIBUTE_POSITION)
                    .ok()
                    .and_then(|a| a.as_float3())
                else {
                    continue;
                };
                let world = world.affine();
                let hit = match mesh.try_indices_option() {
                    Ok(Some(Indices::U16(i))) => ray_mesh_intersection(
                        ray,
                        &world,
                        positions,
                        None,
                        Some(i),
                        None,
                        Backfaces::Cull,
                    ),
                    Ok(Some(Indices::U32(i))) => ray_mesh_intersection(
                        ray,
                        &world,
                        positions,
                        None,
                        Some(i),
                        None,
                        Backfaces::Cull,
                    ),
                    Ok(None) => ray_mesh_intersection::<u32>(
                        ray,
                        &world,
                        positions,
                        None,
                        None,
                        None,
                        Backfaces::Cull,
                    ),
                    Err(_) => None,
                };
                if let Some(hit) = hit
                    && hit.distance < best
                {
                    best = hit.distance;
                    result = Some((target.refno, hit.point));
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::camera::primitives::MeshAabb;
    use bevy::ecs::system::SystemState;

    #[test]
    fn anchor_uses_the_front_original_even_when_only_the_back_is_drawn() {
        let mut world = World::new();
        let mut assets = Assets::<Mesh>::default();
        let mesh = Mesh::from(Cuboid::new(2., 2., 2.));
        let bounds = mesh.get_aabb().unwrap();
        let handle = assets.add(mesh);
        let mut index = PickIndex::default();
        for (id, z) in [(1, -30.), (2, -240.), (3, -8.)] {
            let transform = GlobalTransform::from_translation(Vec3::new(0., 0., z));
            let mut entity = world.spawn((
                ModelPickTarget {
                    segment: None,
                    refno: RefU64(id),
                    noun: "TUBI".into(),
                },
                transform,
                Mesh3d(handle.clone()),
            ));
            if id == 1 {
                entity.insert(Disabled);
            }
            if id != 3 {
                index.insert(
                    entity.id(),
                    Sphere::from_bounds(&bounds, &transform).unwrap(),
                );
            }
        }
        let mut state = SystemState::<Originals>::new(&mut world);
        let parts = state.get(&world).unwrap();
        let hit = parts
            .cast(&index, Ray3d::new(Vec3::ZERO, Dir3::NEG_Z), &assets)
            .unwrap();
        assert_eq!(hit.0, RefU64(1));
        assert!((hit.1.z + 29.).abs() < 0.001);
        assert!(
            parts
                .cast(
                    &index,
                    Ray3d::new(Vec3::new(3., 0., 0.), Dir3::NEG_Z),
                    &assets
                )
                .is_none()
        );
    }
}
