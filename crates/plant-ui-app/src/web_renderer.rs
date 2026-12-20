//! 浏览器端在挂载主画布前准备 WebGPU。此时失败仍可以安全地启动 WebGL2 包。

use bevy::prelude::*;
use bevy::render::{
    Render, RenderApp, RenderSystems, renderer::render_system, settings::RenderCreation,
    view::window::ExtractedWindow,
};
use bevy::window::PrimaryWindow;
use wasm_bindgen::prelude::*;

#[cfg(feature = "webgpu")]
use bevy::render::renderer::{
    RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue,
};

#[cfg(feature = "webgpu")]
thread_local! {
    static PREPARED: std::cell::RefCell<Option<RenderCreation>> = const { std::cell::RefCell::new(None) };
}

/// Bevy 自动启动时，设备请求失败会在异步任务中 panic。这里捕获错误，交给网页入口降级。
#[cfg(feature = "webgpu")]
#[wasm_bindgen]
pub async fn prepare_webgpu() -> Result<(), JsValue> {
    use wasm_bindgen::JsCast;
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| JsValue::from_str("没有浏览器文档"))?;
    let canvas: web_sys::HtmlCanvasElement = document.create_element("canvas")?.dyn_into()?;
    canvas.set_width(1);
    canvas.set_height(1);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::BROWSER_WEBGPU,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
        .map_err(|error| JsValue::from_str(&format!("WebGPU 画布不可用：{error}")))?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        })
        .await
        .map_err(|error| JsValue::from_str(&format!("WebGPU 适配器不可用：{error}")))?;
    let info = adapter.get_info();
    if info.backend != wgpu::Backend::BrowserWebGpu {
        return Err(JsValue::from_str("未获得 WebGPU 适配器"));
    }
    // 与 Bevy 的默认 Functionality 策略对齐，只申请浏览器实际暴露的功能。
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        })
        .await
        .map_err(|error| JsValue::from_str(&format!("WebGPU 设备申请失败：{error}")))?;
    let config = surface
        .get_default_config(&adapter, 1, 1)
        .ok_or_else(|| JsValue::from_str("WebGPU 画布无可用格式"))?;
    surface.configure(&device, &config);
    match surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(_) | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {}
        _ => return Err(JsValue::from_str("WebGPU 画布无法获取首帧纹理")),
    }
    PREPARED.with(|slot| {
        slot.replace(Some(RenderCreation::manual(
            RenderDevice::from(device),
            RenderQueue::new(queue),
            RenderAdapterInfo::new(info),
            RenderAdapter::new(adapter),
            RenderInstance::new(instance),
        )));
    });
    Ok(())
}

/// 设备准备超时后，释放迟到的结果，不让它替换已启动的后端。
#[cfg(feature = "webgpu")]
#[wasm_bindgen]
pub fn release_webgpu() {
    PREPARED.with(|slot| drop(slot.take()));
}

pub fn take_renderer() -> Result<RenderCreation, JsValue> {
    #[cfg(feature = "webgpu")]
    {
        PREPARED
            .with(|slot| slot.take())
            .ok_or_else(|| JsValue::from_str("WebGPU 设备尚未准备好"))
    }
    #[cfg(not(feature = "webgpu"))]
    Ok(RenderCreation::default())
}

pub fn notify_on_first_frame(app: &mut App) {
    app.sub_app_mut(RenderApp).add_systems(
        Render,
        first_frame
            .after(render_system)
            .in_set(RenderSystems::Render),
    );
}

fn first_frame(windows: Query<&ExtractedWindow, With<PrimaryWindow>>, mut sent: Local<bool>) {
    // Bevy 0.20 的 present() 取走本帧的交换链纹理，纹理视图会保留到下一次 extract。
    if *sent
        || !windows.iter().any(|window| {
            window.swap_chain_texture_view.is_some()
                && window.swap_chain_texture.is_none()
                && !window.needs_initial_present
        })
    {
        return;
    }
    if let (Some(window), Ok(event)) = (
        web_sys::window(),
        web_sys::Event::new("rs-plant-first-frame"),
    ) {
        *sent = true;
        let _ = window.dispatch_event(&event);
    }
}
