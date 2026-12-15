use crate::{data::Evt, data_publish_api};
use plant_ui::data_publish::PublishRequest;
use std::sync::mpsc::Sender;
use web_sys::Window;

pub fn submit(ctx: egui::Context, events: Sender<Evt>, base: String, request: PublishRequest) {
    // 只有点击确认时还持有浏览器的用户激活。新页获得焦点后原页可能停帧，
    // 所以请求和跳转都由同一个浏览器任务完成，不等下一帧收发消息。
    let tab = open_waiting_tab();
    wasm_bindgen_futures::spawn_local(async move {
        let mut result = data_publish_api::submit(&base, &request).await;
        finish_waiting_tab(tab, result.as_mut().ok());
        let _ = events.send(Evt::DataPublish(request, result));
        ctx.request_repaint();
    });
}

fn open_waiting_tab() -> Option<Window> {
    let tab = web_sys::window()?
        .open_with_url_and_target("about:blank", "_blank")
        .ok()??;
    // 直接传 noopener 会拿不到后续跳转所需的窗口句柄。
    if tab.set_opener(&wasm_bindgen::JsValue::NULL).is_err() {
        let _ = tab.close();
        return None;
    }
    if let Some(document) = tab.document() {
        document.set_title("正在提交三维数据");
        if let Some(body) = document.body() {
            body.set_text_content(Some("正在提交三维数据，成功后将自动打开登录页。"));
        }
    }
    Some(tab)
}

fn finish_waiting_tab(tab: Option<Window>, response: Option<&mut data_publish_api::SubmitResult>) {
    // 用户可能已经关掉等待页，或在该标签页打开了别的内容。
    let tab = tab.filter(|tab| {
        tab.closed() == Ok(false) && tab.location().href().as_deref() == Ok("about:blank")
    });
    if let Some(response) = response
        && let Some(url) = response.login_url.take()
    {
        match url::Url::parse(url.trim()) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                if let Some(tab) = &tab
                    && tab.location().replace(url.as_str()).is_ok()
                {
                    return;
                }
                response.login_url = Some(url.into());
                response.message.push_str("；请点击「打开登录页」");
            }
            _ => response.message.push_str("；登录地址无效"),
        }
    }
    if let Some(tab) = tab {
        let _ = tab.close();
    }
}
