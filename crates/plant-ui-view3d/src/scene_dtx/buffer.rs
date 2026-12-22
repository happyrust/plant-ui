//! 只由 DTX 持有的静态数据。接入 Bevy 全局预算，网格地址和索引仍由 RenderMesh 计量。
use super::*;
use bevy::{
    ecs::system::{SystemParamItem, lifetimeless::SRes},
    render::{
        render_asset::{AssetExtractionError, PrepareAssetError, RenderAsset},
        render_resource::{Buffer, BufferDescriptor, BufferUsages},
    },
};

pub(super) fn check_limits(
    limits: &bevy::render::render_resource::WgpuLimits,
    vertex_limit: Option<u32>,
) -> Result<(), &'static str> {
    // 前向和预处理均需 Bevy 的三个槽位及 DTX 的三个顶点只读槽位。
    if limits.max_bind_groups < 4 || limits.max_bindings_per_bind_group < 6 {
        Err("bind_groups")
    } else if limits.max_storage_buffers_per_shader_stage < 6 || vertex_limit.is_some_and(|n| n < 6)
    {
        Err("vertex_storage")
    } else if limits.max_storage_buffer_binding_size < geometry::MAX_BINDING_BYTES {
        Err("binding_size")
    } else if limits.max_buffer_size < geometry::MAX_BINDING_BYTES {
        Err("buffer_size")
    } else {
        Ok(())
    }
}

#[derive(Asset, TypePath, Clone, Debug)]
pub(super) struct PageBuffer(pub Vec<u8>);

use std::sync::atomic::AtomicU8;

const CHECKING: u8 = 0;
const VALID: u8 = 1;
const FAILED: u8 = 2;

pub(super) struct GpuPageBuffer {
    pub(super) data: Buffer,
    validation: Arc<AtomicU8>,
}

impl GpuPageBuffer {
    pub(super) fn validated(&self) -> Result<bool, &'static str> {
        match self.validation.load(Ordering::Acquire) {
            FAILED => Err("buffer_upload"),
            VALID => Ok(true),
            _ => Ok(false),
        }
    }
}

impl RenderAsset for GpuPageBuffer {
    type SourceAsset = PageBuffer;
    type Param = (SRes<RenderDevice>, SRes<RenderQueue>);

    fn asset_usage(_: &PageBuffer) -> RenderAssetUsages {
        RenderAssetUsages::RENDER_WORLD
    }

    fn byte_len(source: &PageBuffer) -> Option<usize> {
        Some(source.0.len())
    }

    fn take_gpu_data(
        source: &mut PageBuffer,
        _: Option<&Self>,
    ) -> Result<PageBuffer, AssetExtractionError> {
        if source.0.is_empty() {
            return Err(AssetExtractionError::AlreadyExtracted);
        }
        Ok(PageBuffer(std::mem::take(&mut source.0)))
    }

    fn prepare_asset(
        source: PageBuffer,
        _: AssetId<PageBuffer>,
        (device, queue): &mut SystemParamItem<Self::Param>,
        _: Option<&Self>,
    ) -> Result<Self, PrepareAssetError<PageBuffer>> {
        // 避免 mappedAtCreation 失败后继续访问无效映射。作用域仅包住本资产的分配与上传。
        #[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
        let scopes = {
            let raw = device.wgpu_device();
            (
                raw.push_error_scope(wgpu::ErrorFilter::OutOfMemory),
                raw.push_error_scope(wgpu::ErrorFilter::Internal),
                raw.push_error_scope(wgpu::ErrorFilter::Validation),
            )
        };
        let data = device.create_buffer(&BufferDescriptor {
            label: Some("DTX page data"),
            size: source.0.len() as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&data, 0, &source.0);
        let validation = Arc::new(AtomicU8::new(CHECKING));
        #[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
        {
            // 立即按后进先出顺序结束，异步只等待结果，不能捕获别的材质的错误。
            let validation_error = scopes.2.pop();
            let internal_error = scopes.1.pop();
            let oom = scopes.0.pop();
            let result = validation.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let failed = validation_error.await.is_some()
                    || internal_error.await.is_some()
                    || oom.await.is_some();
                result.store(if failed { FAILED } else { VALID }, Ordering::Release);
            });
        }
        #[cfg(not(all(target_arch = "wasm32", feature = "dtx-buffer")))]
        validation.store(VALID, Ordering::Release);
        Ok(Self { data, validation })
    }
}

use bevy::render::render_resource::{
    AsBindGroupError, BindGroupBuilder, BindGroupLayout, BindGroupLayoutEntry, BindingType,
    BufferBindingType, ShaderStages, UnpreparedBindingResource,
};

#[cfg(all(target_arch = "wasm32", feature = "dtx-buffer"))]
pub(super) fn install(app: &mut App) {
    use bevy::render::{mesh::RenderMesh, render_asset::RenderAssetPlugin};
    embedded_asset!(app, "dtx_buffer.wesl");
    app.init_asset::<PageBuffer>()
        .add_plugins(RenderAssetPlugin::<GpuPageBuffer, RenderMesh>::default())
        .add_plugins(MaterialPlugin::<BufferMaterial>::default());
}

#[derive(Asset, TypePath, Debug, Clone)]
pub(super) struct BufferMaterial {
    pub(super) look: SglLookMaterial,
    pub(super) buffers: [Handle<PageBuffer>; 3],
}

// 复用外观材质的 uniform、环境立方体和采样器。专用资产需保留自己的 byte_len。
impl AsBindGroup for BufferMaterial {
    type Data = ();
    type Param = (
        <SglLookMaterial as AsBindGroup>::Param,
        SRes<RenderAssets<GpuPageBuffer>>,
    );
    fn label() -> &'static str {
        "DtxBufferMaterial"
    }
    fn bind_group_data(&self) {}
    fn build_bind_group(
        &self,
        layout: &BindGroupLayout,
        device: &RenderDevice,
        param: &mut SystemParamItem<'_, '_, Self::Param>,
        force_no_bindless: bool,
        output: &mut BindGroupBuilder,
    ) -> Result<(), AsBindGroupError> {
        let [Some(geometry), Some(objects), Some(mask)] = self
            .buffers
            .each_ref()
            .map(|handle| param.1.get(handle.id()))
        else {
            return Err(AsBindGroupError::RetryNextUpdate);
        };
        if [geometry, objects, mask]
            .iter()
            .any(|b| b.validated() != Ok(true))
        {
            return Err(AsBindGroupError::RetryNextUpdate);
        }
        self.look
            .build_bind_group(layout, device, &mut param.0, force_no_bindless, output)?;
        for (binding, gpu) in (3..=5).zip([geometry, objects, mask]) {
            output.push((binding, UnpreparedBindingResource::Buffer(gpu.data.clone())));
        }
        Ok(())
    }
    fn bind_group_layout_entries(
        device: &RenderDevice,
        force_no_bindless: bool,
    ) -> Vec<BindGroupLayoutEntry> {
        let mut entries = SglLookMaterial::bind_group_layout_entries(device, force_no_bindless);
        entries.extend((3..=5).map(|binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }));
        entries
    }
}

impl Material for BufferMaterial {
    fn vertex_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("dtx_buffer.wesl")).with_source("embedded"),
        )
    }
    fn prepass_vertex_shader() -> ShaderRef {
        Self::vertex_shader()
    }
    fn fragment_shader() -> ShaderRef {
        SglLookMaterial::fragment_shader()
    }
    fn prepass_fragment_shader() -> ShaderRef {
        SglLookMaterial::prepass_fragment_shader()
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.label = Some("DTX buffer pipeline".into());
        specialize_page(descriptor, layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_asset::{
        ExtractedAssets, PrepareNextFrameAssets, RenderAssetBytesPerFrameLimiter, prepare_assets,
    };

    #[test]
    fn full_pages_require_all_vertex_bindings_and_fit_device_limits() {
        use bevy::render::render_resource::WgpuLimits;
        let max = geometry::MAX_BINDING_BYTES;
        assert_eq!(max, 9_437_184);
        let limits = WgpuLimits {
            max_bind_groups: 4,
            max_bindings_per_bind_group: 6,
            max_storage_buffers_per_shader_stage: 6,
            max_storage_buffer_binding_size: max,
            max_buffer_size: max,
            ..default()
        };
        assert_eq!(check_limits(&limits, Some(6)), Ok(()));
        assert_eq!(check_limits(&limits, None), Ok(()));
        assert_eq!(check_limits(&limits, Some(5)), Err("vertex_storage"));
        for (limited, reason) in [
            (
                WgpuLimits {
                    max_bind_groups: 3,
                    ..limits.clone()
                },
                "bind_groups",
            ),
            (
                WgpuLimits {
                    max_bindings_per_bind_group: 5,
                    ..limits.clone()
                },
                "bind_groups",
            ),
            (
                WgpuLimits {
                    max_storage_buffers_per_shader_stage: 5,
                    ..limits.clone()
                },
                "vertex_storage",
            ),
            (
                WgpuLimits {
                    max_storage_buffer_binding_size: max - 1,
                    ..limits.clone()
                },
                "binding_size",
            ),
            (
                WgpuLimits {
                    max_buffer_size: max - 1,
                    ..limits.clone()
                },
                "buffer_size",
            ),
        ] {
            assert_eq!(check_limits(&limited, None), Err(reason));
        }
    }

    // 复用真实的队列和 byte_len，仅将最后一步设备分配替换为可观测的字节数。
    struct Prepared(usize);
    impl RenderAsset for Prepared {
        type SourceAsset = PageBuffer;
        type Param = ();
        fn byte_len(source: &PageBuffer) -> Option<usize> {
            GpuPageBuffer::byte_len(source)
        }
        fn prepare_asset(
            source: PageBuffer,
            _: AssetId<PageBuffer>,
            _: &mut (),
            _: Option<&Self>,
        ) -> Result<Self, PrepareAssetError<PageBuffer>> {
            Ok(Self(source.0.len()))
        }
    }

    #[test]
    fn render_extraction_moves_the_payload_once() {
        let mut source = PageBuffer(vec![0; 112]);
        let ptr = source.0.as_ptr();
        let payload = GpuPageBuffer::take_gpu_data(&mut source, None).unwrap();
        assert_eq!(payload.0.as_ptr(), ptr);
        assert_eq!(GpuPageBuffer::byte_len(&payload), Some(112));
        assert!(GpuPageBuffer::take_gpu_data(&mut source, None).is_err());
        assert_eq!(
            GpuPageBuffer::asset_usage(&payload),
            RenderAssetUsages::RENDER_WORLD
        );
    }

    #[test]
    fn global_budget_allows_one_oversize_upload_and_drops_retired_data() {
        let mut app = App::new();
        let mut assets = Assets::<PageBuffer>::default();
        let [big, stale, small] = [24, 12, 4].map(|n| assets.add(PageBuffer(vec![0; n])));
        let mut extracted = ExtractedAssets::<Prepared>::default();
        for handle in [&big, &stale, &small] {
            extracted
                .extracted
                .push((handle.id(), assets.get(handle.id()).unwrap().clone()));
        }
        app.insert_resource(extracted)
            .insert_resource(RenderAssetBytesPerFrameLimiter {
                max_bytes: Some(16),
                ..default()
            })
            .init_resource::<PrepareNextFrameAssets<Prepared>>()
            .init_resource::<RenderAssets<Prepared>>()
            .add_systems(Update, prepare_assets::<Prepared>);
        let bytes = |app: &App| {
            app.world()
                .resource::<RenderAssetBytesPerFrameLimiter>()
                .bytes_written
                .load(Ordering::Relaxed)
        };
        app.update();
        let ready = app.world().resource::<RenderAssets<Prepared>>();
        assert_eq!(ready.get(big.id()).unwrap().0, 24);
        assert!(ready.get(small.id()).is_none());
        assert_eq!(bytes(&app), 24);
        app.world_mut()
            .resource_mut::<ExtractedAssets<Prepared>>()
            .removed
            .insert(stale.id());
        app.world_mut()
            .resource_mut::<RenderAssetBytesPerFrameLimiter>()
            .reset();
        app.update();
        let ready = app.world().resource::<RenderAssets<Prepared>>();
        assert!(ready.get(stale.id()).is_none());
        assert_eq!(ready.get(small.id()).unwrap().0, 4);
        assert_eq!(bytes(&app), 4);
    }
}
