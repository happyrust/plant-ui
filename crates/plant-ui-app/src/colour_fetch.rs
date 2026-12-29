//! Non-blocking colour facts. One bounded batch in flight per viewport.
//! Every batch carries both the project identity and the view's geometry epoch.
use crate::model_update_api;
use plant_ui::RefU64;
use plant_ui_view3d::View3d;
use std::sync::mpsc;

type Rows = Vec<(RefU64, String, plant_ui::colours::Facts)>;
#[derive(Default)]
pub(super) struct ColourFetch {
    identity: Option<[String; 4]>,
    pending: Option<(u64, usize, mpsc::Receiver<anyhow::Result<Rows>>)>,
    epoch: u64,
    failed: bool,
    pub(super) notice: Option<String>,
}
impl ColourFetch {
    pub(super) fn can_retry(&self, base: &str) -> bool {
        self.pending.is_none()
            && model_update_api::model_capabilities(base)
                .colour_facts_max_keys
                .unwrap_or(0)
                > 0
    }
    pub(super) fn poll(
        &mut self,
        view: &mut View3d,
        ctx: &egui::Context,
        tasks: &bevy_wasm_tasks::Tasks<'_>,
        identity: [&str; 4],
    ) {
        if self
            .identity
            .as_ref()
            .is_none_or(|old| old.each_ref().map(String::as_str) != identity)
        {
            self.pending = None;
            self.identity = Some(identity.map(str::to_owned));
            self.notice = None;
            view.reset_colour_requests();
        }
        if self.epoch != view.colour_request_epoch() {
            self.epoch = view.colour_request_epoch();
            self.pending = None;
            self.notice = None;
            self.failed = false;
        }
        if let Some((epoch, count, rx)) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(rows)) => {
                    self.failed |= rows.len() < *count;
                    view.accept_colour_facts(*epoch, rows);
                    self.pending = None;
                    self.notice = self
                        .failed
                        .then(|| "部分对象未返回配色属性，暂用回退色".into());
                }
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.failed = true;
                    self.notice = Some("部分配色属性读取失败，当前使用回退色".into());
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if !view.has_pending_colours() {
            if !self.failed {
                self.notice = None;
            }
            return;
        }
        let max = model_update_api::model_capabilities(identity[0])
            .colour_facts_max_keys
            .unwrap_or(0)
            .min(512) as usize;
        if max == 0 || identity[1].trim().is_empty() {
            self.notice = Some("服务未提供批量配色属性，部分对象暂用回退色".into());
            return;
        }
        let Some((epoch, ids)) = view.take_colour_requests(max) else {
            return;
        };
        let [base, project, mdb, namespace] = identity.map(str::to_owned);
        let (send, rx) = mpsc::channel();
        self.pending = Some((epoch, ids.len(), rx));
        let ctx = ctx.clone();
        let job = move |_: bevy_wasm_tasks::TaskContext| async move {
            let response =
                model_update_api::colour_facts(&base, &project, &mdb, &namespace, &ids).await;
            let _ = send.send(response);
            ctx.request_repaint();
        };
        #[cfg(target_arch = "wasm32")]
        tasks.spawn_wasm(job);
        #[cfg(not(target_arch = "wasm32"))]
        tasks.spawn_tokio(job);
    }
}
