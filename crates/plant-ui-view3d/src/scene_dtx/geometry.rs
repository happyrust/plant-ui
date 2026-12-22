//! 生成只读几何、对象矩阵、地址和索引。超限或不合规的网格继续由原实体绘制。
use super::*;
use bevy::{
    camera::primitives::Aabb,
    mesh::{Indices, MeshVertexAttribute, VertexAttributeValues},
    render::render_resource::VertexFormat,
};

pub(super) const ADDRESS: MeshVertexAttribute =
    MeshVertexAttribute::new("DtxAddress", 1_500_821_155, VertexFormat::Uint32);
const TEXELS: usize = 1024;
// 连续三角列表可直接使用顶点地址，非连续索引保留 u16 索引缓冲。
const PAGE_VERTICES: usize = u16::MAX as usize;
const LINEAR_VERTICES: usize = 384 * 1024;
// 与 dtx.wesl 的地址解码一致。低位可容纳完全没有重复顶点的最大页。
const ROW_SHIFT: u32 = 19;
const VERTEX_MASK: u32 = (1 << ROW_SHIFT) - 1;
const _: () = assert!(LINEAR_VERTICES <= 1 << ROW_SHIFT && PAGE_OBJECTS <= 1 << (32 - ROW_SHIFT));
const VERTEX_BYTES: usize = 24;
const PAGE_INDICES: usize = 384 * 1024;
const PAGE_OBJECTS: usize = 2048;
const MAX_VERTICES: usize = PAGE_VERTICES;
// 容量按原始 f32 坐标与法线、索引、变换和显隐表的字节数计，溢出部分继续绘制原件。
const MATERIAL_TEXELS: usize = 7;
const OBJECT_BYTES: usize = MATERIAL_TEXELS * 16 + 1;
const MAX_COPIES: usize = 8192;
pub(super) struct Part {
    pub(super) entity: Entity,
    pub(super) mesh: AssetId<Mesh>,
    pub(super) material: AssetId<SglLookMaterial>,
    pub(super) world: GlobalTransform,
    cell: IVec3,
    count: usize,
    indices: usize,
    linear: bool,
    cost: u32,
}
struct Source<'a> {
    pos: &'a [[f32; 3]],
    normals: &'a [[f32; 3]],
    indices: Option<&'a Indices>,
}
impl<'a> Source<'a> {
    fn linear(&self) -> bool {
        self.indices.is_none_or(|indices| {
            indices.len() == self.pos.len() && indices.iter().eq(0..self.pos.len())
        })
    }
    fn read(mesh: &'a Mesh) -> Option<Self> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return None;
        }
        let VertexAttributeValues::Float32x3(pos) =
            mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()?
        else {
            return None;
        };
        let VertexAttributeValues::Float32x3(normals) =
            mesh.try_attribute(Mesh::ATTRIBUTE_NORMAL).ok()?
        else {
            return None;
        };
        let indices = mesh.try_indices_option().ok()?;
        let n = indices.map_or(pos.len(), Indices::len);
        if pos.is_empty()
            || pos.len() > MAX_VERTICES
            || pos.len() != normals.len()
            || n == 0
            || n > PAGE_INDICES
            || !n.is_multiple_of(3)
        {
            return None;
        }
        Some(Self {
            pos,
            normals,
            indices,
        })
    }
}

pub(super) struct PageBuilder {
    geometry: Vec<u8>,
    transforms: Vec<u8>,
    // 同一原型的后续实例只需替换地址中的对象序号。
    first_instance: HashMap<AssetId<Mesh>, usize>,
    vertices: HashMap<([u32; 3], [u32; 3]), u32>,
    addresses: Vec<u32>,
    indices: Vec<u16>,
    linear: bool,
    sources: Vec<Entity>,
    lo: Vec3,
    hi: Vec3,
}
impl Default for PageBuilder {
    fn default() -> Self {
        Self {
            geometry: vec![],
            transforms: vec![],
            first_instance: default(),
            vertices: default(),
            addresses: vec![],
            indices: vec![],
            linear: false,
            sources: vec![],
            lo: Vec3::splat(f32::INFINITY),
            hi: Vec3::splat(f32::NEG_INFINITY),
        }
    }
}

fn put<const N: usize>(dst: &mut Vec<u8>, value: [f32; N]) {
    for v in value {
        dst.extend_from_slice(&v.to_ne_bytes());
    }
}
fn texture(width: usize, format: TextureFormat, mut bytes: Vec<u8>) -> Image {
    let stride = width
        * if format == TextureFormat::Rgba32Float {
            16
        } else {
            1
        };
    let height = bytes.len().div_ceil(stride);
    bytes.resize(stride * height, 0);
    let mut image = Image::new(
        Extent3d {
            width: width as u32,
            height: height as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        bytes,
        format,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = bevy::image::ImageSampler::nearest();
    image
}
impl PageBuilder {
    fn fits(&self, part: &Part) -> bool {
        self.sources.len() < PAGE_OBJECTS
            && (self.sources.is_empty() || self.linear == part.linear)
            && self.addresses.len() + part.count
                <= if part.linear {
                    LINEAR_VERTICES
                } else {
                    PAGE_VERTICES
                }
            && self.indices.len() + part.indices <= PAGE_INDICES
    }
    // 与 Bevy 实际的四个上传资产一一对应，整张网格只记一次。
    pub(super) fn asset_bytes(&self) -> [usize; 4] {
        [
            self.geometry.len().next_multiple_of(TEXELS * 16),
            self.transforms.len(),
            self.sources.len(),
            self.addresses.len() * 4 + self.indices.len() * 2,
        ]
    }
    pub(super) fn bytes(&self) -> usize {
        self.asset_bytes().into_iter().sum()
    }
    pub(super) fn push(&mut self, part: &Part, mesh: &Mesh) -> bool {
        if !self.fits(part) {
            return false;
        }
        let Some(src) = Source::read(mesh) else {
            return false;
        };
        let affine = part.world.affine();
        if !affine.is_finite() || affine.matrix3.determinant() <= 0. {
            return false;
        }
        let normal = affine.matrix3.inverse().transpose();
        if !normal.is_finite()
            || part.linear && !src.linear()
            || src.pos.len() != part.count
            || src.indices.map_or(src.pos.len(), Indices::len) != part.indices
            || src
                .indices
                .is_some_and(|idx| idx.iter().any(|i| i >= src.pos.len()))
        {
            return false;
        }
        let Some(bounds) = Aabb::enclosing(src.pos.iter().map(|p| Vec3::from(*p))) else {
            return false;
        };
        let center = part.world.transform_point(bounds.center.into());
        let h = bounds.half_extents;
        let half: Vec3 = (affine.matrix3.x_axis.abs() * h.x
            + affine.matrix3.y_axis.abs() * h.y
            + affine.matrix3.z_axis.abs() * h.z)
            .into();
        if !(center + half).is_finite()
            || !(center - half).is_finite()
            || src
                .pos
                .iter()
                .chain(src.normals)
                .any(|v| !Vec3::from(*v).is_finite())
        {
            return false;
        }
        self.lo = self.lo.min(center - half);
        self.hi = self.hi.max(center + half);
        let offset = self.addresses.len();
        let object = (self.sources.len() as u32) << ROW_SHIFT;
        if let Some(&first) = self.first_instance.get(&part.mesh) {
            self.addresses.extend_from_within(first..first + part.count);
            for address in &mut self.addresses[offset..] {
                *address = object | (*address & VERTEX_MASK);
            }
        } else {
            self.first_instance.insert(part.mesh, offset);
            // 连续三角列表通常逐面重复顶点。只复用位置与法线逐位相同的记录，保留硬边和三角形顺序。
            self.vertices.clear();
            for (&p, &n) in src.pos.iter().zip(src.normals) {
                let mut append = || {
                    let vertex = (self.geometry.len() / VERTEX_BYTES) as u32;
                    put(&mut self.geometry, p);
                    put(&mut self.geometry, n);
                    vertex
                };
                let vertex = if part.linear {
                    *self
                        .vertices
                        .entry((p.map(f32::to_bits), n.map(f32::to_bits)))
                        .or_insert_with(append)
                } else {
                    append()
                };
                self.addresses.push(object | vertex);
            }
        }
        self.linear = part.linear;
        if !self.linear
            && let Some(idx) = src.indices
        {
            self.indices.extend(idx.iter().map(|i| (i + offset) as u16));
        } else if !self.linear {
            self.indices
                .extend((offset..offset + part.count).map(|i| i as u16));
        }
        for col in part.world.to_matrix().to_cols_array_2d() {
            put(&mut self.transforms, col);
        }
        for col in [normal.x_axis, normal.y_axis, normal.z_axis] {
            put(&mut self.transforms, [col.x, col.y, col.z, 0.]);
        }
        self.sources.push(part.entity);
        true
    }
    pub(super) fn triangles(&self) -> usize {
        (if self.linear {
            self.addresses.len()
        } else {
            self.indices.len()
        }) / 3
    }
    pub(super) fn admitted(&self, used: usize) -> bool {
        self.sources.len() >= MIN_OBJECTS && self.bytes() <= MAX_BYTES.saturating_sub(used)
    }

    pub(super) fn finish(
        self,
        material: &SglLookMaterial,
        images: &mut Assets<Image>,
    ) -> (Mesh, DtxMaterial, Vec<Entity>) {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(ADDRESS, VertexAttributeValues::Uint32(self.addresses));
        if !self.linear {
            mesh.insert_indices(Indices::U16(self.indices));
        }
        mesh.final_aabb = Some(Aabb::from_min_max(self.lo, self.hi).into());
        let mat = DtxMaterial {
            params: material.params,
            env: material.env.clone(),
            geometry: images.add(texture(TEXELS, TextureFormat::Rgba32Float, self.geometry)),
            objects: images.add(texture(
                MATERIAL_TEXELS,
                TextureFormat::Rgba32Float,
                self.transforms,
            )),
            mask: images.add(texture(
                self.sources.len(),
                TextureFormat::R8Unorm,
                vec![0; self.sources.len()],
            )),
        };
        (mesh, mat, self.sources)
    }
}

pub(super) fn plan(
    parts: &Parts,
    meshes: &Assets<Mesh>,
    materials: &Assets<SglLookMaterial>,
    assigned: &HashMap<Entity, (AssetId<Mesh>, GlobalTransform)>,
) -> VecDeque<Vec<Part>> {
    let mut freq = HashMap::<AssetId<Mesh>, usize>::new();
    for (_, _, _, mesh, ..) in parts.iter() {
        *freq.entry(mesh.0.id()).or_default() += 1;
    }
    let mut list = Vec::new();
    let mut linear_by_id = HashMap::new();
    for (entity, model, world, mesh, mat, masked) in parts.iter() {
        let id = mesh.0.id();
        if assigned.contains_key(&entity)
            || model.line
            || model.colour[3] != 255
            || masked
            || freq[&id] > MAX_COPIES
        {
            continue;
        }
        let Some(material) = materials.get(&mat.0) else {
            continue;
        };
        if material.opacity() != 1. || material.params.flags.z != 0 || material.params.flags.w != 0
        {
            continue;
        }
        let Some(src) = meshes.get(id).and_then(Source::read) else {
            continue;
        };
        let linear = *linear_by_id.entry(id).or_insert_with(|| src.linear());
        // 共享原型的提交收益按网格而非实例计算。优先打包节省提交多且字节少的对象。
        let indices = src.indices.map_or(src.pos.len(), Indices::len);
        let cost = (src.pos.len() * VERTEX_BYTES
            + freq[&id].min(64)
                * (src.pos.len() * 4 + if linear { 0 } else { indices * 2 } + OBJECT_BYTES))
            .ilog2();
        let cell = (world.translation() / scene_blocks::CELL)
            .floor()
            .as_ivec3();
        list.push(Part {
            entity,
            mesh: id,
            material: mat.0.id(),
            world: *world,
            cell,
            count: src.pos.len(),
            indices,
            linear,
            cost,
        });
    }
    // 每一份原型通常节省一次提交。先把小原型排进预算，随后按空间、原型及实体稳定分组。
    list.sort_unstable_by_key(|p| {
        (
            p.material,
            !p.linear,
            p.cost,
            p.mesh,
            p.cell.to_array(),
            p.entity,
        )
    });
    let mut pages = VecDeque::new();
    let mut page = Vec::<Part>::new();
    let (mut vertices, mut indices) = (0, 0);
    for item in list {
        // 小格相邻排列，按材质和容量截断。重复原型尽可能留在同一页。
        if page.len() >= PAGE_OBJECTS
            || vertices + item.count
                > (if item.linear {
                    LINEAR_VERTICES
                } else {
                    PAGE_VERTICES
                })
            || indices + item.indices > PAGE_INDICES
            || page
                .last()
                .is_some_and(|p| p.material != item.material || p.linear != item.linear)
        {
            if page.len() >= MIN_OBJECTS {
                pages.push_back(std::mem::take(&mut page))
            } else {
                page.clear()
            }
            vertices = 0;
            indices = 0;
        }
        vertices += item.count;
        indices += item.indices;
        page.push(item);
    }
    if page.len() >= MIN_OBJECTS {
        pages.push_back(page)
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sequential_indices_keep_original_triangle_order_without_an_index_buffer() {
        let mut world = World::new();
        let id = world.spawn_empty().id();
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0., 0., 1.]; 3]);
        mesh.insert_indices(Indices::U32(vec![0, 1, 2]));
        let mut item = part(id, &mesh, GlobalTransform::IDENTITY);
        item.linear = Source::read(&mesh).unwrap().linear();
        assert!(item.linear);
        let mut page = PageBuilder::default();
        assert!(page.push(&item, &mesh));
        assert_eq!(page.addresses, [0, 1, 2]);
        assert!(page.indices.is_empty());
        mesh.insert_indices(Indices::U32(vec![1, 2, 0]));
        assert!(!Source::read(&mesh).unwrap().linear());
    }

    #[test]
    fn linear_welding_preserves_triangle_order_seams_and_object_bits() {
        let mut world = World::new();
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        let p = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
        ];
        let mut normals = [[0., 0., 1.]; 6];
        normals[4] = [1., 0., 0.];
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, p.to_vec());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals.to_vec());
        let mut page = PageBuilder::default();
        for row in 0..2 {
            let mut source = part(world.spawn_empty().id(), &mesh, GlobalTransform::IDENTITY);
            source.linear = true;
            assert!(page.push(&source, &mesh));
            let expected = [0, 1, 2, 0, 3, 4].map(|id| (row << ROW_SHIFT) | id);
            assert_eq!(&page.addresses[page.addresses.len() - 6..], &expected);
            for (i, &address) in expected.iter().enumerate() {
                let offset = ((address & VERTEX_MASK) as usize) * VERTEX_BYTES;
                let mut original = Vec::new();
                put(&mut original, p[i]);
                put(&mut original, normals[i]);
                assert_eq!(&page.geometry[offset..offset + VERTEX_BYTES], &original);
            }
        }
        assert_eq!(page.geometry.len(), 5 * VERTEX_BYTES);
        assert_eq!(page.triangles(), 4);
        assert!(page.indices.is_empty());
    }

    fn cube() -> Mesh {
        Mesh::from(Cuboid::from_size(Vec3::ONE))
    }
    fn part(entity: Entity, mesh: &Mesh, world: GlobalTransform) -> Part {
        let src = Source::read(mesh).unwrap();
        Part {
            entity,
            mesh: AssetId::default(),
            material: AssetId::default(),
            world,
            cell: IVec3::ZERO,
            count: src.pos.len(),
            indices: src.indices.map_or(src.pos.len(), Indices::len),
            linear: false,
            cost: 0,
        }
    }
    #[test]
    fn two_objects_share_local_vertices_but_keep_separate_transforms_and_indices() {
        let mesh = cube();
        let mut page = PageBuilder::default();
        let mut world = World::new();
        let a = world.spawn_empty().id();
        let b = world.spawn_empty().id();
        let first = part(a, &mesh, GlobalTransform::IDENTITY);
        let second = part(
            b,
            &mesh,
            GlobalTransform::from(
                Transform::from_xyz(5., -4., 3.).with_scale(Vec3::new(2., 3., 4.)),
            ),
        );
        assert!(page.push(&first, &mesh));
        assert!(page.push(&second, &mesh));
        assert_eq!(page.sources, [a, b]);
        assert_eq!(page.addresses.len(), 48);
        assert_eq!(page.geometry.len(), 24 * 24);
        assert_eq!(page.transforms.len(), 2 * 7 * 16);
        for i in 0..24 {
            assert_eq!(page.addresses[i], i as u32);
            assert_eq!(page.addresses[i + 24], (1 << ROW_SHIFT) | i as u32);
        }
        for i in 0..36 {
            assert_eq!(page.indices[i + 36], page.indices[i] + 24);
        }
        assert_eq!(page.lo, Vec3::new(-0.5, -5.5, -0.5));
        assert_eq!(page.hi, Vec3::new(6., 0.5, 5.));
        let read = |offset: usize| {
            f32::from_ne_bytes(page.transforms[offset..offset + 4].try_into().unwrap())
        };
        assert_eq!(read(7 * 16 + 3 * 16), 5.);
        assert_eq!(read(7 * 16 + 4 * 16), 0.5);
        assert_eq!(read(7 * 16 + 6 * 16 + 8), 0.25);
    }
    #[test]
    fn invalid_parts_never_leave_partial_geometry() {
        let mut world = World::new();
        let id = world.spawn_empty().id();
        let mut page = PageBuilder::default();
        let mut mesh = cube();
        let mut source = part(id, &mesh, GlobalTransform::IDENTITY);
        assert!(page.push(&source, &mesh));
        let before = page.bytes();
        for scale in [Vec3::ZERO, Vec3::new(-1., 1., 1.), Vec3::splat(f32::NAN)] {
            source.world = GlobalTransform::from_scale(scale);
            assert!(!page.push(&source, &mesh));
        }
        source.world = GlobalTransform::IDENTITY;
        mesh.insert_indices(Indices::U32(vec![0, 1, 24]));
        source.indices = 3;
        assert!(!page.push(&source, &mesh));
        assert_eq!(page.bytes(), before);
        assert_eq!(page.sources, [id]);
        mesh.remove_attribute(Mesh::ATTRIBUTE_NORMAL);
        assert!(Source::read(&mesh).is_none());
        assert!(
            Source::read(&Mesh::new(
                PrimitiveTopology::LineList,
                RenderAssetUsages::default()
            ))
            .is_none()
        );
    }
    #[test]
    fn address_limit_does_not_wrap() {
        let mesh = cube();
        let mut page = PageBuilder::default();
        let mut world = World::new();
        let source = part(world.spawn_empty().id(), &mesh, GlobalTransform::IDENTITY);
        page.addresses.resize(PAGE_VERTICES - source.count, 0);
        assert!(page.push(&source, &mesh));
        assert!(!page.push(&source, &mesh));
        assert!(page.indices.iter().all(|&i| (i as usize) < PAGE_VERTICES));
        assert_eq!(page.addresses.len(), PAGE_VERTICES);
    }

    #[test]
    fn page_limits_include_texel_padding_and_every_draw_buffer() {
        let mut w = World::new();
        let mesh = cube();
        let mut builder = PageBuilder::default();
        for _ in 0..MIN_OBJECTS {
            assert!(!builder.admitted(0));
            assert!(builder.push(
                &part(w.spawn_empty().id(), &mesh, GlobalTransform::IDENTITY),
                &mesh
            ));
        }
        let expected = TEXELS * 16 + MIN_OBJECTS * (OBJECT_BYTES + 24 * 4 + 36 * 2);
        assert_eq!(builder.bytes(), expected);
        assert!(builder.admitted(MAX_BYTES - expected));
        assert!(!builder.admitted(MAX_BYTES - expected + 1));
        assert_eq!(builder.triangles(), MIN_OBJECTS * 12);
    }
}
