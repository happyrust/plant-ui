//! plant-ui 共用字体注册。

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

pub const MEDIUM: &str = "puhui-medium";
pub const SEMIBOLD: &str = "puhui-semibold";

const REGULAR_KEY: &str = "puhui-regular";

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

#[cfg(not(target_arch = "wasm32"))]
fn load(file: &str, warnings: &mut Vec<String>) -> Option<Arc<FontData>> {
    let path = font_dir().join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Some(Arc::new(FontData::from_owned(bytes))),
        Err(err) => {
            warnings.push(format!(
                "字体缺失，回退到 egui 默认字体：{} ({err})",
                path.display()
            ));
            None
        }
    }
}

pub fn is_valid_sfnt(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    match &bytes[0..4] {
        [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"true" => {
            let num_tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
            if num_tables == 0 {
                return false;
            }
            let Some(dir_end) = num_tables
                .checked_mul(16)
                .and_then(|n| 12usize.checked_add(n))
            else {
                return false;
            };
            if dir_end > bytes.len() {
                return false;
            }
            for i in 0..num_tables {
                let rec = 12 + i * 16;
                let offset = u32::from_be_bytes([
                    bytes[rec + 8],
                    bytes[rec + 9],
                    bytes[rec + 10],
                    bytes[rec + 11],
                ]) as usize;
                let length = u32::from_be_bytes([
                    bytes[rec + 12],
                    bytes[rec + 13],
                    bytes[rec + 14],
                    bytes[rec + 15],
                ]) as usize;
                if offset.checked_add(length).map_or(true, |end| end > bytes.len()) {
                    return false;
                }
            }
            true
        }
        b"ttcf" => {
            if bytes.len() < 16 {
                return false;
            }
            let num_fonts = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            if num_fonts == 0 {
                return false;
            }
            num_fonts
                .checked_mul(4)
                .and_then(|n| 12usize.checked_add(n))
                .map_or(false, |end| end <= bytes.len())
        }
        _ => false,
    }
}

#[cfg(target_arch = "wasm32")]
static WEB_REGULAR_FONT: std::sync::OnceLock<Arc<FontData>> = std::sync::OnceLock::new();

#[cfg(target_arch = "wasm32")]
pub fn set_web_regular_font(bytes: Vec<u8>) -> bool {
    if !is_valid_sfnt(&bytes) {
        return false;
    }
    WEB_REGULAR_FONT
        .set(Arc::new(FontData::from_owned(bytes)))
        .is_ok()
}

#[cfg(target_arch = "wasm32")]
pub fn has_web_regular_font() -> bool {
    WEB_REGULAR_FONT.get().is_some()
}

#[cfg(target_arch = "wasm32")]
fn load(_file: &str, _warnings: &mut Vec<String>) -> Option<Arc<FontData>> {
    WEB_REGULAR_FONT.get().cloned()
}

pub fn definitions() -> (FontDefinitions, Vec<String>) {
    let mut fonts = FontDefinitions::default();
    let mut warnings = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    let faces = [
        (REGULAR_KEY, "AlibabaPuHuiTi-2-55-Regular.ttf"),
        (MEDIUM, "AlibabaPuHuiTi-2-65-Medium.ttf"),
        (SEMIBOLD, "AlibabaPuHuiTi-2-75-SemiBold.ttf"),
    ];
    // ponytail: WASM 共用常规字重；需要严格视觉字重时再嵌入另外两份约 16 MB 字体。
    #[cfg(target_arch = "wasm32")]
    let faces = [(REGULAR_KEY, "AlibabaPuHuiTi-2-55-Regular.ttf")];

    let mut loaded = Vec::new();
    for (key, file) in faces {
        if let Some(data) = load(file, &mut warnings) {
            fonts.font_data.insert(key.to_owned(), data);
            loaded.push(key);
        }
    }

    if loaded.contains(&REGULAR_KEY) {
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, REGULAR_KEY.to_owned());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(REGULAR_KEY.to_owned());
    }

    for key in [MEDIUM, SEMIBOLD] {
        if !loaded.contains(&key) {
            continue;
        }
        let mut chain = vec![key.to_owned()];
        if loaded.contains(&REGULAR_KEY) {
            chain.push(REGULAR_KEY.to_owned());
        }
        chain.extend(
            fonts
                .families
                .get(&FontFamily::Proportional)
                .cloned()
                .unwrap_or_default(),
        );
        fonts
            .families
            .insert(FontFamily::Name(key.into()), dedup(chain));
    }

    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    (fonts, warnings)
}

fn dedup(chain: Vec<String>) -> Vec<String> {
    let mut seen = Vec::with_capacity(chain.len());
    for item in chain {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::is_valid_sfnt;

    fn minimal_sfnt_with_one_table(offset: u32, length: u32, payload_len: usize) -> Vec<u8> {
        let mut buf = vec![0u8; payload_len.max(28)];
        buf[0..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        buf[4..6].copy_from_slice(&1u16.to_be_bytes());
        buf[12..16].copy_from_slice(b"head");
        buf[20..24].copy_from_slice(&offset.to_be_bytes());
        buf[24..28].copy_from_slice(&length.to_be_bytes());
        buf
    }

    #[test]
    fn rejects_empty_and_html_payloads() {
        assert!(!is_valid_sfnt(&[]));
        assert!(!is_valid_sfnt(b"<!doctype html><html><body>404</body></html>"));
        assert!(!is_valid_sfnt(&[0x00, 0x01, 0x00, 0x00, 0x00, 0x01]));
    }

    #[test]
    fn rejects_truncated_or_out_of_bounds_sfnt() {
        assert!(!is_valid_sfnt(&minimal_sfnt_with_one_table(28, 64, 32)));
        let mut zero_tables = vec![0u8; 16];
        zero_tables[0..4].copy_from_slice(b"OTTO");
        assert!(!is_valid_sfnt(&zero_tables));
    }

    #[test]
    fn accepts_minimal_and_packaged_ttf() {
        assert!(is_valid_sfnt(&minimal_sfnt_with_one_table(28, 4, 32)));
        let packaged = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../web/public/assets/fonts/AlibabaPuHuiTi-2-55-Regular.ttf");
        if packaged.is_file() {
            let bytes = std::fs::read(&packaged).expect("read packaged font");
            assert!(is_valid_sfnt(&bytes));
        }
    }
}
