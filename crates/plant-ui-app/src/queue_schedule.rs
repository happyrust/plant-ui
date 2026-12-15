use web_time::{Duration, Instant};

const STATUS_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Schedule {
    last_queue: Option<Instant>,
    last_status: Option<Instant>,
    pub(super) requested_status: bool,
}

impl Schedule {
    pub(super) fn refresh(&mut self) {
        self.last_queue = None;
        self.last_status = None;
    }

    pub(super) fn delay(&self, now: Instant, busy: bool, web: bool) -> Duration {
        let Some(last) = self.last_queue else {
            return Duration::ZERO;
        };
        let seconds = match (web, busy) {
            (true, true) => 2,
            (true, false) => 15,
            (false, true) => 1,
            (false, false) => 5,
        };
        let delay = Duration::from_secs(seconds).saturating_sub(now.duration_since(last));
        if web && self.last_status.is_some() {
            delay.min(self.status_delay(now))
        } else {
            delay
        }
    }

    fn status_delay(&self, now: Instant) -> Duration {
        self.last_status.map_or(Duration::ZERO, |last| {
            STATUS_INTERVAL.saturating_sub(now.duration_since(last))
        })
    }

    pub(super) fn failed(&mut self) {
        // 整轮失败时状态接口还没发出，随下一轮队列重试，不立即连发。
        if self.requested_status {
            self.last_status = None;
        }
    }

    pub(super) fn sent(&mut self, now: Instant, web: bool) {
        self.last_queue = Some(now);
        self.requested_status = !web || self.status_delay(now).is_zero();
        if self.requested_status {
            self.last_status = Some(now);
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod visibility {
    use std::cell::Cell;
    use wasm_bindgen::{JsCast, closure::Closure};

    thread_local! {
        static RESUMED: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) fn hidden() -> bool {
        web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|doc| doc.hidden())
    }

    pub(crate) fn resumed() -> bool {
        RESUMED.with(|flag| flag.replace(false))
    }

    pub(crate) fn listen() {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        // 隐藏期间浏览器可能完全停帧，不能靠上一帧判断是否刚恢复。
        let callback = Closure::<dyn FnMut()>::new(|| {
            if !hidden() {
                RESUMED.with(|flag| flag.set(true));
            }
        });
        if doc
            .add_event_listener_with_callback("visibilitychange", callback.as_ref().unchecked_ref())
            .is_ok()
        {
            callback.forget();
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) use visibility::{hidden, listen, resumed};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_web_minute_and_immediate_refresh() {
        let mut s = Schedule::default();
        let start = Instant::now();
        let mut requests = 0;
        for sec in 0..60 {
            let now = start + Duration::from_secs(sec);
            if s.delay(now, false, true).is_zero() {
                s.sent(now, true);
                requests += if s.requested_status { 4 } else { 2 };
                assert_eq!(s.requested_status, sec % 30 == 0);
            }
        }
        assert_eq!(requests, 12);
        s.refresh();
        let now = start + Duration::from_secs(46);
        assert!(s.delay(now, false, true).is_zero());
        s.sent(now, true);
        assert!(s.requested_status);
        assert_eq!(s.delay(now, true, true).as_secs(), 2);
        s.sent(now + Duration::from_secs(2), true);
        assert!(!s.requested_status);
    }

    #[test]
    fn failed_poll_retries_status_at_queue_cadence() {
        for (busy, seconds) in [(true, 2), (false, 15)] {
            let mut s = Schedule::default();
            let start = Instant::now();
            s.sent(start, true);
            s.failed();
            let wait = Duration::from_secs(seconds);
            assert_eq!(s.delay(start, busy, true), wait);
            s.sent(start + wait, true);
            assert!(s.requested_status);
            s.sent(start + wait * 2, true);
            assert!(!s.requested_status);
            s.failed();
            s.sent(start + wait * 3, true);
            assert_eq!(s.requested_status, !busy);
        }
    }

    #[test]
    fn desktop_keeps_full_polls() {
        let mut s = Schedule::default();
        let now = Instant::now();
        s.sent(now, false);
        assert_eq!(s.delay(now, true, false).as_secs(), 1);
        assert_eq!(s.delay(now, false, false).as_secs(), 5);
        s.sent(now + Duration::from_secs(1), false);
        assert!(s.requested_status);
    }
}
