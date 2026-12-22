// 每个索引顶点只携带一个地址。低 19 位查几何，高位查当前页对象。
@if(PREPASS_PIPELINE)
import bevy_pbr::prepass::io::VertexOutput;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::view_transformations::position_world_to_clip;

// 两个 vec3 的数组步长是 32 字节。用六个标量保持与 CPU 一致的 24 字节步长。
struct Point {
    x: f32, y: f32, z: f32,
    nx: f32, ny: f32, nz: f32,
}
struct InstanceData {
    world: mat4x4<f32>,
    normal0: vec4<f32>,
    normal1: vec4<f32>,
    normal2: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var<storage, read> geometry: array<Point>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var<storage, read> objects: array<InstanceData>;
@group(constants::MATERIAL_BIND_GROUP) @binding(5) var<storage, read> visible: array<u32>;

@vertex
fn vertex(@location(0) address: u32, @builtin(instance_index) instance: u32) -> VertexOutput {
    var out: VertexOutput;
    let row = address >> 19u;
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = instance;
    if ((visible[row >> 2u] >> ((row & 3u) * 8u)) & 255u) == 0u {
        out.position = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let v = address & 524287u;
    let local = vec3<f32>(geometry[v].x, geometry[v].y, geometry[v].z);
    let world = objects[row].world;
    out.world_position = world * vec4<f32>(local, 1.0);
    out.position = position_world_to_clip(out.world_position.xyz);
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = out.position.z;
        out.position.z = min(out.position.z, 1.0);
    }
    @if(!PREPASS_PIPELINE) {
        let n = vec3<f32>(geometry[v].nx, geometry[v].ny, geometry[v].nz);
        let normal = mat3x3<f32>(objects[row].normal0.xyz, objects[row].normal1.xyz, objects[row].normal2.xyz);
        if any(n != vec3<f32>(0.0)) {
            out.world_normal = normalize(normal * n);
        }
    }
    return out;
}
