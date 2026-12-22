//! Advisory metadata for LOD and byte budgets. Keys are content-addressed;
//! hints never replace asset validation or model identity.
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
static HINTS: LazyLock<RwLock<HashMap<String, (u64, bool)>>> = LazyLock::new(Default::default);

pub fn clear() {
    crate::scene_priority::clear();
    HINTS.write().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn remember(items: &HashMap<String, (u64, bool)>) {
    let mut h = HINTS.write().unwrap_or_else(|e| e.into_inner());
    if h.len() + items.len() > 250_000 {
        h.clear()
    }
    h.extend(items.iter().take(250_000).map(|(k, v)| (k.clone(), *v)));
}
pub fn get(key: &str) -> Option<(u64, bool)> {
    HINTS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .copied()
}
pub(super) fn value(name: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    let value = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .and_then(|s| {
            s.trim_start_matches('?')
                .split('&')
                .filter_map(|s| s.split_once('='))
                .find(|(key, _)| *key == name)
                .map(|(_, v)| v.to_owned())
        });
    #[cfg(not(target_arch = "wasm32"))]
    let value = std::env::var(format!("PLANT_UI_{}", name.to_ascii_uppercase())).ok();
    value
}

pub fn enabled(name: &str, default: bool) -> bool {
    match value(name).as_deref() {
        Some("1" | "true" | "on") => true,
        Some("0" | "false" | "off") => false,
        _ => default,
    }
}
