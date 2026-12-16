// 第一段解析选中剪影。R 是可见部分，G 是完整剪影，保留半透明覆盖率。
// E3D 主相机与遮罩相机的倍率可能不同，在同一 UV 读取主相机法线附件。
// 目标的每个像素中心正好落在 2×2 个遮罩像素的交点上，线性采样一次取到的就是这 4 个的平均——等于自己做了一遍
// 4 个采样的多重采样解析，选中件的边缘在覆盖率图里是连续的灰度。遮罩不开硬件多重采样的缘由见
// `selection_outline.rs` 的 `spawn_selection_mask`。
// 视口大到遮罩放不下 2 倍时它会缩到不足 2 倍：取到的是像素中心周围 4 个遮罩像素的加权平均，照样是覆盖率，只是粗一些。

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

@group(0) @binding(0) var mask_tex: texture_2d<f32>;
@group(0) @binding(1) var mask_sampler: sampler;

struct SelectionOutline {
    colour: vec4<f32>,
    rim: vec4<f32>,
    params: vec4<f32>,
}
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
@group(0) @binding(3) var<uniform> outline: SelectionOutline;

// sgl_look.wesl 把可见面的选中标记写进蓝色通道的最低位。不能对编码后的深度做线性插值。
fn selected_at(px: vec2<i32>, size: vec2<i32>) -> f32 {
    let b = textureLoad(normal_tex, clamp(px, vec2(0), size - vec2(1)), 0).b;
    return f32(u32(round(b * 1023.0)) & 1u);
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let coverage = textureSampleLevel(mask_tex, mask_sampler, in.uv, 0.0).a;
    let size = vec2<i32>(textureDimensions(normal_tex));
    let p = in.uv * vec2<f32>(size);
    let pixel_width = fwidth(p.x);
    if (coverage == 0.0 || outline.params.z >= 1.0 || size.x <= 1) {
        return vec4<f32>(coverage, coverage, 0.0, 1.0);
    }
    // 在 E3D 两倍超采样时平均四个可见标记，避免细管的外沿在斜向视角断开。
    var visible = 0.0;
    if (pixel_width > 1.5) {
        let base = vec2<i32>(p - vec2(0.5));
        visible = 0.25 * (selected_at(base, size) + selected_at(base + vec2(1, 0), size)
            + selected_at(base + vec2(0, 1), size) + selected_at(base + vec2(1, 1), size));
    } else {
        visible = selected_at(vec2<i32>(p), size);
    }
    return vec4<f32>(min(visible, coverage), coverage, 0.0, 1.0);
}
