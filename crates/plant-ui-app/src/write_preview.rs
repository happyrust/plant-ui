//! 拒绝处理过时的权限答复。正式发布仍会重新验证展开后的范围。
use crate::{App, data, data_publish_api, site_access};
use std::time::Duration;
use web_time::Instant;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Targets {
    refs: Vec<String>,
    deletes: Vec<String>,
    names: Vec<String>,
}

impl Targets {
    pub(crate) async fn check(self) -> anyhow::Result<()> {
        site_access::check_publish(self.refs, &self.deletes, self.names).await
    }
}
#[derive(Default)]
pub(crate) struct Preview {
    epoch: u64,
    targets: Option<Targets>,
    due: Option<Instant>,
    outcome: Option<Result<(), String>>,
    waiting: bool,
}
impl Preview {
    fn reset(&mut self) {
        *self = Self {
            epoch: self.epoch.wrapping_add(1),
            ..Default::default()
        };
    }
    pub fn settle(&mut self, epoch: u64, outcome: anyhow::Result<()>) {
        if self.epoch != epoch {
            return;
        }
        self.waiting = false;
        self.outcome = Some(outcome.map_err(|e| e.to_string()));
        self.due = Some(Instant::now() + Duration::from_secs(30));
    }
    fn update(
        &mut self,
        ctx: &egui::Context,
        tx: &std::sync::mpsc::Sender<data::Req>,
        target: Option<Targets>,
    ) -> Option<String> {
        if self.targets != target {
            self.reset();
            self.targets = target;
            self.due = Some(Instant::now() + Duration::from_millis(300));
        }
        let target = self.targets.as_ref()?;
        if data_publish_api::auth_token().is_none() {
            return Some("写入需要普华登录授权".into());
        }
        let now = Instant::now();
        if !self.waiting
            && let Some(due) = self.due
        {
            if now >= due {
                self.epoch = self.epoch.wrapping_add(1);
                self.waiting = true;
                self.outcome = None;
                if tx
                    .send(data::Req::WritePreview(self.epoch, target.clone()))
                    .is_err()
                {
                    self.settle(self.epoch, Err(anyhow::anyhow!("数据连接已断开")));
                }
            } else {
                ctx.request_repaint_after(due - now);
            }
        }
        match &self.outcome {
            Some(Ok(())) => None,
            Some(Err(reason)) => Some(reason.clone()),
            None => Some("正在检查 SITE 写权限…".into()),
        }
    }
}

impl App {
    pub(crate) fn update_write_preview(&mut self, ctx: &egui::Context) {
        if crate::sim::enabled() {
            return;
        }
        let old = &self.data_publish_state;
        let new = &self.data_handover_state;
        let manual = &self.manual_data_publish_state;
        let target = if manual.open {
            let names = manual.device_names();
            (!names.is_empty()).then_some(Targets {
                names,
                ..Default::default()
            })
        } else if old.open || new.open {
            let form = if new.open { &new.form } else { old };
            let refs: Vec<_> = form
                .request
                .elements
                .iter()
                .map(|e| e.refno.to_string())
                .collect();
            (!refs.is_empty()).then_some(Targets {
                refs,
                deletes: form.request.delete_refnos.clone(),
                ..Default::default()
            })
        } else {
            None
        };
        let reason = self.write_preview.update(ctx, &self.bridge.req, target);
        self.data_publish_state.write_block = reason.clone();
        self.data_handover_state.form.write_block = reason.clone();
        self.manual_data_publish_state.write_block = reason;
    }
    pub(crate) fn reset_write_preview(&mut self) {
        self.write_preview.reset();
        self.data_publish_state.write_block = None;
        self.data_handover_state.form.write_block = None;
        self.manual_data_publish_state.write_block = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_authorization_cannot_release_another_batch() {
        let mut check = Preview::default();
        let e = check.epoch;
        check.reset();
        check.settle(e, Ok(()));
        assert!(check.outcome.is_none());
        check.settle(check.epoch, Err(anyhow::anyhow!("拒绝")));
        assert!(matches!(check.outcome, Some(Err(_))));
    }
}
