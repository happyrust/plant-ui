//! 每个 PSC1 快照有独立的记录预算。并发到达的网格共享一个浏览器时间片。
use web_time::{Duration, Instant};

const SLICE: Duration = Duration::from_millis(3);
const MAX_RECORDS: usize = 128;

#[derive(Default)]
pub struct DecodeBudget {
    enabled: bool,
    since: Option<Instant>,
    count: usize,
    pub yields: usize,
    pub maximum: Duration,
    pub active: Duration,
}

impl DecodeBudget {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Default::default()
        }
    }
    pub fn begin(&mut self) {
        self.since = Some(Instant::now());
        self.count = 0;
    }
    pub fn end(&mut self) {
        if let Some(start) = self.since.take() {
            let elapsed = start.elapsed();
            self.maximum = self.maximum.max(elapsed);
            self.active += elapsed;
        }
        self.count = 0;
    }
    /// 恢复顺序时只交换记录，不再反序列化。按时间预算切片，避免每 128 次交换触发定时器。
    pub async fn reorder(&mut self) {
        if !self.enabled {
            return;
        }
        self.count += 1;
        if self.count.is_multiple_of(64) && self.since.is_some_and(|t| t.elapsed() >= SLICE) {
            self.pause().await;
        }
    }
    pub async fn record(&mut self) {
        if !self.enabled {
            return;
        }
        self.count += 1;
        if self.count >= MAX_RECORDS || self.since.is_some_and(|start| start.elapsed() >= SLICE) {
            self.pause().await;
        }
    }
    async fn pause(&mut self) {
        self.end();
        self.yields += 1;
        browser_turn().await;
        self.begin();
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn browser_turn() {}

// 让出一个浏览器任务。单纯等待已完成的 Promise 只会把工作转入微任务队列。
#[cfg(target_arch = "wasm32")]
async fn browser_turn() {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    let global = js_sys::global();
    if let Ok(scheduler) = js_sys::Reflect::get(&global, &JsValue::from_str("scheduler"))
        && !scheduler.is_undefined()
        && !scheduler.is_null()
        && let Ok(value) = js_sys::Reflect::get(&scheduler, &JsValue::from_str("yield"))
        && let Some(func) = value.dyn_ref::<js_sys::Function>()
        && let Ok(value) = func.call0(&scheduler)
        && let Ok(promise) = value.dyn_into::<js_sys::Promise>()
        && JsFuture::from(promise).await.is_ok()
    {
        return;
    }
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let task = js_sys::Reflect::get(&global, &JsValue::from_str("setTimeout"))
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
            .and_then(|f| f.call2(&global, &resolve, &JsValue::from_f64(0.)).ok());
        if task.is_none() {
            let _ = resolve.call0(&JsValue::UNDEFINED);
        }
    });
    let _ = JsFuture::from(promise).await;
}

/// 网络读取已完成才进入队列。保持单个精模或显示副本解码的原子性。
#[cfg(target_arch = "wasm32")]
pub(super) async fn mesh<T>(decode: impl FnOnce() -> T) -> T {
    use std::sync::{LazyLock, OnceLock};
    #[derive(Default)]
    struct MeshWindow {
        active: Duration,
        count: usize,
        last: Option<Instant>,
    }
    static ENABLED: OnceLock<bool> = OnceLock::new();
    static WINDOW: LazyLock<async_lock::Mutex<MeshWindow>> = LazyLock::new(Default::default);
    if !*ENABLED.get_or_init(|| {
        crate::scene_hints::enabled(
            "scene_yield",
            crate::scene_hints::enabled("scene_stream", false) || crate::mesh_worker::enabled(),
        )
    }) {
        return decode();
    }
    let mut window = WINDOW.lock().await;
    let idle = window
        .last
        .is_some_and(|t| t.elapsed() >= Duration::from_millis(12));
    if idle || window.active >= SLICE || window.count >= 64 {
        if !idle {
            browser_turn().await;
        }
        *window = MeshWindow::default();
    }
    let start = Instant::now();
    let out = decode();
    window.active += start.elapsed();
    window.count += 1;
    window.last = Some(Instant::now());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    #[test]
    fn count_and_elapsed_time_both_limit_decode() {
        let mut budget = DecodeBudget::new(true);
        budget.begin();
        for _ in 0..MAX_RECORDS {
            budget.record().now_or_never().unwrap();
        }
        assert!(budget.yields >= 1);
        let n = budget.yields;
        budget.since = Instant::now().checked_sub(SLICE);
        budget.record().now_or_never().unwrap();
        assert_eq!(budget.yields, n + 1);
        budget.end();
        assert!(budget.maximum >= SLICE);
        let mut off = DecodeBudget::new(false);
        off.begin();
        for _ in 0..MAX_RECORDS * 2 {
            off.record().now_or_never().unwrap();
        }
        off.end();
        assert_eq!(off.yields, 0);
    }
}
