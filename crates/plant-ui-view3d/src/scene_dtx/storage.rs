//! 分页只决定顶点和对象的顺序，存储层负责对齐、上传资源与材质的生命周期。
use super::*;
use bevy::render::render_asset::RenderAssetBytesPerFrame;

pub(super) const TEXTURE_WIDTH: usize = 1024;
pub(super) const TRANSFORM_BYTES: usize = 7 * 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Storage {
    #[default]
    Texture,
    #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
    Buffer,
}

impl Storage {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Texture => "texture",
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            Self::Buffer => "buffer",
        }
    }
}

/// 本次应用会话的选择独立于模型缓存。降级后不能因追加、卸载或外观切换再次试错。
#[derive(Resource, Clone, Copy)]
pub(super) struct Selection {
    pub(super) requested: bool,
    pub(super) active: Option<Storage>,
    pub(super) reason: &'static str,
}
impl Default for Selection {
    fn default() -> Self {
        Self {
            requested: false,
            active: Some(Storage::Texture),
            reason: "",
        }
    }
}
impl Selection {
    pub(super) fn choose(requested: bool, support: Result<(), &'static str>) -> Self {
        if !requested {
            return Self::default();
        }
        let mut result = Self {
            requested,
            ..default()
        };
        match support {
            Err(reason) => result.reason = reason,
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            Ok(()) => result.active = Some(Storage::Buffer),
            #[cfg(not(any(test, all(target_arch = "wasm32", feature = "dtx-buffer"))))]
            Ok(()) => result.reason = "backend",
        }
        result
    }

    pub(super) fn fallback(&mut self, reason: &'static str) {
        self.active = match self.active {
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            Some(Storage::Buffer) => Some(Storage::Texture),
            Some(Storage::Texture) => None,
            None => return,
        };
        self.reason = reason;
        log(format!(
            r#"[plant-batch] {{"event":"fallback","storage":"{}","fallback_reason":"{}"}}"#,
            self.active.map_or("original", Storage::name),
            reason
        ));
    }
}

#[derive(Clone, Copy)]
pub(super) struct PageLayout([usize; 4]);

impl PageLayout {
    // 依次对应几何、变换、显隐，以及承载地址和索引的网格。
    pub(super) fn new(storage: Storage, geometry: usize, count: usize, mesh: usize) -> Self {
        let (geometry, mask) = match storage {
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            Storage::Buffer => (geometry, count.next_multiple_of(4)),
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
    #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
    Buffer([AssetId<PageBuffer>; 3]),
}

impl PageResources {
    // GPUQueue.writeBuffer 要求长度为四的倍数，不能把补位当作额外来源。
    pub(super) fn mask(self, logical: &[u8]) -> Vec<u8> {
        match self {
            Self::Texture(_) => logical.to_vec(),
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            Self::Buffer(_) => {
                let mut data = vec![0; logical.len().next_multiple_of(4)];
                data[..logical.len()].copy_from_slice(logical);
                data
            }
        }
    }
}

pub(super) enum PageMaterial {
    #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
    Buffer(Handle<BufferMaterial>),
    Texture(Handle<DtxMaterial>),
}

impl PageMaterial {
    pub(super) fn attach(&self, entity: &mut EntityCommands) {
        match self {
            #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
            Self::Buffer(handle) => {
                entity.insert(MeshMaterial3d(handle.clone()));
            }
            Self::Texture(handle) => {
                entity.insert(MeshMaterial3d(handle.clone()));
            }
        }
    }
}

#[derive(SystemParam)]
pub(super) struct PageAssets<'w> {
    pub(super) selection: ResMut<'w, Selection>,
    #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
    buffers: Option<ResMut<'w, Assets<PageBuffer>>>,
    #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
    buffer_materials: Option<ResMut<'w, Assets<BufferMaterial>>>,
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
        #[cfg(any(test, all(target_arch = "wasm32", feature = "dtx-buffer")))]
        if self.selection.active == Some(Storage::Buffer) {
            let buffers = self.buffers.as_deref_mut().expect("DTX buffer assets");
            let materials = self
                .buffer_materials
                .as_deref_mut()
                .expect("DTX buffer materials");
            let handles = [geometry, transforms, vec![0; count.next_multiple_of(4)]]
                .map(|bytes| buffers.add(PageBuffer(bytes)));
            let resources = PageResources::Buffer(handles.each_ref().map(Handle::id));
            let mat = BufferMaterial {
                look: material.clone(),
                buffers: handles,
            };
            return (PageMaterial::Buffer(materials.add(mat)), resources);
        }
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
    fn buffer_mask_uses_four_little_endian_rows_per_word() {
        let resources = PageResources::Buffer([AssetId::default(); 3]);
        for count in [4, 5, 6, 7, 8, 2047, 2048] {
            let layout = PageLayout::new(Storage::Buffer, 192, count, 12);
            let flags: Vec<u8> = (0..count)
                .map(|row| if row % 3 == 0 { 0 } else { 255 })
                .collect();
            let bytes = resources.mask(&flags);
            assert_eq!(layout.0, [192, count * 112, bytes.len(), 12]);
            assert_eq!(bytes.len(), count.next_multiple_of(4));
            for (i, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
                let word = u32::from_le_bytes(*chunk);
                for shift in 0..4 {
                    assert_eq!(
                        (word >> (shift * 8)) & 255,
                        u32::from(flags.get(i * 4 + shift).copied().unwrap_or(0))
                    );
                }
            }
        }
    }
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
