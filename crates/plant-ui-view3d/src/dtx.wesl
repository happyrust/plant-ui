// 每个索引顶点只携带一个地址。低 19 位查几何，高位查当前页对象。
@if(PREPASS_PIPELINE)
import bevy_pbr::prepass::io::VertexOutput;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::view_transformations::position_world_to_clip;

@group(constants::MATERIAL_BIND_GROUP) @binding(3) var geometry: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var objects: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(5) var visible: texture_2d<f32>;

@vertex
fn vertex(@location(0) address: u32, @builtin(instance_index) instance: u32) -> VertexOutput {
    var out: VertexOutput;
    let row = i32(address >> 19u);
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = instance;
    if textureLoad(visible, vec2<i32>(row, 0), 0).r < 0.5 {
        out.position = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    // 两个顶点用三个 RGBA32F 像素。地址可以跨行，位置和法线保持原始 f32。
    let v = address & 524287u;
    let start = (v * 3u) >> 1u;
    let second = start + 1u;
    let a = textureLoad(geometry, vec2<i32>(i32(start & 1023u), i32(start >> 10u)), 0);
    let b = textureLoad(geometry, vec2<i32>(i32(second & 1023u), i32(second >> 10u)), 0);
    let odd = (v & 1u) != 0u;
    let local = select(a.xyz, vec3<f32>(a.zw, b.x), odd);
    let world = mat4x4<f32>(
        textureLoad(objects, vec2<i32>(0, row), 0),
        textureLoad(objects, vec2<i32>(1, row), 0),
        textureLoad(objects, vec2<i32>(2, row), 0),
        textureLoad(objects, vec2<i32>(3, row), 0)
    );
    out.world_position = world * vec4<f32>(local, 1.0);
    out.position = position_world_to_clip(out.world_position.xyz);
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = out.position.z;
        out.position.z = min(out.position.z, 1.0);
    }
    @if(!PREPASS_PIPELINE) {
        let n = select(vec3<f32>(a.w, b.xy), b.yzw, odd);
        let normal = mat3x3<f32>(
            textureLoad(objects, vec2<i32>(4, row), 0).xyz,
            textureLoad(objects, vec2<i32>(5, row), 0).xyz,
            textureLoad(objects, vec2<i32>(6, row), 0).xyz
        );
        if any(n != vec3<f32>(0.0)) {
            out.world_normal = normalize(normal * n);
        }
    }
    return out;
}
