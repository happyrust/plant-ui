use bevy_ecs::component::Component;
use bevy_reflect::Reflect;
use bevy_transform::components::Transform;
use glam::{Mat3, Mat4, Quat, Vec3};
use serde_derive::{Deserialize, Serialize};
use std::fmt::Debug;

#[derive(
    rkyv::Archive,
    rkyv::Deserialize,
    rkyv::Serialize,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Default,
    Component,
    Reflect,
    // Deref,
    // DerefMut,
)]
pub struct RsTransform(#[with(crate::rkyv_glam::TransformArchive)] pub Transform);

impl Debug for RsTransform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RsTransform").field(&self.0).finish()
    }
}

/// gitee fork 时代加在 `Transform` 上的两个方法。回到上游 Bevy 之后放在这个扩展 trait 里，调用处只多一行 `use`。
pub trait TransformExt {
    /// 只做旋转，不带平移与缩放（等同 `rotation * v`）。
    ///
    /// 上游的 `Transform::transform_vector` 还会乘缩放，语义不同，不能互换。
    fn transform_vec3(&self, v: Vec3) -> Vec3;

    /// 平移、旋转、缩放里任一分量是 NaN。
    fn is_nan(&self) -> bool;
}

impl TransformExt for Transform {
    #[inline]
    fn transform_vec3(&self, v: Vec3) -> Vec3 {
        self.rotation.mul_vec3(v)
    }

    #[inline]
    fn is_nan(&self) -> bool {
        self.rotation.is_nan() || self.scale.is_nan() || self.translation.is_nan()
    }
}

/// 把 4×4 矩阵拆成 `Transform`。世界变换、本地变换都从这里出，不用 `Transform::from_matrix`。
///
/// 算法钉在 glam 0.29 的 `Mat4::to_scale_rotation_translation` 上：行列式取号、三列按四维向量求长、
/// 旋转经 `Quat::from_mat3`。glam 0.33 把那个函数改成先取 3×3 再走 `Mat3A` / `Quat::from_mat3a`，
/// 大约八个输入里有一个末位差 1 ulp。`trans:⟨…⟩` 记录 id 是变换字节的哈希，房间判定又要求现算的
/// 与库里读回的逐位相同，末位一漂两边都跟着漂，所以这里不跟上游的新写法。
/// 与升级前逐位一致由 gen-model 的 `tests/numeric_golden.rs` 守着。
pub fn transform_from_mat4(matrix: Mat4) -> Transform {
    let det = matrix.determinant();
    let scale = Vec3::new(
        matrix.x_axis.length() * det.signum(),
        matrix.y_axis.length(),
        matrix.z_axis.length(),
    );
    let inv_scale = scale.recip();
    let rotation = Quat::from_mat3(&Mat3::from_cols(
        (matrix.x_axis * inv_scale.x).truncate(),
        (matrix.y_axis * inv_scale.y).truncate(),
        (matrix.z_axis * inv_scale.z).truncate(),
    ));
    Transform {
        translation: matrix.w_axis.truncate(),
        rotation,
        scale,
    }
}
