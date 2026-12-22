//! 分页只决定顶点和对象的顺序，存储层负责对齐、上传资源与材质的生命周期。
use super::*;
use bevy::render::render_asset::RenderAssetBytesPerFrame;

pub(super) const TEXTURE_WIDTH: usize = 1024;
pub(super) const TRANSFORM_BYTES: usize = 7 * 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Storage {
    #[default]
    Texture,
}

#[derive(Clone, Copy)]
pub(super) struct PageLayout([usize; 4]);

impl PageLayout {
    // 依次对应几何、变换、显隐，以及承载地址和索引的网格。
    pub(super) fn new(storage: Storage, geometry: usize, count: usize, mesh: usize) -> Self {
        let (geometry, mask) = match storage {
            Storage::Texture => (geometry.next_multiple_of(TEXTURE_WIDTH * 16), count),
        };
        Self([geometry, count * TRANSFORM_BYTES, mask, mesh])
    }
    pub(super) fn bytes(self) -> usize {
        self.0.into_iter().sum()
    }
    pub(super) fn oversized(self, limit: usize) -> usize {
        self.0.into_iter().filter(|&n| n > limit).count()
    }
}

#[derive(Clone, Copy)]
pub(super) enum PageResources {
    Texture([AssetId<Image>; 3]),
}

pub(super) enum PageMaterial {
    Texture(Handle<DtxMaterial>),
}

impl PageMaterial {
    pub(super) fn attach(&self, entity: &mut EntityCommands) {
        match self {
            Self::Texture(handle) => {
                entity.insert(MeshMaterial3d(handle.clone()));
            }
        }
    }
}

#[derive(SystemParam)]
pub(super) struct PageAssets<'w> {
    materials: ResMut<'w, Assets<DtxMaterial>>,
    images: ResMut<'w, Assets<Image>>,
    pub(super) budget: Option<Res<'w, RenderAssetBytesPerFrame>>,
}
impl PageAssets<'_> {
    pub(super) fn create(
        &mut self,
        material: &SglLookMaterial,
        geometry: Vec<u8>,
        transforms: Vec<u8>,
        count: usize,
    ) -> (PageMaterial, PageResources) {
        let mat = DtxMaterial {
            params: material.params,
            env: material.env.clone(),
            geometry: self
                .images
                .add(texture(TEXTURE_WIDTH, TextureFormat::Rgba32Float, geometry)),
            objects: self.images.add(texture(
                TRANSFORM_BYTES / 16,
                TextureFormat::Rgba32Float,
                transforms,
            )),
            mask: self
                .images
                .add(texture(count, TextureFormat::R8Unorm, vec![0; count])),
        };
        let resources =
            PageResources::Texture([mat.geometry.id(), mat.objects.id(), mat.mask.id()]);
        (PageMaterial::Texture(self.materials.add(mat)), resources)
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

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::{mesh::RenderMesh, render_asset::RenderAsset};
    #[test]
    fn texture_accounting_matches_the_four_assets() {
        let layout = PageLayout::new(Storage::Texture, 192, 5, 12);
        let geometry = texture(TEXTURE_WIDTH, TextureFormat::Rgba32Float, vec![0; 192]);
        let objects = texture(7, TextureFormat::Rgba32Float, vec![0; 5 * TRANSFORM_BYTES]);
        let mask = texture(5, TextureFormat::R8Unorm, vec![0; 5]);
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(
            ADDRESS,
            bevy::mesh::VertexAttributeValues::Uint32(vec![0, 1, 2]),
        );
        assert_eq!(
            layout.0,
            [
                GpuImage::byte_len(&geometry).unwrap(),
                GpuImage::byte_len(&objects).unwrap(),
                GpuImage::byte_len(&mask).unwrap(),
                RenderMesh::byte_len(&mesh).unwrap()
            ]
        );
        assert_eq!(layout.oversized(560), 1);
        assert_eq!(layout.oversized(559), 2);
    }
}
