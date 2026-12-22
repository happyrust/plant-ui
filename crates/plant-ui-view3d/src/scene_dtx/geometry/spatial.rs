//! 对已经入选的同材质页试排。空间键只影响装箱顺序，裁剪仍以完整网格和原件可见名单为准。
use super::*;
use bevy::camera::primitives::MeshAabb;

// 每轴 10 位，交错为一个 30 位 Morton 键。各轴共用比例，避免把薄层拉成正方体。
fn spread(mut v: u32) -> u32 {
    v = (v | (v << 16)) & 0x0300_00ff;
    v = (v | (v << 8)) & 0x0300_f00f;
    v = (v | (v << 4)) & 0x030c_30c3;
    (v | (v << 2)) & 0x0924_9249
}

fn morton(point: Vec3, lo: Vec3, span: f32) -> u32 {
    let q = ((point - lo) / span * 1023.)
        .clamp(Vec3::ZERO, Vec3::splat(1023.))
        .as_uvec3();
    spread(q.x) | (spread(q.y) << 1) | (spread(q.z) << 2)
}

// 连续网格按未焊接的顶点数保守估算。同页同一原型只存一次几何，地址和索引逐件计量。
fn upper_bound(pages: &[Vec<Part>], storage: Storage) -> usize {
    let mut seen = HashSet::new();
    let mut bytes = 0usize;
    for page in pages {
        seen.clear();
        let mut geometry = 0;
        let mut mesh = 0;
        for p in page {
            if seen.insert(p.mesh) {
                geometry += p.count * VERTEX_BYTES;
            }
            mesh += p.count * 4 + if p.linear { 0 } else { p.indices * 2 };
        }
        bytes = bytes.saturating_add(PageLayout::new(storage, geometry, page.len(), mesh).bytes());
    }
    bytes
}

fn candidate(pages: &[Vec<Part>], meshes: &Assets<Mesh>) -> Option<VecDeque<Vec<Part>>> {
    let mut origins = HashMap::new();
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut parts = Vec::with_capacity(pages.iter().map(Vec::len).sum());
    for part in pages.iter().flatten() {
        let affine = part.world.affine();
        if !affine.is_finite() || affine.matrix3.determinant() <= 0. {
            // 构建器同样拒绝翻转和非有限变换。它们由原件绘制，避免影响整组有效网格。
            continue;
        }
        let origin = origins.entry(part.mesh).or_insert_with(|| {
            meshes
                .get(part.mesh)?
                .get_aabb()
                .map(|b| Vec3::from(b.center))
        });
        let center = part.world.transform_point((*origin)?);
        if !center.is_finite() {
            return None;
        }
        lo = lo.min(center);
        hi = hi.max(center);
        parts.push((part, center));
    }
    let span = (hi - lo).max_element();
    if parts.len() < MIN_OBJECTS || !span.is_finite() || span <= 0. {
        return None;
    }
    // 可能占用整行纹理的大原型统一使用其最小空间键，避免复制到许多页。
    let mut shared = HashMap::<AssetId<Mesh>, u32>::new();
    let mut keyed = Vec::with_capacity(parts.len());
    for (part, center) in parts {
        let key = morton(center, lo, span);
        if part.count * VERTEX_BYTES >= storage::TEXTURE_WIDTH * 16 {
            shared
                .entry(part.mesh)
                .and_modify(|x| *x = (*x).min(key))
                .or_insert(key);
        }
        keyed.push((part, key));
    }
    for (part, key) in &mut keyed {
        if part.count * VERTEX_BYTES >= storage::TEXTURE_WIDTH * 16
            && let Some(&first) = shared.get(&part.mesh)
        {
            *key = first;
        }
    }
    // 同键时保留原型、成本和实体的确定顺序。
    keyed.sort_by_key(|&(_, key)| key);
    let n = keyed.len();
    let result = pack(keyed.into_iter().map(|(part, _)| part.clone()));
    (result.len() <= pages.len() && result.iter().map(Vec::len).sum::<usize>() == n)
        .then_some(result)
}

pub(super) fn repack(
    mut pages: VecDeque<Vec<Part>>,
    meshes: &Assets<Mesh>,
    storage: Storage,
    budget: usize,
) -> (VecDeque<Vec<Part>>, usize) {
    if pages.len() < 2 {
        return (pages, 0);
    }
    let mut reserved = upper_bound(pages.make_contiguous(), storage);
    if reserved > budget {
        return (pages, 0);
    }
    let mut reordered = 0;
    let mut output = VecDeque::new();
    while let Some(page) = pages.front() {
        let first = &page[0];
        let n = pages
            .iter()
            .take_while(|p| p[0].material == first.material && p[0].linear == first.linear)
            .count();
        if n > 1 {
            let only_group = output.is_empty() && n == pages.len();
            let group = &pages.make_contiguous()[..n];
            if let Some(mut trial) = candidate(group, meshes) {
                let old = if only_group {
                    reserved
                } else {
                    upper_bound(group, storage)
                };
                let new = upper_bound(trial.make_contiguous(), storage);
                // 为尚未处理的材料保留原预算，跨页复用损失限制在该组估算值的 1/16。
                if new <= old.saturating_add(old / 16) && new <= budget - (reserved - old) {
                    reserved = reserved - old + new;
                    reordered += trial.len();
                    output.append(&mut trial);
                    pages.drain(..n);
                    continue;
                }
            }
        }
        output.extend(pages.drain(..n));
    }
    (output, reordered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Assets<Mesh>, VecDeque<Vec<Part>>) {
        let mut world = World::new();
        let mut meshes = Assets::<Mesh>::default();
        // 同一变换原点，几何中心相隔很远。旋转后应按真实世界中心拆为两组。
        let ids = [-300., 300.].map(|x| {
            let mut mesh = Mesh::from(Cuboid::from_size(Vec3::splat(2.)));
            mesh.translate_by(Vec3::new(x, 0., 0.));
            meshes.add(mesh)
        });
        let world_from_local = GlobalTransform::from(
            Transform::from_xyz(-6., 7., -9.)
                .with_scale(Vec3::new(2., 3., 1.))
                .with_rotation(Quat::from_rotation_y(std::f32::consts::PI)),
        );
        let parts = (0..PAGE_OBJECTS * 2)
            .map(|i| Part {
                entity: world.spawn_empty().id(),
                mesh: ids[i % 2].id(),
                material: AssetId::default(),
                world: world_from_local,
                cell: IVec3::ZERO,
                count: 24,
                indices: 36,
                linear: false,
                cost: 0,
            })
            .collect::<Vec<_>>();
        (meshes, pack(parts))
    }

    fn members(pages: &VecDeque<Vec<Part>>) -> Vec<Entity> {
        let mut entities: Vec<_> = pages.iter().flatten().map(|p| p.entity).collect();
        entities.sort_unstable();
        entities
    }

    #[test]
    fn world_centers_cluster_coincident_origins_and_preserve_every_row() {
        let (meshes, original) = fixture();
        assert_eq!(original.len(), 2);
        let expected = members(&original);
        for storage in [Storage::Texture, Storage::Buffer] {
            let (mut result, changed) = repack(original.clone(), &meshes, storage, MAX_BYTES);
            assert_eq!(changed, 2);
            assert_eq!(members(&result), expected);
            let mut actual = 0;
            for (i, page) in result.iter().enumerate() {
                assert!(page.iter().all(|p| p.mesh == page[0].mesh));
                assert_eq!(page.len(), PAGE_OBJECTS);
                let mut builder = PageBuilder::default();
                for part in page {
                    assert!(builder.push(part, meshes.get(part.mesh).unwrap()));
                }
                assert_eq!(builder.triangles(), 12 * PAGE_OBJECTS);
                assert!(if i == 0 {
                    builder.hi.x < -500.
                } else {
                    builder.lo.x > 500.
                });
                actual += builder.layout(storage).bytes();
            }
            assert_eq!(actual, upper_bound(result.make_contiguous(), storage));
        }
    }

    #[test]
    fn mixing_small_and_large_linear_meshes_saves_a_page_without_losing_triangles() {
        let mut world = World::new();
        let mut meshes = Assets::<Mesh>::default();
        let mut parts = Vec::new();
        for count in [36, 300] {
            let mut mesh = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            );
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_POSITION,
                [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]].repeat(count / 3),
            );
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0., 0., 1.]; count]);
            let id = meshes.add(mesh);
            for i in 0..PAGE_OBJECTS {
                let x = if i < PAGE_OBJECTS / 2 { -500. } else { 500. };
                parts.push(Part {
                    entity: world.spawn_empty().id(),
                    mesh: id.id(),
                    material: AssetId::default(),
                    world: GlobalTransform::from_translation(Vec3::X * x),
                    cell: IVec3::ZERO,
                    count,
                    indices: count,
                    linear: true,
                    cost: 0,
                });
            }
        }
        let original = pack(parts);
        assert_eq!(original.len(), 3);
        let expected = members(&original);
        for storage in [Storage::Texture, Storage::Buffer] {
            let (result, changed) = repack(original.clone(), &meshes, storage, MAX_BYTES);
            assert_eq!((result.len(), changed), (2, 2));
            assert_eq!(members(&result), expected);
            for page in &result {
                let mut builder = PageBuilder::default();
                for part in page {
                    assert!(builder.push(part, meshes.get(part.mesh).unwrap()));
                }
                assert_eq!(builder.triangles(), PAGE_OBJECTS / 2 * (36 + 300) / 3);
                assert!(builder.hi.x - builder.lo.x <= 1.);
            }
        }
    }

    #[test]
    fn tight_budget_or_different_materials_keep_original_pages() {
        let (meshes, mut pages) = fixture();
        let budget = upper_bound(pages.make_contiguous(), Storage::Texture);
        let before = members(&pages);
        let (saved, changed) = repack(pages.clone(), &meshes, Storage::Texture, budget - 1);
        assert_eq!(changed, 0);
        assert_eq!(members(&saved), before);
        assert_ne!(saved[0][0].mesh, saved[0][1].mesh);
        for part in &mut pages[1] {
            part.material = AssetId::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(123),
            };
        }
        let (saved, changed) = repack(pages, &meshes, Storage::Texture, MAX_BYTES);
        assert_eq!(changed, 0);
        assert_eq!(members(&saved), before);
        assert_ne!(saved[0][0].material, saved[1][0].material);
    }

    #[test]
    fn tiny_tail_cannot_drop_selected_rows() {
        let (meshes, mut pages) = fixture();
        pages[0].truncate(PAGE_OBJECTS - 3);
        pages[1].truncate(MIN_OBJECTS);
        let before = members(&pages);
        let (saved, changed) = repack(pages, &meshes, Storage::Texture, MAX_BYTES);
        assert_eq!(changed, 0);
        assert_eq!(members(&saved), before);
        assert_eq!(saved.len(), 2);
    }

    #[test]
    fn invalid_transforms_fall_back_without_disabling_valid_neighbors() {
        let (meshes, mut pages) = fixture();
        let invalid = pages[0][0].entity;
        pages[0][0].world = GlobalTransform::from_scale(Vec3::new(-1., 1., 1.));
        let mut before = members(&pages);
        before.retain(|&e| e != invalid);
        let (saved, changed) = repack(pages, &meshes, Storage::Buffer, MAX_BYTES);
        assert_eq!(changed, 2);
        assert_eq!(members(&saved), before);
    }

    #[test]
    fn duplicate_geometry_cannot_consume_the_next_groups_budget() {
        let (mut meshes, mut original) = fixture();
        // 让每一页独占一组网格，重排时这些原型会跨页重复存放。
        for page in &mut original {
            for pair in page.as_chunks_mut::<2>().0 {
                let id = meshes.add(Mesh::from(Cuboid::from_size(Vec3::ONE)));
                for (i, p) in pair.iter_mut().enumerate() {
                    p.mesh = id.id();
                    p.world = GlobalTransform::from_translation(Vec3::X * i as f32);
                }
            }
        }
        let mut trial = candidate(original.make_contiguous(), &meshes).unwrap();
        let old = upper_bound(original.make_contiguous(), Storage::Buffer);
        let new = upper_bound(trial.make_contiguous(), Storage::Buffer);
        assert!(new > old + old / 16);
        let (saved, changed) = repack(original.clone(), &meshes, Storage::Buffer, MAX_BYTES);
        assert_eq!(changed, 0);
        assert_eq!(members(&saved), members(&original));
        assert_eq!(saved[0][0].mesh, saved[0][1].mesh);
    }

    #[test]
    fn non_finite_and_degenerate_center_ranges_preserve_the_plan() {
        let (meshes, mut pages) = fixture();
        let mesh = pages[0][0].mesh;
        for p in pages.iter_mut().flatten() {
            p.mesh = mesh;
        }
        assert!(candidate(pages.make_contiguous(), &meshes).is_none());
        pages[0][0].world = GlobalTransform::from_translation(Vec3::splat(f32::MAX));
        pages[0][1].world = GlobalTransform::from_translation(Vec3::splat(-f32::MAX));
        assert!(candidate(pages.make_contiguous(), &meshes).is_none());
    }

    #[test]
    fn morton_interleaves_axes_including_the_largest_coordinate() {
        assert_eq!(spread(1023), 0x0924_9249);
        assert_eq!(
            morton(Vec3::splat(10.), Vec3::splat(-10.), 20.),
            (1 << 30) - 1
        );
        assert_eq!(morton(Vec3::X, Vec3::ZERO, 1023.), 1);
        assert_eq!(morton(Vec3::Y, Vec3::ZERO, 1023.), 2);
        assert_eq!(morton(Vec3::Z, Vec3::ZERO, 1023.), 4);
    }
}
