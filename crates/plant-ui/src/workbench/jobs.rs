//! Session-local receipts. Match server tasks only by a non-empty stable ID and library.
//! A successful HTTP submission alone never means downstream work is finished.
use super::Pane;
use crate::{
    Cmd,
    model_update::Enqueued,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    task_queue::{self, RowVm},
    vm::WorkbenchVm,
};
use egui::{Align, Layout, RichText, Ui};
use std::collections::VecDeque;

const CAPACITY: usize = 80;

#[derive(Clone, Debug)]
enum Outcome {
    Task {
        dbnum: u32,
        id: String,
    },
    Receipt {
        status: &'static str,
        ok: Option<bool>,
        message: String,
    },
}
#[derive(Clone, Debug)]
struct Entry {
    title: String,
    outcome: Outcome,
}

#[derive(Default, Clone, Debug)]
pub struct History {
    entries: VecDeque<Entry>,
}

impl History {
    pub(super) fn latest_receipt(&self) -> Option<&'static str> {
        match &self.entries.front()?.outcome {
            Outcome::Receipt { status, .. } => Some(*status),
            Outcome::Task { .. } => None,
        }
    }

    fn push(&mut self, title: &str, outcome: Outcome) {
        self.entries.push_front(Entry {
            title: title.to_owned(),
            outcome,
        });
        self.entries.truncate(CAPACITY);
    }
    pub fn track(&mut self, title: &str, dbnum: u32, id: &str) {
        if id.trim().is_empty() {
            return;
        }
        self.entries.retain(
            |e| !matches!(&e.outcome,Outcome::Task{dbnum:n,id:key} if *n==dbnum && key==id),
        );
        self.push(
            title,
            Outcome::Task {
                dbnum,
                id: id.to_owned(),
            },
        );
    }
    pub fn enqueued(&mut self, title: &str, receipt: &Enqueued) {
        for batch in receipt.enqueued.iter().chain(&receipt.merged) {
            self.track(title, batch.dbnum, &batch.task_id);
        }
    }
    pub fn receipt(&mut self, title: &str, accepted: bool, message: &str) {
        let status = if accepted { "已提交" } else { "未确认" };
        let summary = if message.trim().is_empty() {
            "服务未提供批次编号"
        } else {
            message
        };
        self.push(
            title,
            Outcome::Receipt {
                status,
                ok: Some(accepted),
                message: summary.chars().take(280).collect(),
            },
        );
    }
    pub fn generation(&mut self, label: &str, available: usize, failed: usize, background: usize) {
        let (status, ok) = if failed > 0 {
            ("有失败", Some(false))
        } else if background > 0 {
            ("后台继续", None)
        } else {
            ("已返回", Some(true))
        };
        self.push(
            "模型生成",
            Outcome::Receipt {
                status,
                ok,
                message: format!(
                    "{label} · 可显示 {available} · 失败 {failed} · 后台 {background}"
                ),
            },
        );
    }
}
fn linked<'a>(rows: &'a [RowVm], dbnum: u32, id: &str) -> Option<&'a RowVm> {
    rows.iter()
        .find(|row| row.dbnum == dbnum && row.task_id == id && !id.is_empty())
}
pub(super) fn show(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    queue: &task_queue::Vm,
    cmds: &mut Vec<Cmd>,
) {
    let entries = &vm.jobs.entries;
    let rows = task_queue::rows(queue);
    egui::Frame::new().fill(t.bg_panel).inner_margin(egui::Margin::symmetric(12,5)).show(ui,|ui|{
        ui.set_min_size(ui.available_size());
        ui.spacing_mut().item_spacing.y=d.px(2.);
        ui.horizontal(|ui|{
            ui.label(RichText::new(format!("本次会话  ·  {} 条",entries.len())).font(Font::meta_strong(d)).color(t.text_primary));
            if ui.available_width()>d.px(490.) {
                let hint=if queue.monitoring_off {"后台监控已关闭，任务状态不会自动更新"} else {"提资回执只表示服务已受理，设计库任务按编号跟踪"};
                ui.label(RichText::new(hint).font(Font::meta(d)).color(t.text_muted));
            }
            ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                if ui.button("任务队列").clicked(){cmds.push(Cmd::FocusPane(Pane::TaskQueue));}
                if ui.available_width()>d.px(83.) && ui.button("查看日志").clicked(){cmds.push(Cmd::FocusPane(Pane::Logs));}
            });
        });
        ui.separator();
        if entries.is_empty(){
            ui.vertical_centered(|ui|{
                ui.add_space((ui.available_height()/2.-d.px(24.)).max(0.));
                ui.label(RichText::new("还没有跟踪的作业").font(Font::strong(d)).color(t.text_primary));
                ui.label(RichText::new("右键队列中的设计库，选择「跟踪此任务」。提资和生成回执会自动显示在这里。").color(t.text_muted));
            });
            return;
        }
        egui::ScrollArea::vertical().id_salt("workbench-jobs").auto_shrink([false,false]).show(ui,|ui|{
            for (i,item) in entries.iter().enumerate(){
                ui.push_id(i,|ui|{
                    let (status,tone,detail,target)=match &item.outcome {
                        Outcome::Task{dbnum,id} => {
                            let row=linked(&rows,*dbnum,id);
                            let info=format!("db{dbnum}  ·  {id}");
                            match row {
                                Some(row) if !queue.monitoring_off && queue.error.is_none() && queue.tasks_error.is_none() => (row.state_text(queue.paused()),row.phase.tone(t),format!("{info}  ·  {}",row.note),Some(id)),
                                Some(_) if !queue.monitoring_off => ("上次快照".into(),t.warn,info,Some(id)),
                                _=>(if queue.monitoring_off {"监控已关"}else{"等待快照"}.to_owned(),t.text_muted,info,None),
                            }
                        }
                        Outcome::Receipt{status,ok,message}=>(status.to_string(),match ok{Some(true)=>t.success,Some(false)=>t.danger,None=>t.warn},message.clone(),None)
                    };
                    ui.horizontal(|ui|{
                        let width=ui.available_width();
                        let col=|ui:&mut Ui,w:f32,text:&str,color| {
                            ui.add_sized([w,d.px(28.)],egui::Label::new(RichText::new(text).font(Font::meta(d)).color(color)).truncate().halign(Align::Min)).on_hover_text(text);
                        };
                        col(ui,(width*0.21).min(d.px(174.)),&item.title,t.text_primary);
                        col(ui,(width*0.22).min(d.px(168.)),&status,tone);
                        col(ui,(ui.available_width()-d.px(89.)).max(1.),&detail,t.text_secondary);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui|{
                            if let Some(id)=target {
                                if ui.button("队列详情").clicked(){cmds.push(Cmd::RevealTask(id.clone()));}
                            } else if ui.button("日志").clicked(){cmds.push(Cmd::FocusPane(Pane::Logs));}
                        });
                    });
                    ui.separator();
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_update::EnqueuedBatch;

    #[test]
    fn history_never_invents_a_task_for_a_receipt_or_duplicate_id() {
        let mut h = History::default();
        h.receipt("提资", true, "受理");
        h.generation("管线", 0, 0, 1);
        h.track("空", 8000, " ");
        assert_eq!(h.entries.len(), 2);
        assert!(
            h.entries
                .iter()
                .all(|e| matches!(e.outcome, Outcome::Receipt { .. }))
        );
        let batch = EnqueuedBatch {
            dbnum: 8000,
            task_id: "a".into(),
            ..Default::default()
        };
        h.enqueued(
            "执行",
            &Enqueued {
                enqueued: vec![batch.clone()],
                merged: vec![batch],
                ..Default::default()
            },
        );
        assert_eq!(h.entries.len(), 3);
        h.track("另一个库", 7997, "a");
        assert_eq!(h.entries.len(), 4);
        for n in 0..100 {
            h.track("模型", 8000, &n.to_string());
        }
        assert_eq!(h.entries.len(), CAPACITY);
    }

    #[test]
    fn a_newer_task_in_the_same_library_is_not_a_match() {
        let mut q = task_queue::Vm::default();
        q.queue.rows.push(task_queue::QueueRow {
            task_id: "new".into(),
            dbnum: 8000,
            state: "queued".into(),
            ..Default::default()
        });
        let rows = task_queue::rows(&q);
        assert!(linked(&rows, 8000, "old").is_none());
        assert!(linked(&rows, 7997, "new").is_none());
        assert!(linked(&rows, 8000, "new").is_some());
    }
}
