//! 任务队列明细的跨平台 WebSocket：订阅全部任务的 `task_progress`，逐条带
//! task_id 交给队列视图分桶；起讫信封（`task_started` / `task_finished`）只当
//! 醒钟用，叫轮询早一拍去取快照。
//!
//! 它曾经还有一种「跟单次运行」的订阅形态（`Scope::Run`），随向导第三步一起
//! 退役（ADR-0011）：执行进度只在队列视图，一条连接订全部。

use std::sync::mpsc::Sender;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

#[cfg(not(target_arch = "wasm32"))]
use ewebsock::{Options, WsEvent, WsMessage, WsReceiver, WsSender};
#[cfg(not(target_arch = "wasm32"))]
use plant_ui::model_update::ProgressEvent;

use crate::data::Evt;

#[cfg(not(target_arch = "wasm32"))]
const PING_EVERY: Duration = Duration::from_secs(30);
#[cfg(not(target_arch = "wasm32"))]
const RECONNECT_DELAY: Duration = Duration::from_secs(3);
/// 握手等这么久还没成，就按「没连上」说一次。连接照旧等着，不丢：`ewebsock` 的握手没有时限，
/// 丢掉它给的句柄也打断不了正在握手的那条线程，丢了再连只会越积越多（GitHub #28）。
#[cfg(not(target_arch = "wasm32"))]
const HANDSHAKE_PATIENCE: Duration = Duration::from_secs(15);

#[cfg(not(target_arch = "wasm32"))]
pub struct Feed {
    url: String,
    tx: Sender<Evt>,
    ctx: egui::Context,
    socket: Option<(WsSender, WsReceiver)>,
    reconnect_at: Instant,
    last_ping: Instant,
    /// 还没成的那一次握手。握手成了、连接断了就清掉。
    handshake: Option<Handshake>,
    handshake_patience: Duration,
}

/// 一次还没成的握手：从什么时候等起的，说没说过「没连上」。
#[cfg(not(target_arch = "wasm32"))]
struct Handshake {
    since: Instant,
    reported: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Feed {
    pub fn open(base: &str, tx: Sender<Evt>, ctx: egui::Context) -> Self {
        let mut feed = Self {
            url: ws_url(base),
            tx,
            ctx,
            socket: None,
            reconnect_at: Instant::now(),
            last_ping: Instant::now(),
            handshake: None,
            handshake_patience: HANDSHAKE_PATIENCE,
        };
        feed.reconnect();
        feed
    }

    pub fn poll(&mut self) {
        if self.socket.is_none() && Instant::now() >= self.reconnect_at {
            self.reconnect();
        }

        let mut disconnected = None;
        if let Some((sender, receiver)) = &mut self.socket {
            while let Some(event) = receiver.try_recv() {
                match event {
                    WsEvent::Opened => {
                        self.handshake = None;
                        sender.send(WsMessage::Text(
                            r#"{"type":"subscribe","topics":["tasks"]}"#.into(),
                        ));
                        let _ = self.tx.send(Evt::QueueFeedLive);
                    }
                    WsEvent::Message(WsMessage::Text(text)) => {
                        if let Some((task_id, event)) = decode(&text) {
                            let _ = self.tx.send(Evt::QueueProgress(task_id, event));
                        }
                        if starts_or_finishes(&text) {
                            let _ = self.tx.send(Evt::QueueTaskChanged);
                        }
                        if let Some((dbnum, source)) = decode_model_source_changed(&text) {
                            let _ = self.tx.send(Evt::ModelSourceChanged { dbnum, source });
                        }
                    }
                    WsEvent::Error(error) => disconnected = Some(error),
                    WsEvent::Closed => disconnected = Some("服务端关闭了连接".into()),
                    _ => {}
                }
            }
            if self.last_ping.elapsed() >= PING_EVERY {
                sender.send(WsMessage::Text(r#"{"type":"ping"}"#.into()));
                self.last_ping = Instant::now();
            }
        }

        if let Some(reason) = disconnected {
            self.socket = None;
            self.handshake = None;
            self.reconnect_at = Instant::now() + RECONNECT_DELAY;
            let _ = self.tx.send(Evt::QueueFeedDown(reason));
        }
        // 握手迟迟不成：说一次，接着等。成了自会说「连上了」，断了走上面那一支。
        if let Some(handshake) = &mut self.handshake
            && !handshake.reported
            && handshake.since.elapsed() >= self.handshake_patience
        {
            handshake.reported = true;
            let _ = self.tx.send(Evt::QueueFeedDown(format!(
                "握手等了 {} 秒还没有回音，仍在等",
                self.handshake_patience.as_secs_f32()
            )));
        }
        self.ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn reconnect(&mut self) {
        match ewebsock::connect_with_wakeup(self.url.clone(), Options::default(), {
            let ctx = self.ctx.clone();
            move || ctx.request_repaint()
        }) {
            Ok(socket) => {
                self.socket = Some(socket);
                self.handshake = Some(Handshake {
                    since: Instant::now(),
                    reported: false,
                });
            }
            Err(error) => {
                let _ = self.tx.send(Evt::QueueFeedDown(error));
                self.reconnect_at = Instant::now() + RECONNECT_DELAY;
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Feed {
    fn drop(&mut self) {
        if let Some((sender, _)) = &mut self.socket {
            sender.close();
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub struct Feed;

#[cfg(target_arch = "wasm32")]
impl Feed {
    pub fn open(_base: &str, tx: Sender<Evt>, ctx: egui::Context) -> Self {
        // 浏览器端先用已有轮询收口；需要逐单元实时明细时再保留 wasm socket。
        //
        // 发的是「没订阅」而**不是**「断线」：这个构建从来没连过，说断线是在指控
        // 一次不存在的故障，而随之而来的「明细缺 N 条」会等于服务端发过的全部。
        let _ = tx.send(Evt::QueueFeedUnsubscribed(
            "浏览器端进度走轮询，不建实时连接".into(),
        ));
        ctx.request_repaint();
        Self
    }

    pub fn poll(&mut self) {}
}

#[cfg(not(target_arch = "wasm32"))]
fn ws_url(base: &str) -> String {
    let base = base.trim_end_matches('/');
    let swapped = match base.split_once("://") {
        Some(("https", rest)) => format!("wss://{rest}"),
        Some(("http", rest)) => format!("ws://{rest}"),
        _ => base.to_owned(),
    };
    format!("{swapped}/api/v1/ws")
}

#[cfg(not(target_arch = "wasm32"))]
fn decode(text: &str) -> Option<(String, ProgressEvent)> {
    let envelope: serde_json::Value = serde_json::from_str(text).ok()?;
    if envelope.get("type")?.as_str()? != "task_progress" {
        return None;
    }
    let task_id = envelope.get("task_id")?.as_str()?;
    let event = serde_json::from_value(envelope.get("payload")?.clone()).ok()?;
    Some((task_id.to_owned(), event))
}

#[cfg(not(target_arch = "wasm32"))]
fn starts_or_finishes(text: &str) -> bool {
    let Ok(envelope) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    matches!(
        envelope.get("type").and_then(|value| value.as_str()),
        Some("task_started" | "task_finished")
    )
}

/// `model_source_changed` 翻面通告（spec §4.12 / §5.3）：`payload = { dbnum, model_source }`，
/// 不带 task_id。字面值认不出（新加的第三种源）就当没收到——猜成「数据库」是在
/// 许诺一件没发生的事，下一拍 `/dbnums` 会把真值带回来。
#[cfg(not(target_arch = "wasm32"))]
fn decode_model_source_changed(text: &str) -> Option<(u32, plant_ui::task_queue::ModelSource)> {
    let envelope: serde_json::Value = serde_json::from_str(text).ok()?;
    if envelope.get("type")?.as_str()? != "model_source_changed" {
        return None;
    }
    let payload = envelope.get("payload")?;
    let dbnum = u32::try_from(payload.get("dbnum")?.as_u64()?).ok()?;
    let source = plant_ui::task_queue::ModelSource::parse(payload.get("model_source")?.as_str()?)?;
    Some((dbnum, source))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn routes_websocket_events() {
        assert_eq!(ws_url("https://host/"), "wss://host/api/v1/ws");
        let unit = r#"{"type":"task_progress","task_id":"db-1","payload":
            {"kind":"model_unit_started","dbnum":1,"root_refno":"1/2","noun":"BRAN"}}"#;
        let (task_id, _) = decode(unit).expect("契约 payload 应当能解出来");
        assert_eq!(task_id, "db-1");
        assert!(decode(r#"{"type":"task_started","task_id":"db-1"}"#).is_none());
        assert!(starts_or_finishes(r#"{"type":"task_finished"}"#));
    }

    /// 翻面通告走服务端统一信封（`payload` 里是 `{dbnum, model_source}`，`task_id` 为空）；
    /// 它既不是进度也不是起讫，不能顺手叫醒轮询或写进哪条任务的明细。
    #[test]
    fn decodes_model_source_changed_and_ignores_unknown_sources() {
        use plant_ui::task_queue::ModelSource;
        let flipped = r#"{"type":"model_source_changed","seq":3,"ts":"2026-09-06T00:00:00+08:00",
            "task_id":null,"payload":{"dbnum":8000,"model_source":"database"}}"#;
        assert_eq!(
            decode_model_source_changed(flipped),
            Some((8000, ModelSource::Database))
        );
        assert!(decode(flipped).is_none());
        assert!(!starts_or_finishes(flipped));

        let wiped =
            r#"{"type":"model_source_changed","payload":{"dbnum":8021,"model_source":"memory"}}"#;
        assert_eq!(
            decode_model_source_changed(wiped),
            Some((8021, ModelSource::Memory))
        );
        let unknown =
            r#"{"type":"model_source_changed","payload":{"dbnum":8021,"model_source":"mirror"}}"#;
        assert_eq!(decode_model_source_changed(unknown), None);
        assert_eq!(
            decode_model_source_changed(r#"{"type":"task_finished","task_id":"db-1"}"#),
            None
        );
    }

    /// 转 `poll` 这么久，把通道这期间说的话收下来：说了几次「连上了」，哪一刻说了什么样的「没连上」。
    fn listen(
        feed: &mut Feed,
        said: &mpsc::Receiver<Evt>,
        wait: Duration,
    ) -> (usize, Vec<(Duration, String)>) {
        let started = Instant::now();
        let mut live = 0;
        let mut down = Vec::new();
        while started.elapsed() < wait {
            feed.poll();
            while let Ok(evt) = said.try_recv() {
                match evt {
                    Evt::QueueFeedLive => live += 1,
                    Evt::QueueFeedDown(reason) => down.push((started.elapsed(), reason)),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (live, down)
    }

    /// 服务端接了连接却不回握手：到点按「没连上」说一次，只说一次；连接照旧等着，不另起一条。
    #[test]
    fn a_handshake_that_never_answers_is_reported_once_and_keeps_waiting() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑本机端口");
        let base = format!("http://{}", listener.local_addr().expect("本机地址"));
        let accepted = Arc::new(AtomicUsize::new(0));
        std::thread::spawn({
            let accepted = Arc::clone(&accepted);
            move || {
                for mut stream in listener.incoming().flatten() {
                    accepted.fetch_add(1, Ordering::SeqCst);
                    // 收下握手请求，一个字都不回，只等对面挂断。
                    std::thread::spawn(move || {
                        let mut sink = [0_u8; 1024];
                        while matches!(stream.read(&mut sink), Ok(read) if read > 0) {}
                    });
                }
            }
        });

        let (tx, said) = mpsc::channel();
        let mut feed = Feed::open(&base, tx, egui::Context::default());
        feed.handshake_patience = Duration::from_millis(300);
        let (live, down) = listen(&mut feed, &said, Duration::from_millis(1500));

        assert_eq!(live, 0, "没握上手，不该说连上了");
        assert_eq!(down.len(), 1, "{down:?}");
        let (at, reason) = &down[0];
        assert!(*at >= Duration::from_millis(250), "{down:?}");
        assert!(reason.contains("握手"), "{reason}");
        assert_eq!(accepted.load(Ordering::SeqCst), 1, "等着的时候不该另起连接");
    }

    /// 握得上手的服务端：说「连上了」，订阅照发；过了那个时限也不说「没连上」。
    #[test]
    fn a_handshake_that_completes_is_not_reported_as_down() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑本机端口");
        let base = format!("http://{}", listener.local_addr().expect("本机地址"));
        let (heard, first_message) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let heard = heard.clone();
                std::thread::spawn(move || {
                    let Ok(mut socket) = tungstenite::accept(stream) else {
                        return;
                    };
                    while let Ok(message) = socket.read() {
                        if message.is_text() {
                            let _ = heard.send(message.into_text().unwrap_or_default());
                        }
                    }
                });
            }
        });

        let (tx, said) = mpsc::channel();
        let mut feed = Feed::open(&base, tx, egui::Context::default());
        feed.handshake_patience = Duration::from_millis(300);
        let (live, down) = listen(&mut feed, &said, Duration::from_millis(1200));

        assert_eq!(live, 1);
        assert!(down.is_empty(), "{down:?}");
        assert_eq!(
            first_message
                .recv_timeout(Duration::from_secs(2))
                .expect("服务端该收到订阅"),
            r#"{"type":"subscribe","topics":["tasks"]}"#
        );
    }
}
