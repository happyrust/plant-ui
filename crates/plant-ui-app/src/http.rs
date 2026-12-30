//! 发 HTTP 请求的那一层：给请求标的超时到点，这次请求就结束。
//!
//! 请求与应答的类型沿用 `ehttp` 的，调用方只是把 `ehttp::fetch_async` 换成这里的 [`fetch`]。不直接用它，是因为
//! `ehttp` 0.7 没有把 `Request::timeout` 当整次请求的超时用：桌面版只管「收响应体」那一段，等连接、等响应头都不算，
//! 带包体的请求一段都没设；网页版完全没有用。服务端接了连接却不回话时，请求就一直挂着（GitHub #25）。
//!
//! - 桌面版：直接用 `ureq`（`ehttp` 底下就是它），把超时设成从解析地址到收完响应体的总超时。到点连接断开，
//!   请求线程退出。
//! - 网页版：直接用浏览器的 `fetch`，带上中止信号，到点把请求中止。光是到点不再等不够：浏览器对同一台服务
//!   同时只开 6 条连接，挂着的请求不中止就一直占着，占满之后发往这台服务的请求一条也出不去。
//!
//! 两端与 `ehttp::fetch_async` 是同一个约定：服务端回了话（哪怕是 404）就是 `Ok`，连不上、超时才是 `Err`。

use std::time::Duration;

fn sensitive(req: &ehttp::Request) -> bool {
    req.headers.headers.iter().any(|(key, _)| key.eq_ignore_ascii_case("authorization"))
}

/// 超时时给人看的那半句。调用方会在前面垫上是哪台服务。
fn timed_out(limit: Duration) -> String {
    format!("等了 {} 秒没有回完", limit.as_secs_f32())
}

/// 发一个请求，等它的应答。`request.timeout` 是整次请求的时限；`None` 就一直等。
#[cfg(not(target_arch = "wasm32"))]
pub async fn fetch(request: ehttp::Request) -> ehttp::Result<ehttp::Response> {
    let (reply, wait) = futures::channel::oneshot::channel();
    // 与 ehttp 同一个做法：一个请求一条线程，在线程里阻塞着发。
    std::thread::Builder::new()
        .name("http".to_owned())
        .spawn(move || {
            // 等的人可能已经走了（这次查询被丢弃了）：没人收就算了。
            let _ = reply.send(fetch_blocking(&request));
        })
        .map_err(|error| format!("起请求线程失败：{error}"))?;
    wait.await.map_err(|_| "请求线程没有回音".to_owned())?
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_blocking(request: &ehttp::Request) -> ehttp::Result<ehttp::Response> {
    use std::io::Read as _;
    use ureq::ResponseExt as _;

    let mut reply = call(request).map_err(|error| failure(request, &error))?;
    let status = reply.status();
    let mut headers = ehttp::Headers::default();
    for (key, value) in reply.headers() {
        headers.insert(
            key,
            value
                .to_str()
                .map_err(|error| format!("响应头 {key} 不是文本：{error}"))?,
        );
    }
    // 与 ehttp 一致：排个序，读起来顺，也与网页版那一侧对得上。
    headers.sort();
    let url = reply.get_uri().to_string();
    let mut bytes = Vec::new();
    reply
        .body_mut()
        .as_reader()
        .read_to_end(&mut bytes)
        .map_err(|error| {
            // 收响应体时超时，ureq 把自己的错误包在 io 错误里。
            match error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<ureq::Error>())
            {
                Some(inner) => failure(request, inner),
                None => format!("读响应体失败：{error}"),
            }
        })?;
    Ok(ehttp::Response {
        url,
        ok: status.is_success(),
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or("ERROR").to_owned(),
        headers,
        bytes,
    })
}

/// 把 ureq 的失败说成一句话。超时单独说，别的照原文。
#[cfg(not(target_arch = "wasm32"))]
fn failure(request: &ehttp::Request, error: &ureq::Error) -> String {
    match (error, request.timeout) {
        (ureq::Error::Timeout(_), Some(limit)) => timed_out(limit),
        _ => error.to_string(),
    }
}

/// 照 `ehttp` 的写法拼出 `ureq` 的请求并发出去。不同的只有超时：这里设的是整次请求的，带不带包体都设。
#[cfg(not(target_arch = "wasm32"))]
fn call(request: &ehttp::Request) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    use ehttp::Method;

    if request.method.contains_body() {
        let mut ask = match request.method {
            Method::POST => ureq::post(&request.url),
            Method::PATCH => ureq::patch(&request.url),
            Method::PUT => ureq::put(&request.url),
            _ => unreachable!("带包体的方法只有这三个"),
        };
        for (key, value) in &request.headers {
            ask = ask.header(key, value);
        }
        let ask = ask
            .config()
            .timeout_global(request.timeout)
            .max_redirects(if sensitive(request) { 0 } else { 10 })
            // 非 2xx 也要拿到应答：错误包封在包体里。
            .http_status_as_error(false)
            .build();
        if request.body.is_empty() {
            ask.send_empty()
        } else {
            ask.send(&request.body)
        }
    } else {
        let ask = match request.method {
            Method::GET => ureq::get(&request.url),
            Method::DELETE => ureq::delete(&request.url),
            Method::CONNECT => ureq::connect(&request.url),
            Method::HEAD => ureq::head(&request.url),
            Method::OPTIONS => ureq::options(&request.url),
            Method::TRACE => ureq::trace(&request.url),
            Method::PATCH | Method::POST | Method::PUT => {
                unreachable!("带包体的方法走上面那一支")
            }
        };
        let mut ask = ask
            .config()
            .timeout_global(request.timeout)
            .max_redirects(if sensitive(request) { 0 } else { 10 })
            .http_status_as_error(false)
            .build();
        for (key, value) in &request.headers {
            ask = ask.header(key, value);
        }
        if request.body.is_empty() {
            ask.call()
        } else {
            ask.force_send_body().send(&request.body)
        }
    }
}

/// 发一个请求，等它的应答。`request.timeout` 是整次请求的时限，到点就把浏览器里的这条请求中止；`None` 就一直等。
#[cfg(target_arch = "wasm32")]
pub async fn fetch(request: ehttp::Request) -> ehttp::Result<ehttp::Response> {
    web::fetch(&request).await
}

/// 网页版发请求的那一半。请求怎么拼、应答怎么读，照 `ehttp` 0.7 的 `web.rs`；多出来的只有中止信号
/// ——`ehttp` 的请求里没有放它的地方。到点中止的写法与取网格文件那一段（`plant_ui_view3d::mesh_source`）相同。
///
/// 有一处中止不到：跨源又带包体的请求，浏览器会先发一次预检；对面连预检都不回时，到点中止的只是这条请求，
/// 预检那条连接浏览器不取消（Chrome 156 实测），要等对面回应或断开。
#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{AbortController, AbortSignal, RequestInit, Response};

    #[wasm_bindgen]
    extern "C" {
        // 绑的是全局函数：页面主线程和 worker 里都叫这几个名字，不必先分辨全局对象是哪一种。
        #[wasm_bindgen(catch, js_name = fetch)]
        fn js_fetch(request: &web_sys::Request) -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(js_name = setTimeout)]
        fn set_timeout(handler: &js_sys::Function, millis: i32) -> i32;
        #[wasm_bindgen(js_name = clearTimeout)]
        fn clear_timeout(handle: i32);
    }

    pub async fn fetch(request: &ehttp::Request) -> ehttp::Result<ehttp::Response> {
        let controller = AbortController::new().map_err(|error| describe(&error))?;
        // Dropping an obsolete history request must release the browser connection too.
        struct CancelOnDrop(AbortController);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) { self.0.abort(); }
        }
        let _cancel = CancelOnDrop(controller.clone());
        let overdue = Rc::new(Cell::new(false));
        // 到点：记一笔，把请求掐掉。应答先回来的话，定时器随这个函数返回一起取消。
        let _timer = request.timeout.map(|limit| {
            Timer::start(limit, {
                let controller = controller.clone();
                let overdue = Rc::clone(&overdue);
                move || {
                    overdue.set(true);
                    controller.abort();
                }
            })
        });

        let outcome = exchange(request, &controller.signal()).await;
        if outcome.is_err() {
            // 没成的这一次可能还留着一份没读完的应答，掐掉；已经结束的请求掐了也无妨。
            controller.abort();
        }
        match (outcome, request.timeout) {
            (Err(_), Some(limit)) if overdue.get() => Err(super::timed_out(limit)),
            (outcome, _) => outcome.map_err(|error| describe(&error)),
        }
    }

    /// 发出去、等应答、把响应体读完。哪一步没成（包括被中止）都原样交出去。
    async fn exchange(
        request: &ehttp::Request,
        signal: &AbortSignal,
    ) -> Result<ehttp::Response, JsValue> {
        let init = RequestInit::new();
        init.set_method(request.method.as_str());
        if super::sensitive(request) {
            js_sys::Reflect::set(&init, &JsValue::from_str("redirect"), &JsValue::from_str("error"))?;
        }
        init.set_mode(request.mode.into());
        init.set_credentials(request.credentials.into());
        init.set_signal(Some(signal));
        if !request.body.is_empty() {
            let body: js_sys::Uint8Array = request.body.as_slice().into();
            init.set_body(body.as_ref());
        }
        let ask = web_sys::Request::new_with_str_and_init(&request.url, &init)?;
        for (key, value) in &request.headers {
            ask.headers().set(key, value)?;
        }

        let reply: Response = JsFuture::from(js_fetch(&ask)?).await?.dyn_into()?;
        let body = JsFuture::from(reply.array_buffer()?).await?;
        let bytes = js_sys::Uint8Array::new(&body).to_vec();

        // 同名的头浏览器已经并成一条了，这里一条一条照收。
        let mut headers = ehttp::Headers::default();
        if let Some(entries) = js_sys::try_iter(&reply.headers())? {
            for entry in entries {
                let pair: js_sys::Array = entry?.into();
                let pair = pair.to_vec();
                let text = |index: usize| {
                    pair.get(index)
                        .and_then(JsValue::as_string)
                        .ok_or_else(|| JsValue::from_str("响应头不是文本"))
                };
                headers.insert(text(0)?, text(1)?);
            }
        }
        Ok(ehttp::Response {
            url: reply.url(),
            ok: reply.ok(),
            status: reply.status(),
            status_text: reply.status_text(),
            headers,
            bytes,
        })
    }

    /// 把 JS 抛出来的东西说成一句话，说法与 `ehttp` 一致：网络层的失败浏览器只给一个不透明的 `TypeError`，
    /// 细节在开发者工具的控制台里。
    fn describe(error: &JsValue) -> String {
        error.as_string().unwrap_or_else(|| {
            if error.has_type::<js_sys::TypeError>() {
                web_sys::console::error_1(error);
                "Failed to fetch, check the developer console for details".to_owned()
            } else {
                format!("{error:#?}")
            }
        })
    }

    fn millis(duration: Duration) -> i32 {
        i32::try_from(duration.as_millis()).unwrap_or(i32::MAX)
    }

    /// 到点调一次 `fire` 的定时器；先被丢掉就取消。
    struct Timer {
        handle: i32,
        _fire: Closure<dyn FnMut()>,
    }

    impl Timer {
        fn start(after: Duration, fire: impl FnMut() + 'static) -> Self {
            let fire = Closure::<dyn FnMut()>::new(fire);
            let handle = set_timeout(fire.as_ref().unchecked_ref(), millis(after));
            Self {
                handle,
                _fire: fire,
            }
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            clear_timeout(self.handle);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;

    fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio 当前线程运行时")
            .block_on(future)
    }

    /// 起一台只在本机回环地址上听的假服务，接到的连接一条一条交给 `serve`。回它的地址。
    fn server(serve: impl Fn(TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑本机端口");
        let address = format!("http://{}", listener.local_addr().expect("本机地址"));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream);
            }
        });
        address
    }

    /// 读完一个请求（头，连同 `Content-Length` 说的那么长的包体），回它的原文。
    fn read_request(stream: &mut TcpStream) -> String {
        let mut seen = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let text = String::from_utf8_lossy(&seen).into_owned();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let wanted = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if body.len() >= wanted {
                    return text;
                }
            }
            match stream.read(&mut chunk) {
                Ok(read) if read > 0 => seen.extend_from_slice(&chunk[..read]),
                _ => return text,
            }
        }
    }

    /// 服务端接了连接却不回话：到点就按超时回，带不带包体都一样；到点之后这条连接真的断开了，不留着占线程。
    #[test]
    fn a_server_that_never_answers_times_out_and_the_connection_is_dropped() {
        let (closed, wait_closed) = mpsc::channel();
        let address = server(move |mut stream| {
            // 不回话，只等对面挂断。
            let mut sink = [0_u8; 1024];
            while matches!(stream.read(&mut sink), Ok(read) if read > 0) {}
            let _ = closed.send(Instant::now());
        });
        let limit = Duration::from_millis(300);
        for mut request in [
            ehttp::Request::get(format!("{address}/api/v1/node/model-status")),
            ehttp::Request::post(format!("{address}/api/v1/update/execute"), b"{}".to_vec()),
        ] {
            request.timeout = Some(limit);
            let started = Instant::now();
            let error = run(fetch(request)).expect_err("不回话就该超时");
            let waited = started.elapsed();
            assert!(error.contains("没有回完"), "{error}");
            assert!(
                waited >= Duration::from_millis(250) && waited < Duration::from_secs(5),
                "{waited:?}"
            );
            let closed_at = wait_closed
                .recv_timeout(Duration::from_secs(5))
                .expect("到点之后连接该断开");
            assert!(closed_at.duration_since(started) < Duration::from_secs(5));
        }
    }

    /// 服务端回了话就原样交出来，不管是 200 还是 404：状态、头、包体一样不少。发出去的方法、头、包体也都到了。
    #[test]
    fn an_answer_comes_back_as_is_and_the_request_arrives_intact() {
        let (seen, requests) = mpsc::channel();
        let address = server(move |mut stream| {
            let request = read_request(&mut stream);
            let (status, body) = if request.starts_with("GET /missing") {
                ("404 Not Found", "")
            } else {
                ("200 OK", "{\"ok\":true}")
            };
            let _ = seen.send(request);
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        });

        // 带包体的：照模型服务客户端的写法整体换掉头。
        let mut ask = ehttp::Request::post(
            format!("{address}/api/v1/update/execute"),
            b"{\"dbnums\":[8000]}".to_vec(),
        );
        ask.headers = ehttp::Headers::new(&[
            ("Accept", "*/*"),
            ("Content-Type", "application/json; charset=utf-8"),
        ]);
        ask.timeout = Some(Duration::from_secs(5));
        let reply = run(fetch(ask)).expect("回了话");
        assert!(reply.ok);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.text(), Some("{\"ok\":true}"));
        assert_eq!(reply.headers.get("content-type"), Some("application/json"));
        let sent = requests
            .recv_timeout(Duration::from_secs(5))
            .expect("服务端收到了请求");
        assert!(
            sent.starts_with("POST /api/v1/update/execute HTTP/1.1\r\n"),
            "{sent}"
        );
        assert!(
            sent.to_lowercase()
                .contains("content-type: application/json; charset=utf-8"),
            "{sent}"
        );
        assert!(sent.ends_with("{\"dbnums\":[8000]}"), "{sent}");

        // 不带包体、也没设时限的：404 同样是回了话。
        let mut ask = ehttp::Request::get(format!("{address}/missing"));
        ask.timeout = None;
        let reply = run(fetch(ask)).expect("404 也是回了话");
        assert!(!reply.ok);
        assert_eq!(reply.status, 404);
        assert!(reply.bytes.is_empty());
        let sent = requests
            .recv_timeout(Duration::from_secs(5))
            .expect("服务端收到了请求");
        assert!(sent.starts_with("GET /missing HTTP/1.1\r\n"), "{sent}");

        // 删除走的是没有包体的那一支：方法名要原样发出去。
        let mut ask = ehttp::Request::get(format!("{address}/api/v1/model/subtree"));
        ask.method = ehttp::Method::DELETE;
        ask.timeout = Some(Duration::from_secs(5));
        assert!(run(fetch(ask)).expect("回了话").ok);
        let sent = requests
            .recv_timeout(Duration::from_secs(5))
            .expect("服务端收到了请求");
        assert!(
            sent.starts_with("DELETE /api/v1/model/subtree HTTP/1.1\r\n"),
            "{sent}"
        );
    }
}
