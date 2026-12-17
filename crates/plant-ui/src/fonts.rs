//! plant-ui 共用字体注册。

use std::io::Read as _;
use std::sync::{Arc, OnceLock};

use egui::{FontData, FontDefinitions, FontFamily};

pub const MEDIUM: &str = "puhui-medium";
pub const SEMIBOLD: &str = "puhui-semibold";

const REGULAR_KEY: &str = "puhui-regular";
const MONO_KEY: &str = "plant-mono";
const COMPRESSED_SC: &[u8] = include_bytes!("../fonts/PlantUI-SC.ttf.zst");

#[cfg(not(target_arch = "wasm32"))]
fn font_dir() -> std::path::PathBuf {
    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            let packaged = directory.join("assets/fonts");
            if packaged.is_dir() {
                return packaged;
            }
        }
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/public/assets/fonts")
}

/// 和 egui 用同一个解析器。HTTP 200 也可能是 HTML、被截断的文件或错误的字体。
pub fn is_valid_sfnt(bytes: &[u8]) -> bool {
    use skrifa::{MetadataProvider as _, raw::TableProvider as _};

    let Ok(face) = skrifa::FontRef::from_index(bytes, 0) else {
        return false;
    };
    face.table_directory()
        .table_records()
        .iter()
        .all(|table| face.table_data(table.tag()).is_some())
        && face.head().is_ok_and(|head| head.units_per_em() > 0)
        && face.hmtx().is_ok()
        && face
            .charmap()
            .map('中')
            .and_then(|id| face.outline_glyphs().get(id))
            .is_some()
}

#[cfg(target_arch = "wasm32")]
static WEB_REGULAR_FONT: OnceLock<Arc<FontData>> = OnceLock::new();

/// 兼容在 start 前注入站点字体的宿主。内置字库未覆盖的字符可使用这份字体。
#[cfg(target_arch = "wasm32")]
pub fn set_web_regular_font(bytes: Vec<u8>) -> bool {
    is_valid_sfnt(&bytes)
        && WEB_REGULAR_FONT
            .set(Arc::new(FontData::from_owned(bytes)))
            .is_ok()
}

/// 同一进程只解压一次。FontData::clone 共享字节，三个家族只需各自的字重坐标。
fn embedded_font() -> &'static FontData {
    static FONT: OnceLock<FontData> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut decoder =
            ruzstd::decoding::StreamingDecoder::new(COMPRESSED_SC).expect("内置中文字体压缩头无效");
        let mut bytes = Vec::with_capacity(decoder.decoder.content_size() as usize);
        decoder
            .read_to_end(&mut bytes)
            .expect("内置中文字体解压失败");
        assert_eq!(
            decoder.decoder.get_calculated_checksum(),
            decoder.decoder.get_checksum_from_data(),
            "内置中文字体校验失败"
        );
        FontData::from_owned(bytes)
    })
}

fn add_embedded_faces(fonts: &mut FontDefinitions) {
    let data = embedded_font();
    for (key, weight) in [(REGULAR_KEY, 400.0), (MEDIUM, 500.0), (SEMIBOLD, 600.0)] {
        let mut face = data.clone();
        face.tweak.coords.push("wght", weight);
        fonts
            .font_data
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(face));
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn web_definitions(preloaded: Option<Arc<FontData>>) -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    add_embedded_faces(&mut fonts);
    register_families(&mut fonts, include_bytes!("../fonts/PlantUI-Icons.ttf"));
    if let Some(regular) = preloaded {
        fonts.font_data.insert("site-regular".into(), regular);
        for chain in fonts.families.values_mut() {
            chain.push("site-regular".into());
        }
    }
    fonts
}

#[cfg(target_arch = "wasm32")]
pub fn definitions() -> (FontDefinitions, Vec<String>) {
    (web_definitions(WEB_REGULAR_FONT.get().cloned()), Vec::new())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn definitions() -> (FontDefinitions, Vec<String>) {
    let mut fonts = FontDefinitions::default();
    let mut warnings = Vec::new();
    let directory = font_dir();
    for (key, file) in [
        (REGULAR_KEY, "AlibabaPuHuiTi-2-55-Regular.ttf"),
        (MEDIUM, "AlibabaPuHuiTi-2-65-Medium.ttf"),
        (SEMIBOLD, "AlibabaPuHuiTi-2-75-SemiBold.ttf"),
    ] {
        let path = directory.join(file);
        match std::fs::read(&path) {
            Ok(bytes) if is_valid_sfnt(&bytes) => {
                fonts
                    .font_data
                    .insert(key.to_owned(), FontData::from_owned(bytes).into());
            }
            Ok(_) => warnings.push(format!("字体无效，已启用后备字体：{}", path.display())),
            Err(err) => warnings.push(format!(
                "字体缺失，已启用后备字体：{} ({err})",
                path.display()
            )),
        }
    }
    if fonts.font_data.contains_key(REGULAR_KEY) {
        // 例如「㎥」以及少量扩展汉字不在普惠体内，桌面也可使用内置字形。
        fonts
            .font_data
            .insert("plant-sc".into(), embedded_font().clone().into());
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .push("plant-sc".into());
        }
    } else {
        add_embedded_faces(&mut fonts);
    }
    register_families(&mut fonts, egui_phosphor::Variant::Regular.font_bytes());
    (fonts, warnings)
}

fn register_families(fonts: &mut FontDefinitions, icons: &'static [u8]) {
    // 桌面保留 egui 自带的 Hack，Web 以 DejaVu Sans Mono 为等宽首选。
    // 正文链也用它补齐上下标、直径符号等中文字体没有的字符。
    fonts.font_data.insert(
        MONO_KEY.into(),
        FontData::from_static(include_bytes!("../fonts/PlantUI-Mono.ttf")).into(),
    );
    let text = fonts.families.entry(FontFamily::Proportional).or_default();
    text.insert(0, REGULAR_KEY.into());
    text.push(MONO_KEY.into());
    let mono = fonts.families.entry(FontFamily::Monospace).or_default();
    mono.extend([MONO_KEY.into(), REGULAR_KEY.into(), "phosphor".into()]);

    // Phosphor 的小写拉丁字母是空白连字占位符。排在正文之后，再复制给各字重。
    egui_phosphor::add_font_bytes_to_fonts(fonts, "phosphor", icons);
    for key in [MEDIUM, SEMIBOLD] {
        let mut chain = fonts.families[&FontFamily::Proportional].clone();
        if fonts.font_data.contains_key(key) {
            chain.insert(0, key.to_owned());
        }
        // 缺少某一档时仍绑定家族，让另一档继续使用真实字重。
        fonts.families.insert(FontFamily::Name(key.into()), chain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, FontId, MissingGlyphPolicy, text::Fonts};

    #[test]
    fn rejects_bad_fonts_and_truncated_collections() {
        let data = embedded_font().bytes();
        assert!(is_valid_sfnt(data));
        assert!(!is_valid_sfnt(&data[..data.len() / 2]));
        assert!(!is_valid_sfnt(&[]));
        assert!(!is_valid_sfnt(
            b"<!doctype html><html><body>404</body></html>"
        ));
        assert!(!is_valid_sfnt(
            b"ttcf\x00\x01\x00\x00\x00\x00\x00\x01\xff\xff\xff\xff"
        ));
        assert!(!is_valid_sfnt(include_bytes!("../fonts/PlantUI-Mono.ttf")));
    }

    fn check_layout(defs: FontDefinitions) {
        let mut fonts = Fonts::new(Default::default(), defs)
            .with_missing_glyph_policy(MissingGlyphPolicy::Panic);
        let mut view = fonts.with_pixels_per_point(1.0);
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            FontFamily::Name(MEDIUM.into()),
            FontFamily::Name(SEMIBOLD.into()),
        ] {
            let id = FontId::new(14.0, family);
            let text = format!(
                "{} 三维布置平台 V1.0 任务队列 Δ 12.5℃ 乙烯装置 脱硫塔 蝶阀 abc ⌀25 ㎥ H₂O ✓✗ {}",
                egui_phosphor::regular::CUBE,
                egui_phosphor::regular::X
            );
            assert!(view.has_glyphs(&id, &text), "{id:?}");
            let galley = view.layout_no_wrap(text, id, Color32::WHITE);
            assert!(galley.size().x > 100.0);
        }
        let mono = FontId::monospace(14.0);
        assert_eq!(view.glyph_width(&mono, 'i'), view.glyph_width(&mono, 'W'));
    }

    #[test]
    fn web_fonts_share_one_variable_file_and_draw_all_weights() {
        let defs = web_definitions(None);
        let regular = &defs.font_data[REGULAR_KEY];
        let total = COMPRESSED_SC.len()
            + defs.font_data[MONO_KEY].bytes().len()
            + defs.font_data["phosphor"].bytes().len();
        assert!(total <= 6_000_000, "{total}");
        assert!(Arc::ptr_eq(&regular.font, &embedded_font().font));
        for (key, weight) in [(REGULAR_KEY, 400.0), (MEDIUM, 500.0), (SEMIBOLD, 600.0)] {
            let face = &defs.font_data[key];
            assert!(Arc::ptr_eq(&face.font, &regular.font));
            assert_eq!(face.tweak.coords.as_ref()[0].1, weight);
        }
        check_layout(defs);
    }

    #[test]
    fn web_keeps_all_packaged_han_and_their_outlines() {
        use skrifa::MetadataProvider as _;
        let data = std::fs::read(font_dir().join("AlibabaPuHuiTi-2-55-Regular.ttf")).unwrap();
        let original = skrifa::FontRef::from_index(&data, 0).unwrap();
        let embedded = skrifa::FontRef::from_index(embedded_font().bytes(), 0).unwrap();
        let map = embedded.charmap();
        let outlines = embedded.outline_glyphs();
        let han = |cp: u32| {
            matches!(cp, 0x3400..=0x4DBF | 0x4E00..=0x9FFF |
            0xF900..=0xFAFF | 0x20000..=0x323AF)
        };
        for (cp, _) in original.charmap().mappings().filter(|(cp, _)| han(*cp)) {
            assert!(map.map(cp).is_some(), "lost U+{cp:X}");
        }
        let mut count = 0;
        for (cp, glyph) in map.mappings().filter(|(cp, _)| han(*cp)) {
            assert!(outlines.get(glyph).is_some(), "no outline for U+{cp:X}");
            count += 1;
        }
        assert!(count >= 27_900, "{count}");
    }

    #[test]
    fn web_icons_have_visible_pixels_at_small_sizes() {
        use skrifa::MetadataProvider as _;
        let face =
            skrifa::FontRef::from_index(include_bytes!("../fonts/PlantUI-Icons.ttf"), 0).unwrap();
        let mut fonts = Fonts::new(Default::default(), web_definitions(None))
            .with_missing_glyph_policy(MissingGlyphPolicy::Panic);
        let mut view = fonts.with_pixels_per_point(1.0);
        let mut count = 0;
        for (cp, _) in face.charmap().mappings().filter(|(cp, _)| *cp >= 0xe000) {
            let ch = char::from_u32(cp).unwrap();
            let id = FontId::proportional(12.0);
            let galley = view.layout_no_wrap(ch.to_string(), id, Color32::WHITE);
            let rect = galley.rows[0].glyphs[0].uv_rect;
            let atlas = view.image();
            assert!(
                (rect.min[1]..rect.max[1]).any(|y| {
                    (rect.min[0]..rect.max[0])
                        .any(|x| atlas[(usize::from(x), usize::from(y))].a() > 0)
                }),
                "empty icon U+{cp:X}"
            );
            count += 1;
        }
        assert!(count > 0);
    }

    #[test]
    fn web_weights_produce_progressively_heavier_pixels() {
        let mut fonts = Fonts::new(Default::default(), web_definitions(None))
            .with_missing_glyph_policy(MissingGlyphPolicy::Panic);
        let mut view = fonts.with_pixels_per_point(2.0);
        let ink = [
            FontFamily::Proportional,
            FontFamily::Name(MEDIUM.into()),
            FontFamily::Name(SEMIBOLD.into()),
        ]
        .map(|family| {
            let galley =
                view.layout_no_wrap("布置平台".into(), FontId::new(14.0, family), Color32::WHITE);
            let atlas = view.image();
            let mut sum = 0_u64;
            for glyph in &galley.rows[0].glyphs {
                let rect = glyph.uv_rect;
                assert!(!rect.is_nothing());
                for y in rect.min[1]..rect.max[1] {
                    for x in rect.min[0]..rect.max[0] {
                        sum += u64::from(atlas[(usize::from(x), usize::from(y))].a());
                    }
                }
            }
            sum
        });
        assert!(ink[0] > 0 && ink[0] < ink[1] && ink[1] < ink[2], "{ink:?}");
    }

    #[test]
    fn web_draws_rare_han_and_engineering_symbols_without_a_host_font() {
        let mut fonts = Fonts::new(Default::default(), web_definitions(None))
            .with_missing_glyph_policy(MissingGlyphPolicy::Panic);
        let mut view = fonts.with_pixels_per_point(1.0);
        let sample = "龘鑫淼㐀鋼𠂇𤇾AaZz0123456789，。；：“”（）±℃ΦφΩ⌀∅㎜㎡㎥μm³H₂Oⁿ₉↩✓✗";
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            FontFamily::Name(MEDIUM.into()),
            FontFamily::Name(SEMIBOLD.into()),
        ] {
            let id = FontId::new(14.0, family);
            for ch in sample.chars() {
                assert!(view.has_glyph(&id, ch), "{id:?} missing {ch}");
                let galley = view.layout_no_wrap(ch.to_string(), id.clone(), Color32::WHITE);
                assert!(
                    !galley.rows[0].glyphs[0].uv_rect.is_nothing(),
                    "{id:?} empty {ch}"
                );
            }
        }
    }

    #[test]
    fn preloaded_font_extends_every_web_family() {
        let full = std::fs::read(font_dir().join("AlibabaPuHuiTi-2-55-Regular.ttf")).unwrap();
        let defs = web_definitions(Some(FontData::from_owned(full).into()));
        for chain in defs.families.values() {
            assert_eq!(chain.last().unwrap(), "site-regular");
        }
        check_layout(defs);
    }

    #[test]
    fn packaged_fonts_and_partial_weights_render() {
        let (defs, warnings) = definitions();
        assert!(warnings.is_empty(), "{warnings:?}");
        check_layout(defs);
        for missing in [MEDIUM, SEMIBOLD] {
            let mut fonts = FontDefinitions::default();
            add_embedded_faces(&mut fonts);
            fonts.font_data.remove(missing);
            register_families(&mut fonts, egui_phosphor::Variant::Regular.font_bytes());
            check_layout(fonts);
        }
    }
}
