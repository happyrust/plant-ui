use rkyv::{Serialize, ser::serializers::AllocSerializer};

pub fn gen_bytes_hash<T, const N: usize>(v: &T) -> u64
where
    T: Serialize<AllocSerializer<N>>
        + rkyv::Serialize<
            rkyv::ser::serializers::CompositeSerializer<
                rkyv::ser::serializers::AlignedSerializer<rkyv::AlignedVec>,
                rkyv::ser::serializers::FallbackScratch<
                    rkyv::ser::serializers::HeapScratch<512>,
                    rkyv::ser::serializers::AllocScratch,
                >,
                rkyv::ser::serializers::SharedSerializeMap,
            >,
        >,
{
    use core::hash::Hasher;

    let bytes = rkyv::to_bytes::<T, N>(v).unwrap().to_vec();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash_slice(&bytes, &mut hasher);
    hasher.finish()
}

/// `Transform` 的内容哈希，`trans:⟨…⟩` 记录 id 用的就是它。
///
/// 上游 Bevy 的 `Transform` 没有 rkyv 实现，不能再直接交给 [`gen_bytes_hash`]；这里经 `RsTransform`
/// （归档布局见 `rkyv_glam::ArchivedTransform`）算，字节与 fork 时代 `gen_bytes_hash::<_, 64>(&transform)`
/// 逐字节相同，库里既有的 id 不变。
pub fn gen_transform_hash(transform: &bevy_transform::components::Transform) -> u64 {
    gen_bytes_hash::<_, 64>(&crate::types::rs_transform::RsTransform(*transform))
}
