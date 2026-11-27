//! glam 向量与 bevy `Transform` 的 rkyv 0.7 归档包装。
//!
//! glam 0.30 起自带的 `rkyv` feature 对应的是 rkyv 0.8，Bevy 上游的 `Transform` 也没有 rkyv 派生
//! （以前靠 gitee fork 加的那一份）。而这些类型在本仓的归档字节是契约：
//!
//! - gen-model 拿 `gen_bytes_hash` 对它们的归档字节算 `trans:⟨…⟩` / `aabb:⟨…⟩` 记录 id；
//! - `.mesh` 文件就是 `PlantMesh` 的归档字节。
//!
//! 所以这里按原布局手写，字段上用 `#[with(GlamArchive)]` / `#[with(TransformArchive)]` 挂上：
//!
//! | 类型 | 归档成 | 大小 / 对齐 |
//! |---|---|---|
//! | `Vec2` | `[f32; 2]` | 8 / 4 |
//! | `Vec3` | `[f32; 3]` | 12 / 4 |
//! | `DVec3` | `[f64; 3]` | 24 / 8 |
//! | `Transform` | [`ArchivedTransform`]：旋转 16、平移 12、缩放 12、补零 8 | 48 / 16 |
//!
//! `Option<_>` / `Vec<_>` 套一层 `rkyv::with::Map`。布局与改动前逐字节一致，由 gen-model 的
//! `tests/rkyv_layout_golden.rs`（金标准录于 glam 0.29.3 + fork `9d8f7921`）钉住。

use bevy_transform::components::Transform;
use glam::{DVec3, Quat, Vec2, Vec3};
use rkyv::with::{ArchiveWith, DeserializeWith, SerializeWith};
use rkyv::{Archive, Archived, Deserialize, Fallible, Resolver, Serialize};

/// glam 向量按同尺寸数组归档：与 glam 0.29 自带的 rkyv 实现（归档类型就是向量本身）同一份字节。
pub struct GlamArchive;

macro_rules! impl_array_archive {
    ($ty:ty, $elem:ty, $n:literal) => {
        impl ArchiveWith<$ty> for GlamArchive {
            type Archived = Archived<[$elem; $n]>;
            type Resolver = Resolver<[$elem; $n]>;

            #[inline]
            unsafe fn resolve_with(
                field: &$ty,
                pos: usize,
                resolver: Self::Resolver,
                out: *mut Self::Archived,
            ) {
                unsafe {
                    Archive::resolve(&field.to_array(), pos, resolver, out);
                }
            }
        }

        impl<S: Fallible + ?Sized> SerializeWith<$ty, S> for GlamArchive
        where
            [$elem; $n]: Serialize<S>,
        {
            #[inline]
            fn serialize_with(field: &$ty, serializer: &mut S) -> Result<Self::Resolver, S::Error> {
                Serialize::serialize(&field.to_array(), serializer)
            }
        }

        impl<D: Fallible + ?Sized> DeserializeWith<Archived<[$elem; $n]>, $ty, D> for GlamArchive
        where
            Archived<[$elem; $n]>: Deserialize<[$elem; $n], D>,
        {
            #[inline]
            fn deserialize_with(
                field: &Archived<[$elem; $n]>,
                deserializer: &mut D,
            ) -> Result<$ty, D::Error> {
                Ok(<$ty>::from_array(Deserialize::deserialize(
                    field,
                    deserializer,
                )?))
            }
        }
    };
}

impl_array_archive!(Vec2, f32, 2);
impl_array_archive!(Vec3, f32, 3);
impl_array_archive!(DVec3, f64, 3);

/// 归档后的 `Transform`。
///
/// fork 时代这个类型是 `#[derive(rkyv::Archive)]` 生成的，编译器按对齐把字段重排成
/// 「旋转（16 字节、16 对齐）→ 平移 → 缩放 → 8 字节补零」。这里用 `repr(C)` 把同一个布局写死，
/// 不再依赖编译器的排布结果。
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C, align(16))]
pub struct ArchivedTransform {
    /// 四元数 `[x, y, z, w]`。
    pub rotation: [f32; 4],
    pub translation: [f32; 3],
    pub scale: [f32; 3],
    padding: [u8; 8],
}

const _: () = {
    assert!(size_of::<ArchivedTransform>() == 48);
    assert!(align_of::<ArchivedTransform>() == 16);
};

impl ArchivedTransform {
    #[inline]
    pub fn from_transform(transform: &Transform) -> Self {
        Self {
            rotation: transform.rotation.to_array(),
            translation: transform.translation.to_array(),
            scale: transform.scale.to_array(),
            padding: [0; 8],
        }
    }

    #[inline]
    pub fn to_transform(&self) -> Transform {
        Transform {
            translation: Vec3::from_array(self.translation),
            rotation: Quat::from_array(self.rotation),
            scale: Vec3::from_array(self.scale),
        }
    }
}

/// `#[with(TransformArchive)]`：`Transform` 字段按 [`ArchivedTransform`] 归档。
pub struct TransformArchive;

impl ArchiveWith<Transform> for TransformArchive {
    type Archived = ArchivedTransform;
    type Resolver = ();

    #[inline]
    unsafe fn resolve_with(
        field: &Transform,
        _pos: usize,
        _resolver: Self::Resolver,
        out: *mut Self::Archived,
    ) {
        unsafe {
            out.write(ArchivedTransform::from_transform(field));
        }
    }
}

impl<S: Fallible + ?Sized> SerializeWith<Transform, S> for TransformArchive {
    #[inline]
    fn serialize_with(_field: &Transform, _serializer: &mut S) -> Result<Self::Resolver, S::Error> {
        Ok(())
    }
}

impl<D: Fallible + ?Sized> DeserializeWith<ArchivedTransform, Transform, D> for TransformArchive {
    #[inline]
    fn deserialize_with(
        field: &ArchivedTransform,
        _deserializer: &mut D,
    ) -> Result<Transform, D::Error> {
        Ok(field.to_transform())
    }
}

/// 本库派生了 rkyv 的类型都列在这里，逐个要求派生列表里写的那几样（归档 / 序列化 / 读回）仍然成立。
///
/// rkyv 的派生把字段类型的约束写在 `where` 子句里：某个 glam 向量或 `Transform` 字段漏了 `#[with(...)]`，
/// 定义处并不报错，要等第一次有人归档这个类型才报，而那个人可能在别的仓里。列在这里，漏项在编译本库时就报。
/// 新增带 rkyv 派生的类型时把它加进来。
#[allow(dead_code)]
fn every_rkyv_type_still_archives() {
    type Serializer = rkyv::ser::serializers::AllocSerializer<1024>;
    type Deserializer = rkyv::de::deserializers::SharedDeserializeMap;
    fn archive<T: Archive>() {}
    fn serialize<T: Serialize<Serializer>>() {}
    fn deserialize<T: Archive>()
    where
        T::Archived: Deserialize<T, Deserializer>,
    {
    }
    macro_rules! check {
        (@one [$($capability:ident),*] $ty:ty) => {
            $($capability::<$ty>();)*
        };
        ($capabilities:tt $($ty:ty,)*) => {
            $(check!(@one $capabilities $ty);)*
        };
    }
    check!(
        [archive, serialize, deserialize]
        crate::basic::info::RefnoInfo,
        crate::geometry::GeoBasicType,
        crate::geometry::EleGeosInfo,
        crate::geometry::PlantGeoData,
        crate::geometry::EleInstGeosData,
        crate::geometry::EleInstGeo,
        crate::parsed_data::CateAxisParam,
        crate::parsed_data::geo_params_data::PdmsGeoParam,
        crate::parsed_data::CateBoxParam,
        crate::parsed_data::CateConeParam,
        crate::parsed_data::CateSCylinderParam,
        crate::parsed_data::CateLCylinderParam,
        crate::parsed_data::CateExtrusionParam,
        crate::parsed_data::SannData,
        crate::parsed_data::SProfileData,
        crate::parsed_data::SRectData,
        crate::parsed_data::CateProfileParam,
        crate::parsed_data::CateDishParam,
        crate::parsed_data::CateLineParam,
        crate::parsed_data::CatePyramidParam,
        crate::parsed_data::CateRectTorusParam,
        crate::parsed_data::CateRevolutionParam,
        crate::parsed_data::CateSplineParam,
        crate::parsed_data::CateSlopeBottomCylinderParam,
        crate::parsed_data::CateSnoutParam,
        crate::parsed_data::CateSphereParam,
        crate::parsed_data::CateTorusParam,
        crate::parsed_data::CateTubeImpliedParam,
        crate::parsed_data::CateBoxImpliedParam,
        crate::parsed_data::CateSverParam,
        crate::pdms_types::PdmsGenericType,
        crate::pdms_types::AiosStr,
        crate::prim_geo::ctorus::SCTorus,
        crate::prim_geo::ctorus::CTorus,
        crate::prim_geo::cylinder::LCylinder,
        crate::prim_geo::cylinder::SCylinder,
        crate::prim_geo::dish::Dish,
        crate::prim_geo::extrusion::Extrusion,
        crate::prim_geo::facet::Facet,
        crate::prim_geo::facet::Polygon,
        crate::prim_geo::facet::Contour,
        crate::prim_geo::lpyramid::LPyramid,
        crate::prim_geo::polyhedron::Polyhedron,
        crate::prim_geo::polyhedron::Polygon,
        crate::prim_geo::pyramid::Pyramid,
        crate::prim_geo::revolution::Revolution,
        crate::prim_geo::rtorus::SRTorus,
        crate::prim_geo::rtorus::RTorus,
        crate::prim_geo::sbox::SBox,
        crate::prim_geo::snout::LSnout,
        crate::prim_geo::sphere::Sphere,
        crate::prim_geo::spine::SpineCurveType,
        crate::prim_geo::spine::Spine3D,
        crate::prim_geo::spine::SweepPath3D,
        crate::prim_geo::spine::Arc3D,
        crate::prim_geo::spine::Line3D,
        crate::prim_geo::sweep_solid::SweepSolid,
        crate::prim_geo::tubing::PdmsTubing,
        crate::prim_geo::tubing::TubiSize,
        crate::prim_geo::wire::CurveType,
        crate::shape::pdms_shape::PlantMesh,
        crate::shape::pdms_shape::RsVec3,
        crate::types::attmap::AttrMap,
        crate::types::attval::AttrVal,
        crate::types::named_attmap::NamedAttrMap,
        crate::types::named_attvalue::NamedAttrValue,
        crate::types::ref64vec::RefU64Vec,
        crate::types::refno::RefU64,
        crate::types::refno::RefnoSesno,
        crate::types::refno::RefnoEnum,
        crate::types::rs_transform::RsTransform,
        crate::virtual_hole::HoleEleGeosInfo,
    );
    // 不在清单里：`geometry::ShapeInstancesData`、`geometry::PdmsInstanceMeshData`。
    // 它们的 `HashMap<RefnoEnum, _>` 字段要求 `ArchivedRefnoEnum: Hash`，而这个实现不存在，所以这几个类型的
    // rkyv 派生从来就实例化不出来，与 glam / Bevy 的版本无关。
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize, Debug, PartialEq)]
    struct Sample {
        #[with(GlamArchive)]
        point: Vec3,
        #[with(rkyv::with::Map<GlamArchive>)]
        maybe: Option<DVec3>,
        #[with(rkyv::with::Map<GlamArchive>)]
        many: Vec<Vec2>,
        #[with(TransformArchive)]
        transform: Transform,
    }

    #[test]
    fn wrapped_fields_round_trip() {
        let sample = Sample {
            point: Vec3::new(1.0, -2.0, 3.5),
            maybe: Some(DVec3::new(0.25, 0.5, -0.75)),
            many: vec![Vec2::new(1.0, 2.0), Vec2::new(-0.0, 4.0)],
            transform: Transform {
                translation: Vec3::new(12.0, -3.0, 0.5),
                rotation: Quat::from_xyzw(0.18257419, 0.36514837, 0.5477226, 0.73029673),
                scale: Vec3::new(2.0, 3.0, 4.0),
            },
        };
        let bytes = rkyv::to_bytes::<_, 256>(&sample).unwrap();
        let archived = unsafe { rkyv::archived_root::<Sample>(&bytes) };
        let back: Sample = archived.deserialize(&mut rkyv::Infallible).unwrap();
        assert_eq!(back, sample);
    }

    #[test]
    fn archived_transform_is_rotation_translation_scale_then_zero_padding() {
        let transform = Transform {
            translation: Vec3::new(1.5, -2.25, 3.0),
            rotation: Quat::from_xyzw(0.0, 0.0, 0.0, 1.0),
            scale: Vec3::new(1.0, 1.0, 1.0),
        };
        let archived = ArchivedTransform::from_transform(&transform);
        let bytes: [u8; 48] = unsafe { core::mem::transmute(archived) };
        let mut expected = Vec::new();
        for value in [0.0f32, 0.0, 0.0, 1.0, 1.5, -2.25, 3.0, 1.0, 1.0, 1.0] {
            expected.extend_from_slice(&value.to_le_bytes());
        }
        expected.extend_from_slice(&[0u8; 8]);
        assert_eq!(bytes.as_slice(), expected.as_slice());
    }
}
