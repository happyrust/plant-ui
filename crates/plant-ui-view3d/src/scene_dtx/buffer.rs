//! 只由 DTX 持有的静态数据。接入 Bevy 全局预算，网格地址和索引仍由 RenderMesh 计量。
use super::*;
use bevy::{
    ecs::system::{SystemParamItem, lifetimeless::SRes},
    render::{
        render_asset::{AssetExtractionError, PrepareAssetError, RenderAsset},
        render_resource::{Buffer, BufferInitDescriptor, BufferUsages},
    },
};

#[derive(Asset, TypePath, Clone, Debug)]
pub(super) struct PageBuffer(pub Vec<u8>);

pub(super) struct GpuPageBuffer(pub Buffer);

impl RenderAsset for GpuPageBuffer {
    type SourceAsset = PageBuffer;
    type Param = SRes<RenderDevice>;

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
        device: &mut SystemParamItem<Self::Param>,
        _: Option<&Self>,
    ) -> Result<Self, PrepareAssetError<PageBuffer>> {
        Ok(Self(device.create_buffer_with_data(
            &BufferInitDescriptor {
                label: Some("DTX page data"),
                contents: &source.0,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            },
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_asset::{
        ExtractedAssets, PrepareNextFrameAssets, RenderAssetBytesPerFrameLimiter, prepare_assets,
    };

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
