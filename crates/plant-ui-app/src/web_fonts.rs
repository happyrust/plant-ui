//! egui 只把内置字体无法显示的字交给浏览器，并按字形、字号、家族缓存结果。
//! Canvas 基线和缺字检测参考 eframe 0.37 的 web/canvas_glyphs.rs（MIT / Apache-2.0）。

use egui::{
    ColorImage, FontFamily, GlyphBitmap, GlyphRasterizer, GlyphRasterizerRequest, RasterizedGlyph,
};
use plant_ui::fonts;
use wasm_bindgen::JsCast as _;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

thread_local! {
    // Canvas 只能留在当前浏览器线程，不能由 Send + Sync 的 egui 回调持有。
    static CANVAS: Option<CanvasRenderingContext2d> = create_canvas();
}

fn create_canvas() -> Option<CanvasRenderingContext2d> {
    let canvas = web_sys::window()?
        .document()?
        .create_element("canvas")
        .ok()?
        .dyn_into::<HtmlCanvasElement>()
        .ok()?;
    let options = js_sys::Object::new();
    js_sys::Reflect::set(&options, &"willReadFrequently".into(), &true.into()).ok()?;
    canvas
        .get_context_with_context_options("2d", &options)
        .ok()??
        .dyn_into()
        .ok()
}

fn rasterize(
    ctx: &CanvasRenderingContext2d,
    request: &GlyphRasterizerRequest<'_>,
) -> Option<RasterizedGlyph> {
    let text = request.cluster;
    let size = request.font_size_px;
    if text.trim().is_empty() || !size.is_finite() || size <= 0.0 {
        return None;
    }
    let weight = match request.family {
        FontFamily::Name(name) if name.as_ref() == fonts::MEDIUM => 500,
        FontFamily::Name(name) if name.as_ref() == fonts::SEMIBOLD => 600,
        _ => 400,
    };
    let font = format!(
        r#"{weight} {size}px "Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC", system-ui, sans-serif"#
    );
    ctx.set_font(&font);
    let metrics = ctx.measure_text(text).ok()?;
    // 四周各留两个物理像素给抗锯齿。放大画布会把字体和填色一起重置。
    let x = 2.0 + metrics.actual_bounding_box_left();
    let y = 2.0 + metrics.actual_bounding_box_ascent();
    let width = (x + metrics.actual_bounding_box_right() + 2.0).ceil() as u32;
    let height = (y + metrics.actual_bounding_box_descent() + 2.0).ceil() as u32;
    if width == 0 || height == 0 || width.max(height) as usize > egui::MAX_GLYPH_SIZE {
        return None;
    }
    let canvas = ctx.canvas()?;
    if canvas.width() < width {
        canvas.set_width(width);
    }
    if canvas.height() < height {
        canvas.set_height(height);
    }
    ctx.set_font(&font);
    ctx.set_fill_style_str("white");
    let draw = |s: &str| -> Option<Vec<u8>> {
        ctx.clear_rect(0.0, 0.0, width.into(), height.into());
        ctx.fill_text(s, x + f64::from(request.subpixel_offset_px), y)
            .ok()?;
        Some(
            ctx.get_image_data(0.0, 0.0, width.into(), height.into())
                .ok()?
                .data()
                .0,
        )
    };
    let rgba = draw(text)?;
    // 浏览器也会为缺字符号报告宽度。用未分配的码点在同一基线绘制并比较像素。
    const MISSING: &str = "\u{0378}";
    if !rgba.chunks_exact(4).any(|p| p[3] != 0)
        || (metrics.width() == ctx.measure_text(MISSING).ok()?.width() && rgba == draw(MISSING)?)
    {
        return None;
    }
    Some(RasterizedGlyph {
        bitmap: GlyphBitmap {
            image: ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &rgba),
            offset_px: egui::vec2(-x as f32, -y as f32),
            is_color: egui::has_emoji_presentation(text),
        },
        advance_px: metrics.width() as f32,
    })
}

pub fn install(ctx: &egui::Context) {
    ctx.add_glyph_rasterizer(GlyphRasterizer::new("plant-ui::system-fonts", |request| {
        CANVAS.with(|canvas| rasterize(canvas.as_ref()?, request))
    }));
}
