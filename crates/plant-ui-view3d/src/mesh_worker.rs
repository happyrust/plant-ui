//! 浏览器可选的后台网格解码。只把 JS 自有的副本传给 Worker，原始归档始终可供回退。
use super::*;
use bevy::mesh::Indices;
use js_sys::{Array, Float32Array, Uint8Array, Uint32Array};
use std::sync::{LazyLock, OnceLock};
use wasm_bindgen::{JsCast, JsValue, prelude::wasm_bindgen};
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen(module = "/src/mesh_worker.js")]
extern "C" {
    #[wasm_bindgen(catch, js_name = plantMeshAvailable)]
    fn available(size: u32, adaptive: bool) -> Result<bool, JsValue>;
    #[wasm_bindgen(catch, js_name = plantDecodeMesh)]
    fn submit(bytes: Uint8Array) -> Result<js_sys::Promise, JsValue>;
}

pub(super) struct Decoded {
    indices: Uint32Array,
    positions: Float32Array,
    normals: Float32Array,
    _permit: async_lock::SemaphoreGuard<'static>,
}

impl Decoded {
    /// 进入主线程已有的解码时间片后才复制结果。直接构建 Bevy 属性，避免构建中间 PlantMesh。
    pub(super) fn into_mesh(self) -> Mesh {
        let vec3 = |source: Float32Array| {
            let mut values = vec![[0.0_f32; 3]; source.length() as usize / 3];
            source.copy_to(values.as_flattened_mut());
            values
        };
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec3(self.positions))
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec3(self.normals))
        .with_inserted_indices(Indices::U32(self.indices.to_vec()))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Single,
    Adaptive,
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let query = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .unwrap_or_default();
        let value = query
            .trim_start_matches('?')
            .split('&')
            .filter_map(|item| item.split_once('='))
            .find(|(k, _)| *k == "scene_worker")
            .map(|(_, value)| value);
        match value {
            Some("auto") => Mode::Adaptive,
            Some("1" | "true" | "on") => Mode::Single,
            _ => Mode::Off,
        }
    })
}

pub(super) fn enabled() -> bool {
    mode() != Mode::Off
}

pub(super) async fn prepare(bytes: &[u8]) -> Option<Decoded> {
    // 直到主线程消费结果才释放名额，最多八个 4 MiB 输入缓冲。
    static SLOTS: LazyLock<async_lock::Semaphore> = LazyLock::new(|| async_lock::Semaphore::new(8));
    if !(64 * 1024..=4 * 1024 * 1024).contains(&bytes.len()) || !enabled() {
        return None;
    }
    if !available(bytes.len() as u32, mode() == Mode::Adaptive).ok()? {
        return None;
    }
    // 直接解码的文件不排队等待 Worker。获得名额后才分配待转移的副本。
    let permit = SLOTS.acquire().await;
    let input = Uint8Array::from(bytes);
    let output = JsFuture::from(submit(input).ok()?).await.ok()?;
    let values = output.dyn_into::<Array>().ok()?;
    let indices = values.get(0).dyn_into::<Uint32Array>().ok()?;
    let positions = values.get(1).dyn_into::<Float32Array>().ok()?;
    let normals = values.get(2).dyn_into::<Float32Array>().ok()?;
    Some(Decoded {
        indices,
        positions,
        normals,
        _permit: permit,
    })
}
