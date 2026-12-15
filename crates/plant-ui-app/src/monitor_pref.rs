//! 刷新监视开关的偏好：默认关闭。网页端存 `localStorage`，桌面端存在 `settings.ron`
//! 同级的独立文件里，不改动原设置文件。读失败一律按关闭处理。

#[cfg(target_arch = "wasm32")]
const KEY: &str = "plant_ui.monitor_refresh";
#[cfg(not(target_arch = "wasm32"))]
const FILE_NAME: &str = "monitor_pref.txt";

fn parse(raw: &str) -> bool {
    matches!(raw.trim(), "1" | "true")
}

fn encode(enabled: bool) -> &'static str {
    if enabled { "1" } else { "0" }
}

#[cfg(not(target_arch = "wasm32"))]
fn file_path() -> Result<std::path::PathBuf, String> {
    let settings = crate::settings_store::path().map_err(|e| e.to_string())?;
    let dir = settings
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    Ok(dir.join(FILE_NAME))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn load() -> bool {
    file_path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .is_some_and(|text| parse(&text))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn save(enabled: bool) -> Result<(), String> {
    let path = file_path()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("创建偏好目录失败：{}：{e}", dir.display()))?;
    }
    std::fs::write(&path, encode(enabled))
        .map_err(|e| format!("写入偏好失败：{}：{e}", path.display()))
}

// `web-sys` 没开 `Storage` 特性，这里经 `Reflect` 调 `localStorage`，免得改依赖。
#[cfg(target_arch = "wasm32")]
fn storage() -> Option<wasm_bindgen::JsValue> {
    let value = js_sys::Reflect::get(&js_sys::global(), &"localStorage".into()).ok()?;
    (!value.is_null() && !value.is_undefined()).then_some(value)
}

#[cfg(target_arch = "wasm32")]
fn call(
    storage: &wasm_bindgen::JsValue,
    method: &str,
    args: &js_sys::Array,
) -> Result<wasm_bindgen::JsValue, String> {
    use wasm_bindgen::JsCast;
    let func = js_sys::Reflect::get(storage, &method.into())
        .map_err(|e| format!("{e:?}"))?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| format!("localStorage.{method} 不可用"))?;
    js_sys::Reflect::apply(&func, storage, args).map_err(|e| format!("{e:?}"))
}

#[cfg(target_arch = "wasm32")]
pub(super) fn load() -> bool {
    let Some(storage) = storage() else {
        return false;
    };
    call(&storage, "getItem", &js_sys::Array::of1(&KEY.into()))
        .ok()
        .and_then(|v| v.as_string())
        .is_some_and(|text| parse(&text))
}

#[cfg(target_arch = "wasm32")]
pub(super) fn save(enabled: bool) -> Result<(), String> {
    let storage = storage().ok_or_else(|| "localStorage 不可用".to_owned())?;
    call(
        &storage,
        "setItem",
        &js_sys::Array::of2(&KEY.into(), &encode(enabled).into()),
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_defaults_to_disabled() {
        assert!(!parse(""));
        assert!(!parse("0"));
        assert!(!parse("garbage"));
        assert!(parse("1"));
        assert!(parse(" true\n"));
    }

    #[test]
    fn encode_round_trips() {
        assert!(parse(encode(true)));
        assert!(!parse(encode(false)));
    }
}
